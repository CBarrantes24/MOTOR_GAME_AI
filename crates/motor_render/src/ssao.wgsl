// Oclusión ambiental en pantalla (SSAO): oscurece rincones, bajo aleros,
// entre edificios y alrededor de los personajes. Se calcula a media
// resolución a partir de la profundidad y luego se multiplica sobre la imagen.

struct U {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    // x, y = tamaño de la imagen; z, w = tamaño del mapa de oclusión.
    tam: vec4<f32>,
    // x = radio (m), y = intensidad, z = distancia a la que se apaga (m).
    params: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var profundidad: texture_depth_2d;
@group(0) @binding(2) var oclusion: texture_2d<f32>;
@group(0) @binding(3) var lineal: sampler;

@vertex
fn vs_pantalla(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// Posición en el espacio de la cámara del píxel `p` (en píxeles de la imagen).
fn posicion(p: vec2<i32>) -> vec3<f32> {
    let q = clamp(p, vec2<i32>(0), vec2<i32>(u.tam.xy) - 1);
    let z = textureLoad(profundidad, q, 0);
    let uv = (vec2<f32>(q) + 0.5) / u.tam.xy;
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, z, 1.0);
    let v = u.inv_proj * ndc;
    return v.xyz / v.w;
}

fn ruido(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_ao(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let escala = u.tam.xy / u.tam.zw;
    let pix = vec2<i32>(frag.xy * escala);
    let z = textureLoad(profundidad, clamp(pix, vec2<i32>(0), vec2<i32>(u.tam.xy) - 1), 0);
    if (z >= 1.0) {
        return vec4<f32>(1.0);
    }
    let p = posicion(pix);
    let dist = -p.z;
    if (dist > u.params.z) {
        return vec4<f32>(1.0);
    }
    // Normal a partir de los vecinos: se toma el lado más cercano en
    // profundidad para no mezclar con el fondo en los bordes.
    let px1 = posicion(pix + vec2<i32>(1, 0));
    let px0 = posicion(pix - vec2<i32>(1, 0));
    let py1 = posicion(pix + vec2<i32>(0, 1));
    let py0 = posicion(pix - vec2<i32>(0, 1));
    var dx = px1 - p;
    if (abs(px0.z - p.z) < abs(dx.z)) { dx = p - px0; }
    var dy = py1 - p;
    if (abs(py0.z - p.z) < abs(dy.z)) { dy = p - py0; }
    var n = normalize(cross(dy, dx));
    if (dot(n, p) > 0.0) { n = -n; }

    // Base girada al azar por píxel: cambia el patrón de muestras.
    let ang = ruido(frag.xy) * 6.2831853;
    var t = normalize(cross(n, vec3<f32>(0.0, 1.0, 0.0)));
    if (abs(n.y) > 0.9) { t = normalize(cross(n, vec3<f32>(1.0, 0.0, 0.0))); }
    let b = cross(n, t);
    let t2 = t * cos(ang) + b * sin(ang);
    let b2 = cross(n, t2);

    let radio = u.params.x;
    var tapado = 0.0;
    let N = 8;
    for (var i = 0; i < N; i++) {
        let fi = f32(i);
        // Espiral en el hemisferio, más muestras cerca del punto.
        let a = fi * 2.3999632;
        let r = (fi + 0.5) / f32(N);
        let h = sqrt(1.0 - r);
        let dir = t2 * (cos(a) * r) + b2 * (sin(a) * r) + n * (h * 0.9 + 0.1);
        let s = p + dir * radio * mix(0.2, 1.0, r * r);
        let c = u.proj * vec4<f32>(s, 1.0);
        let uv = vec2<f32>(c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5);
        if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) {
            continue;
        }
        let q = posicion(vec2<i32>(uv * u.tam.xy));
        // ¿Hay algo delante de la muestra? Cuenta solo si está cerca (si no,
        // es un objeto lejano delante y no debería oscurecer).
        let delante = q.z - s.z;
        if (delante > 0.02) {
            tapado += smoothstep(0.0, 1.0, radio / abs(p.z - q.z));
        }
    }
    var ao = 1.0 - tapado / f32(N) * u.params.y;
    // Se apaga con la distancia (ya lo cubre la niebla).
    ao = mix(ao, 1.0, smoothstep(u.params.z * 0.6, u.params.z, dist));
    return vec4<f32>(clamp(ao, 0.0, 1.0));
}

// Aplica la oclusión (mezcla multiplicativa) con un desenfoque que respeta
// los bordes de profundidad.
// Distancia a la cámara (m) de una profundidad del búfer.
fn distancia(d: f32) -> f32 {
    return u.proj[3][2] / (d + u.proj[2][2]);
}

@fragment
fn fs_aplicar(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let pix = vec2<i32>(frag.xy);
    let z0 = textureLoad(profundidad, pix, 0);
    if (z0 >= 1.0) {
        return vec4<f32>(1.0);
    }
    let d0 = distancia(z0);
    let paso = 1.0 / u.tam.zw;
    let uv = frag.xy / u.tam.xy;
    var suma = 0.0;
    var peso = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let quv = uv + vec2<f32>(f32(x), f32(y)) * paso;
            let qz = textureLoad(profundidad, clamp(vec2<i32>(quv * u.tam.xy), vec2<i32>(0), vec2<i32>(u.tam.xy) - 1), 0);
            let w = 1.0 / (1.0 + abs(distancia(qz) - d0) * 8.0);
            suma += textureSampleLevel(oclusion, lineal, quv, 0.0).r * w;
            peso += w;
        }
    }
    let ao = suma / max(peso, 0.0001);
    return vec4<f32>(ao, ao, ao, 1.0);
}
