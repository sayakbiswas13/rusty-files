//! The content panel: column headers, the virtualized list, and its states.

use super::{fade_in, glide, icon, state_message, text_button};
use crate::icons;
use crate::tab::LoadState;
use crate::tab::ViewMode;
use crate::theme::{self, Theme};
use crate::ui::menu::DragPreview;
use crate::workspace::{CONTEXT_LIST, Workspace};
use bolt_core::format::{human_size, kind_label, local_datetime};
use bolt_core::{ListError, SortKey};
use gpui_kit::base::Scrollbar;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::*;

/// Rows being dragged: the row the drag started on; the selection is looked up on drop.
pub struct DraggedRows {
    entry: u32,
    label: SharedString,
}

impl DraggedRows {
    pub fn entry(&self) -> u32 {
        self.entry
    }
}
use std::ops::Range;

impl Workspace {
    /// One pane of files: the tab at `tab_ix`. `panes` is how many share the window.
    pub(crate) fn render_content(
        &mut self,
        tab_ix: usize,
        panes: usize,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.layout_grid(tab_ix, panes, window);
        self.sync_columns(tab_ix, cx);
        let tab = &self.tabs[tab_ix];
        let is_active = tab_ix == self.active;
        let nav_seq = tab.nav_seq;
        let slow_load =
            matches!(tab.state, LoadState::Loading { .. }) && tab.load_started.elapsed() >= theme::LOADING_BAR_DELAY;
        let show_header = tab.view_mode == ViewMode::List && !tab.is_page();
        let columns = tab.view_mode == ViewMode::Columns;
        let body: AnyElement = match &tab.state {
            _ if tab.bin => fade_in("bin", div().size_full().child(self.render_bin(t, cx)), t),
            _ if tab.home => fade_in("home", div().size_full().child(self.render_home(t, cx)), t),
            LoadState::Failed(error) => fade_in("state-error", self.render_error(tab_ix, error, t, cx), t),
            LoadState::Loading { .. } if tab.listing_generation != tab.generation && tab.row_count() == 0 => {
                super::pulse("skeleton-pulse", self.render_skeleton(t), t)
            }
            LoadState::Ready if tab.row_count() == 0 => {
                if tab.listing.is_empty() {
                    fade_in(
                        "state-empty",
                        state_message(icons::EMPTY, "This folder is empty", "Nothing here yet.", t),
                        t,
                    )
                } else {
                    state_message(
                        icons::NO_RESULTS,
                        "No matches",
                        format!(
                            "Nothing in this folder matches \u{201C}{}\u{201D}. Press Esc to clear.",
                            tab.filter
                        ),
                        t,
                    )
                    .into_any_element()
                }
            }
            _ if tab.view_mode.is_cells() => self.render_grid(tab_ix, t, cx).into_any_element(),
            _ => self.render_list(tab_ix, t, cx).into_any_element(),
        };

        let focused_ring = t.focus_ring;
        div()
            .id(("content", tab_ix))
            .when(is_active, |el| {
                el.key_context(CONTEXT_LIST).track_focus(&self.list_focus)
            })
            // A press anywhere in a pane makes it the active one, before anything else reacts.
            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| this.activate_tab(tab_ix, window, cx)))
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_menu(None, event.position, event.modifiers, window, cx);
                }),
            )
            // Empty space: a press clears the selection, a drag selects with a box.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.blank_pressed(tab_ix, event, window, cx)
                }),
            )
            // Ctrl+wheel changes the grid's icon size instead of scrolling.
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                if event.modifiers.control && this.tab().view_mode == ViewMode::Grid {
                    cx.stop_propagation();
                    let up = event.delta.pixel_delta(theme::ROW_HEIGHT).y > px(0.);
                    this.step_icon_size(Some(if up { 1 } else { -1 }), cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.marquee_moved(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.marquee_ended(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.marquee_ended(cx)))
            .on_drop(cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
                // Files from another app, dropped on the list itself: into this folder.
                if !std::mem::take(&mut this.drop_taken)
                    && let Some(dest) = this.tabs.get(tab_ix).map(|t| t.path.clone())
                {
                    this.drop_paths(dropped.paths().to_vec(), dest, window.modifiers().control, cx);
                }
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedRows, window, cx| {
                // Rows dragged across from the other pane: into this pane's folder.
                let taken = std::mem::take(&mut this.drop_taken);
                if let Some(dest) = this.tabs.get(tab_ix).map(|t| t.path.clone())
                    && !taken
                    && dest != this.tab().path
                {
                    let sources = this.drag_entries(dragged.entry).into_iter().map(|(p, _)| p).collect();
                    this.drop_paths(sources, dest, window.modifiers().control, cx);
                }
            }))
            .bg(t.surface)
            .border(theme::BORDER)
            .border_color(t.border)
            .rounded(theme::RADIUS)
            .mr(theme::S2)
            .when(!self.sidebar_open && tab_ix == self.pane_tabs()[0], |el| {
                el.ml(theme::S2)
            })
            .focus_visible(move |s| s.border_color(focused_ring))
            .when(panes > 1 && is_active, |el| el.border_color(t.border_strong))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let k = &event.keystroke;
                if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
                    return;
                }
                if let Some(text) = k.key_char.as_deref()
                    && !text.is_empty()
                    && text.chars().all(|c| !c.is_control())
                    && text != " "
                {
                    this.type_ahead(text, cx);
                    cx.stop_propagation();
                }
            }))
            .when(show_header, |el| el.child(self.render_header(tab_ix, t, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(columns, |el| el.children(self.render_ancestor_columns(tab_ix, t, cx)))
                    .child(super::slide_in(
                        ("arrive", nav_seq),
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .relative()
                            .child(body)
                            .when(slow_load, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .right_0()
                                        .child(super::loading_bar(("loading-bar", tab_ix), t)),
                                )
                            }),
                        t,
                    )),
            )
    }

    /// Sizes every shown column to its contents and saves the widths.
    pub(crate) fn fit_all_columns(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.col_widths.len() {
            self.fit_column(ix);
        }
        self.save_settings(cx);
        cx.notify();
    }

    /// Makes a column as wide as its widest value among the first rows (an estimate from the text length).
    fn fit_column(&mut self, ix: usize) {
        let tab = self.tab();
        let listing = &tab.listing;
        let longest = (0..tab.view.order.len().min(theme::COL_FIT_ROWS))
            .filter_map(|row| tab.entry_at(row))
            .map(|entry_ix| {
                let entry = listing.entry(entry_ix as usize);
                column_text(ix, entry, listing.ext(entry_ix as usize)).chars().count()
            })
            .max();
        let label = theme::COL_LABELS[ix].chars().count();
        self.col_widths[ix] = match longest {
            // Room for the text, the cell's padding on both sides and the sort arrow in the heading.
            Some(longest) => (theme::COL_FIT_CHAR * longest.max(label + 2) as f32 + theme::S2 * 2. + theme::COL_GRIP)
                .clamp(theme::COL_MIN, theme::COL_MAX),
            None => theme::COL_DEFAULTS[ix],
        };
    }

    fn render_header(&self, tab_ix: usize, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sort = self.tabs[tab_ix].sort;
        let shown = self.tabs[tab_ix].cols_shown;
        let (hover, pressed) = (t.hover, t.pressed);
        let cell = |id: &'static str, label: &'static str, key: Option<SortKey>, cx: &mut Context<Self>| {
            let active = key == Some(sort.key);
            div()
                .id(id)
                .h_full()
                .px(theme::S2)
                .flex()
                .items_center()
                .gap(theme::S1)
                .rounded(theme::RADIUS_INNER)
                .cursor_pointer()
                .role(Role::ColumnHeader)
                .text_color(if active { t.text } else { t.text_secondary })
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(key) = key {
                        this.sort_by(key, cx);
                    }
                }))
                .child(label)
                .when(active, |el| {
                    el.child(icon(
                        if sort.descending {
                            icons::SORT_DESC
                        } else {
                            icons::SORT_ASC
                        },
                        t.text_secondary,
                    ))
                })
        };
        let widths = self.col_widths;
        // The grip takes the first part of a column, so the label needs less padding to sit over the values.
        let label_inset = theme::S2 - theme::COL_GRIP;
        let line = t.border_strong;
        // The strip on a column's left edge: drag to resize, double-click for the default width.
        let grip = |ix: usize, cx: &mut Context<Self>| {
            div()
                .id(("col-grip", ix))
                .flex_none()
                .h_full()
                .w(theme::COL_GRIP)
                .cursor_col_resize()
                .flex()
                .justify_center()
                .child(div().w(theme::BORDER).h_full().bg(line))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.item_pressed = true;
                        if event.click_count >= 2 {
                            this.fit_column(ix);
                            this.save_settings(cx);
                        } else {
                            this.col_drag = Some((ix, event.position.x, this.col_widths[ix]));
                        }
                        cx.notify();
                    }),
                )
                .on_click(|_, _, cx| cx.stop_propagation())
        };
        let mut header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::HEADER_HEIGHT)
            // Same horizontal inset as a row: outer gap + selection border + inner padding.
            .px(theme::S4 + theme::BORDER)
            .pr(theme::S4 + theme::BORDER + theme::LIST_GUTTER)
            .py(theme::S1)
            .text_size(theme::TEXT_SMALL)
            .border_b(theme::BORDER)
            .border_color(t.border)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.item_pressed = true;
                    this.open_columns_menu(event.position, window, cx);
                }),
            )
            // Name header lines up with row text, past the icon and its gap.
            .child(
                cell("col-name", "Name", Some(SortKey::Name), cx)
                    .flex_1()
                    .min_w_0()
                    .pl(theme::ICON + theme::S2),
            );
        let keys = [
            Some(SortKey::Modified),
            Some(SortKey::Kind),
            Some(SortKey::Size),
            Some(SortKey::Created),
            None,
            None,
            None,
        ];
        let ids = [
            "col-modified",
            "col-kind",
            "col-size",
            "col-created",
            "col-attrs",
            "col-dimensions",
            "col-authors",
        ];
        for ix in (0..theme::COLS).filter(|ix| shown[*ix]) {
            let label = cell(ids[ix], theme::COL_LABELS[ix], keys[ix], cx)
                .w(widths[ix] - theme::COL_GRIP)
                .flex_none();
            // Size is a number: it sits at the right of its column.
            let label = if ix == 2 {
                label.justify_end()
            } else {
                label.pl(label_inset)
            };
            header = header.child(grip(ix, cx)).child(label);
        }
        header
    }

    /// Works out how many tiles fit across the content panel.
    fn layout_grid(&mut self, tab_ix: usize, panes: usize, window: &Window) {
        let sidebar = if self.sidebar_open {
            theme::SIDEBAR_WIDTH
        } else {
            theme::S2
        };
        let preview = if self.preview_open {
            theme::PREVIEW_WIDTH + theme::S2
        } else {
            px(0.)
        };
        let width = (window.viewport_size().width - sidebar - preview) / panes as f32 - theme::S2 - theme::S4;
        let cell = self.cell_size(self.tabs[tab_ix].view_mode, width).0;
        let cols = ((width / cell).floor() as usize).max(1);
        self.tabs[tab_ix].grid_cols = cols;
        // Columns give way to the name when the pane is narrow: Type first, then Date, then Size.
        let room = width - theme::LIST_GUTTER - (theme::S4 + theme::BORDER) * 2. - theme::COL_NAME_MIN;
        // Only the wanted columns take room. They are let in by importance: Size, Date modified,
        // Type, then the optional ones.
        let wanted = self.cols_wanted;
        let mut shown = [false; theme::COLS];
        let mut used = px(0.);
        for ix in [2, 0, 1, 3, 4, 5, 6] {
            if wanted[ix] && used + self.col_widths[ix] <= room {
                used += self.col_widths[ix];
                shown[ix] = true;
            } else if wanted[ix] {
                break;
            }
        }
        self.tabs[tab_ix].cols_shown = shown;
    }

    fn render_grid(&self, tab_ix: usize, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = &self.tabs[tab_ix];
        let cols = tab.cols();
        let lines = tab.row_count().div_ceil(cols);
        let scroll = tab.scroll.clone();
        let layer = self.glide_layer(glide::grid(tab_ix), t.hover, theme::RADIUS, t);
        let t = t.clone();
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .on_scroll(cx.listener(move |this, _, _, cx| {
                // The tiles move under a still pointer; the highlight returns with the next move.
                if this.glides.follow(glide::grid(tab_ix), None) {
                    cx.notify();
                }
            }))
            .child(layer)
            .child(self.glides.probe(glide::area(tab_ix), 0))
            .child(
                uniform_list(
                    "tiles",
                    lines,
                    cx.processor(move |this, range: Range<usize>, _window, cx| {
                        this.render_tile_lines(tab_ix, range, cols, &t, cx)
                    }),
                )
                .track_scroll(&scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&scroll))
    }

    /// Builds only the lines of tiles that are on screen.
    fn render_tile_lines(
        &self,
        tab_ix: usize,
        range: Range<usize>,
        cols: usize,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(tab) = self.tabs.get(tab_ix) else {
            return Vec::new();
        };
        let selected_label: SharedString = format!("{} items", tab.selection.count()).into();
        let workspace = cx.entity().downgrade();
        let listing = &tab.listing;
        let mode = tab.view_mode;
        let size = if mode == ViewMode::Gallery {
            theme::GALLERY_PERCENT
        } else {
            self.icon_size
        };
        let (cell_w, cell_h) = self.cell_size(mode, px(0.));
        let mut lines = Vec::with_capacity(range.len());
        for line in range {
            let mut line_el = div().w_full().h(cell_h).px(theme::S2).flex();
            for row in line * cols..((line + 1) * cols).min(tab.row_count()) {
                let Some(entry_ix) = tab.entry_at(row) else { continue };
                let entry = *listing.entry(entry_ix as usize);
                let selected = tab.selection.contains(entry_ix);
                let is_cursor = tab.cursor == Some(entry_ix);
                let name: SharedString = self
                    .shown_name(listing.name_string(entry_ix as usize), entry.is_dir())
                    .into();
                let ext = listing.ext(entry_ix as usize);
                let (soft, soft_hover, ring) = (t.accent_soft, t.accent_soft_hover, t.focus_ring);

                // Pictures get a thumbnail, unless that would download a cloud file or decode a huge one.
                let picture = !entry.is_dir()
                    && !entry.is_cloud_placeholder()
                    && entry.size <= theme::THUMBNAIL_MAX_BYTES
                    && icons::is_picture(ext);
                let (thumb, glyph_size) = match mode {
                    ViewMode::Grid | ViewMode::Gallery => (
                        theme::tile(theme::TILE_THUMB, size),
                        theme::tile(theme::TILE_ICON, size),
                    ),
                    ViewMode::Compact => (theme::ICON, theme::ICON),
                    _ => (theme::CELL_THUMB, theme::CELL_ICON),
                };
                let art: AnyElement = if picture && mode != ViewMode::Compact {
                    img(tab.entry_path(entry_ix))
                        .size(thumb)
                        .rounded(theme::RADIUS_INNER)
                        .object_fit(ObjectFit::Cover)
                        .into_any_element()
                } else {
                    let glyph = match (entry.is_dir(), entry.is_link()) {
                        (true, true) => icons::FOLDER_LINK,
                        (true, false) => icons::FOLDER,
                        (false, true) => icons::FILE_LINK,
                        (false, false) => icons::for_extension(ext),
                    };
                    let color = if entry.is_dir() { t.folder } else { t.text_secondary };
                    Icon::default()
                        .path(glyph)
                        .size(glyph_size)
                        .text_color(color)
                        .into_any_element()
                };

                let face = div()
                    .size_full()
                    .flex()
                    .overflow_hidden()
                    .rounded(if mode == ViewMode::Compact {
                        theme::RADIUS_INNER
                    } else {
                        theme::RADIUS
                    })
                    .border(theme::BORDER)
                    .border_color(if is_cursor && !selected { ring } else { t.transparent })
                    .when(selected, |el| el.bg(soft).hover(move |s| s.bg(soft_hover)))
                    .child(self.glides.probe(glide::grid(tab_ix), row))
                    .when(entry.is_hidden(), |el| el.opacity(theme::DIM));
                // The second line of a tile or content row, and what Content shows at the right.
                let kind = || kind_label(entry.is_dir(), entry.is_link(), ext);
                let quiet = |text: String| {
                    div()
                        .text_size(theme::TEXT_CAPTION)
                        .text_color(t.text_secondary)
                        .truncate()
                        .child(text)
                };
                let face = match mode {
                    ViewMode::Grid | ViewMode::Gallery => face
                        .flex_col()
                        .items_center()
                        .gap(theme::S1)
                        .pt(theme::S2)
                        .px(theme::S1)
                        .child(div().h(thumb).flex().flex_none().items_center().child(art))
                        .child(
                            div()
                                .w_full()
                                .text_size(theme::TEXT_SMALL)
                                .text_center()
                                .line_clamp(2)
                                .child(name.clone()),
                        ),
                    ViewMode::Compact => face
                        .items_center()
                        .gap(theme::S2)
                        .px(theme::S2)
                        .child(div().flex_none().child(art))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(theme::TEXT_BODY)
                                .truncate()
                                .child(name.clone()),
                        ),
                    _ => {
                        let about = if !entry.is_dir() && mode == ViewMode::Tiles {
                            format!("{} \u{00B7} {}", kind(), human_size(entry.size))
                        } else {
                            kind()
                        };
                        face.items_center()
                            .gap(theme::S3)
                            .px(theme::S3)
                            .child(
                                div()
                                    .size(theme::CELL_THUMB)
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .child(art),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_size(theme::TEXT_BODY).truncate().child(name.clone()))
                                    .child(quiet(about)),
                            )
                            .when(mode == ViewMode::Content, |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .flex_col()
                                        .items_end()
                                        .child(quiet(local_datetime(entry.modified)))
                                        .when(!entry.is_dir(), |el| el.child(quiet(human_size(entry.size)))),
                                )
                            })
                    }
                };
                let tile = div()
                    .id(row)
                    .map(|el| {
                        if mode == ViewMode::Content {
                            el.flex_1().min_w_0()
                        } else {
                            el.w(cell_w)
                        }
                    })
                    .h_full()
                    .p(if matches!(mode, ViewMode::Grid | ViewMode::Gallery) {
                        theme::S1
                    } else {
                        theme::BORDER
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.glide_hover(glide::grid(tab_ix), row, *hovered && !selected, cx)
                    }))
                    .child(face)
                    .role(Role::ListItem)
                    .aria_label(name.clone())
                    .aria_selected(selected);
                let item = ItemInfo {
                    tab_ix,
                    row,
                    entry_ix,
                    is_dir: entry.is_dir(),
                    selected,
                    name,
                };
                line_el = line_el.child(self.item_handlers(tile, item, &workspace, &selected_label, soft, cx));
            }
            lines.push(line_el.into_any_element());
        }
        lines
    }

    fn render_list(&self, tab_ix: usize, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = &self.tabs[tab_ix];
        let count = tab.row_count();
        let scroll = tab.scroll.clone();
        // One highlight for the whole list, moved to the row under the pointer.
        let glide = tab.hover;
        let gutter = if tab.view_mode != ViewMode::Columns {
            theme::LIST_GUTTER
        } else {
            px(0.)
        };
        let offset = scroll.0.borrow().base_handle.offset().y;
        let row_h = self.row_height();
        let top_of = move |row: usize| row_h * row as f32 + offset;
        let highlight = glide.row.filter(|row| *row < count).map(|row| {
            let (to, from) = (top_of(row), glide.from.filter(|r| *r < count).map(top_of));
            div()
                .absolute()
                .left(theme::S2)
                .right(theme::S2 + gutter)
                .h(row_h)
                .rounded(theme::RADIUS_INNER)
                .bg(t.hover)
                .with_animation(
                    ("row-glide", glide.seq),
                    Animation::new(t.fast().max(theme::MOTION_OFF)).with_easing(ease_out_quint()),
                    move |el, progress| match from {
                        Some(from) => el.top(from + (to - from) * progress),
                        None => el.top(to).opacity(progress),
                    },
                )
        });
        let t = t.clone();
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(self.glides.probe(glide::area(tab_ix), 0))
            .on_scroll(cx.listener(move |this, _, _, cx| {
                // The rows move under a still pointer; the highlight returns with the next move.
                if let Some(tab) = this.tabs.get_mut(tab_ix)
                    && tab.hover.row.take().is_some()
                {
                    tab.hover.from = None;
                    tab.hover.seq += 1;
                    cx.notify();
                }
            }))
            .children(highlight)
            .child(
                uniform_list(
                    "rows",
                    count,
                    cx.processor(move |this, range: Range<usize>, _window, cx| this.render_rows(tab_ix, range, &t, cx)),
                )
                .track_scroll(&scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&scroll))
    }

    /// Builds only the rows that are on screen.
    fn render_rows(&self, tab_ix: usize, range: Range<usize>, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(tab) = self.tabs.get(tab_ix) else {
            return Vec::new();
        };
        let list_focused = tab_ix == self.active;
        let details = tab.view_mode != ViewMode::Columns;
        let widths = self.col_widths;
        let shown = tab.cols_shown;
        // Details view keeps empty space at the right, as a place to click that is not a file.
        let gutter = if details { theme::LIST_GUTTER } else { px(0.) };
        let selected_label: SharedString = format!("{} items", tab.selection.count()).into();
        let mark_inset = self.row_height() * theme::SELECT_MARK_INSET;
        let workspace = cx.entity().downgrade();
        // Rows of a folder that has just opened arrive one after another; later rows just appear.
        let arriving = !t.reduced_motion && tab.arrived.elapsed() < theme::CASCADE_WINDOW;
        let (nav_seq, settle) = (tab.nav_seq, t.base());
        let cascade = |row: usize, element: Div| -> AnyElement {
            if !arriving || row >= theme::CASCADE_ROWS {
                return element.into_any_element();
            }
            let delay = theme::CASCADE_STEP * row as u32;
            let total = delay + settle;
            let start = delay.as_secs_f32() / total.as_secs_f32();
            element
                .with_animation(
                    ElementId::NamedInteger("row-in".into(), nav_seq.wrapping_mul(64).wrapping_add(row as u64)),
                    Animation::new(total),
                    move |el, p| {
                        let shown = ease_out_quint()(((p - start) / (1. - start)).clamp(0., 1.));
                        el.opacity(shown).pl(theme::MOTION_RISE * (1. - shown))
                    },
                )
                .into_any_element()
        };
        let mut rows = Vec::with_capacity(range.len());
        for row in range {
            let Some(entry_ix) = tab.entry_at(row) else {
                // A group heading takes a row of its own; anything else has gone since the range was taken.
                let heading = tab.view.group_at(row).map(|group| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .mx(theme::S4 + theme::BORDER)
                        .px(theme::S2)
                        .flex()
                        .items_end()
                        .pb(theme::S1)
                        .gap(theme::S2)
                        .text_size(theme::TEXT_SMALL)
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.accent)
                                .child(group.label.clone()),
                        )
                        .child(div().text_color(t.text_disabled).child(group.count.to_string()))
                });
                rows.push(
                    div()
                        .h(self.row_height())
                        .pr(gutter)
                        .flex()
                        .children(heading)
                        .into_any_element(),
                );
                continue;
            };
            let listing = &tab.listing;
            let entry = *listing.entry(entry_ix as usize);
            let selected = tab.selection.contains(entry_ix);
            let is_cursor = tab.cursor == Some(entry_ix);
            let flash = tab
                .flash
                .filter(|(flashed, _)| *flashed == entry_ix && !t.reduced_motion);
            let dim = entry.is_hidden();

            let glyph = match (entry.is_dir(), entry.is_link()) {
                (true, true) => icons::FOLDER_LINK,
                (true, false) => icons::FOLDER,
                (false, true) => icons::FILE_LINK,
                (false, false) => icons::for_extension(listing.ext(entry_ix as usize)),
            };
            let glyph_color = if entry.is_dir() { t.folder } else { t.text_secondary };
            let full_name = listing.name_string(entry_ix as usize);
            let name_for_drag: SharedString = full_name.clone().into();
            let name = self.shown_name(full_name, entry.is_dir());
            let (soft, soft_hover, ring) = (t.accent_soft, t.accent_soft_hover, t.focus_ring);
            let secondary = if dim {
                t.dimmed(t.text_secondary)
            } else {
                t.text_secondary
            };

            // A box to add or remove this item without touching the rest of the selection.
            let check = (details && self.check_boxes).then(|| {
                div()
                    .id(("check", row))
                    .flex_none()
                    .size(theme::CHECK_SIZE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::S1)
                    .border(theme::BORDER)
                    .border_color(if selected { t.accent } else { t.border_strong })
                    .when(selected, |el| el.bg(t.accent))
                    .text_size(theme::TEXT_CAPTION)
                    .text_color(t.on_accent)
                    .role(Role::CheckBox)
                    .aria_label("Select")
                    .when(selected, |el| el.child("\u{2713}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.item_pressed = true;
                            // The row under the box must not also treat this as a press on itself.
                            this.check_pressed = true;
                            if this.active != tab_ix {
                                this.activate_tab(tab_ix, window, cx);
                            }
                            let toggle = Modifiers {
                                control: true,
                                ..Modifiers::default()
                            };
                            this.row_pressed(row, toggle, window, cx);
                        }),
                    )
            });
            let item = ItemInfo {
                tab_ix,
                row,
                entry_ix,
                is_dir: entry.is_dir(),
                selected,
                name: name_for_drag,
            };
            rows.push(cascade(
                row,
                div().h(self.row_height()).pr(gutter).child(
                    self.item_handlers(
                        div()
                            .id(row)
                            .h_full()
                            .px(theme::S2)
                            .on_hover(
                                cx.listener(move |this, hovered: &bool, _, cx| {
                                    this.hover_row(tab_ix, row, *hovered, cx)
                                }),
                            )
                            .child(
                                div()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .px(theme::S2)
                                    .rounded(theme::RADIUS_INNER)
                                    .border(theme::BORDER)
                                    .border_color(if is_cursor && list_focused && !selected {
                                        ring
                                    } else {
                                        t.transparent
                                    })
                                    .relative()
                                    .when(selected, |el| el.bg(soft))
                                    .when(selected, |el| el.hover(move |s| s.bg(soft_hover)))
                                    .when(selected, |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .top(mark_inset)
                                                .bottom(mark_inset)
                                                .w(theme::SELECT_MARK_WIDTH)
                                                .rounded(theme::SELECT_MARK_WIDTH)
                                                .bg(t.accent),
                                        )
                                    })
                                    .children(flash.map(|(_, seq)| {
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .rounded(theme::RADIUS_INNER)
                                            .bg(t.accent)
                                            .with_animation(
                                                ("flash", seq),
                                                Animation::new(theme::FLASH),
                                                |el, progress| el.opacity(theme::flash_strength(progress)),
                                            )
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .gap(theme::S2)
                                            .children(check)
                                            .child(
                                                icon(glyph, if dim { t.dimmed(glyph_color) } else { glyph_color })
                                                    .flex_none(),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_color(if dim { t.dimmed(t.text) } else { t.text })
                                                    .child(name),
                                            )
                                            .when(entry.is_cloud_placeholder(), |el| {
                                                el.child(icon(icons::CLOUD, t.text_disabled).flex_none())
                                            }),
                                    )
                                    .children((details && shown[0]).then(|| {
                                        div()
                                            .w(widths[0])
                                            .flex_none()
                                            .px(theme::S2)
                                            .truncate()
                                            .text_color(secondary)
                                            .child(local_datetime(entry.modified))
                                    }))
                                    .children((details && shown[1]).then(|| {
                                        div()
                                            .w(widths[1])
                                            .flex_none()
                                            .px(theme::S2)
                                            .truncate()
                                            .text_color(secondary)
                                            .child(kind_label(
                                                entry.is_dir(),
                                                entry.is_link(),
                                                listing.ext(entry_ix as usize),
                                            ))
                                    }))
                                    .children((details && shown[2]).then(|| {
                                        div()
                                            .w(widths[2])
                                            .flex_none()
                                            .px(theme::S2)
                                            .flex()
                                            .justify_end()
                                            .text_color(secondary)
                                            .when(!entry.is_dir(), |el| el.child(human_size(entry.size)))
                                            .when(entry.is_dir(), |el| {
                                                match tab.folder_sizes.get(listing.name(entry_ix as usize)) {
                                                    Some(size) if size.unreadable > 0 => {
                                                        el.child(format!("\u{2265} {}", human_size(size.bytes)))
                                                    }
                                                    Some(size) => el.child(human_size(size.bytes)),
                                                    None if tab.sizing && !entry.is_link() => el.child("\u{2026}"),
                                                    None => el,
                                                }
                                            })
                                    }))
                                    .children((3..theme::COLS).filter(|ix| details && shown[*ix]).map(|ix| {
                                        div()
                                            .w(widths[ix])
                                            .flex_none()
                                            .px(theme::S2)
                                            .truncate()
                                            .text_color(secondary)
                                            .child(if ix >= theme::COL_FIRST_READ {
                                                let read = tab.props.get(listing.name(entry_ix as usize));
                                                read.map(|(dimensions, authors)| {
                                                    if ix == theme::COL_FIRST_READ {
                                                        dimensions
                                                    } else {
                                                        authors
                                                    }
                                                    .clone()
                                                })
                                                .unwrap_or_default()
                                            } else {
                                                column_text(ix, &entry, listing.ext(entry_ix as usize))
                                            })
                                    }))
                                    .when(!details && entry.is_dir(), |el| {
                                        el.child(icon(icons::CHEVRON_RIGHT, t.text_disabled).flex_none())
                                    }),
                            ),
                        item,
                        &workspace,
                        &selected_label,
                        soft,
                        cx,
                    ),
                ),
            ));
        }
        rows
    }

    fn render_skeleton(&self, t: &Theme) -> Div {
        let mut col = div().size_full().flex().flex_col().overflow_hidden();
        for i in 0..12usize {
            col = col.child(
                div()
                    .h(theme::ROW_HEIGHT)
                    .px(theme::S4)
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .child(div().size(theme::ICON).rounded(theme::S1).bg(t.skeleton))
                    .child(
                        div()
                            .h(theme::S2)
                            .w(px(120. + ((i * 53) % 160) as f32))
                            .rounded(theme::S1)
                            .bg(t.skeleton),
                    ),
            );
        }
        col
    }

    fn render_error(&self, tab_ix: usize, error: &ListError, t: &Theme, cx: &mut Context<Self>) -> Div {
        let can_up = self.tabs[tab_ix].path.parent().is_some();
        let (glyph, title, detail): (_, &str, String) = match error {
            ListError::AccessDenied => (
                icons::LOCK,
                "You don\u{2019}t have access to this folder",
                "Windows denied permission to read it. Rusty Files never elevates itself.".into(),
            ),
            ListError::NotFound => (
                icons::ERROR,
                "This folder doesn\u{2019}t exist",
                "It may have been moved, renamed or deleted.".into(),
            ),
            ListError::Unavailable => (
                icons::ERROR,
                "This location isn\u{2019}t available",
                "The drive may be disconnected or the network unreachable.".into(),
            ),
            ListError::NotADirectory => (
                icons::ERROR,
                "This isn\u{2019}t a folder",
                "The path points to a file.".into(),
            ),
            other => (icons::ERROR, "Couldn\u{2019}t open this folder", other.to_string()),
        };
        state_message(glyph, title, detail, t).child(
            div()
                .flex()
                .gap(theme::S2)
                .child(
                    text_button("retry", "Try again", t)
                        .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
                )
                .when(can_up, |el| {
                    el.child(
                        text_button("error-up", "Go up", t)
                            .on_click(cx.listener(|this, _, window, cx| this.go_up(window, cx))),
                    )
                }),
        )
    }
}

/// What the shared mouse, drag and drop handlers need to know about an item.
#[derive(Clone)]
struct ItemInfo {
    tab_ix: usize,
    row: usize,
    entry_ix: u32,
    is_dir: bool,
    selected: bool,
    name: SharedString,
}

impl Workspace {
    /// Click, double-click, right-click, drag and drop: the same for list rows and grid tiles.
    fn item_handlers(
        &self,
        el: Stateful<Div>,
        item: ItemInfo,
        workspace: &WeakEntity<Workspace>,
        selected_label: &SharedString,
        soft: Hsla,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ItemInfo {
            tab_ix,
            row,
            entry_ix,
            is_dir,
            selected,
            name: name_for_drag,
        } = item;
        el.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.item_pressed = true;
                if std::mem::take(&mut this.check_pressed) {
                    return;
                }
                let plain = !event.modifiers.shift && !event.modifiers.control;
                if event.click_count >= 2 {
                    this.open_row(row, window, cx);
                } else if plain && selected {
                    // Keep a multi-selection while it may be dragged.
                    this.focus_list(window, cx);
                    this.pending_collapse = Some(row);
                } else {
                    this.row_pressed(row, event.modifiers, window, cx);
                }
            }),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            if this.pending_collapse.take() == Some(row) {
                this.row_pressed(row, Modifiers::default(), window, cx);
            }
            // In column view a folder opens as the next column as soon as it is picked.
            let columns = this.tab().view_mode == ViewMode::Columns;
            if !window.modifiers().modified() && ((is_dir && columns) || (this.single_click && !columns)) {
                this.open_row(row, window, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.open_menu(Some(row), event.position, event.modifiers, window, cx);
            }),
        )
        // Middle-click a folder: open it in a new tab.
        .when(is_dir, |el| {
            el.on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(path) = this.tabs.get(tab_ix).and_then(|t| Some(t.entry_path(t.entry_at(row)?))) {
                        this.open_tab(path, window, cx);
                    }
                }),
            )
        })
        .on_drag(
            DraggedRows {
                entry: entry_ix,
                label: if selected && selected_label.as_ref() != "1 items" {
                    selected_label.clone()
                } else {
                    name_for_drag
                },
            },
            |dragged, _, _, cx| {
                cx.new(|_| DragPreview {
                    label: dragged.label.clone(),
                })
            },
        )
        .external_drag_payload({
            let workspace = workspace.clone();
            move |dragged: &DraggedRows, _, cx| {
                let entries = workspace.upgrade()?.read(cx).drag_entries(dragged.entry);
                Some(ExternalDragPayload::Files(FileDragPaths::new(entries)))
            }
        })
        .when(is_dir, |el| {
            el.drag_over::<DraggedRows>(move |s, _, _, _| s.bg(soft))
                .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(soft))
                .on_drop(cx.listener(move |this, dragged: &DraggedRows, window, cx| {
                    this.drop_taken = true;
                    let sources: Vec<_> = this.drag_entries(dragged.entry).into_iter().map(|(p, _)| p).collect();
                    if let Some(dest) = this.tabs.get(tab_ix).and_then(|t| Some(t.entry_path(t.entry_at(row)?))) {
                        this.drop_paths(sources, dest, window.modifiers().control, cx);
                    }
                }))
                .on_drop(cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
                    this.drop_taken = true;
                    if let Some(dest) = this.tabs.get(tab_ix).and_then(|t| Some(t.entry_path(t.entry_at(row)?))) {
                        this.drop_paths(dropped.paths().to_vec(), dest, window.modifiers().control, cx);
                    }
                }))
        })
    }
}

/// What a column of the details list shows for an entry, as text (folder sizes aside).
fn column_text(ix: usize, entry: &bolt_core::Entry, ext: &[u16]) -> String {
    match ix {
        0 => local_datetime(entry.modified),
        1 => kind_label(entry.is_dir(), entry.is_link(), ext),
        2 if entry.is_dir() => String::new(),
        2 => human_size(entry.size),
        3 if entry.created == 0 => String::new(),
        3 => local_datetime(entry.created),
        _ => bolt_core::format::attributes_label(entry.attrs),
    }
}
