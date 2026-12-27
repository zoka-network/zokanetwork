//! Deterministic private ledger with membership, nullifier uniqueness, exact
//! emission, coinbase maturity and bounded anchor history. PoW is checked by
//! the node before this state transition; this layer never chooses a fork.
use crate::{
    crypto::{self, Digest},
    model::{check_network, MerklePath, DEPTH},
    transaction::Transaction,
    Error,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
pub const ATOMS: u64 = 1_000_000;
pub const PREMINE: u64 = 5_000_000 * ATOMS;
pub const MAX_SUPPLY: u64 = 23_000_000 * ATOMS;
/// How many of the latest roots a transfer may prove membership against.
/// A transfer carries no expiry of its own: it can be mined while its
/// anchor is among these, about an hour of blocks, and not after.
pub const ANCHOR_WINDOW: usize = 30;
pub const MAX_BLOCK_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_BLOCK_TRANSACTIONS: usize = 16;
/// One short of a full depth-32 tree, so a frontier always has its root.
pub const MAX_NOTES: u64 = (1 << DEPTH) - 1;
pub fn subsidy(height: u32) -> u64 {
    match height {
        1 => PREMINE,
        2..=1_051_201 => 12 * ATOMS,
        1_051_202..=1_948_801 => 6 * ATOMS,
        _ => 0,
    }
}
/// The fee of a transfer that spends `inputs` notes: 100 atoms per note of
/// the shape it is padded to (`model::transfer_inputs`), so 200, 400 or
/// 800. It is exact, not a minimum: a fee of the payer's choosing would tell
/// payers apart. Every transfer has two outputs, so `_outputs` changes
/// nothing; it stays for the callers that pass it.
pub fn conventional_fee(inputs: usize, _outputs: usize) -> u64 {
    100 * crate::model::transfer_inputs(inputs).unwrap_or(crate::model::MAX_INPUTS) as u64
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "StoredTree")]
pub struct NoteTree {
    network: u8,
    count: u64,
    levels: Vec<BTreeMap<u32, Digest>>,
    empty: Vec<Digest>,
}

/// A tree as it was stored (a light wallet keeps one in its state file),
/// before anything indexes it: a file cut short or damaged is refused here
/// instead of breaking the wallet that opens it.
#[derive(Deserialize)]
struct StoredTree {
    network: u8,
    count: u64,
    levels: Vec<BTreeMap<u32, Digest>>,
    empty: Vec<Digest>,
}
impl TryFrom<StoredTree> for NoteTree {
    type Error = Error;
    fn try_from(stored: StoredTree) -> Result<Self, Error> {
        let fresh = Self::new(stored.network)?;
        if stored.count > MAX_NOTES
            || stored.levels.len() != DEPTH + 1
            || stored.empty != fresh.empty
        {
            return Err(Error::Encoding);
        }
        // `count` leaves put one node at every position below
        // `ceil(count / 2^level)` of each level, and nowhere else.
        for (level, nodes) in stored.levels.iter().enumerate() {
            let width = (stored.count + (1u64 << level) - 1) >> level;
            if nodes.len() as u64 != width {
                return Err(Error::Encoding);
            }
            for (position, digest) in nodes {
                let _ = digest.fields()?;
                if u64::from(*position) >= width {
                    return Err(Error::Encoding);
                }
            }
        }
        Ok(Self {
            network: stored.network,
            count: stored.count,
            levels: stored.levels,
            empty: stored.empty,
        })
    }
}
impl NoteTree {
    pub fn new(network: u8) -> Result<Self, Error> {
        check_network(network)?;
        let mut empty = vec![Digest::ZERO];
        for depth in 0..DEPTH {
            empty.push(crypto::parent(network, depth, empty[depth], empty[depth])?);
        }
        Ok(Self {
            network,
            count: 0,
            levels: vec![BTreeMap::new(); DEPTH + 1],
            empty,
        })
    }
    pub fn len(&self) -> u64 {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn root(&self) -> Digest {
        self.levels[DEPTH]
            .get(&0)
            .copied()
            .unwrap_or(self.empty[DEPTH])
    }
    pub fn append(&mut self, note: Digest) -> Result<u32, Error> {
        let _ = note.fields()?;
        if self.count >= MAX_NOTES {
            return Err(Error::Ledger("note tree full"));
        }
        let index = self.count as u32;
        self.count += 1;
        let mut position = index;
        self.levels[0].insert(position, note);
        for level in 0..DEPTH {
            let left = self.levels[level]
                .get(&(position & !1))
                .copied()
                .unwrap_or(self.empty[level]);
            let right = self.levels[level]
                .get(&(position | 1))
                .copied()
                .unwrap_or(self.empty[level]);
            position >>= 1;
            self.levels[level + 1]
                .insert(position, crypto::parent(self.network, level, left, right)?);
        }
        Ok(index)
    }
    /// [`Self::append`] without hashing the path up: above the leaves the
    /// tree is out of date until [`Self::rehash_from`] reaches this leaf. A
    /// light wallet that reads thousands of blocks at once hashes each node
    /// once that way, not once for every leaf under it: about one hash per
    /// note instead of 32.
    pub fn push_leaf(&mut self, note: Digest) -> Result<u32, Error> {
        let _ = note.fields()?;
        if self.count >= MAX_NOTES {
            return Err(Error::Ledger("note tree full"));
        }
        let index = self.count as u32;
        self.count += 1;
        self.levels[0].insert(index, note);
        Ok(index)
    }
    /// Hashes the tree up from leaf `from` on. The leaves before it must be
    /// hashed already; after it the tree is the one [`Self::append`] would
    /// have built, node for node.
    pub fn rehash_from(&mut self, from: u64) -> Result<(), Error> {
        if from >= self.count {
            return Ok(());
        }
        // The nodes over leaves `from..count`, level by level.
        let (mut first, mut last) = (from, self.count - 1);
        for level in 0..DEPTH {
            first >>= 1;
            last >>= 1;
            for position in first..=last {
                let child = |at: u64| {
                    self.levels[level]
                        .get(&(at as u32))
                        .copied()
                        .unwrap_or(self.empty[level])
                };
                let node = crypto::parent(
                    self.network,
                    level,
                    child(position << 1),
                    child(position << 1 | 1),
                )?;
                self.levels[level + 1].insert(position as u32, node);
            }
        }
        Ok(())
    }
    pub fn path(&self, index: u32) -> Result<MerklePath, Error> {
        if u64::from(index) >= self.count {
            return Err(Error::Ledger("unknown note"));
        }
        Ok(MerklePath {
            index,
            siblings: std::array::from_fn(|depth| {
                self.levels[depth]
                    .get(&((index >> depth) ^ 1))
                    .copied()
                    .unwrap_or(self.empty[depth])
            }),
        })
    }
    pub fn commitment(&self, index: u32) -> Option<Digest> {
        self.levels[0].get(&index).copied()
    }
}

/// Coinbase rewards join the note tree this many blocks after their block.
pub fn maturity(network: u8) -> u32 {
    if network == 3 {
        2
    } else {
        60
    }
}

/// The first block of the testnet (network 2) whose transfers may prove with
/// the narrow circuit, `transfer::narrow` (proof version 4). Announced with
/// the release that brings it: a network upgrade at a height, never a new
/// chain. Chosen on 25/11/2026 at height 9,865, for the same afternoon
/// (~17:00 Argentina), so the first upgrade is watched as it activates.
pub const TESTNET_PROOF_V4_HEIGHT: u32 = 10_000;
/// The same for regtest: low, so the tests rehearse the upgrade.
pub const REGTEST_PROOF_V4_HEIGHT: u32 = 8;
/// After the switch, a transfer of the first circuit stays valid this many
/// blocks: a payment built just before it is still mined. Its anchor
/// expires sooner (`ANCHOR_WINDOW`), so this is only a margin.
pub const PROOF_V3_GRACE: u32 = 100;

/// The first block whose transfers may prove with version 4 on `network`.
/// A network that is not the testnet or regtest (the mainnet, when it
/// starts) has version 4 from its first block.
pub fn proof_v4_height(network: u8) -> u32 {
    match network {
        2 => TESTNET_PROOF_V4_HEIGHT,
        3 => REGTEST_PROOF_V4_HEIGHT,
        _ => 1,
    }
}

/// Whether a transfer in block `height` of `network` may carry a proof of
/// `version`: version 3 until [`PROOF_V3_GRACE`] blocks after the switch,
/// version 4 from the switch on. The consensus rule of the upgrade. A
/// network that starts on version 4 never had version 3, grace included.
/// A network with keyed nullifiers (the mainnet) has version 5 from its
/// first block and never another: its notes have one nullifier each.
pub fn proof_version_allowed(network: u8, height: u32, version: u32) -> bool {
    if crate::model::keyed_nullifiers(network) {
        return version == crate::transfer::PROOF_V5 && height >= 1;
    }
    let switch = proof_v4_height(network);
    match version {
        crate::transfer::PROOF_V3 => {
            switch > 1 && height < switch.saturating_add(PROOF_V3_GRACE)
        }
        crate::transfer::PROOF_V4 => height >= switch,
        _ => false,
    }
}

/// The version a wallet proves a transfer for block `height` with: the
/// newest one that block accepts.
pub fn proof_version_for(network: u8, height: u32) -> u32 {
    if crate::model::keyed_nullifiers(network) {
        crate::transfer::PROOF_V5
    } else if height >= proof_v4_height(network) {
        crate::transfer::PROOF_V4
    } else {
        crate::transfer::PROOF_V3
    }
}

/// The first block of the testnet whose coinbase may pay more than one
/// address: a network upgrade at a height, like proof v4, never a new chain.
/// Fixed by node 5.3.0 (12/12/2026, testnet at block 22,007, about 726
/// blocks a day): around 16/12/2026, after the release, so that seeds,
/// explorer, ZSilent and exchanges update first. A node before 5.3.0 refuses
/// a shared coinbase and stays behind from the first one.
pub const TESTNET_COINBASE_OUTPUTS_HEIGHT: Option<u32> = Some(25_000);
/// The same for regtest: low, so the tests rehearse the upgrade.
pub const REGTEST_COINBASE_OUTPUTS_HEIGHT: u32 = 6;

/// The first block of `network` whose coinbase may pay more than one
/// address, if any yet. The mainnet has it from block 2, the first after
/// the premine.
pub fn coinbase_outputs_height(network: u8) -> Option<u32> {
    match network {
        2 => TESTNET_COINBASE_OUTPUTS_HEIGHT,
        3 => Some(REGTEST_COINBASE_OUTPUTS_HEIGHT),
        _ => Some(2),
    }
}

/// How many notes the coinbase of block `height` of `network` may create:
/// one before the upgrade, [`crate::model::MAX_COINBASE_OUTPUTS`] from it on.
/// The consensus rule of the upgrade.
pub fn coinbase_outputs_allowed(network: u8, height: u32) -> usize {
    if coinbase_outputs_height(network).is_some_and(|from| height >= from) {
        crate::model::MAX_COINBASE_OUTPUTS
    } else {
        1
    }
}

/// First block of the testnet where a coinbase must carry `Digest::ZERO` as
/// its anchor (`ZB-SP2ZJ3`). Left `None` until a coordinated activation
/// height is scheduled so running testnet nodes never fork unexpectedly.
pub const TESTNET_COINBASE_ANCHOR_HEIGHT: Option<u32> = None;
/// Low activation height on regtest so tests rehearse both before and after.
pub const REGTEST_COINBASE_ANCHOR_HEIGHT: u32 = 8;

/// First block of `network` where coinbase `statement.anchor` must be zero.
/// Mainnet enforces it from block 1.
pub fn coinbase_anchor_height(network: u8) -> Option<u32> {
    match network {
        2 => TESTNET_COINBASE_ANCHOR_HEIGHT,
        3 => Some(REGTEST_COINBASE_ANCHOR_HEIGHT),
        _ => Some(1),
    }
}

/// Whether block `height` of `network` requires `statement.anchor == Digest::ZERO`
/// on its coinbase.
pub fn coinbase_zero_anchor_required(network: u8, height: u32) -> bool {
    coinbase_anchor_height(network).is_some_and(|from| height >= from)
}

/// An incremental note tree: the left nodes that still wait for a right
/// sibling, one per set bit of `count`. Enough to append and compute the root
/// of the full tree, so a node keeps this per block instead of every note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frontier {
    count: u64,
    ommers: Vec<Option<Digest>>,
}
impl Default for Frontier {
    fn default() -> Self {
        Self {
            count: 0,
            ommers: vec![None; DEPTH],
        }
    }
}
impl Frontier {
    pub fn len(&self) -> u64 {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn append(&mut self, network: u8, leaf: Digest) -> Result<(), Error> {
        let _ = leaf.fields()?;
        if self.count >= MAX_NOTES || self.ommers.len() != DEPTH {
            return Err(Error::Ledger("note tree full"));
        }
        let mut node = leaf;
        for level in 0..DEPTH {
            if (self.count >> level) & 1 == 0 {
                self.ommers[level] = Some(node);
                break;
            }
            let left = self.ommers[level]
                .take()
                .ok_or(Error::Ledger("corrupt frontier"))?;
            node = crypto::parent(network, level, left, node)?;
        }
        self.count += 1;
        Ok(())
    }
    /// The same root as a [`NoteTree`] holding the same notes.
    pub fn root(&self, network: u8) -> Result<Digest, Error> {
        let mut empty = Digest::ZERO;
        let mut acc: Option<Digest> = None;
        for (level, ommer) in self.ommers.iter().enumerate() {
            acc = match (ommer, acc) {
                (Some(left), right) => Some(crypto::parent(
                    network,
                    level,
                    *left,
                    right.unwrap_or(empty),
                )?),
                (None, Some(left)) => Some(crypto::parent(network, level, left, empty)?),
                (None, None) => None,
            };
            empty = crypto::parent(network, level, empty, empty)?;
        }
        Ok(acc.unwrap_or(empty))
    }
}

/// What the ledger rules read and change. [`Ledger`] keeps everything in
/// memory (wallets need every note for their paths); a node keeps a compact
/// state per block and looks the rest up. Both run the same [`apply`].
pub trait LedgerState {
    fn network(&self) -> u8;
    fn height(&self) -> u32;
    fn issued(&self) -> u64;
    fn notes(&self) -> u64;
    fn contains_anchor(&self, root: &Digest) -> bool;
    fn is_spent(&self, nullifier: &Digest) -> Result<bool, Error>;
    /// How many coinbase notes join the tree at `height`.
    fn matured_count(&self, height: u32) -> usize;
    fn take_matured(&mut self, height: u32) -> Vec<Digest>;
    /// Called only once every rule of the block holds.
    fn append(&mut self, note: Digest) -> Result<(), Error>;
    fn defer(&mut self, matures_at: u32, notes: Vec<Digest>);
    fn spend(&mut self, nullifiers: BTreeSet<Digest>);
    /// Closes the block; its final root becomes an anchor.
    fn close(&mut self, height: u32, issued: u64) -> Result<(), Error>;
}

pub fn check_transfer<S: LedgerState + ?Sized>(state: &S, tx: &Transaction) -> Result<(), Error> {
    check_transfer_unproved(state, tx)?;
    tx.verify(
        state.network(),
        state
            .height()
            .checked_add(1)
            .ok_or(Error::Ledger("height overflow"))?,
    )
}

/// Every rule of [`check_transfer`] but the proof: what depends on the block
/// a transfer would enter (its anchor still in the window, its nullifiers
/// unspent, the proof version that block accepts) and the cheap checks of
/// its fee, shape and network. A mempool runs this when the tip changes: the
/// proof, verified once when the transfer came in, does not depend on the
/// tip. [`check_transfer`] runs it first, so the two cannot drift apart.
pub fn check_transfer_unproved<S: LedgerState + ?Sized>(
    state: &S,
    tx: &Transaction,
) -> Result<(), Error> {
    let s = &tx.statement;
    if s.minted != 0 || s.nullifiers.is_empty() {
        return Err(Error::Ledger("expected a transfer"));
    }
    if !state.contains_anchor(&s.anchor) {
        return Err(Error::Ledger("unknown or expired anchor"));
    }
    for nf in &s.nullifiers {
        if state.is_spent(nf)? {
            return Err(Error::Ledger("spent nullifier"));
        }
    }
    if s.fee != conventional_fee(s.nullifiers.len(), s.commitments.len()) {
        return Err(Error::Ledger("fee"));
    }
    // What `Transaction::verify` checks of a transfer before its proof.
    tx.check_shape()?;
    let network = state.network();
    if s.network != network {
        return Err(Error::Network);
    }
    let height = state
        .height()
        .checked_add(1)
        .ok_or(Error::Ledger("height overflow"))?;
    if !proof_version_allowed(network, height, tx.proof.version) {
        return Err(Error::Ledger("proof version"));
    }
    Ok(())
}

/// Validation precedes all mutations. Invalid blocks leave state unchanged.
pub fn apply<S: LedgerState + ?Sized>(
    state: &mut S,
    coinbase: &Transaction,
    transfers: &[Transaction],
) -> Result<(), Error> {
    let height = state
        .height()
        .checked_add(1)
        .ok_or(Error::Ledger("height overflow"))?;
    if transfers.len() > MAX_BLOCK_TRANSACTIONS {
        return Err(Error::Ledger("too many transactions"));
    }
    let bytes = transfers
        .iter()
        .chain(std::iter::once(coinbase))
        .try_fold(0usize, |sum, tx| {
            Ok::<_, Error>(sum.saturating_add(tx.encode()?.len()))
        })?;
    if bytes > MAX_BLOCK_BYTES {
        return Err(Error::Ledger("block byte limit"));
    }
    let mut nullifiers = BTreeSet::new();
    let mut fees = 0u64;
    for tx in transfers {
        check_transfer(state, tx)?;
        fees = fees
            .checked_add(tx.statement.fee)
            .ok_or(Error::Ledger("fee overflow"))?;
        for nf in &tx.statement.nullifiers {
            if !nullifiers.insert(*nf) {
                return Err(Error::DuplicateNullifier);
            }
        }
    }
    let reward = subsidy(height)
        .checked_add(fees)
        .ok_or(Error::Ledger("reward overflow"))?;
    if coinbase.statement.minted != reward || !coinbase.statement.nullifiers.is_empty() {
        return Err(Error::Ledger("coinbase reward"));
    }
    coinbase.verify(state.network(), height)?;
    if height == 1 && !transfers.is_empty() {
        return Err(Error::Ledger("genesis transfers"));
    }
    let issued = state
        .issued()
        .checked_add(subsidy(height))
        .filter(|v| *v <= MAX_SUPPLY)
        .ok_or(Error::Ledger("supply"))?;
    height
        .checked_add(maturity(state.network()))
        .ok_or(Error::Ledger("maturity overflow"))?;
    let inserts = state.matured_count(height)
        + transfers
            .iter()
            .map(|t| t.statement.commitments.len())
            .sum::<usize>()
        + if height == 1 {
            coinbase.statement.commitments.len()
        } else {
            0
        };
    if state.notes() + inserts as u64 > MAX_NOTES {
        return Err(Error::Ledger("note tree full"));
    }
    commit(
        state,
        height,
        issued,
        &coinbase.statement.commitments,
        transfers.iter().flat_map(|tx| &tx.statement.commitments),
        nullifiers,
    )
}

/// Re-applies an already validated block (a node's own canonical chain)
/// without verifying its proofs again: how a wallet rebuilds the full tree.
pub fn replay<S: LedgerState + ?Sized>(
    state: &mut S,
    coinbase: &Transaction,
    transfers: &[Transaction],
) -> Result<(), Error> {
    let height = state
        .height()
        .checked_add(1)
        .ok_or(Error::Ledger("height overflow"))?;
    let issued = state
        .issued()
        .checked_add(subsidy(height))
        .ok_or(Error::Ledger("supply"))?;
    let nullifiers = transfers
        .iter()
        .flat_map(|tx| tx.statement.nullifiers.iter().copied())
        .collect();
    commit(
        state,
        height,
        issued,
        &coinbase.statement.commitments,
        transfers.iter().flat_map(|tx| &tx.statement.commitments),
        nullifiers,
    )
}

/// [`replay`] from a block's effects alone, without its proofs: how a light
/// wallet that reads pages of outputs (see [`crate::scan::ScanPage2`])
/// rebuilds the very tree a node has, to spend from it.
pub fn replay_effects<'a, S: LedgerState + ?Sized>(
    state: &mut S,
    coinbase: &[Digest],
    transfers: impl IntoIterator<Item = (&'a [Digest], &'a [Digest])>,
) -> Result<(), Error> {
    let height = state
        .height()
        .checked_add(1)
        .ok_or(Error::Ledger("height overflow"))?;
    let issued = state
        .issued()
        .checked_add(subsidy(height))
        .ok_or(Error::Ledger("supply"))?;
    let mut outputs = Vec::new();
    let mut nullifiers = BTreeSet::new();
    for (commitments, spent) in transfers {
        outputs.extend_from_slice(commitments);
        nullifiers.extend(spent.iter().copied());
    }
    commit(state, height, issued, coinbase, outputs.iter(), nullifiers)
}

// Every digest was checked by validation. Matured digests came from earlier
// verified coinbases; capacity was checked, so these appends cannot fail.
fn commit<'a, S: LedgerState + ?Sized>(
    state: &mut S,
    height: u32,
    issued: u64,
    coinbase: &[Digest],
    outputs: impl Iterator<Item = &'a Digest>,
    nullifiers: BTreeSet<Digest>,
) -> Result<(), Error> {
    for note in state.take_matured(height) {
        state.append(note)?;
    }
    if height == 1 {
        for note in coinbase {
            state.append(*note)?;
        }
    } else {
        let at = height
            .checked_add(maturity(state.network()))
            .ok_or(Error::Ledger("maturity overflow"))?;
        state.defer(at, coinbase.to_vec());
    }
    for note in outputs {
        state.append(*note)?;
    }
    state.spend(nullifiers);
    state.close(height, issued)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Ledger {
    pub network: u8,
    pub height: u32,
    pub issued: u64,
    pub tree: NoteTree,
    pub spent: BTreeSet<Digest>,
    anchors: VecDeque<Digest>,
    pending: BTreeMap<u32, Vec<Digest>>,
}
impl Ledger {
    pub fn new(network: u8) -> Result<Self, Error> {
        let tree = NoteTree::new(network)?;
        Ok(Self {
            network,
            height: 0,
            issued: 0,
            tree,
            spent: BTreeSet::new(),
            anchors: VecDeque::new(),
            pending: BTreeMap::new(),
        })
    }
    pub fn contains_anchor(&self, root: &Digest) -> bool {
        self.anchors.contains(root)
    }
    pub fn check_transfer(&self, tx: &Transaction) -> Result<(), Error> {
        check_transfer(self, tx)
    }
    pub fn apply(
        &mut self,
        coinbase: &Transaction,
        transfers: &[Transaction],
    ) -> Result<(), Error> {
        apply(self, coinbase, transfers)
    }
    pub fn replay(
        &mut self,
        coinbase: &Transaction,
        transfers: &[Transaction],
    ) -> Result<(), Error> {
        replay(self, coinbase, transfers)
    }
    /// Closes a block whose notes went in with [`NoteTree::push_leaf`]: its
    /// root is not known yet, so it leaves no anchor. [`Self::hash_pushed`]
    /// makes the tree whole again.
    pub fn close_pushed(&mut self, height: u32, issued: u64) {
        self.issued = issued;
        self.height = height;
    }
    /// Hashes the tree up from leaf `from` ([`NoteTree::rehash_from`]) and
    /// makes its root the latest anchor. The blocks closed with
    /// [`Self::close_pushed`] leave none of their own: a wallet reads that
    /// way only far under the tip, where no payment is built.
    pub fn hash_pushed(&mut self, from: u64) -> Result<(), Error> {
        self.tree.rehash_from(from)?;
        self.anchors.push_back(self.tree.root());
        while self.anchors.len() > ANCHOR_WINDOW {
            self.anchors.pop_front();
        }
        Ok(())
    }
}
impl LedgerState for Ledger {
    fn network(&self) -> u8 {
        self.network
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn issued(&self) -> u64 {
        self.issued
    }
    fn notes(&self) -> u64 {
        self.tree.len()
    }
    fn contains_anchor(&self, root: &Digest) -> bool {
        self.anchors.contains(root)
    }
    fn is_spent(&self, nullifier: &Digest) -> Result<bool, Error> {
        Ok(self.spent.contains(nullifier))
    }
    fn matured_count(&self, height: u32) -> usize {
        self.pending.get(&height).map_or(0, Vec::len)
    }
    fn take_matured(&mut self, height: u32) -> Vec<Digest> {
        self.pending.remove(&height).unwrap_or_default()
    }
    fn append(&mut self, note: Digest) -> Result<(), Error> {
        self.tree.append(note).map(|_| ())
    }
    fn defer(&mut self, matures_at: u32, notes: Vec<Digest>) {
        self.pending.insert(matures_at, notes);
    }
    fn spend(&mut self, nullifiers: BTreeSet<Digest>) {
        self.spent.extend(nullifiers);
    }
    fn close(&mut self, height: u32, issued: u64) -> Result<(), Error> {
        self.issued = issued;
        self.height = height;
        self.anchors.push_back(self.tree.root());
        while self.anchors.len() > ANCHOR_WINDOW {
            self.anchors.pop_front();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The network upgrade of the narrow proof, as consensus: a transfer of
    /// version 4 is refused before the switch and accepted from it on; one
    /// of version 3 stays valid for the grace blocks and not after. Wallets
    /// prove with the version of the block they aim at.
    /// The mainnet from its first transfer: version 5, keyed nullifiers. A
    /// payment from the premine is accepted in block 2 and its nullifier is
    /// the one a full view key computes; the same note spent again is not.
    #[test]
    fn the_mainnet_spends_with_version_5_and_keyed_nullifiers() {
        use crate::{
            model::Input,
            transaction::{self, Payment},
            wallet::Account,
            PROOF_V4, PROOF_V5,
        };
        let treasury = Account::from_seed(&[11; 32], 1, 0).unwrap();
        let bob = Account::from_seed(&[12; 32], 1, 0).unwrap();
        let mut ledger = Ledger::new(1).unwrap();
        let genesis = transaction::coinbase(&treasury.address(), PREMINE, 1).unwrap();
        ledger.apply(&genesis, &[]).unwrap();
        let (note, _) = treasury
            .receive(genesis.statement.commitments[0], &genesis.envelopes[0])
            .unwrap();
        assert_eq!(proof_version_for(1, 2), PROOF_V5);
        let fee = conventional_fee(1, 2);
        let pay = |ledger: &Ledger, version: u32| {
            transaction::transfer(
                &treasury,
                ledger.tree.root(),
                vec![Input {
                    key: treasury.spend.clone(),
                    note: note.clone(),
                    path: ledger.tree.path(0).unwrap(),
                }],
                vec![
                    Payment::new(bob.address(), ATOMS),
                    Payment::new(treasury.address(), PREMINE - ATOMS - fee),
                ],
                fee,
                version,
            )
        };
        assert!(pay(&ledger, PROOF_V4).is_err());
        let tx = pay(&ledger, PROOF_V5).unwrap();
        let nk = *treasury.view_key().unwrap().nullifier_key().unwrap();
        assert_eq!(tx.statement.nullifiers[0], note.keyed_nullifier(&nk, 1).unwrap());
        ledger.check_transfer(&tx).unwrap();
        let reward = transaction::coinbase(&bob.address(), subsidy(2) + fee, 2).unwrap();
        ledger.apply(&reward, &[tx.clone()]).unwrap();
        // Spent: the same note again is a double spend.
        assert!(ledger.check_transfer(&pay(&ledger, PROOF_V5).unwrap()).is_err());
    }

    /// T1 on a real ledger: a payment that leaves nothing for the treasury's
    /// outgoing key is valid, and the treasury's full view key sees it anyway,
    /// by its nullifier, as a spend nobody declared.
    #[test]
    fn an_undeclared_mainnet_payment_is_valid_and_its_view_key_sees_it() {
        use crate::{
            model::Input,
            scan::{ScanBlock2, ScanPage2, ScanTransaction2, Viewer},
            transaction::{self, Payment},
            wallet::Account,
            PROOF_V5,
        };
        let treasury = Account::from_seed(&[13; 32], 1, 0).unwrap();
        let bob = Account::from_seed(&[14; 32], 1, 0).unwrap();
        let mut ledger = Ledger::new(1).unwrap();
        let genesis = transaction::coinbase(&treasury.address(), PREMINE, 1).unwrap();
        ledger.apply(&genesis, &[]).unwrap();
        let (note, _) = treasury
            .receive(genesis.statement.commitments[0], &genesis.envelopes[0])
            .unwrap();
        let fee = conventional_fee(1, 2);
        let tx = transaction::transfer_undeclared(
            &treasury,
            ledger.tree.root(),
            vec![Input {
                key: treasury.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(bob.address(), 7 * ATOMS),
                Payment::new(treasury.address(), PREMINE - 7 * ATOMS - fee),
            ],
            fee,
            PROOF_V5,
        )
        .unwrap();
        ledger.check_transfer(&tx).unwrap();
        let reward = transaction::coinbase(&bob.address(), subsidy(2) + fee, 2).unwrap();
        ledger.apply(&reward, &[tx.clone()]).unwrap();

        let block = |height: u32, transactions: Vec<&crate::transaction::Transaction>| ScanBlock2 {
            height,
            hash: format!("{height:064x}"),
            prev_hash: format!("{:064x}", height - 1),
            merkle_root: String::new(),
            state_root: String::new(),
            nonce: 0,
            timestamp: 1_000 + u64::from(height) * 120,
            transactions: transactions.into_iter().map(ScanTransaction2::of).collect(),
        };
        let page = ScanPage2 {
            network: 1,
            tip: 2,
            from: 1,
            blocks: vec![block(1, vec![&genesis]), block(2, vec![&reward, &tx])],
        };
        let page = ScanPage2::decode(&page.encode().unwrap()).unwrap();
        let mut viewer = Viewer::new(treasury.view_key().unwrap());
        viewer.add_page2(&page).unwrap();
        let seen = viewer.balance();
        assert_eq!(seen.balance_atoms, PREMINE - 7 * ATOMS - fee);
        assert_eq!(seen.sent.len(), 1);
        let spend = &seen.sent[0];
        assert_eq!((spend.spent, spend.paid, spend.fee), (PREMINE, 7 * ATOMS, fee));
        assert!(!spend.declared, "the payment left no record for the treasury's key");
    }

    #[test]
    fn the_proof_version_follows_the_upgrade_height() {
        use crate::{
            model::Input,
            transaction::{self, Payment},
            wallet::Account,
            PROOF_V3, PROOF_V4,
        };
        let alice = Account::from_seed(&[1; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 3, 0).unwrap();
        let mut ledger = Ledger::new(3).unwrap();
        let genesis = transaction::coinbase(&alice.address(), PREMINE, 1).unwrap();
        ledger.apply(&genesis, &[]).unwrap();
        let (note, _) = alice
            .receive(genesis.statement.commitments[0], &genesis.envelopes[0])
            .unwrap();
        let grow_to = |ledger: &mut Ledger, height: u32| {
            while ledger.height < height {
                let next = ledger.height + 1;
                let reward = transaction::coinbase(&bob.address(), subsidy(next), next).unwrap();
                ledger.apply(&reward, &[]).unwrap();
            }
        };
        let fee = conventional_fee(1, 2);
        let pay = |ledger: &Ledger, version: u32| {
            transaction::transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note: note.clone(),
                    path: ledger.tree.path(0).unwrap(),
                }],
                vec![
                    Payment::new(bob.address(), ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - fee),
                ],
                fee,
                version,
            )
            .unwrap()
        };
        let switch = REGTEST_PROOF_V4_HEIGHT;
        // The block before the switch: version 3 only.
        grow_to(&mut ledger, switch - 2);
        assert_eq!(proof_version_for(3, switch - 1), PROOF_V3);
        assert!(matches!(
            ledger.check_transfer(&pay(&ledger, PROOF_V4)),
            Err(Error::Ledger("proof version"))
        ));
        ledger.check_transfer(&pay(&ledger, PROOF_V3)).unwrap();
        // The switch: both, and wallets move to version 4.
        grow_to(&mut ledger, switch - 1);
        assert_eq!(proof_version_for(3, switch), PROOF_V4);
        ledger.check_transfer(&pay(&ledger, PROOF_V4)).unwrap();
        ledger.check_transfer(&pay(&ledger, PROOF_V3)).unwrap();
        // After the grace: version 4 only.
        grow_to(&mut ledger, switch + PROOF_V3_GRACE - 1);
        ledger.check_transfer(&pay(&ledger, PROOF_V4)).unwrap();
        assert!(matches!(
            ledger.check_transfer(&pay(&ledger, PROOF_V3)),
            Err(Error::Ledger("proof version"))
        ));
        // No other version, ever; and the mainnet has version 5 alone.
        assert!(!proof_version_allowed(3, switch, 5));
        assert!(!proof_version_allowed(2, TESTNET_PROOF_V4_HEIGHT + 1, 5));
        assert!(!proof_version_allowed(1, 1, PROOF_V3));
        assert!(!proof_version_allowed(1, 1, PROOF_V4));
        assert!(proof_version_allowed(1, 1, 5));
        assert_eq!(proof_v4_height(2), TESTNET_PROOF_V4_HEIGHT);
    }
    /// A coinbase that pays several miners is refused before the upgrade,
    /// leaving the ledger as it was; from it on, every share matures with
    /// the block and its owner spends it like any reward.
    #[test]
    fn a_shared_coinbase_matures_and_each_share_is_spent() {
        use crate::{
            model::Input,
            transaction::{self, Payment},
            wallet::Account,
        };
        let alice = Account::from_seed(&[1; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 3, 0).unwrap();
        let carol = Account::from_seed(&[3; 32], 3, 0).unwrap();
        let mut ledger = Ledger::new(3).unwrap();
        let genesis = transaction::coinbase(&alice.address(), PREMINE, 1).unwrap();
        ledger.apply(&genesis, &[]).unwrap();
        let upgrade = REGTEST_COINBASE_OUTPUTS_HEIGHT;
        while ledger.height < upgrade - 2 {
            let next = ledger.height + 1;
            let reward = transaction::coinbase(&bob.address(), subsidy(next), next).unwrap();
            ledger.apply(&reward, &[]).unwrap();
        }
        let shared = |height: u32| {
            transaction::coinbase_paying(
                &[
                    Payment::new(bob.address(), 5 * ATOMS),
                    Payment::new(carol.address(), subsidy(height) - 5 * ATOMS),
                ],
                height,
            )
            .unwrap()
        };
        let before = postcard::to_allocvec(&ledger).unwrap();
        assert!(matches!(
            ledger.apply(&shared(upgrade - 1), &[]),
            Err(Error::Ledger("coinbase outputs"))
        ));
        assert_eq!(postcard::to_allocvec(&ledger).unwrap(), before);
        let reward = transaction::coinbase(&bob.address(), subsidy(upgrade - 1), upgrade - 1).unwrap();
        ledger.apply(&reward, &[]).unwrap();

        // The upgrade's block pays both; neither share is spendable yet.
        let cb = shared(upgrade);
        ledger.apply(&cb, &[]).unwrap();
        let notes = ledger.tree.len();
        while ledger.height < upgrade + maturity(3) {
            let next = ledger.height + 1;
            let reward = transaction::coinbase(&bob.address(), subsidy(next), next).unwrap();
            ledger.apply(&reward, &[]).unwrap();
        }
        // Both shares joined the tree together, in their order.
        let position = |cm: Digest| {
            (0..ledger.tree.len() as u32).find(|&i| ledger.tree.commitment(i) == Some(cm))
        };
        let first = position(cm_of(&cb, 0)).expect("bob's share in the tree");
        assert_eq!(position(cm_of(&cb, 1)), Some(first + 1));
        assert!(u64::from(first) >= notes);

        // Carol spends hers, the second output, like any reward.
        let (note, _) = carol.receive(cm_of(&cb, 1), &cb.envelopes[1]).unwrap();
        assert_eq!(note.value, 7 * ATOMS);
        let fee = conventional_fee(1, 2);
        let payment = transaction::transfer(
            &carol,
            ledger.tree.root(),
            vec![Input {
                key: carol.spend.clone(),
                note,
                path: ledger.tree.path(first + 1).unwrap(),
            }],
            vec![
                Payment::new(alice.address(), 2 * ATOMS),
                Payment::new(carol.address(), 5 * ATOMS - fee),
            ],
            fee,
            proof_version_for(3, ledger.height + 1),
        )
        .unwrap();
        ledger.check_transfer(&payment).unwrap();
        let next = ledger.height + 1;
        let reward = transaction::coinbase(&bob.address(), subsidy(next) + fee, next).unwrap();
        ledger.apply(&reward, &[payment]).unwrap();
    }

    /// The mainnet's ledger from its premine on, as it will run on launch
    /// day: block 1 pays the premine to one address and carries nothing
    /// else; the premine is spendable in block 2; from block 2 a coinbase
    /// may pay several miners, exactly the subsidy plus the fees; and every
    /// share joins the tree 60 blocks later. A refused block changes nothing.
    #[test]
    fn the_mainnet_ledger_from_the_premine_on() {
        use crate::{
            model::Input,
            transaction::{self, Payment},
            wallet::Account,
        };
        const MAINNET: u8 = 1;
        let cold = Account::from_seed(&[11; 32], MAINNET, 0).unwrap();
        let miner_a = Account::from_seed(&[12; 32], MAINNET, 0).unwrap();
        let miner_b = Account::from_seed(&[13; 32], MAINNET, 0).unwrap();
        assert_eq!(maturity(MAINNET), 60);
        assert_eq!((subsidy(1), subsidy(2)), (PREMINE, 12 * ATOMS));
        assert_eq!(coinbase_outputs_allowed(MAINNET, 2), crate::model::MAX_COINBASE_OUTPUTS);
        let mut ledger = Ledger::new(MAINNET).unwrap();
        let unchanged = |ledger: &Ledger, before: &[u8]| {
            assert_eq!(postcard::to_allocvec(ledger).unwrap(), before);
        };

        // Block 1: the premine to one address, not shared.
        let before = postcard::to_allocvec(&ledger).unwrap();
        let shared_premine = transaction::coinbase_paying(
            &[
                Payment::new(cold.address(), PREMINE - ATOMS),
                Payment::new(miner_a.address(), ATOMS),
            ],
            1,
        )
        .unwrap();
        assert!(matches!(
            ledger.apply(&shared_premine, &[]),
            Err(Error::Ledger("coinbase outputs"))
        ));
        let more = transaction::coinbase(&cold.address(), PREMINE + 1, 1).unwrap();
        assert!(matches!(ledger.apply(&more, &[]), Err(Error::Ledger("coinbase reward"))));
        unchanged(&ledger, &before);
        let genesis = transaction::coinbase(&cold.address(), PREMINE, 1).unwrap();
        ledger.apply(&genesis, &[]).unwrap();
        // The premine is in the tree at once.
        assert_eq!((ledger.issued, ledger.tree.len()), (PREMINE, 1));

        // Block 2 spends from the premine and pays two miners.
        let (note, _) = cold.receive(cm_of(&genesis, 0), &genesis.envelopes[0]).unwrap();
        let fee = conventional_fee(1, 2);
        let payment = transaction::transfer(
            &cold,
            ledger.tree.root(),
            vec![Input {
                key: cold.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(miner_a.address(), ATOMS),
                Payment::new(cold.address(), PREMINE - ATOMS - fee),
            ],
            fee,
            proof_version_for(MAINNET, 2),
        )
        .unwrap();
        let reward = |extra: u64| {
            transaction::coinbase_paying(
                &[
                    Payment::new(miner_a.address(), 9 * ATOMS),
                    Payment::new(miner_b.address(), 3 * ATOMS + extra),
                ],
                2,
            )
            .unwrap()
        };
        // The shares add up to the subsidy plus the fees, not a unit more
        // or less.
        let before = postcard::to_allocvec(&ledger).unwrap();
        for wrong in [reward(0), reward(fee + 1)] {
            assert!(matches!(
                ledger.apply(&wrong, std::slice::from_ref(&payment)),
                Err(Error::Ledger("coinbase reward"))
            ));
            unchanged(&ledger, &before);
        }
        let block2 = reward(fee);
        ledger.apply(&block2, &[payment]).unwrap();
        assert_eq!(ledger.issued, PREMINE + 12 * ATOMS);
        // The payment's two outputs are in the tree; the shares are not.
        assert_eq!(ledger.tree.len(), 3);

        // The shares wait 60 blocks: block 62 adds them.
        let position = |ledger: &Ledger, cm: Digest| {
            (0..ledger.tree.len() as u32).find(|&i| ledger.tree.commitment(i) == Some(cm))
        };
        while ledger.height < 2 + maturity(MAINNET) {
            let next = ledger.height + 1;
            assert_eq!(position(&ledger, cm_of(&block2, 0)), None, "matured before block {next}");
            let cb = transaction::coinbase(&miner_b.address(), subsidy(next), next).unwrap();
            ledger.apply(&cb, &[]).unwrap();
        }
        let first = position(&ledger, cm_of(&block2, 0)).expect("the first share matured");
        assert_eq!(position(&ledger, cm_of(&block2, 1)), Some(first + 1));
        let (share, _) = miner_b.receive(cm_of(&block2, 1), &block2.envelopes[1]).unwrap();
        assert_eq!(share.value, 3 * ATOMS + fee);
        // Blocks 2 to 62: 61 subsidies of 12 ZOKA.
        assert_eq!(ledger.issued, PREMINE + 61 * 12 * ATOMS);
    }

    fn cm_of(tx: &Transaction, index: usize) -> Digest {
        tx.statement.commitments[index]
    }

    #[test]
    fn a_stored_tree_is_checked_before_it_is_used() {
        let mut tree = NoteTree::new(3).unwrap();
        for note in 1..=5 {
            tree.append(Digest([note; crate::crypto::WORDS])).unwrap();
        }
        let stored = |tree: &NoteTree| {
            postcard::to_allocvec(&(tree.network, tree.count, &tree.levels, &tree.empty)).unwrap()
        };
        let read = |bytes: &[u8]| postcard::from_bytes::<NoteTree>(bytes);
        let again = read(&stored(&tree)).unwrap();
        assert_eq!(again.root(), tree.root());
        assert_eq!(stored(&again), postcard::to_allocvec(&tree).unwrap());

        // Found by fuzzing a wallet's state file: a tree one level short
        // used to be accepted, and `root` then indexed past its end.
        let mut short = tree.clone();
        short.levels.pop();
        assert!(read(&stored(&short)).is_err());
        let mut tall = tree.clone();
        tall.levels.push(BTreeMap::new());
        assert!(read(&stored(&tall)).is_err());
        // More leaves than nodes, a node where the tree has none, a leaf
        // that is not a field element and another network's empty subtrees.
        let mut counted = tree.clone();
        counted.count += 1;
        assert!(read(&stored(&counted)).is_err());
        let mut stray = tree.clone();
        let leaf = stray.levels[0].remove(&4).unwrap();
        stray.levels[0].insert(9, leaf);
        assert!(read(&stored(&stray)).is_err());
        let mut wide = tree.clone();
        wide.levels[0].insert(0, Digest([u32::MAX; crate::crypto::WORDS]));
        assert!(read(&stored(&wide)).is_err());
        let mut foreign = tree.clone();
        foreign.network = 2;
        assert!(read(&stored(&foreign)).is_err());
        assert!(read(&stored(&NoteTree::new(3).unwrap())).is_ok());
    }

    #[test]
    fn merkle_paths_follow_append_and_detect_another_position() {
        let mut tree = NoteTree::new(3).unwrap();
        for i in 0..17 {
            tree.append(Digest([i + 1; 16])).unwrap();
        }
        for i in 0..17 {
            let leaf = tree.commitment(i).unwrap();
            let path = tree.path(i).unwrap();
            assert_eq!(path.root(3, leaf).unwrap(), tree.root());
        }
        let mut path = tree.path(3).unwrap();
        path.index = 4;
        assert_ne!(
            path.root(3, tree.commitment(3).unwrap()).unwrap(),
            tree.root()
        );
    }
    #[test]
    fn a_frontier_has_the_root_of_the_full_tree() {
        let mut tree = NoteTree::new(3).unwrap();
        let mut frontier = Frontier::default();
        assert_eq!(frontier.root(3).unwrap(), tree.root());
        for i in 0..70u32 {
            let leaf = Digest([i + 7; 16]);
            tree.append(leaf).unwrap();
            frontier.append(3, leaf).unwrap();
            assert_eq!(frontier.root(3).unwrap(), tree.root(), "{} notes", i + 1);
        }
        assert_eq!(frontier.len(), 70);
        assert_ne!(
            Frontier::default().root(2).unwrap(),
            Frontier::default().root(3).unwrap()
        );
    }
    #[test]
    fn schedule_stops_at_the_supply_cap() {
        assert_eq!(
            PREMINE + 1_051_200 * 12 * ATOMS + 897_600 * 6 * ATOMS,
            MAX_SUPPLY
        );
        assert_eq!(subsidy(1), PREMINE);
        assert_eq!(subsidy(1_051_201), 12 * ATOMS);
        assert_eq!(subsidy(1_051_202), 6 * ATOMS);
        assert_eq!(subsidy(1_948_801), 6 * ATOMS);
        assert_eq!(subsidy(1_948_802), 0);
    }

    /// Points 1 and 2 of the review of 10/11: a transfer takes one of three
    /// shapes, pays the exact fee of its shape and names no expiry, so none
    /// of the three tells payers apart.
    #[test]
    fn a_transfer_has_a_fixed_shape_an_exact_fee_and_no_expiry() {
        use crate::{
            crypto::WORDS,
            model::{transfer_inputs, Input, TRANSFER_OUTPUTS},
            transaction::{self, Payment, Transaction},
            wallet::Account,
        };
        assert_eq!(
            [1, 2, 3, 4, 5, 8, 9].map(transfer_inputs),
            [Some(2), Some(2), Some(4), Some(4), Some(8), Some(8), None]
        );
        assert_eq!(
            [1, 2, 3, 5, 8].map(|n| conventional_fee(n, TRANSFER_OUTPUTS)),
            [200, 200, 400, 800, 800]
        );

        let alice = Account::from_seed(&[1; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 3, 0).unwrap();
        let mut ledger = Ledger::new(3).unwrap();
        let genesis = transaction::coinbase(&alice.address(), PREMINE, 1).unwrap();
        ledger.apply(&genesis, &[]).unwrap();
        let (note, _) = alice
            .receive(genesis.statement.commitments[0], &genesis.envelopes[0])
            .unwrap();
        let fee = conventional_fee(1, 2);
        let payment = transaction::transfer(
            &alice,
            ledger.tree.root(),
            vec![Input {
                key: alice.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(bob.address(), ATOMS),
                Payment::new(alice.address(), PREMINE - ATOMS - fee),
            ],
            fee,
            proof_version_for(3, 2),
        )
        .unwrap();
        // One note spent, two published: the other one pads the shape.
        assert_eq!(payment.statement.nullifiers.len(), 2);
        assert_eq!(payment.statement.commitments.len(), 2);
        assert_eq!((payment.statement.fee, payment.height), (200, 0));
        ledger.check_transfer(&payment).unwrap();

        let resealed = |mut tx: Transaction| {
            tx.statement.binding = tx.effects_digest().unwrap();
            tx
        };
        // Another fee, a higher one too, is refused before the proof is read.
        for other in [199, 201, 400] {
            let mut tx = payment.clone();
            tx.statement.fee = other;
            assert!(
                matches!(
                    ledger.check_transfer(&resealed(tx)),
                    Err(Error::Ledger("fee"))
                ),
                "fee {other}"
            );
        }
        // An expiry of its own makes it no transfer at all.
        let mut tx = payment.clone();
        tx.height = 10;
        let tx = resealed(tx);
        assert!(matches!(tx.check_shape(), Err(Error::Shape)));
        assert!(Transaction::decode(&tx.encode().unwrap()).is_err());
        // Neither does any other shape, whatever its proof.
        for (inputs, outputs) in [(1, 2), (3, 2), (2, 1), (2, 3), (16, 2)] {
            let mut statement = payment.statement.clone();
            statement.nullifiers = (0..inputs).map(|i| Digest([i + 1; WORDS])).collect();
            statement.commitments = (0..outputs).map(|i| Digest([i + 50; WORDS])).collect();
            assert!(
                matches!(statement.validate(), Err(Error::Shape)),
                "{inputs}x{outputs}"
            );
        }
    }

    #[test]
    fn encrypted_payment_maturity_replay_and_atomic_rejection() {
        use crate::{
            model::Input,
            transaction::{self, Payment},
            wallet::Account,
        };
        let alice = Account::from_seed(&[1; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 3, 0).unwrap();
        let mut ledger = Ledger::new(3).unwrap();
        let genesis = transaction::coinbase(&alice.address(), PREMINE, 1).unwrap();
        ledger.apply(&genesis, &[]).unwrap();
        let cm = genesis.statement.commitments[0];
        let (note, _) = alice.receive(cm, &genesis.envelopes[0]).unwrap();
        let fee = conventional_fee(1, 2);
        let payment = transaction::transfer(
            &alice,
            ledger.tree.root(),
            vec![Input {
                key: alice.spend.clone(),
                note,
                path: ledger.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(bob.address(), 42 * ATOMS),
                Payment::new(alice.address(), PREMINE - 42 * ATOMS - fee),
            ],
            fee,
            proof_version_for(3, 2),
        )
        .unwrap();
        let payment = Transaction::decode(&payment.encode().unwrap()).unwrap();
        let mut extra = payment.encode().unwrap();
        extra.push(0);
        assert!(Transaction::decode(&extra).is_err());
        let mut overlong = payment.encode().unwrap();
        // The statement's version, 3, also written as the overlong 0x83 0x00.
        assert_eq!(overlong[0], 3);
        overlong[0] = 0x83;
        overlong.insert(1, 0);
        assert!(Transaction::decode(&overlong).is_err());
        ledger.check_transfer(&payment).unwrap();
        let reward = transaction::coinbase(&bob.address(), subsidy(2) + fee, 2).unwrap();
        let before = postcard::to_allocvec(&ledger).unwrap();
        assert!(ledger
            .apply(&reward, &[payment.clone(), payment.clone()])
            .is_err());
        assert_eq!(postcard::to_allocvec(&ledger).unwrap(), before);
        let mut inflated = reward.clone();
        inflated.statement.minted += 1;
        assert!(ledger.apply(&inflated, &[payment.clone()]).is_err());
        assert_eq!(postcard::to_allocvec(&ledger).unwrap(), before);
        ledger.apply(&reward, &[payment.clone()]).unwrap();
        assert!(ledger.check_transfer(&payment).is_err());
        assert_eq!(ledger.tree.len(), 3, "coinbase must still be immature");
        let (received, _) = bob
            .receive(payment.statement.commitments[0], &payment.envelopes[0])
            .unwrap();
        assert_eq!(received.value, 42 * ATOMS);
        assert!(alice
            .receive(payment.statement.commitments[0], &payment.envelopes[0])
            .is_err());
        let (sent, _) = alice
            .recover_sent(payment.statement.commitments[0], &payment.envelopes[0])
            .unwrap();
        assert_eq!(sent.value, received.value);
        for height in 3..=4 {
            let cb = transaction::coinbase(&alice.address(), subsidy(height), height).unwrap();
            ledger.apply(&cb, &[]).unwrap();
        }
        assert_eq!(ledger.tree.len(), 4);
        assert_eq!(
            ledger.tree.commitment(3),
            Some(reward.statement.commitments[0])
        );
        assert_eq!(
            ledger.issued,
            PREMINE + 3 * 12 * ATOMS,
            "fees are not issuance"
        );
        let path = ledger.tree.path(3).unwrap();
        assert_eq!(
            path.root(3, reward.statement.commitments[0]).unwrap(),
            ledger.tree.root()
        );
    }
    /// Leaves pushed in batches of any size and hashed up once per batch
    /// give the tree [`NoteTree::append`] gives, node for node: the light
    /// wallet reads far under the tip that way and must end up with the
    /// tree every node has.
    #[test]
    fn leaves_pushed_then_hashed_make_the_appended_tree() {
        let mut seed = 0x1312_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as u32
        };
        let mut appended = NoteTree::new(3).unwrap();
        let mut pushed = NoteTree::new(3).unwrap();
        // Empty batches, single leaves and long runs, past several powers
        // of two.
        for batch in [0usize, 1, 1, 2, 3, 0, 5, 8, 13, 1, 64, 100, 7, 300] {
            let from = pushed.len();
            for _ in 0..batch {
                let note = Digest(std::array::from_fn(|_| next() % 0x7f00_0000));
                assert_eq!(
                    appended.append(note).unwrap(),
                    pushed.push_leaf(note).unwrap()
                );
            }
            pushed.rehash_from(from).unwrap();
            assert_eq!(pushed.levels, appended.levels);
            assert_eq!(pushed.root(), appended.root());
        }
        assert_eq!(pushed.len(), 505);
        // What a state file keeps is the same, and opens.
        let bytes = postcard::to_allocvec(&pushed).unwrap();
        assert_eq!(bytes, postcard::to_allocvec(&appended).unwrap());
        assert!(postcard::from_bytes::<NoteTree>(&bytes).is_ok());
        // Hashing again from any leaf changes nothing.
        pushed.rehash_from(0).unwrap();
        pushed.rehash_from(504).unwrap();
        pushed.rehash_from(505).unwrap();
        assert_eq!(pushed.levels, appended.levels);
    }
}
