//! The Home page: drives with their free space, pinned folders and recent folders.

use super::icon;
use crate::icons;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use bolt_core::places::DriveKind;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::path::{Path, PathBuf};

fn heading(label: &'static str, t: &Theme) -> Div {
    div()
        .pt(theme::S4)
        .pb(theme::S2)
        .text_size(theme::TEXT_CAPTION)
        .text_color(t.text_secondary)
        .child(label)
}

impl Workspace {
    /// A clickable card that opens `path`; right-click gives the folder's menu.
    fn home_card(&self, id: (&'static str, usize), path: &Path, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let (hover, pressed) = (t.hover, t.pressed);
        let (target, new_tab, menu) = (path.to_path_buf(), path.to_path_buf(), path.to_path_buf());
        div()
            .id(id)
            .flex_none()
            .p(theme::S3)
            .rounded(theme::RADIUS)
            .border(theme::BORDER)
            .border_color(t.border)
            .bg(t.elevated)
            .cursor_pointer()
            .role(Role::Button)
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.navigate(target.clone(), window, cx);
                this.focus_list(window, cx);
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_tab(new_tab.clone(), window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_place_menu(menu.clone(), event.position, window, cx);
                }),
            )
    }

    pub(crate) fn render_home(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut drives = div().flex().flex_wrap().gap(theme::S3);
        for (ix, drive) in self.drives.iter().enumerate() {
            let glyph = match drive.kind {
                DriveKind::Removable => icons::DRIVE_USB,
                DriveKind::Network => icons::DRIVE_NETWORK,
                DriveKind::Optical => icons::DRIVE_DISC,
                _ => icons::DRIVE,
            };
            let known = drive.total > 0;
            let used = if known {
                (drive.total - drive.free) as f32 / drive.total as f32
            } else {
                0.
            };
            let detail = if known {
                format!(
                    "{} free of {}",
                    bolt_core::format::human_size(drive.free),
                    bolt_core::format::human_size(drive.total)
                )
            } else {
                "Not ready".to_string()
            };
            // Nearly full drives turn to the warning colour, as in the sidebar.
            let fill = if used > 0.9 { t.danger } else { t.accent };
            drives = drives.child(
                self.home_card(("home-drive", ix), &drive.root, t, cx)
                    .w(theme::HOME_DRIVE_WIDTH)
                    .flex()
                    .flex_col()
                    .gap(theme::S2)
                    .aria_label(drive.display_name())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .child(icon(glyph, t.text_secondary).flex_none())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(drive.display_name()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme::TEXT_CAPTION)
                                    .text_color(t.text_disabled)
                                    .child(drive.file_system.clone()),
                            ),
                    )
                    .child(
                        div()
                            .h(theme::HOME_METER_HEIGHT)
                            .w_full()
                            .rounded(theme::HOME_METER_HEIGHT)
                            .bg(t.meter_track)
                            .child(super::grow_width(
                                ("home-meter", ix),
                                div().h_full().rounded(theme::HOME_METER_HEIGHT).bg(t.sheen(fill, true)),
                                used.clamp(0.02, 1.0),
                                t,
                            )),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_SMALL)
                            .text_color(t.text_secondary)
                            .child(detail),
                    ),
            );
        }

        let small = |this: &Self, id, glyph, path: &PathBuf, label: String, cx: &mut Context<Self>| {
            this.home_card(id, path, t, cx)
                .w(theme::HOME_FOLDER_WIDTH)
                .flex()
                .items_center()
                .gap(theme::S2)
                .aria_label(label.clone())
                .child(icon(glyph, t.folder).flex_none())
                .child(div().flex_1().min_w_0().truncate().child(label))
        };
        let mut pinned = div().flex().flex_wrap().gap(theme::S2);
        for (ix, place) in self.places.iter().enumerate() {
            pinned = pinned.child(small(
                self,
                ("home-pin", ix),
                icons::FOLDER,
                &place.path,
                // The sidebar's Home entry opens this page; here its card leads to the user folder itself.
                if place.kind == bolt_core::places::PlaceKind::Home {
                    bolt_core::path::display_name(&place.path)
                } else {
                    place.name.clone()
                },
                cx,
            ));
        }
        let mut recent = div().flex().flex_wrap().gap(theme::S2);
        for (ix, path) in self.recent_folders.iter().take(theme::HOME_RECENT_SHOWN).enumerate() {
            let label = match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => path.display().to_string(),
            };
            recent = recent.child(small(self, ("home-recent", ix), icons::RECENT, path, label, cx));
        }

        div()
            .id("home-page")
            .size_full()
            .overflow_y_scroll()
            .px(theme::S6)
            .pb(theme::S6)
            .child(
                div()
                    .pt(theme::S6)
                    .text_size(theme::TEXT_TITLE)
                    .font_weight(FontWeight::MEDIUM)
                    .child("Home"),
            )
            .child(heading("DRIVES", t))
            .when(!self.places_loaded, |el| {
                el.child(div().text_color(t.text_disabled).child("Looking for drives\u{2026}"))
            })
            .child(drives)
            .when(!self.places.is_empty(), |el| {
                el.child(heading("PINNED", t)).child(pinned)
            })
            .when(!self.recent_folders.is_empty(), |el| {
                el.child(heading("RECENT", t)).child(recent)
            })
            .into_any_element()
    }
}
