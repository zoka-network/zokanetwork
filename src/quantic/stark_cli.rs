//! Explicit-path local tools for the STARK v2 chains (`--network regtest`, the
//! default, or `testnet`). Wallets and databases record their chain and are
//! never opened as another one. No command selects a public wallet or chain
//! directory by default.
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
};

use bip39::{Language, Mnemonic};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::stark::{
    self,
    Profile,
    protocol::{
        crypto::Digest,
        integrated::IntegratedAddress,
        ledger::{conventional_fee, Ledger},
        light::MAX_ADDRESSES,
        model::{Input, Note, MAX_INPUTS},
        transaction::{self, Payment, Transaction, MAX_TRANSACTION_BYTES},
        wallet::{full_prefix, Account, Address, ShortAddress, MEMO_BYTES},
    },
};
use crate::{state::chain::apply_block, storage::RocksDbStorage, types::Block};

pub(crate) const SCHEMA: &str = "zoka-quantic-stark-wallet-v2";
const DB_MARKER: &str = "quantic:stark:chain-id";
pub(crate) const MAX_WALLET_BYTES: usize = 16 * 1024;
const MAX_BLOCK_JSON_BYTES: usize = 2 * stark::protocol::ledger::MAX_BLOCK_BYTES + 128 * 1024;

pub(crate) fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub(crate) fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str())
}
pub(crate) fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}
pub(crate) fn required<'a>(args: &'a [String], name: &str) -> Result<&'a str, String> {
    option(args, name)
        .filter(|v| !v.starts_with("--"))
        .ok_or_else(|| format!("missing {name}"))
}
fn path(args: &[String], name: &str) -> Result<PathBuf, String> {
    required(args, name).map(PathBuf::from)
}
/// `--to`: a full address. A short one is resolved by a node first.
fn recipient(args: &[String], profile: Profile) -> Result<Address, String> {
    full_address(required(args, "--to")?, "--to", profile)
}

/// A full address of `profile` given as `option`, or an error that says what
/// was given instead: a short address, a deposit address or another network's.
pub(crate) fn full_address(text: &str, option: &str, profile: Profile) -> Result<Address, String> {
    let text = text.trim();
    Address::decode(text, profile.network).map_err(|e| {
        if ShortAddress::decode(text, profile.network).is_ok() {
            format!(
                "{text} is a short address: {option} takes the full one, which \
                 GET /address/{text} on your node gives"
            )
        } else if IntegratedAddress::decode(text, profile.network).is_ok() {
            format!(
                "{text} is a deposit address with a customer code: pay it with \
                 `zoka quantic-pq-wallet send`, which writes the code in the memo"
            )
        } else if !text.starts_with(full_prefix(profile.network)) {
            format!(
                "{option} is not a full {} address: those start with {}",
                profile.name,
                full_prefix(profile.network)
            )
        } else {
            error(e)
        }
    })
}
/// `--network`, when given. Wallets and databases already know theirs.
pub(crate) fn network_option(args: &[String]) -> Result<Option<Profile>, String> {
    option(args, "--network").map(Profile::named).transpose()
}
fn integer(args: &[String], name: &str) -> Result<u64, String> {
    required(args, name)?
        .parse()
        .map_err(|_| format!("{name} must be an unsigned integer"))
}

pub(crate) fn secret_line(label: &str) -> Result<Zeroizing<String>, String> {
    let mut line = Zeroizing::new(String::new());
    // Bound stdin before allocation; no interactive echo or secret logging here.
    std::io::stdin()
        .lock()
        .take(4097)
        .read_line(&mut line)
        .map_err(error)?;
    if line.len() > 4096 {
        return Err(format!("{label} is too long"));
    }
    while matches!(line.as_bytes().last().copied(), Some(b'\r' | b'\n')) {
        line.pop();
    }
    if line.is_empty() {
        return Err(format!("{label} cannot be empty"));
    }
    Ok(line)
}

/// The recovery phrase on stdin, after the password if that comes first. Its
/// words may come on one line or on several, as copied from a grid of words:
/// lines are read until there are 24 words, a blank line after some words,
/// or the end of stdin. `normalize_phrase` joins them afterwards.
pub(crate) fn secret_phrase() -> Result<Zeroizing<String>, String> {
    read_phrase(&mut std::io::stdin().lock())
}

const PHRASE_WORDS: usize = 24;
const PHRASE_MAX_BYTES: usize = 4096;

fn read_phrase(input: &mut impl BufRead) -> Result<Zeroizing<String>, String> {
    // Sized once: growing the string would leave copies of the words behind.
    let mut phrase = Zeroizing::new(String::with_capacity(PHRASE_MAX_BYTES + 1));
    loop {
        let start = phrase.len();
        let room = (PHRASE_MAX_BYTES + 1 - start) as u64;
        let read = input
            .by_ref()
            .take(room)
            .read_line(&mut phrase)
            .map_err(error)?;
        if phrase.len() > PHRASE_MAX_BYTES {
            return Err("recovery phrase is too long".into());
        }
        let words = phrase.split_whitespace().count();
        let blank = phrase[start..].trim().is_empty();
        if read == 0 || words >= PHRASE_WORDS || (blank && words > 0) {
            break;
        }
    }
    if phrase.trim().is_empty() {
        return Err("recovery phrase cannot be empty".into());
    }
    Ok(phrase)
}
fn password(args: &[String]) -> Result<Zeroizing<String>, String> {
    if flag(args, "--password-stdin") {
        return secret_line("password");
    }
    let value = std::env::var("ZOKA_PQ_PASSWORD")
        .map_err(|_| "set ZOKA_PQ_PASSWORD or pass --password-stdin".to_string())?;
    if value.is_empty() {
        return Err("password cannot be empty".into());
    }
    Ok(Zeroizing::new(value))
}

pub(crate) fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    if file.metadata().map_err(error)?.len() > limit as u64 {
        return Err("file exceeds size limit".into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > limit {
        return Err("file exceeds size limit".into());
    }
    Ok(bytes)
}
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(error)?;
    }
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(path)
        .map_err(|e| {
            format!(
                "cannot create {} (existing files are never overwritten): {e}",
                path.display()
            )
        })?;
    file.write_all(bytes).map_err(error)?;
    file.sync_all().map_err(error)
}

/// Write `bytes` over `path` so that a cut (a crash, a power loss) leaves
/// the old file or the new one, whole: beside it first (`path` + `suffix`),
/// on disk ([`write_new`] syncs it), then moved over it, and the move synced
/// with its folder where the system allows it ([`sync_folder`]).
///
/// Bug bounty ZQ-03 (26/12/2026): the light wallet's state and the RPC's
/// withdrawals were written beside and moved over without a sync: after a
/// power loss the moved file could be empty or partial, and the wallet
/// state holds the notes of the payments not mined yet.
pub(crate) fn replace_file(path: &Path, bytes: &[u8], suffix: &str) -> Result<(), String> {
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(suffix);
    let temporary = PathBuf::from(temporary);
    // What a cut left of an earlier write.
    let _ = fs::remove_file(&temporary);
    write_new(&temporary, bytes)?;
    fs::rename(&temporary, path).map_err(error)?;
    sync_folder(path);
    Ok(())
}

/// On Unix a rename is on disk once the folder that holds it is: the folder
/// is synced, best effort (the file itself already is). Windows has no such
/// call for a folder, and NTFS journals the rename.
pub(crate) fn sync_folder(path: &Path) {
    #[cfg(unix)]
    {
        let folder = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        if let Ok(folder) = File::open(folder) {
            let _ = folder.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[derive(Serialize, Deserialize)]
pub(crate) struct WalletFile {
    pub(crate) schema: String,
    pub(crate) chain_id: String,
    pub(crate) address: String,
    pub(crate) encrypted_seed_hex: String,
    /// How many receive addresses it reads for (the seed's accounts
    /// `0..addresses`; `address` is the first). Left out while it is one, so
    /// a wallet that never added one is written as before.
    #[serde(default = "one_address", skip_serializing_if = "is_one_address")]
    pub(crate) addresses: u32,
}

fn one_address() -> u32 {
    1
}

fn is_one_address(count: &u32) -> bool {
    *count == 1
}

pub(crate) fn read_wallet(path: &Path) -> Result<(WalletFile, Profile), String> {
    let file: WalletFile =
        serde_json::from_slice(&read_bounded(path, MAX_WALLET_BYTES)?).map_err(error)?;
    let profile = Profile::for_wallet(&file.chain_id)
        .filter(|_| file.schema == SCHEMA)
        .ok_or("not a STARK v2 wallet")?;
    Address::decode(&file.address, profile.network).map_err(error)?;
    if !(1..=MAX_ADDRESSES).contains(&file.addresses) {
        return Err("a wallet has one to eight addresses".into());
    }
    Ok((file, profile))
}

pub(crate) fn create_wallet(
    path: &Path,
    profile: Profile,
    seed: &[u8; 32],
    password: &str,
) -> Result<String, String> {
    create_wallet_with(path, profile, seed, password, 1)
}

/// [`create_wallet`] that reads for `addresses` receive addresses (the seed's
/// accounts `0..addresses`, 1 to [`MAX_ADDRESSES`]): what a restore writes
/// when the wallet it restores had more than its main one.
pub(crate) fn create_wallet_with(
    path: &Path,
    profile: Profile,
    seed: &[u8; 32],
    password: &str,
    addresses: u32,
) -> Result<String, String> {
    if !(1..=MAX_ADDRESSES).contains(&addresses) {
        return Err("a wallet has one to eight addresses".into());
    }
    let account = Account::from_seed(seed, profile.network, 0).map_err(error)?;
    let address = account.address().encode().map_err(error)?;
    let encrypted = crate::wallet::storage::encrypt_data(seed, password).map_err(error)?;
    let file = WalletFile {
        schema: SCHEMA.into(),
        chain_id: profile.chain_id.into(),
        address: address.clone(),
        encrypted_seed_hex: hex::encode(encrypted),
        addresses,
    };
    write_new(path, &serde_json::to_vec_pretty(&file).map_err(error)?)?;
    Ok(address)
}

pub(crate) fn open_wallet(path: &Path, password: &str) -> Result<(Account, Profile), String> {
    let (account, profile, _) = open_wallet_seed(path, password)?;
    Ok((account, profile))
}

/// Every address the wallet reads for, the main one first: what scanning and
/// paying need (point 4 of the 10/11 review).
pub(crate) fn open_wallet_accounts(
    path: &Path,
    password: &str,
) -> Result<(Vec<Account>, Profile), String> {
    let (account, profile, seed) = open_wallet_seed(path, password)?;
    let (file, _) = read_wallet(path)?;
    let mut accounts = vec![account];
    for index in 1..file.addresses {
        accounts.push(Account::from_seed(&seed, profile.network, index).map_err(error)?);
    }
    Ok((accounts, profile))
}

/// One more receive address, written to the wallet file (it only grows, up
/// to [`MAX_ADDRESSES`]). Returns it with its index. Payments to it are found
/// from then on: create it before handing it out.
pub(crate) fn add_address(path: &Path, password: &str) -> Result<(u32, Address), String> {
    let (_, profile, seed) = open_wallet_seed(path, password)?;
    let (mut file, _) = read_wallet(path)?;
    if file.addresses >= MAX_ADDRESSES {
        return Err("a wallet has at most eight addresses".into());
    }
    let index = file.addresses;
    let account = Account::from_seed(&seed, profile.network, index).map_err(error)?;
    file.addresses += 1;
    let bytes = serde_json::to_vec_pretty(&file).map_err(error)?;
    // Written beside it and moved over: a cut leaves the old file whole.
    replace_file(path, &bytes, ".addresses")?;
    Ok((index, account.address()))
}

/// Like [`open_wallet`], with the seed: the recovery phrase is its BIP-39 form.
pub(crate) fn open_wallet_seed(
    path: &Path,
    password: &str,
) -> Result<(Account, Profile, Zeroizing<[u8; 32]>), String> {
    let (file, profile) = read_wallet(path)?;
    let encrypted = hex::decode(&file.encrypted_seed_hex).map_err(error)?;
    // The shared decoder supports old XOR wallets. This new schema never does.
    if !encrypted.starts_with(b"ZOKAENC1") {
        return Err("wallet requires authenticated encryption".into());
    }
    let plaintext = Zeroizing::new(
        crate::wallet::storage::decrypt_data(&encrypted, password)
            .map_err(|_| "incorrect password or corrupt wallet".to_string())?,
    );
    let seed: [u8; 32] = plaintext
        .as_slice()
        .try_into()
        .map_err(|_| "invalid seed length".to_string())?;
    let seed = Zeroizing::new(seed);
    let account = Account::from_seed(&seed, profile.network, 0).map_err(error)?;
    if account.address().encode().map_err(error)? != file.address {
        return Err("wallet address mismatch".into());
    }
    Ok((account, profile, seed))
}

/// Refuse existing DBs without a v2 marker, including v1 and public chains, and
/// a marked DB of another chain than `wanted`. Only a genuinely new directory
/// may be initialized by these tools (as `wanted`, regtest when not given).
pub(crate) fn open_db(
    path: &Path,
    wanted: Option<Profile>,
) -> Result<(RocksDbStorage, Profile), String> {
    let new =
        !path.exists() || (path.is_dir() && fs::read_dir(path).map_err(error)?.next().is_none());
    let db = RocksDbStorage::new(path).map_err(error)?;
    let profile = match db.get_raw(DB_MARKER).map_err(error)? {
        Some(marker) => {
            let Some(found) = std::str::from_utf8(&marker)
                .ok()
                .and_then(Profile::for_chain)
            else {
                return Err("database is not a STARK v2 chain; use a new --db directory".into());
            };
            if let Some(wanted) = wanted.filter(|wanted| *wanted != found) {
                return Err(format!(
                    "database belongs to {}, not {}",
                    found.chain_id, wanted.chain_id
                ));
            }
            found
        }
        None if new => {
            let profile = wanted.unwrap_or(Profile::REGTEST);
            db.put_raw(DB_MARKER, profile.chain_id.as_bytes().to_vec())
                .map_err(error)?;
            profile
        }
        None => {
            return Err("database is not a STARK v2 chain; use a new --db directory".into())
        }
    };
    Ok((db, profile))
}

/// `genesis`: block 1 of the mainnet, with the premine to `--to` (a full
/// `ZQKEY…` address, from a wallet made offline), mined at the starting
/// difficulty on a new database and written to `--out`. Only while this
/// binary has no mainnet genesis: once its hash is fixed there is no other.
fn mainnet_genesis(args: &[String]) -> Result<Block, String> {
    if network_option(args)? != Some(Profile::MAINNET) {
        return Err("genesis is only for --network mainnet".into());
    }
    if let Some(hash) = Profile::MAINNET.genesis {
        return Err(format!("this binary already fixes the mainnet genesis {hash}"));
    }
    let out = path(args, "--out")?;
    if out.exists() {
        return Err("output already exists".into());
    }
    let db_path = path(args, "--db")?;
    if db_path.exists() && fs::read_dir(&db_path).map_err(error)?.next().is_some() {
        return Err("genesis needs a new, empty --db directory".into());
    }
    let to = recipient(args, Profile::MAINNET)?;
    let (db, profile) = open_db(&db_path, Some(Profile::MAINNET))?;
    let parent = profile.genesis_parent();
    let mut block = stark::template(&db, profile, &parent, &to, vec![], super::now_secs())?;
    // RandomX at the starting difficulty: on every core but one, so the
    // launch waits minutes, not an hour.
    let target = super::compact_target_for_child(&db, profile.chain_id, &parent).map_err(error)?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1))
        .unwrap_or(1)
        .max(1);
    let stop = std::sync::atomic::AtomicBool::new(false);
    match super::miner::solve_pow_parallel(
        profile.chain_id,
        &mut block,
        target,
        threads,
        std::time::Duration::MAX,
        &stop,
    )? {
        super::miner::PowOutcome::Solved => {}
        super::miner::PowOutcome::Interrupted => return Err("mining block 1 stopped".into()),
    }
    let result = apply_block(&db, profile.chain_id, &block).map_err(error)?;
    if result.height != 1 {
        return Err(format!("expected block 1, applied block {}", result.height));
    }
    write_new(&out, &serde_json::to_vec(&block).map_err(error)?)?;
    Ok(block)
}

pub(crate) fn tip(db: &RocksDbStorage, profile: Profile) -> Result<Block, String> {
    if db.get_chain_height().map_err(error)? == 0 {
        return Ok(profile.genesis_parent());
    }
    let hash = db.get_last_block_hash().map_err(error)?;
    db.get_block(&hash)
        .map_err(error)?
        .ok_or_else(|| "missing canonical tip".into())
}

pub(crate) struct OwnedNote {
    /// The address it came to: the account index of the seed.
    pub(crate) account: u32,
    pub(crate) note: Note,
    /// Position in the note tree; none while a coinbase output is immature.
    pub(crate) index: Option<u32>,
    pub(crate) nullifier: Digest,
}
pub(crate) struct Scan {
    pub(crate) state: Ledger,
    /// Unspent notes.
    pub(crate) notes: Vec<OwnedNote>,
}
#[cfg(test)]
pub(crate) fn scan(db: &RocksDbStorage, profile: Profile, account: &Account) -> Result<Scan, String> {
    scan_for(db, profile, std::slice::from_ref(account))
}

/// The unspent notes of every address of a wallet
/// ([`open_wallet_accounts`]), from the whole ledger of `db`: each output is
/// tried with each address, a decryption per address. The explicit-path
/// tools use it; `quantic-pq-wallet` keeps a light state instead.
pub(crate) fn scan_for(
    db: &RocksDbStorage,
    profile: Profile,
    accounts: &[Account],
) -> Result<Scan, String> {
    let parent = tip(db, profile)?;
    let state = stark::full_ledger(db, profile, &parent)?;
    let mut positions = BTreeMap::new();
    for index in 0..state.tree.len() {
        let index = u32::try_from(index).map_err(error)?;
        let cm = state
            .tree
            .commitment(index)
            .ok_or("missing note commitment")?;
        positions.entry(cm).or_insert(index);
    }
    let mut notes = Vec::new();
    // Every note the wallet ever received, by nullifier: one that arrives
    // twice counts once.
    let mut seen = std::collections::BTreeSet::new();
    for height in 1..=parent.header.block_height {
        let block = db
            .get_canonical_block_by_height(height)
            .map_err(error)?
            .ok_or("scan requires unpruned canonical blocks")?;
        for tx in stark::decode(&block)? {
            for (cm, envelope) in tx.statement.commitments.iter().zip(&tx.envelopes) {
                let opened = accounts.iter().find_map(|account| {
                    account
                        .receive(*cm, envelope)
                        .ok()
                        .map(|(note, _memo)| (account, note))
                });
                if let Some((account, note)) = opened {
                    let nullifier = note
                        .nullifier(&account.spend, profile.network)
                        .map_err(error)?;
                    if !seen.insert(nullifier) {
                        continue;
                    }
                    if !state.spent.contains(&nullifier) {
                        notes.push(OwnedNote {
                            account: account.index,
                            note,
                            index: positions.get(cm).copied(),
                            nullifier,
                        });
                    }
                }
            }
        }
    }
    Ok(Scan { state, notes })
}

/// The largest mature notes first, at most [`MAX_INPUTS`], until they pay
/// `amount` and the fee of a two-output payment. Returns the inputs, their
/// total and the fee.
pub(crate) fn select_inputs(
    mut notes: Vec<OwnedNote>,
    amount: u64,
) -> Result<(Vec<OwnedNote>, u64, u64), String> {
    notes.retain(|note| note.index.is_some());
    notes.sort_by_key(|note| std::cmp::Reverse(note.note.value));
    let mut selected = Vec::new();
    let mut total = 0u64;
    for note in notes.into_iter().take(MAX_INPUTS) {
        total = total
            .checked_add(note.note.value)
            .ok_or("input sum overflow")?;
        selected.push(note);
        let required = amount
            .checked_add(conventional_fee(selected.len(), 2))
            .ok_or("amount overflow")?;
        if total >= required {
            break;
        }
    }
    let fee = conventional_fee(selected.len(), 2);
    let needed = amount.checked_add(fee).ok_or("amount overflow")?;
    if total < needed {
        return Err("insufficient mature funds within the eight-input limit".into());
    }
    Ok((selected, total, fee))
}


/// Build a payment of `amount` to `to` and reserve its inputs in the
/// wallet's pending file before returning it. The caller holds the wallet
/// lock. Returns the transaction, its fee and its expiry height.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pay(
    db: &RocksDbStorage,
    profile: Profile,
    wallet: &Path,
    accounts: &[Account],
    password: &str,
    to: Address,
    amount: u64,
    memo: Option<&str>,
) -> Result<(Transaction, u64, u32), String> {
    if amount == 0 {
        return Err("amount must be greater than zero".into());
    }
    if memo.is_some_and(|memo| memo.len() > MEMO_BYTES) {
        return Err("memo exceeds 512 UTF-8 bytes".into());
    }
    let account = accounts.first().ok_or("a wallet has an address")?;
    let Scan { state, notes, .. } = scan_for(db, profile, accounts)?;
    if let Some(tx) = pending(wallet, password, profile)? {
        if live_pending(&tx, &state) {
            return Err("wallet already has a pending payment; mine it or use abandon".into());
        }
        fs::remove_file(pending_path(wallet)).map_err(error)?;
    }
    let (selected, total, fee) = select_inputs(notes, amount)?;
    let needed = amount.checked_add(fee).ok_or("amount overflow")?;
    let mut payment = Payment::new(to, amount);
    if let Some(memo) = memo {
        payment.memo[..memo.len()].copy_from_slice(memo.as_bytes());
    }
    let inputs = selected
        .into_iter()
        .map(|owned| {
            Ok(Input {
                key: accounts
                    .iter()
                    .find(|candidate| candidate.index == owned.account)
                    .ok_or("an input's address is missing")?
                    .spend
                    .clone(),
                note: owned.note,
                path: state
                    .tree
                    .path(owned.index.ok_or("immature input")?)
                    .map_err(error)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    // A payment names no expiry: it can be mined while its anchor, this
    // block's root, is in the ledger's window.
    let expiry = state
        .height
        .checked_add(stark::protocol::light::PAYMENT_LIFETIME)
        .ok_or("expiry overflow")?;
    // The proof of the version the next block accepts (the narrow circuit
    // from its activation on).
    let next = state.height.checked_add(1).ok_or("height overflow")?;
    let tx = transaction::transfer(
        account,
        state.tree.root(),
        inputs,
        vec![payment, Payment::new(account.address(), total - needed)],
        fee,
        stark::protocol::ledger::proof_version_for(profile.network, next),
    )
    .map_err(error)?;
    state.check_transfer(&tx).map_err(error)?;
    let bytes = tx.encode().map_err(error)?;
    let encrypted = crate::wallet::storage::encrypt_data(&bytes, password).map_err(error)?;
    // Reserve before export. If export fails, pending-export recovers the same
    // transaction without creating a conflicting payment or exposing a seed.
    write_new(&pending_path(wallet), &encrypted)?;
    Ok((tx, fee, expiry))
}

pub(crate) fn pending_path(wallet: &Path) -> PathBuf {
    let mut name = wallet.as_os_str().to_os_string();
    name.push(".stark-pending");
    PathBuf::from(name)
}
pub(crate) fn pending(
    wallet: &Path,
    password: &str,
    profile: Profile,
) -> Result<Option<Transaction>, String> {
    let path = pending_path(wallet);
    if !path.exists() {
        return Ok(None);
    }
    let bytes = read_bounded(&path, MAX_TRANSACTION_BYTES + 128)?;
    if !bytes.starts_with(b"ZOKAENC1") {
        return Err("pending payment requires authenticated encryption".into());
    }
    let plaintext =
        Zeroizing::new(crate::wallet::storage::decrypt_data(&bytes, password).map_err(error)?);
    match Transaction::decode(&plaintext) {
        Ok(tx) if tx.statement.network == profile.network && !tx.statement.nullifiers.is_empty() => {
            Ok(Some(tx))
        }
        // Written with this wallet's password, so it is the wallet's own, but
        // not a payment this chain can carry: one an earlier protocol reserved
        // (a wallet copied from testnet v2 keeps the file after its payment was
        // mined). No node of this chain can mine it, so it reserves nothing.
        // It is set aside, not deleted, and the wallet goes on.
        _ => {
            let mut stale = path.as_os_str().to_os_string();
            stale.push(".stale");
            match fs::rename(&path, PathBuf::from(stale)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(error(e)),
                _ => Ok(None),
            }
        }
    }
}
pub(crate) fn live_pending(tx: &Transaction, state: &Ledger) -> bool {
    (tx.height == 0 || tx.height > state.height)
        && !tx
            .statement
            .nullifiers
            .iter()
            .any(|nf| state.spent.contains(nf))
}

fn wallet_lock_path(path: &Path) -> Result<PathBuf, String> {
    let mut canonical = fs::canonicalize(path).map_err(error)?.into_os_string();
    canonical.push(".stark-lock");
    Ok(PathBuf::from(canonical))
}

pub(crate) fn wallet_lock(path: &Path) -> Result<File, String> {
    // Lock a persistent sidecar: Windows mandatory locks would prevent the
    // separate handle used by open_wallet from reading a locked wallet file.
    // Never unlink the sidecar, since that could create two independent locks.
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(wallet_lock_path(path)?)
        .map_err(error)?;
    fs4::FileExt::lock_exclusive(&file).map_err(error)?;
    Ok(file)
}

fn send(args: &[String]) -> Result<(), String> {
    let wallet = fs::canonicalize(path(args, "--wallet")?).map_err(error)?;
    let out = path(args, "--out")?;
    if out.exists() {
        return Err("output already exists".into());
    }
    let _lock = wallet_lock(&wallet)?;
    let password = password(args)?;
    let (accounts, profile) = open_wallet_accounts(&wallet, &password)?;
    let to = recipient(args, profile)?;
    let amount = integer(args, "--amount-atoms")?;
    if amount == 0 {
        return Err("amount must be greater than zero".into());
    }
    let (db, _) = open_db(&path(args, "--db")?, Some(profile))?;
    let (tx, fee, expiry) = pay(
        &db,
        profile,
        &wallet,
        &accounts,
        &password,
        to,
        amount,
        option(args, "--memo"),
    )?;
    write_new(&out, &tx.encode().map_err(error)?)?;
    println!(
        "{}",
        serde_json::json!({"txid":hex::encode(tx.txid()),"fee_atoms":fee,"expires_at":expiry,"file":out})
    );
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().map(String::as_str).unwrap_or("help");
    match command {
        "help" | "--help" => {
            println!(
                "ZOKA QUANTIC STARK tools (regtest by default; --network testnet for the RandomX chain)\n\
wallet-create --wallet FILE [--network NAME] [--password-stdin]\n\
wallet-restore --wallet FILE --phrase-stdin [--network NAME] [--password-stdin]\n\
address --wallet FILE [--short]\n\
balance --db DIR --wallet FILE [--password-stdin]\n\
send --db DIR --wallet FILE --to ADDRESS --amount-atoms N --out FILE [--memo TEXT]\n\
pending-export --wallet FILE --out FILE | abandon --wallet FILE\n\
mine --db DIR --to ADDRESS [--tx FILE] [--out FILE] [--network NAME]\n\
genesis --db NEW_DIR --network mainnet --to ZQKEY_FULL_ADDRESS --out FILE   (block 1 of the mainnet:\n\
  the premine to a cold address, mined once, before its hash is fixed in the binary;\n\
  docs/MAINNET-GENESIS.md)\n\
import-block --db DIR --in FILE | export-block --db DIR --height N --out FILE\n\
status --db DIR\n\
A new --db takes --network (regtest if omitted); an existing one keeps its chain.\n\
Passwords come from ZOKA_PQ_PASSWORD unless --password-stdin is set.\n\
Restore reads 24 English BIP-39 words from stdin after the password, if requested,\n\
  on one line or several.\n\
Wallet creation never prints the seed: back up the encrypted wallet file.\n\
One atom = 0.000001 ZKA. No public chain or wallet path is selected automatically."
            );
        }
        "wallet-create" | "wallet-restore" => {
            let wallet = path(args, "--wallet")?;
            if wallet.exists() {
                return Err("wallet already exists".into());
            }
            let profile = network_option(args)?.unwrap_or(Profile::REGTEST);
            let password = password(args)?;
            let mut seed = Zeroizing::new([0u8; 32]);
            if command == "wallet-restore" {
                if !flag(args, "--phrase-stdin") {
                    return Err("restore requires --phrase-stdin".into());
                }
                let phrase = super::stark::protocol::wallet::normalize_phrase(&secret_phrase()?);
                let mnemonic = Mnemonic::parse_in_normalized(Language::English, &phrase)
                    .map_err(|_| "invalid recovery phrase".to_string())?;
                let entropy = Zeroizing::new(mnemonic.to_entropy());
                if entropy.len() != 32 {
                    return Err("Zoka Quantic requires a 24-word / 256-bit recovery phrase".into());
                }
                seed.copy_from_slice(&entropy);
            } else {
                rand::rngs::OsRng
                    .try_fill_bytes(seed.as_mut())
                    .map_err(error)?;
            }
            let address = create_wallet(&wallet, profile, &seed, &password)?;
            println!(
                "{}",
                serde_json::json!({"chain_id":profile.chain_id,"wallet":wallet,"address":address,"backup":"copy the encrypted wallet file"})
            );
        }
        "address" => {
            let (file, profile) = read_wallet(&path(args, "--wallet")?)?;
            if flag(args, "--short") {
                let full = Address::decode(&file.address, profile.network).map_err(error)?;
                println!("{}", full.short().map_err(error)?);
            } else {
                println!("{}", file.address);
            }
        }
        "balance" => {
            let wallet = fs::canonicalize(path(args, "--wallet")?).map_err(error)?;
            let _lock = wallet_lock(&wallet)?;
            let password = password(args)?;
            let (accounts, profile) = open_wallet_accounts(&wallet, &password)?;
            let (db, _) = open_db(&path(args, "--db")?, Some(profile))?;
            let Scan { state, notes, .. } = scan_for(&db, profile, &accounts)?;
            let reservation =
                pending(&wallet, &password, profile)?.filter(|tx| live_pending(tx, &state));
            let mut available = 0u64;
            let mut immature = 0u64;
            let mut reserved = 0u64;
            for owned in notes {
                let total = if owned.index.is_none() {
                    &mut immature
                } else if reservation
                    .as_ref()
                    .is_some_and(|tx| tx.statement.nullifiers.contains(&owned.nullifier))
                {
                    &mut reserved
                } else {
                    &mut available
                };
                *total = total
                    .checked_add(owned.note.value)
                    .ok_or("balance overflow")?;
            }
            println!(
                "{}",
                serde_json::json!({"height":state.height,"available_atoms":available,"immature_atoms":immature,"reserved_atoms":reserved})
            );
        }
        "send" => return send(args),
        "pending-export" | "abandon" => {
            let wallet = fs::canonicalize(path(args, "--wallet")?).map_err(error)?;
            let _lock = wallet_lock(&wallet)?;
            let password = password(args)?;
            let (_, profile) = open_wallet(&wallet, &password)?;
            if command == "pending-export" {
                let tx = pending(&wallet, &password, profile)?.ok_or("no pending payment")?;
                write_new(&path(args, "--out")?, &tx.encode().map_err(error)?)?;
                println!(
                    "{}",
                    serde_json::json!({"txid":hex::encode(tx.txid()),"action":command})
                );
            } else {
                // Explicit abandonment also releases a partially written
                // reservation after an I/O failure. The wallet is untouched.
                fs::remove_file(pending_path(&wallet)).map_err(error)?;
                println!(
                    "{}",
                    serde_json::json!({"action":command,"note":"An exported payment can still be mined until expiry or until one of its inputs is spent."})
                );
            }
        }
        "mine" => {
            let (db, profile) = open_db(&path(args, "--db")?, network_option(args)?)?;
            let to = recipient(args, profile)?;
            let txs = option(args, "--tx")
                .map(|p| {
                    read_bounded(Path::new(p), MAX_TRANSACTION_BYTES)
                        .and_then(|b| Transaction::decode(&b).map_err(error))
                })
                .transpose()?
                .into_iter()
                .collect();
            if let Some(out) = option(args, "--out") {
                if Path::new(out).exists() {
                    return Err("output already exists".into());
                }
            }
            let block = stark::mine(
                &db,
                profile,
                &tip(&db, profile)?,
                &to,
                txs,
                super::now_secs(),
            )?;
            let result = apply_block(&db, profile.chain_id, &block).map_err(error)?;
            if let Some(out) = option(args, "--out") {
                write_new(Path::new(out), &serde_json::to_vec(&block).map_err(error)?).map_err(
                    |e| {
                        format!(
                            "block {} committed at height {}, but export failed: {e}",
                            result.hash, result.height
                        )
                    },
                )?;
            }
            println!(
                "{}",
                serde_json::json!({"height":result.height,"hash":result.hash,"chain_id":profile.chain_id})
            );
        }
        "genesis" => {
            let block = mainnet_genesis(args)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "chain_id": Profile::MAINNET.chain_id,
                    "height": block.header.block_height,
                    "hash": block.header.hash,
                    "timestamp": block.header.timestamp,
                    "premine_atoms": stark::protocol::ledger::PREMINE,
                    "to": required(args, "--to")?.trim(),
                    "out": required(args, "--out")?,
                    "next": "Fix this hash in economics::QUANTIC_PQ_MAINNET_GENESIS and set the mainnet manifest to active (scripts/mainnet-genesis.py does both), build, import the block on a fresh --db with the new binary, then sign and publish."
                }))
                .map_err(error)?
            );
        }
        "import-block" => {
            let (db, profile) = open_db(&path(args, "--db")?, network_option(args)?)?;
            let bytes = read_bounded(&path(args, "--in")?, MAX_BLOCK_JSON_BYTES)?;
            let block: Block = serde_json::from_slice(&bytes).map_err(error)?;
            // Same ingress as gossip/mining: header, PoW, body, STARKs and fork choice.
            match apply_block(&db, profile.chain_id, &block) {
                Ok(result) => println!(
                    "{}",
                    serde_json::json!({"height":result.height,"hash":result.hash,"canonical":true})
                ),
                Err(crate::state::chain::ChainError::SideBranchNotHeavier { .. }) => {
                    println!(
                        "{}",
                        serde_json::json!({"height":block.header.block_height,"hash":block.header.hash,"canonical":false,"stored":true})
                    );
                }
                Err(crate::state::chain::ChainError::BlockAlreadyKnown(_)) => {
                    println!(
                        "{}",
                        serde_json::json!({"hash":block.header.hash,"already_known":true})
                    );
                }
                Err(e) => return Err(error(e)),
            }
        }
        "export-block" => {
            let (db, _) = open_db(&path(args, "--db")?, network_option(args)?)?;
            let block = db
                .get_canonical_block_by_height(integer(args, "--height")?)
                .map_err(error)?
                .ok_or("unknown height")?;
            write_new(
                &path(args, "--out")?,
                &serde_json::to_vec(&block).map_err(error)?,
            )?;
        }
        "status" => {
            let (db, profile) = open_db(&path(args, "--db")?, network_option(args)?)?;
            let parent = tip(&db, profile)?;
            let branch = stark::branch(&db, profile, &parent)?;
            let state = branch.state();
            println!(
                "{}",
                serde_json::json!({"chain_id":profile.chain_id,"height":state.height,"hash":parent.header.hash,"issued_atoms":state.issued,"notes":state.notes})
            );
        }
        _ => {
            return Err(format!(
                "unknown STARK command '{command}'; use quantic-pq help"
            ))
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Profile = Profile::REGTEST;
    const CHAIN: &str = P.chain_id;

    /// ZQ-03: a file is replaced whole, over what a cut left beside it, and
    /// nothing is left beside it afterwards.
    #[test]
    fn a_file_is_replaced_whole_over_what_a_cut_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        let beside = dir.path().join("state.new");
        replace_file(&path, b"first", ".new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        // A cut while writing the next one left part of it beside.
        fs::write(&beside, b"sec").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first", "the file stays whole");
        replace_file(&path, b"second", ".new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert!(!beside.exists());
        // In a folder that is not there: an error, and nothing written.
        let nowhere = dir.path().join("file-not-folder");
        fs::write(&nowhere, b"x").unwrap();
        assert!(replace_file(&nowhere.join("state"), b"third", ".new").is_err());
    }

    /// The phrase on stdin restores the same wallet on one line or on
    /// several, as pasted from a grid of words (docs/MAINNET-VECTORES.md),
    /// and reads no further than the phrase.
    #[test]
    fn the_phrase_on_stdin_may_come_on_several_lines() {
        use super::super::stark::protocol::{vectors::MAINNET, wallet::normalize_phrase};
        use std::io::Cursor;
        let read = |text: &str| read_phrase(&mut Cursor::new(text.as_bytes().to_vec()));
        for vector in &MAINNET {
            let words: Vec<&str> = vector.phrase.split(' ').collect();
            let rows: Vec<String> = words.chunks(3).map(|row| row.join(" ")).collect();
            for typed in [
                format!("{}\n", vector.phrase),
                vector.phrase.to_string(),
                format!("{}\n", words.join("\n")),
                format!("{}\r\n", rows.join("\r\n").to_uppercase()),
                format!("\n\n  {}\t\n", words.join("\t ")),
            ] {
                let phrase = read(&typed).unwrap();
                assert_eq!(*normalize_phrase(&phrase), vector.phrase, "{typed:?}");
                let mnemonic = Mnemonic::parse_in_normalized(Language::English, &normalize_phrase(&phrase)).unwrap();
                assert_eq!(mnemonic.to_entropy(), vector.entropy, "{typed:?}");
            }
            // After the password, and nothing read past the 24th word.
            let mut input = Cursor::new(format!("a password\n{}\nnext line\n", rows.join("\n")).into_bytes());
            let mut password = String::new();
            input.read_line(&mut password).unwrap();
            assert_eq!(*normalize_phrase(&read_phrase(&mut input).unwrap()), vector.phrase);
            let mut rest = String::new();
            input.read_to_string(&mut rest).unwrap();
            assert_eq!(rest, "next line\n");
        }
        // A short phrase ends at a blank line; it is refused afterwards, as before.
        let mut input = Cursor::new(b"abandon abandon\nabandon\n\nnext\n".to_vec());
        assert_eq!(*normalize_phrase(&read_phrase(&mut input).unwrap()), "abandon abandon abandon");
        let mut rest = String::new();
        input.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "next\n");
        assert_eq!(read("").unwrap_err(), "recovery phrase cannot be empty");
        assert_eq!(read("\n \n\t\n").unwrap_err(), "recovery phrase cannot be empty");
        assert_eq!(read(&format!("{}\n", "a".repeat(5000))).unwrap_err(), "recovery phrase is too long");
        assert_eq!(read(&format!("{}\n", "\n".repeat(5000))).unwrap_err(), "recovery phrase is too long");
        assert_eq!(read(&"a ".repeat(3000)).unwrap_err(), "recovery phrase is too long");
    }

    #[test]
    fn wallet_sidecar_lock_allows_decryption_and_excludes_other_writers() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = dir.path().join("alice.json");
        let expected = create_wallet(&wallet, P, &[19; 32], "temporary lock test").unwrap();
        let original = fs::read(&wallet).unwrap();
        let subdir = dir.path().join("alias");
        fs::create_dir(&subdir).unwrap();
        let alias = subdir.join("..").join("alice.json");
        let sidecar = wallet_lock_path(&wallet).unwrap();
        assert_eq!(wallet_lock_path(&alias).unwrap(), sidecar);
        // Existing contents must survive every lock acquisition; do not
        // truncate or unlink a lock inode shared with another process.
        fs::write(&sidecar, b"persistent lock file").unwrap();
        let held = wallet_lock(&alias).unwrap();
        assert_eq!(
            open_wallet(&wallet, "temporary lock test")
                .unwrap()
                .0
                .address()
                .encode()
                .unwrap(),
            expected
        );
        let competing = OpenOptions::new()
            .read(true)
            .write(true)
            .open(wallet_lock_path(&alias).unwrap())
            .unwrap();
        assert!(fs4::FileExt::try_lock_exclusive(&competing).is_err());
        drop(held);
        fs4::FileExt::try_lock_exclusive(&competing).unwrap();
        drop(competing);
        assert_eq!(fs::read(&sidecar).unwrap(), b"persistent lock file");
        assert_eq!(fs::read(&wallet).unwrap(), original);
        #[cfg(unix)]
        {
            let link = dir.path().join("linked-wallet.json");
            std::os::unix::fs::symlink(&wallet, &link).unwrap();
            assert_eq!(wallet_lock_path(&link).unwrap(), sidecar);
            assert_eq!(
                pending_path(&fs::canonicalize(&link).unwrap()),
                pending_path(&fs::canonicalize(&wallet).unwrap())
            );
        }
    }

    #[test]
    fn encrypted_wallet_refuses_overwrite_wrong_password_and_legacy_format() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = dir.path().join("alice.json");
        let address = create_wallet(&wallet, P, &[9; 32], "test password").unwrap();
        assert_eq!(
            open_wallet(&wallet, "test password")
                .unwrap()
                .0
                .address()
                .encode()
                .unwrap(),
            address
        );
        assert!(open_wallet(&wallet, "wrong").is_err());
        assert!(create_wallet(&wallet, P, &[8; 32], "different").is_err());
        let (mut file, _) = read_wallet(&wallet).unwrap();
        file.encrypted_seed_hex = hex::encode([0; 32]);
        fs::write(&wallet, serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(open_wallet(&wallet, "test password").is_err());
    }
    #[test]
    fn database_marker_keeps_existing_databases_separate() {
        let dir = tempfile::tempdir().unwrap();
        let v2 = dir.path().join("v2");
        let (db, profile) = open_db(&v2, None).unwrap();
        assert_eq!(profile, P);
        drop(db);
        assert!(open_db(&v2, None).is_ok());
        assert!(open_db(&v2, Some(P)).is_ok());
        let err = open_db(&v2, Some(Profile::TESTNET)).err().unwrap();
        assert!(err.contains("belongs to zoka-quantic-regtest-v3"), "{err}");
        let testnet = dir.path().join("testnet");
        let (db, profile) = open_db(&testnet, Some(Profile::TESTNET)).unwrap();
        assert_eq!(profile, Profile::TESTNET);
        drop(db);
        assert_eq!(open_db(&testnet, None).unwrap().1, Profile::TESTNET);
        assert!(open_db(&testnet, Some(P)).is_err());
        let foreign = dir.path().join("foreign");
        let db = RocksDbStorage::new(&foreign).unwrap();
        drop(db);
        assert!(open_db(&foreign, None).is_err());
    }

    #[test]
    fn a_wallet_records_its_chain_and_address_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = dir.path().join("miner.json");
        let address = create_wallet(&wallet, Profile::TESTNET, &[3; 32], "test password").unwrap();
        assert!(address.starts_with("zqtest2"), "{address}");
        let (account, profile) = open_wallet(&wallet, "test password").unwrap();
        assert_eq!(profile, Profile::TESTNET);
        assert_eq!(account.network, 2);
        let local = dir.path().join("local.json");
        let address = create_wallet(&local, P, &[3; 32], "test password").unwrap();
        assert!(address.starts_with("zqregtest2"), "{address}");
        let args = |values: &[&str]| values.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(network_option(&args(&["--network", "testnet"])).unwrap(), Some(Profile::TESTNET));
        assert_eq!(network_option(&args(&[])).unwrap(), None);
        assert_eq!(network_option(&args(&["--network", "mainnet"])).unwrap(), Some(Profile::MAINNET));
        assert!(network_option(&args(&["--network", "zenith"])).is_err());
        // The mainnet genesis command: only for the mainnet, only before its
        // genesis is fixed, only on a new database, only to a mainnet address.
        let genesis_args = |network: &str, to: &str| {
            args(&[
                "genesis",
                "--db",
                dir.path().join("genesis-db").to_str().unwrap(),
                "--network",
                network,
                "--to",
                to,
                "--out",
                dir.path().join("genesis.json").to_str().unwrap(),
            ])
        };
        let refused = mainnet_genesis(&genesis_args("testnet", &address)).err().unwrap();
        assert!(refused.contains("only for --network mainnet"), "{refused}");
        if Profile::MAINNET.genesis.is_none() {
            let refused = mainnet_genesis(&genesis_args("mainnet", &address)).err().unwrap();
            assert!(!refused.contains("only for"), "{refused}");
            assert!(!dir.path().join("genesis.json").exists());
        }
        // `--to` takes a full address; a short one is named as such.
        let full = Address::decode(&address, P.network).unwrap();
        assert_eq!(recipient(&args(&["--to", &address]), P).unwrap(), full);
        let short = full.short().unwrap();
        let refused = recipient(&args(&["--to", &short]), P).err().unwrap();
        assert!(refused.contains("is a short address"), "{refused}");
        assert!(recipient(&args(&["--to", "zqregtest2abc"]), P).is_err());
        let coded = IntegratedAddress::new(full.short_address().unwrap(), 5).encode();
        let refused = recipient(&args(&["--to", &coded]), P).err().unwrap();
        assert!(refused.contains("customer code"), "{refused}");
        let refused = recipient(&args(&["--to", "zqtest2abc"]), P).err().unwrap();
        assert!(refused.contains("start with zqregtest2"), "{refused}");
    }

    #[test]
    fn wallet_scan_finds_private_change_and_honors_pending_payment() {
        use stark::protocol::ledger::{ATOMS, PREMINE};
        let dir = tempfile::tempdir().unwrap();
        let wallet = dir.path().join("alice.json");
        create_wallet(&wallet, P, &[1; 32], "test password").unwrap();
        let (alice, _) = open_wallet(&wallet, "test password").unwrap();
        let bob = Account::from_seed(&[2; 32], 3, 0).unwrap();
        let (db, _) = open_db(&dir.path().join("chain"), None).unwrap();
        let genesis = stark::mine(
            &db,
            P,
            &tip(&db, P).unwrap(),
            &alice.address(),
            vec![],
            1_700_000_000,
        )
        .unwrap();
        apply_block(&db, CHAIN, &genesis).unwrap();
        let initial = scan(&db, P, &alice).unwrap();
        assert_eq!(initial.notes.len(), 1);
        assert_eq!(initial.notes[0].note.value, PREMINE);
        assert_eq!(initial.notes[0].index, Some(0));
        assert!(scan(&db, P, &bob).unwrap().notes.is_empty());
        let tx = transaction::transfer(
            &alice,
            initial.state.tree.root(),
            vec![Input {
                key: alice.spend.clone(),
                note: initial.notes[0].note.clone(),
                path: initial.state.tree.path(0).unwrap(),
            }],
            vec![
                Payment::new(bob.address(), ATOMS),
                Payment::new(alice.address(), PREMINE - ATOMS - 200),
            ],
            200,
            stark::protocol::ledger::proof_version_for(P.network, 2),
        )
        .unwrap();
        let encrypted =
            crate::wallet::storage::encrypt_data(&tx.encode().unwrap(), "test password").unwrap();
        write_new(&pending_path(&wallet), &encrypted).unwrap();
        let restored = pending(&wallet, "test password", P).unwrap().unwrap();
        assert_eq!(restored.txid(), tx.txid());
        assert!(live_pending(&restored, &initial.state));
        assert!(pending(&wallet, "wrong password", P).is_err());
        let paid = stark::mine(&db, P, &genesis, &bob.address(), vec![tx], 1_700_000_120).unwrap();
        apply_block(&db, CHAIN, &paid).unwrap();
        let after = scan(&db, P, &alice).unwrap();
        assert!(!live_pending(&restored, &after.state));
        assert_eq!(after.notes.len(), 1);
        assert_eq!(after.notes[0].note.value, PREMINE - ATOMS - 200);
        let received = scan(&db, P, &bob).unwrap();
        assert_eq!(
            received
                .notes
                .iter()
                .filter(|n| n.index.is_some())
                .map(|n| n.note.value)
                .sum::<u64>(),
            ATOMS
        );
        assert_eq!(
            received
                .notes
                .iter()
                .filter(|n| n.index.is_none())
                .map(|n| n.note.value)
                .sum::<u64>(),
            12 * ATOMS + 200
        );
    }

    /// A wallet copied from testnet v2 keeps the pending file of its last
    /// payment. Its bytes are no transaction of this protocol: the balance
    /// must not fail on it (it did on the faucet and on ZSilent, 12/11/2026).
    #[test]
    fn a_pending_payment_of_an_earlier_protocol_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = dir.path().join("alice.json");
        create_wallet(&wallet, P, &[4; 32], "test password").unwrap();
        let old = crate::wallet::storage::encrypt_data(b"a v2 payment", "test password").unwrap();
        write_new(&pending_path(&wallet), &old).unwrap();
        // The wrong password still fails: the file may be someone else's.
        assert!(pending(&wallet, "wrong password", P).is_err());
        assert!(pending_path(&wallet).exists());
        assert!(pending(&wallet, "test password", P).unwrap().is_none());
        assert!(!pending_path(&wallet).exists());
        let mut stale = pending_path(&wallet).into_os_string();
        stale.push(".stale");
        assert_eq!(fs::read(PathBuf::from(stale)).unwrap(), old);
        // With it aside the wallet can reserve a new payment.
        write_new(&pending_path(&wallet), &old).unwrap();
        assert!(pending(&wallet, "test password", P).unwrap().is_none());
    }
}
