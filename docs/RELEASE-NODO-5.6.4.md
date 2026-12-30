# Nodo y ZSilent 5.6.4: el pago que se manda despacio

**Publicada el 30/12/2026** sobre `main` (`3a1fce77`). Arregla un error
nuestro, que entró con la `5.6.0`: el nodo le daba muy poco tiempo a un pago
que llega por una conexión lenta.

**No cambia el consenso, el protocolo P2P ni el formato de la base.** Convive
con todas las `5.6.x`. El límite que cambia es el del nodo que **recibe**, así
que conviene actualizar primero semillas, pools y nodos con el puerto abierto.

## Cómo apareció

El 29/12, probando `ZKAPriv 4.2.8` contra el ensayo de la mainnet, un pago de
250 monedas en tres transacciones quedó a medias: las dos primeras entraron y
la tercera no. El teléfono estaba a 340 ms de las semillas, y ese rato tardó
13, 30 y más de 33 segundos en mandar cada una (unos 0,83 MB).

La `5.6.0` había puesto un plazo por subida para cerrar el hallazgo ZQ-07 del
bug bounty (conexiones que anuncian un pedido y no lo mandan): 10 segundos más
uno por cada 32 KB. A un pago le tocaban unos 33. Con mala señal, un enlace de
subida flojo o un circuito de Tor malo, no alcanza.

No se perdió ninguna moneda: el teléfono dejó reservado lo que gastaba esa
transacción y lo devolvió solo al vencer el pago, a los 30 bloques.

## Qué trae

- **Más tiempo para una subida lenta (`MIN_BODY_RATE`, en `stark_net.rs`):** 10
  segundos más uno por cada 8 KB, con el tope de 120 de siempre. A un pago le
  tocan unos 110. Esperar más no le regala nada a un atacante: el cuerpo se lee
  antes de tomar un permiso de trabajo, paga su memoria a medida que llega, y
  el que se anunciaba como bloque ya tenía los 120 segundos.
- **La misma transacción, otra vez (`stark_mobile::deliver`):** lo usa el motor
  del teléfono desde `ZKAPriv 4.2.8`. Si la conexión se corta en el camino o un
  nodo rechaza el pago, la misma transacción sale por otro, hasta tres veces y
  con las semillas primero. Repetirla no hace daño: tiene un solo id y sus
  notas se gastan una vez. Si un intento anterior había llegado, el nodo
  contesta que ya la tiene y cuenta como enviada.
  - También separa «pudo haber llegado» de «ningún nodo contestó». En el primer
    caso las monedas quedan reservadas, como hasta ahora; en el segundo no
    salió nada del teléfono y vuelven al saldo en el momento.

La API HTTP pública no cambia: su plazo de 60 segundos por subida alcanza con
14 KB por segundo, y la billetera web ya reintenta sola.

## Verificación

- La batería completa del nodo, compilada como release: **1.263 bien, 0
  fallas** y 10 que se corren a mano. Dos son nuevas:
  - un pago mandado a 10 KB por segundo durante 20 segundos se lee entero y se
    contesta (con la `5.6.3` tenía 16);
  - un pago que se pierde a mitad de camino, o que un nodo rechaza, sale de
    nuevo por otro; si ya había llegado, cuenta como enviado; y si no contesta
    nadie, no queda como «pudo haber salido».
- **En un teléfono de verdad** (`ZKAPriv 4.2.8`, `armeabi-v7a`), contra el
  ensayo de la mainnet con los dos VPS en `5.6.4`, el 30/12:

  | Prueba | Resultado |
  | --- | --- |
  | Pago normal, conexión directa | prueba en 8,1 s, aceptado unos 7 s después; bloque 306 |
  | Nodo reiniciado con la subida por la mitad | a los 7 s la misma transacción salió por el otro VPS; aceptada 15 s después del corte y una sola vez, en el bloque 309 |
  | Nodo congelado (`kill -STOP`) en medio de la subida | a los 120 s la app lo dejó, salió por el otro y quedó aceptado a los 2 min 16 s; bloque 312 |
  | Sin Wi-Fi ni datos | a los 2 min 10 s avisó «Could not send» y el saldo quedó libre, sin nada reservado |
  | El mismo monto, después y por Tor | aceptado en 52 s en total; bloque 321 |
  | 250 monedas en tres transacciones, cortando la tercera (lo que había fallado) | salió de nuevo a los 8 s por el otro VPS; las tres en el bloque 324: 95,9992 + 58,0016 + 95,9992 |
- Nodos desde cero contra el ensayo de la mainnet, con las 13 huellas de
  bloque comparadas contra la API pública: Windows en 77 s y Linux en 71 s, con
  otras compilaciones corriendo en la PC. Solo por Tor, 297 bloques en unos 150
  s; reabierto, siguió el checkpoint 294 en 16 s.
- El RPC para exchanges pasa contra un nodo `5.6.4`.
- ZSilent `5.6.4` con este nodo: 137 pruebas en la edición de la testnet y 145
  en la de la mainnet, 0 fallas. Los dos MSI, abiertos, llevan estos mismos
  `zoka.exe` y `zokahd.exe` y Tor `0.4.9.14`.

## Archivos y SHA-256

| Archivo | SHA-256 |
| --- | --- |
| `zoka-5.6.4-linux-x64` | `46e7364520d166c84e48bd6bd96b246ab4378d606544ff7a560d49b03887194c` |
| `zoka-cli-miner-5.6.4-linux-x64.tar.gz` | `86fc0bd3f2a5b537cd62f24ed573427f67cc4c579f9109e3de615e1c9fb695bf` |
| `zoka-cli-miner-5.6.4-windows-x64.zip` | `a4a319078d18d244557cf598214c868a2535d2eb499a32e43e8804d3b1f94abc` |
| `ZSilent-Core-5.6.4.msi` (repo zsilent-core) | `2f0fcd160fa3d4f21e5f61e95576772403e9ba47ebae2feb9ff2032ab95b8aab` |
| `zoka.exe` (adentro del ZIP y del MSI) | `365767bb07d81e5802d290a20da9d3e6230c26e25a8ad5f2e31b21c1028212a4` |
| `zokahd.exe` (adentro del MSI) | `51e8e97e38dd5766d0ef7de970e492a88518d020c6c2197c7041488e4450cea5` |

Llevan `SHA256SUMS.txt.sig` (Ed25519 + ML-DSA-65, clave `61c2afa5…63ed5c99`) y
`SHA256SUMS.txt.slh-dsa.sig` (SLH-DSA-SHA2-128s, clave `cb389e36…4ac65bc7`).

## Compatibilidad y vuelta atrás

- Paso directo desde cualquier `5.6.x`, sin migración de base.
- En los VPS queda el binario anterior en `/usr/local/bin/zoka-5.6.3`; el del
  pool, en `zoka-pool.5.6.3`, y el del ensayo, en `zoka-mainnet-ensayo.5.6.3`.

## Publicada

- **Nodo:** tag `v5.6.4` = `3a1fce77`, seis archivos con la misma huella que
  los locales.
- **ZSilent:** tag `v5.6.4` = `8ca29e8` en `zsilent-core`. La rama de la
  mainnet (`envio-multiple-561-mainnet`) quedó en `b676b11`.
- **ZKAPriv:** tag `v4.2.8` = `0dae2f0` en `zkapriv`, con el motor de esta
  versión.
- **VPS:** semillas, pool de la testnet y ensayo de la mainnet en `5.6.4` desde
  el 30/12. El pool conservó su cuenta (2.061 bloques).
- **La PC**, con ZSilent `5.6.4` desde el 30/12.
- **zoka.network** apunta a estas versiones desde el 30/12.
- GitLab no se pudo actualizar: la cuenta sigue bloqueada.
