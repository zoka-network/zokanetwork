//! `zoka-light` (la verificación de las billeteras liviana y web) frente al
//! código del nodo: las mismas claves de la autoridad, los mismos checkpoints
//! aceptados y rechazados, y registros de direcciones que valen en los dos.

use crate::checkpoint_authority::{authority_keys_for_chain, AuthorityKeys, Cosigners, SignedCheckpoint};
use crate::economics::{QUANTIC_PQ_TESTNET_CHAIN_ID, QUANTIC_PQ_TESTNET_V2_CHAIN_ID};
use crate::hybrid_signature::HybridSigningKey;
use crate::quantic::stark::protocol::wallet::Account;
use crate::quantic::stark_directory;

const REAL: &str = include_str!("../../crates/zoka-light/tests/fixtures/checkpoint-testnet-v2-4384.json");

#[test]
fn the_light_crate_has_the_authority_the_node_compiles() {
    let node = authority_keys_for_chain(QUANTIC_PQ_TESTNET_CHAIN_ID).expect("testnet authority");
    let hybrid = node.hybrid().expect("Quantic requires the hybrid key");
    assert_eq!(QUANTIC_PQ_TESTNET_CHAIN_ID, zoka_light::checkpoint::QUANTIC_PQ_TESTNET_CHAIN_ID);
    assert_eq!(
        hex::encode(hybrid.ed25519().as_bytes()),
        zoka_light::checkpoint::QUANTIC_TESTNET_AUTHORITY
    );
    assert_eq!(
        hex::encode(hybrid.mldsa().to_bytes()),
        zoka_light::checkpoint::QUANTIC_TESTNET_AUTHORITY_MLDSA
    );
}

/// The mainnet authority is one file that both compile: the same chain id,
/// the same keys in the same order and the same threshold, or no authority
/// in either while the file has no keys.
#[test]
fn the_light_crate_has_the_mainnet_authority_the_node_compiles() {
    use crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID;
    assert_eq!(QUANTIC_PQ_MAINNET_CHAIN_ID, zoka_light::checkpoint::QUANTIC_PQ_MAINNET_CHAIN_ID);
    assert_eq!(
        crate::checkpoint_authority::MAINNET_AUTHORITY_FILE,
        zoka_light::checkpoint::QUANTIC_MAINNET_AUTHORITY_FILE
    );
    let (light_keys, threshold) = zoka_light::checkpoint::mainnet_authority_keys().expect("a valid file");
    let node = authority_keys_for_chain(QUANTIC_PQ_MAINNET_CHAIN_ID);
    let light = zoka_light::checkpoint::Authority::for_chain(QUANTIC_PQ_MAINNET_CHAIN_ID);
    if light_keys.is_empty() {
        assert!(node.is_none() && light.is_none(), "no keys, no authority");
        return;
    }
    let node = node.expect("node mainnet authority");
    let light = light.expect("light mainnet authority");
    assert_eq!(node.genesis.as_deref(), light.genesis(), "the same genesis in the signatures");
    let cosigners = node.cosigners.as_ref().expect("the mainnet is k of n");
    assert!(light.is_cosigned());
    assert_eq!((cosigners.threshold(), light.threshold()), (threshold, threshold));
    let node_keys: Vec<_> = cosigners
        .keys()
        .iter()
        .map(|key| (hex::encode(key.ed25519().as_bytes()), hex::encode(key.mldsa().to_bytes())))
        .collect();
    let light_keys: Vec<_> = light.keys().iter().map(|key| key.to_hex()).collect();
    assert_eq!(node_keys, light_keys);
    assert!(threshold >= 2, "one key alone must not finalize the mainnet");
    // Y las mismas rotaciones, cada una con dos firmas o más.
    assert_eq!(cosigners.rotations().len(), light.rotations().len());
    for ((node_from, node_set), (light_from, light_set)) in cosigners.rotations().iter().zip(light.rotations()) {
        assert_eq!(node_from, light_from);
        assert_eq!(node_set.threshold(), light_set.threshold());
        assert!(node_set.threshold() >= 2, "one key alone must not finalize the mainnet");
        let node_keys: Vec<_> = node_set
            .keys()
            .iter()
            .map(|key| (hex::encode(key.ed25519().as_bytes()), hex::encode(key.mldsa().to_bytes())))
            .collect();
        let light_keys: Vec<_> = light_set.keys().iter().map(|key| key.to_hex()).collect();
        assert_eq!(node_keys, light_keys);
    }
}

/// Una rotación por altura en un archivo de autoridad: el nodo y
/// `zoka-light` leen el mismo archivo y aceptan y rechazan lo mismo a cada
/// lado de la altura.
#[test]
fn a_rotation_in_the_authority_file_means_the_same_in_both() {
    use crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID as CHAIN;
    let signing: Vec<HybridSigningKey> = (0u8..4)
        .map(|i| {
            let ed25519 = ed25519_dalek::SigningKey::from_bytes(&[50 + i; 32]);
            HybridSigningKey::from_parts(ed25519, &[60 + i; zoka_pq::ML_DSA_65_SEED_BYTES]).unwrap()
        })
        .collect();
    let key = |i: usize| {
        let public = signing[i].verifying_key();
        serde_json::json!({
            "label": format!("key {i}"),
            "ed25519": hex::encode(public.ed25519().as_bytes()),
            "mldsa65": hex::encode(public.mldsa().to_bytes()),
        })
    };
    // Hasta el 99 firman 0, 1 y 2; desde el 100 sale la 0 y entra la 3.
    let file = serde_json::json!({
        "schema": "zoka-quantic-checkpoint-authority-v1",
        "chain_id": CHAIN,
        "threshold": 2,
        "keys": [key(0), key(1), key(2)],
        "rotations": [{"from_height": 100, "threshold": 2, "keys": [key(1), key(2), key(3)]}],
    })
    .to_string();
    // The mainnet signs its block 1: both sides carry the same one.
    let genesis = "0e".repeat(32);
    let node = crate::checkpoint_authority::authority_keys_from_file(&file, CHAIN)
        .unwrap()
        .unwrap()
        .on_genesis(&genesis)
        .unwrap();
    let light = zoka_light::checkpoint::authority_from_file(&file, CHAIN)
        .unwrap()
        .unwrap()
        .on_genesis(&genesis)
        .unwrap();
    assert_eq!(light.rotations().len(), 1);
    assert!(zoka_light::checkpoint::authority_from_file(&file, "zoka-other").is_err());

    let hash = "ab".repeat(32);
    let cosign = |i: usize, signer: u8, height: u64| {
        SignedCheckpoint::cosign_on_genesis(&signing[i], signer, CHAIN, Some(&genesis), height, &hash)
    };
    let pair = |a: (usize, u8), b: (usize, u8), height: u64| {
        let mut cp = cosign(a.0, a.1, height);
        assert!(cp.merge(&cosign(b.0, b.1, height)));
        cp
    };
    let both = |cp: &SignedCheckpoint| {
        let in_light = zoka_light::checkpoint::SignedCheckpoint::from_json(&serde_json::to_string(cp).unwrap())
            .unwrap()
            .verify_with(&light)
            .is_ok();
        let in_node = cp.verify(&node).is_ok();
        assert_eq!(in_node, in_light, "the node and zoka-light disagree at {}", cp.height);
        in_node
    };
    assert!(both(&pair((0, 0), (1, 1), 99)));
    assert!(!both(&pair((0, 0), (1, 1), 100)), "the retired key with its old place");
    assert!(both(&pair((1, 0), (3, 2), 100)));
    assert!(both(&pair((2, 1), (3, 2), 7_000)));
    assert!(!both(&pair((1, 0), (3, 2), 99)), "the new key before its height");
}

/// D12 de la hoja de la mainnet: se lanza con 2 de 3 del equipo y, desde una
/// altura, firman 4 de 6 con tres operadores de afuera. Desde ahí ni las tres
/// claves del equipo ni las tres de afuera alcanzan solas, en el nodo y en
/// `zoka-light` por igual.
#[test]
fn two_of_three_opens_to_four_of_six_and_neither_side_signs_alone() {
    use crate::checkpoint_authority::CheckpointError;
    use crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID as CHAIN;
    // 0, 1 y 2 son del equipo; 3, 4 y 5, los operadores de afuera.
    let signing: Vec<HybridSigningKey> = (0u8..6)
        .map(|i| {
            let ed25519 = ed25519_dalek::SigningKey::from_bytes(&[70 + i; 32]);
            HybridSigningKey::from_parts(ed25519, &[80 + i; zoka_pq::ML_DSA_65_SEED_BYTES]).unwrap()
        })
        .collect();
    let key = |i: usize| {
        let public = signing[i].verifying_key();
        serde_json::json!({
            "label": format!("key {i}"),
            "ed25519": hex::encode(public.ed25519().as_bytes()),
            "mldsa65": hex::encode(public.mldsa().to_bytes()),
        })
    };
    // Las del equipo conservan su lugar: 0, 1 y 2 antes y después.
    let file = serde_json::json!({
        "schema": "zoka-quantic-checkpoint-authority-v1",
        "chain_id": CHAIN,
        "threshold": 2,
        "keys": [key(0), key(1), key(2)],
        "rotations": [{
            "from_height": 100,
            "threshold": 4,
            "keys": [key(0), key(1), key(2), key(3), key(4), key(5)],
            "note": "three independent operators join",
        }],
    })
    .to_string();
    // The mainnet signs its block 1: both sides carry the same one.
    let genesis = "0f".repeat(32);
    let node = crate::checkpoint_authority::authority_keys_from_file(&file, CHAIN)
        .unwrap()
        .unwrap()
        .on_genesis(&genesis)
        .unwrap();
    let light = zoka_light::checkpoint::authority_from_file(&file, CHAIN)
        .unwrap()
        .unwrap()
        .on_genesis(&genesis)
        .unwrap();
    assert_eq!((light.at(99).threshold(), light.at(99).keys().len()), (2, 3));
    assert_eq!((light.at(100).threshold(), light.at(100).keys().len()), (4, 6));

    let hash = "cd".repeat(32);
    let cosign = |i: usize, height: u64| {
        SignedCheckpoint::cosign_on_genesis(&signing[i], i as u8, CHAIN, Some(&genesis), height, &hash)
    };
    let signed = |who: &[usize], height: u64| {
        let mut cp = cosign(who[0], height);
        for &i in &who[1..] {
            assert!(cp.merge(&cosign(i, height)));
        }
        cp
    };
    let both = |cp: &SignedCheckpoint| {
        let in_light = zoka_light::checkpoint::SignedCheckpoint::from_json(&serde_json::to_string(cp).unwrap())
            .unwrap()
            .verify_with(&light)
            .is_ok();
        let in_node = cp.verify(&node).is_ok();
        assert_eq!(in_node, in_light, "the node and zoka-light disagree at {}", cp.height);
        in_node
    };
    assert!(both(&signed(&[0, 1], 99)), "two of the team before the height");
    assert!(!both(&signed(&[3, 4, 5], 99)), "the operators before their height");
    assert!(!both(&signed(&[0, 1], 100)), "two of six");
    assert!(!both(&signed(&[0, 1, 2], 100)), "the whole team alone");
    assert!(!both(&signed(&[3, 4, 5], 100)), "the three operators alone");
    assert!(both(&signed(&[0, 1, 2, 4], 100)), "the team and one operator");
    assert!(both(&signed(&[1, 2, 3, 5], 9_000)), "two and two");
    assert!(both(&signed(&[0, 1, 2, 3, 4, 5], 100)), "all six");
    assert_eq!(
        signed(&[0, 1, 2], 100).verify(&node),
        Err(CheckpointError::Incomplete { have: 3, need: 4 })
    );
    assert_eq!(
        zoka_light::checkpoint::SignedCheckpoint::from_json(&serde_json::to_string(&signed(&[3, 4, 5], 100)).unwrap())
            .unwrap()
            .verify_with(&light),
        Err(zoka_light::checkpoint::CheckpointError::Incomplete { have: 3, need: 4 })
    );
}

/// The mainnet's genesis is fixed in two places, `economics` and
/// `zoka-light` (`scripts/mainnet-genesis.py` sets both), and both agree on
/// which chains sign theirs.
#[test]
fn the_light_crate_has_the_mainnet_genesis_the_node_compiles() {
    use crate::economics::{QUANTIC_PQ_MAINNET_CHAIN_ID, QUANTIC_PQ_MAINNET_GENESIS, QUANTIC_PQ_REGTEST_CHAIN_ID};
    assert_eq!(QUANTIC_PQ_MAINNET_GENESIS, zoka_light::checkpoint::QUANTIC_PQ_MAINNET_GENESIS);
    for chain in [
        QUANTIC_PQ_MAINNET_CHAIN_ID,
        QUANTIC_PQ_TESTNET_CHAIN_ID,
        QUANTIC_PQ_TESTNET_V2_CHAIN_ID,
        QUANTIC_PQ_REGTEST_CHAIN_ID,
    ] {
        assert_eq!(
            crate::checkpoint_authority::signs_genesis(chain),
            zoka_light::checkpoint::signs_genesis(chain),
            "{chain}"
        );
    }
}

/// A mainnet checkpoint signed by the node over one block 1: both accept it
/// over that genesis and both refuse it over another, without one, or signed
/// as the testnet signs. Version 3 (the mainnet's) and version 2 alike.
#[test]
fn a_checkpoint_over_a_genesis_means_the_same_in_both() {
    use crate::checkpoint_authority::CheckpointError;
    use crate::economics::QUANTIC_PQ_MAINNET_CHAIN_ID as CHAIN;
    let signing: Vec<HybridSigningKey> = (0u8..3)
        .map(|i| {
            let ed25519 = ed25519_dalek::SigningKey::from_bytes(&[110 + i; 32]);
            HybridSigningKey::from_parts(ed25519, &[120 + i; zoka_pq::ML_DSA_65_SEED_BYTES]).unwrap()
        })
        .collect();
    let file = serde_json::json!({
        "schema": "zoka-quantic-checkpoint-authority-v1",
        "chain_id": CHAIN,
        "threshold": 2,
        "keys": signing.iter().enumerate().map(|(i, key)| {
            let public = key.verifying_key();
            serde_json::json!({
                "label": format!("key {i}"),
                "ed25519": hex::encode(public.ed25519().as_bytes()),
                "mldsa65": hex::encode(public.mldsa().to_bytes()),
            })
        }).collect::<Vec<_>>(),
    })
    .to_string();
    let node = crate::checkpoint_authority::authority_keys_from_file(&file, CHAIN).unwrap().unwrap();
    let light = zoka_light::checkpoint::authority_from_file(&file, CHAIN).unwrap().unwrap();
    let (a, b) = ("ab".repeat(32), "cd".repeat(32));
    let hash = "ef".repeat(32);

    let pair = |genesis: Option<&str>| {
        let mut cp = SignedCheckpoint::cosign_on_genesis(&signing[0], 0, CHAIN, genesis, 50, &hash);
        assert!(cp.merge(&SignedCheckpoint::cosign_on_genesis(&signing[2], 2, CHAIN, genesis, 50, &hash)));
        cp
    };
    // Both verify `cp` with the keys over `genesis` (none: as compiled before it).
    let both = |cp: &SignedCheckpoint, genesis: Option<&str>| {
        let (node, light) = match genesis {
            Some(genesis) => (
                node.clone().on_genesis(genesis).unwrap(),
                light.clone().on_genesis(genesis).unwrap(),
            ),
            None => (node.clone(), light.clone()),
        };
        let in_light = zoka_light::checkpoint::SignedCheckpoint::from_json(&serde_json::to_string(cp).unwrap())
            .unwrap()
            .verify_with(&light);
        let in_node = cp.verify(&node);
        assert_eq!(in_node.is_ok(), in_light.is_ok(), "the node and zoka-light disagree: {in_node:?} {in_light:?}");
        if matches!(in_node, Err(CheckpointError::NoGenesis(_))) {
            assert!(matches!(in_light, Err(zoka_light::checkpoint::CheckpointError::NoGenesis(_))));
        }
        in_node
    };
    assert_eq!(both(&pair(Some(&a)), Some(&a)), Ok(()));
    assert_eq!(both(&pair(Some(&a)), Some(&b)), Err(CheckpointError::BadSignature));
    assert_eq!(both(&pair(Some(&a)), None), Err(CheckpointError::NoGenesis(CHAIN.into())));
    assert_eq!(both(&pair(None), Some(&a)), Err(CheckpointError::BadSignature));
    assert_eq!(both(&pair(Some(&b)), Some(&b)), Ok(()));

    // Version 2: one hybrid key, as a single-key rehearsal would sign.
    let key = &signing[1];
    let public = key.verifying_key();
    let node_single = AuthorityKeys::hybrid_key(*public.ed25519(), public.mldsa().clone());
    let light_single = zoka_light::checkpoint::Authority::single(
        zoka_light::checkpoint::AuthorityKey::from_hex(
            &hex::encode(public.ed25519().as_bytes()),
            &hex::encode(public.mldsa().to_bytes()),
        )
        .unwrap(),
    );
    for (signed_over, checked_over, holds) in [(&a, &a, true), (&a, &b, false)] {
        let cp = SignedCheckpoint::sign_hybrid_on_genesis(key, CHAIN, Some(signed_over), 50, &hash);
        let in_node = cp.verify(&node_single.clone().on_genesis(checked_over).unwrap()).is_ok();
        let in_light = zoka_light::checkpoint::SignedCheckpoint::from_json(&serde_json::to_string(&cp).unwrap())
            .unwrap()
            .verify_with(&light_single.clone().on_genesis(checked_over).unwrap())
            .is_ok();
        assert_eq!((in_node, in_light), (holds, holds));
    }
}

#[test]
fn the_real_checkpoint_verifies_in_both() {
    let node: SignedCheckpoint = serde_json::from_str(REAL).unwrap();
    node.verify_for_declared_chain().unwrap();
    zoka_light::checkpoint::SignedCheckpoint::from_json(REAL)
        .unwrap()
        .verify_for_declared_chain()
        .unwrap();
}

#[test]
fn what_the_node_signs_both_accept_and_a_change_both_refuse() {
    let ed25519 = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let key = HybridSigningKey::from_parts(ed25519, &[9; zoka_pq::ML_DSA_65_SEED_BYTES]).unwrap();
    let verifying = key.verifying_key();
    let node_keys = AuthorityKeys::hybrid_key(*verifying.ed25519(), verifying.mldsa().clone());
    let light_key = zoka_light::checkpoint::AuthorityKey::from_hex(
        &hex::encode(verifying.ed25519().as_bytes()),
        &hex::encode(verifying.mldsa().to_bytes()),
    )
    .unwrap();

    let signed = SignedCheckpoint::sign_hybrid(&key, QUANTIC_PQ_TESTNET_CHAIN_ID, 4022, &"ab".repeat(32));
    let light = zoka_light::checkpoint::SignedCheckpoint::from_json(&serde_json::to_string(&signed).unwrap()).unwrap();
    signed.verify(&node_keys).unwrap();
    light.verify(&light_key).unwrap();

    for change in 0..3 {
        let mut node = signed.clone();
        let mut lite = light.clone();
        match change {
            0 => {
                node.height += 1;
                lite.height += 1;
            }
            1 => {
                node.block_hash = "cd".repeat(32);
                lite.block_hash = "cd".repeat(32);
            }
            _ => {
                node.chain_id = "zoka-quantic-testnet-v1".into();
                lite.chain_id = "zoka-quantic-testnet-v1".into();
            }
        }
        assert!(node.verify(&node_keys).is_err(), "node accepted change {change}");
        assert!(lite.verify(&light_key).is_err(), "zoka-light accepted change {change}");
    }
}

#[test]
fn address_records_built_by_either_verify_in_the_other() {
    let account = Account::from_seed(&[5; 32], 2, 0).unwrap();
    let full = account.address();

    let light = zoka_light::directory::AddressRecord::new(&full, 12_345).unwrap();
    let as_node: stark_directory::AddressRecord =
        serde_json::from_str(&serde_json::to_string(&light).unwrap()).unwrap();
    as_node.verify(2).unwrap();

    let node = stark_directory::AddressRecord::new(&full).unwrap();
    let as_light: zoka_light::directory::AddressRecord =
        serde_json::from_str(&serde_json::to_string(&node).unwrap()).unwrap();
    as_light.verify(2).unwrap();

    // Una estampilla que no vale para zoka-light tampoco vale para el nodo.
    let (_, short) = light.verify(2).unwrap();
    let bad = (0u64..)
        .find(|stamp| !zoka_light::directory::stamp_is_valid(&short, *stamp))
        .unwrap();
    assert!(!stark_directory::stamp_is_valid(&short, bad));
}

/// La autoridad de k de n de la testnet v3 es la misma en los dos: las mismas
/// claves, en el mismo orden, y el mismo umbral.
#[test]
fn the_light_crate_has_the_cosigners_the_node_compiles() {
    let node = authority_keys_for_chain(QUANTIC_PQ_TESTNET_CHAIN_ID).unwrap();
    let cosigners = node.cosigners.as_ref().expect("the v3 testnet is k of n");
    let light = zoka_light::checkpoint::Authority::for_chain(QUANTIC_PQ_TESTNET_CHAIN_ID).unwrap();
    assert!(light.is_cosigned());
    assert_eq!(cosigners.threshold(), light.threshold());
    let node_keys: Vec<(String, String)> = cosigners
        .keys()
        .iter()
        .map(|key| (hex::encode(key.ed25519().as_bytes()), hex::encode(key.mldsa().to_bytes())))
        .collect();
    let light_keys: Vec<(String, String)> = light.keys().iter().map(|key| key.to_hex()).collect();
    assert_eq!(node_keys, light_keys);
    // La v2 sigue siendo de una clave en los dos.
    let v2 = zoka_light::checkpoint::Authority::for_chain(QUANTIC_PQ_TESTNET_V2_CHAIN_ID).unwrap();
    assert!(!v2.is_cosigned());
    assert!(authority_keys_for_chain(QUANTIC_PQ_TESTNET_V2_CHAIN_ID)
        .unwrap()
        .cosigners
        .is_none());
}

/// Dos de tres: lo que junta el nodo vale en `zoka-light`; una sola firma,
/// una ajena o una cambiada no valen en ninguno.
#[test]
fn a_cosigned_checkpoint_verifies_in_both_and_a_partial_in_neither() {
    let signing: Vec<HybridSigningKey> = (0u8..3)
        .map(|i| {
            let ed25519 = ed25519_dalek::SigningKey::from_bytes(&[30 + i; 32]);
            HybridSigningKey::from_parts(ed25519, &[40 + i; zoka_pq::ML_DSA_65_SEED_BYTES]).unwrap()
        })
        .collect();
    let public: Vec<_> = signing.iter().map(HybridSigningKey::verifying_key).collect();
    let node_keys = AuthorityKeys::cosigned(Cosigners::new(public.clone(), 2).unwrap());
    let light_keys = zoka_light::checkpoint::Authority::cosigned(
        public
            .iter()
            .map(|key| {
                zoka_light::checkpoint::AuthorityKey::from_hex(
                    &hex::encode(key.ed25519().as_bytes()),
                    &hex::encode(key.mldsa().to_bytes()),
                )
                .unwrap()
            })
            .collect(),
        2,
    )
    .unwrap();
    let hash = "ab".repeat(32);
    let one = SignedCheckpoint::cosign(&signing[0], 0, QUANTIC_PQ_TESTNET_CHAIN_ID, 4020, &hash);
    let light = |cp: &SignedCheckpoint| {
        zoka_light::checkpoint::SignedCheckpoint::from_json(&serde_json::to_string(cp).unwrap())
            .unwrap()
            .verify_with(&light_keys)
    };
    assert!(one.verify(&node_keys).is_err());
    assert_eq!(
        light(&one),
        Err(zoka_light::checkpoint::CheckpointError::Incomplete { have: 1, need: 2 })
    );
    let mut both = one.clone();
    assert!(both.merge(&SignedCheckpoint::cosign(
        &signing[2],
        2,
        QUANTIC_PQ_TESTNET_CHAIN_ID,
        4020,
        &hash
    )));
    both.verify(&node_keys).unwrap();
    light(&both).unwrap();
    for change in 0..3 {
        let mut changed = both.clone();
        match change {
            0 => changed.height += 1,
            1 => changed.cosignatures[1].signer = 1,
            _ => changed.cosignatures[0].ed25519 = changed.cosignatures[1].ed25519.clone(),
        }
        assert!(changed.verify(&node_keys).is_err(), "node accepted change {change}");
        assert!(light(&changed).is_err(), "zoka-light accepted change {change}");
    }
}
