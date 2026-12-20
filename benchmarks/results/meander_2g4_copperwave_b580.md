# CopperWave Stage 4 — 2.4 GHz ISM meander monopole antenna (1-4 GHz)

- Generated (UTC): 2026-12-20T20:58:04+00:00
- Board: `benchmarks/boards/meander_2g4/meander_2g4.kicad_pcb`
- Touchstone: `benchmarks/results/meander_2g4_copperwave_b580.s1p` (1-port, 151 points, 1.000–4.000 GHz, RI, R 50.0 Ω)
- Adapter: Intel(R) Arc(TM) B580 Graphics [DiscreteGpu, Vulkan, vendor 0x8086, device 0xe20b, driver 101.9261]
- Runs: 3
- Grid: 124 × 108 × 37 = 495,504 active cells; 617,760 padded cells/field
- Voxelization: cell 0.250 mm, board offset [14, 14, 14], span [96, 80, 9]; vacuum 440,901, FR-4 50,055, PEC 4,548 (0.92 % fill)
- Stackup: F.Cu[22..23] copper 0.035mm/1z | dielectric 1[21..22] FR-4 0.250mm/1z eps_r=4.40 | In1.Cu[20..21] copper 0.035mm/1z | dielectric 2[15..20] FR-4 1.200mm/5z eps_r=4.40 | B.Cu[14..15] copper 0.035mm/1z
- Excitations: 1 × 60000 steps (60,000 total steps, 29,730,240,000 cell-updates)

## Timing

| Metric | Value |
|---|---:|
| Median wall-clock (ms) | 5737.856 |
| Median throughput (MCells/s) | 5181.42 |
| Median effective bandwidth (GB/s) | 250.00 (54.83 % of 456 GB/s) |
| Device memory (MiB) | 36.078 |

## S-parameter sanity

| Quantity | Value |
|---|---:|
| S11 band min (dB) | -20.44 @ 2.400 GHz |
| S11 band max (dB) | -0.01 @ 1.000 GHz |
| Return-loss dip | -20.44 dB @ 2.400 GHz |
| Passivity | PASS (max column power 0.9975) |
| S11 @ 2.4 GHz (dB) | -20.44 |

## Voxelizer warnings

- 3 copper layer(s) are thinner than cell size 0.250 mm; each snapped to 1 z cell (conservative overfill)
- 5 via/through-hole drill hole(s) are not resolved at cell size 0.250 mm (hole radius <= conservative margin); conservatively filled as solid PEC barrels

## Notes

- S-parameters are extracted from GPU-recorded port V(t)/I(t) series at exact requested frequencies using `a=(V+Z0 I)/(2√Z0)`, `b=(V−Z0 I)/(2√Z0)` and `Sij=b_i/a_j` with all other ports Thevenin-terminated in Z0.
- The no-arg Stage 1 and Stage 2/3 CLI behaviors are unchanged; this run uses the Stage 3 `--board` import with Stage 4 `--port-map`/`--touchstone` flags.
