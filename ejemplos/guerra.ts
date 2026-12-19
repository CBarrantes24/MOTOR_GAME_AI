// Guerra de combos: los del cerro y la oficina se buscan en el centro del barrio.
// A los 15 s, el ruido de los tiros atrae una horda de zombies desde la esquina.
// Cada muerte se anota; quien muere mordido se levanta como zombie.

let horda = false;
const muertes: Record<string, number> = {};

export function alIniciar() {
  // Las dos pandillas van a pelear al centro.
  for (const a of motor.actores({ faccion: "la_oficina" })) motor.mover(a.id, [50, 0, 42]);
  motor.log("barrio listo:", motor.actores().length, "personajes");
}

export function alActualizar(dt: number) {
  for (const e of motor.eventos()) {
    if (e.tipo === "muerte") muertes[e.faccion] = (muertes[e.faccion] ?? 0) + 1;
    if (e.tipo === "infeccion") motor.log(`#${e.id} se levantó como zombie`);
  }
  if (!horda && motor.tiempo() > 15) {
    horda = true;
    for (let i = 0; i < 12; i++) motor.aparecer("zombie", [62 + (i % 4) * 1.5, 8 + Math.floor(i / 4) * 1.5]);
    motor.ruido([46, 1, 42], 90); // el tiroteo se oye en todo el barrio
    motor.log("¡llegan los zombies!");
  }
  if (Math.floor(motor.tiempo()) % 10 === 0 && Math.floor(motor.tiempo() - dt) % 10 !== 0) {
    const vivos: Record<string, number> = {};
    for (const a of motor.actores()) vivos[a.faccion] = (vivos[a.faccion] ?? 0) + 1;
    motor.log(`t=${Math.round(motor.tiempo())} s vivos:`, vivos, "muertes:", muertes);
  }
}
