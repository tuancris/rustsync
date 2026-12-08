//! Device and folder identifiers.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A device is identified by its Ed25519 public key (the iroh endpoint id).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub [u8; 32]);

impl DeviceId {
    /// Compact id used inside version vectors. 64 bits of a public key are
    /// plenty to tell a handful of personal devices apart.
    pub fn short(&self) -> u64 {
        u64::from_be_bytes(self.0[..8].try_into().unwrap())
    }

    pub fn hex(&self) -> String {
        hex(&self.0)
    }

    /// Human-friendly short form, e.g. `K7Q2-M9XA`.
    pub fn display_short(&self) -> String {
        let s = base32(&self.0[..5]);
        format!("{}-{}", &s[..4], &s[4..8])
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Device({})", &self.hex()[..10])
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

impl FromStr for DeviceId {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let bytes = unhex(s.trim()).ok_or("device id must be 64 hex characters")?;
        Ok(DeviceId(
            bytes
                .try_into()
                .map_err(|_| "device id must be 64 hex characters")?,
        ))
    }
}

/// Random 128-bit id shared by every device that syncs the same folder.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FolderId(pub [u8; 16]);

impl FolderId {
    pub fn random() -> Self {
        FolderId(rand::random())
    }
    pub fn hex(&self) -> String {
        hex(&self.0)
    }
}

impl fmt::Debug for FolderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Folder({})", &self.hex()[..8])
    }
}

impl fmt::Display for FolderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

impl FromStr for FolderId {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let bytes = unhex(s.trim()).ok_or("folder id must be 32 hex characters")?;
        Ok(FolderId(
            bytes
                .try_into()
                .map_err(|_| "folder id must be 32 hex characters")?,
        ))
    }
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Crockford base32 alphabet without I, L, O, U: easy to read aloud and type.
pub const BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut acc: u32 = 0;
    let mut bits = 0;
    for &b in bytes {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let id = DeviceId([7; 32]);
        assert_eq!(id.hex().parse::<DeviceId>().unwrap(), id);
        let f = FolderId::random();
        assert_eq!(f.hex().parse::<FolderId>().unwrap(), f);
        assert!("zz".parse::<FolderId>().is_err());
        assert_eq!(base32(&[0xff, 0xff, 0xff, 0xff, 0xff]), "ZZZZZZZZ");
        assert_eq!(DeviceId([0; 32]).display_short(), "0000-0000");
    }
}
