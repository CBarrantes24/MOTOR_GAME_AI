//! Personajes con IA: facciones, percepción, combate y zombies.
//!
//! Cada actor es un [`Personaje`] (la misma física que el jugador: gravedad
//! de 9,81 m/s², escalones, puertas) con una mente sencilla:
//!
//! - **Percepción**: ve enemigos dentro de su alcance de vista si nada sólido
//!   se interpone (rayo contra los vóxeles); oye disparos y explosiones.
//! - **Conducta**: deambular, patrullar, ir a un punto, investigar un ruido,
//!   perseguir, atacar y huir.
//! - **Combate**: mordidas (zombies), puños, pistola y fusil. Las balas que
//!   fallan rompen el mundo (vidrio, madera, revoque); quien muere mordido se
//!   levanta como zombie.
//!
//! Internamente las posiciones están en vóxeles (como [`Personaje`]); la API
//! pública que ven los guiones está en metros.

pub mod animacion;
pub mod navegacion;

use animacion::{Animador, Entrada, Esqueleto};
use glam::{IVec3, Mat4, Vec2, Vec3};
use motor_escena::{Escena, TipoActor};
use motor_fisica::{Intencion, Personaje};
use motor_voxel::estructura::Estructuras;
use motor_voxel::mesh::ChunkMesh;
use motor_voxel::{Explosion, ExplosionResult, VOXEL_SIZE, World};
use rustc_hash::FxHashMap;
use serde::{Serialize, Serializer};

/// Cada cuántos ticks se actualiza un personaje según su distancia al
/// jugador: cerca, siempre (30 por segundo); a media distancia, 15 por
/// segundo; lejos, 5. Los cadáveres quietos, 3 por segundo. Sin jugador
/// (simulaciones sin ventana) todos van completos.
fn cada_cuantos(jugador: Option<Vec3>, pos: Vec3, vivo: bool) -> u32 {
    let base = match jugador {
        None => 1,
        Some(j) => {
            let d2 = j.distance_squared(pos);
            if d2 < v(60.0) * v(60.0) {
                1
            } else if d2 < v(150.0) * v(150.0) {
                2
            } else {
                6
            }
        }
    };
    if vivo { base } else { base.max(10) }
}

/// Movimiento de bajo costo para personajes lejanos: avanza en el plano y se
/// apoya en el piso de la columna de destino. No sube más de un escalón ni
/// baja más de 4 m; si no puede, se queda.
fn mover_barato(c: &mut Personaje, mundo: &World, dir: Vec2, correr: bool, dt: f32) {
    let vel = if correr { c.vel_correr } else { c.vel_caminar };
    let d = dir.normalize_or_zero() * vel;
    c.velocidad = Vec3::new(d.x, 0.0, d.y);
    if d == Vec2::ZERO {
        return;
    }
    let nueva = c.posicion + Vec3::new(d.x, 0.0, d.y) * dt;
    let suelo = piso(mundo, nueva.x, nueva.z, c.posicion.y + c.escalon);
    let cambio = suelo - c.posicion.y;
    let antes = c.posicion;
    if cambio <= c.escalon + 0.01 && cambio >= -v(4.0) {
        c.posicion = Vec3::new(nueva.x, suelo, nueva.z);
        if c.atascado(mundo) {
            // El cuerpo no cabe (muro al lado, techo bajo): no avanzar.
            c.posicion = antes;
            c.velocidad = Vec3::ZERO;
        }
    } else {
        c.velocidad = Vec3::ZERO;
    }
}

/// Rutas A* como máximo por tick de IA (30 por segundo): reparte el costo.
const RUTAS_POR_TICK: usize = 4;
/// Tiempo de CPU máximo para rutas en un tick: lo que no entra espera al
/// siguiente (evita tirones cuando muchos piden ruta a la vez).
const PRESUPUESTO_RUTAS: std::time::Duration = std::time::Duration::from_micros(1500);

/// Metros a vóxeles.
#[inline]
fn v(m: f32) -> f32 {
    m / VOXEL_SIZE
}

/// Paso fijo de la IA y de la física de los actores.
const TICK: f32 = 1.0 / 30.0;
/// Lado de las celdas de la rejilla de búsqueda de vecinos (metros).
const CELDA: f32 = 8.0;
/// Segundos que un cadáver queda en el mundo.
const CADAVER: f32 = 90.0;
/// Segundos hasta que un mordido muerto se levanta como zombie.
const REANIMAR: f32 = 6.0;
/// Máximo de eventos guardados entre lecturas.
const MAX_EVENTOS: usize = 2000;

// ---------------------------------------------------------------- facciones

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Relacion {
    Aliado,
    Neutral,
    Hostil,
}

impl Relacion {
    pub fn desde(nombre: &str) -> Option<Self> {
        match nombre {
            "aliado" | "aliados" => Some(Self::Aliado),
            "neutral" => Some(Self::Neutral),
            "hostil" | "hostiles" | "enemigo" | "enemigos" => Some(Self::Hostil),
            _ => None,
        }
    }
}

pub const JUGADOR: u16 = 0;
pub const ZOMBIES: u16 = 1;
pub const CIVILES: u16 = 2;
pub const POLICIA: u16 = 3;
pub const PANDILLA: u16 = 4;

/// Colores de ropa para facciones nuevas sin color propio.
const PALETA: [[f32; 3]; 8] = [
    [0.85, 0.5, 0.1],
    [0.15, 0.55, 0.25],
    [0.55, 0.2, 0.6],
    [0.9, 0.82, 0.2],
    [0.1, 0.6, 0.7],
    [0.92, 0.92, 0.92],
    [0.95, 0.4, 0.6],
    [0.4, 0.3, 0.15],
];

/// Facciones y cómo se llevan entre sí.
#[derive(Clone, Debug)]
pub struct Facciones {
    nombres: Vec<String>,
    colores: Vec<[f32; 3]>,
    rel: FxHashMap<(u16, u16), Relacion>,
}

impl Default for Facciones {
    fn default() -> Self {
        let mut f = Facciones {
            nombres: Vec::new(),
            colores: Vec::new(),
            rel: FxHashMap::default(),
        };
        f.crear("jugador", Some([0.2, 0.4, 0.85]));
        f.crear("zombies", Some([0.35, 0.3, 0.25]));
        f.crear("civiles", Some([0.75, 0.7, 0.55]));
        f.crear("policia", Some([0.1, 0.15, 0.4]));
        f.crear("pandilla", Some([0.7, 0.12, 0.12]));
        f
    }
}

impl Facciones {
    pub fn id(&self, nombre: &str) -> Option<u16> {
        self.nombres
            .iter()
            .position(|n| n == nombre)
            .map(|i| i as u16)
    }

    /// Devuelve la facción con ese nombre, creándola si no existe.
    pub fn crear(&mut self, nombre: &str, color: Option<[f32; 3]>) -> u16 {
        if let Some(i) = self.id(nombre) {
            if let Some(c) = color {
                self.colores[i as usize] = c;
            }
            return i;
        }
        let i = self.nombres.len();
        self.nombres.push(nombre.to_owned());
        self.colores
            .push(color.unwrap_or(PALETA[(i.saturating_sub(5)) % PALETA.len()]));
        i as u16
    }

    pub fn nombre(&self, f: u16) -> &str {
        self.nombres.get(f as usize).map_or("?", String::as_str)
    }

    pub fn color(&self, f: u16) -> [f32; 3] {
        self.colores.get(f as usize).copied().unwrap_or([0.5; 3])
    }

    pub fn cantidad(&self) -> usize {
        self.nombres.len()
    }

    /// Fija la relación en los dos sentidos.
    pub fn fijar(&mut self, a: u16, b: u16, r: Relacion) {
        if a != b {
            self.rel.insert((a, b), r);
            self.rel.insert((b, a), r);
        }
    }

    /// Misma facción: aliados. Los zombies son hostiles con todos salvo que
    /// se diga otra cosa. El resto, neutral hasta que se declare o haya agresión.
    pub fn relacion(&self, a: u16, b: u16) -> Relacion {
        if a == b {
            return Relacion::Aliado;
        }
        if let Some(r) = self.rel.get(&(a, b)) {
            return *r;
        }
        if a == ZOMBIES || b == ZOMBIES {
            Relacion::Hostil
        } else {
            Relacion::Neutral
        }
    }
}

// ---------------------------------------------------------------- armas y perfiles

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Arma {
    Mordida,
    Punos,
    Pistola,
    Fusil,
}

impl Arma {
    /// Alcance en metros.
    pub fn alcance(self) -> f32 {
        match self {
            Arma::Mordida => 1.3,
            Arma::Punos => 1.2,
            Arma::Pistola => 30.0,
            Arma::Fusil => 60.0,
        }
    }
    pub fn dano(self) -> f32 {
        match self {
            Arma::Mordida => 14.0,
            Arma::Punos => 8.0,
            Arma::Pistola => 24.0,
            Arma::Fusil => 30.0,
        }
    }
    /// Segundos entre ataques.
    pub fn cadencia(self) -> f32 {
        match self {
            Arma::Mordida => 1.0,
            Arma::Punos => 0.8,
            Arma::Pistola => 0.55,
            Arma::Fusil => 0.25,
        }
    }
    /// Dispersión base en radianes.
    fn dispersion(self) -> f32 {
        match self {
            Arma::Pistola => 0.035,
            Arma::Fusil => 0.02,
            _ => 0.0,
        }
    }
    pub fn a_distancia(self) -> bool {
        matches!(self, Arma::Pistola | Arma::Fusil)
    }
}

/// Valores por defecto de cada tipo.
struct Perfil {
    salud: f32,
    arma: Arma,
    /// Alcance de la vista (m).
    vista: f32,
    caminar: f32,
    correr: f32,
}

fn perfil(t: TipoActor) -> Perfil {
    match t {
        TipoActor::Zombie => Perfil {
            salud: 80.0,
            arma: Arma::Mordida,
            vista: 22.0,
            caminar: 1.1,
            correr: 3.6,
        },
        TipoActor::Pandillero => Perfil {
            salud: 100.0,
            arma: Arma::Pistola,
            vista: 45.0,
            caminar: 2.0,
            correr: 6.5,
        },
        TipoActor::Civil => Perfil {
            salud: 60.0,
            arma: Arma::Punos,
            vista: 30.0,
            caminar: 1.5,
            correr: 6.0,
        },
        TipoActor::Policia => Perfil {
            salud: 130.0,
            arma: Arma::Fusil,
            vista: 60.0,
            caminar: 1.8,
            correr: 6.0,
        },
    }
}

fn faccion_por_defecto(t: TipoActor) -> u16 {
    match t {
        TipoActor::Zombie => ZOMBIES,
        TipoActor::Pandillero => PANDILLA,
        TipoActor::Civil => CIVILES,
        TipoActor::Policia => POLICIA,
    }
}

// ---------------------------------------------------------------- actores

/// A quién se apunta: el jugador o un actor por id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blanco {
    Jugador,
    Actor(u32),
}

impl Serialize for Blanco {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Blanco::Jugador => s.serialize_str("jugador"),
            Blanco::Actor(id) => s.serialize_u32(*id),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EstadoActor {
    Quieto,
    Deambula,
    Patrulla,
    Va,
    Investiga,
    Persigue,
    Ataca,
    Huye,
    Muerto,
}

/// Lo que se le mandó hacer cuando no hay enemigos a la vista.
#[derive(Clone, Debug, PartialEq)]
pub enum Orden {
    /// Deambular por la zona.
    Libre,
    /// Ir a un punto (vóxeles) y quedarse ahí.
    Ir(Vec3),
    /// Recorrer puntos (vóxeles) en bucle.
    Patrullar(Vec<Vec3>, usize),
    /// No moverse.
    Quieto,
}

#[derive(Clone, Debug)]
pub struct Actor {
    pub id: u32,
    pub tipo: TipoActor,
    pub faccion: u16,
    pub cuerpo: Personaje,
    pub salud: f32,
    pub salud_max: f32,
    pub arma: Arma,
    /// Alcance de la vista (vóxeles).
    pub vista: f32,
    pub estado: EstadoActor,
    pub objetivo: Option<Blanco>,
    pub orden: Orden,
    /// Hacia dónde mira (radianes; 0 = +Z).
    pub yaw: f32,
    /// Segundos desde que murió.
    pub muerto_hace: f32,
    recarga: f32,
    percibir: f32,
    ve_objetivo: bool,
    ultimo_visto: Option<Vec3>,
    agresor: Option<Blanco>,
    investigar: Option<Vec3>,
    huir_de: Option<Vec3>,
    huir_t: f32,
    atasco: f32,
    desvio: f32,
    desvio_signo: f32,
    paseo: Option<Vec3>,
    espera: f32,
    mordido: bool,
    lado: f32,
    /// Puntos de la ruta A* que sigue (vóxeles), el destino para el que se
    /// calculó y cuánto falta para poder recalcularla.
    ruta: Vec<Vec3>,
    ruta_meta: Option<Vec3>,
    ruta_espera: f32,
    /// Tiempo acumulado desde su último tick (nivel de detalle).
    dt_pendiente: f32,
    /// Estado de la animación (esqueleto, mezcla de clips).
    pub anim: Animador,
}

impl Actor {
    pub fn vivo(&self) -> bool {
        self.estado != EstadoActor::Muerto
    }

    /// Centro del cuerpo (vóxeles), para apuntar.
    pub fn centro(&self) -> Vec3 {
        self.cuerpo.posicion + Vec3::new(0.0, self.cuerpo.alto * 0.55, 0.0)
    }

    /// Transformación de su malla (metros): en su sitio mirando a `yaw`; si
    /// muere, el cuerpo se va desplomando hasta quedar tendido.
    pub fn transformacion(&self) -> Mat4 {
        let p = self.cuerpo.posicion * VOXEL_SIZE;
        Mat4::from_translation(p)
            * Mat4::from_rotation_y(self.yaw)
            * self.anim.transformacion_caida()
    }

    fn entrada_anim(&self) -> Entrada {
        let v = Vec2::new(self.cuerpo.velocidad.x, self.cuerpo.velocidad.z).length() * VOXEL_SIZE;
        Entrada {
            velocidad: v,
            en_suelo: self.cuerpo.en_suelo,
            vivo: self.vivo(),
            zombie: self.tipo == TipoActor::Zombie,
            apuntando: self.arma.a_distancia()
                && self.objetivo.is_some()
                && matches!(self.estado, EstadoActor::Ataca | EstadoActor::Persigue),
            fusil: self.arma == Arma::Fusil,
        }
    }

    /// Malla del personaje en su pose actual (metros, espacio del modelo):
    /// va con [`Actor::transformacion`]. Siempre tiene la misma cantidad de
    /// vértices para su tipo ([`animacion::vertices_de`]).
    pub fn malla(&self, ropa: [f32; 3]) -> ChunkMesh {
        let pose = self.anim.pose(self.entrada_anim());
        animacion::malla_posada(&ESQUELETO, self.tipo, ropa, &pose)
    }

    fn aplicar_perfil(&mut self, t: TipoActor) {
        let p = perfil(t);
        self.tipo = t;
        self.salud_max = p.salud;
        self.salud = p.salud;
        self.arma = p.arma;
        self.vista = v(p.vista);
        self.cuerpo.vel_caminar = v(p.caminar);
        self.cuerpo.vel_correr = v(p.correr);
    }
}

/// El jugador, tal como lo ven los actores.
#[derive(Clone, Debug)]
pub struct Jugador {
    /// Centro de los pies (vóxeles).
    pub posicion: Vec3,
    pub salud: f32,
    pub salud_max: f32,
    /// Si es `false` (por ejemplo, volando con la cámara libre) nadie lo ve ni lo ataca.
    pub activo: bool,
}

impl Jugador {
    pub fn vivo(&self) -> bool {
        self.salud > 0.0 && self.activo
    }
    fn centro(&self) -> Vec3 {
        self.posicion + Vec3::new(0.0, v(1.0), 0.0)
    }
}

/// Lo que pasó (para guiones, registros y efectos).
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum EventoActor {
    Muerte {
        id: u32,
        clase: TipoActor,
        faccion: String,
        por: Option<Blanco>,
        posicion: [f32; 3],
    },
    /// Un mordido se levantó como zombie.
    Infeccion {
        id: u32,
        posicion: [f32; 3],
    },
    JugadorHerido {
        cantidad: f32,
        salud: f32,
        por: Option<Blanco>,
    },
    JugadorMuerto {
        por: Option<Blanco>,
    },
    Disparo {
        id: u32,
        desde: [f32; 3],
        hasta: [f32; 3],
        acerto: Option<Blanco>,
    },
}

struct Ruido {
    pos: Vec3,
    radio: f32,
    vida: f32,
}

/// Contadores para informes.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Contadores {
    pub disparos: u32,
    pub impactos: u32,
    pub mordidas: u32,
    pub muertes: u32,
    pub infecciones: u32,
}

/// Datos de un actor para guiones e informes (metros).
#[derive(Clone, Debug, Serialize)]
pub struct InfoActor {
    pub id: u32,
    pub tipo: TipoActor,
    pub faccion: String,
    pub posicion: [f32; 3],
    pub salud: f32,
    pub estado: EstadoActor,
    pub objetivo: Option<Blanco>,
    pub arma: Arma,
}

#[derive(Clone, Debug, Serialize)]
pub struct ResumenFaccion {
    pub faccion: String,
    pub vivos: usize,
    pub muertos: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Resumen {
    pub vivos: usize,
    pub muertos: usize,
    pub por_faccion: Vec<ResumenFaccion>,
    pub contadores: Contadores,
}

/// Instantánea de un actor para que los demás lo vean durante un paso.
#[derive(Clone, Copy)]
struct Snap {
    id: u32,
    pos: Vec3,
    centro: Vec3,
    faccion: u16,
    vivo: bool,
}

enum Ataque {
    Cuerpo(Blanco),
    Disparo(Vec3),
}

/// Todos los personajes del mundo.
pub struct Actores {
    pub facciones: Facciones,
    lista: Vec<Actor>,
    indice: FxHashMap<u32, usize>,
    siguiente: u32,
    rng: u64,
    pub jugador: Option<Jugador>,
    eventos: Vec<EventoActor>,
    ruidos: Vec<Ruido>,
    acumulado: f32,
    /// Ticks de IA transcurridos (para repartir el nivel de detalle).
    ticks: u32,
    pub tiempo: f32,
    pub contadores: Contadores,
    /// Bordes del mapa (vóxeles, en XZ): nadie sale de ahí.
    pub limites: Option<(Vec2, Vec2)>,
}

impl Default for Actores {
    fn default() -> Self {
        Self::new()
    }
}

fn azar(rng: &mut u64) -> f32 {
    // xorshift64*
    let mut x = *rng;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *rng = x;
    ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
}

fn celda(p: Vec3) -> (i32, i32) {
    let c = v(CELDA);
    ((p.x / c).floor() as i32, (p.z / c).floor() as i32)
}

fn plano(p: Vec3) -> Vec2 {
    Vec2::new(p.x, p.z)
}

fn girar(d: Vec2, a: f32) -> Vec2 {
    let (s, c) = a.sin_cos();
    Vec2::new(d.x * c - d.y * s, d.x * s + d.y * c)
}

/// ¿Ve `desde` el punto `hasta` sin vóxeles sólidos de por medio?
fn linea_de_vista(mundo: &World, desde: Vec3, hasta: Vec3) -> bool {
    let d = hasta - desde;
    let l = d.length();
    if l < 1.0 {
        return true;
    }
    mundo.raycast(desde, d, l - 1.0).is_none()
}

/// ¿Hay algo sólido bajo `p` (vóxeles, a la altura de los pies) a menos de `hondo`?
fn hay_piso(mundo: &World, p: Vec3, hondo: f32) -> bool {
    let (x, z) = (p.x.floor() as i32, p.z.floor() as i32);
    let y0 = p.y.floor() as i32 + 1;
    (0..=(hondo as i32 + 1)).any(|k| mundo.get(IVec3::new(x, y0 - k, z)).is_solid())
}

/// Puntos (metros) al aire libre para repartir `n` personajes: columnas cuya
/// superficie más alta es calle, tierra o pasto (no techos ni copas de árboles), dentro de
/// `radio` metros de `centro` (vóxeles) o en todo el mapa.
fn al_aire_libre(
    mundo: &World,
    e: &Escena,
    centro: Vec3,
    radio: Option<f32>,
    n: u32,
    rng: &mut u64,
) -> Vec<(f32, Option<f32>, f32)> {
    use motor_voxel::Material;
    let (ancho, fondo) = (e.suelo.ancho, e.suelo.fondo);
    let c = centro * VOXEL_SIZE;
    let mut out = Vec::with_capacity(n as usize);
    let mut intentos = 0;
    while out.len() < n as usize && intentos < n * 200 {
        intentos += 1;
        let (x, z) = match radio {
            Some(r) => {
                let ang = azar(rng) * std::f32::consts::TAU;
                let d = r * azar(rng).sqrt();
                (c.x + ang.cos() * d, c.z + ang.sin() * d)
            }
            None => (azar(rng) * ancho, azar(rng) * fondo),
        };
        if !(1.0..ancho - 1.0).contains(&x) || !(1.0..fondo - 1.0).contains(&z) {
            continue;
        }
        let y = piso(mundo, v(x), v(z), v(400.0));
        let (ix, iz) = (v(x).floor() as i32, v(z).floor() as i32);
        let suelo = mundo.get(IVec3::new(ix, y as i32 - 1, iz));
        // Suelo de verdad: bajo la superficie hay 1,5 m macizos (no una copa
        // de árbol ni un alero con aire debajo). El relieve de los mapas reales
        // es una cáscara de unos 2 m, así que no se pide más.
        let macizo =
            (2..=v(1.5) as i32).all(|k| mundo.get(IVec3::new(ix, y as i32 - k, iz)).is_solid());
        if macizo
            && matches!(
                suelo,
                Material::Asfalto | Material::Tierra | Material::Vegetacion
            )
        {
            out.push((x, None, z));
        }
    }
    out
}

/// Busca dónde pararse en la columna (x, z) (vóxeles), bajando desde `desde_y`:
/// el primer sólido con 2 m libres encima. Devuelve la altura de los pies.
pub fn piso(mundo: &World, x: f32, z: f32, desde_y: f32) -> f32 {
    let (ix, iz) = (x.floor() as i32, z.floor() as i32);
    let alto = v(2.0).ceil() as i32;
    let mut y = desde_y.floor() as i32;
    // Lo que hay sobre el punto de partida se da por libre: así, pedir un
    // punto justo encima de un piso (o un techo) aparece sobre él.
    let mut libres = alto;
    while y > -64 {
        if mundo.get(IVec3::new(ix, y, iz)).is_solid() {
            if libres >= alto {
                return (y + 1) as f32;
            }
            libres = 0;
        } else {
            libres += 1;
        }
        y -= 1;
    }
    1.0
}

impl Actores {
    pub fn new() -> Self {
        Actores {
            facciones: Facciones::default(),
            lista: Vec::new(),
            indice: FxHashMap::default(),
            siguiente: 1,
            rng: 0x9E37_79B9_7F4A_7C15,
            jugador: None,
            eventos: Vec::new(),
            ruidos: Vec::new(),
            acumulado: 0.0,
            ticks: 0,
            tiempo: 0.0,
            contadores: Contadores::default(),
            limites: None,
        }
    }

    /// Facciones y personajes iniciales de una escena (el mundo ya construido).
    /// `inicio` es el punto de inicio del jugador (vóxeles), si la escena tiene.
    pub fn desde_escena(e: &Escena, mundo: &World, inicio: Option<Vec3>) -> Self {
        let mut a = Actores::new();
        a.limites = Some((
            Vec2::splat(v(0.5)),
            Vec2::new(v(e.suelo.ancho - 0.5), v(e.suelo.fondo - 0.5)),
        ));
        for f in &e.facciones {
            a.facciones.crear(&f.nombre, f.color);
        }
        for f in &e.facciones {
            let id = a.facciones.crear(&f.nombre, None);
            for o in &f.hostiles {
                let o = a.facciones.crear(o, None);
                a.facciones.fijar(id, o, Relacion::Hostil);
            }
            for o in &f.aliados {
                let o = a.facciones.crear(o, None);
                a.facciones.fijar(id, o, Relacion::Aliado);
            }
        }
        let centro = inicio.unwrap_or(Vec3::new(
            v(e.suelo.ancho) * 0.5,
            0.0,
            v(e.suelo.fondo) * 0.5,
        ));
        for (k, g) in e.actores.iter().enumerate() {
            let faccion = g.faccion.as_deref().map(|f| a.facciones.crear(f, None));
            let patrulla: Vec<Vec3> = g
                .patrulla
                .iter()
                .map(|p| {
                    let (x, z) = (v(p[0]), v(p[1]));
                    Vec3::new(x, piso(mundo, x, z, v(400.0)), z)
                })
                .collect();
            let n = g.cantidad.min(2000);
            let puntos: Vec<(f32, Option<f32>, f32)> = match g.en.as_deref() {
                Some(en) => {
                    let radio = g.radio.unwrap_or(3.0);
                    (0..n)
                        .filter_map(|i| {
                            // Reparto en espiral (determinista) dentro del radio.
                            let t = i as f32 * 2.399_963;
                            let r = radio * ((i as f32 + 0.5) / n as f32).sqrt();
                            let (dx, dz) = (r * t.cos(), r * t.sin());
                            match en {
                                [x, z] => Some((*x + dx, None, *z + dz)),
                                [x, y, z] => Some((*x + dx, Some(*y), *z + dz)),
                                _ => None,
                            }
                        })
                        .collect()
                }
                None => {
                    let mut rng = 0x51_7C_C1_B7_27_22_0A_95u64 ^ ((k as u64 + 1) * 0x9E37_79B9);
                    al_aire_libre(mundo, e, centro, g.radio, n, &mut rng)
                }
            };
            for (i, (x, y, z)) in puntos.into_iter().enumerate() {
                let id = a.aparecer(mundo, g.tipo, Vec3::new(x, 0.0, z), y, faccion);
                if let Some(act) = a.get_mut(id) {
                    if let Some(s) = g.salud {
                        act.salud = s.max(1.0);
                        act.salud_max = act.salud_max.max(act.salud);
                    }
                    if !patrulla.is_empty() {
                        act.orden = Orden::Patrullar(patrulla.clone(), i % patrulla.len());
                    }
                }
            }
        }
        a
    }

    /// Crea un actor en `pos` (metros; se usa x y z). Si `altura` es `None`
    /// aparece en lo más alto de la columna; si no, busca piso bajando desde ahí.
    pub fn aparecer(
        &mut self,
        mundo: &World,
        tipo: TipoActor,
        pos: Vec3,
        altura: Option<f32>,
        faccion: Option<u16>,
    ) -> u32 {
        let (x, z) = (v(pos.x), v(pos.z));
        let y = piso(mundo, x, z, altura.map_or(v(400.0), |h| v(h) + 1.0));
        let id = self.siguiente;
        self.siguiente += 1;
        let mut a = Actor {
            id,
            tipo,
            faccion: faccion.unwrap_or_else(|| faccion_por_defecto(tipo)),
            cuerpo: Personaje::new(Vec3::new(x, y, z)),
            salud: 0.0,
            salud_max: 0.0,
            arma: Arma::Punos,
            vista: 0.0,
            estado: EstadoActor::Quieto,
            objetivo: None,
            orden: Orden::Libre,
            yaw: azar(&mut self.rng) * std::f32::consts::TAU,
            muerto_hace: 0.0,
            recarga: 0.0,
            percibir: azar(&mut self.rng) * 0.3,
            ve_objetivo: false,
            ultimo_visto: None,
            agresor: None,
            investigar: None,
            huir_de: None,
            huir_t: 0.0,
            atasco: 0.0,
            desvio: 0.0,
            desvio_signo: 1.0,
            paseo: None,
            espera: azar(&mut self.rng) * 3.0,
            mordido: false,
            lado: if azar(&mut self.rng) < 0.5 { -1.0 } else { 1.0 },
            ruta: Vec::new(),
            ruta_meta: None,
            ruta_espera: 0.0,
            dt_pendiente: 0.0,
            anim: Animador::default(),
        };
        a.aplicar_perfil(tipo);
        self.indice.insert(id, self.lista.len());
        self.lista.push(a);
        id
    }

    pub fn lista(&self) -> &[Actor] {
        &self.lista
    }

    pub fn get(&self, id: u32) -> Option<&Actor> {
        self.indice.get(&id).map(|&i| &self.lista[i])
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Actor> {
        self.indice.get(&id).map(|&i| &mut self.lista[i])
    }

    pub fn vivos(&self) -> usize {
        self.lista.iter().filter(|a| a.vivo()).count()
    }

    /// Manda a un actor a atacar a un blanco (lo busca aunque no lo vea).
    pub fn atacar(&mut self, id: u32, b: Blanco) -> bool {
        let donde = match b {
            Blanco::Jugador => self.jugador.as_ref().map(|j| j.posicion),
            Blanco::Actor(o) => self.get(o).map(|o| o.cuerpo.posicion),
        };
        let Some(a) = self.get_mut(id) else {
            return false;
        };
        if !a.vivo() || b == Blanco::Actor(id) {
            return false;
        }
        a.agresor = Some(b);
        a.objetivo = Some(b);
        a.ultimo_visto = donde;
        a.investigar = donde;
        a.percibir = 0.0;
        true
    }

    /// Quita un actor del mundo.
    pub fn eliminar(&mut self, id: u32) -> bool {
        let Some(i) = self.indice.remove(&id) else {
            return false;
        };
        self.lista.swap_remove(i);
        if i < self.lista.len() {
            self.indice.insert(self.lista[i].id, i);
        }
        true
    }

    /// Pone o mueve al jugador (vóxeles, centro de los pies).
    pub fn fijar_jugador(&mut self, posicion: Vec3, activo: bool) {
        match &mut self.jugador {
            Some(j) => {
                j.posicion = posicion;
                j.activo = activo;
            }
            None => {
                self.jugador = Some(Jugador {
                    posicion,
                    salud: 100.0,
                    salud_max: 100.0,
                    activo,
                })
            }
        }
    }

    pub fn info(&self, a: &Actor) -> InfoActor {
        let p = a.cuerpo.posicion * VOXEL_SIZE;
        InfoActor {
            id: a.id,
            tipo: a.tipo,
            faccion: self.facciones.nombre(a.faccion).to_owned(),
            posicion: [
                (p.x * 100.0).round() / 100.0,
                (p.y * 100.0).round() / 100.0,
                (p.z * 100.0).round() / 100.0,
            ],
            salud: a.salud.max(0.0).round(),
            estado: a.estado,
            objetivo: a.objetivo,
            arma: a.arma,
        }
    }

    pub fn resumen(&self) -> Resumen {
        let mut por: Vec<ResumenFaccion> = Vec::new();
        for a in &self.lista {
            let nombre = self.facciones.nombre(a.faccion);
            let i = match por.iter().position(|f| f.faccion == nombre) {
                Some(i) => i,
                None => {
                    por.push(ResumenFaccion {
                        faccion: nombre.to_owned(),
                        vivos: 0,
                        muertos: 0,
                    });
                    por.len() - 1
                }
            };
            if a.vivo() {
                por[i].vivos += 1;
            } else {
                por[i].muertos += 1;
            }
        }
        let vivos = self.vivos();
        Resumen {
            vivos,
            muertos: self.lista.len() - vivos,
            por_faccion: por,
            contadores: self.contadores,
        }
    }

    /// Saca los eventos ocurridos desde la última lectura.
    pub fn tomar_eventos(&mut self) -> Vec<EventoActor> {
        std::mem::take(&mut self.eventos)
    }

    fn evento(&mut self, e: EventoActor) {
        if self.eventos.len() < MAX_EVENTOS {
            self.eventos.push(e);
        }
    }

    /// Un ruido (disparo, explosión) que atrae a zombies y curiosos y espanta a civiles.
    /// Posición y radio en vóxeles.
    pub fn ruido(&mut self, pos: Vec3, radio: f32) {
        if self.ruidos.len() < 64 {
            self.ruidos.push(Ruido {
                pos,
                radio,
                vida: 1.5,
            });
        }
    }

    /// Hace daño a un blanco. Si el jugador agrede a una facción neutral, esa
    /// facción pasa a ser hostil con él.
    pub fn danar(&mut self, b: Blanco, cantidad: f32, por: Option<Blanco>) {
        match b {
            Blanco::Jugador => {
                let Some(j) = &mut self.jugador else { return };
                if !j.vivo() {
                    return;
                }
                j.salud = (j.salud - cantidad).clamp(0.0, j.salud_max);
                if cantidad <= 0.0 {
                    return;
                }
                let salud = j.salud;
                self.evento(EventoActor::JugadorHerido {
                    cantidad,
                    salud,
                    por,
                });
                if salud <= 0.0 {
                    self.evento(EventoActor::JugadorMuerto { por });
                }
            }
            Blanco::Actor(id) => {
                let por_zombie = matches!(por, Some(Blanco::Actor(z)) if self.get(z).is_some_and(|z| z.tipo == TipoActor::Zombie));
                let Some(&i) = self.indice.get(&id) else {
                    return;
                };
                let a = &mut self.lista[i];
                if !a.vivo() {
                    return;
                }
                if cantidad <= 0.0 {
                    a.salud = (a.salud - cantidad).min(a.salud_max);
                    return;
                }
                a.salud -= cantidad;
                a.anim.golpeado();
                if let Some(p) = por
                    && p != Blanco::Actor(id)
                {
                    a.agresor = Some(p);
                    if a.objetivo.is_none() {
                        a.percibir = 0.0;
                    }
                }
                if por_zombie && a.tipo != TipoActor::Zombie {
                    a.mordido = true;
                }
                let faccion = a.faccion;
                if a.salud <= 0.0 {
                    a.salud = 0.0;
                    a.estado = EstadoActor::Muerto;
                    a.muerto_hace = 0.0;
                    a.objetivo = None;
                    let (clase, pos) = (a.tipo, a.cuerpo.posicion * VOXEL_SIZE);
                    self.contadores.muertes += 1;
                    let faccion = self.facciones.nombre(faccion).to_owned();
                    self.evento(EventoActor::Muerte {
                        id,
                        clase,
                        faccion,
                        por,
                        posicion: pos.to_array(),
                    });
                }
                if por == Some(Blanco::Jugador)
                    && faccion != ZOMBIES
                    && faccion != CIVILES
                    && self.facciones.relacion(faccion, JUGADOR) != Relacion::Hostil
                {
                    self.facciones.fijar(faccion, JUGADOR, Relacion::Hostil);
                }
            }
        }
    }

    /// Daño y empujón de una explosión (vóxeles) a todos los que estén cerca.
    pub fn explosion(&mut self, e: &Explosion, por: Option<Blanco>) {
        let alcance = e.radius * 2.0 + v(1.0);
        let fuerza = e.power as f32;
        self.ruido(e.center, v(30.0 + fuerza * 8.0));
        let mut golpes = Vec::new();
        for a in &mut self.lista {
            let d = a.centro() - e.center;
            let l = d.length();
            if l < alcance {
                let k = 1.0 - l / alcance;
                let empuje = (d.normalize_or_zero() + Vec3::Y * 0.6) * v(3.0 + fuerza) * k;
                a.cuerpo.velocidad += empuje;
                a.cuerpo.en_suelo = false;
                golpes.push((Blanco::Actor(a.id), fuerza * 16.0 * k));
            }
        }
        if let Some(j) = &self.jugador {
            let l = (j.centro() - e.center).length();
            if l < alcance {
                golpes.push((Blanco::Jugador, fuerza * 10.0 * (1.0 - l / alcance)));
            }
        }
        for (b, d) in golpes {
            if Some(b) != por || b != Blanco::Jugador {
                self.danar(b, d, por);
            }
        }
    }

    /// Primer personaje que corta el rayo (vóxeles), sin pasar `max`.
    pub fn rayo(
        &self,
        origen: Vec3,
        dir: Vec3,
        max: f32,
        excluir: Option<Blanco>,
    ) -> Option<(Blanco, f32)> {
        let dir = dir.normalize_or_zero();
        let inv = Vec3::ONE / dir;
        let caja = |min: Vec3, max_c: Vec3| -> Option<f32> {
            let t1 = (min - origen) * inv;
            let t2 = (max_c - origen) * inv;
            let tmin = t1.min(t2).max_element();
            let tmax = t1.max(t2).min_element();
            (tmax >= tmin.max(0.0)).then_some(tmin.max(0.0))
        };
        let mut mejor: Option<(Blanco, f32)> = None;
        for a in &self.lista {
            if !a.vivo() || excluir == Some(Blanco::Actor(a.id)) {
                continue;
            }
            let p = a.cuerpo.posicion;
            let r = a.cuerpo.medio_ancho;
            if let Some(t) = caja(p - Vec3::new(r, 0.0, r), p + Vec3::new(r, a.cuerpo.alto, r))
                && t <= max
                && mejor.is_none_or(|(_, m)| t < m)
            {
                mejor = Some((Blanco::Actor(a.id), t));
            }
        }
        if let Some(j) = &self.jugador
            && j.vivo()
            && excluir != Some(Blanco::Jugador)
        {
            let r = v(0.3);
            if let Some(t) = caja(
                j.posicion - Vec3::new(r, 0.0, r),
                j.posicion + Vec3::new(r, v(1.8), r),
            ) && t <= max
                && mejor.is_none_or(|(_, m)| t < m)
            {
                mejor = Some((Blanco::Jugador, t));
            }
        }
        mejor
    }

    /// Avanza `dt` segundos: IA, física de los cuerpos y combate. Devuelve los
    /// cambios en el mundo (balas que rompen cosas) para remallar.
    pub fn paso(
        &mut self,
        mundo: &mut World,
        estructuras: &mut Estructuras,
        dt: f32,
    ) -> ExplosionResult {
        let mut cambios = ExplosionResult::default();
        if self.lista.is_empty() {
            return cambios;
        }
        self.acumulado = (self.acumulado + dt).min(0.25);
        while self.acumulado >= TICK {
            self.acumulado -= TICK;
            self.tick(mundo, estructuras, TICK, &mut cambios);
        }
        let d = &mut cambios.dirty_chunks;
        d.sort_by_key(|k| (k.y, k.z, k.x));
        d.dedup();
        cambios
    }

    fn tick(
        &mut self,
        mundo: &mut World,
        _estructuras: &mut Estructuras,
        dt: f32,
        cambios: &mut ExplosionResult,
    ) {
        self.tiempo += dt;
        self.ruidos.retain_mut(|r| {
            r.vida -= dt;
            r.vida > 0.0
        });

        // Instantáneas y rejilla de vecinos.
        let snaps: Vec<Snap> = self
            .lista
            .iter()
            .map(|a| Snap {
                id: a.id,
                pos: a.cuerpo.posicion,
                centro: a.centro(),
                faccion: a.faccion,
                vivo: a.vivo(),
            })
            .collect();
        let mut rejilla: FxHashMap<(i32, i32), Vec<u32>> = FxHashMap::default();
        for (i, s) in snaps.iter().enumerate() {
            if s.vivo {
                rejilla.entry(celda(s.pos)).or_default().push(i as u32);
            }
        }
        let jugador = self
            .jugador
            .as_ref()
            .filter(|j| j.vivo())
            .map(|j| (j.posicion, j.centro()));
        // Desde dónde se mira el mundo (el jugador, aunque esté muerto o en
        // cámara libre): decide el nivel de detalle.
        let observador = self.jugador.as_ref().map(|j| j.posicion);

        let mut ataques: Vec<(usize, Ataque)> = Vec::new();
        // Rutas A* que se pueden calcular en este tick (el resto espera).
        let mut rutas_libres = RUTAS_POR_TICK;
        let mut tiempo_rutas = std::time::Duration::ZERO;
        let mut danos: Vec<(Blanco, f32, Option<Blanco>)> = Vec::new();
        let mut reanimar: Vec<usize> = Vec::new();
        let mut rng = self.rng;
        let tiempo = self.tiempo;
        let limites = self.limites;
        let Actores {
            lista,
            facciones,
            indice,
            ruidos,
            ticks,
            ..
        } = self;

        let pos_de = |b: Blanco| -> Option<(Vec3, Vec3)> {
            match b {
                Blanco::Jugador => jugador,
                Blanco::Actor(id) => indice
                    .get(&id)
                    .map(|&i| snaps[i])
                    .filter(|s| s.vivo)
                    .map(|s| (s.pos, s.centro)),
            }
        };

        let n_tick = *ticks;
        *ticks = ticks.wrapping_add(1);
        for (i, a) in lista.iter_mut().enumerate() {
            // Nivel de detalle de la IA: lejos del jugador se piensa y se
            // mueve menos seguido (con pasos más largos), repartido entre
            // ticks para que no coincidan todos.
            a.dt_pendiente += dt;
            let cada = cada_cuantos(observador, a.cuerpo.posicion, a.vivo());
            if (n_tick.wrapping_add(a.id)) % cada != 0 {
                continue;
            }
            let dt = std::mem::take(&mut a.dt_pendiente);
            if !a.vivo() {
                a.muerto_hace += dt;
                if a.mordido && a.muerto_hace > REANIMAR {
                    reanimar.push(i);
                }
                // El cadáver también cae si le quitan el piso.
                a.cuerpo.paso(mundo, Intencion::default(), dt);
                let e = a.entrada_anim();
                a.anim.actualizar(e, dt);
                continue;
            }
            a.recarga -= dt;
            a.percibir -= dt;
            a.espera -= dt;
            let pos = a.cuerpo.posicion;
            let ojos = a.cuerpo.ojos();
            // --- Percepción (unas 4 veces por segundo, escalonada).
            if a.percibir <= 0.0 {
                // Lejos del jugador (más de 150 m) mira menos seguido: nadie lo ve.
                let lejos =
                    observador.is_some_and(|p| p.distance_squared(pos) > v(150.0) * v(150.0));
                a.percibir = if lejos { 1.0 } else { 0.2 } + azar(&mut rng) * 0.15;
                let es_hostil = |faccion: u16, b: Blanco| {
                    a.agresor == Some(b)
                        || facciones.relacion(a.faccion, faccion) == Relacion::Hostil
                };
                let mut candidatos: Vec<(f32, Blanco, Vec3)> = Vec::new();
                let (cx, cz) = celda(pos);
                let r = (a.vista / v(CELDA)).ceil() as i32;
                for dz in -r..=r {
                    for dx in -r..=r {
                        let Some(ids) = rejilla.get(&(cx + dx, cz + dz)) else {
                            continue;
                        };
                        for &j in ids {
                            let s = &snaps[j as usize];
                            if s.id == a.id || !es_hostil(s.faccion, Blanco::Actor(s.id)) {
                                continue;
                            }
                            let d2 = s.centro.distance_squared(ojos);
                            if d2 < a.vista * a.vista {
                                candidatos.push((d2, Blanco::Actor(s.id), s.centro));
                            }
                        }
                    }
                }
                if let Some((_, c)) = jugador
                    && es_hostil(JUGADOR, Blanco::Jugador)
                {
                    let d2 = c.distance_squared(ojos);
                    if d2 < a.vista * a.vista {
                        candidatos.push((d2, Blanco::Jugador, c));
                    }
                }
                candidatos.sort_by(|x, y| x.0.total_cmp(&y.0));
                // Seguir al objetivo actual si aún se ve; si no, el más cercano visible.
                if let Some(o) = a.objetivo
                    && let Some(k) = candidatos.iter().position(|c| c.1 == o)
                {
                    let c = candidatos.remove(k);
                    candidatos.insert(0, c);
                }
                let olfato = if a.tipo == TipoActor::Zombie {
                    v(3.0)
                } else {
                    v(1.2)
                };
                let visto = candidatos
                    .iter()
                    .take(4)
                    .find(|(d2, _, c)| *d2 < olfato * olfato || linea_de_vista(mundo, ojos, *c));
                match visto {
                    Some(&(_, b, c)) => {
                        a.objetivo = Some(b);
                        a.ve_objetivo = true;
                        a.ultimo_visto = Some(c);
                        a.investigar = None;
                    }
                    None => {
                        a.ve_objetivo = false;
                        if a.objetivo.take().is_some() {
                            a.investigar = a.ultimo_visto.take();
                        }
                    }
                }
                if a.objetivo.is_none() {
                    for r in ruidos.iter() {
                        if r.pos.distance_squared(pos) < r.radio * r.radio {
                            if a.tipo == TipoActor::Civil {
                                a.huir_de = Some(r.pos);
                                a.huir_t = 6.0;
                            } else if a.orden == Orden::Libre || a.tipo == TipoActor::Zombie {
                                a.investigar = Some(r.pos);
                            }
                        }
                    }
                }
            }
            // El objetivo pudo morir entre percepciones.
            let objetivo = a.objetivo.and_then(|b| pos_de(b).map(|p| (b, p)));
            if a.objetivo.is_some() && objetivo.is_none() {
                a.objetivo = None;
                a.ve_objetivo = false;
            }

            // --- Conducta.
            let mut destino: Option<Vec3> = None;
            // Solo los viajes con propósito usan rutas A*; pasear, huir o
            // moverse de lado van derecho (es barato y no hace falta más).
            let mut con_ruta = false;
            let mut correr = false;
            let mut mirar: Option<Vec3> = None;
            let herido = a.salud < 0.3 * a.salud_max;
            if a.tipo == TipoActor::Civil && (objetivo.is_some() || a.huir_t > 0.0) {
                a.huir_t -= dt;
                let amenaza = objetivo.map(|(_, p)| p.0).or(a.huir_de).unwrap_or(pos);
                let lejos = plano(pos - amenaza).normalize_or(Vec2::X);
                destino = Some(pos + Vec3::new(lejos.x, 0.0, lejos.y) * v(10.0));
                correr = true;
                a.estado = EstadoActor::Huye;
            } else if let Some((b, (tp, tc))) = objetivo {
                let d = tp - pos;
                let dist = plano(d).length();
                if a.arma.a_distancia() && herido {
                    let lejos = plano(-d).normalize_or(Vec2::X);
                    destino = Some(pos + Vec3::new(lejos.x, 0.0, lejos.y) * v(10.0));
                    correr = true;
                    a.estado = EstadoActor::Huye;
                } else if !a.arma.a_distancia() {
                    if dist <= v(a.arma.alcance()) && d.y.abs() < v(1.5) {
                        a.estado = EstadoActor::Ataca;
                        mirar = Some(tp);
                        if a.recarga <= 0.0 {
                            ataques.push((i, Ataque::Cuerpo(b)));
                            a.recarga = a.arma.cadencia();
                        }
                    } else {
                        a.estado = EstadoActor::Persigue;
                        destino = Some(tp);
                        con_ruta = true;
                        correr = true;
                    }
                } else {
                    mirar = Some(tp);
                    let alcance = v(a.arma.alcance());
                    if dist > alcance * 0.7 || !a.ve_objetivo {
                        a.estado = EstadoActor::Persigue;
                        destino = Some(tp);
                        con_ruta = true;
                        correr = true;
                    } else if dist < v(5.0) {
                        a.estado = EstadoActor::Ataca;
                        let atras = plano(-d).normalize_or(Vec2::X);
                        destino = Some(pos + Vec3::new(atras.x, 0.0, atras.y) * v(3.0));
                    } else {
                        a.estado = EstadoActor::Ataca;
                        // Moverse de lado a ratos para no ser un blanco fijo.
                        if fase(tiempo, a.id) && dist > v(8.0) {
                            let lado = girar(plano(d).normalize_or(Vec2::X), a.lado * 1.57);
                            destino = Some(pos + Vec3::new(lado.x, 0.0, lado.y) * v(2.0));
                        }
                    }
                    if a.ve_objetivo && a.recarga <= 0.0 && dist <= alcance {
                        ataques.push((i, Ataque::Disparo(tc)));
                        a.recarga = a.arma.cadencia() * (0.8 + azar(&mut rng) * 0.5);
                    }
                }
            } else if let Some(p) = a.investigar {
                a.estado = EstadoActor::Investiga;
                destino = Some(p);
                con_ruta = true;
                correr = a.tipo == TipoActor::Zombie;
                if plano(p - pos).length() < v(1.5) {
                    a.investigar = None;
                    a.espera = 2.0 + azar(&mut rng) * 3.0;
                }
            } else {
                match &mut a.orden {
                    Orden::Ir(p) => {
                        a.estado = EstadoActor::Va;
                        destino = Some(*p);
                        con_ruta = true;
                        if plano(*p - pos).length() < v(0.8) {
                            a.orden = Orden::Quieto;
                        }
                    }
                    Orden::Patrullar(puntos, k) => {
                        a.estado = EstadoActor::Patrulla;
                        if let Some(p) = puntos.get(*k).copied() {
                            destino = Some(p);
                            con_ruta = true;
                            if plano(p - pos).length() < v(1.0) {
                                *k = (*k + 1) % puntos.len();
                            }
                        }
                    }
                    Orden::Quieto => a.estado = EstadoActor::Quieto,
                    Orden::Libre => {
                        if a.paseo.is_none() && a.espera <= 0.0 {
                            let ang = azar(&mut rng) * std::f32::consts::TAU;
                            let r = v(3.0 + azar(&mut rng) * 7.0);
                            a.paseo = Some(pos + Vec3::new(ang.cos() * r, 0.0, ang.sin() * r));
                        }
                        match a.paseo {
                            Some(p) => {
                                a.estado = EstadoActor::Deambula;
                                destino = Some(p);
                                if plano(p - pos).length() < v(0.8) {
                                    a.paseo = None;
                                    a.espera = 2.0 + azar(&mut rng) * 5.0;
                                }
                            }
                            None => a.estado = EstadoActor::Quieto,
                        }
                    }
                }
            }

            // --- Ruta: si el destino está lejos o a otra altura, seguir una
            // ruta A* (rodea edificios, usa puertas y escaleras) en vez de ir
            // en línea recta.
            let mut paso_a = destino;
            let mut saltar = false;
            a.ruta_espera -= dt;
            match destino {
                Some(dst)
                    if con_ruta
                        && (plano(dst - pos).length() > v(2.5)
                            || (dst.y - pos.y).abs() > v(1.5)) =>
                {
                    let movida = a.ruta_meta.is_none_or(|m| (m - dst).length() > v(2.0));
                    if (movida || a.ruta.is_empty())
                        && a.ruta_espera <= 0.0
                        && rutas_libres > 0
                        && tiempo_rutas < PRESUPUESTO_RUTAS
                        && a.cuerpo.en_suelo
                    {
                        rutas_libres -= 1;
                        let t0 = std::time::Instant::now();
                        // Lejos del jugador, búsquedas más cortas.
                        let lim = navegacion::Limites {
                            nodos: if cada > 1 { 1200 } else { 4000 },
                            ..Default::default()
                        };
                        a.ruta = navegacion::ruta(mundo, pos, dst, lim).unwrap_or_default();
                        tiempo_rutas += t0.elapsed();
                        a.ruta_meta = Some(dst);
                        // Sin ruta: ir derecho y volver a intentar en un rato.
                        a.ruta_espera = if a.ruta.is_empty() { 4.0 } else { 0.8 };
                    }
                    while let Some(p) = a.ruta.first() {
                        if plano(*p - pos).length() < v(0.35) && (p.y - pos.y).abs() < v(1.2) {
                            a.ruta.remove(0);
                        } else {
                            break;
                        }
                    }
                    if let Some(p) = a.ruta.first() {
                        paso_a = Some(*p);
                        // Un escalón alto (o un muro bajo) en la ruta: saltar.
                        if p.y > pos.y + v(0.45) && plano(*p - pos).length() < v(1.2) {
                            saltar = true;
                        }
                    }
                }
                _ => {
                    a.ruta.clear();
                    a.ruta_meta = None;
                }
            }

            // --- Dirección: destino + separación de los vecinos + salir de atascos.
            let mut dir = Vec2::ZERO;
            if let Some(dst) = paso_a {
                let d = plano(dst - pos);
                if d.length() > v(0.3) {
                    dir = d.normalize();
                }
            }
            let sep = v(0.8);
            if let Some(ids) = rejilla.get(&celda(pos)) {
                for &j in ids {
                    let s = &snaps[j as usize];
                    if s.id == a.id {
                        continue;
                    }
                    let d = plano(pos - s.pos);
                    let l = d.length();
                    if l < sep && l > 1e-3 {
                        dir += d / l * (1.0 - l / sep) * 1.5;
                    }
                }
            }
            let quiere = destino.is_some() && dir.length() > 0.2;
            let vel = plano(a.cuerpo.velocidad).length();
            if quiere && vel < v(0.3) {
                a.atasco += dt;
            } else {
                a.atasco = (a.atasco - dt * 0.5).max(0.0);
            }
            if a.atasco > 0.25 && a.cuerpo.en_suelo {
                saltar = true;
            }
            if a.atasco > 0.9 {
                a.desvio = 1.0 + azar(&mut rng);
                a.desvio_signo = if azar(&mut rng) < 0.5 { -1.0 } else { 1.0 };
                a.atasco = 0.0;
                a.paseo = None;
                // La ruta no sirvió (algo nuevo en el camino): recalcular.
                a.ruta.clear();
                a.ruta_espera = 0.0;
            }
            if a.desvio > 0.0 {
                a.desvio -= dt;
                dir = girar(dir, 1.25 * a.desvio_signo);
            }
            // No tirarse al vacío (borde del mapa, techos altos): si adelante
            // no hay piso a menos de 4 m, buscar por otro lado.
            if dir.length_squared() > 0.01 && a.cuerpo.en_suelo {
                let n = dir.normalize();
                let ade = pos + Vec3::new(n.x, 0.0, n.y) * v(0.7);
                if !hay_piso(mundo, ade, v(4.0)) {
                    let izq = girar(n, 1.57 * a.desvio_signo);
                    let p2 = pos + Vec3::new(izq.x, 0.0, izq.y) * v(0.7);
                    dir = if hay_piso(mundo, p2, v(4.0)) { izq } else { -n };
                    if a.desvio <= 0.0 {
                        a.desvio = 0.6;
                    }
                    a.paseo = None;
                }
            }
            // Hacia dónde mira.
            let meta = mirar
                .map(|m| plano(m - pos))
                .filter(|d| d.length_squared() > 1e-4)
                .or((dir.length_squared() > 0.04).then_some(dir));
            if let Some(m) = meta {
                let objetivo_yaw = m.x.atan2(m.y);
                let mut dif = objetivo_yaw - a.yaw;
                dif = (dif + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
                a.yaw += dif * (10.0 * dt).min(1.0);
            }
            // --- Física del cuerpo.
            let vy = a.cuerpo.velocidad.y;
            // Dormido: quieto en el suelo sin querer moverse no necesita física
            // (salvo que le quiten el piso).
            let dormido = dir == Vec2::ZERO
                && !saltar
                && a.cuerpo.en_suelo
                && a.cuerpo.velocidad.length_squared() < 1e-4
                && mundo
                    .get(
                        (a.cuerpo.posicion - Vec3::new(0.0, 0.5, 0.0))
                            .floor()
                            .as_ivec3(),
                    )
                    .is_solid();
            if dormido {
                a.cuerpo.velocidad = Vec3::ZERO;
            } else if cada >= 6 && a.cuerpo.en_suelo && !saltar {
                // Lejos de todo: caminar sin choques finos, solo siguiendo
                // el piso (un muro más alto que un escalón lo frena).
                mover_barato(&mut a.cuerpo, mundo, dir, correr, dt);
            } else {
                a.cuerpo.paso(
                    mundo,
                    Intencion {
                        mover: dir,
                        saltar,
                        correr,
                    },
                    dt,
                );
            }
            let e = a.entrada_anim();
            a.anim.actualizar(e, dt);
            if let Some((lo, hi)) = limites {
                let p = &mut a.cuerpo.posicion;
                let (x, z) = (p.x.clamp(lo.x, hi.x), p.z.clamp(lo.y, hi.y));
                if x != p.x || z != p.z {
                    p.x = x;
                    p.z = z;
                    a.paseo = None;
                }
            }
            if a.cuerpo.en_suelo && vy < -v(11.0) {
                // Caída: más de ~6 m duele.
                danos.push((Blanco::Actor(a.id), (-vy * VOXEL_SIZE - 11.0) * 9.0, None));
            }
            if a.cuerpo.atascado(mundo) {
                // Aplastado por escombros.
                danos.push((Blanco::Actor(a.id), 60.0 * dt, None));
            }
            if a.cuerpo.posicion.y < v(-20.0) {
                danos.push((Blanco::Actor(a.id), 1000.0, None));
            }
        }
        self.rng = rng;

        for (b, d, por) in danos {
            self.danar(b, d, por);
        }

        // --- Ataques.
        for (i, ataque) in ataques {
            let (id, arma, ojos, tipo) = {
                let a = &self.lista[i];
                if !a.vivo() {
                    continue;
                }
                (a.id, a.arma, a.cuerpo.ojos(), a.tipo)
            };
            match ataque {
                Ataque::Cuerpo(b) => {
                    self.lista[i].anim.atacar();
                    if tipo == TipoActor::Zombie {
                        self.contadores.mordidas += 1;
                    }
                    self.danar(b, arma.dano(), Some(Blanco::Actor(id)));
                }
                Ataque::Disparo(centro) => {
                    let a = &self.lista[i];
                    let d = centro - ojos;
                    // No disparar si un aliado se cruza en la línea de tiro.
                    let faccion = a.faccion;
                    if let Some((Blanco::Actor(otro), _)) =
                        self.rayo(ojos, d, d.length(), Some(Blanco::Actor(id)))
                        && self.get(otro).is_some_and(|o| {
                            self.facciones.relacion(faccion, o.faccion) == Relacion::Aliado
                        })
                    {
                        continue;
                    }
                    self.contadores.disparos += 1;
                    self.lista[i].anim.disparar();
                    let a = &self.lista[i];
                    let dist = d.length();
                    let movimiento = plano(a.cuerpo.velocidad).length() > v(1.0);
                    let disp = arma.dispersion()
                        * (1.0 + dist / v(20.0))
                        * if movimiento { 1.8 } else { 1.0 };
                    let mut rng = self.rng;
                    let (u1, u2) = (azar(&mut rng), azar(&mut rng));
                    self.rng = rng;
                    let base = d.normalize_or(Vec3::Z);
                    let lado = base.cross(Vec3::Y).normalize_or(Vec3::X);
                    let arriba = lado.cross(base);
                    let ang = u1 * std::f32::consts::TAU;
                    let r = disp * u2.sqrt();
                    let dir = (base + (lado * ang.cos() + arriba * ang.sin()) * r).normalize();
                    let alcance = v(arma.alcance());
                    let muro = mundo
                        .raycast(ojos, dir, alcance)
                        .map(|(p, _)| (p, (p.as_vec3() + Vec3::splat(0.5) - ojos).length()));
                    let tope = muro.map_or(alcance, |(_, t)| t);
                    let blanco = self.rayo(ojos, dir, tope, Some(Blanco::Actor(id)));
                    let hasta = match blanco {
                        Some((golpe, t)) => {
                            self.contadores.impactos += 1;
                            self.danar(golpe, arma.dano(), Some(Blanco::Actor(id)));
                            ojos + dir * t
                        }
                        None => match muro {
                            // Lejos del jugador (más de 100 m) la bala no deja
                            // marca: nadie la vería y remallar cuesta.
                            Some((_, t))
                                if self.jugador.as_ref().is_some_and(|j| {
                                    j.posicion.distance_squared(ojos) > v(100.0) * v(100.0)
                                }) =>
                            {
                                ojos + dir * t
                            }
                            Some((p, t)) => {
                                // La bala rompe lo que toca (vidrio, madera, revoque…).
                                // Sin pasar por el modelo estructural: un agujero de
                                // bala no cambia las cargas y así cuesta muy poco.
                                let r = mundo.explode(Explosion {
                                    center: p.as_vec3() + Vec3::splat(0.5),
                                    radius: v(0.15).max(1.0),
                                    power: 3,
                                });
                                cambios.destroyed.extend(r.destroyed);
                                cambios.debris.extend(r.debris);
                                cambios.dirty_chunks.extend(r.dirty_chunks);
                                ojos + dir * t
                            }
                            None => ojos + dir * alcance,
                        },
                    };
                    self.ruido(ojos, v(50.0));
                    self.evento(EventoActor::Disparo {
                        id,
                        desde: (ojos * VOXEL_SIZE).to_array(),
                        hasta: (hasta * VOXEL_SIZE).to_array(),
                        acerto: blanco.map(|b| b.0),
                    });
                }
            }
        }

        // --- Mordidos que se levantan como zombies.
        for i in reanimar {
            let a = &mut self.lista[i];
            a.aplicar_perfil(TipoActor::Zombie);
            a.faccion = ZOMBIES;
            a.estado = EstadoActor::Deambula;
            a.orden = Orden::Libre;
            a.mordido = false;
            a.objetivo = None;
            a.agresor = None;
            a.muerto_hace = 0.0;
            a.cuerpo.velocidad = Vec3::ZERO;
            a.anim.levantarse();
            let (id, p) = (a.id, a.cuerpo.posicion * VOXEL_SIZE);
            self.contadores.infecciones += 1;
            self.evento(EventoActor::Infeccion {
                id,
                posicion: p.to_array(),
            });
        }

        // --- Cadáveres viejos.
        let viejos: Vec<u32> = self
            .lista
            .iter()
            .filter(|a| !a.vivo() && !a.mordido && a.muerto_hace > CADAVER)
            .map(|a| a.id)
            .collect();
        for id in viejos {
            self.eliminar(id);
        }
    }
}

/// Alterna cada ~1,5 s (desfasado por actor) entre moverse de lado o no.
fn fase(t: f32, id: u32) -> bool {
    ((t + id as f32 * 0.37) / 1.5) as i32 % 2 == 0
}

// ---------------------------------------------------------------- mallas

/// El esqueleto humano que comparten todos los personajes.
pub static ESQUELETO: std::sync::LazyLock<Esqueleto> = std::sync::LazyLock::new(Esqueleto::humano);

/// Malla de un personaje en reposo (metros, pies en el origen, mirando a +Z).
pub fn malla(tipo: TipoActor, ropa: [f32; 3]) -> ChunkMesh {
    animacion::malla_posada(&ESQUELETO, tipo, ropa, &animacion::Pose::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use motor_voxel::Material;

    fn plano_mundo(lado_m: f32) -> World {
        let mut w = World::new();
        let l = v(lado_m) as i32;
        w.fill_box(
            IVec3::new(-l, 0, -l),
            IVec3::new(l, 0, l),
            Material::RocaBase,
        );
        w
    }

    fn correr(a: &mut Actores, w: &mut World, segundos: f32) {
        let mut e = Estructuras::new();
        let mut t = 0.0;
        while t < segundos {
            a.paso(w, &mut e, 1.0 / 30.0);
            t += 1.0 / 30.0;
        }
    }

    #[test]
    fn aparecen_sobre_el_piso() {
        let w = plano_mundo(20.0);
        let mut a = Actores::new();
        let id = a.aparecer(&w, TipoActor::Civil, Vec3::new(1.0, 0.0, 1.0), None, None);
        let act = a.get(id).unwrap();
        assert_eq!(act.cuerpo.posicion.y, 1.0);
        assert_eq!(act.faccion, CIVILES);
    }

    #[test]
    fn zombies_persiguen_y_muerden_y_el_mordido_se_levanta() {
        let mut w = plano_mundo(30.0);
        let mut a = Actores::new();
        let z = a.aparecer(&w, TipoActor::Zombie, Vec3::new(0.0, 0.0, 0.0), None, None);
        let c = a.aparecer(&w, TipoActor::Civil, Vec3::new(6.0, 0.0, 0.0), None, None);
        a.get_mut(c).unwrap().orden = Orden::Quieto;
        // El civil no puede huir: se queda quieto (lo encerramos).
        a.get_mut(c).unwrap().cuerpo.vel_correr = 0.0;
        a.get_mut(c).unwrap().cuerpo.vel_caminar = 0.0;
        correr(&mut a, &mut w, 15.0);
        assert!(a.contadores.mordidas > 0, "el zombie no mordió");
        let civil = a.get(c).unwrap();
        assert_eq!(civil.tipo, TipoActor::Zombie, "el mordido no se levantó");
        assert!(a.get(z).unwrap().vivo());
    }

    #[test]
    fn rodea_un_muro_largo_para_llegar() {
        let mut w = plano_mundo(30.0);
        let m = |x: f32| v(x) as i32;
        // Muro de 3 m de alto entre el personaje y su destino; el paso está
        // 10 m al costado.
        w.fill_box(
            IVec3::new(m(5.0), 1, m(-20.0)),
            IVec3::new(m(5.25), m(3.0), m(10.0)),
            Material::Concreto,
        );
        let mut a = Actores::new();
        let id = a.aparecer(&w, TipoActor::Civil, Vec3::new(0.0, 0.0, 0.0), None, None);
        let meta = Vec3::new(v(10.0), 1.0, 0.0);
        a.get_mut(id).unwrap().orden = Orden::Ir(meta);
        correr(&mut a, &mut w, 25.0);
        let p = a.get(id).unwrap().cuerpo.posicion;
        assert!(
            plano(p - meta).length() < v(1.5),
            "no llegó: {p} (meta {meta})"
        );
    }

    #[test]
    fn entra_por_la_puerta_y_sube_al_segundo_piso() {
        let mut w = plano_mundo(30.0);
        let m = |x: f32| v(x) as i32;
        let g = m(0.25);
        let (x0, z0, x1, z1, h) = (m(5.0), m(-5.0), m(15.0), m(5.0), m(6.0));
        for (a, b) in [
            (IVec3::new(x0, 1, z0), IVec3::new(x1, h, z0 + g)),
            (IVec3::new(x0, 1, z1 - g), IVec3::new(x1, h, z1)),
            (IVec3::new(x1 - g, 1, z0), IVec3::new(x1, h, z1)),
            (IVec3::new(x0, 1, z0), IVec3::new(x0 + g, h, z1)),
        ] {
            w.fill_box(a, b, Material::Ladrillo);
        }
        // Puerta de 1 m × 2,1 m en el muro oeste, lejos de la línea recta.
        w.fill_box(
            IVec3::new(x0, 1, m(3.0)),
            IVec3::new(x0 + g, m(2.1), m(4.0)),
            Material::Aire,
        );
        // Losa a 3 m con hueco de escalera y la escalera (peldaños de 25 cm).
        w.fill_box(
            IVec3::new(x0, m(3.0), z0),
            IVec3::new(x1, m(3.0) + g, z1),
            Material::Concreto,
        );
        w.fill_box(
            IVec3::new(m(11.0), m(3.0), m(-4.0)),
            IVec3::new(m(12.0), m(3.0) + g, m(2.5)),
            Material::Aire,
        );
        for k in 0..12 {
            let zz = m(-4.0) + k * m(0.5);
            w.fill_box(
                IVec3::new(m(11.0), 1, zz),
                IVec3::new(m(12.0), 1 + (k + 1) * m(0.25), zz + m(0.5)),
                Material::Concreto,
            );
        }
        let mut a = Actores::new();
        let id = a.aparecer(&w, TipoActor::Civil, Vec3::new(0.0, 0.0, -3.0), None, None);
        let meta = Vec3::new(v(7.0), (m(3.0) + g + 1) as f32, v(-3.0));
        a.get_mut(id).unwrap().orden = Orden::Ir(meta);
        correr(&mut a, &mut w, 30.0);
        let p = a.get(id).unwrap().cuerpo.posicion;
        assert!(
            plano(p - meta).length() < v(1.5) && (p.y - meta.y).abs() < v(0.5),
            "no llegó arriba: {p} (meta {meta})"
        );
    }

    #[test]
    fn pandillas_enemigas_se_disparan() {
        let mut w = plano_mundo(60.0);
        let mut a = Actores::new();
        let rojos = a.facciones.crear("rojos", None);
        let azules = a.facciones.crear("azules", None);
        a.facciones.fijar(rojos, azules, Relacion::Hostil);
        for k in 0..3 {
            a.aparecer(
                &w,
                TipoActor::Pandillero,
                Vec3::new(-12.0, 0.0, k as f32 * 2.0),
                None,
                Some(rojos),
            );
            a.aparecer(
                &w,
                TipoActor::Pandillero,
                Vec3::new(12.0, 0.0, k as f32 * 2.0),
                None,
                Some(azules),
            );
        }
        correr(&mut a, &mut w, 30.0);
        assert!(a.contadores.disparos > 10, "{:?}", a.contadores);
        assert!(a.contadores.muertes >= 1, "{:?}", a.contadores);
    }

    #[test]
    fn una_pared_tapa_la_vista() {
        let mut w = plano_mundo(30.0);
        // Pared alta entre los dos.
        w.fill_box(
            IVec3::new(v(2.0) as i32, 1, -v(10.0) as i32),
            IVec3::new(v(2.5) as i32, v(5.0) as i32, v(10.0) as i32),
            Material::Concreto,
        );
        let mut a = Actores::new();
        let p = a.aparecer(&w, TipoActor::Policia, Vec3::new(0.0, 0.0, 0.0), None, None);
        a.get_mut(p).unwrap().orden = Orden::Quieto;
        let z = a.aparecer(&w, TipoActor::Zombie, Vec3::new(6.0, 0.0, 0.0), None, None);
        a.get_mut(z).unwrap().orden = Orden::Quieto;
        let mut e = Estructuras::new();
        for _ in 0..30 {
            a.paso(&mut w, &mut e, 1.0 / 30.0);
        }
        assert_eq!(a.get(p).unwrap().objetivo, None);
        assert_eq!(a.contadores.disparos, 0);
    }

    #[test]
    fn la_explosion_hiere_y_el_jugador_se_gana_enemigos() {
        let w = plano_mundo(20.0);
        let mut a = Actores::new();
        let id = a.aparecer(
            &w,
            TipoActor::Pandillero,
            Vec3::new(0.0, 0.0, 0.0),
            None,
            None,
        );
        a.explosion(
            &Explosion {
                center: Vec3::new(0.0, v(1.0), v(1.0)),
                radius: v(1.0),
                power: 6,
            },
            Some(Blanco::Jugador),
        );
        assert!(a.get(id).unwrap().salud < 100.0);
        assert_eq!(a.facciones.relacion(PANDILLA, JUGADOR), Relacion::Hostil);
    }

    #[test]
    fn malla_cerrada() {
        let m = malla(TipoActor::Policia, [0.1, 0.2, 0.3]);
        assert_eq!(m.positions.len(), m.normals.len());
        assert!(m.indices.iter().all(|&i| (i as usize) < m.positions.len()));
    }
}
