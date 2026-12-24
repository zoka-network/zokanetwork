# Datos para los sitios de precios y aviso a Blockspot

Preparado el 10/12/2026 para la etapa 6 de [HOJA-MAINNET.md](HOJA-MAINNET.md).
Lo manda el usuario; nada de esto se envió.

- **CoinGecko y CoinMarketCap** no listan una testnet: el formulario se llena
  con la mainnet en línea. Los campos de abajo son los que piden los dos.
  Las direcciones de la mainnet ya están decididas: el API en
  api.zoka.network (18/12), el explorador en explorer.zoka.network y la
  billetera web en app.zoka.network (23/12).
- **Blockspot** ya lista «Zoka Quantic (ZKA)». El borrador le avisa que ZKA
  es la moneda de la testnet y que la de la mainnet se llama ZOKA. Se puede
  mandar ya o con el lanzamiento: decide el usuario.

Los números salen del código y de [MAINNET-PROTOCOLO.md](MAINNET-PROTOCOLO.md).
El circulante es lo minado, sin el premine, que se informa aparte como
reserva (decisión del 10/12).

## Ficha para los formularios (en inglés)

Lo que dice, en castellano: nombre, ticker, tipo de cadena, algoritmo,
privacidad, suministro, cómo se emite, qué cuenta como circulante y con qué
direcciones se consulta, los enlaces oficiales y el contacto.

```text
Project name:        Zoka Quantic
Ticker:              ZOKA (the testnet coin is ZKA and has no value)
Chain:               Own layer-1 blockchain, proof of work
Algorithm:           RandomX (rx/0), mined with stock XMRig; 120-second blocks, ASERT difficulty
Privacy:             Every payment is shielded: no amounts or addresses on the chain
Post-quantum:        STARK proofs (hash-based), X-Wing note encryption (ML-KEM-768 + X25519),
                     checkpoints signed with Ed25519 and ML-DSA-65
Decimals:            6 (1 ZOKA = 1,000,000 atoms)
Max supply:          23,000,000 ZOKA (fixed)
Premine:             5,000,000 ZOKA in block 1: Development 2,500,000 (500,000 free at launch,
                     2,000,000 released in 24 monthly steps), Liquidity 1,500,000,
                     Community 1,000,000. The treasury wallets' full view keys are public:
                     anyone can read their balance and movements (https://explorer.zoka.network/treasury)
Emission:            12 ZOKA per block for blocks 2 to 1,051,201 (about 4 years),
                     then 6 ZOKA per block to block 1,948,801 (about 3.4 years), then fees only
Circulating supply:  Issued coins minus what the treasury wallets hold
Supply endpoints:    https://api.zoka.network/supply/total        issued so far, in ZOKA, plain text
                     https://api.zoka.network/supply/circulating  issued minus what the treasury holds
                     https://api.zoka.network/treasury            the treasury wallets, as JSON
Mining API:          https://api.zoka.network/mining  difficulty, hashrate, block reward and block time
API reference:       https://github.com/zoka-network/zokanetwork/blob/main/docs/API.md
                     https://api.zoka.network/supply/max          23000000
Mainnet launch:      Q1 2027 (exact date announced a week before)
Website:             https://zoka.network
Explorer:            https://explorer.zoka.network  (testnet: https://zokascan.cc)
Whitepaper:          https://zoka.network/ZOKA_Quantic_Whitepaper.pdf
Source code:         https://github.com/zoka-network (mirror: https://gitlab.com/zokanetwork)
Wallets:             ZSilent (Windows), ZKAPriv (Android), web wallet (https://app.zoka.network;
                     testnet: https://wallet.zoka.network)
X:                   https://x.com/zokanetwork
Discord:             https://discord.gg/uZRPcNb3m7
Contact:             zokanetwork@proton.me
```

Calendario de desbloqueos, para los formularios que lo piden (CoinMarketCap,
CoinGecko). No lo leen de nuestra API: se declara en el formulario de alta o de
actualización, y el circulante (`/supply/circulating`) lo refleja solo a
medida que pasa:

```text
Token unlocks (all from the premine of block 1; mining emission is separate)
At launch (block 2):  500,000 ZOKA  Development, released to the team's operations wallet
Monthly, 24 times:     83,333.33 ZOKA  Development, on the same day of each month after launch
                       (the last step completes 2,000,000)
Liquidity:          1,500,000 ZOKA  released as it is used for exchange markets; no fixed dates
Community:          1,000,000 ZOKA  released as it is paid out (bug rewards, grants); no fixed dates
Until released, these coins sit in the treasury wallets, whose view keys are
public; the circulating supply leaves them out.
Live check: https://explorer.zoka.network/treasury and https://api.zoka.network/supply/circulating
```

Antes de mandarla:

- Las direcciones ya son las de la mainnet. Antes de mandarla, abrir
  https://explorer.zoka.network/treasury para ver que responde.
- Confirmar que los tres `/supply/…` contestan en la mainnet. En la testnet ya
  andan, por ejemplo <https://api.zokascan.cc/supply/circulating>.
- El premine: los formularios preguntan a quién va y si está bloqueado. Desde
  el 13/12 (D10 y D11 de HOJA-MAINNET) la ficha da el reparto y la tesorería a
  la vista. La página de tokenomics y los papers ya lo dicen en la rama
  `tesoreria` de zokaweb (13/12); hay que publicarlos antes de mandar la
  ficha (fase 5, con OK).

## Mensaje para Blockspot (en inglés)

Lo que dice, en castellano: que listan «Zoka Quantic (ZKA)»; que ZKA es la
moneda de la testnet y no tiene valor; que la mainnet sale con la moneda ZOKA
en el primer trimestre de 2027, con la fecha exacta anunciada una semana antes; que cuando
salga les mandamos el ticker, el suministro, el
explorador y las direcciones del API; y pide que, mientras tanto, la ficha
diga que es la testnet.

```text
Subject: Zoka Quantic: ZKA is the testnet coin, the mainnet coin will be ZOKA

Hello Blockspot team,

You list Zoka Quantic as "Zoka Quantic (ZKA)". Thank you for including us.

ZKA is the coin of our testnet, and testnet coins have no value. The mainnet
will launch with its own coin, ZOKA, from a new genesis in the first quarter of 2027. We
will announce the exact date a week before.

When the mainnet launches we will send you its ticker, supply figures, explorer
and API endpoints (total, circulating and max supply). Until then, could the
listing say that ZKA is the testnet coin?

Website: https://zoka.network
Contact: zokanetwork@proton.me

Best regards,
The Zoka team
```

## Mensaje para SafeTrade (en inglés)

Escrito el 23/12/2026; reemplaza el borrador del 27/11, que todavía hablaba de
la mainnet en el cuarto trimestre de 2027 y de una revisión externa. Lo manda
el usuario desde `zokanetwork@proton.me`, por su formulario de listado o por
correo, cuando se anuncie el día L (una semana antes). Los dos lugares
marcados con corchetes se llenan ese día.

Lo que dice, en castellano: que la mainnet sale en el primer trimestre de 2027
con la moneda ZOKA y la fecha exacta anunciada una semana antes; que la
integración es la misma que probaron en la testnet, con `--network mainnet`;
las tres cosas que cambian para su código (direcciones `ZQ…` de 63 caracteres
que mezclan mayúsculas y minúsculas, la de depósito también es `ZQ…`, y la
completa `ZQKEY…` de unos 1.760 caracteres); la finalidad, las comisiones,
las releases firmadas y la tesorería a la vista; y pide la fecha en que
pueden abrir los depósitos y qué necesitan de nosotros.

```text
Subject: Zoka Quantic Mainnet: ZOKA launches on [DATE], integration details

Hello SafeTrade team,

Zoka Quantic Mainnet launches on [DATE AND TIME UTC], with its own coin, ZOKA.
It is the network we agreed to list at its launch; the testnet coin, ZKA, stays
a test coin with no value.

The integration is the one you can test on the testnet today: your own node
(zoka quantic-pq-node) and our wallet server next to it (zoka
quantic-pq-wallet-rpc, JSON-RPC 2.0), with --network mainnet. Nothing depends
on our servers. Three things differ, and code written for the testnet should
check them:

- Addresses are ZQ..., always 63 characters, base58 with upper and lower case:
  never change their case.
- Deposit addresses are ZQ... too, with the customer code inside, so
  customers cannot forget a memo. validate_address tells a deposit address
  from a wallet's own.
- A customer may paste the long form, ZQKEY... (about 1,760 characters), to
  withdraw to it: a withdrawal field capped at a few hundred characters
  refuses it.

Finality: 120-second blocks. Two of three team keys sign a checkpoint for
every block once three more are on top of it, so a payment is finalized about
six minutes after its first block. Within six months a checkpoint needs four
of six keys, three of them outside the team, from a height announced in
advance. Fees are fixed per withdrawal: 0.0002, 0.0004 or 0.0008 ZOKA.
1 ZOKA = 1,000,000 atoms.

Supply: 23,000,000 ZOKA at most. 5,000,000 are a premine in block 1, held in
three treasury wallets whose view keys are public; the circulating supply
leaves them out.

Links:
- Integration guide, mainnet section: https://github.com/zoka-network/zokanetwork/blob/main/docs/EXCHANGE-INTEGRATION.md#9-on-the-mainnet
- Release and its verification: [RELEASE LINK] and https://github.com/zoka-network/zokanetwork/blob/main/docs/release-verification.md
- Explorer: https://explorer.zoka.network
- Public API: https://api.zoka.network (total: /supply/total, circulating: /supply/circulating, max: /supply/max)
- Treasury: https://explorer.zoka.network/treasury

Could you tell us when you could open ZOKA deposits, and what else you need
from us?

Best regards,
The Zoka team
zokanetwork@proton.me
```

Antes de mandarlo:

- Llenar la fecha y el enlace de la release.
- Abrir los enlaces y ver que respondan en la mainnet.
- El de la testnet (`safetrade-mensaje.md`, del 27/11) no se manda más.
