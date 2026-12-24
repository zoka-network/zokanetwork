# Hoja de la mainnet de Zoka Quantic

Creada el 8/12/2026, con el nodo 5.1.6 y la testnet v3 en el bloque ~18.460.
Es para el usuario y para los agentes que sigan (Claude, Codex). Cada punto se
tacha al terminarlo, con su commit.

**El objetivo:** dejar todo preparado y ensayado, para que lanzar la mainnet
sea crear el génesis, publicar y encender. Eso abarca el código, las apps, los
servidores, las claves, el kit para exchanges y la documentación.

**La fecha:** la mainnet sale en el **primer trimestre de 2027**: puede ser
enero, febrero o marzo (el usuario, 18/12; el 12/12 había dicho febrero, y
las fechas de las fases siguen siendo el plan). La
revisión la hacen el equipo y los usuarios: pruebas propias, la testnet
abierta, el código público y el programa de recompensas. El camino está en
[el mapa](#mapa-al-lanzamiento-primer-trimestre-de-2027). Los textos dicen lo que la
red hace, sin cifras de bits de seguridad ni niveles del NIST.

Las claves privadas y las frases **nunca** van a este repositorio ni a ningún
documento: solo sus partes públicas.

## Mapa al lanzamiento (primer trimestre de 2027)

Aprobado el 12/12. Va en la rama `mainnet-febrero`, con un commit por paso.
Lo que sale para afuera (releases, `main`, servidores, sitios) se marca
**[publica]** y pide el OK del usuario en el momento. El detalle de cada cosa
está en las etapas, más abajo.

### Fase 1 (12 al 19/12): revisión interna y arreglos antes del génesis

- [x] **1c. Hora de apertura** (decisión del 12/12):
  - `economics::QUANTIC_PQ_MAINNET_OPENING` se fija junto con el hash
    (`scripts/mainnet-genesis.py --opening`);
  - ningún bloque después del génesis puede tener una hora anterior;
  - el bloque 2 ya no se puede fechar hacia atrás para arrancar con bloques
    baratos;
  - en los ensayos, la hora va en `ZOKA_MAINNET_OPENING`, que vale solo antes
    del génesis.
- [x] **1d.** El texto del error `-32003` del RPC.
- [x] **1a. Direcciones** (12/12):
  - vectores fijos de frase → `ZQKEY…` → `ZQ…` → direcciones de depósito →
    Zoka ID ([MAINNET-VECTORES.md](MAINNET-VECTORES.md)), probados en
    `zoka-pq-pool`, el nodo y el WASM de la web;
  - la misma limpieza de la frase en el nodo, la línea de comandos, ZKAPriv y
    la web (`normalize_phrase`). Antes, una frase con la primera palabra en
    mayúscula, como la escribe el teclado del teléfono, solo andaba en la
    web.
- [x] **1b. Consenso de minería con pruebas** (12/12):
  - ASERT y semilla de RandomX: la semilla de la mainnet es distinta de la de
    la testnet en cualquier altura;
  - reglas del coinbase en el ledger real de la mainnet
    (`the_mainnet_ledger_from_the_premine_on`):
    - premine de una sola salida, gastable en el bloque 2;
    - bloque 2 que les paga a dos mineros con la suma exacta;
    - maduración de 60 bloques;
  - elección de cadena y checkpoints, horas y hash del génesis;
  - compuertas de antes del génesis y redes separadas.

  La batería completa (`quantic::`, `state::`, `checkpoint_authority::` y
  `mining::`) pasa: 342 pruebas, 0 fallas. Se saltean 3 marcadas a mano, que
  piden Tor o los archivos de la prueba en WebAssembly.
- [x] **1e. Los checkpoints de la mainnet firman su génesis** (decisión del
      18/12, rama `checkpoint-genesis`):
  - lo firmado lleva el hash del bloque 1 con un dominio propio
    (`zoka-signed-checkpoint-v3-genesis`);
  - el JSON y la testnet no cambian;
  - un ensayo firma sobre su propio bloque 1, así que sus checkpoints no
    valen en la mainnet de verdad;
  - va en el nodo, `zoka-light`, el WASM de la web y el motor del teléfono;
  - `scripts/mainnet-genesis.py` fija el hash también en `zoka-light`.

  Resultado de las pruebas:
  - la batería de la biblioteca (`--features quantic-pq`, release) pasa con
    1174 pruebas, 0 fallas y 10 ignoradas a mano;
  - `zoka-light` pasa 7;
  - el WASM de la web pasa 8.

  Antes, la rama `guardia-claves-ensayo` ya no dejaba firmar con las claves
  de la ceremonia antes del génesis; esa traba sigue. El detalle está en
  [CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md), «Los
  checkpoints de la mainnet firman su génesis».

### Fase 2 (adelantada: publicar cerca del 14/12): nodo 5.3.0 para la testnet [publica]

- [x] Junta `coinbase-varias-salidas`, la fase 1 y `ZOKA_PRE_GENESIS`.
- [x] `TESTNET_COINBASE_OUTPUTS_HEIGHT` = 25.000, cerca del 16/12. El
      usuario la adelantó el 12/12; antes era la 34.000, cerca del 29/12.
- [x] `--share-to` en el Stratum: un nodo reparte cada bloque entre una
      lista de direcciones. Es lo que mina el bloque compartido de prueba.
- [x] Firmada y publicada como la 5.2.0, en los VPS, el explorador, la PC,
      ZSilent Testnet y el nodo de Bitnex (12/12, ver
      [RELEASE-NODO-5.3.0.md](RELEASE-NODO-5.3.0.md)).
- [x] Después del 25.000, con los VPS, el explorador y Bitnex en la 5.3.0,
      el primer coinbase compartido, minado desde la PC con `--share-to`
      (16/12): el bloque 25.002 les pagó a dos direcciones (la PC y
      ZKAPriv) y una de esas salidas se gastó en el 25.076. Después la
      testnet anda al menos 4 semanas antes del génesis.

### Fase 3 (27/12 al 9/1): ensayo general 2 en la PC

Lo del nodo se adelantó al 14 y 15/12, en una mainnet de ensayo en la PC
(`C:\tmp\zoka-ensayo-fase3`, rama `ensayo-fase3`, binario de
`mainnet-integracion`). Fueron 427 bloques en unas 15 h, con 9 nodos:

- una semilla con la tesorería;
- un minero con XMRig de 2 hilos;
- cuatro autoridades del equipo y tres de afuera.

La PC (4 núcleos) estaba compartida con el minero de la testnet y otras
compilaciones: los tiempos son de una máquina cargada.

- [x] El bloque 2 con hora vieja se rechaza, y la apertura normal anda
      (14-15/12):
  - Con la apertura a 3 h, `/mining/template` contesta «mining paused: the
    mainnet opens at …». El Stratum de un nodo sin pares corta antes, con
    «not connected to the network yet».
  - El bloque 2 real de la cadena está fechado justo en la apertura.
    - En un nodo con la apertura 1 s o 1 h más tarde se rechaza: «STARK
      block dated before the mainnet opens».
    - Con la apertura igual, o sin apertura, entra (`scripts/t1b.sh`).
  - La apertura normal:
    - El bloque 2 salió a la hora de la apertura, con 16 bits y 63 salidas.
      Los seis nodos tenían el mismo.
    - En 394 bloques la ASERT anduvo entre 24 min adelantada y 32 min
      atrasada respecto de los 120 s por bloque, con 14 a 16 bits.
    - Intervalo medio 124 s, mediana 92 s, aun con la PC cargada.
- [x] Coinbase de varias salidas que maduran y se gastan (14-15/12):
  - El minero usó `--share-to` con 33 direcciones y 63 salidas: pesos 4, 2
    y 1, más 30 billeteras repetidas dos veces.
  - Los otros nodos aceptaron todos los bloques desde el 2. Un bloque vacío
    pesa 174 KB, unos 125 MB por día solo de coinbase.
  - En el 361, m1 tenía 360 notas: 214,93 gastables y 42,99 inmaduras
    (60 bloques × 0,71642).
  - Pagó 1 ZOKA a m2, con 2 entradas y comisión 200. Tardó 2,1 s y se
    confirmó en el 362.
  - Las 30 billeteras repetidas gastaron después 56 pagos de 8 entradas
    hechos solo con salidas del coinbase.
- [x] La misma frase da la misma `ZQ…` en ZSilent, la web, la CLI y el RPC
      (17/12, perfil de la mainnet antes del génesis, todo en carpetas
      temporales; rama local `fase3-direcciones` en el nodo, ZSilent y la
      web):
  - **Qué se probó:** los tres vectores de
    [MAINNET-VECTORES.md](MAINNET-VECTORES.md) (frases BIP-39 de prueba
    00/80/ff). Cada frase va tal cual y en estas variantes:
    - primera palabra en mayúscula y TODO EN MAYÚSCULAS;
    - dobles espacios y espacios al principio y al final;
    - saltos de línea (`\n`, y `\r\n` de a tres palabras) y tabs;
    - una mezcla de todo;
    - además, espacio duro (U+00A0), común al copiar de una web o un PDF.

    Y cinco que se tienen que rechazar: checksum malo (última palabra
    cambiada, dos palabras cambiadas de lugar, y en mayúsculas), 23 palabras
    y una palabra fuera de la lista. Se comprobó por fuera, con la lista
    BIP-39, que esas frases tienen el checksum malo.
  - **Qué se comparó:**
    - la `ZQ…` (código 0) y el SHA-256 de la `ZQKEY…`;
    - las direcciones de depósito con los códigos 1, 2⁵³+1, 2⁶³ y 2⁶⁴−1;
    - el Zoka ID de cada una.

  | App (versión probada) | Camino de la frase | v1 00 | v2 80 | v3 ff | Variantes | Malas |
  | --- | --- | --- | --- | --- | --- | --- |
  | CLI, binario publicado 5.4.1 (`514e5079…`) | `quantic-pq-wallet restore --phrase-env` y `--phrase` | ✓ | ✓ | ✓ | las 10 | rechazadas |
  | CLI 5.4.1 | frase por stdin (`restore` sin `--phrase…`, y `quantic-pq wallet-restore --phrase-stdin`) | ✓ | ✓ | ✓ | las de una línea; **con saltos de línea, «invalid recovery phrase»** (ver abajo) | rechazadas |
  | CLI 5.4.1 | `integrated-address --tag` (4 códigos) y `parse-address` (Zoka ID) | ✓ | ✓ | ✓ | — | letra cambiada: no valida |
  | RPC del kit, 5.4.1 (`quantic-pq-wallet-rpc`) | una billetera restaurada por variante (`--phrase-env`, como en la guía) y un servidor sobre cada una | ✓ | ✓ | ✓ | las 9 | — |
  | RPC de solo lectura (clave de vista de entrada) | la misma billetera | ✓ | ✓ | ✓ | — | — |
  | Billetera web, `mainnet-apps` con WASM nueva | `WalletCore.create` de una build de la mainnet, y la WASM sola | ✓ | ✓ | ✓ | las 10 | rechazadas |
  | ZSilent Mainnet (`mainnet-apps` f4bb58b) con el nodo 5.4.1 | la limpieza del onboarding + `importFromSeed`, y la frase cruda directo al servicio | ✓ | ✓ | ✓ | las 9 | rechazadas |
  | ZKAPriv (`mainnet-apps` 82ec4c3) | sin correr; leído el código (ver abajo) | — | — | — | — | — |

  - **CLI (201 comprobaciones):** con `--phrase-env` y `--phrase`, las 10
    variantes dan la `ZQ…` y la `ZQKEY…` de la tabla en los tres vectores.
    `integrated-address` da los cuatro depósitos. `parse-address` los
    reconoce con su código, la `ZQKEY…` da la misma `ZQ…`, y su
    `zoka_id_input` da los Zoka ID de la tabla.
  - **RPC (330 comprobaciones, 0 fallas):** probado con `get_address`,
    `make_integrated_address` y `validate_address`.
    - Los cuatro códigos van como texto. 2⁵³+1 mandado como número de JSON
      también sale exacto, y el código 0 se rechaza.
    - `validate_address` reconoce la billetera y los depósitos con su
      código, también con espacios alrededor. Una letra cambiada o la
      dirección en minúsculas no valen.
    - El servidor de solo lectura da las mismas direcciones.
  - **Billetera web:** la WASM se rearmó desde `1eb601d6` (nodo 5.4.1) y
    ahora usa `normalize_phrase`. Es el pendiente del 12/12. Está en la rama
    local `fase3-direcciones` de `zokawallet`: commit `166fb39`, sha
    `f1b584f2…`, sin desplegar.
    - Con la WASM nueva y con la anterior (`99c479ee`, que limpiaba la frase
      a su manera) pasan los mismos vectores: no cambia ninguna dirección.
    - La prueba es `src/core/mainnet-vectors.test.ts` (commit `df9ee2a`).
    - Las 49 pruebas de la web pasan con la WASM nueva (1 salteada, que ya
      estaba así).
  - **ZSilent:** la prueba es `MainnetVectorsE2ETest` en la rama local
    `fase3-direcciones` de `zsilent-core`, commit `00e5130`. Corre con
    `ZSILENT_ZOKA_BIN` y hace 54 restauraciones y 12 rechazos, con los Zoka
    ID de la billetera y de los depósitos.
    - El onboarding limpia la frase en Kotlin (`trim`, minúsculas, `\s+`) y
      la pasa por `--phrase-env` a `quantic-pq-wallet restore`, que la
      vuelve a limpiar con `normalize_phrase`. Con o sin la limpieza de
      Kotlin da lo mismo.
    - Diferencia menor: el `\s` de Kotlin no corta en un espacio duro
      (U+00A0). Una frase pegada con espacios duros queda con 23 «palabras»
      y el botón no deja seguir. No da otra dirección: no se arregló.
  - **ZKAPriv:** no se corrió. El motor (`native/`) depende del nodo del
    checkout principal con Arti, y compilarlo en la PC es largo. Leyendo el
    código:
    - la pantalla de restaurar (`PhraseEntry`) pasa todo a minúsculas y corta
      en cualquier cosa que no sea letra (también «1.», comas y espacios
      duros);
    - el motor (`seed_of`) usa la misma `normalize_phrase` y
      `Account::from_seed(semilla, red, 0)` de `zoka-pq-pool` que el nodo.

    Sigue en pie la prueba en el teléfono de T−7.
  - **Lo que no coincidía, y se arregló:** la CLI 5.4.1 lee la frase por
    stdin en **una sola línea**. Una frase pegada en varias líneas daba
    «invalid recovery phrase».
    - Nunca daba otra dirección, pero no cumplía «saltos de línea iguales».
    - Ahora (`stark_cli::secret_phrase`) lee líneas hasta juntar 24
      palabras, hasta una línea en blanco o hasta el final, con el mismo tope
      de 4096 bytes. No lee más allá de la frase.
    - Sirve para `quantic-pq-wallet restore` y para
      `quantic-pq wallet-restore --phrase-stdin`. No toca la derivación.
    - Prueba: `the_phrase_on_stdin_may_come_on_several_lines` (commit
      `14133865`). Con un binario de esta rama, la misma batería de la CLI da
      201 comprobaciones y 0 fallas, también por stdin. Sale con la próxima
      versión del nodo, y está anotado en
      [QUANTIC-STARK-USO.md](QUANTIC-STARK-USO.md).
  - **Visto de paso, sin tocar:** con su nodo caído (puerto cerrado), el RPC
    tarda unos **17 s en cada llamada**, también en `get_address` y
    `validate_address`. Arrancar le lleva 33 s. Lo más probable es que la
    sincronización tenga tomada la billetera mientras intenta conectarse.
    Con un nodo que contesta (aunque sea un error 503), cada llamada tarda
    0,1 s. Para la guía de exchanges o el ensayo en
    Bitnex: el nodo tiene que estar arriba antes que el RPC.
- [x] Bitnex como ensayo de listado (17/12, rama local `ensayo-mainnet` de
      Bitnex): depósito a una `ZQ…`, crédito, finalidad, retiros y fallas a
      propósito. El detalle está en la etapa 6.
- [x] Fallas (15/12), con autoridad de 2 de 3 y una semilla
      (`scripts/escenario.py`):
  - **Semilla caída** en el 361:
    - Los otros cinco siguieron conectados entre ellos, con bloques y
      checkpoint.
    - Al volver, la semilla se puso al día en 20 s.
    - Ojo: la malla completa tarda unos 10 min en armarse al arrancar,
      porque los pares se intercambian cada 600 s. Hasta entonces todos
      cuelgan de la semilla.
  - **Una autoridad caída** (a2): el checkpoint siguió con a1 + a4.
  - **Dos autoridades caídas** (a2 y a4):
    - Los bloques siguieron del 366 al 370 y el checkpoint quedó en el 363.
    - La alerta saltó a los 2 min. Fue `tools/alerts-worker` corrido en la
      PC, con el límite bajado a 4 bloques.
    - Al volver, en 13 s el checkpoint pasó al 367 y la alerta se resolvió.
  - **Rotación de clave por altura**: en el 12, a3 dio paso a a4. a3 firmó
    hasta el 11 y a4 desde el 12.
  - **Recuperación desde un respaldo**: la semilla, restaurada de una copia
    de toda su carpeta hecha en el 371.
    - Arrancó en 3 s y se puso al día en 17 s.
    - `/treasury` vuelve a escanear desde cero tras cada reinicio
      (`scanning: true` un rato) y después da lo mismo.
- [x] Dificultad inicial fijada con el hashrate de la testnet (13/12):
      **queda en 16 bits**.
  - La testnet, del 29/11 al 12/12 (10.080 bloques de `/blocks/stats`):
    entre 40 y 150 H/s casi siempre (12–13 bits), con picos de 900 a
    1.250 H/s (16–17 bits) cuando entra un minero con XMRig.
  - Simulación de la ASERT (vida media 1 h, piso 12) abriendo con 16 bits:

    | Hashrate al abrir | Bloques en la 1.ª hora (lo previsto: 30) | Horas hasta 120 s |
    |---|---|---|
    | 100 H/s | 8 | 5,5 |
    | 550 H/s | 31 | ya está |
    | 1.100 H/s | 48 | 2,3 |
    | 3.000 H/s | 82 | 3,1 |
    | 10.000 H/s | 129 | 3,3 |

  - Equivocarse para arriba solo hace lentas las primeras horas; para abajo
    adelanta bloques (no suma monedas: la emisión es por bloque). 17 bits
    convendría solo si al abrir mina la PC con XMRig y algunos más; con
    pocos mineros serían 6,6 h lentas.
- [x] **Vida media de 30 min y hora adelantada de 30 min** (D14, 14/12), por
      el punto 3.3 de la prueba de carga: con la PC minando, la testnet sacó
      bloques cada pocos segundos durante horas.
  - Simulación con azar (`scripts/prueba-carga/simular-dificultad.py`, 200 a
    300 corridas por caso) y los 23.431 bloques de la testnet (del 12/11 al
    14/12: de 40 a 1.400 H/s según quién mine).
  - Un minero de 1.200 H/s entra 8 h en una red de 100 H/s y se va:

    | | Vida media 1 h | Vida media 30 min |
    |---|---|---|
    | Bloques de más mientras mina | 110 | 55 |
    | Bloques en las 2 h después de irse (lo previsto: 60) | 8 | 15 |
    | Horas hasta volver a los 120 s | 3,4 | 1,8 |

  - Al abrir con 16 bits, los bloques de más del primer día se reducen a la
    mitad: con 10.000 H/s, 63 en vez de 126; con 100.000 H/s, 113 en vez
    de 225.
  - Con la potencia estable no cambia nada que se note: 120 s de promedio,
    0,8 % de bloques de más de 10 min, y la dificultad varía ±17 % en vez
    de ±11 %.
  - La hora adelantada se achica con la vida media: un bloque fechado
    adelante abarata el siguiente 2^(adelanto / vida media) veces. Con 2 h y
    30 min serían 16 veces; con 30 min y 30 min, 2 (en la testnet, 4).
  - Los 16 bits se quedan: subirlos a 18 ahorra 30 bloques si abren
    muchos mineros, pero con 300 H/s los bloques 2 y 3 tardarían 24 min de
    mediana (68 min en el 5 % peor).
  - La testnet sigue con 1 h y 2 h. Para que corra lo mismo antes del
    génesis habría que cambiarla por altura, reanclando la ASERT en ese
    bloque; queda como propuesta.
- [x] **Lo que cuesta un bloque lleno** (D13), medido el 13/12 en la PC con
      `what_a_full_block_costs` (`zoka-pq-pool`):
  - 16 pagos de 8 entradas pesan 12,7 MB y se verifican en 3,3 s;
  - 16 de 2 entradas pesan 11,8 MB y se verifican en 2,0 s.

  El CPU no es el límite: es el disco. Con bloques llenos, la cadena crece
  unos 9 GB por día, y los VPS tienen unos 70 GB libres. Está en
  [MAINNET-CAPACITY.md](MAINNET-CAPACITY.md), que se publica con la mainnet.
- [x] **Bloques llenos durante una hora** (D13): 16 pagos por bloque, de la
      forma más pesada (8 entradas → 2 salidas), en una red de ensayo. Se
      mide:
  - el tiempo de validación por bloque en una máquina como los VPS
    (4 CPU, 7 GB);
  - el tamaño de los bloques y la memoria;
  - cuánto tarda en sincronizar un nodo nuevo;
  - cuánto tarda ZKAPriv en el teléfono de 32 bits.

  Se suma a [MAINNET-CAPACITY.md](MAINNET-CAPACITY.md).

  Lo del nodo se midió el 15/12 en la mainnet de ensayo (51 minutos), y la
  hora entera y el teléfono el 17/12 (abajo, después del 15/12).

  - **Bloques:** 24 llenos, cada uno con 16 pagos de 8 entradas y de 12,97
    a 13,02 MB.
    - Del 395 al 418 salieron 23 llenos en 51 min; el otro tuvo 13 pagos.
    - El intervalo fue de 133 s de media y 103 s de mediana.
    - Al terminar los pagos, del 419 al 423, los bloques bajaron a entre 6
      y 15.
    - Se minaron 456 pagos.
    - Armar cada pago, con su prueba y el envío, tardó 12,4 s de mediana y
      25,5 s en el 10 % peor. Se armaban tres a la vez.
  - **Validación:** con `quantic-pq import-block`, un proceso por bloque:
    - un bloque lleno tarda 6,4 s de mediana (de 5,7 a 6,9);
    - uno vacío, 2,0 s, que es lo fijo de abrir la base y RandomX;
    - validar y guardar un bloque lleno lleva entonces unos 4,4 s, con la
      PC compartida.
  - **Nodo nuevo:** sincronizó los 427 bloques desde cero en 240 s.
    - Los 393 primeros, en 44 s.
    - Los 34 últimos, 30 de ellos con pagos, en 196 s: unos 6,5 s por
      bloque lleno.
  - **Memoria:** cada nodo usó 390 MB de mediana, con picos de 610 MB. El
    minero con Stratum llegó a 1,25 GB.
  - **CPU:** cada nodo usó del 12 al 13 % de un núcleo durante la hora. El
    minero, el 39 %.
  - **Disco: el doble de lo previsto.** La base crece 26 MB por bloque
    lleno, no 13.
    - El nodo guarda cada bloque como JSON, con las pruebas en
      hexadecimal, y RocksDB no lo achica.
    - Con bloques llenos serían unos 19 GB por día, no 9.
    - Comprimido con zlib, el JSON queda en el 55 %, casi lo que pesa el
      bloque.
  - **Error encontrado y arreglado** en la rama `ensayo-fase3`. La prueba
    es `head_names_the_tip_without_reading_its_body`, y no toca el
    consenso.
    - El problema: cada HEAD leía y decodificaba entero el bloque de la
      punta, y los pares lo piden varias veces por segundo.
    - Con un bloque lleno en la punta y sin bloques nuevos, cada nodo
      gastaba del 37 al 40 % de un núcleo, y el minero el 49 %.
    - La PC se ahogaba, y el XMRig del ensayo bajó a 30 H/s.
    - Con el arreglo, lo mismo cuesta el 1 %, y XMRig volvió a 150 a
      380 H/s.

  **La hora entera, 17/12** (nodo 5.4.1, génesis de ensayo nuevo en la PC,
  los mismos seis nodos y 30 billeteras pagando de a tres; rama
  `fase3-llenos-bitnex`). Se hizo un génesis nuevo porque la cadena del 15/12
  estaba unas 50 horas atrasada contra la ASERT y no hay reloj simulado.
  - **Bloques:** todos los bloques minados durante **67 minutos** salieron
    llenos: 14 seguidos (del 109 al 122), cada uno con 16 pagos de 8
    entradas y de 12,99 a 13,03 MB. Se armaron 225 pagos, sin un error.
  - **La PC no estaba libre:** durante toda la hora hubo dos juegos abiertos
    (Fortnite, cerca de un cuarto de la CPU, y Roblox, cerca de un quinto)
    además del XMRig de la testnet. El XMRig del ensayo bajó a 18-70 H/s
    (el 15/12, 150-380), así que salieron 14 bloques y no 30:
    - intervalo de 316 s de media y 246 de mediana; la dificultad bajó de 14
      bits al piso de 12 en la hora, y los últimos intervalos fueron de 80 a
      215 s;
    - armar cada pago tardó 22,8 s de mediana y 34,5 en el 10 % peor.
  - **Validación** (`import-block`, un proceso por bloque, medida a las
    23 h con Roblox todavía abierto): un bloque lleno, 8,8 s de mediana (de
    7,9 a 9,7); uno vacío, 3,2 s.
  - **Disco: 13,05 MB por bloque lleno** en una base que importó los
    bloques (el 15/12, 26 MB), y 178 KB por bloque vacío. Los nodos en
    marcha crecieron unos 15,8 MB por bloque lleno: lo demás son archivos
    de la base sin compactar (lo más probable, la copia de cada pago que
    guarda el mempool hasta que se mina).
  - **Nodo nuevo:** 287 bloques desde cero en 123 s; unos 6,3 s por bloque
    lleno, como el 15/12.
  - **Memoria:** cada nodo, de 383 a 391 MB de mediana y picos de 500 a
    522 MB. El minero con Stratum, 1,0 GB de mediana y 1,45 GB de pico.
  - **CPU:** cada nodo, el 3,6 % de un núcleo; el minero, el 13 %.
  - **ZKAPriv en el teléfono de 32 bits** (Samsung A13, Exynos 850 de ocho
    núcleos): el motor de la app (`LightWallet::add_page_for`), armado para
    armeabi-v7a y corrido por `adb shell` contra el nodo del ensayo
    (`examples/read_pages.rs`, sin APK y sin tocar la app instalada):
    - los 14 bloques llenos (1.330 salidas, 3,7 MB) en **3,5 s** de trabajo
      más 0,2 s de descarga, en páginas de 100 como pide la app (tres
      vueltas: 3,53, 3,55 y 3,55 s). En la PC, el mismo binario tardó 1,2 s;
    - 2,7 ms por salida; un bloque lleno solo, 0,55 s, y uno vacío, 0,37 s;
    - la cadena entera (274 bloques, 17.650 salidas, 48 MB), 42 s;
    - una hora a ritmo completo (unas 1.000 salidas con un coinbase de una)
      serían unos 3 s, y un día de bloques llenos, un minuto y 62 MB. Es
      el motor solo: falta medir la app entera en el teléfono.
  - El 15/12 y el 17/12 juntos cubren la hora; falta una hora a ritmo
    completo (30 bloques) en una máquina con la CPU libre, y lo mismo en un
    servidor como las semillas. Quedó en
    [MAINNET-CAPACITY.md](MAINNET-CAPACITY.md#an-hour-of-full-blocks).

  Propuestas que salieron del ensayo, hechas el 15/12 en la rama
  `almacen-bloques-mempool` (para la 5.4.1, sin consenso nuevo):
  - [x] **Bloques en binario, con la cabecera aparte, y zstd en RocksDB.**
    - Un bloque lleno ocupa lo que pesa, 12 a 13 MB, y un 7 % menos ya
      comprimido: unos 9 GB por día con bloques llenos, no 19.
    - Los bloques en JSON de un nodo anterior se siguen leyendo, y el nodo
      los convierte solo, en segundo plano, la primera vez que arranca.
    - Para volver a la 5.4.0, con el nodo parado:
      `quantic-pq-node blocks-format --db DIR --to json`.
    - Medido sobre una copia de la base de un nodo de la testnet (24.871
      bloques): de 1,78 GB a 0,96 GB, y la conversión tardó 25 s. Los
      bloques que da el API son idénticos byte a byte antes y después, y la
      5.4.0 lee la base devuelta a JSON.
    - El nodo nuevo, sobre esa base vieja, alcanzó a la red en 31 s mientras
      la convertía.
  - [x] **Solo la cabecera de la punta** en `/status`, al recibir cada pago
    (`SUBMIT_TX` y la bajada del mempool), en la revalidación del mempool,
    en la plantilla del Stratum y en `/mining`.
    - `/mining` leía 180 bloques enteros: pasó de 527 ms a 7 ms.
    - `/blocks/stats` pasó de 538 ms a 56 ms.
    - Aplicar un bloque todavía lee entero a su padre: está en el código de
      consenso, compartido con Zenith, y en binario cuesta milisegundos.
  - [x] **El mempool se guarda en disco.**
    - Cada pago se escribe en la base al entrar y se borra al salir.
    - Al arrancar, el nodo vuelve a revisar los guardados, con la prueba, y
      se queda con los que la cadena todavía acepta.
    - Antes, si todos los nodos se reiniciaban a la vez, se perdían los
      pagos pendientes, y sus notas quedaban reservadas hasta vencer, a los
      30 bloques. Pasó en el ensayo con 40 pagos.
- [x] **La regla de 2 de 3 a 4 de 6** (D12), con pruebas (13/12):
      `two_of_three_opens_to_four_of_six_and_neither_side_signs_alone`. El
      nodo y `zoka-light` leen el mismo archivo de autoridad y coinciden en
      todo:
  - antes de la altura alcanzan dos del equipo;
  - desde ella, ni las tres del equipo ni las tres de afuera solas;
  - sí cuatro, con cualquier mezcla.
- [x] **La rotación de 2 de 3 a 4 de 6 en nodos** (D12), con tres claves de
      prueba en el papel de los operadores de afuera (15/12). Además:
  - con 3 de las 6 caídas la finalidad se frena y salta la alerta;
  - con las nuestras solas no alcanza para firmar.

  Cómo se hizo:
  - Un archivo de autoridad nuevo agregó la rotación en el 383, con umbral 4
    y las claves a1, a2, a4, o1, o2 y o3.
  - Cinco nodos se reiniciaron con el archivo nuevo, en 7 s cada uno.
  - Los tres de afuera sincronizaron 373 bloques desde cero, en 42 a 44 s.

  Lo que pasó:
  - Antes del 383 firmaron solas a1 + a2 (del 371 al 373).
  - Desde el 383, con las del equipo solas (las de afuera apagadas):
    - el checkpoint quedó en el 382 con la punta en el 388;
    - saltó la alerta.
  - Con las de afuera solas:
    - El 385 se completó con firmas parciales del equipo de antes más o1.
      Es legítimo.
    - Desde el 386 no se firmó nada, con la punta en el 390, y saltó la
      alerta.
  - Con cuatro mezcladas se firmó:
    - a1 + o1 + o2 + o3: el 387 en 10 s;
    - a1 + a2 + o1 + o2: el 389 en 5 s.
    - La alerta se resolvió.

  **Para la mainnet:** un nodo que no tiene el archivo nuevo antes de la
  altura sigue con la regla vieja. Lo mostró n3:
  - aceptó el 385 con a1 + a2;
  - rechaza los checkpoints con firmantes nuevos («malformed signed
    checkpoint: signer»);
  - sigue los bloques por trabajo, con el checkpoint viejo.

  El 4 de 6 protege solo a los nodos y billeteras que ya tienen la rotación.
  Por eso la release con la rotación tiene que salir con tiempo antes de la
  altura (ver «Después del lanzamiento»), y el aviso tiene que pedir que
  actualicen nodos, apps y exchanges. Queda como propuesta que el nodo diga
  algo más claro que «malformed signed checkpoint: signer» cuando ve
  firmantes que no conoce, por ejemplo «actualizá: hay una rotación de
  autoridad que este nodo no tiene».
- [x] **La tesorería a la vista** (D11), 15/12, por la API. El ZokaScan de
      ensayo no se probó.
  - `serve --treasury` con las claves de vista de Desarrollo, Liquidez y
    Comunidad.
  - `/treasury` muestra los saldos: 1.999.999,9994, 1.500.000 y 1.000.000.
  - Muestra también los movimientos de Desarrollo: los tres pagos del
    día L, uno por bloque. Cada uno tardó 3,4 s, 4,5 s y 2,9 s en armar la
    prueba y enviarse.
  - `/supply` marca `treasury: true`. El circulante, 504.344,0006, es lo
    emitido menos lo que tiene la tesorería.
  - Con la clave de vista, `restore` contesta «invalid recovery phrase»: la
    clave no trae la de gasto.
  - Detalle: `received_atoms` incluye el vuelto, y `change_atoms` lo da
    aparte.
- [ ] **El recorrido de los tokens del premine** (pedido del usuario el
      13/12). Lo practica el usuario de punta a punta, con billeteras de
      prueba, en una mainnet de ensayo en la PC; al final se tira todo:
  1. Crear las cuatro billeteras como en la ceremonia, con la frase en
     papel: Desarrollo, Liquidez, Comunidad y Operaciones.
  2. Génesis con el premine a la `ZQKEY…` de Desarrollo.
  3. Armar el archivo de la tesorería con las tres claves de vista, encender
     el nodo con `serve --treasury` y ver las tres en la página «Tesorería»
     del ZokaScan de ensayo.
  4. En la apertura, restaurar Desarrollo en ZSilent Mainnet con sus 24
     palabras y hacer los tres pagos, uno por bloque: 1.500.000 a Liquidez,
     1.000.000 a Comunidad y 500.000 a Operaciones.
  5. Sacar Desarrollo de ZSilent y ver que «Tesorería» la sigue mostrando con
     2.000.000 menos las comisiones. ZSilent no lo tenía: se agregó el 13/12
     en la rama `sacar-billetera` (b647716), en Settings › Wallets › Remove,
     con la frase confirmada y el nombre escrito. De paso se arregló «Clear
     all data», que en la 5.3.0 no borraba las billeteras de Quantic (estaban
     en otra carpeta) aunque decía que sí. Desde el 13/12 está también en
     `mainnet-apps` (f4bb58b, con la 5.3.0; 118 pruebas pasan), que es la
     ZSilent Mainnet del ensayo.
  6. Un tramo del mes: restaurar Desarrollo otra vez y pagar 83.333,33 a
     Operaciones.
  7. Una venta: pagar desde Operaciones al depósito de Bitnex (dirección con
     código) y ver que lo acredita.

  Se anota cuánto tarda cada paso y qué le cuesta al usuario. Lo que cueste
  se arregla en ZSilent o en [MAINNET-GENESIS.md](MAINNET-GENESIS.md) antes de
  la fase 4.

### Fase 4 (5 al 20/1): servidores y claves

- [ ] Un nodo de la mainnet en cada VPS de hoy, al lado del de la testnet,
      con servicio, puertos y carpeta propios. Antes se mide la memoria y el
      disco.
  - [x] Medido el 17/12, solo leyendo: los dos VPS están casi ociosos (CPU
        del 2 al 3,5 %, 1 a 1,3 GB de 7,75 en uso, 90 y 74 GB libres, sin
        swap). La mainnet entra al lado de la testnet; el límite es el disco
        con bloques llenos ([MAINNET-VPS.md](MAINNET-VPS.md)).
  - [x] Kit escrito sin correr (17/12, rama local `fase4-vps`):
        `scripts/vps/mainnet-vps.sh` y `scripts/vps-mainnet-instalar.ps1`.
        Incluye el servicio `zoka-mainnet` con usuario, binario, carpetas y
        puertos propios (P2P 4435/udp, API 9240 y 9241), ufw, la clave
        cifrada, el túnel aparte y los límites de memoria.
  - [ ] Correrlo: `preparar` antes de la ceremonia, `clave` en ella y
        `encender` el día L.
  - [ ] El servidor del pool: la consulta a Contabo y las alternativas están
        en [POOL-SERVIDOR.md](POOL-SERVIDOR.md). La consulta la manda el
        usuario. El de la testnet ya corre en el VPS 2 desde el 18/12
        (testnet-pool.zoka.network, `serve --pool`, 0 %; con la 5.5.0 desde
        el 22/12).
  - [x] **Choque de puertos en el VPS 2** (visto y resuelto el 22/12): el
        kit usaba P2P 4434/udp para la mainnet, y el pool de la testnet ya
        escucha ahí (`--bind 0.0.0.0:4434`). El kit pasó al **4435/udp**,
        libre en los dos VPS; el pool no se tocó. `preparar` igual corta si
        el puerto está ocupado.
- [ ] Ceremonia de 2 de 3 (PC + VPS 1 + VPS 2) con claves nuevas, y la
      billetera del premine creada sin conexión.
- [ ] **Las tres billeteras de la tesorería** (D10 y D11), creadas sin
      conexión y con la frase solo en papel:
  - la fría del premine, que queda como **Desarrollo**;
  - **Liquidez**;
  - **Comunidad**.

  De cada una sale su clave de vista completa
  (`show-view-key` sin `--incoming`), que se publica.
- [ ] API, explorador y billetera web de la mainnet, y la mainnet en las
      alertas.
- [ ] **Página «Tesorería» en el ZokaScan de la mainnet** (D11): las tres
      billeteras con su saldo y sus movimientos, leídos con las claves de vista
      publicadas. Al lado, el calendario de Desarrollo, para comparar lo
      liberado con lo prometido.
  - [x] Código (13/12, rama `tesoreria` de zokaexplorer, sin publicar):
        página `/treasury`, en el menú solo en la mainnet; cada billetera
        con saldo, entradas, salidas (un pago cuenta lo que salió, no el
        vuelto), dirección, clave de vista y el botón «Check it yourself»
        que la lleva a My wallet; abajo, el reparto del premine. Además el
        calendario de Desarrollo (fcdc5ac): desde la hora del bloque 2
        cuenta los tramos vencidos, compara lo que salió con lo permitido y
        dice si va dentro del calendario o adelantada.
  - [ ] En línea, con el nodo del explorador leyendo el archivo de la
        tesorería.
- [ ] **Circulante** en la API (`/supply/circulating`): lo emitido menos lo
      que tienen las billeteras de la tesorería, leído con sus claves de vista.
      Corrige la regla del 10/12, que dejaba afuera todo el premine.
  - [x] Código (13/12, rama `mainnet-decisiones-1312`): el nodo del
        explorador corre `serve --treasury ARCHIVO`; el archivo
        (`zoka-quantic-treasury-v1`) lleva la red, y de cada billetera el
        nombre, una nota y la clave de vista completa (una de entradas se
        rechaza). Lee 3 bloques por debajo de la punta y vuelve a empezar si
        hubo una reorganización. `GET /treasury` da el informe;
        `/supply` y `/supply/circulating` usan la nueva regla, y mientras
        lee por primera vez responden «todavía leyendo» (503) en vez de un
        número a medias. Sin `--treasury` queda la regla vieja.
  - [ ] El archivo de la mainnet, con las tres claves de la ceremonia, en el
        VPS del explorador.

### Fase 5 (20 al 31/1): apps, textos y ensayo 3 en los VPS

- [ ] Ensayo 3 sobre los VPS con claves descartables de ensayo.
  - **Decidido por el usuario el 18/12:** se conserva la traba que impide
    usar las claves reales de la mainnet antes del génesis. La ceremonia
    y sus claves quedan reservadas para el lanzamiento.
  - El código ya está publicado en la 5.5.0 (22/12): el nodo, `zoka-light`,
    el WASM y el motor del teléfono verifican checkpoints atados al génesis.
    Falta que ZKAPriv y la billetera web lo llamen (ramas, sin publicar
    hasta esta fase).
    - **Hecho en ramas el 22/12** (en GitHub y GitLab, sin publicar ni unir
      a `main`):
      - ZKAPriv, `checkpoint-genesis-app` (desde `main` 479b36a, la 4.2.3):
        - `0d59e57`: el motor sigue al nodo 5.5.0 (en `native/Cargo.lock`
          solo cambia `zoka`);
        - `a24c145`: los dos caminos del checkpoint (`starkSync` por P2P y
          `confirmCheckpoint` por HTTPS) pasan por una sola función. En la
          testnet, `verify_checkpoint` como siempre. En la mainnet,
          `verify_checkpoint_on` con el génesis compilado o, en un ensayo,
          el de `ZOKA_CHECKPOINT_GENESIS` (la app de ensayo la pone con
          `Os.setenv` antes de llamar al motor). Sin génesis no vale ningún
          checkpoint de la mainnet;
        - 7 pruebas del motor en la PC: un checkpoint real de la testnet v3
          (el 29.505) verifica igual que antes; uno de la mainnet firmado
          sobre el génesis A no vale sobre el B, ni sin génesis;
        - `25078e7` (22/12 noche): los `.so` de los dos ABIs recompilados
          sobre la 5.5.0 con `native/build-android.ps1`, en el `target`
          propio del worktree. armeabi-v7a `02a13dce…` y arm64-v8a
          `777f20d0…` (antes `ece8669b…` y `3cd87174…`, de la 5.3.1).
          Los dos traen el camino nuevo (`ZOKA_CHECKPOINT_GENESIS`) y los
          símbolos JNI de siempre;
        - pruebas JVM (`gradlew test`): debug y release de core 5,
          security 5, network 58 y ui 42, todas aprobadas. Fallan las
          de `FreshBalanceRevalidationTest` en release y staging: el
          `ZokaRepository` viejo llama a `Log.e`, que no está simulado
          en la JVM. Es Kotlin de antes, igual que en la 4.2.3: esta
          rama solo toca `native/`. APK debug de testnet armado.
      - ZKAPriv, `mainnet-apps-genesis` (desde `mainnet-apps` 82ec4c3,
        la build de mainnet sobre la 4.1.1):
        - `c73330d`: une `checkpoint-genesis-app`. Conflictos
          resueltos conservando las dos:
          - `app/build.gradle.kts`: la versión 4.2.3 (28), con el id,
            los nombres y la clave propia de la mainnet;
          - `native/Cargo.lock`: `zoka` 5.5.0;
          - `Dashboard.kt`: las fases de sincronización de la 4.2.x,
            con «Quantic Mainnet · Connected» en la mainnet;
          - `Send.kt`: la confirmación de la 4.2.3 (el PIN debajo de la
            huella y el bloqueo que no borra el pago), con el símbolo de
            la red en sus dos textos.
          `native/src/stark.rs` se unió solo: `normalize_phrase`,
          `zoka_id_input` y `keep_published` de `mainnet-apps`, y el
          checkpoint sobre el génesis;
        - `d581f1a`: vuelve a unir `checkpoint-genesis-app` para traer
          `25078e7`;
        - `3565ce9`: los `.so` del motor unido, que no son los de
          `checkpoint-genesis-app`: armeabi-v7a `0eeae9fb…` y arm64-v8a
          `5dbd28ef…`. **Ojo:** volver a correr `build-android.ps1`
          después del merge no pisó los `.so` que había traído git; se
          copiaron a mano desde `native\target\<triple>\release` y se
          controlaron los hashes;
        - pruebas JVM: debug y release de core 5, security 5, network 63
          y ui 42, aprobadas; la misma de `FreshBalanceRevalidationTest`
          falla una vez en staging. APK debug de testnet y de mainnet
          (`com.zoka.zkapriv.mainnet.benchmark`, «ZKAPriv Debug»,
          armado con `-Pzkapriv.api=https://api.zoka.network` y un
          explorador provisorio) armados.
      - Los APK de prueba están en `C:\tmp\zoka-wt\fase5-apks`. No se
        instalaron.
      - Billetera web, `checkpoint-genesis-web` (desde `main` e36ab13):
        - `0e985e5`: une `fase3-direcciones` (la build de mainnet de
          `mainnet-apps` y los vectores del lanzamiento). El pool y el
          faucet de la testnet quedan solo en la build de testnet;
        - `17850c1`: el WASM del nodo 5.5.0, con
          `confirmCheckpointOnGenesis`;
        - `975e3a6`: la build de mainnet pide
          `VITE_ZOKA_CHECKPOINT_GENESIS` y confirma cada checkpoint sobre
          ese bloque 1. La de testnet sigue con `confirmCheckpoint`;
        - vitest: 54 aprobadas (1 salteada, como antes); builds de testnet y
          de mainnet. Sin la variable, la de mainnet no se arma.
      - En las dos, el génesis sale de la build o del entorno, nunca del
        servidor: uno que sirviera otra cadena podría dar también su
        bloque 1.
  - En el ensayo, las billeteras livianas tienen que verificar sobre el
    bloque 1 del ensayo:
    - la web, con `confirmCheckpointOnGenesis`;
    - ZKAPriv, con `stark_mobile::verify_checkpoint_on` o la variable
      `ZOKA_CHECKPOINT_GENESIS`.
  - **Hecho en rama el 23/12:** ZKAPriv, `mainnet-apps-ensayo` (desde
    `mainnet-apps-genesis` 3565ce9; en GitHub y GitLab, sin publicar):
    - `022531d`:
      - la build de mainnet pide `-Pzkapriv.checkpointGenesis=<64 hex>`
        y sin él no se arma, igual que la web;
      - `-Pzkapriv.checkpointAuthority=<archivo>` lleva el archivo de
        autoridad de un ensayo. Se revisa al armar como lo lee el nodo:
        esquema, `chain_id`, campos, largo de las claves, umbral y
        rotaciones;
      - el archivo va solo en el armado debug: con él, cualquier tarea
        release o staging falla, así que un APK firmado nunca cree en
        claves de ensayo;
      - `CheckpointTrust`, llamado primero en
        `Application.attachBaseContext`, pone `ZOKA_CHECKPOINT_GENESIS` y
        `ZOKA_CHECKPOINT_AUTHORITY_FILE` con `Os.setenv`, y copia el
        archivo a `noBackupFilesDir` comprobando su SHA-256;
      - con el génesis compilado, el motor ignora las dos variables. La
        testnet no cambia;
      - `scripts/clave-apk-mainnet.ps1 -Compilar` pide `-Genesis`;
    - `c9c5bd8`: `ViewKeyScopeTest` tenía fijos los prefijos de la
      testnet y fallaba en una corrida de mainnet. Solo cambia la
      prueba;
    - pruebas JVM debug en las dos configuraciones: core 5, security 5,
      network 68 (5 nuevas) y ui 42, todas aprobadas. Gradle rechaza los
      casos malos: testnet con génesis, mainnet sin génesis, autoridad
      de otra cadena o con una clave corta, y release con autoridad;
    - el APK debug de mainnet con una autoridad de prueba (claves
      inventadas) lleva el archivo con el mismo hash y los `.so` de
      `native/jniLibs`. Está en `C:\tmp\zoka-wt\fase5-apks` y no se
      instaló: el teléfono no estaba conectado.
  - Falta para el ensayo 3:
    - ~~la billetera web no podía recibir las claves del ensayo~~:
      **hecho en ramas el 23/12** (en GitHub y GitLab, sin publicar ni
      unir a `main`), con la función nueva que eligió el usuario:
      - nodo, `wasm-autoridad-ensayo` (desde `main` bead85a9), `87e3a046`:
        - `zoka-light`: `verify_for_declared_chain_on_rehearsal(génesis,
          archivo)` verifica con la autoridad del archivo del ensayo, sobre
          su bloque 1. Vale solo para la mainnet mientras su génesis no
          está compilado (`rehearsal_allowed`, como `authority_env_allowed`
          en el nodo); después, y en las otras cadenas, es lo de siempre;
        - un archivo mal escrito da `CheckpointError::BadAuthority` con el
          motivo;
        - el WASM suma `confirmCheckpointOnRehearsal(json, génesis,
          autoridad)`;
        - pruebas: `zoka-light` 2 + 7 (1 a pedido) y las 8 del WASM. Entre
          ellas, una rotación, otro bloque 1, otras claves, una sola firma,
          archivos malos, y la testnet igual con basura en lugar del
          archivo. `cargo check --tests --features quantic-pq` del nodo
          entero, sin errores;
        - una prueba a pedido (`write_a_rehearsal_fixture`) escribe un
          ensayo firmado con claves de prueba para la web;
      - billetera web, `checkpoint-autoridad-web` (desde
        `checkpoint-genesis-web` 975e3a6):
        - `cbfbfea`: el WASM de `87e3a046`;
        - `8d6c522`: el armado lee `ZOKA_CHECKPOINT_AUTHORITY_FILE`, la
          misma variable del nodo y del teléfono, y la revisa como el
          nodo. Solo la acepta un armado de mainnet; el de testnet se
          frena. Sin prefijo `VITE_`, así la ruta nunca llega a la
          página;
        - con el archivo, cada checkpoint pasa por
          `confirmCheckpointOnRehearsal`; sin él, como antes;
        - vitest: 57 aprobadas (3 nuevas), 1 salteada como antes. El WASM
          real confirma el checkpoint del ensayo y rechaza los cambiados;
          el núcleo de la billetera lo confirma durante una
          sincronización;
        - armados: los malos se frenan con el motivo. Con el archivo, las
          claves quedan solo en el worker de la billetera;
    - semillas: el motor toma las de la mainnet de
      `docs/quantic-pq-mainnet-network.v1.json`, compilado adentro, que
      hoy no tiene ninguna (`pre-genesis`). Para leer por P2P en el
      ensayo hace falta un motor con las semillas del ensayo; sin
      ellas queda solo el camino HTTPS (`-Pzkapriv.api`);
    - API y explorador del ensayo para `-Pzkapriv.api` y
      `-Pzkapriv.explorer`;
    - probar el APK en el teléfono de 32 bits (lleva los dos ABIs) y unir
      a `main` cuando se publique la fase 5.
    - 23/12: motor armeabi-v7a compilado con las semillas del ensayo
      (73,7 min con la PC ocupada) y APK de ensayo probado en el teléfono:
      billetera nueva, la misma dirección que da la CLI con esa frase,
      200 ZOKA cobrados de la web y 50 pagados a ZSilent (prueba de 5,9 s
      según la app). Leyó por HTTPS de api.zoka.network, con 0 pares: el
      camino P2P no se ejercitó. Tres textos corregidos después (zkapriv
      `baa4c54`): la tarjeta decía «QUANTIC TESTNET», «Reads from»
      mostraba el explorador y el ícono del saldo se leía «ZKA».
- [x] Apps de ensayo con las claves públicas de ensayo (23/12). Las finales
      llevan las claves de la ceremonia y el génesis definitivo.
  - ZSilent Mainnet (MSI `mainnet-apps-550`) y ZKAPriv Mainnet (APK de
    prueba) contra el ensayo 3, con pagos ZSilent → web → teléfono →
    ZSilent; los tres cobraron con su memo y el Zoka ID del destinatario
    coincidió en cada envío.
- [ ] Textos [publica]: sin la condición de la revisión externa en
      `SECURITY.md`, `EXTERNAL-REVIEW.md`, la hoja de ruta de zoka.network
      (pasa al primer trimestre de 2027), los papers y el anuncio.
  - [x] La hoja de ruta de la web y los papers 2.9 (12/12, publicados).
  - [x] «Q1 2027» en la hoja de ruta de la web, con cada paso en su fecha
        original y «hecho y adelantado» al lado de lo que salió antes
        (22/12, zokaweb 766f940); «first quarter of 2027» en README,
        EXCHANGE-INTEGRATION, EXTERNAL-REVIEW y LISTADO-DATOS (e84dc8a8).
  - [x] `SECURITY.md` y `EXTERNAL-REVIEW.md` (13/12, rama `api-mejoras`,
        1cf82532): el programa de recompensas ya no espera una revisión de
        afuera y paga desde la billetera Comunidad; la sección 8 dice cómo
        sumarse en vez de qué pedir en un presupuesto; el alcance suma la
        API, la tesorería y la apertura a 4 de 6.
  - [ ] El anuncio.
- [ ] Montos del programa de recompensas (se deciden en enero) y papers 3.0.
      Las recompensas se pagan desde la billetera Comunidad (D10).
- [ ] Textos del premine [publica]: el reparto, el calendario de Desarrollo y
      las tres claves de vista, en los lugares donde hoy dice solo «5.000.000
      para el equipo, sin bloqueo»:
  - [x] la página de tokenomics y la sección 07 de zoka.network (13/12,
        rama `tesoreria` de zokaweb, d99da79);
  - [x] los papers 2.10 (13/12, misma rama, aacea6a): el reparto, las claves
        de vista, el calendario de Desarrollo y, en los checkpoints, la
        apertura a 4 de 6. Los PDF están armados; papers.md ya no habla de
        una revisión externa;
  - [x] [LISTADO-DATOS.md](LISTADO-DATOS.md), que ya trae la pregunta de los
        formularios sobre si está bloqueado;
  - [ ] el anuncio.

  Las dos ramas `tesoreria` (zokaweb y zokaexplorer) salen juntas, con OK.
- [x] **Guía para operadores de autoridad** (D12), escrita el 13/12 en
      [AUTHORITY-OPERATOR.md](AUTHORITY-OPERATOR.md), en inglés porque es para
      operadores de afuera. Trae:
  - lo que hace falta: un servidor propio, que esté prendido casi siempre,
    alertas y respaldo de la clave;
  - la ceremonia de la clave;
  - qué pasa si el operador se cae;
  - cómo se lo saca por altura.

  Al escribirla salió que `authority-restore` solo anda en Windows y que
  `authority-backup` solo acepta claves que ya están en el archivo de
  autoridad. Quedó corregido en el manual de operación (caso 2), en
  MAINNET-GENESIS.md y en el texto que imprime `authority-keygen`.

### Fase 6 (T−7, la semana antes del día L)

- [ ] Código congelado; binarios, MSI y APK probados contra el ensayo 3.
- [ ] Anuncio escrito y aprobado; aviso a SafeTrade y a Blockspot (lo manda
      el usuario).
- [ ] El usuario elige el día cuando el ensayo 3 sale sin fallas.

### Fase 7 (día L) [publica]

- [ ] Génesis, hash y hora de apertura fijados, compilar, firmar y publicar,
      semillas y autoridad, sitios y anuncio
      ([MAINNET-GENESIS.md](MAINNET-GENESIS.md)).
- [ ] Controles a T+1 h y T+24 h.
- [ ] Desde el bloque 2, cuando el premine ya se puede gastar, tres pagos de
      la billetera fría (D10, D11), uno por destinatario porque cada pago
      tiene uno solo. El vuelto de cada pago paga el siguiente cuando se
      confirma:
  - 1.500.000 a Liquidez;
  - 1.000.000 a Comunidad;
  - 500.000 a la billetera de operaciones del equipo. Es el 20 % de
    Desarrollo, libre para vender desde el génesis.

  Quedan 2.000.000 en Desarrollo, y se ve en la página «Tesorería».
- [ ] Cada mes, durante 24 meses, Desarrollo libera 83.333,33 a la billetera
      de operaciones. El último tramo ajusta el redondeo.

## Dónde estamos

**Ya está (y no cambia para la mainnet):**

- **Pool privado STARK:**
  - gasto autorizado dentro de la prueba;
  - prueba v4 (160 consultas, blowup 8, Keccak en el Merkle de FRI y el
    transcript);
  - formas de pago 2, 4 y 8 → 2, con comisión exacta;
  - la mainnet tiene la v5 desde el bloque 1: la v4 con nullifiers que salen
    de una clave que lleva la clave de vista completa (T1, 23/12,
    [T1-GASTOS-A-LA-VISTA.md](T1-GASTOS-A-LA-VISTA.md)).
- **Cifrado y transporte postcuánticos:** notas con X-Wing y TLS del P2P con
  X25519MLKEM768.
- **Checkpoints:** firmas híbridas (Ed25519 + ML-DSA-65), autoridad de k de n,
  un checkpoint por bloque desde la 5.1.6, persistencia atómica.
- **Billetera liviana** (teléfono y web): contrasta lo que baja con el
  checkpoint firmado.
- **Kit para exchanges:** direcciones integradas, `quantic-pq-wallet-rpc`,
  `finalized`, crédito en dos etapas (probado en Bitnex).
- **Releases firmadas** (clave `61c2afa5…`) y `zoka release verify`.
- **Revisiones propias:** fuzzing (6 objetivos), barrido del circuito y
  `cargo audit`.
- **Documentos:** `SECURITY.md` y [EXTERNAL-REVIEW.md](EXTERNAL-REVIEW.md),
  que en la fase 5 pasa a ser la guía de la revisión del equipo y de los
  usuarios.
- **Direcciones y moneda de la mainnet (9/12):** una sola forma pública `ZQ…`
  de 63 caracteres con el código de cliente adentro (0 = la billetera), la
  completa `ZQKEY…`, Zoka ID con el código incluido y la moneda **ZOKA** (la
  testnet sigue con `zqtest2`, `zqtesti2` y ZKA).
- **Actualizaciones por altura** (`proof_version_allowed`): la mainnet se
  podrá mejorar sin reiniciarla.

**Avance del 8/12 (rama `mainnet-red`):** la mainnet ya está en el código,
como «antes del génesis». Lo hecho está tachado en las etapas 0 y 1, y el
manual del día L es [MAINNET-GENESIS.md](MAINNET-GENESIS.md).

**Avance del 9/12 (misma rama):** las direcciones y la moneda de la mainnet,
decididas por el usuario: `ZQ…` de 63 caracteres para todas las billeteras y
exchanges, `ZQKEY…` para la completa, Zoka ID sobre la dirección entera y
ZOKA. Está en `zoka-pq-pool` (de ahí lo toman el nodo, el teléfono y el WASM),
con vectores fijos en `integrated.rs` y en [ZOKA-ID.md](ZOKA-ID.md). El API dice
el símbolo de su red (`ticker`). Las apps lo muestran en la etapa 3.

**Avance del 12 al 22/12 (publicado en la testnet):**

- **5.3.0** (12/12) y el coinbase compartido desde el 25.000, probado el
  16/12. **5.3.1** (14/12): los arreglos de la prueba de carga. **5.4.0**
  (15/12): `main` pasa a ser la línea de la mainnet entera. **5.4.1**
  (15/12): bloques en binario y mempool en disco.
- **Fase 3 completa** (14 al 18/12): ensayo en la PC, bloques llenos, el
  teléfono de 32 bits y Bitnex como ensayo de listado.
- **Pool sin custodia en línea** (18/12, VPS 2): testnet-pool.zoka.network,
  Stratum `stratum.testnet.pool.zoka.network:3333`, 0 % en la testnet y 1 %
  en la mainnet a una billetera propia del pool, con su clave de vista
  publicada (se crea en la ceremonia). Web con Conectar, Mi minero,
  Estadísticas y castellano/inglés.
- **5.5.0** (22/12, [RELEASE-NODO-5.5.0.md](RELEASE-NODO-5.5.0.md)): el pool
  (`serve --pool`), los checkpoints de la mainnet atados al génesis, la
  traba de las claves reales antes del génesis y el kit de los VPS. En los
  VPS, el pool, la PC, ZSilent, Bitnex y las descargas; aviso en Discord.
- **Sitios** (19 al 22/12): los cinco con el estilo de zoka.network; menú
  «Ecosystem» en zoka.network; tesorería 50/30/20 y papers 2.10 publicados.

**Avance del 10/12 (mismas ramas, solo locales):** con las respuestas del
usuario de ese día:

- **Nombres:** ZSilent y ZKAPriv con el nombre simple para la mainnet y
  «Testnet» en las de hoy (ZSilent `4ede67a`, ZKAPriv `bb2e02c`).
- **Directorio:** cuando se llena, borra la anotación que hace más tiempo
  nadie usa (etapa 1).
- **Circulante:** `/supply/circulating` y `/supply/max` en el API (etapa 3).
- **Reanotarse:** ZKAPriv y la billetera web vuelven a anotar sus direcciones
  si pasó una semana (etapa 3).
- **Alertas por correo** desde Cloudflare, en `tools/alerts-worker/`: en
  línea desde el 10/12, vigilando la testnet (etapa 4).

**No está:**

- **Archivos viejos:** `docs/quantic-mainnet-network.v1.json`,
  `docs/quantic-mainnet-genesis.v1.json` y la constante `QUANTIC_MAINNET_CHAIN_ID`
  (`src/economics.rs`) son del diseño del 21/10 (Ironwood y Halo 2). Lo mismo
  [HOJA-DE-RUTA-mainnet-postcuantica.md](HOJA-DE-RUTA-mainnet-postcuantica.md):
  es historia, no plan.
- **Las apps publicadas solo conocen la testnet.** Desde el 9/12, ZSilent,
  ZKAPriv, la billetera web y ZokaScan saben armarse para la mainnet en ramas
  locales (etapa 3). Falta lo que pide servidores y claves: API, sitios, `.so`
  del teléfono y firma.
- **No hay semillas, claves de autoridad, billetera del premine ni génesis de
  la mainnet.**

## Decisiones del usuario

Cada una dice qué etapa frena. La recomendación va primero.

**Respuestas del usuario del 10/12:**

- **D1:** igual que la testnet (premine de 5.000.000 ZOKA, tope de
  23.000.000, 12 ZOKA por bloque y después 6). No cambia código.
- **D3:** una app por red, con la red fija al compilar.
- **Nombres:** desde el lanzamiento, «ZSilent» y «ZKAPriv» son las de la
  mainnet; las de hoy pasan a «ZSilent Testnet» y «ZKAPriv Testnet». Los ids
  de paquete no cambian (`com.zoka.zkapriv` sigue siendo la de la testnet).
- **Directorio:** cuando se llena, se borra la anotación que hace más tiempo
  nadie usó, en vez de rechazar las nuevas. Va en el nodo 5.2.0, probado
  primero en la testnet.
- **Ensayo (etapa 2):** en la PC, solo mientras dura; al terminar no queda
  nada corriendo.
- **Alertas:** por correo, a la casilla del proyecto, desde Cloudflare (no
  desde un VPS, para que avisen aunque se caiga uno).
- **Circulante** para los sitios de precios: lo minado, sin el premine, que
  se informa aparte como reserva.
- **Orden:** primero todo el código; el alquiler de servidores (D4) va al
  final.
- **Coinbase con varias salidas:** se hace ahora, antes de la mainnet, con un
  tope de 64 salidas. Un pool les paga a sus mineros en el bloque mismo, y
  P2Pool queda listo sin otra actualización. En la mainnet rige desde el
  bloque 2; en la testnet, por altura, con la release que fije esa altura.
  Antes estaba atada a la suba del tope de pagos (27/11), pero las salidas
  del coinbase no llevan prueba: se separan.
- **Ingreso de los mineros al terminar la emisión:** queda como decisión
  pendiente (D9).

**Respuestas del usuario del 12/12:**

- **Fecha:** la mainnet sale en febrero de 2027, con el mapa de arriba. El
  18/12 el usuario pidió decir en público «primer trimestre de 2027».
- **Revisión:** la hacen el equipo y los usuarios. Se saca la condición de
  la revisión externa de los planes y de los textos, junto con los avisos
  que la mencionan. Los textos dicen lo que la red hace.
- **D2:** el ancla en el bloque 2 más una hora de apertura fija en el
  binario. Ningún bloque después del génesis puede tener una hora anterior.
- **D4:** los dos VPS de hoy. La mainnet corre al lado de la testnet, con
  servicios, puertos y carpetas propios.

**Respuestas del usuario del 13/12:** surgieron de una revisión de documentos
que el usuario le pidió a otro asistente. Esa revisión no encontró fallas de
código, pero marcó tres puntos que los exchanges y la comunidad van a
preguntar.

- **D10, reparto del premine:**

  | Parte | Monto | Para qué |
  | --- | --- | --- |
  | Desarrollo | 2.500.000 (50 %) | Sostener el desarrollo y los servidores |
  | Liquidez | 1.500.000 (30 %) | Mercados en exchanges y market maker |
  | Comunidad | 1.000.000 (20 %) | Recompensas por fallas, faucet y premios a quien construya |

- **D11, la tesorería a la vista:**
  - Desarrollo, Liquidez y Comunidad van cada una en su billetera, y se
    publica la clave de vista completa de las tres. Cualquiera ve en ZokaScan
    el saldo y los movimientos, y nadie puede gastar con esa clave.
  - Desarrollo libera el **20 % desde el génesis** (500.000, libres para
    vender y sostener el desarrollo desde el primer día). El resto, 2.000.000,
    sale en 24 tramos mensuales de 83.333,33.
  - Es un compromiso publicado; el consenso no lo impone.
  - La billetera de operaciones, que recibe lo liberado y desde la que se
    vende, no se publica.
- **D12, autoridades:** se lanza con 2 de 3, todas nuestras. Dentro de los 6
  meses se pasa a **4 de 6**, sumando 3 operadores independientes (exchanges
  que listen ZOKA o gente de la comunidad con nodo propio). Así, ni el equipo
  solo ni los de afuera solos alcanzan para firmar. El cambio es por altura,
  sin reiniciar la cadena: el código ya acepta hasta 8 firmantes y un umbral
  nuevo en cada rotación.
- **D13, capacidad:** la mainnet arranca con 16 pagos por bloque, unos 11.500
  por día. Cada pago tiene un solo destinatario: crea siempre 2 salidas, el
  pago y el vuelto (`TRANSFER_OUTPUTS`), y gasta 2, 4 u 8 entradas. Un exchange
  no puede juntar varios retiros en un pago. En la fase 3 se mide una hora
  de bloques llenos y el resultado se publica. El tope se sube por altura
  cuando el uso pase la mitad (un promedio de más de 8 pagos por bloque
  durante una semana), probado antes en la testnet.

| # | Decisión | Recomendación | Frena |
| --- | --- | --- | --- |
| D1 | **Economía de la mainnet** | **Decidida el 10/12:** igual que la testnet | — |
| D2 | **Arranque de la dificultad.** La ASERT se anclaba en la hora del génesis: cada hora entre el bloque 1 y la apertura eran unos 30 bloques baratos para el primero que minara | **Decidida:** ancla en el bloque 2 (8/12) y hora de apertura fija en el binario (12/12), así el bloque 2 no se puede fechar hacia atrás | — |
| D3 | **Apps por red** | **Decidida el 10/12:** una app por red, con la red fija al compilar | — |
| D4 | **Servidores de la mainnet:** los dos VPS de hoy (4 CPU, 7 GB, más de 70 GB libres) o dos VPS nuevos | **Decidida el 12/12:** los dos VPS de hoy, con la mainnet al lado de la testnet | — |
| D5 | **Custodia de las claves:** autoridad de 2 de 3 (PC + 2 VPS, como en la testnet) y billetera del premine | Mismo esquema de 2 de 3 con claves nuevas, y una billetera del premine creada sin conexión, con la frase solo en papel; al génesis le alcanza su dirección | 4 |
| D6 | **Revisión y recompensas** | **Decidida el 12/12:** la revisión es del equipo y de los usuarios. Quedan los montos del programa de recompensas de `SECURITY.md`, que se deciden en enero | 5 |
| D7 | **Asesoramiento legal y fiscal** del premine y del listado | Hacerlo en paralelo; no frena lo técnico | 7 |
| D8 | **Día de lanzamiento** | En el primer trimestre de 2027. El usuario elige el día cuando el ensayo 3 (fase 5) sale sin fallas | 7 |
| D10 | **Reparto del premine** | **Decidido el 13/12:** Desarrollo 50 %, Liquidez 30 %, Comunidad 20 % | 5 |
| D11 | **Qué se demuestra del premine** | **Decidido el 13/12:** claves de vista públicas; Desarrollo libera el 20 % al génesis y el resto en 24 meses | 4 |
| D12 | **Autoridades independientes** | **Decidido el 13/12:** 4 de 6 dentro de los 6 meses del lanzamiento | — |
| D13 | **Tope de pagos por bloque** | **Decidido el 13/12:** 16 al génesis, medido en la fase 3, se sube por altura con más de la mitad de uso | 3 |
| D14 | **Vida media y hora de los bloques** (punto 3.3 de la prueba de carga del 13/12) | **Hecho el 14/12 en la rama `prueba-carga-1312`:** vida media de 30 min y hora adelantada de 30 min como mucho; la dificultad inicial sigue en 16 bits; la testnet no cambia | — |
| D9 | **Los mineros cuando termina la emisión** (unos 7,4 años después del génesis): cobran solo las comisiones, que son fijas, así que como mucho unos 0,013 ZOKA por bloque con 16 pagos. La página de tokenomics promete suministro fijo, sin emisión de cola | Decidirlo junto con la economía de la mainnet. Hay tiempo: se puede cambiar por altura (comisiones o capacidad), pero cuanto antes se diga, mejor | — |

## Etapas

Cada etapa en su rama, con un commit por paso. Nada se publica sin el OK del
usuario (releases, `main`, servidores, sitios).

### Etapa 0: congelar el protocolo (sin código)

Lo que no se puede cambiar después del génesis sin una actualización de red
queda escrito con su valor y el lugar del código:

- [x] Memo de 512 bytes, comisión exacta (100 atoms por nota de la forma),
      maduración, ventana de anclas (30 bloques).
- [x] Direcciones (9/12): una sola forma pública `ZQ…` de 63 caracteres, con
      el código de cliente adentro (0 = la billetera); la completa `ZQKEY…`;
      Zoka ID sobre la dirección entera. Moneda: ZOKA.
- [x] Formato de transacción y de bloque, tope de 16 pagos por bloque
      (decidido el 27/11), bloque de 120 s.
- [ ] Emisión (D1), ASERT (vida media, dificultad inicial revisada con los
      datos de la testnet) y su anclaje (D2). El anclaje (D2) ya está. La
      emisión queda igual a la de la testnet hasta que el usuario decida D1.
      La ASERT quedó revisada el 14/12 (D14): vida media de 30 min, 16 bits
      iniciales y 30 min de hora adelantada como mucho.
- [x] Prueba v5 desde el bloque 1 (la v4 con la clave de nullifiers, T1 del 23/12)
      y regla de autoridad (híbrida, k de n).
- [x] Coinbase de hasta 64 salidas desde el bloque 2 (decidido el 10/12, rama
      `coinbase-varias-salidas`). En la testnet, desde el bloque 25.000
      (`ledger::TESTNET_COINBASE_OUTPUTS_HEIGHT`), con el nodo 5.3.0.
- [x] Documento [MAINNET-PROTOCOLO.md](MAINNET-PROTOCOLO.md) con la tabla.
      Cualquier cambio posterior va por altura, como en la testnet.

Las mejoras ya planeadas no frenan la mainnet: entran después, por altura.
Son la comisión según la ocupación y la poda de pruebas debajo de un
checkpoint.

### Etapa 1: la mainnet en el código (pide D1 y D2)

- [x] `Profile::MAINNET` en el nodo, con:
  - chain id propio: `zoka-quantic-mainnet` (sin número: no se reinicia);
  - red 1 del pool y RandomX;
  - API en el 9240 (la testnet usa el 9140), para que las dos redes convivan
    en la misma PC; Stratum y P2P se eligen al arrancar;
  - manifiesto propio (`docs/quantic-pq-mainnet-network.v1.json`, sin
    semillas hasta la etapa 4) y relays activados;
  - claves de autoridad en un solo archivo, que compilan el nodo y
    `zoka-light` (`crates/zoka-light/authority/quantic-mainnet.json`, vacío
    hasta la etapa 4). Con el génesis fijo, las variables de entorno de la
    autoridad no valen para la mainnet;
  - génesis sin fijar hasta el día L. Mientras tanto, el nodo la sirve solo con
    `--pre-genesis yes` (el ensayo).
- [x] Ids de cadena de la mainnet en `zoka-light`, en el WASM de la billetera
      y en `stark_pool_network`. El motor del teléfono elige la red por nombre
      y ya la conoce.
- [x] El anclaje de la ASERT según D2, con pruebas. Ancla en el bloque 2. De
      paso, el objetivo de cada bloque ya no recorre toda la cadena: cada
      bloque guarda la hora del ancla. La testnet sigue con su regla, y una
      prueba compara con la fórmula de la 5.1.x.
- [x] Pruebas de que las redes no se mezclan:
  - bloques, direcciones, manifiestos y checkpoints de una red rechazados en
    la otra;
  - una billetera de testnet no abre en la mainnet, ni al revés;
  - el saludo P2P ya rechazaba otra cadena.
- [x] Emisión: el bloque 1 lleva el premine a la dirección dada. El
      subsidio y el tope son los de la testnet, con sus pruebas (D1).
- [x] Archivos viejos: quedan donde están, porque el código de Orchard los
      incluye. [MAINNET-PROTOCOLO.md](MAINNET-PROTOCOLO.md) dice que son del
      diseño del 21/10.
- [x] El comando que crea el bloque 1: `zoka quantic-pq genesis`. Y
      `scripts/mainnet-genesis.py`, que además fija el hash y activa el
      manifiesto. Para la ceremonia está
      `zoka quantic-pq-node authority-keygen`.

- [x] **Directorio de direcciones cortas** (decidido el 10/12). Cuando un
      nodo llega a 1.000.000 de anotaciones, borra la que hace más tiempo
      nadie usa: ni guardada, ni pedida de nuevo, ni buscada. Antes rechazaba
      las nuevas.
  - Cada uso renueva la hora, como mucho una vez por hora.
  - El borrado va en el mismo lote atómico que la anotación nueva.
  - Al arrancar, las anotaciones de la 5.1.x reciben su hora una sola vez.
  - Las monedas nunca dependen del directorio: solo el cobro por la `ZQ…`
    corta.
  - Las pruebas están en `stark_directory.rs`.
- [x] **Reanotarse:** `stark_mobile::keep_published` busca primero la
      dirección (y esa búsqueda ya cuenta como uso). Si un nodo la borró, la
      vuelve a anotar.

Puede salir en una versión del nodo (5.2.0) con la mainnet «antes del
génesis»: el binario la conoce, pero solo la sirve para un ensayo. Para la
testnet no cambia nada.

### Etapa 2: ensayo general (pide la etapa 1)

Una red privada con el mismo binario y un chain id de ensayo, que después se
tira:

**Hecho el 10/12 en la PC.** El informe, con lo que falló, está en
[MAINNET-GENESIS.md](MAINNET-GENESIS.md#ensayo-general-del-1012-etapa-2).

- [x] Génesis con premine a una billetera de ensayo; medir el arranque de la
      ASERT (D2): 94 s de promedio con 16 bits y una PC con 2 hilos.
- [x] Cuatro nodos, tres claves de autoridad, un checkpoint por bloque.
- [ ] Minería con XMRig desde la PC y pagos entre ZSilent, ZKAPriv y la
      billetera web de ensayo.
  - [x] XMRig y pagos con la billetera de línea de comandos (a la `ZQ…`
        corta y a una de exchange).
  - [ ] Las apps: con sus builds de mainnet apuntando al ensayo (T−7).
- [x] Bitnex contra la red de ensayo: depósito, crédito, finalidad y retiro
      (17/12, etapa 6).
- [x] Fallas provocadas:
  - una semilla caída, y toda la red reiniciada a la vez;
  - una autoridad caída (siguió con 2 de 3) y dos caídas (se frenó la
    finalidad y sonó la alerta);
  - una semilla recuperada desde su respaldo, con una base vacía.
- [x] Rotar una clave de autoridad por altura, sin reiniciar la cadena.
  - [x] El camino (10/12): `rotations` en el archivo de autoridad. Desde cada
        altura firma otro conjunto; el nodo, el teléfono y la billetera web
        verifican cada checkpoint con el de su altura. Detalle en
        [CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md).
  - [x] Probado en el ensayo: a1 salió y a4 entró en el bloque 12.
- [x] Informe con lo que falló y cómo se arregló. Lo que falló: XMRig colgado
      tras un inicio de sesión rechazado (arreglado en `ed321dfd`) y firmas
      parciales trabadas con direcciones viejas. Lo segundo lo decidió
      arreglar el usuario el 10/12: desde el nodo 5.2.0 el que llama también
      se trae las parciales del par (`PARTIALS`).

### Etapa 3: las apps para la mainnet (pide D3)

**Avance del 9/12 y el 10/12 (ramas `mainnet-apps`, solo locales):** D3 la
confirmó el usuario el 10/12: una app por red, con la red fija al compilar.
Sin la opción de la mainnet, cada app sale igual que hoy para la testnet. La
opción de cada una:

| App | Cómo se arma la de la mainnet | Commit |
| --- | --- | --- |
| Billetera web (`zokawallet`) | `VITE_ZOKA_NETWORK=mainnet` + `VITE_ZOKA_API` y `VITE_ZOKA_EXPLORER` | `6456499` |
| ZokaScan (`zokaexplorer`) | `VITE_ZOKA_NETWORK=mainnet` + `VITE_API_URL` (y `VITE_ZOKA_WALLET`); la función `/scan` lee `ZOKA_API` | `5454b4a` |
| ZSilent | `gradlew packageMsi -Pzsilent.network=mainnet` | `8ad431b`, `40c4057`, `4ede67a` |
| ZKAPriv | `-Pzkapriv.network=mainnet -Pzkapriv.api=https://… -Pzkapriv.explorer=https://…` | `d31d2c2`, `bb2e02c` |
| WASM del explorador (este repo) | `addressKind`, `integratedShort`, `integratedTag`, `zokaIdInput`, `ticker` | `a8deeb0e` |

Una build de mainnet sin el API o el explorador de su red **no compila**: así
no puede salir una app de la mainnet que lea la testnet.

En todas, para la mainnet (decidido el 9/12):

- [x] La moneda se llama **ZOKA**. Sale de la red fijada al compilar, la misma
      que da el `ticker` del API y `ticker()` del WASM.
- [x] Una sola «dirección»: la `ZQ…` de 63 caracteres. La completa (`ZQKEY…`)
      se llama «full payment key» («Full key» en la pestaña de ZKAPriv). La de
      un exchange se muestra como cualquier dirección, con su código aparte.
- [x] Zoka ID con la regla de la mainnet: sobre `zoka_id_input` (ZSilent y el
      motor del teléfono, que lo devuelve desde el 9/12) o `zokaIdInput`
      (WASM). Probado contra los vectores de [ZOKA-ID.md](ZOKA-ID.md) en la
      billetera web, ZokaScan y el motor del teléfono.
- [x] Lugares que reconocían direcciones por `zq…` en minúscula: revisados en
      las cuatro apps (ZokaScan las manda al WASM; ZSilent mira `ZQ`/`ZQKEY`).
- [x] Bitnex: los códigos de depósito ya salen al azar y nunca 0
      (`randomBytes(8) || 1n`). Pero Bitnex está fijo en la testnet
      (`ZOKA_TESTNET`, prefijos `zqtest2`): darle la red de la mainnet es parte
      de la etapa 6.
- [x] **Nombres** (10/12): la de la mainnet lleva el nombre simple («ZSilent»,
      «ZKAPriv»); las de hoy pasan a «ZSilent Testnet» y «ZKAPriv Testnet».
      Los ids de paquete y el UpgradeCode de la testnet no cambian, así que
      las instaladas se actualizan sin reinstalar.
- [x] **Reanotarse cada semana** (10/12): ZKAPriv y la billetera web anotan
      sus direcciones una sola vez. Ahora, al abrir, si pasaron más de 7 días,
      las vuelven a anotar. Si el nodo todavía la tiene, es una búsqueda; si
      la borró, una anotación nueva con su sello. ZSilent ya lo hacía cada
      6 horas con su nodo prendido. La billetera web: `442f598`.

- [ ] **ZSilent (la de la mainnet):**
  - [x] instalador propio (otro UpgradeCode
        `B1F6F2A4-2C1D-4E55-9C2B-7A0D5E3C8F41`) y carpeta de datos propia
        (`.zoka/quantic-mainnet`); se instala junto a ZSilent Testnet;
  - [x] puertos propios: API 9240 y Stratum 3334 (la testnet, 9140 y 3333);
  - [x] la red en el título de la ventana, en la bandeja y en los textos;
  - [x] MSI armado el 10/12 con el nodo 5.2.0 (rama `mainnet-apps` de
        ZSilent con la 5.2.0 integrada, `8099b0a`): SHA-256 `1a3f6553…6f1e90`.
        Lleva el `zoka.exe` 5.2.0 exacto (`1171dc36…`) y el manifiesto de la
        mainnet. Queda en `target/zsilent-mainnet-5.2.0/`, sin publicar ni
        instalar. No se firma: el de T−7 se vuelve a armar con el génesis;
  - [x] **abrir un nodo antes del génesis** (decidido el 11/12: una variable
        de entorno). Su nodo arranca sin `--pre-genesis yes`, así que el nodo
        ahora también acepta `ZOKA_PRE_GENESIS=yes`, y ZSilent la hereda
        (solo agrega `ZOKA_PQ_PASSWORD` a su entorno). Cuenta solo en una
        mainnet sin génesis en el binario; en cualquier otra cadena se
        ignora, y después del génesis no hace nada. La flag, en cambio, sigue
        rechazándose fuera de la mainnet. Probado con el binario: los cinco
        casos (sin nada, `=no`, `=yes`, testnet con la variable sobrante,
        testnet con la flag). Entra en la próxima versión del nodo; el MSI de
        arriba todavía lleva la 5.2.0, que no la conoce.
- [ ] **ZKAPriv (la de la mainnet):**
  - [x] id de paquete propio (`com.zoka.zkapriv.mainnet`); convive con
        ZKAPriv Testnet en el mismo teléfono;
  - [x] recompilar las `.so` (armeabi-v7a y arm64) con el motor de esta rama:
        hecho el 22/12 sobre la 5.5.0 (`25078e7`, ver la fase 5) y otra vez
        el 23/12 con las semillas de los dos VPS en el manifiesto (rama
        `ensayo3`), para el APK del ensayo 3;
  - [x] firma propia del APK (10/12, decisión del usuario: clave nueva,
        nunca la de la testnet). La crea y la usa
        `zkapriv/scripts/clave-apk-mainnet.ps1` (contraseña al azar con
        DPAPI); sin ella el armado de la mainnet falla. Certificado
        `CN=ZKAPriv, O=Zoka Network`, SHA-256 `37:24:83:6F:…:13:69:61:A7`.
        Falta la copia en D:, que hace el usuario con `-Respaldar`;
  - [ ] probarla en el teléfono de 32 bits. **Decidido el 11/12: en T−7**,
        con las claves de la ceremonia y la API https. No se hace una
        versión de ensayo: el motor que comparte con la billetera web ya pasó
        el ensayo del 10/12.
- [ ] **Billetera web:** la build ya sabe ser de la mainnet; falta el sitio
      (por ejemplo `wallet.zoka.network` para la mainnet y otro para la
      testnet) y su API.
  - [x] **Ensayo del 10/12** contra los nodos del ensayo del kit, con un
        nodo de `--public-api`:
    - restauró 24 palabras de prueba y mostró «Zoka Quantic Mainnet», ZOKA
      y una dirección `ZQ…` de 63 caracteres. Otro nodo la encontró por su
      directorio;
    - recibió 50 ZOKA y le pagó 20,25 al exchange (cliente 43): la prueba
      se hizo en el navegador en segundos. El exchange lo acreditó una vez
      y quedó `finalized`;
    - sin saldo, la pantalla de envío avisa bien («not enough mature
      funds»).
  - Lo que enseñó: **una billetera liviana no sigue la mainnet mientras
    [quantic-mainnet.json](../crates/zoka-light/authority/quantic-mainnet.json)
    no tenga claves**. Marca «Offline» porque no puede verificar ningún
    checkpoint, y es lo correcto. Para el ensayo se armó una WASM aparte con
    la autoridad de prueba, en una copia que después se borró. Para la
    prueba de T−7, la billetera web y ZKAPriv tienen que salir con las
    claves de la ceremonia, y el ensayo tiene que firmar con esas mismas
    claves.
- [ ] **ZokaScan:**
  - [x] la build ya sabe ser de la mainnet (direcciones `ZQ`, depósitos con
        su código, `ZQKEY` explicada);
  - [ ] explorador y API de la mainnet en línea;
  - [x] los totales de emisión que piden los sitios de precios (10/12), en
        texto plano y en ZOKA:
    - `/supply/total`: lo emitido;
    - `/supply/circulating`: lo emitido menos el premine (desde el 13/12,
      con `--treasury`, lo emitido menos lo que tiene la tesorería);
    - `/supply/max`: el tope.

    `/supply` suma `circulating_atoms` y `circulating_zka`.
- [x] **Mejoras de la API** (13/12, pedidas por el usuario pensando en los
      listados; rama `api-mejoras`, sin consenso):
  - `GET /mining` para calculadoras y listas de pools: dificultad, hashrate
    medido en los últimos 180 bloques, tiempo promedio, recompensa y `rx/0`;
  - índice de pagos (`serve --tx-index yes`): `/transactions/{txid}` encuentra
    un pago a cualquier altura, no solo en los últimos 720 bloques. Es una
    pista que se comprueba leyendo el bloque, así que una reorganización no
    deja respuestas falsas;
  - manual para integradores: [API.md](API.md), en inglés.
- [ ] **Minero CLI y kit para exchanges:** guía con los prefijos y los puertos
      de la mainnet.
  - [x] Minero CLI (13/12, rama `minero-mainnet`, 923d2ba7): el mismo script
        para las dos redes; el kit de la mainnet suma un archivo `network` y su
        guía (`packaging/cli-miner/mainnet`, inglés y castellano). Carpeta
        `data/quantic-mainnet`, API 9280 y Stratum 3334 (el de ZSilent
        Mainnet), y otro nombre para el arranque automático, así conviven los
        dos kits. Se arma con `build-cli-miner.ps1 -Network mainnet` y
        `build-cli-miner-linux.sh … mainnet` →
        `zoka-cli-miner-mainnet-<versión>-…`; avisa si el código todavía no
        fija el génesis. Probado armando los cuatro paquetes (Windows y Linux,
        las dos redes) con la 5.3.0 en una copia del repo.
  - [x] Kit para exchanges: la tabla de la mainnet ya estaba (sección 9 de
        [EXCHANGE-INTEGRATION.md](EXCHANGE-INTEGRATION.md)); desde el 13/12
        suma `--tx-index yes` y el enlace a [API.md](API.md).
  - [ ] Armar los dos kits de la mainnet con el binario del génesis (T−0).
- [ ] **zoka.network:**
  - sección de la mainnet con parámetros, descargas y verificación;
  - papers 3.0 con los parámetros congelados de la etapa 0.
- [ ] **Faucet:** sigue solo en la testnet.

### Etapa 4: servidores y claves (pide D4 y D5)

- [ ] **Semillas de la mainnet** en los servidores de D4:
  - servicios `systemd` propios;
  - claves de autoridad cifradas, como en la testnet;
  - SSH por el 2222, con firewall.
- [ ] **Relays:** los de hoy (relay1 y relay2) sirven a las dos redes, porque
      no dependen de la cadena. Confirmarlo en el ensayo.
- [ ] **Nodo del explorador y túnel** de la API de la mainnet.
- [ ] **Ceremonia de claves:**
  - las tres claves de autoridad nuevas, con su respaldo fuera de línea (no
    solo el disco D:);
  - la billetera del premine creada sin conexión;
  - en el repositorio, solo las partes públicas.
- [ ] **Alertas por correo** (decidido el 10/12), con el programa en
      [tools/alerts-worker/](../tools/alerts-worker/). Es un Worker de
      Cloudflare: sigue avisando aunque se caiga un VPS. Cada 10 minutos lee
      `/status` de cada red y avisa:
  - si el checkpoint está más de 15 bloques atrás;
  - si no hay bloque nuevo en 40 minutos;
  - si el API no contesta dos veces seguidas (una semilla o un túnel caído).

  Manda un correo cuando empieza un problema, lo repite cada 6 horas y avisa
  cuando se resuelve.
  - [x] programa y pruebas;
  - [x] desplegado el 10/12 con el OK del usuario: Email Routing en
    zoka.network, la casilla verificada, el KV creado y el Worker
    `zoka-alertas` en la cuenta 443112…, vigilando la testnet;
  - [x] prueba: una red falsa que no contesta mandó el correo a las 21:50 del
    10/12, a la segunda revisión fallida; después se sacó;
  - [ ] sumar la mainnet a `NETWORKS` cuando tenga API.
- [x] **Manuales de operación** (10/12, en
      [MANUALES-OPERACION.md](MANUALES-OPERACION.md)):
  - recuperar una semilla;
  - clave de autoridad perdida o comprometida;
  - actualizar por altura;
  - qué hacer si la autoridad se frena con exchanges esperando.

### Etapa 5: revisión del equipo y de los usuarios (decidida el 12/12)

- [x] Actualizar [EXTERNAL-REVIEW.md](EXTERNAL-REVIEW.md): 5.1.6, un
      checkpoint por bloque y el perfil de la mainnet (10/12, con la 5.2.0
      y el coinbase de varias salidas).
- [ ] La revisión interna de la fase 1, con pruebas:
  - el circuito;
  - el consenso y los checkpoints;
  - las envolturas X-Wing y las claves de vista;
  - la billetera liviana.
- [ ] Abrir el programa de recompensas antes de la mainnet, como promete
      `SECURITY.md` (montos en enero).
- [ ] Corregir lo que aparezca, en la testnet por altura.
- [ ] La testnet v3 andando sin problemas hasta el génesis.

### Etapa 6: exchanges y listado

- [x] Kit de la mainnet probado de punta a punta con Bitnex (17/12).
  - [x] **Ensayo del kit, 10/12**, en la PC con el perfil de la mainnet y
        todo desechable:
    - tres nodos 5.2.0 con `--pre-genesis yes` y una autoridad de 2 de 3 de
      prueba, más XMRig con 2 hilos por el Stratum;
    - el premine le pagó a una clienta; la clienta, a la dirección integrada
      del cliente 42. El depósito llegó con su código y quedó `finalized`
      con el checkpoint del bloque 5;
    - los dos ejemplos (Python y TypeScript) anduvieron:
      - el depósito, contado una vez;
      - el retiro y su reintento con el mismo `request_id`: el mismo txid,
        sin un segundo pago;
      - los errores `-32004`, `-32002`, `-32003` y `-32006`, y el 401 con
        un token incorrecto;
    - arreglado: el ejemplo de TypeScript usaba `constructor(public code…)`,
      que Node no corre sin compilar.
  - [x] **Bitnex como ensayo de listado.** Bitnex es un proyecto local del
        usuario, no un exchange en marcha: su valor es hacer antes y en casa
        lo que va a hacer cada exchange que liste ZOKA. Solo usa la release
        pública, la guía y los ejemplos; cada tropiezo se arregla en la guía
        o el kit. Hoy está fijo en la testnet (`ZOKA_TESTNET`, prefijo
        `zqtest2`). La propuesta, archivo por archivo, quedó escrita el 11/12
        fuera de los repositorios (`bitnex-mainnet-propuesta.md` en la raíz
        de la PC, sin subir). Incluye un perfil por `ZOKA_NETWORK`, el código
        de red `zoka-mainnet`, una migración que acepte las direcciones `ZQ…`
        y las fallas a propósito del ensayo. El ensayo en la PC solo espera
        el OK del usuario para tocar Bitnex.
    - [x] Lo que ya enseñó leer su código: las direcciones de la mainnet
          mezclan mayúsculas (Bitnex tiene reglas solo en minúscula), las dos
          clases tienen la misma forma y conviene fijar la red con el
          `network` de `get_info`. Está en la sección 9 de
          EXCHANGE-INTEGRATION.md (11/12).
    - [x] **El ensayo, 17/12**, contra la mainnet de ensayo de la hora de
          bloques llenos (autoridad 2 de 3 de prueba). Bitnex en un worktree
          propio (`D:\bitnex-ensayo-mainnet-20261217`, rama local
          `ensayo-mainnet`, sin tocar su copia de trabajo ni su `.data`) y con
          puertos propios (nodo 9270, billetera 18290):
      - la release 5.4.1 bajada y comprobada como un exchange de afuera
        (SHA256SUMS y las firmas Ed25519 y ML-DSA-65); su `zoka.exe` es el
        mismo `514e5079…`;
      - el nodo con el guion de Bitnex sincronizó 275 bloques en menos de
        2 min; la billetera se creó con el comando de la guía (el `wallet-new`
        de Bitnex pide una terminal, a propósito) y se publicó su dirección;
      - **depósito:** dirección `ZQ…` de 63 caracteres con mayúsculas; 5 ZOKA
        acreditados a 1 confirmación y `finalized` con el checkpoint, a las 5;
      - **retiros:** 1, 0,5 y 0,3 ZOKA a una `ZQ…`, completados. El mismo
        `request_id` con los mismos datos devolvió el mismo txid; con otro
        monto, `-32004`. Los dos ejemplos (Python y TypeScript) anduvieron
        contra el servidor de la mainnet;
      - **direcciones malas,** todas rechazadas (`INVALID_ADDRESS`): una
        letra cambiada, pasada a minúsculas, con una letra menos y una de la
        testnet. La `ZQKEY…` también: Bitnex solo acepta la `ZQ…` (es su
        política), y su formulario corta en 200 caracteres;
      - **autoridad parada** (dos de las tres claves apagadas): el
        checkpoint quedó en 293 mientras la punta seguía; un depósito nuevo
        se acreditó sin finalidad y Bitnex rechazó el retiro
        (`DEPOSIT_NOT_FINAL`). Al volver las claves, el checkpoint alcanzó
        la punta en unos 100 s y el retiro pedido otra vez salió;
      - **nodo caído y servidor de billetera reiniciado** con un retiro en
        vuelo: el retiro, ya minado, pasaba a revisión manual con la primera
        falla. **Arreglado en Bitnex** (`ensayo-mainnet`): la cola contaba
        como intentos las consultas que esperan confirmaciones, y la primera
        falla real después de 10 la daba por muerta. Ahora cuenta las fallas
        aparte (migración 0039, con su prueba). Repetidas las dos fallas, el
        retiro siguió solo y se completó.
      - Otros dos arreglos en Bitnex: el perfil de la mainnet
        (`ZOKA_NETWORK=mainnet`, migración 0038, pruebas) y 30 s en vez de 5
        para la revisión de permisos de Windows, que con la PC cargada daba
        un falso `SIGNING_KEY_FILE_PERMISSIONS`.
      - **En la guía** (rama `fase3-llenos-bitnex`): el largo de la
        `ZQKEY…` (1.761 caracteres), la autoridad que pasa a 4 de 6 y qué
        hacer con los retiros mientras el nodo o el servidor se reinician.
- [ ] SafeTrade: la integración técnica hoy en la testnet; el listado, con la
      mainnet (ya acordado).
- [x] Datos para los sitios de precios: emisión, circulante, explorador,
      contacto (`zokanetwork@proton.me`). Están en
      [LISTADO-DATOS.md](LISTADO-DATOS.md) (10/12); la API y el explorador de
      la mainnet quedan para cuando existan.
- [ ] Avisar a Blockspot (hoy lista «Zoka Quantic (ZKA)») que la moneda de la
      mainnet es ZOKA, y usar ZOKA en webs, papers y anuncios de la mainnet.
      El correo está escrito en [LISTADO-DATOS.md](LISTADO-DATOS.md); lo
      manda el usuario.
- [x] Referencia completa de `quantic-pq-wallet-rpc` en la guía para
      exchanges, con ejemplos cortos en TypeScript y Python: depósito,
      confirmación (`finalized`) y retiro. No hace falta un SDK por lenguaje:
      el RPC con JSON se llama desde cualquiera, como `monero-wallet-rpc`
      (decidido el 8/12). Hecho el 10/12: secciones 8 y 9 de
      [EXCHANGE-INTEGRATION.md](EXCHANGE-INTEGRATION.md) y
      [exchange-examples/](exchange-examples/), probados en el ensayo.
- [x] Para la próxima versión del nodo (solo textos, sin consenso): el RPC
      contestaba `-32003` con «--to is not a mainnet v2 address», un texto de
      la línea de comandos. Desde el 12/12 dice «the destination is not a
      mainnet address» (rama `mainnet-febrero`, sale en la 5.3.0).

### Etapa 7: el día del lanzamiento (pide todo lo anterior, D7 y D8)

- [ ] **T−7:** binarios, MSI y APK armados y probados contra el ensayo, sin
      el hash del génesis; anuncio escrito y aprobado.
- [ ] **T−0:**
  1. minar el bloque 1 con el premine a la dirección fría;
  2. fijar su hash y la hora de apertura, y compilar;
  3. firmar las sumas;
  4. publicar las releases;
  5. encender las semillas y la autoridad;
  6. desplegar los sitios;
  7. enviar el anuncio.

  La red abre a la hora fijada: antes, nadie puede minar el bloque 2 (D2).
- [ ] **T+1 h:** checkpoints de a uno por bloque, pares externos conectados,
      primeros pagos y explorador al día.
- [ ] **El anuncio dice de frente:**
  - el reparto del premine (D10), el calendario de Desarrollo y las tres
    claves de vista (D11);
  - que los checkpoints arrancan con 2 de 3 del equipo y pasan a 4 de 6 con
    operadores independientes dentro de los 6 meses (D12);
  - el tope de pagos por bloque y su medición (D13).

### Después del lanzamiento

- **Meses 1 a 6: autoridad 4 de 6** (D12).
  - Buscar 3 operadores independientes; cada uno hace su ceremonia con la
    guía [AUTHORITY-OPERATOR.md](AUTHORITY-OPERATOR.md).
  - Release con la rotación por altura, probada antes en la testnet.
  - Se avisa en Discord y en la web con la fecha de la altura.
- Más adelante, retirar los checkpoints del todo a medida que crezca la
  cadena, con un criterio público. Antes, darles a los exchanges otra regla
  de finalidad (Bitnex hoy depende de ellos).
- **Cada mes, 24 meses:** el tramo de Desarrollo (D11), visible en la página
  «Tesorería».
- **Capacidad** (D13): mirar el uso por bloque cada semana. Si pasa la mitad,
  preparar la suba por altura. Antes de subir el tope va la poda de pruebas
  (el punto de abajo): el límite es el disco, no el CPU
  ([MAINNET-CAPACITY.md](MAINNET-CAPACITY.md)). Mientras tanto, una alerta
  por disco en los VPS.
- Pools: el RPC del estilo monerod (opción A) y la comisión según la
  ocupación, por altura. La coinbase con varias salidas ya sale con la
  mainnet.
- La poda de pruebas debajo de un checkpoint y, más adelante, la agregación.
- La testnet sigue para probar cada actualización antes que la mainnet.
- iOS, según la adopción.
- Si aparecen billeteras de terceros: publicar en npm el WASM de la billetera
  web (`zoka-pq-wallet-wasm`) como paquete. Va fuera de la cadena, así que no
  pide ninguna actualización de red.

## Orden

El de [el mapa](#mapa-al-lanzamiento-primer-trimestre-de-2027), con sus fechas.
