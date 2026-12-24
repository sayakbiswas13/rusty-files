//! The Recycle Bin page: what is in the bin, with restore, permanent delete and empty.
//! The bin is read and changed on the IO pool (`bolt_core::recycle`); this file only shows the result.

use super::{icon, state_message};
use crate::file_ops::{Dialog, OpMsg};
use crate::icons;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use bolt_core::format::{human_size, local_datetime};
use bolt_core::recycle::{self, BinItem};
use gpui_kit::base::Scrollbar;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::ops::Range;
use std::sync::Arc;

fn items_text(count: usize) -> String {
    if count == 1 {
        "1 item".into()
    } else {
        format!("{count} items")
    }
}

impl Workspace {
    /// Shows the Recycle Bin in the active tab.
    pub(crate) fn show_bin(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.bin = true;
        tab.home = false;
        tab.title = "Recycle Bin".into();
        tab.selection.clear();
        self.refresh_bin(cx);
    }

    pub(crate) fn refresh_bin(&mut self, cx: &mut Context<Self>) {
        self.bin_loading = true;
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = tx.send_blocking(OpMsg::BinListed(recycle::list()));
            })
            .detach();
        cx.notify();
    }

    pub(crate) fn bin_listed(&mut self, listed: Result<Vec<BinItem>, String>, cx: &mut Context<Self>) {
        self.bin_loading = false;
        match listed {
            Ok(items) => {
                self.bin_selected.retain(|id| items.iter().any(|item| item.id == *id));
                self.bin_all = items;
                self.bin_error = None;
            }
            Err(error) => self.bin_error = Some(error),
        }
        self.bin_apply(cx);
    }

    /// Rebuilds the rows on screen from everything in the bin: the filter, then the sort.
    pub(crate) fn bin_apply(&mut self, cx: &mut Context<Self>) {
        let needle = self.bin_filter.trim().to_lowercase();
        let wild = needle.contains(['*', '?']);
        let mut shown: Vec<BinItem> = self
            .bin_all
            .iter()
            .filter(|item| {
                needle.is_empty()
                    || if wild {
                        bolt_core::archive::name_matches(&needle, &item.name)
                    } else {
                        item.name.to_lowercase().contains(&needle)
                    }
            })
            .cloned()
            .collect();
        let (column, ascending) = self.bin_sort;
        shown.sort_by(|a, b| {
            let order = match column {
                0 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                1 => a.from.to_lowercase().cmp(&b.from.to_lowercase()),
                2 => a.deleted.cmp(&b.deleted),
                _ => a.size.cmp(&b.size),
            };
            let order = if ascending { order } else { order.reverse() };
            order.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        // What the filter hides is no longer selected: an action never touches a row that is not on screen.
        self.bin_selected.retain(|id| shown.iter().any(|item| item.id == *id));
        self.bin_items = Arc::new(shown);
        cx.notify();
    }

    fn bin_sort_by(&mut self, column: usize, cx: &mut Context<Self>) {
        self.bin_sort = if self.bin_sort.0 == column {
            (column, !self.bin_sort.1)
        } else {
            // Names and places start A to Z; dates and sizes start with the newest and the largest.
            (column, column < 2)
        };
        self.bin_apply(cx);
    }

    /// Runs a change to the bin in the background, reports it in the status bar and reads the bin again.
    fn bin_run(&mut self, work: impl FnOnce() -> String + Send + 'static, cx: &mut Context<Self>) {
        self.bin_loading = true;
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = tx.send_blocking(OpMsg::Notice(work()));
                let _ = tx.send_blocking(OpMsg::BinListed(recycle::list()));
            })
            .detach();
        cx.notify();
    }

    fn bin_restore_selected(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.bin_selected.iter().cloned().collect();
        if ids.is_empty() {
            return;
        }
        self.bin_run(
            move || match recycle::restore(&ids) {
                Ok(count) => format!("Restored {}", items_text(count)),
                Err(error) => format!("Couldn\u{2019}t restore: {error}"),
            },
            cx,
        );
    }

    /// Asks before destroying the selection, or the whole bin when `everything`.
    fn bin_ask_delete(&mut self, everything: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<String> = if everything {
            Vec::new()
        } else {
            self.bin_selected.iter().cloned().collect()
        };
        if !everything && ids.is_empty() {
            return;
        }
        let summary = match (everything, ids.as_slice()) {
            (true, _) => format!("all {} in the Recycle Bin", items_text(self.bin_all.len())),
            (false, [one]) => match self.bin_items.iter().find(|item| item.id == *one) {
                Some(item) => format!("\u{201C}{}\u{201D}", item.name),
                None => items_text(1),
            },
            (false, many) => items_text(many.len()),
        };
        self.open_dialog(
            Dialog::ConfirmBin {
                ids,
                summary: summary.into(),
            },
            window,
            cx,
        );
    }

    /// The user confirmed: no ids means the whole bin.
    pub(crate) fn bin_destroy(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.bin_run(
            move || {
                let done = if ids.is_empty() {
                    recycle::empty().map(|()| "Emptied the Recycle Bin".to_string())
                } else {
                    recycle::delete(&ids).map(|count| format!("Permanently deleted {}", items_text(count)))
                };
                done.unwrap_or_else(|error| format!("Couldn\u{2019}t delete: {error}"))
            },
            cx,
        );
    }

    fn bin_rows(&self, range: Range<usize>, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (hover, soft) = (t.hover, t.accent_soft);
        range
            .filter_map(|ix| {
                let item = self.bin_items.get(ix)?;
                let selected = self.bin_selected.contains(&item.id);
                let id = item.id.clone();
                let cell = |width: Pixels, text: String| {
                    div()
                        .w(width)
                        .flex_none()
                        .px(theme::S2)
                        .truncate()
                        .text_color(t.text_secondary)
                        .child(text)
                };
                Some(
                    div()
                        .h(theme::ROW_HEIGHT)
                        .px(theme::S4)
                        .child(
                            div()
                                .id(("bin-row", ix))
                                .h_full()
                                .px(theme::S2)
                                .flex()
                                .items_center()
                                .gap(theme::S2)
                                .rounded(theme::RADIUS_INNER)
                                .role(Role::ListItem)
                                .aria_label(item.name.clone())
                                .aria_selected(selected)
                                .when(selected, |el| el.bg(soft))
                                .when(!selected, |el| el.hover(move |s| s.bg(hover)))
                                .child(
                                    icon(
                                        if item.is_dir { icons::FOLDER } else { icons::FILE },
                                        if item.is_dir { t.folder } else { t.text_secondary },
                                    )
                                    .flex_none(),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
                                .child(cell(theme::BIN_COL_FROM, item.from.clone()))
                                .child(cell(theme::COL_MODIFIED, local_datetime(item.deleted)))
                                .child(
                                    cell(
                                        theme::COL_SIZE,
                                        if item.is_dir {
                                            String::new()
                                        } else {
                                            human_size(item.size)
                                        },
                                    )
                                    .flex()
                                    .justify_end(),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if event.modifiers.control {
                                            // Ctrl adds or removes one item.
                                            if !this.bin_selected.remove(&id) {
                                                this.bin_selected.insert(id.clone());
                                            }
                                        } else {
                                            this.bin_selected.clear();
                                            this.bin_selected.insert(id.clone());
                                        }
                                        cx.notify();
                                    }),
                                ),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    pub(crate) fn render_bin(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let count = self.bin_items.len();
        let everything = self.bin_all.len();
        let chosen = self.bin_selected.len();
        let total: u64 = self.bin_items.iter().map(|item| item.size).sum();
        let (hover, pressed) = (t.hover, t.pressed);
        // A button of the page's action strip; dimmed and inert when there is nothing for it to act on.
        let button = |id: &'static str, glyph: &'static str, label: &'static str, on: bool, color: Hsla| {
            div()
                .id(id)
                .h(theme::CONTROL_HEIGHT)
                .px(theme::S3)
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::S2)
                .rounded(theme::RADIUS_INNER)
                .border(theme::BORDER)
                .border_color(t.border)
                .role(Role::Button)
                .aria_label(label)
                .when(on, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .active(move |s| s.bg(pressed))
                })
                // A press on a button must not count as a press on empty space, which clears the selection.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .text_color(if on { color } else { t.text_disabled })
                .child(icon(glyph, if on { color } else { t.text_disabled }))
                .child(label)
        };
        let summary = if self.bin_loading && count == 0 {
            "Reading\u{2026}".to_string()
        } else if chosen > 0 {
            format!("{chosen} of {} selected", items_text(count))
        } else if count != everything {
            format!(
                "{count} of {} shown \u{00B7} {}",
                items_text(everything),
                human_size(total)
            )
        } else {
            format!("{} \u{00B7} {}", items_text(count), human_size(total))
        };
        let strip = div()
            .flex()
            .flex_none()
            .items_center()
            // In a narrow pane the buttons drop to a second line; the title never breaks.
            .flex_wrap()
            .gap(theme::S2)
            .px(theme::S6)
            .pt(theme::S6)
            .pb(theme::S3)
            .child(
                div()
                    .flex_1()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .text_size(theme::TEXT_TITLE)
                            .font_weight(FontWeight::MEDIUM)
                            .child("Recycle Bin"),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_SMALL)
                            .text_color(t.text_secondary)
                            .child(summary),
                    ),
            )
            .child(
                // The buttons stay together and wrap among themselves, keeping to the right.
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(theme::S2)
                    .child(
                        button("bin-restore", icons::RESTORE, "Restore", chosen > 0, t.text)
                            .on_click(cx.listener(|this, _, _, cx| this.bin_restore_selected(cx))),
                    )
                    .child(
                        button("bin-delete", icons::DELETE, "Delete permanently", chosen > 0, t.danger)
                            .on_click(cx.listener(|this, _, window, cx| this.bin_ask_delete(false, window, cx))),
                    )
                    .child(
                        button(
                            "bin-empty",
                            icons::DELETE,
                            "Empty Recycle Bin",
                            everything > 0,
                            t.danger,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.bin_ask_delete(true, window, cx))),
                    )
                    .child(
                        button("bin-refresh", icons::REFRESH, "Refresh", true, t.text)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_bin(cx))),
                    ),
            );

        let body: AnyElement = if let Some(error) = &self.bin_error {
            state_message(icons::DELETE, "Couldn\u{2019}t read the Recycle Bin", error.clone(), t).into_any_element()
        } else if count == 0 && everything > 0 {
            state_message(
                icons::NO_RESULTS,
                "No matches",
                format!(
                    "Nothing in the Recycle Bin matches \u{201C}{}\u{201D}. Press Esc to clear.",
                    self.bin_filter.trim()
                ),
                t,
            )
            .into_any_element()
        } else if count == 0 && !self.bin_loading {
            state_message(
                icons::DELETE,
                "The Recycle Bin is empty",
                "Deleted files wait here until you empty it.",
                t,
            )
            .into_any_element()
        } else {
            let (sorted, ascending) = self.bin_sort;
            let head_hover = t.hover;
            let head = |column: usize, width: Option<Pixels>, label: &'static str, cx: &mut Context<Self>| {
                let cell = div()
                    .id(("bin-head", column))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(theme::S1)
                    .rounded(theme::RADIUS_INNER)
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(label)
                    .hover(move |s| s.bg(head_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.bin_sort_by(column, cx)))
                    .when(sorted == column, |el| el.text_color(t.text))
                    .child(label)
                    .when(sorted == column, |el| {
                        el.child(icon(
                            if ascending { icons::SORT_ASC } else { icons::SORT_DESC },
                            t.text_secondary,
                        ))
                    });
                match width {
                    Some(width) => cell.w(width).flex_none().px(theme::S2),
                    None => cell.flex_1().min_w_0().pl(theme::ICON + theme::S2),
                }
            };
            let theme = t.clone();
            let scroll = self.bin_scroll.clone();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(theme::HEADER_HEIGHT)
                        // Same inset and gaps as a row, so the columns line up.
                        .px(theme::S4 + theme::S2)
                        .gap(theme::S2)
                        .text_size(theme::TEXT_SMALL)
                        .text_color(t.text_secondary)
                        .border_b(theme::BORDER)
                        .border_color(t.border)
                        .child(head(0, None, "Name", cx))
                        .child(head(1, Some(theme::BIN_COL_FROM), "Deleted from", cx))
                        .child(head(2, Some(theme::COL_MODIFIED), "Date deleted", cx))
                        .child(head(3, Some(theme::COL_SIZE), "Size", cx).justify_end()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(
                            uniform_list(
                                "bin-rows",
                                count,
                                cx.processor(move |this, range: Range<usize>, _window, cx| {
                                    this.bin_rows(range, &theme, cx)
                                }),
                            )
                            .track_scroll(&scroll)
                            .size_full(),
                        )
                        .child(Scrollbar::vertical(&scroll)),
                )
                .into_any_element()
        };

        div()
            .id("bin-page")
            .size_full()
            .flex()
            .flex_col()
            // A press on empty space clears the selection.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if !this.bin_selected.is_empty() {
                        this.bin_selected.clear();
                        cx.notify();
                    }
                }),
            )
            .child(strip)
            .child(body)
            .into_any_element()
    }
}
