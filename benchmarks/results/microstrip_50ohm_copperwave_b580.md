# CopperWave Stage 4 — 50-ohm microstrip thru line (0.1-10 GHz)

- Generated (UTC): 2026-12-20T20:57:42+00:00
- Board: `benchmarks/boards/microstrip_50ohm/microstrip_50ohm.kicad_pcb`
- Touchstone: `benchmarks/results/microstrip_50ohm_copperwave_b580.s2p` (2-port, 101 points, 0.100–10.000 GHz, RI, R 50.0 Ω)
- Adapter: Intel(R) Arc(TM) B580 Graphics [DiscreteGpu, Vulkan, vendor 0x8086, device 0xe20b, driver 101.9261]
- Runs: 3
- Grid: 108 × 68 × 37 = 271,728 active cells; 349,440 padded cells/field
- Voxelization: cell 0.250 mm, board offset [14, 14, 14], span [80, 40, 9]; vacuum 248,944, FR-4 19,184, PEC 3,600 (1.32 % fill)
- Stackup: F.Cu[22..23] copper 0.035mm/1z | dielectric 1[21..22] FR-4 0.250mm/1z eps_r=4.40 | In1.Cu[20..21] copper 0.035mm/1z | dielectric 2[15..20] FR-4 1.200mm/5z eps_r=4.40 | B.Cu[14..15] copper 0.035mm/1z
- Excitations: 2 × 8000 steps (16,000 total steps, 4,347,648,000 cell-updates)

## Timing

| Metric | Value |
|---|---:|
| Median wall-clock (ms) | 915.532 |
| Median throughput (MCells/s) | 4748.77 |
| Median effective bandwidth (GB/s) | 229.13 (50.25 % of 456 GB/s) |
| Device memory (MiB) | 14.374 |

## S-parameter sanity

| Quantity | Value |
|---|---:|
| S11 band min (dB) | -33.92 @ 2.575 GHz |
| S11 band max (dB) | -2.40 @ 10.000 GHz |
| Return-loss dip | -33.92 dB @ 2.575 GHz |
| S21 band min (dB) | -3.76 @ 10.000 GHz |
| S21 band max (dB) | -0.00 @ 2.575 GHz |
| S12 band min / max (dB) | -3.76 / -0.00 |
| S22 band min (dB) | -35.13 @ 2.575 GHz |
| Passivity | PASS (max column power 1.0047) |
| Reciprocity | PASS (max |S21−S12| 0.00148, RMS 0.00052) |
| S11 @ 2.4 GHz (dB) | -20.83 |
| S21 @ 2.4 GHz (dB) | -0.05 |

## Voxelizer warnings

- 3 copper layer(s) are thinner than cell size 0.250 mm; each snapped to 1 z cell (conservative overfill)
- 4 via/through-hole drill hole(s) are not resolved at cell size 0.250 mm (hole radius <= conservative margin); conservatively filled as solid PEC barrels

## Notes

- S-parameters are extracted from GPU-recorded port V(t)/I(t) series at exact requested frequencies using `a=(V+Z0 I)/(2√Z0)`, `b=(V−Z0 I)/(2√Z0)` and `Sij=b_i/a_j` with all other ports Thevenin-terminated in Z0.
- The no-arg Stage 1 and Stage 2/3 CLI behaviors are unchanged; this run uses the Stage 3 `--board` import with Stage 4 `--port-map`/`--touchstone` flags.
