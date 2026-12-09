//! The running sync node: one iroh endpoint, connections to paired devices,
//! and one worker per folder.
//!
//! Threads: a small tokio runtime (2 workers) for networking; scanning,
//! hashing and disk writes run on its blocking pool so the network stays
//! responsive.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use iroh::endpoint::{presets, Connection};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use rustsync_core::folder::{BlockRequest, BlockSource, EventKind as CoreEvent, Folder};
use rustsync_core::{paths, trash, DeviceId, FolderId, Store};
use tokio::sync::Notify;

use crate::api::*;
use crate::config::{Config, DeviceConf, FolderConf};
use crate::proto::*;
use crate::{identity, pairing};

const MAX_EVENTS: usize = 200;
const FULL_SCAN_EVERY: Duration = Duration::from_secs(5 * 60);
const BLOCK_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub struct NodeOptions {
    /// Where config, identity and index live.
    pub data_dir: PathBuf,
    /// Device name used on first start.
    pub default_name: String,
    /// Disable relays and DNS discovery (LAN / localhost tests).
    pub local_only: bool,
}

pub(crate) struct Peer {
    pub conn: Connection,
    /// True when the preferred dialer (smaller id) opened this connection.
    dialer_is_min: bool,
    pub name: String,
    pub shares: Vec<Share>,
}

#[derive(Default)]
struct Pending {
    full: bool,
    paths: HashSet<String>,
}

struct FolderRt {
    folder: Arc<Folder>,
    wake: Arc<Notify>,
    pending: Arc<Mutex<Pending>>,
    stop: Arc<AtomicBool>,
    done_bytes: Arc<AtomicU64>,
    allow_deletes: Arc<AtomicBool>,
    status: FolderStatus,
    _watcher: Option<notify::RecommendedWatcher>,
}

#[derive(Clone, Default)]
struct FolderStatus {
    state: Option<FolderState>,
    files: u64,
    bytes: u64,
    need_files: u64,
    need_bytes: u64,
    errors: Vec<PathError>,
    last_sync: i64,
}

pub(crate) struct State {
    pub config: Config,
    pub peers: HashMap<DeviceId, Peer>,
    folders: HashMap<FolderId, FolderRt>,
    offers: Vec<OfferView>,
    events: VecDeque<EventView>,
    pub pairing: PairingView,
    pub pairing_task: Option<tokio::task::JoinHandle<()>>,
    next_dial: HashMap<DeviceId, (Instant, u32)>,
    index_pulls: HashMap<(DeviceId, FolderId), bool>,
}

pub(crate) struct Inner {
    pub data_dir: PathBuf,
    pub me: DeviceId,
    pub endpoint: Endpoint,
    pub local_only: bool,
    store: Store,
    pub handle: tokio::runtime::Handle,
    pub state: Mutex<State>,
    listener: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    shutting_down: AtomicBool,
}

/// Handle to the running node. Cheap to clone.
#[derive(Clone)]
pub struct Node {
    inner: Arc<Inner>,
    rt: Arc<Mutex<Option<tokio::runtime::Runtime>>>,
}

pub(crate) fn device_of(id: &EndpointId) -> DeviceId {
    DeviceId(*id.as_bytes())
}

pub(crate) fn endpoint_of(id: &DeviceId) -> Result<EndpointId> {
    EndpointId::from_bytes(&id.0).map_err(|e| anyhow!("invalid device id: {e}"))
}

pub(crate) async fn bind_endpoint(
    secret: SecretKey,
    alpns: Vec<Vec<u8>>,
    local_only: bool,
) -> Result<Endpoint> {
    let builder = if local_only {
        Endpoint::builder(presets::Minimal).relay_mode(iroh::RelayMode::Disabled)
    } else {
        Endpoint::builder(presets::N0)
    };
    let ep = builder
        .secret_key(secret)
        .alpns(alpns)
        .address_lookup(MdnsAddressLookup::builder())
        .bind()
        .await
        .context("start networking")?;
    Ok(ep)
}

impl Node {
    pub fn start(opts: NodeOptions) -> Result<Node> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .thread_name("rustsync")
            .enable_all()
            .build()?;
        std::fs::create_dir_all(&opts.data_dir)?;
        let store = Store::open(&opts.data_dir.join("index.redb"))?;
        let secret = identity::load_or_create(&opts.data_dir)?;
        let me = DeviceId(*secret.public().as_bytes());
        let config = Config::load_or_default(&opts.data_dir, &opts.default_name)?;
        config.save(&opts.data_dir)?;
        let endpoint = rt.block_on(bind_endpoint(
            secret,
            vec![SYNC_ALPN.to_vec()],
            opts.local_only,
        ))?;
        let inner = Arc::new(Inner {
            data_dir: opts.data_dir.clone(),
            me,
            endpoint,
            local_only: opts.local_only,
            store,
            handle: rt.handle().clone(),
            state: Mutex::new(State {
                config,
                peers: HashMap::new(),
                folders: HashMap::new(),
                offers: Vec::new(),
                events: VecDeque::new(),
                pairing: PairingView::Idle,
                pairing_task: None,
                next_dial: HashMap::new(),
                index_pulls: HashMap::new(),
            }),
            listener: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
        });
        let folders: Vec<FolderConf> = inner.state.lock().unwrap().config.folders.clone();
        {
            let _guard = rt.enter();
            for f in folders {
                if let Err(e) = start_folder(&inner, &f) {
                    eprintln!("folder {}: {e:#}", f.label);
                }
            }
            rt.spawn(accept_loop(inner.clone()));
            rt.spawn(dial_loop(inner.clone()));
            rt.spawn(housekeeping_loop(inner.clone()));
        }
        Ok(Node {
            inner,
            rt: Arc::new(Mutex::new(Some(rt))),
        })
    }

    pub fn device_id(&self) -> String {
        self.inner.me.hex()
    }

    /// Called (from any thread) whenever something visible changed.
    pub fn set_listener(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *self.inner.listener.lock().unwrap() = Some(f);
    }

    pub fn snapshot(&self) -> Snapshot {
        snapshot(&self.inner)
    }

    // ---- this device ----

    pub fn set_device_name(&self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.len() > 64 {
            bail!("name must be 1–64 characters");
        }
        self.inner
            .edit_config(|c| c.device_name = name.to_string())?;
        self.inner.announce_all();
        Ok(())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.inner.edit_config(|c| {
            c.settings.insert(key.to_string(), value.to_string());
        })
    }

    // ---- folders ----

    /// Starts syncing an existing (or new) local folder. Returns its id.
    pub fn add_folder(&self, path: &Path, label: Option<&str>) -> Result<String> {
        let path = absolute(path)?;
        std::fs::create_dir_all(&path).with_context(|| format!("create {}", path.display()))?;
        let id = existing_marker(&path).unwrap_or_else(FolderId::random);
        let label = label
            .map(str::to_string)
            .or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "Folder".into());
        self.inner.add_folder_conf(FolderConf {
            id: id.hex(),
            label,
            path,
            devices: Vec::new(),
            paused: false,
        })?;
        Ok(id.hex())
    }

    /// Accepts a folder another device offered into a child of `path`.
    pub fn accept_offer(&self, folder: &str, device: &str, path: &Path) -> Result<()> {
        let offer = {
            let st = self.inner.state.lock().unwrap();
            st.offers
                .iter()
                .find(|o| o.folder_id == folder && o.device_id == device)
                .cloned()
        }
        .ok_or_else(|| anyhow!("offer no longer available"))?;
        let path = share_target(&absolute(path)?, &offer.label, folder)?;
        if let Some(existing) = existing_marker(&path) {
            if existing.hex() != folder {
                bail!("this folder is already used by another synced folder");
            }
        }
        self.inner.add_folder_conf(FolderConf {
            id: offer.folder_id.clone(),
            label: offer.label.clone(),
            path,
            devices: vec![offer.device_id.clone()],
            paused: false,
        })?;
        self.inner
            .state
            .lock()
            .unwrap()
            .offers
            .retain(|o| o.folder_id != folder);
        if let Ok(dev) = device.parse::<DeviceId>() {
            self.inner.announce(&dev);
            self.inner
                .request_index(dev, folder.parse().map_err(|e: String| anyhow!(e))?);
        }
        self.inner.changed();
        Ok(())
    }

    pub fn ignore_offer(&self, folder: &str, device: &str) -> Result<()> {
        let key = format!("{folder}/{device}");
        self.inner.edit_config(|c| {
            if !c.ignored_offers.contains(&key) {
                c.ignored_offers.push(key.clone());
            }
        })?;
        self.inner
            .state
            .lock()
            .unwrap()
            .offers
            .retain(|o| !(o.folder_id == folder && o.device_id == device));
        self.inner.changed();
        Ok(())
    }

    /// Shares (or stops sharing) a folder with a paired device.
    pub fn share_folder(&self, folder: &str, device: &str, share: bool) -> Result<()> {
        let dev: DeviceId = device.parse().map_err(|e: String| anyhow!(e))?;
        let fid: FolderId = folder.parse().map_err(|e: String| anyhow!(e))?;
        self.inner.edit_config(|c| {
            if let Some(f) = c.folder_mut(folder) {
                f.devices.retain(|d| d != device);
                if share {
                    f.devices.push(device.to_string());
                }
            }
        })?;
        self.inner.announce(&dev);
        if share {
            self.inner.request_index(dev, fid);
        } else if let Some(rt) = self.inner.state.lock().unwrap().folders.get(&fid) {
            let _ = rt.folder.forget_peer(&dev);
        }
        self.inner.wake_folder(&fid, false);
        Ok(())
    }

    /// Stops syncing a folder. Files stay on disk.
    pub fn remove_folder(&self, folder: &str) -> Result<()> {
        let fid: FolderId = folder.parse().map_err(|e: String| anyhow!(e))?;
        if let Some(rt) = self.inner.state.lock().unwrap().folders.remove(&fid) {
            rt.stop.store(true, Ordering::Relaxed);
            rt.wake.notify_one();
        }
        self.inner
            .edit_config(|c| c.folders.retain(|f| f.id != folder))?;
        let _ = self.inner.store.drop_folder(&fid);
        self.inner.announce_all();
        self.inner.changed();
        Ok(())
    }

    pub fn repair_folder_marker(&self, folder: &str) -> Result<()> {
        let id: FolderId = folder.parse().map_err(|e: String| anyhow!(e))?;
        let folder = self.inner.folder(&id).context("sync folder not found")?;
        folder.repair_marker()?;
        self.inner.wake_folder(&id, true);
        Ok(())
    }

    pub fn pause_folder(&self, folder: &str, paused: bool) -> Result<()> {
        self.inner.edit_config(|c| {
            if let Some(f) = c.folder_mut(folder) {
                f.paused = paused;
            }
        })?;
        if let Ok(fid) = folder.parse::<FolderId>() {
            self.inner.wake_folder(&fid, true);
        }
        Ok(())
    }

    pub fn rename_folder(&self, folder: &str, label: &str) -> Result<()> {
        let label = label.trim();
        if label.is_empty() {
            bail!("name cannot be empty");
        }
        self.inner.edit_config(|c| {
            if let Some(f) = c.folder_mut(folder) {
                f.label = label.to_string();
            }
        })?;
        self.inner.changed();
        Ok(())
    }

    /// Rescans one folder (`Some`) or all folders.
    pub fn rescan(&self, folder: Option<&str>) {
        let ids: Vec<FolderId> = {
            let st = self.inner.state.lock().unwrap();
            st.folders
                .keys()
                .copied()
                .filter(|id| folder.is_none_or(|f| id.hex() == f))
                .collect()
        };
        for id in ids {
            self.inner.wake_folder(&id, true);
        }
    }

    /// Lets a pending mass deletion go ahead.
    pub fn allow_deletions(&self, folder: &str) {
        if let Ok(fid) = folder.parse::<FolderId>() {
            if let Some(rt) = self.inner.state.lock().unwrap().folders.get(&fid) {
                rt.allow_deletes.store(true, Ordering::Relaxed);
            }
            self.inner.wake_folder(&fid, false);
        }
    }

    // ---- devices ----

    /// Shows a pairing code for another device to type. Valid 10 minutes.
    pub fn start_pairing(&self) -> Result<String> {
        pairing::start_host(&self.inner)
    }

    /// Pairs with the device showing `code`.
    pub fn join_pairing(&self, code: &str) -> Result<()> {
        pairing::start_join(&self.inner, code)
    }

    pub fn cancel_pairing(&self) {
        let mut st = self.inner.state.lock().unwrap();
        if let Some(t) = st.pairing_task.take() {
            t.abort();
        }
        st.pairing = PairingView::Idle;
        drop(st);
        self.inner.changed();
    }

    /// Trusts a device by id without pairing (automation, tests).
    pub fn add_device(&self, id: &str, name: &str) -> Result<()> {
        let dev: DeviceId = id.parse().map_err(|e: String| anyhow!(e))?;
        self.inner.trust(dev, name)
    }

    pub fn remove_device(&self, id: &str) -> Result<()> {
        let dev: DeviceId = id.parse().map_err(|e: String| anyhow!(e))?;
        self.inner.edit_config(|c| {
            c.devices.retain(|d| d.id != id);
            for f in &mut c.folders {
                f.devices.retain(|d| d != id);
            }
        })?;
        let mut st = self.inner.state.lock().unwrap();
        if let Some(p) = st.peers.remove(&dev) {
            p.conn.close(0u32.into(), b"removed");
        }
        for rt in st.folders.values() {
            let _ = rt.folder.forget_peer(&dev);
        }
        st.offers.retain(|o| o.device_id != id);
        drop(st);
        self.inner.changed();
        Ok(())
    }

    pub fn rename_device(&self, id: &str, name: &str) -> Result<()> {
        self.inner.edit_config(|c| {
            if let Some(d) = c.devices.iter_mut().find(|d| d.id == id) {
                d.name = name.trim().to_string();
            }
        })?;
        self.inner.changed();
        Ok(())
    }

    // ---- restore bin ----

    pub fn trash(&self) -> Vec<TrashView> {
        let folders: Vec<FolderConf> = self.inner.state.lock().unwrap().config.folders.clone();
        let mut out = Vec::new();
        for f in folders {
            for item in trash::list(&f.path) {
                out.push(TrashView {
                    folder_id: f.id.clone(),
                    folder: f.label.clone(),
                    day: item.day,
                    path: item.path,
                    size: item.size,
                    is_dir: item.is_dir,
                });
            }
        }
        out.sort_by(|a, b| b.day.cmp(&a.day).then(a.path.cmp(&b.path)));
        out
    }

    pub fn restore(&self, folder: &str, day: &str, path: &str) -> Result<PathBuf> {
        let conf = self
            .inner
            .state
            .lock()
            .unwrap()
            .config
            .folder(folder)
            .cloned()
            .ok_or_else(|| anyhow!("unknown folder"))?;
        let item = trash::TrashItem {
            day: day.into(),
            path: path.into(),
            size: 0,
            is_dir: false,
        };
        let restored = trash::restore(&conf.path, &item)?;
        if let Ok(fid) = folder.parse::<FolderId>() {
            self.inner.wake_folder(&fid, true);
        }
        Ok(restored)
    }

    /// JSON command interface used by the Android app.
    pub fn command(&self, json: &str) -> String {
        crate::command::dispatch(self, json)
    }

    pub fn shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::Relaxed);
        let rt = self.rt.lock().unwrap().take();
        if let Some(rt) = rt {
            for f in self.inner.state.lock().unwrap().folders.values() {
                f.stop.store(true, Ordering::Relaxed);
                f.wake.notify_one();
            }
            let ep = self.inner.endpoint.clone();
            let _ = rt
                .block_on(async { tokio::time::timeout(Duration::from_secs(2), ep.close()).await });
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

fn absolute(path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        bail!("choose a folder");
    }
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    })
}

/// Receives a share as a child of the selected destination and never adopts
/// an unrelated directory, file, or link with the same name.
fn share_target(chosen: &Path, label: &str, folder: &str) -> Result<PathBuf> {
    if !chosen.is_dir() {
        bail!("choose an existing destination directory");
    }
    let filtered: String = label
        .chars()
        .take(120)
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let end = filtered.floor_char_boundary(220);
    let label = filtered[..end].trim_matches(['.', ' ']);
    let name = if paths::problem_for(label, true, true).is_none() {
        label
    } else {
        "Shared folder"
    };

    for i in 1..=1000 {
        let path = if i == 1 {
            chosen.join(name)
        } else {
            chosen.join(format!("{name} ({i})"))
        };
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(e).with_context(|| format!("inspect {}", path.display())),
            Ok(meta) if meta.is_dir() && !paths::is_link(&meta) => {
                if existing_marker(&path).is_some_and(|id| id.hex() == folder) {
                    return Ok(path);
                }
            }
            Ok(_) => {}
        }
    }
    bail!("too many folders named {name} in the destination")
}

fn existing_marker(path: &Path) -> Option<FolderId> {
    std::fs::read_to_string(
        path.join(rustsync_core::META_DIR)
            .join(rustsync_core::folder::MARKER),
    )
    .ok()?
    .trim()
    .parse()
    .ok()
}

fn is_within(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    };
    let (a, b) = (norm(a), norm(b));
    a == b || a.starts_with(&format!("{b}/"))
}

impl Inner {
    pub(crate) fn changed(&self) {
        let f = self.listener.lock().unwrap().clone();
        if let Some(f) = f {
            f();
        }
    }

    pub(crate) fn edit_config(&self, f: impl FnOnce(&mut Config)) -> Result<()> {
        let mut st = self.state.lock().unwrap();
        let mut next = st.config.clone();
        f(&mut next);
        next.save(&self.data_dir)?;
        st.config = next;
        Ok(())
    }

    pub(crate) fn push_event(
        &self,
        kind: EventKind,
        folder: &str,
        path: &str,
        device: &str,
        detail: &str,
    ) {
        let mut st = self.state.lock().unwrap();
        st.events.push_front(EventView {
            time: rustsync_core::now_ms(),
            kind,
            folder: folder.to_string(),
            path: path.to_string(),
            device: device.to_string(),
            detail: detail.to_string(),
        });
        st.events.truncate(MAX_EVENTS);
    }

    pub(crate) fn trust(&self, dev: DeviceId, name: &str) -> Result<()> {
        if dev == self.me {
            bail!("that is this device");
        }
        let id = dev.hex();
        self.edit_config(|c| match c.devices.iter_mut().find(|d| d.id == id) {
            Some(d) => d.name = name.to_string(),
            None => c.devices.push(DeviceConf {
                id: id.clone(),
                name: name.to_string(),
                added: rustsync_core::now_ms(),
                last_seen: 0,
            }),
        })?;
        self.state.lock().unwrap().next_dial.remove(&dev);
        Ok(())
    }

    fn add_folder_conf(self: &Arc<Self>, conf: FolderConf) -> Result<()> {
        {
            let st = self.state.lock().unwrap();
            if st.config.folder(&conf.id).is_some() {
                bail!("this folder is already synced");
            }
            for f in &st.config.folders {
                if is_within(&conf.path, &f.path) || is_within(&f.path, &conf.path) {
                    bail!("folders cannot be inside each other (\"{}\")", f.label);
                }
            }
        }
        let fid: FolderId = conf.id.parse().map_err(|e: String| anyhow!(e))?;
        let name = self.state.lock().unwrap().config.device_name.clone();
        Folder::new(self.store.clone(), fid, conf.path.clone(), self.me, name).init()?;
        self.edit_config(|c| c.folders.push(conf.clone()))?;
        let _guard = self.handle.enter();
        start_folder(self, &conf)?;
        self.announce_all();
        self.changed();
        Ok(())
    }

    pub(crate) fn wake_folder(&self, id: &FolderId, full: bool) {
        let st = self.state.lock().unwrap();
        if let Some(rt) = st.folders.get(id) {
            if full {
                rt.pending.lock().unwrap().full = true;
            }
            rt.wake.notify_one();
        }
    }

    fn hello(&self, peer: &DeviceId) -> Msg {
        let st = self.state.lock().unwrap();
        let hex = peer.hex();
        let shares = st
            .config
            .folders
            .iter()
            .filter(|f| f.devices.contains(&hex))
            .filter_map(|f| {
                Some(Share {
                    folder: f.id.parse::<FolderId>().ok()?.0,
                    label: f.label.clone(),
                })
            })
            .collect();
        Msg::Hello {
            name: st.config.device_name.clone(),
            version: env!("CARGO_PKG_VERSION").into(),
            shares,
        }
    }

    /// Sends our name and share list to one peer.
    pub(crate) fn announce(self: &Arc<Self>, peer: &DeviceId) {
        let conn = self
            .state
            .lock()
            .unwrap()
            .peers
            .get(peer)
            .map(|p| p.conn.clone());
        if let Some(conn) = conn {
            let msg = self.hello(peer);
            self.handle.spawn(async move {
                let _ = send_msg(&conn, &msg).await;
            });
        }
    }

    pub(crate) fn announce_all(self: &Arc<Self>) {
        let peers: Vec<DeviceId> = self.state.lock().unwrap().peers.keys().copied().collect();
        for p in peers {
            self.announce(&p);
        }
    }

    fn shares_with(&self, folder: &FolderId, peer: &DeviceId) -> bool {
        let st = self.state.lock().unwrap();
        st.config
            .folder(&folder.hex())
            .is_some_and(|f| f.devices.contains(&peer.hex()))
    }

    fn folder(&self, id: &FolderId) -> Option<Arc<Folder>> {
        self.state
            .lock()
            .unwrap()
            .folders
            .get(id)
            .map(|f| f.folder.clone())
    }

    /// Fetches index updates for `folder` from `peer` (coalesced).
    pub(crate) fn request_index(self: &Arc<Self>, peer: DeviceId, folder: FolderId) {
        {
            let mut st = self.state.lock().unwrap();
            if !st.peers.contains_key(&peer) {
                return;
            }
            match st.index_pulls.get_mut(&(peer, folder)) {
                Some(again) => {
                    *again = true;
                    return;
                }
                None => {
                    st.index_pulls.insert((peer, folder), false);
                }
            }
        }
        let inner = self.clone();
        self.handle.spawn(async move {
            loop {
                if let Err(e) = pull_index(&inner, peer, folder).await {
                    eprintln!("index from {peer:?}: {e:#}");
                }
                let mut st = inner.state.lock().unwrap();
                match st.index_pulls.get(&(peer, folder)) {
                    Some(true) => {
                        st.index_pulls.insert((peer, folder), false);
                    }
                    _ => {
                        st.index_pulls.remove(&(peer, folder));
                        break;
                    }
                }
            }
            inner.wake_folder(&folder, false);
        });
    }

    fn device_name_for_short(&self, short: Option<u64>) -> String {
        let Some(short) = short else {
            return String::new();
        };
        let st = self.state.lock().unwrap();
        if short == self.me.short() {
            return st.config.device_name.clone();
        }
        st.config
            .devices
            .iter()
            .find(|d| {
                d.id.parse::<DeviceId>()
                    .map(|id| id.short() == short)
                    .unwrap_or(false)
            })
            .map(|d| d.name.clone())
            .unwrap_or_default()
    }
}

async fn send_msg(conn: &Connection, msg: &Msg) -> Result<()> {
    let mut send = conn.open_uni().await?;
    write_frame(&mut send, msg).await?;
    send.finish()?;
    Ok(())
}

// ------------------------------------------------------------ connections

async fn accept_loop(inner: Arc<Inner>) {
    while let Some(incoming) = inner.endpoint.accept().await {
        let inner = inner.clone();
        tokio::spawn(async move {
            let Ok(conn) = incoming.await else { return };
            let peer = device_of(&conn.remote_id());
            let known = inner
                .state
                .lock()
                .unwrap()
                .config
                .device(&peer.hex())
                .is_some();
            if !known || conn.alpn() != SYNC_ALPN {
                conn.close(1u32.into(), b"unknown device");
                return;
            }
            run_session(inner, conn, peer, false).await;
        });
    }
}

async fn dial_loop(inner: Arc<Inner>) {
    loop {
        if inner.shutting_down.load(Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let due: Vec<DeviceId> = {
            let mut st = inner.state.lock().unwrap();
            let ids: Vec<DeviceId> = st
                .config
                .devices
                .iter()
                .filter_map(|d| d.id.parse().ok())
                .collect();
            let mut due = Vec::new();
            for id in ids {
                if st.peers.contains_key(&id) {
                    continue;
                }
                let (at, tries) = st.next_dial.get(&id).copied().unwrap_or((now, 0));
                if at <= now {
                    let backoff = Duration::from_secs((5u64 << tries.min(4)).min(60));
                    st.next_dial
                        .insert(id, (now + backoff + Duration::from_secs(30), tries + 1));
                    due.push(id);
                }
            }
            due
        };
        for id in due {
            let inner = inner.clone();
            tokio::spawn(async move {
                let Ok(eid) = endpoint_of(&id) else { return };
                let addr = EndpointAddr::from(eid);
                if let Ok(Ok(conn)) = tokio::time::timeout(
                    Duration::from_secs(30),
                    inner.endpoint.connect(addr, SYNC_ALPN),
                )
                .await
                {
                    run_session(inner, conn, id, true).await;
                }
            });
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn run_session(inner: Arc<Inner>, conn: Connection, peer: DeviceId, dialed: bool) {
    let dialer_is_min = if dialed {
        inner.me < peer
    } else {
        peer < inner.me
    };
    {
        let mut st = inner.state.lock().unwrap();
        if let Some(existing) = st.peers.get(&peer) {
            let alive = existing.conn.close_reason().is_none();
            if alive && (existing.dialer_is_min || !dialer_is_min) {
                drop(st);
                conn.close(2u32.into(), b"duplicate");
                return;
            }
            existing.conn.close(2u32.into(), b"duplicate");
        }
        let name = st.config.device_name(&peer.hex());
        st.peers.insert(
            peer,
            Peer {
                conn: conn.clone(),
                dialer_is_min,
                name,
                shares: Vec::new(),
            },
        );
        st.next_dial.remove(&peer);
        let id = peer.hex();
        if let Some(d) = st.config.devices.iter_mut().find(|d| d.id == id) {
            d.last_seen = rustsync_core::now_ms();
        }
    }
    let name = inner.state.lock().unwrap().config.device_name(&peer.hex());
    inner.push_event(EventKind::Connected, "", "", &name, "");
    inner.announce(&peer);
    inner.changed();

    let uni = {
        let (inner, conn) = (inner.clone(), conn.clone());
        tokio::spawn(async move {
            while let Ok(mut recv) = conn.accept_uni().await {
                if let Ok(msg) = read_frame::<Msg>(&mut recv).await {
                    handle_msg(&inner, peer, msg);
                }
            }
        })
    };
    while let Ok((send, recv)) = conn.accept_bi().await {
        let inner = inner.clone();
        tokio::spawn(async move {
            let _ = handle_req(&inner, peer, send, recv).await;
        });
    }
    uni.abort();

    let mut st = inner.state.lock().unwrap();
    let ours = st
        .peers
        .get(&peer)
        .is_some_and(|p| p.conn.stable_id() == conn.stable_id());
    if ours {
        st.peers.remove(&peer);
        let id = peer.hex();
        if let Some(d) = st.config.devices.iter_mut().find(|d| d.id == id) {
            d.last_seen = rustsync_core::now_ms();
        }
        let _ = st.config.save(&inner.data_dir);
        st.next_dial
            .insert(peer, (Instant::now() + Duration::from_secs(3), 0));
        let ids: Vec<FolderId> = st.folders.keys().copied().collect();
        drop(st);
        inner.push_event(EventKind::Disconnected, "", "", &name, "");
        for id in ids {
            inner.wake_folder(&id, false);
        }
        inner.changed();
    }
}

fn handle_msg(inner: &Arc<Inner>, peer: DeviceId, msg: Msg) {
    match msg {
        Msg::Hello { name, shares, .. } => {
            let mut wanted = Vec::new();
            {
                let mut st = inner.state.lock().unwrap();
                let hex = peer.hex();
                let name = name.chars().take(64).collect::<String>();
                if let Some(p) = st.peers.get_mut(&peer) {
                    p.name = name.clone();
                    p.shares = shares.clone();
                }
                if let Some(d) = st.config.devices.iter_mut().find(|d| d.id == hex) {
                    if d.name != name && !name.is_empty() {
                        d.name = name.clone();
                        let _ = st.config.save(&inner.data_dir);
                    }
                }
                st.offers.retain(|o| o.device_id != hex);
                for share in &shares {
                    let fid = FolderId(share.folder);
                    match st.config.folder(&fid.hex()) {
                        Some(f) if f.devices.contains(&hex) => wanted.push(fid),
                        Some(_) => {}
                        None => {
                            let key = format!("{}/{hex}", fid.hex());
                            if !st.config.ignored_offers.contains(&key) {
                                st.offers.push(OfferView {
                                    folder_id: fid.hex(),
                                    label: share.label.chars().take(128).collect(),
                                    device_id: hex.clone(),
                                    device_name: name.clone(),
                                });
                            }
                        }
                    }
                }
            }
            for fid in wanted {
                inner.request_index(peer, fid);
                inner.wake_folder(&fid, false);
            }
            inner.changed();
        }
        Msg::IndexChanged { folder, .. } => {
            let fid = FolderId(folder);
            if inner.shares_with(&fid, &peer) {
                inner.request_index(peer, fid);
            }
        }
    }
}

async fn handle_req(
    inner: &Arc<Inner>,
    peer: DeviceId,
    mut send: iroh::endpoint::SendStream,
    mut recv: iroh::endpoint::RecvStream,
) -> Result<()> {
    let req: Req = read_frame(&mut recv).await?;
    match req {
        Req::Index {
            folder,
            epoch,
            since,
        } => {
            let fid = FolderId(folder);
            let Some(f) = inner
                .folder(&fid)
                .filter(|_| inner.shares_with(&fid, &peer))
            else {
                write_frame(
                    &mut send,
                    &IndexBatch {
                        epoch: 0,
                        records: vec![],
                        done: true,
                    },
                )
                .await?;
                send.finish()?;
                return Ok(());
            };
            let our_epoch = f.epoch()?;
            let mut since = if epoch == our_epoch { since } else { 0 };
            loop {
                let f2 = f.clone();
                let records =
                    tokio::task::spawn_blocking(move || f2.local_since(since, 1000)).await??;
                let done = records.len() < 1000;
                since = records.last().map(|r| r.seq).unwrap_or(since);
                write_frame(
                    &mut send,
                    &IndexBatch {
                        epoch: our_epoch,
                        records,
                        done,
                    },
                )
                .await?;
                if done {
                    break;
                }
            }
            send.finish()?;
        }
        Req::Block {
            folder,
            path,
            offset,
            len,
            hash,
        } => {
            let fid = FolderId(folder);
            let resp = match inner
                .folder(&fid)
                .filter(|_| inner.shares_with(&fid, &peer))
            {
                None => Resp::Denied("folder not shared".into()),
                Some(f) => match tokio::task::spawn_blocking(move || {
                    f.read_block(&path, offset, len, &hash)
                })
                .await?
                {
                    Ok(data) => Resp::Block(data),
                    Err(e) => Resp::Denied(e.to_string()),
                },
            };
            write_frame(&mut send, &resp).await?;
            send.finish()?;
        }
    }
    Ok(())
}

async fn pull_index(inner: &Arc<Inner>, peer: DeviceId, folder: FolderId) -> Result<()> {
    let Some(f) = inner.folder(&folder) else {
        return Ok(());
    };
    if !inner.shares_with(&folder, &peer) {
        return Ok(());
    }
    let conn = inner
        .state
        .lock()
        .unwrap()
        .peers
        .get(&peer)
        .map(|p| p.conn.clone())
        .ok_or_else(|| anyhow!("offline"))?;
    let (epoch, since) = f.remote_progress(&peer)?;
    let (mut send, mut recv) = conn.open_bi().await?;
    write_frame(
        &mut send,
        &Req::Index {
            folder: folder.0,
            epoch,
            since,
        },
    )
    .await?;
    send.finish()?;
    loop {
        let IndexBatch {
            epoch,
            records,
            done,
        } = tokio::time::timeout(Duration::from_secs(120), read_frame(&mut recv)).await??;
        if epoch != 0 {
            let f2 = f.clone();
            tokio::task::spawn_blocking(move || f2.ingest(&peer, epoch, &records)).await??;
        }
        if done {
            return Ok(());
        }
    }
}

// ------------------------------------------------------------ blocks

struct NetSource {
    inner: Arc<Inner>,
    progress: Arc<AtomicU64>,
}

impl BlockSource for NetSource {
    fn fetch(&self, folder: &FolderId, requests: &[BlockRequest]) -> Vec<Result<Vec<u8>, String>> {
        let inner = self.inner.clone();
        let folder = *folder;
        let progress = self.progress.clone();
        let reqs: Vec<BlockRequest> = requests.to_vec();
        self.inner.handle.block_on(async move {
            let mut set = tokio::task::JoinSet::new();
            for (i, r) in reqs.into_iter().enumerate() {
                let inner = inner.clone();
                let progress = progress.clone();
                set.spawn(async move {
                    let result = fetch_block(&inner, folder, &r, i).await;
                    if let Ok(d) = &result {
                        progress.fetch_add(d.len() as u64, Ordering::Relaxed);
                    }
                    (i, result)
                });
            }
            let mut out: Vec<Result<Vec<u8>, String>> = Vec::new();
            out.resize_with(set.len(), || Err("cancelled".into()));
            while let Some(Ok((i, r))) = set.join_next().await {
                out[i] = r;
            }
            out
        })
    }
}

async fn fetch_block(
    inner: &Arc<Inner>,
    folder: FolderId,
    r: &BlockRequest,
    spread: usize,
) -> Result<Vec<u8>, String> {
    let mut last = String::from("no connected device has this file");
    let n = r.peers.len();
    for k in 0..n {
        let peer = r.peers[(spread + k) % n];
        let conn = inner
            .state
            .lock()
            .unwrap()
            .peers
            .get(&peer)
            .map(|p| p.conn.clone());
        let Some(conn) = conn else { continue };
        let attempt = async {
            let (mut send, mut recv) = conn.open_bi().await?;
            write_frame(
                &mut send,
                &Req::Block {
                    folder: folder.0,
                    path: r.path.clone(),
                    offset: r.offset,
                    len: r.len,
                    hash: r.hash,
                },
            )
            .await?;
            send.finish()?;
            read_frame::<Resp>(&mut recv).await
        };
        match tokio::time::timeout(BLOCK_TIMEOUT, attempt).await {
            Ok(Ok(Resp::Block(data))) => return Ok(data),
            Ok(Ok(Resp::Denied(e))) => last = e,
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = "timed out".into(),
        }
    }
    Err(last)
}

// ------------------------------------------------------------ folders

fn start_folder(inner: &Arc<Inner>, conf: &FolderConf) -> Result<()> {
    let fid: FolderId = conf.id.parse().map_err(|e: String| anyhow!(e))?;
    let name = inner.state.lock().unwrap().config.device_name.clone();
    let folder = Arc::new(Folder::new(
        inner.store.clone(),
        fid,
        conf.path.clone(),
        inner.me,
        name,
    ));
    let wake = Arc::new(Notify::new());
    let pending = Arc::new(Mutex::new(Pending {
        full: true,
        paths: HashSet::new(),
    }));
    let watcher = watch(&conf.path, wake.clone(), pending.clone());
    let rt = FolderRt {
        folder: folder.clone(),
        wake: wake.clone(),
        pending,
        stop: Arc::new(AtomicBool::new(false)),
        done_bytes: Arc::new(AtomicU64::new(0)),
        allow_deletes: Arc::new(AtomicBool::new(false)),
        status: FolderStatus {
            state: Some(FolderState::Scanning),
            ..Default::default()
        },
        _watcher: watcher,
    };
    let stop = rt.stop.clone();
    inner.state.lock().unwrap().folders.insert(fid, rt);
    tokio::spawn(folder_worker(inner.clone(), fid, folder, wake, stop));
    Ok(())
}

fn watch(
    root: &Path,
    wake: Arc<Notify>,
    pending: Arc<Mutex<Pending>>,
) -> Option<notify::RecommendedWatcher> {
    use notify::{RecursiveMode, Watcher};
    let base = root.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else {
            pending.lock().unwrap().full = true;
            wake.notify_one();
            return;
        };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        let mut p = pending.lock().unwrap();
        let mut relevant = false;
        for path in &event.paths {
            let Ok(rel) = path.strip_prefix(&base) else {
                continue;
            };
            let Some(key) = paths::to_key(rel) else {
                continue;
            };
            if key.is_empty() || key == rustsync_core::META_DIR || key.starts_with(".rustsync/") {
                continue;
            }
            relevant = true;
            if p.paths.len() > 5000 {
                p.full = true;
            } else {
                p.paths.insert(key);
            }
        }
        drop(p);
        if relevant {
            wake.notify_one();
        }
    })
    .ok()?;
    watcher.watch(root, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

fn set_status(inner: &Inner, fid: &FolderId, f: impl FnOnce(&mut FolderStatus)) {
    let mut st = inner.state.lock().unwrap();
    if let Some(rt) = st.folders.get_mut(fid) {
        f(&mut rt.status);
    }
    drop(st);
    inner.changed();
}

async fn folder_worker(
    inner: Arc<Inner>,
    fid: FolderId,
    folder: Arc<Folder>,
    wake: Arc<Notify>,
    stop: Arc<AtomicBool>,
) {
    let mut last_full: Option<Instant> = None;
    let mut last_seq = folder.local_seq().unwrap_or(0);
    let mut housekept = false;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let (paused, peers, label, shared_with) = {
            let st = inner.state.lock().unwrap();
            let conf = st.config.folder(&fid.hex()).cloned();
            let Some(conf) = conf else { return };
            let peers: Vec<DeviceId> = conf
                .devices
                .iter()
                .filter_map(|d| d.parse::<DeviceId>().ok())
                .filter(|d| {
                    st.peers.get(d).is_some_and(|peer| {
                        peer.shares.iter().any(|s| s.folder == fid.0)
                    })
                })
                .collect();
            (conf.paused, peers, conf.label, conf.devices.len())
        };
        let (pending, allow, done) = {
            let st = inner.state.lock().unwrap();
            let Some(rt) = st.folders.get(&fid) else {
                return;
            };
            let mut p = rt.pending.lock().unwrap();
            let taken = std::mem::take(&mut *p);
            (taken, rt.allow_deletes.clone(), rt.done_bytes.clone())
        };

        let mut again = false;
        if paused {
            set_status(&inner, &fid, |s| s.state = Some(FolderState::Paused));
        } else if let Err(problem) = folder.check_root() {
            // The disk may have changed while this root was unavailable.
            last_full = None;
            set_status(&inner, &fid, |s| {
                s.state = Some(FolderState::Error(problem.to_string()))
            });
        } else {
            if !housekept {
                housekept = true;
                let (f, days) = (
                    folder.clone(),
                    inner.state.lock().unwrap().config.trash_days,
                );
                let _ = tokio::task::spawn_blocking(move || f.housekeeping(days)).await;
            }
            // 1. Scan.
            let full = pending.full || last_full.is_none_or(|t| t.elapsed() > FULL_SCAN_EVERY);
            if full || !pending.paths.is_empty() {
                if full {
                    set_status(&inner, &fid, |s| s.state = Some(FolderState::Scanning));
                }
                let f = folder.clone();
                let only: Option<Vec<String>> =
                    (!full).then(|| pending.paths.into_iter().collect());
                match tokio::task::spawn_blocking(move || f.scan(only.as_deref())).await {
                    Ok(Ok(report)) => {
                        if full {
                            last_full = Some(Instant::now());
                            set_status(&inner, &fid, |s| {
                                s.files = report.files;
                                s.bytes = report.bytes;
                            });
                        }
                        if report.busy > 0 {
                            let w = wake.clone();
                            let p = inner
                                .state
                                .lock()
                                .unwrap()
                                .folders
                                .get(&fid)
                                .map(|r| r.pending.clone());
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(3)).await;
                                if let Some(p) = p {
                                    p.lock().unwrap().full = true;
                                }
                                w.notify_one();
                            });
                        }
                    }
                    Ok(Err(e)) => {
                        set_status(&inner, &fid, |s| {
                            s.state = Some(FolderState::Error(format!("{e:#}")))
                        });
                        wait(&wake, &stop).await;
                        continue;
                    }
                    Err(_) => {}
                }
            }
            broadcast_if_changed(&inner, &folder, &mut last_seq);

            // 2. Plan and pull.
            if peers.is_empty() {
                let state = if shared_with == 0 {
                    FolderState::UpToDate
                } else {
                    FolderState::Waiting
                };
                let totals = folder.totals().ok();
                set_status(&inner, &fid, |s| {
                    s.state = Some(state);
                    s.need_files = 0;
                    s.need_bytes = 0;
                    if let Some((files, bytes)) = totals {
                        s.files = files;
                        s.bytes = bytes;
                    }
                });
            } else {
                let f = folder.clone();
                let ps = peers.clone();
                match tokio::task::spawn_blocking(move || f.plan(&ps)).await {
                    Ok(Ok(plan)) => {
                        let errors: Vec<PathError> = plan
                            .errors
                            .iter()
                            .map(|(p, e)| PathError {
                                path: p.clone(),
                                error: e.clone(),
                            })
                            .collect();
                        let actionable = plan.items.iter().any(|i| {
                            !matches!(i.decision, rustsync_core::planner::Decision::Nothing)
                        });
                        if !actionable {
                            set_status(&inner, &fid, |s| {
                                s.state = Some(FolderState::UpToDate);
                                s.need_files = 0;
                                s.need_bytes = 0;
                                s.errors = errors;
                                s.last_sync = rustsync_core::now_ms();
                            });
                        } else {
                            done.store(0, Ordering::Relaxed);
                            set_status(&inner, &fid, |s| {
                                s.state = Some(FolderState::Syncing);
                                s.need_files = plan.need_files;
                                s.need_bytes = plan.need_bytes;
                            });
                            let source = NetSource {
                                inner: inner.clone(),
                                progress: done.clone(),
                            };
                            let f = folder.clone();
                            let allow_now = allow.swap(false, Ordering::Relaxed);
                            let result = tokio::task::spawn_blocking(move || {
                                f.pull(&plan, &source, allow_now)
                            })
                            .await;
                            match result {
                                Ok(Ok(report)) => {
                                    for ev in &report.events {
                                        let kind = match ev.kind {
                                            CoreEvent::Added => EventKind::Added,
                                            CoreEvent::Updated => EventKind::Updated,
                                            CoreEvent::Deleted => EventKind::Deleted,
                                            CoreEvent::Conflict => EventKind::Conflict,
                                            CoreEvent::Error => EventKind::Error,
                                        };
                                        let who = inner.device_name_for_short(ev.device);
                                        inner.push_event(kind, &label, &ev.path, &who, &ev.detail);
                                    }
                                    let mut all_errors = errors;
                                    for (p, e) in &report.errors {
                                        if !all_errors.iter().any(|x| &x.path == p) {
                                            all_errors.push(PathError {
                                                path: p.clone(),
                                                error: e.clone(),
                                            });
                                        }
                                    }
                                    let totals = folder.totals().ok();
                                    set_status(&inner, &fid, |s| {
                                        s.errors = all_errors;
                                        if let Some((files, bytes)) = totals {
                                            s.files = files;
                                            s.bytes = bytes;
                                        }
                                        s.state = Some(match report.needs_confirm {
                                            Some(n) => FolderState::NeedsConfirm(n as u64),
                                            None => FolderState::UpToDate,
                                        });
                                        s.need_files = 0;
                                        s.need_bytes = 0;
                                        s.last_sync = rustsync_core::now_ms();
                                    });
                                    if report.rescan {
                                        if let Some(p) = inner
                                            .state
                                            .lock()
                                            .unwrap()
                                            .folders
                                            .get(&fid)
                                            .map(|r| r.pending.clone())
                                        {
                                            p.lock().unwrap().full = true;
                                        }
                                    }
                                    again = report.applied > 0 || report.rescan;
                                }
                                Ok(Err(e)) => set_status(&inner, &fid, |s| {
                                    s.state = Some(FolderState::Error(format!("{e:#}")))
                                }),
                                Err(_) => {}
                            }
                            broadcast_if_changed(&inner, &folder, &mut last_seq);
                        }
                    }
                    Ok(Err(e)) => set_status(&inner, &fid, |s| {
                        s.state = Some(FolderState::Error(format!("{e:#}")))
                    }),
                    Err(_) => {}
                }
            }
        }
        if again {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }
        wait(&wake, &stop).await;
    }
}

async fn wait(wake: &Notify, stop: &AtomicBool) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    tokio::select! {
        _ = wake.notified() => {
            // Let a burst of file events settle.
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
    }
}

fn broadcast_if_changed(inner: &Arc<Inner>, folder: &Folder, last_seq: &mut u64) {
    let seq = folder.local_seq().unwrap_or(0);
    if seq == *last_seq {
        return;
    }
    *last_seq = seq;
    let hex = folder.id.hex();
    let conns: Vec<Connection> = {
        let st = inner.state.lock().unwrap();
        let Some(conf) = st.config.folder(&hex) else {
            return;
        };
        conf.devices
            .iter()
            .filter_map(|d| d.parse::<DeviceId>().ok())
            .filter_map(|d| st.peers.get(&d).map(|p| p.conn.clone()))
            .collect()
    };
    let msg = Msg::IndexChanged {
        folder: folder.id.0,
        seq,
    };
    for conn in conns {
        let msg = msg.clone();
        inner.handle.spawn(async move {
            let _ = send_msg(&conn, &msg).await;
        });
    }
}

async fn housekeeping_loop(inner: Arc<Inner>) {
    loop {
        tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        let folders: Vec<(Arc<Folder>, u32)> = {
            let st = inner.state.lock().unwrap();
            st.folders
                .values()
                .map(|f| (f.folder.clone(), st.config.trash_days))
                .collect()
        };
        for (f, days) in folders {
            let _ = tokio::task::spawn_blocking(move || f.housekeeping(days)).await;
        }
    }
}

// ------------------------------------------------------------ snapshot

fn link_of(conn: &Connection) -> (String, u32) {
    let paths = conn.paths();
    for p in paths.iter() {
        if p.is_selected() {
            let rtt = conn.rtt(p.id()).map(|d| d.as_millis() as u32).unwrap_or(0);
            return (if p.is_ip() { "direct" } else { "relay" }.into(), rtt);
        }
    }
    (String::new(), 0)
}

fn snapshot(inner: &Inner) -> Snapshot {
    let st = inner.state.lock().unwrap();
    let mut folders = Vec::new();
    let mut overall = Overall::UpToDate;
    for conf in &st.config.folders {
        let Ok(fid) = conf.id.parse::<FolderId>() else {
            continue;
        };
        let rt = st.folders.get(&fid);
        let status = rt.map(|r| r.status.clone()).unwrap_or_default();
        let state = if conf.paused {
            FolderState::Paused
        } else {
            status.state.clone().unwrap_or(FolderState::Scanning)
        };
        match &state {
            FolderState::Error(_) | FolderState::NeedsConfirm(_) => overall = Overall::Error,
            FolderState::Syncing | FolderState::Scanning if overall != Overall::Error => {
                overall = Overall::Syncing
            }
            _ => {}
        }
        folders.push(FolderView {
            id: conf.id.clone(),
            label: conf.label.clone(),
            path: conf.path.to_string_lossy().to_string(),
            state,
            files: status.files,
            bytes: status.bytes,
            need_files: status.need_files,
            need_bytes: status.need_bytes,
            done_bytes: rt
                .map(|r| r.done_bytes.load(Ordering::Relaxed))
                .unwrap_or(0),
            devices: conf.devices.clone(),
            errors: status.errors,
            last_sync: status.last_sync,
        });
    }
    if !folders.is_empty() && folders.iter().all(|f| f.state == FolderState::Paused) {
        overall = Overall::Paused;
    }
    let devices = st
        .config
        .devices
        .iter()
        .map(|d| {
            let id: Option<DeviceId> = d.id.parse().ok();
            let peer = id.and_then(|id| st.peers.get(&id));
            let (link, rtt_ms) = peer.map(|p| link_of(&p.conn)).unwrap_or_default();
            DeviceView {
                id: d.id.clone(),
                short: id.map(|i| i.display_short()).unwrap_or_default(),
                name: d.name.clone(),
                online: peer.is_some(),
                link,
                rtt_ms,
                last_seen: d.last_seen,
                folders: st
                    .config
                    .folders
                    .iter()
                    .filter(|f| f.devices.contains(&d.id))
                    .count() as u32,
            }
        })
        .collect();
    let online = !inner.local_only && inner.endpoint.addr().relay_urls().next().is_some();
    Snapshot {
        version: env!("CARGO_PKG_VERSION").into(),
        device_id: inner.me.hex(),
        device_short: inner.me.display_short(),
        device_name: st.config.device_name.clone(),
        online,
        folders,
        devices,
        offers: st.offers.clone(),
        events: st.events.iter().cloned().collect(),
        pairing: st.pairing.clone(),
        overall,
        settings: st.config.settings.clone(),
    }
}
