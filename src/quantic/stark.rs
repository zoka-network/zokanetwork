//! STARK pool wired into the node's block validator, PoW, fork choice and DB.
//! Its chains have their own ids (see [`Profile`]). Public v1 chains cannot
//! accept this format.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{
    economics::{
        chain_uses_randomx, pow_algorithm_for_chain, MAINNET_OPENING_ENV,
        QUANTIC_PQ_MAINNET_CHAIN_ID, QUANTIC_PQ_MAINNET_GENESIS, QUANTIC_PQ_MAINNET_OPENING,
        QUANTIC_PQ_REGTEST_CHAIN_ID, QUANTIC_PQ_TESTNET_CHAIN_ID, QUANTIC_PQ_TESTNET_GENESIS,
    },
    state::chain::genesis_parent_for,
    storage::RocksDbStorage,
    types::{Block, BlockHeader, PublicKey, Signature},
};
use protocol::{
    crypto::Digest,
    ledger::{
        self as rules, maturity, subsidy, Frontier, Ledger, LedgerState, ANCHOR_WINDOW,
        MAX_BLOCK_BYTES, MAX_BLOCK_TRANSACTIONS,
    },
    transaction::{coinbase_paying, Payment, Transaction},
    wallet::Address,
};
pub use zoka_pq_pool as protocol;

const PREFIX: &str = crate::types::STARK_V3_STATE_PREFIX;
/// One [`Record`] per validated block, on any branch.
const RECORD_KEY: &str = "quantic:stark:record:";
pub const MEMPOOL_BYTES: usize = 128 * 1024 * 1024;

/// A STARK v2 chain: its id, the pool's network byte (which also selects the
/// address prefix) and, once launched, the hash of its block 1 and the time
/// it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub chain_id: &'static str,
    pub network: u8,
    pub name: &'static str,
    pub genesis: Option<&'static str>,
    /// The mainnet's opening time (Unix seconds): no block after the genesis
    /// may be dated earlier (`economics::QUANTIC_PQ_MAINNET_OPENING`).
    pub opening: Option<u64>,
}
impl Profile {
    /// Local chain: CPU test PoW at a fixed difficulty.
    pub const REGTEST: Self = Self {
        chain_id: QUANTIC_PQ_REGTEST_CHAIN_ID,
        network: 3,
        name: "regtest",
        genesis: None,
        opening: None,
    };
    /// RandomX (XMRig) and ASERT, like the v1 testnet it replaces.
    pub const TESTNET: Self = Self {
        chain_id: QUANTIC_PQ_TESTNET_CHAIN_ID,
        network: 2,
        name: "testnet",
        genesis: QUANTIC_PQ_TESTNET_GENESIS,
        opening: None,
    };
    /// The mainnet (`docs/HOJA-MAINNET.md`): RandomX, network 1 (`ZQ…`, coin `ZOKA`).
    /// Its ASERT is anchored on block 2 (`super::asert_anchor_height`), so
    /// the genesis can be made ahead of the launch, and no block after the
    /// genesis is dated before its opening ([`Self::opening_time`]). Without
    /// a fixed genesis it is pre-genesis.
    pub const MAINNET: Self = Self {
        chain_id: QUANTIC_PQ_MAINNET_CHAIN_ID,
        network: 1,
        name: "mainnet",
        genesis: QUANTIC_PQ_MAINNET_GENESIS,
        opening: QUANTIC_PQ_MAINNET_OPENING,
    };
    pub const ALL: [Self; 3] = [Self::REGTEST, Self::TESTNET, Self::MAINNET];

    pub fn for_chain(chain_id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.chain_id == chain_id)
    }
    /// The chain a wallet file belongs to. One made on the v2 chains opens on
    /// the v3 ones: same network byte, same seed, same keys and addresses.
    /// Only its balance starts over, with the chain.
    pub fn for_wallet(chain_id: &str) -> Option<Self> {
        match chain_id {
            crate::economics::QUANTIC_PQ_TESTNET_V2_CHAIN_ID => Some(Self::TESTNET),
            crate::economics::QUANTIC_PQ_REGTEST_V2_CHAIN_ID => Some(Self::REGTEST),
            other => Self::for_chain(other),
        }
    }
    pub fn named(name: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("unknown STARK network {name}; use regtest, testnet or mainnet"))
    }
    /// A chain anyone can join: built-in seeds, relays on by default.
    pub fn is_public(&self) -> bool {
        *self == Self::TESTNET || *self == Self::MAINNET
    }
    /// The mainnet before its block 1 is fixed in the binary.
    pub fn is_pre_genesis_mainnet(&self) -> bool {
        *self == Self::MAINNET && self.genesis.is_none()
    }
    /// The time before which no block after the genesis is valid: the one
    /// fixed with the mainnet's genesis, or in a rehearsal before it the one
    /// in [`MAINNET_OPENING_ENV`]. Other chains have none.
    pub fn opening_time(&self) -> Option<u64> {
        if self.chain_id != QUANTIC_PQ_MAINNET_CHAIN_ID {
            return None;
        }
        if self.opening.is_some() || self.genesis.is_some() {
            return self.opening;
        }
        std::env::var(MAINNET_OPENING_ENV)
            .ok()
            .and_then(|value| value.trim().parse().ok())
    }
    /// Where the node's local API listens by default: the mainnet has its
    /// own port, so a testnet node and a mainnet node can share a computer.
    pub fn default_api(&self) -> &'static str {
        if *self == Self::MAINNET {
            "127.0.0.1:9240"
        } else {
            "127.0.0.1:9140"
        }
    }
    pub fn genesis_parent(&self) -> Block {
        genesis_parent_for(self.chain_id)
    }
    pub fn pow_algorithm(&self) -> &'static str {
        pow_algorithm_for_chain(self.chain_id)
    }
    /// XMRig computes RandomX (`rx/0`): only those chains can use the Stratum.
    pub fn xmrig_compatible(&self) -> bool {
        chain_uses_randomx(self.chain_id)
    }
    /// What the coin is called on this chain: `ZOKA` on the mainnet, `ZKA`
    /// on the testnet.
    pub fn ticker(&self) -> &'static str {
        crate::economics::token_symbol_for_chain(self.chain_id)
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn digest_hex(digest: &Digest) -> String {
    hex::encode(
        digest
            .0
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )
}
fn nullifiers(txs: &[Transaction]) -> Vec<String> {
    let mut result: Vec<_> = txs
        .iter()
        .flat_map(|tx| tx.statement.nullifiers.iter().map(digest_hex))
        .collect();
    result.sort();
    result
}

/// The consensus state after a block, which `state_root` commits to: height,
/// issuance, the note tree (size and root) and an accumulator of every spent
/// nullifier. Constant size, whatever the length of the chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Committed {
    pub network: u8,
    pub height: u32,
    pub issued: u64,
    pub notes: u64,
    pub root: Digest,
    pub nullifiers: [u8; 32],
}
fn state_root(state: &Committed) -> Result<String, String> {
    let bytes = postcard::to_allocvec(state).map_err(err)?;
    let mut hash = blake3::Hasher::new_derive_key("ZOKA QUANTIC STARK state v3");
    hash.update(&bytes);
    let mut digest = [0; 64];
    hash.finalize_xof().fill(&mut digest);
    Ok(format!("{PREFIX}{}", hex::encode(digest)))
}
/// `H(previous ‖ this block's nullifiers, sorted)`: binds the whole spent set.
fn accumulate(previous: &[u8; 32], spent: &BTreeSet<Digest>) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("ZOKA QUANTIC STARK nullifiers v1");
    hash.update(previous);
    for nullifier in spent {
        for word in nullifier.0 {
            hash.update(&word.to_le_bytes());
        }
    }
    *hash.finalize().as_bytes()
}

/// What a node keeps per validated block, on any branch: the committed state,
/// the tree frontier to append to, and what later blocks look back for (the
/// coinbase notes that mature later and the nullifiers this block spent).
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    state: Committed,
    frontier: Frontier,
    prev: String,
    coinbase: Vec<Digest>,
    spent: Vec<Digest>,
}
fn read_record(storage: &RocksDbStorage, hash: &str) -> Result<Record, String> {
    let bytes = storage
        .get_raw(&format!("{RECORD_KEY}{hash}"))
        .map_err(err)?
        .ok_or_else(|| "missing STARK ancestor state".to_string())?;
    postcard::from_bytes(&bytes).map_err(err)
}

/// The ledger on top of one block of any branch, without the whole ledger.
/// Anchors and maturing coinbases come from the branch's last records; a
/// nullifier is spent if a block of the branch above the canonical chain spent
/// it, or the canonical index has it at or below the fork point.
pub struct Branch<'a> {
    storage: &'a RocksDbStorage,
    record: Record,
    anchors: BTreeSet<Digest>,
    matured: Vec<Digest>,
    side: BTreeSet<Digest>,
    fork_height: u64,
    spent: BTreeSet<Digest>,
}
impl Branch<'_> {
    pub fn state(&self) -> &Committed {
        &self.record.state
    }
    fn into_record(mut self) -> Record {
        self.record.spent = self.spent.into_iter().collect();
        self.record
    }
}
impl LedgerState for Branch<'_> {
    fn network(&self) -> u8 {
        self.record.state.network
    }
    fn height(&self) -> u32 {
        self.record.state.height
    }
    fn issued(&self) -> u64 {
        self.record.state.issued
    }
    fn notes(&self) -> u64 {
        self.record.frontier.len()
    }
    fn contains_anchor(&self, root: &Digest) -> bool {
        self.anchors.contains(root)
    }
    fn is_spent(&self, nullifier: &Digest) -> Result<bool, protocol::Error> {
        if self.side.contains(nullifier) {
            return Ok(true);
        }
        let canonical = self
            .storage
            .spent_nullifier_height(&digest_hex(nullifier))
            .map_err(|_| protocol::Error::Ledger(INDEX_UNAVAILABLE))?;
        Ok(canonical.is_some_and(|height| height <= self.fork_height))
    }
    fn matured_count(&self, height: u32) -> usize {
        if height == self.record.state.height + 1 {
            self.matured.len()
        } else {
            0
        }
    }
    fn take_matured(&mut self, height: u32) -> Vec<Digest> {
        if height == self.record.state.height + 1 {
            std::mem::take(&mut self.matured)
        } else {
            vec![]
        }
    }
    fn append(&mut self, note: Digest) -> Result<(), protocol::Error> {
        let network = self.record.state.network;
        self.record.frontier.append(network, note)
    }
    fn defer(&mut self, _matures_at: u32, notes: Vec<Digest>) {
        // It matures `maturity` blocks later: the branch walk finds it there.
        self.record.coinbase = notes;
    }
    fn spend(&mut self, nullifiers: BTreeSet<Digest>) {
        self.spent = nullifiers;
    }
    fn close(&mut self, height: u32, issued: u64) -> Result<(), protocol::Error> {
        let state = &mut self.record.state;
        state.height = height;
        state.issued = issued;
        state.notes = self.record.frontier.len();
        state.root = self.record.frontier.root(state.network)?;
        state.nullifiers = accumulate(&state.nullifiers, &self.spent);
        Ok(())
    }
}

/// The ledger on top of `parent`, a validated block of any branch (or the
/// genesis parent). Reads at most `ANCHOR_WINDOW` small records.
pub fn branch<'a>(
    storage: &'a RocksDbStorage,
    profile: Profile,
    parent: &impl AsRef<BlockHeader>,
) -> Result<Branch<'a>, String> {
    let parent = parent.as_ref();
    let network = profile.network;
    let fresh = |record| Branch {
        storage,
        record,
        anchors: BTreeSet::new(),
        matured: vec![],
        side: BTreeSet::new(),
        fork_height: 0,
        spent: BTreeSet::new(),
    };
    if parent.block_height == 0 {
        let frontier = Frontier::default();
        return Ok(fresh(Record {
            state: Committed {
                network,
                height: 0,
                issued: 0,
                notes: 0,
                root: frontier.root(network).map_err(err)?,
                nullifiers: [0; 32],
            },
            frontier,
            prev: parent.hash.clone(),
            coinbase: vec![],
            spent: vec![],
        }));
    }
    let top = read_record(storage, &parent.hash)?;
    if state_root(&top.state)? != parent.state_root {
        return Err("stored STARK state commitment mismatch".into());
    }
    if u64::from(top.state.height) != parent.block_height || top.state.network != network {
        return Err("stored STARK state network/height".into());
    }
    let next = top.state.height + 1;
    let due = next.checked_sub(maturity(network)).filter(|h| *h >= 2);
    let mut walk = fresh(Record {
        prev: parent.hash.clone(),
        coinbase: vec![],
        spent: vec![],
        ..top.clone()
    });
    let mut fork_height = None;
    let (mut hash, mut record, mut depth) = (parent.hash.clone(), top, 0usize);
    loop {
        let height = record.state.height;
        if depth < ANCHOR_WINDOW {
            walk.anchors.insert(record.state.root);
        }
        if Some(height) == due {
            walk.matured = record.coinbase.clone();
        }
        if fork_height.is_none() {
            let canonical = storage
                .get_canonical_block_hash_at_height(u64::from(height))
                .map_err(err)?;
            if canonical.as_deref() == Some(hash.as_str()) {
                fork_height = Some(u64::from(height));
            } else {
                walk.side.extend(record.spent.iter().copied());
            }
        }
        depth += 1;
        let done = depth >= ANCHOR_WINDOW && due.is_none_or(|due| height <= due);
        if height == 1 || (done && fork_height.is_some()) {
            break;
        }
        hash = record.prev.clone();
        record = read_record(storage, &hash)?;
    }
    // A branch with another block 1 shares nothing with the canonical index.
    walk.fork_height = fork_height.unwrap_or(0);
    Ok(walk)
}

/// The complete ledger of the canonical chain up to `tip`, rebuilt by
/// replaying its (already validated) blocks: what a wallet needs for note
/// positions and Merkle paths. Linear in the chain; consensus never uses it.
pub fn full_ledger(
    storage: &RocksDbStorage,
    profile: Profile,
    tip: &impl AsRef<BlockHeader>,
) -> Result<Ledger, String> {
    let tip = tip.as_ref();
    let mut ledger = Ledger::new(profile.network).map_err(err)?;
    let height = tip.block_height;
    if height == 0 {
        return Ok(ledger);
    }
    if storage
        .get_canonical_block_hash_at_height(height)
        .map_err(err)?
        .as_deref()
        != Some(tip.hash.as_str())
    {
        return Err("a full ledger needs a canonical tip".into());
    }
    for at in 1..=height {
        let block = storage
            .get_canonical_block_by_height(at)
            .map_err(err)?
            .ok_or("a full ledger needs every canonical block")?;
        let txs = decode(&block)?;
        let (coinbase, transfers) = txs.split_first().ok_or("block without a coinbase")?;
        ledger.replay(coinbase, transfers).map_err(err)?;
    }
    if ledger.tree.root() != read_record(storage, &tip.hash)?.state.root {
        return Err("replayed notes do not match the stored state".into());
    }
    Ok(ledger)
}

pub struct Validated {
    record: Record,
}
impl Validated {
    pub fn minted(&self) -> u64 {
        subsidy(self.record.state.height)
    }
}

pub fn decode(block: &Block) -> Result<Vec<Transaction>, String> {
    super::validate_shape(block).map_err(err)?;
    if !block.header.state_root.starts_with(PREFIX) {
        return Err("STARK v2 block required".into());
    }
    if block.quantic_transactions.len() > MAX_BLOCK_TRANSACTIONS + 1 {
        return Err("STARK transaction count limit".into());
    }
    let size = block
        .quantic_transactions
        .iter()
        .fold(0usize, |s, v| s.saturating_add(v.len()));
    if size > MAX_BLOCK_BYTES {
        return Err("STARK block byte limit".into());
    }
    block
        .quantic_transactions
        .iter()
        .map(|bytes| Transaction::decode(bytes).map_err(err))
        .collect()
}

/// The first block of the testnet whose header must leave `validator` empty
/// ([`validate_header`]): a network upgrade at a height, like proof v4 and
/// the shared coinbase, never a new chain. Fixed on 26/12/2026 with the
/// testnet at block 32,316 and about 717 blocks a day: some 11 days for the
/// seeds, the pool, ZSilent and the exchanges to update first. A node
/// without the rule keeps following the chain: honest blocks never carry one.
pub const TESTNET_EMPTY_VALIDATOR_HEIGHT: u64 = 40_000;

/// The first block of `profile`'s chain whose header must leave `validator`
/// empty: block 1 on the mainnet (its rehearsals included) and on regtest,
/// [`TESTNET_EMPTY_VALIDATOR_HEIGHT`] on the testnet, which was already
/// running when the rule came.
pub fn empty_validator_height(profile: Profile) -> u64 {
    if profile.chain_id == QUANTIC_PQ_TESTNET_CHAIN_ID {
        TESTNET_EMPTY_VALIDATOR_HEIGHT
    } else {
        1
    }
}

/// What the header of a STARK block may carry beyond its hash. `validator`
/// is left over from Zenith: outside the hash, the Merkle root and the PoW
/// input, and no STARK rule looked at it, while the size limit counts only
/// the transactions. Whoever held a valid block (its miner, or any relay)
/// could attach megabytes to it under the same hash, and the node stored
/// them in the header it reads on every tip read: a block with a 24 MiB
/// validator was accepted (bug bounty, 26/12/2026). No STARK block ever
/// filled it ([`template_paying`] leaves it empty), so from
/// [`empty_validator_height`] on a block that does is invalid. The `seal`
/// needs no rule: the PoW check already requires it to be the RandomX hash
/// of the header (`block_validator::validate_quantic_pow`).
pub fn validate_header(profile: Profile, block: &Block) -> Result<(), String> {
    if block.header.block_height >= empty_validator_height(profile)
        && !block.header.validator.0.is_empty()
    {
        return Err(format!(
            "STARK block header carries a validator ({} bytes): it must be empty",
            block.header.validator.0.len()
        ));
    }
    Ok(())
}

/// The database did not answer: the one error of [`rules::apply`] that says
/// nothing about the block.
const INDEX_UNAVAILABLE: &str = "nullifier index unavailable";

/// What [`validate`] answers to a block it refused lately.
pub const REFUSED_LATELY: &str = "STARK block body refused lately";
/// How long a refused body is remembered, and how many at most. Each one cost
/// its sender a proof of work, and in this time the checkpoints pass its height.
const REFUSED_FOR: Duration = Duration::from_secs(600);
const MAX_REFUSED: usize = 64;

/// The blocks whose proof of work was good and whose body the rules refused,
/// by [`body_id`], with the time.
///
/// Bug bounty 26/12/2026 (021): a refused block is not stored, so before, each
/// time a peer sent it again the node verified its proofs again (up to 16, some
/// 2 s) with the state lock taken, and one block with a valid proof of work
/// could hold back the imports, the templates and the checkpoints of a node.
static REFUSED: Mutex<VecDeque<([u8; 32], Instant)>> = Mutex::new(VecDeque::new());

/// Everything the verdict of the rules on `block` depends on: its chain, its
/// parent, the state it commits to and every byte of its transactions, not
/// only the header's hash. So a refused block never stands for another one.
fn body_id(profile: Profile, block: &Block) -> [u8; 32] {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    let mut part = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    part(profile.chain_id.as_bytes());
    part(block.header.hash.as_bytes());
    part(block.header.prev_hash.as_bytes());
    part(block.header.state_root.as_bytes());
    part(&block.header.block_height.to_le_bytes());
    part(&(block.private_nullifiers.len() as u64).to_le_bytes());
    for nullifier in &block.private_nullifiers {
        part(nullifier.as_bytes());
    }
    for tx in &block.quantic_transactions {
        part(tx);
    }
    hasher.finalize().into()
}

/// Whether the rules refused this very block in the last [`REFUSED_FOR`].
/// Free while no block was refused; otherwise it hashes the body, so it is
/// worth asking before the state lock is taken.
pub fn refused_lately(profile: Profile, block: &Block) -> bool {
    refused_at(profile, block, Instant::now())
}

fn refused_at(profile: Profile, block: &Block, now: Instant) -> bool {
    let recent = |at: &Instant| now.saturating_duration_since(*at) < REFUSED_FOR;
    if !REFUSED.lock().is_ok_and(|refused| refused.iter().any(|(_, at)| recent(at))) {
        return false;
    }
    let id = body_id(profile, block);
    REFUSED
        .lock()
        .is_ok_and(|refused| refused.iter().any(|(known, at)| *known == id && recent(at)))
}

fn remember_refused(profile: Profile, block: &Block) {
    let id = body_id(profile, block);
    if let Ok(mut refused) = REFUSED.lock() {
        while refused.len() >= MAX_REFUSED {
            refused.pop_front();
        }
        refused.push_back((id, Instant::now()));
    }
}

pub fn validate(
    storage: &RocksDbStorage,
    profile: Profile,
    block: &Block,
    parent: &Block,
) -> Result<Validated, String> {
    // Before the transactions are decoded: a header with megabytes of
    // validator is refused for the price of a length.
    validate_header(profile, block)?;
    let txs = decode(block)?;
    if txs.is_empty() {
        return Err("STARK block requires a coinbase".into());
    }
    if block.header.block_height != parent.header.block_height + 1
        || block.header.prev_hash != parent.header.hash
    {
        return Err("STARK parent/height".into());
    }
    // A launched network is the one whose premine block is in the binary.
    if block.header.block_height == 1
        && profile
            .genesis
            .is_some_and(|genesis| genesis != block.header.hash)
    {
        return Err("not this network's STARK genesis".into());
    }
    let median = super::median_time_past(storage, parent).map_err(err)?;
    if block.header.timestamp <= median
        || block.header.timestamp
            > super::now_secs().saturating_add(super::max_future_secs_for_chain(profile.chain_id))
    {
        return Err("STARK block timestamp".into());
    }
    if let Some(opening) = profile.opening_time() {
        if block.header.block_height > 1 && block.header.timestamp < opening {
            return Err(format!("STARK block dated before the {} opens", profile.name));
        }
    }
    if nullifiers(&txs) != block.private_nullifiers {
        return Err("STARK nullifier commitment".into());
    }
    if refused_lately(profile, block) {
        return Err(REFUSED_LATELY.into());
    }
    let mut state = branch(storage, profile, parent)?;
    if let Err(error) = rules::apply(&mut state, &txs[0], &txs[1..]) {
        if !matches!(error, protocol::Error::Ledger(INDEX_UNAVAILABLE)) {
            remember_refused(profile, block);
        }
        return Err(err(error));
    }
    let record = state.into_record();
    if state_root(&record.state)? != block.header.state_root {
        remember_refused(profile, block);
        return Err("STARK state commitment".into());
    }
    Ok(Validated { record })
}

pub fn store(storage: &RocksDbStorage, block: &Block, validated: &Validated) -> Result<(), String> {
    let records = store_records(storage, block, validated)?;
    let records: Vec<(&str, &[u8])> = records
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_slice()))
        .collect();
    storage.write_raw_batch(&records, &[]).map_err(err)
}

/// What [`store`] writes for a validated block (its [`Record`] and the
/// metadata the difficulty walker reads), as raw records: the chain writes
/// them in the same batch as the block itself.
pub fn store_records(
    storage: &RocksDbStorage,
    block: &Block,
    validated: &Validated,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let record = (
        format!("{RECORD_KEY}{}", block.header.hash),
        postcard::to_allocvec(&validated.record).map_err(err)?,
    );
    // The shared difficulty/timestamp walker only needs these common fields,
    // plus the time of the branch's ASERT anchor so the next target is read,
    // not walked for.
    let meta = super::QuanticBlockMeta {
        height: block.header.block_height,
        prev_hash: block.header.prev_hash.clone(),
        timestamp: block.header.timestamp,
        tree_root: digest_hex(&validated.record.state.root),
        coinbase_commitments: vec![],
        anchor_time: super::anchor_time_for_new_block(storage, validated.record.state.network, block)
            .map_err(err)?,
    };
    let meta = (
        format!("{}{}", super::META_KEY_PREFIX, block.header.hash),
        serde_json::to_vec(&meta).map_err(err)?,
    );
    Ok(vec![record, meta])
}

/// Produces a normal node Block. Work is committed to its complete body and
/// state through the existing 76-byte mining blob (nonce at offset 39).
pub fn template(
    storage: &RocksDbStorage,
    profile: Profile,
    parent: &impl AsRef<BlockHeader>,
    to: &Address,
    txs: Vec<Transaction>,
    timestamp: u64,
) -> Result<Block, String> {
    template_paying(storage, profile, parent, &[(to.clone(), 1)], txs, timestamp)
}

/// `reward` split among `shares` (address, weight) in proportion to the
/// weights, rounded down; what rounding leaves goes to the first share. A
/// share that comes to nothing is left out (a later block pays it), unless
/// none comes to anything: then the first takes the whole, even if it is 0.
pub fn split_reward(reward: u64, shares: &[(Address, u64)]) -> Result<Vec<Payment>, String> {
    let total: u128 = shares.iter().map(|(_, weight)| u128::from(*weight)).sum();
    let (first, _) = shares.first().ok_or("a block pays at least one address")?;
    if total == 0 {
        return Err("the shares of a reward weigh nothing".into());
    }
    let mut payments: Vec<Payment> = shares
        .iter()
        .map(|(to, weight)| {
            // At most `reward`: a weight is at most the total.
            let value = u128::from(reward) * u128::from(*weight) / total;
            Payment::new(to.clone(), value as u64)
        })
        .collect();
    let paid: u64 = payments.iter().map(|payment| payment.value).sum();
    payments[0].value += reward - paid;
    payments.retain(|payment| payment.value > 0);
    if payments.is_empty() {
        payments.push(Payment::new(first.clone(), reward));
    }
    Ok(payments)
}

/// [`template`] for a block whose reward several addresses share, as
/// [`split_reward`] divides it: a pool that pays its miners in the block
/// itself. More than one address needs a block from the network upgrade on
/// (`ledger::coinbase_outputs_allowed`).
pub fn template_paying(
    storage: &RocksDbStorage,
    profile: Profile,
    parent: &impl AsRef<BlockHeader>,
    shares: &[(Address, u64)],
    txs: Vec<Transaction>,
    timestamp: u64,
) -> Result<Block, String> {
    let parent = parent.as_ref();
    if shares.iter().any(|(to, _)| to.network != profile.network) {
        return Err(format!("{} requires a {} v2 address", profile.chain_id, profile.name));
    }
    let mut state = branch(storage, profile, parent)?;
    let height = state.height().checked_add(1).ok_or("height overflow")?;
    let allowed = rules::coinbase_outputs_allowed(profile.network, height);
    if shares.len() > allowed {
        return Err(format!(
            "block {height} of the {} pays at most {allowed} address(es)",
            profile.name
        ));
    }
    let fees = txs.iter().try_fold(0u64, |v, tx| {
        v.checked_add(tx.statement.fee).ok_or("fee overflow")
    })?;
    let reward = subsidy(height).checked_add(fees).ok_or("reward overflow")?;
    let cb = coinbase_paying(&split_reward(reward, shares)?, height).map_err(err)?;
    rules::apply(&mut state, &cb, &txs).map_err(err)?;
    let record = state.into_record();
    let mut all = vec![cb];
    all.extend(txs);
    let mut timestamp = timestamp.max(
        super::median_time_past(storage, parent)
            .map_err(err)?
            .saturating_add(1),
    );
    // Before the opening there is nothing to mine after the genesis: a block
    // dated at the opening is valid only within the 30 min a mainnet block
    // may lead the clock (`super::MAINNET_MAX_FUTURE_SECS`).
    if let Some(opening) = profile.opening_time().filter(|_| height > 1) {
        if timestamp.saturating_add(super::max_future_secs_for_chain(profile.chain_id)) < opening {
            return Err(format!(
                "mining paused: the {} opens at {opening} (Unix time)",
                profile.name
            ));
        }
        timestamp = timestamp.max(opening);
    }
    let mut block = Block::new(
        parent.hash.clone(),
        timestamp,
        0,
        height.into(),
        vec![],
        PublicKey(vec![]),
        Signature(vec![]),
    );
    block.private_nullifiers = nullifiers(&all);
    block.quantic_transactions = all
        .iter()
        .map(Transaction::encode)
        .collect::<Result<_, _>>()
        .map_err(err)?;
    block.header.state_root = state_root(&record.state)?;
    block.header.merkle_root = block.compute_merkle_root();
    block.header.hash = block.compute_hash();
    // Every miner (the node's, the Stratum's, the pool's) starts from this
    // template and changes only the nonce, the seal and the hash: none of
    // them can make a block the network refuses for its header.
    validate_header(profile, &block)?;
    // No node follows a branch that contradicts an accepted checkpoint, so
    // there is no template for one: miners pause until the node reorganizes.
    crate::state::chain::validate_candidate_checkpoints(storage, profile.chain_id, &block)
        .map_err(|e| format!("mining paused: {e}"))?;
    Ok(block)
}

pub fn mine(
    storage: &RocksDbStorage,
    profile: Profile,
    parent: &impl AsRef<BlockHeader>,
    to: &Address,
    txs: Vec<Transaction>,
    timestamp: u64,
) -> Result<Block, String> {
    let mut block = template(storage, profile, parent, to, txs, timestamp)?;
    let target = super::compact_target_for_child(storage, profile.chain_id, parent).map_err(err)?;
    super::solve_pow(profile.chain_id, &mut block, target)?;
    Ok(block)
}

/// Where a node keeps the payments of its mempool, one key each (this prefix
/// and the txid in hex, the encoded transaction): a restart, or a window
/// closed by mistake, does not drop the payments that were waiting.
const MEMPOOL_KEY: &str = "quantic:stark:mempool:";

fn mempool_key(txid: &[u8; 32]) -> String {
    format!("{MEMPOOL_KEY}{}", hex::encode(txid))
}

/// A transfer whose proof verified: [`Transaction::verify`], the costly part
/// of [`rules::check_transfer`] (~130 ms of a core, the same for a forged
/// proof of the right shape). A node verifies it with none of its locks held
/// and then hands it to [`Mempool::insert_proved`], which runs the cheap
/// checks again on the tip of that moment. The proof does not depend on the
/// tip; only the proof version a block accepts does, and those checks hold it.
pub struct ProvedTransfer(Transaction);

impl ProvedTransfer {
    /// `next_height`: the height of the block the payment would enter now.
    pub fn verify(tx: Transaction, network: u8, next_height: u32) -> Result<Self, String> {
        tx.verify(network, next_height).map_err(err)?;
        Ok(Self(tx))
    }
}

/// Bounded mempool with proof validation, conflicting-spend rejection and
/// revalidation against the canonical state after a tip change/reorganization.
#[derive(Default)]
pub struct Mempool {
    transactions: BTreeMap<[u8; 32], Transaction>,
    bytes: usize,
    /// Where it keeps each payment while it holds it ([`Mempool::restore`]).
    /// None: in memory only (a wallet's local pool, most tests).
    store: Option<Arc<RocksDbStorage>>,
}

/// What [`Mempool::restore`] found on disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// Payments back in the pool.
    pub kept: usize,
    /// Payments the chain no longer takes (mined meanwhile, spent, their
    /// anchor too old) or that could not be read: deleted.
    pub dropped: usize,
}

impl Mempool {
    /// A pool that keeps its payments in `storage`, holding again those a
    /// previous run left there that `state` (the tip's ledger) still takes.
    /// Each one is checked as when it first came, proof included.
    pub fn restore(
        storage: Arc<RocksDbStorage>,
        state: &impl LedgerState,
    ) -> Result<(Self, Restored), String> {
        let mut pool = Self::default();
        let mut restored = Restored::default();
        let mut stale = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = storage
                .raw_with_prefix(MEMPOOL_KEY, after.as_deref(), 64)
                .map_err(err)?;
            let Some((last, _)) = page.last() else {
                break;
            };
            after = Some(last.clone());
            for (key, bytes) in page {
                let admitted = Transaction::decode(&bytes).map_err(err).and_then(|tx| {
                    if mempool_key(&tx.txid()) != key {
                        return Err("stored under another txid".into());
                    }
                    pool.insert(state, tx)
                });
                match admitted {
                    Ok(()) => restored.kept += 1,
                    Err(_) => {
                        restored.dropped += 1;
                        stale.push(key);
                    }
                }
            }
        }
        let stale: Vec<&str> = stale.iter().map(String::as_str).collect();
        storage.write_raw_batch(&[], &stale).map_err(err)?;
        pool.store = Some(storage);
        Ok((pool, restored))
    }
    pub fn len(&self) -> usize {
        self.transactions.len()
    }
    pub fn is_empty(&self) -> bool {
        self.transactions.is_empty()
    }
    pub fn contains(&self, txid: &[u8; 32]) -> bool {
        self.transactions.contains_key(txid)
    }
    /// The txids it holds, at most `limit`: what a peer asks with `MEMPOOL`.
    pub fn txids(&self, limit: usize) -> Vec<[u8; 32]> {
        self.transactions.keys().take(limit).copied().collect()
    }
    pub fn get(&self, txid: &[u8; 32]) -> Option<&Transaction> {
        self.transactions.get(txid)
    }
    /// Every check of [`Self::insert`] against this pool and `state`, the
    /// proof aside: whether a payment is worth verifying at all. Cheap (no
    /// proof), so a node runs it under its locks and verifies the proof
    /// outside them ([`ProvedTransfer`]).
    pub fn precheck(&self, state: &impl LedgerState, tx: &Transaction) -> Result<(), String> {
        let size = tx.encode().map_err(err)?.len();
        if self.transactions.contains_key(&tx.txid()) {
            return Err("already in mempool".into());
        }
        if self.bytes.saturating_add(size) > MEMPOOL_BYTES {
            return Err("STARK mempool full".into());
        }
        if self.transactions.values().any(|other| {
            other
                .statement
                .nullifiers
                .iter()
                .any(|nf| tx.statement.nullifiers.contains(nf))
        }) {
            return Err("conflicting mempool nullifier".into());
        }
        rules::check_transfer_unproved(state, tx).map_err(err)
    }

    pub fn insert(&mut self, state: &impl LedgerState, tx: Transaction) -> Result<(), String> {
        self.precheck(state, &tx)?;
        rules::check_transfer(state, &tx).map_err(err)?;
        self.keep(tx)
    }

    /// [`Self::insert`] of a payment whose proof was verified outside the
    /// pool's lock: every other check runs again here, under it, against
    /// `state` (the tip now), so whatever changed while the proof was being
    /// checked (a block that spent a nullifier, an anchor out of the window,
    /// another payment of the same note that got in first) is caught.
    pub fn insert_proved(
        &mut self,
        state: &impl LedgerState,
        proved: ProvedTransfer,
    ) -> Result<(), String> {
        self.precheck(state, &proved.0)?;
        self.keep(proved.0)
    }

    /// Caller checked `tx` against this pool and the tip, proof included.
    fn keep(&mut self, tx: Transaction) -> Result<(), String> {
        let encoded = tx.encode().map_err(err)?;
        let size = encoded.len();
        let txid = tx.txid();
        // On disk before it is in the pool: a payment the node accepted is
        // one a restart keeps.
        if let Some(store) = &self.store {
            store
                .put_raw(&mempool_key(&txid), encoded)
                .map_err(|e| format!("STARK mempool storage: {e}"))?;
        }
        self.bytes += size;
        self.transactions.insert(txid, tx);
        Ok(())
    }
    /// After a tip change or a reorganization: drops what the new tip no
    /// longer takes (a nullifier a block spent, an anchor out of the window, a
    /// proof version the next block refuses) without verifying any proof
    /// again. Each proof was verified when its payment came in
    /// ([`Self::insert`], [`Self::restore`]) and does not depend on the tip;
    /// verifying all of them here kept a node with a full mempool locked for
    /// tens of seconds at every block.
    pub fn revalidate(&mut self, state: &impl LedgerState) {
        let mut gone = Vec::new();
        self.transactions.retain(|txid, tx| {
            let keep = rules::check_transfer_unproved(state, tx).is_ok();
            if !keep {
                gone.push(mempool_key(txid));
            }
            keep
        });
        self.bytes = self
            .transactions
            .values()
            .map(|t| t.encode().map(|v| v.len()).unwrap_or(0))
            .sum();
        if let Some(store) = &self.store {
            let gone: Vec<&str> = gone.iter().map(String::as_str).collect();
            // A key left behind by a failed write is judged again at the
            // next start, and dropped then.
            let _ = store.write_raw_batch(&[], &gone);
        }
    }
    pub fn select(&self) -> Vec<Transaction> {
        let mut size = 0usize;
        self.transactions
            .values()
            .filter(|tx| {
                let n = tx.encode().map(|b| b.len()).unwrap_or(MAX_BLOCK_BYTES);
                // Leave room for the coinbase (small: it carries no proof).
                if size + n > MAX_BLOCK_BYTES - 64 * 1024 {
                    return false;
                }
                size += n;
                true
            })
            .take(MAX_BLOCK_TRANSACTIONS)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::chain::apply_block;
    use protocol::{
        ledger::{ATOMS, PREMINE},
        model::Input,
        transaction::{transfer, Payment},
        wallet::Account,
    };
    const P: Profile = Profile::REGTEST;
    const CHAIN: &str = P.chain_id;

    #[test]
    fn a_restart_keeps_the_waiting_payments_and_drops_the_mined_ones() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(RocksDbStorage::new(dir.path()).unwrap());
        let alice = Account::from_seed(&[7; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[8; 32], 3, 0).unwrap();
        let genesis = mine(&db, P, &P.genesis_parent(), &alice.address(), vec![], 1_700_000_000).unwrap();
        apply_block(&db, CHAIN, &genesis).unwrap();
        let ledger = full_ledger(&db, P, &genesis).unwrap();
        let cb = decode(&genesis).unwrap().remove(0);
        let (note, _) = alice
            .receive(cb.statement.commitments[0], &cb.envelopes[0])
            .unwrap();
        let payment = transfer(
            &alice,
            ledger.tree.root(),
            vec![Input {
                key: alice.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(bob.address(), ATOMS),
                Payment::new(alice.address(), PREMINE - ATOMS - 200),
            ],
            200,
            zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
        )
        .unwrap();
        let key = mempool_key(&payment.txid());
        let on_tip = |tip: &Block| branch(&db, P, tip).unwrap();

        // Nothing on disk yet: an empty pool, which keeps what it takes.
        let (mut pool, restored) = Mempool::restore(db.clone(), &on_tip(&genesis)).unwrap();
        assert_eq!(restored, Restored::default());
        pool.insert(&on_tip(&genesis), payment.clone()).unwrap();
        assert_eq!(db.get_raw(&key).unwrap().unwrap(), payment.encode().unwrap());
        // A payment it refuses is not kept.
        assert!(pool.insert(&on_tip(&genesis), payment.clone()).is_err());
        assert_eq!(db.raw_with_prefix(MEMPOOL_KEY, None, 10).unwrap().len(), 1);
        drop(pool);

        // A restart: the payment is waiting again, ready for the next block.
        let (mut pool, restored) = Mempool::restore(db.clone(), &on_tip(&genesis)).unwrap();
        assert_eq!(restored, Restored { kept: 1, dropped: 0 });
        let waiting: Vec<_> = pool.select().iter().map(Transaction::txid).collect();
        assert_eq!(waiting, vec![payment.txid()]);

        // Mined: the pool forgets it, on disk too.
        let paid = mine(&db, P, &genesis, &bob.address(), pool.select(), 1_700_000_120).unwrap();
        apply_block(&db, CHAIN, &paid).unwrap();
        pool.revalidate(&on_tip(&paid));
        assert!(pool.is_empty());
        assert!(db.get_raw(&key).unwrap().is_none());

        // What a node left behind (it stopped before the block came) and an
        // unreadable leftover are dropped at the next start.
        db.put_raw(&key, payment.encode().unwrap()).unwrap();
        db.put_raw(&format!("{MEMPOOL_KEY}{}", "00".repeat(32)), vec![1, 2, 3])
            .unwrap();
        let (pool, restored) = Mempool::restore(db.clone(), &on_tip(&paid)).unwrap();
        assert_eq!(restored, Restored { kept: 0, dropped: 2 });
        assert!(pool.is_empty());
        assert!(db.raw_with_prefix(MEMPOOL_KEY, None, 10).unwrap().is_empty());
    }

    /// Bug bounty 021 (26/12/2026): a block with a good proof of work and an
    /// invalid state is verified once, not every time it is sent. The honest
    /// block with the very same transactions is another block.
    #[test]
    fn a_refused_body_is_verified_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[21; 32], 3, 0).unwrap();
        let genesis = mine(&db, P, &P.genesis_parent(), &alice.address(), vec![], 1_700_000_000).unwrap();
        apply_block(&db, CHAIN, &genesis).unwrap();
        let ledger = full_ledger(&db, P, &genesis).unwrap();
        let cb = decode(&genesis).unwrap().remove(0);
        let (note, _) = alice.receive(cb.statement.commitments[0], &cb.envelopes[0]).unwrap();
        let payment = transfer(
            &alice,
            ledger.tree.root(),
            vec![Input {
                key: alice.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(alice.address(), ATOMS),
                Payment::new(alice.address(), PREMINE - ATOMS - 200),
            ],
            200,
            zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
        )
        .unwrap();
        let good = mine(&db, P, &genesis, &alice.address(), vec![payment], 1_700_000_120).unwrap();
        let mut bad = good.clone();
        let last = if bad.header.state_root.ends_with('0') { '1' } else { '0' };
        bad.header.state_root.pop();
        bad.header.state_root.push(last);
        let target = super::super::compact_target_for_child(&db, CHAIN, &genesis).unwrap();
        super::super::solve_pow(CHAIN, &mut bad, target).unwrap();

        assert!(!refused_lately(P, &bad));
        let start = Instant::now();
        let first = apply_block(&db, CHAIN, &bad).unwrap_err().to_string();
        let verified = start.elapsed();
        assert!(first.contains("STARK state commitment"), "{first}");
        assert!(refused_lately(P, &bad));
        let start = Instant::now();
        let again = apply_block(&db, CHAIN, &bad).unwrap_err().to_string();
        eprintln!("021: the refused block took {verified:?}, and sent again {:?}", start.elapsed());
        assert!(again.contains(REFUSED_LATELY), "{again}");

        // Neither the same transactions in the honest block nor any other
        // block is taken for it, and it is forgotten after a while.
        assert!(!refused_lately(P, &good));
        apply_block(&db, CHAIN, &good).unwrap();
        assert!(!refused_lately(Profile::TESTNET, &bad));
        assert!(!refused_at(P, &bad, Instant::now() + REFUSED_FOR));
    }

    #[test]
    fn real_node_import_reorg_and_restart_with_private_stark_payments() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[7; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[8; 32], 3, 0).unwrap();
        let genesis = mine(
            &db,
            P,
            &P.genesis_parent(),
            &alice.address(),
            vec![],
            1_700_000_000,
        )
        .unwrap();
        apply_block(&db, CHAIN, &genesis).unwrap();
        let ledger = full_ledger(&db, P, &genesis).unwrap();
        let cb = decode(&genesis).unwrap().remove(0);
        let (note, _) = alice
            .receive(cb.statement.commitments[0], &cb.envelopes[0])
            .unwrap();
        let payment = transfer(
            &alice,
            ledger.tree.root(),
            vec![Input {
                key: alice.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(bob.address(), ATOMS),
                Payment::new(alice.address(), PREMINE - ATOMS - 200),
            ],
            200,
            zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
        )
        .unwrap();
        let mut pool = Mempool::default();
        let tip = branch(&db, P, &genesis).unwrap();
        pool.insert(&tip, payment.clone()).unwrap();
        assert!(pool.insert(&tip, payment.clone()).is_err());
        let paid = mine(&db, P, &genesis, &bob.address(), pool.select(), 1_700_000_120).unwrap();
        apply_block(&db, CHAIN, &paid).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), paid.header.hash);
        pool.revalidate(&branch(&db, P, &paid).unwrap());
        assert!(pool.select().is_empty());
        // A longer competing branch detaches the payment, restoring spendability.
        let side = mine(&db, P, &genesis, &alice.address(), vec![], 1_700_000_121).unwrap();
        // Misma altura que el pago: queda guardado, pero no desplaza la punta.
        let tied = apply_block(&db, CHAIN, &side);
        assert!(matches!(
            tied,
            Err(crate::state::chain::ChainError::SideBranchNotHeavier { .. })
        ));
        let longer = mine(&db, P, &side, &alice.address(), vec![], 1_700_000_240).unwrap();
        apply_block(&db, CHAIN, &longer).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), longer.header.hash);
        let restored = branch(&db, P, &longer).unwrap();
        pool.insert(&restored, payment.clone()).unwrap();
        let paid_again = mine(&db, P, &longer, &bob.address(), pool.select(), 1_700_000_360).unwrap();
        apply_block(&db, CHAIN, &paid_again).unwrap();
        assert!(rules::check_transfer(&branch(&db, P, &paid_again).unwrap(), &payment).is_err());
        let mut wrong = mine(&db, P, &paid_again, &alice.address(), vec![], 1_700_000_480).unwrap();
        wrong.header.state_root.push('0');
        let target = super::super::compact_target_for_child(&db, CHAIN, &paid_again).unwrap();
        super::super::solve_pow(CHAIN, &mut wrong, target).unwrap();
        assert!(apply_block(&db, CHAIN, &wrong).is_err());
        drop(db);
        let db = RocksDbStorage::new(dir.path()).unwrap();
        assert_eq!(db.get_chain_height().unwrap(), 4);
        assert_eq!(
            branch(&db, P, &paid_again).unwrap().state().issued,
            PREMINE + 36 * ATOMS
        );
        // The published v1 testnet cannot import a block of this separate chain.
        let foreign_dir = tempfile::tempdir().unwrap();
        let foreign = RocksDbStorage::new(foreign_dir.path()).unwrap();
        assert!(apply_block(
            &foreign,
            crate::economics::QUANTIC_TESTNET_CHAIN_ID,
            &genesis
        )
        .is_err());
    }

    /// A reward split by weight: rounded down, the rest to the first share,
    /// and a share that comes to nothing waits for a later block.
    #[test]
    fn a_reward_is_split_by_weight() {
        let to = |seed: u8| Account::from_seed(&[seed; 32], 3, 0).unwrap().address();
        let values = |reward, weights: &[u64]| {
            let shares: Vec<_> = weights
                .iter()
                .enumerate()
                .map(|(i, weight)| (to(40 + i as u8), *weight))
                .collect();
            split_reward(reward, &shares)
                .unwrap()
                .iter()
                .map(|payment| payment.value)
                .collect::<Vec<_>>()
        };
        assert_eq!(values(12 * ATOMS, &[3, 1]), vec![9 * ATOMS, 3 * ATOMS]);
        assert_eq!(values(10, &[1, 1, 1]), vec![4, 3, 3]);
        assert_eq!(values(1, &[1, 1, 1]), vec![1]);
        assert_eq!(values(10, &[0, 1]), vec![10]);
        assert_eq!(values(0, &[1, 1]), vec![0]);
        assert_eq!(values(u64::MAX, &[u64::MAX, u64::MAX]).iter().sum::<u64>(), u64::MAX);
        assert!(split_reward(10, &[]).is_err());
        assert!(split_reward(10, &[(to(40), 0)]).is_err());
    }

    /// From the network upgrade on, a node mines a block whose reward
    /// several miners share, another node imports it, and each share is in
    /// the ledger a wallet rebuilds. Before it, no template pays two.
    #[test]
    fn a_block_shared_by_several_miners_from_the_upgrade_on() {
        let (a_dir, b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let a = RocksDbStorage::new(a_dir.path()).unwrap();
        let b = RocksDbStorage::new(b_dir.path()).unwrap();
        let alice = Account::from_seed(&[31; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[32; 32], 3, 0).unwrap();
        let carol = Account::from_seed(&[33; 32], 3, 0).unwrap();
        let shares = [(bob.address(), 3), (carol.address(), 1)];
        let upgrade = zoka_pq_pool::ledger::REGTEST_COINBASE_OUTPUTS_HEIGHT;
        let both = |block: &Block| {
            apply_block(&a, CHAIN, block).unwrap();
            apply_block(&b, CHAIN, block).unwrap();
        };
        let mut tip = P.genesis_parent();
        let mut time = 1_700_000_000;
        while tip.header.block_height + 1 < u64::from(upgrade) {
            if tip.header.block_height > 0 {
                let refused = template_paying(&a, P, &tip, &shares, vec![], time).unwrap_err();
                assert!(refused.contains("at most 1 address"), "{refused}");
            }
            let block = mine(&a, P, &tip, &alice.address(), vec![], time).unwrap();
            both(&block);
            (tip, time) = (block, time + 120);
        }

        let mut shared = template_paying(&a, P, &tip, &shares, vec![], time).unwrap();
        let target = super::super::compact_target_for_child(&a, CHAIN, &tip).unwrap();
        super::super::solve_pow(CHAIN, &mut shared, target).unwrap();
        both(&shared);
        assert_eq!(b.get_last_block_hash().unwrap(), shared.header.hash);
        let cb = decode(&shared).unwrap().remove(0);
        let values: Vec<u64> = cb.openings.iter().map(|opening| opening.value).collect();
        assert_eq!(values, vec![9 * ATOMS, 3 * ATOMS]);
        for (index, (miner, value)) in [(&bob, 9 * ATOMS), (&carol, 3 * ATOMS)].into_iter().enumerate() {
            let (note, _) = miner
                .receive(cb.statement.commitments[index], &cb.envelopes[index])
                .unwrap();
            assert_eq!(note.value, value);
        }

        // Regtest rewards wait two blocks; then both shares are in the tree.
        (tip, time) = (shared, time + 120);
        for _ in 0..2 {
            let block = mine(&a, P, &tip, &alice.address(), vec![], time).unwrap();
            both(&block);
            (tip, time) = (block, time + 120);
        }
        let ledger = full_ledger(&b, P, &tip).unwrap();
        let held: Vec<_> = (0..ledger.tree.len() as u32)
            .filter_map(|i| ledger.tree.commitment(i))
            .collect();
        assert!(cb.statement.commitments.iter().all(|cm| held.contains(cm)));
        assert_eq!(
            branch(&b, P, &tip).unwrap().state().issued,
            PREMINE + u64::from(upgrade + 1) * 12 * ATOMS
        );
    }

    // The compact state answers "spent on this branch?" without a full
    // ledger: a nullifier spent on the canonical chain after the fork point
    // is still spendable on the side branch, never twice on the same branch.
    #[test]
    fn side_branches_see_their_own_spends_and_records_stay_small() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[17; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[18; 32], 3, 0).unwrap();
        let genesis = mine(&db, P, &P.genesis_parent(), &alice.address(), vec![], 1_700_000_000).unwrap();
        apply_block(&db, CHAIN, &genesis).unwrap();
        let ledger = full_ledger(&db, P, &genesis).unwrap();
        let cb = decode(&genesis).unwrap().remove(0);
        let (note, _) = alice
            .receive(cb.statement.commitments[0], &cb.envelopes[0])
            .unwrap();
        let payment = transfer(
            &alice,
            ledger.tree.root(),
            vec![Input {
                key: alice.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(bob.address(), ATOMS),
                Payment::new(alice.address(), PREMINE - ATOMS - 200),
            ],
            200,
            zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
        )
        .unwrap();
        let canonical = mine(&db, P, &genesis, &bob.address(), vec![payment.clone()], 1_700_000_120).unwrap();
        apply_block(&db, CHAIN, &canonical).unwrap();
        assert!(mine(&db, P, &canonical, &bob.address(), vec![payment.clone()], 1_700_000_240).is_err());

        // Side branch: an empty block, then the same payment, then a reorg.
        let side = mine(&db, P, &genesis, &alice.address(), vec![], 1_700_000_121).unwrap();
        assert!(apply_block(&db, CHAIN, &side).is_err(), "tied: stored, not canonical");
        let side_paid = mine(&db, P, &side, &bob.address(), vec![payment.clone()], 1_700_000_241).unwrap();
        apply_block(&db, CHAIN, &side_paid).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), side_paid.header.hash);
        assert!(mine(&db, P, &side_paid, &bob.address(), vec![payment.clone()], 1_700_000_361).is_err());
        // The old canonical block is now a side branch that spent it too.
        assert!(mine(&db, P, &canonical, &bob.address(), vec![payment.clone()], 1_700_000_362).is_err());
        let state = branch(&db, P, &side_paid).unwrap();
        assert_eq!(state.state().height, 3);
        assert_eq!(state.state().issued, PREMINE + 2 * 12 * ATOMS);
        let full = full_ledger(&db, P, &side_paid).unwrap();
        assert_eq!(full.tree.root(), state.state().root);
        assert_eq!(full.tree.len(), state.state().notes);

        // A record is a few hundred bytes, not a copy of the ledger.
        let record = db
            .get_raw(&format!("{RECORD_KEY}{}", side_paid.header.hash))
            .unwrap()
            .unwrap();
        assert!(record.len() < 4096, "{} bytes", record.len());
        let empty_block = serde_json::to_vec(&side).unwrap().len();
        assert!(empty_block < 64 * 1024, "{empty_block} bytes");
    }

    #[test]
    fn profiles_keep_testnet_and_regtest_chains_apart() {
        assert_eq!(Profile::for_chain(CHAIN), Some(P));
        assert_eq!(Profile::named("testnet").unwrap(), Profile::TESTNET);
        assert_eq!(Profile::named("mainnet").unwrap(), Profile::MAINNET);
        assert!(Profile::named("zenith").is_err());
        assert!(!P.xmrig_compatible());
        assert!(Profile::TESTNET.xmrig_compatible());
        assert_eq!(Profile::TESTNET.pow_algorithm(), "zoka-randomx-v1");
        assert_ne!(P.genesis_parent().header.hash, Profile::TESTNET.genesis_parent().header.hash);

        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        // The launched testnet takes only its own block 1; its rules are
        // checked here with the same profile before the genesis was fixed.
        let testnet = Profile {
            genesis: None,
            ..Profile::TESTNET
        };
        let parent = testnet.genesis_parent();
        let local = Account::from_seed(&[5; 32], 3, 0).unwrap().address();
        let err = template(&db, testnet, &parent, &local, vec![], 1_700_000_000)
            .err()
            .unwrap();
        assert!(err.contains("testnet v2 address"), "{err}");
        let miner = Account::from_seed(&[5; 32], 2, 0).unwrap().address();
        assert!(miner.encode().unwrap().starts_with("zqtest2"));
        let block = template(&db, testnet, &parent, &miner, vec![], 1_700_000_000).unwrap();
        // Body, state commitment and reward rules hold under its own profile
        // (PoW is the importer's job), and under no other.
        validate(&db, testnet, &block, &parent).unwrap();
        assert!(validate(&db, P, &block, &parent).is_err());
        let launched = Profile {
            genesis: Some("00"),
            ..testnet
        };
        let err = validate(&db, launched, &block, &parent).err().unwrap();
        assert!(err.contains("genesis"), "{err}");
        // The v3 testnet is launched (11/11/2026): another block 1 is not its
        // genesis.
        assert_eq!(
            Profile::TESTNET.genesis,
            Some("397714b6a79d7988944bb71e5b869bffadcc7ea4031e323ea4e547a4acace94f")
        );
        assert!(Profile::TESTNET.chain_id.ends_with("-v3"));
        let err = validate(&db, Profile::TESTNET, &block, &parent).err().unwrap();
        assert!(err.contains("genesis"), "{err}");
    }

    /// The mainnet is a chain of its own: its id, network byte, addresses,
    /// blocks and API port are not the testnet's, and its block 1 pays the
    /// premine to the address it is given.
    #[test]
    fn the_mainnet_is_its_own_chain() {
        assert_eq!(Profile::for_chain("zoka-quantic-mainnet"), Some(Profile::MAINNET));
        assert_eq!(Profile::MAINNET.network, 1);
        assert!(Profile::MAINNET.is_public() && Profile::TESTNET.is_public() && !P.is_public());
        assert!(Profile::MAINNET.xmrig_compatible());
        assert_eq!(Profile::MAINNET.pow_algorithm(), "zoka-randomx-v1");
        // RandomX keyed by the chain: work done for one chain is not work
        // for the other, at any height.
        for height in [1, 2, 10_000] {
            assert_ne!(
                crate::mining::pow::epoch_seed(Profile::MAINNET.chain_id, height),
                crate::mining::pow::epoch_seed(Profile::TESTNET.chain_id, height)
            );
        }
        assert_eq!(Profile::MAINNET.is_pre_genesis_mainnet(), Profile::MAINNET.genesis.is_none());
        assert!(!Profile::TESTNET.is_pre_genesis_mainnet() && !P.is_pre_genesis_mainnet());
        assert_ne!(Profile::MAINNET.default_api(), Profile::TESTNET.default_api());
        assert_ne!(
            Profile::MAINNET.genesis_parent().header.hash,
            Profile::TESTNET.genesis_parent().header.hash
        );
        let ids: BTreeSet<_> = Profile::ALL.iter().map(|p| p.chain_id).collect();
        let networks: BTreeSet<_> = Profile::ALL.iter().map(|p| p.network).collect();
        assert_eq!((ids.len(), networks.len()), (Profile::ALL.len(), Profile::ALL.len()));

        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        // The rules as they will be on launch day, before the hash is fixed.
        let mainnet = Profile {
            genesis: None,
            ..Profile::MAINNET
        };
        let testnet = Profile {
            genesis: None,
            ..Profile::TESTNET
        };
        let cold = Account::from_seed(&[6; 32], 1, 0).unwrap();
        assert!(cold.address().encode().unwrap().starts_with("ZQKEY"));
        let tester = Account::from_seed(&[6; 32], 2, 0).unwrap();
        assert!(tester.address().encode().unwrap().starts_with("zqtest2"));
        // Each chain pays only its own addresses...
        let parent = mainnet.genesis_parent();
        let test_parent = testnet.genesis_parent();
        assert!(template(&db, mainnet, &parent, &tester.address(), vec![], 1_700_000_000).is_err());
        assert!(template(&db, testnet, &test_parent, &cold.address(), vec![], 1_700_000_000).is_err());
        // ...and takes only its own blocks.
        let block = template(&db, mainnet, &parent, &cold.address(), vec![], 1_700_000_000).unwrap();
        validate(&db, mainnet, &block, &parent).unwrap();
        assert!(validate(&db, testnet, &block, &parent).is_err());
        let test_block =
            template(&db, testnet, &test_parent, &tester.address(), vec![], 1_700_000_000).unwrap();
        assert!(validate(&db, mainnet, &test_block, &test_parent).is_err());
        assert_ne!(block.header.prev_hash, test_block.header.prev_hash);
        // Block 1 is the premine, to the cold address and nobody else.
        let txs = decode(&block).unwrap();
        assert_eq!(txs.len(), 1);
        let (note, _) = cold
            .receive(txs[0].statement.commitments[0], &txs[0].envelopes[0])
            .unwrap();
        assert_eq!(note.value, PREMINE);
        assert!(tester
            .receive(txs[0].statement.commitments[0], &txs[0].envelopes[0])
            .is_err());
        // Once its hash is fixed, no other block 1 is the mainnet's.
        let launched = Profile {
            genesis: Some("00"),
            ..mainnet
        };
        let err = validate(&db, launched, &block, &parent).err().unwrap();
        assert!(err.contains("genesis"), "{err}");
    }

    /// The mainnet's ASERT counts from block 2: a genesis made days before
    /// the launch does not make the first blocks cheap. Until block 2 and for
    /// its child the target is the starting one, whatever the clock says.
    #[test]
    fn the_mainnet_difficulty_starts_at_block_2() {
        use super::super::difficulty::{
            asert_target, halflife_secs, initial_difficulty_bits, target_for_bits,
        };
        use zoka_quantic::Network;
        let mainnet = Profile::MAINNET.chain_id;
        let halflife = halflife_secs(Network::Mainnet);
        assert_eq!(super::super::asert_anchor_height(Network::Mainnet), 2);
        assert_eq!(super::super::asert_anchor_height(Network::Testnet), 1);
        let initial = target_for_bits(initial_difficulty_bits(Network::Mainnet));
        let at = |height: u64, timestamp: u64| {
            let mut block = Profile::MAINNET.genesis_parent();
            block.header.block_height = height;
            block.header.timestamp = timestamp;
            block
        };
        let genesis_time = 1_700_000_000;
        let launch = genesis_time + 3 * 86_400;
        let target = |parent: &Block, anchor: u64| {
            super::super::target_for_child_after(mainnet, parent, anchor).unwrap()
        };
        // Block 1 and block 2: the starting target.
        assert_eq!(target(&Profile::MAINNET.genesis_parent(), 0), initial);
        assert_eq!(target(&at(1, genesis_time), 0), initial);
        // Block 3, three days after the genesis: still the starting target
        // (anchored on the testnet's rule it would be the easiest one).
        assert_eq!(target(&at(2, launch), launch), initial);
        assert_eq!(
            asert_target(&initial, launch as i64 - genesis_time as i64, 1, halflife),
            super::super::difficulty::max_target()
        );
        // From there on, ASERT from block 2: on schedule it stays, ahead of
        // it the target falls (harder), behind it the target rises (easier).
        assert_eq!(target(&at(12, launch + 1_200), launch), initial);
        assert!(target(&at(12, launch + 600), launch) < initial);
        assert!(target(&at(12, launch + 7_200), launch) > initial);
        assert_eq!(
            target(&at(12, launch + 600), launch),
            asert_target(&initial, 600, 10, halflife)
        );
        // The mainnet's half-life is 30 minutes: half an hour ahead of
        // schedule doubles the difficulty.
        assert_eq!(
            target(&at(12, launch + 1_200 - 1_800), launch),
            &initial >> 1usize
        );
    }

    /// The mainnet opens at a time fixed with its genesis. Whoever mines
    /// block 2 cannot date it back to the genesis, which would anchor the
    /// ASERT days behind the clock and make the first thousands of blocks
    /// cheap: no block after the genesis is dated before the opening, and the
    /// ASERT starts there, on schedule.
    #[test]
    fn no_mainnet_block_is_dated_before_its_opening() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let genesis_time = 1_700_000_000;
        let opening = genesis_time + 3 * 86_400;
        let mainnet = Profile {
            genesis: None,
            opening: Some(opening),
            ..Profile::MAINNET
        };
        assert_eq!(mainnet.opening_time(), Some(opening));
        let cold = Account::from_seed(&[6; 32], 1, 0).unwrap();
        let miner = Account::from_seed(&[9; 32], 1, 0).unwrap();
        // Block 1, the premine, is made days before the opening.
        let parent = mainnet.genesis_parent();
        let genesis = template(&db, mainnet, &parent, &cold.address(), vec![], genesis_time).unwrap();
        assert_eq!(genesis.header.timestamp, genesis_time);
        let validated = validate(&db, mainnet, &genesis, &parent).unwrap();
        store(&db, &genesis, &validated).unwrap();

        // Until 30 min before the opening (the most a mainnet block may lead
        // the clock) there is no block 2 to mine...
        let max_future = super::super::max_future_secs_for_chain(mainnet.chain_id);
        assert_eq!(max_future, 30 * 60);
        let paused = template(&db, mainnet, &genesis, &miner.address(), vec![], opening - max_future - 1)
            .unwrap_err();
        assert!(paused.contains("mining paused"), "{paused}");
        // ...and from then on the template is dated at the opening at least.
        let block2 =
            template(&db, mainnet, &genesis, &miner.address(), vec![], opening - max_future).unwrap();
        assert_eq!(block2.header.timestamp, opening);
        let later = template(&db, mainnet, &genesis, &miner.address(), vec![], opening + 90).unwrap();
        assert_eq!(later.header.timestamp, opening + 90);

        // A block 2 dated back, to the genesis or to a second before the
        // opening, is refused; the one at the opening passes.
        let dated = |time: u64| {
            let mut block = block2.clone();
            block.header.timestamp = time;
            block.header.hash = block.compute_hash();
            block
        };
        for time in [genesis_time + 1, opening - 1] {
            let refused = validate(&db, mainnet, &dated(time), &genesis).err().unwrap();
            assert!(refused.contains("before the mainnet opens"), "{refused}");
        }
        let validated = validate(&db, mainnet, &block2, &genesis).unwrap();
        // The same block 2 dated back is valid without the rule: the attack
        // it closes.
        let unruled = Profile {
            genesis: Some("unused"),
            opening: None,
            ..mainnet
        };
        assert_eq!(unruled.opening_time(), None);
        validate(&db, unruled, &dated(genesis_time + 1), &genesis).unwrap();

        // The ASERT is anchored on block 2, at the opening, and its child
        // keeps the starting target.
        store(&db, &block2, &validated).unwrap();
        assert_eq!(
            super::super::anchor_time_for_new_block(&db, 1, &block2).unwrap(),
            Some(opening)
        );
        let initial = super::super::difficulty::target_for_bits(
            super::super::difficulty::initial_difficulty_bits(zoka_quantic::Network::Mainnet),
        );
        assert_eq!(
            super::super::target_for_child(&db, mainnet.chain_id, &block2).unwrap(),
            initial
        );
        // A block 3 before the opening is refused too.
        let block3 = template(&db, mainnet, &block2, &miner.address(), vec![], opening + 120).unwrap();
        let mut early3 = block3.clone();
        early3.header.timestamp = opening - 1;
        early3.header.hash = early3.compute_hash();
        assert!(validate(&db, mainnet, &early3, &block2).is_err());
        validate(&db, mainnet, &block3, &block2).unwrap();
    }

    /// A mainnet block may lead the validating node's clock by 30 minutes,
    /// its ASERT half-life: dated further ahead it would make its child more
    /// than twice as cheap. The testnet keeps the 2 h it launched with.
    #[test]
    fn a_mainnet_block_leads_the_clock_by_30_minutes_at_most() {
        use super::super::{max_future_secs_for_chain, now_secs};
        assert_eq!(
            max_future_secs_for_chain(Profile::MAINNET.chain_id),
            30 * 60
        );
        assert_eq!(
            max_future_secs_for_chain(Profile::TESTNET.chain_id),
            2 * 60 * 60
        );
        let mainnet = Profile {
            genesis: None,
            opening: None,
            ..Profile::MAINNET
        };
        let testnet = Profile {
            genesis: None,
            ..Profile::TESTNET
        };
        for (profile, limit) in [(mainnet, 30 * 60), (testnet, 2 * 60 * 60)] {
            let dir = tempfile::tempdir().unwrap();
            let db = RocksDbStorage::new(dir.path()).unwrap();
            let miner = Account::from_seed(&[9; 32], profile.network, 0).unwrap();
            let parent = profile.genesis_parent();
            let genesis = template(
                &db,
                profile,
                &parent,
                &miner.address(),
                vec![],
                1_700_000_000,
            )
            .unwrap();
            let validated = validate(&db, profile, &genesis, &parent).unwrap();
            store(&db, &genesis, &validated).unwrap();
            // A minute of margin either way, for the clock moving meanwhile.
            let within = template(
                &db,
                profile,
                &genesis,
                &miner.address(),
                vec![],
                now_secs() + limit - 60,
            )
            .unwrap();
            validate(&db, profile, &within, &genesis).unwrap();
            let ahead = template(
                &db,
                profile,
                &genesis,
                &miner.address(),
                vec![],
                now_secs() + limit + 60,
            )
            .unwrap();
            let refused = validate(&db, profile, &ahead, &genesis).err().unwrap();
            assert!(refused.contains("timestamp"), "{} {refused}", profile.name);
        }
    }

    /// The opening is fixed with the genesis, never one without the other.
    /// Before the genesis a rehearsal sets it with a variable that a
    /// launched mainnet ignores, and the other chains have none.
    #[test]
    fn the_opening_comes_with_the_genesis() {
        assert_eq!(
            crate::economics::QUANTIC_PQ_MAINNET_GENESIS.is_some(),
            crate::economics::QUANTIC_PQ_MAINNET_OPENING.is_some()
        );
        // A past opening: harmless to any test that reads it meanwhile.
        std::env::set_var(MAINNET_OPENING_ENV, " 1000 ");
        let rehearsal = Profile {
            genesis: None,
            opening: None,
            ..Profile::MAINNET
        }
        .opening_time();
        let launched = Profile {
            genesis: Some("00"),
            opening: Some(5_000),
            ..Profile::MAINNET
        }
        .opening_time();
        let others = [Profile::TESTNET.opening_time(), P.opening_time()];
        std::env::remove_var(MAINNET_OPENING_ENV);
        assert_eq!(rehearsal, Some(1_000));
        assert_eq!(launched, Some(5_000));
        assert_eq!(others, [None, None]);
    }

    /// The testnet keeps the rule it launched with: ASERT from block 1, the
    /// same target as before the mainnet's anchor existed.
    #[test]
    fn the_testnet_difficulty_is_unchanged() {
        use super::super::difficulty::{asert_target, initial_difficulty_bits, target_for_bits};
        let testnet = Profile::TESTNET.chain_id;
        let initial = target_for_bits(initial_difficulty_bits(zoka_quantic::Network::Testnet));
        let genesis_time = 1_762_840_000u64;
        // The rule of the 5.1.x nodes, written out.
        let before = |height: u64, timestamp: u64| {
            if height < 1 {
                initial.clone()
            } else {
                asert_target(&initial, timestamp as i64 - genesis_time as i64, (height - 1) as i64, 3600)
            }
        };
        for (height, timestamp) in [
            (0, 0),
            (1, genesis_time),
            (2, genesis_time + 30),
            (100, genesis_time + 120 * 99),
            (10_000, genesis_time + 120 * 9_999 - 4_000),
            (18_460, genesis_time + 120 * 18_459 + 9_000),
        ] {
            let mut parent = Profile::TESTNET.genesis_parent();
            parent.header.block_height = height;
            parent.header.timestamp = timestamp;
            let now = super::super::target_for_child_after(testnet, &parent, genesis_time).unwrap();
            assert_eq!(now, before(height, timestamp), "height {height}");
        }
    }

    /// Each block's record keeps the time of its branch's ASERT anchor, so
    /// the next target is read instead of walked for; a record from before
    /// that (5.1.x) makes the node walk the branch once, to the same answer.
    #[test]
    fn the_anchor_time_is_read_from_the_tip_and_walked_for_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let miner = Account::from_seed(&[9; 32], 3, 0).unwrap().address();
        let mut parent = P.genesis_parent();
        let mut blocks = vec![];
        for step in 0..5u64 {
            let block = mine(&db, P, &parent, &miner, vec![], 1_700_000_000 + 120 * step).unwrap();
            apply_block(&db, CHAIN, &block).unwrap();
            parent = block.clone();
            blocks.push(block);
        }
        let genesis_time = blocks[0].header.timestamp;
        let meta = |block: &Block| super::super::read_meta(&db, &block.header.hash).unwrap().unwrap();
        for block in &blocks {
            assert_eq!(meta(block).anchor_time, Some(genesis_time), "block {}", block.header.block_height);
        }
        let anchor = |block: &Block| {
            super::super::branch_anchor_time(&db, 1, &block.header.hash, block.header.block_height).unwrap()
        };
        assert_eq!(anchor(&blocks[4]), Some(genesis_time));
        // Records written by 5.1.x nodes have no anchor time.
        for block in &blocks[1..] {
            let mut old = meta(block);
            old.anchor_time = None;
            db.put_raw(
                &format!("{}{}", super::super::META_KEY_PREFIX, block.header.hash),
                serde_json::to_vec(&old).unwrap(),
            )
            .unwrap();
            assert!(!String::from_utf8(serde_json::to_vec(&old).unwrap()).unwrap().contains("anchor_time"));
        }
        assert_eq!(anchor(&blocks[4]), Some(genesis_time));
        // The next block stores it again, and below the anchor there is none.
        let next = mine(&db, P, &blocks[4], &miner, vec![], 1_700_000_600).unwrap();
        apply_block(&db, CHAIN, &next).unwrap();
        assert_eq!(meta(&next).anchor_time, Some(genesis_time));
        assert_eq!(anchor(&P.genesis_parent()), None);
    }

    /// Light wallets recompute what a header commits to with
    /// `protocol::commitment`; it has to be byte for byte this consensus code.
    #[test]
    fn the_light_wallet_commitment_is_the_consensus_one() {
        use protocol::commitment;
        for seed in 0u32..20 {
            let digest = |k: u32| protocol::crypto::Digest(std::array::from_fn(|i| (seed * 7919 + k * 31 + i as u32) % 2_000_000_000));
            let state = Committed {
                network: 2 + (seed % 2) as u8,
                height: seed * 101,
                issued: u64::from(seed) * 12 * ATOMS + PREMINE,
                notes: u64::from(seed) * 3,
                root: digest(1),
                nullifiers: [seed as u8; 32],
            };
            let light = commitment::Committed {
                network: state.network,
                height: state.height,
                issued: state.issued,
                notes: state.notes,
                root: state.root,
                nullifiers: state.nullifiers,
            };
            assert_eq!(commitment::state_root(&light), state_root(&state).unwrap());
            let spent: BTreeSet<_> = (0..seed % 4).map(|k| digest(10 + k)).collect();
            assert_eq!(commitment::accumulate(&state.nullifiers, &spent), accumulate(&state.nullifiers, &spent));
        }
        let parent = P.genesis_parent();
        let mut block = parent.clone();
        block.header.prev_hash = parent.header.hash.clone();
        block.header.merkle_root = "ab".repeat(32);
        block.header.state_root = format!("{PREFIX}{}", "cd".repeat(64));
        block.header.timestamp = 1_793_686_770;
        block.header.nonce = 424_242;
        block.header.block_height = 3_518;
        assert_eq!(
            commitment::block_hash(
                &block.header.prev_hash,
                &block.header.merkle_root,
                &block.header.state_root,
                block.header.timestamp,
                block.header.nonce,
                block.header.block_height,
            ),
            block.compute_hash()
        );
        assert_eq!(commitment::STATE_PREFIX, PREFIX);
    }
}

/// Tests of the final review before the genesis
/// (`docs/REVISION-FINAL-MAINNET.md`). Each one asserts what should happen;
/// R1 to R4 failed before their fixes and stay as regression tests, with M1:
/// `cargo test --features quantic-pq --lib revision_final`.
#[cfg(test)]
mod revision_final {
    use super::*;
    use crate::checkpoint_authority::{accept_signed_checkpoint, AuthorityKeys, SignedCheckpoint};
    use crate::state::chain::{
        apply_block, apply_block_with_expected_difficulty, validate_mainnet_checkpoint_history,
        ChainError,
    };
    use protocol::wallet::Account;

    const P: Profile = Profile::REGTEST;
    const CHAIN: &str = P.chain_id;
    const T0: u64 = 1_700_000_000;

    /// Blocks 1..=`len` mined and applied on `db`, two minutes apart.
    fn chain(db: &RocksDbStorage, len: u64, to: &Address) -> Vec<Block> {
        let mut blocks: Vec<Block> = Vec::new();
        for height in 1..=len {
            let parent = blocks.last().cloned().unwrap_or_else(|| P.genesis_parent());
            let block = mine(db, P, &parent, to, vec![], T0 + 120 * height).unwrap();
            apply_block(db, CHAIN, &block).unwrap();
            blocks.push(block);
        }
        blocks
    }

    /// The latest checkpoint at `block`, accepted as a node accepts one.
    fn checkpoint_at(db: &RocksDbStorage, block: &Block) {
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let checkpoint =
            SignedCheckpoint::sign(&key, CHAIN, block.header.block_height, &block.header.hash);
        accept_signed_checkpoint(db, CHAIN, &checkpoint, &AuthorityKeys::ed25519_only(key.verifying_key()))
            .unwrap();
    }

    /// R1. A heavier branch that forks below the latest checkpoint and stays
    /// under its height used to reorganize the node below the checkpoint.
    /// ASERT lets a miner with more hashrate than the rest build such a
    /// branch (blocks dated close together are harder); here the forced
    /// difficulty that the tests use stands in for that. It is refused now.
    #[test]
    fn a_heavier_branch_below_the_checkpoint_does_not_reorganize_the_node() {
        // On the mainnet's ASERT, 20 blocks dated a second apart carry more
        // work than 24 on schedule: the honest tip with its checkpoint 3
        // blocks under it can be outweighed by a shorter branch.
        {
            use super::super::difficulty::{
                asert_target, halflife_secs, initial_difficulty_bits, target_for_bits,
                work_for_target,
            };
            use zoka_quantic::Network;
            let initial = target_for_bits(initial_difficulty_bits(Network::Mainnet));
            let halflife = halflife_secs(Network::Mainnet);
            let honest: u128 = (0..24)
                .map(|k| work_for_target(&asert_target(&initial, 120 * k, k, halflife)))
                .sum();
            let squeezed: u128 = (0..20)
                .map(|k| work_for_target(&asert_target(&initial, k, k, halflife)))
                .sum();
            assert!(squeezed > honest, "{squeezed} <= {honest}");
        }

        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[71; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[72; 32], 3, 0).unwrap().address();
        let a = chain(&db, 8, &alice);
        // The checkpoint 3 blocks under the tip, as the authority signs it.
        checkpoint_at(&db, &a[4]);
        assert_eq!(a[4].header.block_height, 5);

        // Mallory forks at block 2 with one block of more work, height 3.
        let harder = super::super::difficulty::to_compact(
            &super::super::difficulty::target_for_bits(14),
        );
        let mut b3 = template(&db, P, &a[1], &mallory, vec![], a[1].header.timestamp + 1).unwrap();
        super::super::solve_pow(CHAIN, &mut b3, harder).unwrap();
        let applied = apply_block_with_expected_difficulty(&db, CHAIN, &b3, harder);

        // Before the fix the node took it: its tip was block 3 of Mallory's
        // branch, block 5 (the checkpoint) was no longer canonical, and the
        // history check saw nothing wrong because the chain was under its
        // height. Now it is refused, unvalidated and unstored.
        let tip = db.get_last_block_hash().unwrap();
        let height = db.get_chain_height().unwrap();
        let history = validate_mainnet_checkpoint_history(&db, CHAIN);
        // And then: miners extended Mallory's branch up to block 4, and the
        // template for block 5 contradicted the checkpoint, so every node that
        // took the branch paused mining with nothing heavier to go back to.
        let halted = if tip == b3.header.hash {
            let b4 = mine(&db, P, &b3, &alice, vec![], b3.header.timestamp + 1).unwrap();
            apply_block(&db, CHAIN, &b4).unwrap();
            template(&db, P, &b4, &alice, vec![], b4.header.timestamp + 1).err()
        } else {
            None
        };
        assert!(
            applied.is_err() && tip == a[7].header.hash,
            "reorganized below the checkpoint at 5: {applied:?}, tip height {height}, \
             history check {history:?}, then block 5: {halted:?}"
        );
        assert!(
            matches!(
                applied,
                Err(ChainError::ForkBelowCheckpoint { height: 3, checkpoint_height: 5, .. })
            ),
            "{applied:?}"
        );
        assert!(!db.block_exists(&b3.header.hash).unwrap());
        history.unwrap();
    }

    /// R2. A lighter side block that forks below the latest checkpoint used
    /// to be validated and stored, though no node will ever follow it: at the
    /// minimum difficulty (12 bits on the mainnet) anyone filled a node's
    /// disk with them, and each one walked its branch down to the fork. It is
    /// refused now before validation, and not stored.
    #[test]
    fn a_side_block_below_the_checkpoint_is_refused_without_storing_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[73; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[74; 32], 3, 0).unwrap().address();
        let a = chain(&db, 8, &alice);
        checkpoint_at(&db, &a[4]);
        let b3 = mine(&db, P, &a[1], &mallory, vec![], a[1].header.timestamp + 1).unwrap();
        let applied = apply_block(&db, CHAIN, &b3);
        let stored = db.block_exists(&b3.header.hash).unwrap();
        assert!(
            !stored && !matches!(applied, Err(ChainError::SideBranchNotHeavier { .. })),
            "stored a side block under the checkpoint: {applied:?}"
        );
        assert!(matches!(applied, Err(ChainError::ForkBelowCheckpoint { .. })), "{applied:?}");

        // Above the checkpoint nothing changes: a lighter side block on the
        // signed branch is still validated and kept, as before.
        let side = mine(&db, P, &a[5], &mallory, vec![], a[5].header.timestamp + 1).unwrap();
        let kept = apply_block(&db, CHAIN, &side);
        assert!(matches!(kept, Err(ChainError::SideBranchNotHeavier { .. })), "{kept:?}");
        assert!(db.block_exists(&side.header.hash).unwrap());
        // And so is a lighter block below a checkpoint the node has not
        // reached yet (an initial sync): the rule waits for the checkpoint.
        let fresh_dir = tempfile::tempdir().unwrap();
        let fresh = RocksDbStorage::new(fresh_dir.path()).unwrap();
        let early = chain(&fresh, 4, &alice);
        checkpoint_at(&fresh, &a[4]);
        let below = mine(&fresh, P, &early[1], &mallory, vec![], early[1].header.timestamp + 1).unwrap();
        let waiting = apply_block(&fresh, CHAIN, &below);
        assert!(matches!(waiting, Err(ChainError::SideBranchNotHeavier { .. })), "{waiting:?}");
    }

    /// R3. Extending the tip used to write the block, its canonical index,
    /// its metadata, its nullifiers and the head one after another. A node
    /// that stopped after the first two (a crash, a kill, a power cut) never
    /// moved again: the block was "already known" and its child had no parent
    /// metadata. Now it all goes in one batch, and a database an older node
    /// left that way takes the block again.
    #[test]
    fn a_node_cut_halfway_through_a_block_follows_the_chain_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[75; 32], 3, 0).unwrap().address();
        let a = chain(&db, 2, &alice);
        let b3 = mine(&db, P, &a[1], &alice, vec![], T0 + 360).unwrap();
        // What `apply_block` wrote first, before the single batch, for a
        // block that extends the tip: its STARK record and meta, then the
        // body and the height index.
        let validated = validate(&db, P, &b3, &a[1]).unwrap();
        store(&db, &b3, &validated).unwrap();
        db.save_block(&b3).unwrap();
        // ...and the process stops there. After the restart:
        let again = apply_block(&db, CHAIN, &b3);
        let b4 = mine(&db, P, &b3, &alice, vec![], T0 + 480).unwrap();
        let child = apply_block(&db, CHAIN, &b4);
        assert!(
            child.is_ok() || again.is_ok(),
            "stuck at height {}: block 3 {again:?}, block 4 {child:?}",
            db.get_chain_height().unwrap()
        );
        assert_eq!(again.unwrap().height, 3);
        assert_eq!(child.unwrap().height, 4);
        assert_eq!(db.get_last_block_hash().unwrap(), b4.header.hash);
        // Sent once more, the block applied again is known like any other.
        assert!(matches!(apply_block(&db, CHAIN, &b3), Err(ChainError::BlockAlreadyKnown(_))));
    }

    /// R4. A node that held a heavier branch before the checkpoint ruled it
    /// out goes to the signed branch with the next block of it, as it should;
    /// when someone sent it the tip of the old branch again, the known block
    /// used to be promoted by work alone, without looking at the checkpoint.
    /// The promotion is refused now.
    #[test]
    fn a_known_branch_that_contradicts_the_checkpoint_is_not_promoted_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[76; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[77; 32], 3, 0).unwrap().address();
        let common = chain(&db, 2, &alice);

        // Mallory's branch, blocks 3 to 7: the node's chain for now.
        let mut theirs = vec![common[1].clone()];
        for k in 1..=5u64 {
            let parent = theirs.last().unwrap().clone();
            let block = mine(&db, P, &parent, &mallory, vec![], T0 + 240 + 120 * k).unwrap();
            apply_block(&db, CHAIN, &block).unwrap();
            theirs.push(block);
        }
        // The branch everyone else follows, blocks 3 to 5, lighter: kept aside.
        let mut ours = vec![common[1].clone()];
        for k in 1..=3u64 {
            let parent = ours.last().unwrap().clone();
            let block = mine(&db, P, &parent, &alice, vec![], T0 + 241 + 120 * k).unwrap();
            let side = apply_block(&db, CHAIN, &block);
            assert!(matches!(side, Err(ChainError::SideBranchNotHeavier { .. })), "{side:?}");
            ours.push(block);
        }

        // The authority signs block 4 of that branch; the node's chain
        // contradicts it, and the next block of the signed branch moves it.
        checkpoint_at(&db, &ours[2]);
        assert!(validate_mainnet_checkpoint_history(&db, CHAIN).is_err());
        let six = mine(&db, P, &ours[3], &alice, vec![], T0 + 241 + 120 * 4).unwrap();
        apply_block(&db, CHAIN, &six).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), six.header.hash);
        validate_mainnet_checkpoint_history(&db, CHAIN).unwrap();

        // Mallory sends the tip of her branch again.
        let again = apply_block(&db, CHAIN, theirs.last().unwrap());
        let tip = db.get_last_block_hash().unwrap();
        let history = validate_mainnet_checkpoint_history(&db, CHAIN);
        assert!(
            tip == six.header.hash,
            "back on the branch the checkpoint rules out: {again:?}, history check {history:?}"
        );
        assert!(
            matches!(again, Err(ChainError::ForkBelowCheckpoint { height: 7, checkpoint_height: 4, .. })),
            "{again:?}"
        );
        history.unwrap();
    }

    /// AUDITORIA ZQ-05. Same start as R4 (a node that held a heavier branch
    /// and was forced by the checkpoint onto the signed one). The old tip is
    /// sent again with only the header fields changed that the known-block
    /// path trusts (`prev_hash` pointing at our canonical block 6, so the
    /// branch it builds starts above the checkpoint) and a nullifier list of
    /// the sender's choosing. Until 5.5.1 nothing recomputed the hash or
    /// compared with the stored copy, and the forged resend was accepted (bug
    /// bounty ZQ-05, 26/12/2026). Now it is judged on the stored copy.
    #[test]
    fn zq05_a_forged_resend_is_judged_on_the_stored_copy() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[76; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[77; 32], 3, 0).unwrap().address();
        let common = chain(&db, 2, &alice);
        let mut theirs = vec![common[1].clone()];
        for k in 1..=5u64 {
            let parent = theirs.last().unwrap().clone();
            let block = mine(&db, P, &parent, &mallory, vec![], T0 + 240 + 120 * k).unwrap();
            apply_block(&db, CHAIN, &block).unwrap();
            theirs.push(block);
        }
        let mut ours = vec![common[1].clone()];
        for k in 1..=3u64 {
            let parent = ours.last().unwrap().clone();
            let block = mine(&db, P, &parent, &alice, vec![], T0 + 241 + 120 * k).unwrap();
            let side = apply_block(&db, CHAIN, &block);
            assert!(matches!(side, Err(ChainError::SideBranchNotHeavier { .. })), "{side:?}");
            ours.push(block);
        }
        checkpoint_at(&db, &ours[2]);
        let six = mine(&db, P, &ours[3], &alice, vec![], T0 + 241 + 120 * 4).unwrap();
        apply_block(&db, CHAIN, &six).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), six.header.hash);
        validate_mainnet_checkpoint_history(&db, CHAIN).unwrap();
        let seven = theirs.last().unwrap().clone();
        assert_eq!(seven.header.block_height, 7);
        // The honest resend is refused, as R4 checks.
        assert!(matches!(
            apply_block(&db, CHAIN, &seven),
            Err(ChainError::ForkBelowCheckpoint { .. })
        ));

        // The forged resend: same `hash`, another parent, a made-up nullifier.
        let fake = "ab".repeat(32);
        let mut forged = seven.clone();
        forged.header.prev_hash = six.header.hash.clone();
        forged.private_nullifiers = vec![fake.clone()];
        forged.quantic_transactions.clear();
        let result = apply_block(&db, CHAIN, &forged);
        let tip = db.get_last_block_hash().unwrap();
        let history = validate_mainnet_checkpoint_history(&db, CHAIN);
        println!(
            "AUD-ZQ05 forged resend: {:?}; tip {} (h {}); fake nullifier spent: {}; history {:?}",
            result.as_ref().map(|h| h.height),
            &tip[..16],
            db.get_chain_height().unwrap(),
            db.is_nullifier_spent(&fake).unwrap(),
            history
        );
        // Since the fix the node judges the hash on its stored copy, whose
        // parent is Mallory's block 6, below the checkpoint: refused like the
        // honest resend, and nothing of the forged body is written.
        assert!(matches!(result, Err(ChainError::ForkBelowCheckpoint { .. })), "{result:?}");
        assert_eq!(tip, six.header.hash);
        assert!(!db.is_nullifier_spent(&fake).unwrap());
        history.unwrap();
    }

    /// AUDITORIA ZQ-06c. Only the latest accepted checkpoint is active: one
    /// above the tip (a node catching up) leaves the checkpoint this node held
    /// canonical without effect, and R1's heavier branch below it, refused
    /// with the checkpoint at 5, now reorganizes the node.
    #[test]
    fn aud_zq06c_a_checkpoint_above_the_tip_lifts_the_canonical_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[71; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[72; 32], 3, 0).unwrap().address();
        let a = chain(&db, 8, &alice);
        checkpoint_at(&db, &a[4]);
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let future = SignedCheckpoint::sign(&key, CHAIN, 50, &"c".repeat(64));
        accept_signed_checkpoint(&db, CHAIN, &future, &AuthorityKeys::ed25519_only(key.verifying_key()))
            .unwrap();
        let harder = super::super::difficulty::to_compact(
            &super::super::difficulty::target_for_bits(14),
        );
        let mut b3 = template(&db, P, &a[1], &mallory, vec![], a[1].header.timestamp + 1).unwrap();
        super::super::solve_pow(CHAIN, &mut b3, harder).unwrap();
        let applied = apply_block_with_expected_difficulty(&db, CHAIN, &b3, harder);
        println!(
            "AUD-ZQ06c heavier branch below the old checkpoint: {:?}, tip height {}",
            applied.as_ref().map(|h| h.height),
            db.get_chain_height().unwrap()
        );
        assert!(applied.is_ok(), "{applied:?}");
        assert_eq!(db.get_last_block_hash().unwrap(), b3.header.hash);
    }

    /// AUDITORIA 4. `header.validator` is outside the hash, the Merkle root
    /// and the PoW input: anyone holding a valid block (its miner, or a
    /// relay) can attach megabytes to it without changing its hash, and it
    /// still fits a frame. Until 5.5.1 no rule bounded it and the node stored
    /// it, also in the header it parses on every tip read (bug bounty,
    /// 26/12/2026). Now a STARK block with a validator is invalid, from block
    /// 1 on regtest and the mainnet and from block 40,000 on the testnet, and
    /// the honest copy of the same block is still taken.
    #[test]
    fn a_header_validator_makes_the_block_invalid_from_its_height() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[81; 32], 3, 0).unwrap().address();
        let a = chain(&db, 2, &alice);
        let honest = mine(&db, P, &a[1], &alice, vec![], T0 + 360).unwrap();
        assert!(honest.header.validator.0.is_empty(), "the template leaves it empty");
        let hash = honest.header.hash.clone();
        let mut bloated = honest.clone();
        bloated.header.validator = PublicKey(vec![0u8; 24 * 1024 * 1024]);
        assert_eq!(bloated.compute_hash(), hash);
        let wire = serde_json::to_vec(&bloated).unwrap();
        let limit = 2 * MAX_BLOCK_BYTES + 1024 * 1024;
        assert!(wire.len() <= limit, "the frame limit alone does not stop it");
        let block: Block = serde_json::from_slice(&wire).unwrap();
        let refused = apply_block(&db, CHAIN, &block);
        println!("AUD-4 wire bytes {} (limit {limit}): {refused:?}", wire.len());
        assert!(
            matches!(&refused, Err(ChainError::InvalidQuanticBlock(reason)) if reason.contains("validator")),
            "{refused:?}"
        );
        assert!(!db.block_exists(&hash).unwrap(), "nothing of the bloated copy is stored");
        assert_eq!(db.get_last_block_hash().unwrap(), a[1].header.hash);
        // One byte is as invalid as megabytes.
        let mut one_byte = honest.clone();
        one_byte.header.validator = PublicKey(vec![1]);
        assert!(apply_block(&db, CHAIN, &one_byte).is_err());
        // Control: the honest copy, same hash, comes in as before.
        apply_block(&db, CHAIN, &honest).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), hash);
        assert!(db.get_block_header(&hash).unwrap().unwrap().validator.0.is_empty());
        // Sent again with a validator once known, it is judged on the stored
        // copy (ZQ-05) and nothing changes.
        assert!(matches!(apply_block(&db, CHAIN, &bloated), Err(ChainError::BlockAlreadyKnown(_))));
        assert!(db.get_block_header(&hash).unwrap().unwrap().validator.0.is_empty());

        // The heights of each chain. The testnet keeps the blocks it already
        // has: only from 40,000 on is a validator refused.
        let at = |height: u64, validator: Vec<u8>| {
            let mut block = honest.clone();
            block.header.block_height = height;
            block.header.validator = PublicKey(validator);
            block
        };
        assert_eq!(TESTNET_EMPTY_VALIDATOR_HEIGHT, 40_000);
        assert!(validate_header(Profile::TESTNET, &at(39_999, vec![7])).is_ok());
        assert!(validate_header(Profile::TESTNET, &at(40_000, vec![7])).is_err());
        assert!(validate_header(Profile::TESTNET, &at(40_000, vec![])).is_ok());
        for profile in [Profile::MAINNET, Profile::REGTEST] {
            assert_eq!(empty_validator_height(profile), 1);
            assert!(validate_header(profile, &at(1, vec![7])).is_err(), "{}", profile.name);
            assert!(validate_header(profile, &at(1, vec![])).is_ok(), "{}", profile.name);
        }
    }

    /// The mainnet's block 1 is made by the same template as any block, so
    /// the header rule takes it as before and its hash, which the rule does
    /// not touch, is the same: the one `scripts/mainnet-genesis.py` fixes on
    /// launch day. A block 1 with a validator attached keeps that hash and is
    /// refused.
    #[test]
    fn the_mainnet_genesis_passes_the_header_rule_with_the_same_hash() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let mainnet = Profile { genesis: None, ..Profile::MAINNET };
        let cold = Account::from_seed(&[6; 32], 1, 0).unwrap().address();
        let parent = mainnet.genesis_parent();
        let genesis = template(&db, mainnet, &parent, &cold, vec![], T0).unwrap();
        assert!(genesis.header.validator.0.is_empty());
        validate(&db, mainnet, &genesis, &parent).unwrap();
        let mut bloated = genesis.clone();
        bloated.header.validator = PublicKey(vec![0u8; 1024]);
        assert_eq!(bloated.compute_hash(), genesis.header.hash);
        let refused = validate(&db, mainnet, &bloated, &parent).err().unwrap();
        assert!(refused.contains("validator"), "{refused}");
        // Once its hash is fixed it is still the genesis, and only it.
        let launched = Profile { genesis: Some(Box::leak(genesis.header.hash.clone().into_boxed_str())), ..mainnet };
        validate(&db, launched, &genesis, &parent).unwrap();
        assert!(validate(&db, launched, &bloated, &parent).is_err());
    }

    /// AUDITORIA #20, control: with honest blocks, branch A spends note N, branch
    /// B spends N again, and the node reorganizes B then A. The index always
    /// holds N exactly once, owned by the canonical branch, and spending N
    /// again on top of either tip is refused.
    #[test]
    fn aud_20_honest_reorg_both_ways_keeps_one_spend() {
        use protocol::{
            ledger::{conventional_fee, proof_version_for},
            model::Input,
            transaction::{transfer, Payment},
        };
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[91; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[92; 32], 3, 0).unwrap().address();
        let carol = Account::from_seed(&[93; 32], 3, 0).unwrap().address();
        let genesis = mine(&db, P, &P.genesis_parent(), &alice.address(), vec![], T0).unwrap();
        apply_block(&db, CHAIN, &genesis).unwrap();
        let pay = |to: &Address| -> Transaction {
            let ledger = full_ledger(&db, P, &genesis).unwrap();
            let cb = decode(&genesis).unwrap().remove(0);
            let commitment = cb.statement.commitments[0];
            let (note, _) = alice.receive(commitment, &cb.envelopes[0]).unwrap();
            let position = (0..ledger.tree.len() as u32)
                .find(|&i| ledger.tree.commitment(i) == Some(commitment))
                .unwrap();
            let (fee, value) = (conventional_fee(1, 2), note.value);
            transfer(
                &alice,
                ledger.tree.root(),
                vec![Input { key: alice.spend.clone(), note, path: ledger.tree.path(position).unwrap() }],
                vec![Payment::new(to.clone(), 1_000), Payment::new(alice.address(), value - 1_000 - fee)],
                fee,
                proof_version_for(3, 2),
            )
            .unwrap()
        };
        let to_bob = pay(&bob);
        let to_carol = pay(&carol);
        // A payment carries two nullifiers (the second input is padding);
        // N is the one both payments of the note share.
        let other = nullifiers(std::slice::from_ref(&to_carol));
        let shared: Vec<String> = nullifiers(std::slice::from_ref(&to_bob))
            .into_iter()
            .filter(|nf| other.contains(nf))
            .collect();
        assert_eq!(shared.len(), 1, "same note, same nullifier");
        let n = shared[0].clone();
        let by_index = |db: &RocksDbStorage| -> usize {
            let height = db.get_chain_height().unwrap();
            (1..=height)
                .filter(|h| {
                    let hash = db.get_canonical_block_hash_at_height(*h).unwrap().unwrap();
                    db.get_block(&hash).unwrap().unwrap().private_nullifiers.contains(&n)
                })
                .count()
        };

        // A: block 2 pays Bob.
        let a2 = mine(&db, P, &genesis, &alice.address(), vec![to_bob.clone()], T0 + 120).unwrap();
        apply_block(&db, CHAIN, &a2).unwrap();
        assert_eq!(db.spent_nullifier_height(&n).unwrap(), Some(2));
        // B: block 2 pays Carol with the same note; a tie, then B is heavier.
        let b2 = mine(&db, P, &genesis, &alice.address(), vec![to_carol.clone()], T0 + 121).unwrap();
        assert!(matches!(apply_block(&db, CHAIN, &b2), Err(ChainError::SideBranchNotHeavier { .. })));
        let b3 = mine(&db, P, &b2, &alice.address(), vec![], T0 + 240).unwrap();
        apply_block(&db, CHAIN, &b3).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), b3.header.hash);
        assert_eq!(db.spent_nullifier_height(&n).unwrap(), Some(2));
        assert_eq!(db.get_canonical_block_hash_at_height(2).unwrap().unwrap(), b2.header.hash);
        assert_eq!(by_index(&db), 1);
        let again_b = mine(&db, P, &b3, &alice.address(), vec![to_bob.clone()], T0 + 360);
        assert!(again_b.is_err(), "B's tip takes N again: {:?}", again_b.map(|b| b.header.hash));
        // Back to A, heavier again.
        let a3 = mine(&db, P, &a2, &alice.address(), vec![], T0 + 241).unwrap();
        assert!(matches!(apply_block(&db, CHAIN, &a3), Err(ChainError::SideBranchNotHeavier { .. })));
        let a4 = mine(&db, P, &a3, &alice.address(), vec![], T0 + 360).unwrap();
        apply_block(&db, CHAIN, &a4).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), a4.header.hash);
        assert_eq!(db.spent_nullifier_height(&n).unwrap(), Some(2));
        assert_eq!(db.get_canonical_block_hash_at_height(2).unwrap().unwrap(), a2.header.hash);
        assert_eq!(by_index(&db), 1);
        let again_a = mine(&db, P, &a4, &alice.address(), vec![to_carol.clone()], T0 + 480);
        assert!(again_a.is_err(), "A's tip takes N again: {:?}", again_a.map(|b| b.header.hash));
        // An honest resend of B's tip changes nothing.
        let resend = apply_block(&db, CHAIN, &b3);
        println!("AUD-20 honest: index N at {:?}; resend of B's tip {resend:?}", db.spent_nullifier_height(&n).unwrap());
        assert_eq!(db.get_last_block_hash().unwrap(), a4.header.hash);
    }

    /// AUDITORIA #20 on top of ZQ-05: Mallory spends her note N in block 3 of
    /// her branch, the checkpoint moves the node to the honest branch, and the
    /// tip of her branch is sent again with only `prev_hash` changed. On the
    /// grafted tip a second spend of N was mined and accepted until 5.5.1: the
    /// branch the node followed spent N twice. Now the graft is refused.
    #[test]
    fn zq05_a_forged_resend_cannot_spend_a_note_twice() {
        use protocol::{
            ledger::{conventional_fee, proof_version_for},
            model::Input,
            transaction::{transfer, Payment},
        };
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[76; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[77; 32], 3, 0).unwrap();
        let mallory2 = Account::from_seed(&[78; 32], 3, 0).unwrap().address();
        let common = chain(&db, 2, &mallory.address());
        let pay = |to: &Address| -> Transaction {
            let ledger = full_ledger(&db, P, &common[1]).unwrap();
            let cb = decode(&common[0]).unwrap().remove(0);
            let commitment = cb.statement.commitments[0];
            let (note, _) = mallory.receive(commitment, &cb.envelopes[0]).unwrap();
            let position = (0..ledger.tree.len() as u32)
                .find(|&i| ledger.tree.commitment(i) == Some(commitment))
                .unwrap();
            let (fee, value) = (conventional_fee(1, 2), note.value);
            transfer(
                &mallory,
                ledger.tree.root(),
                vec![Input { key: mallory.spend.clone(), note, path: ledger.tree.path(position).unwrap() }],
                vec![Payment::new(to.clone(), 1_000), Payment::new(mallory.address(), value - 1_000 - fee)],
                fee,
                proof_version_for(3, 3),
            )
            .unwrap()
        };
        let first = pay(&alice);
        let second = pay(&mallory2);
        let other = nullifiers(std::slice::from_ref(&second));
        let shared: Vec<String> = nullifiers(std::slice::from_ref(&first))
            .into_iter()
            .filter(|nf| other.contains(nf))
            .collect();
        assert_eq!(shared.len(), 1, "same note, same nullifier");
        let n = shared[0].clone();

        // Mallory's branch, blocks 3 to 7; block 3 spends N.
        let mut theirs = vec![common[1].clone()];
        for k in 1..=5u64 {
            let parent = theirs.last().unwrap().clone();
            let txs = if k == 1 { vec![first.clone()] } else { vec![] };
            let block = mine(&db, P, &parent, &mallory.address(), txs, T0 + 240 + 120 * k).unwrap();
            apply_block(&db, CHAIN, &block).unwrap();
            theirs.push(block);
        }
        let seven = theirs.last().unwrap().clone();
        assert_eq!(db.spent_nullifier_height(&n).unwrap(), Some(3));
        // Control 1: on her own branch the second spend is refused.
        let refused = mine(&db, P, &seven, &mallory.address(), vec![second.clone()], T0 + 240 + 120 * 6);
        assert!(refused.is_err(), "second spend on her branch: {:?}", refused.map(|b| b.header.hash));

        // The honest branch, the checkpoint at its block 4, and its block 6.
        let mut ours = vec![common[1].clone()];
        for k in 1..=3u64 {
            let parent = ours.last().unwrap().clone();
            let block = mine(&db, P, &parent, &alice, vec![], T0 + 241 + 120 * k).unwrap();
            assert!(matches!(apply_block(&db, CHAIN, &block), Err(ChainError::SideBranchNotHeavier { .. })));
            ours.push(block);
        }
        checkpoint_at(&db, &ours[2]);
        let six = mine(&db, P, &ours[3], &alice, vec![], T0 + 241 + 120 * 4).unwrap();
        apply_block(&db, CHAIN, &six).unwrap();
        assert_eq!(db.get_last_block_hash().unwrap(), six.header.hash);
        assert_eq!(db.spent_nullifier_height(&n).unwrap(), None, "the honest chain never spent N");
        // Control 2: the honest resend of her tip is refused (R4).
        assert!(matches!(apply_block(&db, CHAIN, &seven), Err(ChainError::ForkBelowCheckpoint { .. })));

        // The forged resend: only `prev_hash` changes.
        let mut forged = seven.clone();
        forged.header.prev_hash = six.header.hash.clone();
        let grafted = apply_block(&db, CHAIN, &forged);
        assert!(matches!(grafted, Err(ChainError::ForkBelowCheckpoint { .. })), "{grafted:?}");
        assert_eq!(db.get_last_block_hash().unwrap(), six.header.hash);
        // N stays unspent on the chain the node follows, which never spent it:
        // Mallory's spend on her abandoned branch does not come along.
        assert_eq!(db.spent_nullifier_height(&n).unwrap(), None);
        validate_mainnet_checkpoint_history(&db, CHAIN).unwrap();
    }

    /// The node holds both branches and the checkpoint lands on the lighter
    /// one it keeps aside. Until 5.5.1 accepting it moved nothing: there was
    /// no template on the node's tip (its miners stopped) until a block of
    /// the signed branch was applied again (bug bounty #17). Now following
    /// the checkpoint takes the node to the signed branch's best block at
    /// once. Without the signed block in hand nothing moves, as before.
    #[test]
    fn a_checkpoint_on_a_stored_side_branch_moves_the_node_at_once() {
        use crate::state::chain::follow_accepted_checkpoint;
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[86; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[87; 32], 3, 0).unwrap().address();
        let common = chain(&db, 2, &alice);
        let mut theirs = vec![common[1].clone()];
        for k in 1..=5u64 {
            let parent = theirs.last().unwrap().clone();
            let block = mine(&db, P, &parent, &mallory, vec![], T0 + 240 + 120 * k).unwrap();
            apply_block(&db, CHAIN, &block).unwrap();
            theirs.push(block);
        }
        let mut ours = vec![common[1].clone()];
        for k in 1..=3u64 {
            let parent = ours.last().unwrap().clone();
            let block = mine(&db, P, &parent, &alice, vec![], T0 + 241 + 120 * k).unwrap();
            assert!(matches!(apply_block(&db, CHAIN, &block), Err(ChainError::SideBranchNotHeavier { .. })));
            ours.push(block);
        }
        let tip = theirs.last().unwrap().clone();
        // Control: before the checkpoint the node's tip has a template.
        assert!(template(&db, P, &tip, &mallory, vec![], T0 + 240 + 120 * 6).is_ok());
        checkpoint_at(&db, &ours[2]);
        // The checkpoint alone leaves the tip without a template...
        assert!(template(&db, P, &tip, &mallory, vec![], T0 + 240 + 120 * 6).is_err());
        // ...and following it takes the node to the signed branch's best block.
        let moved = follow_accepted_checkpoint(&db, CHAIN).unwrap();
        assert_eq!(moved.map(|head| head.hash), Some(ours[3].header.hash.clone()));
        assert_eq!(db.get_last_block_hash().unwrap(), ours[3].header.hash);
        validate_mainnet_checkpoint_history(&db, CHAIN).unwrap();
        assert!(template(&db, P, &ours[3], &alice, vec![], T0 + 241 + 120 * 4).is_ok());
        assert!(follow_accepted_checkpoint(&db, CHAIN).unwrap().is_none(), "nothing more to follow");

        // Control: a node without the signed block stays where it is, and
        // waits for that block as before.
        let bare_dir = tempfile::tempdir().unwrap();
        let bare = RocksDbStorage::new(bare_dir.path()).unwrap();
        for block in common.iter().chain(&theirs[1..]) {
            apply_block(&bare, CHAIN, block).unwrap();
        }
        checkpoint_at(&bare, &ours[2]);
        assert!(follow_accepted_checkpoint(&bare, CHAIN).unwrap().is_none());
        assert_eq!(bare.get_last_block_hash().unwrap(), tip.header.hash);
    }

    /// AUDITORIA #21. Checkpoints have no lineage rule: a newer one that does
    /// not descend from the canonical one is accepted, and the next block of
    /// its branch moves the node off the block it had as final.
    #[test]
    fn aud_21_a_newer_checkpoint_off_the_old_ones_branch_reverts_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[88; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[89; 32], 3, 0).unwrap().address();
        let a = chain(&db, 8, &alice);
        let mut b = vec![a[1].clone()];
        for k in 1..=4u64 {
            let parent = b.last().unwrap().clone();
            let block = mine(&db, P, &parent, &mallory, vec![], T0 + 241 + 120 * k).unwrap();
            let side = apply_block(&db, CHAIN, &block);
            assert!(matches!(side, Err(ChainError::SideBranchNotHeavier { .. })), "{side:?}");
            b.push(block);
        }
        let b7 = mine(&db, P, b.last().unwrap(), &mallory, vec![], T0 + 241 + 120 * 5).unwrap();
        checkpoint_at(&db, &a[4]);
        validate_mainnet_checkpoint_history(&db, CHAIN).unwrap();
        // Control: with A's block 5 final, B's next block is refused.
        let refused = apply_block(&db, CHAIN, &b7);
        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(db.get_last_block_hash().unwrap(), a[7].header.hash);
        // The same authority signs B's block 6: accepted as the newer one.
        checkpoint_at(&db, &b[4]);
        let moved = apply_block(&db, CHAIN, &b7);
        println!(
            "AUD-21 refused before {:?}; after the checkpoint on B {:?}; block 5 now {}",
            refused.as_ref().map(|h| h.height),
            moved.as_ref().map(|h| h.height),
            &db.get_canonical_block_hash_at_height(5).unwrap().unwrap()[..16]
        );
        assert!(moved.is_ok(), "{moved:?}");
        assert_eq!(db.get_last_block_hash().unwrap(), b7.header.hash);
        assert_ne!(db.get_canonical_block_hash_at_height(5).unwrap().unwrap(), a[4].header.hash);
    }

    /// M1. When the tip changes, the mempool drops what the new tip rules
    /// out (a payment whose nullifier a block spent, one whose anchor left
    /// the window, one whose proof version the next block refuses) without
    /// verifying any proof again. Here each proof is corrupted after its
    /// payment entered: a pool that verified them again would drop them all
    /// at the first block, and this one keeps those the tip still takes.
    #[test]
    fn the_mempool_follows_the_tip_without_verifying_proofs_again() {
        use protocol::{
            ledger::{
                conventional_fee, proof_version_allowed, proof_version_for, ATOMS, PROOF_V3_GRACE,
                REGTEST_PROOF_V4_HEIGHT,
            },
            model::Input,
            transaction::{transfer, Payment},
            PROOF_V3,
        };
        let dir = tempfile::tempdir().unwrap();
        let db = RocksDbStorage::new(dir.path()).unwrap();
        let alice = Account::from_seed(&[78; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[79; 32], 3, 0).unwrap().address();
        // Block 1 pays alice the premine, blocks 2 to 4 a reward each, in the
        // tree from block 4 to 6 (regtest rewards wait two blocks).
        let paid = chain(&db, 6, &alice.address());
        let next = |tip: &Block, txs: Vec<Transaction>| -> Block {
            let time = T0 + 120 * (tip.header.block_height + 1);
            let block = mine(&db, P, tip, &bob, txs, time).unwrap();
            apply_block(&db, CHAIN, &block).unwrap();
            block
        };
        // Alice spends the first output of `source`'s coinbase, anchored on `tip`.
        let spend = |tip: &Block, source: &Block, version: u32| -> Transaction {
            let ledger = full_ledger(&db, P, tip).unwrap();
            let cb = decode(source).unwrap().remove(0);
            let commitment = cb.statement.commitments[0];
            let (note, _) = alice.receive(commitment, &cb.envelopes[0]).unwrap();
            let position = (0..ledger.tree.len() as u32)
                .find(|&i| ledger.tree.commitment(i) == Some(commitment))
                .unwrap();
            let (fee, value) = (conventional_fee(1, 2), note.value);
            transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(position).unwrap(),
                }],
                vec![
                    Payment::new(bob.clone(), ATOMS),
                    Payment::new(alice.address(), value - ATOMS - fee),
                ],
                fee,
                version,
            )
            .unwrap()
        };
        // Admitted with a valid proof, then broken in the pool: from here on
        // only a pool that verified proofs again would drop it for that.
        let admit = |pool: &mut Mempool, tip: &Block, tx: &Transaction| {
            pool.insert(&branch(&db, P, tip).unwrap(), tx.clone()).unwrap();
            let held = pool.transactions.get_mut(&tx.txid()).unwrap();
            let middle = held.proof.proof.len() / 2;
            held.proof.proof[middle] ^= 0xff;
        };

        let mut pool = Mempool::default();
        let mut tip = paid[5].clone();
        let version = proof_version_for(3, 7);
        let mined = spend(&tip, &paid[0], version);
        let stale = spend(&tip, &paid[1], version);
        admit(&mut pool, &tip, &mined);
        admit(&mut pool, &tip, &stale);
        let broken = pool.get(&stale.txid()).unwrap().clone();
        assert!(
            rules::check_transfer(&branch(&db, P, &tip).unwrap(), &broken).is_err(),
            "the corrupted proof no longer verifies"
        );

        // Block 7 spends `mined` (its own copy, proof intact): it leaves the
        // pool, and `stale` stays.
        tip = next(&tip, vec![mined.clone()]);
        pool.revalidate(&branch(&db, P, &tip).unwrap());
        assert!(!pool.contains(&mined.txid()));
        assert!(pool.contains(&stale.txid()));

        // `stale` stays while its anchor is in the window, and leaves with it.
        let anchor = stale.statement.anchor;
        let last_v3 = REGTEST_PROOF_V4_HEIGHT + PROOF_V3_GRACE - 1;
        let mut left_at = None;
        while tip.header.block_height + 2 < u64::from(last_v3) {
            tip = next(&tip, vec![]);
            let ledger = branch(&db, P, &tip).unwrap();
            pool.revalidate(&ledger);
            let height = tip.header.block_height;
            assert_eq!(pool.contains(&stale.txid()), ledger.contains_anchor(&anchor), "at {height}");
            if left_at.is_none() && !pool.contains(&stale.txid()) {
                left_at = Some(height);
            }
        }
        assert_eq!(left_at, Some(6 + ANCHOR_WINDOW as u64));
        assert!(pool.is_empty());

        // A version 3 proof for block 106: the last block that takes one is
        // 107 (`PROOF_V3_GRACE` blocks after the switch to version 4).
        assert!(proof_version_allowed(3, last_v3, PROOF_V3));
        assert!(!proof_version_allowed(3, last_v3 + 1, PROOF_V3));
        let old = spend(&tip, &paid[2], PROOF_V3);
        admit(&mut pool, &tip, &old);
        tip = next(&tip, vec![]);
        pool.revalidate(&branch(&db, P, &tip).unwrap());
        assert!(pool.contains(&old.txid()), "block {} still takes it", last_v3);
        tip = next(&tip, vec![]);
        pool.revalidate(&branch(&db, P, &tip).unwrap());
        assert!(!pool.contains(&old.txid()), "block {} no longer does", last_v3 + 1);
        assert!(pool.is_empty());
    }
}
