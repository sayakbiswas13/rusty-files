//! Call [`Watcher::new`] from a background thread: it waits briefly for the
//! watch to be armed.
//!
//! Watches one folder (not its subfolders) and reports that something changed.
//!
//! The callback runs on the watcher's own thread and carries no detail: the
//! caller re-reads the folder, which is cheap and always correct, including
//! after the kernel's change buffer overflows.

use crate::path::to_wide_extended;
use std::path::Path;
use std::sync::Arc;
use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_ATTRIBUTES,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::PCWSTR;

struct Stop(HANDLE);
// SAFETY: an event handle may be signalled from any thread.
unsafe impl Send for Stop {}
unsafe impl Sync for Stop {}
impl Drop for Stop {
    fn drop(&mut self) {
        // SAFETY: the handle was created by CreateEventW and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Stops watching when dropped.
pub struct Watcher {
    stop: Arc<Stop>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: the event handle is alive while `self.stop` is.
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
    }
}

struct SendHandle(HANDLE);
// SAFETY: the directory handle is used by the watcher thread only.
unsafe impl Send for SendHandle {}

impl Watcher {
    pub fn new(dir: &Path, on_change: impl Fn() + Send + 'static) -> Result<Self, String> {
        let wide = to_wide_extended(dir);
        // SAFETY: `wide` is null-terminated and outlives the call.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|e| e.message())?;
        // SAFETY: plain unnamed manual-reset events.
        let (stop, io_event) = unsafe {
            let stop = CreateEventW(None, true, false, PCWSTR::null());
            let io = CreateEventW(None, true, false, PCWSTR::null());
            match (stop, io) {
                (Ok(s), Ok(i)) => (s, i),
                (s, i) => {
                    for h in [s, i].into_iter().flatten() {
                        let _ = CloseHandle(h);
                    }
                    let _ = CloseHandle(handle);
                    return Err("could not create watcher events".into());
                }
            }
        };
        let stop = Arc::new(Stop(stop));
        let thread_stop = stop.clone();
        let (dir_handle, io_handle) = (SendHandle(handle), SendHandle(io_event));
        // The kernel only starts recording changes with the first read
        // request, so wait until the thread has issued it before returning.
        let (armed_tx, armed_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let spawned = std::thread::Builder::new().name("bolt-watch".into()).spawn(move || {
            let (dir_handle, io_handle) = (dir_handle, io_handle);
            run(dir_handle.0, io_handle.0, thread_stop.0, &on_change, armed_tx);
            // SAFETY: both handles belong to this thread and are closed once.
            unsafe {
                let _ = CloseHandle(dir_handle.0);
                let _ = CloseHandle(io_handle.0);
            }
        });
        match spawned {
            Ok(_) => {
                // Err means the thread ended before arming (folder not watchable).
                match armed_rx.recv() {
                    Ok(()) => Ok(Self { stop }),
                    Err(_) => Err("this folder cannot be watched".into()),
                }
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

fn run(dir: HANDLE, io_event: HANDLE, stop: HANDLE, on_change: &dyn Fn(), armed: std::sync::mpsc::SyncSender<()>) {
    let mut armed = Some(armed);
    // u32 storage keeps the buffer DWORD-aligned as the API requires.
    let mut buf = vec![0u32; 16 * 1024];
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;
    loop {
        let mut overlapped = OVERLAPPED {
            hEvent: io_event,
            ..Default::default()
        };
        // SAFETY: `buf` and `overlapped` stay alive until the request has
        // completed or been cancelled and reaped below.
        let started = unsafe {
            ReadDirectoryChangesW(
                dir,
                buf.as_mut_ptr().cast(),
                (buf.len() * 4) as u32,
                false,
                filter,
                None,
                Some(&mut overlapped),
                None,
            )
        };
        if let Err(e) = started
            && e.code() != ERROR_IO_PENDING.to_hresult()
        {
            return; // Folder gone or not watchable: live updates simply stop.
        }
        if let Some(armed) = armed.take() {
            let _ = armed.send(());
        }
        // SAFETY: both handles are valid for the duration of the wait.
        let woke = unsafe { WaitForMultipleObjects(&[stop, io_event], false, INFINITE) };
        if woke == WAIT_OBJECT_0 {
            // Stop requested: cancel the pending read and wait for it to finish
            // so the kernel no longer references `buf` or `overlapped`.
            // SAFETY: as above.
            unsafe {
                let _ = CancelIoEx(dir, Some(&overlapped));
                let mut n = 0u32;
                let _ = GetOverlappedResult(dir, &overlapped, &mut n, true);
            }
            return;
        }
        let mut bytes = 0u32;
        // SAFETY: the request has completed; this only fetches its result.
        let ok = unsafe { GetOverlappedResult(dir, &overlapped, &mut bytes, false) };
        if ok.is_err() {
            return;
        }
        // `bytes == 0` means the buffer overflowed; either way, something changed.
        on_change();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn reports_changes_and_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::new(tmp.path(), move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::fs::write(tmp.path().join("new.txt"), b"x").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).expect("change reported");
        drop(watcher);
        // After the watcher is gone the callback (and its sender) is dropped.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ if std::time::Instant::now() > deadline => panic!("watcher thread did not stop"),
                _ => {}
            }
        }
    }

    #[test]
    fn missing_folder_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(Watcher::new(&tmp.path().join("nope"), || {}).is_err());
    }
}
