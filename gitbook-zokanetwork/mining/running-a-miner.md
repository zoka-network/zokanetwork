# Running a Miner

> **Current for Zoka Quantic.** The rest of this GitBook is historical: it
> describes Zenith, retired on 21 October 2026. Until 5.5.1 this page said
> `zoka fullnode --network mainnet`, which opens a retired v1 chain, not the
> Zoka Quantic mainnet.

Zoka Quantic uses RandomX (`rx/0`). Blocks are mined through a Stratum server,
so XMRig, or any `rx/0` miner that speaks the Monero pool protocol, does the
hashing. There are three ways to mine.

## 1. ZSilent (Windows)

ZSilent is the desktop wallet. It runs its own node and miner. Install it from
the releases page, make or restore a wallet, wait until the node is in step
with the network, and turn mining on in the Mining screen.

## 2. The official pool

The pool keeps no funds: every block it finds pays the miners directly in the
block's coinbase. The login is your wallet address.

| Network | Stratum | Stratum over TLS | Site |
| --- | --- | --- | --- |
| Testnet | `stratum.testnet.pool.zoka.network:3333` | port 3335 | testnet-pool.zoka.network |
| Mainnet | `stratum.pool.zoka.network:4444` | port 4445 | pool.zoka.network (opens with the mainnet) |

```sh
xmrig -o stratum.testnet.pool.zoka.network:3333 -u <your zqtest2… address> -p x -a rx/0
```

The pool's Connect page has the TLS line with the certificate fingerprint to
pin (`--tls --tls-fingerprint`).

## 3. Your own node

The node opens a Stratum on the address you give it, and XMRig mines its
templates. Build the binary:

```sh
cargo build --release --bin zoka --features randomx,quantic-pq
```

Run a testnet node with a Stratum on loopback:

```sh
zoka quantic-pq-node serve \
  --network testnet \
  --db ./testnet-node \
  --identity ./testnet-node.identity.json \
  --api 127.0.0.1:9140 \
  --stratum 127.0.0.1:3333
```

The node asks for its identity password the first time (or reads
`ZOKA_PQ_PASSWORD`). Then, in another terminal:

```sh
xmrig -o 127.0.0.1:3333 -u <your zqtest2… address> -p x -a rx/0
```

On the mainnet the commands are the same with `--network mainnet` and a `ZQ…`
address, once the mainnet is live.

Opening the Stratum to your local network (`0.0.0.0:3333`) is your choice:
anyone who reaches the port can ask for templates.

## When the node does not hand out work

- While it is still downloading the chain, it answers that mining starts when
  it catches up: work on an old tip would be wasted.
- While its chain contradicts the latest checkpoint, it answers
  `mining paused` until it is back on the signed chain.

`GET /status` on the node's API shows the Stratum: miners connected, shares
accepted and rejected, and blocks found.

## Windows Defender

Defender flags XMRig as a miner and may stop it. ZSilent explains what to do,
but never changes Defender settings itself: that decision is yours.
