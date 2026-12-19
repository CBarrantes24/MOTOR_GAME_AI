//! Animación esquelética de los personajes.
//!
//! - [`Esqueleto`]: huesos con padre y pivote (en metros, espacio del modelo
//!   en reposo, pies en el origen mirando a +Z). Hoy es el humano de 11
//!   huesos; más adelante el mismo formato sirve para modelos glTF.
//! - [`Pose`]: giro local de cada hueso (ángulos de Euler XYZ, radianes) y un
//!   desplazamiento de la cadera.
//! - Clips procedurales (quieto, caminar, correr, zombie, apuntar, golpe,
//!   herido, caído) que se **mezclan** con pesos que cambian suave: la
//!   locomoción se elige por la velocidad real y la fase avanza con la
//!   distancia recorrida, así los pies no patinan; los brazos tienen su propia
//!   capa para apuntar mientras camina.
//! - [`Animador`]: el estado de animación de un personaje.
//! - [`malla_posada`]: la malla del personaje en la pose actual (piezas
//!   rígidas pegadas a los huesos; se transforma en la CPU, son ~300 vértices).

use glam::{EulerRot, Mat4, Quat, Vec3};
use motor_escena::TipoActor;
use motor_voxel::mesh::ChunkMesh;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Huesos del humano.
pub mod hueso {
    pub const CADERA: usize = 0;
    pub const TORSO: usize = 1;
    pub const CABEZA: usize = 2;
    pub const BRAZO_I: usize = 3;
    pub const ANTEBRAZO_I: usize = 4;
    pub const BRAZO_D: usize = 5;
    pub const ANTEBRAZO_D: usize = 6;
    pub const MUSLO_I: usize = 7;
    pub const PIERNA_I: usize = 8;
    pub const MUSLO_D: usize = 9;
    pub const PIERNA_D: usize = 10;
    pub const CANTIDAD: usize = 11;
}
use hueso::*;

#[derive(Clone, Debug)]
pub struct Hueso {
    pub nombre: &'static str,
    pub padre: Option<usize>,
    /// Punto de giro en reposo (metros, espacio del modelo).
    pub pivote: Vec3,
}

#[derive(Clone, Debug)]
pub struct Esqueleto {
    pub huesos: Vec<Hueso>,
}

impl Esqueleto {
    /// El humano: 1,75 m, cadera a 0,9 m.
    pub fn humano() -> Self {
        let h = |nombre, padre, p: [f32; 3]| Hueso {
            nombre,
            padre,
            pivote: Vec3::from_array(p),
        };
        Esqueleto {
            huesos: vec![
                h("cadera", None, [0.0, 0.9, 0.0]),
                h("torso", Some(CADERA), [0.0, 0.95, 0.0]),
                h("cabeza", Some(TORSO), [0.0, 1.47, 0.0]),
                h("brazo_i", Some(TORSO), [-0.305, 1.42, 0.0]),
                h("antebrazo_i", Some(BRAZO_I), [-0.305, 1.17, 0.0]),
                h("brazo_d", Some(TORSO), [0.305, 1.42, 0.0]),
                h("antebrazo_d", Some(BRAZO_D), [0.305, 1.17, 0.0]),
                h("muslo_i", Some(CADERA), [-0.1, 0.88, 0.0]),
                h("pierna_i", Some(MUSLO_I), [-0.1, 0.46, 0.0]),
                h("muslo_d", Some(CADERA), [0.1, 0.88, 0.0]),
                h("pierna_d", Some(MUSLO_D), [0.1, 0.46, 0.0]),
            ],
        }
    }

    /// Matrices de cada hueso (del reposo a la pose), en espacio del modelo.
    pub fn matrices(&self, pose: &Pose) -> Vec<Mat4> {
        let mut m: Vec<Mat4> = Vec::with_capacity(self.huesos.len());
        for (i, h) in self.huesos.iter().enumerate() {
            let e = pose.giros.get(i).copied().unwrap_or(Vec3::ZERO);
            let local = Mat4::from_translation(h.pivote)
                * Mat4::from_quat(Quat::from_euler(EulerRot::XYZ, e.x, e.y, e.z))
                * Mat4::from_translation(-h.pivote);
            let global = match h.padre {
                Some(p) => m[p] * local,
                None => Mat4::from_translation(pose.cadera) * local,
            };
            m.push(global);
        }
        m
    }
}

/// Giro local de cada hueso (Euler XYZ, radianes) y desplazamiento de la cadera.
///
/// Convención: en huesos que cuelgan (brazos, piernas) un giro X negativo los
/// lleva hacia adelante; en los que suben (torso, cabeza) un giro X positivo
/// los inclina hacia adelante.
#[derive(Clone, Debug, PartialEq)]
pub struct Pose {
    pub giros: [Vec3; CANTIDAD],
    pub cadera: Vec3,
}

impl Default for Pose {
    fn default() -> Self {
        Pose {
            giros: [Vec3::ZERO; CANTIDAD],
            cadera: Vec3::ZERO,
        }
    }
}

impl Pose {
    /// Suma ponderada (los ángulos son chicos: mezclar Euler funciona bien).
    fn sumar(&mut self, otra: &Pose, peso: f32) {
        for (a, b) in self.giros.iter_mut().zip(&otra.giros) {
            *a += *b * peso;
        }
        self.cadera += otra.cadera * peso;
    }

    /// Mezcla hacia `otra` con peso `t` solo en los huesos `cuales`.
    fn hacia(&mut self, otra: &Pose, t: f32, cuales: &[usize]) {
        for &i in cuales {
            self.giros[i] = self.giros[i].lerp(otra.giros[i], t);
        }
    }
}

const BRAZOS: [usize; 4] = [BRAZO_I, ANTEBRAZO_I, BRAZO_D, ANTEBRAZO_D];
const ARRIBA: [usize; 6] = [TORSO, CABEZA, BRAZO_I, ANTEBRAZO_I, BRAZO_D, ANTEBRAZO_D];

// ---------------------------------------------------------------- clips

fn quieto(t: f32, zombie: bool) -> Pose {
    let mut p = Pose::default();
    let r = (t * 1.7).sin();
    p.giros[TORSO].x = 0.02 * r;
    p.giros[CABEZA].x = -0.02 * r;
    p.giros[BRAZO_I] = Vec3::new(0.03 * r, 0.0, -0.08);
    p.giros[BRAZO_D] = Vec3::new(0.03 * r, 0.0, 0.08);
    p.giros[ANTEBRAZO_I].x = -0.15;
    p.giros[ANTEBRAZO_D].x = -0.15;
    if zombie {
        // Balanceo torpe, cabeza caída hacia un lado.
        p.giros[TORSO].x = 0.25 + 0.05 * (t * 0.9).sin();
        p.giros[TORSO].z = 0.08 * (t * 0.7).sin();
        p.giros[CABEZA].z = 0.35;
        p.giros[CABEZA].x = 0.2;
        p.giros[MUSLO_I].x = -0.1;
        p.giros[PIERNA_I].x = 0.2;
    }
    p
}

/// Ciclo de pasos. `fase` en radianes; `a` = 0 caminar, 1 correr.
fn andar(fase: f32, a: f32, zombie: bool) -> Pose {
    let mut p = Pose::default();
    let s = fase.sin();
    let c = fase.cos();
    let lerp = |x: f32, y: f32| x + (y - x) * a;
    let muslo = lerp(0.42, 0.85);
    let rodilla = lerp(0.65, 1.35);
    let brazo = lerp(0.32, 0.75);
    // Pierna izquierda adelante cuando s > 0; la rodilla se dobla al pasar el pie.
    p.giros[MUSLO_I].x = -muslo * s;
    p.giros[MUSLO_D].x = muslo * s;
    p.giros[PIERNA_I].x =
        rodilla * (0.5 - 0.5 * (fase - 0.6).cos()).max(0.0) * c.max(0.0) * 1.6 + lerp(0.05, 0.2);
    p.giros[PIERNA_D].x =
        rodilla * (0.5 - 0.5 * (fase + PI - 0.6).cos()).max(0.0) * (-c).max(0.0) * 1.6
            + lerp(0.05, 0.2);
    // Brazos opuestos a las piernas.
    p.giros[BRAZO_I].x = brazo * s;
    p.giros[BRAZO_D].x = -brazo * s;
    p.giros[BRAZO_I].z = -0.08;
    p.giros[BRAZO_D].z = 0.08;
    p.giros[ANTEBRAZO_I].x = -lerp(0.25, 1.3) + 0.15 * s;
    p.giros[ANTEBRAZO_D].x = -lerp(0.25, 1.3) - 0.15 * s;
    // Torso: se inclina al correr y gira un poco con los pasos; la cadera rebota.
    p.giros[TORSO].x = lerp(0.04, 0.22);
    p.giros[TORSO].y = lerp(0.07, 0.12) * s;
    p.giros[CADERA].y = -lerp(0.06, 0.1) * s;
    p.giros[CABEZA].x = -lerp(0.02, 0.12);
    p.cadera.y = -lerp(0.025, 0.06) * (2.0 * fase).cos().abs() - lerp(0.0, 0.05);
    if zombie {
        // Arrastra una pierna y cojea.
        p.giros[MUSLO_D].x *= 0.45;
        p.giros[PIERNA_D].x *= 0.3;
        p.giros[TORSO].z = 0.12 * s;
        p.giros[TORSO].x += 0.22;
        p.giros[CABEZA].z = 0.3;
        p.cadera.y -= 0.04 * s.max(0.0);
    }
    p
}

/// Brazos estirados de zombie.
fn brazos_zombie(t: f32) -> Pose {
    let mut p = Pose::default();
    p.giros[BRAZO_I] = Vec3::new(-1.35 + 0.08 * (t * 2.1).sin(), 0.1, -0.05);
    p.giros[BRAZO_D] = Vec3::new(-1.45 + 0.08 * (t * 1.7).cos(), -0.1, 0.05);
    p.giros[ANTEBRAZO_I].x = -0.15;
    p.giros[ANTEBRAZO_D].x = -0.25;
    p
}

/// Apuntar el arma al frente con las dos manos.
fn apuntar(fusil: bool) -> Pose {
    let mut p = Pose::default();
    p.giros[BRAZO_D] = Vec3::new(-1.5, 0.0, 0.0);
    p.giros[ANTEBRAZO_D].x = if fusil { -0.15 } else { 0.0 };
    // La mano izquierda va a sostener el arma.
    p.giros[BRAZO_I] = Vec3::new(-1.3, -0.45, -0.25);
    p.giros[ANTEBRAZO_I] = Vec3::new(-0.35, -0.5, 0.0);
    p.giros[TORSO].y = -0.12;
    p.giros[CABEZA].y = 0.12;
    p
}

/// Golpe o mordida (t de 0 a 1 a lo largo del ataque).
fn atacar(t: f32, zombie: bool) -> Pose {
    let mut p = Pose::default();
    let k = (t * PI).sin();
    p.giros[TORSO].x = 0.35 * k;
    p.giros[CABEZA].x = if zombie { 0.4 * k } else { 0.0 };
    if !zombie {
        p.giros[BRAZO_D] = Vec3::new(-1.4 * k, 0.0, 0.0);
        p.giros[ANTEBRAZO_D].x = -0.6 * (1.0 - k);
    }
    p.cadera.z = 0.12 * k;
    p
}

/// Recibir un golpe: el torso y la cabeza se echan atrás.
fn herido(t: f32) -> Pose {
    let mut p = Pose::default();
    let k = (t * PI).sin();
    p.giros[TORSO].x = -0.35 * k;
    p.giros[CABEZA].x = -0.3 * k;
    p.giros[BRAZO_I].z = -0.4 * k;
    p.giros[BRAZO_D].z = 0.4 * k;
    p
}

/// Tendido en el suelo, flojo.
fn caido() -> Pose {
    let mut p = Pose::default();
    p.giros[BRAZO_I] = Vec3::new(-0.4, 0.0, -1.2);
    p.giros[BRAZO_D] = Vec3::new(0.3, 0.0, 1.0);
    p.giros[ANTEBRAZO_I].x = -0.5;
    p.giros[MUSLO_I] = Vec3::new(-0.2, 0.0, -0.15);
    p.giros[MUSLO_D] = Vec3::new(0.1, 0.0, 0.2);
    p.giros[PIERNA_I].x = 0.5;
    p.giros[CABEZA] = Vec3::new(0.2, 0.6, 0.0);
    p
}

// ---------------------------------------------------------------- animador

/// Lo que el animador necesita saber del personaje en cada cuadro.
#[derive(Clone, Copy, Debug)]
pub struct Entrada {
    /// Velocidad horizontal (m/s).
    pub velocidad: f32,
    pub en_suelo: bool,
    pub vivo: bool,
    pub zombie: bool,
    /// Apuntando con un arma de fuego.
    pub apuntando: bool,
    pub fusil: bool,
}

/// Estado de animación de un personaje.
#[derive(Clone, Debug, Default)]
pub struct Animador {
    pub tiempo: f32,
    /// Fase del ciclo de pasos (radianes).
    pub fase: f32,
    /// Pesos que se mueven suave hacia su objetivo.
    pub andar: f32,
    pub correr: f32,
    pub apuntar: f32,
    /// Ataque en curso (segundos que le quedan) y duración.
    pub ataque: f32,
    ataque_dur: f32,
    /// Retroceso del disparo (segundos que le quedan).
    pub retroceso: f32,
    /// Golpe recibido (segundos que le quedan).
    pub golpe: f32,
    /// 0 = de pie, 1 = en el suelo.
    pub caida: f32,
    /// Se está levantando (zombie nuevo).
    pub levantando: bool,
}

const ATAQUE: f32 = 0.35;
const GOLPE: f32 = 0.3;

fn suave(actual: &mut f32, objetivo: f32, dt: f32, rapidez: f32) {
    *actual += (objetivo - *actual) * (rapidez * dt).min(1.0);
}

fn paso_suave(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Animador {
    pub fn atacar(&mut self) {
        self.ataque = ATAQUE;
        self.ataque_dur = ATAQUE;
    }
    pub fn disparar(&mut self) {
        self.retroceso = 0.12;
    }
    pub fn golpeado(&mut self) {
        self.golpe = GOLPE;
    }
    /// Un muerto que se levanta (como zombie).
    pub fn levantarse(&mut self) {
        self.levantando = true;
    }

    pub fn actualizar(&mut self, e: Entrada, dt: f32) {
        self.tiempo += dt;
        self.ataque = (self.ataque - dt).max(0.0);
        self.retroceso = (self.retroceso - dt).max(0.0);
        self.golpe = (self.golpe - dt).max(0.0);
        if !e.vivo {
            // Cae acelerando, como un cuerpo que se desploma.
            self.caida = (self.caida + dt * (1.0 + 5.0 * self.caida)).min(1.0);
            self.levantando = false;
            return;
        }
        if self.caida > 0.0 {
            let rapidez = if self.levantando { 0.7 } else { 3.0 };
            self.caida = (self.caida - dt * rapidez).max(0.0);
            if self.caida == 0.0 {
                self.levantando = false;
            }
        }
        let v = if e.en_suelo { e.velocidad } else { 0.0 };
        let (andar, correr) = if e.zombie {
            (paso_suave(0.05, 0.6, v), paso_suave(2.0, 3.5, v))
        } else {
            (paso_suave(0.1, 0.9, v), paso_suave(2.8, 5.0, v))
        };
        suave(&mut self.andar, andar, dt, 8.0);
        suave(&mut self.correr, correr, dt, 6.0);
        suave(
            &mut self.apuntar,
            if e.apuntando { 1.0 } else { 0.0 },
            dt,
            10.0,
        );
        // La fase avanza con la distancia: un ciclo (dos pasos) mide más al correr.
        let zancada = 1.35 + (2.6 - 1.35) * self.correr;
        self.fase = (self.fase + TAU * v * dt / zancada).rem_euclid(TAU);
    }

    /// La pose de este cuadro.
    pub fn pose(&self, e: Entrada) -> Pose {
        let mut p = quieto(self.tiempo, e.zombie);
        let w = self.andar.clamp(0.0, 1.0);
        if w > 0.0 {
            let mut p2 = Pose::default();
            p2.sumar(&p, 1.0 - w);
            p2.sumar(&andar(self.fase, self.correr.clamp(0.0, 1.0), e.zombie), w);
            p = p2;
        }
        if e.zombie {
            p.hacia(&brazos_zombie(self.tiempo), 1.0, &BRAZOS);
        } else if self.apuntar > 0.01 {
            let mut a = apuntar(e.fusil);
            // Retroceso: el arma sube un instante.
            let r = self.retroceso / 0.12;
            a.giros[BRAZO_D].x += 0.25 * r;
            a.giros[ANTEBRAZO_D].x -= 0.2 * r;
            let t = self.apuntar.clamp(0.0, 1.0);
            p.hacia(&a, t, &BRAZOS);
            p.giros[TORSO].y += a.giros[TORSO].y * t;
            p.giros[CABEZA].y += a.giros[CABEZA].y * t;
        }
        if self.ataque > 0.0 && self.ataque_dur > 0.0 {
            let t = 1.0 - self.ataque / self.ataque_dur;
            p.sumar(&atacar(t, e.zombie), 1.0);
        }
        if self.golpe > 0.0 {
            p.sumar(&herido(1.0 - self.golpe / GOLPE), 1.0);
        }
        if self.caida > 0.0 {
            let c = self.caida.clamp(0.0, 1.0);
            p.hacia(&caido(), c, &(0..CANTIDAD).collect::<Vec<_>>());
            p.cadera *= 1.0 - c;
        }
        let _ = ARRIBA;
        p
    }

    /// Giro del cuerpo entero al caer (alrededor de los pies): hacia adelante,
    /// con un poco de alzada al final para que quede sobre el piso.
    pub fn transformacion_caida(&self) -> Mat4 {
        if self.caida <= 0.0 {
            return Mat4::IDENTITY;
        }
        let c = self.caida.clamp(0.0, 1.0);
        let k = c * c * (3.0 - 2.0 * c);
        Mat4::from_translation(Vec3::new(0.0, 0.14 * k, 0.0)) * Mat4::from_rotation_x(FRAC_PI_2 * k)
    }
}

// ---------------------------------------------------------------- mallas

/// Caras de un cubo unitario: normal y 4 esquinas (antihorario visto desde fuera).
const CARAS: [([f32; 3], [[f32; 3]; 4]); 6] = [
    (
        [1., 0., 0.],
        [[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]],
    ),
    (
        [-1., 0., 0.],
        [[0., 0., 1.], [0., 1., 1.], [0., 1., 0.], [0., 0., 0.]],
    ),
    (
        [0., 1., 0.],
        [[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]],
    ),
    (
        [0., -1., 0.],
        [[0., 0., 1.], [0., 0., 0.], [1., 0., 0.], [1., 0., 1.]],
    ),
    (
        [0., 0., 1.],
        [[1., 0., 1.], [1., 1., 1.], [0., 1., 1.], [0., 0., 1.]],
    ),
    (
        [0., 0., -1.],
        [[0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 0., 0.]],
    ),
];

/// Una pieza rígida del cuerpo: caja en reposo pegada a un hueso.
#[derive(Clone, Copy, Debug)]
struct Pieza {
    hueso: usize,
    min: [f32; 3],
    max: [f32; 3],
    color: [f32; 3],
}

/// Piezas del cuerpo de un tipo de personaje (en reposo).
fn piezas(tipo: TipoActor, ropa: [f32; 3]) -> Vec<Pieza> {
    let zombie = tipo == TipoActor::Zombie;
    let piel = if zombie {
        [0.42, 0.55, 0.36]
    } else {
        [0.78, 0.58, 0.45]
    };
    let pantalon = if zombie {
        [0.25, 0.24, 0.2]
    } else {
        [0.14, 0.16, 0.24]
    };
    let ropa = if zombie {
        [ropa[0] * 0.6, ropa[1] * 0.6, ropa[2] * 0.6]
    } else {
        ropa
    };
    let zapato = [0.1, 0.08, 0.07];
    let p = |hueso, min, max, color| Pieza {
        hueso,
        min,
        max,
        color,
    };
    let mut v = vec![
        p(CADERA, [-0.19, 0.8, -0.12], [0.19, 0.96, 0.12], pantalon),
        p(TORSO, [-0.24, 0.96, -0.13], [0.24, 1.45, 0.13], ropa),
        p(CABEZA, [-0.03, 1.44, -0.03], [0.03, 1.49, 0.03], piel),
        p(CABEZA, [-0.12, 1.49, -0.12], [0.12, 1.75, 0.12], piel),
        // Brazos: manga, antebrazo y mano.
        p(BRAZO_I, [-0.36, 1.17, -0.07], [-0.25, 1.45, 0.07], ropa),
        p(
            ANTEBRAZO_I,
            [-0.355, 0.97, -0.06],
            [-0.255, 1.17, 0.06],
            if zombie { piel } else { ropa },
        ),
        p(
            ANTEBRAZO_I,
            [-0.35, 0.88, -0.055],
            [-0.26, 0.97, 0.055],
            piel,
        ),
        p(BRAZO_D, [0.25, 1.17, -0.07], [0.36, 1.45, 0.07], ropa),
        p(
            ANTEBRAZO_D,
            [0.255, 0.97, -0.06],
            [0.355, 1.17, 0.06],
            if zombie { piel } else { ropa },
        ),
        p(ANTEBRAZO_D, [0.26, 0.88, -0.055], [0.35, 0.97, 0.055], piel),
        // Piernas: muslo, pantorrilla y zapato.
        p(MUSLO_I, [-0.18, 0.46, -0.09], [-0.02, 0.88, 0.09], pantalon),
        p(
            PIERNA_I,
            [-0.17, 0.07, -0.08],
            [-0.03, 0.46, 0.08],
            pantalon,
        ),
        p(PIERNA_I, [-0.175, 0.0, -0.09], [-0.025, 0.08, 0.17], zapato),
        p(MUSLO_D, [0.02, 0.46, -0.09], [0.18, 0.88, 0.09], pantalon),
        p(PIERNA_D, [0.03, 0.07, -0.08], [0.17, 0.46, 0.08], pantalon),
        p(PIERNA_D, [0.025, 0.0, -0.09], [0.175, 0.08, 0.17], zapato),
    ];
    if !zombie {
        // Ojos (para que se note hacia dónde mira).
        let ojo = [0.08, 0.06, 0.05];
        v.push(p(CABEZA, [-0.08, 1.62, 0.115], [-0.03, 1.66, 0.125], ojo));
        v.push(p(CABEZA, [0.03, 1.62, 0.115], [0.08, 1.66, 0.125], ojo));
    } else {
        let ojo = [0.75, 0.1, 0.05];
        v.push(p(CABEZA, [-0.08, 1.62, 0.115], [-0.03, 1.66, 0.125], ojo));
        v.push(p(CABEZA, [0.03, 1.62, 0.115], [0.08, 1.66, 0.125], ojo));
    }
    let negro = [0.08, 0.08, 0.08];
    match tipo {
        // El arma va en la mano derecha, apuntando al frente cuando el brazo se levanta
        // (en reposo, la mano cuelga y el arma mira hacia abajo).
        TipoActor::Pandillero => {
            v.push(p(
                ANTEBRAZO_D,
                [0.275, 0.68, -0.03],
                [0.335, 0.9, 0.03],
                negro,
            ));
            v.push(p(ANTEBRAZO_D, [0.28, 0.86, 0.03], [0.33, 0.93, 0.1], negro));
        }
        TipoActor::Policia => {
            v.push(p(
                ANTEBRAZO_D,
                [0.27, 0.35, -0.035],
                [0.34, 0.92, 0.035],
                negro,
            ));
            v.push(p(
                ANTEBRAZO_D,
                [0.28, 0.8, 0.035],
                [0.33, 0.88, 0.12],
                negro,
            ));
            v.push(p(CABEZA, [-0.14, 1.72, -0.16], [0.14, 1.8, 0.16], ropa));
        }
        _ => {}
    }
    v
}

/// Cantidad de vértices de la malla de un tipo (no cambia con la pose).
pub fn vertices_de(tipo: TipoActor) -> usize {
    piezas(tipo, [0.0; 3]).len() * 24
}

/// Malla del personaje en la pose dada (metros, pies en el origen, mirando a +Z).
pub fn malla_posada(
    esqueleto: &Esqueleto,
    tipo: TipoActor,
    ropa: [f32; 3],
    pose: &Pose,
) -> ChunkMesh {
    let mats = esqueleto.matrices(pose);
    let mut m = ChunkMesh::default();
    for pz in piezas(tipo, ropa) {
        let t = mats[pz.hueso];
        let (a, b) = (Vec3::from_array(pz.min), Vec3::from_array(pz.max));
        for (n, esquinas) in CARAS {
            let base = m.positions.len() as u32;
            let nn = t.transform_vector3(Vec3::from_array(n)).normalize_or_zero();
            for e in esquinas {
                let p = a + (b - a) * Vec3::from_array(e);
                m.positions.push(t.transform_point3(p).to_array());
                m.normals.push(nn.to_array());
                m.colors.push(pz.color);
            }
            m.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entrada(v: f32) -> Entrada {
        Entrada {
            velocidad: v,
            en_suelo: true,
            vivo: true,
            zombie: false,
            apuntando: false,
            fusil: false,
        }
    }

    #[test]
    fn la_pose_en_reposo_no_mueve_nada() {
        let e = Esqueleto::humano();
        let m = e.matrices(&Pose::default());
        assert!(m.iter().all(|x| x.abs_diff_eq(Mat4::IDENTITY, 1e-6)));
    }

    #[test]
    fn al_caminar_las_piernas_se_alternan_y_la_fase_sigue_la_distancia() {
        let mut a = Animador::default();
        for _ in 0..60 {
            a.actualizar(entrada(1.5), 1.0 / 30.0);
        }
        assert!(a.andar > 0.9 && a.correr < 0.1);
        let p = a.pose(entrada(1.5));
        // Muslos en sentidos opuestos.
        assert!(p.giros[MUSLO_I].x * p.giros[MUSLO_D].x <= 0.0);
        // En 2 s a 1,5 m/s recorre 3 m: algo más de dos ciclos de 1,35 m.
        let mut b = Animador {
            andar: 1.0,
            ..Default::default()
        };
        let mut vueltas = 0.0;
        for _ in 0..60 {
            let antes = b.fase;
            b.actualizar(entrada(1.5), 1.0 / 30.0);
            vueltas += (b.fase - antes).rem_euclid(TAU) / TAU;
        }
        assert!((vueltas - 3.0 / 1.35).abs() < 0.05, "{vueltas}");
    }

    #[test]
    fn al_morir_cae_y_queda_en_el_suelo() {
        let mut a = Animador::default();
        let mut e = entrada(0.0);
        e.vivo = false;
        for _ in 0..30 {
            a.actualizar(e, 1.0 / 30.0);
        }
        assert_eq!(a.caida, 1.0);
        let t = a.transformacion_caida();
        // La cabeza (1,7 m) termina cerca del piso, adelante.
        let cabeza = t.transform_point3(Vec3::new(0.0, 1.7, 0.0));
        assert!(cabeza.y < 0.3 && cabeza.z > 1.5, "{cabeza}");
    }

    #[test]
    fn la_malla_no_cambia_de_tamano_con_la_pose() {
        let e = Esqueleto::humano();
        let mut a = Animador::default();
        let m0 = malla_posada(&e, TipoActor::Policia, [0.1; 3], &Pose::default());
        for _ in 0..20 {
            a.actualizar(entrada(5.0), 1.0 / 30.0);
        }
        let m1 = malla_posada(&e, TipoActor::Policia, [0.1; 3], &a.pose(entrada(5.0)));
        assert_eq!(m0.positions.len(), m1.positions.len());
        assert_eq!(m0.positions.len(), vertices_de(TipoActor::Policia));
        assert!(m1.positions.iter().all(|p| p.iter().all(|c| c.is_finite())));
    }
}
