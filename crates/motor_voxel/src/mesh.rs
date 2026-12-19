//! Mallado de chunks: solo se generan las caras de vóxeles sólidos que tocan
//! aire, así el interior de las paredes no cuesta nada en la GPU.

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

/// Genera la malla del chunk `key`. Consulta el mundo para las caras del borde.
pub fn mesh_chunk(world: &World, key: IVec3) -> ChunkMesh {
    let mut mesh = ChunkMesh::default();
    let Some(chunk) = world.chunk(key) else {
        return mesh;
    };
    let base = key * CHUNK_SIZE;

    for y in 0..CHUNK_SIZE {
        for z in 0..CHUNK_SIZE {
            for x in 0..CHUNK_SIZE {
                let local = IVec3::new(x, y, z);
                let m = chunk.get(local);
                if !m.is_solid() {
                    continue;
                }
                let p = base + local;
                for (normal, corners) in FACES {
                    let n = local + normal;
                    let inside =
                        n.cmpge(IVec3::ZERO).all() && n.cmplt(IVec3::splat(CHUNK_SIZE)).all();
                    let neighbor = if inside {
                        chunk.get(n)
                    } else {
                        world.get(p + normal)
                    };
                    if neighbor.is_solid() && neighbor != Material::Vidrio {
                        continue;
                    }
                    if neighbor == m {
                        continue; // vidrio junto a vidrio: sin cara interna
                    }
                    let start = mesh.positions.len() as u32;
                    for c in corners {
                        let v = (p + IVec3::from_array(c)).as_vec3() * VOXEL_SIZE;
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
