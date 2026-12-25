# Génesis de la mainnet: el manual

Escrito el 8/12/2026, con la mainnet ya en el código (rama `mainnet-red`).
Cubre las etapas 4 y 7 de [HOJA-MAINNET.md](HOJA-MAINNET.md) y lo que se
necesita para el ensayo de la etapa 2. Los parámetros congelados están en
[MAINNET-PROTOCOLO.md](MAINNET-PROTOCOLO.md).

**La idea:** el binario ya conoce la mainnet, pero como «antes del génesis»:
ningún nodo la sirve salvo un ensayo (`--pre-genesis yes`). El día del
lanzamiento se mina el bloque 1, se fija su hash, se compila y se publica.
Después la red no se reinicia nunca: todo cambio es por altura.

Las claves privadas y las frases **nunca** van al repositorio ni a un documento.
En el repositorio van solo sus partes públicas.

## Comandos que ya existen

| Para qué | Comando |
| --- | --- |
| Una clave de la autoridad (las dos mitades) | `zoka quantic-pq-node authority-keygen --authority CARPETA_NUEVA --network mainnet --label seed1` |
| El archivo de autoridad con las entradas de la ceremonia | `python scripts/mainnet-ceremonia.py autoridad pc.json vps1.json vps2.json` (muestra lo que pondría; con `--escribir` llena `crates/zoka-light/authority/quantic-mainnet.json`, que tiene que estar vacío). Rechaza etiquetas de ensayo, claves repetidas y largos que el nodo no acepta |
| El archivo de la tesorería | `python scripts/mainnet-ceremonia.py tesoreria --desarrollo zqview2… --liquidez zqview2… --comunidad zqview2… --out tesoreria-mainnet.json` (rechaza claves de entradas y repetidas; no pisa un archivo) |
| La identidad P2P de una semilla | `zoka quantic-pq-node identity --identity ARCHIVO --network mainnet` (imprime el `endpoint_id` y el `ml_dsa_key_id`) |
| La billetera fría del premine | `zoka quantic-pq-wallet new --network mainnet --dir CARPETA --name premine --json` (muestra la frase una sola vez; `address` es la dirección completa `ZQKEY…` que pide el génesis, y `short_address` la `ZQ…` de 63 caracteres que se comparte) |
| El bloque 1 | `zoka quantic-pq genesis --db CARPETA_NUEVA --network mainnet --to ZQKEY… --out genesis-block.json` |
| Fijar el génesis en el código | `python scripts/mainnet-genesis.py --zoka target/release/zoka.exe --to ZQKEY… --opening "AAAA-MM-DD HH:MM"` (mina el bloque 1, fija el hash y la hora de apertura en UTC, y pasa el manifiesto a `active`) |
| La apertura en un ensayo | `ZOKA_MAINNET_OPENING=<segundos Unix>` en el entorno de cada nodo. Como las variables de la autoridad, solo cuenta mientras el binario no fije el génesis |
| Un nodo de ensayo | `zoka quantic-pq-node serve --network mainnet --pre-genesis yes --seeds none …` |
| ZSilent Mainnet en un ensayo (después de la 5.2.0) | abrirla con `ZOKA_PRE_GENESIS=yes` en el entorno: su nodo la hereda. Solo cuenta mientras el binario no fije el génesis; en otra cadena se ignora |
| Un checkpoint firmado a mano en un ensayo | `zoka quantic-pq-node checkpoint-sign … --genesis <hash del bloque 1 del ensayo>`. Los checkpoints de la mainnet firman el génesis; `--genesis` solo se acepta antes de que el binario lo fije |
| El génesis de un ensayo para una billetera liviana | `ZOKA_CHECKPOINT_GENESIS=<hash del bloque 1 del ensayo>` (motor del teléfono y verificadores del nodo que no tienen la cadena). La web lo pasa a `confirmCheckpointOnGenesis`. Solo cuenta antes del génesis |

## Antes del día L

### 1. Ceremonia de claves (etapa 4, decisiones D4 y D5)

En cada máquina de la autoridad (por ejemplo, la PC y los dos servidores de la
mainnet):

```text
zoka quantic-pq-node authority-keygen --authority <carpeta> --network mainnet --label <nombre>
```

- El comando crea las dos mitades en una carpeta nueva y no sobrescribe nada.
  Imprime solo la entrada pública (`label`, `ed25519`, `mldsa65`).
- Se cifra la carpeta (`authority-encrypt`) y se respalda sin conexión, como
  en la testnet. El respaldo no va solo al disco D:.
  - **En la PC (Windows):** `authority-backup`. Solo acepta una clave que ya
    está en el archivo de autoridad. Antes del génesis, eso se logra con
    `ZOKA_CHECKPOINT_AUTHORITY_FILE` apuntando al archivo con las tres
    entradas, como en el ensayo del 10/12.
  - **En los servidores (Linux):** se copian los dos archivos cifrados a un
    medio sin conexión, con la contraseña guardada aparte. `authority-restore`
    no sirve ahí, porque protege la clave con la cuenta de Windows. Para
    restaurar, se vuelven a poner los dos archivos con la misma contraseña
    ([MANUALES-OPERACION.md](MANUALES-OPERACION.md), caso 2).
- Las tres entradas van a
  `crates/zoka-light/authority/quantic-mainnet.json`, con `"threshold": 2`.
  No se pegan a mano: cada una se guarda en un archivo (`pc.json`,
  `vps1.json`, `vps2.json`; en los VPS el kit ya la deja en
  `/etc/zoka-mainnet/autoridad-publica.json`) y se arma con
  `python scripts/mainnet-ceremonia.py autoridad pc.json vps1.json vps2.json --escribir`.
  Ese archivo lo compilan el nodo, ZKAPriv y la billetera web. La prueba
  `zoka_light_equivalence` comprueba que todos lean lo mismo.

### 2. Semillas

En cada servidor semilla:

```text
zoka quantic-pq-node identity --identity <archivo> --network mainnet
```

El `endpoint_id` y el `ml_dsa_key_id` se agregan a `seed_nodes` en
`docs/quantic-pq-mainnet-network.v1.json`, con `direct_addresses` si el
servidor tiene IP pública y `--bind`. El manifiesto sigue en `pre-genesis`
hasta el día L.

### 3. Las billeteras de la tesorería (D5, D10 y D11)

Son tres: **Desarrollo**, que es la fría del premine, **Liquidez** y
**Comunidad**. Se crean en una PC sin conexión, cada una con su frase de 24
palabras solo en papel. Al génesis le alcanza la dirección completa `ZQKEY…`
de Desarrollo; las billeteras no vuelven a conectarse hasta que haga falta
gastar. La de operaciones, que recibe los 500.000 del día L, es aparte y no
se publica.

En la misma PC, de cada una se saca la **clave de vista completa** (sin
`--incoming`: la de entradas no ve lo que sale, y el nodo la rechaza):

```text
zoka quantic-pq-wallet show-view-key --network mainnet --dir CARPETA --name desarrollo
```

Con las tres se arma el archivo de la tesorería, que es público, con
`python scripts/mainnet-ceremonia.py tesoreria --desarrollo … --liquidez … --comunidad … --out tesoreria-mainnet.json`.
Queda así:

```json
{"schema": "zoka-quantic-treasury-v1", "chain_id": "zoka-quantic-mainnet",
 "wallets": [
  {"label": "Development", "view_key": "zqview2…", "note": "2,500,000 ZOKA: 500,000 at launch, then 24 monthly steps of 83,333.33"},
  {"label": "Liquidity", "view_key": "zqview2…", "note": "1,500,000 ZOKA for markets on exchanges"},
  {"label": "Community", "view_key": "zqview2…", "note": "1,000,000 ZOKA for bug rewards, grants and contributors"}
 ]}
```

El nodo del explorador lo lee con `serve --treasury ARCHIVO`: lo valida al
arrancar (la red, claves completas, nombres y billeteras sin repetir) y desde
ahí sirve `GET /treasury` y el circulante (lo emitido menos lo que tienen
estas billeteras). Una clave de vista no deja gastar.

### 4. Ensayo (etapa 2)

Con el binario de antes del génesis y una base nueva:

```text
zoka quantic-pq genesis --db ensayo\db --network mainnet --to <ZQKEY de ensayo> --out ensayo\genesis-block.json
zoka quantic-pq-node serve --db ensayo\db --identity ensayo\nodo.json --network mainnet --pre-genesis yes --seeds none --stratum 127.0.0.1:3343
```

- Los nodos del ensayo usan `--seeds none` y se conectan entre ellos con
  `--peer`. Así no buscan las semillas reales, aunque ya estén en el
  manifiesto.
- Antes del génesis, la autoridad del ensayo se pasa con las variables
  `ZOKA_CHECKPOINT_AUTHORITY_*`. Con el génesis fijo, la mainnet las ignora.
- Los checkpoints de la mainnet firman el hash del bloque 1 (desde el 18/12).
  - Cada nodo del ensayo usa su propio bloque 1, sin configurar nada.
  - Hasta que lo tiene, no acepta ni firma checkpoints.
  - Las billeteras livianas reciben el bloque 1 del ensayo:
    - la web, con `confirmCheckpointOnGenesis`;
    - el teléfono, con `ZOKA_CHECKPOINT_GENESIS`.
  - Así, nada de lo que firme el ensayo vale en la mainnet de verdad
    ([CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md)).
- Hay que medir el arranque de la dificultad: los bloques 1, 2 y 3 piden 16
  bits y después la ASERT cuenta desde la hora del bloque 2.
- La apertura se ensaya con `ZOKA_MAINNET_OPENING` en todos los nodos: un
  bloque 2 fechado antes se rechaza, y hasta 30 min antes de la apertura el
  Stratum responde «mining paused».
- El ensayo se tira al terminar. Su bloque 1 no es el de la mainnet.

### 5. T−7

Se arman los binarios, el MSI y el APK y se prueban contra el ensayo. Se
escribe el anuncio y se aprueba.

## El día L

1. **Rama del lanzamiento.** Se parte del commit de la release, con las claves
   y las semillas ya en los archivos:

   ```text
   git switch -c mainnet-genesis
   cargo build --release --features randomx,quantic-pq --bins
   ```

2. **Génesis.** Mina el bloque 1 a 16 bits con RandomX, en todos los núcleos
   menos uno, con el premine a la dirección fría. Es cuestión de suerte: en
   la PC tardó 6 s el 8/12 y 5 minutos el 9/12 (se esperan unos 5 minutos). Después fija el hash en
   `economics::QUANTIC_PQ_MAINNET_GENESIS` y en su copia de
   `crates/zoka-light/src/checkpoint.rs` (la que usan la web y ZKAPriv para
   verificar los checkpoints, que firman el génesis), fija la hora de
   apertura en `economics::QUANTIC_PQ_MAINNET_OPENING`, y pasa el manifiesto
   a `active`:

   ```text
   python scripts/mainnet-genesis.py --zoka target\release\zoka.exe --to ZQKEY… --opening "2027-02-15 18:00"
   ```

   La apertura va en UTC y es la hora anunciada. Tiene que quedar después de
   publicar las releases y encender las semillas.

   El script se niega a seguir en estos casos:
   - el génesis o la apertura ya están fijos;
   - la apertura ya pasó, o está a más de 30 días;
   - el manifiesto no tiene semillas;
   - la autoridad no tiene al menos dos claves;
   - la dirección no es una completa `ZQKEY…`.

   Deja `genesis-block.json` y `genesis.json` (con la apertura) en su carpeta
   de trabajo.

3. **Compilar y probar con el hash fijo.**

   ```text
   cargo build --release --features randomx,quantic-pq --bins
   cargo test --release --features quantic-pq --lib -- --test-threads=1 quantic::
   ```

   La prueba del manifiesto exige `active` y semillas cuando el génesis está
   fijo. La del génesis comprueba que otro bloque 1 no entra.
   `zoka_light_equivalence` comprueba que el nodo y `zoka-light` tengan el
   mismo hash.

4. **Comprobar el bloque con el binario nuevo**, en una base nueva:

   ```text
   zoka quantic-pq import-block --db <base nueva> --network mainnet --in <carpeta>\genesis-block.json
   ```

5. **Commit, sumas y releases.** Se hace un commit con el hash y el
   manifiesto, y se firman las sumas con las tres claves: `zoka release sign`
   (Ed25519 y ML-DSA-65) y `scripts/release-slh-dsa.ps1 -Firmar`
   (SLH-DSA-SHA2-128s), como dice [GUION-DIA-L.md](GUION-DIA-L.md). Las
   releases se publican con el OK del usuario.

6. **Semillas y autoridad.**
   - La primera semilla importa `genesis-block.json` con `import-block` antes
     de `serve`. Las demás lo bajan de ella.
   - Se encienden con `--authority`; ya no hace falta `--pre-genesis`.

7. **Sitios y anuncio.** Se despliegan los sitios y se envía el anuncio.
   El anuncio dice de frente:
   - el premine, su reparto y la página «Tesorería» con las claves de vista;
   - que los checkpoints son del equipo.

**La red abre a la hora fijada.** Es regla de consenso: ningún bloque después
del génesis puede tener una hora anterior a la apertura.

- Hasta 30 min antes, los nodos no arman el bloque 2.
- Desde ahí, lo fechan en la apertura.
- La dificultad cuenta desde la hora del bloque 2, que nunca es anterior a la
  apertura. Así nadie puede fecharlo hacia atrás para arrancar con bloques
  baratos.
- El que mina antes de hora va adelantado respecto del horario, y la ASERT
  le sube la dificultad.

## T+1 h

- Hay bloques nuevos después del 2, a unos 120 s.
- `GET /checkpoint` da un checkpoint de 2 de 3, unos 3 bloques por debajo de la
  punta.
- Hay pares externos conectados (`GET /peers`).
- ZokaScan está al día.
- Sale un primer pago entre billeteras.

## Ensayo del 8/12

Se hizo con el binario de la rama, en carpetas temporales que después se
borraron. Las claves, la semilla y la billetera eran desechables.

- **Antes del génesis:**
  - `serve` se niega sin `--pre-genesis` y no crea la base;
  - `genesis` minó un bloque 1 en 6 s con 3 hilos, con el premine de
    5.000.000 a la dirección completa (entonces `zq2…`; desde el 9/12 la
    completa es `ZQKEY…` y la pública `ZQ…`);
  - el bloque entró en una base nueva y la testnet lo rechazó;
  - `genesis` no corre sobre una base usada.
- **El script del día L,** sobre una copia del árbol con dos claves de ensayo y
  una semilla:
  - minó el bloque, fijó el hash y pasó el manifiesto a `active`;
  - corrido otra vez, se negó porque el génesis ya estaba fijo.
- **Con ese hash fijo en el código** (temporalmente):
  - la compilación y 61 pruebas pasaron, entre ellas la de las mismas claves en
    el nodo y en `zoka-light` con umbral 2, la del manifiesto activo y la de
    las variables de entorno ignoradas;
  - el bloque fijo entró y otro bloque 1 fue rechazado;
  - `genesis` y `--pre-genesis` se negaron;
  - `serve` atendió la mainnet en el 9240 sin `--pre-genesis`.

  Después se restauraron los archivos (se comprobaron sus sumas) y se
  recompiló.

## Prueba del 9/12: direcciones y moneda

Con el binario de la rama y billeteras desechables, en una carpeta temporal:

- la billetera de mainnet da la completa `ZQKEY…` (1.761 caracteres) y la
  pública `ZQ…` de 63; con código 42, o con uno al azar, también 63;
- el código 0 se rechaza en la mainnet; la testnet sigue con `zqtest2…`,
  `zqtesti2…` y el código 0;
- `parse-address` reconoce las tres formas y da el texto del Zoka ID (con el
  código en la mainnet); la testnet no reconoce una `ZQ…`;
- `genesis` rechaza la `ZQ…` y la dirección con código, y acepta la `ZQKEY…`;
- un nodo de ensayo sobre ese bloque 1 dice `"ticker":"ZOKA"` y la billetera
  muestra `Spendable: 5000000 ZOKA`.

## Ensayo general del 10/12 (etapa 2)

Se hizo en la PC, con el binario de la rama (`851ec9ee`) y todo desechable,
en una carpeta temporal. Al terminar no quedó nada corriendo.

- **Armado:**
  - cuatro claves de autoridad: a1, a2 y a3 desde el génesis (2 de 3), y a4,
    que entra por rotación;
  - tres billeteras y el bloque 1 con el premine (1 min 29 s);
  - cuatro nodos con `--pre-genesis yes --seeds none --relay none` y la
    autoridad en `ZOKA_CHECKPOINT_AUTHORITY_FILE`;
  - XMRig 6.25.0 con 2 hilos contra el Stratum del nodo 1.
- **Dificultad (D2):** con 16 bits y unos 620 H/s, el intervalo medio fue de
  94 s desde el bloque 2 (de 4 a 292 s). La ASERT ajustó el objetivo en 22 de
  25 bloques. Una sola PC con 2 hilos ya mina cerca de los 120 s. Con más
  potencia al abrir, los primeros bloques salen más rápido hasta que la ASERT
  sube la dificultad (vida media de 1 h). Recomendación: dejar los 16 bits.
  Un arranque bajo cuesta poco y se corrige solo; uno alto podría dejar la
  cadena quieta el día L.
- **Premine:** se puede gastar desde el bloque 2. El bloque 1 lo mete en el
  árbol en el acto; la maduración de 60 bloques es para la coinbase minada.
  Es a propósito: el génesis queda fijo en el binario y no se reorganiza.
- **Pagos:**
  - 1.000 ZOKA del premine a la `ZQ…` corta de Alice, confirmado en el
    bloque 3 (la billetera armó la prueba en 1,4 s);
  - 250 a la misma corta;
  - 250 a su dirección de exchange con el código 4242, que llegó con
    `tag: 4242`.

  La anotación en el directorio hecha en un nodo llegó a los cuatro.
- **Checkpoints:** uno por bloque, 3 debajo de la punta, con 2 de 3 firmas.
- **Rotación:**
  - Como en una actualización: archivo nuevo con la rotación en el bloque 12,
    y los nodos reiniciados de a uno.
  - a1 firmó hasta el 11 y paró sin errores.
  - Desde el 12 firmaron a2 y a3, con los lugares del conjunto nuevo.
  - Con el nodo 2 apagado, a3 y a4 cerraron el 17: a4 firma desde su altura.
- **Fallas provocadas:**
  - **Una autoridad caída:** con 2 de 3, sigue.
  - **Dos caídas:** la minería sigue y la finalidad se frena (checkpoint 17
    con la punta en el 23). Las alertas (`tools/alerts-worker`, con el límite
    bajado a 4 bloques) lo avisaron. Al volver las claves, mandaron el
    «resuelto».
  - **Semilla recuperada:** con una base vacía y la clave a3 restaurada del
    respaldo cifrado (`authority-backup` y `authority-restore`; con otra
    contraseña se rechaza). Bajó los 23 bloques en segundos y volvió a
    firmar.
  - **Reinicio de toda la red:** los cuatro nodos a la vez. La cadena siguió
    desde donde estaba.
- **Totales:** `/supply/total` 5.000.264, `/supply/circulating` 264 (22
  bloques por 12) y `/supply/max` 23.000.000.

**Lo que falló y cómo quedó:**

1. **XMRig colgado.** Un nodo recién arrancado, todavía sin pares, rechazó el
   inicio de sesión. XMRig no lo toma como fatal y se quedó esperando para
   siempre. Arreglado en `ed321dfd`: el nodo contesta el error y cierra, y
   XMRig reintenta a los 5 s. Lo mismo pasaba en la testnet cada vez que
   ZSilent reinicia su nodo.
2. **Firmas parciales trabadas del 12 al 14.** Un nodo empuja sus parciales
   solo por sus conexiones salientes, y no le pide a un par las que tiene. En
   el ensayo, los nodos usaban puertos al azar que cambiaban al reiniciarse, y
   quedaron apuntando a direcciones viejas. Con puertos fijos (`--bind`), como
   tienen las semillas, se destrabó solo.
   - Arreglado después del ensayo, con el OK del usuario: desde el nodo
     5.2.0, el que llama también se trae las parciales del par (`PARTIALS`).
     La prueba `partial_signatures_meet_at_a_node_that_dials_both_signers`
     repite el caso: dos firmantes que no llaman a nadie y un tercero que los
     llama a los dos.
   - Igual conviene que las semillas tengan puertos fijos.
3. **`--descriptor-out` no pisa el archivo anterior.** Al reiniciar un nodo,
   hay que moverlo antes. Es a propósito; los guiones lo tienen en cuenta.
4. **Detalles menores:**
   - con el cambio del pago anterior todavía sin confirmar, `send` dice «not
     enough mature funds»;
   - el JSON de `/supply` usa `issued_zka` y `circulating_zka` también en la
     mainnet, donde la moneda es ZOKA. Se dejan así por compatibilidad.

**No entró en este ensayo:**

- las apps (ZSilent, ZKAPriv y la billetera web): piden sus builds de mainnet
  apuntando al ensayo y van en T−7;
- Bitnex: etapa 6.

## Si algo sale mal

- **Antes de publicar:** si falla algo antes de publicar las releases, no hay
  red todavía. Se descarta la rama `mainnet-genesis` y se vuelve a empezar con
  otra carpeta de trabajo. Ese bloque 1 no lo conoce nadie.
- **Después de publicar:** ya no se reinicia. Cada arreglo sale en una release
  nueva que se activa a una altura anunciada.
