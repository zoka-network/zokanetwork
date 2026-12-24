# Zoka Quantic Mainnet CLI miner

Mine **Zoka Quantic Mainnet** from a terminal, without the desktop wallet. This
package is the Zoka node (`zoka`, the same one ZSilent runs inside) plus a few
scripts that create a wallet, download XMRig, start the node so XMRig can mine
through it, and show your balance.

> **Prefer an app?** Use **ZSilent**, the official desktop wallet for Windows:
> the same node and the same network, with buttons instead of commands.

- **Real coins.** The mainnet's coin is **ZOKA**. Your 24 words are your
  wallet: whoever has them can spend it, and nobody can give them back to you.
- **Private and post-quantum.** Rewards and payments are shielded notes, with
  STARK proofs and X-Wing encryption: the chain does not show which address
  receives them.
- **No open ports.** The node reaches its peers over QUIC, through Zoka's
  relays and n0's. Nothing to change on your router, and no Tor to install.

## What's inside

| File | What for |
| --- | --- |
| `zoka` / `zoka.exe` | The Zoka Quantic node and wallet (the version in the package's name) |
| `zoka-miner.ps1` / `zoka-miner.sh` | One script for every step below |
| `*.cmd` (Windows) | Double-click shortcuts to that script, numbered in order: `1-create-wallet`, `2-get-xmrig`, `3-start-mining` |
| `network` | Says `mainnet`: the scripts read the network, the data folder and the ports from it. Do not edit it |
| `SHA256SUMS.txt` | The hashes of every file in the package |

**XMRig is not included:** antivirus programs flag CPU miners, so a package
with it inside would be blocked. Step 3 downloads the official one for you.
Everything the miner writes (the chain, the node's identity, the wallets, XMRig)
stays in this folder.

## Requirements

- A 64-bit processor and **4 GB of RAM or more**: XMRig uses about 2.5 GB.
- **Windows 10 or 11** (x64), or **Linux x86-64** with glibc 2.31 or newer
  (Ubuntu 20.04 or Debian 11 onwards).
- An internet connection. Nothing to open on your router.

## 1. Verify the download

Compare the file's SHA-256 with the one in the release's `SHA256SUMS.txt`:

```powershell
# Windows (PowerShell)
Get-FileHash .\zoka-cli-miner-mainnet-<version>-windows-x64.zip -Algorithm SHA256
```

```bash
# Linux
sha256sum zoka-cli-miner-mainnet-<version>-linux-x64.tar.gz
```

If they do not match, do not run it: download it again from the official
release. `SHA256SUMS.txt` is itself signed with Zoka's release key; how to
check the signature:
[docs/release-verification.md](https://github.com/zoka-network/zokanetwork/blob/main/docs/release-verification.md).

## 2. Create your wallet

- **Windows:** unzip the package anywhere (for example in Documents) and
  double-click **`1-create-wallet.cmd`**.
- **Linux:** `tar xzf zoka-cli-miner-mainnet-<version>-linux-x64.tar.gz`, `cd`
  into the folder and run `./zoka-miner.sh create-wallet`.

Choose a password (at least 8 characters). Then you will see **24 words**:
**write them down on paper and keep them safe.** They are the only way to
recover the wallet, they are shown only once, and whoever has them can spend
your coins. Do not keep them in a photo, an email or a cloud note.

You also get your **address** (63 characters, starting with `ZQ`). That is the
one you share to get paid.

Already have a mainnet wallet, for example in ZSilent? Use
**`restore-wallet.cmd`** or `./zoka-miner.sh restore-wallet` with your 24 words.

## 3. Get XMRig

The node does not mine by itself: [XMRig](https://xmrig.com), the RandomX
miner (`rx/0`, Monero's algorithm), mines through the node's Stratum server.
Every block it finds pays your wallet in full: this is solo mining through
your own node, not a shared pool.

- **Windows:** double-click **`2-get-xmrig.cmd`**.
- **Linux:** `./zoka-miner.sh get-xmrig`

It downloads **XMRig 6.25.0**, the version Zoka is tested with, from its
[official releases](https://github.com/xmrig/xmrig/releases/tag/v6.25.0),
checks it against the official SHA-256 and unpacks it next to the scripts, in
`xmrig-6.25.0`. If the hash does not match, it deletes the download and unpacks
nothing. The verified download stays in that folder, so `xmrig.exe` can be
unpacked again without downloading it.

| File | Official SHA-256 |
| --- | --- |
| `xmrig-6.25.0-windows-gcc-x64.zip` | `3d4b59dafc50900414aa93cdba7cd7f929137ee58e3e8285f7db1c05d1ac327c` |
| `xmrig-6.25.0-linux-static-x64.tar.gz` | `4732cee4ffad920392fa35e432b77294f2cdf69fbb73491a7dff8b649336f888` |

To do it by hand, download that file from the same page, check its hash and
unpack it inside this package's folder: the `xmrig-6.25.0` folder it comes with
works as it is. To use an XMRig you already have:
`zoka-miner.ps1 mine -Xmrig C:\path\xmrig.exe` or
`./zoka-miner.sh mine --xmrig /path/xmrig`.

### If the antivirus removes it (Windows)

Windows Defender flags CPU miners, XMRig included, as trojans
(`Trojan:Win64/HashvaultMiner`): it deletes them, or stops them as they start.
When that happens, `2-get-xmrig.cmd` and `3-start-mining.cmd` show what
Defender detected, open **Windows Security** on **Protection history** and
wait for you:

1. Open the XMRig entry (Windows may ask for administrator permission to show
   it) and check that its file is inside this package's folder.
2. Choose **Actions** → **Allow on device** (or **Allow**). If it only offers
   **Restore**, restore it, then choose **Allow on device** in the new entry
   that appears.

The script carries on by itself as soon as you allow it. It unpacks
`xmrig.exe` again from the verified download it keeps in `xmrig-6.25.0`, and
mining resumes. Nothing in this package changes your antivirus: allowing it is
your decision, and it applies to that detection on the whole computer.

To undo it: **Virus & threat protection** → **Allowed threats** → **Don't
allow**. Other antivirus programs have the same option, an exception for that
file: with them, the script shows these steps and you run it again. From the
Windows zip, `2-get-xmrig.cmd` takes only `xmrig.exe`: the `WinRing0x64.sys`
driver that comes with it is blocked too, and XMRig mines without it.

## 4. Mine

- **Windows:** double-click **`3-start-mining.cmd`**.
- **Linux:** `./zoka-miner.sh mine`

The script starts the node, which connects to the network and downloads the
chain, showing how far it is (`Downloading the chain: block … of …`; the first
time it takes a while). It publishes your address, so anyone can pay you with
it, and starts XMRig as soon as the node is in step with the network: mining on
an old tip would be wasted work. XMRig uses every CPU thread but one. To change
that: `zoka-miner.ps1 mine -Threads 2` (Windows) or
`./zoka-miner.sh mine --threads 2` (Linux). **Ctrl+C** stops both.

The script watches what it started: if XMRig closes, it starts it again 10
seconds later, and if the node stops, it brings both back after 15 seconds. Only
Ctrl+C (or closing the window) stops mining.

If the script does not find XMRig, it leaves the node waiting and shows the
command to start XMRig yourself in another window:

```text
xmrig -o 127.0.0.1:3334 -u miner -p x -a rx/0
```

Each block pays **12 ZOKA** to your wallet. They can be spent after **60
blocks**, about two hours at the intended pace of one block every two minutes.

### Several computers

The Stratum listens on this computer only. To mine with other computers for
the same wallet, put xmrig-proxy in front of the node: the rigs connect to the
proxy, and the proxy keeps one connection to the node. Guide:
[docs/XMRIG-PROXY.md](https://github.com/zoka-network/zokanetwork/blob/main/docs/XMRIG-PROXY.md).

## 5. Check your balance

With the miner running, open another window and run **`check-balance.cmd`**
(Windows) or `./zoka-miner.sh balance` (Linux). It asks for the wallet's
password. With the node off, it shows the balance as of the last time it ran.

Other commands: **`show-address.cmd`** / `./zoka-miner.sh address` shows your
address, and **`status.cmd`** / `./zoka-miner.sh status` shows the height, the
peers and the connected miners.

## 6. See your balance anywhere: the view key

**`show-view-key.cmd`** (Windows) or `./zoka-miner.sh view-key` (Linux) shows
your wallet's **view key** (`zqview2…`). Paste it in the **My wallet** page of
the mainnet explorer (https://explorer.zoka.network/wallet): the explorer downloads the
chain's encrypted outputs and opens them inside your browser, so it shows your
balance and every payment without the key ever leaving the page.

- It **cannot spend**: spending needs your 24 words. A Zoka Quantic wallet has
  no separate spend key.
- Whoever holds it sees every payment of the wallet, past and future. Share it
  only as you would a bank statement: it cannot be revoked. If it leaks, send
  your coins to a new wallet.

## Tor mode (optional)

By default the node connects to its peers directly or through relays (Zoka's
and n0's), and they see your IP address (your payments stay private either
way). With **Tor mode** the node reaches the network only through Tor, to the
network's onion seeds: peers and relays no longer see your IP, and your
internet provider does not see that you use Zoka. It is slower to sync, and a
block you mine takes a few seconds longer to reach the network.

1. Have Tor running: Tor Browser open (its port is `127.0.0.1:9150`), or the
   Tor service (`127.0.0.1:9050` on Linux).
2. Start mining with the port: `zoka-miner.ps1 mine -Tor 127.0.0.1:9150`
   (Windows) or `./zoka-miner.sh mine --tor 127.0.0.1:9050` (Linux).

If Tor is not running, the node does not start: it never falls back to a
direct connection.

## Start mining with the computer

So that mining comes back by itself after a restart:

- **Windows:** double-click **`start-with-windows.cmd`**. It adds a shortcut to
  your Startup folder that opens mining minimized each time you sign in, with
  no password. **`dont-start-with-windows.cmd`** removes it.
- **Linux:** `./zoka-miner.sh autostart` installs a systemd user service that
  starts with the system and restarts if it stops. `./zoka-miner.sh autostart --off`
  removes it, and `journalctl --user -u zoka-mainnet-miner-miner.service -f`
  shows its output. On a server where nobody logs in, run once
  `sudo loginctl enable-linger $USER` so it runs from boot.

Both keep the options you give them (`-Threads 2`, `--threads 2`, `-Tor …`).
They have their own names, so the testnet kit can start with the computer too.

## Help the network: keep a node running

Every node that stays online all day makes the network sturdier, and an
always-on node can become a **seed**, one of the nodes compiled into Zoka so
new nodes find the network.

- Leave **`3-start-mining.cmd`** / `./zoka-miner.sh mine` running. Without XMRig
  the node still runs and serves the chain; with it, it also mines.
- To offer it as a seed, run **`show-node-id.cmd`** / `./zoka-miner.sh node-id`
  and send both ids to the Zoka team on Discord. They are public; they never
  give access to your wallet or your node. The team adds them to the network
  document of the next release.
- A seed's IP address is visible to the nodes that connect to it, like any
  node's. Keep the `node` folder: the ids live in it, and a new folder means a
  new identity.

## Your data and your backups

- Everything is in **`data/quantic-mainnet`**, next to the scripts:
  - `node`: the chain and the node's identity;
  - `wallets`: your wallets, encrypted with their password;
  - `wallet-mirror`: the copy of the chain the wallets read.
- **Do not copy the `node` folder to another computer.** Two nodes with the same
  identity get in each other's way on the network. Every install creates its
  own.
- Your **24 words** are the backup. With them you can restore the wallet in this
  package or in ZSilent, on any computer.
- You can also make an encrypted copy in a file:
  `zoka quantic-pq-wallet backup --network mainnet --dir data/quantic-mainnet --name miner --out <file>`

## Ports

| Port | What for |
| --- | --- |
| `127.0.0.1:9280` | The node's local API (the scripts use it) |
| `127.0.0.1:3334` | The Stratum for XMRig (`-StratumPort` / `--stratum-port` changes it) |

Both listen on this computer only. Towards the internet the node uses QUIC
(UDP) and the relays of Zoka and n0, with no open ports.

The API does not clash with ZSilent's (9240) or with the testnet kit's (9180).
The Stratum uses the same port as ZSilent's on the mainnet, though: if its
Stratum is on, the script takes the next free port and says so, or choose one
with `zoka-miner.ps1 mine -StratumPort 3335` or
`./zoka-miner.sh mine --stratum-port 3335`. Either way, do not mine with both at
once: they share the same CPU.

## Troubleshooting

- **"A node is already running":** another window has the miner running. Close
  it first.
- **"The node stopped", or the node does not start:** the details are in
  `data/quantic-mainnet/node-errors.log`.
- **XMRig does not connect:** check that no other program (ZSilent, for example)
  uses the Stratum port and that the node is still running (`status`).
- **XMRig closes right after starting:** usually the antivirus. If it was
  Windows Defender, the script says so and waits for you to allow it (step 3);
  otherwise it shows XMRig's exit code.
- **Windows warns about the program:** the binaries carry no Windows code
  signature. Verify the SHA-256 and the release signature (step 1): if they
  match, the file is the official one.

## Running the commands by hand

The scripts only call `zoka`. To use it by hand, pass
`--network mainnet --dir data/quantic-mainnet`. For example, to send, with the
node running:

```text
zoka quantic-pq-wallet send --network mainnet --dir data/quantic-mainnet --name miner --to <address> --amount 5 --password-env ZOKA_CLI_PASSWORD --peer data/quantic-mainnet/node/peer.json --api http://127.0.0.1:9280
```

`zoka quantic-pq-wallet help` lists the wallet's commands, and
`zoka quantic-pq-node help` the node's. The password always goes through an
environment variable (`--password-env`), never as an argument.
