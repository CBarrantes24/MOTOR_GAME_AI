# Motor (nombre provisional)

Motor de juegos en Rust pensado para que los LLMs creen juegos describiendo el mundo con datos.
Primer objetivo: un mundo abierto 3D de vóxeles pequeños (25 cm) donde casi todo se puede destruir y se puede entrar a cualquier lugar.

## Estado: fase 1 (render con wgpu y visor)

| Crate | Qué hace |
| --- | --- |
| `motor_voxel` | Mundo por chunks de 32³, materiales con dureza y densidad, explosiones, integridad estructural (lo que queda sin apoyo cae como escombro) y mallado de caras visibles |
| `motor_escena` | Formato de escena en JSON con JSON Schema: suelo, cajas, edificios con puerta, ventanas y pisos, y barrios en ladera generados por semilla |
| `motor_cli` | Binario `motor`: CLI headless con salida en JSON y capturas PNG |
| `motor_render` | Renderer wgpu (Vulkan, Metal, DX12): mallas de chunk en GPU, sol, luz de cielo, niebla y capturas sin ventana |
| `motor_visor` | Binario `motor-visor`: ventana con cámara libre, armas y escombros que caen y se asientan |

![Barrio en ladera renderizado por el motor](docs/ladera.png)

## Uso

```sh
cargo build --release
./target/release/motor esquema                          # JSON Schema de las escenas
./target/release/motor ejemplo > ejemplos/ladera.json   # escena de ejemplo
./target/release/motor validar ejemplos/ladera.json
./target/release/motor simular ejemplos/demolicion.json # informe JSON de la simulación
./target/release/motor captura ejemplos/ladera.json ladera.png          # imagen sin ventana
./target/release/motor captura ejemplos/demolicion.json demo.png --con-acciones --camara 1,9,1,45,-15
./target/release/motor-visor ejemplos/ladera.json       # ventana interactiva
cargo test
```

## Controles del visor

| Tecla | Acción |
| --- | --- |
| Clic en la ventana | Capturar el ratón (Esc lo suelta) |
| Ratón | Mirar |
| W A S D | Moverse |
| Espacio / Shift | Subir / bajar |
| Ctrl | Ir rápido |
| Clic izquierdo | Disparar |
| 1 / 2 / 3 | Disparo / granada / carga de demolición |

## Materiales

| Material | Dureza (potencia mínima para romperlo) |
| --- | --- |
| vidrio | 1 |
| madera | 2 |
| tierra | 3 |
| ladrillo | 4 |
| concreto | 6 |
| metal | 9 |
| roca_base | indestructible, es el ancla estructural |

## Próximos pasos

1. Mallado greedy (unir caras iguales) para dividir los triángulos entre 5 y 10.
2. Sombras del sol y oclusión ambiental por vóxel.
3. Física de escombros con rotación (Rapier) y personaje que camina y entra a los edificios.
4. Remallado y comprobación de integridad en hilos paralelos.
5. Scripts en TypeScript y servidor MCP.
