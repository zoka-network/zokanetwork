# Zoka Quantic node API

The HTTP API a Zoka Quantic node serves: chain status, blocks, supply, mining
figures, payment lookups and the published treasury. This page is for people
who integrate Zoka: listing and price sites, mining calculators and pool
lists, explorers and wallets.

**Exchanges** should not depend on this public API. They run their own node
and the wallet RPC from the exchange kit, which handles deposits, confirmations
and withdrawals: see [EXCHANGE-INTEGRATION.md](EXCHANGE-INTEGRATION.md).

## Where it is

| Network | Public API |
|---|---|
| Zoka Quantic Mainnet | announced at launch |
| Zoka Quantic Testnet | `https://api.zokascan.cc` |

Any node serves the same API on its own machine:

```text
zoka quantic-pq-node serve --network mainnet \
  --db ./zoka/node/db --identity ./zoka/node/node.identity \
  --public-api 127.0.0.1:9181 --tx-index yes
```

- `--public-api` serves the read-only routes below, plus the two `POST`
  routes wallets use, on a loopback port that a tunnel or proxy can publish.
- `--tx-index yes` lets `/transactions/{txid}` find a payment at any height
  (see [Payments](#payments)).
- `--treasury FILE` serves `/treasury` and the treasury-aware circulating
  supply (see [Treasury](#treasury)).

`GET /` lists every route with one line about it.

## Conventions

- **Format.** JSON unless a route says plain text. Field names never change
  meaning; new fields may appear, so ignore the ones you do not know.
- **Amounts.** In atoms, as integers: 1 coin = 1,000,000 atoms (6
  decimals). Fields that end in `_zka` give the same amount in coins, as a
  string with six decimals. The coin is ZOKA on the mainnet and ZKA on the
  testnet; `/status` names it in `ticker`.
- **Heights.** Block 1 is the genesis block, which issues the premine. Hashes
  and transaction ids are 64 lowercase hex characters.
- **Errors.** A status code and `{"error": "…"}` with a sentence that says
  what happened.
  - `400`: the request is malformed.
  - `404`: there is no such thing.
  - `429`: too many requests; retry after the `Retry-After` seconds.
  - `503`: not ready yet (for example, the treasury's first read); retry in a
    minute.
- **Caching.** Responses carry `Cache-Control`. Please poll supply and mining
  figures at most once a minute: they change once per block (every 120 s on
  average).
- **Limits.** A public node answers about 20 requests a second across all
  clients, with bursts of 40, and one scan page a second. Heavy users should
  run their own node.

## Supply (for listing and price sites)

| Route | Answer |
|---|---|
| `GET /supply/total` | Coins issued so far, plain text, e.g. `5274548.000000` |
| `GET /supply/circulating` | Circulating coins, plain text |
| `GET /supply/max` | `23000000`, plain text |
| `GET /supply` | All of the above in JSON, in atoms and coins |

**Circulating supply** is what has been issued minus what the treasury wallets
hold, read with their published view keys (see [Treasury](#treasury)). When
the treasury pays someone, those coins start to circulate. A node without a
treasury file counts everything issued except the premine.

The total and the maximum are fixed by the protocol:

- 5,000,000 in block 1 (the premine);
- 12 per block for blocks 2 to 1,051,201;
- 6 per block to block 1,948,801;
- then fees only.

There is no rich list and there cannot be one: every payment is shielded, and
no address balance is public. The only public balances are the treasury's.

```json
GET /supply
{"height":22880,"issued_atoms":5274548000000,"issued_zka":"5274548.000000",
 "circulating_atoms":274548000000,"circulating_zka":"274548.000000",
 "circulating_height":22877,"treasury":true,
 "max_supply_atoms":23000000000000,"max_supply_zka":"23000000.000000",
 "next_block_subsidy_atoms":12000000,"premine_atoms":5000000000000,
 "atoms_per_zka":1000000}
```

`circulating_atoms` is `null` while a node with a treasury reads it for the
first time.

## Mining (for calculators and pool lists)

`GET /mining` gives what profitability calculators and pool lists need, in
one answer:

```json
{"chain_id":"zoka-quantic-mainnet","ticker":"ZOKA","decimals":6,
 "algorithm":"RandomX","xmrig_algo":"rx/0","pow_algorithm":"zoka-randomx-v1",
 "height":1997,"last_block_timestamp":1803150000,
 "target_block_secs":120,"difficulty":65536,"difficulty_bits":16,
 "network_hashrate_hps":561,"average_block_secs":118.4,"window_blocks":180,
 "block_reward_atoms":12000000,"block_reward":"12.000000",
 "coinbase_maturity_blocks":60}
```

| Field | Meaning |
|---|---|
| `difficulty` | Expected hashes for the next block: the figure calculators divide by |
| `difficulty_bits` | The same, rounded down to bits, as wallets show it |
| `network_hashrate_hps` | Measured: the work of the last `window_blocks` blocks (180, six hours) over the time they took |
| `average_block_secs` | Their average time |
| `window_blocks` | Blocks measured. The measure starts at block 3, since block 1 is mined before the opening and block 2 at it; until then the two figures above are `null` |
| `block_reward_atoms` | What the next block issues; fees go to the miner on top |
| `coinbase_maturity_blocks` | Blocks before a mined reward can be spent |

Miners use stock XMRig (`rx/0`) against a node's Stratum server. Difficulty
follows ASERT with a one-hour half-life on the testnet and a 30-minute one on
the mainnet.

## Chain

| Route | Answer |
|---|---|
| `GET /status` | Tip height and hash, issued supply, next difficulty, peers, node version |
| `GET /blocks/recent?count=N` | The latest N block summaries (N ≤ 25) |
| `GET /blocks/{height}/summary` | One canonical block and its transactions, without proofs |
| `GET /blocks/hash/{hash}/summary` | One stored block by hash |
| `GET /blocks/stats?count=N&before=H` | Time, interval, difficulty and size of up to 720 blocks |
| `GET /checkpoint` | The latest checkpoint signed by the network's authority |
| `GET /network/history` | Peers and network work every 5 minutes for 24 hours |

A **checkpoint** is final: a node never reorganizes below it. A block is
final once a checkpoint covers it, usually within one block. Exchanges credit
deposits on that rule (see the exchange kit).

## Payments

`GET /transactions/{txid}` says where a payment is:

```json
{"txid":"…","status":"pending"}
{"txid":"…","status":"confirmed","height":22850,"block_hash":"…","confirmations":31}
```

- A node with `--tx-index yes` finds a payment at **any height**.
- Without the index, the node searches its mempool and its last 720 blocks (a
  day). The `404` message says how far it looked.
- The answer says where a payment is, never who paid whom or how much.

`POST /transactions` relays a proven payment (postcard,
`application/octet-stream`) to the node's mempool and its peers. Wallets build
and prove payments; this route only carries them.

## Addresses

| Route | Answer |
|---|---|
| `GET /address/{short}` | The full address behind a short one, if this node's directory has it |
| `POST /address` | Publishes a full address and its work stamp, so its short form resolves |

## Treasury

`GET /treasury` lists the treasury wallets the team publishes with their full
view keys. For each wallet it gives:

- label and note;
- address and full view key;
- balance, received, sent and change;
- the latest movements.

The answer also gives the totals: held by the treasury, issued and
circulating. It is read 3 blocks under the tip.

Anyone can check it: paste a view key into a wallet or into the explorer's
My wallet page. A view key shows payments and balance but cannot spend. A
network without a published treasury answers `404`.

## Wallet scanning

`GET /scan?from=H&count=N` and `GET /scan2?from=H&count=N` serve up to 100
blocks of encrypted outputs in postcard. Every visitor downloads the same
pages, and the node learns nothing about whose wallet reads them. They are
meant for Zoka's wallet code (the WebAssembly scanner, the phone engine), not
for direct parsing.

## What the API never shows

Who paid whom, amounts and balances are not on the chain in the clear, so no
route can show them. The exception is a wallet whose owner publishes its view
key, as the treasury does.
