# Minería con pools en Zoka Quantic

Primera versión: 22/10/2026, un borrador de diseño de un pool. Actualizado el
23/10/2026, después de que el usuario pidiera apuntar a los pools grandes y a
P2Pool, con opciones Stratum. **Rehecho el 26/11/2026 para la testnet v3
(STARK):** la sección que sigue manda; lo de abajo de «Historia (octubre,
Quantic v1)» describe la red de Orchard y queda como antecedente.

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
