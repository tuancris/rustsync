//! Content-defined chunking (FastCDC) and BLAKE3 hashing.
//!
//! Boundaries follow the content, so inserting a page in the middle of a
//! large document changes only the blocks around the edit; everything else
//! is reused from the old version instead of crossing the network.

use std::io::Read;

use crate::record::Block;

/// Chunk size targets scale with the file so huge files keep short block lists.
pub fn params(size: u64) -> (usize, usize, usize) {
    let avg: usize = if size <= 256 << 20 {
        64 << 10
    } else if size <= 4 << 30 {
        256 << 10
    } else {
        1 << 20
    };
    (avg / 4, avg, (avg * 4).min(fastcdc::v2020::MAXIMUM_MAX))
}

pub struct Hashed {
    pub hash: [u8; 32],
    pub size: u64,
    pub blocks: Vec<Block>,
}

/// Reads `reader` to the end, returning the whole-file hash and block list.
pub fn hash_stream<R: Read>(reader: R, size_hint: u64) -> std::io::Result<Hashed> {
    let (min, avg, max) = params(size_hint);
    let mut whole = blake3::Hasher::new();
    let mut blocks = Vec::new();
    let mut size = 0u64;
    for chunk in fastcdc::v2020::StreamCDC::new(reader, min, avg, max) {
        let chunk = chunk.map_err(|e| match e {
            fastcdc::v2020::Error::IoError(e) => e,
            other => std::io::Error::other(other.to_string()),
        })?;
        whole.update(&chunk.data);
        size += chunk.length as u64;
        blocks.push(Block {
            len: chunk.length as u32,
            hash: *blake3::hash(&chunk.data).as_bytes(),
        });
    }
    Ok(Hashed {
        hash: *whole.finalize().as_bytes(),
        size,
        blocks,
    })
}

pub fn hash_file(path: &std::path::Path) -> std::io::Result<Hashed> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    hash_stream(file, size)
}

pub fn block_hash(data: &[u8]) -> [u8; 32] {
    *blake3::hash(data).as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pseudo_random(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    #[test]
    fn insertion_only_changes_nearby_blocks() {
        let original = pseudo_random(4 << 20, 42);
        let mut edited = original.clone();
        let insert = pseudo_random(5000, 7);
        edited.splice(2_000_000..2_000_000, insert);
        let a = hash_stream(&original[..], original.len() as u64).unwrap();
        let b = hash_stream(&edited[..], edited.len() as u64).unwrap();
        assert_eq!(a.size, original.len() as u64);
        assert_eq!(a.hash, block_hash(&original));
        let old: std::collections::HashSet<_> = a.blocks.iter().map(|b| b.hash).collect();
        let changed = b.blocks.iter().filter(|b| !old.contains(&b.hash)).count();
        assert!(a.blocks.len() > 30, "{} blocks", a.blocks.len());
        assert!(
            changed <= 3,
            "{changed} of {} blocks changed",
            b.blocks.len()
        );
    }

    #[test]
    fn empty_file() {
        let h = hash_stream(&b""[..], 0).unwrap();
        assert_eq!(h.size, 0);
        assert!(h.blocks.is_empty());
        assert_eq!(h.hash, block_hash(b""));
    }
}
