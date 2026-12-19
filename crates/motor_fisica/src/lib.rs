//! Física del motor.
//!
//! - [`Personaje`]: controlador de personaje contra la rejilla de vóxeles
//!   (caminar, correr, saltar, subir escalones, entrar por puertas).
//! - [`Escombros`]: pedazos sueltos como cuerpos rígidos (Rapier) que caen,
//!   ruedan y vuelven a pegarse al mundo como vóxeles al detenerse.
//!
//! Unidades: todo en vóxeles (1 vóxel = 0,25 m) y segundos.

mod personaje;

pub use personaje::{Intencion, Personaje};

mod escombros;
pub use escombros::{Cuerpo, Escombros, Evento};
