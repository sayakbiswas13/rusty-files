//! Path helpers: long-path form for Win32 calls, and breadcrumb segments.

use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};

/// Null-terminated UTF-16 in extended-length form (`\\?\C:\...` or
/// `\\?\UNC\server\share\...`) so paths over 260 characters work.
pub fn to_wide_extended(path: &Path) -> Vec<u16> {
    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    let bs = b'\\' as u16;
    let starts = |p: &str| {
        let p: Vec<u16> = p.encode_utf16().collect();
        raw.len() >= p.len() && raw[..p.len()] == p[..]
    };
    let mut out: Vec<u16> = Vec::with_capacity(raw.len() + 8);
    if starts(r"\\?\") || starts(r"\\.\") {
        out.extend_from_slice(&raw);
    } else if starts(r"\\") {
        out.extend(r"\\?\UNC\".encode_utf16());
        out.extend_from_slice(&raw[2..]);
    } else if raw.len() >= 2 && raw[1] == b':' as u16 {
        out.extend(r"\\?\".encode_utf16());
        out.extend(raw.iter().map(|&c| if c == b'/' as u16 { bs } else { c }));
    } else {
        out.extend_from_slice(&raw);
    }
    out.push(0);
    out
}

pub fn join_wide(dir: &Path, name: &[u16]) -> PathBuf {
    dir.join(std::ffi::OsString::from_wide(name))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub label: String,
    pub path: PathBuf,
}

/// Splits a path into clickable segments, each with the full path it leads to.
pub fn crumbs(path: &Path) -> Vec<Crumb> {
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                acc.push(p.as_os_str());
                let label = match p.kind() {
                    Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("{}:", d as char),
                    Prefix::UNC(s, sh) | Prefix::VerbatimUNC(s, sh) => {
                        format!(r"\\{}\{}", s.to_string_lossy(), sh.to_string_lossy())
                    }
                    _ => p.as_os_str().to_string_lossy().into_owned(),
                };
                acc.push(r"\");
                out.push(Crumb {
                    label,
                    path: acc.clone(),
                });
            }
            Component::RootDir => {}
            Component::Normal(s) => {
                acc.push(s);
                out.push(Crumb {
                    label: s.to_string_lossy().into_owned(),
                    path: acc.clone(),
                });
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    out
}

pub fn display_name(path: &Path) -> String {
    match path.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => crumbs(path)
            .first()
            .map(|c| c.label.clone())
            .unwrap_or_else(|| lossy(path.as_os_str())),
    }
}

fn lossy(s: &OsStr) -> String {
    s.to_string_lossy().into_owned()
}

/// Turns typed text into a path: trims quotes and expands `%VAR%` and `~`.
pub fn parse_user_path(text: &str) -> Option<PathBuf> {
    let t = text.trim().trim_matches('"');
    if t.is_empty() {
        return None;
    }
    let mut s = String::new();
    let mut rest = t;
    while let Some(a) = rest.find('%') {
        if let Some(b) = rest[a + 1..].find('%') {
            let var = &rest[a + 1..a + 1 + b];
            s.push_str(&rest[..a]);
            match std::env::var(var) {
                Ok(v) if !var.is_empty() => s.push_str(&v),
                _ => s.push_str(&rest[a..a + b + 2]),
            }
            rest = &rest[a + b + 2..];
        } else {
            break;
        }
    }
    s.push_str(rest);
    if (s == "~" || s.starts_with("~\\") || s.starts_with("~/"))
        && let Ok(home) = std::env::var("USERPROFILE")
    {
        s = format!("{home}{}", &s[1..]);
    }
    if s.len() == 2 && s.ends_with(':') {
        s.push('\\');
    }
    let p = PathBuf::from(s.replace('/', "\\"));
    p.is_absolute().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[u16]) -> String {
        String::from_utf16_lossy(&v[..v.len() - 1])
    }

    #[test]
    fn extended_forms() {
        assert_eq!(s(&to_wide_extended(Path::new(r"C:\a\b"))), r"\\?\C:\a\b");
        assert_eq!(
            s(&to_wide_extended(Path::new(r"\\srv\share\x"))),
            r"\\?\UNC\srv\share\x"
        );
        assert_eq!(s(&to_wide_extended(Path::new(r"\\?\C:\a"))), r"\\?\C:\a");
    }

    #[test]
    fn crumbs_for_drive_and_unc() {
        let c = crumbs(Path::new(r"C:\Users\me"));
        assert_eq!(
            c.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
            ["C:", "Users", "me"]
        );
        assert_eq!(c[0].path, PathBuf::from(r"C:\"));
        assert_eq!(c[2].path, PathBuf::from(r"C:\Users\me"));
        let c = crumbs(Path::new(r"\\srv\share\dir"));
        assert_eq!(c[0].label, r"\\srv\share");
        assert_eq!(c[1].path, PathBuf::from(r"\\srv\share\dir"));
    }

    #[test]
    fn user_paths() {
        assert_eq!(parse_user_path("c:"), Some(PathBuf::from(r"c:\")));
        assert_eq!(parse_user_path("\"C:/a/b\""), Some(PathBuf::from(r"C:\a\b")));
        assert_eq!(parse_user_path("relative"), None);
    }
}
