use crate::Material;
use glam::IVec3;

/// Lado de un chunk en vóxeles.
pub const CHUNK_SIZE: i32 = 32;
/// Vóxeles por chunk.
pub const CHUNK_VOLUME: usize = (CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE) as usize;

/// Bloque de 32×32×32 vóxeles, comprimido con paleta: cada vóxel guarda un
/// índice de 0, 1, 2, 4 u 8 bits a la lista de materiales que usa el chunk.
/// Un chunk de un solo material ocupa casi nada; uno de terreno (aire,
/// roca, tierra, césped) ocupa 8 KiB en vez de 32 KiB.
#[derive(Clone)]
pub struct Chunk {
    palette: Vec<u8>,
    bits: u32,
    data: Box<[u64]>,
    solid: u32,
}

impl Default for Chunk {
    fn default() -> Self {
        Self {
            palette: vec![Material::Aire as u8],
            bits: 0,
            data: Box::new([]),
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
    fn read(&self, i: usize) -> usize {
        if self.bits == 0 {
            return 0;
        }
        let bit = i * self.bits as usize;
        ((self.data[bit / 64] >> (bit % 64)) & ((1u64 << self.bits) - 1)) as usize
    }

    #[inline]
    fn write(&mut self, i: usize, v: usize) {
        let bit = i * self.bits as usize;
        let mask = ((1u64 << self.bits) - 1) << (bit % 64);
        let w = &mut self.data[bit / 64];
        *w = (*w & !mask) | ((v as u64) << (bit % 64));
    }

    /// Cambia el ancho de los índices conservando el contenido.
    fn repack(&mut self, bits: u32) {
        let old = std::mem::take(self);
        let words = if bits == 0 {
            0
        } else {
            CHUNK_VOLUME * bits as usize / 64
        };
        self.palette = old.palette.clone();
        self.solid = old.solid;
        self.bits = bits;
        self.data = vec![0u64; words].into_boxed_slice();
        // Todo aire (índice 0): no hay nada que copiar.
        let vacio = old.solid == 0 && old.palette[0] == Material::Aire as u8;
        if bits > 0 && old.bits > 0 && !vacio {
            for i in 0..CHUNK_VOLUME {
                let v = old.read(i);
                self.write(i, v);
            }
        }
    }

    #[inline]
    pub fn get(&self, local: IVec3) -> Material {
        Material::from_u8(self.palette[self.read(Self::index(local))])
    }

    /// Escribe un vóxel y devuelve el material anterior.
    #[inline]
    pub fn set(&mut self, local: IVec3, m: Material) -> Material {
        let i = Self::index(local);
        let old = Material::from_u8(self.palette[self.read(i)]);
        if old == m {
            return old;
        }
        if old.is_solid() != m.is_solid() {
            if m.is_solid() {
                self.solid += 1
            } else {
                self.solid -= 1
            }
        }
        let p = self.palette_index(m);
        self.write(i, p);
        old
    }

    /// Rellena una caja local [lo, hi] (inclusive) dentro del chunk.
    pub fn fill_local(&mut self, lo: IVec3, hi: IVec3, m: Material) {
        if lo == IVec3::ZERO && hi == IVec3::splat(CHUNK_SIZE - 1) {
            // Chunk entero: un solo material, sin índices.
            *self = Chunk {
                palette: vec![m as u8],
                bits: 0,
                data: Box::new([]),
                solid: if m.is_solid() { CHUNK_VOLUME as u32 } else { 0 },
            };
            return;
        }
        // Índice de paleta una sola vez, luego escritura directa.
        let p = self.palette_index(m);
        let solid_m = m.is_solid();
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let i = Self::index(IVec3::new(x, y, z));
                    let old = self.read(i);
                    if old != p {
                        let was = Material::from_u8(self.palette[old]).is_solid();
                        if was != solid_m {
                            if solid_m {
                                self.solid += 1
                            } else {
                                self.solid -= 1
                            }
                        }
                        self.write(i, p);
                    }
                }
            }
        }
    }

    /// Agrega materiales a la paleta antes de escribir mucho, para que los
    /// índices se ensanchen una sola vez (barato mientras el chunk está vacío).
    pub fn reserve(&mut self, materiales: &[Material]) {
        for m in materiales {
            self.palette_index(*m);
        }
    }

    /// Posición de `m` en la paleta; la agrega (y ensancha los índices) si falta.
    fn palette_index(&mut self, m: Material) -> usize {
        if let Some(p) = self.palette.iter().position(|&x| x == m as u8) {
            return p;
        }
        self.palette.push(m as u8);
        let need = match self.palette.len() {
            0..=1 => 0,
            2 => 1,
            3..=4 => 2,
            5..=16 => 4,
            _ => 8,
        };
        if need > self.bits {
            self.repack(need);
        }
        self.palette.len() - 1
    }

    /// Quita de la paleta los materiales que ya no se usan y achica los
    /// índices si se puede (después de construir o de destruir mucho).
    pub fn compact(&mut self) {
        // Con 1 o 2 bits lo que se ahorra es poco y revisar cuesta.
        if self.bits <= 2 {
            return;
        }
        let mut used = vec![false; self.palette.len()];
        for i in 0..CHUNK_VOLUME {
            used[self.read(i)] = true;
        }
        if used.iter().all(|u| *u) && self.palette.len() > (1 << self.bits) / 2 {
            return;
        }
        let mut remap = vec![0usize; self.palette.len()];
        let mut palette = Vec::new();
        for (i, u) in used.iter().enumerate() {
            if *u {
                remap[i] = palette.len();
                palette.push(self.palette[i]);
            }
        }
        let bits = match palette.len() {
            0..=1 => 0,
            2 => 1,
            3..=4 => 2,
            5..=16 => 4,
            _ => 8,
        };
        let mut out = Chunk {
            palette,
            bits,
            data: vec![
                0u64;
                if bits == 0 {
                    0
                } else {
                    CHUNK_VOLUME * bits as usize / 64
                }
            ]
            .into_boxed_slice(),
            solid: self.solid,
        };
        if bits > 0 {
            for i in 0..CHUNK_VOLUME {
                out.write(i, remap[self.read(i)]);
            }
        }
        *self = out;
    }

    /// Bytes que ocupa el chunk en memoria (aprox.).
    pub fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.palette.capacity() + self.data.len() * 8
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paleta_crece_y_se_compacta() {
        let mut c = Chunk::default();
        assert_eq!(c.memory_bytes(), std::mem::size_of::<Chunk>() + 1);
        let mats = [
            Material::Tierra,
            Material::Concreto,
            Material::Ladrillo,
            Material::Madera,
            Material::Vidrio,
        ];
        for (i, m) in mats.iter().enumerate() {
            c.set(IVec3::new(i as i32, 3, 7), *m);
        }
        for (i, m) in mats.iter().enumerate() {
            assert_eq!(c.get(IVec3::new(i as i32, 3, 7)), *m);
        }
        assert_eq!(c.solid_count(), 5);
        assert_eq!(c.bits, 4);
        for i in 1..5 {
            c.set(IVec3::new(i, 3, 7), Material::Aire);
        }
        c.compact();
        assert_eq!(c.bits, 1);
        assert_eq!(c.get(IVec3::new(0, 3, 7)), Material::Tierra);
        assert_eq!(c.get(IVec3::new(1, 3, 7)), Material::Aire);
        c.fill_local(IVec3::ZERO, IVec3::splat(31), Material::RocaBase);
        assert_eq!(c.solid_count() as usize, CHUNK_VOLUME);
        assert_eq!(c.get(IVec3::new(9, 9, 9)), Material::RocaBase);
    }
}
