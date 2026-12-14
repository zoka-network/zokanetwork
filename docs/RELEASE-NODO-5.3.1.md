# Nodo 5.3.1: los arreglos de la prueba de carga

**Armada el 14/12/2026, publicada con el OK del usuario** («si dale con todo
eso»). Sale de `main` (la 5.3.0 publicada) con los seis commits de código de
la prueba de carga del 13/12 (el informe, `docs/PRUEBA-CARGA-2026-12-13.md`,
está en la rama `prueba-carga-1312`). El resto de esa rama, trabajo para la
mainnet, **no** entra: sigue en sus ramas.

**No cambia el consenso.** La 5.3.1 sigue la misma cadena que la 5.3.0 y
convive con ella. El bloque 25.000 pide la 5.3.0 o más nueva, así que la
5.3.1 también sirve. Sigue una base de la 5.3.0 sin tocarla.

## Qué trae

| Commit en `nodo-5.3.1` | Original | Qué hace |
| --- | --- | --- |
| `524e3ed8` | `6b7f56bc` (Codex) | API local con cola para lo pesado y permisos propios para lo liviano; la billetera y el RPC reintentan con los mismos bytes y no liberan notas a ciegas; `POST /transactions` repetido da 200 |
| `df4d021f` | `9f4f5ff8` | el empuje no sube lo que el par ya tiene; el pedido trae 16 por ciclo |
| `db0a39dd` | `9c6bbea6` | un pago nuevo despierta las sesiones y sale en menos de un segundo |
| `e4100932` | `aea6d1a7` | el nodo guarda la página de escaneo de cada bloque bajo su hash |
| `21747d46` | `10fde676` | la billetera prueba las salidas en todos los núcleos |
| `07f08088` | `f8ad2005` | lejos de la punta, la billetera hashea el árbol de notas una vez por tanda |
| `27557f14` | — | versión 5.3.1 |

Dos commits chocaron con código que esa rama traía antes y se resolvieron a
mano: `db0a39dd` (solo el campo nuevo de `NodeState`) y `e4100932`
(`scan_page` pasa a usar `scan_page_of`). Contra `prueba-carga-1312`, los
archivos de la billetera, del pool y de `stark_net` quedan idénticos;
`stark_api` y `stark_node` difieren solo en lo que no entra.

## Verificación

| Verificación | Resultado |
| --- | --- |
| Pruebas completas del nodo (`cargo test --release --features quantic-pq --lib`) | 1.146 aprobadas, 10 ignoradas (las mismas que en la 5.3.0) |
| `zoka-pq-pool` (release) | 73 aprobadas, 3 ignoradas |
| ZSilent 5.3.1 con este nodo (Gradle) | 114 aprobadas, con las de punta a punta |
| Linux 5.3.1 (Debian 11 aislado en WSL) | compilado en 14 min desde `27557f14`; pide glibc 2.30; sincronizó 1.400 bloques en 4 min y el 1.400 tiene el hash de ZokaScan (`5f640cfe…`) |
| Firmas | las dos listas de sumas, firmadas con la clave `61c2afa5…`, verifican con la 5.3.1 y con la 5.3.0 |
| Prueba de carga (rama `prueba-carga-1312`, mismo código) | 32 de 32 pagos a la vez; primera lectura de una billetera nueva en 6,0 s |

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` 5.3.1 | `33a4051b2c41a58fd02d9e8d3dc8ce1f9ed8fd1c874e39ee059fab3fd00a8066` |
| `zokahd.exe` 5.3.1 | `f2e667e90e26f790c5411b6729fe891b7fbe5e640fe2460d277630624ea8ccd6` |
| `zoka-5.3.1-linux-x64` | `3adee291cc4725a7a7720c33c6244880edc6d4f25b0f1b0829c18a37087b4e60` |
| `zoka-cli-miner-5.3.1-linux-x64.tar.gz` | `f8127e092f368edd1e5f02586f1c943b9e73ad677bb05c0bb80bff420a6db82a` |
| `zoka-cli-miner-5.3.1-windows-x64.zip` | `998b6ea74cbf2eba59cf8d7131c4b37dad930acdc7a1915ded73e92b26427932` |
| `ZSilent-Core-5.3.1.msi` | `c21f673d0c996ad3015c74e6b2a49ef4dddda88fc989d8e5dba9d812b129cd7f` |

Paquetes en `target/cli-miner/5.3.1/publish/` y, el de ZSilent, en
`C:\tmp\zoka-wt\zsilent-531\build\release\5.3.1\publish\`.

## Despliegue

1. `main` y la etiqueta `v5.3.1` en GitHub y GitLab; la release, primero
   como borrador y después publicada como la última, con las sumas firmadas.
   La 5.3.0 lleva la nota «Superseded».
2. Los dos VPS con `scripts\vps-actualizar-binario.ps1`, de a uno.
3. ZSilent 5.3.1 (`release-5.3.1` de zsilent-core).
4. zoka.network, rama `nodo-5.3.1` de zokaweb: descargas en la 5.3.1.
5. El nodo de Bitnex, a `bin-5.3.1`.
6. Aviso de Discord: borrador, lo manda el usuario.

La PC no se toca: sigue con ZSilent 5.3.0 (instalar pide un pedido aparte).
