//! Rutas: A* sobre una rejilla de celdas de 50 cm que se lee del mundo de
//! vóxeles al vuelo (no hay malla de navegación que mantener: si una
//! explosión abre un hueco en un muro, la próxima ruta ya pasa por ahí).
//!
//! Cada nodo es una celda (x, z) a una altura de piso concreta, así que se
//! puede subir escaleras y recorrer varios pisos de un edificio. Un personaje
//! cabe si hay 1,8 m libres sobre el piso en el centro de la celda: por una
//! puerta de 1 m siempre pasa al menos una celda.
//!
//! Todo está en vóxeles, como [`motor_fisica::Personaje`].

use glam::{IVec3, Vec3};
use motor_voxel::{VOXEL_SIZE, World};
use rustc_hash::FxHashMap;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Lado de una celda de navegación en vóxeles (~50 cm).
pub fn celda() -> i32 {
    ((0.5 / VOXEL_SIZE).round() as i32).max(1)
}

fn v(m: f32) -> f32 {
    m / VOXEL_SIZE
}

/// Límites de una búsqueda.
#[derive(Clone, Copy, Debug)]
pub struct Limites {
    /// Nodos expandidos como máximo (costo de CPU).
    pub nodos: usize,
    /// Sube caminando (vóxeles).
    pub escalon: i32,
    /// Sube saltando (vóxeles).
    pub salto: i32,
    /// Baja dejándose caer (vóxeles).
    pub caida: i32,
}

impl Default for Limites {
    fn default() -> Self {
        Self {
            nodos: 4000,
            escalon: v(0.5) as i32,
            salto: v(1.05) as i32,
            caida: v(3.0) as i32,
        }
    }
}

/// A* ponderado: la heurística pesa un poco más que el camino recorrido.
/// Las rutas salen apenas más largas que la óptima pero se exploran muchos
/// menos nodos.
const PESO: f32 = 1.4;

/// Clave de nodo: celda x, celda z, altura del piso (vóxel libre sobre el suelo).
type Nodo = (i32, i32, i32);

struct Lector<'a> {
    mundo: &'a World,
    c: i32,
    alto: i32,
    /// Radio libre exigido alrededor del centro de la celda (vóxeles).
    r: i32,
    /// Altura desde la que se exige el radio libre (un escalón).
    pie: i32,
    pisos: FxHashMap<(i32, i32, i32, i32, i32), Option<i32>>,
}

impl Lector<'_> {
    fn centro(&self, cx: i32, cz: i32) -> (i32, i32) {
        (cx * self.c + self.c / 2, cz * self.c + self.c / 2)
    }

    /// ¿Cabe un personaje parado en `(x, y, z)`? La columna del centro debe
    /// estar libre desde los pies; alrededor, desde la altura de un escalón
    /// (así los peldaños de al lado no lo impiden).
    fn libre(&self, x: i32, y: i32, z: i32) -> bool {
        !self
            .mundo
            .any_solid(IVec3::new(x, y, z), IVec3::new(x, y + self.alto - 1, z))
            && !self.mundo.any_solid(
                IVec3::new(x - self.r, y + self.pie, z - self.r),
                IVec3::new(x + self.r, y + self.alto - 1, z + self.r),
            )
    }

    /// Piso caminable en la celda más cercano a `y_ref`, entre `y_ref + arriba`
    /// y `y_ref - abajo`. Prefiere el de arriba (no atraviesa losas).
    fn piso(&mut self, cx: i32, cz: i32, y_ref: i32, arriba: i32, abajo: i32) -> Option<i32> {
        let clave = (cx, cz, y_ref, arriba, abajo);
        if let Some(p) = self.pisos.get(&clave) {
            return *p;
        }
        let (x, z) = self.centro(cx, cz);
        let mut res = None;
        let mut y = y_ref + arriba;
        // Si el punto de arranque está dentro de algo sólido, buscar el
        // primer hueco hacia abajo antes de buscar piso.
        while y >= y_ref - abajo {
            let suelo = self.mundo.get(IVec3::new(x, y - 1, z)).is_solid();
            let aire = !self.mundo.get(IVec3::new(x, y, z)).is_solid();
            if suelo && aire && self.libre(x, y, z) {
                res = Some(y);
                break;
            }
            y -= 1;
        }
        self.pisos.insert(clave, res);
        res
    }
}

const DIRS: [(i32, i32); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
];

/// Busca una ruta de `desde` a `hasta` (pies del personaje, vóxeles).
/// Devuelve los puntos a seguir (sin el de partida), ya suavizados. Si no
/// llega, devuelve la ruta al punto alcanzable más cercano a la meta cuando
/// eso acerca al menos unos metros; si no, `None`.
pub fn ruta(mundo: &World, desde: Vec3, hasta: Vec3, lim: Limites) -> Option<Vec<Vec3>> {
    let c = celda();
    let mut l = Lector {
        mundo,
        c,
        alto: v(1.8).ceil() as i32,
        r: ((v(0.2)).round() as i32).max(0),
        pie: lim.escalon,
        pisos: FxHashMap::default(),
    };
    let cel = |p: Vec3| (p.x.floor() as i32).div_euclid(c);
    let cez = |p: Vec3| (p.z.floor() as i32).div_euclid(c);
    let (sx, sz) = (cel(desde), cez(desde));
    let y0 = desde.y.round() as i32;
    let inicio = l
        .piso(sx, sz, y0, lim.escalon, lim.caida)
        .map(|y| (sx, sz, y))
        .or_else(|| {
            // Parado en el borde de una celda que no cabe (junto a un muro):
            // arrancar desde la vecina más cercana que sí.
            DIRS.iter().find_map(|(dx, dz)| {
                l.piso(sx + dx, sz + dz, y0, lim.escalon, lim.caida)
                    .map(|y| (sx + dx, sz + dz, y))
            })
        })?;
    let (gx, gz) = (cel(hasta), cez(hasta));
    let gy = hasta.y.round() as i32;
    let h = |n: Nodo| -> f32 {
        let dx = (n.0 - gx).abs() as f32;
        let dz = (n.1 - gz).abs() as f32;
        let dy = (n.2 - gy).abs() as f32 / c as f32;
        dx.max(dz) + 0.414 * dx.min(dz) + dy * 0.5
    };
    let es_meta = |n: Nodo| n.0 == gx && n.1 == gz && (n.2 - gy).abs() <= lim.salto;

    let mut abiertos: BinaryHeap<(Reverse<u32>, Nodo)> = BinaryHeap::new();
    let mut g: FxHashMap<Nodo, f32> = FxHashMap::default();
    let mut padre: FxHashMap<Nodo, Nodo> = FxHashMap::default();
    let clave = |f: f32| Reverse((f * 64.0) as u32);
    g.insert(inicio, 0.0);
    abiertos.push((clave(PESO * h(inicio)), inicio));
    let mut mejor = (h(inicio), inicio);
    let mut expandidos = 0;
    let mut llego = None;
    while let Some((_, n)) = abiertos.pop() {
        if es_meta(n) {
            llego = Some(n);
            break;
        }
        expandidos += 1;
        if expandidos > lim.nodos {
            break;
        }
        let gn = g[&n];
        let hn = h(n);
        if hn < mejor.0 {
            mejor = (hn, n);
        }
        let mut ortogonal: [Option<i32>; 4] = [None; 4];
        for (k, (dx, dz)) in DIRS.iter().enumerate() {
            let (x, z) = (n.0 + dx, n.1 + dz);
            let diagonal = k >= 4;
            if diagonal {
                // Sin cortar esquinas: las dos ortogonales deben estar libres
                // y a la misma altura más o menos.
                let a = ortogonal[if *dx > 0 { 0 } else { 1 }];
                let b = ortogonal[if *dz > 0 { 2 } else { 3 }];
                match (a, b) {
                    (Some(ya), Some(yb))
                        if (ya - n.2).abs() <= lim.escalon && (yb - n.2).abs() <= lim.escalon => {}
                    _ => continue,
                }
            }
            let Some(y) = l.piso(x, z, n.2, lim.salto, lim.caida) else {
                continue;
            };
            if !diagonal {
                ortogonal[k] = Some(y);
            }
            let sube = y - n.2;
            // Para subir saltando hace falta lugar sobre la cabeza.
            if sube > lim.escalon {
                let (cx, cz) = l.centro(n.0, n.1);
                if !l.libre(cx, n.2 + sube, cz) {
                    continue;
                }
            }
            let mut costo = if diagonal { 1.414 } else { 1.0 };
            if sube > lim.escalon {
                costo += 2.0;
            } else if sube < -lim.escalon {
                costo += 0.5 + (-sube) as f32 / c as f32 * 0.3;
            }
            let m = (x, z, y);
            let ng = gn + costo;
            if g.get(&m).is_none_or(|&old| ng < old) {
                g.insert(m, ng);
                padre.insert(m, n);
                abiertos.push((clave(ng + PESO * h(m)), m));
            }
        }
    }
    let fin = match llego {
        Some(n) => n,
        None => {
            // Acercarse lo más posible, si vale la pena (2 m o más).
            if h(inicio) - mejor.0 < 4.0 {
                return None;
            }
            mejor.1
        }
    };
    let mut nodos = vec![fin];
    let mut n = fin;
    while let Some(p) = padre.get(&n) {
        nodos.push(*p);
        n = *p;
    }
    nodos.reverse();
    let puntos: Vec<Vec3> = nodos
        .iter()
        .map(|&(x, z, y)| {
            let (px, pz) = l.centro(x, z);
            Vec3::new(px as f32 + 0.5, y as f32, pz as f32 + 0.5)
        })
        .collect();
    let mut puntos = suavizar(&mut l, &puntos, lim);
    if llego.is_some()
        && let Some(u) = puntos.last_mut()
    {
        // El último punto, la meta exacta (no el centro de su celda).
        *u = Vec3::new(hasta.x, u.y, hasta.z);
    }
    if !puntos.is_empty() {
        puntos.remove(0);
    }
    Some(puntos)
}

/// Quita puntos intermedios cuando se puede ir en línea recta (mismo nivel,
/// sin muros en medio): el personaje no camina en zigzag de celda en celda.
fn suavizar(l: &mut Lector, p: &[Vec3], lim: Limites) -> Vec<Vec3> {
    if p.len() <= 2 {
        return p.to_vec();
    }
    let mut out = vec![p[0]];
    let mut i = 0;
    while i < p.len() - 1 {
        let mut j = (i + 1).min(p.len() - 1);
        // Probar saltos largos primero, hasta 12 puntos adelante.
        let mut k = (i + 12).min(p.len() - 1);
        while k > i + 1 {
            if recta(l, p[i], p[k], lim) {
                j = k;
                break;
            }
            k -= 1;
        }
        out.push(p[j]);
        i = j;
    }
    out
}

/// ¿Se puede caminar en recta de `a` a `b`? Muestrea cada media celda: debe
/// haber piso a una altura que cambie poco entre muestras.
fn recta(l: &mut Lector, a: Vec3, b: Vec3, lim: Limites) -> bool {
    // Con más margen que la rejilla: el cuerpo mide 0,6 m y no debe rozar
    // las esquinas al cortar camino.
    let r = l.r;
    l.r = (v(0.4).round() as i32).max(r);
    let ok = recta_con(l, a, b, lim);
    l.r = r;
    ok
}

fn recta_con(l: &mut Lector, a: Vec3, b: Vec3, lim: Limites) -> bool {
    let d = b - a;
    let largo = (d.x * d.x + d.z * d.z).sqrt();
    let paso = (l.c as f32 * 0.5).max(1.0);
    let n = (largo / paso).ceil() as i32;
    let mut y = a.y.round() as i32;
    for s in 1..=n {
        let t = s as f32 / n as f32;
        let q = a + d * t;
        let (x, z) = (q.x.floor() as i32, q.z.floor() as i32);
        // Columna exacta de la muestra (no el centro de la celda).
        let mut encontrado = None;
        let mut yy = y + lim.escalon;
        while yy >= y - lim.escalon {
            if l.mundo.get(IVec3::new(x, yy - 1, z)).is_solid()
                && !l.mundo.get(IVec3::new(x, yy, z)).is_solid()
                && l.libre(x, yy, z)
            {
                encontrado = Some(yy);
                break;
            }
            yy -= 1;
        }
        match encontrado {
            Some(ny) => y = ny,
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use motor_voxel::Material;

    fn suelo(lado_m: f32) -> World {
        let mut w = World::new();
        let n = v(lado_m) as i32;
        w.fill_box(IVec3::new(0, 0, 0), IVec3::new(n, 0, n), Material::RocaBase);
        w
    }

    #[test]
    fn rodea_un_muro() {
        let mut w = suelo(30.0);
        // Muro de 20 m de largo en x = 15 m, con paso solo por el extremo sur.
        let (x, z0, z1) = (v(15.0) as i32, v(4.0) as i32, v(30.0) as i32);
        w.fill_box(
            IVec3::new(x, 1, z0),
            IVec3::new(x + 1, v(3.0) as i32, z1),
            Material::Concreto,
        );
        let a = Vec3::new(v(5.0), 1.0, v(20.0));
        let b = Vec3::new(v(25.0), 1.0, v(20.0));
        let r = ruta(&w, a, b, Limites::default()).expect("hay ruta");
        let fin = *r.last().unwrap();
        assert!((fin - b).length() < v(1.0), "llega: {fin}");
        // Pasa por el sur del muro (z < 4 m).
        assert!(r.iter().any(|p| p.z < v(4.5)), "rodea: {r:?}");
    }

    #[test]
    fn entra_por_la_puerta_y_sube_la_escalera() {
        let mut w = suelo(30.0);
        let m = |x: f32| v(x) as i32;
        // Casa de 10×10 m con muros de 25 cm y una puerta de 1 m al oeste.
        let (x0, z0, x1, z1, h) = (m(10.0), m(10.0), m(20.0), m(20.0), m(6.0));
        let g = m(0.25);
        w.fill_box(
            IVec3::new(x0, 1, z0),
            IVec3::new(x1, h, z0 + g),
            Material::Ladrillo,
        );
        w.fill_box(
            IVec3::new(x0, 1, z1 - g),
            IVec3::new(x1, h, z1),
            Material::Ladrillo,
        );
        w.fill_box(
            IVec3::new(x1 - g, 1, z0),
            IVec3::new(x1, h, z1),
            Material::Ladrillo,
        );
        w.fill_box(
            IVec3::new(x0, 1, z0),
            IVec3::new(x0 + g, h, z1),
            Material::Ladrillo,
        );
        w.fill_box(
            IVec3::new(x0, 1, m(14.5)),
            IVec3::new(x0 + g, m(2.1), m(15.5)),
            Material::Aire,
        );
        // Losa del segundo piso a 3 m, con un hueco para la escalera.
        w.fill_box(
            IVec3::new(x0, m(3.0), z0),
            IVec3::new(x1, m(3.0) + g, z1),
            Material::Concreto,
        );
        w.fill_box(
            IVec3::new(m(16.0), m(3.0), m(11.0)),
            IVec3::new(m(17.0), m(3.0) + g, m(17.0)),
            Material::Aire,
        );
        // Escalera de peldaños de 25 cm × 0,5 m subiendo hacia +z.
        for k in 0..12 {
            let zz = m(11.0) + k * m(0.5);
            let yy = 1 + (k + 1) * m(0.25);
            w.fill_box(
                IVec3::new(m(16.0), 1, zz),
                IVec3::new(m(17.0), yy, zz + m(0.5)),
                Material::Concreto,
            );
        }
        let a = Vec3::new(v(3.0), 1.0, v(15.0));
        let arriba = Vec3::new(v(12.0), (m(3.0) + g + 1) as f32, v(12.0));
        let r = ruta(
            &w,
            a,
            arriba,
            Limites {
                nodos: 20000,
                ..Default::default()
            },
        )
        .expect("hay ruta");
        let fin = *r.last().unwrap();
        assert!(
            (fin - arriba).length() < v(1.0),
            "llega arriba: {fin} ruta {r:?}"
        );
    }

    #[test]
    fn edificio_generado_se_recorre_hasta_el_ultimo_piso() {
        let e: motor_escena::Escena = serde_json::from_str(
            r#"{ "nombre": "t", "suelo": { "ancho": 30, "fondo": 30 },
                 "elementos": [ { "tipo": "edificio", "origen": [8, 0.75, 8], "ancho": 8, "fondo": 7, "pisos": 3 } ] }"#,
        )
        .unwrap();
        let w = e.construir();
        let suelo = crate::piso(&w, v(4.0), v(4.0), v(10.0));
        let a = Vec3::new(v(4.0), suelo, v(4.0));
        // Centro del tercer piso: buscar su superficie bajando desde el techo.
        let (x, z) = (v(12.0), v(11.0));
        let techo = crate::piso(&w, x, z, v(30.0));
        let arriba = crate::piso(&w, x, z, techo - v(0.6));
        assert!(arriba > suelo + v(5.0), "hay un tercer piso: {arriba}");
        let meta = Vec3::new(x, arriba, z);
        let r = ruta(
            &w,
            a,
            meta,
            Limites {
                nodos: 30000,
                ..Default::default()
            },
        )
        .expect("hay ruta");
        let fin = *r.last().unwrap();
        assert!(
            (fin - meta).length() < v(1.0),
            "llega al tercer piso: {fin}, meta {meta}"
        );
    }

    #[test]
    fn sin_salida_devuelve_none() {
        let mut w = suelo(20.0);
        let m = |x: f32| v(x) as i32;
        // Caja cerrada.
        w.fill_box(
            IVec3::new(m(8.0), 1, m(8.0)),
            IVec3::new(m(12.0), m(4.0), m(12.0)),
            Material::Concreto,
        );
        w.fill_box(
            IVec3::new(m(8.5), 1, m(8.5)),
            IVec3::new(m(11.5), m(3.5), m(11.5)),
            Material::Aire,
        );
        let a = Vec3::new(v(2.0), 1.0, v(2.0));
        let b = Vec3::new(v(10.0), 1.0, v(10.0));
        let r = ruta(
            &w,
            a,
            b,
            Limites {
                nodos: 5000,
                ..Default::default()
            },
        );
        // O no hay ruta, o solo se acerca hasta el muro.
        if let Some(r) = r {
            let fin = *r.last().unwrap();
            assert!((fin - b).length() > v(1.5));
        }
    }
}
