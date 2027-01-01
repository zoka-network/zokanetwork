# Verifying Zoka Quantic releases

Every release of the node and CLI miner, ZSilent and ZKAPriv publishes these
files next to its downloads:

- `SHA256SUMS.txt`: the SHA-256 of each file in the release.
- `SHA256SUMS.txt.sig`: a hybrid signature of that list, made with **Ed25519
  and ML-DSA-65** (FIPS 204) over the same message. Both halves must verify:
  forging the signature requires breaking Ed25519 *and* ML-DSA-65.
- `SHA256SUMS.txt.slh-dsa.sig`: a third signature of the same message, made
  with **SLH-DSA-SHA2-128s** (FIPS 205). SLH-DSA is built only from a hash
  function, so it does not rest on the lattice problems behind ML-DSA. When a
  release has this file, all three signatures must verify.

Releases published before the third signature have only the first two files.

The release keys are used only for releases. They are not the checkpoint key,
and their signatures use their own domain (`ZOKA release SHA256SUMS v1`), so a
release signature can never pass for a checkpoint or the other way round.

## The release keys

### Ed25519 + ML-DSA-65

Fingerprint (SHA-256 of the hybrid public key):

```text
61c2afa5 67d79ad5 c43a89c5 82656f55 ffc888a5 4ac06ddc 8445dece 63ed5c99
```

The public key is in [docs/keys](keys/): `zoka-release-ed25519.pem`,
`zoka-release-ml-dsa-65.pem` and `zoka-release-key.hex` (the hybrid key, as
`zoka` reads it). The same fingerprint is published on zoka.network. Compare it
from more than one place before you trust it.

### SLH-DSA-SHA2-128s

Fingerprint (SHA-256 of the 32-byte public key):

```text
cb389e36 689772db e7b817ec 2281fb96 604b7648 0fffab36 7205f711 4ac65bc7
```

The public key is [docs/release-slh-dsa.pub.pem](release-slh-dsa.pub.pem).

## 1. Check the files against the list

```sh
# Linux, macOS or Git Bash on Windows, in the folder with the downloads
sha256sum -c --ignore-missing SHA256SUMS.txt
```

```powershell
# Windows PowerShell: compare with the line of that file in SHA256SUMS.txt
Get-FileHash .\ZSilent-Core-5.6.4.msi -Algorithm SHA256
```

Do not run a file whose checksum does not match.

## 2. Check the signature of the list

### With OpenSSL 3.5 or later (no Zoka software needed)

OpenSSL 3.5 added ML-DSA and SLH-DSA. Git for Windows ships it (`openssl
version` in Git Bash); for older systems, see below. In the folder with
`SHA256SUMS.txt`, its two signature files and the three `.pem` files:

```sh
# The exact bytes that were signed: the domain, one 0x1f byte, then the list.
{ printf 'ZOKA release SHA256SUMS v1\037'; cat SHA256SUMS.txt; } > signed-message.bin
sed -n 's/^ed25519: //p'   SHA256SUMS.txt.sig | xxd -r -p > ed25519.sig.bin
sed -n 's/^ml-dsa-65: //p' SHA256SUMS.txt.sig | xxd -r -p > ml-dsa-65.sig.bin

openssl pkeyutl -verify -pubin -inkey zoka-release-ed25519.pem -rawin \
  -in signed-message.bin -sigfile ed25519.sig.bin
openssl pkeyutl -verify -pubin -inkey zoka-release-ml-dsa-65.pem -rawin \
  -in signed-message.bin -sigfile ml-dsa-65.sig.bin \
  -pkeyopt 'context-string:ZOKA release SHA256SUMS v1'
openssl pkeyutl -verify -pubin -inkey release-slh-dsa.pub.pem -rawin \
  -in signed-message.bin -sigfile SHA256SUMS.txt.slh-dsa.sig \
  -pkeyopt 'context-string:ZOKA release SHA256SUMS v1'
```

All three must print `Signature Verified Successfully`. ML-DSA-65 and SLH-DSA
also sign the domain as their context string, so those two commands need the
`-pkeyopt`. `SHA256SUMS.txt.slh-dsa.sig` is the raw signature (7,856 bytes),
so it needs no conversion.

To check that the two `.pem` files are the published key, rebuild its
fingerprint from them (one version byte, then both raw keys):

```sh
{ printf '\001'
  openssl pkey -pubin -in zoka-release-ed25519.pem -outform DER | tail -c 32
  openssl pkey -pubin -in zoka-release-ml-dsa-65.pem -outform DER | tail -c 1952
} | sha256sum
```

and the SLH-DSA fingerprint from its raw 32-byte key:

```sh
openssl pkey -pubin -in release-slh-dsa.pub.pem -outform DER | tail -c 32 | sha256sum
```

### If your OpenSSL is older than 3.5

Before 3.5, OpenSSL does not know ML-DSA or SLH-DSA: the commands for those
two keys fail with an error and only Ed25519 can be checked. That is not a
pass. Use an OpenSSL 3.5 or later instead:

- Windows: Git Bash, from Git for Windows.
- Linux: a distribution that ships OpenSSL 3.5 or later, such as Debian 13,
  or a container of one; or OpenSSL built from source (openssl.org).
- macOS: the `openssl` that comes with the system is LibreSSL, which has
  neither. Homebrew's `openssl@3` works once it is 3.5 or later; call it by
  its full path, `$(brew --prefix openssl@3)/bin/openssl`.

`openssl version` prints the version you are running.

### With zoka

```sh
zoka release verify SHA256SUMS.txt
```

It checks the signature with the release key compiled into `zoka`, then the
SHA-256 of every listed file that sits in the same folder. Use a `zoka` you
already trust (the one you run, or one built from source): a fresh download
cannot vouch for itself, so check a first download with OpenSSL.

Only the files marked `OK` are verified. `zoka release verify` fails if any
file does not match, and also if it could check none (for example, when
`SHA256SUMS.txt` is not in the folder with the downloads). It warns about the
listed files it did not check (`not here`, or `skipped` for a name with
folders) and about the files in the folder that the list does not name (`not
listed`): nothing vouches for those. With `--all` every listed file must be
there and match, and every other file in the folder must be listed:

```sh
zoka release verify --all SHA256SUMS.txt   # a folder with the whole release
```

`zoka release verify` checks the hybrid signature only. Check the SLH-DSA
signature with OpenSSL.

## 3. Build from source (optional)

The release notes name the commit and tag each binary was built from:

```sh
git clone https://github.com/zoka-network/zokanetwork.git
cd zokanetwork
git checkout v5.6.4
cargo build --release --locked --features randomx,quantic-pq --bins
```

## For maintainers

The private key lives on the team's PC, protected for its Windows user
(DPAPI), with a password-encrypted copy kept apart (`zoka release backup`).
After building a release and writing its `SHA256SUMS.txt`:

```sh
zoka release sign SHA256SUMS.txt     # writes SHA256SUMS.txt.sig, never overwrites
zoka release verify --all SHA256SUMS.txt   # checks it with the compiled key, and every file
```

`zoka release sign` refuses to sign with a key other than the one compiled into
that `zoka`.

The SLH-DSA key is kept the same way: an encrypted PKCS#8 file whose random
password is protected for the Windows user (DPAPI), with a copy encrypted with
its own password kept apart. `scripts/release-slh-dsa.ps1` handles it (it needs
OpenSSL 3.5 or later; until the mainnet opens it is in the `firma-slh-dsa`
branch):

```powershell
.\scripts\release-slh-dsa.ps1 -Firmar    <full path>\SHA256SUMS.txt   # writes SHA256SUMS.txt.slh-dsa.sig, never overwrites
.\scripts\release-slh-dsa.ps1 -Verificar <full path>\SHA256SUMS.txt
.\scripts\release-slh-dsa.ps1 -Huella
```

`-Firmar` refuses a key whose public half is not
`docs/release-slh-dsa.pub.pem`, and checks the new signature before it keeps
it.
