// Sombreado de vóxeles: sol direccional con sombras en cascadas + luz de
// cielo hemisférica, variación de tono por vóxel y niebla por distancia.

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    sun_dir: vec4<f32>,
    sky: vec4<f32>,
    // x = inicio de la niebla (m), y = fin de la niebla (m)
    fog: vec4<f32>,
    // Matrices de luz de las 2 cascadas de sombra.
    luz0: mat4x4<f32>,
    luz1: mat4x4<f32>,
    // x, y = tamaño de texel de cada cascada (m); z = 1 si hay sombras.
    sombra: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var mapa_sombra: texture_depth_2d_array;
@group(0) @binding(2) var muestreo_sombra: sampler_comparison;

struct Model {
    m: mat4x4<f32>,
};
@group(1) @binding(0) var<uniform> model: Model;

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) local: vec3<f32>,
};

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) normal4: vec4<f32>, @location(2) color4: vec4<f32>) -> VOut {
    let normal = normal4.xyz;
    let color = color4.rgb;
    var o: VOut;
    let world = (model.m * vec4<f32>(pos, 1.0)).xyz;
    o.clip = g.view_proj * vec4<f32>(world, 1.0);
    o.world = world;
    o.normal = (model.m * vec4<f32>(normal, 0.0)).xyz;
    o.color = color;
    o.local = pos;
    return o;
}

// Pasada de sombras: solo profundidad desde el sol.
@vertex
fn vs_sombra(@location(0) pos: vec3<f32>, @location(1) normal4: vec4<f32>, @location(2) color4: vec4<f32>) -> @builtin(position) vec4<f32> {
    return g.view_proj * (model.m * vec4<f32>(pos, 1.0));
}

// Fracción de luz del sol que llega (0 = sombra) usando la cascada `c`.
// Cuatro lecturas con filtro bilineal de comparación: borde suave barato.
fn pcf(uv: vec2<f32>, z: f32, c: i32) -> f32 {
    let t = 0.75 / 2048.0;
    var s = textureSampleCompareLevel(mapa_sombra, muestreo_sombra, uv + vec2<f32>(-t, -t), c, z);
    s += textureSampleCompareLevel(mapa_sombra, muestreo_sombra, uv + vec2<f32>(t, -t), c, z);
    s += textureSampleCompareLevel(mapa_sombra, muestreo_sombra, uv + vec2<f32>(-t, t), c, z);
    s += textureSampleCompareLevel(mapa_sombra, muestreo_sombra, uv + vec2<f32>(t, t), c, z);
    return s * 0.25;
}

fn en_cascada(m: mat4x4<f32>, p: vec3<f32>) -> vec3<f32> {
    let q = m * vec4<f32>(p, 1.0);
    return vec3<f32>(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5, q.z);
}

fn luz_sol(p: vec3<f32>, n: vec3<f32>) -> f32 {
    if (g.sombra.z < 0.5) {
        return 1.0;
    }
    // Desplazar el punto por su normal evita el "acné" de sombras.
    let a = en_cascada(g.luz0, p + n * g.sombra.x * 1.5);
    let borde0 = max(abs(a.x - 0.5), abs(a.y - 0.5));
    if (borde0 < 0.48 && a.z < 1.0) {
        return pcf(a.xy, a.z, 0);
    }
    let b = en_cascada(g.luz1, p + n * g.sombra.y * 1.5);
    let borde1 = max(abs(b.x - 0.5), abs(b.y - 0.5));
    if (borde1 < 0.5 && b.z < 1.0) {
        // Se desvanece al borde de la cascada lejana.
        let f = smoothstep(0.40, 0.5, borde1);
        return mix(pcf(b.xy, b.z, 1), 1.0, f);
    }
    return 1.0;
}

fn hash3(p: vec3<f32>) -> f32 {
    return fract(sin(dot(p, vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    let n = normalize(i.normal);
    // Vóxel al que pertenece el fragmento.
    let cell = floor(i.local * VOXELES_POR_METRO - n * 0.5);
    let grain = 0.88 + 0.12 * hash3(cell);
    // Colores de material definidos en sRGB: pasarlos a lineal.
    let albedo = pow(i.color, vec3<f32>(2.2)) * grain;

    var sun = max(dot(n, normalize(g.sun_dir.xyz)), 0.0);
    if (sun > 0.0) {
        sun *= luz_sol(i.world, n);
    }
    let sky_light = 0.55 + 0.45 * n.y;
    let lit = albedo * (vec3<f32>(1.0, 0.95, 0.85) * sun * 1.1 + g.sky.rgb * sky_light * 0.9 + vec3<f32>(0.03));

    let dist = distance(i.world, g.camera_pos.xyz);
    let fog = clamp((dist - g.fog.x) / max(g.fog.y - g.fog.x, 0.001), 0.0, 1.0);
    return vec4<f32>(mix(lit, g.sky.rgb, fog * fog), 1.0);
}
