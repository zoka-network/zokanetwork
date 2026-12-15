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
| ZSilent 5.4.1 contra este nodo (`gradlew test --rerun`) | 114 pruebas sin fallas, con las de punta a punta del nodo y la billetera y la de Tor (43 s) |
| Binario de Linux (Debian 11, glibc 2.30) desde cero contra la testnet | 1.991 bloques en 5 min (la 5.4.0 hizo 1.288 en 4 min); el hash del bloque 1000 es igual al de la red |

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` (Windows, dentro del zip y del MSI de ZSilent 5.4.1) | `514e507958593148e1f6a7298906e3dedcd03dc34d25655da13927a208db10d1` |
| `zokahd.exe` | `a61e6c690488ea9a25f99f1bd808caf87aa422dc9aea3c4db6cbf0d0dea4d78f` |
| `zoka-5.4.1-linux-x64` | `cd8ca9a52692f6cb782b974d6a989cc162777b6f70655d28ebc95b742f1e6123` |
| `zoka-cli-miner-5.4.1-linux-x64.tar.gz` | `2657522f05454788440bedecb24bffebed05429cd46039204b87e672c8c96aee` |
| `zoka-cli-miner-5.4.1-windows-x64.zip` | `450c39f34fb71bcb5656dc4e6a566562c7b4d2da92b170661d18f3f7cc521212` |

`SHA256SUMS.txt` lleva la firma Ed25519 + ML-DSA-65 de la clave de releases
`61c2afa5…63ed5c99`, verificada otra vez bajando la release publicada.

## Publicada (15/12)

- Etiqueta `v5.4.1` en `0ef99490`, en GitHub y GitLab; release Latest en
  `zoka-network/zokanetwork`, con la 5.4.0 marcada como reemplazada.
- **VPS:** primero el 1 y después el 2, con `vps-actualizar-binario.ps1`.
  Los dos volvieron como autoridad a la par de la red. El VPS 1 convirtió
  24.433 bloques en segundo plano: la base pasó de 2,2 GB a 904 MB y
  `/mining` de 515 ms a 12 ms. El VPS 2 convirtió 24.444 y quedó en 831 MB. El binario anterior quedó en
  `/usr/local/bin/zoka-5.4.0`. El script ahora pasa la base a JSON antes de
  volver al binario viejo si la versión nueva no arranca como autoridad.
- **ZSilent 5.4.1** publicada con este nodo (MSI `050b6e40…6561`).
- **ZKAPriv 4.2.1** publicada el mismo día: hasta 10 páginas por paso lejos
  de la punta. En el teléfono de prueba (SM-A135M, 32 bits), una billetera
  nueva leyó los 24.339 bloques en 190 s, contra 284 s con una página por
  paso como la 4.2.0.
- **zoka.network** con las descargas nuevas y **Bitnex** con `bin-5.4.1`.
- **Discord:** aviso `release-541` enviado en inglés y castellano.
