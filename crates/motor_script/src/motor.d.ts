// API de guiones del motor (TypeScript).
//
// Un guion es UN archivo .ts (sin import). El motor llama a estas funciones si
// las defines (con o sin `export`):
//
//   export function alIniciar(): void            // una vez, al cargar la escena
//   export function alActualizar(dt: number): void // cada cuadro; dt en segundos
//
// Todo está en METROS. El eje Y es la altura; X hacia el este, Z hacia el sur.
// El mundo está hecho de vóxeles pequeños (12,5 cm por defecto): todo se puede
// destruir, y lo que queda sin apoyo se cae solo (física estructural y
// gravedad de 9,81 m/s²). No hace falta que el guion maneje escombros.
//
// Ejemplo:
//
//   let detonado = false;
//   export function alIniciar() {
//     const y = motor.alturaSuelo(10, 10);
//     motor.caja([8, y, 8], [12, y + 6, 12], "ladrillo"); // una torre
//   }
//   export function alActualizar(dt: number) {
//     if (!detonado && motor.tiempo() > 3) {
//       detonado = true;
//       motor.explotar([8, motor.alturaSuelo(8, 8) + 1, 8], 2);
//       motor.log("¡boom!");
//     }
//   }

/** Punto en metros: [x, y, z] o {x, y, z}. */
type Punto = [number, number, number] | { x: number; y: number; z: number };

/** Materiales. Cada uno tiene su densidad (masa) y su resistencia. */
type Material =
  | "aire" // vacío (para borrar)
  | "concreto" // 2400 kg/m³, 15 MPa, losas de hasta 6 m de vuelo
  | "ladrillo" // 1900 kg/m³, 2 MPa, vuelo 1,5 m
  | "madera" // 600 kg/m³, 4 MPa, vuelo 3 m
  | "metal" // 7850 kg/m³, 120 MPa, vuelo 10 m
  | "vidrio" // 2500 kg/m³, frágil
  | "tierra"
  | "asfalto"
  | "vegetacion"
  | "roca_base"; // indestructible: el ancla de todo

declare const motor: {
  /**
   * Explosión esférica. Pulveriza lo que su potencia puede romper (6 rompe
   * todo menos la roca base), suelta como escombros lo que queda sin apoyo y
   * pone en marcha el daño estructural (grietas, derrumbes en cadena).
   * Devuelve cuántos vóxeles se destruyeron.
   */
  explotar(centro: Punto, radio?: number /* m, por defecto 1,5 */, potencia?: number /* 1..255, por defecto 6 */): number;

  /** Material del vóxel que contiene ese punto. */
  material(p: Punto): Material;

  /** Pone un vóxel (o lo borra con "aire"). */
  poner(p: Punto, material: Material): void;

  /** Llena una caja entre dos esquinas (en metros). Devuelve cuántos vóxeles puso. */
  caja(min: Punto, max: Punto, material: Material): number;

  /** Altura (m) de la primera superficie sólida bajo (x, z), mirando desde arriba. */
  alturaSuelo(x: number, z: number): number;

  /** Segundos de juego desde que empezó la escena. */
  tiempo(): number;

  /** Posición del jugador en metros (sus pies), o null si no hay jugador. */
  jugador(): { x: number; y: number; z: number } | null;

  /** Escribe en el registro (lo ves en la consola del visor y en `simular`). */
  log(...valores: unknown[]): void;
};
