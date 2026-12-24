//! Display formatting. Cheap enough to run only for visible rows.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// FILETIME ticks (UTC) to a short local date and time, e.g. "23 Dec 2026  14:05".
pub fn local_datetime(filetime: i64) -> String {
    if filetime <= 0 {
        return String::new();
    }
    let ft = FILETIME {
        dwLowDateTime: filetime as u32,
        dwHighDateTime: (filetime >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: all pointers refer to valid local structs.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() {
            return String::new();
        }
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            local = utc;
        }
    }
    let m = MONTHS[(local.wMonth.clamp(1, 12) - 1) as usize];
    format!(
        "{:02} {m} {}  {:02}:{:02}",
        local.wDay, local.wYear, local.wHour, local.wMinute
    )
}

/// Human label for a kind of entry, from its extension. No shell lookup.
pub fn kind_label(is_dir: bool, is_link: bool, ext: &[u16]) -> String {
    if is_dir {
        return if is_link { "Folder link".into() } else { "Folder".into() };
    }
    if ext.is_empty() {
        return "File".into();
    }
    let e = String::from_utf16_lossy(ext).to_uppercase();
    format!("{e} file")
}

/// The attribute letters Explorer shows: Read-only, Hidden, System, Archive, Link, Offline (cloud only).
pub fn attributes_label(attrs: u32) -> String {
    use crate::listing::*;
    [
        (ATTR_READONLY, 'R'),
        (ATTR_HIDDEN, 'H'),
        (ATTR_SYSTEM, 'S'),
        (ATTR_ARCHIVE, 'A'),
        (ATTR_REPARSE_POINT, 'L'),
        (ATTR_OFFLINE | ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN, 'O'),
    ]
    .into_iter()
    .filter(|(bit, _)| attrs & bit != 0)
    .map(|(_, letter)| letter)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(150 * 1024 * 1024), "150 MB");
    }

    #[test]
    fn thousand_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn dates_do_not_panic() {
        assert_eq!(local_datetime(0), "");
        assert!(local_datetime(133_000_000_000_000_000).contains(':'));
    }
}
