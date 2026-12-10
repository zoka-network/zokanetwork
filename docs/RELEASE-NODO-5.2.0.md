# Nodo 5.2.0: la mainnet en el código, probada primero en la testnet

**Publicada y activa el 10/12/2026** (`v5.2.0`, Latest). La pidió el usuario
el 10/12/2026 («armarlo y pedirte OK»), después del ensayo general de la
mainnet, y dio el OK para publicarla ese mismo día. No es una
actualización de red: la cadena y el consenso de la testnet no cambian, y la
5.2.0 funciona junto a los nodos 5.1.x.

## Qué trae para la testnet

- **XMRig ya no se cuelga** cuando el nodo rechaza su primer inicio de
  sesión (un nodo recién arrancado, todavía sin pares). El nodo contesta el
  error y cierra la conexión, y XMRig reintenta a los 5 s. Antes se quedaba
  esperando para siempre; en la testnet pasaba cada vez que ZSilent reinicia
  su nodo.
- **Las firmas parciales de la autoridad se juntan aunque un firmante no
  pueda llamar a nadie.** El nodo que llama, además de empujar las suyas, se
  trae las del par (`PARTIALS`) cuando cambió la huella que el par anuncia en
  `HEAD`. Con un nodo 5.1.x, que no anuncia la huella, todo sigue como antes.
- **La guía de direcciones cortas no se llena:** cuando llega al tope borra
  la anotación menos usada (la que hace más tiempo nadie buscó ni volvió a
  publicar) en vez de rechazar las nuevas. Las anotaciones de la 5.1.x reciben
  una hora la primera vez que arranca la 5.2.0.
- **Totales de monedas en el API:** `/supply/total`, `/supply/circulating`
  (lo minado, sin el premine) y `/supply/max`, para CoinGecko y CoinMarketCap.
- **Rotación de claves de la autoridad por altura**, sin reiniciar la cadena
  (`rotations` en el archivo de autoridad; ver
  [CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md)). La autoridad
  de la testnet no cambia.

## La mainnet, todavía cerrada

El código de Zoka Quantic Mainnet viaja en esta versión, pero la red no
existe hasta su génesis:

- perfil `zoka-quantic-mainnet` en `pre-genesis`, sin semillas: `serve` solo
  arranca con `--pre-genesis yes`, para ensayos locales;
- ASERT anclada en el bloque 2 (en la testnet sigue en el génesis, igual que
  siempre);
- direcciones `ZQ…` de 63 caracteres y `ZQKEY…`, y la moneda ZOKA;
- `zoka quantic-pq genesis`, `quantic-pq-node authority-keygen` y el archivo
  de autoridad, vacío hasta la ceremonia de claves.

Manuales: [MAINNET-PROTOCOLO.md](MAINNET-PROTOCOLO.md),
[MAINNET-GENESIS.md](MAINNET-GENESIS.md) y [HOJA-MAINNET.md](HOJA-MAINNET.md).

## Compatibilidad

- Las fichas de bloque nuevas guardan la hora del ancla de la ASERT. Las que
  escribió la 5.1.x no la tienen: la 5.2.0 recorre la cadena una sola vez y
  sigue. Una 5.1.x ignora el dato nuevo, así que se puede volver atrás sin
  borrar nada.
- `PARTIALS` es un pedido nuevo entre nodos; solo se le hace a un nodo que lo
  anuncia.

## Verificación (10/12)

| Verificación | Resultado |
| --- | --- |
| Pruebas del nodo (`cargo test --lib --features quantic-pq`) | 1.131 aprobadas, 10 ignoradas |
| `zoka-light` y `zoka-pq-pool` | 3 y 63 aprobadas (3 ignoradas) |
| La prueba nueva de las parciales, sin el arreglo | falla (vence a los 120 s), como en el ensayo; con el arreglo pasa |
| Testnet de cero con la 5.2.0 | 20.668 bloques validados en 14 min 41 s; el 20.668 igual al de ZokaScan |
| Actualización: 6.000 bloques con la 5.1.6, después la 5.2.0 | siguió hasta el 20.661 sin errores, igual al de la red; aceptó el checkpoint 20.655 |
| Linux 5.2.0 (Debian 11 aislado en WSL) | compilado en 10 min 14 s; pide glibc 2.30; 200 bloques de la testnet con el 200 igual al de la red |
| Firma de `SHA256SUMS.txt` | verificada con la 5.2.0 y con la 5.1.6 (clave `61c2afa5…`) |

## Paquetes locales

| Archivo | SHA-256 |
| --- | --- |
| `zoka.exe` 5.2.0 | `1171dc363aa98c7650a13567e474f0da35e8a3ae765985768b327ef161acbf62` |
| `zokahd.exe` 5.2.0 | `9c8a55912dcbe430e6c12e6e493839d51efc56949aeba32cadbe9e8e5ef79cec` |
| `zoka-5.2.0-linux-x64` | `c8f66c4aad8d9c138a09ab5ca169463b3a9b797a30d3d951b8fcdfa48bf587f1` |
| `zoka-cli-miner-5.2.0-linux-x64.tar.gz` | `d0317103833992aeaf1ab3105a4450f5b8cbe8cfcb37825fba0a18a1431e8f9b` |
| `zoka-cli-miner-5.2.0-windows-x64.zip` | `b0608592bc0f1dfe44fe8cb5b4163bc12ee979c45d55c702806b5e7fd3a1cdc2` |

Los tres archivos de la release, con `SHA256SUMS.txt` y su `.sig`, están en
`target/cli-miner/5.2.0/publish/`.

## Despliegue (pide el OK del usuario)

1. `main` y la etiqueta `v5.2.0` en GitHub y GitLab; la release, primero
   como borrador y después publicada, con los archivos firmados.
2. Los dos VPS (claves 1 y 2) con `scripts\vps-actualizar-binario.ps1`, uno
   por vez.
3. zoka.network: las descargas del nodo apuntan a la 5.2.0 (rama
   `nodo-5.2.0` de zokaweb).
4. La PC (clave 0) toma la 5.2.0 cuando ZSilent la traiga.

## Activación (10/12, con el OK del usuario)

1. **Release publicada, Latest y firmada:**
   - `main` = `6eaca3d1` en GitHub y GitLab, con la etiqueta `v5.2.0`;
   - los tres archivos, `SHA256SUMS.txt` y `.sig`;
   - tamaños iguales a los locales; bajada de vuelta, las sumas y la firma
     verifican, también con la 5.1.6;
   - la 5.1.6 lleva la nota «Superseded».
2. **VPS 1 y 2: de la 5.1.6 a la 5.2.0** con el script. Las dos semillas
   volvieron como autoridad. Después, el checkpoint 20.727 con la punta en
   20.730 (tres abajo, como siempre). El API de ZokaScan dice 5.2.0, y
   `/supply/total`, `/supply/circulating` y `/supply/max` responden.
3. **zoka.network** `1734368`, `main` en GitHub y GitLab. Bundle en vivo
   `index-OvIUmpgw.js`, igual al local, con las descargas del nodo 5.2.0.
4. La PC sigue con ZSilent 5.1.8 (nodo 5.1.6) hasta ZSilent 5.2.0.
