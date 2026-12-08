//! Path rules shared by every platform.
//!
//! Index keys are relative, `/`-separated and Unicode NFC, so `Tài liệu.docx`
//! written on a Mac (often decomposed, NFD) and on Windows (composed, NFC)
//! is the same file. Incoming paths are validated before touching the disk.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points include directory junctions as well as symbolic links.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

/// Check the existing components of a path under a sync root before using it.
pub(crate) fn check_components(root: &Path, path: &Path) -> io::Result<()> {
    let relative = path.strip_prefix(root).map_err(io::Error::other)?;
    let mut current = root.to_path_buf();
    let check = |path: &Path| match fs::symlink_metadata(path) {
        Ok(meta) if is_link(&meta) => Err(io::Error::other(
            "symbolic links and reparse points are not synced",
        )),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    };
    let mut exists = check(root)?;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(io::Error::other("invalid local path"));
        };
        current.push(name);
        if exists {
            exists = check(&current)?;
        }
    }
    Ok(())
}

use unicode_normalization::{is_nfc, UnicodeNormalization};

use crate::META_DIR;

/// Converts an on-disk relative path to an index key.
pub fn to_key(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for part in rel.components() {
        match part {
            std::path::Component::Normal(name) => parts.push(name.to_str()?.to_string()),
            _ => return None,
        }
    }
    let joined = parts.join("/");
    Some(if is_nfc(&joined) {
        joined
    } else {
        joined.nfc().collect()
    })
}

/// Joins a key under a root directory.
pub fn to_disk(root: &Path, key: &str) -> PathBuf {
    let mut out = root.to_path_buf();
    for part in key.split('/') {
        out.push(part);
    }
    out
}

pub fn parent(key: &str) -> Option<&str> {
    key.rsplit_once('/').map(|(p, _)| p)
}

pub fn file_name(key: &str) -> &str {
    key.rsplit_once('/').map(|(_, n)| n).unwrap_or(key)
}

pub fn depth(key: &str) -> usize {
    key.bytes().filter(|&b| b == b'/').count()
}

/// Whether the local file system treats `A.txt` and `a.txt` as one file.
pub fn case_insensitive_fs() -> bool {
    cfg!(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))
}

pub fn fold_case(key: &str) -> String {
    key.to_lowercase()
}

const RESERVED: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "COM¹", "COM²",
    "COM³", "LPT¹", "LPT²", "LPT³",
];

/// Rejects keys that are unsafe anywhere (escaping the folder, metadata) and
/// names this platform cannot store. Returns a short English reason.
pub fn problem(key: &str) -> Option<&'static str> {
    problem_for(key, cfg!(windows), cfg!(target_os = "android"))
}

pub fn problem_for(key: &str, windows: bool, android: bool) -> Option<&'static str> {
    if key.is_empty() || key.starts_with('/') || key.ends_with('/') {
        return Some("invalid path");
    }
    if key.len() > 4096 {
        return Some("path is too long");
    }
    for (i, part) in key.split('/').enumerate() {
        if part.is_empty() || part == "." || part == ".." {
            return Some("invalid path");
        }
        if i == 0 && part.eq_ignore_ascii_case(META_DIR) {
            return Some("reserved name");
        }
        if part.contains(['\\', '\0']) {
            return Some("name contains a character this system cannot store");
        }
        if part.len() > 255 {
            return Some("name is too long");
        }
        if windows || android {
            if part
                .chars()
                .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 32)
            {
                return Some("name contains a character Windows or Android cannot store");
            }
            if part.ends_with('.') || part.ends_with(' ') {
                return Some("name ends with a dot or space, which Windows cannot store");
            }
        }
        if windows {
            let stem = part.split('.').next().unwrap_or(part).trim_end();
            if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
                return Some("name is reserved on Windows");
            }
        }
    }
    None
}

/// Converts Unix milliseconds to `(year, month, day, hour, minute)` in UTC.
pub fn civil(ms: i64) -> (i64, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (
        if m <= 2 { y + 1 } else { y },
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
    )
}

/// Offset of local time from UTC in milliseconds (for file names people read).
#[cfg(windows)]
pub fn local_offset_ms() -> i64 {
    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: [u16; 8],
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: [u16; 8],
        daylight_bias: i32,
    }
    unsafe extern "system" {
        fn GetTimeZoneInformation(info: *mut TimeZoneInformation) -> u32;
    }
    let mut info: TimeZoneInformation = unsafe { std::mem::zeroed() };
    let mode = unsafe { GetTimeZoneInformation(&mut info) };
    let extra = match mode {
        1 => info.standard_bias,
        2 => info.daylight_bias,
        _ => 0,
    };
    -((info.bias + extra) as i64) * 60_000
}

#[cfg(unix)]
pub fn local_offset_ms() -> i64 {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff * 1000
    }
}

#[cfg(not(any(windows, unix)))]
pub fn local_offset_ms() -> i64 {
    0
}

/// `docs/Report.docx` → `docs/Report (conflict MacBook 2026-12-08 1530).docx`
pub fn conflict_name(key: &str, device: &str, when_ms: i64) -> String {
    let (y, mo, d, h, mi) = civil(when_ms);
    let device: String = device
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .take(32)
        .collect();
    let device = device.trim();
    let device = if device.is_empty() { "device" } else { device };
    let tag = format!(" (conflict {device} {y:04}-{mo:02}-{d:02} {h:02}{mi:02})");
    let (dir, name) = match key.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, key),
    };
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let renamed = format!("{stem}{tag}{ext}");
    match dir {
        Some(dir) => format!("{dir}/{renamed}"),
        None => renamed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_to_nfc() {
        let nfd = "Ta\u{300}i lie\u{323}\u{302}u.docx";
        let key = to_key(Path::new(nfd)).unwrap();
        assert_eq!(key, "Tài liệu.docx");
        assert_eq!(to_key(Path::new("a/b/c.txt")).unwrap(), "a/b/c.txt");
        assert!(to_key(Path::new("../x")).is_none());
    }

    #[test]
    fn rejects_unsafe_names() {
        assert!(problem_for("../etc/passwd", false, false).is_some());
        assert!(problem_for("a//b", false, false).is_some());
        assert!(problem_for(".rustsync/x", false, false).is_some());
        assert!(problem_for("a\\b", false, false).is_some());
        assert!(problem_for("notes/a:b.txt", true, false).is_some());
        assert!(problem_for("notes/a:b.txt", false, false).is_none());
        assert!(problem_for("CON.txt", true, false).is_some());
        assert!(problem_for("console.txt", true, false).is_none());
        assert!(problem_for("trailing.", true, false).is_some());
        assert!(problem_for("what?.txt", false, true).is_some());
        assert!(problem_for("docs/.rustsync/x", true, false).is_none());
    }

    #[test]
    fn conflict_names() {
        // 2026-12-08 15:30 UTC
        let ms = 1_796_743_800_000;
        assert_eq!(civil(ms), (2026, 12, 8, 15, 30));
        assert_eq!(
            conflict_name("docs/Report.docx", "Mac:Book", ms),
            "docs/Report (conflict MacBook 2026-12-08 1530).docx"
        );
        assert_eq!(
            conflict_name(".bashrc", "PC", ms),
            ".bashrc (conflict PC 2026-12-08 1530)"
        );
        assert_eq!(
            conflict_name("README", "", ms),
            "README (conflict device 2026-12-08 1530)"
        );
    }
}
