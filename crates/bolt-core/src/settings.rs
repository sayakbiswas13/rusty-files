//! Saved preferences and the last session (open tabs), as small text files in
//! the config folder. A missing or damaged file gives the defaults.

use std::path::{Path, PathBuf};

/// How many columns the details list has besides the name.
pub const COLUMNS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub show_hidden: bool,
    /// Reopen the tabs from last time (also what brings them back after a crash).
    pub restore_tabs: bool,
    pub sidebar_open: bool,
    pub preview_open: bool,
    /// "list", "grid" or "columns": the view new tabs start in.
    pub view: String,
    /// Colour theme by name; "system" follows Windows. The app falls back to that for names it doesn't know.
    pub theme: String,
    /// Size of grid icons, in percent of the normal size.
    pub icon_size: u32,
    /// Show `.txt` and the like after file names.
    pub show_extensions: bool,
    /// Widths of the list's columns (Date modified, Type, Size, Date created, Attributes) in pixels;
    /// 0 means the default.
    pub columns: [u32; COLUMNS],
    /// Whether the Date, Type and Size columns are wanted at all.
    pub columns_shown: [bool; COLUMNS],
    /// One click opens an item, as on the web.
    pub single_click: bool,
    /// Shorter list rows.
    pub compact: bool,
    /// When the tabs from last time are not reopened: start on the Home page (else the user folder).
    pub start_home: bool,
    /// A new tab opens the Home page (else the folder of the tab it was opened from).
    pub new_tab_home: bool,
    /// Closing the main window hides it to the tray (else the app quits).
    pub tray_on_close: bool,
    pub status_bar: bool,
    /// The window's title (taskbar, Alt+Tab) is the folder's full path, not just its name.
    pub full_path_title: bool,
    /// A box at the start of each row of the details list; clicking it adds or removes the item.
    pub check_boxes: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_hidden: false,
            restore_tabs: true,
            sidebar_open: true,
            preview_open: false,
            view: "list".into(),
            theme: "system".into(),
            icon_size: 100,
            show_extensions: true,
            columns: [0; COLUMNS],
            columns_shown: [
                true, true, true, false, false, false, false, false, false, false, false, false,
            ],
            single_click: false,
            compact: false,
            start_home: true,
            new_tab_home: true,
            tray_on_close: true,
            status_bar: true,
            full_path_title: false,
            check_boxes: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
}

pub fn settings_file() -> Option<PathBuf> {
    Some(crate::pins::config_dir()?.join("settings.txt"))
}

pub fn session_file() -> Option<PathBuf> {
    Some(crate::pins::config_dir()?.join("session.txt"))
}

/// A named file in the config folder, for small lists the app keeps.
pub fn config_file(name: &str) -> Option<PathBuf> {
    Some(crate::pins::config_dir()?.join(name))
}

/// The non-empty lines of a file; nothing if it is missing.
pub fn load_lines(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .map(|text| {
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_lines(file: &Path, lines: &[String]) -> std::io::Result<()> {
    write_atomically(file, &(lines.join("\n") + "\n"))
}

fn write_atomically(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = file.with_extension("tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, file)
}

pub fn load(file: &Path) -> Settings {
    let mut settings = Settings::default();
    let Ok(text) = std::fs::read_to_string(file) else {
        return settings;
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let on = value.trim() == "true";
        match key.trim() {
            "show_hidden" => settings.show_hidden = on,
            "restore_tabs" => settings.restore_tabs = on,
            "sidebar_open" => settings.sidebar_open = on,
            "preview_open" => settings.preview_open = on,
            "show_extensions" => settings.show_extensions = on,
            "single_click" => settings.single_click = on,
            "compact" => settings.compact = on,
            "start_home" => settings.start_home = on,
            "new_tab_home" => settings.new_tab_home = on,
            "tray_on_close" => settings.tray_on_close = on,
            "status_bar" => settings.status_bar = on,
            "full_path_title" => settings.full_path_title = on,
            "check_boxes" => settings.check_boxes = on,
            "columns_shown" => {
                // Files saved before a column existed simply have fewer values.
                for (slot, shown) in settings.columns_shown.iter_mut().zip(value.split(',')) {
                    *slot = shown.trim() == "true";
                }
            }
            "columns" => {
                for (slot, width) in settings.columns.iter_mut().zip(value.split(',')) {
                    *slot = width.trim().parse::<u32>().unwrap_or(0).min(600);
                }
            }
            "icon_size" => {
                if let Ok(size) = value.trim().parse::<u32>() {
                    settings.icon_size = size.clamp(50, 300);
                }
            }
            "view"
                if matches!(
                    value.trim(),
                    "list" | "grid" | "columns" | "compact" | "tiles" | "content" | "gallery"
                ) =>
            {
                settings.view = value.trim().into()
            }
            "theme" if !value.trim().is_empty() && value.trim().chars().all(|c| c.is_ascii_lowercase()) => {
                settings.theme = value.trim().into()
            }
            _ => {} // Unknown keys are ignored so older builds can read newer files.
        }
    }
    settings
}

pub fn save(file: &Path, s: &Settings) -> std::io::Result<()> {
    let text = format!(
        "show_hidden={}\nrestore_tabs={}\nsidebar_open={}\npreview_open={}\nview={}\ntheme={}\nicon_size={}\nshow_extensions={}\ncolumns={}\ncolumns_shown={}\nsingle_click={}\ncompact={}\nstart_home={}\nnew_tab_home={}\ntray_on_close={}\nstatus_bar={}\nfull_path_title={}\ncheck_boxes={}\n",
        s.show_hidden,
        s.restore_tabs,
        s.sidebar_open,
        s.preview_open,
        s.view,
        s.theme,
        s.icon_size,
        s.show_extensions,
        s.columns.map(|w| w.to_string()).join(","),
        s.columns_shown.map(|on| on.to_string()).join(","),
        s.single_click,
        s.compact,
        s.start_home,
        s.new_tab_home,
        s.tray_on_close,
        s.status_bar,
        s.full_path_title,
        s.check_boxes
    );
    write_atomically(file, &text)
}

/// First line: the active tab's number. Then one absolute folder path per line.
pub fn load_session(file: &Path) -> Session {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Session::default();
    };
    let mut lines = text.lines();
    let active = lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
    let tabs: Vec<PathBuf> = lines
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .collect();
    Session {
        active: active.min(tabs.len().saturating_sub(1)),
        tabs,
    }
}

pub fn save_session(file: &Path, session: &Session) -> std::io::Result<()> {
    let mut text = format!("{}\n", session.active);
    for tab in &session.tabs {
        text.push_str(&tab.to_string_lossy());
        text.push('\n');
    }
    write_atomically(file, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_session_round_trip_and_survive_damage() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("cfg").join("settings.txt");
        assert_eq!(load(&file), Settings::default());
        let wanted = Settings {
            show_hidden: true,
            restore_tabs: false,
            sidebar_open: false,
            preview_open: true,
            view: "grid".into(),
            theme: "oled".into(),
            icon_size: 180,
            show_extensions: false,
            columns: [200, 0, 90, 0, 70, 0, 110, 0, 0, 130, 0, 0],
            columns_shown: [
                true, false, true, true, false, true, false, false, true, false, false, false,
            ],
            single_click: true,
            compact: true,
            start_home: false,
            new_tab_home: false,
            tray_on_close: false,
            status_bar: false,
            full_path_title: true,
            check_boxes: true,
        };
        save(&file, &wanted).unwrap();
        assert_eq!(load(&file), wanted);
        std::fs::write(&file, "view=sideways\nnonsense\nshow_hidden=true\n\u{0}").unwrap();
        let damaged = load(&file);
        assert!(damaged.show_hidden && damaged.view == "list");

        let file = tmp.path().join("cfg").join("session.txt");
        assert_eq!(load_session(&file), Session::default());
        let session = Session {
            tabs: vec![PathBuf::from(r"C:\one"), PathBuf::from(r"D:\two three")],
            active: 1,
        };
        save_session(&file, &session).unwrap();
        assert_eq!(load_session(&file), session);
        std::fs::write(&file, "99\nrelative\\path\nC:\\ok\n").unwrap();
        assert_eq!(
            load_session(&file),
            Session {
                tabs: vec![PathBuf::from(r"C:\ok")],
                active: 0
            }
        );
    }
}
