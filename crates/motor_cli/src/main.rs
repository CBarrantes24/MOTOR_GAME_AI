//! CLI headless del motor. Toda la salida es JSON para que un LLM (o un test)
//! pueda leerla y decidir qué hacer.
//!
//! Comandos:
//!   motor esquema                 JSON Schema del formato de escena
//!   motor ejemplo [ciudad]        Escena de ejemplo (barrio + torre, o ciudad completa)
//!   motor validar <escena.json>   Valida y explica los errores
//!   motor simular <escena.json> [--sin-malla]
//!                                 Construye el mundo, aplica las acciones y
//!                                 devuelve un informe en JSON
//!   motor captura <escena.json> <salida.png> [--camara x,y,z,yaw,pitch]
//!                 [--ancho 1280] [--alto 720] [--con-acciones] [--niebla 220]
//!                                 Dibuja la escena sin ventana y guarda un PNG
//!                                 (posición en metros, ángulos en grados)
//!   motor mapa descargar <carpeta> [--zona sur,oeste,norte,este] [--nombre N]
//!                 [--sin-osm | --osm archivo.osm]
//!                                 Baja una zona real (OpenStreetMap + relieve)
//!                                 y escribe <carpeta>/escena.json lista para
//!                                 usar. Sin --zona: Comuna 13, Medellín, o la
//!                                 zona del archivo si se da --osm (exportado de
//!                                 openstreetmap.org); con --osm solo baja el relieve.

use motor_escena::Escena;
use motor_voxel::estructura::Estructuras;
use motor_voxel::{World, mesh};
use serde::Serialize;
use std::process::ExitCode;
use std::time::Instant;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("esquema") => imprimir(&schemars::schema_for!(Escena)),
        Some("ejemplo") => match args.get(1).map(String::as_str) {
            Some("ciudad") => imprimir(&motor_escena::ejemplo_ciudad()),
            _ => imprimir(&motor_escena::ejemplo()),
        },
        Some("validar") => leer(args.get(1))
            .and_then(|e| imprimir(&serde_json::json!({ "ok": true, "nombre": e.nombre }))),
        Some("simular") => {
            let malla = !args.iter().any(|a| a == "--sin-malla");
            leer(args.get(1)).and_then(|e| imprimir(&simular(&e, malla)))
        }
        Some("captura") => captura(&args),
        Some("rendimiento") => rendimiento(&args),
        Some("derrumbe") => perfil_derrumbe(&args),
        Some("mapa") if args.get(1).map(String::as_str) == Some("descargar") => {
            mapa_descargar(&args[1..])
        }
        _ => Err(AYUDA.to_string()),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            let _ = imprimir(&serde_json::json!({ "ok": false, "error": msg }));
            ExitCode::FAILURE
        }
    }
}

const AYUDA: &str = "uso: motor <esquema | ejemplo [ciudad] | validar <escena.json> | simular <escena.json> [--sin-malla] | captura <escena.json> <salida.png> [--camara x,y,z,yaw,pitch] [--ancho N] [--alto N] [--con-acciones] [--niebla M] | derrumbe <escena.json> [--segundos S] | rendimiento <escena.json> [--cuadros N] [--lod metros|no] [--ancho N] [--alto N] | mapa descargar <carpeta> [--zona sur,oeste,norte,este] [--nombre N] [--sin-osm | --osm archivo.osm]>";

/// Mide cuánto tarda en dibujarse la escena desde el punto de inicio,
/// mirando a los cuatro puntos cardinales.
fn rendimiento(args: &[String]) -> Result<(), String> {
    let escena = leer(args.get(1))?;
    let cuadros: u32 = opcion(args, "--cuadros")
        .unwrap_or("20")
        .parse()
        .map_err(|_| "--cuadros debe ser un número")?;
    let ancho: u32 = opcion(args, "--ancho")
        .unwrap_or("1280")
        .parse()
        .map_err(|_| "--ancho debe ser un número")?;
    let alto: u32 = opcion(args, "--alto")
        .unwrap_or("720")
        .parse()
        .map_err(|_| "--alto debe ser un número")?;
    let t = Instant::now();
    let (mundo, inicio) = escena.construir_con_inicio();
    let construir = ms(t);
    let memoria_mb = (mundo.memory_bytes() as f64 / 1048576.0).round();
    let s = motor_voxel::VOXEL_SIZE;
    let ojo = match inicio {
        Some(p) => glam::Vec3::new(p[0] * s, p[1] * s + 1.6, p[2] * s),
        None => camara_por_defecto(&escena).position,
    };
    let camaras: Vec<motor_render::Camera> = [0.0f32, 90.0, 180.0, 270.0]
        .iter()
        .map(|g| motor_render::Camera::new(ojo, g.to_radians(), -5f32.to_radians()))
        .collect();
    let lod: f32 = match opcion(args, "--lod") {
        Some("no") => f32::INFINITY,
        Some(x) => x.parse().map_err(|_| "--lod espera metros o \"no\"")?,
        None => 384.0 * motor_voxel::VOXEL_SIZE,
    };
    let r = motor_render::benchmark(
        &mundo,
        &camaras,
        ancho,
        alto,
        cuadros,
        motor_render::Atmosphere::default(),
        lod,
    )?;
    let vistas: Vec<_> = r
        .vistas
        .iter()
        .zip(["norte(+z)", "este(+x)", "sur(-z)", "oeste(-x)"])
        .map(|((st, cpu, total), dir)| {
            serde_json::json!({
                "mirando": dir,
                "dibujos": st.draws,
                "triangulos_dibujados": st.triangles,
                "ms_cpu": (cpu * 100.0).round() / 100.0,
                "ms_cuadro": (total * 100.0).round() / 100.0,
                "fps": (1000.0 / total).round(),
            })
        })
        .collect();
    let media = r.vistas.iter().map(|v| v.2).sum::<f64>() / r.vistas.len() as f64;
    imprimir(&serde_json::json!({
        "ok": true,
        "gpu": r.adapter,
        "construir_ms": construir,
        "memoria_voxeles_mb": memoria_mb,
        "chunks_cargados": r.chunks_cargados,
        "triangulos_cargados": r.triangulos_cargados,
        "camara_m": ojo.to_array(),
        "vistas": vistas,
        "fps_medio": (1000.0 / media).round(),
    }))
}

fn mapa_descargar(args: &[String]) -> Result<(), String> {
    let carpeta = args
        .get(1)
        .filter(|a| !a.starts_with("--"))
        .ok_or("falta la carpeta de destino, por ejemplo: motor mapa descargar mapas/comuna13")?;
    let archivo_osm = opcion(args, "--osm");
    let zona = match opcion(args, "--zona") {
        Some(txt) => {
            let v: Vec<f64> = txt
                .split(',')
                .map(|x| x.trim().parse::<f64>())
                .collect::<Result<_, _>>()
                .map_err(|_| "--zona espera sur,oeste,norte,este en grados, por ejemplo 6.2537,-75.6136,6.2577,-75.6082")?;
            if v.len() != 4 {
                return Err("--zona espera 4 números: sur,oeste,norte,este".into());
            }
            motor_mapa::Zona {
                sur: v[0],
                oeste: v[1],
                norte: v[2],
                este: v[3],
            }
        }
        None => match archivo_osm {
            // Sin --zona, la zona sale de <bounds> del archivo.
            Some(ruta) => {
                let xml = std::fs::read_to_string(ruta)
                    .map_err(|e| format!("no se pudo leer {ruta}: {e}"))?;
                motor_mapa::leer_osm_xml(&xml)?.1.ok_or(
                    "el archivo .osm no trae <bounds>; indica la zona con --zona sur,oeste,norte,este",
                )?
            }
            None => motor_mapa::COMUNA_13,
        },
    };
    let t = Instant::now();
    let dir = std::path::Path::new(carpeta);
    let resumen = motor_mapa::descargar(
        dir,
        zona,
        match archivo_osm {
            Some(r) => motor_mapa::FuenteOsm::Archivo(std::path::Path::new(r)),
            None if args.iter().any(|a| a == "--sin-osm") => motor_mapa::FuenteOsm::Ninguna,
            None => motor_mapa::FuenteOsm::Overpass,
        },
    )?;
    let mapa = motor_mapa::MapaReal {
        carpeta: carpeta.clone(),
        escala_horizontal: 1.0,
        escala_vertical: 1.0,
    };
    let (ancho, fondo) = mapa.tamano()?;
    let nombre = opcion(args, "--nombre").unwrap_or(if args.iter().any(|a| a == "--zona") {
        "Mapa real"
    } else {
        "Comuna 13, Medellín"
    });
    let escena = serde_json::json!({
        "nombre": nombre,
        "suelo": {
            "ancho": (ancho as f32 * motor_voxel::VOXEL_SIZE).ceil(),
            "fondo": (fondo as f32 * motor_voxel::VOXEL_SIZE).ceil(),
            "tierra": 0
        },
        "elementos": [ { "tipo": "mapa_real", "carpeta": carpeta } ],
        "acciones": []
    });
    let ruta = dir.join("escena.json");
    std::fs::write(
        &ruta,
        serde_json::to_string_pretty(&escena).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    imprimir(&serde_json::json!({
        "ok": true,
        "escena": ruta,
        "resumen": resumen,
        "tamano_voxeles": [ancho, fondo],
        "aviso": (ancho.max(fondo) > 8192).then_some(
            "mapa grande: si falta memoria, pon \"escala_horizontal\": 2 en escena.json"
        ),
        "tiempo_ms": ms(t),
        "atribucion": "Datos © colaboradores de OpenStreetMap (ODbL); relieve: Mapzen Terrain Tiles (AWS Open Data)",
    }))
}

fn opcion<'a>(args: &'a [String], nombre: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == nombre)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// Cámara por defecto: en una esquina del mapa, mirando hacia el centro.
fn camara_por_defecto(e: &Escena) -> motor_render::Camera {
    let centro = glam::Vec3::new(e.suelo.ancho * 0.5, 0.0, e.suelo.fondo * 0.5);
    let pos = glam::Vec3::new(-6.0, 22.0, -6.0);
    let d = centro - pos;
    let yaw = d.x.atan2(d.z);
    let pitch = -(pos.y / glam::Vec2::new(d.x, d.z).length()).atan() * 0.8;
    motor_render::Camera::new(pos, yaw, pitch)
}

fn captura(args: &[String]) -> Result<(), String> {
    let escena = leer(args.get(1))?;
    let salida = args
        .get(2)
        .filter(|a| !a.starts_with("--"))
        .ok_or("falta la ruta del PNG de salida")?;
    let ancho: u32 = opcion(args, "--ancho")
        .unwrap_or("1280")
        .parse()
        .map_err(|_| "--ancho debe ser un número")?;
    let alto: u32 = opcion(args, "--alto")
        .unwrap_or("720")
        .parse()
        .map_err(|_| "--alto debe ser un número")?;
    if !(16..=8192).contains(&ancho) || !(16..=8192).contains(&alto) {
        return Err("--ancho y --alto deben estar entre 16 y 8192".into());
    }
    let camara = match opcion(args, "--camara") {
        Some(txt) => {
            let v: Vec<f32> = txt
                .split(',')
                .map(|x| x.trim().parse::<f32>())
                .collect::<Result<_, _>>()
                .map_err(|_| "--camara espera x,y,z,yaw,pitch (metros y grados), por ejemplo 10,20,-5,45,-20")?;
            if v.len() != 5 {
                return Err("--camara espera 5 números: x,y,z,yaw,pitch".into());
            }
            motor_render::Camera::new(
                glam::Vec3::new(v[0], v[1], v[2]),
                v[3].to_radians(),
                v[4].to_radians(),
            )
        }
        None => camara_por_defecto(&escena),
    };
    let t = Instant::now();
    let mut mundo = escena.construir();
    if args.iter().any(|a| a == "--con-acciones") {
        let mut est = Estructuras::new();
        for a in &escena.acciones {
            let r = est.explotar(&mut mundo, a.to_explosion());
            for d in &r.debris {
                mundo.settle_debris(d);
            }
        }
        derrumbar(&mut est, &mut mundo);
    }
    let mut atm = motor_render::Atmosphere::default();
    if let Some(n) = opcion(args, "--niebla") {
        let fin: f32 = n.parse().map_err(
            |_| "--niebla espera la distancia (m) donde la niebla tapa todo, por ejemplo 1500",
        )?;
        if !(10.0..=1900.0).contains(&fin) {
            return Err("--niebla debe estar entre 10 y 1900 metros".into());
        }
        atm.fog_end = fin;
        atm.fog_start = fin * 0.2;
    }
    let cap = motor_render::capture_with(&mundo, &camara, ancho, alto, atm)?;
    cap.save_png(std::path::Path::new(salida))?;
    imprimir(&serde_json::json!({
        "ok": true,
        "archivo": salida,
        "ancho": ancho,
        "alto": alto,
        "camara": {
            "posicion": camara.position.to_array(),
            "yaw_grados": (camara.yaw.to_degrees() * 10.0).round() / 10.0,
            "pitch_grados": (camara.pitch.to_degrees() * 10.0).round() / 10.0,
        },
        "triangulos": cap.triangles,
        "gpu": cap.adapter,
        "tiempo_ms": ms(t),
    }))
}

fn imprimir<T: Serialize>(v: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(v).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn leer(ruta: Option<&String>) -> Result<Escena, String> {
    let ruta = ruta.ok_or("falta la ruta del archivo de escena")?;
    let txt = std::fs::read_to_string(ruta).map_err(|e| format!("no se pudo leer {ruta}: {e}"))?;
    Escena::from_json(&txt)
}

#[derive(Serialize)]
struct Informe {
    ok: bool,
    nombre: String,
    mundo_inicial: Estado,
    acciones: Vec<ResultadoAccion>,
    /// Lo que pasó después: grietas y derrumbes por falta de apoyo o sobrecarga.
    derrumbe: Derrumbe,
    mundo_final: Estado,
    malla: Option<Malla>,
    /// Tiempos medidos; varían entre máquinas. El resto del informe es determinista.
    tiempos_ms: Tiempos,
}

#[derive(Serialize)]
struct Estado {
    voxeles_solidos: u64,
    chunks: usize,
}

#[derive(Serialize)]
struct ResultadoAccion {
    indice: usize,
    voxeles_destruidos: usize,
    escombros: Vec<Escombro>,
    chunks_a_remallar: usize,
}

#[derive(Serialize)]
struct Escombro {
    voxeles: usize,
    /// Cuánto cayó antes de quedar apoyado (vóxeles).
    caida_voxeles: i32,
    masa_kg: f32,
    centro_de_masa: [f32; 3],
    min: [i32; 3],
    max: [i32; 3],
}

#[derive(Serialize)]
struct Malla {
    triangulos: usize,
    vertices: usize,
}

#[derive(Serialize)]
struct Tiempos {
    construir: f64,
    acciones: Vec<f64>,
    derrumbe: f64,
    mallado: Option<f64>,
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

fn estado(w: &World) -> Estado {
    Estado {
        voxeles_solidos: w.solid_count(),
        chunks: w.chunk_count(),
    }
}

#[derive(Serialize)]
struct Derrumbe {
    /// Tramos (zonas de 3 m) que cedieron.
    colapsos: usize,
    voxeles_polvo: usize,
    escombros: usize,
    voxeles_en_escombros: usize,
    /// Vóxeles de construcción que quedaron en el aire cerca de las acciones
    /// (debería ser 0).
    voxeles_flotando: usize,
    /// Tiempo de juego simulado hasta que la estructura quedó quieta.
    segundos: f32,
}

/// Avanza el modelo estructural hasta que nada más cede (máx. 60 s de juego)
/// y asienta en el suelo lo que cae.
fn derrumbar(est: &mut Estructuras, w: &mut World) -> Derrumbe {
    let dt = 0.1;
    let mut d = Derrumbe {
        colapsos: 0,
        voxeles_polvo: 0,
        escombros: 0,
        voxeles_en_escombros: 0,
        voxeles_flotando: 0,
        segundos: 0.0,
    };
    let antes = est.colapsos;
    while est.activo() && d.segundos < 60.0 {
        let r = est.paso(w, dt);
        d.voxeles_polvo += r.destroyed.len();
        d.escombros += r.debris.len();
        let mut piezas: Vec<_> = r.debris.iter().collect();
        piezas.sort_by_key(|e| e.min.y);
        for e in piezas {
            d.voxeles_en_escombros += e.voxels.len();
            w.settle_debris(e);
        }
        d.segundos += dt;
    }
    d.segundos = (d.segundos * 10.0).round() / 10.0;
    d.colapsos = est.colapsos - antes;
    d
}

fn simular(e: &Escena, con_malla: bool) -> Informe {
    let t = Instant::now();
    let mut w = e.construir();
    let construir = ms(t);
    let mundo_inicial = estado(&w);

    let mut acciones = Vec::new();
    let mut t_acciones = Vec::new();
    let mut est = Estructuras::new();
    for (indice, a) in e.acciones.iter().enumerate() {
        let t = Instant::now();
        let r = est.explotar(&mut w, a.to_explosion());
        let caidas: Vec<i32> = r.debris.iter().map(|d| w.settle_debris(d).0).collect();
        t_acciones.push(ms(t));
        acciones.push(ResultadoAccion {
            indice,
            voxeles_destruidos: r.destroyed.len(),
            escombros: r
                .debris
                .iter()
                .zip(&caidas)
                .map(|(d, caida)| Escombro {
                    caida_voxeles: *caida,
                    voxeles: d.voxels.len(),
                    masa_kg: (d.mass_kg * 10.0).round() / 10.0,
                    centro_de_masa: (d.center_of_mass * 100.0)
                        .round()
                        .to_array()
                        .map(|v| v / 100.0),
                    min: d.min.to_array(),
                    max: d.max.to_array(),
                })
                .collect(),
            chunks_a_remallar: r.dirty_chunks.len(),
        });
    }

    let t = Instant::now();
    let mut derrumbe = derrumbar(&mut est, &mut w);
    let t_derrumbe = ms(t);
    // Revisar que nada quedó en el aire alrededor de las acciones.
    let r = (25.0 / motor_voxel::VOXEL_SIZE) as i32;
    for a in &e.acciones {
        let c = a.to_explosion().center.as_ivec3();
        derrumbe.voxeles_flotando += w.floating_count(
            glam::IVec3::new(c.x - r, (c.y - r).max(0), c.z - r),
            glam::IVec3::new(c.x + r, c.y + r * 2, c.z + r),
        );
    }

    let (malla, mallado) = if con_malla {
        let t = Instant::now();
        let (mut tri, mut ver) = (0, 0);
        for k in w.chunk_keys() {
            let m = mesh::mesh_chunk(&w, k);
            tri += m.triangle_count();
            ver += m.positions.len();
        }
        (
            Some(Malla {
                triangulos: tri,
                vertices: ver,
            }),
            Some(ms(t)),
        )
    } else {
        (None, None)
    };

    Informe {
        ok: true,
        nombre: e.nombre.clone(),
        mundo_inicial,
        acciones,
        derrumbe,
        mundo_final: estado(&w),
        malla,
        tiempos_ms: Tiempos {
            construir,
            acciones: t_acciones,
            derrumbe: t_derrumbe,
            mallado,
        },
    }
}

/// Mide, sin ventana, lo que cuesta en CPU cada cuadro de un derrumbe en el
/// visor: modelo estructural, remallado, colisionadores y escombros con Rapier.
fn perfil_derrumbe(args: &[String]) -> Result<(), String> {
    use motor_fisica::{Escombros, Evento};
    let escena = leer(args.get(1))?;
    let segundos: f32 = opcion(args, "--segundos")
        .map(|s| s.parse().unwrap_or(10.0))
        .unwrap_or(10.0);
    let mut mundo = escena.construir();
    let (_a, device, queue) = motor_render::headless_device()?;
    let mut renderer = motor_render::Renderer::new(device, queue, wgpu_formato());
    renderer.sync_all(&mundo);
    let camara = camara_por_defecto(&escena);
    renderer.stream_with_budget(&mundo, &camara, usize::MAX);
    let mut est = Estructuras::new();
    let mut esc = Escombros::new();
    let mut mallas = std::collections::HashMap::new();

    #[derive(Default, Serialize)]
    struct Parte {
        total_ms: f64,
        max_ms: f64,
    }
    impl Parte {
        fn sumar(&mut self, t: Instant) {
            let v = t.elapsed().as_secs_f64() * 1000.0;
            self.total_ms += v;
            self.max_ms = self.max_ms.max(v);
        }
    }
    #[derive(Default, Serialize)]
    struct Perfil {
        cuadros: u32,
        cuadros_lentos_mas_de_16ms: u32,
        peor_cuadro_ms: f64,
        explosion: Parte,
        estructura: Parte,
        remallado: Parte,
        colisionadores: Parte,
        escombros_nuevos: Parte,
        fisica_escombros: Parte,
        asentar: Parte,
        escombros_vivos_max: usize,
        lod_desfasado: usize,
        /// Tras asentarse todo: vóxeles en el aire cerca de las acciones (debe ser 0).
        voxeles_flotando: usize,
    }
    let mut p = Perfil::default();

    let mut aplicar = |r: motor_voxel::ExplosionResult,
                       centro: Option<glam::Vec3>,
                       mundo: &mut World,
                       renderer: &mut motor_render::Renderer,
                       esc: &mut Escombros,
                       p: &mut Perfil| {
        let t = Instant::now();
        renderer.sync_chunks(mundo, &r.dirty_chunks);
        p.remallado.sumar(t);
        let t = Instant::now();
        esc.mundo_cambio(mundo, &r.dirty_chunks);
        p.colisionadores.sumar(t);
        let t = Instant::now();
        for d in r.debris {
            let malla = mesh::mesh_voxels(&d.voxels, d.min);
            let min = d.min;
            let id = esc.agregar(mundo, d, centro);
            let m = glam::Mat4::from_translation(min.as_vec3() * motor_voxel::VOXEL_SIZE);
            if let Some(g) = renderer.create_mesh(&malla, m) {
                mallas.insert(id, g);
            }
        }
        p.escombros_nuevos.sumar(t);
    };

    let dt = 1.0 / 60.0;
    let n = (segundos / dt) as u32;
    for i in 0..n {
        let cuadro = Instant::now();
        // Una acción cada 10 cuadros (como disparos seguidos), no todas juntas.
        if i % 10 == 0
            && let Some(a) = escena.acciones.get((i / 10) as usize)
        {
            {
                let e = a.to_explosion();
                let c = e.center;
                let t = Instant::now();
                let r = est.explotar(&mut mundo, e);
                p.explosion.sumar(t);
                aplicar(r, Some(c), &mut mundo, &mut renderer, &mut esc, &mut p);
            }
        }
        if est.activo() {
            let t = Instant::now();
            let r = est.paso(&mut mundo, dt);
            p.estructura.sumar(t);
            aplicar(r, None, &mut mundo, &mut renderer, &mut esc, &mut p);
        }
        let t = Instant::now();
        let eventos = esc.paso(&mut mundo, dt);
        p.fisica_escombros.sumar(t);
        let t = Instant::now();
        let mut asentados: Vec<glam::IVec3> = Vec::new();
        for ev in eventos {
            if let Evento::Asentado { chunks, .. } = ev {
                asentados.extend(chunks);
            }
        }
        asentados.sort_by_key(|k| (k.y, k.z, k.x));
        asentados.dedup();
        if !asentados.is_empty() {
            renderer.sync_chunks(&mundo, &asentados);
        }
        p.asentar.sumar(t);
        p.escombros_vivos_max = p.escombros_vivos_max.max(esc.cantidad());
        let ms = cuadro.elapsed().as_secs_f64() * 1000.0;
        p.cuadros += 1;
        p.peor_cuadro_ms = p.peor_cuadro_ms.max(ms);
        if ms > 16.7 {
            p.cuadros_lentos_mas_de_16ms += 1;
        }
    }
    let r = |v: &mut Parte| {
        v.total_ms = (v.total_ms * 10.0).round() / 10.0;
        v.max_ms = (v.max_ms * 10.0).round() / 10.0;
    };
    for v in [
        &mut p.explosion,
        &mut p.estructura,
        &mut p.remallado,
        &mut p.colisionadores,
        &mut p.escombros_nuevos,
        &mut p.fisica_escombros,
        &mut p.asentar,
    ] {
        r(v);
    }
    p.peor_cuadro_ms = (p.peor_cuadro_ms * 10.0).round() / 10.0;
    // Dejar que todo termine de caer y revisar que nada quedó en el aire.
    let mut extra = 0.0;
    while (esc.cantidad() > 0 || est.activo()) && extra < 30.0 {
        if est.activo() {
            let r = est.paso(&mut mundo, dt);
            aplicar(r, None, &mut mundo, &mut renderer, &mut esc, &mut p);
        }
        let mut asentados: Vec<glam::IVec3> = Vec::new();
        for ev in esc.paso(&mut mundo, dt) {
            if let Evento::Asentado { chunks, .. } = ev {
                asentados.extend(chunks);
            }
        }
        asentados.sort_by_key(|k| (k.y, k.z, k.x));
        asentados.dedup();
        renderer.sync_chunks(&mundo, &asentados);
        extra += dt;
    }
    let r = (25.0 / motor_voxel::VOXEL_SIZE) as i32;
    for a in &escena.acciones {
        let c = a.to_explosion().center.as_ivec3();
        p.voxeles_flotando += mundo.floating_count(
            glam::IVec3::new(c.x - r, (c.y - r).max(0), c.z - r),
            glam::IVec3::new(c.x + r, c.y + r * 2, c.z + r),
        );
    }
    p.lod_desfasado = renderer.lod_desfase(&mundo);
    println!(
        "{}",
        serde_json::to_string_pretty(&p).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn wgpu_formato() -> wgpu::TextureFormat {
    wgpu::TextureFormat::Rgba8UnormSrgb
}
