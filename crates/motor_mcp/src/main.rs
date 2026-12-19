//! Servidor MCP del motor (Model Context Protocol, por stdio).
//!
//! Le da a Claude, Gemini u otra IA las herramientas para crear un juego:
//! leer la guía y la API, escribir escenas y guiones (validados al guardar),
//! simular sin ventana, ver capturas y abrir el visor para jugar.
//!
//! Uso: `motor-mcp [--carpeta <proyecto>]`. Todos los archivos que lee o
//! escribe están dentro de esa carpeta (por defecto, la actual).

use glam::Vec3;
use motor_escena::Escena;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

const GUIA: &str = include_str!("guia.md");
const VERSION_PROTOCOLO: &str = "2025-06-18";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let carpeta = args
        .iter()
        .position(|a| a == "--carpeta")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    if let Err(e) =
        std::fs::create_dir_all(&carpeta).and_then(|_| std::env::set_current_dir(&carpeta))
    {
        eprintln!(
            "motor-mcp: no se pudo usar la carpeta {}: {e}",
            carpeta.display()
        );
        std::process::exit(1);
    }
    eprintln!(
        "motor-mcp: proyecto en {}",
        std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default()
    );

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for linea in stdin.lock().lines() {
        let Ok(linea) = linea else { break };
        if linea.trim().is_empty() {
            continue;
        }
        let respuesta = match serde_json::from_str::<Value>(&linea) {
            Ok(Value::Array(lote)) => {
                let r: Vec<Value> = lote.iter().filter_map(atender).collect();
                (!r.is_empty()).then(|| Value::Array(r))
            }
            Ok(msg) => atender(&msg),
            Err(e) => Some(error_rpc(
                Value::Null,
                -32700,
                &format!("JSON inválido: {e}"),
            )),
        };
        if let Some(r) = respuesta {
            let _ = writeln!(stdout, "{r}");
            let _ = stdout.flush();
        }
    }
}

fn error_rpc(id: Value, codigo: i64, mensaje: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": codigo, "message": mensaje } })
}

/// Atiende un mensaje JSON-RPC. Las notificaciones (sin id) no tienen respuesta.
fn atender(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let metodo = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let id = id?; // notificación (p. ej. notifications/initialized)
    let resultado = match metodo {
        "initialize" => {
            let pedida = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(VERSION_PROTOCOLO);
            let version = if ["2024-11-05", "2025-03-26", "2025-06-18"].contains(&pedida) {
                pedida
            } else {
                VERSION_PROTOCOLO
            };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "motor", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Motor de juegos 3D de vóxeles destructibles. Empieza con la herramienta `guia`: explica cómo escribir una escena (JSON) y un guion (TypeScript), y cómo probarlos con `simular` y `captura`."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": herramientas() })),
        "tools/call" => {
            let nombre = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let t = Instant::now();
            let r = std::panic::catch_unwind(|| llamar(nombre, &args)).unwrap_or_else(|p| {
                let m = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                Err(format!("error interno del motor: {m}"))
            });
            eprintln!("motor-mcp: {nombre} ({} ms)", t.elapsed().as_millis());
            Ok(match r {
                Ok(contenido) => json!({ "content": contenido, "isError": false }),
                Err(e) => json!({ "content": [texto(&e)], "isError": true }),
            })
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => Err((-32601, format!("método no soportado: {metodo}"))),
    };
    Some(match resultado {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((c, m)) => error_rpc(id, c, &m),
    })
}

fn texto(s: &str) -> Value {
    json!({ "type": "text", "text": s })
}

fn json_texto(v: &impl serde::Serialize) -> Value {
    texto(&serde_json::to_string_pretty(v).unwrap_or_default())
}

fn herramientas() -> Value {
    let ruta = json!({ "type": "string", "description": "Ruta relativa a la carpeta del proyecto, p. ej. \"juego.json\"" });
    let segundos = json!({ "type": "number", "description": "Segundos de juego a simular (por defecto 10 si hay guion, 0 si no)" });
    json!([
        {
            "name": "guia",
            "description": "Cómo hacer un juego con este motor: escena JSON + guion TypeScript, flujo de trabajo y materiales. Léela primero.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "api_guion",
            "description": "Declaraciones TypeScript (motor.d.ts) de la API que pueden usar los guiones: motor.explotar, motor.caja, motor.poner, motor.material, motor.alturaSuelo, motor.tiempo, motor.jugador, motor.log.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "esquema_escena",
            "description": "JSON Schema completo del archivo de escena.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "ejemplo_escena",
            "description": "Un ejemplo listo para copiar. 'torre' y 'guerra' (pandillas, civiles, policía y una horda de zombies) traen escena + guion TypeScript; 'demolicion' y 'ciudad' son solo escena.",
            "inputSchema": { "type": "object", "properties": {
                "tipo": { "type": "string", "enum": ["torre", "guerra", "demolicion", "ciudad"] }
            }, "required": ["tipo"] }
        },
        {
            "name": "listar_archivos",
            "description": "Lista los archivos del proyecto (escenas .json, guiones .ts, imágenes).",
            "inputSchema": { "type": "object", "properties": {
                "carpeta": { "type": "string", "description": "Subcarpeta (opcional)" }
            } }
        },
        {
            "name": "leer_archivo",
            "description": "Lee un archivo de texto del proyecto.",
            "inputSchema": { "type": "object", "properties": { "ruta": ruta }, "required": ["ruta"] }
        },
        {
            "name": "escribir_archivo",
            "description": "Crea o reemplaza un archivo del proyecto (.json, .ts o .md). Las escenas se validan contra el esquema y los guiones se transpilan al guardar; si hay errores se informan (el archivo se guarda igual, para que lo corrijas).",
            "inputSchema": { "type": "object", "properties": {
                "ruta": ruta,
                "contenido": { "type": "string" }
            }, "required": ["ruta", "contenido"] }
        },
        {
            "name": "validar",
            "description": "Valida una escena y su guion sin correrla.",
            "inputSchema": { "type": "object", "properties": { "ruta": ruta }, "required": ["ruta"] }
        },
        {
            "name": "simular",
            "description": "Corre la escena sin ventana: construye el mundo, llama a alIniciar, aplica las acciones, corre alActualizar los segundos pedidos y deja caer todo. Devuelve el registro del guion, errores, destrucción y colapsos.",
            "inputSchema": { "type": "object", "properties": {
                "ruta": ruta,
                "segundos": segundos
            }, "required": ["ruta"] }
        },
        {
            "name": "captura",
            "description": "Imagen PNG del mundo después de simular N segundos (0 = recién construido, con alIniciar). Sirve para ver lo que construiste y lo que se destruyó.",
            "inputSchema": { "type": "object", "properties": {
                "ruta": ruta,
                "segundos": { "type": "number", "description": "Segundos de juego antes de la foto (por defecto 0)" },
                "camara": { "type": "object", "description": "Opcional. Por defecto mira el mapa desde una esquina.", "properties": {
                    "desde": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Posición de la cámara [x, y, z] en metros" },
                    "mirar_a": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Punto al que mira [x, y, z]" }
                }, "required": ["desde", "mirar_a"] },
                "ancho": { "type": "integer", "minimum": 64, "maximum": 1920, "description": "Por defecto 960" },
                "alto": { "type": "integer", "minimum": 64, "maximum": 1080, "description": "Por defecto 600" }
            }, "required": ["ruta"] }
        },
        {
            "name": "evaluar",
            "description": "Corre la escena N segundos y evalúa una expresión JavaScript en el guion (por ejemplo el valor de una variable global, o motor.material([x,y,z])). Para depurar.",
            "inputSchema": { "type": "object", "properties": {
                "ruta": ruta,
                "segundos": { "type": "number" },
                "expresion": { "type": "string" }
            }, "required": ["ruta", "expresion"] }
        },
        {
            "name": "abrir_visor",
            "description": "Abre la ventana del juego en la computadora del usuario con esta escena, para jugarla.",
            "inputSchema": { "type": "object", "properties": { "ruta": ruta }, "required": ["ruta"] }
        }
    ])
}

/// Ruta segura dentro del proyecto (sin absolutas ni `..`).
fn ruta_segura(r: &str) -> Result<PathBuf, String> {
    let p = Path::new(r);
    if r.is_empty()
        || p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return Err(format!(
            "ruta no permitida: \"{r}\" (usa rutas relativas a la carpeta del proyecto, sin ..)"
        ));
    }
    Ok(p.to_path_buf())
}

fn arg_str<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a.get(k)
        .and_then(Value::as_str)
        .ok_or(format!("falta el argumento \"{k}\""))
}

fn arg_f32(a: &Value, k: &str) -> Option<f32> {
    a.get(k).and_then(Value::as_f64).map(|v| v as f32)
}

fn leer_escena(ruta: &str) -> Result<(PathBuf, Escena), String> {
    let p = ruta_segura(ruta)?;
    Ok((p.clone(), motor_juego::leer_escena(&p)?))
}

fn validar_archivo(p: &Path, contenido: &str) -> Vec<String> {
    let mut avisos = Vec::new();
    match p.extension().and_then(|e| e.to_str()) {
        Some("json") => match Escena::from_json(contenido) {
            Ok(e) => {
                if let Some(s) = &e.script {
                    let rs = motor_juego::base_de(p).join(s);
                    match std::fs::read_to_string(&rs) {
                        Ok(ts) => {
                            if let Err(err) = motor_script::transpilar(s, &ts) {
                                avisos.push(format!("guion {s}: {err}"));
                            }
                        }
                        Err(_) => avisos.push(format!(
                            "el guion \"{s}\" todavía no existe ({})",
                            rs.display()
                        )),
                    }
                }
            }
            Err(e) => {
                if serde_json::from_str::<Value>(contenido).is_ok() {
                    avisos.push(format!("no es una escena válida: {e}"));
                }
            }
        },
        Some("ts") => {
            if let Err(e) = motor_script::transpilar(&p.to_string_lossy(), contenido) {
                avisos.push(e);
            }
        }
        _ => {}
    }
    avisos
}

fn camara(a: &Value, e: &Escena) -> Result<motor_render::Camera, String> {
    let Some(c) = a.get("camara") else {
        return Ok(motor_juego::camara_por_defecto(e));
    };
    let v3 = |k: &str| -> Result<Vec3, String> {
        let v: Vec<f32> = c
            .get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_f64)
                    .map(|x| x as f32)
                    .collect()
            })
            .unwrap_or_default();
        if v.len() == 3 {
            Ok(Vec3::new(v[0], v[1], v[2]))
        } else {
            Err(format!("camara.{k} debe ser [x, y, z] en metros"))
        }
    };
    let desde = v3("desde")?;
    let d = v3("mirar_a")? - desde;
    if d.length() < 1e-3 {
        return Err("camara.desde y camara.mirar_a no pueden ser el mismo punto".into());
    }
    let yaw = d.x.atan2(d.z);
    let pitch = (d.y / glam::Vec2::new(d.x, d.z).length().max(1e-4)).atan();
    Ok(motor_render::Camera::new(desde, yaw, pitch))
}

/// Construye la escena, corre acciones y guion `segundos` y deja caer todo.
fn partida(p: &Path, e: &Escena, segundos: f32) -> Result<motor_juego::Partida, String> {
    let mut partida = motor_juego::Partida::nueva(e.clone(), &motor_juego::base_de(p))?;
    if segundos > 0.0 {
        for a in &e.acciones {
            let r = partida.explotar(a.to_explosion());
            for d in &r.debris {
                partida.mundo.settle_debris(d);
            }
        }
        partida.avanzar(segundos.min(600.0));
        motor_juego::derrumbar(&mut partida.estructuras, &mut partida.mundo);
    }
    Ok(partida)
}

fn llamar(nombre: &str, a: &Value) -> Result<Vec<Value>, String> {
    match nombre {
        "guia" => Ok(vec![texto(GUIA)]),
        "api_guion" => Ok(vec![texto(motor_script::API_TS)]),
        "esquema_escena" => Ok(vec![json_texto(&schemars::schema_for!(Escena))]),
        "ejemplo_escena" => match arg_str(a, "tipo")? {
            "torre" => Ok(vec![
                texto("Escena (guárdala como torre.json):"),
                texto(include_str!("../../../ejemplos/torre.json")),
                texto("Guion (guárdalo como torre.ts):"),
                texto(include_str!("../../../ejemplos/torre.ts")),
            ]),
            "guerra" => Ok(vec![
                texto("Escena (guárdala como guerra.json):"),
                texto(include_str!("../../../ejemplos/guerra.json")),
                texto("Guion (guárdalo como guerra.ts):"),
                texto(include_str!("../../../ejemplos/guerra.ts")),
            ]),
            "demolicion" => Ok(vec![json_texto(&motor_escena::ejemplo())]),
            "ciudad" => Ok(vec![json_texto(&motor_escena::ejemplo_ciudad())]),
            t => Err(format!(
                "ejemplo desconocido \"{t}\" (torre, guerra, demolicion o ciudad)"
            )),
        },
        "listar_archivos" => {
            let base = match a.get("carpeta").and_then(Value::as_str) {
                Some(c) if !c.is_empty() => ruta_segura(c)?,
                _ => PathBuf::from("."),
            };
            let mut lista = Vec::new();
            listar(&base, &mut lista, 0);
            lista.sort();
            Ok(vec![texto(&if lista.is_empty() {
                "(la carpeta está vacía)".to_string()
            } else {
                lista.join("\n")
            })])
        }
        "leer_archivo" => {
            let p = ruta_segura(arg_str(a, "ruta")?)?;
            let t = std::fs::read_to_string(&p)
                .map_err(|e| format!("no se pudo leer {}: {e}", p.display()))?;
            if t.len() > 200_000 {
                return Err(format!(
                    "{} es demasiado grande para leerlo aquí ({} KB)",
                    p.display(),
                    t.len() / 1024
                ));
            }
            Ok(vec![texto(&t)])
        }
        "escribir_archivo" => {
            let p = ruta_segura(arg_str(a, "ruta")?)?;
            let contenido = arg_str(a, "contenido")?;
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !["json", "ts", "md"].contains(&ext) {
                return Err("solo se pueden escribir archivos .json, .ts o .md".into());
            }
            if contenido.len() > 1_000_000 {
                return Err("el archivo es demasiado grande (máximo 1 MB)".into());
            }
            if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&p, contenido)
                .map_err(|e| format!("no se pudo escribir {}: {e}", p.display()))?;
            let avisos = validar_archivo(&p, contenido);
            Ok(vec![json_texto(&json!({
                "guardado": p.display().to_string(),
                "valido": avisos.is_empty(),
                "problemas": avisos,
            }))])
        }
        "validar" => {
            let (p, e) = leer_escena(arg_str(a, "ruta")?)?;
            let mut problemas = Vec::new();
            if let Err(err) = motor_juego::cargar_guion(&e, &motor_juego::base_de(&p)) {
                problemas.push(err);
            }
            Ok(vec![json_texto(&json!({
                "valido": problemas.is_empty(),
                "nombre": e.nombre,
                "guion": e.script,
                "problemas": problemas,
            }))])
        }
        "simular" => {
            let (p, e) = leer_escena(arg_str(a, "ruta")?)?;
            let op = motor_juego::Opciones {
                segundos: arg_f32(a, "segundos").map(|s| s.clamp(0.0, 600.0)),
                con_malla: false,
            };
            let informe = motor_juego::simular(&e, &motor_juego::base_de(&p), &op)?;
            Ok(vec![json_texto(&informe)])
        }
        "captura" => {
            let (p, e) = leer_escena(arg_str(a, "ruta")?)?;
            let segundos = arg_f32(a, "segundos").unwrap_or(0.0).clamp(0.0, 600.0);
            let ancho = a
                .get("ancho")
                .and_then(Value::as_u64)
                .unwrap_or(960)
                .clamp(64, 1920) as u32;
            let alto = a
                .get("alto")
                .and_then(Value::as_u64)
                .unwrap_or(600)
                .clamp(64, 1080) as u32;
            let cam = camara(a, &e)?;
            let partida = partida(&p, &e, segundos)?;
            let cap = motor_render::capture_extra(
                &partida.mundo,
                &cam,
                ancho,
                alto,
                Default::default(),
                &partida.mallas_actores(),
            )?;
            let png = cap.png_bytes()?;
            let mut nota = format!(
                "{} a los {segundos} s; cámara en {:?}. {} triángulos.",
                e.nombre,
                cam.position.to_array(),
                cap.triangles
            );
            if !partida.errores.is_empty() {
                nota.push_str(&format!(
                    "\nErrores del guion: {}",
                    partida.errores.join("\n")
                ));
            }
            Ok(vec![
                json!({ "type": "image", "data": base64(&png), "mimeType": "image/png" }),
                texto(&nota),
            ])
        }
        "evaluar" => {
            let (p, e) = leer_escena(arg_str(a, "ruta")?)?;
            let expr = arg_str(a, "expresion")?;
            let segundos = arg_f32(a, "segundos").unwrap_or(0.0).clamp(0.0, 600.0);
            let mut partida = partida(&p, &e, segundos)?;
            let valor = partida.evaluar(expr)?;
            Ok(vec![json_texto(&json!({
                "segundos": segundos,
                "valor": serde_json::from_str::<Value>(&valor).unwrap_or(Value::String(valor)),
                "errores_del_guion": partida.errores,
            }))])
        }
        "abrir_visor" => {
            let (p, _) = leer_escena(arg_str(a, "ruta")?)?;
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let visor = exe.with_file_name(if cfg!(windows) {
                "motor-visor.exe"
            } else {
                "motor-visor"
            });
            if !visor.exists() {
                return Err(format!(
                    "no encontré el visor en {}; compílalo con `cargo build --release --bin motor-visor`",
                    visor.display()
                ));
            }
            let hijo = std::process::Command::new(&visor)
                .arg(&p)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("no se pudo abrir el visor: {e}"))?;
            Ok(vec![texto(&format!(
                "Visor abierto con {} (proceso {}). Controles: clic para capturar el ratón y disparar, WASD para moverse, 1-3 cambian el arma, F alterna caminar/volar, Esc suelta el ratón.",
                p.display(),
                hijo.id()
            ))])
        }
        _ => Err(format!("herramienta desconocida: {nombre}")),
    }
}

fn listar(dir: &Path, out: &mut Vec<String>, nivel: usize) {
    let Ok(it) = std::fs::read_dir(dir) else {
        return;
    };
    for e in it.flatten() {
        let p = e.path();
        let nombre = p.strip_prefix(".").unwrap_or(&p).display().to_string();
        if nombre.starts_with('.') || nombre.contains("/.") || nombre == "target" {
            continue;
        }
        if p.is_dir() {
            if nivel < 3 {
                listar(&p, out, nivel + 1);
            }
        } else if out.len() < 500 {
            let kb = e.metadata().map(|m| m.len() / 1024).unwrap_or(0);
            out.push(format!("{nombre} ({kb} KB)"));
        }
    }
}

fn base64(datos: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(datos.len().div_ceil(3) * 4);
    for c in datos.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_estandar() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn rutas_fuera_del_proyecto_no() {
        assert!(ruta_segura("../x.json").is_err());
        assert!(ruta_segura("/etc/passwd").is_err());
        assert!(ruta_segura("a/../../b").is_err());
        assert!(ruta_segura("juegos/a.json").is_ok());
    }

    #[test]
    fn protocolo_basico() {
        let r = atender(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert!(atender(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let r = atender(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert!(r["result"]["tools"].as_array().unwrap().len() >= 10);
        let r = atender(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"guia","arguments":{}}})).unwrap();
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("alActualizar")
        );
        let r = atender(&json!({"jsonrpc":"2.0","id":4,"method":"nada"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }
}
