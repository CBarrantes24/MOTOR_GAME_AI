use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Material de un vóxel. Se guarda en un byte.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Material {
    /// Vacío.
    #[default]
    Aire = 0,
    /// Base indestructible del mapa. Todo lo que no esté conectado a ella se cae.
    RocaBase = 1,
    Tierra = 2,
    Concreto = 3,
    Ladrillo = 4,
    Madera = 5,
    Vidrio = 6,
    Metal = 7,
    /// Calles y avenidas.
    Asfalto = 8,
    /// Árboles, matorrales y zonas verdes de los cerros.
    Vegetacion = 9,
    /// Escombro asentado: lo que cayó y quedó apilado. Pesa y se puede pisar,
    /// pero no sostiene construcciones (un edificio no se apoya en su
    /// propio montón de ruinas).
    Escombro = 10,
    /// Andenes, senderos y escaleras públicas: concreto vaciado sobre el
    /// terreno. Cuenta como suelo (no como construcción).
    Acera = 11,
}

impl Material {
    pub const ALL: [Material; 12] = [
        Material::Aire,
        Material::RocaBase,
        Material::Tierra,
        Material::Concreto,
        Material::Ladrillo,
        Material::Madera,
        Material::Vidrio,
        Material::Metal,
        Material::Asfalto,
        Material::Vegetacion,
        Material::Escombro,
        Material::Acera,
    ];

    #[inline]
    pub fn from_u8(v: u8) -> Material {
        Self::ALL.get(v as usize).copied().unwrap_or(Material::Aire)
    }

    #[inline]
    pub fn is_solid(self) -> bool {
        self != Material::Aire
    }

    /// Ancla estructural: lo conectado a un ancla no se cae.
    /// En qué se convierte al asentarse como escombro.
    pub fn como_escombro(self) -> Material {
        match self {
            Material::Aire | Material::RocaBase | Material::Tierra | Material::Vegetacion => self,
            _ => Material::Escombro,
        }
    }

    /// ¿Puede sostener una construcción apoyada encima? Todo lo sólido menos
    /// el escombro suelto.
    #[inline]
    pub fn sostiene(self) -> bool {
        self.is_solid() && self != Material::Escombro
    }

    /// ¿Es parte de una construcción (ni terreno, ni escombro, ni aire)?
    #[inline]
    pub fn es_construccion(self) -> bool {
        self.is_solid() && !self.is_ground() && self != Material::Escombro
    }

    #[inline]
    pub fn is_anchor(self) -> bool {
        self == Material::RocaBase
    }

    /// Potencia mínima que hace falta para romperlo (0 = aire, 255 = indestructible).
    pub fn hardness(self) -> u8 {
        match self {
            Material::Aire => 0,
            Material::Vidrio | Material::Vegetacion => 1,
            Material::Madera => 2,
            Material::Tierra => 3,
            Material::Ladrillo => 4,
            Material::Asfalto => 5,
            Material::Concreto => 6,
            Material::Metal => 9,
            Material::RocaBase => 255,
            Material::Escombro => 2,
            Material::Acera => 6,
        }
    }

    /// ¿Es parte del terreno (no de una construcción)? El terreno sostiene
    /// pero no se analiza como estructura.
    pub fn is_ground(self) -> bool {
        matches!(
            self,
            Material::RocaBase
                | Material::Tierra
                | Material::Asfalto
                | Material::Vegetacion
                | Material::Acera
        )
    }

    /// Resistencia relativa a compresión de un vóxel que sostiene peso
    /// (concreto = 1).
    pub fn strength(self) -> f32 {
        match self {
            Material::Aire => 0.0,
            Material::Vidrio | Material::Vegetacion => 0.05,
            Material::Madera => 0.4,
            Material::Tierra => 0.3,
            Material::Ladrillo => 0.6,
            Material::Asfalto => 0.5,
            Material::Concreto => 1.0,
            Material::Metal => 2.5,
            Material::RocaBase => 10.0,
            Material::Escombro => 0.1,
            Material::Acera => 1.0,
        }
    }

    /// Resistencia a compresión efectiva (MPa) de un elemento portante de
    /// este material, ya rebajada por esbeltez y calidad de obra (construcción
    /// informal): lo que de verdad aguanta un muro o una columna.
    pub fn compressive_mpa(self) -> f32 {
        match self {
            Material::Aire => 0.0,
            Material::Vidrio | Material::Vegetacion => 0.2,
            Material::Madera => 4.0,
            Material::Tierra => 0.3,
            Material::Ladrillo => 2.0,
            Material::Asfalto => 1.5,
            Material::Concreto => 15.0,
            Material::Metal => 120.0,
            Material::RocaBase => 100.0,
            Material::Escombro => 0.5,
            Material::Acera => 15.0,
        }
    }

    /// ¿Aguanta colgado (a tracción)? El concreto se asume armado.
    pub fn resiste_traccion(self) -> bool {
        matches!(
            self,
            Material::Madera | Material::Concreto | Material::Metal | Material::Vegetacion
        )
    }

    /// Cuánto puede volar en horizontal sin apoyo debajo (metros): una losa
    /// de concreto aguanta 6 m desde su muro, una de ladrillo 1,5 m.
    pub fn span_m(self) -> f32 {
        match self {
            Material::Aire => 0.0,
            Material::Vidrio => 0.5,
            Material::Tierra => 1.0,
            Material::Ladrillo => 1.5,
            Material::Vegetacion => 1.5,
            Material::Asfalto => 2.0,
            Material::Madera => 3.0,
            Material::Concreto => 6.0,
            Material::Metal => 10.0,
            Material::RocaBase => 100.0,
            Material::Escombro => 0.5,
            Material::Acera => 2.0,
        }
    }

    /// Densidad en kg/m³, para calcular la masa de los escombros.
    pub fn density(self) -> f32 {
        match self {
            Material::Aire => 0.0,
            Material::Madera => 600.0,
            Material::Vegetacion => 400.0,
            Material::Asfalto => 2300.0,
            Material::Tierra => 1500.0,
            Material::Ladrillo => 1900.0,
            Material::Concreto => 2400.0,
            Material::Vidrio => 2500.0,
            Material::RocaBase => 2700.0,
            Material::Metal => 7850.0,
            Material::Escombro => 1600.0,
            Material::Acera => 2300.0,
        }
    }

    /// Color base RGB lineal 0..1.
    pub fn color(self) -> [f32; 3] {
        match self {
            Material::Aire => [0.0, 0.0, 0.0],
            Material::RocaBase => [0.38, 0.35, 0.31],
            Material::Tierra => [0.40, 0.30, 0.20],
            Material::Concreto => [0.62, 0.62, 0.60],
            Material::Ladrillo => [0.62, 0.30, 0.20],
            Material::Madera => [0.55, 0.40, 0.25],
            Material::Vidrio => [0.70, 0.85, 0.95],
            Material::Metal => [0.45, 0.47, 0.50],
            Material::Asfalto => [0.22, 0.22, 0.23],
            Material::Vegetacion => [0.25, 0.45, 0.18],
            Material::Escombro => [0.50, 0.43, 0.37],
            Material::Acera => [0.68, 0.67, 0.64],
        }
    }
}
