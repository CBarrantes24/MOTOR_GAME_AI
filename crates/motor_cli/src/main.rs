//! CLI headless del motor. Toda la salida es JSON para que un LLM (o un test)
//! pueda leerla y decidir qué hacer.
//!
//! Comandos:
//!   motor esquema                 JSON Schema del formato de escena
//!   motor ejemplo                 Escena de ejemplo (barrio en ladera + torre)
//!   motor validar <escena.json>   Valida y explica los errores
//!   motor simular <escena.json> [--sin-malla]
//!                                 Construye el mundo, aplica las acciones y
//!                                 devuelve un informe en JSON

use motor_escena::Escena;
use motor_voxel::{World, mesh};
use serde::Serialize;
use std::process::ExitCode;
use std::time::Instant;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("esquema") => imprimir(&schemars::schema_for!(Escena)),
        Some("ejemplo") => imprimir(&motor_escena::ejemplo()),
        Some("validar") => leer(args.get(1))
            .and_then(|e| imprimir(&serde_json::json!({ "ok": true, "nombre": e.nombre }))),
        Some("simular") => {
            let malla = !args.iter().any(|a| a == "--sin-malla");
            leer(args.get(1)).and_then(|e| imprimir(&simular(&e, malla)))
        }
        _ => Err(AYUDA.to_string()),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            let _ = imprimir(&serde_json::json!({ "ok": false, "error": msg }));
            ExitCode::FAILURE
        }
    }
}

const AYUDA: &str =
    "uso: motor <esquema | ejemplo | validar <escena.json> | simular <escena.json> [--sin-malla]>";

fn imprimir<T: Serialize>(v: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(v).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn leer(ruta: Option<&String>) -> Result<Escena, String> {
    let ruta = ruta.ok_or("falta la ruta del archivo de escena")?;
    let txt = std::fs::read_to_string(ruta).map_err(|e| format!("no se pudo leer {ruta}: {e}"))?;
    Escena::from_json(&txt)
}

#[derive(Serialize)]
struct Informe {
    ok: bool,
    nombre: String,
    mundo_inicial: Estado,
    acciones: Vec<ResultadoAccion>,
    mundo_final: Estado,
    malla: Option<Malla>,
    /// Tiempos medidos; varían entre máquinas. El resto del informe es determinista.
    tiempos_ms: Tiempos,
}

#[derive(Serialize)]
struct Estado {
    voxeles_solidos: u64,
    chunks: usize,
}

#[derive(Serialize)]
struct ResultadoAccion {
    indice: usize,
    voxeles_destruidos: usize,
    escombros: Vec<Escombro>,
    chunks_a_remallar: usize,
}

#[derive(Serialize)]
struct Escombro {
    voxeles: usize,
    masa_kg: f32,
    centro_de_masa: [f32; 3],
    min: [i32; 3],
    max: [i32; 3],
}

#[derive(Serialize)]
struct Malla {
    triangulos: usize,
    vertices: usize,
}

#[derive(Serialize)]
struct Tiempos {
    construir: f64,
    acciones: Vec<f64>,
    mallado: Option<f64>,
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

fn estado(w: &World) -> Estado {
    Estado {
        voxeles_solidos: w.solid_count(),
        chunks: w.chunk_count(),
    }
}

fn simular(e: &Escena, con_malla: bool) -> Informe {
    let t = Instant::now();
    let mut w = e.construir();
    let construir = ms(t);
    let mundo_inicial = estado(&w);

    let mut acciones = Vec::new();
    let mut t_acciones = Vec::new();
    for (indice, a) in e.acciones.iter().enumerate() {
        let t = Instant::now();
        let r = w.explode(a.to_explosion());
        t_acciones.push(ms(t));
        acciones.push(ResultadoAccion {
            indice,
            voxeles_destruidos: r.destroyed.len(),
            escombros: r
                .debris
                .iter()
                .map(|d| Escombro {
                    voxeles: d.voxels.len(),
                    masa_kg: (d.mass_kg * 10.0).round() / 10.0,
                    centro_de_masa: (d.center_of_mass * 100.0)
                        .round()
                        .to_array()
                        .map(|v| v / 100.0),
                    min: d.min.to_array(),
                    max: d.max.to_array(),
                })
                .collect(),
            chunks_a_remallar: r.dirty_chunks.len(),
        });
    }

    let (malla, mallado) = if con_malla {
        let t = Instant::now();
        let (mut tri, mut ver) = (0, 0);
        for k in w.chunk_keys() {
            let m = mesh::mesh_chunk(&w, k);
            tri += m.triangle_count();
            ver += m.positions.len();
        }
        (
            Some(Malla {
                triangulos: tri,
                vertices: ver,
            }),
            Some(ms(t)),
        )
    } else {
        (None, None)
    };

    Informe {
        ok: true,
        nombre: e.nombre.clone(),
        mundo_inicial,
        acciones,
        mundo_final: estado(&w),
        malla,
        tiempos_ms: Tiempos {
            construir,
            acciones: t_acciones,
            mallado,
        },
    }
}
