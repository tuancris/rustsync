//! Per-folder restore bin: `<folder>/.rustsync/trash/<YYYY-MM-DD>/<path>`.
//!
//! Files deleted or overwritten by sync are moved here (a rename on the same
//! volume, so it is instant) and kept for a configurable number of days.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths;
use crate::META_DIR;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TrashItem {
    /// Day folder, `YYYY-MM-DD`.
    pub day: String,
    /// Original relative path (`/`-separated).
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}

pub fn trash_root(root: &Path) -> PathBuf {
    root.join(META_DIR).join("trash")
}

fn today() -> String {
    let (y, m, d, _, _) = paths::civil(crate::now_ms());
    format!("{y:04}-{m:02}-{d:02}")
}

/// Picks `name`, `name (2)`, `name (3)`… until one does not exist.
pub fn unique(path: PathBuf) -> PathBuf {
    if std::fs::symlink_metadata(&path).is_err() {
        return path;
    }
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    for n in 2.. {
        let candidate = parent.join(format!("{stem} ({n}){ext}"));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!()
}

/// Moves `root/<disk_rel>` into today's trash folder.
pub fn move_to_trash(root: &Path, disk_rel: &str) -> std::io::Result<PathBuf> {
    let src = paths::to_disk(root, disk_rel);
    let target = paths::to_disk(&trash_root(root).join(today()), disk_rel);
    paths::check_components(root, &src)?;
    paths::check_components(root, &target)?;
    let dest = unique(target);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&src, &dest)?;
    Ok(dest)
}

pub fn list(root: &Path) -> Vec<TrashItem> {
    let mut out = Vec::new();
    let trash = trash_root(root);
    if paths::check_components(root, &trash).is_err() {
        return out;
    }
    let Ok(days) = std::fs::read_dir(trash) else {
        return out;
    };
    for day in days.flatten() {
        let Some(day_name) = day.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !valid_day(&day_name) || paths::check_components(root, &day.path()).is_err() {
            continue;
        }
        let mut stack = vec![(day.path(), String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let Some(name) = e.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                let rel = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
                    continue;
                };
                if paths::is_link(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    let before = out.len();
                    stack.push((e.path(), rel.clone()));
                    // Empty directories show up as items so they can be restored too.
                    if std::fs::read_dir(e.path())
                        .map(|mut d| d.next().is_none())
                        .unwrap_or(false)
                    {
                        out.insert(
                            before,
                            TrashItem {
                                day: day_name.clone(),
                                path: rel,
                                size: 0,
                                is_dir: true,
                            },
                        );
                    }
                } else {
                    out.push(TrashItem {
                        day: day_name.clone(),
                        path: rel,
                        size: meta.len(),
                        is_dir: false,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| b.day.cmp(&a.day).then(a.path.cmp(&b.path)));
    out
}

/// Moves a trashed item back to its original place (or next to it if the
/// name is taken again). Returns the restored relative path.
pub fn restore(root: &Path, item: &TrashItem) -> std::io::Result<PathBuf> {
    if paths::problem(&item.path).is_some() || !valid_day(&item.day) {
        return Err(std::io::Error::other("invalid trash item"));
    }
    let src = paths::to_disk(&trash_root(root).join(&item.day), &item.path);
    let target = paths::to_disk(root, &item.path);
    paths::check_components(root, &src)?;
    paths::check_components(root, &target)?;
    let dest = unique(target);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&src, &dest)?;
    Ok(dest)
}

fn valid_day(name: &str) -> bool {
    name.len() == 10
        && name.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// Removes day folders older than `days` days.
pub fn purge(root: &Path, days: u32) -> usize {
    let cutoff = {
        let (y, m, d, _, _) = paths::civil(crate::now_ms() - days as i64 * 86_400_000);
        format!("{y:04}-{m:02}-{d:02}")
    };
    let mut removed = 0;
    let trash = trash_root(root);
    if paths::check_components(root, &trash).is_err() {
        return 0;
    }
    if let Ok(entries) = std::fs::read_dir(trash) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if valid_day(&name)
                && name < cutoff
                && paths::check_components(root, &e.path()).is_ok()
                && std::fs::remove_dir_all(e.path()).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}
