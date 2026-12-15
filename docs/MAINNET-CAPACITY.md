# Zoka Quantic: how much the chain carries

For node operators, exchanges and anyone sizing a server. It covers the
limits in the protocol, what a full block costs to verify and store, and when
the limit is raised. Measured on 13 December 2026, with node 5.3.0, and on
a test network of full blocks on 15 December.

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
  Today the node stores twice that (see the rehearsal below).
- **Bandwidth:** a full node that follows full blocks downloads about
  110 KB/s on average.
- **Phones and the web wallet do not download proofs.** They read pages of
  outputs, about 2.6 KB per note: a full block with a coinbase of one
  output is about 90 KB.

## Full blocks on a test network

Measured on 15 December 2026, on a rehearsal mainnet on the same PC.

The network:
- six nodes, one of them a Stratum miner with XMRig;
- 30 wallets paying in parallel, always the heaviest shape (8 notes → 2).

The PC was shared with a testnet miner and other builds, so the times are
those of a busy 4-core machine.

| | Measured |
| --- | --- |
| Full blocks | 24 blocks of 16 payments, 12.97–13.02 MB each. 23 of the 24 blocks from 395 to 418 were full, in 51 minutes. |
| Block interval | 133 s on average, median 103 s |
| Building a payment (proof and send, three at a time) | median 12.4 s, slowest tenth 25.5 s |
| Importing a block, one process per block (`quantic-pq import-block`) | full: median 6.4 s; empty: 2.0 s (opening the database and RandomX) |
| A new node syncing 427 blocks from zero | 240 s: 44 s for the first 393, then about 6.5 s per full block |
| Memory of a node | median 390 MB, peaks of 610 MB; the Stratum miner up to 1.25 GB |
| CPU of a node during the full blocks | 12–13 % of one core; the Stratum miner 39 % |
| Disk | **26 MB per full block** |

What it showed:

- **Disk is twice the block.**
  - The node stores each block as JSON, with the proofs in hex, and the
    database does not compress it.
  - With every block full, that is about **19 GB a day**.
  - Compressing the stored blocks, or storing them in binary, brings it
    back to about the block's size: deflate alone leaves the JSON at 55 %.
- **A full block at the tip cost every node CPU, found and fixed.**
  - Each HEAD request, which peers send several times a second, read and
    decoded the whole tip block.
  - With a full block at the tip and no new blocks, every node used 37–40 %
    of a core.
  - Since the fix, the same idle node uses about 1 %.
  - Other paths still decode the whole tip: `/status`, each incoming payment
    and the Stratum template. They are next.

## When the limit goes up

The mainnet launches with 16. The limit goes up with a network upgrade at a
published height, tested on the testnet first, when blocks carry **more than
8 payments on average for a week**. Since disk is what a full block costs,
pruning the proofs of blocks under a checkpoint comes before any raise.

## Still to measure

These are measured in the rehearsals before the genesis and added here:

- a full hour of full blocks: the rehearsal above reached 51 minutes;
- the same on a server like the seeds (4 CPU, 7 GB);
- how long ZKAPriv takes to catch up on a 32-bit phone after an hour of full
  blocks.
