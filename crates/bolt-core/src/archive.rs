//! ZIP and tar archives, through the `tar.exe` (bsdtar) that ships with Windows.
//! Nothing is ever overwritten: an archive or an extraction folder always gets a
//! name that is not in use yet.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A tool from the Windows system folder, by full path so nothing else on PATH can stand in for it.
pub(crate) fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

/// `stem.ext` in `dir`, or `stem (2).ext` and so on if that exists.
pub fn unused_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut n = 1u32;
    loop {
        let name = if n == 1 {
            format!("{stem}{ext}")
        } else {
            format!("{stem} ({n}){ext}")
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// Whether `path` looks like something `extract` can open.
pub fn is_archive(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        ["zip", "tar", "gz", "tgz", "7z"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

fn run(command: &mut Command) -> Result<(), String> {
    let output = command
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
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

/// Packs `sources` (all in one folder) into a new `.zip` next to them and returns its path.
pub fn compress(sources: &[PathBuf]) -> Result<PathBuf, String> {
    compress_as(sources, ".zip")
}

/// The same, as another kind of archive: `ext` is `.zip`, `.7z`, `.tar` or `.tar.gz`
/// (`tar.exe` picks the format from the name).
pub fn compress_as(sources: &[PathBuf], ext: &str) -> Result<PathBuf, String> {
    compress_with(sources, ext, None)
}

/// A password is something `tar.exe` can take on its command line: no control characters, not empty.
pub(crate) fn usable_password(password: &str) -> Result<(), String> {
    if password.is_empty() {
        return Err("Type a password".into());
    }
    if password.chars().any(char::is_control) {
        return Err("That password has characters that can\u{2019}t be used".into());
    }
    Ok(())
}

/// Whether opening this archive's files needs a password (ZIP only: the others are not checked).
pub fn needs_password(archive: &Path) -> bool {
    let zip = archive.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    zip && crate::zip::read_entries(archive).is_ok_and(|entries| entries.iter().any(|entry| entry.encrypted))
}

/// Compresses like [`compress_as`]; with a password the ZIP is encrypted with AES-256.
/// The password is passed to `tar.exe` as an argument, so other programs running as the same
/// user could see it for the moment the tool runs.
pub fn compress_with(sources: &[PathBuf], ext: &str, password: Option<&str>) -> Result<PathBuf, String> {
    if ![".zip", ".7z", ".tar", ".tar.gz"].contains(&ext) {
        return Err("That kind of archive cannot be made".into());
    }
    if let Some(password) = password {
        usable_password(password)?;
        if ext != ".zip" {
            return Err("Only ZIP archives can have a password".into());
        }
    }
    let first = sources.first().ok_or("Nothing to compress")?;
    let dir = first.parent().ok_or("That item has no folder")?;
    if sources.iter().any(|source| source.parent() != Some(dir)) {
        return Err("The items are not in one folder".into());
    }
    let stem = if sources.len() == 1 {
        first.file_stem()
    } else {
        dir.file_name()
    }
    .map(|name| name.to_string_lossy().into_owned())
    .unwrap_or_else(|| "Archive".into());
    let dest = unused_path(dir, &stem, ext);
    let mut command = Command::new(system_tool("tar.exe"));
    command.arg("-a").arg("-c").arg("-f").arg(&dest);
    if let Some(password) = password {
        command
            .arg("--options")
            .arg("zip:encryption=aes256")
            .arg("--passphrase")
            .arg(password);
    }
    command.arg("-C").arg(dir).arg("--");
    for source in sources {
        let name = source.file_name().ok_or("An item has no name")?;
        // A leading `@` would make tar read the name as another archive to include.
        if name.to_string_lossy().starts_with('@') {
            command.arg(Path::new(".").join(name));
        } else {
            command.arg(name);
        }
    }
    run(&mut command).inspect_err(|_| {
        // The half-written archive is ours: it did not exist before this call.
        let _ = std::fs::remove_file(&dest);
    })?;
    Ok(dest)
}

/// Unpacks `archive` into a new folder next to it and returns that folder.
pub fn extract(archive: &Path) -> Result<PathBuf, String> {
    extract_with(archive, None)
}

/// Unpacks like [`extract`], opening a password-protected ZIP with `password`.
/// A wrong password leaves nothing behind.
pub fn extract_with(archive: &Path, password: Option<&str>) -> Result<PathBuf, String> {
    if let Some(password) = password {
        usable_password(password)?;
    }
    let dir = archive.parent().ok_or("That archive has no folder")?;
    let mut stem = archive
        .file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Extracted".into());
    if let Some(shorter) = stem.strip_suffix(".tar") {
        stem = shorter.to_string();
    }
    let dest = unused_path(dir, &stem, "");
    std::fs::create_dir(&dest).map_err(|error| error.to_string())?;
    let mut command = Command::new(system_tool("tar.exe"));
    command.arg("-x").arg("-f").arg(archive).arg("-C").arg(&dest);
    if let Some(password) = password {
        command.arg("--passphrase").arg(password);
    }
    run(&mut command).map_err(|error| {
        if password.is_some() {
            // The folder is ours (made above, it did not exist before): a wrong password
            // leaves only empty files in it.
            let _ = std::fs::remove_dir_all(&dest);
            // tar reports only a general failure; with a password given, that is the likely cause.
            if needs_password(archive) {
                return "Wrong password".to_string();
            }
        } else {
            // Only removed if nothing was unpacked into it.
            let _ = std::fs::remove_dir(&dest);
        }
        error
    })?;
    Ok(dest)
}

/// The SHA-256 of a file, as lowercase hex, computed by Windows' own `certutil`.
pub fn sha256(file: &Path) -> Result<String, String> {
    let output = Command::new(system_tool("certutil.exe"))
        .arg("-hashfile")
        .arg(file)
        .arg("SHA256")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .map(|line| line.replace(' ', ""))
        .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|line| line.to_lowercase())
        .ok_or_else(|| "Windows could not hash that file".to_string())
}

/// Whether `name` fits `pattern`: `*` is any run of characters, `?` any one,
/// letter case is ignored. A pattern with neither matches anywhere in the name.
pub fn name_matches(pattern: &str, name: &str) -> bool {
    let lower = |text: &str| text.to_lowercase().chars().collect::<Vec<char>>();
    let (pattern, name) = (lower(pattern.trim()), lower(name));
    if !pattern.iter().any(|c| matches!(c, '*' | '?')) {
        return pattern.is_empty() || name.windows(pattern.len()).any(|part| part == pattern.as_slice());
    }
    // Classic two-pointer wildcard match with backtracking to the last `*`.
    let (mut p, mut n, mut star, mut mark) = (0, 0, None, 0);
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = n;
            p += 1;
        } else if let Some(at) = star {
            p = at + 1;
            mark += 1;
            n = mark;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn patterns() {
        assert!(name_matches("*.txt", "Notes.TXT"));
        assert!(name_matches("img_????.png", "IMG_0042.png"));
        assert!(!name_matches("*.txt", "notes.txt.bak"));
        assert!(name_matches("port", "Report 2026.docx"));
        assert!(name_matches("a*b*c", "aXXbYYc"));
        assert!(!name_matches("a*b*c", "aXXbYY"));
    }

    #[test]
    fn unused_names_count_up() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        assert_eq!(unused_path(root, "a", ".zip"), root.join("a.zip"));
        fs::write(root.join("a.zip"), b"").unwrap();
        assert_eq!(unused_path(root, "a", ".zip"), root.join("a (2).zip"));
    }

    #[test]
    fn zip_round_trip_never_overwrites() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::write(root.join("one.txt"), b"first").unwrap();
        fs::create_dir(root.join("box")).unwrap();
        fs::write(root.join("box").join("two.txt"), b"second").unwrap();

        let zip = compress(&[root.join("one.txt"), root.join("box")]).unwrap();
        assert!(zip.starts_with(root) && zip.is_file());
        // A second archive gets its own name.
        let again = compress(&[root.join("one.txt"), root.join("box")]).unwrap();
        assert_ne!(zip, again);

        let out = extract(&zip).unwrap();
        assert!(out.starts_with(root) && out != root);
        assert_eq!(fs::read(out.join("one.txt")).unwrap(), b"first");
        assert_eq!(fs::read(out.join("box").join("two.txt")).unwrap(), b"second");
        // The originals are untouched.
        assert_eq!(fs::read(root.join("one.txt")).unwrap(), b"first");
    }

    #[test]
    fn other_archive_kinds_round_trip() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::write(root.join("one.txt"), b"first").unwrap();
        for ext in [".7z", ".tar", ".tar.gz"] {
            let made = compress_as(&[root.join("one.txt")], ext).unwrap();
            assert!(made.starts_with(root) && made.is_file(), "{ext}");
            assert!(made.to_string_lossy().ends_with(ext));
            let out = extract(&made).unwrap();
            assert!(out.starts_with(root));
            assert_eq!(fs::read(out.join("one.txt")).unwrap(), b"first", "{ext}");
        }
        assert!(compress_as(&[root.join("one.txt")], ".exe").is_err());
    }

    #[test]
    fn password_zip_round_trip() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        fs::write(root.join("secret.txt"), b"hidden").unwrap();
        let made = compress_with(&[root.join("secret.txt")], ".zip", Some("open sesame")).unwrap();
        assert!(made.starts_with(root));
        assert!(needs_password(&made));
        assert_eq!(extract_with(&made, Some("nope")).unwrap_err(), "Wrong password");
        // The failed try left no folder behind.
        assert!(!root.join("secret").exists());
        let out = extract_with(&made, Some("open sesame")).unwrap();
        assert!(out.starts_with(root));
        assert_eq!(fs::read(out.join("secret.txt")).unwrap(), b"hidden");
        assert!(compress_with(&[root.join("secret.txt")], ".7z", Some("x")).is_err());
        assert!(compress_with(&[root.join("secret.txt")], ".zip", Some("")).is_err());
        let plain = compress(&[root.join("secret.txt")]).unwrap();
        assert!(!needs_password(&plain));
    }

    #[test]
    fn sha256_of_known_content() {
        let temp = tempfile::TempDir::new().unwrap();
        let file = temp.path().join("abc.txt");
        fs::write(&file, b"abc").unwrap();
        assert_eq!(
            sha256(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
