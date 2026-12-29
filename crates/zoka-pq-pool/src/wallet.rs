//! Curve-free ownership tags and hybrid-encrypted, fixed-size note envelopes.
use crate::{
    crypto::Digest,
    model::{check_network, keyed_nullifiers, Note, SpendKey},
    Error,
};
use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit};
use rand::TryRng;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;
use zoka_pq::{XWingCiphertext, XWingPublicKey, XWingSecretKey, X_WING_CIPHERTEXT_BYTES};

pub const MEMO_BYTES: usize = 512;
/// Version byte, owner, rho, rcm, value and memo.
const PLAINTEXT_BYTES: usize = 1 + 64 + 64 + 64 + 8 + MEMO_BYTES;
pub const SEALED_NOTE_BYTES: usize = PLAINTEXT_BYTES + 16;

pub(crate) fn digest(domain: &[u8; 16], parts: &[&[u8]]) -> [u8; 32] {
    let mut state = blake2b_simd::Params::new()
        .hash_length(32)
        .personal(domain)
        .to_state();
    for part in parts {
        state.update(part);
    }
    state.finalize().as_bytes().try_into().unwrap()
}
pub(crate) fn fresh<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    rand::rngs::SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Error::Encryption)?;
    Ok(bytes)
}

/// A digest of fresh randomness, every word a canonical field element.
pub(crate) fn random_digest() -> Result<Digest, Error> {
    use p3_field::PrimeField32;
    let entropy = fresh::<64>()?;
    Ok(Digest(std::array::from_fn(|i| {
        u32::from_le_bytes(entropy[i * 4..i * 4 + 4].try_into().unwrap())
            % crate::crypto::F::ORDER_U32
    })))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub network: u8,
    pub owner: Digest,
    pub xwing: Vec<u8>,
}
impl Address {
    pub fn validate(&self) -> Result<(), Error> {
        check_network(self.network)?;
        let _ = self.owner.fields()?;
        XWingPublicKey::from_bytes(&self.xwing).map_err(|_| Error::Encoding)?;
        Ok(())
    }
    fn prefix(&self) -> &'static str {
        full_prefix(self.network)
    }
    pub fn encode(&self) -> Result<String, Error> {
        self.validate()?;
        let mut payload = vec![2, self.network];
        for word in self.owner.0 {
            payload.extend(word.to_le_bytes());
        }
        payload.extend(&self.xwing);
        let check = digest(b"ZokaPQAddress2__", &[self.prefix().as_bytes(), &payload]);
        payload.extend(&check[..4]);
        Ok(format!(
            "{}{}",
            self.prefix(),
            bs58::encode(payload).into_string()
        ))
    }
    pub fn decode(text: &str, network: u8) -> Result<Self, Error> {
        check_network(network)?;
        let prefix = full_prefix(network);
        let body = text.strip_prefix(prefix).ok_or(Error::Network)?;
        if body.len() > 2100 {
            return Err(Error::Encoding);
        }
        let raw = bs58::decode(body).into_vec().map_err(|_| Error::Encoding)?;
        if raw.len() != 2 + 64 + zoka_pq::X_WING_PUBLIC_KEY_BYTES + 4 || raw[..2] != [2, network] {
            return Err(Error::Encoding);
        }
        let end = raw.len() - 4;
        let check = digest(b"ZokaPQAddress2__", &[prefix.as_bytes(), &raw[..end]]);
        if raw[end..] != check[..4] {
            return Err(Error::Encoding);
        }
        let owner = Digest(std::array::from_fn(|i| {
            u32::from_le_bytes(raw[2 + i * 4..6 + i * 4].try_into().unwrap())
        }));
        let result = Self {
            network,
            owner,
            xwing: raw[66..end].to_vec(),
        };
        result.validate()?;
        Ok(result)
    }
    pub fn short_address(&self) -> Result<ShortAddress, Error> {
        Ok(ShortAddress {
            network: self.network,
            digest: digest(b"ZokaPQShort2____", &[self.encode()?.as_bytes()]),
        })
    }
    pub fn short(&self) -> Result<String, Error> {
        Ok(self.short_address()?.encode())
    }
}

/// The mainnet's network number.
pub const MAINNET: u8 = 1;

/// `ZQ`, `zqtest2` or `zqregtest2`: what every address form of the network
/// starts with.
pub fn address_prefix(network: u8) -> &'static str {
    match network {
        MAINNET => "ZQ",
        2 => "zqtest2",
        _ => "zqregtest2",
    }
}

/// What a full address starts with: `ZQKEY` on the mainnet, so nobody takes
/// it for the address to share; the same as the short form elsewhere.
pub fn full_prefix(network: u8) -> &'static str {
    match network {
        MAINNET => "ZQKEY",
        other => address_prefix(other),
    }
}

/// Whether `network` writes its short and integrated addresses as one
/// public form of fixed length ([`PUBLIC_ADDRESS_CHARS`]): only the mainnet.
/// The testnet keeps the forms its wallets already show.
pub fn has_public_form(network: u8) -> bool {
    network == MAINNET
}

/// Characters of every mainnet public address: `ZQ` and 61 of Base58. The
/// version byte in front keeps the Base58 part at 61 characters for any
/// digest and code.
pub const PUBLIC_ADDRESS_CHARS: usize = 63;
const PUBLIC_VERSION: u8 = 1;
const PUBLIC_BYTES: usize = 1 + 32 + 8 + 4;
const PUBLIC_CHECK: &[u8; 16] = b"ZokaPQPublicZQ1_";

/// The mainnet public address: `ZQ`, then in Base58 a version byte, the
/// 32-byte digest of the full address, the 8-byte customer code (0 when there
/// is none) and a 4-byte checksum. A wallet's own address has code 0; an
/// exchange gives each customer the same digest with its own code.
pub(crate) fn encode_public(network: u8, digest: &[u8; 32], tag: u64) -> String {
    let prefix = address_prefix(network);
    let mut data = Vec::with_capacity(PUBLIC_BYTES);
    data.push(PUBLIC_VERSION);
    data.extend(digest);
    data.extend(tag.to_be_bytes());
    let check = self::digest(PUBLIC_CHECK, &[prefix.as_bytes(), &data]);
    data.extend(&check[..4]);
    format!("{prefix}{}", bs58::encode(data).into_string())
}

/// The digest and code of a mainnet public address.
pub(crate) fn decode_public(text: &str, network: u8) -> Result<([u8; 32], u64), Error> {
    check_network(network)?;
    if !has_public_form(network) {
        return Err(Error::Network);
    }
    let prefix = address_prefix(network);
    let body = text.strip_prefix(prefix).ok_or(Error::Network)?;
    if body.len() != PUBLIC_ADDRESS_CHARS - prefix.len() {
        return Err(Error::Encoding);
    }
    let raw = bs58::decode(body).into_vec().map_err(|_| Error::Encoding)?;
    if raw.len() != PUBLIC_BYTES || raw[0] != PUBLIC_VERSION {
        return Err(Error::Encoding);
    }
    let check = self::digest(PUBLIC_CHECK, &[prefix.as_bytes(), &raw[..41]]);
    if raw[41..] != check[..4] {
        return Err(Error::Encoding);
    }
    Ok((
        raw[1..33].try_into().map_err(|_| Error::Encoding)?,
        u64::from_be_bytes(raw[33..41].try_into().map_err(|_| Error::Encoding)?),
    ))
}

/// The digest of a full address string. Paying to it needs the full address,
/// fetched from a node and checked with [`ShortAddress::matches`]: whoever
/// serves it can withhold it, not change its keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShortAddress {
    pub network: u8,
    pub digest: [u8; 32],
}
impl ShortAddress {
    /// On the mainnet, the public address with code 0.
    pub fn encode(&self) -> String {
        if has_public_form(self.network) {
            return encode_public(self.network, &self.digest, 0);
        }
        let prefix = address_prefix(self.network);
        let check = digest(b"ZokaPQShortSum2_", &[prefix.as_bytes(), &self.digest]);
        let mut data = self.digest.to_vec();
        data.extend(&check[..4]);
        format!("{prefix}{}", bs58::encode(data).into_string())
    }
    /// On the mainnet, only a public address with code 0: one with a
    /// customer code is an [`crate::integrated::IntegratedAddress`].
    pub fn decode(text: &str, network: u8) -> Result<Self, Error> {
        check_network(network)?;
        if has_public_form(network) {
            let (digest, tag) = decode_public(text, network)?;
            if tag != 0 {
                return Err(Error::Encoding);
            }
            return Ok(Self { network, digest });
        }
        let prefix = address_prefix(network);
        let body = text.strip_prefix(prefix).ok_or(Error::Network)?;
        if body.len() > 64 {
            return Err(Error::Encoding);
        }
        let raw = bs58::decode(body).into_vec().map_err(|_| Error::Encoding)?;
        if raw.len() != 36 {
            return Err(Error::Encoding);
        }
        let check = digest(b"ZokaPQShortSum2_", &[prefix.as_bytes(), &raw[..32]]);
        if raw[32..] != check[..4] {
            return Err(Error::Encoding);
        }
        Ok(Self {
            network,
            digest: raw[..32].try_into().unwrap(),
        })
    }
    pub fn matches(&self, full: &Address) -> bool {
        full.short_address().is_ok_and(|short| short == *self)
    }
}

/// A recovery phrase as every Zoka wallet reads it before BIP-39: its words
/// in lower case (a phone capitalizes the first one), one space apart, however
/// they were typed or pasted. The node, ZSilent, ZKAPriv and the web wallet
/// all go through here, so the same words restore the same wallet in each.
pub fn normalize_phrase(phrase: &str) -> Zeroizing<String> {
    let mut words = Zeroizing::new(String::with_capacity(phrase.len()));
    for word in phrase.split_whitespace() {
        if !words.is_empty() {
            words.push(' ');
        }
        words.extend(word.chars().flat_map(char::to_lowercase));
    }
    words
}

pub struct Account {
    pub network: u8,
    /// Its place among the accounts of its seed: 0 is the main address,
    /// the others are extra receive addresses ([`crate::light::MAX_ADDRESSES`]).
    pub index: u32,
    pub spend: SpendKey,
    view_seed: Zeroizing<[u8; 32]>,
    view: XWingSecretKey,
    outgoing: Zeroizing<[u8; 32]>,
}
impl Account {
    pub fn from_seed(seed: &[u8; 32], network: u8, index: u32) -> Result<Self, Error> {
        let spend = SpendKey::from_seed(seed, network, index)?;
        let view_seed = Zeroizing::new(digest(
            b"ZokaPQViewKey2__",
            &[seed, &[network], &index.to_le_bytes()],
        ));
        let view = XWingSecretKey::from_seed(view_seed.as_ref()).map_err(|_| Error::Encryption)?;
        let outgoing = Zeroizing::new(digest(
            b"ZokaPQOutKey2___",
            &[seed, &[network], &index.to_le_bytes()],
        ));
        Ok(Self {
            network,
            index,
            spend,
            view_seed,
            view,
            outgoing,
        })
    }
    /// What this account can show without spending: see [`ViewKey`].
    pub fn view_key(&self) -> Result<ViewKey, Error> {
        ViewKey::from_parts(
            self.network,
            self.spend.owner(self.network),
            *self.view_seed,
            *self.outgoing,
            keyed_nullifiers(self.network).then(|| self.spend.nullifier_key(self.network)),
        )
    }
    /// What this account can show of what it receives: see
    /// [`IncomingViewKey`].
    pub fn incoming_view_key(&self) -> Result<IncomingViewKey, Error> {
        IncomingViewKey::from_parts(
            self.network,
            self.spend.owner(self.network),
            *self.view_seed,
        )
    }
    /// The memo of this account's own change in the output whose `rho` is
    /// given: see [`change_memo`].
    pub(crate) fn change_memo(&self, rho: Digest) -> [u8; MEMO_BYTES] {
        change_memo(&self.view_seed, rho)
    }
    pub fn address(&self) -> Address {
        Address {
            network: self.network,
            owner: self.spend.owner(self.network),
            xwing: self.view.public_key().to_bytes().to_vec(),
        }
    }
    pub fn receive(
        &self,
        commitment: Digest,
        envelope: &Envelope,
    ) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
        open_received(
            &self.view,
            self.spend.owner(self.network),
            self.network,
            commitment,
            envelope,
        )
    }
    pub fn recover_sent(
        &self,
        commitment: Digest,
        envelope: &Envelope,
    ) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
        open_sent(&self.outgoing, self.network, commitment, envelope)
    }
}

fn open_received(
    view: &XWingSecretKey,
    owner: Digest,
    network: u8,
    commitment: Digest,
    envelope: &Envelope,
) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
    envelope.validate()?;
    let ciphertext = XWingCiphertext::from_bytes(&envelope.kem).map_err(|_| Error::Encryption)?;
    let shared = view
        .decapsulate(&ciphertext)
        .map_err(|_| Error::Encryption)?;
    let aad = associated(network, commitment, &envelope.kem);
    let key = Zeroizing::new(digest(b"ZokaPQNoteKey2__", &[shared.expose_secret(), &aad]));
    let opened = open(&key, &envelope.nonce, &aad, &envelope.encrypted)?;
    let (note, memo) = decode_plaintext(&opened)?;
    if note.owner != owner || note.commitment(network)? != commitment {
        return Err(Error::Encryption);
    }
    Ok((note, memo))
}

fn open_sent(
    outgoing: &[u8; 32],
    network: u8,
    commitment: Digest,
    envelope: &Envelope,
) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
    envelope.validate()?;
    let aad = associated(network, commitment, &envelope.kem);
    let key = Zeroizing::new(digest(b"ZokaPQOutNote2__", &[outgoing, &aad]));
    let opened = open(&key, &envelope.out_nonce, &aad, &envelope.outgoing)?;
    let result = decode_plaintext(&opened)?;
    if result.0.commitment(network)? != commitment {
        return Err(Error::Encryption);
    }
    Ok(result)
}

/// `zqview2`, `zqtestview2` or `zqregtestview2`: a view key, never confused
/// with an address (whose prefixes end in the `2` before the key data).
pub fn view_key_prefix(network: u8) -> &'static str {
    match network {
        1 => "zqview2",
        2 => "zqtestview2",
        _ => "zqregtestview2",
    }
}

const VIEW_KEY_BYTES: usize = 2 + 64 + 32 + 32;
/// A view key of a network with keyed nullifiers also carries `nk`.
const KEYED_VIEW_KEY_BYTES: usize = VIEW_KEY_BYTES + 64;

/// What a wallet can show without being able to spend: the notes it received
/// (its X-Wing key), the ones it sent, change included (its outgoing key), and
/// the owner digest its notes carry, which its address already shows. With
/// both, a scanner finds the wallet's transactions and their totals, so its
/// balance. Whoever holds it sees the wallet's whole history; nobody can spend
/// with it, because spending needs the spending key.
///
/// On a network with keyed nullifiers (the mainnet) it also carries the
/// nullifier key `nk`: then a scanner sees every note the wallet spends by
/// its nullifier on the chain, not only the transfers whose outgoing envelope
/// the wallet sealed for itself (payload version 2; `docs/T1-GASTOS-A-LA-VISTA.md`).
pub struct ViewKey {
    pub network: u8,
    pub owner: Digest,
    seed: Zeroizing<[u8; 32]>,
    view: XWingSecretKey,
    outgoing: Zeroizing<[u8; 32]>,
    nullifier_key: Option<Digest>,
}
impl ViewKey {
    fn from_parts(
        network: u8,
        owner: Digest,
        seed: [u8; 32],
        outgoing: [u8; 32],
        nullifier_key: Option<Digest>,
    ) -> Result<Self, Error> {
        check_network(network)?;
        let _ = owner.fields()?;
        // Exactly the networks with keyed nullifiers carry nk.
        match &nullifier_key {
            Some(nk) if keyed_nullifiers(network) => {
                let _ = nk.fields()?;
            }
            None if !keyed_nullifiers(network) => {}
            _ => return Err(Error::Encoding),
        }
        let seed = Zeroizing::new(seed);
        let view = XWingSecretKey::from_seed(seed.as_ref()).map_err(|_| Error::Encryption)?;
        Ok(Self {
            network,
            owner,
            seed,
            view,
            outgoing: Zeroizing::new(outgoing),
            nullifier_key,
        })
    }
    /// `nk`, on a network with keyed nullifiers: what lets a scanner find
    /// every spend of the wallet ([`crate::model::Note::keyed_nullifier`]).
    pub fn nullifier_key(&self) -> Option<&Digest> {
        self.nullifier_key.as_ref()
    }
    pub fn encode(&self) -> String {
        let prefix = view_key_prefix(self.network);
        let mut payload = Zeroizing::new(Vec::with_capacity(KEYED_VIEW_KEY_BYTES + 4));
        let version = if self.nullifier_key.is_some() { 2 } else { 1 };
        payload.extend([version, self.network]);
        for word in self.owner.0 {
            payload.extend(word.to_le_bytes());
        }
        payload.extend(self.seed.as_ref());
        payload.extend(self.outgoing.as_ref());
        if let Some(nk) = &self.nullifier_key {
            for word in nk.0 {
                payload.extend(word.to_le_bytes());
            }
        }
        let check = digest(b"ZokaPQViewKeyC2_", &[prefix.as_bytes(), &payload]);
        payload.extend(&check[..4]);
        format!("{prefix}{}", bs58::encode(&payload[..]).into_string())
    }
    pub fn decode(text: &str, network: u8) -> Result<Self, Error> {
        check_network(network)?;
        let prefix = view_key_prefix(network);
        let body = text.trim().strip_prefix(prefix).ok_or(Error::Network)?;
        if body.len() > 300 {
            return Err(Error::Encoding);
        }
        let raw = Zeroizing::new(bs58::decode(body).into_vec().map_err(|_| Error::Encoding)?);
        // Version 1 on a network without keyed nullifiers, version 2 (with
        // nk) on one with them: never the other.
        let (version, bytes) = if keyed_nullifiers(network) {
            (2, KEYED_VIEW_KEY_BYTES)
        } else {
            (1, VIEW_KEY_BYTES)
        };
        if raw.len() != bytes + 4 || raw[..2] != [version, network] {
            return Err(Error::Encoding);
        }
        let check = digest(b"ZokaPQViewKeyC2_", &[prefix.as_bytes(), &raw[..bytes]]);
        if raw[bytes..] != check[..4] {
            return Err(Error::Encoding);
        }
        let digest_at = |at: usize| {
            Digest(std::array::from_fn(|i| {
                u32::from_le_bytes(raw[at + i * 4..at + 4 + i * 4].try_into().unwrap())
            }))
        };
        Self::from_parts(
            network,
            digest_at(2),
            raw[66..98].try_into().unwrap(),
            raw[98..130].try_into().unwrap(),
            (version == 2).then(|| digest_at(130)),
        )
    }
    /// The address whose payments this key sees.
    pub fn address(&self) -> Address {
        Address {
            network: self.network,
            owner: self.owner,
            xwing: self.view.public_key().to_bytes().to_vec(),
        }
    }
    pub fn receive(
        &self,
        commitment: Digest,
        envelope: &Envelope,
    ) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
        open_received(&self.view, self.owner, self.network, commitment, envelope)
    }
    pub fn recover_sent(
        &self,
        commitment: Digest,
        envelope: &Envelope,
    ) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
        open_sent(&self.outgoing, self.network, commitment, envelope)
    }
    /// The part of this key that reads what arrives and nothing else.
    pub fn incoming(&self) -> Result<IncomingViewKey, Error> {
        IncomingViewKey::from_parts(self.network, self.owner, *self.seed)
    }
}

/// `zqviewin2`, `zqtestviewin2` or `zqregtestviewin2`: an incoming view key.
/// No address and no full view key starts like one.
pub fn incoming_view_key_prefix(network: u8) -> &'static str {
    match network {
        1 => "zqviewin2",
        2 => "zqtestviewin2",
        _ => "zqregtestviewin2",
    }
}

const INCOMING_VIEW_KEY_BYTES: usize = 2 + 64 + 32;

/// The half of a [`ViewKey`] that reads what arrives: the notes paid to the
/// wallet, with their amounts and memos. Without the outgoing key it cannot
/// open what the wallet sent, and nothing it holds says which of the notes
/// it sees were spent later. It shows income: never an expense, never a
/// balance. What to hand to whoever has to know what was collected (an
/// accountant, a shop's payment page) and nothing about what was spent.
///
/// The wallet's own change comes back to its address like any payment.
/// Wallets mark it with [`change_memo`], which this key recognises
/// ([`IncomingViewKey::is_change`]); the change of a wallet older than that
/// mark reads as one more payment.
pub struct IncomingViewKey {
    pub network: u8,
    pub owner: Digest,
    seed: Zeroizing<[u8; 32]>,
    view: XWingSecretKey,
}
impl IncomingViewKey {
    fn from_parts(network: u8, owner: Digest, seed: [u8; 32]) -> Result<Self, Error> {
        check_network(network)?;
        let _ = owner.fields()?;
        let seed = Zeroizing::new(seed);
        let view = XWingSecretKey::from_seed(seed.as_ref()).map_err(|_| Error::Encryption)?;
        Ok(Self {
            network,
            owner,
            seed,
            view,
        })
    }
    pub fn encode(&self) -> String {
        let prefix = incoming_view_key_prefix(self.network);
        let mut payload = Zeroizing::new(Vec::with_capacity(INCOMING_VIEW_KEY_BYTES + 4));
        payload.extend([1, self.network]);
        for word in self.owner.0 {
            payload.extend(word.to_le_bytes());
        }
        payload.extend(self.seed.as_ref());
        let check = digest(b"ZokaPQViewInC2__", &[prefix.as_bytes(), &payload]);
        payload.extend(&check[..4]);
        format!("{prefix}{}", bs58::encode(&payload[..]).into_string())
    }
    pub fn decode(text: &str, network: u8) -> Result<Self, Error> {
        check_network(network)?;
        let prefix = incoming_view_key_prefix(network);
        let body = text.trim().strip_prefix(prefix).ok_or(Error::Network)?;
        if body.len() > 200 {
            return Err(Error::Encoding);
        }
        let raw = Zeroizing::new(bs58::decode(body).into_vec().map_err(|_| Error::Encoding)?);
        if raw.len() != INCOMING_VIEW_KEY_BYTES + 4 || raw[..2] != [1, network] {
            return Err(Error::Encoding);
        }
        let check = digest(
            b"ZokaPQViewInC2__",
            &[prefix.as_bytes(), &raw[..INCOMING_VIEW_KEY_BYTES]],
        );
        if raw[INCOMING_VIEW_KEY_BYTES..] != check[..4] {
            return Err(Error::Encoding);
        }
        let owner = Digest(std::array::from_fn(|i| {
            u32::from_le_bytes(raw[2 + i * 4..6 + i * 4].try_into().unwrap())
        }));
        Self::from_parts(network, owner, raw[66..98].try_into().unwrap())
    }
    /// The address whose payments this key sees.
    pub fn address(&self) -> Address {
        Address {
            network: self.network,
            owner: self.owner,
            xwing: self.view.public_key().to_bytes().to_vec(),
        }
    }
    pub fn receive(
        &self,
        commitment: Digest,
        envelope: &Envelope,
    ) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
        open_received(&self.view, self.owner, self.network, commitment, envelope)
    }
    /// Whether a note this key opened is the wallet's own change coming
    /// back, as its wallet marked it.
    pub fn is_change(&self, note: &Note, memo: &[u8; MEMO_BYTES]) -> bool {
        *memo == change_memo(&self.seed, note.rho)
    }
}

/// What a wallet writes as the memo of its own change.
///
/// An incoming view key sees the change come back and, without it, would
/// count it as money collected. The mark is a tag of the output's `rho`
/// under the view seed: the wallet and its view keys compute it and nobody
/// else can, so a payer cannot dress a payment up as change (nor does the
/// tag of one output fit another), unless the payer was given one of those
/// view keys: the seed travels inside, and with it a payer can mark a payment
/// of its own, and only its own, as change. Its first byte is zero: read as
/// text, as every wallet reads memos, it is an empty memo.
pub fn change_memo(view_seed: &[u8; 32], rho: Digest) -> [u8; MEMO_BYTES] {
    let mut words = [0u8; 64];
    for (bytes, word) in words.chunks_exact_mut(4).zip(rho.0) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
    let mut memo = [0; MEMO_BYTES];
    memo[1..33].copy_from_slice(&digest(b"ZokaPQChangeTag2", &[view_seed, &words]));
    memo
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub kem: Vec<u8>,
    pub nonce: [u8; 12],
    pub encrypted: Vec<u8>,
    pub out_nonce: [u8; 12],
    pub outgoing: Vec<u8>,
}
impl Envelope {
    pub fn validate(&self) -> Result<(), Error> {
        if self.kem.len() != X_WING_CIPHERTEXT_BYTES
            || self.encrypted.len() != SEALED_NOTE_BYTES
            || self.outgoing.len() != SEALED_NOTE_BYTES
        {
            return Err(Error::Encoding);
        }
        Ok(())
    }
}

fn associated(network: u8, commitment: Digest, kem: &[u8]) -> Vec<u8> {
    let mut aad = vec![2, network];
    for word in commitment.0 {
        aad.extend(word.to_le_bytes());
    }
    aad.extend(kem);
    aad
}
fn plaintext(note: &Note, memo: &[u8; MEMO_BYTES]) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(vec![3]);
    for word in note.owner.0.into_iter().chain(note.rho.0).chain(note.rcm.0) {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(note.value.to_le_bytes());
    bytes.extend(memo);
    bytes
}
fn decode_plaintext(bytes: &[u8]) -> Result<(Note, [u8; MEMO_BYTES]), Error> {
    if bytes.len() != PLAINTEXT_BYTES || bytes[0] != 3 {
        return Err(Error::Encryption);
    }
    let read = |start| {
        Digest(std::array::from_fn(|i| {
            u32::from_le_bytes(bytes[start + i * 4..start + i * 4 + 4].try_into().unwrap())
        }))
    };
    let note = Note {
        owner: read(1),
        rho: read(65),
        rcm: read(129),
        value: u64::from_le_bytes(bytes[193..201].try_into().unwrap()),
    };
    Ok((note, bytes[201..].try_into().unwrap()))
}
fn seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, Error> {
    let mut body = plain.to_vec();
    let tag = ChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| Error::Encryption)?
        .encrypt_inout_detached(nonce.into(), aad, body.as_mut_slice().into())
        .map_err(|_| Error::Encryption)?;
    body.extend(tag);
    Ok(body)
}
fn open(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    encrypted: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Error> {
    if encrypted.len() != SEALED_NOTE_BYTES {
        return Err(Error::Encryption);
    }
    let mut body = Zeroizing::new(encrypted[..PLAINTEXT_BYTES].to_vec());
    let tag: &[u8; 16] = encrypted[PLAINTEXT_BYTES..]
        .try_into()
        .map_err(|_| Error::Encryption)?;
    ChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| Error::Encryption)?
        .decrypt_inout_detached(nonce.into(), aad, body.as_mut_slice().into(), tag.into())
        .map_err(|_| Error::Encryption)?;
    Ok(body)
}

/// `rho` comes from the transaction (`model::transfer_rho`/`coinbase_rho`);
/// the hiding randomness `rcm` is fresh.
pub fn encrypt_note(
    to: &Address,
    value: u64,
    memo: &[u8; MEMO_BYTES],
    sender: Option<&Account>,
    rho: Digest,
) -> Result<(Note, Envelope), Error> {
    use p3_field::PrimeField32;
    to.validate()?;
    if sender.is_some_and(|s| s.network != to.network) {
        return Err(Error::Network);
    }
    let _ = rho.fields()?;
    let entropy = fresh::<64>()?;
    let rcm = Digest(std::array::from_fn(|i| {
        u32::from_le_bytes(entropy[i * 4..i * 4 + 4].try_into().unwrap())
            % crate::crypto::F::ORDER_U32
    }));
    let note = Note {
        owner: to.owner,
        rho,
        rcm,
        value,
    };
    let commitment = note.commitment(to.network)?;
    let (kem, shared) = XWingPublicKey::from_bytes(&to.xwing)
        .map_err(|_| Error::Encryption)?
        .encapsulate();
    let kem = kem.as_bytes().to_vec();
    let aad = associated(to.network, commitment, &kem);
    let key = Zeroizing::new(digest(b"ZokaPQNoteKey2__", &[shared.expose_secret(), &aad]));
    let nonce = fresh()?;
    let out_nonce = fresh()?;
    let plain = plaintext(&note, memo);
    let encrypted = seal(&key, &nonce, &aad, &plain)?;
    let out_key = Zeroizing::new(match sender {
        Some(s) => digest(b"ZokaPQOutNote2__", &[s.outgoing.as_ref(), &aad]),
        None => fresh()?,
    });
    let outgoing = seal(&out_key, &out_nonce, &aad, &plain)?;
    Ok((
        note,
        Envelope {
            kem,
            nonce,
            encrypted,
            out_nonce,
            outgoing,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Capitals, extra spaces, tabs and line breaks do not change a phrase.
    #[test]
    fn a_phrase_reads_the_same_however_it_is_typed() {
        for typed in [
            "abandon abandon art",
            "Abandon abandon art",
            "  abandon   abandon\tart\n",
            "ABANDON\r\nABANDON ART",
        ] {
            assert_eq!(normalize_phrase(typed).as_str(), "abandon abandon art", "{typed:?}");
        }
        assert_eq!(normalize_phrase(" \n ").as_str(), "");
    }

    #[test]
    fn recipient_sender_and_network_are_bound() {
        let alice = Account::from_seed(&[1; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 3, 0).unwrap();
        let address = bob.address();
        assert_eq!(
            Address::decode(&address.encode().unwrap(), 3).unwrap(),
            address
        );
        assert!(Address::decode(&address.encode().unwrap(), 2).is_err());
        assert!(address.short().unwrap().len() < 65);
        let rho = Digest([5; crate::crypto::WORDS]);
        let (note, envelope) =
            encrypt_note(&address, 456, &[9; MEMO_BYTES], Some(&alice), rho).unwrap();
        assert_eq!(note.rho, rho);
        let cm = note.commitment(3).unwrap();
        assert_eq!(bob.receive(cm, &envelope).unwrap().0.value, 456);
        assert_eq!(
            alice.recover_sent(cm, &envelope).unwrap().1,
            [9; MEMO_BYTES]
        );
        assert!(alice.receive(cm, &envelope).is_err());
        assert!(bob.recover_sent(cm, &envelope).is_err());
        for field in 0..4 {
            let mut broken = envelope.clone();
            match field {
                0 => broken.kem[10] ^= 1,
                1 => broken.encrypted[50] ^= 1,
                2 => broken.nonce[0] ^= 1,
                _ => broken.outgoing[0] ^= 1,
            }
            if field < 3 {
                assert!(bob.receive(cm, &broken).is_err())
            } else {
                assert!(alice.recover_sent(cm, &broken).is_err())
            }
        }
        let mut wrong = cm;
        wrong.0[0] += 1;
        assert!(bob.receive(wrong, &envelope).is_err());
    }

    #[test]
    fn a_short_address_names_one_full_address() {
        let bob = Account::from_seed(&[2; 32], 2, 0).unwrap().address();
        let carol = Account::from_seed(&[3; 32], 2, 0).unwrap().address();
        let short = bob.short_address().unwrap();
        let text = short.encode();
        assert_eq!(text, bob.short().unwrap());
        // Wallets and node directories depend on this exact form.
        assert_eq!(
            text,
            "zqtest22m1iDEYKpaemBFZMVj2k1SAzEV9BGL1uFXRZVABUrvAYuHQRbj"
        );
        assert_eq!(ShortAddress::decode(&text, 2).unwrap(), short);
        assert!(short.matches(&bob) && !short.matches(&carol));
        // Another network, a full address where a short one goes (and the
        // reverse) and a typo are all refused.
        assert!(ShortAddress::decode(&text, 3).is_err());
        assert!(ShortAddress::decode(&bob.encode().unwrap(), 2).is_err());
        assert!(Address::decode(&text, 2).is_err());
        let last = text.chars().last().unwrap();
        let typo = format!(
            "{}{}",
            &text[..text.len() - 1],
            if last == 'a' { 'b' } else { 'a' }
        );
        assert!(ShortAddress::decode(&typo, 2).is_err());
    }

    /// The view key of each network: version 1 on the testnet and regtest,
    /// as before (the published testnet keys keep working), and version 2
    /// with the nullifier key on the mainnet; never one for the other.
    #[test]
    fn a_mainnet_view_key_carries_the_nullifier_key() {
        for network in [2, 3] {
            let key = Account::from_seed(&[1; 32], network, 0).unwrap().view_key().unwrap();
            assert!(key.nullifier_key().is_none());
        }
        let account = Account::from_seed(&[1; 32], 1, 0).unwrap();
        let key = account.view_key().unwrap();
        assert_eq!(key.nullifier_key(), Some(&account.spend.nullifier_key(1)));
        let text = key.encode();
        let decoded = ViewKey::decode(&text, 1).unwrap();
        assert_eq!(decoded.nullifier_key(), key.nullifier_key());
        assert_eq!(decoded.address(), account.address());
        // A version 1 payload under the mainnet prefix is refused.
        let raw = bs58::decode(text.strip_prefix("zqview2").unwrap()).into_vec().unwrap();
        let mut short = raw[..VIEW_KEY_BYTES].to_vec();
        short[0] = 1;
        let check = digest(b"ZokaPQViewKeyC2_", &[b"zqview2", &short]);
        short.extend(&check[..4]);
        let forged = format!("zqview2{}", bs58::encode(short).into_string());
        assert!(ViewKey::decode(&forged, 1).is_err());
        // The incoming view key has no nullifier key: it never sees spends.
        assert!(IncomingViewKey::decode(&key.incoming().unwrap().encode(), 1).is_ok());
    }

    #[test]
    fn a_view_key_sees_what_its_wallet_sees_and_nothing_else() {
        let alice = Account::from_seed(&[1; 32], 2, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 2, 0).unwrap();
        let key = alice.view_key().unwrap();
        let text = key.encode();
        assert!(text.starts_with("zqtestview2"));
        let decoded = ViewKey::decode(&text, 2).unwrap();
        assert_eq!(decoded.encode(), text);
        assert_eq!(decoded.address(), alice.address());
        // Another network, an address where a key goes and a typo are refused.
        assert!(ViewKey::decode(&text, 3).is_err());
        assert!(ViewKey::decode(&alice.address().encode().unwrap(), 2).is_err());
        let last = text.chars().last().unwrap();
        let typo = format!(
            "{}{}",
            &text[..text.len() - 1],
            if last == 'a' { 'b' } else { 'a' }
        );
        assert!(ViewKey::decode(&typo, 2).is_err());

        let rho = Digest([7; crate::crypto::WORDS]);
        // A payment to alice, and one from alice to bob.
        let (paid, to_alice) =
            encrypt_note(&alice.address(), 300, &[1; MEMO_BYTES], Some(&bob), rho).unwrap();
        let (sent, to_bob) =
            encrypt_note(&bob.address(), 120, &[2; MEMO_BYTES], Some(&alice), rho).unwrap();
        let paid_cm = paid.commitment(2).unwrap();
        let sent_cm = sent.commitment(2).unwrap();
        assert_eq!(decoded.receive(paid_cm, &to_alice).unwrap().0.value, 300);
        assert_eq!(decoded.recover_sent(sent_cm, &to_bob).unwrap().0.value, 120);
        assert!(decoded.receive(sent_cm, &to_bob).is_err());
        assert!(decoded.recover_sent(paid_cm, &to_alice).is_err());
        // A coinbase has no sender: only the recipient's view key opens it.
        let (mined, coinbase) =
            encrypt_note(&alice.address(), 12, &[0; MEMO_BYTES], None, rho).unwrap();
        let mined_cm = mined.commitment(2).unwrap();
        assert_eq!(decoded.receive(mined_cm, &coinbase).unwrap().0.value, 12);
        assert!(decoded.recover_sent(mined_cm, &coinbase).is_err());
        assert!(bob
            .view_key()
            .unwrap()
            .receive(mined_cm, &coinbase)
            .is_err());
    }

    #[test]
    fn an_incoming_view_key_sees_what_arrives_and_nothing_that_leaves() {
        let alice = Account::from_seed(&[1; 32], 2, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 2, 0).unwrap();
        let key = alice.incoming_view_key().unwrap();
        let text = key.encode();
        assert!(text.starts_with("zqtestviewin2"));
        let decoded = IncomingViewKey::decode(&format!("  {text}\n"), 2).unwrap();
        assert_eq!(decoded.encode(), text);
        assert_eq!(decoded.address(), alice.address());
        // The full key gives the same incoming key, never the reverse: the
        // incoming one is shorter by the outgoing key it does not carry.
        let full = alice.view_key().unwrap();
        assert_eq!(full.incoming().unwrap().encode(), text);
        assert!(text.len() < full.encode().len());

        // Each of the three texts is refused where another goes, and so are
        // another network and a typo.
        let address = alice.address().encode().unwrap();
        assert!(IncomingViewKey::decode(&full.encode(), 2).is_err());
        assert!(IncomingViewKey::decode(&address, 2).is_err());
        assert!(ViewKey::decode(&text, 2).is_err());
        assert!(Address::decode(&text, 2).is_err());
        assert!(ShortAddress::decode(&text, 2).is_err());
        assert!(IncomingViewKey::decode(&text, 3).is_err());
        let last = text.chars().last().unwrap();
        let typo = format!(
            "{}{}",
            &text[..text.len() - 1],
            if last == 'a' { 'b' } else { 'a' }
        );
        assert!(IncomingViewKey::decode(&typo, 2).is_err());

        let rho = Digest([7; crate::crypto::WORDS]);
        let (paid, to_alice) =
            encrypt_note(&alice.address(), 300, &[1; MEMO_BYTES], Some(&bob), rho).unwrap();
        let (sent, to_bob) =
            encrypt_note(&bob.address(), 120, &[2; MEMO_BYTES], Some(&alice), rho).unwrap();
        let paid_cm = paid.commitment(2).unwrap();
        let sent_cm = sent.commitment(2).unwrap();
        let (note, memo) = decoded.receive(paid_cm, &to_alice).unwrap();
        assert_eq!((note.value, memo), (300, [1; MEMO_BYTES]));
        assert!(!decoded.is_change(&note, &memo));
        // What alice sent is sealed with her outgoing key, which it lacks.
        assert!(decoded.receive(sent_cm, &to_bob).is_err());
        assert!(full.recover_sent(sent_cm, &to_bob).is_ok());
    }

    #[test]
    fn only_the_wallet_can_mark_its_change() {
        let alice = Account::from_seed(&[1; 32], 2, 0).unwrap();
        let bob = Account::from_seed(&[2; 32], 2, 0).unwrap();
        let key = alice.incoming_view_key().unwrap();
        let rho = Digest([9; crate::crypto::WORDS]);
        let other = Digest([10; crate::crypto::WORDS]);
        let mark = alice.change_memo(rho);
        // As text it is an empty memo, in every wallet.
        assert_eq!(mark[0], 0);
        assert_ne!(mark, [0; MEMO_BYTES]);
        assert_eq!(crate::scan::memo_text(&mark), "");

        let open = |memo: &[u8; MEMO_BYTES], from: &Account, rho: Digest| {
            let (note, envelope) =
                encrypt_note(&alice.address(), 50, memo, Some(from), rho).unwrap();
            let (note, memo) = key.receive(note.commitment(2).unwrap(), &envelope).unwrap();
            key.is_change(&note, &memo)
        };
        assert!(open(&mark, &alice, rho));
        // An empty memo is not the mark, and the mark of one output is not
        // another's: a mark that leaked cannot be reused.
        assert!(!open(&[0; MEMO_BYTES], &alice, rho));
        assert!(!open(&mark, &alice, other));
        // Bob, who pays alice, can only guess: his own mark is not hers.
        assert!(!open(&bob.change_memo(rho), &bob, rho));
    }


    /// AUDIT NUEVO-B: one changed character of a full, short, public or
    /// integrated address. Every Base58 position, every other Base58 letter:
    /// how many of those texts still decode as an address.
    #[test]
    fn audit_nuevo_b_one_changed_character_is_refused() {
        const ALPHABET: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        let mutants = |text: &str, prefix: &str, step: usize| -> Vec<String> {
            let body: Vec<char> = text[prefix.len()..].chars().collect();
            let mut out = Vec::new();
            for i in (0..body.len()).step_by(step) {
                for c in ALPHABET.chars().filter(|&c| c != body[i]) {
                    let mut changed = body.clone();
                    changed[i] = c;
                    out.push(format!("{prefix}{}", changed.into_iter().collect::<String>()));
                }
            }
            out
        };
        for network in [1u8, 2] {
            let account = Account::from_seed(&[91; 32], network, 0).unwrap();
            let full = account.address();
            let text = full.encode().unwrap();
            // The full form is ~1,750 characters: every 7th position, all letters.
            let tried = mutants(&text, full_prefix(network), 7);
            let passed = tried.iter().filter(|t| Address::decode(t, network).is_ok()).count();
            let short = full.short().unwrap();
            let tried_short = mutants(&short, address_prefix(network), 1);
            let passed_short = tried_short.iter().filter(|t| ShortAddress::decode(t, network).is_ok()).count();
            let integrated = crate::integrated::IntegratedAddress::new(full.short_address().unwrap(), 4242).encode();
            let int_prefix = if network == 1 { address_prefix(1) } else { crate::integrated::integrated_prefix(network) };
            let tried_int = mutants(&integrated, int_prefix, 1);
            let passed_int = tried_int
                .iter()
                .filter(|t| crate::integrated::IntegratedAddress::decode(t, network).is_ok())
                .count();
            eprintln!(
                "AUDIT NUEVO-B network {network}: full {passed}/{} decoded, short {passed_short}/{} decoded, integrated {passed_int}/{} decoded",
                tried.len(), tried_short.len(), tried_int.len()
            );
            assert_eq!((passed, passed_short, passed_int), (0, 0, 0));
            // Control: the texts themselves decode, and a short one matches
            // only its own full address.
            assert!(Address::decode(&text, network).is_ok());
            let other = Account::from_seed(&[92; 32], network, 0).unwrap().address();
            assert!(full.short_address().unwrap().matches(&full));
            assert!(!full.short_address().unwrap().matches(&other));
        }
    }
}
