//! File operations as the user sees them: delete, rename, new folder, copy,
//! cut, paste, undo and the right-click menu.
//!
//! The work itself happens on shell threads (`bolt_core::ops`, `clipboard`,
//! `menu`); this file only starts it and reacts to the result. Progress,
//! cancel, conflict choices and elevation are the standard Windows dialogs.

use crate::theme;
use crate::workspace::Workspace;
use bolt_core::ops::{self, Change, Op, OpUi, Outcome};
use bolt_core::{clipboard, menu};
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;

/// What the modal dialog is asking.
pub enum Dialog {
    /// Destroy items in the Recycle Bin; no ids means empty the whole bin.
    ConfirmBin {
        ids: Vec<String>,
        summary: SharedString,
    },
    ConfirmPermanentDelete {
        paths: Vec<PathBuf>,
        summary: SharedString,
    },
    Rename {
        path: PathBuf,
        error: Option<&'static str>,
    },
    /// One base name for several items, numbered.
    RenameMany {
        paths: Vec<PathBuf>,
        error: Option<&'static str>,
    },
    /// Asks for a wildcard and selects the names that fit.
    SelectPattern,
    /// A protected archive: the box takes its password.
    ArchivePassword {
        archive: PathBuf,
        error: Option<&'static str>,
        /// Set when the password is for opening one file inside it: where it is and its name.
        item: Option<(String, String)>,
    },
    /// The password for a new encrypted ZIP of these items.
    NewPassword {
        sources: Vec<PathBuf>,
        error: Option<&'static str>,
    },
    /// One of a file's own details, typed into the box.
    Detail {
        path: PathBuf,
        field: bolt_core::details::Field,
    },
    /// A new folder that the selected items move into.
    GroupInto {
        parent: PathBuf,
        paths: Vec<PathBuf>,
        error: Option<&'static str>,
    },
    NewFolder {
        parent: PathBuf,
        error: Option<&'static str>,
        /// Make an empty file instead of a folder.
        file: bool,
    },
}

/// What Ctrl+Y does again after an undo.
pub(crate) enum Redo {
    /// Moves and renames: each item goes from the first path to the second.
    Restore(Vec<(PathBuf, PathBuf)>),
    Copy {
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    },
}

/// Results coming back from shell threads.
pub enum OpMsg {
    Done {
        outcome: Outcome,
        undoable: bool,
    },
    Notice(String),
    /// Open this folder in the active tab.
    Go(PathBuf),
    /// A detail's present value was read: ask for the new one.
    Detail {
        path: PathBuf,
        field: bolt_core::details::Field,
        value: String,
    },
    /// This archive needs a password (`wrong`: the one tried did not open it).
    AskPassword {
        archive: PathBuf,
        wrong: bool,
        item: Option<(String, String)>,
    },
    /// Dimensions and authors read for the columns that show them.
    Props {
        tab_id: u64,
        token: Arc<std::sync::atomic::AtomicBool>,
        items: Vec<(Vec<u16>, bolt_core::details::Extras)>,
    },
    /// Computers or shared folders found on the network.
    Network {
        title: String,
        paths: Vec<PathBuf>,
    },
    /// A finished SHA-256, to copy.
    Hashed(String),
    /// Files found so far by a search inside files; `summary` arrives with the last batch.
    ContentHits {
        generation: u64,
        hits: Vec<bolt_core::content::ContentHit>,
        summary: Option<bolt_core::content::Summary>,
        took: std::time::Duration,
    },
    /// What the Recycle Bin holds, or why it could not be read.
    BinListed(Result<Vec<bolt_core::recycle::BinItem>, String>),
    /// Folders that complete the path being typed.
    PathSuggestions {
        seq: u64,
        paths: Vec<PathBuf>,
    },
    /// Folders found for a path-bar dropdown.
    Folders {
        at: Point<Pixels>,
        title: String,
        paths: Vec<PathBuf>,
    },
    /// One folder's total from `calculate_folder_sizes`.
    FolderSized {
        tab_id: u64,
        token: Arc<std::sync::atomic::AtomicBool>,
        name: Vec<u16>,
        size: bolt_core::size::FolderSize,
        /// How many folders are being measured in all.
        of: usize,
    },
    /// "Rename" was picked in the right-click menu.
    StartRename,
    /// Entries other apps add to the Windows menu, for the open menu `token`.
    ShellItems {
        token: u64,
        items: Vec<menu::ShellItem>,
        chooser: std::sync::mpsc::Sender<u32>,
    },
}

/// What a background job should do once it is on its own thread.
struct Job {
    ops: Vec<Op>,
    undoable: bool,
    clear_clipboard_after_move: bool,
}

fn count_of(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

fn count(n: usize) -> String {
    if n == 1 { "1 item".into() } else { format!("{n} items") }
}

/// A short past-tense description for the status bar.
fn describe(outcome: &Outcome, undoable: bool) -> Option<String> {
    let n = outcome.changes.len();
    let text = match outcome.changes.first()? {
        Change::Copied { .. } => format!("Copied {}", count(n)),
        Change::Moved { .. } => format!("Moved {}", count(n)),
        Change::Renamed { to, .. } => format!("Renamed to {}", bolt_core::path::display_name(to)),
        Change::Created { path } => format!("Created {}", bolt_core::path::display_name(path)),
        Change::Deleted { recycled: Some(_), .. } => {
            return Some(format!("Moved {} to the Recycle Bin", count(n)));
        }
        Change::Deleted { recycled: None, .. } => return Some(format!("Permanently deleted {}", count(n))),
    };
    Some(if undoable {
        format!("{text}   \u{00B7}   Ctrl+Z to undo")
    } else {
        text
    })
}

impl Workspace {
    fn selected_paths(&self) -> Vec<PathBuf> {
        let tab = self.tab();
        if tab.is_page() {
            // The folder under a page is not what the user is looking at.
            return Vec::new();
        }
        tab.selection.iter().map(|entry| tab.entry_path(entry)).collect()
    }

    /// True, with a message, when the active tab is inside an archive: nothing there can be changed.
    fn zip_blocks(&self) -> bool {
        if self.tab().deep && !self.tab().is_page() {
            let _ = self.ops_tx.try_send(OpMsg::Notice(
                "This view only shows pictures. Turn off Pictures from subfolders to change files.".into(),
            ));
            return true;
        }
        let inside = self.tab().zip.is_some() && !self.tab().is_page();
        if inside {
            let _ = self.ops_tx.try_send(OpMsg::Notice(
                "A ZIP file is read-only here. Use Extract to take items out first.".into(),
            ));
        }
        inside
    }

    /// Unpacks one file from an archive into the temp folder and opens that copy.
    pub(crate) fn open_from_zip(&mut self, archive: PathBuf, inner: String, name: String, cx: &mut Context<Self>) {
        let item = if inner.is_empty() {
            name.clone()
        } else {
            format!("{inner}/{name}")
        };
        let strip = item.matches('/').count();
        let tx = self.ops_tx.clone();
        let password = self.zip_passwords.get(&archive).cloned();
        self.set_notice(format!("Opening {name}\u{2026}"), cx);
        cx.background_executor()
            .spawn(async move {
                let ask = |wrong: bool| OpMsg::AskPassword {
                    archive: archive.clone(),
                    wrong,
                    item: Some((inner.clone(), name.clone())),
                };
                let items = [item];
                if password.is_none() && bolt_core::zip::items_encrypted(&archive, &items) {
                    let _ = tx.send(ask(false)).await;
                    return;
                }
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default();
                let dest = bolt_core::zip::unpack_root().join(format!("zip-{}-{stamp}", std::process::id()));
                let unpacked = std::fs::create_dir_all(&dest)
                    .map_err(|error| error.to_string())
                    .and_then(|_| {
                        bolt_core::zip::extract_items_with(&archive, &items, strip, &dest, password.as_deref())
                    });
                match unpacked {
                    Ok(()) => {
                        let label = name.clone();
                        bolt_core::shell::open_with_default(dest.join(&name), move |error| {
                            let _ = tx.send_blocking(OpMsg::Notice(format!("Couldn\u{2019}t open {label}: {error}")));
                        });
                    }
                    Err(error) if error == "Wrong password" => {
                        let _ = std::fs::remove_dir(&dest);
                        let _ = tx.send(ask(true)).await;
                    }
                    Err(error) => {
                        let _ = tx
                            .send(OpMsg::Notice(format!("Couldn\u{2019}t open {name}: {error}")))
                            .await;
                    }
                }
            })
            .detach();
    }

    /// Inside an archive: unpacks the selection, or everything in the folder shown, into a new
    /// folder beside the archive.
    pub(crate) fn extract_from_zip(&mut self, all: bool, cx: &mut Context<Self>) {
        let tab = self.tab();
        let Some((archive, inner)) = tab.zip.clone() else {
            return;
        };
        let within = |name: String| {
            if inner.is_empty() {
                name
            } else {
                format!("{inner}/{name}")
            }
        };
        let items: Vec<String> = if all {
            Vec::new()
        } else {
            tab.selection
                .iter()
                .map(|entry| within(tab.listing.name_string(entry as usize)))
                .collect()
        };
        if !all && items.is_empty() {
            return;
        }
        self.set_notice("Extracting\u{2026}".into(), cx);
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let unpack = || -> Result<PathBuf, String> {
                    if all && inner.is_empty() {
                        return bolt_core::archive::extract(&archive);
                    }
                    let dir = archive.parent().ok_or("That archive has no folder")?;
                    let stem = archive
                        .file_stem()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Extracted".into());
                    let dest = bolt_core::archive::unused_path(dir, &stem, "");
                    std::fs::create_dir(&dest).map_err(|error| error.to_string())?;
                    // Everything lands directly in the new folder, without the folders above it.
                    let strip = inner.split('/').filter(|part| !part.is_empty()).count();
                    let items = if all { vec![inner.clone()] } else { items };
                    bolt_core::zip::extract_items(&archive, &items, strip, &dest).inspect_err(|_| {
                        // Only removed if nothing was unpacked into it.
                        let _ = std::fs::remove_dir(&dest);
                    })?;
                    Ok(dest)
                };
                let text = match unpack() {
                    Ok(folder) => format!(
                        "Extracted to {}",
                        folder.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    Err(error) => format!("Couldn\u{2019}t extract: {error}"),
                };
                let _ = tx.send(OpMsg::Notice(text)).await;
            })
            .detach();
    }

    /// The menu inside an archive: only what a read-only place can do.
    fn open_zip_menu(&mut self, row: Option<usize>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::icons as I;
        use crate::ui::menu::{MenuCmd as C, MenuState, item};
        let tab = self.tab_mut();
        let (title, items) = match row.and_then(|row| tab.entry_at(row)) {
            Some(entry) => {
                if !tab.selection.contains(entry) {
                    tab.select_only(entry);
                }
                let title: SharedString = if tab.selection.count() == 1 {
                    tab.listing.name_string(entry as usize).into()
                } else {
                    format!("{} items", tab.selection.count()).into()
                };
                let items = vec![
                    item(I::OPEN, "Open", "Enter", C::Open),
                    item(I::UNZIP, "Extract", "", C::ZipExtract(false)),
                    item(I::COPY, "Copy name", "", C::CopyName).divider(),
                ];
                (Some(title), items)
            }
            None => {
                tab.selection.clear();
                let title = tab
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned().into());
                let items = vec![
                    item(I::UNZIP, "Extract all", "", C::ZipExtract(true)),
                    item(I::VIEW_LIST, "View", "", C::ViewMenu).divider(),
                    item(I::SORT_ASC, "Sort by", "", C::SortMenu),
                    item(I::SELECT_ALL, "Select all", "Ctrl+A", C::SelectAll).divider(),
                    item(I::REFRESH, "Refresh", "F5", C::Refresh),
                ];
                (title, items)
            }
        };
        self.menu_token += 1;
        self.menu = Some(MenuState {
            at,
            title,
            items,
            root: None,
            active: None,
            token: self.menu_token,
            chooser: None,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    fn op_ui(&self) -> OpUi {
        match self.hwnd {
            Some(owner) => OpUi::System { owner },
            None => OpUi::Silent,
        }
    }

    /// Runs `plan` and then its operations on a new shell thread.
    fn start_job(&mut self, plan: impl FnOnce() -> Result<Job, String> + Send + 'static) {
        if self.zip_blocks() {
            return;
        }
        let (tx, ui) = (self.ops_tx.clone(), self.op_ui());
        let spawned = std::thread::Builder::new().name("file-op".into()).spawn(move || {
            let job = match plan() {
                Ok(job) => job,
                Err(text) => {
                    let _ = tx.send_blocking(OpMsg::Notice(text));
                    return;
                }
            };
            let mut total = Outcome::default();
            for op in &job.ops {
                let outcome = ops::perform(op, ui);
                total.changes.extend(outcome.changes);
                total.aborted |= outcome.aborted;
                if outcome.error.is_some() {
                    total.error = outcome.error;
                    break;
                }
            }
            if job.clear_clipboard_after_move && total.changes.iter().any(|c| matches!(c, Change::Moved { .. })) {
                clipboard::clear();
            }
            let _ = tx.send_blocking(OpMsg::Done {
                outcome: total,
                undoable: job.undoable,
            });
        });
        if spawned.is_err() {
            let _ = self
                .ops_tx
                .send_blocking(OpMsg::Notice("Couldn\u{2019}t start the operation".into()));
        }
    }

    fn start_op(&mut self, op: Op, undoable: bool) {
        self.start_job(move || {
            Ok(Job {
                ops: vec![op],
                undoable,
                clear_clipboard_after_move: false,
            })
        });
    }

    pub(crate) fn on_op_msg(&mut self, msg: OpMsg, window: &mut Window, cx: &mut Context<Self>) {
        match msg {
            OpMsg::Notice(text) => self.set_notice(text, cx),
            OpMsg::Go(path) => self.navigate(path, window, cx),
            OpMsg::AskPassword { archive, wrong, item } => {
                if wrong {
                    self.zip_passwords.remove(&archive);
                }
                // One question at a time: a second protected archive waits for the next Extract.
                if self.dialog.is_none() {
                    self.name_input.update(cx, |input, cx| input.set_value("", window, cx));
                    let error = wrong.then_some("Wrong password");
                    self.open_dialog(Dialog::ArchivePassword { archive, error, item }, window, cx);
                }
            }
            OpMsg::Props { tab_id, token, items } => {
                if let Some(tab) = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && Arc::ptr_eq(&t.props_cancel, &token))
                {
                    tab.props.extend(items);
                    // A list sorted by one of these values takes the new ones in.
                    let sorted = matches!(tab.sort.key, bolt_core::SortKey::Extra(_)) && tab.id == self.tab().id;
                    if sorted {
                        self.rebuild_view(cx);
                    }
                    cx.notify();
                }
            }
            OpMsg::Detail { path, field, value } => {
                self.name_input
                    .update(cx, |input, cx| input.set_value(value, window, cx));
                self.open_dialog(Dialog::Detail { path, field }, window, cx);
            }
            OpMsg::Network { title, paths } => {
                if paths.is_empty() {
                    self.set_notice(format!("{title}: nothing found"), cx);
                } else {
                    let at = window.mouse_position();
                    self.open_paths_menu(title, paths, at, window, cx);
                }
            }
            OpMsg::Hashed(hash) => {
                self.set_notice(format!("SHA-256 copied: {hash}"), cx);
                cx.write_to_clipboard(ClipboardItem::new_string(hash));
            }
            OpMsg::ContentHits {
                generation,
                hits,
                summary,
                took,
            } => self.on_content_hits(generation, hits, summary, took, cx),
            OpMsg::BinListed(listed) => self.bin_listed(listed, cx),
            OpMsg::PathSuggestions { seq, paths } => self.path_suggestions_found(seq, paths, cx),
            OpMsg::Folders { at, title, paths } => self.open_paths_menu(title, paths, at, window, cx),
            OpMsg::FolderSized {
                tab_id,
                token,
                name,
                size,
                of,
            } => {
                // Dropped unless it belongs to the calculation this tab is still running.
                if let Some(tab) = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && Arc::ptr_eq(&t.size_cancel, &token))
                {
                    tab.folder_sizes.insert(name, size);
                    tab.sizing = tab.folder_sizes.len() < of;
                    cx.notify();
                }
            }
            OpMsg::StartRename => self.rename_selected(window, cx),
            OpMsg::ShellItems { token, items, chooser } => {
                // Late results for a menu that has closed are dropped (which ends the shell thread).
                if let Some(open) = self.menu.as_mut().filter(|m| m.token == token) {
                    // Everything other apps add sits one step away, so the menu stays short.
                    let others = crate::ui::menu::other_apps(items);
                    let top = open.root.as_mut().unwrap_or(&mut open.items);
                    top.retain(|i| i.cmd != crate::ui::menu::MenuCmd::None);
                    if !others.is_empty() {
                        let mut more = crate::ui::menu::item(
                            crate::icons::MORE,
                            "More options",
                            "\u{203A}",
                            crate::ui::menu::MenuCmd::Sub(others),
                        );
                        more.divider = true;
                        top.push(more);
                    }
                    open.chooser = Some(chooser);
                    cx.notify();
                }
            }
            OpMsg::Done { outcome, undoable } => {
                if let Some(error) = &outcome.error {
                    self.set_notice(format!("Couldn\u{2019}t finish: {error}"), cx);
                } else if let Some(text) = describe(&outcome, undoable) {
                    self.set_notice(text, cx);
                }
                // Deletions are undone from the Recycle Bin, not from here.
                let reversible = outcome.changes.iter().any(|c| !matches!(c, Change::Deleted { .. }));
                if undoable && reversible {
                    // A fresh change ends the chance to redo older ones; a redo itself does not.
                    if !std::mem::take(&mut self.redoing) {
                        self.redo_stack.clear();
                    }
                    self.undo_stack.push(outcome.changes);
                    if self.undo_stack.len() > crate::theme::UNDO_LIMIT {
                        self.undo_stack.remove(0);
                    }
                }
                // The folder watcher refreshes the list; refresh the drive meters too.
                cx.notify();
            }
        }
    }

    // ---- Delete ----------------------------------------------------------

    /// Delete: to the Recycle Bin. Windows asks first if an item cannot be recycled.
    pub(crate) fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let paths = self.selected_paths();
        if !paths.is_empty() {
            self.start_op(
                Op::Delete {
                    paths,
                    permanent: false,
                },
                false,
            );
            cx.notify();
        }
    }

    /// Shift+Delete: always asks before destroying anything.
    pub(crate) fn delete_selected_permanently(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let summary = match paths.as_slice() {
            [one] => format!("\u{201C}{}\u{201D}", bolt_core::path::display_name(one)),
            many => count(many.len()),
        };
        self.open_dialog(
            Dialog::ConfirmPermanentDelete {
                paths,
                summary: summary.into(),
            },
            window,
            cx,
        );
    }

    // ---- Rename and new folder -------------------------------------------

    pub(crate) fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        if self.tab().selection.count() > 1 {
            // Several items: one name for all, in the order they are shown.
            let tab = self.tab();
            let paths: Vec<PathBuf> = (0..tab.row_count())
                .filter_map(|row| tab.entry_at(row))
                .filter(|entry| tab.selection.contains(*entry))
                .map(|entry| tab.entry_path(entry))
                .collect();
            let base = paths
                .first()
                .and_then(|path| path.file_stem())
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.name_input
                .update(cx, |input, cx| input.set_value(base, window, cx));
            return self.open_dialog(Dialog::RenameMany { paths, error: None }, window, cx);
        }
        let tab = self.tab();
        let Some(entry) = tab
            .cursor
            .filter(|&e| tab.selection.contains(e))
            .or_else(|| tab.selection.iter().next())
        else {
            return;
        };
        let (path, name) = (tab.entry_path(entry), tab.listing.name_string(entry as usize));
        self.name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.open_dialog(Dialog::Rename { path, error: None }, window, cx);
    }

    pub(crate) fn new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let parent = self.tab().path.clone();
        self.name_input
            .update(cx, |input, cx| input.set_value("New folder", window, cx));
        self.open_dialog(
            Dialog::NewFolder {
                parent,
                error: None,
                file: false,
            },
            window,
            cx,
        );
    }

    pub(crate) fn new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_file_named(theme::NEW_FILE_KINDS[0].1, window, cx);
    }

    /// Asks for the name of a new empty file, starting from `name`.
    pub(crate) fn new_file_named(&mut self, name: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let parent = self.tab().path.clone();
        self.name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.open_dialog(
            Dialog::NewFolder {
                parent,
                error: None,
                file: true,
            },
            window,
            cx,
        );
    }

    /// Puts the selected items' full paths on the clipboard (the folder's own when nothing is selected).
    pub(crate) fn copy_path(&mut self, cx: &mut Context<Self>) {
        let mut paths = self.selected_paths();
        if paths.is_empty() {
            paths.push(self.tab().path.clone());
        }
        let text = paths
            .iter()
            .map(|path| format!("\"{}\"", path.display()))
            .collect::<Vec<_>>()
            .join("\r\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_notice(
            if paths.len() == 1 {
                "Path copied".to_string()
            } else {
                format!("{} paths copied", paths.len())
            },
            cx,
        );
    }

    pub(crate) fn copy_name(&mut self, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .selected_paths()
            .iter()
            .filter_map(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
            .collect();
        if !names.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(names.join("\r\n")));
            self.set_notice("Name copied".into(), cx);
        }
    }

    pub(crate) fn group_into_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let parent = self.tab().path.clone();
        self.name_input
            .update(cx, |input, cx| input.set_value("New folder", window, cx));
        self.open_dialog(
            Dialog::GroupInto {
                parent,
                paths,
                error: None,
            },
            window,
            cx,
        );
    }

    /// In dual pane: the folder shown in the pane that is not active.
    fn other_pane_folder(&self) -> Option<PathBuf> {
        let panes = self.pane_tabs();
        let other = panes.iter().copied().find(|ix| *ix != self.active)?;
        (panes.len() == 2).then(|| self.tabs[other].path.clone())
    }

    pub(crate) fn send_to_other_pane(&mut self, moving: bool, cx: &mut Context<Self>) {
        let sources = self.selected_paths();
        let Some(dest_dir) = self.other_pane_folder() else {
            return self.set_notice("Turn on dual pane first (Ctrl+Shift+S)".into(), cx);
        };
        if sources.is_empty() || dest_dir == self.tab().path {
            return;
        }
        self.start_op(
            if moving {
                Op::Move { sources, dest_dir }
            } else {
                Op::Copy { sources, dest_dir }
            },
            true,
        );
    }

    pub(crate) fn open_tab_menu(&mut self, ix: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::icons as I;
        use crate::ui::menu::{MenuCmd as C, MenuState, item};
        let Some(tab) = self.tabs.get(ix) else { return };
        let mut items = vec![
            item(I::DUPLICATE, "Duplicate tab", "Ctrl+Shift+D", C::DuplicateTabAt(ix)),
            item(I::WINDOW, "Move to new window", "", C::MoveTabToWindow(ix)),
            item(I::CLOSE, "Close tab", "Ctrl+W", C::CloseTab(ix)).divider(),
        ];
        if self.tabs.len() > 1 {
            items.push(item(I::CLOSE, "Close other tabs", "", C::CloseOtherTabs(ix)));
        }
        if ix + 1 < self.tabs.len() {
            items.push(item(I::CLOSE, "Close tabs to the right", "", C::CloseTabsToRight(ix)));
        }
        if !self.closed_tabs.is_empty() {
            items.push(item(I::RECENT, "Reopen closed tab", "Ctrl+Shift+T", C::ReopenTab).divider());
        }
        self.menu_token += 1;
        self.menu = Some(MenuState {
            at,
            title: Some(tab.title.clone()),
            items,
            root: None,
            active: None,
            token: self.menu_token,
            chooser: None,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes every tab for which `keep` is false, last first so indices stay valid.
    fn close_tabs_where(&mut self, close: impl Fn(usize) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        for ix in (0..self.tabs.len()).rev() {
            if close(ix) && self.tabs.len() > 1 {
                self.close_tab(ix, window, cx);
            }
        }
    }

    pub(crate) fn select_by_pattern(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name_input
            .update(cx, |input, cx| input.set_value("*.", window, cx));
        self.open_dialog(Dialog::SelectPattern, window, cx);
    }

    /// Copies of the selected items next to the originals, with new names.
    pub(crate) fn duplicate_selected(&mut self) {
        if self.zip_blocks() {
            return;
        }
        let sources = self.selected_paths();
        if !sources.is_empty() {
            let dest_dir = self.tab().path.clone();
            self.start_op(Op::Copy { sources, dest_dir }, true);
        }
    }

    /// Packs the selection into a new ZIP beside it.
    /// Plays a video or audio file inside the preview panel, opening the panel if it is closed.
    pub(crate) fn play_media(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let tx = self.ops_tx.clone();
        bolt_core::player::place(None);
        bolt_core::player::play(path.clone(), self.hwnd, move |error| {
            let _ = tx.send_blocking(OpMsg::Notice(error));
        });
        self.playing = Some(path);
        self.preview_open = true;
        self.player_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(theme::PLAYER_TICK).await;
                let playing = this.update(cx, |this, cx| {
                    cx.notify();
                    this.playing.is_some()
                });
                if !matches!(playing, Ok(true)) {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// Stops whatever is playing in the preview panel.
    pub(crate) fn stop_media(&mut self, cx: &mut Context<Self>) {
        if self.playing.take().is_some() {
            bolt_core::player::stop();
            cx.notify();
        }
    }

    /// Reads dimensions and authors for the files of a tab, when a column that shows them is on.
    /// Only file types that can have them are opened, never cloud placeholders, and each file once.
    pub(crate) fn load_props(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        use std::sync::atomic::{AtomicBool, Ordering};
        if !self.cols_wanted[theme::COL_FIRST_READ..].iter().any(|wanted| *wanted) {
            return;
        }
        let tx = self.ops_tx.clone();
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if tab.zip.is_some() || tab.is_page() {
            return;
        }
        let work: Vec<(Vec<u16>, PathBuf)> = (0..tab.listing.len())
            .filter(|&i| {
                let entry = tab.listing.entry(i);
                let ext = String::from_utf16_lossy(tab.listing.ext(i)).to_ascii_lowercase();
                !entry.is_dir()
                    && !entry.is_cloud_placeholder()
                    && theme::PROPS_TYPES.contains(&ext.as_str())
                    && !tab.props.contains_key(tab.listing.name(i))
            })
            .take(theme::PROPS_MAX)
            .map(|i| (tab.listing.name(i).to_vec(), tab.entry_path(i as u32)))
            .collect();
        if work.is_empty() {
            return;
        }
        tab.props_cancel.store(true, Ordering::Relaxed);
        tab.props_cancel = Arc::new(AtomicBool::new(false));
        let cancel = tab.props_cancel.clone();
        let _ = std::thread::Builder::new().name("file-props".into()).spawn(move || {
            let mut batch = Vec::new();
            let mut sent = std::time::Instant::now();
            for (name, path) in work {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                batch.push((name, bolt_core::details::extras(&path)));
                if sent.elapsed() >= theme::PROPS_BATCH {
                    sent = std::time::Instant::now();
                    let items = std::mem::take(&mut batch);
                    let token = cancel.clone();
                    if tx.send_blocking(OpMsg::Props { tab_id, token, items }).is_err() {
                        return;
                    }
                }
            }
            let _ = tx.send_blocking(OpMsg::Props {
                tab_id,
                token: cancel,
                items: batch,
            });
        });
        cx.notify();
    }

    /// Saves one of a file's details on a background thread and says how it went.
    pub(crate) fn write_detail(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        if self.zip_blocks() {
            return;
        }
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let text = match work() {
                    Ok(()) => "Details saved".to_string(),
                    Err(error) => error,
                };
                let _ = tx.send(OpMsg::Notice(text)).await;
            })
            .detach();
    }

    /// Looks for computers and shared folders (`None`), or one computer's shared folders,
    /// and offers them in a menu. Windows can take a while to answer.
    pub(crate) fn browse_network(&mut self, server: Option<String>, cx: &mut Context<Self>) {
        let tx = self.ops_tx.clone();
        self.set_notice("Looking at the network\u{2026}".into(), cx);
        cx.background_executor()
            .spawn(async move {
                let (title, paths) = match server {
                    Some(server) => (
                        format!("Shared by {}", server.trim_start_matches('\\')),
                        bolt_core::network::shares(&server),
                    ),
                    None => ("Network".to_string(), bolt_core::network::places()),
                };
                let _ = tx.send(OpMsg::Network { title, paths }).await;
            })
            .detach();
    }

    /// Runs a shell verb on `path`; a failure shows as a message.
    pub(crate) fn run_verb_on(&mut self, path: PathBuf, verb: &'static str) {
        let tx = self.ops_tx.clone();
        bolt_core::shell::run_verb(path, verb, move |error| {
            let _ = tx.send_blocking(OpMsg::Notice(format!("That didn\u{2019}t work: {error}")));
        });
    }

    /// Shows Windows' window for mapping or disconnecting a network drive.
    pub(crate) fn network_drive(&mut self, disconnect: bool) {
        let tx = self.ops_tx.clone();
        bolt_core::shell::network_drive_dialog(self.hwnd, disconnect, move |error| {
            let _ = tx.send_blocking(OpMsg::Notice(format!("That didn\u{2019}t work: {error}")));
        });
    }

    pub(crate) fn compress_selected(&mut self, ext: &'static str, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let sources = self.selected_paths();
        if sources.is_empty() {
            return;
        }
        self.set_notice("Compressing\u{2026}".into(), cx);
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let text = match bolt_core::archive::compress_as(&sources, ext) {
                    Ok(zip) => format!("Created {}", zip.file_name().unwrap_or_default().to_string_lossy()),
                    Err(error) => format!("Couldn\u{2019}t compress: {error}"),
                };
                let _ = tx.send_blocking(OpMsg::Notice(text));
            })
            .detach();
    }

    /// Unpacks each selected archive into a new folder beside it.
    pub(crate) fn extract_selected(&mut self, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let archives: Vec<PathBuf> = self
            .selected_paths()
            .into_iter()
            .filter(|path| bolt_core::archive::is_archive(path))
            .collect();
        if archives.is_empty() {
            return;
        }
        self.set_notice("Extracting\u{2026}".into(), cx);
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                for archive in archives {
                    if bolt_core::archive::needs_password(&archive) {
                        let _ = tx.send_blocking(OpMsg::AskPassword {
                            archive,
                            wrong: false,
                            item: None,
                        });
                        continue;
                    }
                    let text = match bolt_core::archive::extract(&archive) {
                        Ok(folder) => {
                            format!(
                                "Extracted to {}",
                                folder.file_name().unwrap_or_default().to_string_lossy()
                            )
                        }
                        Err(error) => format!("Couldn\u{2019}t extract: {error}"),
                    };
                    let _ = tx.send_blocking(OpMsg::Notice(text));
                }
            })
            .detach();
    }

    /// Works out the selected file's SHA-256 and puts it on the clipboard.
    pub(crate) fn checksum_selected(&mut self, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let Some(file) = self.selected_paths().into_iter().next() else {
            return;
        };
        self.set_notice("Hashing\u{2026}".into(), cx);
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let msg = match bolt_core::archive::sha256(&file) {
                    Ok(hash) => OpMsg::Hashed(hash),
                    Err(error) => OpMsg::Notice(format!("Couldn\u{2019}t hash: {error}")),
                };
                let _ = tx.send_blocking(msg);
            })
            .detach();
    }

    pub(crate) fn invert_selection(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        for row in 0..tab.row_count() {
            if let Some(entry) = tab.entry_at(row) {
                tab.selection.toggle(entry);
            }
        }
        tab.anchor = None;
        cx.notify();
    }

    pub(crate) fn show_properties(&mut self) {
        let path = self
            .selected_paths()
            .into_iter()
            .next()
            .unwrap_or_else(|| self.tab().path.clone());
        let tx = self.ops_tx.clone();
        bolt_core::shell::show_properties(path, move |error| {
            let _ = tx.send_blocking(OpMsg::Notice(format!("Couldn\u{2019}t show properties: {error}")));
        });
    }

    /// Opens the folder being shown in Windows Terminal (or PowerShell), or in VS Code.
    pub(crate) fn open_folder_in(&mut self, code: bool, cx: &mut Context<Self>) {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        let dir = self.tab().path.clone();
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let started = if code {
                    // `code` is a script, so it goes through the command interpreter, without a console window.
                    Command::new("cmd")
                        .args(["/c", "code"])
                        .arg(&dir)
                        .creation_flags(theme::CREATE_NO_WINDOW)
                        .status()
                        .map_err(|error| error.to_string())
                        .and_then(|status| {
                            if status.success() {
                                Ok(())
                            } else {
                                Err("VS Code\u{2019}s `code` command was not found".to_string())
                            }
                        })
                } else {
                    Command::new("wt.exe")
                        .arg("-d")
                        .arg(&dir)
                        .spawn()
                        .or_else(|_| Command::new("powershell.exe").current_dir(&dir).spawn())
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                };
                if let Err(error) = started {
                    let _ = tx.send_blocking(OpMsg::Notice(format!("Couldn\u{2019}t open it: {error}")));
                }
            })
            .detach();
    }

    /// The menu for the item under the keyboard cursor, or for the folder (Shift+F10).
    pub(crate) fn open_menu_from_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.tab().cursor_row().filter(|_| self.tab().selection.count() > 0);
        let at = window.viewport_size().center();
        self.open_menu(row, at, Modifiers::default(), window, cx);
    }

    // ---- Dialog ----------------------------------------------------------

    pub(crate) fn open_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        let wants_name = !matches!(
            dialog,
            Dialog::ConfirmPermanentDelete { .. } | Dialog::ConfirmBin { .. }
        );
        let secret = matches!(dialog, Dialog::ArchivePassword { .. } | Dialog::NewPassword { .. });
        self.name_input
            .update(cx, |input, cx| input.set_masked(secret, window, cx));
        self.dialog = Some(dialog);
        if wants_name {
            self.name_input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        } else {
            self.dialog_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.focus_list(window, cx);
        cx.notify();
    }

    pub(crate) fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.take() else { return };
        let typed = self.name_input.read(cx).value().to_string();
        match dialog {
            Dialog::ConfirmBin { ids, .. } => self.bin_destroy(ids, cx),
            Dialog::ConfirmPermanentDelete { paths, .. } => {
                self.start_op(Op::Delete { paths, permanent: true }, false);
            }
            Dialog::Rename { path, .. } => {
                if let Err(error) = ops::validate_name(&typed) {
                    self.dialog = Some(Dialog::Rename {
                        path,
                        error: Some(error),
                    });
                    return cx.notify();
                }
                if path.file_name().is_some_and(|old| old != typed.as_str()) {
                    self.start_op(Op::Rename { path, new_name: typed }, true);
                }
            }
            Dialog::RenameMany { paths, .. } => {
                let base = typed.trim().to_string();
                if let Err(error) = ops::validate_name(&base) {
                    self.dialog = Some(Dialog::RenameMany {
                        paths,
                        error: Some(error),
                    });
                    return cx.notify();
                }
                self.start_job(move || {
                    let ops = paths
                        .into_iter()
                        .enumerate()
                        .map(|(ix, path)| {
                            let ext = match path.extension() {
                                Some(ext) if !path.is_dir() => format!(".{}", ext.to_string_lossy()),
                                _ => String::new(),
                            };
                            Op::Rename {
                                new_name: format!("{base} ({}){ext}", ix + 1),
                                path,
                            }
                        })
                        .collect();
                    Ok(Job {
                        ops,
                        undoable: true,
                        clear_clipboard_after_move: false,
                    })
                });
            }
            Dialog::GroupInto { parent, paths, .. } => {
                let name = typed.trim().to_string();
                if let Err(error) = ops::validate_name(&name) {
                    self.dialog = Some(Dialog::GroupInto {
                        parent,
                        paths,
                        error: Some(error),
                    });
                    return cx.notify();
                }
                self.start_job(move || {
                    let dest_dir = parent.join(&name);
                    if dest_dir.exists() {
                        return Err(format!("\u{201c}{name}\u{201d} already exists here"));
                    }
                    Ok(Job {
                        ops: vec![
                            Op::NewFolder { parent, name },
                            Op::Move {
                                sources: paths,
                                dest_dir,
                            },
                        ],
                        undoable: false,
                        clear_clipboard_after_move: false,
                    })
                });
            }
            Dialog::ArchivePassword {
                archive,
                item: Some((inner, name)),
                ..
            } => {
                self.name_input.update(cx, |input, cx| input.set_value("", window, cx));
                // Kept in memory only, so the next file from this archive opens without asking.
                self.zip_passwords.insert(archive.clone(), typed);
                self.open_from_zip(archive, inner, name, cx);
            }
            Dialog::ArchivePassword { archive, .. } => {
                self.name_input.update(cx, |input, cx| input.set_value("", window, cx));
                self.set_notice("Extracting\u{2026}".into(), cx);
                let tx = self.ops_tx.clone();
                cx.background_executor()
                    .spawn(async move {
                        let msg = match bolt_core::archive::extract_with(&archive, Some(&typed)) {
                            Ok(folder) => OpMsg::Notice(format!(
                                "Extracted to {}",
                                folder.file_name().unwrap_or_default().to_string_lossy()
                            )),
                            Err(error) if error == "Wrong password" || error == "Type a password" => {
                                OpMsg::AskPassword {
                                    archive,
                                    wrong: true,
                                    item: None,
                                }
                            }
                            Err(error) => OpMsg::Notice(format!("Couldn\u{2019}t extract: {error}")),
                        };
                        let _ = tx.send(msg).await;
                    })
                    .detach();
            }
            Dialog::NewPassword { sources, .. } => {
                self.name_input.update(cx, |input, cx| input.set_value("", window, cx));
                if typed.is_empty() {
                    let error = Some("Type a password");
                    return self.open_dialog(Dialog::NewPassword { sources, error }, window, cx);
                }
                self.set_notice("Compressing\u{2026}".into(), cx);
                let tx = self.ops_tx.clone();
                cx.background_executor()
                    .spawn(async move {
                        let text = match bolt_core::archive::compress_with(&sources, ".zip", Some(&typed)) {
                            Ok(made) => format!(
                                "Made {} (password-protected)",
                                made.file_name().unwrap_or_default().to_string_lossy()
                            ),
                            Err(error) => format!("Couldn\u{2019}t compress: {error}"),
                        };
                        let _ = tx.send(OpMsg::Notice(text)).await;
                    })
                    .detach();
            }
            Dialog::Detail { path, field } => {
                self.write_detail(cx, move || bolt_core::details::write(&path, field, &typed));
            }
            Dialog::SelectPattern => {
                let tab = self.tab_mut();
                tab.selection.clear();
                let mut first = None;
                for row in 0..tab.row_count() {
                    if let Some(entry) = tab.entry_at(row)
                        && bolt_core::archive::name_matches(&typed, &tab.listing.name_string(entry as usize))
                    {
                        tab.selection.toggle(entry);
                        first.get_or_insert((row, entry));
                    }
                }
                if let Some((row, entry)) = first {
                    tab.cursor = Some(entry);
                    tab.scroll.scroll_to_item(row / tab.cols(), ScrollStrategy::Center);
                }
                let found = tab.selection.count();
                self.set_notice(format!("{} selected", count(found)), cx);
            }
            Dialog::NewFolder { parent, file, .. } => {
                if let Err(error) = ops::validate_name(&typed) {
                    self.dialog = Some(Dialog::NewFolder {
                        parent,
                        error: Some(error),
                        file,
                    });
                    return cx.notify();
                }
                let name = typed.trim().to_string();
                self.start_op(
                    if file {
                        Op::NewFile { parent, name }
                    } else {
                        Op::NewFolder { parent, name }
                    },
                    true,
                );
            }
        }
        self.close_dialog(window, cx);
    }

    // ---- Clipboard -------------------------------------------------------

    pub(crate) fn copy_selected(&mut self, cut: bool, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let text = match clipboard::set_files(&paths, cut) {
                    Ok(()) if cut => format!("Cut {}   \u{00B7}   Ctrl+V to move here", count(paths.len())),
                    Ok(()) => format!("Copied {} to the clipboard", count(paths.len())),
                    Err(error) => error,
                };
                let _ = tx.send(OpMsg::Notice(text)).await;
            })
            .detach();
    }

    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let dest_dir = self.tab().path.clone();
        self.start_job(move || {
            let (sources, cut) = clipboard::get_files().ok_or("There are no files on the clipboard")?;
            let op = if cut {
                Op::Move { sources, dest_dir }
            } else {
                Op::Copy { sources, dest_dir }
            };
            Ok(Job {
                ops: vec![op],
                undoable: true,
                clear_clipboard_after_move: cut,
            })
        });
        cx.notify();
    }

    /// Makes a shortcut here to each file or folder on the clipboard. The clipboard is left as it is.
    pub(crate) fn paste_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let dest_dir = self.tab().path.clone();
        let tx = self.ops_tx.clone();
        cx.background_executor()
            .spawn(async move {
                let text = match clipboard::get_files() {
                    None => "There are no files on the clipboard".to_string(),
                    Some((sources, _)) => {
                        let made = sources
                            .iter()
                            .filter(|source| bolt_core::shortcut::create(source, &dest_dir).is_ok())
                            .count();
                        match sources.len() - made {
                            0 => format!("Made {}", count_of(made, "shortcut")),
                            failed => format!("Made {}; {failed} failed", count_of(made, "shortcut")),
                        }
                    }
                };
                let _ = tx.send(OpMsg::Notice(text)).await;
            })
            .detach();
    }

    /// Makes a shortcut beside each selected item.
    pub(crate) fn create_shortcuts(&mut self, cx: &mut Context<Self>) {
        if self.zip_blocks() {
            return;
        }
        let (sources, dest_dir, tx) = (self.selected_paths(), self.tab().path.clone(), self.ops_tx.clone());
        cx.background_executor()
            .spawn(async move {
                let made = sources
                    .iter()
                    .filter(|source| bolt_core::shortcut::create(source, &dest_dir).is_ok())
                    .count();
                let text = match sources.len() - made {
                    0 => format!("Made {}", count_of(made, "shortcut")),
                    failed => format!("Made {}; {failed} failed", count_of(made, "shortcut")),
                };
                let _ = tx.send(OpMsg::Notice(text)).await;
            })
            .detach();
    }

    /// Tab in the rename box: keeps this name and starts renaming the item below.
    pub(crate) fn rename_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.dialog, Some(Dialog::Rename { .. })) {
            return;
        }
        let tab = self.tab();
        let next = (0..tab.row_count())
            .position(|row| tab.entry_at(row).is_some_and(|entry| Some(entry) == tab.cursor))
            .and_then(|row| (row + 1..tab.row_count()).find_map(|r| tab.entry_at(r).map(|entry| (r, entry))))
            .map(|(row, entry)| (row, tab.entry_path(entry), tab.listing.name_string(entry as usize)));
        self.confirm_dialog(window, cx);
        // Still open: the name was refused, so stay on this item.
        let (None, Some((row, path, name))) = (&self.dialog, next) else {
            return;
        };
        self.move_cursor_to(row, false, cx);
        self.name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.open_dialog(Dialog::Rename { path, error: None }, window, cx);
    }

    // ---- Undo ------------------------------------------------------------

    pub(crate) fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(changes) = self.undo_stack.pop() else {
            return self.set_notice("Nothing to undo".into(), cx);
        };
        // Moves, renames and copies can be done again afterwards.
        let moved: Vec<(PathBuf, PathBuf)> = changes
            .iter()
            .filter_map(|change| match change {
                Change::Moved { from, to } | Change::Renamed { from, to } => Some((from.clone(), to.clone())),
                _ => None,
            })
            .collect();
        let copied: Vec<(&PathBuf, Option<&std::path::Path>)> = changes
            .iter()
            .filter_map(|change| match change {
                Change::Copied { from, to } => Some((from, to.parent())),
                _ => None,
            })
            .collect();
        let one_folder = copied.first().and_then(|(_, dir)| *dir);
        if !changes.is_empty() && moved.len() == changes.len() {
            self.redo_stack.push(Redo::Restore(moved));
        } else if let Some(dest_dir) = one_folder
            && copied.len() == changes.len()
            && copied.iter().all(|(_, dir)| *dir == Some(dest_dir))
        {
            self.redo_stack.push(Redo::Copy {
                sources: copied.iter().map(|(from, _)| (*from).clone()).collect(),
                dest_dir: dest_dir.to_path_buf(),
            });
        } else {
            self.redo_stack.clear();
        }
        let (mut put_back, mut remove) = (Vec::new(), Vec::new());
        for change in changes.into_iter().rev() {
            match change {
                Change::Moved { from, to } | Change::Renamed { from, to } => put_back.push((to, from)),
                // Copies and new folders go to the Recycle Bin, never destroyed.
                Change::Copied { to, .. } => remove.push(to),
                Change::Created { path } => remove.push(path),
                Change::Deleted { .. } => {}
            }
        }
        let mut ops = Vec::new();
        if !put_back.is_empty() {
            ops.push(Op::Restore { items: put_back });
        }
        if !remove.is_empty() {
            ops.push(Op::Delete {
                paths: remove,
                permanent: false,
            });
        }
        self.start_job(move || {
            Ok(Job {
                ops,
                undoable: false,
                clear_clipboard_after_move: false,
            })
        });
        self.set_notice("Undoing\u{2026}".into(), cx);
    }

    /// Does the last undone move, rename or copy again.
    pub(crate) fn redo(&mut self, cx: &mut Context<Self>) {
        let Some(again) = self.redo_stack.pop() else {
            return self.set_notice("Nothing to redo (moves, renames and copies can be redone)".into(), cx);
        };
        self.redoing = true;
        match again {
            Redo::Restore(items) => self.start_op(Op::Restore { items }, true),
            Redo::Copy { sources, dest_dir } => self.start_op(Op::Copy { sources, dest_dir }, true),
        }
        self.set_notice("Redoing\u{2026}".into(), cx);
    }

    /// Ctrl+Space: adds or removes the item under the keyboard cursor.
    pub(crate) fn toggle_cursor_selection(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if let Some(entry) = tab.cursor {
            tab.selection.toggle(entry);
            cx.notify();
        }
    }

    // ---- Right-click menu ------------------------------------------------

    /// Opens the menu for a row, or for the folder itself when `row` is `None`.
    pub(crate) fn open_menu(
        &mut self,
        row: Option<usize>,
        at: Point<Pixels>,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::icons as I;
        use crate::ui::menu::{MenuCmd as C, MenuState, item, note};
        if self.tab().zip.is_some() && !self.tab().is_page() {
            return self.open_zip_menu(row, at, window, cx);
        }
        let pinned_paths: Vec<PathBuf> = self.places.iter().map(|p| p.path.clone()).collect();
        let two_panes = self.pane_tabs().len() == 2;
        let tab = self.tab_mut();
        let on_items = row.and_then(|row| tab.entry_at(row));
        let title;
        let items = match on_items {
            Some(entry) => {
                if !tab.selection.contains(entry) {
                    tab.select_only(entry);
                }
                let single = tab.selection.count() == 1;
                title = Some(if single {
                    SharedString::from(tab.listing.name_string(entry as usize))
                } else {
                    format!("{} items", tab.selection.count()).into()
                });
                let folder = single && tab.listing.entry(entry as usize).is_dir();
                let archive = single && !folder && bolt_core::archive::is_archive(&tab.entry_path(entry));
                let mut items = vec![
                    item(I::CUT, "Cut", "Ctrl+X", C::Cut).quick(),
                    item(I::COPY, "Copy", "Ctrl+C", C::Copy).quick(),
                    item(I::RENAME, "Rename", "F2", C::Rename).quick(),
                    item(I::DELETE, "Delete", "Del", C::Delete).danger().quick(),
                ];
                if single {
                    items.push(item(I::OPEN, "Open", "Enter", C::Open));
                    let media = single
                        && !folder
                        && bolt_core::rich::kind_of(&String::from_utf16_lossy(tab.listing.ext(entry as usize)))
                            == Some(bolt_core::rich::Kind::Media);
                    if media && tab.zip.is_none() {
                        items.push(item(I::PLAY, "Play", "", C::Play));
                    }
                }
                if folder {
                    items.push(item(I::PLUS, "Open in new tab", "", C::OpenInNewTab));
                    items.push(item(I::WINDOW, "Open in new window", "", C::OpenInNewWindow));
                    let path = tab.entry_path(entry);
                    items.push(
                        if pinned_paths
                            .iter()
                            .any(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
                        {
                            item(I::UNPIN, "Unpin from sidebar", "", C::Unpin(path))
                        } else {
                            item(I::PIN, "Pin to sidebar", "", C::Pin(path))
                        },
                    );
                }
                items.push(item(I::DUPLICATE, "Duplicate", "Ctrl+Alt+D", C::Duplicate).divider());
                items.push(item(I::ZIP, "Compress to ZIP", "", C::Compress));
                items.push(item(I::ZIP, "Compress to", "", C::CompressMenu));
                if archive {
                    items.push(item(I::UNZIP, "Extract to a new folder", "", C::Extract));
                }
                if !single {
                    items.push(item(I::NEW_FOLDER, "New folder with selection", "", C::GroupIntoFolder));
                }
                if two_panes {
                    items.push(item(I::DUAL, "Copy to other pane", "", C::ToOtherPane(false)).divider());
                    items.push(item(I::DUAL, "Move to other pane", "", C::ToOtherPane(true)));
                }
                items.push(item(I::COPY_PATH, "Copy path", "Ctrl+Shift+C", C::CopyPath).divider());
                items.push(item(I::COPY, "Copy name", "", C::CopyName));
                if single && !folder {
                    items.push(item(I::HASH, "Copy SHA-256", "", C::Checksum));
                    items.push(item(I::OPEN, "Open with\u{2026}", "", C::OpenWith).divider());
                    let ext = tab.listing.ext(entry as usize);
                    let printable =
                        theme::PRINTABLE.contains(&String::from_utf16_lossy(ext).to_ascii_lowercase().as_str());
                    let kind = String::from_utf16_lossy(ext).to_ascii_lowercase();
                    if theme::DETAIL_TYPES.contains(&kind.as_str()) {
                        items.push(item(I::TAG, "Edit details", "", C::DetailsMenu));
                    }
                    if printable || crate::icons::is_picture(ext) {
                        items.push(item(I::PRINT, "Print and picture tools", "", C::ActionsMenu));
                    }
                    // Windows' own actions, run by their verb.
                    if theme::MOUNTABLE.contains(&kind.as_str()) {
                        items.push(item(I::DRIVE_DISC, "Mount", "", C::Verb("mount")));
                    }
                    items.push(item(I::SHARE, "Share", "", C::Verb("Windows.ModernShare")));
                    items.push(item(I::STAR, "Add to Favourites", "", C::Verb("pintohomefile")));
                } else if single {
                    items.push(item(I::PIN, "Pin to Quick access", "", C::Verb("pintohome")).divider());
                    items.push(item(I::PIN, "Pin to Start", "", C::Verb("PinToStartScreen")));
                }
                items.push(item(I::FILE_LINK, "Create shortcut", "", C::CreateShortcut));
                if single {
                    items.push(item(I::PROPERTIES, "Properties", "Alt+Enter", C::Properties).divider());
                }
                // Entries from other apps arrive a moment later.
                items.push(note("Loading more\u{2026}"));
                items
            }
            None => {
                tab.selection.clear();
                let here = tab.path.clone();
                title = here.file_name().map(|name| name.to_string_lossy().into_owned().into());
                let pin = if pinned_paths
                    .iter()
                    .any(|p| p.as_os_str().eq_ignore_ascii_case(here.as_os_str()))
                {
                    item(I::UNPIN, "Unpin this folder", "", C::Unpin(here))
                } else {
                    item(I::PIN, "Pin this folder", "", C::Pin(here))
                };
                vec![
                    item(I::NEW_FOLDER, "New folder", "Ctrl+Shift+N", C::NewFolder),
                    item(I::NEW_FILE, "New", "", C::NewMenu),
                    item(I::PASTE, "Paste", "Ctrl+V", C::Paste),
                    item(I::PASTE, "Paste shortcut", "", C::PasteShortcut),
                    item(I::TERMINAL, "Open in Terminal", "Ctrl+`", C::Terminal).divider(),
                    item(I::CODE, "Open in VS Code", "", C::Code),
                    item(I::COPY_PATH, "Copy path", "Ctrl+Shift+C", C::CopyPath),
                    pin.divider(),
                    item(I::SIZES, "Calculate folder sizes", "", C::FolderSizes),
                    item(I::VIEW_LIST, "View", "", C::ViewMenu).divider(),
                    item(I::SORT_ASC, "Sort by", "", C::SortMenu),
                    item(I::GROUP, "Group by", "", C::GroupMenu),
                    item(I::SELECT_ALL, "Select all", "Ctrl+A", C::SelectAll).divider(),
                    item(I::SELECT_ALL, "Invert selection", "Ctrl+I", C::InvertSelection),
                    item(I::PATTERN, "Select by name\u{2026}", "Ctrl+Shift+X", C::SelectPattern),
                    item(I::REFRESH, "Refresh", "F5", C::Refresh),
                    item(I::PROPERTIES, "Properties", "", C::Properties).divider(),
                    // What other apps offer for the folder itself (open in an editor, a terminal).
                    note("Loading more\u{2026}"),
                ]
            }
        };
        self.menu_token += 1;
        let token = self.menu_token;
        self.menu = Some(MenuState {
            at,
            title,
            items,
            root: None,
            active: None,
            token,
            chooser: None,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();

        if let Some(owner) = self.hwnd {
            let (tx, tx_done) = (self.ops_tx.clone(), self.ops_tx.clone());
            // With nothing under the pointer the menu is about the folder being shown.
            let (paths, for_folder) = match on_items {
                Some(_) => (self.selected_paths(), false),
                None => (vec![self.tab().path.clone()], true),
            };
            menu::query(
                owner,
                paths,
                modifiers.shift,
                move |items, chooser| {
                    let _ = tx.send_blocking(OpMsg::ShellItems { token, items, chooser });
                },
                move |outcome| {
                    let msg = match outcome {
                        // Renaming the folder you are inside is not offered from here.
                        menu::MenuOutcome::Rename if for_folder => return,
                        menu::MenuOutcome::Rename => OpMsg::StartRename,
                        menu::MenuOutcome::Failed(error) => OpMsg::Notice(format!("That didn\u{2019}t work: {error}")),
                        menu::MenuOutcome::Dismissed | menu::MenuOutcome::Invoked => return,
                    };
                    let _ = tx_done.send_blocking(msg);
                },
            );
        }
    }

    pub(crate) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.focus_list(window, cx);
        cx.notify();
    }

    pub(crate) fn move_menu(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            let n = menu.items.len() as isize;
            let next = match menu.active {
                Some(ix) => (ix as isize + delta).rem_euclid(n),
                None if delta > 0 => 0,
                None => n - 1,
            };
            menu.active = Some(next as usize);
            cx.notify();
        }
    }

    pub(crate) fn run_menu_cmd(&mut self, cmd: crate::ui::menu::MenuCmd, window: &mut Window, cx: &mut Context<Self>) {
        use crate::ui::menu::{MenuCmd as C, item, shell_rows};
        // Submenus swap the rows in place; everything else closes the menu.
        match &cmd {
            C::None => return,
            C::Sub(children) => {
                if let Some(menu) = &mut self.menu {
                    let mut rows = vec![item(crate::icons::BACK, "Back", "", C::Back)];
                    rows.extend(shell_rows(children, false));
                    if let Some(first) = rows.get_mut(1) {
                        first.divider = true;
                    }
                    let previous = std::mem::replace(&mut menu.items, rows);
                    menu.root.get_or_insert(previous);
                    menu.active = None;
                    cx.notify();
                }
                return;
            }
            C::DetailsMenu => {
                use crate::icons as I;
                use bolt_core::details::Field;
                let mut rows = vec![
                    item(I::BACK, "Back", "", C::Back),
                    item(I::RENAME, "Title\u{2026}", "", C::EditDetail(Field::Title)).divider(),
                    item(I::TAG, "Tags\u{2026}", "", C::EditDetail(Field::Tags)),
                    item(I::RENAME, "Comment\u{2026}", "", C::EditDetail(Field::Comment)),
                ];
                for stars in (1..=5u8).rev() {
                    let label = format!("{stars} star{}", if stars == 1 { "" } else { "s" });
                    let mut row = item(I::STAR, "", "", C::Rate(stars));
                    row.label = label.into();
                    rows.push(if stars == 5 { row.divider() } else { row });
                }
                rows.push(item(I::STAR, "No rating", "", C::Rate(0)));
                if let Some(menu) = &mut self.menu {
                    let previous = std::mem::replace(&mut menu.items, rows);
                    menu.root.get_or_insert(previous);
                    menu.active = None;
                    cx.notify();
                }
                return;
            }
            C::EditDetail(field) => {
                let field = *field;
                if let Some(path) = self.selected_paths().into_iter().next() {
                    let tx = self.ops_tx.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let msg = match bolt_core::details::read(&path, field) {
                                Ok(value) => OpMsg::Detail { path, field, value },
                                Err(error) => OpMsg::Notice(error),
                            };
                            let _ = tx.send(msg).await;
                        })
                        .detach();
                }
            }
            C::Rate(stars) => {
                let stars = *stars;
                if let Some(path) = self.selected_paths().into_iter().next() {
                    self.write_detail(cx, move || bolt_core::details::rate(&path, stars));
                }
            }
            C::ActionsMenu => {
                use crate::icons as I;
                let Some(path) = self.selected_paths().into_iter().next() else {
                    return;
                };
                let ext = path
                    .extension()
                    .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let wide: Vec<u16> = ext.encode_utf16().collect();
                let mut rows = vec![item(I::BACK, "Back", "", C::Back)];
                if theme::PRINTABLE.contains(&ext.as_str()) {
                    rows.push(item(I::PRINT, "Print", "", C::Verb("print")).divider());
                }
                if crate::icons::is_picture(&wide) {
                    rows.push(item(I::ROTATE_CW, "Rotate right", "", C::Verb("rotate90")).divider());
                    rows.push(item(I::ROTATE_CCW, "Rotate left", "", C::Verb("rotate270")));
                    rows.push(item(
                        I::WALLPAPER,
                        "Set as desktop background",
                        "",
                        C::Verb("setdesktopwallpaper"),
                    ));
                }
                if let Some(menu) = &mut self.menu {
                    let previous = std::mem::replace(&mut menu.items, rows);
                    menu.root.get_or_insert(previous);
                    menu.active = None;
                    cx.notify();
                }
                return;
            }
            C::CompressMenu => {
                use crate::icons as I;
                let mut rows = vec![item(I::BACK, "Back", "", C::Back)];
                for (ix, (label, ext)) in theme::COMPRESS_KINDS.iter().enumerate() {
                    let row = item(I::ZIP, label, "", C::CompressAs(ext));
                    rows.push(if ix == 0 { row.divider() } else { row });
                }
                rows.push(item(I::LOCK, "ZIP with password\u{2026}", "", C::CompressPassword).divider());
                if let Some(menu) = &mut self.menu {
                    let previous = std::mem::replace(&mut menu.items, rows);
                    menu.root.get_or_insert(previous);
                    menu.active = None;
                    cx.notify();
                }
                return;
            }
            C::NewMenu => {
                use crate::icons as I;
                let mut rows = vec![
                    item(I::BACK, "Back", "", C::Back),
                    item(I::NEW_FOLDER, "Folder", "Ctrl+Shift+N", C::NewFolder).divider(),
                ];
                for (ix, (label, name)) in theme::NEW_FILE_KINDS.iter().enumerate() {
                    let hint = if ix == 0 { "Ctrl+Alt+N" } else { "" };
                    rows.push(item(I::NEW_FILE, label, hint, C::NewOf(name)));
                }
                if let Some(menu) = &mut self.menu {
                    let previous = std::mem::replace(&mut menu.items, rows);
                    menu.root.get_or_insert(previous);
                    menu.active = None;
                    cx.notify();
                }
                return;
            }
            C::SortMenu | C::ViewMenu | C::GroupMenu => {
                use crate::icons as I;
                use crate::tab::ViewMode;
                use bolt_core::SortKey;
                let (sort, view, group) = (self.tab().sort.key, self.tab().view_mode, self.tab().sort.group);
                let tick = |on: bool| if on { "\u{2713}" } else { "" };
                let mut rows = vec![item(I::BACK, "Back", "", C::Back)];
                if matches!(cmd, C::SortMenu) {
                    for (key, label) in [
                        (SortKey::Name, "Name"),
                        (SortKey::Modified, "Date modified"),
                        (SortKey::Created, "Date created"),
                        (SortKey::Kind, "Type"),
                        (SortKey::Size, "Size"),
                    ] {
                        rows.push(item(I::SORT_ASC, label, tick(sort == key), C::SortBy(key)));
                    }
                } else if matches!(cmd, C::GroupMenu) {
                    for (key, label) in [
                        (None, "None"),
                        (Some(SortKey::Name), "Name"),
                        (Some(SortKey::Modified), "Date modified"),
                        (Some(SortKey::Kind), "Type"),
                        (Some(SortKey::Size), "Size"),
                    ] {
                        rows.push(item(I::GROUP, label, tick(group == key), C::GroupBy(key)));
                    }
                } else {
                    for (mode, glyph, label) in [
                        (ViewMode::List, I::VIEW_LIST, "Details"),
                        (ViewMode::Grid, I::VIEW_GRID, "Icons"),
                        (ViewMode::Compact, I::VIEW_COMPACT, "List"),
                        (ViewMode::Tiles, I::VIEW_TILES, "Tiles"),
                        (ViewMode::Content, I::VIEW_CONTENT, "Content"),
                        (ViewMode::Gallery, I::VIEW_GALLERY, "Gallery"),
                        (ViewMode::Columns, I::VIEW_COLUMNS, "Columns"),
                    ] {
                        rows.push(item(glyph, label, tick(view == mode), C::View(mode)));
                    }
                    rows.push(
                        item(
                            I::VIEW_GALLERY,
                            "Pictures from subfolders",
                            tick(self.tab().deep),
                            C::Deep,
                        )
                        .divider(),
                    );
                }
                rows[1].divider = true;
                if let Some(menu) = &mut self.menu {
                    let previous = std::mem::replace(&mut menu.items, rows);
                    menu.root.get_or_insert(previous);
                    menu.active = None;
                    cx.notify();
                }
                return;
            }
            C::Back => {
                if let Some(menu) = &mut self.menu
                    && let Some(root) = menu.root.take()
                {
                    menu.items = root;
                    menu.active = None;
                    cx.notify();
                }
                return;
            }
            _ => {}
        }
        let Some(menu) = self.menu.take() else { return };
        self.focus_list(window, cx);
        cx.notify();
        match cmd {
            C::Open => self.open_selected_or_first(window, cx),
            C::OpenInNewTab => {
                if let Some(path) = self.selected_paths().into_iter().next() {
                    self.open_tab(path, window, cx);
                }
            }
            C::Cut => self.copy_selected(true, cx),
            C::Copy => self.copy_selected(false, cx),
            C::Paste => self.paste(cx),
            C::Rename => self.rename_selected(window, cx),
            C::Delete => self.delete_selected(cx),
            C::NewFolder => self.new_folder(window, cx),
            C::NewOf(name) => self.new_file_named(name, window, cx),
            C::PasteShortcut => self.paste_shortcut(cx),
            C::OpenWith => {
                if let Some(path) = self.selected_paths().into_iter().next() {
                    let tx = self.ops_tx.clone();
                    bolt_core::shell::open_with_chooser(path, move |error| {
                        let _ = tx.send_blocking(OpMsg::Notice(format!("Couldn\u{2019}t show Open with: {error}")));
                    });
                }
            }
            C::CreateShortcut => self.create_shortcuts(cx),
            C::CopyPath => self.copy_path(cx),
            C::InvertSelection => self.invert_selection(cx),
            C::CopyName => self.copy_name(cx),
            C::GroupIntoFolder => self.group_into_folder(window, cx),
            C::ToOtherPane(moving) => self.send_to_other_pane(moving, cx),
            C::CloseTab(ix) => self.close_tab(ix, window, cx),
            C::MoveTabToWindow(ix) => self.move_tab_to_window(ix, window, cx),
            C::OpenPathInNewWindow(path) => self.new_window(path, window, cx),
            C::OpenInNewWindow => {
                let tab = self.tab();
                let folder = tab
                    .cursor
                    .filter(|&entry| tab.listing.entry(entry as usize).is_dir())
                    .map(|entry| tab.entry_path(entry));
                if let Some(path) = folder {
                    self.new_window(path, window, cx);
                }
            }
            C::CloseOtherTabs(ix) => self.close_tabs_where(|other| other != ix, window, cx),
            C::CloseTabsToRight(ix) => self.close_tabs_where(|other| other > ix, window, cx),
            C::DuplicateTabAt(ix) => {
                if let Some(path) = self.tabs.get(ix).map(|tab| tab.path.clone()) {
                    self.open_tab(path, window, cx);
                }
            }
            C::ReopenTab => {
                if let Some(path) = self.closed_tabs.pop() {
                    self.open_tab(path, window, cx);
                }
            }
            C::SelectPattern => self.select_by_pattern(window, cx),
            C::Duplicate => self.duplicate_selected(),
            C::Compress => self.compress_selected(".zip", cx),
            C::CompressAs(ext) => self.compress_selected(ext, cx),
            C::CompressPassword => {
                let sources = self.selected_paths();
                if !sources.is_empty() && !self.zip_blocks() {
                    self.name_input.update(cx, |input, cx| input.set_value("", window, cx));
                    self.open_dialog(Dialog::NewPassword { sources, error: None }, window, cx);
                }
            }
            C::Play => {
                if let Some(path) = self.selected_paths().into_iter().next() {
                    self.play_media(path, cx);
                }
            }
            C::Verb(verb) => {
                if let Some(path) = self.selected_paths().into_iter().next() {
                    self.run_verb_on(path, verb);
                }
            }
            C::VerbOn(path, verb) => self.run_verb_on(path, verb),
            C::NetDrive(disconnect) => self.network_drive(disconnect),
            C::Extract => self.extract_selected(cx),
            C::ZipExtract(all) => self.extract_from_zip(all, cx),
            C::Checksum => self.checksum_selected(cx),
            C::Terminal => self.open_folder_in(false, cx),
            C::Code => self.open_folder_in(true, cx),
            C::Refresh => self.refresh(window, cx),
            C::FolderSizes => self.calculate_folder_sizes(cx),
            C::SelectAll => self.tab_mut().select_all(),
            C::Properties => {
                let path = self
                    .selected_paths()
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| self.tab().path.clone());
                let tx = self.ops_tx.clone();
                bolt_core::shell::show_properties(path, move |error| {
                    let _ = tx.send_blocking(OpMsg::Notice(format!("Couldn\u{2019}t show properties: {error}")));
                });
            }
            C::OpenPath(path) => self.navigate(path, window, cx),
            C::OpenPathInNewTab(path) => self.open_tab(path, window, cx),
            C::Pin(path) => self.pin(path, None, cx),
            C::Unpin(path) => self.unpin(&path, cx),
            C::PropertiesOf(path) => {
                let tx = self.ops_tx.clone();
                bolt_core::shell::show_properties(path, move |error| {
                    let _ = tx.send_blocking(OpMsg::Notice(format!("Couldn\u{2019}t show properties: {error}")));
                });
            }
            C::Shell(id) => {
                if let Some(chooser) = &menu.chooser {
                    let _ = chooser.send(id);
                }
            }
            C::ToggleColumn(ix) => {
                if let Some(wanted) = self.cols_wanted.get_mut(ix) {
                    *wanted = !*wanted;
                    self.save_settings(cx);
                    let ids: Vec<u64> = self.tabs.iter().map(|tab| tab.id).collect();
                    for id in ids {
                        self.load_props(id, cx);
                    }
                }
            }
            C::SortBy(key) => self.sort_by(key, cx),
            C::GroupBy(key) => {
                if key.is_some() && self.tab().view_mode != crate::tab::ViewMode::List {
                    // Groups are a feature of the details list.
                    self.set_view_mode(crate::tab::ViewMode::List, cx);
                }
                self.group_by(key, cx);
            }
            C::View(mode) => self.set_view_mode(mode, cx),
            C::Deep => self.toggle_deep(window, cx),
            C::Sub(_)
            | C::SortMenu
            | C::ViewMenu
            | C::GroupMenu
            | C::NewMenu
            | C::CompressMenu
            | C::ActionsMenu
            | C::DetailsMenu
            | C::EditDetail(_)
            | C::Rate(_)
            | C::Back
            | C::None => {}
        }
    }

    fn open_selected_or_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        let entry = tab
            .cursor
            .filter(|&e| tab.selection.contains(e))
            .or_else(|| tab.selection.iter().next());
        if let Some(row) = entry.and_then(|e| tab.row_of(e)) {
            self.open_row(row, window, cx);
        }
    }

    // ---- Folder sizes ------------------------------------------------------

    /// Adds up every folder in the current listing on background threads.
    /// Results arrive one folder at a time; leaving the folder stops the work.
    pub(crate) fn calculate_folder_sizes(&mut self, cx: &mut Context<Self>) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let tx = self.ops_tx.clone();
        let tab = self.tab_mut();
        let folders: Vec<(Vec<u16>, PathBuf)> = (0..tab.listing.len())
            .filter(|&i| tab.listing.entry(i).is_dir() && !tab.listing.entry(i).is_link())
            .map(|i| (tab.listing.name(i).to_vec(), tab.entry_path(i as u32)))
            .collect();
        if folders.is_empty() {
            return self.set_notice("No folders here to measure".into(), cx);
        }
        tab.size_cancel.store(true, Ordering::Relaxed);
        tab.size_cancel = Arc::new(AtomicBool::new(false));
        tab.folder_sizes.clear();
        tab.sizing = true;
        let (tab_id, cancel) = (tab.id, tab.size_cancel.clone());
        let (work, next) = (Arc::new(folders), Arc::new(AtomicUsize::new(0)));
        for _ in 0..theme::SIZE_WORKERS.min(work.len()) {
            let (work, next, cancel, tx) = (work.clone(), next.clone(), cancel.clone(), tx.clone());
            let _ = std::thread::Builder::new().name("folder-size".into()).spawn(move || {
                loop {
                    let ix = next.fetch_add(1, Ordering::Relaxed);
                    let Some((name, path)) = work.get(ix) else { break };
                    let Some(size) = bolt_core::size::folder_size(path, &cancel) else {
                        break;
                    };
                    let sized = OpMsg::FolderSized {
                        tab_id,
                        token: cancel.clone(),
                        name: name.clone(),
                        size,
                        of: work.len(),
                    };
                    if tx.send_blocking(sized).is_err() {
                        break;
                    }
                }
            });
        }
        cx.notify();
    }

    // ---- Pinned folders ----------------------------------------------------

    pub(crate) fn is_pinned(&self, path: &std::path::Path) -> bool {
        self.places
            .iter()
            .any(|p| p.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
    }

    /// Writes the pin list on a background thread.
    fn save_pins(&self, cx: &mut Context<Self>) {
        let (pins, tx) = (self.places.clone(), self.ops_tx.clone());
        cx.set_global(crate::workspace::Shared {
            from: cx.entity_id(),
            value: pins.clone(),
        });
        cx.background_executor()
            .spawn(async move {
                let saved = bolt_core::pins::pins_file().map(|file| bolt_core::pins::save(&file, &pins));
                if !matches!(saved, Some(Ok(()))) {
                    let _ = tx
                        .send(OpMsg::Notice("Couldn\u{2019}t save the pinned folders".into()))
                        .await;
                }
            })
            .detach();
    }

    /// Pins a folder to the sidebar, at `index` or at the end.
    pub(crate) fn pin(&mut self, path: PathBuf, index: Option<usize>, cx: &mut Context<Self>) {
        if !self.places_loaded || self.is_pinned(&path) {
            return;
        }
        let place = bolt_core::pins::place_for(&path, &self.known_places);
        let at = index.unwrap_or(self.places.len()).min(self.places.len());
        self.set_notice(format!("Pinned {}", place.name), cx);
        self.places.insert(at, place);
        self.save_pins(cx);
    }

    pub(crate) fn unpin(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let before = self.places.len();
        self.places
            .retain(|p| !p.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()));
        if self.places.len() != before {
            self.save_pins(cx);
            cx.notify();
        }
    }

    /// Drag-reorder: moves the pin at `from` to sit where `to` is.
    pub(crate) fn move_pin(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from != to && from < self.places.len() && to < self.places.len() {
            let place = self.places.remove(from);
            self.places.insert(to, place);
            self.save_pins(cx);
            cx.notify();
        }
    }

    /// The menu for a sidebar entry.
    pub(crate) fn open_place_menu(
        &mut self,
        path: PathBuf,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::icons as I;
        use crate::ui::menu::{MenuCmd as C, MenuState, item};
        let mut items = vec![
            item(I::OPEN, "Open", "", C::OpenPath(path.clone())),
            item(I::PLUS, "Open in new tab", "", C::OpenPathInNewTab(path.clone())),
            item(
                I::WINDOW,
                "Open in new window",
                "",
                C::OpenPathInNewWindow(path.clone()),
            ),
        ];
        if self.is_pinned(&path) {
            items.push(item(I::UNPIN, "Unpin from sidebar", "", C::Unpin(path.clone())).divider());
        } else {
            items.push(item(I::PIN, "Pin to sidebar", "", C::Pin(path.clone())).divider());
        }
        // A drive: what its kind allows.
        let shown = path.to_string_lossy().trim_end_matches('\\').to_ascii_uppercase();
        let drive = self
            .drives
            .iter()
            .find(|drive| drive.letter.trim_end_matches('\\').eq_ignore_ascii_case(&shown));
        match drive.map(|drive| drive.kind) {
            Some(kind @ (bolt_core::places::DriveKind::Removable | bolt_core::places::DriveKind::Optical)) => {
                items.push(item(I::UNPLUG, "Eject", "", C::VerbOn(path.clone(), "eject")).divider());
                if kind == bolt_core::places::DriveKind::Removable {
                    // Opens Windows' own Format window, which asks before it does anything.
                    items.push(item(
                        I::DRIVE_DISC,
                        "Format\u{2026}",
                        "",
                        C::VerbOn(path.clone(), "format"),
                    ));
                }
            }
            Some(bolt_core::places::DriveKind::Fixed) => {
                items.push(item(I::DRIVE_DISC, "Format\u{2026}", "", C::VerbOn(path.clone(), "format")).divider());
            }
            Some(bolt_core::places::DriveKind::Network) => {
                items.push(item(I::UNPLUG, "Disconnect\u{2026}", "", C::NetDrive(true)).divider());
            }
            _ => {}
        }
        items.push(item(I::PROPERTIES, "Properties", "", C::PropertiesOf(path.clone())).divider());
        self.menu_token += 1;
        self.menu = Some(MenuState {
            at,
            title: path.file_name().map(|name| name.to_string_lossy().into_owned().into()),
            items,
            root: None,
            active: None,
            token: self.menu_token,
            chooser: None,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// The list header's menu: which columns to show.
    pub(crate) fn open_columns_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::icons as I;
        use crate::ui::menu::{MenuCmd as C, MenuState, item};
        let tick = |on: bool| if on { "\u{2713}" } else { "" };
        let items = theme::COL_LABELS
            .into_iter()
            .enumerate()
            .map(|(ix, label)| item(I::VIEW_COLUMNS, label, tick(self.cols_wanted[ix]), C::ToggleColumn(ix)))
            .collect();
        self.menu_token += 1;
        self.menu = Some(MenuState {
            at,
            title: Some("Columns".into()),
            items,
            root: None,
            active: None,
            token: self.menu_token,
            chooser: None,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// A menu that lists folders to go to: history, recent places, a path segment's subfolders.
    pub(crate) fn open_paths_menu(
        &mut self,
        title: String,
        paths: Vec<PathBuf>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::icons as I;
        use crate::ui::menu::{MenuCmd as C, MenuState, item, note};
        let mut items: Vec<_> = paths
            .into_iter()
            .map(|path| {
                let mut entry = item(I::FOLDER, "", "", C::OpenPath(path.clone()));
                entry.label = match path.file_name() {
                    Some(name) => name.to_string_lossy().into_owned().into(),
                    None => path.display().to_string().into(),
                };
                entry
            })
            .collect();
        if items.is_empty() {
            items.push(note("Nothing here"));
        }
        self.menu_token += 1;
        self.menu = Some(MenuState {
            at,
            title: Some(title.into()),
            items,
            root: None,
            active: None,
            token: self.menu_token,
            chooser: None,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// The folders a tab can go back or forward to, nearest first.
    pub(crate) fn open_history_menu(
        &mut self,
        forward: bool,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tab();
        let stack = if forward { &tab.forward } else { &tab.back };
        let mut paths: Vec<PathBuf> = Vec::new();
        for path in stack.iter().rev() {
            if !paths.contains(path) {
                paths.push(path.clone());
            }
            if paths.len() == theme::HISTORY_SHOWN {
                break;
            }
        }
        if paths.is_empty() {
            return;
        }
        let title = if forward { "Forward" } else { "Back" };
        self.open_paths_menu(title.into(), paths, at, window, cx);
    }

    /// Lists the folders inside `parent` (off the UI thread) and shows them as a dropdown.
    pub(crate) fn open_subfolders_menu(&mut self, parent: PathBuf, at: Point<Pixels>, cx: &mut Context<Self>) {
        let tx = self.ops_tx.clone();
        let show_hidden = self.show_hidden;
        cx.background_executor()
            .spawn(async move {
                use std::os::windows::fs::MetadataExt;
                const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
                let mut paths: Vec<PathBuf> = std::fs::read_dir(&parent)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|entry| {
                        // The find data already has the attributes: no extra call per entry.
                        entry.metadata().is_ok_and(|meta| {
                            meta.is_dir() && (show_hidden || meta.file_attributes() & HIDDEN_OR_SYSTEM == 0)
                        })
                    })
                    .map(|entry| entry.path())
                    .take(theme::SUBFOLDERS_SHOWN)
                    .collect();
                paths.sort_by_key(|path| path.file_name().map(|name| name.to_string_lossy().to_lowercase()));
                let title = match parent.file_name() {
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => parent.display().to_string(),
                };
                let _ = tx.send_blocking(OpMsg::Folders { at, title, paths });
            })
            .detach();
    }

    // ---- Drag and drop ---------------------------------------------------

    /// What a drag that started on `entry` carries: the whole selection if the
    /// entry is part of it, otherwise just that entry. Each path is paired
    /// with whether it is a folder.
    pub(crate) fn drag_entries(&self, entry: u32) -> Vec<(PathBuf, bool)> {
        let tab = self.tab();
        let one = |e: u32| (tab.entry_path(e), tab.listing.entry(e as usize).is_dir());
        if tab.selection.contains(entry) {
            tab.selection.iter().map(one).collect()
        } else {
            vec![one(entry)]
        }
    }

    /// Files were dropped on a folder. Like Explorer: move within a drive,
    /// copy across drives, and Ctrl always copies. Conflicts are asked about.
    pub(crate) fn drop_paths(&mut self, sources: Vec<PathBuf>, dest_dir: PathBuf, copy: bool, cx: &mut Context<Self>) {
        let sources: Vec<PathBuf> = sources
            .into_iter()
            .filter(|s| s.parent() != Some(dest_dir.as_path()) || copy)
            .collect();
        if sources.is_empty() {
            return;
        }
        if sources.iter().any(|s| dest_dir.starts_with(s)) {
            return self.set_notice("A folder can\u{2019}t be dropped into itself".into(), cx);
        }
        let same_drive = sources
            .iter()
            .all(|s| s.components().next() == dest_dir.components().next());
        let op = if same_drive && !copy {
            Op::Move { sources, dest_dir }
        } else {
            Op::Copy { sources, dest_dir }
        };
        self.start_op(op, true);
        cx.notify();
    }
}
