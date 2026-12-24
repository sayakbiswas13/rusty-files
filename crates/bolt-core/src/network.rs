//! What Windows knows of the network: nearby computers, connected and remembered shares,
//! and the shares one computer offers. Read-only, and it can take seconds: background thread only.

use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WNet::{
    NET_RESOURCE_SCOPE, NETRESOURCEW, RESOURCE_CONNECTED, RESOURCE_CONTEXT, RESOURCE_GLOBALNET, RESOURCE_REMEMBERED,
    RESOURCETYPE_DISK, WNET_OPEN_ENUM_USAGE, WNetCloseEnum, WNetEnumResourceW, WNetOpenEnumW,
};
use windows::core::PWSTR;

const DISPLAY_SERVER: u32 = 2;
const DISPLAY_SHARE: u32 = 3;
const USAGE_CONTAINER: u32 = 2;
/// Enough for a few hundred entries per read; the loop reads again until there are no more.
const BUFFER_BYTES: usize = 64 * 1024;
const MAX_ENTRIES: usize = 2_000;

/// `\\server` with no share after it: a computer, which is browsed rather than opened.
pub fn server_only(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let rest = text.strip_prefix(r"\\")?;
    let rest = rest.trim_end_matches('\\');
    let plain = !rest.is_empty() && !rest.contains(['\\', '/', '?', '*', ':']) && rest != ".";
    plain.then(|| format!(r"\\{rest}"))
}

/// Remote names found by one enumeration, filtered by display type.
fn enumerate(scope: NET_RESOURCE_SCOPE, within: Option<&NETRESOURCEW>, wanted: &[u32]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut handle = HANDLE::default();
    // SAFETY: `within`, when given, points at a live structure whose strings outlive the call.
    let opened = unsafe {
        WNetOpenEnumW(
            scope,
            RESOURCETYPE_DISK,
            WNET_OPEN_ENUM_USAGE(0),
            within.map(|resource| resource as *const _),
            &mut handle,
        )
    };
    if opened.0 != 0 {
        return found;
    }
    // u64 storage keeps the buffer aligned for NETRESOURCEW.
    let mut buffer = vec![0u64; BUFFER_BYTES / 8];
    loop {
        let (mut count, mut size) = (u32::MAX, BUFFER_BYTES as u32);
        // SAFETY: the buffer is `size` bytes, writable and aligned; the handle is open.
        let code = unsafe { WNetEnumResourceW(handle, &mut count, buffer.as_mut_ptr().cast(), &mut size) };
        if code.0 != 0 || count == 0 {
            break;
        }
        // SAFETY: Windows wrote `count` structures at the start of the buffer, whose string
        // pointers point into the same buffer and stay valid until the next call.
        let entries = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<NETRESOURCEW>(), count as usize) };
        for entry in entries {
            if !wanted.contains(&entry.dwDisplayType) || entry.lpRemoteName.is_null() {
                continue;
            }
            // SAFETY: a NUL-terminated string inside the buffer.
            if let Ok(name) = unsafe { entry.lpRemoteName.to_string() } {
                let path = PathBuf::from(name);
                if !found.contains(&path) {
                    found.push(path);
                }
            }
        }
        if found.len() >= MAX_ENTRIES {
            break;
        }
    }
    // SAFETY: the handle came from WNetOpenEnumW and is closed once.
    unsafe {
        let _ = WNetCloseEnum(handle);
    }
    found
}

/// Nearby computers (`\\name`) followed by shares already connected or remembered.
pub fn places() -> Vec<PathBuf> {
    let mut all = enumerate(RESOURCE_CONTEXT, None, &[DISPLAY_SERVER]);
    for scope in [RESOURCE_CONNECTED, RESOURCE_REMEMBERED] {
        for path in enumerate(scope, None, &[DISPLAY_SHARE, 0]) {
            if !all.contains(&path) {
                all.push(path);
            }
        }
    }
    all
}

/// The shared folders of one computer, given as `\\name`.
pub fn shares(server: &str) -> Vec<PathBuf> {
    let mut name: Vec<u16> = server.encode_utf16().chain(Some(0)).collect();
    let resource = NETRESOURCEW {
        dwScope: RESOURCE_GLOBALNET,
        dwType: RESOURCETYPE_DISK,
        dwDisplayType: DISPLAY_SERVER,
        dwUsage: USAGE_CONTAINER,
        lpLocalName: PWSTR::null(),
        lpRemoteName: PWSTR(name.as_mut_ptr()),
        lpComment: PWSTR::null(),
        lpProvider: PWSTR::null(),
    };
    enumerate(RESOURCE_GLOBALNET, Some(&resource), &[DISPLAY_SHARE])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_computer_from_a_share() {
        assert_eq!(server_only(Path::new(r"\\nas")), Some(r"\\nas".into()));
        assert_eq!(server_only(Path::new(r"\\nas\")), Some(r"\\nas".into()));
        assert_eq!(server_only(Path::new(r"\\nas\media")), None);
        assert_eq!(server_only(Path::new(r"\\?\C:\x")), None);
        assert_eq!(server_only(Path::new(r"C:\Users")), None);
        assert_eq!(server_only(Path::new(r"\\")), None);
    }
}
