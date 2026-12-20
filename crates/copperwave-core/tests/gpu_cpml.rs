//! Stage 2 CPML verification: GPU-vs-CPU reference on a small grid and a 3D
//! reflection measurement against a larger reference domain.

use copperwave_core::{
    BoundaryCondition, CpmlCoeffs, CpmlConfig, FdtdSolver, FieldComponent, GaussianPulse,
    GpuContext, Grid, MaterialGrid, MaterialId, SimParams, SolverConfig,
};

fn vulkan_context() -> Option<GpuContext> {
    match GpuContext::new_vulkan() {
        Ok(context) => Some(context),
        Err(error) => {
            eprintln!("skipping GPU test: Vulkan context unavailable ({error})");
            None
        }
    }
}

struct CpuPsi {
    hx_ez_y: Vec<f32>,
    hx_ey_z: Vec<f32>,
    hy_ex_z: Vec<f32>,
    hy_ez_x: Vec<f32>,
    hz_ey_x: Vec<f32>,
    hz_ex_y: Vec<f32>,
    ex_hz_y: Vec<f32>,
    ex_hy_z: Vec<f32>,
    ey_hx_z: Vec<f32>,
    ey_hz_x: Vec<f32>,
    ez_hy_x: Vec<f32>,
    ez_hx_y: Vec<f32>,
}

impl CpuPsi {
    fn zeros(len: usize) -> Self {
        Self {
            hx_ez_y: vec![0.0; len],
            hx_ey_z: vec![0.0; len],
            hy_ex_z: vec![0.0; len],
            hy_ez_x: vec![0.0; len],
            hz_ey_x: vec![0.0; len],
            hz_ex_y: vec![0.0; len],
            ex_hz_y: vec![0.0; len],
            ex_hy_z: vec![0.0; len],
            ey_hx_z: vec![0.0; len],
            ey_hz_x: vec![0.0; len],
            ez_hy_x: vec![0.0; len],
            ez_hx_y: vec![0.0; len],
        }
    }
}

/// H-node CPML depth: low cells 0..N-1, high cells extent-N..extent-1.
fn cpml_depth_h(coord: u32, extent: u32, cells: u32) -> Option<usize> {
    if coord < cells {
        Some(coord as usize)
    } else if coord >= extent - cells {
        Some((extent - 1 - coord) as usize)
    } else {
        None
    }
}

/// E-node CPML depth: low cells 1..N (coordinate 0 is the PEC backing),
/// high cells extent-N..extent-1.
fn cpml_depth_e(coord: u32, extent: u32, cells: u32) -> Option<usize> {
    if coord >= 1 && coord <= cells {
        Some((coord - 1) as usize)
    } else if coord >= extent - cells {
        Some((extent - 1 - coord) as usize)
    } else {
        None
    }
}

/// Direct full-grid CPML derivative used as an independent scalar reference.
#[inline]
fn cpml_derivative(
    deriv: f32,
    psi: &mut f32,
    depth: Option<usize>,
    coeffs: &[[f32; 4]; 32],
) -> f32 {
    if let Some(t) = depth {
        let entry = coeffs[t];
        let psi_new = entry[1] * *psi + entry[2] * deriv;
        *psi = psi_new;
        entry[0] * deriv + psi_new
    } else {
        deriv
    }
}

fn cpu_reference_cpml(
    grid: &Grid,
    materials: &MaterialGrid,
    config: &SolverConfig,
    samples: &[f32],
    source: [u32; 3],
) -> [Vec<f32>; 6] {
    let padded = grid.padded_cells() as usize;
    let sx = grid.sx as usize;
    let sxy = sx * grid.sy as usize;
    let mut fields: [Vec<f32>; 6] = std::array::from_fn(|_| vec![0.0f32; padded]);
    let mut psi = CpuPsi::zeros(padded);
    let coeffs: CpmlCoeffs = config
        .cpml
        .build_coeffs(config.dt_s(), config.dx_m)
        .unwrap();
    let n = config.cpml.cells;
    let ch = config.ch();
    let ce_base = config.ce_base();

    for &source_sample in samples {
        {
            let [ex, ey, ez, hx, hy, hz] = &mut fields;
            for z in 0..grid.nz {
                let dz = cpml_depth_h(z, grid.nz, n);
                for y in 0..grid.ny {
                    let dy = cpml_depth_h(y, grid.ny, n);
                    for x in 0..grid.nx {
                        let dx = cpml_depth_h(x, grid.nx, n);
                        let i = grid.field_index(x, y, z);

                        let ty_ez = cpml_derivative(
                            ez[i + sx] - ez[i],
                            &mut psi.hx_ez_y[i],
                            dy,
                            &coeffs.h_y,
                        );
                        let tz_ey = cpml_derivative(
                            ey[i + sxy] - ey[i],
                            &mut psi.hx_ey_z[i],
                            dz,
                            &coeffs.h_z,
                        );
                        hx[i] -= ch * (ty_ez - tz_ey);

                        let tz_ex = cpml_derivative(
                            ex[i + sxy] - ex[i],
                            &mut psi.hy_ex_z[i],
                            dz,
                            &coeffs.h_z,
                        );
                        let tx_ez = cpml_derivative(
                            ez[i + 1] - ez[i],
                            &mut psi.hy_ez_x[i],
                            dx,
                            &coeffs.h_x,
                        );
                        hy[i] -= ch * (tz_ex - tx_ez);

                        let tx_ey = cpml_derivative(
                            ey[i + 1] - ey[i],
                            &mut psi.hz_ey_x[i],
                            dx,
                            &coeffs.h_x,
                        );
                        let ty_ex = cpml_derivative(
                            ex[i + sx] - ex[i],
                            &mut psi.hz_ex_y[i],
                            dy,
                            &coeffs.h_y,
                        );
                        hz[i] -= ch * (tx_ey - ty_ex);
                    }
                }
            }
        }

        {
            let [ex, ey, ez, hx, hy, hz] = &mut fields;
            for z in 0..grid.nz {
                let dz = cpml_depth_e(z, grid.nz, n);
                for y in 0..grid.ny {
                    let dy = cpml_depth_e(y, grid.ny, n);
                    for x in 0..grid.nx {
                        let dx = cpml_depth_e(x, grid.nx, n);
                        let i = grid.field_index(x, y, z);
                        let material = materials.get(x, y, z).unwrap();
                        if material == MaterialId::Pec {
                            ex[i] = 0.0;
                            ey[i] = 0.0;
                            ez[i] = 0.0;
                            continue;
                        }
                        let ce_local = ce_base / material.eps_r();

                        let ty_hz = cpml_derivative(
                            hz[i] - hz[i - sx],
                            &mut psi.ex_hz_y[i],
                            dy,
                            &coeffs.e_y,
                        );
                        let tz_hy = cpml_derivative(
                            hy[i] - hy[i - sxy],
                            &mut psi.ex_hy_z[i],
                            dz,
                            &coeffs.e_z,
                        );
                        ex[i] += ce_local * (ty_hz - tz_hy);

                        let tz_hx = cpml_derivative(
                            hx[i] - hx[i - sxy],
                            &mut psi.ey_hx_z[i],
                            dz,
                            &coeffs.e_z,
                        );
                        let tx_hz = cpml_derivative(
                            hz[i] - hz[i - 1],
                            &mut psi.ey_hz_x[i],
                            dx,
                            &coeffs.e_x,
                        );
                        ey[i] += ce_local * (tz_hx - tx_hz);

                        let tx_hy = cpml_derivative(
                            hy[i] - hy[i - 1],
                            &mut psi.ez_hy_x[i],
                            dx,
                            &coeffs.e_x,
                        );
                        let ty_hx = cpml_derivative(
                            hx[i] - hx[i - sx],
                            &mut psi.ez_hx_y[i],
                            dy,
                            &coeffs.e_y,
                        );
                        ez[i] += ce_local * (tx_hy - ty_hx);

                        if [x, y, z] == source {
                            ez[i] += source_sample;
                        }
                        if x == 0 {
                            ey[i] = 0.0;
                            ez[i] = 0.0;
                        }
                        if y == 0 {
                            ex[i] = 0.0;
                            ez[i] = 0.0;
                        }
                        if z == 0 {
                            ex[i] = 0.0;
                            ey[i] = 0.0;
                        }
                    }
                }
            }
        }
    }
    fields
}

#[test]
fn gpu_cpml_matches_cpu_reference_with_mixed_materials() {
    let Some(gpu) = vulkan_context() else {
        return;
    };

    let grid = Grid::new(18, 16, 12).unwrap();
    let mut materials = MaterialGrid::vacuum(&grid);
    // FR-4 block crosses the low-x and low-z CPML interfaces.
    materials
        .fill_box([0, 4, 2], [6, 10, 9], MaterialId::Fr4)
        .unwrap();
    // PEC block sits inside the high-x / high-z CPML corners.
    materials
        .fill_box([11, 2, 8], [17, 14, 12], MaterialId::Pec)
        .unwrap();

    let mut config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    config.boundary = BoundaryCondition::Cpml;
    config.cpml = CpmlConfig {
        cells: 3,
        ..Default::default()
    };

    let source = [8, 7, 5];
    let pulse = GaussianPulse::new(30.0e9, 4.0, 1.0).unwrap();
    let steps = 22u32;
    let samples = pulse.schedule(steps, config.dt_s());

    let solver = FdtdSolver::new(&gpu, grid, &materials, &config, steps as usize).unwrap();
    let base = SimParams::for_step(&grid, config.ce_base(), config.ch(), source, 0.0);
    let params: Vec<SimParams> = samples
        .iter()
        .map(|&source_ez| SimParams { source_ez, ..base })
        .collect();
    solver.upload_params(&params).unwrap();
    solver.run_range(0, steps).unwrap();

    let reference = cpu_reference_cpml(&grid, &materials, &config, &samples, source);
    for component in FieldComponent::ALL {
        let gpu_field = solver.read_field(component).unwrap();
        let cpu_field = &reference[component.index()];
        let mut max_abs_diff = 0.0f32;
        let mut max_abs_value = 0.0f32;
        for (&gpu_value, &cpu_value) in gpu_field.iter().zip(cpu_field) {
            assert!(
                gpu_value.is_finite(),
                "CPML {component:?} contains non-finite value {gpu_value}"
            );
            max_abs_diff = max_abs_diff.max((gpu_value - cpu_value).abs());
            max_abs_value = max_abs_value.max(cpu_value.abs());
        }
        let tolerance = 3.0e-5 * max_abs_value.max(1.0);
        assert!(
            max_abs_value > 1.0e-5,
            "CPML {component:?} reference field is unexpectedly small: {max_abs_value}"
        );
        assert!(
            max_abs_diff <= tolerance,
            "CPML {component:?} mismatch: max |GPU - CPU| = {max_abs_diff} \
             (field max {max_abs_value}, tolerance {tolerance})"
        );
    }

    // PEC voxels inside CPML must remain clamped.
    let ez = solver.read_ez().unwrap();
    for z in 8..12 {
        for y in 2..14 {
            for x in 11..17 {
                assert_eq!(
                    ez[grid.field_index(x, y, z)],
                    0.0,
                    "Ez leaked into PEC CPML voxel ({x}, {y}, {z})"
                );
            }
        }
    }
}

/// Runs a solver one step at a time and records Ez at a single probe cell.
fn record_probe_series(solver: &FdtdSolver, grid: &Grid, probe: [u32; 3], steps: u32) -> Vec<f32> {
    let probe_index = grid.field_index(probe[0], probe[1], probe[2]);
    let mut series = Vec::with_capacity(steps as usize);
    for step in 0..steps {
        solver.run_range(step as usize, 1).unwrap();
        let ez = solver.read_ez().unwrap();
        series.push(ez[probe_index]);
    }
    series
}

#[test]
fn cpml_3d_reflection_below_minus_60_db() {
    let Some(gpu) = vulkan_context() else {
        return;
    };

    let dt = SolverConfig::default().dt_s();
    // A pulse whose spectrum actually peaks near 8 GHz (tau = 20 steps,
    // t0 = 60). With walls 40 cells away the large reference box stays
    // reflection-free until the leading edge of the wall echo arrives around
    // step 166, so 140 steps gives a clean free-space window after the CPML
    // interface reflection and its residual wake have passed the probe.
    let pulse = GaussianPulse::new(8.0e9, 20.0, 1.0).unwrap();
    let steps = 140u32;
    let samples = pulse.schedule(steps, dt);

    // Small CPML-terminated box: 40^3 with 10-cell absorber on every face,
    // leaving a 20^3 physical core. Source at center, probe 7 cells to +x.
    let small_grid = Grid::new(40, 40, 40).unwrap();
    let small_materials = MaterialGrid::vacuum(&small_grid);
    let mut cpml_config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    cpml_config.boundary = BoundaryCondition::Cpml;
    cpml_config.cpml = CpmlConfig::default();
    let small_source = [20, 20, 20];
    let small_probe = [27, 20, 20];
    let small_solver = FdtdSolver::new(
        &gpu,
        small_grid,
        &small_materials,
        &cpml_config,
        steps as usize,
    )
    .unwrap();
    let small_base = SimParams::for_step(
        &small_grid,
        cpml_config.ce_base(),
        cpml_config.ch(),
        small_source,
        0.0,
    );
    let small_params: Vec<SimParams> = samples
        .iter()
        .map(|&source_ez| SimParams {
            source_ez,
            ..small_base
        })
        .collect();
    small_solver.upload_params(&small_params).unwrap();
    let e_cpml = record_probe_series(&small_solver, &small_grid, small_probe, steps);

    // Large reference box: 80^3 rigid PEC walls. The leading wall echo cannot
    // reach the probe before about step 166 (source -> wall -> probe is 80.3
    // cells, about 146 steps at S = 0.95, after the pulse starts near step 20),
    // so 140 steps is a free-space reference.
    let reference_grid = Grid::new(80, 80, 80).unwrap();
    let reference_materials = MaterialGrid::vacuum(&reference_grid);
    let reference_config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    let reference_source = [40, 40, 40];
    let reference_probe = [47, 40, 40];
    let reference_solver = FdtdSolver::new(
        &gpu,
        reference_grid,
        &reference_materials,
        &reference_config,
        steps as usize,
    )
    .unwrap();
    let reference_base = SimParams::for_step(
        &reference_grid,
        reference_config.ce_base(),
        reference_config.ch(),
        reference_source,
        0.0,
    );
    let reference_params: Vec<SimParams> = samples
        .iter()
        .map(|&source_ez| SimParams {
            source_ez,
            ..reference_base
        })
        .collect();
    reference_solver.upload_params(&reference_params).unwrap();
    let e_reference =
        record_probe_series(&reference_solver, &reference_grid, reference_probe, steps);

    let mut peak_reference = 0.0f32;
    let mut max_abs_error = 0.0f32;
    let mut max_error_step = 0usize;
    let mut late_error_energy = 0.0f64;
    let mut late_samples = 0usize;
    for (index, (&cpml, &reference)) in e_cpml.iter().zip(e_reference.iter()).enumerate() {
        let error = (cpml - reference).abs();
        peak_reference = peak_reference.max(reference.abs());
        if error > max_abs_error {
            max_abs_error = error;
            max_error_step = index;
        }
        if index >= 90 {
            late_error_energy += f64::from(error) * f64::from(error);
            late_samples += 1;
        }
    }
    eprintln!(
        "max error at step {max_error_step}: cpml={:+.4e} ref={:+.4e} err={max_abs_error:.4e}",
        e_cpml[max_error_step], e_reference[max_error_step]
    );
    assert!(peak_reference > 1.0e-4, "reference probe signal too small");

    let peak_reflection_db = 20.0 * (max_abs_error / peak_reference).max(1.0e-12).log10();
    let late_rms = (late_error_energy / late_samples as f64).sqrt() as f32;
    let late_reflection_db = 20.0 * (late_rms / peak_reference).max(1.0e-12).log10();
    eprintln!(
        "CPML 3D reflection: peak = {peak_reflection_db:.2} dB, late-window RMS = {late_reflection_db:.2} dB \
         (peak |E_ref| = {peak_reference:.4e}, max |delta E| = {max_abs_error:.4e})"
    );
    assert!(
        peak_reflection_db <= -60.0,
        "CPML peak 3D reflection {peak_reflection_db:.2} dB exceeds -60 dB"
    );
    assert!(
        late_reflection_db <= -60.0,
        "CPML late-window RMS reflection {late_reflection_db:.2} dB exceeds -60 dB"
    );
}
