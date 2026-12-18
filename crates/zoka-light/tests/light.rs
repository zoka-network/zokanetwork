//! zoka-light por sí solo: un checkpoint real de la testnet v2 y un registro de
//! dirección corta. La comparación con el código del nodo está en el nodo
//! (src/quantic/zoka_light_equivalence.rs).

use zoka_light::checkpoint::{CheckpointError, SignedCheckpoint};
use zoka_light::directory::{stamp_is_valid, AddressRecord};
use zoka_pq_pool::wallet::Account;

const REAL: &str = include_str!("fixtures/checkpoint-testnet-v2-4384.json");

#[test]
fn the_real_checkpoint_of_block_4384_verifies() {
    let checkpoint = SignedCheckpoint::from_json(REAL).unwrap();
    assert_eq!(checkpoint.chain_id, "zoka-quantic-testnet-v2");
    assert_eq!(checkpoint.height, 4384);
    checkpoint.verify_for_declared_chain().unwrap();
}

#[test]
fn a_changed_checkpoint_is_refused() {
    let mut checkpoint = SignedCheckpoint::from_json(REAL).unwrap();
    checkpoint.height += 1;
    assert_eq!(checkpoint.verify_for_declared_chain(), Err(CheckpointError::BadSignature));

    let mut checkpoint = SignedCheckpoint::from_json(REAL).unwrap();
    checkpoint.block_hash = "0".repeat(64);
    assert_eq!(checkpoint.verify_for_declared_chain(), Err(CheckpointError::BadSignature));

    // Solo Ed25519 (versión 1): Quantic no la acepta.
    let mut checkpoint = SignedCheckpoint::from_json(REAL).unwrap();
    checkpoint.version = 1;
    checkpoint.mldsa_signature = None;
    assert_eq!(checkpoint.verify_for_declared_chain(), Err(CheckpointError::Version(1)));

    // Otra cadena: sin autoridad conocida.
    let mut checkpoint = SignedCheckpoint::from_json(REAL).unwrap();
    checkpoint.chain_id = "zoka-quantic-mainnet".into();
    assert!(matches!(checkpoint.verify_for_declared_chain(), Err(CheckpointError::NoAuthority(_))));
}

#[test]
fn an_address_record_carries_a_valid_stamp() {
    let account = Account::from_seed(&[5; 32], 2, 0).unwrap();
    let record = AddressRecord::new(&account.address(), 77).unwrap();
    let (full, short) = record.verify(2).unwrap();
    assert_eq!(full.encode().unwrap(), account.address().encode().unwrap());
    assert!(stamp_is_valid(&short, record.stamp));
    // De otra red no.
    assert!(record.verify(3).is_err());
}

/// Una clave de prueba de la autoridad: firma como el nodo
/// (`HybridSigningKey::sign`), las dos mitades sobre `dominio ‖ 0x1f ‖ cuerpo`
/// y ML-DSA con el dominio como contexto.
struct TestKey {
    ed25519: ed25519_dalek::SigningKey,
    mldsa: zoka_pq::MlDsa65SecretKey,
}

impl TestKey {
    fn new(byte: u8) -> Self {
        Self {
            ed25519: ed25519_dalek::SigningKey::from_bytes(&[byte; 32]),
            mldsa: zoka_pq::MlDsa65SecretKey::from_seed(&[byte ^ 0x5a; 32]).unwrap(),
        }
    }

    fn public(&self) -> zoka_light::checkpoint::AuthorityKey {
        zoka_light::checkpoint::AuthorityKey::from_hex(
            &hex::encode(self.ed25519.verifying_key().as_bytes()),
            &hex::encode(self.mldsa.public_key().to_bytes()),
        )
        .unwrap()
    }

    fn sign(&self, domain: &[u8], body: &[u8]) -> (String, String) {
        use ed25519_dalek::Signer;
        let mut message = domain.to_vec();
        message.push(0x1f);
        message.extend_from_slice(body);
        (
            hex::encode(self.ed25519.sign(&message).to_bytes()),
            hex::encode(self.mldsa.sign(&message, domain).unwrap().to_bytes()),
        )
    }
}

/// El cuerpo, escrito aparte del código de la crate: si cambia el formato,
/// esta prueba lo nota.
fn body(chain_id: &str, genesis: Option<&str>, height: u64, block_hash: &str) -> Vec<u8> {
    let mut body = chain_id.as_bytes().to_vec();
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

const MAINNET: &str = zoka_light::checkpoint::QUANTIC_PQ_MAINNET_CHAIN_ID;

fn cosigned(keys: &[(u8, &TestKey)], genesis: Option<&str>, height: u64) -> SignedCheckpoint {
    let domain: &[u8] = if genesis.is_some() {
        b"zoka-signed-checkpoint-v3-genesis"
    } else {
        b"zoka-signed-checkpoint-v3"
    };
    let block_hash = "c".repeat(64);
    SignedCheckpoint {
        version: 3,
        chain_id: MAINNET.into(),
        height,
        block_hash: block_hash.clone(),
        signature: String::new(),
        mldsa_signature: None,
        cosignatures: keys
            .iter()
            .map(|(signer, key)| {
                let (ed25519, mldsa) = key.sign(domain, &body(MAINNET, genesis, height, &block_hash));
                zoka_light::checkpoint::Cosignature {
                    signer: *signer,
                    ed25519,
                    mldsa,
                }
            })
            .collect(),
    }
}

/// Lo que se busca al firmar el génesis: un checkpoint de la mainnet firmado
/// sobre un bloque 1 no vale sobre otro, ni sin él, ni firmado como firma la
/// testnet. Pasa lo mismo con una sola clave (versión 2).
#[test]
fn a_mainnet_checkpoint_holds_only_over_its_own_genesis() {
    use zoka_light::checkpoint::Authority;
    let keys: Vec<TestKey> = (1..=3).map(TestKey::new).collect();
    let authority = Authority::cosigned(keys.iter().map(TestKey::public).collect(), 2).unwrap();
    let (a, b) = ("a".repeat(64), "b".repeat(64));
    let on = |genesis: &str| authority.clone().on_genesis(genesis).unwrap();

    let signed = cosigned(&[(0, &keys[0]), (2, &keys[2])], Some(&a), 40);
    signed.verify_with(&on(&a)).unwrap();
    assert_eq!(signed.verify_with(&on(&b)), Err(CheckpointError::BadSignature));
    assert_eq!(signed.verify_with(&authority), Err(CheckpointError::NoGenesis(MAINNET.into())));
    // Una sola firma no alcanza, sobre el génesis bueno tampoco.
    assert_eq!(
        cosigned(&[(1, &keys[1])], Some(&a), 40).verify_with(&on(&a)),
        Err(CheckpointError::Incomplete { have: 1, need: 2 })
    );
    // Firmado sin el génesis (como la testnet): no vale en la mainnet.
    let plain = cosigned(&[(0, &keys[0]), (2, &keys[2])], None, 40);
    assert_eq!(plain.verify_with(&on(&a)), Err(CheckpointError::BadSignature));
    // Y viaja como siempre: el JSON no lleva el génesis.
    let json = serde_json::to_string(&signed).unwrap();
    assert!(!json.contains(&a));
    SignedCheckpoint::from_json(&json).unwrap().verify_with(&on(&a)).unwrap();

    // Versión 2, una sola clave.
    let single = Authority::single(keys[0].public());
    let v2 = |genesis: Option<&str>| {
        let domain: &[u8] = if genesis.is_some() {
            b"zoka-signed-checkpoint-v2-genesis"
        } else {
            b"zoka-signed-checkpoint-v2"
        };
        let (signature, mldsa) = keys[0].sign(domain, &body(MAINNET, genesis, 40, &"c".repeat(64)));
        SignedCheckpoint {
            version: 2,
            chain_id: MAINNET.into(),
            height: 40,
            block_hash: "c".repeat(64),
            signature,
            mldsa_signature: Some(mldsa),
            cosignatures: Vec::new(),
        }
    };
    let on_single = |genesis: &str| single.clone().on_genesis(genesis).unwrap();
    v2(Some(&a)).verify_with(&on_single(&a)).unwrap();
    assert_eq!(v2(Some(&a)).verify_with(&on_single(&b)), Err(CheckpointError::BadSignature));
    assert_eq!(v2(None).verify_with(&on_single(&a)), Err(CheckpointError::BadSignature));
    // Sin la autoridad entera no hay génesis: una clave suelta no verifica la mainnet.
    assert_eq!(v2(None).verify(&keys[0].public()), Err(CheckpointError::NoGenesis(MAINNET.into())));
}

/// La testnet no firma su génesis: un bloque 1 que alguien pase se ignora, y
/// el checkpoint real sigue verificando igual.
#[test]
fn the_testnet_ignores_a_genesis() {
    let checkpoint = SignedCheckpoint::from_json(REAL).unwrap();
    checkpoint.verify_for_declared_chain_on(Some(&"a".repeat(64))).unwrap();
    checkpoint.verify_for_declared_chain_on(None).unwrap();
}
