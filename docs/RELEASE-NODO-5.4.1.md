# Nodo 5.4.1: bloques en binario, lecturas de cabecera y mempool en disco

**Armada el 15/12/2026** desde la rama `almacen-bloques-mempool`, con el OK
del usuario para publicarla. Sale de los dos pendientes que dejó el ensayo de
la fase 3 (`HOJA-MAINNET.md`): el disco y el mempool.

**No cambia el consenso ni lo que viaja entre pares.** La 5.4.1 sigue la
misma cadena que la 5.3.x y la 5.4.0 y convive con ellas: los bloques viajan
como antes. Lo que cambia es cómo el nodo los guarda en su base.

## Qué trae

- **Bloques guardados en binario, con la cabecera aparte** (`188e9aec`).
  - Hasta la 5.4.0, cada bloque se guardaba como JSON, con las pruebas en
    hexadecimal: el doble de bytes, y una fracción de segundo de CPU para
    leer un bloque lleno.
  - Ahora el cuerpo va en binario y la cabecera en su propia clave. RocksDB
    comprime con zstd los datos asentados.
  - El nodo lee las dos formas. La primera vez que arranca convierte solo,
    en segundo plano, los bloques que dejó una versión anterior, y anota que
    terminó.
- **Solo la cabecera de la punta** donde alcanza: `/status`, `/mining`, la
  admisión de cada pago, la revalidación del mempool, la plantilla de minado
  y el trabajo del Stratum. `/mining` leía 180 bloques enteros.
- **El mempool se guarda en disco** (`034fa1b5`).
  - Cada pago que el nodo acepta se escribe en su base, y se borra cuando
    sale (minado, gastado o vencido).
  - Al arrancar, el nodo vuelve a revisar los guardados, con la prueba, y se
    queda con los que la cadena todavía acepta.
  - Antes, si todos los nodos se reiniciaban a la vez, los pagos pendientes
    se perdían y sus notas quedaban reservadas hasta vencer.
- **`quantic-pq-node blocks-format --db DIR --to json|binary`**, con el nodo
  parado: todos los bloques en una forma de una vez.

## Compatibilidad

- **Para volver a la 5.4.0 o anterior** hay que pasar antes la base a JSON,
  con el nodo parado:
  `zoka quantic-pq-node blocks-format --db DIR --to json`.
  La 5.4.0 no lee los bloques binarios.
- Los VPS guardan el binario anterior en `/usr/local/bin/zoka-5.4.0`.
  Volver atrás es: parar el servicio, correr `blocks-format --to json` con
  la 5.4.1 y arrancar la 5.4.0.
- ZSilent 5.4.1 lleva este nodo.

## Medido (15/12)

Sobre una copia de la base de un nodo de la testnet (24.871 bloques, hasta
el 24.178):

| Medida | 5.4.0 (JSON) | 5.4.1 (binario) |
| --- | --- | --- |
| Tamaño de la base | 1,78 GB | 0,96 GB |
| Conversión | — | 25 s con `blocks-format`; 49,8 s de vuelta a JSON |
| `GET /mining` | 527 ms | 7 ms |
| `GET /blocks/stats?count=180` | 538 ms | 56 ms |
| Un bloque lleno por el API (`/blocks/23709` a `23713`) | 0,5 a 2,3 s | 0,2 a 0,6 s |
| Bloques que da el API | iguales a los del nodo de ZSilent | iguales, byte a byte |

- La base devuelta a JSON también ocupa 0,96 GB: zstd solo ya achica el
  hexadecimal. El binario es lo que ahorra el CPU de leer y decodificar.
- Un bloque lleno ocupa lo que pesa, 12 a 13 MB, y un 7 % menos ya
  comprimido: unos 9 GB por día con todos los bloques llenos, no 19.
- El nodo 5.4.1 sobre esa base vieja alcanzó a la red en 31 s mientras la
  convertía (24.893 bloques). Al reiniciarlo no volvió a convertir, y sus
  últimos bloques son los mismos que los de ZSilent.

## Verificación

| Verificación | Resultado |
| --- | --- |
| Pruebas completas del nodo (`cargo test --release --features randomx,quantic-pq`) | biblioteca: 1.162 aprobadas, 10 ignoradas; binario: 105; fuzz del nodo: 5; las demás, 5. Ninguna falla |
| Pruebas nuevas | el formato de ida y vuelta, cuerpos corruptos, la conversión en los dos sentidos, el mempool tras un reinicio, `/status`, `/mining`, la plantilla y la admisión sin el cuerpo de la punta, y la conversión con el nodo andando |
| La 5.4.0 sobre la base devuelta a JSON | arrancó y dio los mismos bloques |
