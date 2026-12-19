use crate::Material;
use glam::IVec3;

/// Lado de un chunk en vóxeles.
pub const CHUNK_SIZE: i32 = 32;
/// Vóxeles por chunk.
pub const CHUNK_VOLUME: usize = (CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE) as usize;

/// Bloque de 32×32×32 vóxeles, un byte por vóxel (32 KiB).
#[derive(Clone)]
pub struct Chunk {
    voxels: Box<[u8; CHUNK_VOLUME]>,
    solid: u32,
}

impl Default for Chunk {
    fn default() -> Self {
        Self {
            voxels: Box::new([0; CHUNK_VOLUME]),
            solid: 0,
        }
    }
}

impl Chunk {
    #[inline]
    fn index(local: IVec3) -> usize {
        debug_assert!(
            local.cmpge(IVec3::ZERO).all() && local.cmplt(IVec3::splat(CHUNK_SIZE)).all()
        );
        (local.x + CHUNK_SIZE * (local.z + CHUNK_SIZE * local.y)) as usize
    }

    #[inline]
    pub fn get(&self, local: IVec3) -> Material {
        Material::from_u8(self.voxels[Self::index(local)])
    }

    /// Escribe un vóxel y devuelve el material anterior.
    #[inline]
    pub fn set(&mut self, local: IVec3, m: Material) -> Material {
        let slot = &mut self.voxels[Self::index(local)];
        let old = Material::from_u8(*slot);
        if old.is_solid() != m.is_solid() {
            if m.is_solid() {
                self.solid += 1
            } else {
                self.solid -= 1
            }
        }
        *slot = m as u8;
        old
    }

    /// Rellena una caja local [lo, hi] (inclusive) dentro del chunk.
    pub fn fill_local(&mut self, lo: IVec3, hi: IVec3, m: Material) {
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    self.set(IVec3::new(x, y, z), m);
                }
            }
        }
    }

    /// Cantidad de vóxeles sólidos.
    #[inline]
    pub fn solid_count(&self) -> u32 {
        self.solid
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.solid == 0
    }
}
