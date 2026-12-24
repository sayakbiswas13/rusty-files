//! Windows shortcuts (`.lnk`), as made by Explorer's "Paste shortcut".

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// A name for the shortcut to `target` that nothing in `dir` has yet: "name - Shortcut.lnk", then "(2)", "(3)"...
pub fn unused_name(target: &Path, dir: &Path) -> PathBuf {
    let base = match target.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        // A drive root has no name of its own.
        None => target.display().to_string().replace([':', '\\'], ""),
    };
    let mut candidate = dir.join(format!("{base} - Shortcut.lnk"));
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{base} - Shortcut ({n}).lnk"));
        n += 1;
    }
    candidate
}

/// Makes a shortcut to `target` inside `dir` and returns where it is. Never replaces an existing file.
pub fn create(target: &Path, dir: &Path) -> Result<PathBuf, String> {
    let link_path = unused_name(target, dir);
    let (target_w, link_w) = (wide(target), wide(&link_path));
    let start_in = target.parent().map(wide);
    // SAFETY: COM is initialised here and balanced below on the same thread; the strings are
    // NUL-terminated and outlive the calls; every COM object is released before CoUninitialize.
    let result = unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let run = || -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(PCWSTR(target_w.as_ptr()))?;
            if let Some(start_in) = &start_in {
                link.SetWorkingDirectory(PCWSTR(start_in.as_ptr()))?;
            }
            let file: IPersistFile = link.cast()?;
            file.Save(PCWSTR(link_w.as_ptr()), true)
        };
        let result = run();
        if init.is_ok() {
            CoUninitialize();
        }
        result
    };
    result.map(|()| link_path).map_err(|e| e.message().trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_is_made_beside_and_never_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("report.txt");
        std::fs::write(&target, b"x").unwrap();
        let first = create(&target, tmp.path()).unwrap();
        assert!(first.starts_with(tmp.path()));
        assert_eq!(first.file_name().unwrap(), "report.txt - Shortcut.lnk");
        assert!(first.is_file());
        let second = create(&target, tmp.path()).unwrap();
        assert_eq!(second.file_name().unwrap(), "report.txt - Shortcut (2).lnk");
        assert!(first.is_file() && second.is_file());
        assert_eq!(std::fs::read(&target).unwrap(), b"x");
    }
}
