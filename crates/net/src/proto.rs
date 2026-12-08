//! Wire protocol (ALPN `rustsync/1`), over iroh QUIC connections.
//!
//! * Messages (`Msg`) travel on unidirectional streams, one per message.
//! * Requests (`Req`) open a bidirectional stream; the answer comes back on
//!   it: one `Resp` frame, or for `Index` a series of `IndexBatch` frames.
//!
//! Frames are a little-endian `u32` length followed by postcard bytes.

use anyhow::{bail, Result};
use iroh::endpoint::{RecvStream, SendStream};
use rustsync_core::FileRecord;
use serde::{Deserialize, Serialize};

pub const SYNC_ALPN: &[u8] = b"rustsync/1";
pub const PAIR_ALPN: &[u8] = b"rustsync-pair/1";
const MAX_FRAME: usize = 64 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Share {
    pub folder: [u8; 16],
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    /// Sent on connect and whenever our name or shared folders change.
    Hello {
        name: String,
        version: String,
        shares: Vec<Share>,
    },
    /// Our index for `folder` reached `seq`; ask for the delta.
    IndexChanged { folder: [u8; 16], seq: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Req {
    /// Records after `since` from the index with id `epoch` (0 = unknown).
    Index {
        folder: [u8; 16],
        epoch: u64,
        since: u64,
    },
    Block {
        folder: [u8; 16],
        path: String,
        offset: u64,
        len: u32,
        hash: [u8; 32],
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexBatch {
    pub epoch: u64,
    pub records: Vec<FileRecord>,
    pub done: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Resp {
    Block(Vec<u8>),
    Denied(String),
}

/// Pairing (ALPN `rustsync-pair/1`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairJoin {
    pub name: String,
    pub proof: [u8; 32],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairWelcome {
    pub id: [u8; 32],
    pub name: String,
    pub proof: [u8; 32],
}

pub async fn write_frame<T: Serialize>(send: &mut SendStream, value: &T) -> Result<()> {
    let bytes = postcard::to_stdvec(value)?;
    send.write_all(&(bytes.len() as u32).to_le_bytes()).await?;
    send.write_all(&bytes).await?;
    Ok(())
}

pub async fn read_frame<T: for<'a> Deserialize<'a>>(recv: &mut RecvStream) -> Result<T> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        bail!("frame too large");
    }
    let mut buf = vec![0; len];
    recv.read_exact(&mut buf).await?;
    Ok(postcard::from_bytes(&buf)?)
}
