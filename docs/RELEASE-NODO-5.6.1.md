# Nodo y ZSilent 5.6.1: envío automático en múltiples transacciones

**Publicada el 27/12/2026** sobre `main` (`7214b3c`), con el OK explícito del
usuario. Resuelve el límite visible del botón `MAX` en wallets con muchas
recompensas de minería (por ejemplo `minero`, con `1.329` notas de ~`12 ZKA`):
en vez de cortar en 8 notas (`~96 ZKA`), la wallet divide automáticamente el
pago en varias transacciones independientes de hasta 8 notas cada una (estilo
`sweep_all` de Monero).

**No cambia el consenso, el protocolo P2P ni el formato de la base.** Las
semillas VPS y el pool siguen en `5.6.0` sin necesidad de reiniciarlos.

## Qué trae

- **Motor (`crates/zoka-pq-pool/src/light.rs`):**
  - Nuevos campos en `LightBalance`: `max_sendable_all_atoms`,
    `max_sendable_all_txs`, `max_sendable_all_fee_atoms`, `spendable_notes`
    (se conserva `max_sendable_atoms` para compatibilidad con callers viejos).
  - `quote_multi`, `plan_multi_for` y `best_chunk_len` (evita sumar notas
    chicas al final de un bloque si suben el padding de la comisión más que su
    propio valor).
- **CLI (`src/quantic/stark_wallet.rs`):**
  - `balance` y `estimate-fee` informan totales multi-tx compatibles hacia atrás.
  - `send` divide automáticamente pagos grandes en bloques disjuntos de hasta 8
    notas, reserva y guarda cada paso en disco antes de enviarlo, y emite líneas
    `ZOKA_PROGRESS` por `stderr` (sin ensuciar el JSON de `stdout`).
- **ZSilent `5.6.1` (testnet `2e160eb` y rama mainnet `dc55279`):**
  - `MAX` usa el saldo completo enviando automáticamente en `N` transacciones.
  - `Amount` y `Review transfer` muestran cantidad de tx automáticas, comisión
    total y aviso cuando supera 16 tx.
  - `SendingPanel` suma anillo y barra lineal animados con porcentaje real paso
    a paso (*Building proof → Broadcasting → Accepted*).

## Verificación

- `zoka-pq-pool` `light::`: **25/25 aprobadas** (incluye
  `multi_tx_send_splits_large_amounts_and_matches_max_sendable_all`).
- `stark_wallet::tests`: **14/14 aprobadas**.
- ZSilent testnet: Gradle JVM completa + E2E (`V2NodeWalletE2ETest`,
  `MultiAddressRestoreE2ETest`, `OnboardingPhraseTest`) aprobadas contra
  `zoka.exe 5.6.1`.
- ZSilent mainnet (`envio-multiple-561-mainnet`): Gradle JVM completa aprobada.
- Linux compilado en Debian 11 chroot (glibc 2.30 máx.).

## Archivos y SHA-256

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` (Windows, zip y MSI `ZSilent-Core-5.6.1.msi`) | `5cceb2843455fd9bff07469038a44cca372f29e581cb28f28f6dd569ecab8250` |
| `zokahd.exe` | `037c6e4e71953a7c19d3e854e15ddee44c2e73d87e95bbb10846c516f9ff4905` |
| `zoka-5.6.1-linux-x64` | `a381d203ee92ef245b740d8d8fe1bd3f30afadc6919d7327b3c06e15cdb6d272` |
| `zoka-cli-miner-5.6.1-linux-x64.tar.gz` | `83b868e2f1c30894ade15e26610ddd6212284057ccdfbb34de4280ab6d85d2f0` |
| `zoka-cli-miner-5.6.1-windows-x64.zip` | `73c02fcb5463d56d85109135365b571aa717b97d3fad72f9f85cc21651201d6e` |
| `ZSilent-Core-5.6.1.msi` | `b0a9879d542e0c3f84e19df0f2b95b086a98ec685b470d6fb8a20add59ac5d34` |

Todas las releases llevan `SHA256SUMS.txt.sig` (`61c2afa5…63ed5c99`) y
`SHA256SUMS.txt.slh-dsa.sig` (`cb389e36…4ac65bc7`), verificadas.

## Publicada (27/12/2026)

- `zokanetwork v5.6.1` (`7214b3c`): https://github.com/zoka-network/zokanetwork/releases/tag/v5.6.1
- `zsilent-core v5.6.1` (`2e160eb`, rama mainnet `dc55279` subida aparte): https://github.com/zoka-network/zsilent-core/releases/tag/v5.6.1
- `zokaweb main` (`8db716f`): `zoka.network` actualizado a `5.6.1` (y `ZKAPriv 4.2.5`).
- `ZSilent Core 5.6.1` instalado en la PC del usuario y abierto vía `explorer.exe`.
- Pendiente opcional: portar el mismo split multi-tx a la billetera web y ZKAPriv.
