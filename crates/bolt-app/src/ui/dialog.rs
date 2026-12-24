//! The one modal dialog: confirm a permanent delete, or ask for a name.

use crate::file_ops::Dialog;
use crate::theme::{self, Theme};
use crate::workspace::{CONTEXT_DIALOG, DialogConfirm, DialogNext, Workspace};
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;

fn button(id: &'static str, label: &'static str, fill: Option<(Hsla, Hsla)>, t: &Theme) -> Stateful<Div> {
    let (hover, pressed, ring) = (t.hover, t.pressed, t.focus_ring);
    div()
        .id(id)
        .h(theme::CONTROL_HEIGHT)
        .px(theme::S4)
        .flex()
        .items_center()
        .rounded(theme::RADIUS_INNER)
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(label)
        .font_weight(FontWeight::MEDIUM)
        .focus_visible(move |s| s.border(theme::FOCUS_RING).border_color(ring))
        .map(|el| match fill {
            Some((bg, text)) => el
                .bg(t.sheen(bg, false))
                .shadow(t.glow(bg))
                .text_color(text)
                .hover(|s| s.opacity(theme::HOVER_DIM)),
            None => el
                .border(theme::BORDER)
                .border_color(t.border_strong)
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed)),
        })
        .child(label)
}

impl Workspace {
    pub(crate) fn render_dialog(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let (title, detail, confirm, danger, error): (SharedString, SharedString, _, _, _) = match dialog {
            Dialog::ConfirmBin { summary, .. } => (
                format!("Permanently delete {summary}?").into(),
                "This can\u{2019}t be undone.".into(),
                "Delete permanently",
                true,
                None,
            ),
            Dialog::ConfirmPermanentDelete { summary, .. } => (
                format!("Permanently delete {summary}?").into(),
                "This skips the Recycle Bin and can\u{2019}t be undone.".into(),
                "Delete permanently",
                true,
                None,
            ),
            Dialog::Rename { error, .. } => ("Rename".into(), "".into(), "Rename", false, *error),
            Dialog::RenameMany { paths, error } => (
                format!("Rename {} items", paths.len()).into(),
                "Each gets this name and a number: Name (1), Name (2)\u{2026} Extensions are kept.".into(),
                "Rename all",
                false,
                *error,
            ),
            Dialog::GroupInto { paths, error, .. } => (
                format!("New folder with {} items", paths.len()).into(),
                "The selected items move into it.".into(),
                "Create and move",
                false,
                *error,
            ),
            Dialog::Detail { field, .. } => (
                field.label().into(),
                match field {
                    bolt_core::details::Field::Tags => {
                        "Separate tags with semicolons. Leave empty to remove them.".into()
                    }
                    _ => "Stored in the file itself. Leave empty to remove it.".into(),
                },
                "Save",
                false,
                None,
            ),
            Dialog::ArchivePassword { archive, error, item } => (
                format!(
                    "Password for {}",
                    archive.file_name().unwrap_or_default().to_string_lossy()
                )
                .into(),
                match item {
                    Some((_, name)) => format!("{name} is protected. The password is kept until you close Rusty Files.").into(),
                    None => "This archive is protected. It is extracted into a new folder next to it.".into(),
                },
                if item.is_some() { "Open" } else { "Extract" },
                false,
                *error,
            ),
            Dialog::NewPassword { error, .. } => (
                "ZIP with password".into(),
                "Encrypted with AES-256: open it with Rusty Files, 7-Zip or WinRAR. A forgotten password can\u{2019}t be recovered.".into(),
                "Compress",
                false,
                *error,
            ),
            Dialog::SelectPattern => (
                "Select by name".into(),
                "Use * for any text and ? for one character, like *.png or report-??.".into(),
                "Select",
                false,
                None,
            ),
            Dialog::NewFolder { error, file, .. } => (
                if *file { "New file" } else { "New folder" }.into(),
                "".into(),
                "Create",
                false,
                *error,
            ),
        };
        let wants_name = !danger;
        let fill = if danger {
            (t.danger, t.surface)
        } else {
            (t.accent, t.on_accent)
        };

        let card = div()
            .id("dialog")
            .key_context(CONTEXT_DIALOG)
            .track_focus(&self.dialog_focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .occlude()
            .w(theme::DIALOG_WIDTH)
            .p(theme::S6)
            .flex()
            .flex_col()
            .gap(theme::S3)
            .rounded(theme::RADIUS)
            .bg(t.elevated)
            .border(theme::BORDER)
            .border_color(t.border_strong)
            .shadow(t.elevation())
            .on_action(cx.listener(|this, _: &DialogConfirm, window, cx| this.confirm_dialog(window, cx)))
            .on_action(cx.listener(|this, _: &DialogNext, window, cx| this.rename_next(window, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(theme::TEXT_TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(!detail.is_empty(), |el| {
                el.child(div().text_color(t.text_secondary).child(detail))
            })
            .when(wants_name, |el| {
                el.child(Input::new(&self.name_input).aria_label("Name"))
            })
            .when_some(error, |el, error| {
                el.child(div().text_size(theme::TEXT_SMALL).text_color(t.danger).child(error))
            })
            .child(
                div()
                    .mt(theme::S2)
                    .flex()
                    .justify_end()
                    .gap(theme::S2)
                    .child(
                        button("dialog-cancel", "Cancel", None, t)
                            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
                    )
                    .child(
                        button("dialog-confirm", confirm, Some(fill), t)
                            .on_click(cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx))),
                    ),
            );

        let scrim = div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
            )
            .child(super::pop_in("dialog-pop", card, t));
        Some(super::fade_in("dialog-fade", scrim, t))
    }
}
