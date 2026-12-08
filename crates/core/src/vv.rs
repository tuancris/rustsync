//! Version vectors.
//!
//! Every device keeps a counter per file. Editing a file bumps the editing
//! device's counter. Comparing two vectors tells us whether one edit happened
//! after the other or whether they happened concurrently (a conflict),
//! without looking at clocks that may disagree between machines.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VersionVector(Vec<(u64, u64)>); // sorted by device, counters > 0

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Causality {
    Equal,
    /// The left vector has seen everything the right one has, and more.
    Newer,
    Older,
    Concurrent,
}

impl VersionVector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, device: u64) -> u64 {
        match self.0.binary_search_by_key(&device, |e| e.0) {
            Ok(i) => self.0[i].1,
            Err(_) => 0,
        }
    }

    fn set(&mut self, device: u64, counter: u64) {
        match self.0.binary_search_by_key(&device, |e| e.0) {
            Ok(i) => self.0[i].1 = counter,
            Err(i) => self.0.insert(i, (device, counter)),
        }
    }

    /// A new local edit by `device`.
    pub fn bumped(&self, device: u64) -> Self {
        let mut next = self.clone();
        next.set(device, self.get(device) + 1);
        next
    }

    /// Pointwise maximum: a vector that has seen both inputs.
    pub fn merged(&self, other: &Self) -> Self {
        let mut out = self.clone();
        for &(d, c) in &other.0 {
            if c > out.get(d) {
                out.set(d, c);
            }
        }
        out
    }

    pub fn compare(&self, other: &Self) -> Causality {
        let (mut greater, mut less) = (false, false);
        let (mut i, mut j) = (0, 0);
        while i < self.0.len() || j < other.0.len() {
            let a = self.0.get(i);
            let b = other.0.get(j);
            let (ca, cb) = match (a, b) {
                (Some(&(da, ca)), Some(&(db, cb))) if da == db => {
                    i += 1;
                    j += 1;
                    (ca, cb)
                }
                (Some(&(da, ca)), Some(&(db, _))) if da < db => {
                    i += 1;
                    (ca, 0)
                }
                (Some(_), Some(&(_, cb))) => {
                    j += 1;
                    (0, cb)
                }
                (Some(&(_, ca)), None) => {
                    i += 1;
                    (ca, 0)
                }
                (None, Some(&(_, cb))) => {
                    j += 1;
                    (0, cb)
                }
                (None, None) => break,
            };
            match ca.cmp(&cb) {
                Ordering::Greater => greater = true,
                Ordering::Less => less = true,
                Ordering::Equal => {}
            }
        }
        match (greater, less) {
            (false, false) => Causality::Equal,
            (true, false) => Causality::Newer,
            (false, true) => Causality::Older,
            (true, true) => Causality::Concurrent,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn entries(&self) -> &[(u64, u64)] {
        &self.0
    }
}

impl std::fmt::Debug for VersionVector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("{")?;
        for (n, (d, c)) in self.0.iter().enumerate() {
            if n > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{:04x}:{c}", d >> 48)?;
        }
        f.write_str("}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_edits() {
        let a = VersionVector::new().bumped(1);
        let b = a.bumped(2);
        assert_eq!(b.compare(&a), Causality::Newer);
        assert_eq!(a.compare(&b), Causality::Older);
        assert_eq!(a.compare(&a.clone()), Causality::Equal);
        let c = a.bumped(3);
        assert_eq!(b.compare(&c), Causality::Concurrent);
        let m = b.merged(&c);
        assert_eq!(m.compare(&b), Causality::Newer);
        assert_eq!(m.compare(&c), Causality::Newer);
        assert_eq!(m.get(1), 1);
        assert_eq!(m.get(2), 1);
        assert_eq!(m.get(3), 1);
        assert_eq!(VersionVector::new().compare(&a), Causality::Older);
    }
}
