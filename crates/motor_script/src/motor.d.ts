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
  | "escombro" // cascotes asentados: se pisan pero no sostienen construcciones
  | "acera" // andenes y senderos de concreto sobre el terreno (cuenta como suelo)
  | "roca_base"; // indestructible: el ancla de todo

/** Clases de personaje. */
type TipoActor =
  | "zombie" // 80 de salud, muerde (14), deambula a 1,1 m/s y persigue a 3,6 m/s; ve a 22 m y huele a 3 m
  | "pandillero" // 100 de salud, pistola (24 de daño, 30 m), ve a 45 m; huye si queda con menos de 30 %
  | "civil" // 60 de salud, desarmado; huye de zombies, disparos y explosiones
  | "policia"; // 130 de salud, fusil (30 de daño, 60 m), ve a 60 m

/** Quién: el id de un actor o "jugador". */
type Blanco = number | "jugador";

type EstadoActor = "quieto" | "deambula" | "patrulla" | "va" | "investiga" | "persigue" | "ataca" | "huye" | "muerto";

interface Actor {
  id: number;
  tipo: TipoActor;
  faccion: string;
  posicion: { x: number; y: number; z: number }; // pies, en metros
  salud: number;
  estado: EstadoActor;
  objetivo: Blanco | null; // a quién ataca
  arma: "mordida" | "punos" | "pistola" | "fusil";
}

/** Lo que pasó con los personajes desde el cuadro anterior (`motor.eventos()`). */
type Evento =
  | { tipo: "muerte"; id: number; clase: TipoActor; faccion: string; por: Blanco | null; posicion: [number, number, number] }
  | { tipo: "infeccion"; id: number; posicion: [number, number, number] } // un mordido se levantó como zombie
  | { tipo: "jugador_herido"; cantidad: number; salud: number; por: Blanco | null }
  | { tipo: "jugador_muerto"; por: Blanco | null }
  | { tipo: "disparo"; id: number; desde: [number, number, number]; hasta: [number, number, number]; acerto: Blanco | null };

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

  // ---------------------------------------------------------------- personajes
  //
  // Facciones que ya existen: "jugador", "zombies" (hostiles con todos),
  // "civiles", "policia" y "pandilla" (la de los pandilleros sin facción).
  // Cualquier otro nombre crea una facción nueva (neutral con todos hasta que
  // fijes su relación). Si el jugador hiere a alguien de una facción neutral,
  // esa facción se vuelve hostil con él. Las balas que fallan rompen el mundo.
  // Quien muere mordido por un zombie se levanta como zombie a los 6 s.

  /**
   * Crea un personaje y devuelve su id. `p` es [x, z] (aparece en lo más alto
   * de esa columna, por ejemplo un techo) o [x, y, z] (busca piso bajando desde y).
   */
  aparecer(tipo: TipoActor, p: [number, number] | Punto, opciones?: { faccion?: string; salud?: number }): number;

  /** Personajes (vivos, salvo `vivos: false`), con filtros opcionales. `radio` va con `cerca` (20 m por defecto). */
  actores(filtro?: { tipo?: TipoActor; faccion?: string; vivos?: boolean; cerca?: Punto; radio?: number }): Actor[];

  /** Un personaje por id (también muerto, mientras su cuerpo siga), o null. */
  actor(id: number): Actor | null;

  /** Órdenes para cuando no hay enemigos a la vista (si ve uno, pelea o huye). */
  mover(id: number, destino: Punto): boolean; // ir y quedarse ahí
  patrullar(id: number, puntos: Punto[]): boolean; // recorrer en bucle
  quieto(id: number): boolean; // no moverse
  libre(id: number): boolean; // deambular (lo normal)

  /** Que ataque a alguien aunque no sea su enemigo (lo busca). */
  atacar(id: number, objetivo: Blanco): boolean;

  /** Daño directo (o `curar`). El jugador tiene 100 de salud. */
  danar(objetivo: Blanco, cantidad: number): void;
  curar(objetivo: Blanco, cantidad: number): void;

  /** Quita a un personaje del mundo sin matarlo. */
  eliminar(id: number): boolean;

  /** Lee o fija la relación entre dos facciones (en los dos sentidos). */
  relacion(a: string, b: string, nueva?: "aliado" | "neutral" | "hostil"): "aliado" | "neutral" | "hostil";

  /** Un ruido que atrae a zombies y curiosos y espanta a civiles (radio en m, 40 por defecto). */
  ruido(p: Punto, radio?: number): void;

  /** Eventos desde el cuadro anterior (muertes, infecciones, disparos, daño al jugador). */
  eventos(): Evento[];

  /** Salud del jugador (0 a 100), o null si no hay jugador en juego (en `simular` no hay). */
  saludJugador(): number | null;
};
