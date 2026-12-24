//! Folder suggestions under the path bar while a path is being typed.
//! The folder is read on the IO pool; the result is dropped if the text has changed since.

use super::icon;
use crate::file_ops::OpMsg;
use crate::icons;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;

const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;

impl Workspace {
    /// The typed path changed: look for folders that complete its last part.
    pub(crate) fn suggest_paths(&mut self, text: &str, cx: &mut Context<Self>) {
        self.path_suggest_seq += 1;
        self.path_suggest_active = None;
        let seq = self.path_suggest_seq;
        let folder = text.rfind(['\\', '/']).and_then(|cut| {
            Some((
                bolt_core::path::parse_user_path(&text[..=cut])?,
                text[cut + 1..].to_lowercase(),
            ))
        });
        let Some((folder, typed)) = folder else {
            if !self.path_suggestions.is_empty() {
                self.path_suggestions.clear();
                cx.notify();
            }
            return;
        };
        let show_hidden = self.show_hidden;
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let mut paths: Vec<PathBuf> = std::fs::read_dir(&folder)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .take(theme::PATH_SUGGEST_SCANNED)
                    .filter(|entry| {
                        // The find data already has the attributes: no extra call per entry.
                        entry.metadata().is_ok_and(|meta| {
                            meta.is_dir() && (show_hidden || meta.file_attributes() & HIDDEN_OR_SYSTEM == 0)
                        }) && entry.file_name().to_string_lossy().to_lowercase().starts_with(&typed)
                    })
                    .map(|entry| entry.path())
                    .collect();
                paths.sort_by_key(|path| path.file_name().map(|name| name.to_string_lossy().to_lowercase()));
                paths.truncate(theme::PATH_SUGGEST_SHOWN);
                let _ = tx.send_blocking(OpMsg::PathSuggestions { seq, paths });
            })
            .detach();
    }

    pub(crate) fn path_suggestions_found(&mut self, seq: u64, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if seq == self.path_suggest_seq && self.editing_path {
            self.path_suggestions = paths;
            cx.notify();
        }
    }

    pub(crate) fn clear_path_suggestions(&mut self) {
        self.path_suggest_seq += 1;
        self.path_suggest_active = None;
        self.path_suggestions.clear();
    }

    /// Puts a suggestion into the path bar. `descend` adds a separator and looks one level deeper.
    fn take_path_suggestion(&mut self, ix: usize, descend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path_suggestions.get(ix) else {
            return;
        };
        let mut text = path.to_string_lossy().into_owned();
        if descend && !text.ends_with('\\') {
            text.push('\\');
        }
        self.editing_path = true;
        self.path_input.update(cx, |input, cx| {
            input.set_value(text.clone(), window, cx);
            input.focus(window, cx);
        });
        if descend {
            self.suggest_paths(&text, cx);
        } else {
            self.path_suggest_active = Some(ix);
        }
        cx.notify();
    }

    /// Up, Down and Tab in the path bar while suggestions are showing. Returns whether the key was used.
    pub(crate) fn path_suggest_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let count = self.path_suggestions.len();
        if count == 0 {
            return false;
        }
        match key {
            "down" => {
                let next = self.path_suggest_active.map_or(0, |ix| (ix + 1) % count);
                self.take_path_suggestion(next, false, window, cx);
            }
            "up" => {
                let next = self
                    .path_suggest_active
                    .map_or(count - 1, |ix| (ix + count - 1) % count);
                self.take_path_suggestion(next, false, window, cx);
            }
            "tab" => self.take_path_suggestion(self.path_suggest_active.unwrap_or(0), true, window, cx),
            _ => return false,
        }
        true
    }

    /// The list under the path bar.
    pub(crate) fn render_path_suggestions(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.editing_path || self.path_suggestions.is_empty() {
            return None;
        }
        let (hover, active_bg) = (t.hover, t.accent_soft);
        let rows = self.path_suggestions.iter().enumerate().map(|(ix, path)| {
            let name = match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => path.display().to_string(),
            };
            let active = self.path_suggest_active == Some(ix);
            div()
                .id(("path-suggestion", ix))
                .h(theme::ROW_HEIGHT)
                .px(theme::S2)
                .flex()
                .items_center()
                .gap(theme::S2)
                .rounded(theme::RADIUS_INNER)
                .cursor_pointer()
                .role(Role::ListItem)
                .aria_label(name.clone())
                .when(active, |el| el.bg(active_bg))
                .when(!active, |el| el.hover(move |s| s.bg(hover)))
                .child(icon(icons::FOLDER, t.folder).flex_none())
                .child(div().flex_1().min_w_0().truncate().child(name))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // Keep the focus in the path bar.
                        cx.stop_propagation();
                        window.prevent_default();
                        this.take_path_suggestion(ix, true, window, cx);
                    }),
                )
        });
        Some(
            deferred(
                div()
                    .absolute()
                    .top_full()
                    .left_0()
                    .mt(theme::S1)
                    .w(theme::PATH_SUGGEST_WIDTH)
                    .p(theme::S1)
                    .rounded(theme::RADIUS)
                    .border(theme::BORDER)
                    .border_color(t.border_strong)
                    .bg(t.elevated)
                    .shadow(t.elevation())
                    .occlude()
                    .children(rows)
                    .child(
                        div()
                            .px(theme::S2)
                            .pt(theme::S1)
                            .text_size(theme::TEXT_CAPTION)
                            .text_color(t.text_disabled)
                            .child("Tab to complete \u{00B7} \u{2191}\u{2193} to choose"),
                    ),
            )
            .into_any_element(),
        )
    }
}
