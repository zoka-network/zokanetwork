# Nodo 5.6.0: cierres del bug bounty y endurecimiento sin romper la testnet

**Publicada el 27/12/2026** sobre `main` (`8ed4017eaee6058523299d6efe0936f93a920284`),
con el OK explícito del usuario («si todo a release y nueva version y publicar»).
Reúne los cuatro lotes de la auditoría del bug bounty (`bb-consenso`,
`bb-billeteras`, `bb-red`, `bb-pool`), los hallazgos confirmados tras revisar el
export local de Proton Mail y la pausa temporal de nuevos reportes en
`SECURITY.md`.

**No cambia el consenso ni el formato de la base de la testnet.** `5.6.0` sigue
la misma cadena que `5.5.1` y convive con ella. El cambio `ZB-SP2ZJ3` (anchor
cero en coinbase) queda detrás de activación por altura (`mainnet`: bloque 1,
`regtest`: 8, `testnet`: `None` hasta coordinar una altura).

## Qué trae

- **Consenso, cadena y checkpoints:** resurrección de transferencias huérfanas
  tras reorgs fuera de `state.gate`; `ZB-SP2ZJ3` detrás de altura; validación de
  bloques conocidos sobre la copia guardada (`ZQ-05`); rechazo por altura de
  bloques STARK con `validator` en cabecera; seguimiento de checkpoints hacia
  ramas guardadas; poda que conserva el último checkpoint firmado (`ZB-5VHWZ9`);
  y parciales k-de-n endurecidos (sin expulsión entre claves, reverificación al
  contar y bloqueo a la última rama firmada por cada clave).
- **Red P2P, transporte y API pública:** tope `SUBMIT_BLOCK` de 60/min por par;
  límites de sesiones entrantes por endpoint e IP (`ZQ-07b`); lectura del cuerpo
  antes de tomar permiso cripto (`ZQ-07`); conteo de pares entrantes tras el
  handshake (`ZQ-06B`); altura declarada respaldada por bloques; `stream_transport`
  con hellos acotados; `/blocks/stats` fuera de `state.gate`; resúmenes públicos
  sin caché inmutable y exigiendo checkpoint seguido; `stark_mobile::connect_peer`
  con marcadores explícitos (`mark_answered` / `mark_failed`).
- **Mempool, pool y Stratum:** verificación de pruebas en mempool fuera de
  `state.gate` y del lock del pool (`#18/F5`); `credits` conservados para
  bloques `settled` dentro de `MAX_BLOCKS` en reorgs profundos; plantilla inicial
  del pool cede al primer share (`#22`); `drop_unowned_job` en rechazo de login
  concurrente; `refresh_templates` re-chequea `backend.ready()`; descarte de jobs
  viejos al hacer retarget; y endurecimiento `ZQ-09A/C/D` con devolución de slots.
- **Billetera liviana, índice, CLI y tesorería:** `STATE_FORMAT = 6` (lee 4 y 5)
  con error explícito `DEEP_REORG_STALL` sin borrar estado; `check_shape` exige
  forma y comisión válidas bloqueando páginas reagrupadas; rechazo de `u32::MAX`
  y estado ilegible (`ZQ-04B`); retención de pagos tras bloque deshecho (`ZQ-04A`,
  `#24`); merge de dust (`#19`); `fsync` antes de reemplazar archivos (`ZQ-03`);
  `Cursor.checkpoints` en `stark_txindex`; `stark_treasury::add_page` atómica;
  `ZQ-06f` en watch-only JSON-RPC; opciones estrictas en CLI (`ZB-ZDTY6M`,
  manteniendo `--peer`); `restore --addresses N` y `show-view-key --index N`
  (`ZQ-12`).
- **Seguridad operativa y gobernanza:** permisos `0600`/`0700` en Unix
  (`ZB-RPWP1W`); `zoka release verify` más estricto; tercera firma
  `SHA256SUMS.txt.slh-dsa.sig` (SLH-DSA-SHA2-128s); y `SECURITY.md` con pausa
  temporal de envíos y pago en 3 cuotas para montos mayores a 3.000 ZOKA.

## Compatibilidad y vuelta atrás

- Paso directo desde `5.5.1`, sin migración de base.
- Para volver a `5.5.1`, alcanza con restaurar `/usr/local/bin/zoka-5.5.1` y
  `/usr/local/bin/zoka-pool.5.5.1`.

## Archivos y SHA-256

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` (Windows, dentro del zip y de `ZSilent-Core-5.6.0.msi`) | `d18ae99a4155ec6615063291148c7334e639faec855abe4c45eefe77330dcfac` |
| `zokahd.exe` (Windows, dentro de `ZSilent-Core-5.6.0.msi`) | `ed07e4281c4db0c25075de7ebff927faf0a21b24a30732a80a0eb4cf018146f1` |
| `zoka-5.6.0-linux-x64` (Debian 11 chroot, glibc 2.30) | `f54b37ae25d0a5061d635c89fcf4d6a3b61cd4ef060e2a7c56e5983111c36642` |
| `zoka-cli-miner-5.6.0-linux-x64.tar.gz` | `c1e839bee75cec867677e42f3f46094aba169bc96564a6cfe10fb9e2946dcd70` |
| `zoka-cli-miner-5.6.0-windows-x64.zip` | `4c88808054b96021bedcc4aa556e345051471005df7ccbf613605446f9015d22` |
| `ZSilent-Core-5.6.0.msi` | `7f2da6ec422e7f7bca9ab6bf60033d6d88872a95a3a9187459b954a8482b115e` |
| `ZKAPriv-4.2.5.apk` (`versionCode = 30`) | `70aff1fc4052f90c95d9649d69dd585c00597662b7d581c4b29868598c804e4c` |

Todas las releases llevan `SHA256SUMS.txt.sig` (Ed25519 + ML-DSA-65, clave
`61c2afa5…63ed5c99`) y `SHA256SUMS.txt.slh-dsa.sig` (SLH-DSA-SHA2-128s, clave
`cb389e36…4ac65bc7`), verificadas con `zoka release verify --all` y
`release-slh-dsa.ps1 -Verificar`.

## Publicada (27/12/2026)

- **GitHub y GitLab (`main` + etiquetas):**
  - `zokanetwork` `v5.6.0` (`8ed4017e`): https://github.com/zoka-network/zokanetwork/releases/tag/v5.6.0
  - `zsilent-core` `v5.6.0` (`aeb5144`, rama `arreglos-bb-zsilent-mainnet` aparte): https://github.com/zoka-network/zsilent-core/releases/tag/v5.6.0
  - `zkapriv` `v4.2.5` (`9cc66b8`): https://github.com/zoka-network/zkapriv/releases/tag/v4.2.5
  - `zokawallet` `main` (`5fc7427`) y `zokaweb` `main` (`a253e56`).
- **VPS 1 (`13.140.206.10`, `vmi3724164`):** actualizado de `5.5.1` a `5.6.0`,
  `active`, `checkpoint_authority: true`, `followed: true` (altura `33136`),
  respaldo en `/usr/local/bin/zoka-5.5.1`.
- **VPS 2 (`13.140.206.11`, `vmi3724165`):** actualizado de `5.5.1` a `5.6.0`,
  `active`, `checkpoint_authority: true`, `followed: true` (altura `33138`),
  respaldo en `/usr/local/bin/zoka-5.5.1`.
- **Pool del VPS 2 (`zoka-pool.service`):** actualizado de `5.5.1` a `5.6.0`
  (`blocks_found: 1605`, altura `33141`, respaldo en `/usr/local/bin/zoka-pool.5.5.1`).
- **Sitios en Cloudflare Pages:**
  - `wallet.zoka.network` (`zokawallet`): desplegado (`b33c82c3`), WASM `81b1aa96…54e3` verificado en `/SHA256SUMS.txt`.
  - `zoka.network` (`zokaweb`): desplegado (`8bead40a`), con descargas `5.6.0`/`4.2.5` y pausa del bug bounty; los 4 enlaces de descarga responden `206`.
- **Pendiente del usuario:** no se pisó el ZSilent instalado en la PC (autoridad
  firmante 0); queda publicar el aviso en Discord (borrador en inglés ya
  entregado) y resolver las atribuciones de pago en privado en
  `tablero-mainnet/bug-bounty-candidatos-2612.md`.
