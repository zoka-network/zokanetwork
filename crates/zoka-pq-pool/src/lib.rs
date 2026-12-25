//! Private, hash-based transfer proofs. The public statement is verified along
//! with the proof; no host-side witness check substitutes for AIR constraints.
#![forbid(unsafe_code)]
pub mod commitment;
pub mod crypto;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
pub mod integrated;
pub mod ledger;
pub mod light;
pub mod model;
pub mod scan;
pub mod transaction;
mod transfer;
pub mod vectors;
pub mod wallet;
pub use transfer::{
    proof_fits_network, prove_transfer, prove_transfer_as, verify_transfer, ProofEnvelope,
    PROOF_V3, PROOF_V4, PROOF_V5,
};
/// Prueba v6 (investigation only, `docs/PRUEBA-V6-INVESTIGACION.md`): no
/// network accepts its proofs.
#[cfg(feature = "prueba-v6")]
pub use transfer::narrow::v6 as prueba_v6;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported network")]
    Network,
    #[error("invalid transaction shape")]
    Shape,
    #[error("noncanonical encoding")]
    Encoding,
    #[error("duplicate nullifier")]
    DuplicateNullifier,
    #[error("invalid witness: {0}")]
    Witness(&'static str),
    #[error("proof error: {0}")]
    Proof(String),
    #[error("note encryption or authentication failed")]
    Encryption,
    #[error("ledger rule: {0}")]
    Ledger(&'static str),
}
