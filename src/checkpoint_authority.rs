//! Checkpoints firmados por el nodo del equipo.
//!
//! Diseño completo: `docs/CHECKPOINTS-AUTORITATIVOS.md`. En corto: el nodo del
//! equipo firma "en la altura H el bloque canónico es este hash"; los demás
//! nodos verifican la firma con la clave pública compilada para su cadena y no
//! siguen ninguna rama que contradiga el último checkpoint aceptado. La regla
//! la aplica `state::chain`, sumando ese checkpoint a los compilados.
//!
//! Esto no cambia las reglas de validación: un bloque inválido sigue siendo
//! inválido. El checkpoint solo elige cuál de las cadenas válidas es la
//! canónica.

use crate::storage::RocksDbStorage;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use zeroize::Zeroize;

pub mod protection;

/// Versión 1: solo Ed25519.
pub const SIGNED_CHECKPOINT_VERSION: u8 = 1;
/// Versión 2: firma híbrida Ed25519 + ML-DSA-65 (etapa 6), las dos obligatorias.
pub const SIGNED_CHECKPOINT_HYBRID_VERSION: u8 = 2;
/// Versión 3: k de n firmas híbridas, cada una de otra clave de la autoridad
/// ([`Cosigners`]). Con menos de las que hacen falta es una firma parcial: los
/// nodos la guardan y la reenvían hasta que se juntan las que faltan.
pub const SIGNED_CHECKPOINT_COSIGNED_VERSION: u8 = 3;
/// Cuántas claves puede tener una autoridad de k de n.
pub const MAX_COSIGNERS: usize = 8;
/// Umbral de una autoridad de k de n en una red local de prueba. Con él, la
/// clave de [`AUTHORITY_PUBKEY_ENV`] es la primera del conjunto.
pub const AUTHORITY_THRESHOLD_ENV: &str = "ZOKA_CHECKPOINT_AUTHORITY_THRESHOLD";
/// Las otras claves de ese conjunto: pares `ed25519:ml-dsa` en hex, separados
/// por comas.
pub const AUTHORITY_COSIGNERS_ENV: &str = "ZOKA_CHECKPOINT_AUTHORITY_COSIGNERS";
/// El firmador publica un checkpoint cada tantos bloques...
pub const AUTHORITY_SIGN_INTERVAL: u64 = 30;
/// ...y firma el bloque que está tantos por debajo de la punta, para no
/// fijar uno que una reorganización corta todavía pueda cambiar.
pub const AUTHORITY_CONFIRMATIONS: u64 = 6;
/// Una autoridad de k de n firma cada bloque...
pub const COSIGNED_SIGN_INTERVAL: u64 = 1;
/// ...que ya tiene tres encima. Así un pago queda final unos seis minutos
/// después de su primer bloque; firmando cada 30 bloques, 6 por debajo de la
/// punta, tardaba entre 12 y 70 minutos.
pub const COSIGNED_CONFIRMATIONS: u64 = 3;
/// Con una autoridad de k de n, por altura se guardan el checkpoint vigente y
/// los de las alturas múltiplos de este número: con uno por bloque, guardarlos
/// todos sumaría unos 10 MB por día en cada nodo.
#[cfg(feature = "pq-experimental")]
const KEEP_BY_HEIGHT_EVERY: u64 = 30;
/// Nombre del archivo con la clave privada del equipo, dentro de la carpeta de
/// datos de la red. Si existe al arrancar, el nodo firma checkpoints.
pub const AUTHORITY_KEY_FILE: &str = "checkpoint-authority.key";
/// Semilla ML-DSA-65 del equipo (32 bytes en hex), junto a la Ed25519. Con
/// ella el nodo firma también checkpoints de la versión 2.
pub const AUTHORITY_MLDSA_KEY_FILE: &str = "checkpoint-authority-mldsa.key";
/// Contraseña de las claves de autoridad guardadas cifradas (`seal_key_file`).
/// No hace falta mientras los archivos estén en hex, como se crean.
pub const AUTHORITY_PASSWORD_ENV: &str = "ZOKA_AUTHORITY_PASSWORD";
/// Qué mitad de la clave guarda un archivo cifrado.
pub const SEALED_ED25519: &str = "ed25519";
pub const SEALED_MLDSA: &str = "ml-dsa-65";
const SEALED_KEY_SCHEMA: &str = "zoka-authority-key-v1";
/// Sufijo de la copia en claro que deja `seal_key_file`: la borra quien cifró,
/// después de comprobar que el nodo firma con el archivo nuevo.
pub const PLAIN_BACKUP_SUFFIX: &str = ".plain-backup";
/// Reemplaza la clave pública compilada. Solo para redes locales de prueba.
pub const AUTHORITY_PUBKEY_ENV: &str = "ZOKA_CHECKPOINT_AUTHORITY_PUBKEY";
/// Igual, para la mitad ML-DSA (hex de 1.952 bytes).
pub const AUTHORITY_MLDSA_PUBKEY_ENV: &str = "ZOKA_CHECKPOINT_AUTHORITY_MLDSA_PUBKEY";
/// Un archivo de autoridad entero (el mismo formato que el compilado de la
/// mainnet, con sus rotaciones) en lugar de las claves compiladas. Con él no
/// cuentan las otras variables. Solo para redes locales de prueba y el ensayo
/// de la mainnet antes de su génesis ([`authority_env_allowed`]).
pub const AUTHORITY_FILE_ENV: &str = "ZOKA_CHECKPOINT_AUTHORITY_FILE";
/// El bloque 1 de un ensayo de la mainnet (hash en hex), para quien verifica
/// checkpoints sin tener la cadena, como el motor del teléfono
/// ([`SignedCheckpoint::verify_for_declared_chain`]). Como las otras
/// variables de la autoridad, vale solo antes del génesis; un nodo completo
/// usa siempre su propio bloque 1.
pub const AUTHORITY_GENESIS_ENV: &str = "ZOKA_CHECKPOINT_GENESIS";
/// Largo en hex de la mitad ML-DSA de una firma de la versión 2.
#[cfg(feature = "pq-experimental")]
const MLDSA_SIGNATURE_HEX_LEN: usize = zoka_pq::ML_DSA_65_SIGNATURE_BYTES * 2;

const SIGNING_DOMAIN: &[u8] = b"zoka-signed-checkpoint-v1";
#[cfg(feature = "pq-experimental")]
const SIGNING_DOMAIN_V2: &[u8] = b"zoka-signed-checkpoint-v2";
#[cfg(feature = "pq-experimental")]
const SIGNING_DOMAIN_V3: &[u8] = b"zoka-signed-checkpoint-v3";
/// Las versiones 2 y 3 de una cadena que firma su génesis (la mainnet,
/// [`signs_genesis`]): el cuerpo lleva además el hash del bloque 1, y el
/// dominio es otro. Una firma hecha sobre otro génesis, o sin él, no vale.
#[cfg(feature = "pq-experimental")]
const SIGNING_DOMAIN_V2_GENESIS: &[u8] = b"zoka-signed-checkpoint-v2-genesis";
#[cfg(feature = "pq-experimental")]
const SIGNING_DOMAIN_V3_GENESIS: &[u8] = b"zoka-signed-checkpoint-v3-genesis";
const LATEST_KEY: &str = "checkpoint:signed:latest";
const BY_HEIGHT_PREFIX: &str = "checkpoint:signed:h:";
/// Las firmas parciales de la versión 3 que tiene este nodo, todas juntas.
#[cfg(feature = "pq-experimental")]
const PARTIALS_KEY: &str = "checkpoint:signed:partials";
/// Cuántos bloques con firmas incompletas guarda: los más altos.
#[cfg(feature = "pq-experimental")]
pub const MAX_PARTIALS: usize = 8;
/// How far above this node's own tip a partial signature may be kept. Honest
/// keys sign [`COSIGNED_CONFIRMATIONS`] below their own tip, so a node in step
/// with them never sees one above its tip; this leaves room for a node a few
/// blocks behind. Without it one key of the authority filled the
/// [`MAX_PARTIALS`] places with heights above 4,000,000,000 and the honest
/// signatures, all lower, were dropped as they came and never added up (bug
/// bounty ZQ-06A, 26/12/2026). A complete checkpoint is taken at any height,
/// as before: one key alone cannot make one.
#[cfg(feature = "pq-experimental")]
pub const MAX_PARTIAL_LEAD: u64 = 2 * COSIGNED_CONFIRMATIONS;
/// La última altura que firmó este nodo como una de las claves de k de n.
#[cfg(feature = "pq-experimental")]
const OWN_COSIGNATURE_KEY: &str = "checkpoint:signed:own";
/// The block of that height, as JSON ([`OwnCosignedBlock`]), written with it:
/// the key signs only blocks of that block's branch
/// ([`record_own_cosignature`], bug bounty #21). A key of its own, so the
/// height keeps the 8 bytes that nodes up to 5.5.1 read.
#[cfg(feature = "pq-experimental")]
const OWN_COSIGNED_BLOCK_KEY: &str = "checkpoint:signed:own:block";
/// En el nodo de la autoridad: la última firma de la otra versión, la que su
/// propia política no guarda, para seguir reenviándola a los nodos que la usan.
const COMPAT_LATEST_KEY: &str = "checkpoint:signed:compat:latest";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedCheckpoint {
    pub version: u8,
    pub chain_id: String,
    pub height: u64,
    pub block_hash: String,
    /// Firma Ed25519 en hex (64 bytes). En la versión 2 es la mitad Ed25519;
    /// la 3 no la usa.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signature: String,
    /// Mitad ML-DSA-65 de la firma híbrida (versión 2), en hex. Un nodo viejo
    /// ignora el campo y rechaza la versión 2; nada más se rompe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mldsa_signature: Option<String>,
    /// Versión 3: las firmas de las claves de la autoridad, en orden de clave.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cosignatures: Vec<Cosignature>,
}

/// Una firma híbrida de una de las claves de una autoridad de k de n.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cosignature {
    /// Qué clave firmó: su lugar en [`Cosigners::keys`].
    pub signer: u8,
    /// Mitad Ed25519, en hex.
    pub ed25519: String,
    /// Mitad ML-DSA-65, en hex.
    pub mldsa: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointError {
    /// La cadena no tiene clave de autoridad compilada ni configurada.
    NoAuthority(String),
    WrongChain { expected: String, actual: String },
    Version(u8),
    Malformed(&'static str),
    BadSignature,
    /// Esta cadena ya tiene la clave ML-DSA de la autoridad: solo acepta la
    /// versión 2.
    HybridRequired,
    /// Llegó una versión 2 y este nodo no conoce la mitad ML-DSA de la clave.
    NoHybridAuthority,
    /// La autoridad de esta cadena es de k de n: solo acepta la versión 3.
    CosignedRequired,
    /// Llegó una versión 3 y la autoridad de esta cadena es una sola clave.
    NotCosigned,
    /// Los checkpoints de esta cadena firman su bloque 1 ([`signs_genesis`])
    /// y quien verifica no lo conoce: un ensayo antes de tener su génesis.
    NoGenesis(String),
    /// Una versión 3 válida pero con menos firmas de las que hacen falta.
    Incomplete { have: usize, need: usize },
    /// Hay uno aceptado más nuevo: un checkpoint viejo no lo reemplaza.
    Stale { latest: u64, received: u64 },
    /// Misma altura, otro hash: la clave estaría comprometida o el firmador
    /// se equivocó. Se conserva el primero.
    Conflict {
        height: u64,
        kept: String,
        received: String,
    },
    /// Partial signatures for a block more than [`MAX_PARTIAL_LEAD`] above
    /// this node's tip: not kept (a complete checkpoint would be).
    TooFarAhead { tip: u64, received: u64 },
    /// This key of a k-of-n authority signed `block_hash` at `height` last,
    /// and the canonical chain no longer holds it: it signs nothing off that
    /// branch until a checkpoint at or above `height` holds here.
    OffOwnBranch { height: u64, block_hash: String },
    Storage(String),
}

impl fmt::Display for CheckpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAuthority(chain) => write!(f, "no checkpoint authority key for chain {chain}"),
            Self::WrongChain { expected, actual } => {
                write!(f, "checkpoint is for chain {actual}, this node follows {expected}")
            }
            Self::Version(v) => write!(f, "unsupported signed checkpoint version {v}"),
            Self::Malformed(what) => write!(f, "malformed signed checkpoint: {what}"),
            Self::BadSignature => f.write_str("signed checkpoint signature is not valid"),
            Self::HybridRequired => {
                f.write_str("this chain only accepts hybrid (Ed25519 + ML-DSA-65) checkpoints")
            }
            Self::NoHybridAuthority => {
                f.write_str("hybrid checkpoint, but this node has no ML-DSA authority key")
            }
            Self::CosignedRequired => f.write_str(
                "this chain only accepts checkpoints cosigned by its authority keys (version 3)",
            ),
            Self::NotCosigned => {
                f.write_str("cosigned checkpoint, but this chain's authority is a single key")
            }
            Self::NoGenesis(chain) => write!(
                f,
                "checkpoints of {chain} sign its genesis block, which is not known here yet"
            ),
            Self::Incomplete { have, need } => write!(
                f,
                "checkpoint signed by {have} authority keys, {need} are needed"
            ),
            Self::Stale { latest, received } => write!(
                f,
                "signed checkpoint at {received} is older than the accepted one at {latest}"
            ),
            Self::Conflict {
                height,
                kept,
                received,
            } => write!(
                f,
                "conflicting signed checkpoint at {height}: kept {kept}, received {received}"
            ),
            Self::TooFarAhead { tip, received } => write!(
                f,
                "partial checkpoint signatures at {received} are too far above this node's tip at {tip}"
            ),
            Self::OffOwnBranch { height, block_hash } => write!(
                f,
                "this key signed block {block_hash} at {height}, which the canonical chain no longer \
                 holds: it signs nothing off that branch until a checkpoint at or above it"
            ),
            Self::Storage(err) => write!(f, "signed checkpoint storage error: {err}"),
        }
    }
}

impl std::error::Error for CheckpointError {}

/// Resultado de aceptar un checkpoint ya verificado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acceptance {
    /// Es el nuevo checkpoint vigente.
    Accepted,
    /// Ya estaba: no hace falta reenviarlo.
    AlreadyKnown,
    /// Firmas parciales de una autoridad de k de n: guardadas, juntas con las
    /// que ya había de ese bloque, a la espera de las que faltan.
    Partial,
}

/// Una autoridad de k de n: sus claves, en el orden compilado, y cuántas
/// firmas distintas hacen falta. Ninguna clave sola mueve los checkpoints.
/// Puede rotar por altura: desde cada altura de `rotations` firma otro
/// conjunto, sin reiniciar la cadena (con un binario nuevo que lo conozca).
#[cfg(feature = "pq-experimental")]
#[derive(Clone, PartialEq, Eq)]
pub struct Cosigners {
    keys: Vec<crate::hybrid_signature::HybridVerifyingKey>,
    threshold: usize,
    /// De menor a mayor altura; cada conjunto, sin rotaciones propias.
    rotations: Vec<(u64, Cosigners)>,
}

#[cfg(feature = "pq-experimental")]
impl Cosigners {
    /// `threshold` de `keys`. Ninguna mitad se repite entre dos claves: una
    /// misma persona no cuenta dos veces.
    pub fn new(
        keys: Vec<crate::hybrid_signature::HybridVerifyingKey>,
        threshold: usize,
    ) -> Option<Self> {
        let distinct = keys.iter().enumerate().all(|(i, key)| {
            keys[..i].iter().all(|other| {
                other.ed25519() != key.ed25519()
                    && other.mldsa().to_bytes() != key.mldsa().to_bytes()
            })
        });
        (distinct && (1..=keys.len()).contains(&threshold) && keys.len() <= MAX_COSIGNERS).then_some(
            Self {
                keys,
                threshold,
                rotations: Vec::new(),
            },
        )
    }

    /// Desde el bloque `from_height` firman `keys`, `threshold` de ellas. Cada
    /// rotación va más alta que la anterior, y después del bloque 1.
    pub fn rotated_at(
        mut self,
        from_height: u64,
        keys: Vec<crate::hybrid_signature::HybridVerifyingKey>,
        threshold: usize,
    ) -> Option<Self> {
        let set = Self::new(keys, threshold)?;
        let after = self.rotations.last().map_or(1, |(height, _)| *height);
        (from_height > after).then(|| {
            self.rotations.push((from_height, set));
            self
        })
    }

    /// El conjunto que firma el bloque `height`.
    pub fn at(&self, height: u64) -> &Self {
        self.rotations
            .iter()
            .rev()
            .find(|(from, _)| *from <= height)
            .map_or(self, |(_, set)| set)
    }

    /// Las rotaciones: desde qué altura y qué conjunto.
    pub fn rotations(&self) -> &[(u64, Cosigners)] {
        &self.rotations
    }

    /// Las claves del primer conjunto (las del génesis).
    pub fn keys(&self) -> &[crate::hybrid_signature::HybridVerifyingKey] {
        &self.keys
    }

    pub fn threshold(&self) -> usize {
        self.threshold
    }

    fn position(&self, key: &crate::hybrid_signature::HybridVerifyingKey) -> Option<u8> {
        self.keys
            .iter()
            .position(|candidate| candidate == key)
            .and_then(|index| u8::try_from(index).ok())
    }
}

/// Las claves públicas de la autoridad de una cadena. Si se conoce la mitad
/// ML-DSA, la cadena solo acepta checkpoints híbridos: aceptar también los de
/// solo Ed25519 dejaría la puerta abierta a quien rompa Ed25519.
#[derive(Clone)]
pub struct AuthorityKeys {
    pub ed25519: VerifyingKey,
    #[cfg(feature = "pq-experimental")]
    pub mldsa: Option<zoka_pq::MlDsa65PublicKey>,
    /// Una autoridad de k de n: la cadena solo acepta la versión 3, y
    /// `ed25519` y `mldsa` son la primera clave del conjunto.
    #[cfg(feature = "pq-experimental")]
    pub cosigners: Option<Cosigners>,
    /// El hash del bloque 1 de la cadena que firman estas claves, en hex. Si
    /// está, va dentro de cada firma ([`Self::on_genesis`]); la mainnet no
    /// verifica ni firma nada sin él ([`signs_genesis`]).
    pub genesis: Option<String>,
}

impl AuthorityKeys {
    pub fn ed25519_only(ed25519: VerifyingKey) -> Self {
        Self {
            ed25519,
            #[cfg(feature = "pq-experimental")]
            mldsa: None,
            #[cfg(feature = "pq-experimental")]
            cosigners: None,
            genesis: None,
        }
    }

    /// Una sola clave híbrida (versión 2).
    #[cfg(feature = "pq-experimental")]
    pub fn hybrid_key(ed25519: VerifyingKey, mldsa: zoka_pq::MlDsa65PublicKey) -> Self {
        Self {
            ed25519,
            mldsa: Some(mldsa),
            cosigners: None,
            genesis: None,
        }
    }

    /// k de n (versión 3).
    #[cfg(feature = "pq-experimental")]
    pub fn cosigned(cosigners: Cosigners) -> Self {
        let first = &cosigners.keys[0];
        Self {
            ed25519: *first.ed25519(),
            mldsa: Some(first.mldsa().clone()),
            cosigners: Some(cosigners),
            genesis: None,
        }
    }

    /// Las mismas claves, firmando para la cadena cuyo bloque 1 es `genesis`
    /// (64 hex): el hash entra en cada firma, así que un checkpoint de una
    /// cadena con otro génesis no vale en esta. `None` si no es un hash.
    pub fn on_genesis(mut self, genesis: &str) -> Option<Self> {
        let genesis = genesis.trim().to_ascii_lowercase();
        is_block_hash(&genesis).then(|| {
            self.genesis = Some(genesis);
            self
        })
    }

    /// El génesis que entra en las firmas de un checkpoint de `chain_id`: el
    /// de estas claves, si lo tienen. Una cadena que firma el suyo
    /// ([`signs_genesis`]) no tiene firmas válidas sin él.
    pub fn signed_genesis(&self, chain_id: &str) -> Result<Option<&str>, CheckpointError> {
        match self.genesis.as_deref() {
            Some(genesis) => Ok(Some(genesis)),
            None if signs_genesis(chain_id) => Err(CheckpointError::NoGenesis(chain_id.to_string())),
            None => Ok(None),
        }
    }

    /// El lugar de `key` entre las que firman esta cadena: su índice en una
    /// autoridad de k de n, 0 si es la clave híbrida única.
    #[cfg(feature = "pq-experimental")]
    pub fn member(&self, key: &crate::hybrid_signature::HybridVerifyingKey) -> Option<u8> {
        self.member_at(key, 1)
    }

    /// Lo mismo en el conjunto que firma el bloque `height`: después de una
    /// rotación, una clave cambia de lugar o deja de firmar.
    #[cfg(feature = "pq-experimental")]
    pub fn member_at(
        &self,
        key: &crate::hybrid_signature::HybridVerifyingKey,
        height: u64,
    ) -> Option<u8> {
        match &self.cosigners {
            Some(cosigners) => cosigners.at(height).position(key),
            None => (self.hybrid().as_ref() == Some(key)).then_some(0),
        }
    }

    /// Si `key` firma en algún conjunto: el primero o el de una rotación. Una
    /// clave nueva puede cargarse antes de su altura y esperar.
    #[cfg(feature = "pq-experimental")]
    pub fn member_anywhere(&self, key: &crate::hybrid_signature::HybridVerifyingKey) -> bool {
        self.member(key).is_some()
            || self.cosigners.as_ref().is_some_and(|cosigners| {
                cosigners
                    .rotations
                    .iter()
                    .any(|(_, set)| set.position(key).is_some())
            })
    }

    pub fn is_cosigned(&self) -> bool {
        #[cfg(feature = "pq-experimental")]
        {
            self.cosigners.is_some()
        }
        #[cfg(not(feature = "pq-experimental"))]
        {
            false
        }
    }

    pub fn requires_hybrid(&self) -> bool {
        #[cfg(feature = "pq-experimental")]
        {
            self.mldsa.is_some()
        }
        #[cfg(not(feature = "pq-experimental"))]
        {
            false
        }
    }

    #[cfg(feature = "pq-experimental")]
    pub fn hybrid(&self) -> Option<crate::hybrid_signature::HybridVerifyingKey> {
        self.mldsa.clone().map(|mldsa| {
            crate::hybrid_signature::HybridVerifyingKey::from_parts(self.ed25519, mldsa)
        })
    }
}

impl From<VerifyingKey> for AuthorityKeys {
    fn from(ed25519: VerifyingKey) -> Self {
        Self::ed25519_only(ed25519)
    }
}

impl fmt::Debug for AuthorityKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(feature = "pq-experimental")]
        if let Some(cosigners) = &self.cosigners {
            return write!(
                f,
                "AuthorityKeys({} of {}, first ed25519 {})",
                cosigners.threshold,
                cosigners.keys.len(),
                hex::encode(self.ed25519.to_bytes())
            );
        }
        write!(
            f,
            "AuthorityKeys(ed25519 {}, hybrid {})",
            hex::encode(self.ed25519.to_bytes()),
            self.requires_hybrid()
        )
    }
}

/// Si los checkpoints de `chain_id` firman el hash de su bloque 1: los de la
/// mainnet. Un ensayo usa el mismo `chain_id` que la mainnet de verdad, pero
/// no su bloque 1, así que sus firmas no valen en ella ni las de ella en el
/// ensayo. La testnet sigue firmando lo de siempre.
pub fn signs_genesis(chain_id: &str) -> bool {
    chain_id == crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID
}

/// El génesis fijo en el binario que firman los checkpoints de `chain_id`:
/// el de la mainnet, desde que está. Antes, un nodo usa su propio bloque 1 y
/// quien no tiene la cadena, [`AUTHORITY_GENESIS_ENV`].
pub fn compiled_genesis(chain_id: &str) -> Option<&'static str> {
    signs_genesis(chain_id)
        .then_some(crate::economics::QUANTIC_PQ_MAINNET_GENESIS)
        .flatten()
}

/// El bloque 1 de un ensayo, de [`AUTHORITY_GENESIS_ENV`]: solo para una
/// cadena que firma su génesis y mientras el binario no lo fija.
fn rehearsal_genesis(chain_id: &str) -> Option<String> {
    if !signs_genesis(chain_id) || !authority_env_allowed(chain_id) {
        return None;
    }
    std::env::var(AUTHORITY_GENESIS_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Lo firmado, sin el dominio: cadena, génesis (si la cadena lo firma),
/// altura y hash. La versión 1 firma `dominio v1 ‖ 0x1f ‖ esto` con Ed25519
/// (los mismos bytes de siempre); la 2, `dominio v2 ‖ 0x1f ‖ esto` con las dos
/// claves. Con el génesis, el dominio es el de su versión con `-genesis`.
fn checkpoint_body(chain_id: &str, genesis: Option<&str>, height: u64, block_hash: &str) -> Vec<u8> {
    let genesis_len = genesis.map_or(0, |genesis| genesis.len() + 1);
    let mut body = Vec::with_capacity(chain_id.len() + genesis_len + block_hash.len() + 10);
    body.extend_from_slice(chain_id.as_bytes());
    body.push(0x1f);
    if let Some(genesis) = genesis {
        body.extend_from_slice(genesis.as_bytes());
        body.push(0x1f);
    }
    body.extend_from_slice(&height.to_le_bytes());
    body.push(0x1f);
    body.extend_from_slice(block_hash.as_bytes());
    body
}

#[cfg(feature = "pq-experimental")]
fn domain_v2(genesis: Option<&str>) -> &'static [u8] {
    if genesis.is_some() {
        SIGNING_DOMAIN_V2_GENESIS
    } else {
        SIGNING_DOMAIN_V2
    }
}

#[cfg(feature = "pq-experimental")]
fn domain_v3(genesis: Option<&str>) -> &'static [u8] {
    if genesis.is_some() {
        SIGNING_DOMAIN_V3_GENESIS
    } else {
        SIGNING_DOMAIN_V3
    }
}

fn signing_message(chain_id: &str, height: u64, block_hash: &str) -> Vec<u8> {
    let body = checkpoint_body(chain_id, None, height, block_hash);
    let mut message = Vec::with_capacity(SIGNING_DOMAIN.len() + 1 + body.len());
    message.extend_from_slice(SIGNING_DOMAIN);
    message.push(0x1f);
    message.extend_from_slice(&body);
    message
}

fn is_block_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl SignedCheckpoint {
    pub fn sign(key: &SigningKey, chain_id: &str, height: u64, block_hash: &str) -> Self {
        let signature = key.sign(&signing_message(chain_id, height, block_hash));
        Self {
            version: SIGNED_CHECKPOINT_VERSION,
            chain_id: chain_id.to_string(),
            height,
            block_hash: block_hash.to_string(),
            signature: hex::encode(signature.to_bytes()),
            mldsa_signature: None,
            cosignatures: Vec::new(),
        }
    }

    /// Versión 3: la firma de una de las claves de una autoridad de k de n
    /// (`signer`, su lugar en el conjunto). Sola es parcial si el umbral es
    /// mayor que uno; [`merge`](Self::merge) junta las de las demás.
    #[cfg(feature = "pq-experimental")]
    pub fn cosign(
        key: &crate::hybrid_signature::HybridSigningKey,
        signer: u8,
        chain_id: &str,
        height: u64,
        block_hash: &str,
    ) -> Self {
        Self::cosign_on_genesis(key, signer, chain_id, None, height, block_hash)
    }

    /// [`Self::cosign`] para una cadena que firma su génesis: el hash de su
    /// bloque 1 entra en la firma ([`AuthorityKeys::signed_genesis`]).
    #[cfg(feature = "pq-experimental")]
    pub fn cosign_on_genesis(
        key: &crate::hybrid_signature::HybridSigningKey,
        signer: u8,
        chain_id: &str,
        genesis: Option<&str>,
        height: u64,
        block_hash: &str,
    ) -> Self {
        let signature = key
            .sign(domain_v3(genesis), &checkpoint_body(chain_id, genesis, height, block_hash))
            .expect("the checkpoint domain is a valid ML-DSA context");
        let (ed25519, mldsa) = signature.to_hex_parts();
        Self {
            version: SIGNED_CHECKPOINT_COSIGNED_VERSION,
            chain_id: chain_id.to_string(),
            height,
            block_hash: block_hash.to_string(),
            signature: String::new(),
            mldsa_signature: None,
            cosignatures: vec![Cosignature {
                signer,
                ed25519,
                mldsa,
            }],
        }
    }

    /// Las claves que firmaron una versión 3, en orden.
    pub fn signers(&self) -> impl Iterator<Item = u8> + '_ {
        self.cosignatures.iter().map(|cosignature| cosignature.signer)
    }

    /// Suma las firmas de `other` que este no tiene, si los dos son la
    /// versión 3 del mismo bloque de la misma cadena. Devuelve si sumó alguna.
    pub fn merge(&mut self, other: &SignedCheckpoint) -> bool {
        if self.version != SIGNED_CHECKPOINT_COSIGNED_VERSION
            || !self.same_block(other)
            || other.version != SIGNED_CHECKPOINT_COSIGNED_VERSION
        {
            return false;
        }
        let mut added = false;
        for cosignature in &other.cosignatures {
            if let Err(at) = self
                .cosignatures
                .binary_search_by_key(&cosignature.signer, |held| held.signer)
            {
                self.cosignatures.insert(at, cosignature.clone());
                added = true;
            }
        }
        added
    }

    /// Same chain, height and block. A checkpoint carries no block 1 of its
    /// own (for the mainnet the genesis is only inside what was signed), so
    /// two over different geneses look the same here: what merges them first
    /// verifies each signature under the node's authority, bound to its
    /// genesis (`held_partials`, bug bounty ZQ-06C).
    fn same_block(&self, other: &SignedCheckpoint) -> bool {
        self.chain_id == other.chain_id
            && self.height == other.height
            && self.block_hash == other.block_hash
    }

    /// Versión 2: las dos firmas sobre el mismo mensaje.
    #[cfg(feature = "pq-experimental")]
    pub fn sign_hybrid(
        key: &crate::hybrid_signature::HybridSigningKey,
        chain_id: &str,
        height: u64,
        block_hash: &str,
    ) -> Self {
        Self::sign_hybrid_on_genesis(key, chain_id, None, height, block_hash)
    }

    /// [`Self::sign_hybrid`] para una cadena que firma su génesis.
    #[cfg(feature = "pq-experimental")]
    pub fn sign_hybrid_on_genesis(
        key: &crate::hybrid_signature::HybridSigningKey,
        chain_id: &str,
        genesis: Option<&str>,
        height: u64,
        block_hash: &str,
    ) -> Self {
        let signature = key
            .sign(domain_v2(genesis), &checkpoint_body(chain_id, genesis, height, block_hash))
            .expect("the checkpoint domain is a valid ML-DSA context");
        let (ed25519, mldsa) = signature.to_hex_parts();
        Self {
            version: SIGNED_CHECKPOINT_HYBRID_VERSION,
            chain_id: chain_id.to_string(),
            height,
            block_hash: block_hash.to_string(),
            signature: ed25519,
            mldsa_signature: Some(mldsa),
            cosignatures: Vec::new(),
        }
    }

    /// Forma, sin la firma: lo que se puede revisar antes de saber la clave.
    pub fn validate_shape(&self) -> Result<(), CheckpointError> {
        let cosigned = self.version == SIGNED_CHECKPOINT_COSIGNED_VERSION;
        if cosigned {
            #[cfg(feature = "pq-experimental")]
            {
                if !self.signature.is_empty() {
                    return Err(CheckpointError::Malformed("signature"));
                }
                if self.mldsa_signature.is_some() {
                    return Err(CheckpointError::Malformed("mldsa_signature"));
                }
                // En orden de clave y sin repetir: cada clave cuenta una vez.
                if self.cosignatures.is_empty()
                    || self.cosignatures.len() > MAX_COSIGNERS
                    || !self.cosignatures.windows(2).all(|pair| pair[0].signer < pair[1].signer)
                {
                    return Err(CheckpointError::Malformed("cosignatures"));
                }
                if self.cosignatures.iter().any(|cosignature| {
                    cosignature.ed25519.len() != 128
                        || cosignature.mldsa.len() != MLDSA_SIGNATURE_HEX_LEN
                }) {
                    return Err(CheckpointError::Malformed("cosignature"));
                }
            }
            #[cfg(not(feature = "pq-experimental"))]
            return Err(CheckpointError::Version(self.version));
        } else if !self.cosignatures.is_empty() {
            return Err(CheckpointError::Malformed("cosignatures"));
        }
        match (self.version, &self.mldsa_signature) {
            #[cfg(feature = "pq-experimental")]
            (SIGNED_CHECKPOINT_COSIGNED_VERSION, _) => {}
            (SIGNED_CHECKPOINT_VERSION, None) => {}
            (SIGNED_CHECKPOINT_VERSION, Some(_)) => {
                return Err(CheckpointError::Malformed("mldsa_signature"))
            }
            #[cfg(feature = "pq-experimental")]
            (SIGNED_CHECKPOINT_HYBRID_VERSION, Some(mldsa)) => {
                if mldsa.len() != MLDSA_SIGNATURE_HEX_LEN {
                    return Err(CheckpointError::Malformed("mldsa_signature"));
                }
            }
            #[cfg(feature = "pq-experimental")]
            (SIGNED_CHECKPOINT_HYBRID_VERSION, None) => {
                return Err(CheckpointError::Malformed("mldsa_signature"))
            }
            (other, _) => return Err(CheckpointError::Version(other)),
        }
        if self.chain_id.trim().is_empty() || self.chain_id.len() > 128 {
            return Err(CheckpointError::Malformed("chain_id"));
        }
        if self.height == 0 {
            return Err(CheckpointError::Malformed("height"));
        }
        if !is_block_hash(&self.block_hash) {
            return Err(CheckpointError::Malformed("block_hash"));
        }
        if !cosigned && self.signature.len() != 128 {
            return Err(CheckpointError::Malformed("signature"));
        }
        Ok(())
    }

    /// Versión 3: que cada firma sea de una clave de la autoridad y valga.
    /// Devuelve cuántas son, alcancen o no; [`verify`](Self::verify) exige
    /// además el umbral. Es lo que se revisa antes de guardar una parcial.
    pub fn verify_cosignatures(&self, authority: &AuthorityKeys) -> Result<usize, CheckpointError> {
        self.validate_shape()?;
        if self.version != SIGNED_CHECKPOINT_COSIGNED_VERSION {
            return Err(if authority.is_cosigned() {
                CheckpointError::CosignedRequired
            } else {
                CheckpointError::Version(self.version)
            });
        }
        #[cfg(feature = "pq-experimental")]
        {
            let cosigners = authority
                .cosigners
                .as_ref()
                .ok_or(CheckpointError::NotCosigned)?
                .at(self.height);
            let genesis = authority.signed_genesis(&self.chain_id)?;
            let body = checkpoint_body(&self.chain_id, genesis, self.height, &self.block_hash);
            for cosignature in &self.cosignatures {
                let key = cosigners
                    .keys
                    .get(usize::from(cosignature.signer))
                    .ok_or(CheckpointError::Malformed("signer"))?;
                let signature = crate::hybrid_signature::HybridSignature::from_hex_parts(
                    &cosignature.ed25519,
                    &cosignature.mldsa,
                )
                .map_err(|_| CheckpointError::Malformed("cosignature"))?;
                key.verify(domain_v3(genesis), &body, &signature)
                    .map_err(|_| CheckpointError::BadSignature)?;
            }
            Ok(self.cosignatures.len())
        }
        #[cfg(not(feature = "pq-experimental"))]
        Err(CheckpointError::Version(self.version))
    }

    pub fn verify(&self, authority: &AuthorityKeys) -> Result<(), CheckpointError> {
        self.validate_shape()?;
        #[cfg(feature = "pq-experimental")]
        if let Some(cosigners) = &authority.cosigners {
            let have = self.verify_cosignatures(authority)?;
            let need = cosigners.at(self.height).threshold;
            return if have >= need {
                Ok(())
            } else {
                Err(CheckpointError::Incomplete { have, need })
            };
        }
        if self.version == SIGNED_CHECKPOINT_COSIGNED_VERSION {
            return Err(CheckpointError::NotCosigned);
        }
        if self.version == SIGNED_CHECKPOINT_VERSION {
            // Una cadena que firma su génesis es de Quantic: nunca solo Ed25519.
            if authority.requires_hybrid() || authority.signed_genesis(&self.chain_id)?.is_some() {
                return Err(CheckpointError::HybridRequired);
            }
            let bytes = hex::decode(&self.signature)
                .map_err(|_| CheckpointError::Malformed("signature"))?;
            let bytes: [u8; 64] = bytes
                .try_into()
                .map_err(|_| CheckpointError::Malformed("signature"))?;
            let signature = Signature::from_bytes(&bytes);
            return authority
                .ed25519
                .verify_strict(
                    &signing_message(&self.chain_id, self.height, &self.block_hash),
                    &signature,
                )
                .map_err(|_| CheckpointError::BadSignature);
        }
        #[cfg(feature = "pq-experimental")]
        {
            let hybrid = authority.hybrid().ok_or(CheckpointError::NoHybridAuthority)?;
            let mldsa = self
                .mldsa_signature
                .as_deref()
                .ok_or(CheckpointError::Malformed("mldsa_signature"))?;
            let signature =
                crate::hybrid_signature::HybridSignature::from_hex_parts(&self.signature, mldsa)
                    .map_err(|_| CheckpointError::Malformed("signature"))?;
            let genesis = authority.signed_genesis(&self.chain_id)?;
            hybrid
                .verify(
                    domain_v2(genesis),
                    &checkpoint_body(&self.chain_id, genesis, self.height, &self.block_hash),
                    &signature,
                )
                .map_err(|_| CheckpointError::BadSignature)
        }
        #[cfg(not(feature = "pq-experimental"))]
        Err(CheckpointError::Version(self.version))
    }

    /// Verifica contra la clave de la cadena que el propio checkpoint declara.
    /// Es lo que puede hacer la capa de red, que no sabe qué cadena sigue el
    /// nodo; la aceptación vuelve a exigir que sea la cadena correcta. Una
    /// cadena que firma su génesis usa el del binario o, en un ensayo antes
    /// de él, el de [`AUTHORITY_GENESIS_ENV`].
    pub fn verify_for_declared_chain(&self) -> Result<(), CheckpointError> {
        self.verify_for_declared_chain_on(None)
    }

    /// [`Self::verify_for_declared_chain`] con el bloque 1 de un ensayo dado
    /// por quien llama (el que leyó de la cadena). Como la variable, cuenta
    /// solo antes del génesis: con el génesis en el binario vale el compilado
    /// y `genesis` no cambia nada. Las cadenas que no firman su génesis lo
    /// ignoran.
    pub fn verify_for_declared_chain_on(&self, genesis: Option<&str>) -> Result<(), CheckpointError> {
        let authority = authority_keys_for_chain(&self.chain_id)
            .ok_or_else(|| CheckpointError::NoAuthority(self.chain_id.clone()))?;
        let genesis = genesis
            .map(str::to_string)
            .or_else(|| rehearsal_genesis(&self.chain_id));
        self.verify(&on_rehearsal_genesis(authority, &self.chain_id, genesis.as_deref())?)
    }
}

/// `authority` con el bloque 1 de un ensayo, si hace falta: solo en una
/// cadena que firma su génesis, mientras el binario no lo fija y si las
/// claves no tienen ya uno. En cualquier otro caso vuelve igual.
fn on_rehearsal_genesis(
    authority: AuthorityKeys,
    chain_id: &str,
    genesis: Option<&str>,
) -> Result<AuthorityKeys, CheckpointError> {
    match genesis {
        Some(genesis)
            if authority.genesis.is_none()
                && signs_genesis(chain_id)
                && authority_env_allowed(chain_id) =>
        {
            authority
                .on_genesis(genesis)
                .ok_or_else(|| CheckpointError::NoGenesis(chain_id.to_string()))
        }
        _ => Ok(authority),
    }
}

/// La autoridad de la mainnet de Zoka Quantic: un solo archivo, que compilan
/// el nodo y las billeteras livianas (`zoka-light`), con las partes públicas
/// de las claves de la ceremonia (etapa 4 de `docs/HOJA-MAINNET.md`). Sin
/// claves, la mainnet no tiene autoridad y rige solo el trabajo.
pub const MAINNET_AUTHORITY_FILE: &str =
    include_str!("../crates/zoka-light/authority/quantic-mainnet.json");
const AUTHORITY_FILE_SCHEMA: &str = "zoka-quantic-checkpoint-authority-v1";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorityFile {
    schema: String,
    chain_id: String,
    threshold: usize,
    keys: Vec<AuthorityFileKey>,
    #[serde(default)]
    rotations: Vec<AuthorityFileRotation>,
    #[serde(default)]
    #[allow(dead_code)]
    notes: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorityFileKey {
    #[allow(dead_code)]
    label: String,
    ed25519: String,
    mldsa65: String,
}

/// Desde `from_height`, el conjunto entero que firma: las claves que siguen y
/// las nuevas, en su orden, con su umbral.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorityFileRotation {
    from_height: u64,
    threshold: usize,
    keys: Vec<AuthorityFileKey>,
    #[serde(default)]
    #[allow(dead_code)]
    note: String,
}

/// Una clave del archivo: (Ed25519, ML-DSA) en hex.
type FileKey = (String, String);

/// Lo que dice un archivo de autoridad para una cadena: la primera clave, el
/// umbral, las demás y las rotaciones (altura, umbral, claves). `None` si la
/// cadena no tiene uno o todavía no tiene claves; `Err` si el archivo está mal
/// (entonces la cadena no acepta checkpoints: mejor que aceptar los de una
/// clave errónea).
#[cfg_attr(not(feature = "pq-experimental"), allow(dead_code))]
struct CompiledAuthority {
    first: FileKey,
    threshold: usize,
    others: Vec<FileKey>,
    rotations: Vec<(u64, usize, Vec<FileKey>)>,
}

fn file_keys(keys: Vec<AuthorityFileKey>) -> Vec<FileKey> {
    keys.into_iter()
        .map(|key| (key.ed25519.trim().to_string(), key.mldsa65.trim().to_string()))
        .collect()
}

/// El texto del archivo de autoridad de `chain_id`: el de
/// [`AUTHORITY_FILE_ENV`] si está puesta (el ensayo), o el compilado de la
/// mainnet.
fn authority_file_text(chain_id: &str) -> Result<Option<std::borrow::Cow<'static, str>>, String> {
    if let Some(path) = authority_env(AUTHORITY_FILE_ENV, chain_id) {
        return std::fs::read_to_string(path.trim())
            .map(|text| Some(text.into()))
            .map_err(|e| format!("cannot read the authority file {}: {e}", path.trim()));
    }
    Ok((chain_id == crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID).then_some(MAINNET_AUTHORITY_FILE.into()))
}

fn authority_from_file(chain_id: &str) -> Result<Option<CompiledAuthority>, String> {
    match authority_file_text(chain_id)? {
        Some(text) => compiled_from_text(&text, chain_id),
        None => Ok(None),
    }
}

fn compiled_from_text(text: &str, chain_id: &str) -> Result<Option<CompiledAuthority>, String> {
    let file: AuthorityFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if file.schema != AUTHORITY_FILE_SCHEMA || file.chain_id != chain_id {
        return Err("the authority file is for another chain".into());
    }
    let mut keys = file_keys(file.keys).into_iter();
    let Some(first) = keys.next() else {
        return if file.rotations.is_empty() {
            Ok(None)
        } else {
            Err("an authority file with rotations needs its first keys".into())
        };
    };
    let rotations = file
        .rotations
        .into_iter()
        .map(|rotation| (rotation.from_height, rotation.threshold, file_keys(rotation.keys)))
        .collect();
    Ok(Some(CompiledAuthority {
        first,
        threshold: file.threshold,
        others: keys.collect(),
        rotations,
    }))
}

/// Si una de las dos mitades (en hex) es de una clave del archivo compilado de
/// la mainnet, en cualquiera de sus conjuntos. Antes del génesis esas claves
/// no firman: un checkpoint de un ensayo lleva el mismo `chain_id` que la
/// mainnet de verdad y valdría también en ella.
pub fn compiled_mainnet_lists(ed25519: &str, mldsa65: &str) -> bool {
    authority_file_lists(MAINNET_AUTHORITY_FILE, ed25519, mldsa65)
}

fn authority_file_lists(text: &str, ed25519: &str, mldsa65: &str) -> bool {
    let Ok(Some(file)) = compiled_from_text(text, crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID) else {
        return false;
    };
    let same = |listed: &str, wanted: &str| !wanted.trim().is_empty() && listed.eq_ignore_ascii_case(wanted.trim());
    std::iter::once(&file.first)
        .chain(&file.others)
        .chain(file.rotations.iter().flat_map(|(_, _, keys)| keys))
        .any(|(ed, ml)| same(ed, ed25519) || same(ml, mldsa65))
}

/// Si las variables de entorno de la autoridad valen para `chain_id`. Son para
/// redes locales de prueba y para el ensayo de la mainnet antes de su génesis;
/// con el génesis fijo en el binario, la mainnet solo cree en sus claves
/// compiladas, aunque alguien ponga las variables en la PC de un usuario.
pub fn authority_env_allowed(chain_id: &str) -> bool {
    chain_id != crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID
        || crate::economics::QUANTIC_PQ_MAINNET_GENESIS.is_none()
}

fn authority_env(name: &str, chain_id: &str) -> Option<String> {
    if !authority_env_allowed(chain_id) {
        return None;
    }
    let read = |name: &str| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
    // Con un archivo de autoridad puesto, las claves salen solo de él: no se
    // mezclan con las de las otras variables.
    if name != AUTHORITY_FILE_ENV && read(AUTHORITY_FILE_ENV).is_some() {
        return None;
    }
    read(name)
}

pub fn parse_public_key(hex_key: &str) -> Option<VerifyingKey> {
    let bytes = hex::decode(hex_key.trim()).ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// Clave pública Ed25519 de la autoridad para `chain_id`: la de
/// [`AUTHORITY_PUBKEY_ENV`] si está puesta (redes locales de prueba), o la
/// compilada en `economics::CHECKPOINT_AUTHORITY_KEYS`.
pub fn authority_key_for_chain(chain_id: &str) -> Option<VerifyingKey> {
    if let Some(value) = authority_env(AUTHORITY_PUBKEY_ENV, chain_id) {
        return parse_public_key(&value);
    }
    if let Some(compiled) = authority_from_file(chain_id).ok()? {
        return parse_public_key(&compiled.first.0);
    }
    crate::economics::CHECKPOINT_AUTHORITY_KEYS
        .iter()
        .find(|(chain, _)| *chain == chain_id)
        .and_then(|(_, key)| parse_public_key(key))
}

/// Las dos claves de la autoridad de `chain_id`. La ML-DSA viene de
/// [`AUTHORITY_MLDSA_PUBKEY_ENV`] o de `economics::CHECKPOINT_AUTHORITY_MLDSA_KEYS`.
/// Si la variable está puesta pero no es una clave válida, no devuelve nada:
/// mejor no aceptar checkpoints que aceptar los de solo Ed25519 por un error.
///
/// Con el génesis de la mainnet fijo en el binario, sus claves firman sobre
/// él ([`compiled_genesis`]). Antes, vuelven sin génesis: el nodo les pone su
/// bloque 1 (`NodeState::checkpoint_keys`) y, mientras no lo tenga, no
/// verifica ni firma nada de esa cadena.
pub fn authority_keys_for_chain(chain_id: &str) -> Option<AuthorityKeys> {
    let keys = chain_authority_keys(chain_id)?;
    match compiled_genesis(chain_id) {
        Some(genesis) => keys.on_genesis(genesis),
        None => Some(keys),
    }
}

fn chain_authority_keys(chain_id: &str) -> Option<AuthorityKeys> {
    let ed25519 = authority_key_for_chain(chain_id)?;
    #[cfg(feature = "pq-experimental")]
    {
        let configured = authority_env(AUTHORITY_MLDSA_PUBKEY_ENV, chain_id);
        let from_file = authority_from_file(chain_id).ok()?.map(|compiled| compiled.first.1);
        let hex_key = match configured.or(from_file) {
            Some(value) => Some(value),
            None => crate::economics::CHECKPOINT_AUTHORITY_MLDSA_KEYS
                .iter()
                .find(|(chain, _)| *chain == chain_id)
                .map(|(_, key)| key.to_string()),
        };
        let mldsa = match hex_key {
            Some(text) => Some(parse_mldsa_public_key(&text)?),
            None => None,
        };
        let keys = AuthorityKeys {
            ed25519,
            mldsa,
            cosigners: None,
            genesis: None,
        };
        let keys = match cosigners_for_chain(chain_id, &keys).ok()? {
            Some(cosigners) => AuthorityKeys::cosigned(cosigners),
            None => keys,
        };
        authority_policy(chain_id, keys)
    }
    #[cfg(not(feature = "pq-experimental"))]
    authority_policy(chain_id, AuthorityKeys::ed25519_only(ed25519))
}

/// El conjunto de k de n de `chain_id`, con `first` como primera clave: el de
/// [`AUTHORITY_THRESHOLD_ENV`] y [`AUTHORITY_COSIGNERS_ENV`] en una red local
/// de prueba, el del archivo de autoridad (con sus rotaciones), o el de
/// `economics::CHECKPOINT_AUTHORITY_COSIGNERS`. `Err` si hay uno y no es
/// válido: entonces la cadena no acepta nada, mejor que aceptar con menos
/// firmas por un error.
#[cfg(feature = "pq-experimental")]
fn cosigners_for_chain(chain_id: &str, first: &AuthorityKeys) -> Result<Option<Cosigners>, ()> {
    let configured = authority_env(AUTHORITY_THRESHOLD_ENV, chain_id);
    let from_file = authority_from_file(chain_id).map_err(drop)?;
    let mut rotations = Vec::new();
    let (threshold, others): (usize, Vec<(String, String)>) = match configured {
        Some(threshold) => {
            let others = authority_env(AUTHORITY_COSIGNERS_ENV, chain_id).unwrap_or_default();
            let others = others
                .split(',')
                .filter(|pair| !pair.trim().is_empty())
                .map(|pair| {
                    pair.split_once(':')
                        .map(|(ed, mldsa)| (ed.trim().to_string(), mldsa.trim().to_string()))
                        .ok_or(())
                })
                .collect::<Result<_, _>>()?;
            (threshold.trim().parse().map_err(drop)?, others)
        }
        // La mainnet es siempre de k de n (versión 3), aunque tenga una clave.
        None if from_file.is_some() => {
            let compiled = from_file.expect("checked");
            rotations = compiled.rotations;
            (compiled.threshold, compiled.others)
        }
        None => match crate::economics::CHECKPOINT_AUTHORITY_COSIGNERS
            .iter()
            .find(|(chain, _, _)| *chain == chain_id)
        {
            Some((_, threshold, others)) => (
                *threshold,
                others
                    .iter()
                    .map(|(ed, mldsa)| (ed.to_string(), mldsa.to_string()))
                    .collect(),
            ),
            None => return Ok(None),
        },
    };
    cosigners_from(first, threshold, others, rotations).map(Some)
}

/// El conjunto con `first` y `others`, `threshold` de ellas, y sus rotaciones.
#[cfg(feature = "pq-experimental")]
fn cosigners_from(
    first: &AuthorityKeys,
    threshold: usize,
    others: Vec<FileKey>,
    rotations: Vec<(u64, usize, Vec<FileKey>)>,
) -> Result<Cosigners, ()> {
    let parse = |keys: Vec<FileKey>| {
        keys.into_iter()
            .map(|(ed, mldsa)| {
                Some(crate::hybrid_signature::HybridVerifyingKey::from_parts(
                    parse_public_key(&ed)?,
                    parse_mldsa_public_key(&mldsa)?,
                ))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(())
    };
    let mut keys = vec![first.hybrid().ok_or(())?];
    keys.extend(parse(others)?);
    let mut cosigners = Cosigners::new(keys, threshold).ok_or(())?;
    for (from_height, threshold, keys) in rotations {
        cosigners = cosigners
            .rotated_at(from_height, parse(keys)?, threshold)
            .ok_or(())?;
    }
    Ok(cosigners)
}

/// La autoridad que describe el texto de un archivo de autoridad para
/// `chain_id`: siempre de k de n, con sus rotaciones. Es lo que el nodo saca
/// del compilado de la mainnet o del de [`AUTHORITY_FILE_ENV`], y lo mismo que
/// `zoka_light::checkpoint::authority_from_file`. `Ok(None)` sin claves.
#[cfg(feature = "pq-experimental")]
pub fn authority_keys_from_file(text: &str, chain_id: &str) -> Result<Option<AuthorityKeys>, String> {
    let Some(compiled) = compiled_from_text(text, chain_id)? else {
        return Ok(None);
    };
    let (ed25519, mldsa) = &compiled.first;
    let first = AuthorityKeys::hybrid_key(
        parse_public_key(ed25519).ok_or("an authority key is not a valid hybrid key")?,
        parse_mldsa_public_key(mldsa).ok_or("an authority key is not a valid hybrid key")?,
    );
    let cosigners = cosigners_from(&first, compiled.threshold, compiled.others, compiled.rotations)
        .map_err(|()| "the authority keys, threshold or rotations are not valid".to_string())?;
    Ok(Some(AuthorityKeys::cosigned(cosigners)))
}

/// Zoka Quantic exige firmas híbridas desde el génesis: una cadena de Quantic
/// sin la mitad ML-DSA de la clave no tiene autoridad (rige solo el trabajo),
/// en vez de aceptar checkpoints de solo Ed25519, que una computadora cuántica
/// podría falsificar. Zenith acepta los dos hasta que se compile su ML-DSA.
pub fn authority_policy(chain_id: &str, keys: AuthorityKeys) -> Option<AuthorityKeys> {
    if crate::economics::is_quantic_chain_id(chain_id) && !keys.requires_hybrid() {
        return None;
    }
    Some(keys)
}

#[cfg(feature = "pq-experimental")]
pub fn parse_mldsa_public_key(hex_key: &str) -> Option<zoka_pq::MlDsa65PublicKey> {
    let bytes = hex::decode(hex_key.trim()).ok()?;
    zoka_pq::MlDsa65PublicKey::from_bytes(&bytes).ok()
}

/// Lo que firma el nodo de la autoridad.
pub struct CheckpointSigner {
    pub ed25519: SigningKey,
    #[cfg(feature = "pq-experimental")]
    pub hybrid: Option<crate::hybrid_signature::HybridSigningKey>,
    /// Su lugar entre las claves de una autoridad de k de n
    /// ([`AuthorityKeys::member`]): firma la versión 3. El índice de cada
    /// firma sale del conjunto que rige en esa altura
    /// ([`AuthorityKeys::member_at`]), que una rotación puede cambiar.
    #[cfg(feature = "pq-experimental")]
    pub cosigner: Option<u8>,
    /// Firma también la versión 1 para los nodos que todavía no conocen la
    /// clave ML-DSA (los de Zenith anteriores a la etapa 6).
    pub legacy_v1: bool,
}

impl CheckpointSigner {
    pub fn ed25519_only(ed25519: SigningKey) -> Self {
        Self {
            ed25519,
            #[cfg(feature = "pq-experimental")]
            hybrid: None,
            #[cfg(feature = "pq-experimental")]
            cosigner: None,
            legacy_v1: true,
        }
    }

    /// Las versiones que publica. Primero la que acepta la política de esta
    /// cadena (la que el propio nodo guarda), después la de compatibilidad.
    /// Una cadena que firma su génesis lo toma de `authority`; sin él no
    /// firma nada ([`AuthorityKeys::signed_genesis`]).
    pub fn sign_all(
        &self,
        authority: &AuthorityKeys,
        chain_id: &str,
        height: u64,
        block_hash: &str,
    ) -> Vec<SignedCheckpoint> {
        let mut out = Vec::new();
        let Ok(genesis) = authority.signed_genesis(chain_id) else {
            return out;
        };
        // k de n: solo la versión 3, con el lugar de esta clave en el conjunto
        // que firma esa altura. Si una rotación la sacó, no firma nada.
        #[cfg(feature = "pq-experimental")]
        if authority.cosigners.is_some() {
            if let (Some(hybrid), Some(_)) = (&self.hybrid, self.cosigner) {
                if let Some(signer) = authority.member_at(&hybrid.verifying_key(), height) {
                    out.push(SignedCheckpoint::cosign_on_genesis(
                        hybrid, signer, chain_id, genesis, height, block_hash,
                    ));
                }
            }
            return out;
        }
        #[cfg(feature = "pq-experimental")]
        if let Some(hybrid) = &self.hybrid {
            out.push(SignedCheckpoint::sign_hybrid_on_genesis(
                hybrid, chain_id, genesis, height, block_hash,
            ));
        }
        // La versión 1 no lleva génesis: una cadena que lo firma no la usa.
        if genesis.is_none() && (self.legacy_v1 || !authority.requires_hybrid()) {
            let v1 = SignedCheckpoint::sign(&self.ed25519, chain_id, height, block_hash);
            if authority.requires_hybrid() {
                out.push(v1);
            } else {
                out.insert(0, v1);
            }
        }
        out
    }
}

impl fmt::Debug for CheckpointSigner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CheckpointSigner([REDACTED])")
    }
}

fn read(storage: &RocksDbStorage, key: &str) -> Result<Option<SignedCheckpoint>, CheckpointError> {
    let Some(bytes) = storage
        .get_raw(key)
        .map_err(|e| CheckpointError::Storage(e.to_string()))?
    else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| CheckpointError::Storage(e.to_string()))
}

fn by_height_key(height: u64) -> String {
    format!("{BY_HEIGHT_PREFIX}{height:020}")
}

/// El último checkpoint aceptado. Ya fue verificado al guardarse.
pub fn latest_signed_checkpoint(
    storage: &RocksDbStorage,
) -> Result<Option<SignedCheckpoint>, CheckpointError> {
    read(storage, LATEST_KEY)
}

/// En el nodo de la autoridad: guarda la firma de la versión que su política
/// no acepta, para reenviarla junto con la vigente.
pub fn store_compat_checkpoint(
    storage: &RocksDbStorage,
    checkpoint: &SignedCheckpoint,
) -> Result<(), CheckpointError> {
    let bytes = serde_json::to_vec(checkpoint).map_err(|e| CheckpointError::Storage(e.to_string()))?;
    storage
        .put_raw(COMPAT_LATEST_KEY, bytes)
        .map_err(|e| CheckpointError::Storage(e.to_string()))
}

pub fn latest_compat_checkpoint(
    storage: &RocksDbStorage,
) -> Result<Option<SignedCheckpoint>, CheckpointError> {
    read(storage, COMPAT_LATEST_KEY)
}

/// Verifica `checkpoint` contra `authority` y, si corresponde, lo guarda como
/// el vigente. Reglas: la cadena tiene que ser `chain_id`; un checkpoint más
/// viejo que el vigente no lo reemplaza; la misma altura con otro hash es un
/// conflicto y se conserva el primero.
pub fn accept_signed_checkpoint(
    storage: &RocksDbStorage,
    chain_id: &str,
    checkpoint: &SignedCheckpoint,
    authority: &AuthorityKeys,
) -> Result<Acceptance, CheckpointError> {
    if checkpoint.chain_id != chain_id {
        return Err(CheckpointError::WrongChain {
            expected: chain_id.to_string(),
            actual: checkpoint.chain_id.clone(),
        });
    }
    #[cfg(feature = "pq-experimental")]
    if let Some(cosigners) = &authority.cosigners {
        return accept_cosigned(storage, checkpoint, authority, cosigners);
    }
    checkpoint.verify(authority)?;
    if let Some(known) = against_accepted(storage, checkpoint)? {
        return Ok(known);
    }
    store_accepted(storage, checkpoint)
}

/// Lo que ya se aceptó decide sin mirar las firmas: la misma altura con el
/// mismo hash ya se conoce, con otro es un conflicto, y una más baja que la
/// vigente es vieja. `None`: es nuevo.
fn against_accepted(
    storage: &RocksDbStorage,
    checkpoint: &SignedCheckpoint,
) -> Result<Option<Acceptance>, CheckpointError> {
    if let Some(at_height) = read(storage, &by_height_key(checkpoint.height))? {
        return if at_height.block_hash == checkpoint.block_hash {
            Ok(Some(Acceptance::AlreadyKnown))
        } else {
            Err(CheckpointError::Conflict {
                height: checkpoint.height,
                kept: at_height.block_hash,
                received: checkpoint.block_hash.clone(),
            })
        };
    }
    if let Some(latest) = latest_signed_checkpoint(storage)? {
        // The latest record is authoritative even if an older build stopped
        // between its separate writes of the height index and this record.
        if checkpoint.height == latest.height {
            return if checkpoint.block_hash == latest.block_hash {
                Ok(Some(Acceptance::AlreadyKnown))
            } else {
                Err(CheckpointError::Conflict {
                    height: checkpoint.height,
                    kept: latest.block_hash,
                    received: checkpoint.block_hash.clone(),
                })
            };
        }
        if checkpoint.height < latest.height {
            return Err(CheckpointError::Stale {
                latest: latest.height,
                received: checkpoint.height,
            });
        }
    }
    Ok(None)
}

/// k de n. Cada firma tiene que valer, sean las que sean. Se suman a las que
/// este nodo ya tenía de ese bloque; si llegan al umbral, es el checkpoint
/// vigente, y si no, se guardan para reenviarlas.
#[cfg(feature = "pq-experimental")]
fn accept_cosigned(
    storage: &RocksDbStorage,
    checkpoint: &SignedCheckpoint,
    authority: &AuthorityKeys,
    cosigners: &Cosigners,
) -> Result<Acceptance, CheckpointError> {
    checkpoint.verify_cosignatures(authority)?;
    if let Some(known) = against_accepted(storage, checkpoint)? {
        return Ok(known);
    }
    let tip = chain_tip(storage)?;
    let mut partials = held_partials(storage, authority)?;
    let held = partials.iter().position(|partial| partial.same_block(checkpoint));
    let (merged, added) = match held {
        Some(index) => {
            let mut merged = partials.remove(index);
            let added = merged.merge(checkpoint);
            (merged, added)
        }
        None => (checkpoint.clone(), true),
    };
    if merged.cosignatures.len() >= cosigners.at(merged.height).threshold {
        // As a whole, once more, before it becomes the latest (bug bounty
        // ZQ-06C bis): what is written here is what every check reads back.
        merged.verify(authority)?;
        let previous = latest_signed_checkpoint(storage)?.map(|latest| latest.height);
        partials.retain(|partial| partial.height > merged.height);
        let bytes =
            serde_json::to_vec(&merged).map_err(|e| CheckpointError::Storage(e.to_string()))?;
        let partial_bytes =
            serde_json::to_vec(&partials).map_err(|e| CheckpointError::Storage(e.to_string()))?;
        let height_key = by_height_key(merged.height);
        let forgotten = previous
            .filter(|height| *height < merged.height && height % KEEP_BY_HEIGHT_EVERY != 0)
            .map(by_height_key);
        // Latest, its index, pruning and partials change together. A restart
        // cannot expose half of an accepted checkpoint or lose its anchor.
        storage
            .write_durable_raw_batch(
                &[
                    (LATEST_KEY, &bytes),
                    (&height_key, &bytes),
                    (PARTIALS_KEY, &partial_bytes),
                ],
                &forgotten.as_deref().into_iter().collect::<Vec<_>>(),
            )
            .map_err(|e| CheckpointError::Storage(e.to_string()))?;
        return Ok(Acceptance::Accepted);
    }
    if merged.height > tip.saturating_add(MAX_PARTIAL_LEAD) {
        return Err(CheckpointError::TooFarAhead {
            tip,
            received: merged.height,
        });
    }
    partials.push(merged);
    partials.sort_by(|a, b| b.height.cmp(&a.height));
    share_partials(&mut partials);
    write_partials(storage, &partials)?;
    // What the sharing gave up right away is not held: nothing to pass on.
    let kept = partials.iter().any(|partial| {
        partial.same_block(checkpoint)
            && checkpoint
                .signers()
                .all(|signer| partial.signers().any(|held| held == signer))
    });
    Ok(if added && kept {
        Acceptance::Partial
    } else {
        Acceptance::AlreadyKnown
    })
}

/// [`partial_checkpoints`] with only the signatures that `authority`, the
/// node's authority as it is now, still takes: each was verified as it came,
/// under the authority of that moment, and until 5.5.1 never again. After a
/// rotation below its height (a new binary), or kept over another block 1
/// (a rehearsal's database on the real genesis), a signature the authority
/// no longer takes still counted, and a checkpoint that does not verify
/// became the latest (bug bounty ZQ-06C bis and ZQ-06C, 26/12/2026). A
/// checkpoint carries no block 1 of its own, so [`SignedCheckpoint::same_block`]
/// cannot tell two geneses apart: this verification, bound to the
/// authority's genesis, does. A block left without signatures goes.
#[cfg(feature = "pq-experimental")]
fn held_partials(
    storage: &RocksDbStorage,
    authority: &AuthorityKeys,
) -> Result<Vec<SignedCheckpoint>, CheckpointError> {
    let mut partials = partial_checkpoints(storage)?;
    for partial in &mut partials {
        let held = std::mem::take(&mut partial.cosignatures);
        let valid: Vec<Cosignature> = held
            .into_iter()
            .filter(|cosignature| {
                SignedCheckpoint {
                    cosignatures: vec![cosignature.clone()],
                    ..partial.clone()
                }
                .verify_cosignatures(authority)
                .is_ok()
            })
            .collect();
        partial.cosignatures = valid;
    }
    partials.retain(|partial| !partial.cosignatures.is_empty());
    Ok(partials)
}

/// The height of this node's canonical tip, which bounds the partial
/// signatures it keeps ([`MAX_PARTIAL_LEAD`]).
#[cfg(feature = "pq-experimental")]
fn chain_tip(storage: &RocksDbStorage) -> Result<u64, CheckpointError> {
    storage
        .get_chain_height()
        .map_err(|e| CheckpointError::Storage(e.to_string()))
}

/// At most [`MAX_PARTIALS`] blocks with partial signatures, `partials` sorted
/// highest first. While there are more, the key with the most signatures
/// held gives up its lowest one: no key can push out another key's
/// signatures while it holds more than that key does, so one key's made-up
/// blocks cost only its own share. Until 5.5.1 the lowest blocks went,
/// whoever had signed them, and one key's high made-up blocks evicted every
/// honest one (bug bounty ZQ-06A, 26/12/2026). The limit itself stays: nodes
/// up to 5.5.1 refuse a longer list from a peer.
#[cfg(feature = "pq-experimental")]
fn share_partials(partials: &mut Vec<SignedCheckpoint>) {
    while partials.len() > MAX_PARTIALS {
        let mut held: std::collections::BTreeMap<u8, usize> = std::collections::BTreeMap::new();
        for signer in partials.iter().flat_map(SignedCheckpoint::signers) {
            *held.entry(signer).or_default() += 1;
        }
        let Some(most) = held.values().copied().max() else {
            return;
        };
        let heaviest = |signer: u8| held.get(&signer) == Some(&most);
        let Some(index) = partials
            .iter()
            .rposition(|partial| partial.signers().any(heaviest))
        else {
            return;
        };
        let entry = &mut partials[index];
        if let Some(at) = entry
            .cosignatures
            .iter()
            .position(|cosignature| heaviest(cosignature.signer))
        {
            entry.cosignatures.remove(at);
        }
        if entry.cosignatures.is_empty() {
            partials.remove(index);
        }
    }
}

/// The partial signatures this node holds, highest first, that can still
/// count: above the latest checkpoint and at most [`MAX_PARTIAL_LEAD`] above
/// the tip. The node forwards them to its peers. The window is applied as
/// they are read, not only as they come: a node up to 5.5.1 kept any height,
/// so the blocks one key flooded it with (bug bounty ZQ-06A, 26/12/2026) are
/// neither forwarded nor counted after the update.
#[cfg(feature = "pq-experimental")]
pub fn partial_checkpoints(
    storage: &RocksDbStorage,
) -> Result<Vec<SignedCheckpoint>, CheckpointError> {
    let stored: Vec<SignedCheckpoint> = match storage
        .get_raw(PARTIALS_KEY)
        .map_err(|e| CheckpointError::Storage(e.to_string()))?
    {
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| CheckpointError::Storage(e.to_string()))?
        }
        None => return Ok(Vec::new()),
    };
    let floor = latest_signed_checkpoint(storage)?.map(|latest| latest.height);
    let ceiling = chain_tip(storage)?.saturating_add(MAX_PARTIAL_LEAD);
    Ok(stored
        .into_iter()
        .filter(|partial| {
            partial.height <= ceiling && floor.map_or(true, |floor| partial.height > floor)
        })
        .collect())
}

/// Una huella de las firmas parciales que tiene este nodo, o `None` si no
/// tiene ninguna. Va en la cabecera que el nodo manda a sus pares: el que lo
/// llama le pide las parciales solo cuando la huella cambió.
#[cfg(feature = "pq-experimental")]
pub fn partials_digest(storage: &RocksDbStorage) -> Result<Option<String>, CheckpointError> {
    let bytes = storage
        .get_raw(PARTIALS_KEY)
        .map_err(|e| CheckpointError::Storage(e.to_string()))?;
    Ok(bytes
        .filter(|bytes| bytes.as_slice() != b"[]")
        .map(|bytes| blake3::hash(&bytes).to_hex().to_string()))
}

#[cfg(feature = "pq-experimental")]
fn write_partials(
    storage: &RocksDbStorage,
    partials: &[SignedCheckpoint],
) -> Result<(), CheckpointError> {
    let bytes = serde_json::to_vec(partials).map_err(|e| CheckpointError::Storage(e.to_string()))?;
    storage
        .put_raw(PARTIALS_KEY, bytes)
        .map_err(|e| CheckpointError::Storage(e.to_string()))
}

/// La última altura que este nodo firmó como una de las claves de k de n.
#[cfg(feature = "pq-experimental")]
pub fn last_own_cosignature(storage: &RocksDbStorage) -> Result<Option<u64>, CheckpointError> {
    let Some(bytes) = storage
        .get_raw(OWN_COSIGNATURE_KEY)
        .map_err(|e| CheckpointError::Storage(e.to_string()))?
    else {
        return Ok(None);
    };
    let bytes: [u8; 8] = bytes
        .try_into()
        .map_err(|_| CheckpointError::Storage("own cosignature height".into()))?;
    Ok(Some(u64::from_le_bytes(bytes)))
}

/// The block this node last signed as one of the keys of a k-of-n authority.
#[cfg(feature = "pq-experimental")]
#[derive(Serialize, Deserialize)]
struct OwnCosignedBlock {
    height: u64,
    block_hash: String,
}

/// [`OwnCosignedBlock`], when it is the one of [`last_own_cosignature`]: a
/// database from 5.5.1 has the height only, and a 5.5.1 binary run on it
/// after this one moves the height on without the block.
#[cfg(feature = "pq-experimental")]
fn last_own_cosigned_block(storage: &RocksDbStorage) -> Result<Option<(u64, String)>, CheckpointError> {
    let Some(height) = last_own_cosignature(storage)? else {
        return Ok(None);
    };
    let Some(bytes) = storage
        .get_raw(OWN_COSIGNED_BLOCK_KEY)
        .map_err(|e| CheckpointError::Storage(e.to_string()))?
    else {
        return Ok(None);
    };
    let block: OwnCosignedBlock =
        serde_json::from_slice(&bytes).map_err(|e| CheckpointError::Storage(e.to_string()))?;
    Ok((block.height == height).then_some((block.height, block.block_hash)))
}

/// Se anota antes de soltar la firma. Un firmante no firma nunca dos veces la
/// misma altura ni una más baja: si una reorganización le cambiara el bloque,
/// dos hashes con su firma podrían completar dos checkpoints distintos.
///
/// Nor a block off the branch of the one it signed last. Only the latest
/// checkpoint rules, so a key common to two quorums (two quorums of a 2 of 3
/// always share one) that signed a block and then, after its node
/// reorganized, a higher one on another branch, helped make a checkpoint
/// that undoes what the older one had made final (bug bounty #21,
/// 26/12/2026). So `block_hash` must be this node's canonical block at
/// `height`, and the block this key signed last must still be canonical,
/// unless a checkpoint at or above its height holds here: the authority
/// already moved past it without this key, which then follows. A key left
/// off its branch waits for that checkpoint ([`CheckpointError::OffOwnBranch`]).
#[cfg(feature = "pq-experimental")]
pub fn record_own_cosignature(
    storage: &RocksDbStorage,
    height: u64,
    block_hash: &str,
) -> Result<(), CheckpointError> {
    if last_own_cosignature(storage)?.is_some_and(|last| height <= last) {
        return Err(CheckpointError::Storage(
            "own cosignature height must increase".into(),
        ));
    }
    let canonical = |height: u64| {
        storage
            .get_canonical_block_hash_at_height(height)
            .map_err(|e| CheckpointError::Storage(e.to_string()))
    };
    if canonical(height)?.as_deref() != Some(block_hash) {
        return Err(CheckpointError::Storage(format!(
            "block {block_hash} to sign is not this node's canonical block at {height}"
        )));
    }
    if let Some((signed, signed_hash)) = last_own_cosigned_block(storage)? {
        let still_canonical = canonical(signed)?.as_deref() == Some(signed_hash.as_str());
        let moved_past = match latest_signed_checkpoint(storage)? {
            Some(latest) if latest.height >= signed => {
                canonical(latest.height)?.as_deref() == Some(latest.block_hash.as_str())
            }
            _ => false,
        };
        if !still_canonical && !moved_past {
            return Err(CheckpointError::OffOwnBranch {
                height: signed,
                block_hash: signed_hash,
            });
        }
    }
    let block = serde_json::to_vec(&OwnCosignedBlock {
        height,
        block_hash: block_hash.to_string(),
    })
    .map_err(|e| CheckpointError::Storage(e.to_string()))?;
    storage
        .write_durable_raw_batch(
            &[
                (OWN_COSIGNATURE_KEY, &height.to_le_bytes()),
                (OWN_COSIGNED_BLOCK_KEY, &block),
            ],
            &[],
        )
        .map_err(|e| CheckpointError::Storage(e.to_string()))
}

fn store_accepted(
    storage: &RocksDbStorage,
    checkpoint: &SignedCheckpoint,
) -> Result<Acceptance, CheckpointError> {
    let bytes =
        serde_json::to_vec(checkpoint).map_err(|e| CheckpointError::Storage(e.to_string()))?;
    storage
        .write_durable_raw_batch(
            &[
                (&by_height_key(checkpoint.height), &bytes),
                (LATEST_KEY, &bytes),
            ],
            &[],
        )
        .map_err(|e| CheckpointError::Storage(e.to_string()))?;
    Ok(Acceptance::Accepted)
}

/// Altura que el firmador tiene que firmar cuando la punta es `tip`, si toca.
/// Firma cada [`AUTHORITY_SIGN_INTERVAL`] bloques, siempre
/// [`AUTHORITY_CONFIRMATIONS`] por debajo de la punta.
pub fn next_height_to_sign(tip: u64, last_signed: Option<u64>) -> Option<u64> {
    let target = tip.checked_sub(AUTHORITY_CONFIRMATIONS)?;
    if target == 0 {
        return None;
    }
    match last_signed {
        Some(last) if target < last.saturating_add(AUTHORITY_SIGN_INTERVAL) => None,
        _ => Some(target),
    }
}

/// Para una autoridad de k de n: las claves firman cada una por su lado y sus
/// firmas solo se juntan si son del mismo bloque, así que todas firman las
/// mismas alturas, los múltiplos de [`COSIGNED_SIGN_INTERVAL`] (hoy, todas)
/// que quedan [`COSIGNED_CONFIRMATIONS`] por debajo de la punta. Si la punta
/// avanzó dos bloques de una vez, firma solo el más alto: ese checkpoint cubre
/// también el de abajo. `last` es la más alta ya aceptada o firmada por este
/// nodo.
pub fn aligned_height_to_sign(tip: u64, last: Option<u64>) -> Option<u64> {
    let below = tip.checked_sub(COSIGNED_CONFIRMATIONS)?;
    let target = below - below % COSIGNED_SIGN_INTERVAL;
    (target > 0 && last.map_or(true, |last| target > last)).then_some(target)
}

/// Lee la clave privada de la autoridad: 32 bytes en hex, o cifrada con la
/// contraseña de `ZOKA_AUTHORITY_PASSWORD` (`seal_key_file`).
pub fn load_signing_key(path: &Path) -> Result<SigningKey, String> {
    let seed = read_key_seed(path, SEALED_ED25519, "checkpoint authority key")?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Un archivo de clave cifrado. El formato del cifrado es el de la identidad
/// del nodo (`wallet::storage::encrypt_data`: Argon2id y AES-256-GCM).
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedKeyFile {
    schema: String,
    /// `SEALED_ED25519` o `SEALED_MLDSA`: para no tomar una mitad por la otra.
    key: String,
    encrypted_seed_hex: String,
}

/// Si el archivo de clave está cifrado. Un archivo en hex no lo está.
pub fn key_file_is_sealed(path: &Path) -> Result<bool, String> {
    let mut text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let sealed = text.trim_start().starts_with('{');
    text.zeroize();
    Ok(sealed)
}

/// Los 32 bytes secretos de un archivo de clave de la autoridad, con la
/// contraseña del entorno si está cifrado. `what` nombra la clave en los
/// errores; `kind` es la mitad que se espera.
pub(crate) fn read_key_seed(
    path: &Path,
    kind: &str,
    what: &str,
) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
    let password = std::env::var(AUTHORITY_PASSWORD_ENV)
        .ok()
        .map(zeroize::Zeroizing::new);
    read_key_seed_with(path, kind, what, password.as_ref().map(|p| p.as_str()))
}

/// Como `read_key_seed`, con la contraseña dada. Un archivo en hex se lee
/// igual que siempre y no la mira.
pub(crate) fn read_key_seed_with(
    path: &Path,
    kind: &str,
    what: &str,
    password: Option<&str>,
) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
    let mut text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {what} {}: {e}", path.display()))?;
    let result = if text.trim_start().starts_with('{') {
        if protection::is_user_protected(text.trim()) {
            protection::open_user_key(text.trim(), kind)
        } else {
            open_sealed_key(text.trim(), kind, what, password)
        }
    } else {
        let decoded = hex::decode(text.trim());
        decoded
            .map_err(|_| format!("{what} is not hex"))
            .and_then(|mut bytes| {
                let seed = <[u8; 32]>::try_from(bytes.as_slice())
                    .map(zeroize::Zeroizing::new)
                    .map_err(|_| format!("{what} must be 32 bytes"));
                bytes.zeroize();
                seed
            })
    };
    text.zeroize();
    result
}

fn open_sealed_key(
    text: &str,
    kind: &str,
    what: &str,
    password: Option<&str>,
) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
    let file: SealedKeyFile = serde_json::from_str(text)
        .map_err(|_| format!("{what} is neither hex nor an encrypted key file"))?;
    if file.schema != SEALED_KEY_SCHEMA {
        return Err(format!("{what}: unknown encrypted key format"));
    }
    if file.key != kind {
        return Err(format!(
            "{what}: this file holds the {} half of the authority key",
            file.key
        ));
    }
    let password = password
        .filter(|p| !p.is_empty())
        .ok_or_else(|| format!("{what} is encrypted: set {AUTHORITY_PASSWORD_ENV}"))?;
    let encrypted = hex::decode(&file.encrypted_seed_hex)
        .map_err(|_| format!("{what}: damaged encrypted key file"))?;
    // Ocho bytes de marca, sal de 16, nonce de 12, la semilla de 32 y la
    // etiqueta GCM de 16. `decrypt_data` también lee un formato viejo sin
    // autenticar: acá no se llega a él.
    if encrypted.len() != 84 || !encrypted.starts_with(b"ZOKAENC1") {
        return Err(format!("{what}: damaged encrypted key file"));
    }
    let plain = zeroize::Zeroizing::new(
        crate::wallet::storage::decrypt_data(&encrypted, password)
            .map_err(|_| format!("{what}: wrong password or damaged file"))?,
    );
    <[u8; 32]>::try_from(plain.as_slice())
        .map(zeroize::Zeroizing::new)
        .map_err(|_| format!("{what} must be 32 bytes"))
}

/// Cifra en su lugar un archivo de clave que está en hex. Devuelve la ruta
/// de la copia en claro que deja al lado (`PLAIN_BACKUP_SUFFIX`).
///
/// Perder esta clave obliga a sacar binarios nuevos, así que no se borra
/// nada: el archivo cifrado se escribe aparte, se vuelve a leer con la
/// contraseña y recién entonces ocupa el lugar del original, que queda con
/// otro nombre. Esa copia en claro la borra quien cifró, cuando haya visto al
/// nodo firmar con el archivo nuevo.
pub fn seal_key_file(path: &Path, kind: &str, what: &str, password: &str) -> Result<std::path::PathBuf, String> {
    if password.is_empty() {
        return Err(format!("{AUTHORITY_PASSWORD_ENV} cannot be empty"));
    }
    if key_file_is_sealed(path)? {
        return Err(format!("{} is already encrypted", path.display()));
    }
    let seed = read_key_seed_with(path, kind, what, None)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    let backup = path.with_file_name(format!("{name}{PLAIN_BACKUP_SUFFIX}"));
    let staged = path.with_file_name(format!("{name}.encrypting"));
    if backup.exists() || staged.exists() {
        return Err(format!(
            "{} or {} already exists; nothing was changed",
            backup.display(),
            staged.display()
        ));
    }
    let encrypted = crate::wallet::storage::encrypt_data(seed.as_ref(), password)
        .map_err(|e| format!("cannot encrypt {what}: {e}"))?;
    let file = SealedKeyFile {
        schema: SEALED_KEY_SCHEMA.into(),
        key: kind.into(),
        encrypted_seed_hex: hex::encode(encrypted),
    };
    let json = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .and_then(|mut out| {
            std::io::Write::write_all(&mut out, &json)?;
            out.sync_all()
        })
        .map_err(|e| format!("cannot write {}: {e}", staged.display()))?;
    // Lo que quedó en el disco tiene que abrir la misma semilla.
    let reread = read_key_seed_with(&staged, kind, what, Some(password));
    if reread.as_ref().map(|s| **s == *seed).unwrap_or(false) {
        std::fs::rename(path, &backup)
            .map_err(|e| format!("cannot move {} aside: {e}; nothing was changed", path.display()))?;
        if let Err(e) = std::fs::rename(&staged, path) {
            // Volver a como estaba: la clave en claro en su lugar.
            let restored = std::fs::rename(&backup, path);
            return Err(format!(
                "cannot put the encrypted key in place: {e}; the original key is {}",
                if restored.is_ok() {
                    "back in place".to_string()
                } else {
                    format!("at {}", backup.display())
                }
            ));
        }
        Ok(backup)
    } else {
        Err(format!(
            "the encrypted copy at {} does not read back; the original key was not touched",
            staged.display()
        ))
    }
}

/// Crea una clave nueva en `path` y devuelve la pública en hex. No
/// sobrescribe: si el archivo existe es la clave del equipo y perderla
/// obligaría a sacar binarios nuevos.
pub fn generate_signing_key(path: &Path) -> Result<String, String> {
    if path.exists() {
        return Err(format!(
            "{} already exists; refusing to overwrite the checkpoint authority key",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(parent).map_err(|e| e.to_string())?;
    }
    let mut seed = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut seed);
    let key = SigningKey::from_bytes(&seed);
    seed.zeroize();
    let mut secret_hex = hex::encode(key.to_bytes());
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, secret_hex.as_bytes()));
    secret_hex.zeroize();
    written.map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(hex::encode(key.verifying_key().to_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAIN: &str = "zoka-test-checkpoints";

    /// A key of the mainnet's authority file is found in its first set, among
    /// the others and in a rotation, by either half and in any case; a
    /// rehearsal key, an empty half or a file for another chain is not.
    #[test]
    fn the_mainnet_file_lists_its_keys_in_every_set() {
        let half = |byte: u8, len: usize| hex::encode(vec![byte; len]);
        let file = serde_json::json!({
            "schema": AUTHORITY_FILE_SCHEMA,
            "chain_id": crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID,
            "threshold": 2,
            "keys": [
                {"label": "a", "ed25519": half(1, 32), "mldsa65": half(2, 1952)},
                {"label": "b", "ed25519": half(3, 32), "mldsa65": half(4, 1952)},
            ],
            "rotations": [{
                "from_height": 100,
                "threshold": 2,
                "keys": [{"label": "c", "ed25519": half(5, 32), "mldsa65": half(6, 1952)}],
            }],
        })
        .to_string();
        for (ed, ml) in [(1, 0), (0, 2), (3, 0), (0, 4), (5, 0), (0, 6)] {
            let ed = if ed == 0 { half(9, 32) } else { half(ed, 32) };
            let ml = if ml == 0 { half(9, 1952) } else { half(ml, 1952) };
            assert!(authority_file_lists(&file, &ed, &ml));
            assert!(authority_file_lists(&file, &ed.to_uppercase(), &ml.to_uppercase()));
        }
        assert!(!authority_file_lists(&file, &half(9, 32), &half(9, 1952)));
        assert!(!authority_file_lists(&file, "", ""));
        let other_chain = file.replace(crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID, CHAIN);
        assert!(!authority_file_lists(&other_chain, &half(1, 32), &half(2, 1952)));
        // Until the ceremony the compiled file has no keys.
        if !MAINNET_AUTHORITY_FILE.contains("\"label\"") {
            assert!(!compiled_mainnet_lists(&half(1, 32), &half(2, 1952)));
        }
    }

    /// The authority variables are for local networks and the mainnet
    /// rehearsal: once the mainnet genesis is in the binary, they no longer
    /// reach the mainnet. The testnet keeps the behavior it had.
    #[test]
    fn the_launched_mainnet_ignores_the_authority_variables() {
        use crate::economics::{
            QUANTIC_PQ_MAINNET_CHAIN_ID, QUANTIC_PQ_MAINNET_GENESIS, QUANTIC_PQ_TESTNET_CHAIN_ID,
        };
        assert!(authority_env_allowed(QUANTIC_PQ_TESTNET_CHAIN_ID));
        assert!(authority_env_allowed(CHAIN));
        assert_eq!(
            authority_env_allowed(QUANTIC_PQ_MAINNET_CHAIN_ID),
            QUANTIC_PQ_MAINNET_GENESIS.is_none()
        );
        if QUANTIC_PQ_MAINNET_GENESIS.is_some() {
            let stranger = hex::encode(key(77).verifying_key().to_bytes());
            std::env::set_var(AUTHORITY_PUBKEY_ENV, &stranger);
            let mainnet = authority_key_for_chain(QUANTIC_PQ_MAINNET_CHAIN_ID)
                .map(|k| hex::encode(k.to_bytes()));
            let testnet = authority_key_for_chain(QUANTIC_PQ_TESTNET_CHAIN_ID)
                .map(|k| hex::encode(k.to_bytes()));
            std::env::remove_var(AUTHORITY_PUBKEY_ENV);
            assert_ne!(mainnet.as_deref(), Some(stranger.as_str()));
            assert_eq!(testnet.as_deref(), Some(stranger.as_str()));
        }
    }

    fn key(byte: u8) -> SigningKey {
        SigningKey::from_bytes(&[byte; 32])
    }

    fn hash(byte: char) -> String {
        std::iter::repeat(byte).take(64).collect()
    }

    /// The database of a node whose tip is block [`TIP`]: partial signatures
    /// are kept up to `MAX_PARTIAL_LEAD` above it.
    fn storage() -> (RocksDbStorage, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let storage = RocksDbStorage::new(dir.path().to_str().unwrap()).unwrap();
        storage.set_chain_height(TIP).unwrap();
        (storage, dir)
    }

    const TIP: u64 = 1_000;

    #[test]
    fn una_firma_valida_se_verifica_y_una_alterada_no() {
        let k = key(1);
        let cp = SignedCheckpoint::sign(&k, CHAIN, 100, &hash('a'));
        cp.verify(&k.verifying_key().into()).unwrap();

        let mut otra_altura = cp.clone();
        otra_altura.height = 101;
        assert_eq!(otra_altura.verify(&k.verifying_key().into()), Err(CheckpointError::BadSignature));

        let mut otro_hash = cp.clone();
        otro_hash.block_hash = hash('b');
        assert_eq!(otro_hash.verify(&k.verifying_key().into()), Err(CheckpointError::BadSignature));

        let mut otra_cadena = cp.clone();
        otra_cadena.chain_id = "zoka-otra".to_string();
        assert_eq!(otra_cadena.verify(&k.verifying_key().into()), Err(CheckpointError::BadSignature));

        assert_eq!(cp.verify(&key(2).verifying_key().into()), Err(CheckpointError::BadSignature));
    }

    #[test]
    fn la_forma_se_revisa_antes_de_la_firma() {
        let k = key(1);
        let mut cp = SignedCheckpoint::sign(&k, CHAIN, 100, &hash('a'));
        cp.version = 4;
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Version(4)));
        // Una v1 con el número de la 3: la 3 no lleva `signature`.
        cp.version = 3;
        #[cfg(feature = "pq-experimental")]
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Malformed("signature")));
        #[cfg(not(feature = "pq-experimental"))]
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Version(3)));
        cp.version = 2;
        // Una versión 2 sin la mitad ML-DSA está mal formada (o, sin X-Wing ni
        // ML-DSA en la build, es una versión que no se entiende).
        #[cfg(feature = "pq-experimental")]
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Malformed("mldsa_signature")));
        #[cfg(not(feature = "pq-experimental"))]
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Version(2)));
        let mut cp = SignedCheckpoint::sign(&k, CHAIN, 100, &hash('a'));
        cp.mldsa_signature = Some("00".repeat(10));
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Malformed("mldsa_signature")));
        let mut cp = SignedCheckpoint::sign(&k, CHAIN, 100, "ABC");
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Malformed("block_hash")));
        cp = SignedCheckpoint::sign(&k, CHAIN, 0, &hash('a'));
        assert_eq!(cp.validate_shape(), Err(CheckpointError::Malformed("height")));
    }

    #[test]
    fn aceptacion_monotona_con_conflictos_y_otra_cadena() {
        let (storage, _dir) = storage();
        let k = key(3);
        let pk: AuthorityKeys = k.verifying_key().into();

        let cp100 = SignedCheckpoint::sign(&k, CHAIN, 100, &hash('a'));
        assert_eq!(accept_signed_checkpoint(&storage, CHAIN, &cp100, &pk), Ok(Acceptance::Accepted));
        assert_eq!(accept_signed_checkpoint(&storage, CHAIN, &cp100, &pk), Ok(Acceptance::AlreadyKnown));

        let cp130 = SignedCheckpoint::sign(&k, CHAIN, 130, &hash('b'));
        assert_eq!(accept_signed_checkpoint(&storage, CHAIN, &cp130, &pk), Ok(Acceptance::Accepted));
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap(), cp130);

        // Uno viejo que ya estaba sigue siendo conocido; uno viejo nuevo es viejo.
        assert_eq!(accept_signed_checkpoint(&storage, CHAIN, &cp100, &pk), Ok(Acceptance::AlreadyKnown));
        let cp110 = SignedCheckpoint::sign(&k, CHAIN, 110, &hash('c'));
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &cp110, &pk),
            Err(CheckpointError::Stale { latest: 130, received: 110 })
        ));

        // La misma altura con otro hash: se conserva el primero.
        let conflicto = SignedCheckpoint::sign(&k, CHAIN, 130, &hash('d'));
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &conflicto, &pk),
            Err(CheckpointError::Conflict { height: 130, .. })
        ));
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap(), cp130);

        // Otra cadena u otra clave no entran.
        let ajeno = SignedCheckpoint::sign(&k, "zoka-otra", 200, &hash('e'));
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &ajeno, &pk),
            Err(CheckpointError::WrongChain { .. })
        ));
        let falsificado = SignedCheckpoint::sign(&key(4), CHAIN, 200, &hash('e'));
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &falsificado, &pk),
            Err(CheckpointError::BadSignature)
        );
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap(), cp130);
    }

    #[test]
    fn el_firmador_firma_cada_intervalo_por_debajo_de_la_punta() {
        assert_eq!(next_height_to_sign(5, None), None);
        assert_eq!(next_height_to_sign(6, None), None);
        assert_eq!(next_height_to_sign(100, None), Some(94));
        assert_eq!(next_height_to_sign(100, Some(94)), None);
        assert_eq!(next_height_to_sign(123, Some(94)), None);
        assert_eq!(next_height_to_sign(130, Some(94)), Some(124));
    }

    #[test]
    fn viaja_por_la_red_y_se_sigue_verificando() {
        let k = key(6);
        let cp = SignedCheckpoint::sign(&k, CHAIN, 300, &hash('f'));
        let bytes = crate::network::message::ZokaMessage::SignedCheckpoint(cp.clone())
            .to_bytes()
            .unwrap();
        match crate::network::message::ZokaMessage::from_bytes(&bytes).unwrap() {
            crate::network::message::ZokaMessage::SignedCheckpoint(recibido) => {
                assert_eq!(recibido, cp);
                recibido.verify(&k.verifying_key().into()).unwrap();
            }
            otro => panic!("variante inesperada: {otro:?}"),
        }
    }

    #[test]
    fn la_clave_se_crea_una_vez_y_se_vuelve_a_leer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(AUTHORITY_KEY_FILE);
        let public = generate_signing_key(&path).unwrap();
        assert!(generate_signing_key(&path).is_err(), "no sobrescribe");
        let leida = load_signing_key(&path).unwrap();
        assert_eq!(hex::encode(leida.verifying_key().to_bytes()), public);
        assert_eq!(parse_public_key(&public), Some(leida.verifying_key()));
    }

    #[test]
    fn una_clave_cifrada_se_lee_con_su_contrasena_y_solo_con_ella() {
        const QUE: &str = "checkpoint authority key";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(AUTHORITY_KEY_FILE);
        let public = generate_signing_key(&path).unwrap();
        let en_hex = std::fs::read_to_string(&path).unwrap();
        let semilla = read_key_seed_with(&path, SEALED_ED25519, QUE, None).unwrap();
        // En hex se lee como siempre: la contraseña ni se mira.
        let igual = read_key_seed_with(&path, SEALED_ED25519, QUE, Some("x")).unwrap();
        assert_eq!(*igual, *semilla);
        assert!(!key_file_is_sealed(&path).unwrap());
        // Una contraseña vacía no cifra nada.
        assert!(seal_key_file(&path, SEALED_ED25519, QUE, "").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), en_hex);

        let copia = seal_key_file(&path, SEALED_ED25519, QUE, "frase larga").unwrap();
        // La clave en claro quedó al lado, intacta, y ya no está en el archivo.
        assert_eq!(std::fs::read_to_string(&copia).unwrap(), en_hex);
        assert!(copia.to_string_lossy().ends_with(PLAIN_BACKUP_SUFFIX));
        assert!(key_file_is_sealed(&path).unwrap());
        let cifrado = std::fs::read_to_string(&path).unwrap();
        assert!(!cifrado.contains(en_hex.trim()));
        let abierta = read_key_seed_with(&path, SEALED_ED25519, QUE, Some("frase larga")).unwrap();
        assert_eq!(*abierta, *semilla);
        assert_eq!(
            hex::encode(SigningKey::from_bytes(&abierta).verifying_key().to_bytes()),
            public
        );

        // Sin contraseña, con otra o tomada por la otra mitad, no abre.
        let sin = read_key_seed_with(&path, SEALED_ED25519, QUE, None).unwrap_err();
        assert!(sin.contains(AUTHORITY_PASSWORD_ENV), "{sin}");
        let otra = read_key_seed_with(&path, SEALED_ED25519, QUE, Some("otra frase")).unwrap_err();
        assert!(otra.contains("wrong password"), "{otra}");
        let mitad = read_key_seed_with(&path, SEALED_MLDSA, QUE, Some("frase larga")).unwrap_err();
        assert!(mitad.contains("half"), "{mitad}");
        // No se cifra dos veces.
        assert!(seal_key_file(&path, SEALED_ED25519, QUE, "frase larga").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), cifrado);

        // Un solo dígito cambiado y el cifrado autenticado lo nota.
        let mut archivo: serde_json::Value = serde_json::from_str(&cifrado).unwrap();
        let hexa = archivo["encrypted_seed_hex"].as_str().unwrap().to_string();
        let ultimo = if hexa.ends_with('0') { '1' } else { '0' };
        archivo["encrypted_seed_hex"] = format!("{}{ultimo}", &hexa[..hexa.len() - 1]).into();
        std::fs::write(&path, serde_json::to_vec(&archivo).unwrap()).unwrap();
        let roto = read_key_seed_with(&path, SEALED_ED25519, QUE, Some("frase larga")).unwrap_err();
        assert!(roto.contains("damaged"), "{roto}");
        // Ni un archivo cortado cae a otro formato.
        archivo["encrypted_seed_hex"] = hexa[..hexa.len() - 2].into();
        std::fs::write(&path, serde_json::to_vec(&archivo).unwrap()).unwrap();
        assert!(read_key_seed_with(&path, SEALED_ED25519, QUE, Some("frase larga")).is_err());
    }

    #[test]
    fn cifrar_no_pisa_una_copia_en_claro_que_ya_existe() {
        const QUE: &str = "checkpoint authority key";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(AUTHORITY_KEY_FILE);
        generate_signing_key(&path).unwrap();
        let en_hex = std::fs::read_to_string(&path).unwrap();
        let copia = dir
            .path()
            .join(format!("{AUTHORITY_KEY_FILE}{PLAIN_BACKUP_SUFFIX}"));
        std::fs::write(&copia, "otra cosa").unwrap();
        let error = seal_key_file(&path, SEALED_ED25519, QUE, "frase larga").unwrap_err();
        assert!(error.contains("nothing was changed"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), en_hex);
        assert_eq!(std::fs::read_to_string(&copia).unwrap(), "otra cosa");
    }

    #[cfg(feature = "pq-experimental")]
    fn hybrid(byte: u8) -> crate::hybrid_signature::HybridSigningKey {
        crate::hybrid_signature::HybridSigningKey::from_parts(key(byte), &[byte ^ 0x33; 32]).unwrap()
    }

    #[cfg(feature = "pq-experimental")]
    fn hybrid_authority(byte: u8) -> AuthorityKeys {
        let public = hybrid(byte).verifying_key();
        AuthorityKeys::hybrid_key(*public.ed25519(), public.mldsa().clone())
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn quantic_no_tiene_autoridad_sin_la_mitad_ml_dsa() {
        use crate::economics::{MAINNET_CHAIN_ID, QUANTIC_MAINNET_CHAIN_ID, QUANTIC_TESTNET_CHAIN_ID};
        let solo_ed25519 = AuthorityKeys::ed25519_only(key(1).verifying_key());
        for quantic in [QUANTIC_MAINNET_CHAIN_ID, QUANTIC_TESTNET_CHAIN_ID] {
            assert!(authority_policy(quantic, solo_ed25519.clone()).is_none(), "{quantic}");
            let hibrida = authority_policy(quantic, hybrid_authority(2)).expect("hybrid authority");
            assert!(hibrida.requires_hybrid());
            // Y entonces solo vale la versión 2: un checkpoint de solo Ed25519 no.
            let v1 = SignedCheckpoint::sign(&key(2), quantic, 30, &hash('a'));
            assert!(v1.verify(&hibrida).is_err());
            SignedCheckpoint::sign_hybrid(&hybrid(2), quantic, 30, &hash('a'))
                .verify(&hibrida)
                .unwrap();
        }
        // Zenith sigue aceptando la clave de solo Ed25519 hasta que se compile su ML-DSA.
        assert!(authority_policy(MAINNET_CHAIN_ID, solo_ed25519).is_some());
    }

    /// Atacante cuántico simulado (docs/QUANTIC-INVENTARIO-CRIPTOGRAFICO.md):
    /// con Shor saca la clave Ed25519 de la autoridad de su pública. Arma una
    /// clave híbrida con esa mitad verdadera y una ML-DSA propia, y firma un
    /// checkpoint que a él le conviene. Ningún nodo de Quantic lo acepta.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn un_atacante_cuantico_con_la_clave_ed25519_no_mueve_los_checkpoints_de_quantic() {
        use crate::economics::{QUANTIC_MAINNET_CHAIN_ID, QUANTIC_TESTNET_CHAIN_ID};
        let robada = key(2);
        let atacante =
            crate::hybrid_signature::HybridSigningKey::from_parts(robada.clone(), &[0xee; 32]).unwrap();
        for quantic in [QUANTIC_MAINNET_CHAIN_ID, QUANTIC_TESTNET_CHAIN_ID] {
            let autoridad = authority_policy(quantic, hybrid_authority(2)).expect("hybrid authority");
            let (storage, _dir) = storage();
            let v2 = SignedCheckpoint::sign_hybrid(&atacante, quantic, 40, &hash('e'));
            assert_eq!(v2.verify(&autoridad), Err(CheckpointError::BadSignature), "{quantic}");
            assert_eq!(
                accept_signed_checkpoint(&storage, quantic, &v2, &autoridad),
                Err(CheckpointError::BadSignature)
            );
            let v1 = SignedCheckpoint::sign(&robada, quantic, 40, &hash('e'));
            assert_eq!(v1.verify(&autoridad), Err(CheckpointError::HybridRequired), "{quantic}");
            assert_eq!(latest_signed_checkpoint(&storage).unwrap(), None);
        }
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn un_checkpoint_hibrido_exige_las_dos_firmas() {
        let k = hybrid(7);
        let authority = hybrid_authority(7);
        let cp = SignedCheckpoint::sign_hybrid(&k, CHAIN, 120, &hash('a'));
        assert_eq!(cp.version, SIGNED_CHECKPOINT_HYBRID_VERSION);
        cp.verify(&authority).unwrap();

        // Alterar cualquiera de las dos mitades, o lo firmado, lo invalida.
        let mut ed = cp.clone();
        ed.signature = SignedCheckpoint::sign(&key(7), CHAIN, 120, &hash('a')).signature;
        assert_eq!(ed.verify(&authority), Err(CheckpointError::BadSignature));
        let mut ml = cp.clone();
        ml.mldsa_signature = SignedCheckpoint::sign_hybrid(&hybrid(8), CHAIN, 120, &hash('a')).mldsa_signature;
        assert_eq!(ml.verify(&authority), Err(CheckpointError::BadSignature));
        let mut altura = cp.clone();
        altura.height = 121;
        assert_eq!(altura.verify(&authority), Err(CheckpointError::BadSignature));

        // La firma Ed25519 de un v2 no sirve como v1: el dominio es otro.
        let mut como_v1 = cp.clone();
        como_v1.version = SIGNED_CHECKPOINT_VERSION;
        como_v1.mldsa_signature = None;
        assert_eq!(
            como_v1.verify(&key(7).verifying_key().into()),
            Err(CheckpointError::BadSignature)
        );
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn con_la_clave_ml_dsa_compilada_ya_no_vale_la_version_1() {
        let k = hybrid(9);
        let v1 = SignedCheckpoint::sign(k.ed25519(), CHAIN, 150, &hash('b'));
        // Un nodo que conoce la mitad ML-DSA rechaza la v1 aunque la firma Ed25519 sea buena...
        assert_eq!(v1.verify(&hybrid_authority(9)), Err(CheckpointError::HybridRequired));
        // ...y uno que no la conoce no puede verificar una v2.
        let v2 = SignedCheckpoint::sign_hybrid(&k, CHAIN, 150, &hash('b'));
        assert_eq!(
            v2.verify(&k.ed25519().verifying_key().into()),
            Err(CheckpointError::NoHybridAuthority)
        );
        v1.verify(&k.ed25519().verifying_key().into()).unwrap();
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn el_firmador_publica_las_dos_versiones_mientras_haya_nodos_viejos() {
        let authority = hybrid_authority(5);
        let signer = CheckpointSigner {
            ed25519: key(5),
            hybrid: Some(hybrid(5)),
            cosigner: None,
            legacy_v1: true,
        };
        let all = signer.sign_all(&authority, CHAIN, 180, &hash('c'));
        assert_eq!(all.len(), 2);
        // Primero la que acepta la política de la cadena: la que guarda el nodo.
        assert_eq!(all[0].version, SIGNED_CHECKPOINT_HYBRID_VERSION);
        all[0].verify(&authority).unwrap();
        all[1].verify(&key(5).verifying_key().into()).unwrap();
        // Una cadena nueva, sin nodos viejos: solo la híbrida.
        let quantic = CheckpointSigner {
            legacy_v1: false,
            ..signer
        };
        let only = quantic.sign_all(&authority, CHAIN, 180, &hash('c'));
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].version, SIGNED_CHECKPOINT_HYBRID_VERSION);
        // Sin la clave ML-DSA en la cadena: la v1 primero.
        let v1_first = CheckpointSigner::ed25519_only(key(5)).sign_all(&key(5).verifying_key().into(), CHAIN, 180, &hash('c'));
        assert_eq!(v1_first.len(), 1);
        assert_eq!(v1_first[0].version, SIGNED_CHECKPOINT_VERSION);
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn un_hibrido_viaja_por_la_red_y_un_nodo_viejo_lo_ignora_sin_romperse() {
        let k = hybrid(6);
        let cp = SignedCheckpoint::sign_hybrid(&k, CHAIN, 300, &hash('f'));
        let bytes = crate::network::message::ZokaMessage::SignedCheckpoint(cp.clone())
            .to_bytes()
            .unwrap();
        // Lo que ve un nodo de antes de la etapa 6: el mismo JSON sin el campo nuevo.
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(value["SignedCheckpoint"]["mldsa_signature"].is_string());
        match crate::network::message::ZokaMessage::from_bytes(&bytes).unwrap() {
            crate::network::message::ZokaMessage::SignedCheckpoint(recibido) => {
                assert_eq!(recibido, cp);
                recibido.verify(&hybrid_authority(6)).unwrap();
            }
            otro => panic!("variante inesperada: {otro:?}"),
        }
        // Un v1 sigue serializándose exactamente como antes (sin el campo).
        let v1 = SignedCheckpoint::sign(&key(6), CHAIN, 300, &hash('f'));
        let json = serde_json::to_string(&v1).unwrap();
        assert!(!json.contains("mldsa_signature"));
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn la_compatibilidad_se_guarda_aparte() {
        let (storage, _dir) = storage();
        assert_eq!(latest_compat_checkpoint(&storage).unwrap(), None);
        let v1 = SignedCheckpoint::sign(&key(2), CHAIN, 60, &hash('a'));
        store_compat_checkpoint(&storage, &v1).unwrap();
        assert_eq!(latest_compat_checkpoint(&storage).unwrap(), Some(v1));
        assert_eq!(latest_signed_checkpoint(&storage).unwrap(), None);
    }

    /// Las claves 11, 12 y 13, dos de tres.
    #[cfg(feature = "pq-experimental")]
    fn two_of_three() -> AuthorityKeys {
        let keys = [11, 12, 13].map(|byte| hybrid(byte).verifying_key()).to_vec();
        AuthorityKeys::cosigned(Cosigners::new(keys, 2).unwrap())
    }

    #[cfg(feature = "pq-experimental")]
    fn cosign(byte: u8, signer: u8, height: u64, block: char) -> SignedCheckpoint {
        SignedCheckpoint::cosign(&hybrid(byte), signer, CHAIN, height, &hash(block))
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn dos_de_tres_firmas_hacen_el_checkpoint_y_una_sola_no() {
        let authority = two_of_three();
        let (storage, _dir) = storage();
        let first = cosign(11, 0, 60, 'a');
        assert_eq!(
            first.verify(&authority),
            Err(CheckpointError::Incomplete { have: 1, need: 2 })
        );
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &first, &authority),
            Ok(Acceptance::Partial)
        );
        assert_eq!(latest_signed_checkpoint(&storage).unwrap(), None);
        // La misma firma otra vez no suma nada.
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &first, &authority),
            Ok(Acceptance::AlreadyKnown)
        );
        assert_eq!(partial_checkpoints(&storage).unwrap(), vec![first.clone()]);

        // La tercera clave sobre el mismo bloque completa el checkpoint, y el
        // vigente lleva las dos firmas en orden de clave.
        let third = cosign(13, 2, 60, 'a');
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &third, &authority),
            Ok(Acceptance::Accepted)
        );
        let latest = latest_signed_checkpoint(&storage).unwrap().unwrap();
        assert_eq!(latest.signers().collect::<Vec<_>>(), vec![0, 2]);
        latest.verify(&authority).unwrap();
        assert!(partial_checkpoints(&storage).unwrap().is_empty());
        // Así viaja: un nodo que lo recibe entero lo acepta de una vez.
        let json = serde_json::to_string(&latest).unwrap();
        assert!(!json.contains("\"signature\"") && !json.contains("mldsa_signature"));
        let (other, _dir2) = super::tests::storage();
        let travelled: SignedCheckpoint = serde_json::from_str(&json).unwrap();
        assert_eq!(
            accept_signed_checkpoint(&other, CHAIN, &travelled, &authority),
            Ok(Acceptance::Accepted)
        );
        // La segunda clave, tarde: ya se conoce.
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &cosign(12, 1, 60, 'a'), &authority),
            Ok(Acceptance::AlreadyKnown)
        );
        // Dos claves sobre otro bloque a la misma altura: conflicto.
        let mut fork = cosign(11, 0, 60, 'b');
        assert!(fork.merge(&cosign(12, 1, 60, 'b')));
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &fork, &authority),
            Err(CheckpointError::Conflict { .. })
        ));
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn una_clave_ajena_repetida_o_mal_numerada_no_cuenta() {
        let authority = two_of_three();
        let (storage, _dir) = storage();
        // Una clave que no es de la autoridad, con el número de una que sí.
        let mut outsider = cosign(11, 0, 60, 'a');
        outsider.cosignatures.push(cosign(99, 1, 60, 'a').cosignatures.remove(0));
        assert_eq!(outsider.verify(&authority), Err(CheckpointError::BadSignature));
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &outsider, &authority),
            Err(CheckpointError::BadSignature)
        );
        // La misma clave dos veces no son dos firmas.
        let mut twice = cosign(11, 0, 60, 'a');
        twice.cosignatures.push(cosign(11, 0, 60, 'a').cosignatures.remove(0));
        assert_eq!(twice.verify(&authority), Err(CheckpointError::Malformed("cosignatures")));
        // Ni fuera de orden, ni con un número que no existe.
        let mut unordered = cosign(12, 1, 60, 'a');
        unordered.cosignatures.push(cosign(11, 0, 60, 'a').cosignatures.remove(0));
        assert_eq!(
            unordered.verify(&authority),
            Err(CheckpointError::Malformed("cosignatures"))
        );
        assert_eq!(
            cosign(11, 3, 60, 'a').verify(&authority),
            Err(CheckpointError::Malformed("signer"))
        );
        // La firma de la clave 0 no sirve como la de la 1.
        assert_eq!(
            cosign(11, 1, 60, 'a').verify(&authority),
            Err(CheckpointError::BadSignature)
        );
        // Nada de esto quedó guardado.
        assert!(partial_checkpoints(&storage).unwrap().is_empty());
        // Ni una clave repetida en el conjunto, ni un umbral imposible.
        let same = vec![hybrid(11).verifying_key(), hybrid(11).verifying_key()];
        assert!(Cosigners::new(same, 1).is_none());
        let keys = [11, 12].map(|byte| hybrid(byte).verifying_key()).to_vec();
        assert!(Cosigners::new(keys.clone(), 0).is_none());
        assert!(Cosigners::new(keys, 3).is_none());
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn cada_autoridad_acepta_solo_su_version() {
        let cosigned = two_of_three();
        let single = hybrid_authority(11);
        let v2 = SignedCheckpoint::sign_hybrid(&hybrid(11), CHAIN, 60, &hash('a'));
        assert_eq!(v2.verify(&cosigned), Err(CheckpointError::CosignedRequired));
        let mut both = cosign(11, 0, 60, 'a');
        assert!(both.merge(&cosign(12, 1, 60, 'a')));
        both.verify(&cosigned).unwrap();
        assert_eq!(both.verify(&single), Err(CheckpointError::NotCosigned));
        // Con uno de uno, una sola firma de la versión 3 alcanza.
        let one = AuthorityKeys::cosigned(
            Cosigners::new(vec![hybrid(11).verifying_key()], 1).unwrap(),
        );
        cosign(11, 0, 60, 'a').verify(&one).unwrap();
        // La versión 3 no lleva los campos de la 2.
        let mut mixed = cosign(11, 0, 60, 'a');
        mixed.mldsa_signature = v2.mldsa_signature.clone();
        assert_eq!(mixed.verify(&one), Err(CheckpointError::Malformed("mldsa_signature")));
        let mut mixed = cosign(11, 0, 60, 'a');
        mixed.signature = v2.signature.clone();
        assert_eq!(mixed.verify(&one), Err(CheckpointError::Malformed("signature")));
        let mut mixed = v2.clone();
        mixed.cosignatures = cosign(11, 0, 60, 'a').cosignatures;
        assert_eq!(mixed.verify(&single), Err(CheckpointError::Malformed("cosignatures")));
        // Y el miembro de cada clave.
        assert_eq!(cosigned.member(&hybrid(13).verifying_key()), Some(2));
        assert_eq!(cosigned.member(&hybrid(14).verifying_key()), None);
        assert_eq!(single.member(&hybrid(11).verifying_key()), Some(0));
        assert_eq!(single.member(&hybrid(12).verifying_key()), None);
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn las_parciales_guardadas_son_pocas_y_las_mas_altas() {
        let authority = two_of_three();
        let (storage, _dir) = storage();
        for step in 1..=(MAX_PARTIALS as u64 + 3) {
            assert_eq!(
                accept_signed_checkpoint(&storage, CHAIN, &cosign(11, 0, step * 30, 'a'), &authority),
                Ok(Acceptance::Partial)
            );
        }
        let held = partial_checkpoints(&storage).unwrap();
        assert_eq!(held.len(), MAX_PARTIALS);
        assert_eq!(held[0].height, (MAX_PARTIALS as u64 + 3) * 30);
        assert_eq!(held.last().unwrap().height, 4 * 30);
        // Completar una altura descarta las parciales de abajo y las viejas
        // dejan de entrar.
        accept_signed_checkpoint(&storage, CHAIN, &cosign(12, 1, 6 * 30, 'a'), &authority).unwrap();
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap().height, 180);
        assert!(partial_checkpoints(&storage).unwrap().iter().all(|p| p.height > 180));
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &cosign(12, 1, 150, 'a'), &authority),
            Err(CheckpointError::Stale { .. })
        ));
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn por_altura_quedan_el_vigente_y_los_multiplos_de_30() {
        let authority = two_of_three();
        let (storage, _dir) = storage();
        let complete = |height: u64| {
            let mut checkpoint = cosign(11, 0, height, 'a');
            assert!(checkpoint.merge(&cosign(12, 1, height, 'a')));
            checkpoint
        };
        for height in 58..=62 {
            assert_eq!(
                accept_signed_checkpoint(&storage, CHAIN, &complete(height), &authority),
                Ok(Acceptance::Accepted)
            );
        }
        let kept = |height: u64| read(&storage, &by_height_key(height)).unwrap().is_some();
        assert_eq!(
            (58..=62).map(kept).collect::<Vec<_>>(),
            vec![false, false, true, false, true]
        );
        assert_eq!(
            latest_signed_checkpoint(&storage).unwrap().unwrap().height,
            62
        );
        // El vigente y el múltiplo de 30 se siguen reconociendo; uno que ya no
        // está guardado es viejo, como cualquiera más bajo que el vigente.
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &complete(62), &authority),
            Ok(Acceptance::AlreadyKnown)
        );
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &complete(60), &authority),
            Ok(Acceptance::AlreadyKnown)
        );
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &complete(61), &authority),
            Err(CheckpointError::Stale { .. })
        ));
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn la_altura_firmada_sobrevive_al_reinicio_y_no_retrocede() {
        let (storage, dir) = storage();
        for height in 32..=34 {
            storage.set_block_hash_at_height(height, &hash('a')).unwrap();
        }
        record_own_cosignature(&storage, 33, &hash('a')).unwrap();
        drop(storage);
        let storage = RocksDbStorage::new(dir.path()).unwrap();
        assert_eq!(last_own_cosignature(&storage).unwrap(), Some(33));
        for height in [32, 33] {
            assert!(record_own_cosignature(&storage, height, &hash('a')).is_err());
        }
        assert_eq!(last_own_cosignature(&storage).unwrap(), Some(33));
        record_own_cosignature(&storage, 34, &hash('a')).unwrap();
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn la_firma_vieja_tardia_completa_la_parcial_y_la_nueva_sigue() {
        let authority = two_of_three();
        let (storage, dir) = storage();
        // La clave nueva firma 30 en la punta 33, luego 31..33. La vieja
        // recién firma 30 en la punta 36, con seis bloques encima.
        for height in 30..=33 {
            assert_eq!(
                accept_signed_checkpoint(&storage, CHAIN, &cosign(11, 0, height, 'a'), &authority),
                Ok(Acceptance::Partial)
            );
        }
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &cosign(12, 1, 30, 'a'), &authority),
            Ok(Acceptance::Accepted)
        );
        assert_eq!(partial_checkpoints(&storage).unwrap().len(), 3);
        // La segunda clave se actualiza: el checkpoint siguiente se completa.
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &cosign(12, 1, 33, 'a'), &authority),
            Ok(Acceptance::Accepted)
        );
        drop(storage);
        let storage = RocksDbStorage::new(dir.path()).unwrap();
        assert_eq!(
            latest_signed_checkpoint(&storage).unwrap().unwrap().height,
            33
        );
        assert!(partial_checkpoints(&storage).unwrap().is_empty());
        assert!(read(&storage, &by_height_key(30)).unwrap().is_some());
        // El vigente rechaza un conflicto incluso sin su índice por altura.
        storage.delete_raw(&by_height_key(33)).unwrap();
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &cosign(11, 0, 33, 'b'), &authority),
            Err(CheckpointError::Conflict { .. })
        ));
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn el_firmador_de_k_de_n_firma_cada_bloque_tres_por_debajo_y_una_vez() {
        assert_eq!(aligned_height_to_sign(3, None), None);
        assert_eq!(aligned_height_to_sign(4, None), Some(1));
        assert_eq!(aligned_height_to_sign(36, None), Some(33));
        assert_eq!(aligned_height_to_sign(36, Some(33)), None);
        assert_eq!(aligned_height_to_sign(37, Some(33)), Some(34));
        // Dos bloques de una vez: firma el más alto, que cubre al otro.
        assert_eq!(aligned_height_to_sign(39, Some(34)), Some(36));
        // Nunca una altura ya firmada o más baja que el vigente.
        assert_eq!(aligned_height_to_sign(200, Some(197)), None);
        let (storage, _dir) = storage();
        assert_eq!(last_own_cosignature(&storage).unwrap(), None);
        storage.set_block_hash_at_height(180, &hash('a')).unwrap();
        record_own_cosignature(&storage, 180, &hash('a')).unwrap();
        assert_eq!(last_own_cosignature(&storage).unwrap(), Some(180));

        // Cada firmante firma con su número; uno que no es del conjunto, nada.
        let authority = two_of_three();
        let mut signer = CheckpointSigner::ed25519_only(key(12));
        signer.hybrid = Some(hybrid(12));
        signer.cosigner = authority.member(&hybrid(12).verifying_key());
        signer.legacy_v1 = false;
        let signed = signer.sign_all(&authority, CHAIN, 60, &hash('a'));
        assert_eq!(signed.len(), 1);
        assert_eq!(signed[0].version, SIGNED_CHECKPOINT_COSIGNED_VERSION);
        assert_eq!(signed[0].signers().collect::<Vec<_>>(), vec![1]);
        assert_eq!(signed[0].verify_cosignatures(&authority), Ok(1));
        signer.cosigner = None;
        assert!(signer.sign_all(&authority, CHAIN, 60, &hash('a')).is_empty());
    }

    /// Las claves 11, 12 y 13 hasta el bloque 99; desde el 100 sale la 11 y
    /// entra la 14 (12, 13 y 14, dos de tres).
    #[cfg(feature = "pq-experimental")]
    fn rotated_at_100() -> AuthorityKeys {
        let before = [11, 12, 13].map(|byte| hybrid(byte).verifying_key()).to_vec();
        let after = [12, 13, 14].map(|byte| hybrid(byte).verifying_key()).to_vec();
        AuthorityKeys::cosigned(
            Cosigners::new(before, 2)
                .unwrap()
                .rotated_at(100, after, 2)
                .unwrap(),
        )
    }

    #[cfg(feature = "pq-experimental")]
    fn pair(a: (u8, u8), b: (u8, u8), height: u64, block: char) -> SignedCheckpoint {
        let mut checkpoint = cosign(a.0, a.1, height, block);
        assert!(checkpoint.merge(&cosign(b.0, b.1, height, block)));
        checkpoint
    }

    /// Rotar una clave por altura, sin reiniciar: debajo de la altura firma el
    /// conjunto viejo, desde ella el nuevo, con los lugares del nuevo.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn a_rotation_changes_who_signs_from_its_height_on() {
        let authority = rotated_at_100();
        let (storage, _dir) = storage();
        let before = pair((11, 0), (12, 1), 99, 'a');
        before.verify(&authority).unwrap();
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &before, &authority),
            Ok(Acceptance::Accepted)
        );
        // Desde el 100, la 11 ya no cuenta: con el lugar viejo, la firma de la
        // 11 no es la de la clave que ahora ocupa el 0 (la 12).
        let retired = pair((11, 0), (12, 1), 100, 'b');
        assert_eq!(retired.verify(&authority), Err(CheckpointError::BadSignature));
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &retired, &authority),
            Err(CheckpointError::BadSignature)
        );
        // La 12 en su lugar nuevo (0) y la 14, que entra (2), lo completan.
        let after = pair((12, 0), (14, 2), 100, 'b');
        after.verify(&authority).unwrap();
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &after, &authority),
            Ok(Acceptance::Accepted)
        );
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap().height, 100);
        // La 14 sola, antes del 100, no es de la autoridad.
        assert_eq!(
            cosign(14, 2, 99, 'a').verify_cosignatures(&authority),
            Err(CheckpointError::BadSignature)
        );

        let member = |byte: u8, height: u64| authority.member_at(&hybrid(byte).verifying_key(), height);
        assert_eq!((member(11, 99), member(11, 100)), (Some(0), None));
        assert_eq!((member(12, 99), member(12, 100)), (Some(1), Some(0)));
        assert_eq!((member(14, 99), member(14, 100), member(14, 5_000)), (None, Some(2), Some(2)));
        assert!(authority.member_anywhere(&hybrid(14).verifying_key()));
        assert!(authority.member_anywhere(&hybrid(11).verifying_key()));
        assert!(!authority.member_anywhere(&hybrid(15).verifying_key()));

        // El firmador de la 14 espera su altura; el de la 11 deja de firmar.
        let signer = |byte: u8| {
            let mut signer = CheckpointSigner::ed25519_only(key(byte));
            signer.hybrid = Some(hybrid(byte));
            signer.cosigner = Some(0);
            signer.legacy_v1 = false;
            signer
        };
        assert!(signer(14).sign_all(&authority, CHAIN, 99, &hash('a')).is_empty());
        let signed = signer(14).sign_all(&authority, CHAIN, 100, &hash('b'));
        assert_eq!(signed[0].signers().collect::<Vec<_>>(), vec![2]);
        assert_eq!(signed[0].verify_cosignatures(&authority), Ok(1));
        assert_eq!(
            signer(11).sign_all(&authority, CHAIN, 99, &hash('a'))[0]
                .signers()
                .collect::<Vec<_>>(),
            vec![0]
        );
        assert!(signer(11).sign_all(&authority, CHAIN, 100, &hash('b')).is_empty());
    }

    /// Una rotación va después del bloque 1 y más alta que la anterior.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn rotations_only_go_up() {
        let keys = || [11, 12, 13].map(|byte| hybrid(byte).verifying_key()).to_vec();
        let set = || Cosigners::new(keys(), 2).unwrap();
        assert!(set().rotated_at(1, keys(), 2).is_none());
        assert!(set().rotated_at(2, keys(), 2).is_some());
        assert!(set().rotated_at(100, keys(), 2).unwrap().rotated_at(100, keys(), 2).is_none());
        assert!(set().rotated_at(100, keys(), 2).unwrap().rotated_at(99, keys(), 2).is_none());
        assert!(set().rotated_at(100, keys(), 4).is_none(), "a threshold above its keys");
        let three = set().rotated_at(100, keys(), 2).unwrap().rotated_at(200, keys(), 3).unwrap();
        assert_eq!(
            (three.at(1).threshold(), three.at(150).threshold(), three.at(200).threshold()),
            (2, 2, 3)
        );
    }

    #[cfg(feature = "pq-experimental")]
    fn file_key(byte: u8) -> serde_json::Value {
        let key = hybrid(byte).verifying_key();
        serde_json::json!({
            "label": format!("key {byte}"),
            "ed25519": hex::encode(key.ed25519().as_bytes()),
            "mldsa65": hex::encode(key.mldsa().to_bytes()),
        })
    }

    /// Lo mismo escrito en un archivo de autoridad, el formato de la mainnet.
    #[cfg(feature = "pq-experimental")]
    fn rotated_file(chain_id: &str) -> String {
        serde_json::json!({
            "schema": AUTHORITY_FILE_SCHEMA,
            "chain_id": chain_id,
            "threshold": 2,
            "keys": [file_key(11), file_key(12), file_key(13)],
            "rotations": [{
                "from_height": 100,
                "threshold": 2,
                "keys": [file_key(12), file_key(13), file_key(14)],
                "note": "key 11 retired",
            }],
        })
        .to_string()
    }

    #[cfg(feature = "pq-experimental")]
    #[test]
    fn an_authority_file_carries_its_rotations() {
        let authority = authority_keys_from_file(&rotated_file(CHAIN), CHAIN).unwrap().unwrap();
        let expected = rotated_at_100();
        assert!(authority.cosigners == expected.cosigners);
        pair((12, 0), (14, 2), 100, 'b').verify(&authority).unwrap();

        // Otra cadena, una rotación que no sube o rotaciones sin las primeras
        // claves: ninguna autoridad, mejor que una equivocada.
        assert!(authority_keys_from_file(&rotated_file(CHAIN), "zoka-other").is_err());
        let edit = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut file: serde_json::Value = serde_json::from_str(&rotated_file(CHAIN)).unwrap();
            change(&mut file);
            authority_keys_from_file(&file.to_string(), CHAIN)
        };
        assert!(edit(&|file| file["rotations"][0]["from_height"] = 1.into()).is_err());
        assert!(edit(&|file| file["rotations"][0]["threshold"] = 4.into()).is_err());
        assert!(edit(&|file| file["rotations"][0]["keys"][0]["mldsa65"] = "00".into()).is_err());
        assert!(edit(&|file| file["rotations"][0]["extra"] = true.into()).is_err());
        assert!(edit(&|file| file["keys"] = serde_json::json!([])).is_err());
        let no_keys = edit(&|file| {
            file["keys"] = serde_json::json!([]);
            file["rotations"] = serde_json::json!([]);
        });
        assert!(matches!(no_keys, Ok(None)));
        // Sin rotaciones, el archivo de siempre.
        let plain = edit(&|file| file.as_object_mut().unwrap().remove("rotations").map(drop).unwrap())
            .unwrap()
            .unwrap();
        assert!(plain.cosigners.as_ref().unwrap().rotations().is_empty());
    }

    /// The bytes a checkpoint signs, frozen. Without a genesis (the testnet,
    /// every chain but the mainnet) they are the ones signed since version 1;
    /// with it, its hash goes between the chain id and the height.
    #[test]
    fn the_signed_body_is_frozen_with_and_without_a_genesis() {
        let block = hash('c');
        let genesis = hash('a');
        let mut testnet = b"zoka-quantic-testnet-v3\x1f".to_vec();
        testnet.extend_from_slice(&[5, 0, 0, 0, 0, 0, 0, 0, 0x1f]);
        testnet.extend_from_slice(block.as_bytes());
        assert_eq!(
            checkpoint_body(crate::economics::QUANTIC_PQ_TESTNET_CHAIN_ID, None, 5, &block),
            testnet
        );
        let mut mainnet = b"zoka-quantic-mainnet\x1f".to_vec();
        mainnet.extend_from_slice(genesis.as_bytes());
        mainnet.extend_from_slice(&[0x1f, 5, 0, 0, 0, 0, 0, 0, 0, 0x1f]);
        mainnet.extend_from_slice(block.as_bytes());
        assert_eq!(
            checkpoint_body(crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID, Some(&genesis), 5, &block),
            mainnet
        );
        // Version 1 is still the same message.
        let mut v1 = b"zoka-signed-checkpoint-v1\x1f".to_vec();
        v1.extend_from_slice(&testnet);
        assert_eq!(
            signing_message(crate::economics::QUANTIC_PQ_TESTNET_CHAIN_ID, 5, &block),
            v1
        );
        #[cfg(feature = "pq-experimental")]
        {
            assert_eq!(domain_v2(None), b"zoka-signed-checkpoint-v2");
            assert_eq!(domain_v3(None), b"zoka-signed-checkpoint-v3");
            assert_eq!(domain_v2(Some(&genesis)), b"zoka-signed-checkpoint-v2-genesis");
            assert_eq!(domain_v3(Some(&genesis)), b"zoka-signed-checkpoint-v3-genesis");
        }
    }

    /// Only the mainnet signs its genesis, and only the binary fixes it: the
    /// testnet keeps no genesis in its keys, and a hash that is not one is
    /// not taken.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn only_the_mainnet_signs_its_genesis() {
        use crate::economics::{
            QUANTIC_PQ_MAINNET_CHAIN_ID, QUANTIC_PQ_MAINNET_GENESIS, QUANTIC_PQ_TESTNET_CHAIN_ID,
        };
        assert!(signs_genesis(QUANTIC_PQ_MAINNET_CHAIN_ID));
        assert!(!signs_genesis(QUANTIC_PQ_TESTNET_CHAIN_ID));
        assert!(!signs_genesis(CHAIN));
        assert_eq!(compiled_genesis(QUANTIC_PQ_MAINNET_CHAIN_ID), QUANTIC_PQ_MAINNET_GENESIS);
        assert_eq!(compiled_genesis(QUANTIC_PQ_TESTNET_CHAIN_ID), None);
        let testnet = authority_keys_for_chain(QUANTIC_PQ_TESTNET_CHAIN_ID).unwrap();
        assert_eq!(testnet.genesis, None);
        assert_eq!(testnet.signed_genesis(QUANTIC_PQ_TESTNET_CHAIN_ID), Ok(None));
        if let Some(mainnet) = authority_keys_for_chain(QUANTIC_PQ_MAINNET_CHAIN_ID) {
            assert_eq!(mainnet.genesis.as_deref(), QUANTIC_PQ_MAINNET_GENESIS);
        }
        let keys: AuthorityKeys = key(1).verifying_key().into();
        assert_eq!(
            keys.signed_genesis(QUANTIC_PQ_MAINNET_CHAIN_ID),
            Err(CheckpointError::NoGenesis(QUANTIC_PQ_MAINNET_CHAIN_ID.into()))
        );
        assert!(keys.clone().on_genesis("abc").is_none());
        assert!(keys.clone().on_genesis(&"g".repeat(64)).is_none());
        let bound = keys.on_genesis(&format!(" {} ", "AB".repeat(32))).unwrap();
        assert_eq!(bound.genesis.as_deref(), Some("ab".repeat(32).as_str()));
    }

    /// The point of signing the genesis: a mainnet checkpoint signed over one
    /// block 1 does not hold over another, nor without one, in version 3 (the
    /// mainnet's) and version 2 (a rehearsal with a single key) alike. The
    /// same keys sign and verify as before on a chain without a genesis.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn a_mainnet_checkpoint_holds_only_over_its_own_genesis() {
        use crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID as MAINNET;
        let (a, b) = (hash('a'), hash('b'));
        let block = hash('c');
        let on = |keys: AuthorityKeys, genesis: &str| keys.on_genesis(genesis).unwrap();

        // Version 3, two of three.
        let unbound = two_of_three();
        let over = |genesis: Option<&str>| {
            let mut cp = SignedCheckpoint::cosign_on_genesis(&hybrid(11), 0, MAINNET, genesis, 40, &block);
            assert!(cp.merge(&SignedCheckpoint::cosign_on_genesis(
                &hybrid(13), 2, MAINNET, genesis, 40, &block
            )));
            cp
        };
        let signed_a = over(Some(&a));
        signed_a.verify(&on(unbound.clone(), &a)).unwrap();
        assert_eq!(signed_a.verify(&on(unbound.clone(), &b)), Err(CheckpointError::BadSignature));
        assert_eq!(
            signed_a.verify(&unbound),
            Err(CheckpointError::NoGenesis(MAINNET.into()))
        );
        // Signed as the testnet signs (no genesis), it holds nowhere on the mainnet.
        assert_eq!(over(None).verify(&on(unbound.clone(), &a)), Err(CheckpointError::BadSignature));
        // A partial is checked the same way before it is kept.
        let partial = SignedCheckpoint::cosign_on_genesis(&hybrid(12), 1, MAINNET, Some(&a), 40, &block);
        assert_eq!(partial.verify_cosignatures(&on(unbound.clone(), &a)), Ok(1));
        assert_eq!(
            partial.verify_cosignatures(&on(unbound.clone(), &b)),
            Err(CheckpointError::BadSignature)
        );

        // The signer takes the genesis from the keys, and signs nothing without it.
        let mut signer = CheckpointSigner::ed25519_only(hybrid(11).ed25519().clone());
        signer.hybrid = Some(hybrid(11));
        signer.cosigner = Some(0);
        signer.legacy_v1 = false;
        assert!(signer.sign_all(&unbound, MAINNET, 40, &block).is_empty());
        let mine = signer.sign_all(&on(unbound.clone(), &a), MAINNET, 40, &block).remove(0);
        assert_eq!(mine.verify_cosignatures(&on(unbound.clone(), &a)), Ok(1));
        assert!(mine.verify_cosignatures(&on(unbound.clone(), &b)).is_err());

        // Version 2, one hybrid key.
        let single = hybrid_authority(21);
        let v2 = SignedCheckpoint::sign_hybrid_on_genesis(&hybrid(21), MAINNET, Some(&a), 40, &block);
        v2.verify(&on(single.clone(), &a)).unwrap();
        assert_eq!(v2.verify(&on(single.clone(), &b)), Err(CheckpointError::BadSignature));
        assert_eq!(v2.verify(&single), Err(CheckpointError::NoGenesis(MAINNET.into())));
        let plain = SignedCheckpoint::sign_hybrid(&hybrid(21), MAINNET, 40, &block);
        assert_eq!(plain.verify(&on(single.clone(), &a)), Err(CheckpointError::BadSignature));
        // A v2 signature does not pass for a v3 one over the same genesis.
        let mut relabeled = SignedCheckpoint::cosign_on_genesis(&hybrid(21), 0, MAINNET, Some(&a), 40, &block);
        relabeled.cosignatures[0].ed25519 = v2.signature.clone();
        relabeled.cosignatures[0].mldsa = v2.mldsa_signature.clone().unwrap();
        let one_of_one = AuthorityKeys::cosigned(
            Cosigners::new(vec![hybrid(21).verifying_key()], 1).unwrap(),
        );
        assert_eq!(relabeled.verify(&on(one_of_one, &a)), Err(CheckpointError::BadSignature));
        // Version 1 never comes with a genesis.
        let v1 = SignedCheckpoint::sign(&key(21), MAINNET, 40, &block);
        assert_eq!(v1.verify(&on(key(21).verifying_key().into(), &a)), Err(CheckpointError::HybridRequired));

        // On a chain that does not sign its genesis nothing changes.
        let testnet_like = cosign(11, 0, 40, 'c');
        assert_eq!(testnet_like.verify_cosignatures(&unbound), Ok(1));
    }

    /// A node keeps a mainnet checkpoint only over the genesis its keys carry:
    /// without one it keeps nothing, and the latest stays where it was.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn a_node_keeps_a_mainnet_checkpoint_only_over_its_genesis() {
        use crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID as MAINNET;
        let (storage, _dir) = storage();
        let (a, b) = (hash('a'), hash('b'));
        let unbound = two_of_three();
        let keys = unbound.clone().on_genesis(&a).unwrap();
        let signed = |genesis: &str, height: u64| {
            let mut cp = SignedCheckpoint::cosign_on_genesis(&hybrid(11), 0, MAINNET, Some(genesis), height, &hash('c'));
            cp.merge(&SignedCheckpoint::cosign_on_genesis(&hybrid(12), 1, MAINNET, Some(genesis), height, &hash('c')));
            cp
        };
        assert_eq!(
            accept_signed_checkpoint(&storage, MAINNET, &signed(&a, 10), &unbound),
            Err(CheckpointError::NoGenesis(MAINNET.into()))
        );
        assert_eq!(
            accept_signed_checkpoint(&storage, MAINNET, &signed(&b, 10), &keys),
            Err(CheckpointError::BadSignature)
        );
        assert_eq!(latest_signed_checkpoint(&storage).unwrap(), None);
        assert!(partial_checkpoints(&storage).unwrap().is_empty());
        assert_eq!(
            accept_signed_checkpoint(&storage, MAINNET, &signed(&a, 10), &keys),
            Ok(Acceptance::Accepted)
        );
        assert_eq!(
            accept_signed_checkpoint(&storage, MAINNET, &signed(&b, 11), &keys),
            Err(CheckpointError::BadSignature)
        );
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap().height, 10);
    }

    /// Before the genesis is in the binary, whoever verifies without the
    /// chain (the phone's engine) takes a rehearsal's block 1 from its caller
    /// or from `ZOKA_CHECKPOINT_GENESIS`. Keys that already carry one keep it,
    /// and other chains ignore it.
    #[test]
    fn a_rehearsal_genesis_counts_only_for_the_mainnet_before_its_genesis() {
        use crate::economics::{QUANTIC_PQ_MAINNET_CHAIN_ID as MAINNET, QUANTIC_PQ_TESTNET_CHAIN_ID};
        let keys: AuthorityKeys = key(1).verifying_key().into();
        let (a, b) = (hash('a'), hash('b'));
        let testnet = on_rehearsal_genesis(keys.clone(), QUANTIC_PQ_TESTNET_CHAIN_ID, Some(&a)).unwrap();
        assert_eq!(testnet.genesis, None);
        let unchanged = on_rehearsal_genesis(keys.clone(), MAINNET, None).unwrap();
        assert_eq!(unchanged.genesis, None);
        let fixed = keys.clone().on_genesis(&b).unwrap();
        assert_eq!(on_rehearsal_genesis(fixed, MAINNET, Some(&a)).unwrap().genesis, Some(b.clone()));
        let rehearsal = on_rehearsal_genesis(keys.clone(), MAINNET, Some(&a));
        if crate::economics::QUANTIC_PQ_MAINNET_GENESIS.is_none() {
            assert_eq!(rehearsal.unwrap().genesis, Some(a));
            assert_eq!(
                on_rehearsal_genesis(keys, MAINNET, Some("not a hash")).err(),
                Some(CheckpointError::NoGenesis(MAINNET.into()))
            );
        } else {
            // Launched: the caller's genesis changes nothing.
            assert_eq!(rehearsal.unwrap().genesis, None);
        }
    }

    /// AUDITORIA ZQ-06a: una sola clave de un 2 de 3 llenaba las parciales
    /// con alturas futuras y las firmas honestas de las otras dos se
    /// descartaban al llegar, sin juntarse nunca (bug bounty, 26/12/2026).
    /// Now a partial more than `MAX_PARTIAL_LEAD` above the tip is not kept, a
    /// key gives up its own signatures before anyone else's while it holds
    /// more of them, and the flood a node up to 5.5.1 kept is dropped as the
    /// partials are read. A peer without a key still does nothing.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn zq06a_one_key_cannot_evict_the_honest_partials() {
        let authority = two_of_three();
        let accept = |db: &RocksDbStorage, checkpoint: SignedCheckpoint| {
            accept_signed_checkpoint(db, CHAIN, &checkpoint, &authority)
        };
        let signed_by = |db: &RocksDbStorage, signer: u8| {
            partial_checkpoints(db)
                .unwrap()
                .iter()
                .filter(|partial| partial.signers().any(|held| held == signer))
                .count()
        };
        // Honest keys sign a few blocks below their tip.
        let honest = TIP - COSIGNED_CONFIRMATIONS;
        // Control: without the flood the second honest signature completes.
        let (clean, _d0) = storage();
        assert_eq!(accept(&clean, cosign(12, 1, honest, 'a')), Ok(Acceptance::Partial));
        assert_eq!(accept(&clean, cosign(13, 2, honest, 'a')), Ok(Acceptance::Accepted));

        let (storage, _dir) = storage();
        // A peer without a key of the authority: refused.
        assert_eq!(accept(&storage, cosign(99, 0, 4_000_000_000, 'f')), Err(CheckpointError::BadSignature));
        // Key 0 (compromised) signs 8 future heights with made-up hashes:
        // refused, and nothing is kept.
        for k in 0..MAX_PARTIALS as u64 {
            assert_eq!(
                accept(&storage, cosign(11, 0, 4_000_000_000 + k, 'f')),
                Err(CheckpointError::TooFarAhead { tip: TIP, received: 4_000_000_000 + k })
            );
        }
        assert!(partial_checkpoints(&storage).unwrap().is_empty());
        // Within reach of the tip it still fills every place, above the
        // honest height...
        for k in 0..MAX_PARTIALS as u64 {
            let height = honest + 1 + k % (COSIGNED_CONFIRMATIONS + MAX_PARTIAL_LEAD);
            let block = char::from(b'f' + (k / (COSIGNED_CONFIRMATIONS + MAX_PARTIAL_LEAD)) as u8);
            assert_eq!(accept(&storage, cosign(11, 0, height, block)), Ok(Acceptance::Partial), "{k}");
        }
        assert_eq!(signed_by(&storage, 0), MAX_PARTIALS);
        // ...and the honest signatures still add up: key 0 gives up its own.
        let r1 = accept(&storage, cosign(12, 1, honest, 'a'));
        assert_eq!(signed_by(&storage, 0), MAX_PARTIALS - 1);
        let r2 = accept(&storage, cosign(13, 2, honest, 'a'));
        println!("ZQ06a honest partials: {r1:?} {r2:?}");
        assert_eq!(r1, Ok(Acceptance::Partial));
        assert_eq!(r2, Ok(Acceptance::Accepted));
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap().height, honest);
        // The next block too, with the flood still there.
        assert_eq!(accept(&storage, cosign(12, 1, honest + 1, 'b')), Ok(Acceptance::Partial));
        assert_eq!(accept(&storage, cosign(13, 2, honest + 1, 'b')), Ok(Acceptance::Accepted));
        assert_eq!(latest_signed_checkpoint(&storage).unwrap().unwrap().height, honest + 1);
        // Safety as before: both signatures in one message come in.
        let mut both = cosign(12, 1, honest + 2, 'c');
        assert!(both.merge(&cosign(13, 2, honest + 2, 'c')));
        assert_eq!(accept(&storage, both), Ok(Acceptance::Accepted));

        // A database that a node up to 5.5.1 let be flooded: the far blocks
        // are neither forwarded nor counted, and the next write drops them.
        let (old, _d1) = self::storage();
        let flood: Vec<_> = (0..MAX_PARTIALS as u64)
            .map(|k| cosign(11, 0, 4_000_000_000 + k, 'f'))
            .collect();
        write_partials(&old, &flood).unwrap();
        assert!(partial_checkpoints(&old).unwrap().is_empty());
        assert_eq!(accept(&old, cosign(12, 1, honest, 'a')), Ok(Acceptance::Partial));
        let raw: Vec<SignedCheckpoint> =
            serde_json::from_slice(&old.get_raw(PARTIALS_KEY).unwrap().unwrap()).unwrap();
        assert_eq!(raw.len(), 1, "{raw:?}");
        assert_eq!(accept(&old, cosign(13, 2, honest, 'a')), Ok(Acceptance::Accepted));
    }

    /// Sharing the places: the key with the most signatures held gives up its
    /// lowest, and blocks signed by more than one key lose only that key's
    /// signature. With a single key it is the old rule (its highest stay), as
    /// `las_parciales_guardadas_son_pocas_y_las_mas_altas` checks.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn the_key_with_the_most_partials_gives_up_its_lowest() {
        let at = |signers: &[(u8, u8)], height: u64| {
            let mut partial = cosign(signers[0].0, signers[0].1, height, 'a');
            for (byte, signer) in &signers[1..] {
                assert!(partial.merge(&cosign(*byte, *signer, height, 'a')));
            }
            partial
        };
        // Key 0 alone in seven blocks, keys 1 and 2 together in two lower ones
        // (as with a higher threshold): one too many.
        let mut partials: Vec<_> = (0..7).map(|k| at(&[(11, 0)], 990 - k)).collect();
        partials.push(at(&[(12, 1), (13, 2)], 950));
        partials.push(at(&[(12, 1), (13, 2)], 940));
        partials.sort_by(|a, b| b.height.cmp(&a.height));
        share_partials(&mut partials);
        assert_eq!(partials.len(), MAX_PARTIALS);
        assert_eq!(partials.iter().filter(|p| p.signers().eq([0u8])).count(), 6);
        assert_eq!(partials.iter().filter(|p| p.signers().eq([1u8, 2])).count(), 2);
        assert!(!partials.iter().any(|p| p.height == 984), "key 0's lowest went");
        // When a key shares its lowest block, only its signature goes.
        let mut shared: Vec<_> = (0..8).map(|k| at(&[(11, 0)], 990 - k)).collect();
        shared.push(at(&[(11, 0), (12, 1)], 900));
        share_partials(&mut shared);
        assert_eq!(shared.len(), MAX_PARTIALS);
        let lowest = shared.last().unwrap();
        assert_eq!((lowest.height, lowest.signers().collect::<Vec<_>>()), (900, vec![1]));
    }

    /// Bug bounty ZQ-06C bis: a held partial was not verified again as it
    /// merged. When the authority changes between the two (a new binary with
    /// a rotation below that height), the signature the current authority no
    /// longer takes now drops out, and the two it takes make a checkpoint
    /// that verifies under it.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn zq06b_a_held_partial_is_verified_again_as_it_merges() {
        let old = two_of_three();
        let keys = |bytes: [u8; 3]| bytes.map(|b| hybrid(b).verifying_key()).to_vec();
        let rotated = AuthorityKeys::cosigned(
            Cosigners::new(keys([11, 12, 13]), 2)
                .unwrap()
                .rotated_at(50, keys([14, 12, 13]), 2)
                .unwrap(),
        );
        let (storage, _dir) = storage();
        // With the old binary key 11 (place 0) signs block 60.
        assert_eq!(accept_signed_checkpoint(&storage, CHAIN, &cosign(11, 0, 60, 'a'), &old), Ok(Acceptance::Partial));
        // Under the new authority that signature does not count.
        assert_eq!(cosign(11, 0, 60, 'a').verify_cosignatures(&rotated), Err(CheckpointError::BadSignature));
        // With the new binary one valid signature (key 12, place 1) is
        // still one: no checkpoint, and the stale one is gone.
        let accepted = accept_signed_checkpoint(&storage, CHAIN, &cosign(12, 1, 60, 'a'), &rotated);
        println!("ZQ06b one valid signature after the rotation: {accepted:?}");
        assert_eq!(accepted, Ok(Acceptance::Partial));
        assert_eq!(latest_signed_checkpoint(&storage).unwrap(), None);
        let held = partial_checkpoints(&storage).unwrap();
        assert_eq!(held.len(), 1);
        assert!(held[0].signers().eq([1u8]), "{held:?}");
        // Control: a second valid one under the new authority completes it,
        // and the checkpoint verifies under it.
        assert_eq!(
            accept_signed_checkpoint(&storage, CHAIN, &cosign(13, 2, 60, 'a'), &rotated),
            Ok(Acceptance::Accepted)
        );
        let latest = latest_signed_checkpoint(&storage).unwrap().unwrap();
        assert_eq!(latest.verify(&rotated), Ok(()));
        assert!(latest.signers().eq([1u8, 2]));
    }

    /// Bug bounty ZQ-06C: a mainnet partial kept over a rehearsal's genesis
    /// (A) merged, unverified, with a signature over another genesis (B),
    /// and the latest checkpoint did not verify under B. Now the one over A
    /// drops out as they merge, and two over B make one that verifies.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn zq06c_a_partial_over_another_genesis_does_not_merge() {
        use crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID as MAINNET;
        let (a, b) = (hash('a'), hash('b'));
        let on = |genesis: &str| two_of_three().on_genesis(genesis).unwrap();
        let part = |byte: u8, signer: u8, genesis: &str| {
            SignedCheckpoint::cosign_on_genesis(&hybrid(byte), signer, MAINNET, Some(genesis), 40, &hash('c'))
        };
        // Control: on a clean database a signature over A does not come in
        // under B, and two over B make a checkpoint that verifies.
        let (clean, _d0) = storage();
        assert_eq!(
            accept_signed_checkpoint(&clean, MAINNET, &part(11, 0, &a), &on(&b)),
            Err(CheckpointError::BadSignature)
        );
        assert_eq!(accept_signed_checkpoint(&clean, MAINNET, &part(12, 1, &b), &on(&b)), Ok(Acceptance::Partial));
        assert_eq!(accept_signed_checkpoint(&clean, MAINNET, &part(13, 2, &b), &on(&b)), Ok(Acceptance::Accepted));
        assert!(latest_signed_checkpoint(&clean).unwrap().unwrap().verify(&on(&b)).is_ok());
        // The case: the database kept a partial over A and the node moves to B.
        let (storage, _dir) = storage();
        assert_eq!(accept_signed_checkpoint(&storage, MAINNET, &part(11, 0, &a), &on(&a)), Ok(Acceptance::Partial));
        let accepted = accept_signed_checkpoint(&storage, MAINNET, &part(12, 1, &b), &on(&b));
        println!("ZQ06C one signature over B after one over A: {accepted:?}");
        assert_eq!(accepted, Ok(Acceptance::Partial));
        assert_eq!(latest_signed_checkpoint(&storage).unwrap(), None);
        assert_eq!(accept_signed_checkpoint(&storage, MAINNET, &part(13, 2, &b), &on(&b)), Ok(Acceptance::Accepted));
        let latest = latest_signed_checkpoint(&storage).unwrap().unwrap();
        assert_eq!(latest.verify(&on(&b)), Ok(()));
        assert!(latest.signers().eq([1u8, 2]));
    }

    /// Bug bounty #21: nothing ties a checkpoint to the one before it, and
    /// that stays (only the latest rules, as documented): a node takes a
    /// newer checkpoint of a block with no known relation to the older one.
    /// Two quorums of a 2 of 3 always share a key, though, and that key now
    /// signs only blocks of the branch it signed last: key 12, after signing
    /// A at 100, refuses B at 101 once its node is on B, until a checkpoint
    /// at or above 100 holds there. Until 5.5.1 it kept the height only.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn zq21_a_key_signs_only_blocks_of_the_branch_it_signed_last() {
        let authority = two_of_three();
        let (storage, _dir) = storage();
        assert_eq!(accept_signed_checkpoint(&storage, CHAIN, &cosign(11, 0, 100, 'a'), &authority), Ok(Acceptance::Partial));
        assert_eq!(accept_signed_checkpoint(&storage, CHAIN, &cosign(12, 1, 100, 'a'), &authority), Ok(Acceptance::Accepted));
        // Control: la misma altura con otro bloque es un conflicto y una más baja, vieja.
        let mut same_height = cosign(12, 1, 100, 'b');
        assert!(same_height.merge(&cosign(13, 2, 100, 'b')));
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &same_height, &authority),
            Err(CheckpointError::Conflict { height: 100, .. })
        ));
        let mut lower = cosign(12, 1, 99, 'b');
        assert!(lower.merge(&cosign(13, 2, 99, 'b')));
        assert!(matches!(
            accept_signed_checkpoint(&storage, CHAIN, &lower, &authority),
            Err(CheckpointError::Stale { .. })
        ));
        // The design, as before: one height up with a block of another
        // branch is the newer checkpoint.
        let mut other_branch = cosign(12, 1, 101, 'b');
        assert!(other_branch.merge(&cosign(13, 2, 101, 'b')));
        let accepted = accept_signed_checkpoint(&storage, CHAIN, &other_branch, &authority);
        let latest = latest_signed_checkpoint(&storage).unwrap().unwrap();
        assert_eq!(accepted, Ok(Acceptance::Accepted));
        assert_eq!((latest.height, latest.block_hash), (101, hash('b')));

        // Key 12's own node. Its canonical chain holds A at 100 and 101.
        let (own, _d1) = self::storage();
        let canonical = |height: u64, block: char| {
            own.set_block_hash_at_height(height, &hash(block)).unwrap()
        };
        canonical(100, 'a');
        record_own_cosignature(&own, 100, &hash('a')).unwrap();
        // Control: the next block of its branch is signed.
        canonical(101, 'd');
        record_own_cosignature(&own, 101, &hash('d')).unwrap();
        // Never a block that is not its canonical one.
        assert!(matches!(record_own_cosignature(&own, 102, &hash('e')), Err(CheckpointError::Storage(_))));
        // It reorganizes to B, below its last block: nothing signed on B.
        for height in 100..=103 {
            canonical(height, 'b');
        }
        let refused = record_own_cosignature(&own, 102, &hash('b'));
        println!("ZQ21 key 12 asked to sign B after A: {refused:?}");
        assert_eq!(refused, Err(CheckpointError::OffOwnBranch { height: 101, block_hash: hash('d') }));
        assert_eq!(last_own_cosignature(&own).unwrap(), Some(101));
        // A checkpoint on B by the other keys, but below its last block: no.
        let mut b100 = cosign(11, 0, 100, 'b');
        assert!(b100.merge(&cosign(13, 2, 100, 'b')));
        assert_eq!(accept_signed_checkpoint(&own, CHAIN, &b100, &authority), Ok(Acceptance::Accepted));
        assert!(matches!(record_own_cosignature(&own, 102, &hash('b')), Err(CheckpointError::OffOwnBranch { .. })));
        // At its height: the authority moved past it without this key, which
        // follows from then on.
        let mut b101 = cosign(11, 0, 101, 'b');
        assert!(b101.merge(&cosign(13, 2, 101, 'b')));
        assert_eq!(accept_signed_checkpoint(&own, CHAIN, &b101, &authority), Ok(Acceptance::Accepted));
        record_own_cosignature(&own, 102, &hash('b')).unwrap();
        record_own_cosignature(&own, 103, &hash('b')).unwrap();
        assert_eq!(last_own_cosignature(&own).unwrap(), Some(103));
    }

    /// A database from 5.5.1 keeps the height only: the first signature after
    /// the update keeps its block too. A block kept for an older height (a
    /// 5.5.1 binary signed after this one) binds nothing.
    #[cfg(feature = "pq-experimental")]
    #[test]
    fn zq21_a_database_without_the_signed_block_takes_the_next_one() {
        let (storage, _dir) = storage();
        storage.put_raw(OWN_COSIGNATURE_KEY, 100u64.to_le_bytes().to_vec()).unwrap();
        storage.set_block_hash_at_height(101, &hash('a')).unwrap();
        record_own_cosignature(&storage, 101, &hash('a')).unwrap();
        storage.set_block_hash_at_height(101, &hash('b')).unwrap();
        storage.set_block_hash_at_height(102, &hash('b')).unwrap();
        assert!(matches!(
            record_own_cosignature(&storage, 102, &hash('b')),
            Err(CheckpointError::OffOwnBranch { height: 101, .. })
        ));
        // A 5.5.1 binary signs 105 on this database: the block of 101 no
        // longer binds.
        storage.put_raw(OWN_COSIGNATURE_KEY, 105u64.to_le_bytes().to_vec()).unwrap();
        storage.set_block_hash_at_height(106, &hash('b')).unwrap();
        record_own_cosignature(&storage, 106, &hash('b')).unwrap();
    }
}
