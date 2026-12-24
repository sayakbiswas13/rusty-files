//! Plays a video or audio file through Windows' Media Foundation player (`mfplay.dll`), drawing
//! into a child window placed over the app's preview panel. The child lives on its own thread with
//! its own message loop, so the app's UI thread never waits for it. One player at a time.
//!
//! The app says where the picture goes with [`place`]; a click on it pauses and resumes.
//! The child never takes keyboard focus. A cloud placeholder is never played: that would download it.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicIsize, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, BeginPaint, EndPaint, GetStockObject, HBRUSH, PAINTSTRUCT};
use windows::Win32::Media::MediaFoundation::{
    IMFPMediaPlayer, IMFPMediaPlayerCallback, IMFPMediaPlayerCallback_Impl, MFP_EVENT_HEADER,
    MFP_MEDIAPLAYER_STATE_PLAYING, MFP_OPTION_NONE, MFP_POSITIONTYPE_100NS, MFPCreateMediaPlayer,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, HWND_TOP, IDC_ARROW, IsWindow, KillTimer, LoadCursorW, MA_NOACTIVATE, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WINDOW_EX_STYLE, WM_APP,
    WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_PAINT, WM_SIZE, WM_TIMER, WNDCLASSW,
    WS_CHILD, WS_CLIPSIBLINGS,
};
use windows::core::{PCWSTR, implement, w};

const RECALL_FLAGS: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000; // recall on data access, recall on open, offline
/// One press of Left or Right, in 100 ns units.
const SEEK_STEP: i64 = 5 * 10_000_000;
const VK_SPACE: usize = 0x20;
const VK_LEFT: usize = 0x25;
const VK_RIGHT: usize = 0x27;

/// The player window that is open, if any.
static CURRENT: AtomicIsize = AtomicIsize::new(0);
/// Whether a player thread is alive.
static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether something is playing (or paused) right now.
pub fn active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Position and length of what is playing, in milliseconds, refreshed by the player's own timer.
static POSITION_MS: AtomicI64 = AtomicI64::new(0);
static DURATION_MS: AtomicI64 = AtomicI64::new(0);
static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Volume in percent; kept from one file to the next.
static VOLUME: AtomicI64 = AtomicI64::new(100);

const WM_PLAYER_SEEK: u32 = WM_APP + 1;
const WM_PLAYER_VOLUME: u32 = WM_APP + 2;
const WM_PLAYER_TOGGLE: u32 = WM_APP + 3;
const TICK_TIMER: usize = 1;
const TICK_MS: u32 = 200;
const HNS_PER_MS: i64 = 10_000;

/// Where playback is. Read from values the player's thread keeps up to date: never waits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub position_ms: i64,
    /// 0 until the file's length is known.
    pub duration_ms: i64,
    pub paused: bool,
    /// 0 to 100.
    pub volume: i64,
}

pub fn status() -> Status {
    Status {
        position_ms: POSITION_MS.load(Ordering::Relaxed),
        duration_ms: DURATION_MS.load(Ordering::Relaxed),
        paused: PAUSED.load(Ordering::Relaxed),
        volume: VOLUME.load(Ordering::Relaxed),
    }
}

fn post(message: u32, value: i64) {
    let open = CURRENT.load(Ordering::SeqCst);
    if open != 0 {
        // SAFETY: posting to a window that may already be gone is harmless.
        unsafe {
            let _ = PostMessageW(Some(HWND(open as *mut _)), message, WPARAM(0), LPARAM(value as isize));
        }
    }
}

/// Jumps to `position_ms` from the start.
pub fn seek_to(position_ms: i64) {
    let position_ms = position_ms.max(0);
    // Shown at once, so a dragged bar does not jump back until the player catches up.
    POSITION_MS.store(position_ms, Ordering::Relaxed);
    post(WM_PLAYER_SEEK, position_ms);
}

/// Sets the volume, 0 to 100. Stays for the files played after this one.
pub fn set_volume(percent: i64) {
    let percent = percent.clamp(0, 100);
    VOLUME.store(percent, Ordering::Relaxed);
    post(WM_PLAYER_VOLUME, percent);
}

/// Pauses or resumes.
pub fn toggle() {
    post(WM_PLAYER_TOGGLE, 0);
}

/// The volume the player is given: tests keep quiet whatever the control says.
fn audible() -> f32 {
    if std::env::var_os("RUSTY_FILES_PLAYER_MUTED").is_some() {
        return 0.0;
    }
    VOLUME.load(Ordering::Relaxed) as f32 / 100.0
}

unsafe fn toggle_player(player: &IMFPMediaPlayer) {
    // SAFETY: plain calls on a live player.
    unsafe {
        if player.GetState() == Ok(MFP_MEDIAPLAYER_STATE_PLAYING) {
            let _ = player.Pause();
            PAUSED.store(true, Ordering::Relaxed);
        } else {
            let _ = player.Play();
            PAUSED.store(false, Ordering::Relaxed);
        }
    }
}

/// Where the app last asked for the picture.
static WANTED: Mutex<Option<Place>> = Mutex::new(None);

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
            // A click pauses, but the keyboard stays with the file list.
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_SIZE => {
                if let Some(player) = player_of(window) {
                    let _ = player.UpdateVideo();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_KEYDOWN => {
                let key = if message == WM_KEYDOWN { wparam.0 } else { VK_SPACE };
                match (key, player_of(window)) {
                    (VK_SPACE, Some(player)) => toggle_player(player),
                    (VK_LEFT, Some(player)) => seek(player, -SEEK_STEP),
                    (VK_RIGHT, Some(player)) => seek(player, SEEK_STEP),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if let Some(player) = player_of(window) {
                    let read = |value: windows::core::Result<PROPVARIANT>| {
                        value.ok().and_then(|value| i64::try_from(&value).ok()).unwrap_or(0) / HNS_PER_MS
                    };
                    POSITION_MS.store(read(player.GetPosition(&MFP_POSITIONTYPE_100NS)), Ordering::Relaxed);
                    DURATION_MS.store(read(player.GetDuration(&MFP_POSITIONTYPE_100NS)), Ordering::Relaxed);
                    PAUSED.store(
                        player.GetState() != Ok(MFP_MEDIAPLAYER_STATE_PLAYING),
                        Ordering::Relaxed,
                    );
                }
                LRESULT(0)
            }
            WM_PLAYER_SEEK => {
                if let Some(player) = player_of(window) {
                    let _ = player.SetPosition(
                        &MFP_POSITIONTYPE_100NS,
                        &PROPVARIANT::from(lparam.0 as i64 * HNS_PER_MS),
                    );
                }
                LRESULT(0)
            }
            WM_PLAYER_VOLUME => {
                if let Some(player) = player_of(window) {
                    let _ = player.SetVolume(audible());
                }
                LRESULT(0)
            }
            WM_PLAYER_TOGGLE => {
                if let Some(player) = player_of(window) {
                    toggle_player(player);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(Some(window), TICK_TIMER);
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

/// Clears [`ACTIVE`] when the player's thread ends, however it ends.
struct Playing;

impl Drop for Playing {
    fn drop(&mut self) {
        // A newer player may already have taken over: only the open window's owner clears the flag.
        if CURRENT.load(Ordering::SeqCst) == 0 {
            ACTIVE.store(false, Ordering::SeqCst);
        }
    }
}

/// Where the picture goes inside the parent window, in its client pixels: left, top, width, height.
pub type Place = (i32, i32, i32, i32);

/// Moves the picture to `place`, or hides it (`None`: the panel is covered or gone; sound goes on).
/// Cheap to call every frame: nothing happens unless the place changed. Never blocks.
pub fn place(place: Option<Place>) {
    let Ok(mut wanted) = WANTED.lock() else { return };
    if *wanted == place {
        return;
    }
    *wanted = place;
    let open = CURRENT.load(Ordering::SeqCst);
    if open != 0 {
        // SAFETY: an asynchronous request to a window that may already be gone is harmless.
        unsafe { apply(HWND(open as *mut _), place) };
    }
}

unsafe fn apply(window: HWND, place: Option<Place>) {
    // SAFETY: asynchronous, so the caller never waits for the player's thread.
    unsafe {
        let _ = match place {
            Some((left, top, width, height)) if width > 0 && height > 0 => SetWindowPos(
                window,
                Some(HWND_TOP),
                left,
                top,
                width,
                height,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ),
            _ => SetWindowPos(
                window,
                None,
                0,
                0,
                0,
                0,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_HIDEWINDOW,
            ),
        };
    }
}

/// Starts playing `path` in a child of the window `parent`; the picture appears where [`place`] says.
/// Returns at once; `on_error` is called (from the player's thread) if the file cannot be played.
pub fn play(path: PathBuf, parent: Option<isize>, on_error: impl FnOnce(String) + Send + 'static) {
    stop();
    let spawned = std::thread::Builder::new().name("bolt-player".into()).spawn(move || {
        ACTIVE.store(true, Ordering::SeqCst);
        let _playing = Playing;
        let attrs = std::fs::metadata(&path).map(|meta| meta.file_attributes());
        match attrs {
            Err(_) => return on_error("Can\u{2019}t read this file".into()),
            Ok(attrs) if attrs & RECALL_FLAGS != 0 => return on_error("Online-only file: download it first".into()),
            Ok(_) => {}
        }
        // SAFETY: COM, the window and the player are created, used and destroyed on this thread only.
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if let Err(error) = run(&path, parent, Box::new(on_error)) {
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
unsafe fn run(path: &std::path::Path, parent: Option<isize>, on_error: OnError) -> Result<(), Box<dyn FnOnce()>> {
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
        let Some(parent) = parent
            .map(|parent| HWND(parent as *mut _))
            .filter(|parent| IsWindow(Some(*parent)).as_bool())
        else {
            return Err(fail(on_error));
        };
        // Hidden and tiny until the app says where the preview panel is.
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RustyFilesPlayer"),
            w!(""),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(parent),
            None,
            Some(module.into()),
            None,
        ) else {
            return Err(fail(on_error));
        };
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
        let _ = player.SetVolume(audible());
        POSITION_MS.store(0, Ordering::Relaxed);
        DURATION_MS.store(0, Ordering::Relaxed);
        PAUSED.store(false, Ordering::Relaxed);
        SetTimer(Some(window), TICK_TIMER, TICK_MS, None);
        SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(Box::new(player)) as isize);
        CURRENT.store(window.0 as isize, Ordering::SeqCst);
        apply(window, WANTED.lock().ok().and_then(|wanted| *wanted));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
