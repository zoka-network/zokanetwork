//! Prueba v6: an investigation, not a protocol version any network accepts.
//!
//! The circuit is version 5's ([`NarrowAir::keyed`]): the same statement,
//! the same notes, nullifiers and tree. What changes is how it is proved:
//!
//! - challenges from the degree-16 extension of KoalaBear (about 495 bits)
//!   instead of the degree-8 one (247 bits). The terms of the soundness
//!   estimate that the challenge field bounds (the combination of the
//!   openings, the composition) stop setting the protocol's margin;
//! - Keccak with 512-bit digests (the rate and capacity of SHA3-512) in FRI's
//!   Merkle trees and Keccak-512 in the Fiat–Shamir transcript, instead of
//!   256-bit digests: the hash hypothesis goes from 128 to 256 bits of
//!   collision resistance;
//! - 16 random codewords and 16 salt elements per leaf, as the larger field
//!   and the wider digest need;
//! - FRI parameters chosen from the estimate ([`V6`]).
//!
//! `docs/PRUEBA-V6-INVESTIGACION.md` has the numbers and the reasons. A real
//! version 6 would be another proof version, activated by height after the
//! genesis like any other (`ledger::proof_version_allowed`), never by a
//! restart. Nothing here is wired into `prove_transfer_as`,
//! `verify_transfer` or the ledger.
use super::*;
use p3_symmetric::CryptographicHasher;
use tiny_keccak::Hasher as _;

/// What a proof of this investigation declares in its envelope. No network
/// accepts it: [`proof_fits_network`] says no to every network.
pub const PROOF_VERSION: u32 = 6;
/// The transcript of a v6 proof starts from this: never one of v3, v4 or v5.
const TRANSCRIPT_DOMAIN: &[u8] = b"ZOKA QUANTIC transfer proof v6";

/// The degree-16 extension of KoalaBear, `F_p[x]/(x^16 - 3)`.
pub type Challenge16 = BinomialExtensionField<F, 16>;
/// `floor(16 · log2(p))`.
pub const CHALLENGE_BITS: usize = 495;
/// Keccak-f[1600] as a sponge over the trace's field elements with the rate
/// and capacity of SHA3-512: 9 words in, 8 words (512 bits) out.
type Hash512 = PaddingFreeSponge<KeccakF, 25, 9, 8>;
type FieldHash512 = SerializingHasher<Hash512>;
type Compress512 = CompressionFunctionFromHasher<Hash512, 2, 8>;
/// Sixteen salt elements (about 496 bits) per leaf, as many bits as the
/// digest.
const SALT_ELEMS_V6: usize = 16;
/// Hiding FRI needs at least as many random codewords as the extension's
/// degree (`check_hiding_budget` of `p3-fri`).
pub const RANDOM_CODEWORDS_V6: usize = 16;
type ValMmcs6 = MerkleTreeHidingMmcs<
    [F; VECTOR_LEN],
    [u64; VECTOR_LEN],
    FieldHash512,
    Compress512,
    StdRng,
    2,
    8,
    SALT_ELEMS_V6,
>;
type ExtMmcs6 = ExtensionMmcs<F, Challenge16, ValMmcs6>;
type Pcs6 = HidingFriPcs<F, Radix2DitParallel<F>, ValMmcs6, ExtMmcs6, StdRng>;
type Challenger6 = SerializingChallenger32<F, HashChallenger<u8, Keccak512Hash, 64>>;
/// The configuration of a v6 proof.
pub type Config6 = StarkConfig<Pcs6, Challenge16, Challenger6>;

/// Keccak with a 512-bit output (the original Keccak padding, as
/// `p3_keccak::Keccak256Hash` uses for 256 bits): the transcript hash.
#[derive(Copy, Clone, Debug)]
pub struct Keccak512Hash;

impl CryptographicHasher<u8, [u8; 64]> for Keccak512Hash {
    fn hash_iter<I>(&self, input: I) -> [u8; 64]
    where
        I: IntoIterator<Item = u8>,
    {
        let mut hasher = tiny_keccak::Keccak::v512();
        let bytes: Vec<u8> = input.into_iter().collect();
        hasher.update(&bytes);
        let mut output = [0u8; 64];
        hasher.finalize(&mut output);
        output
    }

    fn hash_iter_slices<'a, I>(&self, input: I) -> [u8; 64]
    where
        I: IntoIterator<Item = &'a [u8]>,
    {
        let mut hasher = tiny_keccak::Keccak::v512();
        for chunk in input {
            hasher.update(chunk);
        }
        let mut output = [0u8; 64];
        hasher.finalize(&mut output);
        output
    }
}

/// The FRI parameters of a candidate, and the shortest trace it needs.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub name: &'static str,
    pub log_blowup: usize,
    pub queries: usize,
    pub query_pow: usize,
    /// Hiding FRI needs `2 · (16 · 2 + queries)` mask values: 512 rows allow
    /// at most 224 queries with a degree-16 challenge field.
    pub min_rows: usize,
}

impl Params {
    /// Whether the hiding budget fits a trace of `min_rows` rows.
    pub const fn fits(&self) -> bool {
        2 * (RANDOM_CODEWORDS_V6 * 2 + self.queries) <= self.min_rows
    }
}

/// The candidates the investigation compares, cheapest first.
pub const CANDIDATES: [Params; 7] = [
    Params {
        name: "blowup 8, 160 queries (v5's FRI)",
        log_blowup: 3,
        queries: 160,
        query_pow: 0,
        min_rows: 512,
    },
    Params {
        name: "blowup 8, 192 queries",
        log_blowup: 3,
        queries: 192,
        query_pow: 0,
        min_rows: 512,
    },
    Params {
        name: "blowup 8, 224 queries",
        log_blowup: 3,
        queries: 224,
        query_pow: 0,
        min_rows: 512,
    },
    Params {
        name: "blowup 8, 256 queries, 1024-row traces",
        log_blowup: 3,
        queries: 256,
        query_pow: 0,
        min_rows: 1024,
    },
    Params {
        name: "blowup 16, 160 queries",
        log_blowup: 4,
        queries: 160,
        query_pow: 0,
        min_rows: 512,
    },
    Params {
        name: "blowup 16, 192 queries",
        log_blowup: 4,
        queries: 192,
        query_pow: 0,
        min_rows: 512,
    },
    Params {
        name: "blowup 16, 224 queries",
        log_blowup: 4,
        queries: 224,
        query_pow: 0,
        min_rows: 512,
    },
];

/// The candidate the investigation recommends (see the document).
pub const V6: Params = CANDIDATES[2];

/// The v6 configuration under `params`, its transcript started from the v6
/// domain.
pub fn config6(params: Params) -> Result<Config6, Error> {
    // OS-seeded CSPRNGs for every fresh prover configuration. No fixed masks.
    let rng = || {
        StdRng::try_from_rng(&mut rand::rngs::SysRng)
            .map_err(|_| Error::Proof("operating-system randomness unavailable".into()))
    };
    let sponge = Hash512::new(KeccakF {});
    let mmcs = ValMmcs6::new(
        FieldHash512::new(sponge),
        Compress512::new(sponge),
        0,
        rng()?,
    );
    let fri = FriParameters {
        log_blowup: params.log_blowup,
        log_final_poly_len: 0,
        max_log_arity: 1,
        num_queries: params.queries,
        batch_proof_of_work_bits: 0,
        commit_proof_of_work_bits: 0,
        query_proof_of_work_bits: params.query_pow,
        mmcs: ExtMmcs6::new(mmcs.clone()),
    };
    let pcs = Pcs6::new(
        Radix2DitParallel::default(),
        mmcs,
        fri,
        RANDOM_CODEWORDS_V6,
        rng()?,
    );
    let challenger = Challenger6::new(HashChallenger::new(TRANSCRIPT_DOMAIN.to_vec(), Keccak512Hash));
    Ok(Config6::new(pcs, challenger))
}

/// The version 5 circuit of a shape, on a trace as tall as `params` needs.
pub(super) fn air(n: usize, m: usize, params: Params) -> NarrowAir {
    NarrowAir::keyed_with_rows(n, m, params.min_rows)
}

/// A v6 proof with the recommended parameters.
pub fn prove(statement: &Statement, witness: &Witness) -> Result<ProofEnvelope, Error> {
    prove_with(statement, witness, V6)
}

/// A v6 proof under `params`.
pub fn prove_with(
    statement: &Statement,
    witness: &Witness,
    params: Params,
) -> Result<ProofEnvelope, Error> {
    if !crate::model::keyed_nullifiers(statement.network) {
        return Err(Error::Network);
    }
    if !params.fits() {
        return Err(Error::Proof("hiding budget exceeds the trace".into()));
    }
    let public = statement.public_values()?;
    if statement.nullifiers.is_empty() {
        return Err(Error::Shape);
    }
    let (n, m) = (statement.nullifiers.len(), statement.commitments.len());
    let air = air(n, m, params);
    let trace = air.trace(statement, witness)?;
    let proof = p3_uni_stark::prove(&config6(params)?, &air, trace, &public)
        .map_err(|e| Error::Proof(format!("{e:?}")))?;
    let bytes = postcard::to_allocvec(&proof).map_err(|e| Error::Proof(e.to_string()))?;
    if bytes.len() > MAX_PROOF_BYTES {
        return Err(Error::Proof("proof exceeds protocol limit".into()));
    }
    Ok(ProofEnvelope {
        version: PROOF_VERSION,
        proof: bytes,
    })
}

/// Check a v6 proof made with the recommended parameters.
pub fn verify(statement: &Statement, envelope: &ProofEnvelope) -> Result<(), Error> {
    verify_with(statement, envelope, V6)
}

/// Check a v6 proof made under `params`.
pub fn verify_with(
    statement: &Statement,
    envelope: &ProofEnvelope,
    params: Params,
) -> Result<(), Error> {
    if !crate::model::keyed_nullifiers(statement.network) {
        return Err(Error::Network);
    }
    let public = statement.public_values()?;
    if envelope.version != PROOF_VERSION || envelope.proof.len() > MAX_PROOF_BYTES {
        return Err(Error::Encoding);
    }
    if statement.nullifiers.is_empty() {
        return Err(Error::Shape);
    }
    let (n, m) = (statement.nullifiers.len(), statement.commitments.len());
    let air = air(n, m, params);
    let config = config6(params)?;
    guarded(|| {
        let (proof, rest): (Proof<Config6>, &[u8]) =
            postcard::take_from_bytes(&envelope.proof).map_err(|_| Error::Encoding)?;
        if !rest.is_empty()
            || postcard::to_allocvec(&proof).map_err(|_| Error::Encoding)? != envelope.proof
        {
            return Err(Error::Encoding);
        }
        if proof.degree_bits != air.layout.rows.ilog2() as usize + 1 {
            return Err(Error::Shape);
        }
        p3_uni_stark::verify(&config, &air, &proof, &public)
            .map_err(|e| Error::Proof(format!("{e:?}")))
    })
}

/// A valid mainnet payment of `inputs` notes, `real` of them notes of the
/// tree and the rest padding, with two outputs: the same one the cost tests
/// of version 5 prove (`transfer::mutations::shape_on`), here for the
/// measurements that run outside the test harness (`examples/prueba_v6`).
pub fn sample(real: usize, inputs: usize) -> (Statement, Witness) {
    use crate::{crypto::Digest, ledger::NoteTree};
    let network = 1;
    let (n, m, shape) = (real, TRANSFER_OUTPUTS, inputs);
    let key = SpendKey::from_seed(&[7; 32], network, 0).unwrap();
    let mut tree = NoteTree::new(network).unwrap();
    for other in 0..5 {
        tree.append(Digest([900 + other; WORDS])).unwrap();
    }
    let notes: Vec<Note> = (0..n)
        .map(|i| Note {
            owner: key.owner(network),
            rho: Digest([40 + i as u32; WORDS]),
            rcm: Digest([60 + i as u32; WORDS]),
            value: 1_000 + i as u64,
        })
        .collect();
    let indices: Vec<u32> = notes
        .iter()
        .map(|note| tree.append(note.commitment(network).unwrap()).unwrap())
        .collect();
    let first = notes[0].nullifier(&key, network).unwrap();
    let fee = 7;
    let mut left = notes.iter().map(|note| note.value).sum::<u64>() - fee;
    let outputs = (0..m)
        .map(|j| {
            let value = if j + 1 == m { left } else { left / 2 };
            left -= value;
            Note {
                owner: SpendKey::from_seed(&[9 + j as u8; 32], network, 0)
                    .unwrap()
                    .owner(network),
                rho: transfer_rho(network, first, j).unwrap(),
                rcm: Digest([80 + j as u32; WORDS]),
                value,
            }
        })
        .collect();
    let mut inputs: Vec<Input> = notes
        .into_iter()
        .zip(indices)
        .map(|(note, index)| Input {
            key: key.clone(),
            note,
            path: tree.path(index).unwrap(),
        })
        .collect();
    for pad in inputs.len()..shape {
        let key = SpendKey::from_seed(&[100 + pad as u8; 32], network, 0).unwrap();
        inputs.push(Input {
            note: Note {
                owner: key.owner(network),
                rho: Digest([200 + pad as u32; WORDS]),
                rcm: Digest([300 + pad as u32; WORDS]),
                value: 0,
            },
            key,
            path: MerklePath {
                index: pad as u32,
                siblings: std::array::from_fn(|depth| Digest([400 + depth as u32; WORDS])),
            },
        });
    }
    let witness = Witness { inputs, outputs };
    let statement =
        Statement::from_witness(network, tree.root(), fee, 0, [3; 32], &witness).unwrap();
    (statement, witness)
}

/// A version 5 proof of the same payment, for the measurements.
pub fn prove_v5(statement: &Statement, witness: &Witness) -> Result<ProofEnvelope, Error> {
    super::prove_keyed(statement, witness)
}

/// Check a version 5 proof, for the measurements.
pub fn verify_v5(statement: &Statement, envelope: &ProofEnvelope) -> Result<(), Error> {
    super::verify_keyed(statement, envelope)
}

#[cfg(test)]
mod tests;
