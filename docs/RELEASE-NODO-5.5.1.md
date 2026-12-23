# Nodo 5.5.1: los arreglos de la revisión final, sin cambiar el consenso

**Armada el 23/12/2026** en la rama `nodo-5.5.1`, sobre `main` (la 5.5.0,
`55500d28`). Junta `arreglos-revision-final` (la revisión interna final de
la mainnet y sus arreglos) y `ensayo3` (lo que dejó el ensayo 3: el guion
del día L, la herramienta de la ceremonia y una línea nueva del saldo).

**No cambia el consenso de la testnet.** Sigue la misma cadena que la 5.5.0
y convive con ella: no cambia ningún formato de bloque, de transacción ni
de lo que viaja entre pares. Lo que cambia es qué guarda un nodo y cómo lo
escribe.

## Qué trae

- **Las ramas que se separan por debajo de un checkpoint se rechazan**
  (R1, R2 y R4 de la revisión).
  - Si el nodo tiene guardado el último checkpoint vigente y es canónico,
    rechaza todo bloque no canónico cuya rama se separa en esa altura o más
    abajo, con el error `ForkBelowCheckpoint`. Antes lo validaba entero y lo
    guardaba como rama lateral, aunque nunca podía ganar.
  - Vale para todos los caminos: el gossip, `POST /blocks`, el Stratum,
    `import-block` y la sincronización. Al sincronizar con un par que se
    separa por debajo del checkpoint, el nodo no baja nada.
  - Sin checkpoint canónico (sincronización inicial, cuarentena) o con
    ramas laterales por encima del checkpoint, todo sigue como antes.
- **La punta nueva se escribe de una sola vez** (R3). El estado del pool,
  el bloque, los índices, los nullifiers, la punta, la emisión, el trabajo
  y la dificultad van en un solo lote de RocksDB. Un corte de luz a mitad de
  camino ya no deja la base a medias. Si un nodo viejo dejó un bloque
  indexado por encima de su punta, el nodo nuevo lo vuelve a validar y lo
  aplica, en vez de responder «ya lo conozco».
- **La mempool sigue a la punta sin volver a verificar pruebas** (M1).
  Cuando llega un bloque, revisa cada pago pendiente (ancla, nullifiers,
  comisión, forma, red y versión de prueba por altura) sin verificar otra
  vez su prueba STARK, que ya se verificó al entrar.
- **El saldo de la CLI dice lo que retiene un pago sin minar.** Después de
  pagar, `quantic-pq-wallet balance` mostraba «Spendable: 0» y nada más,
  con el vuelto esperando el bloque. Ahora suma «In a payment not yet
  mined: N ZOKA (the change comes back when it is)».
- **Documentos y herramientas de la mainnet**, sin efecto en la testnet:
  - el guion del día L (`docs/GUION-DIA-L.md`), con los tiempos medidos en
    el ensayo 3;
  - la guía del dueño (`docs/GUIA-DEL-DUENO-MAINNET.md`);
  - `scripts/mainnet-ceremonia.py`, que arma los archivos de autoridad y de
    tesorería con sus partes públicas;
  - las dos semillas de los VPS en el manifiesto de la mainnet, que no se
    usa mientras no haya génesis;
  - el informe de la revisión final (`docs/REVISION-FINAL-MAINNET.md`).
- Un comentario corregido (D1): en la mainnet una hora puede adelantarse
  30 min, no 2 h.

## Lo que se ve distinto

Solo con un checkpoint canónico y un bloque cuya rama se separa en esa
altura o más abajo:

- `POST /blocks` responde 422 con «... leaves the canonical chain at or
  below the accepted checkpoint ...», en vez de 202 con `canonical: false`;
- `SUBMIT_BLOCK` por P2P responde con un error;
- `import-block` da un error, en vez de `{"canonical":false,"stored":true}`;
- el Stratum lo anota como «STARK stratum block rejected» y el pool no lo
  cuenta;
- si un nodo que quedó aislado en una rama vieja le empuja bloques a otro,
  este responde con un error, la sesión del que empuja se corta y vuelve a
  conectar a los 5 s. Antes el que recibía guardaba esos bloques.

## Compatibilidad

- Desde la 5.5.0 se pasa directo: la base no cambia de formato.
- Para volver a la 5.5.0 alcanza con poner el binario anterior.
- Los VPS guardan el binario anterior en `/usr/local/bin/zoka-5.5.0`.

## Verificación

| Verificación | Resultado |
| --- | --- |
| Pruebas completas del nodo (`cargo test --release --features randomx,quantic-pq`, 23/12) | biblioteca: 1.203 aprobadas, 10 ignoradas; binario: 105; fuzz del nodo: 5; las demás, 5. Ninguna falla |
| `zoka-pq-pool` (`cargo test --release`) | 73 aprobadas, 4 ignoradas |
| `zoka-light` (`cargo test --release`) | 7 aprobadas |
| Pruebas de la revisión (`revision_final`) | las 5 pasan. Antes de los arreglos estaban ignoradas porque fallaban |
| Binario de Linux (Debian 11 en chroot en el VPS 2, glibc 2.30) | compilado desde un `git archive` de `6e40d628`. Sincronizó la testnet desde cero, los hashes de los bloques 500, 900 y 1000 coinciden con los de la semilla, y aceptó los checkpoints 30.113 y 30.115 firmados por las semillas en 5.5.0 |
| Sincronización contra la 5.5.0 | en el mismo VPS y en las mismas condiciones, 5 min desde cero: 1.388 bloques la 5.5.0 y 1.397 la 5.5.1 |

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` (Windows, dentro del zip y del MSI de ZSilent 5.5.1) | `f8f6fec0f14a7070b9388bc6118cfcde906025cb94247d35328dd66e107ff1eb` |
| `zokahd.exe` | `e45faef2ff872d5b28e4b813a5f4d2386aaad4fbbcd6f4772b2d30e4d73c7615` |
| `zoka-5.5.1-linux-x64` | `8bc98926b7db6a554341735e70acbcc29736d2260abde515e84b12da4d31686a` |
| `zoka-cli-miner-5.5.1-linux-x64.tar.gz` | `870a526acd2e203caf74743a59885b7fe2bf0def0623ce0e349d73e56cd9a28d` |
| `zoka-cli-miner-5.5.1-windows-x64.zip` | `e4150fcaa69cd69388ef436acc78066fb351c8a0a329591be733c178c7397348` |

`SHA256SUMS.txt` lleva la firma Ed25519 + ML-DSA-65 de la clave de releases
`61c2afa5…63ed5c99`.

## Publicada (23/12)

- **Etiqueta y release.** Etiqueta `v5.5.1` en `02595fdf`, en GitHub y
  GitLab. En `zoka-network/zokanetwork` quedó como release Latest, y la
  5.5.0 quedó marcada como reemplazada. La bajé de nuevo: los tres archivos
  coinciden con `SHA256SUMS.txt` y la firma verifica con la clave
  `61c2afa5…`.
- **VPS.** Con `vps-actualizar-binario.ps1`, primero el 1 y después el 2. Los
  dos volvieron como autoridad siguiendo el checkpoint 30.124. El binario
  anterior quedó en `/usr/local/bin/zoka-5.5.0`.
- **Pool del VPS 2.** `/usr/local/bin/zoka-pool` es ahora este mismo binario
  (`8bc98926…`); el anterior quedó como `zoka-pool.5.5.0`. Volvió en 15 s
  con sus 1.028 bloques, y XMRig se reconectó solo.
- **ZSilent 5.5.1.** Publicada con este nodo (MSI `42053484…`) e instalada
  en la PC. Su nodo volvió a firmar como autoridad: el checkpoint 30.136
  lleva la firma del firmante 0.
- **Bitnex.** Pasó a `bin-5.5.1`, el `zoka.exe` sacado del zip firmado.
- **zoka.network.** Ofrece las descargas 5.5.1.
- **Discord.** Aviso `release-551` enviado en inglés y en castellano.
