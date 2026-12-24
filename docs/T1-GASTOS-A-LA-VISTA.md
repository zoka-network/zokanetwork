# T1: la clave de vista de la mainnet ve todos los gastos

Decidido el 23/12/2026: la opción A de T1
([REVISION-FINAL-MAINNET.md](REVISION-FINAL-MAINNET.md#t1-alto-de-diseño-la-tesorería-a-la-vista-no-ve-los-gastos-no-declarados)),
el arreglo de fondo, antes del génesis.

## El problema

Una clave de vista completa veía un gasto de su billetera solo si quien
gastaba sellaba el sobre `outgoing` con la clave de salida de la billetera.
El nullifier de una nota era `H(clave de gasto ‖ rho)` y la clave de vista no
tiene la clave de gasto, así que no podía reconocerlo en la cadena. Una
billetera modificada podía gastar la tesorería y `/treasury`, la página
Tesorería y el circulante seguían mostrando el saldo completo.

## El arreglo

En la mainnet el nullifier sale de una **clave de nullifier** que viaja en la
clave de vista completa, como el `nk` de Sapling:

```text
nk = H(NULLIFIER_KEY, clave de gasto)       dominio 8
nf = H(KEYED_NULLIFIER, nk ‖ rho)           dominio 9
```

- **El circuito (prueba versión 5)** es el de la versión 4 con un trabajo más
  por entrada: calcula `nk` desde la misma clave que prueba
  `owner = H(OWNER, clave)`, y el nullifier desde `nk`. La transcripción
  empieza en `ZOKA QUANTIC transfer proof v5`, así que una prueba v5 nunca
  pasa por v4 ni al revés.
- **Gastar sigue pidiendo la clave de gasto.** `nk` es un hash de ella y no
  sirve para probar `owner`.
- **Una nota tiene un solo nullifier.** `nk` sale de la clave y la clave de
  `owner` (resistencia a colisiones), así que no hay dos formas de gastar la
  misma nota.
- **Las direcciones no cambian.** `owner` sigue siendo `H(OWNER, clave)`: las
  `ZQ…`, las `ZQKEY…`, los vectores dorados y el Zoka ID son los mismos.
- **La clave de vista completa de la mainnet** (`zqview2…`) pasa a la versión
  2 del contenido: la de antes más los 64 bytes de `nk`. Con ella, el lector
  (`scan::Viewer::add_page2`) calcula el nullifier de cada nota que recibió y
  la ve irse en las páginas con nullifiers (`/scan2`), haya o no sobre
  `outgoing`. Cada gasto dice si se declaró (`declared`).
- **La clave de vista entrante** (`zqviewin2…`) no lleva `nk`: sigue sin ver
  gastos, como antes.

## Solo en la mainnet

La testnet no cambia: sigue en la prueba v4 y con `H(clave ‖ rho)`. Una
cadena que ya tiene notas gastadas con un nullifier no puede pasar al otro
sin que cada una se pueda gastar de nuevo con el nullifier nuevo: sería doble
gasto. La mainnet no tiene historia, así que arranca con la versión 5 desde
el bloque 1 y nunca acepta otra (`ledger::proof_version_allowed`).

- `model::keyed_nullifiers(red)`: solo la mainnet (red 1).
- `transfer::proof_fits_network`: v3 y v4 nunca en la mainnet, v5 solo ahí.
  Lo controlan la prueba, la verificación y el libro mayor.
- Las claves de vista de la testnet siguen en la versión 1: las publicadas
  siguen andando.

## Qué cambia en cada lugar

| Lugar | Cambio |
| --- | --- |
| `zoka-pq-pool` | dominios 8 y 9, `SpendKey::nullifier_key`, `Note::keyed_nullifier`, el programa con `keyed`, `PROOF_V5`, la regla por red, la clave de vista v2 y `Viewer::add_page2` |
| El nodo | la tesorería lee `/scan2` y publica `sees_every_spend` y `declared` en `/treasury` |
| ZokaScan | el lector WASM (`zoka-pq-scan-wasm`) lee `/scan2` con una clave completa de la mainnet (`Scanner::pages`) |
| La billetera web, ZKAPriv y ZSilent | nada propio: usan el crate del pool, así que el nullifier y la clave de vista salen solos; se recompilan el WASM, el motor del teléfono y el `zoka.exe` |
| Exchanges | nada: el RPC usa la clave de vista entrante |

## Lo que cuesta

Un trabajo de hash más por nota que entra, y las mismas filas: la prueba
pesa y tarda lo mismo que la versión 4 (`what_each_version_costs`, release,
en la PC, 23/12):

| Forma | v4: bytes | v5: bytes | v4: probar / verificar | v5: probar / verificar |
| --- | ---: | ---: | ---: | ---: |
| 2 → 2 | 738.890 | 736.631 | 0,95 s / 122 ms | 0,96 s / 122 ms |
| 4 → 2 | 736.266 | 735.975 | 1,47 s / 139 ms | 1,54 s / 149 ms |
| 8 → 2 | 800.232 | 795.793 | 5,31 s / 191 ms | 5,23 s / 193 ms |

La clave de vista completa de la mainnet pasa de 130 a 194 bytes de
contenido (unos 270 caracteres en vez de 185).

## Pruebas

- El circuito v5 en las tres formas (2, 4 y 8 notas), celda por celda y con
  el barrido de registros de `mutations` (el mismo que la v4), y un circuito
  sin el trabajo de `nk` que el barrido tiene que atrapar.
- La v5 solo verifica como v5 y solo en la mainnet; la mainnet no prueba con
  v3 ni v4.
- El libro mayor de la mainnet: un pago del premine en el bloque 2 con
  nullifier `H(nk ‖ rho)`, y el mismo gasto otra vez rechazado.
- El lector: un gasto de la tesorería sin sobre `outgoing` se ve, con
  `declared: false`, y el saldo da exacto.
- Lo mismo sobre un libro mayor de verdad: un pago v5 hecho con
  `transaction::transfer_undeclared` (sin nada para la clave de salida) es
  válido, y la clave de vista completa lo ve con `declared: false`
  (`an_undeclared_mainnet_payment_is_valid_and_its_view_key_sees_it`).

### El gasto no declarado del ensayo

Para probarlo en una cadena real, `quantic-pq-wallet send` acepta
`--undeclared`: el pago sale sin sobre para la clave de salida de la propia
billetera, como lo armaría un software modificado. Vale **solo en la mainnet
y solo mientras el binario no tiene el génesis**, igual que las variables de
la autoridad del ensayo. En la testnet, en regtest o con el génesis fijo, se
rechaza (`an_undeclared_payment_is_only_for_a_mainnet_rehearsal`). No
aparece en la ayuda.

```text
zoka quantic-pq-wallet send --network mainnet --dir <carpeta> --name comunidad --password-file <archivo> --to <ZQ…> --amount 7 --undeclared
```

Después, la página Tesorería del explorador del ensayo tiene que mostrar ese
pago como «Undeclared», con el monto exacto.
- El ensayo 4 de la mainnet en los VPS con los binarios nuevos: ZSilent
  Mainnet, ZKAPriv Mainnet, la billetera web, Bitnex y la tesorería con un
  gasto no declarado a propósito.
