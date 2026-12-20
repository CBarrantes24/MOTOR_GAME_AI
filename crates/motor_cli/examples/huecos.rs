//! Busca huecos en la malla: lanza rayos contra los vóxeles y contra la malla
//! dibujada; si el rayo toca un vóxel sólido pero atraviesa la malla sin
//! tocar nada hasta bastante más abajo, ahí se vería a través del mundo.
//!
//! Uso: MOTOR_MALLA=mixto cargo run --release --example huecos -- escena.json [paso_m]
use glam::{IVec3, Vec3};
use motor_voxel::mesh::{ChunkMesh, mesh_chunk};
use motor_voxel::{CHUNK_SIZE, VOXEL_SIZE};
use rustc_hash::FxHashMap;

fn tri(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let t0 = o - a;
    let u = t0.dot(p) * inv;
    if !(-1e-4..=1.0001).contains(&u) {
        return None;
    }
    let q = t0.cross(e1);
    let v = d.dot(q) * inv;
    if v < -1e-4 || u + v > 1.0001 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ruta = &args[0];
    let paso: f32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(2.0);
    let escena: motor_escena::Escena =
        serde_json::from_str(&std::fs::read_to_string(ruta).unwrap()).unwrap();
    let w = escena.construir();
    let (modo, p) = motor_voxel::suave::config();
    eprintln!("malla {} paso {p}", modo.nombre());
    let t = std::time::Instant::now();
    let mallas: FxHashMap<IVec3, ChunkMesh> = {
        use rayon::prelude::*;
        w.chunk_keys()
            .into_par_iter()
            .map(|k| (k, mesh_chunk(&w, k)))
            .collect()
    };
    let tris: usize = mallas.values().map(|m| m.triangle_count()).sum();
    eprintln!(
        "{} triángulos, mallado {:.1} s",
        tris,
        t.elapsed().as_secs_f32()
    );
    let lado = CHUNK_SIZE as f32 * VOXEL_SIZE;
    let ancho = escena.suelo.ancho;
    let fondo = escena.suelo.fondo;
    let dirs = [
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(0.7, -0.7, 0.0),
        Vec3::new(-0.7, -0.7, 0.0),
        Vec3::new(0.0, -0.7, 0.7),
        Vec3::new(0.0, -0.7, -0.7),
        Vec3::new(0.94, -0.34, 0.0),
        Vec3::new(0.0, -0.34, -0.94),
    ];
    let mut rayos = Vec::new();
    let mut x = 3.0;
    while x < ancho - 3.0 {
        let mut z = 3.0;
        while z < fondo - 3.0 {
            for d in dirs {
                rayos.push((x, z, d.normalize()));
            }
            z += paso;
        }
        x += paso;
    }
    use rayon::prelude::*;
    let huecos: Vec<(Vec3, f32)> = rayos
        .par_iter()
        .filter_map(|&(x, z, d)| {
            // Empezar justo sobre el suelo, para no chocar con techos lejanos.
            let col = IVec3::new((x / VOXEL_SIZE) as i32, 0, (z / VOXEL_SIZE) as i32);
            let mut top = None;
            for y in (0..(400.0 / VOXEL_SIZE) as i32).rev() {
                if w.get(IVec3::new(col.x, y, col.z)).is_solid() {
                    top = Some(y as f32 * VOXEL_SIZE);
                    break;
                }
            }
            let o = Vec3::new(x, top? + 3.0, z) - d * 3.0;
            let (v, _) = w.raycast(o / VOXEL_SIZE, d, 60.0 / VOXEL_SIZE)?;
            // Distancia al vóxel tocado.
            let centro = (v.as_vec3() + Vec3::splat(0.5)) * VOXEL_SIZE;
            let dv = (centro - o).dot(d);
            // Rayo contra la malla hasta dv + 1,5 m.
            let lim = dv + 1.5;
            let mut cerca = f32::INFINITY;
            let n = (lim / (lado * 0.5)).ceil() as i32 + 1;
            let mut vistos = rustc_hash::FxHashSet::default();
            for i in 0..=n {
                let p = o + d * (i as f32 * lado * 0.5);
                let k = (p / lado).floor().as_ivec3();
                for dz in -1..=1 {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let kk = k + IVec3::new(dx, dy, dz);
                            if !vistos.insert(kk) {
                                continue;
                            }
                            let Some(m) = mallas.get(&kk) else { continue };
                            for t in m.indices.chunks_exact(3) {
                                let a = Vec3::from_array(m.positions[t[0] as usize]);
                                let b = Vec3::from_array(m.positions[t[1] as usize]);
                                let c = Vec3::from_array(m.positions[t[2] as usize]);
                                if let Some(h) = tri(o, d, a, b, c) {
                                    cerca = cerca.min(h);
                                }
                            }
                        }
                    }
                }
            }
            (cerca > lim).then_some((centro, dv))
        })
        .collect();
    println!(
        "{{\"modo\": \"{}\", \"triangulos\": {}, \"rayos\": {}, \"huecos\": {}}}",
        modo.nombre(),
        tris,
        rayos.len(),
        huecos.len()
    );
    let mut por: std::collections::BTreeMap<String, usize> = Default::default();
    for (c, _) in &huecos {
        let v = (*c / VOXEL_SIZE).floor().as_ivec3();
        *por.entry(format!("{:?}", w.get(v))).or_default() += 1;
    }
    eprintln!("por material: {por:?}");
    for (c, _) in huecos
        .iter()
        .filter(|(c, _)| c.x > 1.0 && c.z > 1.0 && c.x < ancho - 1.0 && c.z < fondo - 1.0)
        .take(25)
    {
        let v = (*c / VOXEL_SIZE).floor().as_ivec3();
        let mat = w.get(v);
        let arriba = w.get(v + IVec3::Y);
        eprintln!(
            "  hueco en {:.1},{:.1},{:.1} ({mat:?}, encima {arriba:?})",
            c.x, c.y, c.z
        );
    }
}
