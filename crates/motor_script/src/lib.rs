//! Lógica de juego en TypeScript.
//!
//! Un guion es un archivo `.ts` con funciones que el motor llama:
//!
//! ```ts
//! export function alIniciar() { motor.log("¡empieza!"); }
//! export function alActualizar(dt: number) {
//!   if (motor.tiempo() > 3 && !hecho) { motor.explotar([10, 2, 10], 2); hecho = true; }
//! }
//! ```
//!
//! El TypeScript se transpila con `deno_ast` (solo se quitan los tipos) y se
//! ejecuta en V8 con `deno_core`. La API está en [`API_TS`] (archivo
//! `motor.d.ts`), pensada para que un LLM la lea y escriba juegos con ella.
//! Todas las posiciones y medidas están en metros.

use deno_core::{Extension, JsRuntime, OpDecl, OpState, RuntimeOptions, op2, v8};
use deno_error::JsErrorBox;
use glam::{IVec3, Vec3};
use motor_actores::{Actores, Blanco, EventoActor, InfoActor, Orden, Relacion};
use motor_escena::TipoActor;
use motor_voxel::estructura::Estructuras;
use motor_voxel::{CHUNK_SIZE, Explosion, ExplosionResult, Material, VOXEL_SIZE, World};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Declaraciones TypeScript de la API del motor (para editores y LLMs).
pub const API_TS: &str = include_str!("motor.d.ts");

/// Lo que hizo el guion en una llamada.
#[derive(Default)]
pub struct Salida {
    /// Cambios en el mundo (para remallar y crear escombros).
    pub cambios: ExplosionResult,
    /// Mensajes de `motor.log` y `console.log`.
    pub registro: Vec<String>,
}

/// Estado que ven las funciones del motor durante una llamada al guion.
struct Contexto {
    mundo: World,
    estructuras: Estructuras,
    actores: Actores,
    eventos: Vec<EventoActor>,
    salida: Salida,
    tiempo: f64,
}

fn ctx(state: &mut OpState) -> &mut Contexto {
    state.borrow_mut::<Contexto>()
}

fn vox(m: f64) -> i32 {
    (m as f32 / VOXEL_SIZE).floor() as i32
}

fn material(nombre: &str) -> Result<Material, JsErrorBox> {
    serde_json::from_value(serde_json::Value::String(nombre.to_lowercase())).map_err(|_| {
        JsErrorBox::type_error(format!(
            "material desconocido \"{nombre}\" (usa: concreto, ladrillo, madera, metal, vidrio, tierra, asfalto, vegetacion, aire)"
        ))
    })
}

fn nombre_material(m: Material) -> String {
    serde_json::to_value(m)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "aire".into())
}

fn ensuciar(c: &mut Contexto, p: IVec3) {
    let k = p.div_euclid(IVec3::splat(CHUNK_SIZE));
    let l = p - k * CHUNK_SIZE;
    let d = &mut c.salida.cambios.dirty_chunks;
    d.push(k);
    for eje in 0..3 {
        let mut o = IVec3::ZERO;
        if l[eje] == 0 {
            o[eje] = -1;
        } else if l[eje] == CHUNK_SIZE - 1 {
            o[eje] = 1;
        } else {
            continue;
        }
        d.push(k + o);
    }
}

fn mezclar(dst: &mut ExplosionResult, r: ExplosionResult) {
    dst.destroyed.extend(r.destroyed);
    dst.debris.extend(r.debris);
    dst.dirty_chunks.extend(r.dirty_chunks);
}

#[op2(fast)]
fn op_motor_explotar(
    state: &mut OpState,
    x: f64,
    y: f64,
    z: f64,
    radio: f64,
    potencia: u32,
) -> u32 {
    let c = ctx(state);
    let e = Explosion {
        center: Vec3::new(x as f32, y as f32, z as f32) / VOXEL_SIZE,
        radius: radio.clamp(0.0, 20.0) as f32 / VOXEL_SIZE,
        power: potencia.min(255) as u8,
    };
    c.actores.explosion(&e, None);
    let r = c.estructuras.explotar(&mut c.mundo, e);
    let n = r.destroyed.len() as u32;
    mezclar(&mut c.salida.cambios, r);
    n
}

#[op2]
#[string]
fn op_motor_material(state: &mut OpState, x: f64, y: f64, z: f64) -> String {
    let c = ctx(state);
    nombre_material(c.mundo.get(IVec3::new(vox(x), vox(y), vox(z))))
}

#[op2(fast)]
fn op_motor_poner(
    state: &mut OpState,
    x: f64,
    y: f64,
    z: f64,
    #[string] mat: &str,
) -> Result<(), JsErrorBox> {
    let m = material(mat)?;
    let c = ctx(state);
    let p = IVec3::new(vox(x), vox(y), vox(z));
    c.mundo.set(p, m);
    ensuciar(c, p);
    Ok(())
}

#[op2(fast)]
#[allow(clippy::too_many_arguments)]
fn op_motor_caja(
    state: &mut OpState,
    x0: f64,
    y0: f64,
    z0: f64,
    x1: f64,
    y1: f64,
    z1: f64,
    #[string] mat: &str,
) -> Result<u32, JsErrorBox> {
    let m = material(mat)?;
    let c = ctx(state);
    let a = IVec3::new(vox(x0.min(x1)), vox(y0.min(y1)), vox(z0.min(z1)));
    let b = IVec3::new(vox(x0.max(x1)), vox(y0.max(y1)), vox(z0.max(z1))) - IVec3::ONE;
    let b = b.max(a);
    let lado = b - a + IVec3::ONE;
    if lado.x as i64 * lado.y as i64 * lado.z as i64 > 64_000_000 {
        return Err(JsErrorBox::range_error(
            "caja demasiado grande (máximo unos 125 000 m³ a 12,5 cm)",
        ));
    }
    c.mundo.fill_box(a, b, m);
    let ka = a.div_euclid(IVec3::splat(CHUNK_SIZE)) - IVec3::ONE;
    let kb = b.div_euclid(IVec3::splat(CHUNK_SIZE)) + IVec3::ONE;
    for ky in ka.y..=kb.y {
        for kz in ka.z..=kb.z {
            for kx in ka.x..=kb.x {
                c.salida.cambios.dirty_chunks.push(IVec3::new(kx, ky, kz));
            }
        }
    }
    Ok((lado.x * lado.y * lado.z) as u32)
}

#[op2(fast)]
fn op_motor_altura_suelo(state: &mut OpState, x: f64, z: f64) -> f64 {
    let c = ctx(state);
    let (vx, vz) = (vox(x), vox(z));
    let mut y = (400.0 / VOXEL_SIZE) as i32;
    while y > -64 {
        if c.mundo.get(IVec3::new(vx, y, vz)).is_solid() {
            return ((y + 1) as f32 * VOXEL_SIZE) as f64;
        }
        y -= 1;
    }
    0.0
}

#[op2(fast)]
fn op_motor_tiempo(state: &mut OpState) -> f64 {
    ctx(state).tiempo
}

#[op2]
#[serde]
fn op_motor_jugador(state: &mut OpState) -> Option<[f32; 3]> {
    ctx(state)
        .actores
        .jugador
        .as_ref()
        .filter(|j| j.activo)
        .map(|j| (j.posicion * VOXEL_SIZE).to_array())
}

/// Salud del jugador, o -1 si no hay jugador en juego.
#[op2(fast)]
fn op_motor_salud_jugador(state: &mut OpState) -> f64 {
    ctx(state)
        .actores
        .jugador
        .as_ref()
        .filter(|j| j.activo)
        .map_or(-1.0, |j| j.salud as f64)
}

fn tipo_actor(t: &str) -> Result<TipoActor, JsErrorBox> {
    serde_json::from_value(serde_json::Value::String(t.to_owned())).map_err(|_| {
        JsErrorBox::type_error(format!(
            "tipo de actor desconocido \"{t}\" (usa: zombie, pandillero, civil, policia)"
        ))
    })
}

fn blanco(v: &serde_json::Value) -> Result<Blanco, JsErrorBox> {
    match v {
        serde_json::Value::String(s) if s == "jugador" => Ok(Blanco::Jugador),
        serde_json::Value::Number(n) if n.as_u64().is_some() => {
            Ok(Blanco::Actor(n.as_u64().unwrap_or(0) as u32))
        }
        _ => Err(JsErrorBox::type_error(format!(
            "se esperaba el id de un actor (número) o \"jugador\", llegó: {v}"
        ))),
    }
}

fn punto_vox(c: &Contexto, x: f64, y: f64, z: f64) -> Vec3 {
    let (vx, vz) = (x as f32 / VOXEL_SIZE, z as f32 / VOXEL_SIZE);
    let vy = motor_actores::piso(&c.mundo, vx, vz, (y as f32 + 1.0) / VOXEL_SIZE);
    Vec3::new(vx, vy, vz)
}

#[op2(fast)]
#[allow(clippy::too_many_arguments)]
fn op_motor_aparecer(
    state: &mut OpState,
    #[string] tipo: &str,
    x: f64,
    y: f64,
    z: f64,
    con_y: bool,
    #[string] faccion: &str,
    salud: f64,
) -> Result<u32, JsErrorBox> {
    let t = tipo_actor(tipo)?;
    let c = ctx(state);
    if c.actores.vivos() >= 5000 {
        return Err(JsErrorBox::range_error("máximo 5000 actores vivos"));
    }
    let f = (!faccion.is_empty()).then(|| c.actores.facciones.crear(faccion, None));
    let id = c.actores.aparecer(
        &c.mundo,
        t,
        Vec3::new(x as f32, 0.0, z as f32),
        con_y.then_some(y as f32),
        f,
    );
    if salud > 0.0
        && let Some(a) = c.actores.get_mut(id)
    {
        a.salud = salud as f32;
        a.salud_max = a.salud_max.max(a.salud);
    }
    Ok(id)
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Filtro {
    tipo: Option<String>,
    faccion: Option<String>,
    vivos: Option<bool>,
    cerca: Option<[f32; 3]>,
    radio: Option<f32>,
}

#[op2]
#[serde]
fn op_motor_actores(
    state: &mut OpState,
    #[serde] filtro: Filtro,
) -> Result<Vec<InfoActor>, JsErrorBox> {
    let c = ctx(state);
    let tipo = filtro.tipo.as_deref().map(tipo_actor).transpose()?;
    let faccion = filtro.faccion.as_deref().map(|f| c.actores.facciones.id(f));
    let cerca = filtro.cerca.map(Vec3::from_array);
    let radio = filtro.radio.unwrap_or(20.0);
    let vivos = filtro.vivos.unwrap_or(true);
    Ok(c.actores
        .lista()
        .iter()
        .filter(|a| tipo.is_none_or(|t| a.tipo == t))
        .filter(|a| faccion.is_none_or(|f| Some(a.faccion) == f))
        .filter(|a| !vivos || a.vivo())
        .filter(|a| cerca.is_none_or(|p| (a.cuerpo.posicion * VOXEL_SIZE).distance(p) <= radio))
        .map(|a| c.actores.info(a))
        .collect())
}

#[op2]
#[serde]
fn op_motor_actor(state: &mut OpState, id: u32) -> Option<InfoActor> {
    let c = ctx(state);
    c.actores.get(id).map(|a| c.actores.info(a))
}

#[op2(fast)]
fn op_motor_mover(state: &mut OpState, id: u32, x: f64, y: f64, z: f64) -> bool {
    let c = ctx(state);
    let p = punto_vox(c, x, y, z);
    c.actores
        .get_mut(id)
        .map(|a| a.orden = Orden::Ir(p))
        .is_some()
}

#[op2]
fn op_motor_patrullar(state: &mut OpState, id: u32, #[serde] puntos: Vec<[f64; 3]>) -> bool {
    let c = ctx(state);
    let pts: Vec<Vec3> = puntos
        .iter()
        .take(256)
        .map(|p| punto_vox(c, p[0], p[1], p[2]))
        .collect();
    if pts.is_empty() {
        return false;
    }
    c.actores
        .get_mut(id)
        .map(|a| a.orden = Orden::Patrullar(pts, 0))
        .is_some()
}

#[op2(fast)]
fn op_motor_ordenar(state: &mut OpState, id: u32, quieto: bool) -> bool {
    ctx(state)
        .actores
        .get_mut(id)
        .map(|a| a.orden = if quieto { Orden::Quieto } else { Orden::Libre })
        .is_some()
}

#[op2]
fn op_motor_atacar(
    state: &mut OpState,
    id: u32,
    #[serde] objetivo: serde_json::Value,
) -> Result<bool, JsErrorBox> {
    let b = blanco(&objetivo)?;
    Ok(ctx(state).actores.atacar(id, b))
}

#[op2]
fn op_motor_danar(
    state: &mut OpState,
    #[serde] objetivo: serde_json::Value,
    cantidad: f64,
) -> Result<(), JsErrorBox> {
    let b = blanco(&objetivo)?;
    ctx(state).actores.danar(b, cantidad as f32, None);
    Ok(())
}

#[op2(fast)]
fn op_motor_eliminar(state: &mut OpState, id: u32) -> bool {
    ctx(state).actores.eliminar(id)
}

#[op2]
#[string]
fn op_motor_relacion(
    state: &mut OpState,
    #[string] a: &str,
    #[string] b: &str,
    #[string] r: &str,
) -> Result<String, JsErrorBox> {
    let c = ctx(state);
    let fa = c.actores.facciones.crear(a, None);
    let fb = c.actores.facciones.crear(b, None);
    if !r.is_empty() {
        let rel = Relacion::desde(r).ok_or_else(|| {
            JsErrorBox::type_error(format!(
                "relación desconocida \"{r}\" (usa: aliado, neutral, hostil)"
            ))
        })?;
        c.actores.facciones.fijar(fa, fb, rel);
    }
    Ok(match c.actores.facciones.relacion(fa, fb) {
        Relacion::Aliado => "aliado",
        Relacion::Neutral => "neutral",
        Relacion::Hostil => "hostil",
    }
    .into())
}

#[op2(fast)]
fn op_motor_ruido(state: &mut OpState, x: f64, y: f64, z: f64, radio: f64) {
    let p = Vec3::new(x as f32, y as f32, z as f32) / VOXEL_SIZE;
    ctx(state)
        .actores
        .ruido(p, radio.clamp(0.0, 500.0) as f32 / VOXEL_SIZE);
}

#[op2]
#[serde]
fn op_motor_eventos(state: &mut OpState) -> Vec<EventoActor> {
    ctx(state).eventos.clone()
}

#[op2(fast)]
fn op_motor_log(state: &mut OpState, #[string] s: &str) {
    let c = ctx(state);
    if c.salida.registro.len() < 10_000 {
        c.salida.registro.push(s.to_owned());
    }
}

const PRELUDIO: &str = r#"
(() => {
  const ops = Deno.core.ops;
  const xyz = (p) => {
    const v = Array.isArray(p) ? p : (p && typeof p === "object" ? [p.x, p.y, p.z] : null);
    if (!v || v.length !== 3 || !v.every((n) => typeof n === "number" && Number.isFinite(n)))
      throw new TypeError("se esperaba un punto [x, y, z] o {x, y, z} en metros, llegó: " + JSON.stringify(p));
    return v;
  };
  const conVector = (a) => ({ ...a, posicion: { x: a.posicion[0], y: a.posicion[1], z: a.posicion[2] } });
  const texto = (a) => a.map((v) => typeof v === "string" ? v : (() => { try { return JSON.stringify(v); } catch { return String(v); } })()).join(" ");
  globalThis.motor = Object.freeze({
    explotar(p, radio = 1.5, potencia = 6) { const [x, y, z] = xyz(p); return ops.op_motor_explotar(x, y, z, radio, potencia); },
    material(p) { const [x, y, z] = xyz(p); return ops.op_motor_material(x, y, z); },
    poner(p, material) { const [x, y, z] = xyz(p); ops.op_motor_poner(x, y, z, material); },
    caja(min, max, material) { const [a, b, c] = xyz(min), [d, e, f] = xyz(max); return ops.op_motor_caja(a, b, c, d, e, f, material); },
    alturaSuelo(x, z) { return ops.op_motor_altura_suelo(x, z); },
    tiempo() { return ops.op_motor_tiempo(); },
    jugador() { const j = ops.op_motor_jugador(); return j ? { x: j[0], y: j[1], z: j[2] } : null; },
    log(...a) { ops.op_motor_log(texto(a)); },
    saludJugador() { const s = ops.op_motor_salud_jugador(); return s < 0 ? null : s; },
    aparecer(tipo, p, opciones = {}) {
      const v = Array.isArray(p) ? p : (p && typeof p === "object" ? [p.x, p.y, p.z] : null);
      if (!v || (v.length !== 2 && v.length !== 3)) throw new TypeError("aparecer: se esperaba [x, z] o [x, y, z] en metros, llegó: " + JSON.stringify(p));
      const [x, y, z] = v.length === 2 ? [v[0], 0, v[1]] : v;
      return ops.op_motor_aparecer(String(tipo), x, y, z, v.length === 3 && Number.isFinite(y), String(opciones.faccion ?? ""), Number(opciones.salud ?? 0));
    },
    actores(filtro = {}) {
      const f = { ...filtro };
      if (f.cerca !== undefined) f.cerca = xyz(f.cerca);
      return ops.op_motor_actores(f).map(conVector);
    },
    actor(id) { const a = ops.op_motor_actor(id); return a ? conVector(a) : null; },
    mover(id, p) { const [x, y, z] = xyz(p); return ops.op_motor_mover(id, x, y, z); },
    patrullar(id, puntos) { return ops.op_motor_patrullar(id, puntos.map(xyz)); },
    quieto(id) { return ops.op_motor_ordenar(id, true); },
    libre(id) { return ops.op_motor_ordenar(id, false); },
    atacar(id, objetivo) { return ops.op_motor_atacar(id, objetivo); },
    danar(objetivo, cantidad) { ops.op_motor_danar(objetivo, cantidad); },
    curar(objetivo, cantidad) { ops.op_motor_danar(objetivo, -Math.abs(cantidad)); },
    eliminar(id) { return ops.op_motor_eliminar(id); },
    relacion(a, b, r) { return ops.op_motor_relacion(String(a), String(b), r === undefined ? "" : String(r)); },
    ruido(p, radio = 40) { const [x, y, z] = xyz(p); ops.op_motor_ruido(x, y, z, radio); },
    eventos() { return ops.op_motor_eventos(); },
  });
  globalThis.console = Object.freeze({ log: motor.log, info: motor.log, warn: motor.log, error: motor.log, debug: motor.log });
})();
"#;

/// Lo que el guion puede tocar durante una llamada.
pub struct Juego<'a> {
    pub mundo: &'a mut World,
    pub estructuras: &'a mut Estructuras,
    pub actores: &'a mut Actores,
}

/// Un guion cargado y listo para ejecutar.
pub struct Guion {
    rt: JsRuntime,
    /// V8 a veces programa tareas diferidas: necesitan un runtime de tokio.
    tokio: tokio::runtime::Runtime,
    nombre: String,
    limite: Duration,
    plazo: Arc<AtomicU64>,
    inicio: Instant,
    tiempo: f64,
}

/// Quita los tipos de TypeScript y deja un script clásico: las funciones
/// exportadas quedan como funciones globales que el motor puede llamar.
pub fn transpilar(nombre: &str, ts: &str) -> Result<String, String> {
    let espec =
        deno_ast::ModuleSpecifier::parse(&format!("file:///{}", nombre.trim_start_matches('/')))
            .map_err(|e| e.to_string())?;
    let parsed = deno_ast::parse_module(deno_ast::ParseParams {
        specifier: espec,
        text: ts.into(),
        media_type: deno_ast::MediaType::TypeScript,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    })
    .map_err(|e| format!("error de sintaxis: {e}"))?;
    let js = parsed
        .transpile(
            &deno_ast::TranspileOptions::default(),
            &deno_ast::TranspileModuleOptions::default(),
            &deno_ast::EmitOptions {
                source_map: deno_ast::SourceMapOption::None,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?
        .into_source()
        .text;
    let mut out = String::with_capacity(js.len());
    for linea in js.lines() {
        let t = linea.trim_start();
        if t.starts_with("import ") {
            return Err(format!(
                "{nombre}: los guiones son de un solo archivo; no uses import (la API está en el objeto global `motor`)"
            ));
        }
        if t.starts_with("export {")
            || t.starts_with("export default ") && t.ends_with(';') && !t.contains("function")
        {
            continue;
        }
        let sin = if let Some(r) = t.strip_prefix("export default ") {
            r
        } else if let Some(r) = t.strip_prefix("export ") {
            r
        } else {
            linea
        };
        out.push_str(sin);
        out.push('\n');
    }
    Ok(out)
}

impl Guion {
    /// Carga un guion TypeScript. `limite` es el tiempo máximo de cada llamada
    /// (un bucle infinito se corta en vez de colgar el juego).
    pub fn cargar(nombre: &str, ts: &str, limite: Duration) -> Result<Self, String> {
        let js = transpilar(nombre, ts)?;
        let tokio = tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|e| e.to_string())?;
        let _dentro = tokio.enter();
        const OPS: &[OpDecl] = &[
            op_motor_explotar(),
            op_motor_material(),
            op_motor_poner(),
            op_motor_caja(),
            op_motor_altura_suelo(),
            op_motor_tiempo(),
            op_motor_jugador(),
            op_motor_log(),
            op_motor_salud_jugador(),
            op_motor_aparecer(),
            op_motor_actores(),
            op_motor_actor(),
            op_motor_mover(),
            op_motor_patrullar(),
            op_motor_ordenar(),
            op_motor_atacar(),
            op_motor_danar(),
            op_motor_eliminar(),
            op_motor_relacion(),
            op_motor_ruido(),
            op_motor_eventos(),
        ];
        let ext = Extension {
            name: "motor",
            ops: std::borrow::Cow::Borrowed(OPS),
            ..Default::default()
        };
        let mut rt = JsRuntime::new(RuntimeOptions {
            extensions: vec![ext],
            ..Default::default()
        });
        rt.op_state().borrow_mut().put(Contexto {
            mundo: World::new(),
            estructuras: Estructuras::new(),
            actores: Actores::new(),
            eventos: Vec::new(),
            salida: Salida::default(),
            tiempo: 0.0,
        });
        // Vigilante: corta una llamada que se pasa del límite.
        let plazo = Arc::new(AtomicU64::new(0));
        let inicio = Instant::now();
        {
            let plazo = plazo.clone();
            let isolate = rt.v8_isolate().thread_safe_handle();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(5));
                    if Arc::strong_count(&plazo) == 1 {
                        return;
                    }
                    let p = plazo.load(Ordering::Relaxed);
                    if p != 0 && inicio.elapsed().as_micros() as u64 > p {
                        plazo.store(0, Ordering::Relaxed);
                        isolate.terminate_execution();
                    }
                }
            });
        }
        drop(_dentro);
        let mut g = Guion {
            rt,
            tokio,
            nombre: nombre.to_owned(),
            limite,
            plazo,
            inicio,
            tiempo: 0.0,
        };
        g.ejecutar_js("<motor>", PRELUDIO.to_owned())
            .map_err(|e| format!("preludio: {e}"))?;
        g.ejecutar_js(nombre, js)?;
        Ok(g)
    }

    fn ejecutar_js(&mut self, nombre: &str, js: String) -> Result<(), String> {
        let _dentro = self.tokio.enter();
        let fin = self.inicio.elapsed() + self.limite;
        self.plazo.store(fin.as_micros() as u64, Ordering::Relaxed);
        let r = self.rt.execute_script(nombre.to_owned(), js);
        self.plazo.store(0, Ordering::Relaxed);
        match r {
            Ok(_) => Ok(()),
            Err(e) => {
                let corto = self.rt.v8_isolate().is_execution_terminating();
                self.rt.v8_isolate().cancel_terminate_execution();
                if corto || e.to_string().contains("execution terminated") {
                    Err(format!(
                        "{}: la llamada tardó más de {} ms (¿un bucle infinito?)",
                        self.nombre,
                        self.limite.as_millis()
                    ))
                } else {
                    Err(format!("{}: {e}", self.nombre))
                }
            }
        }
    }

    /// Pone el mundo en el contexto del guion durante una llamada.
    fn prestar(&mut self, j: &mut Juego, eventos: Vec<EventoActor>) {
        let st = self.rt.op_state();
        let mut st = st.borrow_mut();
        let c = st.borrow_mut::<Contexto>();
        std::mem::swap(&mut c.mundo, j.mundo);
        std::mem::swap(&mut c.estructuras, j.estructuras);
        std::mem::swap(&mut c.actores, j.actores);
        c.eventos = eventos;
        c.tiempo = self.tiempo;
        c.salida = Salida::default();
    }

    fn devolver(&mut self, j: &mut Juego) -> Salida {
        let st = self.rt.op_state();
        let mut st = st.borrow_mut();
        let c = st.borrow_mut::<Contexto>();
        std::mem::swap(&mut c.mundo, j.mundo);
        std::mem::swap(&mut c.estructuras, j.estructuras);
        std::mem::swap(&mut c.actores, j.actores);
        c.eventos.clear();
        let mut salida = std::mem::take(&mut c.salida);
        let d = &mut salida.cambios.dirty_chunks;
        d.sort_by_key(|k| (k.y, k.z, k.x));
        d.dedup();
        salida
    }

    /// Llama a una función del guion si existe (`alIniciar`, `alActualizar`…),
    /// con el mundo prestado durante la llamada.
    fn llamar(
        &mut self,
        j: &mut Juego,
        eventos: Vec<EventoActor>,
        llamada: String,
    ) -> Result<Salida, String> {
        self.prestar(j, eventos);
        let r = self.ejecutar_js("<llamada>", llamada);
        let salida = self.devolver(j);
        r.map(|_| salida)
    }

    pub fn al_iniciar(&mut self, j: &mut Juego) -> Result<Salida, String> {
        self.llamar(
            j,
            Vec::new(),
            "typeof alIniciar === 'function' && alIniciar();".into(),
        )
    }

    /// Avanza el tiempo de juego `dt` segundos y llama a `alActualizar(dt)`.
    /// `eventos` son los de los actores desde la llamada anterior (`motor.eventos()`).
    pub fn al_actualizar(
        &mut self,
        j: &mut Juego,
        eventos: Vec<EventoActor>,
        dt: f32,
    ) -> Result<Salida, String> {
        self.tiempo += dt as f64;
        self.llamar(
            j,
            eventos,
            format!("typeof alActualizar === 'function' && alActualizar({dt});"),
        )
    }

    /// Evalúa una expresión y devuelve su valor como JSON (para pruebas y para
    /// que una IA inspeccione el estado del guion). El mundo se presta durante
    /// la evaluación, como en las demás llamadas.
    pub fn evaluar(&mut self, j: &mut Juego, expr: &str) -> Result<String, String> {
        self.prestar(j, Vec::new());
        let _dentro = self.tokio.enter();
        let codigo = format!(
            "(() => {{ try {{ return JSON.stringify({expr}); }} catch (e) {{ return JSON.stringify('error: ' + String(e)); }} }})()"
        );
        let fin = self.inicio.elapsed() + self.limite;
        self.plazo.store(fin.as_micros() as u64, Ordering::Relaxed);
        let r = self.rt.execute_script("<evaluar>", codigo);
        self.plazo.store(0, Ordering::Relaxed);
        let texto = match r {
            Ok(v) => {
                deno_core::scope!(scope, &mut self.rt);
                let local = v8::Local::new(scope, v);
                Ok(local.to_rust_string_lossy(scope))
            }
            Err(e) => {
                self.rt.v8_isolate().cancel_terminate_execution();
                Err(e.to_string())
            }
        };
        self.devolver(j);
        texto
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct J;
    impl J {
        fn de<'a>(
            mundo: &'a mut World,
            estructuras: &'a mut Estructuras,
            actores: &'a mut Actores,
        ) -> Juego<'a> {
            Juego {
                mundo,
                estructuras,
                actores,
            }
        }
    }

    fn suelo() -> World {
        let mut w = World::new();
        w.fill_box(
            IVec3::new(-40, 0, -40),
            IVec3::new(120, 0, 120),
            Material::RocaBase,
        );
        w
    }

    #[test]
    fn typescript_con_tipos_y_exportes() {
        let ts = r#"
            interface Punto { x: number; y: number; z: number }
            let veces: number = 0;
            export function alIniciar(): void {
              const p: Punto = { x: 2, y: 0, z: 2 };
              motor.caja(p, [4, 3, 4], "ladrillo");
              motor.log("hola", { n: 1 });
            }
            export function alActualizar(dt: number) { veces++; }
        "#;
        let mut g = Guion::cargar("juego.ts", ts, Duration::from_millis(500)).unwrap();
        let mut w = suelo();
        let mut e = Estructuras::new();
        let mut act = Actores::new();
        let s = g.al_iniciar(&mut J::de(&mut w, &mut e, &mut act)).unwrap();
        assert_eq!(s.registro, vec!["hola {\"n\":1}"]);
        assert!(!s.cambios.dirty_chunks.is_empty());
        assert_eq!(
            nombre_material(w.get(IVec3::new(vox(3.0), vox(1.0), vox(3.0)))),
            "ladrillo"
        );
        for _ in 0..3 {
            g.al_actualizar(&mut J::de(&mut w, &mut e, &mut act), Vec::new(), 0.1)
                .unwrap();
        }
        assert_eq!(
            g.evaluar(&mut J::de(&mut w, &mut e, &mut act), "veces")
                .unwrap(),
            "3"
        );
        assert_eq!(
            g.evaluar(
                &mut J::de(&mut w, &mut e, &mut act),
                "motor.material([3, 1, 3])"
            )
            .unwrap(),
            "\"ladrillo\""
        );
    }

    #[test]
    fn explotar_desde_el_guion() {
        let ts = r#"export function alActualizar() { if (motor.tiempo() > 0.25) { motor.explotar([3, 1.5, 3], 1); } }"#;
        let mut g = Guion::cargar("b.ts", ts, Duration::from_millis(500)).unwrap();
        let mut w = suelo();
        w.fill_box(
            IVec3::new(vox(2.0), 1, vox(2.0)),
            IVec3::new(vox(4.0), vox(3.0), vox(4.0)),
            Material::Concreto,
        );
        let mut e = Estructuras::new();
        let mut act = Actores::new();
        let s = g
            .al_actualizar(&mut J::de(&mut w, &mut e, &mut act), Vec::new(), 0.1)
            .unwrap();
        assert!(s.cambios.destroyed.is_empty());
        g.al_actualizar(&mut J::de(&mut w, &mut e, &mut act), Vec::new(), 0.1)
            .unwrap();
        let s = g
            .al_actualizar(&mut J::de(&mut w, &mut e, &mut act), Vec::new(), 0.1)
            .unwrap();
        assert!(!s.cambios.destroyed.is_empty());
    }

    #[test]
    fn un_bucle_infinito_se_corta() {
        let ts = "export function alActualizar() { while (true) {} }";
        let mut g = Guion::cargar("c.ts", ts, Duration::from_millis(100)).unwrap();
        let mut w = suelo();
        let mut e = Estructuras::new();
        let mut act = Actores::new();
        let t = Instant::now();
        let r = g.al_actualizar(&mut J::de(&mut w, &mut e, &mut act), Vec::new(), 0.1);
        assert!(r.err().unwrap().contains("bucle infinito"));
        assert!(t.elapsed() < Duration::from_secs(2));
        // El guion sigue usable después.
        assert_eq!(
            g.evaluar(&mut J::de(&mut w, &mut e, &mut act), "1 + 1")
                .unwrap(),
            "2"
        );
        // Y el mundo volvió a su dueño.
        assert!(w.get(IVec3::ZERO).is_solid());
    }

    #[test]
    fn actores_desde_el_guion() {
        let ts = r#"
            let z = 0;
            export function alIniciar() {
              motor.relacion("rojos", "azules", "hostil");
              z = motor.aparecer("zombie", [2, 2]);
              motor.aparecer("pandillero", [10, 0, 10], { faccion: "rojos", salud: 50 });
            }
            export function alActualizar() {
              for (const e of motor.eventos()) if (e.tipo === "muerte") motor.log("murió", e.id);
            }
        "#;
        let mut g = Guion::cargar("f.ts", ts, Duration::from_millis(500)).unwrap();
        let mut w = suelo();
        let mut e = Estructuras::new();
        let mut act = Actores::new();
        g.al_iniciar(&mut J::de(&mut w, &mut e, &mut act)).unwrap();
        assert_eq!(act.lista().len(), 2);
        assert_eq!(
            g.evaluar(
                &mut J::de(&mut w, &mut e, &mut act),
                "motor.actores({ faccion: 'rojos' })[0].salud"
            )
            .unwrap(),
            "50"
        );
        assert_eq!(
            g.evaluar(
                &mut J::de(&mut w, &mut e, &mut act),
                "motor.relacion('azules', 'rojos')"
            )
            .unwrap(),
            "\"hostil\""
        );
        g.evaluar(&mut J::de(&mut w, &mut e, &mut act), "motor.danar(z, 500)")
            .unwrap();
        let ev = act.tomar_eventos();
        assert_eq!(ev.len(), 1);
        let s = g
            .al_actualizar(&mut J::de(&mut w, &mut e, &mut act), ev, 0.1)
            .unwrap();
        assert_eq!(s.registro, vec!["murió 1"]);
        let err = g
            .evaluar(
                &mut J::de(&mut w, &mut e, &mut act),
                "motor.aparecer('dragon', [0, 0])",
            )
            .unwrap();
        assert!(err.contains("tipo de actor desconocido"), "{err}");
    }

    #[test]
    fn errores_claros() {
        let e = Guion::cargar(
            "d.ts",
            "export function alIniciar( {",
            Duration::from_millis(100),
        )
        .err()
        .unwrap();
        assert!(e.contains("sintaxis"), "{e}");
        let mut g = Guion::cargar(
            "e.ts",
            "export function alIniciar() { motor.poner([0,0,0], 'oro'); }",
            Duration::from_millis(100),
        )
        .unwrap();
        let mut w = suelo();
        let mut es = Estructuras::new();
        let mut act = Actores::new();
        let e = g
            .al_iniciar(&mut J::de(&mut w, &mut es, &mut act))
            .err()
            .unwrap();
        assert!(e.contains("material desconocido"), "{e}");
    }
}
