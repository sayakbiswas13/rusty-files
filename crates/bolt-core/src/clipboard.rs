//! File lists on the Windows clipboard, in the formats Explorer uses
//! (`CF_HDROP` plus "Preferred DropEffect"), so copy and paste work between
//! this app and every other one.
//!
//! These calls are quick but can wait on another app holding the clipboard:
//! call them from a background thread.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::w;

const CF_HDROP: u32 = 15;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
/// Size of the `DROPFILES` header that precedes the name list.
const HEADER: usize = 20;

/// The `CF_HDROP` payload: a `DROPFILES` header, then each path
/// null-terminated, then one more null.
fn drop_files_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER];
    bytes[0..4].copy_from_slice(&(HEADER as u32).to_le_bytes()); // pFiles
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes()); // fWide
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain(Some(0)) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

struct Open;

impl Open {
    fn new() -> Result<Self, String> {
        // Another app may hold the clipboard for a moment: retry briefly.
        for _ in 0..10 {
            // SAFETY: no owner window is needed; closed again in Drop.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err("The clipboard is in use by another app".into())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: balanced with the successful OpenClipboard in `new`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Copies `bytes` into a movable global block and hands it to the clipboard.
///
/// SAFETY: the clipboard must be open on this thread.
unsafe fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
    // SAFETY: the block is allocated with room for `bytes`, locked while
    // written, and owned by the clipboard once SetClipboardData succeeds.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.message())?;
        let ptr = GlobalLock(block) as *mut u8;
        if ptr.is_null() {
            return Err("Out of memory".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(block);
        SetClipboardData(format, Some(HANDLE(block.0))).map_err(|e| e.message())?;
    }
    Ok(())
}

/// Puts files on the clipboard. `cut` marks them to be moved on paste.
pub fn set_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let _open = Open::new()?;
    let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
    // SAFETY: the clipboard is open on this thread for the whole block.
    unsafe {
        EmptyClipboard().map_err(|e| e.message())?;
        put(CF_HDROP, &drop_files_bytes(paths))?;
        put(
            RegisterClipboardFormatW(w!("Preferred DropEffect")),
            &effect.to_le_bytes(),
        )?;
    }
    Ok(())
}

/// The files on the clipboard, and whether they were cut (to be moved).
pub fn get_files() -> Option<(Vec<PathBuf>, bool)> {
    let _open = Open::new().ok()?;
    // SAFETY: the clipboard is open; handles it returns stay valid until it
    // is closed, and are only read here.
    unsafe {
        let drop = HDROP(GetClipboardData(CF_HDROP).ok()?.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let mut paths = Vec::with_capacity(count as usize);
        for i in 0..count {
            let len = DragQueryFileW(drop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            let got = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
            paths.push(PathBuf::from(OsString::from_wide(&buf[..got.min(len)])));
        }
        let mut cut = false;
        if let Ok(handle) = GetClipboardData(RegisterClipboardFormatW(w!("Preferred DropEffect"))) {
            let block = HGLOBAL(handle.0);
            if GlobalSize(block) >= 4 {
                let ptr = GlobalLock(block) as *const u32;
                if !ptr.is_null() {
                    cut = ptr.read_unaligned() & DROPEFFECT_MOVE != 0;
                    let _ = GlobalUnlock(block);
                }
            }
        }
        (!paths.is_empty()).then_some((paths, cut))
    }
}

/// Empties the clipboard (after a cut has been pasted).
pub fn clear() {
    if let Ok(_open) = Open::new() {
        // SAFETY: the clipboard is open on this thread.
        unsafe {
            let _ = EmptyClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The real clipboard belongs to the user, so tests only check the payload.
    #[test]
    fn drop_files_payload_layout() {
        let bytes = drop_files_bytes(&[PathBuf::from("C:\\a"), PathBuf::from("D:\\bc")]);
        assert_eq!(&bytes[0..4], &20u32.to_le_bytes());
        assert_eq!(&bytes[16..20], &1u32.to_le_bytes());
        let units: Vec<u16> = bytes[HEADER..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let text = String::from_utf16(&units).unwrap();
        assert_eq!(text, "C:\\a\0D:\\bc\0\0");
    }
}
