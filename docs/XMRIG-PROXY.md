# Mining with many rigs: xmrig-proxy

Zoka Quantic is mined with XMRig (RandomX, `rx/0`) through the Stratum server
of a Zoka node. Every XMRig connected to a node mines solo: each block it finds
pays, in full, the address it logged in with. A farm with many rigs can put
[xmrig-proxy](https://github.com/xmrig/xmrig-proxy) between the rigs and the
node. The rigs connect to the proxy, the proxy keeps one connection to the
node, and every block pays the proxy's address.

```text
rig-01 ─┐
rig-02 ─┼──▶ xmrig-proxy :3334 ──one connection──▶ node's Stratum :3333
rig-nn ─┘      (mode nicehash)                     (ZSilent or the CLI miner)
```

- **It is not a pool.** Nothing splits the reward among the rigs: every block
  pays the proxy's address. How you share it with the owners of the rigs is up
  to you. Zoka runs no pool.
- **The node needs no change.** The node gives each Stratum connection its own
  extranonce, the upper 32 bits of the block's 64-bit nonce. In nicehash mode
  the proxy gives each rig its own top byte of the lower 32 bits, so up to 256
  rigs share one connection without repeating work. The node recomputes the
  hash of every share it receives.

**Status.** Tested on the testnet on 28 November 2026 (see [Tested](#tested)).
Zoka Quantic runs as a testnet today, with coins of no value.

## 1. What you need

- **A Zoka node with its Stratum on.** In ZSilent: the **Stratum** section. With
  the CLI miner, the node already runs it on `127.0.0.1:3333`
  ([packaging/cli-miner/README.md](../packaging/cli-miner/README.md)). By hand:
  `zoka quantic-pq-node serve … --stratum 127.0.0.1:3333`.
- **The address to mine to.** Your wallet's short address (`zqtest2…`, 57
  characters), published on that node: ZSilent and the CLI miner publish it for
  you. The full address works too, published or not.
- **xmrig-proxy**, from its [official releases](https://github.com/xmrig/xmrig-proxy/releases).
  Tested with **6.27.0**. Check the archive against the release's `SHA256SUMS`,
  and `SHA256SUMS.sig` against XMRig's key, fingerprint
  `9AC4 CEA8 E66E 35A5 C7CD DC1B 446A 5363 8BE9 4409`:

  ```sh
  gpg --import xmrig.asc   # doc/gpg_keys/xmrig.asc in github.com/xmrig/xmrig
  gpg --verify SHA256SUMS.sig SHA256SUMS
  sha256sum -c --ignore-missing SHA256SUMS
  ```

  On Windows, `Get-FileHash .\xmrig-proxy-6.27.0-windows-x64.zip` in
  PowerShell gives the hash to compare with its line in `SHA256SUMS`.

- **XMRig on each rig.** Tested with 6.25.0, the version the CLI miner
  downloads.

## 2. Configure the proxy

Start from the `config.json` that comes with the release and change only
`bind` and `pools`:

```json
{
  "bind": [{ "host": "0.0.0.0", "port": 3334, "tls": false }],
  "mode": "nicehash",
  "donate-level": 0,
  "pools": [
    {
      "url": "127.0.0.1:3333",
      "user": "<your zqtest2 short address>",
      "pass": "x",
      "algo": "rx/0",
      "keepalive": true,
      "tls": false
    }
  ]
}
```

- **`pools`:** the node's Stratum. It listens on `127.0.0.1` unless whoever runs
  the node opens it, so run the proxy on the node's computer. Leave the
  release's example pool (`donate.v2.xmrig.com`) out.
- **`bind`:** where the rigs connect. `0.0.0.0` opens the proxy to your local
  network; with every rig on the same computer, use `127.0.0.1`. Do not open it
  to the internet.
- **`mode`:** keep `nicehash`, the release's default. `simple` opens one
  connection to the node per rig, and the node takes 256 at most.
- **`donate-level`:** the share of the rigs' time that mines for XMRig's
  developer. The release sets 0. Zoka uses Monero's algorithm, so that time
  would mine Monero for them.

Then run `xmrig-proxy --config=config.json` (`start.cmd` on Windows).

## 3. Point the rigs at the proxy

```text
xmrig -o <the proxy's computer>:3334 -u rig-01 -p x -a rx/0
```

The login (`-u`) is only the rig's name in the proxy's statistics: blocks pay
the proxy's address, whatever the rigs write.

## 4. Check that it works

- **The node** counts the proxy as one miner, however many rigs are behind it:
  ZSilent's Stratum section, the CLI miner's `status`, or the `stratum` field of
  the node API's `GET /status` (connections, accepted and rejected shares,
  blocks found).
- **The proxy** logs every share the node accepts. Its HTTP API (`"http"` in
  `config.json`, on `127.0.0.1`) shows the rigs and their hashrate at `/1/summary`
  and `/1/workers`.
- **Shares** are 16 times easier than a block, and the node checks each one.
  Their target follows the network's difficulty, so a node receives about 16
  per block at most (one every 7 or 8 seconds), however many rigs mine through
  it.
- **Blocks** show up in the wallet of the proxy's address, spendable after 60
  blocks.
- **While the node downloads the chain** (5.1.3 and later), its Stratum turns
  logins away with the reason, and the proxy and the rigs retry by themselves:
  mining on an old tip would be wasted work.

## 5. Antivirus (Windows)

Windows Defender quarantines xmrig-proxy as `Program:Win32/Contebrew.A!ml`, as
it does with XMRig (`Trojan:Win64/HashvaultMiner`). If you verified the
download and want to run it: **Windows Security** → **Virus & threat
protection** → **Protection history**, open the entry, check that its file is
the one you verified, and choose **Actions** → **Restore** or **Allow on
device**. To undo it: **Allowed threats** → **Don't allow**.

## Tested

On 28 November 2026, on the testnet:

- **Setup:** xmrig-proxy 6.27.0, the official Windows x64 build (archive hash and
  signature checked), in nicehash mode, in front of the Stratum of ZSilent
  5.1.3 (node 5.1.1).
- **Login:** the full address (1,763 characters) of a new wallet that was used
  for nothing else. The chain does not show who a coinbase pays, so that wallet
  told which blocks came through the proxy.
- **Rigs:** two XMRig 6.25.0 behind the proxy. One ran 3 threads in fast mode
  (about 300 H/s), the other one thread in light mode (about 30 H/s).
- **Results in 10 minutes:** the node accepted 33 shares and rejected none,
  all through one connection. Block **12,075** was found through the proxy,
  and its 12 ZKA reached the test wallet.
