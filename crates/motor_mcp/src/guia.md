# Cómo hacer juegos con este motor

Motor 3D de vóxeles pequeños (12,5 cm por defecto) donde casi todo se puede
destruir. Tiene física estructural (lo que queda sin apoyo se cae, los muros
sobrecargados se agrietan y ceden) y gravedad de 9,81 m/s². Todas las medidas
son en **metros**; el eje **Y es la altura**.

Un juego es una **escena** (`.json`) y, opcionalmente, un **guion** (`.ts`).

## 1. La escena (JSON)

Describe el mundo inicial. Su esquema completo lo da la herramienta
`esquema_escena`; un ejemplo, `ejemplo_escena`. Lo mínimo:

```json
{
  "nombre": "Mi juego",
  "suelo": { "ancho": 40, "fondo": 40 },
  "elementos": [
    { "tipo": "edificio", "origen": [10, 0.5, 10], "ancho": 6, "fondo": 6, "pisos": 3 }
  ],
  "script": "juego.ts"
}
```

- `suelo`: roca indestructible en y = 0 y tierra encima (`tierra`, 0,5 m por defecto).
- `elementos` (se construyen en orden): `caja` (min, max, material), `edificio`,
  `barrio`, `ciudad` (procedural tipo Medellín), `mapa_real` (carpeta creada con
  `motor mapa descargar`).
- `acciones`: explosiones que se aplican al empezar (útil para probar destrucción).
- `script`: ruta del guion, relativa al archivo de escena.
- `facciones`: pandillas o clanes con sus `hostiles` y `aliados` (y `color` de
  ropa). Ya existen `jugador`, `zombies` (hostiles con todos), `civiles`,
  `policia` y `pandilla`.
- `actores`: grupos de personajes que aparecen al empezar:
  `{"tipo": "zombie" | "pandillero" | "civil" | "policia", "en": [x, z],
  "cantidad": 5, "radio": 3, "faccion": "...", "patrulla": [[x, z], ...]}`.

## Personajes

Cada personaje tiene la física del jugador (gravedad 9,81 m/s², escalones,
puertas) y una IA: ve enemigos si nada sólido tapa la vista, oye disparos y
explosiones, deambula, patrulla, persigue, ataca y huye. Los zombies muerden
y quien muere mordido se levanta como zombie a los 6 s. Los pandilleros
(pistola) y la policía (fusil) disparan; las balas que fallan rompen vidrio,
madera y revoque. Los civiles huyen. Si el jugador hiere a alguien de una
facción neutral, esa facción se vuelve hostil con él.
`simular` informa cuántos quedan vivos por facción, disparos, mordidas y las
muertes; `captura` los dibuja.

Los personajes buscan ruta (A*) cuando persiguen, investigan, patrullan o van
a un punto: rodean muros, entran por las puertas y suben escaleras. Los
`edificio` de la escena y los de `mapa_real` ya traen escalera entre pisos;
si construyes un edificio a mano con `caja`, deja un hueco de puerta de al
menos 1 m de ancho y 2,1 m de alto, y una rampa o escalones de hasta 0,5 m
para que puedan subir. Aguanta multitudes de más de 1000 personajes: los
lejanos al jugador piensan menos veces por segundo.

## 2. El guion (TypeScript)

Un solo archivo `.ts`, sin `import`. El motor llama a estas funciones si existen:

- `alIniciar()`: una vez, después de construir la escena. Úsala para construir
  con código, colocar cosas o preparar el estado.
- `alActualizar(dt)`: cada cuadro (`dt` en segundos). La lógica del juego.

El objeto global `motor` es la API (tipos completos en `api_guion`):
`explotar(p, radio, potencia)`, `material(p)`, `poner(p, material)`,
`caja(min, max, material)`, `alturaSuelo(x, z)`, `tiempo()`, `jugador()`,
`log(...)`, y para personajes `aparecer(tipo, p, {faccion})`, `actores(filtro)`,
`actor(id)`, `mover`, `patrullar`, `quieto`, `libre`, `atacar`, `danar`,
`curar`, `eliminar`, `relacion(a, b, "hostil")`, `ruido(p, radio)`,
`eventos()` (muertes, infecciones, disparos de este cuadro) y `saludJugador()`.
Las variables globales del archivo guardan el estado entre cuadros.

Cada llamada tiene un límite de 250 ms: un bucle infinito se corta y se
informa como error, sin colgar el juego.

## 3. Cómo trabajar (recomendado)

1. `guia` (esto) y `api_guion` para la API exacta.
2. Escribe la escena y el guion con `escribir_archivo`. Al guardar se valida:
   la escena contra el esquema y el guion se transpila; si hay errores te los
   devuelve, corrígelos.
3. `simular` corre el juego sin ventana N segundos y te devuelve lo que pasó:
   el registro del guion (`motor.log`), errores, vóxeles destruidos, colapsos.
4. `captura` te devuelve una imagen del mundo en un momento dado, para ver lo
   que construiste. Usa `camara.desde` y `camara.mirar_a` (metros).
5. `evaluar` corre N segundos y evalúa una expresión del guion (por ejemplo
   el valor de una variable) para depurar.
6. `abrir_visor` abre la ventana del juego en la máquina del usuario para que
   lo juegue (WASD, ratón, clic para disparar, 1-3 cambian el arma, F
   alterna caminar / volar; Esc suelta el ratón).

## Materiales

| material | densidad kg/m³ | resistencia MPa | vuelo máx. sin apoyo |
|---|---|---|---|
| concreto | 2400 | 15 | 6 m |
| ladrillo | 1900 | 2 | 1,5 m |
| madera | 600 | 4 | 3 m |
| metal | 7850 | 120 | 10 m |
| vidrio | 2500 | frágil | 0,5 m |
| tierra, asfalto, vegetacion | — | suelo | — |
| escombro | 1600 | no sostiene | — |
| acera | 2300 | 15 (suelo) | — |
| roca_base | indestructible | | |

`explotar` solo rompe materiales con dureza menor o igual que `potencia`:
vidrio y vegetación 1, madera 2, tierra 3, ladrillo 4, asfalto 5, concreto 6,
metal 9. Devuelve cuántos vóxeles rompió; si devuelve 0, sube la potencia o
acerca el centro. Lo que cae y se asienta se vuelve `escombro`: forma montones
y no sirve de apoyo, así que un edificio sin planta baja se viene abajo.

Consejos: los muros de 25 cm de grosor y losas de 25 cm se ven bien; un piso
mide unos 3 m. Construir con `caja` dentro de `alIniciar` es lo más simple.
