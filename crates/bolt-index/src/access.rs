//! Visibility of directories along the parent chain, used by the service to avoid revealing names the caller
//! could not have listed themselves.
//!
//! The rule is deliberately conservative: an entry is shown only if **every** directory from its parent up to the
//! volume root passes the probe (the service's probe opens the directory by ID for list+traverse access while
//! impersonating the caller). This hides more than Windows strictly would for users holding the "bypass traverse
//! checking" privilege, and never less.
//!
//! The walk itself is pure and lives here so that it can be tested without a service or a second account.

use std::collections::HashMap;

use crate::index::{Index, MAX_DEPTH};

/// Per-connection cache of directory visibility, keyed by directory FRN.
#[derive(Default)]
pub struct ChainFilter {
    cache: HashMap<u64, bool>,
    probes: u64,
}

impl ChainFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets all cached answers (call when the directory tree may have changed).
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    /// Number of times the probe has been called.
    pub fn probes(&self) -> u64 {
        self.probes
    }

    /// True if the directory `dir_frn` and all of its ancestors up to and including the root pass `probe`.
    /// A directory missing from the index, a non-directory in the chain, a cycle or an over-long chain is not
    /// visible. `probe` is called at most once per directory for the lifetime of the cache.
    pub fn dir_visible(&mut self, index: &Index, dir_frn: u64, probe: &mut dyn FnMut(u64) -> bool) -> bool {
        // Walk up until a cached directory or the root, remembering the directories passed.
        let mut pending: Vec<u64> = Vec::new();
        let mut cur = dir_frn;
        let mut visible = loop {
            if let Some(&known) = self.cache.get(&cur) {
                break known;
            }
            if pending.len() >= MAX_DEPTH {
                break false;
            }
            pending.push(cur);
            if cur == index.root_frn() {
                break true;
            }
            match index.slot_of(cur) {
                Some(slot) if index.is_dir(slot) => cur = index.parent(slot),
                _ => break false,
            }
        };
        // Resolve top-down: a directory is visible only if everything above it is and its own probe passes.
        // Once one fails, nothing below it is probed at all.
        for &frn in pending.iter().rev() {
            if visible {
                self.probes += 1;
                visible = probe(frn);
            }
            self.cache.insert(frn, visible);
        }
        visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{ATTR_DIRECTORY, IndexSource, NewEntry};

    fn tree() -> Index {
        // root(5) ── users(10) ── alice(11) ── secret(12) ── deep(13)
        //         │            └─ bob(14)
        //         └─ public(20)
        let mut ix = Index::new("C:\\", 5, IndexSource::Mft);
        for (frn, parent, name) in [
            (10, 5, "users"),
            (11, 10, "alice"),
            (12, 11, "secret"),
            (13, 12, "deep"),
            (14, 10, "bob"),
            (20, 5, "public"),
        ] {
            ix.insert(NewEntry {
                frn,
                parent,
                name: name.as_bytes(),
                size: 0,
                mtime: 0,
                attrs: ATTR_DIRECTORY,
            });
        }
        ix.insert(NewEntry {
            frn: 30,
            parent: 5,
            name: b"file.txt",
            size: 0,
            mtime: 0,
            attrs: 0,
        });
        ix.insert(NewEntry {
            frn: 40,
            parent: 41,
            name: b"loop-a",
            size: 0,
            mtime: 0,
            attrs: ATTR_DIRECTORY,
        });
        ix.insert(NewEntry {
            frn: 41,
            parent: 40,
            name: b"loop-b",
            size: 0,
            mtime: 0,
            attrs: ATTR_DIRECTORY,
        });
        ix
    }

    #[test]
    fn a_denied_ancestor_hides_everything_below_it() {
        let ix = tree();
        let mut f = ChainFilter::new();
        let mut asked = Vec::new();
        let mut probe = |frn: u64| {
            asked.push(frn);
            frn != 11 // alice's folder is not listable by the caller
        };
        assert!(f.dir_visible(&ix, 5, &mut probe));
        assert!(f.dir_visible(&ix, 20, &mut probe));
        assert!(f.dir_visible(&ix, 14, &mut probe));
        assert!(!f.dir_visible(&ix, 11, &mut probe));
        assert!(!f.dir_visible(&ix, 13, &mut probe));
        assert!(!f.dir_visible(&ix, 12, &mut probe));
        // Each directory is probed at most once, and nothing below the denied one is probed.
        assert_eq!(asked, vec![5, 20, 10, 14, 11]);
        assert_eq!(f.probes(), 5);
    }

    #[test]
    fn denied_root_hides_everything() {
        let ix = tree();
        let mut f = ChainFilter::new();
        let mut probe = |_: u64| false;
        for frn in [5, 10, 13, 20] {
            assert!(!f.dir_visible(&ix, frn, &mut probe));
        }
        assert_eq!(f.probes(), 1);
    }

    #[test]
    fn missing_parents_files_and_cycles_are_not_visible() {
        let ix = tree();
        let mut f = ChainFilter::new();
        let mut probe = |_: u64| true;
        assert!(!f.dir_visible(&ix, 999, &mut probe)); // not in the index
        assert!(!f.dir_visible(&ix, 30, &mut probe)); // a file is not a directory
        assert!(!f.dir_visible(&ix, 40, &mut probe)); // cycle
        assert!(!f.dir_visible(&ix, 41, &mut probe));
        assert!(f.dir_visible(&ix, 13, &mut probe));
        f.clear();
        let mut deny = |_: u64| false;
        assert!(!f.dir_visible(&ix, 13, &mut deny));
    }
}
