# Running a checkpoint authority on Zoka Quantic

For organizations and community members who run one of the keys that finalize
the Zoka Quantic mainnet. Written on 13 December 2026, for the plan that opens
the authority from 2 of 3 to 4 of 6 within six months of launch.

## 1. What an authority does

Every node validates every block on its own: proof of work, payments,
emission. On top of that, a set of authority keys signs **checkpoints**: «at
height H, the block of this chain is this hash». A checkpoint needs a
threshold of signatures. Once a node has one, it does not follow any branch
that contradicts it. Exchanges and wallets call a payment `finalized` when a
checkpoint covers its block.

- **The plan:** the mainnet launches with 2 of 3 keys, all run by the Zoka
  team. Within six months, three independent operators join, and from a
  published height the authority becomes **4 of 6**. From then on, neither
  the team alone nor the operators alone can sign: every checkpoint needs at
  least one key from each side.
- **What a key can do:** with others, choose which valid chain is canonical.
- **What it cannot do:** make an invalid block valid, create coins outside
  the emission, or spend anyone's funds. Nodes check all of that on their own.
- **Cadence:** each key signs every block that has 3 blocks on top of it, so
  a payment is final about 6 minutes after its first block, when enough keys
  are online. If too few sign, mining goes on and payments wait for their
  checkpoint.

The details are in [CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md)
(in Spanish): the format, partial signatures and rotation by height.

## 2. What you need

- **A Linux server** of your own, on all the time:
  - 64-bit Linux with glibc 2.30 or newer (the release is built on Debian 11);
  - 2 CPU cores or more and 4 GB of memory;
  - disk for the chain, which grows with use (see the capacity note
    published with the mainnet).

  Use a different provider from the team's servers if you can: the point of
  independence is that no single company holds most of the keys.
- **Uptime.** With 4 of 6, the team's three keys always need at least one
  operator online. If all three operators are offline at once, no payment
  becomes final until one is back. Monitor your node and fix it the same day.
- **No open port is required.** The node gathers and shares partial
  signatures over the connections it opens itself. An open P2P port still
  helps the network.
- **Updates before announced heights.** Rule changes and authority rotations
  happen at a height published with about two weeks of margin (about 10,000
  blocks). A node that has not updated stops following checkpoints past that
  height.

## 3. The key ceremony

You create your key on your own server. The private halves never leave it,
apart from your offline backup. The team never sees them.

1. **Create the key**, in a folder only the node's user can read:

   ```text
   install -d -m 0700 /var/lib/zoka-authority
   zoka quantic-pq-node authority-keygen --network mainnet \
     --authority /var/lib/zoka-authority --label "<your name>"
   ```

   It never overwrites a key. It prints an `entry` with the two public halves
   (`ed25519` and `mldsa65`) and your label.
2. **Encrypt it on disk**, with a long random password:

   ```text
   ZOKA_AUTHORITY_PASSWORD=… zoka quantic-pq-node authority-encrypt \
     --authority /var/lib/zoka-authority
   ```

   It checks that both halves read back before replacing them. The plain
   copies stay next to them as `*.plain-backup`. Delete those after your node
   has signed its first checkpoint with the encrypted files.
3. **Back it up offline:** copy the two encrypted files
   (`checkpoint-authority.key` and `checkpoint-authority-mldsa.key`) to
   removable media. Keep the password apart from them, also offline. To
   restore on a new server, put the two files back in a `0700` folder and give
   the node the same password.

   Do not use `authority-backup` or `authority-restore` for this.
   `authority-backup` only accepts a key that is already in a published
   release. `authority-restore` writes keys under Windows user protection,
   which a Linux server does not have.
4. **Send the team only the `entry`**: the label and the two public halves.
   The team adds it to the chain's authority file
   (`crates/zoka-light/authority/quantic-mainnet.json`) in a rotation at the
   announced height. The label is how your key appears in that public file.

## 4. Running the node

The node reads the password from the environment. With systemd, keep it in a
root-only file:

```text
# /etc/systemd/system/zoka-authority.service (excerpt)
EnvironmentFile=/root/zoka-authority.env        # ZOKA_AUTHORITY_PASSWORD=…
ExecStart=/usr/local/bin/zoka quantic-pq-node serve --network mainnet \
  --db /var/lib/zoka-node/db --identity /var/lib/zoka-node/node.identity \
  --api 127.0.0.1:9240 --authority /var/lib/zoka-authority
```

- Install the release that carries the rotation **before** its height. Your
  key loads at start and begins to sign when the height arrives. Before it,
  the node runs as a normal node.
- **Check it works:**
  - `GET http://127.0.0.1:9240/status` shows `checkpoint.height` a few blocks
    below `height`, and it keeps moving;
  - the log shows your node signing each block once it has 3 on top.
- **Watch it:** alert when `/status` stops answering, when `height` stops
  moving, or when `checkpoint.height` falls more than about 10 blocks behind.

## 5. Rules

- **One key, one machine.** Never run the same key on two nodes at once. Each
  node records the last height it signed so it never signs two blocks at the
  same height. Two copies could, and that is how a key gets rotated out.
- **Never restore an old copy of a signing node's database** on a running
  authority. If you must rebuild the node, keep the key folder, start a fresh
  database and let it sync.
- **Never sign by hand** a hash that is not a real block of the chain.
- **Tell the team at once** if the key may be lost or exposed. A lost key is
  replaced by a rotation at a later height. An exposed one is rotated with
  less margin, because one key signs nothing alone, but two would.
- **Leaving** is also a rotation: tell the team, keep the node running until
  the height that removes your key, then shut it down.

## 6. Contact

`zokanetwork@proton.me` for the ceremony, rotations and incidents. Security
reports follow [SECURITY.md](../SECURITY.md).
