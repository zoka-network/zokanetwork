# La mainnet en los VPS: el procedimiento (fase 4)

Escrito el 17/12/2026 para la fase 4 de [HOJA-MAINNET.md](HOJA-MAINNET.md)
(D4: la mainnet corre en los dos VPS de hoy, al lado de la testnet).

**Estado al 23/12/2026:** el paso `preparar` ya corrió en los dos VPS con el
binario 5.5.0 (`9a797080…`). El servicio `zoka-mainnet` está escrito y
apagado, y las dos semillas están en el manifiesto. Además:

- el túnel de `api.zoka.network` (`zoka-mainnet-tunnel`, en el VPS 1) está
  instalado;
- el ensayo 3 corre en su propio servicio (punto 7).

La ceremonia y el día L siguen pendientes.

- **Kit:** [scripts/vps/mainnet-vps.sh](../scripts/vps/mainnet-vps.sh), que
  corre en cada VPS, y
  [scripts/vps-mainnet-instalar.ps1](../scripts/vps-mainnet-instalar.ps1),
  que lo lleva desde la PC, un paso por vez, como los scripts de la testnet
  (`semilla-vps.sh`, `vps-v3-1-claves-autoridad.ps1`, `vps-actualizar-binario.ps1`).
- **El pool** tiene su propio documento: [POOL-SERVIDOR.md](POOL-SERVIDOR.md).

## 1. Lo medido el 17/12

Por SSH (puerto 2222), solo con comandos de lectura: `free`, `df`, `du`,
`ss`, `ufw status`, `systemctl show`, el historial de `sar` (sysstat guarda
una muestra cada 10 minutos) y `/status` del nodo. No se instaló, reinició
ni cambió nada.

| | VPS 1 (13.140.206.10) | VPS 2 (13.140.206.11) |
| --- | --- | --- |
| Máquina | Contabo Cloud VPS: 4 vCPU AMD EPYC (KVM, con AES y AVX2), 7,75 GB de RAM, **sin swap**, disco de 96 GB | igual |
| Sistema | Ubuntu 24.04.5, encendido hace 44 días | igual |
| Carga (1/5/15 min) | 0,06 / 0,04 / 0,06 | 0,10 / 0,17 / 0,17 |
| CPU ocupada, promedio por día (14 al 17/12) | 1,9 a 2,2 %; pico de 10 min: 15 % | 2,1 a 3,5 %; pico: 17 % (al convertir la base a la 5.4.1, el 15/12) |
| Memoria usada | 1,5 GB (6,4 GB disponibles); promedio por día 1,0 a 1,2 GB, máximo 1,34 GB | 1,27 GB (6,7 disponibles); 0,85 a 1,0 GB, máximo 1,15 GB |
| Nodo de la testnet | 5.4.1 (`cd8ca9a5…`), RSS 0,96 GB; pico del cgroup 2,5 GB | 5.4.1, RSS 0,80 GB; pico del cgroup 2,7 GB |
| Otros servicios | faucet (33 MB), Tor con la .onion (64 MB), túnel de api.zokascan.cc (21 MB), relay1 (8 MB) | relay2 (8 MB) |
| Disco | 6,4 GB usados, **90 GB libres** | 23 GB usados, **74 GB libres** |
| Base de la testnet | 956 MB en el bloque 25.809, más 265 MB de la cadena v2 vieja (`db-v2`) | 855 MB, más 264 MB de `db-v2` |
| Diario del sistema | 364 MB | 336 MB |
| Red desde el arranque | 25,1 GB de entrada y 40,0 GB de salida: 1,5 GB por día | 24,8 y 30,4 GB: 1,3 GB por día |
| Puertos abiertos (ufw) | 22, 80, 443 y 2222/tcp; 4433 y 7842/udp | igual |

- **El pico del cgroup** cuenta también la caché de archivos del nodo, y fue
  al arrancar la 5.4.1, que convierte la base a binario. `sar` no lo vio
  porque duró un minuto. Lo que el nodo ocupa de verdad es el RSS.
- **En el VPS 2**, 11 GB de `/root` son fuentes y cachés de compilación
  (`zkapriv3-src` 3,2 GB, `zoka-fuzz-src-b565f3c5` 2,3 GB, `zoka-src` 1,8 GB,
  rustup y cargo 2,4 GB, y releases viejas). Además, el Debian 11 que compila
  el binario de Linux ocupa 4,7 GB (`/srv/zoka-bullseye`) y Android 2,6 GB
  (`/opt/zoka-android`).
- **Cuánto crece la testnet.** La nota de la 5.4.1 dice que, después de la
  conversión del 15/12, la base quedó en 904 MB en el VPS 1 (24.433
  bloques) y en 831 MB en el VPS 2 (24.444). Hoy, 1.370 bloques después
  (unas 46 horas), está en 956 y 855 MB:
  - crece **13 a 27 MB por día** con bloques casi vacíos, es decir, de 5 a
    10 GB por año;
  - la diferencia entre los dos VPS es el momento en que RocksDB compacta, no
    los bloques;
  - en promedio, la cadena entera ocupa 33 a 37 KB por bloque.
- **Un detalle sin riesgo:** en el VPS 2, `node.identity` de la testnet
  tiene permisos 0644 (en el VPS 1, 0600). Está cifrada y dentro de una
  carpeta 0700, así que nadie más la lee.

## 2. ¿Entra un nodo de la mainnet en cada VPS? Sí

- **Memoria.**
  - Al lanzar, un nodo de la mainnet usa unos 400 MB: en el ensayo de la
    fase 3, la mediana fue 390 MB, con picos de 610 MB
    ([MAINNET-CAPACITY.md](MAINNET-CAPACITY.md)).
  - El VPS 1, que es el más cargado, quedaría en unos 2,1 GB de 7,75:
    sistema y servicios 0,5, testnet 1,0 y mainnet 0,6.
  - El peor caso es que los dos nodos tengan su pico a la vez: la testnet
    2,7 GB, la mainnet 3 GB (su límite) y el resto 0,5. Suman 6,2 GB y
    todavía entran.
  - Por eso el servicio de la mainnet lleva `MemoryHigh=2G` y `MemoryMax=3G`.
    Si un nodo se dispara, se frena él y no tumba al otro.
- **CPU:** sobra.
  - Verificar el bloque lleno más pesado tarda 3,3 s en una PC de 2015, y
    llega un bloque cada 120 s.
  - Hoy cada VPS usa entre el 2 y el 3,5 %.
- **Disco:**
  - con el uso de la testnet de hoy, 13 a 27 MB por día por nodo: años;
  - con bloques llenos todo el día, 9 GB por día por nodo
    ([MAINNET-CAPACITY.md](MAINNET-CAPACITY.md)): los 74 GB libres del VPS 2
    duran unos 8 días;
  - con un décimo de la capacidad, menos de 1 GB por día: más de 2 meses.

  El límite es el disco, como ya dice la hoja. Antes de que el uso suba
  hacen falta la alerta de disco y la poda de pruebas (punto 11).
- **Red:** un nodo que sigue bloques llenos baja unos 110 KB/s. Hoy cada VPS
  mueve 1,3 a 1,5 GB por día.

**Recomendación (la decide el usuario): un archivo de swap de 2 GB en cada
VPS.** Hoy no tienen swap. Con dos nodos, un pico que no se esperaba
terminaría en el OOM killer en lugar de ir más lento un rato:

```text
fallocate -l 2G /swapfile && chmod 600 /swapfile && mkswap /swapfile && swapon /swapfile
echo '/swapfile none swap sw 0 0' >> /etc/fstab
sysctl -w vm.swappiness=10 && echo 'vm.swappiness=10' > /etc/sysctl.d/90-zoka.conf
```

## 3. ¿Entra además un nodo con pool?

Técnicamente sí, en el VPS 2. Pero no se decide por los recursos, sino por
las reglas de Contabo y por el riesgo de compartir servidor con una clave de
autoridad. Está todo en [POOL-SERVIDOR.md](POOL-SERVIDOR.md). En resumen:

- **Memoria.** En el ensayo de la fase 3, el nodo con Stratum llegó a
  1,25 GB, con RandomX en modo liviano (caché de 256 MB). En el VPS 2
  quedarían unos 3,1 GB en uso.
- **CPU.** El Stratum calcula un hash RandomX por cada acierto. En modo
  liviano, un hilo hace unos 30 H/s ([XMRIG-PROXY.md](XMRIG-PROXY.md)). Con
  un acierto cada 15 s por minero (el vardiff del diseño):

  | Mineros | Aciertos por segundo | Modo liviano | `ZOKA_RANDOMX_MODE=full` (+2,1 GB) |
  | ---: | ---: | --- | --- |
  | 100 | 7 | 0,25 núcleos | 0,03 núcleos |
  | 300 | 20 | 0,7 núcleos | 0,1 núcleos |
  | 1.000 | 67 | 2,2 núcleos de 4 | 0,25 núcleos |

- **Disco:** otra copia de la cadena de la mainnet en el mismo disco, más la
  cuenta del pool, que es chica.

## 4. Puertos, carpetas y nombres

| | Testnet (hoy) | Mainnet (kit) |
| --- | --- | --- |
| Servicio | `zoka-seed` | `zoka-mainnet` |
| Usuario | `zoka` | `zoka-mainnet` |
| Binario | `/usr/local/bin/zoka` | `/usr/local/bin/zoka-mainnet`, propio: actualizar la testnet no lo cambia |
| Cadena | `/var/lib/zoka-seed/db` | `/var/lib/zoka-mainnet/db` |
| Identidad P2P | `/var/lib/zoka-seed/node.identity` | `/var/lib/zoka-mainnet/node.identity`, nueva |
| Clave de autoridad | `/var/lib/zoka-authority/.zoka/quantic-testnet` | `/var/lib/zoka-mainnet-authority` |
| Contraseñas (solo root, las lee systemd) | `/etc/zoka-seed.env`, `/root/zoka-authority.env` | `/etc/zoka-mainnet/node.env`, `/etc/zoka-mainnet/authority.env` |
| P2P (UDP, abierto en ufw) | 4433 (el pool de la testnet, en el VPS 2: 4434) | **4435** |
| API local | 9190 (VPS 1), 9180 (VPS 2) | **9240** (el puerto por defecto de la mainnet) |
| API pública, para el túnel (VPS 1) | 9181 | **9241** |
| Túnel (VPS 1) | `zokascan-tunnel`: api.zokascan.cc | `zoka-mainnet-tunnel`: un nombre nuevo, aparte |
| Onion para el Modo Tor | 9444 (solo VPS 1) | **9445**, en los dos VPS (paso `onion`, 25/12) |
| Memoria | sin límite | `MemoryHigh=2G`, `MemoryMax=3G` |

- **VPS 1, el explorador:** suma `--public-api 127.0.0.1:9241`,
  `--tx-index yes` y, cuando exista, `--treasury /etc/zoka-mainnet/treasury.json`.
- **Las semillas no corren Stratum:** Contabo no permite minar.
- **Nombre de la API de la mainnet:** lo elige el usuario.
  - La testnet no se puede mudar: ZSilent, ZKAPriv y la billetera web
    instaladas leen api.zokascan.cc.
  - La propuesta es `mainnet-api.zokascan.cc` o `api.zoka.network`.
  - El nombre tiene que ser de un solo nivel bajo la zona. El certificado
    gratis de Cloudflare cubre `*.zokascan.cc`, pero no `api.mainnet.zokascan.cc`.

## 5. El kit, paso por paso

Cada paso se corre desde la PC con
`powershell -ExecutionPolicy Bypass -File .\scripts\vps-mainnet-instalar.ps1 -Paso <paso> …`.
Se puede repetir sin pisar la identidad, la clave, la cadena ni las
contraseñas, y nunca muestra un secreto.

| Paso | Cuándo | Qué cambia en cada VPS |
| --- | --- | --- |
| `preparar -Binary <zoka de Linux>` | fase 4, antes de la ceremonia (sirve la 5.4.1) | Crea el usuario y las carpetas, instala el binario propio, genera la contraseña y la identidad, abre 4435/udp en ufw y escribe el servicio **sin habilitarlo ni encenderlo**. Deja en `scripts\mainnet-semillas-publicas.json` las dos entradas para el manifiesto. |
| `clave` | ceremonia | Crea la clave de autoridad del VPS (`authority-keygen`), la cifra con una contraseña al azar (`authority-encrypt`), borra con `shred` la copia en claro y suma `--authority` al servicio. Deja las entradas públicas en `scripts\autoridad-mainnet-publicas.json`. |
| `respaldo -Destino <carpeta> -DestinoClave <carpeta>` | ceremonia | Ninguno: copia a la PC los dos archivos cifrados de cada VPS en una carpeta y su contraseña en otra, que tienen que estar en medios distintos. |
| `tesoreria -Treasury <archivo>` | cuando estén las tres claves de vista | VPS 1: valida el archivo (esquema, red, tres billeteras) y lo suma con `--treasury`. |
| `tunel -TunnelCredentials … -TunnelId … -ApiHostname …` | fase 5, para el ensayo 3 y la prueba de T−7 | VPS 1: segundo túnel de cloudflared, con su servicio y su configuración aparte (`/etc/cloudflared/mainnet.yml`), solo postcuántico (`--post-quantum`, punto 10). El de la testnet no se toca. |
| `preparar -Binary <release del día L>` | día L | Cambia el binario de la mainnet por el que tiene el génesis. Con el nodo apagado, no toca nada más. |
| `encender -Genesis <genesis-block.json>` | día L | VPS 1: importa el bloque 1 y enciende. VPS 2: enciende y lo baja del VPS 1. Si el binario no tiene el génesis, apaga y avisa. Espera a que cada nodo se anuncie como autoridad. |
| `onion [-Destino <carpeta>]` | 25/12, una sola vez | Instala Tor si falta y suma a `/etc/tor/torrc` la onion de la mainnet (`/var/lib/tor/zoka-mainnet/`, puerto 9445 hacia `127.0.0.1:9445`), sin tocar la de la testnet. Anota la dirección en `/etc/zoka-mainnet/onion` y en `semilla-publica.json`, y desde ahí `zoka-mainnet` y `zoka-mainnet-ensayo` llevan `--stream-listen 127.0.0.1:9445 --stream-address <onion>:9445`. Reinicia solo los que estaban andando. Con `-Destino`, copia a la PC las claves de la onion de cada VPS. Deja las direcciones en `scripts\mainnet-onion-publicas.json`. |
| `estado` | siempre | Ninguno: solo lee. |
| `ensayo-clave` | ensayo 3 | Crea una clave de autoridad **descartable** en `/var/lib/zoka-mainnet-ensayo/authority`, cifrada con una contraseña al azar (`/etc/zoka-mainnet/ensayo-authority.env`). Deja las entradas públicas en `scripts\autoridad-ensayo-publicas.json`. |
| `ensayo-binario -Binary …` | ensayo 4 | Instala el binario del ensayo en `/usr/local/bin/zoka-mainnet-ensayo`, aparte del de `zoka-mainnet`, que no se toca. Desde ahí el servicio del ensayo usa ese. |
| `ensayo-encender -AuthorityFile … -Manifest … -Opening … -Genesis … [-Base db4]` | ensayo 3 y 4 | Escribe y enciende `zoka-mainnet-ensayo`, sin habilitarlo. Importa el bloque 1 del ensayo en su propia base (`/var/lib/zoka-mainnet-ensayo/db`, o la que diga `-Base`). Un ensayo nuevo usa otra base, así que la vieja no se borra: queda para borrarla a mano. Se niega si `zoka-mainnet` está andando. |
| `ensayo-tesoreria -Treasury …` | ensayo 3 | VPS 1: la tesorería de las billeteras de ensayo. |
| `ensayo-apagar` | al terminar el ensayo | Apaga y borra el servicio, y borra con `shred` la clave de ensayo y su contraseña. La carpeta del ensayo (la base) se borra a mano. |

**Por qué `clave` borra la copia en claro enseguida**, y no después de la
primera firma como en la testnet:

- Antes del génesis, la clave no firma nada (ver el punto 7).
- `authority-encrypt` ya comprobó que las dos mitades cifradas se leen con
  la contraseña.
- Si una clave se pierde antes del día L, se hace otra ceremonia para ese
  VPS y no cuesta nada, porque todavía no está compilada en ninguna release.
- En cambio, una copia en claro que pasa semanas en un disco es un riesgo.

## 6. La ceremonia de claves (fase 4, la hace el usuario)

**Hecha el 24/12** (pasos 2 a 6; el 1 y el 7 ya estaban del 23/12):

- `clave` en los dos VPS: las claves cifradas en `/etc/zoka-mainnet/`, con la
  contraseña en `authority.env` para systemd.
- La clave de la PC, cifrada.
- `respaldo`: los cifrados de los tres y las contraseñas van a dos pendrives
  separados, y en la PC no queda ninguna copia.
- Las tres entradas en `crates/zoka-light/authority/quantic-mainnet.json`,
  2 de 3.
- Las cinco billeteras (Desarrollo, Liquidez, Comunidad, Operaciones y la
  del pool) hechas sin red, dentro de WSL con `unshare --net`. Sus palabras
  van a papel.
- `tesoreria` en el VPS 1 con `tesoreria-mainnet.json`, y `pool -FeeTo` en
  el VPS 2 con `pool.zqkey` (escrito y apagado).

1. **`preparar`** en los dos VPS con el binario publicado (5.4.1 o el
   último). Las dos entradas de `scripts\mainnet-semillas-publicas.json` van a
   `seed_nodes` de `docs/quantic-pq-mainnet-network.v1.json`, con el formato
   de la testnet (`label`, `operator`, `endpoint_id`, `ml_dsa_key_id`,
   `direct_addresses` y `note`). El manifiesto sigue en `pre-genesis`.
2. **`clave`** en los dos VPS.
3. **La clave de la PC**, en una carpeta nueva:

   ```text
   zoka quantic-pq-node authority-keygen --network mainnet --authority <carpeta nueva> --label zoka-pc
   set ZOKA_AUTHORITY_PASSWORD=…   (en esa consola, sin guardarla en un archivo)
   zoka quantic-pq-node authority-encrypt --authority <carpeta>
   ```

   - Los dos archivos cifrados se copian sin conexión, como los de los VPS.
   - `authority-backup` recién acepta la clave cuando está en una release,
     así que se hace después del día L
     ([MAINNET-GENESIS.md](MAINNET-GENESIS.md), ceremonia).
   - ZSilent Mainnet la abre una vez con la contraseña y la pasa a la
     protección de la cuenta de Windows, como en la testnet. Probado el 24/12
     en el ensayo 4 con una clave descartable: firmó con la contraseña y,
     reabierta sin ella, siguió firmando. El paso a paso está en
     [GUION-DIA-L.md](GUION-DIA-L.md) (T0 + 3 h).
4. **`respaldo`**, con dos pendrives: en uno los archivos cifrados de los dos
   VPS y de la PC, en el otro las contraseñas. Los dos se guardan aparte y
   sin conexión. No va solo al disco D:.
5. **Las tres entradas** (PC, VPS 1 y VPS 2) se pegan en
   `crates/zoka-light/authority/quantic-mainnet.json`, con `"threshold": 2`,
   y se compila: `zoka_light_equivalence` comprueba que el nodo, ZKAPriv y la
   billetera web lean lo mismo.
   - El texto de ese archivo dice que la entrada se imprime con
     `quantic-pq-node authority-public`, pero ese comando no existe. La
     imprime `authority-keygen`, y el kit la guarda en
     `/etc/zoka-mainnet/autoridad-publica.json`. Hay que corregir la nota
     en la misma edición.
6. **Las billeteras de la tesorería**, en una PC sin conexión
   ([MAINNET-GENESIS.md](MAINNET-GENESIS.md), punto 3). Con sus tres claves de
   vista se arma `treasury.json` y se corre **`tesoreria`**.
7. **El túnel** (fase 5): se crea en la PC con la cuenta de Zoka de
   Cloudflare, con el `cert.pem` que ya está en `~/.cloudflared/`:

   ```text
   cloudflared tunnel create zoka-mainnet-api
   ```

   El comando deja `~/.cloudflared/<uuid>.json`, que es secreto. Después:
   - **`tunel`** con ese archivo, el UUID y el nombre elegido. Sube las
     credenciales, que en el VPS quedan para `cloudflared`, y en la PC hay
     que borrarlas;
   - la ruta DNS `cloudflared tunnel route dns <uuid> <nombre>`
     **[publica]**, con el OK del usuario.

## 7. Hallazgo: las claves de la ceremonia no deben firmar en un ensayo

La hoja dice, en la fase 5: «Ensayo 3 sobre los VPS con las claves de la
ceremonia». **No conviene hacerlo así.** Las firmas de un ensayo valdrían
también en la mainnet real, y con ellas se podría frenar la red.

- **Qué firma un checkpoint:**
  - `checkpoint_body` firma solo la red, la altura y el hash (`chain_id`,
    `height` y `block_hash`, en `src/checkpoint_authority.rs`);
  - no firma el bloque génesis;
  - un ensayo de la mainnet (`--pre-genesis yes`) usa el mismo `chain_id`,
    `zoka-quantic-mainnet`, que la red real.
- **Qué hace un nodo con un checkpoint más alto que el suyo:**
  - `accept_signed_checkpoint` lo guarda como el vigente si las firmas
    alcanzan el umbral, aunque el nodo no tenga ese bloque;
  - `active_checkpoints` y `validate_candidate_checkpoints`
    (`src/state/chain.rs`) lo hacen cumplir: toda rama que llegue a esa
    altura tiene que pasar por ese hash.
- **Qué pasaría.** Supongamos que el ensayo 3 llega al bloque 1.500 con 2 de
  3 firmas reales. Después del lanzamiento, cualquiera que tenga una copia de
  ese checkpoint (cualquier nodo o billetera de prueba que estuvo en el
  ensayo) se lo pasa a un nodo real:
  - el nodo lo acepta como vigente y lo reparte a sus pares;
  - desde ahí rechaza los checkpoints reales, que son más bajos, por viejos;
  - al llegar al 1.500, rechaza el bloque real;
  - la red se frena en el 1.499 hasta que salga una release que lo ignore.

  Pasa lo mismo si se juntan dos firmas parciales del ensayo, por ejemplo la
  del VPS 1 y la del VPS 2.
- **Hasta hoy no hubo exposición.** El ensayo del 10/12, el del kit y el de
  la fase 3 usaron claves desechables.

**Recomendación (la decide el usuario):**

1. **Sin código.** Las claves de la ceremonia no firman nada antes del día L:
   - el ensayo 3 usa claves de ensayo, que se tiran después, con
     `ZOKA_CHECKPOINT_AUTHORITY_FILE`, como el del 10/12;
   - las apps de la prueba de T−7 compilan ese archivo de ensayo, como la
     WASM aparte del 10/12;
   - las apps finales llevan las claves de la ceremonia, y se compilan igual
     el día L, porque tienen que llevar el hash del génesis.
2. **Además, mientras es gratis (antes del génesis):**
   - que la firma de los checkpoints de la mainnet incluya el hash del
     génesis, en el nodo y en `zoka-light`;
   - o que el ensayo use otro `chain_id`.

   La testnet no cambia. Es un cambio del formato de la mainnet, que todavía
   no tiene ningún checkpoint.

**Cómo correr el ensayo 3 en los VPS sin tocar lo real.** Va con un servicio
aparte, `zoka-mainnet-ensayo`, que es una copia de la unidad con estos
cambios (desde el 23/12, los pasos `ensayo-*` del kit):

- otra base, `/var/lib/zoka-mainnet/ensayo-db`;
- la clave de ensayo en otra carpeta;
- `--pre-genesis yes`;
- en el entorno, `ZOKA_CHECKPOINT_AUTHORITY_FILE` (el archivo con las claves
  de ensayo) y `ZOKA_MAINNET_OPENING`;
- `--seeds` con el manifiesto como archivo, porque el binario 5.5.0 todavía
  no trae las semillas compiladas.

La identidad puede ser la real, porque no firma checkpoints. Al terminar se
borran la base y la clave de ensayo. Así, `zoka-mainnet`, su base y su
registro de alturas firmadas quedan vírgenes para el día L.

## 8. El día L

En el orden de [MAINNET-GENESIS.md](MAINNET-GENESIS.md), después de compilar,
firmar y publicar la release con el génesis:

1. **`preparar -Binary <zoka de Linux del día L>`** cambia
   `/usr/local/bin/zoka-mainnet`. La testnet sigue con su binario.
2. **`encender -Genesis <genesis-block.json>`**: primero el VPS 1, que
   importa el bloque 1, y después el VPS 2.
3. **ZSilent Mainnet en la PC con su clave**, la tercera autoridad.
4. Controles de T+1 h: `estado` (con `ONION=` en los dos); `GET /checkpoint`
   con 2 de 3; pares externos; la API pública por el túnel; un nodo en Modo
   Tor (`serve --tor`, sin `--seeds`) baja la cadena solo por las onion.
5. La mainnet en `NETWORKS` de `tools/alerts-worker` [publica].

## 9. Las onion de la mainnet (25/12)

Sin ellas, el Modo Tor de ZSilent Mainnet y el envío por Tor de ZKAPriv no
encontraban ninguna semilla el día L: los dos usan solo semillas con
`stream_address`.

- El paso `onion` corrió en los dos VPS el 25/12. Las direcciones están en
  el manifiesto (`stream_address`, puerto 9445) y entran al compilar el día
  L, como el hash del bloque 1.
- Las claves de las dos onion tienen su copia aparte, fuera de los VPS. Si
  se pierden, cambia la dirección y hay que sacar otra release: hay que
  cuidarlas como la identidad del nodo.
- `ensayo-apagar` no las toca: son las mismas para el ensayo y la mainnet.
- Probado contra el ensayo 4 (tabla de [GUION-DIA-L.md](GUION-DIA-L.md)).

## 10. Túneles solo postcuánticos (25/12)

Los tres túneles de Cloudflare corren cloudflared 2026.12.2 con
`tunnel run --post-quantum`:

- `zoka-mainnet-tunnel` (VPS 1, api.zoka.network): lo escribe así el paso
  `tunel`, que se niega con un cloudflared más viejo;
- `zokascan-tunnel` (VPS 1, api.zokascan.cc, el faucet y ZokaScan);
- `cloudflared` (VPS 2, la API del pool).

Cada conexión al borde registra `key_exchange=X25519MLKEM768` y
`signature_algorithm=ML-DSA-44`: el intercambio es híbrido sin caída a lo
clásico, y el borde se autentica con una firma postcuántica (beta de
Cloudflare). Al arrancar, cloudflared baja su ancla ML-DSA de
`api.cftunnel.com:443`, que tiene que estar alcanzable. Las unidades de antes
están en `/root/*.antes-pq` de cada VPS: para volver atrás, se copian encima,
`systemctl daemon-reload` y reiniciar.

Del lado de los visitantes, zoka.network, wallet, app, explorer, pool,
api.zoka.network, zokascan.cc, api.zokascan.cc, el faucet y los dos nombres
del pool de la testnet negocian X25519MLKEM768
(`openssl s_client -groups X25519MLKEM768`, OpenSSL 3.5).

**Los relays propios (25/12).** relay1 y relay2 negocian X25519MLKEM768 en
su HTTPS (443) y en el QUIC del 7842. iroh-relay 1.3.0 arma su TLS con
`ring`, que no trae ML-KEM: `scripts/vps/iroh-relay-pq.sh compilar` baja el
crate de crates.io con su hash, cambia el proveedor a aws-lc-rs con el grupo
híbrido primero (dos líneas de su `main.rs`) y compila con baja prioridad;
`instalar <binario> <sha256>` guarda el anterior como
`/usr/local/bin/iroh-relay.antes-pq-*` y reinicia. El binario es el mismo en
los dos VPS (sha256 `5b186622…a2d9f1`, compilado en el VPS 2). Los clientes
que solo traen X25519, como los relays de n0 o versiones viejas, siguen
entrando. Los nodos de Zoka ya ofrecían el grupo híbrido primero también
hacia los relays (`src/network/pq_tls.rs`). Probado con
`two_endpoints_meet_through_each_zoka_relay` en vivo. Lo que viaja por el
relay ya iba cifrado de punta a punta por el QUIC postcuántico de iroh;
esto protege además quién se conecta al relay y cuándo.

## 11. Endurecimiento de los VPS (26/12)

Hecho en los dos VPS sin cambiar qué archivos lee o escribe cada servicio.

- **Aislamiento de systemd.**
  - Un drop-in `50-endurecer.conf` en
    `/etc/systemd/system/<unidad>.service.d/`, para `zoka-seed`,
    `zoka-pool`, `zoka-mainnet-ensayo`, `zoka-mainnet`, `zoka-pool-mainnet`,
    los túneles e `iroh-relay`. El relay conserva `CAP_NET_BIND_SERVICE`,
    para el 80 y el 443.
  - Le quita al servicio el kernel, los dispositivos, las capacidades y los
    espacios de nombres. No lleva `MemoryDenyWriteExecute`, porque RandomX
    compila al vuelo.
  - El kit lo escribe con la función `endurecer`.
  - `systemd-analyze security` bajó de 8,3–9,6 a 2,9 (el relay, a 3,1).
- **cloudflared del VPS 2:** corre como el usuario `cloudflared`, no como
  root. El token queda `root:cloudflared 0640`.
- **SSH solo en el 2222.**
  - `05-puertos.conf` ya no abre el 22, y ufw ya no tiene la regla del 22.
    Ese puerto recibía unos 2.000 intentos por día en cada VPS.
  - `10-endurecer.conf`: `X11Forwarding no`, `MaxAuthTries 3`,
    `LoginGraceTime 30`.
  - El archivo anterior quedó en `/root/05-puertos.conf.antes-*`.
- **sysctl** (`90-zoka-endurecer.conf`): sin redirects ni source routing.
- **Kernel 6.8.0-155.** Los dos VPS se reiniciaron: tenían 6.8.0-147 y 52
  días arriba. `zoka-mainnet-ensayo` es `static`, así que después de un
  reinicio se enciende a mano: `systemctl start zoka-mainnet-ensayo`.
- **Comprobado desde afuera:** ninguna ruta local del nodo responde por
  api.zokascan.cc, api.zoka.network ni testnet-pool-api.zoka.network. Eso
  incluye `/peers`, `/mining/template`, `POST /blocks`, `POST /checkpoint` y
  `/admin/*`.

## 12. Lo que no está en el kit (pendiente)

- **Actualizar el binario de la mainnet después del lanzamiento.**
  - `vps-actualizar-binario.ps1` está fijo en `zoka-seed` y
    `/usr/local/bin/zoka`.
  - Hace falta que acepte `-Service zoka-mainnet -BinPath
    /usr/local/bin/zoka-mainnet`, o una copia para la mainnet.
  - Siempre primero la testnet y después la mainnet.
- **Alerta de disco.** El Worker de alertas lee `/status` y no ve el disco.
  Opciones:
  - un timer en cada VPS que avise por correo al pasar el 80 %;
  - que `/status` diga el espacio libre (sin consenso).
- **Limpiar el VPS 2:** fuentes viejas en `/root`, unos 8 GB. Y en los dos,
  `db-v2`: 0,5 GB de la cadena v2, que ya no se usa.
- **Compilar en el VPS 2 con la mainnet andando.** Un `cargo build` con
  todos los núcleos compite con dos nodos. Conviene limitarlo:

  ```text
  systemd-run --scope -p CPUWeight=20 -p MemoryMax=3G nice -n 19 cargo build -j 2 …
  ```

- **Límite de memoria para la semilla de la testnet**, para que no pase de
  lo medido: un drop-in con `MemoryMax=3G`. Se toca solo con el OK del
  usuario.
- **Relays:** relay1 y relay2 sirven a las dos redes, porque no dependen de
  la cadena. Se confirma en el ensayo 3.
