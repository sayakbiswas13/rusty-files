//! Ctrl+K command palette: actions, pinned folders and every indexed file.

use crate::file_ops::OpMsg;
use crate::icons;
use crate::search::{Hit, IndexStatus};
use crate::tab::ViewMode;
use crate::theme::{self, Theme};
use crate::workspace::{CONTEXT_PALETTE, MenuDown, MenuUp, Workspace};
use bolt_core::format::thousands;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub enum PaletteAction {
    NewFolder,
    NewTab,
    NewWindow,
    FitColumns,
    TogglePreview,
    ToggleSidebar,
    ViewList,
    ViewGrid,
    ViewColumns,
    ViewCompact,
    ViewTiles,
    ViewContent,
    ViewGallery,
    MapDrive,
    DisconnectDrive,
    Refresh,
    PinCurrent,
    FolderSizes,
    ToggleDual,
    Settings,
}

const ACTIONS: [(PaletteAction, &str, &str, &str); 20] = [
    (PaletteAction::Settings, icons::SETTINGS, "Settings", "Ctrl+,"),
    (
        PaletteAction::ViewColumns,
        icons::VIEW_COLUMNS,
        "Show as columns",
        "Ctrl+Shift+3",
    ),
    (
        PaletteAction::ToggleDual,
        icons::DUAL,
        "Toggle dual pane",
        "Ctrl+Shift+S",
    ),
    (PaletteAction::FolderSizes, icons::SIZES, "Calculate folder sizes", ""),
    (
        PaletteAction::NewFolder,
        icons::NEW_FOLDER,
        "New folder",
        "Ctrl+Shift+N",
    ),
    (PaletteAction::NewTab, icons::PLUS, "New tab", "Ctrl+T"),
    (PaletteAction::NewWindow, icons::WINDOW, "New window", "Ctrl+N"),
    (
        PaletteAction::FitColumns,
        icons::VIEW_COLUMNS,
        "Fit all columns",
        "Ctrl+Plus",
    ),
    (
        PaletteAction::TogglePreview,
        icons::PREVIEW,
        "Toggle preview panel",
        "Alt+P",
    ),
    (PaletteAction::ToggleSidebar, icons::SIDEBAR, "Toggle sidebar", "Ctrl+B"),
    (
        PaletteAction::ViewList,
        icons::VIEW_LIST,
        "Show as details",
        "Ctrl+Shift+6",
    ),
    (
        PaletteAction::ViewGrid,
        icons::VIEW_GRID,
        "Show as icons",
        "Ctrl+Shift+2",
    ),
    (
        PaletteAction::ViewCompact,
        icons::VIEW_COMPACT,
        "Show as names only",
        "Ctrl+Shift+5",
    ),
    (
        PaletteAction::ViewTiles,
        icons::VIEW_TILES,
        "Show as tiles",
        "Ctrl+Shift+7",
    ),
    (
        PaletteAction::ViewContent,
        icons::VIEW_CONTENT,
        "Show as content",
        "Ctrl+Shift+8",
    ),
    (PaletteAction::ViewGallery, icons::VIEW_GALLERY, "Show as gallery", ""),
    (PaletteAction::MapDrive, icons::NETWORK, "Map network drive\u{2026}", ""),
    (
        PaletteAction::DisconnectDrive,
        icons::UNPLUG,
        "Disconnect network drive\u{2026}",
        "",
    ),
    (PaletteAction::Refresh, icons::REFRESH, "Refresh", "F5"),
    (
        PaletteAction::PinCurrent,
        icons::PIN,
        "Pin this folder to the sidebar",
        "",
    ),
];

#[derive(Clone)]
pub enum PaletteTarget {
    Action(PaletteAction),
    Folder(PathBuf),
    File(PathBuf),
    /// A past search: choosing it types it again.
    Query(String),
    /// Keep the search being typed, or stop keeping it.
    SaveQuery(String),
}

#[derive(Clone)]
pub struct PaletteItem {
    pub glyph: &'static str,
    pub title: SharedString,
    pub detail: SharedString,
    pub target: PaletteTarget,
}

#[derive(Default)]
pub struct PaletteState {
    /// Actions and pinned folders that match, then files from the index.
    pub items: Vec<PaletteItem>,
    /// How many of `items` came from the app itself rather than the index.
    pub own: usize,
    pub active: usize,
    pub generation: u64,
    pub query: String,
    /// Matches in the index, and how long the last search took.
    pub found: Option<(u64, Duration)>,
    /// Searching inside files: still running, and whether a limit cut it short.
    pub content: Option<ContentState>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ContentState {
    Running,
    Done { stopped_early: bool },
}

impl Workspace {
    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(window, cx);
        // The index is only built once someone wants to search.
        let drives = self
            .drives
            .iter()
            .filter(|d| d.kind == bolt_core::places::DriveKind::Fixed);
        self.search
            .start(drives.map(|d| d.root.clone()).collect(), theme::INDEX_REFRESH);
        self.palette = Some(PaletteState::default());
        self.palette_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.palette_query(String::new(), cx);
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.content_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            self.focus_list(window, cx);
            cx.notify();
        }
    }

    /// Rebuilds the app's own matches at once and asks the index thread for files.
    pub(crate) fn palette_query(&mut self, text: String, cx: &mut Context<Self>) {
        let needle = text.trim().to_lowercase();
        // Whatever was being searched inside files is no longer wanted.
        self.content_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(phrase) = needle.strip_prefix(theme::ANYWHERE_PREFIX) {
            // Documents, Desktop, Downloads, Pictures, Music, Videos: wherever Windows keeps them.
            let roots = self
                .known_places
                .iter()
                .filter(|place| {
                    !matches!(
                        place.kind,
                        bolt_core::places::PlaceKind::Home | bolt_core::places::PlaceKind::Folder
                    )
                })
                .map(|place| place.path.clone())
                .collect();
            return self.content_query(needle.clone(), phrase.trim().to_string(), roots, cx);
        }
        if let Some(phrase) = needle.strip_prefix(theme::CONTENT_PREFIX) {
            let roots = vec![self.tab().path.clone()];
            return self.content_query(needle.clone(), phrase.trim().to_string(), roots, cx);
        }
        if let Some(palette) = self.palette.as_mut().filter(|p| p.content.is_some()) {
            // Leaving a search inside files: its results are not name matches.
            palette.content = None;
            palette.items.clear();
            palette.own = 0;
        }
        let mut items: Vec<PaletteItem> = Vec::new();
        if needle.is_empty() {
            for kept in &self.saved_searches {
                items.push(PaletteItem {
                    glyph: icons::STAR,
                    title: kept.clone().into(),
                    detail: "Saved search".into(),
                    target: PaletteTarget::Query(kept.clone()),
                });
            }
            let fresh = self
                .search_history
                .iter()
                .filter(|past| !self.saved_searches.contains(past));
            for past in fresh.take(theme::SEARCH_HISTORY_SHOWN) {
                items.push(PaletteItem {
                    glyph: icons::RECENT,
                    title: past.clone().into(),
                    detail: "Recent search".into(),
                    target: PaletteTarget::Query(past.clone()),
                });
            }
        }
        for place in self.places.iter().filter(|p| p.name.to_lowercase().contains(&needle)) {
            items.push(PaletteItem {
                glyph: icons::FOLDER,
                title: place.name.clone().into(),
                detail: place.path.display().to_string().into(),
                target: PaletteTarget::Folder(place.path.clone()),
            });
        }
        for (action, glyph, title, keys) in ACTIONS.iter().filter(|a| a.2.to_lowercase().contains(&needle)) {
            items.push(PaletteItem {
                glyph,
                title: (*title).into(),
                detail: (*keys).into(),
                target: PaletteTarget::Action(*action),
            });
        }
        self.search_generation += 1;
        let generation = self.search_generation;
        if !needle.is_empty() {
            self.search.query(needle.clone(), generation, theme::PALETTE_LIMIT);
        }
        if let Some(palette) = self.palette.as_mut() {
            // Keep the previous files on screen until the new ones arrive: no flicker while typing.
            let files: Vec<PaletteItem> = if needle.is_empty() {
                Vec::new()
            } else {
                palette.items.split_off(palette.own)
            };
            palette.own = items.len();
            items.extend(
                files
                    .into_iter()
                    .filter(|file| !matches!(file.target, PaletteTarget::SaveQuery(_))),
            );
            if !needle.is_empty() {
                items.push(save_item(&needle, self.saved_searches.contains(&needle)));
            }
            palette.items = items;
            palette.active = 0;
            palette.generation = generation;
            palette.query = needle;
            if palette.query.is_empty() {
                palette.found = None;
            }
        }
        self.palette_scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// `content:words` looks inside the files of the current folder and its subfolders.
    /// `anywhere:words` does the same through the user's personal folders.
    fn content_query(&mut self, query: String, phrase: String, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.search_generation += 1;
        let generation = self.search_generation;
        let wanted = phrase.chars().count() >= theme::CONTENT_MIN_CHARS;
        if let Some(palette) = self.palette.as_mut() {
            palette.items.clear();
            palette.own = 0;
            palette.active = 0;
            palette.generation = generation;
            palette.query = query;
            palette.found = None;
            palette.content = wanted.then_some(ContentState::Running);
        }
        self.palette_scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
        if !wanted {
            return;
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.content_cancel = cancel.clone();
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let limits = bolt_core::content::Limits {
                    max_file_bytes: theme::CONTENT_MAX_FILE_BYTES,
                    max_hits: theme::CONTENT_MAX_HITS,
                    max_files: theme::CONTENT_MAX_FILES,
                    snippet_chars: theme::CONTENT_SNIPPET_CHARS,
                    max_document_bytes: theme::CONTENT_MAX_DOCUMENT_BYTES,
                    document_chars: theme::CONTENT_DOCUMENT_CHARS,
                };
                let started = std::time::Instant::now();
                let mut hits = Vec::new();
                let mut sent = std::time::Instant::now();
                let mut summary = bolt_core::content::Summary::default();
                for root in &roots {
                    let part = bolt_core::content::search(root, &phrase, limits, &cancel, |hit| {
                        hits.push(hit);
                        if sent.elapsed() >= theme::CONTENT_BATCH {
                            sent = std::time::Instant::now();
                            let _ = tx.send_blocking(OpMsg::ContentHits {
                                generation,
                                hits: hits.clone(),
                                summary: None,
                                took: started.elapsed(),
                            });
                        }
                    });
                    summary.stopped_early |= part.stopped_early;
                    if hits.len() >= limits.max_hits {
                        summary.stopped_early = true;
                        break;
                    }
                }
                if !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = tx.send_blocking(OpMsg::ContentHits {
                        generation,
                        hits,
                        summary: Some(summary),
                        took: started.elapsed(),
                    });
                }
            })
            .detach();
    }

    pub(crate) fn on_content_hits(
        &mut self,
        generation: u64,
        hits: Vec<bolt_core::content::ContentHit>,
        summary: Option<bolt_core::content::Summary>,
        took: Duration,
        cx: &mut Context<Self>,
    ) {
        let root = self.tab().path.clone();
        let Some(palette) = self.palette.as_mut().filter(|p| p.generation == generation) else {
            return; // An answer to an older question.
        };
        palette.found = Some((hits.len() as u64, took));
        palette.items = hits
            .into_iter()
            .map(|hit| {
                let name = hit
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                // Where under the searched folder, then the matching line.
                let folder = hit
                    .path
                    .parent()
                    // Under the folder shown: the part below it. Anywhere else: the whole folder.
                    .map(|parent| parent.strip_prefix(&root).unwrap_or(parent))
                    .map(|rest| rest.display().to_string())
                    .filter(|rest| !rest.is_empty());
                let detail = match folder {
                    Some(folder) => format!("{folder}  \u{00B7}  line {}: {}", hit.line, hit.text),
                    None => format!("line {}: {}", hit.line, hit.text),
                };
                PaletteItem {
                    glyph: icons::for_extension(&ext_of(&name)),
                    title: name.into(),
                    detail: detail.into(),
                    target: PaletteTarget::File(hit.path),
                }
            })
            .collect();
        palette.own = 0;
        palette.active = palette.active.min(palette.items.len().saturating_sub(1));
        if let Some(summary) = summary {
            palette.content = Some(ContentState::Done {
                stopped_early: summary.stopped_early,
            });
        }
        cx.notify();
    }

    pub(crate) fn on_search_results(
        &mut self,
        generation: u64,
        hits: Vec<Hit>,
        total: u64,
        took: Duration,
        cx: &mut Context<Self>,
    ) {
        let Some(palette) = self.palette.as_mut().filter(|p| p.generation == generation) else {
            return; // An answer to an older question.
        };
        palette.items.truncate(palette.own);
        palette.items.extend(hits.into_iter().map(|hit| PaletteItem {
            glyph: if hit.is_dir {
                icons::FOLDER
            } else {
                icons::for_extension(&ext_of(&hit.name))
            },
            title: hit.name.into(),
            detail: hit.parent.into(),
            target: if hit.is_dir {
                PaletteTarget::Folder(hit.path)
            } else {
                PaletteTarget::File(hit.path)
            },
        }));
        // Last, so Enter on a fresh search opens the best match rather than saving.
        let query = palette.query.clone();
        palette
            .items
            .push(save_item(&query, self.saved_searches.contains(&query)));
        palette.active = palette.active.min(palette.items.len().saturating_sub(1));
        palette.found = Some((total, took));
        cx.notify();
    }

    pub(crate) fn move_palette(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(palette) = self.palette.as_mut().filter(|p| !p.items.is_empty()) {
            let last = palette.items.len() as isize - 1;
            palette.active = (palette.active as isize + delta).clamp(0, last) as usize;
            self.palette_scroll
                .scroll_to_item(palette.active, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Runs the highlighted item. `reveal` shows a file in its folder instead of opening it.
    pub(crate) fn run_palette(&mut self, ix: Option<usize>, reveal: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = self.palette.as_ref() else { return };
        let Some(item) = palette.items.get(ix.unwrap_or(palette.active)).cloned() else {
            return;
        };
        if let PaletteTarget::SaveQuery(query) = &item.target {
            // The palette stays open: only the entry's wording changes.
            let query = query.clone();
            self.toggle_saved_search(&query, cx);
            return self.palette_query(query, cx);
        }
        if let PaletteTarget::Query(past) = &item.target {
            let past = past.clone();
            self.palette_input
                .update(cx, |input, cx| input.set_value(past.clone(), window, cx));
            return self.palette_query(past, cx);
        }
        // A search that found what was wanted is worth offering again.
        if matches!(item.target, PaletteTarget::File(_) | PaletteTarget::Folder(_)) {
            let query = palette.query.clone();
            self.remember_search(&query, cx);
        }
        self.close_palette(window, cx);
        match item.target {
            PaletteTarget::Query(_) | PaletteTarget::SaveQuery(_) => {}
            PaletteTarget::Folder(path) => self.navigate(path, window, cx),
            PaletteTarget::File(path) if reveal => self.reveal_path(path, window, cx),
            PaletteTarget::File(path) => self.open_file(path),
            PaletteTarget::Action(action) => match action {
                PaletteAction::NewFolder => self.new_folder(window, cx),
                PaletteAction::FitColumns => self.fit_all_columns(cx),
                PaletteAction::NewWindow => {
                    let path = self.tab().path.clone();
                    self.new_window(path, window, cx);
                }
                PaletteAction::NewTab => self.new_tab(window, cx),
                PaletteAction::TogglePreview => self.toggle_preview(cx),
                PaletteAction::ToggleSidebar => self.toggle_sidebar(cx),
                PaletteAction::ViewList => self.set_view_mode(ViewMode::List, cx),
                PaletteAction::ViewGrid => self.set_view_mode(ViewMode::Grid, cx),
                PaletteAction::ViewColumns => self.set_view_mode(ViewMode::Columns, cx),
                PaletteAction::ViewCompact => self.set_view_mode(ViewMode::Compact, cx),
                PaletteAction::ViewTiles => self.set_view_mode(ViewMode::Tiles, cx),
                PaletteAction::ViewContent => self.set_view_mode(ViewMode::Content, cx),
                PaletteAction::ViewGallery => self.set_view_mode(ViewMode::Gallery, cx),
                PaletteAction::MapDrive => self.network_drive(false),
                PaletteAction::DisconnectDrive => self.network_drive(true),
                PaletteAction::Refresh => self.refresh(window, cx),
                PaletteAction::Settings => self.toggle_settings(window, cx),
                PaletteAction::ToggleDual => self.toggle_dual(window, cx),
                PaletteAction::FolderSizes => self.calculate_folder_sizes(cx),
                PaletteAction::PinCurrent => {
                    let path = self.tab().path.clone();
                    self.pin(path, None, cx);
                }
            },
        }
    }

    fn palette_status(&self) -> String {
        if let Some(palette) = self.palette.as_ref()
            && let Some(state) = palette.content
        {
            let files = palette.found.map_or(0, |(files, _)| files);
            let folder = if palette.query.starts_with(theme::ANYWHERE_PREFIX) {
                "your personal folders".to_string()
            } else {
                bolt_core::path::display_name(&self.tab().path).to_string()
            };
            return match state {
                ContentState::Running => {
                    format!("Searching inside files in {folder}\u{2026}  {} found", thousands(files))
                }
                ContentState::Done { stopped_early: true } => {
                    format!(
                        "First {} files with a match in {folder}; there may be more",
                        thousands(files)
                    )
                }
                ContentState::Done { stopped_early: false } => {
                    format!("{} files with a match in {folder}", thousands(files))
                }
            };
        }
        let index = match &self.index_status {
            IndexStatus::Idle => "Index not loaded".to_string(),
            IndexStatus::Building { files: 0 } => "Indexing your drives\u{2026}".to_string(),
            IndexStatus::Building { files } => format!("{} items indexed, refreshing\u{2026}", thousands(*files)),
            IndexStatus::Ready { files } => format!("{} items indexed", thousands(*files)),
        };
        match self.palette.as_ref().and_then(|p| p.found) {
            Some((total, took)) => {
                format!(
                    "{} matches in {:.1} ms  \u{00B7}  {index}",
                    thousands(total),
                    took.as_secs_f64() * 1000.
                )
            }
            None => index,
        }
    }

    pub(crate) fn render_palette(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = self.palette.as_ref()?;
        let count = palette.items.len();
        let rows = count.min(theme::PALETTE_ROWS);
        let theme_for_rows = t.clone();
        let card = div()
            .id("palette")
            .key_context(CONTEXT_PALETTE)
            .occlude()
            .w(theme::PALETTE_WIDTH)
            .max_w(relative(0.9))
            .flex()
            .flex_col()
            .rounded(theme::RADIUS)
            .bg(t.elevated)
            .border(theme::BORDER)
            .border_color(t.border_strong)
            .shadow(t.elevation())
            .role(Role::Dialog)
            .aria_label("Search and commands")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &MenuUp, _, cx| this.move_palette(-1, cx)))
            .on_action(cx.listener(|this, _: &MenuDown, _, cx| this.move_palette(1, cx)))
            .child(
                div().p(theme::S2).child(
                    Input::new(&self.palette_input)
                        .prefix(super::icon(icons::SEARCH, t.text_secondary))
                        .aria_label("Search files, folders and commands"),
                ),
            )
            .when(count > 0, |el| {
                el.child(
                    div()
                        .h(theme::ROW_HEIGHT * rows as f32)
                        .border_t(theme::BORDER)
                        .border_color(t.border)
                        .relative()
                        .overflow_hidden()
                        .child(self.glide_layer(super::glide::PALETTE, t.accent_soft, theme::RADIUS_INNER, t))
                        .child(
                            uniform_list(
                                "palette-rows",
                                count,
                                cx.processor(move |this, range: Range<usize>, _window, cx| {
                                    this.render_palette_rows(range, &theme_for_rows, cx)
                                }),
                            )
                            .track_scroll(&self.palette_scroll)
                            .size_full(),
                        ),
                )
            })
            .when(count == 0, |el| {
                el.child(
                    div()
                        .px(theme::S4)
                        .py(theme::S6)
                        .border_t(theme::BORDER)
                        .border_color(t.border)
                        .text_color(t.text_secondary)
                        .child(match palette.content {
                            Some(ContentState::Running) => "Searching inside files\u{2026}".to_string(),
                            None if palette.query == theme::CONTENT_PREFIX.trim_end_matches(':') => String::new(),
                            _ if palette
                                .query
                                .trim_start_matches(theme::CONTENT_PREFIX)
                                .trim_start_matches(theme::ANYWHERE_PREFIX)
                                .trim()
                                .is_empty() =>
                            {
                                "Type words after content: to look inside the files of this folder.".to_string()
                            }
                            _ => format!("Nothing matches \u{201C}{}\u{201D}.", palette.query),
                        }),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(theme::S3)
                    .py(theme::S2)
                    .border_t(theme::BORDER)
                    .border_color(t.border)
                    .text_size(theme::TEXT_CAPTION)
                    .text_color(t.text_secondary)
                    .child(self.palette_status())
                    .child("Enter to open  \u{00B7}  Ctrl+Enter to show in folder  \u{00B7}  Esc to close"),
            )
            .child(
                div()
                    .px(theme::S3)
                    .pb(theme::S2)
                    .text_size(theme::TEXT_CAPTION)
                    .text_color(t.text_secondary)
                    .child("Narrow with ext:pdf  kind:folder  size:>10mb  date:week  \u{00B7}  content:words looks inside files here, anywhere:words in your personal folders"),
            );
        let scrim = div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(theme::PALETTE_TOP)
            .bg(t.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
            )
            .child(super::pop_in("palette-pop", card, t));
        Some(super::fade_in("palette-fade", scrim, t))
    }

    fn render_palette_rows(&self, range: Range<usize>, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(palette) = self.palette.as_ref() else {
            return Vec::new();
        };
        let mut rows = Vec::with_capacity(range.len());
        for ix in range {
            let Some(item) = palette.items.get(ix) else { continue };
            let active = ix == palette.active;
            let folder = matches!(item.target, PaletteTarget::Folder(_));
            let hover = t.hover;
            rows.push(
                div()
                    .id(ix)
                    .h(theme::ROW_HEIGHT)
                    .px(theme::S1)
                    .child(
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .px(theme::S3)
                            .rounded(theme::RADIUS_INNER)
                            // The active row's highlight is shared and glides between rows.
                            .child(self.glides.probe(super::glide::PALETTE, ix))
                            .when(!active, |el| el.hover(move |s| s.bg(hover)))
                            .child(super::icon(
                                item.glyph,
                                if folder { t.folder } else { t.text_secondary },
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.6))
                                    .truncate()
                                    .child(item.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(theme::TEXT_SMALL)
                                    .text_color(t.text_secondary)
                                    .child(item.detail.clone()),
                            ),
                    )
                    .role(Role::ListItem)
                    .aria_label(item.title.clone())
                    .aria_selected(active)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let reveal = window.modifiers().control;
                        this.run_palette(Some(ix), reveal, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        rows
    }
}

fn ext_of(name: &str) -> Vec<u16> {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.encode_utf16().collect(),
        _ => Vec::new(),
    }
}

/// The entry that keeps the search being typed, or stops keeping it.
fn save_item(query: &str, saved: bool) -> PaletteItem {
    PaletteItem {
        glyph: icons::STAR,
        title: if saved {
            "Remove this saved search"
        } else {
            "Save this search"
        }
        .into(),
        detail: query.to_string().into(),
        target: PaletteTarget::SaveQuery(query.to_string()),
    }
}
