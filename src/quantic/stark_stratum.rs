//! Stratum for a STARK v2 chain: the shared server in `stratum` (XMRig,
//! `rx/0`), with templates built from the STARK node's state and found blocks
//! imported through the same gate as API, peers and the built-in miner.
//!
//! A coinbase carries no proof, so a template is cheap: the ledger rules plus
//! the re-verification of the mempool transfers it includes, done while
//! holding a `work` permit. Limits and refresh are the Ironwood ones.

use super::{
    stark::{
        self,
        protocol::{
            integrated::IntegratedAddress,
            ledger::{coinbase_outputs_allowed, subsidy},
            model::MAX_COINBASE_OUTPUTS,
            wallet::{Address, ShortAddress},
        },
    },
    stark_api::NodeState,
    stark_directory,
    stark_pool::Pool,
    stratum::{looks_like_quantic_address, Backend, PoolMiner},
};
use crate::{storage::RocksDbStorage, types::Block};
use std::sync::Arc;

/// `ZQ` (mainnet), `zqtest2`, `zqregtest2`, or the `zq2` the mainnet had
/// before its addresses were fixed: a v2 address of some network.
fn looks_like_v2_address(login: &str) -> bool {
    ["ZQ", "zq2", "zqtest2", "zqregtest2"]
        .iter()
        .any(|prefix| login.starts_with(prefix))
}

const POOL_OR_SHARES: &str =
    "--pool and --share-to are two ways to pay a block: choose one";

/// `text` can be paid by a coinbase: a full or short address of `profile`'s
/// chain. A deposit address with a customer code cannot (a block reward
/// carries no memo).
fn payee(text: &str, flag: &str, profile: super::stark::Profile) -> Result<(), String> {
    if Address::decode(text, profile.network).is_err()
        && ShortAddress::decode(text, profile.network).is_err()
    {
        return Err(format!(
            "{flag} {text} is not a full or short {} address (a deposit address \
             with a customer code does not work: a block reward carries no memo)",
            profile.name
        ));
    }
    Ok(())
}

/// The payout key of every login when the node pays a fixed list
/// (`--share-to`): one job for all its miners.
const SHARED: &str = "share-to";
/// The payout key of every login of a pool (`--pool`): one job for all.
const POOL: &str = "pool";

pub struct StarkBackend {
    state: NodeState,
    /// Pays logins that are not addresses (worker names), as `--mine-to`.
    default_address: Option<Address>,
    /// `--share-to`: every block found through this Stratum pays these
    /// addresses (full, or short through the directory), split by weight,
    /// whatever the login. Empty: each login pays itself.
    shares: Vec<(String, u64)>,
    /// `--pool`: every block pays the miners by their shares
    /// (`stark_pool`), each login its own account.
    pool: Option<Arc<Pool>>,
}

impl StarkBackend {
    pub fn new(state: NodeState, default_address: Option<Address>) -> Result<Self, String> {
        if default_address
            .as_ref()
            .is_some_and(|address| address.network != state.profile.network)
        {
            return Err(format!(
                "the default payout is not a {} v2 address",
                state.profile.name
            ));
        }
        Ok(Self {
            state,
            default_address,
            shares: vec![],
            pool: None,
        })
    }

    /// A node that pays every block it mines to `shares` (address, weight),
    /// as a pool pays its members in the block itself. Before the chain's
    /// coinbase upgrade a block pays one address: the first takes it all.
    /// A short address is looked up when a block is built, so the directory
    /// may learn it after the node starts.
    pub fn with_shares(mut self, shares: Vec<(String, u64)>) -> Result<Self, String> {
        let profile = self.state.profile;
        if shares.len() > MAX_COINBASE_OUTPUTS {
            return Err(format!("--share-to takes at most {MAX_COINBASE_OUTPUTS} addresses"));
        }
        for (text, weight) in &shares {
            if *weight == 0 {
                return Err(format!("--share-to {text}: a weight is at least 1"));
            }
            payee(text, "--share-to", profile)?;
        }
        if !shares.is_empty() && self.pool.is_some() {
            return Err(POOL_OR_SHARES.into());
        }
        self.shares = shares;
        Ok(self)
    }

    /// A pool (`--pool`): each login is a miner with an account, and every
    /// block pays them as the pool's account says. Not with `--share-to` or
    /// `--mine-to`. A short fee address must be known to this node's
    /// directory now: a template that cannot pay its fee is no template.
    pub fn with_pool(mut self, pool: Arc<Pool>) -> Result<Self, String> {
        if !self.shares.is_empty() {
            return Err(POOL_OR_SHARES.into());
        }
        if self.default_address.is_some() {
            return Err("--pool pays the address each miner logs in with: leave out --mine-to".into());
        }
        if let Some(fee_to) = &pool.config.fee_to {
            payee(fee_to, "--pool-fee-to", self.state.profile)?;
            self.resolve(fee_to)
                .map_err(|error| format!("--pool-fee-to: {error}"))?;
        }
        self.pool = Some(pool);
        Ok(self)
    }

    /// The pool's template: the plan of its account, then the coinbase that
    /// pays it exactly (each weight is the atoms it gets, and they add up to
    /// the reward).
    fn pool_template(&self, pool: &Pool) -> Result<(Block, u64), String> {
        let profile = self.state.profile;
        let fee_to = pool
            .config
            .fee_to
            .as_deref()
            .map(|text| self.resolve(text))
            .transpose()?;
        let _permit = self.permit()?;
        let (parent, transactions) = {
            let _gate = self.state.gate.lock().map_err(|_| "node gate poisoned")?;
            let transactions = self
                .state
                .mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .select();
            (self.state.tip()?, transactions)
        };
        let fees = transactions
            .iter()
            .try_fold(0u64, |sum, tx| sum.checked_add(tx.statement.fee))
            .ok_or("fee overflow")?;
        let next = u32::try_from(parent.block_height.saturating_add(1)).map_err(|e| e.to_string())?;
        if next < 2 {
            return Err("the pool mines from block 2 on: block 1 pays the premine".into());
        }
        let reward = subsidy(next).checked_add(fees).ok_or("reward overflow")?;
        let plan = pool.plan(reward, coinbase_outputs_allowed(profile.network, next), fee_to.is_some())?;
        let mut pays = plan
            .payments
            .iter()
            .map(|(key, atoms)| Ok((pool.address(key)?, *atoms)))
            .collect::<Result<Vec<_>, String>>()?;
        if let Some(to) = fee_to.filter(|_| plan.fee > 0) {
            pays.push((to, plan.fee));
        }
        let block = stark::template_paying(
            &self.state.storage,
            profile,
            &parent,
            &pays,
            transactions,
            super::now_secs(),
        )?;
        pool.remember(&block.header.merkle_root, plan);
        Ok((block, reward))
    }

    /// A full address, or the one this node's directory has for a short one.
    fn resolve(&self, text: &str) -> Result<Address, String> {
        let network = self.state.profile.network;
        if let Ok(address) = Address::decode(text, network) {
            return Ok(address);
        }
        let short = ShortAddress::decode(text, network).map_err(|e| e.to_string())?;
        match stark_directory::lookup(&self.state.storage, &short) {
            Ok(Some((full, _))) => Ok(full),
            Ok(None) => Err(format!(
                "this node does not know the short address {text}: publish the \
                 wallet's address on it, or log in with the full v2 address"
            )),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Wait for a crypto worker slot. Callers are blocking threads.
    fn permit(&self) -> Result<tokio::sync::OwnedSemaphorePermit, String> {
        futures::executor::block_on(self.state.work.clone().acquire_owned())
            .map_err(|e| e.to_string())
    }
}

impl Backend for StarkBackend {
    fn chain_id(&self) -> &str {
        self.state.profile.chain_id
    }

    fn storage(&self) -> &RocksDbStorage {
        &self.state.storage
    }

    fn payout_for(&self, login: &str) -> Result<String, String> {
        // The node's operator chose who is paid (--share-to): every login,
        // a worker name or an address, mines the same shared block.
        if !self.shares.is_empty() {
            return Ok(SHARED.to_string());
        }
        // A pool: one job for every login (who it is, `pool_login` says).
        if self.pool.is_some() {
            return Ok(POOL.to_string());
        }
        let login = login.trim();
        let profile = self.state.profile;
        if let Ok(address) = Address::decode(login, profile.network) {
            return address.encode().map_err(|e| e.to_string());
        }
        // A short address pays its full one, if this node's directory has it.
        if ShortAddress::decode(login, profile.network).is_ok() {
            return self.resolve(login)?.encode().map_err(|e| e.to_string());
        }
        // A deposit address of an exchange: its customer code would be lost,
        // because a block reward carries no memo.
        if IntegratedAddress::decode(login, profile.network).is_ok() {
            return Err(format!(
                "that is a deposit address with a customer code: mining pays no code, so log in \
                 with your own wallet's {} address",
                profile.name
            ));
        }
        // An address of another network, a v1 address or a mistyped one:
        // paying the node's default instead would mine for someone else
        // without the miner noticing.
        if looks_like_v2_address(login) || looks_like_quantic_address(login) {
            return Err(format!(
                "log in with the full {} v2 address of your wallet ({})",
                profile.name,
                profile.chain_id
            ));
        }
        self.default_address
            .as_ref()
            .ok_or_else(|| "log in with your Zoka Quantic v2 address".to_string())?
            .encode()
            .map_err(|e| e.to_string())
    }

    fn ready(&self) -> Result<(), String> {
        let height = self
            .state
            .storage
            .get_chain_height()
            .map_err(|e| format!("{e:?}"))?;
        self.state.in_step(height)
    }

    fn template(&self, payout: &str) -> Result<(Block, u64), String> {
        if let Some(pool) = self.pool.as_ref().filter(|_| payout == POOL) {
            return self.pool_template(pool);
        }
        let profile = self.state.profile;
        let mut pays = if payout == SHARED && !self.shares.is_empty() {
            self.shares
                .iter()
                .map(|(text, weight)| Ok((self.resolve(text)?, *weight)))
                .collect::<Result<Vec<_>, String>>()?
        } else {
            vec![(
                Address::decode(payout, profile.network).map_err(|e| e.to_string())?,
                1,
            )]
        };
        let _permit = self.permit()?;
        let (parent, transactions) = {
            let _gate = self.state.gate.lock().map_err(|_| "node gate poisoned")?;
            let transactions = self
                .state
                .mempool
                .lock()
                .map_err(|_| "mempool poisoned")?
                .select();
            (self.state.tip()?, transactions)
        };
        let fees = transactions
            .iter()
            .try_fold(0u64, |sum, tx| sum.checked_add(tx.statement.fee))
            .ok_or("fee overflow")?;
        // Before the coinbase upgrade (and for block 1, the premine) a block
        // pays one address: the first share takes it all.
        let next = u32::try_from(parent.block_height.saturating_add(1)).map_err(|e| e.to_string())?;
        if pays.len() > coinbase_outputs_allowed(profile.network, next) {
            pays.truncate(1);
        }
        // As with the built-in miner, a block arriving meanwhile only makes
        // this template stale; it is still valid on its parent.
        let block = stark::template_paying(
            &self.state.storage,
            profile,
            &parent,
            &pays,
            transactions,
            super::now_secs(),
        )?;
        let height = u32::try_from(block.header.block_height).map_err(|e| e.to_string())?;
        // Block 1 pays the premine: not a mining reward.
        let reward = if height == 1 {
            fees
        } else {
            subsidy(height).saturating_add(fees)
        };
        Ok((block, reward))
    }

    fn found(&self, block: Block, reward_atoms: u64, network_difficulty: u128) -> bool {
        let imported = self.permit().and_then(|_permit| {
            let (canonical, orphaned) = {
                let _gate = self.state.gate.lock().map_err(|_| "node gate poisoned")?;
                super::stark_node::import_mined_with_orphans_locked(&self.state, &block)?
            };
            super::stark_node::resurrect_transfers(&self.state, orphaned);
            Ok(canonical)
        });
        match imported {
            Ok(canonical) => {
                println!(
                    "{}",
                    serde_json::json!({"stratum_block":block.header.hash,"height":block.header.block_height,
                        "reward_atoms":reward_atoms,"canonical":canonical})
                );
                // The pool records it, canonical or not (a side branch may
                // win later), and reviews the chain at once.
                if let Some(pool) = &self.pool {
                    let header = &block.header;
                    if pool.found(
                        &header.merkle_root,
                        header.block_height,
                        &header.hash,
                        header.timestamp,
                        network_difficulty,
                    ) {
                        self.tip_changed();
                    }
                }
                canonical
            }
            Err(reason) => {
                eprintln!("STARK stratum block rejected: {reason}");
                false
            }
        }
    }

    fn pool_mode(&self) -> bool {
        self.pool.is_some()
    }

    /// A pool's login is the address it pays: full, or short if this node's
    /// directory knows it. A worker name alone, a deposit address or an
    /// address of another chain is refused.
    fn pool_login(&self, login: &str, worker: &str) -> Result<PoolMiner, String> {
        let pool = self.pool.as_ref().ok_or("this node runs no pool")?;
        let login = login.trim();
        let profile = self.state.profile;
        let address = if let Ok(address) = Address::decode(login, profile.network) {
            address
        } else if ShortAddress::decode(login, profile.network).is_ok() {
            self.resolve(login)?
        } else if IntegratedAddress::decode(login, profile.network).is_ok() {
            return Err(format!(
                "that is a deposit address with a customer code: the pool pays no code, so log \
                 in with your own wallet's {} address",
                profile.name
            ));
        } else if looks_like_v2_address(login) || looks_like_quantic_address(login) {
            return Err(format!(
                "log in with the full or short {} v2 address of your wallet ({})",
                profile.name, profile.chain_id
            ));
        } else {
            return Err(format!(
                "this pool pays the address you log in with: put your wallet's {} address as \
                 XMRig's user (-u) and a worker name as its password (-p) or --rig-id",
                profile.name
            ));
        };
        Ok(PoolMiner {
            key: pool.register(&address)?,
            worker: worker.to_string(),
        })
    }

    fn pool_connection(&self, miner: &PoolMiner, open: bool) {
        if let Some(pool) = &self.pool {
            pool.connection(&miner.key, &miner.worker, open);
        }
    }

    fn pool_share(&self, miner: &PoolMiner, difficulty: u64, network: u128) {
        if let Some(pool) = &self.pool {
            pool.share(&miner.key, &miner.worker, difficulty, network);
        }
    }

    fn pool_rejected(&self, miner: &PoolMiner, stale: bool) {
        if let Some(pool) = &self.pool {
            pool.rejected(&miner.key, &miner.worker, stale);
        }
    }

    /// The pool's blocks against the canonical chain, read under the gate so
    /// that a reorganization is never seen half done.
    fn tip_changed(&self) {
        let Some(pool) = &self.pool else { return };
        let Ok(_gate) = self.state.gate.lock() else { return };
        let storage = &self.state.storage;
        let tip = storage.get_chain_height().unwrap_or(0);
        pool.review(
            &|height| storage.get_canonical_block_hash_at_height(height).ok().flatten(),
            tip,
        );
    }

    fn tick(&self) {
        if let Some(pool) = &self.pool {
            pool.tick();
        }
    }

    /// The pool's first template pays the connected miners for want of
    /// shares; once the window has one, the next pays who works (#22).
    fn template_outdated(&self, payout: &str) -> bool {
        payout == POOL && self.pool.as_ref().is_some_and(|pool| pool.bootstrap_outdated())
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use serde_json::{json, Value};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::{tcp::OwnedWriteHalf, TcpListener, TcpStream},
    };

    use super::*;
    use crate::{mining::pow, quantic::stark::Profile, quantic::stark_cli::open_db};
    use stark::protocol::{ledger::PREMINE, wallet::Account};

    const P: Profile = Profile::REGTEST;

    fn state(dir: &tempfile::TempDir) -> NodeState {
        let (db, _) = open_db(&dir.path().join("chain"), Some(P)).unwrap();
        NodeState::new(std::sync::Arc::new(db)).unwrap()
    }

    #[test]
    fn logins_pay_their_own_v2_address_or_the_default_never_a_mistyped_one() {
        let dir = tempfile::tempdir().unwrap();
        let mine = Account::from_seed(&[52; 32], 3, 0).unwrap().address();
        let other = Account::from_seed(&[52; 32], 2, 0).unwrap().address();
        assert!(StarkBackend::new(state(&dir), Some(other.clone())).is_err());
        let dir = tempfile::tempdir().unwrap();
        let backend = StarkBackend::new(state(&dir), Some(mine.clone())).unwrap();
        let encoded = mine.encode().unwrap();
        assert_eq!(backend.payout_for(&format!(" {encoded} ")).unwrap(), encoded);
        // A worker name mines for the node's --mine-to address.
        assert_eq!(backend.payout_for("rig-01").unwrap(), encoded);
        for login in [
            other.encode().unwrap(),
            other.short().unwrap(),
            "zqtest1abc".to_string(),
        ] {
            let err = backend.payout_for(&login).err().unwrap();
            assert!(err.contains("full regtest v2 address"), "{err}");
        }
        // A short address pays only once the directory knows it.
        let short = mine.short().unwrap();
        let err = backend.payout_for(&short).err().unwrap();
        assert!(err.contains("does not know the short address"), "{err}");
        let record = stark_directory::AddressRecord::new(&mine).unwrap();
        backend
            .state
            .directory
            .store(&backend.state.storage, 3, &record)
            .unwrap();
        assert_eq!(backend.payout_for(&short).unwrap(), encoded);
    }

    /// `--share-to`: every login mines one shared block. Before the coinbase
    /// upgrade the first address takes the whole reward; from it on the
    /// reward is split by weight, a short address once the directory knows
    /// it, and the blocks are valid on the chain.
    #[test]
    fn share_to_pays_its_list_from_the_coinbase_upgrade_on() {
        use crate::{quantic::stark::protocol::ledger::{REGTEST_COINBASE_OUTPUTS_HEIGHT, ATOMS}, state::chain::apply_block};
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        let bob = Account::from_seed(&[53; 32], 3, 0).unwrap();
        let carol = Account::from_seed(&[54; 32], 3, 0).unwrap();
        let stranger = Account::from_seed(&[55; 32], 3, 0).unwrap();
        let backend = |shares: Vec<(String, u64)>| {
            StarkBackend::new(state.clone(), None).and_then(|b| b.with_shares(shares))
        };
        let bob_full = bob.address().encode().unwrap();
        let carol_short = carol.address().short().unwrap();
        // Weights of at least 1, addresses of this chain, at most 64.
        assert!(backend(vec![(bob_full.clone(), 0)]).is_err());
        let testnet = Account::from_seed(&[53; 32], 2, 0).unwrap().address().short().unwrap();
        assert!(backend(vec![(testnet, 1)]).is_err());
        assert!(backend(vec![(bob_full.clone(), 1); 65]).is_err());
        let backend = backend(vec![(bob_full.clone(), 3), (carol_short.clone(), 1)]).unwrap();

        // Any login, a worker name or someone else's address, mines for the list.
        let stranger_full = stranger.address().encode().unwrap();
        for login in ["rig-01", stranger_full.as_str()] {
            assert_eq!(backend.payout_for(login).unwrap(), SHARED);
        }
        // Carol's short address needs the directory.
        let err = backend.template(SHARED).err().unwrap();
        assert!(err.contains("does not know the short address"), "{err}");
        let record = stark_directory::AddressRecord::new(&carol.address()).unwrap();
        state.directory.store(&state.storage, 3, &record).unwrap();

        let mine = |backend: &StarkBackend| {
            let (mut block, reward) = backend.template(SHARED).unwrap();
            let parent = state.tip().unwrap();
            let target =
                crate::quantic::compact_target_for_child(&state.storage, P.chain_id, &parent).unwrap();
            crate::quantic::solve_pow(P.chain_id, &mut block, target).unwrap();
            apply_block(&state.storage, P.chain_id, &block).unwrap();
            let values: Vec<u64> = stark::decode(&block).unwrap()[0]
                .openings
                .iter()
                .map(|opening| opening.value)
                .collect();
            (block, reward, values)
        };
        let upgrade = u64::from(REGTEST_COINBASE_OUTPUTS_HEIGHT);
        while state.tip().map_or(0, |tip| tip.block_height) + 1 < upgrade {
            let (block, _, values) = mine(&backend);
            let height = block.header.block_height;
            let expected = if height == 1 { PREMINE } else { 12 * ATOMS };
            assert_eq!(values, vec![expected], "block {height} pays bob alone");
        }
        let (block, reward, values) = mine(&backend);
        assert_eq!(block.header.block_height, upgrade);
        assert_eq!((reward, values), (12 * ATOMS, vec![9 * ATOMS, 3 * ATOMS]));
        let cb = stark::decode(&block).unwrap().remove(0);
        let (note, _) = carol
            .receive(cb.statement.commitments[1], &cb.envelopes[1])
            .unwrap();
        assert_eq!(note.value, 3 * ATOMS);
        assert!(stranger
            .receive(cb.statement.commitments[0], &cb.envelopes[0])
            .is_err());
    }

    async fn call(
        writer: &mut OwnedWriteHalf,
        lines: &mut tokio::io::Lines<BufReader<tokio::net::tcp::OwnedReadHalf>>,
        request: Value,
    ) -> Value {
        let mut line = request.to_string();
        line.push('\n');
        writer.write_all(line.as_bytes()).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(300), lines.next_line())
            .await
            .expect("stratum reply")
            .unwrap()
            .unwrap();
        serde_json::from_str(&reply).unwrap()
    }

    /// What XMRig does with a job: put a 32-bit nonce at offset 39 of the blob
    /// and compare the top 64 bits of the hash (little endian) to the target.
    fn solve(job: &Value) -> (String, String) {
        solve_from(job, 0)
    }

    fn solve_from(job: &Value, start: u32) -> (String, String) {
        let mut blob = hex::decode(job["blob"].as_str().unwrap()).unwrap();
        let seed = hex::decode(job["seed_hash"].as_str().unwrap()).unwrap();
        let target: [u8; 8] = hex::decode(job["target"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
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
        unreachable!("a 32-bit nonce space always holds an easy share")
    }

    /// Sends `request` and reads up to its reply, keeping the latest job
    /// notification that came first.
    async fn request(
        writer: &mut OwnedWriteHalf,
        lines: &mut tokio::io::Lines<BufReader<tokio::net::tcp::OwnedReadHalf>>,
        request: Value,
        latest: &mut Option<Value>,
    ) -> Value {
        let mut line = request.to_string();
        line.push('\n');
        writer.write_all(line.as_bytes()).await.unwrap();
        loop {
            let reply = tokio::time::timeout(Duration::from_secs(300), lines.next_line())
                .await
                .expect("stratum reply")
                .unwrap()
                .unwrap();
            let reply: Value = serde_json::from_str(&reply).unwrap();
            if reply["method"] == "job" {
                *latest = Some(reply["params"].clone());
                continue;
            }
            assert_eq!(reply["id"], request["id"], "{reply}");
            return reply;
        }
    }

    /// The job of `height` this connection was sent (or is sent next).
    async fn job_at(
        lines: &mut tokio::io::Lines<BufReader<tokio::net::tcp::OwnedReadHalf>>,
        height: u64,
        latest: &mut Option<Value>,
    ) -> Value {
        loop {
            if let Some(job) = latest.as_ref().filter(|job| job["height"] == height) {
                return job.clone();
            }
            let line = tokio::time::timeout(Duration::from_secs(300), lines.next_line())
                .await
                .expect("a job notification")
                .unwrap()
                .unwrap();
            let notice: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(notice["method"], "job", "{notice}");
            *latest = Some(notice["params"].clone());
        }
    }

    /// `--pool` end to end over TCP on regtest: two fake miners log in, one
    /// with its full address, the other with its short address and a rig id,
    /// and take turns sending shares (on regtest every share is a block). The
    /// pool's blocks pay both of them and the 1 % fee, each exactly as the
    /// account says; the credits add up to zero and survive a restart.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pool_pays_its_two_miners_in_its_own_blocks() {
        use crate::{
            quantic::{
                stark::protocol::ledger::{ATOMS, REGTEST_COINBASE_OUTPUTS_HEIGHT},
                stark_pool::{Pool, PoolConfig},
            },
            state::chain::apply_block,
        };
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        let alice = Account::from_seed(&[81; 32], 3, 0).unwrap();
        let bob = Account::from_seed(&[82; 32], 3, 0).unwrap();
        let operator = Account::from_seed(&[83; 32], 3, 0).unwrap();
        let solo = Account::from_seed(&[84; 32], 3, 0).unwrap();
        // Blocks 1 to 5 mined solo: the pool starts at the coinbase upgrade.
        let first = StarkBackend::new(state.clone(), None).unwrap();
        let solo_full = solo.address().encode().unwrap();
        while state.tip().unwrap().block_height + 1 < u64::from(REGTEST_COINBASE_OUTPUTS_HEIGHT) {
            let (mut block, _) = first.template(&solo_full).unwrap();
            let parent = state.tip().unwrap();
            let target =
                crate::quantic::compact_target_for_child(&state.storage, P.chain_id, &parent).unwrap();
            crate::quantic::solve_pow(P.chain_id, &mut block, target).unwrap();
            apply_block(&state.storage, P.chain_id, &block).unwrap();
        }
        let config = PoolConfig {
            fee_basis_points: 100,
            fee_to: Some(operator.address().encode().unwrap()),
            stratum: "127.0.0.1:3333".into(),
            ..PoolConfig::default()
        };
        let pool = Pool::open(state.storage.clone(), P, config.clone()).unwrap();
        let alice_full = alice.address().encode().unwrap();
        // A pool takes no --share-to and no --mine-to.
        assert!(StarkBackend::new(state.clone(), None)
            .and_then(|b| b.with_shares(vec![(alice_full.clone(), 1)]))
            .and_then(|b| b.with_pool(Arc::clone(&pool)))
            .is_err());
        assert!(StarkBackend::new(state.clone(), Some(solo.address()))
            .and_then(|b| b.with_pool(Arc::clone(&pool)))
            .is_err());
        let backend = Arc::new(
            StarkBackend::new(state.clone(), None)
                .unwrap()
                .with_pool(Arc::clone(&pool))
                .unwrap(),
        );
        // Bob logs in with his short address: this node's directory knows it.
        let record = stark_directory::AddressRecord::new(&bob.address()).unwrap();
        state.directory.store(&state.storage, 3, &record).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(crate::quantic::stratum::serve_listener(listener, backend));

        // A worker name alone is no login in a pool, nor an unknown short address.
        for login in ["rig-01".to_string(), operator.address().short().unwrap()] {
            let (reader, mut writer) = TcpStream::connect(bind).await.unwrap().into_split();
            let mut lines = BufReader::new(reader).lines();
            let refused = call(&mut writer, &mut lines, json!({"id":1,"method":"login",
                "params":{"login":login,"pass":"x"}})).await;
            let message = refused["error"]["message"].as_str().unwrap();
            assert!(message.contains("address"), "{message}");
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await,
                Ok(Ok(None))
            ));
        }

        let mut miners = Vec::new();
        for (account, login, params) in [
            (&alice, alice_full.clone(), json!({"pass":"x","agent":"XMRig/6.25.0"})),
            (&bob, bob.address().short().unwrap(), json!({"pass":"x","rigid":"rig-b","agent":"XMRig/6.25.0"})),
        ] {
            let (reader, mut writer) = TcpStream::connect(bind).await.unwrap().into_split();
            let mut lines = BufReader::new(reader).lines();
            let mut params = params;
            params["login"] = json!(login);
            let mut latest = None;
            let reply = request(&mut writer, &mut lines, json!({"id":2,"method":"login","params":params}), &mut latest).await;
            assert!(reply["error"].is_null(), "{reply}");
            let session = reply["result"]["id"].as_str().unwrap().to_string();
            let job = reply["result"]["job"].clone();
            assert_eq!(job["height"], u64::from(REGTEST_COINBASE_OUTPUTS_HEIGHT));
            miners.push((account, writer, lines, session, Some(job)));
        }
        let keys: Vec<String> = [&alice, &bob].iter().map(|a| a.address().short().unwrap()).collect();

        // Six blocks, the miners taking turns.
        let start = u64::from(REGTEST_COINBASE_OUTPUTS_HEIGHT);
        for round in 0..6u64 {
            let height = start + round;
            let (_, writer, lines, session, latest) = &mut miners[(round % 2) as usize];
            let job = job_at(lines, height, latest).await;
            let (nonce, result) = solve(&job);
            let accepted = request(writer, lines, json!({"id":10 + round,"method":"submit",
                "params":{"id":session,"job_id":job["job_id"],"nonce":nonce,"result":result}}), latest).await;
            assert_eq!(accepted["result"]["status"], "OK", "{accepted}");
            assert_eq!(state.storage.get_chain_height().unwrap(), height);
        }

        // Every pool block pays the fee to the operator and the rest to the
        // two miners, as the pool recorded.
        let mut received = [0u64; 2];
        let mut both = 0;
        for height in start..start + 6 {
            let block = state.storage.get_canonical_block_by_height(height).unwrap().unwrap();
            let cb = stark::decode(&block).unwrap().remove(0);
            let mut fee = 0;
            let mut paid = [0u64; 2];
            for (i, commitment) in cb.statement.commitments.iter().enumerate() {
                if let Ok((note, _)) = operator.receive(*commitment, &cb.envelopes[i]) {
                    fee += note.value;
                    continue;
                }
                let (owner, value) = [&alice, &bob]
                    .iter()
                    .enumerate()
                    .find_map(|(owner, account)| {
                        account
                            .receive(*commitment, &cb.envelopes[i])
                            .ok()
                            .map(|(note, _)| (owner, note.value))
                    })
                    .unwrap_or_else(|| panic!("block {height}: output {i} pays a stranger"));
                paid[owner] += value;
            }
            assert_eq!(fee, 12 * ATOMS / 100, "block {height}: the 1 % fee");
            assert_eq!(paid[0] + paid[1] + fee, 12 * ATOMS, "block {height}: the whole reward");
            both += usize::from(paid[0] > 0 && paid[1] > 0);
            received[0] += paid[0];
            received[1] += paid[1];
        }
        assert!(received[0] > 0 && received[1] > 0, "{received:?}");
        assert!(both >= 1, "some block pays both miners");
        let tip = state.storage.get_chain_height().unwrap();
        // The account: what each was paid, credits that add up to zero.
        for (index, key) in keys.iter().enumerate() {
            let miner = pool.miner(key, tip).unwrap().unwrap();
            assert_eq!(miner["paid_atoms"], received[index], "{miner}");
        }
        assert_eq!(pool.credits().values().sum::<i64>(), 0);
        let stats = pool.stats(tip, 256, 2.0).unwrap();
        assert_eq!((stats["blocks_found"].as_u64(), stats["miners"].as_u64(), stats["workers"].as_u64()), (Some(6), Some(2), Some(2)));
        let bob_miner = pool.miner(&keys[1], tip).unwrap().unwrap();
        assert_eq!(bob_miner["workers"][0]["name"], "rig-b");
        let blocks = pool.blocks(tip, 50, None).unwrap();
        assert_eq!(blocks["blocks"].as_array().unwrap().len(), 6);
        assert_eq!(blocks["blocks"][0]["height"], tip);
        // Each block was found by one share weighing the network's difficulty
        // of its job (on regtest a share is a block): an effort of exactly 1.
        for block in blocks["blocks"].as_array().unwrap() {
            assert_eq!(block["effort"], 1.0, "{block}");
        }
        assert_eq!(stats["round_effort"], 0.0);

        // Alice sends a share whose result is wrong and one of a job she was
        // never sent: one invalid and one stale on her worker's line.
        {
            let (_, writer, lines, session, latest) = &mut miners[0];
            let job = job_at(lines, start + 6, latest).await;
            let (nonce, result) = solve(&job);
            let mut wrong = hex::decode(&result).unwrap();
            wrong[0] ^= 1;
            let refused = request(writer, lines, json!({"id":30,"method":"submit",
                "params":{"id":session,"job_id":job["job_id"],"nonce":nonce,"result":hex::encode(wrong)}}), latest).await;
            assert!(refused["error"]["message"].as_str().unwrap().contains("does not match"), "{refused}");
            let late = request(writer, lines, json!({"id":31,"method":"submit",
                "params":{"id":session,"job_id":"gone","nonce":nonce,"result":result}}), latest).await;
            assert!(late["error"]["message"].as_str().unwrap().contains("stale"), "{late}");
        }
        let alice_miner = pool.miner(&keys[0], tip).unwrap().unwrap();
        let worker = &alice_miner["workers"][0];
        assert_eq!(
            (&worker["name"], &worker["accepted"], &worker["rejected"], &worker["stale"], &worker["online"]),
            (&json!("default"), &json!(3), &json!(1), &json!(1), &json!(true)),
            "{alice_miner}"
        );
        let bob_worker = &pool.miner(&keys[1], tip).unwrap().unwrap()["workers"][0];
        assert_eq!((&bob_worker["accepted"], &bob_worker["rejected"], &bob_worker["stale"]), (&json!(3), &json!(0), &json!(0)));

        // A restart keeps the account.
        pool.save().unwrap();
        let credits = pool.credits();
        drop(miners);
        let again = Pool::open(state.storage.clone(), P, config).unwrap();
        assert_eq!(again.credits(), credits);
        assert_eq!(again.miner(&keys[0], tip).unwrap().unwrap()["paid_atoms"], received[0]);
    }

    // End to end over TCP on the regtest chain (CPU PoW, hence serve_listener
    // rather than the RandomX-only serve_backend).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn xmrig_messages_mine_a_stark_block_that_pays_the_login() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(&dir);
        let miner = Account::from_seed(&[51; 32], 3, 0).unwrap();
        let backend = Arc::new(StarkBackend::new(state.clone(), None).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(crate::quantic::stratum::serve_listener(listener, backend));
        let (reader, mut writer) = TcpStream::connect(bind).await.unwrap().into_split();
        let mut lines = BufReader::new(reader).lines();

        let refused = call(&mut writer, &mut lines, json!({"id":1,"method":"login",
            "params":{"login":"rig-01","pass":"x","agent":"XMRig/6.25.0"}})).await;
        assert!(refused["error"]["message"].as_str().unwrap().contains("v2 address"));
        // A refused login closes the connection: XMRig would otherwise wait
        // for a job forever instead of retrying.
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await,
            Ok(Ok(None))
        ));
        let (reader, mut writer) = TcpStream::connect(bind).await.unwrap().into_split();
        let mut lines = BufReader::new(reader).lines();

        let address = miner.address().encode().unwrap();
        let login = call(&mut writer, &mut lines, json!({"id":2,"method":"login",
            "params":{"login":address,"pass":"x","agent":"XMRig/6.25.0","algo":["rx/0"]}})).await;
        assert!(login["error"].is_null(), "{login}");
        let session = login["result"]["id"].as_str().unwrap().to_string();
        let job = login["result"]["job"].clone();
        assert_eq!(job["height"], 1);
        assert_eq!(job["algo"], "rx/0");
        assert_eq!(
            hex::decode(job["blob"].as_str().unwrap()).unwrap().len(),
            pow::QUANTIC_POW_BLOB_BYTES
        );

        // On an empty chain the template is not stale: no new job (each one a
        // coinbase proof) until there is a block.
        assert!(tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .is_err());

        let (nonce, result) = solve(&job);
        // A wrong result is refused, and its nonce is not recorded: only an
        // accepted share's is (ZQ-09C).
        let mut other: [u8; 4] = hex::decode(&nonce).unwrap().try_into().unwrap();
        other[0] ^= 1;
        let rejected = call(&mut writer, &mut lines, json!({"id":3,"method":"submit",
            "params":{"id":session,"job_id":job["job_id"],"nonce":hex::encode(other),"result":result}})).await;
        assert!(rejected["error"]["message"].as_str().unwrap().contains("does not match"));
        // In regtest the share target is the block target: this share is block 1.
        let accepted = call(&mut writer, &mut lines, json!({"id":4,"method":"submit",
            "params":{"id":session,"job_id":job["job_id"],"nonce":nonce,"result":result}})).await;
        assert_eq!(accepted["result"]["status"], "OK", "{accepted}");
        let again = call(&mut writer, &mut lines, json!({"id":5,"method":"submit",
            "params":{"id":session,"job_id":job["job_id"],"nonce":nonce,"result":result}})).await;
        assert!(again["error"]["message"].as_str().unwrap().contains("duplicate"));

        let block = state.storage.get_canonical_block_by_height(1).unwrap().unwrap();
        assert_eq!(state.storage.get_chain_height().unwrap(), 1);
        let reward = stark::decode(&block).unwrap().remove(0);
        let (note, _) = miner
            .receive(reward.statement.commitments[0], &reward.envelopes[0])
            .unwrap();
        assert_eq!(note.value, PREMINE);

        // The new tip brings this login a job on top of block 1.
        let notice = tokio::time::timeout(Duration::from_secs(300), lines.next_line())
            .await
            .expect("job notification")
            .unwrap()
            .unwrap();
        let notice: Value = serde_json::from_str(&notice).unwrap();
        assert_eq!(notice["method"], "job");
        assert_eq!(notice["params"]["height"], 2);
        assert_ne!(notice["params"]["job_id"], job["job_id"]);
        let status = crate::quantic::stratum::status();
        assert!(status.accepted_shares >= 1 && status.blocks_found >= 1);

        // A second solution of the old job is still a good share, but its
        // block only joins a side branch: it does not count as found.
        let first = u32::from_le_bytes(hex::decode(&nonce).unwrap().try_into().unwrap());
        let (late, late_result) = solve_from(&job, first + 1);
        let side = call(&mut writer, &mut lines, json!({"id":6,"method":"submit",
            "params":{"id":session,"job_id":job["job_id"],"nonce":late,"result":late_result}})).await;
        assert_eq!(side["result"]["status"], "OK", "{side}");
        assert_eq!(state.storage.get_chain_height().unwrap(), 1);
        assert_eq!(
            state.storage.get_canonical_block_by_height(1).unwrap().unwrap().header.hash,
            block.header.hash
        );
        assert_eq!(crate::quantic::stratum::status().blocks_found, status.blocks_found);
    }
}
