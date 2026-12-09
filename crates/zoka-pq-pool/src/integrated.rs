//! Direcciones integradas: la dirección corta de una billetera más un código de
//! cliente (`tag`, 8 bytes), para que un exchange reciba en una sola billetera
//! y sepa de qué cliente es cada depósito.
//!
//! Quien paga a una dirección integrada resuelve la dirección completa como con
//! una corta (la trae un nodo y se comprueba contra el resumen) y escribe el
//! código en el memo, cifrado como todo el memo: `zoka-tag:<número>`, y si
//! quiere, un memo propio en la línea siguiente. Como el código es parte de la
//! dirección, nadie se olvida de ponerlo. Cambia el formato de las direcciones,
//! no el consenso: el pago es un pago común.
//!
//! Las direcciones integradas de una misma billetera llevan el mismo resumen,
//! así que cualquiera ve que son del mismo dueño, como las integradas de Monero:
//! están pensadas para exchanges, no para ocultar a sus clientes entre sí.
//!
//! En la mainnet no hay una forma aparte: toda dirección pública lleva el
//! campo del código ([`crate::wallet::PUBLIC_ADDRESS_CHARS`] caracteres
//! siempre). La de una billetera tiene código 0 y es su dirección corta; la
//! de un cliente de un exchange tiene un código distinto de 0 y es esta.

use crate::{
    model::check_network,
    wallet::{
        decode_public, digest, encode_public, has_public_form, Address, ShortAddress, MEMO_BYTES,
    },
    Error,
};

/// Cómo empieza el memo de un pago a una dirección integrada.
pub const TAG_MEMO_PREFIX: &str = "zoka-tag:";
const VERSION: u8 = 1;
const CHECK_DOMAIN: &[u8; 16] = b"ZokaPQIntegr2___";

/// `zqtesti2` o `zqregtesti2`: no empieza como la corta (`zqtest2`), así
/// que una billetera vieja la rechaza en vez de leerla mal. En la mainnet,
/// `ZQ`: la misma forma que cualquier dirección pública.
pub fn integrated_prefix(network: u8) -> &'static str {
    match network {
        1 => crate::wallet::address_prefix(1),
        2 => "zqtesti2",
        _ => "zqregtesti2",
    }
}

/// Si `tag` puede ser el código de una dirección integrada de `network`. En
/// la mainnet el 0 no: una dirección con código 0 es la de la billetera.
pub fn tag_allowed(network: u8, tag: u64) -> bool {
    tag != 0 || !has_public_form(network)
}

/// Un código al azar que sirve en `network`.
pub fn random_tag(network: u8) -> Result<u64, Error> {
    loop {
        let tag = u64::from_le_bytes(crate::wallet::fresh::<8>()?);
        if tag_allowed(network, tag) {
            return Ok(tag);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IntegratedAddress {
    pub short: ShortAddress,
    pub tag: u64,
}

impl IntegratedAddress {
    pub fn new(short: ShortAddress, tag: u64) -> Self {
        Self { short, tag }
    }

    pub fn network(&self) -> u8 {
        self.short.network
    }

    /// En la mainnet, la dirección pública con este código (con el código 0
    /// sería la corta: ver [`tag_allowed`]).
    pub fn encode(&self) -> String {
        if has_public_form(self.short.network) {
            return encode_public(self.short.network, &self.short.digest, self.tag);
        }
        let prefix = integrated_prefix(self.short.network);
        let mut data = vec![VERSION];
        data.extend(self.short.digest);
        data.extend(self.tag.to_be_bytes());
        let check = digest(CHECK_DOMAIN, &[prefix.as_bytes(), &data]);
        data.extend(&check[..4]);
        format!("{prefix}{}", bs58::encode(data).into_string())
    }

    /// En la mainnet, solo una dirección pública con código distinto de 0.
    pub fn decode(text: &str, network: u8) -> Result<Self, Error> {
        check_network(network)?;
        if has_public_form(network) {
            let (digest, tag) = decode_public(text, network)?;
            if !tag_allowed(network, tag) {
                return Err(Error::Encoding);
            }
            return Ok(Self {
                short: ShortAddress { network, digest },
                tag,
            });
        }
        let prefix = integrated_prefix(network);
        let body = text.strip_prefix(prefix).ok_or(Error::Network)?;
        if body.len() > 80 {
            return Err(Error::Encoding);
        }
        let raw = bs58::decode(body).into_vec().map_err(|_| Error::Encoding)?;
        if raw.len() != 1 + 32 + 8 + 4 || raw[0] != VERSION {
            return Err(Error::Encoding);
        }
        let check = digest(CHECK_DOMAIN, &[prefix.as_bytes(), &raw[..41]]);
        if raw[41..] != check[..4] {
            return Err(Error::Encoding);
        }
        Ok(Self {
            short: ShortAddress {
                network,
                digest: raw[1..33].try_into().map_err(|_| Error::Encoding)?,
            },
            tag: u64::from_be_bytes(raw[33..41].try_into().map_err(|_| Error::Encoding)?),
        })
    }
}

/// El memo de un pago a una dirección integrada: el código y, si hay, el memo
/// de quien paga en la línea siguiente. Falla si no entra en el memo.
pub fn tag_memo(tag: u64, note: &str) -> Result<String, Error> {
    if note.contains('\0') {
        return Err(Error::Ledger("a memo cannot contain a NUL character"));
    }
    let text = if note.is_empty() {
        format!("{TAG_MEMO_PREFIX}{tag}")
    } else {
        format!("{TAG_MEMO_PREFIX}{tag}\n{note}")
    };
    if text.len() > MEMO_BYTES {
        return Err(Error::Ledger("the memo is longer than 512 bytes"));
    }
    Ok(text)
}

/// El código de un memo que escribió [`tag_memo`], si lo tiene. Solo la forma
/// canónica: dígitos sin ceros a la izquierda, que entren en 64 bits.
pub fn memo_tag(memo: &str) -> Option<u64> {
    let rest = memo.strip_prefix(TAG_MEMO_PREFIX)?;
    let digits = rest.split('\n').next().unwrap_or_default();
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    digits.parse().ok()
}

/// El texto del que sale el Zoka ID de `text` (`docs/ZOKA-ID.md`), si es una
/// dirección de `network`. En la mainnet, la dirección pública tal como se
/// escribe, con su código: cada dirección de depósito tiene su propio ID, y
/// un programa que cambie solo el código no puede conservarlo. En las otras
/// redes, la corta sin el código, como hasta ahora. Una dirección completa
/// da el ID de su corta.
pub fn zoka_id_input(text: &str, network: u8) -> Option<String> {
    let text = text.trim();
    if let Ok(full) = Address::decode(text, network) {
        return full.short().ok();
    }
    if let Ok(short) = ShortAddress::decode(text, network) {
        return Some(short.encode());
    }
    let integrated = IntegratedAddress::decode(text, network).ok()?;
    Some(if has_public_form(network) {
        integrated.encode()
    } else {
        integrated.short.encode()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::{Account, Address, PUBLIC_ADDRESS_CHARS};

    #[test]
    fn an_integrated_address_round_trips_on_every_network_and_is_not_a_plain_one() {
        for network in [1u8, 2, 3] {
            let account = Account::from_seed(&[21; 32], network, 0).unwrap();
            let full = account.address();
            let short = full.short_address().unwrap();
            for tag in [0, 1, 42, u64::MAX] {
                if !tag_allowed(network, tag) {
                    continue;
                }
                let text = IntegratedAddress::new(short, tag).encode();
                assert!(text.starts_with(integrated_prefix(network)));
                assert!(text.len() < 90, "{} characters", text.len());
                let back = IntegratedAddress::decode(&text, network).unwrap();
                assert_eq!(back, IntegratedAddress::new(short, tag));
                assert!(back.short.matches(&full));
                // The plain decoders refuse it instead of misreading it.
                assert!(ShortAddress::decode(&text, network).is_err());
                assert!(Address::decode(&text, network).is_err());
            }
            let text = IntegratedAddress::new(short, 7).encode();
            let other = if network == 2 { 1 } else { 2 };
            assert!(IntegratedAddress::decode(&text, other).is_err());
            assert!(IntegratedAddress::decode(&short.encode(), network).is_err());
        }
    }

    #[test]
    fn a_changed_character_or_tag_breaks_the_checksum() {
        let account = Account::from_seed(&[22; 32], 2, 0).unwrap();
        let short = account.address().short_address().unwrap();
        let text = IntegratedAddress::new(short, 123_456).encode();
        let prefix = integrated_prefix(2);
        let body: Vec<char> = text[prefix.len()..].chars().collect();
        for at in [0, body.len() / 2, body.len() - 1] {
            let mut changed = body.clone();
            changed[at] = if changed[at] == 'a' { 'b' } else { 'a' };
            let changed: String = prefix.chars().chain(changed).collect();
            assert!(IntegratedAddress::decode(&changed, 2).is_err(), "position {at}");
        }
    }

    #[test]
    fn the_tag_travels_in_the_memo_with_or_without_a_note() {
        assert_eq!(tag_memo(42, "").unwrap(), "zoka-tag:42");
        assert_eq!(tag_memo(42, "invoice 7").unwrap(), "zoka-tag:42\ninvoice 7");
        assert_eq!(memo_tag("zoka-tag:42"), Some(42));
        assert_eq!(memo_tag("zoka-tag:42\ninvoice 7"), Some(42));
        assert_eq!(memo_tag(&tag_memo(u64::MAX, "x").unwrap()), Some(u64::MAX));
        assert_eq!(memo_tag("zoka-tag:0"), Some(0));
        for not_a_tag in [
            "",
            "hello",
            "zoka-tag:",
            "zoka-tag:007",
            "zoka-tag:-1",
            "zoka-tag:1a",
            "zoka-tag:18446744073709551616",
            " zoka-tag:1",
            "ZOKA-TAG:1",
        ] {
            assert_eq!(memo_tag(not_a_tag), None, "{not_a_tag:?}");
        }
        assert!(tag_memo(1, &"x".repeat(MEMO_BYTES)).is_err());
        assert!(tag_memo(1, "a\0b").is_err());
    }

    #[test]
    fn every_mainnet_address_has_one_form_and_one_length() {
        assert_eq!(PUBLIC_ADDRESS_CHARS, 63);
        for seed in 0u8..12 {
            let full = Account::from_seed(&[seed; 32], 1, 0).unwrap().address();
            let full_text = full.encode().unwrap();
            assert!(full_text.starts_with("ZQKEY"), "{full_text}");
            let short = full.short_address().unwrap();
            let plain = short.encode();
            assert!(plain.starts_with("ZQ") && !plain.starts_with("ZQK"), "{plain}");
            assert_eq!(plain.len(), PUBLIC_ADDRESS_CHARS, "{plain}");
            assert_eq!(ShortAddress::decode(&plain, 1).unwrap(), short);
            // Code 0 is the wallet's own address, never a customer's.
            assert_eq!(IntegratedAddress::new(short, 0).encode(), plain);
            assert!(IntegratedAddress::decode(&plain, 1).is_err());
            for tag in [1, 2, 42, 1 << 32, u64::MAX] {
                let coded = IntegratedAddress::new(short, tag).encode();
                assert_eq!(coded.len(), PUBLIC_ADDRESS_CHARS, "{coded}");
                assert!(coded.starts_with("ZQ") && !coded.starts_with("ZQK"), "{coded}");
                let back = IntegratedAddress::decode(&coded, 1).unwrap();
                assert_eq!(back, IntegratedAddress::new(short, tag));
                assert!(ShortAddress::decode(&coded, 1).is_err());
                assert!(Address::decode(&coded, 1).is_err());
            }
            // The full address is no public one, and the testnet reads none.
            assert!(ShortAddress::decode(&full_text, 1).is_err());
            assert!(IntegratedAddress::decode(&full_text, 1).is_err());
            for text in [&plain, &full_text] {
                assert!(ShortAddress::decode(text, 2).is_err());
                assert!(IntegratedAddress::decode(text, 2).is_err());
                assert!(Address::decode(text, 2).is_err());
            }
        }
        // The extremes keep the length too.
        for digest in [[0u8; 32], [0xff; 32]] {
            for tag in [0, u64::MAX] {
                let short = ShortAddress { network: 1, digest };
                let text = IntegratedAddress::new(short, tag).encode();
                assert_eq!(text.len(), PUBLIC_ADDRESS_CHARS, "{text}");
            }
        }
    }

    #[test]
    fn a_mainnet_address_with_a_changed_character_is_refused() {
        let short = Account::from_seed(&[23; 32], 1, 0).unwrap().address().short_address().unwrap();
        for text in [short.encode(), IntegratedAddress::new(short, 987_654).encode()] {
            let body: Vec<char> = text[2..].chars().collect();
            for at in [0, body.len() / 2, body.len() - 1] {
                let mut changed = body.clone();
                changed[at] = if changed[at] == 'a' { 'b' } else { 'a' };
                let changed: String = "ZQ".chars().chain(changed).collect();
                assert!(ShortAddress::decode(&changed, 1).is_err(), "position {at}");
                assert!(IntegratedAddress::decode(&changed, 1).is_err(), "position {at}");
            }
        }
        assert!(ShortAddress::decode(&short.encode().to_lowercase(), 1).is_err());
    }

    #[test]
    fn a_mainnet_customer_code_is_never_zero() {
        assert!(!tag_allowed(1, 0));
        assert!(tag_allowed(1, 1));
        assert!(tag_allowed(2, 0));
        assert!(tag_allowed(3, 0));
        for _ in 0..64 {
            assert_ne!(random_tag(1).unwrap(), 0);
        }
    }

    #[test]
    fn the_zoka_id_covers_the_code_only_on_the_mainnet() {
        for network in [1u8, 2] {
            let full = Account::from_seed(&[24; 32], network, 0).unwrap().address();
            let short = full.short_address().unwrap();
            let one = IntegratedAddress::new(short, 7).encode();
            let other = IntegratedAddress::new(short, 8).encode();
            assert_eq!(zoka_id_input(&full.encode().unwrap(), network), Some(short.encode()));
            assert_eq!(zoka_id_input(&short.encode(), network), Some(short.encode()));
            if network == 1 {
                assert_eq!(zoka_id_input(&one, network), Some(one.clone()));
                assert_ne!(zoka_id_input(&one, network), zoka_id_input(&other, network));
            } else {
                assert_eq!(zoka_id_input(&one, network), Some(short.encode()));
                assert_eq!(zoka_id_input(&one, network), zoka_id_input(&other, network));
            }
            assert_eq!(zoka_id_input(&format!("  {one}\n"), network), zoka_id_input(&one, network));
            assert_eq!(zoka_id_input("ZQnothing", network), None);
            assert_eq!(zoka_id_input(&one, 3), None);
        }
    }
}

#[cfg(test)]
mod vector {
    use super::*;

    /// The fixed vector every app checks against: the testnet short address
    /// of test seed 2 (the one ZSilent's tests use) with tag 42.
    pub const SHORT: &str = "zqtest22m1iDEYKpaemBFZMVj2k1SAzEV9BGL1uFXRZVABUrvAYuHQRbj";
    pub const TAG_42: &str = "zqtesti23jYjdoHfKWvz5DDUPwYYXACN7eAWX8qdEVQRw5uAGAeCskj7rGtZtrKFb16E2";

    #[test]
    fn the_shared_vector_stays_the_same() {
        let short = ShortAddress::decode(SHORT, 2).unwrap();
        assert_eq!(IntegratedAddress::new(short, 42).encode(), TAG_42);
        let back = IntegratedAddress::decode(TAG_42, 2).unwrap();
        assert_eq!((back.short, back.tag), (short, 42));
    }

    /// The same seed on the mainnet: its address (code 0) and code 42.
    pub const MAINNET: &str = "ZQ2ywrjCmqnKp8qSKRny1NtswTYki31scU9nqPJCKZuvzHvpP4AHbwYzSNheS9c";
    pub const MAINNET_TAG_42: &str =
        "ZQ2ywrjCmqnKp8qSKRny1NtswTYki31scU9nqPJCKZuvzHvpP4AHbwYzX6arr8v";

    #[test]
    fn the_shared_mainnet_vector_stays_the_same() {
        use crate::wallet::Account;
        let full = Account::from_seed(&[2; 32], 1, 0).unwrap().address();
        assert!(full.encode().unwrap().starts_with("ZQKEY"));
        let short = full.short_address().unwrap();
        assert_eq!(short.encode(), MAINNET);
        assert_eq!(IntegratedAddress::new(short, 42).encode(), MAINNET_TAG_42);
        assert_eq!(ShortAddress::decode(MAINNET, 1).unwrap(), short);
        let back = IntegratedAddress::decode(MAINNET_TAG_42, 1).unwrap();
        assert_eq!((back.short, back.tag), (short, 42));
        assert_eq!(zoka_id_input(MAINNET_TAG_42, 1).as_deref(), Some(MAINNET_TAG_42));
        assert_eq!(zoka_id_input(TAG_42, 2).as_deref(), Some(SHORT));
    }
}

