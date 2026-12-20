//! Yee-grid geometry and the aligned, halo-padded field layout.

use crate::constants::{HALO_X, HALO_Y, HALO_Z, WORKGROUP_SIZE};
use crate::error::CoreError;

/// Row-alignment granularity in FP32 elements. Eight elements = 32 bytes, the
/// sector granularity of Intel Arc L1/L2 and DRAM transactions.
const ROW_ALIGN_ELEMS: u32 = 8;

/// Minimum interior extent along each axis.
const MIN_INTERIOR: u32 = 4;

/// Logical and padded dimensions of the 3D Yee grid.
///
/// Interior cells are indexed `x in 0..nx`, `y in 0..ny`, `z in 0..nz`.
/// Along x the arrays keep eight ghost cells on each side and round the row
/// stride up to a multiple of eight FP32 elements; along y and z a single
/// ghost cell per side suffices for the +/-1 stencil. With the default
/// `128 x 128 x 64` grid this yields `sx = 144`, `sy = 130`, `sz = 66` and
/// `1,235,520` padded cells per field array (+17.8% over the active grid).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Grid {
    /// Interior cells along x (fastest-varying / coalesced axis).
    pub nx: u32,
    /// Interior cells along y.
    pub ny: u32,
    /// Interior cells along z.
    pub nz: u32,
    /// Padded row stride in cells (`sx`, multiple of 8).
    pub sx: u32,
    /// Padded y-stride in cells (`sy = ny + 2`).
    pub sy: u32,
    /// Padded z-stride in cells (`sz = nz + 2`).
    pub sz: u32,
}

impl Grid {
    /// Constructs a padded grid for the given interior dimensions.
    pub fn new(nx: u32, ny: u32, nz: u32) -> Result<Self, CoreError> {
        for (axis, n) in [("x", nx), ("y", ny), ("z", nz)] {
            if n < MIN_INTERIOR {
                return Err(CoreError::InvalidGrid {
                    nx,
                    ny,
                    nz,
                    reason: format!("{axis} extent must be at least {MIN_INTERIOR} cells"),
                });
            }
        }

        let sx = align_up_u32(
            nx,
            ny,
            nz,
            "x",
            u64::from(nx) + 2 * u64::from(HALO_X),
            ROW_ALIGN_ELEMS,
        )?;
        let sy = checked_extent(nx, ny, nz, "y", u64::from(ny) + 2 * u64::from(HALO_Y))?;
        let sz = checked_extent(nx, ny, nz, "z", u64::from(nz) + 2 * u64::from(HALO_Z))?;

        let padded = u64::from(sx) * u64::from(sy) * u64::from(sz);
        if padded > u64::from(u32::MAX) {
            return Err(CoreError::InvalidGrid {
                nx,
                ny,
                nz,
                reason: format!(
                    "padded cell count {padded} exceeds the 32-bit WGSL indexing limit"
                ),
            });
        }

        Ok(Self {
            nx,
            ny,
            nz,
            sx,
            sy,
            sz,
        })
    }

    /// Number of active interior cells.
    #[inline]
    pub fn interior_cells(&self) -> u64 {
        u64::from(self.nx) * u64::from(self.ny) * u64::from(self.nz)
    }

    /// Number of cells allocated per padded field buffer.
    #[inline]
    pub fn padded_cells(&self) -> u64 {
        u64::from(self.sx) * u64::from(self.sy) * u64::from(self.sz)
    }

    /// Interior dimensions as `[nx, ny, nz]`.
    #[inline]
    pub fn dims(&self) -> [u32; 3] {
        [self.nx, self.ny, self.nz]
    }

    /// Center cell of the interior domain (used as the default dipole site).
    #[inline]
    pub fn center(&self) -> [u32; 3] {
        [self.nx / 2, self.ny / 2, self.nz / 2]
    }

    /// Linear index into a padded field buffer for interior cell `(x, y, z)`.
    #[inline]
    pub fn field_index(&self, x: u32, y: u32, z: u32) -> usize {
        let px = x + HALO_X;
        let py = y + HALO_Y;
        let pz = z + HALO_Z;
        (px + self.sx * (py + self.sy * pz)) as usize
    }

    /// Padded x-stride in cells.
    #[inline]
    pub fn stride_x(&self) -> u32 {
        self.sx
    }

    /// Padded y-stride in cells.
    #[inline]
    pub fn stride_y(&self) -> u32 {
        self.sy
    }

    /// Number of workgroups (see [`WORKGROUP_SIZE`]) needed to cover the
    /// interior domain.
    #[inline]
    pub fn workgroup_count(&self) -> [u32; 3] {
        [
            self.nx.div_ceil(WORKGROUP_SIZE[0]),
            self.ny.div_ceil(WORKGROUP_SIZE[1]),
            self.nz.div_ceil(WORKGROUP_SIZE[2]),
        ]
    }

    /// Byte offset of the first interior cell in a row.
    #[inline]
    pub fn interior_row_offset_bytes(&self) -> u64 {
        u64::from(HALO_X) * 4
    }

    /// Byte stride between consecutive padded rows.
    #[inline]
    pub fn row_stride_bytes(&self) -> u64 {
        u64::from(self.sx) * 4
    }
}

fn align_up_u32(
    nx: u32,
    ny: u32,
    nz: u32,
    axis: &str,
    value: u64,
    alignment: u32,
) -> Result<u32, CoreError> {
    let align = u64::from(alignment);
    let aligned = value
        .checked_add(align - 1)
        .map(|v| v / align * align)
        .filter(|v| *v <= u64::from(u32::MAX))
        .ok_or_else(|| CoreError::InvalidGrid {
            nx,
            ny,
            nz,
            reason: format!("{axis} extent overflows the padded layout"),
        })?;
    Ok(aligned as u32)
}

fn checked_extent(nx: u32, ny: u32, nz: u32, axis: &str, value: u64) -> Result<u32, CoreError> {
    if value > u64::from(u32::MAX) {
        return Err(CoreError::InvalidGrid {
            nx,
            ny,
            nz,
            reason: format!("{axis} extent overflows the padded layout"),
        });
    }
    Ok(value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_grid_layout_is_sector_aligned() {
        let grid = Grid::new(128, 128, 64).unwrap();
        assert_eq!([grid.sx, grid.sy, grid.sz], [144, 130, 66]);
        assert_eq!(grid.interior_cells(), 1_048_576);
        assert_eq!(grid.padded_cells(), 1_235_520);
        assert_eq!(grid.interior_row_offset_bytes(), 32);
        assert_eq!(grid.row_stride_bytes(), 576);
        assert_eq!(grid.workgroup_count(), [8, 16, 32]);
        assert_eq!(grid.center(), [64, 64, 32]);

        for z in 0..grid.nz {
            for y in 0..grid.ny {
                let byte_offset = grid.field_index(0, y, z) as u64 * 4;
                assert_eq!(
                    byte_offset % 32,
                    0,
                    "row ({y}, {z}) must begin on a 32-byte sector boundary"
                );
                let chunk = grid.field_index(8, y, z) as u64 * 4;
                assert_eq!(chunk % 32, 0, "8-lane x-chunk must stay sector aligned");
            }
        }
    }

    #[test]
    fn non_multiple_dimensions_are_padded_safely() {
        let grid = Grid::new(13, 17, 5).unwrap();
        assert_eq!(grid.sx, 32); // 13 + 16 = 29 -> 32
        assert_eq!(grid.sy, 19); // 17 + 2 ghost rows
        assert_eq!(grid.sz, 7); // 5 + 2 ghost rows
        assert_eq!(grid.workgroup_count(), [1, 3, 3]);
        assert_eq!(grid.field_index(0, 0, 0) % 8, 0);
    }

    #[test]
    fn rejects_degenerate_and_overflowing_grids() {
        assert!(matches!(
            Grid::new(0, 128, 64),
            Err(CoreError::InvalidGrid { .. })
        ));
        assert!(matches!(
            Grid::new(3, 128, 64),
            Err(CoreError::InvalidGrid { .. })
        ));
        assert!(matches!(
            Grid::new(200_000, 200_000, 200_000),
            Err(CoreError::InvalidGrid { .. })
        ));
    }
}
