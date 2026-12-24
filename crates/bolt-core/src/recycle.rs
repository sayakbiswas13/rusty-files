//! The Recycle Bin as the shell presents it: what is in it, and restoring,
//! permanently deleting or emptying it. Every function blocks and uses COM:
//! call them from a background thread, never the UI thread.
//!
//! Items are identified by their parsing path inside the bin. Each call
//! enumerates the bin afresh and acts only on the items whose id it was given.

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_SFUIObject, CMINVOKECOMMANDINFO, FOF_NO_UI, FOLDERID_RecycleBinFolder, FileOperation,
    IContextMenu, IEnumShellItems, IFileOperation, IShellItem, IShellItem2, KF_FLAG_DEFAULT, SHEmptyRecycleBinW,
    SHGetKnownFolderItem, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_PARENTRELATIVEEDITING,
};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu};
use windows::core::{GUID, Interface, PCSTR, PCWSTR, PWSTR};

const RECYCLE_PROPS: GUID = GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871);
/// The folder the item was deleted from.
const DELETED_FROM: PROPERTYKEY = PROPERTYKEY {
    fmtid: RECYCLE_PROPS,
    pid: 2,
};
const DATE_DELETED: PROPERTYKEY = PROPERTYKEY {
    fmtid: RECYCLE_PROPS,
    pid: 3,
};
const SIZE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 12,
};
/// `CMIC_MASK_FLAG_NO_UI`: the verb must not show dialogs.
const NO_UI: u32 = 0x400;
/// `SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND`: the app has already asked.
const EMPTY_QUIETLY: u32 = 0x1 | 0x2 | 0x4;
/// The bin reports `E_UNEXPECTED` when asked to empty and there is nothing in it.
const ALREADY_EMPTY: i32 = 0x8000_FFFFu32 as i32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinItem {
    /// Parsing path of the item inside the bin; what the other functions take.
    pub id: String,
    pub name: String,
    /// Folder it was deleted from.
    pub from: String,
    /// When it was deleted, as a FILETIME (UTC).
    pub deleted: i64,
    pub size: u64,
    pub is_dir: bool,
}

/// Runs `work` with COM initialised on this thread.
fn with_com<T>(work: impl FnOnce() -> windows::core::Result<T>) -> Result<T, String> {
    // SAFETY: initialisation is balanced below on the same thread, after `work` has dropped its COM objects.
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let result = work();
    if init.is_ok() {
        // SAFETY: pairs with the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    result.map_err(|e| e.message().trim().to_string())
}

/// Takes ownership of a shell-allocated string.
fn take(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the shell returned a valid NUL-terminated string allocated with CoTaskMemAlloc; it is freed once, here.
    unsafe {
        let owned = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const _));
        owned
    }
}

fn display(item: &IShellItem, form: SIGDN) -> String {
    // SAFETY: plain COM call on a live item.
    unsafe { item.GetDisplayName(form) }.map(take).unwrap_or_default()
}

/// Calls `each` with every item in the bin and its id.
fn for_each(mut each: impl FnMut(&IShellItem, String) -> windows::core::Result<()>) -> windows::core::Result<()> {
    // SAFETY: COM calls on objects owned by this function; `Next` fills one slot of a one-element array.
    unsafe {
        let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut one = [None];
            let mut got = 0u32;
            items.Next(&mut one, Some(&mut got))?;
            let Some(item) = one[0].take().filter(|_| got == 1) else {
                return Ok(());
            };
            let id = display(&item, SIGDN_DESKTOPABSOLUTEPARSING);
            each(&item, id)?;
        }
    }
}

/// Everything in the bin, newest deletion first.
pub fn list() -> Result<Vec<BinItem>, String> {
    with_com(|| {
        let mut found = Vec::new();
        for_each(|item, id| {
            let detail: IShellItem2 = item.cast()?;
            // SAFETY: property reads on a live item; a missing property is an error value, handled below.
            let (from, deleted, size) = unsafe {
                (
                    detail.GetString(&DELETED_FROM).map(take).unwrap_or_default(),
                    detail
                        .GetFileTime(&DATE_DELETED)
                        .map(|t| ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64)
                        .unwrap_or(0),
                    detail.GetUInt64(&SIZE).unwrap_or(0),
                )
            };
            found.push(BinItem {
                is_dir: std::path::Path::new(&id).is_dir(),
                name: display(item, SIGDN_PARENTRELATIVEEDITING),
                id,
                from,
                deleted,
                size,
            });
            Ok(())
        })?;
        found.sort_by_key(|item| std::cmp::Reverse(item.deleted));
        Ok(found)
    })
}

/// Puts the given items back where they were deleted from. Returns how many were found and restored.
/// Windows keeps both when a file of that name is there again; nothing is overwritten.
pub fn restore(ids: &[String]) -> Result<usize, String> {
    with_com(|| {
        let mut done = 0;
        for_each(|item, id| {
            if !ids.contains(&id) {
                return Ok(());
            }
            // SAFETY: the menu handle is created and destroyed here; the verb is a static NUL-terminated string.
            unsafe {
                let menu: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject)?;
                let popup = CreatePopupMenu()?;
                let filled = menu.QueryContextMenu(popup, 0, 1, 0x7FFF, 0);
                let invoked = filled.ok().and_then(|()| {
                    menu.InvokeCommand(&CMINVOKECOMMANDINFO {
                        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                        fMask: NO_UI,
                        lpVerb: PCSTR(c"undelete".as_ptr() as *const u8),
                        ..Default::default()
                    })
                });
                let _ = DestroyMenu(popup);
                invoked?;
            }
            done += 1;
            Ok(())
        })?;
        Ok(done)
    })
}

/// Destroys the given items for good. **The caller must have asked the user first.**
pub fn delete(ids: &[String]) -> Result<usize, String> {
    with_com(|| {
        // SAFETY: COM calls on objects owned by this closure.
        unsafe {
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            operation.SetOperationFlags(FOF_NO_UI)?;
            let mut queued = 0;
            for_each(|item, id| {
                if ids.contains(&id) {
                    operation.DeleteItem(item, None)?;
                    queued += 1;
                }
                Ok(())
            })?;
            if queued > 0 {
                operation.PerformOperations()?;
            }
            Ok(queued)
        }
    })
}

/// Destroys everything in the bin on every drive. **The caller must have asked the user first.**
pub fn empty() -> Result<(), String> {
    with_com(|| {
        // SAFETY: plain shell call; a null root path means all drives.
        match unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), EMPTY_QUIETLY) } {
            Err(e) if e.code().0 != ALREADY_EMPTY => Err(e),
            _ => Ok(()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{Op, OpUi, perform};

    /// Removes what an earlier failed run of the test below left behind: only items with the test's own name.
    #[test]
    #[ignore = "deletes this test's own leftovers from the real Recycle Bin"]
    fn clear_own_leftovers() {
        let own: Vec<String> = list()
            .unwrap()
            .into_iter()
            .filter(|i| i.name.starts_with("rusty-files-bin-test-") && i.name.ends_with(".txt") && i.size == 8)
            .map(|i| i.id)
            .collect();
        println!("leftovers: {}", own.len());
        delete(&own).unwrap();
    }

    /// Touches the real Recycle Bin, so it only runs when asked for (`cargo test -- --ignored`).
    /// It recycles one file it created in its own temp folder, and restores or deletes only that item.
    #[test]
    #[ignore = "puts one temp file of its own into the real Recycle Bin"]
    fn own_file_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let name = format!("rusty-files-bin-test-{}.txt", std::process::id());
        let file = tmp.path().join(&name);
        assert!(file.starts_with(tmp.path()));
        let mine = |items: Vec<BinItem>| -> Vec<BinItem> { items.into_iter().filter(|i| i.name == name).collect() };
        let recycle = || {
            std::fs::write(&file, b"bin test").unwrap();
            let outcome = perform(
                &Op::Delete {
                    paths: vec![file.clone()],
                    permanent: false,
                },
                OpUi::Silent,
            );
            assert!(outcome.error.is_none(), "{:?}", outcome.error);
            assert!(!file.exists());
        };

        recycle();
        let found = mine(list().unwrap());
        assert_eq!(found.len(), 1, "the recycled file is listed once");
        assert_eq!(found[0].size, 8);
        assert!(!found[0].is_dir);
        assert!(found[0].deleted > 0);
        assert!(
            std::path::Path::new(&found[0].from).ends_with(tmp.path().file_name().unwrap()),
            "deleted from {:?}",
            found[0].from
        );

        assert_eq!(restore(&[found[0].id.clone()]).unwrap(), 1);
        assert_eq!(std::fs::read(&file).unwrap(), b"bin test");
        assert!(mine(list().unwrap()).is_empty());

        recycle();
        let found = mine(list().unwrap());
        assert_eq!(found.len(), 1);
        assert_eq!(delete(&[found[0].id.clone()]).unwrap(), 1);
        assert!(mine(list().unwrap()).is_empty());
        assert!(!file.exists());
        // An id that is not in the bin does nothing.
        assert_eq!(delete(&[found[0].id.clone()]).unwrap(), 0);
    }
}
