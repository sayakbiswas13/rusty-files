# Rusty Files vs Windows 11 File Explorer

Audit of 2026-12-24, taken from the code. **Yes** = works, **Partial** = there but incomplete, **No** = missing.
"Not checked" in the notes means the code exists but I have not seen it work on screen.

## 1. Window, tabs and layout

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Tabs (Ctrl+T, Ctrl+W, Ctrl+Tab) | Yes | |
| Middle-click a tab to close it | Yes | |
| Drag tabs to reorder / tear off into a new window | Yes | drag a tab onto another to reorder; drop it on the window's body (or right-click: Move to new window) to give it its own window. The moved tab's back/forward history is not carried over; dropping outside the window does nothing |
| Multiple windows (Ctrl+N, Open in new window) | Yes | Ctrl+N, the palette, and Open in new window on folders and sidebar places. The first window stays resident (hides to the tray); the others close. Extra windows are not restored at next start. All windows share one search index, and settings, pinned folders and recent folders changed in one show in the others at once (which panels are open stays per window) |
| Reopen closed tab (Ctrl+Shift+T) | Yes | new; not checked on screen |
| Duplicate tab | Yes | Ctrl+Shift+D; new, not checked on screen |
| Several windows (Ctrl+N) | Yes | see Multiple windows above |
| Navigation pane (sidebar), show/hide | Yes | Ctrl+B |
| Details pane / Preview pane (Alt+P) | Yes | one combined preview panel |
| Status bar (item count, selection size) | Yes | |
| Full screen (F11) | Yes | new; not checked on screen |
| Dark / light following Windows | Yes | plus 6 extra themes |
| Compact view (tighter rows) | Yes | Settings: Compact rows (24 px instead of 32) in the list and column views |
| Mica backdrop | Partial | not checked on screen |

## 2. Navigation

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Back / Forward / Up (Alt+Left, Alt+Right, Alt+Up, Backspace) | Yes | |
| Back/forward history dropdown | Yes | right-click Back or Forward |
| Mouse back / forward buttons | Yes | new; not checked with a real mouse |
| Clickable path bar (breadcrumbs) | Yes | |
| Breadcrumb dropdown to jump to sibling folders | Yes | click the arrow between two folders; right-click a folder for its menu |
| Type a path (Ctrl+L, Alt+D, F4) | Yes | |
| Path autocomplete while typing | Yes | folders under the path bar; Up/Down choose, Tab completes and goes a level deeper |
| Environment variables / shell: paths in the path bar | Yes | %VAR%, ~ and shell: names (seen: shell:Fonts) |
| Refresh (F5, Ctrl+R) | Yes | |
| Home page with Recent and Favourites | Yes | sidebar Home: drives with free space, pinned, recent |
| This PC view (drives as tiles) | Yes | on the Home page |
| Network locations browsing | Partial | sidebar > Network lists nearby computers and connected or remembered shares in a menu; a computer (or `\\name` typed in the path bar) lists its shared folders. The lookup can take half a minute; on the test machine it found nothing, so the menu itself was not seen |
| Recycle Bin as a folder | Yes | sidebar Recycle Bin: list, restore, delete permanently and empty (both ask first); click a heading to sort, the filter box filters by name. Sorting and filtering not seen with items in the bin |
| Gallery | Partial | View > Gallery: every item at one large size with picture thumbnails. View > Pictures from subfolders gathers every picture under the folder into one gallery, newest first (seen on screen); that view is read-only, shows at most 20,000 pictures and does not update by itself. Not Explorer's photo collection across the whole PC, and no month headings |
| Open folder from another app (default file manager) | Yes | |
| "Show in folder" selects the file | Yes | new today |
| Win+E | Yes | while the app is running |

## 3. Views and layout of files

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Details (list) view | Yes | |
| Icons (grid) with thumbnails | Yes | one size |
| Extra large / large / medium / small icons, Ctrl+wheel to change | Partial | six sizes with Ctrl+Plus / Ctrl+Minus / Ctrl+0 or Ctrl+wheel; not checked on screen |
| List, Tiles, Content views | Yes | folder menu > View, the palette, Ctrl+Shift+5/7/8 (shortcuts not pressed in tests). Seen on screen with keyboard moves and box selection. List fills rows left to right, not columns top to bottom as Explorer does |
| Sort by name / date / type / size, ascending / descending | Yes | click a header |
| Group by | Yes | Name, Date modified, Type, Size; details list only; remembered per folder |
| Choose columns / more columns (author, dimensions…) | Yes | right-click the list header: Date modified, Type, Size, Date created, Attributes, and seven read from each file in the background (never from cloud placeholders): Dimensions, Authors, Title, Album, Length, Date taken, Camera. Click a header to sort by it, files without a value last (Length, Date taken, Camera and sorting by Camera seen on screen). Explorer has many more properties |
| Resize columns, auto-size (Ctrl+Plus) | Yes | drag a column's left edge; double-click it to fit the contents; Ctrl+Plus in the details list (or Fit all columns in the palette) fits every column. Widths are estimated from text length over the first 5,000 rows; saved |
| Show / hide hidden items | Yes | Ctrl+H |
| Show / hide file name extensions | Yes | Settings; not checked on screen |
| Item check boxes | Yes | Settings: a box on each row of the details list adds or removes that item. Seen on screen. Not in the grid or columns views |
| Per-folder view memory | Yes | view and sort are remembered per folder; not checked across a restart |
| Folders first | Yes | |
| Empty space on the right of the list to click or right-click | Yes | new |

## 4. Selecting

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Click, Ctrl+click, Shift+click | Yes | |
| Arrow keys, Shift+arrows, Home/End, PageUp/PageDown | Yes | |
| Ctrl+A select all | Yes | |
| Select none / Invert selection | Yes | Ctrl+Shift+A / Ctrl+I; new |
| Drag a box to select (rubber band) | Yes | list and grid, starting on empty space; the list scrolls while the pointer rests near its top or bottom edge |
| Type letters to jump to a file | Yes | |
| Ctrl+Space toggle, Ctrl+arrows move focus only | Yes | both bound; not pressed in a test (the harness cannot press Ctrl) |

## 5. File operations

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Open (Enter, double-click) | Yes | |
| Open with… | Yes | item menu > Open with…: Windows' own chooser. The entry was not clicked in a test (it opens a system dialog) |
| Cut / Copy / Paste (Ctrl+X/C/V) | Yes | real clipboard not checked end to end |
| Paste shortcut | Yes | folder menu: a .lnk for each clipboard item, never replacing a file. The making of the shortcut is unit-tested; the menu entry was not clicked (it needs files on the real clipboard) |
| Copy as path (Ctrl+Shift+C) | Yes | new |
| Rename (F2), Tab to rename the next file | Yes | seen: Tab kept the new name and opened the next item's rename box |
| Rename several files at once | Yes | select several, F2: Name (1), Name (2)… |
| Delete to Recycle Bin (Del, Ctrl+D) | Yes | |
| Permanent delete with confirmation (Shift+Del) | Yes | |
| Undo (Ctrl+Z) | Yes | not for deletions |
| Redo (Ctrl+Y) | Partial | moves, renames and copies; not pressed in a test |
| New folder (Ctrl+Shift+N) | Yes | |
| New file (text document, etc.) | Yes | Ctrl+Alt+N, any name you type; new |
| Create shortcut | Yes | item menu: a .lnk beside the item, never replacing a file. Seen: made in a temp folder |
| Drag and drop inside the app, Ctrl to copy | Yes | not checked on screen |
| Drag out to / in from other apps | Partial | in: yes; out: not checked |
| Progress window with pause, cancel, speed | Yes | copies and moves run through `IFileOperation` with Windows' own progress window, which has pause, cancel and the speed graph. Seen by its title during a 10 GB copy in a temp folder; its pause button was not pressed in a test |
| Conflict dialog (replace / skip / keep both) | Yes | Windows' own dialog |
| Compress to ZIP / 7z / TAR, Extract all | Yes | ZIP, 7z, TAR, TAR.GZ out; ZIP, TAR, GZ, 7z in, always into a new folder. Compress to > ZIP with password makes an AES-256 ZIP; extracting a protected ZIP asks for the password (both seen on screen, wrong password included). Opening a file inside a protected ZIP asks for the password and keeps it until the app closes (the prompt and a wrong password seen on screen; the right one is covered by a test, not opened on screen) |
| Browse inside a ZIP like a folder | Yes | a .zip opens like a folder (read-only): browse, open a file (a copy is unpacked to the temp folder), Extract the selection or everything into a new folder beside it. Seen on screen. No copy, drag-out or editing inside; other archive types still only extract |
| Properties (Alt+Enter) | Yes | |
| Share, Send to | Partial | item menu > Share opens Windows' share window (entry seen, not clicked in a test). Send to: through "More options" |
| Pin to Quick access / sidebar | Yes | |
| Pin to Start, Add to Favourites | Yes | item menu: Add to Favourites for a file; Pin to Quick access and Pin to Start for a folder. They run Windows' own verbs (entries seen, not clicked in a test: they change the user's Start menu and Home) |
| Open in Terminal | Yes | folder menu and Ctrl+`; also Open in VS Code |
| Set as desktop background, Rotate, Print | Partial | item menu > Print and picture tools. Rotate right seen on a test picture; Print and Set as desktop background not clicked in a test |
| Mount / eject ISO, eject USB, format, BitLocker | Partial | item menu > Mount for .iso/.img/.vhd/.vhdx; sidebar drive menu > Eject (removable, disc) and Format… (opens Windows' Format window). None tried in a test. BitLocker: through "More options" |
| Map network drive | Partial | palette: Map network drive / Disconnect network drive open Windows' own windows; a network drive's sidebar menu has Disconnect. Not opened in a test |
| OneDrive status icons, Free up space / Always keep | Partial | cloud icon; actions through "More options" |

## 6. Context menu

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Modern short menu with icon strip | Yes | own design |
| Entries from other apps (7-Zip, VS Code…) | Yes | under "More options", with icons |
| Menu for the folder background | Yes | now includes other apps' folder entries |
| Shift+right-click extended entries | Yes | |
| Menu key / Shift+F10 | Yes | menu opens mid-window; not checked on screen |
| "New >" submenu with file templates | Yes | folder menu > New: Folder, text, Markdown, JSON, CSV, HTML, Python, PowerShell (empty files). No Office documents. Seen: a Markdown file made |
| "Sort by / Group by / View" in the background menu | Yes | Group by seen on screen; Sort by and View submenus open the same way |

## 7. Search

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Search this folder (Ctrl+F, Ctrl+E, F3) | Yes | filters the folder by name; `*` and `?` wildcards match whole names (`*.txt`) |
| Search everywhere | Yes | Ctrl+K, instant index |
| Search file contents | Partial | Ctrl+K, then `content:words`: text files, Word/PowerPoint/Excel/OpenDocument files and PDFs (through Windows' own PDF text filter) in the current folder and its subfolders, with the matching line (seen on screen for .txt, .docx and .pdf). `anywhere:words` looks through Documents, Desktop, Downloads, Pictures, Music and Videos instead (seen running; old .doc/.xls/.ppt/.rtf are read too). Not scanned PDFs, not other folders of the drive, no index, so a large folder takes a while |
| Filters: kind:, date:, size: | Yes | in Ctrl+K: `ext:pdf,docx`, `kind:folder`/`kind:file`, `size:>10mb`/`size:<1kb`, `date:today/week/month/year`; no date ranges or exact dates |
| Search history, saved searches | Yes | recent searches are offered when the palette opens; "Save this search" at the end of the results keeps one (shown first, with a star). Seen with seeded lists; the save entry itself was not clicked in a test |

## 8. Preview and details

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Image and text preview | Yes | |
| PDF, Office, video, audio preview | Partial | PDF: any page drawn by Windows' own reader, with previous/next buttons (seen on a 3-page PDF). Word, PowerPoint, Excel, OpenDocument: text only. Old .doc/.xls/.ppt and .rtf: text through Windows' search filter (seen on an .rtf; the others not tried). Video and audio: the system's frame or cover, length and frame size, and Play (preview panel button or item menu), which plays the video inside the preview panel itself through Windows' Media Foundation (an MP4 seen playing there); a click on the picture pauses, Stop or selecting another file ends it, and the picture hides while a menu or dialog is open. Under the picture: pause, a seek bar with times, and a volume bar (press or drag; pause, seek and volume seen working on an MP4). Audio plays with the same controls and no picture (a WAV seen playing, muted). Formats without a Windows decoder do not play. |
| Edit details (tags, title, rating) | Partial | item menu > Edit details: title, tags, comment, star rating, written into the file by Windows' property system (JPEG, TIFF, MP3, MP4, modern Office files…). Tags seen on screen on a test JPEG; other types and fields only through the same code path. Not shown in the preview panel |
| Thumbnails for pictures | Yes | videos and PDFs: no |

## 9. Settings (Folder Options)

| Explorer feature | Rusty Files | Notes |
|---|---|---|
| Open to Home / This PC / a folder | Yes | Settings: last tabs, Home, or the user folder (Home start seen with the default settings; the user-folder choice not exercised) |
| Single- or double-click to open | Yes | Settings: Open items with one click; not clicked through in a test |
| Show full path in title bar | Yes | Settings: the window title (taskbar, Alt+Tab) is the full path; otherwise the folder name. Not looked at on the taskbar |
| Launch folder windows in a separate process | No | n/a |
| Restore previous windows at sign-in | Yes | tabs |
| Clear history | Yes | Settings: Clear recent folders also clears searches and every tab's back/forward history; that history is now kept between runs (seen: Back works after a restart) |

## 10. Keyboard shortcuts

Working: Ctrl+T, Ctrl+W, Ctrl+Tab, Ctrl+Shift+Tab, Alt+Left/Right/Up, Backspace, F5, Ctrl+R, Ctrl+L, Alt+D, Ctrl+F,
Ctrl+A, Ctrl+C/X/V, Ctrl+Z, Del, Shift+Del, F2, Enter, Ctrl+Shift+N, Alt+P, arrows with Shift, Home/End,
PageUp/PageDown, Esc, Ctrl+Shift+2 / 6 (grid / details), Win+E.

Added on 2026-12-24 (bound in code; only the menu entries were checked on screen): F4, Ctrl+E, F3, Ctrl+D,
Alt+Enter, F11, Ctrl+Shift+T, Ctrl+Shift+D, Ctrl+Shift+C, Ctrl+I, Ctrl+Shift+A, Ctrl+Alt+N, Ctrl+`, Shift+F10,
Ctrl+1…9 (tab by number), mouse back/forward.

Added later on 2026-12-24: Ctrl+N, Ctrl+Y / Ctrl+Shift+Z (redo), Ctrl+Space (toggle the focused item), Ctrl+Plus
(fit all columns in the details list), Ctrl+Up / Down / Home / End (move the focus ring without changing the
selection), F6 (file list, other pane in dual pane, path bar, filter box, round again). Of these only F6 was
pressed in a test; the test harness cannot press Ctrl combinations.

Still missing: Ctrl+Shift+E (expand tree), Num * / + / - (tree) — there is no folder tree to act on;
Ctrl+Left / Right in the grid; Tab does not move between regions (F6 does).

Sidebar from the keyboard (added 2026-12-24): F6 reaches it after the filter box; Up / Down / Home / End move
along the entries, Enter or Space opens one, Esc returns to the files. Checked on screen with F6, Down and Enter.
A long sidebar does not scroll to keep the focused entry in view.

Settings added 2026-12-24: what opens when the app starts (last tabs, Home, or the user folder), what a new tab
opens (Home by default, or the current folder), keep running in the tray when closed (off: closing quits), and
show or hide the status bar. Seen on screen: a new tab opening Home and the options in the sheet. Not exercised:
quitting on close, hiding the status bar, starting on the user folder.

## 11. What Rusty Files already has that Explorer does not

1. Dual pane (Ctrl+Shift+S, F6 to move between panes)
2. Miller columns view
3. Command palette (Ctrl+K) for folders, files and actions
4. Instant search over the whole drive from an in-memory index
5. Quick look with Space
6. Folder sizes in the Size column
7. Stays resident in the tray and reopens in a few milliseconds
8. Eight themes including pure-black OLED
9. Type-to-filter the current folder
10. Highlights that glide; revealed files blink

## 12. New features to add (beyond Explorer)

Numbered by the order I intend to build them. Items 1–7 are done (2026-12-24); the rest are not started.

Also added on 2026-12-24, beyond the numbered list (each compiled and, where noted, seen on screen in a test copy):

- Copy SHA-256 of a file (menu; hash checked by a test).
- Select by name pattern, `*.png` style (Ctrl+Shift+X).
- Duplicate (Ctrl+Alt+D) and "New folder with selection".
- Copy name; Copy / Move to the other pane in dual pane.
- Tab menu: duplicate, close others, close to the right, reopen closed (seen on screen).
- Middle-click a folder or sidebar item to open it in a new tab.
- Recent section in the sidebar (seen on screen).
- Path-bar arrows list the folders inside each segment (seen on screen).
- Grid icon sizes: Ctrl+Plus, Ctrl+Minus, Ctrl+0.

1. Copy path / copy name (Ctrl+Shift+C, menu)
2. Open Terminal here and Open in VS Code as first-class menu entries (when installed)
3. Invert selection and Select none
4. New file from the menu (text, Markdown, or any name you type)
5. Reopen closed tab (Ctrl+Shift+T) and Duplicate tab
6. Jump to tab by number (Ctrl+1…9)
7. Full screen (F11)
8. Duplicate file in place ("name - copy")
9. Batch rename with live preview (find/replace, numbering, case)
10. Select by pattern (`*.png`, regular expression)
11. File checksums (SHA-256, MD5) in the preview panel, with copy and compare
12. Colour labels and tags for files and folders, filterable
13. Recent folders and Recent files lists in the palette and the sidebar
14. Saved workspaces: named sets of tabs you can reopen
15. Breadcrumb dropdowns to jump to sibling folders
16. Built-in ZIP: compress, extract here, and browse inside archives
17. Size bars: each folder's share of its parent drawn behind the Size column
18. Git status badges (modified, new, ignored) and branch name in the status bar
19. Quick filter chips: Images, Documents, Video, Audio, Code, Archives
20. Operation queue with pause, speed and time left; undo history panel with redo
21. Paste clipboard text or image straight into a new file
22. Copy to / Move to the other pane (F5 / F6 style) in dual-pane mode
23. Per-folder view memory (view, sort, columns)
24. Shelf: a drop stack to collect files from several folders, then move them together
25. Flat view: show everything under a folder as one list
26. Duplicate-file finder and empty-folder finder
27. Resizable and choosable columns; group by
28. PDF, video and audio preview; Markdown and code preview with syntax colours
