# CopperWave Stage 2 — Arc B580 CPML benchmark

- Generated (UTC): 2026-12-20T20:03:20+00:00
- CLI: `F:\CopperWave-master\target\release\copperwave.exe --boundary cpml --warmup 16`
- Adapter: Intel(R) Arc(TM) B580 Graphics [DiscreteGpu, Vulkan, vendor 0x8086, device 0xe20b, driver 101.9261]
- Host: Windows 11 (AMD64), Python 3.15.2
- Runs: 5 (warm-up 16 steps excluded per run)
- Grid: 128 x 128 x 64 = 1,048,576 active cells; 1,235,520 padded cells/field (+17.8%)
- Timesteps: 500 per run, 524,288,000 cell-updates
- Boundary: CPML 10 cells/face, m=3, R0=1.0e-08, kappa_max=5.0, alpha_max=0.05 S/m; 24 face-only psi slabs
- Dispatches: 14/step (base H/E + 6 H face slabs + 6 E face slabs)
- Traffic model: 48.25 B/cell/step = 25.297 GB/run (algorithmic lower bound, not a hardware counter)

## Wall-clock performance (5 release runs)

| Metric | Min | Median | Mean | Max | Std. dev. |
|---|---:|---:|---:|---:|---:|
| Wall-clock (ms) | 173.987 | 174.653 | 174.746 | 175.702 | 0.743 |
| Throughput (MCells/s) | 2983.96 | 3001.88 | 3000.32 | 3013.37 | 12.74 |
| Effective bandwidth (GB/s) | 143.98 | 144.84 | 144.77 | 145.39 | 0.61 |
| Effective bandwidth (% of 456 GB/s) | 31.57 | 31.76 | 31.74 | 31.88 | 0.13 |

## Exact device-memory overhead vs Stage 1

| Buffer group | Bytes | MiB |
|---|---:|---:|
| Stage 1: 6 FP32 fields + 2-bit materials + params | 30,046,720 | 28.6548 |
| CPML: 24 face-only psi slabs (2,621,440 FP32) | 10,485,760 | 10.0000 |
| CPML: electric/magnetic coefficient LUTs (6 × 32 × vec4) | 3,072 | 0.002930 |
| **Stage 2 CPML total** | **40,535,552** | **38.6577** |
| **Overhead vs Stage 1** | **+10,488,832** | **+10.0029 (+34.91%)** |

Field buffers are 4,942,080 B each, materials 262,144 B, params 132,096 B (516 slots x 256 B).

## Notes

- Timing spans `queue.submit` through `device.poll(wait)`; command recording, shader compilation, upload and readback are excluded.
- The effective-bandwidth denominator is the same 48.25 B/cell-step model as Stage 1. CPML face dispatches perform additional field and psi traffic, so this figure is a conservative Stage 1-comparable throughput metric rather than total DRAM utilization.
- CPML auxiliaries live only in 24 compact face slabs; no full-grid psi arrays are allocated and the interior `update_h`/`update_e` kernels contain no CPML branches.

## Versus Stage 1 (median)

| Metric | Stage 1 (PEC) | Stage 2 (CPML) | Ratio / delta |
|---|---:|---:|---:|
| Wall-clock (ms) | 85.666 | 174.653 | 2.039x |
| Throughput (MCells/s) | 6120.17 | 3001.88 | 0.490x |
| Effective bandwidth (GB/s) | 295.30 | 144.84 | 0.490x |
| Device memory (MiB) | 28.6548 | 38.6577 | +10.0029 MiB |
