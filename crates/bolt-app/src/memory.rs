//! What the app remembers between runs besides settings: the view and sort
//! order chosen for each folder, and the folders visited most recently.

use crate::tab::ViewMode;
use crate::theme;
use crate::workspace::Workspace;
use bolt_core::settings;
use bolt_core::sort::{SortKey, SortSpec};
use gpui_kit::*;
use std::path::PathBuf;

const VIEWS_FILE: &str = "folder-views.txt";
const RECENT_FILE: &str = "recent-folders.txt";
const SEARCHES_FILE: &str = "search-history.txt";
const SAVED_FILE: &str = "saved-searches.txt";
pub(crate) const HISTORY_FILE: &str = "tab-history.txt";

fn view_name(mode: ViewMode) -> &'static str {
    match mode {
        ViewMode::List => "list",
        ViewMode::Grid => "grid",
        ViewMode::Columns => "columns",
        ViewMode::Compact => "compact",
        ViewMode::Tiles => "tiles",
        ViewMode::Content => "content",
        ViewMode::Gallery => "gallery",
    }
}

fn sort_name(key: SortKey) -> &'static str {
    match key {
        SortKey::Name => "name",
        SortKey::Size => "size",
        SortKey::Modified => "modified",
        SortKey::Kind => "kind",
        SortKey::Created => "created",
        SortKey::Extra(which) => EXTRA_NAMES.get(which as usize).copied().unwrap_or("name"),
    }
}

/// How a sort by one of the read columns is written in the saved file.
const EXTRA_NAMES: [&str; bolt_core::details::EXTRAS] =
    ["dimensions", "authors", "title", "album", "length", "taken", "camera"];

/// One line per folder: view, sort key, direction, path, separated by tabs.
fn parse_view(line: &str) -> Option<(PathBuf, (ViewMode, SortSpec))> {
    let mut parts = line.splitn(4, '\t');
    let view = match parts.next()? {
        "list" => ViewMode::List,
        "grid" => ViewMode::Grid,
        "columns" => ViewMode::Columns,
        "compact" => ViewMode::Compact,
        "tiles" => ViewMode::Tiles,
        "content" => ViewMode::Content,
        "gallery" => ViewMode::Gallery,
        _ => return None,
    };
    let key = match parts.next()? {
        "name" => SortKey::Name,
        "size" => SortKey::Size,
        "modified" => SortKey::Modified,
        "kind" => SortKey::Kind,
        "created" => SortKey::Created,
        other => SortKey::Extra(EXTRA_NAMES.iter().position(|name| *name == other)? as u8),
    };
    // The direction, then optionally a colon and what the folder is grouped by.
    let mut direction = parts.next()?.splitn(2, ':');
    let descending = direction.next()? == "desc";
    let group = match direction.next() {
        Some("name") => Some(SortKey::Name),
        Some("size") => Some(SortKey::Size),
        Some("modified") => Some(SortKey::Modified),
        Some("kind") => Some(SortKey::Kind),
        Some("created") => Some(SortKey::Created),
        _ => None,
    };
    let path = PathBuf::from(parts.next()?);
    path.is_absolute().then(|| {
        (
            path,
            (
                view,
                SortSpec {
                    key,
                    descending,
                    group,
                    ..SortSpec::default()
                },
            ),
        )
    })
}

/// Read on a background thread at start.
pub struct Remembered {
    views: Vec<String>,
    recent: Vec<String>,
    searches: Vec<String>,
    saved: Vec<String>,
    history: Vec<String>,
}

pub fn read() -> Remembered {
    let lines = |name| {
        settings::config_file(name)
            .map(|f| settings::load_lines(&f))
            .unwrap_or_default()
    };
    Remembered {
        views: lines(VIEWS_FILE),
        recent: lines(RECENT_FILE),
        searches: lines(SEARCHES_FILE),
        saved: lines(SAVED_FILE),
        history: lines(HISTORY_FILE),
    }
}

impl Workspace {
    pub(crate) fn restore_memory(&mut self, remembered: Remembered) {
        // Each line: tab number, B (back) or F (forward), folder. Applied when the tabs are restored.
        self.pending_history = remembered
            .history
            .iter()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let tab = parts.next()?.parse().ok()?;
                let forward = parts.next()? == "F";
                let path = PathBuf::from(parts.next()?);
                path.is_absolute().then_some((tab, forward, path))
            })
            .collect();
        self.folder_views = remembered.views.iter().filter_map(|line| parse_view(line)).collect();
        // Folders opened before the file was read stay in front.
        let mut recent = std::mem::take(&mut self.recent_folders);
        for path in remembered.recent.iter().map(PathBuf::from) {
            if path.is_absolute() && !recent.contains(&path) && recent.len() < theme::RECENT_KEPT {
                recent.push(path);
            }
        }
        self.recent_folders = recent;
        if self.saved_searches.is_empty() {
            self.saved_searches = remembered.saved;
            self.saved_searches.truncate(theme::SAVED_SEARCHES_KEPT);
        }
        if self.search_history.is_empty() {
            self.search_history = remembered.searches;
            self.search_history.truncate(theme::SEARCH_HISTORY_KEPT);
        }
    }

    /// Saves a search so the palette always offers it, or forgets it if it is saved already.
    pub(crate) fn toggle_saved_search(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        let saved = if let Some(at) = self.saved_searches.iter().position(|kept| kept == query) {
            self.saved_searches.remove(at);
            false
        } else {
            self.saved_searches.insert(0, query.to_string());
            self.saved_searches.truncate(theme::SAVED_SEARCHES_KEPT);
            true
        };
        let lines = self.saved_searches.clone();
        cx.background_executor()
            .spawn(async move {
                if let Some(file) = settings::config_file(SAVED_FILE) {
                    let _ = settings::save_lines(&file, &lines);
                }
            })
            .detach();
        self.set_notice(if saved { "Search saved" } else { "Saved search removed" }.into(), cx);
    }

    /// Notes a search that led somewhere, newest first, and saves the list.
    pub(crate) fn remember_search(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim();
        if query.is_empty() || !self.settings_loaded {
            return;
        }
        self.search_history.retain(|past| past != query);
        self.search_history.insert(0, query.to_string());
        self.search_history.truncate(theme::SEARCH_HISTORY_KEPT);
        self.save_search_history(cx);
    }

    fn save_search_history(&self, cx: &mut Context<Self>) {
        let lines = self.search_history.clone();
        cx.background_executor()
            .spawn(async move {
                if let Some(file) = settings::config_file(SEARCHES_FILE) {
                    let _ = settings::save_lines(&file, &lines);
                }
            })
            .detach();
    }

    /// The view and sort the active tab's folder is shown with are now its own.
    pub(crate) fn remember_view(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let (path, view) = (tab.path.clone(), (tab.view_mode, tab.sort));
        if self.folder_views.len() >= theme::FOLDER_VIEWS_KEPT && !self.folder_views.contains_key(&path) {
            // Full: start over rather than grow without bound.
            self.folder_views.clear();
        }
        self.folder_views.insert(path, view);
        self.save_memory(cx);
    }

    /// Forgets the recent folders, here and on disk.
    pub(crate) fn clear_recent(&mut self, cx: &mut Context<Self>) {
        self.recent_folders.clear();
        self.save_memory(cx);
        self.search_history.clear();
        self.save_search_history(cx);
        for tab in &mut self.tabs {
            tab.back.clear();
            tab.forward.clear();
        }
        self.save_session(cx);
        self.set_notice("Cleared recent folders, searches and tab history".into(), cx);
        cx.notify();
    }

    /// Called when a tab starts showing a folder.
    /// Applies the folder's remembered view and notes it as recent. Saved later, by `Workspace::settle`.
    pub(crate) fn folder_opened(&mut self, tab_ix: usize) {
        let Some(tab) = self.tabs.get_mut(tab_ix) else { return };
        if let Some((view, sort)) = self.folder_views.get(&tab.path) {
            tab.view_mode = *view;
            tab.sort = *sort;
        }
        let path = tab.path.clone();
        if self.recent_folders.first() != Some(&path) {
            self.recent_folders.retain(|recent| *recent != path);
            self.recent_folders.insert(0, path);
            self.recent_folders.truncate(theme::RECENT_KEPT);
        }
    }

    pub(crate) fn save_memory(&self, cx: &mut Context<Self>) {
        if !self.settings_loaded {
            return;
        }
        let views: Vec<String> = self
            .folder_views
            .iter()
            .map(|(path, (view, sort))| {
                format!(
                    "{}\t{}\t{}{}\t{}",
                    view_name(*view),
                    sort_name(sort.key),
                    if sort.descending { "desc" } else { "asc" },
                    sort.group.map(|key| format!(":{}", sort_name(key))).unwrap_or_default(),
                    path.display()
                )
            })
            .collect();
        let recent: Vec<String> = self.recent_folders.iter().map(|p| p.display().to_string()).collect();
        cx.set_global(crate::workspace::Shared::<crate::workspace::Memory> {
            from: cx.entity_id(),
            value: (self.folder_views.clone(), self.recent_folders.clone()),
        });
        cx.background_executor()
            .spawn(async move {
                if let Some(file) = settings::config_file(VIEWS_FILE) {
                    let _ = settings::save_lines(&file, &views);
                }
                if let Some(file) = settings::config_file(RECENT_FILE) {
                    let _ = settings::save_lines(&file, &recent);
                }
            })
            .detach();
    }
}
