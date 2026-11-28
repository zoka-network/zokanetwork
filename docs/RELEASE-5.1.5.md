# Nodo y minero 5.1.3, ZSilent 5.1.5: no se mina sobre una cadena vieja

**Publicada el 28/11/2026, la misma tarde que la 5.1.2 y la 5.1.4**
([RELEASE-5.1.4.md](RELEASE-5.1.4.md)). No es una actualización de red: la
5.1.3 funciona con los nodos 5.1.0 a 5.1.2, y la cadena y el consenso no
cambian.

## Por qué salió

El usuario pidió probar el minero CLI 5.1.2 «como cualquier usuario», en la PC.
La prueba mostró tres cosas:

- **Trabajo tirado.** El nodo nuevo arrancó de cero y el script lanzó XMRig
  enseguida. Con el nodo en el bloque 64, XMRig minó un «bloque 65» a la
  dificultad de esa punta vieja (`canonical:false`, porque el nodo ya tenía el
  checkpoint 12.090), y en su ventana se veía «new job … height 1, 15, 33…».
- **Dos Stratum en el mismo puerto.** Con el Stratum de ZSilent en
  `0.0.0.0:3333`, el minero abrió el suyo en `127.0.0.1:3333` sin error.
  Windows deja abrir los dos, y XMRig cayó en el del minero.
- **Un error que parecía una falla.** `1-create-wallet` con la billetera ya
  creada mostraba un volcado rojo de PowerShell.

## Qué trae

- **Nodo 5.1.3:** el login del Stratum pide `Peers::ready_to_mine`:
  - alguna sesión con la red;
  - que todos los pares en sesión ya hayan dicho su punta;
  - que ninguno esté más de 2 bloques adelante (`MINING_SYNC_SLACK`).

  Si no, XMRig recibe el motivo y reintenta solo. Regtest queda afuera. La
  autoridad de checkpoints (`confirm_tip`) tiene el mismo hueco entre
  `connected` y el primer `observe`; queda anotado para otra versión.
- **Minero CLI 5.1.3, en Windows y Linux:**
  - espera a que el nodo esté al día mostrando el avance;
  - si el puerto del Stratum está ocupado y no se eligió, usa el siguiente
    libre y lo avisa;
  - en Windows, los errores salen en una línea, y crear o restaurar una
    billetera que ya existe dice cuál es el paso siguiente.
- **ZSilent 5.1.5:** el nodo 5.1.3. La pantalla Stratum dice cuánto le falta
  al nodo («block X of Y») en lugar de «Start XMRig».
- **Prueba de integración `quantic_node_fuzz`:** vuelve a compilar. Desde la
  v4, `transfer()` pide la versión de la prueba.

## Publicado y probado

| Qué | Estado |
| --- | --- |
| Releases | zokanetwork `v5.1.3` = `d4c43a10` y zsilent-core `v5.1.5` = `f47a98c`, Latest, firmadas; bajadas de vuelta, hashes y firmas OK. La 5.1.2 y la 5.1.4 quedaron marcadas «Superseded» |
| zoka.network | `3ea620e`, en vivo (`index-DV181b9z.js`) |
| PC | ZSilent 5.1.5 instalada (15:54). El XMRig del usuario se reconectó solo a los 23 s, con ZSilent bloqueada: 4 aciertos aceptados, ninguno rechazado, nodo en 12.118 de 12.118 |
| Pruebas | `stark_peers`, `stark_stratum` y `stratum` (10, incluida la nueva); ZSilent completas; los dos scripts con casos de `/status` y de puertos |

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `zoka-cli-miner-5.1.3-windows-x64.zip` | `32f8a3cd539c9cc6a4dd3e42ba0fc424408eec52b7b5604390ea84cbc3723f75` |
| `zoka-cli-miner-5.1.3-linux-x64.tar.gz` | `3ec72c41921b5f14d3d18a352f6d24b86721a125ff5e705a3cd27d37ecd9c367` |
| `zoka-5.1.3-linux-x64` | `c691d9b6b313f979b61b7e9e2b1647d3015b9eb875b67fd401b9e44743cda269` |
| `ZSilent-Core-5.1.5.msi` | `f3e5b799975940ce448c6834743fcf78692ff66aaa5d8dbe9e1d8bf0612e296e` |
| `zoka.exe` 5.1.3 | `bbec5ee2a7313caff968567decddca278767179f4766b740dbfb69c3d3bba5cc` |
| `zokahd.exe` 5.1.3 | `1fc41467eb2c2b45f4d8d419711663bb1800722d80db2c70f91400c0a0cb79b5` |

Firmados con la clave de releases `61c2afa5…`.
