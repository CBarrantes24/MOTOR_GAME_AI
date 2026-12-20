//! Mallado suave (*surface nets*) sobre los mismos vóxeles.
//!
//! Los datos no cambian: la física, la destrucción y la estructura siguen
//! trabajando con la cuadrícula de vóxeles. Solo cambia cómo se dibuja: en
//! vez de caras de cubo, una superficie continua que pasa entre los vóxeles
//! sólidos y el aire, con normales suaves.
//!
//! La superficie se puede calcular a una resolución más gruesa que la de los
//! vóxeles (`paso`): con paso 4 y vóxeles de 12,5 cm, una celda de la malla
//! mide 50 cm y su densidad es la fracción de sólido de los 4³ vóxeles que
//! cubre. Así un cerro o un montón de escombro sale redondo y con pocos
//! triángulos, y los agujeros de más de medio metro se siguen viendo.
//!
//! Modos (variable de entorno `MOTOR_MALLA`, ver [`Modo`]):
//! - `cubos`: todo con caras de cubo (por defecto).
//! - `mixto`: terreno, calles, vegetación y escombro suaves; construcciones en cubos.
//! - `suave`: todo suave (menos el vidrio).

use crate::mesh::ChunkMesh;
use crate::{CHUNK_SIZE, Material, VOXEL_SIZE, World};
use glam::{IVec3, Vec3};
use std::sync::OnceLock;

/// Cómo se dibujan los vóxeles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modo {
    Cubos,
    Mixto,
    Suave,
}

impl Modo {
    /// Lee un modo escrito por el usuario: `cubos`, `mixto` o `suave`
    /// (sin importar mayúsculas).
    pub fn leer(texto: &str) -> Result<Modo, String> {
        match texto.trim().to_lowercase().as_str() {
            "cubos" | "cubo" => Ok(Modo::Cubos),
            "mixto" => Ok(Modo::Mixto),
            "suave" => Ok(Modo::Suave),
            otro => Err(format!(
                "modo de malla desconocido: \"{otro}\" (usa cubos, mixto o suave)"
            )),
        }
    }

    pub fn nombre(self) -> &'static str {
        match self {
            Modo::Cubos => "cubos",
            Modo::Mixto => "mixto",
            Modo::Suave => "suave",
        }
    }
}

static CONFIG: OnceLock<(Modo, i32)> = OnceLock::new();

fn paso_por_defecto() -> i32 {
    if VOXEL_SIZE < 0.2 { 4 } else { 2 }
}

fn leer_paso(texto: &str) -> Result<i32, String> {
    texto
        .trim()
        .parse::<i32>()
        .ok()
        .filter(|p| [1, 2, 4, 8].contains(p))
        .ok_or_else(|| format!("paso de malla inválido: \"{texto}\" (usa 1, 2, 4 u 8)"))
}

/// Fija el modo y el paso antes de mallar nada (por ejemplo desde
/// `--malla` del visor). Gana sobre las variables de entorno. Devuelve error
/// si ya se malló algo con otra configuración.
pub fn fijar(modo: Modo, paso: Option<i32>) -> Result<(), String> {
    let c = (modo, paso.unwrap_or_else(paso_por_defecto));
    CONFIG
        .set(c)
        .or_else(|_| {
            if *CONFIG.get().unwrap() == c {
                Ok(())
            } else {
                Err(())
            }
        })
        .map_err(|_| "la malla ya se configuró".to_string())
}

/// Modo y paso (en vóxeles) elegidos con [`fijar`] o, si no, con las
/// variables de entorno `MOTOR_MALLA` y `MOTOR_MALLA_PASO`.
pub fn config() -> (Modo, i32) {
    *CONFIG.get_or_init(|| {
        let modo = match std::env::var("MOTOR_MALLA") {
            Ok(t) => Modo::leer(&t).unwrap_or_else(|e| {
                eprintln!("{e}; se usa cubos");
                Modo::Cubos
            }),
            Err(_) => Modo::Cubos,
        };
        let paso = match std::env::var("MOTOR_MALLA_PASO") {
            Ok(t) => leer_paso(&t).unwrap_or_else(|e| {
                eprintln!("{e}; se usa {}", paso_por_defecto());
                paso_por_defecto()
            }),
            Err(_) => paso_por_defecto(),
        };
        (modo, paso)
    })
}

/// Lee `--malla <modo>` y `--malla-paso <n>` de una lista de argumentos.
pub fn desde_argumentos(args: &[String]) -> Result<Option<(Modo, Option<i32>)>, String> {
    let valor = |nombre: &str| {
        args.iter()
            .position(|a| a == nombre)
            .map(|i| {
                args.get(i + 1)
                    .cloned()
                    .ok_or(format!("falta el valor de {nombre}"))
            })
            .transpose()
    };
    let modo = valor("--malla")?.map(|t| Modo::leer(&t)).transpose()?;
    let paso = valor("--malla-paso")?.map(|t| leer_paso(&t)).transpose()?;
    Ok(match (modo, paso) {
        (None, None) => None,
        (m, p) => Some((m.unwrap_or(Modo::Cubos), p)),
    })
}

/// ¿Este material se dibuja con la malla suave en el modo dado?
#[inline]
pub fn es_suave(modo: Modo, m: Material) -> bool {
    match modo {
        Modo::Cubos => false,
        Modo::Mixto => matches!(
            m,
            Material::Tierra
                | Material::Vegetacion
                | Material::RocaBase
                | Material::Escombro
                | Material::Asfalto
                | Material::Acera
        ),
        Modo::Suave => m.is_solid() && m != Material::Vidrio,
    }
}

/// Densidad (fracción sólida) y material dominante de cada bloque de
/// `paso`³ vóxeles alrededor de un chunk.
pub struct Muestras {
    /// Índice del primer bloque (en bloques).
    min: IVec3,
    lado: i32,
    paso: i32,
    dens: Vec<f32>,
    mat: Vec<Material>,
    /// Bloques cuyos vóxeles se dibujan como cubos: pedazos sueltos (un
    /// terrón, escombro esparcido) que la superficie suave no representa o
    /// convertiría en picos.
    suelto: Vec<bool>,
}

/// Margen de bloques alrededor del chunk: los que usa la malla (1) más los
/// que hacen falta para decidir qué está suelto (2).
const MARGEN: i32 = 3;

impl Muestras {
    /// Muestras del chunk `key` con bloques de `paso` vóxeles.
    pub fn del_chunk(world: &World, key: IVec3, paso: i32) -> Self {
        let n = CHUNK_SIZE / paso;
        let mut m = Self::new(
            world,
            key * n - IVec3::splat(MARGEN),
            n + 2 * MARGEN + 1,
            paso,
        );
        m.sueltos();
        m
    }

    /// ¿El vóxel `v` (coordenadas del mundo) se dibuja como cubo aunque su
    /// material sea suave?
    #[inline]
    pub fn es_suelto(&self, v: IVec3) -> bool {
        let q = v.div_euclid(IVec3::splat(self.paso));
        self.suelto[self.idx(q)]
    }

    fn vecinos(&self, i: IVec3) -> [IVec3; 6] {
        [
            i + IVec3::X,
            i - IVec3::X,
            i + IVec3::Y,
            i - IVec3::Y,
            i + IVec3::Z,
            i - IVec3::Z,
        ]
    }

    /// Marca los bloques sueltos. Un bloque lleno sin ningún vecino lleno se
    /// vacía para la superficie (saldría un rombo flotante) y se dibuja en
    /// cubos; un bloque casi vacío lejos de la superficie también.
    fn sueltos(&mut self) {
        let crudo = self.dens.clone();
        let l = self.lado;
        for z in 1..l - 1 {
            for y in 1..l - 1 {
                for x in 1..l - 1 {
                    let p = IVec3::new(x, y, z);
                    let q = self.min + p;
                    let i = self.idx(q);
                    if crudo[i] >= UMBRAL
                        && self.vecinos(q).iter().all(|v| crudo[self.idx(*v)] < UMBRAL)
                    {
                        self.dens[i] = 0.0;
                        self.suelto[i] = true;
                    }
                }
            }
        }
        for z in 2..l - 2 {
            for y in 2..l - 2 {
                for x in 2..l - 2 {
                    let p = IVec3::new(x, y, z);
                    let q = self.min + p;
                    let i = self.idx(q);
                    if crudo[i] > 0.0
                        && self.dens[i] < UMBRAL
                        && self
                            .vecinos(q)
                            .iter()
                            .all(|v| self.dens[self.idx(*v)] < UMBRAL)
                    {
                        self.suelto[i] = true;
                    }
                }
            }
        }
    }

    fn new(world: &World, min: IVec3, lado: i32, paso: i32) -> Self {
        let n = (lado * lado * lado) as usize;
        let mut dens = vec![0.0; n];
        let mut mat = vec![Material::Aire; n];
        let total = (paso * paso * paso) as f32;
        let mut cuenta = [0u16; Material::ALL.len()];
        // Materiales a la vista (con aire encima): el pasto de una capa
        // tiene que dar el color aunque debajo haya más tierra.
        let mut vista = [0u16; Material::ALL.len()];
        for z in 0..lado {
            for y in 0..lado {
                for x in 0..lado {
                    let b = (min + IVec3::new(x, y, z)) * paso;
                    cuenta.fill(0);
                    vista.fill(0);
                    let mut solidos = 0;
                    for dz in 0..paso {
                        for dy in 0..paso {
                            for dx in 0..paso {
                                let m = world.get(b + IVec3::new(dx, dy, dz));
                                if m.is_solid() {
                                    solidos += 1;
                                    cuenta[m as usize] += 1;
                                    if !world.get(b + IVec3::new(dx, dy + 1, dz)).is_solid() {
                                        vista[m as usize] += 1;
                                    }
                                }
                            }
                        }
                    }
                    let i = ((z * lado + y) * lado + x) as usize;
                    dens[i] = solidos as f32 / total;
                    if solidos > 0 {
                        let usar = if vista.iter().any(|c| *c > 0) {
                            &vista
                        } else {
                            &cuenta
                        };
                        let (k, _) = usar.iter().enumerate().max_by_key(|(_, c)| **c).unwrap();
                        mat[i] = Material::from_u8(k as u8);
                    }
                }
            }
        }
        Self {
            min,
            lado,
            paso,
            dens,
            mat,
            suelto: vec![false; n],
        }
    }

    #[inline]
    fn idx(&self, q: IVec3) -> usize {
        let l = q - self.min;
        ((l.z * self.lado + l.y) * self.lado + l.x) as usize
    }

    #[inline]
    fn d(&self, q: IVec3) -> f32 {
        self.dens[self.idx(q)]
    }
}

const UMBRAL: f32 = 0.5;

/// Faldas: en cada borde abierto de la superficie (donde termina este chunk,
/// o junto a un rectángulo plano) cuelga una tira hacia dentro del sólido.
/// Tapa las rendijas entre chunks de distinto nivel de detalle y las de las
/// uniones en T, que si no dejan ver el cielo a través del terreno.
fn faldas(mesh: &mut ChunkMesh, inicio: usize, escala: f32, key: IVec3) {
    use rustc_hash::FxHashMap;
    let q = |p: [f32; 3]| p.map(|c| (c * 512.0).round() as i32);
    // Arista → (a, b en el orden del triángulo, veces usada).
    type Arista = ([i32; 3], [i32; 3]);
    let mut aristas: FxHashMap<Arista, (u32, u32, i32)> = FxHashMap::default();
    for t in mesh.indices[inicio..].chunks_exact(3) {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let (pa, pb) = (q(mesh.positions[a as usize]), q(mesh.positions[b as usize]));
            let clave = if pa < pb { (pa, pb) } else { (pb, pa) };
            aristas.entry(clave).or_insert((a, b, 0)).2 += 1;
        }
    }
    let hondo = escala * 0.75;
    // Solo en el borde del chunk: dentro, las rendijas de las uniones en T
    // son de menos de un píxel y no valen los triángulos.
    let lado = CHUNK_SIZE as f32 * VOXEL_SIZE;
    let min = key.as_vec3() * lado;
    let max = min + Vec3::splat(lado);
    let en_borde = |p: Vec3| {
        (p - min).min_element() < escala * 1.01 || (max - p).min_element() < escala * 1.01
    };
    for (_, (a, b, n)) in aristas {
        if n != 1
            || !en_borde(Vec3::from_array(mesh.positions[a as usize]))
            || !en_borde(Vec3::from_array(mesh.positions[b as usize]))
        {
            continue;
        }
        let mut ids = [0u32; 4];
        for (j, (i, bajar)) in [(a, false), (b, false), (b, true), (a, true)]
            .into_iter()
            .enumerate()
        {
            let p = Vec3::from_array(mesh.positions[i as usize]);
            let nrm = Vec3::from_array(mesh.normals[i as usize]);
            let pos = if bajar { p - nrm * hondo } else { p };
            ids[j] = mesh.positions.len() as u32;
            mesh.positions.push(pos.to_array());
            mesh.normals.push(nrm.to_array());
            let c = mesh.colors[i as usize];
            mesh.colors.push(c);
        }
        // El triángulo recorre a → b; la falda b → a → a' → b' queda con la
        // cara hacia fuera del pedazo, que es desde donde se vería la rendija.
        let [v0, v1, v2, v3] = ids;
        mesh.indices.extend_from_slice(&[v1, v0, v3, v1, v3, v2]);
    }
}

/// Agrega a `mesh` la superficie suave del chunk `key` para los materiales
/// que [`es_suave`] acepta. `paso` en vóxeles (debe dividir a 32).
pub fn mallar(
    world: &World,
    key: IVec3,
    modo: Modo,
    paso: i32,
    m: &Muestras,
    mesh: &mut ChunkMesh,
) {
    let n = CHUNK_SIZE / paso;
    let base = key * n;
    let inicio = mesh.indices.len();
    let escala = paso as f32 * VOXEL_SIZE;
    let centro = |q: IVec3| (q.as_vec3() + Vec3::splat(0.5)) * escala;

    // Vértice de cada celda (cubo entre 8 muestras q..q+1) que corta la
    // superficie: se calcula una vez y se sube a la malla al usarlo.
    let lado_c = n + 2;
    let total = (lado_c * lado_c * lado_c) as usize;
    let mut datos: Vec<Option<(Vec3, Vec3, Material)>> = vec![None; total];
    let mut ids = vec![u32::MAX; total];
    let ci = |c: IVec3| {
        let l = c - (base - IVec3::ONE);
        ((l.z * lado_c + l.y) * lado_c + l.x) as usize
    };
    let esquinas: [IVec3; 8] = std::array::from_fn(|i| {
        IVec3::new((i & 1) as i32, ((i >> 1) & 1) as i32, ((i >> 2) & 1) as i32)
    });
    let calcular = |c: IVec3| -> (Vec3, Vec3, Material) {
        let d: [f32; 8] = std::array::from_fn(|k| m.d(c + esquinas[k]));
        // Promedio de los cruces en las 12 aristas.
        let mut suma = Vec3::ZERO;
        let mut cruces = 0;
        for a in 0..8 {
            for eje in 0..3 {
                let b = a | (1 << eje);
                if b == a {
                    continue;
                }
                if (d[a] >= UMBRAL) != (d[b] >= UMBRAL) {
                    let t = ((UMBRAL - d[a]) / (d[b] - d[a])).clamp(0.0, 1.0);
                    suma += esquinas[a].as_vec3().lerp(esquinas[b].as_vec3(), t);
                    cruces += 1;
                }
            }
        }
        let local = if cruces > 0 {
            suma / cruces as f32
        } else {
            Vec3::splat(0.5)
        };
        // Normal: hacia donde baja la densidad (del sólido al aire).
        let mut g = Vec3::ZERO;
        for (k, e) in esquinas.iter().enumerate() {
            let s = e.as_vec3() * 2.0 - Vec3::ONE;
            g += s * d[k];
        }
        let normal = (-g).try_normalize().unwrap_or(Vec3::Y);
        // Color: el de la muestra sólida más cercana a la superficie (la
        // menos llena de las que pasan el umbral): así se ve el pasto y no la
        // tierra de abajo.
        let mut mejor = 0;
        for k in 1..8 {
            let (a, b) = (d[k] >= UMBRAL, d[mejor] >= UMBRAL);
            if (a && !b) || (a && b && d[k] < d[mejor]) || (!a && !b && d[k] > d[mejor]) {
                mejor = k;
            }
        }
        let pos = centro(c) + local * escala;
        // Mejor aún: el material que se ve en la superficie. Bajar desde el
        // vértice contra la normal hasta dar con sólido y subir por esa
        // columna hasta su tope (en una ladera en escalones el tope es pasto
        // aunque el costado del escalón sea tierra).
        let superficie = |desde: Vec3| -> Option<Material> {
            let mut v = desde + normal;
            for _ in 0..paso * 3 {
                let mut x = v.floor().as_ivec3();
                // Solo materiales suaves: el pie de un muro de ladrillo no
                // debe pintar el pasto de al lado.
                if es_suave(modo, world.get(x)) {
                    for _ in 0..paso * 2 {
                        if !es_suave(modo, world.get(x + IVec3::Y)) {
                            break;
                        }
                        x += IVec3::Y;
                    }
                    return Some(world.get(x));
                }
                v -= normal;
            }
            None
        };
        let v = pos / VOXEL_SIZE;
        let p = paso as f32;
        let mat = superficie(v)
            .or_else(|| {
                // Junto a un muro: mirar al lado.
                [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z]
                    .iter()
                    .find_map(|d| superficie(v + *d * p))
            })
            .or(Some(m.mat[m.idx(c + esquinas[mejor])]).filter(|m| es_suave(modo, *m)))
            .unwrap_or(Material::Tierra);
        (pos, normal, mat)
    };
    let mut dato = |c: IVec3| {
        let i = ci(c);
        *datos[i].get_or_insert_with(|| calcular(c))
    };

    // Cuadriláteros planos horizontales: se juntan después en rectángulos
    // (como el mallado greedy de los cubos) para no gastar triángulos en el
    // piso plano. Clave: (altura de la muestra, hacia arriba, material).
    let mut planos: rustc_hash::FxHashMap<(u32, bool, u8), Vec<(i32, i32)>> = Default::default();
    let mut quads: Vec<([usize; 4], [IVec3; 4], Vec3)> = Vec::new();

    // Cada arista entre dos muestras con distinto lado de la superficie da un
    // cuadrilátero entre las 4 celdas que la comparten.
    // Las aristas son del chunk de su muestra de abajo; si el chunk vecino
    // de abajo no existe (aire o borde del mapa), este chunk dibuja también
    // las aristas que cruzan ese borde.
    let sin_vecino: [bool; 3] = std::array::from_fn(|eje| {
        let mut k = key;
        k[eje] -= 1;
        world.chunk(k).is_none()
    });
    let desde = IVec3::new(
        -(sin_vecino[0] as i32),
        -(sin_vecino[1] as i32),
        -(sin_vecino[2] as i32),
    );
    for z in desde.z..n {
        for y in desde.y..n {
            for x in desde.x..n {
                let q = base + IVec3::new(x, y, z);
                let d0 = m.d(q);
                let l = IVec3::new(x, y, z);
                for eje in 0..3 {
                    // Fuera del chunk solo se toman las aristas que cruzan
                    // hacia él por ese eje.
                    if (0..3).any(|o| l[o] < 0 && o != eje) {
                        continue;
                    }
                    let mut e = IVec3::ZERO;
                    e[eje] = 1;
                    let d1 = m.d(q + e);
                    let (s0, s1) = (d0 >= UMBRAL, d1 >= UMBRAL);
                    if s0 == s1 {
                        continue;
                    }
                    let solido = if s0 { q } else { q + e };
                    let mat_solido = m.mat[m.idx(solido)];
                    if !es_suave(modo, mat_solido) {
                        continue;
                    }
                    let (u, v) = ((eje + 1) % 3, (eje + 2) % 3);
                    let mut du = IVec3::ZERO;
                    du[u] = 1;
                    let mut dv = IVec3::ZERO;
                    dv[v] = 1;
                    let celdas = [q - du - dv, q - dv, q, q - du];
                    let vs = celdas.map(&mut dato);
                    if eje == 1
                        && vs.iter().all(|(p, nrm, mat)| {
                            nrm.x == 0.0 && nrm.z == 0.0 && p.y == vs[0].0.y && *mat == vs[0].2
                        })
                    {
                        planos
                            .entry((vs[0].0.y.to_bits(), s0, vs[0].2 as u8))
                            .or_default()
                            .push((q.x, q.z));
                        continue;
                    }
                    let fuera = if s0 { e.as_vec3() } else { -e.as_vec3() };
                    quads.push((celdas.map(ci), celdas, fuera));
                }
            }
        }
    }
    for (idx, celdas, fuera) in quads {
        let mut id = [0u32; 4];
        for k in 0..4 {
            if ids[idx[k]] == u32::MAX {
                let (p, nrm, mat) = dato(celdas[k]);
                ids[idx[k]] = mesh.positions.len() as u32;
                mesh.positions.push(p.to_array());
                mesh.normals.push(nrm.to_array());
                mesh.colors.push(mat.color());
            }
            id[k] = ids[idx[k]];
        }
        // Orientar hacia el aire.
        let p = |i: u32| Vec3::from_array(mesh.positions[i as usize]);
        let nrm = (p(id[1]) - p(id[0])).cross(p(id[2]) - p(id[0]));
        let [a, b, c, d] = if nrm.dot(fuera) >= 0.0 {
            id
        } else {
            [id[3], id[2], id[1], id[0]]
        };
        mesh.indices.extend_from_slice(&[a, b, c, a, c, d]);
    }

    // Juntar los planos en rectángulos.
    for ((y, arriba, mat), celdas) in planos {
        let mat = Material::from_u8(mat);
        let y = f32::from_bits(y);
        let x0 = base.x;
        let z0 = base.z;
        let nn = n as usize;
        let mut mask = vec![false; nn * nn];
        for (x, z) in celdas {
            mask[(z - z0) as usize * nn + (x - x0) as usize] = true;
        }
        for vz in 0..nn {
            let mut ux = 0;
            while ux < nn {
                if !mask[vz * nn + ux] {
                    ux += 1;
                    continue;
                }
                let mut w = 1;
                while ux + w < nn && mask[vz * nn + ux + w] {
                    w += 1;
                }
                let mut h = 1;
                'crecer: while vz + h < nn {
                    for k in 0..w {
                        if !mask[(vz + h) * nn + ux + k] {
                            break 'crecer;
                        }
                    }
                    h += 1;
                }
                for dz in 0..h {
                    for k in 0..w {
                        mask[(vz + dz) * nn + ux + k] = false;
                    }
                }
                // El cuadrilátero de la arista en la muestra q va de q a q+1
                // (en bloques) en x y z.
                let ax = (x0 + ux as i32) as f32 * escala;
                let bx = (x0 + (ux + w) as i32) as f32 * escala;
                let az = (z0 + vz as i32) as f32 * escala;
                let bz = (z0 + (vz + h) as i32) as f32 * escala;
                let normal = if arriba {
                    [0.0, 1.0, 0.0]
                } else {
                    [0.0, -1.0, 0.0]
                };
                let start = mesh.positions.len() as u32;
                for (px, pz) in [(ax, az), (ax, bz), (bx, bz), (bx, az)] {
                    mesh.positions.push([px, y, pz]);
                    mesh.normals.push(normal);
                    mesh.colors.push(mat.color());
                }
                // (ax,az) → (ax,bz) → (bx,bz) gira hacia +y.
                if arriba {
                    mesh.indices.extend_from_slice(&[
                        start,
                        start + 1,
                        start + 2,
                        start,
                        start + 2,
                        start + 3,
                    ]);
                } else {
                    mesh.indices.extend_from_slice(&[
                        start,
                        start + 2,
                        start + 1,
                        start,
                        start + 3,
                        start + 2,
                    ]);
                }
                ux += w;
            }
        }
    }
    faldas(mesh, inicio, escala, key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_cerro_sale_cerrado_y_con_pocos_triangulos() {
        let mut w = World::new();
        // Media esfera de tierra de radio 12 vóxeles.
        for z in -12..=12 {
            for y in 0..=12 {
                for x in -12..=12 {
                    if x * x + y * y + z * z <= 144 {
                        w.set(IVec3::new(x + 16, y + 4, z + 16), Material::Tierra);
                    }
                }
            }
        }
        let mut cubos = ChunkMesh::default();
        let mut s = ChunkMesh::default();
        mallar(
            &w,
            IVec3::ZERO,
            Modo::Mixto,
            2,
            &Muestras::del_chunk(&w, IVec3::ZERO, 2),
            &mut s,
        );
        let c = crate::mesh::mesh_chunk_con(&w, IVec3::ZERO, Modo::Cubos, 1);
        cubos.indices = c.indices;
        assert!(s.triangle_count() > 50, "{}", s.triangle_count());
        assert!(s.triangle_count() < cubos.indices.len() / 3);
        // Las normales de arriba apuntan hacia arriba.
        let top = s
            .positions
            .iter()
            .zip(&s.normals)
            .max_by(|a, b| a.0[1].total_cmp(&b.0[1]))
            .unwrap();
        assert!(top.1[1] > 0.8, "{:?}", top.1);
    }

    #[test]
    fn las_construcciones_no_se_suavizan_en_mixto() {
        let mut w = World::new();
        w.fill_box(
            IVec3::new(4, 4, 4),
            IVec3::new(10, 10, 10),
            Material::Ladrillo,
        );
        let mut s = ChunkMesh::default();
        mallar(
            &w,
            IVec3::ZERO,
            Modo::Mixto,
            2,
            &Muestras::del_chunk(&w, IVec3::ZERO, 2),
            &mut s,
        );
        assert_eq!(s.triangle_count(), 0);
        mallar(
            &w,
            IVec3::ZERO,
            Modo::Suave,
            2,
            &Muestras::del_chunk(&w, IVec3::ZERO, 2),
            &mut s,
        );
        assert!(s.triangle_count() > 0);
    }
}

#[cfg(test)]
mod estanca {
    use super::*;
    use rustc_hash::FxHashMap;

    /// Aristas abiertas (usadas por un solo triángulo) de la malla unida de
    /// varios chunks, sin contar las del borde de la zona.
    pub fn aristas_abiertas(w: &World, keys: &[IVec3], modo: Modo, paso: i32) -> Vec<(Vec3, Vec3)> {
        let mut aristas: FxHashMap<([i32; 3], [i32; 3]), i32> = FxHashMap::default();
        let q = |p: [f32; 3]| p.map(|c| (c * 1000.0).round() as i32);
        for &k in keys {
            let m = crate::mesh::mesh_chunk_con(w, k, modo, paso);
            for t in m.indices.chunks_exact(3) {
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let (pa, pb) = (q(m.positions[a as usize]), q(m.positions[b as usize]));
                    let clave = if pa < pb { (pa, pb) } else { (pb, pa) };
                    *aristas.entry(clave).or_default() += 1;
                }
            }
        }
        aristas
            .into_iter()
            .filter(|(_, n)| *n == 1)
            .map(|((a, b), _)| {
                let f = |p: [i32; 3]| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32) / 1000.0;
                (f(a), f(b))
            })
            .collect()
    }

    #[test]
    fn terreno_escalonado_entre_chunks_queda_cerrado() {
        let mut w = World::new();
        // Ladera en escalones de 1 vóxel sobre 3x3 chunks, con pasto encima.
        let n = CHUNK_SIZE * 3;
        for z in 0..n {
            for x in 0..n {
                let h = 20 + (x + z * 2) / 7;
                for y in 0..h {
                    w.set(IVec3::new(x, y, z), Material::Tierra);
                }
                w.set(IVec3::new(x, h, z), Material::Vegetacion);
            }
        }
        let keys: Vec<IVec3> = w.chunk_keys();
        let abiertas = aristas_abiertas(&w, &keys, Modo::Mixto, 4);
        // Solo valen aristas abiertas en el borde exterior de la zona.
        let lado = n as f32 * VOXEL_SIZE;
        let dentro: Vec<_> = abiertas
            .iter()
            .filter(|(a, b)| {
                let ok = |p: &Vec3| p.x > 0.6 && p.z > 0.6 && p.x < lado - 0.6 && p.z < lado - 0.6;
                ok(a) && ok(b)
            })
            .collect();
        assert!(
            dentro.is_empty(),
            "{} aristas abiertas, p. ej. {:?}",
            dentro.len(),
            &dentro[..dentro.len().min(6)]
        );
    }
}
