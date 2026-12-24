//! Small Win32 queries used by the UI. These are in-memory system parameter
//! reads, not file or shell work.

use std::sync::OnceLock;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, OSVERSIONINFOW};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
}

fn build_number() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a valid, correctly sized OSVERSIONINFOW.
        unsafe { RtlGetVersion(&mut info) };
        info.dwBuildNumber
    })
}

/// Mica needs Windows 11 (build 22000 or later).
pub fn mica_supported() -> bool {
    build_number() >= 22000
}

/// True when the user turned off animations in Windows.
pub fn reduced_motion() -> bool {
    let mut enabled = windows::core::BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the given pointer.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut windows::core::BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && !enabled.as_bool()
}

fn ticks(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

/// Milliseconds since this process was created, including loader time
/// before `main` ran.
pub fn ms_since_process_start() -> f64 {
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: all out-pointers are valid; the pseudo-handle needs no closing.
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut created, &mut exit, &mut kernel, &mut user).is_err() {
            return f64::NAN;
        }
        let now = GetSystemTimeAsFileTime();
        (ticks(now).saturating_sub(ticks(created))) as f64 / 10_000.0
    }
}

/// The native window handle, for the Win32 calls GPUI has no API for.
pub fn hwnd_of(window: &gpui_kit::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Tells GPUI the pointer is gone. It keeps the last pointer position when the pointer
/// leaves the window, which leaves the last hovered element highlighted; a move to a
/// point outside the client area clears every hover state.
pub fn forget_pointer(hwnd: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_MOUSEMOVE};
    // SAFETY: posts a plain message to this app's own window; the handle is only an address.
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_MOUSEMOVE, WPARAM(0), LPARAM(-1));
    }
}
