// Asedio: oleadas de zombies cada 15 s desde los bordes del mapa.
// Si la policía sobrevive 75 s, gana; si cae toda, pierde.
let oleada = 0;
let proxima = 3;
let bajas = 0;
let fin = false;
let tanque = false;

function bordeAlAzar(): [number, number] {
  const lado = Math.floor(Math.random() * 4);
  const t = 5 + Math.random() * 70;
  if (lado === 0) return [t, 3];
  if (lado === 1) return [t, 77];
  if (lado === 2) return [3, t];
  return [77, t];
}

export function alIniciar(): void {
  // Barricada de madera delante de la puerta y un tanque de gas (metal).
  const y = motor.alturaSuelo(39, 28);
  motor.caja([36, y, 27], [42, y + 1, 27.5], "madera");
  motor.caja([50, y, 36], [51, y + 2, 37], "metal");
  motor.log("estación lista; suelo en", y);
}

export function alActualizar(dt: number): void {
  if (fin) return;
  const t = motor.tiempo();
  for (const e of motor.eventos()) {
    if (e.tipo === "muerte" && e.clase === "zombie") bajas++;
  }
  if (t >= proxima) {
    oleada++;
    proxima = t + 15;
    const n = 6 + oleada * 4;
    for (let i = 0; i < n; i++) {
      const [x, z] = bordeAlAzar();
      const id = motor.aparecer("zombie", [x, z]);
      motor.mover(id, [39, 0, 37]);
    }
    motor.ruido([39, 1, 37], 80);
    motor.log(`oleada ${oleada}: ${n} zombies`);
  }
  if (!tanque && t >= 30) {
    tanque = true;
    const n = motor.explotar([50.5, motor.alturaSuelo(50.5, 36.5) + 0.5, 36.5], 3, 10);
    motor.log(`¡el tanque de gas explotó! ${n} vóxeles`);
  }
  const policias = motor.actores({ tipo: "policia" }).length;
  if (policias === 0) {
    fin = true;
    motor.log(`DERROTA a los ${t.toFixed(1)} s; zombies abatidos: ${bajas}`);
  } else if (t >= 75) {
    fin = true;
    motor.log(`VICTORIA: ${policias} policías en pie; zombies abatidos: ${bajas}`);
  }
}
