//! On-disk index (redb). Holds the local index of every folder, the latest
//! index received from each peer, and small counters. Nothing is kept in RAM
//! beyond redb's small page cache.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};

use crate::id::{DeviceId, FolderId};
use crate::record::FileRecord;

/// folder(16) + path → LocalEntry
const LOCAL: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local");
/// folder(16) + seq(8, big endian) → path
const LSEQ: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local_seq");
/// folder(16) + peer(32) + path → FileRecord
const REMOTE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("remote");
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");

/// What this device knows about a path in its own folder.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LocalEntry {
    pub record: FileRecord,
    /// Size and modification time (ns) seen on disk when last hashed, so an
    /// unchanged file is not hashed again.
    pub disk_size: u64,
    pub disk_mtime_ns: i64,
    /// Actual on-disk relative path when it differs from the NFC key.
    pub disk_path: Option<String>,
}

#[derive(Clone)]
pub struct Store {
    db: Arc<Database>,
}

fn local_key(folder: &FolderId, path: &str) -> Vec<u8> {
    let mut k = folder.0.to_vec();
    k.extend_from_slice(path.as_bytes());
    k
}

fn remote_prefix(folder: &FolderId, peer: &DeviceId) -> Vec<u8> {
    let mut k = folder.0.to_vec();
    k.extend_from_slice(&peer.0);
    k
}

fn seq_key(folder: &FolderId, seq: u64) -> Vec<u8> {
    let mut k = folder.0.to_vec();
    k.extend_from_slice(&seq.to_be_bytes());
    k
}

/// Smallest key strictly greater than every key starting with `prefix`.
fn prefix_end(prefix: &[u8]) -> Vec<u8> {
    let mut end = prefix.to_vec();
    while let Some(last) = end.pop() {
        if last < 0xff {
            end.push(last + 1);
            return end;
        }
    }
    vec![0xff; prefix.len() + 1]
}

fn enc<T: Serialize>(v: &T) -> Vec<u8> {
    postcard::to_stdvec(v).expect("serialize index entry")
}

fn dec<T: for<'a> Deserialize<'a>>(bytes: &[u8]) -> Result<T> {
    postcard::from_bytes(bytes).context("corrupt index entry")
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Database::builder()
            .set_cache_size(4 << 20)
            .create(path)
            .with_context(|| format!("open index {}", path.display()))?;
        let tx = db.begin_write()?;
        tx.open_table(LOCAL)?;
        tx.open_table(LSEQ)?;
        tx.open_table(REMOTE)?;
        tx.open_table(META)?;
        tx.commit()?;
        Ok(Store { db: Arc::new(db) })
    }

    // ---- small values ----

    pub fn meta_get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let tx = self.db.begin_read()?;
        let t = tx.open_table(META)?;
        let v = t.get(key)?.map(|v| v.value().to_vec());
        Ok(v)
    }

    pub fn meta_set(&self, key: &str, value: &[u8]) -> Result<()> {
        let tx = self.db.begin_write()?;
        tx.open_table(META)?.insert(key, value)?;
        tx.commit()?;
        Ok(())
    }

    pub fn meta_u64(&self, key: &str) -> Result<u64> {
        Ok(self
            .meta_get(key)?
            .and_then(|v| v.try_into().ok())
            .map(u64::from_be_bytes)
            .unwrap_or(0))
    }

    pub fn set_meta_u64(&self, key: &str, value: u64) -> Result<()> {
        self.meta_set(key, &value.to_be_bytes())
    }

    // ---- local index ----

    pub fn local(&self, folder: &FolderId, path: &str) -> Result<Option<LocalEntry>> {
        let tx = self.db.begin_read()?;
        let t = tx.open_table(LOCAL)?;
        let v = t
            .get(local_key(folder, path).as_slice())?
            .map(|v| dec(v.value()))
            .transpose();
        v
    }

    /// Calls `f` for every local entry of a folder, in path order.
    pub fn for_each_local(&self, folder: &FolderId, mut f: impl FnMut(LocalEntry)) -> Result<()> {
        let tx = self.db.begin_read()?;
        let t = tx.open_table(LOCAL)?;
        let start = folder.0.to_vec();
        let end = prefix_end(&start);
        for item in t.range(start.as_slice()..end.as_slice())? {
            let (_, v) = item?;
            f(dec(v.value())?);
        }
        Ok(())
    }

    /// Local entries whose key starts with `prefix` (callers filter for
    /// whole path components).
    pub fn for_each_local_prefix(
        &self,
        folder: &FolderId,
        prefix: &str,
        mut f: impl FnMut(LocalEntry),
    ) -> Result<()> {
        let tx = self.db.begin_read()?;
        let t = tx.open_table(LOCAL)?;
        let start = local_key(folder, prefix);
        let end = prefix_end(&start);
        for item in t.range(start.as_slice()..end.as_slice())? {
            let (_, v) = item?;
            f(dec(v.value())?);
        }
        Ok(())
    }

    /// Writes local entries, assigning each a fresh sequence number.
    pub fn put_local(&self, folder: &FolderId, entries: Vec<LocalEntry>) -> Result<u64> {
        let seq_name = format!("seq/{}", folder.hex());
        let tx = self.db.begin_write()?;
        let mut last;
        {
            let mut meta = tx.open_table(META)?;
            last = meta
                .get(seq_name.as_str())?
                .and_then(|v| v.value().try_into().ok())
                .map(u64::from_be_bytes)
                .unwrap_or(0);
            let mut local = tx.open_table(LOCAL)?;
            let mut lseq = tx.open_table(LSEQ)?;
            for mut entry in entries {
                let key = local_key(folder, &entry.record.path);
                let old_seq = local
                    .get(key.as_slice())?
                    .map(|v| dec::<LocalEntry>(v.value()))
                    .transpose()?
                    .map(|e| e.record.seq);
                if let Some(old) = old_seq {
                    lseq.remove(seq_key(folder, old).as_slice())?;
                }
                last += 1;
                entry.record.seq = last;
                lseq.insert(
                    seq_key(folder, last).as_slice(),
                    entry.record.path.as_bytes(),
                )?;
                local.insert(key.as_slice(), enc(&entry).as_slice())?;
            }
            meta.insert(seq_name.as_str(), last.to_be_bytes().as_slice())?;
        }
        tx.commit()?;
        Ok(last)
    }

    /// Updates disk metadata only, without a new version or sequence number.
    pub fn touch_local(&self, folder: &FolderId, entries: Vec<LocalEntry>) -> Result<()> {
        let tx = self.db.begin_write()?;
        {
            let mut local = tx.open_table(LOCAL)?;
            for entry in entries {
                local.insert(
                    local_key(folder, &entry.record.path).as_slice(),
                    enc(&entry).as_slice(),
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn local_seq(&self, folder: &FolderId) -> Result<u64> {
        self.meta_u64(&format!("seq/{}", folder.hex()))
    }

    /// Records changed after `since`, oldest first, at most `limit`.
    pub fn local_since(
        &self,
        folder: &FolderId,
        since: u64,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        let tx = self.db.begin_read()?;
        let lseq = tx.open_table(LSEQ)?;
        let local = tx.open_table(LOCAL)?;
        let start = seq_key(folder, since.saturating_add(1));
        let end = prefix_end(&folder.0);
        let mut out = Vec::new();
        for item in lseq.range(start.as_slice()..end.as_slice())? {
            let (_, path) = item?;
            let key = local_key(folder, std::str::from_utf8(path.value())?);
            if let Some(v) = local.get(key.as_slice())? {
                out.push(dec::<LocalEntry>(v.value())?.record);
            }
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    // ---- remote indexes ----

    pub fn remote(
        &self,
        folder: &FolderId,
        peer: &DeviceId,
        path: &str,
    ) -> Result<Option<FileRecord>> {
        let tx = self.db.begin_read()?;
        let t = tx.open_table(REMOTE)?;
        let mut key = remote_prefix(folder, peer);
        key.extend_from_slice(path.as_bytes());
        let v = t.get(key.as_slice())?.map(|v| dec(v.value())).transpose();
        v
    }

    pub fn for_each_remote(
        &self,
        folder: &FolderId,
        peer: &DeviceId,
        mut f: impl FnMut(FileRecord),
    ) -> Result<()> {
        let tx = self.db.begin_read()?;
        let t = tx.open_table(REMOTE)?;
        let start = remote_prefix(folder, peer);
        let end = prefix_end(&start);
        for item in t.range(start.as_slice()..end.as_slice())? {
            f(dec(item?.1.value())?);
        }
        Ok(())
    }

    pub fn put_remote(
        &self,
        folder: &FolderId,
        peer: &DeviceId,
        records: &[FileRecord],
    ) -> Result<()> {
        let tx = self.db.begin_write()?;
        {
            let mut t = tx.open_table(REMOTE)?;
            let prefix = remote_prefix(folder, peer);
            for r in records {
                let mut key = prefix.clone();
                key.extend_from_slice(r.path.as_bytes());
                t.insert(key.as_slice(), enc(r).as_slice())?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_remote(&self, folder: &FolderId, peer: &DeviceId) -> Result<()> {
        let tx = self.db.begin_write()?;
        {
            let mut t = tx.open_table(REMOTE)?;
            let start = remote_prefix(folder, peer);
            let end = prefix_end(&start);
            t.retain_in(start.as_slice()..end.as_slice(), |_, _| false)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets everything about a folder (local index, peers' indexes).
    pub fn drop_folder(&self, folder: &FolderId) -> Result<()> {
        let tx = self.db.begin_write()?;
        {
            let start = folder.0.to_vec();
            let end = prefix_end(&start);
            tx.open_table(LOCAL)?
                .retain_in(start.as_slice()..end.as_slice(), |_, _| false)?;
            tx.open_table(LSEQ)?
                .retain_in(start.as_slice()..end.as_slice(), |_, _| false)?;
            tx.open_table(REMOTE)?
                .retain_in(start.as_slice()..end.as_slice(), |_, _| false)?;
            let hex = folder.hex();
            let mut meta = tx.open_table(META)?;
            let keys: Vec<String> = meta
                .iter()?
                .filter_map(|i| i.ok())
                .map(|(k, _)| k.value().to_string())
                .filter(|k| k.contains(&hex))
                .collect();
            for k in keys {
                meta.remove(k.as_str())?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}
