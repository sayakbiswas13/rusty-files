//! Shell actions. These block and use COM, so they run on their own thread
//! and never on the UI thread.

use crate::path::to_wide_extended;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

/// Opens a file with its default program. `on_error` runs on the worker thread.
pub fn open_with_default(path: PathBuf, on_error: impl FnOnce(String) + Send + 'static) {
    std::thread::Builder::new()
        .name("bolt-shell-open".into())
        .spawn(move || {
            if let Err(e) = open_blocking(&path) {
                on_error(e);
            }
        })
        .ok();
}

fn open_blocking(path: &Path) -> Result<(), String> {
    // ShellExecute does not accept the \\?\ form for every handler, so pass
    // the plain path unless it is too long for that.
    let wide: Vec<u16> = if path.as_os_str().len() < 248 {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    } else {
        to_wide_extended(path)
    };
    let dir: Option<Vec<u16>> = path.parent().map(|p| {
        use std::os::windows::ffi::OsStrExt;
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    });
    // SAFETY: COM is initialised and uninitialised on this thread only; all
    // strings are null-terminated and outlive the call.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI,
            lpFile: PCWSTR(wide.as_ptr()),
            lpDirectory: dir.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let res = ShellExecuteExW(&mut info);
        if init.is_ok() {
            CoUninitialize();
        }
        res.map_err(|e| e.message().trim().to_string())
    }
}

/// Opens the Windows Properties window for a file or folder.
pub fn show_properties(path: PathBuf, on_error: impl FnOnce(String) + Send + 'static) {
    run_verb(path, "properties", on_error)
}

/// Shows Windows' "Open with" chooser for a file.
pub fn open_with_chooser(path: PathBuf, on_error: impl FnOnce(String) + Send + 'static) {
    run_verb(path, "openas", on_error)
}

/// Shows Windows' "Map network drive" or "Disconnect network drive" window, owned by `owner`.
pub fn network_drive_dialog(owner: Option<isize>, disconnect: bool, on_error: impl FnOnce(String) + Send + 'static) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::NetworkManagement::WNet::{RESOURCETYPE_DISK, WNetConnectionDialog, WNetDisconnectDialog};
    std::thread::Builder::new()
        .name("bolt-net-drive".into())
        .spawn(move || {
            let hwnd = HWND(owner.unwrap_or(0) as *mut _);
            // SAFETY: both calls only show a system dialog; a null or stale owner is tolerated.
            let code = unsafe {
                if disconnect {
                    WNetDisconnectDialog(Some(hwnd), RESOURCETYPE_DISK.0)
                } else {
                    WNetConnectionDialog(hwnd, RESOURCETYPE_DISK.0)
                }
            };
            // 0 is done; all bits set means the user closed the window.
            if code.0 != 0 && code.0 != u32::MAX {
                on_error(format!("Windows error {}", code.0));
            }
        })
        .ok();
}

/// Runs one of an item's shell verbs ("print", "rotate90", "eject"...), as its menu entry would.
pub fn run_verb(path: PathBuf, verb: &'static str, on_error: impl FnOnce(String) + Send + 'static) {
    std::thread::Builder::new()
        .name("bolt-shell-verb".into())
        .spawn(move || {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let verb: Vec<u16> = verb.encode_utf16().chain(Some(0)).collect();
            // SAFETY: COM is initialised and uninitialised on this thread only;
            // the strings are null-terminated and outlive the call.
            let result = unsafe {
                let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let mut info = SHELLEXECUTEINFOW {
                    cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_INVOKEIDLIST,
                    lpVerb: PCWSTR(verb.as_ptr()),
                    lpFile: PCWSTR(wide.as_ptr()),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                let result = ShellExecuteExW(&mut info);
                if init.is_ok() {
                    CoUninitialize();
                }
                result
            };
            if let Err(e) = result {
                on_error(e.message().trim().to_string());
            }
        })
        .ok();
}
