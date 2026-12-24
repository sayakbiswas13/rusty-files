//! Looking inside a ZIP file as if it were a folder. Read-only.
//!
//! Only the archive's table of contents (the central directory) is read here; nothing is
//! decompressed. Pulling items out goes through `tar.exe`, into a folder the caller names.
//! The archive is untrusted input: every length is checked before it is used.

use crate::listing::{ATTR_DIRECTORY, ATTR_RECALL_ON_DATA_ACCESS, ATTR_RECALL_ON_OPEN, Listing};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The end record is 22 bytes plus a comment of at most 65535.
const TAIL_MAX: u64 = 22 + 65_535;
/// A table of contents larger than this is refused rather than read into memory.
const DIRECTORY_MAX: u64 = 256 * 1024 * 1024;

/// One item in the archive. `path` uses `/`; a folder's path ends with one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    pub path: String,
    pub size: u64,
    pub dos_date: u16,
    pub dos_time: u16,
    /// Its contents need a password.
    pub encrypted: bool,
}

/// If `path` leads into a ZIP file, the archive and the place inside it (`/` separated, no
/// leading or trailing separator; empty at the top). Touches the disk only for `.zip` components.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    for ancestor in path.ancestors() {
        let is_zip = ancestor
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if is_zip && std::fs::metadata(ancestor).is_ok_and(|meta| meta.is_file()) {
            let inner = path.strip_prefix(ancestor).ok()?;
            let inner: Vec<String> = inner
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect();
            return Some((ancestor.to_path_buf(), inner.join("/")));
        }
    }
    None
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Reads the archive's table of contents.
pub fn read_entries(archive: &Path) -> Result<Vec<ZipEntry>, String> {
    let meta = std::fs::metadata(archive).map_err(|error| error.to_string())?;
    if meta.file_attributes() & (ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN) != 0 {
        // Reading it would download it.
        return Err("This archive is in the cloud only. Download it first to look inside.".into());
    }
    let mut file = File::open(archive).map_err(|error| error.to_string())?;
    let len = meta.len();
    let tail_len = len.min(TAIL_MAX);
    let mut tail = vec![0u8; tail_len as usize];
    file.seek(SeekFrom::Start(len - tail_len))
        .and_then(|_| file.read_exact(&mut tail))
        .map_err(|error| error.to_string())?;
    let (dir_offset, dir_size) = locate_directory(&mut file, &tail, len - tail_len)?;
    if dir_size > DIRECTORY_MAX || dir_offset.checked_add(dir_size).is_none_or(|end| end > len) {
        return Err("This ZIP file is damaged or too large to list".into());
    }
    let mut directory = vec![0u8; dir_size as usize];
    file.seek(SeekFrom::Start(dir_offset))
        .and_then(|_| file.read_exact(&mut directory))
        .map_err(|error| error.to_string())?;
    Ok(parse_directory(&directory))
}

/// Where the table of contents is and how long, from the end record (or its 64-bit form).
fn locate_directory(file: &mut File, tail: &[u8], tail_start: u64) -> Result<(u64, u64), String> {
    let not_zip = || "This is not a ZIP file".to_string();
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&at| u32_at(tail, at) == Some(0x0605_4b50))
        .ok_or_else(not_zip)?;
    let size = u32_at(tail, end + 12).ok_or_else(not_zip)?;
    let offset = u32_at(tail, end + 16).ok_or_else(not_zip)?;
    if size != u32::MAX && offset != u32::MAX {
        return Ok((offset as u64, size as u64));
    }
    // ZIP64: a locator sits just before the end record and points at the real one.
    let locator = end.checked_sub(20).ok_or_else(not_zip)?;
    if u32_at(tail, locator) != Some(0x0706_4b50) {
        return Err(not_zip());
    }
    let record_at = u64_at(tail, locator + 8).ok_or_else(not_zip)?;
    if record_at >= tail_start + end as u64 {
        return Err(not_zip());
    }
    let mut record = [0u8; 56];
    file.seek(SeekFrom::Start(record_at))
        .and_then(|_| file.read_exact(&mut record))
        .map_err(|error| error.to_string())?;
    if u32_at(&record, 0) != Some(0x0606_4b50) {
        return Err(not_zip());
    }
    Ok((
        u64_at(&record, 48).ok_or_else(not_zip)?,
        u64_at(&record, 40).ok_or_else(not_zip)?,
    ))
}

/// Every well-formed record in a table of contents. Stops at the first malformed one.
pub fn parse_directory(directory: &[u8]) -> Vec<ZipEntry> {
    let mut entries = Vec::new();
    let mut at = 0usize;
    while u32_at(directory, at) == Some(0x0201_4b50) {
        let (Some(flags), Some(dos_time), Some(dos_date), Some(size), Some(name_len), Some(extra_len), Some(note_len)) = (
            u16_at(directory, at + 8),
            u16_at(directory, at + 12),
            u16_at(directory, at + 14),
            u32_at(directory, at + 24),
            u16_at(directory, at + 28),
            u16_at(directory, at + 30),
            u16_at(directory, at + 32),
        ) else {
            break;
        };
        let name_at = at + 46;
        let extra_at = name_at + name_len as usize;
        let next = extra_at + extra_len as usize + note_len as usize;
        let (Some(name), Some(extra)) = (
            directory.get(name_at..extra_at),
            directory.get(extra_at..extra_at + extra_len as usize),
        ) else {
            break;
        };
        let mut size = size as u64;
        if size == u32::MAX as u64 {
            // The real size is the first field of the ZIP64 extra block.
            size = zip64_size(extra).unwrap_or(size);
        }
        // Bit 11 marks UTF-8; older archives use a DOS code page, shown as best it can be.
        let path = String::from_utf8_lossy(name).replace('\\', "/");
        if is_safe(&path) {
            entries.push(ZipEntry {
                path,
                size,
                dos_date,
                dos_time,
                encrypted: flags & 1 != 0,
            });
        }
        at = next;
    }
    entries
}

fn zip64_size(extra: &[u8]) -> Option<u64> {
    let mut at = 0usize;
    while let (Some(id), Some(len)) = (u16_at(extra, at), u16_at(extra, at + 2)) {
        if id == 1 {
            return u64_at(extra, at + 4);
        }
        at += 4 + len as usize;
    }
    None
}

/// A path that stays inside the archive: relative, with no `..`, drive or empty parts.
fn is_safe(path: &str) -> bool {
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    !trimmed.is_empty()
        && trimmed
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(':'))
}

/// The DOS date and time (local) as a Windows file time (UTC); 0 if it is not a real date.
fn file_time(dos_date: u16, dos_time: u16) -> i64 {
    use windows::Win32::Foundation::FILETIME;
    let mut out = FILETIME::default();
    // SAFETY: `out` is a valid FILETIME for the call to fill in; the call needs no COM state.
    let ok = unsafe { windows::Win32::System::Com::CoDosDateTimeToFileTime(dos_date, dos_time, &mut out) };
    if ok.as_bool() {
        ((out.dwHighDateTime as i64) << 32) | out.dwLowDateTime as i64
    } else {
        0
    }
}

/// What is directly inside `inner` (see `split`), from an archive's entries.
/// Folders that have no record of their own still appear.
pub fn children(entries: &[ZipEntry], inner: &str, listing: &mut Listing) {
    let prefix = if inner.is_empty() {
        String::new()
    } else {
        format!("{inner}/")
    };
    // Name -> (size, date, time, is a folder), in first-seen order.
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut found: Vec<(&str, u64, u16, u16, bool)> = Vec::new();
    for entry in entries {
        let Some(rest) = entry.path.strip_prefix(prefix.as_str()) else {
            continue;
        };
        let (name, is_dir, own) = match rest.split_once('/') {
            Some((name, below)) => (name, true, below.is_empty()),
            None => (rest, false, true),
        };
        if name.is_empty() {
            continue;
        }
        let record = (
            name,
            if is_dir { 0 } else { entry.size },
            entry.dos_date,
            entry.dos_time,
            is_dir,
        );
        match seen.get(name) {
            // A folder's own record carries its date; one met through its contents does not.
            Some(&at) if own => found[at] = record,
            Some(_) => {}
            None => {
                seen.insert(name, found.len());
                found.push(if own { record } else { (name, 0, 0, 0, true) });
            }
        }
    }
    for (name, size, date, time, is_dir) in found {
        let wide: Vec<u16> = name.encode_utf16().collect();
        let modified = if date == 0 { 0 } else { file_time(date, time) };
        listing.push(&wide, size, modified, if is_dir { ATTR_DIRECTORY } else { 0 }, 0);
    }
}

/// Lists one folder of an archive.
pub fn list(archive: &Path, inner: &str, listing: &mut Listing) -> Result<(), String> {
    let entries = read_entries(archive)?;
    // A place that is not in the archive is an error, not an empty folder.
    let prefix = format!("{inner}/");
    if !inner.is_empty() && !entries.iter().any(|entry| entry.path.starts_with(&prefix)) {
        return Err("That folder is not in the archive".into());
    }
    children(&entries, inner, listing);
    Ok(())
}

/// Unpacks `items` (paths inside the archive; folders with everything in them) into `dest`,
/// which must exist. `strip` leading folders are dropped from each unpacked path.
/// `tar.exe` does not replace files that are already there (`-k`).
pub fn extract_items(archive: &Path, items: &[String], strip: usize, dest: &Path) -> Result<(), String> {
    extract_items_with(archive, items, strip, dest, None)
}

/// Whether any of `items` (or anything inside them) needs a password.
pub fn items_encrypted(archive: &Path, items: &[String]) -> bool {
    let Ok(entries) = read_entries(archive) else {
        return false;
    };
    entries.iter().any(|entry| {
        entry.encrypted
            && items.iter().any(|item| {
                let item = item.trim_end_matches('/');
                entry.path == item || entry.path.strip_prefix(item).is_some_and(|rest| rest.starts_with('/'))
            })
    })
}

/// [`extract_items`] with the archive's password. The password is on `tar.exe`'s command line
/// while it runs. A wrong one fails with "Wrong password" and leaves nothing behind.
pub fn extract_items_with(
    archive: &Path,
    items: &[String],
    strip: usize,
    dest: &Path,
    password: Option<&str>,
) -> Result<(), String> {
    if items.iter().any(|item| !is_safe(item)) {
        return Err("That item cannot be unpacked".into());
    }
    // Where each item will land, for the ones that are not there yet.
    let made: Vec<Option<PathBuf>> = items
        .iter()
        .map(|item| {
            let name = item.trim_end_matches('/').split('/').skip(strip).collect::<PathBuf>();
            let target = dest.join(name);
            (target.starts_with(dest) && target != dest && !target.exists()).then_some(target)
        })
        .collect();
    let mut tool = Command::new(crate::archive::system_tool("tar.exe"));
    if let Some(password) = password {
        if crate::archive::usable_password(password).is_err() {
            return Err("Wrong password".into());
        }
        tool.arg("--passphrase").arg(password);
    }
    let output = tool
        .arg("-x")
        .arg("-k")
        .arg("-f")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .arg(format!("--strip-components={strip}"))
        .arg("--")
        .args(items.iter().map(|item| item.trim_end_matches('/')))
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else if items_encrypted(archive, items) {
        // The tool leaves files of rubbish behind when the password does not fit. Only what this
        // call made is removed: a file that was already there was never touched (`-k`).
        for left in made.into_iter().flatten() {
            if std::fs::metadata(&left).is_ok_and(|meta| meta.is_file()) {
                let _ = std::fs::remove_file(&left);
            }
        }
        Err("Wrong password".into())
    } else {
        let text = String::from_utf8_lossy(&output.stderr);
        Err(text
            .lines()
            .last()
            .unwrap_or("the archive tool failed")
            .trim()
            .to_string())
    }
}

/// The folder files opened from inside archives are unpacked into.
pub fn unpack_root() -> PathBuf {
    std::env::temp_dir().join("Rusty Files")
}

/// Removes this app's unpacked copies under `root` that are older than `older_than`: only folders
/// named `zip-*`, directly inside `root`. Returns how many were removed.
pub fn clean_unpacked(root: &Path, older_than: std::time::Duration) -> usize {
    let Ok(folders) = std::fs::read_dir(root) else { return 0 };
    let mut removed = 0;
    for folder in folders.flatten() {
        let path = folder.path();
        let ours = folder.file_name().to_string_lossy().starts_with("zip-") && path.parent() == Some(root);
        let Ok(meta) = folder.metadata() else { continue };
        let old = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= older_than);
        // A real folder only: never follow a link out of the temp folder.
        if ours && old && meta.is_dir() && !meta.file_type().is_symlink() && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_item_needs_the_right_password_and_a_wrong_one_leaves_nothing() {
        let temp = tempfile::TempDir::new().unwrap();
        let source = temp.path().join("secret.txt");
        std::fs::write(&source, "hidden words").unwrap();
        let archive = crate::archive::compress_with(&[source], ".zip", Some("pw123")).unwrap();
        assert!(archive.starts_with(temp.path()));
        let items = ["secret.txt".to_string()];
        assert!(items_encrypted(&archive, &items));
        let out = temp.path().join("out");
        std::fs::create_dir(&out).unwrap();
        assert_eq!(
            extract_items_with(&archive, &items, 0, &out, Some("nope")),
            Err("Wrong password".into())
        );
        assert!(!out.join("secret.txt").exists());
        // A file that was already there is not removed by a failed attempt.
        std::fs::write(out.join("secret.txt"), "mine").unwrap();
        let _ = extract_items_with(&archive, &items, 0, &out, Some("nope"));
        assert_eq!(std::fs::read_to_string(out.join("secret.txt")).unwrap(), "mine");
        std::fs::remove_file(out.join("secret.txt")).unwrap();
        extract_items_with(&archive, &items, 0, &out, Some("pw123")).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("secret.txt")).unwrap(), "hidden words");
    }

    #[test]
    fn cleaning_removes_only_old_unpack_folders() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        for name in ["zip-1-2", "zip-3-4", "other"] {
            let folder = root.join(name);
            assert!(folder.starts_with(temp.path()));
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("a.txt"), "x").unwrap();
        }
        assert_eq!(clean_unpacked(root, std::time::Duration::from_secs(3600)), 0);
        assert_eq!(clean_unpacked(root, std::time::Duration::ZERO), 2);
        assert!(root.join("other").join("a.txt").exists());
        assert!(!root.join("zip-1-2").exists());
    }

    fn names(listing: &Listing) -> Vec<(String, bool, u64)> {
        (0..listing.len())
            .map(|i| (listing.name_string(i), listing.entry(i).is_dir(), listing.entry(i).size))
            .collect()
    }

    /// Makes a real archive with `tar.exe` in a temp folder: `a.txt`, `docs/b.txt`, `docs/deep/c.txt`.
    fn sample() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("docs/deep")).unwrap();
        std::fs::write(src.join("a.txt"), b"hello").unwrap();
        std::fs::write(src.join("docs/b.txt"), b"1234567").unwrap();
        std::fs::write(src.join("docs/deep/c.txt"), b"x").unwrap();
        let archive = dir.path().join("sample.zip");
        assert!(archive.starts_with(dir.path()));
        let made = Command::new(crate::archive::system_tool("tar.exe"))
            .args(["-a", "-c", "-f"])
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .args(["a.txt", "docs"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        assert!(made.success());
        (dir, archive)
    }

    #[test]
    fn lists_the_top_and_a_folder() {
        let (_dir, archive) = sample();
        let mut top = Listing::new();
        list(&archive, "", &mut top).unwrap();
        let mut got = names(&top);
        got.sort();
        assert_eq!(got, vec![("a.txt".into(), false, 5), ("docs".into(), true, 0)]);
        assert!(
            top.entry(top.find_name(&"a.txt".encode_utf16().collect::<Vec<_>>()).unwrap())
                .modified
                > 0
        );

        let mut docs = Listing::new();
        list(&archive, "docs", &mut docs).unwrap();
        let mut got = names(&docs);
        got.sort();
        assert_eq!(got, vec![("b.txt".into(), false, 7), ("deep".into(), true, 0)]);
        assert!(list(&archive, "nowhere", &mut Listing::new()).is_err());
    }

    #[test]
    fn splits_a_path_through_an_archive() {
        let (dir, archive) = sample();
        assert_eq!(split(&archive), Some((archive.clone(), String::new())));
        assert_eq!(
            split(&archive.join("docs").join("deep")),
            Some((archive.clone(), "docs/deep".into()))
        );
        assert_eq!(split(dir.path()), None);
        // A folder that merely ends in .zip is a folder.
        let folder = dir.path().join("folder.zip");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(split(&folder.join("x")), None);
    }

    #[test]
    fn unpacks_only_what_was_asked_for_and_never_replaces() {
        let (dir, archive) = sample();
        let dest = dir.path().join("out");
        std::fs::create_dir(&dest).unwrap();
        assert!(dest.starts_with(dir.path()));
        extract_items(&archive, &["docs/b.txt".into()], 1, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("b.txt")).unwrap(), b"1234567");
        assert!(!dest.join("a.txt").exists());
        // Already there: left alone.
        std::fs::write(dest.join("b.txt"), b"mine").unwrap();
        let _ = extract_items(&archive, &["docs/b.txt".into()], 1, &dest);
        assert_eq!(std::fs::read(dest.join("b.txt")).unwrap(), b"mine");
        assert!(extract_items(&archive, &["../evil".into()], 0, &dest).is_err());
    }

    #[test]
    fn hostile_tables_do_not_panic() {
        assert!(parse_directory(&[]).is_empty());
        assert!(parse_directory(&[0x50, 0x4b, 0x01, 0x02]).is_empty());
        // A record whose name length runs past the end.
        let mut record = vec![0u8; 46];
        record[..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
        record[28..30].copy_from_slice(&500u16.to_le_bytes());
        assert!(parse_directory(&record).is_empty());
        // Names that would leave the archive are dropped.
        for bad in ["../x", "/x", "a//b", "C:/x", "a/../b", ""] {
            assert!(!is_safe(bad), "{bad}");
        }
        assert!(is_safe("a/b/"));
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.zip");
        std::fs::write(&junk, vec![7u8; 100]).unwrap();
        assert!(read_entries(&junk).is_err());
    }
}
