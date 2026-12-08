//! Types the user interfaces read. Everything is `Serialize` so the Android
//! app receives the same snapshot as JSON through JNI.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: String,
    /// This device's id (64 hex characters).
    pub device_id: String,
    /// Short, readable form of the id, e.g. `K7Q2-M9XA`.
    pub device_short: String,
    pub device_name: String,
    /// Connected to a relay server, i.e. reachable from other networks.
    pub online: bool,
    pub folders: Vec<FolderView>,
    pub devices: Vec<DeviceView>,
    pub offers: Vec<OfferView>,
    pub events: Vec<EventView>,
    pub pairing: PairingView,
    /// Overall state for the tray icon.
    pub overall: Overall,
    /// Free-form UI settings (language, autostart…).
    pub settings: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Overall {
    #[default]
    UpToDate,
    Syncing,
    Paused,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail")]
pub enum FolderState {
    /// Everything synced with all connected devices.
    UpToDate,
    Scanning,
    Syncing,
    /// No device that shares this folder is online.
    Waiting,
    Paused,
    /// Too many deletions arrived at once; waiting for the user (count).
    NeedsConfirm(u64),
    /// Folder missing, marker missing, permission problem…
    Error(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FolderView {
    pub id: String,
    pub label: String,
    pub path: String,
    pub state: FolderState,
    pub files: u64,
    pub bytes: u64,
    /// Remaining work while syncing.
    pub need_files: u64,
    pub need_bytes: u64,
    /// Bytes downloaded in the current sync pass.
    pub done_bytes: u64,
    /// Device ids this folder is shared with.
    pub devices: Vec<String>,
    /// Paths that could not be synced, with a reason.
    pub errors: Vec<PathError>,
    /// Unix ms of the last completed sync pass (0 = never).
    pub last_sync: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PathError {
    pub path: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceView {
    pub id: String,
    pub short: String,
    pub name: String,
    pub online: bool,
    /// `"direct"`, `"relay"` or empty when offline.
    pub link: String,
    pub rtt_ms: u32,
    /// Unix ms when last connected (0 = never).
    pub last_seen: i64,
    /// Number of folders shared with this device.
    pub folders: u32,
}

/// A device offered to share a folder we do not have yet.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OfferView {
    pub folder_id: String,
    pub label: String,
    pub device_id: String,
    pub device_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    Added,
    Updated,
    Deleted,
    Conflict,
    Error,
    Connected,
    Disconnected,
    Paired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventView {
    /// Unix ms.
    pub time: i64,
    pub kind: EventKind,
    pub folder: String,
    pub path: String,
    /// Name of the device that made the change or connected.
    pub device: String,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail")]
pub enum PairingView {
    #[default]
    Idle,
    /// Showing a code; `expires` is Unix ms.
    Hosting {
        code: String,
        expires: i64,
    },
    /// Connecting with a code typed by the user.
    Joining,
    /// Paired with the named device.
    Done {
        device: String,
    },
    Failed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrashView {
    pub folder_id: String,
    pub folder: String,
    pub day: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}
