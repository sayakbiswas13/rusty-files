# Rusty Files (codename Bolt)

The app people see is called **Rusty Files** (`rusty-files.exe`); crates and paths keep the `bolt-` codename.

Native Windows 11 file explorer in Rust. Two equal goals: it feels instant, and it looks like a premium modern app.
No React, Tauri, Electron or webview.

## Stack and pins

| What | Pin | Notes |
|---|---|---|
| Rust | 1.100.0, `x86_64-pc-windows-msvc` (in `rust-toolchain.toml`) | Same version GPUI's own toolchain file pins. Edition 2024. |
| `gpui` | `=0.3.0` (crates.io) | Win32 + Direct3D 11 + DirectWrite. Release builds run the SDK's `fxc.exe`. |
| `gpui-kit` | `=1.1.0` (crates.io) | The only UI dependency in `Cargo.toml`. Umbrella crate that pulls `gpui =0.3.0`, `gpui_platform`, `gpui-base` and `gpui-component =1.1.0`. Releases weekly: upgrade deliberately, never with a caret range. |
| `windows` (windows-rs) | `=0.62.2` | The version `gpui 0.3.0` uses on Windows. Bolt's own crates use the same one. |

Verified on this machine on 2026-12-23: these pins build (debug) and open a window. `Cargo.lock` is committed.

Imports: `use gpui_kit::*;` is GPUI itself; components are `gpui_kit::component::...`; helpers such as
`StyledExt` (`v_flex`, `h_flex`) are `gpui_kit::base::...`. Start with
`gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| { gpui_kit::init(cx); gpui_kit::open_window(..) })`.
Environment switches (tests and measurements): `RUSTY_FILES_CONFIG_DIR` moves settings, pins, session and the
saved index out of `%APPDATA%\Rusty Files`; `RUSTY_FILES_INDEX_ROOTS` limits what is indexed; `BOLT_PERF_OUT`
turns on timing marks and skips the single-instance hand-off. **Set the first two whenever a test launches the app.**

Do not add crates named `*-gpui-unofficial`; they are unrelated lookalikes.

Build output must live at a short path: `link.exe` fails with LNK1104 when the target directory path is long.
Set `CARGO_TARGET_DIR` (currently `%USERPROFILE%\.bolt-target`) if the project sits in a deep folder.
A first debug build takes about 5 minutes on this machine.

GPUI is pre-1.0. **Read the pinned source before using an API. Do not guess.**
Source lives in `~/.cargo/registry/src/*/gpui-0.3.0/` and `gpui-component-1.1.0/` after the first fetch.
If an API is not there, say so and use Win32 through the window's HWND instead.

Known facts about the pinned GPUI (verify in source before relying on them):
- Mica: `WindowBackgroundAppearance::MicaBackdrop` / `MicaAltBackdrop` via `Window::set_background_appearance`.
- Custom title bar: `TitlebarOptions { appears_transparent }`, `WindowControlArea`, `Window::start_window_move`.
- HWND: `Window` implements `HasWindowHandle` (`Win32WindowHandle`).
- No public hide/show window, no tray, no global hotkey. Bolt does these with Win32 (`ShowWindow`, `Shell_NotifyIconW`, `RegisterHotKey`). `QuitMode::Explicit` keeps the app alive with no visible window.
- gpui-component: `v_virtual_list`, `Table`/`DataTable`, `TitleBar`, `TabBar`, `h_resizable`, `sidebar`, `Command*`, `Theme::sync_system_appearance`.

## Workspace

```
crates/
  bolt-core/     listing, sorting, file operations, watching. NO UI dependency.
  bolt-index/    NTFS index (MFT parse, USN apply, persistence) and search. No UI dependency.
  bolt-service/  small elevated Windows service: reads MFT and USN journal, serves a named pipe.
  bolt-app/      GPUI interface, tray, hotkey. Depends on core and index. Never elevated.
  bolt-bench/    benchmarks and the fixture generator (temp folders only).
```

Dependency direction: `bolt-app -> bolt-index -> bolt-core`. `bolt-service -> bolt-index`. Nothing depends on `bolt-app`.
`bolt-core` and `bolt-index` must build with `gpui` absent from their dependency tree (`cargo tree -p bolt-core -i gpui` fails).

### Threads

- **UI thread**: GPUI only. Renders from snapshots it already holds.
- **IO pool**: directory enumeration, metadata, sorting of large sets, watching.
- **Shell thread(s)**: STA COM for `IFileOperation`, context menus, icons, thumbnails.
- **Index thread**: holds the in-memory index, answers searches, applies USN batches.

Work reaches the UI as messages over channels, in batches. Every request carries a generation number;
navigating away bumps it and results from an older generation are dropped and their work cancelled.

### Data

- Directory listing: one arena of UTF-16 or WTF-8 name bytes per folder plus a `Vec` of fixed-size entry records
  (name offset and length, size, times, attributes, icon key). No `String`/`PathBuf` per file.
- Sorting produces a `Vec<u32>` permutation; the list renders through it.
- Index: struct-of-arrays, names in one contiguous pool, parent as a file-reference number. Paths are built on demand.
- Icons cached by type (extension plus attributes); per-file icons only for `.exe`, `.lnk`, `.ico` and similar.
- Thumbnails load last, visible items first, cancelled when scrolled out.

## Performance targets (release build)

| Target | Goal |
|---|---|
| Open from hotkey while resident | < 33 ms |
| Cold start to first frame | < 100 ms |
| 100k-file folder, first rows | < 50 ms |
| Search across 1M files | < 50 ms per keystroke |
| Scrolling | matches display refresh rate |

These are goals. **Never claim a target is met without a benchmark.** Report the measured number, the machine,
the build profile and how it was measured. Results are recorded in `docs/perf.md` with the commit hash.

## Performance rules

1. The UI thread never does file, network or shell work. No `std::fs`, no COM, no blocking channel receive.
2. Stream directory results in batches. Navigating away cancels old work.
3. Virtualize every list and grid. Render cost must not depend on item count.
4. Store file names compactly, not one heap allocation per file.
5. Cache icons by type. Thumbnails last, visible first.
6. Closing the window hides it to the tray. Use the native HWND, since GPUI has no hide/show.

## Indexing and service

- Build from the NTFS MFT, persist to disk, update from the USN journal.
- Rebuild if the journal has wrapped (saved USN older than `FirstUsn`) or the journal ID has changed.
- Non-NTFS drives, or no service: fall back to a normal parallel scan.
- Only `bolt-service` is elevated. The UI never is and never asks to be.
- Service rules:
  - Named pipe with an explicit DACL (interactive local users only, no network: `PIPE_REJECT_REMOTE_CLIENTS`).
  - Validate every request: version, length limits, known message types, volume must be a local fixed NTFS volume.
  - Read-only. No request can write, delete or execute anything.
  - Do not reveal files the caller cannot access: impersonate the pipe client and filter results by an access
    check on the parent chain before returning them.
  - Treat the pipe as hostile input: fuzz the request parser.

## Design

Calm, precise, dense without feeling cramped. Do not copy Explorer. No ribbon.

- Layout: tabs in the title bar; toolbar (back, forward, up, clickable path bar, search); collapsible sidebar
  (pinned folders, drives); main view; optional preview panel; slim status bar.
- Views: list, grid, Miller columns; dual-pane mode.
- Ctrl+K command palette (folders, files, actions). Space for quick preview.
- Segoe UI Variable, 4 px spacing grid, 32 px list rows, 8 px corner radius, one accent colour.
- Dark and light themes that follow Windows. Mica if supported, otherwise a solid colour.
- **All colours, spacing, type and motion live in `crates/bolt-app/src/theme.rs`.** No literal colours, pixel values
  or durations anywhere else in `bolt-app`.
- Animations 100-150 ms, never blocking input. Respect the Windows reduced-motion setting
  (`SPI_GETCLIENTAREAANIMATION`).
- Every interactive element has designed states: hover, focus, selected, loading, empty, error, permission-denied.
- Full keyboard control, visible focus, readable contrast (WCAG AA), correct at 100-200% scaling.

## File safety

- `IFileOperation` for copy, move, rename and delete. Delete goes to the Recycle Bin by default.
- Permanent delete always needs confirmation. Never overwrite silently.
- Show progress, cancel, conflict choices, and undo where possible.
- Handle long paths (`\\?\`), locked files, symlinks and junctions (never recurse through reparse points by default),
  network drives, and OneDrive placeholders.
- Never download a cloud file just to list it or show a thumbnail: check `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` /
  `RECALL_ON_OPEN` and do not open file contents for such files.
- **Automated tests and benchmarks may only modify files inside temporary folders they create.**
  Use `tempfile::TempDir`; assert the target path is under it before any write, rename or delete.

## Commands

```powershell
cargo build --workspace                      # debug build
cargo build --workspace --release            # release build (needs fxc.exe from the Windows SDK)
cargo run -p bolt-app                        # run the app
cargo run -p bolt-app --release
cargo test --workspace                       # tests (temp folders only)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo bench -p bolt-bench                    # benchmarks; record results in docs/perf.md
cargo build --profile fast -p bolt-app       # optimised, quick to rebuild; for iterating only
scripts\measure-app.ps1 -Exe <exe> -Folder <folder>   # cold start and warm navigation
scripts\measure-reopen.ps1 -Exe <exe>                 # hide/reopen while resident
cargo run --release -p bolt-index --example search_bench   # search across 1M names
scripts\install.ps1 [-StartWithWindows] [-DefaultFileManager] [-Service]   # per-user install; -Service needs elevation
scripts\uninstall.ps1                                  # undoes install.ps1
cargo tree -p bolt-core -i gpui              # must report that gpui is not a dependency
```

Release profile: `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `debug = "line-tables-only"`.

## Phases

1. Workspace, theme, window, sidebar, tabs, path bar, fast virtualized list with sorting and keyboard navigation
2. Tray, global hotkey, instant reopen, live folder updates
3. File operations, clipboard, drag and drop, undo, native right-click menu
4. MFT index, service, instant search, command palette, folder sizes
5. Grid, Miller columns, dual pane, thumbnails, preview
6. Accessibility, settings, crash recovery, installer

Finish and measure a phase before starting the next. Each phase ends with: builds clean, clippy clean, tests pass,
relevant benchmarks recorded, and a note of anything not done.

## State (2026-12-24)

All six phases have a first implementation; `docs/perf.md` has the measured numbers and the list of what is
not done or not verified. Things worth knowing before changing code:

- Views: list, grid (thumbnails via `img`), columns (Miller, `ui/columns.rs`), dual pane (`Workspace::dual`).
  Every content render function takes the tab index; a press in a pane activates its tab first.
- Search: `search.rs` owns the index thread; the index is built on first use of the palette, saved under the
  config folder, and rebuilt every `theme::INDEX_REFRESH` when there is no service.
- Settings, pins and session live in `bolt-core` (`settings.rs`, `pins.rs`); themes are named in `theme::THEMES`.
- Default file manager: `bolt_core::default_app` (per-user registry). **A copy of the app launched from an
  agent session writes to a private registry view**, so the switch only takes effect in a copy the user started
  or one installed through their own terminal.
- Win+E: this Windows build (26300) ignores the per-user launcher CLSID override, so `default_app` also adds `E`
  to Explorer's `DisabledHotkeys` (read when Explorer starts) and `resident.rs` registers Win+E itself, retrying
  every `theme::HOTKEY_RETRY`. It also adds a sign-in autostart, since the key is dead while the app is not running.
- Window buttons are our own (`ui/title_bar.rs`): `.occlude()` makes them ordinary clickable elements inside the
  title bar's drag area; the press is claimed and the action runs on release (`on_click`). Tabs act on press.
  title bar's drag area never sees a click release.
- Context menu: other apps' entries live under "More options"; their icons come from the menu's `hbmpItem`
  (`bolt_core::menu::ShellIcon`). Entries drawn by callback (7-Zip, Defender) have no icon.
- Title bar is 50 px: 12 px above the 32 px tab and 6 px below, which with the toolbar inset makes 12 px on every side.
- "Show in folder" from browsers and other apps: `bolt_core::shell_window` registers the window in the system's
  shell-window list on its own STA thread. Undocumented and found by experiment on build 26300: the entry must be
  class `SWC_BROWSER`, announced with `RegisterPending` (folder) then `Register`, redone on every folder change;
  Windows then calls `HWND`, `Document`, `QueryService` (folder view as `IShellView`) and `SelectItem`. The app
  receives `resident::Event::Reveal`, and `Tab::show_entry` selects, centres and flashes the row.
  `scripts/diag/show-in-folder.ps1 -File <path>` makes the same call a browser does. **If no registered window shows
  the folder, that call launches the default folder handler**, so only test it against a folder a test copy has open.
- Gliding highlights: `ui/glide.rs`. Items report where they were painted (`Glides::probe`); one highlight per group
  is drawn by `Workspace::glide_layer` and follows hover (`glided`/`glide_hover`) or the active item (`follow`, for
  the menu and palette). The file list keeps its own row-index version (`Tab::hover`). Items in a glided group must
  not also set a `.hover` background.
- Context menu: entries marked `.quick()` form the icon strip at the top; `MenuState::title` names the target.
- `docs/explorer-parity.md` is the feature-by-feature comparison with Explorer and the list of planned extras.
  **Update its rows when a feature lands.**
- Box selection: `ui/marquee.rs`. A left press on an item sets `Workspace::item_pressed`, so the pane knows a
  press was not on empty space. Details view keeps `theme::LIST_GUTTER` of empty space at the right.
- `memory.rs`: per-folder view/sort (`folder-views.txt`) and recent folders (`recent-folders.txt`) in the config folder.
- `bolt_core::archive`: ZIP/TAR through `System32\tar.exe`, SHA-256 through `certutil.exe`, wildcard name match.
  Archives and extraction folders always get an unused name; nothing is overwritten.
- Menus that list folders (history, path-bar arrows) go through `Workspace::open_paths_menu`.
- The test harness posts messages, so it cannot press Ctrl/Shift/Alt combinations: those shortcuts are untested.
- Show in folder, second finding: Chromium parses the folder with `IShellFolder::ParseDisplayName` on the desktop
  folder and a trailing separator; for some folders (Downloads) that item list is not byte-equal to
  `SHParseDisplayName`'s, and Windows then does not match the window. `shell_window.rs` registers one entry per form.
  The example `reveal_probe` in `bolt-core` makes the browser's exact call with mode `chromium`
  (run `scripts/diag/probe-downloads.ps1` from the user's terminal); `%APPDATA%\Rusty Files\events.log` records
  open requests, registrations, incoming shell calls and whether the window reached the front.
- Home page: `ui/home.rs`, shown when `Tab::home` is set (sidebar Home); `Tab::set_path` clears it.
- Group by: `SortSpec::group`; `OrderView::build` then puts heading rows into `order` as `GROUP_ROW + n`
  (`OrderView::groups`). `Tab::entry_at` returns `None` for a heading, so go through it, never index `view.order`.
  Headings exist only in the details list: build views with `Tab::sort_spec()`, not `tab.sort`.
- Column widths: `Workspace::col_widths` (one per column), dragged by the grips in the list header, saved in settings.
- Path bar suggestions: `ui/path_suggest.rs`. Tab is an action (`CompletePath`, context `PathBar`) because a key
  binding wins over a key-down listener.
- The test harness's coordinates are a few pixels off from the screenshot; small targets need a sweep of presses.
- Recycle Bin: `bolt_core::recycle` (list, restore by the `undelete` verb, delete, empty; items identified by their
  parsing path) and the page `ui/bin.rs`, shown when `Tab::bin` is set. `Tab::is_page()` covers Home and the bin:
  selection and cursor moves are ignored while a page shows. Its tests touch the real bin with one temp file of
  their own and are `#[ignore]`: run them only when the user has agreed. `recycle::empty` has never been run.
- Palette search: `key:value` terms (`ext:`, `kind:`, `size:`, `date:`) are filters handled in `bolt-index/src/search.rs`
  (`Filters`); `content:words` is not an index search: `bolt_core::content::search` reads text files under the
  current folder on a background thread, results arrive as `OpMsg::ContentHits`, and `Workspace::content_cancel`
  stops the previous run.
- Rich preview: `bolt_core::rich` (PDF first page through `Windows.Data.Pdf`, Office text through `tar.exe -xOf`,
  media frame through `IShellItemImageFactory`), shown by `ui/preview.rs` (`PreviewRich`). The decoded picture is
  given back (`drop_image`, `remove_asset`) when the previewed item changes.
- Effects: floating cards use `Theme::elevation()` (never `shadow_lg`), accent halos `Theme::glow()`, gradient fills
  `Theme::sheen()`. Messages are a toast (`Workspace::render_toast`) that leaves after `theme::TOAST_SHOWN`; the status
  bar no longer shows them. Rows cascade in for `theme::CASCADE_WINDOW` after a folder arrives (`Tab::arrived`).
- List row height is `Workspace::row_height()` (compact setting), not `theme::ROW_HEIGHT`, in the list and column views.
- Recycle Bin page: `bin_all` is everything, `bin_items` what is shown (`bin_apply`: filter box, then `bin_sort`).
  "Empty" always means `bin_all`; a selection never includes rows the filter hides.
- Windows: `main.rs::open_app_window` (`beside: None` is the first window). The first window is the resident one (tray, hotkeys, session, hides on close);
  the rest have `Workspace::secondary` set: they close for real (`Workspace::close_window`), never save the session and
  never call `resident::start`. Each workspace has its own shell-window registration.
- Shared between windows: one index thread for the app (`search.rs::shared`; a `SearchHandle` is a client of it, and
  a newer query replaces only the same window's older one). Settings, pins and folder memory are announced through
  the `workspace::Shared<T>` global when saved (`save_settings`, `save_pins`, `save_memory`); other windows take
  them up in their observers and must not save in response. `sidebar_open` and `preview_open` stay per window.
- Opening a folder defers the session and recent-folder saves and the shell registration until its rows are in
  (`Workspace::settle`).
- Showing the resident window (`resident::show_main`) uses `SetWindowPos(SWP_SHOWWINDOW)` and posts `WM_SHOWWINDOW`
  itself: `ShowWindow(SW_SHOW)` moved the window back to its start position on the first show after a hide.
  A window started hidden (`--tray`) is sized and centred by `resident::place_hidden`, since GPUI only places
  windows it shows itself. New windows open on the source window's display (`open_app_window(.., beside, ..)`).
- Tabs drag (`ui/title_bar.rs::DraggedTab`): dropped on a tab it reorders (`Workspace::move_tab`, by tab id), dropped
  on the body below the toolbar it becomes a window (`move_tab_to_window`). Ctrl+Plus fits all columns in the details
  list (`fit_all_columns`) and enlarges icons in the other views.
- Keyboard regions: F6 is `Workspace::cycle_region` (list, other pane, path bar, filter box, sidebar). The sidebar's
  keys live in context `Sidebar` (`ui/sidebar.rs`: `sidebar_targets` is the flat order, `side_cursor` the entry,
  `side_ring` what to outline this frame). Ctrl+arrows set `focus_only` so `move_cursor_to` leaves the selection.
- New tabs go through `Workspace::new_tab` (Home page or the current folder, by `new_tab_home`). Start-up is
  `restore_tabs`, else `start_home`, else the user folder. `tray_on_close` off makes closing the first window quit
  (`resident::set_hide_on_close`, read by the window's should-close hook). `status_bar` hides the status bar.
  Inactive tabs are filled with `Theme::tab_inactive`.
- "New" submenu entries are `theme::NEW_FILE_KINDS`; shortcuts come from `bolt_core::shortcut::create` (always an
  unused name). Tab in the rename box is `Workspace::rename_next`. The window title follows the active tab
  (`full_path_title` setting) and is set in `render` only when it changes.
- Check boxes (`check_boxes` setting, details list only): the box sets `Workspace::check_pressed` so the row's own
  press handler skips that press. Search history: `Workspace::search_history`, `memory.rs::remember_search`,
  offered as `PaletteTarget::Query` when the palette's box is empty. Shell verbs go through `shell::invoke_verb`.
- Releases: build with `--remap-path-prefix` so no local paths are in the binary, zip `rusty-files.exe` with
  `scripts/install.ps1`, `scripts/uninstall.ps1`, `LICENSE` and `packaging/*`, and attach it with `gh release`.
  Commits carry no Claude co-author line. Build folders are large (30 GB): clear them when a batch is done.
- Views drawn as cells (`ViewMode::is_cells`: Grid, Compact = Explorer's "List", Tiles, Content) all go through
  `render_grid`/`render_tile_lines`; one item's size is `Workspace::cell_size`, which layout, paging and box
  selection also use. Content is one full-width cell per line.
- ZIP as a folder: `bolt_core::zip` reads only the central directory (hostile input: every length checked) and
  `load_dir` uses it when `zip::split` finds a `.zip` file in the tab's path; `Tab::zip` is then set
  (`ListMsg::InArchive`). Inside, everything that changes files is refused by `Workspace::zip_blocks`, the menu is
  `open_zip_menu`, and files open from a copy unpacked under `%TEMP%\Rusty Files` (`zip::clean_unpacked` removes day-old ones at start-up).
  A protected item asks for the password (`Dialog::ArchivePassword { item }`), kept in `Workspace::zip_passwords`.
- List columns after the name are indexed 0..`theme::COLS` (Date modified, Type, Size, Date created, Attributes;
  labels in `theme::COL_LABELS`); their text comes from `content.rs::column_text`. `Entry::created` is filled by
  `Listing::stamp_created` after a push (0 inside archives). To add a column: `settings::COLUMNS`, the theme
  tables, `column_text`, and the header's `keys`/`ids`.
- Icons: a new `icons/<name>.svg` constant draws nothing until its name is added to the `icon_assets!` list at the
  top of `icons.rs`.
- Edit scripts: `cargo fmt` rewraps long lines, so match on short fragments, and never half-apply a multi-file edit.
- Gallery is the grid at `theme::GALLERY_PERCENT`. Shell verbs on items go through `Workspace::run_verb_on`
  (`shell::run_verb`); `shell:` names typed in the path bar are resolved off-thread (`places::shell_folder`) and
  come back as `OpMsg::Go`. Saved searches: `Workspace::saved_searches`, `memory.rs::toggle_saved_search`; the
  palette's save entry is always the last item (`save_item`), so Enter never hits it by accident.
- File details: `bolt_core::details` (title, tags, comment, rating through `IPropertyStore`, `GPS_READWRITE`);
  the menu offers it only for `theme::DETAIL_TYPES`; the value is read off-thread (`OpMsg::Detail`) before the box opens.
- Network: `bolt_core::network` (WNet enumeration, slow: about 30 s here with nothing found). `Workspace::navigate`
  turns a bare `\\server` into `browse_network`, which answers with a paths menu (`OpMsg::Network`).
- Content search reads documents through `rich::document_text`: Office XML via `tar.exe`, PDF via the registered
  `IFilter`. `LoadIFilter` fails for Windows' PDF filter, so `stream_filter` creates it and loads from a stream.
- Back/forward history is saved with the session (`tab-history.txt`, `theme::HISTORY_KEPT` per tab) and applied in
  `apply_saved` from `Workspace::pending_history`. Redo is `file_ops::Redo` (moves/renames, or copies into one folder).
- Player: `bolt_core::player` (MFPlay on its own thread, drawing into a child window of the app's HWND, one at a
  time). The preview panel's `player_probe` canvas calls `player::place` each frame with the picture's device-pixel
  rectangle (clipped to the content mask), or `None` while a menu, dialog, palette or quick look could cover it: the
  child window always draws above GPUI's own drawing. `Workspace::playing` is the file; `sync_preview` stops it when
  the panel closes or shows another file. `RUSTY_FILES_PLAYER_MUTED` silences it: **set it in any test that plays media**.
  Controls (`player_controls`) read `player::status()` (atomics the player's timer fills) and post `seek_to`,
  `set_volume`, `toggle`; `Workspace::player_tick` redraws them every `theme::PLAYER_TICK` while playing.
- Archive passwords: `archive::compress_with` / `extract_with` pass `--passphrase` to `tar.exe` (visible to the
  user's other processes while it runs); `needs_password` reads the ZIP directory's encryption flag. The password
  boxes are `Dialog::ArchivePassword` / `NewPassword`; `open_dialog` masks the shared input for them.
- Columns 5 and 6 (`theme::COL_FIRST_READ`..) are read per file by `Workspace::load_props` (`details::extras`,
  only `theme::PROPS_TYPES`), into `Tab::props`; it runs when a listing finishes and when settings arrive.
- Copies show Windows' own progress window (`OpUi::System`): pause and the speed graph come with it.
- Tests: look at a menu's screenshot before clicking in it. A blind click once hit "Copy path" and put a path on
  the user's clipboard.
- Read columns: `details::extras` returns `details::EXTRAS` values per file (Dimensions, Authors, Title, Album,
  Length, Date taken, Camera), kept in `Tab::props`. Sorting by one is `SortKey::Extra(n)`: only `rebuild_view`
  passes the values (`Tab::sort_values`, `OrderView::build_with`); the folder loader sorts such a view by name and
  `OpMsg::Props` re-sorts. A new column also needs its place in the order list in `content.rs` (`for ix in [2, 0, ..]`).
- Pictures from subfolders: `Tab::deep` (View menu, `toggle_deep`); `load_dir` then uses `bolt_core::deep::collect`,
  entry names are paths below the folder, and `zip_blocks` refuses changes. `toggle_deep` calls `start_load`, not
  `refresh`, because `load` puts the folder's remembered view back.
- Old documents (.doc, .xls, .ppt, .rtf) are `rich::Kind::Filtered`: their IFilters are apartment-threaded, so
  `filter_text` runs through `on_single_thread`, and `Init` must ask for index attributes or no text comes back.
- PDF pages: `Workspace::preview_page`, `rich::load_page`; `sync_preview_rich` reloads when the page changes.
- `anywhere:words` in the palette is `content:` over the known folders (`theme::ANYWHERE_PREFIX`).
- Windows' own actions in the menus (Share, Add to Favourites, Pin to Start, Mount, Format) are shell verbs through
  `C::Verb` / `C::VerbOn`. **Do not click them in a test**: they change the user's Start menu, Home or drives.
- `BOLT_PERF_SCROLL=1` (with `BOLT_PERF_OUT`): scrolls the first folder of 1,000+ rows for 600 frames, records the
  frame gaps and exits.
- `BOLT_TEST_POSTED_POINTER=1` keeps posted (fake) pointer moves from being discarded as stale; tests only.

## Working rules

- Read the pinned GPUI and gpui-component source and examples before using an API.
- Do not add a dependency without checking it is needed, maintained and does not pull in a second `windows` version.
- `unsafe` only at Win32/COM boundaries, each block with a `// SAFETY:` comment.
- Report honestly: failing tests, unmeasured targets and skipped work are stated as such.
