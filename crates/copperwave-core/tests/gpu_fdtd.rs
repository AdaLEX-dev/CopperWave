//! End-to-end GPU checks for the Stage 1 WGSL kernels.
//!
//! These tests require a Vulkan adapter. When no Vulkan device is available
//! they return early with a diagnostic, so CPU-only CI hosts can still run the
//! rest of the test suite.

use copperwave_core::{
    FdtdSolver, FieldComponent, GaussianPulse, GpuContext, Grid, MaterialGrid, MaterialId,
    SimParams, SolverConfig,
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

#[test]
fn gpu_matches_cpu_reference_on_small_grid() {
    let Some(gpu) = vulkan_context() else {
        return;
    };

    let grid = Grid::new(10, 9, 7).unwrap();
    let mut materials = MaterialGrid::vacuum(&grid);
    // An off-axis PEC block breaks z-translation symmetry, so scattering
    // excites all six field components including Hz, which is identically
    // zero for the bare z-directed dipole in a rectangular cavity.
    materials
        .fill_box([6, 2, 1], [8, 7, 5], MaterialId::Pec)
        .unwrap();
    // An FR-4 block beside the source checks the material-dependent
    // permittivity scaling in the E update as well.
    materials
        .fill_box([1, 5, 2], [5, 8, 6], MaterialId::Fr4)
        .unwrap();
    let config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    let pulse = GaussianPulse::new(50.0e9, 4.0, 1.0).unwrap();
    let dt = config.dt_s();
    let source = [3, 4, 3];
    let steps = 28u32;

    let solver = FdtdSolver::new(&gpu, grid, &materials, &config, steps as usize).unwrap();
    let base = SimParams::for_step(&grid, config.ce_base(), config.ch(), source, 0.0);
    let samples = pulse.schedule(steps, dt);
    let params: Vec<SimParams> = samples
        .iter()
        .map(|&source_ez| SimParams { source_ez, ..base })
        .collect();
    solver.upload_params(&params).unwrap();
    solver.run_range(0, steps).unwrap();

    // Bit-for-bit floating-point agreement is not expected because GPU FMA
    // contraction differs from scalar host code, so compare with a tight
    // relative/absolute tolerance instead.
    let ce = config.ce_base();
    let ch = config.ch();
    let padded = grid.padded_cells() as usize;
    let sx = grid.sx as usize;
    let sxy = sx * grid.sy as usize;
    let mut reference: [Vec<f32>; 6] = std::array::from_fn(|_| vec![0.0f32; padded]);

    for &source_sample in &samples {
        let [ex, ey, ez, hx, hy, hz] = &mut reference;
        for z in 0..grid.nz {
            for y in 0..grid.ny {
                for x in 0..grid.nx {
                    let i = grid.field_index(x, y, z);
                    hx[i] -= ch * ((ez[i + sx] - ez[i]) - (ey[i + sxy] - ey[i]));
                    hy[i] -= ch * ((ex[i + sxy] - ex[i]) - (ez[i + 1] - ez[i]));
                    hz[i] -= ch * ((ey[i + 1] - ey[i]) - (ex[i + sx] - ex[i]));
                }
            }
        }
        for z in 0..grid.nz {
            for y in 0..grid.ny {
                for x in 0..grid.nx {
                    let i = grid.field_index(x, y, z);
                    let material = materials.get(x, y, z).unwrap();
                    if material == MaterialId::Pec {
                        ex[i] = 0.0;
                        ey[i] = 0.0;
                        ez[i] = 0.0;
                        continue;
                    }
                    let ce_local = if material == MaterialId::Fr4 {
                        ce / 4.4
                    } else {
                        ce
                    };
                    ex[i] += ce_local * ((hz[i] - hz[i - sx]) - (hy[i] - hy[i - sxy]));
                    ey[i] += ce_local * ((hx[i] - hx[i - sxy]) - (hz[i] - hz[i - 1]));
                    ez[i] += ce_local * ((hy[i] - hy[i - 1]) - (hx[i] - hx[i - sx]));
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

    for component in FieldComponent::ALL {
        let gpu_field = solver.read_field(component).unwrap();
        let cpu_field = &reference[component.index()];
        let mut max_abs_diff = 0.0f32;
        let mut max_abs_value = 0.0f32;
        for (&gpu_value, &cpu_value) in gpu_field.iter().zip(cpu_field) {
            assert!(
                gpu_value.is_finite(),
                "{component:?} contains non-finite value {gpu_value}"
            );
            max_abs_diff = max_abs_diff.max((gpu_value - cpu_value).abs());
            max_abs_value = max_abs_value.max(cpu_value.abs());
        }
        let tolerance = 2.0e-5 * max_abs_value.max(1.0);
        assert!(
            max_abs_value > 5.0e-5,
            "{component:?} reference field is unexpectedly small: {max_abs_value}"
        );
        assert!(
            max_abs_diff <= tolerance,
            "{component:?} mismatch: max |GPU - CPU| = {max_abs_diff} (field max {max_abs_value}, tolerance {tolerance})"
        );
    }
}

#[test]
fn pec_voxels_clamp_electric_fields_and_walls_hold() {
    let Some(gpu) = vulkan_context() else {
        return;
    };

    let grid = Grid::new(16, 16, 10).unwrap();
    let mut materials = MaterialGrid::vacuum(&grid);
    let pec_min = [11, 5, 2];
    let pec_max = [14, 11, 8];
    materials
        .fill_box(pec_min, pec_max, MaterialId::Pec)
        .unwrap();

    let config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    let pulse = GaussianPulse::new(25.0e9, 10.0, 1.0).unwrap();
    let steps = 90u32;
    let source = grid.center();
    let solver = FdtdSolver::new(&gpu, grid, &materials, &config, steps as usize).unwrap();
    let base = SimParams::for_step(&grid, config.ce_base(), config.ch(), source, 0.0);
    let params: Vec<SimParams> = pulse
        .schedule(steps, config.dt_s())
        .into_iter()
        .map(|source_ez| SimParams { source_ez, ..base })
        .collect();
    solver.upload_params(&params).unwrap();
    solver.run_range(0, steps).unwrap();

    let ez = solver.read_ez().unwrap();
    let ex = solver.read_field(FieldComponent::Ex).unwrap();
    let ey = solver.read_field(FieldComponent::Ey).unwrap();
    assert!(ez.iter().all(|value| value.is_finite()));

    // Every electric component inside stamped copper must be identically zero,
    // even after the radiated wave has reached and wrapped around the block.
    for z in pec_min[2]..pec_max[2] {
        for y in pec_min[1]..pec_max[1] {
            for x in pec_min[0]..pec_max[0] {
                let i = grid.field_index(x, y, z);
                assert_eq!(ex[i], 0.0, "Ex leaked into PEC cell ({x}, {y}, {z})");
                assert_eq!(ey[i], 0.0, "Ey leaked into PEC cell ({x}, {y}, {z})");
                assert_eq!(ez[i], 0.0, "Ez leaked into PEC cell ({x}, {y}, {z})");
            }
        }
    }

    // The wave must actually exist in the vacuum region before the copper
    // block, otherwise the zero checks above would be vacuous.
    let probe = grid.field_index(10, 8, 5);
    assert!(
        ez[probe].abs() > 1.0e-3,
        "vacuum probe before PEC block is unexpectedly quiet: {}",
        ez[probe]
    );

    // Low-side PEC walls clamp tangential Ez on the x=0 and y=0 planes.
    for z in 0..grid.nz {
        for y in 0..grid.ny {
            assert_eq!(ez[grid.field_index(0, y, z)], 0.0);
        }
        for x in 0..grid.nx {
            assert_eq!(ez[grid.field_index(x, 0, z)], 0.0);
        }
    }
}
