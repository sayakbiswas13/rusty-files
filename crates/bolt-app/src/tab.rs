//! One tab: a folder, its history, its listing and its selection.

use bolt_core::{CancelToken, ListError, Listing, NOT_SHOWN, OrderView, SortSpec};
use gpui_kit::{SharedString, Task, UniformListScrollHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How a folder's items are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// Details: one row per item, with columns.
    List,
    /// Icons in a grid, with picture thumbnails.
    Grid,
    /// Miller columns: the folders above this one alongside it.
    Columns,
    /// Names only, small icons, several across.
    Compact,
    /// A medium icon with the name, type and size beside it, several across.
    Tiles,
    /// One tall row per item: icon, name and type, with date and size at the right.
    Content,
    /// The grid at a large fixed size, for looking through pictures.
    Gallery,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LoadState {
    /// Nothing to show yet; `seen` counts entries read so far.
    Loading {
        seen: usize,
    },
    /// First rows are on screen while the rest is still being read.
    Streaming {
        seen: usize,
    },
    Ready,
    Failed(ListError),
}

/// A set of entry indices. Indices are positions in the listing, so the
/// selection survives re-sorting and filtering.
#[derive(Clone, Default, Debug)]
pub struct Selection {
    bits: Vec<u64>,
    count: usize,
}

impl Selection {
    pub fn clear(&mut self) {
        self.bits.iter_mut().for_each(|w| *w = 0);
        self.count = 0;
    }
    pub fn count(&self) -> usize {
        self.count
    }
    pub fn contains(&self, entry: u32) -> bool {
        self.bits
            .get(entry as usize / 64)
            .is_some_and(|w| w & (1 << (entry % 64)) != 0)
    }
    pub fn insert(&mut self, entry: u32) {
        let word = entry as usize / 64;
        if word >= self.bits.len() {
            self.bits.resize(word + 1, 0);
        }
        let mask = 1 << (entry % 64);
        if self.bits[word] & mask == 0 {
            self.bits[word] |= mask;
            self.count += 1;
        }
    }
    pub fn remove(&mut self, entry: u32) {
        let word = entry as usize / 64;
        let mask = 1 << (entry % 64);
        if word < self.bits.len() && self.bits[word] & mask != 0 {
            self.bits[word] &= !mask;
            self.count -= 1;
        }
    }
    pub fn toggle(&mut self, entry: u32) {
        if self.contains(entry) {
            self.remove(entry)
        } else {
            self.insert(entry)
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.bits.iter().enumerate().flat_map(|(w, &bits)| {
            (0..64)
                .filter(move |b| bits & (1u64 << b) != 0)
                .map(move |b| (w * 64 + b) as u32)
        })
    }
}

pub struct Tab {
    pub id: u64,
    pub path: PathBuf,
    pub title: SharedString,
    /// Showing the Home page (drives, pinned, recent) instead of the folder.
    pub home: bool,
    /// Showing the Recycle Bin page instead of the folder.
    pub bin: bool,
    /// Showing the pictures of this folder and everything under it, as one list. Names are then
    /// paths below the folder, and nothing can be changed from here.
    pub deep: bool,
    /// Set while the tab shows the inside of a ZIP file: the archive and the place inside it.
    pub zip: Option<(PathBuf, String)>,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,

    pub listing: Arc<Listing>,
    /// Folder the current rows belong to. Differs from `path` for the few
    /// milliseconds between navigating and the first rows arriving.
    pub listing_path: PathBuf,
    /// Generation whose rows are currently shown.
    pub listing_generation: u64,
    pub view: Arc<OrderView>,
    pub state: LoadState,
    pub sort: SortSpec,
    pub view_mode: ViewMode,
    /// Changes whenever new content should animate in (a folder opened, the view changed).
    pub nav_seq: u64,
    /// When the folder on screen arrived, and when the current load began: for the row cascade and the loading bar.
    pub arrived: std::time::Instant,
    pub load_started: std::time::Instant,
    /// The row under the pointer, for the highlight that glides between rows.
    pub hover: HoverGlide,
    /// Which of the Date, Type and Size columns fit beside the name at the pane's width.
    pub cols_shown: [bool; crate::theme::COLS],
    /// Column view: the ancestor folders shown, the paths they were loaded for, and the load in flight.
    pub miller: Vec<crate::ui::columns::MillerColumn>,
    pub miller_paths: Vec<PathBuf>,
    pub miller_task: Option<gpui_kit::Task<()>>,
    /// Sizes of folders in this listing, by name, once calculated.
    pub folder_sizes: std::collections::HashMap<Vec<u16>, bolt_core::size::FolderSize>,
    /// Stops the size calculation when the tab moves on.
    pub size_cancel: Arc<std::sync::atomic::AtomicBool>,
    /// Dimensions and authors read from the files, by name, for the columns that show them.
    pub props: std::collections::HashMap<Vec<u16>, bolt_core::details::Extras>,
    pub props_cancel: Arc<std::sync::atomic::AtomicBool>,
    pub sizing: bool,
    /// Columns in the grid as last laid out (1 in the list).
    pub grid_cols: usize,
    pub filter: String,

    pub selection: Selection,
    /// Entry index with keyboard focus.
    pub cursor: Option<u32>,
    /// Entry index where a shift-range started.
    pub anchor: Option<u32>,
    /// Name to select once the listing arrives (the folder we came up from).
    pub reveal: Option<Vec<u16>>,
    /// The entry just revealed, and a number that restarts its flash.
    pub flash: Option<(u32, u64)>,

    /// Bumped on every navigation; results tagged with an older value are dropped.
    pub generation: u64,
    pub cancel: CancelToken,
    pub scroll: UniformListScrollHandle,
    pub load_task: Option<Task<()>>,
    pub refresh_task: Option<Task<()>>,
    /// Live updates for `listing_path`; dropping it stops watching.
    pub watcher: Option<bolt_core::watch::Watcher>,
    /// Set by the watcher thread when the folder changed and not yet handled.
    pub changed: Arc<std::sync::atomic::AtomicBool>,
    pub sort_task: Option<Task<()>>,
}

impl ViewMode {
    /// Laid out as cells in lines (through the grid's code) rather than as rows of the list.
    pub fn is_cells(self) -> bool {
        !matches!(self, ViewMode::List | ViewMode::Columns)
    }
}

impl Tab {
    pub fn new(id: u64, path: PathBuf) -> Self {
        Self {
            id,
            title: bolt_core::path::display_name(&path).into(),
            home: false,
            bin: false,
            deep: false,
            zip: None,
            listing_path: path.clone(),
            listing_generation: 0,
            path,
            back: Vec::new(),
            forward: Vec::new(),
            listing: Arc::new(Listing::new()),
            view: Arc::new(OrderView::default()),
            state: LoadState::Loading { seen: 0 },
            sort: SortSpec::default(),
            view_mode: ViewMode::List,
            nav_seq: 0,
            arrived: std::time::Instant::now(),
            load_started: std::time::Instant::now(),
            hover: HoverGlide::default(),
            cols_shown: crate::theme::COL_WANTED,
            miller: Vec::new(),
            miller_paths: Vec::new(),
            miller_task: None,
            folder_sizes: Default::default(),
            size_cancel: Default::default(),
            props: Default::default(),
            props_cancel: Default::default(),
            sizing: false,
            grid_cols: 1,
            filter: String::new(),
            selection: Selection::default(),
            cursor: None,
            anchor: None,
            reveal: None,
            flash: None,
            generation: 0,
            cancel: CancelToken::new(),
            scroll: UniformListScrollHandle::new(),
            load_task: None,
            refresh_task: None,
            watcher: None,
            changed: Arc::default(),
            sort_task: None,
        }
    }

    pub fn row_count(&self) -> usize {
        self.view.order.len()
    }

    /// Items per visual line: 1 in the list, the column count in the grid.
    pub fn cols(&self) -> usize {
        match self.view_mode {
            ViewMode::List | ViewMode::Columns => 1,
            _ => self.grid_cols.max(1),
        }
    }

    pub fn entry_at(&self, row: usize) -> Option<u32> {
        self.view.order.get(row).copied().filter(|&e| e < bolt_core::GROUP_ROW)
    }

    /// The sort to build the view with: groups only exist in the details list.
    /// For a sort by a column that is read from each file: its value for every entry, in entry order.
    pub fn sort_values(&self) -> Option<Vec<Vec<u16>>> {
        let bolt_core::SortKey::Extra(which) = self.sort.key else {
            return None;
        };
        Some(
            (0..self.listing.len())
                .map(|i| {
                    self.props
                        .get(self.listing.name(i))
                        .and_then(|values| values.get(which as usize))
                        .map(|value| value.encode_utf16().collect())
                        .unwrap_or_default()
                })
                .collect(),
        )
    }

    pub fn sort_spec(&self) -> SortSpec {
        SortSpec {
            group: self.sort.group.filter(|_| self.view_mode == ViewMode::List),
            ..self.sort
        }
    }

    pub fn row_of(&self, entry: u32) -> Option<usize> {
        match self.view.pos.get(entry as usize) {
            Some(&p) if p != NOT_SHOWN => Some(p as usize),
            _ => None,
        }
    }

    pub fn cursor_row(&self) -> Option<usize> {
        self.cursor.and_then(|e| self.row_of(e))
    }

    pub fn entry_path(&self, entry: u32) -> PathBuf {
        bolt_core::path::join_wide(&self.listing_path, self.listing.name(entry as usize))
    }

    pub fn set_path(&mut self, path: &Path) {
        self.path = path.to_path_buf();
        self.title = bolt_core::path::display_name(path).into();
        self.home = false;
        self.bin = false;
        self.zip = None;
        self.deep = false;
    }

    pub fn select_only(&mut self, entry: u32) {
        self.selection.clear();
        self.selection.insert(entry);
        self.cursor = Some(entry);
        self.anchor = Some(entry);
    }

    /// Selects every row between the anchor and `entry`, in display order.
    pub fn select_range_to(&mut self, entry: u32) {
        let anchor = self.anchor.or(self.cursor).unwrap_or(entry);
        let (Some(a), Some(b)) = (self.row_of(anchor), self.row_of(entry)) else {
            return self.select_only(entry);
        };
        self.selection.clear();
        for row in a.min(b)..=a.max(b) {
            if let Some(e) = self.entry_at(row) {
                self.selection.insert(e);
            }
        }
        self.anchor = Some(anchor);
        self.cursor = Some(entry);
    }

    /// A page (Home, Recycle Bin) is showing instead of the folder's items.
    pub fn is_page(&self) -> bool {
        self.home || self.bin
    }

    pub fn select_all(&mut self) {
        if self.is_page() {
            return;
        }
        self.selection.clear();
        for row in 0..self.row_count() {
            if let Some(e) = self.entry_at(row) {
                self.selection.insert(e);
            }
        }
    }

    pub fn selected_bytes(&self) -> u64 {
        self.selection
            .iter()
            .filter_map(|e| self.listing.entries().get(e as usize))
            .map(|e| e.size)
            .sum()
    }

    pub fn clear_listing(&mut self) {
        self.listing = Arc::new(Listing::new());
        self.view = Arc::new(OrderView::default());
        self.selection.clear();
        self.cursor = None;
        self.anchor = None;
        self.state = LoadState::Loading { seen: 0 };
        self.load_started = std::time::Instant::now();
        self.scroll = UniformListScrollHandle::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_set_operations() {
        let mut s = Selection::default();
        s.insert(3);
        s.insert(200);
        s.insert(3);
        assert_eq!(s.count(), 2);
        assert!(s.contains(200) && !s.contains(4));
        s.toggle(3);
        s.toggle(5);
        assert_eq!(s.iter().collect::<Vec<_>>(), [5, 200]);
        s.remove(999);
        s.clear();
        assert_eq!(s.count(), 0);
    }
}

impl Tab {
    /// Selects the entry called `name`, scrolls it to the middle and flashes it.
    /// False if the folder has no such entry.
    pub fn show_entry(&mut self, name: &[u16]) -> bool {
        let Some(entry) = self.listing.find_name(name) else {
            return false;
        };
        let entry = entry as u32;
        self.select_only(entry);
        if let Some(row) = self.row_of(entry) {
            self.scroll
                .scroll_to_item(row / self.cols(), gpui_kit::ScrollStrategy::Center);
        }
        let seq = self.flash.map_or(0, |(_, seq)| seq + 1);
        self.flash = Some((entry, seq));
        true
    }
}

/// Where the hover highlight is and where it came from.
#[derive(Clone, Copy, Default)]
pub struct HoverGlide {
    pub row: Option<usize>,
    /// The row it glides from; `None` makes it fade in instead.
    pub from: Option<usize>,
    /// When the pointer last left a row, to tell a move between rows from a fresh arrival.
    pub left_at: Option<std::time::Instant>,
    /// Changes with every move, restarting the glide.
    pub seq: u64,
}
