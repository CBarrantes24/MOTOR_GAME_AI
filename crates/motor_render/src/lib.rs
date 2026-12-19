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
use motor_voxel::{VOXEL_SIZE, World, mesh::ChunkMesh};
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
    normal: [f32; 3],
    color: [f32; 3],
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

/// Malla subida a la GPU con su propia transformación (desplazamiento).
pub struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    model: wgpu::Buffer,
    model_group: wgpu::BindGroup,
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
    chunks: FxHashMap<IVec3, GpuMesh>,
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
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3];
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
        Self {
            device,
            queue,
            atmosphere: Atmosphere::default(),
            pipeline,
            globals,
            globals_group,
            model_layout,
            chunks: FxHashMap::default(),
            depth: None,
        }
    }

    /// Sube una malla a la GPU con una transformación inicial (en metros).
    pub fn create_mesh(&self, mesh: &ChunkMesh, transform: Mat4) -> Option<GpuMesh> {
        if mesh.indices.is_empty() {
            return None;
        }
        let verts: Vec<Vertex> = (0..mesh.positions.len())
            .map(|i| Vertex {
                pos: mesh.positions[i],
                normal: mesh.normals[i],
                color: mesh.colors[i],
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
        let model = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("model"),
                contents: bytemuck::bytes_of(&Model {
                    m: transform.to_cols_array_2d(),
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let model_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("model"),
            layout: &self.model_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: model.as_entire_binding(),
            }],
        });
        Some(GpuMesh {
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            model,
            model_group,
        })
    }

    /// Mueve o gira una malla (transformación en metros).
    pub fn set_transform(&self, mesh: &GpuMesh, transform: Mat4) {
        self.queue.write_buffer(
            &mesh.model,
            0,
            bytemuck::bytes_of(&Model {
                m: transform.to_cols_array_2d(),
            }),
        );
    }

    /// Vuelve a mallar un chunk tras un cambio (o lo quita si quedó vacío).
    pub fn sync_chunk(&mut self, world: &World, key: IVec3) {
        let mesh = motor_voxel::mesh::mesh_chunk(world, key);
        match self.create_mesh(&mesh, Mat4::IDENTITY) {
            Some(m) => {
                self.chunks.insert(key, m);
            }
            None => {
                self.chunks.remove(&key);
            }
        }
    }

    /// Malla todos los chunks del mundo, en paralelo en todos los núcleos.
    pub fn sync_all(&mut self, world: &World) {
        use rayon::prelude::*;
        self.chunks.clear();
        let meshes: Vec<(IVec3, ChunkMesh)> = world
            .chunk_keys()
            .into_par_iter()
            .map(|k| (k, motor_voxel::mesh::mesh_chunk(world, k)))
            .collect();
        for (k, m) in meshes {
            if let Some(g) = self.create_mesh(&m, Mat4::IDENTITY) {
                self.chunks.insert(k, g);
            }
        }
    }

    /// Vuelve a mallar varios chunks en paralelo.
    pub fn sync_chunks(&mut self, world: &World, keys: &[IVec3]) {
        use rayon::prelude::*;
        let meshes: Vec<(IVec3, ChunkMesh)> = keys
            .par_iter()
            .map(|k| (*k, motor_voxel::mesh::mesh_chunk(world, *k)))
            .collect();
        for (k, m) in meshes {
            match self.create_mesh(&m, Mat4::IDENTITY) {
                Some(g) => {
                    self.chunks.insert(k, g);
                }
                None => {
                    self.chunks.remove(&k);
                }
            }
        }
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
    ) {
        let a = self.atmosphere;
        let globals = Globals {
            view_proj: camera
                .view_proj(width as f32 / height.max(1) as f32)
                .to_cols_array_2d(),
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
            for m in self.chunks.values().chain(extra.iter().copied()) {
                pass.set_bind_group(1, &m.model_group, &[]);
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.index_count, 0, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
    }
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
