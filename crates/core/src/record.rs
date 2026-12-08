//! The index entry devices exchange for every file and directory.

use serde::{Deserialize, Serialize};

use crate::vv::VersionVector;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    File,
    Dir,
}

/// A content-defined chunk of a file. Offsets are implied by the order.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub len: u32,
    pub hash: [u8; 32],
}

impl std::fmt::Debug for Block {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Block({}, {})",
            self.len,
            &crate::id::hex(&self.hash)[..8]
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    /// Relative path, `/`-separated, Unicode NFC.
    pub path: String,
    pub kind: Kind,
    pub deleted: bool,
    pub size: u64,
    /// Modification time in Unix milliseconds. Informational and used only
    /// as a tie-breaker between concurrent edits, never for ordering.
    pub mtime: i64,
    /// Unix executable bit.
    pub exec: bool,
    /// BLAKE3 of the whole file (zero for directories and deletions).
    pub hash: [u8; 32],
    pub blocks: Vec<Block>,
    pub version: VersionVector,
    /// Short id of the device that made this version.
    pub modified_by: u64,
    /// Position in the sender's local index; used for incremental exchange.
    pub seq: u64,
}

impl FileRecord {
    /// True when two records describe the same content and state,
    /// regardless of version history.
    pub fn same_content(&self, other: &FileRecord) -> bool {
        self.kind == other.kind
            && self.deleted == other.deleted
            && (self.deleted
                || self.kind == Kind::Dir
                || (self.hash == other.hash && self.size == other.size))
    }

    /// Byte offsets of each block.
    pub fn block_offsets(&self) -> impl Iterator<Item = (u64, &Block)> {
        let mut offset = 0u64;
        self.blocks.iter().map(move |b| {
            let at = offset;
            offset += b.len as u64;
            (at, b)
        })
    }

    pub fn is_live_file(&self) -> bool {
        !self.deleted && self.kind == Kind::File
    }
}
