//! Adds up the size of everything inside a folder.
//!
//! Uses only what directory enumeration returns: no file is opened, so cloud
//! placeholders are not downloaded. Links and junctions are counted as
//! themselves and never followed.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const REPARSE_POINT: u32 = 0x400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderSize {
    pub bytes: u64,
    pub files: u64,
    /// Folders that could not be read (no permission, or gone): the total is then a lower bound.
    pub unreadable: u64,
}

/// `None` if `cancel` was set before the walk finished.
pub fn folder_size(root: &Path, cancel: &AtomicBool) -> Option<FolderSize> {
    use std::os::windows::fs::MetadataExt;
    let mut total = FolderSize::default();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            total.unreadable += 1;
            continue;
        };
        for entry in entries.flatten() {
            // On Windows this metadata comes with the enumeration: no extra call per file.
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() && meta.file_attributes() & REPARSE_POINT == 0 {
                pending.push(entry.path());
            } else if !meta.is_dir() {
                total.bytes += meta.file_size();
                total.files += 1;
            }
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_nested_files_and_can_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(tmp.path().join("one.bin"), [0u8; 10]).unwrap();
        std::fs::write(nested.join("two.bin"), [0u8; 32]).unwrap();
        let never = AtomicBool::new(false);
        assert_eq!(
            folder_size(tmp.path(), &never),
            Some(FolderSize {
                bytes: 42,
                files: 2,
                unreadable: 0
            })
        );
        assert_eq!(folder_size(tmp.path(), &AtomicBool::new(true)), None);
        let missing = folder_size(&tmp.path().join("missing"), &never).unwrap();
        assert_eq!((missing.bytes, missing.unreadable), (0, 1));
    }
}
