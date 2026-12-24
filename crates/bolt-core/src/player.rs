//! Plays a video or audio file in a small window of its own, through Windows' Media Foundation
//! player (`mfplay.dll`). The window lives on its own thread with its own message loop, so the
//! app's UI thread never waits for it. One player at a time: starting another closes the first.
//!
//! Keys in the player: Space or a click pauses and resumes, Left/Right seek, Esc closes.
//! A cloud placeholder is never played: that would download it.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, BeginPaint, EndPaint, GetStockObject, HBRUSH, PAINTSTRUCT};
use windows::Win32::Media::MediaFoundation::{
    IMFPMediaPlayer, IMFPMediaPlayerCallback, IMFPMediaPlayerCallback_Impl, MFP_EVENT_HEADER,
    MFP_MEDIAPLAYER_STATE_PLAYING, MFP_OPTION_NONE, MFP_POSITIONTYPE_100NS, MFPCreateMediaPlayer,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetMessageW, GetWindowLongPtrW, GetWindowRect, IDC_ARROW, IsWindow, LoadCursorW, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SW_SHOW, SetWindowLongPtrW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
    WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_PAINT, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, PCWSTR, implement, w};

const RECALL_FLAGS: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000; // recall on data access, recall on open, offline
const VIDEO_SIZE: (i32, i32) = (960, 600);
const AUDIO_SIZE: (i32, i32) = (520, 200);
/// One press of Left or Right, in 100 ns units.
const SEEK_STEP: i64 = 5 * 10_000_000;
const VK_ESCAPE: usize = 0x1B;
const VK_SPACE: usize = 0x20;
const VK_LEFT: usize = 0x25;
const VK_RIGHT: usize = 0x27;

/// The player window that is open, if any.
static CURRENT: AtomicIsize = AtomicIsize::new(0);

type OnError = Box<dyn FnOnce(String) + Send>;

/// Tells the app when the file cannot be played, and closes the window.
#[implement(IMFPMediaPlayerCallback)]
struct Events {
    window: isize,
    on_error: Mutex<Option<OnError>>,
}

impl IMFPMediaPlayerCallback_Impl for Events_Impl {
    fn OnMediaPlayerEvent(&self, header: *const MFP_EVENT_HEADER) {
        // SAFETY: Media Foundation passes a valid header for the length of this call.
        let failed = unsafe { header.as_ref() }.is_some_and(|header| header.hrEvent.is_err());
        if failed {
            if let Some(report) = self.on_error.lock().ok().and_then(|mut slot| slot.take()) {
                report("Windows can\u{2019}t play this file (no decoder for it)".into());
            }
            // SAFETY: posting to a window that may already be gone is harmless.
            unsafe {
                let _ = PostMessageW(Some(HWND(self.window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Takes the error callback back out of the event sink, if it has not been used.
fn events_error(events: &IMFPMediaPlayerCallback) -> Option<OnError> {
    use windows::core::AsImpl;
    // SAFETY: `events` was made from an `Events` in this module.
    let sink: &Events = unsafe { events.as_impl() };
    sink.on_error.lock().ok().and_then(|mut slot| slot.take())
}

/// The player stored with its window.
unsafe fn player_of(window: HWND) -> Option<&'static IMFPMediaPlayer> {
    // SAFETY: the slot holds null or a pointer made by `Box::into_raw` in `run`, freed only in WM_DESTROY.
    unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const IMFPMediaPlayer).as_ref() }
}

unsafe fn seek(player: &IMFPMediaPlayer, by: i64) {
    // SAFETY: plain calls on a live player; the values free themselves.
    unsafe {
        let now = player
            .GetPosition(&MFP_POSITIONTYPE_100NS)
            .ok()
            .and_then(|value| i64::try_from(&value).ok())
            .unwrap_or(0);
        let _ = player.SetPosition(&MFP_POSITIONTYPE_100NS, &PROPVARIANT::from((now + by).max(0)));
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: called by Windows on the player thread with a valid window; the player pointer
    // is only used between its creation and WM_DESTROY, both on this thread.
    unsafe {
        match message {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                BeginPaint(window, &mut paint);
                if let Some(player) = player_of(window) {
                    let _ = player.UpdateVideo();
                }
                let _ = EndPaint(window, &paint);
                LRESULT(0)
            }
            WM_SIZE => {
                if let Some(player) = player_of(window) {
                    let _ = player.UpdateVideo();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_KEYDOWN => {
                let key = if message == WM_KEYDOWN { wparam.0 } else { VK_SPACE };
                match (key, player_of(window)) {
                    (VK_ESCAPE, _) => {
                        let _ = DestroyWindow(window);
                    }
                    (VK_SPACE, Some(player)) => {
                        if player.GetState() == Ok(MFP_MEDIAPLAYER_STATE_PLAYING) {
                            let _ = player.Pause();
                        } else {
                            let _ = player.Play();
                        }
                    }
                    (VK_LEFT, Some(player)) => seek(player, -SEEK_STEP),
                    (VK_RIGHT, Some(player)) => seek(player, SEEK_STEP),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let raw = SetWindowLongPtrW(window, GWLP_USERDATA, 0) as *mut IMFPMediaPlayer;
                if !raw.is_null() {
                    let player = Box::from_raw(raw);
                    let _ = player.Shutdown();
                }
                let _ = CURRENT.compare_exchange(window.0 as isize, 0, Ordering::SeqCst, Ordering::SeqCst);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

/// Closes the player window, if one is open.
pub fn stop() {
    let open = CURRENT.swap(0, Ordering::SeqCst);
    if open != 0 {
        // SAFETY: posting to a window that may already be gone is harmless.
        unsafe {
            let _ = PostMessageW(Some(HWND(open as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Opens the player on `path`, centred over `owner`. `video` picks the window's size.
/// Returns at once; `on_error` is called (from the player's thread) if the file cannot be played.
pub fn play(path: PathBuf, owner: Option<isize>, video: bool, on_error: impl FnOnce(String) + Send + 'static) {
    stop();
    let spawned = std::thread::Builder::new().name("bolt-player".into()).spawn(move || {
        let attrs = std::fs::metadata(&path).map(|meta| meta.file_attributes());
        match attrs {
            Err(_) => return on_error("Can\u{2019}t read this file".into()),
            Ok(attrs) if attrs & RECALL_FLAGS != 0 => return on_error("Online-only file: download it first".into()),
            Ok(_) => {}
        }
        // SAFETY: COM, the window and the player are created, used and destroyed on this thread only.
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if let Err(error) = run(&path, owner, video, Box::new(on_error)) {
                error();
            }
            if init.is_ok() {
                CoUninitialize();
            }
        }
    });
    drop(spawned);
}

/// Makes the window and the player and runs the message loop until the window closes.
/// On failure returns the closure that reports it.
unsafe fn run(
    path: &std::path::Path,
    owner: Option<isize>,
    video: bool,
    on_error: OnError,
) -> Result<(), Box<dyn FnOnce()>> {
    let fail = |on_error: OnError| -> Box<dyn FnOnce()> {
        Box::new(move || on_error("The player could not be started".into()))
    };
    // SAFETY: see `play`; every pointer passed is to a live, NUL-terminated string or a valid structure.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return Err(fail(on_error));
        };
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: w!("RustyFilesPlayer"),
            ..Default::default()
        };
        // Fails harmlessly when the class is already registered from an earlier player.
        RegisterClassW(&class);
        let (width, height) = if video { VIDEO_SIZE } else { AUDIO_SIZE };
        let owner = owner
            .map(|owner| HWND(owner as *mut _))
            .filter(|owner| IsWindow(Some(*owner)).as_bool());
        let (mut left, mut top) = (CW_USEDEFAULT, CW_USEDEFAULT);
        let mut frame = RECT::default();
        if let Some(owner) = owner
            && GetWindowRect(owner, &mut frame).is_ok()
        {
            left = frame.left + ((frame.right - frame.left) - width) / 2;
            top = frame.top + ((frame.bottom - frame.top) - height) / 2;
        }
        let name = path.file_name().unwrap_or_default();
        let title: Vec<u16> = name.encode_wide().chain(Some(0)).collect();
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RustyFilesPlayer"),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            left,
            top,
            width,
            height,
            owner,
            None,
            Some(module.into()),
            None,
        ) else {
            return Err(fail(on_error));
        };
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        );
        let events: IMFPMediaPlayerCallback = Events {
            window: window.0 as isize,
            on_error: Mutex::new(Some(on_error)),
        }
        .into();
        let url: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut player = None;
        let made = MFPCreateMediaPlayer(
            PCWSTR(url.as_ptr()),
            true,
            MFP_OPTION_NONE,
            &events,
            Some(window),
            Some(&mut player),
        );
        let Some(player) = player.filter(|_| made.is_ok()) else {
            let _ = DestroyWindow(window);
            let code = made.err().map(|error| error.code().0 as u32).unwrap_or(0);
            return Err(Box::new(move || {
                if let Some(report) = events_error(&events) {
                    report(format!("Windows could not start its player (error {code:#010x})"));
                }
            }));
        };
        // Tests keep quiet: nothing should come out of the user's speakers.
        if std::env::var_os("RUSTY_FILES_PLAYER_MUTED").is_some() {
            let _ = player.SetVolume(0.0);
        }
        SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(Box::new(player)) as isize);
        CURRENT.store(window.0 as isize, Ordering::SeqCst);
        let _ = ShowWindow(window, SW_SHOW);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
