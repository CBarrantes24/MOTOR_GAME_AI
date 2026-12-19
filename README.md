# Motor (nombre provisional)

Motor de juegos en Rust pensado para que los LLMs creen juegos describiendo el mundo con datos.
Primer objetivo: un mundo abierto 3D de vóxeles pequeños (25 cm) donde casi todo se puede destruir y se puede entrar a cualquier lugar.

## Estado: fase 0 (núcleo sin gráficos)

| Crate | Qué hace |
| --- | --- |
| `motor_voxel` | Mundo por chunks de 32³, materiales con dureza y densidad, explosiones, integridad estructural (lo que queda sin apoyo cae como escombro) y mallado de caras visibles |
| `motor_escena` | Formato de escena en JSON con JSON Schema: suelo, cajas, edificios con puerta, ventanas y pisos, y barrios en ladera generados por semilla |
| `motor_cli` | Binario `motor`: CLI headless con salida en JSON |

## Uso

```sh
cargo build --release
./target/release/motor esquema                          # JSON Schema de las escenas
./target/release/motor ejemplo > ejemplos/ladera.json   # escena de ejemplo
./target/release/motor validar ejemplos/ladera.json
./target/release/motor simular ejemplos/demolicion.json # informe JSON de la simulación
cargo test
```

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

1. Render con wgpu: ventana, cámara en primera y tercera persona, subir las mallas de chunk a la GPU.
2. Mallado greedy (unir caras iguales) para dividir los triángulos entre 5 y 10.
3. Física de escombros (Rapier) y personaje que camina y entra a los edificios.
4. Remallado y comprobación de integridad en hilos paralelos.
5. Scripts en TypeScript y servidor MCP.
