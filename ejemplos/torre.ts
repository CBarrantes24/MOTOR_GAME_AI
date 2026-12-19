// Juego de ejemplo: construye una torre de ladrillo sobre losas de concreto
// y la vuela a los 3 segundos. Abre `motor guia` para ver toda la API.

const PISOS = 4;
let voladura = false;
let suelo = 0; // altura del suelo bajo la torre (m)

export function alIniciar(): void {
  const y0 = motor.alturaSuelo(10, 10);
  suelo = y0;
  for (let p = 0; p < PISOS; p++) {
    const y = y0 + p * 3;
    motor.caja([7, y, 7], [13, y + 0.25, 13], "concreto"); // losa
    // Cuatro muros de 25 cm con una puerta en el primero.
    motor.caja([7, y + 0.25, 7], [13, y + 3, 7.25], "ladrillo");
    motor.caja([7, y + 0.25, 12.75], [13, y + 3, 13], "ladrillo");
    motor.caja([7, y + 0.25, 7], [7.25, y + 3, 13], "ladrillo");
    motor.caja([12.75, y + 0.25, 7], [13, y + 3, 13], "ladrillo");
  }
  motor.caja([7, y0 + PISOS * 3, 7], [13, y0 + PISOS * 3 + 0.25, 13], "concreto"); // techo
  motor.log(`torre de ${PISOS} pisos lista; suelo a ${y0} m`);
}

export function alActualizar(dt: number): void {
  if (!voladura && motor.tiempo() >= 3) {
    voladura = true;
    const y = suelo;
    // Cargas en las esquinas y en el medio de cada muro de la planta baja.
    let n = 0;
    for (const [x, z] of [[7, 7], [13, 7], [7, 13], [13, 13], [10, 7], [10, 13], [7, 10], [13, 10]]) {
      n += motor.explotar([x, y + 1.2, z], 1.8);
    }
    motor.log(`¡voladura! ${n} vóxeles pulverizados`);
  }
}
