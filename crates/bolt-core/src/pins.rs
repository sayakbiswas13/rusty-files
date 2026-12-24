//! The folders pinned to the sidebar, remembered between runs.
//!
//! Stored as plain text, one folder path per line, so it is easy to read,
//! edit and back up. Reading and writing touch the disk: not for the UI thread.

use crate::places::{Place, PlaceKind};
use std::path::{Path, PathBuf};

/// Where settings live: `%APPDATA%\Rusty Files`, or the folder named by
/// `RUSTY_FILES_CONFIG_DIR` (used by tests so they never touch real settings).
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RUSTY_FILES_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Rusty Files"))
}

pub fn pins_file() -> Option<PathBuf> {
    Some(config_dir()?.join("pinned.txt"))
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// A pin for `path`: one of the well-known folders if it is one, otherwise a plain folder.
pub fn place_for(path: &Path, known: &[Place]) -> Place {
    known
        .iter()
        .find(|k| same_path(&k.path, path))
        .cloned()
        .unwrap_or_else(|| Place {
            kind: PlaceKind::Folder,
            name: crate::path::display_name(path),
            path: path.to_path_buf(),
        })
}

/// The saved pins, or `known` (the usual Windows folders) when nothing has been saved yet.
pub fn load(file: &Path, known: &[Place]) -> Vec<Place> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return known.to_vec();
    };
    let mut pins: Vec<Place> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let path = Path::new(line);
        if path.is_absolute() && !pins.iter().any(|p| same_path(&p.path, path)) {
            pins.push(place_for(path, known));
        }
    }
    pins
}

/// Saves the pins. Writes a temporary file and renames it, so a crash never leaves half a list.
pub fn save(file: &Path, pins: &[Place]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text: String = pins.iter().map(|p| format!("{}\n", p.path.display())).collect();
    let temp = file.with_extension("txt.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Vec<Place> {
        vec![Place {
            kind: PlaceKind::Documents,
            name: "Documents".into(),
            path: PathBuf::from(r"C:\Users\x\Documents"),
        }]
    }

    #[test]
    fn first_run_uses_the_known_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let pins = load(&tmp.path().join("pinned.txt"), &known());
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].kind, PlaceKind::Documents);
    }

    #[test]
    fn saved_pins_round_trip_in_order_without_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("nested").join("pinned.txt");
        assert!(file.starts_with(tmp.path()));
        let pins = vec![
            place_for(Path::new(r"D:\Work\Project"), &known()),
            place_for(Path::new(r"c:\users\x\documents"), &known()),
        ];
        save(&file, &pins).unwrap();
        std::fs::write(
            &file,
            format!(
                "{}\nD:\\Work\\Project\nnot absolute\n\n",
                std::fs::read_to_string(&file).unwrap()
            ),
        )
        .unwrap();
        let loaded = load(&file, &known());
        assert_eq!(loaded.len(), 2);
        assert_eq!(
            (loaded[0].kind, loaded[0].name.as_str()),
            (PlaceKind::Folder, "Project")
        );
        assert_eq!(loaded[1].kind, PlaceKind::Documents);
    }

    #[test]
    fn an_empty_saved_list_stays_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("pinned.txt");
        save(&file, &[]).unwrap();
        assert!(load(&file, &known()).is_empty());
    }
}
