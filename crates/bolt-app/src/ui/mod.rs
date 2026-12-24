//! View code, split by region. Shared small widgets live here.

mod bin;
pub mod columns;
pub mod content;
mod dialog;
pub mod glide;
mod home;
pub mod marquee;
pub mod menu;
pub mod palette;
mod path_suggest;
pub mod preview;
pub mod settings;
mod sidebar;
mod status_bar;
pub(crate) mod title_bar;
mod toolbar;

use crate::theme::{self, Theme};
use gpui_kit::component::Icon;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::*;

pub fn icon(path: &'static str, color: Hsla) -> Icon {
    Icon::default().path(path).size(theme::ICON).text_color(color)
}

/// A square, icon-only button with hover, pressed, disabled and focus states.
pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: &'static str,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    let (hover, pressed, ring) = (t.hover, t.pressed, t.focus_ring);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(theme::CONTROL_HEIGHT)
        .rounded(theme::RADIUS_INNER)
        .role(Role::Button)
        .aria_label(label)
        .child(icon(glyph, if enabled { t.text_secondary } else { t.text_disabled }))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed))
                .focus_visible(move |s| s.border(theme::FOCUS_RING).border_color(ring))
        })
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
}

/// Centered message used for the empty, error and permission-denied states.
pub fn state_message(
    glyph: &'static str,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme::S2)
        .p(theme::S8)
        .child(
            Icon::default()
                .path(glyph)
                .size(theme::ICON_LARGE)
                .text_color(t.text_disabled),
        )
        .child(
            div()
                .mt(theme::S2)
                .text_size(theme::TEXT_TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(div().text_color(t.text_secondary).child(detail.into()))
}

/// Fades an element in. Skipped entirely when Windows has animations turned off.
pub fn fade_in(id: impl Into<ElementId>, element: Div, t: &Theme) -> AnyElement {
    let duration = t.base();
    if duration.is_zero() {
        return element.into_any_element();
    }
    element
        .with_animation(id, Animation::new(duration), |el, progress| el.opacity(progress))
        .into_any_element()
}

/// Overlay cards (menus, dialogs, the palette): fade in while rising into place.
pub fn pop_in<E: Styled + IntoElement + 'static>(id: impl Into<ElementId>, element: E, t: &Theme) -> AnyElement {
    let duration = t.base();
    if duration.is_zero() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(duration).with_easing(ease_out_quint()),
            |el, progress| el.opacity(progress).mt(theme::MOTION_RISE * (1. - progress)),
        )
        .into_any_element()
}

/// New content (a folder just opened, a changed view): fades in while sliding a little sideways.
pub fn slide_in<E: Styled + IntoElement + 'static>(id: impl Into<ElementId>, element: E, t: &Theme) -> AnyElement {
    let duration = t.base();
    if duration.is_zero() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(duration).with_easing(ease_out_quint()),
            |el, progress| el.opacity(progress).pl(theme::MOTION_RISE * (1. - progress)),
        )
        .into_any_element()
}

/// Placeholders shown while something loads: they breathe until the content arrives.
pub fn pulse(id: impl Into<ElementId>, element: Div, t: &Theme) -> AnyElement {
    if t.base().is_zero() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(theme::PULSE)
                .repeat()
                .with_easing(pulsating_between(theme::PULSE_LOW, 1.)),
            |el, progress| el.opacity(progress),
        )
        .into_any_element()
}

/// A meter's fill: grows from nothing to `part` of its track when it first appears.
pub fn grow_width(id: impl Into<ElementId>, fill: Div, part: f32, t: &Theme) -> AnyElement {
    if t.base().is_zero() {
        return fill.w(relative(part)).into_any_element();
    }
    fill.with_animation(
        id,
        Animation::new(theme::METER_FILL).with_easing(ease_out_quint()),
        move |el, progress| el.w(relative(part * progress)),
    )
    .into_any_element()
}

/// The thin bar that sweeps across while something loads.
pub fn loading_bar(id: impl Into<ElementId>, t: &Theme) -> AnyElement {
    let track = div()
        .h(theme::LOADING_BAR_HEIGHT)
        .w_full()
        .flex_none()
        .relative()
        .overflow_hidden();
    let piece = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(theme::LOADING_BAR_PART))
        .rounded(theme::LOADING_BAR_HEIGHT)
        .bg(t.accent);
    if t.base().is_zero() {
        return track.child(piece).into_any_element();
    }
    track
        .child(
            piece.with_animation(id, Animation::new(theme::LOADING_SWEEP).repeat(), |el, progress| {
                // From just off the left edge to just off the right.
                let travel = 1. + theme::LOADING_BAR_PART;
                el.left(relative(progress * travel - theme::LOADING_BAR_PART))
            }),
        )
        .into_any_element()
}

/// A side panel that slides open or shut by animating its width. `animate` is
/// false for a panel that is simply there (at start, or with motion turned off).
pub fn reveal_width(
    id: impl Into<ElementId>,
    child: AnyElement,
    width: Pixels,
    opening: bool,
    animate: bool,
    t: &Theme,
) -> AnyElement {
    let frame = div().h_full().flex_none().overflow_hidden().child(child);
    let duration = t.base();
    if !animate || duration.is_zero() {
        return frame.w(if opening { width } else { px(0.) }).into_any_element();
    }
    frame
        .with_animation(
            id,
            Animation::new(duration).with_easing(ease_in_out),
            move |el, progress| {
                let shown = if opening { progress } else { 1. - progress };
                el.w(width * shown).opacity(shown)
            },
        )
        .into_any_element()
}

/// A text button used inside state messages.
pub fn text_button(id: impl Into<ElementId>, label: &'static str, t: &Theme) -> Stateful<Div> {
    let (hover, pressed) = (t.hover, t.pressed);
    div()
        .id(id)
        .mt(theme::S3)
        .h(theme::CONTROL_HEIGHT)
        .px(theme::S4)
        .flex()
        .items_center()
        .rounded(theme::RADIUS_INNER)
        .border(theme::BORDER)
        .border_color(t.border_strong)
        .cursor_pointer()
        .role(Role::Button)
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .child(label)
}
