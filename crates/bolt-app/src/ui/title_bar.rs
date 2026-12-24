//! Tabs live in the title bar, next to the window controls.

use super::{glide, icon, icon_button};
use crate::icons;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use gpui_kit::component::{Icon, IconName, Sizable, TitleBar};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// A tab being dragged along the strip or out of it.
pub struct DraggedTab {
    pub id: u64,
    pub label: SharedString,
}

impl Workspace {
    pub(crate) fn render_title_bar(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.active;
        let single = self.tabs.len() == 1;
        // With motion turned off the tab simply appears.
        let still = t.base().is_zero();
        let motion = if still { theme::MOTION_OFF } else { t.base() };
        let tabs = self.tabs.iter().enumerate().map(|(ix, tab)| {
            let is_active = ix == active;
            let (hover, tab_active, tab_inactive) = (t.hover, t.tab_active, t.tab_inactive);
            let group: SharedString = format!("tab-{}", tab.id).into();
            div()
                .id(("tab", tab.id))
                .group(group.clone())
                .occlude()
                .flex()
                .flex_1()
                .items_center()
                .gap(theme::S2)
                .h(theme::TAB_HEIGHT)
                .min_w(theme::TAB_MIN_WIDTH)
                .max_w(theme::TAB_MAX_WIDTH)
                .pl(theme::S3)
                .pr(theme::S1)
                .rounded(theme::RADIUS)
                .role(Role::Tab)
                .aria_label(tab.title.clone())
                .aria_selected(is_active)
                .text_color(if is_active { t.text } else { t.text_secondary })
                .bg(if is_active { tab_active } else { tab_inactive })
                .child(self.glides.probe(glide::TABS, ix))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    // The active tab has its own fill; the highlight only visits the others.
                    this.glide_hover(glide::TABS, ix, *hovered && this.active != ix, cx)
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // The bar is the window's caption: an unhandled press starts a
                        // window move, which swallows the release. Claim the press.
                        window.prevent_default();
                        cx.stop_propagation();
                        this.activate_tab(ix, window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab(ix, window, cx);
                    }),
                )
                // Drag a tab onto another to reorder; drop it on the window's body to give it a window of its own.
                .on_drag(
                    DraggedTab {
                        id: tab.id,
                        label: tab.title.clone(),
                    },
                    |dragged, _, _, cx| {
                        cx.new(|_| super::menu::DragPreview {
                            label: dragged.label.clone(),
                        })
                    },
                )
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(hover))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| this.move_tab(dragged.id, ix, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.open_tab_menu(ix, event.position, window, cx);
                    }),
                )
                .child(icon(
                    if tab.bin {
                        icons::DELETE
                    } else if tab.home {
                        icons::HOME
                    } else {
                        icons::FOLDER
                    },
                    if is_active { t.folder } else { t.text_secondary },
                ))
                .child(div().flex_1().min_w_0().truncate().child(tab.title.clone()))
                .child(
                    div()
                        .id(("tab-close", tab.id))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(theme::S6)
                        .rounded(theme::RADIUS_INNER)
                        .role(Role::Button)
                        .aria_label("Close tab")
                        .when(single, |el| el.invisible())
                        .when(!is_active && !single, |el| {
                            el.invisible().group_hover(group, |s| s.visible())
                        })
                        .hover(move |s| s.bg(hover))
                        // Acts on press: inside the caption a release may never arrive.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.close_tab(ix, window, cx);
                            }),
                        )
                        .child(icon(icons::CLOSE, t.text_secondary)),
                )
                // A new tab grows into the strip.
                .with_animation(
                    ("tab-in", tab.id),
                    Animation::new(motion).with_easing(ease_out_quint()),
                    move |el, progress| {
                        if still {
                            el
                        } else {
                            el.max_w(theme::TAB_MAX_WIDTH * progress)
                                .min_w(theme::TAB_MIN_WIDTH * progress)
                                .opacity(progress)
                        }
                    },
                )
        });

        // Our own window buttons: the library's fill the whole bar height, these sit
        // inset like the tabs.
        let (hover, pressed, danger, on_danger, text) = (t.hover, t.pressed, t.danger, t.surface, t.text_secondary);
        let maximize = if window.is_maximized() {
            ("win-restore", "Restore", IconName::WindowRestore)
        } else {
            ("win-maximize", "Maximize", IconName::WindowMaximize)
        };
        let window_buttons = [
            (
                "win-minimize",
                "Minimize",
                IconName::WindowMinimize,
                WindowControlArea::Min,
            ),
            (maximize.0, maximize.1, maximize.2, WindowControlArea::Max),
            ("win-close", "Close", IconName::WindowClose, WindowControlArea::Close),
        ]
        .map(|(id, label, glyph, area)| {
            let close = area == WindowControlArea::Close;
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(theme::CONTROL_HEIGHT)
                .rounded(theme::RADIUS_INNER)
                .text_color(text)
                .role(Role::Button)
                .aria_label(label)
                .occlude()
                // The press is kept from the drag area around the buttons; the action runs
                // on release, so the pressed look is over before the window hides or resizes.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, window, cx| match area {
                    WindowControlArea::Min => window.minimize_window(),
                    WindowControlArea::Max => window.zoom_window(),
                    _ => this.close_window(window, cx), // The resident window hides to the tray.
                }))
                .hover(move |s| {
                    if close {
                        s.bg(danger).text_color(on_danger)
                    } else {
                        s.bg(hover)
                    }
                })
                .active(move |s| {
                    if close {
                        s.bg(danger).text_color(on_danger)
                    } else {
                        s.bg(pressed)
                    }
                })
                .child(Icon::new(glyph).small())
        });

        TitleBar::new()
            .window_controls(false)
            .h(theme::TITLE_BAR_HEIGHT)
            .bg(t.transparent)
            .border_color(t.transparent)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(theme::S1)
                    .h_full()
                    .pt(theme::TAB_STRIP_TOP)
                    .id("tabs")
                    .role(Role::TabList)
                    .child(self.glide_layer(glide::TABS, t.hover, theme::RADIUS, t))
                    .children(tabs)
                    .child(
                        icon_button("new-tab", icons::PLUS, "New tab (Ctrl+T)", true, t)
                            .occlude()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    this.new_tab(window, cx);
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap(theme::S1)
                    .h_full()
                    .pt(theme::TAB_STRIP_TOP)
                    .pr(theme::TAB_STRIP_TOP)
                    .children(window_buttons),
            )
    }
}
