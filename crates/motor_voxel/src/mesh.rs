//! Mallado de chunks: solo se generan las caras de vóxeles sólidos que tocan
//! aire, así el interior de las paredes no cuesta nada en la GPU.

use crate::suave::{self, Modo};
use crate::{CHUNK_SIZE, Material, VOXEL_SIZE, World};
use glam::IVec3;

/// Malla de un chunk lista para subir a la GPU (posiciones en metros).
#[derive(Default, Clone, Debug)]
pub struct ChunkMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

impl ChunkMesh {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// Las 6 caras de un cubo unitario: normal y 4 esquinas (orden antihorario visto desde fuera).
const FACES: [(IVec3, [[i32; 3]; 4]); 6] = [
    (IVec3::X, [[1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]]),
    (IVec3::NEG_X, [[0, 0, 1], [0, 1, 1], [0, 1, 0], [0, 0, 0]]),
    (IVec3::Y, [[0, 1, 0], [0, 1, 1], [1, 1, 1], [1, 1, 0]]),
    (IVec3::NEG_Y, [[0, 0, 1], [0, 0, 0], [1, 0, 0], [1, 0, 1]]),
    (IVec3::Z, [[1, 0, 1], [1, 1, 1], [0, 1, 1], [0, 0, 1]]),
    (IVec3::NEG_Z, [[0, 0, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0]]),
];

/// ¿Se ve la cara de un vóxel `m` que da contra `neighbor`?
#[inline]
fn face_visible(m: Material, neighbor: Material) -> bool {
    if !neighbor.is_solid() {
        return true;
    }
    // A través del vidrio se ven las caras de lo que hay detrás, pero no
    // las caras internas entre dos vóxeles de vidrio.
    neighbor == Material::Vidrio && m != Material::Vidrio
}

/// Genera la malla del chunk `key` con mallado *greedy*: une en un solo
/// rectángulo las caras contiguas del mismo material y orientación, lo que
/// reduce mucho los triángulos en paredes, techos y terreno.
pub fn mesh_chunk(world: &World, key: IVec3) -> ChunkMesh {
    mesh_chunk_nivel(world, key, 0)
}

/// Como [`mesh_chunk`] para un mundo de nivel de detalle `nivel` (vóxeles
/// 2^nivel veces más grandes): el paso de la malla suave se ajusta para que
/// mida lo mismo en metros.
pub fn mesh_chunk_nivel(world: &World, key: IVec3, nivel: usize) -> ChunkMesh {
    let (modo, paso) = suave::config();
    mesh_chunk_con(world, key, modo, (paso >> nivel).max(1))
}

/// Malla con un modo y paso dados (ver [`suave`]).
pub fn mesh_chunk_con(world: &World, key: IVec3, modo: Modo, paso: i32) -> ChunkMesh {
    let mut mesh = ChunkMesh::default();
    let muestras = (modo != Modo::Cubos).then(|| suave::Muestras::del_chunk(world, key, paso));
    if let Some(m) = &muestras {
        suave::mallar(world, key, modo, paso, m, &mut mesh);
    }
    // ¿Este vóxel va en cubos? Los de material suave solo si están sueltos.
    let en_cubos = |m: Material, p: IVec3| {
        !suave::es_suave(modo, m) || muestras.as_ref().is_some_and(|s| s.es_suelto(p))
    };
    let Some(chunk) = world.chunk(key) else {
        return mesh;
    };
    let base = key * CHUNK_SIZE;
    let n = CHUNK_SIZE as usize;
    let mut mask = vec![0u8; n * n];

    for (normal, corners) in FACES {
        // Eje de la normal y los dos ejes del plano de la cara.
        let axis = if normal.x != 0 {
            0
        } else if normal.y != 0 {
            1
        } else {
            2
        };
        let (ua, va) = ((axis + 1) % 3, (axis + 2) % 3);
        for slice in 0..CHUNK_SIZE {
            // 1) Máscara de caras visibles en esta capa.
            for v in 0..CHUNK_SIZE {
                for u in 0..CHUNK_SIZE {
                    let mut local = IVec3::ZERO;
                    local[axis] = slice;
                    local[ua] = u;
                    local[va] = v;
                    let m = chunk.get(local);
                    let mut visible = 0u8;
                    if m.is_solid() && en_cubos(m, base + local) {
                        let nb = local + normal;
                        let inside =
                            nb.cmpge(IVec3::ZERO).all() && nb.cmplt(IVec3::splat(CHUNK_SIZE)).all();
                        let neighbor = if inside {
                            chunk.get(nb)
                        } else {
                            world.get(base + nb)
                        };
                        // En modo mixto la superficie suave no coincide justo
                        // con los vóxeles: se dibujan también las caras que dan
                        // contra material suave cerca de la superficie, para
                        // que no quede una rendija entre cubos y terreno.
                        let junto_a_suave = !en_cubos(neighbor, base + nb) && {
                            let g = base + nb;
                            (1..=paso).any(|k| {
                                [
                                    IVec3::Y,
                                    IVec3::NEG_Y,
                                    IVec3::X,
                                    IVec3::NEG_X,
                                    IVec3::Z,
                                    IVec3::NEG_Z,
                                ]
                                .iter()
                                .any(|d| !world.get(g + *d * k).is_solid())
                            })
                        };
                        if face_visible(m, neighbor) || junto_a_suave {
                            visible = m as u8;
                        }
                    }
                    mask[v as usize * n + u as usize] = visible;
                }
            }
            // 2) Unir rectángulos del mismo material.
            for v in 0..n {
                let mut u = 0;
                while u < n {
                    let m = mask[v * n + u];
                    if m == 0 {
                        u += 1;
                        continue;
                    }
                    let mut w = 1;
                    while u + w < n && mask[v * n + u + w] == m {
                        w += 1;
                    }
                    let mut h = 1;
                    'grow: while v + h < n {
                        for k in 0..w {
                            if mask[(v + h) * n + u + k] != m {
                                break 'grow;
                            }
                        }
                        h += 1;
                    }
                    for dv in 0..h {
                        for k in 0..w {
                            mask[(v + dv) * n + u + k] = 0;
                        }
                    }
                    // 3) Emitir el rectángulo.
                    let material = Material::from_u8(m);
                    let start = mesh.positions.len() as u32;
                    for c in corners {
                        let mut p = base;
                        p[axis] += slice + c[axis];
                        p[ua] += u as i32 + c[ua] * w as i32;
                        p[va] += v as i32 + c[va] * h as i32;
                        mesh.positions.push((p.as_vec3() * VOXEL_SIZE).to_array());
                        mesh.normals.push(normal.as_vec3().to_array());
                        mesh.colors.push(material.color());
                    }
                    mesh.indices.extend_from_slice(&[
                        start,
                        start + 1,
                        start + 2,
                        start,
                        start + 2,
                        start + 3,
                    ]);
                    u += w;
                }
            }
        }
    }
    mesh
}

/// Malla de una lista suelta de vóxeles (escombros), en metros, relativa a
/// `origin` (en vóxeles) para poder moverla con una transformación.
pub fn mesh_voxels(voxels: &[(IVec3, Material)], origin: IVec3) -> ChunkMesh {
    let set: rustc_hash::FxHashSet<IVec3> = voxels.iter().map(|(p, _)| *p).collect();
    let mut mesh = ChunkMesh::default();
    for &(p, m) in voxels {
        for (normal, corners) in FACES {
            if set.contains(&(p + normal)) {
                continue;
            }
            let start = mesh.positions.len() as u32;
            for c in corners {
                let v = (p - origin + IVec3::from_array(c)).as_vec3() * VOXEL_SIZE;
                mesh.positions.push(v.to_array());
                mesh.normals.push(normal.as_vec3().to_array());
                mesh.colors.push(m.color());
            }
            mesh.indices.extend_from_slice(&[
                start,
                start + 1,
                start + 2,
                start,
                start + 2,
                start + 3,
            ]);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_voxel_has_six_faces() {
        let mut w = World::new();
        w.set(IVec3::new(3, 3, 3), Material::Ladrillo);
        let m = mesh_chunk(&w, IVec3::ZERO);
        assert_eq!(m.triangle_count(), 12);
    }

    #[test]
    fn greedy_merges_a_wall_into_few_quads() {
        let mut w = World::new();
        w.fill_box(IVec3::ZERO, IVec3::new(15, 15, 0), Material::Ladrillo);
        let m = mesh_chunk(&w, IVec3::ZERO);
        // Una pared plana: 6 rectángulos (uno por cara), 12 triángulos.
        assert_eq!(m.triangle_count(), 12);
    }

    #[test]
    fn hidden_faces_are_culled_across_chunks() {
        let mut w = World::new();
        // Dos vóxeles a ambos lados del borde entre chunks.
        w.set(IVec3::new(31, 0, 0), Material::Concreto);
        w.set(IVec3::new(32, 0, 0), Material::Concreto);
        let a = mesh_chunk(&w, IVec3::ZERO);
        let b = mesh_chunk(&w, IVec3::new(1, 0, 0));
        assert_eq!(a.triangle_count() + b.triangle_count(), 20);
    }
}
