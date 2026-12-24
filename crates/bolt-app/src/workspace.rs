//! The window's root view: tabs, navigation, selection and keyboard actions.
//!
//! Everything here runs on the UI thread and must stay in-memory only.
//! Directory reads, sorting and shell calls are sent to background threads
//! and come back as messages.

use crate::file_ops::{Dialog, OpMsg};
use crate::tab::{LoadState, Tab, ViewMode};
use crate::{perf, resident, theme};
use bolt_core::places::{Drive, Place};
use bolt_core::{CancelToken, ListError, ListOptions, Listing, OrderView, SortKey, SortSpec, fold_str, list_dir};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

actions!(
    bolt,
    [
        MoveUp,
        MoveDown,
        ExtendUp,
        ExtendDown,
        PageUp,
        PageDown,
        ExtendPageUp,
        ExtendPageDown,
        MoveFirst,
        MoveLast,
        FocusUp,
        FocusDown,
        FocusFirst,
        FocusLast,
        CycleRegion,
        SideUp,
        SideDown,
        SideFirst,
        SideLast,
        SideOpen,
        SideLeave,
        ExtendFirst,
        ExtendLast,
        OpenSelected,
        Delete,
        DeletePermanently,
        Rename,
        NewFolder,
        Copy,
        Cut,
        Paste,
        Undo,
        DialogConfirm,
        DialogNext,
        MoveLeft,
        MoveRight,
        ExtendLeft,
        ExtendRight,
        OpenSettings,
        ToggleDual,
        SwitchPane,
        OpenPalette,
        TogglePreview,
        QuickLook,
        ViewList,
        ViewGrid,
        ViewColumns,
        ViewCompact,
        ViewTiles,
        ViewContent,
        MenuUp,
        MenuDown,
        MenuConfirm,
        GoUp,
        GoBack,
        GoForward,
        Refresh,
        SelectAll,
        Cancel,
        NewTab,
        NewWindow,
        CloseTab,
        NextTab,
        PrevTab,
        ToggleSidebar,
        EditPath,
        CompletePath,
        FocusFilter,
        ToggleHidden,
        ShowProperties,
        Redo,
        ToggleCursorSelection,
        DuplicateItems,
        SelectPattern,
        IconsLarger,
        IconsSmaller,
        IconsNormal,
        ToggleFullscreen,
        ReopenTab,
        DuplicateTab,
        CopyPath,
        InvertSelection,
        SelectNone,
        NewFile,
        ShowMenu,
        OpenTerminal,
        Tab1,
        Tab2,
        Tab3,
        Tab4,
        Tab5,
        Tab6,
        Tab7,
        Tab8,
        TabLast,
    ]
);

pub const CONTEXT_ROOT: &str = "Bolt";
pub const CONTEXT_DIALOG: &str = "Dialog";
pub const CONTEXT_MENU: &str = "Menu";
pub const CONTEXT_PALETTE: &str = "Palette";
pub const CONTEXT_PATH_BAR: &str = "PathBar";
pub const CONTEXT_SIDEBAR: &str = "Sidebar";
pub const CONTEXT_LIST: &str = "FileList";

pub fn bind_keys(cx: &mut App) {
    let list = Some(CONTEXT_LIST);
    let root = Some(CONTEXT_ROOT);
    cx.bind_keys([
        KeyBinding::new("ctrl-=", IconsLarger, root),
        KeyBinding::new("ctrl-+", IconsLarger, root),
        KeyBinding::new("ctrl--", IconsSmaller, root),
        KeyBinding::new("ctrl-0", IconsNormal, root),
        KeyBinding::new("ctrl-alt-d", DuplicateItems, list),
        KeyBinding::new("ctrl-shift-x", SelectPattern, list),
        KeyBinding::new("f4", EditPath, root),
        KeyBinding::new("tab", CompletePath, Some(CONTEXT_PATH_BAR)),
        KeyBinding::new("ctrl-e", FocusFilter, root),
        KeyBinding::new("f3", FocusFilter, root),
        KeyBinding::new("ctrl-d", Delete, list),
        KeyBinding::new("alt-enter", ShowProperties, list),
        KeyBinding::new("f11", ToggleFullscreen, root),
        KeyBinding::new("ctrl-shift-t", ReopenTab, root),
        KeyBinding::new("ctrl-shift-d", DuplicateTab, root),
        KeyBinding::new("ctrl-shift-c", CopyPath, list),
        KeyBinding::new("ctrl-i", InvertSelection, list),
        KeyBinding::new("ctrl-shift-a", SelectNone, list),
        KeyBinding::new("ctrl-alt-n", NewFile, list),
        KeyBinding::new("shift-f10", ShowMenu, list),
        KeyBinding::new("ctrl-`", OpenTerminal, root),
        KeyBinding::new("ctrl-1", Tab1, root),
        KeyBinding::new("ctrl-2", Tab2, root),
        KeyBinding::new("ctrl-3", Tab3, root),
        KeyBinding::new("ctrl-4", Tab4, root),
        KeyBinding::new("ctrl-5", Tab5, root),
        KeyBinding::new("ctrl-6", Tab6, root),
        KeyBinding::new("ctrl-7", Tab7, root),
        KeyBinding::new("ctrl-8", Tab8, root),
        KeyBinding::new("ctrl-9", TabLast, root),
        KeyBinding::new("left", MoveLeft, list),
        KeyBinding::new("right", MoveRight, list),
        KeyBinding::new("shift-left", ExtendLeft, list),
        KeyBinding::new("shift-right", ExtendRight, list),
        KeyBinding::new("ctrl-shift-s", ToggleDual, root),
        KeyBinding::new("f6", CycleRegion, root),
        KeyBinding::new("up", SideUp, Some(CONTEXT_SIDEBAR)),
        KeyBinding::new("down", SideDown, Some(CONTEXT_SIDEBAR)),
        KeyBinding::new("home", SideFirst, Some(CONTEXT_SIDEBAR)),
        KeyBinding::new("end", SideLast, Some(CONTEXT_SIDEBAR)),
        KeyBinding::new("enter", SideOpen, Some(CONTEXT_SIDEBAR)),
        KeyBinding::new("space", SideOpen, Some(CONTEXT_SIDEBAR)),
        KeyBinding::new("escape", SideLeave, Some(CONTEXT_SIDEBAR)),
        KeyBinding::new("ctrl-up", FocusUp, list),
        KeyBinding::new("ctrl-down", FocusDown, list),
        KeyBinding::new("ctrl-home", FocusFirst, list),
        KeyBinding::new("ctrl-end", FocusLast, list),
        KeyBinding::new("ctrl-,", OpenSettings, root),
        KeyBinding::new("ctrl-k", OpenPalette, root),
        KeyBinding::new("up", MenuUp, Some(CONTEXT_PALETTE)),
        KeyBinding::new("down", MenuDown, Some(CONTEXT_PALETTE)),
        KeyBinding::new("alt-p", TogglePreview, root),
        KeyBinding::new("space", QuickLook, list),
        KeyBinding::new("ctrl-shift-6", ViewList, root),
        KeyBinding::new("ctrl-shift-2", ViewGrid, root),
        KeyBinding::new("ctrl-shift-3", ViewColumns, root),
        KeyBinding::new("ctrl-shift-5", ViewCompact, root),
        KeyBinding::new("ctrl-shift-7", ViewTiles, root),
        KeyBinding::new("ctrl-shift-8", ViewContent, root),
        KeyBinding::new("up", MoveUp, list),
        KeyBinding::new("down", MoveDown, list),
        KeyBinding::new("shift-up", ExtendUp, list),
        KeyBinding::new("shift-down", ExtendDown, list),
        KeyBinding::new("pageup", PageUp, list),
        KeyBinding::new("pagedown", PageDown, list),
        KeyBinding::new("shift-pageup", ExtendPageUp, list),
        KeyBinding::new("shift-pagedown", ExtendPageDown, list),
        KeyBinding::new("home", MoveFirst, list),
        KeyBinding::new("end", MoveLast, list),
        KeyBinding::new("shift-home", ExtendFirst, list),
        KeyBinding::new("shift-end", ExtendLast, list),
        KeyBinding::new("enter", OpenSelected, list),
        KeyBinding::new("delete", Delete, list),
        KeyBinding::new("shift-delete", DeletePermanently, list),
        KeyBinding::new("f2", Rename, list),
        KeyBinding::new("ctrl-shift-n", NewFolder, list),
        KeyBinding::new("ctrl-c", Copy, list),
        KeyBinding::new("ctrl-x", Cut, list),
        KeyBinding::new("ctrl-v", Paste, list),
        KeyBinding::new("ctrl-z", Undo, list),
        KeyBinding::new("ctrl-y", Redo, list),
        KeyBinding::new("ctrl-shift-z", Redo, list),
        KeyBinding::new("ctrl-space", ToggleCursorSelection, list),
        KeyBinding::new("menu", ShowMenu, list),
        KeyBinding::new("enter", DialogConfirm, Some(CONTEXT_DIALOG)),
        KeyBinding::new("tab", DialogNext, Some(CONTEXT_DIALOG)),
        KeyBinding::new("up", MenuUp, Some(CONTEXT_MENU)),
        KeyBinding::new("down", MenuDown, Some(CONTEXT_MENU)),
        KeyBinding::new("enter", MenuConfirm, Some(CONTEXT_MENU)),
        KeyBinding::new("backspace", GoUp, list),
        KeyBinding::new("ctrl-a", SelectAll, list),
        KeyBinding::new("alt-up", GoUp, root),
        KeyBinding::new("alt-left", GoBack, root),
        KeyBinding::new("alt-right", GoForward, root),
        KeyBinding::new("f5", Refresh, root),
        KeyBinding::new("ctrl-r", Refresh, root),
        KeyBinding::new("escape", Cancel, root),
        KeyBinding::new("ctrl-t", NewTab, root),
        KeyBinding::new("ctrl-n", NewWindow, root),
        KeyBinding::new("ctrl-w", CloseTab, root),
        KeyBinding::new("ctrl-tab", NextTab, root),
        KeyBinding::new("ctrl-shift-tab", PrevTab, root),
        KeyBinding::new("ctrl-b", ToggleSidebar, root),
        KeyBinding::new("ctrl-l", EditPath, root),
        KeyBinding::new("alt-d", EditPath, root),
        KeyBinding::new("ctrl-f", FocusFilter, root),
        KeyBinding::new("ctrl-h", ToggleHidden, root),
    ]);
}

/// Selection carried across an in-place refresh, as entry indices.
pub struct Kept {
    pub selected: Vec<u32>,
    pub cursor: Option<u32>,
    pub anchor: Option<u32>,
}

/// What an in-place refresh needs from the listing it replaces.
pub struct Keep {
    old: Arc<Listing>,
    kept: Kept,
}

pub enum ListMsg {
    /// Live updates are armed for this folder.
    Watching(bolt_core::watch::Watcher),
    Rows {
        listing: Arc<Listing>,
        view: Arc<OrderView>,
        done: bool,
        /// Present for in-place refreshes: the old selection mapped to new indices.
        kept: Option<Kept>,
    },
    Progress(usize),
    Failed(ListError),
    /// The path leads into a ZIP file: the archive and the place inside it.
    InArchive(PathBuf, String),
}

pub struct Workspace {
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_tab_id: u64,
    pub list_focus: FocusHandle,
    /// Keyboard focus in the sidebar: the handle, the entry the keys act on, and (set each frame)
    /// the entry to ring while the sidebar has focus.
    pub(crate) sidebar_focus: FocusHandle,
    pub(crate) side_cursor: usize,
    pub(crate) side_ring: Option<usize>,
    pub sidebar_open: bool,
    /// Folders pinned to the sidebar, in the user's order.
    pub places: Vec<Place>,
    /// The usual Windows folders, for naming and icons.
    pub known_places: Vec<Place>,
    pub places_loaded: bool,
    pub drives: Vec<Drive>,
    pub path_input: Entity<InputState>,
    pub filter_input: Entity<InputState>,
    pub editing_path: bool,
    /// Folders offered under the path bar, the one chosen with the arrow keys, and the request they answer.
    pub(crate) path_suggestions: Vec<PathBuf>,
    pub(crate) path_suggest_active: Option<usize>,
    pub(crate) path_suggest_seq: u64,
    pub show_hidden: bool,
    /// One-line message shown in the status bar (for example a failed open).
    pub notice: Option<SharedString>,
    /// Counts messages, so each one animates in and only the newest is timed out.
    pub(crate) notice_seq: u64,
    notice_tx: async_channel::Sender<String>,
    watch_tx: async_channel::Sender<u64>,
    pub(crate) ops_tx: async_channel::Sender<OpMsg>,
    /// The native window, for the Win32 calls GPUI has no API for.
    pub(crate) hwnd: Option<isize>,
    pub dialog: Option<Dialog>,
    pub menu: Option<crate::ui::menu::MenuState>,
    pub menu_focus: FocusHandle,
    pub(crate) menu_token: u64,
    /// A press on an already-selected row: the selection collapses to it on
    /// release, unless the press turned into a drag.
    pub(crate) pending_collapse: Option<usize>,
    /// A press landed on an item, so the pane must not treat it as a press on empty space.
    pub(crate) item_pressed: bool,
    /// Folders of tabs closed in this session, newest last, for Ctrl+Shift+T.
    pub(crate) closed_tabs: Vec<PathBuf>,
    /// The view and sort chosen for particular folders, and the folders visited last (newest first).
    pub(crate) folder_views: std::collections::HashMap<PathBuf, (ViewMode, SortSpec)>,
    pub(crate) recent_folders: Vec<PathBuf>,
    /// Grid icon size in percent, and whether file names show their extension.
    pub(crate) icon_size: u32,
    pub(crate) show_extensions: bool,
    /// Widths of the Date, Type and Size columns, and the column being dragged: (which, pointer x at start, width at start).
    pub(crate) col_widths: [Pixels; theme::COLS],
    pub(crate) col_drag: Option<(usize, Pixels, Pixels)>,
    /// Stops the search inside files that is running, if any.
    pub(crate) content_cancel: Arc<std::sync::atomic::AtomicBool>,
    /// Which of the Date, Type and Size columns the user wants; a narrow pane may still drop some.
    pub(crate) cols_wanted: [bool; theme::COLS],
    /// One click opens an item.
    pub(crate) single_click: bool,
    /// Not the resident window: it closes for real, keeps no session and owns no tray icon or hotkey.
    pub(crate) secondary: bool,
    /// Shorter list rows.
    pub(crate) compact: bool,
    /// Everything in the Recycle Bin; `bin_items` is this, filtered and sorted.
    pub(crate) bin_all: Vec<bolt_core::recycle::BinItem>,
    pub(crate) bin_filter: String,
    /// Column (0 name, 1 deleted from, 2 date deleted, 3 size) and whether ascending.
    pub(crate) bin_sort: (usize, bool),
    /// The Recycle Bin page: its items, the selected ids, and whether it is being read.
    pub(crate) bin_items: Arc<Vec<bolt_core::recycle::BinItem>>,
    pub(crate) bin_selected: std::collections::HashSet<String>,
    pub(crate) bin_loading: bool,
    pub(crate) bin_error: Option<String>,
    pub(crate) bin_scroll: UniformListScrollHandle,
    pub(crate) marquee: Option<crate::ui::marquee::Marquee>,
    /// A drop was taken by a folder row, so the panel behind it must not take it too.
    pub(crate) drop_taken: bool,
    /// Side panels: a counter that restarts their slide, and whether one is still sliding shut.
    panel_seq: [u64; 2],
    panel_closing: [bool; 2],
    panel_tasks: [Option<Task<()>>; 2],
    pub(crate) restore_tabs: bool,
    pub(crate) start_home: bool,
    pub(crate) new_tab_home: bool,
    pub(crate) tray_on_close: bool,
    pub(crate) status_bar: bool,
    pub(crate) full_path_title: bool,
    pub(crate) check_boxes: bool,
    /// A row's check box took the press that is being handled.
    pub(crate) check_pressed: bool,
    /// What was searched for lately, newest first.
    pub(crate) search_history: Vec<String>,
    /// Searches the user chose to keep; the palette offers them first.
    pub(crate) saved_searches: Vec<String>,
    /// The window title last given to Windows.
    shown_title: String,
    /// Whether Windows opens folders with this app; `None` until checked.
    pub(crate) is_default_app: Option<bool>,
    /// Hover and selection highlights that glide between items.
    pub(crate) glides: crate::ui::glide::Glides,
    /// The window's entry in the system's list of folder windows, and the folder last reported to it.
    shell_window: Option<bolt_core::shell_window::ShellWindow>,
    shell_folder: Option<PathBuf>,
    pub(crate) default_view: ViewMode,
    pub(crate) settings_open: bool,
    /// False until the saved preferences have been read.
    pub(crate) settings_loaded: bool,
    /// Dual pane: the ids of the tabs shown left and right.
    pub(crate) dual: Option<[u64; 2]>,
    /// Which side the active tab is on.
    dual_side: usize,
    pub(crate) palette: Option<crate::ui::palette::PaletteState>,
    pub(crate) palette_input: Entity<InputState>,
    pub(crate) palette_scroll: UniformListScrollHandle,
    pub(crate) search: crate::search::SearchHandle,
    pub(crate) search_generation: u64,
    pub(crate) index_status: crate::search::IndexStatus,
    _search_task: Task<()>,
    pub preview_open: bool,
    pub quick_look: bool,
    /// The file playing in the preview panel.
    pub playing: Option<PathBuf>,
    /// Benchmark mode: the scrolling run has begun.
    perf_scroll_started: bool,
    /// Passwords typed for archives this session; never saved.
    pub zip_passwords: std::collections::HashMap<PathBuf, String>,
    /// Where the seek and volume bars were painted, for turning a press into a value.
    pub player_bars: [std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>; 2],
    /// Redraws the seek bar while something plays.
    pub player_tick: Option<Task<()>>,
    pub(crate) preview_text: Option<crate::ui::preview::PreviewText>,
    pub(crate) preview_rich: Option<crate::ui::preview::PreviewRich>,
    /// The page shown of a previewed document with pages, from 0.
    pub(crate) preview_page: u32,
    /// Same, for a drop taken by a sidebar entry rather than the sidebar itself.
    pub(crate) pin_drop_taken: bool,
    pub dialog_focus: FocusHandle,
    pub name_input: Entity<InputState>,
    /// What each undoable operation did, oldest first.
    pub(crate) undo_stack: Vec<Vec<bolt_core::ops::Change>>,
    /// Undone moves and renames as `(from, to)`, and whether the running operation is a redo.
    pub(crate) redo_stack: Vec<crate::file_ops::Redo>,
    /// Saved back/forward entries waiting for the session's tabs: tab, forward?, folder.
    pub(crate) pending_history: Vec<(usize, bool, PathBuf)>,
    pub(crate) redoing: bool,
    type_ahead: String,
    type_ahead_at: Option<Instant>,
    first_frame_done: bool,
    /// Set while a Ctrl+arrow move runs: the cursor moves and the selection is left alone.
    focus_only: bool,
    /// A folder was opened and the session and recent folders are not saved yet.
    unsettled: bool,
    _subscriptions: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

/// State one window has just changed and saved, for the other windows to take up.
/// `from` is the window that changed it, which ignores its own announcement.
pub(crate) struct Shared<T> {
    pub from: EntityId,
    pub value: T,
}

impl<T: 'static> Global for Shared<T> {}

/// Per-folder views and the recent-folder list, shared between windows.
pub(crate) type Memory = (std::collections::HashMap<PathBuf, (ViewMode, SortSpec)>, Vec<PathBuf>);

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\"))
}

/// Maps selected entries of `old` to the entries with the same names in `new`.
fn remap(keep: Keep, new: &Listing) -> Kept {
    use std::collections::HashMap;
    let Keep { old, kept } = keep;
    if kept.selected.is_empty() && kept.cursor.is_none() && kept.anchor.is_none() {
        return kept;
    }
    let by_name: HashMap<&[u16], u32> = (0..new.len()).map(|i| (new.name(i), i as u32)).collect();
    let find = |e: u32| {
        ((e as usize) < old.len())
            .then(|| by_name.get(old.name(e as usize)).copied())
            .flatten()
    };
    Kept {
        selected: kept.selected.iter().filter_map(|&e| find(e)).collect(),
        cursor: kept.cursor.and_then(find),
        anchor: kept.anchor.and_then(find),
    }
}

/// Runs on a background thread: arms the watcher, reads the folder and sends snapshots.
///
/// With `keep` set this is an in-place refresh: no partial rows are sent, and
/// the final rows carry the old selection mapped onto the new listing.
#[allow(clippy::too_many_arguments)]
fn load_dir(
    path: PathBuf,
    options: ListOptions,
    sort: SortSpec,
    filter: Vec<u16>,
    cancel: CancelToken,
    tx: async_channel::Sender<ListMsg>,
    on_change: Option<Box<dyn Fn() + Send>>,
    keep: Option<Keep>,
    deep: bool,
) {
    if deep {
        // Pictures from every subfolder: one walk, no watcher, shown when complete.
        let (listing, _) =
            bolt_core::deep::collect(&path, &theme::DEEP_TYPES, theme::DEEP_MAX, &|| cancel.is_cancelled());
        if !cancel.is_cancelled() {
            let listing = Arc::new(listing);
            let view = Arc::new(OrderView::build(&listing, sort, &filter));
            let _ = tx.send_blocking(ListMsg::Rows {
                listing,
                view,
                done: true,
                kept: None,
            });
        }
        return;
    }
    // Inside a ZIP file: its table of contents stands in for the folder. Nothing to watch.
    if let Some((archive, inner)) = bolt_core::zip::split(&path) {
        let mut listing = Listing::new();
        let listed = bolt_core::zip::list(&archive, &inner, &mut listing);
        let _ = tx.send_blocking(ListMsg::InArchive(archive, inner));
        match listed {
            Ok(()) if !cancel.is_cancelled() => {
                let listing = Arc::new(listing);
                let view = Arc::new(OrderView::build(&listing, sort, &filter));
                let _ = tx.send_blocking(ListMsg::Rows {
                    listing,
                    view,
                    done: true,
                    kept: None,
                });
            }
            Ok(()) => {}
            Err(message) => {
                let _ = tx.send_blocking(ListMsg::Failed(ListError::Other { code: 0, message }));
            }
        }
        return;
    }
    // Arm the watcher before reading, so no change can fall between the two.
    if let Some(on_change) = on_change
        && let Ok(watcher) = bolt_core::watch::Watcher::new(&path, on_change)
    {
        let _ = tx.send_blocking(ListMsg::Watching(watcher));
    }
    let in_place = keep.is_some();
    let mut listing = Listing::new();
    let mut sent_first = in_place;
    let mut last = Instant::now();
    let began = Instant::now();
    let result = list_dir(&path, options, &cancel, &mut listing, |l| {
        if !sent_first {
            // Show the first rows straight away, sorted among themselves.
            sent_first = true;
            let snapshot = Arc::new(l.clone());
            let view = Arc::new(OrderView::build(&snapshot, sort, &filter));
            let _ = tx.send_blocking(ListMsg::Rows {
                listing: snapshot,
                view,
                done: false,
                kept: None,
            });
            last = Instant::now();
        } else if !in_place && last.elapsed() >= theme::PROGRESS_INTERVAL {
            let _ = tx.send_blocking(ListMsg::Progress(l.len()));
            last = Instant::now();
        }
    });
    match result {
        Ok(()) if !cancel.is_cancelled() => {
            let read = began.elapsed();
            let kept = keep.map(|k| remap(k, &listing));
            let listing = Arc::new(listing);
            let view = Arc::new(OrderView::build(&listing, sort, &filter));
            if perf::enabled() {
                let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
                perf::record(&format!(
                    "stage_read_ms={:.2} stage_order_ms={:.2} rows={}",
                    ms(read),
                    ms(began.elapsed() - read),
                    listing.len()
                ));
            }
            let _ = tx.send_blocking(ListMsg::Rows {
                listing,
                view,
                done: true,
                kept,
            });
        }
        Ok(()) | Err(ListError::Cancelled) => {}
        Err(e) => {
            let _ = tx.send_blocking(ListMsg::Failed(e));
        }
    }
}

impl Workspace {
    pub fn new(start: Option<PathBuf>, secondary: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme::sync(window.appearance(), cx);
        perf::mark("theme_synced");

        let path_input = cx.new(|cx| InputState::new(window, cx));
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter this folder"));
        let (notice_tx, notice_rx) = async_channel::unbounded::<String>();
        let name_input = cx.new(|cx| InputState::new(window, cx));
        let palette_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search files, folders and commands"));
        let (search_tx, search_rx) = async_channel::unbounded::<crate::search::SearchMsg>();
        let search_task = cx.spawn(async move |this, cx| {
            use crate::search::SearchMsg;
            while let Ok(msg) = search_rx.recv().await {
                let updated = this.update(cx, |this, cx| match msg {
                    SearchMsg::Status(status) => {
                        this.index_status = status;
                        cx.notify();
                    }
                    SearchMsg::Results {
                        generation,
                        hits,
                        total,
                        took,
                    } => this.on_search_results(generation, hits, total, took, cx),
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        let (ops_tx, ops_rx) = async_channel::unbounded::<OpMsg>();
        let ops_task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(msg) = ops_rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_op_msg(msg, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        let me = cx.entity_id();
        let subscriptions = vec![
            // What another window changed reaches this one at once.
            cx.observe_global_in::<Shared<bolt_core::settings::Settings>>(window, move |this, window, cx| {
                let shared = cx.global::<Shared<bolt_core::settings::Settings>>();
                if shared.from != me {
                    let settings = shared.value.clone();
                    this.apply_shared_settings(settings, window, cx);
                }
            }),
            cx.observe_global::<Shared<Vec<Place>>>(move |this, cx| {
                let shared = cx.global::<Shared<Vec<Place>>>();
                if shared.from != me && this.places_loaded {
                    this.places = shared.value.clone();
                    cx.notify();
                }
            }),
            cx.observe_global::<Shared<Memory>>(move |this, cx| {
                let shared = cx.global::<Shared<Memory>>();
                if shared.from != me {
                    (this.folder_views, this.recent_folders) = shared.value.clone();
                    cx.notify();
                }
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::sync(window.appearance(), cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &path_input,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        let text = input.read(cx).value().to_string();
                        this.commit_path(&text, window, cx);
                    }
                    InputEvent::Change if this.editing_path => {
                        let text = input.read(cx).value().to_string();
                        this.suggest_paths(&text, cx);
                    }
                    InputEvent::Blur if this.editing_path => {
                        this.editing_path = false;
                        this.clear_path_suggestions();
                        cx.notify();
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &palette_input,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change if this.palette.is_some() => {
                        let text = input.read(cx).value().to_string();
                        this.palette_query(text, cx);
                    }
                    InputEvent::PressEnter { .. } => {
                        let reveal = window.modifiers().control;
                        this.run_palette(None, reveal, window, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&name_input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && this.dialog.is_some() {
                    this.confirm_dialog(window, cx);
                }
            }),
            cx.subscribe_in(
                &filter_input,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let text = input.read(cx).value().to_string();
                        this.set_filter(text, cx);
                    }
                    InputEvent::PressEnter { .. } => this.focus_list(window, cx),
                    _ => {}
                },
            ),
        ];

        // Known folders and drives come from the shell: fetch off-thread.
        let explicit_start = start.is_some();
        let places_task = cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async {
                    let known = bolt_core::places::known_folders();
                    let pins = match bolt_core::pins::pins_file() {
                        Some(file) => bolt_core::pins::load(&file, &known),
                        None => known.clone(),
                    };
                    let saved = bolt_core::settings::settings_file()
                        .map(|f| bolt_core::settings::load(&f))
                        .unwrap_or_default();
                    let session = bolt_core::settings::session_file()
                        .map(|f| bolt_core::settings::load_session(&f))
                        .unwrap_or_default();
                    let is_default = bolt_core::default_app::is_default(&bolt_core::default_app::REAL);
                    let remembered = crate::memory::read();
                    (
                        (pins, known, bolt_core::places::drives()),
                        saved,
                        session,
                        is_default,
                        remembered,
                    )
                })
                .await;
            let (found, saved, session, is_default, remembered) = found;
            let _ = this.update_in(cx, |this, window, cx| {
                (this.places, this.known_places, this.drives) = found;
                this.places_loaded = true;
                this.is_default_app = Some(is_default);
                if !this.secondary {
                    resident::claim_win_e(is_default);
                }
                this.restore_memory(remembered);
                this.apply_saved(saved, session, explicit_start, window, cx);
            });
        });
        let notice_task = cx.spawn(async move |this, cx| {
            while let Ok(text) = notice_rx.recv().await {
                if this.update(cx, |this, cx| this.set_notice(text, cx)).is_err() {
                    break;
                }
            }
        });

        let (watch_tx, watch_rx) = async_channel::unbounded::<u64>();
        let watch_task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(tab_id) = watch_rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_folder_changed(tab_id, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        // Stay resident: closing hides to the tray, the hotkey brings the window back.
        let (resident_tx, resident_rx) = async_channel::unbounded::<resident::Event>();
        let hwnd = crate::platform::hwnd_of(window);
        if let Some(hwnd) = hwnd.filter(|_| !secondary) {
            resident::start(hwnd, resident_tx.clone());
            let scale = window.scale_factor();
            resident::place_hidden(
                hwnd,
                (f32::from(theme::WINDOW_WIDTH) * scale).round() as i32,
                (f32::from(theme::WINDOW_HEIGHT) * scale).round() as i32,
            );
            window.on_window_should_close(cx, |_, cx| {
                if resident::hides_on_close() {
                    resident::hide_main();
                    false
                } else {
                    resident::shutdown();
                    cx.quit();
                    true
                }
            });
        }
        // "Show in folder" from browsers and other apps arrives through the shell's window list.
        let shell_window = hwnd.and_then(|hwnd| {
            bolt_core::shell_window::ShellWindow::start(hwnd, move |path| {
                let _ = resident_tx.send_blocking(resident::Event::Reveal(path));
            })
        });
        let resident_task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = resident_rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_resident_event(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 1,
            list_focus: cx.focus_handle(),
            sidebar_focus: cx.focus_handle(),
            side_cursor: 0,
            side_ring: None,
            sidebar_open: true,
            places: Vec::new(),
            known_places: Vec::new(),
            places_loaded: false,
            drives: Vec::new(),
            path_input,
            filter_input,
            editing_path: false,
            path_suggestions: Vec::new(),
            path_suggest_active: None,
            path_suggest_seq: 0,
            show_hidden: false,
            notice: None,
            notice_seq: 0,
            notice_tx,
            watch_tx,
            ops_tx,
            hwnd,
            dialog: None,
            menu: None,
            menu_focus: cx.focus_handle(),
            menu_token: 0,
            pending_collapse: None,
            item_pressed: false,
            closed_tabs: Vec::new(),
            folder_views: Default::default(),
            recent_folders: Vec::new(),
            icon_size: 100,
            show_extensions: true,
            col_widths: theme::COL_DEFAULTS,
            col_drag: None,
            content_cancel: Arc::default(),
            cols_wanted: theme::COL_WANTED,
            single_click: false,
            secondary,
            compact: false,
            bin_all: Vec::new(),
            bin_filter: String::new(),
            bin_sort: (2, false),
            bin_items: Arc::new(Vec::new()),
            bin_selected: std::collections::HashSet::new(),
            bin_loading: false,
            bin_error: None,
            bin_scroll: UniformListScrollHandle::new(),
            marquee: None,
            drop_taken: false,
            panel_seq: [0; 2],
            panel_closing: [false; 2],
            panel_tasks: [None, None],
            restore_tabs: true,
            start_home: true,
            new_tab_home: true,
            tray_on_close: true,
            status_bar: true,
            full_path_title: false,
            check_boxes: false,
            check_pressed: false,
            search_history: Vec::new(),
            saved_searches: Vec::new(),
            shown_title: String::new(),
            is_default_app: None,
            glides: Default::default(),
            shell_window,
            shell_folder: None,
            default_view: ViewMode::List,
            settings_open: false,
            settings_loaded: false,
            dual: None,
            dual_side: 0,
            palette: None,
            palette_input,
            palette_scroll: UniformListScrollHandle::new(),
            search: crate::search::SearchHandle::new(search_tx),
            search_generation: 0,
            index_status: crate::search::IndexStatus::Idle,
            _search_task: search_task,
            preview_open: false,
            quick_look: false,
            playing: None,
            perf_scroll_started: false,
            zip_passwords: Default::default(),
            player_bars: Default::default(),
            player_tick: None,
            preview_text: None,
            preview_rich: None,
            preview_page: 0,
            pin_drop_taken: false,
            dialog_focus: cx.focus_handle(),
            name_input,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_history: Vec::new(),
            redoing: false,
            type_ahead: String::new(),
            type_ahead_at: None,
            first_frame_done: false,
            focus_only: false,
            unsettled: false,
            _subscriptions: subscriptions,
            _tasks: vec![places_task, notice_task, watch_task, resident_task, ops_task],
        };
        perf::mark("workspace_built");
        this.open_tab(start.unwrap_or_else(home_dir), window, cx);
        this.list_focus.focus(window, cx);
        if let Some(target) = perf::warm_navigation_target() {
            // Benchmark mode: navigate once startup work has settled.
            this._tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(theme::PERF_WARM_DELAY).await;
                let _ = this.update_in(cx, |this, window, cx| this.navigate(target, window, cx));
            }));
        }
        this
    }

    fn on_resident_event(&mut self, event: resident::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            resident::Event::Shown { requested, shown } => {
                self.focus_list(window, cx);
                if perf::enabled() {
                    window.refresh();
                    window.on_next_frame(move |_, _| {
                        perf::record(&format!(
                            "reopen_show_call_ms={:.2} reopen_next_frame_ms={:.2}",
                            shown.duration_since(requested).as_secs_f64() * 1000.0,
                            requested.elapsed().as_secs_f64() * 1000.0
                        ));
                    });
                }
            }
            resident::Event::OpenPath(path) => {
                // A folder that already has a tab is shown there instead of opening it again.
                let open = self
                    .tabs
                    .iter()
                    .position(|tab| tab.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()));
                match open {
                    Some(ix) => self.activate_tab(ix, window, cx),
                    None => self.open_tab(path, window, cx),
                }
                // Whoever asked may be waiting to select a file in it: announce the folder afresh.
                self.shell_folder = None;
                cx.notify();
            }
            resident::Event::Reveal(path) => {
                if self.secondary {
                    window.activate_window();
                } else {
                    resident::show();
                }
                self.reveal_path(path, window, cx);
            }
            resident::Event::HotkeyUnavailable => self.set_notice(
                format!(
                    "{} is used by another app, so the global hotkey is off",
                    resident::HOTKEY_LABEL
                ),
                cx,
            ),
            resident::Event::Quit => {
                resident::shutdown();
                cx.quit();
            }
        }
    }

    // ---- Tabs ------------------------------------------------------------

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn open_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        let mut tab = Tab::new(id, path);
        tab.view_mode = self.default_view;
        self.tabs.insert(at, tab);
        self.active = at;
        self.after_tab_switch(window, cx);
        self.load(at, window, cx);
    }

    /// Follows the pointer from row to row for the gliding highlight.
    pub(crate) fn hover_row(&mut self, tab_ix: usize, row: usize, hovered: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(tab_ix) else { return };
        let glide = &mut tab.hover;
        if hovered {
            if glide.row == Some(row) {
                return;
            }
            // Leaving one row and entering the next arrive together; anything later is a fresh arrival.
            let just_left = glide.left_at.is_some_and(|at| at.elapsed() < theme::HOVER_HANDOVER);
            if glide.row.is_some() {
                glide.from = glide.row;
            } else if !just_left {
                glide.from = None;
            }
            glide.row = Some(row);
        } else if glide.row == Some(row) {
            glide.from = glide.row;
            glide.row = None;
            glide.left_at = Some(std::time::Instant::now());
        } else {
            return;
        }
        glide.seq += 1;
        cx.notify();
    }

    /// Closes this window; the resident window hides to the tray instead.
    pub(crate) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.secondary {
            window.remove_window();
        } else if self.tray_on_close {
            resident::hide_main();
        } else {
            resident::shutdown();
            cx.quit();
        }
    }

    /// Ctrl+T and the + button: a tab on the Home page, or on the current folder if the setting says so.
    /// The new tab is the active one and has the keyboard.
    pub(crate) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_tab_home {
            self.open_tab(home_dir(), window, cx);
            self.show_home(cx);
        } else {
            let path = self.tab().path.clone();
            self.open_tab(path, window, cx);
        }
        self.glide_hover(crate::ui::glide::TABS, self.active, false, cx);
        self.focus_list(window, cx);
    }

    /// Opens another window showing `path`.
    pub(crate) fn new_window(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // On the screen this window is on; with no screen to name, the middle of the main one.
        let beside = window.display(cx).map(|display| (display.id(), window.bounds()));
        match beside {
            Some(beside) => crate::open_app_window(Some(path), Some(beside), true, cx),
            None => {
                let fallback = Bounds::centered(None, size(theme::WINDOW_WIDTH, theme::WINDOW_HEIGHT), cx);
                if let Some(display) = cx.primary_display() {
                    crate::open_app_window(Some(path), Some((display.id(), fallback)), true, cx);
                }
            }
        }
    }

    /// Drag-reorder: moves the tab with this id to sit where tab `to` is. The active tab stays active.
    pub(crate) fn move_tab(&mut self, id: u64, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if from == to || to >= self.tabs.len() {
            return;
        }
        let active = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.tabs.iter().position(|tab| tab.id == active).unwrap_or(0);
        self.save_session(cx);
        cx.notify();
    }

    /// Takes a tab out of this window and gives it a window of its own.
    pub(crate) fn move_tab_to_window(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .tabs
            .get(ix)
            .filter(|tab| !tab.is_page())
            .map(|tab| tab.path.clone())
        else {
            return;
        };
        if self.tabs.len() > 1 {
            self.close_tab(ix, window, cx);
            // It moved; it was not closed, so "reopen closed tab" should not bring it back here.
            self.closed_tabs.pop();
        }
        self.new_window(path, window, cx);
    }

    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            // The last tab cannot be closed; closing it closes the window (the resident one hides to the tray).
            self.close_window(window, cx);
            return;
        }
        let tab = self.tabs.remove(ix);
        tab.cancel.cancel();
        self.closed_tabs.push(tab.path.clone());
        self.save_session(cx);
        if self.active > ix || self.active >= self.tabs.len() {
            self.active -= 1;
        }
        self.after_tab_switch(window, cx);
    }

    pub fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.tabs.len() && ix != self.active {
            self.active = ix;
            self.after_tab_switch(window, cx);
        }
    }

    /// The tabs on screen, left to right: one, or two in dual pane.
    pub(crate) fn pane_tabs(&self) -> Vec<usize> {
        let find = |id: u64| self.tabs.iter().position(|t| t.id == id);
        match self.dual.and_then(|[a, b]| Some([find(a)?, find(b)?])) {
            Some(both) => both.to_vec(),
            None => vec![self.active],
        }
    }

    /// Splits the window into two panes, or back into one.
    pub(crate) fn toggle_dual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dual.take().is_none() {
            let (left, path) = (self.tab().id, self.tab().path.clone());
            self.open_tab(path, window, cx);
            self.dual = Some([left, self.tab().id]);
            self.dual_side = 1;
        }
        cx.notify();
    }

    /// Runs a cursor move that leaves the selection alone.
    fn focus_move(&mut self, cx: &mut Context<Self>, go: impl FnOnce(&mut Self, &mut Context<Self>)) {
        self.focus_only = true;
        go(self, cx);
        self.focus_only = false;
    }

    /// F6: the file list, the other pane (in dual pane), the path bar, the filter box, the sidebar, and round again.
    fn cycle_region(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_path = self.editing_path;
        let in_filter = self.filter_input.read(cx).focus_handle(cx).is_focused(window);
        let panes = self.pane_tabs();
        if in_path {
            self.filter_input.update(cx, |input, cx| input.focus(window, cx));
        } else if in_filter && self.sidebar_open {
            self.focus_sidebar(window, cx);
        } else if in_filter || self.sidebar_focus.is_focused(window) {
            // Back to the first pane's list.
            match panes.first() {
                Some(&first) if first != self.active => self.activate_tab(first, window, cx),
                _ => self.focus_list(window, cx),
            }
        } else if panes.len() > 1 && panes.first() == Some(&self.active) {
            self.switch_pane(window, cx);
        } else {
            self.start_editing_path(window, cx);
        }
    }

    fn switch_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes = self.pane_tabs();
        if let Some(&other) = panes.iter().find(|&&ix| ix != self.active) {
            self.activate_tab(other, window, cx);
        }
    }

    fn after_tab_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // In dual pane, a tab picked from the title bar takes the place of the pane last used.
        let id = self.tab().id;
        if let Some(panes) = self.dual.as_mut() {
            match panes.iter().position(|&p| p == id) {
                Some(side) => self.dual_side = side,
                None => panes[self.dual_side] = id,
            }
        }
        if self.dual.is_some() && self.pane_tabs().len() < 2 {
            self.dual = None; // One of the two was closed.
        }
        self.editing_path = false;
        let filter = self.tab().filter.clone();
        self.filter_input
            .update(cx, |input, cx| input.set_value(filter, window, cx));
        self.focus_list(window, cx);
        cx.notify();
    }

    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_focus.focus(window, cx);
    }

    // ---- Navigation ------------------------------------------------------

    pub fn navigate(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // A computer on the network has no files of its own: show its shared folders to pick from.
        if let Some(server) = bolt_core::network::server_only(&path) {
            return self.browse_network(Some(server), cx);
        }
        let tab = self.tab_mut();
        if tab.path == path {
            // Leaving the Home page for the folder underneath it.
            let folder = tab.path.clone();
            tab.set_path(&folder);
            return self.refresh(window, cx);
        }
        let previous = std::mem::replace(&mut tab.path, path.clone());
        tab.back.push(previous);
        tab.forward.clear();
        tab.set_path(&path);
        self.reset_filter(window, cx);
        self.load(self.active, window, cx);
    }

    /// Shows the Home page in the active tab.
    pub(crate) fn show_home(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.home = true;
        tab.bin = false;
        tab.title = "Home".into();
        tab.selection.clear();
        cx.notify();
    }

    pub fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.tab().path.clone();
        if let Some(parent) = current.parent().map(Path::to_path_buf) {
            // Land with the folder we came from selected.
            let name: Option<Vec<u16>> = current.file_name().map(|n| {
                use std::os::windows::ffi::OsStrExt;
                n.encode_wide().collect()
            });
            self.navigate(parent, window, cx);
            self.tab_mut().reveal = name;
        }
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if let Some(path) = tab.back.pop() {
            let current = tab.path.clone();
            tab.forward.push(current);
            tab.set_path(&path);
            self.reset_filter(window, cx);
            self.load(self.active, window, cx);
        }
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if let Some(path) = tab.forward.pop() {
            let current = tab.path.clone();
            tab.back.push(current);
            tab.set_path(&path);
            self.reset_filter(window, cx);
            self.load(self.active, window, cx);
        }
    }

    /// Switches between the folder itself and all the pictures in it and its subfolders, newest first.
    pub(crate) fn toggle_deep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().is_page() || self.tab().zip.is_some() {
            return;
        }
        let tab = self.tab_mut();
        tab.deep = !tab.deep;
        if tab.deep {
            tab.view_mode = ViewMode::Gallery;
            tab.sort = SortSpec {
                key: SortKey::Modified,
                descending: true,
                group: None,
                ..tab.sort
            };
        }
        let text = if tab.deep {
            "Pictures from this folder and its subfolders, newest first"
        } else {
            "Back to the folder itself"
        };
        self.set_notice(text.into(), cx);
        // Not `refresh`: that would put the folder's remembered view back.
        self.start_load(self.active, false, window, cx);
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load(self.active, window, cx);
    }

    fn reset_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tab().filter.is_empty() {
            self.tab_mut().filter.clear();
            self.filter_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn commit_path(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_path = false;
        self.clear_path_suggestions();
        let typed = text.trim().trim_matches('"');
        if let Some(server) = bolt_core::network::server_only(std::path::Path::new(typed)) {
            self.focus_list(window, cx);
            return self.browse_network(Some(server), cx);
        }
        if typed.get(..6).is_some_and(|start| start.eq_ignore_ascii_case("shell:")) {
            // A shell name ("shell:Downloads"): the shell is asked on a background thread.
            let (tx, name) = (self.ops_tx.clone(), typed.to_string());
            cx.background_executor()
                .spawn(async move {
                    let msg = match bolt_core::places::shell_folder(&name) {
                        Some(path) => OpMsg::Go(path),
                        None => OpMsg::Notice(format!("\u{201C}{name}\u{201D} is not a folder Windows knows")),
                    };
                    let _ = tx.send(msg).await;
                })
                .detach();
            self.focus_list(window, cx);
            return cx.notify();
        }
        match bolt_core::path::parse_user_path(text) {
            Some(path) => self.navigate(path, window, cx),
            None => self.set_notice(format!("\u{201C}{}\u{201D} is not a full path", text.trim()), cx),
        }
        self.focus_list(window, cx);
        cx.notify();
    }

    pub fn start_editing_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_path = true;
        self.clear_path_suggestions();
        let text = self.tab().path.to_string_lossy().into_owned();
        self.path_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    /// Starts reading the tab's folder. Any earlier read for this tab is
    /// cancelled, and its late results are ignored by generation number.
    pub(crate) fn load(&mut self, tab_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_opened(tab_ix);
        self.start_load(tab_ix, false, window, cx);
        // The session and the recent-folder list are written once the folder has arrived
        // (`settle`): written now, they cost the read several milliseconds on a big folder.
        self.unsettled = true;
    }

    /// Re-reads the folder after a change on disk, keeping scroll position
    /// and selection.
    fn reload_in_place(&mut self, tab_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.start_load(tab_ix, true, window, cx);
    }

    fn start_load(&mut self, tab_ix: usize, in_place: bool, window: &mut Window, cx: &mut Context<Self>) {
        let options = ListOptions {
            show_hidden: self.show_hidden,
            show_system: false,
        };
        let watch_tx = self.watch_tx.clone();
        let tab = &mut self.tabs[tab_ix];
        let in_place = in_place && tab.listing_path == tab.path && tab.state == LoadState::Ready;
        tab.cancel.cancel();
        tab.cancel = CancelToken::new();
        tab.generation += 1;
        tab.sort_task = None;

        let keep = if in_place {
            // Rows stay on screen and are swapped when the new listing is complete.
            tab.listing_generation = tab.generation;
            Some(Keep {
                old: tab.listing.clone(),
                kept: Kept {
                    selected: tab.selection.iter().collect(),
                    cursor: tab.cursor,
                    anchor: tab.anchor,
                },
            })
        } else {
            tab.state = LoadState::Loading { seen: 0 };
            tab.size_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            tab.folder_sizes.clear();
            tab.props_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            tab.props.clear();
            tab.sizing = false;
            tab.watcher = None;
            tab.changed.store(false, std::sync::atomic::Ordering::Relaxed);
            None
        };
        // A fresh load starts watching; an in-place refresh keeps the existing watcher.
        let on_change: Option<Box<dyn Fn() + Send>> = (!in_place).then(|| {
            let (flag, tab_id) = (tab.changed.clone(), tab.id);
            Box::new(move || {
                // One message per burst: the flag is cleared when the UI reacts.
                if !flag.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let _ = watch_tx.send_blocking(tab_id);
                }
            }) as Box<dyn Fn() + Send>
        });

        let (tab_id, generation, deep) = (tab.id, tab.generation, tab.deep);
        let (path, sort, filter, cancel) = (
            tab.path.clone(),
            tab.sort_spec(),
            fold_str(&tab.filter),
            tab.cancel.clone(),
        );
        let (tx, rx) = async_channel::unbounded::<ListMsg>();
        let started = Instant::now();
        cx.background_executor()
            .spawn(async move { load_dir(path, options, sort, filter, cancel, tx, on_change, keep, deep) })
            .detach();

        tab.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let ok = this.update_in(cx, |this, window, cx| {
                    this.on_list_msg(tab_id, generation, msg, started, window, cx);
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// A watched folder changed. Bursts of changes are coalesced: wait a
    /// moment, then refresh once.
    fn on_folder_changed(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        tab.refresh_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(theme::LIVE_UPDATE_DELAY).await;
                let again = this.update_in(cx, |this, window, cx| {
                    let Some(ix) = this.tabs.iter().position(|t| t.id == tab_id) else {
                        return false;
                    };
                    if this.tabs[ix].state != LoadState::Ready {
                        return true; // Still loading: try again shortly.
                    }
                    this.tabs[ix].changed.store(false, std::sync::atomic::Ordering::Relaxed);
                    this.reload_in_place(ix, window, cx);
                    false
                });
                if !matches!(again, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Saves what opening a folder changed, once its rows are in (or it failed).
    fn settle(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.unsettled) {
            self.save_session(cx);
            self.save_memory(cx);
        }
    }

    fn on_list_msg(
        &mut self,
        tab_id: u64,
        generation: u64,
        msg: ListMsg,
        started: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.generation != generation {
            return;
        }
        match msg {
            ListMsg::Watching(watcher) => {
                tab.watcher = Some(watcher);
                return;
            }
            ListMsg::InArchive(archive, inner) => {
                tab.zip = Some((archive, inner));
                return;
            }
            ListMsg::Rows {
                listing,
                view,
                done,
                kept,
            } => {
                let first = tab.listing_generation != generation;
                if first {
                    // Rows from the previous folder stay visible until now,
                    // so there is no blank frame between folders.
                    tab.selection.clear();
                    tab.cursor = None;
                    tab.anchor = None;
                    tab.scroll = UniformListScrollHandle::new();
                    tab.listing_generation = generation;
                    tab.nav_seq = generation;
                    tab.arrived = std::time::Instant::now();
                    tab.listing_path = tab.path.clone();
                }
                let seen = listing.len();
                tab.listing = listing;
                tab.view = view;
                if let Some(kept) = kept {
                    tab.selection.clear();
                    kept.selected.iter().for_each(|&e| tab.selection.insert(e));
                    tab.cursor = kept.cursor;
                    tab.anchor = kept.anchor;
                }
                tab.state = if done {
                    LoadState::Ready
                } else {
                    LoadState::Streaming { seen }
                };
                if done && let Some(name) = tab.reveal.take() {
                    tab.show_entry(&name);
                }
                if perf::enabled() && (first || done) {
                    // Timed at the start of the frame after the one that drew the
                    // rows, so the figure includes drawing and presenting them.
                    let target = perf::warm_navigation_target();
                    let warm = target.as_ref().is_some_and(|t| *t == tab.path);
                    let label = match (warm, first, done) {
                        (true, true, _) => "warm_first_rows_ms",
                        (true, false, _) => "warm_all_rows_ms",
                        (false, true, _) => "first_rows_ms",
                        (false, false, _) => "all_rows_ms",
                    };
                    let (rows, both) = (seen, first && done);
                    if done {
                        let ms = started.elapsed().as_secs_f64() * 1000.0;
                        perf::record(&format!("stage_arrived_ms={ms:.2}"));
                    }
                    let exit = done && perf::exit_after_measure() && (target.is_none() || warm);
                    window.on_next_frame(move |_, cx| {
                        let ms = started.elapsed().as_secs_f64() * 1000.0;
                        perf::record(&format!("{label}={ms:.2} rows={rows}"));
                        if both {
                            perf::record(&format!("{}={ms:.2} rows={rows}", label.replace("first", "all")));
                        }
                        if exit {
                            perf::flush_and_exit(cx);
                        }
                    });
                }
            }
            ListMsg::Progress(seen) => {
                tab.state = match tab.state {
                    LoadState::Loading { .. } => LoadState::Loading { seen },
                    _ => LoadState::Streaming { seen },
                };
            }
            ListMsg::Failed(error) => {
                tab.clear_listing();
                tab.listing_generation = generation;
                tab.listing_path = tab.path.clone();
                tab.state = LoadState::Failed(error);
            }
        }
        let loading = matches!(tab.state, LoadState::Loading { .. } | LoadState::Streaming { .. });
        if !loading {
            self.settle(cx);
            self.load_props(tab_id, cx);
        }
        cx.notify();
    }

    // ---- Sorting and filtering ------------------------------------------

    pub fn sort_by(&mut self, key: SortKey, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.sort = if tab.sort.key == key {
            SortSpec {
                descending: !tab.sort.descending,
                ..tab.sort
            }
        } else {
            // Size and date are most useful largest/newest first.
            SortSpec {
                key,
                descending: matches!(key, SortKey::Size | SortKey::Modified | SortKey::Created),
                group: tab.sort.group.filter(|_| !matches!(key, SortKey::Extra(_))),
                ..tab.sort
            }
        };
        self.remember_view(cx);
        self.rebuild_view(cx);
    }

    /// Groups the details list by a property, or not at all.
    pub(crate) fn group_by(&mut self, key: Option<SortKey>, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if tab.sort.group != key {
            tab.sort.group = key;
            self.remember_view(cx);
            self.rebuild_view(cx);
        }
    }

    /// Height of a row in the file list.
    pub(crate) fn row_height(&self) -> Pixels {
        if self.compact {
            theme::ROW_HEIGHT_COMPACT
        } else {
            theme::ROW_HEIGHT
        }
    }

    fn set_filter(&mut self, text: String, cx: &mut Context<Self>) {
        if self.tab().bin {
            // On the Recycle Bin page the box filters the bin, not the folder under it.
            if self.bin_filter != text {
                self.bin_filter = text;
                self.bin_apply(cx);
            }
            return;
        }
        if self.tab().filter != text {
            self.tab_mut().filter = text;
            self.rebuild_view(cx);
        }
    }

    /// Re-sorts and re-filters the current listing on a background thread.
    pub(crate) fn rebuild_view(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        let (tab_id, generation, sort) = (tab.id, tab.listing_generation, tab.sort_spec());
        let (listing, filter_text) = (tab.listing.clone(), tab.filter.clone());
        let values = tab.sort_values();
        tab.sort_task = Some(cx.spawn(async move |this, cx| {
            let filter = fold_str(&filter_text);
            let view = cx
                .background_executor()
                .spawn(async move { Arc::new(OrderView::build_with(&listing, sort, &filter, values.as_deref())) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                if tab.listing_generation == generation && tab.sort_spec() == sort && tab.filter == filter_text {
                    tab.view = view;
                    if let Some(row) = tab.cursor_row() {
                        tab.scroll.scroll_to_item(row / tab.cols(), ScrollStrategy::Center);
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    // ---- Selection -------------------------------------------------------

    pub fn row_pressed(&mut self, row: usize, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_list(window, cx);
        let tab = self.tab_mut();
        let Some(entry) = tab.entry_at(row) else {
            return;
        };
        if modifiers.shift {
            tab.select_range_to(entry);
        } else if modifiers.control {
            tab.selection.toggle(entry);
            tab.cursor = Some(entry);
            tab.anchor = Some(entry);
        } else {
            tab.select_only(entry);
        }
        cx.notify();
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.selection.clear();
        tab.anchor = None;
        cx.notify();
    }

    pub(crate) fn move_cursor_to(&mut self, row: usize, extend: bool, cx: &mut Context<Self>) {
        let focus_only = self.focus_only;
        let tab = self.tab_mut();
        if tab.is_page() {
            return;
        }
        // Home lands on the first heading: take the item under it.
        let row = if tab.view.group_at(row).is_some() { row + 1 } else { row };
        let Some(entry) = tab.entry_at(row) else {
            return;
        };
        if focus_only {
            // Ctrl+arrows: the focus ring moves, the selection stays; Ctrl+Space then toggles the item.
            tab.cursor = Some(entry);
        } else if extend {
            tab.select_range_to(entry);
        } else {
            tab.select_only(entry);
        }
        tab.scroll.scroll_to_item(row / tab.cols(), ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Items per visual line: 1 in the list, the column count in the grid.
    pub(crate) fn line_step(&self) -> isize {
        self.tab().cols() as isize
    }

    /// Left and right move between tiles in the grid; the list has no sideways step.
    fn move_sideways(&mut self, delta: isize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab().view_mode {
            mode if mode.is_cells() => self.move_cursor_by(delta, extend, cx),
            // Column view: Left steps out to the column before, Right opens the folder under the cursor.
            ViewMode::Columns if delta < 0 => self.go_up(window, cx),
            ViewMode::Columns => {
                let tab = self.tab();
                if let Some(row) = tab.cursor_row()
                    && tab
                        .entry_at(row)
                        .is_some_and(|e| tab.listing.entry(e as usize).is_dir())
                {
                    self.open_row(row, window, cx);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        if tab.view_mode != mode {
            tab.view_mode = mode;
            let grouped = tab.sort.group.is_some();
            tab.nav_seq = tab.nav_seq.wrapping_add(1 << 32);
            // Keep the cursor's item in view across the change of layout.
            if let Some(row) = tab.cursor_row() {
                tab.scroll.scroll_to_item(row / tab.cols(), ScrollStrategy::Center);
            }
            self.remember_view(cx);
            if grouped {
                // Headings exist only in the details list.
                self.rebuild_view(cx);
            }
            cx.notify();
        }
    }

    /// Width and height of one item in a view. `full` is the pane's width, which Content rows take whole.
    pub(crate) fn cell_size(&self, mode: ViewMode, full: Pixels) -> (Pixels, Pixels) {
        match mode {
            ViewMode::Grid => (
                theme::tile(theme::TILE_WIDTH, self.icon_size),
                theme::tile(theme::TILE_HEIGHT, self.icon_size),
            ),
            ViewMode::Gallery => (
                theme::tile(theme::TILE_WIDTH, theme::GALLERY_PERCENT),
                theme::tile(theme::TILE_HEIGHT, theme::GALLERY_PERCENT),
            ),
            ViewMode::Compact => (theme::COMPACT_WIDTH, self.row_height()),
            ViewMode::Tiles => (theme::TILES_WIDTH, theme::TILES_HEIGHT),
            ViewMode::Content => (full.max(theme::TILES_WIDTH), theme::CONTENT_HEIGHT),
            ViewMode::List | ViewMode::Columns => (full, self.row_height()),
        }
    }

    /// Steps the grid's icon size up or down; `None` returns to normal.
    pub(crate) fn step_icon_size(&mut self, step: Option<isize>, cx: &mut Context<Self>) {
        let sizes = theme::ICON_SIZES;
        let at = sizes
            .iter()
            .position(|size| *size >= self.icon_size)
            .unwrap_or(sizes.len() - 1);
        self.icon_size = match step {
            Some(step) => sizes[(at as isize + step).clamp(0, sizes.len() as isize - 1) as usize],
            None => 100,
        };
        self.save_settings(cx);
        cx.notify();
    }

    /// A file's name as shown: without its extension when those are hidden.
    pub(crate) fn shown_name(&self, name: String, is_dir: bool) -> String {
        if self.show_extensions || is_dir {
            return name;
        }
        match name.rfind('.') {
            Some(dot) if dot > 0 => name[..dot].to_string(),
            _ => name,
        }
    }

    fn move_cursor_by(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let tab = self.tab();
        let count = tab.row_count();
        if count == 0 {
            return;
        }
        let row = match tab.cursor_row() {
            Some(row) => (row as isize + delta).clamp(0, count as isize - 1) as usize,
            None if delta < 0 => count - 1,
            None => 0,
        };
        // A group heading is not an item: carry on past it in the same direction.
        let row = if tab.view.group_at(row).is_none() {
            row
        } else if delta < 0 && row > 0 {
            row - 1
        } else {
            row + 1
        };
        self.move_cursor_to(row, extend, cx);
    }

    fn page_rows(&self, window: &Window) -> isize {
        let line = self.cell_size(self.tab().view_mode, px(0.)).1;
        let lines = (window.viewport_size().height - theme::CHROME_HEIGHT) / line;
        (lines.floor() as isize - 1).max(1) * self.line_step()
    }

    pub fn open_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        let Some(entry) = tab.entry_at(row) else {
            return;
        };
        let path = tab.entry_path(entry);
        let is_zip = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if tab.listing.entry(entry as usize).is_dir() {
            self.navigate(path, window, cx);
        } else if let Some((archive, inner)) = tab.zip.clone() {
            // A file inside an archive: a copy is unpacked to the temp folder and opened.
            let name = tab.listing.name_string(entry as usize);
            self.open_from_zip(archive, inner, name, cx);
        } else if is_zip {
            // A ZIP file opens like a folder.
            self.navigate(path, window, cx);
        } else {
            let tx = self.notice_tx.clone();
            let name = tab.listing.name_string(entry as usize);
            bolt_core::shell::open_with_default(path, move |error| {
                let _ = tx.send_blocking(format!("Couldn\u{2019}t open {name}: {error}"));
            });
        }
    }

    /// Opens a file with its default app; failures show in the status bar.
    pub(crate) fn open_file(&self, path: PathBuf) {
        let tx = self.notice_tx.clone();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        bolt_core::shell::open_with_default(path, move |error| {
            let _ = tx.send_blocking(format!("Couldn\u{2019}t open {name}: {error}"));
        });
    }

    /// Goes to the folder holding `path` and selects it there.
    pub(crate) fn reveal_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        use std::os::windows::ffi::OsStrExt;
        let Some(parent) = path.parent() else { return };
        let name: Option<Vec<u16>> = path.file_name().map(|n| n.encode_wide().collect());
        // Already showing that folder: go straight to the file instead of loading it again.
        let tab = self.tab_mut();
        if tab.path.as_os_str().eq_ignore_ascii_case(parent.as_os_str())
            && matches!(tab.state, LoadState::Ready)
            && let Some(name) = &name
            && tab.show_entry(name)
        {
            self.focus_list(window, cx);
            cx.notify();
            return;
        }
        self.navigate(parent.to_path_buf(), window, cx);
        self.tab_mut().reveal = name;
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.tab().cursor_row() {
            self.open_row(row, window, cx);
        }
    }

    /// Typing letters jumps to the next entry whose name starts with them.
    pub fn type_ahead(&mut self, text: &str, cx: &mut Context<Self>) {
        let now = Instant::now();
        if self
            .type_ahead_at
            .is_none_or(|t| now.duration_since(t) > theme::TYPE_AHEAD_RESET)
        {
            self.type_ahead.clear();
        }
        self.type_ahead_at = Some(now);
        self.type_ahead.push_str(text);
        let prefix = fold_str(&self.type_ahead);
        let tab = self.tab();
        let count = tab.row_count();
        if count == 0 {
            return;
        }
        // A repeated single letter cycles; a longer prefix searches from the cursor.
        let start = match tab.cursor_row() {
            Some(row) if self.type_ahead.chars().count() == 1 => row + 1,
            Some(row) => row,
            None => 0,
        };
        let found = (0..count).map(|i| (start + i) % count).find(|&row| {
            tab.entry_at(row)
                .is_some_and(|e| bolt_core::starts_with_folded(tab.listing.name(e as usize), &prefix))
        });
        if let Some(row) = found {
            self.move_cursor_to(row, false, cx);
        }
    }

    // ---- Misc ------------------------------------------------------------

    pub fn set_notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.notice = Some(text.into());
        self.notice_seq += 1;
        let seq = self.notice_seq;
        cx.notify();
        // The message leaves by itself, unless a newer one has taken its place.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(theme::TOAST_SHOWN).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_seq == seq && this.notice.take().is_some() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The message of the moment, floating above the status bar.
    fn render_toast(&self, t: &theme::Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.notice.clone()?;
        let rest = theme::STATUS_BAR_HEIGHT + theme::S3;
        let card = div()
            .id("toast")
            .occlude()
            .max_w(theme::TOAST_MAX_WIDTH)
            .flex()
            .items_center()
            .gap(theme::S2)
            .px(theme::S4)
            .py(theme::S2)
            .rounded(theme::RADIUS)
            .bg(t.elevated)
            .border(theme::BORDER)
            .border_color(t.border_strong)
            .shadow(t.elevation())
            .text_size(theme::TEXT_SMALL)
            .cursor_pointer()
            .role(Role::Status)
            .aria_label(notice.clone())
            .on_click(cx.listener(|this, _, _, cx| {
                this.notice = None;
                cx.notify();
            }))
            .child(
                div()
                    .size(theme::S2)
                    .flex_none()
                    .rounded(theme::S2)
                    .bg(t.accent)
                    .shadow(t.glow(t.accent)),
            )
            .child(div().min_w_0().child(notice));
        let holder = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(rest)
            .flex()
            .justify_center()
            .child(card);
        if t.base().is_zero() {
            return Some(holder.into_any_element());
        }
        Some(
            holder
                .with_animation(
                    ("toast-in", self.notice_seq),
                    Animation::new(t.base()).with_easing(ease_out_quint()),
                    move |el, progress| el.opacity(progress).bottom(rest - theme::MOTION_RISE * (1. - progress)),
                )
                .into_any_element(),
        )
    }

    /// Starts a side panel's slide; a closing panel stays on screen until it has finished.
    fn animate_panel(&mut self, panel: usize, opening: bool, cx: &mut Context<Self>) {
        self.panel_seq[panel] += 1;
        let duration = theme::theme(cx).base();
        self.panel_closing[panel] = !opening && !duration.is_zero();
        self.panel_tasks[panel] = self.panel_closing[panel].then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(duration).await;
                let _ = this.update(cx, |this, cx| {
                    this.panel_closing[panel] = false;
                    cx.notify();
                });
            })
        });
    }

    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_open = !self.preview_open;
        self.animate_panel(1, self.preview_open, cx);
        self.save_settings(cx);
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.animate_panel(0, self.sidebar_open, cx);
        self.save_settings(cx);
        cx.notify();
    }

    pub(crate) fn toggle_hidden(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.save_settings(cx);
        let text = if self.show_hidden {
            "Showing hidden items"
        } else {
            "Hidden items are not shown"
        };
        self.set_notice(text.into(), cx);
        for ix in 0..self.tabs.len() {
            self.load(ix, window, cx);
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return self.close_menu(window, cx);
        }
        if self.settings_open {
            return self.toggle_settings(window, cx);
        }
        if self.palette.is_some() {
            return self.close_palette(window, cx);
        }
        if self.quick_look {
            self.quick_look = false;
            return cx.notify();
        }
        if self.dialog.is_some() {
            return self.close_dialog(window, cx);
        }
        if self.editing_path {
            self.editing_path = false;
        } else if !self.tab().filter.is_empty() || (self.tab().bin && !self.bin_filter.is_empty()) {
            self.filter_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.set_filter(String::new(), cx);
        } else if self.notice.is_some() {
            self.notice = None;
        } else {
            self.clear_selection(cx);
        }
        self.focus_list(window, cx);
        cx.notify();
    }

    /// Records cold-start time once the first frame has been presented.
    /// Benchmark mode: once a big folder is on screen, scrolls it a few rows every frame and records
    /// how far apart the frames were.
    fn perf_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.perf_scroll_started
            || !perf::scroll_wanted()
            || self.tab().state != LoadState::Ready
            || self.tab().view.order.len() < theme::PERF_SCROLL_MIN_ROWS
        {
            return;
        }
        self.perf_scroll_started = true;
        fn step(window: &mut Window, this: WeakEntity<Workspace>, mut stamps: Vec<Instant>) {
            window.on_next_frame(move |window, cx| {
                stamps.push(Instant::now());
                if stamps.len() > theme::PERF_SCROLL_FRAMES {
                    let mut gaps: Vec<f64> = stamps
                        .windows(2)
                        .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.0)
                        .collect();
                    gaps.sort_by(f64::total_cmp);
                    let at = |part: f64| gaps[((gaps.len() - 1) as f64 * part) as usize];
                    let median = at(0.5);
                    let slow = gaps.iter().filter(|gap| **gap > median * 1.5).count();
                    perf::record(&format!(
                        "scroll_frames={} frame_ms min={:.2} median={:.2} p95={:.2} p99={:.2} max={:.2} over_1.5x_median={}",
                        gaps.len(),
                        gaps[0],
                        median,
                        at(0.95),
                        at(0.99),
                        gaps[gaps.len() - 1],
                        slow
                    ));
                    perf::flush_and_exit(cx);
                    return;
                }
                let row = stamps.len() * theme::PERF_SCROLL_STEP;
                let _ = this.update(cx, |this, cx| {
                    let tab = this.tab();
                    let rows = tab.view.order.len().max(1);
                    tab.scroll.scroll_to_item(row % rows, ScrollStrategy::Top);
                    cx.notify();
                });
                step(window, this, stamps);
            });
        }
        step(
            window,
            cx.weak_entity(),
            Vec::with_capacity(theme::PERF_SCROLL_FRAMES + 2),
        );
    }

    fn note_first_frame(&mut self, window: &mut Window) {
        if self.first_frame_done {
            return;
        }
        self.first_frame_done = true;
        perf::mark("first_render");
        if perf::enabled() {
            window.on_next_frame(|_, _| {
                perf::record(&format!(
                    "first_frame_ms_since_process_start={:.2} since_main={:.2} marks: {}",
                    crate::platform::ms_since_process_start(),
                    perf::ms_since_main(),
                    perf::marks()
                ));
            });
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.note_first_frame(window);
        self.perf_scroll(window, cx);
        self.sync_preview(window, cx);
        self.glides.begin_frame();
        // Highlights driven by the keyboard as well as the pointer follow the active item.
        let menu_active = self.menu.as_ref().and_then(|menu| menu.active);
        self.glides.follow(crate::ui::glide::MENU, menu_active);
        let palette_active = self.palette.as_ref().map(|palette| palette.active);
        self.glides.follow(crate::ui::glide::PALETTE, palette_active);
        // Keep the system's list of folder windows pointing at the folder on screen.
        if let Some(shell_window) = &self.shell_window
            && self.shell_folder.as_ref() != Some(&self.tab().path)
            // Not while the folder is still being read: the registration competes with the read.
            && !matches!(self.tab().state, LoadState::Loading { .. } | LoadState::Streaming { .. })
        {
            let folder = self.tab().path.clone();
            shell_window.set_folder(folder.clone());
            self.shell_folder = Some(folder);
        }
        // The pointer left the window but GPUI still places it inside: clear the stale hover.
        let pointer = window.mouse_position();
        let view = window.viewport_size();
        let inside = pointer.x >= px(0.) && pointer.y >= px(0.) && pointer.x < view.width && pointer.y < view.height;
        // (Tests that post pointer moves to the window, with the real pointer elsewhere, turn this off.)
        if inside
            && !window.is_window_hovered()
            && std::env::var_os("BOLT_TEST_POSTED_POINTER").is_none()
            && let Some(hwnd) = self.hwnd
        {
            crate::platform::forget_pointer(hwnd);
        }
        let t = theme::theme(cx).clone();
        self.side_ring = self.sidebar_focus.is_focused(window).then_some(self.side_cursor);
        // The taskbar and Alt+Tab name the folder on screen.
        let tab = self.tab();
        let place = if self.full_path_title && !tab.is_page() {
            tab.path.display().to_string()
        } else {
            tab.title.to_string()
        };
        let title = format!("{place} - {}", crate::APP_NAME);
        if title != self.shown_title {
            window.set_window_title(&title);
            self.shown_title = title;
        }
        let pane_tabs = self.pane_tabs();
        let panes: Vec<AnyElement> = pane_tabs
            .iter()
            .map(|&ix| {
                self.render_content(ix, pane_tabs.len(), &t, window, cx)
                    .into_any_element()
            })
            .collect();

        div()
            .id("bolt")
            .key_context(CONTEXT_ROOT)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font_family(theme::FONT_FAMILY)
            .text_size(theme::TEXT_BODY)
            .text_color(t.text)
            .bg(t.chrome)
            .on_action(cx.listener(|this, _: &ShowProperties, _, _| this.show_properties()))
            .on_action(cx.listener(|this, _: &DuplicateItems, _, _| this.duplicate_selected()))
            .on_action(cx.listener(|this, _: &SelectPattern, window, cx| this.select_by_pattern(window, cx)))
            .on_action(cx.listener(|this, _: &IconsLarger, _, cx| {
                // Ctrl+Plus: in the details list it sizes every column to fit, as in Explorer;
                // in the other views it makes the icons larger.
                if this.tab().view_mode == ViewMode::List && !this.tab().is_page() {
                    this.fit_all_columns(cx);
                } else {
                    this.step_icon_size(Some(1), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &IconsSmaller, _, cx| this.step_icon_size(Some(-1), cx)))
            .on_action(cx.listener(|this, _: &IconsNormal, _, cx| this.step_icon_size(None, cx)))
            .on_action(cx.listener(|_, _: &ToggleFullscreen, window, _| window.toggle_fullscreen()))
            .on_action(cx.listener(|this, _: &ReopenTab, window, cx| {
                if let Some(path) = this.closed_tabs.pop() {
                    this.open_tab(path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DuplicateTab, window, cx| {
                let path = this.tab().path.clone();
                this.open_tab(path, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| this.copy_path(cx)))
            .on_action(cx.listener(|this, _: &InvertSelection, _, cx| this.invert_selection(cx)))
            .on_action(cx.listener(|this, _: &SelectNone, _, cx| this.clear_selection(cx)))
            .on_action(cx.listener(|this, _: &NewFile, window, cx| this.new_file(window, cx)))
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| this.open_menu_from_keyboard(window, cx)))
            .on_action(cx.listener(|this, _: &OpenTerminal, _, cx| this.open_folder_in(false, cx)))
            .on_action(cx.listener(|this, _: &Tab1, window, cx| this.activate_tab(0, window, cx)))
            .on_action(cx.listener(|this, _: &Tab2, window, cx| this.activate_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &Tab3, window, cx| this.activate_tab(2, window, cx)))
            .on_action(cx.listener(|this, _: &Tab4, window, cx| this.activate_tab(3, window, cx)))
            .on_action(cx.listener(|this, _: &Tab5, window, cx| this.activate_tab(4, window, cx)))
            .on_action(cx.listener(|this, _: &Tab6, window, cx| this.activate_tab(5, window, cx)))
            .on_action(cx.listener(|this, _: &Tab7, window, cx| this.activate_tab(6, window, cx)))
            .on_action(cx.listener(|this, _: &Tab8, window, cx| this.activate_tab(7, window, cx)))
            .on_action(cx.listener(|this, _: &TabLast, window, cx| this.activate_tab(this.tabs.len() - 1, window, cx)))
            // The mouse's own back and forward buttons.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
            )
            .on_action(cx.listener(|this, _: &GoUp, window, cx| this.go_up(window, cx)))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go_forward(window, cx)))
            .on_action(cx.listener(|this, _: &Refresh, window, cx| this.refresh(window, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.cancel(window, cx)))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .on_action(cx.listener(|this, _: &NewWindow, window, cx| {
                let path = this.tab().path.clone();
                this.new_window(path, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_tab(this.active, window, cx)))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.activate_tab((this.active + 1) % this.tabs.len(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| {
                this.activate_tab((this.active + this.tabs.len() - 1) % this.tabs.len(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &EditPath, window, cx| this.start_editing_path(window, cx)))
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                this.filter_input.update(cx, |input, cx| input.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleHidden, window, cx| this.toggle_hidden(window, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_cursor_by(-this.line_step(), false, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_cursor_by(this.line_step(), false, cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.move_cursor_by(-this.line_step(), true, cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.move_cursor_by(this.line_step(), true, cx)))
            .on_action(
                cx.listener(|this, _: &PageUp, window, cx| this.move_cursor_by(-this.page_rows(window), false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PageDown, window, cx| this.move_cursor_by(this.page_rows(window), false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendPageUp, window, cx| {
                    this.move_cursor_by(-this.page_rows(window), true, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ExtendPageDown, window, cx| {
                    this.move_cursor_by(this.page_rows(window), true, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MoveFirst, _, cx| this.move_cursor_to(0, false, cx)))
            .on_action(cx.listener(|this, _: &MoveLast, _, cx| {
                this.move_cursor_to(this.tab().row_count().saturating_sub(1), false, cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendFirst, _, cx| this.move_cursor_to(0, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendLast, _, cx| {
                this.move_cursor_to(this.tab().row_count().saturating_sub(1), true, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| this.open_selected(window, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.tab_mut().select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &MoveLeft, window, cx| this.move_sideways(-1, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, window, cx| this.move_sideways(1, false, window, cx)))
            .on_action(cx.listener(|this, _: &ExtendLeft, window, cx| this.move_sideways(-1, true, window, cx)))
            .on_action(cx.listener(|this, _: &ExtendRight, window, cx| this.move_sideways(1, true, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleDual, window, cx| this.toggle_dual(window, cx)))
            .on_action(cx.listener(|this, _: &SwitchPane, window, cx| this.switch_pane(window, cx)))
            .on_action(cx.listener(|this, _: &CycleRegion, window, cx| this.cycle_region(window, cx)))
            .on_action(cx.listener(|this, _: &SideUp, _, cx| this.side_move(Some(-1), false, cx)))
            .on_action(cx.listener(|this, _: &SideDown, _, cx| this.side_move(Some(1), false, cx)))
            .on_action(cx.listener(|this, _: &SideFirst, _, cx| this.side_move(None, false, cx)))
            .on_action(cx.listener(|this, _: &SideLast, _, cx| this.side_move(None, true, cx)))
            .on_action(cx.listener(|this, _: &SideOpen, window, cx| this.side_open(window, cx)))
            .on_action(cx.listener(|this, _: &SideLeave, window, cx| this.focus_list(window, cx)))
            .on_action(cx.listener(|this, _: &FocusUp, _, cx| {
                this.focus_move(cx, |this, cx| this.move_cursor_by(-this.line_step(), false, cx))
            }))
            .on_action(cx.listener(|this, _: &FocusDown, _, cx| {
                this.focus_move(cx, |this, cx| this.move_cursor_by(this.line_step(), false, cx))
            }))
            .on_action(cx.listener(|this, _: &FocusFirst, _, cx| {
                this.focus_move(cx, |this, cx| this.move_cursor_to(0, false, cx))
            }))
            .on_action(cx.listener(|this, _: &FocusLast, _, cx| {
                this.focus_move(cx, |this, cx| {
                    let last = this.tab().row_count().saturating_sub(1);
                    this.move_cursor_to(last, false, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| this.toggle_preview(cx)))
            .on_action(cx.listener(|this, _: &QuickLook, _, cx| {
                this.quick_look = !this.quick_look && this.tab().cursor.is_some();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ViewList, _, cx| this.set_view_mode(ViewMode::List, cx)))
            .on_action(cx.listener(|this, _: &ViewGrid, _, cx| this.set_view_mode(ViewMode::Grid, cx)))
            .on_action(cx.listener(|this, _: &ViewColumns, _, cx| this.set_view_mode(ViewMode::Columns, cx)))
            .on_action(cx.listener(|this, _: &ViewCompact, _, cx| this.set_view_mode(ViewMode::Compact, cx)))
            .on_action(cx.listener(|this, _: &ViewTiles, _, cx| this.set_view_mode(ViewMode::Tiles, cx)))
            .on_action(cx.listener(|this, _: &ViewContent, _, cx| this.set_view_mode(ViewMode::Content, cx)))
            .on_action(cx.listener(|this, _: &Delete, _, cx| this.delete_selected(cx)))
            .on_action(
                cx.listener(|this, _: &DeletePermanently, window, cx| this.delete_selected_permanently(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Rename, window, cx| this.rename_selected(window, cx)))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| this.new_folder(window, cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy_selected(false, cx)))
            .on_action(cx.listener(|this, _: &Cut, _, cx| this.copy_selected(true, cx)))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.redo(cx)))
            .on_action(cx.listener(|this, _: &ToggleCursorSelection, _, cx| this.toggle_cursor_selection(cx)))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
            )
            .child(self.render_title_bar(&t, window, cx))
            .child(self.render_toolbar(&t, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    // A tab dragged down out of the strip and dropped here becomes its own window.
                    .on_drop(
                        cx.listener(|this, dragged: &crate::ui::title_bar::DraggedTab, window, cx| {
                            if let Some(ix) = this.tabs.iter().position(|tab| tab.id == dragged.id) {
                                this.move_tab_to_window(ix, window, cx);
                            }
                        }),
                    )
                    .when(self.sidebar_open || self.panel_closing[0], |el| {
                        el.child(crate::ui::reveal_width(
                            ("sidebar-slide", self.panel_seq[0]),
                            self.render_sidebar(&t, cx).into_any_element(),
                            theme::SIDEBAR_WIDTH,
                            self.sidebar_open,
                            self.panel_seq[0] > 0,
                            &t,
                        ))
                    })
                    .children(panes)
                    .when(self.preview_open || self.panel_closing[1], |el| {
                        el.child(crate::ui::reveal_width(
                            ("preview-slide", self.panel_seq[1]),
                            self.render_preview_panel(&t, cx).into_any_element(),
                            theme::PREVIEW_WIDTH + theme::S2,
                            self.preview_open,
                            self.panel_seq[1] > 0,
                            &t,
                        ))
                    }),
            )
            .when(self.status_bar, |el| el.child(self.render_status_bar(&t, cx)))
            .children(self.render_toast(&t, cx))
            .children(self.render_quick_look(&t, cx))
            .children(self.render_settings(&t, cx))
            .children(self.render_palette(&t, cx))
            .children(self.render_dialog(&t, cx))
            .children(self.render_marquee(&t))
            .children(self.render_menu(&t, window, cx))
    }
}
