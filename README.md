# Motor (nombre provisional)

Motor de juegos en Rust pensado para que los LLMs creen juegos describiendo el mundo con datos.
Primer objetivo: un mundo abierto 3D de vóxeles pequeños (12,5 cm) donde casi todo se puede destruir y se puede entrar a cualquier lugar.

## Estado: fase 5 (personajes, facciones y zombies)

| Crate | Qué hace |
| --- | --- |
| `motor_voxel` | Mundo por chunks de 32³, materiales con dureza y densidad, explosiones, integridad estructural (lo que queda sin apoyo cae como escombro) y mallado de caras visibles |
| `motor_escena` | Formato de escena en JSON con JSON Schema: suelo, cajas, edificios, barrios en ladera y ciudades completas generadas por semilla (valle, río canalizado, centro con torres, barrios en terrazas, cerros verdes) |
| `motor_fisica` | Personaje contra vóxeles (caminar, correr, saltar, escalones, puertas) y escombros como cuerpos rígidos con Rapier que vuelven a ser vóxeles al detenerse |
| `motor_mapa` | Importa lugares reales: calles, edificios (con pisos según OSM), ríos y zonas verdes de OpenStreetMap sobre el relieve real (teselas de elevación abiertas en AWS) |
| `motor_cli` | Binario `motor`: CLI headless con salida en JSON y capturas PNG |
| `motor_render` | Renderer wgpu (Vulkan, Metal, DX12): mallas de chunk en GPU, sol, luz de cielo, niebla y capturas sin ventana |
| `motor_visor` | Binario `motor-visor`: ventana a pie o volando, armas, escombros con física; `--demo` ejecuta las acciones de la escena solo |
| `motor_script` | Guiones en TypeScript (V8 vía deno_core): `alIniciar` y `alActualizar`, API `motor.*` en metros, límite de tiempo por llamada |
| `motor_actores` | Personajes con IA: facciones, vista y oído, deambular, patrullar, perseguir, atacar y huir; zombies que infectan, pandilleros y policías que disparan, civiles que huyen |
| `motor_juego` | Partida sin ventana (escena + estructuras + guion) que comparten la CLI, el visor y el MCP |
| `motor_mcp` | Binario `motor-mcp`: servidor MCP para que Claude, Gemini u otra IA cree, pruebe y vea juegos |

![Ciudad del valle generada por el motor](docs/ciudad-centro.png)

![A pie por el centro](docs/ciudad-calle.png)

## Uso

```sh
cargo build --release
./target/release/motor esquema                          # JSON Schema de las escenas
./target/release/motor ejemplo > ejemplos/ladera.json   # escena de ejemplo
./target/release/motor ejemplo ciudad > ejemplos/ciudad.json  # ciudad de 256 m x 192 m
./target/release/motor validar ejemplos/ladera.json
./target/release/motor simular ejemplos/demolicion.json # informe JSON de la simulación
./target/release/motor captura ejemplos/ladera.json ladera.png          # imagen sin ventana
./target/release/motor captura ejemplos/demolicion.json demo.png --con-acciones --camara 1,9,1,45,-15
./target/release/motor-visor ejemplos/ciudad.json       # ventana interactiva, empiezas a pie en el centro
./target/release/motor-visor ejemplos/demolicion.json --demo
./target/release/motor rendimiento ejemplos/ciudad.json  # FPS sin ventana desde el punto de inicio (JSON)
./target/release/motor-visor ejemplos/ciudad.json --sin-vsync  # sin límite de FPS, para medir
./target/release/motor-visor ejemplos/ciudad.json --perfil     # imprime cada 2 s cuánto cuesta cada parte del cuadro
cargo test
```

### Rendimiento y memoria

- **Vóxeles de 12,5 cm.** Las escenas se escriben en metros; el tamaño del vóxel es `motor_voxel::VOXEL_SIZE`. Cajas, edificios, barrios y la ciudad se diseñan en una cuadrícula de 25 cm y se pasan a 12,5 cm; los mapas reales se construyen a 12,5 cm directamente (muros y losas de 25 cm, ventanas de 50 cm).
- **Chunks comprimidos:** cada chunk guarda una paleta de materiales e índices de 0 a 8 bits por vóxel. El terreno ocupa unas 4 veces menos que con un byte por vóxel.
- **Streaming de mallas:** cada cuadro se elige qué dibujar: detalle completo hasta 48 m, luego 3 niveles a 1/2, 1/4 y 1/8 de resolución, y nada detrás de la niebla. Se malla lo que falta con un presupuesto por cuadro y se libera lo que no se usa, así la memoria de la GPU no depende del tamaño del mapa.
- Solo se dibuja lo que cae dentro de la cámara. Los vértices ocupan 20 bytes.

Comuna 13 (600 × 450 m, 12,5 cm): 354 MB de vóxeles, se construye en unos 3 s en 4 núcleos y dibuja unos 0,6 M de triángulos por cuadro.

### Tamaño del vóxel configurable

El tamaño se elige al compilar con la variable `MOTOR_VOXEL_CM` (25, 12.5 o 6.25; por defecto 12,5). Las escenas están en metros, así que la misma escena sirve para cualquier tamaño.

```sh
MOTOR_VOXEL_CM=6.25 cargo run --release --bin motor-visor -- ejemplos/ciudad.json
# para tener los dos tamaños compilados a la vez, usar otra carpeta de compilación:
MOTOR_VOXEL_CM=6.25 CARGO_TARGET_DIR=target/v6 cargo run --release --bin motor -- rendimiento mapas/comuna13/escena.json
```

A 6,25 cm cada metro cúbico tiene 8 veces más vóxeles que a 12,5 cm: Comuna 13 ocupa unos 1,7 GB de vóxeles (frente a 354 MB) y tarda unos 15 s en construirse. La distancia del LOD y el número de niveles se ajustan solos al tamaño elegido.

### Física estructural (`motor_voxel::estructura`)

Las explosiones pasan por `Estructuras::explotar` y luego `Estructuras::paso(mundo, dt)` avanza el daño cada cuadro:

- El mundo se divide en tramos de 3 × 3 m. Para cada tramo y cada altura se mide la **capacidad** (vóxeles que sostienen, según la resistencia del material) y la **carga** (masa de lo que hay encima), y se compara con la que tenía antes del daño, con un factor de seguridad.
- Si un muro o columna queda **exigido** (más de ~70 % de lo que aguanta) se **agrieta**: va perdiendo vóxeles poco a poco durante unos segundos y puede estabilizarse o empeorar.
- Si queda **sobrecargado**, ese nivel se **desmorona**: la franja se vuelve polvo, lo que se queda sin apoyo cae partido en fragmentos de ~1,5 m, y su carga pasa a los tramos vecinos, que se vuelven a evaluar (derrumbe progresivo).
- Las losas y vigas pueden **volar** (quedar en voladizo) según el material (concreto 6 m, metal 10 m, madera 3 m, ladrillo 1,5 m), y mucho menos si tienen pisos encima.
- Para que no se caigan los FPS: el apoyo se calcula por celdas de ~25 cm, las zonas se leen chunk por chunk, cada cuadro tiene un presupuesto (un colapso o unas pocas grietas), los escombros usan colisionadores en caja y los chunks donde caen se remallan una sola vez por cuadro. `motor derrumbe <escena.json>` mide, sin ventana, cuánto cuesta cada cuadro de un derrumbe.
- **Unidades reales.** Cada vóxel pesa su masa (densidad del material × volumen) × 9,81 m/s². Cada muro o columna aguanta la resistencia a compresión efectiva de su material (concreto 15 MPa, ladrillo 2 MPa, madera 4 MPa, metal 120 MPa) × el área de sus vóxeles. Un tramo cede si el peso que carga supera un tercio de lo que aguanta (factor de seguridad 3), o si perdió demasiado respecto a como estaba. El personaje y los escombros caen con la gravedad de la Tierra (`motor_voxel::GRAVEDAD`).
- **Nada queda en el aire.** Tras cada explosión, grieta, colapso o escombro que se asienta, lo que no tiene un camino de vóxeles hasta la roca cae: en pedazos con física, o en vertical hasta apoyarse si es lo que acaba de asentarse. `motor simular` y `motor derrumbe` lo comprueban (`voxeles_flotando`, debe ser 0).
- `motor simular` informa el derrumbe (`derrumbe.colapsos`, polvo, escombros, segundos de juego) y `motor captura --con-acciones` lo incluye. Ejemplo: `ejemplos/columna.json`.

### Mapas reales (OpenStreetMap)

```sh
# Baja la zona (por defecto Comuna 13, Medellín, unos 600 m x 450 m) y escribe mapas/comuna13/escena.json
./target/release/motor mapa descargar mapas/comuna13
# Otra zona: --zona sur,oeste,norte,este (grados; máximo 2,5 km por lado)
./target/release/motor mapa descargar mapas/centro --zona 6.2440,-75.5760,6.2520,-75.5660 --nombre "Centro"
./target/release/motor-visor mapas/comuna13/escena.json
# Con un archivo exportado de openstreetmap.org (botón «Exportar»): la zona sale del archivo y solo se baja el relieve
./target/release/motor mapa descargar mapas/mi_zona --osm ~/Downloads/map.osm
./target/release/motor-visor mapas/mi_zona/escena.json
```

Ejecuta los comandos desde la raíz del repositorio: la escena guarda la ruta de la carpeta tal como la escribiste.
En la escena, el elemento `{"tipo": "mapa_real", "carpeta": "...", "escala_horizontal": 1, "escala_vertical": 1}` permite achicar el mapa o exagerar el relieve.
Si OpenStreetMap no responde, `--sin-osm` baja solo el relieve; el servidor se cambia con la variable `MOTOR_OVERPASS`.
Se usa OpenStreetMap y no Google Maps porque los términos de Google prohíben extraer sus datos.

Atribución obligatoria al publicar algo hecho con estos datos: «© colaboradores de OpenStreetMap» (licencia ODbL, https://www.openstreetmap.org/copyright). Relieve: Mapzen Terrain Tiles (AWS Open Data).

## Guiones en TypeScript

Una escena puede llevar `"script": "torre.ts"` (ruta relativa al JSON). El guion exporta dos funciones opcionales:

```ts
let volada = false;
export function alIniciar() { motor.caja([-3, 0, -3], [3, 12, 3], "ladrillo"); }
export function alActualizar(dt: number) {
  if (!volada && motor.tiempo() > 3) { volada = true; motor.explotar([0, 1, 0], 2, 8); }
}
```

La API completa, con tipos y comentarios, sale con `./target/release/motor guia`. Todo va en metros y la gravedad es 9,81 m/s².

```sh
./target/release/motor simular ejemplos/torre.json --segundos 6     # corre el guion 6 s sin ventana
./target/release/motor captura ejemplos/torre.json torre.png --con-acciones --segundos 5
./target/release/motor-visor ejemplos/torre.json                     # el guion corre cada cuadro
```

## Personajes y facciones

Una escena declara facciones y grupos de personajes; el guion los puede crear y mandar:

```json
"facciones": [
  { "nombre": "los_del_cerro", "hostiles": ["la_oficina"], "color": [0.85, 0.2, 0.15] },
  { "nombre": "la_oficina", "color": [0.15, 0.35, 0.85] }
],
"actores": [
  { "tipo": "pandillero", "faccion": "los_del_cerro", "en": [24, 42], "cantidad": 6, "patrulla": [[30, 36], [30, 48]] },
  { "tipo": "civil", "en": [45, 20], "cantidad": 8, "radio": 8 }
]
```

| Tipo | Salud | Arma | Vista | Conducta |
| --- | --- | --- | --- | --- |
| `zombie` | 80 | mordida (14) | 22 m, huele a 3 m | deambula lento, persigue rápido; quien muere mordido se levanta como zombie |
| `pandillero` | 100 | pistola (24, 30 m) | 45 m | pelea por su facción, huye con menos de 30 % |
| `civil` | 60 | puños | 30 m | huye de zombies, disparos y explosiones |
| `policia` | 130 | fusil (30, 60 m) | 60 m | como el pandillero, más resistente |

Ven solo lo que no tapa un muro, oyen disparos y explosiones, no se tiran al vacío y no disparan si un aliado está en la línea de tiro. Las balas que fallan rompen vidrio, madera y revoque. Si el jugador hiere a alguien de una facción neutral, esa facción se vuelve hostil con él.

```sh
./target/release/motor simular ejemplos/guerra.json --segundos 60   # informe: vivos por facción, disparos, muertes
./target/release/motor-visor ejemplos/guerra.json                    # F para caminar y meterte en la pelea
```

Para llenar de gente un mapa que ya tienes (por ejemplo, el de tu `.osm`):

```sh
./target/release/motor personajes mapas/mi_zona/escena.json            # 40 zombies, 2 pandillas de 8, 25 civiles, 4 policías
./target/release/motor personajes mapas/mi_zona/escena.json --zombies 100 --radio 200
./target/release/motor-visor mapas/mi_zona/escena.json
```

Se reparten por calles y terreno al aire libre (no en techos) a `--radio` metros del punto de inicio. Al bajar un mapa nuevo, `motor mapa descargar ... --personajes` hace lo mismo. En el JSON, un grupo sin `en` se reparte igual.

![Guerra de combos](docs/guerra.png)

### Animación

Cada personaje tiene un esqueleto de 11 huesos (cadera, torso, cabeza, brazos, antebrazos, muslos y piernas) y animaciones procedurales que se mezclan suave: quieto (respira), caminar y correr (la fase avanza con la distancia recorrida, así los pies no patinan; al correr se inclina), zombie (encorvado, cojea, brazos al frente), apuntar con pistola o fusil (capa de brazos que funciona mientras camina), retroceso del disparo, golpe o mordida, reacción al recibir daño, desplome al morir y levantarse como zombie. `cargo run --release --example poses -- poses.png` dibuja una galería para revisarlas.

![Poses](docs/poses.png)

## Servidor MCP (crear juegos con Claude u otra IA)

`motor-mcp` habla MCP por stdio y trabaja dentro de una carpeta de proyecto (no puede salir de ella).
Herramientas: `guia`, `api_guion`, `esquema_escena`, `ejemplo_escena`, `listar_archivos`, `leer_archivo`,
`escribir_archivo`, `validar`, `simular`, `captura` (devuelve la imagen), `evaluar` (ejecuta TypeScript en el mundo) y `abrir_visor`.

1. Compilar (la primera vez baja V8 precompilado, unos minutos):

   ```sh
   cd ~/dev/motor && git pull && cargo build --release
   mkdir -p ~/dev/motor/juegos
   ```

2. **Claude Desktop**: abrir `~/Library/Application Support/Claude/claude_desktop_config.json`
   (Ajustes → Desarrollador → Editar configuración) y agregar, cambiando `TU_USUARIO`:

   ```json
   {
     "mcpServers": {
       "motor": {
         "command": "/Users/TU_USUARIO/dev/motor/target/release/motor-mcp",
         "args": ["--carpeta", "/Users/TU_USUARIO/dev/motor/juegos"]
       }
     }
   }
   ```

   Reiniciar Claude Desktop; «motor» aparece en el menú de herramientas.

3. **Claude Code**:

   ```sh
   claude mcp add motor -- ~/dev/motor/target/release/motor-mcp --carpeta ~/dev/motor/juegos
   ```

4. **Gemini CLI**: en `~/.gemini/settings.json`, la misma entrada bajo `"mcpServers"`.

Prueba: «Usa el motor: haz un edificio de concreto de 5 pisos con columnas de ladrillo en la planta baja, y a los 4 segundos vuela dos columnas. Muéstrame una captura antes y otra después.»

## Controles del visor

| Tecla | Acción |
| --- | --- |
| Clic en la ventana | Capturar el ratón (Esc lo suelta) |
| Ratón | Mirar |
| W A S D | Moverse |
| Espacio | Saltar (a pie) / subir (volando) |
| Shift | Correr (a pie) / bajar (volando) |
| F | Alternar a pie / volando |
| Ctrl | Ir rápido (volando) |
| Clic izquierdo | Disparar |
| 1 / 2 / 3 | Disparo / granada / carga de demolición |

## Materiales

| Material | Dureza (potencia mínima para romperlo) |
| --- | --- |
| vidrio, vegetación | 1 |
| madera | 2 |
| tierra | 3 |
| ladrillo | 4 |
| asfalto | 5 |
| concreto | 6 |
| metal | 9 |
| roca_base | indestructible, es el ancla estructural |

## Próximos pasos

1. Sombras del sol y oclusión ambiental por vóxel.
2. Agua en el río y vidrio transparente.
3. Carga de mundo por zonas (streaming) para mapas de kilómetros.
4. Rutas inteligentes para los personajes (A* sobre el mapa de vóxeles) y entrar a edificios por las puertas.
5. Revisar detalles de la destrucción que aún no se ven naturales.
