# Nodo 5.5.0: el pool sin custodia, y los checkpoints de la mainnet atados a su génesis

**Armada entre el 18 y el 22/12/2026** en la rama `nodo-5.5.0`, sobre
`main` (la 5.4.1, `1eb601d6`), con el OK del usuario del 18/12 para
publicarla completa («Publicarla completa»). Junta seis ramas locales:
`guardia-claves-ensayo`, `checkpoint-genesis`, `fase3-direcciones`,
`fase3-llenos-bitnex`, `pool-sin-custodia` y `fase4-vps`.

**No cambia el consenso de la testnet ni lo que viaja entre pares.** La
5.5.0 sigue la misma cadena que la 5.4.x y convive con ella. Los checkpoints
de la testnet firman los mismos bytes que antes, con el mismo dominio, y su
JSON no cambia. Lo nuevo de los checkpoints vale solo para la mainnet, que
todavía no tiene génesis.

## Qué trae

- **El pool sin custodia: `serve --pool`** (rama `pool-sin-custodia`).
  - El Stratum aprende un modo pool: cada login es un minero con su
    dirección (completa o corta) y un equipo (el `rig-id` de XMRig o la
    contraseña). Todos reciben el mismo trabajo, cada conexión con su
    dificultad (vardiff, un acierto cada ~15 s), con topes de conexiones en
    total y por IP.
  - Cada bloque les paga a los mineros en su propio coinbase, por sus
    aciertos (PPLNS con una cuenta de crédito guardada en la base): hasta 16
    salidas, la comisión una de ellas, y un pago mínimo de 1. El pool nunca
    tiene monedas.
  - Opciones: `--pool-fee` (0 por defecto, tope 10 %), `--pool-fee-to`,
    `--pool-min-payout`, `--pool-max-outputs`, `--pool-window` y
    `--pool-stratum`. Pide `--stratum` y no se mezcla con `--share-to` ni
    con `--mine-to`.
  - API local y pública: `/pool/stats`, `/pool/blocks`,
    `/pool/miner/DIRECCIÓN` y `/pool/history?range=24h|7d`, con el esfuerzo
    de la ronda y de cada bloque, y los contadores de cada equipo.
  - Guía del operador: `docs/POOL-OPERATOR.md`. El diseño y las decisiones
    del usuario: `docs/QUANTIC-POOL-DE-MINERIA.md`.
  - Solo minando y `--share-to` andan como antes.
- **Los checkpoints de la mainnet firman su génesis** (rama
  `checkpoint-genesis`).
  - En la mainnet, lo firmado es `chain_id | génesis | altura | hash`, con
    los dominios `zoka-signed-checkpoint-v2-genesis` y `-v3-genesis`. Un
    ensayo firma sobre su propio bloque 1, así que sus checkpoints no valen
    en la mainnet de verdad.
  - Va en el nodo, en `zoka-light`, en el WASM de la billetera web
    (`confirmCheckpointOnGenesis`) y en el motor del teléfono
    (`verify_checkpoint_on`). `checkpoint-sign` suma `--genesis`, solo para
    un ensayo antes del génesis.
  - La testnet firma y verifica exactamente lo mismo que antes: lo prueban
    los bytes congelados del cuerpo y un checkpoint real de la testnet.
- **Antes del génesis, las claves reales de la mainnet no firman** (rama
  `guardia-claves-ensayo`, incluida en la anterior). `serve --authority` y
  `checkpoint-sign` rechazan una clave del archivo de autoridad compilado de
  la mainnet mientras el génesis no esté en el binario. Un ensayo firma con
  claves propias (`ZOKA_CHECKPOINT_AUTHORITY_FILE`). El respaldo, la
  restauración y el cifrado de las claves reales siguen andando.
- **La frase de recuperación por stdin puede venir en varias líneas**
  (rama `fase3-direcciones`). `quantic-pq-wallet restore` y
  `quantic-pq wallet-restore --phrase-stdin` leían una sola línea: las
  palabras pegadas desde una grilla daban «invalid recovery phrase». Ahora
  leen hasta tener 24 palabras, una línea vacía o el fin de la entrada.
  `normalize_phrase` junta las palabras como antes: ninguna dirección
  cambia.
- **Ejemplo `read_pages` de `zoka-pq-pool`** (rama `fase3-llenos-bitnex`):
  mide `LightWallet::add_page_for` sobre un rango de bloques, la misma
  llamada que hacen ZKAPriv y la billetera web, sin la app alrededor. Más
  los resultados del ensayo de la fase 3 (una hora de bloques llenos, el
  teléfono de 32 bits y Bitnex como ensayo de listado) en
  `HOJA-MAINNET.md`, `MAINNET-CAPACITY.md` y `EXCHANGE-INTEGRATION.md`.
- **El kit de la mainnet para los VPS** (rama `fase4-vps`, sin correr
  todavía en los servidores): `docs/MAINNET-VPS.md`,
  `scripts/vps/mainnet-vps.sh`, `scripts/vps-mainnet-instalar.ps1` y
  `docs/POOL-SERVIDOR.md`.

## Compatibilidad

- Desde la 5.4.x se pasa directo: la base no cambia de formato.
- **Para volver a la 5.4.1** alcanza con poner el binario anterior. Para
  volver a la 5.4.0 o antes hay que pasar antes la base a JSON con el nodo
  parado (`zoka quantic-pq-node blocks-format --db DIR --to json`), como
  dice la nota de la 5.4.1.
- La cuenta del pool (`quantic:pool:*`) tiene el mismo formato que la del
  binario de la rama que corría en el VPS 2 desde el 18/12: el pool pasa a
  la 5.5.0 sin perder bloques ni créditos.
- Los VPS guardan el binario anterior en `/usr/local/bin/zoka-5.4.1`.
- ZSilent 5.5.0 lleva este nodo.

## Verificación

| Verificación | Resultado |
| --- | --- |
| Pruebas completas del nodo (`cargo test --release --features randomx,quantic-pq`, 22/12) | biblioteca: 1.196 aprobadas, 10 ignoradas; binario: 105; fuzz del nodo: 5; las demás, 5. Ninguna falla |
| `zoka-light` (`cargo test --release`) | 7 aprobadas |
| WASM de la billetera web (`zoka-pq-wallet-wasm`, `cargo test --release`) | 8 aprobadas |
| Pruebas nuevas | el pool (cuenta PPLNS, plan de cada plantilla, Stratum con vardiff, API con el formato documentado, punta a punta en regtest con dos mineros); los bytes del cuerpo firmado con y sin génesis; un checkpoint de mainnet sobre el génesis A que no vale sobre el B; las claves de la ceremonia rechazadas antes del génesis; la frase en varias líneas por stdin |
| Checkpoints de la testnet | el binario de Linux, desde cero, aceptó los checkpoints 29.417 y 29.418 firmados por las semillas en 5.4.1: lo firmado no cambió |
| Binario de Linux (Debian 11 en chroot, glibc 2.30) | compilado desde un `git archive` de `743248ad`, idéntico al árbol de git (lo que sigue hasta la etiqueta solo toca documentos `.md`); desde cero contra la testnet: 1.512 bloques en 5 min con la PC compilando a la vez, y el hash del bloque 1000 igual al de la red |
| El pool en la red | el mismo código de pool corre en el VPS 2 desde el 18/12 (binario de la rama, `4dbb31e2`): 895 bloques encontrados al 22/12, cada uno pagado en su coinbase |

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` (Windows, dentro del zip y del MSI de ZSilent 5.5.0) | `2020877be7397e774690f68d0ab3594f8150223d7ee407e6f96494e491844aab` |
| `zokahd.exe` | `878f3ea170be5d4f3f488c6f04badc34a47da82b92f9d1e51361d74f15dc9adb` |
| `zoka-5.5.0-linux-x64` | `9a797080cccee709fa9d268f84176e5969c576bdb624626a9d194fd6a9e5e8c0` |
| `zoka-cli-miner-5.5.0-linux-x64.tar.gz` | `53890355bfe9f61be67359168d5ae3198f24070a4108019fea1498f2af3345f0` |
| `zoka-cli-miner-5.5.0-windows-x64.zip` | `8db40ce0ef323a4cf8c7bfc49fcac476bbb45c4f8db1e5b1580c98fb12b69dbc` |

`SHA256SUMS.txt` lleva la firma Ed25519 + ML-DSA-65 de la clave de releases
`61c2afa5…63ed5c99`.


## Publicada (22/12)

- Etiqueta `v5.5.0` en `a28b046f`, en GitHub y GitLab; release Latest en
  `zoka-network/zokanetwork`, con la 5.4.1 marcada como reemplazada. Bajada
  de nuevo: los tres archivos coinciden con `SHA256SUMS.txt` y la firma
  verifica con la clave `61c2afa5…`.
- **VPS:** primero el 1 y después el 2, con `vps-actualizar-binario.ps1`
  (al VPS 2 sin subirlo desde la PC: el mismo binario, `9a797080…`, ya
  estaba en su chroot de Debian 11). Los dos volvieron como autoridad a la
  par de la red y siguieron firmando checkpoints (29.489 en adelante). El
  binario anterior quedó en `/usr/local/bin/zoka-5.4.1`.
- **Pool del VPS 2:** `/usr/local/bin/zoka-pool` es ahora este mismo binario
  de la release. El anterior (rama `4dbb31e2`, `6f192c88…`) quedó como
  `zoka-pool.4dbb31e2`, junto a `zoka-pool.8668075a`. Volvió en 8 s con sus
  915 bloques y los campos nuevos, y XMRig se reconectó solo.
- **ZSilent 5.5.0** publicada con este nodo (MSI `533e42ea…9a44`) e
  instalada en la PC: su nodo arrancó con la 5.5.0 y volvió a firmar como
  autoridad (el checkpoint 29.494 lleva su firma, la del firmante 0).
- **Bitnex** con `bin-5.5.0` (el `zoka.exe` sacado del zip firmado) y
  **zoka.network** con las descargas nuevas.
- **Discord:** lo manda la sesión principal.
