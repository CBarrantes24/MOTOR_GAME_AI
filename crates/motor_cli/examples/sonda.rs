//! Imprime los materiales alrededor de un punto (metros): sonda x y z [radio_m]
use glam::IVec3;
use motor_voxel::VOXEL_SIZE;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let escena: motor_escena::Escena =
        serde_json::from_str(&std::fs::read_to_string(&a[0]).unwrap()).unwrap();
    let w = escena.construir();
    let f = |i: usize| a[i].parse::<f32>().unwrap();
    let c = IVec3::new(
        (f(1) / VOXEL_SIZE) as i32,
        (f(2) / VOXEL_SIZE) as i32,
        (f(3) / VOXEL_SIZE) as i32,
    );
    let r = 8;
    // Corte vertical en x (filas = y de arriba abajo, columnas = z).
    for y in (c.y - r..=c.y + r).rev() {
        let mut s = String::new();
        for z in c.z - 2 * r..=c.z + 2 * r {
            let m = w.get(IVec3::new(c.x, y, z));
            s.push(match format!("{m:?}").as_str() {
                "Aire" => '.',
                "Vegetacion" => 'v',
                "Tierra" => 't',
                "Asfalto" => 'a',
                "Concreto" => 'c',
                "Ladrillo" => 'l',
                "RocaBase" => 'r',
                _ => '?',
            });
        }
        println!("{:6.2} {s}", y as f32 * VOXEL_SIZE);
    }
}
