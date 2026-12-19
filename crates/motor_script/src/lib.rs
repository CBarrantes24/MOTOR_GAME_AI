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
    salida: Salida,
    tiempo: f64,
    jugador: Option<[f32; 3]>,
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
    ctx(state).jugador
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
  });
  globalThis.console = Object.freeze({ log: motor.log, info: motor.log, warn: motor.log, error: motor.log, debug: motor.log });
})();
"#;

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
            salida: Salida::default(),
            tiempo: 0.0,
            jugador: None,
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
    fn prestar(&mut self, mundo: &mut World, estructuras: &mut Estructuras, jugador: Option<Vec3>) {
        let st = self.rt.op_state();
        let mut st = st.borrow_mut();
        let c = st.borrow_mut::<Contexto>();
        std::mem::swap(&mut c.mundo, mundo);
        std::mem::swap(&mut c.estructuras, estructuras);
        c.tiempo = self.tiempo;
        c.jugador = jugador.map(|p| p.to_array());
        c.salida = Salida::default();
    }

    fn devolver(&mut self, mundo: &mut World, estructuras: &mut Estructuras) -> Salida {
        let st = self.rt.op_state();
        let mut st = st.borrow_mut();
        let c = st.borrow_mut::<Contexto>();
        std::mem::swap(&mut c.mundo, mundo);
        std::mem::swap(&mut c.estructuras, estructuras);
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
        mundo: &mut World,
        estructuras: &mut Estructuras,
        jugador: Option<Vec3>,
        llamada: String,
    ) -> Result<Salida, String> {
        self.prestar(mundo, estructuras, jugador);
        let r = self.ejecutar_js("<llamada>", llamada);
        let salida = self.devolver(mundo, estructuras);
        r.map(|_| salida)
    }

    pub fn al_iniciar(
        &mut self,
        mundo: &mut World,
        estructuras: &mut Estructuras,
        jugador: Option<Vec3>,
    ) -> Result<Salida, String> {
        self.llamar(
            mundo,
            estructuras,
            jugador,
            "typeof alIniciar === 'function' && alIniciar();".into(),
        )
    }

    /// Avanza el tiempo de juego `dt` segundos y llama a `alActualizar(dt)`.
    pub fn al_actualizar(
        &mut self,
        mundo: &mut World,
        estructuras: &mut Estructuras,
        jugador: Option<Vec3>,
        dt: f32,
    ) -> Result<Salida, String> {
        self.tiempo += dt as f64;
        self.llamar(
            mundo,
            estructuras,
            jugador,
            format!("typeof alActualizar === 'function' && alActualizar({dt});"),
        )
    }

    /// Evalúa una expresión y devuelve su valor como JSON (para pruebas y para
    /// que una IA inspeccione el estado del guion). El mundo se presta durante
    /// la evaluación, como en las demás llamadas.
    pub fn evaluar(
        &mut self,
        mundo: &mut World,
        estructuras: &mut Estructuras,
        expr: &str,
    ) -> Result<String, String> {
        self.prestar(mundo, estructuras, None);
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
        self.devolver(mundo, estructuras);
        texto
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let s = g.al_iniciar(&mut w, &mut e, None).unwrap();
        assert_eq!(s.registro, vec!["hola {\"n\":1}"]);
        assert!(!s.cambios.dirty_chunks.is_empty());
        assert_eq!(
            nombre_material(w.get(IVec3::new(vox(3.0), vox(1.0), vox(3.0)))),
            "ladrillo"
        );
        for _ in 0..3 {
            g.al_actualizar(&mut w, &mut e, None, 0.1).unwrap();
        }
        assert_eq!(g.evaluar(&mut w, &mut e, "veces").unwrap(), "3");
        assert_eq!(
            g.evaluar(&mut w, &mut e, "motor.material([3, 1, 3])")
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
        let s = g.al_actualizar(&mut w, &mut e, None, 0.1).unwrap();
        assert!(s.cambios.destroyed.is_empty());
        g.al_actualizar(&mut w, &mut e, None, 0.1).unwrap();
        let s = g.al_actualizar(&mut w, &mut e, None, 0.1).unwrap();
        assert!(!s.cambios.destroyed.is_empty());
    }

    #[test]
    fn un_bucle_infinito_se_corta() {
        let ts = "export function alActualizar() { while (true) {} }";
        let mut g = Guion::cargar("c.ts", ts, Duration::from_millis(100)).unwrap();
        let mut w = suelo();
        let mut e = Estructuras::new();
        let t = Instant::now();
        let r = g.al_actualizar(&mut w, &mut e, None, 0.1);
        assert!(r.err().unwrap().contains("bucle infinito"));
        assert!(t.elapsed() < Duration::from_secs(2));
        // El guion sigue usable después.
        assert_eq!(g.evaluar(&mut w, &mut e, "1 + 1").unwrap(), "2");
        // Y el mundo volvió a su dueño.
        assert!(w.get(IVec3::ZERO).is_solid());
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
        let e = g.al_iniciar(&mut w, &mut es, None).err().unwrap();
        assert!(e.contains("material desconocido"), "{e}");
    }
}
