//! Multi-device simulation: several "devices" (folder + index each) in one
//! process, a fake network that copies indexes and serves blocks, and
//! invariants checked after every sync:
//!
//! * every device ends with an identical tree;
//! * every content a device wrote before a sync still exists afterwards
//!   (at its path or as a conflict copy) unless the same device replaced it;
//! * each device's index matches its disk.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rustsync_core::folder::{BlockRequest, BlockSource, Folder, PullReport};
use rustsync_core::{DeviceId, FolderId, Store};

struct Device {
    id: DeviceId,
    folder: Folder,
    _dir: tempfile::TempDir,
}

impl Device {
    fn root(&self) -> &Path {
        &self.folder.root
    }
}

struct Net<'a> {
    devices: &'a [Device],
    /// Fail every request after this many blocks (simulates a dropped link).
    fail_after: Option<std::cell::Cell<usize>>,
}

// Single-threaded tests only.
unsafe impl Sync for Net<'_> {}

impl BlockSource for Net<'_> {
    fn fetch(&self, _folder: &FolderId, requests: &[BlockRequest]) -> Vec<Result<Vec<u8>, String>> {
        requests
            .iter()
            .map(|r| {
                if let Some(left) = &self.fail_after {
                    if left.get() == 0 {
                        return Err("link down".into());
                    }
                    left.set(left.get() - 1);
                }
                for peer in &r.peers {
                    let d = self.devices.iter().find(|d| d.id == *peer).unwrap();
                    if let Ok(data) = d.folder.read_block(&r.path, r.offset, r.len, &r.hash) {
                        return Ok(data);
                    }
                }
                Err("not available".into())
            })
            .collect()
    }
}

fn devices(n: usize) -> Vec<Device> {
    let folder_id = FolderId([9; 16]);
    (0..n)
        .map(|i| {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(&dir.path().join("index.redb")).unwrap();
            let mut key = [0u8; 32];
            key[0] = (i as u8 + 1) * 17;
            key[31] = i as u8;
            let id = DeviceId(key);
            let folder = Folder::new(
                store,
                folder_id,
                dir.path().join("data"),
                id,
                format!("Dev{i}"),
            );
            folder.init().unwrap();
            Device {
                id,
                folder,
                _dir: dir,
            }
        })
        .collect()
}

/// Copies new index entries from `from` to `to`.
fn exchange(from: &Device, to: &Device) {
    let (_, since) = to.folder.remote_progress(&from.id).unwrap();
    let epoch = from.folder.epoch().unwrap();
    let records = from.folder.local_since(since, usize::MAX).unwrap();
    to.folder.ingest(&from.id, epoch, &records).unwrap();
}

/// One round: every device scans, indexes flow along `links`, every device
/// pulls. Returns whether anything changed.
fn round(
    devs: &[Device],
    links: &[(usize, usize)],
    allow_deletes: bool,
) -> (bool, Vec<PullReport>) {
    let mut changed = false;
    for d in devs {
        let r = d.folder.scan(None).unwrap();
        changed |= r.changed > 0;
    }
    for &(a, b) in links {
        exchange(&devs[a], &devs[b]);
        exchange(&devs[b], &devs[a]);
    }
    let net = Net {
        devices: devs,
        fail_after: None,
    };
    let mut reports = Vec::new();
    for (i, d) in devs.iter().enumerate() {
        let peers: Vec<DeviceId> = links
            .iter()
            .filter_map(|&(a, b)| {
                if a == i {
                    Some(devs[b].id)
                } else if b == i {
                    Some(devs[a].id)
                } else {
                    None
                }
            })
            .collect();
        let plan = d.folder.plan(&peers).unwrap();
        let report = d.folder.pull(&plan, &net, allow_deletes).unwrap();
        changed |= report.applied > 0;
        reports.push(report);
    }
    (changed, reports)
}

fn all_links(n: usize) -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    for a in 0..n {
        for b in a + 1..n {
            v.push((a, b));
        }
    }
    v
}

fn converge(devs: &[Device]) -> Vec<PullReport> {
    let links = all_links(devs.len());
    let mut all = Vec::new();
    let mut quiet = 0;
    for _ in 0..30 {
        let (changed, reports) = round(devs, &links, true);
        for r in &reports {
            assert!(r.errors.is_empty(), "sync errors: {:?}", r.errors);
        }
        all.extend(reports);
        quiet = if changed { 0 } else { quiet + 1 };
        if quiet >= 2 {
            return all;
        }
    }
    panic!("devices did not converge");
}

/// Relative path → content for every file (dirs as `None`).
fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        for e in fs::read_dir(&dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if prefix.is_empty() && name == ".rustsync" {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if e.file_type().unwrap().is_dir() {
                out.insert(rel.clone(), None);
                stack.push((e.path(), rel));
            } else {
                out.insert(rel, Some(fs::read(e.path()).unwrap()));
            }
        }
    }
    out
}

fn assert_identical(devs: &[Device]) {
    let first = tree(devs[0].root());
    for d in &devs[1..] {
        let t = tree(d.root());
        if t != first {
            let a: HashSet<_> = first.keys().collect();
            let b: HashSet<_> = t.keys().collect();
            panic!(
                "trees differ\nonly on dev0: {:?}\nonly on other: {:?}",
                a.difference(&b).collect::<Vec<_>>(),
                b.difference(&a).collect::<Vec<_>>()
            );
        }
    }
}

fn write(d: &Device, rel: &str, content: &[u8]) {
    let p = d.root().join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, content).unwrap();
    bump_mtime(&p);
}

/// File systems with coarse timestamps could hide a quick rewrite.
fn bump_mtime(p: &PathBuf) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TICK: AtomicU64 = AtomicU64::new(1);
    let t = std::time::UNIX_EPOCH
        + std::time::Duration::from_secs(1_800_000_000 + TICK.fetch_add(1, Ordering::Relaxed));
    let f = fs::OpenOptions::new().write(true).open(p).unwrap();
    f.set_modified(t).unwrap();
}

fn read(d: &Device, rel: &str) -> Option<Vec<u8>> {
    fs::read(d.root().join(rel)).ok()
}

fn conflict_files(d: &Device) -> Vec<String> {
    tree(d.root())
        .into_keys()
        .filter(|k| k.contains("(conflict "))
        .collect()
}

#[test]
fn files_propagate_update_and_delete() {
    let devs = devices(2);
    write(&devs[0], "docs/a.txt", b"hello");
    write(&devs[0], "empty-dir/.keep", b"");
    fs::create_dir_all(devs[0].root().join("really-empty")).unwrap();
    converge(&devs);
    assert_eq!(read(&devs[1], "docs/a.txt").unwrap(), b"hello");
    assert!(devs[1].root().join("really-empty").is_dir());
    assert_identical(&devs);

    write(&devs[1], "docs/a.txt", b"hello world");
    converge(&devs);
    assert_eq!(read(&devs[0], "docs/a.txt").unwrap(), b"hello world");

    fs::remove_file(devs[0].root().join("docs/a.txt")).unwrap();
    converge(&devs);
    assert!(read(&devs[1], "docs/a.txt").is_none());
    // The replaced and the deleted versions are both in device 1's trash.
    let trash = rustsync_core::trash::list(devs[1].root());
    assert!(trash.iter().any(|t| t.path == "docs/a.txt"), "{trash:?}");
    assert_identical(&devs);
}

#[test]
fn concurrent_edits_produce_one_conflict_copy() {
    let devs = devices(2);
    write(&devs[0], "report.docx", b"base");
    converge(&devs);
    write(&devs[0], "report.docx", b"edit from zero");
    write(&devs[1], "report.docx", b"edit from one, longer");
    converge(&devs);
    assert_identical(&devs);
    let conflicts = conflict_files(&devs[0]);
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    let contents: HashSet<Vec<u8>> = [
        read(&devs[0], "report.docx").unwrap(),
        read(&devs[0], &conflicts[0]).unwrap(),
    ]
    .into();
    assert!(contents.contains(&b"edit from zero"[..].to_vec()));
    assert!(contents.contains(&b"edit from one, longer"[..].to_vec()));
}

#[test]
fn edit_beats_concurrent_delete() {
    let devs = devices(3);
    write(&devs[0], "notes/todo.md", b"v1");
    converge(&devs);
    fs::remove_dir_all(devs[1].root().join("notes")).unwrap();
    write(&devs[2], "notes/todo.md", b"v2 important");
    converge(&devs);
    assert_identical(&devs);
    for d in &devs {
        assert_eq!(read(d, "notes/todo.md").unwrap(), b"v2 important");
    }
}

#[test]
fn mass_delete_waits_for_approval() {
    let devs = devices(2);
    for i in 0..30 {
        write(&devs[0], &format!("f{i}.txt"), format!("{i}").as_bytes());
    }
    converge(&devs);
    for i in 0..25 {
        fs::remove_file(devs[0].root().join(format!("f{i}.txt"))).unwrap();
    }
    let (_, reports) = round(&devs, &[(0, 1)], false);
    assert_eq!(reports[1].needs_confirm, Some(25));
    assert!(
        read(&devs[1], "f0.txt").is_some(),
        "deleted without approval"
    );
    converge(&devs); // approval given
    assert!(read(&devs[1], "f0.txt").is_none());
    assert!(read(&devs[1], "f29.txt").is_some());
}

#[test]
fn missing_folder_never_becomes_mass_delete() {
    let devs = devices(2);
    write(&devs[0], "a.txt", b"precious");
    converge(&devs);
    // Simulate an unplugged drive: the folder vanishes.
    fs::rename(devs[1].root(), devs[1].root().with_extension("away")).unwrap();
    assert!(devs[1].folder.scan(None).is_err());
    fs::rename(devs[1].root().with_extension("away"), devs[1].root()).unwrap();
    // Marker removed (e.g. folder replaced by an empty one): also refused.
    fs::remove_dir_all(devs[1].root().join(".rustsync")).unwrap();
    assert!(devs[1].folder.scan(None).is_err());
    devs[1].folder.init().unwrap();
    converge(&devs);
    assert_eq!(read(&devs[0], "a.txt").unwrap(), b"precious");
}

#[test]
fn unicode_forms_are_one_file() {
    let devs = devices(2);
    let nfd = "Ta\u{300}i lie\u{323}\u{302}u.txt";
    write(&devs[0], nfd, b"mac style name");
    converge(&devs);
    assert_eq!(read(&devs[1], "Tài liệu.txt").unwrap(), b"mac style name");
    // Editing the NFD-named file on device 0 updates the same file.
    write(&devs[0], nfd, b"edited");
    converge(&devs);
    assert_eq!(read(&devs[1], "Tài liệu.txt").unwrap(), b"edited");
}

#[test]
fn case_only_collisions_are_reported_not_overwritten() {
    if !rustsync_core::paths::case_insensitive_fs() {
        return;
    }
    let devs = devices(2);
    write(&devs[0], "Readme.txt", b"zero");
    write(&devs[1], "README.txt", b"one");
    for d in &devs {
        d.folder.scan(None).unwrap();
    }
    exchange(&devs[0], &devs[1]);
    let plan = devs[1].folder.plan(&[devs[0].id]).unwrap();
    assert!(
        plan.errors.iter().any(|(p, _)| p == "Readme.txt"),
        "{:?}",
        plan.errors
    );
    assert_eq!(read(&devs[1], "README.txt").unwrap(), b"one");
}

#[test]
fn ignored_files_stay_local_and_survive_dir_delete() {
    let devs = devices(2);
    write(&devs[0], "photos/a.jpg", b"jpg");
    converge(&devs);
    write(&devs[1], "photos/.DS_Store", b"finder junk");
    write(&devs[1], "photos/Thumbs.db", b"windows junk");
    converge(&devs);
    assert!(read(&devs[0], "photos/.DS_Store").is_none());
    fs::remove_dir_all(devs[0].root().join("photos")).unwrap();
    converge(&devs);
    assert!(
        !devs[1].root().join("photos").exists(),
        "junk-only folder should go"
    );
    assert_identical(&devs);
}

#[test]
fn small_edit_to_large_file_transfers_little() {
    let devs = devices(2);
    let mut data = vec![0u8; 3 << 20];
    let mut x = 1u64;
    for b in data.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = x as u8;
    }
    write(&devs[0], "big.bin", &data);
    let first: u64 = converge(&devs).iter().map(|r| r.fetched_bytes).sum();
    assert_eq!(first, data.len() as u64);
    data.splice(1_500_000..1_500_000, b"inserted paragraph".iter().copied());
    write(&devs[0], "big.bin", &data);
    let second: u64 = converge(&devs).iter().map(|r| r.fetched_bytes).sum();
    assert!(
        second < 400_000,
        "transferred {second} bytes for a tiny edit"
    );
    assert_eq!(read(&devs[1], "big.bin").unwrap(), data);
}

#[test]
fn interrupted_download_resumes() {
    let devs = devices(2);
    let data: Vec<u8> = (0..2_000_000u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    write(&devs[0], "video.mp4", &data);
    devs[0].folder.scan(None).unwrap();
    exchange(&devs[0], &devs[1]);
    let plan = devs[1].folder.plan(&[devs[0].id]).unwrap();
    let flaky = Net {
        devices: &devs,
        fail_after: Some(std::cell::Cell::new(3)),
    };
    let report = devs[1].folder.pull(&plan, &flaky, true).unwrap();
    assert_eq!(report.errors.len(), 1);
    assert!(
        read(&devs[1], "video.mp4").is_none(),
        "partial file must not appear"
    );
    let net = Net {
        devices: &devs,
        fail_after: None,
    };
    let report = devs[1].folder.pull(&plan, &net, true).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(
        report.fetched_bytes < data.len() as u64,
        "should resume, fetched {}",
        report.fetched_bytes
    );
    assert_eq!(read(&devs[1], "video.mp4").unwrap(), data);
}

#[test]
fn file_edited_during_sync_is_not_overwritten() {
    let devs = devices(2);
    write(&devs[0], "a.txt", b"one");
    converge(&devs);
    write(&devs[0], "a.txt", b"remote edit");
    devs[0].folder.scan(None).unwrap();
    exchange(&devs[0], &devs[1]);
    let plan = devs[1].folder.plan(&[devs[0].id]).unwrap();
    // The user edits the file on device 1 after the plan was made.
    write(&devs[1], "a.txt", b"local edit not yet scanned");
    let net = Net {
        devices: &devs,
        fail_after: None,
    };
    let report = devs[1].folder.pull(&plan, &net, true).unwrap();
    assert!(report.rescan);
    assert_eq!(
        read(&devs[1], "a.txt").unwrap(),
        b"local edit not yet scanned"
    );
    converge(&devs);
    assert_identical(&devs);
    assert_eq!(conflict_files(&devs[0]).len(), 1);
}

#[test]
fn restore_from_trash_syncs_back() {
    let devs = devices(2);
    write(&devs[0], "keep/me.txt", b"bring me back");
    converge(&devs);
    fs::remove_file(devs[0].root().join("keep/me.txt")).unwrap();
    converge(&devs);
    let item = rustsync_core::trash::list(devs[1].root())
        .into_iter()
        .find(|t| t.path == "keep/me.txt")
        .unwrap();
    rustsync_core::trash::restore(devs[1].root(), &item).unwrap();
    converge(&devs);
    assert_eq!(read(&devs[0], "keep/me.txt").unwrap(), b"bring me back");
}

#[test]
fn index_reset_resends_everything() {
    let devs = devices(2);
    write(&devs[0], "a.txt", b"x");
    converge(&devs);
    // Device 1 sees device 0 with a brand-new epoch (index rebuilt).
    let records = devs[0].folder.local_since(0, usize::MAX).unwrap();
    devs[1].folder.ingest(&devs[0].id, 12345, &records).unwrap();
    assert_eq!(
        devs[1].folder.remote_progress(&devs[0].id).unwrap().0,
        12345
    );
    converge(&devs);
    assert_identical(&devs);
}

/// Random operations on random devices, sometimes partitioned, then a full
/// sync. Checks convergence and that no content written in a round is lost.
#[test]
fn randomized_multi_device() {
    let seeds: u64 = std::env::var("SIM_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    for seed in 1..=seeds {
        run_random(seed);
    }
}

fn run_random(seed: u64) {
    let mut rng = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    let mut next = move |n: u64| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng % n
    };
    let devs = devices(3);
    let names = [
        "a.txt",
        "b.txt",
        "dir/c.txt",
        "dir/sub/d.txt",
        "e/f.txt",
        "Tài liệu.docx",
    ];
    let mut counter = 0u32;
    let mut log: Vec<String> = Vec::new();
    for round_no in 0..12 {
        log.push(format!("-- round {round_no}"));
        // Contents written in this round, per device: these must survive.
        let mut written: Vec<Vec<u8>> = Vec::new();
        let mut last_write: HashMap<(usize, String), Vec<u8>> = HashMap::new();
        let ops = 1 + next(6);
        for _ in 0..ops {
            let d = next(3) as usize;
            let name = names[next(names.len() as u64) as usize];
            match next(10) {
                0..=5 => {
                    counter += 1;
                    let mut content =
                        format!("seed{seed} round{round_no} dev{d} #{counter} ").into_bytes();
                    content.extend(std::iter::repeat_n(b'x', next(3000) as usize));
                    write(&devs[d], name, &content);
                    log.push(format!("dev{d} write {name} #{counter}"));
                    last_write.insert((d, name.to_string()), content);
                }
                6..=7 => {
                    let _ = fs::remove_file(devs[d].root().join(name));
                    log.push(format!("dev{d} delete {name}"));
                    last_write.remove(&(d, name.to_string()));
                }
                8 => {
                    let _ = fs::remove_dir_all(devs[d].root().join("dir"));
                    log.push(format!("dev{d} rmdir dir"));
                    last_write.retain(|(dd, n), _| !(*dd == d && n.starts_with("dir/")));
                }
                _ => {
                    // Partial sync between two devices only.
                    let a = next(3) as usize;
                    let b = (a + 1 + next(2) as usize) % 3;
                    round(&devs, &[(a.min(b), a.max(b))], true);
                    log.push(format!("partial sync {a}<->{b}"));
                    // Writes before this partial sync may now be seen and
                    // legitimately replaced by another device; only writes
                    // after the last partial sync are guaranteed to survive.
                    last_write.clear();
                }
            }
        }
        written.extend(last_write.into_values());
        converge(&devs);
        assert_identical(&devs);
        let all: HashSet<Vec<u8>> = tree(devs[0].root()).into_values().flatten().collect();
        for content in &written {
            assert!(
                all.contains(content),
                "seed {seed} round {round_no}: lost content {:?}
{}
final: {:?}",
                String::from_utf8_lossy(&content[..content.len().min(40)]),
                log.join(
                    "
"
                ),
                tree(devs[0].root())
                    .into_iter()
                    .map(|(k, v)| (
                        k,
                        v.map(|v| String::from_utf8_lossy(&v[..v.len().min(30)]).to_string())
                    ))
                    .collect::<Vec<_>>()
            );
        }
        // Index must match disk: a fresh scan finds no changes.
        for d in &devs {
            assert_eq!(
                d.folder.scan(None).unwrap().changed,
                0,
                "seed {seed}: index out of date"
            );
        }
    }
}

#[test]
fn missing_marker_repair_requires_synced_files_to_still_exist() {
    let devices = devices(1);
    let device = &devices[0];
    let file = device.root().join("photo.jpg");
    fs::write(&file, b"photo").unwrap();
    device.folder.scan(None).unwrap();
    let seq = device.folder.local_seq().unwrap();
    let marker = device.root().join(rustsync_core::META_DIR).join("folder-id");
    fs::remove_file(&marker).unwrap();
    fs::remove_file(&file).unwrap();

    assert!(device.folder.scan(None).is_err());
    assert!(device.folder.repair_marker().is_err());
    assert!(!marker.exists());
    assert_eq!(device.folder.local_seq().unwrap(), seq);

    fs::write(&file, b"photo").unwrap();
    device.folder.repair_marker().unwrap();
    assert_eq!(device.folder.scan(None).unwrap().changed, 0);
    assert_eq!(device.folder.local_seq().unwrap(), seq);

    fs::write(&marker, FolderId([8; 16]).hex()).unwrap();
    assert!(device.folder.repair_marker().is_err());
    assert_eq!(fs::read_to_string(&marker).unwrap(), FolderId([8; 16]).hex());
}
