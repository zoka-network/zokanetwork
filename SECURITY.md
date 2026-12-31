# Security policy

Zoka Quantic runs as a testnet. Testnet coins have no value, but the mainnet
will use the same software, so a bug found now protects real funds later.

## Reporting a vulnerability

> **Season 2 of the bug bounty opens on 20 January 2027, 16:00 UTC, and closes
> on 27 January 2027, 16:00 UTC.** Season 1 is over: see its
> [results](https://github.com/zoka-network/Docs#bug-bounty-season-1--results)
> and [how winners claim](https://zoka.network/#bounty/claim).

**Do not open a public issue.** Season 2 takes reports only between those two
dates and only through the form at
[zoka.network/#bounty](https://zoka.network/#bounty), signed in with GitHub.
Reports by email or any other channel are not reviewed. If you find something
before the season opens, keep it private and send it on the day.

Every report gives:

- the tag or commit you tested: `v5.6.4` (ZKAPriv: `v4.2.8`) or a newer one;
- the file and line of the root cause, and the cause in one sentence;
- a reproduction (a test, a short program or the exact commands), the output
  it gave you and whether you ran it;
- what an attacker gains;
- how you would like to be credited (or that you prefer not to be).

The form encrypts the report in your browser. Your account page shows its
number, its hash, when it reached the server and its status. We publish a fix
first and the details after, at most 90 days after your report unless we agree
on another date with you.

## Scope

What is in scope, what is not, and the properties that must hold are in
[docs/EXTERNAL-REVIEW.md](docs/EXTERNAL-REVIEW.md). In short:

- **In scope:** the transfer circuit and its proof configuration, the ledger
  and consensus rules, the node, the networking code, checkpoints, address
  formats and note encryption, the wallet engine and the wallets built on it
  (command line, exchange JSON-RPC server, ZSilent, ZKAPriv, the browser
  wallet), and release signing.
- **Out of scope:** the retired Zenith network, third-party libraries used as
  intended, attacks that need control of the victim's device, social
  engineering, and plain volume attacks.

## Severity

| Severity | Examples |
| --- | --- |
| Critical | Creating value (inflation), spending someone else's notes, a double spend that a node accepts, a proof that verifies for a false statement |
| High | Revealing who paid whom or how much in a transfer; making nodes accept a checkpoint without k valid hybrid signatures; a chain split between up-to-date nodes; a wallet paying twice or paying an address it did not check |
| Medium | Crashing or stalling nodes or wallets with small inputs; making a wallet show a wrong balance; leaking a view key or wallet file contents |
| Low | Issues that need unlikely conditions, or that leak little |

## Rewards

The bug bounty program is how the people who use the network take part in
reviewing it. Rewards are paid in ZOKA from the Community treasury wallet,
whose view key is public, so anyone can check every payment on the treasury
page of the explorer.

| Severity | Reward, up to |
| --- | --- |
| Critical | 17,875 ZOKA, the season's cap |
| High | 15,000 ZOKA |
| Medium | 3,000 ZOKA |
| Low | 500 ZOKA |

- Season 2 pays at most 17,875 ZOKA in total. If a reward is larger than what
  is left of the season's cap, it is paid what is left and the season closes.
- In the first year after the mainnet launch the program pays at most
  200,000 ZOKA in total, 20 % of the Community wallet's 1,000,000.
- Only a report whose reproduction runs on the season's tag and shows the
  problem is rewarded. The impact and the quality of the reproduction set the
  amount within each level.
- The first report of an issue is the one rewarded: the first one that reached
  the server. Reports of the same root cause count as one, and the root causes
  on the list of known issues at
  [zoka.network/#bounty](https://zoka.network/#bounty) count as duplicates.
- Issues found on the testnet count when the same code runs on the mainnet.
- Give your mainnet `ZQ…` address once, from your account page or with a
  report, before mainnet block 20,000: a reward without an address by then is
  forfeited. Payments go out automatically from block 22,000, once the fix has
  shipped.
- Every reward is paid whole, in a single payment, whatever its amount.
- The team and people paid to work on Zoka are not eligible.
- Breaking the rules for testing below, using an issue against other people's
  funds or publishing it before the fix rules out the reward.

## Accounts

- Your GitHub account must be at least 180 days old. One person, one account:
  several accounts of the same person void all of their reports.
- Up to 3 reports a day per account, and 10 open at a time.
- Three reports closed as invalid (not a bug, out of scope, claims that do not
  hold) exclude the account for the rest of the season.
- You may use AI tools. You answer for every claim in your report.

## Rules for testing

- Test on the **testnet** or on a local chain (`--network regtest`). Never
  against mainnet funds or other people's wallets.
- Do not attack the public seed nodes, relays, explorer or faucet with traffic
  floods. Run your own node to test denial-of-service ideas.
- Do not publish a vulnerability before it is fixed.

Research done in good faith under these rules is welcome. We will not take
legal action against it.

## Verifying releases

Every release is signed with a hybrid Ed25519 + ML-DSA-65 key. How to check a
download: [docs/release-verification.md](docs/release-verification.md).
