//! Formato de escena en JSON.
//!
//! Una escena describe el mundo con datos, no con código: suelo, cajas,
//! edificios y barrios enteros. Así un LLM puede crear o modificar un nivel
//! escribiendo un archivo de texto validado por JSON Schema
//! (`motor esquema` lo imprime).
//!
//! Todas las medidas están en vóxeles (1 vóxel = 0,25 m).

pub mod ciudad;

use glam::{IVec3, Vec3};
use motor_voxel::{Explosion, Material, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Escena completa: el mundo inicial y, opcionalmente, acciones a simular.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Escena {
    /// Nombre legible de la escena.
    pub nombre: String,
    /// Suelo base del mapa.
    pub suelo: Suelo,
    /// Elementos que se construyen en orden (los posteriores sobrescriben).
    #[serde(default)]
    pub elementos: Vec<Elemento>,
    /// Acciones que se aplican tras construir el mundo, en orden.
    #[serde(default)]
    pub acciones: Vec<Accion>,
}

/// Suelo: una capa de roca base indestructible (y = 0) y capas de tierra encima.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Suelo {
    /// Tamaño en X (vóxeles).
    pub ancho: u32,
    /// Tamaño en Z (vóxeles).
    pub fondo: u32,
    /// Capas de tierra sobre la roca base.
    #[serde(default = "default_capas_tierra")]
    pub capas_tierra: u32,
}

fn default_capas_tierra() -> u32 {
    2
}

/// Algo que se construye en el mundo.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub enum Elemento {
    /// Caja maciza entre dos esquinas (inclusive).
    Caja {
        min: [i32; 3],
        max: [i32; 3],
        material: Material,
    },
    /// Edificio hueco con pisos, ventanas y puerta: se puede entrar.
    Edificio(Edificio),
    /// Barrio en ladera generado a partir de una semilla (determinista).
    Barrio(Barrio),
    /// Ciudad completa en un valle: río, centro con torres, barrios en las
    /// laderas y cerros verdes. Ocupa desde (0, 0, 0) hasta (ancho, -, fondo).
    Ciudad(ciudad::Ciudad),
    /// Lugar real (OpenStreetMap + relieve) descargado con
    /// `motor mapa descargar <carpeta>`.
    MapaReal(motor_mapa::MapaReal),
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edificio {
    /// Esquina mínima (x, y, z); y es el nivel del primer piso.
    pub origen: [i32; 3],
    /// Tamaño en X (mínimo 6).
    pub ancho: u32,
    /// Tamaño en Z (mínimo 6).
    pub fondo: u32,
    /// Número de pisos (1 a 30).
    pub pisos: u32,
    /// Altura de cada piso en vóxeles (12 = 3 m).
    #[serde(default = "default_altura_piso")]
    pub altura_piso: u32,
    #[serde(default = "default_muros")]
    pub material_muros: Material,
    #[serde(default = "default_losas")]
    pub material_losas: Material,
    #[serde(default = "si")]
    pub ventanas: bool,
    #[serde(default = "si")]
    pub puerta: bool,
}

fn default_altura_piso() -> u32 {
    12
}
fn default_muros() -> Material {
    Material::Ladrillo
}
fn default_losas() -> Material {
    Material::Concreto
}
fn si() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Barrio {
    /// Esquina mínima del barrio a nivel del suelo.
    pub origen: [i32; 3],
    /// Casas en X.
    pub casas_x: u32,
    /// Casas en Z (hacia arriba de la ladera).
    pub casas_z: u32,
    /// Cuántos vóxeles sube el terreno por cada fila de casas.
    #[serde(default = "default_pendiente")]
    pub pendiente: u32,
    /// Pisos máximos por casa (1 a 5).
    #[serde(default = "default_pisos_max")]
    pub pisos_max: u32,
    /// Semilla: la misma semilla genera siempre el mismo barrio.
    #[serde(default)]
    pub semilla: u64,
}

fn default_pendiente() -> u32 {
    6
}
fn default_pisos_max() -> u32 {
    3
}

/// Acción que modifica el mundo.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub enum Accion {
    /// Esfera de destrucción. Rompe todo material con dureza <= potencia.
    /// Durezas: vidrio 1, madera 2, tierra 3, ladrillo 4, concreto 6, metal 9.
    Explosion {
        centro: [f32; 3],
        radio: f32,
        potencia: u8,
    },
}

impl Accion {
    pub fn to_explosion(&self) -> Explosion {
        match *self {
            Accion::Explosion {
                centro,
                radio,
                potencia,
            } => Explosion {
                center: Vec3::from_array(centro),
                radius: radio,
                power: potencia,
            },
        }
    }
}

/// Límite de seguridad para que una escena no pida memoria absurda.
pub const MAX_LADO: u32 = 10240;

impl Escena {
    pub fn from_json(texto: &str) -> Result<Escena, String> {
        let escena: Escena =
            serde_json::from_str(texto).map_err(|e| format!("JSON inválido: {e}"))?;
        let errores = escena.validar();
        if errores.is_empty() {
            Ok(escena)
        } else {
            Err(errores.join("\n"))
        }
    }

    /// Devuelve la lista de errores con una explicación accionable.
    pub fn validar(&self) -> Vec<String> {
        let mut e = Vec::new();
        if self.suelo.ancho == 0
            || self.suelo.fondo == 0
            || self.suelo.ancho > MAX_LADO
            || self.suelo.fondo > MAX_LADO
        {
            e.push(format!(
                "suelo: ancho y fondo deben estar entre 1 y {MAX_LADO} vóxeles"
            ));
        }
        for (i, el) in self.elementos.iter().enumerate() {
            match el {
                Elemento::Edificio(b) => {
                    if b.ancho < 6 || b.fondo < 6 {
                        e.push(format!(
                            "elementos[{i}] (edificio): ancho y fondo mínimos son 6 vóxeles"
                        ));
                    }
                    if !(1..=30).contains(&b.pisos) {
                        e.push(format!(
                            "elementos[{i}] (edificio): pisos debe estar entre 1 y 30, recibido {}",
                            b.pisos
                        ));
                    }
                    if b.altura_piso < 10 {
                        e.push(format!("elementos[{i}] (edificio): altura_piso mínima es 10 (2,5 m) para que quepa la puerta"));
                    }
                }
                Elemento::Barrio(b) => {
                    if b.casas_x * b.casas_z > 400 {
                        e.push(format!(
                            "elementos[{i}] (barrio): máximo 400 casas por barrio"
                        ));
                    }
                    if !(1..=5).contains(&b.pisos_max) {
                        e.push(format!(
                            "elementos[{i}] (barrio): pisos_max debe estar entre 1 y 5"
                        ));
                    }
                }
                Elemento::Ciudad(c) => {
                    if c.ancho < 256 || c.fondo < 128 || c.ancho > MAX_LADO || c.fondo > MAX_LADO {
                        e.push(format!("elementos[{i}] (ciudad): ancho entre 256 y {MAX_LADO}, fondo entre 128 y {MAX_LADO}"));
                    }
                    if c.ancho > self.suelo.ancho || c.fondo > self.suelo.fondo {
                        e.push(format!("elementos[{i}] (ciudad): no cabe en el suelo; usa suelo.ancho >= {} y suelo.fondo >= {}", c.ancho, c.fondo));
                    }
                    if !(0.0..=1.0).contains(&c.densidad) {
                        e.push(format!(
                            "elementos[{i}] (ciudad): densidad debe estar entre 0 y 1"
                        ));
                    }
                    if c.altura_cerros > 400 {
                        e.push(format!(
                            "elementos[{i}] (ciudad): altura_cerros máxima 400 (100 m)"
                        ));
                    }
                }
                Elemento::MapaReal(m) => {
                    if let Err(err) = m.validar() {
                        e.push(format!("elementos[{i}] (mapa_real): {err}"));
                    }
                }
                Elemento::Caja { min, max, .. } => {
                    let size = (IVec3::from_array(*max) - IVec3::from_array(*min)).abs();
                    if size.max_element() as u32 > MAX_LADO {
                        e.push(format!(
                            "elementos[{i}] (caja): lado máximo {MAX_LADO} vóxeles"
                        ));
                    }
                }
            }
        }
        for (i, a) in self.acciones.iter().enumerate() {
            let Accion::Explosion { radio, .. } = a;
            if !(0.0..=64.0).contains(radio) {
                e.push(format!(
                    "acciones[{i}] (explosion): radio debe estar entre 0 y 64 vóxeles"
                ));
            }
        }
        e
    }

    /// Punto de inicio del jugador en vóxeles, si la escena lo define
    /// (una ciudad pone uno en una calle del centro).
    pub fn inicio(&self) -> Option<[f32; 3]> {
        self.elementos.iter().find_map(|e| match e {
            Elemento::Ciudad(c) => Some(c.punto_inicio()),
            _ => None,
        })
    }

    /// Construye el mundo de vóxeles (sin aplicar acciones).
    pub fn construir(&self) -> World {
        self.construir_con_inicio().0
    }

    /// Construye el mundo y devuelve también el punto de inicio del jugador
    /// (vóxeles), si la escena tiene una ciudad o un mapa real.
    pub fn construir_con_inicio(&self) -> (World, Option<[f32; 3]>) {
        let mut w = World::new();
        let mut inicio = self.inicio();
        let (ax, fz) = (self.suelo.ancho as i32 - 1, self.suelo.fondo as i32 - 1);
        w.fill_box(IVec3::ZERO, IVec3::new(ax, 0, fz), Material::RocaBase);
        if self.suelo.capas_tierra > 0 {
            w.fill_box(
                IVec3::new(0, 1, 0),
                IVec3::new(ax, self.suelo.capas_tierra as i32, fz),
                Material::Tierra,
            );
        }
        for el in &self.elementos {
            match el {
                Elemento::Caja { min, max, material } => {
                    w.fill_box(IVec3::from_array(*min), IVec3::from_array(*max), *material)
                }
                Elemento::Edificio(b) => construir_edificio(&mut w, b),
                Elemento::Barrio(b) => construir_barrio(&mut w, b),
                Elemento::Ciudad(c) => c.construir(&mut w),
                Elemento::MapaReal(m) => match m.construir(&mut w) {
                    Ok((_, p)) => inicio = inicio.or(Some(p)),
                    // `validar` ya revisa los archivos; esto solo ocurre si
                    // están dañados.
                    Err(err) => eprintln!("mapa_real: {err}"),
                },
            }
        }
        w.compact();
        (w, inicio)
    }
}

pub(crate) fn construir_edificio(w: &mut World, b: &Edificio) {
    let o = IVec3::from_array(b.origen);
    let (ax, fz, h) = (b.ancho as i32 - 1, b.fondo as i32 - 1, b.altura_piso as i32);
    for piso in 0..b.pisos as i32 {
        let y0 = o.y + piso * h;
        // Losa del piso.
        w.fill_box(
            o + IVec3::new(0, piso * h, 0),
            o + IVec3::new(ax, piso * h, fz),
            b.material_losas,
        );
        // Muros perimetrales.
        let (ya, yb) = (piso * h + 1, piso * h + h - 1);
        w.fill_box(
            o + IVec3::new(0, ya, 0),
            o + IVec3::new(ax, yb, 0),
            b.material_muros,
        );
        w.fill_box(
            o + IVec3::new(0, ya, fz),
            o + IVec3::new(ax, yb, fz),
            b.material_muros,
        );
        w.fill_box(
            o + IVec3::new(0, ya, 0),
            o + IVec3::new(0, yb, fz),
            b.material_muros,
        );
        w.fill_box(
            o + IVec3::new(ax, ya, 0),
            o + IVec3::new(ax, yb, fz),
            b.material_muros,
        );
        // Columnas de concreto en las esquinas.
        for (cx, cz) in [(0, 0), (ax, 0), (0, fz), (ax, fz)] {
            w.fill_box(
                o + IVec3::new(cx, ya, cz),
                o + IVec3::new(cx, yb, cz),
                Material::Concreto,
            );
        }
        if b.ventanas {
            let (wy0, wy1) = (y0 + 4, y0 + 7);
            let mut x = 3;
            while x + 1 < ax - 1 {
                for z in [o.z, o.z + fz] {
                    w.fill_box(
                        IVec3::new(o.x + x, wy0, z),
                        IVec3::new(o.x + x + 1, wy1, z),
                        Material::Vidrio,
                    );
                }
                x += 6;
            }
            let mut z = 3;
            while z + 1 < fz - 1 {
                for x in [o.x, o.x + ax] {
                    w.fill_box(
                        IVec3::new(x, wy0, o.z + z),
                        IVec3::new(x, wy1, o.z + z + 1),
                        Material::Vidrio,
                    );
                }
                z += 6;
            }
        }
    }
    // Techo.
    let top = b.pisos as i32 * h;
    w.fill_box(
        o + IVec3::new(0, top, 0),
        o + IVec3::new(ax, top, fz),
        b.material_losas,
    );
    // Puerta en la fachada frontal (z mínima), planta baja: 1 m x 2 m.
    if b.puerta {
        let mid = ax / 2;
        w.fill_box(
            o + IVec3::new(mid - 1, 1, 0),
            o + IVec3::new(mid + 2, 8, 0),
            Material::Aire,
        );
    }
}

/// Generador pseudoaleatorio simple y determinista (SplitMix64).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + (self.next() % (hi - lo + 1) as u64) as u32
    }
}

fn construir_barrio(w: &mut World, b: &Barrio) {
    const LOTE: i32 = 24; // 6 m por lote, incluida la calle
    let o = IVec3::from_array(b.origen);
    let mut rng = Rng(b.semilla);
    for j in 0..b.casas_z as i32 {
        let base_y = o.y + j * b.pendiente as i32;
        // Terraza de tierra de la ladera bajo esta fila.
        if base_y > o.y {
            w.fill_box(
                IVec3::new(o.x, o.y, o.z + j * LOTE),
                IVec3::new(
                    o.x + b.casas_x as i32 * LOTE - 1,
                    base_y - 1,
                    o.z + (j + 1) * LOTE - 1,
                ),
                Material::Tierra,
            );
        }
        for i in 0..b.casas_x as i32 {
            let ancho = rng.range(14, 20);
            let fondo = rng.range(14, 20);
            let pisos = rng.range(1, b.pisos_max);
            let madera = rng.range(0, 9) == 0;
            let casa = Edificio {
                origen: [o.x + i * LOTE + 2, base_y, o.z + j * LOTE + 2],
                ancho,
                fondo,
                pisos,
                altura_piso: 12,
                material_muros: if madera {
                    Material::Madera
                } else {
                    Material::Ladrillo
                },
                material_losas: Material::Concreto,
                ventanas: true,
                puerta: true,
            };
            construir_edificio(w, &casa);
        }
    }
}

/// Escena de ejemplo: ciudad en un valle de 256 m x 192 m.
pub fn ejemplo_ciudad() -> Escena {
    Escena {
        nombre: "Ciudad del valle".into(),
        suelo: Suelo {
            ancho: 1024,
            fondo: 768,
            capas_tierra: 0,
        },
        elementos: vec![Elemento::Ciudad(ciudad::Ciudad {
            semilla: 1987,
            ancho: 1024,
            fondo: 768,
            altura_cerros: 160,
            densidad: 0.85,
        })],
        acciones: vec![],
    }
}

/// Escena de ejemplo: una manzana de barrio en ladera y una torre.
pub fn ejemplo() -> Escena {
    Escena {
        nombre: "Ladera de ejemplo".into(),
        suelo: Suelo {
            ancho: 256,
            fondo: 256,
            capas_tierra: 2,
        },
        elementos: vec![
            Elemento::Barrio(Barrio {
                origen: [8, 3, 8],
                casas_x: 6,
                casas_z: 5,
                pendiente: 6,
                pisos_max: 3,
                semilla: 1987,
            }),
            Elemento::Edificio(Edificio {
                origen: [180, 3, 40],
                ancho: 40,
                fondo: 32,
                pisos: 8,
                altura_piso: 12,
                material_muros: Material::Concreto,
                material_losas: Material::Concreto,
                ventanas: true,
                puerta: true,
            }),
        ],
        acciones: vec![
            Accion::Explosion {
                centro: [40.0, 10.0, 10.0],
                radio: 6.0,
                potencia: 5,
            },
            Accion::Explosion {
                centro: [181.0, 20.0, 41.0],
                radio: 4.0,
                potencia: 9,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ejemplo_roundtrip_y_valida() {
        let txt = serde_json::to_string_pretty(&ejemplo()).unwrap();
        let e = Escena::from_json(&txt).expect("el ejemplo debe ser válido");
        assert!(e.construir().solid_count() > 100_000);
    }

    #[test]
    fn errores_accionables() {
        let txt = r#"{"nombre":"x","suelo":{"ancho":10,"fondo":10},
            "elementos":[{"tipo":"edificio","origen":[0,3,0],"ancho":4,"fondo":8,"pisos":0}]}"#;
        let err = Escena::from_json(txt).unwrap_err();
        assert!(err.contains("elementos[0]"));
        assert!(err.contains("pisos"));
    }

    #[test]
    fn campo_desconocido_se_rechaza() {
        let txt = r#"{"nombre":"x","suelo":{"ancho":10,"fondo":10,"altura":3}}"#;
        assert!(Escena::from_json(txt).is_err());
    }

    #[test]
    fn edificio_tiene_puerta_e_interior() {
        let b = Edificio {
            origen: [0, 3, 0],
            ancho: 12,
            fondo: 12,
            pisos: 2,
            altura_piso: 12,
            material_muros: Material::Ladrillo,
            material_losas: Material::Concreto,
            ventanas: true,
            puerta: true,
        };
        let mut w = World::new();
        construir_edificio(&mut w, &b);
        assert_eq!(
            w.get(IVec3::new(5, 5, 0)),
            Material::Aire,
            "hueco de puerta"
        );
        assert_eq!(w.get(IVec3::new(6, 6, 6)), Material::Aire, "interior hueco");
        assert_eq!(w.get(IVec3::new(6, 3, 6)), Material::Concreto, "losa");
    }

    #[test]
    fn barrio_determinista() {
        let b = Barrio {
            origen: [0, 3, 0],
            casas_x: 3,
            casas_z: 3,
            pendiente: 6,
            pisos_max: 3,
            semilla: 42,
        };
        let (mut a, mut c) = (World::new(), World::new());
        construir_barrio(&mut a, &b);
        construir_barrio(&mut c, &b);
        assert_eq!(a.solid_count(), c.solid_count());
    }
}
