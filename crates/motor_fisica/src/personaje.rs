use glam::{IVec3, Vec2, Vec3};
use motor_voxel::{VOXEL_SIZE, World};

/// Lo que el jugador (o la IA de un NPC) quiere hacer en este paso.
#[derive(Clone, Copy, Debug, Default)]
pub struct Intencion {
    /// Dirección deseada en el plano XZ (no hace falta normalizarla).
    pub mover: Vec2,
    pub saltar: bool,
    pub correr: bool,
}

/// Personaje con caja de colisión alineada a los ejes.
///
/// `posicion` es el centro de los pies, en vóxeles (las medidas se definen
/// en metros y se pasan a vóxeles según [`VOXEL_SIZE`]). Con los valores por
/// defecto mide 0,6 m de ancho y 1,8 m de alto: cabe por una puerta de
/// 1 m x 2 m y sube escalones de hasta 0,5 m sin saltar.
#[derive(Clone, Debug)]
pub struct Personaje {
    pub posicion: Vec3,
    pub velocidad: Vec3,
    pub medio_ancho: f32,
    pub alto: f32,
    pub en_suelo: bool,
    /// Altura máxima que sube caminando (vóxeles).
    pub escalon: f32,
    pub vel_caminar: f32,
    pub vel_correr: f32,
    pub gravedad: f32,
    pub vel_salto: f32,
}

const EPS: f32 = 1e-3;
/// Paso máximo por subpaso (vóxeles): menos de uno, para no atravesar una
/// pared de un vóxel de grosor a alta velocidad.
const SUBPASO: f32 = 0.9;

impl Personaje {
    pub fn new(posicion: Vec3) -> Self {
        let v = 1.0 / VOXEL_SIZE; // vóxeles por metro
        let gravedad = motor_voxel::GRAVEDAD * v; // 9,81 m/s², como en la Tierra
        Self {
            posicion,
            velocidad: Vec3::ZERO,
            medio_ancho: 0.3 * v,
            alto: 1.8 * v,
            en_suelo: false,
            escalon: 0.5 * v,
            vel_caminar: 4.5 * v,
            vel_correr: 8.5 * v,
            gravedad,
            vel_salto: (2.0 * gravedad * 1.15 * v).sqrt(), // ~1,15 m de salto
        }
    }

    /// Altura de los ojos sobre los pies (vóxeles).
    pub fn ojos(&self) -> Vec3 {
        self.posicion + Vec3::new(0.0, self.alto - 0.15 / VOXEL_SIZE, 0.0)
    }

    fn choca(&self, world: &World, pos: Vec3) -> bool {
        let min = pos - Vec3::new(self.medio_ancho - EPS, -EPS, self.medio_ancho - EPS);
        let max = pos
            + Vec3::new(
                self.medio_ancho - EPS,
                self.alto - EPS,
                self.medio_ancho - EPS,
            );
        world.any_solid(min.floor().as_ivec3(), max.floor().as_ivec3())
    }

    /// Caja de vóxeles que ocupa el cuerpo en `pos`.
    fn caja(&self, pos: Vec3) -> (IVec3, IVec3) {
        let min = pos - Vec3::new(self.medio_ancho - EPS, -EPS, self.medio_ancho - EPS);
        let max = pos
            + Vec3::new(
                self.medio_ancho - EPS,
                self.alto - EPS,
                self.medio_ancho - EPS,
            );
        (min.floor().as_ivec3(), max.floor().as_ivec3())
    }

    /// Como [`Self::choca`] para un movimiento en un solo eje desde una
    /// posición libre: solo revisa la franja de vóxeles nuevos que entra la
    /// caja (mucho menos que la caja entera).
    fn choca_eje(&self, world: &World, desde: Vec3, hasta: Vec3, eje: usize) -> bool {
        let (a0, a1) = self.caja(desde);
        let (mut b0, mut b1) = self.caja(hasta);
        if hasta[eje] > desde[eje] {
            if b1[eje] <= a1[eje] {
                return false;
            }
            b0[eje] = a1[eje] + 1;
        } else {
            if b0[eje] >= a0[eje] {
                return false;
            }
            b1[eje] = a0[eje] - 1;
        }
        world.any_solid(b0, b1)
    }

    /// ¿Está metido dentro de algo sólido? (por ejemplo, tras una explosión
    /// que dejó caer un escombro encima).
    pub fn atascado(&self, world: &World) -> bool {
        self.choca(world, self.posicion)
    }

    /// Avanza la simulación `dt` segundos.
    pub fn paso(&mut self, world: &World, intencion: Intencion, dt: f32) {
        // Velocidad horizontal: respuesta rápida en el suelo, menos control en el aire.
        let dir = intencion.mover.normalize_or_zero();
        let vmax = if intencion.correr {
            self.vel_correr
        } else {
            self.vel_caminar
        };
        let objetivo = dir * vmax;
        let control = if self.en_suelo { 14.0 } else { 3.0 };
        let k = (control * dt).min(1.0);
        self.velocidad.x += (objetivo.x - self.velocidad.x) * k;
        self.velocidad.z += (objetivo.y - self.velocidad.z) * k;

        if intencion.saltar && self.en_suelo {
            self.velocidad.y = self.vel_salto;
            self.en_suelo = false;
        }
        self.velocidad.y -= self.gravedad * dt;
        self.velocidad.y = self.velocidad.y.max(-50.0 / VOXEL_SIZE);

        if self.atascado(world) {
            // Empujar hacia arriba hasta salir.
            self.posicion.y = self.posicion.y.floor() + 1.0;
            return;
        }

        let desplazamiento = self.velocidad * dt;
        let n = (desplazamiento.abs().max_element() / SUBPASO)
            .ceil()
            .max(1.0) as i32;
        let d = desplazamiento / n as f32;
        let mut en_suelo = false;
        for _ in 0..n {
            self.mover_horizontal(world, Vec3::new(d.x, 0.0, 0.0));
            self.mover_horizontal(world, Vec3::new(0.0, 0.0, d.z));
            let p = self.posicion + Vec3::new(0.0, d.y, 0.0);
            if self.choca_eje(world, self.posicion, p, 1) {
                if d.y < 0.0 {
                    // Aterrizar justo encima del vóxel.
                    let suelo = (p.y + EPS).floor() + 1.0;
                    let apoyado = Vec3::new(p.x, suelo.min(self.posicion.y), p.z);
                    if !self.choca(world, apoyado) {
                        self.posicion = apoyado;
                    }
                    en_suelo = true;
                }
                self.velocidad.y = 0.0;
            } else {
                self.posicion = p;
            }
        }
        // Seguir pegado al suelo al bajar escalones o rampas suaves.
        if !en_suelo && self.en_suelo && self.velocidad.y <= 0.0 {
            for bajar in 1..=self.escalon as i32 {
                let p = self.posicion - Vec3::new(0.0, bajar as f32, 0.0);
                if self.choca(world, p) {
                    self.posicion.y = (p.y + EPS).floor() + 1.0;
                    en_suelo = true;
                    break;
                }
            }
        }
        self.en_suelo = en_suelo;
    }

    fn mover_horizontal(&mut self, world: &World, d: Vec3) {
        if d == Vec3::ZERO {
            return;
        }
        let p = self.posicion + d;
        let eje = if d.x != 0.0 { 0 } else { 2 };
        if !self.choca_eje(world, self.posicion, p, eje) {
            self.posicion = p;
            return;
        }
        // Escalón: si está en el suelo, probar subir hasta `escalon` vóxeles.
        if self.en_suelo {
            for subir in 1..=self.escalon as i32 {
                let arriba = Vec3::new(p.x, (self.posicion.y + EPS).floor() + subir as f32, p.z);
                if !self.choca(world, arriba)
                    && !self.choca(world, Vec3::new(self.posicion.x, arriba.y, self.posicion.z))
                {
                    self.posicion = arriba;
                    return;
                }
            }
        }
        // Pared: detenerse en ese eje.
        if d.x != 0.0 {
            self.velocidad.x = 0.0;
        }
        if d.z != 0.0 {
            self.velocidad.z = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::IVec3;
    use motor_voxel::Material;

    fn piso() -> World {
        let mut w = World::new();
        w.fill_box(
            IVec3::new(-20 * E, 0, -20 * E),
            IVec3::new(60 * E, 0, 60 * E),
            Material::RocaBase,
        );
        w
    }

    /// Vóxeles por cada 25 cm (las pruebas se escribieron con vóxeles de 25 cm).
    const E: i32 = (0.25 / VOXEL_SIZE) as i32;
    const EF: f32 = E as f32;

    fn simular(p: &mut Personaje, w: &World, i: Intencion, segundos: f32) {
        let dt = 1.0 / 120.0;
        for _ in 0..(segundos / dt) as i32 {
            p.paso(w, i, dt);
        }
    }

    #[test]
    fn cae_y_queda_en_el_suelo() {
        let w = piso();
        let mut p = Personaje::new(Vec3::new(5.0 * EF, 20.0 * EF, 5.0 * EF));
        simular(&mut p, &w, Intencion::default(), 2.0);
        assert!(p.en_suelo);
        assert!((p.posicion.y - 1.0).abs() < 0.01, "y = {}", p.posicion.y);
    }

    #[test]
    fn pared_lo_detiene() {
        let mut w = piso();
        w.fill_box(
            IVec3::new(10 * E, 1, -10 * E),
            IVec3::new(10 * E, 12 * E, 20 * E),
            Material::Ladrillo,
        );
        let mut p = Personaje::new(Vec3::new(5.0 * EF, 1.0, 5.0 * EF));
        simular(
            &mut p,
            &w,
            Intencion {
                mover: Vec2::X,
                ..Default::default()
            },
            2.0,
        );
        assert!(
            p.posicion.x <= 10.0 * EF - p.medio_ancho + 0.01,
            "x = {}",
            p.posicion.x
        );
    }

    #[test]
    fn sube_escalones_pero_no_muros() {
        let mut w = piso();
        // Escalera: cada escalón 2 vóxeles (0,5 m).
        for i in 0..4 {
            w.fill_box(
                IVec3::new((10 + i * 3) * E, 1, -5 * E),
                IVec3::new(40 * E, (2 + i * 2) * E, 15 * E),
                Material::Concreto,
            );
        }
        let mut p = Personaje::new(Vec3::new(5.0 * EF, 1.0, 5.0 * EF));
        simular(
            &mut p,
            &w,
            Intencion {
                mover: Vec2::X,
                ..Default::default()
            },
            1.2,
        );
        assert!(
            p.posicion.y >= 8.0 * EF + 1.0 - 0.01,
            "subió la escalera: y = {}",
            p.posicion.y
        );

        let mut w = piso();
        w.fill_box(
            IVec3::new(10 * E, 1, -5 * E),
            IVec3::new(12 * E, 3 * E, 15 * E),
            Material::Concreto,
        ); // 3 vóxeles
        let mut p = Personaje::new(Vec3::new(5.0 * EF, 1.0, 5.0 * EF));
        simular(
            &mut p,
            &w,
            Intencion {
                mover: Vec2::X,
                ..Default::default()
            },
            2.0,
        );
        assert!(
            p.posicion.x < 10.0 * EF,
            "un muro de 0,75 m no se sube caminando"
        );
    }

    #[test]
    fn salta_a_una_cornisa_de_un_metro() {
        let mut w = piso();
        w.fill_box(
            IVec3::new(10 * E, 1, -5 * E),
            IVec3::new(20 * E, 4 * E, 15 * E),
            Material::Concreto,
        );
        let mut p = Personaje::new(Vec3::new(5.0 * EF, 1.0, 5.0 * EF));
        simular(&mut p, &w, Intencion::default(), 0.5);
        simular(
            &mut p,
            &w,
            Intencion {
                mover: Vec2::X,
                saltar: true,
                correr: false,
            },
            1.5,
        );
        assert!(
            p.posicion.y >= 4.0 * EF + 1.0 - 0.01 && p.posicion.x > 11.0 * EF,
            "pos = {}",
            p.posicion
        );
    }

    #[test]
    fn entra_por_la_puerta() {
        let mut w = piso();
        // Muro con una puerta de 4 x 8 vóxeles (1 m x 2 m) en z 3..6.
        w.fill_box(
            IVec3::new(10 * E, 1, -10 * E),
            IVec3::new(10 * E, 12 * E, 20 * E),
            Material::Ladrillo,
        );
        w.fill_box(
            IVec3::new(10 * E, 1, 3 * E),
            IVec3::new(10 * E, 8 * E, 6 * E + E - 1),
            Material::Aire,
        );
        let mut p = Personaje::new(Vec3::new(5.0 * EF, 1.0, 5.0 * EF));
        simular(
            &mut p,
            &w,
            Intencion {
                mover: Vec2::X,
                ..Default::default()
            },
            2.0,
        );
        assert!(
            p.posicion.x > 12.0 * EF,
            "pasó la puerta: x = {}",
            p.posicion.x
        );
    }
}
