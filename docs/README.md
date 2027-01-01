# Zoka Quantic documentation

Start with the [README of the repository](../README.md): it says what runs
today, where to download it and which commands start a node, a wallet and a
miner. The guides for people who only use the wallets are on
[zoka.network](https://zoka.network/#docs).

## Running and mining

| Document | What it covers |
| --- | --- |
| [../packaging/cli-miner/README.md](../packaging/cli-miner/README.md) | The CLI miner for Windows and Linux: node, wallet and XMRig |
| [XMRIG-PROXY.md](XMRIG-PROXY.md) | Mining with many rigs |
| [POOL-OPERATOR.md](POOL-OPERATOR.md) | Running a pool without custody |
| [cli-node-over-tor.md](cli-node-over-tor.md) | A node over Tor from the command line |
| [AUTHORITY-OPERATOR.md](AUTHORITY-OPERATOR.md) | Running a checkpoint authority |
| [release-verification.md](release-verification.md) | Checking the hashes and signatures of a release |

## Integrating

| Document | What it covers |
| --- | --- |
| [EXCHANGE-INTEGRATION.md](EXCHANGE-INTEGRATION.md) | The guide for exchanges, with [examples](exchange-examples/) |
| [API.md](API.md) | The HTTP API of a node |
| [ZOKA-ID.md](ZOKA-ID.md) | The visual fingerprint of an address |
| [MAINNET-CAPACITY.md](MAINNET-CAPACITY.md) | How many payments the chain carries |

## Protocol and security

| Document | What it covers |
| --- | --- |
| [protocol-overview.md](protocol-overview.md) | The protocol on one page, and where each part lives in the code |
| [PROOF-V4.md](PROOF-V4.md) | The payment proof and network upgrades |
| [EXTERNAL-REVIEW.md](EXTERNAL-REVIEW.md) | What to look at in a security review |
| [../SECURITY.md](../SECURITY.md) | Reporting a vulnerability |

## Design notes

The other documents in this folder are working notes, most of them in Spanish.
They record why each decision was taken and what each release changed, as of the
date they carry. Where one of them disagrees with the documents above, the
documents above are right.

## Network files

The node is compiled with the manifest and the genesis file of each network, so
nobody needs to download or edit them:

| File | Network |
| --- | --- |
| [quantic-testnet-v3-network.v1.json](quantic-testnet-v3-network.v1.json) | Zoka Quantic Testnet, the one that runs today |
| [quantic-pq-mainnet-network.v1.json](quantic-pq-mainnet-network.v1.json) | Zoka Quantic Mainnet |

The remaining `.json` files belong to retired networks. They stay because the
code still compiles them in.
