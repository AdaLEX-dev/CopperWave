//! Roden-Gedney convolutional PML configuration and compact coefficient tables.
//!
//! Only 1D coefficient LUTs of `cells` entries per axis and per field family
//! are stored in a small uniform buffer. The 12 auxiliary `psi` fields are kept
//! in face-only storage slabs managed by `FdtdSolver`; no full-grid `psi`
//! arrays are allocated.
//!
//! The electric and magnetic CPML profiles are staggered by half a cell to
//! match the Yee lattice: for face-depth index `t = 0..N-1` counted from the
//! outer boundary, the H-update profile uses `rho_h = (N - t) / N` while the
//! E-update profile uses `rho_e = (N - t - 0.5) / N`. E-face low slabs cover
//! coordinates `1..=N` (coordinate 0 is the rigid PEC backing); H-face low
//! slabs cover `0..N-1`; high slabs cover `extent-N..=extent-1` for both.

use bytemuck::{Pod, Zeroable};

use crate::constants::{EPS0, MU0};
use crate::error::CoreError;

/// Maximum supported CPML thickness in cells (size of the coefficient LUTs).
pub const MAX_CPML_CELLS: usize = 32;

/// Number of auxiliary `psi` slabs per face side: two H terms and two E terms.
pub const CPML_PSI_TERMS_PER_FACE: usize = 4;

/// Number of logical CPML faces surrounding the physical core domain.
pub const CPML_FACE_COUNT: usize = 6;

/// Global boundary treatment selected for a solver instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoundaryCondition {
    /// Rigid PEC cavity walls, identical to the Stage 1 baseline.
    Pec,
    /// Face-only Roden-Gedney CFS-CPML backed by the outer PEC walls.
    Cpml,
}

/// Parameters of the polynomial-graded CFS-CPML absorber.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CpmlConfig {
    /// Layer thickness in cells on each of the six faces of the interior grid.
    pub cells: u32,
    /// Polynomial grading order `m` for sigma and kappa.
    pub order: u32,
    /// Theoretical normal-incidence reflection used to derive `sigma_max`.
    pub reflection: f64,
    /// Maximum coordinate stretching `kappa_max` at the outer boundary.
    pub kappa_max: f64,
    /// CFS frequency-shift parameter `alpha_max` in S/m at the inner interface.
    pub alpha_max: f64,
}

impl Default for CpmlConfig {
    fn default() -> Self {
        Self {
            cells: 10,
            order: 3,
            reflection: 1.0e-8,
            kappa_max: 5.0,
            alpha_max: 0.05,
        }
    }
}

impl CpmlConfig {
    /// Validates all CPML parameters.
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.cells == 0 || self.cells as usize > MAX_CPML_CELLS {
            return Err(CoreError::InvalidParameter(format!(
                "cpml.cells must be in 1..={MAX_CPML_CELLS}, got {}",
                self.cells
            )));
        }
        if self.order == 0 || self.order > 8 {
            return Err(CoreError::InvalidParameter(format!(
                "cpml.order must be in 1..=8, got {}",
                self.order
            )));
        }
        if !self.reflection.is_finite() || self.reflection <= 0.0 || self.reflection >= 1.0 {
            return Err(CoreError::InvalidParameter(format!(
                "cpml.reflection must lie in (0, 1), got {}",
                self.reflection
            )));
        }
        if !self.kappa_max.is_finite() || self.kappa_max < 1.0 {
            return Err(CoreError::InvalidParameter(format!(
                "cpml.kappa_max must be finite and >= 1, got {}",
                self.kappa_max
            )));
        }
        if !self.alpha_max.is_finite() || self.alpha_max < 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "cpml.alpha_max must be finite and >= 0, got {}",
                self.alpha_max
            )));
        }
        Ok(())
    }

    /// Maximum conductivity `sigma_max` in S/m for the given cell size.
    pub fn sigma_max(&self, dx_m: f64) -> f64 {
        let eta0 = (MU0 / EPS0).sqrt();
        let spectral = f64::from(self.order + 1) * (-self.reflection.ln());
        spectral / (2.0 * eta0 * f64::from(self.cells) * dx_m)
    }

    /// Builds the per-depth-limit coefficient LUTs uploaded to the GPU.
    ///
    /// Index `t` counts CPML cells from the outer wall (`t = 0` outermost,
    /// `t = cells - 1` innermost). Electric (`e_*`) and magnetic (`h_*`) LUTs
    /// use the staggered profiles `rho_e = (N - t - 0.5) / N` and
    /// `rho_h = (N - t) / N`. Each entry stores `[1/kappa, b, c, 0]` with
    ///
    /// `b = exp(-(sigma/kappa + alpha) * dt / eps0)`
    /// `c = sigma / (sigma*kappa + kappa^2*alpha) * (b - 1)`
    ///
    /// and `alpha = alpha_max * (1 - rho)`. The same vacuum-matched profiles
    /// are stored along x, y and z because the grid is uniform; FR-4 cells
    /// apply them with their reduced `ce`, and PEC cells keep E clamped to zero.
    pub fn build_coeffs(&self, dt_s: f64, dx_m: f64) -> Result<CpmlCoeffs, CoreError> {
        self.validate()?;
        if !dt_s.is_finite() || dt_s <= 0.0 || !dx_m.is_finite() || dx_m <= 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "invalid CPML discretization dt={dt_s}, dx={dx_m}"
            )));
        }

        let n = self.cells as usize;
        let cells_f = f64::from(self.cells);
        let sigma_max = self.sigma_max(dx_m);
        let order = f64::from(self.order);
        let dt_over_eps0 = dt_s / EPS0;

        let make_lut = |stagger: f64| {
            let mut axis = [[0.0f32; 4]; MAX_CPML_CELLS];
            for (t, entry) in axis.iter_mut().take(n).enumerate() {
                // Cell-centered depth from the outer PEC wall in cells.
                let rho = (cells_f - t as f64 - stagger) / cells_f;
                let graded = rho.powf(order);
                let sigma = sigma_max * graded;
                let kappa = 1.0 + (self.kappa_max - 1.0) * graded;
                let alpha = self.alpha_max * (1.0 - rho);
                let b = (-(sigma / kappa + alpha) * dt_over_eps0).exp();
                let denom = sigma * kappa + kappa * kappa * alpha;
                let c = if denom > 0.0 {
                    (sigma / denom) * (b - 1.0)
                } else {
                    0.0
                };
                *entry = [(1.0 / kappa) as f32, b as f32, c as f32, 0.0];
            }
            axis
        };

        let e_lut = make_lut(0.5);
        let h_lut = make_lut(0.0);
        Ok(CpmlCoeffs {
            e_x: e_lut,
            e_y: e_lut,
            e_z: e_lut,
            h_x: h_lut,
            h_y: h_lut,
            h_z: h_lut,
        })
    }
}

/// Uniform block of per-axis CPML LUTs, layout-identical to WGSL `CpmlCoeffs`.
///
/// Six arrays (electric/magnetic x three axes) of 32 `vec4<f32>` entries =
/// 3072 bytes. Only the first `CpmlConfig::cells` entries are populated.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct CpmlCoeffs {
    /// Electric-profile x-axis LUT (used by E boundary slabs).
    pub e_x: [[f32; 4]; MAX_CPML_CELLS],
    /// Electric-profile y-axis LUT.
    pub e_y: [[f32; 4]; MAX_CPML_CELLS],
    /// Electric-profile z-axis LUT.
    pub e_z: [[f32; 4]; MAX_CPML_CELLS],
    /// Magnetic-profile x-axis LUT (used by H boundary slabs).
    pub h_x: [[f32; 4]; MAX_CPML_CELLS],
    /// Magnetic-profile y-axis LUT.
    pub h_y: [[f32; 4]; MAX_CPML_CELLS],
    /// Magnetic-profile z-axis LUT.
    pub h_z: [[f32; 4]; MAX_CPML_CELLS],
}

/// Sizes and float offsets of the compact face-only `psi` storage.
///
/// Layout in floats:
/// ```text
/// x low  [4 slabs: H terms 0..1, E terms 2..3]     offset 0
/// x high [4 slabs]                                 offset 4*size_x
/// y low  [4 slabs]                                 offset 8*size_x
/// y high [4 slabs]                                 offset 8*size_x + 4*size_y
/// z low  [4 slabs]                                 offset 8*size_x + 8*size_y
/// z high [4 slabs]                                 offset 8*size_x + 8*size_y + 4*size_z
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpmlPsiLayout {
    /// CPML thickness in cells.
    pub cells: u32,
    /// Elements in one x-face slab (`cells * ny * nz`).
    pub size_x: u64,
    /// Elements in one y-face slab (`cells * nx * nz`).
    pub size_y: u64,
    /// Elements in one z-face slab (`cells * nx * ny`).
    pub size_z: u64,
    /// Total number of FP32 auxiliary elements across all 24 slabs.
    pub total_floats: u64,
    /// Total bytes of the compact `psi` storage buffer.
    pub total_bytes: u64,
}

impl CpmlPsiLayout {
    /// Computes the compact layout for a padded-grid geometry.
    pub fn new(nx: u32, ny: u32, nz: u32, cells: u32) -> Result<Self, CoreError> {
        let n = u64::from(cells);
        let size_x = n
            .checked_mul(u64::from(ny))
            .and_then(|v| v.checked_mul(u64::from(nz)))
            .ok_or_else(|| CoreError::InvalidParameter("CPML x-slab size overflow".to_owned()))?;
        let size_y = n
            .checked_mul(u64::from(nx))
            .and_then(|v| v.checked_mul(u64::from(nz)))
            .ok_or_else(|| CoreError::InvalidParameter("CPML y-slab size overflow".to_owned()))?;
        let size_z = n
            .checked_mul(u64::from(nx))
            .and_then(|v| v.checked_mul(u64::from(ny)))
            .ok_or_else(|| CoreError::InvalidParameter("CPML z-slab size overflow".to_owned()))?;
        let total_floats = size_x
            .checked_add(size_y)
            .and_then(|v| v.checked_add(size_z))
            .and_then(|v| v.checked_mul(8))
            .filter(|v| *v <= u64::from(u32::MAX))
            .ok_or_else(|| {
                CoreError::InvalidParameter("CPML psi layout exceeds 32-bit indexing".to_owned())
            })?;
        let total_bytes = total_floats
            .checked_mul(4)
            .ok_or_else(|| CoreError::InvalidParameter("CPML psi byte size overflow".to_owned()))?;
        Ok(Self {
            cells,
            size_x,
            size_y,
            size_z,
            total_floats,
            total_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn default_config_matches_stage2_specification() {
        let config = CpmlConfig::default();
        assert_eq!(config.cells, 10);
        assert_eq!(config.order, 3);
        assert_eq!(config.reflection, 1.0e-8);
        assert_eq!(config.kappa_max, 5.0);
        assert_eq!(config.alpha_max, 0.05);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn coefficient_block_is_3072_bytes() {
        assert_eq!(size_of::<CpmlCoeffs>(), 6 * 32 * 16);
        assert_eq!(offset_of!(CpmlCoeffs, e_x), 0);
        assert_eq!(offset_of!(CpmlCoeffs, e_y), 32 * 16);
        assert_eq!(offset_of!(CpmlCoeffs, h_x), 3 * 32 * 16);
        assert_eq!(offset_of!(CpmlCoeffs, h_z), 5 * 32 * 16);
    }

    #[test]
    fn coefficients_are_finite_and_staggered() {
        let config = CpmlConfig::default();
        let dt = 1.829_541_541_469_147e-12;
        let coeffs = config.build_coeffs(dt, 1.0e-3).unwrap();
        let n = config.cells as usize;
        for (name, axis) in [
            ("e_x", &coeffs.e_x),
            ("e_y", &coeffs.e_y),
            ("e_z", &coeffs.e_z),
            ("h_x", &coeffs.h_x),
            ("h_y", &coeffs.h_y),
            ("h_z", &coeffs.h_z),
        ] {
            for entry in axis.iter().take(n) {
                assert!(entry.iter().all(|v| v.is_finite()), "{name} non-finite");
                assert!(entry[0] > 0.0 && entry[0] <= 1.0, "{name} 1/kappa range");
                assert!(entry[1] > 0.0 && entry[1] <= 1.0, "{name} b range");
                assert!(entry[2] <= 0.0, "{name} c must be non-positive");
            }
            for entry in axis.iter().skip(n) {
                assert_eq!(*entry, [0.0; 4]);
            }
            // Outermost cells are damped the most; kappa_inv shrinks outward.
            assert!(axis[0][1] < axis[n - 1][1], "{name} b grading");
            assert!(axis[0][0] < axis[n - 1][0], "{name} kappa grading");
        }
        // Electric and magnetic profiles are staggered by half a cell: the E
        // profile at depth t equals the H profile at depth t + 0.5 cells, so
        // it lies between H[t] and H[t+1] -> weaker damping than H[t].
        assert_eq!(coeffs.e_x, coeffs.e_y);
        assert_eq!(coeffs.e_y, coeffs.e_z);
        assert_eq!(coeffs.h_x, coeffs.h_y);
        assert_eq!(coeffs.h_y, coeffs.h_z);
        assert!(coeffs.e_x[0][1] > coeffs.h_x[0][1]);
        assert!(coeffs.h_x[0][1] < 0.99);
    }

    #[test]
    fn invalid_cpml_parameters_are_rejected() {
        let bad = CpmlConfig {
            cells: 0,
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        let bad = CpmlConfig {
            cells: 33,
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        let bad = CpmlConfig {
            order: 0,
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        let bad = CpmlConfig {
            reflection: 1.0,
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        let bad = CpmlConfig {
            kappa_max: 0.5,
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        let bad = CpmlConfig {
            alpha_max: -1.0,
            ..Default::default()
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn default_face_only_layout_is_ten_mebibytes() {
        let layout = CpmlPsiLayout::new(128, 128, 64, 10).unwrap();
        assert_eq!(layout.size_x, 10 * 128 * 64);
        assert_eq!(layout.size_y, 10 * 128 * 64);
        assert_eq!(layout.size_z, 10 * 128 * 128);
        assert_eq!(layout.total_floats, 8 * (81_920 + 81_920 + 163_840));
        assert_eq!(layout.total_floats, 2_621_440);
        assert_eq!(layout.total_bytes, 10_485_760);
    }
}
