# Integrating Zoka Quantic: a guide for exchanges

Zoka Quantic is a private, post-quantum proof-of-work coin. Every payment is a
shielded note: the chain shows neither amounts nor addresses. This guide covers
everything an exchange needs: a node, a wallet server, deposits with a tag per
customer, withdrawals that are never paid twice, and when a deposit is final.

**Status.** Zoka Quantic runs as a **testnet** today; the mainnet targets Q4
2027, once an external review passes. Integrate on the testnet now: the mainnet
uses the same software, methods and flows. The only change is `--network`.

## 1. Architecture

```text
your backend ──JSON-RPC 2.0──▶ zoka quantic-pq-wallet-rpc ──HTTP──▶ zoka quantic-pq-node
   (private network)            (holds the hot wallet)           (validates the chain)
```

- **Run your own node.** Never rely on someone else's: your node validates
  every block and every proof itself.
- **Run the wallet server next to it**, on the same machine or private
  network. It reads the chain from your node and builds payments, including
  their STARK proofs (1 to 5 seconds each on a desktop CPU).
- **Talk to the wallet server only from your backend.** It listens on
  `127.0.0.1` unless you pass `--allow-remote`, and every request needs a bearer
  token.

Requirements: a 64-bit Linux or Windows host, 4 GB of RAM, a few GB of disk.
Download the release and **verify its signature** before running it
([release-verification.md](release-verification.md)).

## 2. Setup

```sh
# 1. The node. Its API listens on 127.0.0.1:9140 only. The password protects
#    the node's network identity (it is created on the first start).
export ZOKA_PQ_PASSWORD='<node identity password>'
zoka quantic-pq-node serve --network testnet \
  --db ./zoka/node/db --identity ./zoka/node/node.identity --api 127.0.0.1:9140

# 2. The hot wallet. Write the recovery phrase down offline: it is shown once
#    and it is the only way to restore the wallet.
export ZOKA_WALLET_PASSWORD='<wallet password>'
zoka quantic-pq-wallet new --network testnet --dir ./zoka/wallet \
  --name exchange --password-env ZOKA_WALLET_PASSWORD

# 3. Publish the wallet's address once, so payers can resolve deposit
#    addresses (they carry its short form).
zoka quantic-pq-wallet publish-address --network testnet --dir ./zoka/wallet \
  --name exchange --api http://127.0.0.1:9140

# 4. The wallet server. The token needs 32 characters or more.
export ZOKA_RPC_TOKEN="$(openssl rand -hex 32)"
zoka quantic-pq-wallet-rpc --network testnet --dir ./zoka/wallet --name exchange \
  --password-env ZOKA_WALLET_PASSWORD --rpc-token-env ZOKA_RPC_TOKEN \
  --api http://127.0.0.1:9140 --rpc-bind 127.0.0.1:18090
```

Instead of environment variables, a service can read both secrets from files
(5.1.5 on): `--password-file FILE` and `--rpc-token-file FILE`, each holding
the secret on one line. Make them readable only by the account that runs the
server.

The first start reads the whole chain once (seconds to a few minutes); after
that the server reads only new blocks, every 10 seconds. While it runs, the
wallet is locked: the command-line wallet cannot open it at the same time.

**When it is in sync.** `get_info` answers `synced: true` only when the wallet
has read everything its node has **and** the node is in step with the network:
it has peers and none is more than two blocks ahead (5.1.5 on; `network_height`
and `node_in_step` show it, and `not_synced_reason` says what is missing).
A new node first downloads the chain, which can take an hour on the testnet;
until then `synced` is false and `transfer` answers `-32001`. Do not credit
deposits or send withdrawals while `synced` is false.

## 3. Calling the server

JSON-RPC 2.0 over HTTP `POST /json_rpc` (or `/`), with
`Authorization: Bearer <token>`. Batches of up to 50 requests are accepted;
requests without an `id` are notifications and get no reply.

```sh
curl -s http://127.0.0.1:18090/json_rpc \
  -H "Authorization: Bearer $ZOKA_RPC_TOKEN" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"get_info"}'
```

**Units.** Amounts are whole numbers of atoms: **1 ZKA = 1,000,000 atoms**.
They are exact in JavaScript too: all the ZKA that will ever exist is
2.3 × 10^13 atoms, below 2^53. You may send them as numbers or as decimal
strings. Every `…_atoms` field also comes as `…_zka`, a decimal string with six
decimals (`"amount_atoms": 1500000` and `"amount_zka": "1.500000"`, 5.1.5 on),
for ledgers that keep amounts as text.
Customer tags are 64-bit numbers sent and returned **as decimal strings**,
because they can exceed 2^53 and JavaScript would round them.

## 4. Deposits

Each customer gets an **integrated address**: your wallet's address plus that
customer's tag (8 bytes). The payer's wallet writes the tag into the payment's
memo, encrypted like the whole note, so a customer cannot forget it the way
they can forget a memo or destination tag.

1. When a customer asks for a deposit address, call `make_integrated_address`
   with your own tag for that customer (for example their internal id), or
   without one for a random tag. Store the tag–customer pair.
2. Poll `get_deposits` (for example with `min_height` = the last height you
   processed minus 30, to cover reorganisations).
3. Credit each deposit **once**, keyed by its `deposit_id`, when it has the
   confirmations your policy requires (see section 6). `tag` tells you whose it
   is; `null` means a payment to your plain address without a tag: handle it
   manually.

**Watch-only deposits (5.1.5 on).** The deposit side does not need the
spending key. Start a second server with the wallet's **incoming view key**
instead of the wallet, and point your deposit processing at it:

```sh
# Once, with the wallet's server stopped: it prints the incoming view key.
# Save that line alone in ./zoka/exchange.view, readable only by the service.
zoka quantic-pq-wallet show-view-key --incoming --network testnet \
  --dir ./zoka/wallet --name exchange --password-env ZOKA_WALLET_PASSWORD
# The watch-only server: no wallet, no password.
zoka quantic-pq-wallet-rpc --network testnet --view-key-file ./zoka/exchange.view \
  --rpc-token-file ./zoka/watch.token --api http://127.0.0.1:9140 --rpc-bind 127.0.0.1:18091
```

It gives the same deposit addresses and the same deposits, with the same
`deposit_id`, as the wallet's server (`spent` is `null`: an incoming key does
not see spends). It refuses `transfer`, `consolidate`, `get_balance`,
`estimate_fee` and the withdrawal methods with `-32007`. It reads the chain
from the start when it starts and keeps nothing on disk. Whoever holds the key
sees every payment the wallet receives, but cannot spend.

A deposit address looks like `zqtesti2…` on the testnet, about 70
characters. On the mainnet every public address has one form, `ZQ…`, always
63 characters, with the customer code inside: the wallet's own address has
code 0 and each deposit address a code from 1 up (`make_integrated_address`
refuses 0 there). All the integrated addresses of one wallet share its short
address, so anyone can see they belong to the same wallet, as with Monero's
integrated addresses. Customers do not learn each other's deposits. The coin
is called ZKA on the testnet and ZOKA on the mainnet; the node's `/status`
says which (`ticker`), and the JSON fields keep their names.

## 5. Withdrawals

Call `transfer` with a `request_id` you generate and store **before** the call
(1 to 64 letters, digits or `-_.:`):

- If the call times out or your backend restarts, call `transfer` again with
  the **same** `request_id` and the same parameters: you get the same withdrawal
  back, never a second payment.
- Reusing a `request_id` with other parameters is refused (`-32004`).
- Follow it with `get_withdrawal`: `pending` → `confirmed` (with its height,
  confirmations and `finalized`). A withdrawal the node refused is `rejected`;
  one not mined within 30 blocks (about an hour) is `expired`, and its funds
  are spendable again: issue a new withdrawal with a **new** `request_id`.

Several withdrawals can be pending at once: each spends its own notes, and
change comes back when it is mined. A payment spends at most 8 notes; the fee
is fixed by how many it spends: **0.0002, 0.0004 or 0.0008 ZKA** (2, 4 or 8
notes). `estimate_fee` tells you which before you send. Destinations can be
full, short or integrated addresses; the server checks a short or integrated
one against the full address your node returns.

**Merging small deposits.** A withdrawal spends the 8 largest notes at most,
so a hot wallet fed by many small deposits can hold enough in total and still
be unable to pay one large withdrawal: `get_balance` shows it when
`max_sendable_atoms` is well below `spendable_atoms`. Call `consolidate`
(5.1.5 on): it pays the wallet to itself with up to 8 of its smallest notes
(`max_inputs`, 2 to 8) and leaves one note worth their total less the fee.
Each call merges other notes, so call it again until it answers
`merged: false`. A merge is not a deposit and never shows in `get_deposits`;
its new note is spendable once it is mined.

## 6. Confirmations and finality

Blocks come every **120 seconds** on average. Two protections apply:

- **Confirmations**: `confirmations` counts the block itself (1 = just mined).
- **Checkpoints**: three team keys sign checkpoints (Ed25519 and ML-DSA-65,
  two of three needed), and nodes never reorganise below one. The keys sign
  every block once three more are on top of it, so a payment is `finalized`
  about six minutes after its first block (4 confirmations). A deposit or a
  withdrawal with `finalized: true` sits at or below the latest checkpoint
  your node follows (`checkpoint_height` in `get_info`).

For checkpoint-based release, credit deposits when `finalized` is true. To let
customers trade sooner, credit a deposit at 1 confirmation and hold the
account's withdrawals, of every asset, until it is `finalized`. Do not
silently replace this condition with 20 confirmations when checkpoints stop:
confirmation depth and a signed checkpoint are different guarantees.

The six-minute estimate starts **after inclusion**, assumes two upgraded
authorities agree and are online, and is not a deadline. Mining takes about
two minutes per block on average; partitions, stalled mining or unavailable
authorities can delay finality indefinitely. Follow the wallet's `finalized`
field, never a timer or a confirmation count inferred from that estimate.

A credited deposit can still leave the chain. If a synced wallet no longer
shows it and a checkpoint covers the height where it was last seen, keep
withdrawals held and open an incident for reconciliation. Recheck its stable
`deposit_id` before reversing any journal entry: a transaction can be mined
again at another height. Early trading also exposes the exchange and trade
counterparties to a reorganization; a hold on the depositor's account alone
does not eliminate that exposure. Exchanges choose whether to accept it.

## 7. Method reference

| Method | Params | Result |
| --- | --- | --- |
| `get_info` | — | `network`, `watch_only`, `wallet_height`, `node_tip`, `network_height`, `node_in_step`, `synced`, `not_synced_reason`, `lag`, `checkpoint_height`, `version` |
| `get_balance` | — | `spendable_atoms`, `immature_atoms`, `reserved_atoms`, `total_atoms`, `max_sendable_atoms`, `notes`, `pending_withdrawals` |
| `get_address` | — | `address` (short), `full_address` |
| `make_integrated_address` | `tag` (string or number, optional) | `integrated_address`, `tag`, `address` |
| `split_integrated_address` | `integrated_address` | `address`, `tag` |
| `validate_address` | `address` | `valid`, `kind` (`full`, `short` or `integrated`), `short_address`, `tag` |
| `get_deposits` | `min_height`, `max_height`, `tag`, `include_coinbase` (all optional) | `wallet_height`, `deposits[]`: `deposit_id`, `txid`, `height`, `amount_atoms`, `tag`, `confirmations`, `finalized`, `coinbase`, `spent` |
| `get_transfer_by_txid` | `txid` | `deposits[]` and the `withdrawal` with that txid, if any |
| `estimate_fee` | `amount_atoms` | `enough`, `fee_atoms`, `inputs` (or `reason`) |
| `transfer` | `request_id`, `destination`, `amount_atoms`, `memo` (optional, up to 512 bytes with the tag) | the withdrawal, as `get_withdrawal` |
| `consolidate` | `max_inputs` (2 to 8, optional) | `merged`, `txid`, `inputs`, `amount_atoms`, `fee_atoms`, `status`, `reason` |
| `get_withdrawal` | `request_id` | `request_id`, `txid`, `destination`, `amount_atoms`, `fee_atoms`, `tag`, `memo`, `status`, `height`, `confirmations`, `finalized`, `reason`; `-32006` if no withdrawal has that `request_id` |
| `get_withdrawals` | — | `withdrawals[]` |

Errors use the JSON-RPC codes (`-32700` parse, `-32600` request, `-32601`
method, `-32602` params, `-32603` internal) and these:

| Code | Meaning |
| --- | --- |
| `-32001` | Not in sync yet: the wallet is still reading its node, or the node is behind the network or has no peers. Retry later. |
| `-32002` | Not enough spendable funds within the 8-note limit. |
| `-32003` | The destination is not a valid address, or the node does not know that short address. |
| `-32004` | The `request_id` was used for another withdrawal. |
| `-32005` | The node refused the withdrawal (the reason says why). |
| `-32006` | Not found: no withdrawal has that `request_id` (5.1.5 on; 5.1.4 answered `-32602`). |
| `-32007` | A watch-only server (an incoming view key) was asked to pay, or for what only the wallet knows. |

## 8. Security

- Keep the wallet server and its node on a private network; never expose
  either to the internet.
- Keep only the float you need in the hot wallet. Move the rest to a wallet
  whose recovery phrase stays offline.
- The recovery phrase restores the wallet; the files next to it
  (`<name>.json.light`, `<name>.json.rpc-withdrawals`) are a cache and the
  withdrawal record. Back up the wallet folder, and the phrase offline.
- Rotate the RPC token by restarting the server with a new one.

## 9. Testing on the testnet

- Test coins have no value: get them from the faucet at
  <https://faucet.zoka.network> (10 ZKA a day), or mine them. If you are
  integrating and need more, write to us and we send them.
- Explorer: <https://zokascan.cc>. Pay your own integrated address from
  ZSilent, ZKAPriv or the web wallet, and watch the deposit arrive with its tag.

## 10. Limits to know

- A block holds at most 16 payments: about 11,500 payments a day for the whole
  network. A network upgrade may raise it before the mainnet.
- Payments are private: the chain shows no amounts or addresses. What a payment
  publishes is described in the whitepaper.

## 11. Changes to the wallet server

- **5.1.5**: `synced` also requires the node to be in step with the network
  (`network_height`, `node_in_step`, `not_synced_reason` in `get_info`); an
  unknown `request_id` answers `-32006` instead of `-32602`; `consolidate`
  merges small notes; every `…_atoms` field also comes as `…_zka`;
  `--password-file` and `--rpc-token-file`; a watch-only server for deposits
  with the incoming view key (`--view-key-env` or `--view-key-file`, code
  `-32007`); `get_info` says `watch_only`. Nothing was removed or renamed.
- **5.1.1**: first release of `zoka quantic-pq-wallet-rpc`.

Questions: write to **zokanetwork@proton.me**, or open an issue at
<https://github.com/zoka-network/zokanetwork/issues>. Report a vulnerability
only by mail, never in a public issue.
