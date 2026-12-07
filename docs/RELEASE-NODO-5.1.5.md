# Nodo y minero 5.1.5: la billetera para exchanges, al día con la red

**Publicada el 7/12/2026** (tag `v5.1.5`, commit `a2e2f637`, Latest en
[GitHub](https://github.com/zoka-network/zokanetwork/releases/tag/v5.1.5)).
La pidió el usuario después de que los agentes que construyen su exchange de
prueba (Bitnex, en la PC) conectaran Zoka con el kit de la 5.1.1 y encontraran
diez cosas para mejorar. ZSilent 5.1.7, publicada el mismo día, trae este nodo
([RELEASE-5.1.7.md](RELEASE-5.1.7.md), y «Choque de puertos» abajo). No es una actualización de
red: la 5.1.5 funciona con los nodos 5.1.0 a 5.1.4, y la cadena y el consenso no
cambian.

## Qué trae

- **`synced` dice la verdad.** Antes solo comparaba la billetera con su propio
  nodo: un nodo atrasado respondía `synced: true` con saldos viejos. Se vio en
  vivo en Bitnex: «9740 of 9740: in sync» con la red en el 17.960.
  - El nodo agrega a `GET /status` `in_step` y `network_height`, con la misma
    regla del Stratum (`NodeState::in_step`, que ahora usan los dos).
  - El servidor de la billetera los lee en cada vuelta. `get_info` suma
    `network_height`, `node_in_step` y `not_synced_reason`, y `transfer`
    responde `-32001` mientras el nodo no va al paso.
  - Con un nodo 5.1.4 juzga con `peers.best_height`, igual que el nodo.
- **`-32006` para un retiro que no existe.** Antes era el `-32602` de
  parámetros mal escritos.
- **`--password-file` y `--rpc-token-file`**, para correrlo como servicio.
  `--password-file` sirve también para el resto de la billetera de línea de
  comandos.
- **Montos también como texto en ZKA:** cada campo `…_atoms` viene además como
  `…_zka` (`"1.500000"`). Los enteros siguen y son exactos en JavaScript.
- **`consolidate`:** junta hasta 8 de las notas más chicas en una (un pago a sí
  misma, con la segunda salida vacía). Sin eso, un exchange con muchos
  depósitos chicos no puede pagar un retiro grande, porque un pago gasta 8 notas
  como mucho. Lo arma `LightWallet::plan_merge` en el motor.
- **Modo solo depósitos:** `--view-key-env` o `--view-key-file` con la clave de
  vista de entrada, sin billetera ni contraseña.
  - Da las mismas direcciones de depósito y los mismos depósitos, con el mismo
    `deposit_id`.
  - Se niega a pagar con `-32007`.
  - Lee `/scan` y vuelve a leer lo que está sobre el último checkpoint por si
    la cadena se reorganiza (`IncomingViewer::rewind`).
- **La guía para exchanges** ([EXCHANGE-INTEGRATION.md](EXCHANGE-INTEGRATION.md))
  explica todo eso y suma un registro de cambios del servidor.

## Bitnex

- Su nodo pasó del puerto 9140, el de ZSilent, al **9170**, así pueden estar
  abiertos los dos.
- Su adaptador toma `-32006` como «no existe ese retiro». Con la 5.1.4 solo
  cuenta ese mensaje dentro del `-32602`: antes, cualquier parámetro mal escrito
  se leía como retiro inexistente.
- Corre la 5.1.5 publicada desde `.data/zoka/bin-5.1.5` (el lanzador la toma por
  defecto). El `zoka.exe` es el mismo, byte a byte, que el que se probó antes de
  publicar.

## Choque de puertos con ZSilent (6 y 7/12)

El nodo que bajó Bitnex arrancó con la API en el 9140, el mismo de ZSilent.
ZSilent encontró el puerto ocupado, tomó ese nodo ajeno como propio y se quedó
mostrando su altura, que estaba atrasada. Pasó la noche sin alcanzar la red.
Arreglo inmediato: el nodo de Bitnex pasó al 9170 y el usuario reinició
ZSilent, que volvió al día (bloque 18.312, 4 pares de salida y 4 de entrada,
checkpoint 18.300 seguido). Arreglo de fondo, publicado el mismo día:
**ZSilent 5.1.7**, que con el 9140 ocupado levanta su propio nodo en otro puerto
libre, nunca adopta uno ajeno y avisa en pantalla.

## Publicado y probado

| Qué | Estado |
| --- | --- |
| Release `v5.1.5` | Latest, firmada (`SHA256SUMS.txt.sig`, clave `61c2afa5…`); bajada de nuevo y verificada con `zoka release verify`; la 5.1.4 quedó marcada «Superseded» |
| zoka.network | enlaces de descarga en la 5.1.5 (`NODE_VERSION`), desplegada |
| Prueba en vivo, billetera completa | `network_height`, `node_in_step`, `_zka`, `-32006`, `-32602`, `consolidate` sin nada que juntar, token incorrecto = 401 |
| Prueba en vivo, solo depósitos | mismas direcciones y depósitos; los métodos que pagan dan `-32007` |
| Nodo nuevo atrasado | `synced: false` con «block 65 of 18309»; `transfer` da `-32001` |
| Bitnex | nodo 5.1.5 en el 9170 con `in_step: true`; billetera «18316 of 18316, checkpoint 18300: in sync» |

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `zoka-cli-miner-5.1.5-windows-x64.zip` | `bf7fac52316b2129638cc874cb085ae69ed25da86bb40ef2256df53f9c157cc6` |
| `zoka-cli-miner-5.1.5-linux-x64.tar.gz` | `18dcb7989fef15a5f98c67fd3f1e1692d0cc4f8c6587d5d35f4e920ba5833446` |
| `zoka-5.1.5-linux-x64` | `5aa2eab53ec2d7ed2ba68f89c7779aa88bb8d06278fcfe41d8d773e9106c0dae` |
| `zoka.exe` (dentro del zip) | `07b3d02b953cd6184376450975770e88a32d7d5faab7373294c1d3b81cdcf041` |
