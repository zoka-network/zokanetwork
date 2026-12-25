# Prueba v6: campo de desafíos de grado 16 y Keccak de 512 bits

25/12/2026, rama `prueba-v6-investigacion`. Es una investigación: ninguna red
acepta la versión 6 y nada de esto toca el consenso. Si se adopta, entra como
una versión de prueba nueva, activada por altura después del génesis
(`ledger::proof_version_allowed`), como la v4 en la testnet. Nunca con un
reinicio.

El objetivo: que la lectura cuántica orientativa de la prueba de pago llegue a
unos 128 bits, o lo más cerca posible. En
[MARGEN-DE-SOLIDEZ.md](MARGEN-DE-SOLIDEZ.md) está esa lectura y la opción C
(un campo de desafíos más grande). [PROOF-V4.md](PROOF-V4.md) la dejaba para
2028.

## Qué limita hoy a la v5

**El estimador de Plonky3**, en su régimen probado (decodificación única y
por listas hasta Johnson), da para la v5:
- **128 bits clásicos** en las tres formas. El tope lo pone la hipótesis del
  hash: Keccak-256, con 128 bits de resistencia a colisiones.
- **212 bits sin ese tope** en la forma más débil (8→2). La v3 ancha daba unos
  190; el circuito angosto da 212.

Los términos de la forma 2→2, por listas:

| Término | Bits | Qué lo limita |
| --- | ---: | --- |
| Composición de las restricciones | 230,2 | El campo de desafíos (247 bits) |
| DEEP-ALI | 230,2 | El campo de desafíos |
| Prueba de bajo grado (FRI) | 212,8 | Las 160 consultas con blowup 8 |
| Combinación de las aperturas | 213,0 | El campo de desafíos |

**La lectura cuántica orientativa** sale de Chiesa, Manohar y Spooner (TCC
2019). El error de la compilación con Merkle y Fiat–Shamir, contra un atacante
que hace `t` consultas cuánticas al hash, es del orden de `t²·ε + t³/2^λ`. Acá
`ε` es el error ronda por ronda y `λ` son los bits del resumen. De ahí salen dos
cotas:
- **Del primer término:** la mitad de los bits del protocolo. Para la v5,
  212 / 2 = 106.
- **Del segundo término:** un tercio del resumen. Para la v5, 256 / 3 ≈ 85.

**Hoy manda el hash: unos 85 bits.** MARGEN-DE-SOLIDEZ.md hablaba de unos 95,
pero esa cuenta miraba solo el protocolo de la v3. Por eso no alcanza con
agrandar el campo de desafíos: también hay que ensanchar el resumen.

Ninguna de las dos cotas tiene constantes. Es una orientación, no una medición
ni un nivel de NIST.

## Qué cambia la v6

| Pieza | v5 | v6 |
| --- | --- | --- |
| Circuito | El de la v5 (notas, nullifiers con clave, árbol) | El mismo, sin cambios |
| Campo de desafíos | KoalaBear, grado 8 (247 bits) | KoalaBear, grado 16 (495 bits), `x^16 − 3` |
| Árboles de Merkle de FRI | Keccak-f[1600], tasa 17, resumen de 256 bits | Keccak-f[1600], tasa 9, resumen de 512 bits (los parámetros de SHA3-512) |
| Transcript de Fiat–Shamir | Keccak-256 | Keccak-512 |
| Sal por hoja | 8 elementos (~248 bits) | 16 elementos (~496 bits) |
| Palabras aleatorias del ocultamiento | 8 | 16 (FRI con ocultamiento pide al menos el grado de la extensión) |
| FRI | Blowup 8, 160 consultas | Blowup 8, 224 consultas |
| Filas de la traza | 512 (1024 en la forma 8→2) | Las mismas |
| Dominio del transcript | `ZOKA QUANTIC transfer proof v5` | `ZOKA QUANTIC transfer proof v6` |

Notas, direcciones, nullifiers y árbol no cambian. Una nota creada con la v5
se gasta con la v6, y los fondos no se mueven.

### El grado 16 en Plonky3

Plonky3 0.8 trae extensiones de KoalaBear de grado 4, 5 y 8. Para el grado 16,
la rama copia tres crates a `crates/zoka-pq-pool/vendor/` y los conecta con
`[patch.crates-io]` en el manifiesto del crate:

- **`p3-monty-31`:** la multiplicación de la extensión aceptaba solo los
  grados 4, 5 y 8 (si no, `panic!`). Ahora, para cualquier otro grado, usa el
  producto genérico de `p3-field`. Lo mismo para multiplicar por un elemento
  del campo base, en los caminos de AVX2, AVX-512 y NEON.
- **`p3-koala-bear`:** los datos del grado 16:
  - `x^16 − 3` es irreducible: 3 no es cuadrado módulo p y p ≡ 1 (mod 4).
  - La 2-adicidad de `p^16 − 1` es 28.
  - Los generadores de los subgrupos de orden 2^25 a 2^28 son `3^63·x^8`,
    `3^31·x^12`, `3^15·x^14` y `3^7·x^15`. Cada uno, al cuadrado, da el
    anterior, hasta `3^127`, el generador de orden 2^24 del campo base.
  - Lo comprueba la prueba
    `the_degree_16_extension_is_a_field_with_its_two_adic_generators`:
    órdenes exactos, inversos, asociatividad y Frobenius.
  - `EXT_GENERATOR` no está demostrado como generador del grupo multiplicativo
    (haría falta factorizar `p^16 − 1`). Ni probar ni verificar lo usan: solo
    se usa el generador del campo base.
- **`p3-matrix`:** el producto fila por vector juntaba los coeficientes de la
  extensión en un arreglo fijo de 8. Con grado mayor a 8 ahora acumula en un
  vector.

El `[patch.crates-io]` vale solo cuando se compila el crate solo. El nodo, las
billeteras y el motor del teléfono no lo leen, y la feature `prueba-v6`
(apagada por omisión) es el único código que usa el grado 16. La v4 y la v5
pasan sus pruebas igual con los crates parchados. Para una versión real habría
dos caminos: proponer el grado 16 a Plonky3, o mantener el parche con estas
pruebas.

## Lo que da el estimador

Para cada configuración, la forma más débil de las tres (2→2, 4→2 y 8→2). La
columna «tope 128» es la misma configuración con Keccak-256, y muestra que sin
ensanchar el resumen ninguna pasa de 128.

| Configuración | Clásico, tope 128 | Clásico, tope 256 | Sin tope | Lectura cuántica (resumen de 256 / de 512) |
| --- | ---: | ---: | ---: | ---: |
| v5: grado 8, blowup 8, 160 consultas | 128 | — | 212,0 | 85 / — |
| v6: blowup 8, 160 consultas | 128 | 239,8 | 239,8 | 85 / 119,9 |
| v6: blowup 8, 192 consultas | 128 | 256 | 287,7 | 85 / 143,9 |
| **v6: blowup 8, 224 consultas** | 128 | **256** | **335,7** | 85 / **167,8** |
| v6: blowup 8, 256 consultas, trazas de 1024 filas | 128 | 256 | 383,8 | 85 / 170,7 |
| v6: blowup 16, 160 consultas | 128 | 256 | 319,8 | 85 / 159,9 |
| v6: blowup 16, 192 consultas | 128 | 256 | 383,7 | 85 / 170,7 |
| v6: blowup 16, 224 consultas | 128 | 256 | 445,8 | 85 / 170,7 |

Los términos de la v6 recomendada (2→2, por listas):

| Término | v5 | v6 |
| --- | ---: | ---: |
| Composición de las restricciones | 230,2 | 471,3 |
| DEEP-ALI | 230,2 | 471,3 |
| Prueba de bajo grado (FRI) | 212,8 | 335,7 |
| Combinación de las aperturas | 213,0 | 440,3 |

Con el campo de 495 bits, los términos que dependen del campo de desafíos
quedan lejos. Ahora el margen lo fija la prueba de bajo grado, que se sube con
consultas.

**El tope de consultas.** FRI con ocultamiento pide `2 · (16 · 2 + consultas)`
valores de máscara. Con trazas de 512 filas entran como mucho 224 consultas
(lo controla `every_candidate_fits_its_hiding_budget`). Más consultas obligan a
trazas de 1024 filas para todas las formas.

## Lo que cuesta, medido en la PC

Medido con el ejemplo `prueba_v6`, un proceso por medición. El proceso corrió
con prioridad alta y con el resto de la PC trabajando. La memoria es el pico
del proceso entero, probando y verificando.

| Forma | Bytes v5 | Bytes v6 | Probar v5 | Probar v6 | Verificar v5 | Verificar v6 | Memoria v5 | Memoria v6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2→2 | 735.685 | 1.574.279 | 0,92 s | 1,62 s | 115 ms | 185 ms | 32 MB | 44 MB |
| 4→2 | 739.630 | 1.573.497 | 1,42 s | 2,35 s | 135 ms | 226 ms | 38 MB | 44 MB |
| 8→2 | 795.045 | 1.713.174 | 4,79 s | 7,40 s | 180 ms | 334 ms | 99 MB | 102 MB |

Comparado con la v5, la v6 cuesta:
- **Prueba:** 2,1 a 2,2 veces el peso.
- **Probar:** 1,5 a 1,8 veces el tiempo.
- **Verificar:** 1,6 a 1,9 veces el tiempo.
- **Memoria:** entre 3 % y 37 % más.

Las otras configuraciones, en la forma 2→2. Salen de la prueba `what_v6_costs`,
con prioridad normal, así que los tiempos tienen más ruido:

| Configuración | Bytes | Probar | Verificar |
| --- | ---: | ---: | ---: |
| v6: blowup 8, 160 consultas | 1.182.247 | 2,13 s | 263 ms |
| v6: blowup 8, 192 consultas | 1.389.494 | 2,54 s | 235 ms |
| v6: blowup 8, 224 consultas | 1.572.178 | 2,43 s | 207 ms |
| v6: blowup 8, 256 consultas, trazas de 1024 filas | 1.925.420 | 4,79 s | 440 ms |
| v6: blowup 16, 160 consultas | 1.273.710 | 4,28 s | 422 ms |
| v6: blowup 16, 192 consultas | 1.486.783 | 4,62 s | 350 ms |
| v6: blowup 16, 224 consultas | 1.691.202 | 5,12 s | 334 ms |

**Bloque lleno.** Un bloque admite 16 pagos (`MAX_BLOCK_TRANSACTIONS`) y
32 MB (`MAX_BLOCK_BYTES`):
- 16 pagos 8→2 en v6: unos 27,5 MB de pruebas. Entra, pero cerca del tope.
- Con la v5: unos 12,7 MB.

## Contra lo que declara z0

z0 es otra red de pagos privados con pruebas STARK. Sus números salen de su
documentación pública (`docs/privacy.md` y `docs/known-limitations.md` de su
repositorio), tomada el 25/12/2026.

| | v5 (hoy) | v6 (recomendada) | z0 (declarado) |
| --- | --- | --- | --- |
| Campo base | KoalaBear | KoalaBear | BabyBear |
| Campo de desafíos | Grado 8, 247 bits | Grado 16, 495 bits | Grado 10, unos 309 bits |
| Hash de FRI y transcript | Keccak-256 | Keccak-512 | Poseidon2 (resumen de 16 elementos, unos 496 bits) |
| Peso por pago | 0,74 a 0,80 MB | 1,57 a 1,71 MB | 1,4 a 1,6 MB |
| Clásico | 128 (tope del hash); 212 sin tope | 256 (tope del hash); 336 sin tope | 261 bits ronda por ronda |
| Lectura cuántica | ~85 (manda el hash) | ~168 (orientativa) | 128,7 con BCHKS25 (cota sin revisión de pares); 117 a 119 con BCIKS20 |

Las dos últimas filas no son la misma cuenta:
- **La nuestra** es la lectura orientativa de arriba, sobre el régimen probado
  del estimador de Plonky3, y sin constantes.
- **La de z0** es su propio cálculo en el modelo del oráculo aleatorio
  cuántico.

Lo que sí se compara es el diseño. La v6 llega al mismo orden de campo de
desafíos y de resumen que z0. Usa Keccak, un hash estándar y muy estudiado, en
los árboles y el transcript, donde z0 usa Poseidon2. Y el peso por pago queda
parecido.

## Recomendación

1. **La configuración:**
   - campo de desafíos de grado 16;
   - Keccak de 512 bits en los árboles de FRI y en el transcript;
   - blowup 8 y 224 consultas;
   - las trazas de hoy.

   Equilibra los dos términos de la lectura cuántica: unos 168 del protocolo y
   171 del hash. Hay dos alternativas:
   - **192 consultas:** la prueba pesa 12 % menos, pero la lectura baja a 144.
   - **Blowup 16:** duplica el tiempo de probar sin ganar peso.
2. **El costo:**
   - pruebas de 2,1 a 2,2 veces más pesadas;
   - probar y verificar, entre 1,5 y 1,9 veces más lento;
   - poca memoria extra en la PC y en el teléfono;
   - en el teléfono de 32 bits, el pago común pasa de 6 a 10 s de prueba y
     el más largo (8→2) de 28 a 43 s.
3. **Cómo entraría:**
   - Como versión de prueba 6, activada por altura después del génesis y
     anunciada con una release, como la v4 en la testnet.
   - Las pruebas v5 de bloques viejos siguen valiendo.
   - Las billeteras prueban v6 desde esa altura, sin mover fondos ni cambiar
     direcciones.
   - Nunca con un reinicio.
4. **Antes de adoptarla:**
   - ~~Medir en el teléfono de 32 bits (armeabi-v7a) la forma 8→2: tiempo y
     memoria.~~ Hecho el 25/12: entra, con 102 MB de pico y 43 s de prueba en
     la 8→2 (ver «Lo que cuesta, medido en el teléfono»).
   - Revisar el ocultamiento con 16 palabras aleatorias y la sal de 16
     elementos.
   - Proponer el grado 16 a Plonky3 o fijar el parche.
   - Revisar la propagación de bloques de unos 27 MB y si `MAX_BLOCK_BYTES`
     alcanza con margen.
   - Recordar que la lectura cuántica es una orientación, no una medición.

## Lo que cuesta, medido en el teléfono

25/12/2026, en el teléfono de prueba:
- Samsung SM-A135M con Android 14, solo armeabi-v7a.
- 8 núcleos y 3,7 GB de RAM, unos 1,2 GB libres.

El ejemplo `prueba_v6` corrió fuera de la app, como binario de
`armv7-linux-androideabi` hecho con el NDK 27.3 (ver «Cómo reproducir»). Las
condiciones:
- Un proceso por medición, en un solo hilo, igual que el motor de ZKAPriv.
- Dos rondas: la segunda con el orden de las versiones al revés, y 15 s entre
  medición y medición.
- La batería al 100 % por USB y entre 32,5 y 32,7 °C toda la serie.
- La segunda ronda dio lo mismo que la primera, así que no hubo freno por
  calor.

Los tiempos son el promedio de las dos rondas. Los bytes cambian un poco de
una prueba a otra por el ocultamiento, así que van como rango. La memoria es
`VmHWM`, el pico del proceso entero.

| Forma | Bytes v5 | Bytes v6 | Probar v5 | Probar v6 | Verificar v5 | Verificar v6 | Memoria v5 | Memoria v6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2→2 | 733.626 a 737.565 | 1.567.485 a 1.576.379 | 5,92 s | 10,11 s | 386 ms | 718 ms | 29 MB | 41 MB |
| 4→2 | 735.679 a 742.425 | 1.561.948 a 1.565.021 | 9,75 s | 13,85 s | 452 ms | 860 ms | 36 MB | 41 MB |
| 8→2 | 791.285 a 793.706 | 1.723.354 a 1.734.319 | 28,2 s | 43,1 s | 647 ms | 1.301 ms | 99 MB | 102 MB |

Comparado con la v5, en el teléfono la v6 cuesta:
- **Probar:** 1,4 a 1,7 veces el tiempo (1,71 en la 2→2, 1,42 en la 4→2 y
  1,53 en la 8→2).
- **Verificar:** 1,9 a 2,0 veces el tiempo.
- **Memoria:** entre 3 MB y 12 MB más.

En la app, la v5 2→2 tarda 6,2 s («Proof took 6.2 s» en el envío del mismo
día contra el ensayo 4). El ejemplo da 5,9 s, así que mide lo mismo que paga
un usuario.

**Contra la PC.** El teléfono es unas 6 veces más lento en las dos versiones:
- v5: 5,9 a 6,9 veces.
- v6: 5,8 a 6,2 veces.

Keccak-512 trabaja con palabras de 64 bits. Aun así, la v6 no castiga más al
procesador de 32 bits que la v5.

**Conclusión.** La v6 entra en el teléfono de 32 bits:
- **Memoria:** casi no crece. El pico de la 8→2 pasa de 99 a 102 MB, lejos de
  lo que hay libre.
- **El pago común (2→2):** pasa de 6 a 10 s de prueba.
- **El caso más largo (8→2, cuando se juntan muchas notas chicas):** pasa de
  28 a 43 s. Con la v6, la pantalla de envío tiene que dejar claro que sigue
  trabajando durante todo ese tiempo.

El teléfono no bloquea la v6. Lo que decide si se adopta es el resto de la
lista de «Antes de adoptarla».

## Cómo reproducir

```text
cd crates/zoka-pq-pool
cargo test --release --features prueba-v6 --lib transfer::narrow::v6 -- --nocapture
cargo test --release --features prueba-v6 --lib transfer::narrow::v6::tests::what_v6_costs -- --ignored --nocapture
cargo run --release --features prueba-v6 --example prueba_v6 -- v6 8
```

En el teléfono, desde Git Bash. El enlazador es el del NDK 27.3, como en el
motor móvil (`zkapriv/native/build-android.ps1`):

```text
cd crates/zoka-pq-pool
NDKBIN="$LOCALAPPDATA/Android/Sdk/ndk/27.3.13750724/toolchains/llvm/prebuilt/windows-x86_64/bin"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="$(cygpath -w "$NDKBIN/armv7a-linux-androideabi26-clang.cmd")"
cargo build --release --features prueba-v6 --example prueba_v6 --target armv7-linux-androideabi
adb push <target>/armv7-linux-androideabi/release/examples/prueba_v6 /data/local/tmp/
adb shell /data/local/tmp/prueba_v6 v5 8
adb shell /data/local/tmp/prueba_v6 v6 8
adb shell rm /data/local/tmp/prueba_v6
```

El binario solo pide `libc.so` y `libdl.so`, así que no hace falta instalar
ninguna app. Fuera de Windows, el ejemplo lee la memoria pico de
`/proc/self/status` (`VmHWM`).

## Archivos

- `crates/zoka-pq-pool/src/transfer/narrow/v6.rs` y `v6/tests.rs`: la
  configuración, probar y verificar, el pago de ejemplo, las pruebas y el
  estimador.
- `crates/zoka-pq-pool/src/transfer/narrow.rs`: `Layout::with_min_rows` y
  `NarrowAir::keyed_with_rows`, sin cambios para la v4 y la v5.
- `crates/zoka-pq-pool/examples/prueba_v6.rs`: una medición por proceso, con la
  memoria pico.
- `crates/zoka-pq-pool/vendor/`: los tres crates de Plonky3 con el grado 16.
- `crates/zoka-pq-pool/Cargo.toml`: la feature `prueba-v6`, `tiny-keccak`
  opcional y el `[patch.crates-io]`.
