# Prueba de carga de la testnet, 13/12/2026

Pedido del usuario: ver cómo responden los pagos y cómo sale el mempool con
muchos pagos juntos. Este documento junta lo que se midió, **lo que falló y hay
que arreglar** (sección 3) y cómo repetir la prueba. Si Claude se corta, sigue
desde la sección 3.

## 1. Cómo se hizo

- **Red:** Zoka Quantic Testnet v3, alturas 22.914 a 22.950, nodo 5.3.0
  (`target/release/zoka.exe` de la release).
- **Nodo de prueba en la PC:** base copiada de la de ZSilent
  (`%APPDATA%/Zoka/.zoka/quantic-testnet-v3/node/db`) con ZSilent cerrado,
  **identidad nueva** (no la de seed1) y API en `127.0.0.1:9195`. Script:
  [scripts/prueba-carga/nodo-prueba.sh](../scripts/prueba-carga/nodo-prueba.sh).
- **32 billeteras de prueba** (`fuente`, `w01`…`w31`), sin valor, con la
  wallet de línea de comandos (`zoka quantic-pq-wallet`). Programa:
  [scripts/prueba-carga/carga.py](../scripts/prueba-carga/carga.py)
  (`crear`, `saldos`, `arbol N`, `rafaga MONTO PARALELO`). Por cada pago
  registra el tiempo de prueba STARK + envío, cuándo entra al mempool y en qué
  bloque queda; mira el mempool del nodo local cada 1 s y el del VPS
  (`api.zokascan.cc`) cada 5 s.
- **Fondos:** 10 ZKA que el usuario mandó desde ZSilent a la fuente (el faucet
  ya le había dado los de hoy). Se repartieron en árbol: una billetera Zoka
  tiene **un solo pago pendiente a la vez**, así que la fuente no puede pagarle
  a 31 de una; cada ronda duplica las billeteras con saldo (1, 2, 4, 8, 16).
- **Minería:** el usuario tenía XMRig minando desde ZSilent en la misma PC
  (4 núcleos, i5-6400), para sumar potencia. Eso hizo los bloques rápidos y
  compitió por la CPU con las pruebas STARK.

El faucet no sirvió para esta prueba, y no hay que «arreglarlo» para esto:
pide Turnstile en cada pedido y paga **de a un pago por bloque** (su worker
espera que el anterior se mine), con tope de 400 ZKA por día. Nunca pone más
de un pago suyo en el mempool.

## 2. Resultados

| Prueba | Pagos | En paralelo | Prueba + envío (mín / mediana / máx) | Resultado |
| --- | --- | --- | --- | --- |
| Ronda 1 | 1 | 1 | 1,8 s | bloque 22.915, 66 s en el mempool |
| Ronda 2 | 2 | 2 | 1,5 / 2,5 / 2,5 s | los dos en el 22.917 |
| Ronda 3 | 4 | 4 | 1,9 a 3,9 s | los cuatro en el 22.920 |
| Ronda 4 | 8 | 4 | 1,7 / 2,7 / 4,0 s | los ocho en el 22.931 |
| Ronda 5 | 16 | 4 | 1,8 / 2,8 / 3,9 s | **los 16 en el 22.942: bloque lleno, 11,35 MB** |
| Ráfaga 1 | 32 | 32 | 4,9 a 49,6 s | **5 entraron, 27 rechazados por el nodo** (sección 3.1) |
| Ráfaga 2 | 32 | 4 | 1,8 / 4,1 / 6,3 s (dos tardaron 62 y 65 s) | **13 entraron, 19 rechazados** (18 por 3.1, 1 por 3.6) |
| Ráfaga 3 (arreglos) | 32 | 32 | 5,3 / 9,0 / 11,7 s | **32 de 32, bloques 23.108 y 23.109 (16 + 16)** |

Ráfaga 2 en detalle (bloques 22.951 a 22.957, archivo `rafaga-182553.json`):

- Los 11 primeros pagos entraron al mempool local entre 1,9 y 15,4 s.
- El **22.951** salió a los ~9 s **sin ninguno** (plantilla anterior a la
  ráfaga). El **22.952** salió 5 s después **con 1 solo** de los 11: lo minó
  un nodo que todavía no tenía los otros (ver 3.7). El **22.953** se llevó
  los 10 restantes.
- El mempool del VPS iba atrás: 3 cuando el local tenía 6 (5,8 s), 4 cuando
  tenía 9 (12 s), 10 recién a los 17,5 s.
- Los dos pagos lentos (w26 y w30) reintentaron contra el nodo ocupado más
  de un minuto; entraron a los 95 y 104 s y se minaron en el 22.957.
- El nodo de prueba no contestó `/status` en 45 de 221 muestras (20 %).

### Ráfaga 3: 32 a la vez con los arreglos (21:41, binario de `9f4f5ff8`)

Mismo nodo de prueba, ahora con el `zoka.exe` de la rama; las wallets
también. Archivo `rafaga-214132.json`.

| Medida | Ráfaga 1 (antes) | Ráfaga 3 (después) |
| --- | --- | --- |
| Pagos aceptados | 5 de 32 | **32 de 32** |
| Prueba + envío | 4,9 a 49,6 s | 5,3 / 9,0 / 11,7 s (mín / mediana / máx) |
| Todos en el mempool local | nunca | a los 16,6 s |
| `/status` sin respuesta | 19 de 141 (13 %) | **1 de 231** (un timeout) |
| Bloques | 22.946 y 22.948 | **23.108 y 23.109, 16 pagos cada uno** (11,9 MB) |

- **Propagación:** el nodo de ZSilent (detrás de NAT, todavía con la 5.3.0)
  tuvo 28 a los 24 s y los 32 a los 31 s; el VPS 1 llegó a 32 a los 48 s
  (5 a los 15 s, 12 a los 21 s, 24 a los 26 s). Ya no hubo bloque minado con
  el mempool a medias.
- El nodo de ZSilent, con la API vieja, contestó **503 a `/status` 12 veces**
  durante la ráfaga: es el comportamiento de antes (3.1) en un nodo sin
  actualizar, solo por el reenvío de los pagos.
- El 23.108 llegó 291 s después del 23.107 (la ráfaga esperó ~200 s): suerte
  del minado, la dificultad ya había subido a 16 bits. El 23.109, 56 s
  después, se llevó los otros 16.
- Ningún error en el registro del nodo. Poner al día las 32 wallets de a una
  antes de la ráfaga llevó 7 minutos (~13 s cada una, punto 3.4).

### Ráfaga 4: 32 a la vez con el reenvío inmediato (23:56, binario de `9c6bbea6`)

Igual que la 3, con el `zoka.exe` de `9c6bbea6` en el nodo de prueba (sha256
`af625ef9…`). Los VPS y el nodo de ZSilent siguen con la 5.3.0. Archivo
`rafaga-235627.json`. Poner al día las 32 wallets llevó 27 s (77 bloques).

| Medida | Ráfaga 3 | Ráfaga 4 |
| --- | --- | --- |
| Pagos aceptados | 32 de 32 | **32 de 32** |
| Prueba + envío (mín / mediana / máx) | 5,3 / 9,0 / 11,7 s | 5,5 / 10,4 / 12,1 s |
| Todos en el mempool local | 16,6 s | 17,6 s |
| **Todos en el nodo de ZSilent** (seed1, en la PC) | 30,9 s | **20,6 s** |
| Todos en `api.zokascan.cc` (nodo del VPS) | 47,9 s | 42,5 s |
| Bloques | 23.108 y 23.109 (16 + 16) | 23.187 y 23.188 (16 + 16) |

- **El nodo de ZSilent** tuvo los 32 tres segundos después del último pago
  local; en la ráfaga 3 fueron catorce. El nodo de prueba se los empuja
  apenas entran, sin esperar su ciclo.
- **El VPS casi no cambió:** la curva sube igual en las dos ráfagas (5, 12,
  18 a 24, 25 a 28, 30, 32 a razón de un pago por segundo). Eso ya no es la
  espera del ciclo: es la subida de la casa. Cada pago pesa 0,74 MB y el
  nodo los sube completos a cada semilla remota a la vez (seed2 y seed3, más
  un cuarto par): ~0,8 MB/s por par. Lo que falta lo pone el ciclo de 5 s del
  nodo del explorador, que sigue con la 5.3.0.
- `/status` local: 2 timeouts en 214 muestras, los dos justo al importar los
  bloques llenos (187,9 s y 249,8 s). El nodo de ZSilent (5.3.0) contestó
  503 9 veces. Registro de errores del nodo de prueba: vacío.
- Los bloques volvieron a tardar (~185 s el primero) por la suerte del
  minado con 16 bits de dificultad.

**Para después, con los VPS actualizados (propuesta, sin hacer):** que la
sesión vuelva a pedir la lista del par antes de cada subida cuando la vuelta
trae varios pagos (8 KB contra 0,74 MB). Así, lo que una semilla ya le pasó
a la otra por la red del centro de datos no se sube dos veces desde la casa.
Con las semillas en la 5.3.0 no cambiaría nada, porque ellas todavía
reenvían cada 5 s.

Lo que anduvo bien:

- **Cada pago que llegó al mempool se minó en el primer bloque que salió
  después**, salvo uno que llegó 1,4 s antes de un bloque y entró en el
  siguiente (normal: la plantilla del minero ya estaba hecha).
- **El tope de 16 pagos por bloque funciona:** el 22.942 tiene la coinbase y
  16 pagos (17 transacciones, recompensa 12,0032 = 12 + 16 × 0,0002).
- **El mempool del VPS sigue al local:** los pagos aparecen en
  `api.zokascan.cc` a los pocos segundos (muestreado cada 5 s).
- Ningún pago se perdió, ninguno se pagó dos veces, ningún error de la red.

### Ráfaga 5: 32 a la vez con la 5.3.1 publicada (14/12, 13:53)

Con la 5.3.1 en el nodo de prueba y en los dos VPS (publicada ese día; el
nodo de ZSilent sigue en la 5.3.0). Archivo `rafaga-135302.json`. Leer el
saldo de las 32 billeteras llevó 15 s.

| Medida | Ráfaga 4 | Ráfaga 5 |
| --- | --- | --- |
| Pagos aceptados | 32 de 32 | **32 de 32** |
| Prueba + envío (mín / mediana / máx) | 5,5 / 10,4 / 12,1 s | 5,6 / 9,4 / 12,0 s |
| Todos en el mempool local | 17,6 s | 15,9 s |
| Todos en el nodo de ZSilent | 20,6 s | 19,9 s |
| Todos en `api.zokascan.cc` (VPS 1, ahora 5.3.1) | 42,5 s | 41,8 s |
| Bloques | 23.187 y 23.188 (16 + 16) | 23.585 y 23.586 (16 + 16) |

- La red se portó igual que en la ráfaga 4, ahora con todos los nodos que
  reenvían en la 5.3.1. Ningún pago se perdió ni se repitió.
- El VPS sigue tardando ~42 s en tener los 32: la curva (2, 8, 14, 21, 26 y
  32 cada ~5 s) es la de la subida de la casa, ~0,74 MB por pago y por par.
  Con las semillas en la 5.3.1, la propuesta de arriba (pedir la lista del
  par antes de cada subida) ya tendría efecto: lo que una semilla le pasa a
  la otra en el centro de datos no se subiría dos veces. Hecha en
  `460e2be3`: ver la ráfaga 6.
- `/status` local: 2 sin respuesta en 260 muestras (al importar los bloques
  llenos, como antes); el de ZSilent contestó siempre. Registros de error:
  vacío en el nodo de prueba, nada en el VPS 1, y en el VPS 2 solo dos
  `relay_recv_channel closed` de iroh en el momento en que se reinició para
  actualizarse.
- El primer bloque tardó ~200 s en salir (suerte del minado); cada pago entró
  en el primer bloque posible.

### Ráfaga 6: la lista del par antes de cada subida (14/12, 18:54)

Con el binario de `mainnet-integracion` en el nodo de prueba (`460e2be3`:
antes de cada subida relee la lista del mempool del par y cada sesión
arranca la vuelta en un punto distinto; sha256 `01d36310…`). Los VPS y el
nodo de ZSilent siguen en la 5.3.1, que todavía atiende esa lista con uno de
sus 2 permisos de verificación. Archivo `rafaga-185446.json`. (Una corrida
anterior, `rafaga-184433.json`, salió con 4 a la vez por olvidar los
argumentos: no se compara.)

| Medida | Ráfaga 5 | Ráfaga 6 |
| --- | --- | --- |
| Pagos aceptados | 32 de 32 | **32 de 32** |
| Prueba + envío (mín / mediana / máx) | 5,6 / 9,4 / 12,0 s | 8,0 / 12,9 / 16,1 s |
| Todos en el mempool local | 15,9 s | 24,3 s |
| Todos en el nodo de ZSilent | 19,9 s (+4,0) | 31,9 s (+7,6) |
| **Todos en el VPS 1** | 41,8 s (**+25,9**) | 36,0 s (**+11,7**) |
| Bloques | 23.585 y 23.586 | 23.712 y 23.713 (16 + 16) |

Entre paréntesis, lo que tardó cada nodo después de que el local tuviera los
32.

- **El VPS tuvo los 32 doce segundos después que el nodo local, antes
  veintiséis**, y eso aunque la CPU estaba más cargada: las pruebas tardaron
  un 37 % más porque en la PC también compilaba ZKAPriv y minaba XMRig.
  La curva del VPS (6, 15, 26 y 32 cada ~6 s) sube a ~1,8 pagos por segundo;
  antes, ~1,2. Lo que una semilla recibe primero se lo pasa a la otra y la
  casa ya no lo sube dos veces.
- **El nodo de ZSilent tardó más** (7,6 s contra 4,0 s después del local).
  Es lo esperable mientras siga en la 5.3.1: cada relectura de su lista
  espera un permiso detrás de las pruebas que está verificando, con la CPU
  ocupada. Con los dos lados en el nodo nuevo la lista no usa ese permiso.
  El muestreo de ese nodo es cada 3 s: hay que volver a medirlo.
- Registro de errores del nodo de prueba: una conexión perdida con un par,
  nada más. Cada pago entró en el primer bloque posible (el primero tardó
  ~5 min en salir, suerte del minado).

### Ráfaga 7: las semillas en la 5.4.0 (15/12, 10:34)

El nodo 5.4.0 publicado (`zoka.exe` `62ade515…`) en el nodo de prueba y en
las billeteras. Los dos VPS pasaron a la 5.4.0 a las 10:18. El nodo de
ZSilent de la PC sigue en la 5.3.1, y esta vez no se muestreó (el `carga.py`
usado mira solo el nodo local y el VPS). La CPU estaba más cargada que en la
ráfaga 6: XMRig con todos los hilos y la mainnet de ensayo de la fase 3 (7
nodos y otro XMRig). Archivo `rafaga-103440.json`.

| Medida | Ráfaga 5 | Ráfaga 6 | Ráfaga 7 |
| --- | --- | --- | --- |
| Pagos aceptados | 32 de 32 | 32 de 32 | **32 de 32** |
| Prueba + envío (mín / mediana / máx) | 5,6 / 9,4 / 12,0 s | 8,0 / 12,9 / 16,1 s | 8,3 / 12,5 / 18,5 s |
| Todos en el mempool local | 15,9 s | 24,3 s | 22,7 s |
| **Todos en el VPS 1** | 41,8 s (**+25,9**) | 36,0 s (**+11,7**) | 41,4 s (**+18,7**) |
| Bloques | 23.585 y 23.586 | 23.712 y 23.713 | 24.175 y 24.176 (16 + 16) |

- **El VPS tuvo los 32 a los 18,7 s del nodo local**: mejor que con la 5.3.1
  (25,9 s), peor que en la ráfaga 6 (11,7 s). El VPS se muestrea cada 5 s,
  así que cada cifra tiene ±5 s, y la ruta cambia de una corrida a otra: el
  nodo de prueba no recibe conexiones y sale por 4 pares, que no siempre
  incluyen al VPS 1. Con dos medidas, lo justo es decir «entre 12 y 19 s,
  contra 26 s»; así quedó en las releases y en el aviso.
- La curva del VPS: 6, 11, 23, 29 y 32 pagos a los 15, 25, 30, 36 y 41 s.
- Cada pago entró en el primer bloque posible. Los dos bloques salieron a
  los ~4 y ~7 min, por la suerte del minado y una dificultad que la ASERT
  todavía estaba bajando después de la noche sin la PC minando.

## 3. Lo que falló o hay que revisar (para arreglar)

Orden: de lo que más pega a lo que menos. Cada punto dice dónde está y qué
proponer.

**Estado (13/12, 21 h):** 3.1, 3.2 y el mensaje de 3.6 están hechos en la
rama `prueba-carga-1312`, commit `6b7f56bc` (trabajo de Codex; Claude
corrigió dos pruebas). Los puntos 1 y 3 de 3.7 están en `9f4f5ff8`. Pruebas:
`cargo test --release --features quantic-pq --lib -- quantic::stark_api
quantic::stark_wallet quantic::stark_node` → 48 OK, 2 ignoradas a propósito
(**sin `--features quantic-pq` filtra todo y da «0 passed»**). Lo que entró:

- **API local** (`stark_api.rs`, `LocalGate`): las lecturas livianas
  (`/status`, `/peers`, `/checkpoint`, `/supply…`, `/mining`,
  `/network/history`) tienen 4 permisos propios; lo pesado sigue con los 2
  de siempre pero **espera hasta 20 s en una cola de 64** antes de leer el
  cuerpo, y recién ahí contesta 503 con `Retry-After: 1` y «the node is busy;
  retry the same request later».
- **Reenvío del mismo pago:** `POST /transactions` de un pago que ya está en
  el mempool contesta 200 con `already_known` en vez de 422 (vale también
  para la API pública).
- **Wallet y RPC** (`stark_wallet.rs`, `submit_payment`): reintenta 503/429
  y cortes de conexión hasta 4 veces (esperas de 1, 2 y 4 s) con los mismos
  bytes; si el resultado queda en duda, consulta `/transactions/{txid}`
  antes de dar el pago por perdido y nunca libera las notas a ciegas; 503
  dice «the node is busy», no «not in sync»; `balance` muestra
  `pending_payments` y el error de fondos dice qué pago los reserva.

- **Reenvío entre pares** (`stark_node.rs`, `9f4f5ff8`): el nodo lee una
  vez por ciclo los ids del mempool del par; el empuje no sube los que el par
  ya tiene y el pedido trae hasta 16 por ciclo (antes 4).
- **Reenvío inmediato** (`9c6bbea6`, punto 2 de 3.7): todo pago que entra
  al mempool (de una billetera, del empuje de un par o del pedido propio)
  pasa por `NodeState::admit`, que despierta las sesiones salientes. Cada
  una hace enseguida una vuelta solo de mempool (head, lista del par, empuje
  y pedido), como mucho una por segundo (`RELAY_GAP`): cada pedido le ocupa
  al par uno de los 2 permisos con los que verifica pruebas. El ciclo
  completo de 5 s sigue para bloques y checkpoints.
- **El empuje ofrece todo el mempool** (mismo commit): antes solo los 16 de
  txid más bajo (`select()`, el próximo bloque), y los demás llegaban a un
  par únicamente si ese par venía a pedirlos. Ahora sube todo lo que el par
  no tiene, de a 16 por vuelta, y copia los pagos de a uno (antes clonaba
  hasta 12 MB por ciclo y sesión). Un pago que el par rechaza (gasto en
  conflicto, mempool lleno) no se vuelve a subir hasta que cambia la punta;
  antes se resubían 0,74 MB en cada ciclo.
- **Lo que queda del punto 2:** un nodo detrás de NAT (el de ZSilent) no
  recibe empujes; trae los pagos de la semilla en su ciclo, hasta 5 s
  después. Bajar eso pide un pedido nuevo del protocolo P2P (esperar a que
  cambie el mempool del par) y nodos nuevos de los dos lados: propuesta, no
  hecho.

**Verificado con la ráfaga 3 (sección 2): 32 de 32 aceptados, en dos bloques
llenos.** El reenvío inmediato pasó sus pruebas (57 OK con `stark_net`, dos
nuevas: `a_new_payment_reaches_the_peer_before_the_next_cycle` y
`the_whole_mempool_is_offered_and_a_bounce_waits_for_the_next_block`) y la
ráfaga 4 (sección 2): el nodo de ZSilent tuvo los 32 a los 20,6 s (antes
30,9 s); al VPS lo frena la subida de la casa, no el ciclo. 3.3 quedó
resuelto para la mainnet (vida media y hora adelantada de 30 min, D14).
3.4 también: la primera lectura de una billetera nueva bajó de 43,7 s a
6,0 s. **Publicado el 14/12 como nodo y ZSilent 5.3.1** (sin lo de la
mainnet: 3.3 sigue solo en esta rama); los VPS, la web y la PC están en la
5.3.1.

### 3.1 La API local del nodo atiende solo 2 pedidos a la vez y rechaza el resto al instante — **HECHO (`6b7f56bc`, en la 5.3.1)**

- **Dónde:** [src/quantic/stark_api.rs](../src/quantic/stark_api.rs):
  `MAX_CRYPTO_WORKERS = 2` (línea ~53), el middleware `admit` toma el permiso
  con `try_acquire_owned()` y si no hay devuelve **503 «STARK worker limit
  reached; retry later»** (líneas ~316-322), y ese middleware se aplica a
  **todas** las rutas del router local (`.layer(... admit)`, línea ~431):
  también `/status`, `/transactions/{txid}`, `/address/{short}`, no solo las
  pesadas.
- **Qué pasó:** 32 billeteras contra el mismo nodo → 27 rechazadas. Además,
  el monitor de la prueba recibió 503 en `/status` en 8 de 64 muestras de la
  ronda 5 y 19 de 141 de la ráfaga 1 (parecía que «la API se trababa»).
- **A quién le pega:** a cualquiera que tenga varias cosas hablando con un
  nodo: ZSilent (billetera + minería + su sondeo), un exchange con el
  `quantic-pq-wallet-rpc` y monitoreo, el nodo de ZokaScan, Bitnex.
- **Propuesta:**
  1. que el límite cubra solo lo caro: `POST /transactions` (verifica la
     prueba), `POST /blocks`, `/scan`, `/scan2`, `/blocks/{h}`; las rutas
     livianas (`/status`, `/transactions/{txid}`, `/address/{short}`,
     `/supply…`, `/mining`, `/peers`) sin permiso;
  2. esperar el permiso un rato (por ejemplo `acquire` con timeout de 10 a
     30 s) en vez de rechazar al instante, para que una ráfaga haga cola;
  3. revisar si 2 es el número correcto o conviene atarlo a los núcleos.
  Ojo: el límite existe por algo (que muchas subidas de 0,75 MB no agoten la
  memoria; ver el comentario «Admission happens before Bytes/JSON
  extraction»). Mantener esa defensa para lo caro.
- **Prueba que falta:** una de `stark_api` que mande N pedidos a la vez y
  compruebe que los livianos contestan y los caros esperan.

### 3.2 La wallet informa mal el 503 y no reintenta — **HECHO (`6b7f56bc`, en la 5.3.1)**

- **Dónde:** [src/quantic/stark_wallet.rs](../src/quantic/stark_wallet.rs),
  `send` (línea ~1030): si `light.sync(&api)` devuelve algo, sale con
  **«the wallet's node is not in sync (…); send when it is»**. Un 503 por
  nodo ocupado cae ahí, así que el usuario lee «no está sincronizado» cuando
  en realidad estaba ocupado.
- **Además:** con el nodo ocupado, dos envíos terminaron en `os error 10053`
  («Se ha anulado una conexión establecida…»): el nodo contesta 503 antes de
  leer el cuerpo de 0,75 MB y corta mientras la wallet todavía sube. También
  debería leerse como «ocupado».
- **Propuesta:** distinguir «nodo ocupado» (503 o conexión cortada al subir)
  de «nodo atrasado»; reintentar con espera corta (por ejemplo 3 intentos con
  2, 4 y 8 s) antes de fallar; mensaje claro («the node is busy; retrying»).
  Revisar lo mismo en el `quantic-pq-wallet-rpc` (exchanges), en ZSilent (que
  muestra esos textos) y en el motor del teléfono si usa la misma ruta.

### 3.3 Con un minero fuerte, los bloques salen cada pocos segundos durante horas — **HECHO para la mainnet (14/12)**

- **Qué pasó:** con la PC minando (XMRig de ZSilent), 10 bloques
  (22.921–22.930) salieron en menos de 2 minutos. La testnet minaba a 100 a
  150 H/s con dificultad de 13 bits.
- **Por qué:** la ASERT (vida media 1 h, `src/quantic/difficulty.rs`) sube
  la dificultad de a poco; un salto de potencia de 10× tarda unas 3 horas en
  corregirse. No es un error de código, es el diseño.
- **Para la mainnet:** la dificultad inicial (16 bits) y la vida media se
  decidieron midiendo la testnet tranquila (HOJA-MAINNET.md, fase 3). Con
  mineros grandes desde el arranque, las primeras horas tendrían muchos
  bloques rápidos (no suman monedas de más, pero sí adelantan la emisión en el
  tiempo y llenan la cadena de bloques vacíos). Revisar en la fase 3 si
  conviene una vida media más corta al principio o más bits iniciales.
- **Hecho (14/12, decisión D14 de HOJA-MAINNET.md):** la mainnet usa una vida
  media de 30 min (`difficulty::MAINNET_HALFLIFE_SECS`) y admite bloques
  con la hora adelantada 30 min como mucho (`quantic::MAINNET_MAX_FUTURE_SECS`).
  La dificultad inicial sigue en 16 bits y la testnet no cambia.
  - **Simulación:** `scripts/prueba-carga/simular-dificultad.py`; la
    salida está en `target/carga-2026-12-13/simular-dificultad.txt`.
  - **Minero de 1.200 H/s que entra 8 h en una red de 100 H/s:**
    - bloques de más: de 110 a 55;
    - al irse, de 3,4 h a 1,8 h para volver a los 120 s.
  - **Con la potencia estable:** el intervalo es el mismo.
  - **Hora adelantada:** con 30 min y una vida media de 30 min, un bloque
    fechado adelante abarata el siguiente 2 veces como mucho. En la testnet
    son 4.
  - **Pruebas:**
    - `each_network_has_its_half_life`;
    - `a_mainnet_block_leads_the_clock_by_30_minutes_at_most`;
    - las de ASERT, apertura y testnet, al día.

### 3.4 Leer el saldo de muchas billeteras contra un nodo ocupado es lento — **HECHO (14/12)**

- La primera lectura de la cadena de una billetera nueva tarda ~30 s
  (las 31 de a 8 en paralelo: 65 s). Después, cada `balance` es rápido, pero
  con el nodo ocupado (3.1) y la CPU minando, revisar los saldos de las 16
  billeteras de la ronda 5 tardó varios minutos.
- Probablemente sea 3.1 otra vez (cada `balance` pide `/scan2` y `/status`).
  Volver a medir después de arreglar 3.1.
- **Medido el 14/12** (nodo de prueba con la API de 3.1, altura 23.451,
  XMRig minando en la PC):
  - Un `balance` al día tarda 0,3 s y uno atrasado 260 bloques, 1,1 s. Los
    13 s de la ronda 5 eran los 503 de 3.1.
  - Lo lento es la **primera lectura** de una billetera nueva: 43,7 s, de
    los cuales 28,4 s son del nodo y ~15 s de la billetera.
  - **El nodo:** guarda los bloques en JSON. Para armar una página leía
    cada bloque entero, pagos con sus pruebas incluidos (16 pagos son
    ~24 MB de JSON), solo para sacar unos kB de salidas, y lo repetía con
    cada billetera que pedía la misma página.
  - **La billetera** (con 24.086 salidas):
    - probar si una salida es suya cuesta 294 µs (descifrado X-Wing): ~7 s
      en total;
    - sumarla al árbol de notas cuesta 32 hashes Poseidon2 de 12 µs: ~9 s;
    - el resto, ~2 s.
- **Arreglos:**
  - **Nodo:** cada bloque deja lo que lleva su página (`ScanBlock2`) en la
    base, bajo su hash (`scan2-cache-v1:`). Lo usan `/scan`, `/scan2` y el
    pedido P2P del teléfono. Un bloque con ese hash siempre da lo mismo, así
    que una reorganización no deja nada que deshacer. Una entrada dañada o
    de otro bloque se vuelve a leer del bloque.
  - **Billetera:** prueba las salidas de una página en todos los núcleos
    (`open_outputs` en `light.rs`, con hilos de la biblioteca estándar, sin
    dependencias nuevas). En el navegador siguen de a una.

  | Medida | Antes | Después |
  | --- | --- | --- |
  | Las 235 páginas, la primera vez en un nodo | 28,4 s | 28,9 s (se arma el caché) |
  | Las 235 páginas, las veces siguientes | 28,4 s | **1,7 s** |
  | Primera lectura de una billetera nueva | 43,7 s | **14,9 s** |
  | La misma, con el binario anterior y el nodo nuevo | — | 18,6 s |

- **Pruebas:**
  - `scan_pages_come_from_the_cache_the_same`, nueva;
  - 58 OK del nodo (`stark_api`, `stark_wallet`, `stark_node`, `stark_net`);
  - las 10 de `light::` en `zoka-pq-pool`.
- **El árbol de notas (14/12, hecho):** eran ~9 s y crecían con la
  cadena. La billetera calculaba la raíz en cada bloque para compararla con
  `state_root`: 32 hashes por nota.
  - **Arreglo:** a más de 230 bloques de la punta (`EXACT_DEPTH` en
    `light.rs`: dos veces `SETTLE_DEPTH` más los 30 anclas) la billetera
    lee «apurada»:
    - mete las notas en el árbol sin subir los hashes
      (`NoteTree::push_leaf`);
    - sigue verificando el hash de cada bloque y que cada uno apunte al
      anterior;
    - hashea el árbol una sola vez (`NoteTree::rehash_from`, cada nodo una
      vez: ~1 hash por nota) y compara contra el `state_root` del último
      bloque leído así. Lo hace al final de cada página, antes de guardar
      una copia y antes de un bloque exacto.
  - Los últimos 230 bloques se leen como antes, cada uno contra su
    cabecera. Así las 30 anclas y todo lo que un cambio de rama puede
    rehacer siguen exactos.
  - `append` del consenso no cambió. El nodo no usa nada de esto.
  - **Lo que se cede, y por qué alcanza:**
    - Lejos de la punta, el servidor de páginas podría correr una salida
      de un bloque al siguiente sin que se note. Las salidas siguen
      siendo las de la cadena y en su orden: la raíz final las fija.
    - Lo único que cambia es en qué bloque figura cada una (altura y hora
      en el historial). Eso pasa solo a más de 230 confirmaciones.
    - Los nullifiers no se pueden mover: el acumulador encadena bloque a
      bloque.
  - Si la verificación falla, la billetera vuelve a su última copia, que
    se verificó antes de guardarse.
  - **Medido:**
    - en el banco, con las 235 páginas guardadas (24.086 salidas),
      procesar pasó de 13,4 s a **4,3 s**;
    - de punta a punta, contra el nodo de prueba con el caché armado
      (altura 23.563), dos veces cada uno:

    | Primera lectura de una billetera nueva | Tiempo |
    | --- | --- |
    | Binario de 3.4 (`10fde676`) | 15,1 s y 14,8 s |
    | Con el árbol apurado (`f8ad2005`) | **6,0 s** y **6,0 s** |

    Desde el comienzo de la prueba: de 43,7 s a 6,0 s.
  - **Pruebas nuevas:**
    - `leaves_pushed_then_hashed_make_the_appended_tree`: en tandas de 0 a
      300 hojas, el árbol queda nodo por nodo igual al de `append`;
    - `a_wallet_far_behind_reads_in_a_hurry_and_ends_exact`: 460 bloques,
      el ledger de la billetera queda byte a byte igual al de un nodo
      (árbol, gastados, recompensas por madurar y anclas), y su pago se
      acepta;
    - `a_forged_output_read_in_a_hurry_is_caught`: una salida falsa en el
      bloque 50 o en el 150 se detecta y la billetera vuelve a 0 o a su
      copia del 100.
- **Queda como propuesta, sin hacer:** que una billetera nueva arranque
  desde la altura en que se creó, con el borde del árbol firmado por un
  checkpoint. Con lo de arriba ya no hace falta para la velocidad.

### 3.5 El VPS ve los pagos y los bloques unos segundos después — **MEDIDO: es la subida de la casa (ráfagas 4 y 5)**

- En la ráfaga 1, un pago que estaba en el mempool local a los 51 s todavía
  no estaba en el del VPS en la muestra siguiente, y el VPS iba un bloque
  atrás a los 147 s. El muestreo del VPS es cada 5 s, así que hace falta medir
  con más precisión antes de concluir.

### 3.6 Un envío cortado deja las notas reservadas y el error no lo dice — **HECHO el mensaje (`6b7f56bc`, en la 5.3.1)**

- **Qué pasó:** w09 cortó con `os error 10053` en la ráfaga 1. En la ráfaga 2
  falló al instante con «ledger rule: not enough mature funds within the
  eight-input limit», aunque tenía saldo.
- **Por qué:** la wallet reserva las notas antes de subir el pago y, si la
  respuesta se pierde, las deja reservadas hasta la altura de vencimiento
  (`stark_wallet.rs`, «Held before it leaves»). Está bien que no las libere a
  ciegas (el pago pudo haber llegado), pero el mensaje habla de «fondos
  maduros» y no del pago pendiente.
- **Propuesta:** decir qué pago reserva las notas y hasta qué altura; si el
  nodo confirma que el txid está pendiente o minado, darlo por enviado.

### 3.7 Los pagos tardan en llegar a los otros nodos: 0,74 MB cada uno — **HECHOS los puntos 1 a 3 (en la 5.3.1); medido en las ráfagas 4 y 5**

- **Qué pasó:** en la ráfaga 2 el VPS tuvo 4 pagos cuando el nodo local ya
  tenía 9, y 10 recién a los 17,5 s. El bloque 22.952 lo minó un nodo que solo
  tenía 1 de los 11, y los otros 10 esperaron un bloque más.
- **Por qué (probable):** cada pago lleva una prueba STARK de ~0,74 MB. En
  cada ciclo con un par, el nodo le empuja **de a uno y completos** los pagos
  que todavía no le mandó
  ([stark_node.rs](../src/quantic/stark_node.rs), `push_mempool`, línea
  ~719), desde la conexión de la PC: 11 pagos a 2 o 3 pares son 15 a 25 MB de
  subida. El empuje **no pregunta antes qué pagos ya tiene el par**, aunque
  esa lista existe (`client.mempool_ids()`, la usa `pull_mempool` para el
  camino inverso): si el par ya lo recibió de otro, se suben igual 0,74 MB
  para que conteste «already in mempool».
- **Y del otro lado:** cada sesión con un par corre su ciclo cada 5 s
  (`stark_node.rs` ~968) y en cada ciclo **trae como máximo 4 pagos** del par
  (`MEMPOOL_PULL_BATCH = 4`, línea ~624). Un nodo detrás de NAT (como el de
  ZSilent, donde mina XMRig) solo recibe por ese camino: 11 pagos le llevan
  ~15 s, y un pago recién llegado espera hasta 5 s al próximo ciclo. Encaja
  con el bloque 22.952 (minado con 1 de 11).
- **Propuesta (sin consenso):**
  1. en `push_mempool`, cuando el par ofrece mempool (`remote.mempool`),
     pedir primero sus ids y no empujar los que ya tiene (y reusar esa lista
     en `pull_mempool`, que hoy la pide aparte);
  2. despertar el ciclo cuando entra un pago nuevo al mempool local, como ya
     se hace con `asked.changed()`, en vez de esperar los 5 s (**hecho en
     `9c6bbea6`**, con el empuje de todo el mempool; ver el estado arriba);
  3. en `pull_mempool`, seguir trayendo mientras haya pagos que falten y
     quede tiempo en el ciclo, en vez de cortar en 4.
  La agregación de pruebas sigue para después de la mainnet (memoria
  `project_peso_prueba_stark`).
- **Para medir:** con el registro de la próxima ráfaga, cuándo ve cada pago
  el VPS 1, el VPS 2 y el nodo de ZSilent.
- **Efecto para la mainnet:** un minero en una conexión casera puede minar
  bloques casi vacíos en una ráfaga. Las comisiones se pierden para él, la
  red no corre riesgo.

## 4. Cómo repetir la prueba

```sh
# 1. Nodo de prueba (con ZSilent cerrado, copiar antes su base; ver el script)
ZOKA_CARGA_DIR=/c/zoka-carga scripts/prueba-carga/nodo-prueba.sh   # en segundo plano

# 2. Billeteras y dirección de la fuente
ZOKA_CARGA_DIR=C:/zoka-carga python -I scripts/prueba-carga/carga.py crear 32
#    → mandar 10 ZKA de prueba a la dirección que imprime (faucet o ZSilent)

# 3. Fondeo en árbol (cada ronda espera su bloque)
for r in 1 2 3 4 5; do python -I scripts/prueba-carga/carga.py arbol $r; done

# 4. Ráfagas
python -I scripts/prueba-carga/carga.py rafaga 0.01 4    # 32 pagos, 4 a la vez
python -I scripts/prueba-carga/carga.py rafaga 0.01 32   # 32 a la vez (hoy: 27 rechazados, 3.1)
```

Al terminar: apagar el nodo de prueba (su proceso `zoka.exe`, no el de
ZSilent). Las billeteras de prueba y sus frases quedan en `ZOKA_CARGA_DIR`;
son de prueba, no van al repo.

Después de arreglar 3.1 y 3.2, la prueba que dice si quedó bien es la
**ráfaga de 32 a la vez**: tienen que entrar las 32 al mempool y salir en dos
bloques de 16 (con bloques de 2 minutos, o sea con el minero de la PC
apagado).
