//! Renderer wgpu del mundo de vóxeles.
//!
//! - [`Renderer`]: guarda en la GPU la malla de cada chunk y la de los
//!   escombros, y dibuja el mundo desde una [`Camera`].
//! - [`capture`]: dibuja sin ventana y devuelve los píxeles; sirve para que un
//!   LLM o un test vean el resultado (`motor captura`).
//!
//! Unidades: el renderer trabaja en metros (1 vóxel = 0,25 m).

use bytemuck::{Pod, Zeroable};
use glam::{IVec3, Mat4, Vec3};
use motor_voxel::{CHUNK_SIZE, VOXEL_SIZE, World, lod, mesh::ChunkMesh};
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

/// Formato de profundidad usado por el renderer.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Cámara en primera persona. Posición en metros, ángulos en radianes.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub position: Vec3,
    /// Giro horizontal; 0 mira hacia +Z.
    pub yaw: f32,
    /// Inclinación; positivo mira hacia arriba.
    pub pitch: f32,
    pub fov_y: f32,
}

impl Camera {
    pub fn new(position: Vec3, yaw: f32, pitch: f32) -> Self {
        Self {
            position,
            yaw,
            pitch,
            fov_y: 70f32.to_radians(),
        }
    }

    pub fn forward(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(sy * cp, sp, cy * cp)
    }

    /// Derecha en el plano horizontal.
    pub fn right(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        Vec3::new(-cy, 0.0, sy)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = glam::camera::rh::view::look_to_mat4(self.position, self.forward(), Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(
            self.fov_y,
            aspect.max(0.01),
            0.05,
            2000.0,
        );
        proj * view
    }

    /// Posición en coordenadas de vóxel (para lanzar rayos contra el mundo).
    pub fn voxel_position(&self) -> Vec3 {
        self.position / VOXEL_SIZE
    }
}

/// Parámetros de iluminación y atmósfera.
#[derive(Clone, Copy, Debug)]
pub struct Atmosphere {
    pub sun_dir: Vec3,
    /// Color del cielo en lineal.
    pub sky: [f32; 3],
    pub fog_start: f32,
    pub fog_end: f32,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Self {
            sun_dir: Vec3::new(0.45, 0.8, 0.35).normalize(),
            sky: [0.32, 0.50, 0.78],
            fog_start: 40.0,
            fog_end: 220.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    /// Normal en snorm8 (x, y, z, 0).
    normal: [i8; 4],
    /// Color sRGB en unorm8 (r, g, b, 255).
    color: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    sun_dir: [f32; 4],
    sky: [f32; 4],
    fog: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Model {
    m: [[f32; 4]; 4],
}

/// Malla subida a la GPU. Las de escombros llevan su propia transformación;
/// las de chunks son fijas y comparten la identidad.
pub struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    model: Option<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl GpuMesh {
    pub fn triangle_count(&self) -> u32 {
        self.index_count / 3
    }
}

/// Dibuja el mundo de vóxeles.
pub struct Renderer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub atmosphere: Atmosphere,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    model_layout: wgpu::BindGroupLayout,
    /// Transformación identidad compartida por todos los chunks.
    identity_group: wgpu::BindGroup,
    chunks: FxHashMap<IVec3, GpuMesh>,
    /// Mundo a mitad de resolución y sus mallas, para lo lejano.
    lod_world: World,
    lod: FxHashMap<IVec3, GpuMesh>,
    /// Desde esta distancia (m) se dibuja la versión LOD. `f32::INFINITY` la apaga.
    pub lod_distance: f32,
    depth: Option<(wgpu::TextureView, u32, u32)>,
}

impl Renderer {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        color_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("voxel"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let uniform_entry = |vis| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: vis,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[uniform_entry(wgpu::ShaderStages::VERTEX_FRAGMENT)],
        });
        let model_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("model"),
            entries: &[uniform_entry(wgpu::ShaderStages::VERTEX)],
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("voxel"),
            bind_group_layouts: &[Some(&globals_layout), Some(&model_layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm8x4, 2 => Unorm8x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("voxel"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(color_format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let identity = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("identidad"),
            contents: bytemuck::bytes_of(&Model {
                m: Mat4::IDENTITY.to_cols_array_2d(),
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let identity_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("identidad"),
            layout: &model_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: identity.as_entire_binding(),
            }],
        });
        Self {
            device,
            queue,
            atmosphere: Atmosphere::default(),
            pipeline,
            globals,
            globals_group,
            model_layout,
            identity_group,
            chunks: FxHashMap::default(),
            lod_world: World::new(),
            lod: FxHashMap::default(),
            lod_distance: 64.0,
            depth: None,
        }
    }

    /// Sube vértices e índices (sin transformación propia).
    fn upload(&self, mesh: &ChunkMesh) -> Option<GpuMesh> {
        if mesh.indices.is_empty() {
            return None;
        }
        let verts: Vec<Vertex> = (0..mesh.positions.len())
            .map(|i| {
                let n = mesh.normals[i];
                let c = mesh.colors[i];
                let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                Vertex {
                    pos: mesh.positions[i],
                    normal: [
                        (n[0] * 127.0) as i8,
                        (n[1] * 127.0) as i8,
                        (n[2] * 127.0) as i8,
                        0,
                    ],
                    color: [u(c[0]), u(c[1]), u(c[2]), 255],
                }
            })
            .collect();
        let vertices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vertices"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let indices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("indices"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
        Some(GpuMesh {
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            model: None,
        })
    }

    /// Sube una malla móvil (escombros) con una transformación inicial (en metros).
    pub fn create_mesh(&self, mesh: &ChunkMesh, transform: Mat4) -> Option<GpuMesh> {
        let mut g = self.upload(mesh)?;
        let model = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("model"),
                contents: bytemuck::bytes_of(&Model {
                    m: transform.to_cols_array_2d(),
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("model"),
            layout: &self.model_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: model.as_entire_binding(),
            }],
        });
        g.model = Some((model, group));
        Some(g)
    }

    /// Mueve o gira una malla (transformación en metros).
    pub fn set_transform(&self, mesh: &GpuMesh, transform: Mat4) {
        let Some((model, _)) = &mesh.model else {
            return;
        };
        self.queue.write_buffer(
            model,
            0,
            bytemuck::bytes_of(&Model {
                m: transform.to_cols_array_2d(),
            }),
        );
    }

    /// Vuelve a mallar un chunk tras un cambio (o lo quita si quedó vacío).
    pub fn sync_chunk(&mut self, world: &World, key: IVec3) {
        self.sync_chunks(world, &[key]);
    }

    /// Malla todos los chunks del mundo (y su versión LOD), en paralelo en
    /// todos los núcleos.
    pub fn sync_all(&mut self, world: &World) {
        use rayon::prelude::*;
        self.chunks.clear();
        let meshes: Vec<(IVec3, ChunkMesh)> = world
            .chunk_keys()
            .into_par_iter()
            .map(|k| (k, motor_voxel::mesh::mesh_chunk(world, k)))
            .collect();
        for (k, m) in meshes {
            if let Some(g) = self.upload(&m) {
                self.chunks.insert(k, g);
            }
        }
        let mut regions: Vec<IVec3> = world.chunk_keys().into_iter().map(lod::region_of).collect();
        regions.sort_by_key(|k| (k.y, k.z, k.x));
        regions.dedup();
        self.lod_world = World::new();
        self.lod.clear();
        self.update_lod(world, &regions, false);
    }

    /// Recalcula regiones LOD y sus mallas. Con `vecinas`, también vuelve a
    /// mallar las regiones de al lado (sus caras del borde pueden cambiar).
    fn update_lod(&mut self, world: &World, regions: &[IVec3], vecinas: bool) {
        use rayon::prelude::*;
        let datos: Vec<(IVec3, Option<motor_voxel::Chunk>)> = regions
            .par_iter()
            .map(|r| (*r, lod::lod_chunk(world, *r)))
            .collect();
        for (r, c) in datos {
            self.lod_world.put_chunk(r, c);
        }
        let mut remallar: Vec<IVec3> = regions.to_vec();
        if vecinas {
            for r in regions {
                for d in [
                    IVec3::X,
                    IVec3::NEG_X,
                    IVec3::Y,
                    IVec3::NEG_Y,
                    IVec3::Z,
                    IVec3::NEG_Z,
                ] {
                    remallar.push(*r + d);
                }
            }
            remallar.sort_by_key(|k| (k.y, k.z, k.x));
            remallar.dedup();
        }
        let lod_world = &self.lod_world;
        let meshes: Vec<(IVec3, ChunkMesh)> = remallar
            .par_iter()
            .map(|k| {
                let mut m = motor_voxel::mesh::mesh_chunk(lod_world, *k);
                // Vóxeles LOD de 2× tamaño.
                for p in &mut m.positions {
                    for c in p.iter_mut() {
                        *c *= 2.0;
                    }
                }
                (*k, m)
            })
            .collect();
        for (k, m) in meshes {
            match self.upload(&m) {
                Some(g) => {
                    self.lod.insert(k, g);
                }
                None => {
                    self.lod.remove(&k);
                }
            }
        }
    }

    /// Vuelve a mallar varios chunks en paralelo (y sus regiones LOD).
    pub fn sync_chunks(&mut self, world: &World, keys: &[IVec3]) {
        use rayon::prelude::*;
        let meshes: Vec<(IVec3, ChunkMesh)> = keys
            .par_iter()
            .map(|k| (*k, motor_voxel::mesh::mesh_chunk(world, *k)))
            .collect();
        for (k, m) in meshes {
            match self.upload(&m) {
                Some(g) => {
                    self.chunks.insert(k, g);
                }
                None => {
                    self.chunks.remove(&k);
                }
            }
        }
        let mut regions: Vec<IVec3> = keys.iter().map(|k| lod::region_of(*k)).collect();
        regions.sort_by_key(|k| (k.y, k.z, k.x));
        regions.dedup();
        self.update_lod(world, &regions, true);
    }

    /// Triángulos de los chunks cargados.
    pub fn triangle_count(&self) -> u64 {
        self.chunks
            .values()
            .map(|m| m.triangle_count() as u64)
            .sum()
    }

    fn depth_view(&mut self, width: u32, height: u32) -> wgpu::TextureView {
        if let Some((view, w, h)) = &self.depth
            && *w == width
            && *h == height
        {
            return view.clone();
        }
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = tex.create_view(&Default::default());
        self.depth = Some((view.clone(), width, height));
        view
    }

    /// Dibuja el mundo y las mallas extra (escombros) en `target`.
    pub fn render(
        &mut self,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        camera: &Camera,
        extra: &[&GpuMesh],
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        let a = self.atmosphere;
        let view_proj = camera.view_proj(width as f32 / height.max(1) as f32);
        let frustum = Frustum::new(view_proj, camera.position, a.fog_end);
        let globals = Globals {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: camera.position.extend(1.0).to_array(),
            sun_dir: a.sun_dir.extend(0.0).to_array(),
            sky: [a.sky[0], a.sky[1], a.sky[2], 1.0],
            fog: [a.fog_start, a.fog_end, 0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let depth = self.depth_view(width, height);

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mundo"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: a.sky[0] as f64,
                            g: a.sky[1] as f64,
                            b: a.sky[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.globals_group, &[]);
            // Chunks: solo los que caen dentro de la cámara y antes de que la
            // niebla los tape del todo. Todos comparten la transformación.
            pass.set_bind_group(1, &self.identity_group, &[]);
            let lado = CHUNK_SIZE as f32 * VOXEL_SIZE;
            // Una región (2×2×2 chunks) lejana se dibuja con su malla LOD.
            let lejos = |r: IVec3| {
                let min = r.as_vec3() * lado * 2.0;
                let cerca = camera.position.clamp(min, min + Vec3::splat(lado * 2.0));
                cerca.distance(camera.position) > self.lod_distance
            };
            for (r, m) in &self.lod {
                let min = r.as_vec3() * lado * 2.0;
                if !lejos(*r) || !frustum.visible(min, min + Vec3::splat(lado * 2.0)) {
                    continue;
                }
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.index_count, 0, 0..1);
                stats.draws += 1;
                stats.triangles += m.index_count as u64 / 3;
            }
            for (k, m) in &self.chunks {
                let min = k.as_vec3() * lado;
                if lejos(lod::region_of(*k)) || !frustum.visible(min, min + Vec3::splat(lado)) {
                    continue;
                }
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.index_count, 0, 0..1);
                stats.draws += 1;
                stats.triangles += m.index_count as u64 / 3;
            }
            for m in extra {
                match &m.model {
                    Some((_, g)) => pass.set_bind_group(1, g, &[]),
                    None => pass.set_bind_group(1, &self.identity_group, &[]),
                }
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.index_count, 0, 0..1);
                stats.draws += 1;
                stats.triangles += m.index_count as u64 / 3;
            }
        }
        self.queue.submit([encoder.finish()]);
        stats
    }
}

/// Planos de la vista (normales hacia dentro) y distancia máxima, para
/// descartar chunks que no se ven.
struct Frustum {
    planes: [glam::Vec4; 5],
    eye: Vec3,
    max_dist: f32,
}

impl Frustum {
    fn new(view_proj: Mat4, eye: Vec3, max_dist: f32) -> Self {
        let (r0, r1, r2, r3) = (
            view_proj.row(0),
            view_proj.row(1),
            view_proj.row(2),
            view_proj.row(3),
        );
        // Profundidad 0..1 (DirectX): el plano cercano es la fila 2 sola; el
        // lejano lo reemplaza la distancia de la niebla.
        Self {
            planes: [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2],
            eye,
            max_dist,
        }
    }

    fn visible(&self, min: Vec3, max: Vec3) -> bool {
        // Distancia de la cámara a la caja.
        let cerca = self.eye.clamp(min, max);
        if cerca.distance_squared(self.eye) > self.max_dist * self.max_dist {
            return false;
        }
        self.planes.iter().all(|p| {
            // Esquina de la caja más adentro según la normal del plano.
            let v = Vec3::new(
                if p.x >= 0.0 { max.x } else { min.x },
                if p.y >= 0.0 { max.y } else { min.y },
                if p.z >= 0.0 { max.z } else { min.z },
            );
            p.truncate().dot(v) + p.w >= 0.0
        })
    }
}

/// Lo que se dibujó en un cuadro.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub draws: u32,
    pub triangles: u64,
}

/// Resultado de [`benchmark`].
#[derive(Clone, Debug)]
pub struct BenchResult {
    pub adapter: String,
    pub chunks_cargados: usize,
    pub triangulos_cargados: u64,
    /// Por cámara: dibujos, triángulos dibujados, ms de CPU y ms totales por cuadro.
    pub vistas: Vec<(FrameStats, f64, f64)>,
}

/// Dibuja `frames` cuadros sin ventana desde cada cámara y mide el tiempo
/// (esperando a la GPU en cada cuadro, como haría un juego con vsync apagado).
pub fn benchmark(
    world: &World,
    cameras: &[Camera],
    width: u32,
    height: u32,
    frames: u32,
    atmosphere: Atmosphere,
    lod_distance: f32,
) -> Result<BenchResult, String> {
    let (adapter, device, queue) = headless_device()?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(device.clone(), queue.clone(), format);
    renderer.atmosphere = atmosphere;
    renderer.lod_distance = lod_distance;
    renderer.sync_all(world);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("bench"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&Default::default());
    let esperar = || {
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map(|_| ())
            .map_err(|e| format!("error esperando a la GPU: {e}"))
    };
    let mut vistas = Vec::new();
    for cam in cameras {
        // Un cuadro de calentamiento.
        renderer.render(&view, width, height, cam, &[]);
        esperar()?;
        let (mut cpu, mut total) = (0.0, 0.0);
        let mut st = FrameStats::default();
        for _ in 0..frames {
            let t = std::time::Instant::now();
            st = renderer.render(&view, width, height, cam, &[]);
            cpu += t.elapsed().as_secs_f64();
            esperar()?;
            total += t.elapsed().as_secs_f64();
        }
        let n = frames.max(1) as f64;
        vistas.push((st, cpu * 1000.0 / n, total * 1000.0 / n));
    }
    Ok(BenchResult {
        adapter: adapter.get_info().name,
        chunks_cargados: renderer.chunks.len(),
        triangulos_cargados: renderer.triangle_count(),
        vistas,
    })
}

/// Crea dispositivo y cola sin ventana (GPU real o software).
pub fn headless_device() -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), String> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .map_err(|e| format!("no hay GPU disponible: {e}"))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .map_err(|e| format!("no se pudo abrir la GPU: {e}"))?;
    Ok((adapter, device, queue))
}

/// Dibuja el mundo sin ventana y devuelve los píxeles RGBA8 (sRGB).
pub fn capture(
    world: &World,
    camera: &Camera,
    width: u32,
    height: u32,
) -> Result<CaptureResult, String> {
    capture_with(world, camera, width, height, Atmosphere::default())
}

/// Igual que [`capture`], con una atmósfera propia (por ejemplo, niebla más
/// lejana para vistas aéreas).
pub fn capture_with(
    world: &World,
    camera: &Camera,
    width: u32,
    height: u32,
    atmosphere: Atmosphere,
) -> Result<CaptureResult, String> {
    let (adapter, device, queue) = headless_device()?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(device.clone(), queue.clone(), format);
    renderer.atmosphere = atmosphere;
    renderer.sync_all(world);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("captura"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&Default::default());
    renderer.render(&view, width, height, camera, &[]);

    let padded = (width * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("lectura"),
        size: (padded * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .map_err(|e| format!("error esperando a la GPU: {e}"))?;
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("{e:?}"))?;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        let start = (row * padded) as usize;
        rgba.extend_from_slice(&data[start..start + (width * 4) as usize]);
    }
    Ok(CaptureResult {
        rgba,
        width,
        height,
        triangles: renderer.triangle_count(),
        adapter: adapter.get_info().name,
    })
}

pub struct CaptureResult {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub triangles: u64,
    pub adapter: String,
}

impl CaptureResult {
    pub fn save_png(&self, path: &std::path::Path) -> Result<(), String> {
        let file = std::fs::File::create(path)
            .map_err(|e| format!("no se pudo crear {}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&self.rgba).map_err(|e| e.to_string())
    }
}
