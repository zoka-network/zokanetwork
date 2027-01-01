# Zoka Quantic protocol overview

One page with the parts of the protocol and where each one lives in the code.
The [README](../README.md) describes the same protocol from the side of whoever
uses it.

## Networks

| Network | Chain ID | State |
| --- | --- | --- |
| Zoka Quantic Testnet | `zoka-quantic-testnet-v3` | Live. Test coins have no value |
| Zoka Quantic Mainnet | Set by its manifest | Launches in the first quarter of 2027 |

Each network has its own addresses, wallets and databases. Nothing moves from
one to the other.

## The parts

| Part | What it is | Code |
| --- | --- | --- |
| Payments | A STARK proof (Plonky3, Poseidon2, no trusted setup) shows that the spender owns the notes, that they exist and that the amounts balance. A nullifier stops double spends | `crates/zoka-pq-pool` |
| Notes | Each output is sealed for its recipient with X-Wing (X25519 + ML-KEM-768) and carries a memo of up to 512 bytes | `crates/zoka-pq-pool`, `crates/zoka-pq` |
| Consensus | Block validation, fork choice by accumulated work and the chain database | `src/quantic/stark.rs` |
| Difficulty | ASERT, around 120 seconds per block | `src/quantic/difficulty.rs` |
| Proof of work | RandomX `rx/0`, mined with XMRig through the node's Stratum server | `src/quantic/stark_stratum.rs`, `src/quantic/stratum.rs` |
| Checkpoints | Two of three authority keys sign each block with Ed25519 and ML-DSA-65. Nodes never follow a branch below a checkpoint, and still validate every block | `src/checkpoint_authority/` |
| Network | QUIC (iroh) with hybrid X25519MLKEM768 TLS and the server's ML-DSA-65 signature. Tor is optional | `src/quantic/stark_net.rs`, `src/quantic/stark_peers.rs` |
| Wallets | Command line and JSON-RPC in the node; the same engine compiled for Android and for the browser | `src/quantic/stark_wallet.rs`, `crates/zoka-pq-wallet-wasm` |

## What is public

Block headers, the amount of each coinbase, the nullifiers, the commitments, the
fee and the number of notes of each payment are public. Who pays, who receives,
how much and the memo are not.

## Proof of work and chain ID

The proof-of-work algorithm belongs to the chain ID. It is not a setting of each
node, so two nodes of one network cannot disagree about it. Binaries for the
public networks are built with RandomX:

```sh
cargo build --release --locked --features randomx,quantic-pq --bins
```

Without the `randomx` feature there is a SHA3 fallback for tests on one machine.
No public network accepts its blocks.

## Code of the retired chain

`src/private_wallet/` and `src/zk/` come from Zenith, the first ZOKA chain,
which used Groth16 proofs with a trusted setup. Zenith is retired: no public
node runs it, and Zoka Quantic does not use that setup. The code stays for its
tests and history. `src/mining/` and `src/state/` also started there, and Zoka
Quantic still uses their RandomX backend, chain database and fork choice.
