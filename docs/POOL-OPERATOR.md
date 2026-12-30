# Running a pool without custody

A Zoka node can run a mining pool: `zoka quantic-pq-node serve --pool`. Every
block the pool finds pays its miners **in its own coinbase**, so the pool never
holds anybody's coins. There is no balance to withdraw and no hot wallet to
steal. What the node keeps is an account of who brought how much work and how
much each was paid.

```text
XMRig (address A, rig-1) ─┐
XMRig (address A, rig-2) ─┼──▶ node: serve --pool --stratum 0.0.0.0:3333 ──▶ network
XMRig (address B)        ─┘         │
                                    └─▶ coinbase of each pool block:
                                        A 7.31 · B 4.57 · fee 0.12
```

- **It is a mode of the node, not another program.** The Stratum server that
  every node has (XMRig, `rx/0`) gets a share account per address and one job
  for every miner. The code is in the node: anybody can run a pool.
- **It does not touch consensus.** A pool block is an ordinary block whose
  coinbase has several outputs (up to 64; on the mainnet from block 2, on the
  testnet from block 25,000).
- **Each miner checks its own payments.** The chain does not show whom a
  coinbase pays: the pool's API publishes each block's split, and each miner
  sees its payments in its own wallet.

Design and decisions: [QUANTIC-POOL-DE-MINERIA.md](QUANTIC-POOL-DE-MINERIA.md)
(in Spanish, section of 17/12/2026).

## 1. How the reward is split

The pool uses **PPLNS with a credit account**:

1. **Shares.** XMRig sends shares easier than a block. Each connection has its
   own difficulty (*vardiff*), adjusted for about one share every 15 seconds.
   Each share adds its difficulty to the address it logged in with.
2. **The window.** The latest shares that add up to `--pool-window` times the
   network's difficulty (2 by default: about two blocks of work).
3. **The credit.** When a pool block is on the canonical chain, its reward
   (subsidy plus transaction fees, less the pool's fee) is credited to the
   miners of the window it was found with, in proportion to their work.
4. **The payment.** Each block template pays what every miner will be owed
   once that block is credited (its credit plus its part of the block), the
   largest first, up to `--pool-max-outputs` outputs (the fee is one of them).
   - **While there is an output for each miner,** every block pays each one
     exactly what it is owed. There is no minimum for a miner that is mining.
   - **A miner that stopped** and is owed `--pool-min-payout` or more goes
     first, in full, because no later block credits it. A smaller balance
     waits until a block has an output and reward to spare.
   - **With more miners than outputs,** the ones owed the most are paid, and
     the others are ahead of them in the next blocks. A coinbase must pay its
     whole reward, so what is left goes in equal parts to the miners that
     block pays. It stays in the account as an **advance** (a negative
     credit), which they work off in the next blocks.
   - **If the reward does not cover them all** (someone left with an advance),
     each gets the same fraction of what it is owed.
5. **The debit.** When the block with those payments is canonical, what it
   paid is debited. If it is orphaned, nothing is: the pool reviews its recent
   blocks at every new tip, and a block that leaves the chain undoes its
   credit and its debit (and does them again if it comes back).
6. **Maturity.** Coinbase outputs can be spent 60 blocks later, like any block
   reward.

A block credits exactly what it pays, so the credits of all miners add up to
zero: what some are owed, others were advanced. Nobody is left out by the
output limit: whoever does not fit in a block keeps adding up, and comes ahead
of the others in one of the next.

> Before node `5.6.3` the advance went to the heaviest miners of the window by
> weight, whatever they already owed. With more miners than outputs, a big one
> was paid the part of the small ones that did not fit, and could leave with
> it. **Update the pool's node before it has more miners than outputs.** The
> account carries over as it is: the next blocks settle what it had.

## 2. What you need

- **A server, not a home PC.** Miners connect to the Stratum port over TCP,
  so it needs a public IP and an open port. Read your provider's terms first:
  some forbid mining on their servers, and while a pool does not mine, ask in
  writing before you run one there.
- **Memory.** A mainnet node uses about 400 MB; with the Stratum and many
  miners count on more than 1 GB. The node checks every share with RandomX
  (about 70 hashes a second for 1,000 miners).
- **A synchronized node.** The Stratum gives no work while the node is behind
  its peers (`GET /status` shows `in_step`).
- **The fee address**, if you charge a fee: a full or short address of the
  chain. A short one must already be in the node's directory (publish it with
  the wallet), and a deposit address with a customer code does not work (a
  block reward carries no memo).

## 3. Starting the pool

```sh
zoka quantic-pq-node serve --db /var/lib/zoka/mainnet --identity /var/lib/zoka/id.json \
  --network mainnet --stratum 0.0.0.0:3333 \
  --pool --pool-fee 1 --pool-fee-to ZQ... \
  --pool-stratum stratum.pool.example.org:3333 \
  --public-api 127.0.0.1:9181
```

| Option | Default | What it does |
| --- | --- | --- |
| `--pool` | off | Pool mode. Needs `--stratum`; not with `--share-to` or `--mine-to`. `--pool yes`/`no` also work. |
| `--pool-fee PERCENT` | `0` | The pool's fee, with up to two decimals, at most 10. Above 0 it needs `--pool-fee-to`. |
| `--pool-fee-to ADDRESS` | none | Who the fee pays: a full or short address of the chain. |
| `--pool-min-payout COINS` | `0.1` | What a miner that stopped must be owed to be paid ahead of the others, with up to six decimals (at most 1000). It does not hold back a miner that is mining. It was `1` before node `5.6.3`. |
| `--pool-max-outputs N` | `16` | Outputs of a pool block, the fee's included: 1 to 64 (at least 2 with a fee). Each output is about 2.6 KB that every light wallet proves when it scans. |
| `--pool-window N` | `2` | The window, in network difficulties: 1 to 16. |
| `--pool-stratum HOST:PORT` | the `--stratum` bind | What `/pool/stats` tells miners to point XMRig at. |

The pool starts at block 2: block 1 is the genesis, which pays the premine.
Before a chain's coinbase upgrade a block has one output, so it pays one miner
and no fee (the testnet has the upgrade since block 25,000).

### Limits and protections

- At most 1,024 Stratum connections, and **16 from one IP** (one /64 for
  IPv6). A farm behind one IP uses [xmrig-proxy](XMRIG-PROXY.md) and logs in
  with one address.
- A connection that sends **10 or more invalid shares**, more than half of
  its good ones, is cut. Late shares of a job a new block replaced do not
  count as invalid.
- Repeated shares, shares of unknown jobs, a result that does not match the
  node's own hash and logins with a deposit address are refused, as in solo
  mining.
- **Not defended:** a miner who withholds the blocks it finds (*block
  withholding*) can only be seen as bad luck. This is true of every pool.

## 4. What miners do

```sh
xmrig -o stratum.pool.example.org:3333 -a rx/0 -u ADDRESS -p WORKER
```

- `-u` is the wallet's address, full or short. The short one (`ZQ…` on the
  mainnet, `zqtest2…` on the testnet) works when the pool's node knows it:
  ZSilent, ZKAPriv and the web wallet publish it.
- The worker's name comes from `--rig-id` or, without it, from the password
  (`-p`). XMRig's default password `x` is shown as `default`. Names keep
  letters, digits, `.`, `_` and `-`, up to 32.
- A login that is not an address is refused: the pool pays the address you
  log in with.
- **Privacy.** Logging in tells the pool which address mines from which IP,
  and anybody who looks that address up on the pool's web sees its work. Mine
  to a wallet used only for mining; XMRig can also connect through Tor
  (`-x 127.0.0.1:9050`).

## 5. The API

The pool answers on the node's local API and on its public API
(`--public-api`, for a tunnel). The public one has the same limits as the
explorer's reads (20 requests a second for everybody together, 40 at once) and
caches each answer for 10 seconds (`/pool/history` for 60). Amounts are atoms
(1 coin = 1,000,000) as integers, large difficulties are decimal strings,
times are Unix seconds, fractions go from 0 to 1.

```text
GET /pool/stats
{ "network": "testnet" | "mainnet", "coin": "ZKA" | "ZOKA",
  "atoms_per_coin": u64, "height": u64,
  "network_difficulty": "…", "network_hashrate": f64,
  "pool_hashrate": f64, "pool_share_of_network": f64,
  "miners": u32, "workers": u32,
  "fee_percent": f64, "min_payout_atoms": u64, "max_outputs": u32,
  "window_difficulty": "…", "blocks_found": u64,
  "last_block": { "height": u64, "hash": "…", "time": u64 } | null,
  "stratum": "stratum.pool.example.org:3333", "updated": u64,
  "round_effort": f64, "blocks_24h": u32,
  "pool_hashrate_24h": f64, "history_step_secs": u32 }

GET /pool/blocks?limit=50&before=<height>
{ "blocks": [ { "height": u64, "hash": "…", "time": u64,
    "reward_atoms": u64, "fee_atoms": u64, "payments": u32,
    "paid_atoms": u64, "confirmations": u64,
    "status": "pending" | "mature" | "orphaned",
    "effort": f64 | null } ] }

GET /pool/history?range=24h|7d
{ "range": "24h" | "7d", "step_secs": 300 | 3600,
  "points": [ { "time": u64, "pool_hashrate": f64,
    "network_hashrate": f64, "network_difficulty": "…",
    "miners": u32, "workers": u32 } ] }

GET /pool/miner/<full or short address>
{ "address": "ZQ…", "hashrate": f64, "hashrate_1h": f64,
  "workers": [ { "name": "…", "hashrate": f64, "last_share": u64,
    "accepted": u64, "rejected": u64, "stale": u64, "online": bool } ],
  "window_difficulty": "…", "window_fraction": f64,
  "credit_atoms": i64, "paid_atoms": u64,
  "payments": [ { "height": u64, "hash": "…", "atoms": u64,
    "status": "pending" | "mature" | "orphaned" } ],
  "shares_since": u64,
  "history": [ { "time": u64, "hashrate": f64 } ],
  "maturing_atoms": u64, "mature_atoms": u64 }
```

- Units: `pool_share_of_network` and `window_fraction` are fractions from 0
  to 1 (not percentages; the first divides two estimates, so the node caps
  it at 1); `fee_percent` is a percentage (1 = 1 %).
- **Effort.** `round_effort` is the work of the accepted shares since the
  pool's last block (orphans included: a found block ends a round) over the
  network's difficulty now: 1.0 is one block of work, 0 without shares. A
  block's `effort` is the work between the pool's block before it and this
  one over the network's difficulty of its job. It is `null` for the blocks
  found by a release that did not count rounds, and for the first block after
  upgrading if the window did not reach back to the block before (then
  `round_effort` is a lower bound until that block).
- `blocks_24h` counts the pool's blocks on the canonical chain whose time is
  in the last 24 hours (orphans do not count, unlike `blocks_found`).
- `pool_hashrate_24h` is the average of the chart's points of the last 24
  hours (of those there are, if the node ran less or was down for a while);
  before the first point, the pool's shares over the last hour.
- **The chart** (`/pool/history`). Without `range`, `24h`; any other value
  answers 400. `24h`: a point at every multiple of 300 seconds of the clock,
  up to 288; `pool_hashrate` is the pool's shares over the 300 seconds before
  `time`, `network_hashrate` and `network_difficulty` what the next block
  needed at `time`, `miners` and `workers` who was connected. `7d`: the
  average of every complete hour, up to 168, at the end of the hour (`time`
  T averages the points in (T − 3600, T]; the counts are rounded). Oldest
  first. A timer takes the points, not the shares; while the node is down
  there are none (a gap, not zeros).
- **Workers.** `accepted`, `rejected` (invalid: low difficulty, a result that
  does not match, a repeated share) and `stale` (a job a new block had
  replaced, not the miner's fault) count since `shares_since`, when the node
  started. `online` is a share in the last 10 minutes. A worker stays listed
  for 24 hours after its last share; one without a single accepted share,
  only while it is connected. A worker forgotten that way starts its
  counters from zero if it comes back.
- **A miner's chart** (`history`): its hashrate at every multiple of 600
  seconds of the clock for the last 24 hours, up to 144 points (its shares
  over the 600 seconds before `time`, two decimals). It lives in memory: a
  restart empties it. At most 4,096 miners have one at a time; one more waits
  until a miner idle for 24 hours makes room.
- `maturing_atoms` and `mature_atoms` add up the miner's payments by status
  (`pending` and `mature`; orphans count for neither) over every block the
  pool keeps, not only the 100 listed.
- `max_outputs` counts the fee's output too: with a fee, a block pays at most
  `max_outputs − 1` miners.
- `stratum` is what `--pool-stratum` says, or the `--stratum` bind without it.
- `network_hashrate` is what the next block's difficulty needs for one block
  every 120 seconds; `pool_hashrate` is the pool's shares over the last ten
  minutes.
- `miners` are the addresses with a connection open now, `workers` the
  connections.
- `window_difficulty` (in the stats) is the work in the window now; in a
  miner's answer, that miner's part of it.
- `blocks_found` counts every block the pool found, orphans included; the
  list shows the status of each. `last_block` is the newest one on the
  canonical chain.
- `reward_atoms` is the whole coinbase, `paid_atoms` what went to the miners
  (`payments` outputs), `fee_atoms` the fee. The list does not say whom a
  block paid: each miner looks up its own address.
- `credit_atoms` is what the miner is owed and not yet paid; negative, an
  advance. `paid_atoms` counts the payments of blocks on the canonical chain.
- A miner answer lists its latest 100 payments; the pool keeps its latest
  1,000 blocks.
- `/pool/miner/` answers 404 for an address that never logged in to this
  pool, 400 for something that is not an address of the chain, and every
  route answers 404 on a node without `--pool` (`/pool/history` too, whatever
  its `range`).
- **A web page reads the public API.** Every answer of the public API carries
  `Access-Control-Allow-Origin: *`, like the explorer's routes, so a pool page
  on any domain reads `/pool/*` with plain GETs (no preflight): for instance
  `https://testnet-pool.zoka.network` reading the API published at
  `https://testnet-pool-api.zoka.network`. There is no option to name one
  origin: the data is public and the rest of the same API answers any origin. The local API
  sends no CORS header and refuses cross-site browser requests on purpose:
  it is the operator's.

## 6. Storage, restarts and upgrades

- The account lives in the node's database, under keys of its own
  (`quantic:pool:ledger`, `quantic:pool:window` and one
  `quantic:pool:address:…` per miner). Credits, payments and blocks are
  written at every change; the window every 10 seconds and when the node
  stops. A crash loses at most those seconds of shares.
- The measures for the web have keys apart: `quantic:pool:round` (the work
  since the last block, written with the window), `quantic:pool:efforts` (the
  effort of each listed block, written when one is found) and
  `quantic:pool:history` (the chart: 288 points and 168 hours at most, some
  20 KB, written every 5 minutes). One that cannot be read starts again
  instead of stopping the pool. What lives in memory only, and a restart
  empties: the hashrates, the connections, the workers' share counters and
  each miner's chart.
- **Cost.** A share adds two counters to what it already did (its work to the
  round, one to its worker); a refused share, one counter. The chart is a
  timer: every 5 minutes a point (two headers read under the node's gate),
  and every 10 a point per miner. In memory: at most 16,384 worker lines
  (past it, a new worker is not listed until the idle ones are swept; its
  shares still count) and 4,096 miner charts of 144 points (8 bytes each,
  some 5 MB at most).
- A restart keeps everything, a crash too (tested by killing the node while
  two XMRig mined: the account, the blocks and the window were there when it
  came back, and XMRig reconnected by itself). Back up the database as usual:
  the account is in it.
- With `--descriptor-out`, move the old file away before restarting: the node
  never overwrites it and does not start.
- A node of a release without the pool opens the same database and ignores
  those keys. The format of the ledger and the window did not change with the
  measures: a node of the release before them still opens the pool and
  ignores the three new keys.

## 7. Before going public

- Mine a few blocks on the testnet with two miners and check, with their
  wallets, that each block pays what `/pool/miner/` says.
- Publish the fee and the fee address. If the fee address's view key is
  public, anybody can check that the fee is what the pool says.
- Show `pool_share_of_network` on the pool's web: a pool that gathers most of
  the network's work is a risk for everybody.
