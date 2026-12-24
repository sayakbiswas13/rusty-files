//! One highlight per group of items that glides to whichever item is hovered
//! or active, instead of each item lighting up on its own.
//!
//! Items report where they were painted; the highlight is drawn once, in a
//! layer behind them, and animates from the previous item's place to the next.

use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

/// A set of items that share one highlight: a name, and a number for sets that repeat (one per pane).
pub type Group = (&'static str, usize);
pub const MENU: Group = ("glide-menu", 0);
pub const SIDEBAR: Group = ("glide-sidebar", 0);
pub const TABS: Group = ("glide-tabs", 0);
pub const PALETTE: Group = ("glide-palette", 0);
pub const fn grid(tab_ix: usize) -> Group {
    ("glide-grid", tab_ix)
}

/// The area a pane's list or grid occupies, reported for box selection.
pub const fn area(tab_ix: usize) -> Group {
    ("list-area", tab_ix)
}

/// The key under which a group's own layer reports its place.
const FRAME: usize = usize::MAX;
type Rects = HashMap<(Group, usize), Bounds<Pixels>>;

#[derive(Clone, Copy, Default)]
struct Glide {
    to: Option<usize>,
    /// Where it glides from; `None` makes it fade in.
    from: Option<usize>,
    /// The item it last left and when, to tell a move between items from a fresh arrival.
    left: Option<(usize, Instant)>,
    seq: u64,
}

#[derive(Default)]
pub struct Glides {
    /// Filled while painting, read at the start of the next render.
    painted: Rc<RefCell<Rects>>,
    rects: Rects,
    state: HashMap<Group, Glide>,
    seq: u64,
}

impl Glides {
    /// Call at the start of a render: takes the places items were painted at last frame.
    pub fn begin_frame(&mut self) {
        let mut painted = self.painted.borrow_mut();
        if !painted.is_empty() {
            self.rects = std::mem::take(&mut *painted);
        }
    }

    /// Points a group's highlight at `target`. True if that changed anything.
    pub fn follow(&mut self, group: Group, target: Option<usize>) -> bool {
        let glide = self.state.entry(group).or_default();
        if glide.to == target {
            return false;
        }
        match (glide.to, target) {
            (Some(old), None) => {
                glide.left = Some((old, Instant::now()));
                glide.from = None;
            }
            (Some(old), Some(_)) => glide.from = Some(old),
            // Leaving one item and entering the next can arrive as two steps.
            (None, _) => {
                glide.from = glide
                    .left
                    .filter(|(_, at)| at.elapsed() < theme::HOVER_HANDOVER)
                    .map(|(ix, _)| ix);
            }
        }
        glide.to = target;
        self.seq += 1;
        glide.seq = self.seq;
        true
    }

    /// Where item `ix` of `group` was painted last frame.
    pub fn place(&self, group: Group, ix: usize) -> Option<Bounds<Pixels>> {
        self.rects.get(&(group, ix)).copied()
    }

    /// An invisible child that reports where its parent was painted.
    pub fn probe(&self, group: Group, ix: usize) -> impl IntoElement + use<> {
        let painted = self.painted.clone();
        canvas(
            move |bounds, _, _| {
                painted.borrow_mut().insert((group, ix), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

impl Workspace {
    /// Pointer entered or left item `ix` of `group`.
    pub(crate) fn glide_hover(&mut self, group: Group, ix: usize, hovered: bool, cx: &mut Context<Self>) {
        let current = self.glides.state.get(&group).and_then(|g| g.to);
        let target = match (hovered, current) {
            (true, _) => Some(ix),
            (false, Some(at)) if at == ix => None,
            (false, other) => other,
        };
        if self.glides.follow(group, target) {
            cx.notify();
        }
    }

    /// Adds the reporting child and the hover handling to an item.
    pub(crate) fn glided(&self, group: Group, ix: usize, item: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        item.child(self.glides.probe(group, ix))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.glide_hover(group, ix, *hovered, cx)))
    }

    /// The layer that holds a group's highlight. Put it first inside the items' container.
    pub(crate) fn glide_layer(&self, group: Group, color: Hsla, radius: Pixels, t: &Theme) -> Div {
        let layer = div().absolute().inset_0().child(self.glides.probe(group, FRAME));
        let rects = &self.glides.rects;
        let place = |ix: usize| {
            let frame = rects.get(&(group, FRAME))?;
            let item = rects.get(&(group, ix))?;
            Some(Bounds::new(item.origin - frame.origin, item.size))
        };
        let Some(glide) = self.glides.state.get(&group) else {
            return layer;
        };
        let Some(to) = glide.to.and_then(place) else {
            return layer;
        };
        let from = glide.from.and_then(place);
        let lerp = |a: Pixels, b: Pixels, p: f32| a + (b - a) * p;
        layer.child(div().absolute().rounded(radius).bg(color).with_animation(
            (group.0, glide.seq),
            Animation::new(t.fast().max(theme::MOTION_OFF)).with_easing(ease_out_quint()),
            move |el, p| {
                match from {
                    Some(from) => el
                        .left(lerp(from.origin.x, to.origin.x, p))
                        .top(lerp(from.origin.y, to.origin.y, p))
                        .w(lerp(from.size.width, to.size.width, p))
                        .h(lerp(from.size.height, to.size.height, p)),
                    None => el
                        .left(to.origin.x)
                        .top(to.origin.y)
                        .w(to.size.width)
                        .h(to.size.height)
                        .opacity(p),
                }
            },
        ))
    }
}
