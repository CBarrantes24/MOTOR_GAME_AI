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
/// Exigencia desde la que un muro o columna empieza a agrietarse.
const DANADA: f32 = 0.65;
/// Factor de seguridad de la cuenta peso contra resistencia.
const SEGURIDAD: f32 = 3.0;
/// Cada tantos metros de construcción encima, el vuelo admisible baja a la mitad,
/// a un tercio, etc.
const METROS_POR_VUELO: f32 = 3.0;

#[derive(Clone, Copy, Debug, Default)]
struct Capa {
    /// Fuerza que aguantan los vóxeles portantes de la capa (N):
    /// resistencia del material × área de cada vóxel.
    capacidad: f32,
    /// Peso de todo lo que hay de esta capa hacia arriba (N): masa × 9,81.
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
    /// Lo que aporta cada vecina colapsada: se reemplaza (no se suma) si esa
    /// vecina vuelve a ceder, para que la carga no crezca sin límite.
    aportes: FxHashMap<IVec2, f32>,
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
    let cs = crate::CHUNK_SIZE;
    let vol = VOXEL_SIZE * VOXEL_SIZE * VOXEL_SIZE;
    let area = VOXEL_SIZE * VOXEL_SIZE;
    // Recorrer chunk por chunk (de abajo hacia arriba) en vez de buscar cada
    // vóxel en el mapa de chunks: es lo que más tiempo se llevaba.
    let (kx0, kx1) = (x0.div_euclid(cs), (x0 + ZONA - 1).div_euclid(cs));
    let (kz0, kz1) = (z0.div_euclid(cs), (z0 + ZONA - 1).div_euclid(cs));
    let mut cys: Vec<i32> = Vec::new();
    for kz in kz0..=kz1 {
        for kx in kx0..=kx1 {
            cys.extend(chunks_columna(w, kx, kz));
        }
    }
    cys.sort_unstable();
    cys.dedup();
    let (Some(&c_lo), Some(&c_hi)) = (cys.first(), cys.last()) else {
        return Medida::default();
    };
    let base_y = c_lo * cs;
    let alto = ((c_hi - c_lo + 1) * cs) as usize;
    let mut masa = vec![0.0f32; alto];
    let mut cap = vec![0.0f32; alto];
    let (mut ymin, mut ymax) = (i32::MAX, i32::MIN);
    // Material de la celda de abajo, por columna (x, z) de la zona.
    let mut abajo = vec![Material::Aire; (ZONA * ZONA) as usize];
    for cy in c_lo..=c_hi {
        for kz in kz0..=kz1 {
            for kx in kx0..=kx1 {
                let k = IVec3::new(kx, cy, kz);
                let base = k * cs;
                let lx0 = (x0 - base.x).max(0);
                let lx1 = (x0 + ZONA - 1 - base.x).min(cs - 1);
                let lz0 = (z0 - base.z).max(0);
                let lz1 = (z0 + ZONA - 1 - base.z).min(cs - 1);
                let Some(ch) = w.chunk(k) else {
                    // Chunk vacío: lo de abajo queda en aire.
                    for lz in lz0..=lz1 {
                        for lx in lx0..=lx1 {
                            let c = (base.x + lx - x0) + ZONA * (base.z + lz - z0);
                            abajo[c as usize] = Material::Aire;
                        }
                    }
                    continue;
                };
                for ly in 0..cs {
                    let y = base.y + ly;
                    let k_y = (y - base_y) as usize;
                    for lz in lz0..=lz1 {
                        for lx in lx0..=lx1 {
                            let c = ((base.x + lx - x0) + ZONA * (base.z + lz - z0)) as usize;
                            let m = ch.get(IVec3::new(lx, ly, lz));
                            if m.es_construccion() {
                                masa[k_y] += m.density() * vol * crate::GRAVEDAD;
                                if abajo[c].sostiene() {
                                    cap[k_y] += m.compressive_mpa() * 1.0e6 * area;
                                }
                                ymin = ymin.min(y);
                                ymax = ymax.max(y);
                            }
                            abajo[c] = m;
                        }
                    }
                }
            }
        }
    }
    if ymin > ymax {
        return Medida::default();
    }
    let n = (ymax - ymin + 1) as usize;
    let off = (ymin - base_y) as usize;
    let mut capas = vec![Capa::default(); n];
    let mut acumulada = 0.0;
    for k in (0..n).rev() {
        acumulada += masa[off + k];
        capas[k].capacidad = cap[off + k];
        capas[k].carga = acumulada;
        capas[k].alto_encima_m = (n - 1 - k) as f32 * VOXEL_SIZE;
    }
    Medida { y0: ymin, capas }
}

/// Suma capa por capa (por altura absoluta) varias medidas con pesos.
fn combinar(medidas: &[(&Medida, f32)]) -> Medida {
    let validas = medidas.iter().filter(|(m, _)| !m.capas.is_empty());
    let y0 = validas.clone().map(|(m, _)| m.y0).min();
    let y1 = validas.map(|(m, _)| m.y0 + m.capas.len() as i32).max();
    let (Some(y0), Some(y1)) = (y0, y1) else {
        return Medida::default();
    };
    let mut capas = vec![Capa::default(); (y1 - y0) as usize];
    for (m, peso) in medidas {
        for (k, c) in m.capas.iter().enumerate() {
            let d = &mut capas[(m.y0 + k as i32 - y0) as usize];
            d.capacidad += c.capacidad * peso;
            d.carga += c.carga * peso;
            d.alto_encima_m = d.alto_encima_m.max(c.alto_encima_m);
        }
    }
    Medida { y0, capas }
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
/// entre [`DANADA`] y 1 = dañada.
fn peor_capa(actual: &Medida, refm: &Medida, mult: f32) -> Option<(i32, f32)> {
    // Peso mínimo (N) para juzgar una capa: unos 50 vóxeles de 25 cm de ladrillo.
    let masa_min = 50.0 * 0.25f32.powi(3) * 2000.0 * crate::GRAVEDAD;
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
        // Dos criterios, gana el peor: cuánto perdió respecto a como estaba
        // (redistribución), y la cuenta directa peso contra resistencia, con
        // un factor de seguridad de 3.
        let relativa = ratio_carga / (ratio_cap * factor(r.alto_encima_m)).max(1e-6);
        let absoluta = a.carga.min(r.carga) * mult * SEGURIDAD / a.capacidad.max(1.0);
        let exigencia = relativa.max(absoluta);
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
                aportes: FxHashMap::default(),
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
        let mut out = w.explode(e);
        // Lo que la explosión dejó suelto también cae en pedazos y no como un
        // solo bloque gigante.
        let grande = ((1.5 / VOXEL_SIZE) as usize).pow(2);
        if out.debris.iter().any(|d| d.voxels.len() > grande) {
            let mut dirty: FxHashSet<IVec3> = out.dirty_chunks.iter().copied().collect();
            let mut piezas = Vec::new();
            for d in std::mem::take(&mut out.debris) {
                for (p, m) in &d.voxels {
                    w.set(*p, *m);
                }
                piezas.push(d.voxels.into_iter().map(|(p, _)| p).collect());
            }
            for f in fragmentar(piezas) {
                out.debris.push(w.detach(f, &mut dirty));
            }
            let mut d: Vec<IVec3> = dirty.into_iter().collect();
            d.sort_by_key(|k| (k.y, k.z, k.x));
            out.dirty_chunks = d;
        }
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
        // Repartir el trabajo entre cuadros con un presupuesto: un colapso
        // gasta todo el del cuadro; una grieta o una evaluación, una parte.
        // Lo que no cabe espera al cuadro siguiente.
        let mut presupuesto = 4;
        for mut ev in listos {
            let costo = match ev.tipo {
                Tipo::Colapso(_) => 4,
                Tipo::Dano { .. } | Tipo::Evaluar => 1,
            };
            if costo > presupuesto {
                ev.espera = 0.0;
                self.eventos.push(ev);
                continue;
            }
            presupuesto -= costo;
            match ev.tipo {
                Tipo::Evaluar => self.evaluar(w, ev.zona),
                Tipo::Colapso(y) => self.colapsar(w, ev.zona, y, &mut out, &mut dirty),
                Tipo::Dano { y, restante } => {
                    self.agrietar(w, ev.zona, y, &mut out, &mut dirty);
                    // ¿Sigue dañada, empeoró o se estabilizó?
                    if !self.zonas.contains_key(&ev.zona) {
                        continue;
                    }
                    match self.juzgar(w, ev.zona) {
                        Some((y2, e)) if e >= 1.0 => self.eventos.push(Evento {
                            espera: 0.2,
                            zona: ev.zona,
                            tipo: Tipo::Colapso(y2),
                        }),
                        Some((_, e)) if e >= DANADA && restante > 0.0 => {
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

    /// Juzga la zona por sí sola y junto con sus 8 vecinas, y se queda con lo
    /// menos grave: las losas reparten la carga, así que un hueco en un muro
    /// solo tumba la zona si el entorno tampoco aguanta, y una zona entera no
    /// cae solo porque la de al lado esté rota (para eso está la carga que
    /// le pasan las vecinas al colapsar).
    fn juzgar(&mut self, w: &World, z: IVec2) -> Option<(i32, f32)> {
        if self
            .zonas
            .get(&z)?
            .referencia
            .capas
            .iter()
            .all(|c| c.capacidad <= 0.0)
        {
            return None;
        }
        let mut zonas = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let v = z + IVec2::new(dx, dz);
                self.asegurar_referencia(w, v);
                zonas.push(v);
            }
        }
        let actuales: Vec<Medida> = zonas.iter().map(|v| medir(w, *v)).collect();
        let refs: Vec<(&Medida, f32)> = zonas
            .iter()
            .map(|v| (&self.zonas[v].referencia, 1.0))
            .collect();
        let act: Vec<(&Medida, f32)> = actuales.iter().map(|m| (m, 1.0)).collect();
        let est = &self.zonas[&z];
        let mult = est.multiplicador;
        let propia = peor_capa(&actuales[4], &est.referencia, mult)?;
        let Some((_, entorno)) = peor_capa(&combinar(&act), &combinar(&refs), mult) else {
            return Some((propia.0, propia.1.min(DANADA * 0.99)));
        };
        Some((propia.0, propia.1.min(entorno)))
    }

    fn evaluar(&mut self, w: &World, z: IVec2) {
        if !self.zonas.contains_key(&z) {
            return;
        }
        if let Some((y, e)) = self.juzgar(w, z) {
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
            } else if e >= DANADA {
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
        // Grietas en línea (escalonadas, como en un muro real) y no vóxeles
        // sueltos al azar, que dejaban el edificio como un queso.
        let largo = ((0.75 / VOXEL_SIZE) as usize).max(3);
        let n = (portantes.len() / 25 / largo).max(1);
        let mut semillas = Vec::new();
        for _ in 0..n {
            let mut p = portantes[(self.azar() % portantes.len() as u64) as usize];
            let lado = if self.azar().is_multiple_of(2) {
                IVec3::X
            } else {
                IVec3::Z
            };
            let signo = if self.azar().is_multiple_of(2) { 1 } else { -1 };
            for _ in 0..largo {
                let m = w.get(p);
                if !m.es_construccion() {
                    break;
                }
                w.set(p, Material::Aire);
                out.destroyed.push((p, m));
                mark_dirty(dirty, p);
                semillas.extend(NEIGHBORS.map(|d| p + d));
                // Baja en diagonal por el muro: de lado si sigue habiendo muro,
                // si no, recto hacia abajo.
                let al_lado = p + lado * signo - IVec3::Y;
                p = if w.get(al_lado).is_solid() && !self.azar().is_multiple_of(3) {
                    al_lado
                } else {
                    p - IVec3::Y
                };
            }
        }
        // Una grieta puede cortar la última unión de algo con el suelo.
        soltar_islas(w, semillas, out, dirty);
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
        // Más allá de 4 m de la zona se da por apoyado (borde de la región).
        let vuelo = (8.0 / VOXEL_SIZE) as i32;
        let top = self
            .zonas
            .get(&z)
            .map(|e| e.referencia.y0 + e.referencia.capas.len() as i32)
            .unwrap_or(y + FRANJA)
            .max(y + FRANJA);
        let rmin = IVec3::new(x0 - vuelo, y, z0 - vuelo);
        let rmax = IVec3::new(x0 + ZONA + vuelo - 1, top + 1, z0 + ZONA + vuelo - 1);
        let mut rejilla = Rejilla::new(w, rmin, rmax);
        let antes = rejilla.propagar();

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
        rejilla.llenar(
            w,
            IVec3::new(x0, y, z0),
            IVec3::new(x0 + ZONA - 1, y + FRANJA - 1, z0 + ZONA - 1),
        );
        let despues = rejilla.propagar();
        let mut lista = Vec::new();
        for (i, s) in antes.iter().enumerate() {
            if *s > 0 && despues[i] <= 0 {
                rejilla.voxeles(w, i, &mut lista);
            }
        }
        let cae: FxHashSet<IVec3> = lista.iter().copied().collect();
        // Agrupar por piezas conectadas.
        let mut piezas = Vec::new();
        let mut vistos: FxHashSet<IVec3> = FxHashSet::default();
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
        let mut semillas = Vec::new();
        for pieza in fragmentar(piezas) {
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
        // Todo lo que quedó sin camino hasta el suelo (aunque la rejilla lo
        // diera por apoyado en el borde de su región) cae en pedazos.
        soltar_islas(w, semillas, out, dirty);

        // 3) Lo que quedó en pie es la nueva referencia de la zona: no se vuelve
        // a juzgar contra el edificio que ya no está (ni contra sus escombros).
        let nueva = medir(w, z);
        // La carga que sigue encima de la franja caída (colgando de las
        // vecinas) pasa a ellas; si lo de arriba se cayó, no pasa nada.
        let colgando = nueva
            .capas
            .get((y + FRANJA - nueva.y0).max(0) as usize)
            .filter(|_| y + FRANJA >= nueva.y0)
            .map(|c| c.carga)
            .unwrap_or(0.0);
        if let Some(e) = self.zonas.get_mut(&z) {
            e.referencia = nueva;
            e.aportes.clear();
            e.multiplicador = 1.0;
        }
        for v in vecinas {
            if let Some(e) = self.zonas.get_mut(&v) {
                let propia = e
                    .referencia
                    .capas
                    .get((y - e.referencia.y0).max(0) as usize)
                    .map(|c| c.carga)
                    .unwrap_or(0.0);
                if propia > 0.0 {
                    let aporte = 0.25 * colgando / propia;
                    let antes = e.aportes.insert(z, aporte).unwrap_or(0.0);
                    e.multiplicador = 1.0 + e.aportes.values().sum::<f32>();
                    if aporte > antes + 0.01 {
                        self.eventos.push(Evento {
                            espera: 0.4,
                            zona: v,
                            tipo: Tipo::Evaluar,
                        });
                    }
                }
            }
        }
    }
}

/// Parte las piezas grandes en fragmentos de ~1,5 m (los de abajo primero):
/// un tramo que se derrumba no cae entero como un bloque rígido.
fn fragmentar(piezas: Vec<Vec<IVec3>>) -> Vec<Vec<IVec3>> {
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
                .entry(q.div_euclid(IVec3::splat(celda)))
                .or_default()
                .push(q);
        }
        let mut celdas: Vec<_> = por_celda.into_iter().collect();
        celdas.sort_by_key(|(c, _)| (c.y, c.z, c.x));
        // Cada fragmento debe ser una sola pieza unida: lo que dentro de la
        // celda solo se unía por fuera de ella va por separado.
        for (_, v) in celdas {
            fragmentos.extend(componentes(v));
        }
    }
    fragmentos.sort_by_key(|f| f.iter().map(|q| q.y).min().unwrap_or(0));
    fragmentos
}

/// Separa un conjunto de vóxeles en piezas conectadas (por caras).
fn componentes(voxeles: Vec<IVec3>) -> Vec<Vec<IVec3>> {
    let conjunto: FxHashSet<IVec3> = voxeles.iter().copied().collect();
    let mut vistos: FxHashSet<IVec3> = FxHashSet::default();
    let mut piezas = Vec::new();
    for p in voxeles {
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
                if conjunto.contains(&r) && vistos.insert(r) {
                    pieza.push(r);
                }
            }
        }
        piezas.push(pieza);
    }
    piezas
}

/// Suelta (en fragmentos) las islas sin camino al suelo que tocan las semillas.
fn soltar_islas(
    w: &mut World,
    mut semillas: Vec<IVec3>,
    out: &mut ExplosionResult,
    dirty: &mut FxHashSet<IVec3>,
) {
    semillas.sort_by_key(|q| (q.y, q.z, q.x));
    semillas.dedup();
    semillas.retain(|q| w.get(*q).is_solid());
    let islas = w.unsupported_groups(&semillas);
    for f in fragmentar(islas) {
        out.debris.push(w.detach(f, dirty));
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
                if m.es_construccion() && w.get(p - IVec3::Y).sostiene() {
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
                if m.es_construccion() {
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
/// Lado de las celdas del cálculo de apoyo, en vóxeles (≈25 cm). El apoyo se
/// calcula por celdas y no por vóxel: a 6,25 cm son 64 veces menos casillas.
const CELDA: i32 = {
    let c = (0.25 / VOXEL_SIZE + 0.5) as i32;
    if c < 1 { 1 } else { c }
};

/// Materiales del entorno de un colapso, por celdas de [`CELDA`] vóxeles.
struct Rejilla {
    /// Esquina (en vóxeles) de la celda 0.
    min: IVec3,
    /// Tamaño en celdas.
    dim: IVec3,
    mat: Vec<Material>,
    /// Columnas (x, z) de la capa de abajo que se apoyan en algo de afuera.
    apoyada_abajo: Vec<bool>,
}

impl Rejilla {
    fn new(w: &World, min: IVec3, max: IVec3) -> Self {
        let dim = ((max - min + IVec3::splat(CELDA)) / CELDA).max(IVec3::ONE);
        let n = (dim.x * dim.y * dim.z) as usize;
        let mut r = Rejilla {
            min,
            dim,
            mat: vec![Material::Aire; n],
            apoyada_abajo: vec![false; (dim.x * dim.z) as usize],
        };
        // Lo que hay justo debajo de la región.
        let y = min.y - 1;
        for z in 0..dim.z * CELDA {
            for x in 0..dim.x * CELDA {
                if w.get(IVec3::new(min.x + x, y, min.z + z)).sostiene() {
                    r.apoyada_abajo[(x / CELDA + dim.x * (z / CELDA)) as usize] = true;
                }
            }
        }
        r.llenar(w, min, r.max_voxel());
        r
    }

    fn max_voxel(&self) -> IVec3 {
        self.min + self.dim * CELDA - IVec3::ONE
    }

    fn indice(&self, c: IVec3) -> usize {
        (c.x + self.dim.x * (c.z + self.dim.z * c.y)) as usize
    }

    fn celda_de(&self, p: IVec3) -> Option<IVec3> {
        let c = (p - self.min).div_euclid(IVec3::splat(CELDA));
        (c.cmpge(IVec3::ZERO).all() && c.cmplt(self.dim).all()).then_some(c)
    }

    /// Vuelve a leer del mundo las celdas que tocan la caja `[lo, hi]` (vóxeles).
    /// Lee chunk por chunk, sin buscar en el mapa de chunks por cada vóxel.
    fn llenar(&mut self, w: &World, lo: IVec3, hi: IVec3) {
        let (Some(c0), Some(c1)) = (
            self.celda_de(lo.max(self.min)),
            self.celda_de(hi.min(self.max_voxel())),
        ) else {
            return;
        };
        for cy in c0.y..=c1.y {
            for cz in c0.z..=c1.z {
                for cx in c0.x..=c1.x {
                    let i = self.indice(IVec3::new(cx, cy, cz));
                    self.mat[i] = Material::Aire;
                }
            }
        }
        let v0 = self.min + c0 * CELDA;
        let v1 = self.min + c1 * CELDA + IVec3::splat(CELDA - 1);
        let cs = crate::CHUNK_SIZE;
        let k0 = v0.div_euclid(IVec3::splat(cs));
        let k1 = v1.div_euclid(IVec3::splat(cs));
        for ky in k0.y..=k1.y {
            for kz in k0.z..=k1.z {
                for kx in k0.x..=k1.x {
                    let k = IVec3::new(kx, ky, kz);
                    let Some(ch) = w.chunk(k) else { continue };
                    let base = k * cs;
                    let a = (v0 - base).max(IVec3::ZERO);
                    let b = (v1 - base).min(IVec3::splat(cs - 1));
                    for ly in a.y..=b.y {
                        for lz in a.z..=b.z {
                            for lx in a.x..=b.x {
                                let l = IVec3::new(lx, ly, lz);
                                let m = ch.get(l);
                                if !m.is_solid() || m == Material::Escombro {
                                    continue;
                                }
                                let c = (base + l - self.min) / CELDA;
                                let i = self.indice(c);
                                let actual = self.mat[i];
                                if m.is_ground() || !actual.is_solid() {
                                    self.mat[i] = m;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Propaga el apoyo desde el terreno y los bordes de la región. Cada celda
    /// recibe un valor: > 0 se sostiene, <= 0 cae.
    fn propagar(&self) -> Vec<i32> {
        let dim = self.dim;
        let n = self.mat.len();
        let mat = &self.mat;
        let paso_m = CELDA as f32 * VOXEL_SIZE;
        // Construcción que hay encima de cada celda en su columna: un voladizo
        // con pisos encima vuela mucho menos que una losa de techo.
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
            let carga = 1.0 + encima[j] as f32 * paso_m / METROS_POR_VUELO;
            ((APOYO as f32 * paso_m * carga / m.span_m().max(0.1)).ceil() as i32).max(1)
        };
        let mut val = vec![0i32; n];
        let mut cubetas: Vec<Vec<u32>> = vec![Vec::new(); (APOYO + 1) as usize];
        for y in 0..dim.y {
            for z in 0..dim.z {
                for x in 0..dim.x {
                    let i = (x + dim.x * (z + dim.z * y)) as usize;
                    let m = mat[i];
                    if !m.is_solid() {
                        continue;
                    }
                    let borde = x == 0 || z == 0 || x == dim.x - 1 || z == dim.z - 1;
                    let fuera_abajo = y == 0 && self.apoyada_abajo[(x + dim.x * z) as usize];
                    if m.is_ground() || borde || fuera_abajo {
                        val[i] = APOYO;
                        cubetas[APOYO as usize].push(i as u32);
                    }
                }
            }
        }
        let (sx, sz) = (1i32, dim.x);
        let sy = dim.x * dim.z;
        for v in (1..=APOYO).rev() {
            while let Some(i) = cubetas[v as usize].pop() {
                let i = i as i32;
                if val[i as usize] != v {
                    continue;
                }
                let (x, z, y) = (i % dim.x, (i / dim.x) % dim.z, i / sy);
                let vecinos = [
                    (x + 1 < dim.x, sx, 0),
                    (x > 0, -sx, 0),
                    (z + 1 < dim.z, sz, 0),
                    (z > 0, -sz, 0),
                    (y + 1 < dim.y, sy, 1),
                    (y > 0, -sy, -1),
                ];
                for (dentro, d, vertical) in vecinos {
                    if !dentro {
                        continue;
                    }
                    let j = (i + d) as usize;
                    let m = mat[j];
                    if !m.is_solid() || m.is_ground() {
                        continue;
                    }
                    // Hacia arriba sin pérdida (apoyado); de lado según el vuelo;
                    // colgando hacia abajo cuesta el triple.
                    let nv = match vertical {
                        1 => v,
                        // Colgar trabaja a tracción: el ladrillo, el vidrio o la
                        // tierra no aguantan colgados; el concreto armado, la
                        // madera y el metal sí, a un costo alto.
                        -1 if !m.resiste_traccion() => continue,
                        -1 => v - 3 * costo(m, j),
                        _ => v - costo(m, j),
                    };
                    if nv > val[j] {
                        val[j] = nv;
                        cubetas[nv.max(0) as usize].push(j as u32);
                    }
                }
            }
        }
        for (i, m) in mat.iter().enumerate() {
            if !m.is_solid() || m.is_ground() {
                val[i] = 0;
            }
        }
        val
    }

    /// Valor de apoyo del vóxel `p`.
    #[cfg(test)]
    fn valor(&self, vals: &[i32], p: IVec3) -> i32 {
        self.celda_de(p).map(|c| vals[self.indice(c)]).unwrap_or(0)
    }

    /// Vóxeles de construcción de la celda `i`.
    fn voxeles(&self, w: &World, i: usize, out: &mut Vec<IVec3>) {
        let i = i as i32;
        let c = IVec3::new(
            i % self.dim.x,
            i / (self.dim.x * self.dim.z),
            (i / self.dim.x) % self.dim.z,
        );
        let base = self.min + c * CELDA;
        for y in 0..CELDA {
            for z in 0..CELDA {
                for x in 0..CELDA {
                    let p = base + IVec3::new(x, y, z);
                    let m = w.get(p);
                    if m.es_construccion() {
                        out.push(p);
                    }
                }
            }
        }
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
        let rej = Rejilla::new(
            &w,
            IVec3::new(-v(4.0), 1, -v(4.0)),
            IVec3::new(v(14.0), alto + g + 1, v(6.0)),
        );
        let vals = rej.propagar();
        let medio = IVec3::new(v(4.0), alto + 1, v(1.0));
        assert!(
            rej.valor(&vals, medio) <= 0,
            "el centro de una losa de ladrillo de 8 m no se sostiene solo por vuelo"
        );
        let cerca = IVec3::new(v(0.5), alto + 1, v(1.0));
        assert!(rej.valor(&vals, cerca) > 0, "junto al muro sí");
    }

    #[test]
    fn nada_queda_flotando() {
        // Casa alargada de 24 × 6 m y 2 pisos: volar la planta baja de punta a
        // punta. Lo de arriba no puede quedar en el aire.
        let v = |m: f32| (m / VOXEL_SIZE).round() as i32;
        let mut w = World::new();
        w.fill_box(
            IVec3::new(-v(10.0), 0, -v(10.0)),
            IVec3::new(v(40.0), 0, v(20.0)),
            Material::RocaBase,
        );
        let (o, largo, ancho, g, piso) = (
            IVec3::new(v(4.0), 1, v(4.0)),
            v(24.0),
            v(6.0),
            v(0.25),
            v(3.0),
        );
        for p in 0..2 {
            let y0 = o.y + p * piso;
            w.fill_box(
                IVec3::new(o.x, y0, o.z),
                IVec3::new(o.x + largo - 1, y0 + g - 1, o.z + ancho - 1),
                Material::Concreto,
            );
            let (ya, yb) = (y0 + g, y0 + piso - 1);
            for (a, b) in [
                (
                    IVec3::new(o.x, ya, o.z),
                    IVec3::new(o.x + largo - 1, yb, o.z + g - 1),
                ),
                (
                    IVec3::new(o.x, ya, o.z + ancho - g),
                    IVec3::new(o.x + largo - 1, yb, o.z + ancho - 1),
                ),
                (
                    IVec3::new(o.x, ya, o.z),
                    IVec3::new(o.x + g - 1, yb, o.z + ancho - 1),
                ),
                (
                    IVec3::new(o.x + largo - g, ya, o.z),
                    IVec3::new(o.x + largo - 1, yb, o.z + ancho - 1),
                ),
            ] {
                w.fill_box(a, b, Material::Ladrillo);
            }
        }
        w.fill_box(
            IVec3::new(o.x, o.y + 2 * piso, o.z),
            IVec3::new(o.x + largo - 1, o.y + 2 * piso + g - 1, o.z + ancho - 1),
            Material::Concreto,
        );
        let mut e = Estructuras::new();
        let mut x = 0.0;
        while x <= 24.0 {
            for zz in [0.0, 6.0] {
                e.explotar(
                    &mut w,
                    Explosion {
                        center: Vec3::new(
                            (o.x + v(x)) as f32,
                            (o.y + v(1.5)) as f32,
                            (o.z + v(zz)) as f32,
                        ),
                        radius: 1.6 / VOXEL_SIZE,
                        power: 6,
                    },
                );
            }
            x += 2.0;
        }
        simular(&mut e, &mut w, 15.0);
        // Ningún vóxel de construcción sin camino hasta la roca.
        let mut todos = Vec::new();
        for y in o.y..o.y + 2 * piso + g {
            for z in o.z - 2..o.z + ancho + 2 {
                for x in o.x - 2..o.x + largo + 2 {
                    let p = IVec3::new(x, y, z);
                    if w.get(p).is_solid() && !w.get(p).is_ground() {
                        todos.push(p);
                    }
                }
            }
        }
        let flotando: usize = w.unsupported_groups(&todos).iter().map(Vec::len).sum();
        assert_eq!(flotando, 0, "{flotando} vóxeles quedaron flotando");
    }

    #[test]
    fn una_grieta_que_corta_la_columna_suelta_la_losa() {
        let v = |m: f32| (m / VOXEL_SIZE).round() as i32;
        let mut w = World::new();
        w.fill_box(
            IVec3::new(-v(4.0), 0, -v(4.0)),
            IVec3::new(v(8.0), 0, v(8.0)),
            Material::RocaBase,
        );
        // Columna de 25 cm y 2 m con una losa de 2 × 2 m encima.
        let c = IVec3::new(v(1.0), 1, v(1.0));
        w.fill_box(
            c,
            c + IVec3::new(v(0.25) - 1, v(2.0), v(0.25) - 1),
            Material::Ladrillo,
        );
        let arriba = c.y + v(2.0) + 1;
        w.fill_box(
            IVec3::new(0, arriba, 0),
            IVec3::new(v(2.0), arriba + v(0.25), v(2.0)),
            Material::Concreto,
        );
        let mut e = Estructuras::new();
        let mut out = ExplosionResult::default();
        let mut dirty = FxHashSet::default();
        for _ in 0..400 {
            e.agrietar(&mut w, zona_de(c), c.y, &mut out, &mut dirty);
        }
        let caja = (
            IVec3::new(-2, 0, -2),
            IVec3::new(v(3.0), arriba + v(1.0), v(3.0)),
        );
        assert_eq!(
            w.floating_count(caja.0, caja.1),
            0,
            "la losa quedó flotando"
        );
        assert!(!out.debris.is_empty(), "la losa cae");
    }

    #[test]
    fn cada_fragmento_es_una_sola_pieza() {
        // Una "U" grande: dentro de una celda de 1,5 m sus dos brazos solo se
        // unen por fuera de la celda.
        let c = (1.5 / VOXEL_SIZE) as i32;
        let mut u = Vec::new();
        for y in 0..c * 2 {
            u.push(IVec3::new(0, y, 0));
            u.push(IVec3::new(c - 2, y, 0));
        }
        for x in 0..c - 1 {
            u.push(IVec3::new(x, c * 2, 0));
        }
        for f in fragmentar(vec![u]) {
            assert_eq!(componentes(f.clone()).len(), 1, "fragmento partido en dos");
        }
    }
}
