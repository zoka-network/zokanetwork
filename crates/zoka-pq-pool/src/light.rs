//! A wallet that spends without a node of its own: a phone, say.
//!
//! It reads the chain as pages of outputs and nullifiers ([`ScanPage2`]) and
//! replays them with the ledger's own [`replay_effects`], so its note tree is
//! the one every node has. Its anchors and Merkle paths come from that copy:
//! nobody learns which note it spends. The pages carry no proofs, so the
//! wallet trusts whoever serves them about what is canonical, as a view key
//! does; a payment built on a wrong tree is refused by the network, never
//! accepted.
use crate::{
    commitment::{accumulate, block_hash, state_root, Committed},
    crypto::Digest,
    ledger::{conventional_fee, replay_effects, Ledger, LedgerState, MAX_BLOCK_TRANSACTIONS},
    model::{Input, MerklePath, Note, MAX_INPUTS, TRANSFER_INPUTS, TRANSFER_OUTPUTS},
    scan::{memo_text, ScanBlock2, ScanPage2, ScanTransaction2},
    transaction::{self, Payment, Transaction},
    wallet::{Account, Address, MEMO_BYTES},
    Error,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Blocks this far under the tip are taken as final: the wallet keeps a copy
/// of its state there to go back to if the chain moves to another branch.
pub const SETTLE_DEPTH: u32 = 100;
/// Blocks between two such copies.
const SETTLE_STEP: u32 = 100;
/// Blocks this far under the tip are read in a hurry: their notes go into
/// the tree without hashing it up, and the tree is hashed once and checked
/// against the header of the last such block (before a copy, before an
/// exact block and at the end of each page). Hashing each node once and not
/// once per note under it takes the tree from 9 of the 15 s of a first read
/// of the testnet (24,000 notes) to under one. The blocks a branch change
/// can replay and the last [`crate::ledger::ANCHOR_WINDOW`] anchors are
/// always read exactly, each against its own header.
const EXACT_DEPTH: u32 = 2 * SETTLE_DEPTH + crate::ledger::ANCHOR_WINDOW as u32;
/// A payment can be mined for this many blocks after the one it was built
/// on: while its anchor is in the ledger's window. It carries no expiry of
/// its own.
pub const PAYMENT_LIFETIME: u32 = crate::ledger::ANCHOR_WINDOW as u32;
/// Hashes of the last blocks read, to confirm a checkpoint at any of them.
const RECENT_HASHES: usize = 1024;
/// How many receive addresses one wallet can have: the accounts `0..n` of its
/// seed. Two people paid at two addresses cannot tell they paid the same
/// wallet, but each address is one more decryption for every output read,
/// so there are few.
pub const MAX_ADDRESSES: u32 = 8;
/// The first byte of [`LightWallet::encode`]: a state saved by another
/// version (the v2 testnet's, say) is refused, not misread, and the wallet
/// reads the chain again. 4 (5.1.1): each note keeps its transaction, its
/// integrated-address tag and whether it is change, and several payments can
/// be pending at once. 5 (bug bounty, 26/12/2026): the payments each block
/// took off the pending list, to hold them again if that block is undone,
/// and the hashes a signed checkpoint confirmed that a rewind undid.
/// 6 (bug bounty, 27/12/2026): consecutive rewinds to the same settled copy,
/// so a reorganization deeper than `SETTLE_DEPTH` surfaces an explicit error
/// instead of stalling silently. Formats 4 and 5 are still read.
pub(crate) const STATE_FORMAT: u8 = 6;
/// Consecutive rewinds to the same settled height before reporting a deep reorg.
const MAX_REORG_STALLS: u32 = 3;
/// Why a wallet stuck rewinding to the same settled copy reports an error
/// without wiping its state or pending payments.
const DEEP_REORG_STALL: &str =
    "the chain reorganized deeper than this wallet's settled copy: check your page source or rescan from block 1";
/// Why a page that leaves the chain at or under the signed checkpoint the
/// wallet confirmed is refused.
const BELOW_CHECKPOINT: &str =
    "the page leaves the chain under the checkpoint the team signed: read again from another source";

/// A note the wallet received, spent or not.
#[derive(Clone, Serialize, Deserialize)]
pub struct OwnedNote {
    /// The address it came to: the account index of the seed.
    pub account: u32,
    pub note: Note,
    pub commitment: Digest,
    pub nullifier: Digest,
    /// Its place in the tree; `None` while a coinbase matures.
    pub index: Option<u32>,
    pub height: u32,
    pub coinbase: bool,
    /// The transaction that created it.
    pub txid: [u8; 32],
    /// The customer tag of a payment to an integrated address
    /// ([`crate::integrated`]), read from its memo.
    pub tag: Option<u64>,
    /// The change of a payment the wallet made, as the mark the wallet
    /// writes in its memo says (the same rule as
    /// [`crate::wallet::IncomingViewKey::is_change`]): not a deposit.
    pub change: bool,
}

/// One transaction that touched the wallet.
#[derive(Clone, Serialize, Deserialize)]
pub struct Movement {
    pub txid: [u8; 32],
    pub height: u32,
    pub timestamp: u64,
    pub coinbase: bool,
    /// What it brought to the wallet, change included.
    pub received: u64,
    /// What the wallet's notes it consumed were worth.
    pub spent: u64,
    /// Its fee when the wallet paid it.
    pub fee: u64,
    /// The memo of what it brought, or of what the wallet paid.
    pub memo: String,
}
impl Movement {
    /// The customer tag its memo carries, if it was paid to an integrated
    /// address. Per note, [`OwnedNote::tag`] is the one to credit.
    pub fn tag(&self) -> Option<u64> {
        crate::integrated::memo_tag(&self.memo)
    }
    /// What it paid to others: zero unless the wallet sent it.
    pub fn paid(&self) -> u64 {
        self.spent
            .saturating_sub(self.received)
            .saturating_sub(self.fee)
    }
}

/// A payment built and handed to the network: its inputs stay out of the
/// balance until it is mined or expires.
#[derive(Clone, Serialize, Deserialize)]
pub struct Pending {
    pub txid: [u8; 32],
    pub nullifiers: Vec<Digest>,
    pub expiry: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LightBalance {
    /// The last block read, and the tip the last page reported.
    pub height: u32,
    pub tip: u32,
    pub spendable_atoms: u64,
    pub immature_atoms: u64,
    pub reserved_atoms: u64,
    /// The most one payment can send now (eight inputs, less its fee).
    pub max_sendable_atoms: u64,
    /// The most the wallet can send across all spendable notes by splitting
    /// into payments of up to eight inputs each (exact fees deducted).
    pub max_sendable_all_atoms: u64,
    /// How many payments sending [`Self::max_sendable_all_atoms`] takes.
    pub max_sendable_all_txs: usize,
    /// Total fee for sending [`Self::max_sendable_all_atoms`].
    pub max_sendable_all_fee_atoms: u64,
    /// Count of mature unreserved notes available to spend right now.
    pub spendable_notes: usize,
    pub notes: usize,
    pub pending: bool,
    /// The highest block confirmed by a checkpoint the team signed (0 if
    /// none yet): up to there, what the wallet read is the chain.
    pub verified: u32,
}

/// Fee and shape summary for a payment that may split across multiple
/// transactions of up to [`MAX_INPUTS`] notes each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MultiQuote {
    pub fee_atoms: u64,
    pub inputs: usize,
    pub change_atoms: u64,
    pub transactions: usize,
    pub tx_fees_atoms: Vec<u64>,
}

/// What a block left: the part a reorganisation takes back.
#[derive(Clone, Serialize, Deserialize)]
struct State {
    ledger: Ledger,
    /// The hash of the last block read.
    hash: String,
    /// The nullifier accumulator its header commits to.
    accumulator: [u8; 32],
    /// The last blocks' hashes, oldest first.
    hashes: VecDeque<(u32, String)>,
    notes: Vec<OwnedNote>,
    history: Vec<Movement>,
}
impl State {
    fn new(network: u8) -> Result<Self, Error> {
        Ok(Self {
            ledger: Ledger::new(network)?,
            hash: String::new(),
            accumulator: [0; 32],
            hashes: VecDeque::new(),
            notes: Vec::new(),
            history: Vec::new(),
        })
    }
    fn unspent(&self) -> impl Iterator<Item = &OwnedNote> {
        self.notes
            .iter()
            .filter(|owned| !self.ledger.spent.contains(&owned.nullifier))
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LightWallet {
    network: u8,
    /// Outputs of earlier blocks are not opened: a fresh wallet's own
    /// height. The tree is still built from block 1.
    birth: u32,
    tip: u32,
    current: State,
    settled: Option<State>,
    /// A copy taken near the tip, waiting to become the settled one.
    recent: Option<State>,
    /// Payments handed to the network and not mined yet, oldest first. Each
    /// holds its own notes, so several can be on their way at once.
    pending: Vec<Pending>,
    /// See [`LightBalance::verified`].
    verified: u32,
    /// How many addresses it reads for: the accounts `0..addresses`.
    addresses: u32,
    /// Blocks read in a hurry ([`EXACT_DEPTH`]) and not checked yet. Only
    /// while a page is read: never saved.
    #[serde(skip)]
    hurried: Option<Hurried>,
    /// The payments that left `pending` and the block that took each out:
    /// mined in it, or expired at it. Bug bounty ZQ-04A and #24 (26/12/2026):
    /// a branch change that undid that block restored the copy of the state
    /// but not the list, so a payment still valid on the new branch lost its
    /// notes and the RPC called it `expired`; the exchange paid the order
    /// again with another note and both payments could be mined. A rewind
    /// now holds again what the undone blocks dropped. Kept while those
    /// blocks can be undone ([`Self::forget_final_drops`]).
    dropped: Vec<(u32, Pending)>,
    /// The hashes of the blocks above the state and at or under the signed
    /// checkpoint (`verified`), oldest first: a rewind undid them, and the
    /// pages read again up to the checkpoint must be these very blocks.
    /// Empty while the state is at or above it ([`Self::keep_confirmed`]).
    confirmed: VecDeque<(u32, String)>,
    /// `(settled_height, count)` of consecutive rewinds to the same settled
    /// copy without advancing past it, to surface deep-reorg stalls cleanly.
    reorg_stalls: Option<(u32, u32)>,
}

/// A state of format 5, read to carry it over to format 6.
#[derive(Deserialize)]
struct StateV5 {
    network: u8,
    birth: u32,
    tip: u32,
    current: State,
    settled: Option<State>,
    recent: Option<State>,
    pending: Vec<Pending>,
    verified: u32,
    addresses: u32,
    dropped: Vec<(u32, Pending)>,
    confirmed: VecDeque<(u32, String)>,
}
impl From<StateV5> for LightWallet {
    fn from(old: StateV5) -> Self {
        Self {
            network: old.network,
            birth: old.birth,
            tip: old.tip,
            current: old.current,
            settled: old.settled,
            recent: old.recent,
            pending: old.pending,
            verified: old.verified,
            addresses: old.addresses,
            hurried: None,
            dropped: old.dropped,
            confirmed: old.confirmed,
            reorg_stalls: None,
        }
    }
}

/// A state of format 4 (5.1.1 to 5.5.1), field by field: read to carry it
/// over to the current format, never written. It knew nothing of the
/// payments a block had dropped.
#[derive(Deserialize)]
struct StateV4 {
    network: u8,
    birth: u32,
    tip: u32,
    current: State,
    settled: Option<State>,
    recent: Option<State>,
    pending: Vec<Pending>,
    verified: u32,
    addresses: u32,
}
impl From<StateV4> for LightWallet {
    fn from(old: StateV4) -> Self {
        Self {
            network: old.network,
            birth: old.birth,
            tip: old.tip,
            current: old.current,
            settled: old.settled,
            recent: old.recent,
            pending: old.pending,
            verified: old.verified,
            addresses: old.addresses,
            hurried: None,
            dropped: Vec::new(),
            confirmed: VecDeque::new(),
            reorg_stalls: None,
        }
    }
}

/// The blocks read in a hurry since the tree was last hashed.
#[derive(Clone)]
struct Hurried {
    /// The first note they added to the tree.
    from: u64,
    /// The `state_root` of the last one's header.
    state_root: String,
}

/// What an output opened to: the wallet's address that receives it (its
/// place in `accounts`), the note and its memo.
type Opened = Option<(usize, (Note, [u8; MEMO_BYTES]))>;

/// Each output of `blocks` (from the block `birth` on) opened with each
/// address in turn, in block and output order. One decryption per output
/// and address is half of what reading the chain costs (about 0.3 ms each:
/// 7 of the 19 s of a first read of the testnet's 24,000 notes), and no
/// output depends on another, so off the web they are split among the
/// machine's cores. The browser has no threads: there they go one by one.
fn open_outputs(accounts: &[Account], blocks: &[ScanBlock2], birth: u32) -> Vec<Vec<Opened>> {
    let open = |block: &ScanBlock2| -> Vec<Opened> {
        if block.height < birth {
            return Vec::new();
        }
        block
            .transactions
            .iter()
            .flat_map(|tx| &tx.outputs)
            .map(|output| {
                accounts.iter().enumerate().find_map(|(at, account)| {
                    account
                        .receive(output.commitment, &output.envelope)
                        .ok()
                        .map(|received| (at, received))
                })
            })
            .collect()
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let chunk = blocks.len().div_ceil(threads.max(1)).max(1);
        if threads > 1 && blocks.len() > 1 {
            return std::thread::scope(|scope| {
                let parts: Vec<_> = blocks
                    .chunks(chunk)
                    .map(|part| scope.spawn(move || part.iter().map(open).collect::<Vec<_>>()))
                    .collect();
                parts
                    .into_iter()
                    .flat_map(|part| {
                        part.join()
                            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                    })
                    .collect()
            });
        }
    }
    blocks.iter().map(open).collect()
}

impl LightWallet {
    pub fn new(network: u8, birth: u32) -> Result<Self, Error> {
        Ok(Self {
            network,
            birth,
            tip: 0,
            current: State::new(network)?,
            settled: None,
            recent: None,
            pending: Vec::new(),
            verified: 0,
            addresses: 1,
            hurried: None,
            dropped: Vec::new(),
            confirmed: VecDeque::new(),
            reorg_stalls: None,
        })
    }
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        if self.hurried.is_some() {
            return Err(Error::Ledger("the note tree is not hashed yet"));
        }
        let mut bytes = vec![STATE_FORMAT];
        bytes.extend(postcard::to_allocvec(self).map_err(|_| Error::Encoding)?);
        Ok(bytes)
    }
    /// A state [`Self::encode`] wrote, in this format or in format 4. Any
    /// other is refused.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        fn whole<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, Error> {
            let (value, rest): (T, _) =
                postcard::take_from_bytes(body).map_err(|_| Error::Encoding)?;
            if !rest.is_empty() {
                return Err(Error::Encoding);
            }
            Ok(value)
        }
        let (format, body) = bytes.split_first().ok_or(Error::Encoding)?;
        let wallet: Self = match *format {
            STATE_FORMAT => whole(body)?,
            5 => whole::<StateV5>(body)?.into(),
            4 => whole::<StateV4>(body)?.into(),
            _ => return Err(Error::Encoding),
        };
        if !(1..=MAX_ADDRESSES).contains(&wallet.addresses) {
            return Err(Error::Encoding);
        }
        // Keep next() = height() + 1 from overflowing or wrapping.
        if wallet.height() == u32::MAX {
            return Err(Error::Encoding);
        }
        Ok(wallet)
    }
    /// Whether `state`, which [`Self::decode`] refused, is one an older
    /// version wrote in a format this one no longer reads: format 3 (12/11),
    /// or from before the format byte, when a state began with its network
    /// (1 to 3). Such a state is read again from the chain; any other state
    /// that does not decode (damaged, or a newer version's) must not be
    /// taken for an empty one: it may hold payments not mined yet.
    pub fn older_format(state: &[u8]) -> bool {
        matches!(state.first(), Some(1..=3))
    }
    pub fn network(&self) -> u8 {
        self.network
    }
    /// How many receive addresses it reads for: the seed's accounts
    /// `0..addresses`. The callers derive them (`Account::from_seed`) and
    /// pass them in that order.
    pub fn addresses(&self) -> u32 {
        self.addresses
    }
    /// Read for `count` addresses from the next block on. Only grows, up to
    /// [`MAX_ADDRESSES`]: an address someone may have been given is never
    /// dropped. A wallet restored from its phrase sets the count it had (or
    /// the most) before its first page: payments to an address it does not
    /// read for are not found.
    pub fn set_addresses(&mut self, count: u32) -> Result<(), Error> {
        if count < self.addresses || count > MAX_ADDRESSES {
            return Err(Error::Ledger("addresses only grow, up to eight"));
        }
        self.addresses = count;
        Ok(())
    }

    /// The accounts this wallet reads for, in order, all of `network`.
    fn check_accounts(&self, accounts: &[Account]) -> Result<(), Error> {
        if accounts.len() != self.addresses as usize
            || accounts
                .iter()
                .enumerate()
                .any(|(i, account)| account.index != i as u32 || account.network != self.network)
        {
            return Err(Error::Ledger(
                "pass the wallet's addresses: its seed's accounts 0..addresses",
            ));
        }
        Ok(())
    }
    /// The last block read.
    pub fn height(&self) -> u32 {
        self.current.ledger.height
    }
    /// The first block of the next page to read.
    pub fn next(&self) -> u32 {
        self.height() + 1
    }
    /// The chain's tip as the last page reported it.
    pub fn tip(&self) -> u32 {
        self.tip
    }
    pub fn in_sync(&self) -> bool {
        self.height() >= self.tip
    }
    /// The root a payment proves membership against now.
    pub fn anchor(&self) -> Digest {
        self.current.ledger.tree.root()
    }
    /// Oldest first.
    pub fn history(&self) -> &[Movement] {
        &self.current.history
    }
    /// The oldest payment still pending, if any.
    pub fn pending(&self) -> Option<&Pending> {
        self.pending.first()
    }
    /// Every payment still pending, oldest first.
    pub fn pendings(&self) -> &[Pending] {
        &self.pending
    }
    /// Every note the wallet received, spent or not, oldest first: with
    /// [`OwnedNote::change`] and [`OwnedNote::tag`], the deposits.
    pub fn notes(&self) -> &[OwnedNote] {
        &self.current.notes
    }
    /// Whether a note was spent in a block the wallet read.
    pub fn is_spent(&self, owned: &OwnedNote) -> bool {
        self.current.ledger.spent.contains(&owned.nullifier)
    }

    /// Read a page that starts at [`Self::next`]. If the chain moved to
    /// another branch, the wallet goes back to its last settled copy and
    /// the rest of the page is dropped: read again from [`Self::next`].
    ///
    /// Every block is checked against its header (the state it commits to
    /// and its hash): a page that drops or forges an output is refused. Far
    /// under the tip ([`EXACT_DEPTH`]) the state is checked for a run of
    /// blocks at once, at the last one's header: the outputs are the chain's,
    /// in its order, but which of those blocks held each is the page's word.
    /// A coinbase output joins the tree only when it matures, so hiding one
    /// is noticed then; until then it cannot be spent anyway.
    pub fn add_page(&mut self, account: &Account, page: &ScanPage2) -> Result<(), Error> {
        self.add_page_for(std::slice::from_ref(account), page)
    }

    /// [`Self::add_page`] for a wallet with several addresses: `accounts` are
    /// its seed's accounts `0..addresses`, in order.
    pub fn add_page_for(&mut self, accounts: &[Account], page: &ScanPage2) -> Result<(), Error> {
        if page.network != self.network || accounts.iter().any(|a| a.network != self.network) {
            return Err(Error::Network);
        }
        self.check_accounts(accounts)?;
        if page.from != self.next() {
            return Err(Error::Shape);
        }
        self.tip = page.tip;
        let opened = open_outputs(accounts, &page.blocks, self.birth);
        let read = self.add_blocks(accounts, &page.blocks, opened);
        // However the page ended, what it left is checked before anyone
        // sees it.
        if let Err(e) = self.settle() {
            self.rewind()?;
            return Err(e);
        }
        read
    }

    fn add_blocks(
        &mut self,
        accounts: &[Account],
        blocks: &[ScanBlock2],
        opened: Vec<Vec<Opened>>,
    ) -> Result<(), Error> {
        for (block, opened) in blocks.iter().zip(opened) {
            if self.height() > 0 && block.prev_hash != self.current.hash {
                // Bug bounty (26/12/2026): no proof of work is checked here,
                // so a page server can serve any branch, however long. One
                // that left the chain at or under the signed checkpoint the
                // wallet confirmed took it back to its settled copy, lowered
                // `verified` and showed the branch until another checkpoint
                // came. Such a branch is not the chain: nothing is undone.
                if self.height() <= self.verified {
                    return Err(Error::Ledger(BELOW_CHECKPOINT));
                }
                let settled_height = self.settled.as_ref().map_or(0, |s| s.ledger.height);
                let count = match self.reorg_stalls {
                    Some((at, n)) if at == settled_height => n.saturating_add(1),
                    _ => 1,
                };
                self.reorg_stalls = Some((settled_height, count));
                self.rewind()?;
                if count >= MAX_REORG_STALLS {
                    return Err(Error::Ledger(DEEP_REORG_STALL));
                }
                return Ok(());
            }
            check_shape(block, self.next())?;
            if self
                .confirmed
                .front()
                .is_some_and(|(at, hash)| *at == block.height && *hash != block.hash)
            {
                return Err(Error::Ledger(BELOW_CHECKPOINT));
            }
            let hurry = block.height.saturating_add(EXACT_DEPTH) < self.tip;
            if let Err(e) = self
                .add_block(accounts, block, opened, hurry)
                .and_then(|()| self.keep_copies(block.height))
            {
                // A block that fails halfway leaves no trusted state.
                self.rewind()?;
                return Err(e);
            }
            while self.confirmed.front().is_some_and(|(at, _)| *at <= block.height) {
                self.confirmed.pop_front();
            }
            if self
                .reorg_stalls
                .is_some_and(|(at, _)| block.height > at)
            {
                self.reorg_stalls = None;
            }
        }
        Ok(())
    }

    /// Hashes up the tree the blocks read in a hurry left and checks it
    /// against the last one's header: from here the state is the one each
    /// block's own check would have left.
    fn settle(&mut self) -> Result<(), Error> {
        let Some(hurried) = self.hurried.take() else {
            return Ok(());
        };
        self.current.ledger.hash_pushed(hurried.from)?;
        check_state(self.network, &self.current, &hurried.state_root)
    }

    /// A copy of the state at least [`SETTLE_DEPTH`] under the tip, at most
    /// about twice that: one is taken where the line already is while
    /// catching up, and at the tip every [`SETTLE_STEP`] blocks, to settle
    /// once the chain has grown past it.
    fn keep_copies(&mut self, height: u32) -> Result<(), Error> {
        if self
            .recent
            .as_ref()
            .is_some_and(|r| r.ledger.height.saturating_add(SETTLE_DEPTH) <= self.tip)
        {
            self.settled = self.recent.take();
        }
        let settled = self.settled.as_ref().map_or(0, |s| s.ledger.height);
        let due = settled.saturating_add(SETTLE_STEP) <= height;
        let line = height.saturating_add(SETTLE_DEPTH);
        if line == self.tip || (line < self.tip && due) {
            self.settle()?;
            self.settled = Some(self.current.clone());
        } else if line > self.tip && due && self.recent.is_none() {
            self.settle()?;
            self.recent = Some(self.current.clone());
        }
        self.forget_final_drops();
        Ok(())
    }

    /// Back to the last settled copy, or to nothing, with the payments the
    /// undone blocks had dropped held again and the signed checkpoint kept.
    fn rewind(&mut self) -> Result<(), Error> {
        self.hurried = None;
        self.recent = None;
        let back = match &self.settled {
            Some(settled) => settled.clone(),
            None => State::new(self.network)?,
        };
        let undone = std::mem::replace(&mut self.current, back);
        self.keep_confirmed(undone.hashes);
        self.restore_dropped();
        Ok(())
    }

    /// Bug bounty (26/12/2026): a rewind under the signed checkpoint used to
    /// lower `verified` to the state's height. It now keeps it, with the
    /// hashes of the undone blocks up to it (they were the signed chain's),
    /// so the pages read again must bring the same blocks. If any of them
    /// is unknown (a state read far past the checkpoint with no copy to go
    /// back to), the checkpoint is given up as before, until the next one.
    fn keep_confirmed(&mut self, undone: VecDeque<(u32, String)>) {
        let (height, verified) = (self.height(), self.verified);
        let mut kept: BTreeMap<u32, String> = std::mem::take(&mut self.confirmed).into_iter().collect();
        for (at, hash) in undone {
            kept.entry(at).or_insert(hash);
        }
        kept.retain(|at, _| *at > height && *at <= verified);
        if kept.len() as u64 == u64::from(verified.saturating_sub(height)) {
            self.confirmed = kept.into_iter().collect();
        } else {
            self.verified = height;
        }
    }

    /// Check a checkpoint, whose signature the caller verified, against the
    /// blocks read: `Ok(true)` if the wallet has that block with that hash,
    /// `Ok(false)` if it cannot tell yet (above what it read, or too old),
    /// and an error if it read another block there: whoever served the pages
    /// served a chain the team did not sign. The wallet then starts over.
    pub fn confirm_checkpoint(&mut self, height: u32, hash: &str) -> Result<bool, Error> {
        let Some((_, read)) = self.current.hashes.iter().find(|(h, _)| *h == height) else {
            return Ok(false);
        };
        if read != hash {
            if height > self.verified {
                // The pages left the signed chain above the checkpoint the
                // wallet confirmed before, which stands: back under the
                // branch, to a copy at or under that checkpoint or to nothing.
                if self.settled.as_ref().is_some_and(|s| s.ledger.height > self.verified) {
                    self.settled = None;
                }
            } else {
                // Two signed checkpoints that disagree: nothing read stands.
                self.settled = None;
                self.verified = 0;
                self.confirmed.clear();
            }
            self.rewind()?;
            return Err(Error::Ledger(
                "the pages do not match the chain the team signed: read again from another source",
            ));
        }
        self.verified = self.verified.max(height);
        self.reorg_stalls = None;
        self.forget_final_drops();
        Ok(true)
    }

    /// Blocks read above the highest signed checkpoint (`0` when caught up to
    /// a checkpoint at or above the current height).
    pub fn unverified_blocks(&self) -> u32 {
        self.height().saturating_sub(self.verified())
    }

    /// See [`LightBalance::verified`]: never above what the wallet read (a
    /// rewind keeps the checkpoint and reads up to it again).
    pub fn verified(&self) -> u32 {
        self.verified.min(self.height())
    }

    /// `block` passed [`check_shape`]; `opened` is what [`open_outputs`]
    /// found in its outputs. In a `hurry` ([`EXACT_DEPTH`]) its notes are
    /// only pushed and its state is checked later, by [`Self::settle`];
    /// otherwise the blocks read in a hurry before it are checked first.
    fn add_block(
        &mut self,
        accounts: &[Account],
        block: &ScanBlock2,
        opened: Vec<Opened>,
        hurry: bool,
    ) -> Result<(), Error> {
        if !hurry {
            self.settle()?;
        }
        let height = self.next();
        let (coinbase, transfers) = block.transactions.split_first().ok_or(Error::Shape)?;
        let network = self.network;
        let state = &mut self.current;
        if height >= self.birth {
            let mut opened = opened.into_iter();
            let mut known: BTreeMap<Digest, u64> = state
                .notes
                .iter()
                .map(|owned| (owned.nullifier, owned.note.value))
                .collect();
            for tx in &block.transactions {
                let mut received = 0u64;
                let mut memo = None;
                let mut theirs = Vec::new();
                for output in &tx.outputs {
                    match opened.next().ok_or(Error::Shape)? {
                        Some((at, (note, text))) => {
                            let account = &accounts[at];
                            let nullifier = note.nullifier(&account.spend, network)?;
                            if known.contains_key(&nullifier) {
                                continue;
                            }
                            known.insert(nullifier, note.value);
                            received = received.checked_add(note.value).ok_or(Error::Shape)?;
                            let tag = crate::integrated::memo_tag(&memo_text(&text));
                            if memo.is_none() && text.iter().any(|&b| b != 0) {
                                memo = Some(text);
                            }
                            // Change is what carries the mark the wallet
                            // writes on it, the one rule its incoming view
                            // key can apply too (`IncomingViewKey::is_change`).
                            // Bug bounty (26/12/2026): every output of the
                            // wallet's own payment used to count as change,
                            // so a payment to its own tagged address was a
                            // deposit for the watch-only server and none for
                            // the hot one. A reward has no sender: no change.
                            let change = !tx.coinbase() && account.change_memo(note.rho) == text;
                            state.notes.push(OwnedNote {
                                account: account.index,
                                note,
                                commitment: output.commitment,
                                nullifier,
                                index: None,
                                height,
                                coinbase: tx.coinbase(),
                                txid: tx.txid,
                                tag,
                                change,
                            });
                        }
                        None => theirs.push(output),
                    }
                }
                let spent = tx
                    .nullifiers
                    .iter()
                    .filter_map(|nf| known.get(nf))
                    .try_fold(0u64, |sum, value| sum.checked_add(*value))
                    .ok_or(Error::Shape)?;
                if spent > 0 {
                    // What the wallet paid: the memo it wrote.
                    memo = theirs
                        .iter()
                        .find_map(|output| {
                            accounts.iter().find_map(|account| {
                                account
                                    .recover_sent(output.commitment, &output.envelope)
                                    .ok()
                            })
                        })
                        .map(|(_, text)| text);
                }
                if received > 0 || spent > 0 {
                    state.history.push(Movement {
                        txid: tx.txid,
                        height,
                        timestamp: block.timestamp,
                        coinbase: tx.coinbase(),
                        received,
                        spent,
                        fee: if spent > 0 { tx.fee } else { 0 },
                        memo: memo
                            .map(|text: [u8; MEMO_BYTES]| memo_text(&text))
                            .unwrap_or_default(),
                    });
                }
            }
        }
        let waiting = state
            .notes
            .iter()
            .enumerate()
            .filter(|(_, owned)| owned.index.is_none())
            .map(|(at, owned)| (owned.commitment, at))
            .collect();
        let from = state.ledger.tree.len();
        let mut tracking = Tracking {
            ledger: &mut state.ledger,
            waiting,
            found: Vec::new(),
            hurry,
        };
        let commitments =
            |tx: &ScanTransaction2| tx.outputs.iter().map(|o| o.commitment).collect::<Vec<_>>();
        let outputs: Vec<(Vec<Digest>, &[Digest])> = transfers
            .iter()
            .map(|tx| (commitments(tx), tx.nullifiers.as_slice()))
            .collect();
        replay_effects(
            &mut tracking,
            &commitments(coinbase),
            outputs.iter().map(|(c, n)| (c.as_slice(), *n)),
        )?;
        for (at, index) in tracking.found {
            state.notes[at].index = Some(index);
        }
        // The page has to be its block: the state rebuilt from it is the
        // one the header commits to, and the header is the one hashed.
        let spent: BTreeSet<Digest> = transfers
            .iter()
            .flat_map(|tx| tx.nullifiers.iter().copied())
            .collect();
        state.accumulator = accumulate(&state.accumulator, &spent);
        if hurry {
            let from = self.hurried.as_ref().map_or(from, |h| h.from);
            self.hurried = Some(Hurried {
                from,
                state_root: block.state_root.clone(),
            });
        } else {
            check_state(network, state, &block.state_root)?;
        }
        let hash = block_hash(
            &block.prev_hash,
            &block.merkle_root,
            &block.state_root,
            block.timestamp,
            block.nonce,
            u64::from(height),
        );
        if hash != block.hash {
            return Err(Error::Ledger(
                "a page's block hash does not match its header",
            ));
        }
        state.hashes.push_back((height, block.hash.clone()));
        if state.hashes.len() > RECENT_HASHES {
            state.hashes.pop_front();
        }
        state.hash = block.hash.clone();
        let ledger = &state.ledger;
        // A payment leaves the list once it is mined or expires, on this
        // branch: the block that took it out is noted, to hold it again if
        // that block is undone.
        let (left, kept): (Vec<Pending>, Vec<Pending>) =
            std::mem::take(&mut self.pending).into_iter().partition(|p| {
                p.expiry <= ledger.height || p.nullifiers.iter().any(|nf| ledger.spent.contains(nf))
            });
        self.pending = kept;
        self.dropped
            .extend(left.into_iter().map(|p| (ledger.height, p)));
        Ok(())
    }

    /// Hold again the payments that the blocks above the current state took
    /// off the list: the chain no longer has those blocks, so each payment
    /// is pending again until this branch mines it or passes its expiry.
    fn restore_dropped(&mut self) {
        let height = self.height();
        let (back, kept): (Vec<(u32, Pending)>, Vec<(u32, Pending)>) =
            std::mem::take(&mut self.dropped)
                .into_iter()
                .partition(|(at, _)| *at > height);
        self.dropped = kept;
        let mut restored: Vec<Pending> = back
            .into_iter()
            .map(|(_, p)| p)
            .filter(|p| !self.pending.iter().any(|held| held.txid == p.txid))
            .collect();
        // They were handed to the network before the ones still listed.
        restored.append(&mut self.pending);
        self.pending = restored;
    }

    /// The dropped payments of blocks that are no longer undone: at or below
    /// the settled copy, which a branch change goes back to, and below the
    /// signed checkpoint if there is one (a page that contradicts it starts
    /// the wallet over).
    fn forget_final_drops(&mut self) {
        let Some(settled) = self.settled.as_ref().map(|s| s.ledger.height) else {
            return;
        };
        let floor = if self.verified() > 0 {
            settled.min(self.verified())
        } else {
            settled
        };
        self.dropped.retain(|(at, _)| *at > floor);
    }

    fn reserved(&self) -> BTreeSet<Digest> {
        self.pending
            .iter()
            .flat_map(|p| p.nullifiers.iter().copied())
            .collect()
    }

    /// Mature notes that no pending payment holds.
    fn spendable(&self) -> Vec<&OwnedNote> {
        let reserved = self.reserved();
        self.current
            .unspent()
            .filter(|owned| owned.index.is_some() && !reserved.contains(&owned.nullifier))
            .collect()
    }

    pub fn balance(&self) -> LightBalance {
        let reserved = self.reserved();
        let mut balance = LightBalance {
            height: self.height(),
            tip: self.tip,
            pending: !self.pending.is_empty(),
            verified: self.verified(),
            ..LightBalance::default()
        };
        for owned in self.current.unspent() {
            balance.notes += 1;
            let total = if owned.index.is_none() {
                &mut balance.immature_atoms
            } else if reserved.contains(&owned.nullifier) {
                &mut balance.reserved_atoms
            } else {
                &mut balance.spendable_atoms
            };
            *total = total.saturating_add(owned.note.value);
        }
        // From the notes no pending payment holds.
        let mut values: Vec<u64> = self.spendable().iter().map(|o| o.note.value).collect();
        values.sort_unstable_by(|a, b| b.cmp(a));
        balance.spendable_notes = values.len();
        let single_values: Vec<u64> = values.iter().copied().take(MAX_INPUTS).collect();
        let total = single_values
            .iter()
            .fold(0u64, |sum, v| sum.saturating_add(*v));
        if total > 0 {
            balance.max_sendable_atoms =
                total.saturating_sub(conventional_fee(single_values.len().max(1), 2));
        }
        let (all_atoms, all_txs, all_fee) = max_sendable_across_chunks(&values);
        balance.max_sendable_all_atoms = all_atoms;
        balance.max_sendable_all_txs = all_txs;
        balance.max_sendable_all_fee_atoms = all_fee;
        balance
    }

    /// Quote a payment of `amount` that may split into multiple transactions
    /// of up to [`MAX_INPUTS`] notes each when needed.
    pub fn quote_multi(&self, amount: u64) -> Result<MultiQuote, Error> {
        let chunks = self.select_chunks(amount)?;
        let mut fee_atoms = 0u64;
        let mut inputs = 0usize;
        let mut change_atoms = 0u64;
        let mut tx_fees_atoms = Vec::with_capacity(chunks.len());
        for (notes, total, send_amount, fee) in chunks {
            fee_atoms = fee_atoms.checked_add(fee).ok_or(Error::Shape)?;
            inputs += notes.len();
            change_atoms = change_atoms
                .checked_add(total - send_amount - fee)
                .ok_or(Error::Shape)?;
            tx_fees_atoms.push(fee);
        }
        Ok(MultiQuote {
            fee_atoms,
            inputs,
            change_atoms,
            transactions: tx_fees_atoms.len(),
            tx_fees_atoms,
        })
    }

    /// The fee a payment of `amount` costs now, and how many notes it spends.
    pub fn quote(&self, amount: u64) -> Result<(u64, usize), Error> {
        let (inputs, _, fee) = self.select(amount)?;
        Ok((fee, inputs.len()))
    }

    /// [`Self::quote`] and what the notes it spends add up to, which gives
    /// the change: `total - amount - fee`.
    pub fn quote_total(&self, amount: u64) -> Result<(u64, usize, u64), Error> {
        let (inputs, total, fee) = self.select(amount)?;
        Ok((fee, inputs.len(), total))
    }

    /// The largest mature notes first, at most [`MAX_INPUTS`], until they pay
    /// `amount` and the fee of a two-output payment.
    fn select(&self, amount: u64) -> Result<(Vec<&OwnedNote>, u64, u64), Error> {
        if amount == 0 {
            return Err(Error::Ledger("the amount must be positive"));
        }
        // Notes a pending payment holds are left out: several payments can
        // be on their way at once, each with its own notes.
        let mut notes = self.spendable();
        notes.sort_by_key(|owned| std::cmp::Reverse(owned.note.value));
        let mut selected = Vec::new();
        let mut total = 0u64;
        for owned in notes.into_iter().take(MAX_INPUTS) {
            total = total.checked_add(owned.note.value).ok_or(Error::Shape)?;
            selected.push(owned);
            let needed = amount
                .checked_add(conventional_fee(selected.len(), 2))
                .ok_or(Error::Shape)?;
            if total >= needed {
                break;
            }
        }
        let fee = conventional_fee(selected.len().max(1), 2);
        if total < amount.checked_add(fee).ok_or(Error::Shape)? {
            return Err(Error::Ledger(
                "not enough mature funds within the eight-input limit",
            ));
        }
        Ok((selected, total, fee))
    }

    /// Select one or more disjoint chunks of at most [`MAX_INPUTS`] spendable
    /// notes covering `amount` and exact fees. A payment that fits in a single
    /// transaction returns the exact result of [`Self::select`].
    fn select_chunks(&self, amount: u64) -> Result<Vec<(Vec<&OwnedNote>, u64, u64, u64)>, Error> {
        if let Ok((selected, total, fee)) = self.select(amount) {
            return Ok(vec![(selected, total, amount, fee)]);
        }
        if amount == 0 {
            return Err(Error::Ledger("the amount must be positive"));
        }
        let per_input = conventional_fee(MAX_INPUTS, 2) / MAX_INPUTS as u64;
        let mut notes: Vec<&OwnedNote> = self
            .spendable()
            .into_iter()
            .filter(|owned| owned.note.value > per_input)
            .collect();
        notes.sort_by_key(|owned| std::cmp::Reverse(owned.note.value));
        let mut chunks = Vec::new();
        let mut remaining = amount;
        let mut offset = 0usize;
        while remaining > 0 {
            let avail = &notes[offset..];
            if avail.is_empty() {
                return Err(Error::Ledger(
                    "not enough mature funds across all spendable notes",
                ));
            }
            let take = avail.len().min(MAX_INPUTS);
            let slice = &avail[..take];
            // If `remaining` fits in this chunk, take the smallest prefix that
            // covers `remaining + fee(prefix.len())` to minimize the final fee.
            let mut prefix_total = 0u64;
            let mut fitted = None;
            for (i, owned) in slice.iter().enumerate() {
                prefix_total = prefix_total
                    .checked_add(owned.note.value)
                    .ok_or(Error::Shape)?;
                let fee = conventional_fee(i + 1, 2);
                let needed = remaining.checked_add(fee).ok_or(Error::Shape)?;
                if prefix_total >= needed {
                    fitted = Some((i + 1, prefix_total, fee));
                    break;
                }
            }
            if let Some((len, total, fee)) = fitted {
                chunks.push((slice[..len].to_vec(), total, remaining, fee));
                break;
            }
            // Otherwise spend the net-maximizing prefix of this chunk.
            let Some((len, total, fee)) = best_chunk_len(slice.iter().map(|o| o.note.value)) else {
                return Err(Error::Ledger(
                    "not enough mature funds across all spendable notes",
                ));
            };
            let send_now = total - fee;
            chunks.push((slice[..len].to_vec(), total, send_now, fee));
            remaining -= send_now;
            offset += len;
        }
        Ok(chunks)
    }

    /// Build one or more plans covering `amount` to `to` across disjoint sets
    /// of spendable notes (up to [`MAX_INPUTS`] per transaction). Single-tx
    /// payments return a one-element `Vec` identical to [`Self::plan_for`].
    pub fn plan_multi_for(
        &self,
        accounts: &[Account],
        to: Address,
        amount: u64,
        memo: &[u8],
    ) -> Result<Vec<Plan>, Error> {
        self.check_plan(accounts, &to, memo)?;
        let chunks = self.select_chunks(amount)?;
        chunks
            .into_iter()
            .map(|(selected, total, send_amount, fee)| {
                self.build(accounts, selected, total, fee, to.clone(), send_amount, memo)
            })
            .collect()
    }

    /// Everything a payment of `amount` to `to` needs but its proof: build it
    /// with [`Plan::prove`], then [`Self::reserve`] it before handing it to
    /// the network. The change goes back to `account`.
    pub fn plan(
        &self,
        account: &Account,
        to: Address,
        amount: u64,
        memo: &[u8],
    ) -> Result<Plan, Error> {
        self.plan_for(std::slice::from_ref(account), to, amount, memo)
    }

    /// [`Self::plan`] for a wallet with several addresses (`accounts`, as in
    /// [`Self::add_page_for`]): it spends notes of any of them together,
    /// which the chain does not show, and the change goes to the main one.
    pub fn plan_for(
        &self,
        accounts: &[Account],
        to: Address,
        amount: u64,
        memo: &[u8],
    ) -> Result<Plan, Error> {
        self.check_plan(accounts, &to, memo)?;
        let (selected, total, fee) = self.select(amount)?;
        self.build(accounts, selected, total, fee, to, amount, memo)
    }

    /// A payment of the wallet to itself that merges its smallest notes: up
    /// to `at_most` (at most [`MAX_INPUTS`]) mature notes that no pending
    /// payment holds, smallest first, into one note worth their total less
    /// the fee; the second output carries nothing. A payment spends eight
    /// notes at most, the largest first, so a wallet fed by many small
    /// deposits pays more at once after merging them. Notes worth no more
    /// than the fee of their input are left out. `None` with fewer than two
    /// notes to merge.
    pub fn plan_merge(&self, accounts: &[Account], at_most: usize) -> Result<Option<Plan>, Error> {
        let main = accounts.first().ok_or(Error::Ledger("no account"))?.address();
        self.check_plan(accounts, &main, &[])?;
        // Notes worth nothing (the empty second output of a merge) are left
        // where they are: merging them would only cost a fee. Bug bounty #19
        // (26/12/2026): so are notes worth no more than the fee one input
        // adds (100 atoms). Taken first, as the smallest, eight such notes
        // (dust anyone can send to a deposit address) made every merge fail
        // for want of the fee, and the wallet could never merge again.
        let per_input = conventional_fee(MAX_INPUTS, 2) / MAX_INPUTS as u64;
        let mut notes: Vec<&OwnedNote> = self
            .spendable()
            .into_iter()
            .filter(|owned| owned.note.value > per_input)
            .collect();
        notes.sort_by_key(|owned| owned.note.value);
        notes.truncate(at_most.min(MAX_INPUTS));
        if notes.len() < 2 {
            return Ok(None);
        }
        let sum = |notes: &[&OwnedNote]| {
            notes
                .iter()
                .try_fold(0u64, |sum, owned| sum.checked_add(owned.note.value))
                .ok_or(Error::Shape)
        };
        // Each note left pays more than its own input, so two, four or eight
        // of them (the shapes of a payment) always cover the fee. Another
        // count is padded (three notes pay for four inputs) and may not:
        // then the largest shape under it is merged.
        if sum(&notes)? <= conventional_fee(notes.len(), 2) {
            let shape = TRANSFER_INPUTS
                .into_iter()
                .filter(|&inputs| inputs <= notes.len())
                .max()
                .unwrap_or(2);
            notes.truncate(shape);
        }
        let total = sum(&notes)?;
        let fee = conventional_fee(notes.len(), 2);
        let amount = total
            .checked_sub(fee)
            .filter(|amount| *amount > 0)
            .ok_or(Error::Ledger("the notes to merge do not cover the fee"))?;
        self.build(accounts, notes, total, fee, main, amount, &[])
            .map(Some)
    }

    /// What every payment checks before it picks notes.
    fn check_plan(&self, accounts: &[Account], to: &Address, memo: &[u8]) -> Result<(), Error> {
        if accounts.iter().any(|a| a.network != self.network) || to.network != self.network {
            return Err(Error::Network);
        }
        self.check_accounts(accounts)?;
        if !self.in_sync() {
            return Err(Error::Ledger("the wallet is behind the chain: sync first"));
        }
        if memo.len() > MEMO_BYTES {
            return Err(Error::Ledger("the memo is longer than 512 bytes"));
        }
        Ok(())
    }

    /// The payment of `amount` to `to` from the `selected` notes, worth
    /// `total`; the change, `total - amount - fee`, goes to the main address.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &self,
        accounts: &[Account],
        selected: Vec<&OwnedNote>,
        total: u64,
        fee: u64,
        to: Address,
        amount: u64,
        memo: &[u8],
    ) -> Result<Plan, Error> {
        let tree = &self.current.ledger.tree;
        let owners = selected.iter().map(|owned| owned.account).collect();
        let inputs = selected
            .into_iter()
            .map(|owned| {
                let index = owned.index.ok_or(Error::Ledger("immature input"))?;
                Ok((owned.note.clone(), tree.path(index)?))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let mut payment = Payment::new(to, amount);
        payment.memo[..memo.len()].copy_from_slice(memo);
        let change = total - amount - fee;
        let next = self.height().checked_add(1).ok_or(Error::Shape)?;
        Ok(Plan {
            anchor: tree.root(),
            inputs,
            owners,
            payments: vec![payment, Payment::new(accounts[0].address(), change)],
            fee,
            expiry: self
                .height()
                .checked_add(PAYMENT_LIFETIME)
                .ok_or(Error::Shape)?,
            version: crate::ledger::proof_version_for(self.network, next),
        })
    }

    /// Check a built payment against the wallet's copy of the ledger (its
    /// proof included) and hold its inputs until it is mined or expires.
    pub fn reserve(&mut self, tx: &Transaction) -> Result<(), Error> {
        self.current.ledger.check_transfer(tx)?;
        let reserved = self.reserved();
        if tx.statement.nullifiers.iter().any(|nf| reserved.contains(nf)) {
            return Err(Error::Ledger(
                "another pending payment already holds one of its notes",
            ));
        }
        self.pending.push(Pending {
            txid: tx.txid(),
            nullifiers: tx.statement.nullifiers.clone(),
            expiry: self
                .height()
                .checked_add(PAYMENT_LIFETIME)
                .ok_or(Error::Shape)?,
        });
        Ok(())
    }

    /// Free the inputs of the payment reserved last, which the network
    /// refused.
    pub fn release(&mut self) {
        self.pending.pop();
    }

    /// Free the inputs of the pending payment `txid`, which the network
    /// refused. `false` if it was not pending.
    pub fn release_txid(&mut self, txid: &[u8; 32]) -> bool {
        let before = self.pending.len();
        self.pending.retain(|p| &p.txid != txid);
        self.pending.len() != before
    }
}

/// Choose the prefix length `1..=len` (at most [`MAX_INPUTS`]) maximizing
/// net sendable value after `conventional_fee(len, 2)`. Avoids adding a small
/// trailing note that bumps the padded input shape and lowers the net amount.
fn best_chunk_len(values: impl IntoIterator<Item = u64>) -> Option<(usize, u64, u64)> {
    let mut total = 0u64;
    let mut best: Option<(usize, u64, u64, u64)> = None;
    for (i, value) in values.into_iter().take(MAX_INPUTS).enumerate() {
        total = total.checked_add(value)?;
        let len = i + 1;
        let fee = conventional_fee(len, 2);
        if total > fee {
            let net = total - fee;
            if best.is_none_or(|(_, _, _, best_net)| net > best_net) {
                best = Some((len, total, fee, net));
            }
        }
    }
    best.map(|(len, total, fee, _)| (len, total, fee))
}

/// Total sendable across all mature unreserved notes by splitting into chunks
/// of up to [`MAX_INPUTS`] notes each (notes descending).
fn max_sendable_across_chunks(sorted_desc: &[u64]) -> (u64, usize, u64) {
    let per_input = conventional_fee(MAX_INPUTS, 2) / MAX_INPUTS as u64;
    let usable: Vec<u64> = sorted_desc
        .iter()
        .copied()
        .filter(|&v| v > per_input)
        .collect();
    let mut offset = 0usize;
    let mut sendable = 0u64;
    let mut txs = 0usize;
    let mut fees = 0u64;
    while offset < usable.len() {
        let take = (usable.len() - offset).min(MAX_INPUTS);
        let Some((len, total, fee)) = best_chunk_len(usable[offset..offset + take].iter().copied())
        else {
            break;
        };
        sendable = sendable.saturating_add(total - fee);
        fees = fees.saturating_add(fee);
        txs += 1;
        offset += len;
    }
    (sendable, txs, fees)
}

/// The state the wallet rebuilt is the one `state_root`, of the header of
/// the last block it read, commits to.
fn check_state(network: u8, state: &State, expected: &str) -> Result<(), Error> {
    let committed = Committed {
        network,
        height: state.ledger.height,
        issued: state.ledger.issued,
        notes: state.ledger.tree.len(),
        root: state.ledger.tree.root(),
        nullifiers: state.accumulator,
    };
    if state_root(&committed) != expected {
        return Err(Error::Ledger(
            "a page does not match the state its block commits to",
        ));
    }
    Ok(())
}

/// Block `height`: a coinbase first, then at most a block's worth of
/// transfers, each spending something.
fn check_shape(block: &ScanBlock2, height: u32) -> Result<(), Error> {
    let (coinbase, transfers) = block.transactions.split_first().ok_or(Error::Shape)?;
    if block.height != height
        || !coinbase.coinbase()
        || transfers.len() > MAX_BLOCK_TRANSACTIONS
        || transfers.iter().any(|tx| {
            tx.coinbase()
                || !TRANSFER_INPUTS.contains(&tx.nullifiers.len())
                || tx.outputs.len() != TRANSFER_OUTPUTS
                || tx.fee != conventional_fee(tx.nullifiers.len(), tx.outputs.len())
        })
    {
        return Err(Error::Shape);
    }
    Ok(())
}

/// A payment ready to be proved.
pub struct Plan {
    pub anchor: Digest,
    pub inputs: Vec<(Note, MerklePath)>,
    /// The address (account index) each input came to.
    pub owners: Vec<u32>,
    pub payments: Vec<Payment>,
    pub fee: u64,
    pub expiry: u32,
    /// The proof's version: the one the next block accepts
    /// ([`crate::ledger::proof_version_for`]).
    pub version: u32,
}
impl Plan {
    pub fn amount(&self) -> u64 {
        self.payments[0].value
    }
    pub fn change(&self) -> u64 {
        self.payments[1].value
    }
    /// The slow part: the STARK proof, where the keys are.
    pub fn prove(self, account: &Account) -> Result<Transaction, Error> {
        self.prove_for(std::slice::from_ref(account))
    }
    /// [`Self::prove`] with the wallet's addresses: each input is spent with
    /// the key of the address it came to.
    pub fn prove_for(self, accounts: &[Account]) -> Result<Transaction, Error> {
        self.prove_with(accounts, true)
    }
    /// [`Self::prove_for`] with no record for the wallet's own outgoing key
    /// ([`transaction::transfer_undeclared`]): for a mainnet rehearsal that
    /// checks the full view key still sees the spend.
    pub fn prove_undeclared_for(self, accounts: &[Account]) -> Result<Transaction, Error> {
        self.prove_with(accounts, false)
    }
    fn prove_with(self, accounts: &[Account], declared: bool) -> Result<Transaction, Error> {
        let sender = accounts.first().ok_or(Error::Shape)?;
        let inputs = self
            .inputs
            .into_iter()
            .zip(self.owners)
            .map(|((note, path), owner)| {
                let account = accounts
                    .iter()
                    .find(|account| account.index == owner)
                    .ok_or(Error::Ledger("an input's address is missing"))?;
                Ok(Input {
                    key: account.spend.clone(),
                    note,
                    path,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let build = if declared {
            transaction::transfer
        } else {
            transaction::transfer_undeclared
        };
        build(sender, self.anchor, inputs, self.payments, self.fee, self.version)
    }
}

/// The ledger, telling which of the wallet's notes land where in the tree.
struct Tracking<'a> {
    ledger: &'a mut Ledger,
    waiting: BTreeMap<Digest, usize>,
    found: Vec<(usize, u32)>,
    /// Notes are pushed, not hashed up ([`EXACT_DEPTH`]).
    hurry: bool,
}
impl LedgerState for Tracking<'_> {
    fn network(&self) -> u8 {
        self.ledger.network
    }
    fn height(&self) -> u32 {
        self.ledger.height
    }
    fn issued(&self) -> u64 {
        self.ledger.issued
    }
    fn notes(&self) -> u64 {
        self.ledger.tree.len()
    }
    fn contains_anchor(&self, root: &Digest) -> bool {
        self.ledger.contains_anchor(root)
    }
    fn is_spent(&self, nullifier: &Digest) -> Result<bool, Error> {
        Ok(self.ledger.spent.contains(nullifier))
    }
    fn matured_count(&self, height: u32) -> usize {
        LedgerState::matured_count(&*self.ledger, height)
    }
    fn take_matured(&mut self, height: u32) -> Vec<Digest> {
        LedgerState::take_matured(&mut *self.ledger, height)
    }
    fn append(&mut self, note: Digest) -> Result<(), Error> {
        let index = if self.hurry {
            self.ledger.tree.push_leaf(note)?
        } else {
            self.ledger.tree.append(note)?
        };
        if let Some(at) = self.waiting.remove(&note) {
            self.found.push((at, index));
        }
        Ok(())
    }
    fn defer(&mut self, matures_at: u32, notes: Vec<Digest>) {
        LedgerState::defer(&mut *self.ledger, matures_at, notes)
    }
    fn spend(&mut self, nullifiers: BTreeSet<Digest>) {
        LedgerState::spend(&mut *self.ledger, nullifiers)
    }
    fn close(&mut self, height: u32, issued: u64) -> Result<(), Error> {
        if self.hurry {
            self.ledger.close_pushed(height, issued);
            return Ok(());
        }
        LedgerState::close(&mut *self.ledger, height, issued)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ledger::{maturity, subsidy, ATOMS, PREMINE},
        scan::MAX_SCAN_BLOCKS,
    };
    use std::collections::BTreeSet;

    const NET: u8 = 3;

    /// A chain kept by a full ledger, served as pages with real headers.
    #[derive(Clone)]
    struct Chain {
        ledger: Ledger,
        blocks: Vec<ScanBlock2>,
        accumulator: [u8; 32],
    }
    impl Chain {
        fn new() -> Self {
            Self {
                ledger: Ledger::new(NET).unwrap(),
                blocks: Vec::new(),
                accumulator: [0; 32],
            }
        }
        fn mine(&mut self, miner: &Account, transfers: Vec<Transaction>, branch: u8) {
            let height = self.ledger.height + 1;
            let fees: u64 = transfers.iter().map(|tx| tx.statement.fee).sum();
            let cb =
                transaction::coinbase(&miner.address(), subsidy(height) + fees, height).unwrap();
            self.mine_with(cb, transfers, branch);
        }
        /// A block whose coinbase is `cb`, which may pay several miners.
        fn mine_with(&mut self, cb: Transaction, transfers: Vec<Transaction>, branch: u8) {
            let height = self.ledger.height + 1;
            self.ledger.apply(&cb, &transfers).unwrap();
            let prev_hash = self
                .blocks
                .last()
                .map(|b| b.hash.clone())
                .unwrap_or_else(|| "0".repeat(64));
            let spent: BTreeSet<Digest> = transfers
                .iter()
                .flat_map(|tx| tx.statement.nullifiers.iter().copied())
                .collect();
            self.accumulator = accumulate(&self.accumulator, &spent);
            let state_root = state_root(&Committed {
                network: NET,
                height,
                issued: self.ledger.issued,
                notes: self.ledger.tree.len(),
                root: self.ledger.tree.root(),
                nullifiers: self.accumulator,
            });
            let merkle_root = format!("{height:064x}");
            let timestamp = 1_000 + u64::from(height) * 120;
            let nonce = u64::from(branch);
            let hash = block_hash(
                &prev_hash,
                &merkle_root,
                &state_root,
                timestamp,
                nonce,
                u64::from(height),
            );
            self.blocks.push(ScanBlock2 {
                height,
                hash,
                prev_hash,
                merkle_root,
                state_root,
                nonce,
                timestamp,
                transactions: std::iter::once(&cb)
                    .chain(&transfers)
                    .map(ScanTransaction2::of)
                    .collect(),
            });
        }
        /// At most a page's worth of blocks, as a node serves them.
        fn page(&self, from: u32) -> ScanPage2 {
            let first = from as usize - 1;
            let last = (first + MAX_SCAN_BLOCKS as usize).min(self.blocks.len());
            let page = ScanPage2 {
                network: NET,
                tip: self.ledger.height,
                from,
                blocks: self.blocks[first..last].to_vec(),
            };
            ScanPage2::decode(&page.encode().unwrap()).unwrap()
        }
        /// Page after page until the wallet is at the tip.
        fn sync(&self, wallet: &mut LightWallet, account: &Account) {
            for _ in 0..10 {
                wallet.add_page(account, &self.page(wallet.next())).unwrap();
                if wallet.in_sync() {
                    return;
                }
            }
            panic!("the wallet does not catch up");
        }
    }

    fn fee() -> u64 {
        conventional_fee(1, 2)
    }

    /// A coinbase that pays several miners (from the network upgrade on):
    /// each light wallet sees only its share, waits for it to mature like
    /// any reward and spends it.
    #[test]
    fn a_light_wallet_spends_its_share_of_a_shared_coinbase() {
        let alice = Account::from_seed(&[21; 32], NET, 0).unwrap();
        let bob = Account::from_seed(&[22; 32], NET, 0).unwrap();
        let carol = Account::from_seed(&[23; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        let upgrade = crate::ledger::REGTEST_COINBASE_OUTPUTS_HEIGHT;
        while chain.ledger.height < upgrade - 1 {
            chain.mine(&alice, vec![], 0);
        }
        let cb = transaction::coinbase_paying(
            &[
                Payment::new(bob.address(), 5 * ATOMS),
                Payment::new(carol.address(), subsidy(upgrade) - 5 * ATOMS),
            ],
            upgrade,
        )
        .unwrap();
        chain.mine_with(cb, vec![], 0);

        let mut carols = LightWallet::new(NET, 1).unwrap();
        let mut bobs = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut carols, &carol);
        chain.sync(&mut bobs, &bob);
        let seen = carols.balance();
        assert_eq!((seen.immature_atoms, seen.spendable_atoms), (7 * ATOMS, 0));
        assert_eq!(bobs.balance().immature_atoms, 5 * ATOMS);
        assert!(carols.plan(&carol, alice.address(), 1, b"").is_err());

        // Regtest rewards wait two blocks; then both shares are spendable.
        chain.mine(&alice, vec![], 0);
        chain.mine(&alice, vec![], 0);
        chain.sync(&mut carols, &carol);
        chain.sync(&mut bobs, &bob);
        assert_eq!(carols.balance().spendable_atoms, 7 * ATOMS);
        assert_eq!(bobs.balance().spendable_atoms, 5 * ATOMS);
        assert_eq!(carols.anchor(), chain.ledger.tree.root());

        let tx = carols
            .plan(&carol, alice.address(), 2 * ATOMS, b"")
            .unwrap()
            .prove(&carol)
            .unwrap();
        carols.reserve(&tx).unwrap();
        chain.ledger.check_transfer(&tx).unwrap();
        chain.mine(&alice, vec![tx], 0);
        chain.sync(&mut carols, &carol);
        let seen = carols.balance();
        assert!(!seen.pending);
        assert_eq!(seen.spendable_atoms, 5 * ATOMS - fee());
    }

    #[test]
    fn a_light_wallet_rebuilds_the_tree_and_its_payment_is_accepted() {
        let alice = Account::from_seed(&[11; 32], NET, 0).unwrap();
        let bob = Account::from_seed(&[12; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        chain.mine(&alice, vec![], 0);
        chain.mine(&bob, vec![], 0);
        chain.mine(&bob, vec![], 0);

        let mut light = LightWallet::new(NET, 1).unwrap();
        light.add_page(&alice, &chain.page(1)).unwrap();
        assert_eq!((light.height(), light.next(), light.tip()), (3, 4, 3));
        assert_eq!(light.anchor(), chain.ledger.tree.root());
        let seen = light.balance();
        assert_eq!(seen.spendable_atoms, PREMINE);
        assert_eq!(seen.max_sendable_atoms, PREMINE - fee());

        let mut bobs = LightWallet::new(NET, 1).unwrap();
        bobs.add_page(&bob, &chain.page(1)).unwrap();
        // Regtest coinbases wait two blocks: block 2's joins the tree at 4.
        assert_eq!(bobs.balance().immature_atoms, 2 * 12 * ATOMS);
        assert!(bobs.plan(&bob, alice.address(), 1, b"").is_err());

        // Alice pays bob from her light wallet.
        let plan = light
            .plan(&alice, bob.address(), 42 * ATOMS, b"for the phone")
            .unwrap();
        assert_eq!(plan.anchor, chain.ledger.tree.root());
        assert_eq!(plan.fee, fee());
        assert_eq!(plan.change(), PREMINE - 42 * ATOMS - fee());
        assert_eq!(plan.expiry, 3 + PAYMENT_LIFETIME);
        let tx = plan.prove(&alice).unwrap();
        light.reserve(&tx).unwrap();
        let held = light.balance();
        assert!(held.pending);
        assert_eq!(held.spendable_atoms, 0);
        assert_eq!(held.reserved_atoms, PREMINE);
        assert!(light.plan(&alice, bob.address(), 1, b"").is_err());
        let mut light = LightWallet::decode(&light.encode().unwrap()).unwrap();

        // The full ledger takes it, and both light wallets follow.
        chain.ledger.check_transfer(&tx).unwrap();
        chain.mine(&bob, vec![tx.clone()], 0);
        light.add_page(&alice, &chain.page(4)).unwrap();
        bobs.add_page(&bob, &chain.page(4)).unwrap();
        assert_eq!(light.anchor(), chain.ledger.tree.root());
        assert_eq!(bobs.anchor(), chain.ledger.tree.root());

        let seen = light.balance();
        assert!(!seen.pending, "a mined payment frees the wallet");
        assert_eq!(seen.spendable_atoms, PREMINE - 42 * ATOMS - fee());
        let sent = light.history().last().unwrap();
        assert_eq!(sent.txid, tx.txid());
        assert_eq!(sent.paid(), 42 * ATOMS);
        assert_eq!(sent.fee, fee());
        assert_eq!(sent.memo, "for the phone");

        // 42 from alice, and block 2's coinbase is mature now; 3's and 4's
        // (with the fee) are not.
        let seen = bobs.balance();
        assert_eq!(seen.spendable_atoms, 42 * ATOMS + 12 * ATOMS);
        assert_eq!(seen.immature_atoms, 12 * ATOMS + 12 * ATOMS + fee());
        // The block's coinbase comes first, then its transfers.
        let reward = &bobs.history()[bobs.history().len() - 2];
        assert_eq!(
            (reward.coinbase, reward.received, reward.memo.as_str()),
            (true, 12 * ATOMS + fee(), "")
        );
        let got = bobs.history().last().unwrap();
        assert_eq!(
            (got.received, got.spent, got.memo.as_str()),
            (42 * ATOMS, 0, "for the phone")
        );
        // Every mature note's path leads to the ledger's root.
        for owned in bobs.current.unspent().filter(|o| o.index.is_some()) {
            let path = chain.ledger.tree.path(owned.index.unwrap()).unwrap();
            assert_eq!(
                path.root(NET, owned.commitment).unwrap(),
                chain.ledger.tree.root()
            );
        }
        let plan = bobs.plan(&bob, alice.address(), 50 * ATOMS, b"").unwrap();
        assert_eq!(plan.inputs.len(), 2);
        for (note, path) in &plan.inputs {
            let cm = note.commitment(NET).unwrap();
            assert_eq!(path.root(NET, cm).unwrap(), plan.anchor);
        }
    }

    /// A wallet far behind reads most of the chain in a hurry
    /// ([`EXACT_DEPTH`]) and ends with the very ledger a node has: the same
    /// tree, spent set, maturing rewards and last anchors. What it found
    /// deep in the chain is where it was, and it pays.
    #[test]
    fn a_wallet_far_behind_reads_in_a_hurry_and_ends_exact() {
        let alice = Account::from_seed(&[31; 32], NET, 0).unwrap();
        let bob = Account::from_seed(&[32; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        let mut roots = vec![Digest::ZERO];
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
            roots.push(chain.ledger.tree.root());
        }
        let mut alices = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut alices, &alice);
        let early = alices
            .plan(&alice, bob.address(), 3 * ATOMS, b"early")
            .unwrap()
            .prove(&alice)
            .unwrap();
        chain.mine(&alice, vec![early], 0);
        roots.push(chain.ledger.tree.root());
        let tip = EXACT_DEPTH + 2 * MAX_SCAN_BLOCKS + 30;
        while chain.ledger.height < tip {
            let miner = if chain.ledger.height % 3 == 0 {
                &bob
            } else {
                &alice
            };
            chain.mine(miner, vec![], 0);
            roots.push(chain.ledger.tree.root());
        }

        let mut bobs = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut bobs, &bob);
        assert_eq!(bobs.height(), tip);
        assert!(bobs.hurried.is_none());
        assert_eq!(
            postcard::to_allocvec(&bobs.current.ledger).unwrap(),
            postcard::to_allocvec(&chain.ledger).unwrap(),
            "the tree, spent set, rewards and anchors a node has"
        );
        // The copies it keeps were hashed and checked before they were
        // taken, in a hurry or not.
        for copy in [&bobs.settled, &bobs.recent].into_iter().flatten() {
            let height = copy.ledger.height;
            assert_eq!(copy.ledger.tree.root(), roots[height as usize]);
            assert!(copy.ledger.contains_anchor(&roots[height as usize]));
        }
        let first = &bobs.history()[0];
        assert_eq!((first.height, first.received), (4, 3 * ATOMS));
        assert_eq!(first.memo, "early");
        let rewards = bobs.history().iter().filter(|m| m.coinbase).count();
        assert_eq!(rewards as u32, (tip - 4).div_ceil(3));
        for owned in bobs.notes() {
            match owned.index {
                Some(at) => assert_eq!(chain.ledger.tree.commitment(at), Some(owned.commitment)),
                None => assert!(owned.coinbase && owned.height + maturity(NET) > tip),
            }
        }

        let tx = bobs
            .plan(&bob, alice.address(), 5 * ATOMS, b"")
            .unwrap()
            .prove(&bob)
            .unwrap();
        bobs.reserve(&tx).unwrap();
        chain.ledger.check_transfer(&tx).unwrap();
    }

    /// A forged output deep in the chain is caught when the blocks read in
    /// a hurry are checked: at a copy, at the latest. The wallet goes back
    /// to its last copy, which was checked before it was taken.
    #[test]
    fn a_forged_output_read_in_a_hurry_is_caught() {
        let miner = Account::from_seed(&[33; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        let tip = EXACT_DEPTH + 2 * MAX_SCAN_BLOCKS + 30;
        while chain.ledger.height < tip {
            chain.mine(&miner, vec![], 0);
        }
        let forge = |page: &mut ScanPage2, height: u32| {
            let block = &mut page.blocks[(height - page.from) as usize];
            let commitment = &mut block.transactions[0].outputs[0].commitment;
            commitment.0[0] = (commitment.0[0] + 1) % 0x7f00_0001;
        };

        let mut light = LightWallet::new(NET, 1).unwrap();
        let mut page = chain.page(1);
        forge(&mut page, 50);
        assert!(light.add_page(&miner, &page).is_err());
        assert_eq!(light.height(), 0, "nothing was checked yet");
        assert!(light.hurried.is_none());

        light.add_page(&miner, &chain.page(1)).unwrap();
        assert_eq!(light.settled.as_ref().unwrap().ledger.height, 100);
        let mut page = chain.page(101);
        forge(&mut page, 150);
        assert!(light.add_page(&miner, &page).is_err());
        assert_eq!(light.height(), 100, "back to the copy at 100");
        assert!(light.hurried.is_none());
        assert!(light.encode().is_ok());

        chain.sync(&mut light, &miner);
        assert_eq!(light.anchor(), chain.ledger.tree.root());
        assert_eq!(
            postcard::to_allocvec(&light.current.ledger).unwrap(),
            postcard::to_allocvec(&chain.ledger).unwrap()
        );
    }

    #[test]
    fn another_branch_takes_the_wallet_back_to_its_settled_copy() {
        let miner = Account::from_seed(&[13; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..(SETTLE_DEPTH + 29) {
            chain.mine(&miner, vec![], 0);
        }
        // Two branches share the first 129 blocks.
        let mut fork = chain.clone();
        chain.mine(&miner, vec![], 0);
        let mut light = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut light, &miner);
        assert_eq!(light.height(), SETTLE_DEPTH + 30);
        let settled = light.settled.as_ref().unwrap().ledger.height;
        assert!(settled + SETTLE_DEPTH <= light.tip());

        // The chain replaces its last block: the next one names another
        // parent.
        fork.mine(&miner, vec![], 1);
        fork.mine(&miner, vec![], 1);
        light.add_page(&miner, &fork.page(light.next())).unwrap();
        assert_eq!(light.height(), settled, "back to the settled copy");
        assert_eq!(settled, 30, "the line under the tip when it caught up");
        fork.sync(&mut light, &miner);
        assert_eq!(light.height(), SETTLE_DEPTH + 31);
        assert_eq!(light.anchor(), fork.ledger.tree.root());
        assert_eq!(light.history().len(), (SETTLE_DEPTH + 31) as usize);

        // A page that does not start where the wallet is, or of another
        // network, changes nothing.
        let mut wrong = fork.page(1);
        assert!(light.add_page(&miner, &wrong).is_err());
        wrong.from = light.next();
        wrong.network = 2;
        assert!(light.add_page(&miner, &wrong).is_err());
        assert_eq!(light.height(), SETTLE_DEPTH + 31);

        // At the tip, a copy waits until the chain grows a settle depth past
        // it.
        let recent = light.recent.as_ref().unwrap().ledger.height;
        for _ in 0..SETTLE_DEPTH {
            fork.mine(&miner, vec![], 1);
            fork.sync(&mut light, &miner);
        }
        assert_eq!(light.settled.as_ref().unwrap().ledger.height, recent);
    }

    #[test]
    fn a_wallet_born_late_skips_what_came_before_but_keeps_the_tree() {
        let miner = Account::from_seed(&[14; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..6 {
            chain.mine(&miner, vec![], 0);
        }
        let mut late = LightWallet::new(NET, 5).unwrap();
        late.add_page(&miner, &chain.page(1)).unwrap();
        assert_eq!(late.anchor(), chain.ledger.tree.root());
        assert_eq!(late.history().len(), 2);
        assert_eq!(late.balance().immature_atoms, 2 * 12 * ATOMS);
    }

    #[test]
    fn a_page_that_is_not_its_block_is_refused() {
        let alice = Account::from_seed(&[15; 32], NET, 0).unwrap();
        let bob = Account::from_seed(&[16; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        chain.mine(&alice, vec![], 0);
        chain.mine(&bob, vec![], 0);
        chain.mine(&bob, vec![], 0);
        chain.mine(&bob, vec![], 0);

        // A server that hides an output breaks the tree root the header
        // commits to: at once for block 1's (it joins the tree there), and
        // when it matures for a later reward (block 2's joins at 4 here).
        let mut light = LightWallet::new(NET, 1).unwrap();
        let mut hidden = chain.page(1);
        hidden.blocks[0].transactions[0].outputs.clear();
        assert!(light.add_page(&alice, &hidden).is_err());
        assert_eq!(light.height(), 0, "nothing of a refused page is kept");
        let mut hidden = chain.page(1);
        hidden.blocks[1].transactions[0].outputs.clear();
        assert!(light.add_page(&bob, &hidden).is_err());
        assert_eq!(light.height(), 0);

        // So does one that keeps the outputs and rewrites the header.
        let mut forged = chain.page(1);
        forged.blocks[2].state_root = forged.blocks[1].state_root.clone();
        assert!(light.add_page(&bob, &forged).is_err());
        let mut forged = chain.page(1);
        forged.blocks[2].nonce += 1;
        assert!(light.add_page(&bob, &forged).is_err());

        light.add_page(&bob, &chain.page(1)).unwrap();
        assert_eq!(light.height(), 4);
    }

    #[test]
    fn a_signed_checkpoint_confirms_what_the_wallet_read() {
        let miner = Account::from_seed(&[17; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..5 {
            chain.mine(&miner, vec![], 0);
        }
        let mut light = LightWallet::new(NET, 1).unwrap();
        light.add_page(&miner, &chain.page(1)).unwrap();
        assert_eq!(light.verified(), 0);

        // Above what it read: it cannot tell yet.
        assert!(!light.confirm_checkpoint(9, &"0".repeat(64)).unwrap());
        let at4 = chain.blocks[3].hash.clone();
        assert!(light.confirm_checkpoint(4, &at4).unwrap());
        assert_eq!(light.balance().verified, 4);

        // A checkpoint for another block there: the pages were another chain.
        assert!(light.confirm_checkpoint(5, &at4).is_err());
        assert_eq!((light.height(), light.verified()), (0, 0));
    }

    /// Two addresses of one seed: paid apart, a wallet that reads one sees
    /// only its payment; the wallet that reads both spends them together in
    /// one payment and its change goes to the main address.
    #[test]
    fn two_addresses_receive_apart_and_spend_together() {
        let alice = Account::from_seed(&[11; 32], NET, 0).unwrap();
        let seed = [21; 32];
        let accounts: Vec<Account> =
            (0..2).map(|i| Account::from_seed(&seed, NET, i).unwrap()).collect();
        assert_ne!(
            accounts[0].address().encode().unwrap(),
            accounts[1].address().encode().unwrap()
        );
        let mut chain = Chain::new();
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
        }
        let mut payer = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut payer, &alice);
        for (to, amount) in [(0, 30 * ATOMS), (1, 20 * ATOMS)] {
            let tx = payer
                .plan(&alice, accounts[to].address(), amount, b"")
                .unwrap()
                .prove(&alice)
                .unwrap();
            payer.reserve(&tx).unwrap();
            chain.ledger.check_transfer(&tx).unwrap();
            chain.mine(&alice, vec![tx], 0);
            chain.sync(&mut payer, &alice);
        }

        // Reading the main address alone: its payment and nothing else.
        let mut one = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut one, &accounts[0]);
        assert_eq!(one.balance().spendable_atoms, 30 * ATOMS);

        let mut both = LightWallet::new(NET, 1).unwrap();
        assert!(both.add_page_for(&accounts, &chain.page(1)).is_err());
        both.set_addresses(2).unwrap();
        assert!(both.set_addresses(1).is_err());
        assert!(both.set_addresses(MAX_ADDRESSES + 1).is_err());
        let reversed: Vec<Account> =
            [1, 0].map(|i| Account::from_seed(&seed, NET, i).unwrap()).into();
        assert!(both.add_page_for(&reversed, &chain.page(1)).is_err());
        // At least one page: `in_sync` knows only the tip the last one told.
        let sync = |wallet: &mut LightWallet, chain: &Chain| loop {
            wallet.add_page_for(&accounts, &chain.page(wallet.next())).unwrap();
            if wallet.in_sync() {
                break;
            }
        };
        sync(&mut both, &chain);
        assert_eq!(both.balance().spendable_atoms, 50 * ATOMS);
        let owners: BTreeSet<u32> = both.current.unspent().map(|o| o.account).collect();
        assert_eq!(owners, BTreeSet::from([0, 1]));

        // 45 needs both notes: one payment, each spent with its own key.
        let plan = both
            .plan_for(&accounts, alice.address(), 45 * ATOMS, b"together")
            .unwrap();
        assert_eq!(plan.owners.iter().copied().collect::<BTreeSet<_>>(), owners);
        let fee = conventional_fee(2, 2);
        assert_eq!(plan.change(), 5 * ATOMS - fee);
        let tx = plan.prove_for(&accounts).unwrap();
        both.reserve(&tx).unwrap();
        chain.ledger.check_transfer(&tx).unwrap();
        chain.mine(&alice, vec![tx], 0);
        sync(&mut both, &chain);
        let left: Vec<&OwnedNote> = both.current.unspent().collect();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].account, left[0].note.value), (0, 5 * ATOMS - fee));
        assert_eq!(both.history().last().unwrap().memo, "together");

        // The state keeps its addresses; one without the format byte (an
        // older version's) is refused, not misread.
        let saved = both.encode().unwrap();
        assert_eq!(LightWallet::decode(&saved).unwrap().addresses(), 2);
        assert!(LightWallet::decode(&saved[1..]).is_err());
    }

    #[test]
    fn a_deposit_to_an_integrated_address_keeps_its_tag_and_change_is_not_a_deposit() {
        use crate::integrated::{tag_memo, IntegratedAddress};
        let alice = Account::from_seed(&[31; 32], NET, 0).unwrap();
        let exchange = Account::from_seed(&[32; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        // Regtest coinbases wait two blocks: the premine is spendable at 3.
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
        }

        // Alice pays the integrated address of customer 77.
        let deposit_to =
            IntegratedAddress::new(exchange.address().short_address().unwrap(), 77);
        let decoded = IntegratedAddress::decode(&deposit_to.encode(), NET).unwrap();
        assert!(decoded.short.matches(&exchange.address()));
        let mut payer = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut payer, &alice);
        let memo = tag_memo(decoded.tag, "first deposit").unwrap();
        let tx = payer
            .plan(&alice, exchange.address(), 5 * ATOMS, memo.as_bytes())
            .unwrap()
            .prove(&alice)
            .unwrap();
        payer.reserve(&tx).unwrap();
        chain.ledger.check_transfer(&tx).unwrap();
        chain.mine(&alice, vec![tx.clone()], 0);

        let mut books = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut books, &exchange);
        let deposits: Vec<&OwnedNote> = books.notes().iter().filter(|n| !n.change).collect();
        assert_eq!(deposits.len(), 1);
        assert_eq!(
            (deposits[0].tag, deposits[0].txid, deposits[0].note.value, deposits[0].height),
            (Some(77), tx.txid(), 5 * ATOMS, 4)
        );
        assert!(!books.is_spent(deposits[0]));
        assert_eq!(books.history().last().unwrap().tag(), Some(77));

        // The payer's change came back in the same transaction: not a deposit.
        chain.sync(&mut payer, &alice);
        let change: Vec<&OwnedNote> = payer.notes().iter().filter(|n| n.txid == tx.txid()).collect();
        assert_eq!(change.len(), 1);
        assert!(change[0].change && change[0].tag.is_none());
        assert!(payer.pendings().is_empty(), "the mined payment left the list");

        // The tags survive the saved state.
        let books = LightWallet::decode(&books.encode().unwrap()).unwrap();
        assert_eq!(books.notes()[0].tag, Some(77));
    }

    #[test]
    fn several_payments_can_be_pending_at_once_each_with_its_own_notes() {
        let alice = Account::from_seed(&[33; 32], NET, 0).unwrap();
        let exchange = Account::from_seed(&[34; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        chain.mine(&alice, vec![], 0);
        for _ in 0..5 {
            chain.mine(&exchange, vec![], 0);
        }
        let mut hot = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut hot, &exchange);
        let mature = hot.balance().spendable_atoms;
        assert!(mature >= 2 * 12 * ATOMS, "two mature coinbases at least");

        let first = hot
            .plan(&exchange, alice.address(), 5 * ATOMS, b"withdrawal 1")
            .unwrap()
            .prove(&exchange)
            .unwrap();
        hot.reserve(&first).unwrap();
        let second = hot
            .plan(&exchange, alice.address(), 6 * ATOMS, b"withdrawal 2")
            .unwrap()
            .prove(&exchange)
            .unwrap();
        hot.reserve(&second).unwrap();
        assert_eq!(hot.pendings().len(), 2);
        assert_eq!(hot.pending().unwrap().txid, first.txid(), "oldest first");
        let used: BTreeSet<Digest> = first.statement.nullifiers.iter().copied().collect();
        assert!(second.statement.nullifiers.iter().all(|nf| !used.contains(nf)));
        let held = hot.balance();
        assert!(held.pending);
        assert_eq!(held.reserved_atoms + held.spendable_atoms, mature);

        // The same payment cannot hold its notes twice.
        assert!(hot.reserve(&first).is_err());
        // One the network refused frees only its own notes.
        assert!(hot.release_txid(&second.txid()));
        assert!(!hot.release_txid(&second.txid()));
        assert_eq!(hot.pendings().len(), 1);
        hot.reserve(&second).unwrap();

        // Both are mined in the same block, and both leave the list.
        chain.ledger.check_transfer(&first).unwrap();
        chain.ledger.check_transfer(&second).unwrap();
        chain.mine(&alice, vec![first, second], 0);
        chain.sync(&mut hot, &exchange);
        assert!(hot.pendings().is_empty());
        assert!(!hot.balance().pending);
    }

    #[test]
    fn a_merge_joins_the_smallest_notes_into_one_and_the_chain_accepts_it() {
        let alice = Account::from_seed(&[35; 32], NET, 0).unwrap();
        let exchange = Account::from_seed(&[36; 32], NET, 0).unwrap();
        let nobody = Account::from_seed(&[37; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        chain.mine(&alice, vec![], 0);
        for _ in 0..4 {
            chain.mine(&exchange, vec![], 0);
        }
        // A deposit of 1 ZKA, smaller than the exchange's coinbases.
        let mut payer = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut payer, &alice);
        let deposit = payer
            .plan(&alice, exchange.address(), ATOMS, b"")
            .unwrap()
            .prove(&alice)
            .unwrap();
        chain.mine(&alice, vec![deposit], 0);
        chain.mine(&alice, vec![], 0);
        chain.mine(&alice, vec![], 0);
        let mut hot = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut hot, &exchange);
        let total = |b: LightBalance| b.spendable_atoms + b.immature_atoms + b.reserved_atoms;
        let before = total(hot.balance());
        let accounts = std::slice::from_ref(&exchange);

        let plan = hot.plan_merge(accounts, 2).unwrap().expect("notes to merge");
        let fee = conventional_fee(2, 2);
        let values: Vec<u64> = plan.inputs.iter().map(|(note, _)| note.value).collect();
        assert_eq!(values.len(), 2);
        assert_eq!(values.iter().min(), Some(&ATOMS), "the smallest note goes first");
        let merged: u64 = values.iter().sum();
        assert_eq!((plan.amount(), plan.change(), plan.fee), (merged - fee, 0, fee));
        let merge = plan.prove(&exchange).unwrap();
        hot.reserve(&merge).unwrap();
        chain.ledger.check_transfer(&merge).unwrap();
        let txid = merge.txid();
        chain.mine(&alice, vec![merge], 0);
        chain.sync(&mut hot, &exchange);

        assert_eq!(total(hot.balance()), before - fee, "only the fee is gone");
        let outputs: Vec<&OwnedNote> = hot.notes().iter().filter(|n| n.txid == txid).collect();
        assert_eq!(outputs.len(), 2);
        assert!(outputs.iter().all(|n| n.change), "a merge is never a deposit");
        assert!(outputs.iter().any(|n| n.note.value == merged - fee));
        // The empty second output is not merged again.
        let next = hot.plan_merge(accounts, MAX_INPUTS).unwrap().expect("notes to merge");
        assert!(next.inputs.iter().all(|(note, _)| note.value > 0));
        // Fewer than two notes: nothing to merge.
        let mut empty = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut empty, &nobody);
        assert!(empty.plan_merge(std::slice::from_ref(&nobody), MAX_INPUTS).unwrap().is_none());
    }

    /// A chain where the exchange's withdrawal P1 is mined on branch 0, and
    /// branch 1 (the same parent, one block longer) does not carry it; the
    /// exchange's wallet read branch 0 and then branch 1. With
    /// `deposit_on_fork`, branch 1 brings the exchange a note larger than any
    /// it had. Returns branch 1, alice, the exchange, the customer, the
    /// exchange's wallet and P1.
    fn reorganised_withdrawal(
        deposit_on_fork: bool,
    ) -> (Chain, Account, Account, Account, LightWallet, Transaction) {
        let alice = Account::from_seed(&[41; 32], NET, 0).unwrap();
        let hot = Account::from_seed(&[42; 32], NET, 0).unwrap();
        let customer = Account::from_seed(&[43; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        chain.mine(&alice, vec![], 0); // the premine
        for _ in 0..5 {
            chain.mine(&hot, vec![], 0);
        }
        chain.mine(&alice, vec![], 0);
        chain.mine(&alice, vec![], 0);
        let mut alices = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut alices, &alice);
        let mut hots = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut hots, &hot);
        let fork_point = chain.clone();

        // One order: the withdrawal, reserved, then mined on branch 0.
        let p1 = hots
            .plan(&hot, customer.address(), 5 * ATOMS, b"withdrawal 1")
            .unwrap()
            .prove(&hot)
            .unwrap();
        hots.reserve(&p1).unwrap();
        chain.ledger.check_transfer(&p1).unwrap();
        chain.mine(&alice, vec![p1.clone()], 0);
        chain.sync(&mut hots, &hot);
        assert!(hots.pendings().is_empty(), "mined: it leaves the pending list");
        assert!(hots.history().iter().any(|m| m.txid == p1.txid() && m.spent > 0));

        // Branch 1: the same parent, no P1, one block longer.
        let mut fork = fork_point;
        let mut transfers = Vec::new();
        if deposit_on_fork {
            let deposit = alices
                .plan(&alice, hot.address(), 50 * ATOMS, b"")
                .unwrap()
                .prove(&alice)
                .unwrap();
            fork.ledger.check_transfer(&deposit).unwrap();
            transfers.push(deposit);
        }
        fork.mine(&alice, transfers, 1);
        fork.mine(&alice, vec![], 1);
        // The wallet reads branch 1: the parent differs, it rewinds.
        hots.add_page(&hot, &fork.page(hots.next())).unwrap();
        fork.sync(&mut hots, &hot);
        assert_eq!(hots.height(), fork.ledger.height);
        (fork, alice, hot, customer, hots, p1)
    }

    /// What `withdrawal_status` in src/quantic/stark_wallet/rpc.rs answered
    /// before the bug bounty fixes (26/12/2026): `expired` as soon as the
    /// wallet neither showed a payment mined nor held it. The audit of the
    /// regrouped page, which is not fixed, still reads statuses with it.
    fn audit_rpc_status(wallet: &LightWallet, txid: [u8; 32]) -> &'static str {
        let mined = wallet.history().iter().any(|m| m.txid == txid && m.spent > 0);
        let pending = wallet.pendings().iter().any(|p| p.txid == txid);
        match (mined, pending) {
            (true, _) => "confirmed",
            (false, true) => "pending",
            (false, false) => "expired",
        }
    }

    /// Bug bounty ZQ-04A (26/12/2026): after a branch change that undid the
    /// block with the withdrawal, the wallet forgot it while it was still
    /// valid on the new branch; the RPC called it `expired`, the exchange paid
    /// the order again with the new, larger note, and both payments were
    /// mined. Now the rewind holds it again: it stays pending, its notes stay
    /// out of other payments, and once branch 1 mines it the customer is
    /// paid once.
    #[test]
    fn a_reorganised_payment_stays_held_while_it_is_still_valid() {
        let (mut fork, alice, hot, customer, hots, p1) = reorganised_withdrawal(true);
        let held: Vec<[u8; 32]> = hots.pendings().iter().map(|p| p.txid).collect();
        assert_eq!(held, vec![p1.txid()], "held again after the reorganisation");
        assert!(!hots.history().iter().any(|m| m.txid == p1.txid()));
        assert!(hots.balance().reserved_atoms > 0);
        fork.ledger.check_transfer(&p1).expect("P1 still valid on branch 1");
        // Saved and read back, the state still holds it.
        let mut hots = LightWallet::decode(&hots.encode().unwrap()).unwrap();
        assert_eq!(hots.pendings().len(), 1);

        // Another payment cannot take P1's notes.
        let used: BTreeSet<Digest> = p1.statement.nullifiers.iter().copied().collect();
        let other = hots
            .plan(&hot, alice.address(), 5 * ATOMS, b"another order")
            .unwrap()
            .prove(&hot)
            .unwrap();
        assert!(other.statement.nullifiers.iter().all(|nf| !used.contains(nf)));
        assert!(hots.reserve(&p1).is_err(), "P1 already holds its notes");

        // P1 broadcast again and mined on branch 1: it leaves the list once.
        fork.mine(&alice, vec![p1.clone()], 1);
        fork.sync(&mut hots, &hot);
        assert!(hots.pendings().is_empty());
        assert!(hots.history().iter().any(|m| m.txid == p1.txid() && m.spent > 0));
        let mut customers = LightWallet::new(NET, 1).unwrap();
        fork.sync(&mut customers, &customer);
        assert_eq!(customers.balance().spendable_atoms, 5 * ATOMS, "one order, paid once");
    }

    /// The control of ZQ-04A, kept: when the retry spends the same note as
    /// the first payment (here because the network refused P1 and it was
    /// released by hand), consensus mines one of them only.
    #[test]
    fn a_retry_that_reuses_the_first_payments_note_conflicts_with_it() {
        let (mut fork, alice, hot, customer, mut hots, p1) = reorganised_withdrawal(false);
        assert_eq!(hots.pendings().len(), 1, "held again after the reorganisation");
        assert!(hots.release_txid(&p1.txid()));
        let p2 = hots
            .plan(&hot, customer.address(), 5 * ATOMS, b"withdrawal 1, again")
            .unwrap()
            .prove(&hot)
            .unwrap();
        let used: BTreeSet<Digest> = p1.statement.nullifiers.iter().copied().collect();
        assert!(p2.statement.nullifiers.iter().any(|nf| used.contains(nf)), "the same note again");
        fork.mine(&alice, vec![p1.clone()], 1);
        assert!(fork.ledger.check_transfer(&p2).is_err(), "consensus refuses the second");
    }

    /// Page after page for a wallet of several addresses.
    fn sync_for(chain: &Chain, wallet: &mut LightWallet, accounts: &[Account]) {
        for _ in 0..10 {
            wallet.add_page_for(accounts, &chain.page(wallet.next())).unwrap();
            if wallet.in_sync() {
                return;
            }
        }
        panic!("the wallet does not catch up");
    }

    /// Bug bounty ZQ-12 (26/12/2026, restoring additional addresses): the
    /// addresses come from the seed and an index, so a restore can derive
    /// them again, but the engine reads for as many as it is told before its
    /// first page. One that starts with one does not see what came to #1,
    /// and adding #1 afterwards reads it from the next block only: that is
    /// why the CLI's `restore --addresses N` tells the engine before the
    /// first page (see `a_restore_told_its_addresses_finds_their_past` in
    /// the wallet CLI), and `new-address` on a wallet that already read the
    /// chain says so.
    #[test]
    fn a_restore_reads_the_past_only_of_the_addresses_it_starts_with() {
        let alice = Account::from_seed(&[51; 32], NET, 0).unwrap();
        let seed = [52; 32];
        let account = |i: u32| Account::from_seed(&seed, NET, i).unwrap();
        // Deterministic: the same seed and index give the same address; the
        // index changes it; another seed's #1 is another address.
        assert_eq!(account(1).address().encode().unwrap(), account(1).address().encode().unwrap());
        assert_ne!(account(0).address().encode().unwrap(), account(1).address().encode().unwrap());
        let stranger = Account::from_seed(&[53; 32], NET, 1).unwrap();
        assert_ne!(stranger.address().encode().unwrap(), account(1).address().encode().unwrap());

        let mut chain = Chain::new();
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
        }
        let mut payer = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut payer, &alice);
        // Paid at #1, an address the original device had made.
        let tx = payer
            .plan(&alice, account(1).address(), 20 * ATOMS, b"")
            .unwrap()
            .prove(&alice)
            .unwrap();
        chain.ledger.check_transfer(&tx).unwrap();
        chain.mine(&alice, vec![tx], 0);
        chain.mine(&alice, vec![], 0);

        let one = vec![account(0)];
        let two = vec![account(0), account(1)];
        // Restored from the words with one address.
        let mut restored = LightWallet::new(NET, 1).unwrap();
        sync_for(&chain, &mut restored, &one);
        let first = restored.balance().spendable_atoms;
        // `new-address` after the restore: #1 again, read from the next block.
        restored.set_addresses(2).unwrap();
        chain.mine(&alice, vec![], 0);
        sync_for(&chain, &mut restored, &two);
        let after_adding = restored.balance().spendable_atoms;
        // Positive control: told two addresses before its first page.
        let mut told = LightWallet::new(NET, 1).unwrap();
        told.set_addresses(2).unwrap();
        sync_for(&chain, &mut told, &two);
        let control = told.balance().spendable_atoms;
        assert_eq!(first, 0, "the restore does not see #1");
        assert_eq!(after_adding, 0, "adding #1 later does not find its past payment");
        assert_eq!(control, 20 * ATOMS, "a read that knows #1 from the start finds it");
    }

    /// Bug bounty (26/12/2026, light wallet "fictitious chain"): a page
    /// server cannot hide or forge an output inside the chain it serves
    /// (each block is checked against its header; see
    /// `a_page_that_is_not_its_block_is_refused`), but nothing checks proof
    /// of work: it can serve another branch, even one that leaves the chain
    /// under a checkpoint the wallet confirmed. The wallet went back to its
    /// settled copy, lowered `verified` and showed the branch until a signed
    /// checkpoint at a height it covered said otherwise. Now such a page is
    /// refused, at the tip and while the wallet reads again after a branch
    /// change above the checkpoint, and the checkpoint stays.
    #[test]
    fn a_fake_branch_under_a_confirmed_checkpoint_is_refused() {
        let alice = Account::from_seed(&[61; 32], NET, 0).unwrap();
        let shop = Account::from_seed(&[62; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
        }
        let fork_point = chain.clone();
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
        }
        let mut shops = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut shops, &shop);
        let h = chain.ledger.height;
        let real = chain.blocks[h as usize - 1].hash.clone();
        assert!(shops.confirm_checkpoint(h, &real).unwrap());
        assert_eq!(shops.verified(), h);

        // The server's branch leaves the chain at block 3, under the
        // checkpoint at 6: there alice paid the shop 1,000 (a valid payment
        // she never sends to the real network), and it is longer.
        let mut alices = LightWallet::new(NET, 1).unwrap();
        fork_point.sync(&mut alices, &alice);
        let fake_payment = alices
            .plan(&alice, shop.address(), 1_000 * ATOMS, b"order 42")
            .unwrap()
            .prove(&alice)
            .unwrap();
        let mut fake = fork_point.clone();
        fake.mine(&alice, vec![fake_payment], 1);
        for _ in 0..6 {
            fake.mine(&alice, vec![], 1);
        }
        // At the tip: refused, nothing undone, the checkpoint kept.
        assert!(shops.add_page(&shop, &fake.page(shops.next())).is_err());
        assert_eq!((shops.height(), shops.verified()), (h, h));
        assert_eq!(shops.balance().spendable_atoms, 0);
        assert_eq!(shops.balance().verified, h);

        // Two blocks more on the real chain, and the server's branch goes
        // past them: the wallet goes back (its state is above the
        // checkpoint), but reading again it refuses the block 4 of the
        // branch, which is not the one the checkpoint signed.
        let at_checkpoint = chain.clone();
        chain.mine(&alice, vec![], 0);
        chain.mine(&alice, vec![], 0);
        chain.sync(&mut shops, &shop);
        assert_eq!(shops.height(), h + 2);
        shops.add_page(&shop, &fake.page(shops.next())).unwrap();
        assert!(shops.height() < h, "back under the branch");
        let refused = shops.add_page(&shop, &fake.page(shops.next()));
        assert!(refused.is_err());
        assert_eq!(shops.height(), 3, "the blocks the branch shares with the chain");
        assert_eq!(shops.balance().spendable_atoms, 0, "the fake payment never shows");
        assert_eq!(shops.balance().verified, 3, "never above what it read");
        // The real pages bring the signed blocks again: the checkpoint stands.
        chain.sync(&mut shops, &shop);
        assert_eq!((shops.height(), shops.verified()), (h + 2, h));
        assert!(shops.confirm_checkpoint(h, &real).unwrap());

        // Control: a branch change above the checkpoint is followed.
        let mut reorganised = at_checkpoint;
        for _ in 0..3 {
            reorganised.mine(&alice, vec![], 2);
        }
        shops.add_page(&shop, &reorganised.page(shops.next())).unwrap();
        reorganised.sync(&mut shops, &shop);
        assert_eq!((shops.height(), shops.verified()), (h + 3, h));
        let tip = reorganised.blocks.last().unwrap().hash.clone();
        assert!(shops.confirm_checkpoint(h + 3, &tip).unwrap());
        assert_eq!(shops.verified(), h + 3);
    }

    /// Bug bounty #24 (26/12/2026): a branch that is not authentic (no proof
    /// of work is checked, so 40 blocks of it cost nothing) ran past a held
    /// payment's expiry and the wallet dropped the payment for good: the
    /// signed checkpoint then caught the branch and the wallet read the real
    /// chain again, where the payment was still valid, without holding it.
    /// The branch leaves the chain above the checkpoint the wallet confirmed,
    /// so the wallet follows it; undoing it holds the payment again.
    #[test]
    fn a_fake_branch_past_the_expiry_does_not_free_a_held_payment_for_good() {
        let alice = Account::from_seed(&[71; 32], NET, 0).unwrap();
        let shop = Account::from_seed(&[72; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..4 {
            chain.mine(&alice, vec![], 0);
        }
        let fork_point = chain.clone();
        let at4 = chain.blocks[3].hash.clone();
        chain.mine(&alice, vec![], 0);
        let h = chain.ledger.height;
        let real = chain.blocks[h as usize - 1].hash.clone();
        let mut alices = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut alices, &alice);
        assert!(alices.confirm_checkpoint(4, &at4).unwrap());
        let p = alices
            .plan(&alice, shop.address(), 7 * ATOMS, b"order 9")
            .unwrap()
            .prove(&alice)
            .unwrap();
        alices.reserve(&p).unwrap();
        let held = alices.balance().reserved_atoms;
        assert!(held > 0);
        // Control: a wallet that holds the same payment and reads only the
        // real chain keeps it.
        let mut control = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut control, &alice);
        control.reserve(&p).unwrap();
        chain.mine(&alice, vec![], 0);
        chain.sync(&mut control, &alice);

        let mut fake = fork_point;
        for _ in 0..(PAYMENT_LIFETIME + 10) {
            fake.mine(&alice, vec![], 1);
        }
        alices.add_page(&alice, &fake.page(alices.next())).unwrap();
        fake.sync(&mut alices, &alice);
        assert!(alices.pendings().is_empty(), "past its expiry on the fake branch");
        // Caught by the signed checkpoint, then the real chain again.
        assert!(alices.confirm_checkpoint(h, &real).is_err());
        chain.sync(&mut alices, &alice);
        assert!(chain.ledger.check_transfer(&p).is_ok(), "still valid on the real chain");
        assert_eq!(alices.height(), chain.ledger.height);
        assert_eq!(control.balance().reserved_atoms, held);
        assert_eq!(alices.balance().reserved_atoms, held, "held again");
        assert_eq!(alices.pendings().iter().map(|q| q.txid).collect::<Vec<_>>(), vec![p.txid()]);
        // Mined on the real chain, it leaves the list as any payment does.
        chain.mine(&alice, vec![p.clone()], 0);
        chain.sync(&mut alices, &alice);
        assert!(alices.pendings().is_empty());
    }

    /// What a block dropped is forgotten once that block can no longer be
    /// undone: under the settled copy and the signed checkpoint.
    #[test]
    fn the_payments_dropped_by_final_blocks_are_forgotten() {
        let alice = Account::from_seed(&[73; 32], NET, 0).unwrap();
        let shop = Account::from_seed(&[74; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
        }
        let mut alices = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut alices, &alice);
        assert!(alices.confirm_checkpoint(3, &chain.blocks[2].hash).unwrap());
        let p = alices
            .plan(&alice, shop.address(), ATOMS, b"")
            .unwrap()
            .prove(&alice)
            .unwrap();
        alices.reserve(&p).unwrap();
        chain.mine(&alice, vec![p], 0);
        chain.sync(&mut alices, &alice);
        assert_eq!(alices.dropped.len(), 1, "kept while block 4 can be undone");
        while chain.ledger.height < 4 + SETTLE_DEPTH + SETTLE_STEP {
            chain.mine(&alice, vec![], 0);
        }
        chain.sync(&mut alices, &alice);
        assert!(alices.settled.as_ref().unwrap().ledger.height >= 4);
        assert_eq!(alices.dropped.len(), 1, "the checkpoint is still at block 3");
        let h = chain.ledger.height;
        assert!(alices.confirm_checkpoint(h, &chain.blocks[h as usize - 1].hash).unwrap());
        assert!(alices.dropped.is_empty());
    }

    /// A state saved before the fixes (format 4) is read: the same wallet,
    /// with no payment dropped by a block on record.
    #[test]
    fn a_state_of_format_4_is_still_read() {
        let alice = Account::from_seed(&[75; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..3 {
            chain.mine(&alice, vec![], 0);
        }
        let mut wallet = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut wallet, &alice);
        let p = wallet
            .plan(&alice, alice.address(), ATOMS, b"")
            .unwrap()
            .prove(&alice)
            .unwrap();
        wallet.reserve(&p).unwrap();
        // What 5.5.1 wrote: the format byte and the fields it had.
        #[derive(Serialize)]
        struct Written<'a> {
            network: u8,
            birth: u32,
            tip: u32,
            current: &'a State,
            settled: &'a Option<State>,
            recent: &'a Option<State>,
            pending: &'a Vec<Pending>,
            verified: u32,
            addresses: u32,
        }
        let mut old = vec![4u8];
        old.extend(
            postcard::to_allocvec(&Written {
                network: wallet.network,
                birth: wallet.birth,
                tip: wallet.tip,
                current: &wallet.current,
                settled: &wallet.settled,
                recent: &wallet.recent,
                pending: &wallet.pending,
                verified: wallet.verified,
                addresses: wallet.addresses,
            })
            .unwrap(),
        );
        let read = LightWallet::decode(&old).unwrap();
        assert_eq!(read.balance(), wallet.balance());
        assert_eq!(read.pendings().len(), 1);
        assert!(read.dropped.is_empty());
        assert_eq!(read.encode().unwrap()[0], STATE_FORMAT);
        // Other bytes, or a format byte this version does not know, are refused.
        assert!(LightWallet::decode(&old[..old.len() - 1]).is_err());
        let mut other = old.clone();
        other[0] = 9;
        assert!(LightWallet::decode(&other).is_err());
    }

    /// Bug bounty #19 (26/12/2026): `plan_merge` took the smallest notes
    /// first and failed if they did not cover the fee (100 atoms per input),
    /// so eight notes of one atom, which anyone can send to a deposit
    /// address, made every merge fail though the wallet had notes worth
    /// merging. Notes worth no more than their input's fee are now left out,
    /// and a count the proof pads falls back to a shape the notes pay for.
    #[test]
    fn dust_does_not_block_a_merge() {
        let alice = Account::from_seed(&[81; 32], NET, 0).unwrap();
        let hot = Account::from_seed(&[82; 32], NET, 0).unwrap();
        let clean = Account::from_seed(&[83; 32], NET, 0).unwrap();
        let thin = Account::from_seed(&[84; 32], NET, 0).unwrap();
        let dusty = Account::from_seed(&[85; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        let upgrade = crate::ledger::REGTEST_COINBASE_OUTPUTS_HEIGHT;
        while chain.ledger.height < upgrade - 1 {
            chain.mine(&alice, vec![], 0);
        }
        // One shared reward: for `hot` eight dust notes and four of 1 ZKA,
        // for `clean` only the four of 1 ZKA, for `thin` three notes just
        // over an input's fee and one at it, for `dusty` two at it; the
        // rest to alice.
        let mut payments: Vec<Payment> = (0..8).map(|_| Payment::new(hot.address(), 1)).collect();
        payments.extend((0..4).map(|_| Payment::new(hot.address(), ATOMS)));
        payments.extend((0..4).map(|_| Payment::new(clean.address(), ATOMS)));
        payments.extend((0..3).map(|_| Payment::new(thin.address(), 120)));
        payments.push(Payment::new(thin.address(), 100));
        payments.extend((0..2).map(|_| Payment::new(dusty.address(), 100)));
        let given: u64 = payments.iter().map(|p| p.value).sum();
        payments.push(Payment::new(alice.address(), subsidy(upgrade) - given));
        let cb = transaction::coinbase_paying(&payments, upgrade).unwrap();
        chain.mine_with(cb, vec![], 0);
        chain.mine(&alice, vec![], 0);
        chain.mine(&alice, vec![], 0);
        let synced = |account: &Account| {
            let mut wallet = LightWallet::new(NET, 1).unwrap();
            chain.sync(&mut wallet, account);
            wallet
        };
        let (hots, cleans, thins, dusties) = (synced(&hot), synced(&clean), synced(&thin), synced(&dusty));
        assert_eq!(hots.balance().spendable_atoms, 4 * ATOMS + 8);
        // With the dust: the notes worth merging are merged, the dust stays.
        for (at_most, merged) in [(8usize, 4usize), (4, 4), (2, 2)] {
            let plan = hots.plan_merge(std::slice::from_ref(&hot), at_most).unwrap().unwrap();
            assert_eq!(plan.inputs.len(), merged, "{at_most}");
            assert!(plan.inputs.iter().all(|(note, _)| note.value == ATOMS));
            assert_eq!(plan.fee, conventional_fee(merged, 2));
            assert_eq!(plan.amount(), merged as u64 * ATOMS - plan.fee);
        }
        // Control: without the dust the merge is the same as before.
        let control = cleans.plan_merge(std::slice::from_ref(&clean), 8).unwrap().unwrap();
        assert_eq!(control.inputs.len(), 4);
        assert_eq!(control.amount(), 4 * ATOMS - conventional_fee(4, 2));
        // Three notes of 120 atoms pay for four inputs (400) with 360: two of
        // them are merged instead (240 for 200). The note of 100 is left out.
        let plan = thins.plan_merge(std::slice::from_ref(&thin), 8).unwrap().unwrap();
        assert_eq!(plan.inputs.len(), 2);
        assert!(plan.inputs.iter().all(|(note, _)| note.value == 120));
        assert_eq!((plan.fee, plan.amount()), (200, 40));
        // Only notes at the fee of their input: nothing to merge, not an error.
        assert!(dusties.plan_merge(std::slice::from_ref(&dusty), 8).unwrap().is_none());
    }

    /// Bug bounty (26/12/2026, watch-only and hot servers disagreed): a
    /// payment of the wallet to one of its own integrated addresses. The
    /// light wallet (the hot RPC) marked every output to itself in its own
    /// payment as change, so `get_deposits` left it out; the incoming view
    /// key (the watch-only RPC) marks change only by its memo, so it listed
    /// a deposit with the tag. Both now go by the mark: a deposit on both,
    /// and the change of the same payment is change on both.
    #[test]
    fn a_tagged_payment_to_itself_is_a_deposit_on_both_servers() {
        let hot = Account::from_seed(&[102; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        chain.mine(&hot, vec![], 0); // the premine, to the exchange
        chain.mine(&hot, vec![], 0);
        let mut hots = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut hots, &hot);
        let memo = crate::integrated::tag_memo(4242, "").unwrap();
        let tx = hots
            .plan(&hot, hot.address(), 10 * ATOMS, memo.as_bytes())
            .unwrap()
            .prove(&hot)
            .unwrap();
        chain.ledger.check_transfer(&tx).unwrap();
        chain.mine(&hot, vec![tx.clone()], 0);
        chain.sync(&mut hots, &hot);
        let mut hot_view: Vec<(u64, Option<u64>, bool)> = hots
            .notes()
            .iter()
            .filter(|n| n.txid == tx.txid())
            .map(|n| (n.note.value, n.tag, n.change))
            .collect();
        let mut watcher = crate::scan::IncomingViewer::new(hot.incoming_view_key().unwrap());
        watcher.add_page(&chain.page(1).view()).unwrap();
        let mut watch_view: Vec<(u64, Option<u64>, bool)> = watcher
            .receipts()
            .received
            .iter()
            .filter(|r| r.txid == tx.txid())
            .map(|r| (r.value, crate::integrated::memo_tag(&r.memo), r.change))
            .collect();
        hot_view.sort_unstable();
        watch_view.sort_unstable();
        assert_eq!(hot_view, watch_view, "one rule on both servers");
        assert_eq!(hot_view.len(), 2);
        assert!(hot_view.contains(&(10 * ATOMS, Some(4242), false)), "the deposit");
        assert!(hot_view.iter().any(|&(v, t, c)| v != 10 * ATOMS && t.is_none() && c), "its change");
        // A reward is never change, on either server.
        let reward = |n: &&OwnedNote| n.coinbase;
        assert!(hots.notes().iter().filter(reward).all(|n| !n.change));
    }

    #[test]
    fn deep_reorg_stalls_report_error_without_wiping_state() {
        let alice = Account::from_seed(&[103; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        for _ in 0..5 {
            chain.mine(&alice, vec![], 0);
        }
        let mut wallet = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut wallet, &alice);
        assert_eq!(wallet.height(), 5);
        assert_eq!(wallet.unverified_blocks(), 5);

        // Simulate a settled copy at block 2 while the served chain diverges at block 2.
        let mut settled_wallet = LightWallet::new(NET, 1).unwrap();
        let mut first_two = chain.page(1);
        first_two.blocks.truncate(2);
        settled_wallet.add_page(&alice, &first_two).unwrap();
        wallet.settled = Some(settled_wallet.current.clone());
        let saved_balance = settled_wallet.balance().immature_atoms + settled_wallet.balance().spendable_atoms;

        let bad_page = |from: u32| ScanPage2 {
            network: NET,
            from,
            tip: 10,
            blocks: vec![ScanBlock2 {
                height: from,
                hash: format!("fork-{from}"),
                prev_hash: format!("wrong-prev-{from}"),
                merkle_root: "0".into(),
                state_root: "0".into(),
                timestamp: 0,
                nonce: 0,
                transactions: Vec::new(),
            }],
        };

        // First two rewinds succeed (returning to settled height 2); third surfaces the stall error.
        assert!(wallet.add_page(&alice, &bad_page(6)).is_ok());
        assert_eq!(wallet.height(), 2);
        assert!(wallet.add_page(&alice, &bad_page(3)).is_ok());
        assert_eq!(wallet.height(), 2);
        let err = wallet.add_page(&alice, &bad_page(3)).unwrap_err();
        assert!(matches!(err, Error::Ledger(DEEP_REORG_STALL)), "got {err:?}");
        assert_eq!(wallet.height(), 2, "state must not be wiped");
        assert_eq!(
            wallet.balance().immature_atoms + wallet.balance().spendable_atoms,
            saved_balance
        );
    }

    #[test]
    fn check_shape_rejects_regrouped_outputs_or_bad_fee() {
        let out = crate::scan::ScanOutput {
            commitment: Digest::ZERO,
            envelope: crate::wallet::Envelope {
                kem: vec![],
                nonce: [0; 12],
                encrypted: vec![],
                out_nonce: [0; 12],
                outgoing: vec![],
            },
        };
        let tx = |nullifiers: usize, outputs: usize, fee: u64| ScanTransaction2 {
            txid: [1; 32],
            nullifiers: vec![Digest::ZERO; nullifiers],
            fee,
            outputs: vec![out.clone(); outputs],
        };
        let coinbase = ScanTransaction2 {
            txid: [0; 32],
            nullifiers: Vec::new(),
            fee: 0,
            outputs: vec![out.clone()],
        };
        let block = |transfer: ScanTransaction2| ScanBlock2 {
            height: 2,
            hash: "h2".into(),
            prev_hash: "h1".into(),
            merkle_root: "0".into(),
            state_root: "0".into(),
            timestamp: 0,
            nonce: 0,
            transactions: vec![coinbase.clone(), transfer],
        };
        assert!(check_shape(&block(tx(2, 2, conventional_fee(2, 2))), 2).is_ok());
        assert!(check_shape(&block(tx(2, 3, conventional_fee(2, 2))), 2).is_err());
        assert!(check_shape(&block(tx(3, 2, conventional_fee(4, 2))), 2).is_err());
        assert!(check_shape(&block(tx(2, 2, 0)), 2).is_err());
    }

    /// AUDIT (scan-page regrouping, repeated nullifier, txid and fee): the
    /// header binds the block's note commitments (in order), its nullifier
    /// set and what was issued, not which transaction each output or
    /// nullifier belongs to, nor txids, fees or envelopes. A page that moves
    /// a customer's deposit into the exchange's own withdrawal, copies the
    /// withdrawal's nullifier into another transaction and relabels its txid
    /// and fee passes, even under a signed checkpoint. Since change goes by
    /// its mark (bug bounty, 26/12/2026) the moved deposit is still listed
    /// as a deposit; its txid and the withdrawal's are still the page's word.
    #[test]
    fn audit_a_regrouped_page_of_a_real_block_passes() {
        let alice = Account::from_seed(&[111; 32], NET, 0).unwrap();
        let hot = Account::from_seed(&[112; 32], NET, 0).unwrap();
        let other = Account::from_seed(&[113; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        chain.mine(&alice, vec![], 0); // the premine, to the customer
        for _ in 0..3 {
            chain.mine(&hot, vec![], 0); // rewards that mature for the exchange
        }
        let mut alices = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut alices, &alice);
        let mut hots = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut hots, &hot);
        let memo = crate::integrated::tag_memo(77, "").unwrap();
        let deposit = alices
            .plan(&alice, hot.address(), 3 * ATOMS, memo.as_bytes())
            .unwrap()
            .prove(&alice)
            .unwrap();
        let withdrawal = hots
            .plan(&hot, other.address(), ATOMS, b"")
            .unwrap()
            .prove(&hot)
            .unwrap();
        chain.mine(&alice, vec![deposit.clone(), withdrawal.clone()], 0);
        let h = chain.ledger.height;
        let real = chain.blocks[h as usize - 1].hash.clone();

        let mut genuine = LightWallet::new(NET, 1).unwrap();
        genuine.add_page(&hot, &chain.page(1)).unwrap();
        // The same block, regrouped: the deposit's outputs moved, in order,
        // to the front of the withdrawal; its nullifiers stay, plus a copy
        // of the withdrawal's; the withdrawal under another txid, fee 0.
        let mut page = chain.page(1);
        let block = page.blocks.last_mut().unwrap();
        assert_eq!(block.transactions.len(), 3);
        let moved = std::mem::take(&mut block.transactions[1].outputs);
        let copied = block.transactions[2].nullifiers[0];
        block.transactions[1].nullifiers.push(copied);
        let w = &mut block.transactions[2];
        w.outputs.splice(0..0, moved);
        w.txid = [0xee; 32];
        w.fee = 0;
        let mut fooled = LightWallet::new(NET, 1).unwrap();
        let read = fooled.add_page(&hot, &page);
        let under_checkpoint = fooled.confirm_checkpoint(h, &real);
        let deposits = |w: &LightWallet| {
            w.notes().iter().filter(|n| !n.change && !n.coinbase && n.tag == Some(77)).count()
        };
        let sent = |w: &LightWallet| w.history().iter().filter(|m| m.height == h && m.spent > 0).count();
        eprintln!(
            "AUDIT regrouped page: read={:?} checkpoint={:?}; deposits tagged 77: genuine {} / regrouped {}; balance {} / {}; sent entries in block {h}: {} / {}; status of the real withdrawal {} / {}, of txid ee.. {} / {}",
            read.as_ref().map(|_| ()),
            under_checkpoint,
            deposits(&genuine), deposits(&fooled),
            genuine.balance().spendable_atoms, fooled.balance().spendable_atoms,
            sent(&genuine), sent(&fooled),
            audit_rpc_status(&genuine, withdrawal.txid()), audit_rpc_status(&fooled, withdrawal.txid()),
            audit_rpc_status(&genuine, [0xee; 32]), audit_rpc_status(&fooled, [0xee; 32]),
        );
        assert!(matches!(read, Err(Error::Shape)), "regrouped page refused: {read:?}");
        assert_eq!(under_checkpoint.unwrap(), false);
        assert_eq!(deposits(&genuine), 1);
        assert_eq!(deposits(&fooled), 0);
        assert!(fooled.height() < h);
    }

    #[test]
    fn multi_tx_send_splits_large_amounts_and_matches_max_sendable_all() {
        let alice = Account::from_seed(&[107; 32], NET, 0).unwrap();
        let bob = Account::from_seed(&[108; 32], NET, 0).unwrap();
        let mut chain = Chain::new();
        // Block 1 is the premine (goes to bob so alice gets 19 exact 12 ZKA coinbases).
        chain.mine(&bob, vec![], 0);
        for _ in 0..19 {
            chain.mine(&alice, vec![], 0);
        }
        for _ in 0..maturity(NET) {
            chain.mine(&bob, vec![], 0);
        }
        let mut wallet = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut wallet, &alice);
        let balance = wallet.balance();
        assert_eq!(balance.spendable_notes, 19);
        assert_eq!(balance.max_sendable_atoms, 8 * 12 * ATOMS - conventional_fee(8, 2));
        // 19 notes -> chunks of 8 (fee 800), 8 (fee 800), 3 (padded to 4, fee 400).
        let expected_all_fee = conventional_fee(8, 2) * 2 + conventional_fee(3, 2);
        let expected_all = 19 * 12 * ATOMS - expected_all_fee;
        assert_eq!(balance.max_sendable_all_txs, 3);
        assert_eq!(balance.max_sendable_all_fee_atoms, expected_all_fee);
        assert_eq!(balance.max_sendable_all_atoms, expected_all);

        // Single-tx amount stays a single plan.
        let single_quote = wallet.quote_multi(50 * ATOMS).unwrap();
        assert_eq!(single_quote.transactions, 1);
        assert_eq!(
            wallet.plan_multi_for(std::slice::from_ref(&alice), bob.address(), 50 * ATOMS, b"").unwrap().len(),
            1
        );

        // 200 ZKA spans 3 disjoint transactions with exact total sent.
        let target = 200 * ATOMS;
        let q = wallet.quote_multi(target).unwrap();
        assert_eq!(q.transactions, 3);
        assert_eq!(q.tx_fees_atoms, vec![800, 800, 200]);
        assert_eq!(q.fee_atoms, 1_800);
        let plans = wallet
            .plan_multi_for(std::slice::from_ref(&alice), bob.address(), target, b"split")
            .unwrap();
        assert_eq!(plans.len(), 3);
        let total_sent: u64 = plans.iter().map(|p| p.payments[0].value).sum();
        assert_eq!(total_sent, target);
        // Reserve all 3 concurrently: disjoint nullifiers, no collisions.
        let mut seen = std::collections::BTreeSet::new();
        for plan in plans {
            let tx = plan.prove(&alice).unwrap();
            for nf in &tx.statement.nullifiers {
                assert!(seen.insert(*nf), "duplicate nullifier across split plans");
            }
            wallet.reserve(&tx).unwrap();
        }
        assert_eq!(wallet.pendings().len(), 3);

        // Fresh wallet copy sending exact max_sendable_all_atoms succeeds with zero change.
        let mut full = LightWallet::new(NET, 1).unwrap();
        chain.sync(&mut full, &alice);
        let max_q = full.quote_multi(balance.max_sendable_all_atoms).unwrap();
        assert_eq!(max_q.transactions, balance.max_sendable_all_txs);
        assert_eq!(max_q.fee_atoms, balance.max_sendable_all_fee_atoms);
        assert_eq!(max_q.change_atoms, 0);
        assert!(full.quote_multi(balance.max_sendable_all_atoms + 1).is_err());

        // A tiny trailing note that bumps the fee shape from 2->4 must not lower net sendable.
        assert_eq!(
            max_sendable_across_chunks(&[12 * ATOMS, 12 * ATOMS, 150]),
            (24 * ATOMS - 200, 1, 200)
        );
        assert_eq!(max_sendable_across_chunks(&[150]), (0, 0, 0));
    }
}
