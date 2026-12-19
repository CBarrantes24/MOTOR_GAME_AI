//! Mapas de lugares reales.
//!
//! 1. [`descargar`] baja una zona (por coordenadas) a una carpeta:
//!    - `osm.json`: calles, edificios (con pisos o altura), ríos, parques y
//!      bosques de OpenStreetMap, vía la API Overpass o desde un archivo
//!      `.osm` exportado de openstreetmap.org.
//!    - `dem/z_x_y.png`: elevación del terreno (teselas *Terrarium* de
//!      Mapzen/AWS, derivadas de SRTM y otras fuentes abiertas).
//!    - `mapa.json`: la zona y la fuente de los datos.
//! 2. [`MapaReal::construir`] convierte esa carpeta en vóxeles, sin red: el
//!    resultado es determinista y se puede regenerar siempre igual.
//!
//! Datos © colaboradores de OpenStreetMap (licencia ODbL): si se publica un
//! juego hecho con estos datos hay que dar esa atribución.

mod construir;
mod datos;
mod descarga;
mod osm_xml;

pub use construir::MapaReal;
pub use datos::{Elevacion, Osm, Zona};
pub use descarga::{COMUNA_13, FuenteOsm, descargar};
pub use osm_xml::leer_osm_xml;
