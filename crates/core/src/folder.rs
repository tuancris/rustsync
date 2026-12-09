//! A synced folder on disk.
//!
//! * [`Folder::scan`] turns disk changes into new local versions.
//! * [`Folder::ingest`] stores an index update received from a peer.
//! * [`Folder::plan`] decides what to do for every path that differs.
//! * [`Folder::pull`] carries the plan out: downloads into a temporary file,
//!   verifies every block and the whole-file hash, and only then renames it
//!   into place. Replaced and deleted files go to the folder's trash.
//!
//! Safety rails:
//! * A folder whose root or `.rustsync` marker disappeared (unplugged drive,
//!   moved folder) refuses to scan or sync instead of deleting everything.
//! * The disk is re-checked against the index right before any change; a
//!   file edited meanwhile is left alone and rescanned.
//! * A plan that would delete more than half the files waits for approval.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::chunk;
use crate::id::{hex, DeviceId, FolderId};
use crate::ignore::Ignore;
use crate::paths::{self, to_disk};
use crate::planner::{decide, Decision};
use crate::record::{FileRecord, Kind};
use crate::store::{LocalEntry, Store};
use crate::trash;
use crate::vv::Causality;
use crate::META_DIR;

pub const MARKER: &str = "folder-id";
/// Deletions above this many files and above half the folder need approval.
pub const MASS_DELETE_MIN: usize = 10;
const BATCH_BYTES: u64 = 8 << 20;
const BATCH_BLOCKS: usize = 64;

/// One block to download.
#[derive(Clone, Debug)]
pub struct BlockRequest {
    /// Peers that have this exact file version.
    pub peers: Vec<DeviceId>,
    pub path: String,
    pub offset: u64,
    pub len: u32,
    pub hash: [u8; 32],
}

/// Where blocks come from: the network in the app, other folders in tests.
pub trait BlockSource: Sync {
    fn fetch(&self, folder: &FolderId, requests: &[BlockRequest]) -> Vec<Result<Vec<u8>, String>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    Added,
    Updated,
    Deleted,
    Conflict,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FolderEvent {
    pub kind: EventKind,
    pub path: String,
    /// Short id of the device that made the change.
    pub device: Option<u64>,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub struct ScanReport {
    pub changed: usize,
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    /// Files that changed while being hashed; scan again shortly.
    pub busy: usize,
    pub errors: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct PlannedItem {
    pub path: String,
    pub decision: Decision,
    pub sources: Vec<DeviceId>,
    pub local: Option<LocalEntry>,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub items: Vec<PlannedItem>,
    pub need_files: u64,
    pub need_bytes: u64,
    pub deletes: usize,
    pub errors: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct PullReport {
    pub events: Vec<FolderEvent>,
    pub errors: Vec<(String, String)>,
    /// Number of deletions waiting for approval.
    pub needs_confirm: Option<usize>,
    /// Something changed locally while syncing; scan before planning again.
    pub rescan: bool,
    pub applied: usize,
    pub fetched_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RootProblem {
    /// The folder path does not exist (unplugged drive, moved folder).
    Missing,
    /// The folder exists but its `.rustsync` marker is gone.
    MarkerMissing,
    /// The marker belongs to a different synced folder.
    WrongMarker,
}

impl std::fmt::Display for RootProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RootProblem::Missing => "folder not found",
            RootProblem::MarkerMissing => "folder marker (.rustsync) is missing",
            RootProblem::WrongMarker => "folder belongs to another sync folder",
        })
    }
}

impl std::error::Error for RootProblem {}

pub struct Folder {
    pub id: FolderId,
    pub root: PathBuf,
    pub me: DeviceId,
    /// Shown in conflict copy names.
    pub device_name: String,
    store: Store,
}

fn mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn is_exec(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_exec(_: &fs::Metadata) -> bool {
    false
}

fn ignored_any(ignore: &Ignore, key: &str, is_dir: bool) -> bool {
    let mut end = 0;
    while let Some(i) = key[end..].find('/') {
        if ignore.is_ignored(&key[..end + i], true) {
            return true;
        }
        end += i + 1;
    }
    ignore.is_ignored(key, is_dir)
}

fn under(key: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || key == prefix
        || (key.starts_with(prefix) && key.as_bytes().get(prefix.len()) == Some(&b'/'))
}

impl Folder {
    pub fn new(
        store: Store,
        id: FolderId,
        root: PathBuf,
        me: DeviceId,
        device_name: String,
    ) -> Folder {
        Folder {
            id,
            root,
            me,
            device_name,
            store,
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    fn meta_dir(&self) -> PathBuf {
        self.root.join(META_DIR)
    }

    /// Creates the folder (if needed) and its `.rustsync` marker.
    pub fn init(&self) -> Result<()> {
        paths::check_components(&self.root, &self.meta_dir().join(MARKER))?;
        fs::create_dir_all(&self.root)
            .with_context(|| format!("create {}", self.root.display()))?;
        let marker = self.meta_dir().join(MARKER);
        match fs::read_to_string(&marker) {
            Ok(text) if text.trim() == self.id.hex() => {}
            Ok(_) => bail!(RootProblem::WrongMarker),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_all(self.meta_dir())?;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&marker)?;
                file.write_all(self.id.hex().as_bytes())?;
                hide(&self.meta_dir());
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    pub fn check_root(&self) -> std::result::Result<(), RootProblem> {
        if !self.root.is_dir() || paths::check_components(&self.root, &self.root).is_err() {
            return Err(RootProblem::Missing);
        }
        let marker = self.meta_dir().join(MARKER);
        paths::check_components(&self.root, &marker).map_err(|_| RootProblem::MarkerMissing)?;
        match fs::read_to_string(marker) {
            Ok(text) if text.trim() == self.id.hex() => Ok(()),
            Ok(_) => Err(RootProblem::WrongMarker),
            Err(_) => Err(RootProblem::MarkerMissing),
        }
    }

    /// Explicit recovery for a missing marker on a folder that still exists.
    /// Require every indexed live entry to be present before allowing scans
    /// again, so a replacement or partially restored folder cannot create
    /// deletion records just because its marker was recreated.
    pub fn repair_marker(&self) -> Result<()> {
        match self.check_root() {
            Ok(()) => return Ok(()),
            Err(RootProblem::MarkerMissing) => {}
            Err(problem) => return Err(problem.into()),
        }
        let mut missing = false;
        let ignore = Ignore::load(&self.root);
        self.store.for_each_local(&self.id, |entry| {
            let record = entry.record;
            if record.deleted || missing {
                return;
            }
            let path = paths::to_disk(&self.root, entry.disk_path.as_deref().unwrap_or(&record.path));
            let dir = record.kind == Kind::Dir;
            missing = ignored_any(&ignore, &record.path, dir)
                || paths::check_components(&self.root, &path).is_err()
                || !fs::symlink_metadata(path).is_ok_and(|meta| {
                    if dir { meta.is_dir() } else { meta.is_file() }
                });
        })?;
        if missing {
            bail!("restore the missing synced files and folders before repairing the marker");
        }
        self.init()
    }

    // ------------------------------------------------------------ scanning

    /// Scans the whole folder (`None`) or only the given keys and their
    /// subtrees, recording new versions for anything that changed.
    pub fn scan(&self, only: Option<&[String]>) -> Result<ScanReport> {
        self.check_root()?;
        let ignore = Ignore::load(&self.root);
        let mut prefixes: Vec<String> = match only {
            None => vec![String::new()],
            Some(list) => {
                let mut v: Vec<String> = list.iter().filter(|k| !k.is_empty()).cloned().collect();
                if list.iter().any(|k| k.is_empty()) {
                    v = vec![String::new()];
                }
                v.sort();
                v.dedup();
                let mut minimal: Vec<String> = Vec::new();
                for k in v {
                    if !minimal.iter().any(|p| under(&k, p)) {
                        minimal.push(k);
                    }
                }
                minimal
            }
        };
        prefixes.retain(|p| p.is_empty() || !p.starts_with(META_DIR) || p.contains('/'));
        let mut scan = Scan {
            folder: self,
            ignore: &ignore,
            me: self.me.short(),
            report: ScanReport::default(),
            seen: HashSet::new(),
            unreadable: Vec::new(),
            new: Vec::new(),
            touched: Vec::new(),
        };
        for prefix in &prefixes {
            if prefix.is_empty() {
                scan.walk(String::new(), String::new());
            } else if !ignored_any(&ignore, prefix, true) || !ignored_any(&ignore, prefix, false) {
                let disk_rel = self
                    .store
                    .local(&self.id, prefix)?
                    .and_then(|e| e.disk_path)
                    .unwrap_or_else(|| prefix.clone());
                let path = to_disk(&self.root, &disk_rel);
                if let Err(e) = paths::check_components(&self.root, &path) {
                    scan.unreadable.push(prefix.clone());
                    scan.report.errors.push((prefix.clone(), e.to_string()));
                } else if let Ok(meta) = fs::symlink_metadata(&path) {
                    if meta.is_dir() && !ignored_any(&ignore, prefix, true) {
                        scan.visit_dir(prefix.clone(), disk_rel.clone())?;
                        scan.walk(prefix.clone(), disk_rel);
                    } else if meta.is_file() && !ignored_any(&ignore, prefix, false) {
                        scan.visit_file(prefix.clone(), disk_rel, &meta)?;
                    }
                }
            }
            scan.flush()?;
            // Anything indexed under this prefix that was not seen is gone.
            let mut gone = Vec::new();
            self.store.for_each_local_prefix(&self.id, prefix, |e| {
                let key = &e.record.path;
                if e.record.deleted || !under(key, prefix) || scan.seen.contains(key) {
                    return;
                }
                if scan.unreadable.iter().any(|u| under(key, u)) {
                    return;
                }
                if ignored_any(&ignore, key, e.record.kind == Kind::Dir) {
                    return; // newly ignored: stop syncing, never delete elsewhere
                }
                gone.push(e);
            })?;
            let now = crate::now_ms();
            for e in gone {
                let mut record = e.record;
                record.deleted = true;
                record.size = 0;
                record.hash = [0; 32];
                record.blocks.clear();
                record.version = record.version.bumped(scan.me);
                record.modified_by = scan.me;
                record.mtime = now;
                scan.report.changed += 1;
                scan.new.push(LocalEntry {
                    record,
                    disk_size: 0,
                    disk_mtime_ns: 0,
                    disk_path: None,
                });
            }
            scan.flush()?;
        }
        Ok(scan.report)
    }

    // ------------------------------------------------------------ peers

    /// Random id of this device's index for the folder; changes only if the
    /// index is recreated, telling peers to resend everything.
    pub fn epoch(&self) -> Result<u64> {
        let key = format!("epoch/{}", self.id.hex());
        let epoch = self.store.meta_u64(&key)?;
        if epoch != 0 {
            return Ok(epoch);
        }
        let epoch = rand::random::<u64>() | 1;
        self.store.set_meta_u64(&key, epoch)?;
        Ok(epoch)
    }

    pub fn local_seq(&self) -> Result<u64> {
        self.store.local_seq(&self.id)
    }

    pub fn local_since(&self, since: u64, limit: usize) -> Result<Vec<FileRecord>> {
        self.store.local_since(&self.id, since, limit)
    }

    /// `(epoch, seq)` of the peer's index we have stored.
    pub fn remote_progress(&self, peer: &DeviceId) -> Result<(u64, u64)> {
        let v = self
            .store
            .meta_get(&format!("rprog/{}/{}", self.id.hex(), peer.hex()))?;
        Ok(match v {
            Some(b) if b.len() == 16 => (
                u64::from_be_bytes(b[..8].try_into().unwrap()),
                u64::from_be_bytes(b[8..].try_into().unwrap()),
            ),
            _ => (0, 0),
        })
    }

    /// Stores records a peer sent. A different `epoch` means the peer rebuilt
    /// its index, so whatever we had from it is discarded first.
    pub fn ingest(&self, peer: &DeviceId, epoch: u64, records: &[FileRecord]) -> Result<()> {
        let (known_epoch, mut seq) = self.remote_progress(peer)?;
        if known_epoch != epoch {
            self.store.clear_remote(&self.id, peer)?;
            seq = 0;
        }
        let valid: Vec<FileRecord> = records
            .iter()
            .filter(|r| paths::problem_for(&r.path, false, false).is_none())
            .cloned()
            .collect();
        self.store.put_remote(&self.id, peer, &valid)?;
        seq = records.iter().map(|r| r.seq).max().unwrap_or(0).max(seq);
        let mut b = epoch.to_be_bytes().to_vec();
        b.extend_from_slice(&seq.to_be_bytes());
        self.store
            .meta_set(&format!("rprog/{}/{}", self.id.hex(), peer.hex()), &b)
    }

    pub fn forget_peer(&self, peer: &DeviceId) -> Result<()> {
        self.store.clear_remote(&self.id, peer)?;
        self.store
            .meta_set(&format!("rprog/{}/{}", self.id.hex(), peer.hex()), &[])
    }

    // ------------------------------------------------------------ planning

    pub fn plan(&self, peers: &[DeviceId]) -> Result<Plan> {
        let ignore = Ignore::load(&self.root);
        let mut candidates = BTreeSet::new();
        for peer in peers {
            self.store.for_each_remote(&self.id, peer, |r| {
                let differs = match self.store.local(&self.id, &r.path) {
                    Ok(Some(l)) => !matches!(
                        l.record.version.compare(&r.version),
                        Causality::Newer | Causality::Equal
                    ),
                    Ok(None) => true,
                    Err(_) => false,
                };
                if differs {
                    candidates.insert(r.path);
                }
            })?;
        }

        let mut plan = Plan::default();
        let mut folded: Option<HashMap<String, String>> = None;
        for path in candidates {
            if ignored_any(&ignore, &path, false) && ignored_any(&ignore, &path, true) {
                continue;
            }
            let local = self.store.local(&self.id, &path)?;
            let mut remotes = Vec::new();
            for peer in peers {
                if let Some(r) = self.store.remote(&self.id, peer, &path)? {
                    remotes.push((*peer, r));
                }
            }
            let refs: Vec<&FileRecord> = remotes.iter().map(|(_, r)| r).collect();
            let decision = decide(local.as_ref().map(|l| &l.record), &refs);
            let creates = matches!(decision, Decision::Fetch { .. } | Decision::MakeDir { .. });
            if matches!(decision, Decision::Nothing) {
                continue;
            }
            if let Decision::Fetch { record, .. } | Decision::MakeDir { record, .. } = &decision {
                if ignored_any(&ignore, &path, record.kind == Kind::Dir) {
                    continue;
                }
            }
            if !matches!(decision, Decision::Adopt(_)) {
                if let Some(problem) = paths::problem(&path) {
                    plan.errors.push((path, problem.to_string()));
                    continue;
                }
            }
            let new_name = local.as_ref().is_none_or(|l| l.record.deleted);
            if creates && new_name && paths::case_insensitive_fs() {
                let map = folded.get_or_insert_with(|| {
                    let mut m = HashMap::new();
                    let _ = self.store.for_each_local(&self.id, |e| {
                        if !e.record.deleted {
                            m.insert(paths::fold_case(&e.record.path), e.record.path);
                        }
                    });
                    m
                });
                let f = paths::fold_case(&path);
                match map.get(&f) {
                    Some(other) if *other != path => {
                        plan.errors.push((
                            path,
                            format!("name differs only in letter case from \"{other}\""),
                        ));
                        continue;
                    }
                    _ => {
                        map.insert(f, path.clone());
                    }
                }
            }
            let mut sources = Vec::new();
            match &decision {
                Decision::Fetch { record, .. } => {
                    for (peer, r) in &remotes {
                        if r.is_live_file() && r.hash == record.hash && r.size == record.size {
                            sources.push(*peer);
                        }
                    }
                    plan.need_files += 1;
                    plan.need_bytes += record.size;
                }
                Decision::Delete(_) => {
                    if local.as_ref().is_some_and(|l| l.record.kind == Kind::File) {
                        plan.deletes += 1;
                    }
                }
                _ => {}
            }
            plan.items.push(PlannedItem {
                path,
                decision,
                sources,
                local,
            });
        }

        fn rank(item: &PlannedItem) -> (u8, i64) {
            let depth = paths::depth(&item.path) as i64;
            match &item.decision {
                Decision::Delete(_)
                    if item
                        .local
                        .as_ref()
                        .is_some_and(|l| l.record.kind == Kind::File) =>
                {
                    (0, 0)
                }
                Decision::Delete(_) => (1, -depth),
                Decision::MakeDir { .. } => (2, depth),
                Decision::Adopt(_) => (3, 0),
                _ => (4, 0),
            }
        }
        plan.items.sort_by_key(rank);
        Ok(plan)
    }

    // ------------------------------------------------------------ applying

    pub fn pull(
        &self,
        plan: &Plan,
        source: &dyn BlockSource,
        allow_mass_delete: bool,
    ) -> Result<PullReport> {
        self.check_root()?;
        let mut report = PullReport::default();
        for (path, error) in &plan.errors {
            report.errors.push((path.clone(), error.clone()));
        }
        let mut skip_deletes = false;
        if plan.deletes > MASS_DELETE_MIN && !allow_mass_delete {
            let mut live = 0usize;
            self.store.for_each_local(&self.id, |e| {
                if e.record.is_live_file() {
                    live += 1;
                }
            })?;
            if plan.deletes * 2 > live {
                skip_deletes = true;
                report.needs_confirm = Some(plan.deletes);
            }
        }
        let ignore = Ignore::load(&self.root);
        for item in &plan.items {
            if skip_deletes && matches!(item.decision, Decision::Delete(_)) {
                continue;
            }
            match self.apply(item, source, &ignore, &mut report) {
                Ok(true) => report.applied += 1,
                Ok(false) => report.rescan = true,
                Err(e) => {
                    report.errors.push((item.path.clone(), format!("{e:#}")));
                    report.events.push(FolderEvent {
                        kind: EventKind::Error,
                        path: item.path.clone(),
                        device: None,
                        detail: format!("{e:#}"),
                    });
                }
            }
        }
        Ok(report)
    }

    fn disk_rel(&self, local: Option<&LocalEntry>, key: &str) -> String {
        if let Some(path) = local.and_then(|l| l.disk_path.clone()) {
            return path;
        }
        let mut ancestor = paths::parent(key);
        while let Some(parent) = ancestor {
            if let Ok(Some(entry)) = self.store.local(&self.id, parent) {
                if let Some(disk_path) = entry.disk_path {
                    return format!("{disk_path}{}", &key[parent.len()..]);
                }
            }
            ancestor = paths::parent(parent);
        }
        key.to_string()
    }

    /// Does the disk still look the way the index says?
    fn unchanged(&self, local: Option<&LocalEntry>, key: &str) -> bool {
        let disk = to_disk(&self.root, &self.disk_rel(local, key));
        if paths::check_components(&self.root, &disk).is_err() {
            return false;
        }
        let meta = fs::symlink_metadata(&disk);
        let missing = meta
            .as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        match local.map(|l| (l, &l.record)) {
            None => missing,
            Some((_, r)) if r.deleted => missing,
            Some((_, r)) if r.kind == Kind::Dir => meta.map(|m| m.is_dir()).unwrap_or(false),
            Some((l, _)) => meta
                .map(|m| m.is_file() && m.len() == l.disk_size && mtime_ns(&m) == l.disk_mtime_ns)
                .unwrap_or(false),
        }
    }

    fn put(&self, entry: LocalEntry) -> Result<()> {
        self.store.put_local(&self.id, vec![entry])?;
        Ok(())
    }

    fn entry_from_disk(&self, record: FileRecord, disk_rel: &str, key: &str) -> Result<LocalEntry> {
        let meta = fs::symlink_metadata(to_disk(&self.root, disk_rel))?;
        Ok(LocalEntry {
            record,
            disk_size: if meta.is_file() { meta.len() } else { 0 },
            disk_mtime_ns: if meta.is_file() { mtime_ns(&meta) } else { 0 },
            disk_path: (disk_rel != key).then(|| disk_rel.to_string()),
        })
    }

    /// Renames the local file to a conflict copy and indexes it as a new file.
    fn keep_conflict_copy(&self, local: &LocalEntry, report: &mut PullReport) -> Result<()> {
        let disk_rel = self.disk_rel(Some(local), &local.record.path);
        let wanted = paths::conflict_name(
            &disk_rel,
            &self.device_name,
            crate::now_ms() + paths::local_offset_ms(),
        );
        let dest = trash::unique(to_disk(&self.root, &wanted));
        fs::rename(to_disk(&self.root, &disk_rel), &dest)?;
        let rel = dest.strip_prefix(&self.root)?;
        let key = paths::to_key(rel).ok_or_else(|| anyhow!("conflict name is not valid UTF-8"))?;
        let disk_rel_new = rel.to_string_lossy().replace('\\', "/");
        let me = self.me.short();
        let mut record = local.record.clone();
        record.path = key.clone();
        // The name may have been used (and deleted) before: continue its
        // history so the copy is newer than any old tombstone.
        let previous = self
            .store
            .local(&self.id, &key)?
            .map(|e| e.record.version)
            .unwrap_or_default();
        record.version = previous.bumped(me);
        record.modified_by = me;
        let entry = self.entry_from_disk(record, &disk_rel_new, &key)?;
        self.put(entry)?;
        report.events.push(FolderEvent {
            kind: EventKind::Conflict,
            path: key,
            device: Some(me),
            detail: local.record.path.clone(),
        });
        Ok(())
    }

    /// Returns `Ok(false)` when the disk changed under us and the item was skipped.
    fn apply(
        &self,
        item: &PlannedItem,
        source: &dyn BlockSource,
        ignore: &Ignore,
        report: &mut PullReport,
    ) -> Result<bool> {
        let key = &item.path;
        let local = item.local.as_ref();
        let disk_rel = self.disk_rel(local, key);
        let disk = to_disk(&self.root, &disk_rel);
        paths::check_components(&self.root, &disk)?;
        if !self.unchanged(local, key) {
            return Ok(false);
        }
        match &item.decision {
            Decision::Nothing => Ok(true),
            Decision::Adopt(record) => {
                let mut entry = match local {
                    Some(l) => l.clone(),
                    None => LocalEntry {
                        record: record.clone(),
                        disk_size: 0,
                        disk_mtime_ns: 0,
                        disk_path: None,
                    },
                };
                entry.record = record.clone();
                self.put(entry)?;
                Ok(true)
            }
            Decision::Delete(record) => {
                let l = local.ok_or_else(|| anyhow!("nothing to delete"))?;
                if l.record.kind == Kind::Dir {
                    match fs::remove_dir(&disk) {
                        Ok(()) => {}
                        Err(_) if only_ignored(&disk, key, ignore) => {
                            trash::move_to_trash(&self.root, &disk_rel)?;
                        }
                        // Still has files we sync: they keep the folder alive.
                        Err(_) => {}
                    }
                } else {
                    trash::move_to_trash(&self.root, &disk_rel)?;
                }
                self.put(LocalEntry {
                    record: record.clone(),
                    disk_size: 0,
                    disk_mtime_ns: 0,
                    disk_path: None,
                })?;
                report.events.push(FolderEvent {
                    kind: EventKind::Deleted,
                    path: key.clone(),
                    device: Some(record.modified_by),
                    detail: String::new(),
                });
                Ok(true)
            }
            Decision::MakeDir {
                record,
                conflict_copy,
            } => {
                if let Some(l) = local.filter(|l| l.record.is_live_file()) {
                    if *conflict_copy {
                        self.keep_conflict_copy(l, report)?;
                    } else {
                        trash::move_to_trash(&self.root, &disk_rel)?;
                    }
                }
                fs::create_dir_all(&disk)?;
                let entry = self.entry_from_disk(record.clone(), &disk_rel, key)?;
                self.put(entry)?;
                Ok(true)
            }
            Decision::Fetch {
                record,
                conflict_copy,
            } => self.fetch(item, record, *conflict_copy, source, report),
        }
    }

    fn tmp_path(&self, record: &FileRecord) -> PathBuf {
        self.meta_dir()
            .join("tmp")
            .join(format!("{}.tmp", &hex(&record.hash)[..32]))
    }

    fn fetch(
        &self,
        item: &PlannedItem,
        record: &FileRecord,
        conflict_copy: bool,
        source: &dyn BlockSource,
        report: &mut PullReport,
    ) -> Result<bool> {
        let key = &item.path;
        let local = item.local.as_ref();
        let disk_rel = self.disk_rel(local, key);
        let dest = to_disk(&self.root, &disk_rel);
        let tmp = self.tmp_path(record);
        paths::check_components(&self.root, &tmp)?;
        fs::create_dir_all(tmp.parent().unwrap())?;
        let mut out = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&tmp)?;
        let existing_len = out.metadata()?.len();

        // Blocks we already have: the old local version of this file.
        let mut reuse: HashMap<[u8; 32], u64> = HashMap::new();
        let old_file = match local {
            Some(l) if l.record.is_live_file() => {
                for (off, b) in l.record.block_offsets() {
                    reuse.entry(b.hash).or_insert(off);
                }
                fs::File::open(&dest).ok()
            }
            _ => None,
        };
        let mut old_file = old_file;

        let mut pending: Vec<BlockRequest> = Vec::new();
        let mut buf = Vec::new();
        for (offset, block) in record.block_offsets() {
            let len = block.len as usize;
            // Already downloaded in an interrupted earlier attempt?
            if offset + len as u64 <= existing_len {
                buf.resize(len, 0);
                out.seek(SeekFrom::Start(offset))?;
                if out.read_exact(&mut buf).is_ok() && chunk::block_hash(&buf) == block.hash {
                    continue;
                }
            }
            if let (Some(&at), Some(f)) = (reuse.get(&block.hash), old_file.as_mut()) {
                buf.resize(len, 0);
                if f.seek(SeekFrom::Start(at)).is_ok()
                    && f.read_exact(&mut buf).is_ok()
                    && chunk::block_hash(&buf) == block.hash
                {
                    out.seek(SeekFrom::Start(offset))?;
                    out.write_all(&buf)?;
                    continue;
                }
            }
            pending.push(BlockRequest {
                peers: item.sources.clone(),
                path: key.clone(),
                offset,
                len: block.len,
                hash: block.hash,
            });
        }
        drop(old_file);

        if !pending.is_empty() && item.sources.is_empty() {
            bail!("no connected device has this version");
        }
        let mut start = 0;
        while start < pending.len() {
            let mut end = start;
            let mut bytes = 0u64;
            while end < pending.len()
                && end - start < BATCH_BLOCKS
                && (bytes < BATCH_BYTES || end == start)
            {
                bytes += pending[end].len as u64;
                end += 1;
            }
            let batch = &pending[start..end];
            let results = source.fetch(&self.id, batch);
            for (req, result) in batch.iter().zip(results) {
                let data = result.map_err(|e| anyhow!("download failed: {e}"))?;
                if data.len() != req.len as usize || chunk::block_hash(&data) != req.hash {
                    bail!("a downloaded block failed verification");
                }
                out.seek(SeekFrom::Start(req.offset))?;
                out.write_all(&data)?;
                report.fetched_bytes += data.len() as u64;
            }
            start = end;
        }
        out.set_len(record.size)?;
        out.sync_all()?;
        drop(out);

        let mut digest = blake3::Hasher::new();
        let complete = fs::File::open(&tmp)?;
        let actual_size = complete.metadata()?.len();
        digest.update_reader(complete)?;
        if digest.finalize().as_bytes() != &record.hash || actual_size != record.size {
            let _ = fs::remove_file(&tmp);
            bail!("downloaded file failed verification");
        }
        // Last look before replacing anything: edited meanwhile? Leave it.
        if !self.unchanged(local, key) {
            return Ok(false);
        }

        let mut moved_old: Option<PathBuf> = None;
        match local {
            Some(l) if l.record.is_live_file() => {
                if conflict_copy {
                    self.keep_conflict_copy(l, report)?;
                } else {
                    moved_old = Some(trash::move_to_trash(&self.root, &disk_rel)?);
                }
            }
            Some(l) if !l.record.deleted && l.record.kind == Kind::Dir => {
                fs::remove_dir(&dest)
                    .map_err(|_| anyhow!("a folder with this name still has files"))?;
            }
            _ => {}
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Err(e) = fs::rename(&tmp, &dest) {
            if let Some(old) = moved_old {
                let _ = fs::rename(old, &dest);
            }
            return Err(e).context("could not move the downloaded file into place");
        }
        if record.mtime > 0 {
            if let Ok(f) = fs::OpenOptions::new().write(true).open(&dest) {
                let _ = f.set_modified(UNIX_EPOCH + Duration::from_millis(record.mtime as u64));
            }
        }
        #[cfg(unix)]
        if record.exec {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o755));
        }
        let entry = self.entry_from_disk(record.clone(), &disk_rel, key)?;
        self.put(entry)?;
        let existed = local.is_some_and(|l| !l.record.deleted);
        report.events.push(FolderEvent {
            kind: if existed {
                EventKind::Updated
            } else {
                EventKind::Added
            },
            path: key.clone(),
            device: Some(record.modified_by),
            detail: String::new(),
        });
        Ok(true)
    }

    /// Serves a block of the current local version to a peer.
    pub fn read_block(&self, key: &str, offset: u64, len: u32, hash: &[u8; 32]) -> Result<Vec<u8>> {
        self.check_root()?;
        if len > fastcdc::v2020::MAXIMUM_MAX as u32 {
            bail!("block too large");
        }
        let entry = self
            .store
            .local(&self.id, key)?
            .ok_or_else(|| anyhow!("unknown file"))?;
        if !entry.record.is_live_file() {
            bail!("file was deleted");
        }
        let disk = to_disk(&self.root, &self.disk_rel(Some(&entry), key));
        paths::check_components(&self.root, &disk)?;
        let mut f = fs::File::open(disk)?;
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0; len as usize];
        f.read_exact(&mut buf)?;
        if chunk::block_hash(&buf) != *hash {
            bail!("file changed");
        }
        Ok(buf)
    }

    // ------------------------------------------------------------ status

    pub fn totals(&self) -> Result<(u64, u64)> {
        let (mut files, mut bytes) = (0, 0);
        self.store.for_each_local(&self.id, |e| {
            if e.record.is_live_file() {
                files += 1;
                bytes += e.record.size;
            }
        })?;
        Ok((files, bytes))
    }

    /// Removes old temporary downloads and expired trash.
    pub fn housekeeping(&self, trash_days: u32) {
        if self.check_root().is_err() {
            return;
        }
        trash::purge(&self.root, trash_days);
        let temp = self.meta_dir().join("tmp");
        if paths::check_components(&self.root, &temp).is_err() {
            return;
        }
        if let Ok(entries) = fs::read_dir(temp) {
            let week = SystemTime::now() - Duration::from_secs(7 * 86_400);
            for e in entries.flatten() {
                if e.metadata()
                    .and_then(|m| m.modified())
                    .map(|t| t < week)
                    .unwrap_or(false)
                {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
}

/// True when a directory contains only ignored entries (e.g. `.DS_Store`).
fn only_ignored(dir: &Path, key: &str, ignore: &Ignore) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().all(|e| {
        let name = e.file_name().to_string_lossy().to_string();
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        ignore.is_ignored(&format!("{key}/{name}"), is_dir)
    })
}

#[cfg(windows)]
fn hide(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe extern "system" {
        fn SetFileAttributesW(name: *const u16, attrs: u32) -> i32;
    }
    unsafe {
        SetFileAttributesW(wide.as_ptr(), 0x2); // FILE_ATTRIBUTE_HIDDEN
    }
}

#[cfg(not(windows))]
fn hide(_: &Path) {}

struct Scan<'a> {
    folder: &'a Folder,
    ignore: &'a Ignore,
    me: u64,
    report: ScanReport,
    seen: HashSet<String>,
    unreadable: Vec<String>,
    new: Vec<LocalEntry>,
    touched: Vec<LocalEntry>,
}

impl Scan<'_> {
    fn flush(&mut self) -> Result<()> {
        if !self.new.is_empty() {
            self.folder
                .store
                .put_local(&self.folder.id, std::mem::take(&mut self.new))?;
        }
        if !self.touched.is_empty() {
            self.folder
                .store
                .touch_local(&self.folder.id, std::mem::take(&mut self.touched))?;
        }
        Ok(())
    }

    fn walk(&mut self, key: String, disk_rel: String) {
        let mut stack = vec![(key, disk_rel)];
        while let Some((key, disk_rel)) = stack.pop() {
            let dir = to_disk(&self.folder.root, &disk_rel);
            let entries = match fs::read_dir(&dir) {
                Ok(e) => e,
                Err(e) => {
                    self.unreadable.push(key.clone());
                    self.report.errors.push((key, e.to_string()));
                    continue;
                }
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    self.unreadable.push(key.clone());
                    continue;
                };
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    self.report.errors.push((
                        format!("{key}/{}", name.to_string_lossy()),
                        "name is not valid Unicode".into(),
                    ));
                    continue;
                };
                if key.is_empty() && name.eq_ignore_ascii_case(META_DIR) {
                    continue;
                }
                let child_disk = if disk_rel.is_empty() {
                    name.to_string()
                } else {
                    format!("{disk_rel}/{name}")
                };
                let Some(child_key) = paths::to_key(Path::new(&child_disk)) else {
                    continue;
                };
                let meta = match fs::symlink_metadata(entry.path()) {
                    Ok(meta) if !paths::is_link(&meta) => meta,
                    Ok(_) => {
                        self.unreadable.push(child_key);
                        continue;
                    }
                    Err(e) => {
                        self.report.errors.push((child_key.clone(), e.to_string()));
                        self.unreadable.push(child_key);
                        continue;
                    }
                };
                let result = if meta.is_dir() {
                    if self.ignore.is_ignored(&child_key, true) {
                        continue;
                    }
                    let r = self.visit_dir(child_key.clone(), child_disk.clone());
                    stack.push((child_key.clone(), child_disk));
                    r
                } else if meta.is_file() {
                    if self.ignore.is_ignored(&child_key, false) {
                        continue;
                    }
                    self.visit_file(child_key.clone(), child_disk, &meta)
                } else {
                    continue;
                };
                if let Err(e) = result {
                    self.report.errors.push((child_key, format!("{e:#}")));
                }
                if self.new.len() + self.touched.len() >= 500 {
                    if let Err(e) = self.flush() {
                        self.report.errors.push((String::new(), format!("{e:#}")));
                    }
                }
            }
        }
    }

    fn mark_seen(&mut self, key: &str) -> bool {
        if !self.seen.insert(key.to_string()) {
            self.report.errors.push((
                key.to_string(),
                "two names differ only in Unicode form".into(),
            ));
            return false;
        }
        true
    }

    fn visit_dir(&mut self, key: String, disk_rel: String) -> Result<()> {
        if !self.mark_seen(&key) {
            return Ok(());
        }
        self.report.dirs += 1;
        let existing = self.folder.store.local(&self.folder.id, &key)?;
        if existing
            .as_ref()
            .is_some_and(|e| !e.record.deleted && e.record.kind == Kind::Dir)
        {
            return Ok(());
        }
        let version = existing
            .map(|e| e.record.version)
            .unwrap_or_default()
            .bumped(self.me);
        self.report.changed += 1;
        self.new.push(LocalEntry {
            record: FileRecord {
                path: key.clone(),
                kind: Kind::Dir,
                deleted: false,
                size: 0,
                mtime: crate::now_ms(),
                exec: false,
                hash: [0; 32],
                blocks: Vec::new(),
                version,
                modified_by: self.me,
                seq: 0,
            },
            disk_size: 0,
            disk_mtime_ns: 0,
            disk_path: (disk_rel != key).then_some(disk_rel),
        });
        Ok(())
    }

    fn visit_file(&mut self, key: String, disk_rel: String, meta: &fs::Metadata) -> Result<()> {
        if !self.mark_seen(&key) {
            return Ok(());
        }
        let size = meta.len();
        let mtime = mtime_ns(meta);
        self.report.files += 1;
        self.report.bytes += size;
        let existing = self.folder.store.local(&self.folder.id, &key)?;
        if let Some(e) = &existing {
            if e.record.is_live_file() && e.disk_size == size && e.disk_mtime_ns == mtime {
                return Ok(());
            }
        }
        let path = to_disk(&self.folder.root, &disk_rel);
        let hashed = chunk::hash_file(&path)?;
        let after = fs::symlink_metadata(&path)?;
        if after.len() != size || mtime_ns(&after) != mtime || hashed.size != size {
            self.report.busy += 1;
            return Ok(());
        }
        let disk_path = (disk_rel != key).then_some(disk_rel);
        if let Some(mut e) = existing.clone() {
            if e.record.is_live_file() && e.record.hash == hashed.hash {
                e.disk_size = size;
                e.disk_mtime_ns = mtime;
                e.disk_path = disk_path;
                self.touched.push(e);
                return Ok(());
            }
        }
        let version = existing
            .map(|e| e.record.version)
            .unwrap_or_default()
            .bumped(self.me);
        self.report.changed += 1;
        self.new.push(LocalEntry {
            record: FileRecord {
                path: key,
                kind: Kind::File,
                deleted: false,
                size,
                mtime: mtime / 1_000_000,
                exec: is_exec(meta),
                hash: hashed.hash,
                blocks: hashed.blocks,
                version,
                modified_by: self.me,
                seq: 0,
            },
            disk_size: size,
            disk_mtime_ns: mtime,
            disk_path,
        });
        Ok(())
    }
}
