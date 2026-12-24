# Protocolo de la mainnet de Zoka Quantic (etapa 0)

Escrito el 8/12/2026 con el código de la rama `mainnet-red`; direcciones y
moneda agregadas el 9/12. Es la etapa 0 de
[HOJA-MAINNET.md](HOJA-MAINNET.md): lo que el génesis de la mainnet deja fijo.

**Regla:** después del génesis nada de esta tabla cambia reiniciando la red.
Cada cambio es una actualización por altura, como la prueba v4 de la testnet
(`proof_version_allowed`). Primero se ensaya en la testnet y después se activa
en la mainnet, a una altura anunciada con la release que la trae.

## La red

| Parámetro | Valor | Dónde |
| --- | --- | --- |
| Id de la cadena | `zoka-quantic-mainnet` (sin número de versión: no se reinicia) | `economics::QUANTIC_PQ_MAINNET_CHAIN_ID` |
| Red del pool | 1 | `economics::stark_pool_network` |
| Moneda | **ZOKA** (la testnet sigue con ZKA). Solo cambia lo que se lee: los campos JSON siguen con `_zka` | `economics::token_symbol_for_chain`, `Profile::ticker` |
| Direcciones | Una sola forma pública: `ZQ…`, 63 caracteres siempre (ver abajo) | `zoka-pq-pool/src/wallet.rs` |
| Dirección completa | `ZQKEY…` (unos 1.760 caracteres): la clave de cifrado, para el directorio y "avanzado" | `wallet::full_prefix` |
| Génesis | Bloque 1, con el premine; su hash se fija el día del lanzamiento | `economics::QUANTIC_PQ_MAINNET_GENESIS` |
| Manifiesto de red | `docs/quantic-pq-mainnet-network.v1.json`, compilado en el binario | `stark_peers::Manifest::builtin` |
| Protocolo P2P | `/zoka/quantic-stark/3`; el saludo rechaza otra cadena | `stark_net` |
| API local por omisión | `127.0.0.1:9240` (la testnet usa el 9140) | `Profile::default_api` |
| Relays | Activados por omisión (los de Zoka y los de n0) | `stark_node::Options::relay` |

## Direcciones (decidido el 9/12)

Las direcciones no son de consenso, pero quedan fijas con el génesis: la del
premine se crea antes, y la forma pública sale de un resumen del texto de la
completa. Cambiarlas después cambiaría todas las direcciones.

| Forma | Cómo es | Para qué |
| --- | --- | --- |
| Pública | `ZQ` y 61 caracteres Base58: versión (1 byte), resumen de la completa (32), código de cliente (8) y control (4). **Siempre 63 caracteres** | La que se comparte, en todas las billeteras y exchanges |
| Pública con código 0 | La dirección de una billetera | Recibir |
| Pública con código distinto de 0 | La de un cliente de un exchange (o una factura): la billetera que paga escribe `zoka-tag:<código>` en el memo cifrado | Depósitos |
| Completa | `ZQKEY…`, unos 1.760 caracteres: dueño y clave X-Wing (1.216 bytes) | La publica la billetera en el directorio de los nodos; quien paga la busca y comprueba que coincida con el resumen |

- La integrada no es una forma aparte: en la mainnet no existe `zqi2`. El
  código 0 nunca es de un cliente (`integrated::tag_allowed`).
- Dos direcciones con distinto código de la misma billetera empiezan igual y
  cambian al final; cualquiera ve que son del mismo dueño, como en Monero.
- **Zoka ID** se calcula sobre la dirección pública entera, con el código: cada
  dirección de depósito tiene el suyo (`docs/ZOKA-ID.md`). La testnet sigue
  con su regla de antes.
- La testnet no cambia: `zqtest2…` (completa y corta) y `zqtesti2…`.

## Bloques y tiempo

| Parámetro | Valor | Dónde |
| --- | --- | --- |
| Tiempo de bloque | 120 s | `economics::TARGET_BLOCK_TIME_SECS` |
| Prueba de trabajo | RandomX (XMRig), con la semilla derivada del id de la cadena | `mining::pow::epoch_seed` |
| Dificultad | ASERT (`aserti3-2d`), vida media de 1.800 s (la testnet: 3.600 s) | `difficulty::MAINNET_HALFLIFE_SECS` |
| Dificultad inicial | 16 bits | `difficulty::MAINNET_INITIAL_DIFFICULTY_BITS` |
| Dificultad mínima | 12 bits | `difficulty::MIN_DIFFICULTY_BITS` |
| Ancla de la ASERT | El **bloque 2**. Los bloques 1, 2 y 3 piden la dificultad inicial, y desde el 3 cuenta el adelanto o atraso respecto de la hora del bloque 2 (decisión D2) | `quantic::asert_anchor_height` |
| Hora de un bloque | Mayor que la mediana de los últimos 11 bloques y no más de 30 min adelantada respecto del reloj del nodo (la testnet: 2 h) | `quantic::MEDIAN_TIME_SPAN`, `MAINNET_MAX_FUTURE_SECS` |
| Apertura | Ningún bloque después del génesis tiene una hora anterior a la apertura, fijada en el binario junto con el hash del génesis | `economics::QUANTIC_PQ_MAINNET_OPENING`, `stark::Profile::opening_time` |
| Pagos por bloque | Hasta 16, además de la coinbase | `ledger::MAX_BLOCK_TRANSACTIONS` |
| Tamaño de bloque | Hasta 32 MiB de transacciones | `ledger::MAX_BLOCK_BYTES` |

El ancla en el bloque 2 permite crear el génesis antes del lanzamiento sin que
esa espera se convierta en bloques baratos. La hora del bloque 2 es el punto de
partida de la dificultad, y la regla de la apertura impide fecharlo hacia
atrás. Sin ella, el que lo minara podría ponerle la hora del génesis más un
segundo: la red figuraría atrasada desde el génesis y la dificultad caería al
piso.

- Hasta 30 min antes de la apertura, los nodos no arman el bloque 2.
- Desde ahí, lo fechan en la apertura.
- Minar antes de hora deja la cadena adelantada respecto del horario, y eso
  sube la dificultad.

La vida media es de 30 minutos, la mitad que en la testnet (decisión D14).
En la prueba de carga del 13/12, con 1 hora, un minero grande que entraba
hacía salir bloques cada pocos segundos durante horas, y al irse dejaba horas
de bloques lentos. Con 30 minutos los dos efectos duran la mitad, y con la
potencia estable el intervalo es el mismo. Por eso la hora de un bloque puede
adelantarse 30 minutos y no 2 horas: un bloque fechado adelante abarata el
siguiente 2^(adelanto / vida media) veces, y con este límite es el doble como
mucho (en la testnet, cuatro veces).

## Pagos

| Parámetro | Valor | Dónde |
| --- | --- | --- |
| Formas de pago | 2, 4 u 8 notas que entran (rellenadas con notas de valor cero) y 2 que salen | `zoka-pq-pool/src/model.rs` |
| Comisión | Exacta: 100 atoms por nota de la forma (200, 400 u 800) | `ledger::conventional_fee` |
| Memo | 512 bytes cifrados con la nota | `wallet::MEMO_BYTES` |
| Ventana de anclas | 30 bloques (un pago vence si su ancla sale de la ventana) | `ledger::ANCHOR_WINDOW` |
| Maduración de la coinbase | 60 bloques | `ledger::maturity` |
| Salidas de la coinbase | Hasta 64 desde el bloque 2 (el 1, el premine, paga a una sola dirección). Si son varias, cada una vale algo. Así un pool les paga a sus mineros en el bloque mismo (decidido el 10/12) | `ledger::coinbase_outputs_allowed`, `model::MAX_COINBASE_OUTPUTS` |
| Prueba | Versión 5 desde el bloque 1: la angosta de la testnet con el nullifier sacado de la clave de nullifier, `H(nk ‖ rho)` con `nk = H(clave de gasto)`. Las versiones 3 y 4 nunca valen ([T1-GASTOS-A-LA-VISTA.md](T1-GASTOS-A-LA-VISTA.md), decidido el 23/12) | `ledger::proof_version_allowed`, `model::keyed_nullifiers` |
| Clave de vista completa | `zqview2…` con la clave de nullifier adentro (contenido versión 2): ve cada gasto de la billetera por su nullifier, se haya declarado o no. La entrante, `zqviewin2…`, no la lleva | `wallet::ViewKey`, `scan::Viewer::add_page2` |
| Cifrado de las notas | X-Wing (ML-KEM-768 + X25519) | `zoka-pq-pool` |

## Emisión (decisión D1)

Por ahora es la misma de la testnet. Si el usuario decide otra antes del
génesis, se cambia solo para la red 1, sin tocar la testnet.

| Parámetro | Valor | Dónde |
| --- | --- | --- |
| Premine | 5.000.000 ZOKA en el bloque 1, a la dirección fría | `ledger::PREMINE`, `ledger::subsidy` |
| Subsidio | 12 ZOKA por bloque del 2 al 1.051.201; 6 ZOKA del 1.051.202 al 1.948.801; después, 0 | `ledger::subsidy` |
| Tope | 23.000.000 ZOKA | `ledger::MAX_SUPPLY` |
| Unidad | 1 ZOKA = 1.000.000 atoms | `ledger::ATOMS` |

## Checkpoints

| Parámetro | Valor | Dónde |
| --- | --- | --- |
| Firma | Híbrida (Ed25519 + ML-DSA-65); las de una sola mitad no valen | `checkpoint_authority::authority_policy` |
| Autoridad | De k de n (versión 3), con las claves de la ceremonia y umbral de 2 | `crates/zoka-light/authority/quantic-mainnet.json` |
| Ritmo | Un checkpoint por bloque, 3 bloques por debajo de la punta | `COSIGNED_SIGN_INTERVAL`, `COSIGNED_CONFIRMATIONS` |
| Lo firmado | `"zoka-signed-checkpoint-v3-genesis" ‖ 0x1f ‖ chain_id ‖ 0x1f ‖ hash del bloque 1 ‖ 0x1f ‖ altura (u64 LE) ‖ 0x1f ‖ hash del bloque`. Lleva el génesis: una firma hecha sobre otro bloque 1 (un ensayo) no vale. El JSON es el de la versión 3, sin campos nuevos (decidido el 18/12) | `checkpoint_authority::signs_genesis`, `zoka_light::checkpoint` |
| Variables de entorno de la autoridad | Valen solo antes del génesis (para el ensayo). Con el génesis fijo, la mainnet las ignora | `checkpoint_authority::authority_env_allowed` |

El archivo de la autoridad es uno solo, y lo compilan el nodo y las billeteras
livianas (teléfono y web). Una prueba (`zoka_light_equivalence`) comprueba que
los dos lean las mismas claves. Sin claves, la mainnet no tiene autoridad y
rige solo el trabajo.

El hash del génesis que firman los checkpoints sale de
`economics::QUANTIC_PQ_MAINNET_GENESIS` en el nodo y el teléfono, y de su copia
`zoka_light::checkpoint::QUANTIC_PQ_MAINNET_GENESIS` en la billetera web.
`scripts/mainnet-genesis.py` fija las dos, y la misma prueba comprueba que
sean iguales. Antes del génesis, cada ensayo firma sobre su propio bloque 1
([CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md), «Los
checkpoints de la mainnet firman su génesis»).

## Archivos viejos

`docs/quantic-mainnet-network.v1.json`, `docs/quantic-mainnet-genesis.v1.json`
y `economics::QUANTIC_MAINNET_CHAIN_ID` (`zoka-quantic-v1`) son del diseño del
21/10, con Ironwood y Halo 2. Esa red no arrancó nunca y estos archivos no la
describen. El código de Orchard todavía los incluye, así que quedan donde
están.

## Lo que entra después, por altura

Ninguno de estos puntos frena la mainnet. Se agregan después por altura,
probados antes en la testnet:

- la comisión según la ocupación del bloque;
- la poda de pruebas debajo de un checkpoint, y más adelante la agregación;
- el retiro de los checkpoints del equipo, con un criterio público.
