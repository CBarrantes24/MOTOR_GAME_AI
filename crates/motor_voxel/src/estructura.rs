//! Integridad estructural por carga: los edificios se dañan y colapsan
//! cuando pierden lo que los sostiene.
//!
//! Modelo (pensado para juego, no para ingeniería):
//!
//! - El mundo se divide en **zonas** de 3 × 3 m en planta. Para cada zona y
//!   cada capa de vóxeles se mide la **capacidad** (suma de la resistencia de
//!   los vóxeles de construcción que tienen algo debajo: muros, columnas) y
//!   la **carga** (masa de construcción que hay encima).
//! - Antes de una explosión se guarda esa medida como referencia. Se asume
//!   que el edificio estaba bien diseñado, con un factor de seguridad que
//!   baja cuanto más edificio hay encima (2,5 en un piso bajo de 4 pisos,
//!   ~1,5 en la base de una torre).
//! - Una capa **colapsa** cuando `capacidad_restante × factor < carga`: sus
//!   muros se desmoronan, lo de encima queda colgando y cae lo que esté más
//!   lejos de un apoyo de lo que su material aguanta en voladizo.
//! - Una capa cerca del límite queda **dañada**: se agrieta poco a poco
//!   (pierde vóxeles) y puede terminar colapsando.
//! - Al colapsar, la carga de la zona pasa a las vecinas, que se vuelven a
//!   evaluar: así se propaga el colapso en cadena.

use crate::world::{NEIGHBORS, mark_dirty};
use crate::{Explosion, ExplosionResult, Material, VOXEL_SIZE, World};
use glam::{IVec2, IVec3, Vec3};
use rustc_hash::{FxHashMap, FxHashSet};

/// Lado de una zona (vóxeles): 3 m.
const ZONA: i32 = (3.0 / VOXEL_SIZE) as i32;
/// Espesor de la franja que se desmorona al colapsar: 0,75 m.
const FRANJA: i32 = (0.75 / VOXEL_SIZE) as i32;
/// Valor máximo de apoyo en la propagación de voladizos.
const APOYO: i32 = 1000;
/// Cada tantos metros de construcción encima, el vuelo admisible baja a la mitad,
/// a un tercio, etc.
const METROS_POR_VUELO: f32 = 0.5;

#[derive(Clone, Copy, Debug, Default)]
struct Capa {
    capacidad: f32,
    carga: f32,
    alto_encima_m: f32,
}

/// Medida de una zona: capas desde `y0`.
#[derive(Clone, Debug, Default)]
struct Medida {
    y0: i32,
    capas: Vec<Capa>,
}

#[derive(Clone, Debug)]
struct ZonaEstado {
    referencia: Medida,
    /// Carga extra que le pasaron las vecinas al colapsar (1 = nada).
    multiplicador: f32,
    inactiva: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tipo {
    Evaluar,
    Colapso(i32),
    Dano { y: i32, restante: f32 },
}

#[derive(Clone, Copy, Debug)]
struct Evento {
    espera: f32,
    zona: IVec2,
    tipo: Tipo,
}

/// Estado de daño estructural del mundo. Usar [`Estructuras::explotar`] en
/// lugar de [`World::explode`] y llamar a [`Estructuras::paso`] cada cuadro.
#[derive(Default)]
pub struct Estructuras {
    zonas: FxHashMap<IVec2, ZonaEstado>,
    eventos: Vec<Evento>,
    rng: u64,
    /// Colapsos ocurridos (para informes).
    pub colapsos: usize,
}

fn zona_de(p: IVec3) -> IVec2 {
    IVec2::new(p.x.div_euclid(ZONA), p.z.div_euclid(ZONA))
}

fn medir(w: &World, z: IVec2) -> Medida {
    let (x0, z0) = (z.x * ZONA, z.y * ZONA);
    // Altura de lo construido en la zona: buscar por chunks sería más
    // rápido, pero las zonas son chicas.
    let mut columnas: Vec<(i32, i32)> = Vec::new();
    let (mut ymin, mut ymax) = (i32::MAX, i32::MIN);
    for dz in 0..ZONA {
        for dx in 0..ZONA {
            let (x, zz) = (x0 + dx, z0 + dz);
            columnas.push((x, zz));
        }
    }
    // Rango vertical: desde el terreno más bajo hasta lo más alto construido.
    let mut tops = Vec::with_capacity(columnas.len());
    let cs = crate::CHUNK_SIZE;
    let mut cache: FxHashMap<(i32, i32), Vec<i32>> = FxHashMap::default();
    for &(x, zz) in &columnas {
        let key = (x.div_euclid(cs), zz.div_euclid(cs));
        let cys = cache
            .entry(key)
            .or_insert_with(|| chunks_columna(w, key.0, key.1));
        let (lo, hi) = rango_columna(w, x, zz, cys);
        if lo <= hi {
            ymin = ymin.min(lo);
            ymax = ymax.max(hi);
        }
        tops.push((lo, hi));
    }
    if ymin > ymax {
        return Medida::default();
    }
    let n = (ymax - ymin + 1) as usize;
    let mut capas = vec![Capa::default(); n];
    let mut masa = vec![0.0f32; n];
    let vol = VOXEL_SIZE * VOXEL_SIZE * VOXEL_SIZE;
    for (i, &(x, zz)) in columnas.iter().enumerate() {
        let (lo, hi) = tops[i];
        if lo > hi {
            continue;
        }
        let mut abajo = w.get(IVec3::new(x, lo - 1, zz));
        for y in lo..=hi {
            let m = w.get(IVec3::new(x, y, zz));
            if m.is_solid() && !m.is_ground() {
                let k = (y - ymin) as usize;
                masa[k] += m.density() * vol;
                if abajo.is_solid() {
                    capas[k].capacidad += m.strength();
                }
            }
            abajo = m;
        }
    }
    let mut acumulada = 0.0;
    for k in (0..n).rev() {
        acumulada += masa[k];
        capas[k].carga = acumulada;
        capas[k].alto_encima_m = (n - 1 - k) as f32 * VOXEL_SIZE;
    }
    Medida { y0: ymin, capas }
}

/// Primer y último vóxel de construcción (no terreno) de una columna.
fn rango_columna(w: &World, x: i32, z: i32, cys: &[i32]) -> (i32, i32) {
    let cs = crate::CHUNK_SIZE;
    let (mut lo, mut hi) = (i32::MAX, i32::MIN);
    for &cy in cys {
        for ly in 0..cs {
            let y = cy * cs + ly;
            let m = w.get(IVec3::new(x, y, z));
            if m.is_solid() && !m.is_ground() {
                lo = lo.min(y);
                hi = hi.max(y);
            }
        }
    }
    (lo, hi)
}

/// Alturas (en chunks) que existen en una columna de chunks.
fn chunks_columna(w: &World, cx: i32, cz: i32) -> Vec<i32> {
    (-4..160)
        .filter(|cy| w.chunk(IVec3::new(cx, *cy, cz)).is_some())
        .collect()
}

/// Factor de seguridad de diseño según cuánto edificio hay encima.
fn factor(alto_encima_m: f32) -> f32 {
    1.5 + 2.5 * (-alto_encima_m / 12.0).exp()
}

/// Peor capa de la zona: (y, exigencia). Exigencia > 1 = colapsa;
/// entre 1/1,4 y 1 = dañada.
fn peor_capa(actual: &Medida, refm: &Medida, mult: f32) -> Option<(i32, f32)> {
    let masa_min = 50.0 * VOXEL_SIZE.powi(3) * 2000.0;
    let mut peor: Option<(i32, f32)> = None;
    for (k, r) in refm.capas.iter().enumerate() {
        let y = refm.y0 + k as i32;
        if r.capacidad <= 0.0 || r.carga < masa_min {
            continue;
        }
        let a = actual
            .capas
            .get((y - actual.y0) as usize)
            .filter(|_| y >= actual.y0)
            .copied()
            .unwrap_or_default();
        let ratio_cap = a.capacidad / r.capacidad;
        // La carga extra solo llega por redistribución (`mult`): lo que se apila
        // encima (escombros) no se cuenta, para que no haya cascadas por polvo.
        let ratio_carga = (a.carga / r.carga).min(1.0) * mult;
        if ratio_cap >= 1.0 && mult <= 1.0 {
            continue;
        }
        if a.carga <= masa_min * 0.5 {
            continue;
        }
        let exigencia = ratio_carga / (ratio_cap * factor(r.alto_encima_m)).max(1e-6);
        if peor.is_none_or(|(_, e)| exigencia > e) {
            peor = Some((y, exigencia));
        }
    }
    peor
}

impl Estructuras {
    pub fn new() -> Self {
        Self {
            rng: 0x2545_F491_4F6C_DD1D,
            ..Default::default()
        }
    }

    /// ¿Hay daño en curso?
    pub fn activo(&self) -> bool {
        !self.eventos.is_empty()
    }

    fn azar(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    fn asegurar_referencia(&mut self, w: &World, z: IVec2) {
        if let Some(e) = self.zonas.get_mut(&z) {
            e.inactiva = 0.0;
            return;
        }
        let referencia = medir(w, z);
        self.zonas.insert(
            z,
            ZonaEstado {
                referencia,
                multiplicador: 1.0,
                inactiva: 0.0,
            },
        );
    }

    /// Aplica una explosión y programa el daño estructural que causa.
    pub fn explotar(&mut self, w: &mut World, e: Explosion) -> ExplosionResult {
        let r = e.radius.max(0.0);
        let lo = zona_de((e.center - Vec3::splat(r)).floor().as_ivec3());
        let hi = zona_de((e.center + Vec3::splat(r)).ceil().as_ivec3());
        let mut zonas = Vec::new();
        for zz in lo.y - 1..=hi.y + 1 {
            for zx in lo.x - 1..=hi.x + 1 {
                zonas.push(IVec2::new(zx, zz));
            }
        }
        for z in &zonas {
            self.asegurar_referencia(w, *z);
        }
        let out = w.explode(e);
        for z in zonas {
            self.eventos.push(Evento {
                espera: 0.05,
                zona: z,
                tipo: Tipo::Evaluar,
            });
        }
        out
    }

    /// Avanza el daño estructural `dt` segundos. Devuelve lo que cambió en el
    /// mundo (vóxeles pulverizados, escombros y chunks a remallar).
    pub fn paso(&mut self, w: &mut World, dt: f32) -> ExplosionResult {
        let mut out = ExplosionResult::default();
        let mut dirty = FxHashSet::default();
        for z in self.zonas.values_mut() {
            z.inactiva += dt;
        }
        let activas: FxHashSet<IVec2> = self.eventos.iter().map(|e| e.zona).collect();
        self.zonas
            .retain(|k, z| z.inactiva < 30.0 || activas.contains(k));

        let mut listos = Vec::new();
        self.eventos.retain_mut(|e| {
            e.espera -= dt;
            if e.espera <= 0.0 {
                listos.push(*e);
                false
            } else {
                true
            }
        });
        for ev in listos {
            match ev.tipo {
                Tipo::Evaluar => self.evaluar(w, ev.zona),
                Tipo::Colapso(y) => self.colapsar(w, ev.zona, y, &mut out, &mut dirty),
                Tipo::Dano { y, restante } => {
                    self.agrietar(w, ev.zona, y, &mut out, &mut dirty);
                    // ¿Sigue dañada, empeoró o se estabilizó?
                    let Some(est) = self.zonas.get(&ev.zona) else {
                        continue;
                    };
                    let actual = medir(w, ev.zona);
                    match peor_capa(&actual, &est.referencia, est.multiplicador) {
                        Some((y2, e)) if e >= 1.0 => self.eventos.push(Evento {
                            espera: 0.2,
                            zona: ev.zona,
                            tipo: Tipo::Colapso(y2),
                        }),
                        Some((_, e)) if e >= 1.0 / 1.4 && restante > 0.0 => {
                            self.eventos.push(Evento {
                                espera: 0.3,
                                zona: ev.zona,
                                tipo: Tipo::Dano {
                                    y,
                                    restante: restante - 0.3,
                                },
                            })
                        }
                        _ => {}
                    }
                }
            }
        }
        let mut d: Vec<IVec3> = dirty.into_iter().collect();
        d.sort_by_key(|k| (k.y, k.z, k.x));
        out.dirty_chunks = d;
        out
    }

    fn evaluar(&mut self, w: &World, z: IVec2) {
        let Some(est) = self.zonas.get(&z) else {
            return;
        };
        let actual = medir(w, z);
        if let Some((y, e)) = peor_capa(&actual, &est.referencia, est.multiplicador) {
            let ya = self
                .eventos
                .iter()
                .any(|ev| ev.zona == z && !matches!(ev.tipo, Tipo::Evaluar));
            if ya {
                return;
            }
            if e >= 1.0 {
                self.eventos.push(Evento {
                    espera: 0.25,
                    zona: z,
                    tipo: Tipo::Colapso(y),
                });
            } else if e >= 1.0 / 1.4 {
                self.eventos.push(Evento {
                    espera: 0.3,
                    zona: z,
                    tipo: Tipo::Dano { y, restante: 5.0 },
                });
            }
        }
    }

    /// Quita algunos vóxeles que sostienen en la franja dañada (grietas).
    fn agrietar(
        &mut self,
        w: &mut World,
        z: IVec2,
        y: i32,
        out: &mut ExplosionResult,
        dirty: &mut FxHashSet<IVec3>,
    ) {
        let portantes = portantes(w, z, y, y + FRANJA);
        if portantes.is_empty() {
            return;
        }
        let n = (portantes.len() / 25).max(1);
        for _ in 0..n {
            let p = portantes[(self.azar() % portantes.len() as u64) as usize];
            let m = w.set(p, Material::Aire);
            if m.is_solid() {
                out.destroyed.push((p, m));
                mark_dirty(dirty, p);
            }
        }
    }

    fn colapsar(
        &mut self,
        w: &mut World,
        z: IVec2,
        y: i32,
        out: &mut ExplosionResult,
        dirty: &mut FxHashSet<IVec3>,
    ) {
        self.colapsos += 1;
        // Vecinas: guardar su referencia antes de tocar nada.
        let vecinas = [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y].map(|d| z + d);
        for v in vecinas {
            self.asegurar_referencia(w, v);
        }
        let (x0, z0) = (z.x * ZONA, z.y * ZONA);
        // Región para revisar voladizos: la zona más el mayor vuelo posible.
        let vuelo = (Material::Metal.span_m() / VOXEL_SIZE) as i32;
        let top = self
            .zonas
            .get(&z)
            .map(|e| e.referencia.y0 + e.referencia.capas.len() as i32)
            .unwrap_or(y + FRANJA);
        let rmin = IVec3::new(x0 - vuelo, y, z0 - vuelo);
        let rmax = IVec3::new(x0 + ZONA + vuelo - 1, top + 1, z0 + ZONA + vuelo - 1);
        let antes = apoyo(w, rmin, rmax);

        // 1) La franja se desmorona.
        let franja = portantes_todos(w, z, y, y + FRANJA);
        for p in &franja {
            let m = w.set(*p, Material::Aire);
            if m.is_solid() {
                out.destroyed.push((*p, m));
                mark_dirty(dirty, *p);
            }
        }
        // 2) Lo que quedó más lejos de un apoyo de lo que aguanta, cae.
        let despues = apoyo(w, rmin, rmax);
        let mut cae: FxHashSet<IVec3> = FxHashSet::default();
        for (i, s) in antes.valores.iter().enumerate() {
            if *s > 0 && despues.valores[i] <= 0 {
                let p = antes.pos(i);
                if w.get(p).is_solid() {
                    cae.insert(p);
                }
            }
        }
        // Agrupar por piezas conectadas.
        let mut piezas = Vec::new();
        let mut vistos: FxHashSet<IVec3> = FxHashSet::default();
        let mut lista: Vec<IVec3> = cae.iter().copied().collect();
        lista.sort_by_key(|q| (q.y, q.z, q.x));
        for p in lista {
            if !vistos.insert(p) {
                continue;
            }
            let mut pieza = vec![p];
            let mut i = 0;
            while i < pieza.len() {
                let q = pieza[i];
                i += 1;
                for n in NEIGHBORS {
                    let r = q + n;
                    if cae.contains(&r) && vistos.insert(r) {
                        pieza.push(r);
                    }
                }
            }
            piezas.push(pieza);
        }
        // Un tramo que se derrumba no cae entero como un bloque rígido: se parte
        // en fragmentos de ~1,5 m, los de abajo primero.
        let celda = (1.5 / VOXEL_SIZE) as i32;
        let mut fragmentos: Vec<Vec<IVec3>> = Vec::new();
        for pieza in piezas {
            if pieza.len() <= (celda * celda) as usize {
                fragmentos.push(pieza);
                continue;
            }
            let mut por_celda: FxHashMap<IVec3, Vec<IVec3>> = FxHashMap::default();
            for q in pieza {
                por_celda
                    .entry(IVec3::new(
                        q.x.div_euclid(celda),
                        q.y.div_euclid(celda),
                        q.z.div_euclid(celda),
                    ))
                    .or_default()
                    .push(q);
            }
            let mut celdas: Vec<_> = por_celda.into_iter().collect();
            celdas.sort_by_key(|(c, _)| (c.y, c.z, c.x));
            fragmentos.extend(celdas.into_iter().map(|(_, v)| v));
        }
        fragmentos.sort_by_key(|f| f.iter().map(|q| q.y).min().unwrap_or(0));
        let piezas = fragmentos;
        let mut semillas = Vec::new();
        for pieza in piezas {
            for q in &pieza {
                for n in NEIGHBORS {
                    semillas.push(*q + n);
                }
            }
            out.debris.push(w.detach(pieza, dirty));
        }
        for p in &franja {
            for n in NEIGHBORS {
                semillas.push(*p + n);
            }
        }
        semillas.sort_by_key(|q| (q.y, q.z, q.x));
        semillas.dedup();
        semillas.retain(|q| w.get(*q).is_solid());
        out.debris.extend(w.release_unsupported(&semillas, dirty));

        // 3) La carga pasa a las vecinas, que se vuelven a evaluar.
        let carga = self
            .zonas
            .get(&z)
            .and_then(|e| {
                e.referencia
                    .capas
                    .get((y - e.referencia.y0).max(0) as usize)
            })
            .map(|c| c.carga)
            .unwrap_or(0.0);
        for v in vecinas {
            if let Some(e) = self.zonas.get_mut(&v) {
                let propia = e
                    .referencia
                    .capas
                    .get((y - e.referencia.y0).max(0) as usize)
                    .map(|c| c.carga)
                    .unwrap_or(0.0);
                if propia > 0.0 {
                    e.multiplicador += 0.25 * carga / propia;
                    self.eventos.push(Evento {
                        espera: 0.4,
                        zona: v,
                        tipo: Tipo::Evaluar,
                    });
                }
            }
        }
        // Lo que quedó en pie es la nueva referencia de la zona: no se vuelve a
        // juzgar contra el edificio que ya no está (ni contra sus escombros).
        let nueva = medir(w, z);
        if let Some(e) = self.zonas.get_mut(&z) {
            e.referencia = nueva;
            e.multiplicador = 1.0;
        }
    }
}

/// Vóxeles de construcción que sostienen (tienen algo debajo) en la franja.
fn portantes(w: &World, z: IVec2, y0: i32, y1: i32) -> Vec<IVec3> {
    let (x0, z0) = (z.x * ZONA, z.y * ZONA);
    let mut v = Vec::new();
    for y in y0..y1 {
        for dz in 0..ZONA {
            for dx in 0..ZONA {
                let p = IVec3::new(x0 + dx, y, z0 + dz);
                let m = w.get(p);
                if m.is_solid() && !m.is_ground() && w.get(p - IVec3::Y).is_solid() {
                    v.push(p);
                }
            }
        }
    }
    v
}

/// Todos los vóxeles de construcción de la franja.
fn portantes_todos(w: &World, z: IVec2, y0: i32, y1: i32) -> Vec<IVec3> {
    let (x0, z0) = (z.x * ZONA, z.y * ZONA);
    let mut v = Vec::new();
    for y in y0..y1 {
        for dz in 0..ZONA {
            for dx in 0..ZONA {
                let p = IVec3::new(x0 + dx, y, z0 + dz);
                let m = w.get(p);
                if m.is_solid() && !m.is_ground() {
                    v.push(p);
                }
            }
        }
    }
    v
}

/// Apoyo de cada vóxel de construcción en una región: APOYO si descansa (por
/// una cadena vertical) sobre el terreno o algo fuera de la región, y menos
/// cuanto más lejos está en horizontal de un apoyo según el vuelo de su
/// material. 0 = no se sostiene.
struct Apoyo {
    min: IVec3,
    dim: IVec3,
    valores: Vec<i32>,
}

impl Apoyo {
    fn pos(&self, i: usize) -> IVec3 {
        let i = i as i32;
        let x = i % self.dim.x;
        let z = (i / self.dim.x) % self.dim.z;
        let y = i / (self.dim.x * self.dim.z);
        self.min + IVec3::new(x, y, z)
    }
}

fn apoyo(w: &World, min: IVec3, max: IVec3) -> Apoyo {
    let dim = max - min + IVec3::ONE;
    let n = (dim.x * dim.y * dim.z) as usize;
    let idx = |p: IVec3| -> Option<usize> {
        let l = p - min;
        if l.cmplt(IVec3::ZERO).any() || l.cmpge(dim).any() {
            None
        } else {
            Some((l.x + dim.x * (l.z + dim.z * l.y)) as usize)
        }
    };
    let mut mat = vec![Material::Aire; n];
    for y in 0..dim.y {
        for z in 0..dim.z {
            for x in 0..dim.x {
                let p = min + IVec3::new(x, y, z);
                mat[(x + dim.x * (z + dim.z * y)) as usize] = w.get(p);
            }
        }
    }
    let mut val = vec![0i32; n];
    // Cola por cubetas (valores de APOYO hacia abajo).
    let mut cubetas: Vec<Vec<u32>> = vec![Vec::new(); (APOYO + 1) as usize];
    for y in 0..dim.y {
        for z in 0..dim.z {
            for x in 0..dim.x {
                let i = (x + dim.x * (z + dim.z * y)) as usize;
                let m = mat[i];
                if !m.is_solid() {
                    continue;
                }
                if m.is_ground() {
                    val[i] = APOYO;
                    cubetas[APOYO as usize].push(i as u32);
                    continue;
                }
                let borde = x == 0 || z == 0 || x == dim.x - 1 || z == dim.z - 1;
                let abajo = min + IVec3::new(x, y - 1, z);
                let fuera_abajo = y == 0 && w.get(abajo).is_solid();
                if borde || fuera_abajo {
                    val[i] = APOYO;
                    cubetas[APOYO as usize].push(i as u32);
                }
            }
        }
    }
    // Construcción que hay encima de cada vóxel en su columna: un voladizo con
    // pisos encima vuela mucho menos que una losa de techo.
    let mut encima = vec![0u16; n];
    for z in 0..dim.z {
        for x in 0..dim.x {
            let mut c = 0u16;
            for y in (0..dim.y).rev() {
                let i = (x + dim.x * (z + dim.z * y)) as usize;
                encima[i] = c;
                let m = mat[i];
                if m.is_solid() && !m.is_ground() {
                    c = c.saturating_add(1);
                }
            }
        }
    }
    let costo = |m: Material, j: usize| -> i32 {
        let carga = 1.0 + encima[j] as f32 * VOXEL_SIZE / METROS_POR_VUELO;
        ((APOYO as f32 * VOXEL_SIZE * carga / m.span_m().max(0.1)).ceil() as i32).max(1)
    };
    for v in (1..=APOYO).rev() {
        while let Some(i) = cubetas[v as usize].pop() {
            let i = i as usize;
            if val[i] != v {
                continue;
            }
            let p = {
                let ii = i as i32;
                min + IVec3::new(ii % dim.x, ii / (dim.x * dim.z), (ii / dim.x) % dim.z)
            };
            for d in NEIGHBORS {
                let q = p + d;
                let Some(j) = idx(q) else { continue };
                let m = mat[j];
                if !m.is_solid() || m.is_ground() {
                    continue;
                }
                // Hacia arriba sin pérdida (apoyado); de lado según el vuelo;
                // colgando hacia abajo cuesta el triple.
                let nv = if d == IVec3::Y {
                    v
                } else if d == IVec3::NEG_Y {
                    v - 3 * costo(m, j)
                } else {
                    v - costo(m, j)
                };
                if nv > val[j] {
                    val[j] = nv;
                    cubetas[nv.max(0) as usize].push(j as u32);
                }
            }
        }
    }
    // Lo que no es construcción no cuenta.
    for (i, m) in mat.iter().enumerate() {
        if !m.is_solid() || m.is_ground() {
            val[i] = 0;
        }
    }
    Apoyo {
        min,
        dim,
        valores: val,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Edificio de 4 pisos de 6 × 6 m con muros de 25 cm y losas.
    fn edificio(w: &mut World) -> (IVec3, i32, i32) {
        let v = |m: f32| (m / VOXEL_SIZE).round() as i32;
        w.fill_box(
            IVec3::new(-40, 0, -40),
            IVec3::new(v(20.0), 0, v(20.0)),
            Material::RocaBase,
        );
        let o = IVec3::new(v(6.0), 1, v(6.0));
        let (lado, g, piso) = (v(6.0), v(0.25), v(3.0));
        for p in 0..4 {
            let y0 = o.y + p * piso;
            w.fill_box(
                o + IVec3::new(0, p * piso, 0),
                o + IVec3::new(lado - 1, p * piso + g - 1, lado - 1),
                Material::Concreto,
            );
            let (ya, yb) = (y0 + g, y0 + piso - 1);
            w.fill_box(
                IVec3::new(o.x, ya, o.z),
                IVec3::new(o.x + lado - 1, yb, o.z + g - 1),
                Material::Ladrillo,
            );
            w.fill_box(
                IVec3::new(o.x, ya, o.z + lado - g),
                IVec3::new(o.x + lado - 1, yb, o.z + lado - 1),
                Material::Ladrillo,
            );
            w.fill_box(
                IVec3::new(o.x, ya, o.z),
                IVec3::new(o.x + g - 1, yb, o.z + lado - 1),
                Material::Ladrillo,
            );
            w.fill_box(
                IVec3::new(o.x + lado - g, ya, o.z),
                IVec3::new(o.x + lado - 1, yb, o.z + lado - 1),
                Material::Ladrillo,
            );
        }
        let techo = o.y + 4 * piso;
        w.fill_box(
            IVec3::new(o.x, techo, o.z),
            IVec3::new(o.x + lado - 1, techo + g - 1, o.z + lado - 1),
            Material::Concreto,
        );
        (o, lado, techo)
    }

    fn simular(e: &mut Estructuras, w: &mut World, segundos: f32) -> (usize, usize) {
        let (mut polvo, mut escombros) = (0, 0);
        let mut t = 0.0;
        while t < segundos {
            let r = e.paso(w, 0.05);
            polvo += r.destroyed.len();
            escombros += r.debris.iter().map(|d| d.voxels.len()).sum::<usize>();
            t += 0.05;
        }
        (polvo, escombros)
    }

    #[test]
    fn un_hueco_arriba_no_tumba_el_edificio() {
        let mut w = World::new();
        let (o, lado, techo) = edificio(&mut w);
        let mut e = Estructuras::new();
        let v = |m: f32| m / VOXEL_SIZE;
        // Hueco de 0,5 m en un muro del último piso.
        e.explotar(
            &mut w,
            Explosion {
                center: Vec3::new(
                    o.x as f32 + lado as f32 / 2.0,
                    techo as f32 - v(1.5),
                    o.z as f32,
                ),
                radius: v(0.5),
                power: 6,
            },
        );
        simular(&mut e, &mut w, 6.0);
        assert_eq!(e.colapsos, 0);
        assert!(
            w.get(IVec3::new(o.x + lado / 2, techo, o.z + lado / 2))
                .is_solid(),
            "el techo sigue"
        );
    }

    #[test]
    fn volar_la_planta_baja_derrumba_lo_de_encima() {
        let mut w = World::new();
        let (o, lado, techo) = edificio(&mut w);
        let mut e = Estructuras::new();
        let v = |m: f32| m / VOXEL_SIZE;
        // Cargas en las cuatro esquinas de la planta baja: se lleva casi todos
        // los muros del primer piso.
        for (cx, cz) in [
            (0.0, 0.0),
            (1.0, 0.0),
            (0.0, 1.0),
            (1.0, 1.0),
            (0.5, 0.0),
            (0.5, 1.0),
            (0.0, 0.5),
            (1.0, 0.5),
        ] {
            e.explotar(
                &mut w,
                Explosion {
                    center: Vec3::new(
                        o.x as f32 + cx * lado as f32,
                        o.y as f32 + v(1.4),
                        o.z as f32 + cz * lado as f32,
                    ),
                    radius: v(1.4),
                    power: 6,
                },
            );
        }
        let (_, escombros) = simular(&mut e, &mut w, 10.0);
        assert!(e.colapsos > 0, "debe colapsar");
        assert!(escombros > 1000, "cae lo de encima: {escombros} vóxeles");
        assert!(
            !w.get(IVec3::new(o.x + lado / 2, techo, o.z + lado / 2))
                .is_solid(),
            "el techo ya no está arriba"
        );
    }

    #[test]
    fn voladizo_largo_cae_al_perder_su_muro() {
        let mut w = World::new();
        let v = |m: f32| (m / VOXEL_SIZE).round() as i32;
        w.fill_box(
            IVec3::new(-10, 0, -10),
            IVec3::new(v(30.0), 0, v(10.0)),
            Material::RocaBase,
        );
        // Dos muros de ladrillo de 3 m y una losa de ladrillo de 8 m encima.
        let (g, alto) = (v(0.25), v(3.0));
        w.fill_box(
            IVec3::new(0, 1, 0),
            IVec3::new(g - 1, alto, v(2.0)),
            Material::Ladrillo,
        );
        w.fill_box(
            IVec3::new(v(8.0) - g, 1, 0),
            IVec3::new(v(8.0) - 1, alto, v(2.0)),
            Material::Ladrillo,
        );
        w.fill_box(
            IVec3::new(0, alto + 1, 0),
            IVec3::new(v(8.0) - 1, alto + g, v(2.0)),
            Material::Ladrillo,
        );
        let s = apoyo(
            &w,
            IVec3::new(-v(4.0), 1, -v(4.0)),
            IVec3::new(v(14.0), alto + g + 1, v(6.0)),
        );
        let medio = IVec3::new(v(4.0), alto + 1, v(1.0));
        let i = medio - s.min;
        let i = (i.x + s.dim.x * (i.z + s.dim.z * i.y)) as usize;
        assert!(
            s.valores[i] <= 0,
            "el centro de una losa de ladrillo de 8 m no se sostiene solo por vuelo"
        );
        let cerca = IVec3::new(v(0.5), alto + 1, v(1.0)) - s.min;
        let j = (cerca.x + s.dim.x * (cerca.z + s.dim.z * cerca.y)) as usize;
        assert!(s.valores[j] > 0, "junto al muro sí");
    }
}
