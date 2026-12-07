# Nodo y minero 5.1.5: la billetera para exchanges, al día con la red

**Armada el 7/12/2026, sin publicar.** La pidió el usuario después de que los
agentes que construyen su exchange de prueba (Bitnex, en la PC) conectaran Zoka
con el kit de la 5.1.1 y encontraran diez cosas para mejorar. ZSilent no cambia
(sigue la 5.1.6 con el nodo 5.1.4). No es una actualización de red: la 5.1.5
funciona con los nodos 5.1.0 a 5.1.4, y la cadena y el consenso no cambian.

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
