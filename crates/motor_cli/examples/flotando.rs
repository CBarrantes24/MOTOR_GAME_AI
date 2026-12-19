//! Prueba manual: volar la planta baja de varios edificios de un mapa real y
//! contar lo que queda en el aire. Uso: cargo run --release --example flotando -- mapas/prueba/escena.json
use glam::{IVec3, Vec3};
use motor_voxel::estructura::Estructuras;
use motor_voxel::{Explosion, VOXEL_SIZE};

fn main() {
    let ruta = std::env::args().nth(1).expect("escena");
    let escena: motor_escena::Escena =
        serde_json::from_str(&std::fs::read_to_string(&ruta).unwrap()).unwrap();
    let mut w = escena.construir();
    let v = |m: f32| (m / VOXEL_SIZE) as i32;
    let mut est = Estructuras::new();
    let mut total_flotando = 0;
    // Buscar edificios: columnas de ladrillo/concreto altas en una cuadrícula.
    let mut edificios = Vec::new();
    'buscar: for gz in 0..40 {
        for gx in 0..40 {
            let (x, z) = (v(20.0 + gx as f32 * 10.0), v(20.0 + gz as f32 * 10.0));
            let mut suelo = None;
            let mut alto = 0;
            for y in (0..v(400.0)).rev() {
                let m = w.get(IVec3::new(x, y, z));
                if m.is_solid() && !m.is_ground() {
                    alto += 1;
                } else if m.is_ground() {
                    suelo = Some(y);
                    break;
                }
            }
            if let Some(s) = suelo
                && alto > v(4.0)
            {
                edificios.push(IVec3::new(x, s, z));
                if edificios.len() >= 6 {
                    break 'buscar;
                }
            }
        }
    }
    println!("{} edificios", edificios.len());
    for b in &edificios {
        // Anillo de cargas a 1,5 m del suelo alrededor del punto.
        for (dx, dz) in [
            (-3.0, -3.0),
            (3.0, -3.0),
            (-3.0, 3.0),
            (3.0, 3.0),
            (0.0, 0.0),
            (0.0, -3.0),
            (0.0, 3.0),
            (-3.0, 0.0),
            (3.0, 0.0),
        ] {
            est.explotar(
                &mut w,
                Explosion {
                    center: Vec3::new(
                        (b.x + v(dx)) as f32,
                        (b.y + v(1.5)) as f32,
                        (b.z + v(dz)) as f32,
                    ),
                    radius: 1.5 / VOXEL_SIZE,
                    power: 6,
                },
            );
        }
    }
    let mut t = 0.0;
    while est.activo() && t < 60.0 {
        let r = est.paso(&mut w, 0.05);
        for d in &r.debris {
            w.settle_debris(d);
        }
        t += 0.05;
    }
    for b in &edificios {
        let r = v(20.0);
        let f = w.floating_count(
            IVec3::new(b.x - r, b.y - v(2.0), b.z - r),
            IVec3::new(b.x + r, b.y + v(40.0), b.z + r),
        );
        println!("edificio en {b}: {f} vóxeles flotando");
        if f > 0 {
            for y in b.y - v(2.0)..b.y + v(40.0) {
                for z in b.z - r..b.z + r {
                    for x in b.x - r..b.x + r {
                        let p = IVec3::new(x, y, z);
                        let m = w.get(p);
                        if m.is_solid() && !m.is_ground() && w.floating_count(p, p) > 0 {
                            println!("  {p} {m:?} abajo={:?}", w.get(p - IVec3::Y));
                        }
                    }
                }
            }
        }
        total_flotando += f;
    }
    println!(
        "colapsos {} total flotando {total_flotando} ({t:.1} s)",
        est.colapsos
    );
}
