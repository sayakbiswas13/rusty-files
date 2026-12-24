//! Column (Miller) view: the folders above the current one sit in columns to
//! its left, each with the way down highlighted.

use super::icon;
use crate::icons;
use crate::tab::ViewMode;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use bolt_core::{CancelToken, ListOptions, Listing, OrderView, SortSpec};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

/// One ancestor folder, listed.
pub struct MillerColumn {
    pub path: PathBuf,
    pub listing: Arc<Listing>,
    pub order: Arc<Vec<u32>>,
    /// The row leading towards the current folder.
    pub child_row: Option<usize>,
    pub scroll: UniformListScrollHandle,
}

impl Workspace {
    /// Loads the ancestor columns when the folder (or the view) changes. Called
    /// from render; the listing itself happens on a background thread.
    pub(crate) fn sync_columns(&mut self, tab_ix: usize, cx: &mut Context<Self>) {
        let options = ListOptions {
            show_hidden: self.show_hidden,
            show_system: false,
        };
        let tab = &mut self.tabs[tab_ix];
        if tab.view_mode != ViewMode::Columns {
            return;
        }
        let mut wanted: Vec<PathBuf> = tab
            .path
            .ancestors()
            .skip(1)
            .take(theme::MILLER_ANCESTORS)
            .map(PathBuf::from)
            .collect();
        wanted.reverse();
        if tab.miller_paths == wanted {
            return;
        }
        tab.miller_paths = wanted.clone();
        let (tab_id, current) = (tab.id, tab.path.clone());
        tab.miller_task = Some(cx.spawn(async move |this, cx| {
            let paths = wanted.clone();
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let mut columns = Vec::with_capacity(paths.len());
                    for (ix, path) in paths.iter().enumerate() {
                        let mut listing = Listing::new();
                        // An unreadable ancestor shows as an empty column.
                        let _ = bolt_core::list_dir(path, options, &CancelToken::new(), &mut listing, |_| {});
                        let order = OrderView::build(&listing, SortSpec::default(), &[]).order;
                        // The next folder down the path is the one to highlight.
                        let next = paths.get(ix + 1).unwrap_or(&current);
                        let child_row = next.file_name().and_then(|name| {
                            use std::os::windows::ffi::OsStrExt;
                            let wide: Vec<u16> = name.encode_wide().collect();
                            let entry = listing.find_name(&wide)? as u32;
                            order.iter().position(|&e| e == entry)
                        });
                        columns.push((path.clone(), Arc::new(listing), Arc::new(order), child_row));
                    }
                    columns
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.miller_paths == wanted)
                else {
                    return; // The tab has moved on.
                };
                tab.miller = loaded
                    .into_iter()
                    .map(|(path, listing, order, child_row)| {
                        let scroll = UniformListScrollHandle::new();
                        if let Some(row) = child_row {
                            scroll.scroll_to_item(row, ScrollStrategy::Center);
                        }
                        MillerColumn {
                            path,
                            listing,
                            order,
                            child_row,
                            scroll,
                        }
                    })
                    .collect();
                cx.notify();
            });
        }));
    }

    /// The ancestor columns, left of the current folder's own list.
    pub(crate) fn render_ancestor_columns(&self, tab_ix: usize, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tab = &self.tabs[tab_ix];
        let mut columns = Vec::with_capacity(tab.miller.len());
        for (col_ix, column) in tab.miller.iter().enumerate() {
            let theme_for_rows = t.clone();
            columns.push(
                div()
                    .id(("miller", col_ix))
                    .w(theme::MILLER_WIDTH)
                    .h_full()
                    .flex_none()
                    .border_r(theme::BORDER)
                    .border_color(t.border)
                    .child(
                        uniform_list(
                            "miller-rows",
                            column.order.len(),
                            cx.processor(move |this, range: Range<usize>, _window, cx| {
                                this.render_ancestor_rows(tab_ix, col_ix, range, &theme_for_rows, cx)
                            }),
                        )
                        .track_scroll(&column.scroll)
                        .size_full(),
                    )
                    .into_any_element(),
            );
        }
        columns
    }

    fn render_ancestor_rows(
        &self,
        tab_ix: usize,
        col_ix: usize,
        range: Range<usize>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(column) = self.tabs.get(tab_ix).and_then(|tab| tab.miller.get(col_ix)) else {
            return Vec::new();
        };
        let mut rows = Vec::with_capacity(range.len());
        for row in range {
            let Some(&entry_ix) = column.order.get(row) else {
                continue;
            };
            let entry = *column.listing.entry(entry_ix as usize);
            let name = column.listing.name_string(entry_ix as usize);
            let on_path = column.child_row == Some(row);
            let glyph = if entry.is_dir() {
                icons::FOLDER
            } else {
                icons::for_extension(column.listing.ext(entry_ix as usize))
            };
            let (hover, soft) = (t.hover, t.accent_soft);
            let target = column.path.join(&name);
            let is_dir = entry.is_dir();
            rows.push(
                div()
                    .id(row)
                    .h(self.row_height())
                    .px(theme::S1)
                    .child(
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .px(theme::S2)
                            .rounded(theme::RADIUS_INNER)
                            .when(on_path, |el| el.bg(soft))
                            .when(!on_path, |el| el.hover(move |s| s.bg(hover)))
                            .when(entry.is_hidden(), |el| el.opacity(theme::DIM))
                            .child(icon(glyph, if is_dir { t.folder } else { t.text_secondary }).flex_none())
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .when(is_dir, |el| {
                                el.child(icon(icons::CHEVRON_RIGHT, t.text_disabled).flex_none())
                            }),
                    )
                    .role(Role::ListItem)
                    .aria_label(name)
                    .aria_selected(on_path)
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if is_dir {
                            this.navigate(target.clone(), window, cx);
                        } else if event.click_count() >= 2 {
                            this.open_file(target.clone());
                        } else {
                            this.reveal_path(target.clone(), window, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        rows
    }
}
