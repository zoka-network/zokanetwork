use crate::{
    crypto::Digest,
    model::{
        coinbase_rho, commit, transfer_inputs, transfer_rho, Input, MerklePath, Note, SpendKey,
        Statement, Witness, DEPTH, TRANSFER_OUTPUTS, VERSION,
    },
    prove_transfer_as, verify_transfer,
    wallet::{digest, encrypt_note, fresh, random_digest, Account, Address, Envelope, MEMO_BYTES},
    Error, ProofEnvelope,
};
use serde::{Deserialize, Serialize};

pub const MAX_TRANSACTION_BYTES: usize = 16 * 1024 * 1024;

/// What a coinbase output shows instead of a proof: its value (the reward is
/// public anyway) and its hidden owner `H(owner ‖ rcm)`. With the rho of its
/// height, anyone recomputes the commitment; nobody learns the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opening {
    pub hide: Digest,
    pub value: u64,
}

/// A transfer carries a STARK and no openings; a coinbase (no nullifiers)
/// carries one opening per output and an empty proof.
#[derive(Clone, Serialize, Deserialize)]
pub struct Transaction {
    pub statement: Statement,
    pub height: u32,
    pub envelopes: Vec<Envelope>,
    pub openings: Vec<Opening>,
    pub proof: ProofEnvelope,
}
pub struct Payment {
    pub to: Address,
    pub value: u64,
    pub memo: [u8; MEMO_BYTES],
}
impl Payment {
    pub fn new(to: Address, value: u64) -> Self {
        Self {
            to,
            value,
            memo: [0; MEMO_BYTES],
        }
    }
}

impl Transaction {
    pub fn effects_digest(&self) -> Result<[u8; 32], Error> {
        let mut statement = self.statement.clone();
        statement.binding = [0; 32];
        let effects =
            postcard::to_allocvec(&(statement, self.height, &self.envelopes, &self.openings))
                .map_err(|_| Error::Encoding)?;
        Ok(digest(b"ZokaPQTxEffects2", &[&effects]))
    }
    pub fn txid(&self) -> [u8; 32] {
        self.statement.binding
    }
    pub fn auth_digest(&self) -> [u8; 32] {
        digest(b"ZokaPQTxAuth2___", &[&self.txid(), &self.proof.proof])
    }
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let bytes = postcard::to_allocvec(self).map_err(|_| Error::Encoding)?;
        if bytes.len() > MAX_TRANSACTION_BYTES {
            return Err(Error::Encoding);
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_TRANSACTION_BYTES {
            return Err(Error::Encoding);
        }
        let (tx, rest): (Self, &[u8]) =
            postcard::take_from_bytes(bytes).map_err(|_| Error::Encoding)?;
        if !rest.is_empty() || tx.encode()? != bytes {
            return Err(Error::Encoding);
        }
        tx.check_shape()?;
        Ok(tx)
    }
    pub fn check_shape(&self) -> Result<(), Error> {
        self.statement.validate()?;
        if self.envelopes.len() != self.statement.commitments.len() {
            return Err(Error::Shape);
        }
        for envelope in &self.envelopes {
            envelope.validate()?;
        }
        let coinbase = self.statement.nullifiers.is_empty();
        if coinbase {
            if self.openings.len() != self.statement.commitments.len()
                || self.proof.version != VERSION
                || !self.proof.proof.is_empty()
            {
                return Err(Error::Shape);
            }
            for opening in &self.openings {
                let _ = opening.hide.fields()?;
            }
        } else if !self.openings.is_empty() || self.height != 0 {
            // A transfer names no height: it lives as long as its anchor is
            // in the ledger's window, the same for every payer.
            return Err(Error::Shape);
        }
        if self.effects_digest()? != self.txid() {
            return Err(Error::Encoding);
        }
        Ok(())
    }
    pub fn verify(&self, network: u8, height: u32) -> Result<(), Error> {
        self.check_shape()?;
        if self.statement.network != network {
            return Err(Error::Network);
        }
        if self.statement.nullifiers.is_empty() {
            if self.height != height {
                return Err(Error::Ledger("coinbase height"));
            }
            // How many addresses a coinbase pays is a consensus rule of its
            // height: the network upgrade of `ledger::coinbase_outputs_height`.
            if self.statement.commitments.len() > crate::ledger::coinbase_outputs_allowed(network, height) {
                return Err(Error::Ledger("coinbase outputs"));
            }
            return self.verify_coinbase(network, height);
        }
        // Which circuit a block of this height accepts is a consensus rule:
        // the network upgrade of `ledger::proof_v4_height`.
        if !crate::ledger::proof_version_allowed(network, height, self.proof.version) {
            return Err(Error::Ledger("proof version"));
        }
        verify_transfer(&self.statement, &self.proof)
    }

    /// Each commitment is `H(rho of this height and index ‖ value ‖ hide)` and
    /// the values add up to what the coinbase mints. A coinbase that pays
    /// several addresses gives each of them something: a note worth nothing
    /// would only weigh on every wallet that scans it.
    fn verify_coinbase(&self, network: u8, height: u32) -> Result<(), Error> {
        let s = &self.statement;
        if crate::ledger::coinbase_zero_anchor_required(network, height)
            && s.anchor != Digest::ZERO
        {
            return Err(Error::Ledger("coinbase anchor"));
        }
        let shared = s.commitments.len() > 1;
        let mut total = 0u64;
        for (index, (cm, opening)) in s.commitments.iter().zip(&self.openings).enumerate() {
            if shared && opening.value == 0 {
                return Err(Error::Ledger("coinbase output worth nothing"));
            }
            let rho = coinbase_rho(s.network, self.height, index);
            if commit(s.network, rho, opening.value, opening.hide)? != *cm {
                return Err(Error::Ledger("coinbase commitment"));
            }
            total = total
                .checked_add(opening.value)
                .ok_or(Error::Ledger("coinbase overflow"))?;
        }
        if total != s.minted {
            return Err(Error::Ledger("coinbase value"));
        }
        Ok(())
    }
}

/// A note worth nothing that only fills a transfer's shape. A fresh key
/// makes its nullifier new and unlinkable to anything; it has no place in
/// any tree, which the circuit asks of no note worth nothing.
fn padding(network: u8) -> Result<Input, Error> {
    let key = SpendKey::from_seed(&fresh::<32>()?, network, 0)?;
    Ok(Input {
        note: Note {
            owner: key.owner(network),
            rho: random_digest()?,
            rcm: random_digest()?,
            value: 0,
        },
        key,
        path: MerklePath {
            index: 0,
            siblings: [Digest::ZERO; DEPTH],
        },
    })
}

/// A transfer of `inputs` (at least one, at most eight) to the two
/// `payments`, the payment and the change. Fewer inputs than a shape of
/// [`crate::model::TRANSFER_INPUTS`] are padded with notes worth nothing, so
/// the number of notes really spent stays private within its shape. The fee
/// has to be [`crate::ledger::conventional_fee`] of that shape. `version` is
/// the proof's: [`crate::ledger::proof_version_for`] the block it is meant for.
pub fn transfer(
    sender: &Account,
    anchor: Digest,
    inputs: Vec<Input>,
    payments: Vec<Payment>,
    fee: u64,
    version: u32,
) -> Result<Transaction, Error> {
    build_transfer(sender, anchor, inputs, payments, fee, version, true)
}

/// [`transfer`] whose outputs carry no record for the sender's outgoing key,
/// as software that hides a payment from its own view key would build. The
/// chain accepts it like any other. On the mainnet the full view key still
/// sees it, by the nullifiers of the notes it spends
/// (docs/T1-GASTOS-A-LA-VISTA.md); a rehearsal before the genesis uses it to
/// prove that on a real chain.
pub fn transfer_undeclared(
    sender: &Account,
    anchor: Digest,
    inputs: Vec<Input>,
    payments: Vec<Payment>,
    fee: u64,
    version: u32,
) -> Result<Transaction, Error> {
    build_transfer(sender, anchor, inputs, payments, fee, version, false)
}

fn build_transfer(
    sender: &Account,
    anchor: Digest,
    mut inputs: Vec<Input>,
    payments: Vec<Payment>,
    fee: u64,
    version: u32,
    declared: bool,
) -> Result<Transaction, Error> {
    let network = sender.network;
    if inputs.is_empty() || payments.len() != TRANSFER_OUTPUTS {
        return Err(Error::Shape);
    }
    let shape = transfer_inputs(inputs.len()).ok_or(Error::Shape)?;
    while inputs.len() < shape {
        inputs.push(padding(network)?);
    }
    let first = inputs[0].note.nullifier(&inputs[0].key, network)?;
    let mut outputs = vec![];
    let mut envelopes = vec![];
    let own = sender.address();
    for (index, payment) in payments.into_iter().enumerate() {
        if payment.to.network != network {
            return Err(Error::Network);
        }
        let rho = transfer_rho(network, first, index)?;
        // What comes back to the sender without a memo is its change: marked
        // so that its incoming view key does not count it as money collected.
        let memo = if payment.to == own && payment.memo == [0; MEMO_BYTES] {
            sender.change_memo(rho)
        } else {
            payment.memo
        };
        let from = declared.then_some(sender);
        let (note, envelope) = encrypt_note(&payment.to, payment.value, &memo, from, rho)?;
        outputs.push(note);
        envelopes.push(envelope);
    }
    let witness = Witness { inputs, outputs };
    let statement = Statement::from_witness(network, anchor, fee, 0, [0; 32], &witness)?;
    let mut tx = Transaction {
        statement,
        height: 0,
        envelopes,
        openings: vec![],
        proof: ProofEnvelope {
            version: VERSION,
            proof: vec![],
        },
    };
    tx.statement.binding = tx.effects_digest()?;
    tx.proof = prove_transfer_as(&tx.statement, &witness, version)?;
    Ok(tx)
}

/// A block reward to `to`. No proof: see [`Opening`].
pub fn coinbase(to: &Address, value: u64, height: u32) -> Result<Transaction, Error> {
    coinbase_paying(&[Payment::new(to.clone(), value)], height)
}

/// A block reward split among `payments`, in their order: output `index`
/// takes the rho of this height and index. More than one payment needs a
/// block from the network upgrade on (`ledger::coinbase_outputs_allowed`,
/// which `Transaction::verify` checks), and then each one worth something.
pub fn coinbase_paying(payments: &[Payment], height: u32) -> Result<Transaction, Error> {
    let network = payments.first().ok_or(Error::Shape)?.to.network;
    let mut commitments = Vec::with_capacity(payments.len());
    let mut envelopes = Vec::with_capacity(payments.len());
    let mut openings = Vec::with_capacity(payments.len());
    let mut minted = 0u64;
    for (index, payment) in payments.iter().enumerate() {
        if payment.to.network != network {
            return Err(Error::Network);
        }
        let rho = coinbase_rho(network, height, index);
        let (note, envelope) = encrypt_note(&payment.to, payment.value, &payment.memo, None, rho)?;
        commitments.push(note.commitment(network)?);
        envelopes.push(envelope);
        openings.push(Opening {
            hide: note.hide(network)?,
            value: payment.value,
        });
        minted = minted
            .checked_add(payment.value)
            .ok_or(Error::Ledger("coinbase overflow"))?;
    }
    let statement = Statement {
        version: VERSION,
        network,
        anchor: Digest::ZERO,
        nullifiers: vec![],
        commitments,
        fee: 0,
        minted,
        binding: [0; 32],
    };
    statement.validate()?;
    let mut tx = Transaction {
        statement,
        height,
        envelopes,
        openings,
        proof: ProofEnvelope {
            version: VERSION,
            proof: vec![],
        },
    };
    tx.statement.binding = tx.effects_digest()?;
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ledger::PREMINE, model::SpendKey};

    #[test]
    fn a_coinbase_needs_no_proof_and_hides_its_owner_but_not_its_value() {
        let miner = Account::from_seed(&[61; 32], 3, 0).unwrap();
        let cb = coinbase(&miner.address(), PREMINE, 1).unwrap();
        let bytes = cb.encode().unwrap();
        assert!(bytes.len() < 4096, "{} bytes", bytes.len());
        assert!(cb.proof.proof.is_empty());
        let cb = Transaction::decode(&bytes).unwrap();
        cb.verify(3, 1).unwrap();
        let (note, _) = miner
            .receive(cb.statement.commitments[0], &cb.envelopes[0])
            .unwrap();
        assert_eq!(note.value, PREMINE);
        assert_eq!(note.rho, coinbase_rho(3, 1, 0));
        // What is public is the value and H(owner ‖ rcm), not the owner.
        assert_eq!(cb.openings[0].value, PREMINE);
        assert_ne!(cb.openings[0].hide, miner.address().owner);
        assert!(cb.verify(3, 2).is_err(), "another height, another rho");
        assert!(cb.verify(2, 1).is_err());

        let resealed = |mut tx: Transaction| {
            tx.statement.binding = tx.effects_digest().unwrap();
            tx
        };
        let mut more = cb.clone();
        more.openings[0].value += 1;
        more.statement.minted += 1;
        assert!(
            resealed(more).verify(3, 1).is_err(),
            "value is in the commitment"
        );
        let mut other = cb.clone();
        other.openings[0].hide = Digest([1; crate::crypto::WORDS]);
        assert!(resealed(other).verify(3, 1).is_err());
        let mut short = cb.clone();
        short.statement.minted -= 1;
        assert!(resealed(short).verify(3, 1).is_err());
        let mut proved = cb.clone();
        proved.proof.proof = vec![0];
        assert!(resealed(proved).check_shape().is_err());
        let mut unsealed = cb.clone();
        unsealed.openings[0].value -= 1;
        assert!(unsealed.check_shape().is_err(), "openings are in the txid");
    }

    /// From the upgrade on, a coinbase pays several addresses in one block:
    /// each output has the rho of its index and only its owner opens it.
    /// Before it, on the testnet until its height is fixed, only one.
    #[test]
    fn a_coinbase_pays_several_addresses_from_the_upgrade_on() {
        use crate::{
            ledger::{coinbase_outputs_allowed, REGTEST_COINBASE_OUTPUTS_HEIGHT},
            model::MAX_COINBASE_OUTPUTS,
        };
        let miners: Vec<_> = (0..3u8)
            .map(|i| Account::from_seed(&[70 + i; 32], 3, 0).unwrap())
            .collect();
        let shares = [7, 4, 1];
        let paying = |height| {
            let payments: Vec<_> = miners
                .iter()
                .zip(shares)
                .map(|(miner, value)| Payment::new(miner.address(), value))
                .collect();
            coinbase_paying(&payments, height).unwrap()
        };
        let upgrade = REGTEST_COINBASE_OUTPUTS_HEIGHT;

        let shared = Transaction::decode(&paying(upgrade).encode().unwrap()).unwrap();
        shared.verify(3, upgrade).unwrap();
        assert_eq!(shared.statement.minted, 12);
        for (index, (miner, value)) in miners.iter().zip(shares).enumerate() {
            let (note, _) = miner
                .receive(shared.statement.commitments[index], &shared.envelopes[index])
                .unwrap();
            assert_eq!((note.value, note.rho), (value, coinbase_rho(3, upgrade, index)));
            assert_eq!(shared.openings[index].value, value);
            let other = &miners[(index + 1) % miners.len()];
            assert!(other
                .receive(shared.statement.commitments[index], &shared.envelopes[index])
                .is_err());
        }

        // The block before the upgrade still takes one address only.
        let early = paying(upgrade - 1);
        assert!(matches!(
            early.verify(3, upgrade - 1),
            Err(Error::Ledger("coinbase outputs"))
        ));
        coinbase(&miners[0].address(), 12, upgrade - 1)
            .unwrap()
            .verify(3, upgrade - 1)
            .unwrap();

        // Each share is worth something; a lone reward may be worth nothing
        // (a block with no subsidy and no fees).
        let mut payments = vec![
            Payment::new(miners[0].address(), 12),
            Payment::new(miners[1].address(), 0),
        ];
        assert!(matches!(
            coinbase_paying(&payments, upgrade).unwrap().verify(3, upgrade),
            Err(Error::Ledger("coinbase output worth nothing"))
        ));
        payments.truncate(1);
        payments[0].value = 0;
        coinbase_paying(&payments, upgrade).unwrap().verify(3, upgrade).unwrap();

        // At most `MAX_COINBASE_OUTPUTS`, and all on one network.
        let full: Vec<_> = (0..MAX_COINBASE_OUTPUTS)
            .map(|_| Payment::new(miners[0].address(), 1))
            .collect();
        coinbase_paying(&full, upgrade).unwrap().verify(3, upgrade).unwrap();
        let mut over = full;
        over.push(Payment::new(miners[0].address(), 1));
        assert!(matches!(coinbase_paying(&over, upgrade), Err(Error::Shape)));
        assert!(coinbase_paying(&[], upgrade).is_err());
        let elsewhere = Account::from_seed(&[80; 32], 2, 0).unwrap();
        assert!(matches!(
            coinbase_paying(
                &[
                    Payment::new(miners[0].address(), 6),
                    Payment::new(elsewhere.address(), 6)
                ],
                upgrade
            ),
            Err(Error::Network)
        ));

        // The mainnet from block 2 (block 1 is the premine); the testnet not
        // until the release that brings it fixes its height.
        assert_eq!(coinbase_outputs_allowed(1, 1), 1);
        assert_eq!(coinbase_outputs_allowed(1, 2), MAX_COINBASE_OUTPUTS);
        match crate::ledger::TESTNET_COINBASE_OUTPUTS_HEIGHT {
            None => assert_eq!(coinbase_outputs_allowed(2, u32::MAX), 1),
            Some(from) => {
                assert_eq!(coinbase_outputs_allowed(2, from - 1), 1);
                assert_eq!(coinbase_outputs_allowed(2, from), MAX_COINBASE_OUTPUTS);
            }
        }
        assert_eq!(coinbase_outputs_allowed(3, upgrade - 1), 1);
        assert_eq!(coinbase_outputs_allowed(3, upgrade), MAX_COINBASE_OUTPUTS);
    }

    #[test]
    fn coinbase_requires_zero_anchor_once_activated() {
        let alice = Account::from_seed(&[63; 32], 3, 0).unwrap();
        let nonzero = Digest([7; crate::crypto::WORDS]);
        let before = crate::ledger::REGTEST_COINBASE_ANCHOR_HEIGHT - 1;
        let at = crate::ledger::REGTEST_COINBASE_ANCHOR_HEIGHT;

        let mut cb_before = coinbase_paying(&[Payment::new(alice.address(), 12)], before).unwrap();
        cb_before.statement.anchor = nonzero;
        cb_before.statement.binding = cb_before.effects_digest().unwrap();
        assert!(cb_before.verify(3, before).is_ok());

        let mut cb_at = coinbase_paying(&[Payment::new(alice.address(), 12)], at).unwrap();
        cb_at.statement.anchor = nonzero;
        cb_at.statement.binding = cb_at.effects_digest().unwrap();
        assert!(matches!(
            cb_at.verify(3, at),
            Err(Error::Ledger("coinbase anchor"))
        ));

        let valid_at = coinbase_paying(&[Payment::new(alice.address(), 12)], at).unwrap();
        assert!(valid_at.verify(3, at).is_ok());

        // Mainnet enforces zero anchor from block 1; testnet stays off until scheduled.
        assert!(crate::ledger::coinbase_zero_anchor_required(1, 1));
        assert_eq!(
            crate::ledger::coinbase_zero_anchor_required(2, u32::MAX),
            crate::ledger::TESTNET_COINBASE_ANCHOR_HEIGHT.is_some()
        );
    }

    #[test]
    fn coinbase_and_transfer_outputs_never_share_a_rho() {
        let key = SpendKey::from_seed(&[62; 32], 3, 0).unwrap();
        let note = crate::model::Note {
            owner: key.owner(3),
            rho: coinbase_rho(3, 7, 0),
            rcm: Digest([3; crate::crypto::WORDS]),
            value: 1,
        };
        let first = note.nullifier(&key, 3).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for height in 1..50 {
            assert!(seen.insert(coinbase_rho(3, height, 0)));
        }
        for index in 0..8 {
            assert!(seen.insert(transfer_rho(3, first, index).unwrap()));
        }
        assert_ne!(coinbase_rho(3, 7, 0), coinbase_rho(2, 7, 0));
    }
}
