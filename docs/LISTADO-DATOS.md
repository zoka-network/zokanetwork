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
