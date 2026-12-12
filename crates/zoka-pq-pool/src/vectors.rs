//! The mainnet's launch vectors (`docs/MAINNET-VECTORES.md`): three public
//! BIP-39 test phrases and what every Zoka wallet must derive from them on
//! the mainnet. The node, the web wallet and ZKAPriv check against this
//! table, so the same words give the same addresses in each.
//!
//! These phrases are published test vectors: anyone can spend what is sent
//! to them. They are never for real funds.

/// The customer codes of the deposit addresses: 1, and where apps break:
/// past 2^53 (a JavaScript number loses digits), 2^63 (a Kotlin `Long`
/// turns negative) and the largest.
pub const TAGS: [u64; 4] = [1, (1 << 53) + 1, 1 << 63, u64::MAX];

pub struct LaunchVector {
    /// The 24 words as BIP-39 writes them.
    pub phrase: &'static str,
    /// Its 256 bits of entropy: the wallet's seed.
    pub entropy: [u8; 32],
    /// The full address (`ZQKEY…`, 1,761 characters): its start and the
    /// SHA-256 of its text.
    pub full_start: &'static str,
    pub full_sha256: &'static str,
    /// The public address (`ZQ…`, customer code 0) and its Zoka ID code.
    pub address: &'static str,
    pub id: &'static str,
    /// A deposit address and its Zoka ID code for each of [`TAGS`].
    pub deposits: [(&'static str, &'static str); 4],
}

pub const MAINNET: [LaunchVector; 3] = [
    LaunchVector {
        phrase: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
        entropy: [0x00; 32],
        full_start: "ZQKEY2BusTnxmmdUUYfApjss",
        full_sha256: "a70874c71727b8d9bff9457e36ba33378fed2e0bcb80fa669309194d44ebd467",
        address: "ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1hQq28fFc2szSjcuVB",
        id: "A753-AB9F-4F4B-2708-19E3",
        deposits: [
            ("ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1hQq28fFc2szfK7zob", "7B6E-AF86-4446-90B0-A382"),
            ("ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1hQxxNfSUG9Q531Ne6", "C77F-714D-AA4B-6074-9C1E"),
            ("ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1jpvfMy6QErQW1Frng", "5B30-904D-5442-F6E6-5EF9"),
            ("ZQ2t5ZiWhNdNrvi4tNakHXe5gv4PkS5z8G6hKrUJyUX7C1nF2JbGwCSppLdUCtR", "7499-0A72-74B9-11A8-CE46"),
        ],
    },
    LaunchVector {
        phrase: "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless",
        entropy: [0x80; 32],
        full_start: "ZQKEY2Bs7Ykm2EPKH9L3cEmf",
        full_sha256: "e144a7ce7f9de43e590752f9d68975ee3b4a65b059862652978b0c279d7171e6",
        address: "ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKrUkLuaTegzpZnPYDF",
        id: "BB60-6679-AF37-B9BD-3F14",
        deposits: [
            ("ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKrUkLuaTegzpfn8vGY", "D67C-2A7A-0D45-1B1C-5D07"),
            ("ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKrUtH9aeWvGECWS9Up", "59C0-25D3-E943-9251-A551"),
            ("ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKttqz8tJStyEXLnfj4", "81F2-B28A-B0FD-DFDC-7042"),
            ("ZQ2Tr7ryFVfiwGgxmE12QuWjDacFPLLvpXe6wywv4DcjtKwJwdNC9F6weSRwZoZ", "402B-7DE1-A3E3-5FFC-03F1"),
        ],
    },
    LaunchVector {
        phrase: "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote",
        entropy: [0xff; 32],
        full_start: "ZQKEY2BpCgGXKqrRciow1UbW",
        full_sha256: "01c518ad563d3164378939a1904cbddbdc66f8be67e9668dce2dfe37a1236ac7",
        address: "ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCBL2S8nKyR6Qc6NtLg",
        id: "4EDC-A5B2-3A15-A1ED-F090",
        deposits: [
            ("ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCBL2S8nKyR6Qk2Uupr", "14B9-A5F5-ECD8-3FF6-9083"),
            ("ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCBLANNnWqeMpFy3HyH", "A396-C303-FA76-6686-C560"),
            ("ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCDk85N6Amd4peVfm1Y", "20E5-D7A8-2DA0-C4C2-8198"),
            ("ZQ2nsmM7V2ddJbkhYNmYMV7CU7aLw6CcCwLYtarCtcJQhCGADibQ1Zq3EUwqyy5", "648B-2FAC-C80E-20BD-994F"),
        ],
    },
];

/// The Zoka ID code of an address (`docs/ZOKA-ID.md`, code version 2): the
/// first 10 bytes of the seed, in upper-case hex, in groups of four.
pub fn zoka_id_code(address: &str, network: u8) -> Option<String> {
    Some(code_of_input(&crate::integrated::zoka_id_input(address, network)?))
}

/// The code of an ID input ([`crate::integrated::zoka_id_input`]).
fn code_of_input(input: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"ZKAPriv/avatar/v1/seed");
    hasher.update([0u8]);
    hasher.update(input.as_bytes());
    let seed = hasher.finalize();
    let hex: String = seed[..10].iter().map(|byte| format!("{byte:02X}")).collect();
    hex.as_bytes()
        .chunks(4)
        .map(|group| std::str::from_utf8(group).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        integrated::{zoka_id_input, IntegratedAddress},
        wallet::{Account, ShortAddress},
    };
    use sha2::{Digest as _, Sha256};

    /// From the seed on: the full address, the public one, the deposit
    /// addresses (which read back to their code) and every Zoka ID.
    #[test]
    fn the_mainnet_launch_vectors_from_the_seed() {
        for vector in &MAINNET {
            let full = Account::from_seed(&vector.entropy, 1, 0).unwrap().address();
            let text = full.encode().unwrap();
            assert_eq!(text.len(), 1_761);
            assert!(text.starts_with(vector.full_start));
            let sha: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(sha, vector.full_sha256);
            let short = full.short_address().unwrap();
            assert_eq!(short.encode(), vector.address);
            assert_eq!(ShortAddress::decode(vector.address, 1).unwrap(), short);
            assert_eq!(zoka_id_code(vector.address, 1).as_deref(), Some(vector.id));
            // The full address has the ID of its public one.
            assert_eq!(zoka_id_code(&text, 1).as_deref(), Some(vector.id));
            for (tag, (deposit, id)) in TAGS.iter().zip(vector.deposits) {
                assert_eq!(IntegratedAddress::new(short, *tag).encode(), deposit);
                assert_eq!(deposit.len(), 63);
                let back = IntegratedAddress::decode(deposit, 1).unwrap();
                assert_eq!((back.short, back.tag), (short, *tag));
                assert_eq!(zoka_id_input(deposit, 1).as_deref(), Some(deposit));
                assert_eq!(zoka_id_code(deposit, 1).as_deref(), Some(id));
            }
        }
    }

    /// The codes of `docs/ZOKA-ID.md`'s own vectors.
    #[test]
    fn the_code_is_the_one_of_the_spec() {
        assert_eq!(code_of_input("public-account:alice"), "F4A4-595C-AF1B-A80B-914F");
        assert_eq!(
            code_of_input("zqtest2ZokaIdExampleShortAddressForTheSpecVectors0000000"),
            "7E6B-EFD1-09F3-E0AC-979C"
        );
    }
}
