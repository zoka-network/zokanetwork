//! What a view key needs of the chain, and the balance it finds there.
//!
//! A node serves every output (commitment and envelope) without the proofs, in
//! pages of blocks; whoever holds a [`ViewKey`] opens them where the key is, so
//! the node never learns whose wallet is being read. Every output of a
//! transfer is also sealed with its sender's outgoing key, so the key also
//! recognises the wallet's own transfers: what they spent is their outputs
//! plus their fee, and the balance is exact without the spending key.
//!
//! That outgoing envelope is the spender's to seal: a wallet that does not
//! seal it spends unseen by the key. On a network with keyed nullifiers (the
//! mainnet) the key carries the nullifier key instead, and a [`Viewer`] reads
//! the pages with nullifiers ([`ScanPage2`]): it knows each note it received
//! by its nullifier and sees it go, whatever the envelopes say.
use crate::{
    crypto::Digest,
    ledger::maturity,
    transaction::Transaction,
    wallet::{Envelope, IncomingViewKey, ViewKey, MEMO_BYTES},
    Error,
};
use serde::{Deserialize, Serialize};

/// The most blocks one page carries.
pub const MAX_SCAN_BLOCKS: u32 = 100;
/// The most bytes a scanner accepts for one page.
pub const MAX_SCAN_PAGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanOutput {
    pub commitment: Digest,
    pub envelope: Envelope,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanTransaction {
    pub txid: [u8; 32],
    pub coinbase: bool,
    pub inputs: u32,
    pub fee: u64,
    pub outputs: Vec<ScanOutput>,
}
impl ScanTransaction {
    pub fn of(tx: &Transaction) -> Self {
        Self {
            txid: tx.txid(),
            coinbase: tx.statement.nullifiers.is_empty(),
            inputs: tx.statement.nullifiers.len() as u32,
            fee: tx.statement.fee,
            outputs: tx
                .statement
                .commitments
                .iter()
                .zip(&tx.envelopes)
                .map(|(commitment, envelope)| ScanOutput {
                    commitment: *commitment,
                    envelope: envelope.clone(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanBlock {
    pub height: u32,
    pub hash: String,
    pub timestamp: u64,
    pub transactions: Vec<ScanTransaction>,
}

/// Consecutive canonical blocks from `from`, and the tip when they were read.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanPage {
    pub network: u8,
    pub tip: u32,
    pub from: u32,
    pub blocks: Vec<ScanBlock>,
}
impl ScanPage {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        postcard::to_allocvec(self).map_err(|_| Error::Encoding)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_SCAN_PAGE_BYTES {
            return Err(Error::Encoding);
        }
        let (page, rest): (Self, _) =
            postcard::take_from_bytes(bytes).map_err(|_| Error::Encoding)?;
        if !rest.is_empty() || page.blocks.len() > MAX_SCAN_BLOCKS as usize {
            return Err(Error::Encoding);
        }
        Ok(page)
    }
}

/// A transaction as a wallet that spends needs it: also the nullifiers it
/// publishes, which tell the wallet that a note of its own is gone (spent
/// here or by another copy of the wallet).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanTransaction2 {
    pub txid: [u8; 32],
    pub nullifiers: Vec<Digest>,
    pub fee: u64,
    pub outputs: Vec<ScanOutput>,
}
impl ScanTransaction2 {
    pub fn of(tx: &Transaction) -> Self {
        let ScanTransaction {
            txid, fee, outputs, ..
        } = ScanTransaction::of(tx);
        Self {
            txid,
            nullifiers: tx.statement.nullifiers.clone(),
            fee,
            outputs,
        }
    }
    pub fn coinbase(&self) -> bool {
        self.nullifiers.is_empty()
    }
    /// What a view key reads of it.
    pub fn view(&self) -> ScanTransaction {
        ScanTransaction {
            txid: self.txid,
            coinbase: self.coinbase(),
            inputs: self.nullifiers.len() as u32,
            fee: self.fee,
            outputs: self.outputs.clone(),
        }
    }
}

/// A block's coinbase first, then its transfers, in block order: the order
/// in which the ledger adds their notes to the tree.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanBlock2 {
    pub height: u32,
    pub hash: String,
    /// What a wallet checks the block against the last one it read with, to
    /// notice that the chain moved to another branch.
    pub prev_hash: String,
    /// The rest of the header: with these a wallet recomputes the block's
    /// hash ([`crate::commitment::block_hash`]) and checks the state it
    /// rebuilt against `state_root` ([`crate::commitment::state_root`]).
    pub merkle_root: String,
    pub state_root: String,
    pub nonce: u64,
    pub timestamp: u64,
    pub transactions: Vec<ScanTransaction2>,
}
impl ScanBlock2 {
    pub fn view(&self) -> ScanBlock {
        ScanBlock {
            height: self.height,
            hash: self.hash.clone(),
            timestamp: self.timestamp,
            transactions: self
                .transactions
                .iter()
                .map(ScanTransaction2::view)
                .collect(),
        }
    }
}

/// The page a node serves at `/scan2`: a [`ScanPage`] with each block's
/// header and each transaction's nullifiers. Enough for a light wallet
/// ([`crate::light::LightWallet`]) to rebuild the note tree, check it against
/// every header and spend, and still nothing that says whose wallet asks.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanPage2 {
    pub network: u8,
    pub tip: u32,
    pub from: u32,
    pub blocks: Vec<ScanBlock2>,
}
impl ScanPage2 {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        postcard::to_allocvec(self).map_err(|_| Error::Encoding)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_SCAN_PAGE_BYTES {
            return Err(Error::Encoding);
        }
        let (page, rest): (Self, _) =
            postcard::take_from_bytes(bytes).map_err(|_| Error::Encoding)?;
        if !rest.is_empty() || page.blocks.len() > MAX_SCAN_BLOCKS as usize {
            return Err(Error::Encoding);
        }
        Ok(page)
    }
    pub fn view(&self) -> ScanPage {
        ScanPage {
            network: self.network,
            tip: self.tip,
            from: self.from,
            blocks: self.blocks.iter().map(ScanBlock2::view).collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Received {
    pub height: u32,
    #[serde(with = "hex32")]
    pub txid: [u8; 32],
    pub coinbase: bool,
    pub value: u64,
    pub memo: String,
}

/// One of the wallet's own transfers: the notes it consumed were worth
/// `spent`, everything it created (`paid` to others, `change` back) plus `fee`.
#[derive(Clone, Debug, Serialize)]
pub struct Sent {
    pub height: u32,
    #[serde(with = "hex32")]
    pub txid: [u8; 32],
    pub spent: u64,
    pub paid: u64,
    pub change: u64,
    pub fee: u64,
    /// Whether the spender sealed its outgoing envelope for this key. A key
    /// with the nullifier key sees the transfer either way, by its
    /// nullifiers; without one, only declared transfers are seen at all.
    pub declared: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Balance {
    pub height: u32,
    pub balance_atoms: u64,
    pub spendable_atoms: u64,
    pub immature_atoms: u64,
    pub received_atoms: u64,
    pub sent_atoms: u64,
    pub received: Vec<Received>,
    pub sent: Vec<Sent>,
}

/// A wallet's history as one view key reads it, block after block.
pub struct Viewer {
    key: ViewKey,
    next: u32,
    received: Vec<Received>,
    sent: Vec<Sent>,
    /// With the nullifier key: the nullifier of each note received and not
    /// yet seen spent, and its value.
    unspent: std::collections::HashMap<Digest, u64>,
}
impl Viewer {
    pub fn new(key: ViewKey) -> Self {
        Self {
            key,
            next: 1,
            received: Vec::new(),
            sent: Vec::new(),
            unspent: std::collections::HashMap::new(),
        }
    }
    /// Whether it sees every spend (its key has the nullifier key): then it
    /// reads [`ScanPage2`] with [`Viewer::add_page2`], never [`ScanPage`].
    pub fn sees_spends(&self) -> bool {
        self.key.nullifier_key().is_some()
    }
    pub fn key(&self) -> &ViewKey {
        &self.key
    }
    /// The next height it expects.
    pub fn next(&self) -> u32 {
        self.next
    }
    /// Read a page; it has to start where the previous one ended.
    pub fn add_page(&mut self, page: &ScanPage) -> Result<(), Error> {
        if page.network != self.key.network || page.from != self.next {
            return Err(Error::Network);
        }
        for block in &page.blocks {
            self.add(block)?;
        }
        Ok(())
    }
    /// Read a page with nullifiers; it has to start where the previous one
    /// ended. The only pages a key with the nullifier key reads.
    pub fn add_page2(&mut self, page: &ScanPage2) -> Result<(), Error> {
        if page.network != self.key.network || page.from != self.next {
            return Err(Error::Network);
        }
        for block in &page.blocks {
            self.add2(block)?;
        }
        Ok(())
    }
    /// A block without nullifiers: only for a key without the nullifier key,
    /// which could not use them. A key with it would miss what the spender
    /// did not declare, so it refuses.
    pub fn add(&mut self, block: &ScanBlock) -> Result<(), Error> {
        if self.sees_spends() {
            return Err(Error::Shape);
        }
        self.add_declared(block)
    }
    /// A block with its nullifiers.
    pub fn add2(&mut self, block: &ScanBlock2) -> Result<(), Error> {
        let Some(nk) = self.key.nullifier_key().copied() else {
            return self.add_declared(&block.view());
        };
        if block.height != self.next {
            return Err(Error::Shape);
        }
        let network = self.key.network;
        for tx in &block.transactions {
            // What of the wallet this transfer consumed, found by nullifier.
            let spent = tx
                .nullifiers
                .iter()
                .filter_map(|nf| self.unspent.remove(nf))
                .fold(0u64, u64::saturating_add);
            let mut change = 0u64;
            let mut declared = false;
            for output in &tx.outputs {
                if let Ok((note, memo)) = self.key.receive(output.commitment, &output.envelope) {
                    self.unspent
                        .insert(note.keyed_nullifier(&nk, network)?, note.value);
                    if spent > 0 {
                        change = change.saturating_add(note.value);
                    }
                    self.received.push(Received {
                        height: block.height,
                        txid: tx.txid,
                        coinbase: tx.coinbase(),
                        value: note.value,
                        memo: memo_text(&memo),
                    });
                }
                if !tx.coinbase() && self.key.recover_sent(output.commitment, &output.envelope).is_ok() {
                    declared = true;
                }
            }
            if spent > 0 {
                self.sent.push(Sent {
                    height: block.height,
                    txid: tx.txid,
                    spent,
                    paid: spent.saturating_sub(change).saturating_sub(tx.fee),
                    change,
                    fee: tx.fee,
                    declared,
                });
            }
        }
        self.next = block.height.checked_add(1).ok_or(Error::Shape)?;
        Ok(())
    }
    /// What a key without the nullifier key sees: the transfers whose
    /// outgoing envelope the wallet sealed for itself.
    fn add_declared(&mut self, block: &ScanBlock) -> Result<(), Error> {
        if block.height != self.next {
            return Err(Error::Shape);
        }
        for tx in &block.transactions {
            let mut change = 0u64;
            let mut paid = 0u64;
            let mut ours = false;
            for output in &tx.outputs {
                let received = self.key.receive(output.commitment, &output.envelope).ok();
                if let Some((note, memo)) = &received {
                    self.received.push(Received {
                        height: block.height,
                        txid: tx.txid,
                        coinbase: tx.coinbase,
                        value: note.value,
                        memo: memo_text(memo),
                    });
                }
                if tx.coinbase {
                    continue;
                }
                if let Ok((note, _)) = self.key.recover_sent(output.commitment, &output.envelope) {
                    ours = true;
                    let total = if received.is_some() {
                        &mut change
                    } else {
                        &mut paid
                    };
                    *total = total.saturating_add(note.value);
                }
            }
            if ours {
                self.sent.push(Sent {
                    height: block.height,
                    txid: tx.txid,
                    spent: paid.saturating_add(change).saturating_add(tx.fee),
                    paid,
                    change,
                    fee: tx.fee,
                    declared: true,
                });
            }
        }
        self.next = block.height.checked_add(1).ok_or(Error::Shape)?;
        Ok(())
    }
    /// The balance at the last block read; `tip` is that block's height.
    pub fn balance(&self) -> Balance {
        let tip = self.next.saturating_sub(1);
        let wait = maturity(self.key.network);
        let received = self
            .received
            .iter()
            .fold(0u64, |sum, r| sum.saturating_add(r.value));
        let sent = self
            .sent
            .iter()
            .fold(0u64, |sum, s| sum.saturating_add(s.spent));
        // Block 1 enters the note tree at once; later coinbases `wait` blocks
        // after their own.
        let immature = self
            .received
            .iter()
            .filter(|r| r.coinbase && r.height > 1 && r.height.saturating_add(wait) > tip)
            .fold(0u64, |sum, r| sum.saturating_add(r.value));
        let balance = received.saturating_sub(sent);
        Balance {
            height: tip,
            balance_atoms: balance,
            spendable_atoms: balance.saturating_sub(immature),
            immature_atoms: immature,
            received_atoms: received,
            sent_atoms: sent,
            received: self.received.clone(),
            sent: self.sent.clone(),
        }
    }
}

/// A note that arrived, as an incoming view key reads it.
#[derive(Clone, Debug, Serialize)]
pub struct Incoming {
    pub height: u32,
    #[serde(with = "hex32")]
    pub txid: [u8; 32],
    pub coinbase: bool,
    pub value: u64,
    pub memo: String,
    /// The wallet's own change coming back, as its wallet marked it: not
    /// money collected.
    pub change: bool,
    /// The note's commitment: what tells two notes of one transaction apart,
    /// and the deposit's id for an exchange (as its spending wallet gives it).
    #[serde(skip)]
    pub commitment: Digest,
}

/// What an incoming view key can say at the last block read. No balance:
/// the key does not see what the wallet spent.
#[derive(Clone, Debug, Serialize)]
pub struct Receipts {
    pub height: u32,
    /// Everything that arrived but the wallet's own change.
    pub received_atoms: u64,
    /// Of that, block rewards that are not mature yet.
    pub immature_atoms: u64,
    /// The change that came back to the wallet.
    pub change_atoms: u64,
    pub received: Vec<Incoming>,
}

/// What a wallet collected, as its incoming view key reads it block after
/// block. The pages are the ones a [`Viewer`] reads.
pub struct IncomingViewer {
    key: IncomingViewKey,
    next: u32,
    received: Vec<Incoming>,
}
impl IncomingViewer {
    pub fn new(key: IncomingViewKey) -> Self {
        Self {
            key,
            next: 1,
            received: Vec::new(),
        }
    }
    pub fn key(&self) -> &IncomingViewKey {
        &self.key
    }
    /// The next height it expects.
    pub fn next(&self) -> u32 {
        self.next
    }
    /// Read a page; it has to start where the previous one ended.
    pub fn add_page(&mut self, page: &ScanPage) -> Result<(), Error> {
        if page.network != self.key.network || page.from != self.next {
            return Err(Error::Network);
        }
        for block in &page.blocks {
            self.add(block)?;
        }
        Ok(())
    }
    pub fn add(&mut self, block: &ScanBlock) -> Result<(), Error> {
        if block.height != self.next {
            return Err(Error::Shape);
        }
        for tx in &block.transactions {
            for output in &tx.outputs {
                let Ok((note, memo)) = self.key.receive(output.commitment, &output.envelope) else {
                    continue;
                };
                self.received.push(Incoming {
                    height: block.height,
                    txid: tx.txid,
                    coinbase: tx.coinbase,
                    value: note.value,
                    memo: memo_text(&memo),
                    // A reward has no sender: nothing in it is change.
                    change: !tx.coinbase && self.key.is_change(&note, &memo),
                    commitment: output.commitment,
                });
            }
        }
        self.next = block.height.checked_add(1).ok_or(Error::Shape)?;
        Ok(())
    }
    /// Forget what came after block `height`, to read it again: a node that
    /// moved to another branch serves other blocks there.
    pub fn rewind(&mut self, height: u32) {
        if height < self.next.saturating_sub(1) {
            self.received.retain(|r| r.height <= height);
            self.next = height.saturating_add(1);
        }
    }
    pub fn receipts(&self) -> Receipts {
        let tip = self.next.saturating_sub(1);
        let wait = maturity(self.key.network);
        let total = |keep: &dyn Fn(&Incoming) -> bool| {
            self.received
                .iter()
                .filter(|r| keep(r))
                .fold(0u64, |sum, r| sum.saturating_add(r.value))
        };
        Receipts {
            height: tip,
            received_atoms: total(&|r| !r.change),
            // As in [`Viewer::balance`]: block 1 counts at once.
            immature_atoms: total(&|r| {
                r.coinbase && r.height > 1 && r.height.saturating_add(wait) > tip
            }),
            change_atoms: total(&|r| r.change),
            received: self.received.clone(),
        }
    }
}

/// The memo up to its first zero byte, as text (lossy: it is whatever the
/// sender typed).
pub(crate) fn memo_text(memo: &[u8; MEMO_BYTES]) -> String {
    let end = memo.iter().position(|&b| b == 0).unwrap_or(MEMO_BYTES);
    String::from_utf8_lossy(&memo[..end]).into_owned()
}

mod hex32 {
    pub fn serialize<S: serde::Serializer>(bytes: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let text: String = bytes
            .iter()
            .flat_map(|b| {
                [
                    DIGITS[(b >> 4) as usize] as char,
                    DIGITS[(b & 15) as usize] as char,
                ]
            })
            .collect();
        s.serialize_str(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        crypto::WORDS,
        wallet::{encrypt_note, Account},
    };

    fn output(to: &Account, value: u64, from: Option<&Account>, memo: &[u8]) -> ScanOutput {
        let mut text = [0; MEMO_BYTES];
        text[..memo.len()].copy_from_slice(memo);
        let (note, envelope) = encrypt_note(
            &to.address(),
            value,
            &text,
            from,
            Digest([value as u32 % 9; WORDS]),
        )
        .unwrap();
        ScanOutput {
            commitment: note.commitment(to.network).unwrap(),
            envelope,
        }
    }

    fn block(height: u32, transactions: Vec<ScanTransaction>) -> ScanBlock {
        ScanBlock {
            height,
            hash: format!("{height:064x}"),
            timestamp: 1_000 + u64::from(height) * 120,
            transactions,
        }
    }

    fn tx(id: u8, coinbase: bool, fee: u64, outputs: Vec<ScanOutput>) -> ScanTransaction {
        ScanTransaction {
            txid: [id; 32],
            coinbase,
            inputs: u32::from(!coinbase),
            fee,
            outputs,
        }
    }

    #[test]
    fn a_view_key_finds_the_exact_balance() {
        let alice = Account::from_seed(&[1; 32], 2, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 2, 0).unwrap();
        let carol = Account::from_seed(&[3; 32], 2, 0).unwrap();
        let blocks = vec![
            // Alice mines 12, bob mines 12.
            block(1, vec![tx(1, true, 0, vec![output(&alice, 12, None, b"")])]),
            block(2, vec![tx(2, true, 0, vec![output(&bob, 12, None, b"")])]),
            // Bob pays alice 5 (fee 1, change 6).
            block(
                3,
                vec![
                    tx(3, true, 0, vec![output(&carol, 12, None, b"")]),
                    tx(
                        4,
                        false,
                        1,
                        vec![
                            output(&alice, 5, Some(&bob), b"thanks"),
                            output(&bob, 6, Some(&bob), b""),
                        ],
                    ),
                ],
            ),
            // Alice pays carol 7 out of her 17 (fee 1, change 9).
            block(
                4,
                vec![tx(
                    5,
                    false,
                    1,
                    vec![
                        output(&carol, 7, Some(&alice), b""),
                        output(&alice, 9, Some(&alice), b""),
                    ],
                )],
            ),
        ];
        let page = ScanPage {
            network: 2,
            tip: 4,
            from: 1,
            blocks,
        };
        let page = ScanPage::decode(&page.encode().unwrap()).unwrap();

        let mut viewer = Viewer::new(alice.view_key().unwrap());
        viewer.add_page(&page).unwrap();
        let seen = viewer.balance();
        assert_eq!(seen.received_atoms, 12 + 5 + 9);
        assert_eq!(seen.sent_atoms, 17);
        assert_eq!(seen.balance_atoms, 9);
        assert_eq!(seen.sent.len(), 1);
        assert_eq!(
            (seen.sent[0].paid, seen.sent[0].change, seen.sent[0].fee),
            (7, 9, 1)
        );
        assert_eq!(seen.received[1].memo, "thanks");
        // Block 1 counts at once.
        assert_eq!(seen.immature_atoms, 0);

        let mut viewer = Viewer::new(bob.view_key().unwrap());
        viewer.add_page(&page).unwrap();
        let seen = viewer.balance();
        assert_eq!(seen.balance_atoms, 6);
        // Its coinbase of block 2 waits until block 62.
        assert_eq!(seen.immature_atoms, 12);
        assert_eq!(seen.spendable_atoms, 0);

        // Carol never sent: what she got is what she has.
        let mut viewer = Viewer::new(carol.view_key().unwrap());
        viewer.add_page(&page).unwrap();
        assert_eq!(viewer.balance().balance_atoms, 19);
        assert!(viewer.balance().sent.is_empty());

        // A page that does not follow, or of another network, is refused.
        let mut viewer = Viewer::new(alice.view_key().unwrap());
        let mut gap = page.clone();
        gap.from = 2;
        assert!(viewer.add_page(&gap).is_err());
        let mut other = page.clone();
        other.network = 3;
        assert!(viewer.add_page(&other).is_err());
        assert!(ScanPage::decode(&[page.encode().unwrap(), vec![0]].concat()).is_err());
    }

    /// The mainnet's view key carries the nullifier key: it sees a spend of
    /// its wallet that the spender did not declare (no outgoing envelope for
    /// the key), by the nullifier on the chain. What T1 of the final review
    /// asked for (`docs/T1-GASTOS-A-LA-VISTA.md`).
    #[test]
    fn a_mainnet_view_key_sees_spends_nobody_declared() {
        let treasury = Account::from_seed(&[21; 32], 1, 0).unwrap();
        let bob = Account::from_seed(&[22; 32], 1, 0).unwrap();
        let note_of = |to: &Account, value: u64, from: Option<&Account>, rho: u32| {
            let (note, envelope) =
                encrypt_note(&to.address(), value, &[0; MEMO_BYTES], from, Digest([rho; WORDS])).unwrap();
            let output = ScanOutput {
                commitment: note.commitment(1).unwrap(),
                envelope,
            };
            (note, output)
        };
        let block2 = |height: u32, transactions: Vec<ScanTransaction2>| ScanBlock2 {
            height,
            hash: format!("{height:064x}"),
            prev_hash: format!("{:064x}", height - 1),
            merkle_root: String::new(),
            state_root: String::new(),
            nonce: 0,
            timestamp: 1_000 + u64::from(height) * 120,
            transactions,
        };
        let (premine, premine_out) = note_of(&treasury, 1_000, None, 1);
        // Block 2: the treasury pays bob 600 with no outgoing envelope for
        // itself, and its change of 399 comes back without one either.
        let (change, change_out) = note_of(&treasury, 399, None, 2);
        let (_, to_bob) = note_of(&bob, 600, None, 3);
        let undeclared = ScanTransaction2 {
            txid: [2; 32],
            nullifiers: vec![
                premine.nullifier(&treasury.spend, 1).unwrap(),
                Digest([77; WORDS]),
            ],
            fee: 1,
            outputs: vec![to_bob, change_out],
        };
        // Block 3: then it spends the change, declared this time, 300 to bob.
        let (_, declared_bob) = note_of(&bob, 300, Some(&treasury), 4);
        let (_, declared_change) = note_of(&treasury, 98, Some(&treasury), 5);
        let declared = ScanTransaction2 {
            txid: [3; 32],
            nullifiers: vec![change.nullifier(&treasury.spend, 1).unwrap(), Digest([78; WORDS])],
            fee: 1,
            outputs: vec![declared_bob, declared_change],
        };
        // Someone else's transfer: nullifiers that are not the treasury's.
        let (_, elsewhere) = note_of(&bob, 5, None, 6);
        let other = ScanTransaction2 {
            txid: [4; 32],
            nullifiers: vec![Digest([79; WORDS]), Digest([80; WORDS])],
            fee: 1,
            outputs: vec![elsewhere],
        };
        let page = ScanPage2 {
            network: 1,
            tip: 3,
            from: 1,
            blocks: vec![
                block2(
                    1,
                    vec![ScanTransaction2 {
                        txid: [1; 32],
                        nullifiers: vec![],
                        fee: 0,
                        outputs: vec![premine_out],
                    }],
                ),
                block2(2, vec![undeclared, other]),
                block2(3, vec![declared]),
            ],
        };
        let page = ScanPage2::decode(&page.encode().unwrap()).unwrap();

        let key = treasury.view_key().unwrap();
        assert!(key.nullifier_key().is_some());
        let mut viewer = Viewer::new(key);
        assert!(viewer.sees_spends());
        // Pages without nullifiers would hide the undeclared spend: refused.
        assert!(viewer.add_page(&page.view()).is_err());
        viewer.add_page2(&page).unwrap();
        let seen = viewer.balance();
        assert_eq!(seen.received_atoms, 1_000 + 399 + 98);
        assert_eq!(seen.sent_atoms, 1_000 + 399);
        assert_eq!(seen.balance_atoms, 98);
        assert_eq!(seen.sent.len(), 2);
        let first = &seen.sent[0];
        assert_eq!((first.spent, first.paid, first.change, first.fee), (1_000, 600, 399, 1));
        assert!(!first.declared, "nobody declared the first spend");
        let second = &seen.sent[1];
        assert_eq!((second.spent, second.paid, second.change, second.fee), (399, 300, 98, 1));
        assert!(second.declared);

        // The key survives its text, nullifier key included.
        let text = treasury.view_key().unwrap().encode();
        assert!(text.starts_with("zqview2"));
        let decoded = ViewKey::decode(&text, 1).unwrap();
        assert_eq!(decoded.nullifier_key(), treasury.view_key().unwrap().nullifier_key());
        assert_eq!(decoded.encode(), text);
    }

    /// AUDIT triage #5: nothing in a full view key ties its `nk` to its
    /// owner (both are hashes of the spending key, neither can be checked
    /// from the other). A key published with another `nk` decodes, names the
    /// same address, says it sees every spend, and sees none of them.
    #[test]
    fn audit_5_a_view_key_with_another_nk_hides_the_spends() {
        let treasury = Account::from_seed(&[21; 32], 1, 0).unwrap();
        let bob = Account::from_seed(&[22; 32], 1, 0).unwrap();
        let note_of = |to: &Account, value: u64, from: Option<&Account>, rho: u32| {
            let (note, envelope) =
                encrypt_note(&to.address(), value, &[0; MEMO_BYTES], from, Digest([rho; WORDS])).unwrap();
            let output = ScanOutput {
                commitment: note.commitment(1).unwrap(),
                envelope,
            };
            (note, output)
        };
        let block2 = |height: u32, transactions: Vec<ScanTransaction2>| ScanBlock2 {
            height,
            hash: format!("{height:064x}"),
            prev_hash: format!("{:064x}", height - 1),
            merkle_root: String::new(),
            state_root: String::new(),
            nonce: 0,
            timestamp: 1_000 + u64::from(height) * 120,
            transactions,
        };
        let (premine, premine_out) = note_of(&treasury, 1_000, None, 1);
        let (change, change_out) = note_of(&treasury, 399, None, 2);
        let (_, to_bob) = note_of(&bob, 600, None, 3);
        let undeclared = ScanTransaction2 {
            txid: [2; 32],
            nullifiers: vec![premine.nullifier(&treasury.spend, 1).unwrap(), Digest([77; WORDS])],
            fee: 1,
            outputs: vec![to_bob, change_out],
        };
        let (_, declared_bob) = note_of(&bob, 300, Some(&treasury), 4);
        let (_, declared_change) = note_of(&treasury, 98, Some(&treasury), 5);
        let declared = ScanTransaction2 {
            txid: [3; 32],
            nullifiers: vec![change.nullifier(&treasury.spend, 1).unwrap(), Digest([78; WORDS])],
            fee: 1,
            outputs: vec![declared_bob, declared_change],
        };
        let page = ScanPage2 {
            network: 1,
            tip: 3,
            from: 1,
            blocks: vec![
                block2(1, vec![ScanTransaction2 { txid: [1; 32], nullifiers: vec![], fee: 0, outputs: vec![premine_out] }]),
                block2(2, vec![undeclared]),
                block2(3, vec![declared]),
            ],
        };

        // The published text with bob's nk in place of the treasury's, and
        // its four check bytes made again (they are not a signature).
        let prefix = crate::wallet::view_key_prefix(1);
        let real = treasury.view_key().unwrap().encode();
        let mut raw = bs58::decode(real.strip_prefix(prefix).unwrap()).into_vec().unwrap();
        let other_nk = bob.view_key().unwrap().encode();
        let other = bs58::decode(other_nk.strip_prefix(prefix).unwrap()).into_vec().unwrap();
        raw[130..194].copy_from_slice(&other[130..194]);
        let check = crate::wallet::digest(b"ZokaPQViewKeyC2_", &[prefix.as_bytes(), &raw[..194]]);
        raw[194..].copy_from_slice(&check[..4]);
        let doctored = format!("{prefix}{}", bs58::encode(&raw).into_string());
        let key = ViewKey::decode(&doctored, 1).expect("it decodes");
        assert_eq!(key.address().encode().unwrap(), treasury.address().encode().unwrap());

        let mut honest = Viewer::new(treasury.view_key().unwrap());
        honest.add_page2(&page).unwrap();
        let mut fooled = Viewer::new(key);
        let says = fooled.sees_spends();
        let read = fooled.add_page2(&page);
        let (h, f) = (honest.balance(), fooled.balance());
        eprintln!(
            "AUDIT #5: doctored key decodes, same address, sees_every_spend={says}, page read={:?}; honest key balance {} (spends {}), doctored key balance {} (spends {})",
            read.is_ok(), h.balance_atoms, h.sent.len(), f.balance_atoms, f.sent.len()
        );
        assert!(says);
        assert_eq!(h.balance_atoms, 98);
        assert_ne!(f.balance_atoms, h.balance_atoms);
    }

    /// AUDIT triage #23: the incoming view key "does not see what the wallet
    /// spends" (docs/CLAVE-DE-VISTA-ENTRANTE.md), but it lists the marked
    /// change with its height and txid: each spend that leaves change is
    /// dated, and with one note in, the fee (public) gives what was paid and
    /// the balance after it.
    #[test]
    fn audit_23_an_incoming_key_dates_each_spend_by_its_change() {
        let alice = Account::from_seed(&[31; 32], 2, 0).unwrap();
        let bob = Account::from_seed(&[32; 32], 2, 0).unwrap();
        let carol = Account::from_seed(&[33; 32], 2, 0).unwrap();
        let page = ScanPage {
            network: 2,
            tip: 2,
            from: 1,
            blocks: vec![
                block(1, vec![
                    tx(1, true, 0, vec![output(&bob, 12, None, b"")]),
                    tx(9, false, 1, vec![output(&alice, 100, Some(&bob), b"invoice 1")]),
                ]),
                block(2, vec![
                    tx(2, true, 0, vec![output(&bob, 12, None, b"")]),
                    tx(3, false, 1, vec![output(&carol, 30, Some(&alice), b""), change(&alice, 69)]),
                ]),
            ],
        };
        let mut incoming = IncomingViewer::new(alice.incoming_view_key().unwrap());
        incoming.add_page(&page).unwrap();
        let receipts = incoming.receipts();
        let mut full = Viewer::new(alice.view_key().unwrap());
        full.add_page(&page).unwrap();
        let spend = receipts.received.iter().find(|r| r.change).expect("the change is listed");
        let fee = 1; // public in the page
        let paid = receipts.received_atoms - fee - spend.value;
        eprintln!(
            "AUDIT #23: incoming key lists change {} at height {} in tx {:02x}..; inferred paid {paid}, inferred balance {}; full key: paid {}, balance {}",
            spend.value, spend.height, spend.txid[0], spend.value,
            full.balance().sent[0].paid, full.balance().balance_atoms
        );
        assert_eq!((spend.height, spend.txid), (2, [3; 32]));
        assert_eq!(paid, full.balance().sent[0].paid);
        assert_eq!(spend.value, full.balance().balance_atoms);
    }

    /// Bug bounty (26/12/2026, exported view key and extra addresses): a
    /// view key, full or incoming, is one address's, and a payment to the
    /// same seed's address #1 is invisible to address 0's. `show-view-key`
    /// exported address 0's as the whole wallet's; it now takes `--index N`
    /// and says which address the key covers (see
    /// `a_view_key_is_shown_for_each_address` in the wallet CLI).
    #[test]
    fn a_view_key_covers_one_address_only() {
        let seed = [34; 32];
        let main = Account::from_seed(&seed, 2, 0).unwrap();
        let extra = Account::from_seed(&seed, 2, 1).unwrap();
        let bob = Account::from_seed(&[35; 32], 2, 0).unwrap();
        let page = ScanPage {
            network: 2,
            tip: 1,
            from: 1,
            blocks: vec![block(1, vec![
                tx(1, true, 0, vec![output(&bob, 12, None, b"")]),
                tx(2, false, 1, vec![output(&extra, 40, Some(&bob), b"deposit to #1")]),
            ])],
        };
        let seen = |key: IncomingViewKey| {
            let mut viewer = IncomingViewer::new(key);
            viewer.add_page(&page).unwrap();
            viewer.receipts().received_atoms
        };
        let by_main = seen(main.incoming_view_key().unwrap());
        let by_extra = seen(extra.incoming_view_key().unwrap());
        let mut full = Viewer::new(main.view_key().unwrap());
        full.add_page(&page).unwrap();
        let mut full_extra = Viewer::new(extra.view_key().unwrap());
        full_extra.add_page(&page).unwrap();
        assert_eq!((by_main, full.balance().received_atoms), (0, 0));
        assert_eq!((by_extra, full_extra.balance().received_atoms), (40, 40));
    }

    /// The change of `owner`, marked as [`crate::transaction::transfer`]
    /// marks it.
    fn change(owner: &Account, value: u64) -> ScanOutput {
        let rho = Digest([value as u32 % 9; WORDS]);
        let (note, envelope) = encrypt_note(
            &owner.address(),
            value,
            &owner.change_memo(rho),
            Some(owner),
            rho,
        )
        .unwrap();
        ScanOutput {
            commitment: note.commitment(owner.network).unwrap(),
            envelope,
        }
    }

    #[test]
    fn an_incoming_view_key_counts_what_was_collected_and_not_the_change() {
        let alice = Account::from_seed(&[1; 32], 2, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 2, 0).unwrap();
        let blocks = vec![
            block(1, vec![tx(1, true, 0, vec![output(&alice, 12, None, b"")])]),
            block(2, vec![tx(2, true, 0, vec![output(&bob, 12, None, b"")])]),
            // Bob pays alice 5 (fee 1, change 6).
            block(
                3,
                vec![
                    tx(3, true, 0, vec![output(&bob, 12, None, b"")]),
                    tx(
                        4,
                        false,
                        1,
                        vec![output(&alice, 5, Some(&bob), b"thanks"), change(&bob, 6)],
                    ),
                ],
            ),
            // Alice mines, and pays bob 7 out of her 17 (fee 1, change 9).
            block(
                4,
                vec![
                    tx(5, true, 0, vec![output(&alice, 12, None, b"")]),
                    tx(
                        6,
                        false,
                        1,
                        vec![output(&bob, 7, Some(&alice), b"rent"), change(&alice, 9)],
                    ),
                ],
            ),
            // A wallet older than the mark: its change reads as a payment.
            block(
                5,
                vec![
                    tx(7, true, 0, vec![output(&bob, 12, None, b"")]),
                    tx(
                        8,
                        false,
                        1,
                        vec![
                            output(&bob, 4, Some(&alice), b""),
                            output(&alice, 4, Some(&alice), b""),
                        ],
                    ),
                ],
            ),
        ];
        let page = ScanPage {
            network: 2,
            tip: 5,
            from: 1,
            blocks,
        };

        let mut viewer = IncomingViewer::new(alice.incoming_view_key().unwrap());
        viewer.add_page(&page).unwrap();
        assert_eq!(viewer.next(), 6);
        let seen = viewer.receipts();
        assert_eq!(seen.height, 5);
        // Two rewards, bob's 5 and the unmarked 4; the marked 9 apart.
        assert_eq!(seen.received_atoms, 12 + 5 + 12 + 4);
        assert_eq!(seen.change_atoms, 9);
        // Block 4's reward waits; block 1's counted at once.
        assert_eq!(seen.immature_atoms, 12);
        assert_eq!(seen.received.len(), 5);
        let paid = &seen.received[1];
        assert_eq!(
            (paid.height, paid.value, paid.memo.as_str(), paid.change),
            (3, 5, "thanks", false)
        );
        let back = &seen.received[3];
        assert_eq!((back.value, back.memo.as_str(), back.change), (9, "", true));
        // Nothing of what alice paid: neither the 7 nor its memo.
        assert!(seen.received.iter().all(|r| r.memo != "rent"));

        let mut viewer = IncomingViewer::new(bob.incoming_view_key().unwrap());
        viewer.add_page(&page).unwrap();
        let seen = viewer.receipts();
        assert_eq!(seen.received_atoms, 12 + 12 + 7 + 12 + 4);
        assert_eq!(seen.change_atoms, 6);

        // The full view key reads the same pages as before: the mark is an
        // empty memo to it, and its balance is exact.
        let mut full = Viewer::new(alice.view_key().unwrap());
        full.add_page(&page).unwrap();
        let exact = full.balance();
        // In: two rewards and bob's 5. Out: 7 and 4, a fee of 1 each time.
        assert_eq!(exact.balance_atoms, 12 + 5 + 12 - 8 - 5);
        assert_eq!(exact.received[3].memo, "");
        assert_eq!(exact.sent[0].change, 9);

        // A page that does not follow, or of another network, is refused.
        let mut viewer = IncomingViewer::new(alice.incoming_view_key().unwrap());
        let mut gap = page.clone();
        gap.from = 2;
        assert!(viewer.add_page(&gap).is_err());
        let mut other = page.clone();
        other.network = 3;
        assert!(viewer.add_page(&other).is_err());
    }
}
