//! Galería de poses de los personajes (para revisar las animaciones a ojo).
//! Uso: cargo run --release --example poses -- salida.png

use glam::{Mat4, Vec3};
use motor_actores::ESQUELETO;
use motor_actores::animacion::{Animador, Entrada, malla_posada};
use motor_escena::TipoActor;
use motor_voxel::{Material, VOXEL_SIZE, World};

fn main() {
    let salida = std::env::args().nth(1).unwrap_or("poses.png".into());
    let mut w = World::new();
    let l = (12.0 / VOXEL_SIZE) as i32;
    w.fill_box(
        glam::IVec3::new(-l, 0, -l),
        glam::IVec3::new(l, 0, l),
        Material::Asfalto,
    );
    let base = Entrada {
        velocidad: 0.0,
        en_suelo: true,
        vivo: true,
        zombie: false,
        apuntando: false,
        fusil: false,
    };
    // (tipo, ropa, entrada, segundos, evento)
    let casos: Vec<(TipoActor, [f32; 3], Entrada, f32, &str)> = vec![
        (TipoActor::Civil, [0.75, 0.7, 0.55], base, 1.0, ""),
        (
            TipoActor::Civil,
            [0.75, 0.7, 0.55],
            Entrada {
                velocidad: 1.5,
                ..base
            },
            1.3,
            "",
        ),
        (
            TipoActor::Pandillero,
            [0.85, 0.2, 0.15],
            Entrada {
                velocidad: 6.5,
                ..base
            },
            1.1,
            "",
        ),
        (
            TipoActor::Pandillero,
            [0.15, 0.35, 0.85],
            Entrada {
                apuntando: true,
                ..base
            },
            1.0,
            "disparo",
        ),
        (
            TipoActor::Policia,
            [0.1, 0.15, 0.4],
            Entrada {
                apuntando: true,
                fusil: true,
                velocidad: 1.4,
                ..base
            },
            1.2,
            "",
        ),
        (
            TipoActor::Zombie,
            [0.35, 0.3, 0.25],
            Entrada {
                zombie: true,
                velocidad: 1.1,
                ..base
            },
            1.4,
            "",
        ),
        (
            TipoActor::Zombie,
            [0.35, 0.3, 0.25],
            Entrada {
                zombie: true,
                ..base
            },
            1.0,
            "ataque",
        ),
        (
            TipoActor::Civil,
            [0.75, 0.7, 0.55],
            Entrada {
                vivo: false,
                ..base
            },
            0.33,
            "",
        ),
        (
            TipoActor::Pandillero,
            [0.85, 0.2, 0.15],
            Entrada {
                vivo: false,
                ..base
            },
            2.0,
            "",
        ),
    ];
    let mut extra = Vec::new();
    for (i, (tipo, ropa, e, seg, ev)) in casos.into_iter().enumerate() {
        let mut a = Animador::default();
        let dt = 1.0 / 30.0;
        let mut t = 0.0;
        while t < seg {
            if ev == "ataque" && (seg - t - 0.17).abs() < dt * 0.5 {
                a.atacar();
            }
            if ev == "disparo" && (seg - t - 0.05).abs() < dt * 0.5 {
                a.disparar();
            }
            a.actualizar(e, dt);
            t += dt;
        }
        let m = malla_posada(&ESQUELETO, tipo, ropa, &a.pose(e));
        let x = -8.0 + i as f32 * 2.0;
        // Mirando a la cámara en diagonal para ver el perfil.
        let tr = Mat4::from_translation(Vec3::new(x, 0.125, 0.0))
            * Mat4::from_rotation_y(-1.9)
            * a.transformacion_caida();
        extra.push((m, tr));
    }
    let cam = motor_render::Camera::new(Vec3::new(0.0, 1.9, -5.2), 0.0, -0.1);
    let cap = motor_render::capture_extra(&w, &cam, 1600, 700, Default::default(), &extra).unwrap();
    cap.save_png(std::path::Path::new(&salida)).unwrap();
    println!("{salida}");
}
