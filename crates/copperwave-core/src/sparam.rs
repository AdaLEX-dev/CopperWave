//! Multi-port S-parameter extraction from recorded lumped-port V/I waveforms.
//!
//! # Sign and wave conventions
//!
//! For each port `k`, with signed gap orientation `PortOrientation`, the GPU
//! records
//!
//! ```text
//! V_k(t) = -p_k * E_axis * dx,    I_k(t) = p_k * (curl H)_axis * dx
//! ```
//!
//! where `p_k = +1` for a positive-axis port and `-1` for an inverted port.
//! With reference impedance `Z0_k` the incident and outgoing power waves are
//!
//! ```text
//! a_k(f) = (V_k(f) + Z0_k I_k(f)) / (2 sqrt(Z0_k))
//! b_k(f) = (V_k(f) - Z0_k I_k(f)) / (2 sqrt(Z0_k))
//! ```
//!
//! When port `j` is driven and every other port is Thevenin-terminated in its
//! reference impedance, `S_ij(f) = b_i(f) / a_j(f)`. The orientations must face
//! into the network under test: for a line running from port 1 to port 2
//! along `+x`, port 1 uses `+x` and port 2 uses `-x`; then `S11`/`S21` come
//! from exciting port 1 and `S12`/`S22` from exciting port 2.
//!
//! # DFT cost and accuracy
//!
//! The phasor transforms are evaluated directly at each requested frequency in
//! `f64` arithmetic, `X(f) = dt * sum_n x[n] exp(-j 2 pi f n dt)`. For the
//! Stage 4 sweeps (101 frequencies, ~2,000-3,000 steps, 2 ports) this is a few
//! hundred thousand multiply-adds per run (well under a millisecond on the
//! host) and avoids FFT-bin interpolation error on high-Q resonances. No
//! window is applied: the excitation pulse is fully contained in the recorded
//! window and CPML absorbs the late-time fields before the window ends.
//!
//! # DC and low-energy handling
//!
//! The odd-symmetry Gaussian-modulated source has zero DC content. At any
//! frequency where the measured incident wave magnitude `|a_j|` is below
//! `min_incident_db` relative to that port's peak incident magnitude (for
//! example exactly at DC, or in a spectral null), the corresponding S-matrix
//! entries are marked invalid and set to `0 + 0j` so the result remains
//! finite and valid Touchstone data. Invalid entries are excluded from the
//! passivity and reciprocity checks.

use std::f64::consts::TAU;

use rustfft::num_complex::Complex64;

use crate::error::CoreError;
use crate::port::{PortOrientation, PortSeries};

const TINY_INCIDENT: f64 = 1.0e-30;

/// Configuration of a multi-port S-parameter extraction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SParameterConfig {
    /// First frequency in hertz (may be `0.0` for DC, which is flagged invalid).
    pub freq_start_hz: f64,
    /// Last frequency in hertz (`>= freq_start_hz`; strictly greater for >1 point).
    pub freq_stop_hz: f64,
    /// Number of uniformly spaced frequency points, inclusive of both ends.
    pub freq_points: usize,
    /// Low-energy cutoff relative to each port's peak incident magnitude, in dB
    /// (must be finite and `<= 0`, default `-80 dB`).
    pub min_incident_db: f64,
    /// Allowed passivity excess (`max column power <= 1 + tolerance`).
    pub passivity_tolerance: f64,
    /// Allowed reciprocity deviation (`max |S_ij - S_ji| <= tolerance`).
    pub reciprocity_tolerance: f64,
}

impl SParameterConfig {
    /// Creates a sweep from `start_ghz` to `stop_ghz` with `points` samples.
    pub fn new_ghz(start_ghz: f64, stop_ghz: f64, points: usize) -> Result<Self, CoreError> {
        let config = Self {
            freq_start_hz: start_ghz * 1.0e9,
            freq_stop_hz: stop_ghz * 1.0e9,
            freq_points: points,
            ..Self::default()
        };
        config.validate()?;
        Ok(config)
    }

    /// Creates a single-frequency extraction configuration.
    pub fn single_ghz(frequency_ghz: f64) -> Result<Self, CoreError> {
        Self::new_ghz(frequency_ghz, frequency_ghz, 1)
    }

    /// Validates all numeric fields and the sweep geometry.
    pub fn validate(&self) -> Result<(), CoreError> {
        if !self.freq_start_hz.is_finite() || self.freq_start_hz < 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "S-parameter start frequency must be finite and non-negative, got {}",
                self.freq_start_hz
            )));
        }
        if !self.freq_stop_hz.is_finite() || self.freq_stop_hz < self.freq_start_hz {
            return Err(CoreError::InvalidParameter(format!(
                "S-parameter stop frequency {} must be finite and >= start frequency {}",
                self.freq_stop_hz, self.freq_start_hz
            )));
        }
        if self.freq_points == 0 {
            return Err(CoreError::InvalidParameter(
                "S-parameter frequency point count must be at least 1".to_owned(),
            ));
        }
        if self.freq_points > 1 && self.freq_stop_hz <= self.freq_start_hz {
            return Err(CoreError::InvalidParameter(
                "S-parameter stop frequency must exceed start frequency for multi-point sweeps"
                    .to_owned(),
            ));
        }
        if !self.min_incident_db.is_finite() || self.min_incident_db > 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "min_incident_db must be finite and <= 0, got {}",
                self.min_incident_db
            )));
        }
        if !self.passivity_tolerance.is_finite() || self.passivity_tolerance < 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "passivity_tolerance must be finite and non-negative, got {}",
                self.passivity_tolerance
            )));
        }
        if !self.reciprocity_tolerance.is_finite() || self.reciprocity_tolerance < 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "reciprocity_tolerance must be finite and non-negative, got {}",
                self.reciprocity_tolerance
            )));
        }
        Ok(())
    }

    /// Uniform frequency grid in hertz.
    pub fn frequency_grid_hz(&self) -> Vec<f64> {
        if self.freq_points == 1 {
            return vec![self.freq_start_hz];
        }
        let step = (self.freq_stop_hz - self.freq_start_hz) / (self.freq_points - 1) as f64;
        (0..self.freq_points)
            .map(|index| self.freq_start_hz + step * index as f64)
            .collect()
    }
}

impl Default for SParameterConfig {
    fn default() -> Self {
        Self {
            freq_start_hz: 0.1e9,
            freq_stop_hz: 10.0e9,
            freq_points: 101,
            min_incident_db: -80.0,
            passivity_tolerance: 0.02,
            reciprocity_tolerance: 0.05,
        }
    }
}

/// One recorded multi-port run: port `excited_port` is driven while every
/// other port is Thevenin-terminated in its reference impedance.
#[derive(Clone, Debug, PartialEq)]
pub struct ExcitationRun {
    /// Zero-based index of the driven port.
    pub excited_port: usize,
    /// One waveform per port in index order `0..port_count`.
    pub series: Vec<PortSeries>,
}

/// Metadata of one extracted S-parameter port.
#[derive(Clone, Debug, PartialEq)]
pub struct SPortMetadata {
    /// Zero-based port index.
    pub index: usize,
    /// Gap cell `(x, y, z)` in interior grid coordinates.
    pub cell: [u32; 3],
    /// Signed gap-edge orientation.
    pub orientation: PortOrientation,
    /// Reference impedance in ohms.
    pub resistance_ohm: f64,
}

/// Worst-case passivity margin over all valid S-matrix columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PassivitySummary {
    /// Largest `sum_i |S_ij|^2` over frequencies and input ports `j`.
    pub max_column_power: f64,
    /// Frequency where the maximum occurs (GHz).
    pub worst_frequency_ghz: f64,
    /// Input port index where the maximum occurs.
    pub worst_input_port: usize,
    /// `max_column_power <= 1 + tolerance`.
    pub passive: bool,
    /// Configured tolerance.
    pub tolerance: f64,
}

/// Worst-case reciprocity deviation `|S_ij - S_ji|` over valid entries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReciprocitySummary {
    /// Maximum `|S_ij - S_ji|` over `i < j` and valid frequencies.
    pub max_abs_delta: f64,
    /// RMS of `|S_ij - S_ji|` over the same samples.
    pub rms_abs_delta: f64,
    /// Frequency where the maximum occurs (GHz).
    pub worst_frequency_ghz: f64,
    /// `max_abs_delta <= tolerance`.
    pub reciprocal: bool,
    /// Configured tolerance.
    pub tolerance: f64,
    /// Number of compared `(frequency, i<j)` samples (`0` for 1-port).
    pub samples: usize,
}

/// Complete multi-port S-parameter result for `port_count` ports.
#[derive(Clone, Debug, PartialEq)]
pub struct SParameterResult {
    /// Number of ports (`N`).
    pub port_count: usize,
    /// Uniform frequency grid in GHz.
    pub frequencies_ghz: Vec<f64>,
    /// Row-major S-matrix per frequency: `[freq][out_port][in_port]`.
    /// Use [`Self::s_at`] for checked indexing.
    s: Vec<Complex64>,
    /// Validity mask matching `s`; `false` marks a low-energy/DC entry set to 0.
    valid: Vec<bool>,
    /// Port metadata in index order.
    pub ports: Vec<SPortMetadata>,
    /// Worst-case passivity check over valid columns.
    pub passivity: PassivitySummary,
    /// Worst-case reciprocity check over valid entries.
    pub reciprocity: ReciprocitySummary,
    /// Number of `(frequency, input_port)` columns flagged low-energy.
    pub low_energy_columns: usize,
    /// Number of valid `(frequency, input_port)` columns used in checks.
    pub valid_columns: usize,
}

impl SParameterResult {
    /// Returns `S[out_port][in_port]` at frequency index `freq_index`.
    pub fn s_at(&self, freq_index: usize, out_port: usize, in_port: usize) -> Complex64 {
        self.s[self.entry(freq_index, out_port, in_port)]
    }

    /// Returns whether entry `(freq_index, out_port, in_port)` is valid
    /// (incident wave above the low-energy threshold).
    pub fn is_valid(&self, freq_index: usize, out_port: usize, in_port: usize) -> bool {
        self.valid[self.entry(freq_index, out_port, in_port)]
    }

    /// Complex `S11` at frequency index `freq_index`.
    pub fn s11(&self, freq_index: usize) -> Complex64 {
        self.s_at(freq_index, 0, 0)
    }

    /// Complex `S21` at frequency index `freq_index` (`0` for a 1-port).
    pub fn s21(&self, freq_index: usize) -> Complex64 {
        if self.port_count > 1 {
            self.s_at(freq_index, 1, 0)
        } else {
            Complex64::new(0.0, 0.0)
        }
    }

    /// Complex `S12` at frequency index `freq_index` (`0` for a 1-port).
    pub fn s12(&self, freq_index: usize) -> Complex64 {
        if self.port_count > 1 {
            self.s_at(freq_index, 0, 1)
        } else {
            Complex64::new(0.0, 0.0)
        }
    }

    /// Complex `S22` at frequency index `freq_index` (`0` for a 1-port).
    pub fn s22(&self, freq_index: usize) -> Complex64 {
        if self.port_count > 1 {
            self.s_at(freq_index, 1, 1)
        } else {
            Complex64::new(0.0, 0.0)
        }
    }

    #[inline]
    fn entry(&self, freq_index: usize, out_port: usize, in_port: usize) -> usize {
        (freq_index * self.port_count + out_port) * self.port_count + in_port
    }
}

/// S-parameter column produced by a single port excitation (used by partial
/// `--excite-port k` sweeps that do not produce a full S-matrix).
#[derive(Clone, Debug, PartialEq)]
pub struct SParameterColumn {
    /// Zero-based driven port index.
    pub excited_port: usize,
    /// Frequency grid in GHz.
    pub frequencies_ghz: Vec<f64>,
    /// `S[out_port][excited_port]` for every output port.
    pub values: Vec<Complex64>,
    /// Validity mask matching `values`.
    pub valid: Vec<bool>,
    /// Measured incident wave `a_j(f)` (before the `2 sqrt(Z0)` normalization).
    pub incident: Vec<Complex64>,
}

/// Extracts the full `N x N` S-matrix from one run per excited port.
///
/// `runs` must contain exactly one [`ExcitationRun`] for each port index
/// `0..N`, with identical `PortSeries` lengths and a common reference impedance.
/// All three axes/orientations are supported; only the waveform convention in
/// [`PortOrientation`] matters here.
pub fn extract_sparameters(
    config: &SParameterConfig,
    dt_s: f64,
    runs: &[ExcitationRun],
) -> Result<SParameterResult, CoreError> {
    config.validate()?;
    validate_dt(dt_s)?;
    if runs.is_empty() {
        return Err(CoreError::InvalidParameter(
            "S-parameter extraction requires at least one excitation run".to_owned(),
        ));
    }
    let port_count = runs[0].series.len();
    if port_count == 0 || port_count > crate::port::MAX_PORTS {
        return Err(CoreError::InvalidParameter(format!(
            "S-parameter extraction needs 1..={} ports, got {port_count}",
            crate::port::MAX_PORTS
        )));
    }
    validate_runs(runs, port_count)?;
    validate_equal_reference(runs, port_count)?;

    let frequencies_hz = config.frequency_grid_hz();
    let freq_count = frequencies_hz.len();
    let mut ordered_runs: Vec<Option<&ExcitationRun>> = vec![None; port_count];
    for run in runs {
        if run.excited_port >= port_count {
            return Err(CoreError::InvalidParameter(format!(
                "excitation run port {} is outside 0..{port_count}",
                run.excited_port
            )));
        }
        if ordered_runs[run.excited_port].is_some() {
            return Err(CoreError::InvalidParameter(format!(
                "duplicate excitation run for port {}",
                run.excited_port
            )));
        }
        ordered_runs[run.excited_port] = Some(run);
    }
    for (port, run) in ordered_runs.iter().enumerate() {
        if run.is_none() {
            return Err(CoreError::InvalidParameter(format!(
                "missing excitation run for port {port}; a full S-matrix requires every port"
            )));
        }
    }

    let z0 = f64::from(runs[0].series[0].resistance_ohm);
    let mut a = vec![Complex64::new(0.0, 0.0); port_count * freq_count * port_count];
    let mut b = vec![Complex64::new(0.0, 0.0); port_count * freq_count * port_count];
    for (input_port, run) in ordered_runs.iter().enumerate() {
        let run = run.expect("all excitation runs were checked above");
        for (freq_index, &frequency_hz) in frequencies_hz.iter().enumerate() {
            for (port, series) in run.series.iter().enumerate() {
                let (wave_a, wave_b) = wave_phasors(series, dt_s, frequency_hz, z0);
                let index = (input_port * freq_count + freq_index) * port_count + port;
                a[index] = wave_a;
                b[index] = wave_b;
            }
        }
    }

    let threshold_scale = 10.0_f64.powf(config.min_incident_db / 20.0);
    let mut peak_incident = vec![0.0_f64; port_count];
    for input_port in 0..port_count {
        for freq_index in 0..freq_count {
            let incident = a[(input_port * freq_count + freq_index) * port_count + input_port];
            peak_incident[input_port] = peak_incident[input_port].max(incident.norm());
        }
    }

    let mut s = vec![Complex64::new(0.0, 0.0); freq_count * port_count * port_count];
    let mut valid = vec![false; freq_count * port_count * port_count];
    let mut low_energy_columns = 0usize;
    let mut valid_columns = 0usize;
    let mut passivity = PassivitySummary {
        max_column_power: 0.0,
        worst_frequency_ghz: frequencies_hz.first().copied().unwrap_or(0.0) / 1.0e9,
        worst_input_port: 0,
        passive: true,
        tolerance: config.passivity_tolerance,
    };

    for freq_index in 0..freq_count {
        for input_port in 0..port_count {
            let incident = a[(input_port * freq_count + freq_index) * port_count + input_port];
            let cutoff = (peak_incident[input_port] * threshold_scale).max(TINY_INCIDENT);
            if !incident.norm().is_finite() || incident.norm() < cutoff {
                low_energy_columns += 1;
                continue;
            }
            valid_columns += 1;
            let mut column_power = 0.0;
            for out_port in 0..port_count {
                let outgoing = b[(input_port * freq_count + freq_index) * port_count + out_port];
                let value = outgoing / incident;
                let index = (freq_index * port_count + out_port) * port_count + input_port;
                s[index] = value;
                valid[index] = true;
                column_power += value.norm_sqr();
            }
            if column_power > passivity.max_column_power {
                passivity.max_column_power = column_power;
                passivity.worst_frequency_ghz = frequencies_hz[freq_index] / 1.0e9;
                passivity.worst_input_port = input_port;
            }
        }
    }
    passivity.passive = passivity.max_column_power <= 1.0 + config.passivity_tolerance;

    let mut reciprocity = ReciprocitySummary {
        max_abs_delta: 0.0,
        rms_abs_delta: 0.0,
        worst_frequency_ghz: frequencies_hz.first().copied().unwrap_or(0.0) / 1.0e9,
        reciprocal: true,
        tolerance: config.reciprocity_tolerance,
        samples: 0,
    };
    let mut sum_sq = 0.0;
    for (freq_index, &frequency_hz) in frequencies_hz.iter().enumerate() {
        for out_port in 0..port_count {
            for in_port in (out_port + 1)..port_count {
                let forward = (freq_index * port_count + out_port) * port_count + in_port;
                let reverse = (freq_index * port_count + in_port) * port_count + out_port;
                if !valid[forward] || !valid[reverse] {
                    continue;
                }
                let delta = (s[forward] - s[reverse]).norm();
                reciprocity.samples += 1;
                sum_sq += delta * delta;
                if delta > reciprocity.max_abs_delta {
                    reciprocity.max_abs_delta = delta;
                    reciprocity.worst_frequency_ghz = frequency_hz / 1.0e9;
                }
            }
        }
    }
    if reciprocity.samples > 0 {
        reciprocity.rms_abs_delta = (sum_sq / reciprocity.samples as f64).sqrt();
    }
    reciprocity.reciprocal = reciprocity.max_abs_delta <= config.reciprocity_tolerance;

    let ports = (0..port_count)
        .map(|index| {
            let series = &runs[0].series[index];
            SPortMetadata {
                index,
                cell: series.cell,
                orientation: series.orientation,
                resistance_ohm: f64::from(series.resistance_ohm),
            }
        })
        .collect();

    Ok(SParameterResult {
        port_count,
        frequencies_ghz: frequencies_hz
            .into_iter()
            .map(|frequency| frequency / 1.0e9)
            .collect(),
        s,
        valid,
        ports,
        passivity,
        reciprocity,
        low_energy_columns,
        valid_columns,
    })
}

/// Extracts one S-matrix column `S[:, j]` from a single excitation run `j`.
pub fn extract_sparameter_column(
    config: &SParameterConfig,
    dt_s: f64,
    run: &ExcitationRun,
) -> Result<SParameterColumn, CoreError> {
    config.validate()?;
    validate_dt(dt_s)?;
    let port_count = run.series.len();
    if port_count == 0 || port_count > crate::port::MAX_PORTS {
        return Err(CoreError::InvalidParameter(format!(
            "S-parameter column needs 1..={} ports, got {port_count}",
            crate::port::MAX_PORTS
        )));
    }
    if run.excited_port >= port_count {
        return Err(CoreError::InvalidParameter(format!(
            "excitation run port {} is outside 0..{port_count}",
            run.excited_port
        )));
    }
    validate_run_shape(run, port_count)?;
    validate_equal_reference(std::slice::from_ref(run), port_count)?;

    let frequencies_hz = config.frequency_grid_hz();
    let freq_count = frequencies_hz.len();
    let z0 = f64::from(run.series[0].resistance_ohm);
    let mut incident = vec![Complex64::new(0.0, 0.0); freq_count];
    let mut outgoing = vec![Complex64::new(0.0, 0.0); freq_count * port_count];
    for (freq_index, &frequency_hz) in frequencies_hz.iter().enumerate() {
        for (port, series) in run.series.iter().enumerate() {
            let (wave_a, wave_b) = wave_phasors(series, dt_s, frequency_hz, z0);
            if port == run.excited_port {
                incident[freq_index] = wave_a;
            }
            outgoing[freq_index * port_count + port] = wave_b;
        }
    }

    let peak = incident
        .iter()
        .map(|value| value.norm())
        .fold(0.0_f64, f64::max);
    let cutoff = (peak * 10.0_f64.powf(config.min_incident_db / 20.0)).max(TINY_INCIDENT);
    let mut values = vec![Complex64::new(0.0, 0.0); freq_count * port_count];
    let mut valid = vec![false; freq_count * port_count];
    for (freq_index, &wave_a) in incident.iter().enumerate() {
        if !wave_a.norm().is_finite() || wave_a.norm() < cutoff {
            continue;
        }
        for port in 0..port_count {
            let index = freq_index * port_count + port;
            values[index] = outgoing[index] / wave_a;
            valid[index] = true;
        }
    }
    Ok(SParameterColumn {
        excited_port: run.excited_port,
        frequencies_ghz: frequencies_hz
            .into_iter()
            .map(|frequency| frequency / 1.0e9)
            .collect(),
        values,
        valid,
        incident,
    })
}

fn validate_dt(dt_s: f64) -> Result<(), CoreError> {
    if !dt_s.is_finite() || dt_s <= 0.0 {
        return Err(CoreError::InvalidParameter(format!(
            "dt_s must be finite and positive, got {dt_s}"
        )));
    }
    Ok(())
}

fn validate_run_shape(run: &ExcitationRun, port_count: usize) -> Result<usize, CoreError> {
    let mut sample_count: Option<usize> = None;
    for (port, series) in run.series.iter().enumerate() {
        if series.port != port {
            return Err(CoreError::InvalidParameter(format!(
                "waveform list index {port} contains port {}",
                series.port
            )));
        }
        if series.voltage.len() != series.current.len() {
            return Err(CoreError::InvalidParameter(format!(
                "port {port} voltage length {} differs from current length {}",
                series.voltage.len(),
                series.current.len()
            )));
        }
        if series.voltage.is_empty() {
            return Err(CoreError::InvalidParameter(format!(
                "port {port} waveform is empty"
            )));
        }
        let count = series.voltage.len();
        if let Some(expected) = sample_count {
            if count != expected {
                return Err(CoreError::InvalidParameter(format!(
                    "port {port} has {count} samples, expected {expected}"
                )));
            }
        } else {
            sample_count = Some(count);
        }
        if !series.resistance_ohm.is_finite() || series.resistance_ohm <= 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "port {port} reference impedance must be finite and positive, got {}",
                series.resistance_ohm
            )));
        }
        if series
            .voltage
            .iter()
            .chain(series.current.iter())
            .any(|value| !value.is_finite())
        {
            return Err(CoreError::InvalidParameter(format!(
                "port {port} waveform contains a non-finite sample"
            )));
        }
    }
    if run.series.len() != port_count {
        return Err(CoreError::InvalidParameter(
            "inconsistent port count across excitation runs".to_owned(),
        ));
    }
    sample_count.ok_or_else(|| {
        CoreError::InvalidParameter("excitation run contains no port waveforms".to_owned())
    })
}

fn validate_runs(runs: &[ExcitationRun], port_count: usize) -> Result<usize, CoreError> {
    let mut expected_samples: Option<usize> = None;
    for run in runs {
        if run.series.len() != port_count {
            return Err(CoreError::InvalidParameter(format!(
                "excitation run for port {} has {} ports, expected {port_count}",
                run.excited_port,
                run.series.len()
            )));
        }
        let samples = validate_run_shape(run, port_count)?;
        if let Some(expected) = expected_samples {
            if samples != expected {
                return Err(CoreError::InvalidParameter(format!(
                    "excitation run for port {} has {samples} samples, expected {expected}",
                    run.excited_port
                )));
            }
        } else {
            expected_samples = Some(samples);
        }
    }
    expected_samples.ok_or_else(|| {
        CoreError::InvalidParameter("S-parameter extraction requires excitation runs".to_owned())
    })
}

fn validate_equal_reference(runs: &[ExcitationRun], port_count: usize) -> Result<(), CoreError> {
    let first = f64::from(runs[0].series[0].resistance_ohm);
    for run in runs {
        for (port, series) in run.series.iter().enumerate() {
            let value = f64::from(series.resistance_ohm);
            if (value - first).abs() > 1.0e-6 * first.max(1.0) {
                return Err(CoreError::InvalidParameter(format!(
                    "port {port} reference impedance {value} ohm differs from port 0 ({first} ohm); \
                     Touchstone S-parameters require a common reference impedance"
                )));
            }
        }
    }
    if port_count == 0 {
        return Err(CoreError::InvalidParameter(
            "S-parameter extraction requires at least one port".to_owned(),
        ));
    }
    Ok(())
}

/// Computes normalized incident/outgoing wave phasors at one frequency.
fn wave_phasors(
    series: &PortSeries,
    dt_s: f64,
    frequency_hz: f64,
    z0: f64,
) -> (Complex64, Complex64) {
    let mut voltage = Complex64::new(0.0, 0.0);
    let mut current = Complex64::new(0.0, 0.0);
    let omega_dt = TAU * frequency_hz * dt_s;
    for (sample, (&v, &i)) in series.voltage.iter().zip(series.current.iter()).enumerate() {
        let phase = -omega_dt * sample as f64;
        let (sin, cos) = phase.sin_cos();
        let kernel = Complex64::new(cos, sin);
        voltage += kernel * f64::from(v);
        current += kernel * f64::from(i);
    }
    let scale = 0.5 / z0.sqrt();
    let a = (voltage + current * z0) * scale;
    let b = (voltage - current * z0) * scale;
    (a, b)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;

    fn assert_eps(actual: f64, expected: f64, epsilon: f64) {
        assert!(
            (actual - expected).abs() <= epsilon,
            "expected {expected} +/- {epsilon}, got {actual}"
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn synthetic_run(
        excited_port: usize,
        s_matrix: [[Complex64; 2]; 2],
        z0: f64,
        frequency_hz: f64,
        dt_s: f64,
        samples: usize,
        port_cells: [[u32; 3]; 2],
        orientation: [PortOrientation; 2],
    ) -> ExcitationRun {
        let omega = TAU * frequency_hz * dt_s;
        let mut voltage = [vec![0.0_f32; samples], vec![0.0_f32; samples]];
        let mut current = [vec![0.0_f32; samples], vec![0.0_f32; samples]];
        for n in 0..samples {
            let (sin, cos) = (omega * n as f64).sin_cos();
            let incident_phase = Complex64::new(cos, sin);
            for out_port in 0..2 {
                let a_out = if out_port == excited_port {
                    incident_phase
                } else {
                    Complex64::new(0.0, 0.0)
                };
                let b_out = s_matrix[out_port][excited_port] * incident_phase;
                let v = (a_out + b_out) * z0.sqrt();
                let i = (a_out - b_out) / z0.sqrt();
                voltage[out_port][n] = v.re as f32;
                current[out_port][n] = i.re as f32;
            }
        }
        let series = (0..2)
            .map(|port| PortSeries {
                port,
                cell: port_cells[port],
                orientation: orientation[port],
                resistance_ohm: z0 as f32,
                voltage: voltage[port].clone(),
                current: current[port].clone(),
            })
            .collect();
        ExcitationRun {
            excited_port,
            series,
        }
    }

    fn assert_close(actual: Complex64, expected: Complex64) {
        assert_eps(actual.re, expected.re, 1.0e-5);
        assert_eps(actual.im, expected.im, 1.0e-5);
    }

    #[test]
    fn synthetic_reciprocal_two_port_network_is_recovered() {
        let s11 = Complex64::new(0.20, -0.10);
        let s21 = Complex64::new(0.75, 0.25);
        let s22 = Complex64::new(-0.15, 0.05);
        let matrix = [[s11, s21], [s21, s22]];
        let z0 = 50.0;
        let dt = 25.0e-12;
        let samples = 400; // 10 ns window, exact 1 GHz harmonic
        let cells = [[10, 12, 12], [20, 12, 12]];
        let orientations = [PortOrientation::XPos, PortOrientation::XNeg];
        let runs = [
            synthetic_run(0, matrix, z0, 1.0e9, dt, samples, cells, orientations),
            synthetic_run(1, matrix, z0, 1.0e9, dt, samples, cells, orientations),
        ];
        let config = SParameterConfig::single_ghz(1.0).unwrap();
        let result = extract_sparameters(&config, dt, &runs).unwrap();
        assert_eq!(result.port_count, 2);
        assert_eq!(result.frequencies_ghz, vec![1.0]);
        assert_eq!(result.low_energy_columns, 0);
        assert_eq!(result.valid_columns, 2);
        assert_close(result.s11(0), s11);
        assert_close(result.s21(0), s21);
        assert_close(result.s12(0), s21);
        assert_close(result.s22(0), s22);
        assert_eq!(result.ports[0].cell, cells[0]);
        assert_eq!(result.ports[0].orientation, PortOrientation::XPos);
        assert_eq!(result.ports[1].orientation, PortOrientation::XNeg);
        assert!(result.passivity.passive);
        assert!(result.reciprocity.reciprocal);
        assert!(result.reciprocity.max_abs_delta < 1.0e-5);
        // |S11|^2 + |S21|^2 = 0.05 + 0.625 = 0.675.
        assert_eps(result.passivity.max_column_power, 0.675, 1.0e-4);
        assert_eps(result.reciprocity.rms_abs_delta, 0.0, 1.0e-5);
    }

    #[test]
    fn reference_impedance_scaling_preserves_s_parameters() {
        let s11 = Complex64::new(0.1, 0.2);
        let s21 = Complex64::new(0.6, -0.3);
        let matrix = [[s11, s21], [s21, Complex64::new(0.05, -0.05)]];
        let dt = 25.0e-12;
        let cells = [[10, 12, 12], [20, 12, 12]];
        let orientations = [PortOrientation::XPos, PortOrientation::XNeg];
        for z0 in [50.0, 75.0] {
            let runs = [
                synthetic_run(0, matrix, z0, 2.0e9, dt, 400, cells, orientations),
                synthetic_run(1, matrix, z0, 2.0e9, dt, 400, cells, orientations),
            ];
            let config = SParameterConfig::single_ghz(2.0).unwrap();
            let result = extract_sparameters(&config, dt, &runs).unwrap();
            assert_close(result.s11(0), s11);
            assert_close(result.s21(0), s21);
            assert_eps(result.ports[0].resistance_ohm, z0, 1.0e-9);
        }

        // Mismatched reference impedances are rejected.
        let mut runs = [
            synthetic_run(0, matrix, 50.0, 2.0e9, dt, 400, cells, orientations),
            synthetic_run(1, matrix, 50.0, 2.0e9, dt, 400, cells, orientations),
        ];
        runs[1].series[0].resistance_ohm = 75.0;
        let config = SParameterConfig::single_ghz(2.0).unwrap();
        assert!(extract_sparameters(&config, dt, &runs).is_err());
    }

    #[test]
    fn dc_and_low_energy_columns_are_flagged_and_zeroed() {
        let matrix = [
            [Complex64::new(0.1, 0.0), Complex64::new(0.5, 0.0)],
            [Complex64::new(0.5, 0.0), Complex64::new(0.1, 0.0)],
        ];
        let dt = 25.0e-12;
        let samples = 400;
        let cells = [[10, 12, 12], [20, 12, 12]];
        let orientations = [PortOrientation::XPos, PortOrientation::XNeg];
        // 2 GHz signal; evaluate at DC and 2 GHz. At DC the harmonic averages to 0.
        let runs = [
            synthetic_run(0, matrix, 50.0, 2.0e9, dt, samples, cells, orientations),
            synthetic_run(1, matrix, 50.0, 2.0e9, dt, samples, cells, orientations),
        ];
        let config = SParameterConfig::new_ghz(0.0, 2.0, 3).unwrap();
        let result = extract_sparameters(&config, dt, &runs).unwrap();
        assert_eq!(result.frequencies_ghz, vec![0.0, 1.0, 2.0]);
        // DC and the off-tone 1 GHz bin have negligible incident energy.
        assert!(!result.is_valid(0, 0, 0));
        assert!(!result.is_valid(1, 0, 0));
        assert_eq!(result.s11(0), Complex64::new(0.0, 0.0));
        assert!(result.is_valid(2, 0, 0));
        assert_close(result.s11(2), Complex64::new(0.1, 0.0));
        assert_close(result.s21(2), Complex64::new(0.5, 0.0));
        assert_eq!(result.low_energy_columns, 4); // DC and 1 GHz for two input ports
        assert_eq!(result.valid_columns, 2);
        assert!(result.passivity.passive);
    }

    #[test]
    fn non_passive_and_non_reciprocal_networks_are_detected() {
        let matrix = [
            [Complex64::new(0.2, 0.0), Complex64::new(1.2, 0.0)],
            [Complex64::new(0.4, 0.0), Complex64::new(0.1, 0.0)],
        ];
        let dt = 25.0e-12;
        let cells = [[10, 12, 12], [20, 12, 12]];
        let orientations = [PortOrientation::XPos, PortOrientation::XNeg];
        let runs = [
            synthetic_run(0, matrix, 50.0, 1.0e9, dt, 400, cells, orientations),
            synthetic_run(1, matrix, 50.0, 1.0e9, dt, 400, cells, orientations),
        ];
        let config = SParameterConfig::single_ghz(1.0).unwrap();
        let result = extract_sparameters(&config, dt, &runs).unwrap();
        assert!(!result.passivity.passive);
        assert_eps(result.passivity.max_column_power, 1.45, 1.0e-4);
        assert!(!result.reciprocity.reciprocal);
        assert_eps(result.reciprocity.max_abs_delta, 0.8, 1.0e-4);
    }

    #[test]
    fn single_excitation_column_matches_full_matrix() {
        let matrix = [
            [Complex64::new(0.2, -0.1), Complex64::new(0.75, 0.25)],
            [Complex64::new(0.75, 0.25), Complex64::new(-0.15, 0.05)],
        ];
        let dt = 25.0e-12;
        let cells = [[10, 12, 12], [20, 12, 12]];
        let orientations = [PortOrientation::XPos, PortOrientation::XNeg];
        let run0 = synthetic_run(0, matrix, 50.0, 1.0e9, dt, 400, cells, orientations);
        let run1 = synthetic_run(1, matrix, 50.0, 1.0e9, dt, 400, cells, orientations);
        let config = SParameterConfig::single_ghz(1.0).unwrap();
        let column = extract_sparameter_column(&config, dt, &run0).unwrap();
        assert_eq!(column.excited_port, 0);
        assert_eq!(column.values.len(), 2);
        assert_close(column.values[0], matrix[0][0]);
        assert_close(column.values[1], matrix[1][0]);
        let full = extract_sparameters(&config, dt, &[run0, run1]).unwrap();
        assert_close(column.values[0], full.s11(0));
        assert_close(column.values[1], full.s21(0));
    }

    #[test]
    fn missing_duplicate_and_malformed_runs_are_rejected() {
        let matrix = [
            [Complex64::new(0.0, 0.0), Complex64::new(0.5, 0.0)],
            [Complex64::new(0.5, 0.0), Complex64::new(0.0, 0.0)],
        ];
        let dt = 25.0e-12;
        let cells = [[10, 12, 12], [20, 12, 12]];
        let orientations = [PortOrientation::XPos, PortOrientation::XNeg];
        let run0 = synthetic_run(0, matrix, 50.0, 1.0e9, dt, 400, cells, orientations);
        let run1 = synthetic_run(1, matrix, 50.0, 1.0e9, dt, 400, cells, orientations);
        let config = SParameterConfig::single_ghz(1.0).unwrap();
        assert!(extract_sparameters(&config, dt, std::slice::from_ref(&run0)).is_err());
        assert!(extract_sparameters(&config, dt, &[run0.clone(), run0.clone()]).is_err());
        let mut malformed = run0.clone();
        malformed.series[0].voltage[3] = f32::NAN;
        assert!(extract_sparameters(&config, dt, &[malformed, run1.clone()]).is_err());
        let mut empty = run0;
        empty.series[1].voltage.clear();
        assert!(extract_sparameters(&config, dt, &[empty, run1]).is_err());
        assert!(extract_sparameters(&config, 0.0, &[]).is_err());
        assert!(SParameterConfig::new_ghz(-1.0, 1.0, 5).is_err());
        assert!(SParameterConfig::new_ghz(2.0, 1.0, 5).is_err());
        assert!(SParameterConfig::new_ghz(1.0, 2.0, 0).is_err());
    }
}
