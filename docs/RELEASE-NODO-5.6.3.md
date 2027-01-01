# Nodo y ZSilent 5.6.3: el reparto del pool y el bloque rechazado

**Publicada el 29/12/2026** sobre `main` (`5bb37cbe`). Cierra los dos hallazgos
que faltaban de la revisión del bug bounty. Los premios y las causas
están en privado.

**No cambia el consenso, el protocolo P2P ni el formato de la base.** Convive
con la `5.6.0`, la `5.6.1` y la `5.6.2`. El que opera un pool tiene que
actualizar **antes de tener más mineros que salidas por bloque**; los demás,
cuando quieran.

## Qué trae

- **El reparto del pool (`plan`, en `stark_pool.rs`):** cada bloque paga lo que
  a cada minero se le va a deber (lo anotado más su parte de ese bloque), de
  mayor a menor. Antes, con más mineros que salidas, lo que no entraba se
  repartía por peso entre los más pesados: cobraban la parte de los chicos y
  podían irse con ella. La regla completa y lo medido están en
  [QUANTIC-POOL-DE-MINERIA.md](QUANTIC-POOL-DE-MINERIA.md), sección del
  29/12/2026.
  - El que dejó de minar cobra primero y entero desde 0,1. `--pool-min-payout`
    pasó de 1 a 0,1 y ya no frena a quien está minando.
  - La cuenta guardada no cambia de formato: los bloques siguientes saldan lo
    que había.
- **El bloque rechazado (`stark.rs` y `stark_net.rs`):** un bloque con prueba de
  trabajo buena y contenido inválido no se guarda, así que cada vez que un par
  lo mandaba de nuevo se verificaban otra vez sus pruebas con el estado
  tomado. Ahora el nodo se acuerda 10 minutos (64 como mucho) y lo devuelve
  antes de tomar el estado. La huella que recuerda cubre la cadena, el padre,
  la raíz de estado y todos los bytes de las transacciones: un bloque rechazado
  nunca puede hacer pasar por malo a otro.

## Verificación

- La batería completa del nodo, compilada como release: **1.261 bien, 0
  fallas** y 10 que se corren a mano.
- **El reparto:** seis pruebas nuevas o rehechas. Además, un pool `5.6.3` de
  verdad contra el ensayo de la mainnet, con cuatro XMRig y dos salidas por
  bloque: cada bloque repartió entera su recompensa, las cuentas sumaron cero
  en todo momento y la red aceptó los bloques.
- **El bloque rechazado:** una prueba con un bloque de un solo pago. La primera
  vez tarda 179 ms; reenviado, 37 ms, lo que cuesta comprobar su prueba de
  trabajo.
- Nodos desde cero contra el ensayo de la mainnet, con las 13 huellas de
  bloque comparadas contra la API pública: Windows directo en 46 s, Linux en
  57 s y Windows solo por Tor en unos 150 s (con otras compilaciones corriendo
  en la PC). Por Tor, el binario sin el génesis compilado toma el checkpoint
  recién al reconectar, igual que la `5.6.1` y la `5.6.2`.
- El RPC para exchanges pasa contra un nodo `5.6.3`.
- ZSilent `5.6.3` con este nodo: 137 pruebas en la edición de la testnet y 145
  en la de la mainnet, 0 fallas. Los dos MSI, abiertos, llevan estos mismos
  `zoka.exe` y `zokahd.exe` y Tor `0.4.9.14`.

## Archivos y SHA-256

| Archivo | SHA-256 |
| --- | --- |
| `zoka-5.6.3-linux-x64` | `2a78254987ea7563bc2395a96df94852cf5fb3f87e0e759a9eefb871e64889ff` |
| `zoka-cli-miner-5.6.3-linux-x64.tar.gz` | `9c9a9ecfcbe43331cacf1b1bcad0236b97d91319c7cb5c2aa4f82fcc4fde8dee` |
| `zoka-cli-miner-5.6.3-windows-x64.zip` | `27dfc2a581ce579aeb7adc95c1e17eb808daad5688059dd66609571659b50aa3` |
| `ZSilent-Core-5.6.3.msi` (repo zsilent-core) | `8e261629ea77cb57dde4f2b100d6af5de3a2de9e5b31e8d03320efdc90048ffb` |
| `zoka.exe` (adentro del ZIP y del MSI) | `da064a4719d5aa0037f6e78d84a52a8bbb186b46ce3d357c365530a32cb57799` |
| `zokahd.exe` (adentro del MSI) | `0e599e115233601fdd2a0e9a40bb5403672cebf61e506e5789ddf2beef274855` |

Llevan `SHA256SUMS.txt.sig` (Ed25519 + ML-DSA-65, clave `61c2afa5…63ed5c99`) y
`SHA256SUMS.txt.slh-dsa.sig` (SLH-DSA-SHA2-128s, clave `cb389e36…4ac65bc7`).

## Compatibilidad y vuelta atrás

- Paso directo desde cualquier `5.6.x`, sin migración de base.
- Volver al nodo anterior tampoco toca la cuenta del pool: es la misma. Vuelve
  la regla de reparto vieja.
- En los VPS queda el binario anterior en `/usr/local/bin/zoka-5.6.2`; el del
  pool, en `zoka-pool.5.6.2`, y el del ensayo, en `zoka-mainnet-ensayo.5.6.2`.

## Publicada

- **Nodo:** tag `v5.6.3` = `5bb37cbe`, seis archivos con la misma huella que
  los locales.
- **ZSilent:** tag `v5.6.3` = `4f2a952` en `zsilent-core`. La rama de la
  mainnet (`envio-multiple-561-mainnet`) quedó en `0478c2d`.
- **VPS:** semillas, pool de la testnet y ensayo de la mainnet en `5.6.3` desde
  el 29/12. El pool conservó su cuenta (2.061 bloques) y su página explica la
  regla nueva.
- **La PC**, con ZSilent `5.6.3` desde el 29/12.
- **Teléfono:** lo que cambió la `5.6.3` (el pool y la recepción de bloques de
  un nodo) no corre en el teléfono. ZKAPriv `4.2.8` sale con el motor de la
  [`5.6.4`](RELEASE-NODO-5.6.4.md), que nació de la prueba de esa versión en
  un teléfono de verdad.
- GitLab no se pudo actualizar: la cuenta sigue bloqueada.
