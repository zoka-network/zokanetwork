//! A wallet's receipts or balance from its view key, inside the browser.
//!
//! The page fetches the node's public `/scan` pages, in order, and hands their
//! bytes to a [`Scanner`]; the key stays in this module's memory and is wiped
//! when the scanner is freed. The node only ever sees requests for pages that
//! every visitor downloads alike.
//!
//! A full view key of the mainnet carries the nullifier key and reads the
//! `/scan2` pages instead, the ones with nullifiers: it sees every spend of
//! its wallet, declared or not ([`Scanner::pages`]).
#![forbid(unsafe_code)]
use wasm_bindgen::prelude::*;
use zeroize::Zeroizing;
use zoka_pq_pool::{
    integrated::{zoka_id_input, IntegratedAddress},
    scan::{IncomingViewer, ScanPage, ScanPage2, Viewer},
    wallet::{Address, IncomingViewKey, ShortAddress, ViewKey},
};

// What the explorer needs to read an address without asking the node. On the
// mainnet a wallet's address and an exchange's deposit address look alike
// (`ZQ…`, 63 characters, the customer code inside): only decoding tells them
// apart. The same functions as the web wallet's WebAssembly.

/// `"full"`, `"short"` (on the mainnet: a wallet's own address, code 0),
/// `"integrated"` (an exchange's deposit address) or `""` for none of
/// `network`'s.
#[wasm_bindgen(js_name = addressKind)]
pub fn address_kind(text: &str, network: u8) -> String {
    let text = text.trim();
    if Address::decode(text, network).is_ok() {
        "full"
    } else if ShortAddress::decode(text, network).is_ok() {
        "short"
    } else if IntegratedAddress::decode(text, network).is_ok() {
        "integrated"
    } else {
        ""
    }
    .into()
}

/// The wallet address inside an exchange's deposit address; `""` if `text`
/// is not one.
#[wasm_bindgen(js_name = integratedShort)]
pub fn integrated_short(text: &str, network: u8) -> String {
    IntegratedAddress::decode(text.trim(), network)
        .map(|integrated| integrated.short.encode())
        .unwrap_or_default()
}

/// The customer code of an exchange's deposit address, in decimal (a `u64`
/// does not fit a JavaScript number); `""` if `text` is not one.
#[wasm_bindgen(js_name = integratedTag)]
pub fn integrated_tag(text: &str, network: u8) -> String {
    IntegratedAddress::decode(text.trim(), network)
        .map(|integrated| integrated.tag.to_string())
        .unwrap_or_default()
}

/// What the Zoka ID of `text` is made from (`docs/ZOKA-ID.md`): on the
/// mainnet the whole address, customer code included; elsewhere the short
/// address. `""` if `text` is not an address of `network`.
#[wasm_bindgen(js_name = zokaIdInput)]
pub fn zoka_id_input_of(text: &str, network: u8) -> String {
    zoka_id_input(text, network).unwrap_or_default()
}

/// The coin's symbol on `network`: `ZOKA` on the mainnet, `ZKA` elsewhere.
#[wasm_bindgen(js_name = ticker)]
pub fn ticker(network: u8) -> String {
    if network == 1 { "ZOKA" } else { "ZKA" }.into()
}

enum Reader {
    Full(Viewer),
    Incoming(IncomingViewer),
}

#[wasm_bindgen]
pub struct Scanner {
    viewer: Reader,
}

#[wasm_bindgen]
impl Scanner {
    /// `network`: 1 mainnet, 2 testnet, 3 regtest.
    #[wasm_bindgen(constructor)]
    pub fn new(view_key: String, network: u8) -> Result<Scanner, JsError> {
        // Own and wipe the UTF-8 buffer passed across the WASM boundary,
        // including when decoding fails. The decoded keys wipe on drop.
        let view_key = Zeroizing::new(view_key);
        let text = view_key.trim();
        let viewer = if let Ok(key) = IncomingViewKey::decode(text, network) {
            Reader::Incoming(IncomingViewer::new(key))
        } else if let Ok(key) = ViewKey::decode(text, network) {
            Reader::Full(Viewer::new(key))
        } else {
            return Err(JsError::new(
                "that is not an incoming or full view key of this network",
            ));
        };
        Ok(Self { viewer })
    }

    /// The short address whose payments this key sees.
    pub fn address(&self) -> Result<String, JsError> {
        match &self.viewer {
            Reader::Full(viewer) => viewer.key().address(),
            Reader::Incoming(viewer) => viewer.key().address(),
        }
        .short()
        .map_err(|e| JsError::new(&e.to_string()))
    }

    /// Which pages it reads: `"scan2"` for a full view key that sees every
    /// spend (the mainnet's), `"scan"` otherwise. Ask for `/<pages>?from=…`
    /// and hand them to [`Scanner::add_page2`] or [`Scanner::add_page`].
    pub fn pages(&self) -> String {
        match &self.viewer {
            Reader::Full(viewer) if viewer.sees_spends() => "scan2",
            _ => "scan",
        }
        .into()
    }

    /// Whether the balance counts every spend, declared or not.
    #[wasm_bindgen(js_name = seesEverySpend)]
    pub fn sees_every_spend(&self) -> bool {
        matches!(&self.viewer, Reader::Full(viewer) if viewer.sees_spends())
    }

    /// The height of the next block it needs: ask for `/scan?from=<next>`.
    pub fn next(&self) -> u32 {
        match &self.viewer {
            Reader::Full(viewer) => viewer.next(),
            Reader::Incoming(viewer) => viewer.next(),
        }
    }

    /// Read one page (it has to start at [`Scanner::next`]); returns the tip
    /// the node had when it served it.
    pub fn add_page(&mut self, bytes: &[u8]) -> Result<u32, JsError> {
        if self.pages() != "scan" {
            return Err(JsError::new("this key reads /scan2 pages"));
        }
        let page = ScanPage::decode(bytes)
            .map_err(|_| JsError::new("the node sent an unreadable page"))?;
        match &mut self.viewer {
            Reader::Full(viewer) => viewer.add_page(&page),
            Reader::Incoming(viewer) => viewer.add_page(&page),
        }
        .map_err(|_| JsError::new("that page does not follow the last one read"))?;
        Ok(page.tip)
    }

    /// Read one `/scan2` page (it has to start at [`Scanner::next`]); returns
    /// the tip the node had when it served it.
    #[wasm_bindgen(js_name = addPage2)]
    pub fn add_page2(&mut self, bytes: &[u8]) -> Result<u32, JsError> {
        let page = ScanPage2::decode(bytes)
            .map_err(|_| JsError::new("the node sent an unreadable page"))?;
        match &mut self.viewer {
            Reader::Full(viewer) => viewer.add_page2(&page),
            Reader::Incoming(viewer) => viewer.add_page(&page.view()),
        }
        .map_err(|_| JsError::new("that page does not follow the last one read"))?;
        Ok(page.tip)
    }

    /// JSON (atoms) at the last block read. Full keys retain the balance
    /// fields; incoming keys return receipts only, never a fabricated balance
    /// or a sent list. `kind` tells the page which fields it may display.
    pub fn balance(&self) -> String {
        let (kind, value) = match &self.viewer {
            Reader::Full(viewer) => ("full", serde_json::to_value(viewer.balance())),
            Reader::Incoming(viewer) => ("incoming", serde_json::to_value(viewer.receipts())),
        };
        let Ok(mut value) = value else {
            return "null".into();
        };
        value["kind"] = kind.into();
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // zoka-pq-pool's fixed vectors (integrated.rs, mod vector): seed [2; 32].
    const MAINNET: &str = "ZQ2ywrjCmqnKp8qSKRny1NtswTYki31scU9nqPJCKZuvzHvpP4AHbwYzSNheS9c";
    const MAINNET_TAG_42: &str = "ZQ2ywrjCmqnKp8qSKRny1NtswTYki31scU9nqPJCKZuvzHvpP4AHbwYzX6arr8v";
    const SHORT: &str = "zqtest22m1iDEYKpaemBFZMVj2k1SAzEV9BGL1uFXRZVABUrvAYuHQRbj";
    const TAG_42: &str = "zqtesti23jYjdoHfKWvz5DDUPwYYXACN7eAWX8qdEVQRw5uAGAeCskj7rGtZtrKFb16E2";

    #[test]
    fn a_mainnet_address_is_told_apart_from_a_deposit_address() {
        assert_eq!(address_kind(MAINNET, 1), "short");
        assert_eq!(address_kind(MAINNET_TAG_42, 1), "integrated");
        assert_eq!(integrated_short(MAINNET_TAG_42, 1), MAINNET);
        assert_eq!(integrated_tag(MAINNET_TAG_42, 1), "42");
        assert_eq!(zoka_id_input_of(MAINNET, 1), MAINNET);
        assert_eq!(zoka_id_input_of(MAINNET_TAG_42, 1), MAINNET_TAG_42);
        assert_eq!(address_kind(MAINNET, 2), "");
        assert_eq!(ticker(1), "ZOKA");
    }

    /// A full view key of the mainnet reads `/scan2`; one of the testnet and
    /// every incoming key read `/scan`, as before.
    #[test]
    fn a_mainnet_full_key_reads_the_pages_with_nullifiers() {
        use zoka_pq_pool::wallet::Account;
        let mainnet = Account::from_seed(&[5; 32], 1, 0).unwrap();
        let testnet = Account::from_seed(&[5; 32], 2, 0).unwrap();
        let full = Scanner::new(mainnet.view_key().unwrap().encode(), 1).unwrap();
        assert_eq!(full.pages(), "scan2");
        assert!(full.sees_every_spend());
        let incoming = Scanner::new(mainnet.incoming_view_key().unwrap().encode(), 1).unwrap();
        assert_eq!(incoming.pages(), "scan");
        assert!(!incoming.sees_every_spend());
        let old = Scanner::new(testnet.view_key().unwrap().encode(), 2).unwrap();
        assert_eq!(old.pages(), "scan");
    }

    #[test]
    fn the_testnet_reads_as_before() {
        assert_eq!(address_kind(SHORT, 2), "short");
        assert_eq!(address_kind(TAG_42, 2), "integrated");
        assert_eq!(integrated_short(TAG_42, 2), SHORT);
        assert_eq!(zoka_id_input_of(TAG_42, 2), SHORT);
        assert_eq!(address_kind(SHORT, 1), "");
        assert_eq!(ticker(2), "ZKA");
    }
}
