# Vectores de direcciones de la mainnet

Creado el 12/12/2026, antes del génesis. Es la tabla con la que se comprueba
que toda billetera de Zoka Quantic Mainnet deriva lo mismo de la misma frase:

- el nodo y `quantic-pq-wallet` (ZSilent y el RPC de los exchanges);
- la línea de comandos;
- ZKAPriv;
- la billetera web;
- cualquier billetera de terceros.

Las frases son los vectores públicos de BIP-39. **Cualquiera puede gastar lo
que se mande a estas direcciones: nunca son para fondos reales.**

La tabla está también en el código, en `zoka-pq-pool` (`src/vectors.rs`). Las
pruebas de cada implementación la comparan contra lo que derivan, y la del
nodo comprueba además que este documento tenga los mismos valores.

## La derivación

1. **La frase se limpia:** minúsculas y un espacio entre palabras, sin
   importar cómo se escribió o pegó (`wallet::normalize_phrase`). El teclado
   del teléfono pone en mayúscula la primera palabra, y la frase sigue siendo
   la misma.
2. **BIP-39 en inglés, 24 palabras.** Se usan los 256 bits de entropía como
   semilla, sin PBKDF2 ni contraseña.
3. **La cuenta:** `Account::from_seed(semilla, 1, 0)`, con red 1 (la mainnet)
   e índice 0 (la dirección principal).
4. **La dirección completa** `ZQKEY…` tiene 1.761 caracteres. Por su largo, la
   tabla da su comienzo y el SHA-256 de su texto.
5. **La dirección pública** `ZQ…` tiene 63 caracteres. Se arma con:
   - versión 1;
   - el resumen `ZokaPQShort2____` del texto de la completa;
   - el código de cliente en 8 bytes, big-endian;
   - un control de 4 bytes.

   Con código 0 es la de la billetera. Con un código desde 1 es una
   dirección de depósito.
6. **El Zoka ID** ([ZOKA-ID.md](ZOKA-ID.md)) se calcula sobre la dirección
   pública tal como se escribe, con su código.

## Los códigos de cliente

| Código | Por qué está |
| --- | --- |
| 1 | El primero que acepta la mainnet (el 0 es la billetera) |
| 9007199254740993 | 2⁵³ + 1: un número de JavaScript pierde el último dígito |
| 9223372036854775808 | 2⁶³: un `Long` de Kotlin o Java se vuelve negativo |
| 18446744073709551615 | 2⁶⁴ − 1: el más grande |

Una app que guarda el código en un número con signo o en un `Number` de
JavaScript falla con alguno de los tres últimos. El código viaja como texto
decimal (`integratedTag` en la web, `tag` en el RPC).

## Vector 1: entropía 00…00

```text
Frase:     abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art
Entropía:  0000000000000000000000000000000000000000000000000000000000000000
ZQKEY:     ZQKEY2BusTnxmmdUUYfApjss… (1.761 caracteres)
SHA-256:   a70874c71727b8d9bff9457e36ba33378fed2e0bcb80fa669309194d44ebd467
Dirección: ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1hQq28fFc2szSjcuVB
Zoka ID:   A753-AB9F-4F4B-2708-19E3
```

| Código | Dirección de depósito | Zoka ID |
| --- | --- | --- |
| 1 | `ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1hQq28fFc2szfK7zob` | `7B6E-AF86-4446-90B0-A382` |
| 9007199254740993 | `ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1hQxxNfSUG9Q531Ne6` | `C77F-714D-AA4B-6074-9C1E` |
| 9223372036854775808 | `ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1jpvfMy6QErQW1Frng` | `5B30-904D-5442-F6E6-5EF9` |
| 18446744073709551615 | `ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1nF2JbGwCSppLdUCtR` | `7499-0A72-74B9-11A8-CE46` |

## Vector 2: entropía 80…80

```text
Frase:     letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless
Entropía:  8080808080808080808080808080808080808080808080808080808080808080
ZQKEY:     ZQKEY2Bs7Ykm2EPKH9L3cEmf… (1.761 caracteres)
SHA-256:   e144a7ce7f9de43e590752f9d68975ee3b4a65b059862652978b0c279d7171e6
Dirección: ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKrUkLuaTegzpZnPYDF
Zoka ID:   BB60-6679-AF37-B9BD-3F14
```

| Código | Dirección de depósito | Zoka ID |
| --- | --- | --- |
| 1 | `ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKrUkLuaTegzpfn8vGY` | `D67C-2A7A-0D45-1B1C-5D07` |
| 9007199254740993 | `ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKrUtH9aeWvGECWS9Up` | `59C0-25D3-E943-9251-A551` |
| 9223372036854775808 | `ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKttqz8tJStyEXLnfj4` | `81F2-B28A-B0FD-DFDC-7042` |
| 18446744073709551615 | `ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKwJwdNC9F6weSRwZoZ` | `402B-7DE1-A3E3-5FFC-03F1` |

## Vector 3: entropía ff…ff

```text
Frase:     zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote
Entropía:  ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff
ZQKEY:     ZQKEY2BpCgGXKqrRciow1UbW… (1.761 caracteres)
SHA-256:   01c518ad563d3164378939a1904cbddbdc66f8be67e9668dce2dfe37a1236ac7
Dirección: ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCBL2S8nKyR6Qc6NtLg
Zoka ID:   4EDC-A5B2-3A15-A1ED-F090
```

| Código | Dirección de depósito | Zoka ID |
| --- | --- | --- |
| 1 | `ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCBL2S8nKyR6Qk2Uupr` | `14B9-A5F5-ECD8-3FF6-9083` |
| 9007199254740993 | `ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCBLANNnWqeMpFy3HyH` | `A396-C303-FA76-6686-C560` |
| 9223372036854775808 | `ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCDk85N6Amd4peVfm1Y` | `20E5-D7A8-2DA0-C4C2-8198` |
| 18446744073709551615 | `ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCGADibQ1Zq3EUwqyy5` | `648B-2FAC-C80E-20BD-994F` |

## Dónde se prueba

| Implementación | Prueba |
| --- | --- |
| `zoka-pq-pool` (de la semilla en adelante) | `vectors::tests::the_mainnet_launch_vectors_from_the_seed` |
| El nodo, ZSilent y el RPC (desde la frase, con mayúsculas, espacios y saltos de línea) | `quantic::stark_wallet::tests::the_mainnet_launch_vectors_from_the_phrase` |
| La billetera web (el WASM, desde la frase) | `tests::los_vectores_de_la_mainnet` en `zoka-pq-wallet-wasm` |
| La billetera web como la página (WalletCore de una build de la mainnet) | `src/core/mainnet-vectors.test.ts` en `zokawallet` |
| ZSilent Mainnet (onboarding + `quantic-pq-wallet restore`) | `MainnetVectorsE2ETest` en `zsilent-core`, con `ZSILENT_ZOKA_BIN` |
| La frase por stdin en varias líneas (CLI) | `quantic::stark_cli::tests::the_phrase_on_stdin_may_come_on_several_lines` |
| Las apps restaurando la misma frase, con el binario publicado | Fase 3 de [HOJA-MAINNET.md](HOJA-MAINNET.md), 17/12: CLI, RPC, web y ZSilent |

ZKAPriv lee la frase con la misma función (`normalize_phrase`) y deriva con el
mismo `Account::from_seed`. En el ensayo se comprueba en el teléfono.
