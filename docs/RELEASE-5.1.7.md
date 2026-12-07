# ZSilent 5.1.7: su nodo en su propio puerto, con el nodo 5.1.5

**Publicada el 7/12/2026** (zsilent-core `v5.1.7` = `60b86bb`, Latest, firmada),
el mismo día que el nodo 5.1.5 ([RELEASE-NODO-5.1.5.md](RELEASE-NODO-5.1.5.md)).
No es una actualización de red: billeteras, direcciones y saldos quedan como
estaban.

## Por qué

El 6/12 el nodo de Bitnex, el exchange de prueba del usuario en la misma PC,
arrancó con la API en el 9140, el puerto de ZSilent. Hasta la 5.1.6, ZSilent
lanzaba su nodo igual en ese puerto. Ese nodo se caía al no poder escuchar y,
después de cinco reintentos, quedaba en error. Mientras tanto, la pantalla
mostraba lo que respondiera en el 9140: el nodo de Bitnex, atrasado, toda la
noche.

## Qué trae

- **`LocalApiPort`** elige el puerto en cada arranque del nodo, también en los
  reinicios automáticos.
  - Usa el configurado (9140) si está libre.
  - Si no, el primero libre del 9141 al 9169, sin el 9150 y el 9151 del Tor
    Browser. Si todo ese rango está ocupado, uno que elige el sistema.
  - «Libre» quiere decir dos cosas: nadie atiende ahí (así se ve también a un
    programa que escucha en 0.0.0.0) y ZSilent puede escuchar ahí.
- **La app sigue al nodo:** `ZokaNetworkConfig.LocalRpcUrl` devuelve el puerto
  en el que se lanzó. Lo usan el cliente de la pantalla (que lee la dirección en
  cada pedido), las billeteras y el entorno de los comandos.
- **Nunca un nodo ajeno:** la app lee `/status` solo mientras vive el nodo que
  lanzó ella.
- **Aviso:** si se mudó, el tablero lo muestra en «Active alerts» («Node moved
  to another port») y el registro del nodo también. Es informativo: el nodo
  anda bien en el otro puerto, así que la salud del tablero no baja.
- **Nodo 5.1.5:** `/status` con `in_step` y `network_height`, y la billetera
  para exchanges al día con la red.

## Publicado y probado

| Qué | Estado |
| --- | --- |
| Release | zsilent-core `v5.1.7` = `60b86bb`, Latest, firmada con la clave `61c2afa5…`; bajada de nuevo, hash y firma OK. La 5.1.6 quedó marcada «Superseded» |
| zoka.network | `d9c3121`, en vivo (`index-DSXH5Aoj.js`), descarga la 5.1.7 |
| Pruebas | ZSilent: 112, entre ellas 7 nuevas de `LocalApiPort` (con sockets reales) y la del aviso del tablero. Con nodo real (`ZSILENT_V2_E2E_ZOKA`, 2 pruebas): un servidor ajeno ocupó un puerto y el nodo de ZSilent arrancó en el siguiente (49508 → 49509); la billetera leyó su saldo ahí y el ajeno siguió intacto |
| PC | Instalada a las 10:18 con `msiexec /passive` desde el MSI bajado y verificado. Su nodo quedó en el 9140, que estaba libre, sin mudanza; Stratum en el 3333 y autoridad cargada. Bloque 18.340, igual que la red (`in_step: true`), 4 pares de salida y 4 de entrada, checkpoint 18.330. El nodo de Bitnex, en el 9170, también en el 18.340 |

## El faucet, el mismo día

El usuario pegó en el faucet la dirección de depósito que le dio Bitnex
(`zqtesti2…`) y el faucet la rechazó: solo aceptaba direcciones cortas.

Desde el 7/12 las acepta (zokafaucet `2c7e73d`, en el VPS 1 y en Cloudflare
Pages):

- les paga tal cual, así el exchange acredita al cliente correcto;
- cuenta todo el exchange como una sola billetera, un pedido por día, porque los
  códigos de cliente se inventan gratis.

Se probó en vivo con un token falso: la dirección de Bitnex llega hasta la
verificación de Cloudflare, y una `zqtesti2…` inventada da 400.

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `ZSilent-Core-5.1.7.msi` | `dabd1386d9a43346547ea17f07adb62dffa4e102a4fff136c76fa503a340d021` |
| `zoka.exe` 5.1.5 | `07b3d02b953cd6184376450975770e88a32d7d5faab7373294c1d3b81cdcf041` |
| `zokahd.exe` 5.1.5 | `d7fdf528940daaf9badfed08330dafa3a0152072db585b3bdab75dbee57c8625` |

Tor 0.4.9.14. Firmados con la clave de releases `61c2afa5…`.
