//! Servidor JSON-RPC 2.0 de la billetera, para exchanges
//! (`zoka quantic-pq-wallet-rpc`).
//!
//! Abre una billetera del motor liviano, la mantiene al día con el nodo del
//! exchange (`--api`) y atiende JSON-RPC 2.0 por HTTP en `--rpc-bind`
//! (127.0.0.1:18090 por defecto; otra interfaz solo con `--allow-remote`).
//! Cada pedido lleva `Authorization: Bearer <token>`; el token sale de la
//! variable que nombra `--rpc-token-env` o del archivo `--rpc-token-file`, y
//! tiene 32 caracteres o más.
//!
//! Depósitos: cada cliente recibe una dirección integrada
//! (`make_integrated_address`), y `get_deposits` da cada nota recibida con su
//! código, sus confirmaciones y si un checkpoint ya la fijó. Retiros:
//! `transfer` con un `request_id` del exchange; repetirlo devuelve el mismo
//! retiro en vez de pagar dos veces. `consolidate` junta las notas más chicas:
//! un pago gasta ocho como mucho. Los montos van en átomos (1 ZKA =
//! 1.000.000), como enteros, exactos también en JavaScript (todo el ZKA que
//! va a existir son 2,3·10^13 átomos, menos de 2^53), y cada uno además como
//! texto decimal en ZKA (`amount_zka`); los códigos de cliente, como texto,
//! porque pasan de 2^53 y JavaScript los redondearía.
//!
//! `synced` (y lo que pide estar al día, como `transfer`) exige además que el
//! nodo vaya al paso de la red: que tenga pares y ninguno esté más de dos
//! bloques adelante. Una billetera al día con un nodo atrasado mostraría
//! saldos viejos.
//!
//! La billetera queda bloqueada mientras el servidor corre: la CLI no la
//! puede usar a la vez.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{
    api_bytes, api_json, api_ok, blocking, error, flag, option, parse_address, password, required,
    required_password, resolve, secret_file, stark_cli, submit_payment, Address, IntegratedAddress, Light, Profile,
    ShortAddress, Store,
};
use crate::quantic::{
    stark::protocol::{
        integrated::{memo_tag, random_tag, tag_allowed, tag_memo},
        ledger::ATOMS,
        light::PAYMENT_LIFETIME,
        model::MAX_INPUTS,
        commitment::block_hash,
        scan::{IncomingViewer, ScanPage2, MAX_SCAN_BLOCKS, MAX_SCAN_PAGE_BYTES},
        wallet::IncomingViewKey,
    },
    stark_peers::MINING_SYNC_SLACK,
};

pub const USAGE: &str = "usage: zoka quantic-pq-wallet-rpc --network testnet|mainnet|regtest (--dir DIR [--name WALLET] --password-env VAR|--password-file FILE | --view-key-env VAR|--view-key-file FILE) --rpc-token-env VAR|--rpc-token-file FILE [--api http://127.0.0.1:9140 (mainnet: 9240)] [--rpc-bind 127.0.0.1:18090] [--allow-remote]
  With an incoming view key (zoka quantic-pq-wallet show-view-key --incoming) instead of a wallet, the server watches deposits only: it holds no spending key and cannot pay.";
const DEFAULT_BIND: &str = "127.0.0.1:18090";
const MIN_TOKEN_CHARS: usize = 32;
const SYNC_EVERY: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 64 * 1024;
const MAX_REQUEST_ID: usize = 64;
const MAX_BATCH: usize = 50;

// Códigos de error propios (JSON-RPC deja -32000 a -32099 para el servidor).
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL: i64 = -32603;
const NOT_SYNCED: i64 = -32001;
const NOT_ENOUGH: i64 = -32002;
const BAD_ADDRESS: i64 = -32003;
const REQUEST_REUSED: i64 = -32004;
const NODE_REFUSED: i64 = -32005;
/// What was asked for does not exist (a `request_id` never used): not a
/// malformed request, which stays -32602.
const NOT_FOUND: i64 = -32006;
/// A watch-only server (an incoming view key, no spending key) was asked to
/// pay or for what only a spending wallet knows.
const WATCH_ONLY: i64 = -32007;

/// Blocks below the tip a watch-only server reads again at each sync when no
/// checkpoint is closer: a node that moved to another branch serves other
/// blocks there, and nodes never reorganise below a checkpoint.
const WATCH_REREAD: u32 = 100;
/// Pages a watch-only server reads per sync, like the light wallet.
const WATCH_PAGE_BUDGET: usize = 400;
/// Hashes of the last blocks a watch-only server read, to link the next
/// block read to them and to check a checkpoint against them.
const WATCH_HASHES: u32 = 1024;
/// Times a watch-only server reads again in one sync when the node's blocks
/// change under it.
const WATCH_ATTEMPTS: usize = 3;

/// What a watch-only server does when a page does not follow what it read.
enum Reread {
    /// Read again from above this block.
    From(u32),
    /// Stop this sync, for this reason.
    Stop(String),
}

type RpcResult = Result<Value, (i64, String)>;

/// Un retiro pedido por el exchange, guardado antes de mandarlo.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Withdrawal {
    destination: String,
    amount_atoms: u64,
    memo: String,
    txid: String,
    fee_atoms: u64,
    tag: Option<String>,
    /// La altura de la billetera cuando se armó.
    built_height: u32,
    /// `submitted` si el nodo lo tomó, `rejected` si lo rechazó, `unknown`
    /// si no se supo (sigue reservado hasta minarse o vencer).
    state: String,
    reason: Option<String>,
}

/// Where a withdrawal stands: mined on the chain read (`confirmed`), held by
/// the wallet (`pending`), refused by the node (`rejected`), or `expired`,
/// which tells the exchange to pay the order again with a new `request_id`.
///
/// Bug bounty ZQ-04A and #24 (26/12/2026): `expired` used to mean "neither
/// mined nor held", which a branch change made true of a payment that could
/// still be mined (the wallet forgot it, and the exchange paid twice). A
/// payment can be mined up to block `expiry` (its anchor is in the ledger's
/// window until then), so it is `expired` only once a signed checkpoint
/// (`verified`, the chain the wallet read up to there) covers that block
/// without it. Until then it is `pending`, even if the wallet already gave
/// its notes back on the branch it read.
fn withdrawal_state(mined: bool, held: bool, state: &str, expiry: u32, verified: u32) -> &'static str {
    match (mined, held, state) {
        (true, _, _) => "confirmed",
        (false, true, _) => "pending",
        (false, false, "rejected") => "rejected",
        (false, false, _) if verified >= expiry => "expired",
        (false, false, _) => "pending",
    }
}

/// Lo que el nodo dice de la red en su `GET /status`, leído en cada sync.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct NodeView {
    /// Su propia altura.
    height: Option<u64>,
    /// La punta más alta que informan sus pares (la suya si ninguna es mayor).
    network_height: Option<u64>,
    /// `Some(false)` mientras está atrasado o sin pares; `None` si no lo dice.
    in_step: Option<bool>,
}

/// Un nodo desde la 5.1.5 dice `in_step` y `network_height`; uno anterior da
/// la punta de sus pares (`peers.best_height`), que se juzga igual que en el
/// nodo: con alguna sesión y nadie más de [`MINING_SYNC_SLACK`] adelante.
fn node_view(status: &Value) -> NodeView {
    let height = status["height"].as_u64();
    let peers = &status["peers"];
    let best = peers["best_height"].as_u64();
    let network_height = status["network_height"].as_u64().or_else(|| Some(height?.max(best?)));
    let in_step = status["in_step"].as_bool().or_else(|| {
        let (height, best) = (height?, best?);
        let sessions = peers["outbound"].as_u64()? + peers["inbound"].as_u64()?;
        Some(sessions > 0 && best <= height.saturating_add(MINING_SYNC_SLACK))
    });
    NodeView {
        height,
        network_height,
        in_step,
    }
}

/// La billetera abierta, lo que el servidor sabe del nodo y los retiros.
pub(crate) struct Wallet {
    light: Light,
    profile: Profile,
    api: String,
    lag: Option<String>,
    node: NodeView,
    withdrawals_path: PathBuf,
    withdrawals: BTreeMap<String, Withdrawal>,
    /// Mientras exista, la CLI no puede abrir la misma billetera.
    _lock: File,
}

/// `<name>.json.rpc-withdrawals`, al lado de la billetera.
fn withdrawals_path(wallet: &Path) -> PathBuf {
    let mut path = wallet.as_os_str().to_os_string();
    path.push(".rpc-withdrawals");
    PathBuf::from(path)
}

fn hex_digest(words: &[u32]) -> String {
    hex::encode(words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>())
}

fn invalid(message: impl Into<String>) -> (i64, String) {
    (INVALID_PARAMS, message.into())
}

fn internal(message: impl std::fmt::Display) -> (i64, String) {
    (INTERNAL, message.to_string())
}

/// Un número entero que puede venir como número o como texto.
fn u64_param(params: &Value, name: &str) -> Result<Option<u64>, (i64, String)> {
    match &params[name] {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| invalid(format!("{name} must be a whole number"))),
        Value::String(s) => s
            .parse::<u64>()
            .map(Some)
            .map_err(|_| invalid(format!("{name} must be a whole number"))),
        _ => Err(invalid(format!("{name} must be a whole number"))),
    }
}

fn str_param<'a>(params: &'a Value, name: &str) -> Result<Option<&'a str>, (i64, String)> {
    match &params[name] {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.as_str())),
        _ => Err(invalid(format!("{name} must be a string"))),
    }
}

fn required_str<'a>(params: &'a Value, name: &str) -> Result<&'a str, (i64, String)> {
    str_param(params, name)?.ok_or_else(|| invalid(format!("{name} is required")))
}

impl Wallet {
    /// Abre la billetera `name` de `dir`, la bloquea y lee hasta el nodo.
    fn open(
        store: &Store,
        args: &[String],
        password: &str,
        api: String,
    ) -> Result<Self, String> {
        let (_, path) = store.select(args)?;
        let wallet = fs::canonicalize(&path).map_err(error)?;
        let lock = stark_cli::wallet_lock(&wallet)?;
        let light = Light::open(&wallet, password, store.profile)?;
        let withdrawals_path = withdrawals_path(&wallet);
        let withdrawals = match fs::read(&withdrawals_path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("{} is damaged: {e}", withdrawals_path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("cannot read {}: {e}", withdrawals_path.display())),
        };
        let mut opened = Self {
            light,
            profile: store.profile,
            api,
            lag: None,
            node: NodeView::default(),
            withdrawals_path,
            withdrawals,
            _lock: lock,
        };
        opened.sync();
        Ok(opened)
    }

    /// Lee los bloques nuevos, confirma el checkpoint del nodo y guarda.
    pub(crate) fn sync(&mut self) {
        let before = self.light.wallet.height();
        self.lag = self.light.sync(&self.api);
        if self.lag.is_none() {
            // El nodo es el del exchange, que ya verificó las firmas del
            // checkpoint: la billetera solo comprueba que leyó ese bloque.
            // Si /status no contesta (un nodo ocupado), queda lo leído antes.
            if let Ok((200, status)) = api_json(&self.api, "GET", "/status", None, Duration::from_secs(20)) {
                self.node = node_view(&status);
                let height = status["checkpoint"]["height"].as_u64().unwrap_or(0);
                let hash = status["checkpoint"]["block_hash"].as_str().unwrap_or_default();
                if let (Ok(height), false) = (u32::try_from(height), hash.is_empty()) {
                    if let Err(reason) = self.light.wallet.confirm_checkpoint(height, hash) {
                        self.lag = Some(reason.to_string());
                    }
                }
            }
        }
        if self.light.wallet.height() != before || self.light.retire_pending {
            let _ = self.light.save();
        }
    }

    fn save_withdrawals(&self) -> Result<(), (i64, String)> {
        let bytes = serde_json::to_vec_pretty(&self.withdrawals).map_err(internal)?;
        let mut temporary = self.withdrawals_path.as_os_str().to_os_string();
        temporary.push(".new");
        let temporary = PathBuf::from(temporary);
        fs::write(&temporary, bytes).map_err(internal)?;
        fs::rename(&temporary, &self.withdrawals_path).map_err(internal)
    }

    fn ready(&self) -> Result<(), (i64, String)> {
        if let Some(lag) = &self.lag {
            return Err((NOT_SYNCED, format!("cannot synchronize the wallet: {lag}")));
        }
        if !self.light.wallet.in_sync() {
            return Err((NOT_SYNCED, "the wallet is still reading the chain".into()));
        }
        if self.node.in_step == Some(false) {
            return Err((
                NOT_SYNCED,
                match (self.node.height, self.node.network_height) {
                    (Some(height), Some(network)) if network > height => format!(
                        "the node is behind the network (block {height} of {network}): wait until it catches up"
                    ),
                    _ => "the node is not in step with the network yet (no peers, or still checking their height)".into(),
                },
            ));
        }
        Ok(())
    }

    fn short(&self) -> Result<String, (i64, String)> {
        self.light.accounts[0].address().short().map_err(internal)
    }

    pub(crate) fn call(&mut self, method: &str, params: &Value) -> RpcResult {
        match method {
            "get_info" => Ok(self.info()),
            "get_balance" => Ok(self.balance()),
            "get_address" => {
                let full = self.light.accounts[0].address();
                Ok(json!({"address":self.short()?,"full_address":full.encode().map_err(internal)?}))
            }
            "make_integrated_address" => {
                let short = self.light.accounts[0].address().short_address().map_err(internal)?;
                integrated_address(short, params)
            }
            "split_integrated_address" => split_integrated(self.profile, params),
            "validate_address" => validate(self.profile, params),
            "get_deposits" => self.deposits(params),
            "get_transfer_by_txid" => self.by_txid(params),
            "estimate_fee" => {
                let amount = u64_param(params, "amount_atoms")?
                    .filter(|a| *a > 0)
                    .ok_or_else(|| invalid("amount_atoms is required and positive"))?;
                Ok(match self.light.wallet.quote_total(amount) {
                    Ok((fee, inputs, _)) => json!({"enough":true,"fee_atoms":fee,"inputs":inputs}),
                    Err(reason) => json!({"enough":false,"reason":reason.to_string()}),
                })
            }
            "transfer" => self.transfer(params),
            "consolidate" => self.consolidate(params),
            "get_withdrawal" => {
                let id = required_str(params, "request_id")?;
                let found = self
                    .withdrawals
                    .get(id)
                    .ok_or_else(|| (NOT_FOUND, format!("no withdrawal with request_id {id}")))?;
                Ok(self.withdrawal_status(id, found))
            }
            "get_withdrawals" => Ok(json!({"withdrawals":self
                .withdrawals
                .iter()
                .map(|(id, w)| self.withdrawal_status(id, w))
                .collect::<Vec<_>>()})),
            _ => Err((METHOD_NOT_FOUND, format!("no method {method}"))),
        }
    }

    fn info(&self) -> Value {
        let wallet = &self.light.wallet;
        let ready = self.ready();
        json!({
            "network":self.profile.chain_id,"watch_only":false,
            "wallet_height":wallet.height(),"node_tip":wallet.tip(),
            "network_height":self.node.network_height,"node_in_step":self.node.in_step,
            "synced":ready.is_ok(),"not_synced_reason":ready.err().map(|(_, reason)| reason),
            "lag":self.lag,
            "checkpoint_height":wallet.verified(),"version":env!("CARGO_PKG_VERSION"),
        })
    }

    fn balance(&self) -> Value {
        let b = self.light.wallet.balance();
        json!({
            "height":b.height,"spendable_atoms":b.spendable_atoms,"immature_atoms":b.immature_atoms,
            "reserved_atoms":b.reserved_atoms,
            "total_atoms":b.spendable_atoms.saturating_add(b.immature_atoms).saturating_add(b.reserved_atoms),
            "max_sendable_atoms":b.max_sendable_atoms,"notes":b.notes,
            "pending_withdrawals":self.light.wallet.pendings().len(),
        })
    }

    fn deposit_json(&self, owned: &crate::quantic::stark::protocol::light::OwnedNote) -> Value {
        let wallet = &self.light.wallet;
        json!({
            "deposit_id":hex_digest(&owned.commitment.0),"txid":hex::encode(owned.txid),
            "height":owned.height,"amount_atoms":owned.note.value,
            "tag":owned.tag.map(|t| t.to_string()),
            "confirmations":wallet.height().saturating_sub(owned.height) + 1,
            "finalized":owned.height <= wallet.verified(),
            "coinbase":owned.coinbase,"spent":wallet.is_spent(owned),
        })
    }

    /// Cada nota recibida que no es vuelto de un retiro propio. Sin
    /// `include_coinbase`, tampoco las recompensas de minería.
    fn deposits(&self, params: &Value) -> RpcResult {
        let min = u64_param(params, "min_height")?.unwrap_or(0);
        let max = u64_param(params, "max_height")?.unwrap_or(u64::MAX);
        let tag = u64_param(params, "tag")?;
        let coinbase = params["include_coinbase"].as_bool().unwrap_or(false);
        let deposits: Vec<Value> = self
            .light
            .wallet
            .notes()
            .iter()
            .filter(|n| !n.change && (coinbase || !n.coinbase))
            .filter(|n| (min..=max).contains(&u64::from(n.height)))
            .filter(|n| tag.is_none() || n.tag == tag)
            .map(|n| self.deposit_json(n))
            .collect();
        Ok(json!({"wallet_height":self.light.wallet.height(),"deposits":deposits}))
    }

    fn by_txid(&self, params: &Value) -> RpcResult {
        let txid = required_str(params, "txid")?.trim().to_ascii_lowercase();
        let deposits: Vec<Value> = self
            .light
            .wallet
            .notes()
            .iter()
            .filter(|n| !n.change && hex::encode(n.txid) == txid)
            .map(|n| self.deposit_json(n))
            .collect();
        let withdrawal = self
            .withdrawals
            .iter()
            .find(|(_, w)| w.txid == txid)
            .map(|(id, w)| self.withdrawal_status(id, w));
        Ok(json!({"txid":txid,"deposits":deposits,"withdrawal":withdrawal}))
    }

    /// Lo guardado del retiro y dónde está ahora: `pending`, `confirmed`
    /// (con su altura), `rejected` o `expired`.
    fn withdrawal_status(&self, id: &str, w: &Withdrawal) -> Value {
        let wallet = &self.light.wallet;
        let txid = hex::decode(&w.txid).ok().and_then(|b| <[u8; 32]>::try_from(b).ok());
        let mined = txid.and_then(|t| wallet.history().iter().find(|m| m.txid == t && m.spent > 0));
        let pending = txid.is_some_and(|t| wallet.pendings().iter().any(|p| p.txid == t));
        let expiry = w.built_height.saturating_add(PAYMENT_LIFETIME);
        let status = withdrawal_state(mined.is_some(), pending, &w.state, expiry, wallet.verified());
        let height = mined.map(|m| m.height);
        json!({
            "request_id":id,"txid":w.txid,"destination":w.destination,"amount_atoms":w.amount_atoms,
            "fee_atoms":w.fee_atoms,"tag":w.tag,"memo":w.memo,"status":status,"height":height,
            "confirmations":height.map(|h| wallet.height().saturating_sub(h) + 1),
            "finalized":height.is_some_and(|h| h <= wallet.verified()),"reason":w.reason,
            "expiry_height":expiry,
        })
    }

    fn transfer(&mut self, params: &Value) -> RpcResult {
        let id = required_str(params, "request_id")?;
        if id.is_empty()
            || id.len() > MAX_REQUEST_ID
            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        {
            return Err(invalid(format!(
                "request_id: 1 to {MAX_REQUEST_ID} letters, digits or -_.:"
            )));
        }
        let destination = required_str(params, "destination")?.trim().to_string();
        let amount = u64_param(params, "amount_atoms")?
            .filter(|a| *a > 0)
            .ok_or_else(|| invalid("amount_atoms is required and positive"))?;
        let memo = str_param(params, "memo")?.unwrap_or_default().to_string();
        // The same request again: the same withdrawal, never a second one.
        if let Some(done) = self.withdrawals.get(id) {
            if done.destination == destination && done.amount_atoms == amount && done.memo == memo {
                return Ok(self.withdrawal_status(id, done));
            }
            return Err((
                REQUEST_REUSED,
                format!("request_id {id} was used for another withdrawal"),
            ));
        }
        self.ready()?;
        let (to, tag): (Address, Option<u64>) = resolve(&destination, self.profile, &self.api)
            .map_err(|e| (BAD_ADDRESS, e))?;
        let text = match tag {
            Some(tag) => tag_memo(tag, &memo).map_err(|e| invalid(e.to_string()))?,
            None => memo.clone(),
        };
        let plan = self
            .light
            .wallet
            .plan_for(&self.light.accounts, to, amount, text.as_bytes())
            .map_err(|e| (NOT_ENOUGH, e.to_string()))?;
        let fee = plan.fee;
        let tx = plan.prove_for(&self.light.accounts).map_err(internal)?;
        self.light.wallet.reserve(&tx).map_err(internal)?;
        self.light.save().map_err(internal)?;
        // Written before it leaves: a cut leaves the request on record, and
        // its notes reserved until it is mined or expires.
        let mut record = Withdrawal {
            destination,
            amount_atoms: amount,
            memo,
            txid: hex::encode(tx.txid()),
            fee_atoms: fee,
            tag: tag.map(|t| t.to_string()),
            built_height: self.light.wallet.height(),
            state: "unknown".into(),
            reason: None,
        };
        self.withdrawals.insert(id.to_string(), record.clone());
        self.save_withdrawals()?;
        let sent = submit_payment(&self.api, &tx);
        match sent {
            Ok((status, _)) if (200..300).contains(&status) => record.state = "submitted".into(),
            Ok((status, reply)) => {
                // The node refused it: its notes are free for another one.
                self.light.wallet.release_txid(&tx.txid());
                self.light.save().map_err(internal)?;
                record.state = "rejected".into();
                record.reason = Some(match api_ok(status, reply) {
                    Err(reason) => reason,
                    Ok(_) => format!("HTTP {status}"),
                });
            }
            Err(reason) => record.reason = Some(reason),
        }
        self.withdrawals.insert(id.to_string(), record.clone());
        self.save_withdrawals()?;
        if record.state == "rejected" {
            return Err((
                NODE_REFUSED,
                format!(
                    "the node refused the withdrawal: {}",
                    record.reason.clone().unwrap_or_default()
                ),
            ));
        }
        Ok(self.withdrawal_status(id, &record))
    }

    /// Junta las notas más chicas en una: un pago de la billetera a sí misma
    /// con hasta `max_inputs` (2 a 8, 8 si no se dice) notas que ningún pago
    /// pendiente tiene, de la más chica a la más grande. Un retiro gasta ocho
    /// notas como mucho, las más grandes, así que una billetera llena de
    /// depósitos chicos paga más de una vez después de juntarlos
    /// (`get_balance`: `max_sendable_atoms` contra `spendable_atoms`). Cada
    /// llamada arma un pago con otras notas; el resultado no es un depósito.
    fn consolidate(&mut self, params: &Value) -> RpcResult {
        let at_most = u64_param(params, "max_inputs")?.unwrap_or(MAX_INPUTS as u64);
        if !(2..=MAX_INPUTS as u64).contains(&at_most) {
            return Err(invalid(format!("max_inputs: 2 to {MAX_INPUTS}")));
        }
        self.ready()?;
        let Some(plan) = self
            .light
            .wallet
            .plan_merge(&self.light.accounts, at_most as usize)
            .map_err(|e| (NOT_ENOUGH, e.to_string()))?
        else {
            return Ok(json!({"merged":false,"reason":"fewer than two notes to merge"}));
        };
        let (inputs, amount, fee) = (plan.inputs.len(), plan.amount(), plan.fee);
        let tx = plan.prove_for(&self.light.accounts).map_err(internal)?;
        self.light.wallet.reserve(&tx).map_err(internal)?;
        self.light.save().map_err(internal)?;
        let txid = hex::encode(tx.txid());
        let sent = submit_payment(&self.api, &tx);
        let (status, reason) = match sent {
            Ok((status, _)) if (200..300).contains(&status) => ("pending", None),
            Ok((status, reply)) => {
                // The node refused it: its notes are free again.
                self.light.wallet.release_txid(&tx.txid());
                self.light.save().map_err(internal)?;
                let reason = match api_ok(status, reply) {
                    Err(reason) => reason,
                    Ok(_) => format!("HTTP {status}"),
                };
                return Err((NODE_REFUSED, format!("the node refused the merge: {reason}")));
            }
            // Not known whether it left: its notes stay held until it is
            // mined or expires, as with a withdrawal.
            Err(reason) => ("unknown", Some(reason)),
        };
        Ok(json!({
            "merged":true,"txid":txid,"inputs":inputs,"amount_atoms":amount,"fee_atoms":fee,
            "status":status,"reason":reason,
        }))
    }
}

/// Una dirección de depósito para un cliente: la dirección corta de la
/// billetera y su código (`tag`, o uno al azar). En la mainnet el código 0 es
/// la dirección de la billetera, así que un cliente recibe 1 o más.
fn integrated_address(short: ShortAddress, params: &Value) -> RpcResult {
    let network = short.network;
    let tag = match u64_param(params, "tag")? {
        Some(tag) => tag,
        None => random_tag(network).map_err(|e| (INTERNAL, e.to_string()))?,
    };
    if !tag_allowed(network, tag) {
        return Err((
            INVALID_PARAMS,
            "tag 0 is the wallet's own address on the mainnet: give customers 1 or more".into(),
        ));
    }
    Ok(json!({"integrated_address":IntegratedAddress::new(short, tag).encode(),
        "tag":tag.to_string(),"address":short.encode()}))
}

fn split_integrated(profile: Profile, params: &Value) -> RpcResult {
    let text = required_str(params, "integrated_address")?;
    let integrated = IntegratedAddress::decode(text.trim(), profile.network)
        .map_err(|_| (BAD_ADDRESS, "not an integrated address of this network".to_string()))?;
    Ok(json!({"address":integrated.short.encode(),"tag":integrated.tag.to_string()}))
}

fn validate(profile: Profile, params: &Value) -> RpcResult {
    let text = required_str(params, "address")?;
    Ok(parse_address(text, profile).unwrap_or_else(|| json!({"valid":false})))
}

/// Un servidor que solo ve depósitos: la clave de vista de entrada de la
/// billetera del exchange, sin clave de gasto ni contraseña. Da las mismas
/// direcciones de depósito y los mismos depósitos (con el mismo
/// `deposit_id`) que el servidor de la billetera, pero no puede pagar ni
/// sabe qué se gastó. Lee la cadena desde el principio al arrancar y no
/// guarda nada en disco.
pub(crate) struct Watcher {
    viewer: IncomingViewer,
    profile: Profile,
    api: String,
    short: ShortAddress,
    full: String,
    node: NodeView,
    /// The highest checkpoint of the node whose block is the one this server
    /// read at that height: what is final.
    checkpoint: u32,
    /// The hash of each block read at or above `checkpoint`, and of the last
    /// [`WATCH_HASHES`] blocks: what the next block read has to name as its
    /// parent, and what a checkpoint is checked against.
    hashes: BTreeMap<u32, String>,
    lag: Option<String>,
}

impl Watcher {
    fn open(profile: Profile, key: &str, api: String) -> Result<Self, String> {
        let key = IncomingViewKey::decode(key.trim(), profile.network).map_err(|_| {
            "not an incoming view key of this network: zoka quantic-pq-wallet show-view-key --incoming gives it"
                .to_string()
        })?;
        let address = key.address();
        let mut opened = Self {
            short: address.short_address().map_err(error)?,
            full: address.encode().map_err(error)?,
            viewer: IncomingViewer::new(key),
            profile,
            api,
            node: NodeView::default(),
            checkpoint: 0,
            hashes: BTreeMap::new(),
            lag: None,
        };
        opened.sync();
        Ok(opened)
    }

    fn height(&self) -> u32 {
        self.viewer.next().saturating_sub(1)
    }

    fn sync(&mut self) {
        self.lag = self.read();
    }

    /// Forget what was read above block `height`, to read it again.
    fn rewind(&mut self, height: u32) {
        self.viewer.rewind(height);
        self.hashes.retain(|at, _| *at <= height);
    }

    /// The node's status and the new blocks, as `/scan2` pages: each block
    /// with its header, whose hash is checked, and its parent's hash.
    ///
    /// Bug bounty ZQ-06(f) (26/12/2026): this server read `/scan` pages,
    /// without parents, went back only to the height of the node's checkpoint
    /// and called final everything at or below it, without checking that the
    /// blocks it had read there were that checkpoint's branch. A deposit of
    /// a branch the node had left (while this server missed a few syncs)
    /// stayed, and turned final. Now a block has to name the last one read
    /// as its parent, a checkpoint is final only if its hash is the one read
    /// at its height, and if either fails the server reads again from the
    /// last checkpoint it did confirm (or from the start).
    fn read(&mut self) -> Option<String> {
        let status = match api_json(&self.api, "GET", "/status", None, Duration::from_secs(20)) {
            Ok((200, status)) => status,
            Ok((code, _)) => return Some(format!("the node's status answered HTTP {code}")),
            Err(reason) => return Some(reason),
        };
        if status["chain_id"].as_str() != Some(self.profile.chain_id) {
            return Some("the node at --api runs another chain".into());
        }
        self.node = node_view(&status);
        let Some(tip) = self.node.height.and_then(|h| u32::try_from(h).ok()) else {
            return Some("the node did not say its height".into());
        };
        let reported = status["checkpoint"]["height"]
            .as_u64()
            .and_then(|h| u32::try_from(h).ok())
            .zip(status["checkpoint"]["block_hash"].as_str().map(str::to_string));
        // Above the last checkpoint it confirmed, or in the last
        // [`WATCH_REREAD`] blocks, a node that moved to another branch serves
        // other blocks: they are read again at each sync.
        let again = self.checkpoint.max(tip.saturating_sub(WATCH_REREAD)).min(self.height());
        self.rewind(again);
        for attempt in 1..=WATCH_ATTEMPTS {
            match self.read_pages(tip) {
                Ok(()) => {}
                Err(Reread::From(height)) => {
                    self.rewind(height);
                    continue;
                }
                Err(Reread::Stop(reason)) => return Some(reason),
            }
            match reported.as_ref().filter(|(height, _)| *height > self.checkpoint) {
                Some((height, hash)) if *height <= self.height() => match self.hashes.get(height) {
                    Some(read) if read == hash => self.confirm(*height),
                    // Another branch was read there (the node moved while
                    // this server read it): from the last confirmed one
                    // again, and after the last attempt what was read stays,
                    // not final.
                    Some(_) if attempt < WATCH_ATTEMPTS => {
                        self.rewind(self.checkpoint);
                        continue;
                    }
                    Some(_) => {
                        return Some(
                            "the node's checkpoint is not the block it serves at that height: nothing above the last checkpoint read is final yet".into(),
                        )
                    }
                    // Too old to tell: it confirms nothing.
                    None => {}
                },
                _ => {}
            }
            return None;
        }
        Some("the node's blocks keep changing: reading again at the next sync".into())
    }

    /// Pages from the next block up to the node's tip, each block linked to
    /// the last one read.
    fn read_pages(&mut self, tip: u32) -> Result<(), Reread> {
        for _ in 0..WATCH_PAGE_BUDGET {
            if self.viewer.next() > tip {
                return Ok(());
            }
            let path = format!("/scan2?from={}&count={MAX_SCAN_BLOCKS}", self.viewer.next());
            let bytes = api_bytes(&self.api, &path, MAX_SCAN_PAGE_BYTES).map_err(Reread::Stop)?;
            let Ok(page) = ScanPage2::decode(&bytes) else {
                return Err(Reread::Stop("the node sent an unreadable scan page".into()));
            };
            if page.network != self.profile.network || page.from != self.viewer.next() {
                return Err(Reread::Stop("the node's scan page was refused: not the page asked for".into()));
            }
            let empty = page.blocks.is_empty();
            for block in &page.blocks {
                let height = block.height;
                let hash = block_hash(
                    &block.prev_hash,
                    &block.merkle_root,
                    &block.state_root,
                    block.timestamp,
                    block.nonce,
                    u64::from(height),
                );
                if hash != block.hash {
                    return Err(Reread::Stop("the node's scan page was refused: a block hash does not match its header".into()));
                }
                let parent = height.checked_sub(1).filter(|h| *h > 0);
                if let Some(parent) = parent {
                    match self.hashes.get(&parent) {
                        Some(read) if *read == block.prev_hash => {}
                        // The node's chain leaves the one read at or below
                        // the parent: from the last confirmed checkpoint, or,
                        // if it leaves that one too, from the start.
                        Some(_) | None => {
                            let from = if parent > self.checkpoint { self.checkpoint } else { 0 };
                            if from == 0 {
                                self.checkpoint = 0;
                            }
                            return Err(Reread::From(from));
                        }
                    }
                }
                if let Err(reason) = self.viewer.add(&block.view()) {
                    return Err(Reread::Stop(format!("the node's scan page was refused: {reason}")));
                }
                self.hashes.insert(height, block.hash.clone());
            }
            self.forget_old_hashes();
            if empty {
                return Ok(());
            }
        }
        Err(Reread::Stop(format!("read up to block {} of {tip}", self.height())))
    }

    fn confirm(&mut self, height: u32) {
        self.checkpoint = height;
        self.forget_old_hashes();
    }

    /// Below the confirmed checkpoint the chain never changes: only its hash
    /// and the last [`WATCH_HASHES`] are kept.
    fn forget_old_hashes(&mut self) {
        let keep = self.checkpoint.max(self.height().saturating_sub(WATCH_HASHES));
        let checkpoint = self.checkpoint;
        self.hashes.retain(|at, _| *at >= keep || *at == checkpoint);
    }

    fn ready(&self) -> Result<(), (i64, String)> {
        if let Some(lag) = &self.lag {
            return Err((NOT_SYNCED, format!("cannot synchronize the server: {lag}")));
        }
        if self.node.height.is_some_and(|tip| u64::from(self.height()) < tip) {
            return Err((NOT_SYNCED, "the server is still reading the chain".into()));
        }
        if self.node.in_step == Some(false) {
            return Err((
                NOT_SYNCED,
                match (self.node.height, self.node.network_height) {
                    (Some(height), Some(network)) if network > height => format!(
                        "the node is behind the network (block {height} of {network}): wait until it catches up"
                    ),
                    _ => "the node is not in step with the network yet (no peers, or still checking their height)".into(),
                },
            ));
        }
        Ok(())
    }

    fn call(&mut self, method: &str, params: &Value) -> RpcResult {
        match method {
            "get_info" => {
                let ready = self.ready();
                Ok(json!({
                    "network":self.profile.chain_id,"watch_only":true,
                    "wallet_height":self.height(),"node_tip":self.node.height,
                    "network_height":self.node.network_height,"node_in_step":self.node.in_step,
                    "synced":ready.is_ok(),"not_synced_reason":ready.err().map(|(_, reason)| reason),
                    "lag":self.lag,"checkpoint_height":self.checkpoint.min(self.height()),
                    "version":env!("CARGO_PKG_VERSION"),
                }))
            }
            "get_address" => Ok(json!({"address":self.short.encode(),"full_address":self.full})),
            "make_integrated_address" => integrated_address(self.short, params),
            "split_integrated_address" => split_integrated(self.profile, params),
            "validate_address" => validate(self.profile, params),
            "get_deposits" => {
                let min = u64_param(params, "min_height")?.unwrap_or(0);
                let max = u64_param(params, "max_height")?.unwrap_or(u64::MAX);
                let tag = u64_param(params, "tag")?;
                let coinbase = params["include_coinbase"].as_bool().unwrap_or(false);
                let deposits: Vec<Value> = self
                    .deposits()
                    .into_iter()
                    .filter(|(d, _)| coinbase || d["coinbase"] == false)
                    .filter(|(d, _)| d["height"].as_u64().is_some_and(|h| (min..=max).contains(&h)))
                    .filter(|(_, t)| tag.is_none() || *t == tag)
                    .map(|(d, _)| d)
                    .collect();
                Ok(json!({"wallet_height":self.height(),"deposits":deposits}))
            }
            "get_transfer_by_txid" => {
                let txid = required_str(params, "txid")?.trim().to_ascii_lowercase();
                let deposits: Vec<Value> = self
                    .deposits()
                    .into_iter()
                    .map(|(d, _)| d)
                    .filter(|d| d["txid"] == txid.as_str())
                    .collect();
                Ok(json!({"txid":txid,"deposits":deposits,"withdrawal":null}))
            }
            "get_balance" | "estimate_fee" | "transfer" | "consolidate" | "get_withdrawal"
            | "get_withdrawals" => Err((
                WATCH_ONLY,
                format!("{method}: this server watches deposits only; it holds no spending key"),
            )),
            _ => Err((METHOD_NOT_FOUND, format!("no method {method}"))),
        }
    }

    /// Lo recibido que no es vuelto propio, como lo da la billetera:
    /// `spent` es `null` porque una clave de entrada no ve los gastos.
    fn deposits(&self) -> Vec<(Value, Option<u64>)> {
        let height = self.height();
        let settled = self.checkpoint.min(height);
        self.viewer
            .receipts()
            .received
            .into_iter()
            .filter(|r| !r.change)
            .map(|r| {
                let tag = memo_tag(&r.memo);
                let deposit = json!({
                    "deposit_id":hex_digest(&r.commitment.0),"txid":hex::encode(r.txid),
                    "height":r.height,"amount_atoms":r.value,"tag":tag.map(|t| t.to_string()),
                    "confirmations":height.saturating_sub(r.height) + 1,
                    "finalized":r.height <= settled,"coinbase":r.coinbase,"spent":null,
                });
                (deposit, tag)
            })
            .collect()
    }
}

/// Lo que atiende el servidor: la billetera del exchange, o solo su clave de
/// vista de entrada.
pub(crate) enum Server {
    Hot(Box<Wallet>),
    Watch(Box<Watcher>),
}

impl From<Wallet> for Server {
    fn from(wallet: Wallet) -> Self {
        Self::Hot(Box::new(wallet))
    }
}

impl From<Watcher> for Server {
    fn from(watcher: Watcher) -> Self {
        Self::Watch(Box::new(watcher))
    }
}

impl Server {
    fn call(&mut self, method: &str, params: &Value) -> RpcResult {
        match self {
            Self::Hot(wallet) => wallet.call(method, params),
            Self::Watch(watcher) => watcher.call(method, params),
        }
    }

    pub(crate) fn sync(&mut self) {
        match self {
            Self::Hot(wallet) => wallet.sync(),
            Self::Watch(watcher) => watcher.sync(),
        }
    }
}

/// Cada `<nombre>_atoms` entero también como `<nombre>_zka`, texto decimal
/// con los seis decimales de ZKA ("1.500000"): lo que una contabilidad en
/// otro lenguaje lee sin coma flotante.
fn with_zka(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, inner) in map {
                let inner = with_zka(inner);
                if let (Some(stem), Some(atoms)) = (key.strip_suffix("_atoms"), inner.as_u64()) {
                    out.insert(format!("{stem}_zka"), Value::String(zka_text(atoms)));
                }
                out.insert(key, inner);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(with_zka).collect()),
        other => other,
    }
}

fn zka_text(atoms: u64) -> String {
    format!("{}.{:06}", atoms / ATOMS, atoms % ATOMS)
}

/// Lo que comparten los pedidos y la lectura periódica.
pub(crate) struct Shared {
    pub(crate) wallet: Mutex<Server>,
    token: Zeroizing<String>,
}

impl Shared {
    pub(crate) fn new(server: impl Into<Server>, token: Zeroizing<String>) -> Result<Self, String> {
        if token.chars().count() < MIN_TOKEN_CHARS {
            return Err(format!("the RPC token needs {MIN_TOKEN_CHARS} characters or more"));
        }
        Ok(Self {
            wallet: Mutex::new(server.into()),
            token,
        })
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(given) = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        else {
            return false;
        };
        let (a, b) = (given.as_bytes(), self.token.as_bytes());
        // Same time whatever byte differs.
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

fn reply(id: &Value, result: RpcResult) -> Value {
    match result {
        Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
        Err((code, message)) => {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
        }
    }
}

/// Un pedido: `None` si era una notificación (sin `id`), que no se contesta.
fn one(shared: &Shared, request: &Value) -> Option<Value> {
    let id = request.get("id").cloned();
    let Some(method) = request["method"].as_str().filter(|_| request["jsonrpc"] == "2.0") else {
        return Some(reply(
            &id.unwrap_or(Value::Null),
            Err((INVALID_REQUEST, "a JSON-RPC 2.0 request has jsonrpc \"2.0\" and a method".into())),
        ));
    };
    let params = match &request["params"] {
        Value::Null => json!({}),
        Value::Object(_) => request["params"].clone(),
        _ => {
            return id.map(|id| reply(&id, Err(invalid("params must be an object"))));
        }
    };
    let result = match shared.wallet.lock() {
        Ok(mut wallet) => wallet.call(method, &params).map(with_zka),
        Err(_) => Err(internal("the wallet lock was poisoned: restart the server")),
    };
    id.map(|id| reply(&id, result))
}

async fn handle(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: String) -> Response {
    if !shared.authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong Bearer token").into_response();
    }
    let request: Value = match serde_json::from_str(&body) {
        Ok(value) => value,
        Err(e) => {
            return Json(reply(&Value::Null, Err((PARSE_ERROR, e.to_string())))).into_response()
        }
    };
    let answered = blocking(move || {
        Ok(match request {
            Value::Array(batch) if batch.is_empty() || batch.len() > MAX_BATCH => Some(reply(
                &Value::Null,
                Err((INVALID_REQUEST, format!("a batch has 1 to {MAX_BATCH} requests"))),
            )),
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(|r| one(&shared, r)).collect();
                (!replies.is_empty()).then(|| Value::Array(replies))
            }
            single => one(&shared, &single),
        })
    })
    .await;
    match answered {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(reason) => Json(reply(&Value::Null, Err(internal(reason)))).into_response(),
    }
}

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/json_rpc", post(handle))
        .route("/", post(handle))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(shared)
}

/// Lee los bloques nuevos cada [`SYNC_EVERY`] mientras el servidor corre.
pub(crate) fn spawn_sync(shared: Arc<Shared>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SYNC_EVERY);
        loop {
            every.tick().await;
            let shared = shared.clone();
            let _ = blocking(move || {
                if let Ok(mut wallet) = shared.wallet.lock() {
                    wallet.sync();
                }
                Ok(())
            })
            .await;
        }
    })
}

pub async fn run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| matches!(a.as_str(), "help" | "--help" | "-h")) {
        println!("{USAGE}");
        return Ok(());
    }
    let profile = Profile::named(required(args, "--network")?)?;
    let bind: SocketAddr = option(args, "--rpc-bind")
        .unwrap_or(DEFAULT_BIND)
        .parse()
        .map_err(|_| "--rpc-bind must be an IP and a port, like 127.0.0.1:18090")?;
    if !bind.ip().is_loopback() && !flag(args, "--allow-remote") {
        return Err(format!(
            "{bind} is reachable from other machines: add --allow-remote if that is intended, behind a firewall"
        ));
    }
    let token = match (option(args, "--rpc-token-env"), option(args, "--rpc-token-file")) {
        (Some(variable), None) => Zeroizing::new(
            std::env::var(variable).map_err(|_| format!("{variable} is not set"))?,
        ),
        (None, Some(path)) => secret_file(Path::new(path), "the RPC token")?,
        (Some(_), Some(_)) => {
            return Err("give the RPC token one way: --rpc-token-env or --rpc-token-file".into())
        }
        (None, None) => {
            return Err("the RPC token is required: --rpc-token-env VAR or --rpc-token-file FILE".into())
        }
    };
    let api = option(args, "--api").map_or_else(|| super::default_api(profile), str::to_string);
    let view_key = match (option(args, "--view-key-env"), option(args, "--view-key-file")) {
        (Some(variable), None) => Some(Zeroizing::new(
            std::env::var(variable).map_err(|_| format!("{variable} is not set"))?,
        )),
        (None, Some(path)) => Some(secret_file(Path::new(path), "the view key")?),
        (Some(_), Some(_)) => {
            return Err("give the view key one way: --view-key-env or --view-key-file".into())
        }
        (None, None) => None,
    };
    let server: Server = match view_key {
        Some(key) => {
            if option(args, "--dir").is_some() || password(args)?.is_some() {
                return Err("a watch-only server (--view-key-…) takes no wallet: no --dir and no password".into());
            }
            blocking(move || Watcher::open(profile, &key, api)).await?.into()
        }
        None => {
            let store = Store {
                dir: PathBuf::from(required(args, "--dir")?),
                profile,
            };
            let password = required_password(args)?;
            let args = args.to_vec();
            blocking(move || Wallet::open(&store, &args, &password, api)).await?.into()
        }
    };
    let watch_only = matches!(server, Server::Watch(_));
    let shared = Arc::new(Shared::new(server, token)?);
    spawn_sync(shared.clone());
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| format!("cannot listen on {bind}: {e}"))?;
    println!(
        "Zoka wallet JSON-RPC 2.0{} listening on http://{bind}/json_rpc",
        if watch_only { " (watch-only: deposits, no spending key)" } else { "" }
    );
    axum::serve(listener, router(shared))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantic::{
        stark::protocol::ledger::{conventional_fee, ATOMS},
        stark_api, stark_node,
        stark_wallet::act,
    };

    const TOKEN: &str = "an exchange token of 32 characters or more";

    fn args(dir: &Path, more: &[&str]) -> Vec<String> {
        let mut all: Vec<String> = [
            "--network",
            "regtest",
            "--dir",
            dir.to_str().unwrap(),
            "--password",
            "a test password",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        all.extend(more.iter().map(|s| s.to_string()));
        all
    }

    fn call(shared: &Shared, method: &str, params: Value) -> Value {
        one(
            shared,
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
        )
        .unwrap()
    }

    fn sync(shared: &Shared) {
        shared.wallet.lock().unwrap().sync();
    }

    /// One HTTP request by hand: the status line and the body.
    async fn post(address: SocketAddr, token: Option<&str>, body: &str) -> (String, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let auth = token
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "POST /json_rpc HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        let status = answer.lines().next().unwrap_or_default().to_string();
        let body = answer.split("\r\n\r\n").nth(1).unwrap_or_default().to_string();
        (status, body)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_exchange_takes_a_tagged_deposit_and_pays_a_withdrawal_once() {
        let dir = tempfile::tempdir().unwrap();
        let customer = act("new", &args(dir.path(), &["--name", "customer"])).await.unwrap();
        let customer_address =
            Address::decode(customer["address"].as_str().unwrap(), 3).unwrap();
        // Withdrawals go to its full address: it never published the short one.
        let customer_full = customer["address"].as_str().unwrap().to_string();
        let exchange = act("new", &args(dir.path(), &["--name", "exchange"])).await.unwrap();
        let exchange_address =
            Address::decode(exchange["address"].as_str().unwrap(), 3).unwrap();

        // The exchange's node: the premine and a block go to the customer.
        let storage = Arc::new(
            crate::storage::RocksDbStorage::new(dir.path().join("node")).unwrap(),
        );
        storage
            .put_raw(
                stark_api::DB_MARKER,
                Profile::REGTEST.chain_id.as_bytes().to_vec(),
            )
            .unwrap();
        let node = stark_api::NodeState::new(storage).unwrap();
        stark_node::mine_once(&node, customer_address.clone()).await.unwrap();
        stark_node::mine_once(&node, customer_address.clone()).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let served = node.clone();
        let api_server =
            tokio::spawn(async move { axum::serve(listener, stark_api::router(served)).await });

        // The exchange publishes its address once, so payers resolve it.
        act("publish-address", &args(dir.path(), &["--name", "exchange", "--api", &api]))
            .await
            .unwrap();
        let store = Store {
            dir: dir.path().to_path_buf(),
            profile: Profile::REGTEST,
        };
        let wallet = {
            let (args, api) = (args(dir.path(), &["--name", "exchange"]), api.clone());
            blocking(move || Wallet::open(&store, &args, "a test password", api))
                .await
                .unwrap()
        };
        assert!(Shared::new(
            Wallet::open(
                &Store {
                    dir: dir.path().to_path_buf(),
                    profile: Profile::REGTEST
                },
                &args(dir.path(), &["--name", "customer"]),
                "a test password",
                api.clone()
            )
            .unwrap(),
            Zeroizing::new("short".into())
        )
        .is_err(), "a short token is refused");
        let shared = Arc::new(Shared::new(wallet, Zeroizing::new(TOKEN.into())).unwrap());
        let info = call(&shared, "get_info", json!({}))["result"].clone();
        assert_eq!((info["synced"].as_bool(), info["wallet_height"].as_u64()), (Some(true), Some(2)), "{info}");
        // Regtest runs alone on purpose: its node is in step with itself.
        assert_eq!((info["node_in_step"].as_bool(), info["network_height"].as_u64()), (Some(true), Some(2)), "{info}");
        assert!(info["not_synced_reason"].is_null(), "{info}");

        // A deposit address for customer 9007199254740993 (above 2^53).
        let made = call(&shared, "make_integrated_address", json!({"tag":"9007199254740993"}))["result"].clone();
        let integrated = made["integrated_address"].as_str().unwrap().to_string();
        assert_eq!(made["tag"], "9007199254740993");
        let split = call(&shared, "split_integrated_address", json!({"integrated_address":integrated}))["result"].clone();
        assert_eq!(split["tag"], "9007199254740993");
        assert_eq!(call(&shared, "validate_address", json!({"address":integrated}))["result"]["kind"], "integrated");
        assert_eq!(call(&shared, "validate_address", json!({"address":"nope"}))["result"]["valid"], false);

        // The customer pays it with the CLI, and it is mined.
        let sent = act(
            "send",
            &args(dir.path(), &["--name", "customer", "--api", &api, "--to", &integrated, "--amount", "3", "--memo", "my first deposit"]),
        )
        .await
        .unwrap();
        assert_eq!(sent["tag"], "9007199254740993", "{sent}");
        stark_node::mine_once(&node, customer_address.clone()).await.unwrap();
        {
            let shared = shared.clone();
            blocking(move || {
                sync(&shared);
                Ok(())
            })
            .await
            .unwrap();
        }
        let found = call(&shared, "get_deposits", json!({}))["result"].clone();
        let deposits = found["deposits"].as_array().unwrap();
        assert_eq!(deposits.len(), 1, "{found}");
        assert_eq!(deposits[0]["tag"], "9007199254740993");
        assert_eq!(deposits[0]["amount_atoms"], 3 * ATOMS);
        assert_eq!(deposits[0]["amount_zka"], "3.000000", "each amount also as decimal text");
        assert_eq!(deposits[0]["txid"], sent["txid"]);
        assert_eq!(deposits[0]["confirmations"], 1);
        assert_eq!(deposits[0]["coinbase"], false);
        let tagged = call(&shared, "get_deposits", json!({"tag":"9007199254740993"}))["result"].clone();
        assert_eq!(tagged["deposits"].as_array().unwrap().len(), 1);
        let other = call(&shared, "get_deposits", json!({"tag":7}))["result"].clone();
        assert!(other["deposits"].as_array().unwrap().is_empty());
        let by_txid = call(&shared, "get_transfer_by_txid", json!({"txid":sent["txid"]}))["result"].clone();
        assert_eq!(by_txid["deposits"].as_array().unwrap().len(), 1);

        // Watch-only, with the exchange's incoming view key alone: the same
        // deposit addresses and deposits, and no way to pay.
        let viewed = act("show-view-key", &args(dir.path(), &["--name", "exchange", "--incoming"]))
            .await
            .unwrap();
        let key = viewed["view_key"].as_str().unwrap().to_string();
        let watcher = {
            let api = api.clone();
            blocking(move || Watcher::open(Profile::REGTEST, &key, api)).await.unwrap()
        };
        let watch = Arc::new(Shared::new(watcher, Zeroizing::new(TOKEN.into())).unwrap());
        let info = call(&watch, "get_info", json!({}))["result"].clone();
        assert_eq!((info["watch_only"].as_bool(), info["synced"].as_bool(), info["wallet_height"].as_u64()), (Some(true), Some(true), Some(3)), "{info}");
        let made_again = call(&watch, "make_integrated_address", json!({"tag":"9007199254740993"}))["result"].clone();
        assert_eq!(made_again["integrated_address"], integrated.as_str());
        let seen = call(&watch, "get_deposits", json!({}))["result"].clone();
        let seen = seen["deposits"].as_array().unwrap().clone();
        assert_eq!(seen.len(), 1, "{seen:?}");
        for field in ["deposit_id", "txid", "height", "amount_atoms", "amount_zka", "tag", "confirmations", "finalized", "coinbase"] {
            assert_eq!(seen[0][field], deposits[0][field], "{field}");
        }
        assert!(seen[0]["spent"].is_null(), "an incoming key does not see spends");
        assert_eq!(call(&watch, "get_deposits", json!({"tag":7}))["result"]["deposits"].as_array().unwrap().len(), 0);
        assert_eq!(call(&watch, "get_transfer_by_txid", json!({"txid":sent["txid"]}))["result"]["deposits"].as_array().unwrap().len(), 1);
        for method in ["transfer", "get_balance", "consolidate", "get_withdrawal", "estimate_fee"] {
            assert_eq!(call(&watch, method, json!({}))["error"]["code"], WATCH_ONLY, "{method}");
        }

        // A withdrawal back to the customer, asked twice: paid once.
        let balance = call(&shared, "get_balance", json!({}))["result"].clone();
        assert_eq!(balance["spendable_atoms"], 3 * ATOMS, "{balance}");
        assert_eq!(balance["spendable_zka"], "3.000000", "{balance}");
        let withdrawal = json!({"request_id":"w-1","destination":customer_full,"amount_atoms":ATOMS});
        let first = {
            let (shared, withdrawal) = (shared.clone(), withdrawal.clone());
            blocking(move || Ok(call(&shared, "transfer", withdrawal))).await.unwrap()
        };
        let first = first["result"].clone();
        assert_eq!(first["status"], "pending", "{first}");
        assert_eq!(first["fee_atoms"], conventional_fee(1, 2));
        let again = call(&shared, "transfer", withdrawal.clone())["result"].clone();
        assert_eq!(again["txid"], first["txid"], "the same request is the same withdrawal");
        let pendings = match &*shared.wallet.lock().unwrap() {
            Server::Hot(wallet) => wallet.light.wallet.pendings().len(),
            Server::Watch(_) => unreachable!("a hot wallet"),
        };
        assert_eq!(pendings, 1);
        let reused = call(
            &shared,
            "transfer",
            json!({"request_id":"w-1","destination":customer_full,"amount_atoms":2 * ATOMS}),
        );
        assert_eq!(reused["error"]["code"], REQUEST_REUSED);

        // Mined: confirmed, with its height.
        stark_node::mine_once(&node, customer_address.clone()).await.unwrap();
        {
            let shared = shared.clone();
            blocking(move || {
                sync(&shared);
                Ok(())
            })
            .await
            .unwrap();
        }
        let done = call(&shared, "get_withdrawal", json!({"request_id":"w-1"}))["result"].clone();
        assert_eq!((done["status"].as_str(), done["height"].as_u64()), (Some("confirmed"), Some(4)), "{done}");
        // Its change is not a deposit.
        let found = call(&shared, "get_deposits", json!({}))["result"].clone();
        assert_eq!(found["deposits"].as_array().unwrap().len(), 1, "{found}");
        assert_eq!(call(&shared, "no_such_method", json!({}))["error"]["code"], METHOD_NOT_FOUND);
        let unknown = call(&shared, "get_withdrawal", json!({"request_id":"never-asked"}));
        assert_eq!(unknown["error"]["code"], NOT_FOUND, "{unknown}");
        assert_eq!(call(&shared, "get_withdrawal", json!({}))["error"]["code"], INVALID_PARAMS);

        // One note left (the withdrawal's change): nothing to merge.
        let alone = call(&shared, "consolidate", json!({}))["result"].clone();
        assert_eq!(alone["merged"], false, "{alone}");
        assert_eq!(call(&shared, "consolidate", json!({"max_inputs":9}))["error"]["code"], INVALID_PARAMS);
        // Two coinbases of its own mature: three notes merge into one.
        for _ in 0..4 {
            stark_node::mine_once(&node, exchange_address.clone()).await.unwrap();
        }
        {
            let shared = shared.clone();
            blocking(move || {
                sync(&shared);
                Ok(())
            })
            .await
            .unwrap();
        }
        let before = call(&shared, "get_balance", json!({}))["result"].clone();
        let merged = {
            let shared = shared.clone();
            blocking(move || Ok(call(&shared, "consolidate", json!({})))).await.unwrap()
        };
        let merged = merged["result"].clone();
        assert_eq!((merged["merged"].as_bool(), merged["status"].as_str()), (Some(true), Some("pending")), "{merged}");
        let inputs = merged["inputs"].as_u64().unwrap() as usize;
        assert!(inputs >= 3, "{merged}");
        assert_eq!(merged["fee_atoms"], conventional_fee(inputs, 2));
        stark_node::mine_once(&node, customer_address.clone()).await.unwrap();
        {
            let shared = shared.clone();
            blocking(move || {
                sync(&shared);
                Ok(())
            })
            .await
            .unwrap();
        }
        let after = call(&shared, "get_balance", json!({}))["result"].clone();
        let total = |b: &Value| b["total_atoms"].as_u64().unwrap();
        assert_eq!(total(&after), total(&before) - conventional_fee(inputs, 2), "{after}");
        let found = call(&shared, "get_deposits", json!({}))["result"].clone();
        assert_eq!(found["deposits"].as_array().unwrap().len(), 1, "a merge is not a deposit: {found}");
        // Nor for the watch-only server, which sees no spends: the wallet
        // marks the merged note as its own change.
        {
            let watch = watch.clone();
            blocking(move || {
                sync(&watch);
                Ok(())
            })
            .await
            .unwrap();
        }
        let seen = call(&watch, "get_deposits", json!({}))["result"].clone();
        assert_eq!(seen["wallet_height"], found["wallet_height"], "{seen}");
        assert_eq!(seen["deposits"].as_array().unwrap().len(), 1, "{seen}");

        // Over HTTP: no token or a wrong one is refused; the right one answers.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let rpc_server = tokio::spawn(async move { axum::serve(listener, router(shared)).await });
        let body = r#"{"jsonrpc":"2.0","id":"a","method":"get_info"}"#;
        assert!(post(address, None, body).await.0.contains("401"));
        assert!(post(address, Some("a wrong token of 32 characters or more!"), body).await.0.contains("401"));
        let (status, reply) = post(address, Some(TOKEN), body).await;
        assert!(status.contains("200"), "{status}");
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!((reply["id"].as_str(), reply["result"]["synced"].as_bool()), (Some("a"), Some(true)), "{reply}");
        let batch = r#"[{"jsonrpc":"2.0","id":1,"method":"get_balance"},{"jsonrpc":"2.0","method":"get_info"}]"#;
        let (_, reply) = post(address, Some(TOKEN), batch).await;
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply.as_array().unwrap().len(), 1, "a notification gets no reply: {reply}");
        rpc_server.abort();
        api_server.abort();
    }

    #[test]
    fn a_wallet_is_synced_only_while_its_node_is_in_step_with_the_network() {
        // 5.1.5 on: the node says it.
        let behind = json!({"height":7072,"network_height":17960,"in_step":false,
            "peers":{"outbound":2,"inbound":1,"best_height":17960}});
        let view = node_view(&behind);
        assert_eq!(view, NodeView { height: Some(7072), network_height: Some(17960), in_step: Some(false) });
        let caught_up = json!({"height":17960,"network_height":17960,"in_step":true});
        assert_eq!(node_view(&caught_up).in_step, Some(true));
        // A 5.1.4 node: judged from its peers' best tip, with the same slack.
        let old = |height: u64, best: u64, outbound: u64| json!({"height":height,
            "peers":{"outbound":outbound,"inbound":0,"best_height":best}});
        assert_eq!(node_view(&old(7072, 17960, 2)).in_step, Some(false));
        assert_eq!(node_view(&old(17958, 17960, 2)).in_step, Some(true));
        assert_eq!(node_view(&old(17960, 0, 0)).in_step, Some(false), "alone: not in step");
        assert_eq!(node_view(&old(7072, 17960, 2)).network_height, Some(17960));
        // A node that says nothing about its peers: unknown, as before.
        assert_eq!(node_view(&json!({"height":5})).in_step, None);
    }

    /// Bug bounty ZQ-04A and #24 (26/12/2026): a withdrawal the wallet no
    /// longer holds is `expired`, and paid again by the exchange, only once a
    /// signed checkpoint covers its expiry block; before, a branch change was
    /// enough. Mined, held and refused stay as they were.
    #[test]
    fn a_withdrawal_expires_only_under_a_checkpoint_past_its_expiry() {
        let expiry = 40 + PAYMENT_LIFETIME;
        for state in ["submitted", "unknown"] {
            // Neither mined nor held on the branch read, checkpoint below: pending.
            assert_eq!(withdrawal_state(false, false, state, expiry, 0), "pending");
            assert_eq!(withdrawal_state(false, false, state, expiry, expiry - 1), "pending");
            assert_eq!(withdrawal_state(false, false, state, expiry, expiry), "expired");
            assert_eq!(withdrawal_state(false, true, state, expiry, expiry + 9), "pending");
            assert_eq!(withdrawal_state(true, false, state, expiry, 0), "confirmed");
        }
        assert_eq!(withdrawal_state(false, false, "rejected", expiry, 0), "rejected");
    }

    #[test]
    fn every_amount_in_atoms_also_comes_as_decimal_zka() {
        assert_eq!(ATOMS, 1_000_000, "six decimals");
        let reply = with_zka(json!({"fee_atoms":100,"tag":"7","deposits":[{"amount_atoms":3_500_000u64}],
            "nested":{"max_sendable_atoms":23_000_000_000_000u64},"height":9}));
        assert_eq!(reply["fee_zka"], "0.000100");
        assert_eq!(reply["deposits"][0]["amount_zka"], "3.500000");
        assert_eq!(reply["nested"]["max_sendable_zka"], "23000000.000000");
        assert_eq!(reply["fee_atoms"], 100, "the whole numbers stay");
        assert!(reply.get("height_zka").is_none() && reply.get("tag_zka").is_none());
    }

    #[test]
    fn a_secret_file_gives_its_line_without_the_line_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        std::fs::write(&path, "an exchange token of 32 characters or more\r\n").unwrap();
        assert_eq!(secret_file(&path, "the RPC token").unwrap().as_str(), TOKEN);
        std::fs::write(&path, "no line end").unwrap();
        assert_eq!(secret_file(&path, "the RPC token").unwrap().as_str(), "no line end");
        assert!(secret_file(&dir.path().join("missing"), "the RPC token").is_err());
    }

    /// A node by hand for the watch-only server: `/status` and `/scan2` from
    /// what the test puts in `chain` (the status JSON and the blocks).
    fn hand_node(chain: Arc<Mutex<(Value, Vec<zoka_pq_pool::scan::ScanBlock2>)>>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).map(|n| n == 1).unwrap_or(false) {
                    head.push(byte[0]);
                }
                let line = String::from_utf8_lossy(&head).lines().next().unwrap_or_default().to_string();
                let path = line.split_whitespace().nth(1).unwrap_or_default().to_string();
                let (status, blocks) = chain.lock().unwrap().clone();
                let (kind, body) = if path == "/status" {
                    ("application/json", serde_json::to_vec(&status).unwrap())
                } else if let Some(query) = path.strip_prefix("/scan2?from=") {
                    let mut query = query.split('&');
                    let from: u32 = query.next().unwrap().parse().unwrap();
                    let count: u32 = query.next().and_then(|c| c.strip_prefix("count=")?.parse().ok()).unwrap();
                    let tip = status["height"].as_u64().unwrap() as u32;
                    let page = zoka_pq_pool::scan::ScanPage2 {
                        network: 3,
                        tip,
                        from,
                        blocks: blocks
                            .into_iter()
                            .filter(|b| b.height >= from && b.height <= tip && b.height < from + count)
                            .collect(),
                    };
                    ("application/octet-stream", page.encode().unwrap())
                } else {
                    ("application/json", b"{\"error\":\"not here\"}".to_vec())
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        api
    }

    /// Blocks for [`hand_node`] with real header hashes, each naming its
    /// parent: `len` blocks, the first `fork` of branch 0 and the rest of
    /// `branch`, with a deposit of 40 to `exchange` in block `deposit`.
    fn hand_chain(
        exchange: &zoka_pq_pool::wallet::Account,
        len: u32,
        fork: u32,
        branch: u8,
        deposit: Option<u32>,
    ) -> Vec<zoka_pq_pool::scan::ScanBlock2> {
        use zoka_pq_pool::{
            crypto::{Digest, WORDS},
            scan::{ScanBlock2, ScanOutput, ScanTransaction2},
            wallet::{encrypt_note, MEMO_BYTES},
        };
        let output = |value: u64, rho: u32| {
            let (note, envelope) =
                encrypt_note(&exchange.address(), value, &[0; MEMO_BYTES], None, Digest([rho; WORDS])).unwrap();
            ScanOutput { commitment: note.commitment(3).unwrap(), envelope }
        };
        let mut blocks: Vec<ScanBlock2> = Vec::new();
        for height in 1..=len {
            let on = if height <= fork { 0 } else { branch };
            let mut transactions = vec![ScanTransaction2 {
                txid: [height as u8; 32], nullifiers: Vec::new(), fee: 0, outputs: Vec::new(),
            }];
            if deposit == Some(height) {
                transactions.push(ScanTransaction2 {
                    txid: [0xd0; 32], nullifiers: vec![Digest([height; WORDS])], fee: 1,
                    outputs: vec![output(40 * ATOMS, 7 + height)],
                });
            }
            let prev_hash = blocks.last().map_or_else(|| "0".repeat(64), |b| b.hash.clone());
            let merkle_root = format!("{height:064x}");
            let state_root = format!("{on:02x}{height:062x}");
            let timestamp = 1_000 + u64::from(height) * 120;
            let nonce = u64::from(on);
            let hash = block_hash(&prev_hash, &merkle_root, &state_root, timestamp, nonce, u64::from(height));
            blocks.push(ScanBlock2 { height, hash, prev_hash, merkle_root, state_root, nonce, timestamp, transactions });
        }
        blocks
    }

    /// The node's `/status` over `blocks`, with its checkpoint at `checkpoint`.
    fn hand_status(blocks: &[zoka_pq_pool::scan::ScanBlock2], checkpoint: u32) -> Value {
        json!({
            "chain_id": Profile::REGTEST.chain_id, "height": blocks.len(), "in_step": true,
            "network_height": blocks.len(),
            "checkpoint": {"height": checkpoint, "block_hash": blocks[checkpoint as usize - 1].hash},
        })
    }

    /// Bug bounty ZQ-06(f) (26/12/2026, "orphaned deposit marked final"):
    /// the watch-only server kept what it had read at or below the
    /// checkpoint height the node reported, and called it final, without
    /// checking it had read that branch. A deposit read on branch A, then a
    /// reorganisation it did not see (its node busy for a few syncs) and a
    /// checkpoint above the deposit on branch B: the deposit, which branch B
    /// does not have, stayed and turned final. Now every block read names
    /// the last one as its parent, and a checkpoint counts only if its hash
    /// is the block read at its height.
    #[test]
    fn the_watcher_never_finalises_a_deposit_of_an_abandoned_branch() {
        let exchange = zoka_pq_pool::wallet::Account::from_seed(&[95; 32], 3, 0).unwrap();
        let key = exchange.incoming_view_key().unwrap().encode();
        let branch_a = hand_chain(&exchange, 5, 5, 0, Some(4));
        let branch_b = hand_chain(&exchange, 7, 3, 1, None);
        assert_eq!(branch_a[2].hash, branch_b[2].hash, "the branches share blocks 1 to 3");
        for checkpoint_after in [5u32, 2] {
            let chain = Arc::new(Mutex::new((hand_status(&branch_a, 2), branch_a.clone())));
            let api = hand_node(chain.clone());
            let mut watcher = Watcher::open(Profile::REGTEST, &key, api).unwrap();
            assert!(watcher.lag.is_none(), "{:?}", watcher.lag);
            let before = watcher.deposits();
            assert_eq!(before.len(), 1);
            assert_eq!(before[0].0["finalized"], false);
            // Branch B, and a checkpoint at `checkpoint_after` on it.
            *chain.lock().unwrap() = (hand_status(&branch_b, checkpoint_after), branch_b.clone());
            watcher.sync();
            assert!(watcher.lag.is_none(), "{:?}", watcher.lag);
            assert!(watcher.deposits().is_empty(), "checkpoint {checkpoint_after}: the deposit is gone");
            assert_eq!((watcher.height(), watcher.checkpoint), (7, checkpoint_after));
        }

        // Deeper than the blocks read again at each sync: the deposit at 10,
        // the branch change at 5, the node's checkpoint far above both.
        let long_a = hand_chain(&exchange, 160, 160, 0, Some(10));
        let long_b = hand_chain(&exchange, 170, 5, 2, None);
        let chain = Arc::new(Mutex::new((hand_status(&long_a, 2), long_a.clone())));
        let mut watcher = Watcher::open(Profile::REGTEST, &key, hand_node(chain.clone())).unwrap();
        assert_eq!(watcher.deposits().len(), 1);
        *chain.lock().unwrap() = (hand_status(&long_b, 165), long_b.clone());
        watcher.sync();
        assert!(watcher.lag.is_none(), "{:?}", watcher.lag);
        assert!(watcher.deposits().is_empty());
        assert_eq!((watcher.height(), watcher.checkpoint), (170, 165));
    }

    /// The other half of ZQ-06(f): a checkpoint whose hash is not the block
    /// read at its height finalises nothing, and the server says it lags; one
    /// that matches finalises what is at or below it.
    #[test]
    fn the_watcher_finalises_only_under_a_checkpoint_it_read() {
        let exchange = zoka_pq_pool::wallet::Account::from_seed(&[97; 32], 3, 0).unwrap();
        let key = exchange.incoming_view_key().unwrap().encode();
        let blocks = hand_chain(&exchange, 6, 6, 0, Some(4));
        let mut other = hand_status(&blocks, 5);
        other["checkpoint"]["block_hash"] = json!("ab".repeat(32));
        let chain = Arc::new(Mutex::new((other, blocks.clone())));
        let mut watcher = Watcher::open(Profile::REGTEST, &key, hand_node(chain.clone())).unwrap();
        let deposits = watcher.deposits();
        assert_eq!(deposits.len(), 1);
        assert_eq!(deposits[0].0["finalized"], false);
        assert_eq!(watcher.checkpoint, 0);
        assert!(watcher.lag.as_deref().is_some_and(|lag| lag.contains("checkpoint")), "{:?}", watcher.lag);
        assert!(watcher.ready().is_err());
        // The node's checkpoint is the block read there: final.
        *chain.lock().unwrap() = (hand_status(&blocks, 5), blocks.clone());
        watcher.sync();
        assert!(watcher.lag.is_none(), "{:?}", watcher.lag);
        assert_eq!(watcher.checkpoint, 5);
        assert_eq!(watcher.deposits()[0].0["finalized"], true);
        // A block whose hash is not its header's stops the sync.
        let mut forged = blocks.clone();
        forged.push(hand_chain(&exchange, 7, 7, 0, None).pop().unwrap());
        forged[6].nonce += 1;
        *chain.lock().unwrap() = (hand_status(&forged, 5), forged);
        watcher.sync();
        assert!(watcher.lag.as_deref().is_some_and(|lag| lag.contains("hash")), "{:?}", watcher.lag);
        assert_eq!(watcher.height(), 6);
    }

    /// AUDIT (decimal comma, CLI and RPC): what `--amount` (CLI, ZSilent
    /// through it) and `amount_atoms` (RPC) make of what a person types.
    #[test]
    fn audit_amount_parsers_of_the_cli_and_the_rpc() {
        let cli = |text: &str| crate::economics::parse_zka_amount(text).map_err(|_| ());
        let rpc = |value: Value| u64_param(&json!({ "amount_atoms": value }), "amount_atoms").map_err(|_| ());
        let cases = ["1,5", "0,5", "1,000", "1.000,5", "1.5", "1 000", "+5", "1e3", "-1", "0.0000001", "18446744073709551616"];
        let shown: Vec<String> = cases.iter().map(|c| format!("{c:?} -> {:?}", cli(c))).collect();
        let rpc_shown: Vec<String> = [json!("1,5"), json!("15"), json!(1.5), json!("+5"), json!(-1)]
            .into_iter()
            .map(|v| format!("{v} -> {:?}", rpc(v.clone())))
            .collect();
        eprintln!("AUDIT amounts CLI: {shown:?}");
        eprintln!("AUDIT amounts RPC amount_atoms: {rpc_shown:?}");
        for refused in ["1,5", "0,5", "1,000", "1.000,5", "1 000", "1e3", "-1", "0.0000001"] {
            assert!(cli(refused).is_err(), "{refused}");
        }
        assert_eq!(cli("1.5"), Ok(1_500_000));
        assert!(rpc(json!("1,5")).is_err() && rpc(json!(1.5)).is_err());
    }

}
