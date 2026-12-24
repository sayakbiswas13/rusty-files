//! The single source of truth for Bolt's look: colours, spacing, type and
//! motion. Nothing else in `bolt-app` may hard-code a colour, a pixel size
//! or a duration.

use gpui_kit::component::{Theme as KitTheme, ThemeMode};
use gpui_kit::{
    App, Background, BoxShadow, Global, Hsla, Pixels, Rgba, WindowAppearance, WindowBackgroundAppearance,
    linear_color_stop, linear_gradient, point, px, rgba,
};
use std::time::Duration;

// ---- Spacing: a 4 px grid -------------------------------------------------

pub const S1: Pixels = px(4.);
pub const S2: Pixels = px(8.);
pub const S3: Pixels = px(12.);
pub const S4: Pixels = px(16.);
pub const S6: Pixels = px(24.);
pub const S8: Pixels = px(32.);

// ---- Sizes ----------------------------------------------------------------

pub const RADIUS: Pixels = px(8.);
/// Inner radius for controls nested inside an 8 px container (8 - 2 px inset).
pub const RADIUS_INNER: Pixels = px(6.);
/// A new window opens this far down and right of the middle of the screen.
pub const WINDOW_CASCADE: Pixels = px(36.);
pub const ROW_HEIGHT: Pixels = px(32.);
/// List rows in compact view.
pub const ROW_HEIGHT_COMPACT: Pixels = px(24.);
/// Rough width of one character of list text, for fitting a column to its contents.
pub const COL_FIT_CHAR: Pixels = px(7.2);
/// At most this many rows are measured when fitting a column.
pub const COL_FIT_ROWS: usize = 5000;
/// Box selection scrolls the list when the pointer is this close to its top or bottom edge, at most this far per step.
pub const MARQUEE_SCROLL_EDGE: Pixels = px(28.);
pub const MARQUEE_SCROLL_STEP: Pixels = px(18.);
pub const MARQUEE_SCROLL_TICK: Duration = Duration::from_millis(16);
pub const HEADER_HEIGHT: Pixels = px(32.);
/// 12 px above the tab, the 32 px tab, then 6 px: with the toolbar's own 6 px inset the gap below is 12 px too.
pub const TITLE_BAR_HEIGHT: Pixels = px(50.);
/// Gap above and to the left of the tab strip (the title bar's own left inset is the same 12 px).
pub const TAB_STRIP_TOP: Pixels = px(12.);
pub const TAB_HEIGHT: Pixels = px(32.);
pub const TAB_MIN_WIDTH: Pixels = px(96.);
pub const TAB_MAX_WIDTH: Pixels = px(220.);
pub const TOOLBAR_HEIGHT: Pixels = px(44.);
pub const CONTROL_HEIGHT: Pixels = px(32.);
pub const STATUS_BAR_HEIGHT: Pixels = px(28.);
pub const SIDEBAR_WIDTH: Pixels = px(220.);
pub const SEARCH_WIDTH: Pixels = px(220.);
pub const DIALOG_WIDTH: Pixels = px(400.);
pub const SETTINGS_WIDTH: Pixels = px(480.);
pub const SWITCH_WIDTH: Pixels = px(36.);
pub const SWITCH_HEIGHT: Pixels = px(20.);
pub const SWITCH_INSET: Pixels = px(3.);
/// Column view: width of an ancestor column, and how many are shown.
pub const MILLER_WIDTH: Pixels = px(200.);
pub const MILLER_ANCESTORS: usize = 2;
/// The name column never gets narrower than this; other columns are dropped instead.
pub const COL_NAME_MIN: Pixels = px(200.);
/// Threads that add up folder sizes at once.
pub const SIZE_WORKERS: usize = 4;
pub const PALETTE_WIDTH: Pixels = px(640.);
pub const PALETTE_TOP: Pixels = px(96.);
/// Rows visible in the palette, and the most results it asks the index for.
pub const PALETTE_ROWS: usize = 10;
pub const PALETTE_LIMIT: usize = 200;
/// How often the file index is rebuilt when there is no service to keep it current.
pub const INDEX_REFRESH: Duration = Duration::from_secs(30 * 60);
pub const PREVIEW_WIDTH: Pixels = px(300.);
pub const PREVIEW_ART: Pixels = px(220.);
pub const PREVIEW_ICON: Pixels = px(72.);
pub const PREVIEW_LABEL: Pixels = px(64.);
pub const QUICK_LOOK_WIDTH: Pixels = px(720.);
pub const QUICK_LOOK_ART: Pixels = px(420.);
/// How much of a text file the preview reads.
pub const PREVIEW_TEXT_BYTES: usize = 8 * 1024;
/// PDF pages and media frames are drawn this wide, then scaled to fit.
pub const PREVIEW_RENDER_PX: u32 = 1200;
/// Larger PDF and Office files are not opened for preview.
pub const PREVIEW_RICH_MAX_BYTES: u64 = 256 * 1024 * 1024;
pub const PREVIEW_RICH_TEXT_CHARS: usize = 6000;
pub const FONT_MONO: &str = "Cascadia Mono";
/// Grid view: one tile, its icon and its picture thumbnail.
pub const TILE_WIDTH: Pixels = px(112.);
pub const TILE_HEIGHT: Pixels = px(128.);
pub const TILE_ICON: Pixels = px(44.);
pub const TILE_THUMB: Pixels = px(64.);
/// List view (names only): the width of one name.
pub const COMPACT_WIDTH: Pixels = px(240.);
/// Tiles view: one tile and its icon or thumbnail.
pub const TILES_WIDTH: Pixels = px(264.);
pub const TILES_HEIGHT: Pixels = px(64.);
/// Content view: the height of one row. Tiles and Content share the icon size.
pub const CONTENT_HEIGHT: Pixels = px(56.);
pub const CELL_ICON: Pixels = px(28.);
pub const CELL_THUMB: Pixels = px(40.);
/// Pictures larger than this are shown as icons rather than decoded for a thumbnail.
pub const THUMBNAIL_MAX_BYTES: u64 = 24 * 1024 * 1024;
/// The strip of icon buttons at the top of a menu, and the line naming what the menu is about.
pub const MENU_QUICK_HEIGHT: Pixels = px(56.);
pub const MENU_TITLE_HEIGHT: Pixels = px(28.);
/// Grid icon sizes, in percent, that Ctrl+Plus and Ctrl+Minus step through.
pub const ICON_SIZES: [u32; 6] = [60, 80, 100, 135, 180, 240];
/// A tile measurement at the chosen icon size.
pub fn tile(base: Pixels, percent: u32) -> Pixels {
    base * (percent as f32 / 100.)
}
/// How many recent folders and per-folder views are remembered.
pub const RECENT_KEPT: usize = 30;
pub const RECENT_SHOWN: usize = 5;
pub const FOLDER_VIEWS_KEPT: usize = 2000;
/// How many entries the history and path-bar dropdowns list.
pub const HISTORY_SHOWN: usize = 15;
pub const SUBFOLDERS_SHOWN: usize = 300;
/// A virtual-key code Windows leaves unassigned; sent to earn the right to come to the front.
pub const UNASSIGNED_KEY: u16 = 0xE8;
/// Home page cards.
pub const HOME_DRIVE_WIDTH: Pixels = px(264.);
pub const HOME_FOLDER_WIDTH: Pixels = px(172.);
pub const HOME_METER_HEIGHT: Pixels = px(6.);
pub const HOME_RECENT_SHOWN: usize = 12;
/// Column widths can be dragged between these; the grab strip sits on a column's left edge.
pub const COL_MIN: Pixels = px(56.);
pub const COL_MAX: Pixels = px(420.);
pub const COL_GRIP: Pixels = px(7.);
/// The details list's columns after the name, in order.
pub const COLS: usize = bolt_core::settings::COLUMNS;
pub const COL_DEFAULTS: [Pixels; COLS] = [
    COL_MODIFIED,
    COL_KIND,
    COL_SIZE,
    COL_MODIFIED,
    COL_ATTRS,
    COL_DIMENSIONS,
    COL_AUTHORS,
    COL_AUTHORS,
    COL_AUTHORS,
    COL_SIZE,
    COL_MODIFIED,
    COL_AUTHORS,
];
pub const COL_LABELS: [&str; COLS] = [
    "Date modified",
    "Type",
    "Size",
    "Date created",
    "Attributes",
    "Dimensions",
    "Authors",
    "Title",
    "Album",
    "Length",
    "Date taken",
    "Camera",
];
/// Shown unless the user turns them off.
pub const COL_WANTED: [bool; COLS] = [
    true, true, true, false, false, false, false, false, false, false, false, false,
];
/// Folder suggestions under the path bar.
pub const PATH_SUGGEST_SHOWN: usize = 8;
pub const PATH_SUGGEST_SCANNED: usize = 50_000;
pub const PATH_SUGGEST_WIDTH: Pixels = px(360.);
/// Recycle Bin page: the "Deleted from" column.
pub const BIN_COL_FROM: Pixels = px(300.);
/// Searching inside files from the palette (`content:`).
pub const CONTENT_PREFIX: &str = "content:";
pub const CONTENT_MIN_CHARS: usize = 2;
pub const CONTENT_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub const CONTENT_MAX_HITS: usize = 200;
pub const CONTENT_MAX_FILES: usize = 200_000;
pub const CONTENT_SNIPPET_CHARS: usize = 120;
/// How often results found so far are shown while the search runs.
pub const CONTENT_BATCH: Duration = Duration::from_millis(150);
/// Process creation flag: no console window for helper commands.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Empty space kept at the right of the file list, to click, right-click or start a box selection in.
pub const LIST_GUTTER: Pixels = px(44.);
/// The part of that space the scrollbar owns.
pub const SCROLLBAR_STRIP: Pixels = px(14.);
/// How far the pointer travels before a press becomes a drag.
pub const DRAG_THRESHOLD: Pixels = px(4.);
/// Loading placeholders fade between `PULSE_LOW` and full strength, once per `PULSE`.
pub const PULSE: Duration = Duration::from_millis(1100);
pub const PULSE_LOW: f32 = 0.45;
/// Offset that keeps a second set of items apart from the first in one gliding highlight.
pub const GLIDE_SECOND_SET: usize = 1000;
/// Menu rows arrive one after another, this far apart; no more than `STAGGER_MAX` steps.
pub const STAGGER: Duration = Duration::from_millis(16);
pub const STAGGER_MAX: usize = 10;
pub const MENU_WIDTH: Pixels = px(272.);
pub const MENU_ITEM_HEIGHT: Pixels = px(36.);
pub const MENU_DIVIDER_HEIGHT: Pixels = px(9.);
/// The menu is a floating card: rounder than panels, with rows rounded to sit inside it.
pub const MENU_RADIUS: Pixels = px(14.);
pub const MENU_ITEM_RADIUS: Pixels = px(8.);
pub const MENU_PAD: Pixels = px(6.);
/// Opacity of a filled button under the pointer.
pub const HOVER_DIM: f32 = 0.9;
/// How many operations Ctrl+Z can step back through.
pub const UNDO_LIMIT: usize = 50;
pub const ICON: Pixels = px(16.);
pub const ICON_LARGE: Pixels = px(40.);
pub const BORDER: Pixels = px(1.);
pub const FOCUS_RING: Pixels = px(2.);
pub const COL_MODIFIED: Pixels = px(156.);
pub const COL_KIND: Pixels = px(112.);
pub const COL_SIZE: Pixels = px(88.);
pub const COL_ATTRS: Pixels = px(96.);
/// Width the toolbar needs for everything except the path segments
/// (buttons, filter box, margins), used to decide when to shorten the path.
pub const PATH_BAR_RESERVED: Pixels = px(480.);
/// Estimated average glyph width of body text, for fitting path segments.
pub const CRUMB_CHAR_WIDTH: Pixels = px(7.);
/// Padding plus separator around one path segment.
pub const CRUMB_EXTRA: Pixels = px(32.);
pub const METER_HEIGHT: Pixels = px(3.);
pub const WINDOW_WIDTH: Pixels = px(1180.);
pub const WINDOW_HEIGHT: Pixels = px(760.);
pub const WINDOW_MIN_WIDTH: Pixels = px(640.);
pub const WINDOW_MIN_HEIGHT: Pixels = px(400.);
/// Vertical space taken by everything except the file rows; used for page up/down.
pub const CHROME_HEIGHT: Pixels = px(50. + 44. + 32. + 28.);

// ---- Type -----------------------------------------------------------------

pub const FONT_FAMILY: &str = "Segoe UI Variable";
pub const TEXT_BODY: Pixels = px(13.);
pub const TEXT_SMALL: Pixels = px(12.);
pub const TEXT_CAPTION: Pixels = px(11.);
pub const TEXT_TITLE: Pixels = px(15.);

// ---- Motion ---------------------------------------------------------------

const MOTION_FAST: Duration = Duration::from_millis(100);
const MOTION_BASE: Duration = Duration::from_millis(150);
/// Stand-in length for an animation that is switched off (it draws its end state).
/// How often the resident window retries taking Win+E while Explorer still holds it.
pub const HOTKEY_RETRY: Duration = Duration::from_secs(3);
/// A pointer that entered a row this soon after leaving another is moving between rows.
pub const HOVER_HANDOVER: Duration = Duration::from_millis(60);
/// A revealed file blinks twice so the eye finds it.
pub const FLASH: Duration = Duration::from_millis(1100);
/// How strongly the accent colour covers the row at the peak of a blink, at `progress` 0..1.
pub fn flash_strength(progress: f32) -> f32 {
    0.45 * (1. - progress) * (0.5 - 0.5 * (progress * 2. * std::f32::consts::TAU).cos())
}
/// A message floats above the status bar for this long, then leaves.
pub const TOAST_SHOWN: Duration = Duration::from_secs(5);
pub const TOAST_MAX_WIDTH: Pixels = px(520.);
/// Rows of a folder that has just opened arrive one after another, for this long after it opened.
pub const CASCADE_WINDOW: Duration = Duration::from_millis(400);
pub const CASCADE_ROWS: usize = 14;
pub const CASCADE_STEP: Duration = Duration::from_millis(14);
/// The bar that runs under the toolbar while a folder loads.
pub const LOADING_BAR_HEIGHT: Pixels = px(2.);
pub const LOADING_BAR_PART: f32 = 0.3;
/// A folder that loads faster than this never shows the bar.
pub const LOADING_BAR_DELAY: Duration = Duration::from_millis(150);
pub const LOADING_SWEEP: Duration = Duration::from_millis(1100);
/// The accent mark at the left edge of a selected row.
pub const SELECT_MARK_WIDTH: Pixels = px(3.);
/// How far the mark stops short of the row's top and bottom, as a part of the row height.
pub const SELECT_MARK_INSET: f32 = 0.25;
/// How long a meter takes to fill when it appears.
pub const METER_FILL: Duration = Duration::from_millis(450);
pub const MOTION_OFF: Duration = Duration::from_millis(1);
/// How far things travel while they animate in.
pub const MOTION_RISE: Pixels = px(10.);
/// How long typed characters keep extending a type-to-select search.
pub const TYPE_AHEAD_RESET: Duration = Duration::from_millis(900);
/// Benchmark mode only: settle time before the warm navigation is triggered.
pub const PERF_WARM_DELAY: Duration = Duration::from_millis(1500);
/// Quiet time after a change on disk before the folder is re-read.
pub const LIVE_UPDATE_DELAY: Duration = Duration::from_millis(120);
/// Minimum gap between progress updates while a folder loads.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

// ---- Opacity --------------------------------------------------------------

/// Hidden files and cut items.
pub const DIM: f32 = 0.55;

// ---- Colours --------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Theme {
    #[allow(dead_code)]
    pub dark: bool,
    #[allow(dead_code)]
    pub mica: bool,
    pub reduced_motion: bool,

    /// Window chrome (title bar, toolbar, sidebar). Transparent over Mica.
    pub chrome: Hsla,
    /// The content panel.
    pub surface: Hsla,
    /// Menus, dialogs, tooltips.
    pub elevated: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,

    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_disabled: Hsla,

    pub hover: Hsla,
    pub pressed: Hsla,
    pub tab_active: Hsla,
    /// Tabs that are not the active one: a faint fill, so they read as tabs and not as bare text.
    pub tab_inactive: Hsla,

    /// The one accent colour.
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_soft_hover: Hsla,
    pub on_accent: Hsla,
    pub focus_ring: Hsla,

    pub danger: Hsla,
    #[allow(dead_code)]
    pub warning: Hsla,
    pub folder: Hsla,
    pub skeleton: Hsla,
    pub meter_track: Hsla,
    pub transparent: Hsla,
    /// Dims the window behind a dialog.
    pub scrim: Hsla,
}

fn c(hex: u32) -> Hsla {
    Hsla::from(rgba(hex))
}

fn c_rgba(v: Rgba) -> Hsla {
    Hsla::from(v)
}

/// The themes offered in Settings: saved name, label, and a swatch (background, accent) for the picker.
pub const THEMES: [(&str, &str, u32, u32); 8] = [
    ("system", "Follow Windows", 0x1B1B1EFF, 0xFFC233FF),
    ("dark", "Ember", 0x1B1B1EFF, 0xFFC233FF),
    ("oled", "OLED black", 0x000000FF, 0x4CC2FFFF),
    ("midnight", "Midnight", 0x0F1626FF, 0x6EA8FEFF),
    ("forest", "Forest", 0x111A15FF, 0x5FD38DFF),
    ("rose", "Rose", 0x1C1418FF, 0xFF7EB6FF),
    ("graphite", "Graphite", 0x18181BFF, 0xC9C9D1FF),
    ("light", "Light", 0xFFFFFFFF, 0xA86A00FF),
];

/// The theme the user picked, by name.
struct Choice(String);
impl Global for Choice {}

/// Picks a theme by its saved name; takes effect at the next [`sync`].
pub fn set_choice(name: &str, cx: &mut App) {
    let known = THEMES.iter().any(|t| t.0 == name);
    cx.set_global(Choice(if known { name.to_string() } else { "system".to_string() }));
}

pub fn choice(cx: &App) -> String {
    cx.try_global::<Choice>()
        .map_or_else(|| "system".to_string(), |c| c.0.clone())
}

pub fn swatch(hex: u32) -> Hsla {
    c(hex)
}

fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    let mut v = Rgba::from(color);
    v.a = alpha;
    c_rgba(v)
}

impl Theme {
    /// A dark theme built from its three surfaces and one accent. Always solid: a
    /// picked theme shows its own colours rather than the wallpaper through Mica.
    fn tinted(reduced_motion: bool, chrome: u32, surface: u32, elevated: u32, accent: u32, on_accent: u32) -> Self {
        let accent = c(accent);
        Self {
            chrome: c(chrome),
            surface: c(surface),
            elevated: c(elevated),
            accent,
            accent_soft: with_alpha(accent, 0.18),
            accent_soft_hover: with_alpha(accent, 0.26),
            on_accent: c(on_accent),
            focus_ring: accent,
            folder: accent,
            ..Self::dark(false, reduced_motion)
        }
    }

    fn named(name: &str, system_dark: bool, mica: bool, reduced: bool) -> Self {
        match name {
            "dark" => Self::dark(false, reduced),
            "light" => Self::light(false, reduced),
            // True black everywhere a pixel can be off; panels are told apart by hairline borders.
            "oled" => Self {
                border: c(0xFFFFFF1F),
                border_strong: c(0xFFFFFF33),
                ..Self::tinted(reduced, 0x000000FF, 0x000000FF, 0x0C0C0DFF, 0x4CC2FFFF, 0x001521FF)
            },
            "midnight" => Self::tinted(reduced, 0x0B111EFF, 0x0F1626FF, 0x1A2338FF, 0x6EA8FEFF, 0x06122BFF),
            "forest" => Self::tinted(reduced, 0x0C1410FF, 0x111A15FF, 0x1B2820FF, 0x5FD38DFF, 0x04170CFF),
            "rose" => Self::tinted(reduced, 0x171013FF, 0x1C1418FF, 0x2A1E24FF, 0xFF7EB6FF, 0x2A0716FF),
            "graphite" => Self::tinted(reduced, 0x141416FF, 0x18181BFF, 0x26262AFF, 0xC9C9D1FF, 0x111113FF),
            _ if system_dark => Self::dark(mica, reduced),
            _ => Self::light(mica, reduced),
        }
    }

    fn dark(mica: bool, reduced_motion: bool) -> Self {
        let accent = c(0xFFC233FF);
        Self {
            dark: true,
            mica,
            reduced_motion,
            chrome: if mica { c(0x00000000) } else { c(0x202023FF) },
            surface: c(0x1B1B1EFF),
            elevated: c(0x2A2A2EFF),
            border: c(0xFFFFFF14),
            border_strong: c(0xFFFFFF29),
            text: c(0xF4F4F5FF),
            text_secondary: c(0xA8A8B3FF),
            text_disabled: c(0x74747FFF),
            hover: c(0xFFFFFF0F),
            pressed: c(0xFFFFFF0A),
            tab_active: c(0xFFFFFF26),
            tab_inactive: c(0xFFFFFF0A),
            accent,
            accent_soft: c(0xFFC23329),
            accent_soft_hover: c(0xFFC23338),
            on_accent: c(0x1A1300FF),
            focus_ring: accent,
            danger: c(0xF87171FF),
            warning: c(0xFBBF24FF),
            folder: c(0xFFC233FF),
            skeleton: c(0xFFFFFF0D),
            meter_track: c(0xFFFFFF1A),
            transparent: c(0x00000000),
            scrim: c(0x00000080),
        }
    }

    fn light(mica: bool, reduced_motion: bool) -> Self {
        let accent = c(0xA86A00FF);
        Self {
            dark: false,
            mica,
            reduced_motion,
            chrome: if mica { c(0x00000000) } else { c(0xF1F1F3FF) },
            surface: c(0xFFFFFFFF),
            elevated: c(0xFFFFFFFF),
            border: c(0x00000014),
            border_strong: c(0x00000029),
            text: c(0x18181BFF),
            text_secondary: c(0x55555EFF),
            text_disabled: c(0x8E8E99FF),
            hover: c(0x0000000A),
            pressed: c(0x00000012),
            tab_active: c(0xFFFFFFE6),
            tab_inactive: c(0xFFFFFF40),
            accent,
            accent_soft: c(0xE9A80038),
            accent_soft_hover: c(0xE9A8004D),
            on_accent: c(0xFFFFFFFF),
            focus_ring: accent,
            danger: c(0xC62828FF),
            warning: c(0x9A6700FF),
            folder: c(0xD9940AFF),
            skeleton: c(0x0000000D),
            meter_track: c(0x0000001A),
            transparent: c(0x00000000),
            scrim: c(0x00000040),
        }
    }

    /// The shadow under menus, dialogs and other floating cards: a wide soft one for depth, a tight one
    /// for the edge, and a hairline of light along the top inside edge.
    pub fn elevation(&self) -> Vec<BoxShadow> {
        let (far, near, rim) = if self.dark {
            (0.50, 0.30, 0.07)
        } else {
            (0.16, 0.10, 0.60)
        };
        vec![
            BoxShadow {
                color: with_alpha(c(0x000000FF), far),
                offset: point(px(0.), px(18.)),
                blur_radius: px(44.),
                spread_radius: px(-10.),
                inset: false,
            },
            BoxShadow {
                color: with_alpha(c(0x000000FF), near),
                offset: point(px(0.), px(2.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: with_alpha(c(0xFFFFFFFF), rim),
                offset: point(px(0.), px(1.)),
                blur_radius: px(0.),
                spread_radius: px(0.),
                inset: true,
            },
        ]
    }

    /// A soft halo of `color`, for the focused field and the main button of a dialog.
    pub fn glow(&self, color: Hsla) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: with_alpha(color, if self.dark { 0.28 } else { 0.22 }),
            offset: point(px(0.), px(0.)),
            blur_radius: px(14.),
            spread_radius: px(1.),
            inset: false,
        }]
    }

    /// A fill of `color` that is a little lighter at the top (or at the right, for a meter).
    pub fn sheen(&self, color: Hsla, sideways: bool) -> Background {
        let mut light = color;
        light.l = (light.l + 0.09).min(1.);
        let (angle, from, to) = if sideways {
            (90., color, light)
        } else {
            (180., light, color)
        };
        linear_gradient(angle, linear_color_stop(from, 0.), linear_color_stop(to, 1.))
    }

    /// Short transitions (hover, press). Zero when reduced motion is on.
    #[allow(dead_code)] // first used by Phase 2 transitions
    pub fn fast(&self) -> Duration {
        if self.reduced_motion {
            Duration::ZERO
        } else {
            MOTION_FAST
        }
    }

    /// Standard transitions (panels, loading pulses). Zero when reduced motion is on.
    pub fn base(&self) -> Duration {
        if self.reduced_motion {
            Duration::ZERO
        } else {
            MOTION_BASE
        }
    }

    /// Mixes `over` onto the content surface; for solid fills that must not let Mica through.
    pub fn dimmed(&self, color: Hsla) -> Hsla {
        let mut v = Rgba::from(color);
        v.a *= DIM;
        c_rgba(v)
    }
}

impl Global for Theme {}

pub fn theme(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

/// The backdrop requested from Windows when the window is created.
pub fn window_background() -> WindowBackgroundAppearance {
    if crate::platform::mica_supported() {
        WindowBackgroundAppearance::MicaBackdrop
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

/// Rebuilds the theme for the given Windows appearance and pushes the
/// matching values into the component library so its inputs, scrollbars and
/// title bar agree with ours.
pub fn sync(appearance: WindowAppearance, cx: &mut App) {
    let dark = matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark);
    let mica = crate::platform::mica_supported();
    let reduced = crate::platform::reduced_motion();
    let theme = Theme::named(&choice(cx), dark, mica, reduced);
    let dark = theme.dark;

    KitTheme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let t = theme.clone();
    KitTheme::update(cx, move |k| {
        k.font_family = FONT_FAMILY.into();
        k.font_size = TEXT_BODY;
        k.radius = RADIUS_INNER;
        k.radius_lg = RADIUS;
        k.colors.background = t.transparent;
        k.colors.foreground = t.text;
        k.colors.muted_foreground = t.text_secondary;
        k.colors.border = t.border;
        k.colors.input = t.border_strong;
        k.colors.ring = t.focus_ring;
        k.colors.caret = t.text;
        k.colors.selection = t.accent_soft_hover;
        k.colors.primary = t.accent;
        k.colors.primary_foreground = t.on_accent;
        k.colors.accent = t.hover;
        k.colors.accent_foreground = t.text;
        k.colors.popover = t.elevated;
        k.colors.popover_foreground = t.text;
        k.colors.title_bar = t.transparent;
        k.colors.title_bar_border = t.transparent;
        k.colors.scrollbar = t.transparent;
        k.colors.scrollbar_thumb = t.border_strong;
        k.colors.scrollbar_thumb_hover = t.text_disabled;
    });
    cx.set_global(theme);
    cx.refresh_windows();
}

/// The "New" submenu: label, and the name the new empty file starts with.
pub const NEW_FILE_KINDS: [(&str, &str); 7] = [
    ("Text document", "New text document.txt"),
    ("Markdown document", "New document.md"),
    ("JSON file", "New file.json"),
    ("CSV file", "New table.csv"),
    ("HTML page", "New page.html"),
    ("Python script", "New script.py"),
    ("PowerShell script", "New script.ps1"),
];

/// Side of a row's check box.
pub const CHECK_SIZE: Pixels = px(16.);
/// How many past searches are kept and offered.
pub const SEARCH_HISTORY_KEPT: usize = 20;
pub const SEARCH_HISTORY_SHOWN: usize = 6;

/// Gallery view: the grid at one large, fixed size.
pub const GALLERY_PERCENT: u32 = 240;
/// Archive kinds offered under "Compress to", besides ZIP: label and file ending.
pub const COMPRESS_KINDS: [(&str, &str); 3] = [("7z", ".7z"), ("TAR", ".tar"), ("TAR.GZ", ".tar.gz")];
/// File types that get a "Print" entry.
pub const PRINTABLE: [&str; 12] = [
    "pdf", "txt", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "rtf", "png", "jpg", "jpeg",
];
/// How many saved searches are kept.
pub const SAVED_SEARCHES_KEPT: usize = 30;

/// File types whose details (title, tags, comment, rating) Windows can store in the file itself.
pub const DETAIL_TYPES: [&str; 14] = [
    "jpg", "jpeg", "tif", "tiff", "mp3", "m4a", "flac", "wma", "mp4", "mov", "wmv", "docx", "xlsx", "pptx",
];
/// Back and forward entries kept per tab between runs.
pub const HISTORY_KEPT: usize = 50;
/// Content search: Office documents and PDFs larger than this are skipped.
pub const CONTENT_MAX_DOCUMENT_BYTES: u64 = 32 * 1024 * 1024;
/// Content search: how much of a document's text is looked at.
pub const CONTENT_DOCUMENT_CHARS: usize = 400_000;

pub const COL_DIMENSIONS: Pixels = px(120.);
pub const COL_AUTHORS: Pixels = px(160.);
/// The first of the columns whose text is read from each file in the background.
pub const COL_FIRST_READ: usize = 5;
/// File types that can have dimensions or authors; the rest are never opened for those columns.
pub const PROPS_TYPES: [&str; 31] = [
    "wav", "aac", "ogg", "opus", "m4v", "jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "webp", "heic", "mp4",
    "mov", "mkv", "avi", "wmv", "webm", "mp3", "m4a", "flac", "wma", "docx", "xlsx", "pptx", "doc", "xls", "ppt",
    "pdf",
];
/// At most this many files per folder are read for those columns.
pub const PROPS_MAX: usize = 20_000;
/// How often read values are handed to the list.
pub const PROPS_BATCH: Duration = Duration::from_millis(150);
/// Copies unpacked to open a file from inside an archive are removed once this old.
pub const UNPACKED_KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// How often the seek bar catches up with the player.
pub const PLAYER_TICK: Duration = Duration::from_millis(200);
/// Height of the area that takes clicks around a player bar, and the width of the volume bar.
pub const PLAYER_HIT: Pixels = px(16.);
pub const PLAYER_VOLUME_WIDTH: Pixels = px(96.);
/// The view that gathers pictures from subfolders: which files, and how many at most.
pub const DEEP_TYPES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "bmp", "webp"];
pub const DEEP_MAX: usize = 20_000;
/// Like `content:`, but looks through the user's personal folders instead of the folder shown.
pub const ANYWHERE_PREFIX: &str = "anywhere:";
/// Scrolling benchmark: frames timed, rows moved per frame, and the smallest folder it runs on.
pub const PERF_SCROLL_FRAMES: usize = 600;
pub const PERF_SCROLL_STEP: usize = 3;
pub const PERF_SCROLL_MIN_ROWS: usize = 1000;
/// Disc and disk images Windows can mount as a drive.
pub const MOUNTABLE: [&str; 4] = ["iso", "img", "vhd", "vhdx"];
/// Media that plays with a picture; other media gets the small player.
pub const VIDEO_TYPES: [&str; 9] = ["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v", "mpg", "mpeg"];
