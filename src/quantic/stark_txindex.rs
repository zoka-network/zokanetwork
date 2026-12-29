//! Where each payment is: the height of the canonical block that holds a
//! transaction id (`serve --tx-index`). With it `/transactions/{txid}` finds a
//! payment at any height, not only in the last
//! [`TX_LOOKUP_BLOCKS`](super::stark_api::TX_LOOKUP_BLOCKS); an exchange's
//! support or the explorer can answer "where is my payment of last month".
//!
//! It holds what the blocks already show: ids and heights, nothing about who
//! paid whom. It is a hint, never trusted alone: a lookup reads the block at
//! the indexed height and checks that the id is there, so an entry a
//! reorganization left behind is never reported.

use serde::{Deserialize, Serialize};

use super::stark::protocol::scan::MAX_SCAN_BLOCKS;
use super::stark_api::{self, NodeState};
use crate::storage::RocksDbStorage;

const ENTRY_PREFIX: &str = "quantic:stark:txindex:tx:";
pub(crate) const CURSOR_KEY: &str = "quantic:stark:txindex:cursor";
/// Pages it reads in one go before it lets go of its worker.
const PAGES_PER_TURN: usize = 20;
/// How far back it reads again when the block it stopped at is no longer
/// canonical, and the spacing between saved checkpoint hashes. Checkpoints
/// let a reorganization deeper than [`REWIND`] rewind to the highest matching
/// ancestor (or block 1 if none match), avoiding false not-found answers.
const REWIND: u32 = 100;
const MAX_CHECKPOINTS: usize = 1024;

/// The last block indexed: its height and hash, plus sampled ancestor hashes
/// to locate a common ancestor after a reorganization of any depth.
#[derive(Clone, Serialize, Deserialize)]
struct Cursor {
    height: u32,
    hash: String,
    #[serde(default)]
    checkpoints: Vec<(u32, String)>,
}

fn record_checkpoint(checkpoints: &mut Vec<(u32, String)>, height: u32, hash: &str) {
    if checkpoints
        .last()
        .is_some_and(|(last, _)| height < last.saturating_add(REWIND))
    {
        return;
    }
    checkpoints.push((height, hash.to_string()));
    if checkpoints.len() > MAX_CHECKPOINTS {
        // Keep every second entry (and always the newest) so memory stays bounded.
        let newest = checkpoints.pop();
        let mut thinned: Vec<(u32, String)> = checkpoints
            .drain(..)
            .enumerate()
            .filter_map(|(i, item)| (i % 2 == 0).then_some(item))
            .collect();
        if let Some(newest) = newest {
            if thinned.last().map(|(h, _)| *h) != Some(newest.0) {
                thinned.push(newest);
            }
        }
        *checkpoints = thinned;
    }
}

fn rewind_target(
    cursor: &Cursor,
    canonical: &dyn Fn(u32) -> Option<String>,
) -> (u32, Vec<(u32, String)>) {
    if canonical(cursor.height).as_deref() == Some(cursor.hash.as_str()) {
        return (cursor.height.saturating_add(1), cursor.checkpoints.clone());
    }
    for (idx, (height, hash)) in cursor.checkpoints.iter().enumerate().rev() {
        if *height <= cursor.height && canonical(*height).as_deref() == Some(hash.as_str()) {
            return (
                height.saturating_add(1),
                cursor.checkpoints[..=idx].to_vec(),
            );
        }
    }
    (1, Vec::new())
}

fn entry_key(txid: &[u8; 32]) -> String {
    format!("{ENTRY_PREFIX}{}", hex::encode(txid))
}

fn cursor(storage: &RocksDbStorage) -> Result<Option<Cursor>, String> {
    storage
        .get_raw(CURSOR_KEY)
        .map_err(|e| e.to_string())?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
        .transpose()
}

/// The height the index reaches; None if this node never indexed.
pub fn indexed_height(storage: &RocksDbStorage) -> Result<Option<u32>, String> {
    Ok(cursor(storage)?.map(|cursor| cursor.height))
}

/// The height up to which the index has every payment of the canonical
/// chain: where it stopped, if that block is still canonical. None if this
/// node never indexed, or a reorganization took that block and the index did
/// not read the new branch yet.
pub fn covered_height(storage: &RocksDbStorage) -> Result<Option<u32>, String> {
    let Some(cursor) = cursor(storage)? else {
        return Ok(None);
    };
    let canonical = storage
        .get_canonical_block_hash_at_height(u64::from(cursor.height))
        .map_err(|e| e.to_string())?;
    Ok((canonical.as_deref() == Some(cursor.hash.as_str())).then_some(cursor.height))
}

/// The height the index has for `txid`, unchecked: the caller reads that
/// block and looks for the id.
pub fn height_of(storage: &RocksDbStorage, txid: &[u8; 32]) -> Result<Option<u32>, String> {
    let Some(bytes) = storage.get_raw(&entry_key(txid)).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let bytes: [u8; 4] = bytes.try_into().map_err(|_| "a damaged transaction index entry")?;
    Ok(Some(u32::from_le_bytes(bytes)))
}

/// Index on from where it stopped, at most [`PAGES_PER_TURN`] pages. Takes
/// the node's gate one page at a time. `Ok(true)` once it reaches the tip.
pub fn catch_up(state: &NodeState) -> Result<bool, String> {
    let storage = &state.storage;
    let (mut from, mut checkpoints) = match cursor(storage)? {
        None => (1, Vec::new()),
        Some(cursor) => {
            let canonical = |height: u32| {
                stark_api::scan_page_of(state, Some(height), Some(1))
                    .ok()
                    .and_then(|(page, _)| page.blocks.into_iter().next().map(|b| b.hash))
            };
            rewind_target(&cursor, &canonical)
        }
    };
    for _ in 0..PAGES_PER_TURN {
        let (page, _) = stark_api::scan_page_of(state, Some(from), Some(MAX_SCAN_BLOCKS))?;
        let Some(last) = page.blocks.last() else {
            return Ok(true);
        };
        let mut entries: Vec<(String, [u8; 4])> = Vec::new();
        for block in &page.blocks {
            for tx in &block.transactions {
                entries.push((entry_key(&tx.txid), block.height.to_le_bytes()));
            }
            record_checkpoint(&mut checkpoints, block.height, &block.hash);
        }
        let cursor = serde_json::to_vec(&Cursor {
            height: last.height,
            hash: last.hash.clone(),
            checkpoints: checkpoints.clone(),
        })
        .map_err(|e| e.to_string())?;
        let mut writes: Vec<(&str, &[u8])> =
            entries.iter().map(|(key, height)| (key.as_str(), height.as_slice())).collect();
        writes.push((CURSOR_KEY, cursor.as_slice()));
        // The entries and the cursor together: a crash loses the page whole.
        storage.write_raw_batch(&writes, &[]).map_err(|e| e.to_string())?;
        from = last.height + 1;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_the_height_in_four_bytes_and_a_damaged_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let storage = RocksDbStorage::new(dir.path()).unwrap();
        let txid = [7u8; 32];
        assert_eq!(height_of(&storage, &txid).unwrap(), None);
        assert_eq!(indexed_height(&storage).unwrap(), None);
        storage.put_raw(&entry_key(&txid), 1234u32.to_le_bytes().to_vec()).unwrap();
        assert_eq!(height_of(&storage, &txid).unwrap(), Some(1234));
        storage.put_raw(&entry_key(&txid), vec![1, 2, 3]).unwrap();
        assert!(height_of(&storage, &txid).is_err());
    }

    #[test]
    fn rewind_handles_reorgs_deeper_than_100_blocks_and_legacy_cursors() {
        let mut cps = Vec::new();
        for h in (1..=500).step_by(1) {
            record_checkpoint(&mut cps, h, &format!("old-{h}"));
        }
        let cursor = Cursor {
            height: 500,
            hash: "old-500".into(),
            checkpoints: cps,
        };
        // Deep reorg at height 250 (> REWIND = 100): rewinds to the matching checkpoint at 201.
        let (from, kept) = rewind_target(&cursor, &|h| {
            Some(if h < 250 { format!("old-{h}") } else { format!("new-{h}") })
        });
        assert!(from <= 250 && from > 1, "expected rewind below fork, got {from}");
        assert_eq!(kept.last().map(|(h, _)| *h), Some(from - 1));

        // Reorg below every checkpoint (or legacy cursor with empty checkpoints) restarts from 1.
        let (from_all, kept_all) = rewind_target(&cursor, &|h| Some(format!("new-{h}")));
        assert_eq!((from_all, kept_all.len()), (1, 0));

        let legacy = Cursor {
            height: 500,
            hash: "old-500".into(),
            checkpoints: Vec::new(),
        };
        let (from_legacy, _) = rewind_target(&legacy, &|h| Some(format!("new-{h}")));
        assert_eq!(from_legacy, 1);

        // Thinning keeps checkpoints bounded across long chains.
        let mut many = Vec::new();
        for i in 1..=(MAX_CHECKPOINTS as u32 + 50) {
            record_checkpoint(&mut many, i * REWIND, &format!("h{i}"));
        }
        assert!(many.len() <= MAX_CHECKPOINTS);
    }
}
