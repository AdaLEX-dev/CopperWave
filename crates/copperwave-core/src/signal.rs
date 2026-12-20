//! Excitation waveform and spectral diagnostics.
//!
//! Stage 1 uses a soft z-directed electric-dipole current with a
//! Gaussian-modulated sinusoidal envelope:
//!
//! `J(n) = A * exp(-((n - n0) / tau)^2) * sin(2*pi*f0*(n - n0)*dt)`
//!
//! with `n0 = 3*tau`. At `n = 0` and after `n = 6*tau` the envelope is below
//! `-78 dB`, so a 60-step pulse centered at step 180 is fully contained in a
//! 500-step run. The odd sine carrier over the even Gaussian envelope makes
//! the sampled current pulse zero-mean to numerical precision; this prevents
//! a static charge offset from accumulating at the soft-source cell.

use std::f64::consts::TAU;

use rustfft::FftPlanner;
use rustfft::num_complex::Complex32;

use crate::error::CoreError;

/// Parameters of a Gaussian-modulated dipole excitation pulse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GaussianPulse {
    /// Carrier frequency in Hz.
    pub frequency_hz: f64,
    /// Gaussian envelope half-width `tau` in timesteps.
    pub tau_steps: f64,
    /// Pulse center `n0` in timesteps.
    pub t0_steps: f64,
    /// Soft-source amplitude increment in V/m.
    pub amplitude_v_per_m: f64,
}

impl GaussianPulse {
    /// Creates a centered pulse with `t0 = 3 * tau`.
    pub fn new(
        frequency_hz: f64,
        tau_steps: f64,
        amplitude_v_per_m: f64,
    ) -> Result<Self, CoreError> {
        if !frequency_hz.is_finite() || frequency_hz <= 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "pulse frequency must be finite and positive, got {frequency_hz}"
            )));
        }
        if !tau_steps.is_finite() || tau_steps <= 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "pulse tau_steps must be finite and positive, got {tau_steps}"
            )));
        }
        if !amplitude_v_per_m.is_finite() {
            return Err(CoreError::InvalidParameter(format!(
                "pulse amplitude must be finite, got {amplitude_v_per_m}"
            )));
        }
        Ok(Self {
            frequency_hz,
            tau_steps,
            t0_steps: 3.0 * tau_steps,
            amplitude_v_per_m,
        })
    }

    /// Evaluates the soft-source Ez increment for an integer timestep.
    pub fn sample(&self, step: u32, dt_s: f64) -> f32 {
        let t = step as f64 * dt_s;
        let t0 = self.t0_steps * dt_s;
        let tau = self.tau_steps * dt_s;
        let u = (t - t0) / tau;
        let envelope = (-(u * u)).exp();
        let carrier = (TAU * self.frequency_hz * (t - t0)).sin();
        (self.amplitude_v_per_m * envelope * carrier) as f32
    }

    /// Generates one sample per timestep for `steps` steps.
    pub fn schedule(&self, steps: u32, dt_s: f64) -> Vec<f32> {
        (0..steps).map(|step| self.sample(step, dt_s)).collect()
    }

    /// Computes a zero-padded FFT diagnostic of the emitted source schedule.
    pub fn spectrum(&self, steps: u32, dt_s: f64) -> SpectrumSummary {
        let sample_count = steps.max(1) as usize;
        let fft_len = (sample_count * 2).next_power_of_two().max(1024);
        let mut buffer = vec![Complex32::new(0.0, 0.0); fft_len];
        for (step, slot) in buffer.iter_mut().take(sample_count).enumerate() {
            *slot = Complex32::new(self.sample(step as u32, dt_s), 0.0);
        }

        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(fft_len);
        fft.process(&mut buffer);

        let half = fft_len / 2;
        let magnitudes: Vec<f32> = buffer[..=half].iter().map(|c| c.norm()).collect();
        let mut peak_bin = 1usize;
        let mut peak_mag = magnitudes[1];
        for (bin, &mag) in magnitudes.iter().enumerate().skip(2) {
            if mag > peak_mag {
                peak_mag = mag;
                peak_bin = bin;
            }
        }

        let bin_width_hz = 1.0 / (fft_len as f64 * dt_s);

        // Parabolic interpolation around the peak bin improves frequency
        // readout beyond the raw FFT grid spacing.
        let mut peak_offset = 0.0f64;
        if peak_bin > 1 && peak_bin < half {
            let left = f64::from(magnitudes[peak_bin - 1]);
            let center = f64::from(magnitudes[peak_bin]);
            let right = f64::from(magnitudes[peak_bin + 1]);
            let denom = left - 2.0 * center + right;
            if denom.abs() > f64::EPSILON {
                peak_offset = (0.5 * (left - right) / denom).clamp(-0.5, 0.5);
            }
        }
        let peak_frequency_hz = (peak_bin as f64 + peak_offset) * bin_width_hz;

        let (lower_bin, upper_bin) = if peak_mag > 0.0 {
            let threshold = peak_mag / std::f32::consts::SQRT_2;
            let mut low = peak_bin;
            while low > 1 && magnitudes[low - 1] >= threshold {
                low -= 1;
            }
            let mut high = peak_bin;
            while high < half && magnitudes[high + 1] >= threshold {
                high += 1;
            }
            (low, high)
        } else {
            (peak_bin, peak_bin)
        };

        SpectrumSummary {
            fft_len,
            bin_width_hz,
            peak_frequency_hz,
            lower_3db_hz: lower_bin as f64 * bin_width_hz,
            upper_3db_hz: upper_bin as f64 * bin_width_hz,
            peak_magnitude: peak_mag,
            dc_ratio: if peak_mag > 0.0 {
                magnitudes[0] / peak_mag
            } else {
                0.0
            },
        }
    }
}

/// Result of the FFT diagnostic on one source schedule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpectrumSummary {
    /// FFT length after zero-padding.
    pub fft_len: usize,
    /// Frequency spacing between adjacent bins (Hz).
    pub bin_width_hz: f64,
    /// Interpolated peak frequency (Hz).
    pub peak_frequency_hz: f64,
    /// Lower edge of the contiguous -3 dB band around the peak (Hz).
    pub lower_3db_hz: f64,
    /// Upper edge of the contiguous -3 dB band around the peak (Hz).
    pub upper_3db_hz: f64,
    /// Magnitude of the peak non-DC bin.
    pub peak_magnitude: f32,
    /// Ratio of DC magnitude to peak magnitude.
    pub dc_ratio: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.829_05e-12;

    #[test]
    fn pulse_envelope_is_centered_and_zero_mean() {
        let pulse = GaussianPulse::new(6.0e9, 60.0, 2.5).unwrap();
        assert_eq!(pulse.t0_steps, 180.0);
        assert!(pulse.sample(180, DT).abs() < 1.0e-7);
        assert!(pulse.sample(0, DT).abs() < 1.0e-3);
        assert!(pulse.sample(499, DT).abs() < 1.0e-6);
        // The Gaussian envelope is even around the center while the sine
        // carrier is odd, so symmetric samples cancel exactly.
        for offset in 1..=40u32 {
            let before = pulse.sample(180 - offset, DT);
            let after = pulse.sample(180 + offset, DT);
            assert!(
                (before + after).abs() < 1.0e-5,
                "samples at +/-{offset} are not antisymmetric: {before} vs {after}"
            );
        }
        let sum: f64 = pulse.schedule(500, DT).iter().map(|&v| f64::from(v)).sum();
        let peak: f64 = pulse
            .schedule(500, DT)
            .iter()
            .map(|&v| f64::from(v).abs())
            .fold(0.0, f64::max);
        assert!(
            sum.abs() < 1.0e-3 * peak,
            "pulse carries a static offset: sum={sum}, peak={peak}"
        );
    }

    #[test]
    fn spectrum_peak_tracks_carrier_and_dc_is_suppressed() {
        let pulse = GaussianPulse::new(6.0e9, 60.0, 1.0).unwrap();
        let spectrum = pulse.spectrum(500, DT);
        assert_eq!(spectrum.fft_len, 1024);
        assert!(
            (spectrum.peak_frequency_hz - 6.0e9).abs() < spectrum.bin_width_hz * 0.5,
            "peak {} Hz is too far from 6 GHz (bin width {} Hz)",
            spectrum.peak_frequency_hz,
            spectrum.bin_width_hz
        );
        assert!(spectrum.lower_3db_hz < spectrum.peak_frequency_hz);
        assert!(spectrum.upper_3db_hz > spectrum.peak_frequency_hz);
        assert!(
            spectrum.dc_ratio < 0.01,
            "DC ratio {} is too large for a zero-mean dipole pulse",
            spectrum.dc_ratio
        );
    }

    #[test]
    fn invalid_pulses_are_rejected() {
        assert!(GaussianPulse::new(0.0, 55.0, 1.0).is_err());
        assert!(GaussianPulse::new(6.0e9, 0.0, 1.0).is_err());
        assert!(GaussianPulse::new(6.0e9, 55.0, f64::NAN).is_err());
    }
}
