//! Descarga de datos abiertos para una zona.

use crate::datos::{Zona, teselas_zona};
use std::io::Read;
use std::path::Path;

/// Zona por defecto: Comuna 13 (San Javier), Medellín, alrededor de las
/// escaleras eléctricas. Unos 600 m x 450 m.
pub const COMUNA_13: Zona = Zona {
    sur: 6.2537,
    oeste: -75.6136,
    norte: 6.2577,
    este: -75.6082,
};

/// Servidor Overpass por defecto (se puede cambiar con la variable de
/// entorno `MOTOR_OVERPASS`).
const OVERPASS: &str = "https://overpass-api.de/api/interpreter";
/// Teselas de elevación Terrarium en AWS (Registry of Open Data).
const TERRARIUM: &str = "https://s3.amazonaws.com/elevation-tiles-prod/terrarium";
/// Zoom de elevación: ~4,8 m por píxel en el ecuador.
pub const ZOOM_DEM: u32 = 15;

fn agente() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(std::time::Duration::from_secs(180)))
        .user_agent("motor-game-ai/0.1 (motor de juegos de codigo abierto)")
        .build()
        .into()
}

fn consulta_overpass(z: &Zona) -> String {
    let b = format!("{},{},{},{}", z.sur, z.oeste, z.norte, z.este);
    format!(
        "[out:json][timeout:120];(\
way[\"building\"]({b});relation[\"building\"]({b});\
way[\"highway\"]({b});\
way[\"waterway\"]({b});\
way[\"natural\"~\"water|wood|scrub|grassland\"]({b});\
way[\"landuse\"~\"grass|forest|meadow|recreation_ground|cemetery|village_green\"]({b});\
way[\"leisure\"~\"park|pitch|garden|playground\"]({b});\
way[\"aerialway\"]({b});way[\"railway\"]({b});\
);out geom;"
    )
}

/// Descarga OSM y elevación de la zona a `carpeta` y escribe `mapa.json`.
/// De dónde salen los datos de OpenStreetMap.
pub enum FuenteOsm<'a> {
    /// Consulta a la API Overpass.
    Overpass,
    /// Archivo `.osm` (XML) exportado de openstreetmap.org o JOSM.
    Archivo(&'a Path),
    /// Ninguna: solo relieve.
    Ninguna,
}

/// Devuelve un resumen legible.
pub fn descargar(carpeta: &Path, zona: Zona, fuente: FuenteOsm) -> Result<String, String> {
    zona.validar()?;
    std::fs::create_dir_all(carpeta.join("dem")).map_err(|e| e.to_string())?;
    let ag = agente();

    let (osm, n_elem) = if let FuenteOsm::Archivo(ruta) = fuente {
        let xml = std::fs::read_to_string(ruta)
            .map_err(|e| format!("no se pudo leer {}: {e}", ruta.display()))?;
        let (osm, _) = crate::leer_osm_xml(&xml)?;
        let n = osm.elements.len();
        (serde_json::to_string(&osm).map_err(|e| e.to_string())?, n)
    } else if let FuenteOsm::Overpass = fuente {
        let url = std::env::var("MOTOR_OVERPASS").unwrap_or_else(|_| OVERPASS.to_string());
        let mut resp = ag
            .post(&url)
            .send_form([("data", consulta_overpass(&zona))])
            .map_err(|e| format!("no se pudo consultar OpenStreetMap en {url}: {e}"))?;
        let osm = resp
            .body_mut()
            .with_config()
            .limit(400 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        let n_elem = serde_json::from_str::<crate::Osm>(&osm)
            .map_err(|e| format!("respuesta de Overpass inválida: {e}"))?
            .elements
            .len();
        (osm, n_elem)
    } else {
        (r#"{"elements":[]}"#.to_string(), 0)
    };
    std::fs::write(carpeta.join("osm.json"), &osm).map_err(|e| e.to_string())?;

    let teselas = teselas_zona(&zona, ZOOM_DEM);
    for (x, y) in &teselas {
        let ruta = carpeta.join("dem").join(format!("{ZOOM_DEM}_{x}_{y}.png"));
        if ruta.exists() {
            continue;
        }
        let url = format!("{TERRARIUM}/{ZOOM_DEM}/{x}/{y}.png");
        let resp = ag
            .get(&url)
            .call()
            .map_err(|e| format!("no se pudo bajar la elevación {url}: {e}"))?;
        let mut bytes = Vec::new();
        resp.into_body()
            .into_reader()
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        crate::datos::decodificar_terrarium(&bytes)?;
        std::fs::write(&ruta, bytes).map_err(|e| e.to_string())?;
    }

    let meta = serde_json::json!({
        "zona": zona,
        "zoom_elevacion": ZOOM_DEM,
        "fuentes": {
            "osm": "© colaboradores de OpenStreetMap, ODbL (https://www.openstreetmap.org/copyright)",
            "elevacion": "Mapzen Terrain Tiles en AWS Open Data (SRTM, GMTED y otras fuentes abiertas)"
        }
    });
    std::fs::write(
        carpeta.join("mapa.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    let (a, f) = zona.tamano_m();
    Ok(format!(
        "{n_elem} elementos de OSM y {} teselas de elevación para una zona de {a:.0} x {f:.0} m",
        teselas.len()
    ))
}
