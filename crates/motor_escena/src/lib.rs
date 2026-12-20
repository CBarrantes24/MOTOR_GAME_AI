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
    /// Guion de juego en TypeScript (ruta relativa al archivo de escena), con
    /// las funciones `alIniciar()` y `alActualizar(dt)`. Su API está en
    /// `motor.d.ts` (`motor guia` la muestra).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// Facciones y cómo se llevan entre sí. Ya existen `jugador`, `zombies`
    /// (hostiles con todos), `civiles` y `policia`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facciones: Vec<Faccion>,
    /// Personajes que aparecen al empezar (zombies, pandilleros, civiles, policías).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actores: Vec<GrupoActores>,
}

/// Una facción (pandilla, clan, combo…).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Faccion {
    pub nombre: String,
    /// Facciones a las que ataca al verlas (y que la atacan a ella).
    #[serde(default)]
    pub hostiles: Vec<String>,
    /// Facciones aliadas (no se atacan; se ayudan).
    #[serde(default)]
    pub aliados: Vec<String>,
    /// Color de la ropa (RGB de 0 a 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 3]>,
}

/// Clase de personaje. Cada una trae salud, arma, velocidad y vista propias.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TipoActor {
    /// Lento al deambular, rápido al perseguir; muerde (y quien muere mordido se levanta como zombie).
    Zombie,
    /// Armado con pistola; pelea por su facción y huye si queda muy herido.
    Pandillero,
    /// Desarmado; huye de los disparos y de los zombies.
    Civil,
    /// Armado con fusil, más resistente.
    Policia,
}

/// Uno o varios personajes iguales alrededor de un punto.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GrupoActores {
    pub tipo: TipoActor,
    /// Posición en metros: `[x, z]` (aparece en lo más alto de esa columna, por
    /// ejemplo sobre un techo) o `[x, y, z]` (busca el piso desde esa altura hacia abajo).
    /// Sin `en`, se reparten por calles y terreno al aire libre (nunca en techos)
    /// alrededor del punto de inicio del jugador (o del centro del mapa).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub en: Option<Vec<f32>>,
    /// Cuántos (se reparten dentro de `radio`).
    #[serde(default = "uno")]
    pub cantidad: u32,
    /// Radio de reparto en metros (3 por defecto con `en`; sin `en`, todo el mapa).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio: Option<f32>,
    /// Facción; por defecto la del tipo (`zombies`, `civiles`, `policia`; los pandilleros, `pandilla`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faccion: Option<String>,
    /// Salud inicial (por defecto la del tipo).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salud: Option<f32>,
    /// Ruta de patrulla en metros (`[x, z]` cada punto); la recorren en bucle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patrulla: Vec<[f32; 2]>,
}

fn uno() -> u32 {
    1
}

/// Suelo: una capa de roca base indestructible (y = 0) y tierra encima.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Suelo {
    /// Tamaño en X (metros).
    pub ancho: f32,
    /// Tamaño en Z (metros).
    pub fondo: f32,
    /// Espesor de la tierra sobre la roca base (metros).
    #[serde(default = "default_tierra")]
    pub tierra: f32,
}

fn default_tierra() -> f32 {
    0.5
}

/// Las escenas se escriben en metros. Las piezas procedurales (cajas,
/// edificios, barrios, ciudad) se arman en una cuadrícula de diseño de 25 cm
/// y luego se pasan a la resolución del motor; los mapas reales se
/// construyen directamente a resolución completa.
pub const DISENO: f32 = 0.25;
/// Vóxeles del motor por celda de diseño.
pub const FACTOR: i32 = (DISENO / motor_voxel::VOXEL_SIZE) as i32;

/// Metros a celdas de diseño.
pub(crate) fn d(m: f32) -> i32 {
    (m / DISENO).round() as i32
}

/// Algo que se construye en el mundo.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub enum Elemento {
    /// Caja maciza entre dos esquinas (metros).
    Caja {
        min: [f32; 3],
        max: [f32; 3],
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
    /// Esquina mínima (x, y, z) en metros; y es el nivel del primer piso.
    pub origen: [f32; 3],
    /// Tamaño en X (metros, mínimo 1,5).
    pub ancho: f32,
    /// Tamaño en Z (metros, mínimo 1,5).
    pub fondo: f32,
    /// Número de pisos (1 a 30).
    pub pisos: u32,
    /// Altura de cada piso en metros (mínimo 2,5).
    #[serde(default = "default_altura_piso")]
    pub altura_piso: f32,
    #[serde(default = "default_muros")]
    pub material_muros: Material,
    #[serde(default = "default_losas")]
    pub material_losas: Material,
    #[serde(default = "si")]
    pub ventanas: bool,
    #[serde(default = "si")]
    pub puerta: bool,
}

impl Edificio {
    pub(crate) fn diseno(&self) -> EdificioD {
        EdificioD {
            origen: [d(self.origen[0]), d(self.origen[1]), d(self.origen[2])],
            ancho: d(self.ancho).max(1) as u32,
            fondo: d(self.fondo).max(1) as u32,
            pisos: self.pisos,
            altura_piso: d(self.altura_piso).max(1) as u32,
            material_muros: self.material_muros,
            material_losas: self.material_losas,
            ventanas: self.ventanas,
            puerta: self.puerta,
        }
    }
}

/// Edificio en celdas de diseño (25 cm).
#[derive(Clone, Debug)]
pub(crate) struct EdificioD {
    pub origen: [i32; 3],
    pub ancho: u32,
    pub fondo: u32,
    pub pisos: u32,
    pub altura_piso: u32,
    pub material_muros: Material,
    pub material_losas: Material,
    pub ventanas: bool,
    pub puerta: bool,
}

fn default_altura_piso() -> f32 {
    3.0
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
    /// Esquina mínima del barrio a nivel del suelo (metros).
    pub origen: [f32; 3],
    /// Casas en X.
    pub casas_x: u32,
    /// Casas en Z (hacia arriba de la ladera).
    pub casas_z: u32,
    /// Cuántos metros sube el terreno por cada fila de casas.
    #[serde(default = "default_pendiente")]
    pub pendiente: f32,
    /// Pisos máximos por casa (1 a 5).
    #[serde(default = "default_pisos_max")]
    pub pisos_max: u32,
    /// Semilla: la misma semilla genera siempre el mismo barrio.
    #[serde(default)]
    pub semilla: u64,
}

fn default_pendiente() -> f32 {
    1.5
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
        /// Centro en metros.
        centro: [f32; 3],
        /// Radio en metros.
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
                center: Vec3::from_array(centro) / motor_voxel::VOXEL_SIZE,
                radius: radio / motor_voxel::VOXEL_SIZE,
                power: potencia,
            },
        }
    }
}

/// Límite de seguridad para que una escena no pida memoria absurda (metros).
pub const MAX_LADO: f32 = 2560.0;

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
        let lado_ok = |v: f32| (0.25..=MAX_LADO).contains(&v);
        if !lado_ok(self.suelo.ancho) || !lado_ok(self.suelo.fondo) {
            e.push(format!(
                "suelo: ancho y fondo deben estar entre 0,25 y {MAX_LADO} metros"
            ));
        }
        if !(0.0..=64.0).contains(&self.suelo.tierra) {
            e.push("suelo: tierra debe estar entre 0 y 64 metros".into());
        }
        let mut nombres: Vec<&str> = vec!["jugador", "zombies", "civiles", "policia", "pandilla"];
        nombres.extend(self.facciones.iter().map(|f| f.nombre.as_str()));
        for (i, f) in self.facciones.iter().enumerate() {
            if f.nombre.trim().is_empty() {
                e.push(format!("facciones[{i}]: falta el nombre"));
            }
            for o in f.hostiles.iter().chain(&f.aliados) {
                if !nombres.contains(&o.as_str()) {
                    e.push(format!(
                        "facciones[{i}] ({}): la facción \"{o}\" no existe; declárala en `facciones` o usa jugador, zombies, civiles o policia",
                        f.nombre
                    ));
                }
            }
        }
        let total: u32 = self.actores.iter().map(|g| g.cantidad).sum();
        if total > 2000 {
            e.push(format!(
                "actores: máximo 2000 personajes en total, hay {total}"
            ));
        }
        for (i, g) in self.actores.iter().enumerate() {
            if let Some(en) = &g.en
                && en.len() != 2
                && en.len() != 3
            {
                e.push(format!(
                    "actores[{i}]: `en` debe ser [x, z] o [x, y, z] en metros (o quítalo para repartirlos por las calles)"
                ));
            }
            if let Some(r) = g.radio
                && !(0.0..=5000.0).contains(&r)
            {
                e.push(format!(
                    "actores[{i}]: radio debe estar entre 0 y 5000 metros"
                ));
            }
            if let Some(f) = &g.faccion
                && !nombres.contains(&f.as_str())
            {
                e.push(format!(
                    "actores[{i}]: la facción \"{f}\" no existe; declárala en `facciones`"
                ));
            }
        }
        for (i, el) in self.elementos.iter().enumerate() {
            match el {
                Elemento::Edificio(b) => {
                    if b.ancho < 1.5 || b.fondo < 1.5 || b.ancho > 400.0 || b.fondo > 400.0 {
                        e.push(format!(
                            "elementos[{i}] (edificio): ancho y fondo deben estar entre 1,5 y 400 metros"
                        ));
                    }
                    if !(1..=30).contains(&b.pisos) {
                        e.push(format!(
                            "elementos[{i}] (edificio): pisos debe estar entre 1 y 30, recibido {}",
                            b.pisos
                        ));
                    }
                    if !(2.5..=10.0).contains(&b.altura_piso) {
                        e.push(format!("elementos[{i}] (edificio): altura_piso debe estar entre 2,5 y 10 metros (2,5 para que quepa la puerta)"));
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
                    if !(0.0..=10.0).contains(&b.pendiente) {
                        e.push(format!(
                            "elementos[{i}] (barrio): pendiente entre 0 y 10 metros por fila"
                        ));
                    }
                }
                Elemento::Ciudad(c) => {
                    if c.ancho < 64.0 || c.fondo < 32.0 || c.ancho > MAX_LADO || c.fondo > MAX_LADO
                    {
                        e.push(format!("elementos[{i}] (ciudad): ancho entre 64 y {MAX_LADO} m, fondo entre 32 y {MAX_LADO} m"));
                    }
                    if c.ancho > self.suelo.ancho || c.fondo > self.suelo.fondo {
                        e.push(format!("elementos[{i}] (ciudad): no cabe en el suelo; usa suelo.ancho >= {} y suelo.fondo >= {}", c.ancho, c.fondo));
                    }
                    if !(0.0..=1.0).contains(&c.densidad) {
                        e.push(format!(
                            "elementos[{i}] (ciudad): densidad debe estar entre 0 y 1"
                        ));
                    }
                    if !(0.0..=100.0).contains(&c.altura_cerros) {
                        e.push(format!(
                            "elementos[{i}] (ciudad): altura_cerros entre 0 y 100 metros"
                        ));
                    }
                }
                Elemento::MapaReal(m) => {
                    if let Err(err) = m.validar() {
                        e.push(format!("elementos[{i}] (mapa_real): {err}"));
                    }
                }
                Elemento::Caja { min, max, .. } => {
                    let size = (Vec3::from_array(*max) - Vec3::from_array(*min)).abs();
                    if size.max_element() > MAX_LADO {
                        e.push(format!(
                            "elementos[{i}] (caja): lado máximo {MAX_LADO} metros"
                        ));
                    }
                }
            }
        }
        for (i, a) in self.acciones.iter().enumerate() {
            let Accion::Explosion { radio, .. } = a;
            if !(0.0..=16.0).contains(radio) {
                e.push(format!(
                    "acciones[{i}] (explosion): radio debe estar entre 0 y 16 metros"
                ));
            }
        }
        e
    }

    /// Punto de inicio del jugador en vóxeles del motor, si la escena lo
    /// define (una ciudad pone uno en una calle del centro).
    pub fn inicio(&self) -> Option<[f32; 3]> {
        self.elementos.iter().find_map(|e| match e {
            Elemento::Ciudad(c) => {
                let p = c.punto_inicio();
                let f = FACTOR as f32;
                Some([p[0] * f, p[1] * f, p[2] * f])
            }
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
        let mut inicio = self.inicio();
        // 1) Suelo y piezas procedurales en la cuadrícula de diseño (25 cm).
        let mut dis = World::new();
        let (ax, fz) = (d(self.suelo.ancho) - 1, d(self.suelo.fondo) - 1);
        dis.fill_box(IVec3::ZERO, IVec3::new(ax, 0, fz), Material::RocaBase);
        let tierra = d(self.suelo.tierra);
        if tierra > 0 {
            dis.fill_box(
                IVec3::new(0, 1, 0),
                IVec3::new(ax, tierra, fz),
                Material::Tierra,
            );
        }
        for el in &self.elementos {
            match el {
                Elemento::Caja { min, max, material } => {
                    let a = Vec3::from_array(*min) / DISENO;
                    let b = Vec3::from_array(*max) / DISENO;
                    dis.fill_box(
                        a.round().as_ivec3(),
                        b.round().as_ivec3() - IVec3::ONE,
                        *material,
                    )
                }
                Elemento::Edificio(b) => construir_edificio(&mut dis, &b.diseno()),
                Elemento::Barrio(b) => construir_barrio(&mut dis, b),
                Elemento::Ciudad(c) => c.construir(&mut dis),
                Elemento::MapaReal(_) => {}
            }
        }
        // 2) A la resolución del motor.
        let mut w = World::new();
        dis.upsample_into(&mut w, FACTOR);
        drop(dis);
        // 3) Mapas reales, a resolución completa.
        for el in &self.elementos {
            if let Elemento::MapaReal(m) = el {
                match m.construir(&mut w) {
                    Ok((_, p)) => inicio = inicio.or(Some(p)),
                    // `validar` ya revisa los archivos; esto solo ocurre si
                    // están dañados.
                    Err(err) => eprintln!("mapa_real: {err}"),
                }
            }
        }
        w.compact();
        (w, inicio)
    }
}

pub(crate) fn construir_edificio(w: &mut World, b: &EdificioD) {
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
    // Escaleras junto al muro del fondo, si caben: 1 m de ancho y tanto largo
    // como alto de piso. Los pisos pares e impares usan carriles vecinos
    // para que el tramo de arriba no tape la cabeza del de abajo.
    let ancho = 4; // 1 m en la cuadrícula de 25 cm
    for piso in 0..b.pisos as i32 - 1 {
        let pie_y = o.y + piso * h + 1;
        let carril = (piso % 2) * ancho;
        if ax - 1 > h + 1 && fz > 2 * ancho + 2 {
            w.escalera(
                IVec3::new(o.x + 1, pie_y, o.z + fz - 1 - carril),
                IVec3::X,
                IVec3::NEG_Z,
                ancho,
                h,
                b.material_losas,
                1,
            );
        } else if fz - 1 > h + 1 && ax > 2 * ancho + 2 {
            w.escalera(
                IVec3::new(o.x + ax - 1 - carril, pie_y, o.z + 1),
                IVec3::Z,
                IVec3::NEG_X,
                ancho,
                h,
                b.material_losas,
                1,
            );
        }
    }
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
    let o = IVec3::new(d(b.origen[0]), d(b.origen[1]), d(b.origen[2]));
    let pendiente = d(b.pendiente);
    let mut rng = Rng(b.semilla);
    for j in 0..b.casas_z as i32 {
        let base_y = o.y + j * pendiente;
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
            let casa = EdificioD {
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
            ancho: 256.0,
            fondo: 192.0,
            tierra: 0.0,
        },
        elementos: vec![Elemento::Ciudad(ciudad::Ciudad {
            semilla: 1987,
            ancho: 256.0,
            fondo: 192.0,
            altura_cerros: 40.0,
            densidad: 0.85,
        })],
        acciones: vec![],
        script: None,
        facciones: Vec::new(),
        actores: Vec::new(),
    }
}

/// Escena de ejemplo: una manzana de barrio en ladera y una torre.
pub fn ejemplo() -> Escena {
    Escena {
        nombre: "Ladera de ejemplo".into(),
        suelo: Suelo {
            ancho: 64.0,
            fondo: 64.0,
            tierra: 0.5,
        },
        elementos: vec![
            Elemento::Barrio(Barrio {
                origen: [2.0, 0.75, 2.0],
                casas_x: 6,
                casas_z: 5,
                pendiente: 1.5,
                pisos_max: 3,
                semilla: 1987,
            }),
            Elemento::Edificio(Edificio {
                origen: [45.0, 0.75, 10.0],
                ancho: 10.0,
                fondo: 8.0,
                pisos: 8,
                altura_piso: 3.0,
                material_muros: Material::Concreto,
                material_losas: Material::Concreto,
                ventanas: true,
                puerta: true,
            }),
        ],
        acciones: vec![
            Accion::Explosion {
                centro: [10.0, 2.5, 2.5],
                radio: 1.5,
                potencia: 5,
            },
            Accion::Explosion {
                centro: [45.25, 5.0, 10.25],
                radio: 1.0,
                potencia: 9,
            },
        ],
        script: None,
        facciones: Vec::new(),
        actores: Vec::new(),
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
            "elementos":[{"tipo":"edificio","origen":[0,0.75,0],"ancho":1,"fondo":2,"pisos":0}]}"#;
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
        let b = EdificioD {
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
            origen: [0.0, 0.75, 0.0],
            casas_x: 3,
            casas_z: 3,
            pendiente: 1.5,
            pisos_max: 3,
            semilla: 42,
        };
        let (mut a, mut c) = (World::new(), World::new());
        construir_barrio(&mut a, &b);
        construir_barrio(&mut c, &b);
        assert_eq!(a.solid_count(), c.solid_count());
    }
}
