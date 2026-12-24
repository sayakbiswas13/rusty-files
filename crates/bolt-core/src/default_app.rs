//! Makes this app the one Windows opens folders with (and what Win+E starts),
//! for the current user only, and puts things back.
//!
//! Everything is written under HKCU; nothing needs elevation and `explorer.exe`
//! itself is never touched. [`REAL`] names the real keys; tests pass scratch ones.
//!
//! Win+E: recent Windows builds ignore the per-user launcher override, so Explorer
//! is also told not to claim the Win+E hotkey (`DisabledHotkeys`, read when
//! Explorer starts) and the resident app registers it instead. Because the key
//! would otherwise do nothing, the app is also set to start hidden at sign-in.

use std::io;
use std::path::Path;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR};

/// The registry keys involved, all relative to HKCU.
pub struct Keys<'a> {
    pub classes: &'a str,
    /// Explorer's own settings, where `DisabledHotkeys` lives.
    pub explorer: &'a str,
    /// Programs started at sign-in.
    pub run: &'a str,
}

pub const REAL: Keys<'static> = Keys {
    classes: r"Software\Classes",
    explorer: r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
    run: r"Software\Microsoft\Windows\CurrentVersion\Run",
};
const HOTKEYS: &str = "DisabledHotkeys";
const HOTKEYS_PREVIOUS: &str = "RustyFilesPreviousDisabledHotkeys";
const RUN_NAME: &str = "RustyFiles";
const RUN_ADDED: &str = "RustyFilesAddedAutostart";
const VERB: &str = "rustyfiles";
const PREVIOUS: &str = "RustyFilesPrevious";
/// The shell's "open a new window" launcher, which Win+E uses.
const LAUNCHER: &str = r"CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";

fn check(result: WIN32_ERROR) -> io::Result<()> {
    if result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result.0 as i32))
    }
}

/// `name` of `None` is the key's default value.
fn name_ptr(name: &Option<HSTRING>) -> PCWSTR {
    name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()))
}

fn set(key: &str, name: Option<&str>, value: &str) -> io::Result<()> {
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let name = name.map(HSTRING::from);
    // SAFETY: all strings are null-terminated and outlive the call; the size is the buffer's size in bytes.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name_ptr(&name),
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            (wide.len() * 2) as u32,
        )
    })
}

fn get(key: &str, name: Option<&str>) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    let name = name.map(HSTRING::from);
    // SAFETY: `buf` is writable for `bytes` bytes and the strings are null-terminated.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name_ptr(&name),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    (result == ERROR_SUCCESS).then(|| {
        let len = (bytes as usize / 2).min(buf.len());
        String::from_utf16_lossy(&buf[..len]).trim_end_matches('\0').to_string()
    })
}

fn delete_value(key: &str, name: Option<&str>) -> io::Result<()> {
    let name = name.map(HSTRING::from);
    // SAFETY: the strings are null-terminated and outlive the call.
    check(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), name_ptr(&name)) })
}

fn delete_tree(key: &str) -> io::Result<()> {
    // SAFETY: the string is null-terminated and outlives the call.
    check(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) })
}

/// True if folders currently open with this app.
pub fn is_default(keys: &Keys) -> bool {
    get(&format!(r"{}\Directory\shell", keys.classes), None).as_deref() == Some(VERB)
}

/// Folders, drives and Win+E open `exe`. The previous choice is remembered for [`clear_default`].
pub fn set_default(keys: &Keys, exe: &Path) -> io::Result<()> {
    let classes = keys.classes;
    let exe = exe.to_string_lossy();
    // Explorer gives up Win+E (from its next start) so the resident app can take it.
    let disabled = get(keys.explorer, Some(HOTKEYS)).unwrap_or_default();
    if !disabled.to_ascii_uppercase().contains('E') {
        set(keys.explorer, Some(HOTKEYS_PREVIOUS), &disabled)?;
        set(keys.explorer, Some(HOTKEYS), &format!("{disabled}E"))?;
    }
    // Win+E only works while the app is resident, so start it hidden at sign-in.
    if get(keys.run, Some(RUN_NAME)).is_none() {
        set(keys.run, Some(RUN_NAME), &format!("\"{exe}\" --tray"))?;
        set(&format!(r"{classes}\Directory\shell"), Some(RUN_ADDED), "1")?;
    }
    for class in ["Directory", "Drive"] {
        let shell = format!(r"{classes}\{class}\shell");
        match get(&shell, None) {
            Some(current) if current == VERB => {}
            Some(current) => set(&shell, Some(PREVIOUS), &current)?,
            None => delete_value(&shell, Some(PREVIOUS))?,
        }
        set(&format!(r"{shell}\{VERB}"), None, "Open in Rusty Files")?;
        set(&format!(r"{shell}\{VERB}\command"), None, &format!("\"{exe}\" \"%1\""))?;
        set(&shell, None, VERB)?;
    }
    let launcher = format!(r"{classes}\{LAUNCHER}\shell\opennewwindow\command");
    set(&launcher, None, &format!("\"{exe}\""))?;
    set(&launcher, Some("DelegateExecute"), "")
}

/// Hands folders and Win+E back to Windows (or whatever was the default before).
pub fn clear_default(keys: &Keys) -> io::Result<()> {
    let classes = keys.classes;
    if let Some(previous) = get(keys.explorer, Some(HOTKEYS_PREVIOUS)) {
        if previous.is_empty() {
            delete_value(keys.explorer, Some(HOTKEYS))?;
        } else {
            set(keys.explorer, Some(HOTKEYS), &previous)?;
        }
        delete_value(keys.explorer, Some(HOTKEYS_PREVIOUS))?;
    }
    let dir_shell = format!(r"{classes}\Directory\shell");
    if get(&dir_shell, Some(RUN_ADDED)).is_some() {
        delete_value(keys.run, Some(RUN_NAME))?;
        delete_value(&dir_shell, Some(RUN_ADDED))?;
    }
    for class in ["Directory", "Drive"] {
        let shell = format!(r"{classes}\{class}\shell");
        if get(&shell, None).as_deref() == Some(VERB) {
            match get(&shell, Some(PREVIOUS)) {
                Some(previous) => set(&shell, None, &previous)?,
                None => delete_value(&shell, None)?,
            }
        }
        delete_value(&shell, Some(PREVIOUS))?;
        delete_tree(&format!(r"{shell}\{VERB}"))?;
    }
    delete_tree(&format!(r"{classes}\{LAUNCHER}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs against a scratch key under HKCU, removed afterwards; the real classes are never touched.
    #[test]
    fn set_and_clear_restore_what_was_there() {
        let scratch = format!(r"Software\RustyFilesTest-{}", std::process::id());
        let classes = format!(r"{scratch}\Classes");
        let (explorer, run) = (format!(r"{scratch}\Explorer"), format!(r"{scratch}\Run"));
        for key in [&classes, &explorer, &run] {
            assert!(key.starts_with(r"Software\RustyFilesTest-"));
        }
        let keys = Keys {
            classes: &classes,
            explorer: &explorer,
            run: &run,
        };
        let keys = &keys;
        set(&explorer, Some(HOTKEYS), "X").unwrap();
        let dir_shell = format!(r"{classes}\Directory\shell");
        set(&dir_shell, None, "none").unwrap();

        assert!(!is_default(keys));
        set_default(keys, Path::new(r"C:\Apps\Rusty Files\rusty-files.exe")).unwrap();
        set_default(keys, Path::new(r"C:\Apps\Rusty Files\rusty-files.exe")).unwrap(); // twice is harmless
        assert!(is_default(keys));
        assert_eq!(
            get(&format!(r"{classes}\Drive\shell\rustyfiles\command"), None).as_deref(),
            Some("\"C:\\Apps\\Rusty Files\\rusty-files.exe\" \"%1\"")
        );
        assert_eq!(get(&dir_shell, Some(PREVIOUS)).as_deref(), Some("none"));
        assert_eq!(get(&explorer, Some(HOTKEYS)).as_deref(), Some("XE"));
        assert_eq!(
            get(&run, Some(RUN_NAME)).as_deref(),
            Some("\"C:\\Apps\\Rusty Files\\rusty-files.exe\" --tray")
        );

        clear_default(keys).unwrap();
        assert!(!is_default(keys));
        assert_eq!(get(&explorer, Some(HOTKEYS)).as_deref(), Some("X"));
        assert_eq!(get(&explorer, Some(HOTKEYS_PREVIOUS)), None);
        assert_eq!(get(&run, Some(RUN_NAME)), None);
        assert_eq!(get(&dir_shell, None).as_deref(), Some("none"));
        assert_eq!(get(&format!(r"{classes}\Drive\shell"), None), None);
        assert_eq!(get(&format!(r"{classes}\Drive\shell\rustyfiles\command"), None), None);
        assert_eq!(
            get(&format!(r"{classes}\{LAUNCHER}\shell\opennewwindow\command"), None),
            None
        );

        delete_tree(&scratch).unwrap();
    }
}
