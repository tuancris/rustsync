//! RustSync core: everything that decides *what* to sync, with no networking.
//!
//! * [`record`] — the file index entry exchanged between devices.
//! * [`vv`] — version vectors, which order edits without trusting clocks.
//! * [`planner`] — pure per-path decisions (fetch, delete, conflict, adopt).
//! * [`folder`] — a synced folder on disk: scanning, applying plans, trash.
//! * [`store`] — the on-disk index (redb), so memory stays flat for big folders.
//!
//! The network layer supplies blocks through [`folder::BlockSource`]; tests
//! plug in an in-memory source and simulate several devices in one process.

pub mod chunk;
pub mod folder;
pub mod id;
pub mod ignore;
pub mod paths;
pub mod planner;
pub mod record;
pub mod store;
pub mod trash;
pub mod vv;

pub use folder::{BlockRequest, BlockSource, Folder, FolderEvent, PullReport};
pub use id::{DeviceId, FolderId};
pub use record::{Block, FileRecord, Kind};
pub use store::Store;
pub use vv::VersionVector;

/// Name of the per-folder metadata directory. It is never synced.
pub const META_DIR: &str = ".rustsync";

/// Current wall clock in Unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
