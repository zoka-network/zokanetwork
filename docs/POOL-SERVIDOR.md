# Dónde corre el pool: el servidor

> **Decisión del 23/12/2026: el VPS 2, sin gastar.** El pool de la mainnet va
> al lado del de la testnet, que anda ahí desde el 18/12 (el usuario: «si no
> nos cuesta, hacelo en la VPS de Contabo; yo luego hablo con ellos»).
>
> - **Servicio:** `zoka-pool-mainnet`, con usuario `zokapool-mainnet`, base
>   `/var/lib/zoka-pool-mainnet`, `CPUWeight=50` y `MemoryMax=2560M`, como
>   el de la testnet. Lo escribe el paso `pool` del kit
>   (`scripts/vps-mainnet-instalar.ps1 -Paso pool -FeeTo <ZQKEY…>`) y se
>   enciende el día L con `-Paso pool-encender`.
> - **Puertos:** Stratum en el **4444** (el 3333 de esa IP es el de la
>   testnet, y cambiarlo cortaría a sus mineros), P2P 4436/udp sin abrir,
>   API 127.0.0.1:9250 y pública 9251.
> - **Stratum con TLS (25/12):** el mismo Stratum cifrado en el **4445**
>   (3335 la testnet), con `zoka-stratum-tls@mainnet`, escrito y apagado
>   hasta el día L. Ver el punto 7.
> - **Nombres:** Stratum `stratum.pool.zoka.network:4444` (A a 13.140.206.11,
>   sin proxy), API `pool-api.zoka.network` por el túnel del VPS 2 y la web
>   en `pool.zoka.network`.
> - **Comisión:** 1 %, a la billetera del pool, que se crea sin conexión con
>   las demás.
> - **Memoria:** el VPS 2 usa hoy 1,7 GB de 7,75. Con el nodo y el pool de la
>   mainnet llega a unos 4,5 GB.
> - **Mudanza:** a un servidor propio si pasa los ~300 mineros o la mitad de
>   la CPU, si atacan el puerto 4444 o si Contabo dice que no. La consulta
>   del punto 3 la retoma el usuario cuando quiera.

Escrito el 17/12/2026 para que decida el usuario. El diseño del pool (sin
custodia, `serve --pool`, pago en el propio coinbase) está en
`docs/QUANTIC-POOL-DE-MINERIA.md` de la rama `pool-sin-custodia`, que
dejaba abierta esta pregunta: «preguntarle a Contabo o pasar directo a otro».
Los recursos salen de lo medido en los VPS el 17/12
([MAINNET-VPS.md](MAINNET-VPS.md)).

## 1. Lo que necesita

Un pool es un nodo completo más un Stratum público. **No mina:** los
mineros calculan en sus PC y le mandan aciertos. El servidor arma las
plantillas, verifica cada acierto con un hash RandomX, lleva la cuenta y
reparte el bloque encontrado.

| | Estimado |
| --- | --- |
| Memoria | ~1,25 GB por nodo con Stratum (ensayo de la fase 3), con RandomX en modo liviano. Con `ZOKA_RANDOMX_MODE=full`, 2,1 GB más |
| CPU | Un acierto cada ~15 s por minero (vardiff). En modo liviano, ~30 H/s por hilo: 100 mineros usan 0,25 núcleos, 300 usan 0,7 y 1.000 usan 2,2. En modo completo, 10 veces menos |
| Disco | Una copia de la cadena (hoy, 13 a 27 MB por día en la testnet; en la mainnet, más las salidas del coinbase del pool: unos 42 KB por bloque con 16 salidas, ~30 MB por día) |
| Red | Stratum: unos bytes por trabajo y por acierto. Con 1.000 mineros, del orden de 50 a 100 KB/s, más lo del nodo |
| Puertos | Stratum en TCP público, sin Cloudflare en el medio: 3333 la testnet (en línea desde el 18/12) y 4444 la mainnet (decidido el 23/12). P2P del nodo del pool en UDP (4434 la testnet, 4436 la mainnet); la API del pool en 127.0.0.1 (9190/9191 la testnet, 9250/9251 la mainnet), por un túnel |

**En los VPS de hoy entra:** el VPS 2, que no lleva ni el explorador ni el
faucet, quedaría en unos 3,1 GB de 7,75 con la testnet, la mainnet y el pool
de la mainnet. Con el pool de la testnet, 1,25 GB más. Pero hay dos
problemas que no son de recursos:

- **Las reglas de Contabo** (punto 2).
- **El riesgo compartido.** El Stratum es un puerto TCP abierto a cualquiera,
  en la misma IP que una semilla con clave de autoridad y un relay. Un
  ataque de denegación de servicio contra el pool, una denuncia por abuso o
  una suspensión de la cuenta pegarían también en la autoridad y en las
  semillas de las dos redes.

## 2. Qué dicen las reglas de Contabo

- **Términos y condiciones** (vigentes desde diciembre de 2025, cláusula 9,
  «Unauthorized forms of use»): no nombran la minería ni las criptomonedas.
  Prohíben «Any scripts and programs that could potentially impair and/or
  disrupt the function of the server or other services located within the
  Provider's network» y «Any scripts and programs that could potentially
  extensively wear and/or tear Provider's hardware or bandwidth».
  <https://contabo.com/en/legal/terms-and-conditions/>
- **Su página sobre cripto** («Can I use Contabo servers for crypto?»,
  actualizada el 2/12/2026):
  - la minería está prohibida en los VPS, porque «constant high CPU load
    caused by mining makes you a noisy neighbor»;
  - en cambio, se permite donde los recursos son dedicados: «You can mine
    Bitcoin or other cryptocurrencies on our product lines with dedicated
    resources»;
  - y sobre los nodos: «our servers are optimized to host various types of
    Crypto-Nodes».

  <https://contabo.com/blog/can-i-use-contabo-servers-for-crypto/>

Un pool no mina y no deja la CPU alta. Aun así, las reglas no hablan de
pools, y la suspensión de la cuenta se llevaría las semillas de las dos
redes. Por eso se pregunta por escrito antes de instalarlo.

## 3. La consulta a Contabo (la manda el usuario)

En inglés, por el formulario de soporte del panel:

```text
Subject: Is a mining pool server (no hashing) allowed on a Cloud VPS?

Hello,

We have two Cloud VPS with you (vmi3724164 and vmi3724165). They run full
nodes of an open-source cryptocurrency network, Zoka Quantic. We do not mine
on them, as your rules require.

Before installing anything, we would like to ask whether we may also run a
mining pool server on one of them:

- What it is: a full node plus a Stratum server. Miners connect from their
  own computers, mine there, and send the server their "shares" (the
  solutions they find).
- What the server does: it does not compute mining hashes. It prepares the
  block templates, checks each share it receives (one hash per share), keeps
  the accounting and relays the blocks found to the network.
- Estimated use: about 1.5 GB of RAM; under one vCPU on average with up to
  300 connected miners (each sends one share about every 15 seconds); about
  100 KB/s of traffic; disk that grows with the blockchain, a few tens of MB
  a day today. One public TCP port (3333) for the miners.

Is this allowed on a Cloud VPS under your terms? If not, is it allowed on a
Cloud VDS?

Thank you,
The Zoka Network team
```

**Traducción al castellano:**

```text
Asunto: ¿Se permite un servidor de pool de minería (sin calcular hashes) en un Cloud VPS?

Hola:

Tenemos dos Cloud VPS con ustedes (vmi3724164 y vmi3724165). Corren nodos
completos de una red de criptomoneda de código abierto, Zoka Quantic. No
minamos en ellos, como piden sus reglas.

Antes de instalar nada, queremos preguntarles si también podemos correr un
servidor de pool de minería en uno de ellos:

- Qué es: un nodo completo más un servidor Stratum. Los mineros se conectan
  desde sus propias computadoras, minan ahí y le mandan al servidor sus
  «aciertos» (las soluciones que encuentran).
- Qué hace el servidor: no calcula hashes de minado. Prepara las plantillas
  de bloque, verifica cada acierto que recibe (un hash por acierto), lleva la
  cuenta y reenvía a la red los bloques encontrados.
- Uso estimado: unos 1,5 GB de RAM; menos de un vCPU en promedio con hasta
  300 mineros conectados (cada uno manda un acierto cada unos 15 segundos);
  unos 100 KB/s de tráfico; disco que crece con la cadena, unas decenas de MB
  por día hoy. Un puerto TCP público (3333) para los mineros.

¿Está permitido en un Cloud VPS según sus términos? Si no, ¿está permitido en
un Cloud VDS?

Gracias,
El equipo de Zoka Network
```

## 4. Alternativas

Se buscaron proveedores cuyas reglas permitan **por escrito** un pool o
nodos de cripto. Ninguno nombra un «mining pool». Lo más cerca que se
encontró son dos casos:

- reglas que permiten **minar**, que es más de lo que hace un pool;
- reglas que permiten **nodos**, que es lo que el pool lleva adentro.

Precios leídos el 17/12/2026, sin impuestos salvo que se diga.

| Proveedor y plan | Recursos | Precio por mes | Región | Lo que dicen sus reglas |
| --- | --- | --- | --- | --- |
| **Contabo Cloud VDS S** (la misma cuenta) | 6 vCores dedicados, 24 GB, 180 GB NVMe, 250 Mbit/s | desde 43,20 € (la página muestra también 54 €; parece ser con IVA: confirmar al contratar) | UE (Alemania), Reino Unido, EE. UU., Singapur, Japón, India, Australia | «You can mine Bitcoin or other cryptocurrencies on our product lines with dedicated resources» y «our servers are optimized to host various types of Crypto-Nodes» ([cripto](https://contabo.com/blog/can-i-use-contabo-servers-for-crypto/), [VDS](https://contabo.com/en/vds/)) |
| **RamNode VDS** (CPU dedicada) | 2 núcleos dedicados y 8 GB por 50 USD; 4 núcleos y 16 GB por 90 USD | 50 a 90 USD | EE. UU. (Países Bajos, con algunos planes) | Su AUP (7/12/2023) prohíbe «cryptocurrency mining» (4.26) y lista «crypto verification (i.e., SmartNodes, etc.; only allowed on VDS)» (4.34): los nodos se permiten solo en VDS ([AUP](https://clientarea.ramnode.com/aup.php), [precios](https://www.ramnode.com/pricing)) |
| **VPSDime** | Linux12GB: 4 vCPU compartidos, 12 GB, 60 GB (Premium16GB: 4 vCPU, 16 GB, 80 USD) | 14 USD | Seattle, Los Ángeles, Dallas, Nueva Jersey, Londres, Ámsterdam | Permitido: «Cryptocurrency staking and validator nodes». Prohibido: «Cryptocurrency mining. Staking and validator nodes are fine; mining is not». Lo que no está cubierto: «ask us first» (revisado el 6/12/2026) ([reglas](https://vpsdime.com/knowledgebase/acceptable-use/whats-allowed), [planes](https://vpsdime.com/)) |

**Descartados:**

- **Hetzner:** prohíbe minar, y según varias notas también correr nodos
  ([The Block](https://www.theblock.co/post/165976/host-of-10-of-ethereum-nodes-prohibits-crypto-usage-discussing-consequences)).
- **OVHcloud:** dice que no aloja aplicaciones de blockchain de prueba de
  trabajo ni minería ([su página](https://us.ovhcloud.com/solutions/blockchain/)).
  Zoka usa prueba de trabajo.
- **DigitalOcean:** prohíbe «Mining any cryptocurrency … without explicit
  written permission» ([AUP, 20/3/2026](https://www.digitalocean.com/legal/acceptable-use-policy)).
  Habría que preguntar igual.
- **EDIS:** «All cryptocurrency mining activities are prohibited» y nada
  sobre pools ([AUP](https://docs.edisglobal.com/acceptable-use-policy)).
- **Cherry Servers:** vende servidores para Bitcoin y para validadores, pero
  en metal dedicado, desde unos 760 USD
  ([página](https://www.cherryservers.com/bitcoin-dedicated-server)).

## 5. Recomendación

1. **Mandar la consulta a Contabo** (punto 3). Pregunta por el VPS y, si no
   se permite, por el VDS, que es la misma cuenta.
2. **Si Contabo dice que sí en el VPS:**
   - los dos pools van al VPS 2: el de la testnet en enero y el de la
     mainnet el día L;
   - cada uno con su servicio, `MemoryMax=2500M`, `CPUWeight=50` (las
     semillas ganan si hay competencia) y RandomX liviano;
   - se muda a un servidor propio cuando pase los ~300 mineros, la mitad de
     la CPU o si hay un ataque contra el puerto 3333.
3. **Si dice que no, o no contesta:** un **Contabo Cloud VDS S**. Sus reglas
   permiten hasta minar, así que el pool queda cubierto sin dudas. Es la
   misma cuenta y el mismo centro de datos, y le sobra para RandomX en modo
   completo. De paso, su nodo puede ser una tercera semilla de la mainnet,
   sin clave de autoridad.
4. **VPSDime** es la opción barata si el usuario prefiere otro proveedor. Es
   la única con una región en Ámsterdam, cerca de los VPS. Igual hay que
   preguntarles antes («ask us first»), y sus núcleos son compartidos.
5. **Nunca en la PC del usuario**, ni con puertos del router.

## 6. Nombres

- **Web del pool:** `pool.zoka.network` (Pages).
- **Stratum:** `stratum.pool.zoka.network:4444`, un registro A en modo «DNS
  only», sin proxy, porque Cloudflare no pasa Stratum. El de la testnet es
  `stratum.testnet.pool.zoka.network:3333`, en la misma IP.
- **API del pool**, por un túnel: tiene que ser un nombre de un solo nivel
  bajo la zona, como `pool-api.zoka.network` y `testnet-pool-api.zoka.network`.
  El certificado gratis de Cloudflare no cubre `api.pool.zoka.network`.
- **Web de la testnet:** `testnet-pool.zoka.network`, decidido por el usuario
  el 18/12: un solo nivel bajo la zona, como la API.

## 7. Stratum con TLS (25/12)

XMRig habla Stratum en texto plano: cualquiera en el camino ve la dirección
de cobro con que entra un minero y que su IP mina Zoka. Desde el 25/12 el
mismo pool también se ofrece cifrado, en otro puerto, sin tocar el nodo
(congelado) ni el Stratum de siempre.

- **El programa:** `zoka-stratum-tls`, del repo zokapool (carpeta
  `stratum-tls/`): Rust con tokio y rustls sobre aws-lc-rs. Escucha con TLS
  y pasa los bytes tal cual al Stratum del mismo servidor.
- **El intercambio de claves:** prefiere **X25519MLKEM768** (híbrido,
  postcuántico) y acepta X25519, P-256 o P-384 si el minero no lo ofrece.
  TLS 1.3 y 1.2. Probado el 25/12 con XMRig 6.25.0: ofrece solo X25519
  (clásico), así que hoy los mineros con XMRig entran cifrados pero con
  intercambio clásico; el híbrido queda listo para cuando XMRig traiga un
  OpenSSL que lo ofrezca.
- **El certificado:** propio, ECDSA P-256, de 10 años (vence el 22/12/2036),
  creado en el VPS 2; su clave nunca salió de ahí. Los mineros lo fijan por
  su huella, el SHA-256 del certificado en DER
  (`openssl x509 -in cert.pem -outform DER | sha256sum`), con
  `--tls-fingerprint` de XMRig:

  | Red | Stratum con TLS | `--tls-fingerprint` |
  |---|---|---|
  | Testnet | `stratum.testnet.pool.zoka.network:3335` | `425b2914a95a46b23ec506306620cbf7bac085c9be9baebd7e3130a275a0e8b1` |
  | Mainnet | `stratum.pool.zoka.network:4445` | `659f7a252a3b3fcccd0d409887ff081d4c7c020c5737fc5124d10a80630bd992` |

  Las dos huellas están en la web del pool (`TLS_FINGERPRINT` de
  `src/lib/config.ts` en zokapool). Si un certificado se renueva, la huella
  cambia: hay que cambiarla ahí, publicar la web y avisar a los mineros.
- **El servicio:** plantilla `zoka-stratum-tls@.service` en el VPS 2, con su
  propio usuario sin privilegios (`zoka-stratum-tls`) y endurecida
  (`systemd-analyze security` da 1,4, «OK»): sin capacidades,
  `ProtectSystem=strict`, filtro de llamadas `@system-service`,
  `MemoryMax=256M`. Cada instancia lee su `LISTEN` y su `UPSTREAM` de un
  archivo de entorno:
  - `@testnet`: 0.0.0.0:3335 → 127.0.0.1:3333, encendida desde el 25/12, con
    `ufw allow 3335/tcp`;
  - `@mainnet`: 0.0.0.0:4445 → 127.0.0.1:4444, escrita y **apagada**, sin
    regla de ufw. Se enciende el día L después de `pool-encender`
    ([GUION-DIA-L.md](GUION-DIA-L.md)).
- **Topes:** 1.024 conexiones, 10 s para el saludo TLS y 600 s sin tráfico
  cierran la conexión.
- **El registro:** por conexión, la versión de TLS, el grupo de intercambio,
  el cifrado, los bytes y los segundos. Nunca una IP ni lo que manda el
  minero (ahí va la dirección de cobro). Se mira con
  `journalctl -u zoka-stratum-tls@testnet`.
- **El tope por IP del pool.** El Stratum del nodo acepta 16 conexiones por
  IP (`POOL_MAX_PER_IP`, por /64 en IPv6). Detrás del proxy todos los
  mineros llegarían desde 127.0.0.1 y entrarían 16 en total. Por eso el
  proxy le da a cada IP de minero una dirección propia de 127.0.0.0/8, con
  una clave que sortea al arrancar y no guarda: el pool sigue contando por
  minero sin saber su IP. Hay 16,5 millones de direcciones; si dos mineros
  caen en la misma, comparten sus 16 conexiones.
- **Actualizarlo:** subir `stratum-tls/` al VPS 2, compilar con baja
  prioridad (`systemd-run --wait --nice=19 -p CPUWeight=20 … cargo build
  --release --locked -j 2`, unos 2 min 30 s), copiar el binario a
  `/usr/local/bin/zoka-stratum-tls` y reiniciar las instancias encendidas.
