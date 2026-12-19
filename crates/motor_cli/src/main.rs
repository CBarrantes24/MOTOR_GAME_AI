//! CLI headless del motor. Toda la salida es JSON para que un LLM (o un test)
//! pueda leerla y decidir qué hacer.
//!
//! Comandos:
//!   motor esquema                 JSON Schema del formato de escena
//!   motor ejemplo [ciudad]        Escena de ejemplo (barrio + torre, o ciudad completa)
//!   motor validar <escena.json>   Valida y explica los errores
//!   motor simular <escena.json> [--segundos S] [--sin-malla] | guia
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
//!                                 Con --personajes además llena el mapa de gente.
//!   motor personajes <escena.json> [--zombies N] [--pandilleros N] [--civiles N]
//!                 [--policias N] [--radio M]
//!                                 Agrega a la escena dos pandillas enemigas,
//!                                 zombies, civiles y policías repartidos por
//!                                 las calles cerca del punto de inicio.

use motor_escena::Escena;
use motor_juego::{camara_por_defecto, derrumbar, ms};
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
        Some("simular") => simular(&args),
        Some("guia") => {
            println!("{}", motor_script::API_TS);
            Ok(())
        }
        Some("captura") => captura(&args),
        Some("rendimiento") => rendimiento(&args),
        Some("derrumbe") => perfil_derrumbe(&args),
        Some("mapa") if args.get(1).map(String::as_str) == Some("descargar") => {
            mapa_descargar(&args[1..])
        }
        Some("personajes") => personajes(&args),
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

const AYUDA: &str = "uso: motor <esquema | ejemplo [ciudad] | validar <escena.json> | simular <escena.json> [--segundos S] [--sin-malla] | guia | captura <escena.json> <salida.png> [--camara x,y,z,yaw,pitch] [--ancho N] [--alto N] [--con-acciones [--segundos S]] [--niebla M] | derrumbe <escena.json> [--segundos S] | rendimiento <escena.json> [--cuadros N] [--lod metros|no] [--ancho N] [--alto N] | mapa descargar <carpeta> [--zona sur,oeste,norte,este] [--nombre N] [--sin-osm | --osm archivo.osm] [--personajes] | personajes <escena.json> [--zombies N] [--pandilleros N] [--civiles N] [--policias N] [--radio M]>";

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
    let mut escena = escena;
    if args.iter().any(|a| a == "--personajes") {
        poblar(&mut escena, args)?;
    }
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

/// Agrega a una escena (JSON) facciones y grupos de personajes repartidos por
/// las calles alrededor del punto de inicio. Cantidades con --zombies,
/// --pandilleros (por pandilla), --civiles y --policias; zona con --radio.
fn poblar(escena: &mut serde_json::Value, args: &[String]) -> Result<serde_json::Value, String> {
    let num = |nombre: &str, def: u32| -> Result<u32, String> {
        match opcion(args, nombre) {
            Some(t) => t
                .parse::<u32>()
                .map_err(|_| format!("{nombre} espera un número entero")),
            None => Ok(def),
        }
    };
    let zombies = num("--zombies", 40)?;
    let pandilleros = num("--pandilleros", 8)?;
    let civiles = num("--civiles", 25)?;
    let policias = num("--policias", 4)?;
    let radio: f32 = match opcion(args, "--radio") {
        Some(t) => t.parse().map_err(|_| "--radio espera metros")?,
        None => 120.0,
    };
    if zombies + pandilleros * 2 + civiles + policias > 2000 {
        return Err("máximo 2000 personajes en total".into());
    }
    let o = escena
        .as_object_mut()
        .ok_or("la escena no es un objeto JSON")?;
    let facciones = o
        .entry("facciones")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .ok_or("`facciones` debe ser una lista")?;
    for f in [
        serde_json::json!({ "nombre": "los_del_cerro", "hostiles": ["la_oficina"], "color": [0.85, 0.2, 0.15] }),
        serde_json::json!({ "nombre": "la_oficina", "color": [0.15, 0.35, 0.85] }),
    ] {
        if !facciones.iter().any(|x| x["nombre"] == f["nombre"]) {
            facciones.push(f);
        }
    }
    let grupos = [
        ("zombie", None, zombies),
        ("pandillero", Some("los_del_cerro"), pandilleros),
        ("pandillero", Some("la_oficina"), pandilleros),
        ("civil", None, civiles),
        ("policia", None, policias),
    ];
    let actores = o
        .entry("actores")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .ok_or("`actores` debe ser una lista")?;
    let mut agregados = serde_json::Map::new();
    for (tipo, faccion, cantidad) in grupos {
        if cantidad == 0 {
            continue;
        }
        let mut g = serde_json::json!({ "tipo": tipo, "cantidad": cantidad, "radio": radio });
        if let Some(f) = faccion {
            g["faccion"] = f.into();
        }
        actores.push(g);
        let clave = faccion.unwrap_or(tipo).to_string();
        agregados.insert(clave, cantidad.into());
    }
    Ok(serde_json::Value::Object(agregados))
}

/// `motor personajes <escena.json> [...]`: pobla una escena que ya existe.
fn personajes(args: &[String]) -> Result<(), String> {
    let ruta = args
        .get(1)
        .filter(|a| !a.starts_with("--"))
        .ok_or("falta la escena, por ejemplo: motor personajes mapas/mi_zona/escena.json")?;
    let txt = std::fs::read_to_string(ruta).map_err(|e| format!("no se pudo leer {ruta}: {e}"))?;
    let mut v: serde_json::Value =
        serde_json::from_str(&txt).map_err(|e| format!("JSON inválido: {e}"))?;
    let agregados = poblar(&mut v, args)?;
    // Validar antes de escribir.
    let e: Escena = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    let problemas = e.validar();
    if !problemas.is_empty() {
        return Err(problemas.join("; "));
    }
    std::fs::write(
        ruta,
        serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("no se pudo escribir {ruta}: {e}"))?;
    let total: usize = e.actores.iter().map(|g| g.cantidad as usize).sum();
    imprimir(&serde_json::json!({
        "ok": true,
        "escena": ruta,
        "agregados": agregados,
        "personajes_en_la_escena": total,
        "siguiente": format!("./target/release/motor-visor {ruta}"),
    }))
}

fn opcion<'a>(args: &'a [String], nombre: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == nombre)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// Cámara por defecto: en una esquina del mapa, mirando hacia el centro.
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
    let (mundo, mallas) = if args.iter().any(|a| a == "--con-acciones") {
        // Como en el juego: guion, acciones, unos segundos y que caiga todo.
        let base = motor_juego::base_de(std::path::Path::new(args.get(1).unwrap()));
        let mut p = motor_juego::Partida::nueva(escena.clone(), &base)?;
        for a in &escena.acciones {
            let r = p.explotar(a.to_explosion());
            for d in &r.debris {
                p.mundo.settle_debris(d);
            }
        }
        let seg: f32 = opcion(args, "--segundos")
            .map(|s| s.parse().unwrap_or(0.0))
            .unwrap_or(if p.guion.is_some() || !p.actores.lista().is_empty() {
                10.0
            } else {
                0.0
            });
        p.avanzar(seg);
        derrumbar(&mut p.estructuras, &mut p.mundo);
        for e in &p.errores {
            eprintln!("guion: {e}");
        }
        let mallas = p.mallas_actores();
        (p.mundo, mallas)
    } else {
        let (mundo, inicio) = escena.construir_con_inicio();
        let actores = motor_actores::Actores::desde_escena(
            &escena,
            &mundo,
            inicio.map(glam::Vec3::from_array),
        );
        let mallas = motor_juego::mallas_actores(&actores);
        (mundo, mallas)
    };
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
    let cap = motor_render::capture_extra(&mundo, &camara, ancho, alto, atm, &mallas)?;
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

fn simular(args: &[String]) -> Result<(), String> {
    let ruta = args.get(1).ok_or("falta la ruta del archivo de escena")?;
    let ruta = std::path::Path::new(ruta);
    let escena = motor_juego::leer_escena(ruta)?;
    let op = motor_juego::Opciones {
        segundos: opcion(args, "--segundos")
            .map(|s| s.parse::<f32>().map_err(|_| "--segundos espera un número"))
            .transpose()?,
        con_malla: !args.iter().any(|a| a == "--sin-malla"),
    };
    imprimir(&motor_juego::simular(
        &escena,
        &motor_juego::base_de(ruta),
        &op,
    )?)
}

fn leer(ruta: Option<&String>) -> Result<Escena, String> {
    let ruta = ruta.ok_or("falta la ruta del archivo de escena")?;
    let txt = std::fs::read_to_string(ruta).map_err(|e| format!("no se pudo leer {ruta}: {e}"))?;
    Escena::from_json(&txt)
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
