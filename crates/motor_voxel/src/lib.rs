//! Mundo de vóxeles destructible.
//!
//! - [`Material`]: qué es cada vóxel (dureza, densidad, color).
//! - [`Chunk`] y [`World`]: almacenamiento por bloques de 32³ vóxeles.
//! - [`World::explode`]: destrucción por esfera con potencia, más la
//!   comprobación de integridad estructural que suelta los pedazos que
//!   quedan sin apoyo (escombros).
//! - [`mesh::mesh_chunk`]: genera la malla visible de un chunk (solo caras
//!   expuestas al aire), lista para subir a la GPU.
//!
//! Escala: un vóxel mide [`VOXEL_SIZE`] metros.

mod chunk;
pub mod estructura;
/// Gravedad de la Tierra (m/s²): la usan el personaje, los escombros y el
/// peso de las estructuras.
pub const GRAVEDAD: f32 = 9.81;

pub mod lod;
mod material;
pub mod mesh;
pub mod suave;
mod world;

pub use chunk::{CHUNK_SIZE, CHUNK_VOLUME, Chunk};
pub use material::Material;
pub use world::{Debris, Explosion, ExplosionResult, World};

include!(concat!(env!("OUT_DIR"), "/tamano_voxel.rs"));

/// Metros a vóxeles (redondeado).
#[inline]
pub fn vox(metros: f32) -> i32 {
    (metros / VOXEL_SIZE).round() as i32
}

/// Metros a vóxeles, al menos 1.
#[inline]
pub fn vox1(metros: f32) -> i32 {
    vox(metros).max(1)
}
