//! Streaming, cancellable directory enumeration.
//!
//! Uses `GetFileInformationByHandleEx(FileFullDirectoryInfo)`, which returns
//! many entries per call with their metadata, so no per-file stat is needed.
//! Listing never opens file contents, so cloud placeholders are not recalled.

use crate::listing::{ATTR_HIDDEN, ATTR_REPARSE_POINT, ATTR_SYSTEM, Listing};
use crate::path::to_wide_extended;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FULL_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileFullDirectoryInfo, GetFileInformationByHandleEx, OPEN_EXISTING,
};
use windows::core::PCWSTR;

#[derive(Clone, Default, Debug)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ListOptions {
    pub show_hidden: bool,
    /// Protected operating system files (hidden + system).
    pub show_system: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListError {
    Cancelled,
    NotFound,
    AccessDenied,
    NotADirectory,
    /// Drive has no media, or the network location is unreachable.
    Unavailable,
    Other {
        code: u32,
        message: String,
    },
}

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ListError::Cancelled => write!(f, "Cancelled"),
            ListError::NotFound => write!(f, "This folder no longer exists"),
            ListError::AccessDenied => write!(f, "You don't have permission to open this folder"),
            ListError::NotADirectory => write!(f, "This is not a folder"),
            ListError::Unavailable => write!(f, "This location is not available"),
            ListError::Other { code, message } => write!(f, "{message} (error {code})"),
        }
    }
}

impl std::error::Error for ListError {}

pub(crate) fn win32_code(e: &windows::core::Error) -> u32 {
    (e.code().0 as u32) & 0xFFFF
}

impl From<windows::core::Error> for ListError {
    fn from(e: windows::core::Error) -> Self {
        match win32_code(&e) {
            2 | 3 => ListError::NotFound,
            5 => ListError::AccessDenied,
            267 => ListError::NotADirectory,
            21 | 53 | 64 | 67 | 1231 | 1232 => ListError::Unavailable,
            code => ListError::Other {
                code,
                message: e.message().trim().to_string(),
            },
        }
    }
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateFileW and is closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

const FIRST_BUFFER: usize = 32 * 1024;
const BUFFER: usize = 1024 * 1024;

/// Appends the entries of `dir` to `listing`, calling `on_chunk` after each
/// buffer of results so the caller can show the first rows early.
///
/// The first chunk is deliberately small. Checks `cancel` between chunks.
pub fn list_dir(
    dir: &Path,
    options: ListOptions,
    cancel: &CancelToken,
    listing: &mut Listing,
    mut on_chunk: impl FnMut(&Listing),
) -> Result<(), ListError> {
    let wide = to_wide_extended(dir);
    // SAFETY: `wide` is a valid null-terminated string that outlives the call.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }?;
    let handle = OwnedHandle(handle);

    // u64 storage keeps the buffer aligned for FILE_FULL_DIR_INFO.
    let mut buf: Vec<u64> = vec![0; BUFFER / 8];
    let mut first = true;
    loop {
        if cancel.is_cancelled() {
            return Err(ListError::Cancelled);
        }
        let size = if first { FIRST_BUFFER } else { BUFFER };
        // SAFETY: `buf` is writable for `size` bytes and suitably aligned.
        let res = unsafe {
            GetFileInformationByHandleEx(handle.0, FileFullDirectoryInfo, buf.as_mut_ptr().cast(), size as u32)
        };
        if let Err(e) = res {
            return match win32_code(&e) {
                // ERROR_NO_MORE_FILES, or ERROR_FILE_NOT_FOUND for an empty root.
                18 => Ok(()),
                2 if first => Ok(()),
                // The path opened, but it is a file.
                87 if first => Err(ListError::NotADirectory),
                _ => Err(e.into()),
            };
        }
        first = false;

        let base = buf.as_ptr().cast::<u8>();
        let mut offset = 0usize;
        loop {
            // SAFETY: the kernel filled the buffer with a chain of
            // FILE_FULL_DIR_INFO records; `offset` always stays inside `size`
            // because each NextEntryOffset comes from that chain.
            let (info, name) = unsafe {
                let info = &*base.add(offset).cast::<FILE_FULL_DIR_INFO>();
                let name = std::slice::from_raw_parts(info.FileName.as_ptr(), info.FileNameLength as usize / 2);
                (info, name)
            };
            let dot = b'.' as u16;
            let is_dots = name == [dot] || name == [dot, dot];
            let attrs = info.FileAttributes;
            let hidden = attrs & ATTR_HIDDEN != 0;
            let system = hidden && attrs & ATTR_SYSTEM != 0;
            let visible = !is_dots && (!hidden || options.show_hidden) && (!system || options.show_system);
            if visible {
                let tag = if attrs & ATTR_REPARSE_POINT != 0 {
                    info.EaSize
                } else {
                    0
                };
                listing.push(name, info.EndOfFile.max(0) as u64, info.LastWriteTime, attrs, tag);
                listing.stamp_created(info.CreationTime);
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            offset += info.NextEntryOffset as usize;
        }
        on_chunk(listing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_a_temp_folder() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.txt"), b"hello").unwrap();
        fs::create_dir(tmp.path().join("sub")).unwrap();
        let mut l = Listing::new();
        let mut chunks = 0;
        list_dir(tmp.path(), ListOptions::default(), &CancelToken::new(), &mut l, |_| {
            chunks += 1
        })
        .unwrap();
        assert_eq!(l.len(), 2);
        assert!(chunks >= 1);
        let a = l.find_name(&"a.txt".encode_utf16().collect::<Vec<_>>()).unwrap();
        assert_eq!(l.entry(a).size, 5);
        assert!(!l.entry(a).is_dir());
        let s = l.find_name(&"sub".encode_utf16().collect::<Vec<_>>()).unwrap();
        assert!(l.entry(s).is_dir());
    }

    #[test]
    fn empty_folder_and_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let mut l = Listing::new();
        list_dir(tmp.path(), ListOptions::default(), &CancelToken::new(), &mut l, |_| {}).unwrap();
        assert!(l.is_empty());
        let missing = tmp.path().join("nope");
        let err = list_dir(&missing, ListOptions::default(), &CancelToken::new(), &mut l, |_| {}).unwrap_err();
        assert_eq!(err, ListError::NotFound);
        let file = tmp.path().join("f");
        fs::write(&file, b"").unwrap();
        let err = list_dir(&file, ListOptions::default(), &CancelToken::new(), &mut l, |_| {}).unwrap_err();
        assert_eq!(err, ListError::NotADirectory);
    }

    #[test]
    fn cancel_stops_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let c = CancelToken::new();
        c.cancel();
        let mut l = Listing::new();
        let err = list_dir(tmp.path(), ListOptions::default(), &c, &mut l, |_| {}).unwrap_err();
        assert_eq!(err, ListError::Cancelled);
    }

    #[test]
    fn long_paths_work() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = tmp.path().to_path_buf();
        for _ in 0..8 {
            p.push("d".repeat(40));
        }
        fs::create_dir_all(format!(r"\\?\{}", p.display())).unwrap();
        fs::write(format!(r"\\?\{}\x.txt", p.display()), b"1").unwrap();
        assert!(p.as_os_str().len() > 260);
        let mut l = Listing::new();
        list_dir(&p, ListOptions::default(), &CancelToken::new(), &mut l, |_| {}).unwrap();
        assert_eq!(l.len(), 1);
    }
}
