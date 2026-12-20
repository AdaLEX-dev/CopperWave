# CopperWave Stage 1 — Arc B580 kernel benchmark

- Generated (UTC): 2026-12-20T19:37:46+00:00
- CLI: `F:\CopperWave-master\target\release\copperwave.exe --warmup 16`
- Adapter: Intel(R) Arc(TM) B580 Graphics [DiscreteGpu, Vulkan, vendor 0x8086, device 0xe20b, driver 101.9261]
- Host: Windows 11 (AMD64), Python 3.15.2
- Runs: 5 (warm-up 16 steps excluded per run)
- Grid updates: 500 steps × 1,048,576 cells = 524,288,000
- Traffic model: 48.25 B/cell/step = 25.297 GB/run (algorithmic lower bound, not a hardware counter)

| Metric | Min | Median | Mean | Max | Std. dev. |
|---|---:|---:|---:|---:|---:|
| Wall-clock (s) | 0.083466 | 0.085666 | 0.084812 | 0.085742 | 0.001215 |
| Wall-clock (ms) | 83.466 | 85.666 | 84.812 | 85.742 | 1.215 |
| Throughput (MCells/s) | 6114.74 | 6120.17 | 6182.82 | 6281.43 | 89.03 |
| Effective bandwidth (GB/s) | 295.04 | 295.30 | 298.32 | 303.08 | 4.29 |
| Effective bandwidth (% of 456 GB/s) | 64.70 | 64.76 | 65.42 | 66.46 | 0.94 |

## Layout and memory

- Padded cells per field: 1,235,520 (+17.8 % over active cells)
- Row stride: 576 B; interior row offset: 32 B (32-byte sector aligned)
- Total persistent device memory: 28.65 MiB

## Notes

- Timing spans `queue.submit` through `device.poll(wait)`; command recording, shader compilation, upload and readback are excluded.
- The effective-bandwidth denominator is an algorithmic traffic model. Cache reuse and halo padding mean hardware DRAM counters will differ.
