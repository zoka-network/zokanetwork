//! Servidor Stratum de Zoka Quantic (`docs/QUANTIC-POOL-DE-MINERIA.md`): XMRig,
//! y cualquier minero `rx/0` que hable el protocolo de pools de Monero, mina
//! contra este nodo.
//!
//! - `login` con una dirección de Quantic, completa o corta (la corta se
//!   resuelve con el directorio del nodo): el coinbase le paga a esa. Si el
//!   login no es una dirección, a la de `--quantic-mine-to` del nodo.
//! - Cada conexión tiene su propio extranonce (los 32 bits de arriba del nonce
//!   del encabezado), así que recorre su propio espacio sin tocar el coinbase.
//! - `job`: el bloque de trabajo de 76 bytes con el nonce en cero, la semilla
//!   de RandomX de la época, la altura y el objetivo de los aciertos (16 veces
//!   más fácil que el de la red, para ver que el minero trabaja).
//! - `submit`: el nodo recalcula el hash. Si no coincide con el del minero, el
//!   formato no es el que el minero cree y se rechaza; si alcanza el objetivo
//!   de la red, el bloque va al runtime, que lo aplica y lo publica.
//!
//! Escucha en `127.0.0.1` salvo que se pida otra cosa: abrirlo a la red local
//! es una decisión de quien corre el nodo.
//!
//! El protocolo es uno solo; lo que cambia con la cadena (con qué dirección
//! cobra un login, el bloque de trabajo y qué hacer con uno encontrado) es un
//! [`Backend`]: el de Ironwood está acá y el del pool STARK en `stark_stratum`.
//!
//! **Modo pool** (`serve --pool`, [`Backend::pool_mode`]): un solo trabajo
//! para todas las conexiones, cuyo coinbase reparte el backend. Cada conexión
//! entra con una dirección, tiene su propia dificultad ([`Vardiff`]: un
//! acierto cada [`POOL_SHARE_SECS`]) y sus propios ids de trabajo, y cada
//! acierto se le anota a su dirección con el peso de su dificultad. Hay un
//! tope de conexiones por IP y se corta a quien manda aciertos inválidos.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use num_bigint::BigUint;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use zoka_quantic::address::Recipient;
use zoka_quantic::{Network, QuanticAddress};

use super::{difficulty, mempool, miner, network_for_chain};
use crate::mining::pow::{self, PowEngine};
use crate::storage::RocksDbStorage;
use crate::types::{Block, Signature};

/// Los aciertos son tantas veces más fáciles que un bloque.
pub const SHARE_FACTOR_BITS: usize = 4;
/// Una plantilla se rehace al cambiar la punta o pasado este tiempo (para
/// sumar transferencias del mempool y mover la hora).
pub const TEMPLATE_REFRESH: Duration = Duration::from_secs(30);
/// Direcciones de cobro distintas a la vez: cada una necesita su coinbase
/// (una prueba Halo 2) en cada plantilla.
pub const MAX_PAYOUT_ADDRESSES: usize = 16;
/// Trabajos viejos que todavía aceptan aciertos (los que llegan tarde).
const RECENT_JOBS: usize = 8;
/// The accepted shares one job keeps against replays (ZQ-09C), about a
/// megabyte. More than a job ever gets: it takes shares for [`RECENT_JOBS`]
/// refreshes at most, and in a pool each connection sends one every
/// [`POOL_SHARE_SECS`]. A full job takes no more, as if it were stale.
const MAX_JOB_SHARES: usize = 1 << 16;
/// Una línea de JSON más larga que esto no es de un minero.
const MAX_LINE_BYTES: usize = 8 * 1024;
/// Conexiones a la vez. Abierto a la red local, nadie llena el nodo de
/// sesiones: la que pasa el tope se cierra al aceptarla.
pub const MAX_CONNECTIONS: usize = 256;
/// Modo pool: cada cuánto debería mandar un acierto cada conexión.
pub const POOL_SHARE_SECS: u64 = 15;
/// Modo pool: la dificultad con la que empieza una conexión, unos segundos
/// de una CPU con un hilo. La ajusta [`Vardiff`].
pub const POOL_START_DIFFICULTY: u64 = 8_192;
/// Modo pool: conexiones a la vez, y desde una misma IP (una /64 en IPv6).
/// Una granja detrás de una IP usa xmrig-proxy (`docs/XMRIG-PROXY.md`).
pub const POOL_MAX_CONNECTIONS: usize = 1024;
pub const POOL_MAX_PER_IP: usize = 16;
/// A connection has this long to send its login. XMRig sends it as soon as
/// it connects (behind the TLS proxy too: the proxy dials the Stratum only
/// after its own handshake). Bug bounty 26/12/2026 (ZQ-09D): before, a socket
/// that never sent a byte kept its slot for as long as it stayed open.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);
/// Pool mode: a logged-in connection without an accepted share for this long
/// is closed. Vardiff asks for a share every [`POOL_SHARE_SECS`] and halves
/// its difficulty down to the floor (4,096 hashes) when they do not come, so
/// even a 25 H/s CPU misses the window less than once in a hundred times. A
/// `keepalived` does not count: holding a slot of the pool costs work, which
/// the pool then pays for like any other. Outside pool mode there is no such
/// limit: a solo miner's shares (a 16th of a block) can be hours apart.
pub const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Pool mode: connections still without a login, at once and from one IP.
/// They count apart from the rest (ZQ-09D): with [`LOGIN_TIMEOUT`], idle
/// sockets can neither pile up nor last.
pub const POOL_MAX_PENDING: usize = 64;
pub const POOL_MAX_PENDING_PER_IP: usize = 4;
/// Modo pool: aciertos inválidos (no los viejos) que se le pasan a una
/// conexión mientras sean menos de la mitad de los buenos. Después se corta.
pub const POOL_INVALID_LIMIT: u32 = 10;
/// El vardiff mide al menos este tiempo, o estos aciertos, antes de cambiar.
const VARDIFF_SECS: f64 = 60.0;
const VARDIFF_SHARES: u32 = 16;
/// Una conexión sin aciertos en este tiempo baja a la mitad su dificultad.
const VARDIFF_IDLE: Duration = Duration::from_secs(4 * POOL_SHARE_SECS);
/// El error de un acierto de un trabajo que ya no está: le pasa a cualquiera
/// después de un bloque, así que no cuenta como inválido.
const STALE: &str = "unknown or stale job";

/// Quién mina en una conexión del pool: la dirección a la que se le anotan
/// los aciertos (la clave de su cuenta) y el nombre del trabajador.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PoolMiner {
    pub key: String,
    pub worker: String,
}

/// La dificultad más baja de un acierto: la del objetivo más fácil que admite
/// la red. En una red más fácil que eso (regtest), la de la red.
pub fn pool_min_difficulty() -> u64 {
    u64::try_from(difficulty::work_for_target(&difficulty::max_target())).unwrap_or(u64::MAX)
}

/// La dificultad de una conexión del pool, que se ajusta para un acierto cada
/// [`POOL_SHARE_SECS`]: mide al menos [`VARDIFF_SECS`] (o [`VARDIFF_SHARES`]
/// aciertos, para subir rápido a un minero grande), cambia como mucho 4 veces
/// por vez y no se mueve por menos del 30 %. Queda entre
/// [`pool_min_difficulty`] y la de la red: un acierto nunca es más difícil
/// que un bloque.
#[derive(Clone, Debug)]
pub struct Vardiff {
    difficulty: u64,
    since: Instant,
    shares: u32,
}

impl Vardiff {
    pub fn new(now: Instant) -> Self {
        Self {
            difficulty: POOL_START_DIFFICULTY,
            since: now,
            shares: 0,
        }
    }

    /// La dificultad de los aciertos sobre un trabajo cuya red pide
    /// `network`.
    pub fn effective(&self, network: u128) -> u64 {
        let ceiling = u64::try_from(network).unwrap_or(u64::MAX).max(1);
        self.difficulty.clamp(pool_min_difficulty().min(ceiling), ceiling)
    }

    /// Un acierto aceptado. Devuelve si cambió la dificultad.
    pub fn share(&mut self, now: Instant, network: u128) -> bool {
        self.shares += 1;
        let elapsed = now.saturating_duration_since(self.since).as_secs_f64();
        if self.shares < VARDIFF_SHARES && elapsed < VARDIFF_SECS {
            return false;
        }
        let per_share = elapsed.max(0.001) / f64::from(self.shares);
        let factor = (POOL_SHARE_SECS as f64 / per_share).clamp(0.25, 4.0);
        self.since = now;
        self.shares = 0;
        self.retarget(factor, network)
    }

    /// Sin aciertos desde hace [`VARDIFF_IDLE`]: a la mitad. Devuelve si
    /// cambió.
    pub fn idle(&mut self, now: Instant, network: u128) -> bool {
        if self.shares > 0 || now.saturating_duration_since(self.since) < VARDIFF_IDLE {
            return false;
        }
        self.since = now;
        self.retarget(0.5, network)
    }

    fn retarget(&mut self, factor: f64, network: u128) -> bool {
        let before = self.effective(network);
        let wanted = (before as f64 * factor).round().clamp(1.0, u64::MAX as f64) as u64;
        let ceiling = u64::try_from(network).unwrap_or(u64::MAX).max(1);
        let wanted = wanted.clamp(pool_min_difficulty().min(ceiling), ceiling);
        if (wanted as f64 - before as f64).abs() < before as f64 * 0.3 {
            return false;
        }
        self.difficulty = wanted;
        true
    }
}

/// El objetivo de un acierto de `difficulty`, nunca más difícil que el de la
/// red (`network`): un hash que hace un bloque siempre es un acierto.
pub fn share_target_for(difficulty: u64, network: &BigUint) -> BigUint {
    let target = (BigUint::from(1u32) << 256usize) / BigUint::from(difficulty.max(1)) - 1u32;
    target.max(network.clone())
}

/// Las conexiones de una misma IP cuentan juntas; en IPv6, las de una /64.
fn ip_key(ip: std::net::IpAddr) -> [u8; 16] {
    match ip {
        std::net::IpAddr::V4(v4) => v4.to_ipv6_mapped().octets(),
        std::net::IpAddr::V6(v6) => {
            let mut key = v6.octets();
            if v6.to_ipv4_mapped().is_none() {
                key[8..].fill(0);
            }
            key
        }
    }
}

/// Un bloque que encontró un minero del Stratum, para que lo publique el runtime.
pub struct FoundBlock {
    pub block: Block,
    pub reward_atoms: u64,
}

static FOUND: OnceLock<Mutex<Vec<FoundBlock>>> = OnceLock::new();

/// Los bloques encontrados desde la última vez (los toma el runtime).
pub fn take_found() -> Vec<FoundBlock> {
    FOUND
        .get()
        .and_then(|found| found.lock().ok().map(|mut found| std::mem::take(&mut *found)))
        .unwrap_or_default()
}

fn push_found(found: FoundBlock) {
    if let Ok(mut list) = FOUND.get_or_init(Default::default).lock() {
        list.push(found);
    }
}

pub struct StratumConfig {
    pub bind: SocketAddr,
    pub default_address: Option<QuanticAddress>,
}

/// Lo que el Stratum necesita de una cadena. Todo corre en hilos de bloqueo
/// (`spawn_blocking`): puede esperar una prueba o un candado.
pub trait Backend: Send + Sync + 'static {
    fn chain_id(&self) -> &str;
    fn storage(&self) -> &RocksDbStorage;
    /// A qué dirección cobra un login, codificada: la clave de sus trabajos.
    fn payout_for(&self, login: &str) -> Result<String, String>;
    /// El bloque de `payout` sobre la punta, sin prueba de trabajo, y lo que
    /// cobra (subsidio y comisiones; el premine no cuenta).
    fn template(&self, payout: &str) -> Result<(Block, u64), String>;
    /// Un bloque que alcanzó el objetivo de la red, con su prueba de trabajo
    /// y la dificultad de la red de su trabajo (el pool mide con ella el
    /// esfuerzo del bloque). Devuelve si cuenta como hallado: el backend
    /// STARK lo importa en el momento y solo cuenta el que queda canónico
    /// (una segunda solución del mismo trabajo queda como rama lateral).
    fn found(&self, block: Block, reward_atoms: u64, network_difficulty: u128) -> bool;
    /// Si el nodo puede darle trabajo a un minero ahora. Un nodo que todavía
    /// baja la cadena lo haría minar sobre una punta vieja: trabajo tirado y
    /// ramas que nadie sigue. Con un error, el login lo rechaza con el motivo
    /// y XMRig reintenta solo.
    fn ready(&self) -> Result<(), String> {
        Ok(())
    }
    /// Cada cuánto se rehace una plantilla aunque la punta no cambie.
    fn template_refresh(&self) -> Duration {
        TEMPLATE_REFRESH
    }
    /// Direcciones de cobro distintas a la vez (cada una, una plantilla).
    fn max_payout_addresses(&self) -> usize {
        MAX_PAYOUT_ADDRESSES
    }
    /// Modo pool (`serve --pool`): todos los logins minan la misma plantilla
    /// ([`Self::payout_for`] da la misma clave), cada conexión con su
    /// dificultad, y los aciertos van a la cuenta de [`Self::pool_share`].
    fn pool_mode(&self) -> bool {
        false
    }
    /// Modo pool: quién es un login (tiene que ser una dirección) y su
    /// trabajador (el `rigid` de XMRig o la contraseña).
    fn pool_login(&self, _login: &str, _worker: &str) -> Result<PoolMiner, String> {
        Err("this node runs no pool".to_string())
    }
    /// Modo pool: se abrió (`true`) o se cerró una conexión de `miner`.
    fn pool_connection(&self, _miner: &PoolMiner, _open: bool) {}
    /// Modo pool: un acierto aceptado de `difficulty`, con la red en
    /// `network`. Llega antes que el bloque que pueda completar.
    fn pool_share(&self, _miner: &PoolMiner, _difficulty: u64, _network: u128) {}
    /// Modo pool: un acierto rechazado; `stale` si era de un trabajo que ya
    /// no está (le pasa a cualquiera después de un bloque). Solo se cuenta.
    fn pool_rejected(&self, _miner: &PoolMiner, _stale: bool) {}
    /// Modo pool: cambió la punta (y una vez al arrancar), antes de rehacer
    /// la plantilla sobre ella. El pool revisa ahí sus bloques.
    fn tip_changed(&self) {}
    /// Modo pool: cerca de una vez por segundo (guarda lo que cambió).
    fn tick(&self) {}
    /// Whether the job of `payout` has to be rebuilt now although the tip did
    /// not change: in pool mode, a template made before anyone had a share
    /// (bug bounty 26/12/2026, #22).
    fn template_outdated(&self, _payout: &str) -> bool {
        false
    }
}

/// La cadena de Ironwood: el mempool y el runtime del nodo de siempre.
struct IronwoodBackend {
    chain_id: String,
    network: Network,
    storage: Arc<RocksDbStorage>,
    default_address: Option<QuanticAddress>,
}

impl Backend for IronwoodBackend {
    fn chain_id(&self) -> &str {
        &self.chain_id
    }

    fn storage(&self) -> &RocksDbStorage {
        &self.storage
    }

    fn payout_for(&self, login: &str) -> Result<String, String> {
        let login = login.trim();
        let address = match Recipient::decode_for(login, self.network) {
            Ok(Recipient::Full(full)) => full,
            Ok(Recipient::Short(short)) => super::directory::lookup(&self.storage, &short)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "this node does not know that short address: publish it first".to_string())?,
            // Parece una dirección de Zoka Quantic pero no es de esta red (o
            // está mal copiada): cobrarle a la del nodo sería minar para otro
            // sin que el minero se entere.
            Err(error) if looks_like_quantic_address(login) => {
                return Err(format!("that is not a {} address: {error}", self.network.address_prefix()))
            }
            Err(_) => self
                .default_address
                .clone()
                .ok_or_else(|| "login with your Zoka Quantic address".to_string())?,
        };
        Ok(address.encode())
    }

    /// Una prueba Halo 2 del coinbase, alrededor de un segundo.
    fn template(&self, payout: &str) -> Result<(Block, u64), String> {
        let payout = QuanticAddress::decode_for(payout, self.network).map_err(|e| e.to_string())?;
        let transactions = mempool::global()
            .lock()
            .map(|pool| pool.select(super::runtime::MINER_MAX_BLOCK_ACTIONS))
            .unwrap_or_default();
        let (block, validated) = miner::build_template(
            &self.storage,
            &self.chain_id,
            &payout,
            super::runtime::proving_key(),
            transactions,
            super::runtime::now_secs(),
        )?;
        let pays_the_premine = block.header.block_height == super::GENESIS_HEIGHT
            && super::consensus_params(self.network).premine.is_some();
        let reward_atoms = if pays_the_premine {
            0
        } else {
            validated.minted.saturating_add(validated.fees)
        };
        Ok((block, reward_atoms))
    }

    /// Lo importa el runtime después: se cuenta al encolarlo, como siempre.
    fn found(&self, block: Block, reward_atoms: u64, _network_difficulty: u128) -> bool {
        push_found(FoundBlock { block, reward_atoms });
        true
    }
}

struct Job {
    id: String,
    block: Block,
    reward_atoms: u64,
    network_target: BigUint,
    /// El trabajo esperado de un bloque con `network_target`.
    network_difficulty: u128,
    share_target: BigUint,
    seed: Vec<u8>,
    tip: String,
    created: Instant,
    /// The nonces (extranonce and nonce) of the shares accepted on this job.
    /// They live and go with the job, so a share is credited once for as
    /// long as its job takes shares (ZQ-09C).
    seen: Mutex<HashSet<u64>>,
}

impl Job {
    /// The nonces of the shares accepted on this job ([`Job::seen`]).
    fn accepted(&self) -> Result<std::sync::MutexGuard<'_, HashSet<u64>>, String> {
        self.seen.lock().map_err(|_| "shares lock poisoned".to_string())
    }

    fn blob(&self, chain_id: &str, extranonce: u32) -> Vec<u8> {
        let header = &self.block.header;
        pow::quantic_pow_blob_without_nonce(
            chain_id,
            &header.prev_hash,
            &header.merkle_root,
            &header.state_root,
            header.block_height,
            header.timestamp,
            extranonce,
        )
    }

    /// El trabajo como lo recibe una conexión: `job_id` es el suyo (en modo
    /// pool, uno por dificultad) y `share_target` el de sus aciertos.
    fn notification(&self, chain_id: &str, extranonce: u32, job_id: &str, share_target: &BigUint) -> Value {
        // XMRig lee el objetivo de 8 bytes como un entero little endian y lo
        // compara con los 8 bytes de arriba del hash.
        let target64 = u64::try_from(share_target >> 192usize).unwrap_or(u64::MAX);
        json!({
            "blob": hex::encode(self.blob(chain_id, extranonce)),
            "job_id": job_id,
            "target": hex::encode(target64.to_le_bytes()),
            "algo": "rx/0",
            "height": self.block.header.block_height,
            "seed_hash": hex::encode(&self.seed),
        })
    }
}

struct Hub {
    chain_id: String,
    backend: Arc<dyn Backend>,
    /// El trabajo vigente de cada dirección de cobro.
    current: Mutex<HashMap<String, Arc<Job>>>,
    /// Los últimos trabajos por id, para los aciertos que llegan tarde.
    recent: Mutex<VecDeque<Arc<Job>>>,
    /// Conexiones activas por dirección de cobro.
    miners: Mutex<HashMap<String, usize>>,
    next_extranonce: AtomicU32,
    next_job: AtomicU64,
    engine: Mutex<Option<(Vec<u8>, Box<dyn PowEngine>)>>,
    jobs: broadcast::Sender<String>,
    accepted: AtomicU64,
    rejected: AtomicU64,
    blocks: AtomicU64,
    /// Modo pool ([`Backend::pool_mode`]).
    pool: bool,
    /// Modo pool: conexiones abiertas por IP ([`ip_key`]), y las que todavía
    /// no hicieron login.
    admissions: Mutex<Admissions>,
    limits: Limits,
}

/// The time limits of a connection and the ceiling of those without a login
/// (the tests shorten them).
#[derive(Clone, Copy, Debug)]
struct Limits {
    login_timeout: Duration,
    idle_timeout: Duration,
    max_pending: usize,
    max_pending_per_ip: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            login_timeout: LOGIN_TIMEOUT,
            idle_timeout: POOL_IDLE_TIMEOUT,
            max_pending: POOL_MAX_PENDING,
            max_pending_per_ip: POOL_MAX_PENDING_PER_IP,
        }
    }
}

/// Pool mode: the connections open by IP, and those still without a login.
#[derive(Default)]
struct Admissions {
    per_ip: HashMap<[u8; 16], usize>,
    pending: usize,
    pending_per_ip: HashMap<[u8; 16], usize>,
}

fn decrement(map: &mut HashMap<[u8; 16], usize>, ip: [u8; 16]) {
    if let Some(count) = map.get_mut(&ip) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            map.remove(&ip);
        }
    }
}

/// Pool mode: a connection's place in [`Admissions`]. Its place among those
/// without a login is given back at its login; the rest, when it closes.
struct Admission {
    hub: Arc<Hub>,
    ip: [u8; 16],
    pending: bool,
}

impl Admission {
    fn logged_in(&mut self) {
        if std::mem::take(&mut self.pending) {
            if let Ok(mut open) = self.hub.admissions.lock() {
                open.pending = open.pending.saturating_sub(1);
                decrement(&mut open.pending_per_ip, self.ip);
            }
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        self.logged_in();
        if let Ok(mut open) = self.hub.admissions.lock() {
            decrement(&mut open.per_ip, self.ip);
        }
    }
}

impl Hub {
    fn new(backend: Arc<dyn Backend>) -> Self {
        let (jobs, _) = broadcast::channel(64);
        Self {
            chain_id: backend.chain_id().to_string(),
            pool: backend.pool_mode(),
            admissions: Mutex::new(Admissions::default()),
            limits: Limits::default(),
            backend,
            current: Mutex::new(HashMap::new()),
            recent: Mutex::new(VecDeque::new()),
            miners: Mutex::new(HashMap::new()),
            next_extranonce: AtomicU32::new(rand::random::<u32>() | 1),
            next_job: AtomicU64::new(1),
            engine: Mutex::new(None),
            jobs,
            accepted: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            blocks: AtomicU64::new(0),
        }
    }

    /// Arma el trabajo de `payout` sobre la punta actual.
    fn build_job(&self, payout: &str) -> Result<Arc<Job>, String> {
        let (block, reward_atoms) = self.backend.template(payout)?;
        let storage = self.backend.storage();
        // The header only: a job is built at every new tip and every few
        // seconds, and a full parent is ~12 MB.
        let parent = storage
            .get_block_header(&block.header.prev_hash)
            .map_err(|e| format!("{e:?}"))?
            .unwrap_or_else(|| crate::state::chain::genesis_parent_for(&self.chain_id).header);
        let compact = super::compact_target_for_child(storage, &self.chain_id, &parent)
            .map_err(|e| e.to_string())?;
        let network_target = difficulty::from_compact(compact);
        // Más fácil que un bloque, pero nunca más difícil: en una red con
        // dificultad por debajo del piso (regtest) el tope no puede ganarle.
        let share_target = (&network_target << SHARE_FACTOR_BITS)
            .min(difficulty::max_target())
            .max(network_target.clone());
        let seed = pow::epoch_seed(&self.chain_id, block.header.block_height);
        let job = Arc::new(Job {
            id: format!("{:x}", self.next_job.fetch_add(1, Ordering::Relaxed)),
            tip: block.header.prev_hash.clone(),
            block,
            reward_atoms,
            network_difficulty: difficulty::work_for_target(&network_target),
            network_target,
            share_target,
            seed,
            created: Instant::now(),
            seen: Mutex::new(HashSet::new()),
        });
        if let Ok(mut recent) = self.recent.lock() {
            recent.push_back(Arc::clone(&job));
            while recent.len() > RECENT_JOBS * self.backend.max_payout_addresses() {
                recent.pop_front();
            }
        }
        Ok(job)
    }

    fn job_for(&self, payout: &str) -> Result<Arc<Job>, String> {
        if let Some(job) = self.current.lock().ok().and_then(|jobs| jobs.get(payout).cloned()) {
            return Ok(job);
        }
        let job = self.build_job(payout)?;
        if let Ok(mut jobs) = self.current.lock() {
            jobs.insert(payout.to_string(), Arc::clone(&job));
        }
        Ok(job)
    }

    fn find_job(&self, id: &str) -> Option<Arc<Job>> {
        self.recent.lock().ok()?.iter().rev().find(|job| job.id == id).cloned()
    }

    fn hash(&self, seed: &[u8], blob: &[u8]) -> Result<Vec<u8>, String> {
        let mut engine = self.engine.lock().map_err(|_| "pow engine lock poisoned".to_string())?;
        if engine.as_ref().map(|(cached, _)| cached.as_slice()) != Some(seed) {
            let algorithm = crate::economics::pow_algorithm_for_chain(&self.chain_id);
            let built = pow::build_engine(algorithm, seed).map_err(|e| e.to_string())?;
            *engine = Some((seed.to_vec(), built));
        }
        let (_, engine) = engine.as_ref().expect("built above");
        engine.calculate_hash(blob).map_err(|e| e.to_string())
    }

    /// Arma el verificador de la época de `seed` antes del primer acierto: el
    /// dataset de RandomX (uno por proceso, el mismo que valida los bloques)
    /// tarda decenas de segundos y XMRig esperaría la respuesta todo ese
    /// tiempo. No espera el candado: si está tomado, alguien ya lo arma o lo usa.
    fn warm(self: &Arc<Self>, seed: &[u8]) {
        let ready = match self.engine.try_lock() {
            Ok(engine) => engine.as_ref().map(|(cached, _)| cached.as_slice()) == Some(seed),
            Err(_) => true,
        };
        if !ready {
            let hub = Arc::clone(self);
            let seed = seed.to_vec();
            tokio::task::spawn_blocking(move || {
                if let Err(error) = hub.hash(&seed, &[0; pow::QUANTIC_POW_BLOB_BYTES]) {
                    tracing::warn!(target: "zoka.stratum", "pow verifier not built: {error}");
                }
            });
        }
    }

    /// Un acierto sobre `job` que tiene que alcanzar `share_target` (el de la
    /// conexión). En modo pool, `credit` dice a quién se le anota y con qué
    /// dificultad, antes de entregar el bloque que complete. Devuelve si
    /// encontró un bloque.
    fn submit(
        &self,
        job: &Job,
        share_target: &BigUint,
        credit: Option<(&PoolMiner, u64)>,
        extranonce: u32,
        nonce_hex: &str,
        result_hex: &str,
    ) -> Result<bool, String> {
        let nonce_bytes: [u8; 4] = hex::decode(nonce_hex.trim())
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| "nonce must be 4 bytes of hex".to_string())?;
        let nonce = (u64::from(extranonce) << 32) | u64::from(u32::from_le_bytes(nonce_bytes));
        // Bug bounty 26/12/2026 (ZQ-09C): before, every submission entered
        // one set of nonces for all jobs, wrong ones too, and the set was
        // emptied whole past 100,000: junk could empty it and a share be
        // credited twice. Now only a share that reaches its target enters,
        // in its own job's set, which goes with the job.
        if job.accepted()?.contains(&nonce) {
            return Err("duplicate share".to_string());
        }
        let header = &job.block.header;
        let blob = pow::build_quantic_pow_input(
            &self.chain_id,
            &header.prev_hash,
            &header.merkle_root,
            &header.state_root,
            header.block_height,
            header.timestamp,
            nonce,
        );
        let hash = self.hash(&job.seed, &blob)?;
        if !result_hex.trim().is_empty() && hex::encode(&hash) != result_hex.trim().to_ascii_lowercase() {
            return Err("the result does not match the node's hash of that nonce".to_string());
        }
        if !difficulty::hash_meets_target(&hash, share_target) {
            return Err("low difficulty share".to_string());
        }
        {
            // Checked again under the lock: the same share may have come
            // twice at once.
            let mut seen = job.accepted()?;
            if seen.len() >= MAX_JOB_SHARES {
                return Err(STALE.to_string());
            }
            if !seen.insert(nonce) {
                return Err("duplicate share".to_string());
            }
        }
        if let Some((miner, weight)) = credit {
            self.backend.pool_share(miner, weight, job.network_difficulty);
        }
        if !difficulty::hash_meets_target(&hash, &job.network_target) {
            return Ok(false);
        }
        let mut block = job.block.clone();
        block.header.nonce = nonce;
        block.header.seal = Signature(hash);
        block.header.hash = block.compute_hash();
        if self.backend.found(block, job.reward_atoms, job.network_difficulty) {
            self.blocks.fetch_add(1, Ordering::Relaxed);
        }
        Ok(true)
    }
}

/// Empieza como una dirección de alguna red de Zoka Quantic (`zq1`, `zqtest1`,
/// `zqregtest1`). Un login así que no se decodifica en esta red es un error del
/// minero, no un nombre de trabajador.
pub(crate) fn looks_like_quantic_address(login: &str) -> bool {
    [Network::Mainnet, Network::Testnet, Network::Regtest]
        .iter()
        .any(|network| login.starts_with(network.address_prefix()))
}

/// Lo que muestra `GET /quantic/stratum`.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct StratumStatus {
    /// Dónde se le pidió escuchar (`--stratum`). Con esto y sin `listening`
    /// ni `error`, el Stratum está arrancando: se abre al final del arranque
    /// del nodo, cerca de un minuto después.
    pub configured: Option<String>,
    pub listening: Option<String>,
    /// Por qué no se pudo abrir, si falló.
    pub error: Option<String>,
    pub miners: usize,
    pub accepted_shares: u64,
    pub rejected_shares: u64,
    pub blocks_found: u64,
}

static HUB: OnceLock<Arc<Hub>> = OnceLock::new();
static CONFIGURED: OnceLock<String> = OnceLock::new();
static FAILED: OnceLock<String> = OnceLock::new();

/// El nodo arrancó con `--stratum`. Se marca antes de lanzar el servidor, para
/// que la API distinga «arrancando» de «sin Stratum».
pub fn mark_configured(bind: SocketAddr) {
    let _ = CONFIGURED.set(bind.to_string());
}

/// El servidor no pudo arrancar: la API lo dice en vez de quedar «arrancando».
pub fn mark_failed(error: &str) {
    let _ = FAILED.set(error.to_string());
}

pub fn status() -> StratumStatus {
    let mut status = StratumStatus {
        configured: CONFIGURED.get().cloned(),
        listening: LISTENING.get().cloned(),
        error: FAILED.get().cloned(),
        ..StratumStatus::default()
    };
    if let Some(hub) = HUB.get() {
        status.miners = hub.miners.lock().map(|miners| miners.values().sum()).unwrap_or(0);
        status.accepted_shares = hub.accepted.load(Ordering::Relaxed);
        status.rejected_shares = hub.rejected.load(Ordering::Relaxed);
        status.blocks_found = hub.blocks.load(Ordering::Relaxed);
    }
    status
}

static LISTENING: OnceLock<String> = OnceLock::new();

/// Escucha mineros de la cadena de Ironwood hasta que se apague el nodo.
pub async fn serve(config: StratumConfig, storage: Arc<RocksDbStorage>, chain_id: String) -> Result<(), String> {
    let network = network_for_chain(&chain_id).ok_or_else(|| format!("{chain_id} is not a Quantic chain"))?;
    let backend = IronwoodBackend {
        chain_id,
        network,
        storage,
        default_address: config.default_address,
    };
    serve_backend(config.bind, Arc::new(backend)).await
}

/// Escucha mineros de la cadena de `backend` hasta que se apague el nodo.
pub async fn serve_backend(bind: SocketAddr, backend: Arc<dyn Backend>) -> Result<(), String> {
    // XMRig calcula RandomX (rx/0): en una cadena que hashea con otra cosa
    // (regtest usa SHA3 para ir rápido) ningún acierto coincidiría.
    let chain_id = backend.chain_id();
    if !crate::economics::chain_uses_randomx(chain_id) {
        return Err(format!(
            "stratum: {chain_id} does not use RandomX (regtest hashes with SHA3); XMRig can only mine the Quantic testnet or mainnet"
        ));
    }
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|e| format!("stratum: cannot listen on {bind}: {e}"))?;
    let _ = LISTENING.set(bind.to_string());
    serve_listener(listener, backend).await
}

/// El servidor sobre un puerto ya abierto. No mira si la cadena usa RandomX:
/// eso lo hace [`serve_backend`] (las pruebas usan regtest, con su SHA3).
pub(crate) async fn serve_listener(listener: TcpListener, backend: Arc<dyn Backend>) -> Result<(), String> {
    let hub = Arc::new(Hub::new(backend));
    let _ = HUB.set(Arc::clone(&hub));
    serve_hub(listener, hub).await
}

/// [`serve_listener`] with a hub of its own (the tests keep it to look in).
async fn serve_hub(listener: TcpListener, hub: Arc<Hub>) -> Result<(), String> {
    let next = hub.backend.storage().get_chain_height().unwrap_or(0).saturating_add(1);
    hub.warm(&pow::epoch_seed(&hub.chain_id, next));
    tokio::spawn(refresh_templates(Arc::clone(&hub)));
    if let Ok(bind) = listener.local_addr() {
        tracing::info!(target: "zoka.stratum", "Stratum listening on {bind}");
    }
    let total = if hub.pool { POOL_MAX_CONNECTIONS } else { MAX_CONNECTIONS };
    let slots = Arc::new(tokio::sync::Semaphore::new(total));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(target: "zoka.stratum", "accept failed: {error}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
            tracing::debug!(target: "zoka.stratum", "miner {peer}: too many connections");
            drop(stream);
            continue;
        };
        // Modo pool: un tope por IP, para que nadie ocupe todas las conexiones,
        // y otro más bajo para las que todavía no hicieron login.
        let admission = if hub.pool {
            match hub.admit(ip_key(peer.ip())) {
                Ok(admission) => Some(admission),
                Err(why) => {
                    tracing::debug!(target: "zoka.stratum", "miner {peer}: {why}");
                    drop(stream);
                    continue;
                }
            }
        } else {
            None
        };
        let hub = Arc::clone(&hub);
        tokio::spawn(async move {
            if let Err(error) = session(hub, stream, admission).await {
                tracing::debug!(target: "zoka.stratum", "miner {peer}: {error}");
            }
            drop(slot);
        });
    }
}

impl Hub {
    /// Pool mode: a place for a new connection from `ip`, or why there is
    /// none: [`POOL_MAX_PER_IP`] open, or too many still without a login.
    fn admit(self: &Arc<Self>, ip: [u8; 16]) -> Result<Admission, &'static str> {
        let mut open = self.admissions.lock().map_err(|_| "admissions lock poisoned")?;
        if open.per_ip.get(&ip).copied().unwrap_or(0) >= POOL_MAX_PER_IP {
            return Err("too many connections from that IP");
        }
        if open.pending >= self.limits.max_pending
            || open.pending_per_ip.get(&ip).copied().unwrap_or(0) >= self.limits.max_pending_per_ip
        {
            return Err("too many connections waiting for their login");
        }
        *open.per_ip.entry(ip).or_default() += 1;
        *open.pending_per_ip.entry(ip).or_default() += 1;
        open.pending += 1;
        Ok(Admission {
            hub: Arc::clone(self),
            ip,
            pending: true,
        })
    }
}

/// Clears cached jobs and pauses Stratum template refreshes while the node is
/// not ready (partitioned or behind peers); returns whether mining may proceed.
fn pause_on_not_ready(hub: &Hub, ready: Result<(), String>, paused: &mut bool) -> bool {
    match ready {
        Ok(()) => {
            if *paused {
                tracing::info!(target: "zoka.stratum", "Stratum mining resumed");
                *paused = false;
            }
            true
        }
        Err(reason) => {
            if let Ok(mut jobs) = hub.current.lock() {
                jobs.clear();
            }
            if !*paused {
                tracing::warn!(target: "zoka.stratum", "Stratum mining paused: {reason}");
                *paused = true;
            }
            false
        }
    }
}

/// Rehace las plantillas de las direcciones con mineros cuando cambia la punta
/// o pasa [`TEMPLATE_REFRESH`], y avisa a las conexiones.
async fn refresh_templates(hub: Arc<Hub>) {
    // Modo pool: la punta que el pool ya revisó.
    let mut reviewed: Option<String> = None;
    let mut paused = false;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        // Una cadena vacía no tiene punta guardada (dice "0"): sus plantillas
        // van sobre el padre sintético del génesis. Sin esto, cada vuelta las
        // daba por viejas y rehacía una prueba por segundo.
        let storage = hub.backend.storage();
        let tip = if storage.get_chain_height().unwrap_or(0) == 0 {
            crate::state::chain::genesis_parent_for(&hub.chain_id).header.hash
        } else {
            storage.get_last_block_hash().unwrap_or_default()
        };
        if hub.pool {
            // La cuenta del pool sigue a la punta antes de la plantilla nueva:
            // así esta les paga a los que el bloque de recién dejó anotados.
            if reviewed.as_deref() != Some(tip.as_str()) {
                let backend = Arc::clone(&hub.backend);
                if let Err(error) = tokio::task::spawn_blocking(move || backend.tip_changed()).await {
                    tracing::warn!(target: "zoka.stratum", "pool review failed: {error}");
                }
                reviewed = Some(tip.clone());
            }
            let backend = Arc::clone(&hub.backend);
            let _ = tokio::task::spawn_blocking(move || backend.tick()).await;
        }
        let refresh = hub.backend.template_refresh();
        let active: Vec<String> = hub
            .miners
            .lock()
            .map(|miners| miners.iter().filter(|(_, count)| **count > 0).map(|(address, _)| address.clone()).collect())
            .unwrap_or_default();
        if !active.is_empty() {
            let checker = Arc::clone(&hub);
            let ready = tokio::task::spawn_blocking(move || checker.backend.ready())
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            if !pause_on_not_ready(&hub, ready, &mut paused) {
                continue;
            }
        }
        for key in active {
            let stale = hub
                .current
                .lock()
                .ok()
                .and_then(|jobs| jobs.get(&key).cloned())
                .is_none_or(|job| job.tip != tip || job.created.elapsed() >= refresh);
            // Pool mode: the first template of a new pool pays the connected
            // miners; it gives way as soon as somebody has a share (#22).
            let outdated = hub.pool && !stale && {
                let backend = Arc::clone(&hub.backend);
                let payout = key.clone();
                tokio::task::spawn_blocking(move || backend.template_outdated(&payout))
                    .await
                    .unwrap_or(false)
            };
            if !stale && !outdated {
                continue;
            }
            let builder = Arc::clone(&hub);
            let payout = key.clone();
            match tokio::task::spawn_blocking(move || builder.build_job(&payout)).await {
                Ok(Ok(job)) => {
                    hub.warm(&job.seed);
                    // Not for an address whose last miner left meanwhile: its
                    // job would stay behind (miners, then current: the order
                    // of release_payout).
                    if let Ok(miners) = hub.miners.lock() {
                        if miners.contains_key(&key) {
                            if let Ok(mut jobs) = hub.current.lock() {
                                jobs.insert(key.clone(), job);
                            }
                        }
                    }
                    let _ = hub.jobs.send(key);
                }
                Ok(Err(error)) => tracing::warn!(target: "zoka.stratum", "template not built: {error}"),
                Err(error) => tracing::warn!(target: "zoka.stratum", "template task failed: {error}"),
            }
        }
    }
}

/// How much a [`LineReader`] asks the socket for at a time.
const READ_CHUNK: usize = 4 * 1024;

/// A miner's lines, none longer than [`MAX_LINE_BYTES`]. Bug bounty
/// 26/12/2026 (ZQ-09A): `BufReader::lines` keeps a line without a newline
/// whole until its newline comes, and the limit was checked only then: one
/// connection could fill the node's memory with a single endless line. This
/// one gives up as soon as the line passes the limit, holding at most the
/// limit and one chunk.
struct LineReader<R> {
    reader: R,
    buffer: Vec<u8>,
}

impl<R: AsyncRead + Unpin> LineReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            buffer: Vec::new(),
        }
    }

    /// The next line without its `\n` or `\r\n`, or `None` once the miner
    /// closed (a last line without a newline still counts). Cancel safe, as
    /// `Lines::next_line` is: what a cancelled call read stays in the buffer.
    async fn next_line(&mut self) -> std::io::Result<Option<String>> {
        loop {
            if let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let mut line: Vec<u8> = self.buffer.drain(..=end).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return text(line).map(Some);
            }
            if self.buffer.len() > MAX_LINE_BYTES {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "line too long"));
            }
            let mut chunk = [0u8; READ_CHUNK];
            let read = self.reader.read(&mut chunk).await?;
            if read == 0 {
                if self.buffer.is_empty() {
                    return Ok(None);
                }
                return text(std::mem::take(&mut self.buffer)).map(Some);
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }
}

fn text(line: Vec<u8>) -> std::io::Result<String> {
    String::from_utf8(line)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "stream did not contain valid UTF-8"))
}

async fn send(writer: &mut tokio::net::tcp::OwnedWriteHalf, message: &Value) -> Result<(), String> {
    let mut line = message.to_string();
    line.push('\n');
    writer.write_all(line.as_bytes()).await.map_err(|e| e.to_string())
}

/// Un trabajo como se le mandó a una conexión del pool: con su id propio, el
/// objetivo y la dificultad que pesan sus aciertos.
struct SentJob {
    wire: String,
    job: Arc<Job>,
    target: BigUint,
    difficulty: u64,
}

/// Lo que guarda una conexión del pool.
struct PoolSession {
    miner: PoolMiner,
    vardiff: Vardiff,
    /// Los últimos trabajos que se le mandaron, para sus aciertos.
    sent: VecDeque<SentJob>,
    next_wire: u64,
    valid: u32,
    invalid: u32,
}

impl PoolSession {
    fn new(miner: PoolMiner) -> Self {
        Self {
            miner,
            vardiff: Vardiff::new(Instant::now()),
            sent: VecDeque::new(),
            next_wire: 0,
            valid: 0,
            invalid: 0,
        }
    }
}

/// Lo que se le manda a una conexión de `job`, y la clave para no mandarle
/// dos veces lo mismo (XMRig se desconecta con un trabajo repetido): el id
/// del trabajo y, en modo pool, la dificultad. En modo pool el id es propio
/// de la conexión y queda anotado para sus aciertos.
fn job_params(hub: &Hub, job: &Arc<Job>, extranonce: u32, pool: &mut Option<PoolSession>) -> (Value, (String, u64)) {
    let Some(session) = pool.as_mut() else {
        return (
            job.notification(&hub.chain_id, extranonce, &job.id, &job.share_target),
            (job.id.clone(), 0),
        );
    };
    let difficulty = session.vardiff.effective(job.network_difficulty);
    let target = share_target_for(difficulty, &job.network_target);
    session.next_wire += 1;
    let wire = format!("{}-{:x}", job.id, session.next_wire);
    let params = job.notification(&hub.chain_id, extranonce, &wire, &target);
    // Bug bounty ZB-CGFWMH / ZB-ZKPR0P: never keep two live difficulty targets
    // for the same job template, or a miner can test both thresholds and earn
    // 2-5x its work by picking the highest difficulty each share passes.
    session.sent.retain(|sent| sent.job.id != job.id);
    session.sent.push_back(SentJob {
        wire,
        job: Arc::clone(job),
        target,
        difficulty,
    });
    while session.sent.len() > RECENT_JOBS {
        session.sent.pop_front();
    }
    (params, (job.id.clone(), difficulty))
}

/// La clave de [`job_params`] sin mandar nada.
fn job_key(job: &Job, pool: &Option<PoolSession>) -> (String, u64) {
    let difficulty = pool
        .as_ref()
        .map_or(0, |session| session.vardiff.effective(job.network_difficulty));
    (job.id.clone(), difficulty)
}

async fn session(hub: Arc<Hub>, stream: TcpStream, mut admission: Option<Admission>) -> Result<(), String> {
    let _ = stream.set_nodelay(true);
    let extranonce = hub.next_extranonce.fetch_add(1, Ordering::Relaxed);
    let mut payout: Option<String> = None;
    let mut pool: Option<PoolSession> = None;
    let result = session_loop(&hub, stream, extranonce, &mut payout, &mut pool, &mut admission).await;
    if let Some(session) = pool {
        hub.backend.pool_connection(&session.miner, false);
    }
    // Pase lo que pase, el minero deja de contar para su direccion de cobro.
    if let Some(key) = payout {
        if let Ok(mut miners) = hub.miners.lock() {
            release_payout(&mut miners, &hub, &key);
        }
    }
    result
}

async fn session_loop(
    hub: &Arc<Hub>,
    stream: TcpStream,
    extranonce: u32,
    payout: &mut Option<String>,
    pool: &mut Option<PoolSession>,
    admission: &mut Option<Admission>,
) -> Result<(), String> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = LineReader::new(reader);
    let mut jobs = hub.jobs.subscribe();
    let session_id = format!("{extranonce:08x}");
    // Bug bounty 26/12/2026 (ZQ-09D): the login comes within LOGIN_TIMEOUT
    // and, in pool mode, an accepted share within the idle limit after it
    // (or after the last one); otherwise the connection gives its slot back.
    let login_deadline = tokio::time::Instant::now() + hub.limits.login_timeout;
    let mut worked = tokio::time::Instant::now();
    // Mientras se contesta un acierto, los avisos de trabajo se acumulan, y
    // cada uno manda el trabajo vigente: XMRig, al ver dos veces el mismo, se
    // desconecta («duplicate job received, reconnect»).
    let mut sent_job: Option<(String, u64)> = None;
    // Modo pool: una conexión sin aciertos baja su dificultad.
    let mut idle = tokio::time::interval(Duration::from_secs(POOL_SHARE_SECS));
    idle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => return Ok(()),
                    Err(error) => return Err(error.to_string()),
                };
                if line.len() > MAX_LINE_BYTES {
                    return Err("line too long".to_string());
                }
                let request: Value = serde_json::from_str(&line).map_err(|_| "not JSON".to_string())?;
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let params = request.get("params").cloned().unwrap_or(Value::Null);
                // Modo pool: un acierto que cambió la dificultad de la conexión
                // le manda, después de la respuesta, el trabajo con la nueva.
                let mut retarget = false;
                let reply = match request.get("method").and_then(Value::as_str).unwrap_or("") {
                    "login" => {
                        let first = payout.is_none();
                        match login(hub, &params, payout, pool).await? {
                            Ok(job) => {
                                if first {
                                    if let Some(admission) = admission.as_mut() {
                                        admission.logged_in();
                                    }
                                    worked = tokio::time::Instant::now();
                                }
                                let (params, key) = job_params(hub, &job, extranonce, pool);
                                sent_job = Some(key);
                                json!({
                                    "id": id, "jsonrpc": "2.0", "error": null,
                                    "result": {"id": session_id, "job": params, "extensions": ["algo"], "status": "OK"}
                                })
                            }
                            Err(error) => {
                                let reply = json!({"id": id, "jsonrpc": "2.0", "error": {"code": -1, "message": error}});
                                if first {
                                    // XMRig no toma como fatal un inicio de sesión
                                    // rechazado: con la conexión abierta espera un
                                    // trabajo para siempre (pasó en el ensayo del 10/12,
                                    // con el nodo recién arrancado y todavía sin pares).
                                    // Cerrarla lo hace reintentar tras su pausa (5 s).
                                    send(&mut writer, &reply).await?;
                                    return Ok(());
                                }
                                reply
                            }
                        }
                    }
                    "submit" => {
                        let job_id = params.get("job_id").and_then(Value::as_str).unwrap_or("").to_string();
                        let nonce = params.get("nonce").and_then(Value::as_str).unwrap_or("").to_string();
                        let result = params.get("result").and_then(Value::as_str).unwrap_or("").to_string();
                        // En modo pool, solo los trabajos que se le mandaron a esta
                        // conexión, con su objetivo; si no, cualquiera reciente.
                        let target = match pool.as_ref() {
                            Some(session) => session
                                .sent
                                .iter()
                                .rev()
                                .find(|sent| sent.wire == job_id)
                                .map(|sent| (Arc::clone(&sent.job), sent.target.clone(), Some((session.miner.clone(), sent.difficulty)))),
                            None if hub.pool => None,
                            None => hub.find_job(&job_id).map(|job| {
                                let target = job.share_target.clone();
                                (job, target, None)
                            }),
                        };
                        let checked = match target {
                            None if hub.pool && pool.is_none() => Err("log in first".to_string()),
                            None => Err(STALE.to_string()),
                            Some((job, target, credit)) => {
                                let checker = Arc::clone(hub);
                                tokio::task::spawn_blocking(move || {
                                    checker.submit(&job, &target, credit.as_ref().map(|(miner, weight)| (miner, *weight)), extranonce, &nonce, &result)
                                })
                                .await
                                .map_err(|e| e.to_string())?
                            }
                        };
                        match checked {
                            Ok(found) => {
                                hub.accepted.fetch_add(1, Ordering::Relaxed);
                                if found {
                                    tracing::info!(target: "zoka.stratum", "a Stratum miner found a block");
                                }
                                if let Some(session) = pool.as_mut() {
                                    session.valid = session.valid.saturating_add(1);
                                    let network = session.sent.back().map_or(0, |sent| sent.job.network_difficulty);
                                    retarget = session.vardiff.share(Instant::now(), network);
                                    worked = tokio::time::Instant::now();
                                }
                                json!({"id": id, "jsonrpc": "2.0", "error": null, "result": {"status": "OK"}})
                            }
                            Err(error) => {
                                hub.rejected.fetch_add(1, Ordering::Relaxed);
                                tracing::debug!(target: "zoka.stratum", "share rejected: {error}");
                                if let Some(session) = pool.as_ref() {
                                    hub.backend.pool_rejected(&session.miner, error == STALE);
                                }
                                let reply = json!({"id": id, "jsonrpc": "2.0", "error": {"code": -1, "message": error}});
                                if let Some(session) = pool.as_mut().filter(|_| error != STALE) {
                                    session.invalid = session.invalid.saturating_add(1);
                                    if session.invalid >= POOL_INVALID_LIMIT && session.invalid.saturating_mul(2) > session.valid {
                                        send(&mut writer, &reply).await?;
                                        return Err("too many invalid shares".to_string());
                                    }
                                }
                                reply
                            }
                        }
                    }
                    "keepalived" => json!({"id": id, "jsonrpc": "2.0", "error": null, "result": {"status": "KEEPALIVED"}}),
                    _ => json!({"id": id, "jsonrpc": "2.0", "error": {"code": -1, "message": "unknown method"}}),
                };
                send(&mut writer, &reply).await?;
                if retarget {
                    let job = payout.as_ref().and_then(|key| hub.current.lock().ok().and_then(|jobs| jobs.get(key).cloned()));
                    if let Some(job) = job {
                        let (params, key) = job_params(hub, &job, extranonce, pool);
                        send(&mut writer, &json!({"jsonrpc": "2.0", "method": "job", "params": params})).await?;
                        sent_job = Some(key);
                    }
                }
            }
            changed = jobs.recv() => {
                let Ok(changed) = changed else { continue };
                if payout.as_deref() != Some(changed.as_str()) {
                    continue;
                }
                let job = hub.current.lock().ok().and_then(|jobs| jobs.get(&changed).cloned());
                if let Some(job) = job.filter(|job| sent_job.as_ref() != Some(&job_key(job, pool))) {
                    let (params, key) = job_params(hub, &job, extranonce, pool);
                    send(&mut writer, &json!({"jsonrpc": "2.0", "method": "job", "params": params})).await?;
                    sent_job = Some(key);
                }
            }
            _ = idle.tick(), if pool.is_some() => {
                let Some(session) = pool.as_mut() else { continue };
                let network = session.sent.back().map_or(0, |sent| sent.job.network_difficulty);
                if network == 0 || !session.vardiff.idle(Instant::now(), network) {
                    continue;
                }
                let job = payout.as_ref().and_then(|key| hub.current.lock().ok().and_then(|jobs| jobs.get(key).cloned()));
                if let Some(job) = job {
                    let (params, key) = job_params(hub, &job, extranonce, pool);
                    send(&mut writer, &json!({"jsonrpc": "2.0", "method": "job", "params": params})).await?;
                    sent_job = Some(key);
                }
            }
            _ = tokio::time::sleep_until(login_deadline), if payout.is_none() => {
                return Err("no login in time".to_string());
            }
            _ = tokio::time::sleep_until(worked + hub.limits.idle_timeout), if pool.is_some() => {
                return Err("no accepted share in time".to_string());
            }
        }
    }
}

/// El nombre de un trabajador como lo muestra la web: letras, números, `.`,
/// `_` y `-`, hasta 32. La contraseña por defecto de XMRig (`x`) o nada es
/// `default`.
pub fn worker_name(raw: &str) -> String {
    let name: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(32)
        .collect();
    if name.is_empty() || name == "x" {
        "default".to_string()
    } else {
        name
    }
}

/// Whether a login for `key` passes [`Backend::max_payout_addresses`]: a new
/// address takes a slot, but the address it leaves (`previous`) gives its
/// slot back if this connection was its only miner.
fn too_many_payouts(miners: &HashMap<String, usize>, key: &str, previous: Option<&str>, limit: usize) -> bool {
    if miners.contains_key(key) {
        return false;
    }
    let freed = previous.is_some_and(|previous| previous != key && miners.get(previous).is_some_and(|count| *count <= 1));
    miners.len() - usize::from(freed) >= limit
}

/// A connection stops mining for `key`: with its last miner, the address and
/// its job go, and so does its slot of [`Backend::max_payout_addresses`].
/// Bug bounty 26/12/2026: before, a login with another address on the same
/// connection left the old one counted at zero for good, so 16 logins on one
/// connection kept every other address out of the node.
fn release_payout(miners: &mut HashMap<String, usize>, hub: &Hub, key: &str) {
    if let Some(count) = miners.get_mut(key) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            miners.remove(key);
            if let Ok(mut jobs) = hub.current.lock() {
                jobs.remove(key);
            }
        }
    }
}

/// Drops a template cached for `key` if no miner owns `key` under `miners`.
/// Keeps lock order `miners` -> `current`, matching [`release_payout`].
fn drop_unowned_job(miners: &HashMap<String, usize>, hub: &Hub, key: &str) {
    if !miners.contains_key(key) {
        if let Ok(mut jobs) = hub.current.lock() {
            jobs.remove(key);
        }
    }
}

/// Un login: el trabajo de la conexión, o el error para el minero (el `Err`
/// de afuera es un error de la conexión).
async fn login(
    hub: &Arc<Hub>,
    params: &Value,
    payout: &mut Option<String>,
    pool: &mut Option<PoolSession>,
) -> Result<Result<Arc<Job>, String>, String> {
    let login = params.get("login").and_then(Value::as_str).unwrap_or("").to_string();
    // El trabajador: el `rigid` de XMRig (`--rig-id`) o la contraseña (`-p`).
    let worker = params
        .get("rigid")
        .and_then(Value::as_str)
        .filter(|rig| !rig.trim().is_empty())
        .or_else(|| params.get("pass").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let resolver = Arc::clone(hub);
    let previous = payout.clone();
    let built = tokio::task::spawn_blocking(move || {
        resolver.backend.ready()?;
        // Modo pool: el login tiene que ser una dirección; la conexión cuenta
        // para la plantilla antes de armarla (la primera les paga a los que
        // están conectados si todavía no hay aciertos).
        let miner = if resolver.pool {
            Some(resolver.backend.pool_login(&login, &worker_name(&worker))?)
        } else {
            None
        };
        if let Some(miner) = &miner {
            resolver.backend.pool_connection(miner, true);
        }
        let built = (|| {
            let key = resolver.backend.payout_for(&login)?;
            // El tope antes de armar la plantilla: cada dirección nueva cuesta una.
            let busy = resolver
                .miners
                .lock()
                .map(|miners| too_many_payouts(&miners, &key, previous.as_deref(), resolver.backend.max_payout_addresses()))
                .unwrap_or(true);
            if busy {
                return Err("too many payout addresses on this node".to_string());
            }
            let job = resolver.job_for(&key)?;
            Ok::<_, String>((key, job))
        })();
        if built.is_err() {
            if let Some(miner) = &miner {
                resolver.backend.pool_connection(miner, false);
            }
        }
        built.map(|(key, job)| (key, job, miner))
    })
    .await
    .map_err(|e| e.to_string())?;
    let (key, job, miner) = match built {
        Ok(built) => built,
        Err(error) => return Ok(Err(error)),
    };
    hub.warm(&job.seed);
    if payout.as_deref() != Some(key.as_str()) {
        let mut miners = hub.miners.lock().map_err(|_| "miners lock poisoned".to_string())?;
        if too_many_payouts(&miners, &key, payout.as_deref(), hub.backend.max_payout_addresses()) {
            // `job_for` may have cached a template before this lock; clear it if unowned.
            drop_unowned_job(&miners, hub, &key);
            drop(miners);
            if let Some(miner) = &miner {
                hub.backend.pool_connection(miner, false);
            }
            return Ok(Err("too many payout addresses on this node".to_string()));
        }
        if let Some(previous) = payout.as_deref() {
            release_payout(&mut miners, hub, previous);
        }
        *miners.entry(key.clone()).or_insert(0) += 1;
        *payout = Some(key);
    }
    if let Some(miner) = miner {
        // El mismo minero otra vez: la conexión sigue con su dificultad y sus
        // trabajos, y no cuenta dos veces.
        if pool.as_ref().is_some_and(|session| session.miner == miner) {
            hub.backend.pool_connection(&miner, false);
        } else {
            if let Some(previous) = pool.take() {
                hub.backend.pool_connection(&previous.miner, false);
            }
            *pool = Some(PoolSession::new(miner));
        }
    }
    Ok(Ok(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    // El objetivo de 8 bytes que recibe XMRig es el de los aciertos corrido 192
    // bits, en little endian: un hash que pasa el filtro de XMRig pasa la regla
    // de la red para aciertos.
    #[test]
    fn the_xmrig_target_is_the_top_64_bits_of_the_share_target() {
        let share = difficulty::target_for_bits(10);
        let target64 = u64::try_from(&share >> 192usize).unwrap();
        let mut hash = [0xffu8; 32];
        hash[24..32].copy_from_slice(&(target64 - 1).to_le_bytes());
        assert!(u64::from_le_bytes(hash[24..32].try_into().unwrap()) < target64);
        assert!(difficulty::hash_meets_target(&hash, &share));
    }

    // Modo pool: la dificultad de una conexión sube con aciertos rápidos (de
    // a 4 veces como mucho), baja si no llegan, no se mueve por poco y queda
    // entre el piso y la dificultad de la red.
    #[test]
    fn vardiff_aims_at_a_share_every_fifteen_seconds() {
        let network: u128 = 1 << 40;
        let start = Instant::now();
        let mut vardiff = Vardiff::new(start);
        assert_eq!(vardiff.effective(network), POOL_START_DIFFICULTY);
        // 16 aciertos en 4 s: un minero 60 veces más rápido. Sube 4 veces.
        for i in 1..VARDIFF_SHARES {
            assert!(!vardiff.share(start + Duration::from_millis(250 * u64::from(i)), network));
        }
        assert!(vardiff.share(start + Duration::from_secs(4), network));
        assert_eq!(vardiff.effective(network), 4 * POOL_START_DIFFICULTY);
        // Un acierto cada 15 s durante un minuto: no cambia.
        let at = start + Duration::from_secs(4);
        for i in 1..=4u64 {
            assert!(!vardiff.share(at + Duration::from_secs(15 * i), network));
        }
        assert_eq!(vardiff.effective(network), 4 * POOL_START_DIFFICULTY);
        // Sin aciertos: a la mitad, cada VARDIFF_IDLE.
        let quiet = at + Duration::from_secs(60);
        assert!(!vardiff.idle(quiet + Duration::from_secs(10), network));
        assert!(vardiff.idle(quiet + VARDIFF_IDLE, network));
        assert_eq!(vardiff.effective(network), 2 * POOL_START_DIFFICULTY);
        // Nunca bajo el piso ni sobre la red.
        let mut low = Vardiff::new(start);
        for n in 1..10u32 {
            low.idle(start + VARDIFF_IDLE * n, network);
        }
        assert_eq!(low.effective(network), pool_min_difficulty());
        assert_eq!(low.effective(1_000), 1_000, "a network easier than the floor");
        assert_eq!(Vardiff::new(start).effective(5_000), 5_000);
        // Un acierto de la dificultad de la red es un bloque.
        let network_target = difficulty::target_for_bits(20);
        let block = u64::try_from(difficulty::work_for_target(&network_target)).unwrap();
        assert_eq!(share_target_for(block, &network_target), network_target);
        assert!(share_target_for(block / 4, &network_target) > network_target);
        assert_eq!(share_target_for(block * 2, &network_target), network_target);
        assert_eq!(pool_min_difficulty(), 4_096);
    }

    #[test]
    fn worker_names_are_short_and_plain() {
        assert_eq!(worker_name("x"), "default");
        assert_eq!(worker_name("  "), "default");
        assert_eq!(worker_name("rig-01"), "rig-01");
        assert_eq!(worker_name("<b>casa</b> 2"), "bcasab2");
        assert_eq!(worker_name(&"a".repeat(80)).len(), 32);
    }

    // ZQ-09A: lines come without their `\n` or `\r\n`, the last one even
    // without a newline; a line past MAX_LINE_BYTES is an error as soon as it
    // passes the limit, with no wait for its newline, and the reader never
    // holds much more than the limit.
    #[tokio::test]
    async fn lines_are_read_up_to_the_limit() {
        let input = b"{\"id\":1}\r\n{\"id\":2}\n\nlast".to_vec();
        let mut lines = LineReader::new(input.as_slice());
        for expected in ["{\"id\":1}", "{\"id\":2}", "", "last"] {
            assert_eq!(lines.next_line().await.unwrap().as_deref(), Some(expected));
        }
        assert_eq!(lines.next_line().await.unwrap(), None);
        let mut fits = vec![b'a'; MAX_LINE_BYTES];
        fits.push(b'\n');
        let line = LineReader::new(fits.as_slice()).next_line().await.unwrap();
        assert_eq!(line.map(|line| line.len()), Some(MAX_LINE_BYTES));
        let endless = vec![b'a'; 64 * MAX_LINE_BYTES];
        let mut lines = LineReader::new(endless.as_slice());
        let error = lines.next_line().await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(lines.buffer.len() <= MAX_LINE_BYTES + READ_CHUNK, "{}", lines.buffer.len());
        assert!(lines.buffer.capacity() <= 2 * (MAX_LINE_BYTES + READ_CHUNK), "{}", lines.buffer.capacity());
        assert!(LineReader::new(&[0xff, b'\n'][..]).next_line().await.is_err(), "not UTF-8");
    }

    // Las conexiones de una IPv6 cuentan por su /64; las IPv4, cada una.
    #[test]
    fn connections_count_by_ip_or_by_ipv6_prefix() {
        let ip = |text: &str| ip_key(text.parse().unwrap());
        assert_eq!(ip("2001:db8:1:2::1"), ip("2001:db8:1:2:ffff::9"));
        assert_ne!(ip("2001:db8:1:2::1"), ip("2001:db8:1:3::1"));
        assert_ne!(ip("203.0.113.1"), ip("203.0.113.2"));
        assert_eq!(ip("203.0.113.1"), ip("::ffff:203.0.113.1"));
    }

    // Un login que no es dirección (el nombre de un trabajador) cobra a la del
    // nodo; uno que empieza como dirección de Quantic y no es de esta red, no.
    #[test]
    fn a_login_that_starts_like_an_address_is_never_taken_for_a_worker_name() {
        for login in ["zq1abc", "zqtest1abc", "zqregtest1abc"] {
            assert!(looks_like_quantic_address(login), "{login}");
        }
        for login in ["x", "worker1", "rig-01", "zka1abc", ""] {
            assert!(!looks_like_quantic_address(login), "{login}");
        }
    }
}

/// Pruebas de la auditoría de disponibilidad (26/12/2026). Cada una en su
/// propio proceso (`--exact`): el `HUB` es uno por proceso.

/// Audit: the difficulty a Stratum job's 8-byte target stands for.
#[cfg(all(test, feature = "quantic-pq"))]
pub(crate) fn aud_target_difficulty(job: &Value) -> u64 {
    let target: [u8; 8] = hex::decode(job["target"].as_str().unwrap_or("")).ok().and_then(|b| b.try_into().ok()).unwrap_or([0xff; 8]);
    u64::MAX / u64::from_le_bytes(target).max(1)
}

#[cfg(all(test, feature = "quantic-pq"))]
mod aud_disponibilidad {
    use super::*;
    use crate::quantic::{
        stark::{
            protocol::{ledger::REGTEST_COINBASE_OUTPUTS_HEIGHT, wallet::Account},
            Profile,
        },
        stark_api::NodeState,
        stark_cli::open_db,
        stark_pool::{Pool, PoolConfig},
        stark_stratum::StarkBackend,
    };
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

    const P: Profile = Profile::REGTEST;
    type Lines = tokio::io::Lines<BufReader<OwnedReadHalf>>;

    fn state(dir: &tempfile::TempDir) -> NodeState {
        let (db, _) = open_db(&dir.path().join("chain"), Some(P)).unwrap();
        NodeState::new(Arc::new(db)).unwrap()
    }

    async fn connect(bind: SocketAddr) -> (OwnedWriteHalf, Lines) {
        let (reader, writer) = TcpStream::connect(bind).await.unwrap().into_split();
        (writer, BufReader::new(reader).lines())
    }

    /// The reply to `request`, keeping the latest job notification.
    async fn call(writer: &mut OwnedWriteHalf, lines: &mut Lines, request: Value, latest: &mut Option<Value>) -> Value {
        let mut line = request.to_string();
        line.push('\n');
        writer.write_all(line.as_bytes()).await.unwrap();
        loop {
            let reply = tokio::time::timeout(Duration::from_secs(120), lines.next_line())
                .await
                .expect("stratum reply")
                .unwrap()
                .expect("connection open");
            let reply: Value = serde_json::from_str(&reply).unwrap();
            if reply["method"] == "job" {
                *latest = Some(reply["params"].clone());
                continue;
            }
            return reply;
        }
    }

    fn solve(job: &Value) -> (String, String) {
        solve_from(job, 0)
    }

    fn solve_from(job: &Value, start: u32) -> (String, String) {
        let mut blob = hex::decode(job["blob"].as_str().unwrap()).unwrap();
        let seed = hex::decode(job["seed_hash"].as_str().unwrap()).unwrap();
        let target: [u8; 8] = hex::decode(job["target"].as_str().unwrap()).unwrap().try_into().unwrap();
        let target = u64::from_le_bytes(target);
        let engine = pow::build_engine(P.pow_algorithm(), &seed).unwrap();
        let offset = pow::QUANTIC_POW_NONCE_OFFSET;
        for nonce in start.. {
            blob[offset..offset + 4].copy_from_slice(&nonce.to_le_bytes());
            let hash = engine.calculate_hash(&blob).unwrap();
            if u64::from_le_bytes(hash[24..32].try_into().unwrap()) < target {
                return (hex::encode(nonce.to_le_bytes()), hex::encode(hash));
            }
        }
        unreachable!()
    }

    fn rss() -> u64 {
        let pid = sysinfo::get_current_pid().unwrap();
        let mut sys = sysinfo::System::new();
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        sys.process(pid).unwrap().memory()
    }

    /// ZQ-09A (bug bounty 26/12/2026): before, a line without a newline was
    /// kept whole, because MAX_LINE_BYTES was checked only at its newline
    /// (256 MiB took 256 MiB of the node's memory). Now the connection is cut
    /// as soon as its line passes the limit. Control: 9000 bytes with a
    /// newline close it as before. The login timeout is long here, so it is
    /// not what closes them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn zq09a_a_line_without_newline_is_cut_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        let backend = Arc::new(StarkBackend::new(state, None).unwrap());
        let limits = Limits { login_timeout: Duration::from_secs(600), ..Limits::default() };
        let (bind, _hub) = serve_with(backend, limits).await;
        let gone = |read: &Result<std::io::Result<Option<String>>, tokio::time::error::Elapsed>| matches!(read, Ok(Ok(None)) | Ok(Err(_)));
        let (mut writer, mut lines) = connect(bind).await;
        writer.write_all(&vec![b'a'; 9000]).await.unwrap();
        writer.write_all(b"\n").await.unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await;
        assert!(gone(&closed), "{closed:?}");
        let before = rss();
        let (mut writer, mut lines) = connect(bind).await;
        let chunk = vec![b'a'; 1 << 20];
        let mut sent = 0usize;
        for _ in 0..256 {
            match tokio::time::timeout(Duration::from_secs(5), writer.write_all(&chunk)).await {
                Ok(Ok(())) => sent += chunk.len(),
                _ => break,
            }
        }
        let closed = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await;
        eprintln!(
            "ZQ-09A 256 MiB without a newline: {} MiB went in before the cut; process memory {} MiB -> {} MiB",
            sent >> 20,
            before >> 20,
            rss() >> 20
        );
        assert!(sent < 64 << 20, "{sent} bytes went in");
        assert!(gone(&closed), "{closed:?}");
    }

    /// Payout slots (Stratum without --pool, bug bounty 26/12/2026): before,
    /// a login with another address on the same connection left the old one
    /// counted at zero, and nothing removed it: 16 logins on one connection
    /// kept every other address out for good. Now an address and its job go
    /// with their last miner. Control: 16 miners with 16 addresses still
    /// keep a 17th out, and one of them may move to it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn zq09_payout_slots_are_given_back_on_relogin() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        let backend = Arc::new(StarkBackend::new(state, None).unwrap());
        let (bind, hub) = serve_with(backend, Limits::default()).await;
        let addresses: Vec<String> = (0..17u8)
            .map(|i| Account::from_seed(&[100 + i; 32], 3, 0).unwrap().address().encode().unwrap())
            .collect();
        let count = |hub: &Hub| {
            let miners = hub.miners.lock().unwrap();
            (miners.len(), miners.values().filter(|c| **c == 0).count())
        };
        let jobs = |hub: &Hub| hub.current.lock().unwrap().len();
        let login = |i: usize, address: &str| json!({"id": i, "method": "login", "params": {"login": address, "pass": "x"}});
        let (mut writer, mut lines) = connect(bind).await;
        let mut latest = None;
        for (i, address) in addresses.iter().enumerate() {
            let reply = call(&mut writer, &mut lines, login(i, address), &mut latest).await;
            assert!(reply["error"].is_null(), "login {i}: {reply}");
        }
        assert_eq!((count(&hub), jobs(&hub)), ((1, 0), 1), "one connection, one address and its job");
        drop(writer);
        drop(lines);
        assert!(eventually(|| count(&hub) == (0, 0) && jobs(&hub) == 0).await, "{:?}", count(&hub));

        let mut keep = Vec::new();
        for (i, address) in addresses.iter().take(MAX_PAYOUT_ADDRESSES).enumerate() {
            let (mut writer, mut lines) = connect(bind).await;
            let reply = call(&mut writer, &mut lines, login(100 + i, address), &mut latest).await;
            assert!(reply["error"].is_null(), "miner {i}: {reply}");
            keep.push((writer, lines));
        }
        let (mut writer, mut lines) = connect(bind).await;
        let refused = call(&mut writer, &mut lines, login(200, &addresses[16]), &mut latest).await;
        assert!(refused["error"]["message"].as_str().unwrap().contains("too many payout addresses"), "{refused}");
        let (writer, lines) = &mut keep[0];
        let moved = call(writer, lines, login(201, &addresses[16]), &mut latest).await;
        assert!(moved["error"].is_null(), "{moved}");
        assert_eq!((count(&hub), jobs(&hub)), ((MAX_PAYOUT_ADDRESSES, 0), MAX_PAYOUT_ADDRESSES));

        // A rejected login after `job_for` cached a template must drop the unowned job,
        // without touching a job that an active miner owns.
        let orphan = "orphan-payout-key";
        let owner = &addresses[16];
        let template = hub.current.lock().unwrap().get(owner).cloned().unwrap();
        hub.current.lock().unwrap().insert(orphan.to_string(), Arc::clone(&template));
        {
            let miners = hub.miners.lock().unwrap();
            drop_unowned_job(&miners, &hub, orphan);
            drop_unowned_job(&miners, &hub, owner);
        }
        assert!(!hub.current.lock().unwrap().contains_key(orphan));
        assert!(hub.current.lock().unwrap().contains_key(owner));

        // Falling out of step pauses refreshes and clears cached jobs until ready again.
        let mut paused = false;
        assert!(!pause_on_not_ready(&hub, Err("node behind peers".into()), &mut paused));
        assert!(paused);
        assert!(hub.current.lock().unwrap().is_empty());
        assert!(pause_on_not_ready(&hub, Ok(()), &mut paused));
        assert!(!paused);
    }

    /// ZQ-09C (bug bounty 26/12/2026): before, every submission, wrong ones
    /// too, entered one set of nonces for all jobs, and the set was emptied
    /// whole past 100,000: junk could empty it and a share already credited
    /// was credited again. Now each job keeps the nonces of its accepted
    /// shares while it takes shares; junk never enters, and a full job takes
    /// no new share. The job is filled directly here; over the network that
    /// costs 65,536 real shares.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn zq09c_a_share_is_credited_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        mined_to_pool_start(&state);
        let alice = Account::from_seed(&[81; 32], 3, 0).unwrap();
        let mallory = Account::from_seed(&[82; 32], 3, 0).unwrap();
        let config = PoolConfig { stratum: "127.0.0.1:3333".into(), ..PoolConfig::default() };
        let pool = Pool::open(state.storage.clone(), P, config).unwrap();
        let backend = Arc::new(StarkBackend::new(state.clone(), None).unwrap().with_pool(Arc::clone(&pool)).unwrap());
        let (bind, hub) = serve_with(backend, Limits::default()).await;
        // The job behind a connection's job id ("<job>-<n>").
        let job_of = |wire: &Value| hub.find_job(wire.as_str().unwrap().split('-').next().unwrap()).unwrap();

        let (mut aw, mut al) = connect(bind).await;
        let mut alatest = None;
        let login = call(&mut aw, &mut al, json!({"id":1,"method":"login","params":{"login":alice.address().encode().unwrap(),"pass":"x"}}), &mut alatest).await;
        assert!(login["error"].is_null(), "{login}");
        let session = login["result"]["id"].as_str().unwrap().to_string();
        let job = login["result"]["job"].clone();
        let (nonce, result) = solve(&job);
        let submit = json!({"id":2,"method":"submit","params":{"id":session,"job_id":job["job_id"],"nonce":nonce,"result":result}});
        let ok = call(&mut aw, &mut al, submit.clone(), &mut alatest).await;
        assert_eq!(ok["result"]["status"], "OK", "{ok}");
        let key = alice.address().short().unwrap();
        let tip = state.storage.get_chain_height().unwrap();
        let before = pool.miner(&key, tip).unwrap().unwrap();
        let dup = call(&mut aw, &mut al, submit.clone(), &mut alatest).await;
        assert_eq!(dup["error"]["message"], "duplicate share", "{dup}");
        let ajob = job_of(&job["job_id"]);
        assert_eq!(ajob.accepted().unwrap().len(), 1, "Alice's one share");

        // Mallory, no work at all: her wrong result is refused each time and
        // her nonce is not recorded.
        let (mut mw, mut ml) = connect(bind).await;
        let mut mlatest = None;
        let login = call(&mut mw, &mut ml, json!({"id":1,"method":"login","params":{"login":mallory.address().encode().unwrap(),"pass":"x"}}), &mut mlatest).await;
        assert!(login["error"].is_null(), "{login}");
        let msession = login["result"]["id"].as_str().unwrap().to_string();
        let extranonce = u64::from_str_radix(&msession, 16).unwrap();
        let mjob = login["result"]["job"].clone();
        let junk = json!({"id":3,"method":"submit","params":{"id":msession,"job_id":mjob["job_id"],"nonce":hex::encode(7u32.to_le_bytes()),"result":"00".repeat(32)}});
        for _ in 0..2 {
            let refused = call(&mut mw, &mut ml, junk.clone(), &mut mlatest).await;
            assert!(refused["error"]["message"].as_str().unwrap().contains("does not match"), "{refused}");
        }
        assert!(!job_of(&mjob["job_id"]).accepted().unwrap().contains(&((extranonce << 32) | 7)), "junk is not recorded");

        // Alice's job full: her share is still a duplicate and weighs nothing
        // again...
        {
            let mut seen = ajob.accepted().unwrap();
            let mut n = 0;
            while seen.len() < MAX_JOB_SHARES {
                seen.insert(u64::MAX - n);
                n += 1;
            }
        }
        let replay = call(&mut aw, &mut al, submit, &mut alatest).await;
        assert_eq!(replay["error"]["message"], "duplicate share", "{replay}");
        let after = pool.miner(&key, tip).unwrap().unwrap();
        assert_eq!(after["window_difficulty"], before["window_difficulty"]);
        // ...and a new share on it is stale, as if the job were gone.
        let first = u32::from_le_bytes(hex::decode(&nonce).unwrap().try_into().unwrap());
        let (late, late_result) = solve_from(&job, first + 1);
        let full = call(&mut aw, &mut al, json!({"id":4,"method":"submit","params":{"id":session,"job_id":job["job_id"],"nonce":late,"result":late_result}}), &mut alatest).await;
        assert_eq!(full["error"]["message"], STALE, "{full}");
        assert_eq!(ajob.accepted().unwrap().len(), MAX_JOB_SHARES);
        assert_eq!(pool.miner(&key, tip).unwrap().unwrap()["window_difficulty"], before["window_difficulty"]);
    }

    /// Share accounting: an accepted share weighs the difficulty its job was
    /// sent with; the same nonce and result on another connection (another
    /// extranonce) or with a job never sent to it earn nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn aud_share_accounting_controls() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        mined_to_pool_start(&state);
        let alice = Account::from_seed(&[91; 32], 3, 0).unwrap();
        let mallory = Account::from_seed(&[92; 32], 3, 0).unwrap();
        let config = PoolConfig { stratum: "127.0.0.1:3333".into(), ..PoolConfig::default() };
        let pool = Pool::open(state.storage.clone(), P, config).unwrap();
        let backend = Arc::new(StarkBackend::new(state.clone(), None).unwrap().with_pool(Arc::clone(&pool)).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(serve_listener(listener, backend));
        let (mut aw, mut al) = connect(bind).await;
        let mut alatest = None;
        let login = call(&mut aw, &mut al, json!({"id":1,"method":"login","params":{"login":alice.address().encode().unwrap(),"pass":"x"}}), &mut alatest).await;
        let asession = login["result"]["id"].as_str().unwrap().to_string();
        let ajob = login["result"]["job"].clone();
        let (mut mw, mut ml) = connect(bind).await;
        let mut mlatest = None;
        let login = call(&mut mw, &mut ml, json!({"id":1,"method":"login","params":{"login":mallory.address().encode().unwrap(),"pass":"x"}}), &mut mlatest).await;
        let msession = login["result"]["id"].as_str().unwrap().to_string();
        let mjob = login["result"]["job"].clone();
        let (nonce, result) = solve(&ajob);
        let tip = || state.storage.get_chain_height().unwrap();
        let weight = |key: &str| {
            pool.miner(key, tip()).unwrap().map(|m| m["window_difficulty"].clone()).unwrap_or(Value::Null)
        };
        let akey = alice.address().short().unwrap();
        let mkey = mallory.address().short().unwrap();
        // Mallory first, with Alice's work: on its own job, and on Alice's.
        let own = call(&mut mw, &mut ml, json!({"id":2,"method":"submit","params":{"id":msession,"job_id":mjob["job_id"],"nonce":nonce,"result":result}}), &mut mlatest).await;
        let theirs = call(&mut mw, &mut ml, json!({"id":3,"method":"submit","params":{"id":msession,"job_id":ajob["job_id"],"nonce":nonce,"result":result}}), &mut mlatest).await;
        let low = call(&mut mw, &mut ml, json!({"id":4,"method":"submit","params":{"id":msession,"job_id":mjob["job_id"],"nonce":"ffffffff","result":""}}), &mut mlatest).await;
        eprintln!(
            "AUD aciertos: el trabajo de Alice en la conexión de Mallory: con su trabajo -> {} ; con el de Alice -> {} ; un nonce cualquiera sin resultado -> {}",
            own["error"]["message"], theirs["error"]["message"], low["error"]["message"]
        );
        let ok = call(&mut aw, &mut al, json!({"id":2,"method":"submit","params":{"id":asession,"job_id":ajob["job_id"],"nonce":nonce,"result":result}}), &mut alatest).await;
        eprintln!(
            "AUD aciertos: Alice con su trabajo -> {}; dificultad del trabajo {}; peso en la ventana: Alice {} , Mallory {}",
            ok["result"]["status"],
            crate::quantic::stratum::aud_target_difficulty(&ajob),
            weight(&akey),
            weight(&mkey)
        );
    }

    /// Drains what the server sent for `secs` seconds, keeping the latest job.
    async fn drain(lines: &mut Lines, secs: u64, latest: &mut Option<Value>) {
        let until = Instant::now() + Duration::from_secs(secs);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match tokio::time::timeout(left, lines.next_line()).await {
                Ok(Ok(Some(line))) => {
                    let notice: Value = serde_json::from_str(&line).unwrap();
                    if notice["method"] == "job" {
                        *latest = Some(notice["params"].clone());
                    }
                }
                _ => break,
            }
        }
    }

    fn mined_to_pool_start(state: &NodeState) {
        let solo = Account::from_seed(&[84; 32], 3, 0).unwrap();
        let first = StarkBackend::new(state.clone(), None).unwrap();
        let solo_full = solo.address().encode().unwrap();
        while state.tip().unwrap().block_height + 1 < u64::from(REGTEST_COINBASE_OUTPUTS_HEIGHT) {
            let (mut block, _) = first.template(&solo_full).unwrap();
            let parent = state.tip().unwrap();
            let target = crate::quantic::compact_target_for_child(&state.storage, P.chain_id, &parent).unwrap();
            crate::quantic::solve_pow(P.chain_id, &mut block, target).unwrap();
            crate::state::chain::apply_block(&state.storage, P.chain_id, &block).unwrap();
        }
    }

    /// Who a block's coinbase pays among `accounts`, in atoms (index -> value).
    fn paid(block: &Block, accounts: &[&Account]) -> (usize, Vec<u64>) {
        let cb = crate::quantic::stark::decode(block).unwrap().remove(0);
        let mut values = vec![0u64; accounts.len()];
        for (i, commitment) in cb.statement.commitments.iter().enumerate() {
            for (k, account) in accounts.iter().enumerate() {
                if let Ok((note, _)) = account.receive(*commitment, &cb.envelopes[i]) {
                    values[k] += note.value;
                }
            }
        }
        (cb.statement.commitments.len(), values)
    }

    /// ZQ-09B: in a pool, rotating logins on one connection counts one miner
    /// (control), but miners connected without work share the first block
    /// while the window is empty; once it has shares, they get nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn aud_zq09b_login_rotation_and_the_first_split() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        mined_to_pool_start(&state);
        let config = PoolConfig { stratum: "127.0.0.1:3333".into(), ..PoolConfig::default() };
        let pool = Pool::open(state.storage.clone(), P, config).unwrap();
        let backend = Arc::new(StarkBackend::new(state.clone(), None).unwrap().with_pool(Arc::clone(&pool)).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(serve_listener(listener, backend));
        let tip = || state.storage.get_chain_height().unwrap();
        let rotating: Vec<Account> = (0..20u8).map(|i| Account::from_seed(&[150 + i; 32], 3, 0).unwrap()).collect();
        let sybils: Vec<Account> = (0..14u8).map(|i| Account::from_seed(&[190 + i; 32], 3, 0).unwrap()).collect();
        let honest = Account::from_seed(&[230; 32], 3, 0).unwrap();
        let (mut rw, mut rl) = connect(bind).await;
        let mut rlatest = None;
        for (i, account) in rotating.iter().enumerate() {
            let reply = call(&mut rw, &mut rl, json!({"id": i, "method": "login",
                "params": {"login": account.address().encode().unwrap(), "pass": "x"}}), &mut rlatest).await;
            assert!(reply["error"].is_null(), "{reply}");
        }
        let stats = pool.stats(tip(), 256, 2.0).unwrap();
        eprintln!("AUD ZQ09B una conexión, 20 logins rotando: miners={} workers={}", stats["miners"], stats["workers"]);
        let mut keep = Vec::new();
        for (i, account) in sybils.iter().enumerate() {
            let (mut w, mut l) = connect(bind).await;
            let mut latest = None;
            let reply = call(&mut w, &mut l, json!({"id": i, "method": "login",
                "params": {"login": account.address().encode().unwrap(), "pass": "x"}}), &mut latest).await;
            assert!(reply["error"].is_null(), "{reply}");
            keep.push((w, l));
        }
        let (mut hw, mut hl) = connect(bind).await;
        let mut hlatest = None;
        let login = call(&mut hw, &mut hl, json!({"id": 1, "method": "login",
            "params": {"login": honest.address().encode().unwrap(), "pass": "x"}}), &mut hlatest).await;
        let session = login["result"]["id"].as_str().unwrap().to_string();
        hlatest = Some(login["result"]["job"].clone());
        let stats = pool.stats(tip(), 256, 2.0).unwrap();
        eprintln!("AUD ZQ09B + 14 conexiones sin trabajo y 1 honesta: miners={} workers={}", stats["miners"], stats["workers"]);
        // A template rebuilt with everyone connected (TEMPLATE_REFRESH).
        drain(&mut hl, TEMPLATE_REFRESH.as_secs() + 5, &mut hlatest).await;
        let mut everyone: Vec<&Account> = vec![&honest];
        everyone.extend(rotating.iter());
        everyone.extend(sybils.iter());
        for round in 0..2 {
            let job = hlatest.clone().unwrap();
            let height = tip() + 1;
            let (nonce, result) = solve(&job);
            let ok = call(&mut hw, &mut hl, json!({"id": 10 + round, "method": "submit",
                "params": {"id": session, "job_id": job["job_id"], "nonce": nonce, "result": result}}), &mut hlatest).await;
            assert_eq!(ok["result"]["status"], "OK", "{ok}");
            assert_eq!(tip(), height);
            let block = state.storage.get_canonical_block_by_height(height).unwrap().unwrap();
            let (outputs, values) = paid(&block, &everyone);
            let others: u64 = values[1..].iter().sum();
            let paid_rotating = values[1..21].iter().filter(|v| **v > 0).count();
            let paid_sybils = values[21..].iter().filter(|v| **v > 0).count();
            eprintln!(
                "AUD ZQ09B bloque {height} (lo encontró el honesto): {outputs} salidas; honesto {} átomos; sin trabajo {} átomos (direcciones rotadas pagadas: {paid_rotating}, sybils pagados: {paid_sybils})",
                values[0], others
            );
            // The next job, on the new tip.
            drain(&mut hl, 3, &mut hlatest).await;
        }
        let credits = pool.credits();
        let negative: i64 = credits.values().filter(|v| **v < 0).sum();
        let positive: i64 = credits.values().filter(|v| **v > 0).sum();
        eprintln!("AUD ZQ09B cuenta del pool: créditos positivos {positive}, deudas {negative} (suman {})", positive + negative);
        drop(keep);
    }

    /// Waits up to two seconds for `done`: a session gives its places back
    /// just after its socket closes.
    async fn eventually(done: impl Fn() -> bool) -> bool {
        for _ in 0..40 {
            if done() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        done()
    }

    /// A Stratum on `backend` with `limits`, and its hub to look in (not the
    /// process's `HUB`: these tests may share a process).
    async fn serve_with(backend: Arc<dyn Backend>, limits: Limits) -> (SocketAddr, Arc<Hub>) {
        let mut hub = Hub::new(backend);
        hub.limits = limits;
        let hub = Arc::new(hub);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(serve_hub(listener, Arc::clone(&hub)));
        (bind, hub)
    }

    /// ZQ-09D (bug bounty 26/12/2026): before, the pool's Stratum had 1 024
    /// connections, 16 per IP, and no timeout before or after the login, so
    /// 64 addresses holding sockets that never sent a byte took them all.
    /// Now those without a login count apart (64 at once, 4 per IP) and last
    /// the login timeout; a logged-in one without an accepted share (a
    /// `keepalived` does not count) lasts the idle timeout. Control: the 17th
    /// connection from one IP is still refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn zq09d_idle_connections_cannot_hold_the_pool_stratum() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        mined_to_pool_start(&state);
        let config = PoolConfig { stratum: "127.0.0.1:3333".into(), ..PoolConfig::default() };
        let pool = Pool::open(state.storage.clone(), P, config).unwrap();
        let backend = Arc::new(StarkBackend::new(state.clone(), None).unwrap().with_pool(Arc::clone(&pool)).unwrap());
        let limits = Limits {
            login_timeout: Duration::from_secs(6),
            idle_timeout: Duration::from_secs(4),
            ..Limits::default()
        };
        assert_eq!((limits.max_pending, limits.max_pending_per_ip), (POOL_MAX_PENDING, POOL_MAX_PENDING_PER_IP));
        let (bind, hub) = serve_with(backend, limits).await;
        async fn from(ip: [u8; 4], bind: SocketAddr) -> TcpStream {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind(SocketAddr::from((ip, 0))).unwrap();
            socket.connect(bind).await.unwrap()
        }
        /// Whether the server closed `stream` (within `wait`).
        async fn closed(stream: &mut TcpStream, wait: Duration) -> bool {
            let mut buffer = [0u8; 4096];
            loop {
                match tokio::time::timeout(wait, stream.read(&mut buffer)).await {
                    Ok(Ok(0)) | Ok(Err(_)) => return true,
                    Ok(Ok(_)) => continue,
                    Err(_) => return false,
                }
            }
        }
        /// The same for a connection already split into lines (job
        /// notifications are read past).
        async fn lines_closed(lines: &mut Lines, wait: Duration) -> bool {
            loop {
                match tokio::time::timeout(wait, lines.next_line()).await {
                    Ok(Ok(None)) | Ok(Err(_)) => return true,
                    Ok(Ok(Some(_))) => continue,
                    Err(_) => return false,
                }
            }
        }
        let pending = |hub: &Hub| hub.admissions.lock().unwrap().pending;
        let miner = Account::from_seed(&[93; 32], 3, 0).unwrap().address().encode().unwrap();
        let login = json!({"id": 1, "method": "login", "params": {"login": miner, "pass": "x"}});
        let split = |stream: TcpStream| {
            let (reader, writer) = stream.into_split();
            (writer, BufReader::new(reader).lines())
        };

        // The attack of the report: 16 silent sockets from each of 64
        // addresses. Only 64 are kept, 4 from each of the first 16 IPs.
        let mut silent = Vec::new();
        for k in 2..=65u8 {
            for _ in 0..POOL_MAX_PER_IP {
                silent.push(from([127, 0, 0, k], bind).await);
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut open = 0;
        for stream in silent.iter_mut() {
            open += usize::from(!closed(stream, Duration::from_millis(10)).await);
        }
        assert_eq!((open, pending(&hub)), (POOL_MAX_PENDING, POOL_MAX_PENDING), "of {} silent sockets", silent.len());
        // An honest miner meanwhile is refused (XMRig retries in 5 s)...
        let mut early = from([127, 0, 0, 200], bind).await;
        assert!(closed(&mut early, Duration::from_secs(1)).await);
        // ...but the silent ones last only the login timeout.
        tokio::time::sleep(limits.login_timeout + Duration::from_secs(1)).await;
        for stream in silent.iter_mut() {
            assert!(closed(stream, Duration::from_millis(500)).await, "a silent socket past the login timeout");
        }
        assert!(eventually(|| pending(&hub) == 0).await);
        drop(silent);

        // Control: 16 logged-in connections from one IP, and the 17th is refused.
        let mut logged = Vec::new();
        for _ in 0..POOL_MAX_PER_IP {
            let (mut writer, mut lines) = split(from([127, 0, 0, 1], bind).await);
            let reply = call(&mut writer, &mut lines, login.clone(), &mut None).await;
            assert!(reply["error"].is_null(), "{reply}");
            logged.push((writer, lines));
        }
        assert_eq!(pending(&hub), 0, "a login gives its pending place back");
        let mut extra = from([127, 0, 0, 1], bind).await;
        assert!(closed(&mut extra, Duration::from_secs(1)).await, "the 17th from one IP");

        // The honest miner gets in, and so does one that only keeps alive;
        // the 16 of the control never send a share.
        let (mut hw, mut hl) = split(from([127, 0, 0, 200], bind).await);
        let mut latest = None;
        let reply = call(&mut hw, &mut hl, login.clone(), &mut latest).await;
        assert!(reply["error"].is_null(), "{reply}");
        let session = reply["result"]["id"].as_str().unwrap().to_string();
        latest = Some(reply["result"]["job"].clone());
        let (mut kw, mut kl) = split(from([127, 0, 0, 201], bind).await);
        let reply = call(&mut kw, &mut kl, login.clone(), &mut None).await;
        assert!(reply["error"].is_null(), "{reply}");
        // Seven seconds: the honest one sends a share every second, the other
        // a keepalived. A job sent again (a new difficulty) has the same blob:
        // its nonces go on from the last one, or the share is a duplicate.
        let mut last: Option<(Value, u32)> = None;
        for second in 0..7u64 {
            let job = latest.clone().unwrap();
            let start = match &last {
                Some((blob, nonce)) if *blob == job["blob"] => nonce + 1,
                _ => 0,
            };
            let mut blob = hex::decode(job["blob"].as_str().unwrap()).unwrap();
            let target = u64::from_le_bytes(hex::decode(job["target"].as_str().unwrap()).unwrap().try_into().unwrap());
            let engine = pow::build_engine(P.pow_algorithm(), &hex::decode(job["seed_hash"].as_str().unwrap()).unwrap()).unwrap();
            let offset = pow::QUANTIC_POW_NONCE_OFFSET;
            let (nonce, hash) = (start..)
                .find_map(|nonce| {
                    blob[offset..offset + 4].copy_from_slice(&nonce.to_le_bytes());
                    let hash = engine.calculate_hash(&blob).unwrap();
                    (u64::from_le_bytes(hash[24..32].try_into().unwrap()) < target).then_some((nonce, hash))
                })
                .unwrap();
            last = Some((job["blob"].clone(), nonce));
            let ok = call(&mut hw, &mut hl, json!({"id": 10 + second, "method": "submit",
                "params": {"id": session, "job_id": job["job_id"], "nonce": hex::encode(nonce.to_le_bytes()), "result": hex::encode(hash)}}), &mut latest).await;
            assert_eq!(ok["result"]["status"], "OK", "{ok}");
            if kw.write_all(b"{\"id\":2,\"method\":\"keepalived\"}\n").await.is_ok() {
                let _ = tokio::time::timeout(Duration::from_millis(200), kl.next_line()).await;
            }
            drain(&mut hl, 1, &mut latest).await;
        }
        assert!(lines_closed(&mut kl, Duration::from_secs(2)).await, "keepalived is not work");
        for (_, mut lines) in logged {
            assert!(lines_closed(&mut lines, Duration::from_secs(2)).await, "logged in, never a share");
        }
        assert!(!lines_closed(&mut hl, Duration::from_millis(500)).await, "the working miner stays");
        assert!(eventually(|| hub.admissions.lock().unwrap().per_ip.len() == 1).await, "only the working miner's IP counts");
        drop(hw);
    }

    /// Lo que paga el pool por cada acierto y por cada cambio de semilla,
    /// en modo liviano como corre `quantic-pq-node`.
    #[test]
    fn aud_randomx_light_mode_costs() {
        pow::prefer_light_mode();
        let chain = Profile::TESTNET.chain_id;
        let algorithm = crate::economics::pow_algorithm_for_chain(chain);
        let seeds = [
            pow::epoch_seed(chain, 0),
            pow::epoch_seed(chain, crate::economics::POW_KEY_EPOCH_BLOCKS),
        ];
        let t = Instant::now();
        let engine = pow::build_engine(algorithm, &seeds[0]).unwrap();
        let build = t.elapsed();
        let t = Instant::now();
        for i in 0..40u8 {
            let mut blob = [7u8; pow::QUANTIC_POW_BLOB_BYTES];
            blob[0] = i;
            engine.calculate_hash(&blob).unwrap();
        }
        let per_hash = t.elapsed() / 40;
        let t = Instant::now();
        for k in 0..4 {
            let _ = pow::build_engine(algorithm, &seeds[(k + 1) % 2]).unwrap();
        }
        let rebuild = t.elapsed() / 4;
        eprintln!("AUD RandomX liviano: primera caché {build:?}, un hash {per_hash:?}, cambio de semilla {rebuild:?}");
    }

    /// Epoch thrash: what `validate_quantic_pow` pays per block
    /// (`pow::engine_for` + one hash) when the heights alternate across an
    /// epoch boundary, against the same epoch (control).
    #[test]
    fn aud_randomx_epoch_alternation_per_block() {
        pow::prefer_light_mode();
        let chain = Profile::TESTNET.chain_id;
        let boundary = crate::economics::POW_KEY_EPOCH_BLOCKS * 5;
        let blob = [3u8; pow::QUANTIC_POW_BLOB_BYTES];
        let mut one = |height: u64| {
            let t = Instant::now();
            let engine = pow::engine_for(chain, height).unwrap();
            engine.calculate_hash(&blob).unwrap();
            t.elapsed()
        };
        one(boundary);
        let same: Vec<Duration> = (0..6).map(|_| one(boundary + 1)).collect();
        let alternating: Vec<Duration> = (0..6)
            .map(|i| one(if i % 2 == 0 { boundary - 1 } else { boundary + 1 }))
            .collect();
        let avg = |v: &[Duration]| v.iter().sum::<Duration>() / v.len() as u32;
        eprintln!(
            "AUD RandomX por bloque: misma época {:?} (control), épocas alternadas {:?}; peor alternado {:?}",
            avg(&same),
            avg(&alternating),
            alternating.iter().max().unwrap()
        );
    }
}
