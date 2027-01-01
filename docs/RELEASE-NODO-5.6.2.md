# Nodo y ZSilent 5.6.2: lo que quedaba de la revisión del bug bounty

**Publicada el 29/12/2026** sobre `main` (`138a00b1`). Sale de revisar los
reportes cifrados que faltaban leer. Los premios y las causas están en privado.

**No cambia el consenso, el protocolo P2P ni el formato de la base.** Convive
con la `5.6.0` y la `5.6.1`: cada uno actualiza cuando quiere.

## Qué trae

- **API pública, envíos (`stark_api.rs`, `admit_public`):** el cuerpo del pedido
  se lee antes de tomar el permiso de escritura, con su plazo y su tope. Antes,
  dos subidas que no terminaban nunca ocupaban los dos permisos un minuto cada
  una, y ninguna billetera web podía pagar. Es el mismo cambio que el protocolo
  entre nodos ya tenía desde la `5.6.0` (`ZQ-07`).
- **API pública, búsqueda de pagos (`locate`):** un id que el índice no tiene ya
  no hace leer y decodificar los últimos 720 bloques. Se buscan solo los bloques
  que el índice todavía no cubre. Si el índice quedó en una rama que ya no es la
  buena, se busca en todos, como antes.
- **Transporte por flujo, el del Modo Tor (`stream_transport.rs`):** el saludo
  lleva un token distinto para cada destino. Con uno solo para todos, un nodo
  al que se había llamado podía repetirlo en otro, quedarse con las respuestas y
  saber que las dos sesiones eran del mismo nodo.
- **Textos:** la clave de vista entrante permite a quien la tiene marcar un pago
  **propio** como vuelto (`CLAVE-DE-VISTA-ENTRANTE.md`).

## Verificación

- Las dos pruebas nuevas de la API fallan con el código de la `5.6.1` y pasan
  con el arreglo; otra comprueba el token por destino.
- `quantic::`, `network::` y `state::`: **481 bien, 0 fallas**, 4 a mano.
- Con los programas de verdad y cuatro subidas trabadas en un nodo local, la
  `5.6.1` contesta `503` a los 5,01 s a quien quiere pagar bien; la `5.6.2`
  contesta en 0,02 s.
- Nodos desde cero contra el ensayo de la mainnet, con las 13 huellas de
  bloque comparadas contra la API pública: Windows directo en 43 s, Windows
  solo por Tor en 94 s y Linux en 71 s.
- Por Tor, un binario **sin el génesis compilado** no toma el checkpoint en la
  misma sesión en que bajó la cadena: lo rechazó antes de conocer el bloque 1
  y no lo vuelve a pedir (`relay.refused`, en `exchange_checkpoint`). Lo toma
  al reconectar o cuando sale uno más nuevo. La `5.6.1` hace lo mismo. Con el
  génesis compilado, que es como sale la mainnet, no pasa.
- El RPC para exchanges y la prueba de navegador de la billetera web pasan
  contra nodos `5.6.2`.
- ZSilent `5.6.2` con este nodo: 137 pruebas en la testnet y 145 en la rama de
  la mainnet, sin fallas. Los dos MSI, abiertos sin instalar, traen el
  `zoka.exe` y el `zokahd.exe` de la tabla.

## Archivos y SHA-256

| Archivo | SHA-256 |
| --- | --- |
| `zoka-5.6.2-linux-x64` | `172f942f887ac6c60f49defe2feedb0be81c538ca715595b273d68eb5b5404c0` |
| `zoka-cli-miner-5.6.2-linux-x64.tar.gz` | `1dec34affcfd827740f8945fdd5c8d7c3aee3d96ba410ec35c73b0f5d70ac546` |
| `zoka-cli-miner-5.6.2-windows-x64.zip` | `4080f0055e61f46512a51d4f04f0072871f53dd80afe6d7473f3e779fc644a4f` |
| `ZSilent-Core-5.6.2.msi` (repo zsilent-core) | `8e811de963f6c3ea0bcf65b105fbacdbc8719b59f814071759128c8c7b1b7a5d` |
| `zoka.exe` (adentro del ZIP y del MSI) | `5e33c7080ce66b48a4c2f2a8001c142431dffd8d076e078706cf8f0b754065bb` |
| `zokahd.exe` (adentro del MSI) | `e5f1aea3f165c8f2d9230150c7fdf847a038ce80a7479ac3b1245292c4c9f129` |

Llevan `SHA256SUMS.txt.sig` (Ed25519 + ML-DSA-65, clave `61c2afa5…63ed5c99`) y
`SHA256SUMS.txt.slh-dsa.sig` (SLH-DSA-SHA2-128s, clave `cb389e36…4ac65bc7`).

## Compatibilidad y vuelta atrás

- Paso directo desde `5.6.0` o `5.6.1`, sin migración de base.
- En los VPS queda el binario anterior en `/usr/local/bin/zoka-5.6.0`; el del
  pool, en `zoka-pool.5.6.0`, y el del ensayo, en `zoka-mainnet-ensayo.5.6.1`.

## Publicada

- **Nodo:** tag `v5.6.2` = `138a00b1`, seis archivos con la misma huella que
  los locales.
- **ZSilent:** tag `v5.6.2` = `a10e74c` en `zsilent-core`. La rama de la
  mainnet (`envio-multiple-561-mainnet`) quedó en `2fb687c`.
- **VPS:** semillas, pool de la testnet y ensayo de la mainnet en `5.6.2` desde
  el 29/12. Buscar en `api.zokascan.cc` un pago que no existe pasó de 3,3 s a
  menos de 1 s (0,07 s medidos adentro del VPS).
- **zoka.network** (`be2b1f1`) y la PC, en `5.6.2`.
- GitLab no se pudo actualizar: la cuenta sigue bloqueada.
