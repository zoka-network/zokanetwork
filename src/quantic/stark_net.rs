//! Authenticated STARK-chain transport. The pinned ML-DSA server identity signs
//! this connection's TLS exporter, not a reusable greeting or an unbound nonce.
//! TLS must negotiate X25519MLKEM768. Only STARK v2 chains are served, each one
//! named in the descriptor and bound into the signed context.
//!
//! Peer exchange: a node announces only its own endpoint (the id must be the
//! connection's authenticated remote id) and answers `PEERS` with endpoints it
//! has itself dialed and authenticated. Neither makes a learned peer trusted:
//! blocks are validated locally whoever serves them.
//!
//! `HEAD` carries the height of the node's latest accepted checkpoint, so a
//! session fetches (`CHECKPOINT`) or offers (`SUBMIT_CHECKPOINT`) only when
//! the two sides differ. Each node verifies a checkpoint against its chain's
//! compiled authority before keeping it. With a k-of-n authority, `HEAD` also
//! carries a digest of the partial signatures the node holds: the side that
//! dialed offers its own (`SUBMIT_CHECKPOINT`) and takes the peer's
//! (`PARTIALS`), so they meet even at a node nobody can dial.
//!
//! Address directory (`stark_directory`): `GET_ADDRESS` asks for the record
//! of a short-address digest and `SUBMIT_ADDRESS` offers one, with a budget
//! per connection because each stamp costs a crypto worker to check.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use iroh::{
    endpoint::{presets::Preset, Connection, QuicTransportConfig, RecvStream, SendStream},
    Endpoint, EndpointAddr, EndpointId, SecretKey, TransportAddr,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};
use zeroize::Zeroizing;
use zoka_pq::{
    MlDsa65PublicKey, MlDsa65SecretKey, MlDsa65Signature, ML_DSA_65_PUBLIC_KEY_BYTES,
    ML_DSA_65_SIGNATURE_BYTES,
};

use super::{
    stark::{self, protocol::wallet::ShortAddress, Profile},
    stark_api::{NodeState, MAX_CHECKPOINT_BYTES},
    stark_directory::{self, AddressRecord, MAX_RECORD_BYTES, SUBMITS_PER_MINUTE},
};
use crate::{
    checkpoint_authority::{self, Acceptance, SignedCheckpoint},
    network::pq_tls::RequiredPostQuantumTls,
    state::chain::apply_block,
    types::{Block, BlockHeader},
};
use stark::protocol::{
    scan::{ScanPage2, MAX_SCAN_BLOCKS, MAX_SCAN_PAGE_BYTES},
    transaction::{Transaction, MAX_TRANSACTION_BYTES},
};

pub const ALPN: &[u8] = b"/zoka/quantic-stark/3";
pub const DESCRIPTOR_VERSION: u8 = 3;
pub const MAX_BLOCK_WIRE_BYTES: usize = 2 * stark::protocol::ledger::MAX_BLOCK_BYTES + 1024 * 1024;
const MAGIC: &[u8; 4] = b"ZQS3";
const AUTH_CONTEXT: &[u8] = b"zoka-quantic-stark-server-v3";
const EXPORTER_LABEL: &[u8] = b"EXPORTER-ZOKA-QUANTIC-STARK-v2";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// Block requests sent before their answers are read (see `fetch_and_import`).
const PIPELINE: usize = 16;
/// Over Tor (an endpoint with no IP socket, `docs/MODO-TOR.md`) building the
/// circuit to an onion alone can take longer than a whole direct handshake.
const TOR_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(90);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Inbound sessions. Each one holds at most one stream, and verification
/// work shares the node's two crypto permits whatever this number is.
const MAX_CONNECTIONS: usize = 64;
/// Inbound sessions one endpoint may hold at once. An honest node keeps one
/// with each peer, two while a probe or a one-off tool overlaps it. Until
/// 5.5.1 the [`MAX_CONNECTIONS`] were for anyone, and a single endpoint took
/// them all and kept them with `PEERS`, so nobody else got in (bug bounty
/// ZQ-07b, 26/12/2026).
const MAX_SESSIONS_PER_ENDPOINT: usize = 4;
/// Inbound sessions from one direct IP address (IPv6 by its /64), whatever
/// endpoints it uses: room for several nodes behind one NAT, or phones behind
/// a carrier's. A connection through a relay or Tor shows no address of the
/// peer, only its endpoint, which [`MAX_SESSIONS_PER_ENDPOINT`] bounds.
const MAX_SESSIONS_PER_IP: usize = 16;
/// How long a request body has to arrive once its header did, plus a second
/// for every [`MIN_BODY_RATE`] bytes it announced, and never more than
/// [`REQUEST_TIMEOUT`]. A body is read before the request takes a crypto
/// permit: until 5.5.1 the permit came first, and two connections that sent a
/// header and kept back the last byte of an 8-byte body held both of the
/// node's permits for two minutes at a time, renewed on the same connection,
/// so handshakes, sync, mining and the local API all waited on them
/// (bug bounty ZQ-07, 26/12/2026).
const BODY_TIMEOUT: Duration = Duration::from_secs(10);
/// The slowest upload a body may take on average, in bytes a second (64
/// kbit/s: a phone with a weak signal, or a poor Tor circuit): a payment of
/// 0.8 MB is given 110 s, a full block the whole [`REQUEST_TIMEOUT`]. From
/// 5.6.0 to 5.6.3 it was four times this and a payment had 33 s; on 29/12/2026
/// a phone in South America, 340 ms from the seeds, took 13, 30 and over 33 s
/// to send three, and the last one was cut off. A longer wait gives an
/// attacker nothing: a body holds no permit and pays for its memory as it
/// arrives, and one announced as a block already had the 120 s.
const MIN_BODY_RATE: usize = 8 * 1024;
/// Bodies up to this size are read on the spot: every session together holds
/// at most [`MAX_CONNECTIONS`] of them.
const SMALL_BODY_BYTES: usize = 64 * 1024;
/// Memory for the larger bodies being received, across every inbound session,
/// in KiB: two of the largest blocks, what two crypto permits let in before.
/// A body pays for its memory as its bytes arrive, so a sender that announces
/// a large body and then stalls holds only what it sent.
const BODY_BUDGET_KIB: usize = 2 * MAX_BLOCK_WIRE_BYTES / 1024;
/// Handshake signatures made at once, on permits of their own: a new peer is
/// never kept waiting behind the requests of the peers already in session.
const HANDSHAKE_SIGNERS: usize = 2;
const HEAD: u8 = 1;
const GET_BLOCK: u8 = 2;
const SUBMIT_BLOCK: u8 = 3;
const SUBMIT_TX: u8 = 4;
const GET_HASH: u8 = 5;
const PEERS: u8 = 6;
const ANNOUNCE: u8 = 7;
const CHECKPOINT: u8 = 8;
const SUBMIT_CHECKPOINT: u8 = 9;
const GET_ADDRESS: u8 = 10;
const SUBMIT_ADDRESS: u8 = 11;
/// A page of the chain for a light wallet (`ScanPage2`): `from` and `count`,
/// big-endian `u32`s. Older nodes close the connection on it.
const SCAN_PAGE: u8 = 12;
/// The txids in the peer's mempool, 32 bytes each, at most
/// [`MAX_MEMPOOL_IDS`]. Older nodes close the connection on it: ask only a
/// peer whose [`Head`] says `mempool`.
const MEMPOOL: u8 = 13;
/// One mempool transaction by its txid (32 bytes); empty once it is gone.
/// Same rule as [`MEMPOOL`].
const GET_TX: u8 = 14;
/// The partial signatures of a k-of-n checkpoint authority the peer holds,
/// a JSON list of at most `MAX_PARTIALS`. Older nodes close the connection
/// on it: ask only a peer whose [`Head`] has `partials`.
const PARTIALS: u8 = 15;
const MAX_PARTIALS_RESPONSE_BYTES: usize =
    checkpoint_authority::MAX_PARTIALS * MAX_CHECKPOINT_BYTES;
/// Txids answered per `MEMPOOL` request: a block holds far fewer payments.
pub const MAX_MEMPOOL_IDS: usize = 256;
const MAX_ERROR_BYTES: usize = 2048;
const MAX_ANNOUNCE_BYTES: usize = 4096;
/// Endpoints answered per `PEERS` request.
pub const MAX_SHARED_PEERS: usize = 16;
const MAX_PEERS_RESPONSE_BYTES: usize = MAX_SHARED_PEERS * MAX_ANNOUNCE_BYTES;
/// One `PEERS` answer per connection and interval; earlier repeats get `[]`.
const PEERS_INTERVAL: Duration = Duration::from_secs(60);
/// Per-connection `SUBMIT_BLOCK` limit (pull uses `GET_BLOCK`, not this).
const BLOCK_SUBMITS_PER_MINUTE: u32 = 60;
/// Transport addresses a descriptor may carry.
const MAX_ADDRESSES: usize = 8;
const KEY_ID_CONTEXT: &str = "ZOKA STARK ML-DSA key id v2";

fn err(value: impl std::fmt::Display) -> String {
    value.to_string()
}

/// The 32-byte pin of an ML-DSA-65 public key. The server sends the key
/// itself during the handshake; a descriptor only has to name it.
pub fn key_id(public: &[u8]) -> String {
    hex::encode(blake3::derive_key(KEY_ID_CONTEXT, public))
}

/// Store this descriptor through an authenticated channel. Receiving a key
/// from an untrusted peer is not a substitute for pinning its expected identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeDescriptor {
    pub version: u8,
    pub chain_id: String,
    pub endpoint_addr: EndpointAddr,
    /// [`key_id`] of the server's ML-DSA-65 public key.
    pub ml_dsa_key_id: String,
}
impl NodeDescriptor {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != DESCRIPTOR_VERSION || Profile::for_chain(&self.chain_id).is_none() {
            return Err("STARK descriptor network/version".into());
        }
        let pin = hex::decode(&self.ml_dsa_key_id).map_err(err)?;
        if pin.len() != 32 || self.ml_dsa_key_id != hex::encode(&pin) {
            return Err("STARK descriptor ML-DSA key id".into());
        }
        // IP, relay or a dialable address of the stream transport (the
        // `.onion:port` of a Tor seed); no other custom transport.
        let addresses = &self.endpoint_addr.addrs;
        if addresses.len() > MAX_ADDRESSES
            || addresses.iter().any(|a| match a {
                TransportAddr::Ip(_) | TransportAddr::Relay(_) => false,
                TransportAddr::Custom(custom) => {
                    crate::network::stream_transport::dial_target(custom).is_none()
                }
                _ => true,
            })
        {
            return Err("STARK descriptor addresses".into());
        }
        Ok(())
    }
}

/// The peers a node in Tor mode can reach, those with a stream address (an
/// onion), each keeping only that: iroh would otherwise weigh IP paths an
/// endpoint without sockets cannot use against the one it has.
pub fn over_tor(peers: Vec<NodeDescriptor>) -> Vec<NodeDescriptor> {
    peers
        .into_iter()
        .filter_map(|mut peer| {
            let streams: Vec<_> = peer
                .endpoint_addr
                .addrs
                .iter()
                .filter(|a| {
                    matches!(a, TransportAddr::Custom(c)
                        if crate::network::stream_transport::dial_target(c).is_some())
                })
                .cloned()
                .collect();
            if streams.is_empty() {
                return None;
            }
            peer.endpoint_addr = EndpointAddr::new(peer.endpoint_addr.id).with_addrs(streams);
            Some(peer)
        })
        .collect()
}

/// Root seed persistence belongs to the caller's encrypted key store.
/// Separate KDF domains prevent reuse of an ML-DSA seed as an Ed25519 seed.
#[derive(Clone)]
pub struct ServerIdentity {
    transport: SecretKey,
    signature: Arc<MlDsa65SecretKey>,
}
impl ServerIdentity {
    pub fn from_seed(seed: &[u8; 32]) -> Result<Self, String> {
        let classical =
            Zeroizing::new(blake3::derive_key("ZOKA STARK transport identity v2", seed));
        let post_quantum =
            Zeroizing::new(blake3::derive_key("ZOKA STARK ML-DSA identity v2", seed));
        Ok(Self {
            transport: SecretKey::from_bytes(&classical),
            signature: Arc::new(MlDsa65SecretKey::from_seed(post_quantum.as_ref()).map_err(err)?),
        })
    }
    pub fn public_key(&self) -> Vec<u8> {
        self.signature.public_key().to_bytes().to_vec()
    }
    pub fn endpoint_id(&self) -> EndpointId {
        self.transport.public()
    }
    pub fn key_id(&self) -> String {
        key_id(&self.public_key())
    }
}

/// What the inbound sessions past their TLS handshake hold, by endpoint and
/// by direct IP (bug bounty ZQ-07b, 26/12/2026). Checked once TLS has shown
/// both: an address a sender only claims cannot use up somebody else's room.
#[derive(Default)]
struct Slots(std::sync::Mutex<std::collections::BTreeMap<SlotKey, usize>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SlotKey {
    Endpoint(EndpointId),
    Ip(std::net::IpAddr),
}

/// One session's place in [`Slots`], given back when it ends.
struct Slot {
    slots: Arc<Slots>,
    keys: Vec<SlotKey>,
}

/// IPv4 as it is; IPv6, also an IPv4-mapped one, by its /64: one machine
/// usually has the whole /64.
fn ip_group(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip.to_canonical() {
        std::net::IpAddr::V6(v6) => {
            let s = v6.segments();
            std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0).into()
        }
        v4 => v4,
    }
}

impl Slots {
    /// A place for one more session of `endpoint`, from `ip` when it came
    /// directly; None while either already holds its share. Loopback has no
    /// share of its own: it is this machine's own tools, never a remote peer.
    fn take(self: &Arc<Self>, endpoint: EndpointId, ip: Option<std::net::IpAddr>) -> Option<Slot> {
        let mut wanted = vec![(SlotKey::Endpoint(endpoint), MAX_SESSIONS_PER_ENDPOINT)];
        if let Some(ip) = ip.filter(|ip| !ip.to_canonical().is_loopback()) {
            wanted.push((SlotKey::Ip(ip_group(ip)), MAX_SESSIONS_PER_IP));
        }
        let mut held = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if wanted
            .iter()
            .any(|(key, share)| held.get(key).is_some_and(|n| n >= share))
        {
            return None;
        }
        for (key, _) in &wanted {
            *held.entry(*key).or_insert(0) += 1;
        }
        Some(Slot {
            slots: self.clone(),
            keys: wanted.into_iter().map(|(key, _)| key).collect(),
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut held = self.slots.0.lock().unwrap_or_else(|p| p.into_inner());
        for key in &self.keys {
            if let Some(n) = held.get_mut(key) {
                *n -= 1;
                if *n == 0 {
                    held.remove(key);
                }
            }
        }
    }
}

fn transport_config() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(1u32.into())
        .max_concurrent_uni_streams(0u32.into())
        .stream_receive_window((1024 * 1024u32).into())
        .receive_window((2 * 1024 * 1024u32).into())
        .send_window(2 * 1024 * 1024)
        .max_idle_timeout(Some(
            Duration::from_secs(125)
                .try_into()
                .expect("bounded idle timeout"),
        ))
        .build()
}

fn auth_message(
    connection: &Connection,
    chain_id: &str,
    server: EndpointId,
    client: EndpointId,
    public: &[u8],
) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut context = Vec::new();
    context.extend_from_slice(ALPN);
    context.push(0);
    context.extend_from_slice(chain_id.as_bytes());
    context.push(0);
    context.extend_from_slice(server.as_bytes());
    context.extend_from_slice(client.as_bytes());
    context.extend_from_slice(public);
    let mut exporter = Zeroizing::new([0u8; 64]);
    connection
        .export_keying_material(exporter.as_mut(), EXPORTER_LABEL, &context)
        .map_err(|error| format!("TLS exporter failed: {error:?}"))?;
    let mut message = Zeroizing::new(b"server\0".to_vec());
    message.extend_from_slice(&context);
    message.extend_from_slice(exporter.as_ref());
    Ok(message)
}

pub struct Server {
    pub endpoint: Endpoint,
    pub descriptor: NodeDescriptor,
    task: JoinHandle<()>,
}
impl Server {
    pub async fn close(&self) {
        self.endpoint.close().await;
        self.task.abort();
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn serve(
    state: NodeState,
    identity: ServerIdentity,
    preset: impl Preset,
) -> Result<Server, String> {
    serve_bound(state, identity, preset, None).await
}

/// [`serve`] with the UDP socket of `bind`'s family on that address: a fixed
/// port a seed with a public IP lists in the manifest, so nodes reach it
/// directly, without address lookup or relays.
pub async fn serve_bound(
    state: NodeState,
    identity: ServerIdentity,
    preset: impl Preset,
    bind: Option<std::net::SocketAddr>,
) -> Result<Server, String> {
    let mut builder = Endpoint::builder(RequiredPostQuantumTls(preset))
        .secret_key(identity.transport.clone())
        .transport_config(transport_config())
        .alpns(vec![ALPN.to_vec()]);
    if let Some(address) = bind {
        builder = builder.bind_addr(address).map_err(err)?;
    }
    let endpoint = builder.bind().await.map_err(err)?;
    let descriptor = NodeDescriptor {
        version: DESCRIPTOR_VERSION,
        chain_id: state.profile.chain_id.into(),
        endpoint_addr: endpoint.addr(),
        ml_dsa_key_id: identity.key_id(),
    };
    let listener = endpoint.clone();
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let budget = Arc::new(Semaphore::new(BODY_BUDGET_KIB));
    let signers = Arc::new(Semaphore::new(HANDSHAKE_SIGNERS));
    let slots = Arc::new(Slots::default());
    let task = tokio::spawn(async move {
        while let Some(incoming) = listener.accept().await {
            let Ok(permit) = connections.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let state = state.clone();
            let identity = identity.clone();
            let server_id = listener.id();
            let budget = budget.clone();
            let signers = signers.clone();
            let slots = slots.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let _inbound = state.peers.inbound();
                // A node in Tor mode arrives on the stream transport, whose
                // circuit adds seconds to every round trip.
                let (limit, ip) = match incoming.remote_addr() {
                    iroh::endpoint::IncomingAddr::Custom(_) => (TOR_HANDSHAKE_TIMEOUT, None),
                    iroh::endpoint::IncomingAddr::Ip(address) => {
                        (HANDSHAKE_TIMEOUT, Some(address.ip()))
                    }
                    _ => (HANDSHAKE_TIMEOUT, None),
                };
                let connected = tokio::time::timeout(limit, async {
                    let connection = incoming.await.map_err(err)?;
                    // Before the ML-DSA signature, the costly part of the
                    // handshake: a peer over its share gets nothing signed.
                    let Some(slot) = slots.take(connection.remote_id(), ip) else {
                        connection.close(2u32.into(), b"too many STARK sessions from this peer");
                        return Err("STARK sessions per peer".into());
                    };
                    let (send, recv) =
                        authenticate_server(&connection, server_id, &identity, &state, &signers)
                            .await?;
                    Ok::<_, String>((connection, send, recv, slot))
                })
                .await;
                if let Ok(Ok((connection, send, recv, _slot))) = connected {
                    // Named while the session lasts: GET /peers lists it.
                    let _session = state.peers.inbound_session(connection.remote_id());
                    let _ = serve_requests(&connection, send, recv, state, &budget).await;
                    connection.close(0u32.into(), b"STARK session ended");
                }
            });
        }
    });
    Ok(Server {
        endpoint,
        descriptor,
        task,
    })
}

/// `signers` are the server's own handshake permits, not the node's crypto
/// permits that requests take (bug bounty ZQ-07, 26/12/2026).
async fn authenticate_server(
    connection: &Connection,
    server: EndpointId,
    identity: &ServerIdentity,
    state: &NodeState,
    signers: &Arc<Semaphore>,
) -> Result<(SendStream, RecvStream), String> {
    let (mut send, mut recv) = connection.accept_bi().await.map_err(err)?;
    let mut magic = [0u8; 4];
    recv.read_exact(&mut magic).await.map_err(err)?;
    if &magic != MAGIC {
        return Err("STARK handshake version".into());
    }
    let public = identity.public_key();
    let message = auth_message(
        connection,
        state.profile.chain_id,
        server,
        connection.remote_id(),
        &public,
    )?;
    let key = identity.signature.clone();
    let permit = signers.clone().acquire_owned().await.map_err(err)?;
    let signature = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        key.sign(message.as_ref(), AUTH_CONTEXT)
            .map(|sig| sig.to_bytes().to_vec())
            .map_err(err)
    })
    .await
    .map_err(err)??;
    send.write_all(&public).await.map_err(err)?;
    send.write_all(&signature).await.map_err(err)?;
    Ok((send, recv))
}

fn request_limit(tag: u8) -> Result<usize, String> {
    match tag {
        HEAD | PEERS | CHECKPOINT | MEMPOOL | PARTIALS => Ok(0),
        GET_BLOCK | GET_HASH | SCAN_PAGE => Ok(8),
        GET_TX => Ok(32),
        SUBMIT_BLOCK => Ok(MAX_BLOCK_WIRE_BYTES),
        SUBMIT_TX => Ok(MAX_TRANSACTION_BYTES),
        ANNOUNCE => Ok(MAX_ANNOUNCE_BYTES),
        SUBMIT_CHECKPOINT => Ok(MAX_CHECKPOINT_BYTES),
        GET_ADDRESS => Ok(32),
        SUBMIT_ADDRESS => Ok(MAX_RECORD_BYTES),
        _ => Err("unknown STARK request".into()),
    }
}

async fn read_request_header(recv: &mut RecvStream) -> Result<(u8, usize), String> {
    let mut header = [0u8; 5];
    recv.read_exact(&mut header).await.map_err(err)?;
    let tag = header[0];
    let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    if len > request_limit(tag)?
        || (matches!(tag, GET_BLOCK | GET_HASH | SCAN_PAGE) && len != 8)
        || (matches!(tag, GET_ADDRESS | GET_TX) && len != 32)
    {
        return Err("STARK request length".into());
    }
    Ok((tag, len))
}

/// A request body, and its share of the body budget while it lives.
struct Body {
    bytes: Vec<u8>,
    _budget: Option<OwnedSemaphorePermit>,
}

/// How long a body of `len` bytes may take to arrive (see [`BODY_TIMEOUT`]).
fn body_deadline(len: usize) -> Duration {
    (BODY_TIMEOUT + Duration::from_secs((len / MIN_BODY_RATE) as u64)).min(REQUEST_TIMEOUT)
}

/// The `len` bytes of a request body, read before the request takes any
/// crypto permit or the gate (bug bounty ZQ-07, 26/12/2026). A sender that
/// does not deliver within [`body_deadline`] loses the connection. A body
/// larger than [`SMALL_BODY_BYTES`] takes its memory from `budget` as it grows,
/// so the bytes held at once stay bounded whatever was announced; time spent
/// waiting for that memory is not charged to the sender.
async fn read_body(
    recv: &mut RecvStream,
    len: usize,
    budget: &Arc<Semaphore>,
) -> Result<Body, String> {
    let slow = || "STARK request body too slow".to_string();
    let mut deadline = tokio::time::Instant::now() + body_deadline(len);
    if len <= SMALL_BODY_BYTES {
        let mut bytes = vec![0; len];
        tokio::time::timeout_at(deadline, recv.read_exact(&mut bytes))
            .await
            .map_err(|_| slow())?
            .map_err(err)?;
        return Ok(Body {
            bytes,
            _budget: None,
        });
    }
    let mut bytes = Vec::new();
    let mut held: Option<OwnedSemaphorePermit> = None;
    while bytes.len() < len {
        // Doubles from SMALL_BODY_BYTES, never past `len`.
        let grow = bytes.len().max(SMALL_BODY_BYTES).min(len - bytes.len());
        let waiting = tokio::time::Instant::now();
        let kib = u32::try_from(grow.div_ceil(1024)).map_err(err)?;
        let permit = budget.clone().acquire_many_owned(kib).await.map_err(err)?;
        deadline += waiting.elapsed();
        match &mut held {
            Some(held) => held.merge(permit),
            None => held = Some(permit),
        }
        let start = bytes.len();
        bytes.reserve_exact(grow);
        bytes.resize(start + grow, 0);
        tokio::time::timeout_at(deadline, recv.read_exact(&mut bytes[start..]))
            .await
            .map_err(|_| slow())?
            .map_err(err)?;
    }
    Ok(Body {
        bytes,
        _budget: held,
    })
}

async fn write_response(
    send: &mut SendStream,
    response: Result<Vec<u8>, String>,
) -> Result<(), String> {
    let (status, bytes) = match response {
        Ok(bytes) if bytes.len() <= MAX_BLOCK_WIRE_BYTES => (0u8, bytes),
        Ok(_) => (1, b"STARK response size limit".to_vec()),
        Err(reason) => (
            1,
            reason
                .into_bytes()
                .into_iter()
                .take(MAX_ERROR_BYTES)
                .collect(),
        ),
    };
    send.write_all(&[status]).await.map_err(err)?;
    send.write_all(&(bytes.len() as u32).to_be_bytes())
        .await
        .map_err(err)?;
    send.write_all(&bytes).await.map_err(err)
}

/// Peer-exchange and directory limits of one inbound connection.
#[derive(Default)]
struct Exchange {
    announced: bool,
    answered: Option<Instant>,
    /// Start of the current minute and the records submitted in it.
    submitted: Option<(Instant, u32)>,
    /// Start of the current minute and the blocks pushed in it.
    blocks: Option<(Instant, u32)>,
}

impl Exchange {
    /// Count one `SUBMIT_ADDRESS`, if this minute's budget has room.
    fn submit_allowed(&mut self) -> bool {
        let now = Instant::now();
        let (start, count) = match self.submitted {
            Some((start, count)) if now.duration_since(start) < Duration::from_secs(60) => {
                (start, count)
            }
            _ => (now, 0),
        };
        let allowed = count < SUBMITS_PER_MINUTE;
        self.submitted = Some((start, count + u32::from(allowed)));
        allowed
    }

    /// Count one `SUBMIT_BLOCK`, if this minute's budget has room.
    fn block_submit_allowed(&mut self) -> bool {
        let now = Instant::now();
        let (start, count) = match self.blocks {
            Some((start, count)) if now.duration_since(start) < Duration::from_secs(60) => {
                (start, count)
            }
            _ => (now, 0),
        };
        let allowed = count < BLOCK_SUBMITS_PER_MINUTE;
        self.blocks = Some((start, count + u32::from(allowed)));
        allowed
    }
}

/// The stored record of a short-address digest, or an empty answer. A point
/// read: no crypto permit and no gate.
fn address_answer(state: &NodeState, digest: [u8; 32]) -> Result<Vec<u8>, String> {
    let short = ShortAddress {
        network: state.profile.network,
        digest,
    };
    match stark_directory::lookup(&state.storage, &short).map_err(err)? {
        Some((_, record)) => serde_json::to_vec(&record).map_err(err),
        None => Ok(Vec::new()),
    }
}

/// Caller holds a crypto permit; the directory has its own lock.
fn accept_address(state: &NodeState, body: &[u8]) -> Result<Vec<u8>, String> {
    let record: AddressRecord = serde_json::from_slice(body).map_err(err)?;
    let (_, new) = state
        .directory
        .store(&state.storage, state.profile.network, &record)
        .map_err(err)?;
    Ok(if new { b"accepted".to_vec() } else { b"known".to_vec() })
}

/// Cheap and bounded: answered without a crypto permit or the state gate.
fn peer_request(
    state: &NodeState,
    remote: EndpointId,
    tag: u8,
    body: &[u8],
    exchange: &mut Exchange,
) -> Result<Vec<u8>, String> {
    if tag == ANNOUNCE {
        if std::mem::replace(&mut exchange.announced, true) {
            return Err("one STARK announce per connection".into());
        }
        let descriptor: NodeDescriptor = serde_json::from_slice(body).map_err(err)?;
        descriptor.validate()?;
        if descriptor.chain_id != state.profile.chain_id {
            return Err("STARK announce for another chain".into());
        }
        if descriptor.endpoint_addr.id != remote {
            return Err("STARK announce must name the announcing endpoint".into());
        }
        state.peers.book().learn(descriptor);
        return Ok(Vec::new());
    }
    let fresh = exchange
        .answered
        .is_none_or(|at| at.elapsed() >= PEERS_INTERVAL);
    let peers = if fresh {
        exchange.answered = Some(Instant::now());
        state
            .peers
            .book()
            .share(MAX_SHARED_PEERS, super::now_secs())
    } else {
        Vec::new()
    };
    serde_json::to_vec(&peers).map_err(err)
}

async fn serve_requests(
    connection: &Connection,
    mut send: SendStream,
    mut recv: RecvStream,
    state: NodeState,
    budget: &Arc<Semaphore>,
) -> Result<(), String> {
    let mut exchange = Exchange::default();
    // A session lives on requests for the chain. `PEERS` and `ANNOUNCE` are
    // answered from the peer table alone, and until 5.5.1 a `PEERS` every
    // minute kept a session, and its slot, for ever (bug bounty ZQ-07b,
    // 26/12/2026): they no longer keep it open. An honest session asks HEAD
    // every cycle, every few seconds.
    let mut kept = tokio::time::Instant::now();
    loop {
        let header =
            tokio::time::timeout_at(kept + REQUEST_TIMEOUT, read_request_header(&mut recv)).await;
        let (tag, len) = match header {
            Ok(Ok(header)) => header,
            Ok(Err(_)) => {
                connection.close(1u32.into(), b"invalid STARK request");
                return Err("STARK request ended".into());
            }
            Err(_) => {
                connection.close(0u32.into(), b"STARK session idle");
                return Err("STARK session idle".into());
            }
        };
        if !matches!(tag, PEERS | ANNOUNCE) {
            kept = tokio::time::Instant::now();
        }
        let request = async {
            // The whole body first, whatever the request: only then may it
            // wait for a crypto permit (bug bounty ZQ-07, 26/12/2026).
            let body = read_body(&mut recv, len, budget).await?;
            if matches!(tag, PEERS | ANNOUNCE) {
                let response =
                    peer_request(&state, connection.remote_id(), tag, &body.bytes, &mut exchange);
                return write_response(&mut send, response).await;
            }
            if tag == MEMPOOL {
                // 32 bytes a payment, read under the mempool's lock, and
                // asked before every payment a peer uploads: it never waits
                // for a crypto worker behind the proofs being checked.
                return write_response(&mut send, mempool_answer(&state)).await;
            }
            if tag == GET_ADDRESS {
                let digest: [u8; 32] = body.bytes.as_slice().try_into().map_err(err)?;
                let shared = state.clone();
                let response = tokio::task::spawn_blocking(move || address_answer(&shared, digest))
                    .await
                    .map_err(err)?;
                return write_response(&mut send, response).await;
            }
            if tag == SCAN_PAGE {
                let from = u32::from_be_bytes(body.bytes[..4].try_into().map_err(err)?);
                let count = u32::from_be_bytes(body.bytes[4..].try_into().map_err(err)?);
                let shared = state.clone();
                let permit = shared.work.clone().acquire_owned().await.map_err(err)?;
                // `page2` takes the gate itself, so this is not `handle_request`.
                let response = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let (page, _) = super::stark_api::page2(&shared, Some(from), Some(count))?;
                    page.encode().map_err(err)
                })
                .await
                .map_err(err)?;
                return write_response(&mut send, response).await;
            }
            if tag == SUBMIT_ADDRESS {
                if !exchange.submit_allowed() {
                    let limit = format!(
                        "STARK address submissions are limited to {SUBMITS_PER_MINUTE} per minute"
                    );
                    return write_response(&mut send, Err(limit)).await;
                }
                let shared = state.clone();
                let permit = shared.work.clone().acquire_owned().await.map_err(err)?;
                let response = tokio::task::spawn_blocking(move || {
                    let (_permit, body) = (permit, body);
                    accept_address(&shared, &body.bytes)
                })
                .await
                .map_err(err)?;
                return write_response(&mut send, response).await;
            }
            if tag == SUBMIT_BLOCK {
                if !exchange.block_submit_allowed() {
                    let limit = format!(
                        "STARK block submissions are limited to {BLOCK_SUBMITS_PER_MINUTE} per minute"
                    );
                    return write_response(&mut send, Err(limit)).await;
                }
                let shared = state.clone();
                let permit = shared.work.clone().acquire_owned().await.map_err(err)?;
                // Verify orphaned transfers outside `state.gate` after importing.
                let response = tokio::task::spawn_blocking(move || {
                    let (_permit, body) = (permit, body);
                    let block: Block = serde_json::from_slice(&body.bytes).map_err(err)?;
                    // A block whose body was refused is turned away before the
                    // gate (bug bounty 021, 26/12/2026).
                    if stark::refused_lately(shared.profile, &block) {
                        return Err(stark::REFUSED_LATELY.into());
                    }
                    let (reply, orphaned) = {
                        let _gate = shared.gate.lock().map_err(|_| "STARK state lock poisoned")?;
                        let (_, orphaned) = import_block_locked(&shared, &block)?;
                        (serde_json::to_vec(&head(&shared)?).map_err(err)?, orphaned)
                    };
                    super::stark_node::resurrect_transfers(&shared, orphaned);
                    Ok(reply)
                })
                .await
                .map_err(err)?;
                return write_response(&mut send, response).await;
            }
            if tag == SUBMIT_TX {
                let shared = state.clone();
                let permit = shared.work.clone().acquire_owned().await.map_err(err)?;
                // `admit` takes the gate itself, around the cheap checks only:
                // the proof is verified outside it (bug bounty #18/F5,
                // 26/12/2026), so this is not `handle_request`.
                let response = tokio::task::spawn_blocking(move || {
                    let (_permit, body) = (permit, body);
                    submit_tx_answer(&shared, &body.bytes)
                })
                .await
                .map_err(err)?;
                return write_response(&mut send, response).await;
            }
            let shared = state.clone();
            let permit = shared.work.clone().acquire_owned().await.map_err(err)?;
            // The permit and the body live in the blocking task, so cancelling
            // a timed-out network future cannot start more expensive
            // verifications, nor free the body's memory before it is done.
            let response = tokio::task::spawn_blocking(move || {
                let (_permit, body) = (permit, body);
                handle_request(&shared, tag, &body.bytes)
            })
            .await
            .map_err(err)?;
            write_response(&mut send, response).await
        };
        if tokio::time::timeout(REQUEST_TIMEOUT, request)
            .await
            .map_err(|_| "STARK request timeout")?
            .is_err()
        {
            connection.close(1u32.into(), b"invalid STARK request");
            return Err("STARK request ended".into());
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Head {
    pub chain_id: String,
    pub height: u64,
    pub hash: String,
    /// Height of the latest accepted checkpoint.
    #[serde(default)]
    pub checkpoint: Option<u64>,
    /// The node answers `MEMPOOL` and `GET_TX`. Older nodes leave it out (and
    /// close the connection on those requests); older clients ignore it.
    #[serde(default)]
    pub mempool: bool,
    /// Digest of the partial checkpoint signatures the node holds, which it
    /// serves on `PARTIALS`; None while it holds none. Older nodes leave it
    /// out (and close the connection on that request).
    #[serde(default)]
    pub partials: Option<String>,
}

/// The canonical tip's header: a payment's admission and the mempool's
/// revalidation build the ledger on it, which needs no block body.
fn tip(state: &NodeState) -> Result<BlockHeader, String> {
    if state.storage.get_chain_height().map_err(err)? == 0 {
        return Ok(state.profile.genesis_parent().header);
    }
    let hash = state.storage.get_last_block_hash().map_err(err)?;
    state
        .storage
        .get_block_header(&hash)
        .map_err(err)?
        .ok_or_else(|| "missing STARK tip".into())
}
/// Height and hash of the canonical tip, the ones `tip` gives, without
/// reading even its header: every peer asks HEAD several times a second.
/// Parsing the whole tip each time (JSON up to 5.4.0, ~26 MB when full) kept
/// every idle node at ~40 % of a core while a 13 MB block was the tip
/// (mainnet rehearsal, 15/12/2026).
pub(crate) fn tip_id(state: &NodeState) -> Result<(u64, String), String> {
    let height = state.storage.get_chain_height().map_err(err)?;
    if height == 0 {
        let parent = state.profile.genesis_parent();
        return Ok((parent.header.block_height, parent.header.hash));
    }
    Ok((height, state.storage.get_last_block_hash().map_err(err)?))
}
/// Caller holds the gate.
pub(crate) fn head(state: &NodeState) -> Result<Head, String> {
    let (height, hash) = tip_id(state)?;
    Ok(Head {
        chain_id: state.profile.chain_id.into(),
        height,
        hash,
        checkpoint: state.latest_checkpoint()?.map(|cp| cp.height),
        mempool: true,
        partials: state.partials_digest()?,
    })
}

/// The txids in this node's mempool, as `MEMPOOL` answers them.
fn mempool_answer(state: &NodeState) -> Result<Vec<u8>, String> {
    Ok(state
        .mempool
        .lock()
        .map_err(|_| "STARK mempool lock poisoned")?
        .txids(MAX_MEMPOOL_IDS)
        .concat())
}

/// What `SUBMIT_TX` answers: the payment's txid once it is in the mempool.
/// Caller holds a crypto permit and not the gate (`NodeState::admit`).
fn submit_tx_answer(state: &NodeState, body: &[u8]) -> Result<Vec<u8>, String> {
    let tx = Transaction::decode(body).map_err(err)?;
    let txid = tx.txid();
    state.admit(tx)?;
    Ok(txid.to_vec())
}

fn handle_request(state: &NodeState, tag: u8, body: &[u8]) -> Result<Vec<u8>, String> {
    let _gate = state.gate.lock().map_err(|_| "STARK state lock poisoned")?;
    match tag {
        HEAD => serde_json::to_vec(&head(state)?).map_err(err),
        GET_BLOCK => {
            let height =
                u64::from_be_bytes(body.try_into().map_err(|_| "STARK block height length")?);
            match state
                .storage
                .get_canonical_block_by_height(height)
                .map_err(err)?
            {
                Some(block) => serde_json::to_vec(&block).map_err(err),
                None => Ok(Vec::new()),
            }
        }
        GET_HASH => {
            let height =
                u64::from_be_bytes(body.try_into().map_err(|_| "STARK hash height length")?);
            if height == 0 {
                return Ok(state.profile.genesis_parent().header.hash.into_bytes());
            }
            Ok(state
                .storage
                .get_canonical_block_hash_at_height(height)
                .map_err(err)?
                .unwrap_or_default()
                .into_bytes())
        }
        MEMPOOL => mempool_answer(state),
        GET_TX => {
            let txid: [u8; 32] = body.try_into().map_err(|_| "STARK txid length")?;
            match state
                .mempool
                .lock()
                .map_err(|_| "STARK mempool lock poisoned")?
                .get(&txid)
            {
                Some(tx) => tx.encode().map_err(err),
                None => Ok(Vec::new()),
            }
        }
        SUBMIT_BLOCK => {
            let block: Block = serde_json::from_slice(body).map_err(err)?;
            import_block_locked(state, &block)?;
            serde_json::to_vec(&head(state)?).map_err(err)
        }
        CHECKPOINT => serde_json::to_vec(&state.latest_checkpoint()?).map_err(err),
        PARTIALS => serde_json::to_vec(&state.partial_checkpoints()?).map_err(err),
        SUBMIT_CHECKPOINT => {
            let checkpoint: SignedCheckpoint = serde_json::from_slice(body).map_err(err)?;
            Ok(match state.accept_checkpoint(&checkpoint)? {
                Acceptance::Accepted => b"accepted".to_vec(),
                Acceptance::AlreadyKnown => b"known".to_vec(),
                Acceptance::Partial => b"partial".to_vec(),
            })
        }
        _ => Err("unknown STARK request".into()),
    }
}

/// Caller holds the shared mutation gate. A validated side branch is persisted
/// even when it has not yet accumulated more work than the current tip.
/// Returns `(fresh, orphaned_transfers)` so the caller can re-admit orphaned
/// transfers after releasing the gate.
fn import_block_locked(
    state: &NodeState,
    block: &Block,
) -> Result<(bool, Vec<Transaction>), String> {
    use crate::state::chain::ChainError;
    let (_, previous) = tip_id(state)?;
    let fresh = match apply_block(&state.storage, state.profile.chain_id, block) {
        Ok(_) | Err(ChainError::SideBranchNotHeavier { .. }) => true,
        Err(ChainError::BlockAlreadyKnown(_)) => false,
        Err(error) => return Err(err(error)),
    };
    let mut orphaned = Vec::new();
    if tip_id(state)?.1 != previous {
        let new_tip = tip(state)?;
        let ledger = stark::branch(&state.storage, state.profile, &new_tip)?;
        state
            .mempool
            .lock()
            .map_err(|_| "STARK mempool lock poisoned")?
            .revalidate(&ledger);
        orphaned = super::stark_node::collect_orphaned_transfers(state, &previous, &new_tip);
    }
    Ok((fresh, orphaned))
}

fn client_work() -> Arc<Semaphore> {
    static WORK: std::sync::OnceLock<Arc<Semaphore>> = std::sync::OnceLock::new();
    WORK.get_or_init(|| Arc::new(Semaphore::new(2))).clone()
}

pub struct Client {
    /// From the pinned descriptor: every head must name this chain.
    chain_id: String,
    endpoint: Endpoint,
    /// False when the endpoint is the node's own server endpoint, shared by
    /// every outbound session and closed only with the server.
    owned: bool,
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
}

impl Client {
    /// A one-off client on its own endpoint (mirror sync, broadcast).
    pub async fn connect(descriptor: &NodeDescriptor, preset: impl Preset) -> Result<Self, String> {
        descriptor.validate()?;
        let endpoint = Endpoint::builder(RequiredPostQuantumTls(preset))
            .transport_config(transport_config())
            .bind()
            .await
            .map_err(err)?;
        Self::handshake(endpoint, true, descriptor).await
    }

    /// Dial from a node's server endpoint. The peer then sees this node's own
    /// endpoint id, which is what lets it accept this node's announce.
    pub async fn connect_from(
        endpoint: &Endpoint,
        descriptor: &NodeDescriptor,
    ) -> Result<Self, String> {
        descriptor.validate()?;
        if descriptor.endpoint_addr.id == endpoint.id() {
            return Err("STARK descriptor names this node".into());
        }
        Self::handshake(endpoint.clone(), false, descriptor).await
    }

    async fn handshake(
        endpoint: Endpoint,
        owned: bool,
        descriptor: &NodeDescriptor,
    ) -> Result<Self, String> {
        let limit = if endpoint.bound_sockets().is_empty() {
            TOR_HANDSHAKE_TIMEOUT
        } else {
            HANDSHAKE_TIMEOUT
        };
        let authenticated = tokio::time::timeout(limit, async {
            let connection = endpoint
                .connect(descriptor.endpoint_addr.clone(), ALPN)
                .await
                .map_err(err)?;
            let (mut send, mut recv) = connection.open_bi().await.map_err(err)?;
            send.write_all(MAGIC).await.map_err(err)?;
            let mut public = vec![0u8; ML_DSA_65_PUBLIC_KEY_BYTES];
            let mut signature = vec![0u8; ML_DSA_65_SIGNATURE_BYTES];
            recv.read_exact(&mut public).await.map_err(err)?;
            recv.read_exact(&mut signature).await.map_err(err)?;
            if key_id(&public) != descriptor.ml_dsa_key_id {
                connection.close(1u32.into(), b"STARK pinned key mismatch");
                return Err("STARK pinned ML-DSA key mismatch".into());
            }
            let message = auth_message(
                &connection,
                &descriptor.chain_id,
                connection.remote_id(),
                endpoint.id(),
                &public,
            )?;
            let permit = client_work().acquire_owned().await.map_err(err)?;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let key = MlDsa65PublicKey::from_bytes(&public).map_err(err)?;
                let signature = MlDsa65Signature::from_bytes(&signature).map_err(err)?;
                key.verify(message.as_ref(), AUTH_CONTEXT, &signature)
                    .map_err(err)
            })
            .await
            .map_err(err)??;
            Ok::<_, String>((connection, send, recv))
        })
        .await;
        match authenticated {
            Ok(Ok((connection, send, recv))) => Ok(Self {
                chain_id: descriptor.chain_id.clone(),
                endpoint,
                owned,
                connection,
                send,
                recv,
            }),
            other => {
                if owned {
                    endpoint.close().await;
                }
                Err(match other {
                    Ok(Err(reason)) => reason,
                    _ => "STARK authentication timeout".into(),
                })
            }
        }
    }

    pub async fn close(&self) {
        self.connection.close(0u32.into(), b"client done");
        if self.owned {
            self.endpoint.close().await;
        }
    }

    pub fn remote_id(&self) -> EndpointId {
        self.connection.remote_id()
    }

    /// The peer's latest accepted checkpoint. Not verified here: callers keep
    /// it only through `NodeState::accept_checkpoint`.
    pub async fn checkpoint(&mut self) -> Result<Option<SignedCheckpoint>, String> {
        let bytes = self.request(CHECKPOINT, &[], MAX_CHECKPOINT_BYTES).await?;
        let checkpoint: Option<SignedCheckpoint> = serde_json::from_slice(&bytes).map_err(err)?;
        if checkpoint.as_ref().is_some_and(|cp| cp.chain_id != self.chain_id) {
            return Err("STARK checkpoint for another chain".into());
        }
        Ok(checkpoint)
    }

    /// The partial signatures the peer holds. Ask only a peer whose [`Head`]
    /// has `partials`. Not verified here: callers keep them only through
    /// `NodeState::accept_checkpoint`.
    pub async fn partial_checkpoints(&mut self) -> Result<Vec<SignedCheckpoint>, String> {
        let bytes = self.request(PARTIALS, &[], MAX_PARTIALS_RESPONSE_BYTES).await?;
        let partials: Vec<SignedCheckpoint> = serde_json::from_slice(&bytes).map_err(err)?;
        if partials.len() > checkpoint_authority::MAX_PARTIALS {
            return Err("STARK partial checkpoints count".into());
        }
        if partials.iter().any(|cp| cp.chain_id != self.chain_id) {
            return Err("STARK checkpoint for another chain".into());
        }
        Ok(partials)
    }

    pub async fn submit_checkpoint(&mut self, checkpoint: &SignedCheckpoint) -> Result<(), String> {
        let bytes = serde_json::to_vec(checkpoint).map_err(err)?;
        self.request(SUBMIT_CHECKPOINT, &bytes, 16).await.map(drop)
    }

    /// Endpoints the peer has authenticated itself. Unverified here: callers
    /// dial them before sharing them further.
    pub async fn peers(&mut self) -> Result<Vec<NodeDescriptor>, String> {
        let bytes = self.request(PEERS, &[], MAX_PEERS_RESPONSE_BYTES).await?;
        let peers: Vec<NodeDescriptor> = serde_json::from_slice(&bytes).map_err(err)?;
        if peers.len() > MAX_SHARED_PEERS {
            return Err("STARK peers response length".into());
        }
        Ok(peers
            .into_iter()
            .filter(|peer| peer.validate().is_ok() && peer.chain_id == self.chain_id)
            .collect())
    }

    /// The peer's record of a short-address digest. Unverified here: callers
    /// keep it only through `Directory::store`, after checking that it is the
    /// address asked for.
    pub async fn get_address(&mut self, digest: &[u8; 32]) -> Result<Option<AddressRecord>, String> {
        let bytes = self.request(GET_ADDRESS, digest, MAX_RECORD_BYTES).await?;
        if bytes.is_empty() {
            return Ok(None);
        }
        serde_json::from_slice(&bytes).map(Some).map_err(err)
    }

    /// Whether the peer kept the record as new.
    pub async fn submit_address(&mut self, record: &AddressRecord) -> Result<bool, String> {
        let bytes = serde_json::to_vec(record).map_err(err)?;
        match self.request(SUBMIT_ADDRESS, &bytes, 16).await?.as_slice() {
            b"accepted" => Ok(true),
            b"known" => Ok(false),
            _ => Err("STARK address acknowledgement".into()),
        }
    }

    /// Announce this node's own server endpoint. Only meaningful on a client
    /// made with [`Client::connect_from`] on that endpoint.
    pub async fn announce(&mut self, own: &NodeDescriptor) -> Result<(), String> {
        let bytes = serde_json::to_vec(own).map_err(err)?;
        self.request(ANNOUNCE, &bytes, 0).await.map(drop)
    }

    async fn request(
        &mut self,
        tag: u8,
        body: &[u8],
        max_response: usize,
    ) -> Result<Vec<u8>, String> {
        if body.len() > request_limit(tag)? {
            return Err("STARK request size limit".into());
        }
        let response = tokio::time::timeout(REQUEST_TIMEOUT, async {
            self.write_request(tag, body).await?;
            self.read_response(max_response).await
        })
        .await;
        match response {
            Ok(Ok((0, bytes))) => Ok(bytes),
            Ok(Ok((_, bytes))) => Err(format!(
                "STARK peer rejected request: {}",
                String::from_utf8_lossy(&bytes)
            )),
            other => {
                self.connection.close(1u32.into(), b"STARK framing failure");
                Err(match other {
                    Ok(Err(reason)) => reason,
                    _ => "STARK request timeout".into(),
                })
            }
        }
    }

    async fn write_request(&mut self, tag: u8, body: &[u8]) -> Result<(), String> {
        self.send.write_all(&[tag]).await.map_err(err)?;
        self.send
            .write_all(&(body.len() as u32).to_be_bytes())
            .await
            .map_err(err)?;
        self.send.write_all(body).await.map_err(err)
    }

    /// The next response on the stream: its status (0 ok, 1 refused) and body.
    async fn read_response(&mut self, max_response: usize) -> Result<(u8, Vec<u8>), String> {
        let mut header = [0u8; 5];
        self.recv.read_exact(&mut header).await.map_err(err)?;
        let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        let limit = match header[0] {
            0 => max_response,
            1 => MAX_ERROR_BYTES,
            _ => return Err("STARK response status".into()),
        };
        if len > limit {
            return Err("STARK response size limit".into());
        }
        let mut bytes = vec![0; len];
        self.recv.read_exact(&mut bytes).await.map_err(err)?;
        Ok((header[0], bytes))
    }

    /// Blocks `heights`, asked for up to [`PIPELINE`] at a time before reading
    /// the answers, which the peer sends back in order: one round trip per
    /// window instead of one per block (over Tor, a second or more each).
    /// Imports each as it arrives; any failure closes the connection, since
    /// answers to requests already sent would still be on the stream.
    async fn fetch_and_import(
        &mut self,
        state: &NodeState,
        heights: std::ops::RangeInclusive<u64>,
    ) -> Result<usize, String> {
        let heights: Vec<u64> = heights.collect();
        let mut imported = 0;
        for window in heights.chunks(PIPELINE) {
            // Each answer gets the whole REQUEST_TIMEOUT, as a lone request
            // would: a window can hold several multi-megabyte blocks, which
            // over Tor take a while each.
            let result = async {
                tokio::time::timeout(REQUEST_TIMEOUT, async {
                    for height in window {
                        self.write_request(GET_BLOCK, &height.to_be_bytes()).await?;
                    }
                    Ok::<_, String>(())
                })
                .await
                .map_err(|_| "STARK request timeout".to_string())??;
                let mut fresh_blocks = 0;
                for &height in window {
                    let (status, bytes) =
                        tokio::time::timeout(REQUEST_TIMEOUT, self.read_response(MAX_BLOCK_WIRE_BYTES))
                            .await
                            .map_err(|_| "STARK request timeout".to_string())??;
                    if status != 0 {
                        return Err(format!(
                            "STARK peer rejected request: {}",
                            String::from_utf8_lossy(&bytes)
                        ));
                    }
                    if bytes.is_empty() {
                        return Err("STARK remote block unavailable".into());
                    }
                    let permit = client_work().acquire_owned().await.map_err(err)?;
                    let block = tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        let block: Block = serde_json::from_slice(&bytes).map_err(err)?;
                        if block.header.block_height != height {
                            return Err("STARK response block height".into());
                        }
                        Ok::<_, String>(block)
                    })
                    .await
                    .map_err(err)??;
                    let (fresh, orphaned) =
                        with_state(state, move |state| import_block_locked(state, &block)).await?;
                    if !orphaned.is_empty() {
                        let shared = state.clone();
                        let permit = client_work().acquire_owned().await.map_err(err)?;
                        tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            super::stark_node::resurrect_transfers(&shared, orphaned);
                        })
                        .await
                        .map_err(err)?;
                    }
                    if fresh {
                        fresh_blocks += 1;
                        // The peer backs what it says of its tip with blocks
                        // (`stark_peers::CLAIM_GRACE`).
                        state.peers.book().delivered(self.connection.remote_id());
                    }
                }
                Ok::<_, String>(fresh_blocks)
            }
            .await;
            match result {
                Ok(fresh) => imported += fresh,
                Err(reason) => {
                    self.connection.close(1u32.into(), b"STARK pipelined fetch failed");
                    return Err(reason);
                }
            }
        }
        Ok(imported)
    }

    pub async fn head(&mut self) -> Result<Head, String> {
        decode_head(&self.request(HEAD, &[], 1024).await?, &self.chain_id)
    }

    /// Transport authentication is not consensus validation. `pull` verifies
    /// fetched blocks locally; callers using this lower-level method must too.
    pub async fn get_block(&mut self, height: u64) -> Result<Option<Block>, String> {
        let permit = client_work().acquire_owned().await.map_err(err)?;
        let bytes = self
            .request(GET_BLOCK, &height.to_be_bytes(), MAX_BLOCK_WIRE_BYTES)
            .await?;
        if bytes.is_empty() {
            return Ok(None);
        }
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let block: Block = serde_json::from_slice(&bytes).map_err(err)?;
            if block.header.block_height != height {
                return Err("STARK response block height".into());
            }
            Ok(Some(block))
        })
        .await
        .map_err(err)?
    }

    pub async fn block_hash(&mut self, height: u64) -> Result<Option<String>, String> {
        let bytes = self.request(GET_HASH, &height.to_be_bytes(), 64).await?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let hash = String::from_utf8(bytes).map_err(err)?;
        if hash.len() != 64 || hex::decode(&hash).is_err() {
            return Err("STARK block hash encoding".into());
        }
        Ok(Some(hash))
    }

    /// Up to `count` blocks from `from` as a [`ScanPage2`]: how a light
    /// wallet (ZKAPriv) reads the chain from a peer, an onion seed in Tor
    /// mode. Like `/scan2` of the public API, without the web in between.
    pub async fn scan_page(&mut self, from: u32, count: u32) -> Result<ScanPage2, String> {
        let mut body = [0u8; 8];
        body[..4].copy_from_slice(&from.to_be_bytes());
        body[4..].copy_from_slice(&count.to_be_bytes());
        let bytes = self.request(SCAN_PAGE, &body, MAX_SCAN_PAGE_BYTES).await?;
        let network = Profile::for_chain(&self.chain_id)
            .ok_or("STARK descriptor network")?
            .network;
        let page = tokio::task::spawn_blocking(move || ScanPage2::decode(&bytes))
            .await
            .map_err(err)?
            .map_err(err)?;
        if page.network != network
            || page.from != from.max(1)
            || page.blocks.len() > count.clamp(1, MAX_SCAN_BLOCKS) as usize
            || page
                .blocks
                .iter()
                .zip(page.from..)
                .any(|(block, height)| block.height != height)
        {
            return Err("STARK scan page does not answer the request".into());
        }
        Ok(page)
    }

    pub async fn submit_tx(&mut self, tx: &Transaction) -> Result<[u8; 32], String> {
        let bytes = tx.encode().map_err(err)?;
        let id: [u8; 32] = self
            .request(SUBMIT_TX, &bytes, 32)
            .await?
            .try_into()
            .map_err(|_| "STARK tx acknowledgement length")?;
        if id != tx.txid() {
            return Err("STARK tx acknowledgement mismatch".into());
        }
        Ok(id)
    }

    /// The txids in the peer's mempool. Only for a peer whose head says
    /// `mempool`: an older node closes the connection on this request.
    pub async fn mempool_ids(&mut self) -> Result<Vec<[u8; 32]>, String> {
        let bytes = self.request(MEMPOOL, &[], MAX_MEMPOOL_IDS * 32).await?;
        if bytes.len() % 32 != 0 {
            return Err("STARK mempool txids length".into());
        }
        Ok(bytes
            .chunks_exact(32)
            .map(|id| id.try_into().expect("32-byte chunk"))
            .collect())
    }

    /// One transaction of the peer's mempool; none once it left. Transport
    /// authentication is not validation: the caller checks it before keeping
    /// it, as with blocks.
    pub async fn get_tx(&mut self, txid: &[u8; 32]) -> Result<Option<Transaction>, String> {
        let bytes = self.request(GET_TX, txid, MAX_TRANSACTION_BYTES).await?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let tx = Transaction::decode(&bytes).map_err(err)?;
        if tx.txid() != *txid {
            return Err("STARK transaction does not match its txid".into());
        }
        Ok(Some(tx))
    }

    pub async fn submit_block(&mut self, block: &Block) -> Result<Head, String> {
        let bytes = serde_json::to_vec(block).map_err(err)?;
        decode_head(&self.request(SUBMIT_BLOCK, &bytes, 1024).await?, &self.chain_id)
    }

    pub async fn pull(&mut self, state: &NodeState) -> Result<usize, String> {
        self.pull_limited(state, 64).await
    }

    /// Fetch at most `max_blocks` new blocks. Locate the common canonical
    /// ancestor by hash, then skip an already validated remote branch prefix.
    /// The latter lets repeated bounded pulls finish forks longer than a batch.
    pub async fn pull_limited(
        &mut self,
        state: &NodeState,
        max_blocks: usize,
    ) -> Result<usize, String> {
        if max_blocks == 0 || max_blocks > 256 {
            return Err("STARK pull batch limit must be 1..256".into());
        }
        if state.profile.chain_id != self.chain_id {
            return Err("STARK peer serves another chain".into());
        }
        let remote = self.head().await?;
        let local = with_state(state, |state| head(state)).await?;
        if remote.height == 0 || (remote.height == local.height && remote.hash == local.hash) {
            return Ok(0);
        }
        // The usual case, the peer extends this node's tip: one question
        // instead of two binary searches (about 20 round trips at a thousand
        // blocks, which over Tor dominate the sync).
        if local.height > 0 && remote.height > local.height {
            if self.block_hash(local.height).await?.as_deref() == Some(local.hash.as_str()) {
                let last = remote.height.min(local.height.saturating_add(max_blocks as u64));
                return self.fetch_and_import(state, local.height + 1..=last).await;
            }
        }
        let mut low = 0;
        let mut high = local.height.min(remote.height) + 1;
        while low + 1 < high {
            let mid = low + (high - low) / 2;
            let remote_hash = self
                .block_hash(mid)
                .await?
                .ok_or("STARK remote chain changed during locator")?;
            let local_hash = with_state(state, move |state| {
                state
                    .storage
                    .get_canonical_block_hash_at_height(mid)
                    .map_err(err)
            })
            .await?;
            if local_hash.as_deref() == Some(&remote_hash) {
                low = mid;
            } else {
                high = mid;
            }
        }
        // A peer whose chain leaves this one at or below a checkpoint that is
        // canonical here has nothing this node takes: those blocks would be
        // refused (`ChainError::ForkBelowCheckpoint`). Fetch none, so the
        // cycle goes on to send the peer this node's chain instead.
        let settled = with_state(state, |state| {
            crate::state::chain::canonical_checkpoint_height(&state.storage, state.profile.chain_id)
                .map_err(err)
        })
        .await?;
        if settled.is_some_and(|checkpoint| low < checkpoint) {
            return Ok(0);
        }
        // All ancestors of a locally validated side-branch block were also
        // validated. Binary-search that prefix without assuming it is canonical.
        high = remote.height + 1;
        while low + 1 < high {
            let mid = low + (high - low) / 2;
            let hash = self
                .block_hash(mid)
                .await?
                .ok_or("STARK remote chain changed during locator")?;
            let known = with_state(state, move |state| {
                Ok(state.storage.block_exists(&hash).map_err(err)?
                    && state
                        .storage
                        .get_raw(&format!("chain:block_meta:{hash}"))
                        .map_err(err)?
                        .is_some())
            })
            .await?;
            if known {
                low = mid;
            } else {
                high = mid;
            }
        }
        let last = remote.height.min(low.saturating_add(max_blocks as u64));
        if last <= low {
            return Ok(0);
        }
        self.fetch_and_import(state, low + 1..=last).await
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.connection.close(0u32.into(), b"client dropped");
    }
}

fn decode_head(bytes: &[u8], chain_id: &str) -> Result<Head, String> {
    let head: Head = serde_json::from_slice(bytes).map_err(err)?;
    if head.chain_id != chain_id
        || head.height > u32::MAX as u64
        || head.hash.len() != 64
        || hex::decode(&head.hash).is_err()
        || head.checkpoint.is_some_and(|h| h == 0 || h > u32::MAX as u64)
    {
        return Err("STARK head network/height/hash".into());
    }
    Ok(head)
}

async fn with_state<T: Send + 'static>(
    state: &NodeState,
    work: impl FnOnce(&NodeState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let state = state.clone();
    tokio::time::timeout(REQUEST_TIMEOUT, async move {
        let permit = state.work.clone().acquire_owned().await.map_err(err)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _gate = state.gate.lock().map_err(|_| "STARK state lock poisoned")?;
            work(&state)
        })
        .await
        .map_err(err)?
    })
    .await
    .map_err(|_| "STARK local validation timeout")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::endpoint::presets;
    use stark::protocol::{
        ledger::{ATOMS, PREMINE},
        model::Input,
        transaction::{transfer, Payment},
        wallet::Account,
    };

    const CHAIN: &str = Profile::REGTEST.chain_id;

    fn state() -> (NodeState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::RocksDbStorage::new(dir.path()).unwrap());
        storage
            .put_raw(
                super::super::stark_api::DB_MARKER,
                CHAIN.as_bytes().to_vec(),
            )
            .unwrap();
        (NodeState::new(storage).unwrap(), dir)
    }
    /// A seed with `--bind`: the port it was given, reached by that address
    /// alone, without address lookup or relays.
    #[tokio::test]
    async fn a_bound_seed_is_reached_at_the_port_it_lists() {
        let (remote, _dir) = state();
        let free = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = free.local_addr().unwrap();
        drop(free);
        let server = serve_bound(
            remote,
            ServerIdentity::from_seed(&[74; 32]).unwrap(),
            presets::Minimal,
            Some(address),
        )
        .await
        .unwrap();
        assert!(server.endpoint.bound_sockets().contains(&address));
        let mut listed = server.descriptor.clone();
        listed.endpoint_addr = EndpointAddr::new(server.endpoint.id()).with_ip_addr(address);
        let mut client = Client::connect(&listed, presets::Minimal).await.unwrap();
        assert_eq!(client.head().await.unwrap().height, 0);
        client.close().await;
        server.close().await;
    }

    async fn mine_on(
        state: &NodeState,
        parent: Block,
        txs: Vec<Transaction>,
        timestamp: u64,
    ) -> Block {
        with_state(state, move |state| {
            let alice = Account::from_seed(&[31; 32], 3, 0).map_err(err)?;
            let block = stark::mine(
                &state.storage,
                state.profile,
                &parent,
                &alice.address(),
                txs,
                timestamp,
            )?;
            import_block_locked(state, &block)?;
            Ok(block)
        })
        .await
        .unwrap()
    }

    /// Tor mode's transport without Tor: a node that has no UDP socket and no
    /// relay syncs from a server that listens only on the stream transport,
    /// with the same pinned ML-DSA identity and hybrid TLS, and gets a mined
    /// block back to it (`docs/MODO-TOR.md`, E2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_node_syncs_and_submits_over_the_stream_transport_alone() {
        use crate::network::stream_transport::{StreamOnly, StreamTransport, TcpDialer};
        let (remote, _remote_dir) = state();
        let (local, _local_dir) = state();
        let genesis = mine_on(&remote, Profile::REGTEST.genesis_parent(), vec![], 1_700_000_000).await;
        let second = mine_on(&remote, genesis, vec![], 1_700_000_120).await;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = listener.local_addr().unwrap().to_string();
        let transport = StreamTransport::new(Some(&target), Arc::new(TcpDialer)).unwrap();
        let server = serve(
            remote.clone(),
            ServerIdentity::from_seed(&[73; 32]).unwrap(),
            StreamOnly(transport.clone()),
        )
        .await
        .unwrap();
        let _listening = transport.listen(listener);
        // Like `localhost` for IP: the endpoint has not reported its custom
        // address yet when the descriptor is built, so the node states it
        // (`--stream-address` in Tor mode). It validates.
        let mut descriptor = server.descriptor.clone();
        descriptor.endpoint_addr = EndpointAddr::new(server.endpoint.id()).with_addrs([
            TransportAddr::Custom(crate::network::stream_transport::dial_addr(&target).unwrap()),
        ]);
        descriptor.validate().unwrap();
        let encoded = serde_json::to_vec(&descriptor).unwrap();
        let descriptor: NodeDescriptor = serde_json::from_slice(&encoded).unwrap();

        let dialer = StreamTransport::new(None, Arc::new(TcpDialer)).unwrap();
        let mut client = Client::connect(&descriptor, StreamOnly(dialer.clone()))
            .await
            .unwrap();
        assert_eq!(client.head().await.unwrap().height, 2);
        assert_eq!(client.pull(&local).await.unwrap(), 2);
        assert_eq!(
            local.storage.get_last_block_hash().unwrap(),
            second.header.hash
        );
        let third = mine_on(&local, second, vec![], 1_700_000_240).await;
        assert_eq!(
            client.submit_block(&third).await.unwrap().hash,
            third.header.hash
        );
        assert_eq!(
            remote.storage.get_last_block_hash().unwrap(),
            third.header.hash
        );
        assert_eq!(dialer.link_count(), 1);
        server.close().await;
    }

    /// E3 for real: the server listens on loopback behind an onion service of
    /// a local `tor.exe`, and a node with no UDP socket dials its `.onion`
    /// through that Tor's SOCKS port, syncs and hands back a mined block.
    /// Needs `ZOKA_TEST_TOR_EXE` (third_party/tor/.../tor.exe) and the Tor
    /// network: `cargo test --features quantic-pq --lib tor_from_an_onion -- --ignored`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "needs tor.exe (ZOKA_TEST_TOR_EXE) and the Tor network"]
    async fn a_node_syncs_through_tor_from_an_onion_seed() {
        use crate::network::stream_transport::{
            dial_addr, SocksDialer, StreamOnly, StreamTransport, TcpDialer,
        };
        use tokio::io::AsyncBufReadExt;
        let tor = std::env::var("ZOKA_TEST_TOR_EXE").expect("set ZOKA_TEST_TOR_EXE");
        let (remote, _remote_dir) = state();
        let (local, _local_dir) = state();
        let genesis = mine_on(&remote, Profile::REGTEST.genesis_parent(), vec![], 1_700_000_000).await;
        let second = mine_on(&remote, genesis, vec![], 1_700_000_120).await;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service_port = listener.local_addr().unwrap().port();
        let socks_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let tor_dir = tempfile::tempdir().unwrap();
        let slashes = |path: std::path::PathBuf| path.display().to_string().replace('\\', "/");
        let hidden = tor_dir.path().join("hs");
        let torrc = tor_dir.path().join("torrc");
        std::fs::write(
            &torrc,
            format!(
                "SocksPort 127.0.0.1:{socks_port}\nDataDirectory {}\nHiddenServiceDir {}\n\
                 HiddenServicePort 9444 127.0.0.1:{service_port}\nLog notice stdout\n",
                slashes(tor_dir.path().join("data")),
                slashes(hidden.clone()),
            ),
        )
        .unwrap();
        let mut child = tokio::process::Command::new(&tor)
            .arg("-f")
            .arg(&torrc)
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        tokio::time::timeout(std::time::Duration::from_secs(240), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.contains("Bootstrapped 100%") {
                    break;
                }
            }
        })
        .await
        .expect("Tor did not bootstrap in 4 minutes");
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let onion = std::fs::read_to_string(hidden.join("hostname")).unwrap().trim().to_string();
        let target = format!("{onion}:9444");

        let transport = StreamTransport::new(Some(&target), Arc::new(TcpDialer)).unwrap();
        let server = serve(
            remote.clone(),
            ServerIdentity::from_seed(&[74; 32]).unwrap(),
            StreamOnly(transport.clone()),
        )
        .await
        .unwrap();
        let _listening = transport.listen(listener);
        let mut descriptor = server.descriptor.clone();
        descriptor.endpoint_addr = EndpointAddr::new(server.endpoint.id())
            .with_addrs([TransportAddr::Custom(dial_addr(&target).unwrap())]);

        // A new onion service takes a while to be reachable: keep trying.
        let proxy = std::net::SocketAddr::from(([127, 0, 0, 1], socks_port));
        let started = std::time::Instant::now();
        let mut client = loop {
            let dialer = StreamTransport::new(None, Arc::new(SocksDialer { proxy })).unwrap();
            let attempt = tokio::time::timeout(
                std::time::Duration::from_secs(90),
                Client::connect(&descriptor, StreamOnly(dialer)),
            )
            .await;
            match attempt {
                Ok(Ok(client)) => break client,
                other => {
                    assert!(
                        started.elapsed() < std::time::Duration::from_secs(420),
                        "no connection over Tor after 7 minutes: {:?}",
                        other.map(|r| r.err())
                    );
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
            }
        };
        eprintln!("connected over Tor to {target} after {:?}", started.elapsed());
        assert_eq!(client.head().await.unwrap().height, 2);
        assert_eq!(client.pull(&local).await.unwrap(), 2);
        assert_eq!(local.storage.get_last_block_hash().unwrap(), second.header.hash);
        let third = mine_on(&local, second, vec![], 1_700_000_240).await;
        assert_eq!(client.submit_block(&third).await.unwrap().hash, third.header.hash);
        assert_eq!(remote.storage.get_last_block_hash().unwrap(), third.header.hash);
        eprintln!("synced 2 blocks and submitted 1 over Tor in {:?}", started.elapsed());
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pq_pinned_localhost_sync_private_tx_invalid_proof_and_bounded_fork_recovery() {
        let (remote, _remote_dir) = state();
        let (local, _local_dir) = state();
        let genesis = mine_on(&remote, Profile::REGTEST.genesis_parent(), vec![], 1_700_000_000).await;
        let server = serve(
            remote.clone(),
            ServerIdentity::from_seed(&[71; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let descriptor = localhost(&server);
        let encoded = serde_json::to_vec(&descriptor).unwrap();
        let descriptor: NodeDescriptor = serde_json::from_slice(&encoded).unwrap();
        let mut bad_pin = descriptor.clone();
        bad_pin.ml_dsa_key_id = ServerIdentity::from_seed(&[72; 32]).unwrap().key_id();
        let rejected = Client::connect(&bad_pin, presets::Minimal)
            .await
            .err()
            .expect("wrong PQ pin rejected");
        assert!(rejected.contains("pinned ML-DSA"), "{rejected}");
        let mut client = Client::connect(&descriptor, presets::Minimal)
            .await
            .unwrap();
        assert_eq!(client.head().await.unwrap().height, 1);
        assert_eq!(client.pull_limited(&local, 1).await.unwrap(), 1);
        let for_payment = genesis.clone();
        let payment = with_state(&local, move |state| {
            let alice = Account::from_seed(&[31; 32], 3, 0).map_err(err)?;
            let bob = Account::from_seed(&[32; 32], 3, 0).map_err(err)?;
            let ledger = stark::full_ledger(&state.storage, state.profile, &for_payment)?;
            let cb = stark::decode(&for_payment)?.remove(0);
            let (note, _) = alice
                .receive(cb.statement.commitments[0], &cb.envelopes[0])
                .map_err(err)?;
            transfer(
                &alice,
                ledger.tree.root(),
                vec![Input {
                    key: alice.spend.clone(),
                    note,
                    path: ledger.tree.path(0).map_err(err)?,
                }],
                vec![
                    Payment::new(bob.address(), ATOMS),
                    Payment::new(alice.address(), PREMINE - ATOMS - 200),
                ],
                200,
                zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
            )
            .map_err(err)
        })
        .await
        .unwrap();
        let mut forged = payment.clone();
        let index = forged.proof.proof.len() - 1;
        forged.proof.proof[index] ^= 1;
        assert!(client.submit_tx(&forged).await.is_err());
        assert!(remote.mempool.lock().unwrap().select().is_empty());
        assert_eq!(client.submit_tx(&payment).await.unwrap(), payment.txid());
        assert_eq!(remote.mempool.lock().unwrap().select().len(), 1);
        let paid = mine_on(
            &remote,
            genesis.clone(),
            vec![payment.clone()],
            1_700_000_120,
        )
        .await;
        assert_eq!(client.pull_limited(&local, 1).await.unwrap(), 1);
        let local_third = mine_on(&local, paid, vec![], 1_700_000_240).await;
        let side_second = mine_on(&remote, genesis, vec![], 1_700_000_121).await;
        let side_third = mine_on(&remote, side_second, vec![], 1_700_000_241).await;
        let side_fourth = mine_on(&remote, side_third, vec![], 1_700_000_361).await;
        // Each batch persists one validated side-branch block. Later polls
        // continue past that prefix instead of downloading block 2 forever.
        for _ in 0..2 {
            assert_eq!(client.pull_limited(&local, 1).await.unwrap(), 1);
            assert_eq!(
                local.storage.get_last_block_hash().unwrap(),
                local_third.header.hash
            );
        }
        assert_eq!(client.pull_limited(&local, 1).await.unwrap(), 1);
        assert_eq!(
            local.storage.get_last_block_hash().unwrap(),
            side_fourth.header.hash
        );
        assert_eq!(client.pull(&local).await.unwrap(), 0);
        let fifth = mine_on(&local, side_fourth, vec![payment], 1_700_000_481).await;
        assert_eq!(
            client.submit_block(&fifth).await.unwrap().hash,
            fifth.header.hash
        );
        // Retry is idempotent, rather than a transport error after acceptance.
        assert_eq!(client.submit_block(&fifth).await.unwrap().height, 5);
        client.close().await;
        server.close().await;
    }

    async fn raw_hello(
        endpoint: &Endpoint,
        descriptor: &NodeDescriptor,
    ) -> (Connection, SendStream, RecvStream, Vec<u8>, Vec<u8>) {
        let connection = endpoint
            .connect(descriptor.endpoint_addr.clone(), ALPN)
            .await
            .unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(MAGIC).await.unwrap();
        let mut public = vec![0; ML_DSA_65_PUBLIC_KEY_BYTES];
        let mut signature = vec![0; ML_DSA_65_SIGNATURE_BYTES];
        recv.read_exact(&mut public).await.unwrap();
        recv.read_exact(&mut signature).await.unwrap();
        (connection, send, recv, public, signature)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn exporter_prevents_replay_between_connections_with_the_same_endpoint_ids() {
        let (state, _dir) = state();
        let server = serve(
            state,
            ServerIdentity::from_seed(&[73; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let descriptor = localhost(&server);
        let endpoint = Endpoint::builder(RequiredPostQuantumTls(presets::Minimal))
            .transport_config(transport_config())
            .bind()
            .await
            .unwrap();
        let (first, _first_send, _first_recv, public, signature) =
            raw_hello(&endpoint, &descriptor).await;
        assert_eq!(
            crate::network::pq_tls::negotiated_group(&first),
            Some(rustls::NamedGroup::X25519MLKEM768)
        );
        let key = MlDsa65PublicKey::from_bytes(&public).unwrap();
        let signature = MlDsa65Signature::from_bytes(&signature).unwrap();
        let original =
            auth_message(&first, CHAIN, server.endpoint.id(), endpoint.id(), &public).unwrap();
        key.verify(original.as_ref(), AUTH_CONTEXT, &signature)
            .unwrap();
        first.close(0u32.into(), b"reconnect");
        let (second, mut send, _recv, again, _) = raw_hello(&endpoint, &descriptor).await;
        assert_eq!(again, public);
        let replay_target =
            auth_message(&second, CHAIN, server.endpoint.id(), endpoint.id(), &public).unwrap();
        assert_ne!(original.as_slice(), replay_target.as_slice());
        assert!(key
            .verify(replay_target.as_ref(), AUTH_CONTEXT, &signature)
            .is_err());
        // Oversized body is rejected from the prefix, before allocating it.
        send.write_all(&[SUBMIT_TX]).await.unwrap();
        send.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), second.closed())
            .await
            .expect("oversized frame closed");
        endpoint.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn peer_exchange_takes_only_self_announces_and_shares_only_dialed_peers() {
        let (seed_state, _seed_dir) = state();
        let (node_state, _node_dir) = state();
        let seed = serve(
            seed_state.clone(),
            ServerIdentity::from_seed(&[74; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let node = serve(
            node_state,
            ServerIdentity::from_seed(&[75; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        seed_state
            .peers
            .book()
            .configure(seed.endpoint.id(), false, &[]);
        let target = localhost(&seed);
        let own = localhost(&node);

        // A client on its own endpoint cannot announce someone else's.
        let mut stranger = Client::connect(&target, presets::Minimal).await.unwrap();
        let refused = stranger.announce(&own).await.unwrap_err();
        assert!(refused.contains("announcing endpoint"), "{refused}");
        assert_eq!(seed_state.peers.book().pending_len(), 0);
        stranger.close().await;

        let mut client = Client::connect_from(&node.endpoint, &target).await.unwrap();
        assert!(client.peers().await.unwrap().is_empty());
        client.announce(&own).await.unwrap();
        let again = client.announce(&own).await.unwrap_err();
        assert!(again.contains("one STARK announce"), "{again}");
        assert!(
            client.peers().await.unwrap().is_empty(),
            "an announce is not shared before the seed dials it"
        );
        let pending = seed_state.peers.book().next_pending().unwrap();
        assert_eq!(pending, own);

        // The seed dials back: the endpoint authenticates with its pinned key.
        let mut back = Client::connect_from(&seed.endpoint, &pending)
            .await
            .unwrap();
        assert_eq!(back.head().await.unwrap().chain_id, CHAIN);
        back.close().await;
        seed_state
            .peers
            .book()
            .verified(pending, super::super::now_secs());
        let mut fresh = Client::connect(&target, presets::Minimal).await.unwrap();
        assert_eq!(fresh.peers().await.unwrap(), vec![own]);
        assert!(
            fresh.peers().await.unwrap().is_empty(),
            "one answer per connection and minute"
        );
        assert!(Client::connect_from(&seed.endpoint, &target).await.is_err());
        fresh.close().await;
        client.close().await;
        node.close().await;
        seed.close().await;
    }

    fn authority() -> (
        crate::hybrid_signature::HybridSigningKey,
        crate::checkpoint_authority::AuthorityKeys,
    ) {
        let key = crate::hybrid_signature::HybridSigningKey::from_parts(
            ed25519_dalek::SigningKey::from_bytes(&[76; 32]),
            &[77; 32],
        )
        .unwrap();
        let public = key.verifying_key();
        let keys = crate::checkpoint_authority::AuthorityKeys::hybrid_key(
            *public.ed25519(),
            public.mldsa().clone(),
        );
        (key, keys)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn checkpoints_travel_only_with_the_authority_signature() {
        let (key, keys) = authority();
        let (mut chain, _dir) = state();
        chain.authority = Some(keys);
        let genesis = mine_on(&chain, Profile::REGTEST.genesis_parent(), vec![], 1_700_000_000).await;
        let server = serve(
            chain.clone(),
            ServerIdentity::from_seed(&[78; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut client = Client::connect(&localhost(&server), presets::Minimal)
            .await
            .unwrap();
        assert_eq!(client.head().await.unwrap().checkpoint, None);
        assert_eq!(client.checkpoint().await.unwrap(), None);

        let checkpoint = SignedCheckpoint::sign_hybrid(&key, CHAIN, 1, &genesis.header.hash);
        let mut forged = checkpoint.clone();
        forged.block_hash = "00".repeat(32);
        let refused = client.submit_checkpoint(&forged).await.unwrap_err();
        assert!(refused.contains("signature"), "{refused}");
        client.submit_checkpoint(&checkpoint).await.unwrap();
        client.submit_checkpoint(&checkpoint).await.unwrap();
        assert_eq!(client.head().await.unwrap().checkpoint, Some(1));
        assert_eq!(client.checkpoint().await.unwrap(), Some(checkpoint));
        let conflict = SignedCheckpoint::sign_hybrid(&key, CHAIN, 1, &"cd".repeat(32));
        let refused = client.submit_checkpoint(&conflict).await.unwrap_err();
        assert!(refused.contains("conflicting"), "{refused}");
        client.close().await;
        server.close().await;

        // A node that does not know the chain's authority keeps nothing.
        let (keyless, _keyless_dir) = state();
        let server = serve(
            keyless,
            ServerIdentity::from_seed(&[79; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut client = Client::connect(&localhost(&server), presets::Minimal)
            .await
            .unwrap();
        let conflict = SignedCheckpoint::sign_hybrid(&key, CHAIN, 1, &genesis.header.hash);
        let refused = client.submit_checkpoint(&conflict).await.unwrap_err();
        assert!(refused.contains("no checkpoint authority"), "{refused}");
        client.close().await;
        server.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_directory_answers_and_takes_records_within_budget() {
        let (node, _dir) = state();
        let server = serve(
            node.clone(),
            ServerIdentity::from_seed(&[80; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut client = Client::connect(&localhost(&server), presets::Minimal)
            .await
            .unwrap();
        let bob = Account::from_seed(&[81; 32], 3, 0).unwrap().address();
        let short = bob.short_address().unwrap();
        assert_eq!(client.get_address(&short.digest).await.unwrap(), None);
        let record = AddressRecord::new(&bob).unwrap();
        let mut unstamped = record.clone();
        unstamped.stamp = (0u64..)
            .find(|stamp| !stark_directory::stamp_is_valid(&short, *stamp))
            .unwrap();
        let refused = client.submit_address(&unstamped).await.unwrap_err();
        assert!(refused.contains("work stamp"), "{refused}");
        assert!(client.submit_address(&record).await.unwrap());
        assert!(!client.submit_address(&record).await.unwrap());
        assert_eq!(
            client.get_address(&short.digest).await.unwrap(),
            Some(record.clone())
        );
        // Three submissions so far. The budget refuses the next one past it,
        // and the connection stays open.
        for _ in 3..SUBMITS_PER_MINUTE {
            assert!(!client.submit_address(&record).await.unwrap());
        }
        let limited = client.submit_address(&record).await.unwrap_err();
        assert!(limited.contains("per minute"), "{limited}");
        assert!(client.get_address(&short.digest).await.unwrap().is_some());
        let mut ex = Exchange::default();
        for _ in 0..BLOCK_SUBMITS_PER_MINUTE {
            assert!(ex.block_submit_allowed());
        }
        assert!(!ex.block_submit_allowed());
        client.close().await;
        server.close().await;
    }

    /// HEAD names the tip without reading its body: a full block is ~26 MB
    /// of JSON and peers ask several times a second. Same height and hash as
    /// the block itself, from the empty chain on, and still with the body
    /// gone from storage.
    #[tokio::test]
    async fn head_names_the_tip_without_reading_its_body() {
        let (node, _dir) = state();
        let parent = Profile::REGTEST.genesis_parent();
        let empty = with_state(&node, head).await.unwrap();
        assert_eq!((empty.height, empty.hash), (0, parent.header.hash.clone()));
        let genesis = mine_on(&node, parent, vec![], 1_700_000_000).await;
        let second = mine_on(&node, genesis, vec![], 1_700_000_120).await;
        let named = with_state(&node, head).await.unwrap();
        assert_eq!((named.height, named.hash.clone()), (2, second.header.hash.clone()));
        let header = with_state(&node, tip).await.unwrap();
        assert_eq!((header.block_height, header.hash), (named.height, named.hash));
        node.storage.delete_block_body(&second.header.hash).unwrap();
        let bodiless = with_state(&node, head).await.unwrap();
        assert_eq!((bodiless.height, bodiless.hash), (2, second.header.hash));
    }

    /// A peer whose chain leaves this node's at or below a checkpoint that is
    /// canonical here (docs/REVISION-FINAL-MAINNET.md, R1 and R2): a pull
    /// fetches none of its blocks, without failing, so the cycle goes on to
    /// push; and a block of that branch submitted to this node is refused,
    /// not counted as imported, and not stored.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_below_our_checkpoint_sends_nothing_we_keep() {
        let (key, keys) = authority();
        let (mut local, _local_dir) = state();
        local.authority = Some(keys);
        let (remote, _remote_dir) = state();
        let genesis = mine_on(&local, Profile::REGTEST.genesis_parent(), vec![], 1_700_000_000).await;
        let shared = genesis.clone();
        assert!(with_state(&remote, move |state| import_block_locked(state, &shared))
            .await
            .unwrap()
            .0);
        let second = mine_on(&local, genesis.clone(), vec![], 1_700_000_120).await;
        let third = mine_on(&local, second.clone(), vec![], 1_700_000_240).await;
        let checkpoint = SignedCheckpoint::sign_hybrid(&key, CHAIN, 2, &second.header.hash);
        with_state(&local, move |state| state.accept_checkpoint(&checkpoint))
            .await
            .unwrap();
        // The peer's own branch from block 1: longer, and heavier.
        let theirs = mine_on(&remote, genesis, vec![], 1_700_000_121).await;
        let theirs_third = mine_on(&remote, theirs.clone(), vec![], 1_700_000_241).await;
        mine_on(&remote, theirs_third, vec![], 1_700_000_361).await;

        let server = serve(
            remote.clone(),
            ServerIdentity::from_seed(&[81; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut client = Client::connect(&localhost(&server), presets::Minimal)
            .await
            .unwrap();
        assert_eq!(client.head().await.unwrap().height, 4);
        assert_eq!(client.pull(&local).await.unwrap(), 0);
        assert!(!local.storage.block_exists(&theirs.header.hash).unwrap());
        assert_eq!(local.storage.get_last_block_hash().unwrap(), third.header.hash);

        // What `SUBMIT_BLOCK` runs for a block a peer pushes.
        let pushed = theirs.clone();
        let refused = with_state(&local, move |state| {
            import_block_locked(state, &pushed).map(|(fresh, _)| fresh)
        })
        .await
        .unwrap_err();
        assert!(refused.contains("checkpoint"), "{refused}");
        assert!(!local.storage.block_exists(&theirs.header.hash).unwrap());
        client.close().await;
        server.close().await;
    }

    /// What a peer says of its tip counts while it backs it with blocks
    /// (`stark_peers::CLAIM_GRACE`, bug bounty 26/12/2026): a pull that
    /// imports a new block renews the peer's word; one that imports nothing,
    /// as from the peer below our checkpoint above, does not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pulled_block_backs_what_the_peer_says_of_its_tip() {
        let (local, _local_dir) = state();
        let (remote, _remote_dir) = state();
        let genesis = mine_on(&remote, Profile::REGTEST.genesis_parent(), vec![], 1_700_000_000).await;
        let second = mine_on(&remote, genesis, vec![], 1_700_000_120).await;
        mine_on(&remote, second, vec![], 1_700_000_240).await;
        let server = serve(
            remote.clone(),
            ServerIdentity::from_seed(&[82; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let mut client = Client::connect(&localhost(&server), presets::Minimal)
            .await
            .unwrap();
        let peer = client.connection.remote_id();
        let backed = || local.peers.book().backed_until(peer);
        local.peers.book().connected(peer);
        let start = backed().unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(client.pull_limited(&local, 1).await.unwrap(), 1);
        let first = backed().unwrap();
        assert!(first > start, "a new block renews the peer's word");
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(client.pull(&local).await.unwrap(), 2);
        let caught_up = backed().unwrap();
        assert!(caught_up > first);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(client.pull(&local).await.unwrap(), 0);
        assert_eq!(backed(), Some(caught_up), "nothing new renews nothing");
        local.peers.book().disconnected(peer);
        assert_eq!(backed(), None);
        client.close().await;
        server.close().await;
    }
}

/// The descriptor of a server of this process, by its local address alone.
#[cfg(test)]
pub(super) fn localhost(server: &Server) -> NodeDescriptor {
    let mut descriptor = server.descriptor.clone();
    let socket = server
        .endpoint
        .bound_sockets()
        .into_iter()
        .find(|a| a.is_ipv4())
        .unwrap();
    descriptor.endpoint_addr = EndpointAddr::new(server.endpoint.id()).with_ip_addr(
        std::net::SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), socket.port()),
    );
    descriptor
}

/// For the phone's tests: a peer that authenticates like any other and loses
/// the connection once it read `keep` bytes of a request's body, which it hands
/// to `read`.
#[cfg(test)]
pub(super) async fn serve_losing_uploads(
    state: NodeState,
    identity: ServerIdentity,
    preset: impl Preset,
    keep: usize,
    read: impl Fn(Vec<u8>) + Send + Sync + 'static,
) -> Server {
    let endpoint = Endpoint::builder(RequiredPostQuantumTls(preset))
        .secret_key(identity.transport.clone())
        .transport_config(transport_config())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let descriptor = NodeDescriptor {
        version: DESCRIPTOR_VERSION,
        chain_id: state.profile.chain_id.into(),
        endpoint_addr: endpoint.addr(),
        ml_dsa_key_id: identity.key_id(),
    };
    let listener = endpoint.clone();
    let signers = Arc::new(Semaphore::new(HANDSHAKE_SIGNERS));
    let task = tokio::spawn(async move {
        while let Some(incoming) = listener.accept().await {
            let connection = incoming.await.unwrap();
            let (_send, mut recv) =
                authenticate_server(&connection, listener.id(), &identity, &state, &signers)
                    .await
                    .unwrap();
            let (_, len) = read_request_header(&mut recv).await.unwrap();
            let mut body = vec![0; keep.min(len)];
            recv.read_exact(&mut body).await.unwrap();
            read(body);
            connection.close(0u32.into(), b"lost on the way");
        }
    });
    Server {
        endpoint,
        descriptor,
        task,
    }
}

/// Pruebas de la auditoría de disponibilidad (26/12/2026). Solo locales.
#[cfg(test)]
mod aud_disponibilidad {
    use super::*;
    use iroh::endpoint::presets;

    fn state() -> (NodeState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::RocksDbStorage::new(dir.path()).unwrap());
        storage
            .put_raw(
                super::super::stark_api::DB_MARKER,
                Profile::REGTEST.chain_id.as_bytes().to_vec(),
            )
            .unwrap();
        (NodeState::new(storage).unwrap(), dir)
    }

    async fn attacker_endpoint() -> Endpoint {
        Endpoint::builder(RequiredPostQuantumTls(presets::Minimal))
            .transport_config(transport_config())
            .bind()
            .await
            .unwrap()
    }

    /// A session as an attacker opens it: the magic, then the server's key
    /// and signature read and ignored (nothing obliges a client to check them).
    async fn raw_session(
        endpoint: &Endpoint,
        descriptor: &NodeDescriptor,
    ) -> (Connection, SendStream, RecvStream) {
        let connection = endpoint
            .connect(descriptor.endpoint_addr.clone(), ALPN)
            .await
            .unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(MAGIC).await.unwrap();
        let mut hello = vec![0; ML_DSA_65_PUBLIC_KEY_BYTES + ML_DSA_65_SIGNATURE_BYTES];
        recv.read_exact(&mut hello).await.unwrap();
        (connection, send, recv)
    }

    async fn read_resp(recv: &mut RecvStream) -> (u8, Vec<u8>) {
        let mut header = [0u8; 5];
        recv.read_exact(&mut header).await.unwrap();
        let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        let mut body = vec![0; len];
        recv.read_exact(&mut body).await.unwrap();
        (header[0], body)
    }

    /// A payment sent slowly, at 10 KB a second, is read to its end and
    /// answered. Until 5.6.3 a body this size had 16 s and this one takes 20:
    /// the server dropped the connection, and the phone kept the payment's
    /// notes reserved for an hour without knowing whether it had arrived.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_payment_sent_slowly_is_not_cut_off() {
        let (state, _dir) = state();
        let server = serve(state, ServerIdentity::from_seed(&[95; 32]).unwrap(), presets::Minimal)
            .await
            .unwrap();
        let descriptor = localhost(&server);
        let endpoint = attacker_endpoint().await;
        let (connection, mut send, mut recv) = raw_session(&endpoint, &descriptor).await;
        let chunk = vec![7u8; 10 * 1024];
        send.write_all(&[SUBMIT_TX]).await.unwrap();
        send.write_all(&(20 * chunk.len() as u32).to_be_bytes()).await.unwrap();
        let start = Instant::now();
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            send.write_all(&chunk).await.expect("the server cut the upload off");
        }
        let (status, _) = tokio::time::timeout(Duration::from_secs(10), read_resp(&mut recv))
            .await
            .expect("no answer to a slow payment");
        // Not a real payment, so it is refused; what matters is that it was read.
        assert_eq!(status, 1);
        assert!(start.elapsed() >= Duration::from_secs(20));
        assert!(connection.close_reason().is_none(), "a slow payment lost its connection");
    }

    /// ZQ-07: two connections that announce an 8-byte GET_BLOCK and send 7
    /// bytes, and a third that announces a 2 MB payment and sends 1 KB. Until
    /// 5.5.1 the first two held both crypto permits for two minutes, honest
    /// work waited, new peers could not finish the handshake, and the attacker
    /// renewed them on the same connections (bug bounty ZQ-07, 26/12/2026).
    /// Now a body is read before any permit: the permits stay free, an honest
    /// peer is answered and a new one authenticates, and the short bodies'
    /// connections are closed once their deadline passes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn zq07_slow_bodies_hold_no_work_permit() {
        let (state, _dir) = state();
        let server = serve(
            state.clone(),
            ServerIdentity::from_seed(&[91; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let descriptor = localhost(&server);
        let mut honest = Client::connect(&descriptor, presets::Minimal).await.unwrap();
        assert_eq!(honest.head().await.unwrap().height, 0);
        assert_eq!(state.work.available_permits(), super::super::stark_api::MAX_CRYPTO_WORKERS);

        let endpoint = attacker_endpoint().await;
        let mut attackers = Vec::new();
        let start = Instant::now();
        for _ in 0..2 {
            let (connection, mut send, recv) = raw_session(&endpoint, &descriptor).await;
            send.write_all(&[GET_BLOCK, 0, 0, 0, 8]).await.unwrap();
            send.write_all(&[0u8; 7]).await.unwrap();
            attackers.push((connection, send, recv));
        }
        let (big, mut big_send, _big_recv) = raw_session(&endpoint, &descriptor).await;
        big_send.write_all(&[SUBMIT_TX]).await.unwrap();
        big_send.write_all(&2_000_000u32.to_be_bytes()).await.unwrap();
        big_send.write_all(&[0u8; 1024]).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        eprintln!(
            "ZQ07 permisos libres con 3 cuerpos lentos: {}",
            state.work.available_permits()
        );
        assert_eq!(state.work.available_permits(), super::super::stark_api::MAX_CRYPTO_WORKERS);

        let t = Instant::now();
        let answered = tokio::time::timeout(Duration::from_secs(5), honest.head()).await;
        eprintln!("ZQ07 HEAD de un par honesto ya conectado: {:?} tras {:?}", answered.is_ok(), t.elapsed());
        assert_eq!(answered.unwrap().unwrap().height, 0);
        let t = Instant::now();
        let fresh =
            tokio::time::timeout(Duration::from_secs(10), Client::connect(&descriptor, presets::Minimal)).await;
        eprintln!("ZQ07 conexión nueva de un par honesto: {:?} tras {:?}", fresh.as_ref().map(|r| r.is_ok()), t.elapsed());
        let mut fresh = fresh.unwrap().unwrap();
        assert_eq!(fresh.head().await.unwrap().height, 0);

        // The short bodies run out of time: the server drops their
        // connections, so nothing is renewed on them.
        for (connection, _, _) in &attackers {
            let closed =
                tokio::time::timeout(BODY_TIMEOUT + Duration::from_secs(5), connection.closed()).await;
            eprintln!("ZQ07 conexión del cuerpo lento: cerrada a los {:?}", start.elapsed());
            assert!(closed.is_ok(), "a stalled body keeps its connection");
        }
        assert!(start.elapsed() >= BODY_TIMEOUT);
        // The large one is still within its own deadline and holds no permit.
        assert!(big.close_reason().is_none());
        assert_eq!(state.work.available_permits(), super::super::stark_api::MAX_CRYPTO_WORKERS);
        assert_eq!(honest.head().await.unwrap().height, 0);
        fresh.close().await;
        endpoint.close().await;
        server.close().await;
    }

    /// A session as an attacker opens it, or the error that stops it: a
    /// server over the endpoint's share closes the connection after TLS.
    async fn try_raw_session(
        endpoint: &Endpoint,
        descriptor: &NodeDescriptor,
    ) -> Result<(Connection, SendStream, RecvStream), String> {
        let connection = endpoint
            .connect(descriptor.endpoint_addr.clone(), ALPN)
            .await
            .map_err(err)?;
        let (mut send, mut recv) = connection.open_bi().await.map_err(err)?;
        send.write_all(MAGIC).await.map_err(err)?;
        let mut hello = vec![0; ML_DSA_65_PUBLIC_KEY_BYTES + ML_DSA_65_SIGNATURE_BYTES];
        recv.read_exact(&mut hello).await.map_err(err)?;
        Ok((connection, send, recv))
    }

    /// ZQ-07b: until 5.5.1 the 64 inbound sessions were for everyone, and one
    /// endpoint took them all and kept them past REQUEST_TIMEOUT with PEERS,
    /// which needs no permit: everyone else was refused (bug bounty ZQ-07b,
    /// 26/12/2026). Now one endpoint gets MAX_SESSIONS_PER_ENDPOINT, an
    /// honest peer still gets in, and sessions that only ask PEERS close once
    /// REQUEST_TIMEOUT has passed, while one that asks for the chain stays.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn zq07b_one_endpoint_holds_its_share_and_only_while_it_works() {
        let (state, _dir) = state();
        let server = serve(
            state.clone(),
            ServerIdentity::from_seed(&[92; 32]).unwrap(),
            presets::Minimal,
        )
        .await
        .unwrap();
        let descriptor = localhost(&server);
        let endpoint = attacker_endpoint().await;
        let mut held = Vec::new();
        let mut refused = 0;
        let start = Instant::now();
        for _ in 0..MAX_CONNECTIONS {
            match tokio::time::timeout(Duration::from_secs(10), try_raw_session(&endpoint, &descriptor)).await {
                Ok(Ok(session)) => held.push(session),
                _ => refused += 1,
            }
        }
        eprintln!(
            "ZQ07b {} sesiones de UN endpoint y {refused} rechazadas en {:?}; estado: {}",
            held.len(),
            start.elapsed(),
            state.peers.status(0)
        );
        assert_eq!(held.len(), MAX_SESSIONS_PER_ENDPOINT);
        let start = Instant::now();
        let mut honest = Client::connect(&descriptor, presets::Minimal).await.unwrap();
        assert_eq!(honest.head().await.unwrap().height, 0);

        // The held sessions ask only PEERS; the honest one asks HEAD.
        for _ in 0..2 {
            tokio::time::sleep(Duration::from_secs(50)).await;
            for (_, send, recv) in held.iter_mut() {
                send.write_all(&[PEERS, 0, 0, 0, 0]).await.unwrap();
                let (status, _) = read_resp(recv).await;
                assert_eq!(status, 0);
            }
            assert_eq!(honest.head().await.unwrap().height, 0);
        }
        for (connection, _, _) in &held {
            let closed = tokio::time::timeout(
                (REQUEST_TIMEOUT + Duration::from_secs(10)).saturating_sub(start.elapsed()),
                connection.closed(),
            )
            .await;
            assert!(closed.is_ok(), "a session that only asks PEERS keeps its slot");
        }
        eprintln!(
            "ZQ07b a los {:?} las sesiones que solo piden PEERS están cerradas; la honesta responde",
            start.elapsed()
        );
        assert_eq!(honest.head().await.unwrap().height, 0);
        // Their slots are free again.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let again = try_raw_session(&endpoint, &descriptor).await;
        assert!(again.is_ok(), "{:?}", again.err());
        honest.close().await;
        endpoint.close().await;
        server.close().await;
    }

    /// The shares of [`Slots`]: per endpoint, per direct IP (IPv6 by /64),
    /// none by address through a relay, and given back when a session ends.
    #[test]
    fn zq07b_slots_bound_each_endpoint_and_each_address() {
        let slots = Arc::new(Slots::default());
        let endpoint = |seed: u8| ServerIdentity::from_seed(&[seed; 32]).unwrap().endpoint_id();
        let ip: std::net::IpAddr = "203.0.113.9".parse().unwrap();
        let mut taken: Vec<_> = (0..MAX_SESSIONS_PER_ENDPOINT)
            .map(|_| slots.take(endpoint(1), Some(ip)).unwrap())
            .collect();
        assert!(slots.take(endpoint(1), Some(ip)).is_none(), "the endpoint's share");
        assert!(slots.take(endpoint(1), None).is_none(), "through a relay too");
        for seed in 2..=(MAX_SESSIONS_PER_IP - MAX_SESSIONS_PER_ENDPOINT + 1) as u8 {
            taken.push(slots.take(endpoint(seed), Some(ip)).unwrap());
        }
        assert!(slots.take(endpoint(99), Some(ip)).is_none(), "the address's share");
        assert!(slots.take(endpoint(99), Some("203.0.113.10".parse().unwrap())).is_some());
        assert!(slots.take(endpoint(99), None).is_some(), "a relay shows no address");
        taken.pop();
        assert!(slots.take(endpoint(98), Some(ip)).is_some(), "given back when it ends");

        let a: std::net::IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: std::net::IpAddr = "2001:db8:1:2:bbbb::2".parse().unwrap();
        let c: std::net::IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(ip_group(a), ip_group(b));
        assert_ne!(ip_group(a), ip_group(c));
        let mapped: std::net::IpAddr = "::ffff:203.0.113.9".parse().unwrap();
        assert_eq!(ip_group(mapped), ip);
        // This machine's own tools: bounded by endpoint only.
        let local: Vec<_> = (100..100 + MAX_SESSIONS_PER_IP as u8 + 4)
            .map(|seed| slots.take(endpoint(seed), Some("127.0.0.1".parse().unwrap())))
            .collect();
        assert!(local.iter().all(Option::is_some), "loopback has no share of its own");
    }

    async fn mine_here(state: &NodeState, parent: Block, txs: Vec<Transaction>, timestamp: u64) -> Block {
        with_state(state, move |state| {
            let alice = stark::protocol::wallet::Account::from_seed(&[31; 32], 3, 0).map_err(err)?;
            let block = stark::mine(&state.storage, state.profile, &parent, &alice.address(), txs, timestamp)?;
            import_block_locked(state, &block)?;
            Ok(block)
        })
        .await
        .unwrap()
    }

    /// #18/F5: what a transfer costs the node before it is refused, by where
    /// it fails. A forged proof of the right shape costs a full verification,
    /// and until 5.5.1 the node paid it holding its gate and the mempool's
    /// lock, frozen for that long on every one a peer sent (bug bounty
    /// #18/F5, 26/12/2026). Now the proof is verified outside both: the gate
    /// stays free while forged payments are refused over P2P, the connection
    /// still answers, the valid payment gets in, and of two payments of the
    /// same note verified at once only one does. Control: a wrong fee is
    /// refused before the proof.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn f5_a_refused_proof_is_verified_outside_the_gate() {
        use stark::protocol::{
            ledger::{check_transfer, ATOMS, PREMINE},
            model::Input,
            transaction::{transfer, Payment},
            wallet::Account,
        };
        let (state, _dir) = state();
        let genesis = mine_here(&state, Profile::REGTEST.genesis_parent(), vec![], 1_700_000_000).await;
        let for_payment = genesis.clone();
        let t = std::time::Instant::now();
        // Proved off the node's work and without with_state's deadline: two
        // proofs in a debug build take a while on a loaded machine.
        let prover = state.clone();
        let (payment, twin) = tokio::task::spawn_blocking(move || {
            let state = &prover;
            let alice = Account::from_seed(&[31; 32], 3, 0).map_err(err)?;
            let ledger = stark::full_ledger(&state.storage, state.profile, &for_payment)?;
            let cb = stark::decode(&for_payment)?.remove(0);
            let (note, _) = alice.receive(cb.statement.commitments[0], &cb.envelopes[0]).map_err(err)?;
            let pay = |to: u8| {
                let to = Account::from_seed(&[to; 32], 3, 0).map_err(err)?;
                transfer(
                    &alice,
                    ledger.tree.root(),
                    vec![Input { key: alice.spend.clone(), note: note.clone(), path: ledger.tree.path(0).map_err(err)? }],
                    vec![Payment::new(to.address(), ATOMS), Payment::new(alice.address(), PREMINE - ATOMS - 200)],
                    200,
                    zoka_pq_pool::ledger::proof_version_for(3, ledger.height + 1),
                )
                .map_err(err)
            };
            Ok::<_, String>((pay(32)?, pay(33)?))
        })
        .await
        .unwrap()
        .unwrap();
        assert_ne!(payment.txid(), twin.txid());
        // The same note, so the same first nullifier (the second is the
        // random padding input's).
        assert_eq!(payment.statement.nullifiers[0], twin.statement.nullifiers[0]);
        let encoded = payment.encode().unwrap();
        eprintln!(
            "F5 dos pagos de la misma nota: probados en {:?}; {} bytes, prueba v{} de {} bytes, comisión {} átomos",
            t.elapsed(),
            encoded.len(),
            payment.proof.version,
            payment.proof.proof.len(),
            payment.statement.fee,
        );
        let ledger = stark::full_ledger(&state.storage, state.profile, &genesis).unwrap();
        let cb = stark::decode(&genesis).unwrap().remove(0);
        let rebind = |tx: &mut Transaction| tx.statement.binding = tx.effects_digest().unwrap();
        let mut wrong_fee = payment.clone();
        wrong_fee.statement.fee = 201;
        rebind(&mut wrong_fee);
        let mut fake_nullifier = payment.clone();
        fake_nullifier.statement.nullifiers[0] = cb.statement.commitments[0];
        rebind(&mut fake_nullifier);
        let mut middle_byte = payment.clone();
        let index = middle_byte.proof.proof.len() / 2;
        middle_byte.proof.proof[index] ^= 1;
        let cases: [(&str, &Transaction); 4] = [
            ("control: válido", &payment),
            ("control: comisión 201", &wrong_fee),
            ("nullifier inventado, binding rehecho", &fake_nullifier),
            ("byte del medio de la prueba cambiado", &middle_byte),
        ];
        for (label, tx) in cases {
            let bytes = tx.encode().unwrap();
            let t = std::time::Instant::now();
            let outcome = match Transaction::decode(&bytes) {
                Err(e) => format!("decode: {e}"),
                Ok(tx) => match check_transfer(&ledger, &tx) {
                    Ok(()) => "aceptada".into(),
                    Err(e) => format!("{e}"),
                },
            };
            eprintln!("F5 {label}: {} bytes, {:?} -> {outcome}", bytes.len(), t.elapsed());
        }
        let refused = state.admit(wrong_fee.clone()).unwrap_err();
        assert!(refused.contains("fee"), "{refused}");

        // Over P2P: forged proofs on one connection, which stays open, while
        // a thread measures the longest wait for the node's gate.
        let server = serve(state.clone(), ServerIdentity::from_seed(&[93; 32]).unwrap(), presets::Minimal)
            .await
            .unwrap();
        let mut client = Client::connect(&localhost(&server), presets::Minimal).await.unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let probe = {
            let (state, stop) = (state.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut worst = Duration::ZERO;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let t = std::time::Instant::now();
                    drop(state.gate.lock().unwrap());
                    worst = worst.max(t.elapsed());
                    std::thread::sleep(Duration::from_millis(2));
                }
                worst
            })
        };
        let t = std::time::Instant::now();
        for _ in 0..4 {
            let refused = client.submit_tx(&middle_byte).await.unwrap_err();
            assert!(refused.contains("rejected"), "{refused}");
        }
        let per = t.elapsed() / 4;
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let worst = probe.join().unwrap();
        eprintln!("F5 por P2P: cada prueba falsa rechazada en {per:?}; el gate estuvo tomado hasta {worst:?} seguidos");
        assert!(worst * 3 < per, "the gate was held {worst:?} of each {per:?}");
        assert_eq!(client.head().await.unwrap().height, 1);
        assert!(state.mempool.lock().unwrap().is_empty());

        // Two payments of one note, verified at the same time: one gets in.
        let barrier = std::sync::Barrier::new(2);
        let outcomes: Vec<Result<(), String>> = std::thread::scope(|scope| {
            [payment.clone(), twin.clone()]
                .map(|tx| {
                    let (state, barrier) = (&state, &barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        state.admit(tx)
                    })
                })
                .map(|handle| handle.join().unwrap())
                .into()
        });
        eprintln!("F5 dos pagos de la misma nota a la vez: {outcomes:?}");
        assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1, "{outcomes:?}");
        let loser = outcomes.iter().find_map(|o| o.as_ref().err()).unwrap();
        assert!(loser.contains("conflicting mempool nullifier"), "{loser}");
        assert_eq!(state.mempool.lock().unwrap().len(), 1);
        // The one that got in is acknowledged again over P2P only as known.
        let inside = if state.mempool.lock().unwrap().contains(&payment.txid()) { &payment } else { &twin };
        let again = client.submit_tx(inside).await.unwrap_err();
        assert!(again.contains("already in mempool"), "{again}");
        eprintln!(
            "F5 tope del mempool: {} MiB = unos {} pagos como este; un bloque entra {} pagos",
            stark::MEMPOOL_BYTES >> 20,
            stark::MEMPOOL_BYTES / encoded.len(),
            stark::protocol::ledger::MAX_BLOCK_TRANSACTIONS
        );
        client.close().await;
        server.close().await;
    }

    fn rss() -> u64 {
        let pid = sysinfo::get_current_pid().unwrap();
        let mut sys = sysinfo::System::new();
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        sys.process(pid).unwrap().memory()
    }

    /// `count` synthetic canonical blocks of 16 bodies of `tx_bytes` each.
    fn synthetic_chain(state: &NodeState, count: u64, tx_bytes: usize) {
        use rand::RngCore;
        let mut parent = Profile::REGTEST.genesis_parent();
        let mut rng = rand::thread_rng();
        for height in 1..=count {
            let mut block = parent.clone();
            block.header.block_height = height;
            block.header.prev_hash = parent.header.hash.clone();
            block.header.timestamp = 1_700_000_000 + 120 * height;
            block.header.hash = format!("{:064x}", 0xb10c_0000u64 + height);
            block.quantic_transactions = (0..16)
                .map(|_| {
                    let mut tx = vec![0u8; tx_bytes];
                    rng.fill_bytes(&mut tx);
                    tx
                })
                .collect();
            state.storage.save_block(&block).unwrap();
            parent = block;
        }
        state.storage.set_chain_height(count).unwrap();
    }

    /// GET_BLOCK, SCAN_PAGE, SUBMIT_ADDRESS: what one 13-byte request
    /// costs, and what a reader that never reads the answer keeps pinned
    /// (the whole answer, until REQUEST_TIMEOUT closes the connection).
    async fn unread_answers(tx_bytes: usize, sessions: usize, label: &str) {
        let (state, _dir) = state();
        synthetic_chain(&state, 4, tx_bytes);
        let server = serve(state.clone(), ServerIdentity::from_seed(&[94; 32]).unwrap(), presets::Minimal)
            .await
            .unwrap();
        let descriptor = localhost(&server);
        let attacker = attacker_endpoint().await;
        // One answer read to the end: its size and time.
        let (_c, mut send, mut recv) = raw_session(&attacker, &descriptor).await;
        let t = std::time::Instant::now();
        send.write_all(&[GET_BLOCK, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 4]).await.unwrap();
        let (status, body) = read_resp(&mut recv).await;
        eprintln!(
            "AUD amplificación [{label}] GET_BLOCK leído entero: pedido de 13 bytes, respuesta {status} de {} KB en {:?}",
            body.len() >> 10,
            t.elapsed()
        );
        let before = rss();
        let mut held = Vec::new();
        // One endpoint each: since ZQ-07b one endpoint holds at most
        // MAX_SESSIONS_PER_ENDPOINT sessions, so this is what a Sybil pins.
        for _ in 0..sessions {
            let attacker = attacker_endpoint().await;
            let (connection, mut send, recv) = raw_session(&attacker, &descriptor).await;
            send.write_all(&[GET_BLOCK, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 4]).await.unwrap();
            held.push((connection, send, recv, attacker));
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        let grown = rss().saturating_sub(before);
        eprintln!(
            "AUD amplificación [{label}] {sessions} conexiones piden GET_BLOCK y no leen: +{} MB en el proceso del nodo ({} KB por conexión), permisos libres {}",
            grown >> 20,
            (grown >> 10) / sessions as u64,
            state.work.available_permits()
        );
        drop(held);
        tokio::time::sleep(Duration::from_secs(3)).await;
        eprintln!(
            "AUD amplificación [{label}] tras cerrar las conexiones: {} MB sobre el inicio",
            rss().saturating_sub(before) >> 20
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn aud_amplification_get_block_full_blocks() {
        unread_answers(800_000, 12, "bloques llenos").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn aud_amplification_get_block_small_blocks_control() {
        unread_answers(200, 12, "bloques chicos").await;
    }
}
