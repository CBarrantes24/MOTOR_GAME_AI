use crate::{CHUNK_SIZE, Chunk, Material, VOXEL_SIZE};
use glam::{IVec3, Vec3};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

/// Vecinos por cara (6-conectividad).
pub(crate) const NEIGHBORS: [IVec3; 6] = [
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::Z,
    IVec3::NEG_Z,
];

/// Mundo de vóxeles dividido en chunks de 32³. Los chunks vacíos no ocupan memoria.
#[derive(Default, Clone)]
pub struct World {
    chunks: FxHashMap<IVec3, Chunk>,
    /// Límite de vóxeles que recorre la comprobación de integridad desde cada
    /// punto. Si una pieza es más grande que esto se asume apoyada (evita
    /// recorrer la ciudad entera tras cada disparo).
    pub support_search_limit: usize,
}

/// Una explosión o impacto: esfera de destrucción.
#[derive(Clone, Copy, Debug)]
pub struct Explosion {
    /// Centro en coordenadas de vóxel (puede tener decimales).
    pub center: Vec3,
    /// Radio en vóxeles.
    pub radius: f32,
    /// Potencia: rompe materiales con dureza menor o igual.
    pub power: u8,
}

/// Pieza que quedó sin apoyo y se separa del mundo como cuerpo rígido.
#[derive(Clone, Debug, Serialize)]
pub struct Debris {
    pub voxels: Vec<(IVec3, Material)>,
    /// Masa en kg.
    pub mass_kg: f32,
    /// Centro de masa en coordenadas de vóxel.
    pub center_of_mass: Vec3,
    pub min: IVec3,
    pub max: IVec3,
}

/// Resultado de aplicar una explosión.
#[derive(Clone, Debug, Default)]
pub struct ExplosionResult {
    /// Vóxeles pulverizados por la explosión.
    pub destroyed: Vec<(IVec3, Material)>,
    /// Piezas que perdieron apoyo (ya fueron retiradas del mundo).
    pub debris: Vec<Debris>,
    /// Chunks modificados, para volver a mallarlos.
    pub dirty_chunks: Vec<IVec3>,
}

#[inline]
fn split(p: IVec3) -> (IVec3, IVec3) {
    let c = p.div_euclid(IVec3::splat(CHUNK_SIZE));
    (c, p - c * CHUNK_SIZE)
}

impl World {
    pub fn new() -> Self {
        Self {
            chunks: FxHashMap::default(),
            support_search_limit: 2_000_000,
        }
    }

    #[inline]
    pub fn get(&self, p: IVec3) -> Material {
        let (c, l) = split(p);
        self.chunks.get(&c).map_or(Material::Aire, |ch| ch.get(l))
    }

    /// ¿Hay algún vóxel sólido en la caja [min, max] (inclusive)? Recorre chunk
    /// a chunk y salta los vacíos: es lo que más usa la física de personajes.
    pub fn any_solid(&self, min: IVec3, max: IVec3) -> bool {
        let (c0, _) = split(min);
        let (c1, _) = split(max);
        for cy in c0.y..=c1.y {
            for cz in c0.z..=c1.z {
                for cx in c0.x..=c1.x {
                    let c = IVec3::new(cx, cy, cz);
                    let Some(ch) = self.chunks.get(&c) else {
                        continue;
                    };
                    if ch.is_empty() {
                        continue;
                    }
                    let base = c * CHUNK_SIZE;
                    let lo = (min - base).max(IVec3::ZERO);
                    let hi = (max - base).min(IVec3::splat(CHUNK_SIZE - 1));
                    if ch.solid_count() as usize == crate::chunk::CHUNK_VOLUME {
                        return true;
                    }
                    for y in lo.y..=hi.y {
                        for z in lo.z..=hi.z {
                            for x in lo.x..=hi.x {
                                if ch.get(IVec3::new(x, y, z)).is_solid() {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
        }
        false
    }

    /// Escribe un vóxel y devuelve el material anterior.
    pub fn set(&mut self, p: IVec3, m: Material) -> Material {
        let (c, l) = split(p);
        if m.is_solid() {
            self.chunks.entry(c).or_default().set(l, m)
        } else if let Some(ch) = self.chunks.get_mut(&c) {
            let old = ch.set(l, m);
            if ch.is_empty() {
                self.chunks.remove(&c);
            }
            old
        } else {
            Material::Aire
        }
    }

    /// Rellena la caja [min, max] (inclusive) con un material. Recorre chunk a
    /// chunk, así rellenar terreno grande es rápido.
    pub fn fill_box(&mut self, min: IVec3, max: IVec3, m: Material) {
        let (lo, hi) = (min.min(max), min.max(max));
        let (c0, _) = split(lo);
        let (c1, _) = split(hi);
        for cy in c0.y..=c1.y {
            for cz in c0.z..=c1.z {
                for cx in c0.x..=c1.x {
                    let key = IVec3::new(cx, cy, cz);
                    let base = key * CHUNK_SIZE;
                    let l = (lo - base).max(IVec3::ZERO);
                    let h = (hi - base).min(IVec3::splat(CHUNK_SIZE - 1));
                    if m.is_solid() {
                        self.chunks.entry(key).or_default().fill_local(l, h, m);
                    } else if let Some(ch) = self.chunks.get_mut(&key) {
                        ch.fill_local(l, h, m);
                        if ch.is_empty() {
                            self.chunks.remove(&key);
                        }
                    }
                }
            }
        }
    }

    /// Copia este mundo en `dst` con cada vóxel convertido en un cubo de
    /// `factor`³ vóxeles (para pasar escenas diseñadas en una cuadrícula más
    /// gruesa a la resolución del motor). `factor` debe ser 1, 2 o 4.
    pub fn upsample_into(&self, dst: &mut World, factor: i32) {
        assert!(matches!(factor, 1 | 2 | 4));
        let sub = CHUNK_SIZE / factor;
        for (key, src) in &self.chunks {
            for o in 0..factor * factor * factor {
                let off = IVec3::new(o % factor, (o / factor) % factor, o / (factor * factor));
                let dkey = *key * factor + off;
                let mut out = dst.chunks.remove(&dkey).unwrap_or_default();
                // Recorre solo los vóxeles de origen (sub³) y rellena cubos.
                for y in 0..sub {
                    for z in 0..sub {
                        for x in 0..sub {
                            let l = IVec3::new(x, y, z);
                            let m = src.get(off * sub + l);
                            if m.is_solid() {
                                out.fill_local(
                                    l * factor,
                                    l * factor + IVec3::splat(factor - 1),
                                    m,
                                );
                            }
                        }
                    }
                }
                dst.put_chunk(dkey, Some(out));
            }
        }
    }

    /// Compacta la paleta de todos los chunks (llamar al terminar de construir).
    pub fn compact(&mut self) {
        self.chunks.retain(|_, c| !c.is_empty());
        for c in self.chunks.values_mut() {
            c.compact();
        }
    }

    /// Memoria que ocupan los vóxeles (bytes, aprox.).
    pub fn memory_bytes(&self) -> usize {
        self.chunks
            .values()
            .map(|c| c.memory_bytes())
            .sum::<usize>()
            + self.chunks.capacity() * (std::mem::size_of::<(IVec3, Chunk)>() + 1)
    }

    /// Chunk de `key`, creándolo vacío si no existe (para escribir muchos
    /// vóxeles seguidos sin buscar el chunk cada vez). Si queda vacío,
    /// `compact` lo quita.
    pub fn chunk_mut(&mut self, key: IVec3) -> &mut Chunk {
        self.chunks.entry(key).or_default()
    }

    /// Saca un chunk del mundo (para modificarlo aparte y devolverlo con
    /// `put_chunk`).
    pub fn take_chunk(&mut self, key: IVec3) -> Option<Chunk> {
        self.chunks.remove(&key)
    }

    /// Pone (o quita, con `None`) un chunk entero.
    pub fn put_chunk(&mut self, key: IVec3, chunk: Option<Chunk>) {
        match chunk {
            Some(c) if !c.is_empty() => {
                self.chunks.insert(key, c);
            }
            _ => {
                self.chunks.remove(&key);
            }
        }
    }

    pub fn chunk(&self, key: IVec3) -> Option<&Chunk> {
        self.chunks.get(&key)
    }

    /// Claves de los chunks con contenido, ordenadas (orden determinista).
    pub fn chunk_keys(&self) -> Vec<IVec3> {
        let mut keys: Vec<IVec3> = self.chunks.keys().copied().collect();
        keys.sort_by_key(|k| (k.y, k.z, k.x));
        keys
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn solid_count(&self) -> u64 {
        self.chunks.values().map(|c| c.solid_count() as u64).sum()
    }

    /// Lanza un rayo (en coordenadas de vóxel) y devuelve el primer vóxel
    /// sólido que toca y la normal de la cara por la que entró. Algoritmo DDA
    /// de Amanatides-Woo: avanza vóxel a vóxel, sin saltarse ninguno.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<(IVec3, IVec3)> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }
        let mut p = origin.floor().as_ivec3();
        let step = dir.signum().as_ivec3();
        let inv = Vec3::new(1.0 / dir.x.abs(), 1.0 / dir.y.abs(), 1.0 / dir.z.abs());
        let frac = origin - origin.floor();
        // Un eje sin movimiento nunca se cruza (evita 0 × ∞ = NaN).
        let eje = |d: f32, f: f32, i: f32| {
            if d == 0.0 {
                f32::INFINITY
            } else if d > 0.0 {
                (1.0 - f) * i
            } else {
                f * i
            }
        };
        let mut t_max = Vec3::new(
            eje(dir.x, frac.x, inv.x),
            eje(dir.y, frac.y, inv.y),
            eje(dir.z, frac.z, inv.z),
        );
        let mut normal = IVec3::ZERO;
        let mut t = 0.0;
        while t <= max_dist {
            if self.get(p).is_solid() {
                return Some((p, normal));
            }
            if t_max.x < t_max.y && t_max.x < t_max.z {
                p.x += step.x;
                t = t_max.x;
                t_max.x += inv.x;
                normal = IVec3::new(-step.x, 0, 0);
            } else if t_max.y < t_max.z {
                p.y += step.y;
                t = t_max.y;
                t_max.y += inv.y;
                normal = IVec3::new(0, -step.y, 0);
            } else {
                p.z += step.z;
                t = t_max.z;
                t_max.z += inv.z;
                normal = IVec3::new(0, 0, -step.z);
            }
        }
        None
    }

    /// Aplica una explosión: pulveriza lo que su potencia puede romper dentro
    /// de la esfera y luego suelta como escombros las piezas sin apoyo.
    pub fn explode(&mut self, e: Explosion) -> ExplosionResult {
        let mut out = ExplosionResult::default();
        let r = e.radius.max(0.0);
        let lo = (e.center - Vec3::splat(r)).floor().as_ivec3();
        let hi = (e.center + Vec3::splat(r)).ceil().as_ivec3();
        let r2 = r * r;
        let mut dirty = FxHashSet::default();

        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let p = IVec3::new(x, y, z);
                    let d = p.as_vec3() + Vec3::splat(0.5) - e.center;
                    if d.length_squared() > r2 {
                        continue;
                    }
                    let m = self.get(p);
                    if m.is_solid() && m.hardness() <= e.power {
                        self.set(p, Material::Aire);
                        out.destroyed.push((p, m));
                        mark_dirty(&mut dirty, p);
                    }
                }
            }
        }

        // Semillas: vecinos sólidos de lo destruido.
        let mut seeds: Vec<IVec3> = Vec::new();
        let mut seen = FxHashSet::default();
        for (p, _) in &out.destroyed {
            for n in NEIGHBORS {
                let q = *p + n;
                if self.get(q).is_solid() && seen.insert(q) {
                    seeds.push(q);
                }
            }
        }
        seeds.sort_by_key(|q| (q.y, q.z, q.x));

        out.debris = self.release_unsupported(&seeds, &mut dirty);
        let mut dirty: Vec<IVec3> = dirty.into_iter().collect();
        dirty.sort_by_key(|k| (k.y, k.z, k.x));
        out.dirty_chunks = dirty;
        out
    }

    /// Cuántos vóxeles puede caer un escombro en línea recta antes de tocar
    /// algo sólido (máximo `max`).
    pub fn drop_distance(&self, debris: &Debris, max: i32) -> i32 {
        let mut fall = max;
        for (p, _) in &debris.voxels {
            let mut d = 0;
            while d < fall && !self.get(*p - IVec3::new(0, d + 1, 0)).is_solid() {
                d += 1;
            }
            fall = fall.min(d);
            if fall == 0 {
                break;
            }
        }
        fall
    }

    /// Escalera recta de un piso al siguiente: un peldaño de 1 vóxel de alto
    /// por cada vóxel de avance (45°), `ancho` vóxeles hacia `lado`.
    ///
    /// `pie` es el primer vóxel libre sobre el piso de abajo, en la esquina
    /// donde arranca; `subir` es la distancia entre las superficies de los
    /// dos pisos. Abre en la losa de arriba (de `grosor_losa`) el hueco por
    /// donde pasa la cabeza.
    #[allow(clippy::too_many_arguments)]
    pub fn escalera(
        &mut self,
        pie: IVec3,
        avance: IVec3,
        lado: IVec3,
        ancho: i32,
        subir: i32,
        material: Material,
        grosor_losa: i32,
    ) {
        for k in 0..subir {
            for j in 0..ancho {
                let base = pie + avance * k + lado * j;
                // Hueco en la losa de arriba sobre todo el tramo.
                for y in (pie.y + subir - grosor_losa)..(pie.y + subir) {
                    self.set(IVec3::new(base.x, y, base.z), Material::Aire);
                }
                // El peldaño: macizo desde el piso hasta su huella.
                for y in pie.y..=pie.y + k {
                    self.set(IVec3::new(base.x, y, base.z), material);
                }
            }
        }
    }

    /// Deja caer el escombro hasta que toque el suelo u otra estructura y lo
    /// vuelve a poner en el mundo como cascote estático. Devuelve la caída en
    /// vóxeles y los chunks a remallar.
    pub fn settle_debris(&mut self, debris: &Debris) -> (i32, Vec<IVec3>) {
        let fall = self.drop_distance(debris, 4096);
        let (_, dirty) = self.asentar(&debris.voxels);
        let mut dirty: Vec<IVec3> = dirty.into_iter().collect();
        dirty.sort_by_key(|k| (k.y, k.z, k.x));
        (fall, dirty)
    }

    /// Deja caer cada vóxel por separado y lo derrama hacia los lados como un
    /// montón de cascotes (talud de ~45°): los escombros no quedan apilados
    /// con la forma del edificio que fueron. Devuelve dónde quedó cada uno.
    pub fn asentar(&mut self, voxels: &[(IVec3, Material)]) -> (Vec<IVec3>, FxHashSet<IVec3>) {
        const LADOS: [IVec3; 4] = [IVec3::X, IVec3::Z, IVec3::NEG_X, IVec3::NEG_Z];
        let derrame = ((2.5 / VOXEL_SIZE) as usize).max(4);
        let mut orden = voxels.to_vec();
        orden.sort_by_key(|(p, _)| (p.y, p.z, p.x));
        let mut puestos = Vec::with_capacity(orden.len());
        let mut dirty = FxHashSet::default();
        for (p, m) in orden {
            if !m.is_solid() {
                continue;
            }
            let mut q = self.caer(p);
            if self.get(q).is_solid() {
                continue; // no hay lugar (muy raro: dentro de algo sólido)
            }
            let giro = (p.x.wrapping_mul(73_856_093)
                ^ p.y.wrapping_mul(83_492_791)
                ^ p.z.wrapping_mul(19_349_663)) as u32 as usize;
            for paso in 0..derrame {
                // Un cascote encajado entre otros a veces se traba: el montón
                // no queda liso. Uno suelto siempre rueda.
                let encajado = LADOS
                    .iter()
                    .filter(|d| self.get(q + **d).is_solid())
                    .count()
                    >= 2;
                if encajado && (giro >> (paso % 16)).is_multiple_of(3) {
                    break;
                }
                let mut movido = false;
                for k in 0..4 {
                    let r = q + LADOS[(giro + paso + k) % 4];
                    if !self.get(r).is_solid() && !self.get(r - IVec3::Y).is_solid() {
                        q = self.caer(r);
                        movido = true;
                        break;
                    }
                }
                if !movido {
                    break;
                }
            }
            self.set(q, m.como_escombro());
            mark_dirty(&mut dirty, q);
            puestos.push(q);
        }
        (puestos, dirty)
    }

    /// Baja desde `q` hasta quedar sobre algo sólido.
    fn caer(&self, mut q: IVec3) -> IVec3 {
        for _ in 0..4096 {
            if self.get(q - IVec3::Y).is_solid() {
                break;
            }
            q.y -= 1;
        }
        q
    }

    /// Recorre desde cada semilla; si el componente no llega a un ancla, se
    /// retira del mundo y se devuelve como escombro.
    /// Retira del mundo los vóxeles dados y los devuelve como un escombro.
    pub(crate) fn detach(&mut self, order: Vec<IVec3>, dirty: &mut FxHashSet<IVec3>) -> Debris {
        let mut voxels = Vec::with_capacity(order.len());
        let mut mass = 0.0f32;
        let mut weighted = Vec3::ZERO;
        let (mut min, mut max) = (IVec3::MAX, IVec3::MIN);
        let vol = VOXEL_SIZE * VOXEL_SIZE * VOXEL_SIZE;
        for p in order {
            let m = self.set(p, Material::Aire);
            if !m.is_solid() {
                continue;
            }
            mark_dirty(dirty, p);
            let kg = m.density() * vol;
            mass += kg;
            weighted += (p.as_vec3() + Vec3::splat(0.5)) * kg;
            min = min.min(p);
            max = max.max(p);
            voxels.push((p, m));
        }
        let center_of_mass = if mass > 0.0 {
            weighted / mass
        } else {
            Vec3::ZERO
        };
        Debris {
            voxels,
            mass_kg: mass,
            center_of_mass,
            min,
            max,
        }
    }

    pub(crate) fn release_unsupported(
        &mut self,
        seeds: &[IVec3],
        dirty: &mut FxHashSet<IVec3>,
    ) -> Vec<Debris> {
        self.unsupported_groups(seeds)
            .into_iter()
            .map(|g| self.detach(g, dirty))
            .collect()
    }

    /// Lo que toca a `seeds` y no tiene camino hasta la roca cae en vertical
    /// hasta apoyarse. Nada queda en el aire. Devuelve los chunks cambiados.
    pub fn drop_floating(&mut self, seeds: &[IVec3]) -> Vec<IVec3> {
        let mut dirty = FxHashSet::default();
        let mut semillas = seeds.to_vec();
        // Una isla puede caer sobre otra que también tiene que caer (una pieza
        // en L sobre un vóxel suelto): repetir hasta que no quede ninguna.
        for _ in 0..16 {
            let mut islas = self.unsupported_groups(&semillas);
            if islas.is_empty() {
                break;
            }
            // Las de abajo primero.
            islas.sort_by_key(|g| g.iter().map(|p| p.y).min().unwrap_or(0));
            let mut nuevas = Vec::new();
            for g in islas {
                let d = self.detach(g, &mut dirty);
                if d.voxels.is_empty() {
                    continue;
                }
                let (puestos, cambiados) = self.asentar(&d.voxels);
                dirty.extend(cambiados);
                nuevas.extend(puestos);
            }
            semillas = nuevas;
        }
        let mut v: Vec<IVec3> = dirty.into_iter().collect();
        v.sort_by_key(|k| (k.y, k.z, k.x));
        v
    }

    /// Cuántos vóxeles de construcción de la caja `[min, max]` quedaron sin
    /// camino hasta la roca (flotando). Para pruebas e informes.
    pub fn floating_count(&self, min: IVec3, max: IVec3) -> usize {
        let mut semillas = Vec::new();
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                for x in min.x..=max.x {
                    let p = IVec3::new(x, y, z);
                    let m = self.get(p);
                    if m.is_solid() && !m.is_ground() {
                        semillas.push(p);
                    }
                }
            }
        }
        let g = self.unsupported_groups(&semillas);
        g.iter().map(Vec::len).sum()
    }

    /// Grupos de vóxeles conectados a alguna semilla que no llegan a la roca
    /// base (islas que quedaron en el aire). No toca el mundo.
    ///
    /// La búsqueda va primero hacia abajo (cola por altura): si la pieza está
    /// apoyada, encuentra el suelo bajando por un muro sin recorrer el
    /// edificio entero; si está suelta, la recorre completa (hace falta).
    pub(crate) fn unsupported_groups(&self, seeds: &[IVec3]) -> Vec<Vec<IVec3>> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let mut supported: FxHashSet<IVec3> = FxHashSet::default();
        let mut taken: FxHashSet<IVec3> = FxHashSet::default();
        let mut groups = Vec::new();

        for &seed in seeds {
            if supported.contains(&seed) || taken.contains(&seed) || !self.get(seed).is_solid() {
                continue;
            }
            let mut visited: FxHashSet<IVec3> = FxHashSet::default();
            let mut order: Vec<IVec3> = Vec::new();
            let mut heap = BinaryHeap::new();
            heap.push(Reverse((seed.y, seed.z, seed.x)));
            visited.insert(seed);
            let mut anchored = false;
            // Una construcción no se sostiene en escombros sueltos; los
            // escombros sí descansan sobre cualquier cosa.
            let desde_escombro = self.get(seed) == Material::Escombro;

            while let Some(Reverse((y, z, x))) = heap.pop() {
                let p = IVec3::new(x, y, z);
                order.push(p);
                if self.get(p).is_anchor()
                    || supported.contains(&p)
                    || order.len() > self.support_search_limit
                {
                    anchored = true;
                    break;
                }
                let mp = self.get(p);
                for n in NEIGHBORS {
                    let q = p + n;
                    let mq = self.get(q);
                    if !mq.is_solid()
                        || (mq == Material::Escombro && mp != Material::Escombro && !desde_escombro)
                    {
                        continue;
                    }
                    if visited.insert(q) {
                        heap.push(Reverse((q.y, q.z, q.x)));
                    }
                }
            }

            if anchored {
                if desde_escombro {
                    // Solo los escombros quedan probados: la construcción que
                    // se cruzó pudo haberse alcanzado a través de ellos.
                    supported.extend(
                        visited
                            .into_iter()
                            .filter(|q| self.get(*q) == Material::Escombro),
                    );
                } else {
                    supported.extend(visited);
                }
                continue;
            }
            taken.extend(order.iter().copied());
            groups.push(order);
        }
        groups
    }
}

pub(crate) fn mark_dirty(dirty: &mut FxHashSet<IVec3>, p: IVec3) {
    let (c, l) = split(p);
    dirty.insert(c);
    // Las caras en el borde del chunk afectan la malla del vecino.
    for axis in 0..3 {
        if l[axis] == 0 {
            let mut o = IVec3::ZERO;
            o[axis] = -1;
            dirty.insert(c + o);
        } else if l[axis] == CHUNK_SIZE - 1 {
            let mut o = IVec3::ZERO;
            o[axis] = 1;
            dirty.insert(c + o);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ground(w: &mut World) {
        w.fill_box(
            IVec3::new(-8, 0, -8),
            IVec3::new(40, 0, 40),
            Material::RocaBase,
        );
    }

    #[test]
    fn explosion_removes_soft_keeps_hard() {
        let mut w = World::new();
        ground(&mut w);
        w.fill_box(IVec3::new(0, 1, 0), IVec3::new(9, 5, 0), Material::Ladrillo);
        w.set(IVec3::new(5, 3, 0), Material::Metal);
        let r = w.explode(Explosion {
            center: Vec3::new(5.5, 3.5, 0.5),
            radius: 2.0,
            power: 5,
        });
        assert!(!r.destroyed.is_empty());
        let metal = IVec3::new(5, 3, 0);
        assert!(
            !r.destroyed.iter().any(|(p, _)| *p == metal),
            "el metal resiste potencia 5"
        );
        // Quedó flotando sin el ladrillo alrededor: sale como escombro intacto.
        assert!(
            r.debris
                .iter()
                .any(|d| d.voxels.contains(&(metal, Material::Metal)))
        );
        assert_eq!(w.get(IVec3::new(4, 3, 0)), Material::Aire);
    }

    #[test]
    fn cutting_a_column_drops_the_top() {
        let mut w = World::new();
        ground(&mut w);
        // Columna de concreto de 1x10 con una losa encima.
        w.fill_box(
            IVec3::new(5, 1, 5),
            IVec3::new(5, 10, 5),
            Material::Concreto,
        );
        w.fill_box(
            IVec3::new(3, 11, 3),
            IVec3::new(7, 11, 7),
            Material::Concreto,
        );
        let before = w.solid_count();
        let r = w.explode(Explosion {
            center: Vec3::new(5.5, 4.5, 5.5),
            radius: 0.9,
            power: 6,
        });
        assert_eq!(r.destroyed.len(), 1);
        assert_eq!(r.debris.len(), 1, "la parte de arriba se suelta");
        let d = &r.debris[0];
        assert_eq!(d.voxels.len(), 6 + 25);
        assert!(d.mass_kg > 0.0);
        assert_eq!(w.solid_count(), before - 1 - 31);
        // Lo de abajo sigue en pie.
        assert_eq!(w.get(IVec3::new(5, 3, 5)), Material::Concreto);
    }

    #[test]
    fn debris_falls_and_lands() {
        let mut w = World::new();
        ground(&mut w);
        w.fill_box(
            IVec3::new(5, 1, 5),
            IVec3::new(5, 10, 5),
            Material::Concreto,
        );
        let r = w.explode(Explosion {
            center: Vec3::new(5.5, 2.5, 5.5),
            radius: 0.9,
            power: 6,
        });
        assert_eq!(r.debris.len(), 1);
        let (fall, _) = w.settle_debris(&r.debris[0]);
        assert_eq!(fall, 1, "cae hasta apoyarse en el muñón de la columna");
        // Queda como escombro sobre el muñón y se derrama: no conserva la
        // forma de columna.
        assert_eq!(w.get(IVec3::new(5, 2, 5)), Material::Escombro);
        assert_eq!(w.get(IVec3::new(5, 10, 5)), Material::Aire);
        assert_eq!(w.get(IVec3::new(5, 6, 5)), Material::Aire);
    }

    #[test]
    fn supported_structure_does_not_fall() {
        let mut w = World::new();
        ground(&mut w);
        // Arco: dos columnas y viga; romper una columna no tumba la viga.
        w.fill_box(IVec3::new(0, 1, 0), IVec3::new(0, 6, 0), Material::Concreto);
        w.fill_box(IVec3::new(8, 1, 0), IVec3::new(8, 6, 0), Material::Concreto);
        w.fill_box(IVec3::new(0, 7, 0), IVec3::new(8, 7, 0), Material::Concreto);
        let r = w.explode(Explosion {
            center: Vec3::new(0.5, 3.5, 0.5),
            radius: 0.9,
            power: 6,
        });
        assert!(
            r.debris.is_empty(),
            "la viga sigue apoyada en la otra columna"
        );
    }

    #[test]
    fn deterministic() {
        let build = || {
            let mut w = World::new();
            ground(&mut w);
            w.fill_box(
                IVec3::new(0, 1, 0),
                IVec3::new(20, 12, 20),
                Material::Ladrillo,
            );
            w
        };
        let e = Explosion {
            center: Vec3::new(10.0, 6.0, 10.0),
            radius: 7.5,
            power: 5,
        };
        let (mut a, mut b) = (build(), build());
        let (ra, rb) = (a.explode(e), b.explode(e));
        assert_eq!(ra.destroyed, rb.destroyed);
        assert_eq!(ra.debris.len(), rb.debris.len());
        assert_eq!(ra.dirty_chunks, rb.dirty_chunks);
    }

    #[test]
    fn raycast_hits_first_solid() {
        let mut w = World::new();
        w.set(IVec3::new(10, 2, 3), Material::Ladrillo);
        w.set(IVec3::new(15, 2, 3), Material::Metal);
        let hit = w.raycast(Vec3::new(0.5, 2.5, 3.5), Vec3::X, 100.0);
        assert_eq!(hit, Some((IVec3::new(10, 2, 3), IVec3::NEG_X)));
        assert_eq!(
            w.raycast(Vec3::new(0.5, 2.5, 3.5), Vec3::NEG_X, 100.0),
            None
        );
    }

    #[test]
    fn negative_coordinates() {
        let mut w = World::new();
        let p = IVec3::new(-1, -33, -64);
        w.set(p, Material::Madera);
        assert_eq!(w.get(p), Material::Madera);
        assert_eq!(w.get(p + IVec3::X), Material::Aire);
        w.set(p, Material::Aire);
        assert_eq!(w.chunk_count(), 0);
    }
}
