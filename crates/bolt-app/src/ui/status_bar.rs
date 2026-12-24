//! Slim status bar: item counts on the left, load state on the right.

use crate::tab::LoadState;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use bolt_core::SortKey;
use bolt_core::format::{human_size, thousands};
use gpui_kit::prelude::*;
use gpui_kit::*;

impl Workspace {
    pub(crate) fn render_status_bar(&self, t: &Theme, _cx: &mut Context<Self>) -> AnyElement {
        let tab = self.tab();
        let shown = tab.view.item_count();
        let total = tab.listing.len();
        if tab.is_page() {
            // A page is not the folder under it: no item count, no sort.
            return div()
                .flex()
                .flex_none()
                .items_center()
                .h(theme::STATUS_BAR_HEIGHT)
                .px(theme::S4)
                .text_size(theme::TEXT_SMALL)
                .text_color(t.text)
                .into_any_element();
        }
        let mut left = if shown == total {
            format!(
                "{} {}",
                thousands(total as u64),
                if total == 1 { "item" } else { "items" }
            )
        } else {
            format!("{} of {} items", thousands(shown as u64), thousands(total as u64))
        };
        let selected = tab.selection.count();
        if selected > 0 {
            left.push_str(&format!("   \u{00B7}   {} selected", thousands(selected as u64)));
            let bytes = tab.selected_bytes();
            if bytes > 0 {
                left.push_str(&format!(" ({})", human_size(bytes)));
            }
        }

        let right: SharedString = match &tab.state {
            LoadState::Loading { seen: 0 } => "Loading\u{2026}".into(),
            LoadState::Loading { seen } | LoadState::Streaming { seen } => {
                format!("Loading\u{2026} {}", thousands(*seen as u64)).into()
            }
            LoadState::Failed(_) => "".into(),
            LoadState::Ready => {
                let key = match tab.sort.key {
                    SortKey::Name => "name",
                    SortKey::Size => "size",
                    SortKey::Modified => "date modified",
                    SortKey::Kind => "type",
                    SortKey::Created => "date created",
                    SortKey::Extra(which) => theme::COL_LABELS
                        .get(theme::COL_FIRST_READ + which as usize)
                        .copied()
                        .unwrap_or("name"),
                };
                match tab.sort_spec().group {
                    Some(SortKey::Name) => format!("Sorted by {key} \u{00B7} grouped by name").into(),
                    Some(SortKey::Size) => format!("Sorted by {key} \u{00B7} grouped by size").into(),
                    Some(SortKey::Modified | SortKey::Created) => {
                        format!("Sorted by {key} \u{00B7} grouped by date").into()
                    }
                    Some(SortKey::Kind) => format!("Sorted by {key} \u{00B7} grouped by type").into(),
                    None | Some(SortKey::Extra(_)) => format!("Sorted by {key}").into(),
                }
            }
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::S4)
            .h(theme::STATUS_BAR_HEIGHT)
            .px(theme::S4)
            .text_size(theme::TEXT_SMALL)
            .text_color(t.text_secondary)
            .child(div().flex_none().child(left))
            .child(div().flex_1())
            .child(div().flex_none().child(right))
            .into_any_element()
    }
}
