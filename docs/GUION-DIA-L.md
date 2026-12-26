# Guion del día L

Escrito el 23/12/2026, durante el ensayo 3. Junta en un solo orden lo que
está repartido en [MAINNET-GENESIS.md](MAINNET-GENESIS.md) (el génesis),
[MAINNET-VPS.md](MAINNET-VPS.md) (los servidores) y
[GUIA-DEL-DUENO-MAINNET.md](GUIA-DEL-DUENO-MAINNET.md) (lo que hace el
usuario). Los comandos con todos sus detalles están en esos documentos; acá
va el orden, quién hace cada paso y cuánto tarda, medido en el ensayo 3.

**T0** es la hora a la que se empieza a minar el bloque 1. **TA** es la hora
de apertura anunciada.

## Lo que tiene que estar listo antes

- La ceremonia hecha (24/12):
  - las tres partes públicas de la autoridad (zoka-pc, zoka-vps1 y
    zoka-vps2, 2 de 3) en `crates/zoka-light/authority/quantic-mainnet.json`;
  - las semillas en el manifiesto (ya están desde el 23/12);
  - el archivo de la tesorería (`tesoreria-mainnet.json`, en la carpeta de
    la ceremonia de la PC), ya cargado en el VPS 1 (paso `tesoreria`);
  - la dirección completa `ZQKEY…` de Desarrollo en `desarrollo.zqkey`, en
    la misma carpeta;
  - el pool del VPS 2 escrito y apagado, con la comisión a `pool.zqkey`, y
    su Stratum con TLS (`zoka-stratum-tls@mainnet`, 4445) también escrito y
    apagado desde el 25/12;
  - la clave de la PC, cifrada.
  Las palabras de las billeteras van a papel, y los respaldos cifrados y las
  contraseñas, a dos pendrives separados. En la PC no queda ninguna copia.
- El código congelado y probado contra el ensayo: binarios, MSI de ZSilent y
  APK de ZKAPriv. Se adelantó al 24/12 contra el ensayo 4 (tabla de abajo).
  En T−7 se confirma que `main` sigue en el commit congelado; si cambió algo,
  se repite la tabla. El control es

  ```text
  git fetch origin
  git diff --stat mainnet-congelado-2412 origin/main -- . ':!docs' ':!scripts/vps' ':!scripts/vps-mainnet-instalar.ps1'
  ```

  y tiene que salir vacío. Los scripts del kit de los VPS quedan afuera
  porque no entran al binario: desde el 25/12 traen el paso `onion`.
- **El ensayo apagado y limpio** (ver al final): si queda algo, choca con la
  mainnet real.
- **Las dos semillas con su onion (25/12).** El paso `onion` del kit corrió
  en los dos VPS ([MAINNET-VPS.md](MAINNET-VPS.md), punto 9), y el
  manifiesto trae las dos `stream_address` (puerto 9445). Las claves de las
  onion tienen su copia aparte. Sin esto, el Modo Tor de ZSilent y el envío
  por Tor de ZKAPriv no encuentran ninguna semilla.
- La clave SLH-DSA de las releases, creada el 25/12 con su copia aparte. En
  T−7 se prueba: `-Huella` tiene que dar `cb389e36…4ac65bc7`, la de
  `docs/release-slh-dsa.pub.pem`, y un archivo cualquiera se firma
  (`-Firmar`) y se comprueba (`-Verificar`).
- TA elegida y el anuncio aprobado. Desde el 23/12 los decido yo; TA se
  anuncia una semana antes.
- **La cuenta regresiva, el día del anuncio (T−7).** Desde el 25/12,
  zoka.network muestra la mainnet como «Coming soon · Q1 2027», y
  app.zoka.network, explorer.zoka.network y pool.zoka.network sirven una
  página estática «Coming soon». Con el anuncio:
  - en zokaweb, `MAINNET_OPENING_UNIX` de `src/components/zoka/network.ts`
    pasa a la hora de apertura (en segundos Unix), y se publica. La portada y
    la sección Mainnet muestran la cuenta regresiva;
  - las tres páginas se rearman con `node proximamente/build.mjs --abre
    <la misma hora>` y se suben a sus proyectos. La billetera y el explorador
    van con `mainnet-sitios.py publicar --salida <ruta completa de
    proximamente\dist>`, y el pool con `npx wrangler pages deploy
    <proximamente\dist\pool> --project-name zokapool-mainnet --branch main`.
  Ninguno de los dos cambios va antes del anuncio: los dos muestran la fecha.

## Cuánto tarda cada cosa (medido en la PC, 4 núcleos)

| Paso | Tiempo |
| --- | --- |
| Minar el bloque 1 a 16 bits, con la CPU libre | 6 s a 5 min (es suerte) |
| Minar el bloque 1 con XMRig compitiendo | 30 min (ensayo 3) |
| Nodo de Windows (`cargo build --release`) | 5 a 15 min sola; 23 min con otras compilaciones |
| Nodo de Linux (Debian 11 en WSL) | unos 15 min |
| Motor del teléfono, `.so` de 32 y 64 bits | medido el 23/12: ver la nota abajo |
| APK de ZKAPriv | unos 4 min |
| MSI de ZSilent con sus pruebas | 6,5 min |
| Billetera web y ZokaScan | unos 5 min |

Todo lo que se compila lleva el hash del bloque 1 adentro: el nodo, el motor
del teléfono y el WASM de la billetera web lo leen de `zoka-light`. Por eso
**nada se puede compilar antes de minar el bloque 1**, y entre T0 y TA tiene
que haber al menos **4 horas**.

## El orden

### T0 − 30 min: liberar la PC (yo)

- Pausar XMRig y la minería de ZSilent Testnet. ZSilent Testnet puede quedar
  abierta: la testnet sigue firmando con los dos VPS (2 de 3).
- Nada más compilando ni ningún ensayo corriendo.

### T0: el bloque 1 (yo)

```text
python scripts/mainnet-genesis.py --zoka target\release\zoka.exe --to ZQKEY… --opening "AAAA-MM-DD HH:MM"
```

- La apertura va en UTC y es TA.
- El script mina el bloque 1, fija el hash y la apertura, y pasa el
  manifiesto a `active`.
- Se niega si falta algo (autoridad, semillas, o la apertura ya pasó o está
  a más de 30 días).

### T0 + 10 min: compilar y probar (yo)

1. Nodo de Windows y pruebas del génesis
   ([MAINNET-GENESIS.md](MAINNET-GENESIS.md), pasos 3 y 4).
2. Nodo de Linux en el Debian 11 de WSL.
3. Motor del teléfono (`zkapriv/native/build-android.ps1`) y APK de la
   mainnet firmado con su clave: `-Pzkapriv.network=mainnet`, la API
   (`https://api.zoka.network`), el explorador (`https://explorer.zoka.network`)
   y `-Pzkapriv.checkpointGenesis=<hash del bloque 1>`
   (la build lo exige; el motor usa el que trae compilado). Nunca
   `checkpointAuthority`, que es solo de ensayo.
4. MSI de ZSilent (`-Pzsilent.network=mainnet`, con el `zoka.exe` nuevo).
5. Billetera web y ZokaScan de la mainnet, con el WASM del génesis:

   ```text
   python scripts/mainnet-sitios.py compilar --billetera <zokawallet> --explorador <zokaexplorer> ^
       --salida C:\tmp\zoka-dia-l\sitios
   ```

   Los nombres son los que eligió el usuario el 23/12 y el script los trae
   por omisión: la billetera en `https://app.zoka.network` y ZokaScan en
   `https://explorer.zoka.network`.

   Arma el WASM desde este repo, ya con el génesis, compila las dos en modo
   mainnet y revisa la CSP, el no-transform y el génesis en la billetera. El
   cambio de `src/wasm` de la billetera va en el commit del día. Se prueba
   con `E2E_NETWORK=mainnet node scripts/e2e-browser.mjs` en la billetera,
   que la sirve con `vite preview` y las cabeceras de su `dist/_headers`
   (contra el ensayo 3 pasó el 23/12 y contra el ensayo 4, el 24/12). Antes
   de zokawallet a7281d4 `vite preview` mandaba la CSP de la testnet y la
   página quedaba «Offline».

Cada binario se prueba con su suma contra el ensayo de importación del
bloque 1 en una base nueva. El MSI y el APK se instalan en la PC y en el
teléfono y se abren antes de publicar.

### T0 + 2 h: firmar y publicar (yo)

- Cada `SHA256SUMS.txt` (el del nodo y el minero, el de zsilent-core y el de
  zkapriv) se firma con las tres claves, con la ruta completa de Windows:
  1. `zoka release sign`: Ed25519 y ML-DSA-65, en `SHA256SUMS.txt.sig`.
  2. `.\scripts\release-slh-dsa.ps1 -Firmar`: SLH-DSA-SHA2-128s, en
     `SHA256SUMS.txt.slh-dsa.sig`. El script está en la rama `firma-slh-dsa`
     del nodo (worktree aparte) y entra a `main` después del génesis, porque
     el control del código congelado mira `scripts/`. Pide OpenSSL 3.5 o más
     nuevo; el de Git Bash es 3.5.6.
  3. Las tres se comprueban con OpenSSL y las claves públicas del repo, con
     los comandos de [release-verification.md](release-verification.md), y
     la híbrida también con `zoka release verify`.
- Cada release lleva `SHA256SUMS.txt`, `SHA256SUMS.txt.sig` y
  `SHA256SUMS.txt.slh-dsa.sig`.
- Commit con el hash, etiqueta y push a GitHub y GitLab. Las releases de la
  mainnet van en los mismos repos con la etiqueta `mainnet-v<versión>` (el
  nodo, zsilent-core y zkapriv): zoka.network enlaza esas páginas.
- Las releases como borrador, y después se publican aparte.

### T0 + 2 h 30: servidores (yo)

En el orden de [MAINNET-VPS.md](MAINNET-VPS.md), sección 8:

1. `preparar -Binary <zoka de Linux nuevo>` en los dos VPS.
2. `encender -Genesis genesis-block.json`: primero el VPS 1, después el VPS 2.
3. La tesorería del VPS 1 ya está instalada desde el 24/12 (paso
   `tesoreria`): se comprueba que `GET /treasury` dé las tres billeteras.
4. El túnel de api.zoka.network ya está, solo postcuántico; se comprueba
   que responda la mainnet real y que `journalctl -u zoka-mainnet-tunnel`
   muestre `key_exchange=X25519MLKEM768` y `signature_algorithm=ML-DSA-44`.
5. El pool en el VPS 2 ([POOL-SERVIDOR.md](POOL-SERVIDOR.md), decisión del
   23/12). `pool -FeeTo` ya se hizo el 24/12 con `pool.zqkey`; queda
   `pool-encender` cuando la semilla ya anda. Después:
   - la ruta `pool-api.zoka.network` → `http://127.0.0.1:9251` en el túnel
     del VPS 2 y su CNAME, y el A `stratum.pool.zoka.network` →
     13.140.206.11 sin proxy (el token de `.cloudflare-zoka.env` puede las
     dos cosas);
   - la web `pool.zoka.network`: zokapool con `VITE_NETWORK=mainnet`,
     `VITE_POOL_API=https://pool-api.zoka.network` y
     `VITE_ZOKASCAN=https://explorer.zoka.network`. El proyecto de Pages
     `zokapool-mainnet`, su CNAME y el dominio existen desde el 25/12, porque
     sirven la página «Coming soon». Queda solo `npx wrangler pages deploy
     <build de zokapool> --project-name zokapool-mainnet --branch main`;
   - comprobar con XMRig: `-o stratum.pool.zoka.network:4444`. Hasta el
     bloque 2 el pool contesta «mining paused», como las semillas;
   - el Stratum con TLS ([POOL-SERVIDOR.md](POOL-SERVIDOR.md), punto 7),
     con el pool ya encendido. En el VPS 2:

     ```text
     systemctl enable --now zoka-stratum-tls@mainnet
     ufw allow 4445/tcp comment 'zoka pool mainnet stratum tls'
     ```

     Y comprobarlo con XMRig: `-o stratum.pool.zoka.network:4445 --tls
     --tls-fingerprint 659f7a252a3b3fcccd0d409887ff081d4c7c020c5737fc5124d10a80630bd992`.
     `journalctl -u zoka-stratum-tls@mainnet` muestra la conexión con su
     grupo (X25519 con XMRig 6.25.0). La web de la mainnet ya trae el 4445
     y esa huella en /connect (zokapool desde `ff48b4a`).

### T0 + 3 h: la tercera autoridad en la PC (yo)

La clave de la PC salió de la ceremonia cifrada con contraseña. ZSilent
Mainnet la abre una vez con esa contraseña y la pasa a la protección de la
cuenta de Windows (`--authority-protection windows-user`). Desde ahí no la
pide más. Probado el 24/12 en el ensayo 4 con una clave descartable, cifrada
igual: la primera vez convirtió los dos archivos
(`zoka-authority-windows-user-v1`) y firmó el checkpoint 18. Reabierta sin
la contraseña, firmó el 22 y el 24.

1. Copiar los dos archivos cifrados de la clave de la PC a una carpeta nueva
   solo para ZSilent. La conversión reescribe los archivos de esa carpeta, y
   después solo se abren con esta cuenta de Windows. Los respaldos siguen
   cifrados con contraseña.
2. Decirle a ZSilent dónde está:

   ```text
   setx ZSILENT_CHECKPOINT_AUTHORITY_DIR <carpeta nueva>
   ```

3. Instalar el MSI nuevo y abrirlo **la primera vez** desde un `.cmd` que
   ponga la contraseña solo en su entorno, sin `setx`:

   ```text
   set /p ZOKA_AUTHORITY_PASSWORD=<archivo de la contraseña, en el pendrive>
   start "" "%LOCALAPPDATA%\ZSilent\ZSilent.exe"
   ```

4. Comprobar que en la carpeta los dos archivos dicen
   `zoka-authority-windows-user-v1`, y que en `GET /checkpoint` aparece la
   firma de la PC. Cerrar ZSilent y abrirlo de nuevo de la forma normal
   (`explorer.exe`), ya sin la contraseña.

En el panel del nodo tiene que decir que esta PC firma los checkpoints. Con
la autoridad, el modo Tor queda bloqueado. Si ZSilent queda abierto con otra
instancia que se está cerrando, la nueva no arranca: hay que esperar a que no
quede ningún `ZSilent.exe`.

La primera vez que corre un `zoka.exe` nuevo, Windows puede abrir la
«Alerta de seguridad de Windows» del firewall. La decide el usuario, y no hace
falta permitir nada: el nodo sale por los relays. En el ensayo 3 esa ventana
quedó abierta sin responder y se comía los clics en esa zona de la pantalla:
si un botón «no responde», hay que buscarla antes de pensar en un error de la
app.

### T0 + 3 h 15: sitios y avisos (yo)

- La billetera web en `app.zoka.network` y ZokaScan en
  `explorer.zoka.network` (elegidos el 23/12). Primero el plan y después
  `--hacer`:

  ```text
  python scripts/mainnet-sitios.py publicar --salida C:\tmp\zoka-dia-l\sitios
  ```

  Sin `--dominio-…`, ata cada sitio al nombre con que se compiló. Sin `www.`:
  el certificado gratis de Cloudflare cubre `*.zoka.network`, pero no
  `www.explorer.zoka.network`.

  Con `CLOUDFLARE_API_TOKEN` (el de `.cloudflare-zoka.env`, que maneja el DNS
  de zoka.network) y `CLOUDFLARE_ACCOUNT_ID` en el entorno, y `wrangler login`
  hecho con la cuenta de Zoka (el único acceso con permiso de Pages). Los
  proyectos `zokawallet-mainnet` y `zokascan-mainnet`, sus CNAME y los
  dominios existen desde el 25/12, porque sirven las páginas «Coming soon».
  Por eso el plan muestra solo «subir» y «esperar», y no hay espera por
  dominio nuevo. `--salida` va con la ruta completa: con una relativa,
  wrangler corre adentro de la carpeta y no la encuentra (pasó el 25/12).
- La testnet no cambia de nombres (zokascan.cc y wallet.zoka.network), así
  que no hace falta `--mudar` y nada de la testnet deja de responder. Los dos
  nombres nuevos están en zoka.network, cuyo DNS maneja el token: el script
  crea los CNAME solo. `--mudar` queda para mover un dominio que ya esté en
  otro proyecto (cerca de 1 minuto sin responder, error 522).
- La mainnet en `NETWORKS` de las alertas por correo: en
  `tools/alerts-worker/wrangler.toml` se suma
  `{"name":"Zoka Quantic Mainnet","api":"https://api.zoka.network","explorer":"https://explorer.zoka.network"}`
  y se despliega con `npx wrangler deploy` en la cuenta de Zoka (la que
  publica zoka.network). La primera revisión llega a los 10 min y no tiene que
  mandar correo.
- zoka.network: desde el 25/12, `main` de zokaweb ya tiene la sección de la
  mainnet, los papers 3.0, el interruptor `MAINNET_LIVE` y la cuenta
  regresiva (la rama `dia-l-sitio` quedó adentro). En
  `src/components/zoka/links.ts` se llenan `MAINNET_NODE_VERSION`,
  `MAINNET_ZSILENT_VERSION` y `MAINNET_ZKAPRIV_VERSION`, y en `network.ts`
  `MAINNET_LIVE = true`. Una prueba no deja prenderlo con una versión vacía.
  Con eso el menú Ecosystem pasa a tres columnas (Mainnet, Testnet y Build),
  la portada dice «Quantic Mainnet live» y abre explorer.zoka.network, y las
  tarjetas «At launch» de la sección abren las releases y los sitios. Se
  publica solo cuando `api`, `app`, `explorer` y `pool.zoka.network`
  responden.
- El anuncio en Discord, a la hora que diga el usuario.

### TA − 30 min

Los nodos dejan de responder «mining paused» y arman el bloque 2 fechado en
TA. XMRig y ZSilent ya pueden minar.

### TA: la red abre

- El bloque 2 sale fechado justo en TA (así salió en el ensayo 3).
- Desde ahí, la dificultad cuenta desde el bloque 2.

### TA + 1 h: controles (yo)

- Bloques cada unos 120 s.
- `GET /checkpoint` con 2 de 3, un par de bloques debajo de la punta.
- Pares externos en `GET /peers`.
- `estado` de los dos VPS con `ONION=`, y un nodo en Modo Tor (`serve --tor`
  con el `tor.exe` de `third_party/tor`, sin `--seeds`) que baja la cadena
  solo por las onion.
- ZokaScan al día; un primer pago entre billeteras.
- Las alertas en silencio.

### Desde TA: el reparto del premine (yo)

Desarrollo se restaura en ZSilent Mainnet de la PC con su frase (la copia de
D:, nunca en pantalla). Desde ahí, tres pagos, de a uno, esperando que se
confirme cada uno (el vuelto paga el siguiente):

- 1.500.000 a Liquidez;
- 1.000.000 a Comunidad;
- 500.000 a Operaciones.

El destino se pega como clave de pago completa (`ZQKEY…`, la del archivo de la
tesorería), no como dirección corta: la corta se resuelve en el directorio y
las billeteras creadas sin conexión no están publicadas. En el ensayo 4 el
primer pago a la corta falló con «neither this node nor its peers know that
short address» hasta publicarlas.

Mientras un pago no se mina, el saldo dice «In a payment not yet mined» y lo
gastable puede marcar 0: es el vuelto en camino, no una pérdida.

### TA + 24 h

- La dificultad estable.
- La página Tesorería con los tres movimientos y el circulante.

## Ensayo 4 (24/12, con T1)

Binario de la rama t1-gastos-a-la-vista (prueba v5 y clave de nullifiers),
bloque 1 581a7f48…, apertura 1798084800, carpeta `C:\tmp\zoka-ensayo4`.

- El reparto del premine, de a uno: bloques 2, 3 y 4.
- Un gasto no declarado a propósito (Comunidad, 7 ZOKA, `send --undeclared`,
  que solo existe antes del génesis): `/treasury` lo da con `declared:false`
  y montos exactos, y ZokaScan lo marca «Undeclared».
- ZSilent Mainnet 5.5.1, ZKAPriv Mainnet (motor armv7 con T1) y la billetera
  web restauran o reciben, envían con prueba v5 y se ven entre ellas.
- El kit de exchanges: depósito con código 42 finalizado por checkpoint y
  retiro idempotente por `request_id`.

## Pruebas contra el ensayo (se repiten si cambia el código congelado)

La primera vuelta, el 23/12 con la 5.5.1 publicada y el ensayo 3. La segunda,
el 24/12 con el código congelado (nodo `main` b42af67c, ya con las claves de la
ceremonia) contra el ensayo 4: era lo de T−7, adelantado. En T−7 se confirma
que `main` no cambió; si cambió, se repite la tabla antes de apagar el ensayo.

| Qué | Cómo | 23/12 (ensayo 3) | 24/12 (código congelado, ensayo 4) |
| --- | --- | --- | --- |
| Nodo de Windows desde cero | `serve --network mainnet --pre-genesis yes --seeds manifiesto.json` con la autoridad y la apertura del ensayo, base e identidad nuevas, API y `--bind` en 127.0.0.1 (sin la alerta del firewall) | baja el bloque 1 de las semillas, llega a la altura de la red en menos de 45 s y acepta el checkpoint; 10 de 10 hashes iguales a los de api.zoka.network | 15 de 15 hashes iguales, la altura de la red y el checkpoint al día |
| Nodo de Linux desde cero | lo mismo en el Debian de WSL (`wsl --exec bash <script>`: sin `--exec`, wsl pasa el comando por otro shell y las variables llegan vacías; desde Git Bash, con `MSYS_NO_PATHCONV=1`) | 8 de 8 hashes iguales | 12 de 12 hashes iguales y el checkpoint al día |
| Minero CLI de Windows y de Linux | `build-cli-miner.ps1 -Network mainnet` y `build-cli-miner-linux.sh … mainnet`; una billetera con su `zoka` y `zoka-miner address` | arman, las sumas dan y la dirección es una `ZQ…` de 63 | lo mismo: 16 de 16 sumas en el de Windows y una `ZQ…` de 63 en los dos |
| Servidor RPC de los exchanges | `quantic-pq-wallet-rpc --network mainnet` contra ese nodo | `get_info` dice `zoka-quantic-mainnet` y 5.5.1, sincronizado; `validate_address`, `make_integrated_address` y `get_balance` responden | lo mismo, con la altura y el checkpoint de la red; `validate_address` da válidas la corta y la de depósito (código 42) |
| Billetera web y ZokaScan | `scripts/mainnet-sitios.py compilar --ensayo-genesis … --ensayo-autoridad …` y la prueba del navegador con `E2E_NETWORK=mainnet` | pasa entera; la tesorería se ve con su circulante | pasa entera, solo contacta a api.zoka.network y ningún pedido lleva las palabras; «Check it yourself» de Comunidad en `/treasury` da la entrada, la salida y el gasto no declarado |
| ZSilent Mainnet (MSI) | `gradlew packageMsi -Pzsilent.network=mainnet` con el `zoka.exe` congelado; instalar, abrir contra el ensayo y recorrer las pantallas | — | el `zoka.exe` de adentro es el congelado; nodo a la altura de la red, checkpoint, saldo y envíos. Se arreglaron cuatro cosas de pantalla (ZSilent `mainnet-apps-550`): el candado decía TESTNET, las pistas del minero eran las de la testnet, el panel de emisión no aparecía y sus cifras se cortaban con «…» |
| ZKAPriv Mainnet (APK) | motor armeabi-v7a desde el código congelado y el APK de ensayo (`com.zoka.zkapriv.mainnet.benchmark`) en el teléfono de 32 bits | — | abre con sus datos, «MAINNET» y ningún texto de la testnet; lee 27 de 27 bloques de api.zoka.network, «Verified through block 24»; un envío con prueba v5 hecha en el teléfono (6,2 s) entra en el bloque 28 y el checkpoint lo sigue. Una dirección corta que nunca se publicó en el directorio da «Could not resolve the recipient»: es lo esperado. **25/12, con la rama `google-play` de zkapriv (AGP 8.5.1, Gradle 8.7, alineada a 16 KB):** abre con sus datos y el PIN, «MAINNET» y ningún texto de la testnet; lee 39 de 39 bloques, «Verified through block 36»; el lector de QR abre la cámara (CameraX 1.4.2, ML Kit 17.3.0) y la app no se cierra; un envío de 1,5 ZOKA con prueba v5 hecha en el teléfono (6,2 s) entra en el bloque 42, el checkpoint lo sigue y Activity lo muestra como «Sent» |
| Modo Tor de la mainnet (nodo y ZKAPriv) | 25/12, con las onion de las dos semillas (paso `onion`) y el manifiesto con sus `stream_address`, sin cambiar código: el `zoka.exe` de ensayo con `serve --tor` por un `tor.exe` propio y una copia del manifiesto de ensayo con las onion; el motor armeabi-v7a rearmado desde la rama `tor-mainnet` (código igual al congelado, 52 min) en `com.zoka.zkapriv.mainnet.benchmark`, con el interruptor «Tor mode» | — | **25/12:** el nodo en Modo Tor bajó los 46 bloques del ensayo en 61 s solo por las onion (1 par saliente, sin UDP), y un pago de 2 ZOKA mandado por él entró en el bloque 47 con su memo. ZKAPriv con Tor: «Reads from: onion seed (Tor)», 48 de 48 bloques y el checkpoint seguido; un envío de 3 ZOKA con la prueba hecha en el teléfono salió por Tor en 45 s y entró en el bloque 69, con su memo, y el checkpoint lo siguió. Las tres onion (las dos de la mainnet y la de la testnet) responden por Tor |
| Pool de la mainnet y pool.zoka.network | el nodo con `--pool --pool-fee 1` del binario congelado contra el ensayo, con la línea del servicio `zoka-pool-mainnet` (puertos de la PC en 127.0.0.1), dos XMRig, uno con una `ZQ…` corta y otro con una `ZQKEY…`; la web de zokapool con `VITE_NETWORK=mainnet` | — | entran los dos inicios de sesión; el pool encontró 7 bloques (32 a 38) y la red los aceptó (el checkpoint los siguió); cada coinbase paga 0,12 ZOKA de comisión (1 %) y 5,94 a cada minero. La compilación de producción (`VITE_POOL_API=https://pool-api.zoka.network`, `VITE_ZOKASCAN=https://explorer.zoka.network`) deja la CSP solo para pool-api; servida contra el pool de ensayo, el panel, los bloques y la página del minero muestran los datos de la red |

El APK de la mainnet y el AAB de Google Play (`app-play.aab`, `versionCode` 29)
del día L se arman desde el `main` de zkapriv (`0859e5f`, que ya trae la rama
`google-play`), con el motor congelado de los dos ABI copiado a
`native/jniLibs/` y el hash del bloque 1. Los pasos están en
`play/PRUEBA-CERRADA.md` («El día L») de zkapriv.

`build-cli-miner.ps1` suma su línea al `SHA256SUMS.txt` de
`target\cli-miner\<versión>`: en un ensayo, guardar antes una copia de ese
archivo y devolverla después.

## Apagar el ensayo (antes del día L)

El servicio `zoka-mainnet-ensayo` de los VPS es uno solo: hoy corre el
ensayo 4.

- En los VPS: `-Paso ensayo-apagar` en los dos. La carpeta de la base
  (`/var/lib/zoka-mainnet-ensayo`) la borra el usuario a mano.
- En la PC:
  - cerrar el nodo y el XMRig del ensayo;
  - desinstalar ZSilent Mainnet de ensayo. Comparte el código de
    actualización con la real: si queda instalada con la misma versión, el
    MSI del día L no la reemplaza;
  - borrar `C:\tmp\zoka-ensayo3`, `C:\tmp\zoka-ensayo4` y
    `C:\tmp\zoka-congelado` (billeteras y claves descartables).
- En el teléfono: desinstalar la app de ensayo
  (`com.zoka.zkapriv.mainnet.benchmark`). Nunca las otras.
- El CNAME api.zoka.network queda: el día L sirve la mainnet real.
