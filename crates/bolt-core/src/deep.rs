//! Gathers the files of some types from a folder and everything under it into one listing,
//! for the view that shows all pictures below a folder together.
//!
//! Names in the listing are paths relative to the root (`holiday\beach.jpg`), so joining the
//! root and a name gives the file. Junctions and symlinks are not followed; hidden and system
//! folders are skipped. Nothing is opened: only directory entries are read.

use crate::listing::Listing;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

const ATTR_HIDDEN: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;
const ATTR_REPARSE_POINT: u32 = 0x400;

/// The files under `root` whose extension (lower case, no dot) is in `types`, at most `max` of them.
/// The flag is true when the limit or `cancelled` ended the walk early.
pub fn collect(root: &Path, types: &[&str], max: usize, cancelled: &dyn Fn() -> bool) -> (Listing, bool) {
    let mut listing = Listing::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue; // No access, or gone.
        };
        for entry in entries.flatten() {
            if cancelled() {
                return (listing, true);
            }
            // On Windows this comes with the directory entry: no extra call per file.
            let Ok(meta) = entry.metadata() else { continue };
            let attrs = meta.file_attributes();
            if attrs & ATTR_REPARSE_POINT != 0 {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                if attrs & (ATTR_HIDDEN | ATTR_SYSTEM) == 0 {
                    pending.push(path);
                }
                continue;
            }
            let wanted = path
                .extension()
                .is_some_and(|ext| types.contains(&ext.to_string_lossy().to_ascii_lowercase().as_str()));
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            if !wanted {
                continue;
            }
            if listing.len() >= max {
                return (listing, true);
            }
            let name: Vec<u16> = relative.as_os_str().encode_wide().collect();
            listing.push(&name, meta.len(), meta.last_write_time() as i64, attrs, 0);
            listing.stamp_created(meta.creation_time() as i64);
        }
    }
    (listing, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gathers_wanted_types_from_subfolders_with_relative_names() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        for file in ["top.jpg", "notes.txt", "a/one.PNG", "a/b/two.jpg", "a/b/skip.doc"] {
            let path = root.join(file);
            assert!(path.starts_with(temp.path()));
            std::fs::write(path, "x").unwrap();
        }
        let (listing, early) = collect(root, &["jpg", "png"], 100, &|| false);
        let mut names: Vec<String> = (0..listing.len()).map(|i| listing.name_string(i)).collect();
        names.sort();
        assert_eq!(names, ["a\\b\\two.jpg", "a\\one.PNG", "top.jpg"]);
        assert!(!early);
        for i in 0..listing.len() {
            assert!(crate::path::join_wide(root, listing.name(i)).is_file());
        }
        let (limited, early) = collect(root, &["jpg", "png"], 2, &|| false);
        assert_eq!((limited.len(), early), (2, true));
    }
}
