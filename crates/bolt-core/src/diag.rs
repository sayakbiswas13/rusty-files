//! A small event log in the config folder (`events.log`), for the things that
//! cannot be watched from outside: requests from other programs to show a
//! folder or a file, and whether the window made it to the front.
//! Call it from background threads only.

use std::io::Write;

const LIMIT: u64 = 128 * 1024;

pub fn log(line: &str) {
    let Some(file) = crate::settings::config_file("events.log") else {
        return;
    };
    if std::fs::metadata(&file).is_ok_and(|meta| meta.len() > LIMIT) {
        let _ = std::fs::remove_file(&file); // Our own log: start over when it grows.
    }
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(out, "{seconds} {line}");
    }
}
