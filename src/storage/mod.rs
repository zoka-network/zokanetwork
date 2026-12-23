use crate::types::{AccountState, Block, BlockHeader, State, StorageError, Transaction};
use rocksdb::{DBCompressionType, IteratorMode, Options, WriteBatch, WriteOptions, DB};
use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

const PENDING_PRIVATE_TX_PREFIX: &str = "mempool:private:pending:";
const PENDING_PRIVATE_TX_COUNT_KEY: &str = "mempool:private:count";
/// Global on-chain index of spent private-tx nullifiers. One key per
/// nullifier (`nullifier:spent:<hex>` -> block height), so a spent check is
/// an O(1) point lookup. This is the canonical double-spend guard consulted
/// during block application.
const SPENT_NULLIFIER_PREFIX: &str = "nullifier:spent:";
/// Block bodies by hash, in either [`BlockFormat`].
const BLOCK_PREFIX: &str = "block:";
/// A block's header on its own, as JSON, next to its body: what the tip, the
/// difficulty and the Stratum read, without the ~12 MB of a full block.
const BLOCK_HEADER_PREFIX: &str = "block_header:";
/// The first bytes of a block body stored in [`BlockFormat::Binary`]. A JSON
/// body starts with `{`, so the first byte tells the two apart.
const BINARY_BLOCK_MAGIC: &[u8; 4] = b"\0ZB1";
/// Set once every stored body is binary, so later starts skip the pass that
/// converts the bodies an older node left as JSON.
const BLOCKS_FORMAT_KEY: &str = "storage:blocks-format";
const BLOCKS_FORMAT_BINARY: &[u8] = b"binary-1";

/// How a block body is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockFormat {
    /// Up to 5.4.0: the block's JSON, each Quantic transaction in hex. Twice
    /// the bytes of the transactions, and parsing a full block (~24 MB) kept
    /// a core busy for a fraction of a second each time it was read.
    Json,
    /// From 5.4.1: [`BINARY_BLOCK_MAGIC`], then the block without its Quantic
    /// transactions as JSON (a `u32` length first), then the transactions as
    /// raw bytes (a `u32` count, then a `u32` length and the bytes of each).
    /// Lengths are little-endian. The header also goes apart, under
    /// [`BLOCK_HEADER_PREFIX`].
    Binary,
}

/// The stored form of `block` in `format`.
pub fn encode_block_body(block: &Block, format: BlockFormat) -> Result<Vec<u8>, StorageError> {
    let json = |block: &Block| {
        serde_json::to_vec(block).map_err(|e| StorageError::SerializationError(e.to_string()))
    };
    if format == BlockFormat::Json {
        return json(block);
    }
    // Every field but the Quantic transactions, which are left out of the
    // JSON when empty. Built field by field so a new field of `Block` cannot
    // be forgotten here.
    let rest = json(&Block {
        header: block.header.clone(),
        transactions: block.transactions.clone(),
        private_tx_hashes: block.private_tx_hashes.clone(),
        private_tx_bodies: block.private_tx_bodies.clone(),
        private_nullifiers: block.private_nullifiers.clone(),
        private_fee_claims: block.private_fee_claims.clone(),
        private_coinbase: block.private_coinbase.clone(),
        quantic_transactions: Vec::new(),
    })?;
    let transactions: usize = block
        .quantic_transactions
        .iter()
        .map(|tx| 4 + tx.len())
        .sum();
    let mut out = Vec::with_capacity(BINARY_BLOCK_MAGIC.len() + 8 + rest.len() + transactions);
    out.extend_from_slice(BINARY_BLOCK_MAGIC);
    push_length(&mut out, rest.len())?;
    out.extend_from_slice(&rest);
    push_length(&mut out, block.quantic_transactions.len())?;
    for tx in &block.quantic_transactions {
        push_length(&mut out, tx.len())?;
        out.extend_from_slice(tx);
    }
    Ok(out)
}

fn push_length(out: &mut Vec<u8>, length: usize) -> Result<(), StorageError> {
    let length = u32::try_from(length)
        .map_err(|_| StorageError::SerializationError("block part over 4 GiB".into()))?;
    out.extend_from_slice(&length.to_le_bytes());
    Ok(())
}

/// The block a stored body holds, in either [`BlockFormat`].
pub fn decode_block_body(bytes: &[u8]) -> Result<Block, StorageError> {
    let Some(rest) = bytes.strip_prefix(BINARY_BLOCK_MAGIC.as_slice()) else {
        return serde_json::from_slice(bytes)
            .map_err(|e| StorageError::SerializationError(e.to_string()));
    };
    let mut reader = BodyReader(rest);
    let length = reader.length()?;
    let mut block: Block = serde_json::from_slice(reader.take(length)?)
        .map_err(|e| StorageError::SerializationError(e.to_string()))?;
    if !block.quantic_transactions.is_empty() {
        return Err(corrupt_body("transactions in its JSON part"));
    }
    let count = reader.length()?;
    // Each transaction takes at least its length: a corrupt count cannot
    // reserve more than the bytes that are left.
    if count > reader.0.len() / 4 {
        return Err(corrupt_body("transaction count"));
    }
    let mut transactions = Vec::with_capacity(count);
    for _ in 0..count {
        let length = reader.length()?;
        transactions.push(reader.take(length)?.to_vec());
    }
    if !reader.0.is_empty() {
        return Err(corrupt_body("bytes after its last transaction"));
    }
    block.quantic_transactions = transactions;
    Ok(block)
}

/// The format a stored body is in.
fn body_format(bytes: &[u8]) -> BlockFormat {
    if bytes.starts_with(BINARY_BLOCK_MAGIC) {
        BlockFormat::Binary
    } else {
        BlockFormat::Json
    }
}

fn corrupt_body(what: &str) -> StorageError {
    StorageError::SerializationError(format!("corrupt stored block: {what}"))
}

struct BodyReader<'a>(&'a [u8]);

impl<'a> BodyReader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], StorageError> {
        if self.0.len() < length {
            return Err(corrupt_body("truncated"));
        }
        let (head, tail) = self.0.split_at(length);
        self.0 = tail;
        Ok(head)
    }

    fn length(&mut self) -> Result<usize, StorageError> {
        let bytes: [u8; 4] = self.take(4)?.try_into().expect("four bytes");
        Ok(u32::from_le_bytes(bytes) as usize)
    }
}

/// Puts `block`'s body and its header apart in `batch`.
fn put_block(batch: &mut WriteBatch, block: &Block) -> Result<(), StorageError> {
    let hash = &block.header.hash;
    batch.put(
        format!("{BLOCK_PREFIX}{hash}"),
        encode_block_body(block, BlockFormat::Binary)?,
    );
    batch.put(
        format!("{BLOCK_HEADER_PREFIX}{hash}"),
        serde_json::to_vec(&block.header)
            .map_err(|e| StorageError::SerializationError(e.to_string()))?,
    );
    Ok(())
}

/// The head a validated block becomes when it extends the canonical tip
/// ([`RocksDbStorage::store_block_atomically`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewTip {
    pub total_supply_emitted: u64,
    pub cumulative_work: u128,
    pub difficulty_bits: u32,
}

/// What one turn of [`RocksDbStorage::rewrite_block_bodies`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RewriteTurn {
    /// Bodies it read.
    pub read: u64,
    /// Of those, the ones it rewrote: the rest were in the format already.
    pub rewritten: u64,
    /// The key to go on after, or None once past the last body.
    pub next: Option<String>,
}

/// Storage trait defining the interface for blockchain persistence
pub trait StorageBackend: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError>;
    fn put(&self, key: &str, value: Vec<u8>) -> Result<(), StorageError>;
    fn delete(&self, key: &str) -> Result<(), StorageError>;
    fn exists(&self, key: &str) -> Result<bool, StorageError>;
}

/// RocksDB-based implementation of storage backend
pub struct RocksDbStorage {
    db: Arc<DB>,
}

static ROCKSDB_HANDLES: OnceLock<Mutex<HashMap<PathBuf, Weak<DB>>>> = OnceLock::new();

fn normalize_db_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };

    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

impl RocksDbStorage {
    /// Initialize RocksDB storage at the specified path
    pub fn new(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = normalize_db_path(path.as_ref());
        let handles = ROCKSDB_HANDLES.get_or_init(|| Mutex::new(HashMap::new()));
        let mut handles = handles.lock().map_err(|e| {
            StorageError::DatabaseError(format!("rocksdb handle cache poisoned: {e}"))
        })?;
        if let Some(db) = handles.get(&path).and_then(Weak::upgrade) {
            return Ok(RocksDbStorage { db });
        }

        let mut opts = Options::default();
        opts.create_if_missing(true);
        // Every open rotates RocksDB's info LOG into a LOG.old.* file, and the
        // default keeps 1000 of them. Wallet commands open their mirror on
        // each call (ZSilent several times a minute), so keep only a few.
        opts.set_keep_log_file_num(5);
        // The settled data (most of a node's disk) is compressed with zstd;
        // the levels a new block goes through keep RocksDB's faster default.
        // STARK proofs are close to random, so blocks shrink only ~7 %; the
        // rest of the database more. Files written before keep their own
        // compression, which RocksDB reads either way.
        opts.set_bottommost_compression_type(DBCompressionType::Zstd);

        let db = Arc::new(
            DB::open(&opts, &path).map_err(|e| StorageError::DatabaseError(e.to_string()))?,
        );
        handles.insert(path, Arc::downgrade(&db));

        Ok(RocksDbStorage { db })
    }

    /// Get raw bytes from storage
    pub fn get_raw(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.db
            .get(key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Put raw bytes to storage
    pub fn put_raw(&self, key: &str, value: Vec<u8>) -> Result<(), StorageError> {
        self.db
            .put(key.as_bytes(), &value)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Commit related records atomically and sync the WAL before returning.
    /// Checkpoint promises must survive a power loss before signatures leave
    /// the process; ordinary asynchronous puts do not provide that guarantee.
    pub(crate) fn write_durable_raw_batch(
        &self,
        writes: &[(&str, &[u8])],
        deletes: &[&str],
    ) -> Result<(), StorageError> {
        let mut batch = WriteBatch::default();
        for (key, value) in writes {
            batch.put(key.as_bytes(), value);
        }
        for key in deletes {
            batch.delete(key.as_bytes());
        }
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db
            .write_opt(batch, &options)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Commit related raw records atomically, without waiting for the disk:
    /// a crash loses the batch whole or keeps it whole.
    pub(crate) fn write_raw_batch(
        &self,
        writes: &[(&str, &[u8])],
        deletes: &[&str],
    ) -> Result<(), StorageError> {
        let mut batch = WriteBatch::default();
        for (key, value) in writes {
            batch.put(key.as_bytes(), value);
        }
        for key in deletes {
            batch.delete(key.as_bytes());
        }
        self.db
            .write(batch)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Up to `limit` raw entries whose key starts with `prefix`, in key order,
    /// beginning after `after` (a full key) when given: a large set is read
    /// page by page instead of at once.
    pub(crate) fn raw_with_prefix(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, Vec<u8>)>, StorageError> {
        let start = after.unwrap_or(prefix);
        let mut out = Vec::new();
        for item in self.db.iterator(IteratorMode::From(
            start.as_bytes(),
            rocksdb::Direction::Forward,
        )) {
            let (key, value) = item.map_err(|e| StorageError::DatabaseError(e.to_string()))?;
            if !key.starts_with(prefix.as_bytes()) || out.len() >= limit {
                break;
            }
            if after.is_some_and(|after| key.as_ref() == after.as_bytes()) {
                continue;
            }
            let key = String::from_utf8(key.to_vec()).map_err(|_| {
                StorageError::SerializationError("Invalid UTF-8 in a raw key".to_string())
            })?;
            out.push((key, value.to_vec()));
        }
        Ok(out)
    }

    /// Save a block to storage
    pub fn save_block(&self, block: &Block) -> Result<(), StorageError> {
        self.save_block_body(block)?;
        self.set_block_hash_at_height(block.header.block_height, &block.header.hash)?;
        Ok(())
    }

    /// Store a validated block in one RocksDB batch: its body and header,
    /// `records` (what the chain and the ledger keep for it: its metadata and
    /// its state record) and, with `tip`, everything that makes it the
    /// canonical tip: its height index, its nullifiers in the spent index and
    /// the head. A crash, a kill or a power cut keeps all of it or none, so a
    /// restarted node never finds the block known without the metadata its
    /// child needs, nor nullifiers spent by a block that is not on the chain.
    pub(crate) fn store_block_atomically(
        &self,
        block: &Block,
        records: &[(String, Vec<u8>)],
        tip: Option<NewTip>,
    ) -> Result<(), StorageError> {
        let mut batch = WriteBatch::default();
        for (key, value) in records {
            batch.put(key.as_bytes(), value);
        }
        put_block(&mut batch, block)?;
        if let Some(tip) = tip {
            let height = block.header.block_height;
            let hash = block.header.hash.as_bytes();
            batch.put(format!("chain:block_height:{height}").as_bytes(), hash);
            for nullifier in &block.private_nullifiers {
                let nullifier = nullifier.trim();
                if !nullifier.is_empty() {
                    let key = format!("{SPENT_NULLIFIER_PREFIX}{nullifier}");
                    batch.put(key.as_bytes(), height.to_le_bytes());
                }
            }
            batch.put("chain:height".as_bytes(), height.to_string().as_bytes());
            batch.put("chain:last_hash".as_bytes(), hash);
            batch.put(
                "chain:total_supply_emitted".as_bytes(),
                tip.total_supply_emitted.to_string().as_bytes(),
            );
            batch.put(
                "chain:cumulative_work".as_bytes(),
                tip.cumulative_work.to_string().as_bytes(),
            );
            batch.put(
                "chain:current_difficulty_bits".as_bytes(),
                tip.difficulty_bits.to_string().as_bytes(),
            );
        }
        self.db
            .write(batch)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Save only the block body by hash. This is used for side branches:
    /// a block can be known without becoming canonical at its height.
    pub fn save_block_body(&self, block: &Block) -> Result<(), StorageError> {
        let mut batch = WriteBatch::default();
        put_block(&mut batch, block)?;
        self.db
            .write(batch)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// The header of a stored block, without reading its body. A block an
    /// older node stored has no header apart until it is converted
    /// ([`Self::rewrite_block_bodies`]): then it comes from the body.
    pub fn get_block_header(&self, hash: &str) -> Result<Option<BlockHeader>, StorageError> {
        if let Some(bytes) = self.get_raw(&format!("{BLOCK_HEADER_PREFIX}{hash}"))? {
            return serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| StorageError::SerializationError(e.to_string()));
        }
        Ok(self.get_block(hash)?.map(|block| block.header))
    }

    /// The header of the canonical block at `height` (see
    /// [`Self::get_block_header`]).
    pub fn get_canonical_block_header_by_height(
        &self,
        height: u64,
    ) -> Result<Option<BlockHeader>, StorageError> {
        let Some(hash) = self.get_canonical_block_hash_at_height(height)? else {
            return Ok(None);
        };
        self.get_block_header(&hash)
    }

    /// Rewrites in `format` up to `limit` stored bodies after the body key
    /// `after` (from the first when None), or fewer once about `budget` bytes
    /// were read, and puts the header apart of each one it reads. Bodies in
    /// `format` already are left as they are. The caller keeps every other
    /// writer of blocks out meanwhile (the node's gate): a body deleted
    /// between the read and the write would come back.
    pub fn rewrite_block_bodies(
        &self,
        format: BlockFormat,
        after: Option<&str>,
        limit: usize,
        budget: usize,
    ) -> Result<RewriteTurn, StorageError> {
        let start = after.unwrap_or(BLOCK_PREFIX);
        let iter = self.db.iterator(IteratorMode::From(
            start.as_bytes(),
            rocksdb::Direction::Forward,
        ));
        let mut batch = WriteBatch::default();
        let mut turn = RewriteTurn::default();
        let mut bytes = 0usize;
        let mut past_last = true;
        for item in iter {
            let (key, value) = item.map_err(|e| StorageError::DatabaseError(e.to_string()))?;
            if !key.starts_with(BLOCK_PREFIX.as_bytes()) {
                break;
            }
            if after.is_some_and(|after| key.as_ref() == after.as_bytes()) {
                continue;
            }
            if turn.read > 0 && (turn.read as usize >= limit || bytes >= budget) {
                past_last = false;
                break;
            }
            let key = String::from_utf8(key.to_vec()).map_err(|_| {
                StorageError::SerializationError("Invalid UTF-8 in a block key".to_string())
            })?;
            turn.read += 1;
            bytes = bytes.saturating_add(value.len());
            let current = body_format(&value);
            let needs_header = format == BlockFormat::Binary && current == BlockFormat::Json;
            if current != format || needs_header {
                let block = decode_block_body(&value)?;
                if block.header.hash != key[BLOCK_PREFIX.len()..] {
                    return Err(corrupt_body("stored under another hash"));
                }
                if current != format {
                    batch.put(key.as_bytes(), encode_block_body(&block, format)?);
                    turn.rewritten += 1;
                }
                if needs_header {
                    batch.put(
                        format!("{BLOCK_HEADER_PREFIX}{}", block.header.hash),
                        serde_json::to_vec(&block.header)
                            .map_err(|e| StorageError::SerializationError(e.to_string()))?,
                    );
                }
            }
            turn.next = Some(key);
        }
        if past_last {
            turn.next = None;
        }
        self.db
            .write(batch)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))?;
        Ok(turn)
    }

    /// Whether every stored body was found binary by a full pass of
    /// [`Self::rewrite_block_bodies`] ([`Self::set_blocks_binary`]).
    pub fn blocks_binary(&self) -> Result<bool, StorageError> {
        Ok(self.get_raw(BLOCKS_FORMAT_KEY)?.as_deref() == Some(BLOCKS_FORMAT_BINARY))
    }

    /// Records that every stored body is binary (`true`), or that some may
    /// be JSON again (`false`, after converting them back for an older node).
    pub fn set_blocks_binary(&self, binary: bool) -> Result<(), StorageError> {
        if binary {
            self.put_raw(BLOCKS_FORMAT_KEY, BLOCKS_FORMAT_BINARY.to_vec())
        } else {
            self.delete_raw(BLOCKS_FORMAT_KEY)
        }
    }

    /// Lets RocksDB drop now the space of the bodies a conversion replaced,
    /// instead of in its own time.
    pub fn compact_block_bodies(&self) {
        self.db
            .compact_range(Some(BLOCK_PREFIX.as_bytes()), Some(b"block;".as_slice()));
    }

    /// Set the canonical block hash for a height.
    pub fn set_block_hash_at_height(&self, height: u64, hash: &str) -> Result<(), StorageError> {
        let height_key = format!("chain:block_height:{}", height);
        self.put_raw(&height_key, hash.as_bytes().to_vec())
    }

    /// Return the canonical block hash for a height, if the direct
    /// height index exists. This deliberately does not scan block bodies:
    /// side-branch bodies may exist at the same height but are not
    /// canonical unless the height index points at them.
    pub fn get_canonical_block_hash_at_height(
        &self,
        height: u64,
    ) -> Result<Option<String>, StorageError> {
        let height_key = format!("chain:block_height:{}", height);
        let Some(hash_raw) = self.get_raw(&height_key)? else {
            return Ok(None);
        };
        let hash = String::from_utf8(hash_raw)
            .map_err(|_| StorageError::SerializationError("Invalid UTF-8".to_string()))?;
        Ok(Some(hash))
    }

    /// Retrieve the canonical block body for a height using only the
    /// direct height index.
    pub fn get_canonical_block_by_height(
        &self,
        height: u64,
    ) -> Result<Option<Block>, StorageError> {
        let Some(hash) = self.get_canonical_block_hash_at_height(height)? else {
            return Ok(None);
        };
        self.get_block(&hash)
    }

    /// Remove the canonical height index entry. Used when a reorg selects
    /// a shorter but heavier chain.
    pub fn delete_block_hash_at_height(&self, height: u64) -> Result<(), StorageError> {
        let height_key = format!("chain:block_height:{}", height);
        self.db
            .delete(height_key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Delete a block body by hash. Used by the pruner when a block is
    /// older than the retention window. Caller is responsible for
    /// removing height-index and per-block metadata too — see
    /// `state::chain::prune_below_head`.
    pub fn delete_block_body(&self, hash: &str) -> Result<(), StorageError> {
        let mut batch = WriteBatch::default();
        batch.delete(format!("{BLOCK_PREFIX}{hash}"));
        batch.delete(format!("{BLOCK_HEADER_PREFIX}{hash}"));
        self.db
            .write(batch)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Delete an arbitrary key from storage. Used by the pruner to
    /// remove `chain:block_meta:<hash>` entries.
    pub fn delete_raw(&self, key: &str) -> Result<(), StorageError> {
        self.db
            .delete(key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Persist block, chain metadata, and all account states atomically.
    pub fn persist_block_and_state(
        &self,
        block: &Block,
        state: &State,
    ) -> Result<(), StorageError> {
        let mut batch = WriteBatch::default();

        put_block(&mut batch, block)?;

        let height_key = format!("chain:block_height:{}", block.header.block_height);
        batch.put(height_key.as_bytes(), block.header.hash.as_bytes());

        batch.put(
            "chain:height".as_bytes(),
            state.current_height.to_string().as_bytes(),
        );
        batch.put("chain:last_hash".as_bytes(), state.current_hash.as_bytes());
        batch.put(
            "chain:state_root".as_bytes(),
            state.current_state_root.as_bytes(),
        );
        batch.put(
            "chain:private_commitment_root".as_bytes(),
            state.private_commitment_root.as_bytes(),
        );
        let private_commitments = serde_json::to_vec(&state.private_commitments)
            .map_err(|e| StorageError::SerializationError(e.to_string()))?;
        batch.put("chain:private_commitments".as_bytes(), private_commitments);

        for (address, account) in &state.accounts {
            let key = format!("state:{}", address);
            let value = serde_json::to_vec(account)
                .map_err(|e| StorageError::SerializationError(e.to_string()))?;
            batch.put(key.as_bytes(), value);
        }

        self.db
            .write(batch)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Retrieve a block by hash
    pub fn get_block(&self, hash: &str) -> Result<Option<Block>, StorageError> {
        match self.get_raw(&format!("{BLOCK_PREFIX}{hash}"))? {
            Some(data) => decode_block_body(&data).map(Some),
            None => Ok(None),
        }
    }

    /// Retrieve a block by height.
    ///
    /// Uses the direct height index when present, and falls back to block scan
    /// for compatibility with data persisted before index support.
    pub fn get_block_by_height(&self, height: u64) -> Result<Option<Block>, StorageError> {
        if let Some(hash) = self.get_canonical_block_hash_at_height(height)? {
            return self.get_block(&hash);
        }

        let blocks = self.iterate_blocks()?;
        Ok(blocks
            .into_iter()
            .find(|block| block.header.block_height == height))
    }

    /// Save a transaction to storage
    pub fn save_transaction(&self, tx: &Transaction) -> Result<(), StorageError> {
        let key = format!("tx:{}", tx.hash);
        let value =
            serde_json::to_vec(tx).map_err(|e| StorageError::SerializationError(e.to_string()))?;
        self.put_raw(&key, value)
    }

    // ===== Private transaction bodies =====
    //
    // Private transactions are held in-memory by `PrivateTransactionPool`.
    // Persisting their bodies here lets a node survive restarts without
    // losing the pool, and lets the `/private/tx/:hash` endpoint succeed
    // after a cold boot. The storage layer stays generic: we take and
    // return raw bytes, and the caller (private_wallet) handles
    // serialization. This avoids a cyclic `storage -> private_wallet`
    // dependency.
    //
    // Keys live under the `priv_tx:` prefix so they share the RocksDB
    // instance with public data but cannot be confused with it during
    // key scans.

    /// Persist the serialized body of a private transaction.
    pub fn save_private_transaction_bytes(
        &self,
        hash: &str,
        body: &[u8],
    ) -> Result<(), StorageError> {
        let key = format!("priv_tx:{}", hash);
        self.put_raw(&key, body.to_vec())
    }

    /// Retrieve a private transaction body, if any.
    pub fn get_private_transaction_bytes(
        &self,
        hash: &str,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let key = format!("priv_tx:{}", hash);
        self.get_raw(&key)
    }

    /// Remove a private transaction body from storage (used by retention
    /// sweeps and rollback).
    pub fn delete_private_transaction(&self, hash: &str) -> Result<(), StorageError> {
        let key = format!("priv_tx:{}", hash);
        self.db
            .delete(key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Iterate over every persisted private transaction body, yielding
    /// `(hash, body_bytes)` pairs. Useful for warm-loading the pool at
    /// node startup.
    pub fn iterate_private_transactions(&self) -> Result<Vec<(String, Vec<u8>)>, StorageError> {
        let prefix = b"priv_tx:";
        let mut out = Vec::new();
        for item in self
            .db
            .iterator(IteratorMode::From(prefix, rocksdb::Direction::Forward))
        {
            let (key, value) = item.map_err(|e| StorageError::DatabaseError(e.to_string()))?;
            if !key.starts_with(prefix) {
                break;
            }
            let hash = String::from_utf8(key[prefix.len()..].to_vec()).map_err(|_| {
                StorageError::SerializationError("Invalid UTF-8 in priv_tx key".to_string())
            })?;
            out.push((hash, value.to_vec()));
        }
        Ok(out)
    }

    /// Mark a private transaction body as pending for local miner inclusion.
    ///
    /// The body itself remains under `priv_tx:<hash>` so APIs can still serve
    /// it after block inclusion; this marker is only the local mempool index.
    pub fn save_pending_private_transaction_hash(&self, hash: &str) -> Result<(), StorageError> {
        let hash = hash.trim();
        if hash.is_empty() {
            return Err(StorageError::SerializationError(
                "pending private tx hash cannot be empty".to_string(),
            ));
        }
        let key = format!("{PENDING_PRIVATE_TX_PREFIX}{hash}");
        self.put_raw(&key, b"1".to_vec())?;
        self.refresh_pending_private_transaction_count()
    }

    /// Remove a private transaction from the local pending index after it is
    /// committed to a block. The persisted body is intentionally preserved.
    pub fn delete_pending_private_transaction_hash(&self, hash: &str) -> Result<(), StorageError> {
        let key = format!("{PENDING_PRIVATE_TX_PREFIX}{}", hash.trim());
        self.db
            .delete(key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))?;
        self.refresh_pending_private_transaction_count()
    }

    /// Return pending private tx hashes in deterministic key order.
    pub fn iterate_pending_private_transaction_hashes(&self) -> Result<Vec<String>, StorageError> {
        let prefix = PENDING_PRIVATE_TX_PREFIX.as_bytes();
        let mut out = Vec::new();
        for item in self
            .db
            .iterator(IteratorMode::From(prefix, rocksdb::Direction::Forward))
        {
            let (key, _value) = item.map_err(|e| StorageError::DatabaseError(e.to_string()))?;
            if !key.starts_with(prefix) {
                break;
            }
            let hash = String::from_utf8(key[prefix.len()..].to_vec()).map_err(|_| {
                StorageError::SerializationError(
                    "Invalid UTF-8 in pending private tx key".to_string(),
                )
            })?;
            out.push(hash);
        }
        Ok(out)
    }

    /// Return the cached pending private tx count, repairing it from the
    /// marker index when older DBs do not have the count key yet.
    pub fn pending_private_transaction_count(&self) -> Result<u64, StorageError> {
        if let Some(raw) = self.get_raw(PENDING_PRIVATE_TX_COUNT_KEY)? {
            if let Ok(text) = std::str::from_utf8(&raw) {
                if let Ok(value) = text.trim().parse::<u64>() {
                    return Ok(value);
                }
            }
        }
        let count = self.iterate_pending_private_transaction_hashes()?.len() as u64;
        self.put_raw(PENDING_PRIVATE_TX_COUNT_KEY, count.to_string().into_bytes())?;
        Ok(count)
    }

    fn refresh_pending_private_transaction_count(&self) -> Result<(), StorageError> {
        let count = self.iterate_pending_private_transaction_hashes()?.len() as u64;
        self.put_raw(PENDING_PRIVATE_TX_COUNT_KEY, count.to_string().into_bytes())
    }

    /// Record a private-tx nullifier as spent at `height`. Idempotent: a
    /// later height overwrites an earlier one, which is harmless because the
    /// index only answers "spent or not".
    pub fn save_spent_nullifier(&self, nullifier: &str, height: u64) -> Result<(), StorageError> {
        let nullifier = nullifier.trim();
        if nullifier.is_empty() {
            return Err(StorageError::SerializationError(
                "spent nullifier cannot be empty".to_string(),
            ));
        }
        let key = format!("{SPENT_NULLIFIER_PREFIX}{nullifier}");
        self.put_raw(&key, height.to_le_bytes().to_vec())
    }

    /// Altura del bloque donde se gasto `nullifier`, si esta gastado.
    ///
    /// El indice ya guardaba la altura; solo faltaba poder leerla. Sirve para
    /// distinguir dos casos que `is_nullifier_spent` mezcla: que la
    /// transaccion propia haya entrado en la cadena, o que otra se haya
    /// llevado antes esa misma nota.
    pub fn spent_nullifier_height(&self, nullifier: &str) -> Result<Option<u64>, StorageError> {
        let nullifier = nullifier.trim();
        if nullifier.is_empty() {
            return Ok(None);
        }
        let key = format!("{SPENT_NULLIFIER_PREFIX}{nullifier}");
        let Some(bytes) = self.get_raw(&key)? else {
            return Ok(None);
        };
        let ocho: [u8; 8] = bytes.as_slice().try_into().map_err(|_| {
            StorageError::SerializationError(format!(
                "spent nullifier {nullifier} has a malformed height"
            ))
        })?;
        Ok(Some(u64::from_le_bytes(ocho)))
    }

    /// Return true if `nullifier` was already committed in a prior block.
    pub fn is_nullifier_spent(&self, nullifier: &str) -> Result<bool, StorageError> {
        let nullifier = nullifier.trim();
        if nullifier.is_empty() {
            return Ok(false);
        }
        let key = format!("{SPENT_NULLIFIER_PREFIX}{nullifier}");
        Ok(self.get_raw(&key)?.is_some())
    }

    /// Remove a nullifier from the spent index. Used when a block is rolled
    /// back / a side branch is reorged out so the note can be respent on the
    /// new canonical chain.
    pub fn delete_spent_nullifier(&self, nullifier: &str) -> Result<(), StorageError> {
        let key = format!("{SPENT_NULLIFIER_PREFIX}{}", nullifier.trim());
        self.db
            .delete(key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Atomically replace the canonical height index and chain-head metadata
    /// after `state::chain` has fully validated a side branch. Block bodies and
    /// per-block metadata are deliberately left intact on both branches; this
    /// operation only changes which already-validated branch is canonical.
    ///
    /// Keeping the nullifier changes and head switch in one RocksDB batch is
    /// important for recovery reorgs: a process or disk failure must expose
    /// either the complete old view or the complete new view, never a mixture.
    pub(crate) fn promote_canonical_branch_atomically(
        &self,
        old_canonical: &[Block],
        new_branch: &[Block],
        old_height: u64,
        new_height: u64,
        new_hash: &str,
        total_supply_emitted: u64,
        cumulative_work: u128,
        difficulty_bits: u32,
    ) -> Result<(), StorageError> {
        let Some(tip) = new_branch.last() else {
            return Err(StorageError::SerializationError(
                "canonical promotion requires a non-empty branch".to_string(),
            ));
        };
        if tip.header.block_height != new_height || tip.header.hash != new_hash {
            return Err(StorageError::SerializationError(
                "canonical promotion tip does not match requested head".to_string(),
            ));
        }
        for pair in new_branch.windows(2) {
            if pair[1].header.block_height != pair[0].header.block_height.saturating_add(1)
                || pair[1].header.prev_hash != pair[0].header.hash
            {
                return Err(StorageError::SerializationError(
                    "canonical promotion branch is not contiguous".to_string(),
                ));
            }
        }

        let mut batch = WriteBatch::default();

        // Deletes are queued before puts so a nullifier shared by the outgoing
        // and incoming branches remains spent by the incoming canonical block.
        for block in old_canonical {
            for nullifier in &block.private_nullifiers {
                let nullifier = nullifier.trim();
                if !nullifier.is_empty() {
                    let key = format!("{SPENT_NULLIFIER_PREFIX}{nullifier}");
                    batch.delete(key.as_bytes());
                }
            }
        }

        for block in new_branch {
            let height_key = format!("chain:block_height:{}", block.header.block_height);
            batch.put(height_key.as_bytes(), block.header.hash.as_bytes());
            for nullifier in &block.private_nullifiers {
                let nullifier = nullifier.trim();
                if !nullifier.is_empty() {
                    let key = format!("{SPENT_NULLIFIER_PREFIX}{nullifier}");
                    batch.put(key.as_bytes(), block.header.block_height.to_le_bytes());
                }
            }
        }

        for height in new_height.saturating_add(1)..=old_height {
            let height_key = format!("chain:block_height:{height}");
            batch.delete(height_key.as_bytes());
        }
        batch.put("chain:height".as_bytes(), new_height.to_string().as_bytes());
        batch.put("chain:last_hash".as_bytes(), new_hash.as_bytes());
        batch.put(
            "chain:total_supply_emitted".as_bytes(),
            total_supply_emitted.to_string().as_bytes(),
        );
        batch.put(
            "chain:cumulative_work".as_bytes(),
            cumulative_work.to_string().as_bytes(),
        );
        batch.put(
            "chain:current_difficulty_bits".as_bytes(),
            difficulty_bits.to_string().as_bytes(),
        );

        self.db
            .write(batch)
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Iterate `(nullifier, height)` pairs in the spent index, for
    /// diagnostics and rebuilds.
    pub fn iterate_spent_nullifiers(&self) -> Result<Vec<(String, u64)>, StorageError> {
        let prefix = SPENT_NULLIFIER_PREFIX.as_bytes();
        let mut out = Vec::new();
        for item in self
            .db
            .iterator(IteratorMode::From(prefix, rocksdb::Direction::Forward))
        {
            let (key, value) = item.map_err(|e| StorageError::DatabaseError(e.to_string()))?;
            if !key.starts_with(prefix) {
                break;
            }
            let nullifier = String::from_utf8(key[prefix.len()..].to_vec()).map_err(|_| {
                StorageError::SerializationError("Invalid UTF-8 in spent nullifier key".to_string())
            })?;
            let height = if value.len() == 8 {
                u64::from_le_bytes(value.as_ref().try_into().unwrap_or_default())
            } else {
                0
            };
            out.push((nullifier, height));
        }
        Ok(out)
    }

    /// Retrieve a transaction by hash
    pub fn get_transaction(&self, hash: &str) -> Result<Option<Transaction>, StorageError> {
        let key = format!("tx:{}", hash);
        match self.get_raw(&key)? {
            Some(data) => {
                let tx = serde_json::from_slice(&data)
                    .map_err(|e| StorageError::SerializationError(e.to_string()))?;
                Ok(Some(tx))
            }
            None => Ok(None),
        }
    }

    /// Save account state to storage
    pub fn save_account_state(
        &self,
        address: &str,
        state: &AccountState,
    ) -> Result<(), StorageError> {
        let key = format!("state:{}", address);
        let value = serde_json::to_vec(state)
            .map_err(|e| StorageError::SerializationError(e.to_string()))?;
        self.put_raw(&key, value)
    }

    /// Retrieve account state by address
    pub fn get_account_state(&self, address: &str) -> Result<Option<AccountState>, StorageError> {
        let key = format!("state:{}", address);
        match self.get_raw(&key)? {
            Some(data) => {
                let state = serde_json::from_slice(&data)
                    .map_err(|e| StorageError::SerializationError(e.to_string()))?;
                Ok(Some(state))
            }
            None => Ok(None),
        }
    }

    /// Get the current blockchain height
    pub fn get_chain_height(&self) -> Result<u64, StorageError> {
        match self.get_raw("chain:height")? {
            Some(data) => {
                let height = String::from_utf8(data)
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                Ok(height)
            }
            None => Ok(0),
        }
    }

    /// Set the current blockchain height
    pub fn set_chain_height(&self, height: u64) -> Result<(), StorageError> {
        self.put_raw("chain:height", height.to_string().into_bytes())
    }

    /// Get the latest persisted state root
    pub fn get_state_root(&self) -> Result<String, StorageError> {
        match self.get_raw("chain:state_root")? {
            Some(data) => {
                let root = String::from_utf8(data)
                    .map_err(|_| StorageError::SerializationError("Invalid UTF-8".to_string()))?;
                Ok(root)
            }
            None => Ok("0".to_string()),
        }
    }

    /// Set the latest persisted state root
    pub fn set_state_root(&self, root: &str) -> Result<(), StorageError> {
        self.put_raw("chain:state_root", root.as_bytes().to_vec())
    }

    /// Get the latest persisted private commitment root
    pub fn get_private_commitment_root(&self) -> Result<String, StorageError> {
        match self.get_raw("chain:private_commitment_root")? {
            Some(data) => {
                let root = String::from_utf8(data)
                    .map_err(|_| StorageError::SerializationError("Invalid UTF-8".to_string()))?;
                Ok(root)
            }
            None => Ok("0".to_string()),
        }
    }

    /// Set the latest private commitment root
    pub fn set_private_commitment_root(&self, root: &str) -> Result<(), StorageError> {
        self.put_raw("chain:private_commitment_root", root.as_bytes().to_vec())
    }

    /// Get persisted private commitments list
    pub fn get_private_commitments(&self) -> Result<Vec<String>, StorageError> {
        match self.get_raw("chain:private_commitments")? {
            Some(data) => serde_json::from_slice(&data)
                .map_err(|e| StorageError::SerializationError(e.to_string())),
            None => Ok(Vec::new()),
        }
    }

    /// Persist private commitments list
    pub fn set_private_commitments(&self, commitments: &[String]) -> Result<(), StorageError> {
        let serialized = serde_json::to_vec(commitments)
            .map_err(|e| StorageError::SerializationError(e.to_string()))?;
        self.put_raw("chain:private_commitments", serialized)
    }

    /// Get the last block hash
    pub fn get_last_block_hash(&self) -> Result<String, StorageError> {
        match self.get_raw("chain:last_hash")? {
            Some(data) => {
                let hash = String::from_utf8(data)
                    .map_err(|_| StorageError::SerializationError("Invalid UTF-8".to_string()))?;
                Ok(hash)
            }
            None => Ok("0".to_string()),
        }
    }

    /// Set the last block hash
    pub fn set_last_block_hash(&self, hash: &str) -> Result<(), StorageError> {
        self.put_raw("chain:last_hash", hash.as_bytes().to_vec())
    }

    /// Cumulative ZKA emission across the canonical chain (sum of all
    /// coinbase amounts up to and including the chain tip). Defaults to 0
    /// when the key is absent so a fresh DB looks like genesis.
    pub fn get_total_supply_emitted(&self) -> Result<u64, StorageError> {
        match self.get_raw("chain:total_supply_emitted")? {
            Some(data) => Ok(String::from_utf8(data)
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)),
            None => Ok(0),
        }
    }

    pub fn set_total_supply_emitted(&self, total: u64) -> Result<(), StorageError> {
        self.put_raw("chain:total_supply_emitted", total.to_string().into_bytes())
    }

    /// Cumulative PoW work across the canonical chain, measured as the sum
    /// of leading-zero-bits per block hash. Used by fork-choice to pick
    /// the heaviest chain. Defaults to 0 on a fresh DB.
    pub fn get_cumulative_work(&self) -> Result<u128, StorageError> {
        match self.get_raw("chain:cumulative_work")? {
            Some(data) => Ok(String::from_utf8(data)
                .ok()
                .and_then(|s| s.parse::<u128>().ok())
                .unwrap_or(0)),
            None => Ok(0),
        }
    }

    pub fn set_cumulative_work(&self, work: u128) -> Result<(), StorageError> {
        self.put_raw("chain:cumulative_work", work.to_string().into_bytes())
    }

    /// Difficulty bits used for the most recent block on the canonical
    /// chain. Defaults to 0 (= "no chain yet"); callers must treat 0 as
    /// "use the canonical genesis difficulty from `economics`".
    pub fn get_current_difficulty_bits(&self) -> Result<u32, StorageError> {
        match self.get_raw("chain:current_difficulty_bits")? {
            Some(data) => Ok(String::from_utf8(data)
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0)),
            None => Ok(0),
        }
    }

    pub fn set_current_difficulty_bits(&self, bits: u32) -> Result<(), StorageError> {
        self.put_raw(
            "chain:current_difficulty_bits",
            bits.to_string().into_bytes(),
        )
    }

    /// Check if a block exists
    pub fn block_exists(&self, hash: &str) -> Result<bool, StorageError> {
        let key = format!("block:{}", hash);
        self.get_raw(&key).map(|v| v.is_some())
    }

    /// Iterate over all blocks
    pub fn iterate_blocks(&self) -> Result<Vec<Block>, StorageError> {
        let mut blocks = Vec::new();
        let iter = self
            .db
            .iterator(IteratorMode::From(b"block:", rocksdb::Direction::Forward));

        for result in iter {
            match result {
                Ok((key, value)) => {
                    let key_str = String::from_utf8_lossy(&key);
                    if !key_str.starts_with("block:") {
                        break;
                    }

                    if let Ok(block) = decode_block_body(&value) {
                        blocks.push(block);
                    }
                }
                Err(_) => continue,
            }
        }

        Ok(blocks)
    }

    /// Iterate over all persisted account states.
    pub fn iterate_account_states(&self) -> Result<Vec<AccountState>, StorageError> {
        let mut accounts = Vec::new();
        let iter = self
            .db
            .iterator(IteratorMode::From(b"state:", rocksdb::Direction::Forward));

        for result in iter {
            match result {
                Ok((key, value)) => {
                    let key_str = String::from_utf8_lossy(&key);
                    if !key_str.starts_with("state:") {
                        break;
                    }
                    let account: AccountState = serde_json::from_slice(&value)
                        .map_err(|e| StorageError::SerializationError(e.to_string()))?;
                    accounts.push(account);
                }
                Err(err) => {
                    return Err(StorageError::DatabaseError(err.to_string()));
                }
            }
        }

        Ok(accounts)
    }

    /// Delete a transaction (after block confirmation)
    pub fn delete_transaction(&self, hash: &str) -> Result<(), StorageError> {
        let key = format!("tx:{}", hash);
        self.db
            .delete(key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    /// Clear all data (for testing only)
    pub fn clear_all(&self) -> Result<(), StorageError> {
        let opts = Options::default();

        // Get the path from the database
        let path = self.db.path();
        drop(self.db.clone());

        // Destroy and recreate
        DB::destroy(&opts, path).map_err(|e| StorageError::DatabaseError(e.to_string()))?;

        Ok(())
    }
}

impl StorageBackend for RocksDbStorage {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.get_raw(key)
    }

    fn put(&self, key: &str, value: Vec<u8>) -> Result<(), StorageError> {
        self.put_raw(key, value)
    }

    fn delete(&self, key: &str) -> Result<(), StorageError> {
        self.db
            .delete(key.as_bytes())
            .map_err(|e| StorageError::DatabaseError(e.to_string()))
    }

    fn exists(&self, key: &str) -> Result<bool, StorageError> {
        self.get(key).map(|v| v.is_some())
    }
}

/// Encryption configuration for at-rest encryption
#[derive(Debug, Clone)]
pub struct EncryptionAtRestConfig {
    pub enabled: bool,
    pub master_key: Vec<u8>,
    pub algorithm: EncryptionAlgorithm,
}

#[derive(Debug, Clone, Copy)]
pub enum EncryptionAlgorithm {
    Xor,    // Simple XOR (for demo)
    Aes256, // AES-256 (production)
}

impl EncryptionAtRestConfig {
    pub fn new(master_key: Vec<u8>) -> Self {
        EncryptionAtRestConfig {
            enabled: true,
            master_key,
            algorithm: EncryptionAlgorithm::Xor,
        }
    }

    pub fn aes256(master_key: Vec<u8>) -> Self {
        EncryptionAtRestConfig {
            enabled: true,
            master_key,
            algorithm: EncryptionAlgorithm::Aes256,
        }
    }

    pub fn disabled() -> Self {
        EncryptionAtRestConfig {
            enabled: false,
            master_key: vec![],
            algorithm: EncryptionAlgorithm::Xor,
        }
    }
}

/// Encryption utility for at-rest encryption
pub struct EncryptionAtRest {
    config: EncryptionAtRestConfig,
}

impl EncryptionAtRest {
    pub fn new(config: EncryptionAtRestConfig) -> Self {
        EncryptionAtRest { config }
    }

    pub fn encrypt(&self, data: &[u8]) -> Result<Vec<u8>, StorageError> {
        if !self.config.enabled {
            return Ok(data.to_vec());
        }

        match self.config.algorithm {
            EncryptionAlgorithm::Xor => self.encrypt_xor(data),
            EncryptionAlgorithm::Aes256 => {
                // Placeholder for AES implementation
                self.encrypt_xor(data)
            }
        }
    }

    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, StorageError> {
        if !self.config.enabled {
            return Ok(data.to_vec());
        }

        match self.config.algorithm {
            EncryptionAlgorithm::Xor => self.decrypt_xor(data),
            EncryptionAlgorithm::Aes256 => {
                // Placeholder for AES implementation
                self.decrypt_xor(data)
            }
        }
    }

    fn encrypt_xor(&self, data: &[u8]) -> Result<Vec<u8>, StorageError> {
        if self.config.master_key.is_empty() {
            return Ok(data.to_vec());
        }

        Ok(data
            .iter()
            .enumerate()
            .map(|(i, &byte)| byte ^ self.config.master_key[i % self.config.master_key.len()])
            .collect())
    }

    fn decrypt_xor(&self, data: &[u8]) -> Result<Vec<u8>, StorageError> {
        // XOR is symmetric
        self.encrypt_xor(data)
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }
}

/// Encrypted storage backend wrapper
pub struct EncryptedStorage {
    backend: Arc<dyn StorageBackend>,
    encryption: EncryptionAtRest,
}

impl EncryptedStorage {
    pub fn new(backend: Arc<dyn StorageBackend>, config: EncryptionAtRestConfig) -> Self {
        EncryptedStorage {
            backend,
            encryption: EncryptionAtRest::new(config),
        }
    }

    pub fn with_rocksdb(
        path: impl AsRef<Path>,
        config: EncryptionAtRestConfig,
    ) -> Result<Self, StorageError> {
        let storage = RocksDbStorage::new(path)?;
        Ok(EncryptedStorage::new(Arc::new(storage), config))
    }

    pub fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        match self.backend.get(key)? {
            Some(encrypted_data) => {
                let decrypted = self.encryption.decrypt(&encrypted_data)?;
                Ok(Some(decrypted))
            }
            None => Ok(None),
        }
    }

    pub fn put(&self, key: &str, value: Vec<u8>) -> Result<(), StorageError> {
        let encrypted_data = self.encryption.encrypt(&value)?;
        self.backend.put(key, encrypted_data)
    }

    pub fn delete(&self, key: &str) -> Result<(), StorageError> {
        self.backend.delete(key)
    }

    pub fn exists(&self, key: &str) -> Result<bool, StorageError> {
        self.backend.exists(key)
    }

    pub fn get_encrypted_raw(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.backend.get(key)
    }
}

impl StorageBackend for EncryptedStorage {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        EncryptedStorage::get(self, key)
    }

    fn put(&self, key: &str, value: Vec<u8>) -> Result<(), StorageError> {
        EncryptedStorage::put(self, key, value)
    }

    fn delete(&self, key: &str) -> Result<(), StorageError> {
        EncryptedStorage::delete(self, key)
    }

    fn exists(&self, key: &str) -> Result<bool, StorageError> {
        EncryptedStorage::exists(self, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{PublicKey, Signature};
    use std::fs;

    #[test]
    fn test_storage_basic_operations() {
        let test_dir = ".zoka/test-suite/.test_storage";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("Failed to create storage");

        // Test put and get
        storage.put("test_key", b"test_value".to_vec()).unwrap();
        let value = storage.get("test_key").unwrap();
        assert_eq!(value, Some(b"test_value".to_vec()));

        // Test exists
        assert!(storage.exists("test_key").unwrap());
        assert!(!storage.exists("nonexistent").unwrap());

        // Test delete
        storage.delete("test_key").unwrap();
        assert!(!storage.exists("test_key").unwrap());

        // Test state root metadata
        storage.set_state_root("root-1").unwrap();
        assert_eq!(storage.get_state_root().unwrap(), "root-1");

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_reopens_same_path_in_process() {
        let test_dir = ".zoka/test-suite/.test_storage_reopen_same_path";
        let _ = fs::remove_dir_all(test_dir);

        {
            let first = RocksDbStorage::new(test_dir).expect("first storage");
            let second = RocksDbStorage::new(test_dir).expect("second storage");

            first
                .put_raw("shared-key", b"shared-value".to_vec())
                .unwrap();
            assert_eq!(
                second.get_raw("shared-key").unwrap(),
                Some(b"shared-value".to_vec())
            );
        }

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_private_commitment_metadata() {
        let test_dir = ".zoka/test-suite/.test_storage_private_commitment";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("Failed to create storage");
        let commitments = vec!["c1".to_string(), "c2".to_string()];

        storage.set_private_commitments(&commitments).unwrap();
        storage
            .set_private_commitment_root("private-root-1")
            .unwrap();

        assert_eq!(storage.get_private_commitments().unwrap(), commitments);
        assert_eq!(
            storage.get_private_commitment_root().unwrap(),
            "private-root-1".to_string()
        );

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_private_tx_bodies_roundtrip() {
        let test_dir = ".zoka/test-suite/.test_storage_priv_tx";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("storage");
        // Two opaque bodies — storage treats them as byte blobs.
        storage
            .save_private_transaction_bytes("hash_alpha", b"serialized-tx-alpha")
            .unwrap();
        storage
            .save_private_transaction_bytes("hash_beta", b"serialized-tx-beta")
            .unwrap();

        assert_eq!(
            storage
                .get_private_transaction_bytes("hash_alpha")
                .unwrap()
                .as_deref(),
            Some(b"serialized-tx-alpha".as_slice())
        );
        assert_eq!(
            storage
                .get_private_transaction_bytes("hash_beta")
                .unwrap()
                .as_deref(),
            Some(b"serialized-tx-beta".as_slice())
        );
        assert!(storage
            .get_private_transaction_bytes("missing")
            .unwrap()
            .is_none());

        let mut all = storage.iterate_private_transactions().unwrap();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, "hash_alpha");
        assert_eq!(all[1].0, "hash_beta");

        // Deletion leaves the other body intact and does not leak into
        // the public `tx:` namespace.
        storage.delete_private_transaction("hash_alpha").unwrap();
        assert!(storage
            .get_private_transaction_bytes("hash_alpha")
            .unwrap()
            .is_none());
        assert!(storage
            .get_private_transaction_bytes("hash_beta")
            .unwrap()
            .is_some());
        assert!(
            storage.get_transaction("hash_beta").unwrap().is_none(),
            "private body must NOT be reachable via the public tx: namespace"
        );

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_pending_private_tx_index_roundtrip() {
        let test_dir = ".zoka/test-suite/.test_storage_pending_priv_tx";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("storage");
        assert_eq!(storage.pending_private_transaction_count().unwrap(), 0);

        storage
            .save_private_transaction_bytes("hash_alpha", b"serialized-tx-alpha")
            .unwrap();
        storage
            .save_private_transaction_bytes("hash_beta", b"serialized-tx-beta")
            .unwrap();
        storage
            .save_pending_private_transaction_hash("hash_beta")
            .unwrap();
        storage
            .save_pending_private_transaction_hash("hash_alpha")
            .unwrap();
        storage
            .save_pending_private_transaction_hash("hash_alpha")
            .unwrap();

        let pending = storage
            .iterate_pending_private_transaction_hashes()
            .unwrap();
        assert_eq!(
            pending,
            vec!["hash_alpha".to_string(), "hash_beta".to_string()]
        );
        assert_eq!(storage.pending_private_transaction_count().unwrap(), 2);

        storage
            .delete_pending_private_transaction_hash("hash_alpha")
            .unwrap();
        assert_eq!(
            storage
                .iterate_pending_private_transaction_hashes()
                .unwrap(),
            vec!["hash_beta".to_string()]
        );
        assert_eq!(storage.pending_private_transaction_count().unwrap(), 1);
        assert!(
            storage
                .get_private_transaction_bytes("hash_alpha")
                .unwrap()
                .is_some(),
            "committed private tx bodies remain available after pending marker deletion"
        );

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_account_state() {
        let test_dir = ".zoka/test-suite/.test_storage_account";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("Failed to create storage");

        let account = AccountState {
            address: "alice".to_string(),
            balance: 1000,
            nonce: 0,
            last_updated_height: 0,
        };

        storage.save_account_state("alice", &account).unwrap();
        let retrieved = storage.get_account_state("alice").unwrap();
        assert_eq!(retrieved, Some(account));

        let all_accounts = storage.iterate_account_states().unwrap();
        assert_eq!(all_accounts.len(), 1);
        assert_eq!(all_accounts[0].address, "alice");

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_get_block_by_height() {
        let test_dir = ".zoka/test-suite/.test_storage_block_index";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("Failed to create storage");
        let block = Block::new(
            "prev-hash".to_string(),
            1234,
            0,
            7,
            vec![],
            PublicKey(vec![1, 2, 3]),
            Signature(vec![]),
        );

        storage.save_block(&block).unwrap();

        let by_height = storage
            .get_block_by_height(7)
            .unwrap()
            .expect("block by height");
        assert_eq!(by_height.header.hash, block.header.hash);

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_get_block_by_height_fallback_scan() {
        let test_dir = ".zoka/test-suite/.test_storage_block_fallback";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("Failed to create storage");
        let legacy_block = Block::new(
            "legacy-prev".to_string(),
            55,
            0,
            12,
            vec![],
            PublicKey(vec![9]),
            Signature(vec![]),
        );

        let block_key = format!("block:{}", legacy_block.header.hash);
        let encoded = serde_json::to_vec(&legacy_block).unwrap();
        storage.put_raw(&block_key, encoded).unwrap();

        let by_height = storage
            .get_block_by_height(12)
            .unwrap()
            .expect("fallback block by height");
        assert_eq!(by_height.header.hash, legacy_block.header.hash);

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_storage_canonical_block_by_height_ignores_body_only_side_blocks() {
        let test_dir = ".zoka/test-suite/.test_storage_canonical_block_index";
        let _ = fs::remove_dir_all(test_dir);

        let storage = RocksDbStorage::new(test_dir).expect("Failed to create storage");
        let side_block = Block::new(
            "side-prev".to_string(),
            88,
            0,
            14,
            vec![],
            PublicKey(vec![4]),
            Signature(vec![]),
        );

        storage.save_block_body(&side_block).unwrap();
        assert!(storage.get_canonical_block_by_height(14).unwrap().is_none());
        assert!(storage.get_block_by_height(14).unwrap().is_some());

        storage
            .set_block_hash_at_height(14, &side_block.header.hash)
            .unwrap();
        let canonical = storage
            .get_canonical_block_by_height(14)
            .unwrap()
            .expect("canonical block");
        assert_eq!(canonical.header.hash, side_block.header.hash);

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_encryption_at_rest_xor() {
        let key = vec![1, 2, 3, 4, 5];
        let config = EncryptionAtRestConfig::new(key);
        let encryption = EncryptionAtRest::new(config);

        let plaintext = b"sensitive data";
        let encrypted = encryption.encrypt(plaintext).unwrap();

        assert_ne!(encrypted, plaintext);

        let decrypted = encryption.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_encryption_at_rest_disabled() {
        let config = EncryptionAtRestConfig::disabled();
        let encryption = EncryptionAtRest::new(config);

        let plaintext = b"sensitive data";
        let encrypted = encryption.encrypt(plaintext).unwrap();

        // When disabled, should return original data
        assert_eq!(encrypted, plaintext);
    }

    #[test]
    fn test_encryption_at_rest_empty_key() {
        let config = EncryptionAtRestConfig::new(vec![]);
        let encryption = EncryptionAtRest::new(config);

        let plaintext = b"sensitive data";
        let encrypted = encryption.encrypt(plaintext).unwrap();

        // With empty key, should return original
        assert_eq!(encrypted, plaintext);
    }

    #[test]
    fn test_encryption_at_rest_symmetry() {
        let key = vec![42, 84, 126];
        let config = EncryptionAtRestConfig::new(key);
        let encryption = EncryptionAtRest::new(config);

        let plaintext = b"test data for encryption";
        let encrypted = encryption.encrypt(plaintext).unwrap();
        let encrypted_again = encryption.encrypt(&encrypted).unwrap();

        // XOR applied twice returns original
        assert_eq!(encrypted_again, plaintext);
    }

    #[test]
    fn test_encrypted_storage_basic() {
        let test_dir = ".zoka/test-suite/.test_encrypted_storage";
        let _ = fs::remove_dir_all(test_dir);

        let config = EncryptionAtRestConfig::new(vec![42, 84, 126, 210]);
        let storage = EncryptedStorage::with_rocksdb(test_dir, config).unwrap();

        let plaintext = b"secret value";
        storage.put("secret_key", plaintext.to_vec()).unwrap();

        // Retrieve decrypted
        let retrieved = storage.get("secret_key").unwrap();
        assert_eq!(retrieved, Some(plaintext.to_vec()));

        // Verify raw storage is encrypted
        if let Ok(Some(encrypted_raw)) = storage.get_encrypted_raw("secret_key") {
            assert_ne!(encrypted_raw, plaintext);
        }

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_encrypted_storage_multiple_keys() {
        let test_dir = ".zoka/test-suite/.test_encrypted_storage_multi";
        let _ = fs::remove_dir_all(test_dir);

        let config = EncryptionAtRestConfig::new(vec![1, 2, 3, 4, 5]);
        let storage = EncryptedStorage::with_rocksdb(test_dir, config).unwrap();

        storage.put("key1", b"value1".to_vec()).unwrap();
        storage.put("key2", b"value2".to_vec()).unwrap();
        storage.put("key3", b"value3".to_vec()).unwrap();

        assert_eq!(storage.get("key1").unwrap(), Some(b"value1".to_vec()));
        assert_eq!(storage.get("key2").unwrap(), Some(b"value2".to_vec()));
        assert_eq!(storage.get("key3").unwrap(), Some(b"value3".to_vec()));

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_encrypted_storage_delete() {
        let test_dir = ".zoka/test-suite/.test_encrypted_storage_delete";
        let _ = fs::remove_dir_all(test_dir);

        let config = EncryptionAtRestConfig::disabled();
        let storage = EncryptedStorage::with_rocksdb(test_dir, config).unwrap();

        storage.put("to_delete", b"content".to_vec()).unwrap();
        assert!(storage.exists("to_delete").unwrap());

        storage.delete("to_delete").unwrap();
        assert!(!storage.exists("to_delete").unwrap());

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_encryption_at_rest_aes256_config() {
        let key = vec![
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
            25, 26, 27, 28, 29, 30, 31, 32,
        ];
        let config = EncryptionAtRestConfig::aes256(key);

        assert!(config.enabled);
        assert_eq!(config.master_key.len(), 32);
        match config.algorithm {
            EncryptionAlgorithm::Aes256 => assert!(true),
            _ => panic!("Expected Aes256"),
        }
    }

    #[test]
    fn test_encrypted_storage_account_state() {
        let test_dir = ".zoka/test-suite/.test_encrypted_account";
        let _ = fs::remove_dir_all(test_dir);

        let config = EncryptionAtRestConfig::new(vec![111, 222, 33, 44]);
        let encrypted = EncryptedStorage::with_rocksdb(test_dir, config).unwrap();

        let account_json = serde_json::to_vec(&AccountState {
            address: "alice".to_string(),
            balance: 5000,
            nonce: 10,
            last_updated_height: 100,
        })
        .unwrap();

        encrypted.put("state:alice", account_json.clone()).unwrap();
        let retrieved = encrypted.get("state:alice").unwrap();
        assert_eq!(retrieved, Some(account_json));

        let _ = fs::remove_dir_all(test_dir);
    }

    fn quantic_like_block(height: u64) -> Block {
        let mut block = Block::new(
            format!("parent-{height}"),
            1_797_000_000 + height,
            height,
            height,
            vec![],
            PublicKey(vec![]),
            Signature(vec![]),
        );
        block.private_nullifiers = vec![format!("{height:064x}")];
        block.quantic_transactions = vec![vec![height as u8; 4096], vec![], vec![0xAB; 777]];
        block
    }

    fn zenith_like_block() -> Block {
        let mut block = Block::new(
            "zenith-prev".to_string(),
            1_700_000_000,
            9,
            42,
            vec![],
            PublicKey(vec![1, 2, 3]),
            Signature(vec![4, 5]),
        );
        block.private_tx_hashes = vec!["aa".repeat(32)];
        block.private_tx_bodies = vec![vec![1, 2, 3, 255]];
        block.private_nullifiers = vec!["bb".repeat(32)];
        block
    }

    fn same(a: &Block, b: &Block) -> bool {
        serde_json::to_value(a).unwrap() == serde_json::to_value(b).unwrap()
    }

    #[test]
    fn binary_bodies_round_trip_and_halve_the_transactions() {
        for block in [quantic_like_block(7), zenith_like_block()] {
            let binary = encode_block_body(&block, BlockFormat::Binary).unwrap();
            assert!(binary.starts_with(BINARY_BLOCK_MAGIC));
            assert!(same(&decode_block_body(&binary).unwrap(), &block));
            let json = encode_block_body(&block, BlockFormat::Json).unwrap();
            assert_eq!(json, serde_json::to_vec(&block).unwrap());
            assert!(same(&decode_block_body(&json).unwrap(), &block));
        }
        // Hex in the JSON doubles every transaction byte.
        let block = quantic_like_block(7);
        let raw: usize = block.quantic_transactions.iter().map(Vec::len).sum();
        let binary = encode_block_body(&block, BlockFormat::Binary)
            .unwrap()
            .len();
        let json = encode_block_body(&block, BlockFormat::Json).unwrap().len();
        assert!(
            binary < raw + 1024,
            "{binary} bytes for {raw} of transactions"
        );
        assert!(json > 2 * raw, "{json} bytes for {raw} of transactions");
    }

    #[test]
    fn corrupt_binary_bodies_are_errors() {
        let good = encode_block_body(&quantic_like_block(3), BlockFormat::Binary).unwrap();
        assert!(decode_block_body(&good[..good.len() - 1]).is_err());
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(decode_block_body(&trailing).is_err());
        // A count far over the bytes left reserves nothing.
        let rest = u32::from_le_bytes(good[4..8].try_into().unwrap()) as usize;
        let mut count = good[..12 + rest].to_vec();
        count[8 + rest..12 + rest].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_block_body(&count).is_err());
        // The transactions cannot also come in the JSON part.
        let block = quantic_like_block(3);
        let json = serde_json::to_vec(&block).unwrap();
        let mut twice = BINARY_BLOCK_MAGIC.to_vec();
        twice.extend_from_slice(&(json.len() as u32).to_le_bytes());
        twice.extend_from_slice(&json);
        twice.extend_from_slice(&0u32.to_le_bytes());
        assert!(decode_block_body(&twice).is_err());
    }

    #[test]
    fn stored_blocks_keep_the_header_apart_and_lose_it_with_the_body() {
        let dir = tempfile::tempdir().unwrap();
        let storage = RocksDbStorage::new(dir.path()).unwrap();
        let block = quantic_like_block(5);
        storage.save_block(&block).unwrap();
        let hash = block.header.hash.clone();
        let raw = storage
            .get_raw(&format!("{BLOCK_PREFIX}{hash}"))
            .unwrap()
            .unwrap();
        assert!(raw.starts_with(BINARY_BLOCK_MAGIC));
        assert!(same(&storage.get_block(&hash).unwrap().unwrap(), &block));
        let header = storage
            .get_canonical_block_header_by_height(5)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(&header).unwrap(),
            serde_json::to_value(&block.header).unwrap()
        );
        // The header is read without the body.
        storage
            .delete_raw(&format!("{BLOCK_PREFIX}{hash}"))
            .unwrap();
        assert_eq!(storage.get_block_header(&hash).unwrap().unwrap().hash, hash);
        storage.save_block_body(&block).unwrap();
        storage.delete_block_body(&hash).unwrap();
        assert!(storage.get_block(&hash).unwrap().is_none());
        assert!(storage.get_block_header(&hash).unwrap().is_none());
    }

    #[test]
    fn json_bodies_of_older_nodes_are_read_and_converted_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let storage = RocksDbStorage::new(dir.path()).unwrap();
        let blocks: Vec<Block> = (1..=3).map(quantic_like_block).collect();
        // As 5.4.0 stored them: JSON bodies, no header apart.
        for block in &blocks {
            storage
                .put_raw(
                    &format!("{BLOCK_PREFIX}{}", block.header.hash),
                    serde_json::to_vec(block).unwrap(),
                )
                .unwrap();
            storage
                .set_block_hash_at_height(block.header.block_height, &block.header.hash)
                .unwrap();
        }
        let block_key = |block: &Block| format!("{BLOCK_PREFIX}{}", block.header.hash);
        let header_key = |block: &Block| format!("{BLOCK_HEADER_PREFIX}{}", block.header.hash);
        for block in &blocks {
            assert!(same(
                &storage
                    .get_block_by_height(block.header.block_height)
                    .unwrap()
                    .unwrap(),
                block
            ));
            assert_eq!(
                storage
                    .get_block_header(&block.header.hash)
                    .unwrap()
                    .unwrap()
                    .hash,
                block.header.hash
            );
            assert!(storage.get_raw(&header_key(block)).unwrap().is_none());
        }
        assert!(!storage.blocks_binary().unwrap());

        // Two turns of two: the second ends past the last body.
        let first = storage
            .rewrite_block_bodies(BlockFormat::Binary, None, 2, usize::MAX)
            .unwrap();
        assert_eq!((first.read, first.rewritten), (2, 2));
        let next = first.next.clone().expect("one body left");
        let second = storage
            .rewrite_block_bodies(BlockFormat::Binary, Some(&next), 2, usize::MAX)
            .unwrap();
        assert_eq!((second.read, second.rewritten, second.next), (1, 1, None));
        for block in &blocks {
            let raw = storage.get_raw(&block_key(block)).unwrap().unwrap();
            assert!(raw.starts_with(BINARY_BLOCK_MAGIC));
            assert!(storage.get_raw(&header_key(block)).unwrap().is_some());
            assert!(same(
                &storage.get_block(&block.header.hash).unwrap().unwrap(),
                block
            ));
        }
        // Nothing left to do; a byte budget of one reads one body a turn.
        let again = storage
            .rewrite_block_bodies(BlockFormat::Binary, None, 10, usize::MAX)
            .unwrap();
        assert_eq!((again.read, again.rewritten, again.next), (3, 0, None));
        let small = storage
            .rewrite_block_bodies(BlockFormat::Binary, None, 10, 1)
            .unwrap();
        assert_eq!(small.read, 1);
        assert!(small.next.is_some());

        // Back to JSON for an older node: the very bytes it wrote.
        storage.set_blocks_binary(true).unwrap();
        assert!(storage.blocks_binary().unwrap());
        let back = storage
            .rewrite_block_bodies(BlockFormat::Json, None, 10, usize::MAX)
            .unwrap();
        assert_eq!((back.read, back.rewritten, back.next), (3, 3, None));
        storage.set_blocks_binary(false).unwrap();
        assert!(!storage.blocks_binary().unwrap());
        for block in &blocks {
            assert_eq!(
                storage.get_raw(&block_key(block)).unwrap().unwrap(),
                serde_json::to_vec(block).unwrap()
            );
        }
        storage.compact_block_bodies();
        assert!(same(
            &storage.get_block(&blocks[0].header.hash).unwrap().unwrap(),
            &blocks[0]
        ));
    }
}
