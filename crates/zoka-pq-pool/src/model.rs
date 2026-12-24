use crate::crypto::{self, Digest, F, WORDS};
use crate::Error;
use p3_field::{PrimeCharacteristicRing, PrimeField32};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const DEPTH: usize = 32;
pub const MAX_INPUTS: usize = 8;
pub const MAX_OUTPUTS: usize = 8;
/// The version of statements and proofs: 3 since the uniform shapes, the
/// exact fee and the Keccak commitments of the proof.
pub const VERSION: u32 = 3;
/// How many notes a transfer spends: one of these, whatever it needs. A
/// payment that spends fewer is padded with notes worth nothing
/// (`transaction::transfer`), so the number of notes a payment really used
/// is not public, only which of three sizes it took.
pub const TRANSFER_INPUTS: [usize; 3] = [2, 4, 8];
/// Every transfer creates two notes: the payment and the change, which may
/// be worth nothing.
pub const TRANSFER_OUTPUTS: usize = 2;
/// The most notes a coinbase may create: a pool pays its miners in the block
/// itself. How many a block of a given height accepts is a consensus rule of
/// its own (`ledger::coinbase_outputs_allowed`): one until the network
/// upgrade. Each note is about 2.6 KB on a light wallet's scan page, so 64
/// keeps a page of 100 full blocks near 25 MB, well under its 64 MB.
pub const MAX_COINBASE_OUTPUTS: usize = 64;

/// The shape a transfer that spends `spent` notes takes, if any.
pub fn transfer_inputs(spent: usize) -> Option<usize> {
    TRANSFER_INPUTS
        .into_iter()
        .find(|&inputs| inputs >= spent.max(1))
}

/// Whether a note's nullifier on `network` comes from the nullifier key
/// `nk = H(spending key)`, which a full view key carries
/// ([`crate::wallet::ViewKey`]), instead of from the spending key itself.
///
/// With it, a full view key sees every spend of the wallet: it computes the
/// nullifier of each note it received and finds it on the chain, whatever
/// the spender put in the outgoing envelope. Spending still needs the
/// spending key: the circuit proves `owner = H(spending key)` and computes
/// `nk` from it. Only the mainnet, which has it from its first block: a chain
/// whose notes were already spent with the other nullifier cannot switch
/// without letting each of them be spent again (proof version 5,
/// `docs/T1-GASTOS-A-LA-VISTA.md`).
pub fn keyed_nullifiers(network: u8) -> bool {
    network == 1
}

/// A spending secret has no curve-based public key. The owner tag is a hash.
/// Its debug representation deliberately contains no witness data.
pub struct SpendKey(Zeroizing<[u32; WORDS]>);
impl Clone for SpendKey {
    fn clone(&self) -> Self {
        Self(Zeroizing::new(*self.0))
    }
}
impl SpendKey {
    pub fn from_seed(seed: &[u8; 32], network: u8, account: u32) -> Result<Self, Error> {
        check_network(network)?;
        let mut state = blake2b_simd::Params::new()
            .hash_length(64)
            .personal(b"ZokaPQSpendKey2_")
            .to_state();
        state.update(seed);
        state.update(&[network]);
        state.update(&account.to_le_bytes());
        let digest = state.finalize();
        Ok(Self(Zeroizing::new(std::array::from_fn(|i| {
            u32::from_le_bytes(digest.as_bytes()[i * 4..i * 4 + 4].try_into().unwrap())
                % F::ORDER_U32
        }))))
    }
    pub(crate) fn fields(&self) -> [F; WORDS] {
        (*self.0).map(F::from_u32)
    }
    pub fn owner(&self, network: u8) -> Digest {
        crypto::hash(crypto::OWNER, network, &self.fields())
    }
    /// `nk = H(spending key)`: what a full view key needs to compute the
    /// nullifiers of a network with [`keyed_nullifiers`]. It cannot spend.
    pub fn nullifier_key(&self, network: u8) -> Digest {
        crypto::hash(crypto::NULLIFIER_KEY, network, &self.fields())
    }
}
impl std::fmt::Debug for SpendKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpendKey([REDACTED])")
    }
}

/// `rho` is unique on a chain and never chosen by the sender: a transfer
/// output's comes from the transaction's first nullifier ([`transfer_rho`],
/// enforced by the AIR) and a coinbase output's from its height
/// ([`coinbase_rho`], enforced by the ledger). Two notes can therefore never
/// share a nullifier. Being derivable, `rho` hides nothing: `rcm` does.
#[derive(Clone, Serialize, Deserialize)]
pub struct Note {
    pub owner: Digest,
    pub rho: Digest,
    pub rcm: Digest,
    pub value: u64,
}
impl Note {
    /// The hidden owner, `H(owner ‖ rcm)`. A coinbase publishes it with the
    /// value so that no proof is needed to check its commitment.
    pub fn hide(&self, network: u8) -> Result<Digest, Error> {
        let mut fields = self.owner.fields()?.to_vec();
        fields.extend(self.rcm.fields()?);
        Ok(crypto::hash(crypto::HIDE, network, &fields))
    }
    pub fn commitment(&self, network: u8) -> Result<Digest, Error> {
        commit(network, self.rho, self.value, self.hide(network)?)
    }
    /// The nullifier that spending this note publishes on `network`:
    /// `H(spending key ‖ rho)`, or `H(nk ‖ rho)` on a network with
    /// [`keyed_nullifiers`].
    pub fn nullifier(&self, key: &SpendKey, network: u8) -> Result<Digest, Error> {
        if keyed_nullifiers(network) {
            return self.keyed_nullifier(&key.nullifier_key(network), network);
        }
        let mut fields = key.fields().to_vec();
        fields.extend(self.rho.fields()?);
        Ok(crypto::hash(crypto::NULLIFIER, network, &fields))
    }
    /// `H(nk ‖ rho)`: the nullifier on a network with [`keyed_nullifiers`],
    /// from the nullifier key alone. What a full view key computes.
    pub fn keyed_nullifier(&self, nk: &Digest, network: u8) -> Result<Digest, Error> {
        if !keyed_nullifiers(network) {
            return Err(Error::Network);
        }
        let mut fields = nk.fields()?.to_vec();
        fields.extend(self.rho.fields()?);
        Ok(crypto::hash(crypto::KEYED_NULLIFIER, network, &fields))
    }
}

/// `H(rho ‖ value ‖ hide)`, the note commitment the tree stores.
pub fn commit(network: u8, rho: Digest, value: u64, hide: Digest) -> Result<Digest, Error> {
    let mut fields = rho.fields()?.to_vec();
    fields.extend(crypto::value_fields(value));
    fields.extend(hide.fields()?);
    Ok(crypto::hash(crypto::NOTE, network, &fields))
}

/// The `rho` of output `index` of a transfer whose first nullifier is `first`.
pub fn transfer_rho(network: u8, first: Digest, index: usize) -> Result<Digest, Error> {
    let mut fields = first.fields()?.to_vec();
    fields.push(F::from_u32(index as u32));
    Ok(crypto::hash(crypto::RHO, network, &fields))
}

/// The `rho` of output `index` of the coinbase of block `height`.
pub fn coinbase_rho(network: u8, height: u32, index: usize) -> Digest {
    let mut fields = crypto::value_fields(u64::from(height)).to_vec();
    fields.push(F::from_u32(index as u32));
    crypto::hash(crypto::COINBASE_RHO, network, &fields)
}

#[derive(Clone)]
pub struct MerklePath {
    pub index: u32,
    pub siblings: [Digest; DEPTH],
}
impl MerklePath {
    pub fn root(&self, network: u8, leaf: Digest) -> Result<Digest, Error> {
        let mut current = leaf;
        for (level, sibling) in self.siblings.iter().enumerate() {
            current = if (self.index >> level) & 1 == 0 {
                crypto::parent(network, level, current, *sibling)?
            } else {
                crypto::parent(network, level, *sibling, current)?
            };
        }
        Ok(current)
    }
}

pub struct Input {
    pub key: SpendKey,
    pub note: Note,
    pub path: MerklePath,
}
pub struct Witness {
    pub inputs: Vec<Input>,
    pub outputs: Vec<Note>,
}

/// Public effects. `binding` must be the digest of the complete transaction
/// effects (including ciphertexts) calculated by the consuming protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statement {
    pub version: u32,
    pub network: u8,
    pub anchor: Digest,
    pub nullifiers: Vec<Digest>,
    pub commitments: Vec<Digest>,
    pub fee: u64,
    pub minted: u64,
    pub binding: [u8; 32],
}

pub fn check_network(network: u8) -> Result<(), Error> {
    if !(1..=3).contains(&network) {
        return Err(Error::Network);
    }
    Ok(())
}

impl Statement {
    pub fn validate(&self) -> Result<(), Error> {
        check_network(self.network)?;
        let shape = if self.nullifiers.is_empty() {
            // A coinbase: nothing spent, no fee, and as many notes as the
            // ledger lets a block of its height create (one before the
            // upgrade): `Transaction::verify` checks that with the height.
            (1..=MAX_COINBASE_OUTPUTS).contains(&self.commitments.len()) && self.fee == 0
        } else {
            TRANSFER_INPUTS.contains(&self.nullifiers.len())
                && self.commitments.len() == TRANSFER_OUTPUTS
                && self.minted == 0
        };
        if self.version != VERSION || !shape {
            return Err(Error::Shape);
        }
        let _ = self.anchor.fields()?;
        for digest in self.nullifiers.iter().chain(&self.commitments) {
            let _ = digest.fields()?;
        }
        let unique: std::collections::BTreeSet<_> = self.nullifiers.iter().collect();
        if unique.len() != self.nullifiers.len() {
            return Err(Error::DuplicateNullifier);
        }
        Ok(())
    }

    pub fn from_witness(
        network: u8,
        anchor: Digest,
        fee: u64,
        minted: u64,
        binding: [u8; 32],
        witness: &Witness,
    ) -> Result<Self, Error> {
        let value = Self {
            version: VERSION,
            network,
            anchor,
            fee,
            minted,
            binding,
            nullifiers: witness
                .inputs
                .iter()
                .map(|i| i.note.nullifier(&i.key, network))
                .collect::<Result<_, _>>()?,
            commitments: witness
                .outputs
                .iter()
                .map(|n| n.commitment(network))
                .collect::<Result<_, _>>()?,
        };
        value.validate()?;
        Ok(value)
    }

    pub(crate) fn public_values(&self) -> Result<Vec<F>, Error> {
        self.validate()?;
        let mut values = vec![F::from_u32(self.version), F::from_u8(self.network)];
        values.extend(crypto::value_fields(self.fee));
        values.extend(crypto::value_fields(self.minted));
        values.extend(self.anchor.fields()?);
        for digest in self.nullifiers.iter().chain(&self.commitments) {
            values.extend(digest.fields()?);
        }
        values.extend(self.binding.map(F::from_u8));
        Ok(values)
    }
}
