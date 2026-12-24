//! Back, forward, up, the clickable path bar and the filter box.

use super::{icon, icon_button};
use crate::icons;
use crate::tab::ViewMode;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;

impl Workspace {
    pub(crate) fn render_toolbar(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab = self.tab();
        let can_back = !tab.back.is_empty();
        let can_forward = !tab.forward.is_empty();
        let can_up = tab.path.parent().is_some();
        let view_mode = tab.view_mode;

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::S1)
            .h(theme::TOOLBAR_HEIGHT)
            .px(theme::S2)
            .child(
                icon_button("toggle-sidebar", icons::SIDEBAR, "Toggle sidebar (Ctrl+B)", true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .child(
                icon_button(
                    "back",
                    icons::BACK,
                    "Back (Alt+Left). Right-click for history",
                    can_back,
                    t,
                )
                .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.open_history_menu(false, event.position, window, cx)
                    }),
                ),
            )
            .child(
                icon_button("forward", icons::FORWARD, "Forward (Alt+Right)", can_forward, t)
                    .on_click(cx.listener(|this, _, window, cx| this.go_forward(window, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.open_history_menu(true, event.position, window, cx)
                        }),
                    ),
            )
            .child(
                icon_button("up", icons::UP, "Up one level (Alt+Up)", can_up, t)
                    .on_click(cx.listener(|this, _, window, cx| this.go_up(window, cx))),
            )
            .child(
                icon_button("refresh", icons::REFRESH, "Refresh (F5)", true, t)
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
            .child(self.render_path_bar(t, window, cx))
            .child(
                icon_button("palette", icons::PALETTE, "Search everywhere (Ctrl+K)", true, t)
                    .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))),
            )
            .child(
                icon_button("toggle-dual", icons::DUAL, "Dual pane (Ctrl+Shift+S)", true, t)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_dual(window, cx))),
            )
            .child(
                icon_button("toggle-preview", icons::PREVIEW, "Preview panel (Alt+P)", true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx))),
            )
            .child(match view_mode {
                ViewMode::List => icon_button("view-mode", icons::VIEW_GRID, "Show as icons (Ctrl+Shift+2)", true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.set_view_mode(ViewMode::Grid, cx))),
                ViewMode::Grid => icon_button(
                    "view-mode",
                    icons::VIEW_COLUMNS,
                    "Show as columns (Ctrl+Shift+3)",
                    true,
                    t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.set_view_mode(ViewMode::Columns, cx))),
                ViewMode::Columns => icon_button("view-mode", icons::VIEW_LIST, "Show as list (Ctrl+Shift+6)", true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.set_view_mode(ViewMode::List, cx))),
            })
            .child(
                div()
                    .w(theme::SEARCH_WIDTH)
                    .flex_none()
                    .rounded(theme::RADIUS_INNER)
                    .when(self.filter_input.read(cx).focus_handle(cx).is_focused(window), |el| {
                        el.shadow(t.glow(t.accent))
                    })
                    .child(
                        Input::new(&self.filter_input)
                            .prefix(icon(icons::SEARCH, t.text_secondary))
                            .cleanable(true)
                            .aria_label("Filter this folder"),
                    ),
            )
    }

    fn render_path_bar(&self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.editing_path {
            return div()
                .flex_1()
                .min_w_0()
                .mx(theme::S1)
                .relative()
                .key_context(crate::workspace::CONTEXT_PATH_BAR)
                .on_action(cx.listener(|this, _: &crate::workspace::CompletePath, window, cx| {
                    if !this.path_suggest_key("tab", window, cx) {
                        cx.propagate();
                    }
                }))
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let k = &event.keystroke;
                    if !k.modifiers.modified() && this.path_suggest_key(&k.key, window, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(Input::new(&self.path_input).aria_label("Folder path"))
                .children(self.render_path_suggestions(t, cx))
                .into_any_element();
        }

        let nav_seq = self.tab().nav_seq;
        let mut crumbs = bolt_core::path::crumbs(&self.tab().path);
        if self.tab().is_page() {
            // A page is one step: itself.
            crumbs.drain(..crumbs.len().saturating_sub(1));
            if let Some(only) = crumbs.first_mut() {
                only.label = if self.tab().bin { "Recycle Bin" } else { "Home" }.into();
            }
        }
        // Keep the current folder visible: when the path is too long for the
        // bar, drop leading segments and show an ellipsis instead.
        let available = window.viewport_size().width - theme::PATH_BAR_RESERVED;
        let width_of = |label: &str| theme::CRUMB_CHAR_WIDTH * label.chars().count() as f32 + theme::CRUMB_EXTRA;
        let mut total: Pixels = crumbs.iter().map(|c| width_of(&c.label)).fold(px(0.), |a, b| a + b);
        let mut dropped = 0;
        while crumbs.len() - dropped > 1 && total > available {
            total -= width_of(&crumbs[dropped].label);
            dropped += 1;
        }
        crumbs.drain(..dropped);
        let last = crumbs.len().saturating_sub(1);
        let (hover, pressed) = (t.hover, t.pressed);
        let mut row = div().flex().items_center().min_w_0().overflow_hidden();
        if dropped > 0 {
            row = row
                .child(
                    div()
                        .flex_none()
                        .px(theme::S2)
                        .text_color(t.text_secondary)
                        .child("\u{2026}"),
                )
                .child(icon(icons::CHEVRON_RIGHT, t.text_disabled).flex_none());
        }
        let mut before: Option<std::path::PathBuf> = None;
        for (ix, crumb) in crumbs.into_iter().enumerate() {
            if ix > 0 {
                // The arrow between two folders lists what else is inside the first.
                let parent = before.clone().unwrap_or_default();
                row = row.child(
                    div()
                        .id(("crumb-arrow", ix))
                        .flex_none()
                        .h(theme::S6)
                        .flex()
                        .items_center()
                        .rounded(theme::RADIUS_INNER)
                        .cursor_pointer()
                        .role(Role::Button)
                        .aria_label("Folders here")
                        .hover(move |s| s.bg(hover))
                        .active(move |s| s.bg(pressed))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.open_subfolders_menu(parent.clone(), event.position(), cx)
                        }))
                        .child(icon(icons::CHEVRON_RIGHT, t.text_disabled)),
                );
            }
            let path = crumb.path;
            before = Some(path.clone());
            let menu_path = path.clone();
            let crumb_el = div()
                .id(("crumb", ix))
                .flex_none()
                .h(theme::S6)
                .px(theme::S2)
                .flex()
                .items_center()
                .rounded(theme::RADIUS_INNER)
                .cursor_pointer()
                .role(Role::Link)
                .text_color(if ix == last { t.text } else { t.text_secondary })
                .when(ix == last, |el| el.font_weight(FontWeight::MEDIUM))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.navigate(path.clone(), window, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_place_menu(menu_path.clone(), event.position, window, cx);
                    }),
                )
                .child(crumb.label);
            // The folder just arrived at slides into the end of the path.
            row = if ix == last {
                // Wrapped, because the slide animates the left padding and the crumb has its own.
                row.child(super::slide_in(
                    ("crumb-in", nav_seq),
                    div().flex_none().child(crumb_el),
                    t,
                ))
            } else {
                row.child(crumb_el)
            };
        }

        div()
            .id("path-bar")
            .flex_1()
            .min_w_0()
            .mx(theme::S1)
            .h(theme::CONTROL_HEIGHT)
            .px(theme::S1)
            .flex()
            .items_center()
            .rounded(theme::RADIUS)
            .border(theme::BORDER)
            .border_color(t.border)
            .bg(t.hover)
            .cursor_text()
            .aria_label("Path. Click to edit")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.start_editing_path(window, cx)),
            )
            .child(row)
            .into_any_element()
    }
}
