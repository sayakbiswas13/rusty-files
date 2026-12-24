//! Fallback index build: a parallel directory walk, for non-NTFS drives or when the service is not available.
//!
//! * Only directory enumeration is used (`FindFirstFileW`/`FindNextFileW` through `std::fs::read_dir`); size,
//!   times and attributes come from the enumeration data. **No file is ever opened**, so cloud placeholders are
//!   not recalled.
//! * Reparse points (symlinks, junctions, mount points, cloud placeholders that are directories) are recorded
//!   but never entered.
//! * Directories that cannot be read (access denied, vanished) are recorded and skipped.
//! * FRNs are synthetic (high bit set, numbered in discovery order): such an index cannot take USN updates.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

use crate::index::{ATTR_DIRECTORY, ATTR_REPARSE_POINT, Index, IndexSource, NewEntry};
use crate::wtf8;

/// Synthetic FRN of the scan root.
pub const SCAN_ROOT_FRN: u64 = 1 << 63;
const MAX_THREADS: usize = 16;
/// Entries a worker collects before merging them into the shared index.
const FLUSH_AT: usize = 8192;

/// Result of [`scan`].
#[derive(Debug)]
pub struct ScanOutcome {
    pub index: Index,
    /// Directories that could not be enumerated.
    pub unreadable_dirs: u64,
    /// True if the cancellation flag stopped the walk; the index is then partial.
    pub cancelled: bool,
}

struct Queue {
    dirs: Vec<(PathBuf, u64)>,
    /// Workers currently processing a directory (and therefore able to add more).
    active: usize,
}

struct Shared<'a> {
    queue: Mutex<Queue>,
    wake: Condvar,
    index: Mutex<Index>,
    next_frn: AtomicU64,
    unreadable: AtomicU64,
    cancel: &'a AtomicBool,
}

#[derive(Default)]
struct Local {
    names: Vec<u8>,
    /// `(frn, parent, name offset, name length, size, mtime, attrs)`
    entries: Vec<(u64, u64, u32, u16, u64, i64, u32)>,
}

impl Local {
    fn flush(&mut self, index: &Mutex<Index>) {
        if self.entries.is_empty() {
            return;
        }
        let mut ix = index.lock().unwrap_or_else(|e| e.into_inner());
        for &(frn, parent, off, len, size, mtime, attrs) in &self.entries {
            let name = &self.names[off as usize..off as usize + usize::from(len)];
            ix.insert(NewEntry {
                frn,
                parent,
                name,
                size,
                mtime,
                attrs,
            });
        }
        drop(ix);
        self.entries.clear();
        self.names.clear();
    }
}

fn worker(shared: &Shared<'_>) {
    let mut local = Local::default();
    let mut subdirs: Vec<(PathBuf, u64)> = Vec::new();
    loop {
        let (dir, dir_frn) = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if shared.cancel.load(Ordering::Relaxed) {
                    q.dirs.clear();
                }
                if let Some(job) = q.dirs.pop() {
                    q.active += 1;
                    break job;
                }
                if q.active == 0 {
                    shared.wake.notify_all();
                    drop(q);
                    local.flush(&shared.index);
                    return;
                }
                q = shared.wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };

        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    // On Windows this metadata comes from the directory enumeration itself: no file is opened.
                    let Ok(meta) = entry.metadata() else { continue };
                    let attrs = meta.file_attributes();
                    let file_name = entry.file_name();
                    let start = local.names.len();
                    wtf8::push_utf16(&mut local.names, file_name.encode_wide());
                    let (Ok(off), Ok(len)) = (u32::try_from(start), u16::try_from(local.names.len() - start)) else {
                        local.names.truncate(start);
                        continue;
                    };
                    let frn = SCAN_ROOT_FRN | shared.next_frn.fetch_add(1, Ordering::Relaxed);
                    let is_dir = attrs & ATTR_DIRECTORY != 0;
                    let size = if is_dir { 0 } else { meta.file_size() };
                    local
                        .entries
                        .push((frn, dir_frn, off, len, size, meta.last_write_time() as i64, attrs));
                    // Never follow reparse points: junction loops, other volumes, cloud folders.
                    if is_dir && attrs & ATTR_REPARSE_POINT == 0 {
                        subdirs.push((entry.path(), frn));
                    }
                }
            }
            Err(_) => {
                shared.unreadable.fetch_add(1, Ordering::Relaxed);
            }
        }
        if local.entries.len() >= FLUSH_AT {
            local.flush(&shared.index);
        }

        let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.active -= 1;
        let added = subdirs.len();
        q.dirs.append(&mut subdirs);
        let finished = q.active == 0 && q.dirs.is_empty();
        drop(q);
        if finished || added > 1 {
            shared.wake.notify_all();
        } else if added == 1 {
            shared.wake.notify_one();
        }
    }
}

/// Walks `root` (for a whole drive pass its root, e.g. `D:\`) and returns an index of everything below it.
/// Fails only if `root` itself cannot be enumerated. `threads == 0` picks one per core, at most 16.
pub fn scan(root: &Path, cancel: &AtomicBool, threads: usize) -> io::Result<ScanOutcome> {
    // Fail early, and cheaply, if the root is not a readable directory.
    drop(std::fs::read_dir(root)?);
    let threads = if threads == 0 {
        std::thread::available_parallelism().map_or(4, |n| n.get())
    } else {
        threads
    }
    .clamp(1, MAX_THREADS);
    let root_str = root.to_string_lossy();
    let shared = Shared {
        queue: Mutex::new(Queue {
            dirs: vec![(root.to_path_buf(), SCAN_ROOT_FRN)],
            active: 0,
        }),
        wake: Condvar::new(),
        index: Mutex::new(Index::new(&root_str, SCAN_ROOT_FRN, IndexSource::Scan)),
        next_frn: AtomicU64::new(1),
        unreadable: AtomicU64::new(0),
        cancel,
    };
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| worker(&shared));
        }
    });
    Ok(ScanOutcome {
        index: shared.index.into_inner().unwrap_or_else(|e| e.into_inner()),
        unreadable_dirs: shared.unreadable.load(Ordering::Relaxed),
        cancelled: cancel.load(Ordering::Relaxed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;

    /// Creates a file, asserting the target is inside the temporary folder first.
    fn write_in(tmp: &Path, rel: &str, bytes: &[u8]) {
        let path = tmp.join(rel);
        assert!(path.starts_with(tmp));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn relative_paths(outcome: &ScanOutcome, root: &Path) -> BTreeSet<String> {
        let ix = &outcome.index;
        ix.slots()
            .map(|s| {
                let p = ix.path_of(s).expect("every scanned entry has a path");
                p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn scans_a_temp_tree() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        write_in(root, "a.txt", b"hello");
        write_in(root, "docs/b.txt", b"");
        write_in(root, "docs/deep/er/c.bin", &[0u8; 1000]);
        write_in(root, "Ünï/ç.txt", b"x");
        fs::create_dir_all(root.join("empty")).unwrap();

        for threads in [1, 4] {
            let never = AtomicBool::new(false);
            let out = scan(root, &never, threads).unwrap();
            assert!(!out.cancelled);
            assert_eq!(out.unreadable_dirs, 0);
            let expected: BTreeSet<String> = [
                "a.txt",
                "docs",
                "docs/b.txt",
                "docs/deep",
                "docs/deep/er",
                "docs/deep/er/c.bin",
                "Ünï",
                "Ünï/ç.txt",
                "empty",
            ]
            .into_iter()
            .map(String::from)
            .collect();
            assert_eq!(relative_paths(&out, root), expected);
            let ix = &out.index;
            assert_eq!(ix.source(), IndexSource::Scan);
            assert_eq!(ix.journal(), None);
            let by_name = |n: &str| ix.slots().find(|&s| ix.name(s) == n).unwrap();
            assert_eq!(ix.size(by_name("c.bin")), 1000);
            assert_eq!(ix.size(by_name("a.txt")), 5);
            assert!(ix.is_dir(by_name("deep")));
            assert!(!ix.is_dir(by_name("b.txt")));
            assert!(ix.mtime(by_name("a.txt")) > 0);
            let hits = crate::search::search(ix, "ç", 10, &never);
            assert_eq!(hits.slots, vec![by_name("ç.txt")]);
        }
    }

    #[test]
    fn does_not_recurse_through_reparse_points() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        write_in(root, "real/inside.txt", b"1");
        // A directory symlink back to the root would loop forever if followed. Creating symlinks needs a privilege
        // (or Developer Mode); a junction does not, so try both.
        let link = root.join("loop");
        assert!(link.starts_with(root));
        let made = std::os::windows::fs::symlink_dir(root, &link).is_ok()
            || std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(root)
                .output()
                .is_ok_and(|o| o.status.success());
        if !made {
            eprintln!("skipped: could not create a symlink or junction in the temp folder");
            return;
        }
        let never = AtomicBool::new(false);
        let out = scan(root, &never, 2).unwrap();
        let expected: BTreeSet<String> = ["real", "real/inside.txt", "loop"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(relative_paths(&out, root), expected);
        let ix = &out.index;
        let link_slot = ix.slots().find(|&s| ix.name(s) == "loop").unwrap();
        assert_ne!(ix.attrs(link_slot) & ATTR_REPARSE_POINT, 0);
    }

    #[test]
    fn cancelled_scan_stops_and_missing_root_fails() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        write_in(root, "x/y/z.txt", b"1");
        let cancelled = AtomicBool::new(true);
        let out = scan(root, &cancelled, 2).unwrap();
        assert!(out.cancelled);
        assert!(out.index.is_empty());
        let never = AtomicBool::new(false);
        assert!(scan(&root.join("does-not-exist"), &never, 2).is_err());
    }
}
