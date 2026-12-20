# copperwave-kicad (Stage 3)

Zero-dependency (std only; path dependency on `copperwave-core` for `Grid`,
`MaterialGrid` and `MaterialId`) KiCad 10.x/11.x `.kicad_pcb` front-end for CopperWave.

## Pipeline

```text
.kicad_pcb ──parse_kicad_pcb()──▶ Board ──voxelize_board()──▶ VoxelizedBoard
                                                              ├── Grid
                                                              ├── MaterialGrid
                                                              └── VoxelReport (+ warnings)
```

- `sexpr.rs`: bounded-recursion, panic-free S-expression lexer/parser with byte spans
  and 1-based line/column error locations. Handles nested lists, bare atoms, quoted strings
  with `\" \\ \n \r \t \/` escapes, `;` comments and UTF-8 BOM.
- `board.rs`: typed parser for `version`, `general.thickness`, `layers`,
  `setup.stackup` (thickness, `epsilon_r`, material), nets, footprints (position/rotation/
  layer, pads with type/shape/size/drill/rotation/net/layers/roundrect ratio), straight
  segments, track arcs, vias (including blind/buried layers), zones (`polygon` and
  `filled_polygon`) and `Edge.Cuts` primitives (`gr_line`, `gr_arc`, `gr_rect`, `gr_circle`,
  `gr_poly`). Unknown tokens/children are skipped; malformed recognized items are skipped
  with a warning rather than aborting the import.
- `geometry.rs`: KiCad CCW-on-screen rotation (`(1,0)` rotated +90 deg points up), local/
  board transforms, point-in-polygon even-odd, distance-to-segment, round/flat track-cap
  tests, rounded-rect/stadium/ellipse tests, arc/circle sampling with a sagitta bound.
- `voxel.rs`: deterministic conservative 3D voxelizer and material-slice PPM exporter.

## Coordinate mapping

| Domain | Mapping |
|---|---|
| KiCad canvas | `+x` right, `+y` down, millimeters |
| FDTD | `+x` right, `+y` up in top view (KiCad y flipped), `+z` bottom-to-top stackup (B.Cu low z, F.Cu high z) |
| Cell center | `kicad_x = bbox.min_x + (gx - offset_x + 0.5)·cell_mm`, `kicad_y = bbox.max_y - (gy - offset_y + 0.5)·cell_mm` |
| Board offset | `offset = cpml_margin_cells + air_margin_cells` on x/y/z; board footprint spans `span = ceil(extent/cell_mm)` cells and never touches CPML slabs |
| Footprint/pad | pad local `(at dx dy angle)` position is rotated by footprint rotation (CCW on screen) and translated to footprint position; pad `angle` is absolute per KiCad's board-file convention |

## Voxelization rules

1. **Outline:** `Edge.Cuts` primitives are sampled (`max sagitta = cell_mm/4`, ≥1 µm),
   line/arc chains are joined within 0.01 mm, closed shapes are added directly, and
   point-in-board uses even-odd parity across loops (supports cutouts). If no closed loop
   exists, a geometry bounding-box rectangle is used with a warning.
2. **Stackup / z:** parsed copper + dielectric layers are assigned bottom-to-top to z cells
   (`max(1, round(thickness/cell_mm))`). Missing stackup falls back to the declared copper
   layers with 1.6 mm total FR-4 split across gaps and 35 µm copper. Layers thinner than a
   cell are snapped to one cell with warnings. `MaterialId::Fr4` has fixed εr = 4.4;
   differing stackup εr values are reported.
3. **Dielectric fill:** FR-4 fills the outline in dielectric layers and in non-outer
   (embedded) copper layers; outer copper layers are vacuum where no copper is present.
4. **Copper:** tracks (round caps by default, optional `(cap flat)`), track arcs sampled to
   the sagitta bound, rotated pads (`rect`, `roundrect`, `circle`, `oval` stadium; `custom`
   as rotated bounding rectangle with warning), via annular rings + plated barrels,
   through-hole pad rings + barrels, and filled zone islands. All copper is clipped to the
   board outline.
5. **Conservative overfill:** copper shapes are tested with a half-cell-diagonal margin
   `0.5·cell_mm·√2`, so sub-cell traces/arcs/pads/barrels never disappear. Warnings are
   emitted for tracks narrower than the cell, vias smaller than the cell, unresolved drill
   holes (conservatively filled), custom pads and skipped layers.
6. **Via/through-hole model:** annular ring = outer disc minus drill hole; barrel = copper
   annulus from drill radius to drill radius + 25 µm plating spanning every z cell between
   the lowest and highest connected copper layer. If `hole_radius <= margin`, the hole is
   conservatively closed; when the grid resolves the hole, the center remains non-copper.
7. **Material packing:** output is a `copperwave_core::MaterialGrid` using 2-bit IDs
   (`Vacuum`, `Fr4`, `Pec`), directly uploadable by `FdtdSolver`.

## Fixtures

- `tests/fixtures/microstrip_fixture.kicad_pcb`: 20 × 12 mm two-layer FR-4 board (stackup
  0.035 mm F.Cu / 1.6 mm FR-4 εr 4.4 / 0.035 mm B.Cu), 50 Ω-class top trace (3.06 mm wide),
  SMD launch pads, B.Cu ground plane filled zone, two stitching vias.
- `tests/fixtures/complex_fixture.kicad_pcb`: 14 × 10 mm four-layer board with a rounded
  `Edge.Cuts` arc corner, 90°/30° rotated footprints, roundrect/oval/rect/circle pads,
  through-hole and blind vias, a curved F.Cu track, an In1.Cu track and a two-island filled
  In1.Cu zone.

At `--cell-mm 0.25 --board-margin-cells 4 --boundary cpml --cpml-cells 10`, the microstrip
fixture voxelizes to a `108 × 76 × 36` grid (295,488 cells; padded `128 × 78 × 38`), with
22,896 FR-4 cells and 4,628 PEC cells (1.57 % of the domain). On the Arc B580, 500 CPML
steps at `dx = 0.25 mm` take 29.32 ms (5,039.77 MCells/s, 243.17 GB/s = 53.33 % of 456 GB/s,
13.41 MiB device memory).

## Known limitations

- Fixed core material palette: vacuum, FR-4 (εr 4.4), PEC; custom dielectric εr and loss
  tangents are reported but not represented as distinct GPU materials yet.
- Outer copper layers are one or more z cells thick (snapped) and empty outer-layer cells
  are vacuum; inner copper layers default to FR-4 outside copper features.
- Custom pad primitives are parsed as `PadShape::Custom` and conservatively rasterized as
  their rotated bounding rectangle.
- Non-plated through-holes (`npth`) and pad/via solder-mask openings are not modeled as
  copper or as air holes.
- Zones require KiCad `filled_polygon` data; unfilled zone outlines are skipped with a
  warning. Filled zones use cell-center sampling rather than copper dilation.
- Only `gr_arc` with `start/mid/end` is supported for outline arcs.
