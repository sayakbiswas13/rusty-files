//! File operations through the shell's `IFileOperation`, the same engine
//! Explorer uses: Recycle Bin, long paths, locked-file prompts, conflict
//! choices and elevation prompts all behave as users expect.
//!
//! [`perform`] blocks and uses COM, so call it from a dedicated thread,
//! never from the UI thread.

use std::cell::RefCell;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NO_UI, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION,
    FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE, FOFX_NOMINIMIZEBOX, FOFX_RECYCLEONDELETE, FOFX_SHOWELEVATIONPROMPT,
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, PCWSTR, Ref, implement};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Copy {
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    },
    Move {
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    },
    Rename {
        path: PathBuf,
        new_name: String,
    },
    /// Goes to the Recycle Bin unless `permanent` is set. The caller must have
    /// confirmed a permanent delete with the user before asking for it.
    Delete {
        paths: Vec<PathBuf>,
        permanent: bool,
    },
    NewFolder {
        parent: PathBuf,
        name: String,
    },
    /// An empty file.
    NewFile {
        parent: PathBuf,
        name: String,
    },
    /// Puts items back: each `(where it is now, where it was)`. Used by undo.
    Restore {
        items: Vec<(PathBuf, PathBuf)>,
    },
}

/// How the shell may interact with the user while the operation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpUi {
    /// Standard Windows progress, conflict, error and elevation dialogs,
    /// owned by the given window. Nothing is ever overwritten without asking.
    System { owner: isize },
    /// No dialogs. Never overwrites: a name collision gets a new name
    /// ("file - Copy.txt"), and errors end the operation. For automation.
    Silent,
}

/// One thing that actually happened, as reported by the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Copied {
        from: PathBuf,
        to: PathBuf,
    },
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
    Renamed {
        from: PathBuf,
        to: PathBuf,
    },
    /// `recycled` is the shell name of the item inside the Recycle Bin, when it went there.
    Deleted {
        path: PathBuf,
        recycled: Option<String>,
    },
    Created {
        path: PathBuf,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changes: Vec<Change>,
    /// The user cancelled, or skipped at least one item.
    pub aborted: bool,
    pub error: Option<String>,
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

fn item_for(path: &Path) -> windows::core::Result<IShellItem> {
    let w = wide(path.as_os_str());
    // SAFETY: `w` is null-terminated and outlives the call.
    unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }
}

fn name_of(item: Ref<IShellItem>, form: windows::Win32::UI::Shell::SIGDN) -> Option<OsString> {
    let item = item.as_ref()?;
    // SAFETY: the returned string is valid until freed and is freed exactly once.
    unsafe {
        let p = item.GetDisplayName(form).ok()?;
        let s = OsString::from_wide(p.as_wide());
        CoTaskMemFree(Some(p.0 as *const _));
        Some(s)
    }
}

fn fs_path(item: Ref<IShellItem>) -> Option<PathBuf> {
    name_of(item, SIGDN_FILESYSPATH).map(PathBuf::from)
}

fn joined(folder: Ref<IShellItem>, name: &PCWSTR) -> Option<PathBuf> {
    let folder = fs_path(folder)?;
    if name.is_null() {
        return None;
    }
    // SAFETY: the shell passes a valid null-terminated name for the duration of the callback.
    Some(folder.join(OsString::from_wide(unsafe { name.as_wide() })))
}

/// Receives per-item results from the shell while the operation runs.
#[implement(IFileOperationProgressSink)]
struct Sink {
    changes: Rc<RefCell<Vec<Change>>>,
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok()
            && let (Some(from), Some(to)) = (fs_path(item), fs_path(new))
        {
            self.changes.borrow_mut().push(Change::Renamed { from, to });
        }
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        dest: Ref<IShellItem>,
        name: &PCWSTR,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok()
            && let Some(from) = fs_path(item)
            && let Some(to) = fs_path(new).or_else(|| joined(dest, name))
        {
            self.changes.borrow_mut().push(Change::Moved { from, to });
        }
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        dest: Ref<IShellItem>,
        name: &PCWSTR,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok()
            && let Some(from) = fs_path(item)
            && let Some(to) = fs_path(new).or_else(|| joined(dest, name))
        {
            self.changes.borrow_mut().push(Change::Copied { from, to });
        }
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok()
            && let Some(path) = fs_path(item)
        {
            let recycled = name_of(new, SIGDN_DESKTOPABSOLUTEPARSING).map(|s| s.to_string_lossy().into_owned());
            self.changes.borrow_mut().push(Change::Deleted { path, recycled });
        }
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        dest: Ref<IShellItem>,
        name: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok()
            && let Some(path) = fs_path(new).or_else(|| joined(dest, name))
        {
            self.changes.borrow_mut().push(Change::Created { path });
        }
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

fn flags_for(op: &Op, ui: OpUi) -> FILEOPERATION_FLAGS {
    let mut flags = FOF_NOCONFIRMMKDIR | FOFX_NOMINIMIZEBOX;
    match op {
        Op::Delete { permanent: true, .. } => {
            // The caller already confirmed; do not ask a second time.
            flags |= FOF_NOCONFIRMATION;
        }
        Op::Delete { permanent: false, .. } => {
            // Recycle; if an item cannot be recycled, Windows asks before destroying it.
            flags |= FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING;
        }
        Op::Copy { sources, dest_dir } | Op::Move { sources, dest_dir } => {
            flags |= FOF_ALLOWUNDO;
            // Pasting into the folder the items came from makes copies with new names.
            if matches!(op, Op::Copy { .. }) && sources.iter().all(|s| s.parent() == Some(dest_dir.as_path())) {
                flags |= FOF_RENAMEONCOLLISION;
            }
        }
        Op::Rename { .. } | Op::NewFolder { .. } | Op::NewFile { .. } | Op::Restore { .. } => flags |= FOF_ALLOWUNDO,
    }
    match ui {
        OpUi::System { .. } => flags | FOFX_SHOWELEVATIONPROMPT,
        // FOF_NO_UI includes "yes to all", which would overwrite: pair it with
        // rename-on-collision so nothing is ever replaced.
        OpUi::Silent => flags | FOF_NO_UI | FOF_RENAMEONCOLLISION | FOFX_EARLYFAILURE,
    }
}

fn queue(fo: &IFileOperation, op: &Op) -> windows::core::Result<()> {
    // SAFETY: all interface pointers are valid COM objects created on this
    // thread, and every string is null-terminated and outlives its call.
    unsafe {
        match op {
            Op::Copy { sources, dest_dir } => {
                let dest = item_for(dest_dir)?;
                for s in sources {
                    fo.CopyItem(&item_for(s)?, &dest, PCWSTR::null(), None)?;
                }
            }
            Op::Move { sources, dest_dir } => {
                let dest = item_for(dest_dir)?;
                for s in sources {
                    fo.MoveItem(&item_for(s)?, &dest, PCWSTR::null(), None)?;
                }
            }
            Op::Rename { path, new_name } => {
                let name = wide(std::ffi::OsStr::new(new_name));
                fo.RenameItem(&item_for(path)?, PCWSTR(name.as_ptr()), None)?;
            }
            Op::Delete { paths, .. } => {
                for p in paths {
                    fo.DeleteItem(&item_for(p)?, None)?;
                }
            }
            Op::Restore { items } => {
                for (now, was) in items {
                    let (Some(dir), Some(name)) = (was.parent(), was.file_name()) else {
                        continue;
                    };
                    let name = wide(name);
                    fo.MoveItem(&item_for(now)?, &item_for(dir)?, PCWSTR(name.as_ptr()), None)?;
                }
            }
            Op::NewFolder { parent, name } => {
                let name = wide(std::ffi::OsStr::new(name));
                const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
                fo.NewItem(
                    &item_for(parent)?,
                    FILE_ATTRIBUTE_DIRECTORY,
                    PCWSTR(name.as_ptr()),
                    PCWSTR::null(),
                    None,
                )?;
            }
            Op::NewFile { parent, name } => {
                let name = wide(std::ffi::OsStr::new(name));
                const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
                fo.NewItem(
                    &item_for(parent)?,
                    FILE_ATTRIBUTE_NORMAL,
                    PCWSTR(name.as_ptr()),
                    PCWSTR::null(),
                    None,
                )?;
            }
        }
    }
    Ok(())
}

/// Checks a proposed file or folder name. Returns a message when it is not usable.
pub fn validate_name(name: &str) -> Result<(), &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Type a name");
    }
    if name
        .chars()
        .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control())
    {
        return Err("A name can\u{2019}t contain \\ / : * ? \" < > |");
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err("A name can\u{2019}t end with a space or a dot");
    }
    let stem = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err("Windows reserves this name");
    }
    Ok(())
}

/// Runs one operation to completion. Blocks; call from a non-UI thread.
pub fn perform(op: &Op, ui: OpUi) -> Outcome {
    let changes = Rc::new(RefCell::new(Vec::new()));
    // SAFETY: COM is initialised here and balanced below on the same thread;
    // every COM object is created and released between the two calls.
    let result: windows::core::Result<bool> = unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let run = || -> windows::core::Result<bool> {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOperationFlags(flags_for(op, ui))?;
            if let OpUi::System { owner } = ui {
                fo.SetOwnerWindow(HWND(owner as *mut _))?;
            }
            let sink: IFileOperationProgressSink = Sink {
                changes: changes.clone(),
            }
            .into();
            let cookie = fo.Advise(&sink)?;
            let outcome = queue(&fo, op).and_then(|()| fo.PerformOperations());
            let aborted = fo.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false);
            let _ = fo.Unadvise(cookie);
            outcome.map(|()| aborted)
        };
        let result = run();
        if init.is_ok() {
            CoUninitialize();
        }
        result
    };
    let changes = std::mem::take(&mut *changes.borrow_mut());
    match result {
        Ok(aborted) => Outcome {
            changes,
            aborted,
            error: None,
        },
        Err(e) => {
            // 0x80270000 (COPYENGINE_E_USER_CANCELLED) and ERROR_CANCELLED are not errors to report.
            let code = e.code().0 as u32;
            let cancelled = code == 0x8027_0000 || code == 0x8007_04C7;
            Outcome {
                changes,
                aborted: true,
                error: (!cancelled).then(|| e.message().trim().to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Tests only ever touch paths under a temp folder they created.
    fn sandbox() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn copy_then_copy_again_never_overwrites() {
        let tmp = sandbox();
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("a.txt"), b"new").unwrap();
        fs::write(dst.join("a.txt"), b"old").unwrap();
        let out = perform(
            &Op::Copy {
                sources: vec![src.join("a.txt")],
                dest_dir: dst.clone(),
            },
            OpUi::Silent,
        );
        assert_eq!(out.error, None);
        assert_eq!(
            fs::read(dst.join("a.txt")).unwrap(),
            b"old",
            "existing file must be untouched"
        );
        assert_eq!(out.changes.len(), 1);
        let Change::Copied { to, .. } = &out.changes[0] else {
            panic!("expected a copy")
        };
        assert_ne!(to, &dst.join("a.txt"));
        assert_eq!(fs::read(to).unwrap(), b"new");
    }

    #[test]
    fn move_rename_and_new_folder() {
        let tmp = sandbox();
        let root = tmp.path();
        fs::write(root.join("one.txt"), b"1").unwrap();
        let out = perform(
            &Op::NewFolder {
                parent: root.into(),
                name: "box".into(),
            },
            OpUi::Silent,
        );
        assert_eq!(out.changes, [Change::Created { path: root.join("box") }]);
        let out = perform(
            &Op::NewFile {
                parent: root.into(),
                name: "note.txt".into(),
            },
            OpUi::Silent,
        );
        assert_eq!(
            out.changes,
            [Change::Created {
                path: root.join("note.txt")
            }]
        );
        assert!(root.join("note.txt").is_file());
        let out = perform(
            &Op::Move {
                sources: vec![root.join("one.txt")],
                dest_dir: root.join("box"),
            },
            OpUi::Silent,
        );
        assert_eq!(
            out.changes,
            [Change::Moved {
                from: root.join("one.txt"),
                to: root.join("box").join("one.txt")
            }]
        );
        let out = perform(
            &Op::Rename {
                path: root.join("box").join("one.txt"),
                new_name: "two.txt".into(),
            },
            OpUi::Silent,
        );
        assert_eq!(
            out.changes,
            [Change::Renamed {
                from: root.join("box").join("one.txt"),
                to: root.join("box").join("two.txt")
            }]
        );
        assert!(root.join("box").join("two.txt").exists());
    }

    #[test]
    fn restore_puts_a_moved_and_renamed_item_back() {
        let tmp = sandbox();
        let root = tmp.path();
        fs::create_dir(root.join("there")).unwrap();
        fs::write(root.join("there").join("new.txt"), b"1").unwrap();
        let out = perform(
            &Op::Restore {
                items: vec![(root.join("there").join("new.txt"), root.join("old.txt"))],
            },
            OpUi::Silent,
        );
        assert_eq!(out.error, None);
        assert!(root.join("old.txt").exists());
        assert!(!root.join("there").join("new.txt").exists());
    }

    #[test]
    fn permanent_delete_removes_only_the_target() {
        let tmp = sandbox();
        fs::write(tmp.path().join("gone.txt"), b"x").unwrap();
        fs::write(tmp.path().join("stay.txt"), b"y").unwrap();
        let out = perform(
            &Op::Delete {
                paths: vec![tmp.path().join("gone.txt")],
                permanent: true,
            },
            OpUi::Silent,
        );
        assert_eq!(out.error, None);
        assert!(!tmp.path().join("gone.txt").exists());
        assert!(tmp.path().join("stay.txt").exists());
        assert!(matches!(&out.changes[0], Change::Deleted { recycled: None, .. }));
    }

    #[test]
    fn missing_source_reports_an_error() {
        let tmp = sandbox();
        let out = perform(
            &Op::Copy {
                sources: vec![tmp.path().join("nope.txt")],
                dest_dir: tmp.path().into(),
            },
            OpUi::Silent,
        );
        assert!(out.error.is_some());
        assert!(out.changes.is_empty());
    }

    #[test]
    fn names_are_validated() {
        assert!(validate_name("report.txt").is_ok());
        assert!(validate_name("  ").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("trailing.").is_err());
        assert!(validate_name("con").is_err());
        assert!(validate_name("COM1.txt").is_err());
        assert!(validate_name("console").is_ok());
    }
}
