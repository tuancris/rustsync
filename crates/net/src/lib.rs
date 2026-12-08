//! RustSync networking: iroh connections, pairing, index and block exchange,
//! and the per-folder workers. User interfaces talk to [`Node`].

pub mod api;
pub mod command;
pub mod config;
pub mod identity;
pub mod node;
pub mod pairing;
pub mod proto;

pub use anyhow;
pub use api::*;
pub use node::{Node, NodeOptions};
pub use rustsync_core as core;
