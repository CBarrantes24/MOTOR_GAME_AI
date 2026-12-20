//! Conversión de datos reales a vóxeles.

use crate::datos::{Elemento, Elevacion, Osm, Punto, Terrarium, Zona};
use glam::{IVec3, Vec2};
use motor_voxel::{Material, VOXEL_SIZE, World, vox, vox1};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Elemento de escena: un lugar real descargado con `motor mapa descargar`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MapaReal {
    /// Carpeta con `mapa.json`, `osm.json` y `dem/` (relativa a donde se
    /// ejecuta el motor, o absoluta).
    pub carpeta: String,
    /// Metros reales por metro de juego en horizontal (2 = mapa a la mitad).
    #[serde(default = "uno")]
    pub escala_horizontal: f32,
    /// Exageración del relieve (1 = real).
    #[serde(default = "uno")]
    pub escala_vertical: f32,
}

fn uno() -> f32 {
    1.0
}

/// Grosor de la capa de suelo bajo la superficie (2 m). Debajo hay roca
/// base indestructible que ancla todo lo construido.
const SUELO: i32 = (2.0 / VOXEL_SIZE) as i32;
/// Altura de un piso (2,75 m).
const PISO: i32 = (2.75 / VOXEL_SIZE) as i32;
/// Grosor de muros, losas y techos (25 cm).
const GROSOR: i32 = (0.25 / VOXEL_SIZE) as i32;

/// Cuadrícula del mapa en vóxeles.
pub(crate) struct Plano {
    pub ancho: i32,
    pub fondo: i32,
    pub alturas: Vec<i32>,
    /// Material de la superficie por columna.
    pub superficie: Vec<Material>,
    /// Columnas ocupadas por calles (para puertas y punto de inicio).
    pub calle: Vec<bool>,
    zona: Zona,
    vox_por_grado: (f64, f64),
}

impl Plano {
    fn idx(&self, x: i32, z: i32) -> usize {
        (z.clamp(0, self.fondo - 1) * self.ancho + x.clamp(0, self.ancho - 1)) as usize
    }
    pub fn altura(&self, x: i32, z: i32) -> i32 {
        self.alturas[self.idx(x, z)]
    }
    fn dentro(&self, x: i32, z: i32) -> bool {
        x >= 0 && z >= 0 && x < self.ancho && z < self.fondo
    }
    /// Lon/lat a coordenadas de vóxel (x hacia el este, z hacia el sur).
    fn a_voxel(&self, p: Punto) -> Vec2 {
        Vec2::new(
            ((p.lon - self.zona.oeste) * self.vox_por_grado.0) as f32,
            ((self.zona.norte - p.lat) * self.vox_por_grado.1) as f32,
        )
    }
}

/// Resumen de lo construido.
#[derive(Debug, Default, Serialize)]
pub struct Resumen {
    pub ancho_voxeles: i32,
    pub fondo_voxeles: i32,
    pub desnivel_m: f32,
    pub edificios: usize,
    pub calles: usize,
    pub rios: usize,
    pub zonas_verdes: usize,
}

impl MapaReal {
    fn cargar(&self) -> Result<(Zona, Osm, Terrarium), String> {
        let dir = Path::new(&self.carpeta);
        let meta: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("mapa.json")).map_err(|e| {
                format!(
                    "no se encontró {}/mapa.json ({e}); descárgalo con `motor mapa descargar {}`",
                    self.carpeta, self.carpeta
                )
            })?,
        )
        .map_err(|e| e.to_string())?;
        let zona: Zona =
            serde_json::from_value(meta["zona"].clone()).map_err(|e| format!("mapa.json: {e}"))?;
        let zoom = meta["zoom_elevacion"]
            .as_u64()
            .unwrap_or(crate::descarga::ZOOM_DEM as u64) as u32;
        let osm = Osm::leer(&dir.join("osm.json"))?;
        let dem = Terrarium::leer(&dir.join("dem"), &zona, zoom)?;
        Ok((zona, osm, dem))
    }

    pub fn validar(&self) -> Result<(), String> {
        if !(0.25..=8.0).contains(&self.escala_horizontal)
            || !(0.1..=4.0).contains(&self.escala_vertical)
        {
            return Err(
                "escala_horizontal debe estar entre 0,25 y 8, y escala_vertical entre 0,1 y 4"
                    .into(),
            );
        }
        let dir = Path::new(&self.carpeta);
        for f in ["mapa.json", "osm.json"] {
            if !dir.join(f).exists() {
                return Err(format!(
                    "falta {}/{f}; descarga la zona con `motor mapa descargar {}`",
                    self.carpeta, self.carpeta
                ));
            }
        }
        Ok(())
    }

    /// Construye la zona en `w`. Devuelve el resumen y un punto de inicio
    /// (vóxeles) sobre la calle más cercana al centro.
    pub fn construir(&self, w: &mut World) -> Result<(Resumen, [f32; 3]), String> {
        let (zona, osm, dem) = self.cargar()?;
        let (plano, resumen) = construir_con(
            w,
            &zona,
            &osm,
            &dem,
            self.escala_horizontal,
            self.escala_vertical,
        );
        Ok((resumen, inicio(&plano, w)))
    }

    /// Tamaño en vóxeles (ancho, fondo) sin construir nada.
    pub fn tamano(&self) -> Result<(u32, u32), String> {
        let (zona, _, _) = self.cargar()?;
        let vox_m = VOXEL_SIZE as f64 * self.escala_horizontal as f64;
        let (a, f) = zona.tamano_m();
        Ok(((a / vox_m).round() as u32, (f / vox_m).round() as u32))
    }
}

fn inicio(plano: &Plano, w: &World) -> [f32; 3] {
    let (cx, cz) = (plano.ancho / 2, plano.fondo / 2);
    for r in 0..plano.ancho.max(plano.fondo) {
        // Solo el borde del anillo de radio r (no el cuadrado entero).
        let borde = (-r..=r)
            .flat_map(|d| [(d, -r), (d, r)])
            .chain((-r + 1..r).flat_map(|d| [(-r, d), (r, d)]));
        for (dx, dz) in borde {
            {
                let (x, z) = (cx + dx, cz + dz);
                if plano.dentro(x, z) && plano.calle[plano.idx(x, z)] {
                    let y = plano.altura(x, z) + 1;
                    let libre = (0..vox(2.0)).all(|k| !w.get(IVec3::new(x, y + k, z)).is_solid());
                    if libre {
                        return [x as f32 + 0.5, y as f32, z as f32 + 0.5];
                    }
                }
            }
        }
    }
    [cx as f32, (plano.altura(cx, cz) + 2) as f32, cz as f32]
}

fn hash(a: i64, b: i64) -> u64 {
    let mut h = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 31;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 29)
}

/// Celdas dentro de un polígono (vóxeles), por barrido de filas.
fn rasterizar(poligono: &[Vec2], ancho: i32, fondo: i32) -> Vec<(i32, i32)> {
    let mut celdas = Vec::new();
    if poligono.len() < 3 {
        return celdas;
    }
    let (mut z0, mut z1) = (f32::MAX, f32::MIN);
    for p in poligono {
        z0 = z0.min(p.y);
        z1 = z1.max(p.y);
    }
    let mut cortes = Vec::new();
    for z in (z0.floor() as i32).max(0)..=(z1.ceil() as i32).min(fondo - 1) {
        let zc = z as f32 + 0.5;
        cortes.clear();
        for i in 0..poligono.len() {
            let (a, b) = (poligono[i], poligono[(i + 1) % poligono.len()]);
            if (a.y <= zc) != (b.y <= zc) {
                cortes.push(a.x + (zc - a.y) / (b.y - a.y) * (b.x - a.x));
            }
        }
        cortes.sort_by(|a, b| a.total_cmp(b));
        for par in cortes.chunks(2) {
            if let [xa, xb] = par {
                let (xa, xb) = ((xa - 0.5).ceil() as i32, (xb - 0.5).floor() as i32);
                for x in xa.max(0)..=xb.min(ancho - 1) {
                    celdas.push((x, z));
                }
            }
        }
    }
    celdas
}

/// Celdas a menos de `radio` de una polilínea.
fn franja(linea: &[Vec2], radio: f32, ancho: i32, fondo: i32, mut f: impl FnMut(i32, i32)) {
    for seg in linea.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let (lo, hi) = (
            a.min(b) - Vec2::splat(radio + 1.0),
            a.max(b) + Vec2::splat(radio + 1.0),
        );
        let ab = b - a;
        let len2 = ab.length_squared().max(1e-6);
        for z in (lo.y.floor() as i32).max(0)..=(hi.y.ceil() as i32).min(fondo - 1) {
            for x in (lo.x.floor() as i32).max(0)..=(hi.x.ceil() as i32).min(ancho - 1) {
                let p = Vec2::new(x as f32 + 0.5, z as f32 + 0.5);
                let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
                if (a + ab * t).distance(p) <= radio {
                    f(x, z);
                }
            }
        }
    }
}

/// Ancho de calle en metros según el tipo de vía de OSM.
fn ancho_via(tipo: &str) -> Option<(f32, Material)> {
    Some(match tipo {
        "motorway" | "trunk" => (14.0, Material::Asfalto),
        "primary" => (11.0, Material::Asfalto),
        "secondary" => (9.0, Material::Asfalto),
        "tertiary" => (7.5, Material::Asfalto),
        "residential" | "unclassified" | "living_street" | "road" => (6.0, Material::Asfalto),
        "service" => (4.0, Material::Asfalto),
        "pedestrian" => (5.0, Material::Concreto),
        "footway" | "steps" | "path" | "cycleway" | "corridor" => (2.2, Material::Concreto),
        "track" => (3.0, Material::Tierra),
        _ => return None,
    })
}

pub(crate) fn construir_con(
    w: &mut World,
    zona: &Zona,
    osm: &Osm,
    dem: &dyn Elevacion,
    escala_h: f32,
    escala_v: f32,
) -> (Plano, Resumen) {
    let (mx, mz) = zona.metros_por_grado();
    let vox_m = VOXEL_SIZE as f64 * escala_h as f64;
    let (ancho_m, fondo_m) = zona.tamano_m();
    let (ancho, fondo) = (
        (ancho_m / vox_m).round() as i32,
        (fondo_m / vox_m).round() as i32,
    );
    let vox_por_grado = (mx / vox_m, mz / vox_m);

    // 1) Terreno: muestrear el relieve cada K vóxeles (el modelo de
    // elevación tiene ~5 m por píxel) e interpolar entre muestras.
    const K: i32 = 4;
    let (gx, gz) = (ancho / K + 2, fondo / K + 2);
    let mut rejilla = vec![0.0f64; (gx * gz) as usize];
    for j in 0..gz {
        let lat = zona.norte - ((j * K) as f64 + 0.5) / vox_por_grado.1;
        for i in 0..gx {
            let lon = zona.oeste + ((i * K) as f64 + 0.5) / vox_por_grado.0;
            rejilla[(j * gx + i) as usize] = dem.altura(lat, lon);
        }
    }
    let mut metros = vec![0.0f64; (ancho * fondo) as usize];
    let (mut hmin, mut hmax) = (f64::MAX, f64::MIN);
    for z in 0..fondo {
        let (j, fz) = ((z / K) as usize, (z % K) as f64 / K as f64);
        for x in 0..ancho {
            let (i, fx) = ((x / K) as usize, (x % K) as f64 / K as f64);
            let g = |a: usize, b: usize| rejilla[b * gx as usize + a];
            let h = (g(i, j) * (1.0 - fx) + g(i + 1, j) * fx) * (1.0 - fz)
                + (g(i, j + 1) * (1.0 - fx) + g(i + 1, j + 1) * fx) * fz;
            hmin = hmin.min(h);
            hmax = hmax.max(h);
            metros[(z * ancho + x) as usize] = h;
        }
    }
    let alturas: Vec<i32> = metros
        .iter()
        .map(|h| SUELO + 1 + ((h - hmin) * escala_v as f64 / VOXEL_SIZE as f64).round() as i32)
        .collect();
    let mut plano = Plano {
        ancho,
        fondo,
        alturas,
        superficie: vec![Material::Vegetacion; (ancho * fondo) as usize],
        calle: vec![false; (ancho * fondo) as usize],
        zona: *zona,
        vox_por_grado,
    };
    let mut resumen = Resumen {
        ancho_voxeles: ancho,
        fondo_voxeles: fondo,
        desnivel_m: (hmax - hmin) as f32,
        ..Default::default()
    };

    // 2) Agua, zonas verdes y calles cambian la superficie (antes de construir).
    let mut arboles: Vec<(i32, i32, u64)> = Vec::new();
    for e in &osm.elements {
        let es_verde = matches!(e.tag("natural"), Some("wood" | "scrub" | "grassland"))
            || matches!(
                e.tag("landuse"),
                Some(
                    "grass"
                        | "forest"
                        | "meadow"
                        | "recreation_ground"
                        | "cemetery"
                        | "village_green"
                )
            )
            || matches!(e.tag("leisure"), Some("park" | "garden" | "playground"));
        if es_verde {
            resumen.zonas_verdes += 1;
            let densidad =
                if matches!(e.tag("natural"), Some("wood")) || e.tag("landuse") == Some("forest") {
                    60
                } else {
                    10
                };
            for anillo in e.anillos() {
                let pol: Vec<Vec2> = anillo.iter().map(|p| plano.a_voxel(*p)).collect();
                for (x, z) in rasterizar(&pol, ancho, fondo) {
                    let i = plano.idx(x, z);
                    plano.superficie[i] = Material::Vegetacion;
                    let h = hash(x as i64 * 7919 + z as i64, e.id);
                    let paso = vox1(1.5);
                    if x % paso == 0 && z % paso == 0 && h % 100 < densidad {
                        arboles.push((x, z, h));
                    }
                }
            }
        }
    }
    for e in &osm.elements {
        if let Some(tipo) = e.tag("highway")
            && let Some((m, material)) = ancho_via(tipo)
            && e.tipo == "way"
            && !matches!(e.tag("tunnel"), Some("yes"))
        {
            resumen.calles += 1;
            let linea: Vec<Vec2> = e.geometry.iter().map(|p| plano.a_voxel(*p)).collect();
            let radio = m / (2.0 * VOXEL_SIZE * escala_h);
            let (a, f) = (ancho, fondo);
            let mut marcar = Vec::new();
            franja(&linea, radio, a, f, |x, z| marcar.push((x, z)));
            for (x, z) in marcar {
                let i = plano.idx(x, z);
                // Una vía peatonal no pisa una calle de asfalto.
                if !(plano.calle[i] && material != Material::Asfalto) {
                    plano.superficie[i] = material;
                }
                plano.calle[i] = true;
            }
        }
    }
    let mut cauces = Vec::new();
    for e in &osm.elements {
        let ancho_rio = match e.tag("waterway") {
            Some("river") => Some(14.0),
            Some("canal") => Some(8.0),
            Some("stream" | "ditch" | "drain") => Some(3.0),
            _ => None,
        };
        if let Some(m) = ancho_rio
            && e.tipo == "way"
            && e.tag("tunnel").is_none()
        {
            resumen.rios += 1;
            let linea: Vec<Vec2> = e.geometry.iter().map(|p| plano.a_voxel(*p)).collect();
            franja(
                &linea,
                m / (2.0 * VOXEL_SIZE * escala_h),
                ancho,
                fondo,
                |x, z| cauces.push((x, z)),
            );
        }
        if e.tag("natural") == Some("water") {
            for anillo in e.anillos() {
                let pol: Vec<Vec2> = anillo.iter().map(|p| plano.a_voxel(*p)).collect();
                cauces.extend(rasterizar(&pol, ancho, fondo));
            }
        }
    }

    // 3) Llenar columnas: roca base, suelo y superficie. Cada bloque de
    // 32×32 columnas se llena aparte (en paralelo) escribiendo directo en
    // sus chunks.
    let cs = motor_voxel::CHUNK_SIZE;
    let mut bloques = Vec::new();
    for tz in 0..(fondo + cs - 1) / cs {
        for tx in 0..(ancho + cs - 1) / cs {
            let (x0, z0) = (tx * cs, tz * cs);
            let (x1, z1) = ((x0 + cs).min(ancho), (z0 + cs).min(fondo));
            let (mut ymin, mut ymax) = (i32::MAX, i32::MIN);
            let mut mats = vec![Material::Tierra, Material::RocaBase];
            for z in z0..z1 {
                for x in x0..x1 {
                    let h = plano.altura(x, z);
                    let sup = plano.superficie[plano.idx(x, z)];
                    if !mats.contains(&sup) {
                        mats.push(sup);
                    }
                    let borde = x == 0 || z == 0 || x == ancho - 1 || z == fondo - 1;
                    ymin = ymin.min(if borde { 1 } else { h - SUELO });
                    ymax = ymax.max(h);
                }
            }
            for cy in ymin.div_euclid(cs)..=ymax.div_euclid(cs) {
                let key = IVec3::new(tx, cy, tz);
                let previo = w.take_chunk(key);
                bloques.push((key, previo, mats.clone()));
            }
        }
    }
    let llenos: Vec<(IVec3, motor_voxel::Chunk)> = {
        use rayon::prelude::*;
        let plano = &plano;
        bloques
            .into_par_iter()
            .map(|(key, previo, mats)| {
                let mut chunk = previo.unwrap_or_default();
                chunk.reserve(&mats);
                let (x0, y0, z0) = (key.x * cs, key.y * cs, key.z * cs);
                let y1 = y0 + cs - 1;
                for z in z0..(z0 + cs).min(fondo) {
                    for x in x0..(x0 + cs).min(ancho) {
                        let i = plano.idx(x, z);
                        let h = plano.alturas[i];
                        let borde = x == 0 || z == 0 || x == ancho - 1 || z == fondo - 1;
                        // Borde del mapa: pared de tierra hasta el fondo, para
                        // que no se vea hueco por los lados.
                        let tramos = [
                            (
                                if borde { 1 } else { h - SUELO + 1 },
                                h - 1,
                                Material::Tierra,
                            ),
                            (h - SUELO, h - SUELO, Material::RocaBase),
                            (h, h, plano.superficie[i]),
                        ];
                        let (lx, lz) = (x - x0, z - z0);
                        for (a, b, m) in tramos {
                            let (a, b) = (a.max(y0), b.min(y1));
                            if a <= b {
                                chunk.fill_local(
                                    IVec3::new(lx, a - y0, lz),
                                    IVec3::new(lx, b - y0, lz),
                                    m,
                                );
                            }
                        }
                    }
                }
                (key, chunk)
            })
            .collect()
    };
    for (k, c) in llenos {
        w.put_chunk(k, Some(c));
    }
    // Cauces: 1,5 m de profundidad.
    for (x, z) in cauces {
        let h = plano.altura(x, z);
        let fondo_cauce = h - vox(1.5);
        w.fill_box(
            IVec3::new(x, fondo_cauce + 1, z),
            IVec3::new(x, h, z),
            Material::Aire,
        );
        w.set(IVec3::new(x, fondo_cauce, z), Material::Tierra);
        let i = plano.idx(x, z);
        plano.calle[i] = false;
    }

    // 4) Edificios.
    for e in &osm.elements {
        if e.tags.contains_key("building") && !matches!(e.tag("building"), Some("roof" | "no")) {
            for anillo in e.anillos() {
                if construir_edificio(w, &plano, e, anillo, escala_h) {
                    resumen.edificios += 1;
                }
            }
        }
    }

    // 5) Árboles (donde no quedó un edificio encima).
    for (x, z, h) in arboles {
        let y = plano.altura(x, z) + 1;
        if plano.calle[plano.idx(x, z)] || w.get(IVec3::new(x, y, z)).is_solid() {
            continue;
        }
        // Tronco de 1,5 a 3 m y copa de 0,5 a 1 m de radio.
        let alto = vox(1.5 + (h % 7) as f32 * 0.25);
        let r = vox1(0.5 + (h / 7 % 3) as f32 * 0.25);
        w.fill_box(
            IVec3::new(x, y, z),
            IVec3::new(x + GROSOR - 1, y + alto, z + GROSOR - 1),
            Material::Madera,
        );
        let c = IVec3::new(x, y + alto, z);
        w.fill_box(
            c - IVec3::new(r, 1, r),
            c + IVec3::new(r, r + 1, r),
            Material::Vegetacion,
        );
    }
    (plano, resumen)
}

fn pisos(e: &Elemento) -> i32 {
    if let Some(n) = e
        .tag("building:levels")
        .and_then(|v| v.trim().parse::<f32>().ok())
    {
        return (n.round() as i32).clamp(1, 60);
    }
    if let Some(h) = e
        .tag("height")
        .and_then(|v| v.trim_end_matches(" m").trim().parse::<f32>().ok())
    {
        return ((h / 2.9).round() as i32).clamp(1, 60);
    }
    // Sin dato: casas de 1 a 4 pisos, como en los barrios de ladera.
    match hash(e.id, 3) % 10 {
        0..=1 => 1,
        2..=5 => 2,
        6..=8 => 3,
        _ => 4,
    }
}

fn construir_edificio(
    w: &mut World,
    plano: &Plano,
    e: &Elemento,
    anillo: &[Punto],
    escala_h: f32,
) -> bool {
    let pol: Vec<Vec2> = anillo.iter().map(|p| plano.a_voxel(*p)).collect();
    let celdas = rasterizar(&pol, plano.ancho, plano.fondo);
    // Menos de 1 m² no es un edificio que se pueda construir.
    if (celdas.len() as f32) < 1.0 / (VOXEL_SIZE * VOXEL_SIZE) {
        return false;
    }
    let dentro: std::collections::HashSet<(i32, i32)> = celdas.iter().copied().collect();
    let base = celdas
        .iter()
        .map(|&(x, z)| plano.altura(x, z))
        .min()
        .unwrap();
    let pisos = pisos(e);
    let alto_piso = ((PISO as f32) / escala_h.max(1.0))
        .round()
        .max(vox(2.0) as f32) as i32;
    let tipo = e.tag("building").unwrap_or("yes");
    let muros = if pisos >= 6
        || matches!(
            tipo,
            "apartments"
                | "commercial"
                | "office"
                | "retail"
                | "hospital"
                | "school"
                | "university"
                | "industrial"
                | "public"
                | "civic"
        ) {
        Material::Concreto
    } else if hash(e.id, 11).is_multiple_of(14) {
        Material::Madera
    } else {
        Material::Ladrillo
    };
    // Celda de muro: a menos de GROSOR del exterior.
    let borde = |x: i32, z: i32| {
        (1..=GROSOR).any(|k| {
            [(k, 0), (-k, 0), (0, k), (0, -k)]
                .iter()
                .any(|(dx, dz)| !dentro.contains(&(x + dx, z + dz)))
        })
    };
    let techo = base + pisos * alto_piso;
    let ventana = vox1(1.5);

    for &(x, z) in &celdas {
        // Terraza: excavar la ladera sobre la base.
        let h = plano.altura(x, z);
        if h > base {
            w.fill_box(
                IVec3::new(x, base + 1, z),
                IVec3::new(x, h, z),
                Material::Aire,
            );
        }
        let es_borde = borde(x, z);
        for p in 0..pisos {
            let y0 = base + p * alto_piso;
            w.fill_box(
                IVec3::new(x, y0, z),
                IVec3::new(x, y0 + GROSOR - 1, z),
                Material::Concreto,
            );
            if es_borde {
                w.fill_box(
                    IVec3::new(x, y0 + GROSOR, z),
                    IVec3::new(x, y0 + alto_piso - 1, z),
                    muros,
                );
                // Ventanas de 0,5 m cada 1,5 m, de 1 m a 2 m de altura.
                if (x + z).rem_euclid(ventana) >= ventana - vox1(0.5) && muros != Material::Madera {
                    w.fill_box(
                        IVec3::new(x, y0 + vox(1.0), z),
                        IVec3::new(x, y0 + vox(2.0) - 1, z),
                        Material::Vidrio,
                    );
                }
            }
        }
        w.fill_box(
            IVec3::new(x, techo, z),
            IVec3::new(x, techo + GROSOR - 1, z),
            Material::Concreto,
        );
    }

    // Puerta: en la celda de borde que da a una calle (o la más baja si no hay).
    let mut mejor: Option<(i32, (i32, i32))> = None;
    for &(x, z) in &celdas {
        if !borde(x, z) {
            continue;
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (ox, oz) = (x + dx, z + dz);
            if dentro.contains(&(ox, oz)) || !plano.dentro(ox, oz) {
                continue;
            }
            let dif = (plano.altura(ox, oz) - base).abs();
            let costo = dif * 4 / GROSOR
                + if plano.calle[plano.idx(ox, oz)] {
                    0
                } else {
                    20
                };
            if mejor.is_none_or(|(c, _)| costo < c) {
                mejor = Some((costo, (x, z)));
            }
        }
    }
    // Escalera entre pisos: el primer tramo recto de 2 m de ancho (dos carriles) que quepa
    // entero dentro, lejos de los muros. Si no cabe, el edificio queda con
    // un solo piso accesible (como tantas casas).
    if pisos >= 2 {
        let ancho = vox(1.0).max(1);
        let largo = alto_piso + 1;
        let libre = |x: i32, z: i32| dentro.contains(&(x, z)) && !borde(x, z);
        let paso = vox(0.5).max(1);
        let mut tramo = None;
        'buscar: for &(x, z) in &celdas {
            if x.rem_euclid(paso) != 0 || z.rem_euclid(paso) != 0 || !libre(x, z) {
                continue;
            }
            for (av, la) in [
                (IVec3::X, IVec3::Z),
                (IVec3::Z, IVec3::NEG_X),
                (IVec3::NEG_X, IVec3::NEG_Z),
                (IVec3::NEG_Z, IVec3::X),
            ] {
                let cabe = (0..largo).all(|k| {
                    (0..2 * ancho).all(|j| {
                        let q = IVec3::new(x, 0, z) + av * k + la * j;
                        libre(q.x, q.z)
                    })
                });
                if cabe {
                    tramo = Some((IVec3::new(x, 0, z), av, la));
                    break 'buscar;
                }
            }
        }
        if let Some((p0, av, la)) = tramo {
            for p in 0..pisos - 1 {
                // Carriles alternos: el tramo de arriba no tapa al de abajo.
                let p0 = p0 + la * ((p % 2) * ancho);
                let pie = IVec3::new(p0.x, base + p * alto_piso + GROSOR, p0.z);
                w.escalera(pie, av, la, ancho, alto_piso, Material::Concreto, GROSOR);
            }
        }
    }
    if let Some((_, (x, z))) = mejor {
        for &(bx, bz) in &celdas {
            // Puerta de ~1 m de ancho y 2 m de alto, atravesando el muro.
            let r = vox(0.5);
            if borde(bx, bz) && (bx - x).abs() <= r && (bz - z).abs() <= r {
                w.fill_box(
                    IVec3::new(bx, base + GROSOR, bz),
                    IVec3::new(bx, base + GROSOR + vox(2.0), bz),
                    Material::Aire,
                );
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zona() -> Zona {
        Zona {
            sur: 6.0,
            oeste: -75.0,
            norte: 6.0005,
            este: -74.9995,
        } // ~55 m x 55 m
    }

    fn osm(json: &str) -> Osm {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn edificio_y_calle_desde_osm() {
        let z = zona();
        // Edificio cuadrado de ~20 m con 3 pisos y una calle al sur.
        let datos = osm(r#"{"elements":[
          {"type":"way","id":1,"tags":{"building":"yes","building:levels":"3"},"geometry":[
            {"lat":6.0004,"lon":-74.99990},{"lat":6.0004,"lon":-74.99972},
            {"lat":6.00022,"lon":-74.99972},{"lat":6.00022,"lon":-74.99990},{"lat":6.0004,"lon":-74.99990}]},
          {"type":"way","id":2,"tags":{"highway":"residential"},"geometry":[
            {"lat":6.00012,"lon":-75.0},{"lat":6.00012,"lon":-74.9995}]}
        ]}"#);
        // Ladera: sube 10 m hacia el norte.
        let dem = |lat: f64, _lon: f64| 1500.0 + (lat - 6.0) / 0.0005 * 10.0;
        let mut w = World::new();
        let (plano, r) = construir_con(&mut w, &z, &datos, &dem, 1.0, 1.0);
        assert_eq!(r.edificios, 1);
        assert_eq!(r.calles, 1);
        assert!((r.desnivel_m - 10.0).abs() < 0.5);
        // La calle es de asfalto.
        let (cx, cz) = (
            plano.ancho / 2,
            ((6.0005 - 6.00012) / 0.0005 * plano.fondo as f64) as i32,
        );
        assert_eq!(
            w.get(IVec3::new(cx, plano.altura(cx, cz), cz)),
            Material::Asfalto
        );
        // El edificio tiene interior hueco y techo a 3 pisos.
        let p = plano.a_voxel(Punto {
            lat: 6.00031,
            lon: -74.99981,
        });
        let (bx, bz) = (p.x as i32, p.y as i32);
        let base = (0..3).map(|d| plano.altura(bx + d, bz)).min().unwrap();
        let col: Vec<Material> = (0..vox(15.0))
            .map(|y| w.get(IVec3::new(bx, y, bz)))
            .collect();
        assert!(col.contains(&Material::Concreto));
        assert!(
            col.iter().filter(|m| **m == Material::Aire).count() > vox(5.0) as usize,
            "interior hueco"
        );
        let _ = base;
        // Inicio: sobre la calle.
        let ini = inicio(&plano, &w);
        let bajo = IVec3::new(ini[0] as i32, ini[1] as i32 - 1, ini[2] as i32);
        assert_eq!(w.get(bajo), Material::Asfalto);
    }

    #[test]
    fn terreno_anclado_a_roca() {
        let z = zona();
        let dem = |_lat: f64, lon: f64| 1600.0 + (lon + 75.0) * 20000.0;
        let mut w = World::new();
        let (plano, _) = construir_con(&mut w, &z, &osm(r#"{"elements":[]}"#), &dem, 1.0, 1.0);
        let (x, zz) = (plano.ancho - 3, 5);
        let h = plano.altura(x, zz);
        assert_eq!(w.get(IVec3::new(x, h - SUELO, zz)), Material::RocaBase);
        assert_eq!(w.get(IVec3::new(x, h + 1, zz)), Material::Aire);
    }

    #[test]
    fn rasteriza_cuadrado() {
        let pol = [
            Vec2::new(1.0, 1.0),
            Vec2::new(5.0, 1.0),
            Vec2::new(5.0, 4.0),
            Vec2::new(1.0, 4.0),
        ];
        assert_eq!(rasterizar(&pol, 100, 100).len(), 4 * 3);
    }
}
