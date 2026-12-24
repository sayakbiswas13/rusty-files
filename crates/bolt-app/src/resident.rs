//! Keeps Bolt resident: tray icon, global hotkey, hide-to-tray and instant
//! reopen, plus single-instance hand-off.
//!
//! GPUI has no tray, hotkey or hide/show API, so this uses Win32 directly.
//! A small hidden window on its own thread owns the tray icon and the hotkey.
//! Showing the main window is done right there with `ShowWindow`, without a
//! round trip through the UI thread, so reopening is as fast as Windows allows.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    FindWindowW, GetCursorPos, GetForegroundWindow, GetMessageW, IDI_APPLICATION, IsIconic, IsWindowVisible, LoadIconW,
    MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SW_HIDE,
    SW_RESTORE, SendMessageW, SetForegroundWindow, SetTimer, ShowWindow, TPM_BOTTOMALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU,
    WM_COPYDATA, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustyFilesResidentWindow");
const MUTEX_NAME: PCWSTR = w!("Local\\RustyFiles.SingleInstance");
const WM_TRAY: u32 = WM_APP + 1;
/// Show the main window (sent by a second launch, and by benchmarks).
pub const WM_BOLT_SHOW: u32 = WM_APP + 2;
/// Hide the main window (used by benchmarks).
pub const WM_BOLT_HIDE: u32 = WM_APP + 3;
const HOTKEY_ID: i32 = 1;
const HOTKEY_WIN_E: i32 = 2;
const TIMER_WIN_E: usize = 1;
const TRAY_ID: u32 = 1;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;
const COPYDATA_OPEN_PATH: usize = 0x426F_6C74; // "Bolt"

/// The default global hotkey, shown in the UI.
pub const HOTKEY_LABEL: &str = "Win+Shift+E";

pub enum Event {
    /// The main window was shown; `requested` is when the hotkey or click arrived.
    Shown {
        requested: Instant,
        shown: Instant,
    },
    OpenPath(PathBuf),
    /// Another program asked to have this file shown in its folder.
    Reveal(PathBuf),
    HotkeyUnavailable,
    Quit,
}

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Whether Win+E should be ours (the app is the default file manager), and whether it is.
static WIN_E_WANTED: AtomicBool = AtomicBool::new(false);
static WIN_E_HELD: AtomicBool = AtomicBool::new(false);
static EVENTS: OnceLock<async_channel::Sender<Event>> = OnceLock::new();
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

fn main_hwnd() -> HWND {
    HWND(MAIN_HWND.load(Ordering::Relaxed) as *mut _)
}

fn send(event: Event) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send_blocking(event);
    }
}

/// Returns true if another instance is already running; in that case it has been
/// asked to show itself (and open `path`, if given) and this process should exit.
pub fn hand_off_to_running_instance(path: Option<&PathBuf>) -> bool {
    // SAFETY: plain Win32 calls with valid, null-terminated constant strings.
    // The mutex handle is deliberately kept for the life of the process.
    unsafe {
        let mutex = CreateMutexW(None, false, MUTEX_NAME);
        if mutex.is_err() || GetLastError() != ERROR_ALREADY_EXISTS {
            return false;
        }
        let Ok(hwnd) = FindWindowW(CLASS_NAME, PCWSTR::null()) else {
            return false;
        };
        // This process was just started by the user's action, so it may hand its
        // right to take the foreground to the copy that is already running.
        let mut pid = 0u32;
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
        }
        match path {
            Some(path) => {
                use std::os::windows::ffi::OsStrExt;
                let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
                let data = COPYDATASTRUCT {
                    dwData: COPYDATA_OPEN_PATH,
                    cbData: (wide.len() * 2) as u32,
                    lpData: wide.as_ptr() as *mut _,
                };
                SendMessageW(hwnd, WM_COPYDATA, None, Some(LPARAM(&data as *const _ as isize)));
            }
            None => {
                let _ = PostMessageW(Some(hwnd), WM_BOLT_SHOW, WPARAM(0), LPARAM(0));
            }
        }
        true
    }
}

/// Says whether Win+E should open this app. The resident window keeps trying:
/// Explorer only lets go of the key the next time it starts.
pub fn claim_win_e(wanted: bool) {
    // Measurement and test runs never take a system-wide key.
    WIN_E_WANTED.store(wanted && !crate::perf::enabled(), Ordering::Relaxed);
}

/// Registers or releases Win+E to match [`claim_win_e`]. Runs on the resident thread.
fn sync_win_e(hwnd: HWND) {
    let (wanted, held) = (WIN_E_WANTED.load(Ordering::Relaxed), WIN_E_HELD.load(Ordering::Relaxed));
    if wanted && !held {
        // SAFETY: registering a hotkey for our own window on its own thread.
        let ok = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_WIN_E, MOD_WIN | MOD_NOREPEAT, b'E' as u32) }.is_ok();
        WIN_E_HELD.store(ok, Ordering::Relaxed);
    } else if !wanted && held {
        // SAFETY: releasing the hotkey this window registered.
        let _ = unsafe { UnregisterHotKey(Some(hwnd), HOTKEY_WIN_E) };
        WIN_E_HELD.store(false, Ordering::Relaxed);
    }
}

/// Starts the tray icon and hotkey for the given main window.
pub fn start(main_window: isize, events: async_channel::Sender<Event>) {
    MAIN_HWND.store(main_window, Ordering::Relaxed);
    if EVENTS.set(events).is_err() {
        return; // Already running; only the main window handle changed.
    }
    std::thread::Builder::new().name("bolt-resident".into()).spawn(run).ok();
}

/// Gives a window that was created hidden (started in the tray) its size, in device pixels, in the
/// middle of its screen's work area. The toolkit only places a window it shows itself, so without
/// this the first appearance would use whatever size and position Windows picked.
pub fn place_hidden(main_window: isize, width: i32, height: i32) {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    };
    let hwnd = HWND(main_window as *mut _);
    // SAFETY: our own top-level window; `info` is a correctly sized, writable MONITORINFO.
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            return;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut info).as_bool() {
            return;
        }
        let work = info.rcWork;
        // The window's rectangle includes the unseen resize frame at the sides and bottom.
        let frame = GetSystemMetrics(SM_CXSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
        let (width, height) = (width + frame * 2, height + frame);
        let (width, height) = (width.min(work.right - work.left), height.min(work.bottom - work.top));
        let x = work.left + (work.right - work.left - width) / 2;
        let y = work.top + (work.bottom - work.top - height) / 2;
        let _ = SetWindowPos(hwnd, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Shows the main window and brings it to the front. Safe to call from any thread.
pub fn show() {
    let tray = HWND(TRAY_HWND.load(Ordering::Relaxed) as *mut _);
    // SAFETY: posts to our own resident window; a stale handle makes the call fail harmlessly.
    unsafe {
        let _ = PostMessageW(Some(tray), WM_BOLT_SHOW, WPARAM(0), LPARAM(0));
    }
}

/// Hides the main window to the tray. Safe to call from any thread.
/// Whether closing the main window hides it to the tray; off, closing quits the app.
static HIDE_ON_CLOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_hide_on_close(on: bool) {
    HIDE_ON_CLOSE.store(on, Ordering::Relaxed);
}

pub fn hides_on_close() -> bool {
    HIDE_ON_CLOSE.load(Ordering::Relaxed)
}

pub fn hide_main() {
    // SAFETY: ShowWindow accepts any window handle from any thread.
    unsafe {
        let _ = ShowWindow(main_hwnd(), SW_HIDE);
    }
}

/// Removes the tray icon and ends the resident thread.
pub fn shutdown() {
    let hwnd = TRAY_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        // SAFETY: posting to a window handle is thread-safe.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Puts the window in front even when another app (a browser asking to show a
/// download, say) is the one in the foreground. Windows refuses a plain
/// `SetForegroundWindow` from a background process, so the request is made
/// while attached to the foreground window's input queue.
fn bring_to_front(hwnd: HWND) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetWindowThreadProcessId, SwitchToThisWindow};
    // SAFETY: plain Win32 calls on our own valid window; the two thread ids come
    // from the system, and the attachment is undone before returning.
    let how = unsafe {
        let in_front = || GetForegroundWindow() == hwnd;
        let _ = SetForegroundWindow(hwnd);
        if in_front() {
            "plain"
        } else {
            let front = GetForegroundWindow();
            let (ours, theirs) = (GetCurrentThreadId(), GetWindowThreadProcessId(front, None));
            let attached = theirs != 0 && theirs != ours && AttachThreadInput(ours, theirs, true).as_bool();
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            if attached {
                let _ = AttachThreadInput(ours, theirs, false);
            }
            if in_front() {
                "attached"
            } else {
                // Last resort: an input event from this process lifts the foreground
                // lock. The key is one Windows leaves unassigned, so it does nothing anywhere.
                let key = |flags| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(crate::theme::UNASSIGNED_KEY),
                            dwFlags: flags,
                            ..Default::default()
                        },
                    },
                };
                SendInput(
                    &[key(Default::default()), key(KEYEVENTF_KEYUP)],
                    size_of::<INPUT>() as i32,
                );
                let _ = SetForegroundWindow(hwnd);
                if !in_front() {
                    SwitchToThisWindow(hwnd, true);
                }
                if in_front() { "input" } else { "failed" }
            }
        }
    };
    bolt_core::diag::log(&format!("bring-to-front {how}"));
}

fn show_main() {
    let requested = Instant::now();
    let hwnd = main_hwnd();
    // SAFETY: valid top-level window handle owned by this process.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            // Not `ShowWindow(SW_SHOW)`: seen on a two-monitor machine, the first such call after a hide
            // moved the window back to where it first opened. This only makes it visible, where it is.
            use windows::Win32::UI::WindowsAndMessaging::{
                SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
            };
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
            // Shown this way the window is not told, and it draws when it is told.
            let _ = PostMessageW(
                Some(hwnd),
                windows::Win32::UI::WindowsAndMessaging::WM_SHOWWINDOW,
                WPARAM(1),
                LPARAM(0),
            );
        }
    }
    bring_to_front(hwnd);
    send(Event::Shown {
        requested,
        shown: Instant::now(),
    });
}

fn toggle_main() {
    let hwnd = main_hwnd();
    // SAFETY: as above.
    let in_front = unsafe { IsWindowVisible(hwnd).as_bool() && GetForegroundWindow() == hwnd };
    if in_front { hide_main() } else { show_main() }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: app_icon(),
        ..Default::default()
    };
    let tip: Vec<u16> = format!("{} ({HOTKEY_LABEL})", crate::APP_NAME).encode_utf16().collect();
    data.szTip[..tip.len()].copy_from_slice(&tip);
    data
}

fn show_menu(hwnd: HWND) {
    // SAFETY: the menu is created, used and destroyed here on the window's own thread.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open Rusty Files"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit Rusty Files"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Required so the menu closes when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        match choice.0 as usize {
            MENU_OPEN => show_main(),
            MENU_QUIT => send(Event::Quit),
            _ => {}
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => toggle_main(),
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_WIN_E => show_main(),
        WM_TIMER if wparam.0 == TIMER_WIN_E => sync_win_e(hwnd),
        WM_BOLT_SHOW => show_main(),
        WM_BOLT_HIDE => hide_main(),
        WM_TRAY => match lparam.0 as u32 & 0xFFFF {
            WM_LBUTTONUP => toggle_main(),
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
            _ => {}
        },
        WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA the system guarantees lparam points to a
            // COPYDATASTRUCT valid for the duration of this call. The payload
            // comes from another process, so its size and tag are checked.
            let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            let len = data.cbData as usize / 2;
            if data.dwData == COPYDATA_OPEN_PATH && !data.lpData.is_null() && (1..=32_768).contains(&len) {
                use std::os::windows::ffi::OsStringExt;
                // SAFETY: `lpData` is readable for `cbData` bytes per the contract above.
                let wide = unsafe { std::slice::from_raw_parts(data.lpData as *const u16, len) };
                let path = PathBuf::from(std::ffi::OsString::from_wide(wide));
                bolt_core::diag::log(&format!("open-request path={path:?}"));
                if path.is_absolute() {
                    send(Event::OpenPath(path));
                }
            }
            show_main();
            return LRESULT(1);
        }
        WM_CLOSE => {
            // SAFETY: destroying our own window on its own thread.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        WM_DESTROY => {
            // SAFETY: removing the icon we added, then ending this thread's loop.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
                PostQuitMessage(0);
            }
        }
        // Explorer restarted: the tray is new, so add the icon again.
        m if Some(&m) == TASKBAR_CREATED.get() => {
            // SAFETY: valid NOTIFYICONDATAW for our own window.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd));
            }
        }
        // SAFETY: default handling for everything else.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

fn run() {
    // SAFETY: standard window class registration and message loop, all on this thread.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: module.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return;
        }
        TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        // A hidden top-level window (not message-only) so it receives the
        // TaskbarCreated broadcast and can be found by a second launch.
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("Rusty Files"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        let _ = Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd));
        if RegisterHotKey(Some(hwnd), HOTKEY_ID, MOD_WIN | MOD_SHIFT | MOD_NOREPEAT, b'E' as u32).is_err() {
            send(Event::HotkeyUnavailable);
        }
        SetTimer(
            Some(hwnd),
            TIMER_WIN_E,
            crate::theme::HOTKEY_RETRY.as_millis() as u32,
            None,
        );
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The icon embedded in the executable (resource 1), or the stock one if it is missing.
fn app_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    // SAFETY: loads a shared icon by integer resource id from this module;
    // the fallback is a stock system icon. Neither needs to be freed.
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        LoadIconW(Some(module.into()), PCWSTR(1 as _))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}
