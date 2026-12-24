//! Selecting by dragging a box over empty space in the file list or grid.

use super::glide;
use crate::tab::ViewMode;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use gpui_kit::prelude::*;
use gpui_kit::*;

pub struct Marquee {
    tab_ix: usize,
    /// Where the press landed, in window coordinates, and how far the list was scrolled then.
    start: Point<Pixels>,
    start_scroll: Pixels,
    current: Point<Pixels>,
    /// What was selected before (kept when Ctrl is held).
    base: Vec<u32>,
    /// False until the pointer has moved far enough to count as a drag.
    dragging: bool,
}

impl Workspace {
    fn list_area(&self, tab_ix: usize) -> Option<Bounds<Pixels>> {
        self.glides.place(glide::area(tab_ix), 0)
    }

    fn list_scroll(&self, tab_ix: usize) -> Pixels {
        self.tabs
            .get(tab_ix)
            .map_or(px(0.), |tab| tab.scroll.0.borrow().base_handle.offset().y)
    }

    /// A left press in a pane. Presses on items are theirs; one on empty space
    /// clears the selection and may become a box selection.
    pub(crate) fn blank_pressed(
        &mut self,
        tab_ix: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.item_pressed) {
            return;
        }
        let Some(area) = self.list_area(tab_ix) else { return };
        // The strip at the far right belongs to the scrollbar.
        let usable = Bounds::new(
            area.origin,
            size(area.size.width - theme::SCROLLBAR_STRIP, area.size.height),
        );
        if !usable.contains(&event.position) {
            return;
        }
        self.focus_list(window, cx);
        let keep = event.modifiers.control || event.modifiers.shift;
        let start_scroll = self.list_scroll(tab_ix);
        let Some(tab) = self.tabs.get_mut(tab_ix) else { return };
        if !matches!(tab.view_mode, ViewMode::List | ViewMode::Grid) {
            return;
        }
        let base = if keep {
            tab.selection.iter().collect()
        } else {
            Vec::new()
        };
        if !keep {
            tab.selection.clear();
            tab.anchor = None;
        }
        self.marquee = Some(Marquee {
            tab_ix,
            start: event.position,
            start_scroll,
            current: event.position,
            base,
            dragging: false,
        });
        cx.notify();
    }

    pub(crate) fn marquee_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        // A column edge being dragged: the column grows as its left edge moves left.
        if let Some((ix, start_x, start_width)) = self.col_drag {
            if event.pressed_button == Some(MouseButton::Left) {
                let width = (start_width + (start_x - event.position.x)).clamp(theme::COL_MIN, theme::COL_MAX);
                if self.col_widths[ix] != width {
                    self.col_widths[ix] = width;
                    cx.notify();
                }
            } else {
                self.col_drag = None;
                self.save_settings(cx);
            }
            return;
        }
        let Some(marquee) = &mut self.marquee else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.marquee = None;
            cx.notify();
            return;
        }
        marquee.current = event.position;
        let starting = !marquee.dragging;
        self.marquee_update(cx);
        // Once the drag is under way, keep the list scrolling while the pointer rests at an edge.
        if starting && self.marquee.as_ref().is_some_and(|m| m.dragging) {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(theme::MARQUEE_SCROLL_TICK).await;
                    let going = this.update(cx, |this, cx| this.marquee_scroll(cx)).unwrap_or(false);
                    if !going {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// One step of scrolling during a box selection. False once the drag is over.
    fn marquee_scroll(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(marquee) = self.marquee.as_ref().filter(|m| m.dragging) else {
            return false;
        };
        let (tab_ix, pointer) = (marquee.tab_ix, marquee.current);
        let (Some(area), Some(tab)) = (self.list_area(tab_ix), self.tabs.get(tab_ix)) else {
            return false;
        };
        // Faster the further the pointer is past the edge zone; nothing in the middle.
        let edge = theme::MARQUEE_SCROLL_EDGE;
        let push = if pointer.y < area.top() + edge {
            (area.top() + edge - pointer.y) / edge
        } else if pointer.y > area.bottom() - edge {
            -((pointer.y - (area.bottom() - edge)) / edge)
        } else {
            0.
        };
        if push != 0. {
            let handle = tab.scroll.0.borrow().base_handle.clone();
            let (offset, limit) = (handle.offset(), handle.max_offset());
            let y = (offset.y + theme::MARQUEE_SCROLL_STEP * push.clamp(-3., 3.)).clamp(-limit.y, px(0.));
            if y != offset.y {
                handle.set_offset(point(offset.x, y));
                self.marquee_update(cx);
            }
        }
        true
    }

    /// Selects what the box covers now.
    fn marquee_update(&mut self, cx: &mut Context<Self>) {
        let Some(marquee) = &mut self.marquee else { return };
        let moved = marquee.current - marquee.start;
        if !marquee.dragging && moved.x.abs().max(moved.y.abs()) < theme::DRAG_THRESHOLD {
            return;
        }
        marquee.dragging = true;
        let tab_ix = marquee.tab_ix;
        let (start, start_scroll, current) = (marquee.start, marquee.start_scroll, marquee.current);
        let base = marquee.base.clone();
        let Some(area) = self.list_area(tab_ix) else { return };
        let scroll = self.list_scroll(tab_ix);
        let icon_size = self.icon_size;
        let row_h = self.row_height();
        let (tile_w, tile_h) = (
            theme::tile(theme::TILE_WIDTH, icon_size),
            theme::tile(theme::TILE_HEIGHT, icon_size),
        );
        let Some(tab) = self.tabs.get_mut(tab_ix) else { return };

        // Both ends in the list's own coordinates, so scrolling mid-drag keeps the start in place.
        let top = (start.y - area.top() - start_scroll).min(current.y - area.top() - scroll);
        let bottom = (start.y - area.top() - start_scroll).max(current.y - area.top() - scroll);
        let (left, right) = (
            start.x.min(current.x) - area.left(),
            start.x.max(current.x) - area.left(),
        );
        let count = tab.row_count();
        tab.selection.clear();
        for entry in base {
            tab.selection.insert(entry);
        }
        if bottom >= px(0.) && count > 0 {
            let index = |value: Pixels, step: Pixels| (value.max(px(0.)) / step).floor() as usize;
            let rows: Vec<usize> = match tab.view_mode {
                ViewMode::Grid => {
                    let cols = tab.cols();
                    let (first_col, last_col) = (
                        index(left - theme::S2, tile_w),
                        index(right - theme::S2, tile_w).min(cols - 1),
                    );
                    let (first, last) = (index(top, tile_h), index(bottom, tile_h));
                    (first..=last.min(count.div_ceil(cols).saturating_sub(1)))
                        .flat_map(|line| (first_col..=last_col).map(move |col| line * cols + col))
                        .filter(|row| *row < count && right >= theme::S2)
                        .collect()
                }
                _ => {
                    let (first, last) = (index(top, row_h), index(bottom, row_h));
                    (first..=last.min(count - 1)).collect()
                }
            };
            for row in rows {
                if let Some(entry) = tab.entry_at(row) {
                    tab.selection.insert(entry);
                    tab.cursor = Some(entry);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn marquee_ended(&mut self, cx: &mut Context<Self>) {
        if self.col_drag.take().is_some() {
            self.save_settings(cx);
        }
        if self.marquee.take().is_some() {
            cx.notify();
        }
    }

    /// The box itself, drawn over the list while dragging.
    pub(crate) fn render_marquee(&self, t: &Theme) -> Option<impl IntoElement + use<>> {
        let marquee = self.marquee.as_ref().filter(|m| m.dragging)?;
        let area = self.list_area(marquee.tab_ix)?;
        // The start scrolls with the list; the box is clipped to the list's area.
        let start_y = marquee.start.y + (self.list_scroll(marquee.tab_ix) - marquee.start_scroll);
        let left = marquee.start.x.min(marquee.current.x).max(area.left());
        let right = marquee.start.x.max(marquee.current.x).min(area.right());
        let top = start_y.min(marquee.current.y).max(area.top());
        let bottom = start_y.max(marquee.current.y).min(area.bottom());
        Some(
            div()
                .absolute()
                .left(left)
                .top(top)
                .w((right - left).max(px(0.)))
                .h((bottom - top).max(px(0.)))
                .rounded(theme::RADIUS_INNER)
                .bg(t.accent_soft)
                .border(theme::BORDER)
                .border_color(t.accent),
        )
    }
}
