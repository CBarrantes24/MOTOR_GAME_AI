//! Visor del motor: abre una ventana, recorre la escena y destruye en vivo.
//!
//! Uso: `motor-visor [escena.json]` (sin argumento carga la escena de ejemplo).
//!
//! Controles:
//!   Clic en la ventana   capturar el ratón (Esc lo suelta)
//!   Ratón                mirar
//!   W A S D              moverse      Espacio / Shift   subir / bajar
//!   Ctrl                 ir rápido
//!   Clic izquierdo       disparar el arma actual
//!   1 / 2 / 3            disparo / granada / carga de demolición

use glam::{IVec3, Vec3};
use motor_escena::Escena;
use motor_render::{Camera, GpuMesh, Renderer};
use motor_voxel::{Debris, Explosion, VOXEL_SIZE, World, mesh};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

/// Armas: nombre, radio en vóxeles y potencia.
const ARMAS: [(&str, f32, u8); 3] = [
    ("disparo", 1.2, 4),
    ("granada", 4.0, 6),
    ("carga de demolición", 9.0, 9),
];

/// Escombro que está cayendo (se anima y luego se asienta en el mundo).
struct Cayendo {
    debris: Debris,
    malla: Option<GpuMesh>,
    objetivo_m: f32,
    caido_m: f32,
    velocidad: f32,
}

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
    cayendo: Vec<Cayendo>,
    ultimo: Instant,
    fps_t: Instant,
    fps_frames: u32,
}

struct App {
    escena: Escena,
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
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);

        let mut renderer = Renderer::new(device, queue, config.format);
        let mundo = self.escena.construir();
        let t = Instant::now();
        renderer.sync_all(&mundo);
        println!(
            "Escena \"{}\": {} vóxeles, {} triángulos, mallada en {:.0} ms. GPU: {}",
            self.escena.nombre,
            mundo.solid_count(),
            renderer.triangle_count(),
            t.elapsed().as_secs_f64() * 1000.0,
            adapter.get_info().name
        );
        let centro = Vec3::new(
            self.escena.suelo.ancho as f32,
            0.0,
            self.escena.suelo.fondo as f32,
        ) * VOXEL_SIZE
            * 0.5;
        let pos = Vec3::new(-6.0, 22.0, -6.0);
        let d = centro - pos;
        let camara = Camera::new(pos, d.x.atan2(d.z), -0.35);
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
            cayendo: Vec::new(),
            ultimo: Instant::now(),
            fps_t: Instant::now(),
            fps_frames: 0,
        })
    }
}

impl Estado {
    fn capturar(&mut self, si: bool) {
        if si {
            let ok = self.window.set_cursor_grab(CursorGrabMode::Locked).is_ok()
                || self
                    .window
                    .set_cursor_grab(CursorGrabMode::Confined)
                    .is_ok();
            self.capturado = ok;
        } else {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            self.capturado = false;
        }
        self.window.set_cursor_visible(!self.capturado);
    }

    fn disparar(&mut self) {
        let origen = self.camara.voxel_position();
        let Some((hit, _)) = self.mundo.raycast(origen, self.camara.forward(), 1200.0) else {
            return;
        };
        let (_, radio, potencia) = ARMAS[self.arma];
        let t = Instant::now();
        let r = self.mundo.explode(Explosion {
            center: hit.as_vec3() + Vec3::splat(0.5),
            radius: radio,
            power: potencia,
        });
        for k in &r.dirty_chunks {
            self.renderer.sync_chunk(&self.mundo, *k);
        }
        for d in r.debris {
            let objetivo = self.mundo.drop_distance(&d, 4096) as f32 * VOXEL_SIZE;
            let malla = self
                .renderer
                .create_mesh(&mesh::mesh_voxels(&d.voxels, IVec3::ZERO), Vec3::ZERO);
            self.cayendo.push(Cayendo {
                debris: d,
                malla,
                objetivo_m: objetivo,
                caido_m: 0.0,
                velocidad: 0.0,
            });
        }
        println!(
            "{}: {} vóxeles destruidos, {} escombros sueltos ({:.2} ms)",
            ARMAS[self.arma].0,
            r.destroyed.len(),
            self.cayendo.len(),
            t.elapsed().as_secs_f64() * 1000.0
        );
    }

    fn actualizar(&mut self, dt: f32) {
        let rapido = if self.teclas.contains(&KeyCode::ControlLeft) {
            4.0
        } else {
            1.0
        };
        let v = 12.0 * rapido * dt;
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
        if self.teclas.contains(&KeyCode::Space) {
            mov += Vec3::Y
        }
        if self.teclas.contains(&KeyCode::ShiftLeft) {
            mov -= Vec3::Y
        }
        self.camara.position += mov.normalize_or_zero() * v;

        // Escombros: caen con gravedad y al llegar se asientan en el mundo.
        let mut i = 0;
        while i < self.cayendo.len() {
            let c = &mut self.cayendo[i];
            c.velocidad += 9.8 * dt;
            c.caido_m = (c.caido_m + c.velocidad * dt).min(c.objetivo_m);
            if c.caido_m >= c.objetivo_m {
                let c = self.cayendo.swap_remove(i);
                let (_, sucios) = self.mundo.settle_debris(&c.debris);
                for k in sucios {
                    self.renderer.sync_chunk(&self.mundo, k);
                }
            } else {
                if let Some(m) = &c.malla {
                    self.renderer.set_offset(m, Vec3::new(0.0, -c.caido_m, 0.0));
                }
                i += 1;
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
            .cayendo
            .iter()
            .filter_map(|c| c.malla.as_ref())
            .collect();
        self.renderer.render(
            &view,
            self.config.width,
            self.config.height,
            &self.camara,
            &extra,
        );
        self.window.pre_present_notify();
        self.renderer.queue.present(frame);

        self.fps_frames += 1;
        let t = self.fps_t.elapsed().as_secs_f32();
        if t >= 0.5 {
            self.window.set_title(&format!(
                "Motor: {:.0} FPS | {} triángulos | arma: {} (1/2/3) | clic para capturar el ratón, Esc para soltarlo",
                self.fps_frames as f32 / t,
                self.renderer.triangle_count(),
                ARMAS[self.arma].0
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
    let escena = match std::env::args().nth(1) {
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
        estado: None,
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("error: {e}");
    }
}
