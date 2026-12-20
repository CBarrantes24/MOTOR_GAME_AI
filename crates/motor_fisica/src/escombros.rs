//! Escombros como cuerpos rígidos (Rapier).
//!
//! Cuando una explosión deja una pieza sin apoyo, la pieza se convierte en un
//! cuerpo rígido hecho de vóxeles: cae, gira, choca con el mundo y con otros
//! escombros. Cuando se queda quieta se vuelve a convertir en vóxeles del
//! mundo (en su posición y rotación finales), así se puede volver a romper.
//!
//! El mundo estático se representa con un colisionador de vóxeles por chunk,
//! creado solo cerca de los escombros activos.

use glam::{IVec3, Mat4, Vec3};
use motor_voxel::{CHUNK_SIZE, Debris, Material, VOXEL_SIZE, World};
use rapier3d::prelude::*;
use std::collections::HashMap;

/// Paso fijo de la simulación.
const DT: f32 = 1.0 / 60.0;
/// Segundos máximos de vida antes de asentar a la fuerza.
const VIDA_MAX: f32 = 12.0;
/// Escombros simulados a la vez. Si caen más, los más viejos se asientan ya
/// (lo que quede en el aire baja en vertical hasta apoyarse).
const MAX_VIVOS: usize = 128;
/// Escombros que se pegan al mundo por cuadro, como mucho.
const MAX_ASENTAR: usize = 16;
/// Las velocidades de abajo se ajustaron con vóxeles de 25 cm; esto las
/// mantiene iguales en metros con otro tamaño de vóxel.
const E: f32 = 0.25 / VOXEL_SIZE;

/// Un escombro en movimiento.
pub struct Cuerpo {
    pub id: u64,
    /// Vóxeles en coordenadas locales (relativas a la esquina mínima original).
    pub voxeles: Vec<(IVec3, Material)>,
    handle: RigidBodyHandle,
    edad: f32,
    quieto: f32,
}

/// Algo que pasó durante un paso de la simulación.
#[derive(Debug, Clone)]
pub enum Evento {
    /// El escombro se detuvo y se volvió a pegar al mundo.
    Asentado {
        id: u64,
        chunks: Vec<IVec3>,
        voxeles: usize,
    },
    /// El escombro salió del mapa y se eliminó.
    Perdido { id: u64 },
}

pub struct Escombros {
    fisica: PhysicsWorld,
    estaticos: HashMap<IVec3, ColliderHandle>,
    cuerpos: Vec<Cuerpo>,
    acumulado: f32,
    siguiente_id: u64,
}

impl Default for Escombros {
    fn default() -> Self {
        Self::new()
    }
}

impl Escombros {
    pub fn new() -> Self {
        let mut fisica = PhysicsWorld::new();
        // Unidades en vóxeles: 9,81 m/s² = 39,24 vóxeles/s².
        fisica.gravity = Vector::new(0.0, -motor_voxel::GRAVEDAD / VOXEL_SIZE, 0.0);
        fisica.integration_parameters.dt = DT;
        Self {
            fisica,
            estaticos: HashMap::new(),
            cuerpos: Vec::new(),
            acumulado: 0.0,
            siguiente_id: 1,
        }
    }

    pub fn cuerpos(&self) -> &[Cuerpo] {
        &self.cuerpos
    }

    pub fn activos(&self) -> usize {
        self.cuerpos.len()
    }

    /// Crea (o recrea) el colisionador estático de un chunk.
    fn colisionador_chunk(&mut self, world: &World, key: IVec3) {
        if let Some(h) = self.estaticos.remove(&key) {
            let f = &mut self.fisica;
            f.colliders
                .remove(h, &mut f.islands, &mut f.bodies, &mut f.soft_bodies, true);
        }
        let Some(chunk) = world.chunk(key) else {
            return;
        };
        let base = key * CHUNK_SIZE;
        let mut celdas = Vec::with_capacity(chunk.solid_count() as usize);
        for y in 0..CHUNK_SIZE {
            for z in 0..CHUNK_SIZE {
                for x in 0..CHUNK_SIZE {
                    let l = IVec3::new(x, y, z);
                    if chunk.get(l).is_solid() {
                        celdas.push(base + l);
                    }
                }
            }
        }
        if celdas.is_empty() {
            return;
        }
        let c = ColliderBuilder::voxels(Vector::ONE, &celdas)
            .friction(0.9)
            .build();
        let h = self.fisica.colliders.insert(c);
        self.estaticos.insert(key, h);
    }

    /// Asegura colisionadores estáticos en una caja (en vóxeles).
    fn asegurar_estaticos(&mut self, world: &World, min: IVec3, max: IVec3) {
        let c0 = min.div_euclid(IVec3::splat(CHUNK_SIZE));
        let c1 = max.div_euclid(IVec3::splat(CHUNK_SIZE));
        for cy in c0.y.max(0)..=c1.y {
            for cz in c0.z..=c1.z {
                for cx in c0.x..=c1.x {
                    let k = IVec3::new(cx, cy, cz);
                    if !self.estaticos.contains_key(&k) {
                        self.colisionador_chunk(world, k);
                    }
                }
            }
        }
    }

    /// Avisa que estos chunks del mundo cambiaron (explosión, escombro
    /// asentado): se rehacen sus colisionadores si existían.
    /// Escombros en movimiento.
    pub fn cantidad(&self) -> usize {
        self.cuerpos.len()
    }

    pub fn mundo_cambio(&mut self, world: &World, chunks: &[IVec3]) {
        for k in chunks {
            if self.estaticos.contains_key(k) {
                self.colisionador_chunk(world, *k);
            }
        }
    }

    /// Convierte un escombro en cuerpo rígido. `empuje` es el centro de la
    /// explosión que lo soltó (en vóxeles), para lanzarlo hacia afuera.
    pub fn agregar(&mut self, world: &World, debris: Debris, empuje: Option<Vec3>) -> u64 {
        let margen = IVec3::new(CHUNK_SIZE, 0, CHUNK_SIZE);
        self.asegurar_estaticos(
            world,
            debris.min - margen - IVec3::new(0, debris.min.y, 0),
            debris.max + margen,
        );

        let origen = debris.min;
        let locales: Vec<(IVec3, Material)> = debris
            .voxels
            .iter()
            .map(|(p, m)| (*p - origen, *m))
            .collect();
        let celdas: Vec<IVec3> = locales.iter().map(|(p, _)| *p).collect();
        let volumen = locales.len().max(1) as f32;
        let densidad = locales.iter().map(|(_, m)| m.density()).sum::<f32>() / volumen / 1000.0;

        let mut linvel = Vector::ZERO;
        if let Some(c) = empuje {
            let d = debris.center_of_mass - c;
            let dist = d.length().max(1.0);
            let vol25 = volumen / (E * E * E);
            linvel = d / dist * (40.0 / (1.0 + vol25.sqrt() * 0.05)).min(30.0) * E;
            linvel.y = linvel.y.max(2.0 * E);
        }
        let cuerpo = RigidBodyBuilder::dynamic()
            .translation(origen.as_vec3())
            .linvel(linvel)
            .angvel(Vector::new(0.3, 0.0, -0.2))
            .ccd_enabled(true)
            .build();
        let f = &mut self.fisica;
        let handle = f.bodies.insert(cuerpo);
        // Colisionador en caja (la del contorno del escombro): mucho más barato
        // que uno de vóxeles cuando caen decenas de pedazos a la vez. La
        // densidad se ajusta para que la masa sea la real.
        let mut hi = IVec3::ZERO;
        for c in &celdas {
            hi = hi.max(*c);
        }
        let lado = (hi + IVec3::ONE).as_vec3();
        let caja = lado.x * lado.y * lado.z;
        let col = ColliderBuilder::cuboid(lado.x * 0.5, lado.y * 0.5, lado.z * 0.5)
            .translation(lado * 0.5)
            .density((densidad * volumen / caja).max(0.05))
            .friction(0.8)
            .restitution(0.05)
            .build();
        f.colliders.insert_with_parent(col, handle, &mut f.bodies);

        if self.cuerpos.len() >= MAX_VIVOS {
            let mut edades: Vec<(usize, f32)> = self
                .cuerpos
                .iter()
                .enumerate()
                .filter(|(_, c)| c.edad <= VIDA_MAX)
                .map(|(i, c)| (i, c.edad))
                .collect();
            let sobran = (self.cuerpos.len() + 1).saturating_sub(MAX_VIVOS);
            edades.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (i, _) in edades.into_iter().take(sobran) {
                self.cuerpos[i].edad = VIDA_MAX + 1.0;
            }
        }
        let id = self.siguiente_id;
        self.siguiente_id += 1;
        self.cuerpos.push(Cuerpo {
            id,
            voxeles: locales,
            handle,
            edad: 0.0,
            quieto: 0.0,
        });
        id
    }

    /// Pose del escombro en metros, para dibujarlo (la malla debe estar en
    /// metros y relativa a su esquina mínima).
    pub fn transformacion_metros(&self, id: u64) -> Option<Mat4> {
        let c = self.cuerpos.iter().find(|c| c.id == id)?;
        let b = self.fisica.bodies.get(c.handle)?;
        let p = b.position();
        Some(Mat4::from_rotation_translation(
            p.rotation,
            p.translation * VOXEL_SIZE,
        ))
    }

    /// Avanza la simulación y asienta los escombros que se detuvieron.
    pub fn paso(&mut self, world: &mut World, dt: f32) -> Vec<Evento> {
        let mut eventos = Vec::new();
        if self.cuerpos.is_empty() {
            self.acumulado = 0.0;
            return eventos;
        }
        // Como mucho dos pasos por cuadro: si el cuadro fue lento, la física
        // va un poco más despacio en vez de hundir aún más los FPS.
        self.acumulado = (self.acumulado + dt).min(DT * 2.0);
        while self.acumulado >= DT {
            self.fisica.step();
            self.acumulado -= DT;
            for c in &mut self.cuerpos {
                c.edad += DT;
                if let Some(b) = self.fisica.bodies.get(c.handle) {
                    let lento = b.linvel().length() < 0.6 * E && b.angvel().length() < 0.3;
                    c.quieto = if lento { c.quieto + DT } else { 0.0 };
                }
            }
        }

        let mut cambiados: rustc_hash::FxHashSet<IVec3> = Default::default();
        let mut asentados_cuadro = 0;
        let mut i = 0;
        while i < self.cuerpos.len() {
            let c = &self.cuerpos[i];
            let Some(b) = self.fisica.bodies.get(c.handle) else {
                self.cuerpos.swap_remove(i);
                continue;
            };
            let pose = *b.position();
            let fuera = pose.translation.y < -64.0 * E;
            let listo = b.is_sleeping() || c.quieto > 0.5 || c.edad > VIDA_MAX;
            // Como mucho unos pocos asentamientos por cuadro: el resto espera.
            if !(fuera || listo) || (!fuera && asentados_cuadro >= MAX_ASENTAR) {
                i += 1;
                continue;
            }
            asentados_cuadro += 1;
            let c = self.cuerpos.swap_remove(i);
            let f = &mut self.fisica;
            f.bodies.remove(
                c.handle,
                &mut f.islands,
                &mut f.colliders,
                &mut f.impulse_joints,
                &mut f.multibody_joints,
                &mut f.soft_bodies,
                true,
            );
            if fuera {
                eventos.push(Evento::Perdido { id: c.id });
                continue;
            }
            // Revoxelizar: cada vóxel cae en la celda que contiene su centro.
            let mut sucios = std::collections::BTreeSet::new();
            let mut puestos = 0;
            let mut colocados = Vec::new();
            for (p, m) in &c.voxeles {
                let centro = pose.transform_point(p.as_vec3() + Vec3::splat(0.5));
                let celda = centro.floor().as_ivec3();
                if !world.get(celda).is_solid() {
                    world.set(celda, m.como_escombro());
                    puestos += 1;
                    colocados.push(celda);
                    // Su chunk, y el vecino solo si el vóxel toca el borde.
                    let k = celda.div_euclid(IVec3::splat(CHUNK_SIZE));
                    let l = celda - k * CHUNK_SIZE;
                    sucios.insert(k.to_array());
                    for eje in 0..3 {
                        let mut d = IVec3::ZERO;
                        if l[eje] == 0 {
                            d[eje] = -1;
                        } else if l[eje] == CHUNK_SIZE - 1 {
                            d[eje] = 1;
                        } else {
                            continue;
                        }
                        sucios.insert((k + d).to_array());
                    }
                }
            }
            // Se detuvo apoyado en otro escombro o en una esquina de su caja de
            // choque: lo que quedó sin camino hasta el suelo baja hasta apoyarse.
            for k in world.drop_floating(&colocados) {
                sucios.insert(k.to_array());
            }
            let chunks: Vec<IVec3> = sucios
                .into_iter()
                .map(IVec3::from_array)
                .filter(|k| world.chunk(*k).is_some())
                .collect();
            cambiados.extend(chunks.iter().copied());
            eventos.push(Evento::Asentado {
                id: c.id,
                chunks,
                voxeles: puestos,
            });
        }
        // Colisionadores del mundo: una sola vez por chunk aunque se hayan
        // asentado varios escombros en él.
        let mut cambiados: Vec<IVec3> = cambiados.into_iter().collect();
        cambiados.sort_by_key(|k| (k.y, k.z, k.x));
        self.mundo_cambio(world, &cambiados);
        eventos
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use motor_voxel::Explosion;

    #[test]
    fn escombro_cae_se_asienta_y_vuelve_al_mundo() {
        let mut w = World::new();
        w.fill_box(
            IVec3::new(-10, 0, -10),
            IVec3::new(40, 0, 40),
            Material::RocaBase,
        );
        // Columna con losa: cortar la columna suelta la parte de arriba.
        w.fill_box(
            IVec3::new(10, 1, 10),
            IVec3::new(10, 20, 10),
            Material::Concreto,
        );
        w.fill_box(
            IVec3::new(7, 21, 7),
            IVec3::new(13, 21, 13),
            Material::Concreto,
        );
        let total = w.solid_count();
        let r = w.explode(Explosion {
            center: Vec3::new(10.5, 5.5, 10.5),
            radius: 0.9,
            power: 6,
        });
        assert_eq!(r.debris.len(), 1);
        let n = r.debris[0].voxels.len();

        let mut e = Escombros::new();
        e.mundo_cambio(&w, &r.dirty_chunks);
        e.agregar(&w, r.debris.into_iter().next().unwrap(), None);
        let mut asentado = None;
        for _ in 0..(60 * 15) {
            for ev in e.paso(&mut w, DT) {
                if let Evento::Asentado { voxeles, .. } = ev {
                    asentado = Some(voxeles);
                }
            }
            if asentado.is_some() {
                break;
            }
        }
        let puestos = asentado.expect("el escombro debe asentarse");
        assert!(
            puestos as f32 >= n as f32 * 0.7,
            "conserva la mayoría de vóxeles: {puestos} de {n}"
        );
        assert!(w.solid_count() < total);
        // Ya no flota: no queda nada en la altura de la losa original.
        for x in 7..=13 {
            assert_eq!(w.get(IVec3::new(x, 21, 10)), Material::Aire);
        }
    }
}
