//! The treasury wallets the team publishes with their full view keys (D11 of
//! `docs/HOJA-MAINNET.md`): what each one holds and what left it, read with
//! the same scanner a browser runs on the scan pages. Anyone can check it with
//! the published keys; the node only does the reading for the explorer and
//! for the circulating supply that listing sites ask for.
//!
//! It reads the pages with nullifiers (`/scan2`): on the mainnet a full view
//! key carries the nullifier key, so a spend of a treasury wallet shows
//! whether or not the spender declared it in an outgoing envelope (T1 of the
//! final review, `docs/T1-GASTOS-A-LA-VISTA.md`).
//!
//! The node that serves the explorer reads a treasury file
//! (`serve --treasury FILE`):
//!
//! ```json
//! {"schema": "zoka-quantic-treasury-v1", "chain_id": "zoka-quantic-mainnet",
//!  "wallets": [{"label": "Development", "view_key": "zqview2…", "note": "…"}]}
//! ```

use std::sync::{Arc, Mutex};

use serde::Deserialize;

use super::stark::{
    protocol::{
        ledger::subsidy,
        scan::{ScanPage2, Viewer, MAX_SCAN_BLOCKS},
        wallet::ViewKey,
    },
    Profile,
};
use super::stark_api::{self, NodeState};

pub const TREASURY_SCHEMA: &str = "zoka-quantic-treasury-v1";
/// How far under the tip it reads, so that a short reorganization seldom
/// touches what it already read. One that does is noticed, and it reads again
/// from the start.
pub const TREASURY_DEPTH: u32 = 3;
pub const MAX_TREASURY_WALLETS: usize = 8;
/// The largest treasury file it opens.
pub const MAX_TREASURY_FILE_BYTES: u64 = 64 * 1024;
/// Pages it reads in one go before it lets go of its worker.
const PAGES_PER_TURN: usize = 20;
/// Movements of each wallet `/treasury` lists, newest first.
const RECENT: usize = 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TreasuryFile {
    schema: String,
    chain_id: String,
    wallets: Vec<TreasuryFileWallet>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TreasuryFileWallet {
    label: String,
    view_key: String,
    #[serde(default)]
    note: String,
}

struct Wallet {
    label: String,
    note: String,
    view_key: String,
    address: String,
    viewer: Viewer,
}

/// The treasury as far as it has been read.
pub struct Treasury {
    network: u8,
    wallets: Vec<Wallet>,
    /// The last block read: its height and hash, to notice a reorganization.
    last: Option<(u32, String)>,
    /// Everything issued up to the last block read, the premine included.
    issued: u64,
}

impl Treasury {
    /// The wallets of a treasury file for `profile`'s chain. Each needs a
    /// label of its own and a full view key of that chain: an incoming one
    /// does not see what leaves a wallet, so it cannot say what it holds.
    pub fn from_file(text: &str, profile: Profile) -> Result<Self, String> {
        let file: TreasuryFile =
            serde_json::from_str(text).map_err(|e| format!("treasury file: {e}"))?;
        if file.schema != TREASURY_SCHEMA {
            return Err(format!("the treasury file's schema is not {TREASURY_SCHEMA}"));
        }
        if file.chain_id != profile.chain_id {
            return Err(format!("the treasury file is for {}, not {}", file.chain_id, profile.chain_id));
        }
        if file.wallets.is_empty() || file.wallets.len() > MAX_TREASURY_WALLETS {
            return Err(format!("a treasury has 1 to {MAX_TREASURY_WALLETS} wallets"));
        }
        let mut wallets: Vec<Wallet> = Vec::new();
        for wallet in file.wallets {
            let label = wallet.label.trim().to_string();
            if label.is_empty() || label.chars().count() > 40 || wallets.iter().any(|w| w.label == label) {
                return Err("each treasury wallet needs a label of its own, up to 40 characters".into());
            }
            let key = ViewKey::decode(&wallet.view_key, profile.network)
                .map_err(|_| format!("{label}: not a full view key of {}", profile.chain_id))?;
            let address = key.address().encode().map_err(|e| e.to_string())?;
            if wallets.iter().any(|w| w.address == address) {
                return Err(format!("{label}: the same wallet twice"));
            }
            wallets.push(Wallet {
                label,
                note: wallet.note.trim().to_string(),
                view_key: key.encode(),
                address,
                viewer: Viewer::new(key),
            });
        }
        Ok(Self {
            network: profile.network,
            wallets,
            last: None,
            issued: 0,
        })
    }

    /// The last block read; 0 before the first.
    pub fn height(&self) -> u32 {
        self.wallets[0].viewer.next().saturating_sub(1)
    }

    /// What the wallets hold together at [`height`](Self::height), immature
    /// coinbases included.
    pub fn held(&self) -> u64 {
        self.wallets
            .iter()
            .fold(0u64, |sum, w| sum.saturating_add(w.viewer.balance().balance_atoms))
    }

    /// Everything issued up to [`height`](Self::height) that the wallets do
    /// not hold: what circulates at that height.
    pub fn circulating(&self) -> u64 {
        self.issued.saturating_sub(self.held())
    }

    fn restart(&mut self) -> Result<(), String> {
        for wallet in &mut self.wallets {
            let key = ViewKey::decode(&wallet.view_key, self.network).map_err(|e| e.to_string())?;
            wallet.viewer = Viewer::new(key);
        }
        self.last = None;
        self.issued = 0;
        Ok(())
    }

    fn add_page(&mut self, page: &ScanPage2) -> Result<(), String> {
        for wallet in &mut self.wallets {
            wallet.viewer.add_page2(page).map_err(|e| e.to_string())?;
        }
        for block in &page.blocks {
            self.issued = self.issued.saturating_add(subsidy(block.height));
        }
        if let Some(block) = page.blocks.last() {
            self.last = Some((block.height, block.hash.clone()));
        }
        Ok(())
    }

    /// What `/treasury` answers.
    pub fn report(&self, caught_up: bool) -> serde_json::Value {
        let wallets: Vec<_> = self
            .wallets
            .iter()
            .map(|wallet| {
                let balance = wallet.viewer.balance();
                let mut movements: Vec<_> = balance
                    .received
                    .iter()
                    .map(|r| {
                        serde_json::json!({"height":r.height,"txid":hex::encode(r.txid),
                            "direction":"in","coinbase":r.coinbase,"atoms":r.value})
                    })
                    .chain(balance.sent.iter().map(|s| {
                        serde_json::json!({"height":s.height,"txid":hex::encode(s.txid),
                            "direction":"out","atoms":s.spent,"paid_atoms":s.paid,
                            "change_atoms":s.change,"fee_atoms":s.fee,"declared":s.declared})
                    }))
                    .collect();
                movements.sort_by_key(|m| std::cmp::Reverse(m["height"].as_u64().unwrap_or(0)));
                movements.truncate(RECENT);
                serde_json::json!({
                    "label":wallet.label,"note":wallet.note,"address":wallet.address,
                    "view_key":wallet.view_key,"sees_every_spend":wallet.viewer.sees_spends(),
                    "balance_atoms":balance.balance_atoms,
                    "received_atoms":balance.received_atoms,"sent_atoms":balance.sent_atoms,
                    "change_atoms":balance.sent.iter().map(|s| s.change).sum::<u64>(),
                    "recent":movements,
                })
            })
            .collect();
        serde_json::json!({
            "height":self.height(),"scanning":!caught_up,"held_atoms":self.held(),
            "issued_atoms":self.issued,"circulating_atoms":self.circulating(),
            "depth":TREASURY_DEPTH,"wallets":wallets,
        })
    }
}

/// A treasury and what the API last saw of it. The reader keeps its own lock,
/// so a long first read never holds up a request.
pub struct TreasuryCell {
    reader: Mutex<Treasury>,
    seen: Mutex<Seen>,
}

/// What requests read: the report and the circulating supply at its height,
/// once the treasury has been read up to the tip.
#[derive(Clone)]
pub struct Seen {
    pub caught_up: bool,
    pub height: u32,
    pub circulating: u64,
    pub report: serde_json::Value,
}

impl TreasuryCell {
    pub fn new(treasury: Treasury) -> Arc<Self> {
        let seen = Seen {
            caught_up: false,
            height: 0,
            circulating: 0,
            report: treasury.report(false),
        };
        Arc::new(Self {
            reader: Mutex::new(treasury),
            seen: Mutex::new(seen),
        })
    }

    pub fn seen(&self) -> Result<Seen, String> {
        self.seen
            .lock()
            .map(|seen| seen.clone())
            .map_err(|_| "treasury lock poisoned".into())
    }
}

/// Read the treasury on, up to [`TREASURY_DEPTH`] blocks under the tip, at
/// most [`PAGES_PER_TURN`] pages. Takes the node's gate one page at a time.
/// `Ok(true)` once it is up to date.
pub fn catch_up(state: &NodeState) -> Result<bool, String> {
    let Some(cell) = state.treasury.as_ref() else {
        return Ok(true);
    };
    let mut treasury = cell.reader.lock().map_err(|_| "treasury lock poisoned")?;
    if let Some((height, hash)) = treasury.last.clone() {
        let (page, _) = stark_api::page2(state, Some(height), Some(1))?;
        if page.blocks.first().map(|block| &block.hash) != Some(&hash) {
            treasury.restart()?;
        }
    }
    let mut caught_up = false;
    for _ in 0..PAGES_PER_TURN {
        let from = treasury.height() + 1;
        let (mut page, _) = stark_api::page2(state, Some(from), Some(MAX_SCAN_BLOCKS))?;
        let until = page.tip.saturating_sub(TREASURY_DEPTH);
        page.blocks.retain(|block| block.height <= until);
        if page.blocks.is_empty() {
            caught_up = true;
            break;
        }
        treasury.add_page(&page)?;
    }
    let seen = Seen {
        caught_up,
        height: treasury.height(),
        circulating: treasury.circulating(),
        report: treasury.report(caught_up),
    };
    drop(treasury);
    *cell.seen.lock().map_err(|_| "treasury lock poisoned")? = seen;
    Ok(caught_up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantic::stark::protocol::wallet::Account;

    fn profile() -> Profile {
        Profile::for_chain(crate::economics::QUANTIC_PQ_TESTNET_CHAIN_ID).unwrap()
    }

    fn file(wallets: serde_json::Value) -> String {
        serde_json::json!({"schema":TREASURY_SCHEMA,"chain_id":profile().chain_id,"wallets":wallets})
            .to_string()
    }

    #[test]
    fn a_treasury_file_takes_full_view_keys_of_its_chain_only() {
        let profile = profile();
        let team = Account::from_seed(&[71; 32], profile.network, 0).unwrap();
        let other = Account::from_seed(&[72; 32], profile.network, 0).unwrap();
        let full = |account: &Account| account.view_key().unwrap().encode();
        let good = file(serde_json::json!([
            {"label":"Development","view_key":full(&team),"note":"2,000,000 released over 24 months"},
            {"label":"Liquidity","view_key":full(&other)},
        ]));
        let treasury = Treasury::from_file(&good, profile).unwrap();
        assert_eq!((treasury.height(), treasury.held(), treasury.circulating()), (0, 0, 0));
        let report = treasury.report(false);
        assert_eq!(report["scanning"], true);
        assert_eq!(report["wallets"][0]["address"], team.address().encode().unwrap());
        assert_eq!(report["wallets"][1]["label"], "Liquidity");
        assert_eq!(report["wallets"][1]["change_atoms"], 0);

        let refused = |text: String| Treasury::from_file(&text, profile).is_err();
        let incoming = team.incoming_view_key().unwrap().encode();
        assert!(refused(file(serde_json::json!([{"label":"In","view_key":incoming}]))), "incoming key");
        assert!(refused(file(serde_json::json!([]))), "no wallets");
        assert!(refused(file(serde_json::json!([
            {"label":"A","view_key":full(&team)},{"label":"A","view_key":full(&other)}
        ]))), "one label twice");
        assert!(refused(file(serde_json::json!([
            {"label":"A","view_key":full(&team)},{"label":"B","view_key":full(&team)}
        ]))), "one wallet twice");
        let mainnet = Account::from_seed(&[71; 32], 1, 0).unwrap();
        assert!(refused(file(serde_json::json!([{"label":"A","view_key":full(&mainnet)}]))), "another chain's key");
        let mut wrong_chain: serde_json::Value = serde_json::from_str(&good).unwrap();
        wrong_chain["chain_id"] = "zoka-quantic-mainnet".into();
        assert!(refused(wrong_chain.to_string()), "another chain's file");
        let mut extra: serde_json::Value = serde_json::from_str(&good).unwrap();
        extra["extra"] = true.into();
        assert!(refused(extra.to_string()), "an unknown field");
    }
}
