//! Lectura de archivos `.osm` (XML), como los que da el botón «Exportar» de
//! openstreetmap.org o JOSM. Se convierten al mismo formato que Overpass
//! (`out geom`), así el resto del importador no cambia.

use crate::datos::{Elemento, Miembro, Osm, Punto, Zona};
use std::collections::HashMap;

/// Convierte el XML en [`Osm`] y devuelve también la zona de `<bounds>`,
/// si el archivo la trae.
pub fn leer_osm_xml(xml: &str) -> Result<(Osm, Option<Zona>), String> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| format!("el archivo .osm no es XML válido: {e}"))?;
    let raiz = doc.root_element();
    if raiz.tag_name().name() != "osm" {
        return Err("el archivo no es de OpenStreetMap (falta la etiqueta <osm>)".into());
    }
    let num = |n: roxmltree::Node, a: &str| -> Option<f64> { n.attribute(a)?.parse().ok() };
    let id = |n: roxmltree::Node| -> Option<i64> { n.attribute("id")?.parse().ok() };
    let etiquetas = |n: roxmltree::Node| -> HashMap<String, String> {
        n.children()
            .filter(|c| c.has_tag_name("tag"))
            .filter_map(|c| Some((c.attribute("k")?.to_string(), c.attribute("v")?.to_string())))
            .collect()
    };

    let mut zona = None;
    let mut nodos: HashMap<i64, Punto> = HashMap::new();
    for n in raiz.children().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "bounds" => {
                if let (Some(sur), Some(oeste), Some(norte), Some(este)) = (
                    num(n, "minlat"),
                    num(n, "minlon"),
                    num(n, "maxlat"),
                    num(n, "maxlon"),
                ) {
                    zona = Some(Zona {
                        sur,
                        oeste,
                        norte,
                        este,
                    });
                }
            }
            "node" => {
                if let (Some(i), Some(lat), Some(lon)) = (id(n), num(n, "lat"), num(n, "lon")) {
                    nodos.insert(i, Punto { lat, lon });
                }
            }
            _ => {}
        }
    }

    // Vías: geometría a partir de sus nodos (los que falten se saltan).
    let mut vias: HashMap<i64, Vec<Punto>> = HashMap::new();
    let mut elements = Vec::new();
    for n in raiz.children().filter(|n| n.has_tag_name("way")) {
        let Some(i) = id(n) else { continue };
        let geometry: Vec<Punto> = n
            .children()
            .filter(|c| c.has_tag_name("nd"))
            .filter_map(|c| c.attribute("ref")?.parse::<i64>().ok())
            .filter_map(|r| nodos.get(&r).copied())
            .collect();
        let tags = etiquetas(n);
        if !tags.is_empty() {
            elements.push(Elemento {
                tipo: "way".into(),
                id: i,
                tags,
                geometry: geometry.clone(),
                members: vec![],
            });
        }
        vias.insert(i, geometry);
    }
    for n in raiz.children().filter(|n| n.has_tag_name("relation")) {
        let Some(i) = id(n) else { continue };
        let members: Vec<Miembro> = n
            .children()
            .filter(|c| c.has_tag_name("member") && c.attribute("type") == Some("way"))
            .filter_map(|c| {
                let r: i64 = c.attribute("ref")?.parse().ok()?;
                Some(Miembro {
                    role: c.attribute("role").unwrap_or("").to_string(),
                    geometry: vias.get(&r)?.clone(),
                })
            })
            .collect();
        let tags = etiquetas(n);
        if !tags.is_empty() && !members.is_empty() {
            elements.push(Elemento {
                tipo: "relation".into(),
                id: i,
                tags,
                geometry: vec![],
                members,
            });
        }
    }
    Ok((Osm { elements }, zona))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_export_de_openstreetmap() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<osm version="0.6" generator="openstreetmap-cgimap">
 <bounds minlat="6.2537" minlon="-75.6136" maxlat="6.2577" maxlon="-75.6082"/>
 <node id="1" lat="6.2550" lon="-75.6110"/>
 <node id="2" lat="6.2550" lon="-75.6100"/>
 <node id="3" lat="6.2560" lon="-75.6100"/>
 <node id="4" lat="6.2560" lon="-75.6110"><tag k="amenity" v="bench"/></node>
 <way id="10"><nd ref="1"/><nd ref="2"/><nd ref="3"/><nd ref="4"/><nd ref="1"/>
  <tag k="building" v="yes"/><tag k="building:levels" v="3"/></way>
 <way id="11"><nd ref="1"/><nd ref="2"/><tag k="highway" v="residential"/></way>
 <way id="12"><nd ref="2"/><nd ref="3"/></way>
 <relation id="20"><member type="way" ref="10" role="outer"/><tag k="type" v="multipolygon"/><tag k="leisure" v="park"/></relation>
</osm>"#;
        let (osm, zona) = leer_osm_xml(xml).unwrap();
        assert_eq!(zona.unwrap().oeste, -75.6136);
        assert_eq!(osm.elements.len(), 3, "vía sin etiquetas se omite");
        let casa = &osm.elements[0];
        assert_eq!(casa.tag("building:levels"), Some("3"));
        assert_eq!(casa.anillos().len(), 1);
        assert_eq!(
            osm.elements[2].anillos().len(),
            1,
            "la relación toma el anillo exterior"
        );
    }
}
