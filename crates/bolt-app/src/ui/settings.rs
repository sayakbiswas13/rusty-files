//! The settings panel (Ctrl+,) and saving of preferences and the session.

use crate::tab::ViewMode;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use bolt_core::settings::{self, Session, Settings};
use gpui_kit::prelude::*;
use gpui_kit::*;

#[derive(Clone, Copy)]
enum Toggle {
    Hidden,
    DefaultApp,
    Preview,
    Sidebar,
    Extensions,
    SingleClick,
    Compact,
    TrayOnClose,
    StatusBar,
    FullPath,
    CheckBoxes,
}

/// One of a row of choices in Settings.
#[derive(Clone, Copy)]
enum Pick {
    StartTabs,
    StartHome,
    StartFolder,
    NewTabHome,
    NewTabSame,
}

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

pub fn view_from_name(name: &str) -> ViewMode {
    match name {
        "grid" => ViewMode::Grid,
        "columns" => ViewMode::Columns,
        "compact" => ViewMode::Compact,
        "tiles" => ViewMode::Tiles,
        "content" => ViewMode::Content,
        "gallery" => ViewMode::Gallery,
        _ => ViewMode::List,
    }
}

impl Workspace {
    pub(crate) fn current_settings(&self, cx: &App) -> Settings {
        Settings {
            show_hidden: self.show_hidden,
            restore_tabs: self.restore_tabs,
            start_home: self.start_home,
            new_tab_home: self.new_tab_home,
            tray_on_close: self.tray_on_close,
            status_bar: self.status_bar,
            full_path_title: self.full_path_title,
            check_boxes: self.check_boxes,
            sidebar_open: self.sidebar_open,
            preview_open: self.preview_open,
            view: view_name(self.default_view).into(),
            theme: theme::choice(cx),
            icon_size: self.icon_size,
            show_extensions: self.show_extensions,
            columns_shown: self.cols_wanted,
            single_click: self.single_click,
            compact: self.compact,
            columns: std::array::from_fn(|ix| {
                if self.col_widths[ix] == theme::COL_DEFAULTS[ix] {
                    0
                } else {
                    f32::from(self.col_widths[ix]).round() as u32
                }
            }),
        }
    }

    /// Writes preferences on a background thread. Nothing is written until the
    /// saved ones have been read, so a slow start can't overwrite them with defaults.
    pub(crate) fn save_settings(&self, cx: &mut Context<Self>) {
        if !self.settings_loaded {
            return;
        }
        let current = self.current_settings(cx);
        cx.set_global(crate::workspace::Shared {
            from: cx.entity_id(),
            value: current.clone(),
        });
        cx.background_executor()
            .spawn(async move {
                if let Some(file) = settings::settings_file() {
                    let _ = settings::save(&file, &current);
                }
            })
            .detach();
    }

    /// Records the open tabs, so they come back next time (or after a crash).
    pub(crate) fn save_session(&self, cx: &mut Context<Self>) {
        // Only the resident window's tabs are the session; another window must not overwrite them.
        if !self.settings_loaded || self.secondary {
            return;
        }
        let session = Session {
            tabs: self.tabs.iter().map(|t| t.path.clone()).collect(),
            active: self.active,
        };
        // Where Back and Forward lead in each tab, so they still work after a restart.
        let mut history = Vec::new();
        for (ix, tab) in self.tabs.iter().enumerate() {
            for (mark, list) in [("B", &tab.back), ("F", &tab.forward)] {
                let skip = list.len().saturating_sub(theme::HISTORY_KEPT);
                history.extend(
                    list.iter()
                        .skip(skip)
                        .map(|path| format!("{ix}\t{mark}\t{}", path.display())),
                );
            }
        }
        cx.background_executor()
            .spawn(async move {
                if let Some(file) = settings::session_file() {
                    let _ = settings::save_session(&file, &session);
                }
                if let Some(file) = settings::config_file(crate::memory::HISTORY_FILE) {
                    let _ = settings::save_lines(&file, &history);
                }
            })
            .detach();
    }

    /// Applies what was read from disk at start. `explicit_start` means the app
    /// was opened on a particular folder, which wins over the saved tabs.
    pub(crate) fn apply_saved(
        &mut self,
        saved: Settings,
        session: Session,
        explicit_start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hidden_changed = self.show_hidden != saved.show_hidden;
        self.show_hidden = saved.show_hidden;
        self.restore_tabs = saved.restore_tabs;
        self.start_home = saved.start_home;
        self.new_tab_home = saved.new_tab_home;
        self.tray_on_close = saved.tray_on_close;
        self.status_bar = saved.status_bar;
        self.full_path_title = saved.full_path_title;
        self.check_boxes = saved.check_boxes;
        if !self.secondary {
            crate::resident::set_hide_on_close(self.tray_on_close);
        }
        self.sidebar_open = saved.sidebar_open;
        self.preview_open = saved.preview_open;
        self.default_view = view_from_name(&saved.view);
        self.icon_size = saved.icon_size;
        self.show_extensions = saved.show_extensions;
        self.cols_wanted = saved.columns_shown;
        // Folders already listed get the columns that are read from the files.
        for id in self.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>() {
            self.load_props(id, cx);
        }
        self.single_click = saved.single_click;
        self.compact = saved.compact;
        self.col_widths = std::array::from_fn(|ix| match saved.columns[ix] {
            0 => theme::COL_DEFAULTS[ix],
            width => px(width as f32).clamp(theme::COL_MIN, theme::COL_MAX),
        });
        if saved.theme != theme::choice(cx) {
            theme::set_choice(&saved.theme, cx);
            theme::sync(window.appearance(), cx);
        }
        self.settings_loaded = true;
        if self.restore_tabs && !explicit_start && !session.tabs.is_empty() {
            let first = self.active;
            for path in &session.tabs {
                self.open_tab(path.clone(), window, cx);
            }
            // The tab opened before the session was known gives way to the saved ones.
            self.close_tab(first, window, cx);
            for (ix, forward, path) in std::mem::take(&mut self.pending_history) {
                if let Some(tab) = self.tabs.get_mut(ix) {
                    if forward { &mut tab.forward } else { &mut tab.back }.push(path);
                }
            }
            self.activate_tab(session.active.min(self.tabs.len() - 1), window, cx);
        } else {
            for tab in &mut self.tabs {
                tab.view_mode = self.default_view;
            }
            // Opened with no folder asked for: the Home page, if that is what the app should start on.
            if !explicit_start && self.start_home && !self.secondary {
                self.show_home(cx);
            }
            if hidden_changed {
                for ix in 0..self.tabs.len() {
                    self.load(ix, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Takes up preferences another window has just changed. Which panels are open stays this window's own.
    pub(crate) fn apply_shared_settings(&mut self, shared: Settings, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_loaded {
            return;
        }
        let hidden_changed = self.show_hidden != shared.show_hidden;
        self.show_hidden = shared.show_hidden;
        self.restore_tabs = shared.restore_tabs;
        self.start_home = shared.start_home;
        self.new_tab_home = shared.new_tab_home;
        self.tray_on_close = shared.tray_on_close;
        self.status_bar = shared.status_bar;
        self.full_path_title = shared.full_path_title;
        self.check_boxes = shared.check_boxes;
        crate::resident::set_hide_on_close(self.tray_on_close);
        self.default_view = view_from_name(&shared.view);
        self.icon_size = shared.icon_size;
        self.show_extensions = shared.show_extensions;
        self.cols_wanted = shared.columns_shown;
        // Folders already listed get the columns that are read from the files.
        for id in self.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>() {
            self.load_props(id, cx);
        }
        self.single_click = shared.single_click;
        self.compact = shared.compact;
        self.col_widths = std::array::from_fn(|ix| match shared.columns[ix] {
            0 => theme::COL_DEFAULTS[ix],
            width => px(width as f32).clamp(theme::COL_MIN, theme::COL_MAX),
        });
        if hidden_changed {
            for ix in 0..self.tabs.len() {
                self.load(ix, window, cx);
            }
        }
        // The theme itself is app-wide already; this window only has to draw again.
        window.refresh();
        cx.notify();
    }

    fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        match pick {
            Pick::StartTabs => self.restore_tabs = true,
            Pick::StartHome => (self.restore_tabs, self.start_home) = (false, true),
            Pick::StartFolder => (self.restore_tabs, self.start_home) = (false, false),
            Pick::NewTabHome => self.new_tab_home = true,
            Pick::NewTabSame => self.new_tab_home = false,
        }
        self.save_settings(cx);
        cx.notify();
    }

    fn pick_theme(&mut self, name: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        theme::set_choice(name, cx);
        theme::sync(window.appearance(), cx);
        self.save_settings(cx);
        cx.notify();
    }

    /// Makes this app what Windows opens folders (and Win+E) with, or hands that
    /// back. The registry work happens on a background thread.
    fn set_default_app(&mut self, on: bool, cx: &mut Context<Self>) {
        self.is_default_app = None; // Shown as off until the change is confirmed.
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    use bolt_core::default_app as d;
                    let done = if on {
                        std::env::current_exe().and_then(|exe| d::set_default(&d::REAL, &exe))
                    } else {
                        d::clear_default(&d::REAL)
                    };
                    (done, d::is_default(&d::REAL))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.is_default_app = Some(result.1);
                crate::resident::claim_win_e(result.1);
                let text = match (result.0, result.1) {
                    (Err(error), _) => format!("Couldn\u{2019}t change the default file manager: {error}"),
                    (Ok(()), true) => {
                        "Folders now open in Rusty Files. Win+E follows after you sign out and back in.".into()
                    }
                    (Ok(()), false) => "Folders and Win+E are back with Windows File Explorer".into(),
                };
                this.set_notice(text, cx);
            });
        })
        .detach();
    }

    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        if !self.settings_open {
            self.focus_list(window, cx);
        }
        cx.notify();
    }

    fn flip(&mut self, which: Toggle, window: &mut Window, cx: &mut Context<Self>) {
        match which {
            Toggle::Hidden => return self.toggle_hidden(window, cx),
            Toggle::DefaultApp => {
                // Ignored while a change is already under way.
                if let Some(on) = self.is_default_app {
                    self.set_default_app(!on, cx);
                }
                return;
            }
            Toggle::Preview => self.preview_open = !self.preview_open,
            Toggle::Sidebar => self.sidebar_open = !self.sidebar_open,
            Toggle::Extensions => self.show_extensions = !self.show_extensions,
            Toggle::SingleClick => self.single_click = !self.single_click,
            Toggle::Compact => self.compact = !self.compact,
            Toggle::StatusBar => self.status_bar = !self.status_bar,
            Toggle::FullPath => self.full_path_title = !self.full_path_title,
            Toggle::CheckBoxes => self.check_boxes = !self.check_boxes,
            Toggle::TrayOnClose => {
                self.tray_on_close = !self.tray_on_close;
                crate::resident::set_hide_on_close(self.tray_on_close);
            }
        }
        self.save_settings(cx);
        cx.notify();
    }

    pub(crate) fn render_settings(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.settings_open {
            return None;
        }
        let row = |id: &'static str,
                   title: &'static str,
                   detail: &'static str,
                   on: bool,
                   which: Toggle,
                   cx: &mut Context<Self>| {
            let (hover, track, knob) = (
                t.hover,
                if on { t.accent } else { t.meter_track },
                if on { t.on_accent } else { t.text_secondary },
            );
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(theme::S4)
                .px(theme::S3)
                .py(theme::S2)
                .rounded(theme::RADIUS_INNER)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .role(Role::Switch)
                .aria_label(title)
                .on_click(cx.listener(move |this, _, window, cx| this.flip(which, window, cx)))
                .child(
                    div().flex_1().min_w_0().child(title).child(
                        div()
                            .text_size(theme::TEXT_SMALL)
                            .text_color(t.text_secondary)
                            .child(detail),
                    ),
                )
                .child(
                    div()
                        .w(theme::SWITCH_WIDTH)
                        .h(theme::SWITCH_HEIGHT)
                        .flex_none()
                        .flex()
                        .items_center()
                        .px(theme::SWITCH_INSET)
                        .rounded_full()
                        .bg(track)
                        .when(on, |el| el.justify_end())
                        .child(
                            div()
                                .size(theme::SWITCH_HEIGHT - theme::SWITCH_INSET * 2.)
                                .rounded_full()
                                .bg(knob),
                        ),
                )
        };
        let view = self.default_view;
        let current_theme = theme::choice(cx);
        let (hover, soft) = (t.hover, t.accent_soft);
        let view_choice = |id: &'static str, label: &'static str, mode: ViewMode, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(theme::S3)
                .py(theme::S1)
                .rounded(theme::RADIUS_INNER)
                .cursor_pointer()
                .when(view == mode, |el| el.bg(soft))
                .when(view != mode, |el| el.hover(move |s| s.bg(hover)))
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_selected(view == mode)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.default_view = mode;
                    this.set_view_mode(mode, cx);
                    this.save_settings(cx);
                }))
                .child(label)
        };
        let choice = |id: &'static str, label: &'static str, on: bool, pick: Pick, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(theme::S3)
                .py(theme::S1)
                .rounded(theme::RADIUS_INNER)
                .cursor_pointer()
                .when(on, |el| el.bg(soft))
                .when(!on, |el| el.hover(move |s| s.bg(hover)))
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_selected(on)
                .on_click(cx.listener(move |this, _, _, cx| this.pick(pick, cx)))
                .child(label)
        };
        let choices = |title: &'static str, options: Vec<Stateful<Div>>| {
            div()
                .flex()
                .items_center()
                .gap(theme::S2)
                .px(theme::S3)
                .py(theme::S2)
                .child(div().flex_1().child(title))
                .children(options)
        };
        let (tabs, home) = (self.restore_tabs, self.start_home);
        let card = div()
            .id("settings")
            .occlude()
            .w(theme::SETTINGS_WIDTH)
            .max_w(relative(0.9))
            // Taller than a small window: the sheet stays inside it and scrolls.
            .max_h(relative(0.9))
            .overflow_y_scroll()
            .p(theme::S4)
            .flex()
            .flex_col()
            .gap(theme::S1)
            .rounded(theme::RADIUS)
            .bg(t.elevated)
            .border(theme::BORDER)
            .border_color(t.border_strong)
            .shadow(t.elevation())
            .role(Role::Dialog)
            .aria_label("Settings")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(theme::S3)
                    .pb(theme::S2)
                    .text_size(theme::TEXT_TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            )
            .child(row(
                "set-hidden",
                "Show hidden files",
                "Also Ctrl+H.",
                self.show_hidden,
                Toggle::Hidden,
                cx,
            ))
            .child(row(
                "set-extensions",
                "Show file extensions",
                "Shows .txt, .png and the like after file names.",
                self.show_extensions,
                Toggle::Extensions,
                cx,
            ))
            .child(row(
                "set-compact",
                "Compact rows",
                "Shorter rows in the list, to fit more on screen.",
                self.compact,
                Toggle::Compact,
                cx,
            ))
            .child(row(
                "set-single-click",
                "Open items with one click",
                "Ctrl or Shift and a click still select.",
                self.single_click,
                Toggle::SingleClick,
                cx,
            ))
            .child(choices(
                "When the app starts",
                vec![
                    choice("set-start-tabs", "Last tabs", tabs, Pick::StartTabs, cx),
                    choice("set-start-home", "Home", !tabs && home, Pick::StartHome, cx),
                    choice("set-start-folder", "My folder", !tabs && !home, Pick::StartFolder, cx),
                ],
            ))
            .child(choices(
                "New tabs open",
                vec![
                    choice("set-newtab-home", "Home", self.new_tab_home, Pick::NewTabHome, cx),
                    choice(
                        "set-newtab-same",
                        "Current folder",
                        !self.new_tab_home,
                        Pick::NewTabSame,
                        cx,
                    ),
                ],
            ))
            .child(row(
                "set-tray",
                "Keep running when closed",
                "Closing the window hides it to the tray, so it reopens at once. Off: closing quits.",
                self.tray_on_close,
                Toggle::TrayOnClose,
                cx,
            ))
            .child(row(
                "set-status",
                "Show the status bar",
                "Item counts and the sort order, along the bottom.",
                self.status_bar,
                Toggle::StatusBar,
                cx,
            ))
            .child(row(
                "set-fullpath",
                "Full path in the window title",
                "What the taskbar and Alt+Tab show: C:\\Users\\you\\Documents, not just Documents.",
                self.full_path_title,
                Toggle::FullPath,
                cx,
            ))
            .child(row(
                "set-checks",
                "Item check boxes",
                "A box at the start of each row in the details list, to pick several items with clicks.",
                self.check_boxes,
                Toggle::CheckBoxes,
                cx,
            ))
            .child(row(
                "set-sidebar",
                "Show the sidebar",
                "Also Ctrl+B.",
                self.sidebar_open,
                Toggle::Sidebar,
                cx,
            ))
            .child(row(
                "set-preview",
                "Show the preview panel",
                "Also Alt+P.",
                self.preview_open,
                Toggle::Preview,
                cx,
            ))
            .child(row(
                "set-default",
                "Replace Windows File Explorer",
                "Open folders and Win+E in Rusty Files, and start it hidden at sign-in. Only for your account.",
                self.is_default_app == Some(true),
                Toggle::DefaultApp,
                cx,
            ))
            .child(div().px(theme::S3).pt(theme::S3).pb(theme::S1).child("Theme"))
            .child(
                div()
                    .px(theme::S2)
                    .flex()
                    .flex_wrap()
                    .gap(theme::S1)
                    .children(theme::THEMES.iter().map(|&(name, label, background, accent)| {
                        let picked = current_theme == name;
                        div()
                            .id(name)
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .px(theme::S2)
                            .py(theme::S1)
                            .rounded(theme::RADIUS_INNER)
                            .border(theme::BORDER)
                            .border_color(if picked { t.accent } else { t.transparent })
                            .cursor_pointer()
                            .when(picked, |el| el.bg(soft))
                            .when(!picked, |el| el.hover(move |s| s.bg(hover)))
                            .role(Role::RadioButton)
                            .aria_label(label)
                            .aria_selected(picked)
                            .on_click(cx.listener(move |this, _, window, cx| this.pick_theme(name, window, cx)))
                            .child(
                                div()
                                    .size(theme::ICON)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .border(theme::BORDER)
                                    .border_color(t.border_strong)
                                    .bg(theme::swatch(background))
                                    .child(div().size(theme::S2).rounded_full().bg(theme::swatch(accent))),
                            )
                            .child(div().text_size(theme::TEXT_SMALL).child(label))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .px(theme::S3)
                    .py(theme::S2)
                    .child(div().flex_1().child("Open folders as"))
                    .child(view_choice("set-view-list", "Details", ViewMode::List, cx))
                    .child(view_choice("set-view-grid", "Icons", ViewMode::Grid, cx))
                    .child(view_choice("set-view-tiles", "Tiles", ViewMode::Tiles, cx))
                    .child(view_choice("set-view-columns", "Columns", ViewMode::Columns, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .px(theme::S3)
                    .py(theme::S2)
                    .child(div().flex_1().child(format!(
                        "Recent folders ({}) and searches ({})",
                        self.recent_folders.len(),
                        self.search_history.len()
                    )))
                    .child(
                        div()
                            .id("set-clear-recent")
                            .px(theme::S3)
                            .py(theme::S1)
                            .rounded(theme::RADIUS_INNER)
                            .border(theme::BORDER)
                            .border_color(t.border_strong)
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label("Clear recent folders and searches")
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(|this, _, _, cx| this.clear_recent(cx)))
                            .child("Clear"),
                    ),
            )
            .child(
                div()
                    .px(theme::S3)
                    .pt(theme::S2)
                    .text_size(theme::TEXT_CAPTION)
                    .text_color(t.text_secondary)
                    .child("Changes are saved as you make them. Esc to close."),
            );
        let scrim = div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
            )
            .child(super::pop_in("settings-pop", card, t));
        Some(super::fade_in("settings-fade", scrim, t))
    }
}
