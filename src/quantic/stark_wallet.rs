//! `quantic-pq-wallet`: STARK v2 wallets behind the JSON contract of the v1
//! `quantic-wallet`, so ZSilent keeps its calls and models.
//!
//! Wallets are `<dir>/wallets/<name>.json` in the `quantic-pq` format, so the
//! explicit-path tools open them too. Balance, history and payments run on
//! the light engine of ZKAPriv and the web wallet ([`LightWallet`]): its
//! state, sealed with a key of the seed, sits beside the wallet file
//! (`<name>.json.light`), and each call reads only the blocks that are new
//! since the last one, as `/scan2` pages of the wallet's own node, without
//! the proofs. Until 25/11/2026 each call rebuilt the whole ledger from a
//! mirror of the chain (`<dir>/wallet-mirror`, no longer used): about 30 s
//! and 2 GB read per call at height 9,741, growing with the chain. The
//! node's loopback API (`--api`) also resolves short addresses, takes
//! payments and publishes the wallet's address. `--peer` is still accepted
//! and ignored. Unlike `quantic-pq wallet-create`, `new` prints the recovery
//! phrase once, as the v1 wallet did: ZSilent shows it to be written down.
//!
//! Every reply is one JSON line (`--json`) after anything the node code may
//! print while syncing, so a caller reads the last line.

use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use bip39::{Language, Mnemonic};
use rand::RngCore;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{
    stark::{
        protocol::{
            integrated::{random_tag, tag_allowed, tag_memo, zoka_id_input, IntegratedAddress},
            light::{LightWallet, MAX_ADDRESSES},
            scan::{ScanPage2, MAX_SCAN_BLOCKS, MAX_SCAN_PAGE_BYTES},
            transaction::Transaction,
            wallet::{Account, Address, ShortAddress},
        },
        Profile,
    },
    stark_cli::{self, error, flag, option, required, WalletFile},
    stark_directory::AddressRecord,
};
use crate::economics::{format_zka_amount, parse_zka_amount};

const USAGE: &str = "usage: zoka quantic-pq-wallet <new|generate-phrase|restore|address|addresses|new-address|publish-address|integrated-address|parse-address|list|balance|history|estimate-fee|send|show-phrase|show-view-key|change-password|backup|import-backup> --network testnet|mainnet|regtest --dir DIR [--name WALLET | --address ITS_ADDRESS] [--password-env VAR | --password-file FILE | --password-stdin] [--api http://127.0.0.1:9140 (mainnet: 9240)] [history: --limit N] [show-view-key: --incoming] [show-view-key: --index N] [restore: --phrase-env VAR or the phrase on stdin] [restore: --addresses N (1 to 8, default 1)] [estimate-fee and send: --amount COINS (ZKA; ZOKA on the mainnet)] [send: --to FULL_SHORT_OR_INTEGRATED [--memo TEXT]] [integrated-address: --tag N] [parse-address: --address TEXT] [change-password: --new-password-env VAR] [backup: --out FILE] [import-backup: --file FILE] [--json]";
const DEFAULT_API: &str = "http://127.0.0.1:9140";
/// The node API a wallet of `profile` asks without `--api`: 9140 on the
/// testnet (and regtest), 9240 on the mainnet, as `Profile::default_api`.
pub(crate) fn default_api(profile: Profile) -> String {
    if profile.default_api() == "127.0.0.1:9140" {
        DEFAULT_API.to_string()
    } else {
        format!("http://{}", profile.default_api())
    }
}
const MAX_API_REPLY: usize = 1024 * 1024;
const MAX_NAME: usize = 64;
/// Pages of `/scan2` one call reads before it answers (100 blocks each): a
/// wallet that starts from block 1 reads 40,000 blocks in its first call,
/// and the rest in the next ones.
const LIGHT_PAGE_BUDGET: usize = 400;
/// What a sealed light state may weigh: its ledger grows with the chain's
/// notes (about 100 bytes each).
const MAX_LIGHT_STATE_BYTES: usize = 1 << 30;
const LIGHT_MAGIC: &[u8; 8] = b"ZQLIGHT1";
const LIGHT_KEY_CONTEXT: &str = "ZOKA quantic light wallet state v1";

/// The wallets of one chain under `--dir`.
struct Store {
    dir: PathBuf,
    profile: Profile,
}

impl Store {
    fn wallets(&self) -> PathBuf {
        self.dir.join("wallets")
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        let valid = !name.is_empty()
            && name.len() <= MAX_NAME
            && !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !valid {
            return Err(format!(
                "invalid wallet name {name:?}: up to {MAX_NAME} letters, digits, '-', '_' or '.'"
            ));
        }
        Ok(self.wallets().join(format!("{name}.json")))
    }

    /// Name and address of every wallet of this chain, by name.
    fn list(&self) -> Vec<(String, String)> {
        let Ok(entries) = fs::read_dir(self.wallets()) else {
            return Vec::new();
        };
        let mut wallets: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                let name = path
                    .file_name()?
                    .to_str()?
                    .strip_suffix(".json")?
                    .to_string();
                let (file, profile) = stark_cli::read_wallet(&path).ok()?;
                (profile == self.profile).then_some((name, file.address))
            })
            .collect();
        wallets.sort();
        wallets
    }

    /// `--name`, or the wallet whose full or short address is `--address`.
    fn select(&self, args: &[String]) -> Result<(String, PathBuf), String> {
        let name = match (option(args, "--name"), option(args, "--address")) {
            (Some(name), _) => name.to_string(),
            (None, Some(address)) => {
                let address = address.trim();
                self.list()
                    .into_iter()
                    .find(|(_, own)| {
                        own == address
                            || Address::decode(own, self.profile.network)
                                .and_then(|full| full.short())
                                .is_ok_and(|short| short == address)
                    })
                    .map(|(name, _)| name)
                    .ok_or("no Zoka Quantic v2 wallet here has that address")?
            }
            (None, None) => "default".to_string(),
        };
        let path = self.path(&name)?;
        if !path.exists() {
            return Err(format!("no wallet named {name}"));
        }
        Ok((name, path))
    }
}

fn password(args: &[String]) -> Result<Option<Zeroizing<String>>, String> {
    let value = if let Some(variable) = option(args, "--password-env") {
        Zeroizing::new(std::env::var(variable).map_err(|_| format!("{variable} is not set"))?)
    } else if let Some(path) = option(args, "--password-file") {
        secret_file(Path::new(path), "the password")?
    } else if flag(args, "--password-stdin") {
        stark_cli::secret_line("password")?
    } else if let Some(given) = option(args, "--password") {
        Zeroizing::new(given.to_string())
    } else {
        return Ok(None);
    };
    if value.is_empty() {
        return Err("the password cannot be empty".into());
    }
    Ok(Some(value))
}

fn required_password(args: &[String]) -> Result<Zeroizing<String>, String> {
    password(args)?.ok_or_else(|| {
        "this action needs the wallet password (--password-env VAR or --password-file FILE)".into()
    })
}

/// A secret kept in a file (`--password-file`, `--rpc-token-file`): its
/// text without the line end an editor leaves. Protecting the file, readable
/// only by the account that runs the wallet, is the operator's part.
pub(crate) fn secret_file(path: &Path, what: &str) -> Result<Zeroizing<String>, String> {
    let text = Zeroizing::new(
        fs::read_to_string(path)
            .map_err(|e| format!("cannot read {what} from {}: {e}", path.display()))?,
    );
    let line = text.strip_suffix('\n').unwrap_or(&text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    Ok(Zeroizing::new(line.to_string()))
}

fn short_of(address: &str, profile: Profile) -> String {
    Address::decode(address, profile.network)
        .and_then(|full| full.short())
        .unwrap_or_default()
}

fn phrase_of(seed: &[u8; 32]) -> Result<Zeroizing<String>, String> {
    let mnemonic = Mnemonic::from_entropy_in(Language::English, seed).map_err(error)?;
    Ok(Zeroizing::new(mnemonic.to_string()))
}

fn seed_of(phrase: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let phrase = super::stark::protocol::wallet::normalize_phrase(phrase);
    let mnemonic = Mnemonic::parse_in_normalized(Language::English, &phrase)
        .map_err(|_| "invalid recovery phrase".to_string())?;
    let entropy = Zeroizing::new(mnemonic.to_entropy());
    let seed: [u8; 32] = entropy
        .as_slice()
        .try_into()
        .map_err(|_| "Zoka Quantic needs a 24-word / 256-bit recovery phrase".to_string())?;
    Ok(Zeroizing::new(seed))
}

fn fresh_seed() -> Result<Zeroizing<[u8; 32]>, String> {
    let mut seed = Zeroizing::new([0u8; 32]);
    rand::rngs::OsRng
        .try_fill_bytes(seed.as_mut())
        .map_err(error)?;
    Ok(seed)
}

/// Blocking work off the async runtime, on a thread with a large stack:
/// proving goes deep.
async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        std::thread::Builder::new()
            .name("quantic-pq-wallet".into())
            .stack_size(64 * 1024 * 1024)
            .spawn(job)
            .map_err(error)?
            .join()
            .map_err(|_| "the wallet thread panicked".to_string())?
    })
    .await
    .map_err(error)?
}

/// A wallet opened on the light engine: its addresses, its state, and where
/// and with what the state is sealed. The caller holds the wallet lock.
struct Light {
    wallet: LightWallet,
    accounts: Vec<Account>,
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    chain_id: &'static str,
    /// A payment the earlier engine left reserved (`<name>.json.stark-pending`),
    /// to hold again once the state has read the chain.
    pending_payment: Option<Transaction>,
    wallet_path: PathBuf,
    /// The earlier engine's file is set aside once the state that took its
    /// payment over is written.
    retire_pending: bool,
}

impl Light {
    /// Open the wallet with its password and its state, or a new state that
    /// reads the chain from block 1 if there is none yet, or if an older
    /// version wrote it in a format this one no longer reads.
    ///
    /// Bug bounty ZQ-04B (26/12/2026): any state that did not open (another
    /// key, one damaged byte, a file cut short, a read error) was taken for a
    /// cache and replaced by a new one in silence. It is not only a cache: it
    /// holds the notes of the payments not mined yet. Starting over freed
    /// them, the next save wrote over the file, and an order paid again took
    /// another note: paid twice. Such a state now stops the wallet with an
    /// error that says what to do, as ZKAPriv does.
    fn open(wallet: &Path, password: &str, profile: Profile) -> Result<Self, String> {
        let (_, _, seed) = stark_cli::open_wallet_seed(wallet, password)?;
        let (file, found) = stark_cli::read_wallet(wallet)?;
        // A testnet wallet never pays or reads on the mainnet, nor the other
        // way around: the same seed would make it a wallet of the other chain.
        if found != profile {
            return Err(format!("that wallet belongs to {}", found.chain_id));
        }
        let key = light_key(&seed, profile);
        let path = light_path(wallet);
        let mut light = match read_light(&path, &key, profile)? {
            Some(state) => state,
            None => LightWallet::new(profile.network, 1).map_err(error)?,
        };
        // The file only grows its addresses; a state that read for more (a
        // file put back from an older backup) keeps reading for those.
        let count = file.addresses.max(light.addresses()).max(1);
        if count > light.addresses() {
            light.set_addresses(count).map_err(error)?;
        }
        let accounts = (0..count)
            .map(|index| Account::from_seed(&seed, profile.network, index).map_err(error))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            wallet: light,
            accounts,
            path,
            key,
            chain_id: profile.chain_id,
            pending_payment: stark_cli::pending(wallet, password, profile).ok().flatten(),
            wallet_path: wallet.to_path_buf(),
            retire_pending: false,
        })
    }

    /// Bring the state up to the node of `api`, page by page from where it
    /// stopped. Returns why it may lag: an unreachable or still catching-up
    /// node does not stop a balance from answering.
    fn sync(&mut self, api: &str) -> Option<String> {
        let lag = self.read_pages(api);
        if lag.is_none() {
            self.adopt_pending();
        }
        lag
    }

    /// The payment the earlier engine reserved, held again if it can still
    /// be mined (the engine checks it against the ledger it read), and its
    /// file set aside as `.adopted` so this happens once.
    fn adopt_pending(&mut self) {
        let Some(tx) = self.pending_payment.take() else {
            return;
        };
        if self.wallet.pending().is_none() {
            let _ = self.wallet.reserve(&tx);
        }
        self.retire_pending = true;
    }

    fn read_pages(&mut self, api: &str) -> Option<String> {
        for _ in 0..LIGHT_PAGE_BUDGET {
            let path = format!("/scan2?from={}&count={MAX_SCAN_BLOCKS}", self.wallet.next());
            let bytes = match api_bytes(api, &path, MAX_SCAN_PAGE_BYTES) {
                Ok(bytes) => bytes,
                Err(reason) => return Some(reason),
            };
            let page = match ScanPage2::decode(&bytes) {
                Ok(page) => page,
                Err(_) => return Some("the node sent an unreadable scan page".into()),
            };
            if page.network != self.wallet.network() {
                return Some("the node at --api runs another chain".into());
            }
            let empty = page.blocks.is_empty();
            if let Err(reason) = self.wallet.add_page_for(&self.accounts, &page) {
                return Some(format!("the node's scan page was refused: {reason}"));
            }
            if empty || self.wallet.in_sync() {
                return None;
            }
        }
        Some(format!(
            "the wallet read up to height {} and the node is at {}",
            self.wallet.height(),
            self.wallet.tip()
        ))
    }

    /// Seal and write the state, replacing the last one only once the new
    /// one is whole.
    fn save(&self) -> Result<(), String> {
        let plain = Zeroizing::new(self.wallet.encode().map_err(error)?);
        let bytes = seal_light(&self.key, self.chain_id, &plain)?;
        // ZQ-03: synced before it replaces the last one.
        stark_cli::replace_file(&self.path, &bytes, ".new")?;
        if self.retire_pending {
            let old = stark_cli::pending_path(&self.wallet_path);
            let mut done = old.as_os_str().to_os_string();
            done.push(".adopted");
            let _ = fs::rename(&old, PathBuf::from(done));
        }
        Ok(())
    }
}

/// `<name>.json.light`, beside the wallet.
fn light_path(wallet: &Path) -> PathBuf {
    let mut path = wallet.as_os_str().to_os_string();
    path.push(".light");
    PathBuf::from(path)
}

/// The state's key: of the seed, so only who opens the wallet reads it, and
/// a new password leaves it as it is.
fn light_key(seed: &[u8; 32], profile: Profile) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new(Vec::with_capacity(32 + profile.chain_id.len()));
    material.extend_from_slice(seed);
    material.extend_from_slice(profile.chain_id.as_bytes());
    Zeroizing::new(blake3::derive_key(LIGHT_KEY_CONTEXT, &material))
}

fn light_aad(chain_id: &str) -> Vec<u8> {
    [LIGHT_MAGIC.as_slice(), chain_id.as_bytes()].concat()
}

/// `plain` sealed with `key` as a state file holds it: the magic, a fresh
/// nonce and the ciphertext, bound to the chain.
fn seal_light(key: &[u8; 32], chain_id: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(error)?;
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.try_fill_bytes(&mut nonce).map_err(error)?;
    let sealed = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plain,
                aad: &light_aad(chain_id),
            },
        )
        .map_err(|_| "the wallet state could not be sealed".to_string())?;
    let mut bytes = Vec::with_capacity(LIGHT_MAGIC.len() + nonce.len() + sealed.len());
    bytes.extend_from_slice(LIGHT_MAGIC);
    bytes.extend_from_slice(&nonce);
    bytes.extend_from_slice(&sealed);
    Ok(bytes)
}

/// The state at `path`: `None` if there is none, or if an older version
/// wrote it in a format this one no longer reads (it is read again from the
/// chain). An error if it is there and cannot be read, opened with `key`
/// (damaged, or another wallet's) or decoded (damaged, or a newer
/// version's): see [`Light::open`].
fn read_light(path: &Path, key: &[u8; 32], profile: Profile) -> Result<Option<LightWallet>, String> {
    match fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable_state(path, &e.to_string())),
        Ok(_) => {}
    }
    let bytes = stark_cli::read_bounded(path, MAX_LIGHT_STATE_BYTES)
        .map_err(|reason| unreadable_state(path, &reason))?;
    let body = bytes
        .strip_prefix(LIGHT_MAGIC.as_slice())
        .filter(|body| body.len() > 12)
        .ok_or_else(|| unreadable_state(path, "it is not a sealed wallet state, or it was cut short"))?;
    let (nonce, sealed) = body.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(error)?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: sealed,
                    aad: &light_aad(profile.chain_id),
                },
            )
            .map_err(|_| {
                unreadable_state(path, "it does not open with this wallet's key: it is damaged, or it is another wallet's")
            })?,
    );
    match LightWallet::decode(&plain) {
        Ok(state) if state.network() == profile.network => Ok(Some(state)),
        Ok(_) => Err(unreadable_state(path, "it is a state of another network")),
        Err(_) if LightWallet::older_format(&plain) => Ok(None),
        Err(_) => Err(unreadable_state(path, "a newer version of the wallet wrote it, or it is damaged")),
    }
}

/// Why the state at `path` stops the wallet, and what to do.
fn unreadable_state(path: &Path, why: &str) -> String {
    format!(
        "the wallet state {} cannot be used: {why}. It holds the notes of the payments not mined yet, so the wallet does not start over by itself: put back a copy of that file (from a backup of the wallet folder), or, once no payment of this wallet is waiting to be mined, move the file away and the wallet reads the chain again",
        path.display()
    )
}

/// The state left beside a wallet file about to be created, if any: an
/// earlier wallet of that name whose file was deleted or moved. One of the
/// same seed is kept (it holds that seed's payments not mined yet). Any
/// other stops the creation (ZQ-04B: the wallet would not open with it).
fn leftover_state(wallet: &Path, seed: &[u8; 32], profile: Profile) -> Result<Option<LightWallet>, String> {
    let path = light_path(wallet);
    if fs::symlink_metadata(&path).is_err() {
        return Ok(None);
    }
    read_light(&path, &light_key(seed, profile), profile).map_err(|_| {
        format!(
            "a wallet state of another wallet is left at {}: move it away (or put back that wallet's own file) before creating a wallet with this name",
            path.display()
        )
    })
}

/// One request to the node's API, which listens on loopback only.
fn api_call(
    base: &str,
    method: &str,
    path: &str,
    body: Option<(&str, &[u8])>,
    timeout: Duration,
) -> Result<(u16, Vec<u8>), String> {
    api_call_limited(base, method, path, body, timeout, MAX_API_REPLY)
}

/// The body of a `GET` that answers bytes (a scan page), up to `limit`. A
/// busy node answers 503 while both of its workers verify: a few retries
/// cover that.
fn api_bytes(base: &str, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    let (status, bytes) = api_retry(||
        api_call_limited(base, "GET", path, None, Duration::from_secs(120), limit), true)?;
    if status == 200 {
        Ok(bytes)
    } else {
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        api_ok(status, value).map(|_| Vec::new())
    }
}

const API_ATTEMPTS: usize = 4;

fn retry_pause(attempt: usize) {
    std::thread::sleep(Duration::from_secs(1 << attempt));
}

fn transport_error(reason: &str) -> bool {
    // Only errors from connecting, writing or reading the TCP stream. Invalid
    // URLs, malformed replies and protocol errors are not transient overload.
    reason.starts_with("node API ") && reason.contains(": ")
}

fn api_retry(
    mut call: impl FnMut() -> Result<(u16, Vec<u8>), String>,
    retry_transport: bool,
) -> Result<(u16, Vec<u8>), String> {
    for attempt in 0..API_ATTEMPTS {
        let result = call();
        let retry = match &result {
            Ok((503 | 429, _)) => true,
            Err(reason) => retry_transport && transport_error(reason),
            _ => false,
        };
        if !retry || attempt + 1 == API_ATTEMPTS {
            return result;
        }
        retry_pause(attempt);
    }
    unreachable!()
}

fn api_call_limited(
    base: &str,
    method: &str,
    path: &str,
    body: Option<(&str, &[u8])>,
    timeout: Duration,
    limit: usize,
) -> Result<(u16, Vec<u8>), String> {
    let authority = base
        .strip_prefix("http://")
        .map(|rest| rest.trim_end_matches('/'))
        .filter(|rest| !rest.contains('/'))
        .ok_or("--api must look like http://127.0.0.1:9140")?;
    let address: SocketAddr = authority
        .parse()
        .map_err(|_| "--api must name an IP address and a port".to_string())?;
    if !address.ip().is_loopback() {
        return Err("--api must be a loopback address".into());
    }
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|e| format!("node API {authority}: {e}"))?;
    stream.set_read_timeout(Some(timeout)).map_err(error)?;
    stream.set_write_timeout(Some(timeout)).map_err(error)?;
    let (kind, bytes) = body.unwrap_or(("application/json", &[]));
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|_| stream.write_all(bytes))
        .map_err(|e| format!("node API {authority}: {e}"))?;
    let mut reply = Vec::new();
    // The head and the chunk lines on top of the body.
    let cap = limit.saturating_add(64 * 1024);
    (&mut stream)
        .take(cap as u64 + 1)
        .read_to_end(&mut reply)
        .map_err(|e| format!("node API {authority}: {e}"))?;
    if reply.len() > cap {
        return Err("node API reply too large".into());
    }
    if reply.is_empty() {
        return Err(format!("node API {authority}: connection closed before its response"));
    }
    let split = reply
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("malformed node API reply")?;
    let head = String::from_utf8_lossy(&reply[..split]).to_ascii_lowercase();
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or("malformed node API status")?;
    let body = &reply[split + 4..];
    let chunked = head
        .lines()
        .any(|line| line.starts_with("transfer-encoding:") && line.contains("chunked"));
    Ok((
        status,
        if chunked {
            dechunk(body)?
        } else {
            body.to_vec()
        },
    ))
}

fn dechunk(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let end = body
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("malformed chunked reply")?;
        let size = std::str::from_utf8(&body[..end])
            .ok()
            .and_then(|line| usize::from_str_radix(line.split(';').next()?.trim(), 16).ok())
            .ok_or("malformed chunk size")?;
        body = &body[end + 2..];
        if size == 0 {
            return Ok(out);
        }
        // Bug bounty (26/12/2026): `size + 2` overflowed for a chunk size
        // near 2^64 and the wallet thread panicked; a reply that cannot hold
        // the chunk and its line end is malformed, whatever the size says.
        if size.checked_add(2).is_none_or(|needed| body.len() < needed) {
            return Err("truncated chunked reply".into());
        }
        out.extend_from_slice(&body[..size]);
        body = &body[size + 2..];
    }
}

/// A JSON reply from the node API. A busy node answers 503 while both of its
/// crypto workers verify: a few retries cover that.
fn api_json(
    base: &str,
    method: &str,
    path: &str,
    body: Option<(&str, &[u8])>,
    timeout: Duration,
) -> Result<(u16, Value), String> {
    let (status, bytes) = api_retry(|| api_call(base, method, path, body, timeout),
        method == "GET" || method == "HEAD")?;
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, value))
}

/// Retry exactly these proven bytes. Once any attempt has an uncertain
/// outcome, a later rejection alone cannot safely release its inputs: the
/// earlier attempt may already be mined or waiting in a different mempool.
fn submit_payment(api: &str, tx: &Transaction) -> Result<(u16, Value), String> {
    let bytes = tx.encode().map_err(error)?;
    let txid = hex::encode(tx.txid());
    let mut uncertain = false;
    let mut last_reason = String::new();
    for attempt in 0..API_ATTEMPTS {
        let result = api_call(api, "POST", "/transactions",
            Some(("application/octet-stream", &bytes)), Duration::from_secs(120));
        match result {
            Ok((status, body)) => {
                let reply: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                if (200..300).contains(&status) {
                    // The node must acknowledge this transaction, not merely
                    // answer with some successful HTTP document.
                    if reply["txid"].as_str() == Some(txid.as_str()) {
                        return Ok((status, reply));
                    }
                    uncertain = true;
                    last_reason = "the node did not acknowledge this transaction id".into();
                } else {
                    let retry = matches!(status, 408 | 429 | 500..=599);
                    uncertain |= status == 408 || (status >= 500 && status != 503);
                    last_reason = api_ok(status, reply.clone()).unwrap_err();
                    if !retry || attempt + 1 == API_ATTEMPTS {
                        if !uncertain {
                            return Ok((status, reply));
                        }
                        break;
                    }
                }
            }
            Err(reason) => {
                uncertain = true;
                let retry = transport_error(&reason);
                last_reason = reason;
                if !retry { break; }
            }
        }
        if attempt + 1 < API_ATTEMPTS { retry_pause(attempt); }
    }
    // A missing transaction is not proof of rejection. Keep the reservation
    // if this lookup fails, is stale, or cannot find it in its bounded history.
    if let Ok((200, found)) = api_json(api, "GET", &format!("/transactions/{txid}"),
        None, Duration::from_secs(20))
    {
        if found["txid"].as_str() == Some(txid.as_str())
            && matches!(found["status"].as_str(), Some("pending" | "confirmed"))
        {
            return Ok((200, json!({"txid":txid,"accepted":true,"recovered":true,"status":found["status"]})));
        }
    }
    Err(format!("payment {txid}: submission outcome is unknown ({last_reason}); its inputs remain reserved"))
}

fn api_ok(status: u16, value: Value) -> Result<Value, String> {
    if (200..300).contains(&status) {
        return Ok(value);
    }
    let message = value
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("no reason given")
        .to_string();
    if matches!(status, 429 | 503) {
        Err(format!("the node is busy (HTTP {status}: {message}); retry shortly"))
    } else {
        Err(format!("node API {status}: {message}"))
    }
}

/// Publish `full` on the node of `api` (`POST /address`), so that its short
/// form finds it. The stamp is a few seconds of Argon2id here, not on the node.
fn publish(api: &str, full: Address) -> Result<Value, String> {
    let record = AddressRecord::new(&full).map_err(error)?;
    let body =
        serde_json::to_vec(&json!({"address":record.address,"stamp":record.stamp})).map_err(error)?;
    let (status, reply) = api_json(
        api,
        "POST",
        "/address",
        Some(("application/json", &body)),
        Duration::from_secs(60),
    )?;
    api_ok(status, reply)
}

/// A full address, or the full address the node finds for a short one. The
/// node cannot answer another address: the short one is its digest. An
/// integrated address is a short one with a customer tag, which comes back
/// too: the payment carries it in its memo.
fn resolve(text: &str, profile: Profile, api: &str) -> Result<(Address, Option<u64>), String> {
    let text = text.trim();
    if let Ok(full) = Address::decode(text, profile.network) {
        return Ok((full, None));
    }
    let (short, tag) = match IntegratedAddress::decode(text, profile.network) {
        Ok(integrated) => (integrated.short, Some(integrated.tag)),
        Err(_) => (
            ShortAddress::decode(text, profile.network).map_err(|_| {
                // The same text for `--to` and the RPC's `transfer`
                // (-32003): it says which network, not which flag.
                format!(
                    "the destination is not a {} address: use a full, short or integrated address of this network",
                    profile.name
                )
            })?,
            None,
        ),
    };
    let (status, reply) = api_json(
        api,
        "GET",
        &format!("/address/{}", short.encode()),
        None,
        Duration::from_secs(40),
    )?;
    let reply = api_ok(status, reply)?;
    let full = Address::decode(
        reply["address"].as_str().unwrap_or_default(),
        profile.network,
    )
    .map_err(|_| "the node answered something that is not an address".to_string())?;
    if !short.matches(&full) {
        return Err("the node answered another address for that short address".into());
    }
    Ok((full, tag))
}

/// Whether `send --undeclared` may run on `network`: only the mainnet, and only
/// while the binary has no genesis, like the rehearsal's authority variables.
fn undeclared_allowed(network: u8) -> bool {
    network == 1 && crate::economics::QUANTIC_PQ_MAINNET_GENESIS.is_none()
}

/// What kind of address `text` is, without a node: full, short or
/// integrated (with its tag). `None` if it is none of them on `profile`.
fn parse_address(text: &str, profile: Profile) -> Option<Value> {
    let text = text.trim();
    // What the Zoka ID is computed from (docs/ZOKA-ID.md): on the mainnet
    // the address with its customer code, elsewhere the short one.
    let id = zoka_id_input(text, profile.network);
    if let Ok(full) = Address::decode(text, profile.network) {
        return Some(json!({"valid":true,"kind":"full","short_address":full.short().ok(),"tag":null,
            "zoka_id_input":id}));
    }
    if let Ok(short) = ShortAddress::decode(text, profile.network) {
        return Some(json!({"valid":true,"kind":"short","short_address":short.encode(),"tag":null,
            "zoka_id_input":id}));
    }
    IntegratedAddress::decode(text, profile.network).ok().map(|integrated| {
        json!({"valid":true,"kind":"integrated","short_address":integrated.short.encode(),
            "tag":integrated.tag.to_string(),"zoka_id_input":id})
    })
}

/// Reject unknown `--flag` / `--option` names so a typo like `--incomng` on
/// `show-view-key` fails loudly instead of silently returning the full view
/// key (bug bounty ZB-ZDTY6M, 26/12/2026).
fn validate_args(action: &str, args: &[String]) -> Result<(), String> {
    const FLAGS: &[&str] = &["--json", "--full", "--incoming", "--password-stdin", "--undeclared"];
    const OPTIONS: &[&str] = &[
        "--network",
        "--dir",
        "--api",
        // Accepted and ignored for compatibility: ZSilent and the CLI miner
        // guides pass --peer <node.json> on every wallet invocation.
        "--peer",
        "--name",
        "--address",
        "--addresses",
        "--password-env",
        "--password-file",
        "--password",
        "--new-password-env",
        "--new-password",
        "--phrase-env",
        "--seed-env",
        "--phrase",
        "--index",
        "--limit",
        "--amount",
        "--to",
        "--memo",
        "--tag",
        "--out",
        "--file",
    ];
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if !arg.starts_with("--") {
            return Err(format!("unexpected argument {arg:?} for {action}"));
        }
        if FLAGS.contains(&arg.as_str()) {
            i += 1;
        } else if OPTIONS.contains(&arg.as_str()) {
            if i + 1 >= args.len() {
                return Err(format!("missing value for {arg}"));
            }
            i += 2;
        } else {
            return Err(format!("unknown option {arg} for {action}"));
        }
    }
    Ok(())
}

/// Run one action and return its JSON reply.
async fn act(action: &str, args: &[String]) -> Result<Value, String> {
    validate_args(action, args)?;
    let profile = Profile::named(required(args, "--network")?)?;
    // Needs no wallet: checks an address someone typed.
    if action == "parse-address" {
        let text = required(args, "--address")?;
        return Ok(parse_address(text, profile).unwrap_or_else(|| {
            json!({"valid":false,"network":profile.chain_id})
        }));
    }
    let store = Store {
        dir: PathBuf::from(required(args, "--dir")?),
        profile,
    };
    let api = option(args, "--api").map_or_else(|| default_api(profile), str::to_string);
    match action {
        "new" | "restore" => {
            let name = option(args, "--name").unwrap_or("default").to_string();
            let path = store.path(&name)?;
            if path.exists() {
                return Err(format!("a wallet named {name} already exists"));
            }
            // `restore --addresses N`: bug bounty ZQ-12 (26/12/2026). A
            // restore read for the main address only, and an address added
            // later (`new-address`) is read from then on: payments that had
            // reached the other addresses of the restored wallet were never
            // found. The addresses come from the seed and their index, so a
            // restore told how many the wallet had reads them all from its
            // first block.
            let addresses: u32 = match option(args, "--addresses") {
                None => 1,
                Some(_) if action == "new" => {
                    return Err("--addresses is for restore: a new wallet starts with one address, and new-address adds more".into());
                }
                Some(text) => text
                    .parse()
                    .ok()
                    .filter(|count| (1..=MAX_ADDRESSES).contains(count))
                    .ok_or("--addresses must be a number from 1 to 8")?,
            };
            let password = required_password(args)?;
            let seed = if action == "new" {
                fresh_seed()?
            } else {
                let phrase = match (
                    option(args, "--phrase-env").or_else(|| option(args, "--seed-env")),
                    option(args, "--phrase"),
                ) {
                    (Some(variable), _) => Zeroizing::new(
                        std::env::var(variable).map_err(|_| format!("{variable} is not set"))?,
                    ),
                    (None, Some(phrase)) => Zeroizing::new(phrase.to_string()),
                    (None, None) => stark_cli::secret_phrase()?,
                };
                seed_of(&phrase)?
            };
            let address = blocking({
                let seed = seed.clone();
                move || {
                    // A state of this seed left from before is kept; if it
                    // read for fewer addresses, it never read the others'
                    // past, which is what `--addresses` asks for.
                    if let Some(state) = leftover_state(&path, &seed, profile)? {
                        if state.addresses() < addresses && state.height() > 0 {
                            return Err(format!(
                                "the wallet state left at {} read the chain for {} address(es), not {addresses}: once no payment of this wallet is waiting to be mined, move it away and restore again, so that every address is read from the start",
                                light_path(&path).display(),
                                state.addresses()
                            ));
                        }
                    }
                    stark_cli::create_wallet_with(&path, profile, &seed, &password, addresses)
                }
            })
            .await?;
            let mut reply =
                json!({"name":name,"address":address,"short_address":short_of(&address, profile)});
            if action == "new" {
                reply["recovery_phrase"] = phrase_of(&seed)?.as_str().into();
            } else {
                reply["addresses"] = addresses.into();
            }
            Ok(reply)
        }
        "generate-phrase" => {
            let phrase = phrase_of(&*fresh_seed()?)?;
            Ok(json!({"words":24,"recovery_phrase":phrase.as_str()}))
        }
        "list" => {
            let password = password(args)?;
            let wallets = store.list();
            let names: Vec<_> = wallets.iter().map(|(name, _)| name.clone()).collect();
            let details = blocking(move || {
                Ok(wallets
                    .into_iter()
                    .map(|(name, address)| {
                        let unlocked = password.as_ref().is_some_and(|password| {
                            store
                                .path(&name)
                                .is_ok_and(|path| stark_cli::open_wallet(&path, password).is_ok())
                        });
                        json!({"name":name,"address":address,
                            "short_address":short_of(&address, profile),"unlocked":unlocked})
                    })
                    .collect::<Vec<_>>())
            })
            .await?;
            Ok(json!({"network":profile.chain_id,"wallets":names,"details":details}))
        }
        "address" => {
            let (name, path) = store.select(args)?;
            let (file, _) = stark_cli::read_wallet(&path)?;
            Ok(
                json!({"name":name,"short_address":short_of(&file.address, profile),"address":file.address}),
            )
        }
        // A deposit address for one customer: the wallet's main address and
        // the customer's tag (`--tag N`, or a random one). Payers resolve its
        // short part from a node, so the wallet's address must be published.
        "integrated-address" => {
            let (name, path) = store.select(args)?;
            let (file, _) = stark_cli::read_wallet(&path)?;
            let full = Address::decode(&file.address, profile.network).map_err(error)?;
            let tag = match option(args, "--tag") {
                Some(text) => text
                    .parse::<u64>()
                    .map_err(|_| "--tag must be a whole number from 0 to 18446744073709551615")?,
                None => random_tag(profile.network).map_err(error)?,
            };
            if !tag_allowed(profile.network, tag) {
                return Err("--tag 0 is the wallet's own address on the mainnet: give customers 1 or more".into());
            }
            let short = full.short_address().map_err(error)?;
            Ok(json!({"name":name,"integrated_address":IntegratedAddress::new(short, tag).encode(),
                "tag":tag.to_string(),"short_address":short.encode(),
                "note":"payers find this wallet's address from its short form: publish it once with publish-address"}))
        }
        // Point 4 of the 10/11 review: more receive addresses of the same
        // seed. Whoever pays two of them cannot tell they paid one wallet.
        "addresses" => {
            let (name, path) = store.select(args)?;
            let password = required_password(args)?;
            let accounts = blocking(move || {
                let (accounts, _) = stark_cli::open_wallet_accounts(&path, &password)?;
                accounts
                    .iter()
                    .map(|account| {
                        let address = account.address();
                        Ok(json!({"index":account.index,"address":address.encode().map_err(error)?,
                            "short_address":address.short().map_err(error)?}))
                    })
                    .collect::<Result<Vec<_>, String>>()
            })
            .await?;
            Ok(json!({"name":name,"addresses":accounts}))
        }
        "new-address" => {
            let (name, path) = store.select(args)?;
            let password = required_password(args)?;
            // A wallet that already read the chain reads the new address
            // from now on only (ZQ-12): said in the reply, with the way to
            // find what an earlier copy of the wallet received there.
            let has_read = light_path(&path).exists();
            let (index, address) = blocking(move || {
                let _lock = stark_cli::wallet_lock(&path)?;
                stark_cli::add_address(&path, &password)
            })
            .await?;
            let full = address.encode().map_err(error)?;
            let short = address.short().map_err(error)?;
            // Published right away, so its short form works; a node that is
            // off leaves it for `publish-address --index` later.
            let published = blocking(move || publish(&api, address)).await;
            let mut reply = json!({"name":name,"index":index,"address":full,"short_address":short,
                "published":published.is_ok(),"publish_error":published.err(),
                "note":"payments to this address are found from now on; give it out after creating it"});
            if has_read {
                reply["history_note"] = format!(
                    "this wallet had already read the chain, so address {index} is read from now on: if an earlier copy of this wallet (same recovery phrase) made it and was paid there, those payments are not in this wallet's balance or history. To find them, restore the wallet from its recovery phrase with --addresses {}, which reads every address from the start",
                    index + 1
                )
                .into();
            }
            Ok(reply)
        }
        "publish-address" => {
            let (name, path) = store.select(args)?;
            // `--index N`: another of the wallet's addresses (it needs the
            // password to derive it); without it, the main one, from the file.
            let full = match option(args, "--index") {
                None => {
                    let (file, _) = stark_cli::read_wallet(&path)?;
                    Address::decode(&file.address, profile.network).map_err(error)?
                }
                Some(index) => {
                    let index: usize = index.parse().map_err(|_| "--index must be a number")?;
                    let password = required_password(args)?;
                    let (mut accounts, _) = blocking(move || {
                        stark_cli::open_wallet_accounts(&path, &password)
                    })
                    .await?;
                    if index >= accounts.len() {
                        return Err(format!("the wallet has {} addresses", accounts.len()));
                    }
                    accounts.swap_remove(index).address()
                }
            };
            let short = full.short().map_err(error)?;
            let node = blocking(move || publish(&api, full)).await?;
            Ok(json!({"name":name,"short_address":short,"node":node}))
        }
        "backup" => {
            let (name, path) = store.select(args)?;
            let out = PathBuf::from(required(args, "--out")?);
            let password = password(args)?;
            blocking(move || {
                if let Some(password) = password {
                    stark_cli::open_wallet(&path, &password)?;
                }
                let bytes = stark_cli::read_bounded(&path, stark_cli::MAX_WALLET_BYTES)?;
                stark_cli::write_new(&out, &bytes)?;
                Ok(json!({"name":name,"backup":out.display().to_string()}))
            })
            .await
        }
        "import-backup" => {
            let name = option(args, "--name").unwrap_or("restored").to_string();
            let path = store.path(&name)?;
            if path.exists() {
                return Err(format!("a wallet named {name} already exists"));
            }
            let file = PathBuf::from(required(args, "--file")?);
            let password = required_password(args)?;
            blocking(move || {
                let (wallet, found) = stark_cli::read_wallet(&file)?;
                if found != profile {
                    return Err(format!("that wallet belongs to {}", found.chain_id));
                }
                let (_, _, seed) = stark_cli::open_wallet_seed(&file, &password)?;
                leftover_state(&path, &seed, profile)?;
                let bytes = stark_cli::read_bounded(&file, stark_cli::MAX_WALLET_BYTES)?;
                stark_cli::write_new(&path, &bytes)?;
                Ok(json!({"name":name,"address":wallet.address}))
            })
            .await
        }
        "show-phrase" => {
            let (name, path) = store.select(args)?;
            let password = required_password(args)?;
            let seed =
                blocking(move || Ok(stark_cli::open_wallet_seed(&path, &password)?.2)).await?;
            Ok(json!({"name":name,"recovery_phrase":phrase_of(&seed)?.as_str()}))
        }
        "show-view-key" => {
            let (name, path) = store.select(args)?;
            let password = required_password(args)?;
            // `--incoming`: the half of the key that reads what arrives.
            let incoming = flag(args, "--incoming");
            // `--index N`: the key of another of the wallet's addresses. Bug
            // bounty (26/12/2026): each address has its own key, and the one
            // of the main address was shown as the whole wallet's.
            let index: u32 = match option(args, "--index") {
                None => 0,
                Some(text) => text.parse().map_err(|_| "--index must be a number")?,
            };
            let (key, count) = blocking(move || {
                let (mut accounts, _) = stark_cli::open_wallet_accounts(&path, &password)?;
                let count = accounts.len() as u32;
                if index >= count {
                    return Err(format!(
                        "the wallet has {count} address(es): --index 0 to {}",
                        count - 1
                    ));
                }
                let account = accounts.swap_remove(index as usize);
                let key = Zeroizing::new(if incoming {
                    account.incoming_view_key().map_err(error)?.encode()
                } else {
                    account.view_key().map_err(error)?.encode()
                });
                Ok((key, count))
            })
            .await?;
            let note = match (incoming, count) {
                (true, 1) => "whoever holds this key sees what this wallet receives, with amounts and memos; it does not see what the wallet spends or its balance, and it cannot spend".to_string(),
                (false, 1) => "whoever holds this key sees every payment and the balance of this wallet; it cannot spend".to_string(),
                (true, _) => format!("whoever holds this key sees what address {index} of this wallet receives, with amounts and memos, and nothing of its other addresses (the wallet has {count}, each with its own key: --index 0 to {}); it does not see what the wallet spends or its balance, and it cannot spend", count - 1),
                (false, _) => format!("whoever holds this key sees the payments and the balance of address {index} of this wallet only (the wallet has {count}, each with its own key: --index 0 to {}); it cannot spend", count - 1),
            };
            let kind = if incoming { "incoming" } else { "full" };
            Ok(json!({"name":name,"view_key":key.as_str(),"kind":kind,"index":index,
                "addresses":count,"note":note}))
        }
        "change-password" => {
            let (name, path) = store.select(args)?;
            let password = required_password(args)?;
            let new_password = Zeroizing::new(match option(args, "--new-password-env") {
                Some(variable) => {
                    std::env::var(variable).map_err(|_| format!("{variable} is not set"))?
                }
                None => required(args, "--new-password")?.to_string(),
            });
            if new_password.is_empty() {
                return Err("the new password cannot be empty".into());
            }
            blocking(move || change_password(&path, profile, &password, &new_password)).await?;
            Ok(json!({"name":name,"changed":true}))
        }
        "balance" | "history" | "estimate-fee" => {
            let (name, path) = store.select(args)?;
            let password = required_password(args)?;
            let amount = match action {
                "estimate-fee" => Some(parse_zka_amount(required(args, "--amount")?)?),
                _ => None,
            };
            let limit: usize = option(args, "--limit")
                .map(|limit| {
                    limit
                        .parse()
                        .map_err(|_| "--limit must be a number".to_string())
                })
                .transpose()?
                .unwrap_or(usize::MAX);
            let wallet = fs::canonicalize(&path).map_err(error)?;
            let action = action.to_string();
            blocking(move || {
                let _lock = stark_cli::wallet_lock(&wallet)?;
                let mut light = Light::open(&wallet, &password, profile)?;
                let lag = light.sync(&api);
                light.save()?;
                let figures = light.wallet.balance();
                let height = u64::from(light.wallet.height());
                Ok(match action.as_str() {
                    "balance" => json!({
                        "name":name,"height":height,"wallet_height":height,"tip":figures.tip,
                        "node_behind":lag.is_some(),"sync_error":lag,
                        "spendable_atoms":figures.spendable_atoms,
                        "immature_atoms":figures.immature_atoms,
                        "reserved_atoms":figures.reserved_atoms,
                        "spendable":format_zka_amount(figures.spendable_atoms),
                        "immature":format_zka_amount(figures.immature_atoms),
                        "ticker":profile.ticker(),
                        "max_sendable_atoms":figures.max_sendable_atoms,
                        "max_sendable_all_atoms":figures.max_sendable_all_atoms,
                        "max_sendable_all_txs":figures.max_sendable_all_txs,
                        "max_sendable_all_fee_atoms":figures.max_sendable_all_fee_atoms,
                        "spendable_notes":figures.spendable_notes,
                        "notes":figures.notes,
                        "pending_payment":figures.pending,
                        "pending_payments":light.wallet.pendings().iter().map(|p|
                            json!({"txid":hex::encode(p.txid),"expiry_height":p.expiry})
                        ).collect::<Vec<_>>(),
                    }),
                    "history" => {
                        let history = light.wallet.history();
                        let count = history.len();
                        let entries: Vec<_> = history
                            .iter()
                            .rev()
                            .take(limit)
                            .map(|entry| {
                                let net = i128::from(entry.received) - i128::from(entry.spent);
                                let amount = u64::try_from(net.unsigned_abs()).unwrap_or(u64::MAX);
                                let kind = if entry.coinbase {
                                    "coinbase"
                                } else if entry.spent > 0 {
                                    "sent"
                                } else {
                                    "received"
                                };
                                json!({
                                    "txid":hex::encode(entry.txid),"height":entry.height,"kind":kind,
                                    "received_atoms":entry.received,"spent_atoms":entry.spent,
                                    "net_atoms":net.to_string(),"amount_atoms":amount,
                                    "amount":format_zka_amount(amount),"timestamp":entry.timestamp,
                                    "confirmations":height.saturating_sub(u64::from(entry.height)) + 1,
                                    "memo":entry.memo,"tag":entry.tag().map(|tag| tag.to_string()),
                                })
                            })
                            .collect();
                        json!({"name":name,"height":height,"node_behind":lag.is_some(),"count":count,"transactions":entries})
                    }
                    _ => {
                        let amount = amount.expect("estimate-fee parsed its amount");
                        let mut reply = json!({
                            "name":name,"height":height,"amount_atoms":amount,
                            "max_sendable_atoms":figures.max_sendable_atoms,
                            "per_tx_limit_atoms":figures.max_sendable_atoms,
                            "max_sendable_all_atoms":figures.max_sendable_all_atoms,
                            "max_sendable_all_txs":figures.max_sendable_all_txs,
                            "max_sendable_all_fee_atoms":figures.max_sendable_all_fee_atoms,
                            "spendable_notes":figures.spendable_notes,
                            "spendable_atoms":figures.spendable_atoms,
                        });
                        // From the notes no pending payment holds; splits automatically
                        // across up to eight notes per transaction when needed.
                        match light.wallet.quote_multi(amount) {
                            Ok(quote) => {
                                reply["enough"] = true.into();
                                reply["fee_atoms"] = quote.fee_atoms.into();
                                reply["fee"] = format_zka_amount(quote.fee_atoms).into();
                                reply["inputs"] = quote.inputs.into();
                                reply["change_atoms"] = quote.change_atoms.into();
                                reply["transactions"] = quote.transactions.into();
                                reply["tx_fees_atoms"] = quote.tx_fees_atoms.into();
                                if quote.transactions > 1 {
                                    reply["note"] = format!(
                                        "splits automatically into {} transactions (up to 8 notes each)",
                                        quote.transactions
                                    )
                                    .into();
                                }
                            }
                            Err(reason) => {
                                reply["enough"] = false.into();
                                reply["reason"] = reason.to_string().into();
                            }
                        }
                        reply
                    }
                })
            })
            .await
        }
        "send" => {
            let (name, path) = store.select(args)?;
            let password = required_password(args)?;
            // Only a mainnet rehearsal before the genesis: a payment that leaves
            // no record for this wallet's own view key, to check that the full
            // view key sees it anyway (docs/T1-GASTOS-A-LA-VISTA.md). Once the
            // genesis is in the binary, and on any other network, it is refused.
            let undeclared = flag(args, "--undeclared");
            if undeclared && !undeclared_allowed(profile.network) {
                return Err("--undeclared is only for a mainnet rehearsal before the genesis".into());
            }
            let amount = parse_zka_amount(required(args, "--amount")?)?;
            if amount == 0 {
                return Err("--amount must be positive".into());
            }
            let memo = option(args, "--memo")
                .filter(|memo| !memo.is_empty())
                .map(str::to_owned);
            let (to, tag) = {
                let (text, api) = (required(args, "--to")?.to_string(), api.clone());
                blocking(move || resolve(&text, profile, &api))
                    .await
                    .map_err(|e| format!("--to: {e}"))?
            };
            // An integrated address: its tag goes first in the memo, and the
            // payer's own memo, if any, on the next line.
            let memo = match tag {
                Some(tag) => Some(tag_memo(tag, memo.as_deref().unwrap_or_default()).map_err(error)?),
                None => memo,
            };
            let wallet = fs::canonicalize(&path).map_err(error)?;
            blocking(move || {
                let _lock = stark_cli::wallet_lock(&wallet)?;
                let mut light = Light::open(&wallet, &password, profile)?;
                let lag = light.sync(&api);
                light.save()?;
                if let Some(lag) = lag {
                    return Err(format!(
                        "cannot synchronize the wallet before sending: {lag}"
                    ));
                }
                let memo = memo.unwrap_or_default();
                let plans = light
                    .wallet
                    .plan_multi_for(&light.accounts, to, amount, memo.as_bytes())
                    .map_err(|reason| match light.wallet.pending() {
                        Some(pending) => format!(
                            "{reason}; payment {} still reserves inputs until it is mined or height {} is reached",
                            hex::encode(pending.txid), pending.expiry),
                        None => error(reason),
                    })?;
                let total_txs = plans.len();
                let height = u64::from(light.wallet.height());
                let mut txids: Vec<String> = Vec::with_capacity(total_txs);
                let mut total_fee = 0u64;
                let mut total_sent = 0u64;
                let mut last_reply = Value::Null;
                for (index, plan) in plans.into_iter().enumerate() {
                    let step = index + 1;
                    let fee = plan.fee;
                    let step_amount = plan.payments.first().map(|p| p.value).unwrap_or(0);
                    if total_txs > 1 {
                        eprintln!(
                            "ZOKA_PROGRESS {{\"step\":{step},\"total\":{total_txs},\"phase\":\"proving\"}}"
                        );
                    }
                    let tx = if undeclared {
                        plan.prove_undeclared_for(&light.accounts)
                    } else {
                        plan.prove_for(&light.accounts)
                    }
                    .map_err(|reason| {
                        if txids.is_empty() {
                            error(reason)
                        } else {
                            format!(
                                "sent {} of {total_txs} transactions ({}) before proving step {step} failed: {}",
                                txids.len(),
                                txids.join(", "),
                                error(reason)
                            )
                        }
                    })?;
                    // Held before it leaves: a cut leaves its notes reserved, and
                    // the engine frees them when it is mined or expires.
                    light.wallet.reserve(&tx).map_err(error)?;
                    light.save()?;
                    if total_txs > 1 {
                        eprintln!(
                            "ZOKA_PROGRESS {{\"step\":{step},\"total\":{total_txs},\"phase\":\"submitting\"}}"
                        );
                    }
                    let sent = submit_payment(&api, &tx);
                    match sent {
                        Ok((status, reply)) if (200..300).contains(&status) => {
                            let txid = hex::encode(tx.txid());
                            if total_txs > 1 {
                                eprintln!(
                                    "ZOKA_PROGRESS {{\"step\":{step},\"total\":{total_txs},\"phase\":\"accepted\",\"txid\":\"{txid}\"}}"
                                );
                            }
                            txids.push(txid);
                            total_fee = total_fee.saturating_add(fee);
                            total_sent = total_sent.saturating_add(step_amount);
                            last_reply = reply;
                        }
                        // The node refused it: free this step's inputs for another try.
                        Ok((status, reply)) => {
                            light.wallet.release_txid(&tx.txid());
                            light.save()?;
                            return Err(match api_ok(status, reply) {
                                Err(msg) if !txids.is_empty() => format!(
                                    "sent {} of {total_txs} transactions ({}) before step {step} was rejected: {msg}",
                                    txids.len(),
                                    txids.join(", ")
                                ),
                                Err(msg) => msg,
                                Ok(_) => unreachable!(),
                            });
                        }
                        // Unknown outcome: the payment may be in the node's
                        // mempool, so its inputs stay reserved until it expires.
                        Err(reason) => {
                            let prefix = if txids.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "sent {} of {total_txs} transactions ({}); step {step} failed: ",
                                    txids.len(),
                                    txids.join(", ")
                                )
                            };
                            return Err(format!(
                                "{prefix}{reason}; the payment stays reserved until it is mined or expires"
                            ));
                        }
                    }
                }
                let primary = txids.first().cloned().unwrap_or_default();
                let mut reply = json!({
                    "name":name,"txid":primary,"fee_atoms":total_fee,"height":height,"node":last_reply,
                    "tag":tag.map(|tag| tag.to_string()),
                    "transactions":txids.len(),
                    "txids":txids,
                });
                if total_txs > 1 {
                    reply["amount_atoms"] = total_sent.into();
                }
                Ok(reply)
            })
            .await
        }
        _ => Err(USAGE.into()),
    }
}

/// Re-encrypt the wallet, and its pending payment if there is one, with a
/// new password. Each file is replaced only once its new copy is written.
fn change_password(path: &Path, profile: Profile, old: &str, new: &str) -> Result<(), String> {
    let _lock = stark_cli::wallet_lock(path)?;
    let (account, _, seed) = stark_cli::open_wallet_seed(path, old)?;
    let (file, found) = stark_cli::read_wallet(path)?;
    if found != profile {
        return Err(format!("that wallet belongs to {}", found.chain_id));
    }
    let wallet = WalletFile {
        schema: file.schema,
        addresses: file.addresses,
        chain_id: file.chain_id,
        address: account.address().encode().map_err(error)?,
        encrypted_seed_hex: hex::encode(
            crate::wallet::storage::encrypt_data(&seed[..], new).map_err(error)?,
        ),
    };
    let mut replaced = vec![(
        path.to_path_buf(),
        serde_json::to_vec_pretty(&wallet).map_err(error)?,
    )];
    if let Some(tx) = stark_cli::pending(path, old, profile)? {
        let bytes = tx.encode().map_err(error)?;
        let pending = crate::wallet::storage::encrypt_data(&bytes, new).map_err(error)?;
        replaced.push((stark_cli::pending_path(path), pending));
    }
    let staged: Vec<_> = replaced
        .into_iter()
        .map(|(target, bytes)| {
            let mut name = target.as_os_str().to_os_string();
            name.push(".new");
            let staged = PathBuf::from(name);
            let _ = fs::remove_file(&staged);
            stark_cli::write_new(&staged, &bytes).map(|_| (staged, target))
        })
        .collect::<Result<_, String>>()?;
    for (staged, target) in &staged {
        fs::rename(staged, target).map_err(error)?;
    }
    // ZQ-03: the moves on disk too (the files already are).
    if let Some((_, target)) = staged.first() {
        stark_cli::sync_folder(target);
    }
    Ok(())
}

fn human(action: &str, reply: &Value) -> String {
    let field = |key: &str| reply[key].as_str().unwrap_or_default().to_string();
    match action {
        "new" => format!(
            "Wallet {} created.\nRecovery phrase (write it down offline; it is shown only once):\n{}\nAddress (the one you share):\n{}",
            field("name"),
            field("recovery_phrase"),
            field("short_address")
        ),
        "generate-phrase" => field("recovery_phrase"),
        "restore" | "address" | "publish-address" | "new-address" => field("short_address"),
        "integrated-address" => format!(
            "{}\nCustomer tag: {}",
            field("integrated_address"),
            field("tag")
        ),
        "parse-address" => match (reply["valid"].as_bool(), reply["kind"].as_str()) {
            (Some(true), Some(kind)) => match reply["tag"].as_str() {
                Some(tag) => format!("Valid {kind} address, customer tag {tag}"),
                None => format!("Valid {kind} address"),
            },
            _ => "Not an address of this network".to_string(),
        },
        "addresses" => reply["addresses"]
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|entry| entry["short_address"].as_str().unwrap_or_default().to_string())
                    .collect::<Vec<_>>()
                    .join("
")
            })
            .unwrap_or_default(),
        "balance" => {
            let mut text = format!(
                "Spendable: {} {ticker}\nImmature: {} {ticker}\nHeight: {}",
                field("spendable"),
                field("immature"),
                reply["height"],
                ticker = reply["ticker"].as_str().unwrap_or("ZKA"),
            );
            // A payment still in the mempool holds its notes, change
            // included: without this line a wallet that just paid reads 0.
            if let Some(reserved) = reply["reserved_atoms"].as_u64().filter(|atoms| *atoms > 0) {
                text.push_str(&format!(
                    "\nIn a payment not yet mined: {} {ticker} (the change comes back when it is)",
                    format_zka_amount(reserved),
                    ticker = reply["ticker"].as_str().unwrap_or("ZKA"),
                ));
            }
            if let Some(all_txs) = reply["max_sendable_all_txs"].as_u64().filter(|&n| n > 1) {
                let all_atoms = reply["max_sendable_all_atoms"].as_u64().unwrap_or(0);
                let all_fee = reply["max_sendable_all_fee_atoms"].as_u64().unwrap_or(0);
                text.push_str(&format!(
                    "\nSendable across all notes: {} {ticker} (in {all_txs} transactions, total fee {} {ticker})",
                    format_zka_amount(all_atoms),
                    format_zka_amount(all_fee),
                    ticker = reply["ticker"].as_str().unwrap_or("ZKA"),
                ));
            }
            if let Some(reason) = reply["sync_error"].as_str() {
                text.push_str(&format!("\nThe wallet may be behind: {reason}"));
            }
            text
        }
        "list" => reply["wallets"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default(),
        "show-phrase" => field("recovery_phrase"),
        "show-view-key" => format!("{}\n{}", field("view_key"), field("note")),
        "send" => match reply["transactions"].as_u64().unwrap_or(1) {
            n if n > 1 => {
                let ids = reply["txids"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_else(|| field("txid"));
                let fee = format_zka_amount(reply["fee_atoms"].as_u64().unwrap_or(0));
                format!("Sent in {n} transactions (total fee {fee}):\n{ids}")
            }
            _ => format!("Sent. Transaction {}", field("txid")),
        },
        _ => reply.to_string(),
    }
}

pub async fn run(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        return Err(USAGE.into());
    };
    if matches!(action.as_str(), "help" | "--help" | "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let reply = act(action, rest).await?;
    if flag(rest, "--json") {
        println!("{reply}");
    } else if action == "address" && flag(rest, "--full") {
        println!("{}", reply["address"].as_str().unwrap_or_default());
    } else {
        println!("{}", human(action, &reply));
    }
    Ok(())
}

/// El servidor JSON-RPC 2.0 para exchanges (`zoka quantic-pq-wallet-rpc`).
pub mod rpc;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantic::{
        stark::protocol::ledger::{conventional_fee, ATOMS, PREMINE},
        stark_api, stark_node,
    };
    use std::sync::Arc;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    /// Rehearsal 3 (23/12): right after paying, the CLI said "Spendable: 0"
    /// and nothing else. The notes held by the unmined payment get a line.
    #[test]
    fn the_balance_text_names_what_an_unmined_payment_holds() {
        let paying = json!({"spendable": "0", "immature": "0", "height": 13,
            "ticker": "ZOKA", "reserved_atoms": 2_500_000_000u64});
        let text = human("balance", &paying);
        assert!(text.contains("In a payment not yet mined: 2500 ZOKA"), "{text}");
        let idle = json!({"spendable": "2500", "immature": "0", "height": 13,
            "ticker": "ZOKA", "reserved_atoms": 0});
        assert!(!human("balance", &idle).contains("not yet mined"));
    }

    /// The launch vectors (`docs/MAINNET-VECTORES.md`) from the phrase, as
    /// ZSilent, the RPC and the CLI read it: typed with capitals, extra
    /// spaces or line breaks it is the same wallet. The document lists the
    /// very values of the table.
    #[test]
    fn the_mainnet_launch_vectors_from_the_phrase() {
        use crate::quantic::stark::protocol::vectors::{zoka_id_code, MAINNET, TAGS};
        let doc = include_str!("../../docs/MAINNET-VECTORES.md");
        for vector in &MAINNET {
            let mut first_capital = vector.phrase.to_string();
            first_capital[..1].make_ascii_uppercase();
            let typed = [
                vector.phrase.to_string(),
                first_capital,
                vector.phrase.to_uppercase(),
                format!("  {}\r\n", vector.phrase.replace(' ', "  \n")),
            ];
            for phrase in &typed {
                assert_eq!(*seed_of(phrase).unwrap(), vector.entropy, "{phrase:?}");
            }
            let full = Account::from_seed(&vector.entropy, 1, 0).unwrap().address();
            // What `quantic-pq-wallet` shows as the wallet's short address.
            assert_eq!(short_of(&full.encode().unwrap(), Profile::MAINNET), vector.address);
            let short = full.short_address().unwrap();
            for value in [vector.phrase, vector.full_start, vector.full_sha256, vector.address, vector.id] {
                assert!(doc.contains(value), "the document lacks {value}");
            }
            for (tag, (deposit, id)) in TAGS.iter().zip(vector.deposits) {
                assert_eq!(IntegratedAddress::new(short, *tag).encode(), deposit);
                assert_eq!(zoka_id_code(deposit, 1).as_deref(), Some(id));
                assert!(doc.contains(deposit) && doc.contains(id), "the document lacks {deposit}");
                assert!(doc.contains(&tag.to_string()), "the document lacks code {tag}");
            }
        }
        // A phrase with a word missing or out of the list is refused.
        let short = MAINNET[0].phrase.rsplit_once(' ').unwrap().0;
        assert!(seed_of(short).is_err());
        assert!(seed_of(&MAINNET[0].phrase.replace("art", "arts")).is_err());
    }

    fn base(dir: &Path) -> Vec<String> {
        args(&[
            "--network",
            "regtest",
            "--dir",
            dir.to_str().unwrap(),
            "--password",
            "a test password",
        ])
    }

    fn with(dir: &Path, more: &[&str]) -> Vec<String> {
        let mut all = base(dir);
        all.extend(args(more));
        all
    }

    /// Point 4: more receive addresses of the same seed, written to the
    /// wallet file; the main one stays, and there are at most eight.
    #[tokio::test]
    async fn a_wallet_gets_more_addresses_and_keeps_its_main_one() {
        let dir = tempfile::tempdir().unwrap();
        let created = act("new", &with(dir.path(), &["--name", "alice"]))
            .await
            .unwrap();
        let main = created["address"].as_str().unwrap().to_string();
        let file = dir.path().join("wallets").join("alice.json");
        let before = fs::read_to_string(&file).unwrap();
        assert!(!before.contains("addresses"), "one address is written as before");

        // No node at this API: the address is made, and left to publish later.
        let closed = ["--name", "alice", "--api", "http://127.0.0.1:9"];
        let second = act("new-address", &with(dir.path(), &closed))
            .await
            .unwrap();
        assert_eq!(second["index"], 1);
        assert_eq!(second["published"], false);
        assert_ne!(second["address"], main.as_str());
        let listed = act("addresses", &with(dir.path(), &["--name", "alice"]))
            .await
            .unwrap();
        let list = listed["addresses"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["address"], main.as_str());
        assert_eq!(list[1]["address"], second["address"]);
        let shown = act("address", &with(dir.path(), &["--name", "alice"]))
            .await
            .unwrap();
        assert_eq!(shown["address"], main.as_str());
        // The phrase restores the main one; the others are the same seed's.
        let (accounts, _) = stark_cli::open_wallet_accounts(&file, "a test password").unwrap();
        assert_eq!(accounts.len(), 2);
        assert_eq!(accounts[1].address().encode().unwrap(), second["address"].as_str().unwrap());

        // Up to eight; the others without publishing (a few seconds each).
        for _ in 2..crate::quantic::stark::protocol::light::MAX_ADDRESSES {
            stark_cli::add_address(&file, "a test password").unwrap();
        }
        assert!(stark_cli::add_address(&file, "a test password").is_err());
        assert!(act("new-address", &with(dir.path(), &closed)).await.is_err());
    }

    /// Bug bounty (26/12/2026): each address has its own view key, and
    /// `show-view-key` showed the main one's as the whole wallet's. With
    /// `--index N` it shows any address's, and with more than one address
    /// it says which one the key covers. One address: as before.
    #[tokio::test]
    async fn a_view_key_is_shown_for_each_address() {
        let dir = tempfile::tempdir().unwrap();
        act("new", &with(dir.path(), &["--name", "alice"])).await.unwrap();
        let file = dir.path().join("wallets").join("alice.json");
        let only = act("show-view-key", &with(dir.path(), &["--name", "alice"])).await.unwrap();
        assert_eq!((only["index"].clone(), only["addresses"].clone()), (json!(0), json!(1)));
        assert_eq!(
            only["note"],
            "whoever holds this key sees every payment and the balance of this wallet; it cannot spend"
        );
        assert!(act("show-view-key", &with(dir.path(), &["--name", "alice", "--index", "1"])).await.is_err());

        let closed = ["--name", "alice", "--api", "http://127.0.0.1:9"];
        act("new-address", &with(dir.path(), &closed)).await.unwrap();
        let (accounts, _) = stark_cli::open_wallet_accounts(&file, "a test password").unwrap();
        for (index, account) in accounts.iter().enumerate() {
            let index = index.to_string();
            let at = ["--name", "alice", "--index", index.as_str()];
            let full = act("show-view-key", &with(dir.path(), &at)).await.unwrap();
            assert_eq!(full["view_key"], account.view_key().unwrap().encode().as_str());
            assert_eq!((full["kind"].clone(), full["addresses"].clone()), (json!("full"), json!(2)));
            let note = full["note"].as_str().unwrap();
            assert!(note.contains(&format!("address {index} of this wallet only")) && note.contains("--index 0 to 1"), "{note}");
            let incoming = act("show-view-key", &[with(dir.path(), &at), args(&["--incoming"])].concat())
                .await
                .unwrap();
            assert_eq!(incoming["view_key"], account.incoming_view_key().unwrap().encode().as_str());
            assert!(incoming["note"].as_str().unwrap().contains(&format!("address {index} of this wallet")));
        }
        let main = act("show-view-key", &with(dir.path(), &["--name", "alice"])).await.unwrap();
        assert_eq!(main["view_key"], accounts[0].view_key().unwrap().encode().as_str());
        // Bug bounty ZB-ZDTY6M: a typo in --incoming must fail, never return the full key.
        let typo = act("show-view-key", &with(dir.path(), &["--name", "alice", "--incomng"])).await.unwrap_err();
        assert!(typo.contains("unknown option --incomng"), "{typo}");
        // ZSilent passes --peer on every call; keep it accepted.
        assert!(act("show-view-key", &with(dir.path(), &["--name", "alice", "--peer", "node.json"])).await.is_ok());
        assert!(act("show-view-key", &with(dir.path(), &["--name", "alice", "--index", "2"])).await.is_err());
        assert!(act("show-view-key", &with(dir.path(), &["--name", "alice", "--index", "one"])).await.is_err());
    }

    /// Bug bounty ZQ-12 (26/12/2026): a restore read for the main address
    /// only, and an address added later is read from then on, so what had
    /// reached the restored wallet's other addresses was never found.
    /// `restore --addresses N` reads them all from the first block;
    /// `new-address` on a wallet that already read the chain says how.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restore_told_its_addresses_finds_their_past() {
        let dir = tempfile::tempdir().unwrap();
        let miner = act("new", &with(dir.path(), &["--name", "miner"])).await.unwrap();
        let miner_address = Address::decode(miner["address"].as_str().unwrap(), 3).unwrap();
        act("new", &with(dir.path(), &["--name", "shop"])).await.unwrap();
        let closed = ["--name", "shop", "--api", "http://127.0.0.1:9"];
        let second = act("new-address", &with(dir.path(), &closed)).await.unwrap();
        assert!(second.get("history_note").is_none(), "nothing read yet: {second}");
        let storage =
            Arc::new(crate::storage::RocksDbStorage::new(dir.path().join("node")).unwrap());
        storage
            .put_raw(stark_api::DB_MARKER, Profile::REGTEST.chain_id.as_bytes().to_vec())
            .unwrap();
        let node = stark_api::NodeState::new(storage).unwrap();
        stark_node::mine_once(&node, miner_address.clone()).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let served = node.clone();
        let server = tokio::spawn(async move { axum::serve(listener, stark_api::router(served)).await });
        let on = |name: &str, more: &[&str]| {
            [with(dir.path(), &["--name", name, "--api", &api]), args(more)].concat()
        };
        // Paid at the shop's address #1.
        let to = second["address"].as_str().unwrap();
        act("send", &on("miner", &["--to", to, "--amount", "20"])).await.unwrap();
        stark_node::mine_once(&node, miner_address.clone()).await.unwrap();
        let phrase = {
            let shop = dir.path().join("wallets").join("shop.json");
            let (_, _, seed) = stark_cli::open_wallet_seed(&shop, "a test password").unwrap();
            phrase_of(&seed).unwrap()
        };
        let restore = |name: &str, more: &[&str]| {
            [with(dir.path(), &["--name", name, "--phrase", phrase.as_str()]), args(more)].concat()
        };

        // Restored with its main address only: #1's payment is not found.
        let one = act("restore", &restore("one", &[])).await.unwrap();
        assert_eq!(one["addresses"], 1);
        let seen = act("balance", &on("one", &[])).await.unwrap();
        assert_eq!(seen["spendable_atoms"], 0, "{seen}");
        // Its state, left by itself with fewer addresses, is not taken for a
        // read of all of them.
        let one_file = dir.path().join("wallets").join("one.json");
        let aside = dir.path().join("one-aside.json");
        fs::rename(&one_file, &aside).unwrap();
        let refused = act("restore", &restore("one", &["--addresses", "2"])).await.unwrap_err();
        assert!(refused.contains("not 2") && refused.contains("move it away"), "{refused}");
        assert!(!one_file.exists());
        fs::rename(&aside, &one_file).unwrap();
        // Adding #1 now reads it from here on, and the reply says so.
        let later = act("new-address", &with(dir.path(), &["--name", "one", "--api", "http://127.0.0.1:9"]))
            .await
            .unwrap();
        assert_eq!(later["address"], second["address"]);
        let note = later["history_note"].as_str().unwrap();
        assert!(note.contains("--addresses 2"), "{note}");
        let still = act("balance", &on("one", &[])).await.unwrap();
        assert_eq!(still["spendable_atoms"], 0, "{still}");

        // Told it had two: both are read from the first block.
        let two = act("restore", &restore("two", &["--addresses", "2"])).await.unwrap();
        assert_eq!(two["addresses"], 2);
        let found = act("balance", &on("two", &[])).await.unwrap();
        assert_eq!(found["spendable_atoms"], 20 * ATOMS, "{found}");
        let listed = act("addresses", &with(dir.path(), &["--name", "two"])).await.unwrap();
        assert_eq!(listed["addresses"][1]["address"], second["address"]);

        // Out of range, or on a new wallet: refused.
        for count in ["0", "9", "two"] {
            assert!(act("restore", &restore("other", &["--addresses", count])).await.is_err(), "{count}");
        }
        assert!(act("new", &with(dir.path(), &["--name", "other", "--addresses", "2"])).await.is_err());
        server.abort();
    }

    #[tokio::test]
    async fn a_wallet_is_created_shown_restored_and_rekeyed() {
        let dir = tempfile::tempdir().unwrap();
        let created = act("new", &with(dir.path(), &["--name", "alice"]))
            .await
            .unwrap();
        let phrase = created["recovery_phrase"].as_str().unwrap().to_string();
        assert_eq!(phrase.split_whitespace().count(), 24);
        let address = created["address"].as_str().unwrap().to_string();
        assert!(address.starts_with("zqregtest2"));
        let short = created["short_address"].as_str().unwrap().to_string();
        assert!(act("new", &with(dir.path(), &["--name", "alice"]))
            .await
            .is_err());

        // The same phrase restores the same wallet under another name.
        let restored = act(
            "restore",
            &with(dir.path(), &["--name", "copy", "--phrase", &phrase]),
        )
        .await
        .unwrap();
        assert_eq!(restored["address"], address.as_str());
        let shown = act("show-phrase", &with(dir.path(), &["--address", &short]))
            .await
            .unwrap();
        assert_eq!(shown["recovery_phrase"], phrase.as_str());
        // Its view key names the same wallet and opens nothing else.
        let viewed = act("show-view-key", &with(dir.path(), &["--name", "copy"]))
            .await
            .unwrap();
        let key =
            zoka_pq_pool::wallet::ViewKey::decode(viewed["view_key"].as_str().unwrap(), 3).unwrap();
        assert_eq!(key.address().encode().unwrap(), address);
        assert_eq!(viewed["kind"], "full");
        // `--incoming` gives the half that reads what arrives: another text,
        // the same wallet, and not a key the full one's readers accept.
        let incoming = act(
            "show-view-key",
            &with(dir.path(), &["--name", "copy", "--incoming"]),
        )
        .await
        .unwrap();
        assert_eq!(incoming["kind"], "incoming");
        let text = incoming["view_key"].as_str().unwrap();
        let half = zoka_pq_pool::wallet::IncomingViewKey::decode(text, 3).unwrap();
        assert_eq!(half.address().encode().unwrap(), address);
        assert_eq!(key.incoming().unwrap().encode(), text);
        assert!(zoka_pq_pool::wallet::ViewKey::decode(text, 3).is_err());
        let listed = act("list", &base(dir.path())).await.unwrap();
        assert_eq!(listed["wallets"], json!(["alice", "copy"]));
        assert_eq!(listed["details"][0]["unlocked"], true);

        // A new password opens it; the old one no longer does.
        std::env::set_var("ZOKA_TEST_NEW_PASSWORD", "another password");
        act(
            "change-password",
            &with(
                dir.path(),
                &[
                    "--name",
                    "alice",
                    "--new-password-env",
                    "ZOKA_TEST_NEW_PASSWORD",
                ],
            ),
        )
        .await
        .unwrap();
        assert!(act("show-phrase", &with(dir.path(), &["--name", "alice"]))
            .await
            .is_err());
        let mut rekeyed = args(&[
            "--network",
            "regtest",
            "--dir",
            dir.path().to_str().unwrap(),
        ]);
        rekeyed.extend(args(&["--password", "another password", "--name", "alice"]));
        assert_eq!(
            act("show-phrase", &rekeyed).await.unwrap()["recovery_phrase"],
            phrase.as_str()
        );

        // A backup is the encrypted file; importing it checks the password.
        let out = dir.path().join("alice.backup.json");
        act(
            "backup",
            &rekeyed
                .iter()
                .cloned()
                .chain(args(&["--out", out.to_str().unwrap()]))
                .collect::<Vec<_>>(),
        )
        .await
        .unwrap();
        assert!(act(
            "import-backup",
            &with(
                dir.path(),
                &["--name", "again", "--file", out.to_str().unwrap()]
            )
        )
        .await
        .is_err());
        let mut import = rekeyed.clone();
        import.retain(|a| a != "alice" && a != "--name");
        import.extend(args(&["--name", "again", "--file", out.to_str().unwrap()]));
        assert_eq!(
            act("import-backup", &import).await.unwrap()["address"],
            address.as_str()
        );
        assert!(act("new", &with(dir.path(), &["--name", "../escape"]))
            .await
            .is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn balance_history_and_a_payment_run_on_the_light_engine() {
        let dir = tempfile::tempdir().unwrap();
        let created = act("new", &with(dir.path(), &["--name", "miner"]))
            .await
            .unwrap();
        let address = Address::decode(created["address"].as_str().unwrap(), 3).unwrap();
        let friend = act("new", &with(dir.path(), &["--name", "friend"]))
            .await
            .unwrap();

        // The wallet's node, with one block mined to the wallet.
        let storage =
            Arc::new(crate::storage::RocksDbStorage::new(dir.path().join("node")).unwrap());
        storage
            .put_raw(
                stark_api::DB_MARKER,
                Profile::REGTEST.chain_id.as_bytes().to_vec(),
            )
            .unwrap();
        let node = stark_api::NodeState::new(storage).unwrap();
        // Block 1 carries the premine, spendable at once; block 2 a coinbase
        // that matures two blocks later.
        let (first, _) = stark_node::mine_once(&node, address.clone()).await.unwrap();
        let (second, _) = stark_node::mine_once(&node, address.clone()).await.unwrap();
        // Its loopback API, as ZSilent's node serves it.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let served = node.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, stark_api::router(served)).await
        });

        // Without the node the wallet answers what it has, and says so.
        let alone = act(
            "balance",
            &with(dir.path(), &["--name", "miner", "--api", "http://127.0.0.1:9"]),
        )
        .await
        .unwrap();
        assert_eq!(alone["node_behind"], true);
        assert_eq!(alone["height"], 0);

        let synced = with(dir.path(), &["--name", "miner", "--api", &api]);
        let balance = act("balance", &synced).await.unwrap();
        assert_eq!(balance["node_behind"], false, "{balance}");
        assert_eq!(balance["height"], 2);
        assert_eq!(balance["spendable_atoms"], PREMINE, "{balance}");
        let immature = balance["immature_atoms"].as_u64().unwrap();
        assert!(immature > 0, "{balance}");
        let fee = conventional_fee(1, 2);
        assert_eq!(balance["max_sendable_atoms"], PREMINE - fee);

        // Newest first, with each block's own time.
        let history = act("history", &synced).await.unwrap();
        assert_eq!(history["count"], 2);
        let entries = &history["transactions"];
        assert_eq!(entries[0]["kind"], "coinbase");
        assert_eq!(entries[0]["height"], 2);
        assert_eq!(entries[0]["amount_atoms"], immature);
        assert_eq!(entries[0]["timestamp"], second.header.timestamp);
        assert_eq!(entries[1]["height"], 1);
        assert_eq!(entries[1]["amount_atoms"], PREMINE);
        assert_eq!(entries[1]["timestamp"], first.header.timestamp);
        assert_eq!(entries[1]["confirmations"], 2);
        let limited = act(
            "history",
            &[synced.clone(), args(&["--limit", "1"])].concat(),
        )
        .await
        .unwrap();
        assert_eq!(limited["transactions"].as_array().unwrap().len(), 1);

        let estimate = act(
            "estimate-fee",
            &[synced.clone(), args(&["--amount", "1"])].concat(),
        )
        .await
        .unwrap();
        assert_eq!(estimate["enough"], true, "{estimate}");
        assert_eq!(estimate["fee_atoms"], fee);
        assert_eq!(estimate["inputs"], 1);
        assert_eq!(estimate["change_atoms"], PREMINE - ATOMS - fee);
        let too_much = act(
            "estimate-fee",
            &[synced.clone(), args(&["--amount", "6000000"])].concat(),
        )
        .await
        .unwrap();
        assert_eq!(too_much["enough"], false, "{too_much}");

        // The state stays beside the wallet, sealed: the next call reads only
        // the blocks that are new.
        let sealed = dir.path().join("wallets").join("miner.json.light");
        assert!(fs::read(&sealed).unwrap().starts_with(LIGHT_MAGIC));
        stark_node::mine_once(&node, address.clone()).await.unwrap();
        let later = act("balance", &synced).await.unwrap();
        assert_eq!(later["height"], 3, "{later}");

        // A payment: proved here, held, taken by the node.
        let to = friend["address"].as_str().unwrap();
        let sent = act(
            "send",
            &[
                synced.clone(),
                args(&["--to", to, "--amount", "5", "--memo", "gracias"]),
            ]
            .concat(),
        )
        .await
        .unwrap();
        assert_eq!(sent["fee_atoms"], fee, "{sent}");
        let payment = node.mempool.lock().unwrap().get(
            &hex::decode(sent["txid"].as_str().unwrap()).unwrap().try_into().unwrap()
        ).unwrap().clone();
        blocking(move || {
            let id = hex::encode(payment.txid());
            let post = "POST /transactions HTTP/1.1".to_string();
            let lookup = format!("GET /transactions/{id} HTTP/1.1");
            for (script, succeeds) in [
                // The node consumes the upload then closes without a reply.
                (vec![
                    (post.clone(), 0, Value::Null),
                    (post.clone(), 200, json!({"txid":id,"already_known":true})),
                ], true),
                (vec![
                    (post.clone(), 503, json!({"error":"busy"})),
                    (post.clone(), 202, json!({"txid":id,"accepted":true})),
                ], true),
                // The first request may have been accepted. Its retry now
                // conflicts because it was mined: the lookup recovers it.
                (vec![
                    (post.clone(), 500, json!({"error":"response lost"})),
                    (post.clone(), 422, json!({"error":"spent nullifier"})),
                    (lookup.clone(), 200, json!({"txid":id,"status":"confirmed","height":4})),
                ], true),
                // Absence is not rejection after an uncertain submission.
                (vec![
                    (post.clone(), 500, json!({"error":"response lost"})),
                    (post.clone(), 503, json!({"error":"busy"})),
                    (post.clone(), 503, json!({"error":"busy"})),
                    (post.clone(), 503, json!({"error":"busy"})),
                    (lookup.clone(), 404, json!({"error":"not found here"})),
                ], false),
            ] {
                let (api, server) = scripted_node(script, payment.encode().unwrap());
                let result = submit_payment(&api, &payment);
                server.join().unwrap();
                if succeeds {
                    assert_eq!(result.unwrap().1["txid"], id);
                } else {
                    assert!(result.unwrap_err().contains("outcome is unknown"));
                }
            }
            Ok(())
        }).await.unwrap();
        let held = act("balance", &synced).await.unwrap();
        assert_eq!(held["pending_payment"], true, "{held}");
        assert_eq!(held["reserved_atoms"], PREMINE, "{held}");
        let second_payment = act(
            "estimate-fee",
            &[synced.clone(), args(&["--amount", "1"])].concat(),
        )
        .await
        .unwrap();
        assert_eq!(second_payment["enough"], false, "{second_payment}");

        // Mined: the friend has it, and the miner its change.
        stark_node::mine_once(&node, address.clone()).await.unwrap();
        let theirs = act(
            "balance",
            &with(dir.path(), &["--name", "friend", "--api", &api]),
        )
        .await
        .unwrap();
        assert_eq!(theirs["spendable_atoms"], 5 * ATOMS, "{theirs}");
        let mine = act("balance", &synced).await.unwrap();
        assert_eq!(mine["pending_payment"], false, "{mine}");
        assert_eq!(mine["reserved_atoms"], 0, "{mine}");
        assert!(
            mine["spendable_atoms"].as_u64().unwrap() >= PREMINE - 5 * ATOMS - fee,
            "{mine}"
        );
        let history = act("history", &synced).await.unwrap();
        assert_eq!(history["transactions"][0]["kind"], "sent", "{history}");
        assert_eq!(history["transactions"][0]["txid"], sent["txid"]);

        // A state that does not open (damaged, another wallet's) stops the
        // wallet (ZQ-04B); moved away, the wallet reads the chain again and
        // answers the same.
        fs::write(&sealed, b"ZQLIGHT1 not a state").unwrap();
        let refused = act("balance", &synced).await.unwrap_err();
        assert!(refused.contains("cannot be used") && refused.contains("move the file away"), "{refused}");
        fs::rename(&sealed, dir.path().join("moved-away.light")).unwrap();
        let again = act("balance", &synced).await.unwrap();
        assert_eq!(again["spendable_atoms"], mine["spendable_atoms"], "{again}");
        server.abort();
    }

    /// Bug bounty ZQ-04B (26/12/2026): one damaged byte in `.light` (no
    /// power cut needed) and the next call started a fresh state without
    /// the reservation: the held note was spendable again while the payment
    /// waited in the node's pool, a retried order took another note and
    /// both payments were mined. A state that is there and does not open now
    /// stops the wallet (balance, fees, payments) until the file is put back
    /// or moved away; put back, the payment is held as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_damaged_state_stops_the_wallet_instead_of_freeing_the_held_payment() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = |name: &str| with(dir.path(), &["--name", name]);
        let miner = act("new", &wallet("miner")).await.unwrap();
        let miner_address = Address::decode(miner["address"].as_str().unwrap(), 3).unwrap();
        let friend = act("new", &wallet("friend")).await.unwrap();
        let shop = act("new", &wallet("shop")).await.unwrap();
        let storage =
            Arc::new(crate::storage::RocksDbStorage::new(dir.path().join("node")).unwrap());
        storage
            .put_raw(stark_api::DB_MARKER, Profile::REGTEST.chain_id.as_bytes().to_vec())
            .unwrap();
        let node = stark_api::NodeState::new(storage).unwrap();
        stark_node::mine_once(&node, miner_address.clone()).await.unwrap();
        stark_node::mine_once(&node, miner_address.clone()).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let served = node.clone();
        let server = tokio::spawn(async move { axum::serve(listener, stark_api::router(served)).await });
        let on = |name: &str, more: &[&str]| {
            [with(dir.path(), &["--name", name, "--api", &api]), args(more)].concat()
        };

        // The friend gets one note of 100 and pays an order of 30 with it.
        let to_friend = friend["address"].as_str().unwrap();
        act("send", &on("miner", &["--to", to_friend, "--amount", "100"])).await.unwrap();
        stark_node::mine_once(&node, miner_address.clone()).await.unwrap();
        let to_shop = shop["address"].as_str().unwrap();
        let order = ["--to", to_shop, "--amount", "30", "--memo", "order 7"];
        act("send", &on("friend", &order)).await.unwrap();
        let held = act("balance", &on("friend", &[])).await.unwrap();
        assert_eq!(held["reserved_atoms"], 100 * ATOMS, "{held}");

        // One byte of the sealed state damaged: nothing answers, nothing pays.
        let sealed = dir.path().join("wallets").join("friend.json.light");
        let whole = fs::read(&sealed).unwrap();
        let mut bytes = whole.clone();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x01;
        fs::write(&sealed, &bytes).unwrap();
        for (action, more) in [
            ("balance", &[][..]),
            ("estimate-fee", &["--amount", "30"][..]),
            ("send", &order[..]),
        ] {
            let refused = act(action, &on("friend", more)).await.unwrap_err();
            assert!(refused.contains("cannot be used") && refused.contains("friend.json.light"), "{action}: {refused}");
        }
        assert_eq!(fs::read(&sealed).unwrap(), bytes, "the damaged file is left as it was");
        // Cut short, or not a state at all: the same.
        fs::write(&sealed, &whole[..whole.len() - 1]).unwrap();
        assert!(act("balance", &on("friend", &[])).await.is_err());
        fs::write(&sealed, &whole[..10]).unwrap();
        assert!(act("balance", &on("friend", &[])).await.is_err());
        // Put back, the payment is held as before.
        fs::write(&sealed, &whole).unwrap();
        let back = act("balance", &on("friend", &[])).await.unwrap();
        assert_eq!(back["reserved_atoms"], 100 * ATOMS, "{back}");
        assert_eq!(back["pending_payment"], true, "{back}");

        // A state an older version wrote, in a format this one no longer
        // reads, is read again from the chain, as before.
        let path = dir.path().join("wallets").join("shop.json");
        let (_, profile, seed) = stark_cli::open_wallet_seed(&path, "a test password").unwrap();
        let older = seal_light(&light_key(&seed, profile), profile.chain_id, &[3, 0, 0, 0]).unwrap();
        fs::write(light_path(&path), older).unwrap();
        let fresh = act("balance", &on("shop", &[])).await.unwrap();
        assert_eq!(fresh["spendable_atoms"], 0, "{fresh}");

        // A state left by a wallet whose file went away: kept for its own
        // seed (its payment still held), refused for any other.
        let friend_path = dir.path().join("wallets").join("friend.json");
        let phrase = {
            let (_, _, seed) = stark_cli::open_wallet_seed(&friend_path, "a test password").unwrap();
            phrase_of(&seed).unwrap()
        };
        fs::rename(&friend_path, dir.path().join("friend-file-aside.json")).unwrap();
        let other = act("new", &wallet("friend")).await.unwrap_err();
        assert!(other.contains("another wallet is left"), "{other}");
        assert!(!friend_path.exists(), "no wallet file was written");
        act("restore", &[wallet("friend"), args(&["--phrase", phrase.as_str()])].concat())
            .await
            .unwrap();
        let restored = act("balance", &on("friend", &[])).await.unwrap();
        assert_eq!(restored["reserved_atoms"], 100 * ATOMS, "{restored}");
        server.abort();
    }

    /// A real TCP endpoint: every retry must carry byte-for-byte the same
    /// proven transaction. Deadlines keep a missing request from hanging QA.
    fn scripted_node(
        replies: Vec<(String, u16, Value)>,
        expected_body: Vec<u8>,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let task = std::thread::spawn(move || {
            for (request, status, reply) in replies {
                let deadline = std::time::Instant::now() + Duration::from_secs(15);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(std::time::Instant::now() < deadline, "missing {request}");
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                // On Windows an accepted socket inherits the listener's
                // non-blocking mode: reads would fail with WouldBlock (10035).
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim(), request);
                let mut size = 0;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" { break; }
                    if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        size = length.trim().parse::<usize>().unwrap();
                    }
                }
                let mut body = vec![0; size];
                reader.read_exact(&mut body).unwrap();
                if request.starts_with("POST") { assert_eq!(body, expected_body); }
                if status == 0 { continue; }
                let body = serde_json::to_vec(&reply).unwrap();
                write!(stream, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        (api, task)
    }

    #[test]
    fn busy_errors_do_not_claim_the_node_is_behind() {
        let message = api_ok(503, json!({"error":"worker queue full"})).unwrap_err();
        assert!(message.contains("node is busy"));
        assert!(!message.contains("not in sync"));
        assert!(transport_error("node API 127.0.0.1:9195: connection reset"));
        assert!(!transport_error("node API reply too large"));
    }

    /// The network upgrade of the narrow proof, rehearsed on a node: once the
    /// chain reaches the activation height, the same wallet proves its next
    /// payment with version 4 by itself, and the node takes and mines it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn after_the_activation_height_payments_prove_with_version_4() {
        use crate::quantic::stark::protocol::{
            ledger::{proof_version_for, REGTEST_PROOF_V4_HEIGHT},
            PROOF_V4,
        };
        let dir = tempfile::tempdir().unwrap();
        let created = act("new", &with(dir.path(), &["--name", "miner"]))
            .await
            .unwrap();
        let address = Address::decode(created["address"].as_str().unwrap(), 3).unwrap();
        let friend = act("new", &with(dir.path(), &["--name", "friend"]))
            .await
            .unwrap();
        let storage =
            Arc::new(crate::storage::RocksDbStorage::new(dir.path().join("node")).unwrap());
        storage
            .put_raw(
                stark_api::DB_MARKER,
                Profile::REGTEST.chain_id.as_bytes().to_vec(),
            )
            .unwrap();
        let node = stark_api::NodeState::new(storage).unwrap();
        // Up to the block before the switch: the next one proves with v4.
        for _ in 1..REGTEST_PROOF_V4_HEIGHT {
            stark_node::mine_once(&node, address.clone()).await.unwrap();
        }
        assert_eq!(proof_version_for(3, REGTEST_PROOF_V4_HEIGHT), PROOF_V4);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let served = node.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, stark_api::router(served)).await
        });
        let synced = with(dir.path(), &["--name", "miner", "--api", &api]);
        let to = friend["address"].as_str().unwrap();
        let sent = act(
            "send",
            &[synced.clone(), args(&["--to", to, "--amount", "7"])].concat(),
        )
        .await
        .unwrap();
        let txid: [u8; 32] = hex::decode(sent["txid"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let proof = node
            .mempool
            .lock()
            .unwrap()
            .get(&txid)
            .expect("the node took the payment")
            .proof
            .clone();
        assert_eq!(proof.version, PROOF_V4);
        assert!(proof.proof.len() < 1_000_000, "{} bytes", proof.proof.len());
        stark_node::mine_once(&node, address.clone()).await.unwrap();
        let theirs = act(
            "balance",
            &with(dir.path(), &["--name", "friend", "--api", &api]),
        )
        .await
        .unwrap();
        assert_eq!(theirs["spendable_atoms"], 7 * ATOMS, "{theirs}");
        assert_eq!(theirs["height"], REGTEST_PROOF_V4_HEIGHT, "{theirs}");
        server.abort();
    }

    /// A wallet file opens only on its own chain: a testnet wallet is not a
    /// mainnet one with the same seed, nor the other way around.
    #[test]
    fn a_wallet_opens_only_on_its_own_chain() {
        let dir = tempfile::tempdir().unwrap();
        let testnet = dir.path().join("testnet.json");
        stark_cli::create_wallet(&testnet, Profile::TESTNET, &[3; 32], "test password").unwrap();
        let mainnet = dir.path().join("mainnet.json");
        let address = stark_cli::create_wallet(&mainnet, Profile::MAINNET, &[3; 32], "test password").unwrap();
        assert!(address.starts_with("ZQKEY"), "{address}");
        assert!(Light::open(&testnet, "test password", Profile::TESTNET).is_ok());
        assert!(Light::open(&mainnet, "test password", Profile::MAINNET).is_ok());
        for (file, other) in [(&testnet, Profile::MAINNET), (&mainnet, Profile::TESTNET)] {
            let refused = Light::open(file, "test password", other).err().unwrap();
            assert!(refused.contains("belongs to"), "{refused}");
        }
    }

    #[test]
    fn the_api_client_reads_plain_and_chunked_replies() {
        assert_eq!(
            dechunk(b"4\r\nwiki\r\n5\r\npedia\r\n0\r\n\r\n").unwrap(),
            b"wikipedia"
        );
        assert!(dechunk(b"9\r\nshort\r\n").is_err());
        // Bug bounty (26/12/2026): a chunk size near 2^64 panicked the
        // wallet thread (`size + 2` overflowed); it is a malformed reply.
        assert!(dechunk(b"zz\r\nab\r\n0\r\n\r\n").is_err());
        for size in ["ffffffffffffffff", "fffffffffffffffe", "fffffffffffffffd"] {
            let body = format!("{size}\r\nab\r\n0\r\n\r\n");
            let read = std::panic::catch_unwind(|| dechunk(body.as_bytes()));
            assert!(matches!(read, Ok(Err(_))), "{size}");
        }
        assert!(api_call(
            "http://192.168.1.1:9140",
            "GET",
            "/status",
            None,
            Duration::from_secs(1)
        )
        .is_err());
        assert!(api_call(
            "https://127.0.0.1:9140",
            "GET",
            "/status",
            None,
            Duration::from_secs(1)
        )
        .is_err());
    }

    /// `send --undeclared` is for a mainnet rehearsal only: never the testnet
    /// or a local network, and never once the genesis is in the binary.
    #[test]
    fn an_undeclared_payment_is_only_for_a_mainnet_rehearsal() {
        assert!(!super::undeclared_allowed(2));
        assert!(!super::undeclared_allowed(3));
        assert_eq!(
            super::undeclared_allowed(1),
            crate::economics::QUANTIC_PQ_MAINNET_GENESIS.is_none()
        );
    }

    #[test]
    fn parse_address_tells_full_short_and_integrated_apart() {
        let account = Account::from_seed(&[41; 32], Profile::REGTEST.network, 0).unwrap();
        let full = account.address();
        let short = full.short_address().unwrap();
        let integrated = IntegratedAddress::new(short, 9_007_199_254_740_993).encode();
        let check = |text: &str| parse_address(text, Profile::REGTEST);
        assert_eq!(check(&full.encode().unwrap()).unwrap()["kind"], "full");
        assert_eq!(check(&short.encode()).unwrap()["kind"], "short");
        let parsed = check(&integrated).unwrap();
        assert_eq!(parsed["kind"], "integrated");
        // Above 2^53: a string, so JavaScript does not round it.
        assert_eq!(parsed["tag"], "9007199254740993");
        assert_eq!(parsed["short_address"], short.encode().as_str());
        assert!(check("zqregtest2notanaddress").is_none());
        assert!(check(&integrated.replacen("zqregtesti2", "zqtesti2", 1)).is_none());
    }
}
