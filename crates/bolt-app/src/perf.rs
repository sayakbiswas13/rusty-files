//! Optional timing output for benchmarks.
//!
//! Set `BOLT_PERF_OUT` to a file path and timings are appended there.
//! `BOLT_PERF_EXIT=1` quits after the measured event so scripts can loop.

use std::io::Write;
use std::sync::OnceLock;
use std::time::Instant;

static MAIN_START: OnceLock<Instant> = OnceLock::new();

pub fn mark_main_start() {
    MAIN_START.get_or_init(Instant::now);
}

pub fn ms_since_main() -> f64 {
    MAIN_START
        .get()
        .map(|t| t.elapsed().as_secs_f64() * 1000.0)
        .unwrap_or(f64::NAN)
}

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("BOLT_PERF_OUT").is_some())
}

/// Benchmark mode: a folder to navigate to once the app is warm.
pub fn warm_navigation_target() -> Option<std::path::PathBuf> {
    std::env::var_os("BOLT_PERF_NAV").map(std::path::PathBuf::from)
}

/// Benchmark mode: scroll the first big folder by itself and time the frames (`BOLT_PERF_SCROLL`).
pub fn scroll_wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| enabled() && std::env::var_os("BOLT_PERF_SCROLL").is_some())
}

pub fn exit_after_measure() -> bool {
    std::env::var_os("BOLT_PERF_EXIT").is_some()
}

static MARKS: std::sync::Mutex<Vec<(&'static str, f64)>> = std::sync::Mutex::new(Vec::new());

/// Notes how far startup has got. Costs one clock read; reported with the first frame.
pub fn mark(name: &'static str) {
    if enabled() {
        MARKS.lock().unwrap().push((name, ms_since_main()));
    }
}

/// The startup marks as `name=ms` pairs.
pub fn marks() -> String {
    MARKS
        .lock()
        .unwrap()
        .iter()
        .map(|(n, ms)| format!("{n}={ms:.1}"))
        .collect::<Vec<_>>()
        .join(" ")
}

static PENDING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Queues one line. Lines are written by a background thread, never by the UI thread.
pub fn record(line: &str) {
    if !enabled() {
        return;
    }
    PENDING.lock().unwrap().push(line.to_string());
    std::thread::spawn(flush);
}

static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn flush() {
    // One writer at a time, so the exit path waits for lines already being written.
    let _writing = WRITING.lock().unwrap();
    let lines = std::mem::take(&mut *PENDING.lock().unwrap());
    if lines.is_empty() {
        return;
    }
    if let Some(path) = std::env::var_os("BOLT_PERF_OUT")
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        for line in lines {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// Benchmark mode only: writes what is queued, then ends the process.
pub fn flush_and_exit(_cx: &mut gpui_kit::App) {
    std::thread::spawn(|| {
        flush();
        std::process::exit(0);
    });
}
