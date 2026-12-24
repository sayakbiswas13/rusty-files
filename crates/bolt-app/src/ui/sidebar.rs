//! Pinned folders and drives.

use super::content::DraggedRows;
use super::menu::DragPreview;
use super::{glide, icon};
use crate::icons;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use bolt_core::places::{DriveKind, PlaceKind};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::path::PathBuf;

/// A pinned folder being dragged to a new position.
pub struct DraggedPin {
    index: usize,
    label: SharedString,
}

/// What a sidebar entry opens, in the order the entries are shown.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SideTarget {
    Home,
    Folder(PathBuf),
    Network,
    Bin,
    Settings,
}

impl Workspace {
    /// Folders visited lately that are neither the current one nor pinned.
    fn sidebar_recent(&self) -> Vec<&PathBuf> {
        let current = &self.tab().path;
        self.recent_folders
            .iter()
            .filter(|path| *path != current && !self.places.iter().any(|place| place.path == **path))
            .take(theme::RECENT_SHOWN)
            .collect()
    }

    /// Every sidebar entry from top to bottom, for the keyboard.
    pub(crate) fn sidebar_targets(&self) -> Vec<SideTarget> {
        let places = self.places.iter().map(|place| match place.kind {
            PlaceKind::Home => SideTarget::Home,
            _ => SideTarget::Folder(place.path.clone()),
        });
        let drives = self.drives.iter().map(|drive| SideTarget::Folder(drive.root.clone()));
        let recent = self.sidebar_recent().into_iter().cloned().map(SideTarget::Folder);
        places
            .chain(drives)
            .chain(recent)
            .chain([SideTarget::Network, SideTarget::Bin, SideTarget::Settings])
            .collect()
    }

    /// Moves keyboard focus into the sidebar, starting on the entry for the place on screen.
    pub(crate) fn focus_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        let here = if tab.bin {
            SideTarget::Bin
        } else if tab.home {
            SideTarget::Home
        } else {
            SideTarget::Folder(tab.path.clone())
        };
        self.side_cursor = self.sidebar_targets().iter().position(|t| *t == here).unwrap_or(0);
        self.sidebar_focus.focus(window, cx);
        cx.notify();
    }

    /// Up/Down/Home/End in the sidebar: `None` jumps to an end, `Some` steps.
    pub(crate) fn side_move(&mut self, step: Option<isize>, to_end: bool, cx: &mut Context<Self>) {
        let last = self.sidebar_targets().len().saturating_sub(1);
        self.side_cursor = match step {
            Some(step) => (self.side_cursor as isize + step).clamp(0, last as isize) as usize,
            None if to_end => last,
            None => 0,
        };
        cx.notify();
    }

    /// Enter in the sidebar.
    pub(crate) fn side_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.sidebar_targets().into_iter().nth(self.side_cursor) {
            Some(SideTarget::Home) => {
                self.show_home(cx);
                self.focus_list(window, cx);
            }
            Some(SideTarget::Folder(path)) => {
                self.navigate(path, window, cx);
                self.focus_list(window, cx);
            }
            Some(SideTarget::Network) => self.browse_network(None, cx),
            Some(SideTarget::Bin) => {
                self.show_bin(cx);
                self.focus_list(window, cx);
            }
            Some(SideTarget::Settings) => self.toggle_settings(window, cx),
            None => {}
        }
    }

    pub(crate) fn render_sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = &self.tab().path;
        let section = |label: &'static str| {
            div()
                .h(theme::S6)
                .px(theme::S3)
                .mt(theme::S2)
                .flex()
                .items_center()
                .text_size(theme::TEXT_CAPTION)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_disabled)
                .child(label)
        };

        let ring = |on: bool| if on { t.focus_ring } else { t.transparent };
        let after_folders = self.places.len() + self.drives.len() + self.sidebar_recent().len();
        let mut col = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(theme::S2)
            .pb(theme::S2)
            .overflow_y_scroll()
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.glides.follow(glide::SIDEBAR, None) {
                    cx.notify();
                }
            }))
            .child(self.glide_layer(glide::SIDEBAR, t.hover, theme::RADIUS, t))
            // A folder dropped on the sidebar itself (not on an entry) is pinned.
            .on_drop(cx.listener(|this, dragged: &DraggedRows, _, cx| {
                if !std::mem::take(&mut this.pin_drop_taken) {
                    for (path, is_dir) in this.drag_entries(dragged.entry()) {
                        if is_dir {
                            this.pin(path, None, cx);
                        }
                    }
                }
            }))
            .child(section("PINNED"));

        if !self.places_loaded {
            // Loading state: quiet placeholders until the shell answers.
            for i in 0..4usize {
                col = col.child(
                    div().h(theme::ROW_HEIGHT).px(theme::S3).flex().items_center().child(
                        div()
                            .h(theme::S2)
                            .w(px(72. + 16. * i as f32))
                            .rounded(theme::S1)
                            .bg(t.skeleton),
                    ),
                );
            }
        }
        for (ix, place) in self.places.iter().enumerate() {
            let glyph = match place.kind {
                PlaceKind::Home => icons::HOME,
                PlaceKind::Desktop => icons::DESKTOP,
                PlaceKind::Documents => icons::DOCUMENTS,
                PlaceKind::Downloads => icons::DOWNLOADS,
                PlaceKind::Pictures => icons::PICTURES,
                PlaceKind::Music => icons::MUSIC,
                PlaceKind::Videos => icons::VIDEOS,
                PlaceKind::Folder => icons::FOLDER,
            };
            let (soft, label) = (t.accent_soft, SharedString::from(place.name.clone()));
            col = col.child(
                self.sidebar_item(
                    ("place", ix),
                    glyph,
                    place.name.clone(),
                    None,
                    &place.path,
                    current,
                    t,
                    cx,
                )
                // Drag a pin onto another to reorder; drop a folder here to pin it at this spot.
                .on_drag(DraggedPin { index: ix, label }, |dragged, _, _, cx| {
                    cx.new(|_| DragPreview {
                        label: dragged.label.clone(),
                    })
                })
                .drag_over::<DraggedPin>(move |s, _, _, _| s.bg(soft))
                .on_drop(cx.listener(move |this, dragged: &DraggedPin, _, cx| this.move_pin(dragged.index, ix, cx))),
            );
        }

        if self.places_loaded && self.places.is_empty() {
            col = col.child(
                div()
                    .px(theme::S3)
                    .py(theme::S2)
                    .text_size(theme::TEXT_SMALL)
                    .text_color(t.text_disabled)
                    .child("Drag a folder here, or right-click one and choose Pin to sidebar."),
            );
        }
        col = col.child(section("DRIVES"));
        for (ix, drive) in self.drives.iter().enumerate() {
            let glyph = match drive.kind {
                DriveKind::Removable => icons::DRIVE_USB,
                DriveKind::Network => icons::DRIVE_NETWORK,
                DriveKind::Optical => icons::DRIVE_DISC,
                _ => icons::DRIVE,
            };
            let usage = (drive.total > 0).then(|| {
                let used = (drive.total - drive.free) as f32 / drive.total as f32;
                (used, format!("{} free", bolt_core::format::human_size(drive.free)))
            });
            col = col.child(self.sidebar_item(
                ("drive", ix),
                glyph,
                drive.display_name(),
                usage,
                &drive.root,
                current,
                t,
                cx,
            ));
        }

        // Folders visited lately that are not already pinned.
        let recent = self.sidebar_recent();
        if !recent.is_empty() {
            col = col.child(section("RECENT"));
        }
        for (ix, path) in recent.into_iter().enumerate() {
            let label = match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => path.display().to_string(),
            };
            col = col.child(self.sidebar_item(("recent", ix), icons::RECENT, label, None, path, current, t, cx));
        }

        // Settings stays at the bottom, below the scrolling list.
        let (hover, pressed) = (t.hover, t.pressed);
        let settings = div()
            .id("sidebar-settings")
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::S2)
            .h(theme::ROW_HEIGHT)
            .px(theme::S3)
            .rounded(theme::RADIUS)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label("Settings")
            .border(theme::BORDER)
            .border_color(ring(self.side_ring == Some(after_folders + 2)))
            .when(self.settings_open, |el| el.bg(t.accent_soft))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)))
            .child(icon(icons::SETTINGS, t.text_secondary))
            .child(div().flex_1().min_w_0().child("Settings"))
            .child(
                div()
                    .text_size(theme::TEXT_CAPTION)
                    .text_color(t.text_disabled)
                    .child("Ctrl+,"),
            );
        let bin_open = self.tab().bin;
        let bin = div()
            .id("sidebar-bin")
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::S2)
            .h(theme::ROW_HEIGHT)
            .px(theme::S3)
            .rounded(theme::RADIUS)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label("Recycle Bin")
            .border(theme::BORDER)
            .border_color(ring(self.side_ring == Some(after_folders + 1)))
            .when(bin_open, |el| el.bg(t.accent_soft))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(|this, _, _, cx| this.show_bin(cx)))
            .child(icon(icons::DELETE, t.text_secondary))
            .child(div().flex_1().min_w_0().child("Recycle Bin"));
        let network = div()
            .id("sidebar-network")
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::S2)
            .h(theme::ROW_HEIGHT)
            .px(theme::S3)
            .rounded(theme::RADIUS)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label("Network")
            .border(theme::BORDER)
            .border_color(ring(self.side_ring == Some(after_folders)))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(|this, _, _, cx| this.browse_network(None, cx)))
            .child(icon(icons::NETWORK, t.text_secondary))
            .child(div().flex_1().min_w_0().child("Network"));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(theme::SIDEBAR_WIDTH)
            .h_full()
            // Reached with F6: arrows move along the entries, Enter opens one, Esc goes back to the files.
            .track_focus(&self.sidebar_focus)
            .key_context(crate::workspace::CONTEXT_SIDEBAR)
            .child(col)
            .child(
                div()
                    .flex_none()
                    .mx(theme::S2)
                    .mb(theme::S2)
                    .pt(theme::S2)
                    .border_t(theme::BORDER)
                    .border_color(t.border)
                    .child(network)
                    .child(bin)
                    .child(settings),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn sidebar_item(
        &self,
        id: (&'static str, usize),
        glyph: &'static str,
        label: String,
        usage: Option<(f32, String)>,
        path: &PathBuf,
        current: &PathBuf,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Home is a page of its own, not the user folder.
        let is_home = id.0 == "place" && glyph == icons::HOME;
        let selected = if is_home {
            self.tab().home
        } else {
            path == current && !self.tab().is_page()
        };
        let (menu_target, drop_target) = (path.clone(), path.clone());
        let (pressed, soft) = (t.pressed, t.accent_soft);
        let target = path.clone();
        let has_meter = usage.is_some();
        // Drives come after the pinned places in the shared highlight's numbering.
        let glide_ix = match id.0 {
            "drive" => theme::GLIDE_SECOND_SET + id.1,
            "recent" => theme::GLIDE_SECOND_SET * 2 + id.1,
            _ => id.1,
        };
        let flat = match id.0 {
            "drive" => self.places.len() + id.1,
            "recent" => self.places.len() + self.drives.len() + id.1,
            _ => id.1,
        };
        let ring = if self.side_ring == Some(flat) {
            t.focus_ring
        } else {
            t.transparent
        };
        let row = div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::S2)
            .border(theme::BORDER)
            .border_color(ring)
            .h(if has_meter {
                theme::ROW_HEIGHT + theme::S3
            } else {
                theme::ROW_HEIGHT
            })
            .px(theme::S3)
            .rounded(theme::RADIUS)
            .cursor_pointer()
            .role(Role::ListItem)
            .aria_label(label.clone())
            .aria_selected(selected)
            .when(selected, |el| el.bg(soft))
            .when(!selected, |el| el.active(move |s| s.bg(pressed)))
            .on_click(cx.listener(move |this, _, window, cx| {
                if is_home {
                    this.show_home(cx);
                } else {
                    this.navigate(target.clone(), window, cx);
                }
                this.focus_list(window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_place_menu(menu_target.clone(), event.position, window, cx);
                }),
            )
            .on_mouse_down(MouseButton::Middle, {
                let target = path.clone();
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_tab(target.clone(), window, cx);
                })
            })
            // Files dropped on a sidebar folder or drive go into it.
            .drag_over::<DraggedRows>(move |s, _, _, _| s.bg(soft))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(soft))
            .on_drop(cx.listener({
                let dest = drop_target.clone();
                move |this, dragged: &DraggedRows, window, cx| {
                    cx.stop_propagation();
                    this.pin_drop_taken = true;
                    let sources = this.drag_entries(dragged.entry()).into_iter().map(|(p, _)| p).collect();
                    this.drop_paths(sources, dest.clone(), window.modifiers().control, cx);
                }
            }))
            .on_drop(cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
                this.drop_paths(
                    dropped.paths().to_vec(),
                    drop_target.clone(),
                    window.modifiers().control,
                    cx,
                );
            }))
            .child(icon(glyph, if selected { t.accent } else { t.text_secondary }).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::S1)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .when_some(usage.as_ref().map(|u| u.1.clone()), |el, free| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_size(theme::TEXT_CAPTION)
                                        .text_color(t.text_secondary)
                                        .child(free),
                                )
                            }),
                    )
                    .when_some(usage.map(|u| u.0), |el, used| {
                        // Usage meter: turns to the warning colour when nearly full.
                        let fill = if used > 0.9 { t.danger } else { t.text_secondary };
                        el.child(
                            div()
                                .h(theme::METER_HEIGHT)
                                .w_full()
                                .rounded(theme::METER_HEIGHT)
                                .bg(t.meter_track)
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(used.clamp(0.02, 1.0)))
                                        .rounded(theme::METER_HEIGHT)
                                        .bg(fill),
                                ),
                        )
                    }),
            );
        self.glided(glide::SIDEBAR, glide_ix, row, cx)
    }
}
