// Release builds are a GUI app with no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod file_ops;
mod icons;
mod memory;
mod perf;
mod platform;
mod resident;
mod search;
mod tab;
mod theme;
mod ui;
mod workspace;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use std::path::PathBuf;
use workspace::Workspace;

/// The name people see: window title, tray and messages.
pub const APP_NAME: &str = "Rusty Files";

fn main() {
    perf::mark_main_start();
    // Optional arguments: the folder to open, and `--tray` to start hidden in the
    // tray (used when starting with Windows, so the first open is instant).
    let tray = std::env::args_os().skip(1).any(|a| a == "--tray");
    let start: Option<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).find(|p| p.is_absolute());

    // A second launch only wakes the resident instance (benchmarks run standalone).
    if !perf::enabled() && resident::hand_off_to_running_instance(start.as_ref()) {
        return;
    }

    perf::mark("before_application");
    let app = gpui_kit::application();
    perf::mark("application_created");
    app.with_assets(icons::Assets).run(move |cx| {
        perf::mark("run_callback");
        gpui_kit::init(cx);
        perf::mark("kit_init");
        workspace::bind_keys(cx);

        // Yesterday's copies of files opened from inside archives, off the UI thread.
        let _ = std::thread::Builder::new().name("unpack-clean".into()).spawn(|| {
            bolt_core::zip::clean_unpacked(&bolt_core::zip::unpack_root(), theme::UNPACKED_KEPT);
        });
        open_app_window(start, None, !tray, cx);
        perf::mark("open_window_returned");
        if !tray {
            cx.activate(true);
        }
    });
}

/// Opens a window. The first one is the resident window: it owns the tray icon and the hotkey and
/// hides instead of closing. One opened `beside` another window (its screen and bounds) is an ordinary
/// window that closes, and it appears on that same screen, a little down and right of it.
pub fn open_app_window(start: Option<PathBuf>, beside: Option<(DisplayId, Bounds<Pixels>)>, show: bool, cx: &mut App) {
    let secondary = beside.is_some();
    let wanted = size(theme::WINDOW_WIDTH, theme::WINDOW_HEIGHT);
    let (display, bounds) = match beside {
        Some((display, from)) => {
            let origin = from.origin + point(theme::WINDOW_CASCADE, theme::WINDOW_CASCADE);
            (Some(display), Bounds::new(origin, wanted))
        }
        None => (None, Bounds::centered(None, wanted, cx)),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(theme::WINDOW_MIN_WIDTH, theme::WINDOW_MIN_HEIGHT)),
        window_background: theme::window_background(),
        show,
        focus: show,
        display_id: display,
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        perf::mark("window_created");
        window.set_window_title(APP_NAME);
        cx.new(|cx| Workspace::new(start, secondary, window, cx))
    })
    .detach_and_log_err(cx);
}
