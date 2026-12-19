//! Lectura de los datos descargados: OSM (Overpass JSON) y teselas de elevación.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// Zona geográfica: sur, oeste, norte, este (grados).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Zona {
    pub sur: f64,
    pub oeste: f64,
    pub norte: f64,
    pub este: f64,
}

impl Zona {
    pub fn centro(&self) -> (f64, f64) {
        (
            (self.sur + self.norte) / 2.0,
            (self.oeste + self.este) / 2.0,
        )
    }
    /// Metros por grado de longitud y de latitud en el centro de la zona.
    pub fn metros_por_grado(&self) -> (f64, f64) {
        let lat = self.centro().0.to_radians();
        (111_320.0 * lat.cos(), 110_574.0)
    }
    /// Tamaño en metros (ancho este-oeste, fondo norte-sur).
    pub fn tamano_m(&self) -> (f64, f64) {
        let (mx, mz) = self.metros_por_grado();
        ((self.este - self.oeste) * mx, (self.norte - self.sur) * mz)
    }
    pub fn validar(&self) -> Result<(), String> {
        if !(self.sur < self.norte && self.oeste < self.este) {
            return Err("la zona debe cumplir sur < norte y oeste < este".into());
        }
        let (a, f) = self.tamano_m();
        if a > 2500.0 || f > 2500.0 {
            return Err(format!(
                "la zona mide {a:.0} x {f:.0} m; el máximo por ahora es 2500 m por lado"
            ));
        }
        Ok(())
    }
}

/// Respuesta de Overpass con `out geom`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Osm {
    pub elements: Vec<Elemento>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Elemento {
    #[serde(rename = "type")]
    pub tipo: String,
    pub id: i64,
    #[serde(default)]
    pub tags: HashMap<String, String>,
    #[serde(default)]
    pub geometry: Vec<Punto>,
    #[serde(default)]
    pub members: Vec<Miembro>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Miembro {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub geometry: Vec<Punto>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy)]
pub struct Punto {
    pub lat: f64,
    pub lon: f64,
}

impl Osm {
    pub fn leer(ruta: &Path) -> Result<Osm, String> {
        let txt = std::fs::read_to_string(ruta)
            .map_err(|e| format!("no se pudo leer {}: {e}", ruta.display()))?;
        serde_json::from_str(&txt).map_err(|e| {
            format!(
                "{} no es una respuesta válida de Overpass: {e}",
                ruta.display()
            )
        })
    }
}

impl Elemento {
    pub fn tag(&self, k: &str) -> Option<&str> {
        self.tags.get(k).map(String::as_str)
    }

    /// Anillos (polígonos cerrados) del elemento: la vía misma si está
    /// cerrada, o los miembros `outer` de una relación.
    pub fn anillos(&self) -> Vec<&[Punto]> {
        let cerrado = |g: &[Punto]| {
            g.len() >= 4 && g[0].lat == g[g.len() - 1].lat && g[0].lon == g[g.len() - 1].lon
        };
        if self.tipo == "way" {
            if cerrado(&self.geometry) {
                vec![&self.geometry[..]]
            } else {
                vec![]
            }
        } else {
            self.members
                .iter()
                .filter(|m| m.role == "outer" && cerrado(&m.geometry))
                .map(|m| &m.geometry[..])
                .collect()
        }
    }
}

/// Fuente de elevación en metros sobre el nivel del mar.
pub trait Elevacion {
    fn altura(&self, lat: f64, lon: f64) -> f64;
}

impl<F: Fn(f64, f64) -> f64> Elevacion for F {
    fn altura(&self, lat: f64, lon: f64) -> f64 {
        self(lat, lon)
    }
}

/// Teselas Terrarium (PNG de 256x256: altura = R*256 + G + B/256 - 32768).
pub struct Terrarium {
    zoom: u32,
    teselas: HashMap<(u32, u32), Vec<f32>>,
}

/// Coordenadas de píxel global (no enteras) en el zoom dado.
pub fn pixel(lat: f64, lon: f64, zoom: u32) -> (f64, f64) {
    let n = (1u64 << zoom) as f64 * 256.0;
    let x = (lon + 180.0) / 360.0 * n;
    let lat_r = lat.to_radians();
    let y = (1.0 - (lat_r.tan() + 1.0 / lat_r.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (x, y)
}

/// Teselas que cubren la zona.
pub fn teselas_zona(z: &Zona, zoom: u32) -> Vec<(u32, u32)> {
    let (x0, y0) = pixel(z.norte, z.oeste, zoom);
    let (x1, y1) = pixel(z.sur, z.este, zoom);
    let mut v = Vec::new();
    for ty in (y0 / 256.0).floor() as u32 - 1..=(y1 / 256.0).floor() as u32 + 1 {
        for tx in (x0 / 256.0).floor() as u32 - 1..=(x1 / 256.0).floor() as u32 + 1 {
            v.push((tx, ty));
        }
    }
    v
}

pub fn decodificar_terrarium(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let dec = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut r = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("PNG demasiado grande")?];
    let info = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let canales = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        otro => return Err(format!("formato de tesela inesperado: {otro:?}")),
    };
    if info.width != 256 || info.height != 256 {
        return Err("la tesela debe medir 256x256".into());
    }
    Ok(buf
        .chunks(canales)
        .take(256 * 256)
        .map(|p| p[0] as f32 * 256.0 + p[1] as f32 + p[2] as f32 / 256.0 - 32768.0)
        .collect())
}

impl Terrarium {
    pub fn leer(carpeta: &Path, zona: &Zona, zoom: u32) -> Result<Terrarium, String> {
        let mut teselas = HashMap::new();
        for (x, y) in teselas_zona(zona, zoom) {
            let ruta = carpeta.join(format!("{zoom}_{x}_{y}.png"));
            let bytes = std::fs::read(&ruta)
                .map_err(|e| format!("falta la tesela {}: {e}", ruta.display()))?;
            teselas.insert((x, y), decodificar_terrarium(&bytes)?);
        }
        Ok(Terrarium { zoom, teselas })
    }

    fn muestra(&self, px: i64, py: i64) -> f32 {
        let (tx, ty) = ((px.div_euclid(256)) as u32, (py.div_euclid(256)) as u32);
        let (lx, ly) = (px.rem_euclid(256) as usize, py.rem_euclid(256) as usize);
        self.teselas
            .get(&(tx, ty))
            .map_or(0.0, |t| t[ly * 256 + lx])
    }
}

impl Elevacion for Terrarium {
    /// Interpolación bilineal entre píxeles.
    fn altura(&self, lat: f64, lon: f64) -> f64 {
        let (x, y) = pixel(lat, lon, self.zoom);
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor() as i64, y.floor() as i64);
        let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
        let a = self.muestra(x0, y0);
        let b = self.muestra(x0 + 1, y0);
        let c = self.muestra(x0, y0 + 1);
        let d = self.muestra(x0 + 1, y0 + 1);
        let ab = a + (b - a) * fx;
        let cd = c + (d - c) * fx;
        (ab + (cd - ab) * fy) as f64
    }
}
