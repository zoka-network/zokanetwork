# Nodo 5.4.0: la línea de la mainnet llega a la testnet

**Armada el 15/12/2026** en la rama `nodo-5.4.0`, bajo la autorización general
del usuario del 14/12 (publicar la testnet, Discord y los textos de la
mainnet). Sale de `mainnet-integracion`: la línea de la mainnet (fases 1 y 2
del mapa de `HOJA-MAINNET.md`, decisiones D11 a D14) unida a la 5.3.1, más
dos arreglos nuevos de la prueba de carga.

**No cambia el consenso de la testnet.** La 5.4.0 sigue la misma cadena que
la 5.3.0 y la 5.3.1 y convive con ellas. El bloque 25.000 (el primer coinbase
de varias salidas) pide la 5.3.0 o más nueva: la 5.4.0 sirve igual.

## Qué trae para la testnet

- **Reenvío de pagos entre pares** (`460e2be3`). Antes de subir cada pago,
  el nodo vuelve a leer la lista del par y no sube lo que el par ya recibió
  por otro lado. La lista (`MEMPOOL`) se contesta sin esperar un permiso de
  trabajo. En la ráfaga 6 de la prueba de carga (32 pagos a la vez), el VPS
  tuvo los 32 pagos 11,7 s después del nodo de la casa; con la 5.3.1, 25,9 s.
- **Páginas de escaneo justas en la API pública** (`7fe4129c`). Antes, todas
  las billeteras compartían una página por segundo: la primera lectura de la
  billetera web tardaba ~4 min y ZKAPriv recibía 429. Ahora las páginas
  (`/scan`, `/scan2`) tienen cupo propio:
  - 12 por segundo entre todos, con ráfagas de 36;
  - 6 por segundo por cliente, con ráfagas de 24, así que una billetera
    ocupada no frena a las demás;
  - las búsquedas de pagos (`/transactions/…`), 1 por segundo con ráfagas
    de 10.
- **`GET /mining`**, para calculadoras y listas de pools: la dificultad, el
  hashrate de los últimos 180 bloques, la recompensa y el tiempo de bloque.
- **`GET /treasury`** muestra las billeteras publicadas de la tesorería, con
  su clave de vista. En la testnet no hay tesorería y contesta 404.
- **`--tx-index`** (opcional): un índice de dónde está cada pago, para que el
  soporte de un exchange o el explorador encuentren un pago de cualquier
  altura. Sin la opción, el nodo no escribe nada nuevo en su base.
- **Minero por línea de comandos:** el mismo script sirve para las dos
  redes. Sin el archivo `network` al lado sigue siendo la testnet, con los
  mismos puertos y carpetas de siempre.
- **Documentos:**
  - la referencia de la API para integradores (`docs/API.md`);
  - la guía de los operadores de la autoridad (`docs/AUTHORITY-OPERATOR.md`);
  - la guía de revisión para el equipo y los usuarios (`docs/EXTERNAL-REVIEW.md`);
  - la guía para exchanges, con el índice de pagos;
  - el informe de la prueba de carga (`docs/PRUEBA-CARGA-2026-12-13.md`).

## La mainnet, todavía cerrada

El binario trae la mainnet «antes del génesis», como desde la 5.2.0: no la
abre sin `--pre-genesis yes`, y el hash del génesis y la hora de apertura se
fijan el día L. Lo que cambió para ella y no toca a la testnet:

- **D14:** la ASERT de la mainnet usa una vida media de 30 minutos y acepta
  bloques hasta 30 minutos adelantados al reloj del nodo. La testnet sigue con
  1 hora y 2 horas.
- **Hora de apertura:** el bloque 2 de la mainnet no puede fecharse antes de
  la apertura que lleva el binario.
- **Tesorería a la vista y autoridad de 4 de 6**, con la apertura de 2 de 3 a
  4 de 6 por altura.

## Compatibilidad

- La base de datos es la misma. Se puede volver a la 5.3.1 sin tocar nada.
- ZSilent 5.4.0 lleva este nodo.
- ZKAPriv 4.2.1, que pide hasta 10 páginas por llamada, sale **después** de
  que las semillas estén en la 5.4.0: con los cupos de la 5.3.1 recibiría 429.

## Verificación (15/12)

| Verificación | Resultado |
| --- | --- |
| Pruebas completas del nodo (`cargo test --release --features quantic-pq --lib`) | 1.154 aprobadas, 1 fallida y 10 ignoradas. La fallida era una prueba del respaldo de la autoridad que fallaba 1 vez cada 256: alteraba un byte que a veces ya tenía ese valor. Arreglada en `39857624`; vuelta a correr, pasa |
| `zoka-pq-pool` (release) | 73 aprobadas, 4 ignoradas (la nueva de la prueba angosta se corre a mano) |
| ZSilent 5.4.0 con este nodo (Gradle, `--rerun`) | 114 aprobadas. Las de punta a punta del nodo y de Tor corrieron con la 5.4.0; la de Tor llegó a la testnet solo por la .onion en 57 s |
| Nodo 5.4.0 contra la testnet, en la PC | se puso al día desde el 23.713 (428 bloques) en un par de minutos, sigue los checkpoints y anduvo una hora con un solo timeout; `GET /mining` responde y `GET /treasury` da 404 (la testnet no tiene tesorería) |
| Linux 5.4.0 (Debian 11 aislado en WSL) | compilado en 14 min desde `39857624`; pide glibc 2.30; sincronizó 1.288 bloques en 4 min, y su bloque 1.000 tiene el hash de ZokaScan (`ab6d6d0f…`) |
| Firmas | las dos listas de sumas, firmadas con la clave `61c2afa5…`, verifican |
| Prueba de carga (ráfaga 6, mismo código de reenvío) | 32 de 32 pagos a la vez; el VPS tuvo los 32 a los 11,7 s del nodo de la casa (25,9 s con la 5.3.1) |
| Prueba de carga (ráfaga 7, ya publicada y con las semillas en la 5.4.0) | 32 de 32; el VPS tuvo los 32 a los 18,7 s del nodo de la casa, con la CPU más cargada. Con las dos medidas, las releases dicen «entre 12 y 19 s, contra 26 s» |
| API pública con las semillas en la 5.4.0 | 20 páginas de `/scan2` pedidas a la vez: las 20 con 200, en 4,3 s |

El binario de Windows sale de `34cf9ba9` y el de Linux de `39857624`. Entre
los dos solo cambia el código de esa prueba, que no entra en el binario.

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` 5.4.0 | `62ade51514a55eaa4f115cf884c57446d5051650f0a884b1aee667a0c3e1924d` |
| `zokahd.exe` 5.4.0 | `66c5534060e80985ba04f27ad2d82692a570cdacac370672d8b01483af926a42` |
| `zoka-5.4.0-linux-x64` | `882baa5e0bc4f9d1d15a078c216888f238b63548403e69201384d913351833c1` |
| `zoka-cli-miner-5.4.0-linux-x64.tar.gz` | `58bcb7df989f2d1be03bf2bb78d9caa67db1385afe3fc16f95cbf4026b3017ab` |
| `zoka-cli-miner-5.4.0-windows-x64.zip` | `100a6aa6632789140ef7c6d25d9928a11023e1d4208b7df110dbe3d913f1216e` |
| `ZSilent-Core-5.4.0.msi` | `4f50985cf00abccc673ec59f923e35ba92a21905563a1f43699c54ad32bcf7bc` |

## Paquetes

- Los del nodo, en `target/cli-miner/5.4.0/publish/` del repo principal.
- Los binarios de Windows, en `target/release-5.4.0/windows/`.
- El de ZSilent, en `C:\tmp\zoka-wt\zsilent-531\build\release\5.4.0\publish\`.

## Despliegue

1. `main` y la etiqueta `v5.4.0` en GitHub y GitLab. La release se crea
   primero como borrador y después se publica como la última, con las sumas
   firmadas. La 5.3.1 lleva la nota «Superseded».
2. Los dos VPS, de a uno, con `scripts\vps-actualizar-binario.ps1`.
3. ZSilent 5.4.0 (rama `release-5.4.0` de zsilent-core).
4. zoka.network: las descargas en la 5.4.0.
5. El nodo de Bitnex, a `bin-5.4.0`.
6. Aviso de Discord.
7. Ráfaga 7 de la prueba de carga, con las semillas en la 5.4.0.

## Publicada (15/12)

- `main` `cb4d77ad` y la etiqueta `v5.4.0` en GitHub y GitLab. Release
  Latest a las 10:16; la 5.3.1 lleva la nota «Superseded». Las sumas bajadas
  de la release verifican con la firma.
- Los dos VPS en la 5.4.0 desde las 10:18, de vuelta como autoridad; la
  anterior quedó en `/usr/local/bin/zoka-5.3.1`.
- ZSilent 5.4.0 publicada (zsilent-core `main` `52ada4d`, Latest).
- zoka.network `9c0c5d7`: descargas en la 5.4.0 (bundle `index-BqOYpDrE.js`).
- Bitnex `ca92b7e`: su nodo en `bin-5.4.0`, el `zoka.exe` sacado del zip
  firmado de la release.
- Aviso de Discord enviado (`release-540`).
- La PC sigue con ZSilent 5.3.1 hasta verificar el bloque 25.000.
