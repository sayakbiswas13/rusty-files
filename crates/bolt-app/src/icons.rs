//! Icons are chosen by type, never per file, so the set stays tiny and cached.

use gpui_kit::{AssetSource, SharedString};
use std::borrow::Cow;

// Only the icons Bolt uses are embedded, on top of the component library's defaults.
gpui_kit::assets::icon_assets!(
    BoltIcons,
    [
        Pause,
        Volume2,
        Share2,
        Folder,
        AppWindow,
        FolderSymlink,
        File,
        FileSymlink,
        Cloud,
        ArrowLeft,
        ArrowRight,
        ArrowUp,
        RotateCw,
        Play,
        Tag,
        RotateCcw,
        Printer,
        Wallpaper,
        Images,
        Unplug,
        TableOfContents,
        LayoutList,
        Rows3,
        ChevronRight,
        ChevronUp,
        ChevronDown,
        Search,
        X,
        Plus,
        PanelLeft,
        House,
        Monitor,
        FileText,
        Download,
        Image,
        Music,
        Video,
        HardDrive,
        Usb,
        Network,
        Disc,
        Inbox,
        Lock,
        TriangleAlert,
        SearchX,
        FileImage,
        FilePlay,
        FileMusic,
        FileArchive,
        FileSpreadsheet,
        FileChartColumn,
        FileBraces,
        FileCode,
        FileTerminal,
        FileCog,
        FileType,
        FolderOpen,
        Settings,
        Columns3,
        Columns2,
        ChartPie,
        ScanSearch,
        PanelRight,
        LayoutGrid,
        List,
        Pin,
        PinOff,
        Scissors,
        Copy,
        ClipboardPaste,
        Pencil,
        Trash,
        FolderPlus,
        ListChecks,
        Wrench,
        Ellipsis,
        Terminal,
        FileArchive,
        PackageOpen,
        CopyPlus,
        Hash,
        Group,
        ArchiveRestore,
        Regex,
        Clock,
        CodeXml,
        FilePlus,
        ClipboardCopy,
    ]
);

/// Component defaults first, then Bolt's own selection.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        // The default bundle reports unknown paths as errors, so treat any miss as "try ours".
        match gpui_kit::assets::Assets.load(path) {
            Ok(Some(bytes)) => Ok(Some(bytes)),
            _ => BoltIcons.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut all = gpui_kit::assets::Assets.list(path).unwrap_or_default();
        all.extend(BoltIcons.list(path)?);
        Ok(all)
    }
}

pub const FOLDER: &str = "icons/folder.svg";
pub const OPEN: &str = "icons/folder-open.svg";
pub const SETTINGS: &str = "icons/settings.svg";
pub const VIEW_COLUMNS: &str = "icons/columns-3.svg";
pub const DUAL: &str = "icons/columns-2.svg";
pub const WINDOW: &str = "icons/app-window.svg";
pub const SIZES: &str = "icons/chart-pie.svg";
pub const PALETTE: &str = "icons/scan-search.svg";
pub const PREVIEW: &str = "icons/panel-right.svg";
pub const VIEW_GRID: &str = "icons/layout-grid.svg";
pub const VIEW_LIST: &str = "icons/list.svg";
pub const VIEW_GALLERY: &str = "icons/images.svg";
pub const NETWORK: &str = "icons/network.svg";
pub const UNPLUG: &str = "icons/unplug.svg";
pub const PRINT: &str = "icons/printer.svg";
pub const ROTATE_CW: &str = "icons/rotate-cw.svg";
pub const ROTATE_CCW: &str = "icons/rotate-ccw.svg";
pub const WALLPAPER: &str = "icons/wallpaper.svg";
pub const STAR: &str = "icons/star.svg";
pub const TAG: &str = "icons/tag.svg";
pub const PLAY: &str = "icons/play.svg";
pub const PAUSE: &str = "icons/pause.svg";
pub const SHARE: &str = "icons/share-2.svg";
pub const VOLUME: &str = "icons/volume-2.svg";
pub const VIEW_COMPACT: &str = "icons/table-of-contents.svg";
pub const VIEW_TILES: &str = "icons/layout-list.svg";
pub const VIEW_CONTENT: &str = "icons/rows-3.svg";
pub const PIN: &str = "icons/pin.svg";
pub const UNPIN: &str = "icons/pin-off.svg";
pub const CUT: &str = "icons/scissors.svg";
pub const COPY: &str = "icons/copy.svg";
pub const PASTE: &str = "icons/clipboard-paste.svg";
pub const RENAME: &str = "icons/pencil.svg";
pub const DELETE: &str = "icons/trash.svg";
pub const NEW_FOLDER: &str = "icons/folder-plus.svg";
pub const SELECT_ALL: &str = "icons/list-checks.svg";
pub const PROPERTIES: &str = "icons/wrench.svg";
pub const MORE: &str = "icons/ellipsis.svg";
pub const RECENT: &str = "icons/clock.svg";
pub const ZIP: &str = "icons/file-archive.svg";
pub const UNZIP: &str = "icons/package-open.svg";
pub const DUPLICATE: &str = "icons/copy-plus.svg";
pub const HASH: &str = "icons/hash.svg";
pub const GROUP: &str = "icons/group.svg";
pub const RESTORE: &str = "icons/archive-restore.svg";
pub const PATTERN: &str = "icons/regex.svg";
pub const TERMINAL: &str = "icons/terminal.svg";
pub const CODE: &str = "icons/code-xml.svg";
pub const NEW_FILE: &str = "icons/file-plus.svg";
pub const COPY_PATH: &str = "icons/clipboard-copy.svg";
pub const FOLDER_LINK: &str = "icons/folder-symlink.svg";
pub const FILE: &str = "icons/file.svg";
pub const FILE_LINK: &str = "icons/file-symlink.svg";
pub const CLOUD: &str = "icons/cloud.svg";
pub const BACK: &str = "icons/arrow-left.svg";
pub const FORWARD: &str = "icons/arrow-right.svg";
pub const UP: &str = "icons/arrow-up.svg";
pub const REFRESH: &str = "icons/rotate-cw.svg";
pub const CHEVRON_RIGHT: &str = "icons/chevron-right.svg";
pub const SORT_ASC: &str = "icons/chevron-up.svg";
pub const SORT_DESC: &str = "icons/chevron-down.svg";
pub const SEARCH: &str = "icons/search.svg";
pub const CLOSE: &str = "icons/x.svg";
pub const PLUS: &str = "icons/plus.svg";
pub const SIDEBAR: &str = "icons/panel-left.svg";
pub const HOME: &str = "icons/house.svg";
pub const DESKTOP: &str = "icons/monitor.svg";
pub const DOCUMENTS: &str = "icons/file-text.svg";
pub const DOWNLOADS: &str = "icons/download.svg";
pub const PICTURES: &str = "icons/image.svg";
pub const MUSIC: &str = "icons/music.svg";
pub const VIDEOS: &str = "icons/video.svg";
pub const DRIVE: &str = "icons/hard-drive.svg";
pub const DRIVE_USB: &str = "icons/usb.svg";
pub const DRIVE_NETWORK: &str = "icons/network.svg";
pub const DRIVE_DISC: &str = "icons/disc.svg";
pub const EMPTY: &str = "icons/inbox.svg";
pub const LOCK: &str = "icons/lock.svg";
pub const ERROR: &str = "icons/triangle-alert.svg";
pub const NO_RESULTS: &str = "icons/search-x.svg";

/// Icon for a file with the given extension (any case, without the dot).
pub fn for_extension(ext: &[u16]) -> &'static str {
    let mut buf = [0u8; 8];
    if ext.is_empty() || ext.len() > buf.len() {
        return FILE;
    }
    for (b, &c) in buf.iter_mut().zip(ext) {
        if c >= 0x80 {
            return FILE;
        }
        *b = (c as u8).to_ascii_lowercase();
    }
    match &buf[..ext.len()] {
        b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"bmp" | b"svg" | b"ico" | b"heic" | b"tif" | b"tiff"
        | b"avif" | b"raw" | b"psd" => "icons/file-image.svg",
        b"mp4" | b"mkv" | b"mov" | b"avi" | b"webm" | b"wmv" | b"m4v" => "icons/file-play.svg",
        b"mp3" | b"wav" | b"flac" | b"ogg" | b"m4a" | b"aac" | b"wma" | b"opus" => "icons/file-music.svg",
        b"zip" | b"7z" | b"rar" | b"tar" | b"gz" | b"xz" | b"bz2" | b"zst" | b"cab" | b"iso" => {
            "icons/file-archive.svg"
        }
        b"txt" | b"md" | b"rtf" | b"doc" | b"docx" | b"odt" | b"pdf" | b"log" | b"epub" => "icons/file-text.svg",
        b"xls" | b"xlsx" | b"csv" | b"tsv" | b"ods" => "icons/file-spreadsheet.svg",
        b"ppt" | b"pptx" | b"key" | b"odp" => "icons/file-chart-column.svg",
        b"json" | b"toml" | b"yaml" | b"yml" | b"xml" | b"ini" | b"cfg" | b"conf" | b"lock" => "icons/file-braces.svg",
        b"rs" | b"c" | b"h" | b"cpp" | b"hpp" | b"cs" | b"js" | b"ts" | b"tsx" | b"jsx" | b"py" | b"go" | b"java"
        | b"kt" | b"swift" | b"rb" | b"php" | b"html" | b"css" | b"scss" | b"sql" | b"lua" | b"zig" => {
            "icons/file-code.svg"
        }
        b"exe" | b"msi" | b"bat" | b"cmd" | b"ps1" | b"sh" | b"com" => "icons/file-terminal.svg",
        b"dll" | b"sys" | b"bin" | b"dat" | b"db" | b"sqlite" => "icons/file-cog.svg",
        b"lnk" | b"url" => FILE_LINK,
        b"ttf" | b"otf" | b"woff" | b"woff2" => "icons/file-type.svg",
        _ => FILE,
    }
}

/// File types shown as picture thumbnails in the grid.
pub fn is_picture(ext: &[u16]) -> bool {
    const PICTURES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "bmp", "webp"];
    let ext = String::from_utf16_lossy(ext).to_ascii_lowercase();
    PICTURES.contains(&ext.as_str())
}
