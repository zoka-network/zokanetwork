# Zoka Quantic: how much the chain carries

For node operators, exchanges and anyone sizing a server. It covers the
limits in the protocol, what a full block costs to verify and store, and when
the limit is raised. Measured on 13 December 2026, with node 5.3.0.

## Limits in consensus

| Limit | Value | Where |
| --- | --- | --- |
| Payments per block | 16 | `ledger::MAX_BLOCK_TRANSACTIONS` |
| Recipients per payment | 1. A payment always creates 2 notes: the payment and the change, which may be worth nothing. | `model::TRANSFER_OUTPUTS` |
| Notes a payment spends | 2, 4 or 8. Fewer are padded with notes worth nothing, so only the size class is public. | `model::TRANSFER_INPUTS` |
| Coinbase outputs | Up to 64, from block 2 on the mainnet | `model::MAX_COINBASE_OUTPUTS` |
| Block size | 32 MiB | `ledger::MAX_BLOCK_BYTES` |

With a block every 120 seconds on average (about 720 a day), the chain
carries **about 480 payments an hour and 11,500 a day**. An exchange cannot
put several withdrawals in one payment: each withdrawal is one payment.

## What a full block costs

Sixteen payments of one shape, each proof verified once, one after the other,
as a node does when it applies a block (`ledger::apply`). The proof is nearly
all of that work. The test is `what_a_full_block_costs` in `zoka-pq-pool`
(`cargo test --release --lib what_a_full_block_costs -- --ignored --nocapture`).

Measured on an Intel Core i5-6400 (4 cores, 2.7 GHz, 16 GB), with other
programs open:

| Shape | Payments | Proofs | Verify the block | Per payment |
| --- | ---: | ---: | ---: | ---: |
| 2 notes → 2 | 16 | 11.80 MB | 1.95 s | 122 ms |
| 8 notes → 2 (the heaviest) | 16 | 12.70 MB | 3.29 s | 206 ms |

What follows from it:

- **Processing is not the limit.** Verifying the heaviest full block takes
  under 4 seconds of a 120-second block on a desktop from 2015.
- **Disk is.** Full blocks of the heaviest payments add about 12.7 MB each:
  **about 9 GB a day**. A node that keeps every proof needs that much disk
  while blocks stay full. At a tenth of capacity, it is under 1 GB a day.
- **Bandwidth:** a full node that follows full blocks downloads about
  110 KB/s on average.
- **Phones and the web wallet do not download proofs.** They read pages of
  outputs, about 2.6 KB per note: a full block with a coinbase of one
  output is about 90 KB.

## When the limit goes up

The mainnet launches with 16. The limit goes up with a network upgrade at a
published height, tested on the testnet first, when blocks carry **more than
8 payments on average for a week**. Since disk is what a full block costs,
pruning the proofs of blocks under a checkpoint comes before any raise.

## Still to measure

These are measured in the rehearsals before the genesis and added here:

- an hour of full blocks on a test network: time to verify a block, its
  size and memory on a server like the seeds (4 CPU, 7 GB), and how long a
  new node takes to sync;
- how long ZKAPriv takes to catch up on a 32-bit phone after an hour of full
  blocks.
