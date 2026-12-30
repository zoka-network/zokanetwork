//! The official pool without custody (`serve --pool`): the design is the
//! «17/12/2026» section of `docs/QUANTIC-POOL-DE-MINERIA.md`, the operator's
//! guide `docs/POOL-OPERATOR.md`.
//!
//! Every block the pool finds pays its miners in its own coinbase, so the
//! pool never holds coins. What it keeps is an account of who brought how much
//! work and how much each was paid:
//!
//! - **The window (PPLNS).** The latest shares, each weighing its difficulty,
//!   that add up to `--pool-window` times the network's difficulty.
//! - **The credit.** When a pool block is canonical, its reward less the
//!   pool's fee is credited to the miners of the window it was found with, in
//!   proportion to their work, and what its coinbase paid them is debited.
//! - **The plan of a template.** What each miner is owed once this block is
//!   credited (its credit plus its part of this block), the largest first, up
//!   to `--pool-max-outputs` outputs (the fee is one of them). A coinbase pays
//!   its whole reward, so when more miners are owed than the block has
//!   outputs, the rest goes in equal parts to those it pays, as an advance: a
//!   negative credit, worked off in the next blocks. Only a miner with a share
//!   in the window gets an advance; the first template of a new pool, before
//!   any share, is the one exception (see [`plan`]).
//! - **Orphans and reorganizations.** At every new tip the pool reviews its
//!   recent blocks: one that left the canonical chain undoes its credit and
//!   its debit, and does them again if it comes back.
//!
//! A block credits what it pays, so the credits always add up to zero.
//! Nothing here touches consensus: a template is an ordinary coinbase of up to
//! `MAX_COINBASE_OUTPUTS` outputs.
//!
//! The account lives in the node's database under keys of its own
//! (`quantic:pool:*`), not in a column family of its own: a node that goes
//! back to a release without the pool still opens the database. The ledger
//! (credits, payments, blocks) is written at every change; the window at most
//! every [`SAVE_EVERY`], so a crash loses at most those seconds of shares. An
//! address joins the ledger with its first accepted share, not at its login,
//! and the ledger that lists it is written within [`SAVE_EVERY`] too.
//!
//! What the web shows besides the account is measured, never per share
//! beyond counters: the work since the pool's last block (its effort), the
//! effort of each block, and a chart of the pool sampled every
//! [`HISTORY_STEP_SECS`] by a timer (kept in the database too). The workers'
//! share counters and each miner's chart live in memory only.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::stark::{
    protocol::{
        ledger::{maturity, ATOMS},
        model::MAX_COINBASE_OUTPUTS,
        wallet::{Address, ShortAddress},
    },
    Profile,
};
use crate::storage::RocksDbStorage;

/// Outputs of a pool block by default: 15 miners and the fee. Each output
/// is some 2.6 KB that every light wallet proves when it scans.
pub const DEFAULT_MAX_OUTPUTS: usize = 16;
/// The window by default: twice the network's difficulty, about two blocks
/// of work.
pub const DEFAULT_WINDOW: u64 = 2;
/// The minimum payout by default: 0.1 coins. It only holds back who left (see
/// [`plan`]), so it is low: with 1 coin and more miners than outputs, whoever
/// left with less was never paid.
pub const DEFAULT_MIN_PAYOUT: u64 = ATOMS / 10;
/// The largest fee a node takes: 10 % (in hundredths of a percent). A typo
/// such as `--pool-fee 100` is refused instead of taking every block.
pub const MAX_FEE_BASIS_POINTS: u32 = 1_000;
/// The longest window, in network difficulties.
pub const MAX_WINDOW: u64 = 16;
/// The largest minimum payout: 1,000 coins.
pub const MAX_MIN_PAYOUT: u64 = 1_000 * ATOMS;

const WINDOW_KEY: &str = "quantic:pool:window";
const LEDGER_KEY: &str = "quantic:pool:ledger";
const ADDRESS_PREFIX: &str = "quantic:pool:address:";
/// The work since the pool's last block, written with the window. Keys of
/// their own, not new fields of the ledger: a node of the release before
/// still reads the ledger, and ignores these.
const ROUND_KEY: &str = "quantic:pool:round";
/// The effort of each block, by hash, written with the ledger.
const EFFORTS_KEY: &str = "quantic:pool:efforts";
/// The pool's chart (`/pool/history`).
const HISTORY_KEY: &str = "quantic:pool:history";
/// The format of what is stored, for a later change to read the older one.
const FORMAT: u32 = 1;
/// Pool blocks kept for the web and the miners' payment lists.
const MAX_BLOCKS: usize = 1_000;
/// Shares the window keeps at most, whatever the network's difficulty.
const MAX_WINDOW_SHARES: usize = 500_000;
/// Addresses the pool knows at most. When it is full, those that left
/// nothing in the account make room (at most every [`SWEEP_EVERY`]); a
/// login of a new address that still finds no room is refused.
const MAX_MINERS: usize = 100_000;
/// Worker names kept per address; more share the last one's line.
const MAX_WORKERS: usize = 64;
/// Templates whose plan is remembered: one per new tip or 30 s.
const MAX_PLANS: usize = 64;
/// How often the window is written, at most.
pub const SAVE_EVERY: Duration = Duration::from_secs(10);
/// The hashrates the API shows: over ten minutes, and over an hour.
const HASHRATE_SECS: u64 = 600;
const HOUR_SECS: u64 = 3_600;
const DAY_SECS: u64 = 86_400;
const WEEK_SECS: u64 = 7 * DAY_SECS;
/// The pool's chart: a sample at every multiple of five minutes of the clock,
/// kept for a day, and the average of every hour, kept for a week.
pub const HISTORY_STEP_SECS: u64 = 300;
const HISTORY_SAMPLES: usize = 288;
const HOURLY_SAMPLES: usize = 168;
/// A miner's chart: its hashrate at every multiple of ten minutes, for a day,
/// in memory only.
const MINER_STEP_SECS: u64 = 600;
const MINER_SAMPLES: usize = 144;
/// Miners with a chart at once; past it, a new miner waits for a free one.
const MAX_MINER_HISTORIES: usize = 4_096;
/// A worker is online with a share in the last ten minutes, and listed for
/// a day after its last share.
const ONLINE_SECS: u64 = 600;
/// Worker lines kept at once, every miner's together (16 for each of the
/// Stratum's 1,024 connections). Past it a new worker is not listed until
/// the idle ones are swept; its shares still count for the account.
const MAX_TRACKED_WORKERS: usize = 16_384;
/// How often the idle workers are swept, and how often at most when the
/// lines are full.
const SWEEP_EVERY: u64 = 60;
const FULL_SWEEP_EVERY: u64 = 10;
/// Payments listed for one miner.
const MAX_MINER_PAYMENTS: usize = 100;
/// Blocks a `/pool/blocks` page lists by default, and at most.
pub const DEFAULT_BLOCKS_PAGE: usize = 50;
pub const MAX_BLOCKS_PAGE: usize = 100;

/// How a node runs its pool (`serve --pool` and the `--pool-*` flags).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolConfig {
    /// The fee in hundredths of a percent (100 = 1 %).
    pub fee_basis_points: u32,
    /// Where the fee goes: a full or short address of the chain.
    pub fee_to: Option<String>,
    /// What a miner with no share left in the window must be owed, in atoms,
    /// to be paid ahead of those still working. A smaller balance waits until a
    /// block has an output and reward to spare.
    pub min_payout: u64,
    /// Outputs of a pool block, the fee's included.
    pub max_outputs: usize,
    /// The window, in network difficulties.
    pub window: u64,
    /// Where miners point XMRig, as `/pool/stats` shows it.
    pub stratum: String,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            fee_basis_points: 0,
            fee_to: None,
            min_payout: DEFAULT_MIN_PAYOUT,
            max_outputs: DEFAULT_MAX_OUTPUTS,
            window: DEFAULT_WINDOW,
            stratum: String::new(),
        }
    }
}

impl PoolConfig {
    /// The limits of every value, and a fee address when there is a fee.
    pub fn check(&self) -> Result<(), String> {
        if self.fee_basis_points > MAX_FEE_BASIS_POINTS {
            return Err("--pool-fee is at most 10 (percent)".into());
        }
        if self.fee_basis_points > 0 && self.fee_to.is_none() {
            return Err("--pool-fee needs --pool-fee-to ADDRESS: who the fee pays".into());
        }
        if self.fee_basis_points == 0 && self.fee_to.is_some() {
            return Err("--pool-fee-to pays the fee: add --pool-fee PERCENT (above 0)".into());
        }
        if self.fee_basis_points > 0 && self.max_outputs < 2 {
            return Err("--pool-max-outputs is at least 2 with a fee: the fee is an output of its own".into());
        }
        if !(1..=MAX_COINBASE_OUTPUTS).contains(&self.max_outputs) {
            return Err(format!("--pool-max-outputs is 1 to {MAX_COINBASE_OUTPUTS}"));
        }
        if !(1..=MAX_MIN_PAYOUT).contains(&self.min_payout) {
            return Err("--pool-min-payout is above 0 and at most 1000 (coins)".into());
        }
        if !(1..=MAX_WINDOW).contains(&self.window) {
            return Err(format!("--pool-window is 1 to {MAX_WINDOW} (network difficulties)"));
        }
        Ok(())
    }

    pub fn fee_percent(&self) -> f64 {
        f64::from(self.fee_basis_points) / 100.0
    }
}

/// `--pool-fee`: a percentage with at most two decimals, in hundredths.
pub fn parse_fee(text: &str) -> Result<u32, String> {
    let points = parse_decimal(text, 2)
        .ok_or_else(|| format!("--pool-fee {text}: a percentage such as 0, 1 or 0.5"))?;
    u32::try_from(points)
        .ok()
        .filter(|points| *points <= MAX_FEE_BASIS_POINTS)
        .ok_or_else(|| format!("--pool-fee {text}: at most 10 (percent)"))
}

/// `--pool-min-payout`: coins with at most six decimals, in atoms.
pub fn parse_coins(text: &str) -> Result<u64, String> {
    parse_decimal(text, 6)
        .and_then(|atoms| u64::try_from(atoms).ok())
        .filter(|atoms| (1..=MAX_MIN_PAYOUT).contains(atoms))
        .ok_or_else(|| format!("--pool-min-payout {text}: coins above 0 and at most 1000, such as 1 or 0.5"))
}

/// A decimal without sign with at most `places` decimals, times 10^places.
fn parse_decimal(text: &str, places: u32) -> Option<u128> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty())
        || !digits(whole)
        || !digits(fraction)
        || whole.len() > 12
        || fraction.len() > places as usize
    {
        return None;
    }
    let whole: u128 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let fraction: u128 = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u128>().ok()? * 10u128.pow(places - fraction.len() as u32)
    };
    Some(whole * 10u128.pow(places) + fraction)
}

/// Who a template pays: miners by the key of their account (their short
/// address) and the fee. `payments` and `fee` add up to `reward`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub reward: u64,
    pub fee: u64,
    pub payments: Vec<(String, u64)>,
    /// Made before anyone had a share: it pays the connected miners for
    /// want of anyone else, and the Stratum replaces it as soon as the window
    /// has a share ([`Pool::bootstrap_outdated`]). Never stored.
    #[serde(default)]
    pub bootstrap: bool,
}

impl Plan {
    /// What the miners get: the reward less the fee.
    pub fn distributed(&self) -> u64 {
        self.reward - self.fee
    }
}

/// What a plan is made of.
pub(crate) struct PlanInput<'a> {
    pub reward: u64,
    pub fee_basis_points: u32,
    /// Whether there is an address to pay the fee to.
    pub fee_enabled: bool,
    /// Outputs the block may have: the node's and the chain's limit.
    pub outputs: usize,
    pub min_payout: u64,
    pub credits: &'a BTreeMap<String, i64>,
    pub window: &'a BTreeMap<String, u128>,
    /// The miners connected now, for a pool where nobody has a share yet.
    pub connected: &'a [String],
}

/// The plan of a template (see the module's notes). What a miner is owed is
/// its credit plus its part of this block, the same [`split`] that
/// [`Book::record`] credits when the block is found.
///
/// 1. The fee, if there is room for its output.
/// 2. The miners that left the window and are owed the minimum payout or
///    more, the largest first, each in full: no later block credits them.
/// 3. The working miners (those in the window), the largest first while there
///    are outputs, each what it is owed. If the reward does not cover them
///    all, each the same fraction of it.
/// 4. The miners that left with less than the minimum payout, if there are
///    outputs and reward to spare.
/// 5. What is left when more miners are owed than there are outputs: an
///    advance, in equal parts to the working miners just paid.
/// 6. With nobody in the window and no credit to pay (a new pool), the
///    connected miners in equal parts, as a `bootstrap` plan: a template is
///    needed before the first share can exist.
///
/// The credits add up to zero, so what the miners are owed adds up to the
/// reward or more: while there is an output for each, nobody is advanced
/// anything, and one block settles whatever the account had.
///
/// Bug bounty 26/12/2026 (154): before, the credits over the minimum payout
/// were paid first and the rest went to the heaviest miners of the window by
/// weight, whatever they already owed. With more miners than outputs, the big
/// ones got in every block the part of the small ones that did not fit, until
/// each of these was owed a whole minimum payout, and could leave with it: with
/// half of the work next to 100 small miners, 1.75 times its due after 17
/// blocks. Now what a miner already owes counts, and an advance is a fraction
/// of one block, shared by everyone the block pays.
///
/// Bug bounty 26/12/2026 (#22): before, the connected miners took the advance
/// whenever the window was empty, and the pool's template lived its 30 s, so
/// the first blocks of a new pool paid idle connections as much as the miner
/// that found them, and left them a debt they never worked off. Now a
/// bootstrap plan is replaced at the first share, and only a block found by
/// the pool's very first shares can pay them.
pub(crate) fn plan(input: &PlanInput) -> Result<Plan, String> {
    let outputs = input.outputs.clamp(1, MAX_COINBASE_OUTPUTS);
    let fee = if input.fee_enabled && outputs >= 2 {
        (u128::from(input.reward) * u128::from(input.fee_basis_points) / 10_000) as u64
    } else {
        0
    };
    let slots = outputs - usize::from(fee > 0);
    let mut left = input.reward - fee;
    let window: Vec<(String, u128)> = ranked(input.window)
        .into_iter()
        .map(|(key, weight)| (key.clone(), weight))
        .collect();
    let working: BTreeSet<&str> = window.iter().map(|(key, _)| key.as_str()).collect();

    // Who is owed something, the largest first (then by key, so that every
    // node reaches the same plan).
    let parts = split(left, &window);
    let mut account: BTreeMap<&str, i128> = input
        .credits
        .iter()
        .map(|(key, credit)| (key.as_str(), i128::from(*credit)))
        .collect();
    for (key, part) in &parts {
        *account.entry(key.as_str()).or_default() += i128::from(*part);
    }
    let mut owed: Vec<(&str, u64)> = account
        .into_iter()
        .filter_map(|(key, amount)| Some((key, u64::try_from(amount).ok().filter(|amount| *amount > 0)?)))
        .collect();
    owed.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let (mut active, gone): (Vec<_>, Vec<_>) = owed.into_iter().partition(|(key, _)| working.contains(key));
    let (gone, small): (Vec<_>, Vec<_>) =
        gone.into_iter().partition(|(_, amount)| *amount >= input.min_payout);

    let mut payments: Vec<(String, u64)> = Vec::new();
    pay_gone(&mut payments, &mut left, &gone, slots, !window.is_empty());

    active.truncate(if left > 0 { slots - payments.len() } else { 0 });
    let total: u128 = active.iter().map(|(_, amount)| u128::from(*amount)).sum();
    if total > u128::from(left) {
        let weights: Vec<(String, u128)> = active
            .iter()
            .map(|(key, amount)| (key.to_string(), u128::from(*amount)))
            .collect();
        payments.extend(split(left, &weights));
        left = 0;
    } else {
        payments.extend(active.iter().map(|(key, amount)| (key.to_string(), *amount)));
        left -= total as u64;
    }

    pay_gone(&mut payments, &mut left, &small, slots, !window.is_empty() && active.is_empty());

    let mut bootstrap = false;
    if left > 0 {
        let mut takers: Vec<(String, u128)> = active.iter().map(|(key, _)| (key.to_string(), 1)).collect();
        if takers.is_empty() {
            // Everyone working owes more than its part of this block.
            takers = window.iter().take(slots - payments.len()).cloned().collect();
        }
        if takers.is_empty() {
            // Nobody in the window: in proportion to what those paid get.
            takers = payments
                .iter()
                .map(|(key, amount)| (key.clone(), u128::from(*amount)))
                .collect();
        }
        if takers.is_empty() {
            // Nobody has worked yet: a new pool's first template.
            let mut connected: Vec<&String> = input.connected.iter().collect();
            connected.sort();
            connected.dedup();
            takers = connected
                .into_iter()
                .take(slots)
                .map(|key| (key.clone(), 1))
                .collect();
            bootstrap = !takers.is_empty();
        }
        if takers.is_empty() {
            return Err("the pool has no miner to pay yet".into());
        }
        for (key, amount) in split(left, &takers) {
            match payments.iter_mut().find(|(paid, _)| *paid == key) {
                Some((_, paid)) => *paid += amount,
                None => payments.push((key, amount)),
            }
        }
    }
    payments.retain(|(_, amount)| *amount > 0);
    Ok(Plan {
        reward: input.reward,
        fee,
        payments,
        bootstrap,
    })
}

/// Pays miners that left the window, each up to what it is owed, while there
/// are outputs and reward. `keep_one`: a working miner still needs an output,
/// so the last one goes to a miner that left only if it takes all that is
/// left; an advance to it would never be worked off.
fn pay_gone(payments: &mut Vec<(String, u64)>, left: &mut u64, gone: &[(&str, u64)], slots: usize, keep_one: bool) {
    for (key, amount) in gone {
        if *left == 0 || payments.len() == slots {
            break;
        }
        if keep_one && payments.len() + 1 == slots && *amount < *left {
            continue;
        }
        let amount = (*amount).min(*left);
        payments.push((key.to_string(), amount));
        *left -= amount;
    }
}

/// The window's miners, heaviest first (then by key, so that every node
/// reaches the same plan).
fn ranked(window: &BTreeMap<String, u128>) -> Vec<(&String, u128)> {
    let mut ranked: Vec<(&String, u128)> = window
        .iter()
        .filter(|(_, weight)| **weight > 0)
        .map(|(key, weight)| (key, *weight))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    ranked
}

/// `total` split by weight, rounded down; what rounding leaves goes to the
/// first (the heaviest).
fn split(total: u64, weights: &[(String, u128)]) -> Vec<(String, u64)> {
    let mut sum: u128 = weights.iter().map(|(_, weight)| *weight).sum();
    // Weights below 2^64 keep `total × weight` inside a u128.
    let mut shift = 0;
    while sum >> shift > u128::from(u64::MAX) {
        shift += 1;
    }
    let scaled: Vec<u128> = weights.iter().map(|(_, weight)| (weight >> shift).max(1)).collect();
    sum = scaled.iter().sum();
    if weights.is_empty() || sum == 0 {
        return vec![];
    }
    let mut parts: Vec<(String, u64)> = weights
        .iter()
        .zip(&scaled)
        .map(|((key, _), weight)| (key.clone(), (u128::from(total) * weight / sum) as u64))
        .collect();
    let given: u64 = parts.iter().map(|(_, amount)| *amount).sum();
    parts[0].1 += total - given;
    parts
}

/// One share in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Share {
    miner: Arc<str>,
    difficulty: u64,
    time: u64,
}

/// The latest shares that add up to the window's length.
#[derive(Default, Debug)]
struct Window {
    shares: VecDeque<Share>,
    sum: u128,
    by_miner: BTreeMap<String, u128>,
}

impl Window {
    /// A share; then the oldest go while the rest still fill `length`.
    fn push(&mut self, miner: &str, difficulty: u64, time: u64, length: u128) {
        let miner: Arc<str> = match self.shares.back() {
            Some(last) if &*last.miner == miner => Arc::clone(&last.miner),
            _ => Arc::from(miner),
        };
        self.add(Share { miner, difficulty, time });
        while let Some(front) = self.shares.front() {
            let rest = self.sum - u128::from(front.difficulty);
            if rest < length.max(1) && self.shares.len() <= MAX_WINDOW_SHARES {
                break;
            }
            self.pop();
        }
    }

    fn add(&mut self, share: Share) {
        self.sum += u128::from(share.difficulty);
        *self.by_miner.entry(share.miner.to_string()).or_default() += u128::from(share.difficulty);
        self.shares.push_back(share);
    }

    fn pop(&mut self) {
        let Some(share) = self.shares.pop_front() else {
            return;
        };
        self.sum -= u128::from(share.difficulty);
        if let Some(weight) = self.by_miner.get_mut(&*share.miner) {
            *weight -= u128::from(share.difficulty);
            if *weight == 0 {
                self.by_miner.remove(&*share.miner);
            }
        }
    }
}

/// A block the pool found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PoolBlock {
    height: u64,
    hash: String,
    time: u64,
    /// The coinbase's whole reward: subsidy and transaction fees.
    reward: u64,
    /// The pool's fee in it.
    fee: u64,
    /// What it pays each miner.
    payments: Vec<(String, u64)>,
    /// What it credits: its reward less the fee, over the window it was
    /// found with. Kept while the block remains in [`Book::blocks`] so a
    /// deep reorganization still reverses or reapplies it. Legacy ledgers
    /// cleared this field when settling.
    credits: Vec<(String, u64)>,
    /// Whether its credits and payments are in the account (it is canonical).
    applied: bool,
    /// Past `settle_depth` under the tip: eligible for eviction once the
    /// book reaches [`MAX_BLOCKS`], though still reviewed while retained.
    settled: bool,
}

impl PoolBlock {
    fn status(&self, tip: u64, maturity: u64) -> &'static str {
        if !self.applied {
            "orphaned"
        } else if tip >= self.height + maturity {
            "mature"
        } else {
            "pending"
        }
    }

    fn confirmations(&self, tip: u64) -> u64 {
        if self.applied {
            (tip + 1).saturating_sub(self.height)
        } else {
            0
        }
    }

    fn paid(&self) -> u64 {
        self.payments.iter().map(|(_, amount)| *amount).sum()
    }
}

/// The account: what is stored, plus when the window was last written.
#[derive(Debug)]
pub(crate) struct Book {
    window: Window,
    credits: BTreeMap<String, i64>,
    paid: BTreeMap<String, u64>,
    blocks: VecDeque<PoolBlock>,
    found: u64,
    /// Every address with an accepted share (its full form is stored apart),
    /// but those forgotten to make room. A ledger written before 26/12/2026
    /// also lists those that only logged in.
    known: BTreeSet<String>,
    /// The work of the accepted shares since the pool's last block.
    round_work: u128,
    /// Whether `round_work` reaches back to that block: not after an upgrade
    /// from a release that did not count it, if the window does not reach
    /// back either, until the next block.
    round_known: bool,
    /// The effort of each block found since rounds are counted, by hash:
    /// its round's work over the network's difficulty of its job.
    efforts: HashMap<String, f64>,
    window_dirty: bool,
    window_saved: Instant,
    /// `known` changed since the ledger was last written: the next tick
    /// past [`SAVE_EVERY`] writes it.
    ledger_dirty: bool,
    ledger_saved: Instant,
    /// When the book last forgot addresses to make room.
    room_made: Option<Instant>,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            window: Window::default(),
            credits: BTreeMap::new(),
            paid: BTreeMap::new(),
            blocks: VecDeque::new(),
            found: 0,
            known: BTreeSet::new(),
            round_work: 0,
            round_known: true,
            efforts: HashMap::new(),
            window_dirty: false,
            window_saved: Instant::now(),
            ledger_dirty: false,
            ledger_saved: Instant::now(),
            room_made: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct WindowFile {
    format: u32,
    miners: Vec<String>,
    /// (miner, difficulty, time).
    shares: Vec<(u32, u64, u64)>,
}

#[derive(Serialize, Deserialize)]
struct LedgerFile {
    format: u32,
    credits: Vec<(String, i64)>,
    paid: Vec<(String, u64)>,
    blocks: Vec<PoolBlock>,
    found: u64,
    known: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct RoundFile {
    format: u32,
    work: u128,
    known: bool,
}

#[derive(Serialize, Deserialize)]
struct EffortsFile {
    format: u32,
    /// (block hash, effort).
    efforts: Vec<(String, f64)>,
}

fn add_signed(map: &mut BTreeMap<String, i64>, key: &str, delta: i64) {
    let entry = map.entry(key.to_string()).or_default();
    *entry = entry.saturating_add(delta);
    if *entry == 0 {
        map.remove(key);
    }
}

fn signed(amount: u64) -> i64 {
    i64::try_from(amount).unwrap_or(i64::MAX)
}

impl Book {
    /// A block's credits and payments into the account (`forward`) or out.
    fn settle(&mut self, index: usize, forward: bool) {
        let block = self.blocks[index].clone();
        let sign = if forward { 1 } else { -1 };
        for (key, amount) in &block.credits {
            add_signed(&mut self.credits, key, sign * signed(*amount));
        }
        for (key, amount) in &block.payments {
            add_signed(&mut self.credits, key, -sign * signed(*amount));
            let paid = self.paid.entry(key.clone()).or_default();
            *paid = if forward {
                paid.saturating_add(*amount)
            } else {
                paid.saturating_sub(*amount)
            };
            if *paid == 0 {
                self.paid.remove(key);
            }
        }
    }

    /// A block found with `plan`, credited over the window as it is now (the
    /// share that found it included). Not in the account until reviewed.
    /// Returns whether it is new.
    fn record(&mut self, plan: &Plan, height: u64, hash: &str, time: u64) -> bool {
        if self.blocks.iter().any(|block| block.hash == hash) {
            return false;
        }
        let window: Vec<(String, u128)> = ranked(&self.window.by_miner)
            .into_iter()
            .map(|(key, weight)| (key.clone(), weight))
            .collect();
        // A block is found by a share, so its window is never empty; if it
        // were, it credits what it pays.
        let credits = if window.is_empty() {
            plan.payments.clone()
        } else {
            split(plan.distributed(), &window)
        };
        self.blocks.push_back(PoolBlock {
            height,
            hash: hash.to_string(),
            time,
            reward: plan.reward,
            fee: plan.fee,
            payments: plan.payments.clone(),
            credits,
            applied: false,
            settled: false,
        });
        self.found += 1;
        while self.blocks.len() > MAX_BLOCKS {
            // Only a settled block leaves: one still reviewed stays.
            match self.blocks.iter().position(|block| block.settled) {
                Some(index) => {
                    self.blocks.remove(index);
                }
                None => break,
            }
        }
        true
    }

    /// The pool found a new block on a job whose network difficulty was
    /// `network`: the round's effort is the block's, and a new round starts.
    fn end_round(&mut self, hash: &str, network: u128) {
        if self.round_known && network > 0 {
            self.efforts
                .insert(hash.to_string(), self.round_work as f64 / network as f64);
        }
        self.round_work = 0;
        self.round_known = true;
        // Only the blocks still listed keep their effort.
        let listed: HashSet<&str> = self.blocks.iter().map(|block| block.hash.as_str()).collect();
        self.efforts.retain(|hash, _| listed.contains(hash.as_str()));
    }

    /// Without a stored round (the first run of a release that counts it):
    /// a new pool starts its round now; one that already found blocks counts
    /// the window's shares after its last block, known if the window reaches
    /// back to that block.
    fn guess_round(&mut self, fresh: bool) {
        if fresh {
            self.round_work = 0;
            self.round_known = true;
            return;
        }
        let since = self.blocks.iter().map(|block| block.time).max();
        self.round_work = self
            .window
            .shares
            .iter()
            .filter(|share| since.is_none_or(|since| share.time > since))
            .map(|share| u128::from(share.difficulty))
            .sum();
        self.round_known = match (since, self.window.shares.front()) {
            (Some(since), Some(first)) => first.time <= since,
            _ => false,
        };
    }

    fn round_file(&self) -> RoundFile {
        RoundFile {
            format: FORMAT,
            work: self.round_work,
            known: self.round_known,
        }
    }

    fn efforts_file(&self) -> EffortsFile {
        let mut efforts: Vec<(String, f64)> =
            self.efforts.iter().map(|(hash, effort)| (hash.clone(), *effort)).collect();
        efforts.sort_by(|a, b| a.0.cmp(&b.0));
        EffortsFile {
            format: FORMAT,
            efforts,
        }
    }

    /// Follows the canonical chain (`canonical` gives the hash at a height):
    /// a block that joined it goes into the account, one that left it goes
    /// out. Blocks `settle_depth` under the tip are marked settled (eviction
    /// eligible) while keeping their credits for review as long as they stay
    /// in [`Self::blocks`]. Legacy settled blocks with cleared credits are
    /// skipped so upgraded ledgers cannot corrupt balances.
    fn review(&mut self, canonical: &dyn Fn(u64) -> Option<String>, tip: u64, settle_depth: u64) -> bool {
        let mut changed = false;
        for index in 0..self.blocks.len() {
            if self.blocks[index].settled && self.blocks[index].credits.is_empty() {
                continue;
            }
            let block = &self.blocks[index];
            let on_chain = canonical(block.height).as_deref() == Some(block.hash.as_str());
            if on_chain != block.applied {
                self.settle(index, on_chain);
                self.blocks[index].applied = on_chain;
                changed = true;
            }
            let block = &mut self.blocks[index];
            if !block.settled && tip >= block.height + settle_depth {
                block.settled = true;
                changed = true;
            }
        }
        changed
    }

    /// Forgets the addresses that left nothing in the account: no share in
    /// the window, no credit, nothing paid and in no block kept. `keep`: those
    /// the pool still needs (logged in now). Returns the forgotten ones.
    fn forget_idle(&mut self, keep: &dyn Fn(&str) -> bool) -> Vec<String> {
        let in_blocks: HashSet<&str> = self
            .blocks
            .iter()
            .flat_map(|block| block.payments.iter().chain(&block.credits))
            .map(|(key, _)| key.as_str())
            .collect();
        let idle: Vec<String> = self
            .known
            .iter()
            .filter(|key| {
                !self.window.by_miner.contains_key(*key)
                    && !self.credits.contains_key(*key)
                    && !self.paid.contains_key(*key)
                    && !in_blocks.contains(key.as_str())
                    && !keep(key)
            })
            .cloned()
            .collect();
        for key in &idle {
            self.known.remove(key);
        }
        idle
    }

    fn ledger_written(&mut self) {
        self.ledger_dirty = false;
        self.ledger_saved = Instant::now();
    }

    fn window_file(&self) -> WindowFile {
        let mut index: HashMap<&str, u32> = HashMap::new();
        let mut miners = Vec::new();
        let shares = self
            .window
            .shares
            .iter()
            .map(|share| {
                let next = miners.len() as u32;
                let id = *index.entry(&*share.miner).or_insert_with(|| {
                    miners.push(share.miner.to_string());
                    next
                });
                (id, share.difficulty, share.time)
            })
            .collect();
        WindowFile {
            format: FORMAT,
            miners,
            shares,
        }
    }

    fn ledger_file(&self) -> LedgerFile {
        LedgerFile {
            format: FORMAT,
            credits: self.credits.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            paid: self.paid.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            blocks: self.blocks.iter().cloned().collect(),
            found: self.found,
            known: self.known.iter().cloned().collect(),
        }
    }

    /// What an earlier run left. The second value: whether there was no
    /// stored round, which the caller writes at once.
    fn load(storage: &RocksDbStorage) -> Result<(Self, bool), String> {
        let mut book = Self::default();
        let ledger = storage.get_raw(LEDGER_KEY).map_err(|e| e.to_string())?;
        let window = storage.get_raw(WINDOW_KEY).map_err(|e| e.to_string())?;
        let fresh = ledger.is_none() && window.is_none();
        if let Some(bytes) = ledger {
            let file: LedgerFile =
                postcard::from_bytes(&bytes).map_err(|e| format!("the pool's ledger cannot be read: {e}"))?;
            if file.format != FORMAT {
                return Err(format!("the pool's ledger has format {}, this node reads {FORMAT}", file.format));
            }
            book.credits = file.credits.into_iter().collect();
            book.paid = file.paid.into_iter().collect();
            book.blocks = file.blocks.into_iter().collect();
            book.found = file.found;
            book.known = file.known.into_iter().collect();
        }
        if let Some(bytes) = window {
            let file: WindowFile =
                postcard::from_bytes(&bytes).map_err(|e| format!("the pool's window cannot be read: {e}"))?;
            if file.format != FORMAT {
                return Err(format!("the pool's window has format {}, this node reads {FORMAT}", file.format));
            }
            let miners: Vec<Arc<str>> = file.miners.iter().map(|miner| Arc::from(miner.as_str())).collect();
            for (id, difficulty, time) in file.shares {
                let miner = miners
                    .get(id as usize)
                    .ok_or("the pool's window names a miner it does not list")?;
                book.window.add(Share {
                    miner: Arc::clone(miner),
                    difficulty,
                    time,
                });
            }
        }
        // A miner's first share writes its full address before the share
        // enters the window, and the ledger that lists it follows within
        // SAVE_EVERY: after a crash in between, the window still names it.
        let unlisted: Vec<String> = book
            .window
            .by_miner
            .keys()
            .filter(|key| !book.known.contains(*key))
            .cloned()
            .collect();
        for key in unlisted {
            let stored = storage
                .get_raw(&format!("{ADDRESS_PREFIX}{key}"))
                .map_err(|e| e.to_string())?;
            if stored.is_some() {
                book.known.insert(key);
            }
        }
        // The round and the efforts are measures, not the account: one that
        // cannot be read is started again instead of stopping the pool.
        let round = storage
            .get_raw(ROUND_KEY)
            .map_err(|e| e.to_string())?
            .and_then(|bytes| match postcard::from_bytes::<RoundFile>(&bytes) {
                Ok(file) if file.format == FORMAT => Some(file),
                _ => {
                    tracing::warn!(target: "zoka.pool", "the pool's round cannot be read: it starts again");
                    None
                }
            });
        let missing_round = round.is_none();
        match round {
            Some(file) => {
                book.round_work = file.work;
                book.round_known = file.known;
            }
            None => book.guess_round(fresh),
        }
        if let Some(bytes) = storage.get_raw(EFFORTS_KEY).map_err(|e| e.to_string())? {
            match postcard::from_bytes::<EffortsFile>(&bytes) {
                Ok(file) if file.format == FORMAT => book.efforts = file.efforts.into_iter().collect(),
                _ => tracing::warn!(target: "zoka.pool", "the pool's block efforts cannot be read"),
            }
        }
        Ok((book, missing_round))
    }
}

/// Shares a minute, for an hour: what a hashrate is measured on.
#[derive(Default, Debug)]
struct Rate {
    minutes: VecDeque<(u64, u128)>,
    first: u64,
    last: u64,
}

impl Rate {
    fn add(&mut self, now: u64, difficulty: u64) {
        let minute = now / 60;
        match self.minutes.back_mut() {
            Some((at, sum)) if *at == minute => *sum += u128::from(difficulty),
            _ => self.minutes.push_back((minute, u128::from(difficulty))),
        }
        self.prune(now);
        if self.first == 0 {
            self.first = now;
        }
        self.last = now;
    }

    /// Forgets the minutes older than an hour (an idle worker keeps none).
    fn prune(&mut self, now: u64) {
        let minute = now / 60;
        while self.minutes.front().is_some_and(|(at, _)| at + 60 <= minute) {
            self.minutes.pop_front();
        }
        if self.minutes.is_empty() {
            self.minutes.shrink_to_fit();
        }
    }

    /// Hashes a second over the last `secs` (or since the first share, if
    /// that is shorter, but at least a minute).
    fn hashrate(&self, now: u64, secs: u64) -> f64 {
        let since = now.saturating_sub(secs);
        let work: u128 = self
            .minutes
            .iter()
            .filter(|(minute, _)| (minute + 1) * 60 > since)
            .map(|(_, sum)| *sum)
            .sum();
        let span = secs.min(now.saturating_sub(self.first).max(60));
        work as f64 / span as f64
    }
}

/// One worker of a miner, in memory: its shares a minute (for its
/// hashrates) and the shares it sent since the node started.
#[derive(Default, Debug)]
struct Worker {
    rate: Rate,
    accepted: u64,
    rejected: u64,
    /// Shares of a job a new block had replaced: not the miner's fault.
    stale: u64,
}

/// What the pool keeps in memory only.
#[derive(Default)]
struct Live {
    /// Connections open now, by address and worker.
    connections: HashMap<String, BTreeMap<String, usize>>,
    /// The workers by address and name, and the pool's shares a minute.
    workers: HashMap<String, BTreeMap<String, Worker>>,
    /// Lines in `workers`: counted up as they are made, again at a sweep.
    tracked: usize,
    pool: Rate,
    /// Each miner's hashrate at every [`MINER_STEP_SECS`]: (time, hashes a
    /// second), oldest first.
    histories: HashMap<String, VecDeque<(u32, f32)>>,
    /// When the idle workers were last swept.
    swept: u64,
    /// The plans of the latest templates, by their merkle root.
    plans: VecDeque<(String, Plan)>,
    /// Full addresses already read.
    addresses: HashMap<String, Address>,
}

impl Live {
    /// The line of `key`'s `worker` (past [`MAX_WORKERS`] for one address,
    /// its `other` line), made if there is room for it.
    fn worker(&mut self, key: &str, worker: &str, now: u64) -> Option<&mut Worker> {
        let lines = self.workers.get(key);
        let name = if lines.is_some_and(|lines| lines.len() >= MAX_WORKERS && !lines.contains_key(worker)) {
            "other"
        } else {
            worker
        };
        if !self.workers.get(key).is_some_and(|lines| lines.contains_key(name)) {
            if self.tracked >= MAX_TRACKED_WORKERS && now >= self.swept + FULL_SWEEP_EVERY {
                // Full: make room by forgetting those idle for an hour.
                self.sweep(now, HOUR_SECS);
            }
            if self.tracked >= MAX_TRACKED_WORKERS {
                return None;
            }
            self.tracked += 1;
        }
        Some(
            self.workers
                .entry(key.to_string())
                .or_default()
                .entry(name.to_string())
                .or_default(),
        )
    }

    /// Forgets the workers without a share for `keep` seconds that are not
    /// connected (one that never had a share accepted, as soon as it is not
    /// connected), the charts of miners with no worker left, and the minutes
    /// older than an hour of the rest.
    fn sweep(&mut self, now: u64, keep: u64) {
        let Live { connections, workers, histories, .. } = self;
        workers.retain(|key, lines| {
            let open = connections.get(key);
            lines.retain(|name, line| {
                line.rate.prune(now);
                let connected = open.is_some_and(|open| open.contains_key(name));
                connected || (line.rate.last > 0 && line.rate.last + keep > now)
            });
            !lines.is_empty()
        });
        histories.retain(|key, _| workers.contains_key(key));
        self.tracked = self.workers.values().map(BTreeMap::len).sum();
        self.swept = now;
    }

    /// A point of every miner's chart at `slot`, measured at `now`: the
    /// work of its workers over the last [`MINER_STEP_SECS`].
    fn sample_miners(&mut self, slot: u64, now: u64) {
        self.sweep(now, DAY_SECS);
        let time = u32::try_from(slot).unwrap_or(u32::MAX);
        let Live { workers, histories, .. } = self;
        for (key, lines) in workers.iter() {
            let hashrate: f64 = lines
                .values()
                .map(|line| line.rate.hashrate(now, MINER_STEP_SECS))
                .sum();
            if histories.len() >= MAX_MINER_HISTORIES && !histories.contains_key(key) {
                continue;
            }
            let points = histories.entry(key.clone()).or_default();
            points.push_back((time, hashrate as f32));
            while points.len() > MINER_SAMPLES
                || points.front().is_some_and(|(at, _)| u64::from(*at) + DAY_SECS <= slot)
            {
                points.pop_front();
            }
        }
    }

    /// Miners (addresses) and workers (connections) connected now.
    fn connected(&self) -> (u32, u32) {
        let workers: usize = self.connections.values().flat_map(|workers| workers.values()).sum();
        (self.connections.len() as u32, workers as u32)
    }
}

/// A point of the pool's chart: the pool's hashrate over the step before
/// `time`, the network's for the next block, and who was connected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Sample {
    time: u64,
    pool_hashrate: f64,
    network_hashrate: f64,
    network_difficulty: u128,
    miners: u32,
    workers: u32,
}

/// The pool's chart: a [`Sample`] every [`HISTORY_STEP_SECS`] for a day, and
/// the average of every hour for a week (the samples in `(T − 1 h, T]` at
/// the hour `T`).
#[derive(Default, Debug)]
struct History {
    recent: VecDeque<Sample>,
    hourly: VecDeque<Sample>,
}

#[derive(Serialize, Deserialize)]
struct HistoryFile {
    format: u32,
    recent: Vec<Sample>,
    hourly: Vec<Sample>,
}

/// The end of the hour a sample at `time` belongs to.
fn hour_of(time: u64) -> u64 {
    time.div_ceil(HOUR_SECS) * HOUR_SECS
}

/// The average of `samples`, at `time` (counts rounded to the nearest).
fn average(time: u64, samples: &[&Sample]) -> Sample {
    let n = samples.len().max(1);
    let mean = |values: Vec<f64>| values.iter().sum::<f64>() / n as f64;
    let whole = |values: Vec<u32>| {
        let sum: u64 = values.iter().map(|value| u64::from(*value)).sum();
        ((sum + n as u64 / 2) / n as u64) as u32
    };
    Sample {
        time,
        pool_hashrate: mean(samples.iter().map(|s| s.pool_hashrate).collect()),
        network_hashrate: mean(samples.iter().map(|s| s.network_hashrate).collect()),
        network_difficulty: samples.iter().map(|s| s.network_difficulty).sum::<u128>() / n as u128,
        miners: whole(samples.iter().map(|s| s.miners).collect()),
        workers: whole(samples.iter().map(|s| s.workers).collect()),
    }
}

impl History {
    /// A new sample (later than the last one): the hours it completes are
    /// averaged, and what is older than a day (a week, the hours) goes.
    fn push(&mut self, sample: Sample) {
        let now = sample.time;
        self.recent.push_back(sample);
        // The hours that ended at the latest at `now` and are not averaged
        // yet, those a restart left behind included.
        let done = self.hourly.back().map_or(0, |hour| hour.time);
        let complete = now - now % HOUR_SECS;
        let mut group: Vec<&Sample> = Vec::new();
        let mut hours: Vec<Sample> = Vec::new();
        for sample in &self.recent {
            let hour = hour_of(sample.time);
            if hour <= done || hour > complete {
                continue;
            }
            if group.last().is_some_and(|last| hour_of(last.time) != hour) {
                hours.push(average(hour_of(group[0].time), &group));
                group.clear();
            }
            group.push(sample);
        }
        if let Some(first) = group.first() {
            hours.push(average(hour_of(first.time), &group));
        }
        self.hourly.extend(hours);
        while self.recent.len() > HISTORY_SAMPLES
            || self.recent.front().is_some_and(|s| s.time + DAY_SECS <= now)
        {
            self.recent.pop_front();
        }
        while self.hourly.len() > HOURLY_SAMPLES
            || self.hourly.front().is_some_and(|s| s.time + WEEK_SECS <= now)
        {
            self.hourly.pop_front();
        }
    }

    fn file(&self) -> HistoryFile {
        HistoryFile {
            format: FORMAT,
            recent: self.recent.iter().cloned().collect(),
            hourly: self.hourly.iter().cloned().collect(),
        }
    }

    /// The chart a restart left, or an empty one: it is not the account.
    fn load(storage: &RocksDbStorage) -> Self {
        let Ok(Some(bytes)) = storage.get_raw(HISTORY_KEY) else {
            return Self::default();
        };
        match postcard::from_bytes::<HistoryFile>(&bytes) {
            Ok(file) if file.format == FORMAT => Self {
                recent: file.recent.into(),
                hourly: file.hourly.into(),
            },
            _ => {
                tracing::warn!(target: "zoka.pool", "the pool's chart cannot be read: it starts again");
                Self::default()
            }
        }
    }

    /// The pool's average hashrate over the day before `now`, from the
    /// samples there are (None without any).
    fn day_hashrate(&self, now: u64) -> Option<f64> {
        let day: Vec<f64> = self
            .recent
            .iter()
            .filter(|s| s.time + DAY_SECS > now)
            .map(|s| s.pool_hashrate)
            .collect();
        (!day.is_empty()).then(|| day.iter().sum::<f64>() / day.len() as f64)
    }
}

/// The range of `/pool/history`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryRange {
    /// A point every [`HISTORY_STEP_SECS`] for 24 hours.
    Day,
    /// The average of every hour for 7 days.
    Week,
}

impl HistoryRange {
    /// `?range=`: `24h` (also without it) or `7d`.
    pub fn parse(text: Option<&str>) -> Result<Self, String> {
        match text {
            None | Some("24h") => Ok(Self::Day),
            Some("7d") => Ok(Self::Week),
            Some(_) => Err("range is 24h or 7d".into()),
        }
    }
}

/// How long the pool's sampler waits from `now_millis` (the clock, in
/// milliseconds) for the next multiple of [`HISTORY_STEP_SECS`]: half a
/// second past it, so that a timer that wakes a little early still lands on
/// it.
pub fn until_next_sample(now_millis: u128) -> Duration {
    let step = u128::from(HISTORY_STEP_SECS) * 1_000;
    Duration::from_millis((step - now_millis % step + 500) as u64)
}

/// A hashrate of a miner's chart as the API shows it: two decimals.
fn hashes(value: f32) -> f64 {
    (f64::from(value) * 100.0).round() / 100.0
}

/// The pool of a node: its account, what it knows of its miners now, and the
/// API's answers.
pub struct Pool {
    pub config: PoolConfig,
    profile: Profile,
    storage: Arc<RocksDbStorage>,
    book: Mutex<Book>,
    live: Mutex<Live>,
    history: Mutex<History>,
    /// When this run started: the workers' share counters count from it.
    started: u64,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Pool {
    /// The pool of `storage`'s chain, with what an earlier run left.
    pub fn open(storage: Arc<RocksDbStorage>, profile: Profile, config: PoolConfig) -> Result<Arc<Self>, String> {
        config.check()?;
        let (book, missing_round) = Book::load(&storage)?;
        let history = History::load(&storage);
        let pool = Arc::new(Self {
            config,
            profile,
            storage,
            book: Mutex::new(book),
            live: Mutex::new(Live::default()),
            history: Mutex::new(history),
            started: now_secs(),
        });
        // The round worked out from the window is written at once: the next
        // start reads it instead of guessing again.
        if missing_round {
            let book = pool.book()?;
            let bytes = postcard::to_allocvec(&book.round_file()).map_err(|e| e.to_string())?;
            pool.storage.put_raw(ROUND_KEY, bytes).map_err(|e| e.to_string())?;
        }
        Ok(pool)
    }

    fn book(&self) -> Result<std::sync::MutexGuard<'_, Book>, String> {
        self.book.lock().map_err(|_| "the pool's account is poisoned".to_string())
    }

    fn live(&self) -> Result<std::sync::MutexGuard<'_, Live>, String> {
        self.live.lock().map_err(|_| "the pool's state is poisoned".to_string())
    }

    fn history(&self) -> Result<std::sync::MutexGuard<'_, History>, String> {
        self.history.lock().map_err(|_| "the pool's chart is poisoned".to_string())
    }

    fn save_ledger(&self, book: &mut Book) -> Result<(), String> {
        let bytes = postcard::to_allocvec(&book.ledger_file()).map_err(|e| e.to_string())?;
        self.storage
            .write_durable_raw_batch(&[(LEDGER_KEY, bytes.as_slice())], &[])
            .map_err(|e| e.to_string())?;
        book.ledger_written();
        Ok(())
    }

    /// The ledger when only `known` changed (a tick): without waiting for
    /// the disk. A crash may lose it whole, never half, and what it adds is
    /// found again in the window ([`Book::load`]); the credits and payments
    /// are always written durably when they change.
    fn save_known(&self, book: &mut Book) -> Result<(), String> {
        let bytes = postcard::to_allocvec(&book.ledger_file()).map_err(|e| e.to_string())?;
        self.storage
            .write_raw_batch(&[(LEDGER_KEY, bytes.as_slice())], &[])
            .map_err(|e| e.to_string())?;
        book.ledger_written();
        Ok(())
    }

    /// The window and the round, together.
    fn save_window(&self, book: &mut Book) -> Result<(), String> {
        let window = postcard::to_allocvec(&book.window_file()).map_err(|e| e.to_string())?;
        let round = postcard::to_allocvec(&book.round_file()).map_err(|e| e.to_string())?;
        self.storage
            .write_raw_batch(&[(WINDOW_KEY, window.as_slice()), (ROUND_KEY, round.as_slice())], &[])
            .map_err(|e| e.to_string())?;
        book.window_dirty = false;
        book.window_saved = Instant::now();
        Ok(())
    }

    /// The ledger and the blocks' efforts, together (when a block is found).
    fn save_ledger_and_efforts(&self, book: &mut Book) -> Result<(), String> {
        let ledger = postcard::to_allocvec(&book.ledger_file()).map_err(|e| e.to_string())?;
        let efforts = postcard::to_allocvec(&book.efforts_file()).map_err(|e| e.to_string())?;
        self.storage
            .write_durable_raw_batch(&[(LEDGER_KEY, ledger.as_slice()), (EFFORTS_KEY, efforts.as_slice())], &[])
            .map_err(|e| e.to_string())?;
        book.ledger_written();
        Ok(())
    }

    /// Writes the window and the ledger now (at shutdown, or in tests).
    pub fn save(&self) -> Result<(), String> {
        let mut book = self.book()?;
        self.save_window(&mut book)?;
        self.save_ledger(&mut book)
    }

    /// The account key of an address: its short form.
    pub fn key_of(&self, text: &str) -> Result<String, String> {
        let network = self.profile.network;
        let text = text.trim();
        if let Ok(full) = Address::decode(text, network) {
            return full.short().map_err(|e| e.to_string());
        }
        ShortAddress::decode(text, network)
            .map(|short| short.encode())
            .map_err(|_| format!("not a {} address", self.profile.name))
    }

    /// A miner's address logs in: its key, the short form. It is kept in
    /// memory while it is connected, and joins the ledger with its first
    /// accepted share ([`Self::share_at`]).
    ///
    /// Bug bounty 26/12/2026: before, every login with a new address wrote
    /// it at once and then the whole ledger, durably, under the lock every
    /// share takes, and no address was ever forgotten: logins alone, without
    /// a single share, stalled the pool and could fill [`MAX_MINERS`] for good.
    ///
    /// Locks: the book, then the state in memory (never the other way): here,
    /// in [`Self::share_at`] and in [`Self::make_room`], so that no address is
    /// forgotten between its login, or its share, and what follows.
    pub fn register(&self, address: &Address) -> Result<String, String> {
        let key = address.short().map_err(|e| e.to_string())?;
        let mut book = self.book()?;
        if !book.known.contains(&key) && !self.make_room(&mut book)? {
            return Err("this pool is full: it knows too many addresses".into());
        }
        self.live()?.addresses.insert(key.clone(), address.clone());
        Ok(key)
    }

    /// With [`MAX_MINERS`] addresses known, forgets those that left nothing
    /// in the account and are not logged in now (at most every
    /// [`SWEEP_EVERY`]), with their stored full form. Returns whether there
    /// is room for one more.
    fn make_room(&self, book: &mut Book) -> Result<bool, String> {
        if book.known.len() < MAX_MINERS {
            return Ok(true);
        }
        if book
            .room_made
            .is_some_and(|at| at.elapsed() < Duration::from_secs(SWEEP_EVERY))
        {
            return Ok(false);
        }
        book.room_made = Some(Instant::now());
        let forgotten = {
            let live = self.live()?;
            book.forget_idle(&|key| live.addresses.contains_key(key))
        };
        if !forgotten.is_empty() {
            let keys: Vec<String> = forgotten.iter().map(|key| format!("{ADDRESS_PREFIX}{key}")).collect();
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            self.storage.write_raw_batch(&[], &keys).map_err(|e| e.to_string())?;
            book.ledger_dirty = true;
            tracing::info!(
                target: "zoka.pool",
                "the pool forgot {} addresses that left nothing in its account",
                forgotten.len()
            );
        }
        Ok(book.known.len() < MAX_MINERS)
    }

    /// The first accepted share of `key`: its address joins the ledger. Its
    /// full form is written first, so a window written with this share
    /// always finds it; the ledger follows at a tick ([`SAVE_EVERY`]).
    fn enroll(&self, book: &mut Book, key: &str) {
        let Some(address) = self.live().ok().and_then(|live| live.addresses.get(key).cloned()) else {
            return;
        };
        let written = address.encode().map_err(|e| e.to_string()).and_then(|full| {
            self.storage
                .put_raw(&format!("{ADDRESS_PREFIX}{key}"), full.into_bytes())
                .map_err(|e| e.to_string())
        });
        match written {
            Ok(()) => {
                book.known.insert(key.to_string());
                book.ledger_dirty = true;
            }
            Err(error) => tracing::warn!(target: "zoka.pool", "a miner's address was not written: {error}"),
        }
    }

    /// The full address of an account.
    pub fn address(&self, key: &str) -> Result<Address, String> {
        if let Some(address) = self.live()?.addresses.get(key) {
            return Ok(address.clone());
        }
        let bytes = self
            .storage
            .get_raw(&format!("{ADDRESS_PREFIX}{key}"))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("the pool does not know the address {key}"))?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let address = Address::decode(&text, self.profile.network).map_err(|e| e.to_string())?;
        self.live()?.addresses.insert(key.to_string(), address.clone());
        Ok(address)
    }

    /// A connection of `key`'s `worker` opened or closed.
    pub fn connection(&self, key: &str, worker: &str, open: bool) {
        let Ok(mut live) = self.live() else { return };
        let workers = live.connections.entry(key.to_string()).or_default();
        if open {
            let worker = if workers.len() >= MAX_WORKERS && !workers.contains_key(worker) {
                "other".to_string()
            } else {
                worker.to_string()
            };
            *workers.entry(worker).or_default() += 1;
        } else {
            let worker = if workers.contains_key(worker) { worker } else { "other" };
            if let Some(count) = workers.get_mut(worker) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    workers.remove(worker);
                }
            }
            if workers.is_empty() {
                live.connections.remove(key);
                // Its full form waits in memory only while it is logged in (a
                // known address is read again from the database if needed),
                // or while a template not yet found pays it: the block's
                // ledger has to list it ([`Self::found`]).
                let planned = live.plans.iter().any(|(_, plan)| plan.payments.iter().any(|(payee, _)| payee == key));
                if !planned {
                    live.addresses.remove(key);
                }
            }
        }
    }

    /// An accepted share of `difficulty` by `key`'s `worker`, with the
    /// network at `network` (the window's length is a multiple of it).
    pub fn share(&self, key: &str, worker: &str, difficulty: u64, network: u128) {
        self.share_at(key, worker, difficulty, network, now_secs());
    }

    pub(crate) fn share_at(&self, key: &str, worker: &str, difficulty: u64, network: u128, now: u64) {
        if let Ok(mut book) = self.book() {
            if !book.known.contains(key) {
                self.enroll(&mut book, key);
            }
            let length = network.saturating_mul(u128::from(self.config.window));
            book.window.push(key, difficulty, now, length);
            book.window_dirty = true;
            book.round_work = book.round_work.saturating_add(u128::from(difficulty));
        }
        if let Ok(mut live) = self.live() {
            live.pool.add(now, difficulty);
            if let Some(line) = live.worker(key, worker, now) {
                line.rate.add(now, difficulty);
                line.accepted += 1;
            }
        }
    }

    /// A share of `key`'s `worker` the Stratum refused: `stale` if its job
    /// was replaced by a new block (not the miner's fault), else invalid.
    pub fn rejected(&self, key: &str, worker: &str, stale: bool) {
        self.rejected_at(key, worker, stale, now_secs());
    }

    pub(crate) fn rejected_at(&self, key: &str, worker: &str, stale: bool, now: u64) {
        if let Ok(mut live) = self.live() {
            if let Some(line) = live.worker(key, worker, now) {
                if stale {
                    line.stale += 1;
                } else {
                    line.rejected += 1;
                }
            }
        }
    }

    /// The plan of a template paying `reward`, on a block that may have
    /// `outputs_allowed` outputs. `fee_enabled`: the fee has an address.
    pub fn plan(&self, reward: u64, outputs_allowed: usize, fee_enabled: bool) -> Result<Plan, String> {
        let connected: Vec<String> = self.live()?.connections.keys().cloned().collect();
        let book = self.book()?;
        plan(&PlanInput {
            reward,
            fee_basis_points: self.config.fee_basis_points,
            fee_enabled,
            outputs: self.config.max_outputs.min(outputs_allowed),
            min_payout: self.config.min_payout,
            credits: &book.credits,
            window: &book.window.by_miner,
            connected: &connected,
        })
    }

    /// The plan of the template with `merkle_root`, for when it is found.
    pub fn remember(&self, merkle_root: &str, plan: Plan) {
        if let Ok(mut live) = self.live() {
            live.plans.push_back((merkle_root.to_string(), plan));
            while live.plans.len() > MAX_PLANS {
                live.plans.pop_front();
            }
        }
    }

    /// Whether the latest template paid the connected miners for want of
    /// shares ([`Plan::bootstrap`]) and the window has a share now: the
    /// Stratum builds the next one at once, paying who works (#22).
    pub fn bootstrap_outdated(&self) -> bool {
        let bootstrap = self
            .live()
            .is_ok_and(|live| live.plans.back().is_some_and(|(_, plan)| plan.bootstrap));
        bootstrap && self.book().is_ok_and(|book| book.window.sum > 0)
    }

    /// A block found through the Stratum (and imported), on a job whose
    /// network difficulty was `network`. Returns whether it was one of the
    /// pool's templates.
    pub fn found(&self, merkle_root: &str, height: u64, hash: &str, time: u64, network: u128) -> bool {
        let plan = self.live().ok().and_then(|live| {
            live.plans
                .iter()
                .rev()
                .find(|(root, _)| root == merkle_root)
                .map(|(_, plan)| plan.clone())
        });
        let Some(plan) = plan else {
            return false;
        };
        let Ok(mut book) = self.book() else {
            return false;
        };
        if book.record(&plan, height, hash, time) {
            book.end_round(hash, network);
        }
        // Whoever a block pays is in the ledger: a miner paid before its
        // first share (the first template of a new pool) too.
        for (key, _) in &plan.payments {
            if !book.known.contains(key) {
                self.enroll(&mut book, key);
            }
        }
        if let Err(error) = self
            .save_window(&mut book)
            .and_then(|_| self.save_ledger_and_efforts(&mut book))
        {
            tracing::warn!(target: "zoka.pool", "the pool's account was not written: {error}");
        }
        true
    }

    /// Follows the canonical chain at `tip` (see [`Book::review`]).
    pub fn review(&self, canonical: &dyn Fn(u64) -> Option<String>, tip: u64) {
        let depth = u64::from(maturity(self.profile.network)).max(16);
        let Ok(mut book) = self.book() else { return };
        if book.review(canonical, tip, depth) {
            if let Err(error) = self.save_ledger(&mut book) {
                tracing::warn!(target: "zoka.pool", "the pool's account was not written: {error}");
            }
        }
    }

    /// About once a second: writes the window, and the ledger with the new
    /// addresses, if they are due; once a minute forgets the workers gone for
    /// a day (see [`Live::sweep`]).
    pub fn tick(&self) {
        if let Ok(mut book) = self.book() {
            if book.window_dirty && book.window_saved.elapsed() >= SAVE_EVERY {
                if let Err(error) = self.save_window(&mut book) {
                    tracing::warn!(target: "zoka.pool", "the pool's window was not written: {error}");
                }
            }
            if book.ledger_dirty && book.ledger_saved.elapsed() >= SAVE_EVERY {
                if let Err(error) = self.save_known(&mut book) {
                    tracing::warn!(target: "zoka.pool", "the pool's ledger was not written: {error}");
                }
            }
        }
        if let Ok(mut live) = self.live() {
            let now = now_secs();
            if now >= live.swept + SWEEP_EVERY {
                live.sweep(now, DAY_SECS);
            }
        }
    }

    /// A point of the pool's chart now, with the network's difficulty and
    /// hashrate for the next block (the timer of `serve --pool` calls it at
    /// every multiple of [`HISTORY_STEP_SECS`]). Returns whether it was
    /// taken: one per step.
    pub fn sample(&self, network_difficulty: u128, network_hashrate: f64) -> Result<bool, String> {
        self.sample_at(now_secs(), network_difficulty, network_hashrate)
    }

    /// [`Self::sample`] at `now`: the point is for the step `now` is in, and
    /// at every multiple of [`MINER_STEP_SECS`] each miner's chart gets one
    /// too. The chart is written to the database every time (some 20 KB).
    pub(crate) fn sample_at(&self, now: u64, network_difficulty: u128, network_hashrate: f64) -> Result<bool, String> {
        let slot = now - now % HISTORY_STEP_SECS;
        if self.history()?.recent.back().is_some_and(|last| last.time >= slot) {
            return Ok(false);
        }
        let sample = {
            let mut live = self.live()?;
            if slot % MINER_STEP_SECS == 0 {
                live.sample_miners(slot, now);
            }
            let (miners, workers) = live.connected();
            Sample {
                time: slot,
                pool_hashrate: live.pool.hashrate(now, HISTORY_STEP_SECS),
                network_hashrate,
                network_difficulty,
                miners,
                workers,
            }
        };
        let mut history = self.history()?;
        history.push(sample);
        let bytes = postcard::to_allocvec(&history.file()).map_err(|e| e.to_string())?;
        self.storage.put_raw(HISTORY_KEY, bytes).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// `GET /pool/history?range=24h|7d`: the pool's chart, oldest first.
    pub fn history_json(&self, range: HistoryRange) -> Result<Value, String> {
        self.history_at(range, now_secs())
    }

    pub(crate) fn history_at(&self, range: HistoryRange, now: u64) -> Result<Value, String> {
        let history = self.history()?;
        let (name, step, samples, keep) = match range {
            HistoryRange::Day => ("24h", HISTORY_STEP_SECS, &history.recent, DAY_SECS),
            HistoryRange::Week => ("7d", HOUR_SECS, &history.hourly, WEEK_SECS),
        };
        let points: Vec<Value> = samples
            .iter()
            .filter(|sample| sample.time + keep > now)
            .map(|sample| {
                json!({
                    "time": sample.time,
                    "pool_hashrate": sample.pool_hashrate,
                    "network_hashrate": sample.network_hashrate,
                    "network_difficulty": sample.network_difficulty.to_string(),
                    "miners": sample.miners,
                    "workers": sample.workers,
                })
            })
            .collect();
        Ok(json!({ "range": name, "step_secs": step as u32, "points": points }))
    }

    fn maturity(&self) -> u64 {
        u64::from(maturity(self.profile.network))
    }

    /// `GET /pool/stats`.
    pub fn stats(&self, height: u64, network_difficulty: u128, network_hashrate: f64) -> Result<Value, String> {
        self.stats_at(height, network_difficulty, network_hashrate, now_secs())
    }

    pub(crate) fn stats_at(
        &self,
        height: u64,
        network_difficulty: u128,
        network_hashrate: f64,
        now: u64,
    ) -> Result<Value, String> {
        let day_hashrate = self.history()?.day_hashrate(now);
        let (miners, workers, pool_hashrate, pool_hashrate_24h) = {
            let live = self.live()?;
            let (miners, workers) = live.connected();
            (
                miners,
                workers,
                live.pool.hashrate(now, HASHRATE_SECS),
                // Before the first sample, what the last hour shows (the
                // rate keeps an hour; less if the node started later).
                day_hashrate.unwrap_or_else(|| live.pool.hashrate(now, HOUR_SECS)),
            )
        };
        let book = self.book()?;
        let last = book
            .blocks
            .iter()
            .filter(|block| block.applied)
            .max_by_key(|block| block.height)
            .map(|block| json!({"height": block.height, "hash": block.hash, "time": block.time}));
        let blocks_24h = book
            .blocks
            .iter()
            .filter(|block| block.applied && block.time + DAY_SECS > now)
            .count();
        let round_effort = if network_difficulty > 0 {
            book.round_work as f64 / network_difficulty as f64
        } else {
            0.0
        };
        Ok(json!({
            "network": self.profile.name,
            "coin": self.profile.ticker(),
            "atoms_per_coin": ATOMS,
            "height": height,
            "network_difficulty": network_difficulty.to_string(),
            "network_hashrate": network_hashrate,
            "pool_hashrate": pool_hashrate,
            // Two estimates divided (the pool's from its shares, the network's
            // from the difficulty): a lucky hour could put it past 1.
            "pool_share_of_network": if network_hashrate > 0.0 { (pool_hashrate / network_hashrate).min(1.0) } else { 0.0 },
            "miners": miners,
            "workers": workers,
            "fee_percent": self.config.fee_percent(),
            "min_payout_atoms": self.config.min_payout,
            "max_outputs": self.config.max_outputs as u32,
            "window_difficulty": book.window.sum.to_string(),
            "blocks_found": book.found,
            "last_block": last,
            "stratum": self.config.stratum,
            "updated": now,
            "round_effort": round_effort,
            "blocks_24h": blocks_24h as u32,
            "pool_hashrate_24h": pool_hashrate_24h,
            "history_step_secs": HISTORY_STEP_SECS as u32,
        }))
    }

    /// `GET /pool/blocks`: newest first, below `before` if given.
    pub fn blocks(&self, tip: u64, limit: usize, before: Option<u64>) -> Result<Value, String> {
        let maturity = self.maturity();
        let book = self.book()?;
        let mut blocks: Vec<&PoolBlock> = book
            .blocks
            .iter()
            .filter(|block| before.is_none_or(|before| block.height < before))
            .collect();
        blocks.sort_by(|a, b| b.height.cmp(&a.height).then_with(|| b.time.cmp(&a.time)));
        let list: Vec<Value> = blocks
            .into_iter()
            .take(limit.clamp(1, MAX_BLOCKS_PAGE))
            .map(|block| {
                json!({
                    "height": block.height, "hash": block.hash, "time": block.time,
                    "reward_atoms": block.reward, "fee_atoms": block.fee,
                    "payments": block.payments.len() as u32, "paid_atoms": block.paid(),
                    "confirmations": block.confirmations(tip),
                    "status": block.status(tip, maturity),
                    // Null for the blocks found before rounds were counted.
                    "effort": book.efforts.get(&block.hash).copied(),
                })
            })
            .collect();
        Ok(json!({ "blocks": list }))
    }

    /// `GET /pool/miner/<address>`. None: the pool does not know it.
    pub fn miner(&self, key: &str, tip: u64) -> Result<Option<Value>, String> {
        self.miner_at(key, tip, now_secs())
    }

    pub(crate) fn miner_at(&self, key: &str, tip: u64, now: u64) -> Result<Option<Value>, String> {
        let maturity = self.maturity();
        let (workers, hashrate, hashrate_1h, history, connected) = {
            let live = self.live()?;
            let lines = live.workers.get(key);
            let open = live.connections.get(key);
            let mut names: BTreeSet<&String> = BTreeSet::new();
            names.extend(lines.into_iter().flat_map(|lines| lines.keys()));
            names.extend(open.into_iter().flat_map(|open| open.keys()));
            let workers: Vec<Value> = names
                .into_iter()
                .map(|name| {
                    let line = lines.and_then(|lines| lines.get(name));
                    let last_share = line.map_or(0, |line| line.rate.last);
                    json!({
                        "name": name,
                        "hashrate": line.map_or(0.0, |line| line.rate.hashrate(now, HASHRATE_SECS)),
                        "last_share": last_share,
                        "accepted": line.map_or(0, |line| line.accepted),
                        "rejected": line.map_or(0, |line| line.rejected),
                        "stale": line.map_or(0, |line| line.stale),
                        "online": last_share > 0 && last_share + ONLINE_SECS > now,
                    })
                })
                .collect();
            let all = lines.into_iter().flat_map(|lines| lines.values());
            let hashrate: f64 = all.clone().map(|line| line.rate.hashrate(now, HASHRATE_SECS)).sum();
            let hashrate_1h: f64 = all.map(|line| line.rate.hashrate(now, HOUR_SECS)).sum();
            let history: Vec<Value> = live
                .histories
                .get(key)
                .into_iter()
                .flatten()
                .filter(|(time, _)| u64::from(*time) + DAY_SECS > now)
                .map(|(time, hashrate)| json!({"time": u64::from(*time), "hashrate": hashes(*hashrate)}))
                .collect();
            (workers, hashrate, hashrate_1h, history, open.is_some())
        };
        let book = self.book()?;
        // A miner logged in now has its page before its first share.
        if !book.known.contains(key) && !connected {
            return Ok(None);
        }
        let in_window = book.window.by_miner.get(key).copied().unwrap_or(0);
        let mut payments: Vec<(&PoolBlock, u64)> = book
            .blocks
            .iter()
            .filter_map(|block| {
                let atoms: u64 = block
                    .payments
                    .iter()
                    .filter(|(paid, _)| paid == key)
                    .map(|(_, atoms)| *atoms)
                    .sum();
                (atoms > 0).then_some((block, atoms))
            })
            .collect();
        // Over every block the pool keeps, not only the payments listed.
        let (mut maturing, mut mature) = (0u64, 0u64);
        for (block, atoms) in &payments {
            match block.status(tip, maturity) {
                "pending" => maturing = maturing.saturating_add(*atoms),
                "mature" => mature = mature.saturating_add(*atoms),
                _ => {}
            }
        }
        payments.sort_by(|a, b| b.0.height.cmp(&a.0.height));
        let payments: Vec<Value> = payments
            .into_iter()
            .take(MAX_MINER_PAYMENTS)
            .map(|(block, atoms)| {
                json!({"height": block.height, "hash": block.hash, "atoms": atoms,
                    "status": block.status(tip, maturity)})
            })
            .collect();
        Ok(Some(json!({
            "address": key,
            "hashrate": hashrate,
            "hashrate_1h": hashrate_1h,
            "workers": workers,
            "window_difficulty": in_window.to_string(),
            "window_fraction": if book.window.sum > 0 { in_window as f64 / book.window.sum as f64 } else { 0.0 },
            "credit_atoms": book.credits.get(key).copied().unwrap_or(0),
            "paid_atoms": book.paid.get(key).copied().unwrap_or(0),
            "payments": payments,
            "shares_since": self.started,
            "history": history,
            "maturing_atoms": maturing,
            "mature_atoms": mature,
        })))
    }

    /// The credits of every account (tests: they add up to zero).
    #[cfg(test)]
    pub(crate) fn credits(&self) -> BTreeMap<String, i64> {
        self.book().unwrap().credits.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn keys(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("m{i:02}")).collect()
    }

    fn input<'a>(
        reward: u64,
        credits: &'a BTreeMap<String, i64>,
        window: &'a BTreeMap<String, u128>,
        connected: &'a [String],
    ) -> PlanInput<'a> {
        PlanInput {
            reward,
            fee_basis_points: 0,
            fee_enabled: false,
            outputs: 16,
            min_payout: ATOMS,
            credits,
            window,
            connected,
        }
    }

    fn total(plan: &Plan) -> u64 {
        plan.fee + plan.payments.iter().map(|(_, a)| *a).sum::<u64>()
    }

    #[test]
    fn fees_and_payouts_parse_as_decimals() {
        assert_eq!(parse_fee("0"), Ok(0));
        assert_eq!(parse_fee("1"), Ok(100));
        assert_eq!(parse_fee("0.5"), Ok(50));
        assert_eq!(parse_fee("10"), Ok(1_000));
        for bad in ["10.01", "100", "-1", "1.234", "", "1,5", "abc", "."] {
            assert!(parse_fee(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_coins("1"), Ok(ATOMS));
        assert_eq!(parse_coins("0.000001"), Ok(1));
        assert_eq!(parse_coins("2.5"), Ok(2_500_000));
        for bad in ["0", "0.0000001", "1001", "-1", ""] {
            assert!(parse_coins(bad).is_err(), "{bad}");
        }
        let config = |fee: u32, to: Option<&str>, outputs: usize| PoolConfig {
            fee_basis_points: fee,
            fee_to: to.map(str::to_string),
            max_outputs: outputs,
            ..PoolConfig::default()
        };
        assert!(config(0, None, 16).check().is_ok());
        assert!(config(100, Some("x"), 16).check().is_ok());
        assert!(config(100, None, 16).check().is_err());
        assert!(config(0, Some("x"), 16).check().is_err());
        assert!(config(100, Some("x"), 1).check().is_err());
        assert!(config(0, None, 65).check().is_err());
        assert!(config(0, None, 0).check().is_err());
    }

    fn signed_coins(list: &[(&str, i64)]) -> BTreeMap<String, i64> {
        list.iter().map(|(key, coins)| (key.to_string(), coins * ATOMS as i64)).collect()
    }

    fn weights(list: &[(&str, u128)]) -> BTreeMap<String, u128> {
        list.iter().map(|(key, weight)| (key.to_string(), *weight)).collect()
    }

    fn paid(plan: &Plan) -> Vec<(&str, u64)> {
        plan.payments.iter().map(|(key, amount)| (key.as_str(), *amount)).collect()
    }

    /// What `plan` leaves in the account once its block is found with
    /// `window`: the credits of [`Book::settle`].
    fn after(plan: &Plan, credits: &BTreeMap<String, i64>, window: &BTreeMap<String, u128>) -> BTreeMap<String, i64> {
        let mut credits = credits.clone();
        let window: Vec<(String, u128)> = ranked(window).into_iter().map(|(k, w)| (k.clone(), w)).collect();
        for (key, amount) in split(plan.distributed(), &window) {
            add_signed(&mut credits, &key, signed(amount));
        }
        for (key, amount) in &plan.payments {
            add_signed(&mut credits, key, -signed(*amount));
        }
        credits
    }

    /// With more miners owed than outputs, those owed the most, the fee one
    /// of the outputs, and what is left in equal parts between them; whoever
    /// did not fit goes before them in the next block.
    #[test]
    fn a_plan_pays_who_is_owed_the_most_up_to_its_outputs() {
        let none = BTreeMap::new();
        // m00 to m10 with weights 1 to 11 (66 in all): 6 coins each unit.
        let window: BTreeMap<String, u128> = keys(11).into_iter().enumerate().map(|(i, k)| (k, i as u128 + 1)).collect();
        let mut first = input(400 * ATOMS, &none, &window, &[]);
        first.fee_basis_points = 100;
        first.fee_enabled = true;
        first.outputs = 7;
        let plan = plan_with(&first);
        assert_eq!(plan.fee, 4 * ATOMS);
        // Owed 66 to 36; the 90 coins of m00 to m04 are 15 more for each.
        let coins = |amount: u64| amount * ATOMS;
        assert_eq!(
            paid(&plan),
            vec![("m10", coins(81)), ("m09", coins(75)), ("m08", coins(69)), ("m07", coins(63)), ("m06", coins(57)), ("m05", coins(51))],
        );
        let credits = after(&plan, &none, &window);
        assert_eq!(
            credits,
            signed_coins(&[
                ("m00", 6), ("m01", 12), ("m02", 18), ("m03", 24), ("m04", 30),
                ("m05", -15), ("m06", -15), ("m07", -15), ("m08", -15), ("m09", -15), ("m10", -15),
            ]),
        );
        let mut second = input(400 * ATOMS, &credits, &window, &[]);
        second.fee_basis_points = 100;
        second.fee_enabled = true;
        second.outputs = 7;
        // Owed now: m04 60, m10 51, m03 48, m09 45, m08 39, m02 36; the other
        // 117 coins are 19.5 more for each.
        let half = ATOMS / 2;
        assert_eq!(
            paid(&plan_with(&second)),
            vec![
                ("m04", coins(79) + half), ("m10", coins(70) + half), ("m03", coins(67) + half),
                ("m09", coins(64) + half), ("m08", coins(58) + half), ("m02", coins(55) + half),
            ],
        );
        // With an output for each, everyone is paid what it is owed and the
        // account is settled.
        second.outputs = 12;
        assert!(after(&plan_with(&second), &credits, &window).is_empty());
        // Without a fee address there is no fee output.
        let mut no_address = input(12 * ATOMS, &none, &window, &[]);
        no_address.fee_basis_points = 100;
        assert_eq!(plan_with(&no_address).fee, 0);
        // A block with one output (before the coinbase upgrade) pays no fee.
        let mut single = input(12 * ATOMS, &none, &window, &[]);
        single.fee_basis_points = 100;
        single.fee_enabled = true;
        single.outputs = 1;
        let plan = plan_with(&single);
        assert_eq!((plan.fee, paid(&plan)), (0, vec![("m10", 12 * ATOMS)]));
    }

    /// Somebody left with an advance: what the others are owed is more than
    /// the reward, and each gets the same fraction of it.
    #[test]
    fn a_reward_that_does_not_cover_what_is_owed_is_shared_in_proportion() {
        let credits = signed_coins(&[("gone", -9), ("a", 6), ("b", 3)]);
        let window = weights(&[("a", 1), ("b", 1)]);
        let plan = plan_fn(12 * ATOMS, &credits, &window);
        // Owed 12 and 9 of 21: 4/7 and 3/7 of the reward.
        assert_eq!(paid(&plan), vec![("a", 6_857_143), ("b", 5_142_857)]);
        let left = after(&plan, &credits, &window);
        assert_eq!((left["a"], left["b"], left["gone"]), (5_142_857, 3_857_143, -9_000_000));
    }

    fn plan_with(input: &PlanInput) -> Plan {
        let plan = super::plan(input).unwrap();
        assert_eq!(total(&plan), input.reward);
        assert!(plan.payments.iter().all(|(_, amount)| *amount > 0));
        assert!(plan.payments.len() + usize::from(plan.fee > 0) <= input.outputs);
        plan
    }

    fn plan_fn(reward: u64, credits: &BTreeMap<String, i64>, window: &BTreeMap<String, u128>) -> Plan {
        plan_with(&input(reward, credits, window, &[]))
    }

    /// A miner that left is paid first and in full. Owed less than the
    /// minimum, it waits for a block with room, and it never takes the output
    /// that a working miner needs.
    #[test]
    fn who_left_is_paid_first_unless_it_is_too_little() {
        let mut credits = signed_coins(&[("left", 5)]);
        credits.insert("dust".into(), 50_000);
        credits.insert("big".into(), -5_050_000);
        let window = weights(&[("big", 1)]);
        let with = |credits: &BTreeMap<String, i64>, outputs: usize, min_payout: u64| {
            let mut input = input(12 * ATOMS, credits, &window, &[]);
            (input.outputs, input.min_payout) = (outputs, min_payout);
            plan_with(&input)
        };
        let plan = with(&credits, 3, ATOMS / 10);
        assert_eq!(paid(&plan), vec![("left", 5 * ATOMS), ("big", 6_950_000), ("dust", 50_000)]);
        assert!(after(&plan, &credits, &window).is_empty());
        // No room for the small one: it waits, and big is advanced its part.
        let plan = with(&credits, 2, ATOMS / 10);
        assert_eq!(paid(&plan), vec![("left", 5 * ATOMS), ("big", 7 * ATOMS)]);
        assert_eq!(after(&plan, &credits, &window)["dust"], 50_000);
        // Under a lower minimum it goes before big, which keeps its output.
        assert_eq!(paid(&with(&credits, 3, 50_000)), vec![("left", 5 * ATOMS), ("dust", 50_000), ("big", 6_950_000)]);
        assert_eq!(paid(&with(&credits, 2, 50_000)), vec![("left", 5 * ATOMS), ("big", 7 * ATOMS)]);
        // One output: only for who left if it takes the whole reward.
        assert_eq!(paid(&with(&credits, 1, ATOMS)), vec![("big", 12 * ATOMS)]);
        let more = signed_coins(&[("left", 20), ("big", -20)]);
        assert_eq!(paid(&with(&more, 1, ATOMS)), vec![("left", 12 * ATOMS)]);
        // The only working miner owes more than its part: it still takes what
        // the small ones that left do not.
        let mut debtor: BTreeMap<String, i64> = keys(30).into_iter().map(|key| (key, 500_000)).collect();
        debtor.insert("big".into(), -15_000_000);
        let plan = with(&debtor, 16, ATOMS);
        assert_eq!(plan.payments.len(), 16);
        assert_eq!(plan.payments[15], ("big".to_string(), 4_500_000));
    }

    /// Without credits, the reward goes to the window by weight; with nobody
    /// in the window, to who has a credit, and without one to the connected
    /// miners; with nobody at all, an error.
    #[test]
    fn a_plan_without_credits_pays_the_window_and_without_a_window_who_is_there() {
        let none = BTreeMap::new();
        let window = weights(&[("a", 3), ("b", 1)]);
        let plan = plan_fn(12 * ATOMS, &none, &window);
        assert_eq!(paid(&plan), vec![("a", 9 * ATOMS), ("b", 3 * ATOMS)]);
        // What the account had is settled with the block's own work.
        let credits = signed_coins(&[("a", -4), ("b", 4)]);
        let plan = plan_fn(12 * ATOMS, &credits, &window);
        assert_eq!(paid(&plan), vec![("b", 7 * ATOMS), ("a", 5 * ATOMS)]);
        assert!(after(&plan, &credits, &window).is_empty());
        let empty: BTreeMap<String, u128> = BTreeMap::new();
        // Nobody in the window: the credits, and the rest in proportion.
        assert_eq!(paid(&plan_fn(12 * ATOMS, &signed_coins(&[("a", -3), ("b", 2), ("c", 1)]), &empty)), vec![("b", 8 * ATOMS), ("c", 4 * ATOMS)]);
        // Nobody with a credit either: the connected miners, equally.
        let connected = vec!["y".to_string(), "x".to_string(), "x".to_string()];
        let plan = plan_with(&input(12 * ATOMS, &none, &empty, &connected));
        assert_eq!(paid(&plan), vec![("x", 6 * ATOMS), ("y", 6 * ATOMS)]);
        assert!(plan.bootstrap);
        assert!(super::plan(&input(12 * ATOMS, &none, &empty, &[])).is_err());
        // Rounding goes to the heaviest, and nothing is lost.
        let thirds: BTreeMap<String, u128> = keys(3).into_iter().map(|k| (k, 1u128)).collect();
        let plan = plan_fn(10, &none, &thirds);
        assert_eq!(plan.payments.iter().map(|(_, a)| *a).collect::<Vec<_>>(), vec![4, 3, 3]);
    }

    /// Bug bounty 154 (26/12/2026): a miner with half of the work next to 100
    /// small ones. Before, it was paid 1.75 times its due in its first 17
    /// blocks (77 coins too many) and could leave with it. Now an advance is
    /// a fraction of a block, and the small ones are never owed much.
    #[test]
    fn a_big_miner_is_not_paid_the_part_of_the_small_ones() {
        let reward = 12 * ATOMS;
        let mut window: BTreeMap<String, u128> = (0..100).map(|i| (format!("s{i:02}"), 1u128)).collect();
        window.insert("big".into(), 100);
        let mut credits = BTreeMap::new();
        let mut big = 0i64;
        for block in 1..=200i64 {
            let plan = plan_with(&PlanInput {
                min_payout: DEFAULT_MIN_PAYOUT,
                ..input(reward, &credits, &window, &[])
            });
            assert_eq!(plan.payments.len(), 16, "no output is wasted");
            big += plan.payments.iter().find(|(key, _)| key == "big").map_or(0, |(_, amount)| signed(*amount));
            credits = after(&plan, &credits, &window);
            assert_eq!(credits.values().sum::<i64>(), 0);
            let ahead = big - block * signed(reward) / 2;
            assert!(ahead.unsigned_abs() < ATOMS, "block {block}: big is {ahead} atoms ahead");
            assert!(credits.values().all(|credit| credit.unsigned_abs() < ATOMS), "block {block}: {credits:?}");
        }
        // The big one leaves and so do half of the others: whoever is owed
        // the minimum is paid at once, and who stays carries on.
        window.retain(|key, _| key.as_str() >= "s50");
        for _ in 0..20 {
            let plan = plan_with(&PlanInput {
                min_payout: DEFAULT_MIN_PAYOUT,
                ..input(reward, &credits, &window, &[])
            });
            credits = after(&plan, &credits, &window);
        }
        for (key, credit) in &credits {
            assert!(window.contains_key(key) || *credit < signed(DEFAULT_MIN_PAYOUT), "{key} left and is owed {credit}");
        }
    }

    /// With an output for each miner one block settles the account, whatever
    /// it had (here, what the plan before 154 left).
    #[test]
    fn a_block_with_an_output_for_each_settles_the_account() {
        let window: BTreeMap<String, u128> = keys(16).into_iter().enumerate().map(|(i, k)| (k, 1 + (i as u128 * 7) % 5)).collect();
        let credits: BTreeMap<String, i64> = keys(16)
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, (i as i64 - 7) * 10_000 - if i == 0 { 80_000 } else { 0 }))
            .collect();
        assert_eq!(credits.values().sum::<i64>(), 0);
        let plan = plan_fn(12 * ATOMS, &credits, &window);
        assert!(after(&plan, &credits, &window).is_empty());
    }

    #[test]
    fn the_window_keeps_the_latest_work() {
        let mut window = Window::default();
        for (i, miner) in ["a", "b", "a", "c"].into_iter().enumerate() {
            window.push(miner, 10, i as u64, 20);
        }
        // Length 20: the last two shares (a, c).
        assert_eq!(window.sum, 20);
        assert_eq!(window.by_miner, [("a".to_string(), 10u128), ("c".to_string(), 10u128)].into_iter().collect());
        // A share heavier than the whole length leaves alone.
        window.push("d", 50, 9, 20);
        assert_eq!((window.shares.len(), window.sum), (1, 50));
    }

    fn found_plan(book: &mut Book, plan: &Plan, height: u64, hash: &str) {
        book.record(plan, height, hash, 1_000 + height);
    }

    /// A block credits its window and debits what it pays only while it is
    /// canonical; an orphan does neither, and a block that comes back does
    /// both again. The credits always add up to zero.
    #[test]
    fn an_orphaned_block_neither_credits_nor_debits() {
        let mut book = Book::default();
        book.window.push("a", 1, 1, 10);
        book.window.push("b", 1, 2, 10);
        // Block 10 pays a alone (an advance); its window is a and b.
        let plan = Plan { reward: 12 * ATOMS, fee: 0, payments: vec![("a".into(), 12 * ATOMS)], bootstrap: false };
        found_plan(&mut book, &plan, 10, "h10");
        assert!(book.credits.is_empty(), "nothing before it is reviewed");
        let chain: std::cell::RefCell<BTreeMap<u64, String>> = std::cell::RefCell::new([(10, "h10".to_string())].into_iter().collect());
        let canonical = |height: u64| chain.borrow().get(&height).cloned();
        assert!(book.review(&canonical, 10, 16));
        assert_eq!(book.credits, [("a".to_string(), -6 * ATOMS as i64), ("b".to_string(), 6 * ATOMS as i64)].into_iter().collect());
        assert_eq!(book.paid.get("a"), Some(&(12 * ATOMS)));
        assert_eq!(book.blocks[0].status(10, 2), "pending");
        assert_eq!(book.blocks[0].status(12, 2), "mature");
        // Nothing changes at the next review.
        assert!(!book.review(&canonical, 11, 16));
        // A reorganization takes it off the chain.
        chain.borrow_mut().insert(10, "other".into());
        assert!(book.review(&canonical, 11, 16));
        assert!(book.credits.is_empty() && book.paid.is_empty());
        assert_eq!((book.blocks[0].status(11, 2), book.blocks[0].confirmations(11)), ("orphaned", 0));
        // And another one brings it back.
        chain.borrow_mut().insert(10, "h10".into());
        assert!(book.review(&canonical, 12, 16));
        assert_eq!(book.credits.values().sum::<i64>(), 0);
        assert_eq!(book.credits.get("b"), Some(&(6 * ATOMS as i64)));
        assert_eq!(book.blocks[0].confirmations(12), 3);
        // Deep enough, it is marked settled (eviction-eligible) while keeping its
        // credits so a deep reorganization still reverses and reapplies them.
        assert!(book.review(&canonical, 26, 16));
        assert!(book.blocks[0].settled && !book.blocks[0].credits.is_empty());
        chain.borrow_mut().insert(10, "late".into());
        assert!(book.review(&canonical, 27, 16));
        assert!(book.credits.is_empty() && book.paid.is_empty());
        chain.borrow_mut().insert(10, "h10".into());
        assert!(book.review(&canonical, 28, 16));
        assert_eq!(book.credits.get("b"), Some(&(6 * ATOMS as i64)));
        // Legacy settled blocks whose credits were cleared stay skipped safely.
        book.blocks[0].credits.clear();
        chain.borrow_mut().insert(10, "late-legacy".into());
        assert!(!book.review(&canonical, 29, 16));
        assert_eq!(book.credits.get("b"), Some(&(6 * ATOMS as i64)));
        // The same block found twice is one block.
        found_plan(&mut book, &plan, 10, "h10");
        assert_eq!((book.blocks.len(), book.found), (1, 1));
    }

    /// Ledger, window and addresses survive a restart.
    #[test]
    fn the_account_survives_a_restart() {
        use crate::quantic::stark::protocol::wallet::Account;
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(RocksDbStorage::new(dir.path().join("db")).unwrap());
        let profile = Profile::REGTEST;
        let config = PoolConfig { stratum: "127.0.0.1:3333".into(), ..PoolConfig::default() };
        let alice = Account::from_seed(&[71; 32], 3, 0).unwrap().address();
        let bob = Account::from_seed(&[72; 32], 3, 0).unwrap().address();
        let (a, b) = {
            let pool = Pool::open(Arc::clone(&storage), profile, config.clone()).unwrap();
            let a = pool.register(&alice).unwrap();
            let b = pool.register(&bob).unwrap();
            pool.connection(&a, "rig", true);
            pool.share(&a, "rig", 100, 1_000);
            pool.share(&b, "default", 300, 1_000);
            let plan = pool.plan(12 * ATOMS, 64, false).unwrap();
            assert_eq!(plan.payments, vec![(b.clone(), 9 * ATOMS), (a.clone(), 3 * ATOMS)]);
            pool.remember("root", plan);
            assert!(pool.found("root", 7, "h7", 77, 1_000));
            assert!(!pool.found("unknown", 8, "h8", 78, 1_000));
            pool.review(&|height| (height == 7).then(|| "h7".to_string()), 7);
            // A share after the last write is kept by the next tick or save.
            pool.share(&a, "rig", 100, 1_000);
            pool.save().unwrap();
            (a, b)
        };
        let pool = Pool::open(Arc::clone(&storage), profile, config).unwrap();
        assert_eq!(pool.address(&a).unwrap(), alice);
        assert_eq!(pool.key_of(&bob.encode().unwrap()).unwrap(), b);
        assert_eq!(pool.key_of(&b).unwrap(), b);
        assert!(pool.key_of("zq1nope").is_err());
        // Found with a window of 1 : 3, paid 3 : 9 (the same).
        assert!(pool.credits().is_empty());
        let miner = pool.miner(&a, 7).unwrap().unwrap();
        assert_eq!(miner["paid_atoms"], 3 * ATOMS);
        assert_eq!(miner["window_difficulty"], "200");
        assert_eq!(miner["payments"][0]["status"], "pending");
        let blocks = pool.blocks(9, 50, None).unwrap();
        assert_eq!(blocks["blocks"][0]["status"], "mature");
        assert_eq!(blocks["blocks"][0]["payments"], 2);
        let book = pool.book().unwrap();
        assert_eq!((book.found, book.window.sum, book.window.shares.len()), (1, 500, 3));
        assert!(book.blocks[0].applied);
    }

    /// A time on the hour, for the tests of the charts.
    const T: u64 = 1_800_000_000;

    fn storage_in(dir: &tempfile::TempDir) -> Arc<RocksDbStorage> {
        Arc::new(RocksDbStorage::new(dir.path().join("db")).unwrap())
    }

    fn open(storage: &Arc<RocksDbStorage>) -> Arc<Pool> {
        Pool::open(Arc::clone(storage), Profile::REGTEST, PoolConfig::default()).unwrap()
    }

    fn address(seed: u8) -> Address {
        crate::quantic::stark::protocol::wallet::Account::from_seed(&[seed; 32], 3, 0)
            .unwrap()
            .address()
    }

    fn names(miner: &Value) -> Vec<&str> {
        miner["workers"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect()
    }

    /// Each worker counts its accepted, invalid and stale shares since the
    /// node started, is online with a share in the last ten minutes, and is
    /// listed for a day after its last share (one without a single accepted
    /// share, only while it is connected).
    #[test]
    fn workers_count_their_shares_and_show_when_they_are_online() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_in(&dir);
        let pool = open(&storage);
        let a = pool.register(&address(73)).unwrap();
        pool.connection(&a, "rig", true);
        pool.share_at(&a, "rig", 100, 1_000, T);
        pool.share_at(&a, "rig", 100, 1_000, T + 10);
        pool.rejected_at(&a, "rig", false, T + 11);
        pool.rejected_at(&a, "rig", true, T + 12);
        pool.rejected_at(&a, "rig", true, T + 13);
        pool.share_at(&a, "spare", 50, 1_000, T + 20);
        let miner = pool.miner_at(&a, 0, T + 30).unwrap().unwrap();
        assert_eq!(miner["shares_since"], pool.started);
        assert_eq!(names(&miner), vec!["rig", "spare"]);
        let rig = &miner["workers"][0];
        assert_eq!((&rig["accepted"], &rig["rejected"], &rig["stale"], &rig["online"]), (&json!(2), &json!(1), &json!(2), &json!(true)));
        assert_eq!(rig["last_share"], T + 10);
        let spare = &miner["workers"][1];
        assert_eq!((&spare["accepted"], &spare["rejected"], &spare["stale"], &spare["online"]), (&json!(1), &json!(0), &json!(0), &json!(true)));
        // Ten minutes after its last share a worker is offline, still listed.
        let later = pool.miner_at(&a, 0, T + 20 + ONLINE_SECS).unwrap().unwrap();
        assert_eq!((&later["workers"][0]["online"], &later["workers"][1]["online"]), (&json!(false), &json!(false)));
        let almost = pool.miner_at(&a, 0, T + 20 + ONLINE_SECS - 1).unwrap().unwrap();
        assert_eq!(almost["workers"][1]["online"], true);

        // A worker whose shares are all refused shows them while connected...
        pool.connection(&a, "broken", true);
        pool.rejected_at(&a, "broken", false, T + 40);
        let miner = pool.miner_at(&a, 0, T + 41).unwrap().unwrap();
        assert_eq!(names(&miner), vec!["broken", "rig", "spare"]);
        let broken = &miner["workers"][0];
        assert_eq!((&broken["accepted"], &broken["rejected"], &broken["online"], &broken["last_share"]), (&json!(0), &json!(1), &json!(false), &json!(0)));
        // ...and is forgotten once it is not; the others stay a day after
        // their last share, connected or not.
        pool.connection(&a, "broken", false);
        pool.connection(&a, "rig", false);
        pool.live().unwrap().sweep(T + 100, DAY_SECS);
        assert_eq!(names(&pool.miner_at(&a, 0, T + 100).unwrap().unwrap()), vec!["rig", "spare"]);
        pool.live().unwrap().sweep(T + 10 + DAY_SECS, DAY_SECS);
        assert_eq!(names(&pool.miner_at(&a, 0, T + 10 + DAY_SECS).unwrap().unwrap()), vec!["spare"]);
        pool.live().unwrap().sweep(T + 20 + DAY_SECS, DAY_SECS);
        let gone = pool.miner_at(&a, 0, T + 20 + DAY_SECS).unwrap().unwrap();
        assert!(gone["workers"].as_array().unwrap().is_empty());
        assert_eq!(pool.live().unwrap().tracked, 0);
        // The counters live in memory: a restart starts them again. (The
        // ledger that lists `a`, since its first share, is written at a tick
        // or at the stop, as the node does.)
        pool.share_at(&a, "rig", 100, 1_000, T + 30 + DAY_SECS);
        pool.save().unwrap();
        drop(pool);
        let pool = open(&storage);
        let miner = pool.miner_at(&a, 0, T + 31 + DAY_SECS).unwrap().unwrap();
        assert!(miner["workers"].as_array().unwrap().is_empty());
    }

    /// The worker lines have a ceiling: one more is not listed (its shares
    /// still count for the account) until those idle for an hour make room.
    #[test]
    fn worker_lines_are_capped_and_the_idle_ones_make_room() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_in(&dir);
        let pool = open(&storage);
        for i in 0..MAX_TRACKED_WORKERS {
            pool.share_at(&format!("k{:03}", i / MAX_WORKERS), &format!("w{}", i % MAX_WORKERS), 1, 1_000_000, T);
        }
        assert_eq!(pool.live().unwrap().tracked, MAX_TRACKED_WORKERS);
        pool.share_at("late", "rig", 1, 1_000_000, T + 1);
        assert!(!pool.live().unwrap().workers.contains_key("late"));
        assert_eq!(pool.book().unwrap().window.by_miner.get("late"), Some(&1));
        pool.share_at("late", "rig", 1, 1_000_000, T + HOUR_SECS + FULL_SWEEP_EVERY);
        let live = pool.live().unwrap();
        assert_eq!((live.workers["late"]["rig"].accepted, live.tracked), (1, 1));
    }

    fn paid_to(plan: &Plan, key: &str) -> u64 {
        plan.payments.iter().filter(|(k, _)| k == key).map(|(_, a)| *a).sum()
    }

    /// A miner's payments add up by status: pending ones are maturing,
    /// mature ones mature, orphans count for neither. The blocks of the
    /// last 24 hours are those on the chain.
    #[test]
    fn maturing_and_mature_payments_add_up_by_status() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_in(&dir);
        let pool = open(&storage);
        let a = pool.register(&address(74)).unwrap();
        let b = pool.register(&address(75)).unwrap();
        pool.share_at(&a, "rig", 300, 1_000, T);
        pool.share_at(&b, "rig", 100, 1_000, T);
        let mut plans = Vec::new();
        for height in 10..13u64 {
            let plan = pool.plan(12 * ATOMS, 64, false).unwrap();
            let root = format!("r{height}");
            pool.remember(&root, plan.clone());
            assert!(pool.found(&root, height, &format!("h{height}"), T, 1_000));
            plans.push(plan);
        }
        let maturity = pool.maturity();
        let tip = 10 + maturity;
        // 10 and 11 are on the chain, 12 lost to another block.
        pool.review(
            &|height| match height {
                10 | 11 => Some(format!("h{height}")),
                12 => Some("other".to_string()),
                _ => None,
            },
            tip,
        );
        let miner = pool.miner_at(&a, tip, T + 10).unwrap().unwrap();
        assert_eq!(miner["mature_atoms"], paid_to(&plans[0], &a));
        assert_eq!(miner["maturing_atoms"], paid_to(&plans[1], &a));
        assert!(paid_to(&plans[2], &a) > 0, "the orphan paid a too");
        assert_eq!(miner["paid_atoms"], paid_to(&plans[0], &a) + paid_to(&plans[1], &a));
        let statuses: Vec<&str> = miner["payments"].as_array().unwrap().iter().map(|p| p["status"].as_str().unwrap()).collect();
        assert_eq!(statuses, vec!["orphaned", "pending", "mature"]);
        assert_eq!(pool.stats_at(tip, 1_000, 8.0, T + 10).unwrap()["blocks_24h"], 2);
        assert_eq!(pool.stats_at(tip, 1_000, 8.0, T + DAY_SECS).unwrap()["blocks_24h"], 0);
    }

    fn effort_of(pool: &Pool, network: u128, now: u64) -> f64 {
        pool.stats_at(5, network, 1.0, now).unwrap()["round_effort"].as_f64().unwrap()
    }

    fn efforts(pool: &Pool) -> Vec<Value> {
        pool.blocks(100, 50, None).unwrap()["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|block| block["effort"].clone())
            .collect()
    }

    fn find(pool: &Pool, height: u64, now: u64) {
        let plan = pool.plan(12 * ATOMS, 64, false).unwrap();
        let root = format!("r{height}");
        pool.remember(&root, plan);
        assert!(pool.found(&root, height, &format!("h{height}"), now, 1_000));
    }

    /// The round's effort is the work since the pool's last block over the
    /// network's difficulty; each block keeps the effort of its round. Both
    /// survive a restart. After an upgrade from a release that did not count
    /// them, the older blocks have none and the round is the window's shares
    /// after the last block (unknown if the window does not reach back).
    #[test]
    fn the_effort_of_the_round_and_of_each_block() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_in(&dir);
        let pool = open(&storage);
        let a = pool.register(&address(76)).unwrap();
        assert_eq!(effort_of(&pool, 1_000, T), 0.0);
        pool.share_at(&a, "rig", 300, 1_000, T + 1);
        pool.share_at(&a, "rig", 200, 1_000, T + 2);
        assert_eq!(effort_of(&pool, 1_000, T + 2), 0.5);
        assert_eq!(effort_of(&pool, 2_000, T + 2), 0.25);
        assert_eq!(effort_of(&pool, 0, T + 2), 0.0);
        find(&pool, 10, T + 2);
        assert_eq!(effort_of(&pool, 1_000, T + 2), 0.0);
        pool.share_at(&a, "rig", 700, 1_000, T + 3);
        pool.share_at(&a, "rig", 800, 1_000, T + 4);
        // The same block twice ends no round.
        assert!(pool.found("r10", 10, "h10", T + 2, 1_000));
        assert_eq!(effort_of(&pool, 1_000, T + 4), 1.5);
        find(&pool, 11, T + 4);
        assert_eq!(efforts(&pool), vec![json!(1.5), json!(0.5)]);

        // A restart keeps the round and the efforts.
        pool.share_at(&a, "rig", 250, 1_000, T + 5);
        pool.save().unwrap();
        drop(pool);
        let pool = open(&storage);
        assert_eq!(effort_of(&pool, 1_000, T + 5), 0.25);
        assert_eq!(efforts(&pool), vec![json!(1.5), json!(0.5)]);

        // An upgrade: no stored round nor efforts. The window reaches back to
        // the last block (T + 4): the round is its shares after it, known.
        drop(pool);
        storage.delete_raw(ROUND_KEY).unwrap();
        storage.delete_raw(EFFORTS_KEY).unwrap();
        let pool = open(&storage);
        assert_eq!(efforts(&pool), vec![Value::Null, Value::Null]);
        assert_eq!(effort_of(&pool, 1_000, T + 5), 0.25);
        // The guess is written at once: the next start reads it.
        pool.share_at(&a, "rig", 250, 1_000, T + 6);
        drop(pool);
        let pool = open(&storage);
        assert_eq!(effort_of(&pool, 1_000, T + 6), 0.25);
        pool.share_at(&a, "rig", 250, 1_000, T + 6);
        find(&pool, 12, T + 6);
        assert_eq!(efforts(&pool), vec![json!(0.5), Value::Null, Value::Null]);

        // A share heavier than the window's length leaves alone: the window
        // no longer reaches back to the last block, so the round is unknown
        // (its work a lower bound) and the next block has no effort.
        pool.share_at(&a, "rig", 5_000, 1_000, T + 7);
        pool.save().unwrap();
        drop(pool);
        storage.delete_raw(ROUND_KEY).unwrap();
        let pool = open(&storage);
        assert_eq!(effort_of(&pool, 1_000, T + 7), 5.0);
        find(&pool, 13, T + 7);
        assert_eq!(efforts(&pool), vec![Value::Null, json!(0.5), Value::Null, Value::Null]);
        pool.share_at(&a, "rig", 100, 1_000, T + 8);
        find(&pool, 14, T + 8);
        assert_eq!(efforts(&pool)[0], json!(0.1));
    }

    /// The pool's chart: a point at every five minutes of the clock (one per
    /// step), the hours averaged when they end (also after a restart that
    /// missed the end of one), kept in the database.
    #[test]
    fn the_pool_chart_is_sampled_every_five_minutes_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_in(&dir);
        let pool = open(&storage);
        let a = pool.register(&address(77)).unwrap();
        pool.connection(&a, "rig", true);
        pool.share_at(&a, "rig", 3_000, 1_000, T + 100);
        assert!(pool.sample_at(T + 300, 1_000, 8.0).unwrap());
        assert!(!pool.sample_at(T + 301, 1_000, 8.0).unwrap());
        assert!(!pool.sample_at(T + 599, 1_000, 8.0).unwrap());
        let day = pool.history_at(HistoryRange::Day, T + 300).unwrap();
        assert_eq!((&day["range"], &day["step_secs"]), (&json!("24h"), &json!(300)));
        // The pool's work over the step: 3,000 since its first share, 200 s.
        assert_eq!(
            day["points"],
            json!([{"time": T + 300, "pool_hashrate": 15.0, "network_hashrate": 8.0,
                "network_difficulty": "1000", "miners": 1, "workers": 1}])
        );
        // The rest of the hour, the network alternating between two values.
        for k in 2..=12u64 {
            let (difficulty, hashrate) = if k % 2 == 1 { (1_000, 8.0) } else { (2_000, 16.0) };
            assert!(pool.sample_at(T + 300 * k, difficulty, hashrate).unwrap());
        }
        let day = pool.history_at(HistoryRange::Day, T + HOUR_SECS).unwrap();
        assert_eq!(day["points"].as_array().unwrap().len(), 12);
        let week = pool.history_at(HistoryRange::Week, T + HOUR_SECS).unwrap();
        assert_eq!((&week["range"], &week["step_secs"]), (&json!("7d"), &json!(3_600)));
        assert_eq!(
            week["points"],
            json!([{"time": T + HOUR_SECS, "pool_hashrate": 1.25, "network_hashrate": 12.0,
                "network_difficulty": "1500", "miners": 1, "workers": 1}])
        );
        assert_eq!(pool.stats_at(5, 1_000, 8.0, T + HOUR_SECS).unwrap()["pool_hashrate_24h"], 1.25);

        // A restart keeps the chart.
        drop(pool);
        let pool = open(&storage);
        assert_eq!(pool.history_at(HistoryRange::Day, T + HOUR_SECS).unwrap(), day);
        assert_eq!(pool.history_at(HistoryRange::Week, T + HOUR_SECS).unwrap(), week);
        // Eleven points of the second hour, then the node is down at its end:
        // the hour is averaged at the next point.
        for k in 13..=23u64 {
            assert!(pool.sample_at(T + 300 * k, 1_000, 8.0).unwrap());
        }
        assert_eq!(pool.history_at(HistoryRange::Week, T + 23 * 300).unwrap()["points"].as_array().unwrap().len(), 1);
        assert!(pool.sample_at(T + 3 * HOUR_SECS + 300, 1_000, 8.0).unwrap());
        let week = pool.history_at(HistoryRange::Week, T + 3 * HOUR_SECS + 300).unwrap();
        let hours: Vec<u64> = week["points"].as_array().unwrap().iter().map(|p| p["time"].as_u64().unwrap()).collect();
        assert_eq!(hours, vec![T + HOUR_SECS, T + 2 * HOUR_SECS]);
        assert_eq!(week["points"][1]["miners"], 0, "nobody connected after the restart");
        // A day after its last point the 24-hour chart is empty, the week's not.
        let later = T + 3 * HOUR_SECS + 300 + DAY_SECS;
        assert!(pool.history_at(HistoryRange::Day, later).unwrap()["points"].as_array().unwrap().is_empty());
        assert_eq!(pool.history_at(HistoryRange::Week, later).unwrap()["points"].as_array().unwrap().len(), 2);
        // Without a point in the last day, the 24-hour hashrate is the live one.
        assert_eq!(pool.stats_at(5, 1_000, 8.0, later).unwrap()["pool_hashrate_24h"], 0.0);
    }

    /// At most a day of points every five minutes and a week of hours, each
    /// step after the one before.
    #[test]
    fn the_chart_keeps_a_day_of_points_and_a_week_of_hours() {
        let mut history = History::default();
        let point = |time| Sample { time, pool_hashrate: 1.0, network_hashrate: 2.0, network_difficulty: 3, miners: 1, workers: 1 };
        let steps = 8 * HISTORY_SAMPLES as u64;
        for k in 1..=steps {
            history.push(point(T + k * HISTORY_STEP_SECS));
        }
        let end = T + steps * HISTORY_STEP_SECS;
        assert_eq!((history.recent.len(), history.hourly.len()), (HISTORY_SAMPLES, HOURLY_SAMPLES));
        assert_eq!((history.recent.front().unwrap().time, history.recent.back().unwrap().time), (end - 287 * 300, end));
        assert_eq!((history.hourly.front().unwrap().time, history.hourly.back().unwrap().time), (end - 167 * 3_600, end));
        let steps_of = |samples: &VecDeque<Sample>| samples.iter().zip(samples.iter().skip(1)).map(|(a, b)| b.time - a.time).collect::<BTreeSet<u64>>();
        assert_eq!(steps_of(&history.recent), BTreeSet::from([300u64]));
        assert_eq!(steps_of(&history.hourly), BTreeSet::from([3_600u64]));
        assert!(history.hourly.iter().all(|hour| *hour == point(hour.time)));
        assert_eq!(HistoryRange::parse(None), Ok(HistoryRange::Day));
        assert_eq!(HistoryRange::parse(Some("24h")), Ok(HistoryRange::Day));
        assert_eq!(HistoryRange::parse(Some("7d")), Ok(HistoryRange::Week));
        for bad in ["", "1h", "30d", "24H"] {
            assert!(HistoryRange::parse(Some(bad)).is_err(), "{bad}");
        }
    }

    /// The sampler wakes half a second past every multiple of five minutes.
    #[test]
    fn the_sampler_wakes_just_past_every_five_minutes() {
        assert_eq!(until_next_sample(0), Duration::from_millis(300_500));
        assert_eq!(until_next_sample(u128::from(T) * 1_000), Duration::from_millis(300_500));
        assert_eq!(until_next_sample(299_999), Duration::from_millis(501));
        // A timer that woke early still lands past the next multiple.
        assert_eq!(until_next_sample(300_400), Duration::from_millis(300_100));
    }

    /// A miner's chart: its hashrate at every ten minutes of the clock, for a
    /// day, in memory only; a miner gone for a day is forgotten with it; at
    /// most [`MAX_MINER_HISTORIES`] miners have one.
    #[test]
    fn a_miners_chart_every_ten_minutes_lives_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_in(&dir);
        let pool = open(&storage);
        let a = pool.register(&address(78)).unwrap();
        pool.connection(&a, "rig", true);
        pool.share_at(&a, "rig", 6_000, 1_000, T + 30);
        assert!(pool.sample_at(T + 300, 1_000, 8.0).unwrap());
        assert_eq!(pool.miner_at(&a, 0, T + 300).unwrap().unwrap()["history"], json!([]));
        assert!(pool.sample_at(T + 600, 1_000, 8.0).unwrap());
        // 6,000 over the 570 s since its first share, two decimals.
        assert_eq!(pool.miner_at(&a, 0, T + 600).unwrap().unwrap()["history"], json!([{"time": T + 600, "hashrate": 10.53}]));
        for k in 2..=150u64 {
            assert!(pool.sample_at(T + 600 * k, 1_000, 8.0).unwrap());
        }
        let now = T + 600 * 150;
        let history = pool.miner_at(&a, 0, now).unwrap().unwrap()["history"].clone();
        let points = history.as_array().unwrap();
        assert_eq!(points.len(), MINER_SAMPLES);
        assert_eq!((&points[0]["time"], &points[143]["time"]), (&json!(T + 600 * 7), &json!(now)));
        assert!(points.iter().all(|p| p["hashrate"] == 0.0));

        // A restart forgets the miners' charts, not the pool's.
        pool.save().unwrap();
        drop(pool);
        let pool = open(&storage);
        assert_eq!(pool.miner_at(&a, 0, now).unwrap().unwrap()["history"], json!([]));
        assert!(!pool.history_at(HistoryRange::Day, now).unwrap()["points"].as_array().unwrap().is_empty());
        // Back without a connection, then gone for a day: forgotten.
        let back = now + 600;
        pool.share_at(&a, "rig", 600, 1_000, back - 60);
        assert!(pool.sample_at(back, 1_000, 8.0).unwrap());
        assert_eq!(pool.miner_at(&a, 0, back).unwrap().unwrap()["history"].as_array().unwrap().len(), 1);
        assert!(pool.sample_at(back - 60 + DAY_SECS + 60, 1_000, 8.0).unwrap());
        let gone = pool.miner_at(&a, 0, back + DAY_SECS).unwrap().unwrap();
        assert_eq!((&gone["history"], &gone["workers"]), (&json!([]), &json!([])));
        assert!(pool.live().unwrap().histories.is_empty());

        // The ceiling: one miner more than it waits for a free chart.
        for i in 0..=MAX_MINER_HISTORIES {
            pool.share_at(&format!("m{i:04}"), "rig", 1, 1_000_000, back + DAY_SECS + 100);
        }
        assert!(pool.sample_at(back + DAY_SECS + 600, 1_000, 8.0).unwrap());
        assert_eq!(pool.live().unwrap().histories.len(), MAX_MINER_HISTORIES);
    }
}

#[cfg(test)]
mod aud_disponibilidad {
    use super::*;

    struct Outcome {
        credits: BTreeMap<String, i64>,
        to_honest: u64,
        to_idle: u64,
        rewards: u64,
        shown_credit: i64,
    }

    /// `blocks` pool blocks, every one found by `honest` (20 shares of a
    /// tenth of the network each before it), with `idle` other miners
    /// connected that never send a share, and templates made as the Stratum
    /// makes them: one at every block, and another at once when a bootstrap
    /// plan is outdated. `warm`: `honest` has a share in the window before the
    /// first template; `late`: from block 4 on a second honest miner brings the
    /// same work; `instant`: the pool's very first share finds the first block.
    fn run(idle: usize, warm: bool, late: bool, instant: bool, blocks: u64) -> Outcome {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(RocksDbStorage::new(dir.path().join("db")).unwrap());
        let pool = Pool::open(storage, Profile::REGTEST, PoolConfig::default()).unwrap();
        let key = |seed: u8| {
            let address = crate::quantic::stark::protocol::wallet::Account::from_seed(&[seed; 32], 3, 0)
                .unwrap()
                .address();
            pool.register(&address).unwrap()
        };
        let honest = key(1);
        let second = key(2);
        let idles: Vec<String> = (0..idle as u8).map(|i| key(10 + i)).collect();
        pool.connection(&honest, "w", true);
        for key in &idles {
            pool.connection(key, "w", true);
        }
        let network: u128 = 1_000_000;
        let reward = 12 * ATOMS;
        let mut now = 1_800_000_000u64;
        if warm {
            pool.share_at(&honest, "w", 100_000, network, now);
        }
        let mut made = 0u64;
        let mut template = || {
            made += 1;
            let plan = pool.plan(reward, MAX_COINBASE_OUTPUTS, false).unwrap();
            let root = format!("root{made}");
            pool.remember(&root, plan.clone());
            (root, plan)
        };
        let mut canonical: BTreeMap<u64, String> = BTreeMap::new();
        let (mut to_honest, mut to_idle) = (0u64, 0u64);
        for height in 1..=blocks {
            if late && height == 4 {
                pool.connection(&second, "w", true);
            }
            let (mut root, mut plan) = template();
            let first = instant && height == 1;
            let shares = if first { 1 } else { 20 };
            for _ in 0..shares {
                now += 1;
                pool.share_at(&honest, "w", 100_000, network, now);
                if late && height >= 4 {
                    pool.share_at(&second, "w", 100_000, network, now);
                }
                // The Stratum looks every second; the share that finds a
                // block delivers it before that.
                if !first && pool.bootstrap_outdated() {
                    (root, plan) = template();
                }
            }
            for (key, amount) in &plan.payments {
                if key == &honest || key == &second {
                    to_honest += amount;
                } else {
                    to_idle += amount;
                }
            }
            let hash = format!("hash{height}");
            assert!(pool.found(&root, height, &hash, now, network));
            canonical.insert(height, hash);
            let view = canonical.clone();
            pool.review(&move |h| view.get(&h).cloned(), height);
        }
        let shown_credit = pool
            .miner_at(&honest, blocks, now)
            .unwrap()
            .map_or(0, |miner| miner["credit_atoms"].as_i64().unwrap_or(0));
        Outcome { credits: pool.credits(), to_honest, to_idle, rewards: reward * blocks, shown_credit }
    }

    fn show(label: &str, outcome: &Outcome) {
        let debts: i64 = outcome.credits.values().filter(|v| **v < 0).sum();
        let debtors = outcome.credits.values().filter(|v| **v < 0).count();
        let owed: i64 = outcome.credits.values().filter(|v| **v > 0).sum();
        eprintln!(
            "AUD 22 [{label}]: recompensas {} átomos; a mineros con trabajo {}, a conectados sin trabajo {}; deudas {} en {} cuentas, créditos a favor {} (suma {}); crédito del honesto que muestra /pool/miner: {}",
            outcome.rewards,
            outcome.to_honest,
            outcome.to_idle,
            debts,
            debtors,
            owed,
            owed + debts,
            outcome.shown_credit
        );
    }

    /// The registry (bug bounty 26/12/2026): before, every login with a new
    /// address wrote the whole ledger durably under the lock the shares take
    /// (some 44 ms at 6 000 addresses, growing) and filled `MAX_MINERS` for
    /// good. Now a login writes nothing; the first accepted share writes the
    /// address, the ledger follows at a tick or a save, and a crash in
    /// between loses nothing the window has. A full book forgets those that
    /// left nothing in the account. Control: an address with work is never
    /// forgotten, and logins past a book full of them are refused.
    #[test]
    fn pool_registry_logins_write_nothing_until_a_share() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(RocksDbStorage::new(dir.path().join("db")).unwrap());
        let open = || Pool::open(Arc::clone(&storage), Profile::REGTEST, PoolConfig::default()).unwrap();
        let pool = open();
        let base = crate::quantic::stark::protocol::wallet::Account::from_seed(&[85; 32], 3, 0)
            .unwrap()
            .address();
        let address = |i: u32| {
            let mut address = base.clone();
            address.owner.0[0] = i;
            address
        };
        let stored = |key: &str| storage.get_raw(&format!("{ADDRESS_PREFIX}{key}")).unwrap().is_some();
        let t = Instant::now();
        let keys: Vec<String> = (0..1_000u32).map(|i| pool.register(&address(i)).unwrap()).collect();
        eprintln!("1 000 logins with new addresses: {:?} each", t.elapsed() / 1_000);
        assert!(storage.get_raw(LEDGER_KEY).unwrap().is_none(), "a login writes no ledger");
        assert!(pool.book().unwrap().known.is_empty());
        assert!(!stored(&keys[0]));

        // Their first shares: the address is written at once, the ledger at
        // the tick past SAVE_EVERY.
        for key in &keys[..3] {
            pool.connection(key, "rig", true);
            pool.share_at(key, "rig", 100, 1_000, 1_800_000_000);
        }
        assert!(keys[..3].iter().all(|key| stored(key)));
        assert_eq!(pool.book().unwrap().known.len(), 3);
        pool.book().unwrap().ledger_saved = Instant::now();
        pool.tick();
        assert!(storage.get_raw(LEDGER_KEY).unwrap().is_none(), "not due yet");
        pool.book().unwrap().ledger_saved = Instant::now().checked_sub(SAVE_EVERY).unwrap();
        pool.tick();
        let ledger: LedgerFile = postcard::from_bytes(&storage.get_raw(LEDGER_KEY).unwrap().unwrap()).unwrap();
        assert_eq!((ledger.format, ledger.known.len()), (FORMAT, 3));

        // A miner logged in has its page before its first share; once it
        // leaves, its address is not kept anywhere.
        pool.connection(&keys[3], "rig", true);
        assert!(pool.miner_at(&keys[3], 0, 1_800_000_000).unwrap().is_some());
        pool.connection(&keys[3], "rig", false);
        assert!(pool.miner_at(&keys[3], 0, 1_800_000_000).unwrap().is_none());
        assert!(!pool.live().unwrap().addresses.contains_key(&keys[3]));

        // A crash after a first share, with the window written and the
        // ledger not: the window brings the address back.
        pool.share_at(&keys[4], "rig", 100, 1_000, 1_800_000_001);
        {
            let mut book = pool.book().unwrap();
            pool.save_window(&mut book).unwrap();
        }
        drop(pool);
        let pool = open();
        assert!(pool.book().unwrap().known.contains(&keys[4]));
        assert_eq!(pool.address(&keys[4]).unwrap(), address(4));
        assert!(pool.miner_at(&keys[4], 0, 1_800_000_002).unwrap().is_some());

        // A full book makes room by forgetting who left nothing (and their
        // stored address), never who has work in the window or a credit.
        let credited = keys[5].clone();
        {
            let mut book = pool.book().unwrap();
            book.credits.insert(credited.clone(), 5);
            book.known.insert(credited.clone());
            let mut i = 0;
            while book.known.len() < MAX_MINERS {
                book.known.insert(format!("idle{i:06}"));
                i += 1;
            }
        }
        storage.put_raw(&format!("{ADDRESS_PREFIX}idle000000"), b"x".to_vec()).unwrap();
        let newcomer = pool.register(&address(7_000)).unwrap();
        let known = pool.book().unwrap().known.clone();
        assert!(!known.iter().any(|key| key.starts_with("idle")));
        assert!(!stored("idle000000"));
        for key in [&keys[0], &keys[1], &keys[2], &keys[4], &credited] {
            assert!(known.contains(key), "{key} has work or a credit");
        }
        assert!(!known.contains(&newcomer), "known from its first share on");

        // Full of addresses with credits: a new login is refused, and the
        // book is not swept again within a minute.
        {
            let mut book = pool.book().unwrap();
            let mut i = 0;
            while book.known.len() < MAX_MINERS {
                let key = format!("owed{i:06}");
                book.credits.insert(key.clone(), 1);
                book.known.insert(key);
                i += 1;
            }
            book.room_made = None;
        }
        let refused = pool.register(&address(7_001)).unwrap_err();
        assert!(refused.contains("full"), "{refused}");
        assert!(pool.book().unwrap().room_made.is_some());
        // A known address still logs in.
        assert_eq!(pool.register(&address(0)).unwrap(), keys[0]);
    }

    /// #22 (bug bounty 26/12/2026): before, a pool that started with an empty
    /// window paid its first blocks in equal parts to whoever was connected,
    /// work or not, and that advance stayed as a debt of the idle ones and as
    /// a credit of the honest one that the later blocks never paid. Now a
    /// template paid that way is replaced at the first share: the idle get
    /// nothing and nobody owes. Controls: a share before the first template,
    /// and nobody else connected.
    #[test]
    fn a_new_pool_pays_only_who_works() {
        for (label, late, outcome) in [
            ("cold, 15 idle, 1 block", false, run(15, false, false, false, 1)),
            ("cold, 15 idle, 10 blocks", false, run(15, false, false, false, 10)),
            ("cold, 15 idle, another honest miner from block 4, 10 blocks", true, run(15, false, true, false, 10)),
            ("control: a share before the first template, 10 blocks", false, run(15, true, false, false, 10)),
            ("control: cold, nobody else connected, 10 blocks", false, run(0, false, false, false, 10)),
        ] {
            show(label, &outcome);
            assert_eq!((outcome.to_idle, outcome.to_honest), (0, outcome.rewards), "{label}");
            assert_eq!(outcome.credits.values().sum::<i64>(), 0, "{label}");
            if !late {
                // The miner who found every block was paid every block.
                assert!(outcome.credits.is_empty(), "{label}: {:?}", outcome.credits);
                assert_eq!(outcome.shown_credit, 0, "{label}");
            }
        }
        // What is left: a block found by the pool's very first share was made
        // before anyone worked, so it pays the connected miners; its account
        // still adds up to zero.
        let instant = run(15, false, false, true, 1);
        show("the very first share is a block", &instant);
        assert_eq!(instant.to_idle, 15 * (12 * ATOMS / 16));
        assert_eq!(instant.credits.values().sum::<i64>(), 0);
    }
}
