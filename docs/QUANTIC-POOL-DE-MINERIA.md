# Minería con pools en Zoka Quantic

Primera versión: 22/10/2026, un borrador de diseño de un pool. Actualizado el
23/10/2026, después de que el usuario pidiera apuntar a los pools grandes y a
P2Pool, con opciones Stratum. **Rehecho el 26/11/2026 para la testnet v3
(STARK).** El 17/12/2026 se sumó, arriba de todo, la propuesta de un pool
oficial sin custodia. Lo de abajo de «Historia (octubre, Quantic v1)»
describe la red de Orchard y queda como antecedente.

## 17/12/2026: pool oficial sin custodia (para aprobar)

El usuario preguntó si conviene tener antes de la mainnet un pool propio en
`pool.zoka.network`, con su web y su código. La respuesta es que sí, con dos
condiciones: que sea **sin custodia** y que **no frene el lanzamiento**.

Esto cambia la decisión del 27/11 («Zoka no opera ningún pool»). Aquella
hablaba de pools con custodia, y este no la tiene, pero igual Zoka pasaría a
operar un pool. Lo decide el usuario.

### Por qué antes de la mainnet

- **Los mineros chicos.** Cuando la red crezca, una PC común puede pasar días
  sin encontrar un bloque. Si no hay un pool sin custodia, aparece uno de
  terceros que cobra por los mineros y les paga después. Si ese pool
  desaparece con las monedas, el daño se lo lleva el nombre de Zoka.
- **Los listados.** miningpoolstats y algunos exchanges miran si una moneda
  tiene pools.
- **La base ya existe.** El coinbase paga hasta 64 salidas (mainnet desde el
  bloque 2, testnet desde el 25.000) y `stark::template_paying` reparte por
  peso. Lo usa `--share-to`, con una lista fija.
- **No toca el consenso.** Si el día L no está listo, la mainnet sale igual
  y el pool se suma después, sin actualización de red.

### Qué es

- **Un modo del nodo**, `serve --pool`, y no un programa aparte. Es el
  Stratum de hoy con una cuenta de aciertos por dirección y un único trabajo
  para todos los mineros. Cada conexión conserva su extranonce.
- **Cada bloque del pool paga a sus mineros en su propio coinbase.** El pool
  nunca tiene monedas: no hay saldo para retirar ni una billetera que se
  pueda robar. Lo único que guarda es la cuenta de quién aportó cuánto y
  cuánto cobró.
- **Cada minero ve su pago en su billetera**, en el bloque que indica la web.
  La cadena no muestra a quién le paga un coinbase, así que la web publica
  el reparto y cada uno comprueba el suyo.

### Cómo se reparte (PPLNS con cuenta)

1. **Los aciertos.** Cada acierto suma su dificultad a la dirección que entró
   en el login. El nombre del trabajador solo sirve para la web.
2. **La ventana.** Son los últimos aciertos que suman el doble de la
   dificultad de la red, es decir, unos dos bloques de trabajo.
3. **El bloque encontrado.** Cuando un bloque del pool queda canónico, su
   recompensa (subsidio más comisiones, menos la comisión del pool) se anota
   a los que están en la ventana, en proporción a lo que aportaron.
4. **El pago.** Cada plantilla le paga a cada uno lo que se le va a deber
   cuando ese bloque quede anotado (lo que tenía más su parte del bloque), de
   mayor a menor, hasta K salidas. Es así desde la `5.6.3`; ver «29/12/2026:
   el reparto cuenta lo que cada uno ya debe», al final.
   - El coinbase tiene que repartir entera la recompensa del bloque que se
     arma. Si hay más mineros que salidas, lo que sobra va en partes iguales a
     los que cobran en ese bloque y queda en la cuenta como adelanto.
5. **El descuento.** Cuando el bloque con esos pagos queda canónico, se
   descuenta lo pagado. Si queda huérfano, no se descuenta nada.
6. **La maduración.** Los pagos maduran a los 60 bloques, como cualquier
   coinbase.

Así el tope de salidas no deja a nadie afuera: el que no entra en un bloque
sigue sumando y pasa adelante en alguno de los siguientes.

### Pocas salidas y un pago mínimo

- **El costo de cada salida.** Pesa unos 2,6 KB, y cada billetera liviana
  tiene que probarla al escanear.
  - En el ensayo de la fase 3, un bloque vacío con 63 salidas pesó 174 KB:
    unos 125 MB por día de cadena, solo de coinbase.
- **Propuesta:** hasta **16 salidas por bloque** (15 mineros más la comisión)
  y un **pago mínimo de 1 ZOKA** (0,1 desde la `5.6.3`, y solo para quien se
  fue). Con 12 ZOKA por bloque, nadie espera mucho y la cadena no crece de más.

### La dificultad de cada minero

- **Hoy:** un acierto es 16 veces más fácil que un bloque, igual para todos.
  Un minero chico tardaría minutos en mandar uno.
- **En el pool:** cada conexión tiene su propia dificultad (vardiff), que se
  ajusta para un acierto cada unos 15 s, con un piso. XMRig toma el `target`
  de cada trabajo, así que no cambia nada de su lado.
- **El costo.** El nodo ya recalcula con RandomX el hash de cada acierto. Con
  1.000 mineros serían unos 70 hashes por segundo. Hay que medirlo en el
  servidor.

### Lo que se guarda

La ventana, la cuenta y los bloques del pool van en la base del nodo, en una
familia de columnas propia, para que un reinicio no borre nada.

### Protecciones

- **Las de hoy:** aciertos repetidos, trabajos viejos, tope de conexiones y
  direcciones de depósito con código.
- **Nuevas:**
  - tope de conexiones por IP;
  - cortar a quien manda aciertos inválidos;
  - login solo con la dirección completa o la corta. La corta, solo si el
    directorio la conoce, y las billeteras se reanotan cada semana.
- **Sin defensa completa:** contra quien retiene los bloques que encuentra
  (*block withholding*). Es un riesgo de todos los pools, y en la web se ve
  como mala suerte.

### API, web y ZSilent

- **API**, por un túnel como el de api.zokascan.cc:
  - `/pool/stats`: el hashrate estimado, la parte de la red que tiene el
    pool, los mineros, los bloques, la comisión y la ventana;
  - `/pool/blocks`: los bloques del pool, cada uno con su reparto y un
    enlace a ZokaScan;
  - `/pool/miner/<dirección>`: el hashrate, los trabajadores, los aciertos
    en la ventana, lo anotado y los pagos.
- **pool.zoka.network:** una web estática en Cloudflare Pages, negro y vidrio
  como ZokaScan, con GitHub, X y Discord al pie. Tiene:
  - el comando de XMRig listo para copiar;
  - un buscador por dirección;
  - los bloques;
  - preguntas frecuentes («el pool nunca tiene tus monedas»).
- **Formato de la API** (JSON; montos en atoms como enteros, dificultades
  grandes como texto decimal, horas en segundos Unix). La web y el nodo se
  hacen en paralelo contra esto:

  ```text
  GET /pool/stats
  { "network": "testnet" | "mainnet", "coin": "ZKA" | "ZOKA",
    "atoms_per_coin": u64, "height": u64,
    "network_difficulty": "…", "network_hashrate": f64,
    "pool_hashrate": f64, "pool_share_of_network": f64,
    "miners": u32, "workers": u32,
    "fee_percent": f64, "min_payout_atoms": u64, "max_outputs": u32,
    "window_difficulty": "…", "blocks_found": u64,
    "last_block": { "height": u64, "hash": "…", "time": u64 } | null,
    "stratum": "stratum.pool.zoka.network:3333", "updated": u64 }

  GET /pool/blocks?limit=50&before=<altura>
  { "blocks": [ { "height": u64, "hash": "…", "time": u64,
      "reward_atoms": u64, "fee_atoms": u64, "payments": u32,
      "paid_atoms": u64, "confirmations": u64,
      "status": "pending" | "mature" | "orphaned" } ] }

  GET /pool/miner/<dirección corta o completa>
  { "address": "ZQ…", "hashrate": f64, "hashrate_1h": f64,
    "workers": [ { "name": "…", "hashrate": f64, "last_share": u64 } ],
    "window_difficulty": "…", "window_fraction": f64,
    "credit_atoms": i64, "paid_atoms": u64,
    "payments": [ { "height": u64, "hash": "…", "atoms": u64,
      "status": "pending" | "mature" | "orphaned" } ] }
  ```

  `credit_atoms` es lo anotado sin cobrar. Si es negativo, es un adelanto.
  Una dirección desconocida devuelve 404. La lista de bloques no publica a
  quién le pagó cada uno, solo cuántos pagos hubo y su total: cada minero
  busca su dirección.
- **El Stratum no pasa por Cloudflare.** Es TCP directo a la IP del servidor
  (`stratum.pool.zoka.network:3333`, sin proxy), así que la IP queda a la
  vista.
- **ZSilent:** en la sección de minería, «Minar en el pool» arma la
  configuración de XMRig con el pool y la dirección de la billetera.

### Privacidad

Entrar con una dirección le dice al pool qué dirección mina y desde qué IP.
También lo ve en la web quien busque esa dirección. La guía va a recomendar
una billetera solo para minar y, a quien quiera, XMRig por Tor, que acepta
SOCKS5.

### Dónde corre

- **Contabo.** Prohíbe minar en sus VPS. Un pool no mina, pero sus reglas no
  hablan de pools: hay que preguntarles por escrito antes. Si dicen que no,
  va a otro servidor.
- **Recursos.** Un nodo de la mainnet usa unos 400 MB, y en el ensayo de la
  fase 3 el nodo con Stratum llegó a 1,25 GB. Los VPS tienen 8 GB y ya van a
  llevar la testnet y la mainnet. Se mide antes de elegir.
- **Nunca en la PC del usuario:** no se pueden abrir puertos, y la PC queda
  libre.

### Concentración

Un pool del equipo, sumado a los checkpoints del equipo, puede atraer
críticas si junta la mayor parte del hashrate. Por eso:
- la web muestra la parte de la red que tiene el pool;
- el código está en el nodo (`serve --pool`), así que cualquiera puede montar
  el suyo.

### Calendario propuesto

1. **17/12:** este diseño. No se escribe código hasta que termine la hora de
   bloques llenos de la fase 3, que necesita la CPU de la PC.
2. **Fines de diciembre:** el modo pool en el nodo, en una rama local, con
   pruebas en regtest, y la web.
3. **Mediados de enero:** el pool de la testnet en línea durante dos semanas,
   con un nodo que sale como versión sin consenso nuevo.
4. **Día L:** el pool de la mainnet desde la apertura, y ZSilent Mainnet con
   la opción del pool.

### Lo que decide el usuario

- Si Zoka opera el pool (cambia la decisión del 27/11).
- La comisión, 0 % o 1 %, y a qué billetera va. Propuesta: Comunidad, que
  tiene la clave de vista publicada.
- El pago mínimo y las salidas por bloque. Propuesta: 1 ZOKA y 16.
- El servidor: preguntarle a Contabo o pasar directo a otro.
- Los nombres. **Decidido el 18/12/2026:** la web en `pool.zoka.network`
  (mainnet) y `testnet-pool.zoka.network` (testnet, con guion y no
  `testnet.pool`); la API en `pool-api.zoka.network` y
  `testnet-pool-api.zoka.network`. Los nombres del Stratum no cambian.
- El texto del roadmap. Hoy dice «Mining pools: Monero pool software and a
  pool tab in ZSilent»; pasaría a «An official pool without custody, paid in
  the block itself, and a pool option in ZSilent».

### Decisión provisoria (17/12/2026)

El usuario delegó («no pares… tú ya sabes todo lo que hay que hacer»). Queda
así hasta que diga otra cosa:

- **El código y la web se hacen** con los valores de la propuesta. La
  comisión se configura al arrancar (`--pool-fee`) y en la testnet es 0 %.
  El pago mínimo es 1 y hay 16 salidas.
- **El pool no se pone en línea hasta tener servidor.** Antes de correrlo en
  un VPS de Contabo se les pregunta por escrito, porque una suspensión de la
  cuenta se llevaría las semillas de la testnet. El mensaje lo manda el
  usuario.
- **Nada se publica** (roadmap, web, release) sin pasar por la hoja.

### Decisión (18/12/2026)

El usuario respondió sobre las preguntas de arriba:

- **Zoka opera el pool, primero en la testnet.** Esto reemplaza la decisión
  del 27/11. `testnet-pool.zoka.network` se pone en línea cuando haya un
  servidor. Si va también en la mainnet se decide después de ver cómo anda.
- **Comisión:** 0 % en la testnet y 1 % en la mainnet, a una billetera del
  equipo. Cuál de ellas se fija al ponerla en línea; la propuesta sigue
  siendo Comunidad, que tiene la clave de vista publicada.
- **Billetera de la comisión (decidido por el usuario el 18/12/2026, más
  tarde):** en la mainnet el 1 % va a **una billetera propia del pool**,
  aparte de las de la tesorería y no a Comunidad, con su clave de vista
  publicada (`--pool-fee-to`). La testnet sigue en 0 %.
- **Pago mínimo** de 1 ZOKA y **16 salidas** por bloque: la comisión y hasta
  15 mineros.
- **Servidor:** la consulta a Contabo queda en pausa por ahora, así que el
  pool sigue sin fecha para salir en línea.

### Estado (17/12/2026): el modo pool está en el nodo

En la rama local `pool-sin-custodia`, sin publicar ni subir. Guía para quien
opere un pool, en inglés: [POOL-OPERATOR.md](POOL-OPERATOR.md).

- **Código:**
  - `src/quantic/stark_pool.rs`: la cuenta (ventana, crédito, plan de cada
    plantilla, revisión de huérfanos) y las respuestas de la API;
  - `src/quantic/stratum.rs`: el modo pool del Stratum (un trabajo para
    todos, vardiff, ids de trabajo por conexión, tope por IP, corte por
    aciertos inválidos);
  - `src/quantic/stark_stratum.rs`: el login con dirección y la plantilla
    que paga el plan;
  - `src/quantic/stark_api.rs`: las tres rutas, en la API local y en la
    pública;
  - `src/quantic/stark_node.rs`: las opciones de `serve`.
- **Opciones:** `--pool` (sola, o `yes`/`no`), `--pool-fee` (0 por defecto,
  como mucho 10, con dos decimales), `--pool-fee-to`, `--pool-min-payout`
  (0,1; era 1 hasta la `5.6.2`), `--pool-max-outputs` (16, de 1 a 64, al menos 2
  con comisión), `--pool-window` (2, de 1 a 16) y `--pool-stratum HOST:PORT`, lo
  que `/pool/stats` muestra en `stratum` (sin ella, el `--stratum`). Necesita
  `--stratum`; no va con `--share-to` ni con `--mine-to`.
- **Decisiones tomadas al implementar:**
  - **Dónde se guarda.** En la base del nodo, con claves propias
    (`quantic:pool:ledger`, `quantic:pool:window` y una
    `quantic:pool:address:…` por minero), y no en una familia de columnas
    nueva: la base de hoy no tiene familias y un nodo de una versión
    anterior no abriría una base con una familia que no conoce. La cuenta
    se escribe en cada cambio (con el registro sincronizado); la ventana cada
    10 s y al parar el nodo. Un corte de luz pierde a lo sumo esos segundos
    de aciertos.
  - **La comisión es una de las K salidas** (16 = 15 mineros más la
    comisión). Se calcula sobre el subsidio más las comisiones de las
    transacciones, redondeando para abajo. Un bloque de una sola salida
    (antes de la actualización del coinbase) no paga comisión.
  - **El primer bloque sin aciertos.** Si la ventana está vacía, el adelanto
    va a los mineros conectados en partes iguales.
  - **El pool mina desde el bloque 2:** el bloque 1 es el génesis y paga el
    premine.
  - **Vardiff:** empieza en 8.192, apunta a un acierto cada 15 s, mide al
    menos 60 s o 16 aciertos, cambia como mucho 4 veces por vez, no se mueve
    por menos del 30 % y baja a la mitad tras 60 s sin aciertos. El piso es
    4.096 (el objetivo más fácil que admite la red) y el techo, la dificultad
    de la red. Cada cambio llega como un trabajo con un id nuevo, propio de la
    conexión, y cada acierto se juzga con el objetivo que se le mandó.
  - **Protecciones:** 1.024 conexiones como mucho, 16 por IP (una /64 en
    IPv6); se corta una conexión con 10 o más aciertos inválidos que sean más
    de la mitad de los buenos (los de un trabajo viejo no cuentan).
  - **Huérfanos:** en cada cambio de punta se revisan los bloques del pool
    que no tienen 60 bloques encima (16 en regtest); los más hondos quedan
    firmes.
  - **Lo que se guarda en memoria y se pierde al reiniciar:** los hashrates
    (aciertos por minuto de la última hora) y las conexiones.
- **La API sale con el formato de arriba, sin cambios de nombres.** Lo que
  el formato no decía:
  - **Unidades** (lo que valida la web, `src/lib/parse.ts` de zokapool):
    `pool_share_of_network` y `window_fraction` son fracciones de 0 a 1, no
    porcentajes (la primera divide dos estimaciones y una hora de suerte la
    pasaría de 1: el nodo la corta en 1, como la web); `fee_percent` va en
    porcentaje (1 = 1 %).
  - `max_outputs` cuenta también la salida de la comisión: con comisión, un
    bloque les paga como mucho a `max_outputs − 1` mineros.
  - `stratum` es lo que diga `--pool-stratum HOST:PORT` (el nombre lo fija
    el operador); sin esa opción, el bind de `--stratum`.
  - **CORS:** la web lee la API pública (`--public-api`), que en todas sus
    respuestas, `/pool/*` incluidas, manda `Access-Control-Allow-Origin: *`,
    como las del explorador; la web (`https://testnet-pool.zoka.network` o
    `https://pool.zoka.network`, contra `testnet-pool-api` o `pool-api`) hace
    GET simples, sin preflight. No se agregó una opción para un origen fijo
    (como un `--pool-cors-origin`): los datos son públicos, el resto
    de la misma API ya responde a cualquier origen y CORS no frena a quien
    no usa un navegador. La API local no manda CORS y rechaza los pedidos
    de otro sitio a propósito (es la del operador).
  - `network_hashrate` es el que pide la dificultad del próximo bloque para
    uno cada 120 s; `pool_hashrate`, los aciertos de los últimos 10 minutos.
  - `miners` son las direcciones con una conexión abierta y `workers`, las
    conexiones.
  - `window_difficulty` en `/pool/stats` es el trabajo que hay ahora en la
    ventana; en `/pool/miner/…`, la parte de ese minero.
  - `blocks_found` cuenta todos los bloques del pool, huérfanos incluidos;
    `last_block` es el más nuevo que está en la cadena.
  - `reward_atoms` es el coinbase entero; `paid_atoms`, lo que fue a los
    mineros (`payments` salidas); `fee_atoms`, la comisión.
  - `paid_atoms` del minero cuenta los bloques que están en la cadena,
    pendientes o maduros.
  - `/pool/blocks` lista como mucho 100 por página (50 por defecto); el pool
    guarda sus últimos 1.000 bloques y un minero ve sus últimos 100 pagos.
  - En la API pública cada respuesta se guarda 10 s
    (`Cache-Control: public, max-age=10`) y entra en el cupo general de
    lecturas (20 por segundo entre todos).
  - Una dirección que nunca entró al pool da 404; algo que no es una
    dirección de la red, 400; un nodo sin `--pool`, 404 en las tres rutas.
- **Pruebas (18/12/2026):**
  - 17 pruebas nuevas, todas bien: la cuenta (reparto, más mineros que
    salidas, pago mínimo, adelanto, huérfano y reinicio), el Stratum
    (vardiff, nombres de trabajador, tope por IP), las opciones de `serve`,
    la forma del JSON de las tres rutas (con CORS en la API pública) y una
    de punta a punta en regtest con dos mineros (uno con la dirección
    completa y otro con la corta) que les paga en el coinbase con comisión.
  - La suite entera de la biblioteca: 1.175 pruebas, todas bien (10
    ignoradas, como antes).
  - **Con XMRig de verdad** (C:\tmp\zoka-pool-xmrig-20261217): una mainnet
    de ensayo en la PC, con una semilla y el nodo del pool (1 % de comisión
    a una tercera billetera) y dos XMRig de 1 hilo (unos 230 H/s cada uno),
    uno con la dirección completa y `-p rig-a`, el otro con la corta y
    `--rig-id rig-b`. En 27 minutos el pool encontró 14 bloques (del 2 al
    15), todos en la cadena; 13 les pagaron a los dos y el primero solo al
    que tenía aciertos. Las billeteras de los dos mineros y la del operador
    ven en cada bloque exactamente lo que dicen `/pool/miner/…` y
    `/pool/blocks` (alice 68,035106, bob 98,284894 y el operador 1,68 ZOKA:
    los 168 de 14 bloques); los créditos suman 0; ningún acierto rechazado.
    A mitad de camino se cortó el nodo del pool de golpe y se reabrió: la
    cuenta, los bloques y la ventana siguieron ahí, y los XMRig volvieron
    solos. La API pública respondió con `Access-Control-Allow-Origin: *` y
    `Cache-Control: public, max-age=10`; 404 y 400 donde corresponde.
- **Falta para ponerlo en línea:** el servidor (preguntar a Contabo o elegir
  otro), un nodo de la testnet con `--pool` y `--public-api` detrás de un
  túnel, el DNS (`stratum.pool.zoka.network` sin proxy de Cloudflare), la web
  y una release del nodo. Lo que dice el roadmap y la decisión del 27/11
  («Zoka no opera ningún pool») siguen esperando al usuario.

### Estado (18/12/2026): lo que la web necesita del minero y del pool

El pool de la testnet está en línea desde el 18/12/2026
(`testnet-pool.zoka.network`, API en `testnet-pool-api.zoka.network`). Para
que al minero no le falte nada en la web (panel del minero completo y
estadísticas del pool con gráficos), la API suma campos sin cambiar el
nombre ni el tipo de los que ya estaban, y una ruta nueva. En la rama
`pool-sin-custodia`, sin publicar. El formato entero está en la sección 5 de
[POOL-OPERATOR.md](POOL-OPERATOR.md).

- **`/pool/stats`** suma `round_effort` (el trabajo de los aciertos desde el
  último bloque del pool sobre la dificultad de la red de ahora: 1,0 es un
  bloque de trabajo), `blocks_24h` (los bloques del pool en la cadena de las
  últimas 24 h; los huérfanos no cuentan, a diferencia de `blocks_found`),
  `pool_hashrate_24h` (el promedio de los puntos del gráfico de las últimas
  24 h, o de los que haya) y `history_step_secs` (300).
- **`/pool/history?range=24h|7d`** (nueva): sin `range`, 24 h; otro valor,
  400. 24 h: un punto en cada múltiplo de 300 s del reloj, hasta 288; 7 d: el
  promedio de cada hora completa, hasta 168, con la hora del final (el punto
  T promedia los de (T − 3600, T]). Del más viejo al más nuevo, con
  `Cache-Control: public, max-age=60`.
- **`/pool/blocks`**: cada bloque suma `effort`, el trabajo entre el bloque
  anterior del pool y este sobre la dificultad de red del trabajo de ese
  bloque; `null` para los de antes de esta versión.
- **`/pool/miner/<dirección>`**: cada trabajador suma `accepted`, `rejected`
  (inválidos), `stale` (de un trabajo que un bloque ya había reemplazado) y
  `online` (un acierto en los últimos 10 minutos); el minero suma
  `shares_since` (desde cuándo cuentan: el arranque del nodo), `history` (su
  hashrate cada 600 s de las últimas 24 h, hasta 144 puntos) y
  `maturing_atoms` / `mature_atoms` (sus pagos pendientes y maduros; los
  huérfanos no cuentan).
- **Decisiones tomadas al implementar:**
  - **Qué se guarda y qué no.** En la base, con claves propias: la ronda
    (`quantic:pool:round`, con la ventana), el esfuerzo de cada bloque
    (`quantic:pool:efforts`, al encontrar uno) y el gráfico del pool
    (`quantic:pool:history`, unos 20 KB cada 5 minutos). No son campos
    nuevos del registro: el formato del registro y de la ventana no cambió,
    así que un nodo de la versión anterior sigue abriendo el pool (y no ve
    las claves nuevas). Una clave nueva que no se puede leer empieza de nuevo
    en vez de frenar el pool. Solo en memoria, y se pierden al reiniciar: los
    contadores de aciertos de cada trabajador y el gráfico de cada minero.
  - **Sin trabajo por acierto.** Un acierto suma dos contadores a lo que ya
    hacía (su trabajo a la ronda y uno a su trabajador); uno rechazado, un
    contador. Los gráficos los toma un temporizador alineado al reloj (medio
    segundo después de cada múltiplo de 5 minutos), que lee dos encabezados
    bajo el candado del nodo; cada 10 minutos toma también un punto por
    minero. Mientras el nodo está apagado no hay puntos: el gráfico muestra
    un hueco, no ceros.
  - **Topes de memoria.** Hasta 16.384 líneas de trabajador entre todos los
    mineros (16 por cada una de las 1.024 conexiones); pasado el tope, un
    trabajador nuevo no aparece hasta que se barren los inactivos (sus
    aciertos igual cuentan para la cuenta). Hasta 4.096 mineros con gráfico,
    144 puntos de 8 bytes cada uno: unos 5 MB como mucho. Un trabajador queda
    en la lista 24 h después de su último acierto (antes era 1 h); uno sin
    ningún acierto aceptado, solo mientras está conectado. Si un trabajador
    olvidado así vuelve, sus contadores empiezan de cero.
  - **La primera vez con esta versión.** Si el pool ya había encontrado
    bloques, la ronda se arma con los aciertos de la ventana posteriores al
    último bloque. Si la ventana llega hasta ese bloque, la ronda es exacta;
    si no, `round_effort` es una cota inferior y el bloque siguiente sale con
    `effort` en `null`. Los bloques anteriores no tienen esfuerzo (`null`).
  - **El esfuerzo de un bloque** usa la dificultad de la red de su trabajo,
    que el Stratum ahora le pasa al pool al encontrarlo. Un bloque que queda
    huérfano igual termina la ronda.
  - **`maturing_atoms` y `mature_atoms`** suman sobre todos los bloques que
    guarda el pool (los últimos 1.000), no solo los 100 pagos que lista.
- **Pruebas (18/12/2026):**
  - 8 pruebas nuevas, todas bien: los contadores de cada trabajador y
    `online` (y que se olvidan en 24 h o al reiniciar), el tope de líneas de
    trabajador, `maturing_atoms` / `mature_atoms` y `blocks_24h`, el esfuerzo
    de la ronda y de cada bloque (con reinicio y con la primera vez después
    de actualizar, con y sin ventana que llegue al último bloque), el
    gráfico del pool (un punto por paso, las horas, un reinicio que se
    perdió el final de una hora, que sobrevive al reinicio), los topes de
    288 puntos y 168 horas, el temporizador alineado al reloj y el gráfico
    de cada minero (en memoria, 144 puntos, el tope de 4.096).
  - Dos pruebas extendidas: la forma del JSON de las rutas del pool (con
    `/pool/history`, 400 para otro `range`, 404 sin pool, CORS y
    `max-age=60` en la API pública) y la de punta a punta en regtest con dos
    mineros, que ahora manda un acierto inválido y uno viejo y comprueba los
    contadores y que cada bloque tiene esfuerzo 1,0 (en regtest un acierto
    es un bloque).
  - La suite entera de la biblioteca: 1.183 pruebas, todas bien (10
    ignoradas, como antes).
  - **Falta:** probarlo con XMRig de verdad contra un nodo con esta versión y
    ponerlo en el VPS del pool (lo hace la sesión principal).

## 26/11/2026: diseño para la testnet v3 (para aprobar)

### Qué hay hoy

| | Estado |
| --- | --- |
| PoW RandomX `rx/0` con el blob de 76 bytes que entiende XMRig | Hecho (v3) |
| Stratum en el nodo (`--stratum`, `src/quantic/stark_stratum.rs`) | Hecho y probado con XMRig: cada login cobra el bloque entero a su dirección. Minería solo, sin custodia, aunque el nodo atienda a muchos mineros |
| Plantilla y envío de bloques por la API local (`GET /mining/template?address=`, `POST /blocks`) | Hecho |
| Pagos desde una billetera de servidor | Hecho con el kit de exchanges (`quantic-pq-wallet-rpc`, `transfer` idempotente) |
| xmrig-proxy delante del Stratum (muchos equipos, una conexión, una dirección) | Probado el 28/11: guía en [XMRIG-PROXY.md](XMRIG-PROXY.md) |
| RPC con los nombres de `monerod` para el software de pools | Falta |
| Coinbase que le paga a varios | **En la rama `coinbase-varias-salidas` (10/12):** hasta 64 salidas, por altura. En la mainnet rige desde el bloque 2; en la testnet, desde la altura que fije su release. El nodo reparte la recompensa por peso (`stark::template_paying`), pero todavía no hay ninguna API ni Stratum que lo use |

### Qué cambió desde octubre

- **El coinbase ya no lleva prueba.** Publica cada salida con su apertura
  (`Opening`), así que sumar salidas cuesta un sobre X-Wing cada una (menos de
  4 KB), no una prueba. Un pool sin custodia que paga en el coinbase dejó de
  ser caro en cómputo.
- **Pero el coinbase tiene exactamente una salida.** Pagarle a varios en el
  bloque es una actualización de red por altura, como la de la prueba v4.
  Está armada desde el 10/12 (ver la decisión de esa fecha, más abajo).
- **Entran 16 pagos por bloque.** Un pool con custodia que le paga a 200
  mineros ocupa 12 bloques y medio enteros, compitiendo con los pagos de todos.
  Por bytes entrarían unos 40: un bloque admite 32 MiB y un pago v4 pesa
  0,74 a 0,80 MB. Verificar 32 pagos lleva unos 4 a 6 s en la PC (126 a
  199 ms cada uno).

### Opciones

**A. Pools con custodia de terceros** (nodejs-pool, cryptonote-nodejs-pool).
No cambia el consenso.

- En el nodo, un JSON-RPC con los nombres de `monerod` en `/json_rpc`:
  `get_block_template` (con espacio para el extranonce del pool),
  `submit_block`, `get_last_block_header`, `get_block_header_by_height` y
  `get_info`. El nodo guarda cada plantilla, como hace hoy el Stratum: el pool
  devuelve la plantilla con su extranonce y el nonce.
- El pool arma el blob con un SHA-256 (los bytes 43 a 75 incluyen el
  extranonce), no con un módulo nativo propio de Zoka. Hay que documentarlo con
  un vector.
- Paga con `quantic-pq-wallet-rpc`. Como los pools esperan `monero-wallet-rpc`,
  hace falta un adaptador o un pago por minero. Choca con los 16 pagos por
  bloque.
- Esfuerzo: uno o dos días, más una prueba con nodejs-pool real en una red
  local.

**B. xmrig-proxy contra el Stratum del nodo.** Junta muchos XMRig en una
conexión. Sin código: solo probarlo y escribir la guía. Sirve a granjas que
minan para una sola dirección.

**C. Pool propio sin custodia, estilo P2Pool.** Los mineros arman una cadena
de aciertos y cada bloque les paga en el coinbase a los de la última ventana.

- Consenso: coinbase de hasta N salidas (por ejemplo 16), por altura.
- Cadena de aciertos por iroh, ventana PPLNS, aciertos verificados con
  RandomX y una regla para los bloques que caen en un cambio de ventana.
- Esfuerzo: semanas. El roadmap lo pone en 2028.

**D. Más capacidad (consenso).** Subir `MAX_BLOCK_TRANSACTIONS` (por ejemplo
de 16 a 32) y, si hace falta, pagos de varios destinatarios. Lo segundo cambia
la forma única de los pagos (hoy siempre 2 salidas): un pago de 8 salidas se
reconocería como un pago en lote. Ayuda también a los exchanges.

### Recomendación

1. **B ahora:** probar xmrig-proxy y escribir la guía.
2. **A en la 5.2.0:** el RPC de `monerod` en el nodo, sin tocar el consenso,
   con la prueba contra nodejs-pool.
3. **Una sola actualización de red** que junte el coinbase de N salidas y el
   tope de pagos por bloque, para no hacer dos.
4. **C cuando haya mineros suficientes** y la actualización del punto 3 esté
   activa.

### Lo que decide el usuario

- Si se hacen A y B (pools de terceros con custodia: la custodia es decisión de
  cada operador, Zoka no los opera).
- Si se arma la actualización de red del punto 3, y con qué números: salidas
  del coinbase (16) y pagos por bloque (32).
- Si C sigue en 2028 o se adelanta.

### Decisión (27/11/2026)

El usuario delegó la decisión. Queda así:

1. **B:** probar xmrig-proxy contra el Stratum del nodo y escribir la guía. Es
   lo próximo de minería.
2. **A:** el RPC con los nombres de `monerod` entra en la próxima versión del
   nodo que toque la minería (5.2.0), con la prueba contra nodejs-pool. Los
   pools con custodia los opera cada uno; Zoka no opera ninguno.
3. **La actualización de red** (coinbase de N salidas y más pagos por bloque)
   espera a que los nodos descarten las pruebas validadas y a una comisión que
   suba con la ocupación: ver [TOPE-DE-PAGOS.md](TOPE-DE-PAGOS.md). Hasta
   entonces, 16 pagos por bloque.
4. **C** queda para después de la mainnet, si hay mineros suficientes.

### Decisión (10/12/2026): el coinbase de varias salidas, ahora

El usuario decidió no esperar a la suba del tope de pagos. Lo que frenaba esa
suba era el peso de las pruebas, y las salidas del coinbase no llevan prueba.

- **Tope:** 64 salidas (`model::MAX_COINBASE_OUTPUTS`). Una billetera liviana
  baja 100 bloques por página, y cada salida pesa unos 2,6 KB. Con 64 salidas,
  el peor caso es de unos 25 MB por página, cuando el tope de una página es de
  64 MB. Se puede subir por altura.
- **Altura:** en la mainnet, desde el bloque 2 (el 1 es el premine). En la
  testnet, desde el bloque **25.000** (`ledger::TESTNET_COINBASE_OUTPUTS_HEIGHT`,
  fijado por el nodo 5.3.0; cerca del 16/12/2026). Un nodo anterior a la
  5.3.0 rechaza el primer coinbase compartido y se queda atrás. En regtest,
  desde el bloque 6, para ensayarlo en las pruebas.
- **Reglas:** si hay más de una salida, cada una vale algo. Una salida de
  valor cero solo le pesaría a cada billetera que escanea. Antes de la altura,
  un coinbase de varias salidas se rechaza (`coinbase outputs`).
- **Reparto:** `stark::split_reward` divide la recompensa por peso, redondea
  hacia abajo y le da el resto a la primera. Una parte que da cero espera a un
  bloque siguiente. El Stratum y la API de minería siguen pagándole a una
  dirección. Lo que lo expone (el RPC de `monerod` o P2Pool) es otro paso.
- **Las apps:** ZKAPriv y la billetera web ya leen cada salida del coinbase
  como una nota más, porque su código de escaneo no cambió (prueba
  `a_light_wallet_spends_its_share_of_a_shared_coinbase`). Antes de la altura
  de la testnet tienen que actualizarse los nodos: las semillas, el
  explorador, ZSilent (que trae el nodo) y el nodo de Bitnex.

### Probado (28/11/2026): xmrig-proxy

La B, hecha. Guía en inglés: [XMRIG-PROXY.md](XMRIG-PROXY.md).

- **Armado:** xmrig-proxy 6.27.0 oficial para Windows x64 (hash del zip y firma
  GPG de XMRig verificados), en modo nicehash, contra el Stratum de ZSilent 5.1.3
  en la PC (nodo 5.1.1). El proxy entró con la dirección completa (1.763
  caracteres) de una billetera de prueba descartable. Como la cadena no muestra a
  quién le paga un coinbase, esa billetera decía qué bloques salían del proxy.
- **Mineros:** dos XMRig 6.25.0 detrás del proxy, uno con 3 hilos en modo rápido
  (unos 300 H/s) y otro con 1 hilo en modo liviano (unos 30 H/s).
- **Resultado en 10 minutos:** 33 aciertos aceptados y ninguno rechazado, todos
  por una sola conexión al nodo. El bloque **12.075** salió por el proxy, y sus
  12 ZKA llegaron a la billetera de prueba.
- **Por qué anda sin tocar el nodo:** el nodo le da a cada conexión su propio
  extranonce (los 32 bits de arriba del nonce), y el proxy le da a cada minero un
  byte alto distinto de los 32 de abajo. El nodo recalcula el hash de cada
  acierto.
- **Defender** pone xmrig-proxy en cuarentena como `Program:Win32/Contebrew.A!ml`
  (ThreatID 251873). Con el OK del usuario se permitió esa detección solo
  durante la prueba, y después se sacó el permiso.

## Historia (octubre, Quantic v1)

## Estado

| | Estado |
| --- | --- |
| PoW compatible con XMRig (consenso) | Hecho. Vale desde el génesis de la testnet del 23/10 (`b7d58bf4…`) |
| Stratum en el nodo (`--stratum host:puerto`) | Hecho y probado con XMRig. Es minería solo a través del nodo propio, sin custodia |
| ZSilent 3.0.2: sección Stratum | Hecho. Se retiró la sección Mining Pool de Zenith |
| RPC para el software de pools de Monero | Pendiente (ver «Pools grandes») |
| Pool sin custodia propio, estilo P2Pool | Pendiente (ver «Opciones») |

## El PoW de Quantic (v2)

`build_quantic_pow_input` en `src/mining/pow.rs` arma un blob de 76 bytes con la
forma del de Monero, que es lo que XMRig sabe recorrer:

| Bytes | Contenido |
| --- | --- |
| 0 | versión `0x02` |
| 1..7 | hora del bloque, u48 little endian |
| 7..39 | SHA-256 de `zoka-quantic-pow-v2-where`, chain_id, prev_hash y altura |
| 39..43 | nonce de 32 bits, little endian (el que cambia XMRig) |
| 43..75 | SHA-256 de `zoka-quantic-pow-v2-what`, merkle_root, state_root y extranonce |
| 75 | cero |

- El nonce de 64 bits del encabezado es `extranonce << 32 | nonce32`. Con el
  extranonce, cada conexión del Stratum recorre su propio espacio sin tocar el
  coinbase.
- El hash es RandomX `rx/0` estándar (`randomx-rs`). La semilla de la época es
  SHA-256 de 32 bytes, y la recibe el minero en `seed_hash`.
- El hash se compara con el objetivo como un número little endian de 256 bits,
  como en Monero. Por eso el objetivo de 8 bytes que entiende XMRig sirve tal
  cual.
- Regtest hashea con SHA3 para ir rápido: XMRig no puede minarla, y el Stratum
  se niega a arrancar ahí.

## El Stratum del nodo

`src/quantic/stratum.rs`. Habla el protocolo de pools de Monero (`login`, `job`,
`submit`, `keepalived`).

- **A quién paga.** Cada bloque le paga entero a la dirección del `login` del
  minero:
  - una dirección completa;
  - una corta, que el nodo resuelve con su directorio (tiene que estar
    publicada);
  - si el login no es una dirección (por ejemplo `x`, o el nombre de un
    equipo), a la de `--quantic-mine-to` del nodo.

  Un login que empieza como dirección de Quantic (`zq1`, `zqtest1`,
  `zqregtest1`) y no es de esta red, o está mal copiado, recibe un error. No se
  le paga en silencio a la del nodo.
- **Aciertos.** Son 16 veces más fáciles que un bloque, para ver que el minero
  trabaja. El nodo recalcula cada hash. Si no coincide con el del minero, lo
  rechaza: el formato no es el que el minero cree.
- **Plantillas.** Se rehacen cuando cambia la punta o cada 30 s. Puede haber
  hasta 16 direcciones de cobro distintas a la vez, porque cada una necesita su
  prueba Halo 2 del coinbase en cada plantilla.
- **Límites.** Hasta 256 conexiones a la vez y líneas de hasta 8 KiB.
- **Dónde escucha.** Por defecto, en `127.0.0.1`. Abrirlo a la red local es una
  decisión de quien corre el nodo.
- **API.** `GET /quantic/stratum` devuelve dónde escucha, los mineros
  conectados, los aciertos aceptados y rechazados, y los bloques encontrados.
- **ZSilent.** La sección **Stratum** lo enciende, por defecto solo para esta
  PC; una opción lo abre a la red local. ZSilent reinicia el nodo con
  `--stratum`, muestra el estado y arma la línea de XMRig. No trae ni lanza
  XMRig, y avisa que los antivirus lo tratan como amenaza.

```sh
xmrig -o 127.0.0.1:3333 -u <dirección corta publicada> -p x -a rx/0
```

### Lo que se probó (23/10)

XMRig 6.26.0 oficial (hash del zip verificado) contra un nodo de testnet local y
aislado, con el génesis nuevo, entrando con la dirección corta de una wallet de
prueba:

- 6 aciertos aceptados a dificultad 4096 y ninguno rechazado: el hash que
  recalcula el nodo es el mismo que el de XMRig;
- 3 bloques de XMRig entraron en la cadena;
- la wallet cobró los 36 ZKA de esos 3 bloques (todavía sin madurar) por su
  dirección corta.

Ese mismo día, en la PC del usuario: XMRig 6.25.0 oficial (versión gcc,
verificada contra el `SHA256SUMS` del release) minó por la red local contra
ZSilent 3.0.3, con la dirección corta de la wallet del equipo. Encontró 7
bloques en minutos, con 0 aciertos rechazados.

Windows Defender cierra XMRig a los pocos segundos de arrancar
(`Trojan:Win64/HashvaultMiner.A`, ThreatID 2147978346). Le pasa a cualquier
minero de CPU; no es algo de Zoka. Una exclusión de carpeta no alcanza, porque
lo detecta por comportamiento. Para la prueba, el usuario permitió esa
detección puntual mientras duró.

## Pools grandes

- **Pools de Monero (nodejs-pool, cryptonote-nodejs-pool y parecidos).** Le
  piden al nodo `get_block_template`, con un espacio reservado para su
  extranonce, y `submit_block`. Arman el blob a minar con un módulo nativo que
  conoce el formato de cada moneda. Para que un operador sume Zoka hacen falta
  dos cosas:
  - un RPC del nodo con esos dos métodos, que devuelva el blob de 76 bytes, el
    extranonce y la semilla, y acepte el bloque resuelto;
  - el formato de Zoka en ese módulo, o que el pool tome el blob ya armado del
    nodo.

  Esos pools tienen custodia: cobran ellos y les pagan después a los mineros.
  Es decisión de cada operador. Zoka no diseña pools con custodia.
- **xmrig-proxy.** Junta muchos XMRig en una sola conexión de Stratum. Debería
  funcionar contra el nodo, pero falta probarlo.
- **P2Pool.** El de Monero es solo de Monero: su cadena de aciertos paga en el
  coinbase de Monero, con el formato de transacciones de Monero. Para Zoka
  habría que construir uno propio (opción C de abajo), no sumarse al existente.

## Opciones de un pool propio, sin custodia

**B. Equipos (lo de Zenith, llevado a Quantic).** Un coordinador reparte turnos
según el trabajo aportado, y cada bloque le paga entero al del turno. No cambia
el consenso, pero hace falta confiar en el coordinador. Ya no está en ZSilent:
se retiró junto con el resto del minado en equipo de Zenith, y no es la
prioridad.

**C. Cadena de aciertos estilo P2Pool.** Los mineros arman entre todos una
cadena de aciertos, y cada bloque real les paga en su coinbase a los que
aportaron en la última ventana. Nadie coordina ni tiene custodia.

- El consenso admite hasta 64 acciones en el coinbase (`MAX_ACTIONS_PER_TX`), y
  solo el génesis exige una (`check_coinbase` en
  `crates/zoka-quantic/src/state.rs`). Un coinbase de varias salidas **no
  necesita fork**.
- Su costo: cada salida es una acción de Orchard con su prueba Halo 2, y hay
  que rehacerla en cada cambio de plantilla. Con 2 acciones tarda del orden de
  un segundo; con 64, falta medirlo.
- Variante más barata: cada bloque les paga solo a los N con más saldo
  acumulado (por ejemplo, N = 8).

## Orden propuesto

1. **Hecho:** PoW v2 y Stratum en el nodo. Cualquiera con XMRig mina a través
   de su nodo, y un operador puede poner un nodo con `--stratum` para varios
   mineros, cada uno cobrando a su dirección.
2. **Siguiente:** el RPC para el software de pools de Monero
   (`get_block_template` y `submit_block`), para que un pool existente pueda
   sumar Zoka.
3. **Después de la mainnet, si hay muchos mineros:** la opción C, con N salidas,
   midiendo antes el costo de prueba del coinbase.

## Preguntas abiertas

- ¿Cuántas salidas aguanta un coinbase sin que la plantilla tarde demasiado en
  rehacerse?
- En la opción C, ¿cuál es la ventana de aciertos, y cómo se paga un bloque que
  cae cuando cambia la ventana?

## 29/12/2026: el reparto cuenta lo que cada uno ya debe

**El hallazgo (bug bounty, 154).** Hasta la `5.6.2`, la plantilla pagaba
primero lo anotado por encima del pago mínimo y repartía el resto por peso
entre los más pesados de la ventana, sin mirar cuánto debían ya. Con 15 mineros
o menos no pasa nada. Con más mineros que salidas, los grandes cobraban en cada
bloque la parte de los chicos que no entraban, hasta que a cada chico se le
debía 1 moneda entera. El que se iba en ese momento se llevaba la diferencia.

**La regla nueva** (`plan`, en `stark_pool.rs`):

1. La comisión, si hay salida para ella.
2. A cada minero se le debe lo que tenía anotado más su parte de este bloque.
3. Primero cobran los que se fueron y tienen el pago mínimo o más, enteros:
   ningún bloque posterior les va a anotar nada.
4. Después, los que están minando, de mayor a menor, lo que se les debe. Si la
   recompensa no alcanza para todos, cada uno cobra la misma fracción.
5. Los que se fueron con menos del mínimo cobran si sobran salida y recompensa.
6. Lo que queda cuando hay más mineros que salidas es un adelanto, en partes
   iguales, para los que cobran en ese bloque.

Los créditos suman cero, así que lo que se debe suma siempre la recompensa o
más: con una salida para cada uno no hay adelantos y un solo bloque deja todas
las cuentas en cero.

**El pago mínimo baja de 1 a 0,1** y solo frena a quien se fue. Con 1, el que
se iba de un pool lleno debiéndosele menos no cobraba nunca.

**Medido** con un modelo del reparto (12 monedas por bloque, 15 salidas):

| Caso | `5.6.2` | `5.6.3` |
| --- | --- | --- |
| Uno con la mitad del trabajo junto a 100 chicos, que se va al bloque 17 | cobra 77 monedas de más (1,75 veces lo suyo) | 0,3 de más |
| Uno con el 30 % junto a 400 chicos, 120 bloques | 360 de más | 0,6 de más |
| El mismo, cambiando de dirección cada vez que debe | 360 de más | 30 de más; 113 en 1.500 bloques |
| Unos 150 mineros a la vez, que entran y salen (1.200 bloques): lo que se les queda debiendo a los 879 que se fueron | 324 | 9 |

Cambiar de dirección para dejar la deuda atrás sigue siendo posible: un
coinbase no puede pagar menos que la recompensa, y alguien tiene que cobrar por
adelantado cuando no entran todos. Pero la ganancia se achica sola (en 1.500
bloques cobra un 2 % más que lo suyo), porque cada deuda abandonada reduce los
adelantos que siguen. Subir `--pool-max-outputs` la achica también, al costo de
2,6 KB por salida.

La cuenta guardada no cambia de formato: el pool se actualiza sin tocar nada y
los bloques siguientes saldan lo que había.

