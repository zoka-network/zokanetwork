# Revisión final del código antes del génesis de la mainnet

Fecha: 23 de diciembre de 2026. Rama: `revision-final-mainnet`, desde
`2fe69842` («Mainnet: the two VPS seeds in the manifest, and rehearsal 3 in
the kit»). Revisión interna y adversarial del equipo: se buscaron fallas que
importen para lanzar, no estilo.

## Alcance y método

Se leyó, en este orden de prioridad:

1. **Consenso de la mainnet**: `src/quantic/stark.rs` (perfil, `validate`,
   `store`, `branch`, plantillas, mempool), `src/quantic/mod.rs` y
   `src/quantic/difficulty.rs` (ASERT anclada en el bloque 2, vida media,
   mediana de 11, hora futura), `src/economics.rs` (génesis y apertura),
   `crates/zoka-pq-pool/src/ledger.rs` (emisión, coinbase de hasta 64,
   maduración, premine), `src/state/chain.rs` (elección de cadena y
   checkpoints), `src/storage/mod.rs`, `src/mining/block_validator.rs`,
   `src/mining/pow.rs` y las compuertas antes del génesis en
   `src/checkpoint_authority.rs` y `src/quantic/stark_node.rs`.
2. **Circuito y verificador STARK**: `model.rs`, `crypto.rs`, `transfer.rs`
   (v3), `transfer/narrow.rs` (v4), `transaction.rs`, y el transcript de
   Plonky3 0.8.0 (que los públicos entren al desafío).
3. **Claves de vista, tesorería y direcciones**: `wallet.rs`, `scan.rs`,
   `integrated.rs`, `src/quantic/stark_treasury.rs`.
4. **Billetera liviana**: `crates/zoka-pq-pool/src/light.rs`,
   `crates/zoka-light/src/checkpoint.rs`, `crates/zoka-pq-wallet-wasm`,
   `src/quantic/stark_mobile.rs`, `src/quantic/stark_wallet/rpc.rs`.
5. **Checkpoints autoritativos**: firmas k de n, parciales, rotaciones,
   el archivo compilado de la mainnet y su equivalencia con `zoka-light`,
   `scripts/mainnet-genesis.py`.

Las pruebas nuevas están en `src/quantic/stark.rs`, módulo
`revision_final`, todas con `#[ignore]`: **afirman el comportamiento
correcto y hoy fallan**, así que no rompen la suite. Cuando se arregle cada
hallazgo, se le saca el `#[ignore]` y queda como prueba de regresión. Se
corren con:

```text
cargo test --features quantic-pq --lib revision_final -- --ignored
```

Corridas el 23/12 sobre `2fe69842`: las cuatro fallan con el mensaje que
describe cada hallazgo (0 pasan, 4 fallan, 3,1 s). No se corrió la suite
completa del nodo (lo pidió así quien lanzó la revisión). No se cambió
ningún código de producción.

## Resumen

| ID | Severidad | Qué | Consenso | Antes del génesis | Evidencia |
| --- | --- | --- | --- | --- | --- |
| R1 | Alto | Una rama más pesada que no llega a la altura del checkpoint reorganiza el nodo por debajo de él, y después la red entera deja de minar | No (elección de cadena local) | Sí | Prueba |
| T1 | Alto (diseño) | La clave de vista completa no ve los gastos que el dueño no declara: `/treasury` y el circulante pueden mostrar como guardado lo que ya se gastó | Solo el arreglo de fondo | Arreglado: opción A, decidida el 23/12 ([T1-GASTOS-A-LA-VISTA.md](T1-GASTOS-A-LA-VISTA.md)) | Lectura directa y prueba |
| R4 | Medio | Un bloque ya guardado de una rama que el checkpoint descarta se vuelve a promover por trabajo, sin mirar el checkpoint | No | Sí | Prueba |
| R2 | Medio | Los bloques laterales que bifurcan por debajo del checkpoint se validan y se guardan: disco y CPU gratis para un atacante | No | Sí | Prueba |
| R3 | Medio | Agregar un bloque a la punta no es atómico: un corte entre dos escrituras deja al nodo sin poder seguir a la red | No | Conviene | Prueba |
| M1 | Medio | El mempool vuelve a verificar todas las pruebas STARK en cada cambio de punta, con el nodo bloqueado | No | Conviene | Plausible |
| L1 | Bajo | La billetera liviana cuenta como gastable lo que todavía no confirmó un checkpoint | No | No | Diseño documentado |
| D1 | Bajo | Un comentario de `economics.rs` dice 2 h donde la mainnet usa 30 min | No | Da igual | Lectura |

R1, R2 y R4 tienen un arreglo común (ver «Arreglo común de R1, R2 y R4»).

## Hallazgos verificados con prueba

### R1 (alto): reorganización por debajo del checkpoint, y la red se traba

**Dónde.** `src/state/chain.rs:329-347`
(`validate_candidate_mainnet_checkpoints`): un candidato con altura menor que
la del checkpoint se saltea (`continue` en las líneas 335-336). El camino de las
ramas laterales de `apply_block_inner` (`src/state/chain.rs:937-950`) y
`promote_branch_to_canonical` (`src/state/chain.rs:494-578`) promueven por
trabajo sin otra consulta al checkpoint. `validate_mainnet_checkpoint_history`
(`src/state/chain.rs:255-279`) solo mira checkpoints a los que la cabeza ya
llegó, así que tampoco lo nota. Solo cuenta el último checkpoint firmado
(`active_checkpoints`, `src/state/chain.rs:231-249`).

**Escenario.** La punta honesta está en H y el último checkpoint en H−3.
Un minero con más poder que el resto arma en privado una rama que bifurca
en F < H−3 y que termina **por debajo de H−3**, con menos bloques pero más
trabajo. Con la ASERT de la mainnet es posible: fechando los bloques con un
segundo de diferencia la dificultad sube 2^(119/1800) ≈ 4,7 % por bloque, y
20 bloques así pesan más que 24 a horario (la prueba lo calcula con
`asert_target` y la vida media de la mainnet). Al publicarla:

1. Cada nodo la acepta: ningún bloque de la rama llega a la altura del
   checkpoint, así que la regla del checkpoint no se aplica, y gana por
   trabajo. El bloque del checkpoint deja de ser canónico.
2. Los depósitos que el kit de exchanges ya marcaba `finalized`
   (`src/quantic/stark_wallet/rpc.rs:376`, altura ≤ verificada) desaparecen
   de la cadena del nodo: un doble gasto contra lo que el kit promete como
   definitivo.
3. La autoridad no firma más: `sign_due` exige que el nodo siga el último
   checkpoint (`src/quantic/stark_node.rs:1398-1403`).
4. Los mineros siguen sobre la rama nueva hasta la altura H−4; la plantilla
   de H−3 contradice el checkpoint y la minería se pausa
   (`src/quantic/stark.rs:636-639`). Como todos los nodos tomaron la rama
   más pesada, **nadie mina la rama del checkpoint**: la cadena honesta no
   vuelve a ganar por trabajo y la red queda trabada hasta una intervención
   manual (un binario nuevo u otra intervención en cada nodo). Esta parte
   también la recorre la prueba: después de la reorganización, el bloque
   siguiente de la rama nueva entra y la plantilla del bloque del
   checkpoint falla con «mining paused».

Requiere poder de mayoría, pero los checkpoints existen justamente para
acotar lo que puede hacer una mayoría; acá la dejan revertir lo
«finalizado» y además frenar la red.

**Prueba.** `revision_final::a_heavier_branch_below_the_checkpoint_does_not_reorganize_the_node`.
Regtest tiene dificultad fija, así que el bloque más pesado se arma con la
dificultad forzada que usan las pruebas (14 bits contra 8); la primera parte
de la prueba verifica con la ASERT de la mainnet que una rama corta y
comprimida pesa más (pasa). Resultado de hoy: **falla como se esperaba**.
El nodo toma el bloque 3 de la otra rama (`Ok`, punta en la altura 3, el
bloque 5 del checkpoint deja de ser canónico), el control de la historia
dice `Ok(())`, y después del bloque 4 la plantilla del 5 da «mining paused:
mainnet checkpoint mismatch at height 5».

**Arreglo propuesto.** Ver «Arreglo común». No es una regla de consenso (los
checkpoints firmados ya son política local de elección de cadena) y no
necesita altura de activación, pero debe entrar antes del génesis porque el
`finalized` del kit de exchanges depende de ella.

### R4 (medio): un bloque conocido vuelve a promoverse contra el checkpoint

**Dónde.** `src/state/chain.rs:580-600` (`maybe_promote_known_side_branch`).
Cuando llega un bloque que ya está guardado con su ficha, se promueve si
pesa más que la cabeza, sin `enforce_mainnet_emergency_checkpoint`, que sí
corre para los bloques nuevos (`src/state/chain.rs:868`).
`checkpoint_forced_reorg_required` devuelve `false` porque la cadena actual
cumple el checkpoint, y entonces decide solo el trabajo.

**Escenario.** Un nodo tiene guardada una rama S más pesada que la rama A
que después firma la autoridad (por ejemplo, la recibió de un atacante con
más poder antes de que llegara el checkpoint). Al llegar el checkpoint de A
el nodo entra en cuarentena y con el siguiente bloque de A pasa a A, como
corresponde. Si alguien le reenvía la punta de S, el nodo vuelve a S: la
cadena que el checkpoint descarta. Vuelve a cuarentena, el siguiente bloque
de A lo devuelve, y así cada vez que el atacante reenvía un bloque viejo.

**Prueba.** `revision_final::a_known_branch_that_contradicts_the_checkpoint_is_not_promoted_again`.
Resultado de hoy: **falla como se esperaba**. El nodo pasa bien a la rama
firmada con su bloque 6, pero al reenviarle el bloque 7 de la otra vuelve a
ella (`Ok`, altura 7) y el control de la historia da
`MainnetCheckpointMismatch { height: 4, .. }`.

**Arreglo propuesto.** El mismo control del checkpoint antes de promover
(ver «Arreglo común»). No es de consenso.

### R2 (medio): bloques laterales por debajo del checkpoint, guardados

**Dónde.** El mismo `continue` de R1 (`src/state/chain.rs:335-336`). Un bloque
lateral se valida entero (prueba de trabajo, STARK, estado), se guarda
(`save_block_body` y su ficha, `src/state/chain.rs:938-939`) y devuelve
`SideBranchNotHeavier`, que la entrada por la red y por la API cuentan como
aceptado (`src/quantic/stark_net.rs:757`, `src/quantic/stark_api.rs:2127`).

**Escenario.** Un atacante bifurca desde un bloque viejo (incluso el 2).
Paga la dificultad de ese punto para el primer bloque; ese bloque lo fecha
con la hora actual, la rama figura muy atrasada y desde el segundo bloque la
ASERT le da el piso de 12 bits (unos 4.096 hashes de RandomX). Cada bloque
se valida bajo el candado del nodo, se guarda para siempre, y `branch()`
recorre la rama hasta el ancestro canónico en cada uno: costo cuadrático en
el largo de la rama. Ningún nodo va a seguir esa rama nunca (la cadena
canónica tiene el checkpoint), pero cada nodo al que se la mandan la valida
y la guarda.

**Prueba.** `revision_final::a_side_block_below_the_checkpoint_is_refused_without_storing_it`.
Resultado de hoy: **falla como se esperaba**: el bloque queda guardado y la
respuesta es `SideBranchNotHeavier { candidate_work: 768, head_work: 2048 }`.

**Arreglo propuesto.** El de R1: con el checkpoint en la cadena canónica, un
bloque nuevo que bifurca por debajo de él se rechaza antes de validarlo y
sin guardarlo, y la entrada por la red lo cuenta como rechazado. No es de
consenso.

### R3 (medio): un corte a mitad de un bloque deja al nodo trabado

**Dónde.** `src/state/chain.rs:917-926`. Para un bloque que extiende la
punta se escriben, una por una: el registro STARK, el cuerpo
(`save_block_body`), el índice de altura (`set_block_hash_at_height`; las dos
dentro de `save_block`, `src/storage/mod.rs:332-336`), la ficha, cada
nullifier (`index_block_nullifiers`, una escritura por nullifier), la
altura, el hash de la punta, el emitido, el trabajo y la dificultad. Las
reorganizaciones sí van en un solo lote (`promote_canonical_branch_atomically`).

**Escenario.** El proceso muere después del índice de altura y antes de la
ficha (un corte de luz, cerrar ZSilent a la fuerza, un `kill`). Al volver,
el bloque figura como canónico en su altura, así que llega como
`BlockAlreadyKnown`; su hijo no tiene la ficha del padre y falla. El nodo
queda en la altura anterior y no puede seguir a la red: solo sale si mina
él mismo otro bloque a esa altura (y entonces queda en su propia rama) o si
se vuelve a sincronizar desde cero. La ventana es chica, pero cada nodo de
usuario corta muchas veces, y las escrituras posteriores la agrandan.

Variante plausible, sin prueba: si el corte cae a mitad de
`index_block_nullifiers`, quedan nullifiers marcados como gastados de un
bloque que no llegó a ser la punta; si la red sigue con otro bloque a esa
altura que trae el mismo pago, la comprobación contra el índice global
(`validate_private_nullifiers` con `extends_head`) lo rechaza como doble
gasto y el nodo también se traba.

**Prueba.** `revision_final::a_node_cut_halfway_through_a_block_follows_the_chain_again`
reproduce las escrituras hasta `save_block` y simula el reinicio. Resultado
de hoy: **falla como se esperaba**: «stuck at height 2», el bloque 3 da
`BlockAlreadyKnown` y el 4 «missing chain metadata for parent».

**Arreglo propuesto.** Escribir todo el camino de la punta en un solo
`WriteBatch`, como `promote_canonical_branch_atomically` (incluidos el
registro STARK y los nullifiers). Como mínimo, al arrancar, borrar un índice
de altura por encima de la punta que no tenga ficha. No es de consenso.

## Hallazgos plausibles, sin prueba

### T1 (alto, de diseño): la tesorería a la vista no ve los gastos no declarados

**Dónde.** `crates/zoka-pq-pool/src/scan.rs:265-310`: el `Viewer` de una
clave de vista completa reconoce una salida propia solo si puede abrir el
sobre `outgoing` (`recover_sent`, línea 287), y el saldo es recibido menos
enviado (`scan.rs:312-330`). El nullifier de una nota depende de la clave de
gasto (`crates/zoka-pq-pool/src/model.rs:95-99`), que la clave de vista no
tiene (`crates/zoka-pq-pool/src/wallet.rs:401-407`), así que una clave de
vista no puede saber si una nota se gastó. `src/quantic/stark_treasury.rs:128-138`
calcula «guardado» y el circulante con ese saldo.

**Escenario.** El titular de una billetera de la tesorería (Desarrollo,
Liquidez o Comunidad) paga con un sobre `outgoing` que no se abre con su
clave (bytes al azar, o una billetera que no lo arma). El pago es válido en
consenso, pero `/treasury` sigue mostrando el saldo completo, el calendario
de Desarrollo dice «dentro del calendario», el botón «Check it yourself»
de ZokaScan confirma lo mismo, y `/supply/circulating` informa de menos a
los sitios de listado. D11 promete que cualquiera ve el saldo y los
movimientos; hoy se ve lo que el dueño elige mostrar. No pone fondos de
nadie en riesgo, pero el mecanismo no cumple el único fin que tiene: atar al
equipo.

**Arreglo propuesto (decide quien lanzó la revisión).**

- De fondo, y de consenso: que el nullifier salga de una clave que viaje en
  la clave de vista completa (como el `nk` de Sapling): `nf = H(NULLIFIER,
  nk ‖ rho)`, con la autoridad de gasto separada y `owner` derivado de las
  dos. Cambia el circuito v4, la derivación de las billeteras y los
  vectores. Solo es barato **antes** del génesis: cambiar la derivación del
  nullifier después obliga a convivir con dos y es terreno de doble gasto.
- Sin consenso: no hay forma de que un tercero verifique un gasto con la
  clave de vista actual (publicar los nullifiers de las notas no sirve,
  porque nadie puede comprobar que correspondan a esas notas). Lo honesto
  sería que la página y la API digan que muestran los movimientos que la
  billetera declara, y que el circulante no se presente como verificado.

### M1 (medio): el mempool re-verifica todas las pruebas en cada bloque

**Dónde.** `src/quantic/stark.rs:775-795` (`Mempool::revalidate`) llama a
`rules::check_transfer` por cada pago, que termina en `tx.verify`
(`crates/zoka-pq-pool/src/ledger.rs:379-402`): la verificación STARK
completa. Se llama en cada cambio de punta con el candado del nodo tomado
(`src/quantic/stark_net.rs:761-767`, `src/quantic/stark_api.rs:2132-2136`,
`src/quantic/stark_node.rs:393`).

**Escenario.** El mempool admite 128 MiB (`MEMPOOL_BYTES`), unas 165
pruebas de ~0,78 MB; cada verificación tarda 126-199 ms en la PC
(`docs/TOPE-DE-PAGOS.md`). Con el mempool lleno, cada bloque nuevo deja al
nodo unos 20-30 s sin atender otros bloques ni pedidos. Llenarlo cuesta
poco: un bloque entra 16 pagos, así que unos 165 pagos de 0,0002 ZOKA
alcanzan para diez bloques de demora en cada nodo, y se pueden reponer. Los
bloques tardan más en propagarse y suben las ramas huérfanas.

**Arreglo propuesto.** En `revalidate`, comprobar solo lo que depende de la
punta (ancla vigente, nullifiers no gastados, comisión y versión de prueba
permitida a la altura siguiente) y no volver a verificar la prueba, que ya
se verificó al entrar y no cambia con la punta. No es de consenso.

### L1 (bajo, diseño documentado): saldo sin confirmar como gastable

**Dónde.** `crates/zoka-pq-pool/src/light.rs:680-699`: `balance` cuenta como
`spendable_atoms` toda nota madura, esté o no por debajo de `verified`. El
diseño ya avisa que las páginas no traen pruebas y que se confía en quien
las sirve (`light.rs:5-9`); el checkpoint lo corrige solo cuando su altura
está entre lo leído (`light.rs:473-487`).

**Escenario.** Un par malicioso que sirve páginas y un checkpoint viejo
puede mostrarle a un comercio un cobro que no existe. No se puede gastar (la
red lo rechaza), pero el comercio puede entregar la mercadería. El kit de
exchanges no está expuesto: usa `finalized`.

**Arreglo propuesto.** Separar en el saldo lo confirmado por checkpoint de
lo que no, y que las apps muestren un cobro como confirmado solo por debajo
de `verified`. No es de consenso.

### D1 (bajo): comentario desactualizado

`src/economics.rs:533-534` dice que un bloque no puede adelantarse más de 2 h
al reloj; en la mainnet son 30 min (`MAINNET_MAX_FUTURE_SECS`). Solo texto.

## Arreglo común de R1, R2 y R4

Con el último checkpoint `(h, H)`:

- Si `H` está guardado y es canónico, un bloque **nuevo** que no es canónico
  y cuya altura es ≤ `h` bifurca por debajo del checkpoint: se rechaza antes
  de validarlo, sin guardarlo, y la entrada por la red lo cuenta como
  rechazado (R1 y R2).
- Si la altura es > `h`, sigue la regla de hoy: su ancestro en `h` tiene que
  ser `H`.
- `promote_branch_to_canonical` hace el mismo control antes de tocar nada, y
  así lo cubren también `maybe_promote_known_side_branch` (R4) y cualquier
  camino futuro: una promoción cuya rama arranca a una altura ≤ `h` mientras
  `H` es canónico se rechaza, salvo la reorganización forzada hacia `H`.
- Mientras `H` no está guardado (sincronización inicial), no cambia nada: la
  regla de hoy lo cubre en cuanto la cadena llega a `h`.

No necesita altura de activación: es la misma clase de regla que los
checkpoints de hoy. Las pruebas R1, R2 y R4 quedan como regresión.

## Revisado sin hallazgos

- Emisión: premine de 5.000.000 en el bloque 1, 12 ZOKA del 2 al 1.051.201,
  6 ZOKA del 1.051.202 al 1.948.801: suma exacta 23.000.000; `MAX_SUPPLY` se
  controla al aplicar.
- Coinbase: hasta 64 salidas en la mainnet desde el bloque 2, valor > 0 en
  cada una cuando son varias, `rho` por altura e índice (sin choques entre
  bloques), lo acuñado igual a subsidio más comisiones.
- Premine: una sola salida en el bloque 1, entra al árbol enseguida y se
  puede gastar desde el bloque 2; las demás coinbase maduran 60 bloques.
- Versión de prueba: en la mainnet solo v4, desde el bloque 1; v3 nunca.
- Nullifiers únicos en la declaración, en el bloque, en la rama y al
  reorganizar (`promote_branch_to_canonical` lo comprueba contra la cadena
  después del cambio).
- Circuito v4: rangos de 16 bits por columna, balance con acarreos, ancla
  condicionada al valor (`(root − anchor) · worth`), ataduras a los públicos
  en la última fila del trabajo, bits booleanos en todas las filas,
  `degree_bits` fijo; v3 equivalente en lo que importa.
- Transcript de Plonky3 0.8.0: los valores públicos se observan antes de los
  desafíos; la prueba no se puede reutilizar con otra declaración.
- Codificación canónica de transacciones (`take_from_bytes`, resto vacío y
  reserialización) y txid sobre los efectos.
- Raíz de Merkle del bloque con prefijo por tipo y cantidad de hojas.
- Prueba de trabajo sobre cadena, padre, altura, raíz de Merkle, raíz de
  estado, hora y nonce; semilla de RandomX por cadena y época.
- Relojes: hora > mediana de los últimos 11, ≤ ahora + 30 min en la mainnet
  (2 h en la testnet), ≥ apertura para los bloques desde el 2.
- ASERT: ancla en el bloque 2 de cada rama (no de la canónica), vida media
  de 1800 s, piso de 12 bits, aritmética entera. Con la dificultad inicial
  de 16 bits y unos 100 kH/s, la ASERT llega al ritmo en ~110 bloques: no
  hay emisión anticipada que importe.
- Trabajo acumulado = Σ 2^256 / (objetivo + 1) del objetivo exigido, no de
  la suerte del hash.
- Separación de redes: id de cadena, byte de red del pool, semilla de
  RandomX, génesis fijo, puerto de la API, prefijos `ZQ`/`ZQKEY` y
  `zqtest2`; un checkpoint de otra cadena se rechaza en el nodo, en
  `zoka-light` y en la billetera web.
- Compuertas antes del génesis: `authority_env_allowed` ignora las variables
  cuando el génesis está fijo, `PreGenesis` solo existe para una mainnet sin
  génesis, `refuse_mainnet_keys_before_genesis` impide que las claves de la
  ceremonia firmen un ensayo, y las firmas de la mainnet incluyen el hash
  del génesis.
- Génesis y apertura van juntos: lo exige `the_opening_comes_with_the_genesis`
  y el script los fija a la vez.
- Firmas k de n: claves distintas por mitad, firmantes en orden estricto,
  umbral por altura, rotaciones crecientes, parciales acotados a 8, sin
  volver a firmar una altura; el umbral ≥ 2 del archivo compilado y su
  igualdad con `zoka-light` los exige
  `the_light_crate_has_the_mainnet_authority_the_node_compiles` (conviene
  que el script del génesis la corra antes de compilar la versión final).
- Billetera web: con el génesis compilado, el que pasa la página no cambia
  la verificación del checkpoint.
- Direcciones públicas de la mainnet: largo fijo de 63, versión, suma de
  control de 4 bytes con dominio propio, código 0 reservado para la
  billetera; el código del memo solo en forma canónica.
- Script del génesis: exige `ZQKEY`, apertura futura de hasta 30 días,
  manifiesto `pre-genesis` con semillas y al menos 2 claves de autoridad.
