# Minero CLI de Zoka Quantic Mainnet

Miná la **Zoka Quantic Mainnet** desde una terminal, sin la wallet de
escritorio. Este paquete es el nodo de Zoka (`zoka`, el mismo que ZSilent usa
por dentro) con unos scripts que crean una wallet, bajan XMRig, arrancan el
nodo para minar con XMRig y muestran tu saldo.

> **¿Preferís una aplicación?** Usá **ZSilent**, la wallet oficial de
> escritorio para Windows: el mismo nodo y la misma red, con botones en vez de
> comandos.

- **Monedas reales.** La moneda de la mainnet es **ZOKA**. Tus 24 palabras son
  tu wallet: quien las tenga puede gastarla, y nadie te las puede devolver.
- **Privada y postcuántica.** Las recompensas y los pagos son notas blindadas,
  con pruebas STARK y cifrado X-Wing: la cadena no muestra qué dirección las
  recibe.
- **Sin puertos abiertos.** El nodo llega a los demás por QUIC, con los relays
  de Zoka y los de n0. No hay que tocar el router ni instalar Tor.

## Qué trae

| Archivo | Para qué |
| --- | --- |
| `zoka` / `zoka.exe` | El nodo y la wallet de Zoka Quantic (la versión del nombre del paquete) |
| `zoka-miner.ps1` / `zoka-miner.sh` | Un script para cada paso de abajo |
| `*.cmd` (Windows) | Accesos de doble clic a ese script, numerados en orden: `1-create-wallet`, `2-get-xmrig`, `3-start-mining` |
| `network` | Dice `mainnet`: de ahí sacan los scripts la red, la carpeta de datos y los puertos. No lo cambies |
| `SHA256SUMS.txt` | Los hashes de todos los archivos del paquete |

**XMRig no viene incluido:** los antivirus marcan a los mineros de CPU, así que
un paquete que lo trajera adentro quedaría bloqueado. El paso 3 te baja el
oficial. Todo lo que escribe el minero (la cadena, la identidad del nodo, las
wallets, XMRig) queda en esta carpeta.

## Requisitos

- Un procesador de 64 bits y **4 GB de RAM o más**: XMRig usa unos 2,5 GB.
- **Windows 10 u 11** (x64), o **Linux x86-64** con glibc 2.31 o más nueva
  (Ubuntu 20.04 o Debian 11 en adelante).
- Conexión a internet. No hay que abrir nada en el router.

## 1. Verificá la descarga

Compará el SHA-256 del archivo con el del `SHA256SUMS.txt` del release:

```powershell
# Windows (PowerShell)
Get-FileHash .\zoka-cli-miner-mainnet-<versión>-windows-x64.zip -Algorithm SHA256
```

```bash
# Linux
sha256sum zoka-cli-miner-mainnet-<versión>-linux-x64.tar.gz
```

Si no coinciden, no lo ejecutes: bajalo de nuevo del release oficial. El
`SHA256SUMS.txt` está firmado con la clave de releases de Zoka; cómo controlar
la firma (en inglés):
[docs/release-verification.md](https://github.com/zoka-network/zokanetwork/blob/main/docs/release-verification.md).

## 2. Creá tu wallet

- **Windows:** descomprimí el paquete donde quieras (por ejemplo, en Documentos)
  y hacé doble clic en **`1-create-wallet.cmd`**.
- **Linux:** `tar xzf zoka-cli-miner-mainnet-<versión>-linux-x64.tar.gz`, entrá
  a la carpeta con `cd` y ejecutá `./zoka-miner.sh create-wallet`.

Elegí una contraseña (8 caracteres como mínimo). Después vas a ver **24
palabras**: **anotalas en papel y guardalas bien.** Son la única forma de
recuperar la wallet, se muestran una sola vez, y quien las tenga puede gastar
tus monedas. No las guardes en una foto, un correo ni una nota en la nube.

También te aparece tu **dirección** (63 caracteres, empieza con `ZQ`). Es la
que compartís para que te paguen.

¿Ya tenés una wallet de la mainnet, por ejemplo de ZSilent? Usá
**`restore-wallet.cmd`** o `./zoka-miner.sh restore-wallet` con tus 24 palabras.

## 3. Bajá XMRig

El nodo no mina solo: mina [XMRig](https://xmrig.com), el minero de RandomX
(`rx/0`, el algoritmo de Monero), a través del servidor Stratum del nodo. Cada
bloque que encuentra paga entero a tu wallet: es minería individual a través de
tu nodo, no un pool compartido.

- **Windows:** doble clic en **`2-get-xmrig.cmd`**.
- **Linux:** `./zoka-miner.sh get-xmrig`

Baja **XMRig 6.25.0**, la versión con la que se prueba Zoka, de sus
[releases oficiales](https://github.com/xmrig/xmrig/releases/tag/v6.25.0),
controla el SHA-256 oficial y lo descomprime al lado de los scripts, en
`xmrig-6.25.0`. Si el hash no coincide, borra la descarga y no descomprime nada.
La descarga verificada queda en esa carpeta, así `xmrig.exe` se puede volver a
sacar sin bajarlo de nuevo.

| Archivo | SHA-256 oficial |
| --- | --- |
| `xmrig-6.25.0-windows-gcc-x64.zip` | `3d4b59dafc50900414aa93cdba7cd7f929137ee58e3e8285f7db1c05d1ac327c` |
| `xmrig-6.25.0-linux-static-x64.tar.gz` | `4732cee4ffad920392fa35e432b77294f2cdf69fbb73491a7dff8b649336f888` |

Para hacerlo a mano, bajá ese archivo de la misma página, controlá su hash y
descomprimilo dentro de la carpeta de este paquete: la carpeta `xmrig-6.25.0`
que trae sirve tal cual. Para usar un XMRig que ya tenés:
`zoka-miner.ps1 mine -Xmrig C:\ruta\xmrig.exe` o
`./zoka-miner.sh mine --xmrig /ruta/xmrig`.

### Si el antivirus lo borra (Windows)

Windows Defender marca a los mineros de CPU, XMRig incluido, como troyanos
(`Trojan:Win64/HashvaultMiner`): los borra, o los frena apenas arrancan. Cuando
pasa, `2-get-xmrig.cmd` y `3-start-mining.cmd` te muestran qué detectó Defender,
abren **Seguridad de Windows** en el **Historial de protección** y te esperan:

1. Abrí la entrada de XMRig (Windows puede pedirte permiso de administrador
   para mostrarla) y fijate que el archivo esté en la carpeta de este paquete.
2. Elegí **Acciones** → **Permitir en el dispositivo** (o **Permitir**). Si solo
   ofrece **Restaurar**, restauralo y después elegí **Permitir en el
   dispositivo** en la entrada nueva que aparece.

El script sigue solo apenas lo permitís. Vuelve a sacar `xmrig.exe` de la
descarga verificada que guarda en `xmrig-6.25.0`, y la minería sigue. Nada de
este paquete cambia tu antivirus: permitirlo es decisión tuya, y vale para esa
detección en toda la computadora.

Para deshacerlo: **Protección antivirus y contra amenazas** → **Amenazas
permitidas** → **No permitir**. Los otros antivirus tienen la misma opción, una
excepción para ese archivo: con ellos, el script te muestra estos pasos y lo
volvés a ejecutar. Del zip de Windows, `2-get-xmrig.cmd` saca solo `xmrig.exe`:
el driver `WinRing0x64.sys` que viene con él también queda bloqueado, y XMRig
mina sin él.

## 4. Miná

- **Windows:** doble clic en **`3-start-mining.cmd`**.
- **Linux:** `./zoka-miner.sh mine`

El script arranca el nodo, que se conecta a la red y baja la cadena mostrando
cuánto falta (`Downloading the chain: block … of …`; la primera vez tarda un
rato). Publica tu dirección, así cualquiera puede pagarte con ella, y arranca
XMRig apenas el nodo está al día con la red: minar sobre una punta vieja sería
trabajo tirado. XMRig usa todos los hilos del procesador menos uno. Para
cambiarlo: `zoka-miner.ps1 mine -Threads 2` (Windows) o
`./zoka-miner.sh mine --threads 2` (Linux). **Ctrl+C** detiene los dos.

El script vigila lo que arrancó: si XMRig se cierra, lo vuelve a abrir a los 10
segundos, y si el nodo se detiene, levanta los dos a los 15 segundos. Solo
Ctrl+C (o cerrar la ventana) detiene la minería.

Si el script no encuentra XMRig, deja el nodo esperando y te muestra el comando
para arrancarlo vos en otra ventana:

```text
xmrig -o 127.0.0.1:3334 -u miner -p x -a rx/0
```

Cada bloque paga **12 ZOKA** a tu wallet. Se pueden gastar después de **60
bloques**, unas dos horas al ritmo previsto de un bloque cada dos minutos.

### Varias computadoras

El Stratum escucha solo en esta computadora. Para minar con otras
computadoras para la misma wallet, poné xmrig-proxy delante del nodo: los
equipos se conectan al proxy, y el proxy mantiene una sola conexión con el
nodo. Guía (en inglés):
[docs/XMRIG-PROXY.md](https://github.com/zoka-network/zokanetwork/blob/main/docs/XMRIG-PROXY.md).

## 5. Mirá tu saldo

Con el minero andando, abrí otra ventana y ejecutá **`check-balance.cmd`**
(Windows) o `./zoka-miner.sh balance` (Linux). Te pide la contraseña de la
wallet. Con el nodo apagado, te muestra el saldo de la última vez que anduvo.

Otros comandos: **`show-address.cmd`** / `./zoka-miner.sh address` muestra tu
dirección, y **`status.cmd`** / `./zoka-miner.sh status` muestra la altura, los
pares y los mineros conectados.

## 6. Tu saldo desde cualquier lado: la clave de vista

**`show-view-key.cmd`** (Windows) o `./zoka-miner.sh view-key` (Linux) muestra la
**clave de vista** de tu wallet (`zqview2…`). Pegala en la página **My wallet**
del explorador de la mainnet (https://explorer.zoka.network/wallet): el explorador baja
las salidas cifradas de la cadena y las abre adentro de tu navegador, así que te
muestra el saldo y cada pago sin que la clave salga de la página.

- **No puede gastar**: para gastar hacen falta tus 24 palabras. Una wallet de
  Zoka Quantic no tiene una clave de gasto aparte.
- Quien la tenga ve todos los pagos de la wallet, los de antes y los que vengan.
  Compartila solo como compartirías un resumen del banco: no se puede revocar.
  Si se filtra, pasá tus monedas a una wallet nueva.

## Modo Tor (opcional)

Normalmente el nodo se conecta a sus pares directo o por los relays (de Zoka y
de n0), y ellos ven tu IP (tus pagos son privados igual). Con el **Modo Tor**,
el nodo llega a la red solo por Tor, a las semillas .onion de la red: los pares
y los relays dejan de ver tu IP, y tu proveedor de internet no ve que usás Zoka.
Sincroniza más lento, y un bloque que minás tarda unos segundos más en llegar a
la red.

1. Tené Tor corriendo: Tor Browser abierto (su puerto es `127.0.0.1:9150`) o
   el servicio de Tor (`127.0.0.1:9050` en Linux).
2. Miná con ese puerto: `zoka-miner.ps1 mine -Tor 127.0.0.1:9150` (Windows) o
   `./zoka-miner.sh mine --tor 127.0.0.1:9050` (Linux).

Si Tor no está corriendo, el nodo no arranca: nunca se conecta directo en su
lugar.

## Que mine al prender la computadora

Para que la minería vuelva sola después de un reinicio:

- **Windows:** doble clic en **`start-with-windows.cmd`**. Agrega un acceso
  directo a tu carpeta Inicio que abre la minería minimizada cada vez que
  iniciás sesión, sin pedir contraseña. **`dont-start-with-windows.cmd`** lo
  saca.
- **Linux:** `./zoka-miner.sh autostart` instala un servicio de usuario de
  systemd que arranca con el sistema y se reinicia si se detiene.
  `./zoka-miner.sh autostart --off` lo saca, y
  `journalctl --user -u zoka-mainnet-miner-miner.service -f` muestra lo que
  hace. En un servidor donde nadie inicia sesión, corré una vez
  `sudo loginctl enable-linger $USER` para que funcione desde el arranque.

Los dos guardan las opciones que les pases (`-Threads 2`, `--threads 2`,
`-Tor …`). Tienen nombres propios, así que el kit de la testnet también puede
arrancar con la computadora.

## Ayudá a la red: dejá un nodo prendido

Cada nodo que queda prendido todo el día hace más firme la red, y un nodo que
nunca se apaga puede ser una **semilla**: uno de los nodos que vienen dentro de
Zoka para que los nodos nuevos encuentren la red.

- Dejá corriendo **`3-start-mining.cmd`** / `./zoka-miner.sh mine`. Sin XMRig
  el nodo igual corre y sirve la cadena; con XMRig, además mina.
- Para ofrecerlo como semilla, ejecutá **`show-node-id.cmd`** /
  `./zoka-miner.sh node-id` y mandale los dos identificadores al equipo de Zoka
  por Discord. Son públicos: nunca dan acceso a tu wallet ni a tu nodo. El
  equipo los agrega al documento de la red en la próxima versión.
- La IP de una semilla la ven los nodos que se conectan a ella, como la de
  cualquier nodo. Conservá la carpeta `node`: los identificadores viven ahí, y
  una carpeta nueva es una identidad nueva.

## Tus datos y tus copias de seguridad

- Todo está en **`data\quantic-mainnet`**, al lado de los scripts:
  - `node`: la cadena y la identidad del nodo;
  - `wallets`: tus wallets, cifradas con su contraseña;
  - `wallet-mirror`: la copia de la cadena que leen las wallets.
- **No copies la carpeta `node` a otra computadora.** Dos nodos con la misma
  identidad se pisan en la red. Cada instalación crea la suya.
- Tus **24 palabras** son la copia de seguridad. Con ellas podés restaurar la
  wallet en este paquete o en ZSilent, en cualquier computadora.
- También se puede hacer una copia cifrada en un archivo:
  `zoka quantic-pq-wallet backup --network mainnet --dir data\quantic-mainnet --name miner --out <archivo>`

## Puertos

| Puerto | Para qué |
| --- | --- |
| `127.0.0.1:9280` | La API local del nodo (la usan los scripts) |
| `127.0.0.1:3334` | El Stratum para XMRig (`-StratumPort` / `--stratum-port` lo cambia) |

Los dos escuchan solo en esta computadora. Hacia afuera el nodo usa QUIC (UDP)
y los relays de Zoka y de n0, sin puertos abiertos.

La API no choca con la de ZSilent (9240) ni con la del kit de la testnet
(9180). El Stratum sí usa el mismo puerto que el de ZSilent en la mainnet: si
tenés ese encendido, el script toma el siguiente puerto libre y te avisa, o
elegí uno con `zoka-miner.ps1 mine -StratumPort 3335` o
`./zoka-miner.sh mine --stratum-port 3335`. De todas formas, no mines con los
dos a la vez: se reparten la misma CPU.

## Si algo no anda

- **"A node is already running":** otra ventana tiene el minero andando. Cerrala
  primero.
- **"The node stopped" o el nodo no arranca:** el detalle está en
  `data\quantic-mainnet\node-errors.log`.
- **XMRig no conecta:** mirá que el puerto del Stratum no lo esté usando otro
  programa (por ejemplo ZSilent) y que el nodo siga andando (`status`).
- **XMRig se cierra apenas arranca:** suele ser el antivirus. Si fue Windows
  Defender, el script te lo dice y espera a que lo permitas (paso 3); si no, te
  muestra con qué código salió XMRig.
- **Windows advierte sobre el programa:** los binarios no llevan una firma de
  código de Windows. Verificá el SHA-256 y la firma del release (paso 1): si
  coinciden, el archivo es el oficial.

## Usar los comandos a mano

Los scripts solo llaman a `zoka`. Para usarlo a mano, pasá
`--network mainnet --dir data/quantic-mainnet`. Por ejemplo, para enviar, con el
nodo andando:

```text
zoka quantic-pq-wallet send --network mainnet --dir data/quantic-mainnet --name miner --to <dirección> --amount 5 --password-env ZOKA_CLI_PASSWORD --peer data/quantic-mainnet/node/peer.json --api http://127.0.0.1:9280
```

`zoka quantic-pq-wallet help` lista los comandos de la wallet, y
`zoka quantic-pq-node help`, los del nodo. La contraseña siempre va por una
variable de entorno (`--password-env`), nunca como argumento.
