//! Explicit-path node, mirror synchronization and broadcast tools for the STARK
//! v2 chains. The database marker names the chain; `--network` picks it for a
//! new database.
//!
//! A serving node keeps a session with every pinned peer (`--peer` files and
//! the manifest's seeds) and with up to eight peers learned through the
//! exchange in `stark_net`. All of them are dialed from the node's own server
//! endpoint.
//!
//! Checkpoints: every session first brings the newer of the two sides' latest
//! checkpoints to the other, then moves blocks, so a fresh checkpoint already
//! constrains what the pull imports. With `--authority DIR` the node is the
//! chain's checkpoint authority (the team's PC) and signs them itself.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use iroh::{endpoint::presets, Endpoint, EndpointAddr, EndpointId};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::{sync::watch, task::JoinSet};
use zeroize::Zeroizing;

use super::{
    stark::{self, Profile},
    stark_api::{self, NodeState},
    stark_cli::{open_db, read_bounded, write_new},
    stark_directory::{
        self, AddressRecord, LOOKUPS_PER_CYCLE, PUSHES_PER_MINUTE, REPUBLISH_EVERY,
    },
    stark_net::{self, Client, Head, NodeDescriptor, ServerIdentity},
    stark_peers::{Manifest, PeerBook, MAX_MANIFEST_BYTES},
    stark_pool::{self, PoolConfig},
    stark_stratum::StarkBackend,
    stark_treasury, stark_txindex,
};
use crate::{
    checkpoint_authority::{
        self, Acceptance, AuthorityKeys, CheckpointSigner, SignedCheckpoint, AUTHORITY_KEY_FILE,
        AUTHORITY_MLDSA_KEY_FILE,
    },
    hybrid_signature::{load_mldsa_seed, HybridSigningKey},
    state::chain::{apply_block, ChainError},
    storage::BlockFormat,
    types::{Block, BlockHeader},
};
use stark::protocol::{
    transaction::{Transaction, MAX_TRANSACTION_BYTES},
    wallet::{Address, ShortAddress},
};

const IDENTITY_SCHEMA: &str = "zoka-quantic-stark-node-identity-v2";
const MAX_IDENTITY_BYTES: usize = 8 * 1024;
const MAX_DESCRIPTOR_BYTES: usize = 64 * 1024;
const PEER_BATCH: usize = 64;
const MAX_PEERS: usize = 8;
/// Outbound sessions with learned peers, besides the pinned ones.
const LEARNED_TARGET: usize = 8;
const EXCHANGE_INTERVAL: Duration = Duration::from_secs(600);
const MANAGER_TICK: Duration = Duration::from_secs(10);
const SAVE_INTERVAL: Duration = Duration::from_secs(300);
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const RETRY_MIN: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(300);
/// A session's full cycle (checkpoint, addresses, blocks, mempool). Payments
/// do not wait for it: one that enters the mempool is relayed at once.
const CYCLE_EVERY: Duration = Duration::from_secs(5);
/// Between two relay rounds of one session. Each asks the peer for its head
/// and mempool list, and the peer answers every request with one of the two
/// permits it also verifies proofs with: a burst's arrivals share a round.
const RELAY_GAP: Duration = Duration::from_secs(1);
const AUTHORITY_TICK: Duration = Duration::from_secs(10);
/// Partial signatures one session remembers having pushed.
const MAX_PUSHED_PARTIALS: usize = 64;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Options that may come without a value, meaning `yes`.
const SWITCHES: &[&str] = &["--pool"];

#[derive(Default)]
struct Options(BTreeMap<String, Vec<String>>);
impl Options {
    fn parse(args: &[String], allowed: &[&str]) -> Result<Self, String> {
        let mut result = Self::default();
        let mut args = args.iter().peekable();
        while let Some(item) = args.next() {
            let (name, value) = match item.split_once('=') {
                Some((name, value)) => (name, value),
                // A switch alone means yes: `--pool` as `--pool yes`.
                None if SWITCHES.contains(&item.as_str())
                    && args.peek().is_none_or(|next| next.starts_with("--")) =>
                {
                    (item.as_str(), "yes")
                }
                None => (
                    item.as_str(),
                    args.next()
                        .ok_or_else(|| format!("missing value for {item}"))?
                        .as_str(),
                ),
            };
            if !allowed.contains(&name) || value.is_empty() || value.starts_with("--") {
                return Err(format!("invalid option {name}"));
            }
            let values = result.0.entry(name.to_owned()).or_default();
            if !["--peer", "--share-to"].contains(&name) && !values.is_empty() {
                return Err(format!("duplicate option {name}"));
            }
            values.push(value.to_owned());
        }
        if result.peers().len() > MAX_PEERS {
            return Err("at most eight --peer descriptors are allowed".into());
        }
        Ok(result)
    }
    fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(|v| v.first()).map(String::as_str)
    }
    fn required(&self, name: &str) -> Result<&str, String> {
        self.get(name).ok_or_else(|| format!("missing {name}"))
    }
    fn peers(&self) -> &[String] {
        self.0.get("--peer").map(Vec::as_slice).unwrap_or(&[])
    }
    /// `--share-to ADDRESS[:WEIGHT]`, repeated or comma-separated: who the
    /// node's Stratum pays every block to, and in what proportion (weight 1
    /// when left out).
    fn shares(&self) -> Result<Vec<(String, u64)>, String> {
        let mut shares = vec![];
        for value in self.0.get("--share-to").map(Vec::as_slice).unwrap_or(&[]) {
            for item in value.split(',').map(str::trim).filter(|item| !item.is_empty()) {
                let (address, weight) = match item.rsplit_once(':') {
                    Some((address, weight)) => (
                        address,
                        weight
                            .parse::<u64>()
                            .map_err(|_| format!("--share-to {item}: the weight is a whole number"))?,
                    ),
                    None => (item, 1),
                };
                shares.push((address.trim().to_string(), weight));
            }
        }
        Ok(shares)
    }
    /// `--pool` and its `--pool-*` options (`stark_pool`): None without
    /// `--pool`. `stratum` is the `--stratum` bind, what `/pool/stats` shows
    /// when there is no `--pool-stratum`.
    fn pool(&self, stratum: Option<&str>) -> Result<Option<PoolConfig>, String> {
        let on = match self.get("--pool") {
            None | Some("no") => false,
            Some("yes") => true,
            Some(_) => return Err("--pool is yes or no (or alone)".into()),
        };
        const FLAGS: [&str; 6] = [
            "--pool-fee",
            "--pool-fee-to",
            "--pool-min-payout",
            "--pool-max-outputs",
            "--pool-window",
            "--pool-stratum",
        ];
        if !on {
            return match FLAGS.iter().find(|flag| self.get(flag).is_some()) {
                Some(flag) => Err(format!("{flag} sets up a pool: add --pool")),
                None => Ok(None),
            };
        }
        let mut config = PoolConfig::default();
        if let Some(value) = self.get("--pool-fee") {
            config.fee_basis_points = stark_pool::parse_fee(value)?;
        }
        config.fee_to = self.get("--pool-fee-to").map(|v| v.trim().to_string());
        if let Some(value) = self.get("--pool-min-payout") {
            config.min_payout = stark_pool::parse_coins(value)?;
        }
        if let Some(value) = self.get("--pool-max-outputs") {
            config.max_outputs = value
                .parse()
                .map_err(|_| format!("--pool-max-outputs {value}: a whole number of outputs"))?;
        }
        if let Some(value) = self.get("--pool-window") {
            config.window = value
                .parse()
                .map_err(|_| format!("--pool-window {value}: a whole number of network difficulties"))?;
        }
        config.stratum = self
            .get("--pool-stratum")
            .or(stratum)
            .unwrap_or_default()
            .to_string();
        config.check()?;
        Ok(Some(config))
    }
    fn network(&self) -> Result<Option<Profile>, String> {
        self.get("--network").map(Profile::named).transpose()
    }
    /// On by default on the public chains, where nobody has to open a port:
    /// relays carry what hole punching cannot. Regtest stays direct.
    fn relay(&self, profile: Profile) -> Result<bool, String> {
        match self.get("--relay") {
            None => Ok(profile.is_public()),
            Some("none") => Ok(false),
            Some("N0") => Ok(true),
            _ => Err("--relay must be none or N0".into()),
        }
    }
    /// Tor mode (`docs/MODO-TOR.md`): the SOCKS port of a local `tor.exe`.
    fn tor(&self) -> Result<Option<std::net::SocketAddr>, String> {
        let Some(text) = self.get("--tor") else {
            return Ok(None);
        };
        let proxy: std::net::SocketAddr = text
            .parse()
            .map_err(|_| format!("--tor is the host:port of Tor's SOCKS port, not {text}"))?;
        if !proxy.ip().is_loopback() {
            return Err("--tor must be a loopback SOCKS port (a local tor.exe)".into());
        }
        Ok(Some(proxy))
    }
    /// `--bind IP:PORT`: the UDP socket of the P2P endpoint, for a seed with a
    /// public IP whose manifest entry lists that port (`direct_addresses`).
    fn bind(&self) -> Result<Option<std::net::SocketAddr>, String> {
        self.get("--bind")
            .map(|text| {
                text.parse()
                    .map_err(|_| format!("--bind must be IP:PORT, not {text}"))
            })
            .transpose()
    }
    /// A seed behind an onion service: the loopback port the service forwards
    /// to, and the `xxxx.onion:port` it publishes. Both or neither.
    fn stream_listen(&self) -> Result<Option<(std::net::SocketAddr, String)>, String> {
        match (self.get("--stream-listen"), self.get("--stream-address")) {
            (None, None) => Ok(None),
            (Some(listen), Some(address)) => {
                let listen: std::net::SocketAddr = listen
                    .parse()
                    .map_err(|_| format!("--stream-listen must be host:port, not {listen}"))?;
                if !listen.ip().is_loopback() {
                    return Err("--stream-listen must be a loopback port (an onion service forwards to it)".into());
                }
                crate::network::stream_transport::dial_addr(address)
                    .map_err(|e| format!("--stream-address: {e}"))?;
                Ok(Some((listen, address.to_string())))
            }
            _ => Err("--stream-listen and --stream-address go together".into()),
        }
    }
    /// `builtin` (the manifest compiled in for a public chain), `none`, or
    /// the path of a manifest file.
    fn seeds(&self, profile: Profile) -> Result<Vec<NodeDescriptor>, String> {
        let manifest = match self.get("--seeds").unwrap_or("builtin") {
            "builtin" => Manifest::builtin(profile)?,
            "none" => None,
            path => Some(Manifest::parse(
                &read_bounded(Path::new(path), MAX_MANIFEST_BYTES)?,
                profile,
            )?),
        };
        manifest.map_or(Ok(Vec::new()), |manifest| manifest.seeds())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityFile {
    schema: String,
    chain_id: String,
    encrypted_seed_hex: String,
}

fn identity_file(
    path: &Path,
    profile: Profile,
    password: &str,
) -> Result<ServerIdentity, String> {
    if password.is_empty() {
        return Err("ZOKA_PQ_PASSWORD cannot be empty".into());
    }
    if path.exists() {
        let identity: IdentityFile =
            serde_json::from_slice(&read_bounded(path, MAX_IDENTITY_BYTES)?).map_err(err)?;
        if identity.schema != IDENTITY_SCHEMA {
            return Err("not a STARK v2 node identity file".into());
        }
        // A seed of the v2 testnet keeps its identity on the v3 one: the same
        // endpoint and ML-DSA key, so the manifest pins the same ids. The
        // chain still travels in every descriptor and handshake.
        let carried = profile.chain_id == crate::economics::QUANTIC_PQ_TESTNET_CHAIN_ID
            && identity.chain_id == crate::economics::QUANTIC_PQ_TESTNET_V2_CHAIN_ID;
        if identity.chain_id != profile.chain_id && !carried {
            return Err(format!(
                "this node identity belongs to {}, not {}",
                identity.chain_id, profile.chain_id
            ));
        }
        let encrypted = hex::decode(identity.encrypted_seed_hex).map_err(err)?;
        // Eight magic bytes, 16-byte salt, 12-byte nonce, 32-byte seed and
        // 16-byte GCM tag. The shared legacy decryptor also supports XOR;
        // reject truncated magic-bearing values before it can take that path.
        if encrypted.len() != 84 || !encrypted.starts_with(b"ZOKAENC1") {
            return Err("node identity requires authenticated encryption".into());
        }
        let plain = Zeroizing::new(
            crate::wallet::storage::decrypt_data(&encrypted, password).map_err(err)?,
        );
        let seed: &[u8; 32] = plain
            .as_slice()
            .try_into()
            .map_err(|_| "node identity seed length")?;
        ServerIdentity::from_seed(seed)
    } else {
        let mut seed = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng.fill_bytes(seed.as_mut());
        let identity = ServerIdentity::from_seed(&seed)?;
        let encrypted =
            crate::wallet::storage::encrypt_data(seed.as_ref(), password).map_err(err)?;
        let file = IdentityFile {
            schema: IDENTITY_SCHEMA.into(),
            chain_id: profile.chain_id.into(),
            encrypted_seed_hex: hex::encode(encrypted),
        };
        write_new(path, &serde_json::to_vec_pretty(&file).map_err(err)?)?;
        Ok(identity)
    }
}

fn identity_chain(path: &Path) -> Result<Profile, String> {
    let file: IdentityFile =
        serde_json::from_slice(&read_bounded(path, MAX_IDENTITY_BYTES)?).map_err(err)?;
    Profile::for_chain(&file.chain_id).ok_or_else(|| "node identity names an unknown chain".into())
}

fn descriptor(path: &Path) -> Result<NodeDescriptor, String> {
    let value: NodeDescriptor =
        serde_json::from_slice(&read_bounded(path, MAX_DESCRIPTOR_BYTES)?).map_err(err)?;
    value.validate()?;
    Ok(value)
}

/// The canonical tip's header: the ledger, a template and the wallets'
/// replay start from it without reading its body.
fn tip(state: &NodeState) -> Result<BlockHeader, String> {
    if state.storage.get_chain_height().map_err(err)? == 0 {
        return Ok(state.profile.genesis_parent().header);
    }
    let hash = state.storage.get_last_block_hash().map_err(err)?;
    state
        .storage
        .get_block_header(&hash)
        .map_err(err)?
        .ok_or_else(|| "canonical STARK tip missing".into())
}

async fn with_state<T: Send + 'static>(
    state: &NodeState,
    action: impl FnOnce(&NodeState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let permit = state.work.clone().acquire_owned().await.map_err(err)?;
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let _gate = state.gate.lock().map_err(|_| "node gate poisoned")?;
        action(&state)
    })
    .await
    .map_err(err)?
}

/// [`with_state`] without the gate, for work that takes it only when it must:
/// admitting a payment verifies its proof outside it (`NodeState::admit`).
async fn with_work<T: Send + 'static>(
    state: &NodeState,
    action: impl FnOnce(&NodeState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let permit = state.work.clone().acquire_owned().await.map_err(err)?;
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        action(&state)
    })
    .await
    .map_err(err)?
}

/// Maximum orphaned blocks walked back when resurrecting transfers after a reorg.
const MAX_RESURRECT_DEPTH: usize = stark::protocol::ledger::ANCHOR_WINDOW;
/// Maximum transfers collected per reorg so proof re-verification stays bounded.
const MAX_RESURRECT_TXS: usize = 64;

/// Caller holds `state.gate`. Collects non-coinbase transfers from the branch
/// abandoned by a reorganization (`previous_hash` back to the fork with `new_tip`)
/// that are not already mined on the new canonical branch. Call
/// [`resurrect_transfers`] only after dropping `state.gate`.
pub(crate) fn collect_orphaned_transfers(
    state: &NodeState,
    previous_hash: &str,
    new_tip: &BlockHeader,
) -> Vec<stark::protocol::transaction::Transaction> {
    if previous_hash == new_tip.hash
        || previous_hash == state.profile.genesis_parent().header.hash
    {
        return Vec::new();
    }
    let mut hash = previous_hash.to_string();
    let mut candidates = Vec::new();
    let mut fork_height = 0u64;
    for _ in 0..MAX_RESURRECT_DEPTH {
        let Ok(Some(block)) = state.storage.get_block(&hash) else {
            break;
        };
        let height = block.header.block_height;
        if height == 0 {
            break;
        }
        let canonical = state
            .storage
            .get_canonical_block_hash_at_height(height)
            .ok()
            .flatten();
        if canonical.as_deref() == Some(block.header.hash.as_str()) {
            fork_height = height;
            break;
        }
        if let Ok(txs) = stark::decode(&block) {
            for tx in txs.into_iter().skip(1) {
                if candidates.len() >= MAX_RESURRECT_TXS {
                    break;
                }
                candidates.push(tx);
            }
        }
        hash = block.header.prev_hash;
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut mined = BTreeSet::new();
    let mut walk_hash = new_tip.hash.clone();
    for _ in 0..MAX_RESURRECT_DEPTH {
        let Ok(Some(block)) = state.storage.get_block(&walk_hash) else {
            break;
        };
        if block.header.block_height <= fork_height {
            break;
        }
        if let Ok(txs) = stark::decode(&block) {
            for tx in txs.into_iter().skip(1) {
                mined.insert(tx.txid());
            }
        }
        walk_hash = block.header.prev_hash;
    }
    candidates.retain(|tx| !mined.contains(&tx.txid()));
    candidates
}

/// Re-admits orphaned transfers collected by [`collect_orphaned_transfers`].
/// Caller must NOT hold `state.gate` (proof verification runs outside it).
pub(crate) fn resurrect_transfers(
    state: &NodeState,
    candidates: Vec<stark::protocol::transaction::Transaction>,
) {
    for tx in candidates {
        let _ = state.admit(tx);
    }
}

/// Caller holds the gate. Returns whether `block` became the canonical tip
/// and any orphaned transfers to re-admit after dropping the gate.
pub(crate) fn import_mined_with_orphans_locked(
    state: &NodeState,
    block: &Block,
) -> Result<(bool, Vec<stark::protocol::transaction::Transaction>), String> {
    let (_, previous) = stark_net::tip_id(state)?;
    match apply_block(&state.storage, state.profile.chain_id, block) {
        Ok(_)
        | Err(ChainError::SideBranchNotHeavier { .. })
        | Err(ChainError::BlockAlreadyKnown(_)) => {}
        Err(error) => return Err(err(error)),
    }
    let (_, current) = stark_net::tip_id(state)?;
    let mut orphaned = Vec::new();
    if previous != current {
        let new_tip = tip(state)?;
        let ledger = stark::branch(&state.storage, state.profile, &new_tip)?;
        state
            .mempool
            .lock()
            .map_err(|_| "mempool poisoned")?
            .revalidate(&ledger);
        orphaned = collect_orphaned_transfers(state, &previous, &new_tip);
    }
    Ok((current == block.header.hash, orphaned))
}

/// Caller holds the gate. Returns whether `block` became the canonical tip.
pub(crate) fn import_mined_locked(state: &NodeState, block: &Block) -> Result<bool, String> {
    import_mined_with_orphans_locked(state, block).map(|(canonical, _)| canonical)
}

pub(crate) async fn mine_once(state: &NodeState, to: Address) -> Result<(Block, bool), String> {
    let permit = state.work.clone().acquire_owned().await.map_err(err)?;
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (parent, transactions) = {
            let _gate = state.gate.lock().map_err(|_| "node gate poisoned")?;
            (
                tip(&state)?,
                state
                    .mempool
                    .lock()
                    .map_err(|_| "mempool poisoned")?
                    .select(),
            )
        };
        // An arriving block may change the canonical tip while this proof is
        // built. Consensus still validates and stores the resulting side branch.
        let block = stark::mine(
            &state.storage,
            state.profile,
            &parent,
            &to,
            transactions,
            super::now_secs(),
        )?;
        let (canonical, orphaned) = {
            let _gate = state.gate.lock().map_err(|_| "node gate poisoned")?;
            import_mined_with_orphans_locked(&state, &block)?
        };
        resurrect_transfers(&state, orphaned);
        Ok((block, canonical))
    })
    .await
    .map_err(err)?
}

async fn connect(peer: &NodeDescriptor, relay: bool) -> Result<Client, String> {
    if relay {
        Client::connect(peer, crate::network::relays::ZokaN0).await
    } else {
        Client::connect(peer, presets::Minimal).await
    }
}

/// `--peer`, or else the chain's seeds, first reachable wins. The client has
/// its own endpoint: these commands serve nothing.
async fn connect_any(options: &Options, profile: Profile) -> Result<Client, String> {
    let relay = options.relay(profile)?;
    let candidates = match options.peers() {
        [] => options.seeds(profile)?,
        [one] => vec![descriptor(Path::new(one))?],
        _ => return Err("this command takes at most one --peer descriptor file".into()),
    };
    if candidates.is_empty() {
        return Err(format!(
            "no --peer given and {} lists no seed yet",
            profile.chain_id
        ));
    }
    same_chain(&candidates, profile)?;
    let mut last = String::new();
    for peer in &candidates {
        match connect(peer, relay).await {
            Ok(client) => return Ok(client),
            Err(reason) => last = reason,
        }
    }
    Err(format!("no peer reachable: {last}"))
}

async fn head(state: &NodeState) -> Result<Head, String> {
    with_state(state, stark_net::head).await
}

/// What one session already did with checkpoints.
#[derive(Default)]
struct CheckpointRelay {
    /// A checkpoint this node refused from this peer: not fetched again.
    refused: Option<u64>,
    /// Partial signatures already pushed to this peer: block and signers.
    pushed: BTreeSet<(u64, String, Vec<u8>)>,
    /// Digest of the peer's partial signatures last taken from it.
    pulled: Option<String>,
    /// The lowest of those partials left aside because it was too far above
    /// this node's tip (`checkpoint_authority::MAX_PARTIAL_LEAD`): taken again
    /// once the tip gets there, though the peer's digest has not changed. A
    /// node that dials the signers while it catches up adds their signatures
    /// up once it has.
    ahead: Option<u64>,
}

/// Bring the newer of the two latest checkpoints to the side that lacks it.
/// Runs before blocks move, so a fresh checkpoint already constrains the pull.
/// A checkpoint this node rejected is not fetched again from this session.
/// Offering, it also pushes the partial signatures of a k-of-n authority it
/// holds above the peer's checkpoint, once each, and takes the peer's
/// whenever their digest changes: they travel from node to node until some
/// node adds up enough of them, and the whole checkpoint then spreads like
/// any other. Taking them too matters when a signer's own links fail (stale
/// addresses after a restart): whoever dials it still carries its signature.
async fn exchange_checkpoint(
    client: &mut Client,
    state: &NodeState,
    offer: bool,
    relay: &mut CheckpointRelay,
) -> Result<Head, String> {
    let remote = client.head().await?;
    let local = with_state(state, |state| state.latest_checkpoint()).await?;
    let local_height = local.as_ref().map(|cp| cp.height);
    if remote.checkpoint > local_height && remote.checkpoint != relay.refused {
        if let Some(checkpoint) = client.checkpoint().await? {
            let height = checkpoint.height;
            let hash = checkpoint.block_hash.clone();
            match with_state(state, move |state| state.accept_checkpoint(&checkpoint)).await {
                Ok(Acceptance::Accepted) => println!(
                    "{}",
                    serde_json::json!({"checkpoint_accepted":height,"hash":hash,"from":client.remote_id().to_string()})
                ),
                Ok(Acceptance::AlreadyKnown | Acceptance::Partial) => {}
                Err(reason) => {
                    relay.refused = Some(height);
                    eprintln!("STARK checkpoint {height} from a peer refused: {reason}");
                }
            }
        }
    } else if offer && local_height > remote.checkpoint {
        let checkpoint = local.expect("a local checkpoint is higher");
        match client.submit_checkpoint(&checkpoint).await {
            Ok(()) => {}
            Err(reason) if rejected(&reason) => eprintln!("STARK checkpoint offer: {reason}"),
            Err(reason) => return Err(reason),
        }
    }
    if offer && state.authority.as_ref().is_some_and(|keys| keys.is_cosigned()) {
        let partials = with_state(state, |state| state.partial_checkpoints()).await?;
        for partial in partials {
            if remote.checkpoint.is_some_and(|height| height >= partial.height) {
                continue;
            }
            let mark = (
                partial.height,
                partial.block_hash.clone(),
                partial.signers().collect::<Vec<_>>(),
            );
            if relay.pushed.contains(&mark) {
                continue;
            }
            match client.submit_checkpoint(&partial).await {
                Ok(()) => {}
                Err(reason) if rejected(&reason) => {
                    eprintln!("STARK partial checkpoint offer: {reason}")
                }
                Err(reason) => return Err(reason),
            }
            if relay.pushed.len() >= MAX_PUSHED_PARTIALS {
                relay.pushed.clear();
            }
            relay.pushed.insert(mark);
        }
        let reached = match relay.ahead {
            Some(height) => {
                let tip = with_state(state, |state| state.storage.get_chain_height().map_err(err)).await?;
                tip.saturating_add(checkpoint_authority::MAX_PARTIAL_LEAD) >= height
            }
            None => false,
        };
        if remote.partials.is_some() && (remote.partials != relay.pulled || reached) {
            match client.partial_checkpoints().await {
                Ok(partials) => relay.ahead = take_partials(client, state, partials).await?,
                Err(reason) if rejected(&reason) => {
                    eprintln!("STARK partial checkpoints from a peer: {reason}")
                }
                Err(reason) => return Err(reason),
            }
            relay.pulled = remote.partials.clone();
        }
    }
    Ok(remote)
}

/// Keep the peer's partial signatures above this node's checkpoint. Each one
/// is verified on its way in; one that completes a block is the checkpoint.
/// Those too far above this node's tip to be kept are left aside without a
/// word: returns the lowest of them, to take again once the tip gets there.
async fn take_partials(
    client: &Client,
    state: &NodeState,
    partials: Vec<SignedCheckpoint>,
) -> Result<Option<u64>, String> {
    let (outcome, ahead) = with_state(state, move |state| {
        let mut floor = state.latest_checkpoint()?.map(|cp| cp.height);
        let ceiling = state
            .storage
            .get_chain_height()
            .map_err(err)?
            .saturating_add(checkpoint_authority::MAX_PARTIAL_LEAD);
        let mut outcome = Vec::new();
        let mut ahead: Option<u64> = None;
        for partial in partials {
            if floor.is_some_and(|height| height >= partial.height) {
                continue;
            }
            if partial.height > ceiling {
                ahead = Some(ahead.map_or(partial.height, |lowest| lowest.min(partial.height)));
                continue;
            }
            let accepted = state.accept_checkpoint(&partial);
            if matches!(accepted, Ok(Acceptance::Accepted)) {
                floor = Some(partial.height);
            }
            outcome.push((partial.height, partial.block_hash, accepted));
        }
        Ok((outcome, ahead))
    })
    .await?;
    for (height, hash, accepted) in outcome {
        match accepted {
            Ok(Acceptance::Accepted) => println!(
                "{}",
                serde_json::json!({"checkpoint_accepted":height,"hash":hash,"from":client.remote_id().to_string()})
            ),
            Ok(Acceptance::AlreadyKnown | Acceptance::Partial) => {}
            Err(reason) => eprintln!("STARK partial checkpoint {height} from a peer refused: {reason}"),
        }
    }
    Ok(ahead)
}

#[derive(Default)]
struct PushCursor {
    last_height: u64,
    last_hash: String,
}

async fn canonical_hash(state: &NodeState, height: u64) -> Result<Option<String>, String> {
    with_state(state, move |state| {
        if height == 0 {
            return Ok(Some(state.profile.genesis_parent().header.hash));
        }
        state
            .storage
            .get_canonical_block_hash_at_height(height)
            .map_err(err)
    })
    .await
}

async fn push_blocks(
    client: &mut Client,
    state: &NodeState,
    cursor: &mut Option<PushCursor>,
    batch: usize,
) -> Result<(), String> {
    let remote = client.head().await?;
    let local = head(state).await?;
    if local.height <= remote.height {
        *cursor = None;
        return Ok(());
    }
    let resume = match cursor.as_ref() {
        Some(saved) => {
            canonical_hash(state, saved.last_height).await?.as_deref() == Some(&saved.last_hash)
        }
        None => false,
    };
    if !resume {
        let mut low = 0;
        let mut high = remote.height.min(local.height) + 1;
        while low + 1 < high {
            let mid = low + (high - low) / 2;
            let theirs = client
                .block_hash(mid)
                .await?
                .ok_or("peer chain changed during locator")?;
            if canonical_hash(state, mid).await?.as_deref() == Some(&theirs) {
                low = mid;
            } else {
                high = mid;
            }
        }
        *cursor = Some(PushCursor {
            last_height: low,
            last_hash: canonical_hash(state, low)
                .await?
                .ok_or("local locator missing")?,
        });
    }
    let cursor = cursor.as_mut().expect("cursor initialized");
    let end = local
        .height
        .min(cursor.last_height.saturating_add(batch as u64));
    for height in cursor.last_height + 1..=end {
        let block = with_state(state, move |state| {
            state
                .storage
                .get_canonical_block_by_height(height)
                .map_err(err)?
                .ok_or_else(|| "local block changed during push".into())
        })
        .await?;
        if block.header.prev_hash != cursor.last_hash {
            return Err("local branch changed during push".into());
        }
        client.submit_block(&block).await?;
        cursor.last_height = height;
        cursor.last_hash = block.header.hash;
    }
    Ok(())
}

/// What one outbound session relayed of the two mempools, by txid.
#[derive(Default)]
struct TxRelay {
    /// Ours that the peer already holds.
    sent: BTreeSet<[u8; 32]>,
    /// The peer's that this node refused: not fetched again while the peer
    /// still offers them.
    refused: BTreeSet<[u8; 32]>,
    /// Ours the peer turned down (a conflicting spend, a full pool) while our
    /// tip was `bounced_at`: not uploaded again, 0.75 MB each, until the tip
    /// moves and the peer's pool has changed.
    bounced: BTreeSet<[u8; 32]>,
    bounced_at: Option<String>,
}

impl TxRelay {
    /// Ours still to upload to the peer, lowest txids first like a miner's
    /// template: `current` (our mempool) less what the peer holds or bounced
    /// at `tip`.
    fn unsent(
        &mut self,
        current: &BTreeSet<[u8; 32]>,
        held: Option<&[[u8; 32]]>,
        tip: &str,
    ) -> Vec<[u8; 32]> {
        note_held(&mut self.sent, current, held);
        if self.bounced_at.as_deref() != Some(tip) {
            self.bounced.clear();
            self.bounced_at = Some(tip.to_owned());
        }
        self.bounced.retain(|id| current.contains(id));
        current
            .iter()
            .filter(|id| !self.sent.contains(*id) && !self.bounced.contains(*id))
            .copied()
            .collect()
    }
}

/// Payments fetched from a peer's mempool per cycle (each one carries a
/// STARK proof, ~0.75 MB since proof v4, verified before it is kept). One
/// full block: a miner behind NAT gets payments only by this pull, and with
/// 4 per 5 s cycle it mined a block with 1 of 11 waiting (load test 13/12).
const MEMPOOL_PULL_BATCH: usize = stark::protocol::ledger::MAX_BLOCK_TRANSACTIONS;
/// Payments uploaded to a peer per round: one full block, so a backlog does
/// not hold the session's blocks and checkpoints for minutes.
const MEMPOOL_PUSH_BATCH: usize = stark::protocol::ledger::MAX_BLOCK_TRANSACTIONS;

/// One full cycle. Returns whether payments were left for another round.
async fn peer_cycle(
    client: &mut Client,
    state: &NodeState,
    cursor: &mut Option<PushCursor>,
    relay: &mut TxRelay,
) -> Result<bool, String> {
    peer_cycle_limited(client, state, cursor, relay, PEER_BATCH).await
}

async fn peer_cycle_limited(
    client: &mut Client,
    state: &NodeState,
    cursor: &mut Option<PushCursor>,
    relay: &mut TxRelay,
    batch: usize,
) -> Result<bool, String> {
    if batch == 0 || batch > PEER_BATCH {
        return Err("peer cycle batch must be 1..64".into());
    }
    client.pull_limited(state, batch).await?;
    push_blocks(client, state, cursor, batch).await?;
    relay_mempool(client, state, relay).await
}

/// The mempool half of a cycle, also run alone when a payment arrives: ours
/// that the peer lacks go up, the peer's that we lack come down. Returns
/// whether some of ours were left for another round.
async fn relay_mempool(
    client: &mut Client,
    state: &NodeState,
    relay: &mut TxRelay,
) -> Result<bool, String> {
    // A partially sent fork has not necessarily become the peer's canonical
    // chain yet. Its mempool cannot validate our anchors until tips agree.
    // Keep this connection/cursor so forks longer than one batch make progress.
    let remote = client.head().await?;
    let local = head(state).await?;
    if remote.hash != local.hash {
        return Ok(false);
    }
    // What the peer already holds is neither uploaded (~0.75 MB each) nor
    // fetched: the same list serves the push and the pull.
    let mut held = if remote.mempool {
        match client.mempool_ids().await {
            Ok(held) => Some(held),
            Err(reason) if rejected(&reason) => None,
            Err(reason) => return Err(reason),
        }
    } else {
        None
    };
    let pushed = push_mempool(client, state, relay, &local.hash, &mut held).await?;
    if let Some(held) = held {
        pull_mempool(client, state, &mut relay.refused, held).await?;
    }
    Ok(pushed.more)
}

/// Payments in the peer's mempool that this node lacks, a few per cycle.
/// Without this a payment travels only from the side that dials: a miner
/// behind NAT dials the seeds and gets a payment only when a seed manages to
/// dial it back (3/11/2026: one waited 11 blocks in every seed's mempool, the
/// seed's pushes of its 2 MB timing out, while the only miner mined empty
/// blocks). Caller checked that both tips agree, so the payment's anchor is
/// judged on the same chain.
async fn pull_mempool(
    client: &mut Client,
    state: &NodeState,
    refused: &mut BTreeSet<[u8; 32]>,
    offered: Vec<[u8; 32]>,
) -> Result<(), String> {
    refused.retain(|id| offered.contains(id));
    let wanted: Vec<_> = {
        let pool = state.mempool.lock().map_err(|_| "mempool poisoned")?;
        offered
            .into_iter()
            .filter(|id| !pool.contains(id) && !refused.contains(id))
            .take(MEMPOOL_PULL_BATCH)
            .collect()
    };
    for id in wanted {
        let tx = match client.get_tx(&id).await {
            Ok(Some(tx)) => tx,
            // Mined or dropped since the list: nothing to fetch.
            Ok(None) => continue,
            Err(reason) if rejected(&reason) => continue,
            Err(reason) => return Err(reason),
        };
        let accepted = with_work(state, move |state| state.admit(tx)).await;
        match accepted {
            Ok(()) => {}
            Err(reason) if reason.contains("already in mempool") => {}
            // Full for now: ask again in a later cycle.
            Err(reason) if reason.contains("mempool full") => break,
            Err(reason) => {
                eprintln!("STARK mempool pull: {reason}");
                refused.insert(id);
            }
        }
    }
    Ok(())
}

/// Keep in `sent` only what is still in our mempool, and count what the peer
/// lists as held as sent: it never needs our upload.
fn note_held(
    sent: &mut BTreeSet<[u8; 32]>,
    current: &BTreeSet<[u8; 32]>,
    held: Option<&[[u8; 32]]>,
) {
    sent.retain(|id| current.contains(id));
    if let Some(held) = held {
        sent.extend(held.iter().filter(|id| current.contains(*id)));
    }
}

/// What one round of [`push_mempool`] did.
struct Pushed {
    /// Some payments were left for another round.
    more: bool,
    /// Payments uploaded, ~0.75 MB each (what the tests check).
    #[cfg_attr(not(test), allow(dead_code))]
    uploaded: usize,
}

/// Our mempool to a peer whose tip agrees with ours (`tip`), except what
/// `held` (the peer's own mempool, when it lists it) already has, at most
/// [`MEMPOOL_PUSH_BATCH`] per round. All of it, not only the next block's:
/// a payment past the first 16 txids reached a peer only when that peer
/// dialed back for it. `held` ends as the peer's latest list.
async fn push_mempool(
    client: &mut Client,
    state: &NodeState,
    relay: &mut TxRelay,
    tip: &str,
    held: &mut Option<Vec<[u8; 32]>>,
) -> Result<Pushed, String> {
    let current: BTreeSet<[u8; 32]> = state
        .mempool
        .lock()
        .map_err(|_| "mempool poisoned")?
        .txids(usize::MAX)
        .into_iter()
        .collect();
    let mut unsent = relay.unsent(&current, held.as_deref(), tip);
    let more = unsent.len() > MEMPOOL_PUSH_BATCH;
    // The sessions to every peer upload from the same link at once (load
    // test 13/12: a home link, ~0.8 MB/s per seed). Each starts at its own
    // place in the list, so what one seed gets first it can pass to the
    // others over its own link, and the list read below skips it here.
    if unsent.len() > 1 {
        let start = rand::random::<usize>() % unsent.len();
        unsent.rotate_left(start);
    }
    let mut uploaded = 0;
    for id in unsent.iter().take(MEMPOOL_PUSH_BATCH) {
        // The peer's list again before each upload: 32 bytes a payment
        // against ~0.75 MB, and the peer answers it without a crypto worker.
        if held.is_some() {
            match client.mempool_ids().await {
                Ok(now) => {
                    let has = now.contains(id);
                    *held = Some(now);
                    if has {
                        relay.sent.insert(*id);
                        continue;
                    }
                }
                Err(reason) if rejected(&reason) => {}
                Err(reason) => return Err(reason),
            }
        }
        // Copied one at a time: a whole mempool is tens of MB per session.
        let transaction = state
            .mempool
            .lock()
            .map_err(|_| "mempool poisoned")?
            .get(id)
            .cloned();
        // Mined or dropped since the list: nothing to send.
        let Some(transaction) = transaction else {
            continue;
        };
        uploaded += 1;
        match client.submit_tx(&transaction).await {
            Ok(_) => {
                relay.sent.insert(*id);
            }
            Err(reason) if reason.contains("already in mempool") => {
                relay.sent.insert(*id);
            }
            Err(reason) if rejected(&reason) => {
                // A valid peer may have mined or filled its pool between
                // HEAD and this submission. Preserve fork progress, and ask
                // again once the tip moves.
                eprintln!("STARK transaction relay: {reason}");
                relay.bounced.insert(*id);
            }
            Err(reason) => return Err(reason),
        }
    }
    Ok(Pushed { more, uploaded })
}

/// What one outbound session did with the address directory.
#[derive(Default)]
struct AddressExchange {
    /// Records pushed; own ones leave this set every `REPUBLISH_EVERY`.
    sent: BTreeSet<[u8; 32]>,
    /// Wanted short addresses asked for in this round. A round ends when
    /// every one was asked, so each is asked again while it is wanted.
    asked: BTreeSet<[u8; 32]>,
    republish: Option<tokio::time::Instant>,
    /// Start of the current minute and the records pushed in it.
    window: Option<(tokio::time::Instant, u32)>,
}

impl AddressExchange {
    /// Count one push, if this minute's budget has room.
    fn push_allowed(&mut self, now: tokio::time::Instant) -> bool {
        let (start, count) = match self.window {
            Some((start, count)) if now.duration_since(start) < Duration::from_secs(60) => {
                (start, count)
            }
            _ => (now, 0),
        };
        let allowed = count < PUSHES_PER_MINUTE;
        self.window = Some((start, count + u32::from(allowed)));
        allowed
    }
}

/// Check the stamp with a crypto permit, outside the gate, and keep the
/// record. Returns whether it was new.
async fn store_record(state: &NodeState, record: AddressRecord) -> Result<bool, String> {
    let permit = state.work.clone().acquire_owned().await.map_err(err)?;
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        state
            .directory
            .store(&state.storage, state.profile.network, &record)
            .map(|(_, new)| new)
            .map_err(err)
    })
    .await
    .map_err(err)?
}

async fn stored_record(
    state: &NodeState,
    digest: [u8; 32],
) -> Result<Option<AddressRecord>, String> {
    let storage = state.storage.clone();
    let short = ShortAddress {
        network: state.profile.network,
        digest,
    };
    tokio::task::spawn_blocking(move || stark_directory::lookup(&storage, &short))
        .await
        .map_err(err)?
        .map(|found| found.map(|(_, record)| record))
        .map_err(err)
}

/// Ask the peer for the short addresses an API caller waits for, then push
/// this node's own records and the ones it stored lately, within budget.
async fn exchange_addresses(
    client: &mut Client,
    state: &NodeState,
    exchange: &mut AddressExchange,
) -> Result<(), String> {
    let network = state.profile.network;
    let wanted = state.directory.wanted();
    exchange.asked.retain(|digest| wanted.contains(digest));
    if wanted.iter().all(|digest| exchange.asked.contains(digest)) {
        exchange.asked.clear();
    }
    let ask: Vec<_> = wanted
        .into_iter()
        .filter(|digest| !exchange.asked.contains(digest))
        .take(LOOKUPS_PER_CYCLE)
        .collect();
    for digest in ask {
        exchange.asked.insert(digest);
        let record = match client.get_address(&digest).await {
            Ok(Some(record)) => record,
            Ok(None) => continue,
            Err(reason) if rejected(&reason) => {
                eprintln!("STARK address lookup: {reason}");
                continue;
            }
            Err(reason) => return Err(reason),
        };
        let from = client.remote_id().fmt_short().to_string();
        let answers = stark_directory::decode_full(&record.address, network)
            .ok()
            .and_then(|full| full.short_address().ok())
            .is_some_and(|short| short.digest == digest);
        if !answers {
            eprintln!("STARK address lookup: {from} answered with another address");
            continue;
        }
        if let Err(reason) = store_record(state, record).await {
            eprintln!("STARK address from {from}: {reason}");
        }
    }

    let storage = state.storage.clone();
    let own = tokio::task::spawn_blocking(move || stark_directory::local(&storage, network))
        .await
        .map_err(err)?
        .map_err(err)?;
    let now = tokio::time::Instant::now();
    if exchange.republish.is_none_or(|at| at <= now) {
        exchange.republish = Some(now + REPUBLISH_EVERY);
        for short in &own {
            exchange.sent.remove(&short.digest);
        }
    }
    let mut pending: Vec<_> = own.iter().map(|short| short.digest).collect();
    pending.extend(state.directory.relayed());
    let current: BTreeSet<_> = pending.iter().copied().collect();
    exchange.sent.retain(|digest| current.contains(digest));
    let mut seen = BTreeSet::new();
    pending.retain(|digest| !exchange.sent.contains(digest) && seen.insert(*digest));
    for digest in pending {
        if !exchange.push_allowed(now) {
            break;
        }
        exchange.sent.insert(digest);
        let Some(record) = stored_record(state, digest).await? else {
            continue;
        };
        match client.submit_address(&record).await {
            Ok(_) => {}
            Err(reason) if rejected(&reason) => eprintln!("STARK address push: {reason}"),
            Err(reason) => return Err(reason),
        }
    }
    Ok(())
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    if *stop.borrow() {
        return;
    }
    let _ = stop.changed().await;
}

/// What every outbound session shares: the node state, its server endpoint
/// (dials come from it, so peers see this node's endpoint id) and the
/// descriptor this node announces, if any.
#[derive(Clone)]
struct Network {
    state: NodeState,
    endpoint: Endpoint,
    own: Option<NodeDescriptor>,
}

/// Whether a request failed because the peer said no, not on the way.
pub(super) fn rejected(reason: &str) -> bool {
    reason.starts_with("STARK peer rejected request:")
}

/// One authenticated outbound session: announce, then sync cycles with a
/// peer exchange every ten minutes. Ends with the peer's first transport
/// failure, or with `Ok` at shutdown.
async fn session(
    net: &Network,
    client: &mut Client,
    stop: &mut watch::Receiver<bool>,
) -> Result<(), String> {
    if let Some(own) = &net.own {
        match client.announce(own).await {
            Err(reason) if !rejected(&reason) => return Err(reason),
            Err(reason) => eprintln!("STARK announce: {reason}"),
            Ok(()) => {}
        }
    }
    let id = client.remote_id();
    let mut cursor = None;
    let mut relay = TxRelay::default();
    let mut checkpoints = CheckpointRelay::default();
    let mut addresses = AddressExchange::default();
    let mut asked = net.state.directory.asked();
    let mut arrivals = net.state.arrivals();
    let mut exchange = tokio::time::Instant::now();
    loop {
        // Addresses go before blocks: a lookup should not wait for a sync.
        let mut more = tokio::select! {
            _ = stopped(stop) => return Ok(()),
            result = async {
                let remote = exchange_checkpoint(client, &net.state, true, &mut checkpoints).await?;
                net.state.peers.book().observe(id, remote.height);
                exchange_addresses(client, &net.state, &mut addresses).await?;
                peer_cycle(client, &net.state, &mut cursor, &mut relay).await
            } => result?,
        };
        if exchange <= tokio::time::Instant::now() {
            exchange = tokio::time::Instant::now() + EXCHANGE_INTERVAL;
            let peers = tokio::select! {
                _ = stopped(stop) => return Ok(()),
                result = client.peers() => result,
            };
            match peers {
                Ok(peers) => {
                    let mut book = net.state.peers.book();
                    for peer in peers {
                        book.learn(peer);
                    }
                }
                Err(reason) if rejected(&reason) => eprintln!("STARK peer exchange: {reason}"),
                Err(reason) => return Err(reason),
            }
        }
        // Until the next cycle, a payment that enters our mempool, and what
        // the last round left, goes to the peer at once. Pulled payments
        // enter it too, so a long list keeps coming down round after round.
        let next = tokio::time::Instant::now() + CYCLE_EVERY;
        let mut last = tokio::time::Instant::now();
        loop {
            if !more {
                tokio::select! {
                    biased;
                    _ = stopped(stop) => return Ok(()),
                    _ = tokio::time::sleep_until(next) => break,
                    Ok(()) = asked.changed() => break,
                    Ok(()) = arrivals.changed() => {}
                }
            } else if tokio::time::Instant::now() >= next {
                // The full cycle relays too: blocks and checkpoints first.
                break;
            }
            tokio::select! {
                _ = stopped(stop) => return Ok(()),
                _ = tokio::time::sleep_until(last + RELAY_GAP) => {}
            }
            last = tokio::time::Instant::now();
            more = tokio::select! {
                _ = stopped(stop) => return Ok(()),
                result = relay_mempool(client, &net.state, &mut relay) => result?,
            };
        }
    }
}

/// A `--peer` or manifest seed: redialed for as long as the node runs, with
/// a delay that doubles up to five minutes while it stays unreachable.
async fn pinned_loop(net: Network, peer: NodeDescriptor, mut stop: watch::Receiver<bool>) {
    let id = peer.endpoint_addr.id;
    let mut wait = RETRY_MIN;
    loop {
        let connected = tokio::select! { _ = stopped(&mut stop) => return, result = Client::connect_from(&net.endpoint, &peer) => result };
        match connected {
            Ok(mut client) => {
                wait = RETRY_MIN;
                net.state.peers.book().connected(id);
                let result = session(&net, &mut client, &mut stop).await;
                net.state.peers.book().disconnected(id);
                client.close().await;
                match result {
                    Ok(()) => return,
                    Err(reason) => eprintln!("STARK peer {}: {reason}; retrying", id.fmt_short()),
                }
            }
            Err(reason) => eprintln!(
                "STARK peer {} connection: {reason}; retrying in {} s",
                id.fmt_short(),
                wait.as_secs()
            ),
        }
        tokio::select! { _ = stopped(&mut stop) => return, _ = tokio::time::sleep(wait) => {} }
        wait = (wait * 2).min(RETRY_MAX);
    }
}

/// A session with a learned peer. Reports whether it authenticated, so the
/// manager can back off unreachable endpoints.
async fn learned(
    net: Network,
    peer: NodeDescriptor,
    mut stop: watch::Receiver<bool>,
) -> (EndpointId, bool) {
    let id = peer.endpoint_addr.id;
    let connected = tokio::select! { _ = stopped(&mut stop) => return (id, true), result = Client::connect_from(&net.endpoint, &peer) => result };
    let Ok(mut client) = connected else {
        return (id, false);
    };
    {
        let mut book = net.state.peers.book();
        book.verified(peer, super::now_secs());
        book.connected(id);
    }
    if let Err(reason) = session(&net, &mut client, &mut stop).await {
        eprintln!("STARK learned peer {}: {reason}", id.fmt_short());
    }
    net.state.peers.book().disconnected(id);
    client.close().await;
    (id, true)
}

/// Dial an announced or shared endpoint once. It joins the book only if it
/// authenticates with its pinned key and serves this chain.
async fn probe(net: Network, peer: NodeDescriptor) {
    let checked = tokio::time::timeout(PROBE_TIMEOUT, async {
        let mut client = Client::connect_from(&net.endpoint, &peer).await?;
        let head = client.head().await;
        client.close().await;
        head
    })
    .await;
    if let Ok(Ok(_)) = checked {
        net.state.peers.book().verified(peer, super::now_secs());
    }
}

fn save_book(state: &NodeState) {
    let snapshot = state.peers.book().snapshot();
    if let Err(reason) = PeerBook::save(snapshot, &state.storage) {
        eprintln!("STARK peer table: {reason}");
    }
}

/// Keeps up to `LEARNED_TARGET` sessions with learned peers, dials one
/// pending endpoint per tick and saves the book every five minutes.
async fn manager_loop(net: Network, mut stop: watch::Receiver<bool>) {
    let mut sessions = JoinSet::new();
    let mut busy = BTreeSet::new();
    let mut probing: Option<tokio::task::JoinHandle<()>> = None;
    let mut saved = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(MANAGER_TICK);
    loop {
        tokio::select! {
            _ = stopped(&mut stop) => break,
            Some(done) = sessions.join_next() => {
                if let Ok((id, connected)) = done {
                    busy.remove(&id);
                    let mut book = net.state.peers.book();
                    if connected {
                        book.ended(id, super::now_secs());
                    } else {
                        book.failed(id, super::now_secs());
                    }
                }
                continue;
            }
            _ = tick.tick() => {}
        }
        let now = super::now_secs();
        while sessions.len() < LEARNED_TARGET {
            let Some(peer) = net.state.peers.book().candidate(now, &busy) else {
                break;
            };
            busy.insert(peer.endpoint_addr.id);
            sessions.spawn(learned(net.clone(), peer, stop.clone()));
        }
        if probing.as_ref().is_none_or(|task| task.is_finished()) {
            let next = net.state.peers.book().next_pending();
            probing = next.map(|peer| tokio::spawn(probe(net.clone(), peer)));
        }
        if saved.elapsed() >= SAVE_INTERVAL {
            save_book(&net.state);
            saved = tokio::time::Instant::now();
        }
    }
    if let Some(task) = probing {
        task.abort();
    }
    while sessions.join_next().await.is_some() {}
    save_book(&net.state);
}

async fn mining_loop(
    state: NodeState,
    address: Address,
    interval: Duration,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        let result = tokio::select! { _ = stopped(&mut stop) => return, result = mine_once(&state, address.clone()) => result };
        match result {
            Ok((block, canonical)) => println!(
                "{}",
                serde_json::json!({"mined":block.header.hash,"height":block.header.block_height,"canonical":canonical})
            ),
            Err(reason) => eprintln!("STARK mining: {reason}"),
        }
        tokio::select! { _ = stopped(&mut stop) => return, _ = tokio::time::sleep(interval) => {} }
    }
}

/// The team's checkpoint keys from `dir` (the files `zoka checkpoint-keygen`
/// creates). Both halves must be the ones compiled for the chain (one of them,
/// for a k-of-n authority, which also gives the signer its place): a node
/// would reject anything else, so a mismatch is an error, not a warning.
fn load_authority(dir: &Path, keys: &AuthorityKeys) -> Result<CheckpointSigner, String> {
    let ed25519 = checkpoint_authority::load_signing_key(&dir.join(AUTHORITY_KEY_FILE))?;
    if !keys.is_cosigned() && ed25519.verifying_key() != keys.ed25519 {
        return Err("the Ed25519 authority key is not the one compiled for this chain".into());
    }
    let seed = load_mldsa_seed(&dir.join(AUTHORITY_MLDSA_KEY_FILE))?;
    let hybrid = HybridSigningKey::from_parts(ed25519.clone(), seed.as_ref()).map_err(err)?;
    // A k-of-n key may come in with a rotation: it loads before its height
    // and signs from there (`CheckpointSigner::sign_all` takes its place in
    // the set of each height).
    let member = keys
        .member(&hybrid.verifying_key())
        .or_else(|| keys.member_anywhere(&hybrid.verifying_key()).then_some(0));
    let Some(member) = member else {
        return Err(if keys.is_cosigned() {
            "these authority keys are not among the ones compiled for this chain".into()
        } else {
            "the ML-DSA authority key is not the one compiled for this chain".into()
        });
    };
    let mut signer = CheckpointSigner::ed25519_only(ed25519);
    signer.hybrid = Some(hybrid);
    signer.cosigner = keys.is_cosigned().then_some(member);
    signer.legacy_v1 = false;
    Ok(signer)
}

/// Before the mainnet's genesis is in the binary, its chain id is already the
/// real one: a checkpoint signed in a rehearsal would be valid on the real
/// mainnet too, and a node keeps a checkpoint higher than its tip as the
/// latest, so one from a rehearsal could stop the real chain at that height.
/// A rehearsal signs with its own keys (`ZOKA_CHECKPOINT_AUTHORITY_FILE`); the
/// keys compiled for the mainnet sign only once its genesis is fixed. Backing
/// up, restoring and encrypting them (the ceremony) still works.
fn refuse_mainnet_keys_before_genesis(profile: Profile, signer: &CheckpointSigner) -> Result<(), String> {
    if !profile.is_pre_genesis_mainnet() {
        return Ok(());
    }
    let ed25519 = hex::encode(signer.ed25519.verifying_key().to_bytes());
    let mldsa = signer
        .hybrid
        .as_ref()
        .map(|hybrid| hex::encode(hybrid.verifying_key().mldsa().to_bytes()))
        .unwrap_or_default();
    if checkpoint_authority::compiled_mainnet_lists(&ed25519, &mldsa) {
        return Err("these are the mainnet's own authority keys and its genesis is not in this binary yet: \
                    a rehearsal signs with rehearsal keys (ZOKA_CHECKPOINT_AUTHORITY_FILE), since its \
                    checkpoints would also be valid on the real mainnet"
            .into());
    }
    Ok(())
}

/// The block to sign now, if any, only while the network confirms the tip
/// (`Peers::confirm_tip`) and the chain holds the latest checkpoint. One that
/// corrects the branch (signed by hand) is not signed over again higher up:
/// signing resumes once the node reorganizes. One key of a k-of-n authority
/// signs every block `COSIGNED_CONFIRMATIONS` below the tip, the heights all
/// of them sign, each only once and only on the branch of the block it signed
/// last (`checkpoint_authority::record_own_cosignature`);
/// a single key signs every `AUTHORITY_SIGN_INTERVAL` blocks,
/// `AUTHORITY_CONFIRMATIONS` below the tip. Hold `gate`.
fn sign_due(
    state: &NodeState,
    signer: &CheckpointSigner,
) -> Result<Option<(SignedCheckpoint, Acceptance)>, String> {
    let tip = state.storage.get_chain_height().map_err(err)?;
    if !state.peers.confirm_tip(tip) {
        return Ok(None);
    }
    let latest = state.latest_checkpoint()?;
    if let Some(latest) = &latest {
        if !state.follows(latest)? {
            return Ok(None);
        }
    }
    let keys = state.checkpoint_keys()?.ok_or("no checkpoint authority")?;
    let keys = &keys;
    let latest_height = latest.as_ref().map(|cp| cp.height);
    let height = if keys.is_cosigned() {
        let own = checkpoint_authority::last_own_cosignature(&state.storage).map_err(err)?;
        checkpoint_authority::aligned_height_to_sign(tip, latest_height.max(own))
    } else {
        checkpoint_authority::next_height_to_sign(tip, latest_height)
    };
    let Some(height) = height else {
        return Ok(None);
    };
    let hash = state
        .storage
        .get_canonical_block_hash_at_height(height)
        .map_err(err)?
        .ok_or("canonical block to sign is missing")?;
    let Some(checkpoint) = signer
        .sign_all(keys, state.profile.chain_id, height, &hash)
        .into_iter()
        .next()
    else {
        // A rotation took this key out (or it comes in higher up): nothing
        // to sign at this height.
        return if keys.is_cosigned() { Ok(None) } else { Err("nothing signed".into()) };
    };
    if keys.is_cosigned() {
        checkpoint_authority::record_own_cosignature(&state.storage, height, &hash).map_err(err)?;
    }
    let acceptance = state.accept_checkpoint(&checkpoint)?;
    Ok(Some((checkpoint, acceptance)))
}

async fn authority_loop(state: NodeState, signer: Arc<CheckpointSigner>, mut stop: watch::Receiver<bool>) {
    loop {
        tokio::select! { _ = stopped(&mut stop) => return, _ = tokio::time::sleep(AUTHORITY_TICK) => {} }
        let signer = signer.clone();
        match with_state(&state, move |state| sign_due(state, &signer)).await {
            Ok(Some((cp, acceptance))) => println!(
                "{}",
                serde_json::json!({"checkpoint_signed":cp.height,"hash":cp.block_hash,
                    "complete":acceptance != Acceptance::Partial})
            ),
            Ok(None) => {}
            Err(reason) => eprintln!("STARK checkpoint signing: {reason}"),
        }
    }
}

/// The explorer's chart of the network: a sample every `HISTORY_EVERY` while
/// the public API is served (the first after one interval, once peers are up).
async fn history_loop(state: NodeState, mut stop: watch::Receiver<bool>) {
    loop {
        tokio::select! { _ = stopped(&mut stop) => return, _ = tokio::time::sleep(stark_api::HISTORY_EVERY) => {} }
        if let Err(reason) = with_state(&state, stark_api::record_network_sample).await {
            eprintln!("STARK network history: {reason}");
        }
    }
}

/// The pool's charts (`serve --pool`): a point at every multiple of
/// [`stark_pool::HISTORY_STEP_SECS`] of the clock, from a timer and not from
/// the shares. It reads two headers under the gate and takes no API worker.
async fn pool_history_loop(state: NodeState, mut stop: watch::Receiver<bool>) {
    loop {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let wait = stark_pool::until_next_sample(now);
        tokio::select! { _ = stopped(&mut stop) => return, _ = tokio::time::sleep(wait) => {} }
        let sampling = state.clone();
        match tokio::task::spawn_blocking(move || stark_api::record_pool_sample(&sampling)).await {
            Ok(Ok(_)) => {}
            Ok(Err(reason)) => eprintln!("STARK pool history: {reason}"),
            Err(reason) => eprintln!("STARK pool history: {reason}"),
        }
    }
}

/// How often the published treasury is read on, once it is up to date.
const TREASURY_EVERY: std::time::Duration = std::time::Duration::from_secs(20);

/// Reads the published treasury on (`--treasury`): page after page while it
/// is behind, then every [`TREASURY_EVERY`]. Each turn holds one API worker.
async fn treasury_loop(state: NodeState, mut stop: watch::Receiver<bool>) {
    loop {
        let Ok(permit) = state.work.clone().acquire_owned().await else {
            return;
        };
        let reading = state.clone();
        let turn = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            stark_treasury::catch_up(&reading)
        })
        .await;
        let caught_up = match turn {
            Ok(Ok(caught_up)) => caught_up,
            Ok(Err(reason)) => {
                eprintln!("STARK treasury: {reason}");
                true
            }
            Err(reason) => {
                eprintln!("STARK treasury: {reason}");
                true
            }
        };
        let wait = if caught_up { TREASURY_EVERY } else { std::time::Duration::from_millis(50) };
        tokio::select! { _ = stopped(&mut stop) => return, _ = tokio::time::sleep(wait) => {} }
    }
}

/// Bodies [`blocks_format_loop`] converts per turn, and about the bytes it
/// reads at most: each turn holds the gate, so a full block or two at a time.
const BLOCKS_PER_TURN: usize = 64;
const BLOCK_BYTES_PER_TURN: usize = 32 * 1024 * 1024;

/// Converts to binary, a few at a time under the gate, the block bodies a
/// node up to 5.4.0 stored as JSON (`storage::BlockFormat`), then lets RocksDB
/// drop the space they took and records that the database is done: later
/// starts skip it. Blocks stored meanwhile are binary already. Each turn
/// holds one API worker.
async fn blocks_format_loop(state: NodeState, mut stop: watch::Receiver<bool>) {
    let mut after: Option<String> = None;
    let (mut read, mut rewritten) = (0u64, 0u64);
    loop {
        let Ok(permit) = state.work.clone().acquire_owned().await else {
            return;
        };
        let turning = state.clone();
        let cursor = after.clone();
        let turn = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _gate = turning.gate.lock().map_err(|_| "node gate poisoned".to_string())?;
            turning
                .storage
                .rewrite_block_bodies(
                    BlockFormat::Binary,
                    cursor.as_deref(),
                    BLOCKS_PER_TURN,
                    BLOCK_BYTES_PER_TURN,
                )
                .map_err(err)
        })
        .await
        .map_err(err)
        .and_then(|turn| turn);
        let turn = match turn {
            Ok(turn) => turn,
            Err(reason) => {
                eprintln!("STARK block storage: {reason}; the rest stays JSON this run");
                return;
            }
        };
        read += turn.read;
        rewritten += turn.rewritten;
        let Some(next) = turn.next else {
            break;
        };
        after = Some(next);
        tokio::select! {
            _ = stopped(&mut stop) => return,
            _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
        }
    }
    let storage = state.storage.clone();
    let done = tokio::task::spawn_blocking(move || {
        storage.set_blocks_binary(true).map_err(err)?;
        storage.compact_block_bodies();
        Ok::<_, String>(())
    })
    .await
    .map_err(err)
    .and_then(|done| done);
    match done {
        Err(reason) => eprintln!("STARK block storage: {reason}"),
        Ok(()) if rewritten > 0 => {
            eprintln!("STARK block storage: {rewritten} of {read} stored blocks converted to binary")
        }
        Ok(()) => {}
    }
}

/// `blocks-format`: every stored block body in one format, with the node
/// stopped (RocksDB lets one process open a database). `json` is what a node
/// up to 5.4.0 reads, before going back to one; `binary` converts at once
/// what a newer node would convert as it runs.
async fn blocks_format(options: Options) -> Result<(), String> {
    let path = PathBuf::from(options.required("--db")?);
    let format = match options.required("--to")? {
        "json" => BlockFormat::Json,
        "binary" => BlockFormat::Binary,
        _ => return Err("--to must be json or binary".into()),
    };
    if !path.is_dir() {
        return Err(format!("no database at {}", path.display()));
    }
    tokio::task::spawn_blocking(move || {
        let (db, profile) = open_db(&path, None)?;
        let (mut read, mut rewritten, mut after) = (0u64, 0u64, None::<String>);
        loop {
            let turn = db
                .rewrite_block_bodies(format, after.as_deref(), BLOCKS_PER_TURN, BLOCK_BYTES_PER_TURN)
                .map_err(err)?;
            read += turn.read;
            rewritten += turn.rewritten;
            match turn.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        db.set_blocks_binary(format == BlockFormat::Binary).map_err(err)?;
        db.compact_block_bodies();
        println!(
            "{}: {rewritten} of {read} stored blocks rewritten as {}",
            profile.chain_id,
            if format == BlockFormat::Json { "JSON" } else { "binary" }
        );
        Ok(())
    })
    .await
    .map_err(err)?
}

/// How often the transaction index reads on, once it reached the tip.
const TX_INDEX_EVERY: std::time::Duration = std::time::Duration::from_secs(20);

/// Indexes transaction ids (`--tx-index`): page after page while it is
/// behind, then every [`TX_INDEX_EVERY`]. Each turn holds one API worker.
async fn tx_index_loop(state: NodeState, mut stop: watch::Receiver<bool>) {
    loop {
        let Ok(permit) = state.work.clone().acquire_owned().await else {
            return;
        };
        let reading = state.clone();
        let turn = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            stark_txindex::catch_up(&reading)
        })
        .await;
        let caught_up = match turn {
            Ok(Ok(caught_up)) => caught_up,
            Ok(Err(reason)) => {
                eprintln!("STARK transaction index: {reason}");
                true
            }
            Err(reason) => {
                eprintln!("STARK transaction index: {reason}");
                true
            }
        };
        let wait = if caught_up { TX_INDEX_EVERY } else { std::time::Duration::from_millis(50) };
        tokio::select! { _ = stopped(&mut stop) => return, _ = tokio::time::sleep(wait) => {} }
    }
}

async fn new_state(path: PathBuf, wanted: Option<Profile>) -> Result<NodeState, String> {
    tokio::task::spawn_blocking(move || NodeState::new(Arc::new(open_db(&path, wanted)?.0)))
        .await
        .map_err(err)?
}

/// Whether a node may serve a mainnet whose genesis this binary does not fix
/// yet, which only a rehearsal does (`docs/MAINNET-GENESIS.md`): a node that
/// served it by mistake would follow whatever block 1 it is offered first.
///
/// Two ways to ask: `--pre-genesis yes`, or `ZOKA_PRE_GENESIS=yes` for a node
/// a wallet starts (ZSilent passes no flag of its own; its node inherits the
/// variable). The variable counts only for such a mainnet and is ignored on
/// every other chain, so one left behind cannot change what a node follows:
/// once the genesis is in the binary it does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreGenesis {
    flag: bool,
    env: bool,
}

impl PreGenesis {
    fn parse(flag: Option<&str>, env: Option<&str>) -> Result<Self, String> {
        let flag = match flag {
            None => false,
            Some("yes") => true,
            Some(_) => return Err("--pre-genesis must be yes".into()),
        };
        Ok(Self { flag, env: env.is_some_and(|value| value.trim() == "yes") })
    }

    fn check(self, profile: Profile) -> Result<(), String> {
        if profile.is_pre_genesis_mainnet() && !(self.flag || self.env) {
            return Err(format!(
                "{} has no genesis in this binary yet: only a rehearsal serves it, with \
                 --pre-genesis yes (or ZOKA_PRE_GENESIS=yes)",
                profile.chain_id
            ));
        }
        if self.flag && !profile.is_pre_genesis_mainnet() {
            return Err("--pre-genesis is only for the mainnet before its genesis is fixed".into());
        }
        Ok(())
    }
}

async fn serve(options: Options) -> Result<(), String> {
    let db = PathBuf::from(options.required("--db")?);
    let identity_path = PathBuf::from(options.required("--identity")?);
    // Without --api, the chain's own port (`Profile::default_api`): known
    // once the database says which chain it is.
    let api_option: Option<std::net::SocketAddr> = options
        .get("--api")
        .map(|text| text.parse().map_err(err))
        .transpose()?;
    if api_option.is_some_and(|bind| !bind.ip().is_loopback()) {
        return Err("--api must bind a loopback address".into());
    }
    // The explorer's read-only API. ZOKA_PQ_PUBLIC_API lets the node a wallet
    // starts (ZSilent) serve it without a flag of its own.
    let public_bind = match options
        .get("--public-api")
        .map(str::to_string)
        .or_else(|| std::env::var("ZOKA_PQ_PUBLIC_API").ok().filter(|v| !v.trim().is_empty()))
    {
        Some(text) => {
            let public: std::net::SocketAddr = text.trim().parse().map_err(|_| {
                format!("--public-api (or ZOKA_PQ_PUBLIC_API) must be host:port, not {text}")
            })?;
            if !public.ip().is_loopback() {
                return Err(
                    "--public-api must bind a loopback address; a tunnel publishes it".into(),
                );
            }
            Some(public)
        }
        None => None,
    };
    let interval: u64 = options
        .get("--interval")
        .unwrap_or("120")
        .parse()
        .map_err(err)?;
    if !(1..=86_400).contains(&interval) {
        return Err("--interval must be 1..86400 seconds".into());
    }
    let network = options.network()?;
    let pre_genesis = PreGenesis::parse(
        options.get("--pre-genesis"),
        std::env::var("ZOKA_PRE_GENESIS").ok().as_deref(),
    )?;
    // Before a database is created for it.
    if let Some(wanted) = network.filter(|p| p.is_pre_genesis_mainnet()) {
        pre_genesis.check(wanted)?;
    }
    let authority_dir = options.get("--authority").map(PathBuf::from);
    let tx_index = match options.get("--tx-index") {
        None | Some("no") => false,
        Some("yes") => true,
        _ => return Err("--tx-index must be yes or no".into()),
    };
    let announce = match options.get("--announce") {
        None | Some("yes") => true,
        Some("no") => false,
        _ => return Err("--announce must be yes or no".into()),
    };
    let peers = options
        .peers()
        .iter()
        .map(|v| descriptor(Path::new(v)))
        .collect::<Result<Vec<_>, _>>()?;
    let password = Zeroizing::new(
        std::env::var("ZOKA_PQ_PASSWORD")
            .map_err(|_| "set ZOKA_PQ_PASSWORD for the encrypted node identity")?,
    );
    let tor = options.tor()?;
    let p2p_bind = options.bind()?;
    if tor.is_some() && p2p_bind.is_some() {
        return Err("--tor runs the node over Tor alone: it binds no UDP port, so no --bind".into());
    }
    let stream_listen = options.stream_listen()?;
    if tor.is_some() && (stream_listen.is_some() || options.get("--relay") == Some("N0")) {
        return Err("--tor runs the node over Tor alone: no --stream-listen and no relays".into());
    }
    let mut state = new_state(db, network).await?;
    let profile = state.profile;
    pre_genesis.check(profile)?;
    let waiting = state.mempool.lock().map_err(|_| "mempool poisoned")?.len();
    if waiting > 0 {
        eprintln!("STARK mempool: {waiting} payment(s) kept from the last run");
    }
    // The treasury wallets the explorer shows and the circulating supply
    // leaves out (`stark_treasury`, D11 of the mainnet sheet).
    if let Some(path) = options.get("--treasury") {
        let bytes = read_bounded(Path::new(path), stark_treasury::MAX_TREASURY_FILE_BYTES as usize)?;
        let text = String::from_utf8(bytes).map_err(|_| "the treasury file is not UTF-8")?;
        let treasury = stark_treasury::Treasury::from_file(&text, profile)?;
        state.treasury = Some(stark_treasury::TreasuryCell::new(treasury));
    }
    let bind = match api_option {
        Some(bind) => bind,
        None => profile.default_api().parse().map_err(err)?,
    };
    if public_bind.is_some_and(|public| public.port() == bind.port()) {
        return Err("--public-api needs a port of its own, not the --api one".into());
    }
    let relay = tor.is_none() && options.relay(profile)?;
    let seeds = options.seeds(profile)?;
    same_chain(&peers, profile)?;
    // Over Tor a node reaches only peers with a stream address (an onion),
    // and it says nothing about itself.
    let (peers, seeds) = if tor.is_some() {
        let (peers, seeds) = (stark_net::over_tor(peers), stark_net::over_tor(seeds));
        if peers.is_empty() && seeds.is_empty() {
            return Err("--tor needs a peer with an onion address: a --peer descriptor or a seed with stream_address".into());
        }
        (peers, seeds)
    } else {
        (peers, seeds)
    };
    let announce = announce && tor.is_none();
    let miner = options
        .get("--mine-to")
        .map(|v| super::stark_cli::full_address(v, "--mine-to", profile))
        .transpose()?;
    let stratum: Option<std::net::SocketAddr> = options
        .get("--stratum")
        .map(|v| v.parse().map_err(err))
        .transpose()?;
    let shares = options.shares()?;
    if !shares.is_empty() {
        if stratum.is_none() {
            return Err("--share-to pays the blocks of this node's Stratum: add --stratum HOST:PORT".into());
        }
        if miner.is_some() {
            return Err("--share-to pays every block to its list, whatever the login: leave out --mine-to".into());
        }
    }
    let pool_config = options.pool(options.get("--stratum"))?;
    if pool_config.is_some() {
        if stratum.is_none() {
            return Err("--pool needs its Stratum: add --stratum HOST:PORT (0.0.0.0:3333 for miners on other machines)".into());
        }
        if !shares.is_empty() {
            return Err("--pool and --share-to are two ways to pay a block: choose one".into());
        }
        if miner.is_some() {
            return Err("--pool pays the address each miner logs in with: leave out --mine-to".into());
        }
    }
    // The pool's account, in this node's database, before the API and the
    // Stratum get their copy of the state.
    let pool = match pool_config {
        Some(config) => Some(stark_pool::Pool::open(state.storage.clone(), profile, config)?),
        None => None,
    };
    state.pool = pool.clone();
    // RandomX chains are mined by XMRig through the Stratum; there --mine-to
    // only pays logins that are not addresses. The built-in CPU miner, which
    // solves one template to the end, is for the regtest PoW.
    let stratum = match (stratum, profile.xmrig_compatible()) {
        (Some(_), false) => {
            return Err(format!(
                "--stratum needs RandomX; {} uses the CPU test PoW (use --network testnet)",
                profile.chain_id
            ))
        }
        (None, true) if miner.is_some() => {
            return Err(format!(
                "{} is mined with XMRig: add --stratum HOST:PORT (--mine-to then pays logins that are not addresses)",
                profile.chain_id
            ))
        }
        (Some(bind), true) => {
            let mut backend = StarkBackend::new(state.clone(), miner.clone())?.with_shares(shares)?;
            if let Some(pool) = &pool {
                backend = backend.with_pool(Arc::clone(pool))?;
            }
            Some((bind, Arc::new(backend)))
        }
        (None, _) => None,
    };
    let signer = match authority_dir {
        Some(dir) => {
            let protect_for_user = match options.get("--authority-protection") {
                None => false,
                Some("windows-user") => true,
                Some(_) => return Err("unknown authority protection mode".into()),
            };
            let keys = state.authority.clone().ok_or_else(|| {
                format!(
                    "{} has no compiled checkpoint authority (a local test network sets {} and {})",
                    profile.chain_id,
                    checkpoint_authority::AUTHORITY_PUBKEY_ENV,
                    checkpoint_authority::AUTHORITY_MLDSA_PUBKEY_ENV
                )
            })?;
            Some(Arc::new(
                tokio::task::spawn_blocking(move || {
                    // Validate the chain's public keys before changing storage.
                    let signer = load_authority(&dir, &keys)?;
                    refuse_mainnet_keys_before_genesis(profile, &signer)?;
                    if protect_for_user {
                        checkpoint_authority::protection::protect(&dir)?;
                        return load_authority(&dir, &keys);
                    }
                    Ok(signer)
                })
                .await
                .map_err(err)??,
            ))
        }
        None => None,
    };
    let identity =
        tokio::task::spawn_blocking(move || identity_file(&identity_path, profile, &password))
            .await
            .map_err(err)??;
    let listener = tokio::net::TcpListener::bind(bind).await.map_err(err)?;
    let actual_bind = listener.local_addr().map_err(err)?;
    let public_listener = match public_bind {
        Some(public) => Some(tokio::net::TcpListener::bind(public).await.map_err(err)?),
        None => None,
    };
    let public_actual = match &public_listener {
        Some(listener) => Some(listener.local_addr().map_err(err)?),
        None => None,
    };
    let stream_listener = match &stream_listen {
        Some((listen, _)) => Some(tokio::net::TcpListener::bind(listen).await.map_err(err)?),
        None => None,
    };
    let mut stream_transport = None;
    let mut server = if let Some(proxy) = tor {
        use crate::network::stream_transport::{SocksDialer, StreamOnly, StreamTransport};
        // A fresh transport identity each run: the seed cannot link this
        // node's sessions to each other. Peers never pin a client's key.
        let mut ephemeral = Zeroizing::new([0u8; 32]);
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, ephemeral.as_mut());
        let identity = ServerIdentity::from_seed(&ephemeral)?;
        let transport = StreamTransport::new(None, Arc::new(SocksDialer { proxy })).map_err(err)?;
        stark_net::serve(state.clone(), identity, StreamOnly(transport)).await?
    } else if let Some((_, address)) = &stream_listen {
        use crate::network::stream_transport::{AlsoStream, NoDialer, StreamTransport};
        // Listen-only onion seeds accept inbound streams; they never dial out
        // over plain TCP, so a peer descriptor cannot aim them at local IPs.
        let transport = StreamTransport::new(Some(address), Arc::new(NoDialer)).map_err(err)?;
        stream_transport = Some(transport.clone());
        if relay {
            stark_net::serve_bound(state.clone(), identity, AlsoStream(crate::network::relays::ZokaN0, transport), p2p_bind).await?
        } else {
            stark_net::serve_bound(state.clone(), identity, AlsoStream(presets::Minimal, transport), p2p_bind)
                .await?
        }
    } else if relay {
        stark_net::serve_bound(state.clone(), identity, crate::network::relays::ZokaN0, p2p_bind).await?
    } else {
        stark_net::serve_bound(state.clone(), identity, presets::Minimal, p2p_bind).await?
    };
    let stream_task = match (stream_transport, stream_listener) {
        (Some(transport), Some(listener)) => Some(transport.listen(listener)),
        _ => None,
    };
    if relay
        && tokio::time::timeout(Duration::from_secs(45), server.endpoint.online())
            .await
            .is_err()
    {
        server.close().await;
        return Err("N0 relay did not become available before the startup deadline".into());
    }
    server.descriptor.endpoint_addr = server.endpoint.addr();
    // Minimal has no discovery/relay. Publish explicit local sockets even when
    // asynchronous endpoint address discovery has not emitted an update yet.
    for mut address in server.endpoint.bound_sockets() {
        if address.ip().is_unspecified() {
            address.set_ip(if address.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            });
        }
        server.descriptor.endpoint_addr = server
            .descriptor
            .endpoint_addr
            .clone()
            .with_ip_addr(address);
    }
    // Like the local sockets: the stream address is stated, not waited for.
    if let Some((_, address)) = &stream_listen {
        let custom = crate::network::stream_transport::dial_addr(address).map_err(err)?;
        server.descriptor.endpoint_addr = server
            .descriptor
            .endpoint_addr
            .clone()
            .with_addrs([iroh::TransportAddr::Custom(custom)]);
    }
    if let Some(path) = options.get("--descriptor-out") {
        if let Err(reason) = serde_json::to_vec_pretty(&server.descriptor)
            .map_err(err)
            .and_then(|bytes| write_new(Path::new(path), &bytes))
        {
            server.close().await;
            return Err(reason);
        }
    }
    // A seed that lists itself does not dial itself; repeated pins collapse.
    let own_id = server.endpoint.id();
    let mut pinned: Vec<NodeDescriptor> = Vec::new();
    for peer in peers.into_iter().chain(seeds) {
        let id = peer.endpoint_addr.id;
        if id != own_id && !pinned.iter().any(|p| p.endpoint_addr.id == id) {
            pinned.push(peer);
        }
    }
    state.peers.book().configure(own_id, relay, &pinned);
    // With relays, address lookup resolves the id: announce nothing else.
    let own = announce.then(|| {
        let mut own = server.descriptor.clone();
        if relay {
            own.endpoint_addr = EndpointAddr::new(own_id);
        }
        own
    });
    let net = Network {
        state: state.clone(),
        endpoint: server.endpoint.clone(),
        own,
    };
    // The descriptor contains public transport and authentication keys only.
    println!(
        "{}",
        serde_json::json!({"chain_id":profile.chain_id,"api":format!("http://{actual_bind}"),
        "pow_algorithm":profile.pow_algorithm(),"xmrig_compatible":profile.xmrig_compatible(),
        "stratum":options.get("--stratum"),"pool":state.pool.is_some(),"relay":relay,"pinned_peers":pinned.len(),
        "public_api":public_actual.map(|addr| format!("http://{addr}")),
        "tor":tor.map(|proxy| proxy.to_string()),
        "stream_address":stream_listen.as_ref().map(|(_, address)| address.clone()),
        "announce":announce,"checkpoint_authority":signer.is_some(),"descriptor":server.descriptor})
    );
    let (shutdown, stop) = watch::channel(false);
    let mut api_stop = stop.clone();
    let api_router = stark_api::router(state.clone());
    let mut api = tokio::spawn(async move {
        axum::serve(listener, api_router)
            .with_graceful_shutdown(async move {
                stopped(&mut api_stop).await;
            })
            .await
            .map_err(err)
    });
    let mut workers = Vec::new();
    if let Some(listener) = public_listener {
        let public_router = stark_api::public_router(state.clone());
        let mut public_stop = stop.clone();
        workers.push(tokio::spawn(async move {
            let served = axum::serve(listener, public_router)
                .with_graceful_shutdown(async move {
                    stopped(&mut public_stop).await;
                })
                .await;
            if let Err(reason) = served {
                eprintln!("STARK public API: {reason}");
            }
        }));
        workers.push(tokio::spawn(history_loop(state.clone(), stop.clone())));
    }
    for peer in pinned {
        workers.push(tokio::spawn(pinned_loop(net.clone(), peer, stop.clone())));
    }
    // Learned peers have IP and relay addresses, which Tor mode cannot reach:
    // over Tor the node keeps to its onion seeds and peers.
    if tor.is_none() {
        workers.push(tokio::spawn(manager_loop(net, stop.clone())));
    }
    if let Some(signer) = signer {
        workers.push(tokio::spawn(authority_loop(state.clone(), signer, stop.clone())));
    }
    if state.treasury.is_some() {
        workers.push(tokio::spawn(treasury_loop(state.clone(), stop.clone())));
    }
    if state.pool.is_some() {
        workers.push(tokio::spawn(pool_history_loop(state.clone(), stop.clone())));
    }
    if tx_index {
        workers.push(tokio::spawn(tx_index_loop(state.clone(), stop.clone())));
    }
    if !state.storage.blocks_binary().map_err(err)? {
        workers.push(tokio::spawn(blocks_format_loop(state.clone(), stop.clone())));
    }
    // The accept loop never ends by itself: it is aborted at shutdown.
    let mut stratum_task = None;
    if let Some((bind, backend)) = stratum {
        super::stratum::mark_configured(bind);
        stratum_task = Some(tokio::spawn(async move {
            if let Err(reason) = super::stratum::serve_backend(bind, backend).await {
                super::stratum::mark_failed(&reason);
                eprintln!("{reason}");
            }
        }));
    } else if let Some(address) = miner {
        workers.push(tokio::spawn(mining_loop(
            state.clone(),
            address,
            Duration::from_secs(interval),
            stop,
        )));
    }
    let mut api_finished = false;
    let result = tokio::select! {
        signal = tokio::signal::ctrl_c() => signal.map_err(err),
        result = &mut api => { api_finished = true; result.map_err(err).and_then(|value| value) },
    };
    let _ = shutdown.send(true);
    if let Some(task) = stratum_task {
        task.abort();
    }
    // The window is written every few seconds; at a clean stop, now.
    if let Some(pool) = &state.pool {
        if let Err(reason) = pool.save() {
            eprintln!("STARK pool: {reason}");
        }
    }
    if let Some(task) = stream_task {
        task.abort();
    }
    server.close().await;
    for worker in workers {
        let _ = worker.await;
    }
    if !api_finished {
        let _ = api.await;
    }
    // Cancelled async tasks may still own a blocking verifier/miner. Wait for
    // those permits before letting this command release its database handle.
    let drained = state
        .work
        .clone()
        .acquire_many_owned(stark_api::MAX_CRYPTO_WORKERS as u32)
        .await
        .map_err(err)?;
    drop(drained);
    result
}

fn same_chain(peers: &[NodeDescriptor], profile: Profile) -> Result<(), String> {
    match peers.iter().find(|peer| peer.chain_id != profile.chain_id) {
        Some(peer) => Err(format!(
            "peer descriptor is for {}, this database is {}",
            peer.chain_id, profile.chain_id
        )),
        None => Ok(()),
    }
}

async fn sync(options: Options) -> Result<(), String> {
    let db = PathBuf::from(options.required("--db")?);
    let maximum: usize = options
        .get("--max-blocks")
        .unwrap_or("8192")
        .parse()
        .map_err(err)?;
    if maximum == 0 || maximum > 1_000_000 {
        return Err("--max-blocks must be 1..1000000".into());
    }
    let state = new_state(db, options.network()?).await?;
    let mut client = connect_any(&options, state.profile).await?;
    let result = tokio::select! {
        signal = tokio::signal::ctrl_c() => signal.map_err(err),
        result = async {
            // A mirror follows the authority too: checkpoint first, then blocks.
            exchange_checkpoint(&mut client, &state, false, &mut CheckpointRelay::default()).await?;
            let mut total = 0;
            loop {
                let imported = client.pull_limited(&state, PEER_BATCH.min(maximum - total)).await?;
                total += imported;
                let local = head(&state).await?;
                println!("{}", serde_json::json!({"imported_blocks":total,"height":local.height,"hash":local.hash}));
                if imported == 0 { return Ok(()); }
                if total >= maximum {
                    let remote = client.head().await?;
                    if remote.hash == local.hash { return Ok(()); }
                    return Err("synchronization batch budget reached; rerun sync to continue".into());
                }
            }
        } => result,
    };
    client.close().await;
    let drained = state
        .work
        .clone()
        .acquire_many_owned(stark_api::MAX_CRYPTO_WORKERS as u32)
        .await
        .map_err(err)?;
    drop(drained);
    result
}

async fn broadcast(options: Options) -> Result<(), String> {
    let profile = match (options.network()?, options.peers()) {
        (Some(profile), _) => profile,
        (None, [one]) => Profile::for_chain(&descriptor(Path::new(one))?.chain_id)
            .ok_or("peer descriptor names an unknown chain")?,
        (None, _) => Profile::REGTEST,
    };
    let path = PathBuf::from(options.required("--tx")?);
    let transaction = tokio::task::spawn_blocking(move || {
        Transaction::decode(&read_bounded(&path, MAX_TRANSACTION_BYTES)?).map_err(err)
    })
    .await
    .map_err(err)??;
    let mut client = connect_any(&options, profile).await?;
    let result = tokio::select! {
        signal = tokio::signal::ctrl_c() => signal.map_err(err),
        result = client.submit_tx(&transaction) => result.map(|id| println!("{}", serde_json::json!({"accepted":true,"txid":hex::encode(id)}))),
    };
    client.close().await;
    result
}

/// Create or open the node identity and print what a manifest pins: the
/// endpoint id and the ML-DSA key id. Nothing secret is printed.
async fn identity(options: Options) -> Result<(), String> {
    let path = PathBuf::from(options.required("--identity")?);
    let profile = match options.network()? {
        Some(profile) => profile,
        None if path.exists() => identity_chain(&path)?,
        None => Profile::REGTEST,
    };
    let password = Zeroizing::new(
        std::env::var("ZOKA_PQ_PASSWORD")
            .map_err(|_| "set ZOKA_PQ_PASSWORD for the encrypted node identity")?,
    );
    let identity = tokio::task::spawn_blocking(move || identity_file(&path, profile, &password))
        .await
        .map_err(err)??;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "chain_id": profile.chain_id,
            "seed_entry": {
                "label": "seed1",
                "operator": "zoka-core",
                "endpoint_id": identity.endpoint_id().to_string(),
                "ml_dsa_key_id": identity.key_id(),
                "status": "active"
            }
        }))
        .map_err(err)?
    );
    Ok(())
}

/// The keys `checkpoint-sign` signs with. The mainnet's checkpoints sign its
/// block 1: the binary has it once it is launched; a rehearsal before that
/// passes its own with `--genesis`, which nothing else takes.
fn genesis_to_sign(
    profile: Profile,
    keys: AuthorityKeys,
    genesis: Option<&str>,
) -> Result<AuthorityKeys, String> {
    let keys = match genesis {
        None => keys,
        Some(_) if !profile.is_pre_genesis_mainnet() => {
            return Err("--genesis is only for a rehearsal of the mainnet before its genesis is fixed".into())
        }
        Some(genesis) => keys
            .on_genesis(genesis)
            .ok_or("--genesis must be the 64-hex hash of the rehearsal's block 1")?,
    };
    keys.signed_genesis(profile.chain_id)
        .map_err(|e| format!("{e}: a rehearsal passes its block 1 with --genesis"))?;
    Ok(keys)
}

/// Sign a checkpoint by hand, to move the network onto the right branch
/// (docs/CHECKPOINTS-AUTORITATIVOS.md, "Corregir a mano"). Only with the
/// compiled authority's keys; the result is verified before it is printed.
/// Deliver it with `POST /checkpoint` to a node, which relays it. With a
/// k-of-n authority this is one key's signature: each holder signs the same
/// height and hash and posts theirs, and the node adds them up.
async fn checkpoint_sign(options: Options) -> Result<(), String> {
    let profile = options.network()?.unwrap_or(Profile::REGTEST);
    let dir = PathBuf::from(options.required("--authority")?);
    let height: u64 = options.required("--height")?.parse().map_err(err)?;
    let hash = options.required("--hash")?.trim().to_ascii_lowercase();
    let keys = checkpoint_authority::authority_keys_for_chain(profile.chain_id)
        .ok_or_else(|| format!("{} has no compiled checkpoint authority", profile.chain_id))?;
    let keys = genesis_to_sign(profile, keys, options.get("--genesis"))?;
    let checkpoint = tokio::task::spawn_blocking(move || {
        let signer = load_authority(&dir, &keys)?;
        refuse_mainnet_keys_before_genesis(profile, &signer)?;
        let checkpoint = signer
            .sign_all(&keys, profile.chain_id, height, &hash)
            .into_iter()
            .next()
            .ok_or("nothing signed")?;
        let verified = if keys.is_cosigned() {
            checkpoint.verify_cosignatures(&keys).map(drop)
        } else {
            checkpoint.verify(&keys)
        };
        verified.map_err(|e| format!("refusing to emit an invalid checkpoint: {e}"))?;
        Ok::<_, String>(checkpoint)
    })
    .await
    .map_err(err)??;
    let json = serde_json::to_vec(&checkpoint).map_err(err)?;
    if let Some(path) = options.get("--out") {
        write_new(Path::new(path), &json)?;
    }
    println!("{}", String::from_utf8(json).map_err(err)?);
    Ok(())
}

/// The public halves of the team's keys in `dir`, to check that encrypting
/// them changed nothing. `password` opens encrypted files.
fn authority_public_keys(dir: &Path, password: Option<&str>) -> Result<(String, String), String> {
    let seed = checkpoint_authority::read_key_seed_with(
        &dir.join(AUTHORITY_KEY_FILE),
        checkpoint_authority::SEALED_ED25519,
        "checkpoint authority key",
        password,
    )?;
    let ed25519 = ed25519_dalek::SigningKey::from_bytes(&seed);
    let mldsa = checkpoint_authority::read_key_seed_with(
        &dir.join(AUTHORITY_MLDSA_KEY_FILE),
        checkpoint_authority::SEALED_MLDSA,
        "ML-DSA key",
        password,
    )?;
    let hybrid = HybridSigningKey::from_parts(ed25519.clone(), mldsa.as_ref()).map_err(err)?;
    Ok((
        hex::encode(ed25519.verifying_key().to_bytes()),
        hex::encode(hybrid.verifying_key().mldsa().to_bytes()),
    ))
}

/// Encrypts the two key files of `dir` in place. Nothing is deleted: each
/// plain file stays next to its encrypted one under another name
/// (`checkpoint_authority::seal_key_file`), for whoever runs this to remove
/// once the node has signed with the new files.
fn encrypt_authority_keys(dir: &Path, password: &str) -> Result<serde_json::Value, String> {
    let files = [
        (
            dir.join(AUTHORITY_KEY_FILE),
            checkpoint_authority::SEALED_ED25519,
            "checkpoint authority key",
        ),
        (
            dir.join(AUTHORITY_MLDSA_KEY_FILE),
            checkpoint_authority::SEALED_MLDSA,
            "ML-DSA key",
        ),
    ];
    // Both halves have to be there, in hex and readable, before either changes.
    for (path, _, _) in &files {
        if checkpoint_authority::key_file_is_sealed(path)? {
            return Err(format!(
                "{} is already encrypted; nothing was changed",
                path.display()
            ));
        }
    }
    let before = authority_public_keys(dir, None)?;
    let mut backups: Vec<String> = Vec::new();
    for (path, kind, what) in &files {
        match checkpoint_authority::seal_key_file(path, kind, what, password) {
            Ok(backup) => backups.push(backup.display().to_string()),
            Err(error) => {
                return Err(match backups.first() {
                    None => error,
                    Some(first) => format!(
                        "{error}; the Ed25519 key is already encrypted and its plain copy is {first}"
                    ),
                })
            }
        }
    }
    if authority_public_keys(dir, Some(password))? != before {
        return Err(
            "the encrypted keys do not read back as the original ones; the plain copies are next to them"
                .into(),
        );
    }
    Ok(serde_json::json!({
        "encrypted": files.iter().map(|(path, _, _)| path.display().to_string()).collect::<Vec<_>>(),
        "plain_backups": backups,
        "ed25519_public_key": before.0,
        "password_variable": checkpoint_authority::AUTHORITY_PASSWORD_ENV,
        "note": "The node now needs ZOKA_AUTHORITY_PASSWORD to sign. Start it, see it sign a checkpoint, and only then delete the plain backups yourself; replace any other copy of the plain keys with the encrypted files.",
    }))
}

/// `authority-keygen`: one new checkpoint authority key, both halves, in a
/// folder of its own (the one `serve --authority` will read), for the key
/// ceremony of a chain (`docs/MAINNET-GENESIS.md`). It never overwrites a key
/// and prints only the public halves, as the entry of the chain's authority
/// file (`crates/zoka-light/authority/quantic-mainnet.json`).
async fn authority_keygen(options: Options) -> Result<(), String> {
    let dir = PathBuf::from(options.required("--authority")?);
    let label = options.required("--label")?.to_string();
    let profile = options
        .network()?
        .ok_or("authority-keygen needs --network (the chain the key is for)")?;
    let entry = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, String> {
        let ed25519_path = dir.join(AUTHORITY_KEY_FILE);
        let mldsa_path = dir.join(AUTHORITY_MLDSA_KEY_FILE);
        if ed25519_path.exists() || mldsa_path.exists() {
            return Err(format!("{} already holds an authority key", dir.display()));
        }
        let ed25519 = checkpoint_authority::generate_signing_key(&ed25519_path)?;
        let mldsa65 = crate::hybrid_signature::generate_mldsa_seed(&mldsa_path)?;
        // Read back what was written: the files are the key, not the output.
        if authority_public_keys(&dir, None)? != (ed25519.clone(), mldsa65.clone()) {
            return Err("the key files do not read back as the keys just made".into());
        }
        Ok(serde_json::json!({
            "chain_id": profile.chain_id,
            "folder": dir.display().to_string(),
            "entry": {"label": label, "ed25519": ed25519, "mldsa65": mldsa65},
            "next": "Encrypt the folder (authority-encrypt) and copy its two encrypted files offline, with the password kept apart. authority-backup accepts the key once it is in a release's authority file. Only the entry goes into the chain's authority file."
        }))
    })
    .await
    .map_err(err)??;
    println!("{}", serde_json::to_string_pretty(&entry).map_err(err)?);
    Ok(())
}

async fn authority_encrypt(options: Options) -> Result<(), String> {
    let dir = PathBuf::from(options.required("--authority")?);
    let variable = checkpoint_authority::AUTHORITY_PASSWORD_ENV;
    let password = Zeroizing::new(std::env::var(variable).map_err(|_| {
        format!("set {variable} to the password that will protect the authority keys")
    })?);
    let report = tokio::task::spawn_blocking(move || encrypt_authority_keys(&dir, &password))
        .await
        .map_err(err)??;
    println!("{report}");
    Ok(())
}

/// `authority-backup` writes the team's two seeds to one portable file,
/// encrypted with `ZOKA_AUTHORITY_BACKUP_PASSWORD`; `authority-restore` puts
/// them back, under the current Windows user's protection. ZSilent runs both
/// inside its encrypted wallet backup, so the authority PC is recovered with
/// the same file and password as its wallet.
async fn authority_backup(options: Options, restore: bool) -> Result<(), String> {
    use checkpoint_authority::protection;
    let dir = PathBuf::from(options.required("--authority")?);
    let path = PathBuf::from(options.required(if restore { "--file" } else { "--out" })?);
    let password = Zeroizing::new(
        std::env::var(protection::BACKUP_PASSWORD_ENV)
            .map_err(|_| "authority backup password is required")?,
    );
    let profile = options
        .network()?
        .ok_or("authority backup requires --network")?;
    let check_only = match options.get("--check-only") {
        None | Some("no") => false,
        Some("yes") => true,
        _ => return Err("--check-only must be yes or no".into()),
    };
    let keys = checkpoint_authority::authority_keys_for_chain(profile.chain_id)
        .ok_or("this chain has no checkpoint authority")?;
    tokio::task::spawn_blocking(move || {
        if restore {
            restore_authority(&dir, &path, &password, &keys, check_only)
        } else {
            backup_authority(&dir, &path, &password, &keys)
        }
    })
    .await
    .map_err(err)??;
    let action = if restore { "restore" } else { "backup" };
    println!("{}", serde_json::json!({"ok": true, "action": action}));
    Ok(())
}

/// Only the compiled authority is backed up: a file that would not sign
/// anything the network accepts is refused before it is written.
fn backup_authority(dir: &Path, out: &Path, password: &str, keys: &AuthorityKeys) -> Result<(), String> {
    load_authority(dir, keys)?;
    checkpoint_authority::protection::export_backup(dir, out, password)
}

/// The backup's seeds have to be the compiled authority's (one of its keys,
/// for a k-of-n authority), and the keys already in `dir`, if any, the same
/// ones. `check_only` stops there.
fn restore_authority(
    dir: &Path,
    file: &Path,
    password: &str,
    keys: &AuthorityKeys,
    check_only: bool,
) -> Result<(), String> {
    use checkpoint_authority::protection;
    let bytes = read_bounded(file, 4096)?;
    let seeds = protection::decode_backup(&bytes, password)?;
    let ed = ed25519_dalek::SigningKey::from_bytes(seeds[..32].try_into().map_err(err)?);
    let hybrid = HybridSigningKey::from_parts(ed, &seeds[32..]).map_err(err)?;
    if !keys.member_anywhere(&hybrid.verifying_key()) {
        return Err("authority backup is for a different chain; nothing was changed".into());
    }
    protection::validate_restore(dir, &seeds)?;
    if !check_only {
        protection::restore_backup(dir, &seeds)?;
        load_authority(dir, keys)?;
    }
    Ok(())
}

pub async fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().map(String::as_str).unwrap_or("help");
    let rest = args.get(1..).unwrap_or(&[]);
    match command {
        "authority-backup" => {
            let options = Options::parse(rest, &["--authority", "--network", "--out"])?;
            authority_backup(options, false).await
        }
        "authority-restore" => {
            let allowed = ["--authority", "--network", "--file", "--check-only"];
            authority_backup(Options::parse(rest, &allowed)?, true).await
        }
        "authority-encrypt" => {
            authority_encrypt(Options::parse(rest, &["--authority"])?).await
        }
        "authority-keygen" => {
            authority_keygen(Options::parse(rest, &["--authority", "--network", "--label"])?).await
        }
        "serve" => {
            serve(Options::parse(
                rest,
                &[
                    "--db",
                    "--identity",
                    "--api",
                    "--descriptor-out",
                    "--peer",
                    "--mine-to",
                    "--interval",
                    "--relay",
                    "--network",
                    "--stratum",
                    "--seeds",
                    "--announce",
                    "--authority",
                    "--authority-protection",
                    "--public-api",
                    "--tor",
                    "--stream-listen",
                    "--stream-address",
                    "--bind",
                    "--pre-genesis",
                    "--share-to",
                    "--treasury",
                    "--tx-index",
                    "--pool",
                    "--pool-fee",
                    "--pool-fee-to",
                    "--pool-min-payout",
                    "--pool-max-outputs",
                    "--pool-window",
                    "--pool-stratum",
                ],
            )?)
            .await
        }
        "checkpoint-sign" => {
            checkpoint_sign(Options::parse(
                rest,
                &["--authority", "--network", "--height", "--hash", "--out", "--genesis"],
            )?)
            .await
        }
        "sync" => {
            sync(Options::parse(
                rest,
                &[
                    "--db",
                    "--peer",
                    "--relay",
                    "--max-blocks",
                    "--network",
                    "--seeds",
                ],
            )?)
            .await
        }
        "broadcast" => {
            broadcast(Options::parse(
                rest,
                &["--peer", "--tx", "--relay", "--network", "--seeds"],
            )?)
            .await
        }
        "identity" => identity(Options::parse(rest, &["--identity", "--network"])?).await,
        "blocks-format" => blocks_format(Options::parse(rest, &["--db", "--to"])?).await,
        "help" | "--help" | "-h" => {
            println!("Zoka Quantic node (STARK). --network regtest (default for a new --db: CPU test PoW),\n\
testnet (zoka-quantic-testnet-v3: RandomX, ASERT) or mainnet (zoka-quantic-mainnet: RandomX,\n\
ASERT from block 2; until its genesis is in the binary only a rehearsal serves it, with\n\
--pre-genesis yes, or ZOKA_PRE_GENESIS=yes for a node a wallet starts). An existing --db\n\
keeps its chain.\n\
  serve --db DIR --identity FILE [--network NAME] [--api 127.0.0.1:9140 (mainnet: 9240)]\n\
        [--descriptor-out FILE]\n\
        [--peer DESCRIPTOR ...] [--seeds builtin|none|MANIFEST] [--relay N0|none]\n\
        [--announce yes|no] [--authority DIR] [--mine-to ADDRESS] [--interval 120]\n\
        [--stratum 127.0.0.1:3333]   (testnet: XMRig logs in with its wallet's address, full or a\n\
        short one the node knows; --mine-to pays logins that are not addresses. Regtest:\n\
        built-in miner.)\n\
        [--share-to ADDRESS:WEIGHT ...]   (with --stratum: every block found through it pays\n\
        these addresses, full or short, split by weight, whatever the login; up to 64,\n\
        repeated or comma-separated. Before the coinbase upgrade, the first one takes it all.)\n\
        [--pool [--pool-fee 0] [--pool-fee-to ADDRESS] [--pool-min-payout 0.1] [--pool-max-outputs 16]\n\
        [--pool-window 2] [--pool-stratum HOST:PORT]]   (with --stratum: a pool without custody.\n\
        Each miner logs in with its address, full or short, and a worker name as password or\n\
        rig id; every block pays the miners in its own coinbase, by their shares (PPLNS with a\n\
        credit account kept in the database), up to --pool-max-outputs outputs, the fee (a\n\
        percentage, at most 10) one of them. GET /pool/stats, /pool/blocks, /pool/miner/ADDRESS\n\
        on the API and the public API. docs/POOL-OPERATOR.md)\n\
        [--tor 127.0.0.1:9050]   (Tor mode: only through a local tor.exe's SOCKS port, to\n\
        peers with an onion address; no UDP, no relays, a new transport id each run)\n\
        [--stream-listen 127.0.0.1:PORT --stream-address XXXX.onion:PORT]   (a seed behind an\n\
        onion service: also listen there for Tor-mode nodes)\n\
        [--bind 0.0.0.0:PORT]   (a fixed UDP port, for a seed with a public IP whose\n\
        manifest entry lists it in direct_addresses: reached without lookup or relays)\n\
        [--public-api 127.0.0.1:9181]   (an explorer's public API on its own loopback port,\n\
        for a tunnel to publish: reads, plus POST /transactions and /address for wallets;\n\
        any origin, its own rates; also ZOKA_PQ_PUBLIC_API)\n\
        [--treasury FILE]   (the treasury wallets the team publishes with their full view\n\
        keys: GET /treasury shows them, and /supply/circulating leaves out what they hold)\n\
        [--tx-index yes]   (index transaction ids so GET /transactions/TXID finds a payment\n\
        at any height, not only in the last 720 blocks: for explorers and exchanges)\n\
  sync --db MIRROR_DIR [--peer DESCRIPTOR] [--network NAME] [--max-blocks 8192] [--relay N0|none]\n\
  broadcast --tx FILE [--peer DESCRIPTOR | --network NAME] [--relay N0|none]\n\
  identity --identity FILE [--network NAME]   (prints the endpoint id and ML-DSA key id a\n\
        manifest pins; creates the identity if the file does not exist)\n\
  blocks-format --db DIR --to json|binary   (with the node stopped: every stored block in one\n\
        format. Since 5.4.1 blocks are stored binary and a running node converts older ones;\n\
        json before going back to a node up to 5.4.0)\n\
  checkpoint-sign --authority DIR --network NAME --height H --hash HASH [--out FILE]\n\
        [--genesis HASH] (signs by hand to correct the branch; POST the output to a node's\n\
        /checkpoint; --genesis: a mainnet rehearsal's block 1, only before the genesis is fixed)\n\
  authority-keygen --authority NEW_DIR --network NAME --label TEXT   (a new authority key, both\n\
        halves, for a key ceremony; prints only its public entry for the chain's authority file)\n\
  authority-encrypt --authority DIR   (encrypts the two key files in DIR with the password in\n\
        ZOKA_AUTHORITY_PASSWORD; each plain file stays next to its encrypted one as\n\
        *.plain-backup until you delete it)\n\
--authority DIR makes the node the chain's checkpoint authority: DIR holds the team's\n\
checkpoint-authority.key and checkpoint-authority-mldsa.key, which must be the compiled keys.\n\
Encrypted key files are opened with ZOKA_AUTHORITY_PASSWORD.\n\
ZSilent on Windows uses --authority-protection windows-user to protect them automatically\n\
for the current Windows user, without a wallet password or plaintext backup.\n\
authority-backup --authority DIR --network NAME --out FILE exports portable encrypted recovery.\n\
authority-restore --authority DIR --network NAME --file FILE [--check-only yes] restores it\n\
under the current Windows profile. Both commands use ZOKA_AUTHORITY_BACKUP_PASSWORD.\n\
Short addresses: POST /address publishes a wallet's full address, which the node pushes to its\n\
peers; GET /address/SHORT answers the full one, asking the node's peers when it does not know it.\n\
Set ZOKA_PQ_PASSWORD to create/open the encrypted node identity. Files are never overwritten.\n\
Use a separate mirror database for wallet commands while the node database is open.\n\
Seeds come from the manifest compiled in for the chain (none on regtest); without --peer,\n\
sync and broadcast use them. The node learns more peers from its peers, dials each one and\n\
shares only those that authenticated. Testnet and mainnet use relays by default (Zoka's relay1 and\n\
relay2.zoka.network, and n0's; the node takes the fastest) and n0's address lookup: no open\n\
port needed. --relay none keeps it direct; regtest is direct. Ctrl+C stops the node.");
            Ok(())
        }
        _ => Err(format!("unknown STARK node command {command}; use help")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stark::protocol::wallet::Account;

    const P: Profile = Profile::REGTEST;
    const CHAIN: &str = P.chain_id;

    #[tokio::test]
    async fn a_running_node_converts_the_json_blocks_of_an_older_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chain");
        let state = new_state(path.clone(), None).await.unwrap();
        let alice = Account::from_seed(&[5; 32], 3, 0).unwrap();
        for _ in 0..3 {
            mine_once(&state, alice.address()).await.unwrap();
        }
        let every = |format| {
            state
                .storage
                .rewrite_block_bodies(format, None, 100, usize::MAX)
                .unwrap()
        };
        // As a node up to 5.4.0 left them.
        assert_eq!(every(BlockFormat::Json).rewritten, 3);
        state.storage.set_blocks_binary(false).unwrap();

        let (_running, stop) = watch::channel(false);
        blocks_format_loop(state.clone(), stop).await;
        assert!(state.storage.blocks_binary().unwrap());
        let again = every(BlockFormat::Binary);
        assert_eq!((again.read, again.rewritten), (3, 0));
        drop(state);

        // Back to JSON with the node stopped, for an older one; and binary
        // again at once.
        let args = |to: &str| {
            let args = ["--db", &path.display().to_string(), "--to", to].map(String::from);
            Options::parse(&args, &["--db", "--to"]).unwrap()
        };
        blocks_format(args("json")).await.unwrap();
        let state = new_state(path.clone(), None).await.unwrap();
        assert!(!state.storage.blocks_binary().unwrap());
        let json = state.storage.rewrite_block_bodies(BlockFormat::Json, None, 100, usize::MAX).unwrap();
        assert_eq!((json.read, json.rewritten), (3, 0));
        drop(state);
        blocks_format(args("binary")).await.unwrap();
        let state = new_state(path, None).await.unwrap();
        assert!(state.storage.blocks_binary().unwrap());
        assert!(blocks_format(Options::parse(
            &["--db", "nowhere-at-all", "--to", "json"].map(String::from),
            &["--db", "--to"],
        ).unwrap())
        .await
        .is_err());
    }

    #[test]
    fn identity_is_encrypted_and_never_replaces_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.identity");
        let created = identity_file(&path, P, "temporary test password").unwrap();
        let before = read_bounded(&path, MAX_IDENTITY_BYTES).unwrap();
        let stored: IdentityFile = serde_json::from_slice(&before).unwrap();
        assert_eq!(stored.schema, IDENTITY_SCHEMA);
        assert!(hex::decode(&stored.encrypted_seed_hex)
            .unwrap()
            .starts_with(b"ZOKAENC1"));
        let opened = identity_file(&path, P, "temporary test password").unwrap();
        assert_eq!(created.public_key(), opened.public_key());
        assert!(identity_file(&path, P, "wrong password").is_err());
        let err = identity_file(&path, Profile::TESTNET, "temporary test password")
            .err()
            .unwrap();
        assert!(err.contains("belongs to zoka-quantic-regtest-v3"), "{err}");
        assert_eq!(read_bounded(&path, MAX_IDENTITY_BYTES).unwrap(), before);

        // A seed of the v2 testnet opens its identity on the v3 testnet (the
        // same endpoint and key), and only there.
        let seed = dir.path().join("seed.identity");
        let file = IdentityFile {
            schema: stored.schema.clone(),
            chain_id: crate::economics::QUANTIC_PQ_TESTNET_V2_CHAIN_ID.into(),
            encrypted_seed_hex: stored.encrypted_seed_hex.clone(),
        };
        write_new(&seed, &serde_json::to_vec(&file).unwrap()).unwrap();
        let carried = identity_file(&seed, Profile::TESTNET, "temporary test password").unwrap();
        assert_eq!(carried.public_key(), created.public_key());
        assert!(identity_file(&seed, P, "temporary test password").is_err());

        let wallet = dir.path().join("wallet.json");
        let wallet_bytes = br#"{"schema":"zoka-quantic-stark-wallet-v2","chain_id":"zoka-quantic-regtest-v2","encrypted_seed_hex":"00"}"#;
        write_new(&wallet, wallet_bytes).unwrap();
        assert!(identity_file(&wallet, P, "test").is_err());
        assert_eq!(
            read_bounded(&wallet, MAX_IDENTITY_BYTES).unwrap(),
            wallet_bytes
        );

        let legacy = dir.path().join("legacy.identity");
        write_new(
            &legacy,
            &serde_json::to_vec(&IdentityFile {
                schema: IDENTITY_SCHEMA.into(),
                chain_id: CHAIN.into(),
                encrypted_seed_hex: "00".repeat(32),
            })
            .unwrap(),
        )
        .unwrap();
        assert!(identity_file(&legacy, P, "test")
            .err()
            .unwrap()
            .contains("authenticated encryption"));
        let truncated = dir.path().join("truncated.identity");
        let mut fake_ciphertext = b"ZOKAENC1".to_vec();
        fake_ciphertext.resize(32, 0);
        write_new(
            &truncated,
            &serde_json::to_vec(&IdentityFile {
                schema: IDENTITY_SCHEMA.into(),
                chain_id: CHAIN.into(),
                encrypted_seed_hex: hex::encode(fake_ciphertext),
            })
            .unwrap(),
        )
        .unwrap();
        assert!(identity_file(&truncated, P, "any password")
            .err()
            .unwrap()
            .contains("authenticated encryption"));
    }

    #[test]
    fn options_reject_ambiguity_and_excess_peers() {
        let args = |values: &[&str]| values.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(Options::parse(&args(&["--db", "a", "--db", "b"]), &["--db"]).is_err());
        assert!(Options::parse(&args(&["--db", "--peer"]), &["--db"]).is_err());
        assert!(Options::parse(&args(&["--unknown=1"]), &["--db"]).is_err());
        assert!(Options::parse(&args(&["--relay=N0"]), &["--relay"])
            .unwrap()
            .relay(P)
            .unwrap());
        let none = Options::parse(&args(&["--relay", "none"]), &["--relay"]).unwrap();
        assert!(!none.relay(Profile::TESTNET).unwrap());
        assert!(Options::default().relay(Profile::TESTNET).unwrap());
        assert!(Options::default().relay(Profile::MAINNET).unwrap());
        assert!(!Options::default().relay(P).unwrap());
        assert!(Options::default().seeds(P).unwrap().is_empty());
        let none = Options::parse(&args(&["--seeds", "none"]), &["--seeds"]).unwrap();
        assert!(none.seeds(Profile::TESTNET).unwrap().is_empty());
        let peers: Vec<_> = (0..9)
            .flat_map(|_| ["--peer".to_string(), "peer.json".to_string()])
            .collect();
        assert!(Options::parse(&peers, &["--peer"]).is_err());
    }

    /// Before its genesis is fixed, a node serves the mainnet only for a
    /// rehearsal, and says so before it creates a database for it.
    #[tokio::test]
    async fn a_pre_genesis_mainnet_is_served_only_for_a_rehearsal() {
        if Profile::MAINNET.genesis.is_some() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("mainnet-db");
        let args = |extra: &[&str]| {
            let mut all = vec![
                "--db".to_string(),
                db.display().to_string(),
                "--identity".to_string(),
                dir.path().join("identity.json").display().to_string(),
                "--network".to_string(),
                "mainnet".to_string(),
            ];
            all.extend(extra.iter().map(|s| s.to_string()));
            all
        };
        let allowed = ["--db", "--identity", "--network", "--pre-genesis"];
        let refused = serve(Options::parse(&args(&[]), &allowed).unwrap()).await.err().unwrap();
        assert!(refused.contains("--pre-genesis yes"), "{refused}");
        assert!(!db.exists(), "no database is made for a refused chain");
        let refused = serve(Options::parse(&args(&["--pre-genesis", "no"]), &allowed).unwrap())
            .await
            .err()
            .unwrap();
        assert!(refused.contains("must be yes"), "{refused}");
    }

    /// `--share-to`, repeated or comma-separated, weight 1 when left out;
    /// any other option still goes once.
    #[test]
    fn share_to_reads_addresses_and_weights() {
        let parse = |items: &[&str]| {
            let items: Vec<String> = items.iter().map(|s| s.to_string()).collect();
            Options::parse(&items, &["--share-to", "--stratum"])
        };
        let options = parse(&["--share-to", "A:3, B", "--share-to=C:1"]).unwrap();
        assert_eq!(
            options.shares().unwrap(),
            vec![("A".to_string(), 3), ("B".to_string(), 1), ("C".to_string(), 1)]
        );
        assert!(parse(&["--share-to", "A:three"]).unwrap().shares().is_err());
        assert!(parse(&[]).unwrap().shares().unwrap().is_empty());
        assert!(parse(&["--stratum", "a", "--stratum", "b"]).is_err());
    }

    /// `--pool`, alone or with yes/no, and its options with their defaults
    /// and limits; a `--pool-*` option without `--pool` is an error.
    #[test]
    fn pool_options_have_defaults_and_limits() {
        let allowed = [
            "--pool", "--pool-fee", "--pool-fee-to", "--pool-min-payout", "--pool-max-outputs",
            "--pool-window", "--pool-stratum", "--stratum",
        ];
        let pool = |items: &[&str]| {
            let items: Vec<String> = items.iter().map(|s| s.to_string()).collect();
            Options::parse(&items, &allowed).and_then(|options| options.pool(options.get("--stratum")))
        };
        assert_eq!(pool(&[]).unwrap(), None);
        assert_eq!(pool(&["--pool", "no"]).unwrap(), None);
        let defaults = pool(&["--pool", "--stratum", "0.0.0.0:3333"]).unwrap().unwrap();
        assert_eq!(
            defaults,
            PoolConfig { stratum: "0.0.0.0:3333".into(), ..PoolConfig::default() }
        );
        assert_eq!((defaults.max_outputs, defaults.window, defaults.min_payout, defaults.fee_basis_points), (16, 2, 100_000, 0));
        // Alone at the end, or before another option, or with yes.
        assert!(pool(&["--stratum", "s:1", "--pool"]).unwrap().is_some());
        assert!(pool(&["--pool=yes"]).unwrap().is_some());
        assert!(pool(&["--pool", "maybe"]).is_err());
        let full = pool(&[
            "--pool", "--pool-fee", "1", "--pool-fee-to", "ADDR", "--pool-min-payout", "0.5",
            "--pool-max-outputs", "8", "--pool-window", "3", "--pool-stratum", "stratum.pool.zoka.network:3333",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(
            full,
            PoolConfig {
                fee_basis_points: 100,
                fee_to: Some("ADDR".into()),
                min_payout: 500_000,
                max_outputs: 8,
                window: 3,
                stratum: "stratum.pool.zoka.network:3333".into(),
            }
        );
        for bad in [
            &["--pool-fee", "1"][..],
            &["--pool", "--pool-fee", "1"],
            &["--pool", "--pool-fee", "11", "--pool-fee-to", "A"],
            &["--pool", "--pool-fee-to", "A"],
            &["--pool", "--pool-max-outputs", "65"],
            &["--pool", "--pool-max-outputs", "0"],
            &["--pool", "--pool-window", "0"],
            &["--pool", "--pool-window", "17"],
            &["--pool", "--pool-min-payout", "0"],
        ] {
            assert!(pool(bad).is_err(), "{bad:?}");
        }
    }

    /// ZOKA_PRE_GENESIS=yes lets the node a wallet starts join a rehearsal,
    /// and only that: on any other chain it is ignored, unlike the flag.
    /// (Tested without touching the process environment, which other tests
    /// read at the same time.)
    #[test]
    fn the_pre_genesis_variable_counts_only_for_a_mainnet_without_genesis() {
        let mainnet = Profile::MAINNET;
        let testnet = Profile::TESTNET;
        let none = PreGenesis::parse(None, None).unwrap();
        let env = PreGenesis::parse(None, Some(" yes\n")).unwrap();
        let flag = PreGenesis::parse(Some("yes"), None).unwrap();
        // Any other value of the variable asks for nothing.
        assert_eq!(PreGenesis::parse(None, Some("no")).unwrap(), none);
        assert_eq!(PreGenesis::parse(None, Some("")).unwrap(), none);
        assert!(PreGenesis::parse(Some("no"), Some("yes")).unwrap_err().contains("must be yes"));
        // A chain other than a pre-genesis mainnet ignores the variable and
        // refuses the flag.
        assert_eq!(env.check(testnet), Ok(()));
        assert_eq!(none.check(testnet), Ok(()));
        assert!(flag.check(testnet).unwrap_err().contains("only for the mainnet"));
        if mainnet.genesis.is_some() {
            // Fixed genesis: the mainnet is a chain like any other.
            assert_eq!(env.check(mainnet), Ok(()));
            assert_eq!(none.check(mainnet), Ok(()));
            return;
        }
        let refused = none.check(mainnet).unwrap_err();
        assert!(refused.contains("--pre-genesis yes") && refused.contains("ZOKA_PRE_GENESIS=yes"));
        assert_eq!(env.check(mainnet), Ok(()));
        assert_eq!(flag.check(mainnet), Ok(()));
    }

    /// A key ceremony's key: both halves in a new folder, read back, never
    /// overwritten, and its public entry fits the authority file.
    #[tokio::test]
    async fn authority_keygen_makes_one_key_per_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("seed1-authority");
        let args = |network: &str| {
            vec![
                "--authority".to_string(),
                folder.display().to_string(),
                "--network".to_string(),
                network.to_string(),
                "--label".to_string(),
                "seed1".to_string(),
            ]
        };
        let allowed = ["--authority", "--network", "--label"];
        authority_keygen(Options::parse(&args("mainnet"), &allowed).unwrap()).await.unwrap();
        let (ed25519, mldsa) = authority_public_keys(&folder, None).unwrap();
        assert!(zoka_light::checkpoint::AuthorityKey::from_hex(&ed25519, &mldsa).is_some());
        let again = authority_keygen(Options::parse(&args("mainnet"), &allowed).unwrap())
            .await
            .err()
            .unwrap();
        assert!(again.contains("already holds"), "{again}");
        assert_eq!(authority_public_keys(&folder, None).unwrap(), (ed25519, mldsa));
    }

    #[tokio::test]
    async fn peer_cycles_finish_a_fork_before_relaying_its_pending_payment() {
        use stark::protocol::{
            ledger::{ATOMS, PREMINE},
            model::Input,
            transaction::{transfer, Payment},
        };
        let dir = tempfile::tempdir().unwrap();
        let local = new_state(dir.path().join("local"), None).await.unwrap();
        let remote = new_state(dir.path().join("remote"), None).await.unwrap();
        let alice = Account::from_seed(&[91; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[92; 32], 3, 0).unwrap().address();
        let (genesis, _) = mine_once(&local, alice.address()).await.unwrap();
        let shared = genesis.clone();
        with_state(&remote, move |state| import_mined_locked(state, &shared))
            .await
            .unwrap();
        let (remote_branch, _) = mine_once(&remote, bob.clone()).await.unwrap();
        let (local_second, _) = mine_once(&local, alice.address()).await.unwrap();
        let (local_third, _) = mine_once(&local, alice.address()).await.unwrap();
        assert_ne!(remote_branch.header.hash, local_second.header.hash);

        // This payment's anchor is absent from the peer's current canonical
        // ledger. It becomes usable there only after adopting our complete fork.
        let payment_id = with_state(&local, move |state| {
            let ledger = stark::full_ledger(&state.storage, state.profile, &tip(state)?)?;
            let reward = stark::decode(&genesis)?.remove(0);
            let (note, _) = alice
                .receive(reward.statement.commitments[0], &reward.envelopes[0])
                .map_err(err)?;
            let payment = transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(0).map_err(err)?,
                }],
                vec![
                    Payment::new(bob, ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - 200),
                ],
                200,
                zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
            )
            .map_err(err)?;
            let id = payment.txid();
            state
                .mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .insert(&ledger, payment)?;
            Ok(id)
        })
        .await
        .unwrap();

        let server = stark_net::serve(
            remote.clone(),
            ServerIdentity::from_seed(&[93; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut peer = server.descriptor.clone();
        for mut socket in server.endpoint.bound_sockets() {
            socket.set_ip(if socket.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            });
            peer.endpoint_addr = peer.endpoint_addr.with_ip_addr(socket);
        }
        let mut client = Client::connect(&peer, presets::Minimal).await.unwrap();
        let mut cursor = None;
        let mut relay = TxRelay::default();

        // Only fork block 2 fits in this cycle. It remains a side branch and
        // the transaction must not be sent or cause a connection/cursor reset.
        peer_cycle_limited(&mut client, &local, &mut cursor, &mut relay, 1)
            .await
            .unwrap();
        assert_eq!(head(&remote).await.unwrap().hash, remote_branch.header.hash);
        assert!(remote
            .storage
            .block_exists(&local_second.header.hash)
            .unwrap());
        assert_eq!(cursor.as_ref().unwrap().last_height, 2);
        assert_eq!(cursor.as_ref().unwrap().last_hash, local_second.header.hash);
        assert!(remote.mempool.lock().unwrap().is_empty());
        assert!(relay.sent.is_empty());

        // The same connection/cursor resumes at block 3. Once the peer switches
        // to this complete fork, its anchored payment enters the remote mempool.
        peer_cycle_limited(&mut client, &local, &mut cursor, &mut relay, 1)
            .await
            .unwrap();
        assert_eq!(head(&remote).await.unwrap().hash, local_third.header.hash);
        assert_eq!(cursor.as_ref().unwrap().last_height, 3);
        assert!(relay.sent.contains(&payment_id));
        assert_eq!(
            remote.mempool.lock().unwrap().select()[0].txid(),
            payment_id
        );
        client.close().await;
        server.close().await;
    }

    /// The case of 3/11/2026: the payment sits in the mempool of the node
    /// that is dialed (a seed) and the only miner is the node that dials. A
    /// push-only relay never carried it to the miner; the dialer now asks.
    #[tokio::test]
    async fn the_node_that_dials_pulls_the_payment_its_peer_holds() {
        use stark::protocol::{
            ledger::{ATOMS, PREMINE},
            model::Input,
            transaction::{transfer, Payment},
        };
        let dir = tempfile::tempdir().unwrap();
        let miner = new_state(dir.path().join("miner"), None).await.unwrap();
        let seed = new_state(dir.path().join("seed"), None).await.unwrap();
        let alice = Account::from_seed(&[94; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[95; 32], 3, 0).unwrap().address();
        let alice_to = alice.address();
        let (genesis, _) = mine_once(&seed, alice.address()).await.unwrap();
        let shared = genesis.clone();
        with_state(&miner, move |state| import_mined_locked(state, &shared))
            .await
            .unwrap();

        let payment_id = with_state(&seed, move |state| {
            let ledger = stark::full_ledger(&state.storage, state.profile, &tip(state)?)?;
            let reward = stark::decode(&genesis)?.remove(0);
            let (note, _) = alice
                .receive(reward.statement.commitments[0], &reward.envelopes[0])
                .map_err(err)?;
            let payment = transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(0).map_err(err)?,
                }],
                vec![
                    Payment::new(bob, ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - 200),
                ],
                200,
                zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
            )
            .map_err(err)?;
            let id = payment.txid();
            state
                .mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .insert(&ledger, payment)?;
            Ok(id)
        })
        .await
        .unwrap();

        let server = stark_net::serve(
            seed.clone(),
            ServerIdentity::from_seed(&[96; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut peer = server.descriptor.clone();
        for mut socket in server.endpoint.bound_sockets() {
            socket.set_ip(if socket.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            });
            peer.endpoint_addr = peer.endpoint_addr.with_ip_addr(socket);
        }
        let mut client = Client::connect(&peer, presets::Minimal).await.unwrap();
        assert!(client.head().await.unwrap().mempool);
        assert_eq!(client.mempool_ids().await.unwrap(), vec![payment_id]);
        let mut cursor = None;
        let mut relay = TxRelay::default();
        assert!(miner.mempool.lock().unwrap().is_empty());

        peer_cycle_limited(&mut client, &miner, &mut cursor, &mut relay, 1)
            .await
            .unwrap();
        assert!(miner.mempool.lock().unwrap().contains(&payment_id));
        assert!(relay.refused.is_empty());
        // Its next template carries the payment.
        let (block, canonical) = mine_once(&miner, alice_to).await.unwrap();
        assert!(canonical);
        assert!(stark::decode(&block)
            .unwrap()
            .iter()
            .any(|tx| tx.txid() == payment_id));

        // Once mined it leaves both pools and nothing is fetched again.
        peer_cycle_limited(&mut client, &miner, &mut cursor, &mut relay, 1)
            .await
            .unwrap();
        assert!(seed.mempool.lock().unwrap().is_empty());
        assert!(client.mempool_ids().await.unwrap().is_empty());
        assert_eq!(client.get_tx(&payment_id).await.unwrap().map(|t| t.txid()), None);
        client.close().await;
        server.close().await;
    }

    /// A payment the peer lists is never uploaded to it, and what left our
    /// mempool leaves `sent` (load test 13/12: 0.75 MB per payment and peer).
    #[test]
    fn payments_the_peer_holds_count_as_sent() {
        let (a, b, c, gone) = ([1; 32], [2; 32], [3; 32], [9; 32]);
        let current: BTreeSet<[u8; 32]> = [a, b, c].into();
        let mut sent: BTreeSet<[u8; 32]> = [a, gone].into();
        note_held(&mut sent, &current, Some(&[b, [7; 32]]));
        assert_eq!(sent, [a, b].into());
        // An older peer lists nothing: only what was really sent stays.
        let mut sent: BTreeSet<[u8; 32]> = [c, gone].into();
        note_held(&mut sent, &current, None);
        assert_eq!(sent, [c].into());
    }

    /// A payment the peer got from another node since the round began is not
    /// uploaded to it: its list is read again before each upload (load test
    /// 14/12: the home link sent every payment to every seed, though the
    /// seeds pass them on to each other).
    #[tokio::test]
    async fn a_payment_the_peer_got_meanwhile_is_not_uploaded() {
        use stark::protocol::{
            ledger::{ATOMS, PREMINE},
            model::Input,
            transaction::{transfer, Payment},
        };
        let dir = tempfile::tempdir().unwrap();
        let ours = new_state(dir.path().join("ours"), None).await.unwrap();
        let seed = new_state(dir.path().join("seed"), None).await.unwrap();
        let alice = Account::from_seed(&[91; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[92; 32], 3, 0).unwrap().address();
        let (genesis, _) = mine_once(&seed, alice.address()).await.unwrap();
        let shared = genesis.clone();
        with_state(&ours, move |state| import_mined_locked(state, &shared))
            .await
            .unwrap();
        let payment = with_state(&seed, move |state| {
            let ledger = stark::full_ledger(&state.storage, state.profile, &tip(state)?)?;
            let reward = stark::decode(&genesis)?.remove(0);
            let (note, _) = alice
                .receive(reward.statement.commitments[0], &reward.envelopes[0])
                .map_err(err)?;
            let payment = transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(0).map_err(err)?,
                }],
                vec![
                    Payment::new(bob, ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - 200),
                ],
                200,
                zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
            )
            .map_err(err)?;
            state
                .mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .insert(&ledger, payment.clone())?;
            Ok(payment)
        })
        .await
        .unwrap();
        let id = payment.txid();
        with_state(&ours, move |state| {
            let ledger = stark::full_ledger(&state.storage, state.profile, &tip(state)?)?;
            state
                .mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .insert(&ledger, payment)
        })
        .await
        .unwrap();

        let server = stark_net::serve(
            seed.clone(),
            ServerIdentity::from_seed(&[93; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut peer = server.descriptor.clone();
        for mut socket in server.endpoint.bound_sockets() {
            socket.set_ip(if socket.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            });
            peer.endpoint_addr = peer.endpoint_addr.with_ip_addr(socket);
        }
        let mut client = Client::connect(&peer, presets::Minimal).await.unwrap();
        let local = head(&ours).await.unwrap();

        // The list read when the round began said the peer lacked it.
        let mut relay = TxRelay::default();
        let mut held = Some(vec![]);
        let pushed = push_mempool(&mut client, &ours, &mut relay, &local.hash, &mut held)
            .await
            .unwrap();
        assert_eq!(pushed.uploaded, 0);
        assert!(!pushed.more);
        assert!(relay.sent.contains(&id));
        assert_eq!(held, Some(vec![id]));

        // A peer that lists nothing gets the upload, and says it has it.
        let mut relay = TxRelay::default();
        let pushed = push_mempool(&mut client, &ours, &mut relay, &local.hash, &mut None)
            .await
            .unwrap();
        assert_eq!(pushed.uploaded, 1);
        assert!(relay.sent.contains(&id));
        client.close().await;
        server.close().await;
    }

    /// Everything the peer lacks is offered, past the next block's 16, and
    /// a payment it turned down waits for the tip to move.
    #[test]
    fn the_whole_mempool_is_offered_and_a_bounce_waits_for_the_next_block() {
        let ids: Vec<[u8; 32]> = (0..20u8).map(|n| [n; 32]).collect();
        let current: BTreeSet<[u8; 32]> = ids.iter().copied().collect();
        let mut relay = TxRelay::default();
        let unsent = relay.unsent(&current, Some(&ids[..2]), "tip-1");
        assert_eq!(unsent, ids[2..].to_vec());
        assert!(unsent.len() > MEMPOOL_PUSH_BATCH);

        relay.sent.insert(ids[2]);
        relay.bounced.insert(ids[3]);
        assert_eq!(relay.unsent(&current, None, "tip-1"), ids[4..].to_vec());
        // A new block: the peer's pool changed, so the bounce is asked again.
        assert_eq!(relay.unsent(&current, None, "tip-2"), ids[3..].to_vec());
        assert!(relay.bounced.is_empty());
    }

    /// A payment that enters the mempool of a node that dials goes to its
    /// peer at once, not at the session's next cycle (load test 13/12: up
    /// to 5 s on every hop).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_new_payment_reaches_the_peer_before_the_next_cycle() {
        use stark::protocol::{
            ledger::{ATOMS, PREMINE},
            model::Input,
            transaction::{transfer, Payment},
        };
        let dir = tempfile::tempdir().unwrap();
        let (shutdown, stop) = watch::channel(false);
        let alice = Account::from_seed(&[97; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[98; 32], 3, 0).unwrap().address();
        let state = node_state(dir.path(), "seed", None).await;
        let (seed, seed_server, seed_own, mut tasks) =
            start_node(state, 121, vec![], &stop, None).await;
        let (genesis, _) = mine_once(&seed.state, alice.address()).await.unwrap();
        // Unannounced, so the seed cannot dial it: only its own push counts.
        let state = node_state(dir.path(), "wallet", None).await;
        let (wallet, wallet_server, _, more) =
            start_node_with(state, 122, vec![seed_own], &stop, None, false).await;
        tasks.extend(more);
        eventually("the wallet node in session and in step", || {
            wallet.state.peers.book().outbound_len() == 1
                && wallet.state.storage.get_chain_height().unwrap() == 1
        })
        .await;

        let payment = with_state(&wallet.state, move |state| {
            let ledger = stark::full_ledger(&state.storage, state.profile, &tip(state)?)?;
            let reward = stark::decode(&genesis)?.remove(0);
            let (note, _) = alice
                .receive(reward.statement.commitments[0], &reward.envelopes[0])
                .map_err(err)?;
            transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(0).map_err(err)?,
                }],
                vec![
                    Payment::new(bob, ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - 200),
                ],
                200,
                zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
            )
            .map_err(err)
        })
        .await
        .unwrap();
        let id = payment.txid();
        // Let a full cycle pass, so the next one is seconds away.
        tokio::time::sleep(CYCLE_EVERY).await;

        let started = tokio::time::Instant::now();
        with_work(&wallet.state, move |state| state.admit(payment))
            .await
            .unwrap();
        while !seed.state.mempool.lock().unwrap().contains(&id) {
            assert!(
                started.elapsed() < CYCLE_EVERY / 2,
                "the payment waited for the next cycle"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let _ = shutdown.send(true);
        for task in tasks {
            task.await.unwrap();
        }
        wallet_server.close().await;
        seed_server.close().await;
    }

    /// An older node's head has no `mempool`: the new requests stay unsent.
    #[test]
    fn a_head_without_the_mempool_field_is_an_older_node() {
        let old: stark_net::Head = serde_json::from_str(
            r#"{"chain_id":"zoka-quantic-testnet-v2","height":4009,"hash":"fcdeb7d8da1e9e36095f85bfd8e74dfd1370e9b411a019d83840137fbe8f39cc","checkpoint":3992}"#,
        )
        .unwrap();
        assert!(!old.mempool);
    }

    #[tokio::test]
    async fn mining_worker_uses_shared_state_and_accepts_valid_side_branches() {
        let dir = tempfile::tempdir().unwrap();
        let state = new_state(dir.path().join("chain"), None).await.unwrap();
        let alice = Account::from_seed(&[81; 32], 3, 0).unwrap().address();
        let bob = Account::from_seed(&[82; 32], 3, 0).unwrap().address();
        let (genesis, canonical) = mine_once(&state, alice.clone()).await.unwrap();
        assert!(canonical);
        let (main, canonical) = mine_once(&state, alice).await.unwrap();
        assert!(canonical);
        assert_eq!(main.header.block_height, 2);
        let storage = state.storage.clone();
        let side = tokio::task::spawn_blocking(move || {
            stark::mine(&storage, P, &genesis, &bob, vec![], super::super::now_secs()).unwrap()
        })
        .await
        .unwrap();
        let hash = side.header.hash.clone();
        let canonical = with_state(&state, move |state| import_mined_locked(state, &side))
            .await
            .unwrap();
        assert!(!canonical);
        assert!(state.storage.block_exists(&hash).unwrap());
        assert_eq!(head(&state).await.unwrap().hash, main.header.hash);
        assert!(state.mempool.lock().unwrap().is_empty());
        assert_eq!(
            state.work.available_permits(),
            stark_api::MAX_CRYPTO_WORKERS
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn orphaned_transfers_are_resurrected_after_reorg() {
        use stark::protocol::{
            ledger::{ATOMS, PREMINE},
            model::Input,
            transaction::{transfer, Payment},
        };
        let dir = tempfile::tempdir().unwrap();
        let state = new_state(dir.path().join("chain"), None).await.unwrap();
        let alice = Account::from_seed(&[83; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[84; 32], 3, 0).unwrap().address();
        let (genesis, canonical) = mine_once(&state, alice.address()).await.unwrap();
        assert!(canonical);

        // Build a payment spending the premine.
        let payment = with_state(&state, move |state| {
            let ledger = stark::full_ledger(&state.storage, state.profile, &tip(state)?)?;
            let reward = stark::decode(&genesis)?.remove(0);
            let (note, _) = alice
                .receive(reward.statement.commitments[0], &reward.envelopes[0])
                .map_err(err)?;
            transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(0).map_err(err)?,
                }],
                vec![
                    Payment::new(bob.clone(), ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - 200),
                ],
                200,
                zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
            )
            .map_err(err)
        })
        .await
        .unwrap();
        let txid = payment.txid();

        // Mine branch A containing `payment` (height 2): mempool becomes empty.
        let storage = state.storage.clone();
        let parent_a = state.storage.get_canonical_block_by_height(1).unwrap().unwrap();
        let bob_addr = Account::from_seed(&[84; 32], 3, 0).unwrap().address();
        let tx_copy = payment.clone();
        let a2 = tokio::task::spawn_blocking(move || {
            stark::mine(&storage, P, &parent_a, &bob_addr, vec![tx_copy], 1_700_000_120).unwrap()
        })
        .await
        .unwrap();
        let (canon_a2, _) = with_state(&state, move |state| import_mined_with_orphans_locked(state, &a2))
            .await
            .unwrap();
        assert!(canon_a2);
        assert!(state.mempool.lock().unwrap().is_empty());

        // Mine heavier branch B (heights 2 and 3) without `payment`.
        let storage = state.storage.clone();
        let parent_b = state.storage.get_canonical_block_by_height(1).unwrap().unwrap();
        let bob_addr = Account::from_seed(&[84; 32], 3, 0).unwrap().address();
        let b2 = tokio::task::spawn_blocking(move || {
            stark::mine(&storage, P, &parent_b, &bob_addr, vec![], 1_700_000_121).unwrap()
        })
        .await
        .unwrap();
        let b2_parent = b2.clone();
        let (canon_b2, _) = with_state(&state, move |state| import_mined_with_orphans_locked(state, &b2))
            .await
            .unwrap();
        assert!(!canon_b2);
        let storage = state.storage.clone();
        let bob_addr = Account::from_seed(&[84; 32], 3, 0).unwrap().address();
        let b3 = tokio::task::spawn_blocking(move || {
            stark::mine(&storage, P, &b2_parent, &bob_addr, vec![], 1_700_000_241).unwrap()
        })
        .await
        .unwrap();
        let (canon_b3, orphaned) =
            with_state(&state, move |state| import_mined_with_orphans_locked(state, &b3))
                .await
                .unwrap();
        assert!(canon_b3);
        assert_eq!(orphaned.len(), 1);
        assert_eq!(orphaned[0].txid(), txid);

        // Resurrect outside `state.gate`.
        let shared = state.clone();
        tokio::task::spawn_blocking(move || resurrect_transfers(&shared, orphaned))
            .await
            .unwrap();
        assert!(state.mempool.lock().unwrap().contains(&txid));
    }

    /// A node on loopback with its pinned loops, peer manager and, given a
    /// signer, the checkpoint authority running.
    async fn start_node(
        state: NodeState,
        seed: u8,
        pins: Vec<NodeDescriptor>,
        stop: &watch::Receiver<bool>,
        signer: Option<Arc<CheckpointSigner>>,
    ) -> (
        Network,
        stark_net::Server,
        NodeDescriptor,
        Vec<tokio::task::JoinHandle<()>>,
    ) {
        start_node_with(state, seed, pins, stop, signer, true).await
    }

    /// [`start_node`]; `announce: false` keeps its own address to itself, so
    /// peers cannot dial it back.
    async fn start_node_with(
        state: NodeState,
        seed: u8,
        pins: Vec<NodeDescriptor>,
        stop: &watch::Receiver<bool>,
        signer: Option<Arc<CheckpointSigner>>,
        announce: bool,
    ) -> (
        Network,
        stark_net::Server,
        NodeDescriptor,
        Vec<tokio::task::JoinHandle<()>>,
    ) {
        let server = stark_net::serve(
            state.clone(),
            ServerIdentity::from_seed(&[seed; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut own = server.descriptor.clone();
        own.endpoint_addr = EndpointAddr::new(server.endpoint.id());
        for mut socket in server.endpoint.bound_sockets() {
            socket.set_ip(if socket.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            });
            own.endpoint_addr = own.endpoint_addr.with_ip_addr(socket);
        }
        state
            .peers
            .book()
            .configure(server.endpoint.id(), false, &pins);
        let net = Network {
            state,
            endpoint: server.endpoint.clone(),
            own: announce.then(|| own.clone()),
        };
        let mut tasks: Vec<_> = pins
            .into_iter()
            .map(|peer| tokio::spawn(pinned_loop(net.clone(), peer, stop.clone())))
            .collect();
        tasks.push(tokio::spawn(manager_loop(net.clone(), stop.clone())));
        if let Some(signer) = signer {
            tasks.push(tokio::spawn(authority_loop(
                net.state.clone(),
                signer,
                stop.clone(),
            )));
        }
        (net, server, own, tasks)
    }

    async fn node_state(dir: &Path, name: &str, keys: Option<&AuthorityKeys>) -> NodeState {
        let mut state = new_state(dir.join(name), None).await.unwrap();
        state.authority = keys.cloned();
        state
    }

    /// Throwaway team keys, written the way `zoka checkpoint-keygen` does.
    fn test_authority(dir: &Path) -> AuthorityKeys {
        let ed25519 =
            checkpoint_authority::generate_signing_key(&dir.join(AUTHORITY_KEY_FILE)).unwrap();
        let mldsa =
            crate::hybrid_signature::generate_mldsa_seed(&dir.join(AUTHORITY_MLDSA_KEY_FILE))
                .unwrap();
        AuthorityKeys::hybrid_key(
            checkpoint_authority::parse_public_key(&ed25519).unwrap(),
            checkpoint_authority::parse_mldsa_public_key(&mldsa).unwrap(),
        )
    }

    async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        while !check() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_node_that_knows_one_peer_finds_the_rest_and_follows_their_chain() {
        let dir = tempfile::tempdir().unwrap();
        let (shutdown, stop) = watch::channel(false);
        let alice = Account::from_seed(&[94; 32], 3, 0).unwrap().address();
        let state = node_state(dir.path(), "a", None).await;
        let (a, a_server, a_own, mut tasks) = start_node(state, 101, vec![], &stop, None).await;
        mine_once(&a.state, alice.clone()).await.unwrap();
        let state = node_state(dir.path(), "b", None).await;
        let (b, b_server, b_own, more) =
            start_node(state, 102, vec![a_own.clone()], &stop, None).await;
        tasks.extend(more);
        eventually("B's session with A", || b.state.peers.book().outbound_len() == 1).await;

        // C is given only B. B shares A (pinned, in session); C dials A, and
        // A learns B and C from their announces, after dialing each back.
        let state = node_state(dir.path(), "c", None).await;
        let (c, c_server, _, more) = start_node(state, 103, vec![b_own], &stop, None).await;
        tasks.extend(more);
        eventually("C to find and dial A", || {
            let book = c.state.peers.book();
            book.known_len() == 1 && book.outbound_len() == 2
        })
        .await;
        // C shares A (learned and dialed) and B (pinned, in session).
        let shared = c.state.peers.book().share(16, super::super::now_secs());
        assert_eq!(shared.len(), 2);
        assert!(shared.contains(&a_own));
        eventually("A to know B and C", || a.state.peers.book().known_len() == 2).await;

        let (second, _) = mine_once(&a.state, alice).await.unwrap();
        eventually("C to follow A", || {
            c.state.storage.get_last_block_hash().unwrap() == second.header.hash
        })
        .await;

        let _ = shutdown.send(true);
        for task in tasks {
            task.await.unwrap();
        }
        // The manager saved its book on the way out: it survives a restart.
        let saved = PeerBook::load(&c.state.storage, P);
        assert_eq!(saved.known_len(), 1);
        for server in [a_server, b_server, c_server] {
            server.close().await;
        }
    }

    #[test]
    fn the_authority_signs_only_with_the_compiled_keys() {
        let dir = tempfile::tempdir().unwrap();
        let team = dir.path().join("team");
        let keys = test_authority(&team);
        let signer = load_authority(&team, &keys).unwrap();
        let checkpoint = signer.sign_all(&keys, CHAIN, 3, &"ab".repeat(32)).remove(0);
        assert_eq!(
            checkpoint.version,
            checkpoint_authority::SIGNED_CHECKPOINT_HYBRID_VERSION
        );
        checkpoint.verify(&keys).unwrap();
        let other = test_authority(&dir.path().join("other"));
        let refused = load_authority(&team, &other).err().unwrap();
        assert!(refused.contains("Ed25519"), "{refused}");
        let mixed = AuthorityKeys::hybrid_key(keys.ed25519, other.mldsa.clone().unwrap());
        let refused = load_authority(&team, &mixed).err().unwrap();
        assert!(refused.contains("ML-DSA"), "{refused}");
        assert!(load_authority(&dir.path().join("missing"), &keys).is_err());
    }

    /// What ZSilent runs inside its encrypted wallet backup: the team's keys
    /// leave in one file and come back, protected for this Windows user.
    #[test]
    #[cfg(windows)]
    fn the_authority_comes_back_from_its_backup_and_only_to_its_chain() {
        use checkpoint_authority::protection::is_protected_for_user;
        let dir = tempfile::tempdir().unwrap();
        let team = dir.path().join("team");
        let keys = test_authority(&team);
        let backup = dir.path().join("authority.json");
        backup_authority(&team, &backup, "a long passphrase", &keys).unwrap();
        // Another chain's authority is not backed up, and a file is never
        // written over.
        let other = test_authority(&dir.path().join("other"));
        let refused = backup_authority(&team, &dir.path().join("other.json"), "x", &other)
            .err()
            .unwrap();
        assert!(refused.contains("Ed25519"), "{refused}");
        assert!(!dir.path().join("other.json").exists());
        assert!(backup_authority(&team, &backup, "a long passphrase", &keys).is_err());

        // On a new PC: a check writes nothing, and the restore protects both
        // halves for this user. The node signs with them.
        let fresh = dir.path().join("fresh");
        restore_authority(&fresh, &backup, "a long passphrase", &keys, true).unwrap();
        assert!(!fresh.join(AUTHORITY_KEY_FILE).exists());
        restore_authority(&fresh, &backup, "a long passphrase", &keys, false).unwrap();
        for name in [AUTHORITY_KEY_FILE, AUTHORITY_MLDSA_KEY_FILE] {
            let text = std::fs::read_to_string(fresh.join(name)).unwrap();
            assert!(is_protected_for_user(&text), "{name}");
        }
        let signer = load_authority(&fresh, &keys).unwrap();
        signer
            .sign_all(&keys, CHAIN, 3, &"ab".repeat(32))
            .remove(0)
            .verify(&keys)
            .unwrap();
        // A second restore of the same backup changes nothing.
        let before = std::fs::read(fresh.join(AUTHORITY_KEY_FILE)).unwrap();
        restore_authority(&fresh, &backup, "a long passphrase", &keys, false).unwrap();
        assert_eq!(std::fs::read(fresh.join(AUTHORITY_KEY_FILE)).unwrap(), before);

        // The wrong password, another chain's keys, or a PC that already holds
        // another authority: refused, and nothing changes.
        assert!(restore_authority(&fresh, &backup, "wrong", &keys, false).is_err());
        let refused = restore_authority(&fresh, &backup, "a long passphrase", &other, false)
            .err()
            .unwrap();
        assert!(refused.contains("different chain"), "{refused}");
        let elsewhere = dir.path().join("elsewhere");
        test_authority(&elsewhere);
        let refused = restore_authority(&elsewhere, &backup, "a long passphrase", &keys, false)
            .err()
            .unwrap();
        assert!(refused.contains("differs"), "{refused}");
        assert_eq!(std::fs::read(fresh.join(AUTHORITY_KEY_FILE)).unwrap(), before);
    }

    #[test]
    fn the_authority_keys_can_be_kept_encrypted() {
        use checkpoint_authority::{AUTHORITY_PASSWORD_ENV, PLAIN_BACKUP_SUFFIX};
        let dir = tempfile::tempdir().unwrap();
        let team = dir.path().join("team");
        let keys = test_authority(&team);
        let read = |name: &str| std::fs::read_to_string(team.join(name)).unwrap();
        let plain = [read(AUTHORITY_KEY_FILE), read(AUTHORITY_MLDSA_KEY_FILE)];

        // An empty password changes nothing.
        assert!(encrypt_authority_keys(&team, "").is_err());
        assert_eq!(read(AUTHORITY_KEY_FILE), plain[0]);

        let report = encrypt_authority_keys(&team, "a long passphrase").unwrap();
        assert_eq!(report["plain_backups"].as_array().unwrap().len(), 2);
        for (name, secret) in [AUTHORITY_KEY_FILE, AUTHORITY_MLDSA_KEY_FILE]
            .into_iter()
            .zip(&plain)
        {
            // The file a node reads no longer holds the secret; the plain
            // copy next to it is the original, byte for byte.
            assert!(checkpoint_authority::key_file_is_sealed(&team.join(name)).unwrap());
            assert!(!read(name).contains(secret.trim()));
            assert_eq!(&read(&format!("{name}{PLAIN_BACKUP_SUFFIX}")), secret);
        }

        // This test alone uses the variable: every other one reads keys in hex.
        std::env::remove_var(AUTHORITY_PASSWORD_ENV);
        let refused = load_authority(&team, &keys).err().unwrap();
        assert!(refused.contains(AUTHORITY_PASSWORD_ENV), "{refused}");
        std::env::set_var(AUTHORITY_PASSWORD_ENV, "another passphrase");
        let refused = load_authority(&team, &keys).err().unwrap();
        assert!(refused.contains("wrong password"), "{refused}");
        std::env::set_var(AUTHORITY_PASSWORD_ENV, "a long passphrase");
        let signer = load_authority(&team, &keys).unwrap();
        let checkpoint = signer.sign_all(&keys, CHAIN, 3, &"ab".repeat(32)).remove(0);
        checkpoint.verify(&keys).unwrap();

        // Encrypting twice is refused, and one half is not taken for the other.
        assert!(encrypt_authority_keys(&team, "a long passphrase").is_err());
        let (first, second) = (team.join(AUTHORITY_KEY_FILE), team.join(AUTHORITY_MLDSA_KEY_FILE));
        let held = team.join("held");
        std::fs::rename(&first, &held).unwrap();
        std::fs::rename(&second, &first).unwrap();
        std::fs::rename(&held, &second).unwrap();
        let refused = load_authority(&team, &keys).err().unwrap();
        assert!(refused.contains("half"), "{refused}");
        std::env::remove_var(AUTHORITY_PASSWORD_ENV);
    }

    /// A checkpoint on a block this node lacks pauses its mining until the
    /// block comes; one on a lighter branch it already holds moves it there
    /// as it is accepted, and mining goes on (bug bounty #17).
    #[tokio::test]
    async fn a_checkpoint_on_another_branch_pauses_mining_until_the_node_moves_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let keys = test_authority(&dir.path().join("team"));
        let signer = load_authority(&dir.path().join("team"), &keys).unwrap();
        let state = node_state(dir.path(), "chain", Some(&keys)).await;
        let alice = Account::from_seed(&[95; 32], 3, 0).unwrap().address();
        let bob = Account::from_seed(&[96; 32], 3, 0).unwrap().address();
        mine_once(&state, alice.clone()).await.unwrap();
        mine_once(&state, alice.clone()).await.unwrap();
        let mine_on = |parent: Block, to: Address| {
            let storage = state.storage.clone();
            tokio::task::spawn_blocking(move || {
                stark::mine(&storage, P, &parent, &to, vec![], super::super::now_secs())
            })
        };
        let accept = |checkpoint: SignedCheckpoint| {
            with_state(&state, move |state| state.accept_checkpoint(&checkpoint))
        };
        // A lighter branch from the genesis parent, and a checkpoint on it
        // before the node has its block.
        let side = mine_on(P.genesis_parent(), bob.clone()).await.unwrap().unwrap();
        let checkpoint = signer.sign_all(&keys, CHAIN, 1, &side.header.hash).remove(0);
        accept(checkpoint.clone()).await.unwrap();
        let paused = mine_once(&state, alice.clone()).await.unwrap_err();
        assert!(paused.contains("mining paused"), "{paused}");

        // The signed block arrives: the node goes there and mines on it.
        let shared = side.clone();
        assert!(with_state(&state, move |state| import_mined_locked(state, &shared))
            .await
            .unwrap());
        let signed = checkpoint.clone();
        assert!(with_state(&state, move |state| state.follows(&signed))
            .await
            .unwrap());
        let (resumed, canonical) = mine_once(&state, alice.clone()).await.unwrap();
        assert!(canonical);
        assert_eq!(resumed.header.prev_hash, side.header.hash);

        // A block of a branch it holds aside, then a checkpoint on it: the
        // node moves as it accepts it, with no block to wait for.
        let aside = mine_on(side, bob).await.unwrap().unwrap();
        let shared = aside.clone();
        assert!(!with_state(&state, move |state| import_mined_locked(state, &shared))
            .await
            .unwrap());
        let checkpoint = signer.sign_all(&keys, CHAIN, 2, &aside.header.hash).remove(0);
        accept(checkpoint.clone()).await.unwrap();
        assert!(with_state(&state, move |state| state.follows(&checkpoint))
            .await
            .unwrap());
        let (next, canonical) = mine_once(&state, alice).await.unwrap();
        assert!(canonical);
        assert_eq!(next.header.prev_hash, aside.header.hash);
    }

    /// The team's node signs once a peer confirms its tip; a follower gets the
    /// checkpoint; a node that mined a heavier chain alone obeys it and moves
    /// to the authority's lighter chain.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_isolated_heavier_chain_yields_to_the_authority_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let team = dir.path().join("team");
        let keys = test_authority(&team);
        let signer = Arc::new(load_authority(&team, &keys).unwrap());
        let (shutdown, stop) = watch::channel(false);
        let alice = Account::from_seed(&[97; 32], 3, 0).unwrap().address();
        let carol = Account::from_seed(&[98; 32], 3, 0).unwrap().address();

        let state = node_state(dir.path(), "a", Some(&keys)).await;
        for _ in 0..8 {
            mine_once(&state, alice.clone()).await.unwrap();
        }
        let first = state.storage.get_canonical_block_hash_at_height(1).unwrap();
        let (a, a_server, a_own, mut tasks) =
            start_node(state, 111, vec![], &stop, Some(signer)).await;
        // Alone it signs nothing: it would bind the network to its own branch.
        tokio::time::sleep(AUTHORITY_TICK + Duration::from_secs(2)).await;
        assert!(a.state.latest_checkpoint().unwrap().is_none());

        let state = node_state(dir.path(), "b", Some(&keys)).await;
        let (b, b_server, _, more) =
            start_node(state, 112, vec![a_own.clone()], &stop, None).await;
        tasks.extend(more);
        // Tip 8, so the block 6 below it: height 2.
        eventually("B to receive A's checkpoint", || {
            b.state
                .latest_checkpoint()
                .unwrap()
                .is_some_and(|cp| cp.height == 2)
        })
        .await;

        let state = node_state(dir.path(), "c", Some(&keys)).await;
        for _ in 0..12 {
            mine_once(&state, carol.clone()).await.unwrap();
        }
        let (c, c_server, _, more) = start_node(state, 113, vec![a_own], &stop, None).await;
        tasks.extend(more);
        eventually("C to reorganize onto A's chain", || {
            c.state.storage.get_last_block_hash().unwrap()
                == a.state.storage.get_last_block_hash().unwrap()
        })
        .await;
        assert_eq!(c.state.storage.get_chain_height().unwrap(), 8);
        assert_eq!(a.state.storage.get_canonical_block_hash_at_height(1).unwrap(), first);
        assert_eq!(c.state.latest_checkpoint().unwrap().unwrap().height, 2);

        let _ = shutdown.send(true);
        for task in tasks {
            task.await.unwrap();
        }
        for server in [a_server, b_server, c_server] {
            server.close().await;
        }
    }

    /// Two of three keys: the first alone fixes nothing, however long it
    /// waits. Once a second key signs the same block, on another node, every
    /// node holds the checkpoint with both signatures; the third key, offline,
    /// was not needed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_of_three_keys_fix_a_checkpoint_that_one_alone_cannot() {
        let dir = tempfile::tempdir().unwrap();
        let teams: Vec<PathBuf> = (0..3).map(|i| dir.path().join(format!("team{i}"))).collect();
        let members = teams
            .iter()
            .map(|team| test_authority(team).hybrid().unwrap())
            .collect();
        let keys = AuthorityKeys::cosigned(checkpoint_authority::Cosigners::new(members, 2).unwrap());
        let first = load_authority(&teams[0], &keys).unwrap();
        let second = load_authority(&teams[1], &keys).unwrap();
        assert_eq!((first.cosigner, second.cosigner), (Some(0), Some(1)));
        let outsider = dir.path().join("outsider");
        test_authority(&outsider);
        let refused = load_authority(&outsider, &keys).err().unwrap();
        assert!(refused.contains("not among"), "{refused}");
        let (shutdown, stop) = watch::channel(false);
        let alice = Account::from_seed(&[99; 32], 3, 0).unwrap().address();

        // Tip 36: every key signs block 33, three below it.
        let state = node_state(dir.path(), "a", Some(&keys)).await;
        for _ in 0..36 {
            mine_once(&state, alice.clone()).await.unwrap();
        }
        let (a, a_server, a_own, mut tasks) =
            start_node(state, 121, vec![], &stop, Some(Arc::new(first))).await;
        let state = node_state(dir.path(), "c", Some(&keys)).await;
        let (c, c_server, _, more) = start_node(state, 123, vec![a_own.clone()], &stop, None).await;
        tasks.extend(more);
        eventually("A to sign block 33 with its key", || {
            a.state
                .partial_checkpoints()
                .unwrap()
                .iter()
                .any(|partial| partial.height == 33)
        })
        .await;
        tokio::time::sleep(AUTHORITY_TICK).await;
        assert!(a.state.latest_checkpoint().unwrap().is_none());
        assert!(c.state.latest_checkpoint().unwrap().is_none());
        assert_eq!(
            checkpoint_authority::last_own_cosignature(&a.state.storage).unwrap(),
            Some(33)
        );

        let state = node_state(dir.path(), "b", Some(&keys)).await;
        let (b, b_server, _, more) =
            start_node(state, 122, vec![a_own], &stop, Some(Arc::new(second))).await;
        tasks.extend(more);
        for (name, node) in [("A", &a), ("B", &b), ("C", &c)] {
            eventually(
                &format!("{name} to hold the checkpoint of block 33"),
                || {
                    node.state
                        .latest_checkpoint()
                        .unwrap()
                        .is_some_and(|cp| cp.height == 33)
                },
            )
            .await;
        }
        let checkpoint = c.state.latest_checkpoint().unwrap().unwrap();
        assert_eq!(checkpoint.signers().collect::<Vec<_>>(), vec![0, 1]);
        checkpoint.verify(&keys).unwrap();
        assert_eq!(
            a.state
                .storage
                .get_canonical_block_hash_at_height(33)
                .unwrap(),
            Some(checkpoint.block_hash.clone())
        );
        assert!(a.state.partial_checkpoints().unwrap().is_empty());

        // Keep the sessions alive: every next block gets its own checkpoint,
        // including the follower that holds no authority key.
        for height in 34..=35 {
            mine_once(&a.state, alice.clone()).await.unwrap();
            for (name, node) in [("A", &a), ("B", &b), ("C", &c)] {
                eventually(
                    &format!("{name} to finalize consecutive block {height}"),
                    || {
                        node.state
                            .latest_checkpoint()
                            .unwrap()
                            .is_some_and(|cp| cp.height == height)
                    },
                )
                .await;
                let cp = node.state.latest_checkpoint().unwrap().unwrap();
                cp.verify(&keys).unwrap();
                assert!(node.state.follows(&cp).unwrap());
            }
        }

        let _ = shutdown.send(true);
        for task in tasks {
            task.await.unwrap();
        }
        for server in [a_server, b_server, c_server] {
            server.close().await;
        }
    }

    /// Two chains with the same id and the same authority keys but another
    /// block 1, as a mainnet rehearsal and the real mainnet would be. The
    /// keys sign over the genesis of the chain they run on: a node of that
    /// chain takes the checkpoint; a node whose keys carry the other block 1
    /// takes none of it, partials included, even with the blocks in hand,
    /// and follows by work alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn checkpoints_signed_over_one_genesis_never_hold_over_another() {
        let dir = tempfile::tempdir().unwrap();
        let teams: Vec<PathBuf> = (0..3).map(|i| dir.path().join(format!("team{i}"))).collect();
        let members = teams
            .iter()
            .map(|team| test_authority(team).hybrid().unwrap())
            .collect();
        let keys = AuthorityKeys::cosigned(checkpoint_authority::Cosigners::new(members, 2).unwrap());
        let first = load_authority(&teams[0], &keys).unwrap();
        let second = load_authority(&teams[1], &keys).unwrap();
        let (shutdown, stop) = watch::channel(false);
        let alice = Account::from_seed(&[103; 32], 3, 0).unwrap().address();
        let bob = Account::from_seed(&[104; 32], 3, 0).unwrap().address();

        // Chain X: the same 36 blocks on both signers.
        let mut a_state = node_state(dir.path(), "a", None).await;
        let mut b_state = node_state(dir.path(), "b", None).await;
        for _ in 0..36 {
            let (block, _) = mine_once(&a_state, alice.clone()).await.unwrap();
            assert!(with_state(&b_state, move |state| import_mined_locked(state, &block))
                .await
                .unwrap());
        }
        let x = a_state.storage.get_canonical_block_hash_at_height(1).unwrap().unwrap();
        // Chain Y: another block 1.
        let mut d_state = node_state(dir.path(), "d", None).await;
        let (y_block, _) = mine_once(&d_state, bob).await.unwrap();
        let y = y_block.header.hash.clone();
        assert_ne!(x, y);
        let over = |genesis: &str| keys.clone().on_genesis(genesis).unwrap();
        a_state.authority = Some(over(&x));
        b_state.authority = Some(over(&x));
        d_state.authority = Some(over(&y));

        let (a, a_server, a_own, mut tasks) =
            start_node(a_state, 141, vec![], &stop, Some(Arc::new(first))).await;
        let (b, b_server, b_own, more) =
            start_node(b_state, 142, vec![], &stop, Some(Arc::new(second))).await;
        tasks.extend(more);
        // C, on chain X, adds the two signers' partials up (they dial nobody).
        let c_state = node_state(dir.path(), "c", Some(&over(&x))).await;
        let (c, c_server, _, more) =
            start_node_with(c_state, 143, vec![a_own.clone(), b_own.clone()], &stop, None, false).await;
        tasks.extend(more);
        // D dials both signers too, with keys bound to chain Y.
        let (d, d_server, _, more) =
            start_node_with(d_state, 144, vec![a_own, b_own], &stop, None, false).await;
        tasks.extend(more);

        for (name, node) in [("C", &c), ("A", &a), ("B", &b)] {
            eventually(
                &format!("{name} to hold the checkpoint of block 33"),
                || {
                    node.state
                        .latest_checkpoint()
                        .unwrap()
                        .is_some_and(|cp| cp.height == 33)
                },
            )
            .await;
        }
        let checkpoint = c.state.latest_checkpoint().unwrap().unwrap();
        assert_eq!(checkpoint.signers().collect::<Vec<_>>(), vec![0, 1]);
        checkpoint.verify(&over(&x)).unwrap();
        assert_eq!(
            checkpoint.verify(&over(&y)),
            Err(checkpoint_authority::CheckpointError::BadSignature)
        );
        // Keys without a genesis check the plain body, which was never signed.
        assert!(checkpoint.verify(&keys).is_err());

        eventually("D to follow chain X by work", || {
            d.state.storage.get_last_block_hash().unwrap()
                == a.state.storage.get_last_block_hash().unwrap()
        })
        .await;
        tokio::time::sleep(AUTHORITY_TICK + Duration::from_secs(2)).await;
        assert!(d.state.latest_checkpoint().unwrap().is_none());
        assert!(d.state.partial_checkpoints().unwrap().is_empty());

        let _ = shutdown.send(true);
        for task in tasks {
            task.await.unwrap();
        }
        for server in [a_server, b_server, c_server, d_server] {
            server.close().await;
        }
    }

    /// `checkpoint-sign` takes a block 1 only for a mainnet rehearsal, and a
    /// rehearsal cannot sign without one.
    #[test]
    fn checkpoint_sign_takes_a_genesis_only_for_a_rehearsal() {
        let dir = tempfile::tempdir().unwrap();
        let keys = test_authority(dir.path());
        let genesis = "AB".repeat(32);
        assert_eq!(genesis_to_sign(P, keys.clone(), None).unwrap().genesis, None);
        let refused = genesis_to_sign(P, keys.clone(), Some(&genesis)).unwrap_err();
        assert!(refused.contains("only for a rehearsal"), "{refused}");
        if Profile::MAINNET.genesis.is_none() {
            let refused = genesis_to_sign(Profile::MAINNET, keys.clone(), None).unwrap_err();
            assert!(refused.contains("--genesis"), "{refused}");
            assert!(genesis_to_sign(Profile::MAINNET, keys.clone(), Some("xyz")).is_err());
            let bound = genesis_to_sign(Profile::MAINNET, keys, Some(&genesis)).unwrap();
            assert_eq!(bound.genesis, Some("ab".repeat(32)));
        } else {
            assert!(genesis_to_sign(Profile::MAINNET, keys, Some(&genesis)).is_err());
        }
    }

    /// The rehearsal of 10/12: two keys of two of three sign the same block
    /// on nodes that dial nobody (their addresses went stale), so neither can
    /// push its signature anywhere. A follower that dials both takes each
    /// one's partial, adds them up and hands the checkpoint back to both.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn partial_signatures_meet_at_a_node_that_dials_both_signers() {
        let dir = tempfile::tempdir().unwrap();
        let teams: Vec<PathBuf> = (0..3).map(|i| dir.path().join(format!("team{i}"))).collect();
        let members = teams
            .iter()
            .map(|team| test_authority(team).hybrid().unwrap())
            .collect();
        let keys = AuthorityKeys::cosigned(checkpoint_authority::Cosigners::new(members, 2).unwrap());
        let first = load_authority(&teams[0], &keys).unwrap();
        let second = load_authority(&teams[1], &keys).unwrap();
        let (shutdown, stop) = watch::channel(false);
        let alice = Account::from_seed(&[100; 32], 3, 0).unwrap().address();

        // The same 36 blocks on both signers: each signs block 33 alone.
        let a_state = node_state(dir.path(), "a", Some(&keys)).await;
        let b_state = node_state(dir.path(), "b", Some(&keys)).await;
        for _ in 0..36 {
            let (block, _) = mine_once(&a_state, alice.clone()).await.unwrap();
            assert!(with_state(&b_state, move |state| import_mined_locked(state, &block))
                .await
                .unwrap());
        }
        let (a, a_server, a_own, mut tasks) =
            start_node(a_state, 131, vec![], &stop, Some(Arc::new(first))).await;
        let (b, b_server, b_own, more) =
            start_node(b_state, 132, vec![], &stop, Some(Arc::new(second))).await;
        tasks.extend(more);
        // C announces nothing, so A and B never dial it back.
        let state = node_state(dir.path(), "c", Some(&keys)).await;
        let (c, c_server, _, more) =
            start_node_with(state, 133, vec![a_own, b_own], &stop, None, false).await;
        tasks.extend(more);

        for (name, node) in [("C", &c), ("A", &a), ("B", &b)] {
            eventually(
                &format!("{name} to hold the checkpoint of block 33"),
                || {
                    node.state
                        .latest_checkpoint()
                        .unwrap()
                        .is_some_and(|cp| cp.height == 33)
                },
            )
            .await;
        }
        let checkpoint = c.state.latest_checkpoint().unwrap().unwrap();
        assert_eq!(checkpoint.signers().collect::<Vec<_>>(), vec![0, 1]);
        checkpoint.verify(&keys).unwrap();
        // Neither signer ever had a link of its own to push through.
        assert_eq!(a.state.peers.book().outbound_len(), 0);
        assert_eq!(b.state.peers.book().outbound_len(), 0);

        let _ = shutdown.send(true);
        for task in tasks {
            task.await.unwrap();
        }
        for server in [a_server, b_server, c_server] {
            server.close().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_short_address_published_on_one_node_resolves_on_another() {
        use axum::{
            body::{to_bytes, Body},
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let (shutdown, stop) = watch::channel(false);
        // A is the seed. B and C only dial it, as nodes behind NAT do.
        let state = node_state(dir.path(), "a", None).await;
        let (a, a_server, a_own, mut tasks) = start_node(state, 111, vec![], &stop, None).await;
        let state = node_state(dir.path(), "b", None).await;
        let (b, b_server, _, more) =
            start_node(state, 112, vec![a_own.clone()], &stop, None).await;
        tasks.extend(more);
        let state = node_state(dir.path(), "c", None).await;
        let (c, c_server, _, more) = start_node(state, 113, vec![a_own], &stop, None).await;
        tasks.extend(more);

        // Bob publishes on B (what `POST /address` does); B pushes it to A.
        let bob = Account::from_seed(&[97; 32], 3, 0).unwrap().address();
        let short = bob.short_address().unwrap();
        let record = AddressRecord::new(&bob).unwrap();
        b.state.directory.store(&b.state.storage, 3, &record).unwrap();
        stark_directory::mark_local(&b.state.storage, &short).unwrap();
        eventually("A to receive Bob's address", || {
            stark_directory::lookup(&a.state.storage, &short)
                .unwrap()
                .is_some()
        })
        .await;

        // C never heard of it: its API asks A through C's session.
        eventually("C's session with A", || c.state.peers.book().outbound_len() == 1).await;
        let request = Request::builder()
            .uri(format!("/address/{}", short.encode()))
            .body(Body::empty())
            .unwrap();
        let response = stark_api::router(c.state.clone()).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        assert_eq!(body["address"], bob.encode().unwrap());
        assert_eq!(
            stark_directory::lookup(&c.state.storage, &short).unwrap(),
            Some((bob, record))
        );

        let _ = shutdown.send(true);
        for task in tasks {
            task.await.unwrap();
        }
        for server in [a_server, b_server, c_server] {
            server.close().await;
        }
    }
}
