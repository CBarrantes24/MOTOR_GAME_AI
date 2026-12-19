//! Tamaño del vóxel elegido al compilar con la variable de entorno
//! `MOTOR_VOXEL_CM` (25, 12.5 o 6.25; por defecto 12.5).

fn main() {
    println!("cargo:rerun-if-env-changed=MOTOR_VOXEL_CM");
    let cm = std::env::var("MOTOR_VOXEL_CM").unwrap_or_else(|_| "12.5".into());
    let metros = match cm.trim() {
        "25" => 0.25,
        "12.5" | "12,5" => 0.125,
        "6.25" | "6,25" => 0.0625,
        otro => panic!("MOTOR_VOXEL_CM={otro} no se admite: usa 25, 12.5 o 6.25"),
    };
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("tamano_voxel.rs");
    std::fs::write(
        out,
        format!("/// Tamaño de un vóxel en metros (se elige al compilar con `MOTOR_VOXEL_CM`).\npub const VOXEL_SIZE: f32 = {metros:?};\n"),
    )
    .unwrap();
}
