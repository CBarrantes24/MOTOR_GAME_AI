//! Aristas abiertas de la malla cerca de un punto: abiertas escena.json x y z
use glam::{IVec3, Vec3};
use motor_voxel::mesh::mesh_chunk;
use motor_voxel::{CHUNK_SIZE, VOXEL_SIZE};
use rustc_hash::FxHashMap;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let escena: motor_escena::Escena =
        serde_json::from_str(&std::fs::read_to_string(&a[0]).unwrap()).unwrap();
    let w = escena.construir();
    let f = |i: usize| a[i].parse::<f32>().unwrap();
    let p = Vec3::new(f(1), f(2), f(3));
    let lado = CHUNK_SIZE as f32 * VOXEL_SIZE;
    let k0 = (p / lado).floor().as_ivec3();
    let mut aristas: FxHashMap<([i32; 3], [i32; 3]), (i32, IVec3)> = FxHashMap::default();
    let q = |p: [f32; 3]| p.map(|c| (c * 1000.0).round() as i32);
    for dz in -2..=2 {
        for dy in -2..=2 {
            for dx in -2..=2 {
                let k = k0 + IVec3::new(dx, dy, dz);
                if w.chunk(k).is_none() {
                    continue;
                }
                let m = mesh_chunk(&w, k);
                for t in m.indices.chunks_exact(3) {
                    for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                        let (pa, pb) = (q(m.positions[a as usize]), q(m.positions[b as usize]));
                        let c = if pa < pb { (pa, pb) } else { (pb, pa) };
                        let e = aristas.entry(c).or_insert((0, k));
                        e.0 += 1;
                    }
                }
            }
        }
    }
    let mut abiertas: Vec<_> = aristas
        .into_iter()
        .filter(|(_, (n, _))| *n == 1)
        .map(|((a, b), (_, k))| {
            let g = |p: [i32; 3]| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32) / 1000.0;
            (g(a), g(b), k)
        })
        .filter(|(a, _, _)| a.distance(p) < 3.0)
        .collect();
    abiertas.sort_by(|x, y| x.0.distance(p).total_cmp(&y.0.distance(p)));
    println!("{} abiertas cerca", abiertas.len());
    for (a, b, k) in abiertas.iter().take(20) {
        println!("{a:.3} -> {b:.3} chunk {k}");
    }
}
