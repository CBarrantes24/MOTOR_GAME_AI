//! Nivel de detalle (LOD): una copia del mundo a mitad de resolución
//! (vóxeles de 50 cm) para dibujar lo lejano con menos triángulos.
//!
//! Un chunk LOD cubre una *región* de 2×2×2 chunks del mundo original.

use crate::{CHUNK_SIZE, Chunk, World};
use glam::IVec3;

/// Región (chunk del mundo LOD) a la que pertenece un chunk del mundo.
#[inline]
pub fn region_of(chunk: IVec3) -> IVec3 {
    chunk.div_euclid(IVec3::splat(2))
}

/// Calcula el chunk LOD de una región. Cada vóxel LOD resume 2×2×2 vóxeles:
/// es sólido si alguno lo es y toma el material del más alto (así el césped
/// y los techos conservan su color visto de lejos).
pub fn lod_chunk(world: &World, region: IVec3) -> Option<Chunk> {
    let mut out = Chunk::default();
    let half = CHUNK_SIZE / 2;
    let mut any = false;
    for sub in 0..8 {
        let o = IVec3::new(sub & 1, (sub >> 1) & 1, (sub >> 2) & 1);
        let Some(src) = world.chunk(region * 2 + o) else {
            continue;
        };
        if src.is_empty() {
            continue;
        }
        any = true;
        for y in 0..half {
            for z in 0..half {
                for x in 0..half {
                    let p = IVec3::new(x, y, z) * 2;
                    let mut m = None;
                    'buscar: for dy in [1, 0] {
                        for dz in 0..2 {
                            for dx in 0..2 {
                                let v = src.get(p + IVec3::new(dx, dy, dz));
                                if v.is_solid() {
                                    m = Some(v);
                                    break 'buscar;
                                }
                            }
                        }
                    }
                    if let Some(m) = m {
                        out.set(o * half + IVec3::new(x, y, z), m);
                    }
                }
            }
        }
    }
    (any && !out.is_empty()).then_some(out)
}

/// Mundo LOD completo.
pub fn build_lod(world: &World) -> World {
    let mut regions: Vec<IVec3> = world.chunk_keys().into_iter().map(region_of).collect();
    regions.sort_by_key(|k| (k.y, k.z, k.x));
    regions.dedup();
    let mut lod = World::new();
    for r in regions {
        update_region(world, &mut lod, r);
    }
    lod
}

/// Recalcula una región del mundo LOD tras un cambio.
pub fn update_region(world: &World, lod: &mut World, region: IVec3) {
    lod.put_chunk(region, lod_chunk(world, region));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Material;

    #[test]
    fn lod_conserva_forma_y_material_de_arriba() {
        let mut w = World::new();
        // Suelo de tierra con césped encima, cruzando varias regiones.
        w.fill_box(IVec3::new(0, 0, 0), IVec3::new(99, 2, 99), Material::Tierra);
        w.fill_box(
            IVec3::new(0, 3, 0),
            IVec3::new(99, 3, 99),
            Material::Vegetacion,
        );
        w.set(IVec3::new(70, 10, 70), Material::Metal);
        let lod = build_lod(&w);
        // Vóxel LOD (0,1,0) resume y = 2..3: césped arriba.
        assert_eq!(lod.get(IVec3::new(0, 1, 0)), Material::Vegetacion);
        assert_eq!(lod.get(IVec3::new(0, 0, 0)), Material::Tierra);
        assert_eq!(lod.get(IVec3::new(0, 2, 0)), Material::Aire);
        // Un vóxel suelto no desaparece.
        assert_eq!(lod.get(IVec3::new(35, 5, 35)), Material::Metal);
        assert!(lod.solid_count() < w.solid_count());
    }
}
