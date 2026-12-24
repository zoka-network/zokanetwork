# Zoka Quantic: scope for a security review

December 2026, node 5.3.0, testnet v3. This document is for anyone who reviews
the code: the team, the people who use the network and security researchers.
It says what Zoka Quantic is, which code is in scope, which
properties must hold, and which questions matter most. Every statement points
to code. When this document and the code disagree, the code is what runs, and
the disagreement is a finding.

Zoka Quantic runs as a **testnet** today. The mainnet launches in the first
quarter of 2027 from a new genesis with the same software; the team and its users review
it, and findings go to the contact in [SECURITY.md](../SECURITY.md). Testnet coins have no value. The mainnet is already in the code as
a separate profile (section 2a), so the review covers what will launch.

An internal red-team review of testnet v3 was published on 12 November 2026
(<https://github.com/zoka-network/audit>).

## 1. What Zoka Quantic is

A proof-of-work coin with one shielded pool and no transparent outputs:

- **Notes** are hash commitments in a Merkle tree (depth 32). A payment spends
  notes by proving, in a STARK, that it knows their spend keys and Merkle
  paths, that their nullifiers are correct, and that values balance. There
  are no signatures in a payment: authorization is inside the proof, and the
  proof is bound to the transaction.
- **Note envelopes** are encrypted to the recipient with X-Wing (X25519 +
  ML-KEM-768) and ChaCha20-Poly1305.
- **Consensus**: RandomX (`rx/0`) over a Monero-shaped 76-byte blob, so stock
  XMRig mines it. 120-second blocks with ASERT difficulty.
- **Checkpoints**: team keys sign checkpoints with Ed25519 **and** ML-DSA-65,
  k of n (2 of 3 on the testnet), one per block, 3 blocks under the tip.
  Nodes never reorganise below one. Signers exchange partial signatures over
  the peer protocol until k of them meet.
- **Transport**: iroh (QUIC) with a required hybrid X25519MLKEM768 key exchange.

The goal: every part that protects funds or past privacy rests on hashes or
lattices, not on discrete logarithms.

## 2. In scope

| Area | What to look at | Code |
| --- | --- | --- |
| Transfer circuit (AIR) | Constraints of the v3 and v4 (narrow) circuits: ownership, Merkle membership, nullifiers, output `rho`, balance with carries, padding inputs, public values | `crates/zoka-pq-pool/src/transfer.rs`, `transfer/narrow.rs`, `transfer/narrow/` |
| Proof system configuration | Plonky3 0.8.0 (pinned): FRI over KoalaBear, Keccak for the FRI Merkle tree and the transcript, 160 queries, blowup 8, transcript domains per version | `crates/zoka-pq-pool/src/transfer.rs`, `transfer/margin.rs` |
| Hash and domains | Poseidon2 (KoalaBear, width 32) inside the circuit, domain separation (`OWNER`, `NOTE`, `NULLIFIER`, `TREE`, `HIDE`, `RHO`, `COINBASE_RHO`) | `crates/zoka-pq-pool/src/crypto.rs`, `model.rs` |
| Note model | `owner`, `hide`, `cm`, `nf`, `rho` derivation (Faerie Gold), coinbase openings | `crates/zoka-pq-pool/src/model.rs`, `ledger.rs`; [QUANTIC-V2-FORMATO.md](QUANTIC-V2-FORMATO.md) (Spanish) |
| Ledger rules | Double spends across branches, anchor window (30 blocks), coinbase maturity (60), emission, exact fee (100 atoms per input), shapes 2/4/8 → 2, 16 transactions and 32 MiB per block, activation by height (proof version; coinbase outputs, up to 64) | `crates/zoka-pq-pool/src/ledger.rs`, `transaction.rs` |
| Transaction format and txid | Encoding, what the txid and the proof bind, malleability | `crates/zoka-pq-pool/src/transaction.rs` |
| Keys, addresses, envelopes | Key derivation from the 24-word phrase, full / short / integrated addresses, envelope encryption and the sender-recovery path, view keys | `crates/zoka-pq-pool/src/wallet.rs`, `integrated.rs`, `scan.rs` |
| Node consensus and storage | Block validation, compact state root, branch records, reorganisation, mempool admission | `src/quantic/stark.rs` (records, ledger per branch, mempool), `stark_node.rs`, `src/state/chain.rs` |
| Proof of work | Blob construction, target comparison, ASERT | `src/mining/pow.rs`, `src/quantic/difficulty.rs`, `stark_stratum.rs` |
| Checkpoints | k-of-n hybrid signatures, rotation of the key set by height, partial signatures between signers (`PARTIALS`), which nodes obey them, rollback limits | `crates/zoka-light/src/checkpoint.rs`, `src/checkpoint_authority.rs`, `src/hybrid_signature.rs`, `src/quantic/stark_node.rs` |
| Networking | Peer protocol, message limits, bans, hybrid TLS, relays | `src/quantic/stark_net.rs`, `stark_peers.rs`, `src/network/pq_tls.rs`, `src/network/relays.rs` |
| Address directory | Publishing short addresses with an Argon2id stamp, resolution checked against the digest, eviction of the least recently used entry when full | `crates/zoka-light/src/directory.rs`, `src/quantic/stark_directory.rs` |
| Light wallet engine | Scanning, note selection, reservations, several pending payments, change detection, the integrated-address tag | `crates/zoka-pq-pool/src/light.rs` |
| Wallet servers and apps | The exchange JSON-RPC server, the command-line wallet, the browser wallet (WebAssembly), the phone engine | `src/quantic/stark_wallet.rs`, `stark_wallet/rpc.rs`, `crates/zoka-pq-wallet-wasm`, `src/quantic/stark_mobile.rs` |
| Release signing | Hybrid signature over `SHA256SUMS`, key handling | `src/release_signing.rs`; [release-verification.md](release-verification.md) |
| Public API (not consensus; node 5.4.0 on) | What each route reveals; the treasury reader (full view keys, the circulating supply, reorganisations); the transaction index, a hint checked against the block it names | `src/quantic/stark_api.rs`, `stark_treasury.rs`, `stark_txindex.rs`; [API.md](API.md) |

## 2a. The mainnet profile

The mainnet runs the same rules as the testnet with its own parameters. It
has no genesis yet: block 1 (the premine) is mined on launch day and its hash
is then compiled in. Parameters, with the code that sets each one, are in
[MAINNET-PROTOCOLO.md](MAINNET-PROTOCOLO.md) (Spanish). In short:

| Parameter | Mainnet | Code |
| --- | --- | --- |
| Chain id, pool network | `zoka-quantic-mainnet`, network 1 | `src/economics.rs`, `src/quantic/stark.rs` (`Profile::MAINNET`) |
| Coin, addresses | ZOKA; one public form `ZQ…` of 63 characters (digest of the full key plus an 8-byte client code), full key `ZQKEY…` | `crates/zoka-pq-pool/src/wallet.rs`, `integrated.rs` |
| Proof | Version 5 from block 1: the version 4 circuit with keyed nullifiers, `nf = H(KEYED_NULLIFIER, nk ‖ rho)` with `nk = H(NULLIFIER_KEY, sk)`; versions 3 and 4 never valid. The full view key carries `nk` and sees every spend ([T1-GASTOS-A-LA-VISTA.md](T1-GASTOS-A-LA-VISTA.md), Spanish) | `ledger::proof_version_allowed`, `model::keyed_nullifiers`, `transfer::proof_fits_network` |
| Coinbase | One output in block 1 (the premine), up to 64 from block 2 | `ledger::coinbase_outputs_allowed` |
| Premine | 5,000,000 ZOKA in block 1, split into three treasury wallets (Development, Liquidity, Community) whose full view keys are published; the circulating supply leaves out what they hold | [MAINNET-GENESIS.md](MAINNET-GENESIS.md) (Spanish), `src/quantic/stark_treasury.rs` |
| Difficulty | ASERT anchored on block 2, so the genesis can be made ahead of the launch; 16 initial bits, 12 minimum | `src/quantic/difficulty.rs`, `quantic::asert_anchor_height` |
| Checkpoint authority | A compiled k-of-n file: 2 of 3 team keys at launch, 4 of 6 with three operators outside the team within six months, by height. Its environment variables (used for rehearsals) are ignored once the genesis is in the binary | `crates/zoka-light/authority/quantic-mainnet.json`, `checkpoint_authority::authority_env_allowed`; [AUTHORITY-OPERATOR.md](AUTHORITY-OPERATOR.md) |

## 3. Out of scope

- **Zenith**, the retired network, and everything only it uses (Bulletproofs,
  Groth16, Halo 2 / Orchard, ring signatures, team mining). That code is still
  in the repository and does not run on a Quantic network.
- **Third-party libraries used as intended**: Plonky3, RandomX, `ml-kem`,
  `x-wing`, `ml-dsa`, `ed25519-dalek`, `chacha20poly1305`, iroh, Arti.
  How Zoka uses them is in scope.
- Attacks that need control of the user's device, social engineering, and
  plain volume (spam, bandwidth floods) unless a small input causes large work.
- The hosted websites (zoka.network, zokascan.cc, wallet.zoka.network) except
  where they serve the browser wallet's code.

## 4. Properties that must hold

1. **No inflation.** No transaction or block creates value beyond the
   emission schedule (`MAX_SUPPLY` = 23,000,000 ZKA). The balance lives only in
   the proof: a soundness gap would be invisible on the chain.
2. **No theft.** Spending a note needs its spend key. Nobody can change a
   transaction in the mempool (recipient, amount, fee) without making it
   invalid.
3. **No double spend.** A nullifier is spent once on any branch, including
   across reorganisations, and two notes of one chain never share a nullifier.
4. **Privacy of past payments.** The chain does not reveal who paid whom or how
   much in a transfer, now or to an adversary that later has a quantum
   computer. Coinbase amounts are public by design.
5. **Envelope integrity.** A recipient never accepts a note whose envelope does
   not match its commitment.
6. **Wallet safety.** A wallet never pays twice for one request, never signs a
   payment it did not plan, and checks any full address a node returns for a
   short or integrated one against the digest.
7. **Checkpoint safety.** Fewer than k keys cannot make a node accept a
   checkpoint, and a single classical signature never passes.
8. **Bounded work.** A peer cannot make a node do large work (proof
   verification, storage, memory) with small or malformed inputs.

## 5. Questions we most want answered

1. Does every constraint the statement needs exist in both circuits? Can a
   witness satisfy the AIR with an unbalanced transfer, a wrong nullifier, a
   path to a different root, or a padding input that carries value?
2. Is the soundness of the configuration (160 queries, blowup 8, Keccak,
   KoalaBear with its extension) adequate, classically and against quantum
   adversaries? Our own estimate is internal and is not published as a security
   claim.
3. Do the v3 and v4 transcripts stay separate, and is the activation by height
   (v4 from block 10,000 on the testnet, v3 accepted for 100 more blocks)
   sound at the boundary and across reorganisations?
4. Can branch records and the nullifier index be confused so a side branch
   spends what the main chain spent, or the reverse?
5. Is the envelope construction (X-Wing, the associated data, the
   sender-recovery key) sound, and do view keys reveal only what they claim?
6. Can a peer or relay stall sync, split nodes, or exhaust memory?
7. Can the activation of coinbase outputs by height (up to 64, each worth
   something when there are several) be used to inflate, to collide two
   notes' `rho`, or to make light wallets miscount?
8. Can a node be made to accept a checkpoint from partial signatures it
   gathered from peers that it would not accept from the signers directly?
9. Light wallets (phone and browser) trust checkpoints and whoever serves
   their scan pages. Is what they verify (headers, the state root they
   rebuild, checkpoint signatures) enough for what they claim?

## 6. Known limitations (not findings)

- **Checkpoints rest on a few keys.** The mainnet opens with two of the
  team's three; within six months three operators outside the team join and
  a checkpoint needs four of six. They are meant to be retired as the network
  grows.
- **Payment shape and fee are public**: 2, 4 or 8 inputs and 2 outputs, fee =
  100 atoms per input. They reveal the shape, nothing else.
- **Integrated addresses of one wallet share its short address**, so anyone can
  tell they belong to the same wallet (as with Monero's integrated addresses).
- **Block capacity**: 16 transactions per block. A full block of the heaviest
  shape verifies in 3.3 s on a desktop CPU; disk, not CPU, is the limit
  ([MAINNET-CAPACITY.md](MAINNET-CAPACITY.md), Spanish).
- **Hardware wallets are not possible yet**: the spend key is a witness of the
  proof, so whoever proves holds it. Splitting the key needs a new circuit.
- **After the emission ends** (about 7.4 years after the genesis) miners earn
  only the fixed fees. What replaces the subsidy is an open decision.
- **Metadata**: relays and peers see IP addresses. Tor is optional, and Tor's
  own handshake is classical.
- **The browser wallet** is only as trustworthy as the code the site serves.
  Its WebAssembly is built from this repository; the wallet's repository
  records the commit and the SHA-256 of each file (`src/wasm/SOURCE.txt`).

## 7. Getting started

- Build: `cargo build --release --features randomx,quantic-pq --bins`.
- Pool tests: `cargo test --release --manifest-path crates/zoka-pq-pool/Cargo.toml --lib`.
- Node tests: `cargo test --release --features quantic-pq --lib quantic:: -- --test-threads=1`.
- Fuzzing: [FUZZING.md](FUZZING.md) (Spanish).
- A local chain: `--network regtest` (SHA-3 instead of RandomX, 2-block
  maturity, v4 from block 8, coinbase outputs from block 6).
- The proof v4 change: [PROOF-V4.md](PROOF-V4.md). Exchange integration:
  [EXCHANGE-INTEGRATION.md](EXCHANGE-INTEGRATION.md).

## 8. How to take part

The team and the people who use the network review it. Anyone can take part:
start from the commit of the latest release, and report what you find as
[SECURITY.md](../SECURITY.md) explains, ideally with a test or a short program
that shows it. The bug bounty pays from the Community treasury wallet, whose
view key is public; its amounts and rules are in
[SECURITY.md](../SECURITY.md#rewards). Findings are fixed on the testnet
first, by height.

With little time, these four parts matter most, in this order:

1. **The circuit and its soundness**, classical and against a quantum
   adversary (questions 1 to 3).
2. **Consensus and checkpoints**: ledger rules, node validation, activation
   by height, the checkpoint authority (questions 3, 4, 7 and 8).
3. **Envelopes and keys**: X-Wing envelopes, view keys, addresses
   (question 5).
4. **The light wallet** and the wallet servers (question 9 and property 6).

Contact: <zokanetwork@proton.me>. Reporting a vulnerability: see
[SECURITY.md](../SECURITY.md).
