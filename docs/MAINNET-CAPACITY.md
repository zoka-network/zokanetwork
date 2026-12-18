# Zoka Quantic: how much the chain carries

For node operators, exchanges and anyone sizing a server. It covers the
limits in the protocol, what a full block costs to verify and store, and when
the limit is raised. Measured on 13 December 2026, with node 5.3.0; on a
test network of full blocks on 15 December; and on 17 December, an hour of
full blocks with node 5.4.1 and a 32-bit phone reading them.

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
  Up to 5.4.0 the node stored twice that; from 5.4.1 it stores the block's
  own size (see the rehearsals below).
- **Bandwidth:** a full node that follows full blocks downloads about
  110 KB/s on average.
- **Phones and the web wallet do not download proofs.** They read pages of
  outputs, about 2.6 KB per note: a full block with a coinbase of one
  output is about 90 KB. A 2022 phone with a 32-bit system reads them at
  about 2.7 ms per note: an hour of full blocks in a few seconds (below).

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
| Disk | **26 MB per full block** (5.4.0; its own size, 12–13 MB, from 5.4.1: below) |

What it showed:

- **Disk was twice the block, fixed from 5.4.1.**
  - Up to 5.4.0 the node stored each block as JSON, with the proofs in hex,
    and the database did not compress it: about **19 GB a day** with every
    block full.
  - From 5.4.1 a block is stored in binary, its header apart, and the
    database compresses its settled data with zstd. A full block takes about
    its own size, 12–13 MB, and ~7 % less once compressed (proofs are close
    to random): some **9 GB a day** with every block full.
  - Measured on a copy of a testnet node's database (24,871 blocks, 15/12):
    1.78 GB in 5.4.0, 0.96 GB after the conversion, which took 25 s. A node
    converts an older database by itself, in the background, the first time
    it runs.
- **A full block at the tip cost every node CPU, found and fixed.**
  - Each HEAD request, which peers send several times a second, read and
    decoded the whole tip block.
  - With a full block at the tip and no new blocks, every node used 37–40 %
    of a core.
  - Since the fix, the same idle node uses about 1 %.
  - From 5.4.1, `/status`, each incoming payment, the mempool's revalidation,
    the Stratum template and `/mining` read only the tip's header. `/mining`
    went from 527 ms to 7 ms on the same database, and reading a full block
    from the API from 0.5–2.3 s to 0.2–0.6 s.
- **The mempool survives a restart from 5.4.1.** Each payment is written to
  the database when it is accepted and deleted when it leaves; at start the
  node checks the stored ones again, proofs included, and keeps those the
  chain still takes. In the rehearsal, restarting every node at once had
  lost 40 pending payments.

## An hour of full blocks

Measured on 17 December 2026 with node 5.4.1, on a new rehearsal mainnet on
the same PC: the same six nodes, a coinbase of 63 outputs, and 30 wallets
paying three at a time, always the heaviest shape.

The PC was shared the whole hour with two games (about a quarter and a fifth
of its CPU) and a testnet miner, so the rehearsal's own miner found blocks at a
fraction of its usual speed. That stretched the intervals; what each block
costs did not change.

| | Measured |
| --- | --- |
| Full blocks | Every block mined for **67 minutes** was full: 14 blocks in a row (109 to 122), each 16 payments of 8 notes, 12.99–13.03 MB. 225 payments, all accepted. |
| Block interval | 316 s on average, median 246 s. The difficulty fell from 14 bits to its floor of 12 during the hour, and the last intervals were 80–215 s. |
| Building a payment (proof and send, three at a time) | median 22.8 s, slowest tenth 34.5 s |
| Importing a block, one process per block | full: median 8.8 s (7.9–9.7); empty: 3.2 s |
| Disk | **13.05 MB per full block** in a database that imported the blocks; 178 KB per empty block. The running nodes grew about 15.8 MB per full block: the rest is the database's working files, not yet compacted (most likely the mempool's copy of each payment, deleted once it is mined). |
| A new node syncing 287 blocks from zero | 123 s: about 6.3 s per full block, the 272 others in about 35 s |
| Memory of a node | median 383–391 MB, peaks of 500–522 MB; the Stratum miner median 1.0 GB, peak 1.45 GB |
| CPU of a node during the hour | 3.6 % of one core; the Stratum miner 13 % |

Against 15 December, block for block: the same 13 MB, the disk now the size
of the block instead of twice it, a full block synced in the same 6.3–6.5 s,
and lower peaks of memory. Each node used 3.6 % of a core against 12–13 %,
with half as many blocks an hour: since 5.4.1 a node reads the tip's header,
not the whole block. Importing a block and building a payment took longer
because the PC had less free CPU.

**A 32-bit phone reading the hour.** A Samsung Galaxy A13 (Exynos 850, eight
cores, Android with a 32-bit system only) ran the engine of its wallet app,
`LightWallet::add_page_for` in `zoka-pq-pool`, built for armeabi-v7a, over
`adb` against the rehearsal's node (`examples/read_pages.rs`). It reads every
output, as a wallet does, with no note of its own among them:

| | Phone | PC (same binary for x86-64) |
| --- | ---: | ---: |
| The 14 full blocks (1,330 outputs, 3.7 MB), pages of 100 blocks as the app asks | **3.5 s** (3 runs: 3.53, 3.55, 3.55) + 0.2 s download | 1.2 s |
| Per output | 2.7 ms | 0.9 ms |
| Block by block: a full block (95 outputs) / an empty one (63) | 0.55 s / 0.37 s | 0.07 s / 0.04 s |
| The whole chain, 274 blocks (17,650 outputs, 48 MB) | 42 s | — |

At 2.7 ms per output, an hour at the full rate (30 blocks of 32 payment
outputs and a one-output coinbase, about 1,000 outputs) takes the phone about
**3 seconds**, and a day of full blocks about a minute of work and 62 MB of
download. This is the engine alone: the app adds its own screens and saving.

## When the limit goes up

The mainnet launches with 16. The limit goes up with a network upgrade at a
published height, tested on the testnet first, when blocks carry **more than
8 payments on average for a week**. Since disk is what a full block costs,
pruning the proofs of blocks under a checkpoint comes before any raise.

## Still to measure

These are measured in the rehearsals before the genesis and added here:

- full blocks on a server like the seeds (4 CPU, 7 GB);
- an hour of full blocks at the full rate, on a machine with its CPU to
  itself: the hour above had 14 blocks, not 30;
- the time ZKAPriv itself, not only its engine, takes on the phone to catch
  up after an hour of full blocks.
