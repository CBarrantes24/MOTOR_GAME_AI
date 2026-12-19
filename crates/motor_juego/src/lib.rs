//! Partidas sin ventana: construir una escena, correr su guion TypeScript,
//! simular la física y sacar capturas. Lo usan la CLI (`motor`) y el
//! servidor MCP (`motor-mcp`), para que una IA pueda crear y probar juegos.

use motor_actores::{Actores, EventoActor, Resumen};
use motor_escena::Escena;
use motor_script::{Guion, Juego};
use motor_voxel::estructura::Estructuras;
use motor_voxel::{World, mesh};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Paso de simulación sin ventana (30 cuadros por segundo).
pub const DT: f32 = 1.0 / 30.0;

/// Lee una escena de un archivo JSON.
pub fn leer_escena(ruta: &Path) -> Result<Escena, String> {
    let txt = std::fs::read_to_string(ruta)
        .map_err(|e| format!("no se pudo leer {}: {e}", ruta.display()))?;
    Escena::from_json(&txt)
}

/// Carpeta donde se buscan los archivos que nombra la escena (su guion).
pub fn base_de(ruta: &Path) -> PathBuf {
    ruta.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Carga el guion de una escena, si tiene.
pub fn cargar_guion(e: &Escena, base: &Path) -> Result<Option<Guion>, String> {
    let Some(archivo) = &e.script else {
        return Ok(None);
    };
    let ruta = base.join(archivo);
    let ts = std::fs::read_to_string(&ruta)
        .map_err(|err| format!("no se pudo leer el guion {}: {err}", ruta.display()))?;
    Guion::cargar(archivo, &ts, Duration::from_millis(250)).map(Some)
}

/// Una partida en curso sin ventana.
pub struct Partida {
    pub escena: Escena,
    pub mundo: World,
    pub estructuras: Estructuras,
    /// Personajes (zombies, pandilleros, civiles, policías).
    pub actores: Actores,
    pub guion: Option<Guion>,
    /// Eventos de los actores que importan (muertes, infecciones…), con su segundo.
    pub eventos: Vec<(f32, EventoActor)>,
    /// Segundos de juego simulados.
    pub tiempo: f32,
    /// Lo que escribió el guion (`motor.log`).
    pub registro: Vec<String>,
    /// Errores del guion (se deja de llamar tras 20).
    pub errores: Vec<String>,
}

impl Partida {
    /// Construye el mundo, carga el guion y llama a `alIniciar`.
    pub fn nueva(escena: Escena, base: &Path) -> Result<Self, String> {
        let guion = cargar_guion(&escena, base)?;
        let (mundo, inicio) = escena.construir_con_inicio();
        let actores = Actores::desde_escena(&escena, &mundo, inicio.map(glam::Vec3::from_array));
        let mut p = Partida {
            escena,
            mundo,
            estructuras: Estructuras::new(),
            actores,
            guion,
            eventos: Vec::new(),
            tiempo: 0.0,
            registro: Vec::new(),
            errores: Vec::new(),
        };
        if let Some(g) = &mut p.guion {
            let r = g.al_iniciar(&mut Juego {
                mundo: &mut p.mundo,
                estructuras: &mut p.estructuras,
                actores: &mut p.actores,
            });
            p.recibir(r);
        }
        Ok(p)
    }

    /// Explosión que además hiere a los personajes cercanos.
    pub fn explotar(&mut self, e: motor_voxel::Explosion) -> motor_voxel::ExplosionResult {
        self.actores.explosion(&e, None);
        self.estructuras.explotar(&mut self.mundo, e)
    }

    /// Mallas de los personajes (metros) para dibujarlos en una captura.
    pub fn mallas_actores(&self) -> Vec<(mesh::ChunkMesh, glam::Mat4)> {
        mallas_actores(&self.actores)
    }

    fn recibir(&mut self, r: Result<motor_script::Salida, String>) {
        match r {
            Ok(s) => {
                for d in &s.cambios.debris {
                    self.mundo.settle_debris(d);
                }
                for l in s.registro {
                    self.registro.push(format!("[{:.2} s] {l}", self.tiempo));
                }
            }
            Err(e) => {
                self.errores.push(format!("[{:.2} s] {e}", self.tiempo));
            }
        }
    }

    /// Avanza `segundos` de juego: daño estructural y guion (`alActualizar`).
    pub fn avanzar(&mut self, segundos: f32) {
        let fin = self.tiempo + segundos.max(0.0);
        while self.tiempo + DT * 0.5 < fin {
            if self.estructuras.activo() {
                let r = self.estructuras.paso(&mut self.mundo, DT);
                let mut piezas: Vec<_> = r.debris.iter().collect();
                piezas.sort_by_key(|d| d.min.y);
                for d in piezas {
                    self.mundo.settle_debris(d);
                }
            }
            let r = self
                .actores
                .paso(&mut self.mundo, &mut self.estructuras, DT);
            for d in &r.debris {
                self.mundo.settle_debris(d);
            }
            let eventos = self.actores.tomar_eventos();
            for e in &eventos {
                if !matches!(e, EventoActor::Disparo { .. }) && self.eventos.len() < 5000 {
                    self.eventos.push((self.tiempo, e.clone()));
                }
            }
            if self.errores.len() < 20
                && let Some(g) = &mut self.guion
            {
                let r = g.al_actualizar(
                    &mut Juego {
                        mundo: &mut self.mundo,
                        estructuras: &mut self.estructuras,
                        actores: &mut self.actores,
                    },
                    eventos,
                    DT,
                );
                self.recibir(r);
            }
            self.tiempo += DT;
        }
    }

    /// Evalúa una expresión JavaScript en el guion (para inspeccionar su estado).
    pub fn evaluar(&mut self, expr: &str) -> Result<String, String> {
        let g = self.guion.as_mut().ok_or("la escena no tiene guion")?;
        g.evaluar(
            &mut Juego {
                mundo: &mut self.mundo,
                estructuras: &mut self.estructuras,
                actores: &mut self.actores,
            },
            expr,
        )
    }
}

/// Mallas de los personajes (metros), una por actor, para capturas.
pub fn mallas_actores(a: &Actores) -> Vec<(mesh::ChunkMesh, glam::Mat4)> {
    let mut cache: std::collections::HashMap<(motor_escena::TipoActor, u16), mesh::ChunkMesh> =
        Default::default();
    a.lista()
        .iter()
        .map(|x| {
            let m = cache
                .entry((x.tipo, x.faccion))
                .or_insert_with(|| motor_actores::malla(x.tipo, a.facciones.color(x.faccion)))
                .clone();
            (m, x.transformacion())
        })
        .collect()
}

/// Opciones de [`simular`].
#[derive(Default)]
pub struct Opciones {
    /// Segundos de juego a simular con el guion (por defecto 10 si hay guion).
    pub segundos: Option<f32>,
    /// Medir también la malla resultante.
    pub con_malla: bool,
}

#[derive(Serialize)]
pub struct InformeGuion {
    pub archivo: String,
    pub segundos: f32,
    /// Últimas líneas de `motor.log`.
    pub registro: Vec<String>,
    pub lineas_omitidas: usize,
    pub errores: Vec<String>,
}

/// Cámara por defecto: en una esquina del mapa, mirando hacia el centro.
pub fn camara_por_defecto(e: &Escena) -> motor_render::Camera {
    let centro = glam::Vec3::new(e.suelo.ancho * 0.5, 0.0, e.suelo.fondo * 0.5);
    let pos = glam::Vec3::new(-6.0, 22.0, -6.0);
    let d = centro - pos;
    let yaw = d.x.atan2(d.z);
    let pitch = -(pos.y / glam::Vec2::new(d.x, d.z).length()).atan() * 0.8;
    motor_render::Camera::new(pos, yaw, pitch)
}

#[derive(Serialize)]
pub struct Informe {
    pub ok: bool,
    pub nombre: String,
    pub mundo_inicial: Estado,
    pub acciones: Vec<ResultadoAccion>,
    /// Lo que pasó después: grietas y derrumbes por falta de apoyo o sobrecarga.
    pub derrumbe: Derrumbe,
    /// Lo que hizo el guion TypeScript, si la escena tiene uno.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guion: Option<InformeGuion>,
    /// Personajes: quién queda vivo por facción, disparos, mordidas y lo que pasó.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actores: Option<InformeActores>,
    pub mundo_final: Estado,
    pub malla: Option<Malla>,
    /// Tiempos medidos; varían entre máquinas. El resto del informe es determinista.
    pub tiempos_ms: Tiempos,
}

#[derive(Serialize)]
pub struct InformeActores {
    pub segundos: f32,
    pub resumen: Resumen,
    /// Últimos eventos (muertes, infecciones…) con el segundo en que pasaron.
    pub eventos: Vec<serde_json::Value>,
    pub eventos_omitidos: usize,
}

#[derive(Serialize)]
pub struct Estado {
    pub voxeles_solidos: u64,
    pub chunks: usize,
}

#[derive(Serialize)]
pub struct ResultadoAccion {
    pub indice: usize,
    pub voxeles_destruidos: usize,
    pub escombros: Vec<Escombro>,
    pub chunks_a_remallar: usize,
}

#[derive(Serialize)]
pub struct Escombro {
    pub voxeles: usize,
    /// Cuánto cayó antes de quedar apoyado (vóxeles).
    pub caida_voxeles: i32,
    pub masa_kg: f32,
    pub centro_de_masa: [f32; 3],
    pub min: [i32; 3],
    pub max: [i32; 3],
}

#[derive(Serialize)]
pub struct Malla {
    pub triangulos: usize,
    pub vertices: usize,
}

#[derive(Serialize)]
pub struct Tiempos {
    pub construir: f64,
    pub acciones: Vec<f64>,
    pub guion: f64,
    pub derrumbe: f64,
    pub mallado: Option<f64>,
}

pub fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

pub fn estado(w: &World) -> Estado {
    Estado {
        voxeles_solidos: w.solid_count(),
        chunks: w.chunk_count(),
    }
}

#[derive(Serialize)]
pub struct Derrumbe {
    /// Tramos (zonas de 3 m) que cedieron.
    pub colapsos: usize,
    pub voxeles_polvo: usize,
    pub escombros: usize,
    pub voxeles_en_escombros: usize,
    /// Vóxeles de construcción que quedaron en el aire cerca de las acciones
    /// (debería ser 0).
    pub voxeles_flotando: usize,
    /// Tiempo de juego simulado hasta que la estructura quedó quieta.
    pub segundos: f32,
}

/// Avanza el modelo estructural hasta que nada más cede (máx. 60 s de juego)
/// y asienta en el suelo lo que cae.
pub fn derrumbar(est: &mut Estructuras, w: &mut World) -> Derrumbe {
    let dt = 0.1;
    let mut d = Derrumbe {
        colapsos: 0,
        voxeles_polvo: 0,
        escombros: 0,
        voxeles_en_escombros: 0,
        voxeles_flotando: 0,
        segundos: 0.0,
    };
    let antes = est.colapsos;
    while est.activo() && d.segundos < 60.0 {
        let r = est.paso(w, dt);
        d.voxeles_polvo += r.destroyed.len();
        d.escombros += r.debris.len();
        let mut piezas: Vec<_> = r.debris.iter().collect();
        piezas.sort_by_key(|e| e.min.y);
        for e in piezas {
            d.voxeles_en_escombros += e.voxels.len();
            w.settle_debris(e);
        }
        d.segundos += dt;
    }
    d.segundos = (d.segundos * 10.0).round() / 10.0;
    d.colapsos = est.colapsos - antes;
    d
}

/// Simula una escena sin ventana: la construye, corre `alIniciar` del guion,
/// aplica las acciones, avanza el guion `segundos` (si tiene) y deja que
/// termine de caer todo.
pub fn simular(e: &Escena, base: &Path, op: &Opciones) -> Result<Informe, String> {
    let t = Instant::now();
    let mut p = Partida::nueva(e.clone(), base)?;
    let construir = ms(t);
    let mundo_inicial = estado(&p.mundo);

    let mut acciones = Vec::new();
    let mut t_acciones = Vec::new();
    for (indice, a) in e.acciones.iter().enumerate() {
        let t = Instant::now();
        let r = p.explotar(a.to_explosion());
        let w = &mut p.mundo;
        let caidas: Vec<i32> = r.debris.iter().map(|d| w.settle_debris(d).0).collect();
        t_acciones.push(ms(t));
        acciones.push(ResultadoAccion {
            indice,
            voxeles_destruidos: r.destroyed.len(),
            escombros: r
                .debris
                .iter()
                .zip(&caidas)
                .map(|(d, caida)| Escombro {
                    caida_voxeles: *caida,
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

    let segundos = op
        .segundos
        .unwrap_or(if p.guion.is_some() || !p.actores.lista().is_empty() {
            10.0
        } else {
            0.0
        });
    let t = Instant::now();
    p.avanzar(segundos);
    let t_guion = ms(t);

    let t = Instant::now();
    let mut derrumbe = derrumbar(&mut p.estructuras, &mut p.mundo);
    // Contar también los colapsos que pasaron mientras corría el guion.
    derrumbe.colapsos = p.estructuras.colapsos;
    let t_derrumbe = ms(t);
    // Revisar que nada quedó en el aire alrededor de las acciones.
    let r = (25.0 / motor_voxel::VOXEL_SIZE) as i32;
    for a in &e.acciones {
        let c = a.to_explosion().center.as_ivec3();
        derrumbe.voxeles_flotando += p.mundo.floating_count(
            glam::IVec3::new(c.x - r, (c.y - r).max(0), c.z - r),
            glam::IVec3::new(c.x + r, c.y + r * 2, c.z + r),
        );
    }
    let w = &p.mundo;

    let (malla, mallado) = if op.con_malla {
        let t = Instant::now();
        let (mut tri, mut ver) = (0, 0);
        for k in w.chunk_keys() {
            let m = mesh::mesh_chunk(w, k);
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

    let guion = e.script.as_ref().map(|archivo| {
        let n = p.registro.len();
        InformeGuion {
            archivo: archivo.clone(),
            segundos: (p.tiempo * 100.0).round() / 100.0,
            registro: p.registro[n.saturating_sub(200)..].to_vec(),
            lineas_omitidas: n.saturating_sub(200),
            errores: p.errores.clone(),
        }
    });

    let actores = (!p.actores.lista().is_empty() || !p.eventos.is_empty()).then(|| {
        let n = p.eventos.len();
        InformeActores {
            segundos: (p.tiempo * 100.0).round() / 100.0,
            resumen: p.actores.resumen(),
            eventos: p.eventos[n.saturating_sub(100)..]
                .iter()
                .map(|(t, ev)| {
                    let mut v = serde_json::to_value(ev).unwrap_or_default();
                    if let Some(o) = v.as_object_mut() {
                        o.insert("segundo".into(), ((t * 10.0).round() / 10.0).into());
                    }
                    v
                })
                .collect(),
            eventos_omitidos: n.saturating_sub(100),
        }
    });

    Ok(Informe {
        ok: p.errores.is_empty(),
        nombre: e.nombre.clone(),
        mundo_inicial,
        acciones,
        derrumbe,
        guion,
        actores,
        mundo_final: estado(w),
        malla,
        tiempos_ms: Tiempos {
            construir,
            acciones: t_acciones,
            guion: t_guion,
            derrumbe: t_derrumbe,
            mallado,
        },
    })
}
