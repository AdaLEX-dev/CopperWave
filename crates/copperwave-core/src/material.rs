//! Compact material indexing for the FDTD grid.
//!
//! The host keeps one byte per active cell for convenient editing. Before
//! upload, [`MaterialGrid::pack_words`] compresses the grid to two bits per
//! cell (16 cells per `u32`), which is the format consumed by the WGSL
//! `unpack_material` helper in `fdtd.wgsl`.

use crate::error::CoreError;
use crate::grid::Grid;

/// Number of two-bit material IDs stored in one `u32` word.
pub const MATERIALS_PER_WORD: usize = 16;

/// Relative permittivity of the built-in FR-4 material.
pub const FR4_EPS_R: f32 = 4.4;

/// Compact material identifiers supported by the Stage 1 kernel.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MaterialId {
    /// Air / vacuum, `eps_r = 1`.
    Vacuum = 0,
    /// Generic FR-4 dielectric, `eps_r = 4.4`.
    Fr4 = 1,
    /// Perfect electric conductor (copper); tangential E is clamped to zero.
    Pec = 2,
}

impl MaterialId {
    /// Converts a two-bit material code into a validated ID.
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Vacuum),
            1 => Some(Self::Fr4),
            2 => Some(Self::Pec),
            _ => None,
        }
    }

    /// Returns the numeric two-bit code.
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Relative permittivity used by the E-field update.
    #[inline]
    pub const fn eps_r(self) -> f32 {
        match self {
            Self::Vacuum => 1.0,
            Self::Fr4 => FR4_EPS_R,
            Self::Pec => f32::INFINITY,
        }
    }
}

/// Host-side material assignment for every active Yee cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialGrid {
    dims: [u32; 3],
    cells: Vec<u8>,
}

impl MaterialGrid {
    /// Creates a material grid filled with `fill`.
    pub fn filled(grid: &Grid, fill: MaterialId) -> Self {
        let cells = grid.interior_cells() as usize;
        Self {
            dims: grid.dims(),
            cells: vec![fill.as_u8(); cells],
        }
    }

    /// Creates an all-vacuum material grid.
    pub fn vacuum(grid: &Grid) -> Self {
        Self::filled(grid, MaterialId::Vacuum)
    }

    /// Interior dimensions as `[nx, ny, nz]`.
    #[inline]
    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    /// Total number of active cells.
    #[inline]
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Returns `true` when the grid contains no cells.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    #[inline]
    fn linear_index(&self, x: u32, y: u32, z: u32) -> Result<usize, CoreError> {
        let [nx, ny, nz] = self.dims;
        if x >= nx || y >= ny || z >= nz {
            return Err(CoreError::MaterialOutOfBounds {
                x,
                y,
                z,
                dims: self.dims,
            });
        }
        Ok((x + nx * (y + ny * z)) as usize)
    }

    /// Assigns `id` to interior cell `(x, y, z)`.
    pub fn set(&mut self, x: u32, y: u32, z: u32, id: MaterialId) -> Result<(), CoreError> {
        let index = self.linear_index(x, y, z)?;
        self.cells[index] = id.as_u8();
        Ok(())
    }

    /// Assigns `id` to a cuboid `[x0, x1) x [y0, y1) x [z0, z1)`.
    ///
    /// Used by tests and future KiCad voxelization to stamp copper features.
    /// Every corner coordinate must lie inside the interior grid (or equal the
    /// upper extent for a half-open empty range).
    pub fn fill_box(
        &mut self,
        min: [u32; 3],
        max: [u32; 3],
        id: MaterialId,
    ) -> Result<(), CoreError> {
        let [nx, ny, nz] = self.dims;
        if min[0] > max[0]
            || min[1] > max[1]
            || min[2] > max[2]
            || max[0] > nx
            || max[1] > ny
            || max[2] > nz
        {
            return Err(CoreError::MaterialOutOfBounds {
                x: min[0],
                y: min[1],
                z: min[2],
                dims: self.dims,
            });
        }
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                for x in min[0]..max[0] {
                    let index = (x + nx * (y + ny * z)) as usize;
                    self.cells[index] = id.as_u8();
                }
            }
        }
        Ok(())
    }

    /// Reads the material assigned to interior cell `(x, y, z)`.
    pub fn get(&self, x: u32, y: u32, z: u32) -> Result<MaterialId, CoreError> {
        let index = self.linear_index(x, y, z)?;
        MaterialId::from_u8(self.cells[index]).ok_or(CoreError::InvalidMaterial(self.cells[index]))
    }

    /// Counts cells assigned `id`.
    pub fn count(&self, id: MaterialId) -> usize {
        let code = id.as_u8();
        self.cells.iter().filter(|&&c| c == code).count()
    }

    /// Packs all material IDs into 16 two-bit fields per `u32`.
    ///
    /// The returned vector is ready for upload as a read-only storage buffer
    /// (`array<u32>` in WGSL). Unused bits in the final word are zero.
    pub fn pack_words(&self) -> Vec<u32> {
        let word_count = self.cells.len().div_ceil(MATERIALS_PER_WORD);
        let mut words = vec![0u32; word_count];
        for (index, &id) in self.cells.iter().enumerate() {
            let word = index / MATERIALS_PER_WORD;
            let shift = (index % MATERIALS_PER_WORD) * 2;
            words[word] |= u32::from(id) << shift;
        }
        words
    }

    /// Packs the grid into little-endian bytes for GPU upload.
    pub fn pack_bytes(&self) -> Vec<u8> {
        let words = self.pack_words();
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for word in words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_codes_round_trip() {
        for id in [MaterialId::Vacuum, MaterialId::Fr4, MaterialId::Pec] {
            assert_eq!(MaterialId::from_u8(id.as_u8()), Some(id));
        }
        assert_eq!(MaterialId::from_u8(3), None);
        assert_eq!(MaterialId::Vacuum.eps_r(), 1.0);
        assert_eq!(MaterialId::Fr4.eps_r(), 4.4);
        assert!(MaterialId::Pec.eps_r().is_infinite());
    }

    #[test]
    fn packing_matches_two_bit_layout() {
        let grid = Grid::new(4, 4, 4).unwrap();
        let mut materials = MaterialGrid::vacuum(&grid);
        assert_eq!(materials.len(), 64);
        assert_eq!(materials.count(MaterialId::Vacuum), 64);

        materials.set(0, 0, 0, MaterialId::Fr4).unwrap();
        materials.set(3, 3, 0, MaterialId::Pec).unwrap();
        materials.set(0, 0, 1, MaterialId::Pec).unwrap();
        materials.set(3, 3, 3, MaterialId::Pec).unwrap();

        let words = materials.pack_words();
        assert_eq!(words.len(), 4);
        assert_eq!(words[0] & 0b11, 1);
        assert_eq!((words[0] >> 30) & 0b11, 2);
        assert_eq!(words[1] & 0b11, 2);
        assert_eq!((words[3] >> 30) & 0b11, 2);
        assert_eq!(materials.count(MaterialId::Pec), 3);
        assert_eq!(materials.count(MaterialId::Fr4), 1);
        assert_eq!(materials.count(MaterialId::Vacuum), 60);

        let bytes = materials.pack_bytes();
        assert_eq!(bytes.len(), 16);
        assert_eq!(&bytes[0..4], &words[0].to_le_bytes());
        assert_eq!(&bytes[12..16], &words[3].to_le_bytes());
    }

    #[test]
    fn bounds_are_enforced() {
        let grid = Grid::new(5, 6, 7).unwrap();
        let mut materials = MaterialGrid::vacuum(&grid);
        assert!(matches!(
            materials.set(5, 0, 0, MaterialId::Pec),
            Err(CoreError::MaterialOutOfBounds { .. })
        ));
        assert!(matches!(
            materials.get(0, 6, 0),
            Err(CoreError::MaterialOutOfBounds { .. })
        ));

        materials
            .fill_box([1, 1, 1], [3, 4, 5], MaterialId::Fr4)
            .unwrap();
        assert_eq!(materials.count(MaterialId::Fr4), 2 * 3 * 4);
        assert_eq!(materials.get(1, 1, 1).unwrap(), MaterialId::Fr4);
        assert_eq!(materials.get(3, 1, 1).unwrap(), MaterialId::Vacuum);
        assert!(
            materials
                .fill_box([0, 0, 0], [6, 6, 6], MaterialId::Pec)
                .is_err()
        );
    }
}
