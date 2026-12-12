# Nodo 5.3.0: el coinbase de varias salidas llega a la testnet

**Armada en la PC el 12/12/2026, sin publicar.** Es la fase 2 del mapa de la
mainnet ([HOJA-MAINNET.md](HOJA-MAINNET.md)). El 12/12 el usuario adelantó
la altura al bloque 25.000, así que se publica cerca del 14/12, con su OK.

Es una **actualización de red por altura**: la testnet sigue siendo la misma
cadena, y desde el bloque **25.000** (cerca del 16/12) acepta una regla nueva.

## Qué trae para la testnet

- **Coinbase de varias salidas desde el bloque 25.000**
  (`ledger::TESTNET_COINBASE_OUTPUTS_HEIGHT`). Desde ahí, la recompensa de un
  bloque puede pagarles a hasta 64 direcciones: un pool les paga a sus
  mineros en el bloque mismo, sin una transacción aparte.
  - Si hay varias salidas, cada una vale algo.
  - Entre todas suman exactamente el subsidio más las comisiones.
  - Cada una madura 60 bloques, como cualquier recompensa.
  - Antes del 25.000 no cambia nada.
- **`--share-to DIRECCIÓN:PESO` en el Stratum** (`quantic-pq-node serve`, se
  repite hasta 64 veces). Cada bloque que se mina por ese Stratum se reparte
  entre esas direcciones según el peso, sea cual sea el login de XMRig. Se
  pueden usar direcciones completas, o cortas que el nodo conozca. Antes de
  la altura, la primera se lleva todo. Es lo que necesita un pool chico para
  pagarles a sus miembros en el bloque mismo.
- **La frase de recuperación se lee igual en todas las apps.** Pasa a
  minúsculas y queda un espacio entre palabras (`wallet::normalize_phrase`).
  Antes, `quantic-pq-wallet` (ZSilent y el RPC) y `wallet-restore`
  rechazaban una frase con la primera palabra en mayúscula, como la escribe
  el teclado de un teléfono. La billetera web ya la aceptaba.
- **El error `-32003` del RPC** dice «the destination is not a testnet
  address». Antes decía el texto de la línea de comandos («--to is not a
  testnet v2 address»).
- **`ZOKA_PRE_GENESIS=yes`:** el nodo de una billetera (ZSilent Mainnet) se
  puede sumar a un ensayo de la mainnet, solo mientras el génesis no esté
  fijo.

## Quién tiene que actualizar antes del bloque 25.000

Un nodo anterior a la 5.3.0 rechaza el primer coinbase compartido y se queda
atrás desde ese bloque. Tienen que estar en la 5.3.0:

- las semillas (VPS 1 y 2) y el explorador;
- **ZSilent**, que trae su propio nodo: ZSilent Testnet 5.3.0;
- los exchanges con su nodo (Bitnex en el ensayo);
- quien mine con la CLI o con XMRig contra su propio nodo.

ZKAPriv y la billetera web **no** necesitan actualizarse. Leen cada salida del
coinbase con el código de hoy, y una prueba gasta una parte de un coinbase
compartido con ese código (`light::a_light_wallet_spends_its_share_of_a_shared_coinbase`).

## La mainnet, todavía cerrada

El código de la mainnet sigue en `pre-genesis`, sin semillas. Lo nuevo:

- **Hora de apertura**
  (`economics::QUANTIC_PQ_MAINNET_OPENING`, regla de consenso):
  - ningún bloque después del génesis puede tener una hora anterior;
  - se fija con el hash del génesis (`mainnet-genesis.py --opening`);
  - en los ensayos se pasa con `ZOKA_MAINNET_OPENING`.
- **Coinbase de varias salidas desde el bloque 2.**
- **Vectores de direcciones** ([MAINNET-VECTORES.md](MAINNET-VECTORES.md)).

## Compatibilidad

- Hasta el bloque 25.000, la 5.3.0 convive con la 5.2.0 y la 5.1.x: la cadena
  es la misma y nadie arma bloques que una de ellas rechace.
- Desde el primer coinbase compartido, solo la 5.3.0 sigue la red. No hay que
  contar con que nadie mine uno: la regla es pública desde la release.
- La base de datos no cambia: una base de la 5.2.0 sigue con la 5.3.0, y se
  puede volver atrás antes del 25.000 sin borrar nada.

## Verificación (12/12)

| Verificación | Resultado |
| --- | --- |
| Pruebas de consenso del nodo (`quantic::`, `state::`, `checkpoint_authority::`, `mining::`) | 342 aprobadas, 3 ignoradas (Tor y la prueba de WebAssembly) |
| Billetera, RPC y CLI del nodo | 18 aprobadas, con los vectores de la mainnet |
| `zoka-pq-pool` (release, altura 25.000) | 70 aprobadas, 3 ignoradas |
| Stratum y `--share-to` (`stark_stratum::`, `stratum::`, `share_to`) | 6 aprobadas: en regtest, un bloque minado por XMRig paga 9 y 3 a dos direcciones desde la altura de la actualización |
| Pruebas completas del nodo (`cargo test --lib --features quantic-pq`) | 1.139 aprobadas, 10 ignoradas (las mismas que en la 5.2.0) |
| Testnet de cero con la 5.3.0 | 21.994 bloques en 24 min 53 s; el hash del 21.994 es el de ZokaScan |
| Base de la 5.2.0 seguida con la 5.3.0 | la 5.2.0 hasta el 6.000 y la 5.3.0 hasta el 22.007: hash `64b8f074…`, el de ZokaScan |
| Linux 5.3.0 (Debian 11 aislado en WSL) | compilado en 16 min; pide glibc 2.30; 200 bloques de la testnet, con el 200 igual al de la red |
| El binario final de Windows sobre la base de la 5.2.0 | siguió hasta el 22.032, igual a ZokaScan |
| `--share-to` en un nodo real de la testnet | con dos direcciones (pesos 3 y 1), el Stratum le dio a un login cualquiera un trabajo para el 22.034, sin errores |

## Paquetes locales

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` 5.3.0 | `cf0159188ffc90bffb8f2229934286b14c513ffec0f354c1f00af992cfe56f7f` |
| `zokahd.exe` 5.3.0 | `25ba2f2bf7d08cdf83bd8f2d5cc440cffff8c798d21ccce17a5af2dbd2cb2979` |
| `zoka-5.3.0-linux-x64` | `afd8eb8168bae8dabec8825a08f773b0ade3604d6e5d545e3277f1c3446bde80` |
| `zoka-cli-miner-5.3.0-linux-x64.tar.gz` | `c8f89e1ca593565dc4b596b8a19749ad25776dbbe75f8b8d0d4382b9c90d1999` |
| `zoka-cli-miner-5.3.0-windows-x64.zip` | `7d1dc5da996d801ab44618f19017fda7b11032edde505a591ab7975ab3c18320` |

Los paquetes llevan esos mismos binarios. Los tres archivos de la release y
`SHA256SUMS.txt` están en `target/cli-miner/5.3.0/publish/`. La firma
(`SHA256SUMS.txt.sig`) se hace el día de publicar.

## Despliegue (pide el OK del usuario)

Todo antes del bloque 25.000. El 12/12 a las 15:19 UTC la testnet estaba en el
22.033, con 118 s por bloque en los últimos 1.000: el 25.000 llega cerca del
16/12 a las 14:00, hora argentina. Si la publicación pasa del 15/12, se rearma
con una altura más tarde.

El primer coinbase compartido no sale solo en el 25.000: lo mina la PC con
`--share-to`, después de comprobar que los VPS, el explorador y Bitnex ya
están en la 5.3.0. Un nodo viejo recién se queda atrás con ese bloque.

1. `main` y la etiqueta `v5.3.0` en GitHub y GitLab. La release va primero
   como borrador y después publicada, con las sumas firmadas (clave
   `61c2afa5…`). La firma se hace ese día.
2. Los dos VPS con `scripts\vps-actualizar-binario.ps1`, de a uno.
3. zoka.network, rama `nodo-5.3.0` de zokaweb (con vista local): descargas del
   nodo y de ZSilent en la 5.3.0, el `--share-to` en la guía de Stratum, el
   aviso de actualizar antes del 25.000, la hoja de ruta con la mainnet en
   febrero de 2027 y los papers 2.9.
4. ZSilent Testnet 5.3.0, con este nodo.
5. El nodo de Bitnex.
6. La PC, con su pedido: ZSilent Testnet 5.3.0 instalada. Hoy corre ZSilent
   5.1.8, con el nodo 5.1.6 y la clave 0 de la autoridad. Sin actualizar, se
   queda atrás en el primer coinbase compartido, y la autoridad firma con los
   dos VPS.
7. Aviso en Discord, que lo manda el usuario: el que tenga un nodo propio
   actualiza antes del bloque 25.000.

## Activación (12/12, con el OK del usuario)

1. **Nodo:** `main` = `cec59a96` en GitHub y GitLab, con la etiqueta `v5.3.0`.
   La release está publicada como la última, con los tres archivos,
   `SHA256SUMS.txt` y su firma. Se bajó de vuelta y las sumas y la firma
   verifican con la 5.3.0 y con la 5.2.0. La 5.2.0 lleva la nota
   «Superseded».
   - Antes de subir, el README, la guía para exchanges y
     `EXTERNAL-REVIEW.md` pasaron a «mainnet en febrero de 2027», sin esperar
     una revisión externa.
2. **VPS 1 y 2: de la 5.2.0 a la 5.3.0** con el script, de a uno; los dos
   volvieron como autoridad. Después, el checkpoint 22.044 con la punta en
   22.047. ZokaScan dice 5.3.0.
3. **ZSilent 5.3.0** publicada como la última (`main` = `fef185e` de
   zsilent-core, etiqueta `v5.3.0`), con el MSI firmado y verificado al
   bajarlo. La 5.1.8 lleva la nota «Superseded».
4. **zoka.network** `3f5bbbe`, en GitHub y GitLab. El bundle en vivo es
   `index-C9vskpwH.js`, el mismo que el local. Trae la mainnet en febrero de
   2027, las descargas 5.3.0, el `--share-to` y los papers 2.9.
5. **Bitnex:** `8ca0bd9` apunta su nodo a `bin-5.3.0`, el binario de la
   release firmada. El proyecto estaba a mitad de una mudanza entre
   `D:\exchange` y `C:\Users\mderramus\exchange`, y eso no se tocó.

Falta, del usuario: instalar ZSilent 5.3.0 en la PC (clave 0 de la autoridad)
antes del 25.000 y mandar el aviso de Discord
(`discord-bot/notice.release-5.3.0.json`). Después del 25.000, la PC mina el
primer coinbase compartido con `--share-to`.
