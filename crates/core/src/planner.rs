//! Pure sync decisions for one path.
//!
//! Given what this device has (`local`) and what each peer announced, pick
//! the globally winning version and say what to do locally. Every device
//! runs the same rules on the same records, so they converge on the same
//! winner without talking to each other about it.
//!
//! Rules, in order:
//! 1. A version that has seen another (version vector dominates) wins.
//! 2. Among concurrent versions: an existing file beats a deletion, then the
//!    later modification time, then the device id, then the content hash.
//! 3. A concurrent loser that still holds content is never discarded: the
//!    local copy is renamed to a conflict copy before the winner is fetched.
//! 4. A deletion never removes a local file whose edit the deleting device
//!    had not seen.

use std::cmp::Ordering;

use crate::record::{FileRecord, Kind};
use crate::vv::Causality;

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    /// Local state already wins.
    Nothing,
    /// Record the winner without touching the disk (content already matches).
    Adopt(FileRecord),
    /// Download the winning file. `conflict_copy`: keep the local version
    /// under a conflict name first.
    Fetch {
        record: FileRecord,
        conflict_copy: bool,
    },
    /// Create the winning directory (a local file in the way is kept as a
    /// conflict copy when it was edited concurrently, else moved to trash).
    MakeDir {
        record: FileRecord,
        conflict_copy: bool,
    },
    /// Move the local file or directory to the trash and record the deletion.
    Delete(FileRecord),
}

fn tie_break(a: &FileRecord, b: &FileRecord) -> Ordering {
    (!a.deleted)
        .cmp(&!b.deleted)
        .then(a.mtime.cmp(&b.mtime))
        .then(a.modified_by.cmp(&b.modified_by))
        .then(a.hash.cmp(&b.hash))
        .then((a.kind == Kind::Dir).cmp(&(b.kind == Kind::Dir)))
}

/// The winning record among candidates: the maximal versions (not dominated
/// by any other), then the tie-break order.
pub fn winner<'a>(candidates: &[&'a FileRecord]) -> Option<&'a FileRecord> {
    let maximal = candidates.iter().filter(|c| {
        !candidates
            .iter()
            .any(|o| o.version.compare(&c.version) == Causality::Newer)
    });
    maximal.copied().max_by(|a, b| tie_break(a, b))
}

pub fn decide(local: Option<&FileRecord>, remotes: &[&FileRecord]) -> Decision {
    let mut all: Vec<&FileRecord> = remotes.to_vec();
    if let Some(l) = local {
        all.push(l);
    }
    let Some(g) = winner(&all) else {
        return Decision::Nothing;
    };

    let Some(l) = local else {
        return match (g.deleted, g.kind) {
            (true, _) => Decision::Adopt(g.clone()),
            (false, Kind::Dir) => Decision::MakeDir {
                record: g.clone(),
                conflict_copy: false,
            },
            (false, Kind::File) => Decision::Fetch {
                record: g.clone(),
                conflict_copy: false,
            },
        };
    };

    let order = l.version.compare(&g.version);
    if std::ptr::eq(l, g) || matches!(order, Causality::Newer | Causality::Equal) {
        return Decision::Nothing;
    }
    let concurrent = order == Causality::Concurrent;
    let mut record = g.clone();
    if concurrent {
        record.version = g.version.merged(&l.version);
    }

    if l.same_content(g) {
        return Decision::Adopt(record);
    }
    if g.deleted {
        let seen_by_someone = remotes
            .iter()
            .any(|r| r.version.compare(&l.version) == Causality::Newer);
        if concurrent && !l.deleted && !seen_by_someone {
            // The deleting device never saw this edit: keep the file. The
            // other side will pick our version as the winner and restore it.
            return Decision::Nothing;
        }
        return if l.deleted {
            Decision::Adopt(record)
        } else {
            Decision::Delete(record)
        };
    }
    let conflict_copy = concurrent && l.is_live_file();
    match g.kind {
        Kind::Dir => Decision::MakeDir {
            record,
            conflict_copy,
        },
        Kind::File => Decision::Fetch {
            record,
            conflict_copy,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vv::VersionVector;

    const A: u64 = 1;
    const B: u64 = 2;
    const C: u64 = 3;

    fn file(path: &str, content: u8, version: VersionVector, by: u64, mtime: i64) -> FileRecord {
        FileRecord {
            path: path.into(),
            kind: Kind::File,
            deleted: false,
            size: 1,
            mtime,
            exec: false,
            hash: [content; 32],
            blocks: vec![],
            version,
            modified_by: by,
            seq: 0,
        }
    }

    fn deleted(mut r: FileRecord, by: u64) -> FileRecord {
        r.deleted = true;
        r.hash = [0; 32];
        r.version = r.version.bumped(by);
        r.modified_by = by;
        r
    }

    #[test]
    fn new_remote_file_is_fetched() {
        let r = file("a", 1, VersionVector::new().bumped(B), B, 10);
        assert_eq!(
            decide(None, &[&r]),
            Decision::Fetch {
                record: r.clone(),
                conflict_copy: false
            }
        );
    }

    #[test]
    fn newer_remote_edit_replaces_local() {
        let l = file("a", 1, VersionVector::new().bumped(A), A, 10);
        let r = file("a", 2, l.version.bumped(B), B, 5); // older clock, still newer
        assert_eq!(
            decide(Some(&l), &[&r]),
            Decision::Fetch {
                record: r.clone(),
                conflict_copy: false
            }
        );
        assert_eq!(decide(Some(&r), &[&l]), Decision::Nothing);
    }

    #[test]
    fn concurrent_edits_keep_both() {
        let base = VersionVector::new().bumped(A);
        let a = file("a", 1, base.bumped(A), A, 100);
        let b = file("a", 2, base.bumped(B), B, 200);
        // b wins (later mtime); a's device keeps its copy as a conflict.
        match decide(Some(&a), &[&b]) {
            Decision::Fetch {
                record,
                conflict_copy,
            } => {
                assert!(conflict_copy);
                assert_eq!(record.hash, b.hash);
                assert_eq!(record.version.compare(&a.version), Causality::Newer);
                assert_eq!(record.version.compare(&b.version), Causality::Newer);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(decide(Some(&b), &[&a]), Decision::Nothing);
    }

    #[test]
    fn deletion_propagates_but_never_eats_unseen_edits() {
        let v = VersionVector::new().bumped(A);
        let l = file("a", 1, v.clone(), A, 10);
        let gone = deleted(l.clone(), B);
        assert_eq!(decide(Some(&l), &[&gone]), Decision::Delete(gone.clone()));
        // A edited concurrently with B's delete: A keeps the file...
        let edited = file("a", 9, v.bumped(A), A, 20);
        assert_eq!(decide(Some(&edited), &[&gone]), Decision::Nothing);
        // ...and B restores it.
        match decide(Some(&gone), &[&edited]) {
            Decision::Fetch {
                record,
                conflict_copy: false,
            } => assert_eq!(record.hash, edited.hash),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn identical_content_adopts_version_only() {
        let a = file("a", 1, VersionVector::new().bumped(A), A, 10);
        let b = file("a", 1, VersionVector::new().bumped(B), B, 10);
        let d1 = decide(Some(&a), &[&b]);
        let d2 = decide(Some(&b), &[&a]);
        assert!(matches!(d1, Decision::Adopt(_) | Decision::Nothing));
        assert!(matches!(d2, Decision::Adopt(_) | Decision::Nothing));
        assert_ne!(d1, d2);
    }

    #[test]
    fn three_devices_agree_on_winner() {
        let base = VersionVector::new().bumped(A);
        let a = file("x", 1, base.bumped(A), A, 50);
        let b = file("x", 2, base.bumped(B), B, 50);
        let c = file("x", 3, base.bumped(C), C, 50);
        let all = [&a, &b, &c];
        let w = winner(&all).unwrap();
        for order in [[&a, &b, &c], [&c, &a, &b], [&b, &c, &a]] {
            assert_eq!(winner(&order).unwrap().hash, w.hash);
        }
        assert_eq!(w.modified_by, C);
    }

    #[test]
    fn tombstone_is_recorded_for_unknown_path() {
        let gone = deleted(file("a", 1, VersionVector::new().bumped(B), B, 1), B);
        assert_eq!(decide(None, &[&gone]), Decision::Adopt(gone.clone()));
    }

    #[test]
    fn dominated_candidates_never_win() {
        let v1 = VersionVector::new().bumped(A);
        let old = file("a", 1, v1.clone(), A, 1_000_000); // huge mtime
        let new = file("a", 2, v1.bumped(B), B, 1);
        assert_eq!(winner(&[&old, &new]).unwrap().hash, new.hash);
    }
}
