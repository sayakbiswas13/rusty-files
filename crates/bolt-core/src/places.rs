//! Sidebar sources: known folders and drives. Call from a background thread:
//! volume queries can block on slow or disconnected media.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
    FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, PCWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    /// Any other folder the user pinned.
    Folder,
}

#[derive(Clone, Debug)]
pub struct Place {
    pub kind: PlaceKind,
    pub name: String,
    pub path: PathBuf,
}

fn known(id: &GUID) -> Option<PathBuf> {
    // SAFETY: on success the returned string is valid until freed, and is
    // freed exactly once with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(p.as_wide()));
        CoTaskMemFree(Some(p.0 as *const _));
        Some(path)
    }
}

/// The folder a `shell:` name stands for ("shell:Downloads", "shell:Startup"), if it is a real folder.
/// Asks the shell, so it belongs on a background thread.
pub fn shell_folder(name: &str) -> Option<PathBuf> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IBindCtx};
    use windows::Win32::UI::Shell::{GPFIDL_DEFAULT, ILFree, SHGetPathFromIDListEx, SHParseDisplayName};
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: COM is initialised and uninitialised on this thread only; the name is null-terminated;
    // the item list the shell returns is freed exactly once.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut pidl = std::ptr::null_mut();
        let parsed = SHParseDisplayName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>, &mut pidl, 0, None);
        let mut found = None;
        if parsed.is_ok() && !pidl.is_null() {
            let mut buf = vec![0u16; 32_768];
            if SHGetPathFromIDListEx(pidl, &mut buf, GPFIDL_DEFAULT).as_bool() {
                found = Some(PathBuf::from(from_buf(&buf))).filter(|path| path.is_absolute());
            }
            ILFree(Some(pidl));
        }
        if init.is_ok() {
            CoUninitialize();
        }
        found
    }
}

pub fn known_folders() -> Vec<Place> {
    let table: [(PlaceKind, &str, &GUID); 7] = [
        (PlaceKind::Home, "Home", &FOLDERID_Profile),
        (PlaceKind::Desktop, "Desktop", &FOLDERID_Desktop),
        (PlaceKind::Documents, "Documents", &FOLDERID_Documents),
        (PlaceKind::Downloads, "Downloads", &FOLDERID_Downloads),
        (PlaceKind::Pictures, "Pictures", &FOLDERID_Pictures),
        (PlaceKind::Music, "Music", &FOLDERID_Music),
        (PlaceKind::Videos, "Videos", &FOLDERID_Videos),
    ];
    table
        .iter()
        .filter_map(|(kind, name, id)| {
            known(id).map(|path| Place {
                kind: *kind,
                name: (*name).into(),
                path,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    RamDisk,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Drive {
    pub root: PathBuf,
    /// "C:"
    pub letter: String,
    /// Volume label; empty when unknown.
    pub label: String,
    pub kind: DriveKind,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
}

impl Drive {
    pub fn display_name(&self) -> String {
        if self.label.is_empty() {
            let base = match self.kind {
                DriveKind::Fixed => "Local Disk",
                DriveKind::Removable => "Removable",
                DriveKind::Network => "Network",
                DriveKind::Optical => "Disc",
                DriveKind::RamDisk => "RAM Disk",
                DriveKind::Unknown => "Drive",
            };
            format!("{base} ({})", self.letter)
        } else {
            format!("{} ({})", self.label, self.letter)
        }
    }
}

fn from_buf(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn drives() -> Vec<Drive> {
    let mut out = Vec::new();
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let ch = (b'A' + i as u8) as char;
        let root_w: Vec<u16> = format!("{ch}:\\").encode_utf16().chain(Some(0)).collect();
        let root = PCWSTR(root_w.as_ptr());
        // SAFETY: `root_w` is null-terminated and outlives the calls below.
        let kind = match unsafe { GetDriveTypeW(root) } {
            2 => DriveKind::Removable,
            3 => DriveKind::Fixed,
            4 => DriveKind::Network,
            5 => DriveKind::Optical,
            6 => DriveKind::RamDisk,
            1 => continue,
            _ => DriveKind::Unknown,
        };
        let mut drive = Drive {
            root: PathBuf::from(format!("{ch}:\\")),
            letter: format!("{ch}:"),
            label: String::new(),
            kind,
            file_system: String::new(),
            total: 0,
            free: 0,
        };
        // Network volumes can block for seconds when unreachable: skip the
        // volume queries for them and show the letter only.
        if kind != DriveKind::Network {
            let mut label = [0u16; 64];
            let mut fs = [0u16; 32];
            // SAFETY: buffers are valid for their stated lengths.
            unsafe {
                if GetVolumeInformationW(root, Some(&mut label), None, None, None, Some(&mut fs)).is_ok() {
                    drive.label = from_buf(&label);
                    drive.file_system = from_buf(&fs);
                }
                let (mut free, mut total) = (0u64, 0u64);
                if GetDiskFreeSpaceExW(root, Some(&mut free), Some(&mut total), None).is_ok() {
                    drive.free = free;
                    drive.total = total;
                }
            }
        }
        out.push(drive);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_home_and_system_drive() {
        let places = known_folders();
        assert!(places.iter().any(|p| p.kind == PlaceKind::Home && p.path.is_absolute()));
        let d = drives();
        assert!(d.iter().any(|d| d.kind == DriveKind::Fixed && d.total > 0));
    }
}
