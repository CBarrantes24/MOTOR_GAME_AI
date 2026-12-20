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
        self.proj(aspect) * self.view()
    }

    pub fn view(&self) -> Mat4 {
        glam::camera::rh::view::look_to_mat4(self.position, self.forward(), Vec3::Y)
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        glam::camera::rh::proj::directx::perspective(self.fov_y, aspect.max(0.01), 0.05, 2000.0)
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
    /// Matrices de luz de cada cascada de sombras.
    luz: [[[f32; 4]; 4]; CASCADAS],
    /// x, y = tamaño de un texel de cada cascada (m); z = 1 si hay sombras.
    sombra: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SsaoU {
    proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    tam: [f32; 4],
    params: [f32; 4],
}

/// Recursos que dependen del tamaño de la imagen.
struct Pantalla {
    w: u32,
    h: u32,
    depth: wgpu::TextureView,
    ao: wgpu::TextureView,
    grupo_ao: wgpu::BindGroup,
    grupo_aplicar: wgpu::BindGroup,
}

/// Oclusión ambiental en pantalla: pipelines y uniformes.
struct Ssao {
    uniformes: wgpu::Buffer,
    layout_ao: wgpu::BindGroupLayout,
    layout_aplicar: wgpu::BindGroupLayout,
    pipeline_ao: wgpu::RenderPipeline,
    pipeline_aplicar: wgpu::RenderPipeline,
    lineal: wgpu::Sampler,
}

const AO_FORMATO: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

impl Ssao {
    fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ssao"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ssao.wgsl").into()),
        });
        let uniforme = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let prof = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout_ao = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssao"),
            entries: &[uniforme, prof],
        });
        let layout_aplicar = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssao aplicar"),
            entries: &[
                uniforme,
                prof,
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline =
            |layout: &wgpu::BindGroupLayout, fs: &str, target: wgpu::ColorTargetState| {
                let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("ssao"),
                    bind_group_layouts: &[Some(layout)],
                    immediate_size: 0,
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(fs),
                    layout: Some(&pl),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_pantalla"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fs),
                        compilation_options: Default::default(),
                        targets: &[Some(target)],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let pipeline_ao = pipeline(&layout_ao, "fs_ao", AO_FORMATO.into());
        // Multiplicar: destino = destino × oclusión.
        let multiplicar = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::Src,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline_aplicar = pipeline(
            &layout_aplicar,
            "fs_aplicar",
            wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState {
                    color: multiplicar,
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            },
        );
        let uniformes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ssao"),
            size: std::mem::size_of::<SsaoU>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lineal = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ssao"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        Self {
            uniformes,
            layout_ao,
            layout_aplicar,
            pipeline_ao,
            pipeline_aplicar,
            lineal,
        }
    }
}

/// Cascadas del mapa de sombras del sol y radio (m) que cubre cada una.
const CASCADAS: usize = 2;
const RADIO_CASCADA: [f32; CASCADAS] = [28.0, 140.0];
/// Lado en texeles de cada cascada.
const LADO_SOMBRA: u32 = 2048;
/// Distancia extra hacia el sol para que entren los que proyectan sombra
/// desde fuera de la cascada (edificios altos).
const ALTO_SOMBRA: f32 = 160.0;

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

/// Niveles de detalle: 0 (completo) y varios más, cada uno a mitad de
/// resolución, hasta que el nivel más grueso tenga chunks de 16 m o más.
const NIVELES: usize = if VOXEL_SIZE < 0.1 {
    5
} else if VOXEL_SIZE > 0.2 {
    3
} else {
    4
};
/// Cuadros que una malla que ya no hace falta se guarda antes de liberarla.
const GRACIA: u64 = 90;

/// Un nivel de detalle: su mundo (salvo el 0, que es el del juego) y las
/// mallas que están en la GPU ahora.
#[derive(Default)]
struct Nivel {
    world: World,
    meshes: FxHashMap<IVec3, (GpuMesh, u64)>,
    /// Ya mallados sin caras visibles (último cuadro en que hicieron falta).
    vacios: FxHashMap<IVec3, u64>,
}

/// Dibuja el mundo de vóxeles.
///
/// Streaming: cada cuadro, [`Renderer::stream`] elige qué pedazos dibujar
/// (detalle completo cerca, cada vez más gruesos lejos, nada tras la niebla),
/// malla los que falten dentro de un presupuesto y libera los que ya no se
/// usan. Así la memoria de GPU no depende del tamaño del mapa.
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
    /// Nivel 0 = resolución completa; nivel n = vóxeles 2^n veces más grandes.
    levels: Vec<Nivel>,
    /// Lo que toca dibujar según la última llamada a [`Renderer::stream`].
    draw_list: Vec<(usize, IVec3)>,
    frame: u64,
    /// El nivel n se usa desde `lod_distance * 2^(n-1)` metros. `f32::INFINITY`
    /// apaga el LOD.
    pub lod_distance: f32,
    /// Chunks que se pueden mallar por cuadro (el resto espera al siguiente).
    pub stream_budget: usize,
    pantalla: Option<Pantalla>,
    /// Oclusión ambiental en pantalla (rincones y contactos más oscuros).
    pub oclusion: bool,
    ssao: Ssao,
    /// Sol con sombras (mapa de sombras en cascadas). Apagarlo ahorra una
    /// pasada por cascada.
    pub sombras: bool,
    sombra_pipeline: wgpu::RenderPipeline,
    /// Una vista por cascada (para dibujar en ella) y sus uniformes.
    sombra_capas: Vec<(wgpu::TextureView, wgpu::Buffer, wgpu::BindGroup)>,
    /// Matriz con la que se dibujó cada cascada (la lejana se redibuja
    /// cada `CADA_LEJANA` cuadros) y si ya hay algo dibujado.
    sombra_luces: [Option<Mat4>; CASCADAS],
}

/// La cascada lejana cambia poco de un cuadro a otro: se redibuja cada
/// tantos cuadros, o antes si la cámara se salió de su zona central.
const CADA_LEJANA: u64 = 3;

/// Opciones de calidad que se pueden apagar con una variable de entorno
/// (`MOTOR_SOMBRAS=0`, `MOTOR_OCLUSION=0`).
fn activado(var: &str) -> bool {
    !matches!(std::env::var(var).as_deref(), Ok("0" | "no" | "false"))
}

/// Matriz de luz de una cascada de radio `r` alrededor de `centro`, alineada a
/// texeles para que las sombras no tiemblen al mover la cámara.
fn matriz_luz(sol: Vec3, centro: Vec3, r: f32) -> Mat4 {
    let sol = sol.normalize();
    let arriba = if sol.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    // Orientación fija (no depende del centro) y luego se mueve el centro
    // en pasos de un texel.
    let rot = glam::camera::rh::view::look_at_mat4(Vec3::ZERO, -sol, arriba);
    let texel = 2.0 * r / LADO_SOMBRA as f32;
    let c = rot.transform_point3(centro);
    let c = Vec3::new(
        (c.x / texel).round() * texel,
        (c.y / texel).round() * texel,
        c.z,
    );
    let lejos = r + ALTO_SOMBRA;
    let proj = glam::camera::rh::proj::directx::orthographic(
        c.x - r,
        c.x + r,
        c.y - r,
        c.y + r,
        -c.z - lejos,
        -c.z + r + 8.0,
    );
    proj * rot
}

impl Renderer {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        color_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("voxel"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("shader.wgsl")
                    .replace("VOXELES_POR_METRO", &format!("{:.4}", 1.0 / VOXEL_SIZE))
                    .into(),
            ),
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
            entries: &[
                uniform_entry(wgpu::ShaderStages::VERTEX_FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let sombra_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sombra"),
            entries: &[uniform_entry(wgpu::ShaderStages::VERTEX)],
        });
        let sombra_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sombras"),
            size: wgpu::Extent3d {
                width: LADO_SOMBRA,
                height: LADO_SOMBRA,
                depth_or_array_layers: CASCADAS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let sombra_vista = sombra_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let sombra_muestreo = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sombras"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let sombra_capas: Vec<_> = (0..CASCADAS as u32)
            .map(|i| {
                let vista = sombra_tex.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: i,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sombra"),
                    size: std::mem::size_of::<Globals>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let grupo = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sombra"),
                    layout: &sombra_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    }],
                });
                (vista, buf, grupo)
            })
            .collect();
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
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&sombra_vista),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sombra_muestreo),
                },
            ],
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
        let sombra_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("sombra"),
                bind_group_layouts: &[Some(&sombra_layout), Some(&model_layout)],
                immediate_size: 0,
            });
        let sombra_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sombra"),
            layout: Some(&sombra_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sombra"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 1.5,
                    clamp: 0.0,
                },
            }),
            multisample: Default::default(),
            fragment: None,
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
        let ssao = Ssao::new(&device, color_format);
        Self {
            device,
            queue,
            atmosphere: Atmosphere::default(),
            pipeline,
            globals,
            globals_group,
            model_layout,
            identity_group,
            levels: (0..NIVELES).map(|_| Nivel::default()).collect(),
            draw_list: Vec::new(),
            frame: 0,
            // 384 vóxeles: 48 m con vóxeles de 12,5 cm, 24 m con 6,25 cm.
            lod_distance: 384.0 * VOXEL_SIZE,
            stream_budget: 192,
            pantalla: None,
            oclusion: activado("MOTOR_OCLUSION"),
            ssao,
            sombras: activado("MOTOR_SOMBRAS"),
            sombra_pipeline,
            sombra_capas,
            sombra_luces: [None; CASCADAS],
        }
    }

    /// Reescribe los vértices de una malla ya subida (misma cantidad de
    /// vértices e índices): para personajes animados, que cambian de pose cada cuadro.
    pub fn update_vertices(&self, gpu: &GpuMesh, mesh: &ChunkMesh) {
        let verts = Self::vertices(mesh);
        if (verts.len() * std::mem::size_of::<Vertex>()) as u64 != gpu.vertices.size() {
            return;
        }
        self.queue
            .write_buffer(&gpu.vertices, 0, bytemuck::cast_slice(&verts));
    }

    fn vertices(mesh: &ChunkMesh) -> Vec<Vertex> {
        (0..mesh.positions.len())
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
            .collect()
    }

    /// Sube vértices e índices (sin transformación propia).
    fn upload(&self, mesh: &ChunkMesh) -> Option<GpuMesh> {
        if mesh.indices.is_empty() {
            return None;
        }
        let verts = Self::vertices(mesh);
        let vertices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vertices"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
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

    /// Prepara un mundo nuevo: calcula los niveles de detalle y suelta todas
    /// las mallas. Las mallas se crean después, a medida que hacen falta,
    /// con [`Renderer::stream`].
    pub fn sync_all(&mut self, world: &World) {
        for n in &mut self.levels {
            n.meshes.clear();
            n.vacios.clear();
            n.world = World::new();
        }
        self.draw_list.clear();
        for n in 1..NIVELES {
            let src = if n == 1 {
                world
            } else {
                &self.levels[n - 1].world
            };
            let mut regiones: Vec<IVec3> =
                src.chunk_keys().into_iter().map(lod::region_of).collect();
            regiones.dedup();
            regiones.sort_by_key(|k| (k.y, k.z, k.x));
            regiones.dedup();
            let dst = build_regions(src, &regiones);
            self.levels[n].world = dst;
        }
    }

    /// Diagnóstico: cuántos vóxeles de los niveles de detalle no coinciden con
    /// los que saldrían de `world` ahora (debería ser 0 tras `sync_chunks`).
    pub fn lod_desfase(&self, world: &World) -> usize {
        let mut malos = 0;
        let mut src_fresco = None::<World>;
        for n in 1..NIVELES {
            let src = if n == 1 {
                world
            } else {
                src_fresco.as_ref().unwrap()
            };
            let mut regiones: Vec<IVec3> =
                src.chunk_keys().into_iter().map(lod::region_of).collect();
            let mut otras: Vec<IVec3> = self.levels[n].world.chunk_keys();
            regiones.append(&mut otras);
            regiones.sort_by_key(|k| (k.y, k.z, k.x));
            regiones.dedup();
            let fresco = build_regions(src, &regiones);
            for k in &regiones {
                let base = *k * CHUNK_SIZE;
                for y in 0..CHUNK_SIZE {
                    for z in 0..CHUNK_SIZE {
                        for x in 0..CHUNK_SIZE {
                            let p = base + IVec3::new(x, y, z);
                            if fresco.get(p).is_solid() != self.levels[n].world.get(p).is_solid() {
                                malos += 1;
                            }
                        }
                    }
                }
            }
            src_fresco = Some(fresco);
        }
        malos
    }

    /// Vuelve a mallar chunks que cambiaron (y actualiza sus niveles de detalle).
    pub fn sync_chunks(&mut self, world: &World, keys: &[IVec3]) {
        let mut cambiados: Vec<IVec3> = keys.to_vec();
        for n in 0..NIVELES {
            if n > 0 {
                let mut regiones: Vec<IVec3> =
                    cambiados.iter().map(|k| lod::region_of(*k)).collect();
                regiones.sort_by_key(|k| (k.y, k.z, k.x));
                regiones.dedup();
                let src = if n == 1 {
                    world
                } else {
                    &self.levels[n - 1].world
                };
                let nuevos: Vec<(IVec3, Option<motor_voxel::Chunk>)> = {
                    use rayon::prelude::*;
                    regiones
                        .par_iter()
                        .map(|r| (*r, lod::lod_chunk(src, *r)))
                        .collect()
                };
                for (r, c) in nuevos {
                    self.levels[n].world.put_chunk(r, c);
                }
                cambiados = regiones;
            }
            // Remallar los cargados que cambiaron y sus vecinos (caras del borde).
            let mut afectados: Vec<IVec3> = Vec::new();
            for k in &cambiados {
                afectados.push(*k);
                if n > 0 {
                    for d in [
                        IVec3::X,
                        IVec3::NEG_X,
                        IVec3::Y,
                        IVec3::NEG_Y,
                        IVec3::Z,
                        IVec3::NEG_Z,
                    ] {
                        afectados.push(*k + d);
                    }
                }
            }
            afectados.sort_by_key(|k| (k.y, k.z, k.x));
            afectados.dedup();
            let nivel = &mut self.levels[n];
            let cargados: Vec<IVec3> = afectados
                .into_iter()
                .filter(|k| nivel.meshes.contains_key(k) || nivel.vacios.contains_key(k) || n == 0)
                .collect();
            for k in &cargados {
                nivel.vacios.remove(k);
            }
            let src = if n == 0 { world } else { &self.levels[n].world };
            let mallas = mesh_level(src, n, &cargados);
            let frame = self.frame;
            for (k, m) in mallas {
                match self.upload(&m) {
                    Some(g) => {
                        self.levels[n].meshes.insert(k, (g, frame));
                    }
                    None => {
                        self.levels[n].meshes.remove(&k);
                    }
                }
            }
        }
    }

    /// Lado de un nodo de nivel `n`, en metros.
    fn lado(n: usize) -> f32 {
        CHUNK_SIZE as f32 * VOXEL_SIZE * (1u32 << n) as f32
    }

    fn distancia(eye: Vec3, n: usize, k: IVec3) -> f32 {
        let l = Self::lado(n);
        let min = k.as_vec3() * l;
        eye.clamp(min, min + Vec3::splat(l)).distance(eye)
    }

    /// Elige qué dibujar desde `camera` y malla lo que falte (hasta
    /// `stream_budget` chunks; `usize::MAX` = todo lo necesario ya).
    pub fn stream(&mut self, world: &World, camera: &Camera) {
        self.stream_with_budget(world, camera, self.stream_budget);
    }

    pub fn stream_with_budget(&mut self, world: &World, camera: &Camera, budget: usize) {
        self.frame += 1;
        let frame = self.frame;
        let eye = camera.position;
        let lejos = self.atmosphere.fog_end;
        let lod = self.lod_distance;
        let top = if lod.is_finite() { NIVELES - 1 } else { 0 };
        // ¿Hay que partir este nodo en sus 8 hijos?
        let partir = |n: usize, k: IVec3| {
            n > 0 && Self::distancia(eye, n, k) < lod * (1u32 << (n - 1)) as f32
        };
        let existe = |n: usize, k: IVec3| {
            if n == 0 {
                world.chunk(k).is_some()
            } else {
                self.levels[n].world.chunk(k).is_some()
            }
        };
        let mut lista = Vec::new();
        let mut pila: Vec<(usize, IVec3)> = if top == 0 {
            world.chunk_keys().into_iter().map(|k| (0, k)).collect()
        } else {
            self.levels[top]
                .world
                .chunk_keys()
                .into_iter()
                .map(|k| (top, k))
                .collect()
        };
        while let Some((n, k)) = pila.pop() {
            if Self::distancia(eye, n, k) > lejos {
                continue;
            }
            if partir(n, k) {
                for o in 0..8 {
                    let h = k * 2 + IVec3::new(o & 1, (o >> 1) & 1, (o >> 2) & 1);
                    if existe(n - 1, h) {
                        pila.push((n - 1, h));
                    }
                }
            } else {
                lista.push((n, k));
            }
        }
        // Marcar los que ya están y juntar los que faltan.
        let mut faltan: Vec<(f32, usize, IVec3)> = Vec::new();
        for &(n, k) in &lista {
            let nivel = &mut self.levels[n];
            if let Some(m) = nivel.meshes.get_mut(&k) {
                m.1 = frame;
            } else if let Some(v) = nivel.vacios.get_mut(&k) {
                *v = frame;
            } else {
                faltan.push((Self::distancia(eye, n, k), n, k));
            }
        }
        faltan.sort_by(|a, b| a.0.total_cmp(&b.0));
        faltan.truncate(budget);
        for n in 0..NIVELES {
            let keys: Vec<IVec3> = faltan.iter().filter(|f| f.1 == n).map(|f| f.2).collect();
            if keys.is_empty() {
                continue;
            }
            let src = if n == 0 { world } else { &self.levels[n].world };
            let mallas = mesh_level(src, n, &keys);
            for (k, m) in mallas {
                match self.upload(&m) {
                    Some(g) => {
                        self.levels[n].meshes.insert(k, (g, frame));
                    }
                    None => {
                        self.levels[n].vacios.insert(k, frame);
                    }
                }
            }
        }
        // Liberar lo que hace rato no se usa.
        for nivel in &mut self.levels {
            nivel.meshes.retain(|_, (_, f)| frame - *f <= GRACIA);
            nivel.vacios.retain(|_, f| frame - *f <= GRACIA * 4);
        }
        self.draw_list = lista;
    }

    /// Triángulos de las mallas que están en la GPU.
    pub fn triangle_count(&self) -> u64 {
        self.levels
            .iter()
            .flat_map(|n| n.meshes.values())
            .map(|(m, _)| m.triangle_count() as u64)
            .sum()
    }

    /// Mallas que están en la GPU ahora.
    pub fn loaded_meshes(&self) -> usize {
        self.levels.iter().map(|n| n.meshes.len()).sum()
    }

    fn pantalla(&mut self, width: u32, height: u32) -> &Pantalla {
        if let Some(p) = &self.pantalla
            && p.w == width
            && p.h == height
        {
            return self.pantalla.as_ref().unwrap();
        }
        let tex = |label, w, h, format, usage| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default())
        };
        let uso = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let depth = tex("depth", width, height, DEPTH_FORMAT, uso);
        let ao = tex("ao", width.div_ceil(2), height.div_ceil(2), AO_FORMATO, uso);
        let s = &self.ssao;
        let grupo_ao = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssao"),
            layout: &s.layout_ao,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: s.uniformes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
            ],
        });
        let grupo_aplicar = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssao aplicar"),
            layout: &s.layout_aplicar,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: s.uniformes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ao),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&s.lineal),
                },
            ],
        });
        self.pantalla = Some(Pantalla {
            w: width,
            h: height,
            depth,
            ao,
            grupo_ao,
            grupo_aplicar,
        });
        self.pantalla.as_ref().unwrap()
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
        let sombras = self.sombras && a.sun_dir.y > 0.05;
        let frame = self.frame;
        let mut redibujar = [true; CASCADAS];
        let luces: [Mat4; CASCADAS] = std::array::from_fn(|i| {
            let r = RADIO_CASCADA[i];
            // Centrada un poco por delante de la cámara: ahí está lo que se ve.
            let mut f = camera.forward();
            f.y = 0.0;
            let centro = camera.position + f.normalize_or_zero() * r * 0.5;
            let nueva = matriz_luz(a.sun_dir, centro, r);
            if i > 0
                && let Some(vieja) = self.sombra_luces[i]
            {
                // ¿Sigue la cámara dentro de la mitad central de la vieja?
                let p = vieja.project_point3(camera.position);
                if !frame.is_multiple_of(CADA_LEJANA) && p.x.abs() < 0.5 && p.y.abs() < 0.5 {
                    redibujar[i] = false;
                    return vieja;
                }
            }
            nueva
        });
        let globals = Globals {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: camera.position.extend(1.0).to_array(),
            sun_dir: a.sun_dir.extend(0.0).to_array(),
            sky: [a.sky[0], a.sky[1], a.sky[2], 1.0],
            fog: [a.fog_start, a.fog_end, 0.0, 0.0],
            luz: luces.map(|m| m.to_cols_array_2d()),
            sombra: [
                2.0 * RADIO_CASCADA[0] / LADO_SOMBRA as f32,
                2.0 * RADIO_CASCADA[1] / LADO_SOMBRA as f32,
                if sombras { 1.0 } else { 0.0 },
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let proj = camera.proj(width as f32 / height.max(1) as f32);
        self.queue.write_buffer(
            &self.ssao.uniformes,
            0,
            bytemuck::bytes_of(&SsaoU {
                proj: proj.to_cols_array_2d(),
                inv_proj: proj.inverse().to_cols_array_2d(),
                tam: [
                    width as f32,
                    height as f32,
                    width.div_ceil(2) as f32,
                    height.div_ceil(2) as f32,
                ],
                params: [1.2, 1.5, a.fog_end.min(120.0), 0.0],
            }),
        );
        let oclusion = self.oclusion;
        self.pantalla(width, height);
        let pantalla = self.pantalla.as_ref().unwrap();
        let depth = &pantalla.depth;

        let mut encoder = self.device.create_command_encoder(&Default::default());
        for (i, luz) in luces.iter().enumerate() {
            if !redibujar[i] && sombras {
                continue;
            }
            self.sombra_luces[i] = Some(*luz);
            let (vista, buf, grupo) = &self.sombra_capas[i];
            let mut g = globals;
            g.view_proj = luz.to_cols_array_2d();
            self.queue.write_buffer(buf, 0, bytemuck::bytes_of(&g));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sombra"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: vista,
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
            if !sombras {
                continue;
            }
            pass.set_pipeline(&self.sombra_pipeline);
            pass.set_bind_group(0, grupo, &[]);
            pass.set_bind_group(1, &self.identity_group, &[]);
            let caja = CajaLuz::new(*luz);
            for &(n, k) in &self.draw_list {
                let Some((m, _)) = self.levels[n].meshes.get(&k) else {
                    continue;
                };
                let l = Self::lado(n);
                let min = k.as_vec3() * l;
                if !caja.toca(min, min + Vec3::splat(l)) {
                    continue;
                }
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.index_count, 0, 0..1);
                stats.sombra_draws += 1;
            }
            for m in extra {
                match &m.model {
                    Some((_, g)) => pass.set_bind_group(1, g, &[]),
                    None => pass.set_bind_group(1, &self.identity_group, &[]),
                }
                pass.set_vertex_buffer(0, m.vertices.slice(..));
                pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.index_count, 0, 0..1);
                stats.sombra_draws += 1;
            }
        }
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
                    view: depth,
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
            for &(n, k) in &self.draw_list {
                let Some((m, _)) = self.levels[n].meshes.get(&k) else {
                    continue;
                };
                let l = Self::lado(n);
                let min = k.as_vec3() * l;
                if !frustum.visible(min, min + Vec3::splat(l)) {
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
        if oclusion {
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ssao"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &pantalla.ao,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.ssao.pipeline_ao);
                pass.set_bind_group(0, &pantalla.grupo_ao, &[]);
                pass.draw(0..3, 0..1);
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ssao aplicar"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.ssao.pipeline_aplicar);
            pass.set_bind_group(0, &pantalla.grupo_aplicar, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        stats
    }
}

/// Volumen que ve una cámara de luz ortográfica, para saber qué pedazos
/// proyectan sombra dentro de una cascada.
struct CajaLuz {
    m: Mat4,
}

impl CajaLuz {
    fn new(m: Mat4) -> Self {
        Self { m }
    }

    /// ¿La caja `min..max` cae (aunque sea en parte) dentro del volumen?
    fn toca(&self, min: Vec3, max: Vec3) -> bool {
        let c = (min + max) * 0.5;
        let h = (max - min) * 0.5;
        let p = self.m.project_point3(c);
        // Medio ancho de la caja en cada eje del volumen (la proyección es
        // ortográfica: afín).
        let ex = Vec3::new(
            self.m.row(0).truncate().abs().dot(h),
            self.m.row(1).truncate().abs().dot(h),
            self.m.row(2).truncate().abs().dot(h),
        );
        p.x + ex.x >= -1.0
            && p.x - ex.x <= 1.0
            && p.y + ex.y >= -1.0
            && p.y - ex.y <= 1.0
            && p.z + ex.z >= 0.0
            && p.z - ex.z <= 1.0
    }
}

/// Calcula en paralelo los chunks LOD de `regiones` a partir de `src`.
fn build_regions(src: &World, regiones: &[IVec3]) -> World {
    use rayon::prelude::*;
    let datos: Vec<(IVec3, Option<motor_voxel::Chunk>)> = regiones
        .par_iter()
        .map(|r| (*r, lod::lod_chunk(src, *r)))
        .collect();
    let mut w = World::new();
    for (r, c) in datos {
        w.put_chunk(r, c);
    }
    w
}

/// Malla en paralelo chunks del nivel `n` (posiciones escaladas a metros).
fn mesh_level(src: &World, n: usize, keys: &[IVec3]) -> Vec<(IVec3, ChunkMesh)> {
    use rayon::prelude::*;
    let escala = (1u32 << n) as f32;
    keys.par_iter()
        .map(|k| {
            let mut m = motor_voxel::mesh::mesh_chunk_nivel(src, *k, n);
            if n > 0 {
                for p in &mut m.positions {
                    for c in p.iter_mut() {
                        *c *= escala;
                    }
                }
            }
            (*k, m)
        })
        .collect()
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
    /// Dibujos en las pasadas de sombra.
    pub sombra_draws: u32,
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
        // Cargar lo que se ve desde aquí y un cuadro de calentamiento.
        renderer.stream_with_budget(world, cam, usize::MAX);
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
        chunks_cargados: renderer.loaded_meshes(),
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
    capture_extra(world, camera, width, height, atmosphere, &[])
}

/// Igual que [`capture_with`], dibujando además mallas sueltas (personajes,
/// escombros) con su transformación en metros.
pub fn capture_extra(
    world: &World,
    camera: &Camera,
    width: u32,
    height: u32,
    atmosphere: Atmosphere,
    extra: &[(ChunkMesh, Mat4)],
) -> Result<CaptureResult, String> {
    let (adapter, device, queue) = headless_device()?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(device.clone(), queue.clone(), format);
    renderer.atmosphere = atmosphere;
    renderer.sync_all(world);
    renderer.stream_with_budget(world, camera, usize::MAX);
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
    let mallas: Vec<GpuMesh> = extra
        .iter()
        .filter_map(|(m, t)| renderer.create_mesh(m, *t))
        .collect();
    let refs: Vec<&GpuMesh> = mallas.iter().collect();
    renderer.render(&view, width, height, camera, &refs);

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
        let bytes = self.png_bytes()?;
        std::fs::write(path, bytes).map_err(|e| format!("no se pudo crear {}: {e}", path.display()))
    }

    /// La imagen codificada como PNG.
    pub fn png_bytes(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, self.width, self.height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().map_err(|e| e.to_string())?;
            w.write_image_data(&self.rgba).map_err(|e| e.to_string())?;
        }
        Ok(out)
    }
}
