// Sombreado de vóxeles: sol direccional + luz de cielo hemisférica,
// variación de tono por vóxel y niebla por distancia.

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    sun_dir: vec4<f32>,
    sky: vec4<f32>,
    // x = inicio de la niebla (m), y = fin de la niebla (m)
    fog: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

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

fn hash3(p: vec3<f32>) -> f32 {
    return fract(sin(dot(p, vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    let n = normalize(i.normal);
    // Vóxel al que pertenece el fragmento (0,25 m por vóxel).
    let cell = floor(i.local * 4.0 - n * 0.5);
    let grain = 0.88 + 0.12 * hash3(cell);
    // Colores de material definidos en sRGB: pasarlos a lineal.
    let albedo = pow(i.color, vec3<f32>(2.2)) * grain;

    let sun = max(dot(n, normalize(g.sun_dir.xyz)), 0.0);
    let sky_light = 0.55 + 0.45 * n.y;
    let lit = albedo * (vec3<f32>(1.0, 0.95, 0.85) * sun * 1.1 + g.sky.rgb * sky_light * 0.9 + vec3<f32>(0.03));

    let dist = distance(i.world, g.camera_pos.xyz);
    let fog = clamp((dist - g.fog.x) / max(g.fog.y - g.fog.x, 0.001), 0.0, 1.0);
    return vec4<f32>(mix(lit, g.sky.rgb, fog * fog), 1.0);
}
