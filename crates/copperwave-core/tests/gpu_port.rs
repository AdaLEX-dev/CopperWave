//! Stage 2 lumped-port verification on the GPU: two-port descriptor execution
//! (one excited, one matched-terminated), V/I waveform sanity, discrete
//! Thevenin/Ampere impedance identity, and CPML energy decay.

use copperwave_core::{
    BoundaryCondition, CpmlConfig, FdtdSolver, GaussianPulse, GpuContext, Grid, MaterialGrid,
    PortConfig, PortOrientation, SimParams, SolverConfig,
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

fn rms(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = values.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    (sum_sq / values.len() as f64).sqrt() as f32
}

#[test]
fn lumped_ports_record_waveforms_and_satisfy_thevenin_ampere_identity() {
    let Some(gpu) = vulkan_context() else {
        return;
    };

    let grid = Grid::new(64, 64, 48).unwrap();
    let materials = MaterialGrid::vacuum(&grid);
    let mut config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    config.boundary = BoundaryCondition::Cpml;
    config.cpml = CpmlConfig::default();

    let pulse = GaussianPulse::new(6.0e9, 40.0, 1.0).unwrap();
    let steps = 500u32;
    let samples = pulse.schedule(steps, config.dt_s());

    // Port 0 is driven; port 1 is matched-terminated (V_s = 0). Both are inside
    // the physical core (margin = CPML cells + 1 = 11).
    let port0_cell = [28, 32, 24];
    let port1_cell = [38, 32, 24];
    let resistance = 50.0f32;
    let ports = [
        PortConfig::new(port0_cell, resistance).with_excitation(true),
        PortConfig::new(port1_cell, resistance),
    ];

    let solver =
        FdtdSolver::new_with_ports(&gpu, grid, &materials, &config, steps as usize, &ports)
            .unwrap();
    assert_eq!(solver.port_count(), 2);
    assert_eq!(solver.memory_stats().port_vi_buffer_bytes, 500 * 2 * 2 * 4);
    assert_eq!(solver.memory_stats().port_count, 2);

    let base = SimParams::for_step(&grid, config.ce_base(), config.ch(), grid.center(), 0.0);
    let params: Vec<SimParams> = samples
        .iter()
        .map(|&source_voltage| SimParams {
            source_ez: 0.0,
            port_source_voltage: source_voltage,
            ..base
        })
        .collect();
    solver.upload_params(&params).unwrap();
    solver.run_range(0, steps).unwrap();

    let waveforms = solver.read_port_waveforms(0, steps).unwrap();
    assert_eq!(waveforms.len(), 2);
    assert_eq!(waveforms[0].port, 0);
    assert_eq!(waveforms[0].cell, port0_cell);
    assert_eq!(waveforms[1].cell, port1_cell);
    assert_eq!(waveforms[1].port, 1);

    for series in &waveforms {
        assert_eq!(series.voltage.len(), steps as usize);
        assert_eq!(series.current.len(), steps as usize);
        assert!(
            series
                .voltage
                .iter()
                .chain(series.current.iter())
                .all(|v| v.is_finite()),
            "port {} waveform contains non-finite values",
            series.port
        );
        assert_eq!(series.resistance_ohm, resistance);
    }

    // Discrete Thevenin / Ampere identity. For a port in vacuum (no CPML and
    // no PEC clamp at the port cell):
    //   I_loop[n] = (V_s[n] - V[n]) / R - (V[n] - V[n-1]) / ce
    // where I_loop is the Ampere loop integral recorded by the GPU and the
    // second term is the local displacement current through the Ez face.
    let ce = config.ce_base();
    for (port, source_scale) in [(0usize, 1.0f32), (1usize, 0.0f32)] {
        let series = &waveforms[port];
        let mut max_identity_error = 0.0f32;
        let mut max_current = 0.0f32;
        let mut previous_voltage = 0.0f32;
        for step in 0..steps as usize {
            let source_voltage = source_scale * samples[step];
            let voltage = series.voltage[step];
            let expected =
                (source_voltage - voltage) / resistance - (voltage - previous_voltage) / ce;
            let error = (series.current[step] - expected).abs();
            max_identity_error = max_identity_error.max(error);
            max_current = max_current.max(expected.abs());
            previous_voltage = voltage;
        }
        eprintln!(
            "port {port}: peak |I| = {max_current:.5e} A, max Thevenin/Ampere identity error = {max_identity_error:.3e} A"
        );
        let minimum_current = if port == 0 { 1.0e-4 } else { 1.0e-7 };
        assert!(
            max_current > minimum_current,
            "port {port} current is too small to validate ({max_current})"
        );
        assert!(
            max_identity_error <= 1.0e-4 * max_current.max(1.0e-6),
            "port {port} Thevenin/Ampere identity error {max_identity_error} A is too large (peak {max_current} A)"
        );
    }

    // Driven-port waveform sanity: a 1 V Thevenin pulse produces a nonzero
    // voltage and current with passive sign conventions, and the matched
    // neighbour port picks up a finite induced signal.
    let driven = &waveforms[0];
    let matched = &waveforms[1];
    let peak_v0 = driven
        .voltage
        .iter()
        .fold(0.0f32, |acc, v| acc.max(v.abs()));
    let peak_i0 = driven
        .current
        .iter()
        .fold(0.0f32, |acc, v| acc.max(v.abs()));
    let peak_v1 = matched
        .voltage
        .iter()
        .fold(0.0f32, |acc, v| acc.max(v.abs()));
    let peak_i1 = matched
        .current
        .iter()
        .fold(0.0f32, |acc, v| acc.max(v.abs()));
    eprintln!(
        "driven port: peak |V| = {peak_v0:.4e} V, peak |I| = {peak_i0:.4e} A; matched port: peak |V| = {peak_v1:.4e} V, peak |I| = {peak_i1:.4e} A"
    );
    assert!(peak_v0 > 1.0e-3, "driven port voltage too small");
    assert!(peak_i0 > 1.0e-4, "driven port current too small");
    assert!(peak_v1 > 1.0e-6, "matched port induced voltage too small");
    assert!(peak_i1 > 1.0e-8, "matched port induced current too small");

    // Energy decay: the pulse ends near step 240 and CPML absorbs the outgoing
    // waves. Both ports must be quiet in the final 40 steps relative to the
    // active window (80..280).
    for series in &waveforms {
        let active_v = rms(&series.voltage[80..280]);
        let late_v = rms(&series.voltage[460..500]);
        let active_i = rms(&series.current[80..280]);
        let late_i = rms(&series.current[460..500]);
        let decay_v_db = 20.0 * (late_v / active_v).max(1.0e-12).log10();
        let decay_i_db = 20.0 * (late_i / active_i).max(1.0e-12).log10();
        eprintln!(
            "port {}: RMS V decay = {decay_v_db:.1} dB, RMS I decay = {decay_i_db:.1} dB (active V rms {active_v:.3e}, late V rms {late_v:.3e})",
            series.port
        );
        assert!(
            decay_v_db < -30.0,
            "port {} voltage failed to decay: {decay_v_db:.1} dB",
            series.port
        );
        assert!(
            decay_i_db < -30.0,
            "port {} current failed to decay: {decay_i_db:.1} dB",
            series.port
        );
    }
}

#[test]
fn oriented_x_and_y_ports_satisfy_thevenin_ampere_identity() {
    let Some(gpu) = vulkan_context() else {
        return;
    };
    let grid = Grid::new(32, 32, 32).unwrap();
    let materials = MaterialGrid::vacuum(&grid);
    let config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    let pulse = GaussianPulse::new(10.0e9, 8.0, 1.0).unwrap();
    let steps = 80u32;
    let samples = pulse.schedule(steps, config.dt_s());
    let resistance = 50.0f32;
    let ports = [
        PortConfig::oriented([16, 16, 16], PortOrientation::XPos, resistance).with_excitation(true),
        PortConfig::oriented([20, 16, 16], PortOrientation::YNeg, resistance),
        PortConfig::oriented([13, 20, 16], PortOrientation::ZNeg, resistance),
    ];
    let solver =
        FdtdSolver::new_with_ports(&gpu, grid, &materials, &config, steps as usize, &ports)
            .unwrap();
    let base = SimParams::for_step(&grid, config.ce_base(), config.ch(), grid.center(), 0.0);
    let params: Vec<SimParams> = samples
        .iter()
        .map(|&source_voltage| SimParams {
            port_source_voltage: source_voltage,
            ..base
        })
        .collect();
    solver.upload_params(&params).unwrap();
    solver.run_range(0, steps).unwrap();
    let waveforms = solver.read_port_waveforms(0, steps).unwrap();
    assert_eq!(waveforms.len(), 3);
    assert_eq!(waveforms[0].orientation, PortOrientation::XPos);
    assert_eq!(waveforms[1].orientation, PortOrientation::YNeg);
    assert_eq!(waveforms[2].orientation, PortOrientation::ZNeg);

    let ce = config.ce_base();
    for (port, series) in waveforms.iter().enumerate() {
        assert!(
            series
                .voltage
                .iter()
                .chain(series.current.iter())
                .all(|value| value.is_finite())
        );
        let mut previous_voltage = 0.0f32;
        let mut max_error = 0.0f32;
        let mut max_current = 0.0f32;
        for step in 0..steps as usize {
            let source_voltage = if port == 0 { samples[step] } else { 0.0 };
            let voltage = series.voltage[step];
            let expected =
                (source_voltage - voltage) / resistance - (voltage - previous_voltage) / ce;
            max_error = max_error.max((series.current[step] - expected).abs());
            max_current = max_current.max(expected.abs());
            previous_voltage = voltage;
        }
        eprintln!(
            "oriented port {port} ({:?}): peak |I| = {max_current:.5e} A, identity error = {max_error:.3e} A",
            series.orientation
        );
        assert!(
            max_error <= 2.0e-4 * max_current.max(1.0e-6),
            "oriented port {port} identity error {max_error} too large (peak {max_current})"
        );
    }
    let driven_peak = waveforms[0]
        .voltage
        .iter()
        .fold(0.0f32, |acc, value| acc.max(value.abs()));
    assert!(
        driven_peak > 1.0e-3,
        "x-port excitation produced no voltage"
    );
}

#[test]
fn lumped_port_can_terminate_a_fr4_gap_and_partial_readback_works() {
    let Some(gpu) = vulkan_context() else {
        return;
    };

    let grid = Grid::new(32, 32, 32).unwrap();
    let mut materials = MaterialGrid::vacuum(&grid);
    materials
        .fill_box([8, 8, 8], [24, 24, 24], copperwave_core::MaterialId::Fr4)
        .unwrap();
    let config = SolverConfig::new(1.0e-3, 0.95).unwrap();
    let pulse = GaussianPulse::new(10.0e9, 8.0, 1.0).unwrap();
    let steps = 40u32;
    let samples = pulse.schedule(steps, config.dt_s());
    let port_cell = [16, 16, 16];
    let ports = [PortConfig::new(port_cell, 50.0).with_excitation(true)];

    let solver =
        FdtdSolver::new_with_ports(&gpu, grid, &materials, &config, steps as usize, &ports)
            .unwrap();
    let base = SimParams::for_step(&grid, config.ce_base(), config.ch(), grid.center(), 0.0);
    let params: Vec<SimParams> = samples
        .iter()
        .map(|&source_voltage| SimParams {
            port_source_voltage: source_voltage,
            ..base
        })
        .collect();
    solver.upload_params(&params).unwrap();
    solver.run_range(0, steps).unwrap();

    // Read a sub-window to verify slot indexing in the port V/I buffer.
    let first_slot = 10usize;
    let window_steps = 20u32;
    let waveforms = solver
        .read_port_waveforms(first_slot, window_steps)
        .unwrap();
    let series = &waveforms[0];
    assert_eq!(series.voltage.len(), window_steps as usize);

    let series_ce = config.ce_base() / 4.4;
    let resistance = 50.0f32;
    // Slot 10 corresponds to step 10; its previous slot (9) is still needed
    // for the finite-difference displacement term. Read from slot 0 to check.
    let full = solver.read_port_waveforms(0, steps).unwrap();
    let mut previous_voltage = full[0].voltage[first_slot - 1];
    let mut max_identity_error = 0.0f32;
    for local in 0..window_steps as usize {
        let step = first_slot + local;
        let voltage = series.voltage[local];
        let expected =
            (samples[step] - voltage) / resistance - (voltage - previous_voltage) / series_ce;
        max_identity_error = max_identity_error.max((series.current[local] - expected).abs());
        previous_voltage = voltage;
    }
    assert!(
        max_identity_error < 5.0e-4,
        "FR-4 port identity error too large: {max_identity_error}"
    );
    assert!(
        series.voltage.iter().any(|v| v.abs() > 1.0e-4),
        "FR-4 port waveform is unexpectedly quiet"
    );
}
