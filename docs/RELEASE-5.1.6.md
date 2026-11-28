# Nodo y minero 5.1.4, ZSilent 5.1.6: lista de pares y autoridad más prudente

**Publicada el 28/11/2026 a la noche**, después de la 5.1.3 / 5.1.5
([RELEASE-5.1.5.md](RELEASE-5.1.5.md)). El usuario pidió terminar todo lo
pendiente («hace todo ahora solo»). No es una actualización de red: la 5.1.4
funciona con los nodos 5.1.0 a 5.1.3.

## Qué trae

- **`GET /peers`**, solo en la API local: la pública responde 404 y no nombra a
  quien se conecta. Lista:
  - las sesiones salientes, con la punta que informó cada par;
  - las entrantes ya autenticadas (las registra `stark_net.rs` con
    `Peers::inbound_session`);
  - las que todavía están en el handshake.

  Las semillas salen con su etiqueta del manifiesto compilado (`seed_labels`).
- **`confirm_tip`**, igual que `ready_to_mine` en la 5.1.3: la autoridad no firma
  mientras algún par en sesión no dijo su punta.
- **ZSilent 5.1.6:** la tabla de pares (sección Node) muestra el id, la sesión
  (OUT o IN) y quién es: «Zoka · seed2 · tip N» o «Not Zoka». Con un nodo
  anterior a la 5.1.4 sigue mostrando solo los números.

## Publicado y probado

| Qué | Estado |
| --- | --- |
| Releases | zokanetwork `v5.1.4` = `4480cc64` y zsilent-core `v5.1.6` = `b1ce8d8`, Latest, firmadas; bajadas de vuelta, hashes y firmas OK. La 5.1.3 y la 5.1.5 quedaron marcadas «Superseded» |
| VPS | seed2 (.10) y seed3 (.11) pasaron de 5.1.1 a 5.1.4 con `scripts/vps-actualizar-binario.ps1`; las dos volvieron como autoridad. La 5.1.1 quedó en `/usr/local/bin/zoka-5.1.1` |
| API pública | `node_version` 5.1.4; `/peers` da 404 |
| `/peers` en seed3 | seed1, seed2 y dos nodos que no son semillas: el minero CLI de la PC y uno de afuera |
| PC | ZSilent 5.1.6 instalada (20:09). Su `/peers`: seed2, seed3, el minero CLI de la misma PC (`60091479c2`) y un nodo de afuera (`ee939796f1`) |
| zoka.network | `a271bff`, en vivo (`index-Ba2E0jKt.js`) |
| Minero CLI 5.1.3 (prueba de usuario en la PC) | Arrancó de cero a las 16:26 y en el 3334, porque el 3333 era de ZSilent. Mostró el avance de la cadena y arrancó XMRig a las 17:19, recién al día. A las 19:27 llevaba 71 bloques y 999 aciertos |
| Pruebas | nodo: 20 de `stark_peers`, `stark_api` y `stark_stratum`; ZSilent: todas, con la tabla nueva en la captura |

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `zoka-cli-miner-5.1.4-windows-x64.zip` | `d149fbad75bd4937d0bd0eed0e7bdb2de90549c112a56dcc6d2129d080470e67` |
| `zoka-cli-miner-5.1.4-linux-x64.tar.gz` | `0f7b95ff20f2c886b547c800ff74c11fc7c61a0cc9895308ae6e9346cbf1e77a` |
| `zoka-5.1.4-linux-x64` | `009810c68498480a71b843c6a678078fd1a42e5e1fb21d859be2d039735813c1` |
| `ZSilent-Core-5.1.6.msi` | `5ad17c69e3fb665dd66020336bc3d3034e358262675645978f8f03352a3e9650` |
| `zoka.exe` 5.1.4 | `d43a9b9f25aa3a89426afa261992d52790cf8112252375abd24890aaf9a1da9e` |
| `zokahd.exe` 5.1.4 | `b41cf38dbc8e647ea1d202cd4cac6cd49f234927f7b4a0b6526b48255beceb9d` |

Firmados con la clave de releases `61c2afa5…`.
