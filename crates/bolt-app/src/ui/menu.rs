//! The right-click menu, drawn in the app's own style. The Windows menu, with
//! entries added by other apps, stays one step away under "More options".

use super::glide;
use crate::theme::{self, Theme};
use crate::workspace::{CONTEXT_MENU, MenuConfirm, MenuDown, MenuUp, Workspace};
use bolt_core::menu::ShellItem;
use gpui_kit::prelude::*;
use gpui_kit::*;

#[derive(Clone, PartialEq)]
pub enum MenuCmd {
    Open,
    OpenInNewTab,
    OpenInNewWindow,
    OpenPathInNewWindow(std::path::PathBuf),
    MoveTabToWindow(usize),
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    NewFolder,
    /// The "New" submenu, and one of its entries (the name the new file starts with).
    NewMenu,
    NewOf(&'static str),
    PasteShortcut,
    CopyPath,
    InvertSelection,
    /// Open the Sort by / View choices in place.
    SortMenu,
    ViewMenu,
    /// Pictures from subfolders, on or off.
    Deep,
    GroupMenu,
    GroupBy(Option<bolt_core::SortKey>),
    /// Show or hide the Date (0), Type (1) or Size (2) column.
    ToggleColumn(usize),
    SortBy(bolt_core::SortKey),
    View(crate::tab::ViewMode),
    CopyName,
    GroupIntoFolder,
    /// Copies (false) or moves (true) the selection into the other pane's folder.
    ToOtherPane(bool),
    CloseTab(usize),
    CloseOtherTabs(usize),
    CloseTabsToRight(usize),
    DuplicateTabAt(usize),
    ReopenTab,
    SelectPattern,
    Duplicate,
    Compress,
    Extract,
    CompressMenu,
    /// Ask for a password, then make an encrypted ZIP.
    CompressPassword,
    /// Play the selected video or audio file in the player window.
    Play,
    /// Title, tags, comment and rating of the selected file.
    DetailsMenu,
    EditDetail(bolt_core::details::Field),
    Rate(u8),
    /// Print and picture actions for the selected file.
    ActionsMenu,
    CompressAs(&'static str),
    /// Run a shell verb on the selected item.
    Verb(&'static str),
    /// Run a shell verb on a place.
    VerbOn(std::path::PathBuf, &'static str),
    /// Windows' map (false) or disconnect (true) network drive window.
    NetDrive(bool),
    /// Inside an archive: unpack the selection, or (true) everything shown.
    ZipExtract(bool),
    Checksum,
    OpenWith,
    CreateShortcut,
    /// Opens the folder being shown in a terminal, or in VS Code.
    Terminal,
    Code,
    Refresh,
    SelectAll,
    Properties,
    FolderSizes,
    OpenPath(std::path::PathBuf),
    OpenPathInNewTab(std::path::PathBuf),
    Pin(std::path::PathBuf),
    Unpin(std::path::PathBuf),
    PropertiesOf(std::path::PathBuf),
    /// An entry another app added to the Windows menu, by its command id.
    Shell(u32),
    /// Opens a submenu of such entries.
    Sub(Vec<ShellItem>),
    Back,
    /// Placeholder rows such as "Loading".
    None,
}

pub struct MenuItem {
    pub glyph: Option<&'static str>,
    /// The picture another app supplied for its entry, shown instead of a glyph.
    pub image: Option<std::sync::Arc<RenderImage>>,
    pub label: SharedString,
    /// Keyboard shortcut shown on the right.
    pub hint: &'static str,
    pub cmd: MenuCmd,
    pub danger: bool,
    pub disabled: bool,
    /// Draw a divider above this item.
    pub divider: bool,
    /// Shown as an icon button in the strip at the top instead of as a row.
    pub quick: bool,
}

impl MenuCmd {
    /// Whether choosing this shows further rows instead of doing something.
    pub fn opens_more(&self) -> bool {
        matches!(
            self,
            MenuCmd::Sub(_) | MenuCmd::SortMenu | MenuCmd::ViewMenu | MenuCmd::GroupMenu | MenuCmd::NewMenu
        )
    }
}

pub struct MenuState {
    /// Where the pointer was, in window coordinates.
    pub at: Point<Pixels>,
    /// What the menu is about: a file name, or how many items.
    pub title: Option<SharedString>,
    pub items: Vec<MenuItem>,
    /// The top-level items, kept while a submenu is shown.
    pub root: Option<Vec<MenuItem>>,
    /// Item highlighted by the keyboard.
    pub active: Option<usize>,
    /// Matches late results from the shell to the menu that asked for them.
    pub token: u64,
    /// Runs an entry from another app; dropping it lets the shell thread finish.
    pub chooser: Option<std::sync::mpsc::Sender<u32>>,
}

pub fn item(glyph: &'static str, label: &'static str, hint: &'static str, cmd: MenuCmd) -> MenuItem {
    MenuItem {
        glyph: Some(glyph),
        image: None,
        label: label.into(),
        hint,
        cmd,
        danger: false,
        disabled: false,
        divider: false,
        quick: false,
    }
}

/// A greyed-out row with no action.
pub fn note(label: &'static str) -> MenuItem {
    MenuItem {
        glyph: None,
        image: None,
        label: label.into(),
        hint: "",
        cmd: MenuCmd::None,
        danger: false,
        disabled: true,
        divider: true,
        quick: false,
    }
}

/// Verbs the app already offers itself, so the shell's copies are left out.
const OWN_VERBS: [&str; 8] = ["open", "cut", "copy", "paste", "delete", "rename", "properties", "link"];

/// Entries from other apps, minus the ones the app provides itself.
pub fn other_apps(items: Vec<ShellItem>) -> Vec<ShellItem> {
    let mut kept: Vec<ShellItem> = items
        .into_iter()
        .filter(|e| !OWN_VERBS.iter().any(|v| e.verb.eq_ignore_ascii_case(v)))
        .collect();
    kept.dedup_by(|a, b| a.separator && b.separator);
    while kept.first().is_some_and(|e| e.separator) {
        kept.remove(0);
    }
    while kept.last().is_some_and(|e| e.separator) {
        kept.pop();
    }
    kept
}

fn render_image(icon: &bolt_core::menu::ShellIcon) -> Option<std::sync::Arc<RenderImage>> {
    // GPUI keeps pixels in the same blue-green-red-alpha order the shell hands out.
    let pixels = image::RgbaImage::from_raw(icon.width, icon.height, icon.bgra.clone())?;
    Some(std::sync::Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

/// Turns the shell's entries into rows, dropping the ones the app provides.
pub fn shell_rows(items: &[ShellItem], top_level: bool) -> Vec<MenuItem> {
    let mut rows = Vec::new();
    let mut divider = top_level;
    for entry in items {
        if entry.separator {
            divider = !rows.is_empty() || top_level;
            continue;
        }
        if top_level && OWN_VERBS.iter().any(|v| entry.verb.eq_ignore_ascii_case(v)) {
            continue;
        }
        let sub = !entry.children.is_empty();
        rows.push(MenuItem {
            glyph: None,
            image: entry.icon.as_deref().and_then(render_image),
            label: entry.label.clone().into(),
            hint: if sub { "\u{203A}" } else { "" },
            cmd: if sub {
                MenuCmd::Sub(entry.children.clone())
            } else {
                MenuCmd::Shell(entry.id)
            },
            danger: false,
            disabled: entry.disabled,
            divider: std::mem::take(&mut divider),
            quick: false,
        });
    }
    rows
}

impl MenuItem {
    pub fn divider(mut self) -> Self {
        self.divider = true;
        self
    }
    pub fn quick(mut self) -> Self {
        self.quick = true;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

impl Workspace {
    pub(crate) fn render_menu(&self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let quick: Vec<usize> = (0..menu.items.len()).filter(|ix| menu.items[*ix].quick).collect();
        let rows: Vec<usize> = (0..menu.items.len()).filter(|ix| !menu.items[*ix].quick).collect();
        // The first row needs no divider of its own: the strip above it brings one.
        let dividers = rows.iter().skip(1).filter(|ix| menu.items[**ix].divider).count()
            + usize::from(!quick.is_empty() && !rows.is_empty());
        let view = window.viewport_size();
        let max_height = view.height - theme::S4;
        let mut height = theme::MENU_ITEM_HEIGHT * rows.len() as f32
            + theme::MENU_DIVIDER_HEIGHT * dividers as f32
            + theme::MENU_PAD * 2.
            + theme::BORDER * 2.;
        if !quick.is_empty() {
            height += theme::MENU_QUICK_HEIGHT;
        }
        if menu.title.is_some() {
            height += theme::MENU_TITLE_HEIGHT;
        }
        let height = height.min(max_height);
        // Keep the whole menu inside the window.
        let left = menu.at.x.min(view.width - theme::MENU_WIDTH - theme::S2).max(theme::S2);
        let top = menu.at.y.min(view.height - height - theme::S2).max(theme::S2);
        let still = t.base().is_zero();
        let token = menu.token as usize;

        let divider = || {
            div()
                .h(theme::MENU_DIVIDER_HEIGHT)
                .flex()
                .flex_none()
                .items_center()
                .px(theme::S2)
                .child(div().h(theme::BORDER).w_full().bg(t.border))
        };
        // What every entry shares, as a row or as a button in the strip.
        let entry_base = |ix: usize, cx: &mut Context<Self>| {
            let entry = &menu.items[ix];
            let cmd = entry.cmd.clone();
            let pressed = t.accent_soft_hover;
            div()
                .id(("menu-item", ix))
                .rounded(theme::MENU_ITEM_RADIUS)
                .role(Role::MenuItem)
                .aria_label(entry.label.clone())
                .text_color(match (entry.disabled, entry.danger) {
                    (true, _) => t.text_disabled,
                    (false, true) => t.danger,
                    (false, false) => t.text,
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!entry.disabled, |el| {
                    el.cursor_pointer()
                        .active(move |s| s.bg(pressed))
                        .child(self.glides.probe(glide::MENU, ix))
                        // The highlight follows the active entry, which the pointer and the arrow keys both move.
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if let Some(menu) = &mut this.menu {
                                if *hovered {
                                    menu.active = Some(ix);
                                } else if menu.active == Some(ix) {
                                    menu.active = None;
                                }
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| this.run_menu_cmd(cmd.clone(), window, cx)))
                })
        };
        let glyph_of = |entry: &MenuItem| match (&entry.image, entry.glyph) {
            (Some(image), _) => img(image.clone()).size(theme::ICON).flex_none().into_any_element(),
            (None, Some(glyph)) => {
                super::icon(glyph, if entry.danger { t.danger } else { t.text_secondary }).into_any_element()
            }
            (None, None) => div().size(theme::ICON).flex_none().into_any_element(),
        };
        // Entries arrive one after another, top to bottom.
        let staggered = |position: usize, element: Stateful<Div>| -> AnyElement {
            if still {
                return element.into_any_element();
            }
            let delay = theme::STAGGER * position.min(theme::STAGGER_MAX) as u32;
            let total = delay + t.base();
            let start = delay.as_secs_f32() / total.as_secs_f32();
            element
                .with_animation(
                    ("menu-entry", token * theme::GLIDE_SECOND_SET + position),
                    Animation::new(total),
                    move |el, p| el.opacity(((p - start) / (1. - start)).clamp(0., 1.)),
                )
                .into_any_element()
        };

        let mut card = div()
            .id("menu")
            .key_context(CONTEXT_MENU)
            .track_focus(&self.menu_focus)
            .role(Role::Menu)
            .aria_label("Actions")
            .occlude()
            .absolute()
            .left(left)
            .top(top)
            .w(theme::MENU_WIDTH)
            .max_h(max_height)
            .overflow_y_scroll()
            .p(theme::MENU_PAD)
            .flex()
            .flex_col()
            .rounded(theme::MENU_RADIUS)
            .bg(t.elevated)
            .border(theme::BORDER)
            .border_color(t.border_strong)
            .shadow(t.elevation())
            .child(self.glide_layer(glide::MENU, t.accent_soft, theme::MENU_ITEM_RADIUS, t))
            .on_action(cx.listener(|this, _: &MenuUp, _, cx| this.move_menu(-1, cx)))
            .on_action(cx.listener(|this, _: &MenuDown, _, cx| this.move_menu(1, cx)))
            .on_action(cx.listener(|this, _: &MenuConfirm, window, cx| {
                if let Some(cmd) = this
                    .menu
                    .as_ref()
                    .and_then(|m| Some(m.items.get(m.active?)?.cmd.clone()))
                {
                    this.run_menu_cmd(cmd, window, cx);
                }
            }));

        if let Some(title) = &menu.title {
            card = card.child(
                div()
                    .h(theme::MENU_TITLE_HEIGHT)
                    .px(theme::S3)
                    .flex()
                    .flex_none()
                    .items_center()
                    .text_size(theme::TEXT_SMALL)
                    .text_color(t.text_secondary)
                    .child(div().min_w_0().truncate().child(title.clone())),
            );
        }
        if !quick.is_empty() {
            let mut strip = div().h(theme::MENU_QUICK_HEIGHT).flex().flex_none().gap(theme::S1);
            for (position, ix) in quick.iter().copied().enumerate() {
                let entry = &menu.items[ix];
                let button = entry_base(ix, cx)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(theme::S1)
                    .child(glyph_of(entry))
                    .child(
                        div()
                            .text_size(theme::TEXT_SMALL)
                            .when(!entry.danger && !entry.disabled, |el| el.text_color(t.text_secondary))
                            .child(entry.label.clone()),
                    );
                strip = strip.child(staggered(position, button));
            }
            card = card.child(strip);
        }
        for (position, ix) in rows.iter().copied().enumerate() {
            let entry = &menu.items[ix];
            if (position > 0 && entry.divider) || (position == 0 && !quick.is_empty()) {
                card = card.child(divider());
            }
            let row = entry_base(ix, cx)
                .h(theme::MENU_ITEM_HEIGHT)
                .px(theme::S3)
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::S3)
                .child(glyph_of(entry))
                .child(div().flex_1().min_w_0().truncate().child(entry.label.clone()))
                .when(entry.cmd.opens_more(), |el| {
                    el.child(super::icon(crate::icons::CHEVRON_RIGHT, t.text_disabled).flex_none())
                })
                .when(!entry.cmd.opens_more() && !entry.hint.is_empty(), |el| {
                    // The shortcut, as a small key cap.
                    el.child(
                        div()
                            .flex_none()
                            .px(theme::S2)
                            .py(theme::BORDER)
                            .rounded(theme::RADIUS_INNER)
                            .bg(t.hover)
                            .text_size(theme::TEXT_CAPTION)
                            .text_color(t.text_secondary)
                            .child(entry.hint),
                    )
                });
            card = card.child(staggered(quick.len() + position, row));
        }

        // A transparent layer under the menu: any press outside closes it.
        let layer = div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_menu(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.close_menu(window, cx)),
            )
            .child(super::pop_in("menu-pop", card, t));
        Some(super::fade_in("menu-fade", layer, t))
    }
}

/// The pill that follows the pointer while files are dragged.
pub struct DragPreview {
    pub label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::theme(cx).clone();
        div()
            .h(theme::MENU_ITEM_HEIGHT)
            .px(theme::S3)
            .flex()
            .items_center()
            .rounded(theme::RADIUS_INNER)
            .bg(t.elevated)
            .border(theme::BORDER)
            .border_color(t.border_strong)
            .shadow(t.elevation())
            .font_family(theme::FONT_FAMILY)
            .text_size(theme::TEXT_BODY)
            .text_color(t.text)
            .child(self.label.clone())
    }
}
