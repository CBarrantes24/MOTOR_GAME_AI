//! Generador de ciudad en un valle, inspirado en la geografía de Medellín:
//! un río canalizado por el fondo del valle, un centro plano con cuadras y
//! torres, laderas con barrios de ladrillo en terrazas que trepan los cerros,
//! y cerros verdes arriba.
//!
//! Todo sale de la semilla: la misma semilla genera siempre la misma ciudad.

use crate::{EdificioD as Edificio, construir_edificio, d};
use glam::IVec3;
use motor_voxel::{Material, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ciudad {
    /// Semilla del generador.
    #[serde(default)]
    pub semilla: u64,
    /// Tamaño en X (metros). El río corre a lo largo de Z por el centro.
    pub ancho: f32,
    /// Tamaño en Z (metros).
    pub fondo: f32,
    /// Altura de los cerros en los bordes del valle (metros).
    #[serde(default = "default_altura")]
    pub altura_cerros: f32,
    /// Fracción de lotes de ladera ocupados por casas (0 a 1).
    #[serde(default = "default_densidad")]
    pub densidad: f32,
}

fn default_altura() -> f32 {
    40.0
}
fn default_densidad() -> f32 {
    0.85
}

/// Altura del fondo del valle sobre la roca base.
const BASE: i32 = 8;
/// Medio ancho del canal del río (vóxeles).
const RIO: i32 = 12;
/// Cuadra del centro: 80 vóxeles (20 m) más calle de 16 (4 m).
const CUADRA: i32 = 96;
const CALLE: i32 = 16;
/// Lote de ladera: 20 vóxeles (5 m), con callejón incluido.
const LOTE: i32 = 22;

/// Hash entero determinista.
fn hash(seed: u64, x: i32, z: i32) -> u64 {
    let mut h = seed ^ 0x9E37_79B9_7F4A_7C15;
    h ^= (x as u32 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = h.rotate_left(31).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= (z as u32 as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    h ^= h >> 32;
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^ (h >> 29)
}

fn unit(seed: u64, x: i32, z: i32) -> f32 {
    (hash(seed, x, z) >> 40) as f32 / (1u64 << 24) as f32
}

/// Ruido de valor 2D suavizado, en [0, 1].
fn value_noise(seed: u64, x: f32, z: f32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let (sx, sz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
    let (ix, iz) = (x0 as i32, z0 as i32);
    let a = unit(seed, ix, iz);
    let b = unit(seed, ix + 1, iz);
    let c = unit(seed, ix, iz + 1);
    let d = unit(seed, ix + 1, iz + 1);
    let ab = a + (b - a) * sx;
    let cd = c + (d - c) * sx;
    ab + (cd - ab) * sz
}

/// Ruido fractal (4 octavas), en [-1, 1] aproximadamente.
fn fbm(seed: u64, x: f32, z: f32) -> f32 {
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..4 {
        sum += amp * value_noise(seed.wrapping_add(o * 1013), x * freq, z * freq);
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm * 2.0 - 1.0
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zona {
    Rio,
    Centro,
    Ladera,
    Cerro,
}

/// Campos del terreno precalculados por columna.
pub struct Terreno {
    pub ancho: i32,
    pub fondo: i32,
    alturas: Vec<i32>,
    zonas: Vec<Zona>,
    rio_x: Vec<f32>,
}

impl Terreno {
    pub fn altura(&self, x: i32, z: i32) -> i32 {
        self.alturas
            [(z.clamp(0, self.fondo - 1) * self.ancho + x.clamp(0, self.ancho - 1)) as usize]
    }
    pub fn zona(&self, x: i32, z: i32) -> Zona {
        self.zonas[(z.clamp(0, self.fondo - 1) * self.ancho + x.clamp(0, self.ancho - 1)) as usize]
    }
    pub fn rio_x(&self, z: i32) -> f32 {
        self.rio_x[z.clamp(0, self.fondo - 1) as usize]
    }
}

impl Ciudad {
    pub fn terreno(&self) -> Terreno {
        let (ancho, fondo) = (d(self.ancho), d(self.fondo));
        let s = self.semilla;
        let medio = ancho as f32 * 0.5;
        let centro = medio * 0.36; // medio ancho de la franja plana del centro
        let rio_x: Vec<f32> = (0..fondo)
            .map(|z| {
                medio
                    + (z as f32 * 0.006 + (s % 97) as f32).sin() * medio * 0.05
                    + fbm(s ^ 7, 0.0, z as f32 / 200.0) * medio * 0.04
            })
            .collect();
        let mut alturas = vec![0; (ancho * fondo) as usize];
        let mut zonas = vec![Zona::Centro; (ancho * fondo) as usize];
        for z in 0..fondo {
            for x in 0..ancho {
                let d = (x as f32 - rio_x[z as usize]).abs();
                let t = ((d - centro) / (medio - centro)).clamp(0.0, 1.0);
                let ruido = fbm(s, x as f32 / 90.0, z as f32 / 90.0);
                let h = BASE as f32
                    + crate::d(self.altura_cerros) as f32 * t.powf(1.5)
                    + ruido * 18.0 * t;
                let i = (z * ancho + x) as usize;
                alturas[i] = h.round().max(BASE as f32) as i32;
                zonas[i] = if d <= (RIO + 2) as f32 {
                    Zona::Rio
                } else if t <= 0.0 {
                    Zona::Centro
                } else if t < 0.72 {
                    Zona::Ladera
                } else {
                    Zona::Cerro
                };
            }
        }
        Terreno {
            ancho,
            fondo,
            alturas,
            zonas,
            rio_x,
        }
    }

    /// Punto de inicio (celdas de diseño de 25 cm): en una calle del centro, lo más cerca
    /// posible del medio del mapa.
    pub fn punto_inicio(&self) -> [f32; 3] {
        let t = self.terreno();
        let medio_z = t.fondo / 2;
        for dz in 0..t.fondo / 2 {
            for z in [medio_z + dz, medio_z - dz] {
                let rx = t.rio_x(z) as i32;
                for dx in (RIO + 4)..t.ancho / 2 {
                    for x in [rx + dx, rx - dx] {
                        if t.zona(x, z) == Zona::Centro && en_calle(x, z) {
                            return [x as f32 + 0.5, (t.altura(x, z) + 1) as f32, z as f32 + 0.5];
                        }
                    }
                }
            }
        }
        let x = t.rio_x(medio_z) as i32 + RIO + 8;
        [
            x as f32 + 0.5,
            (t.altura(x, medio_z) + 1) as f32,
            medio_z as f32 + 0.5,
        ]
    }

    pub fn construir(&self, w: &mut World) {
        let t = self.terreno();
        let s = self.semilla;

        // 1) Terreno y río.
        for z in 0..t.fondo {
            for x in 0..t.ancho {
                let h = t.altura(x, z);
                let d = (x as f32 - t.rio_x(z)).abs() as i32;
                if d < RIO {
                    // Lecho del río, 4 vóxeles por debajo del valle.
                    w.fill_box(
                        IVec3::new(x, 1, z),
                        IVec3::new(x, BASE - 4, z),
                        Material::Tierra,
                    );
                } else if d < RIO + 2 {
                    // Muros del canal.
                    w.fill_box(
                        IVec3::new(x, 1, z),
                        IVec3::new(x, BASE + 2, z),
                        Material::Concreto,
                    );
                } else {
                    w.fill_box(IVec3::new(x, 1, z), IVec3::new(x, h, z), Material::Tierra);
                    let techo = if t.zona(x, z) == Zona::Centro && en_calle(x, z) {
                        Material::Asfalto
                    } else {
                        Material::Vegetacion // pasto
                    };
                    w.set(IVec3::new(x, h, z), techo);
                }
            }
        }

        // 2) Centro: torres por cuadra.
        let mut cz = 0;
        while cz + CUADRA <= t.fondo {
            let mut cx = 0;
            while cx + CUADRA <= t.ancho {
                let (x0, z0) = (cx + CALLE, cz + CALLE);
                let (x1, z1) = (cx + CUADRA - 1, cz + CUADRA - 1);
                if cuadra_construida(&t, cx, cz) {
                    construir_cuadra(
                        w,
                        s,
                        IVec3::new(x0, t.altura(x0, z0), z0),
                        x1 - x0 + 1,
                        z1 - z0 + 1,
                    );
                }
                cx += CUADRA;
            }
            cz += CUADRA;
        }

        // 3) Laderas: casas en terrazas. 4) Cerros: árboles.
        let mut lz = 0;
        while lz + LOTE <= t.fondo {
            let mut lx = 0;
            while lx + LOTE <= t.ancho {
                let (mx, mz) = (lx + LOTE / 2, lz + LOTE / 2);
                let r = unit(s ^ 0xCA5A, lx, lz);
                match t.zona(mx, mz) {
                    Zona::Ladera if lote_libre(&t, lx, lz, Zona::Ladera) && r < self.densidad => {
                        construir_casa(w, &t, s, lx, lz);
                    }
                    Zona::Cerro if r < 0.35 => {
                        let x = lx + 4 + (hash(s, lx, lz) % (LOTE as u64 - 8)) as i32;
                        let z = lz + 4 + (hash(s ^ 3, lx, lz) % (LOTE as u64 - 8)) as i32;
                        construir_arbol(w, s, IVec3::new(x, t.altura(x, z) + 1, z));
                    }
                    Zona::Centro
                        if r < 0.4
                            && !en_calle(mx, mz)
                            && !cuadra_construida(
                                &t,
                                mx.div_euclid(CUADRA) * CUADRA,
                                mz.div_euclid(CUADRA) * CUADRA,
                            ) =>
                    {
                        construir_arbol(w, s, IVec3::new(mx, t.altura(mx, mz) + 1, mz));
                    }
                    Zona::Ladera if r < self.densidad + 0.08 => {
                        let (x, z) = (mx, mz);
                        construir_arbol(w, s, IVec3::new(x, t.altura(x, z) + 1, z));
                    }
                    _ => {}
                }
                lx += LOTE;
            }
            lz += LOTE;
        }
    }
}

/// ¿La cuadra que empieza en (cx, cz) queda entera en el centro?
fn cuadra_construida(t: &Terreno, cx: i32, cz: i32) -> bool {
    let (x0, z0, x1, z1) = (cx + CALLE, cz + CALLE, cx + CUADRA - 1, cz + CUADRA - 1);
    x1 < t.ancho
        && z1 < t.fondo
        && [(x0, z0), (x1, z0), (x0, z1), (x1, z1)]
            .iter()
            .all(|&(x, z)| t.zona(x, z) == Zona::Centro)
}

fn en_calle(x: i32, z: i32) -> bool {
    x.rem_euclid(CUADRA) < CALLE || z.rem_euclid(CUADRA) < CALLE
}

fn lote_libre(t: &Terreno, lx: i32, lz: i32, zona: Zona) -> bool {
    [
        (lx, lz),
        (lx + LOTE - 1, lz),
        (lx, lz + LOTE - 1),
        (lx + LOTE - 1, lz + LOTE - 1),
    ]
    .iter()
    .all(|&(x, z)| t.zona(x, z) == zona)
}

/// Rng determinista para decisiones dentro de una cuadra o un lote.
struct Dados(u64);
impl Dados {
    fn new(seed: u64, x: i32, z: i32) -> Self {
        Dados(hash(seed, x, z))
    }
    fn rango(&mut self, lo: i32, hi: i32) -> i32 {
        self.0 = hash(self.0, lo, hi);
        lo + (self.0 % (hi - lo + 1) as u64) as i32
    }
}

fn construir_cuadra(w: &mut World, s: u64, o: IVec3, ancho: i32, fondo: i32) {
    let mut d = Dados::new(s ^ 0xC0DE, o.x, o.z);
    // Andén de concreto alrededor de la cuadra.
    w.fill_box(
        o,
        o + IVec3::new(ancho - 1, 0, fondo - 1),
        Material::Concreto,
    );
    // Dos o cuatro edificios por cuadra.
    let partes = if d.rango(0, 2) == 0 { 1 } else { 2 };
    let (pw, pf) = (ancho / partes, fondo / 2);
    for i in 0..partes {
        for j in 0..2 {
            let ew = pw - 8;
            let ef = pf - 8;
            let pisos = if d.rango(0, 4) == 0 {
                d.rango(10, 18)
            } else {
                d.rango(3, 8)
            } as u32;
            let muros = match d.rango(0, 4) {
                0 | 1 => Material::Concreto,
                2 => Material::Vidrio,
                _ => Material::Ladrillo,
            };
            let e = Edificio {
                origen: [o.x + i * pw + 4, o.y, o.z + j * pf + 4],
                ancho: ew as u32,
                fondo: ef as u32,
                pisos,
                altura_piso: 12,
                material_muros: muros,
                material_losas: Material::Concreto,
                ventanas: muros != Material::Vidrio,
                puerta: true,
            };
            construir_edificio(w, &e);
            // Puerta trasera para poder atravesar la manzana.
            let ox = e.origen[0] + ew / 2;
            w.fill_box(
                IVec3::new(ox - 1, o.y + 1, e.origen[2] + ef - 1),
                IVec3::new(ox + 2, o.y + 8, e.origen[2] + ef - 1),
                Material::Aire,
            );
        }
    }
}

fn construir_casa(w: &mut World, t: &Terreno, s: u64, lx: i32, lz: i32) {
    let mut d = Dados::new(s ^ 0xCA5A, lx, lz);
    let ancho = d.rango(13, 18);
    let fondo = d.rango(13, 18);
    let ox = lx + 2 + d.rango(0, LOTE - 4 - ancho).max(0);
    let oz = lz + 2;
    // Terraza: la casa se apoya en la altura más baja del lote y se excava
    // la ladera por encima (como las casas de los barrios en pendiente).
    let mut base = i32::MAX;
    let mut tope = i32::MIN;
    for z in oz..oz + fondo {
        for x in ox..ox + ancho {
            base = base.min(t.altura(x, z));
            tope = tope.max(t.altura(x, z));
        }
    }
    if tope > base {
        w.fill_box(
            IVec3::new(ox, base + 1, oz),
            IVec3::new(ox + ancho - 1, tope, oz + fondo - 1),
            Material::Aire,
        );
    }
    let pisos = match d.rango(0, 9) {
        0..=2 => 1,
        3..=6 => 2,
        7..=8 => 3,
        _ => 4,
    };
    let madera = d.rango(0, 11) == 0;
    let e = Edificio {
        origen: [ox, base, oz],
        ancho: ancho as u32,
        fondo: fondo as u32,
        pisos,
        altura_piso: 11,
        material_muros: if madera {
            Material::Madera
        } else {
            Material::Ladrillo
        },
        material_losas: Material::Concreto,
        ventanas: true,
        puerta: true,
    };
    construir_edificio(w, &e);
}

fn construir_arbol(w: &mut World, s: u64, p: IVec3) {
    let mut d = Dados::new(s ^ 0x7EE, p.x, p.z);
    let alto = d.rango(6, 12);
    w.fill_box(p, p + IVec3::new(0, alto, 0), Material::Madera);
    let r = d.rango(2, 4);
    let c = p + IVec3::new(0, alto, 0);
    w.fill_box(
        c - IVec3::new(r, 1, r),
        c + IVec3::new(r, r + 1, r),
        Material::Vegetacion,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ciudad() -> Ciudad {
        Ciudad {
            semilla: 7,
            ancho: 96.0,
            fondo: 72.0,
            altura_cerros: 30.0,
            densidad: 0.85,
        }
    }

    #[test]
    fn determinista() {
        let (mut a, mut b) = (World::new(), World::new());
        ciudad().construir(&mut a);
        ciudad().construir(&mut b);
        assert_eq!(a.solid_count(), b.solid_count());
        assert!(a.solid_count() > 1_000_000);
    }

    #[test]
    fn valle_con_rio_y_cerros() {
        let t = ciudad().terreno();
        let z = t.fondo / 2;
        let rx = t.rio_x(z) as i32;
        assert_eq!(t.zona(rx, z), Zona::Rio);
        assert!(
            t.altura(0, z) > t.altura(rx + 40, z) + 60,
            "los bordes son cerros altos"
        );
        assert_eq!(t.zona(0, z), Zona::Cerro);
    }

    #[test]
    fn inicio_en_calle_del_centro() {
        let c = ciudad();
        let p = c.punto_inicio();
        let mut w = World::new();
        c.construir(&mut w);
        let suelo = IVec3::new(p[0] as i32, p[1] as i32 - 1, p[2] as i32);
        assert_eq!(w.get(suelo), Material::Asfalto);
        assert_eq!(w.get(suelo + IVec3::Y), Material::Aire);
    }
}
