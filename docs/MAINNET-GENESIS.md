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
| La identidad P2P de una semilla | `zoka quantic-pq-node identity --identity ARCHIVO --network mainnet` (imprime el `endpoint_id` y el `ml_dsa_key_id`) |
| La billetera fría del premine | `zoka quantic-pq-wallet new --network mainnet --dir CARPETA --name premine --json` (muestra la frase una sola vez; `address` es la dirección completa `ZQKEY…` que pide el génesis, y `short_address` la `ZQ…` de 63 caracteres que se comparte) |
| El bloque 1 | `zoka quantic-pq genesis --db CARPETA_NUEVA --network mainnet --to ZQKEY… --out genesis-block.json` |
| Fijar el génesis en el código | `python scripts/mainnet-genesis.py --zoka target/release/zoka.exe --to ZQKEY…` (mina el bloque 1, fija el hash y pasa el manifiesto a `active`) |
| Un nodo de ensayo | `zoka quantic-pq-node serve --network mainnet --pre-genesis yes --seeds none …` |

## Antes del día L

### 1. Ceremonia de claves (etapa 4, decisiones D4 y D5)

En cada máquina de la autoridad (por ejemplo, la PC y los dos servidores de la
mainnet):

```text
zoka quantic-pq-node authority-keygen --authority <carpeta> --network mainnet --label <nombre>
```

- El comando crea las dos mitades en una carpeta nueva y no sobrescribe nada.
  Imprime solo la entrada pública (`label`, `ed25519`, `mldsa65`).
- Se respalda la carpeta sin conexión (`authority-backup`) y se cifra
  (`authority-encrypt`), como en la testnet. El respaldo no va solo al disco
  D:.
- Las tres entradas se pegan en
  `crates/zoka-light/authority/quantic-mainnet.json`, con `"threshold": 2`.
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

### 3. La billetera del premine (D5)

Se crea en una PC sin conexión. La frase de 24 palabras va solo en papel. Al
génesis le alcanza la dirección completa `ZQKEY…`; la billetera no vuelve a
conectarse hasta que haga falta gastar.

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
- Hay que medir el arranque de la dificultad: los bloques 1, 2 y 3 piden 16
  bits y después la ASERT cuenta desde la hora del bloque 2.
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
   `economics::QUANTIC_PQ_MAINNET_GENESIS` y pasa el manifiesto a `active`:

   ```text
   python scripts/mainnet-genesis.py --zoka target\release\zoka.exe --to ZQKEY…
   ```

   El script se niega a seguir en estos casos:
   - el génesis ya está fijo;
   - el manifiesto no tiene semillas;
   - la autoridad no tiene al menos dos claves;
   - la dirección no es una completa `ZQKEY…`.

   Deja `genesis-block.json` y `genesis.json` en su carpeta de trabajo.

3. **Compilar y probar con el hash fijo.**

   ```text
   cargo build --release --features randomx,quantic-pq --bins
   cargo test --release --features quantic-pq --lib -- --test-threads=1 quantic::
   ```

   La prueba del manifiesto exige `active` y semillas cuando el génesis está
   fijo. La del génesis comprueba que otro bloque 1 no entra.

4. **Comprobar el bloque con el binario nuevo**, en una base nueva:

   ```text
   zoka quantic-pq import-block --db <base nueva> --network mainnet --in <carpeta>\genesis-block.json
   ```

5. **Commit, sumas y releases.** Se hace un commit con el hash y el
   manifiesto, y se firman las sumas con `zoka release sign`. Las releases se
   publican con el OK del usuario.

6. **Semillas y autoridad.**
   - La primera semilla importa `genesis-block.json` con `import-block` antes
     de `serve`. Las demás lo bajan de ella.
   - Se encienden con `--authority`; ya no hace falta `--pre-genesis`.

7. **Sitios y anuncio.** Se despliegan los sitios y se envía el anuncio.
   El anuncio dice de frente:
   - el premine y su destino;
   - que los checkpoints son del equipo;
   - que no hay cifras de seguridad prometidas.

**No se mina el bloque 2 antes de abrir la red.** La dificultad cuenta desde la
hora del bloque 2. Si se mina antes, la cadena arranca atrasada y los
primeros bloques salen baratos.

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

## Si algo sale mal

- **Antes de publicar:** si falla algo antes de publicar las releases, no hay
  red todavía. Se descarta la rama `mainnet-genesis` y se vuelve a empezar con
  otra carpeta de trabajo. Ese bloque 1 no lo conoce nadie.
- **Después de publicar:** ya no se reinicia. Cada arreglo sale en una release
  nueva que se activa a una altura anunciada.
