# Integrating Zoka Quantic: a guide for exchanges

Zoka Quantic is a private, post-quantum proof-of-work coin. Every payment is a
shielded note: the chain shows neither amounts nor addresses. This guide covers
everything an exchange needs: a node, a wallet server, deposits with a tag per
customer, withdrawals that are never paid twice, and when a deposit is final.

**Status.** Zoka Quantic runs as a **testnet** today; the mainnet launches in the
first quarter of 2027 (Q1 2027), and its exact date is announced a week before. Integrate on the
testnet now: the mainnet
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
  --db ./zoka/node/db --identity ./zoka/node/node.identity --api 127.0.0.1:9140 \
  --tx-index yes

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

`--tx-index yes` (5.4.0 on) keeps a small index of transaction ids, so your
support team can look up any payment by its txid with
`GET http://127.0.0.1:9140/transactions/{txid}`, however old it is. The node
builds the index in the background after it starts; until it catches up, and
on a node without it, the lookup covers the mempool and the last 720 blocks (a
day). The answer gives the block, its height and the confirmations, never an
amount or an address. Every route of the node's API is described in
[API.md](API.md).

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
   manually. A payment of the wallet to one of its own integrated addresses
   is a deposit like any other, with its tag, on both servers below; only its
   change is not.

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
sees every payment the wallet receives, but cannot spend. The key is one
address's: `show-view-key` gives the main address's, and `--index N` another
address's (each address of a wallet has its own).

Each block the watch-only server reads must name the last one as its parent,
and a deposit is `finalized` only under a checkpoint whose block is the one it
read at that height: if the node moved to another branch, the server reads
again from the last checkpoint it confirmed, and a deposit of the branch the
node left is gone, never final.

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
  confirmations and `finalized`). A withdrawal the node refused is `rejected`.
  One that can no longer be mined is `expired`, and its funds are spendable
  again: issue a new withdrawal with a **new** `request_id`. A payment can be
  mined up to block `expiry_height` (30 blocks after the one it was built on,
  about an hour); it turns `expired` only once a signed checkpoint covers that
  block without it (`checkpoint_height` ≥ `expiry_height`), so a branch change
  can never make a payment that is still valid look expired. Until then it
  stays `pending`, also when checkpoints are late: wait, do not pay it again.

**When the node or the server restarts.** While either is down, `transfer`
and `get_withdrawal` fail (connection refused, timeouts, `-32001`). A
withdrawal already sent is safe: it is recorded under its `request_id` and
mined on its own. Keep asking with the same `request_id`. Count only these
failures toward a retry limit, never the checks that answered `pending`: in
the mainnet rehearsal (17/12/2026), a backend that counted both sent a
withdrawal that was already mined to manual review at the first failure after
its node went down. Mark a withdrawal failed, or issue a new one with a
**new** `request_id`, only when it is `rejected` or `expired`.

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
`merged: false`. Notes worth no more than the fee of their input (100 atoms)
are left where they are: dust sent to your address cannot block a merge. A
merge is not a deposit and never shows in `get_deposits`; its new note is
spendable once it is mined.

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
| `get_withdrawal` | `request_id` | `request_id`, `txid`, `destination`, `amount_atoms`, `fee_atoms`, `tag`, `memo`, `status`, `height`, `confirmations`, `finalized`, `reason`, `expiry_height`; `-32006` if no withdrawal has that `request_id` |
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

A wrong or missing token is refused with HTTP 401 before any JSON-RPC
processing; every JSON-RPC error comes with HTTP 200.

## 8. Examples in TypeScript and Python

There is no SDK to install: any language that sends JSON over HTTP can call
the server, as with `monero-wallet-rpc`. Two short scripts show the three
flows (a deposit address, crediting finalized deposits once, and a withdrawal
that is never paid twice), with no dependencies:

- TypeScript: [exchange-examples/zoka-rpc.ts](exchange-examples/zoka-rpc.ts)
  (Node 23.6 or later runs it as is).
- Python: [exchange-examples/zoka_rpc.py](exchange-examples/zoka_rpc.py)
  (Python 3.8 or later, standard library only).

The core of both is one call:

```ts
async function call(method: string, params: object = {}) {
  const response = await fetch("http://127.0.0.1:18090/json_rpc", {
    method: "POST",
    headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  const reply = await response.json();
  if (reply.error) throw new Error(`${reply.error.code}: ${reply.error.message}`);
  return reply.result;
}

const { integrated_address } = await call("make_integrated_address", { tag: "42" });
const { deposits } = await call("get_deposits", { min_height: lastHeight - 30 });
const ready = deposits.filter((d) => d.finalized && d.tag !== null); // credit once by deposit_id
await call("transfer", { request_id: savedId, destination, amount_atoms: 1500000 });
```

```python
def call(method, **params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    request = urllib.request.Request("http://127.0.0.1:18090/json_rpc", data=body, headers={
        "Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=120) as response:
        reply = json.load(response)
    if "error" in reply:
        raise RuntimeError(reply["error"]["code"], reply["error"]["message"])
    return reply["result"]

address = call("make_integrated_address", tag="42")["integrated_address"]
ready = [d for d in call("get_deposits", min_height=last_height - 30)["deposits"]
         if d["finalized"] and d["tag"] is not None]  # credit once by deposit_id
call("transfer", request_id=saved_id, destination=destination, amount_atoms=1500000)
```

## 9. On the mainnet

The same software, methods and flows, with these differences:

| | Testnet | Mainnet |
| --- | --- | --- |
| `--network` | `testnet` | `mainnet` |
| Node API (default) | `127.0.0.1:9140` | `127.0.0.1:9240` |
| Coin | ZKA | ZOKA (the JSON fields keep their `_zka` names) |
| Addresses | `zqtest2…`, deposit addresses `zqtesti2…` | `ZQ…`, always 63 characters; deposit addresses are `ZQ…` too, with the customer code inside |
| Full address | `zqtest2…` (long form) | `ZQKEY…` |
| `get_info` → `network` | `zoka-quantic-testnet-v3` | `zoka-quantic-mainnet` |
| Checkpoints | 2 of 3 team keys | 2 of 3 team keys at launch; **4 of 6** within six months, three of them run outside the team, from a height announced in advance. Update the node and the wallet server before that height. |

A testnet node and a mainnet node can run on the same machine: they use other
ports and other data folders. Keep a separate wallet, token and RPC port for
each network, and give the mainnet its own network code in your backend, so
testnet balances and deposits never mix with mainnet ones. At start, check
that `get_info` returns the `network` you expect.

Three things that break code written for the testnet:

- **Letter case.** Testnet addresses are all lowercase; mainnet addresses are
  base58 and mix upper and lower case. Never change their case, and widen any
  rule in your code or database that expects lowercase. A rule that only
  checks the shape: `^ZQ[1-9A-HJ-NP-Za-km-z]{61}$`. `validate_address` is the
  real check: it verifies the checksum and says which kind the address is.
- **One shape for both kinds.** On the testnet the prefix tells a deposit
  address (`zqtesti2…`) from the wallet's own (`zqtest2…`); on the mainnet both
  are `ZQ…`. Use `validate_address` or `split_integrated_address` to tell them
  apart.
- **`ZQKEY…` is not a deposit address.** It is a full address (the long form);
  customers may paste it to withdraw to, and `transfer` accepts it.

A `ZQKEY…` address is about **1,760 characters**: a withdrawal form or a
database column capped at a few hundred characters refuses it. Raise the cap,
or ask customers for their `ZQ…` address (63 characters), which `transfer`
resolves through your node.

## 10. Security

- Keep the wallet server and its node on a private network; never expose
  either to the internet.
- Keep only the float you need in the hot wallet. Move the rest to a wallet
  whose recovery phrase stays offline.
- The recovery phrase restores the wallet; the files next to it are not a
  cache: `<name>.json.light` holds the notes of the withdrawals not mined yet,
  and `<name>.json.rpc-withdrawals` the withdrawal record. Both are synced to
  disk before they replace the last copy. If the state cannot be read
  (damaged, cut short), the wallet and its server stop with an error instead
  of starting over and freeing those notes: put back a copy from your backup
  or, once no withdrawal is pending, move the file away and the wallet reads
  the chain again. Back up the wallet folder, and the phrase offline.
- A wallet with more than one address (`new-address`) is restored with
  `restore --addresses N`, N being its number of addresses: a restore reads
  only the addresses it is told about from the first block, and an address
  added later is read from then on.
- Rotate the RPC token by restarting the server with a new one.

## 11. Testing on the testnet

- Test coins have no value: get them from the faucet at
  <https://faucet.zoka.network> (10 ZKA a day), or mine them. If you are
  integrating and need more, write to us and we send them.
- Explorer: <https://zokascan.cc>. Pay your own integrated address from
  ZSilent, ZKAPriv or the web wallet, and watch the deposit arrive with its tag.

## 12. Limits to know

- A block holds at most 16 payments: about 11,500 payments a day for the whole
  network. A network upgrade may raise it before the mainnet.
- Payments are private: the chain shows no amounts or addresses. What a payment
  publishes is described in the whitepaper.

## 13. Changes to the wallet server

- **Next release (fixes from the bug bounty of 26/12/2026)**: a withdrawal is
  `expired` only once a signed checkpoint covers its `expiry_height` (new
  field of `get_withdrawal`); before, a branch change could show a payment
  that was still valid as `expired`, and paying it again paid the order twice.
  After a branch change the wallet also holds such a payment again. A damaged
  wallet state stops the wallet instead of being replaced in silence, and
  state files are synced before they replace the last copy. The wallet never
  follows a branch that leaves the chain under a checkpoint it confirmed. The
  watch-only server reads `/scan2` and finalises a deposit only under a
  checkpoint whose block it read. A payment to the wallet's own integrated
  address is a deposit on both servers. `consolidate` leaves dust out.
  In the CLI: `restore --addresses N` and `show-view-key --index N`.
- **5.4.0**: nothing changes in the wallet server. The node gains
  `--tx-index yes`, so `GET /transactions/{txid}` finds a payment at any
  height (see [Setup](#2-setup)), and `GET /mining` with the difficulty,
  hashrate and block reward.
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
