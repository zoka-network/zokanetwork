//! Bounded loopback API for a STARK v2 chain (see `stark::Profile`).
//!
//! API, peer synchronization and mining share `NodeState`. Every state mutation
//! takes `work` asynchronously, moves its permit into `spawn_blocking`, then
//! takes `gate` before touching storage or the mempool. Client cancellation
//! therefore cannot leave an unaccounted cryptographic worker running.
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Extension, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};

use super::stark::{
    self,
    Profile,
    protocol::{
        ledger::{maturity, subsidy, LedgerState, ATOMS, MAX_SUPPLY, PREMINE},
        scan::{
            ScanBlock, ScanBlock2, ScanPage, ScanPage2, ScanTransaction2,
            MAX_SCAN_BLOCKS,
        },
        transaction::{Transaction, MAX_TRANSACTION_BYTES},
        wallet::{Address, ShortAddress},
    },
};
use super::difficulty;
use super::stark_directory::{self, AddressRecord, Directory, DirectoryError};
use super::stark_peers::{PeerBook, Peers};
use crate::{
    checkpoint_authority::{self, Acceptance, AuthorityKeys, SignedCheckpoint},
    mining::pow,
    state::chain::{apply_block, ChainError},
    storage::RocksDbStorage,
    types::{Block, BlockHeader},
};

pub const DB_MARKER: &str = "quantic:stark:chain-id";
// Hex-encoded transaction bytes plus bounded header/nullifier JSON overhead.
pub const MAX_BLOCK_REQUEST_BYTES: usize =
    2 * stark::protocol::ledger::MAX_BLOCK_BYTES + 1024 * 1024;
pub const MAX_CRYPTO_WORKERS: usize = 2;
// Reads must remain available while uploads/scan pages use the crypto budget.
// Keep both queues bounded, before extracting any large request body. More
// crypto workers would mostly wait on `gate` and retain more bodies in memory.
const LOCAL_READ_WORKERS: usize = 4;
const LOCAL_QUEUE_LIMIT: usize = 64;
const LOCAL_QUEUE_WAIT: Duration = Duration::from_secs(20);
/// A hybrid signature is about 7 KB of JSON (the ML-DSA half is 6,618 hex),
/// and a cosigned checkpoint carries up to `MAX_COSIGNERS` (8) of them.
pub const MAX_CHECKPOINT_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Summaries per `/blocks/recent` request.
pub const MAX_RECENT_BLOCKS: usize = 25;
/// The public API's own workers: summaries decode blocks, nothing proves.
const PUBLIC_WORKERS: usize = 2;
/// Requests a second across every public client, and the burst above it.
const PUBLIC_RATE: f64 = 20.0;
const PUBLIC_BURST: f64 = 40.0;
/// How long a public request waits for a worker, and runs at most.
const PUBLIC_QUEUE: Duration = Duration::from_secs(5);
const PUBLIC_TIMEOUT: Duration = Duration::from_secs(20);
/// A scan page is some 3 KB per output (~300 KB for 100 blocks), all of it
/// sent from the node's own uplink. Since 5.3.1 a page comes from the node's
/// cache, not from its blocks, so the uplink is what the buckets share: every
/// client together 12 pages a second (~4 MB/s at most), one client 6. At 1 a
/// second for everyone, the web wallet's first read of 237 pages took ~4
/// minutes (14/12), and two wallets reading at once waited for each other.
const PAGE_RATE: f64 = 12.0;
const PAGE_BURST: f64 = 36.0;
const CLIENT_PAGE_RATE: f64 = 6.0;
const CLIENT_PAGE_BURST: f64 = 24.0;
/// A transaction lookup reads up to `TX_LOOKUP_BLOCKS` blocks whole: a
/// slower bucket of its own, whose burst still answers ten at once.
const LOOKUP_RATE: f64 = 1.0;
const LOOKUP_BURST: f64 = 10.0;
/// The public writes (`POST /transactions`, `POST /address`, what a web
/// wallet sends) take turns on permits of their own: an upload in progress
/// never holds a reader's.
const PUBLIC_WRITERS: usize = 2;
/// A payment is about 2 MB (one input, two outputs, block 4079 of the
/// testnet): a slow uplink takes a while to send one.
const PUBLIC_WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// Payments relayed for every public client, and for each. One costs a
/// public writer the check of its STARK, outside the node's gate since the
/// bug bounty of 26/12/2026 (#18/F5).
const SEND_RATE: f64 = 1.0 / 3.0;
const SEND_BURST: f64 = 6.0;
const CLIENT_SEND_RATE: f64 = 1.0 / 20.0;
const CLIENT_SEND_BURST: f64 = 3.0;
/// Address records: a wallet publishes its own once. A new one costs an
/// Argon2id check and some 2 KB of the directory.
const RECORD_RATE: f64 = 1.0 / 5.0;
const RECORD_BURST: f64 = 6.0;
const CLIENT_RECORD_RATE: f64 = 1.0 / 60.0;
const CLIENT_RECORD_BURST: f64 = 2.0;
/// Clients whose write buckets are kept at once. Past it, those whose
/// buckets are full again are forgotten first.
const MAX_CLIENTS: usize = 10_000;
/// One day of blocks at the ideal pace: what a chart asks for at most.
const MAX_STATS_BLOCKS: u64 = 720;
const HISTORY_KEY: &str = "quantic:stark:network-history";
/// A sample of the network every five minutes, for one day.
pub const HISTORY_EVERY: Duration = Duration::from_secs(300);
const HISTORY_SAMPLES: usize = 288;

#[derive(Clone)]
pub struct NodeState {
    /// The chain named by the database marker.
    pub profile: Profile,
    pub storage: Arc<RocksDbStorage>,
    pub mempool: Arc<Mutex<stark::Mempool>>,
    pub gate: Arc<Mutex<()>>,
    pub work: Arc<Semaphore>,
    /// Peer table and session counts; its lock is independent of `gate`.
    pub peers: Arc<Peers>,
    /// Keys that sign this chain's checkpoints: the compiled ones, or the
    /// environment's on a local test network. None: only work decides.
    /// Checkpoints are verified and signed with [`Self::checkpoint_keys`],
    /// which adds the block 1 a mainnet rehearsal signs.
    pub authority: Option<AuthorityKeys>,
    /// Short-address lookups and relay; its locks are independent of `gate`.
    pub directory: Arc<Directory>,
    /// The treasury wallets this node reads for the explorer and the
    /// circulating supply (`serve --treasury`). None: the premine is left
    /// out whole.
    pub treasury: Option<Arc<super::stark_treasury::TreasuryCell>>,
    /// The pool this node runs (`serve --pool`): `/pool/*` answers for it.
    /// None: those routes say 404.
    pub pool: Option<Arc<super::stark_pool::Pool>>,
    /// Bumped when a payment enters the mempool: wakes the outbound sessions.
    arrivals: Arc<watch::Sender<u64>>,
}

impl NodeState {
    /// Callers initialize or adopt the dedicated v2 database explicitly. This
    /// constructor cannot silently repurpose a public or unmarked database.
    pub fn new(storage: Arc<RocksDbStorage>) -> Result<Self, String> {
        let profile = storage
            .get_raw(DB_MARKER)
            .map_err(|e| e.to_string())?
            .and_then(|marker| String::from_utf8(marker).ok())
            .and_then(|marker| Profile::for_chain(&marker))
            .ok_or("STARK API requires a database marked with a STARK v2 chain id")?;
        let parent = current_tip(profile, &storage).map_err(|e| e.message)?;
        // The payments a previous run left waiting, those the tip still takes.
        let (mempool, _) = {
            let ledger = stark::branch(&storage, profile, &parent)?;
            stark::Mempool::restore(storage.clone(), &ledger)?
        };
        let peers = Peers::new(PeerBook::load(&storage, profile));
        // Records from 5.1.x get a time once, so a full directory can make room.
        stark_directory::prepare(&storage).map_err(|e| e.to_string())?;
        Ok(Self {
            profile,
            storage,
            mempool: Arc::new(Mutex::new(mempool)),
            gate: Arc::new(Mutex::new(())),
            work: Arc::new(Semaphore::new(MAX_CRYPTO_WORKERS)),
            peers,
            authority: checkpoint_authority::authority_keys_for_chain(profile.chain_id),
            directory: Arc::new(Directory::default()),
            treasury: None,
            pool: None,
            arrivals: Arc::new(watch::Sender::new(0)),
        })
    }

    /// Put a payment in the mempool, judged against the canonical tip, and
    /// wake the outbound sessions: they relay it now, not at their next cycle
    /// (load test 13/12: a payment waited up to 5 s on each hop).
    ///
    /// Caller holds a permit that bounds this work (a crypto permit, or a
    /// public writer's), and neither `gate` nor the mempool's lock: they are
    /// taken here for the cheap checks only, before the proof and again
    /// after it. Until 5.5.1 the proof was verified with both held,
    /// ~130 ms, as long for a forged proof of the right shape, which costs
    /// nothing to make: every such payment a peer sent froze the node's sync,
    /// mining and API for that long (bug bounty #18/F5, 26/12/2026). Two
    /// payments of the same note verified at once cannot both get in: the
    /// checks after the proof run under the mempool's lock, and the second
    /// finds the first there.
    pub fn admit(&self, tx: Transaction) -> Result<(), String> {
        let next_height = {
            let _gate = self.gate.lock().map_err(|_| "node gate poisoned")?;
            let ledger = stark::branch(&self.storage, self.profile, &self.tip()?)?;
            self.mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .precheck(&ledger, &tx)?;
            ledger.height().checked_add(1).ok_or("STARK height overflow")?
        };
        let proved = stark::ProvedTransfer::verify(tx, self.profile.network, next_height)?;
        {
            let _gate = self.gate.lock().map_err(|_| "node gate poisoned")?;
            let ledger = stark::branch(&self.storage, self.profile, &self.tip()?)?;
            self.mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .insert_proved(&ledger, proved)?;
        }
        self.arrivals.send_modify(|n| *n = n.wrapping_add(1));
        Ok(())
    }

    /// Changes whenever a payment enters the mempool.
    pub fn arrivals(&self) -> watch::Receiver<u64> {
        self.arrivals.subscribe()
    }

    /// Verify a checkpoint against this chain's authority and keep it if it is
    /// the newest. `state::chain` then enforces it, and a node that already
    /// holds the signed branch goes there now ([`Self::follow_checkpoint`]).
    /// Hold `gate`.
    pub fn accept_checkpoint(&self, checkpoint: &SignedCheckpoint) -> Result<Acceptance, String> {
        let keys = self
            .checkpoint_keys()?
            .ok_or_else(|| format!("{} has no checkpoint authority", self.profile.chain_id))?;
        let acceptance = checkpoint_authority::accept_signed_checkpoint(
            &self.storage,
            self.profile.chain_id,
            checkpoint,
            &keys,
        )
        .map_err(|e| e.to_string())?;
        if acceptance == Acceptance::Accepted {
            self.follow_checkpoint();
        }
        Ok(acceptance)
    }

    /// After a checkpoint is accepted: when it contradicts the tip and the
    /// signed block is stored here, its branch becomes canonical at once
    /// (`state::chain::follow_accepted_checkpoint`, bug bounty #17), and the
    /// mempool keeps what the new tip takes. If that fails the node stays
    /// where it was and the signed branch's next block moves it, as before.
    /// Hold `gate`.
    fn follow_checkpoint(&self) {
        let previous = self.tip().map(|t| t.hash).unwrap_or_default();
        match crate::state::chain::follow_accepted_checkpoint(&self.storage, self.profile.chain_id) {
            Ok(Some(head)) => {
                println!(
                    "{}",
                    serde_json::json!({"checkpoint_followed":head.height,"hash":head.hash})
                );
                let revalidated = self.tip().and_then(|tip| {
                    let ledger = stark::branch(&self.storage, self.profile, &tip)?;
                    self.mempool
                        .lock()
                        .map_err(|_| "mempool poisoned".to_string())?
                        .revalidate(&ledger);
                    Ok(super::stark_node::collect_orphaned_transfers(self, &previous, &tip))
                });
                match revalidated {
                    Ok(orphaned) => {
                        let shared = self.clone();
                        if !orphaned.is_empty() {
                            std::thread::spawn(move || super::stark_node::resurrect_transfers(&shared, orphaned));
                        }
                    }
                    Err(reason) => eprintln!("STARK mempool after following a checkpoint: {reason}"),
                }
            }
            Ok(None) => {}
            Err(reason) => eprintln!("STARK checkpoint not followed yet: {reason}"),
        }
    }

    /// [`Self::authority`] as checkpoints are signed and verified with it. The
    /// mainnet's checkpoints sign its block 1
    /// (`checkpoint_authority::signs_genesis`): the one fixed in the binary,
    /// or, in a rehearsal before it is, this node's own block 1, so a
    /// rehearsal's checkpoints hold nowhere else and nobody else's hold here.
    /// Without a block 1 yet the keys come back without one, and they then
    /// verify and sign nothing of that chain. Hold `gate`.
    pub fn checkpoint_keys(&self) -> Result<Option<AuthorityKeys>, String> {
        let Some(keys) = &self.authority else {
            return Ok(None);
        };
        if keys.genesis.is_some() || !checkpoint_authority::signs_genesis(self.profile.chain_id) {
            return Ok(Some(keys.clone()));
        }
        let own = self
            .storage
            .get_canonical_block_hash_at_height(1)
            .map_err(|e| e.to_string())?;
        Ok(Some(
            own.and_then(|genesis| keys.clone().on_genesis(&genesis))
                .unwrap_or_else(|| keys.clone()),
        ))
    }

    /// Whether this node at `height` is in step with the network: some session
    /// and no outbound peer more than a couple of blocks ahead
    /// ([`Peers::ready_to_mine`]). What a miner needs before it gets work, and
    /// an exchange's wallet before it trusts its balance. Regtest, the local
    /// tests' chain, runs alone on purpose.
    pub fn in_step(&self, height: u64) -> Result<(), String> {
        if self.profile == Profile::REGTEST {
            return Ok(());
        }
        self.peers.ready_to_mine(height)
    }

    /// The latest accepted checkpoint. Hold `gate`.
    pub fn latest_checkpoint(&self) -> Result<Option<SignedCheckpoint>, String> {
        checkpoint_authority::latest_signed_checkpoint(&self.storage).map_err(|e| e.to_string())
    }

    /// Partial signatures of a k-of-n authority this node holds, highest
    /// first: verified when kept, and pushed to peers until they add up.
    /// Hold `gate`.
    pub fn partial_checkpoints(&self) -> Result<Vec<SignedCheckpoint>, String> {
        checkpoint_authority::partial_checkpoints(&self.storage).map_err(|e| e.to_string())
    }

    /// A digest of [`Self::partial_checkpoints`], None while there are none:
    /// a peer asks for them only when it changes. Hold `gate`.
    pub fn partials_digest(&self) -> Result<Option<String>, String> {
        checkpoint_authority::partials_digest(&self.storage).map_err(|e| e.to_string())
    }

    /// Whether the canonical chain holds `checkpoint` (false while it is
    /// above the tip or on another branch). Hold `gate`.
    pub fn follows(&self, checkpoint: &SignedCheckpoint) -> Result<bool, String> {
        Ok(self
            .storage
            .get_canonical_block_hash_at_height(checkpoint.height)
            .map_err(|e| e.to_string())?
            .is_some_and(|hash| hash == checkpoint.block_hash))
    }

    /// The canonical tip's header (the genesis parent's on an empty chain).
    /// Hold `gate`.
    pub fn tip(&self) -> Result<BlockHeader, String> {
        current_tip(self.profile, &self.storage).map_err(|e| e.message)
    }
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}
impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
    fn internal(error: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
    }
    fn invalid(error: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            axum::Json(serde_json::json!({"error":self.message})),
        )
            .into_response()
    }
}
type ApiResult<T> = Result<T, ApiError>;

#[derive(Clone)]
struct WorkPermit(Arc<Mutex<Option<OwnedSemaphorePermit>>>);

fn loopback_host(host: &str) -> bool {
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Restrict browser requests to the local origin. No CORS permission is added.
/// Raw CLI clients may omit Origin; a supplied Host must still be loopback.
fn local_origin(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    if headers.contains_key(header::HOST) && !host.is_some_and(loopback_host) {
        return false;
    }
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
    {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let Some(host) = host else { return false };
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        let Ok(uri) = origin.parse::<axum::http::Uri>() else {
            return false;
        };
        return uri.scheme_str() == Some("http")
            && uri
                .authority()
                .is_some_and(|a| a.as_str().eq_ignore_ascii_case(host));
    }
    true
}

#[derive(Clone)]
struct LocalGate {
    work: Arc<Semaphore>,
    readers: Arc<Semaphore>,
    queued_work: Arc<Semaphore>,
    queued_reads: Arc<Semaphore>,
    wait: Duration,
}

impl LocalGate {
    fn new(state: &NodeState) -> Self {
        Self {
            work: state.work.clone(),
            readers: Arc::new(Semaphore::new(LOCAL_READ_WORKERS)),
            queued_work: Arc::new(Semaphore::new(LOCAL_QUEUE_LIMIT)),
            queued_reads: Arc::new(Semaphore::new(LOCAL_QUEUE_LIMIT)),
            wait: LOCAL_QUEUE_WAIT,
        }
    }

    async fn acquire(&self, light: bool) -> Result<OwnedSemaphorePermit, ()> {
        let (workers, queue) = if light {
            (&self.readers, &self.queued_reads)
        } else {
            (&self.work, &self.queued_work)
        };
        let _queued = queue.clone().try_acquire_owned().map_err(|_| ())?;
        tokio::time::timeout(self.wait, workers.clone().acquire_owned())
            .await
            .map_err(|_| ())?
            .map_err(|_| ())
    }
}

fn light_local_request(request: &Request) -> bool {
    use axum::http::Method;
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return false;
    }
    let path = request.uri().path();
    matches!(path, "/status" | "/peers" | "/checkpoint" | "/supply"
        | "/supply/total" | "/supply/circulating" | "/supply/max"
        | "/mining" | "/network/history" | "/pool/stats" | "/pool/blocks" | "/pool/history")
        || path.starts_with("/pool/miner/")
    // Transaction lookups may decode 720 blocks; address resolution may wait
    // on peers. They queue with the heavy requests, never with health reads.
}

fn local_busy() -> Response {
    let mut response = ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "the node is busy; retry the same request later",
    ).into_response();
    response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn admit(State(gate): State<LocalGate>, mut request: Request, next: Next) -> Response {
    if !local_origin(request.headers()) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "the STARK API accepts local-origin requests only",
        )
        .into_response();
    }
    let limit = match request.uri().path() {
        "/transactions" => MAX_TRANSACTION_BYTES,
        "/blocks" => MAX_BLOCK_REQUEST_BYTES,
        "/checkpoint" => MAX_CHECKPOINT_BYTES,
        "/address" => stark_directory::MAX_RECORD_BYTES,
        _ => 0,
    };
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|size| size > limit as u64)
    {
        return ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body exceeds the endpoint limit",
        )
        .into_response();
    }
    let Ok(permit) = gate.acquire(light_local_request(&request)).await else {
        return local_busy();
    };
    // Admission happens before Bytes/JSON extraction, so concurrent large
    // uploads cannot allocate an unlimited number of full request bodies.
    request
        .extensions_mut()
        .insert(WorkPermit(Arc::new(Mutex::new(Some(permit)))));
    let mut response = match tokio::time::timeout(REQUEST_TIMEOUT, next.run(request)).await {
        Ok(response) => response,
        Err(_) => {
            ApiError::new(StatusCode::REQUEST_TIMEOUT, "request deadline exceeded").into_response()
        }
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "no-store".parse().expect("static header"),
    );
    response
}

async fn blocking<T: Send + 'static>(
    permit: WorkPermit,
    job: impl FnOnce() -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let owned = permit
        .0
        .lock()
        .map_err(|_| ApiError::internal("worker permit lock poisoned"))?
        .take()
        .ok_or_else(|| ApiError::internal("worker permit already consumed"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = owned;
        job()
    })
    .await
    .map_err(ApiError::internal)?
}

fn json_response<T: Serialize>(status: StatusCode, value: &T) -> ApiResult<Response> {
    let bytes = serde_json::to_vec(value).map_err(ApiError::internal)?;
    Ok((status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

/// The canonical tip's header (the genesis parent's on an empty chain): what
/// the status, the difficulty, a template and a payment's admission read of
/// it. Its body, up to ~12 MB, stays on disk.
fn current_tip(profile: Profile, storage: &RocksDbStorage) -> ApiResult<BlockHeader> {
    if storage.get_chain_height().map_err(ApiError::internal)? == 0 {
        return Ok(profile.genesis_parent().header);
    }
    let hash = storage.get_last_block_hash().map_err(ApiError::internal)?;
    storage
        .get_block_header(&hash)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("canonical tip is missing"))
}

fn content_type(headers: &HeaderMap, expected: &str) -> ApiResult<()> {
    let actual = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim);
    if actual.is_some_and(|v| v.eq_ignore_ascii_case(expected)) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            format!("expected Content-Type: {expected}"),
        ))
    }
}

pub fn router(state: NodeState) -> Router {
    let gate = LocalGate::new(&state);
    router_with_local_gate(state, gate)
}

fn router_with_local_gate(state: NodeState, gate: LocalGate) -> Router {
    Router::new()
        .route("/status", get(status))
        .route("/blocks/:height", get(block_at))
        .route("/blocks/:height/summary", get(block_summary))
        .route("/blocks/hash/:hash/summary", get(block_summary_by_hash))
        .route("/blocks/recent", get(recent_blocks))
        .route("/blocks/stats", get(block_stats))
        .route("/scan", get(scan_page))
        .route("/scan2", get(scan_page2))
        .route("/supply", get(supply))
        .route("/supply/total", get(supply_total))
        .route("/supply/circulating", get(supply_circulating))
        .route("/supply/max", get(supply_max))
        .route("/treasury", get(treasury))
        .route("/mining", get(mining_summary))
        .route("/network/history", get(network_history))
        .route(
            "/transactions",
            post(submit_transaction).layer(DefaultBodyLimit::max(MAX_TRANSACTION_BYTES)),
        )
        .route("/transactions/:txid", get(transaction_status))
        .route("/mining/template", get(mining_template))
        .route(
            "/blocks",
            post(submit_block).layer(DefaultBodyLimit::max(MAX_BLOCK_REQUEST_BYTES)),
        )
        .route(
            "/checkpoint",
            get(latest_checkpoint)
                .post(submit_checkpoint)
                .layer(DefaultBodyLimit::max(MAX_CHECKPOINT_BYTES)),
        )
        .route(
            "/address",
            post(publish_address).layer(DefaultBodyLimit::max(stark_directory::MAX_RECORD_BYTES)),
        )
        .route("/address/:short", get(address_of))
        .route("/peers", get(peer_list))
        .route("/pool/stats", get(pool_stats))
        .route("/pool/blocks", get(pool_blocks))
        .route("/pool/history", get(pool_history))
        .route("/pool/miner/:address", get(pool_miner))
        .layer(middleware::from_fn_with_state(gate, admit))
        .with_state(state)
}

pub async fn serve(state: NodeState, bind: SocketAddr) -> Result<(), String> {
    if !bind.ip().is_loopback() {
        return Err("the STARK API bind address must be loopback".into());
    }
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| e.to_string())?;
    axum::serve(listener, router(state))
        .await
        .map_err(|e| e.to_string())
}

/// What the public API admits: every client arrives through the tunnel from
/// loopback, so the read rate is global, and the requests take turns on
/// permits of their own (never the wallet's crypto workers). Writes also
/// have a bucket per client (see [`client_of`]) and permits apart.
#[derive(Clone)]
pub struct PublicGate {
    permits: Arc<Semaphore>,
    writes: Arc<Semaphore>,
    bucket: Bucket,
    pages: Bucket,
    lookups: Bucket,
    sends: Bucket,
    records: Bucket,
    client_pages: Clients,
    client_sends: Clients,
    client_records: Clients,
}

/// `level` tokens at `at`, refilled at `rate` a second up to `burst`.
fn refill(level: (f64, std::time::Instant), rate: f64, burst: f64, now: std::time::Instant) -> f64 {
    (level.0 + now.saturating_duration_since(level.1).as_secs_f64() * rate).min(burst)
}

/// Tokens that refill at `rate` a second, up to `burst`.
#[derive(Clone)]
struct Bucket {
    rate: f64,
    burst: f64,
    level: Arc<Mutex<(f64, std::time::Instant)>>,
}

impl Bucket {
    fn new(rate: f64, burst: f64) -> Self {
        Self {
            rate,
            burst,
            level: Arc::new(Mutex::new((burst, std::time::Instant::now()))),
        }
    }

    fn take(&self) -> bool {
        let Ok(mut level) = self.level.lock() else {
            return false;
        };
        let now = std::time::Instant::now();
        *level = (refill(*level, self.rate, self.burst, now), now);
        if level.0 < 1.0 {
            return false;
        }
        level.0 -= 1.0;
        true
    }
}

/// A [`Bucket`] per client, for at most [`MAX_CLIENTS`] of them.
#[derive(Clone)]
struct Clients {
    rate: f64,
    burst: f64,
    levels: Arc<Mutex<std::collections::HashMap<[u8; 16], (f64, std::time::Instant)>>>,
}

impl Clients {
    fn new(rate: f64, burst: f64) -> Self {
        Self {
            rate,
            burst,
            levels: Arc::new(Mutex::new(std::collections::HashMap::new())),
        }
    }

    fn take(&self, client: [u8; 16]) -> bool {
        let Ok(mut levels) = self.levels.lock() else {
            return false;
        };
        let now = std::time::Instant::now();
        let (rate, burst) = (self.rate, self.burst);
        if levels.len() >= MAX_CLIENTS && !levels.contains_key(&client) {
            // A full bucket is what a new client gets anyway.
            levels.retain(|_, level| refill(*level, rate, burst, now) < burst);
            if levels.len() >= MAX_CLIENTS {
                return false;
            }
        }
        let level = levels.entry(client).or_insert((burst, now));
        *level = (refill(*level, rate, burst, now), now);
        if level.0 < 1.0 {
            return false;
        }
        level.0 -= 1.0;
        true
    }
}

/// Who sent a public request, for the per-client buckets: the address that
/// Cloudflare's edge saw (`CF-Connecting-IP`, which the edge sets itself; the
/// public API listens on loopback only, behind the tunnel), an IPv6 one by its
/// /64. Requests without it share one key.
fn client_of(headers: &HeaderMap) -> [u8; 16] {
    let ip = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<std::net::IpAddr>().ok());
    match ip {
        Some(std::net::IpAddr::V4(v4)) => v4.to_ipv6_mapped().octets(),
        Some(std::net::IpAddr::V6(v6)) => {
            let mut key = v6.octets();
            if v6.to_ipv4_mapped().is_none() {
                key[8..].fill(0);
            }
            key
        }
        None => [0xff; 16],
    }
}

/// The public writes and their largest bodies.
fn public_write(path: &str) -> Option<usize> {
    match path {
        "/transactions" => Some(MAX_TRANSACTION_BYTES),
        "/address" => Some(stark_directory::MAX_RECORD_BYTES),
        _ => None,
    }
}

impl PublicGate {
    pub fn new() -> Self {
        Self {
            permits: Arc::new(Semaphore::new(PUBLIC_WORKERS)),
            writes: Arc::new(Semaphore::new(PUBLIC_WRITERS)),
            bucket: Bucket::new(PUBLIC_RATE, PUBLIC_BURST),
            pages: Bucket::new(PAGE_RATE, PAGE_BURST),
            lookups: Bucket::new(LOOKUP_RATE, LOOKUP_BURST),
            sends: Bucket::new(SEND_RATE, SEND_BURST),
            records: Bucket::new(RECORD_RATE, RECORD_BURST),
            client_pages: Clients::new(CLIENT_PAGE_RATE, CLIENT_PAGE_BURST),
            client_sends: Clients::new(CLIENT_SEND_RATE, CLIENT_SEND_BURST),
            client_records: Clients::new(CLIENT_RECORD_RATE, CLIENT_RECORD_BURST),
        }
    }

    /// One token for a read of `path` by `client`: from the shared bucket
    /// and, for a scan page, from the client's and then every client's page
    /// bucket; for a transaction lookup, from the lookups' own.
    fn take(&self, path: &str, client: [u8; 16]) -> bool {
        if !self.bucket.take() {
            return false;
        }
        if matches!(path, "/scan" | "/scan2") {
            return self.client_pages.take(client) && self.pages.take();
        }
        !path.starts_with("/transactions/") || self.lookups.take()
    }

    /// One token for a write to `path` by `client`: from the shared bucket,
    /// the client's own and then every client's. Refused: the seconds to
    /// wait for the bucket that ran dry.
    fn take_write(&self, path: &str, client: [u8; 16]) -> Result<(), u64> {
        let (own, all) = match path {
            "/transactions" => (&self.client_sends, &self.sends),
            "/address" => (&self.client_records, &self.records),
            _ => return Err(60),
        };
        if !self.bucket.take() {
            return Err(1);
        }
        if !own.take(client) {
            return Err((1.0 / own.rate).round() as u64);
        }
        if !all.take() {
            return Err((1.0 / all.rate).round() as u64);
        }
        Ok(())
    }
}

impl Default for PublicGate {
    fn default() -> Self {
        Self::new()
    }
}

fn with_cors(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, HEAD, POST, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Retry-After"),
    );
    response
}

fn too_many(retry_after: u64) -> Response {
    let mut response = with_cors(
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many requests; retry in {retry_after} s"),
        )
        .into_response(),
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
    response
}

async fn admit_public(State(gate): State<PublicGate>, mut request: Request, next: Next) -> Response {
    let method = request.method().clone();
    if method == axum::http::Method::OPTIONS {
        // The preflight of a write: its Content-Type is not a simple one.
        let mut response = with_cors(StatusCode::NO_CONTENT.into_response());
        let headers = response.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Content-Type"),
        );
        headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
        return response;
    }
    let write = method == axum::http::Method::POST;
    let mut limit = 0;
    if write {
        let Some(allowed) = public_write(request.uri().path()) else {
            return with_cors(
                ApiError::new(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "the public API takes payments and address records only",
                )
                .into_response(),
            );
        };
        limit = allowed;
        if request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .is_some_and(|size| size > limit as u64)
        {
            return with_cors(
                ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "request body exceeds the endpoint limit")
                    .into_response(),
            );
        }
        if let Err(wait) = gate.take_write(request.uri().path(), client_of(request.headers())) {
            return too_many(wait);
        }
    } else if method != axum::http::Method::GET && method != axum::http::Method::HEAD {
        return with_cors(
            ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "the public API reads, and relays payments")
                .into_response(),
        );
    } else if !gate.take(request.uri().path(), client_of(request.headers())) {
        return too_many(1);
    }
    if write {
        // Bug bounty (29/12/2026): the body is read before the permit is
        // taken, as the peer protocol does since ZQ-07. Two uploads that
        // trickled held both writers for a minute each, and no web wallet
        // could pay. What is read at once is bounded by the buckets above.
        let (parts, body) = request.into_parts();
        let read = tokio::time::timeout(PUBLIC_WRITE_TIMEOUT, axum::body::to_bytes(body, limit)).await;
        request = match read {
            Ok(Ok(bytes)) => Request::from_parts(parts, axum::body::Body::from(bytes)),
            Ok(Err(_)) => {
                return with_cors(
                    ApiError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "request body cut short, or over the endpoint limit",
                    )
                    .into_response(),
                )
            }
            Err(_) => {
                return with_cors(
                    ApiError::new(StatusCode::REQUEST_TIMEOUT, "request body deadline exceeded").into_response(),
                )
            }
        };
    }
    let (permits, deadline) = if write {
        (gate.writes.clone(), PUBLIC_WRITE_TIMEOUT)
    } else {
        (gate.permits.clone(), PUBLIC_TIMEOUT)
    };
    let permit = match tokio::time::timeout(PUBLIC_QUEUE, permits.acquire_owned()).await {
        Ok(Ok(permit)) => permit,
        _ => {
            return with_cors(
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "the explorer API is busy; retry later")
                    .into_response(),
            )
        }
    };
    request
        .extensions_mut()
        .insert(WorkPermit(Arc::new(Mutex::new(Some(permit)))));
    let mut response = match tokio::time::timeout(deadline, next.run(request)).await {
        Ok(response) => response,
        Err(_) => ApiError::new(StatusCode::REQUEST_TIMEOUT, "request deadline exceeded").into_response(),
    };
    if write {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    } else if !response.headers().contains_key(header::CACHE_CONTROL) {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=5"));
    }
    with_cors(response)
}

/// The explorer's API (`--public-api`), for a public front such as the tunnel
/// behind api.zokascan.cc: any origin, its own permits and rates. It reads the
/// chain, and takes what a web wallet sends: a proven payment, relayed like
/// one from a peer, and its address record, with the stamp already found.
/// Nothing here mines, signs, computes a stamp or asks the peers.
pub fn public_router(state: NodeState) -> Router {
    public_router_with(state, PublicGate::new())
}

fn public_router_with(state: NodeState, gate: PublicGate) -> Router {
    Router::new()
        .route("/", get(public_index))
        .route("/status", get(public_status))
        .route("/blocks/recent", get(recent_blocks))
        .route("/blocks/stats", get(block_stats))
        .route("/blocks/:height/summary", get(block_summary))
        .route("/blocks/hash/:hash/summary", get(block_summary_by_hash))
        .route("/scan", get(scan_page))
        .route("/scan2", get(scan_page2))
        .route("/supply", get(supply))
        .route("/supply/total", get(supply_total))
        .route("/supply/circulating", get(supply_circulating))
        .route("/supply/max", get(supply_max))
        .route("/treasury", get(treasury))
        .route("/mining", get(mining_summary))
        .route("/network/history", get(network_history))
        .route("/address/:short", get(public_address_of))
        .route("/pool/stats", get(pool_stats))
        .route("/pool/blocks", get(pool_blocks))
        .route("/pool/history", get(pool_history))
        .route("/pool/miner/:address", get(pool_miner))
        .route("/checkpoint", get(latest_checkpoint))
        .route("/transactions/:txid", get(transaction_status))
        .route(
            "/transactions",
            post(submit_transaction).layer(DefaultBodyLimit::max(MAX_TRANSACTION_BYTES)),
        )
        .route(
            "/address",
            post(publish_record).layer(DefaultBodyLimit::max(stark_directory::MAX_RECORD_BYTES)),
        )
        .layer(middleware::from_fn_with_state(gate, admit_public))
        .with_state(state)
}

/// The network as the public explorer shows it: the chain and its work, the
/// latest checkpoint and how many peers this node has, without this node's own
/// services (its Stratum, its authority keys, its wallets).
async fn public_status(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
        let tip = current_tip(state.profile, &state.storage)?;
        let branch = stark::branch(&state.storage, state.profile, &tip).map_err(ApiError::internal)?;
        let ledger = branch.state();
        let count = state.mempool.lock().map_err(|_| ApiError::internal("mempool poisoned"))?.len();
        let next = child_target(&state, &tip)?;
        let checkpoint = state
            .latest_checkpoint()
            .map_err(ApiError::internal)?
            .map(|cp| serde_json::json!({"height":cp.height,"block_hash":cp.block_hash}));
        let peers = state.peers.status(u64::from(ledger.height));
        let addresses = stark_directory::count(&state.storage).map_err(directory_error)?;
        json_response(StatusCode::OK, &serde_json::json!({
            "chain_id":state.profile.chain_id,"ticker":state.profile.ticker(),
            "node_version":env!("CARGO_PKG_VERSION"),"pool_version":2,
            "height":ledger.height,"hash":tip.hash,"tip_timestamp":tip.timestamp,
            "issued_atoms":ledger.issued,"notes":ledger.notes,"mempool_transactions":count,
            "pow_algorithm":state.profile.pow_algorithm(),
            "target_block_secs":difficulty::IDEAL_BLOCK_SECS,
            "next_difficulty_bits":difficulty::bits_of_target(&next),
            "hashrate_estimate_hps":difficulty::network_hashrate_for_target(&next),
            "checkpoint":checkpoint,
            "peers":{"outbound":peers["outbound"],"inbound":peers["inbound"]},
            "directory":{"addresses":addresses},
        }))
    })
    .await
}

/// A short address from this node's directory only: a public request never
/// makes the node ask its peers.
async fn public_address_of(
    state: State<NodeState>,
    short: Path<String>,
    permit: Extension<WorkPermit>,
) -> ApiResult<Response> {
    address_of(
        state,
        short,
        Query(AddressQuery {
            local: Some("1".into()),
        }),
        permit,
    )
    .await
}

/// Who this node is in session with right now, Zoka's seeds labelled. Local
/// API only: the public one does not name the nodes that connect to it.
async fn peer_list(State(state): State<NodeState>) -> ApiResult<Response> {
    let labels = super::stark_peers::seed_labels(state.profile);
    json_response(StatusCode::OK, &state.peers.list(&labels))
}

async fn status(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
        let tip = current_tip(state.profile, &state.storage)?;
        let branch = stark::branch(&state.storage, state.profile, &tip).map_err(ApiError::internal)?;
        let ledger = branch.state();
        let count = state.mempool.lock().map_err(|_| ApiError::internal("mempool poisoned"))?.len();
        let checkpoint = match state.latest_checkpoint().map_err(ApiError::internal)? {
            Some(cp) => serde_json::json!({"height":cp.height,"block_hash":cp.block_hash,
                "followed":state.follows(&cp).map_err(ApiError::internal)?}),
            None => serde_json::Value::Null,
        };
        let addresses = stark_directory::count(&state.storage).map_err(directory_error)?;
        let published = stark_directory::local(&state.storage, state.profile.network)
            .map_err(directory_error)?
            .len();
        let height = u64::from(ledger.height);
        // How far the network is, as its peers tell: an exchange's wallet
        // trusts its balance only while its node is in step.
        let peers = state.peers.status(height);
        let network_height = peers["best_height"].as_u64().unwrap_or(0).max(height);
        json_response(StatusCode::OK, &serde_json::json!({
            "chain_id":state.profile.chain_id,"ticker":state.profile.ticker(),"pool_version":2,
            "height":ledger.height,"hash":tip.hash,
            "network_height":network_height,"in_step":state.in_step(height).is_ok(),
            "tip_timestamp":tip.timestamp,
            "issued_atoms":ledger.issued,"notes":ledger.notes,"mempool_transactions":count,
            "pow_algorithm":state.profile.pow_algorithm(),"xmrig_compatible":state.profile.xmrig_compatible(),
            "max_transaction_bytes":MAX_TRANSACTION_BYTES,"max_block_request_bytes":MAX_BLOCK_REQUEST_BYTES,
            "stratum":super::stratum::status(),"peers":peers,
            "checkpoint":checkpoint,"checkpoint_authority":state.authority.is_some(),
            "directory":{"addresses":addresses,"published_here":published},
        }))
    }).await
}

async fn block_at(
    State(state): State<NodeState>,
    Path(height): Path<u64>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let _gate = state
            .gate
            .lock()
            .map_err(|_| ApiError::internal("node gate poisoned"))?;
        let block = state
            .storage
            .get_canonical_block_by_height(height)
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown block height"))?;
        json_response(StatusCode::OK, &block)
    })
    .await
}

/// A canonical block without its transaction bodies, which carry the proofs:
/// what an explorer lists. The coinbase's outputs are public, so is its total.
async fn block_summary(
    State(state): State<NodeState>,
    Path(height): Path<u64>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let block = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            state
                .storage
                .get_canonical_block_by_height(height)
                .map_err(ApiError::internal)?
                .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown block height"))?
        };
        summary_response(&state, &block)
    })
    .await
}

/// Canonical blocks searched back from the tip for a confirmed txid the
/// transaction index does not have (or on a node without one). A day of
/// blocks at 120 s.
pub const TX_LOOKUP_BLOCKS: usize = 720;

/// The canonical block that holds `id` and its height: the one the
/// transaction index names, once read and checked, or one of the last
/// `recent` canonical blocks above what the index covers. None if neither
/// has it.
fn locate(state: &NodeState, id: &[u8; 32], recent: usize) -> ApiResult<Option<(u64, Block)>> {
    // Read before the entry: the index may advance meanwhile, and then the
    // blocks it just covered are searched too.
    let covered = super::stark_txindex::covered_height(&state.storage).map_err(ApiError::internal)?;
    let holds = |block: &Block| -> ApiResult<bool> {
        Ok(stark::decode(block).map_err(ApiError::internal)?.iter().any(|tx| tx.txid() == *id))
    };
    if let Some(height) = super::stark_txindex::height_of(&state.storage, id).map_err(ApiError::internal)? {
        let block = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            state
                .storage
                .get_canonical_block_by_height(u64::from(height))
                .map_err(ApiError::internal)?
        };
        // An entry a reorganization left behind names a block without it.
        if let Some(block) = block.filter(|block| holds(block).unwrap_or(false)) {
            return Ok(Some((u64::from(height), block)));
        }
    }
    let tip = {
        let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
        state.storage.get_chain_height().map_err(ApiError::internal)?
    };
    // Block by block, without holding the gate for the whole search: a
    // reorganization meanwhile can only make this answer stale. Not the
    // blocks the index covers (bug bounty, 29/12/2026): an unknown id cost
    // reading and decoding the last 720 whole blocks.
    let first = covered.map_or(super::GENESIS_HEIGHT, |height| u64::from(height) + 1);
    for height in (first..=tip).rev().take(recent) {
        let block = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            state
                .storage
                .get_canonical_block_by_height(height)
                .map_err(ApiError::internal)?
        };
        if let Some(block) = block {
            if holds(&block)? {
                return Ok(Some((height, block)));
            }
        }
    }
    Ok(None)
}

/// Where a payment is: in this node's mempool, in the block the transaction
/// index names (`serve --tx-index`) or in one of the last
/// [`TX_LOOKUP_BLOCKS`] canonical blocks. Nothing about who paid whom. Before
/// it, a wallet that had just sent could not find its own payment anywhere
/// (3/11/2026: "not found" for a payment that was waiting in the mempool).
async fn transaction_status(
    State(state): State<NodeState>,
    Path(txid): Path<String>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let txid = txid.trim().to_ascii_lowercase();
    let id: [u8; 32] = hex::decode(&txid)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| {
            ApiError::new(StatusCode::BAD_REQUEST, "a transaction id is 64 hex characters")
        })?;
    blocking(permit, move || {
        let tip = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            if state
                .mempool
                .lock()
                .map_err(|_| ApiError::internal("mempool poisoned"))?
                .contains(&id)
            {
                return json_response(
                    StatusCode::OK,
                    &serde_json::json!({"txid":txid,"status":"pending"}),
                );
            }
            state.storage.get_chain_height().map_err(ApiError::internal)?
        };
        if let Some((height, block)) = locate(&state, &id, TX_LOOKUP_BLOCKS)? {
            return json_response(
                StatusCode::OK,
                &serde_json::json!({
                    "txid":txid,"status":"confirmed","height":height,
                    "block_hash":block.header.hash,
                    "confirmations":tip.max(height) - height + 1,
                }),
            );
        }
        let indexed = super::stark_txindex::indexed_height(&state.storage).map_err(ApiError::internal)?;
        Err(ApiError::new(
            StatusCode::NOT_FOUND,
            match indexed {
                Some(height) => format!(
                    "not in this node's mempool, its transaction index (to block {height}) nor its last {TX_LOOKUP_BLOCKS} blocks"
                ),
                None => format!("not in this node's mempool nor in its last {TX_LOOKUP_BLOCKS} blocks"),
            },
        ))
    })
    .await
}

/// A stored block by its hash, canonical or on a side branch.
async fn block_summary_by_hash(
    State(state): State<NodeState>,
    Path(hash): Path<String>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let hash = hash.trim().to_ascii_lowercase();
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "a block hash is 64 hex characters"));
    }
    blocking(permit, move || {
        let block = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            state
                .storage
                .get_block(&hash)
                .map_err(ApiError::internal)?
                .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown block hash"))?
        };
        summary_response(&state, &block)
    })
    .await
}

#[derive(Deserialize)]
struct RecentQuery {
    count: Option<usize>,
}

/// The summaries of the latest canonical blocks, newest first: an explorer's
/// front page in one request.
async fn recent_blocks(
    State(state): State<NodeState>,
    Query(query): Query<RecentQuery>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let count = query.count.unwrap_or(10).clamp(1, MAX_RECENT_BLOCKS);
    blocking(permit, move || {
        let (tip, blocks) = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            let tip = state.storage.get_chain_height().map_err(ApiError::internal)?;
            let mut blocks = Vec::with_capacity(count);
            for height in (super::GENESIS_HEIGHT..=tip).rev().take(count) {
                if let Some(block) = state
                    .storage
                    .get_canonical_block_by_height(height)
                    .map_err(ApiError::internal)?
                {
                    blocks.push(block);
                }
            }
            (tip, blocks)
        };
        let summaries = blocks
            .iter()
            .map(|block| summary_of(&state, block))
            .collect::<ApiResult<Vec<_>>>()?;
        let mut response = json_response(
            StatusCode::OK,
            &serde_json::json!({"height":tip,"blocks":summaries}),
        )?;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=5"));
        Ok(response)
    })
    .await
}

/// What an explorer shows of a stored block: its header, the work it had to
/// meet and, for every transaction, its id, shape and size, without the
/// proofs. The coinbase's outputs are public, so is its total.
fn summary_of(state: &NodeState, block: &Block) -> ApiResult<serde_json::Value> {
    let transactions = stark::decode(block).map_err(ApiError::internal)?;
    let coinbase = transactions
        .first()
        .filter(|tx| tx.statement.nullifiers.is_empty());
    let reward = coinbase
        .map(|tx| tx.openings.iter().fold(0u64, |sum, o| sum.saturating_add(o.value)))
        .unwrap_or(0);
    let size: usize = block.quantic_transactions.iter().map(Vec::len).sum();
    let nullifiers: usize = transactions.iter().map(|tx| tx.statement.nullifiers.len()).sum();
    let fees = transactions
        .iter()
        .fold(0u64, |sum, tx| sum.saturating_add(tx.statement.fee));
    let entries: Vec<_> = transactions
        .iter()
        .zip(&block.quantic_transactions)
        .enumerate()
        .map(|(index, (tx, bytes))| {
            let kind = if index == 0 && coinbase.is_some() {
                "coinbase"
            } else {
                "transfer"
            };
            serde_json::json!({"txid":hex::encode(tx.txid()),"kind":kind,
                "inputs":tx.statement.nullifiers.len(),"outputs":tx.statement.commitments.len(),
                "fee_atoms":tx.statement.fee,"size_bytes":bytes.len(),"proof_bytes":tx.proof.proof.len()})
        })
        .collect();
    let height = block.header.block_height;
    let canonical = state
        .storage
        .get_canonical_block_hash_at_height(height)
        .map_err(ApiError::internal)?
        .is_some_and(|hash| hash == block.header.hash);
    let tip = state.storage.get_chain_height().map_err(ApiError::internal)?;
    let target = target_of(state, block)?;
    Ok(serde_json::json!({
        "hash":block.header.hash,"height":height,"timestamp":block.header.timestamp,
        "state_root":block.header.state_root,"previous_hash":block.header.prev_hash,"nonce":block.header.nonce,
        "size_bytes":size,"reward_atoms":reward,
        "reward_zka_display":crate::economics::format_zka_amount(reward),
        "transactions_count":transactions.len(),
        "private_tx_count":transactions.len() - usize::from(coinbase.is_some()),
        "private_nullifier_count":nullifiers,"private_coinbase":coinbase.is_some(),
        "canonical":canonical,
        "confirmations":if canonical { tip.saturating_sub(height) + 1 } else { 0 },
        "difficulty_bits":difficulty::bits_of_target(&target),
        "target_compact":difficulty::to_compact(&target),
        "hashrate_estimate_hps":difficulty::network_hashrate_for_target(&target),
        "fees_atoms":fees,"transactions":entries,
    }))
}

/// A summary that a public front can cache: briefly while the block may still
/// be replaced, longer once it sits under a checkpoint this node actually
/// follows. Never `immutable`: the body carries a mutable `confirmations`
/// count (bug bounty, 25/12/2026 & 27/12/2026).
fn summary_response(state: &NodeState, block: &Block) -> ApiResult<Response> {
    let summary = summary_of(state, block)?;
    let settled = summary["canonical"] == true
        && match state.latest_checkpoint().map_err(ApiError::internal)? {
            Some(cp) if block.header.block_height <= cp.height => {
                state.follows(&cp).map_err(ApiError::internal)?
            }
            _ => false,
        };
    let mut response = json_response(StatusCode::OK, &summary)?;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if settled {
            "public, max-age=60"
        } else {
            "public, max-age=10"
        }),
    );
    Ok(response)
}

/// The target `block` had to meet: [`super::target_for_child`] of its parent,
/// reading the canonical ASERT anchor directly instead of walking back to it
/// (a public chain's anchor is buried under its checkpoints).
fn target_of(state: &NodeState, block: &Block) -> ApiResult<num_bigint::BigUint> {
    if block.header.block_height <= super::GENESIS_HEIGHT {
        return child_target(state, &state.profile.genesis_parent());
    }
    let parent = state
        .storage
        .get_block_header(&block.header.prev_hash)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the block's parent is missing"))?;
    child_target(state, &parent)
}

/// The target of the block after `parent`.
fn child_target(
    state: &NodeState,
    parent: &impl AsRef<BlockHeader>,
) -> ApiResult<num_bigint::BigUint> {
    let anchor = anchor_time(state)?;
    target_after(state, parent, anchor)
}

/// The time of the canonical block the ASERT is anchored on
/// ([`super::asert_anchor_height`]): block 1 on the testnet, block 2 on the
/// mainnet. `None` while the chain is below it.
fn anchor_time(state: &NodeState) -> ApiResult<Option<u64>> {
    let height = super::asert_anchor_height_for_chain(state.profile.chain_id)
        .ok_or_else(|| ApiError::internal("not a Quantic chain"))?;
    Ok(state
        .storage
        .get_canonical_block_header_by_height(height)
        .map_err(ApiError::internal)?
        .map(|header| header.timestamp))
}

/// [`child_target`] with the anchor's time already read.
fn target_after(
    state: &NodeState,
    parent: &impl AsRef<BlockHeader>,
    anchor: Option<u64>,
) -> ApiResult<num_bigint::BigUint> {
    let parent = parent.as_ref();
    let anchor_height = super::asert_anchor_height_for_chain(state.profile.chain_id)
        .ok_or_else(|| ApiError::internal("not a Quantic chain"))?;
    let anchor = if parent.block_height < anchor_height.max(super::GENESIS_HEIGHT) {
        0
    } else {
        anchor.ok_or_else(|| ApiError::internal("the ASERT anchor block is missing"))?
    };
    super::target_for_child_after(state.profile.chain_id, parent, anchor).map_err(ApiError::internal)
}

fn cached(mut response: Response, policy: &'static str) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    response
}

/// What the public API answers, so that a client finds its way without docs.
async fn public_index(State(state): State<NodeState>) -> ApiResult<Response> {
    let response = json_response(StatusCode::OK, &serde_json::json!({
        "chain_id":state.profile.chain_id,"ticker":state.profile.ticker(),
        "node_version":env!("CARGO_PKG_VERSION"),
        "endpoints":{
            "/status":"chain tip, supply, difficulty, peers",
            "/blocks/recent?count=N":"the latest N block summaries (N <= 25)",
            "/blocks/{height}/summary":"one canonical block and its transactions, without proofs",
            "/blocks/hash/{hash}/summary":"one stored block by hash",
            "/blocks/stats?count=N&before=H":"time, interval, difficulty and size of up to 720 blocks, for charts",
            "/scan?from=H&count=N":"up to 100 blocks of encrypted outputs (postcard), for view-key scanners",
            "/scan2?from=H&count=N":"the same with block parents and nullifiers (postcard), for light wallets that spend",
            "/supply":"issued and maximum supply (JSON)",
            "/supply/total":"issued supply in coins (ZKA; ZOKA on the mainnet), plain text",
            "/supply/circulating":"issued supply the published treasury wallets do not hold (without a treasury: without the premine), plain text",
            "/treasury":"the published treasury wallets: address, view key, balance and latest movements",
            "/mining":"for mining calculators: difficulty, hashrate over the last 180 blocks, block reward and block time",
            "/supply/max":"the most coins there will ever be, plain text",
            "/network/history":"this node's peers and the network's work, every 5 minutes for 24 hours",
            "/address/{short}":"the full address behind a short one, if this node knows it",
            "/checkpoint":"the latest checkpoint signed by the network's authority",
            "/transactions/{txid}":"whether a payment waits in this node's mempool or in which block it is",
            "POST /transactions":"relay a proven payment (postcard, application/octet-stream) to this node's mempool and its peers",
            "POST /address":"publish a full address and its work stamp ({\"address\",\"stamp\"}), so its short form resolves",
            "/pool/stats":"this node's pool without custody (serve --pool): hashrate, miners, fee, window, blocks, effort (404 without one)",
            "/pool/blocks?limit=N&before=H":"the pool's blocks, newest first: reward, fee, how many payments and their total, effort",
            "/pool/history?range=24h|7d":"the pool's chart: its hashrate, the network's and who was connected, every 5 minutes for 24 hours or every hour for 7 days",
            "/pool/miner/{address}":"one miner of the pool by its full or short address: hashrate and its chart, workers and their shares, window, credit and payments"
        }
    }))?;
    Ok(cached(response, "public, max-age=300"))
}

/// Blocks the mining summary measures the network over: six hours at 120 s.
pub const MINING_WINDOW: u64 = 180;

/// What mining calculators and pool lists read (WhatToMine, MiningPoolStats
/// and the like): the work the next block asks for, the hashrate the network
/// showed over the last [`MINING_WINDOW`] blocks, the block reward and the
/// block time. Headers only; nothing is decoded. The measure starts at block
/// 3: block 1 is mined before the opening and block 2 at it, so the time
/// between them says nothing about the network.
async fn mining_summary(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
        let tip = current_tip(state.profile, &state.storage)?;
        let height = tip.block_height;
        let anchor = anchor_time(&state)?;
        let next = target_after(&state, &tip, anchor)?;
        // Measured: the work the last blocks met over the time they took.
        let first = super::GENESIS_HEIGHT + 2;
        let start = height.saturating_sub(MINING_WINDOW - 1).max(first);
        let mut measured = None;
        if height >= first {
            // Headers only: 180 full blocks would be ~2 GB to read.
            let mut parent = state
                .storage
                .get_canonical_block_header_by_height(start - 1)
                .map_err(ApiError::internal)?
                .ok_or_else(|| ApiError::internal("a canonical block is missing"))?;
            let since = parent.timestamp;
            let mut work: u128 = 0;
            for at in start..=height {
                let header = state
                    .storage
                    .get_canonical_block_header_by_height(at)
                    .map_err(ApiError::internal)?
                    .ok_or_else(|| ApiError::internal("a canonical block is missing"))?;
                let target = target_after(&state, &parent, anchor)?;
                work = work.saturating_add(difficulty::work_for_target(&target));
                parent = header;
            }
            let span = tip.timestamp.saturating_sub(since).max(1);
            measured = Some((height - start + 1, work, span));
        }
        let reward = subsidy(u32::try_from(height + 1).unwrap_or(u32::MAX));
        let body = serde_json::json!({
            "chain_id":state.profile.chain_id,"ticker":state.profile.ticker(),"decimals":6,
            "algorithm":state.profile.xmrig_compatible().then_some("RandomX"),
            "xmrig_algo":state.profile.xmrig_compatible().then_some("rx/0"),
            "pow_algorithm":state.profile.pow_algorithm(),
            "height":height,"last_block_timestamp":tip.timestamp,
            "target_block_secs":difficulty::IDEAL_BLOCK_SECS,
            "difficulty":u64::try_from(difficulty::work_for_target(&next)).unwrap_or(u64::MAX),
            "difficulty_bits":difficulty::bits_of_target(&next),
            "network_hashrate_hps":measured
                .map(|(_, work, span)| u64::try_from(work / u128::from(span)).unwrap_or(u64::MAX)),
            "average_block_secs":measured
                .map(|(blocks, _, span)| (span as f64 / blocks as f64 * 10.0).round() / 10.0),
            "window_blocks":measured.map_or(0, |(blocks, _, _)| blocks),
            "block_reward_atoms":reward,"block_reward":zka(reward),
            "coinbase_maturity_blocks":maturity(state.profile.network),
        });
        Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=60"))
    })
    .await
}

/// The pool this node runs, or 404.
fn pool_of(state: &NodeState) -> ApiResult<Arc<super::stark_pool::Pool>> {
    state
        .pool
        .clone()
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "this node runs no pool"))
}

/// The canonical tip's height, under the gate.
fn tip_height(state: &NodeState) -> ApiResult<u64> {
    let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
    state.storage.get_chain_height().map_err(ApiError::internal)
}

/// `GET /pool/stats`: the pool against the network (the format is in
/// `docs/QUANTIC-POOL-DE-MINERIA.md`, 17/12/2026).
async fn pool_stats(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let pool = pool_of(&state)?;
    blocking(permit, move || {
        let (height, next) = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            let tip = current_tip(state.profile, &state.storage)?;
            (tip.block_height, child_target(&state, &tip)?)
        };
        let body = pool
            .stats(
                height,
                difficulty::work_for_target(&next),
                difficulty::network_hashrate_for_target(&next) as f64,
            )
            .map_err(ApiError::internal)?;
        Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=10"))
    })
    .await
}

#[derive(Deserialize)]
struct PoolBlocksQuery {
    limit: Option<usize>,
    before: Option<u64>,
}

/// `GET /pool/blocks?limit=50&before=H`: the pool's blocks, newest first,
/// with how many payments each made and their total, not to whom.
async fn pool_blocks(
    State(state): State<NodeState>,
    Query(query): Query<PoolBlocksQuery>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let pool = pool_of(&state)?;
    blocking(permit, move || {
        let tip = tip_height(&state)?;
        let limit = query.limit.unwrap_or(super::stark_pool::DEFAULT_BLOCKS_PAGE);
        let body = pool.blocks(tip, limit, query.before).map_err(ApiError::internal)?;
        Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=10"))
    })
    .await
}

#[derive(Deserialize)]
struct PoolHistoryQuery {
    range: Option<String>,
}

/// `GET /pool/history?range=24h|7d`: the pool's chart, oldest first (24h
/// without `range`; any other value, 400). From memory: no storage read.
async fn pool_history(
    State(state): State<NodeState>,
    Query(query): Query<PoolHistoryQuery>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let pool = pool_of(&state)?;
    let range = super::stark_pool::HistoryRange::parse(query.range.as_deref())
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error))?;
    blocking(permit, move || {
        let body = pool.history_json(range).map_err(ApiError::internal)?;
        Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=60"))
    })
    .await
}

/// One point of the pool's chart (`serve --pool` takes one at every multiple
/// of [`super::stark_pool::HISTORY_STEP_SECS`]): the work the next block
/// needs, read under the gate, and the pool's figures. Returns whether it was
/// taken (one per step; none without a pool).
pub fn record_pool_sample(state: &NodeState) -> Result<bool, String> {
    let Some(pool) = state.pool.clone() else {
        return Ok(false);
    };
    let next = {
        let _gate = state.gate.lock().map_err(|_| "node gate poisoned")?;
        let tip = current_tip(state.profile, &state.storage).map_err(|e| e.message)?;
        child_target(state, &tip).map_err(|e| e.message)?
    };
    pool.sample(
        difficulty::work_for_target(&next),
        difficulty::network_hashrate_for_target(&next) as f64,
    )
}

/// `GET /pool/miner/ADDRESS`, full or short: one miner's work, credit and
/// payments. 404 for an address that never mined here.
async fn pool_miner(
    State(state): State<NodeState>,
    Path(address): Path<String>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let pool = pool_of(&state)?;
    let key = pool
        .key_of(&address)
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error))?;
    blocking(permit, move || {
        let tip = tip_height(&state)?;
        match pool.miner(&key, tip).map_err(ApiError::internal)? {
            Some(body) => Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=10")),
            None => Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "this pool has no miner with that address",
            )),
        }
    })
    .await
}

#[derive(Deserialize)]
struct StatsQuery {
    count: Option<u64>,
    before: Option<u64>,
}

/// Per-block figures for charts, oldest first: time, interval since the
/// parent, the difficulty the block met (and the hashrate it implies),
/// transactions and size. Nothing is decoded: headers and lengths only.
async fn block_stats(
    State(state): State<NodeState>,
    Query(query): Query<StatsQuery>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let count = query.count.unwrap_or(180).clamp(1, MAX_STATS_BLOCKS);
    blocking(permit, move || {
        // A chain that moves under the reading shows as a block whose parent
        // is not the one before it: the reading starts over, twice at most.
        for _ in 0..3 {
            if let Some(body) = read_block_stats(&state, count, query.before)? {
                return Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=30"));
            }
        }
        Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "the chain changed while it was being read; retry",
        ))
    })
    .await
}

/// What [`block_stats`] answers, or None when the canonical chain changed
/// between two of its blocks. The gate is taken only to find which block is
/// canonical at each height, a point read; the block itself, ~13 MB when
/// full, is read outside it: a body is stored under its hash and never
/// changes. Until 5.5.1 one request of 30 bytes for 720 full blocks held the
/// gate ~14 s, every peer, miner and local request of the node waiting (bug
/// bounty, 26/12/2026). It also stops once [`PUBLIC_TIMEOUT`] has passed, when
/// the client is gone.
fn read_block_stats(
    state: &NodeState,
    count: u64,
    before: Option<u64>,
) -> ApiResult<Option<serde_json::Value>> {
    let started = std::time::Instant::now();
    let gate = || state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"));
    let (tip, start, end, anchor, mut parent) = {
        let _gate = gate()?;
        let tip = state.storage.get_chain_height().map_err(ApiError::internal)?;
        let end = before.map_or(tip, |before| before.saturating_sub(1)).min(tip);
        if end < super::GENESIS_HEIGHT {
            return Ok(Some(serde_json::json!({"height":tip,"blocks":[]})));
        }
        let start = end.saturating_sub(count - 1).max(super::GENESIS_HEIGHT);
        let anchor = anchor_time(state)?;
        let parent = if start == super::GENESIS_HEIGHT {
            state.profile.genesis_parent().header
        } else {
            state
                .storage
                .get_canonical_block_header_by_height(start - 1)
                .map_err(ApiError::internal)?
                .ok_or_else(|| ApiError::internal("a canonical block is missing"))?
        };
        (tip, start, end, anchor, parent)
    };
    let mut entries = Vec::with_capacity((end - start + 1) as usize);
    for height in start..=end {
        if started.elapsed() > PUBLIC_TIMEOUT {
            return Err(ApiError::new(
                StatusCode::REQUEST_TIMEOUT,
                "request deadline exceeded",
            ));
        }
        let hash = {
            let _gate = gate()?;
            state
                .storage
                .get_canonical_block_hash_at_height(height)
                .map_err(ApiError::internal)?
        };
        let block = match hash {
            Some(hash) => state.storage.get_block(&hash).map_err(ApiError::internal)?,
            None => None,
        };
        let Some(block) = block.filter(|block| block.header.prev_hash == parent.hash) else {
            return Ok(None);
        };
        let target = target_after(state, &parent, anchor)?;
        let interval = (height > super::GENESIS_HEIGHT)
            .then(|| block.header.timestamp.saturating_sub(parent.timestamp));
        entries.push(serde_json::json!({
            "height":height,"timestamp":block.header.timestamp,"interval_secs":interval,
            "difficulty_bits":difficulty::bits_of_target(&target),
            "hashrate_estimate_hps":difficulty::network_hashrate_for_target(&target),
            "transactions":block.quantic_transactions.len(),
            "size_bytes":block.quantic_transactions.iter().map(Vec::len).sum::<usize>(),
        }));
        parent = block.header;
    }
    Ok(Some(serde_json::json!({"height":tip,"blocks":entries})))
}

#[derive(Deserialize)]
struct ScanQuery {
    from: Option<u32>,
    count: Option<u32>,
}

/// Where the node keeps what a scan page carries of each block: its
/// [`ScanBlock2`], postcard, under the block's hash. A page read from the
/// blocks themselves reads them whole, payments' proofs included (16 of them
/// are about 24 MB of JSON), for the few kB it carries: a wallet's first
/// read of the testnet's 23,000 blocks cost the node 28 s, every time
/// (docs/PRUEBA-CARGA-2026-12-13.md, 3.4). A block with a given hash always
/// gives the same entry, so a reorganisation leaves nothing to undo.
const SCAN_CACHE_PREFIX: &str = "scan2-cache-v1:";

/// What a scan page carries of `block`.
fn scan_block_of(block: &Block) -> Result<ScanBlock2, String> {
    Ok(ScanBlock2 {
        height: u32::try_from(block.header.block_height).map_err(|e| e.to_string())?,
        hash: block.header.hash.clone(),
        prev_hash: block.header.prev_hash.clone(),
        merkle_root: block.header.merkle_root.clone(),
        state_root: block.header.state_root.clone(),
        nonce: block.header.nonce,
        timestamp: block.header.timestamp,
        transactions: stark::decode(block)?
            .iter()
            .map(ScanTransaction2::of)
            .collect(),
    })
}

/// The [`ScanBlock2`] of the canonical block at `height`: kept from an
/// earlier page, or read from the block and kept. An entry that does not
/// decode or names another block is read again and replaced.
fn scan_entry(state: &NodeState, height: u64) -> ApiResult<ScanBlock2> {
    let missing = || ApiError::internal("a canonical block is missing");
    let hash = state
        .storage
        .get_canonical_block_hash_at_height(height)
        .map_err(ApiError::internal)?
        .ok_or_else(missing)?;
    let key = format!("{SCAN_CACHE_PREFIX}{hash}");
    if let Some(bytes) = state.storage.get_raw(&key).map_err(ApiError::internal)? {
        if let Ok(entry) = postcard::from_bytes::<ScanBlock2>(&bytes) {
            if entry.hash == hash && u64::from(entry.height) == height {
                return Ok(entry);
            }
        }
    }
    let block = state
        .storage
        .get_block(&hash)
        .map_err(ApiError::internal)?
        .ok_or_else(missing)?;
    let entry = scan_block_of(&block).map_err(ApiError::internal)?;
    // Only a cache: if it cannot be written, the next page reads the block.
    if let Ok(bytes) = postcard::to_allocvec(&entry) {
        let _ = state.storage.put_raw(&key, bytes);
    }
    Ok(entry)
}

/// What a scan page carries of up to [`MAX_SCAN_BLOCKS`] canonical blocks
/// from `from`, the tip, and whether they can never change: a full page
/// under the latest checkpoint.
fn scan_entries(
    state: &NodeState,
    query: &ScanQuery,
) -> ApiResult<(u32, u32, Vec<ScanBlock2>, bool)> {
    let from = query.from.unwrap_or(1).max(1);
    let count = query.count.unwrap_or(MAX_SCAN_BLOCKS).clamp(1, MAX_SCAN_BLOCKS);
    let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
    let tip = state.storage.get_chain_height().map_err(ApiError::internal)?;
    let last = (u64::from(from) + u64::from(count) - 1).min(tip);
    let blocks = (u64::from(from)..=last)
        .map(|height| scan_entry(state, height))
        .collect::<ApiResult<Vec<_>>>()?;
    let checkpoint = state.latest_checkpoint().map_err(ApiError::internal)?;
    let settled = blocks.len() == count as usize
        && match checkpoint {
            Some(cp) if u64::from(from) + u64::from(count) - 1 <= cp.height => {
                state.follows(&cp).map_err(ApiError::internal)?
            }
            _ => false,
        };
    Ok((u32::try_from(tip).map_err(ApiError::internal)?, from, blocks, settled))
}

fn scan_response(body: Vec<u8>, settled: bool) -> Response {
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    cached(
        response,
        if settled { "public, max-age=31536000, immutable" } else { "public, max-age=10" },
    )
}

/// Every output of up to [`MAX_SCAN_BLOCKS`] canonical blocks from `from`, as a
/// postcard [`ScanPage`]: what a view key opens where it is kept (in a
/// browser, say), so this node never learns whose wallet is being read. A
/// full page under the latest checkpoint never changes.
async fn scan_page(
    State(state): State<NodeState>,
    Query(query): Query<ScanQuery>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let (page, settled) =
            scan_page_of(&state, query.from, query.count).map_err(ApiError::internal)?;
        Ok(scan_response(page.encode().map_err(ApiError::internal)?, settled))
    })
    .await
}

/// The [`ScanPage`] from `from` (1 by default) of up to `count` blocks, and
/// whether it can never change. Takes the gate. Also what the treasury reads
/// (`stark_treasury`).
pub(crate) fn scan_page_of(
    state: &NodeState,
    from: Option<u32>,
    count: Option<u32>,
) -> Result<(ScanPage, bool), String> {
    let (tip, from, blocks, settled) =
        scan_entries(state, &ScanQuery { from, count }).map_err(|e| e.message)?;
    let page = ScanPage {
        network: state.profile.network,
        tip,
        from,
        blocks: blocks
            .into_iter()
            .map(|block| ScanBlock {
                height: block.height,
                hash: block.hash,
                timestamp: block.timestamp,
                transactions: block.transactions.iter().map(ScanTransaction2::view).collect(),
            })
            .collect(),
    };
    Ok((page, settled))
}

/// [`scan_page`] for a wallet that also spends: a postcard [`ScanPage2`],
/// with each block's parent and each transaction's nullifiers. A light
/// wallet (ZKAPriv) rebuilds the note tree from it and builds its payments
/// on the phone; the node still learns nothing about whose wallet reads.
async fn scan_page2(
    State(state): State<NodeState>,
    Query(query): Query<ScanQuery>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let (page, settled) =
            page2(&state, query.from, query.count).map_err(ApiError::internal)?;
        Ok(scan_response(page.encode().map_err(ApiError::internal)?, settled))
    })
    .await
}

/// The [`ScanPage2`] from `from` (1 by default) of up to `count` blocks, and
/// whether it can never change. Takes the gate. Also what a peer asks for
/// over P2P (`stark_net`), which is how a phone in Tor mode reads the chain
/// from an onion seed.
pub(crate) fn page2(
    state: &NodeState,
    from: Option<u32>,
    count: Option<u32>,
) -> Result<(ScanPage2, bool), String> {
    let (tip, from, blocks, settled) =
        scan_entries(state, &ScanQuery { from, count }).map_err(|e| e.message)?;
    let page = ScanPage2 {
        network: state.profile.network,
        tip,
        from,
        blocks,
    };
    Ok((page, settled))
}

fn zka(atoms: u64) -> String {
    format!("{}.{:06}", atoms / ATOMS, atoms % ATOMS)
}

fn issued(state: &NodeState) -> ApiResult<(u64, u64)> {
    let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
    let tip = current_tip(state.profile, &state.storage)?;
    let branch = stark::branch(&state.storage, state.profile, &tip).map_err(ApiError::internal)?;
    let ledger = branch.state();
    Ok((u64::from(ledger.height), ledger.issued))
}

/// What circulates: the issued supply without the premine, which listing
/// sites get apart, as a reserve (decided on 10/12). Before block 1 nothing
/// was issued, the premine included.
fn circulating(issued: u64) -> u64 {
    issued.saturating_sub(PREMINE)
}

/// What circulates, and at which height. With a treasury (D11 of the mainnet
/// sheet, 13/12): everything issued up to the height it has read that its
/// wallets do not hold, so what leaves them counts. Without one: [`circulating`]
/// at the tip. None while the treasury is still on its first read.
fn circulating_at(state: &NodeState, height: u64, issued: u64) -> ApiResult<Option<(u64, u64)>> {
    match &state.treasury {
        None => Ok(Some((height, circulating(issued)))),
        Some(cell) => {
            let seen = cell.seen().map_err(ApiError::internal)?;
            Ok(seen.caught_up.then_some((u64::from(seen.height), seen.circulating)))
        }
    }
}

fn still_reading() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "the treasury is still being read; retry in a minute",
    )
}

/// The published treasury wallets: label, address, view key, balance and
/// latest movements, as this node read them with their view keys.
async fn treasury(State(state): State<NodeState>) -> ApiResult<Response> {
    let cell = state
        .treasury
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "this node publishes no treasury"))?;
    let seen = cell.seen().map_err(ApiError::internal)?;
    Ok(cached(json_response(StatusCode::OK, &seen.report)?, "public, max-age=30"))
}

/// Issued and maximum supply. Block 1 issued the premine; every later block
/// issues its subsidy (fees go back to the miner, they issue nothing).
async fn supply(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let (height, issued) = issued(&state)?;
        let next = subsidy(u32::try_from(height + 1).unwrap_or(u32::MAX));
        let circulating = circulating_at(&state, height, issued)?;
        let body = serde_json::json!({
            "height":height,"issued_atoms":issued,"issued_zka":zka(issued),
            "circulating_atoms":circulating.map(|(_, atoms)| atoms),
            "circulating_zka":circulating.map(|(_, atoms)| zka(atoms)),
            "circulating_height":circulating.map(|(at, _)| at),
            "treasury":state.treasury.is_some(),
            "max_supply_atoms":MAX_SUPPLY,"max_supply_zka":zka(MAX_SUPPLY),
            "premine_atoms":PREMINE,"next_block_subsidy_atoms":next,
            "atoms_per_zka":ATOMS,
        });
        Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=30"))
    })
    .await
}

/// A figure in coins as plain text: what listing sites read.
fn plain_text(text: String) -> Response {
    let mut response = (StatusCode::OK, text).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    cached(response, "public, max-age=30")
}

/// The issued supply in ZKA, as plain text, for listing sites.
async fn supply_total(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let (_, issued) = issued(&state)?;
        Ok(plain_text(zka(issued)))
    })
    .await
}

/// The circulating supply in coins, as plain text, for listing sites.
async fn supply_circulating(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let (height, issued) = issued(&state)?;
        let (_, atoms) = circulating_at(&state, height, issued)?.ok_or_else(still_reading)?;
        Ok(plain_text(zka(atoms)))
    })
    .await
}

/// The most coins there will ever be, as plain text, for listing sites.
async fn supply_max() -> Response {
    plain_text(zka(MAX_SUPPLY))
}

/// One look at the network: this node's sessions and the work the next block
/// needs. Kept for [`HISTORY_SAMPLES`] samples in the database, so a restart
/// does not empty the chart. Hold `gate`.
pub fn record_network_sample(state: &NodeState) -> Result<(), String> {
    let tip = state.tip()?;
    let next = child_target(state, &tip).map_err(|e| e.message)?;
    let peers = state.peers.status(tip.block_height);
    let mempool = state.mempool.lock().map_err(|_| "mempool poisoned")?.len();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let mut samples = history(state)?;
    samples.push(serde_json::json!({
        "time":now,"height":tip.block_height,
        "outbound":peers["outbound"],"inbound":peers["inbound"],"known":peers["known"],
        "difficulty_bits":difficulty::bits_of_target(&next),
        "hashrate_estimate_hps":difficulty::network_hashrate_for_target(&next),
        "mempool_transactions":mempool,
    }));
    let excess = samples.len().saturating_sub(HISTORY_SAMPLES);
    samples.drain(..excess);
    let bytes = serde_json::to_vec(&samples).map_err(|e| e.to_string())?;
    state.storage.put_raw(HISTORY_KEY, bytes).map_err(|e| e.to_string())
}

fn history(state: &NodeState) -> Result<Vec<serde_json::Value>, String> {
    Ok(state
        .storage
        .get_raw(HISTORY_KEY)
        .map_err(|e| e.to_string())?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default())
}

/// The samples of [`record_network_sample`], oldest first. Empty on a node
/// that does not serve the public API (only that one samples).
async fn network_history(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let samples = history(&state).map_err(ApiError::internal)?;
        let body = serde_json::json!({"every_secs":HISTORY_EVERY.as_secs(),"samples":samples});
        Ok(cached(json_response(StatusCode::OK, &body)?, "public, max-age=60"))
    })
    .await
}

async fn submit_transaction(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    content_type(&headers, "application/octet-stream")?;
    blocking(permit, move || {
        let tx = Transaction::decode(&body).map_err(ApiError::invalid)?;
        let txid = tx.txid();
        let id = hex::encode(txid);
        let held = |state: &NodeState| -> ApiResult<bool> {
            Ok(state
                .mempool
                .lock()
                .map_err(|_| ApiError::internal("mempool poisoned"))?
                .contains(&txid))
        };
        // Retrying an upload after a lost response must acknowledge the same
        // payment, not turn it into a rejection that frees the wallet's notes.
        let known = || {
            json_response(StatusCode::OK,
                &serde_json::json!({"txid":id,"accepted":true,"already_known":true}))
        };
        if held(&state)? {
            return known();
        }
        // The proof is verified without the gate (`NodeState::admit`): the
        // same payment may have come in meanwhile, by a peer or a retry.
        if let Err(reason) = state.admit(tx) {
            return if held(&state)? { known() } else { Err(ApiError::invalid(reason)) };
        }
        json_response(
            StatusCode::ACCEPTED,
            &serde_json::json!({"txid":id,"accepted":true}),
        )
    })
    .await
}

#[derive(Deserialize)]
struct TemplateQuery {
    address: String,
}

#[derive(Serialize)]
struct TemplateResponse {
    chain_id: &'static str,
    pow_algorithm: &'static str,
    xmrig_compatible: bool,
    blob_hex: String,
    target_hex_le: String,
    seed_hex: String,
    nonce_offset: usize,
    nonce_bytes: usize,
    block: Block,
}

async fn mining_template(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
    Query(query): Query<TemplateQuery>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let profile = state.profile;
        let address = Address::decode(&query.address, profile.network).map_err(ApiError::invalid)?;
        let (parent, txs) = {
            let _gate = state
                .gate
                .lock()
                .map_err(|_| ApiError::internal("node gate poisoned"))?;
            let parent = current_tip(profile, &state.storage)?;
            let txs = state
                .mempool
                .lock()
                .map_err(|_| ApiError::internal("mempool poisoned"))?
                .select();
            (parent, txs)
        };
        // The parent state is immutable. A concurrent new tip may make this a
        // stale template, as with ordinary mining, without changing its rules.
        let block = stark::template(
            &state.storage,
            profile,
            &parent,
            &address,
            txs,
            super::now_secs(),
        )
        .map_err(ApiError::invalid)?;
        let compact = super::compact_target_for_child(&state.storage, profile.chain_id, &parent)
            .map_err(ApiError::internal)?;
        let mut target = super::difficulty::from_compact(compact).to_bytes_le();
        target.resize(32, 0);
        let header = &block.header;
        let blob = pow::build_quantic_pow_input(
            profile.chain_id,
            &header.prev_hash,
            &header.merkle_root,
            &header.state_root,
            header.block_height,
            header.timestamp,
            header.nonce,
        );
        let response = TemplateResponse {
            chain_id: profile.chain_id,
            pow_algorithm: profile.pow_algorithm(),
            xmrig_compatible: profile.xmrig_compatible(),
            blob_hex: hex::encode(blob),
            target_hex_le: hex::encode(target),
            seed_hex: hex::encode(pow::epoch_seed(profile.chain_id, header.block_height)),
            nonce_offset: pow::QUANTIC_POW_NONCE_OFFSET,
            nonce_bytes: 4,
            block,
        };
        json_response(StatusCode::OK, &response)
    })
    .await
}

async fn submit_block(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    content_type(&headers, "application/json")?;
    blocking(permit, move || {
        let block: Block = serde_json::from_slice(&body).map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
        let (status, known, canonical, tip, orphaned) = {
            let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
            let old_tip = current_tip(state.profile, &state.storage)?;
            let (status, known) = match apply_block(&state.storage, state.profile.chain_id, &block) {
                Ok(_) => (StatusCode::ACCEPTED, false),
                Err(ChainError::SideBranchNotHeavier { .. }) => (StatusCode::ACCEPTED, false),
                Err(ChainError::BlockAlreadyKnown(_)) => (StatusCode::OK, true),
                Err(ChainError::Storage(message)) => return Err(ApiError::internal(message)),
                Err(e) => return Err(ApiError::invalid(e)),
            };
            let tip = current_tip(state.profile, &state.storage)?;
            let mut orphaned = Vec::new();
            if tip.hash != old_tip.hash {
                let ledger = stark::branch(&state.storage, state.profile, &tip).map_err(ApiError::internal)?;
                state.mempool.lock().map_err(|_| ApiError::internal("mempool poisoned"))?.revalidate(&ledger);
                orphaned = super::stark_node::collect_orphaned_transfers(&state, &old_tip.hash, &tip);
            }
            let canonical = state.storage.get_canonical_block_by_height(block.header.block_height)
                .map_err(ApiError::internal)?.is_some_and(|b| b.header.hash == block.header.hash);
            (status, known, canonical, tip, orphaned)
        };
        super::stark_node::resurrect_transfers(&state, orphaned);
        json_response(status, &serde_json::json!({"accepted":true,"hash":block.header.hash,"height":block.header.block_height,
            "canonical":canonical,"already_known":known,"tip_hash":tip.hash,"tip_height":tip.block_height}))
    }).await
}

async fn latest_checkpoint(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    blocking(permit, move || {
        let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
        json_response(StatusCode::OK, &state.latest_checkpoint().map_err(ApiError::internal)?)
    })
    .await
}

/// Verified like one from a peer: this is how a checkpoint signed by hand
/// (`quantic-pq-node checkpoint-sign`) enters the network. With a k-of-n
/// authority each key holder posts their own signature; the node adds them up
/// (`"partial": true` until there are enough) and relays them.
async fn submit_checkpoint(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    content_type(&headers, "application/json")?;
    blocking(permit, move || {
        let checkpoint: SignedCheckpoint = serde_json::from_slice(&body)
            .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
        let _gate = state.gate.lock().map_err(|_| ApiError::internal("node gate poisoned"))?;
        let accepted = state.accept_checkpoint(&checkpoint).map_err(ApiError::invalid)?;
        json_response(StatusCode::OK, &serde_json::json!({
            "accepted":accepted != Acceptance::Partial,"partial":accepted == Acceptance::Partial,
            "already_known":accepted == Acceptance::AlreadyKnown,
            "height":checkpoint.height,"block_hash":checkpoint.block_hash,
            "followed":state.follows(&checkpoint).map_err(ApiError::internal)?,
        }))
    })
    .await
}

/// The v1 request (`POST /quantic/address`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishAddress {
    address: String,
    /// Without one the node finds it (seconds), or keeps the one it has.
    stamp: Option<u64>,
}

fn directory_error(error: DirectoryError) -> ApiError {
    match error {
        DirectoryError::Address | DirectoryError::ShortAddress | DirectoryError::Stamp => {
            ApiError::invalid(error)
        }
        DirectoryError::Full => ApiError::new(StatusCode::INSUFFICIENT_STORAGE, error.to_string()),
        DirectoryError::Storage(_) => ApiError::internal(error),
    }
}

/// Publish a full address. The node pushes it to its outbound peers, and
/// again on every new session.
async fn publish_address(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    content_type(&headers, "application/json")?;
    blocking(permit, move || {
        let request: PublishAddress = serde_json::from_slice(&body)
            .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
        let network = state.profile.network;
        let full = stark_directory::decode_full(&request.address, network).map_err(directory_error)?;
        let short = full.short_address().map_err(ApiError::internal)?;
        let record = match request.stamp {
            Some(stamp) => AddressRecord {
                address: full.encode().map_err(ApiError::internal)?,
                stamp,
            },
            None => match stark_directory::lookup(&state.storage, &short).map_err(directory_error)? {
                Some((_, stored)) => stored,
                None => AddressRecord::new(&full).map_err(directory_error)?,
            },
        };
        let (short, new) = state
            .directory
            .store(&state.storage, network, &record)
            .map_err(directory_error)?;
        stark_directory::mark_local(&state.storage, &short).map_err(directory_error)?;
        json_response(
            StatusCode::OK,
            &serde_json::json!({"short_address":short.encode(),"new":new}),
        )
    })
    .await
}

/// A record sent to the public API (`POST /address`), with its stamp: the
/// public node never searches for one (seconds of Argon2id for anyone who
/// asks). Kept like a record from a peer and relayed the same way, but not
/// among the addresses published here, which the node pushes again forever.
async fn publish_record(
    State(state): State<NodeState>,
    Extension(permit): Extension<WorkPermit>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    content_type(&headers, "application/json")?;
    blocking(permit, move || {
        let record: AddressRecord = serde_json::from_slice(&body)
            .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
        let (short, new) = state
            .directory
            .store(&state.storage, state.profile.network, &record)
            .map_err(directory_error)?;
        json_response(
            StatusCode::OK,
            &serde_json::json!({"short_address":short.encode(),"new":new}),
        )
    })
    .await
}

#[derive(Deserialize)]
struct AddressQuery {
    /// `1` or `true`: only this node's directory, without asking its peers
    /// (whether a wallet's own address is published yet).
    local: Option<String>,
}

/// The full address of a short one: from this node's directory, or asked of
/// its outbound peers for up to `LOOKUP_TIMEOUT`.
async fn address_of(
    State(state): State<NodeState>,
    Path(short): Path<String>,
    Query(query): Query<AddressQuery>,
    Extension(permit): Extension<WorkPermit>,
) -> ApiResult<Response> {
    let local_only = matches!(query.local.as_deref(), Some("1" | "true"));
    // Waiting on peers holds no crypto worker.
    drop(
        permit
            .0
            .lock()
            .map_err(|_| ApiError::internal("worker permit lock poisoned"))?
            .take(),
    );
    let short = ShortAddress::decode(short.trim(), state.profile.network)
        .map_err(|_| ApiError::invalid("not a short v2 address of this chain"))?;
    let deadline = std::time::Instant::now() + stark_directory::LOOKUP_TIMEOUT;
    let mut stored = state.directory.stored();
    let mut asked = false;
    loop {
        let storage = state.storage.clone();
        let found = tokio::task::spawn_blocking(move || stark_directory::lookup(&storage, &short))
            .await
            .map_err(ApiError::internal)?
            .map_err(directory_error)?;
        if let Some((full, _)) = found {
            return json_response(
                StatusCode::OK,
                &serde_json::json!({"short_address":short.encode(),
                    "address":full.encode().map_err(ApiError::internal)?}),
            );
        }
        if !asked {
            asked = true;
            if local_only {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "this node does not know that short address",
                ));
            }
            if state.peers.book().outbound_len() == 0 {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "this node does not know that short address and has no outbound peers to ask",
                ));
            }
            if !state.directory.want(&short, deadline) {
                return Err(ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "too many address lookups are waiting; retry later",
                ));
            }
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match tokio::time::timeout(left, stored.changed()).await {
            Ok(Ok(())) => {}
            _ => {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "neither this node nor its peers know that short address",
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use serde_json::Value;
    use stark::protocol::{
        ledger::{ATOMS, PREMINE},
        model::Input,
        transaction::{transfer, Payment},
        wallet::Account,
    };
    use tower::ServiceExt;

    const CHAIN: &str = Profile::REGTEST.chain_id;

    fn test_state() -> (tempfile::TempDir, NodeState) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(RocksDbStorage::new(dir.path()).unwrap());
        storage
            .put_raw(DB_MARKER, CHAIN.as_bytes().to_vec())
            .unwrap();
        let state = NodeState::new(storage).unwrap();
        (dir, state)
    }

    async fn json(response: Response) -> Value {
        serde_json::from_slice(
            &to_bytes(response.into_body(), MAX_BLOCK_REQUEST_BYTES)
                .await
                .unwrap(),
        )
        .unwrap()
    }

    async fn get(app: &Router, uri: &str) -> Response {
        app.clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn post(app: &Router, uri: &str, kind: &str, body: Vec<u8>) -> Response {
        app.clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::CONTENT_TYPE, kind)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn status_limits_media_types_origin_and_busy_admission() {
        let (_dir, state) = test_state();
        let app = router(state.clone());
        let response = get(&app, "/status").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let info = json(response).await;
        assert_eq!(info["chain_id"], CHAIN);
        assert_eq!(info["height"], 0);
        // Regtest runs alone on purpose; elsewhere a node with no peer is not.
        assert_eq!((info["in_step"].as_bool(), info["network_height"].as_u64()), (Some(true), Some(0)));
        assert_eq!(info["pow_algorithm"], "zoka-cpu-fallback-v1");
        assert_eq!(info["xmrig_compatible"], false);
        assert_eq!(get(&app, "/blocks/1").await.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            get(&app, "/mining/template?address=bad").await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            post(&app, "/transactions", "application/json", vec![])
                .await
                .status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            post(
                &app,
                "/transactions",
                "application/octet-stream",
                b"bad".to_vec()
            )
            .await
            .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            post(&app, "/blocks", "application/json", b"bad".to_vec())
                .await
                .status(),
            StatusCode::BAD_REQUEST
        );
        // Declared size is rejected before reading. Actual streamed/undeclared
        // bytes still pass through DefaultBodyLimit and cannot bypass it.
        for (path, maximum) in [
            ("/transactions", MAX_TRANSACTION_BYTES),
            ("/blocks", MAX_BLOCK_REQUEST_BYTES),
        ] {
            let request = Request::builder()
                .method("POST")
                .uri(path)
                .header(header::CONTENT_LENGTH, (maximum + 1).to_string())
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                app.clone().oneshot(request).await.unwrap().status(),
                StatusCode::PAYLOAD_TOO_LARGE
            );
        }
        assert_eq!(
            post(
                &app,
                "/transactions",
                "application/octet-stream",
                vec![0; MAX_TRANSACTION_BYTES + 1]
            )
            .await
            .status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        for (name, value) in [
            ("host", "attacker.example:1234"),
            ("sec-fetch-site", "cross-site"),
            ("origin", "https://attacker.example"),
        ] {
            let request = Request::builder()
                .uri("/status")
                .header(name, value)
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                app.clone().oneshot(request).await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
        let same_origin = Request::builder()
            .uri("/status")
            .header("host", "127.0.0.1:1234")
            .header("origin", "http://127.0.0.1:1234")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(same_origin).await.unwrap().status(),
            StatusCode::OK
        );
        let occupied = state
            .work
            .clone()
            .acquire_many_owned(MAX_CRYPTO_WORKERS as u32)
            .await
            .unwrap();
        assert_eq!(
            get(&app, "/status").await.status(),
            StatusCode::OK
        );
        drop(occupied);
        assert_eq!(get(&app, "/status").await.status(), StatusCode::OK);
        // Non-loopback addresses are refused before any TCP listener is opened.
        assert!(serve(state, "0.0.0.0:0".parse().unwrap()).await.is_err());
    }

    #[test]
    fn constructor_does_not_adopt_an_unmarked_database() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(RocksDbStorage::new(dir.path()).unwrap());
        assert!(NodeState::new(storage.clone()).is_err());
        assert!(storage.get_raw(DB_MARKER).unwrap().is_none());
        storage
            .put_raw(DB_MARKER, b"another-chain".to_vec())
            .unwrap();
        assert!(NodeState::new(storage).is_err());
    }

    #[tokio::test]
    async fn a_burst_queues_before_reading_bodies_and_status_remains_available() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (_dir, state) = test_state();
        let gate = LocalGate::new(&state);
        let app = router_with_local_gate(state.clone(), gate.clone());
        let occupied = state.work.clone().acquire_many_owned(MAX_CRYPTO_WORKERS as u32).await.unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let mut requests = tokio::task::JoinSet::new();
        for _ in 0..32 {
            let app = app.clone();
            let reads = reads.clone();
            requests.spawn(async move {
                let body = Body::from_stream(futures::stream::once(async move {
                    reads.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, std::io::Error>(Bytes::from_static(b"invalid proof"))
                }));
                app.oneshot(Request::builder().method("POST").uri("/transactions")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(body).unwrap()).await.unwrap().status()
            });
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while gate.queued_work.available_permits() != LOCAL_QUEUE_LIMIT - 32 {
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 0, "queued bodies must not be buffered");
        for path in ["/status", "/peers", "/supply/max"] {
            let response = tokio::time::timeout(Duration::from_secs(2), get(&app, path)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
        }
        drop(occupied);
        while let Some(result) = requests.join_next().await {
            // Every request reaches validation; none is lost to admission.
            assert_eq!(result.unwrap(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert_eq!(reads.load(Ordering::SeqCst), 32);
        assert_eq!(gate.queued_work.available_permits(), LOCAL_QUEUE_LIMIT);
        assert_eq!(state.work.available_permits(), MAX_CRYPTO_WORKERS);
    }

    #[tokio::test]
    async fn local_queue_is_bounded_times_out_and_releases_cancelled_waiters() {
        let (_dir, state) = test_state();
        let mut gate = LocalGate::new(&state);
        gate.queued_work = Arc::new(Semaphore::new(1));
        let app = router_with_local_gate(state.clone(), gate.clone());
        let occupied = state.work.clone().acquire_many_owned(MAX_CRYPTO_WORKERS as u32).await.unwrap();
        let waiting_app = app.clone();
        let waiting = tokio::spawn(async move { get(&waiting_app, "/scan2").await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while gate.queued_work.available_permits() != 0 { tokio::task::yield_now().await; }
        }).await.unwrap();
        let response = get(&app, "/scan2").await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");
        assert_eq!(get(&app, "/status").await.status(), StatusCode::OK);
        waiting.abort();
        let _ = waiting.await;
        assert_eq!(gate.queued_work.available_permits(), 1);
        gate.wait = Duration::from_millis(10);
        let response = get(&router_with_local_gate(state.clone(), gate.clone()), "/scan2").await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(gate.queued_work.available_permits(), 1);
        drop(occupied);
        assert_eq!(get(&app, "/scan2").await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn cancelling_a_request_does_not_release_a_running_worker() {
        let workers = Arc::new(Semaphore::new(1));
        let permit = WorkPermit(Arc::new(Mutex::new(Some(
            workers.clone().acquire_owned().await.unwrap(),
        ))));
        let started = Arc::new(tokio::sync::Notify::new());
        let signal = started.clone();
        let (finish, release) = std::sync::mpsc::channel();
        let task = tokio::spawn(async move {
            blocking(permit, move || {
                signal.notify_one();
                release.recv().unwrap();
                Ok(())
            })
            .await
        });
        started.notified().await;
        task.abort();
        let _ = task.await;
        assert_eq!(workers.available_permits(), 0);
        finish.send(()).unwrap();
        let released = tokio::time::timeout(Duration::from_secs(2), workers.acquire())
            .await
            .unwrap()
            .unwrap();
        drop(released);
        assert_eq!(workers.available_permits(), 1);
    }

    async fn solved_template(app: &Router, state: &NodeState, address: &Address) -> Block {
        let response = get(
            app,
            &format!("/mining/template?address={}", address.encode().unwrap()),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut data = json(response).await;
        assert_eq!(data["pow_algorithm"], "zoka-cpu-fallback-v1");
        assert_eq!(data["xmrig_compatible"], false);
        assert_eq!(data["nonce_offset"], pow::QUANTIC_POW_NONCE_OFFSET);
        assert_eq!(data["target_hex_le"].as_str().unwrap().len(), 64);
        let mut block: Block = serde_json::from_value(data["block"].take()).unwrap();
        let h = &block.header;
        assert_eq!(
            data["blob_hex"],
            hex::encode(pow::build_quantic_pow_input(
                CHAIN,
                &h.prev_hash,
                &h.merkle_root,
                &h.state_root,
                h.block_height,
                h.timestamp,
                h.nonce
            ))
        );
        let storage = state.storage.clone();
        tokio::task::spawn_blocking(move || {
            let parent = current_tip(Profile::REGTEST, &storage).unwrap();
            let target =
                crate::quantic::compact_target_for_child(&storage, CHAIN, &parent).unwrap();
            crate::quantic::solve_pow(CHAIN, &mut block, target).unwrap();
            block
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn local_api_mines_and_applies_a_real_private_payment() {
        let (_dir, state) = test_state();
        let app = router(state.clone());
        let alice = Account::from_seed(&[71; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[72; 32], 3, 0).unwrap();
        let genesis = solved_template(&app, &state, &alice.address()).await;
        let encoded_genesis = serde_json::to_vec(&genesis).unwrap();
        let response = post(&app, "/blocks", "application/json", encoded_genesis.clone()).await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(json(response).await["canonical"], true);
        let response = post(&app, "/blocks", "application/json", encoded_genesis).await;
        assert_eq!(response.status(), StatusCode::OK);
        let known = json(response).await;
        assert_eq!(known["already_known"], true);
        assert_eq!(known["canonical"], true);
        let restored: Block =
            serde_json::from_value(json(get(&app, "/blocks/1").await).await).unwrap();
        assert_eq!(restored.header.hash, genesis.header.hash);
        let storage = state.storage.clone();
        let recipient = bob.address();
        let payment = tokio::task::spawn_blocking(move || {
            let ledger = stark::full_ledger(&storage, Profile::REGTEST, &genesis).unwrap();
            let reward = stark::decode(&genesis).unwrap().remove(0);
            let (note, _) = alice
                .receive(reward.statement.commitments[0], &reward.envelopes[0])
                .unwrap();
            transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(0).unwrap(),
                }],
                vec![
                    Payment::new(recipient, ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - 200),
                ],
                200,
                zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
            )
            .unwrap()
        })
        .await
        .unwrap();
        let encoded_payment = payment.encode().unwrap();
        let lookup = format!("/transactions/{}", hex::encode(payment.txid()));
        assert_eq!(get(&app, &lookup).await.status(), StatusCode::NOT_FOUND);
        // A payment's admission, the status, the mining figures and a
        // template read the tip's header only: they answer the same with its
        // body gone.
        let tip_body = format!("block:{}", restored.header.hash);
        let body = state.storage.get_raw(&tip_body).unwrap().unwrap();
        state.storage.delete_raw(&tip_body).unwrap();
        assert_eq!(
            post(
                &app,
                "/transactions",
                "application/octet-stream",
                encoded_payment.clone()
            )
            .await
            .status(),
            StatusCode::ACCEPTED
        );
        assert_eq!(state.mempool.lock().unwrap().len(), 1);
        // The wallet that just sent finds its payment, waiting for a block.
        assert_eq!(json(get(&app, &lookup).await).await["status"], "pending");
        // Sent again after a lost reply, it is acknowledged, not doubled.
        let again = post(
            &app,
            "/transactions",
            "application/octet-stream",
            encoded_payment.clone(),
        )
        .await;
        assert_eq!(again.status(), StatusCode::OK);
        assert_eq!(json(again).await["already_known"], true);
        assert_eq!(state.mempool.lock().unwrap().len(), 1);
        assert_eq!(json(get(&app, "/status").await).await["height"], 1);
        assert_eq!(get(&app, "/mining").await.status(), StatusCode::OK);
        let paid = solved_template(&app, &state, &bob.address()).await;
        assert_eq!(paid.quantic_transactions.len(), 2);
        // Applying a block still reads its parent whole.
        state.storage.put_raw(&tip_body, body).unwrap();
        let response = post(
            &app,
            "/blocks",
            "application/json",
            serde_json::to_vec(&paid).unwrap(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert!(state.mempool.lock().unwrap().is_empty());
        assert_eq!(json(get(&app, "/status").await).await["height"], 2);
        // Mined: found in its block, without an index of transaction ids.
        let found = json(get(&app, &lookup).await).await;
        assert_eq!(found["status"], "confirmed");
        assert_eq!(found["height"], 2);
        assert_eq!(found["block_hash"], paid.header.hash.as_str());
        assert_eq!(found["confirmations"], 1);
        assert_eq!(
            get(&app, "/transactions/not-a-txid").await.status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            post(
                &app,
                "/transactions",
                "application/octet-stream",
                encoded_payment
            )
            .await
            .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let (received, _) = bob
            .receive(payment.statement.commitments[0], &payment.envelopes[0])
            .unwrap();
        assert_eq!(received.value, ATOMS);
    }

    #[tokio::test]
    async fn an_address_is_published_and_resolved_by_its_short_form() {
        let (_dir, state) = test_state();
        let app = router(state.clone());
        let bob = Account::from_seed(&[61; 32], 3, 0).unwrap().address();
        let full = bob.encode().unwrap();
        let short = bob.short().unwrap();
        // Unknown, and no outbound peer to ask: answered at once.
        let response = get(&app, &format!("/address/{short}")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let body = serde_json::json!({ "address": full }).to_string().into_bytes();
        let published = json(post(&app, "/address", "application/json", body.clone()).await).await;
        assert_eq!(published["short_address"], short);
        assert_eq!(published["new"], true);
        // Publishing again keeps the stored stamp.
        let again = json(post(&app, "/address", "application/json", body).await).await;
        assert_eq!(again["new"], false);
        let resolved = json(get(&app, &format!("/address/{short}")).await).await;
        assert_eq!(resolved["address"], full);
        assert_eq!(resolved["short_address"], short);
        let status = json(get(&app, "/status").await).await;
        assert_eq!(status["directory"]["addresses"], 1);
        assert_eq!(status["directory"]["published_here"], 1);
        // `?local=1` answers from this node alone, at once.
        let local = get(&app, &format!("/address/{short}?local=1")).await;
        assert_eq!(local.status(), StatusCode::OK);
        let nobody = Account::from_seed(&[62; 32], 3, 0).unwrap().address().short().unwrap();
        let response = get(&app, &format!("/address/{nobody}?local=1")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        // Only full addresses are published, and only short ones resolve.
        let body = serde_json::json!({ "address": short }).to_string().into_bytes();
        let response = post(&app, "/address", "application/json", body).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let error = json(response).await["error"].as_str().unwrap().to_string();
        assert!(error.contains("publish the full one"), "{error}");
        let response = get(&app, &format!("/address/{full}")).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let testnet = Account::from_seed(&[61; 32], 2, 0).unwrap().address();
        let response = get(&app, &format!("/address/{}", testnet.short().unwrap())).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn a_block_summary_names_its_public_reward_without_the_proofs() {
        let (_dir, state) = test_state();
        let app = router(state.clone());
        assert_eq!(get(&app, "/blocks/1/summary").await.status(), StatusCode::NOT_FOUND);
        let alice = Account::from_seed(&[63; 32], 3, 0).unwrap().address();
        let (block, _) = super::super::stark_node::mine_once(&state, alice).await.unwrap();
        let summary = json(get(&app, "/blocks/1/summary").await).await;
        assert_eq!(summary["hash"], block.header.hash);
        assert_eq!(summary["height"], 1);
        assert_eq!(summary["reward_atoms"], PREMINE);
        assert_eq!(summary["transactions_count"], 1);
        assert_eq!(summary["private_tx_count"], 0);
        assert_eq!(summary["private_coinbase"], true);
        assert!(summary["size_bytes"].as_u64().unwrap() > 0);
        // What an explorer lists of each transaction, and the block's work.
        assert_eq!(summary["canonical"], true);
        assert_eq!(summary["confirmations"], 1);
        assert_eq!(
            summary["difficulty_bits"],
            crate::economics::QUANTIC_REGTEST_DIFFICULTY_BITS
        );
        assert_eq!(summary["fees_atoms"], 0);
        let coinbase = &summary["transactions"][0];
        assert_eq!(summary["transactions"].as_array().unwrap().len(), 1);
        assert_eq!(coinbase["kind"], "coinbase");
        assert_eq!(coinbase["inputs"], 0);
        assert!(coinbase["outputs"].as_u64().unwrap() >= 1);
        assert_eq!(coinbase["txid"].as_str().unwrap().len(), 64);
        assert_eq!(coinbase["size_bytes"], summary["size_bytes"]);
        let by_hash = json(get(&app, &format!("/blocks/hash/{}/summary", block.header.hash)).await).await;
        assert_eq!(by_hash, summary);
        assert_eq!(
            get(&app, "/blocks/hash/xyz/summary").await.status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            get(&app, &format!("/blocks/hash/{}/summary", "0".repeat(64))).await.status(),
            StatusCode::NOT_FOUND
        );
        let recent = json(get(&app, "/blocks/recent?count=5").await).await;
        assert_eq!(recent["height"], 1);
        assert_eq!(recent["blocks"].as_array().unwrap().len(), 1);
        assert_eq!(recent["blocks"][0]["hash"], block.header.hash);
        let status = json(get(&app, "/status").await).await;
        assert_eq!(status["tip_timestamp"], block.header.timestamp);
        assert_eq!(status["peers"]["best_height"], 0);
    }

    async fn get_from(app: &Router, uri: &str, method: &str) -> Response {
        app.clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::HOST, "api.zokascan.cc")
                    .header(header::ORIGIN, "https://zokascan.cc")
                    .header("sec-fetch-site", "cross-site")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    /// A write from a web wallet, as the tunnel delivers it: Cloudflare names
    /// the client in `CF-Connecting-IP`.
    async fn post_from(app: &Router, uri: &str, kind: &str, body: Vec<u8>, client: &str) -> Response {
        app.clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::HOST, "api.zokascan.cc")
                    .header(header::ORIGIN, "https://wallet.zoka.network")
                    .header("sec-fetch-site", "cross-site")
                    .header("cf-connecting-ip", client)
                    .header(header::CONTENT_TYPE, kind)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    /// `value` is an object with exactly these fields, of these kinds: `u64`,
    /// `i64`, `f64` (any number), `decimal` (a string of digits), `string`,
    /// `status` (pending, mature or orphaned), `array`, `block?` (null or an
    /// object).
    fn assert_shape(value: &Value, fields: &[(&str, &str)]) {
        let object = value.as_object().unwrap_or_else(|| panic!("not an object: {value}"));
        let mut names: Vec<&str> = object.keys().map(String::as_str).collect();
        let mut wanted: Vec<&str> = fields.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(names, wanted, "{value}");
        for (name, kind) in fields {
            let field = &object[*name];
            let ok = match *kind {
                "u64" => field.is_u64(),
                "i64" => field.is_i64(),
                "f64" => field.is_number(),
                "f64?" => field.is_null() || field.is_number(),
                "bool" => field.is_boolean(),
                "decimal" => field.as_str().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
                "string" => field.is_string(),
                "status" => matches!(field.as_str(), Some("pending" | "mature" | "orphaned")),
                "array" => field.is_array(),
                "block?" => field.is_null() || field.is_object(),
                other => panic!("unknown kind {other}"),
            };
            assert!(ok, "{name} is not {kind}: {value}");
        }
    }

    /// The pool's routes answer, on the local API and the public one, in
    /// the format the pool's web is built against (`docs/
    /// QUANTIC-POOL-DE-MINERIA.md`, 17/12/2026). Without a pool, 404; an
    /// address that never mined here, 404; something else, 400.
    #[tokio::test]
    async fn the_pool_routes_answer_in_the_documented_shape() {
        use crate::quantic::stark_pool::{Pool, PoolConfig};
        let (_dir, mut state) = test_state();
        for path in ["/pool/stats", "/pool/blocks", "/pool/miner/x", "/pool/history", "/pool/history?range=nope"] {
            assert_eq!(get(&router(state.clone()), path).await.status(), StatusCode::NOT_FOUND);
            assert_eq!(get_from(&public_router(state.clone()), path, "GET").await.status(), StatusCode::NOT_FOUND);
        }
        // A 1 % fee: `fee_percent` is a percentage, the fractions are 0 to 1.
        let config = PoolConfig {
            fee_basis_points: 100,
            fee_to: Some("operator".into()),
            stratum: "stratum.pool.zoka.network:3333".into(),
            ..PoolConfig::default()
        };
        let pool = Pool::open(state.storage.clone(), Profile::REGTEST, config).unwrap();
        state.pool = Some(pool.clone());
        let alice = Account::from_seed(&[91; 32], 3, 0).unwrap().address();
        let bob = Account::from_seed(&[92; 32], 3, 0).unwrap().address();
        let stranger = Account::from_seed(&[93; 32], 3, 0).unwrap().address();
        let a = pool.register(&alice).unwrap();
        let b = pool.register(&bob).unwrap();
        pool.connection(&a, "rig-a", true);
        pool.share(&a, "rig-a", 300, 1_000);
        pool.share(&b, "default", 100, 1_000);
        let plan = pool.plan(12 * ATOMS, 64, false).unwrap();
        pool.remember("root", plan);
        let hash = "ab".repeat(32);
        assert!(pool.found("root", 1, &hash, 1_700_000_000, 1_000));
        // Thirteen points of the chart from two hours ago: the first hour's
        // twelve are averaged into one.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let base = now - now % 3_600 - 2 * 3_600;
        for k in 1..=13u64 {
            assert!(pool.sample_at(base + 300 * k, 1_000, 8.0).unwrap());
        }

        let local = router(state.clone());
        let public = public_router(state.clone());
        for public_api in [false, true] {
            let read = |path: String| {
                let (local, public) = (local.clone(), public.clone());
                async move {
                    let response = if public_api {
                        get_from(&public, &path, "GET").await
                    } else {
                        get(&local, &path).await
                    };
                    (response.status(), json(response).await)
                }
            };
            let (status, stats) = read("/pool/stats".into()).await;
            assert_eq!(status, StatusCode::OK, "{stats}");
            assert_shape(&stats, &[
                ("network", "string"), ("coin", "string"), ("atoms_per_coin", "u64"), ("height", "u64"),
                ("network_difficulty", "decimal"), ("network_hashrate", "f64"),
                ("pool_hashrate", "f64"), ("pool_share_of_network", "f64"),
                ("miners", "u64"), ("workers", "u64"),
                ("fee_percent", "f64"), ("min_payout_atoms", "u64"), ("max_outputs", "u64"),
                ("window_difficulty", "decimal"), ("blocks_found", "u64"),
                ("last_block", "block?"), ("stratum", "string"), ("updated", "u64"),
                ("round_effort", "f64"), ("blocks_24h", "u64"), ("pool_hashrate_24h", "f64"),
                ("history_step_secs", "u64"),
            ]);
            // The block ended the round; it is not on this chain.
            assert_eq!((&stats["round_effort"], &stats["blocks_24h"], &stats["history_step_secs"]), (&serde_json::json!(0.0), &serde_json::json!(0), &serde_json::json!(300)));
            assert_eq!((&stats["network"], &stats["coin"], &stats["atoms_per_coin"]), (&serde_json::json!("regtest"), &serde_json::json!(Profile::REGTEST.ticker()), &serde_json::json!(ATOMS)));
            assert_eq!((&stats["miners"], &stats["workers"], &stats["blocks_found"]), (&serde_json::json!(1), &serde_json::json!(1), &serde_json::json!(1)));
            assert_eq!((&stats["window_difficulty"], &stats["max_outputs"], &stats["stratum"]), (&serde_json::json!("400"), &serde_json::json!(16), &serde_json::json!("stratum.pool.zoka.network:3333")));
            assert_eq!(stats["fee_percent"], 1.0);
            let share = stats["pool_share_of_network"].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&share), "{share}");
            // Its one block is not on this (empty) chain.
            assert!(stats["last_block"].is_null());

            let (status, blocks) = read("/pool/blocks?limit=10".into()).await;
            assert_eq!(status, StatusCode::OK);
            assert_shape(&blocks, &[("blocks", "array")]);
            let list = blocks["blocks"].as_array().unwrap();
            assert_eq!(list.len(), 1);
            assert_shape(&list[0], &[
                ("height", "u64"), ("hash", "string"), ("time", "u64"), ("reward_atoms", "u64"),
                ("fee_atoms", "u64"), ("payments", "u64"), ("paid_atoms", "u64"),
                ("confirmations", "u64"), ("status", "status"), ("effort", "f64?"),
            ]);
            assert_eq!((&list[0]["payments"], &list[0]["paid_atoms"], &list[0]["status"]), (&serde_json::json!(2), &serde_json::json!(12 * ATOMS), &serde_json::json!("orphaned")));
            // 400 of shares on a job whose network asked 1,000.
            assert_eq!(list[0]["effort"], 0.4);
            assert_eq!(list[0]["hash"], hash);
            let (_, older) = read("/pool/blocks?before=1".into()).await;
            assert!(older["blocks"].as_array().unwrap().is_empty());

            for address in [a.clone(), alice.encode().unwrap()] {
                let (status, miner) = read(format!("/pool/miner/{address}")).await;
                assert_eq!(status, StatusCode::OK, "{miner}");
                assert_shape(&miner, &[
                    ("address", "string"), ("hashrate", "f64"), ("hashrate_1h", "f64"), ("workers", "array"),
                    ("window_difficulty", "decimal"), ("window_fraction", "f64"),
                    ("credit_atoms", "i64"), ("paid_atoms", "u64"), ("payments", "array"),
                    ("shares_since", "u64"), ("history", "array"),
                    ("maturing_atoms", "u64"), ("mature_atoms", "u64"),
                ]);
                assert_eq!(miner["address"], a);
                assert_eq!(miner["window_difficulty"], "300");
                assert_eq!(miner["window_fraction"], 0.75);
                assert_shape(&miner["workers"][0], &[
                    ("name", "string"), ("hashrate", "f64"), ("last_share", "u64"),
                    ("accepted", "u64"), ("rejected", "u64"), ("stale", "u64"), ("online", "bool"),
                ]);
                assert_eq!(miner["workers"][0]["name"], "rig-a");
                assert_eq!((&miner["workers"][0]["accepted"], &miner["workers"][0]["online"]), (&serde_json::json!(1), &serde_json::json!(true)));
                // Its one payment is in an orphan: neither maturing nor mature.
                assert_eq!((&miner["maturing_atoms"], &miner["mature_atoms"]), (&serde_json::json!(0), &serde_json::json!(0)));
                // A point of the miner's chart at every ten minutes sampled.
                assert_eq!(miner["history"].as_array().unwrap().len(), 6);
                for point in miner["history"].as_array().unwrap() {
                    assert_shape(point, &[("time", "u64"), ("hashrate", "f64")]);
                }
                assert_shape(&miner["payments"][0], &[("height", "u64"), ("hash", "string"), ("atoms", "u64"), ("status", "status")]);
            }
            let (status, _) = read(format!("/pool/miner/{}", stranger.short().unwrap())).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            let (status, _) = read("/pool/miner/not-an-address".into()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);

            for path in ["/pool/history", "/pool/history?range=24h"] {
                let (status, history) = read(path.into()).await;
                assert_eq!(status, StatusCode::OK, "{history}");
                assert_shape(&history, &[("range", "string"), ("step_secs", "u64"), ("points", "array")]);
                assert_eq!((&history["range"], &history["step_secs"]), (&serde_json::json!("24h"), &serde_json::json!(300)));
                let points = history["points"].as_array().unwrap();
                assert_eq!(points.len(), 13);
                assert_shape(&points[0], &[
                    ("time", "u64"), ("pool_hashrate", "f64"), ("network_hashrate", "f64"),
                    ("network_difficulty", "decimal"), ("miners", "u64"), ("workers", "u64"),
                ]);
                assert_eq!((&points[0]["time"], &points[12]["time"]), (&serde_json::json!(base + 300), &serde_json::json!(base + 3_900)));
            }
            let (status, week) = read("/pool/history?range=7d".into()).await;
            assert_eq!(status, StatusCode::OK, "{week}");
            assert_eq!((&week["range"], &week["step_secs"]), (&serde_json::json!("7d"), &serde_json::json!(3_600)));
            assert_eq!(week["points"].as_array().unwrap().len(), 1);
            assert_eq!((&week["points"][0]["time"], &week["points"][0]["network_difficulty"]), (&serde_json::json!(base + 3_600), &serde_json::json!("1000")));
            for bad in ["/pool/history?range=1h", "/pool/history?range="] {
                let (status, _) = read(bad.into()).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
            }
        }
        // The pool's web reads the public API from its own domain with plain
        // GETs: every answer there carries the CORS header, as the explorer's.
        for path in ["/pool/stats", "/pool/blocks", &format!("/pool/miner/{a}")] {
            let response = get_from(&public, path, "GET").await;
            assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*", "{path}");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "public, max-age=10", "{path}");
        }
        // The chart changes every five minutes: a minute of cache.
        for path in ["/pool/history", "/pool/history?range=7d"] {
            let response = get_from(&public, path, "GET").await;
            assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*", "{path}");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "public, max-age=60", "{path}");
        }
    }

    #[tokio::test]
    async fn the_public_api_takes_a_web_wallets_address_within_its_limits() {
        let (_dir, state) = test_state();
        let gate = PublicGate::new();
        let public = public_router_with(state.clone(), gate.clone());

        // The browser's preflight for a write.
        let preflight = public
            .clone()
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/transactions")
                    .header(header::ORIGIN, "https://wallet.zoka.network")
                    .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                    .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
        let allowed = preflight.headers();
        assert_eq!(allowed[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert!(allowed[header::ACCESS_CONTROL_ALLOW_METHODS].to_str().unwrap().contains("POST"));
        assert_eq!(allowed[header::ACCESS_CONTROL_ALLOW_HEADERS], "Content-Type");
        assert_eq!(allowed[header::ACCESS_CONTROL_MAX_AGE], "600");

        // A record with the stamp the wallet found is kept, and resolves.
        let bob = Account::from_seed(&[67; 32], 3, 0).unwrap().address();
        let short = bob.short().unwrap();
        let record = serde_json::to_vec(&AddressRecord::new(&bob).unwrap()).unwrap();
        let response = post_from(&public, "/address", "application/json", record.clone(), "203.0.113.7").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let kept = json(response).await;
        assert_eq!((kept["short_address"].as_str().unwrap(), &kept["new"]), (short.as_str(), &serde_json::json!(true)));
        let resolved = json(get_from(&public, &format!("/address/{short}"), "GET").await).await;
        assert_eq!(resolved["address"], bob.encode().unwrap());
        let again = json(post_from(&public, "/address", "application/json", record.clone(), "203.0.113.8").await).await;
        assert_eq!(again["new"], false);
        // Relayed like a peer's record, not republished as this node's own.
        let status = json(router(state.clone()).oneshot(Request::builder().uri("/status").body(Body::empty()).unwrap()).await.unwrap()).await;
        assert_eq!(status["directory"]["addresses"], 1);
        assert_eq!(status["directory"]["published_here"], 0);

        // The public node never looks for a stamp, and checks the one it gets.
        let carol = Account::from_seed(&[68; 32], 3, 0).unwrap().address();
        let carol_short = carol.short_address().unwrap();
        let bad = (0u64..).find(|s| !stark_directory::stamp_is_valid(&carol_short, *s)).unwrap();
        for (body, expected) in [
            (serde_json::json!({ "address": carol.encode().unwrap() }), StatusCode::BAD_REQUEST),
            (serde_json::json!({ "address": carol.encode().unwrap(), "stamp": bad }), StatusCode::UNPROCESSABLE_ENTITY),
            (serde_json::json!({ "address": carol.short().unwrap(), "stamp": 1 }), StatusCode::UNPROCESSABLE_ENTITY),
            (serde_json::json!({ "address": carol.encode().unwrap(), "stamp": 1, "local": true }), StatusCode::BAD_REQUEST),
        ] {
            let response = post_from(&public, "/address", "application/json", body.to_string().into_bytes(), "198.51.100.9").await;
            assert_eq!(response.status(), expected, "{body}");
            // Each try from a full bucket, the client's and every client's.
            gate.client_records.levels.lock().unwrap().clear();
            *gate.records.level.lock().unwrap() = (RECORD_BURST, std::time::Instant::now());
        }
        assert_eq!(get_from(&public, &format!("/address/{}", carol.short().unwrap()), "GET").await.status(), StatusCode::NOT_FOUND);

        // A declared body over the limit is refused before it is read.
        for (uri, maximum) in [("/transactions", MAX_TRANSACTION_BYTES), ("/address", stark_directory::MAX_RECORD_BYTES)] {
            let request = Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::CONTENT_LENGTH, (maximum + 1).to_string())
                .body(Body::empty())
                .unwrap();
            assert_eq!(public.clone().oneshot(request).await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE, "{uri}");
        }

        // Writes and reads take turns on permits apart.
        let readers = gate.permits.clone().acquire_many_owned(PUBLIC_WORKERS as u32).await.unwrap();
        let response = post_from(&public, "/address", "application/json", record, "203.0.113.9").await;
        assert_eq!(response.status(), StatusCode::OK);
        drop(readers);
        let writers = gate.writes.clone().acquire_many_owned(PUBLIC_WRITERS as u32).await.unwrap();
        assert_eq!(get_from(&public, "/status", "GET").await.status(), StatusCode::OK);
        drop(writers);

        // A client's own bucket, then every client's.
        let gate = PublicGate::new();
        let one = client_of(&HeaderMap::from_iter([(header::HeaderName::from_static("cf-connecting-ip"), HeaderValue::from_static("203.0.113.1"))]));
        for _ in 0..CLIENT_SEND_BURST as usize {
            assert_eq!(gate.take_write("/transactions", one), Ok(()));
        }
        assert_eq!(gate.take_write("/transactions", one), Err(20));
        assert_eq!(gate.take_write("/address", one), Ok(()));
        let mut others = (2u8..).map(|n| {
            let ip = format!("203.0.113.{n}");
            client_of(&HeaderMap::from_iter([(header::HeaderName::from_static("cf-connecting-ip"), HeaderValue::from_str(&ip).unwrap())]))
        });
        for _ in CLIENT_SEND_BURST as usize..SEND_BURST as usize {
            assert_eq!(gate.take_write("/transactions", others.next().unwrap()), Ok(()));
        }
        assert_eq!(gate.take_write("/transactions", others.next().unwrap()), Err(3));
        assert_eq!(gate.take_write("/blocks", one), Err(60));

        // Who a client is: the address the edge saw, an IPv6 one by its /64.
        let of = |ip: &str| client_of(&HeaderMap::from_iter([(header::HeaderName::from_static("cf-connecting-ip"), HeaderValue::from_str(ip).unwrap())]));
        assert_eq!(of("2001:db8::1"), of("2001:db8::2"));
        assert_ne!(of("2001:db8::1"), of("2001:db8:0:1::1"));
        assert_ne!(of("203.0.113.1"), of("203.0.113.2"));
        assert_eq!(of("203.0.113.1"), of("::ffff:203.0.113.1"));
        assert_eq!(of("not an address"), client_of(&HeaderMap::new()));

        // At most MAX_CLIENTS buckets; full ones are forgotten first.
        let slow = Clients::new(1.0 / 60.0, 2.0);
        let key = |n: usize| {
            let mut key = [0u8; 16];
            key[..8].copy_from_slice(&(n as u64).to_le_bytes());
            key
        };
        for n in 0..MAX_CLIENTS {
            assert!(slow.take(key(n)));
        }
        assert!(!slow.take(key(MAX_CLIENTS)), "every bucket is still in use");
        assert!(slow.take(key(0)), "a known client keeps its bucket");
        let quick = Clients::new(1000.0, 2.0);
        for n in 0..MAX_CLIENTS {
            assert!(quick.take(key(n)));
        }
        std::thread::sleep(Duration::from_millis(20));
        assert!(quick.take(key(MAX_CLIENTS)), "refilled buckets make room");
        assert!(quick.levels.lock().unwrap().len() <= 2);
    }

    #[tokio::test]
    async fn the_public_api_reads_the_chain_for_any_origin_and_nothing_else() {
        let (_dir, state) = test_state();
        let alice = Account::from_seed(&[64; 32], 3, 0).unwrap().address();
        super::super::stark_node::mine_once(&state, alice).await.unwrap();
        let public = public_router(state.clone());

        let response = get_from(&public, "/status", "GET").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "public, max-age=5");
        let status = json(response).await;
        assert_eq!(status["chain_id"], CHAIN);
        assert_eq!(status["height"], 1);
        assert_eq!(status["node_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            status["next_difficulty_bits"],
            crate::economics::QUANTIC_REGTEST_DIFFICULTY_BITS
        );
        // Not this node's own services.
        assert!(status.get("stratum").is_none());
        assert!(status.get("checkpoint_authority").is_none());

        let summary = get_from(&public, "/blocks/1/summary", "GET").await;
        assert_eq!(summary.status(), StatusCode::OK);
        assert_eq!(summary.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert_eq!(json(get_from(&public, "/blocks/recent", "GET").await).await["height"], 1);
        assert_eq!(
            get_from(&public, "/address/zqregtest2abc", "GET").await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        // Nothing that mines, signs or hands out whole blocks.
        for (uri, method) in [
            ("/blocks", "POST"),
            ("/checkpoint", "POST"),
            ("/status", "PUT"),
            ("/transactions", "DELETE"),
        ] {
            assert_eq!(
                get_from(&public, uri, method).await.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {uri}"
            );
        }
        // What a web wallet sends is routed, in its own media type.
        for uri in ["/transactions", "/address"] {
            assert_eq!(
                get_from(&public, uri, "POST").await.status(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "POST {uri}"
            );
        }
        for uri in ["/mining/template", "/blocks/1"] {
            assert_eq!(get_from(&public, uri, "GET").await.status(), StatusCode::NOT_FOUND, "{uri}");
        }
        let preflight = get_from(&public, "/status", "OPTIONS").await;
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
        assert_eq!(preflight.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");

        // The local API still refuses the same request.
        assert_eq!(
            get_from(&router(state), "/status", "GET").await.status(),
            StatusCode::FORBIDDEN
        );

        // The rate is shared: the bucket runs dry and then refills.
        let (alice, bob, carol) = ([1; 16], [2; 16], [3; 16]);
        let gate = PublicGate::new();
        for _ in 0..PUBLIC_BURST as usize {
            assert!(gate.take("/status", alice));
        }
        assert!(!gate.take("/status", bob));
        std::thread::sleep(Duration::from_millis(200));
        assert!(gate.take("/status", bob));
        // Scan pages: a client's bucket, then everyone's.
        let gate = PublicGate::new();
        for _ in 0..CLIENT_PAGE_BURST as usize {
            assert!(gate.take("/scan2", alice));
        }
        assert!(!gate.take("/scan2", alice));
        for _ in 0..(PAGE_BURST - CLIENT_PAGE_BURST) as usize {
            assert!(gate.take("/scan", bob));
        }
        assert!(!gate.take("/scan2", carol));
        assert!(gate.take("/status", carol));
        // Transaction lookups read whole blocks: the slow bucket.
        let gate = PublicGate::new();
        for _ in 0..LOOKUP_BURST as usize {
            assert!(gate.take("/transactions/ab", alice));
        }
        assert!(!gate.take("/transactions/ab", bob));
        assert!(gate.take("/scan2", bob));
    }

    #[tokio::test]
    async fn the_public_api_serves_what_a_view_key_and_a_chart_need() {
        let (_dir, state) = test_state();
        let alice = Account::from_seed(&[64; 32], 3, 0).unwrap();
        for _ in 0..3 {
            super::super::stark_node::mine_once(&state, alice.address()).await.unwrap();
        }
        let public = public_router(state.clone());

        // The view key finds every coin of its wallet in the scan pages, and
        // only there: the node is never told which wallet is being read.
        let response = get_from(&public, "/scan?from=1&count=2", "GET").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/octet-stream");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "public, max-age=10");
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let first = ScanPage::decode(&bytes).unwrap();
        assert_eq!((first.from, first.tip, first.blocks.len()), (1, 3, 2));
        let mut viewer = zoka_pq_pool::scan::Viewer::new(alice.view_key().unwrap());
        viewer.add_page(&first).unwrap();
        let bytes = to_bytes(
            get_from(&public, "/scan?from=3", "GET").await.into_body(),
            usize::MAX,
        )
        .await
        .unwrap();
        viewer.add_page(&ScanPage::decode(&bytes).unwrap()).unwrap();
        let seen = viewer.balance();
        let supply = json(get_from(&public, "/supply", "GET").await).await;
        assert_eq!(supply["height"], 3);
        assert_eq!(seen.received_atoms, supply["issued_atoms"].as_u64().unwrap());
        assert_eq!(supply["max_supply_atoms"], MAX_SUPPLY);
        // On regtest a coinbase joins the note tree two blocks later: those of
        // blocks 2 and 3 still wait, block 1's counts at once.
        assert_eq!(seen.immature_atoms, subsidy(2) + subsidy(3));
        let total = get_from(&public, "/supply/total", "GET").await;
        assert_eq!(total.headers()[header::CONTENT_TYPE], "text/plain; charset=utf-8");
        let text = to_bytes(total.into_body(), 64).await.unwrap();
        assert_eq!(std::str::from_utf8(&text).unwrap(), zka(supply["issued_atoms"].as_u64().unwrap()));
        // Circulating leaves the premine out; the cap is fixed.
        let issued_atoms = supply["issued_atoms"].as_u64().unwrap();
        assert_eq!(supply["circulating_atoms"], issued_atoms - PREMINE);
        for (uri, expected) in [
            ("/supply/circulating", zka(issued_atoms - PREMINE)),
            ("/supply/max", zka(MAX_SUPPLY)),
        ] {
            let response = get_from(&public, uri, "GET").await;
            assert_eq!(response.headers()[header::CONTENT_TYPE], "text/plain; charset=utf-8", "{uri}");
            let text = to_bytes(response.into_body(), 64).await.unwrap();
            assert_eq!(std::str::from_utf8(&text).unwrap(), expected, "{uri}");
        }
        assert_eq!(circulating(PREMINE / 2), 0, "nothing circulates before block 1");

        let stats = json(get_from(&public, "/blocks/stats?count=2", "GET").await).await;
        let blocks = stats["blocks"].as_array().unwrap();
        assert_eq!((blocks.len(), &blocks[0]["height"], &blocks[1]["height"]), (2, &serde_json::json!(2), &serde_json::json!(3)));
        assert!(blocks[1]["interval_secs"].is_u64());
        assert_eq!(blocks[1]["transactions"], 1);
        let first = json(get_from(&public, "/blocks/stats?before=2", "GET").await).await;
        assert_eq!(first["blocks"][0]["height"], 1);
        assert!(first["blocks"][0]["interval_secs"].is_null());

        assert_eq!(json(get_from(&public, "/network/history", "GET").await).await["samples"], serde_json::json!([]));
        {
            let _gate = state.gate.lock().unwrap();
            record_network_sample(&state).unwrap();
        }
        let history = json(get_from(&public, "/network/history", "GET").await).await;
        assert_eq!(history["samples"][0]["height"], 3);
        assert!(json(get_from(&public, "/", "GET").await).await["endpoints"]["/scan?from=H&count=N"].is_string());
    }
    async fn page2(public: &Router, from: u32) -> ScanPage2 {
        let response = get_from(public, &format!("/scan2?from={from}"), "GET").await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        ScanPage2::decode(&bytes).unwrap()
    }

    #[tokio::test]
    async fn a_light_wallet_reads_scan2_and_the_node_mines_its_payment() {
        use stark::protocol::light::LightWallet;
        let (_dir, state) = test_state();
        let alice = Arc::new(Account::from_seed(&[65; 32], 3, 0).unwrap());
        let bob = Account::from_seed(&[66; 32], 3, 0).unwrap();
        for _ in 0..3 {
            super::super::stark_node::mine_once(&state, alice.address()).await.unwrap();
        }
        let public = public_router(state.clone());
        let app = router(state.clone());

        // The phone's wallet: pages of outputs and nullifiers, nothing that
        // names it.
        let mut light = LightWallet::new(3, 1).unwrap();
        light.add_page(&alice, &page2(&public, 1).await).unwrap();
        assert_eq!((light.height(), light.tip()), (3, 3));
        let tip = state.tip().unwrap();
        let ledger = stark::full_ledger(&state.storage, Profile::REGTEST, &tip).unwrap();
        assert_eq!(light.anchor(), ledger.tree.root(), "the same tree as the node's");
        assert_eq!(light.balance().spendable_atoms, PREMINE);

        // It builds and proves the payment where the keys are, and the node
        // takes it like any other.
        let plan = light
            .plan(&alice, bob.address(), 7 * ATOMS, b"from the phone")
            .unwrap();
        let prover = alice.clone();
        let payment = tokio::task::spawn_blocking(move || plan.prove(&prover).unwrap())
            .await
            .unwrap();
        light.reserve(&payment).unwrap();
        // A web wallet sends it to the public API, like the phone to its node.
        let encoded = payment.encode().unwrap();
        let response = post_from(&public, "/transactions", "application/octet-stream", encoded.clone(), "203.0.113.5").await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(json(response).await["txid"], hex::encode(payment.txid()));
        assert_eq!(state.mempool.lock().unwrap().len(), 1);
        let lookup = format!("/transactions/{}", hex::encode(payment.txid()));
        assert_eq!(json(get_from(&public, &lookup, "GET").await).await["status"], "pending");
        // A lost acknowledgement can be retried without a duplicate payment.
        let again = post_from(&public, "/transactions", "application/octet-stream", encoded, "203.0.113.5").await;
        assert_eq!(again.status(), StatusCode::OK);
        assert_eq!(json(again).await["already_known"], true);
        assert_eq!(
            post(&app, "/transactions", "application/octet-stream", payment.encode().unwrap()).await.status(),
            StatusCode::OK
        );
        assert_eq!(state.mempool.lock().unwrap().len(), 1);
        let (block, canonical) = super::super::stark_node::mine_once(&state, alice.address())
            .await
            .unwrap();
        assert!(canonical);
        assert_eq!(block.quantic_transactions.len(), 2);

        light.add_page(&alice, &page2(&public, light.next()).await).unwrap();
        let seen = light.balance();
        assert!(!seen.pending);
        assert_eq!(light.history().last().unwrap().paid(), 7 * ATOMS);
        // Block 2's coinbase joined the tree at 4 (regtest waits two blocks).
        assert_eq!(
            seen.spendable_atoms,
            PREMINE - 7 * ATOMS - payment.statement.fee + subsidy(2)
        );
        let tip = state.tip().unwrap();
        let ledger = stark::full_ledger(&state.storage, Profile::REGTEST, &tip).unwrap();
        assert_eq!(light.anchor(), ledger.tree.root());

        // Bob's copy finds the payment and its memo.
        let mut bobs = LightWallet::new(3, 1).unwrap();
        bobs.add_page(&bob, &page2(&public, 1).await).unwrap();
        let got = bobs.history().last().unwrap();
        assert_eq!((got.received, got.memo.as_str()), (7 * ATOMS, "from the phone"));
        assert!(json(get_from(&public, "/", "GET").await).await["endpoints"]
            ["/scan2?from=H&count=N"]
            .is_string());
    }

    /// A scan page is read from the blocks once and from the node's cache
    /// after that, the same bytes; an entry that does not decode, or that
    /// names another block, is read from the block again and replaced.
    #[tokio::test]
    async fn scan_pages_come_from_the_cache_the_same() {
        let (_dir, state) = test_state();
        let alice = Account::from_seed(&[67; 32], 3, 0).unwrap();
        for _ in 0..3 {
            super::super::stark_node::mine_once(&state, alice.address()).await.unwrap();
        }
        let app = router(state.clone());
        let read = |uri: &'static str| {
            let app = app.clone();
            async move {
                let response = get(&app, uri).await;
                assert_eq!(response.status(), StatusCode::OK, "{uri}");
                to_bytes(response.into_body(), usize::MAX).await.unwrap()
            }
        };
        let key = |height: u64| {
            let hash = state.storage.get_canonical_block_hash_at_height(height).unwrap().unwrap();
            format!("{SCAN_CACHE_PREFIX}{hash}")
        };
        for height in 1..=3 {
            assert!(state.storage.get_raw(&key(height)).unwrap().is_none());
        }
        let first = read("/scan2?from=1").await;
        let view = read("/scan?from=1").await;
        for height in 1..=3 {
            assert!(state.storage.get_raw(&key(height)).unwrap().is_some());
        }
        assert_eq!(read("/scan2?from=1").await, first);
        assert_eq!(read("/scan?from=1").await, view);

        // What the blocks themselves give.
        let blocks: Vec<Block> = (1..=3)
            .map(|height| state.storage.get_canonical_block_by_height(height).unwrap().unwrap())
            .collect();
        let page = ScanPage2::decode(&first).unwrap();
        assert_eq!(page.blocks.len(), 3);
        for (entry, block) in page.blocks.iter().zip(&blocks) {
            assert_eq!(
                postcard::to_allocvec(entry).unwrap(),
                postcard::to_allocvec(&scan_block_of(block).unwrap()).unwrap()
            );
        }
        let viewed = ScanPage::decode(&view).unwrap();
        for (entry, block) in viewed.blocks.iter().zip(&blocks) {
            let transactions: Vec<_> = stark::decode(block)
                .unwrap()
                .iter()
                .map(stark::protocol::scan::ScanTransaction::of)
                .collect();
            assert_eq!(
                postcard::to_allocvec(&entry.transactions).unwrap(),
                postcard::to_allocvec(&transactions).unwrap()
            );
            assert_eq!(
                (u64::from(entry.height), &entry.hash, entry.timestamp),
                (block.header.block_height, &block.header.hash, block.header.timestamp)
            );
        }

        // A damaged entry, and another block's under this one's hash.
        state.storage.put_raw(&key(2), vec![1, 2, 3]).unwrap();
        let other = state.storage.get_raw(&key(1)).unwrap().unwrap();
        state.storage.put_raw(&key(3), other).unwrap();
        assert_eq!(read("/scan2?from=1").await, first);
        assert_eq!(read("/scan?from=1").await, view);
        for height in 2..=3 {
            let kept = state.storage.get_raw(&key(height)).unwrap().unwrap();
            assert_eq!(postcard::from_bytes::<ScanBlock2>(&kept).unwrap().height, height as u32);
        }
    }

    /// Where the web wallet's WebAssembly test meets the node: see
    /// `crates/zoka-pq-wallet-wasm/tests/regtest-payment.mjs`.
    fn web_fixtures() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("crates/zoka-pq-wallet-wasm/tests/fixtures")
    }

    /// Step 1, by hand: three regtest blocks mined to the wallet of fixed
    /// words, their `/scan2` page and the blocks themselves.
    /// `cargo test --release --features quantic-pq --lib web_wallet_regtest_fixture -- --ignored`
    #[tokio::test]
    #[ignore = "writes the fixtures of the WebAssembly payment test"]
    async fn web_wallet_regtest_fixture() {
        let entropy = [77u8; 32];
        let phrase = bip39::Mnemonic::from_entropy_in(bip39::Language::English, &entropy)
            .unwrap()
            .to_string();
        let alice = Account::from_seed(&entropy, 3, 0).unwrap();
        let bob = Account::from_seed(&[78; 32], 3, 0).unwrap();
        let (_dir, state) = test_state();
        let mut blocks = Vec::new();
        for _ in 0..3 {
            blocks.push(super::super::stark_node::mine_once(&state, alice.address()).await.unwrap().0);
        }
        let public = public_router(state.clone());
        let response = get_from(&public, "/scan2?from=1&count=100", "GET").await;
        assert_eq!(response.status(), StatusCode::OK);
        let page = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let dir = web_fixtures();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("regtest-phrase.txt"), &phrase).unwrap();
        std::fs::write(dir.join("regtest-bob.txt"), bob.address().encode().unwrap()).unwrap();
        std::fs::write(dir.join("regtest-scan2.bin"), &page).unwrap();
        std::fs::write(dir.join("regtest-blocks.json"), serde_json::to_vec(&blocks).unwrap()).unwrap();
        // A payment of the run before was proved on another chain.
        let _ = std::fs::remove_file(dir.join("regtest-web-payment.bin"));
    }

    /// Step 3: the payment the WebAssembly proved (step 2) on that chain is
    /// taken by the public API, mined, and paid to Bob with its note.
    /// `cargo test --release --features quantic-pq --lib a_payment_proved_in_webassembly -- --ignored`
    #[tokio::test]
    #[ignore = "needs the fixtures and the payment of the WebAssembly test"]
    async fn a_payment_proved_in_webassembly_is_mined() {
        let dir = web_fixtures();
        let blocks: Vec<Block> =
            serde_json::from_slice(&std::fs::read(dir.join("regtest-blocks.json")).unwrap()).unwrap();
        let bytes = std::fs::read(dir.join("regtest-web-payment.bin"))
            .expect("run crates/zoka-pq-wallet-wasm/tests/regtest-payment.mjs first");
        let payment = Transaction::decode(&bytes).unwrap();
        let (_dir, state) = test_state();
        let app = router(state.clone());
        for block in &blocks {
            let response = post(&app, "/blocks", "application/json", serde_json::to_vec(block).unwrap()).await;
            assert_eq!(response.status(), StatusCode::ACCEPTED);
        }
        let public = public_router(state.clone());
        let response = post_from(&public, "/transactions", "application/octet-stream", bytes, "203.0.113.20").await;
        assert_eq!(response.status(), StatusCode::ACCEPTED, "{}", json(response).await);
        let alice = Account::from_seed(&[77; 32], 3, 0).unwrap();
        let (block, canonical) = super::super::stark_node::mine_once(&state, alice.address()).await.unwrap();
        assert!(canonical);
        assert_eq!(block.quantic_transactions.len(), 2, "the coinbase and the web payment");
        let bob = Account::from_seed(&[78; 32], 3, 0).unwrap();
        let (note, memo) = bob
            .receive(payment.statement.commitments[0], &payment.envelopes[0])
            .unwrap();
        assert_eq!(note.value, 7 * ATOMS);
        assert!(memo.starts_with(b"from the web"));
    }

    /// D11 of the mainnet sheet: a node with a treasury file shows its
    /// wallets and leaves out of the circulating supply only what they hold,
    /// read three blocks under the tip; before its first read, it says so.
    #[tokio::test]
    async fn a_published_treasury_is_shown_and_left_out_of_what_circulates() {
        use super::super::stark_treasury::{catch_up, Treasury, TreasuryCell, TREASURY_SCHEMA};
        let (_dir, mut state) = test_state();
        let team = Account::from_seed(&[65; 32], 3, 0).unwrap();
        let miner = Account::from_seed(&[66; 32], 3, 0).unwrap();
        assert_eq!(
            get_from(&public_router(state.clone()), "/treasury", "GET").await.status(),
            StatusCode::NOT_FOUND
        );
        let file = serde_json::json!({
            "schema": TREASURY_SCHEMA,
            "chain_id": state.profile.chain_id,
            "wallets": [{"label": "Development", "view_key": team.view_key().unwrap().encode()}],
        })
        .to_string();
        state.treasury = Some(TreasuryCell::new(Treasury::from_file(&file, state.profile).unwrap()));
        // Block 1 pays the premine to the team; another wallet mines five more.
        super::super::stark_node::mine_once(&state, team.address()).await.unwrap();
        for _ in 0..5 {
            super::super::stark_node::mine_once(&state, miner.address()).await.unwrap();
        }
        let public = public_router(state.clone());
        assert_eq!(
            get_from(&public, "/supply/circulating", "GET").await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let before = json(get_from(&public, "/supply", "GET").await).await;
        assert_eq!(before["treasury"], true);
        assert_eq!(before["circulating_atoms"], Value::Null);

        while !catch_up(&state).unwrap() {}
        let treasury = json(get_from(&public, "/treasury", "GET").await).await;
        assert_eq!(treasury["height"], 3, "three blocks under the tip");
        assert_eq!(treasury["scanning"], false);
        assert_eq!(treasury["held_atoms"], PREMINE);
        let wallet = &treasury["wallets"][0];
        assert_eq!(wallet["label"], "Development");
        assert_eq!(wallet["address"], team.address().encode().unwrap());
        assert_eq!(wallet["balance_atoms"], PREMINE);
        assert_eq!(wallet["recent"][0]["direction"], "in");
        // What circulates at block 3: the two blocks the other wallet mined.
        let circulating = subsidy(2) + subsidy(3);
        assert_eq!(treasury["circulating_atoms"], circulating);
        let supply = json(get_from(&public, "/supply", "GET").await).await;
        assert_eq!(supply["height"], 6);
        assert_eq!(supply["circulating_atoms"], circulating);
        assert_eq!(supply["circulating_height"], 3);
        let text = to_bytes(get_from(&public, "/supply/circulating", "GET").await.into_body(), 64)
            .await
            .unwrap();
        assert_eq!(std::str::from_utf8(&text).unwrap(), zka(circulating));
        // Reading again, with the chain as it was, changes nothing.
        assert!(catch_up(&state).unwrap());
        assert_eq!(state.treasury.as_ref().unwrap().seen().unwrap().height, 3);
    }

    #[tokio::test]
    async fn the_transaction_index_finds_a_payment_beyond_the_recent_blocks() {
        use super::super::stark_txindex::{self, catch_up, indexed_height};
        let (_dir, state) = test_state();
        let miner = Account::from_seed(&[67; 32], 3, 0).unwrap();
        for _ in 0..6 {
            super::super::stark_node::mine_once(&state, miner.address()).await.unwrap();
        }
        let second = state.storage.get_canonical_block_by_height(2).unwrap().unwrap();
        let txid = stark::decode(&second).unwrap()[0].txid();
        // Searching only the last block, without an index: not found.
        assert!(locate(&state, &txid, 1).unwrap().is_none());
        assert_eq!(indexed_height(&state.storage).unwrap(), None);

        while !catch_up(&state).unwrap() {}
        assert_eq!(indexed_height(&state.storage).unwrap(), Some(6));
        let (height, block) = locate(&state, &txid, 1).unwrap().unwrap();
        assert_eq!((height, block.header.hash.clone()), (2, second.header.hash.clone()));
        let public = public_router(state.clone());
        let found = json(get_from(&public, &format!("/transactions/{}", hex::encode(txid)), "GET").await).await;
        assert_eq!(found["status"], "confirmed");
        assert_eq!(found["height"], 2);
        assert_eq!(found["confirmations"], 5);

        // An entry that names a block without the id is never reported.
        let stray = [9u8; 32];
        state
            .storage
            .put_raw(&format!("quantic:stark:txindex:tx:{}", hex::encode(stray)), 3u32.to_le_bytes().to_vec())
            .unwrap();
        assert!(locate(&state, &stray, 720).unwrap().is_none());
        let missing = get_from(&public, &format!("/transactions/{}", hex::encode(stray)), "GET").await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let reason = String::from_utf8(to_bytes(missing.into_body(), 4096).await.unwrap().to_vec()).unwrap();
        assert!(reason.contains("transaction index (to block 6)"), "{reason}");

        // An id the index does not have costs no block it covers (bug bounty,
        // 29/12/2026): with this entry gone, block 2 is not read for it.
        let entry = format!("quantic:stark:txindex:tx:{}", hex::encode(txid));
        let kept = state.storage.get_raw(&entry).unwrap().unwrap();
        state.storage.write_raw_batch(&[], &[entry.as_str()]).unwrap();
        assert!(locate(&state, &txid, 720).unwrap().is_none());
        // A block above it is searched.
        super::super::stark_node::mine_once(&state, miner.address()).await.unwrap();
        let seventh = state.storage.get_canonical_block_by_height(7).unwrap().unwrap();
        let newest = stark::decode(&seventh).unwrap()[0].txid();
        assert_eq!(locate(&state, &newest, 720).unwrap().unwrap().0, 7);

        // The block it stopped at is no longer canonical: every recent block
        // is searched again, and it reads back and on.
        state
            .storage
            .put_raw(stark_txindex::CURSOR_KEY, br#"{"height":6,"hash":"another branch"}"#.to_vec())
            .unwrap();
        assert_eq!(locate(&state, &txid, 720).unwrap().unwrap().0, 2);
        state.storage.put_raw(&entry, kept).unwrap();
        super::super::stark_node::mine_once(&state, miner.address()).await.unwrap();
        while !catch_up(&state).unwrap() {}
        assert_eq!(indexed_height(&state.storage).unwrap(), Some(8));
        assert!(locate(&state, &txid, 1).unwrap().is_some());
    }

    /// Bug bounty (29/12/2026): the write permit was taken before the body
    /// was read, so two uploads that trickled kept every web wallet out.
    #[tokio::test]
    async fn uploads_that_never_end_do_not_hold_the_writers() {
        let (_dir, state) = test_state();
        let gate = PublicGate::new();
        let public = public_router_with(state.clone(), gate.clone());
        let mut stuck = Vec::new();
        for (uri, client) in [("/transactions", 1), ("/transactions", 2), ("/transactions", 3), ("/address", 4)] {
            let body = Body::from_stream(futures::stream::pending::<Result<Bytes, std::io::Error>>());
            let request = Request::builder()
                .method("POST")
                .uri(uri)
                .header("cf-connecting-ip", format!("198.51.100.{client}"))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(body)
                .unwrap();
            stuck.push(tokio::spawn(public.clone().oneshot(request)));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(stuck.iter().all(|upload| !upload.is_finished()));
        assert_eq!(gate.writes.available_permits(), PUBLIC_WRITERS);
        let bob = Account::from_seed(&[69; 32], 3, 0).unwrap().address();
        let record = serde_json::to_vec(&AddressRecord::new(&bob).unwrap()).unwrap();
        let started = std::time::Instant::now();
        let response = post_from(&public, "/address", "application/json", record, "203.0.113.7").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(started.elapsed() < PUBLIC_QUEUE);
        for upload in stuck {
            upload.abort();
        }

        // One with no declared length is cut at the endpoint's limit.
        let endless = Body::from_stream(futures::stream::repeat_with(|| {
            Ok::<_, std::io::Error>(Bytes::from_static(&[0u8; 1024]))
        }));
        let request = Request::builder()
            .method("POST")
            .uri("/address")
            .header("cf-connecting-ip", "203.0.113.8")
            .header(header::CONTENT_TYPE, "application/json")
            .body(endless)
            .unwrap();
        let response = public.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    }

    #[tokio::test]
    async fn the_mining_summary_gives_calculators_difficulty_hashrate_and_reward() {
        let (_dir, state) = test_state();
        let miner = Account::from_seed(&[68; 32], 3, 0).unwrap();
        let public = public_router(state.clone());
        // Two blocks: nothing measured yet, since block 2 opens the network.
        super::super::stark_node::mine_once(&state, miner.address()).await.unwrap();
        super::super::stark_node::mine_once(&state, miner.address()).await.unwrap();
        let early = json(get_from(&public, "/mining", "GET").await).await;
        assert_eq!((early["window_blocks"].clone(), early["network_hashrate_hps"].clone()), (0.into(), Value::Null));
        for _ in 0..2 {
            super::super::stark_node::mine_once(&state, miner.address()).await.unwrap();
        }
        let summary = json(get_from(&public, "/mining", "GET").await).await;
        assert_eq!(summary["height"], 4);
        assert_eq!(summary["window_blocks"], 2, "blocks 3 and 4");
        assert_eq!(summary["target_block_secs"], 120);
        assert_eq!(summary["block_reward_atoms"], subsidy(5));
        assert_eq!(summary["coinbase_maturity_blocks"], 2);
        assert!(summary["difficulty"].as_u64().unwrap() > 0);
        assert!(summary["network_hashrate_hps"].as_u64().unwrap() > 0);
        // Regtest is not RandomX: no XMRig algorithm to name.
        assert_eq!(summary["xmrig_algo"], Value::Null);
    }

    /// A mainnet rehearsal (no genesis in the binary yet) keeps checkpoints
    /// over its own block 1 only: before it has one it keeps none, and one
    /// signed over another block 1, or as the testnet signs, never holds.
    #[test]
    fn a_rehearsal_node_binds_checkpoints_to_its_own_block_one() {
        if Profile::MAINNET.genesis.is_some() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(RocksDbStorage::new(dir.path()).unwrap());
        let chain = Profile::MAINNET.chain_id;
        storage.put_raw(DB_MARKER, chain.as_bytes().to_vec()).unwrap();
        let mut state = NodeState::new(storage).unwrap();
        let key = crate::hybrid_signature::HybridSigningKey::from_parts(
            ed25519_dalek::SigningKey::from_bytes(&[41; 32]),
            &[42; 32],
        )
        .unwrap();
        state.authority = Some(AuthorityKeys::cosigned(
            checkpoint_authority::Cosigners::new(vec![key.verifying_key()], 1).unwrap(),
        ));
        let (own, other) = ("ab".repeat(32), "cd".repeat(32));
        let over = |genesis: Option<&str>| {
            SignedCheckpoint::cosign_on_genesis(&key, 0, chain, genesis, 5, &"ef".repeat(32))
        };

        assert_eq!(state.checkpoint_keys().unwrap().unwrap().genesis, None);
        let refused = state.accept_checkpoint(&over(Some(&own))).unwrap_err();
        assert!(refused.contains("genesis"), "{refused}");
        assert_eq!(state.latest_checkpoint().unwrap(), None);

        state.storage.set_block_hash_at_height(1, &own).unwrap();
        let keys = state.checkpoint_keys().unwrap().unwrap();
        assert_eq!(keys.genesis.as_deref(), Some(own.as_str()));
        assert!(state.accept_checkpoint(&over(Some(&other))).is_err());
        assert!(state.accept_checkpoint(&over(None)).is_err());
        assert_eq!(state.accept_checkpoint(&over(Some(&own))), Ok(Acceptance::Accepted));
        // The field itself stays as compiled: only its use adds the block 1.
        assert_eq!(state.authority.as_ref().unwrap().genesis, None);
    }

    /// The testnet and regtest sign no genesis: their keys come back as they
    /// are, whatever their block 1.
    #[test]
    fn other_chains_keep_their_keys_without_a_genesis() {
        let (_dir, mut state) = test_state();
        let key = crate::hybrid_signature::HybridSigningKey::from_parts(
            ed25519_dalek::SigningKey::from_bytes(&[43; 32]),
            &[44; 32],
        )
        .unwrap();
        state.authority = Some(AuthorityKeys::cosigned(
            checkpoint_authority::Cosigners::new(vec![key.verifying_key()], 1).unwrap(),
        ));
        state.storage.set_block_hash_at_height(1, &"ab".repeat(32)).unwrap();
        assert_eq!(state.checkpoint_keys().unwrap().unwrap().genesis, None);
        let checkpoint = SignedCheckpoint::cosign(&key, 0, CHAIN, 5, &"ef".repeat(32));
        assert_eq!(state.accept_checkpoint(&checkpoint), Ok(Acceptance::Accepted));
    }

    /// Bug bounty #17: a checkpoint accepted on a lighter branch the node
    /// already holds takes it there at once, to that branch's best block,
    /// so its miners get work again without waiting for one more block.
    #[test]
    fn a_checkpoint_on_a_held_side_branch_moves_the_node_as_it_is_accepted() {
        let (_dir, mut state) = test_state();
        let key = crate::hybrid_signature::HybridSigningKey::from_parts(
            ed25519_dalek::SigningKey::from_bytes(&[45; 32]),
            &[46; 32],
        )
        .unwrap();
        state.authority = Some(AuthorityKeys::cosigned(
            checkpoint_authority::Cosigners::new(vec![key.verifying_key()], 1).unwrap(),
        ));
        let alice = Account::from_seed(&[47; 32], 3, 0).unwrap().address();
        let mallory = Account::from_seed(&[48; 32], 3, 0).unwrap().address();
        let t0 = 1_700_000_000;
        let next = |parent: &Block, to: &Address, time: u64| {
            let block = stark::mine(&state.storage, Profile::REGTEST, parent, to, vec![], time).unwrap();
            let _ = apply_block(&state.storage, CHAIN, &block);
            block
        };
        let genesis = next(&Profile::REGTEST.genesis_parent(), &alice, t0);
        let two = next(&genesis, &alice, t0 + 120);
        // Mallory's branch, 3 to 6, is the node's; ours, 3 to 5, lighter, aside.
        let mut theirs = vec![two.clone()];
        for k in 1..=4 {
            let parent = theirs.last().unwrap().clone();
            theirs.push(next(&parent, &mallory, t0 + 120 + 120 * k));
        }
        let mut ours = vec![two];
        for k in 1..=3 {
            let parent = ours.last().unwrap().clone();
            ours.push(next(&parent, &alice, t0 + 121 + 120 * k));
        }
        assert_eq!(state.tip().unwrap().hash, theirs[4].header.hash);
        let checkpoint = SignedCheckpoint::cosign(&key, 0, CHAIN, 4, &ours[2].header.hash);
        assert_eq!(state.accept_checkpoint(&checkpoint), Ok(Acceptance::Accepted));
        assert_eq!(state.tip().unwrap().hash, ours[3].header.hash);
        assert!(state.follows(&checkpoint).unwrap());
        stark::template(&state.storage, Profile::REGTEST, &ours[3], &alice, vec![], t0 + 121 + 120 * 4)
            .unwrap();
    }
}

/// Prueba de la auditoría de disponibilidad (26/12/2026): cuánto tiene
/// tomado el gate del nodo un GET público sobre bloques grandes. Hasta la
/// 5.5.1 `/blocks/stats` lo tenía tomado mientras leía todos sus bloques.
#[cfg(test)]
mod aud_disponibilidad {
    use super::*;
    use axum::body::Body;
    use rand::RngCore;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    use tower::ServiceExt;

    /// Saves `count` synthetic blocks of 16 transactions of `tx_bytes`
    /// random bytes each, then times the public reads through
    /// `public_router` while a thread measures the longest wait for the
    /// node's gate. Returns what `/blocks/stats` took and that longest wait.
    async fn reads_over(count: u64, tx_bytes: usize, label: &str) -> (Duration, Duration) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(RocksDbStorage::new(dir.path()).unwrap());
        storage
            .put_raw(DB_MARKER, Profile::REGTEST.chain_id.as_bytes().to_vec())
            .unwrap();
        let state = NodeState::new(storage.clone()).unwrap();
        let mut parent = Profile::REGTEST.genesis_parent();
        let mut rng = rand::thread_rng();
        let t = Instant::now();
        for height in 1..=count {
            let mut block = parent.clone();
            block.header.block_height = height;
            block.header.prev_hash = parent.header.hash.clone();
            block.header.timestamp = 1_700_000_000 + 120 * height;
            block.header.hash = format!("{:064x}", 0xa0d0_0000u64 + height);
            block.quantic_transactions = (0..16)
                .map(|_| {
                    let mut tx = vec![0u8; tx_bytes];
                    rng.fill_bytes(&mut tx);
                    tx
                })
                .collect();
            storage.save_block(&block).unwrap();
            parent = block;
        }
        storage.set_chain_height(count).unwrap();
        eprintln!(
            "AUD API [{label}] {count} bloques sintéticos de {} KB guardados en {:?}",
            16 * tx_bytes / 1000,
            t.elapsed()
        );
        let app = public_router(state.clone());
        let mut stats = None;
        for uri in [
            format!("/blocks/stats?count={count}"),
            "/blocks/recent?count=25".to_string(),
            format!("/blocks/{count}/summary"),
            "/mining".to_string(),
            format!("/transactions/{}", "ab".repeat(32)),
        ] {
            let stop = Arc::new(AtomicBool::new(false));
            let probe = {
                let state = state.clone();
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut worst = Duration::ZERO;
                    while !stop.load(Ordering::Relaxed) {
                        let t = Instant::now();
                        drop(state.gate.lock().unwrap());
                        worst = worst.max(t.elapsed());
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    worst
                })
            };
            let t = Instant::now();
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(&uri)
                        .header("cf-connecting-ip", "198.51.100.7")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let took = t.elapsed();
            let body = axum::body::to_bytes(response.into_body(), 1 << 24).await.unwrap();
            stop.store(true, Ordering::Relaxed);
            let worst = probe.join().unwrap();
            eprintln!(
                "AUD API [{label}] {uri}: {status} en {took:?} ({} bytes); el gate del nodo estuvo tomado hasta {worst:?} seguidos",
                body.len()
            );
            if uri.starts_with("/blocks/stats") {
                assert_eq!(status, StatusCode::OK);
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["blocks"].as_array().unwrap().len() as u64, count);
                stats = Some((took, worst));
            }
        }
        // What a P2P GET_BLOCK does under the gate (stark_net::handle_request).
        let t = Instant::now();
        let block = storage.get_canonical_block_by_height(count).unwrap().unwrap();
        let read = t.elapsed();
        let json = serde_json::to_vec(&block).unwrap();
        eprintln!(
            "AUD P2P [{label}] GET_BLOCK bajo el gate: leer {read:?}, total con JSON {:?}, respuesta de {} KB",
            t.elapsed(),
            json.len() >> 10
        );
        stats.unwrap()
    }

    /// `/blocks/stats` over 24 full blocks: since the fix the gate is taken
    /// only to find each canonical block, never while one is read, so it
    /// stays taken a small part of the whole request (until 5.5.1, all of it).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn block_stats_release_the_gate_between_full_blocks() {
        let (took, worst) = reads_over(24, 800_000, "bloques llenos").await;
        assert!(worst * 3 < took, "the gate was held {worst:?} of {took:?}");
    }

    /// Control: the same reads over blocks of today's size.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn public_reads_small_blocks_control() {
        reads_over(40, 200, "bloques chicos").await;
    }
}
