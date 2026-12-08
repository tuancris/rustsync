//! Ignore rules: built-in junk files plus an optional `.rustsyncignore`.
//!
//! Syntax (one pattern per line, `#` starts a comment):
//! * `*.tmp` — a name anywhere in the tree (`*` and `?` stay inside one name)
//! * `/build` — only at the folder root
//! * `cache/` — directories only
//! * `**/logs/*.log` — `**` spans directories
//! * `!keep.tmp` — re-include something an earlier line ignored

use std::path::Path;

/// Files every OS litters around; syncing them only creates noise.
pub const DEFAULTS: &[&str] = &[
    ".DS_Store",
    "._*",
    ".Spotlight-V100",
    ".Trashes",
    ".fseventsd",
    ".TemporaryItems",
    "Icon\r",
    "Thumbs.db",
    "ehthumbs.db",
    "desktop.ini",
    "$RECYCLE.BIN",
    "System Volume Information",
    "~$*",
    ".~lock.*#",
    "*.crdownload",
    "*.part",
    "*.partial",
    ".rustsync",
];

pub const FILE_NAME: &str = ".rustsyncignore";

#[derive(Clone, Debug)]
struct Rule {
    pattern: Vec<char>,
    anchored: bool,
    dir_only: bool,
    negate: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Ignore {
    rules: Vec<Rule>,
    fold: bool,
}

impl Ignore {
    pub fn new(user_rules: &str) -> Self {
        let mut ignore = Ignore {
            rules: Vec::new(),
            fold: crate::paths::case_insensitive_fs(),
        };
        for line in DEFAULTS.iter().copied().chain(user_rules.lines()) {
            ignore.add(line);
        }
        ignore
    }

    /// Loads `.rustsyncignore` from the folder root (missing file is fine).
    pub fn load(root: &Path) -> Self {
        Self::new(&std::fs::read_to_string(root.join(FILE_NAME)).unwrap_or_default())
    }

    fn add(&mut self, line: &str) {
        let line = line.trim_end_matches(['\n', '\r']).trim_start();
        let line = if line == "Icon\r" {
            line
        } else {
            line.trim_end()
        };
        if line.is_empty() || line.starts_with('#') {
            return;
        }
        let (negate, line) = match line.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let (dir_only, line) = match line.strip_suffix('/') {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let anchored = line.contains('/');
        let line = line.trim_start_matches('/');
        if line.is_empty() {
            return;
        }
        let text = if self.fold {
            line.to_lowercase()
        } else {
            line.to_string()
        };
        self.rules.push(Rule {
            pattern: text.chars().collect(),
            anchored,
            dir_only,
            negate,
        });
    }

    /// `key` is an index key; `is_dir` tells whether it names a directory.
    pub fn is_ignored(&self, key: &str, is_dir: bool) -> bool {
        let key = if self.fold {
            key.to_lowercase()
        } else {
            key.to_string()
        };
        let name = key.rsplit('/').next().unwrap_or(&key);
        let full: Vec<char> = key.chars().collect();
        let base: Vec<char> = name.chars().collect();
        let mut ignored = false;
        for rule in &self.rules {
            if rule.dir_only && !is_dir {
                continue;
            }
            let hit = if rule.anchored {
                glob(&rule.pattern, &full)
            } else {
                glob(&rule.pattern, &base)
            };
            if hit {
                ignored = !rule.negate;
            }
        }
        ignored
    }
}

/// Glob match where `*`/`?` do not cross `/` and `**` does.
fn glob(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') if p.get(1) == Some(&'*') => {
            let rest = &p[2..];
            let rest = rest.strip_prefix(&['/']).unwrap_or(rest);
            (0..=s.len()).any(|i| (i == 0 || s[i - 1] == '/') && glob(rest, &s[i..]))
                || (0..=s.len()).any(|i| glob(rest, &s[i..]) && rest.is_empty())
        }
        Some('*') => {
            let rest = &p[1..];
            for i in 0..=s.len() {
                if glob(rest, &s[i..]) {
                    return true;
                }
                if i < s.len() && s[i] == '/' {
                    break;
                }
            }
            false
        }
        Some('?') => !s.is_empty() && s[0] != '/' && glob(&p[1..], &s[1..]),
        Some(&c) => !s.is_empty() && s[0] == c && glob(&p[1..], &s[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_user_rules() {
        let ig = Ignore::new("*.log\n/build\ncache/\n!keep.log\n**/tmp/*.bin\n# comment\n");
        assert!(ig.is_ignored(".DS_Store", false));
        assert!(ig.is_ignored("photos/.DS_Store", false));
        assert!(ig.is_ignored("a/._x.jpg", false));
        assert!(ig.is_ignored("docs/~$Report.docx", false));
        assert!(ig.is_ignored("Thumbs.db", false));
        assert!(!ig.is_ignored("docs/Report.docx", false));
        assert!(ig.is_ignored("x/y/app.log", false));
        assert!(!ig.is_ignored("keep.log", false));
        assert!(ig.is_ignored("build", true));
        assert!(!ig.is_ignored("src/build", true));
        assert!(ig.is_ignored("a/cache", true));
        assert!(!ig.is_ignored("a/cache", false));
        assert!(ig.is_ignored("a/b/tmp/x.bin", false));
        assert!(ig.is_ignored("tmp/x.bin", false));
        assert!(!ig.is_ignored("tmp/x.binx", false));
    }

    #[test]
    fn star_stays_in_one_component() {
        let ig = Ignore::new("/docs/*.txt");
        assert!(ig.is_ignored("docs/a.txt", false));
        assert!(!ig.is_ignored("docs/sub/a.txt", false));
    }
}
