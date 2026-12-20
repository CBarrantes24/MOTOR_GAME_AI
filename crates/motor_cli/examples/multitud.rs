//! Mide cuánto cuesta la IA de muchos personajes, con el jugador en medio.
//! uso: cargo run --release --example multitud -- escena.json [segundos]
use std::path::Path;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let ruta = Path::new(&a[1]);
    let seg: f32 = a.get(2).map(|s| s.parse().unwrap()).unwrap_or(10.0);
    let e = motor_juego::leer_escena(ruta).unwrap();
    let mut p = motor_juego::Partida::nueva(e, &motor_juego::base_de(ruta)).unwrap();
    let n = p.actores.lista().len();
    // Jugador en el centro de la multitud.
    let c = p
        .actores
        .lista()
        .iter()
        .map(|x| x.cuerpo.posicion)
        .sum::<glam::Vec3>()
        / n.max(1) as f32;
    let j = p
        .actores
        .lista()
        .iter()
        .min_by(|x, y| {
            x.cuerpo
                .posicion
                .distance(c)
                .total_cmp(&y.cuerpo.posicion.distance(c))
        })
        .unwrap()
        .cuerpo
        .posicion;
    p.actores.fijar_jugador(j, false);
    let vm = 1.0 / motor_voxel::VOXEL_SIZE;
    let cerca = p
        .actores
        .lista()
        .iter()
        .filter(|x| x.cuerpo.posicion.distance(j) < 60.0 * vm)
        .count();
    let medio = p
        .actores
        .lista()
        .iter()
        .filter(|x| x.cuerpo.posicion.distance(j) < 150.0 * vm)
        .count();
    println!("a <60 m: {cerca}, a <150 m: {medio}");
    let dt = 1.0 / 60.0;
    let cuadros = (seg / dt) as usize;
    let mut peor = 0.0f64;
    let mut total = 0.0f64;
    let mut lentos = 0;
    for k in 0..cuadros {
        let t = Instant::now();
        let mut est = motor_voxel::estructura::Estructuras::new();
        let _ = p.actores.paso(&mut p.mundo, &mut est, dt);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        total += ms;
        if k > 30 {
            peor = peor.max(ms);
            if ms > 8.0 {
                lentos += 1;
            }
        }
    }
    println!("{}", serde_json::to_string(&p.actores.resumen()).unwrap());
    println!(
        "{n} personajes, {} vivos: {:.2} ms por cuadro de media, peor {:.1} ms, {lentos} cuadros de más de 8 ms",
        p.actores.vivos(),
        total / cuadros as f64,
        peor
    );
}
