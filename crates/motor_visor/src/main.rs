//! Visor del motor: abre una ventana, recorre la escena y destruye en vivo.
//!
//! Uso: `motor-visor [escena.json] [--demo] [--sin-vsync] [--malla cubos|mixto|suave]` (sin escena carga el barrio de
//! ejemplo). Con `--demo`, al segundo de abrir ejecuta las acciones de la
//! escena (o una carga de demolición al centro de la pantalla si no tiene):
//! sirve para pruebas automáticas.
//!
//! Controles:
//!   Clic en la ventana   capturar el ratón (Esc lo suelta)
//!   Ratón                mirar
//!   W A S D              moverse
//!   Espacio              saltar (caminando) / subir (volando)
//!   O / P                sombras / oclusión ambiental (encender o apagar)
//!   Shift                correr (caminando) / bajar (volando)
//!   F                    alternar caminar / volar
//!   Clic izquierdo       disparar el arma actual
//!   1 / 2 / 3            disparo / granada / carga de demolición

use glam::{Mat4, Vec2, Vec3};
use motor_actores::{Actores, Blanco, EventoActor};
use motor_escena::Escena;
use motor_escena::TipoActor;
use motor_fisica::{Escombros, Evento, Intencion, Personaje};
use motor_render::{Camera, GpuMesh, Renderer};
use motor_voxel::estructura::Estructuras;
use motor_voxel::{Explosion, ExplosionResult, VOXEL_SIZE, World, mesh};
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

/// Armas: nombre, radio en metros y potencia.
const ARMAS: [(&str, f32, u8); 3] = [
    ("disparo", 0.3, 4),
    ("granada", 1.0, 6),
    ("carga de demolición", 2.25, 9),
];

struct Estado {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    mundo: World,
    camara: Camera,
    teclas: HashSet<KeyCode>,
    capturado: bool,
    arma: usize,
    personaje: Personaje,
    caminando: bool,
    saltar: bool,
    acumulado: f32,
    escombros: Escombros,
    estructuras: Estructuras,
    guion: Option<motor_script::Guion>,
    errores_guion: u32,
    mallas_escombros: HashMap<u64, GpuMesh>,
    actores: Actores,
    mallas_actores: HashMap<u32, (GpuMesh, TipoActor, u16)>,
    /// Cuadros dibujados (para repartir el posado de los personajes lejanos).
    cuadro_actores: u32,
    /// Trazos de bala (malla y segundos que le quedan).
    trazos: Vec<(GpuMesh, f32)>,
    inicio: Vec3,
    reaparecer: Option<f32>,
    /// Con `--perfil`: milisegundos acumulados por parte del cuadro.
    perfil: Option<Perfil>,
    ultimo: Instant,
    fps_t: Instant,
    fps_frames: u32,
    demo: Option<Instant>,
    acciones_demo: Vec<Explosion>,
}

struct App {
    escena: Escena,
    /// Carpeta de la escena (para encontrar su guion).
    base: std::path::PathBuf,
    demo: bool,
    estado: Option<Estado>,
}

impl App {
    fn iniciar(&mut self, event_loop: &ActiveEventLoop) -> Result<Estado, String> {
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("Motor: visor")
                        .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 720.0)),
                )
                .map_err(|e| e.to_string())?,
        );
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(
                Box::new(event_loop.owned_display_handle()),
            ));
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| format!("no hay GPU compatible: {e}"))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|e| e.to_string())?;
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("la superficie no es compatible con la GPU")?;
        let caps = surface.get_capabilities(&adapter);
        if let Some(f) = caps.formats.iter().find(|f| f.has_srgb_suffix()) {
            config.format = *f;
        }
        // Con --sin-vsync se dibuja tan rápido como se pueda (para medir FPS).
        config.present_mode = if std::env::args().any(|a| a == "--sin-vsync") {
            wgpu::PresentMode::AutoNoVsync
        } else {
            wgpu::PresentMode::AutoVsync
        };
        surface.configure(&device, &config);

        let mut renderer = Renderer::new(device, queue, config.format);
        let (mut mundo, inicio) = self.escena.construir_con_inicio();
        // Guion TypeScript de la escena: se carga y corre `alIniciar` antes de
        // preparar el render, por si construye cosas.
        let mut estructuras = Estructuras::new();
        let mut actores = Actores::desde_escena(&self.escena, &mundo, inicio.map(Vec3::from_array));
        let mut guion = motor_juego::cargar_guion(&self.escena, &self.base)?;
        if let Some(g) = &mut guion {
            match g.al_iniciar(&mut motor_script::Juego {
                mundo: &mut mundo,
                estructuras: &mut estructuras,
                actores: &mut actores,
            }) {
                Ok(s) => {
                    for d in &s.cambios.debris {
                        mundo.settle_debris(d);
                    }
                    for l in s.registro {
                        println!("[guion] {l}");
                    }
                }
                Err(e) => eprintln!("[guion] error: {e}"),
            }
        }
        let t = Instant::now();
        renderer.sync_all(&mundo);
        println!(
            "Escena \"{}\": {} vóxeles ({} MB), niveles de detalle en {:.0} ms. GPU: {}",
            self.escena.nombre,
            mundo.solid_count(),
            mundo.memory_bytes() / 1_048_576,
            t.elapsed().as_secs_f64() * 1000.0,
            adapter.get_info().name
        );
        let centro = Vec3::new(self.escena.suelo.ancho, 0.0, self.escena.suelo.fondo) * 0.5;
        let pos = Vec3::new(-6.0, 22.0, -6.0);
        let d = centro - pos;
        let mut camara = Camera::new(pos, d.x.atan2(d.z), -0.35);
        let (personaje, caminando) = match inicio {
            Some(p) => {
                camara.pitch = 0.0;
                camara.yaw = 0.0;
                (Personaje::new(Vec3::from_array(p)), true)
            }
            None => (Personaje::new(pos / VOXEL_SIZE), false),
        };
        let pos_inicio = personaje.posicion;
        Ok(Estado {
            window,
            surface,
            config,
            renderer,
            mundo,
            camara,
            teclas: HashSet::new(),
            capturado: false,
            arma: 1,
            personaje,
            caminando,
            saltar: false,
            acumulado: 0.0,
            escombros: Escombros::new(),
            estructuras,
            guion,
            errores_guion: 0,
            mallas_escombros: HashMap::new(),
            inicio: pos_inicio,
            actores,
            mallas_actores: HashMap::new(),
            cuadro_actores: 0,
            trazos: Vec::new(),
            reaparecer: None,
            perfil: std::env::args()
                .any(|a| a == "--perfil")
                .then(Perfil::default),
            ultimo: Instant::now(),
            fps_t: Instant::now(),
            fps_frames: 0,
            demo: self.demo.then(Instant::now),
            acciones_demo: self
                .escena
                .acciones
                .iter()
                .map(|a| a.to_explosion())
                .collect(),
        })
    }
}

impl Estado {
    fn capturar(&mut self, si: bool) {
        if si {
            // Si el sistema no deja bloquear el cursor (algunos escritorios),
            // se sigue igual: el giro usa el movimiento crudo del ratón.
            let _ = self
                .window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
        } else {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
        }
        self.capturado = si;
        self.window.set_cursor_visible(!si);
    }

    fn disparar(&mut self) {
        let origen = self.camara.voxel_position();
        let dir = self.camara.forward();
        let max = 300.0 / VOXEL_SIZE;
        self.actores.ruido(origen, 60.0 / VOXEL_SIZE);
        let muro = self
            .mundo
            .raycast(origen, dir, max)
            .map(|(p, _)| (p, (p.as_vec3() + Vec3::splat(0.5) - origen).length()));
        let tope = muro.map_or(max, |(_, t)| t);
        let (nombre, radio, potencia) = ARMAS[self.arma];
        let centro = match self.actores.rayo(origen, dir, tope, Some(Blanco::Jugador)) {
            Some((b, t)) => {
                // Bala directa al personaje; la granada o la carga además explotan ahí.
                self.actores.danar(b, 40.0, Some(Blanco::Jugador));
                if self.arma == 0 {
                    return;
                }
                origen + dir * t
            }
            None => match muro {
                Some((p, _)) => p.as_vec3() + Vec3::splat(0.5),
                None => return,
            },
        };
        self.explotar(
            nombre,
            Explosion {
                center: centro,
                radius: radio / VOXEL_SIZE,
                power: potencia,
            },
        );
    }

    fn explotar(&mut self, nombre: &str, e: Explosion) {
        let t = Instant::now();
        let centro = e.center;
        // La explosión pasa por el modelo estructural: mide cargas antes y después
        // y deja en cola el daño progresivo de los muros y columnas afectados.
        self.actores.explosion(&e, Some(Blanco::Jugador));
        let r = self.estructuras.explotar(&mut self.mundo, e);
        let (destruidos, sueltos) = self.aplicar(r, Some(centro));
        println!(
            "{}: {} vóxeles destruidos, {} escombros sueltos ({:.2} ms)",
            nombre,
            destruidos,
            sueltos,
            t.elapsed().as_secs_f64() * 1000.0
        );
    }

    /// Lleva al render y a la física el resultado de una explosión o de un daño estructural.
    fn aplicar(&mut self, r: ExplosionResult, centro: Option<Vec3>) -> (usize, usize) {
        if r.dirty_chunks.is_empty() && r.debris.is_empty() {
            return (0, 0);
        }
        self.renderer.sync_chunks(&self.mundo, &r.dirty_chunks);
        self.escombros.mundo_cambio(&self.mundo, &r.dirty_chunks);
        let sueltos = r.debris.len();
        for d in r.debris {
            let malla = mesh::mesh_voxels(&d.voxels, d.min);
            let min = d.min;
            let id = self.escombros.agregar(&self.mundo, d, centro);
            let inicial = Mat4::from_translation(min.as_vec3() * VOXEL_SIZE);
            if let Some(g) = self.renderer.create_mesh(&malla, inicial) {
                self.mallas_escombros.insert(id, g);
            }
        }
        (r.destroyed.len(), sueltos)
    }

    fn actualizar(&mut self, dt: f32) {
        let (f, r) = (self.camara.forward(), self.camara.right());
        let plano = Vec3::new(f.x, 0.0, f.z).normalize_or_zero();
        let mut mov = Vec3::ZERO;
        if self.teclas.contains(&KeyCode::KeyW) {
            mov += plano
        }
        if self.teclas.contains(&KeyCode::KeyS) {
            mov -= plano
        }
        if self.teclas.contains(&KeyCode::KeyD) {
            mov += r
        }
        if self.teclas.contains(&KeyCode::KeyA) {
            mov -= r
        }
        if let Some(t) = self.demo
            && t.elapsed().as_secs_f32() > 1.0
        {
            self.demo = None;
            // Ejecutar las acciones de la escena, o una carga al centro de la pantalla.
            if self.acciones_demo.is_empty() {
                self.arma = 2;
                self.disparar();
            }
            for e in std::mem::take(&mut self.acciones_demo) {
                let d = e.center * VOXEL_SIZE - self.camara.position;
                self.camara.yaw = d.x.atan2(d.z);
                self.camara.pitch = (d.y / Vec2::new(d.x, d.z).length()).atan();
                self.explotar("acción de la escena", e);
            }
        }
        let shift = self.teclas.contains(&KeyCode::ShiftLeft);
        if self.caminando {
            // Física del personaje a paso fijo (120 Hz).
            self.acumulado = (self.acumulado + dt).min(0.1);
            let paso = 1.0 / 120.0;
            while self.acumulado >= paso {
                let i = Intencion {
                    mover: Vec2::new(mov.x, mov.z),
                    saltar: self.saltar,
                    correr: shift,
                };
                self.personaje.paso(&self.mundo, i, paso);
                self.saltar = false;
                self.acumulado -= paso;
            }
            self.camara.position = self.personaje.ojos() * VOXEL_SIZE;
        } else {
            if self.teclas.contains(&KeyCode::Space) {
                mov += Vec3::Y
            }
            if shift {
                mov -= Vec3::Y
            }
            let rapido = if self.teclas.contains(&KeyCode::ControlLeft) {
                4.0
            } else {
                1.0
            };
            self.camara.position += mov.normalize_or_zero() * 12.0 * rapido * dt;
        }

        // Personajes: IA, física y combate.
        let vivo = self.actores.jugador.as_ref().is_none_or(|j| j.salud > 0.0);
        self.actores
            .fijar_jugador(self.personaje.posicion, self.caminando && vivo);
        let t = Instant::now();
        let r = self
            .actores
            .paso(&mut self.mundo, &mut self.estructuras, dt);
        self.medir(0, t);
        let t = Instant::now();
        self.aplicar(r, None);
        self.medir(1, t);
        let mut eventos = self.actores.tomar_eventos();
        self.mostrar_eventos(&eventos, dt);

        // Guion de juego: `alActualizar(dt)` con el mundo prestado.
        if self.errores_guion < 20
            && let Some(g) = &mut self.guion
        {
            match g.al_actualizar(
                &mut motor_script::Juego {
                    mundo: &mut self.mundo,
                    estructuras: &mut self.estructuras,
                    actores: &mut self.actores,
                },
                std::mem::take(&mut eventos),
                dt,
            ) {
                Ok(s) => {
                    for l in &s.registro {
                        println!("[guion] {l}");
                    }
                    self.aplicar(s.cambios, None);
                }
                Err(e) => {
                    eventos = Vec::new();
                    self.errores_guion += 1;
                    eprintln!("[guion] error: {e}");
                    if self.errores_guion == 20 {
                        eprintln!("[guion] demasiados errores: se deja de llamar a alActualizar");
                    }
                }
            }
        }

        // Integridad estructural: grietas que avanzan y derrumbes en cadena.
        if self.estructuras.activo() {
            let antes = self.estructuras.colapsos;
            let r = self.estructuras.paso(&mut self.mundo, dt);
            let (polvo, piezas) = self.aplicar(r, None);
            if self.estructuras.colapsos > antes {
                println!("¡derrumbe! {polvo} vóxeles hechos polvo, {piezas} piezas cayendo");
            }
        }

        // Escombros: simular, mover sus mallas y pegar al mundo los que se detienen.
        let t_escombros = Instant::now();
        let mut asentados: Vec<glam::IVec3> = Vec::new();
        for ev in self.escombros.paso(&mut self.mundo, dt) {
            match ev {
                Evento::Asentado { id, chunks, .. } => {
                    self.mallas_escombros.remove(&id);
                    asentados.extend(chunks);
                }
                Evento::Perdido { id } => {
                    self.mallas_escombros.remove(&id);
                }
            }
        }
        // Remallar una sola vez por cuadro los chunks donde cayeron escombros.
        if !asentados.is_empty() {
            asentados.sort_by_key(|k| (k.y, k.z, k.x));
            asentados.dedup();
            self.renderer.sync_chunks(&self.mundo, &asentados);
        }
        for (id, malla) in &self.mallas_escombros {
            if let Some(m) = self.escombros.transformacion_metros(*id) {
                self.renderer.set_transform(malla, m);
            }
        }
        self.medir(2, t_escombros);
        let t = Instant::now();
        self.sincronizar_actores();
        self.medir(3, t);
        let _ = eventos;
    }

    fn medir(&mut self, parte: usize, t: Instant) {
        if let Some(p) = &mut self.perfil {
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            p.suma[parte] += ms;
            p.max[parte] = p.max[parte].max(ms);
        }
    }

    /// Crea, anima, mueve o quita las mallas de los personajes. Los que están
    /// cerca de la cámara cambian de pose cada cuadro.
    fn sincronizar_actores(&mut self) {
        self.cuadro_actores = self.cuadro_actores.wrapping_add(1);
        let mut vistos = HashSet::new();
        let cam = self.camara.position;
        for a in self.actores.lista() {
            vistos.insert(a.id);
            let ropa = self.actores.facciones.color(a.faccion);
            let rehacer = match self.mallas_actores.get(&a.id) {
                Some((_, t, f)) => *t != a.tipo || *f != a.faccion,
                None => true,
            };
            if rehacer {
                if let Some(g) = self
                    .renderer
                    .create_mesh(&a.malla(ropa), a.transformacion())
                {
                    self.mallas_actores.insert(a.id, (g, a.tipo, a.faccion));
                }
            } else if let Some((g, _, _)) = self.mallas_actores.get(&a.id) {
                // Posar la malla cuesta CPU: cerca, cada cuadro; a media
                // distancia, uno de cada tres (repartidos); lejos, nunca (a
                // esa distancia no se nota). Un cadáver quieto, tampoco.
                let d2 = (a.cuerpo.posicion * VOXEL_SIZE).distance_squared(cam);
                let quieto = !a.vivo() && a.muerto_hace > 3.0;
                let toca = if d2 < 35.0 * 35.0 {
                    true
                } else if d2 < 120.0 * 120.0 {
                    (self.cuadro_actores.wrapping_add(a.id)) % 3 == 0
                } else {
                    false
                };
                if toca && !quieto {
                    self.renderer.update_vertices(g, &a.malla(ropa));
                }
                self.renderer.set_transform(g, a.transformacion());
            }
        }
        self.mallas_actores.retain(|id, _| vistos.contains(id));
    }

    /// Muestra en consola lo importante, dibuja los trazos de bala y maneja la
    /// muerte del jugador.
    fn mostrar_eventos(&mut self, eventos: &[EventoActor], dt: f32) {
        for t in &mut self.trazos {
            t.1 -= dt;
        }
        self.trazos.retain(|t| t.1 > 0.0);
        for e in eventos {
            match e {
                EventoActor::Disparo { desde, hasta, .. } => {
                    if self.trazos.len() < 64 {
                        let m = trazo(Vec3::from_array(*desde), Vec3::from_array(*hasta));
                        if let Some(g) = self.renderer.create_mesh(&m, Mat4::IDENTITY) {
                            self.trazos.push((g, 0.08));
                        }
                    }
                }
                EventoActor::Muerte {
                    clase,
                    faccion,
                    por,
                    ..
                } => {
                    let quien = match por {
                        Some(Blanco::Jugador) => " (lo mataste tú)".to_string(),
                        Some(Blanco::Actor(id)) => format!(" (por #{id})"),
                        None => String::new(),
                    };
                    println!("muere un {clase:?} de {faccion}{quien}");
                }
                EventoActor::Infeccion { id, .. } => println!("#{id} se levantó como zombie"),
                EventoActor::JugadorMuerto { .. } => {
                    println!("¡Te mataron! Reapareces en 3 s.");
                    self.reaparecer = Some(3.0);
                }
                _ => {}
            }
        }
        if let Some(t) = &mut self.reaparecer {
            *t -= dt;
            if *t <= 0.0 {
                self.reaparecer = None;
                self.personaje.posicion = self.inicio;
                self.personaje.velocidad = Vec3::ZERO;
                if let Some(j) = &mut self.actores.jugador {
                    j.salud = j.salud_max;
                }
            }
        }
    }

    fn dibujar(&mut self) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                self.surface.configure(&self.renderer.device, &self.config);
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        let extra: Vec<&GpuMesh> = self
            .mallas_escombros
            .values()
            .chain(self.mallas_actores.values().map(|m| &m.0))
            .chain(self.trazos.iter().map(|t| &t.0))
            .collect();
        // Streaming: cargar lo que se ve desde aquí y soltar lo lejano.
        self.renderer.stream(&self.mundo, &self.camara);
        let t_render = Instant::now();
        let stats = self.renderer.render(
            &view,
            self.config.width,
            self.config.height,
            &self.camara,
            &extra,
        );
        self.window.pre_present_notify();
        self.renderer.queue.present(frame);
        self.medir(4, t_render);
        if let Some(p) = &mut self.perfil {
            p.cuadros += 1;
            if p.desde.elapsed().as_secs_f32() >= 2.0 {
                let n = p.cuadros.max(1) as f64;
                println!(
                    "[perfil] {} cuadros | ms medio/máx: personajes {:.1}/{:.1}, remallar {:.1}/{:.1}, escombros {:.1}/{:.1}, poses {:.1}/{:.1}, dibujar {:.1}/{:.1} | {} personajes, {} escombros",
                    p.cuadros,
                    p.suma[0] / n,
                    p.max[0],
                    p.suma[1] / n,
                    p.max[1],
                    p.suma[2] / n,
                    p.max[2],
                    p.suma[3] / n,
                    p.max[3],
                    p.suma[4] / n,
                    p.max[4],
                    self.actores.vivos(),
                    self.escombros.activos()
                );
                *p = Perfil::default();
            }
        }

        self.fps_frames += 1;
        let t = self.fps_t.elapsed().as_secs_f32();
        if t >= 0.5 {
            self.window.set_title(&format!(
                "Motor: {:.0} FPS | salud {:.0} | {} personajes | {} triángulos en {} dibujos | {} escombros | arma: {} (1/2/3) | {} (F) | Esc suelta el ratón",
                self.fps_frames as f32 / t,
                self.actores.jugador.as_ref().map_or(100.0, |j| j.salud),
                self.actores.vivos(),
                stats.triangles,
                stats.draws,
                self.escombros.activos(),
                ARMAS[self.arma].0,
                if self.caminando { "caminando" } else { "volando" }
            ));
            self.fps_t = Instant::now();
            self.fps_frames = 0;
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.estado.is_none() {
            match self.iniciar(event_loop) {
                Ok(e) => self.estado = Some(e),
                Err(err) => {
                    eprintln!("error al iniciar el visor: {err}");
                    event_loop.exit();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(s) = self.estado.as_mut() else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                s.config.width = size.width.max(1);
                s.config.height = size.height.max(1);
                s.surface.configure(&s.renderer.device, &s.config);
            }
            WindowEvent::Focused(false) => {
                s.teclas.clear();
                s.capturar(false);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    match event.state {
                        ElementState::Pressed => {
                            match code {
                                KeyCode::Escape => s.capturar(false),
                                KeyCode::Digit1 => s.arma = 0,
                                KeyCode::Digit2 => s.arma = 1,
                                KeyCode::Digit3 => s.arma = 2,
                                KeyCode::Space if !event.repeat => s.saltar = true,
                                // Calidad: sombras y oclusión ambiental.
                                KeyCode::KeyO if !event.repeat => {
                                    s.renderer.sombras = !s.renderer.sombras;
                                    eprintln!("sombras: {}", s.renderer.sombras);
                                }
                                KeyCode::KeyP if !event.repeat => {
                                    s.renderer.oclusion = !s.renderer.oclusion;
                                    eprintln!("oclusión ambiental: {}", s.renderer.oclusion);
                                }
                                KeyCode::KeyF if !event.repeat => {
                                    s.caminando = !s.caminando;
                                    if s.caminando {
                                        let ojos = s.personaje.ojos() - s.personaje.posicion;
                                        s.personaje.posicion =
                                            s.camara.position / VOXEL_SIZE - ojos;
                                        s.personaje.velocidad = Vec3::ZERO;
                                    }
                                }
                                _ => {}
                            }
                            s.teclas.insert(code);
                        }
                        ElementState::Released => {
                            s.teclas.remove(&code);
                        }
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if s.capturado {
                    s.disparar()
                } else {
                    s.capturar(true)
                }
            }
            WindowEvent::RedrawRequested => {
                let dt = s.ultimo.elapsed().as_secs_f32().min(0.1);
                s.ultimo = Instant::now();
                s.actualizar(dt);
                s.dibujar();
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _el: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        let Some(s) = self.estado.as_mut() else {
            return;
        };
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
            && s.capturado
        {
            s.camara.yaw -= dx as f32 * 0.0025;
            s.camara.pitch = (s.camara.pitch - dy as f32 * 0.0025).clamp(-1.55, 1.55);
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        if let Some(s) = &self.estado {
            s.window.request_redraw();
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let demo = args.iter().any(|a| a == "--demo");
    // Geometría: --malla cubos|mixto|suave [--malla-paso 1|2|4|8].
    match motor_voxel::suave::desde_argumentos(&args) {
        Ok(Some((modo, paso))) => {
            if let Err(e) = motor_voxel::suave::fijar(modo, paso) {
                eprintln!("{e}");
            }
        }
        Ok(None) => {}
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    let (modo, paso) = motor_voxel::suave::config();
    eprintln!(
        "[malla] {} (celdas suaves de {:.0} cm)",
        modo.nombre(),
        paso as f32 * VOXEL_SIZE * 100.0
    );
    // La escena es el primer argumento que no es opción ni valor de una.
    let ruta = args
        .iter()
        .enumerate()
        .find(|(i, a)| {
            !a.starts_with("--")
                && (*i == 0 || !matches!(args[i - 1].as_str(), "--malla" | "--malla-paso"))
        })
        .map(|(_, a)| a.clone());
    let base = ruta
        .as_deref()
        .map(|r| motor_juego::base_de(std::path::Path::new(r)))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let escena = match ruta {
        Some(ruta) => match std::fs::read_to_string(&ruta)
            .map_err(|e| e.to_string())
            .and_then(|t| Escena::from_json(&t))
        {
            Ok(e) => e,
            Err(err) => {
                eprintln!("no se pudo cargar {ruta}: {err}");
                std::process::exit(1);
            }
        },
        None => motor_escena::ejemplo(),
    };
    let event_loop = EventLoop::new().expect("no se pudo crear el bucle de eventos");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        escena,
        base,
        demo,
        estado: None,
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("error: {e}");
    }
}

/// Malla fina y amarilla de un trazo de bala (metros).
fn trazo(a: Vec3, b: Vec3) -> mesh::ChunkMesh {
    let mut m = mesh::ChunkMesh::default();
    let d = (b - a).normalize_or(Vec3::Z);
    let lado = d.cross(Vec3::Y).normalize_or(Vec3::X) * 0.02;
    let arriba = Vec3::Y * 0.02;
    for o in [lado, arriba] {
        let base = m.positions.len() as u32;
        for p in [a - o, a + o, b + o, b - o] {
            m.positions.push(p.to_array());
            m.normals.push([0.0, 1.0, 0.0]);
            m.colors.push([1.0, 0.9, 0.4]);
        }
        // Las dos caras, para verlo desde cualquier lado.
        m.indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base,
            base + 2,
            base + 3,
            base,
            base + 2,
            base + 1,
            base,
            base + 3,
            base + 2,
        ]);
    }
    m
}

/// Tiempos por parte del cuadro (para `--perfil`).
struct Perfil {
    suma: [f64; 5],
    max: [f64; 5],
    cuadros: u32,
    desde: Instant,
}

impl Default for Perfil {
    fn default() -> Self {
        Perfil {
            suma: [0.0; 5],
            max: [0.0; 5],
            cuadros: 0,
            desde: Instant::now(),
        }
    }
}
