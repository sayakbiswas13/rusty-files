# Performance record

Machine: Windows 11 Pro 10.0.26300, 16 logical cores, NVMe SSD (NTFS), RTX 4050 laptop GPU plus integrated graphics.
Not a git repository yet, so no commit hashes; entries are dated instead.

**No target below is claimed as met unless the row says so with a measured number.**

## 2026-12-23 — core listing (`cargo bench -p bolt-bench --bench listing`, release profile)

100,000 empty files in one temp folder, 15 runs, min / median / max:

| Measure | Result |
|---|---|
| First chunk enumerated | 1.55 / 1.91 / 3.09 ms |
| First 281 rows sorted and ready | 1.55 / 1.92 / 3.11 ms |
| Full enumeration | 37.99 / 49.90 / 75.40 ms |
| Sort by name | 2.05 / 2.68 / 4.34 ms |
| Sort by size | 2.05 / 2.73 / 4.33 ms |
| Memory | 8.7 MB (87 bytes per file) |

Caveat: NTFS returns names almost sorted and every size is 0, so the sort figures flatter the code.
A shuffled-name, mixed-size fixture is still to do. These are core numbers, not frame times.

## 2026-12-24 — app start and navigation (`scripts\measure-app.ps1`)

Profile `fast` (release settings without LTO, 16 codegen units) — **not** the final `release` profile.
Other builds were running on the machine during some runs, so the spread is wide. 8 runs, min / median / max:

| Target | Goal | Measured | Met? |
|---|---|---|---|
| Cold start to first frame (process start) | < 100 ms | 717 / 936 / 1,361 ms | **No** |
| 100k-file folder, first rows drawn (warm navigation) | < 50 ms | 4.9 / 7.3 / 11.2 ms | Yes on this run; re-measure on `release` |
| 100k-file folder, all rows drawn | (no target) | 40.5 / 61.1 / 70.1 ms | — |
| Open from hotkey while resident | < 33 ms | not measured yet (`scripts\measure-reopen.ps1`) | Unknown |
| Search across 1M files | < 50 ms | not measured yet (Phase 4) | Unknown |
| Scrolling at display refresh rate | — | not measured | Unknown |

Where cold start goes (median, ms since `main`): GPUI application object 37; Direct3D device and platform
start-up, before any app code runs, about 315 (mark 352); component library `init` (themes, fonts) about 250–480
(mark 839); window creation about 30–90; workspace build and first render about 1.
Almost all of it is inside the pinned GPUI and gpui-component, not in this app's code. Options, none done yet:
trim what `gpui_kit::init` sets up, start the process at sign-in so the hotkey path (already resident) is the
normal way in, or upstream fixes. The resident design means cold start is paid once per sign-in.

An earlier run of the full `release` build (before startup marks existed, 10 runs) measured process start to
first frame at 614 / 886 / 1,131 ms.

## 2026-12-24 (later) — final `release` build (fat LTO, `codegen-units = 1`)

Same machine. Build finished 01:38 local time; the installed copy of the app was running in the background
during the runs. The app measurements start their own process with `BOLT_PERF_OUT` set and a temporary settings
folder, so they do not touch real settings.

| Target | Goal | Measured (min / median / max) | Met? | How |
|---|---|---|---|---|
| Open from hotkey while resident | < 33 ms | 1.3 / 4.8 / 9.0 ms to the next frame (n=20) | **Yes** | `scripts\measure-reopen.ps1` |
| Same, started hidden with `--tray` | < 33 ms | 1.4 / 6.3 / 21.5 ms (n=20) | **Yes** | `scripts\measure-reopen.ps1 -Tray` |
| Cold start to first frame | < 100 ms | 474 / 495 / 507 ms from process start (n=10) | **No** | `scripts\measure-app.ps1` |
| 100k-file folder, first rows drawn (warm) | < 50 ms | 3.8 / 6.3 / 41.4 ms (n=10) | **Yes** | `scripts\measure-app.ps1` |
| 100k-file folder, all rows drawn | (none) | 32.1 / 34.7 / 41.5 ms | — | same |
| Search across 1M files | < 50 ms | per-query median 1.8 / 5.2 / 7.7 ms; worst single run 8.7 ms | **Yes, on synthetic names** | `cargo run --release -p bolt-index --example search_bench` |
| Scrolling at display refresh rate | — | not measured | Unknown | — |

Notes and limits of these numbers:

- **Hotkey reopen** times the path from the show request reaching the resident window to the next frame starting.
  The time Windows takes to deliver `WM_HOTKEY` after the key press is not included, and the real
  Win+Shift+E press was not exercised (another app holds that hotkey on this machine).
- **Cold start** is still about five times over target. Startup marks (median, ms since `main`): application
  object 39, Direct3D device and platform start 265, component library init 382, window created 411, first
  render 412. Nearly all of it is inside the pinned GPUI and gpui-component. The practical answer is the
  resident design: `scripts\install.ps1 -StartWithWindows` starts the app hidden at sign-in, after which opening
  it takes the reopen path above.
- **Search** is over 1,000,001 synthetic names held in memory, 16 threads, limit 100, 20 queries x 7 runs.
  Single-threaded: 31.6 ms for `"e"` (612k matches), 22.0 ms for a query with no matches. A real volume's name
  distribution, more than 1M entries, and slower machines are not measured. In the app, the palette shows the
  time of each search next to the result count.
- **Index building** on a real drive was not timed. Without the service the app walks the folders (the service's
  MFT path has only been tested against synthetic volume images; it has never run elevated on this machine).
- The 41 ms maximum for first rows is one run out of ten; the other nine were under 10 ms.

Not done or not verified, stated plainly: scrolling frame rate; a shuffled/mixed-size sort benchmark; drag and
drop, Recycle Bin delete and undo, real-clipboard paste, third-party context-menu entries and the Properties
dialog have not been exercised by an automated check (tests are kept out of the real clipboard and Recycle Bin);
light theme, Mica and 100–200 % scaling were not checked by eye; no screen-reader pass; how the animations
feel in motion (only still captures were checked).

## 2026-12-24 (evening) — re-measured after the search, preview, effects and multi-window work

Same machine, `release` profile (fat LTO, `codegen-units = 1`), build finished 15:30 local time. The installed copy
of the app was running in the background throughout. App measurements start their own process with
`BOLT_PERF_OUT`, a temporary settings folder and `RUSTY_FILES_INDEX_ROOTS` pointing at a small temp folder.

| Target | Goal | Measured (min / median / max) | Met? | How |
|---|---|---|---|---|
| Open from hotkey while resident | < 33 ms | 3.9 / 7.9 / 29.0 ms to the next frame (n=20) | **Yes** | `scripts\measure-reopen.ps1` |
| Same, started hidden with `--tray` | < 33 ms | 2.9 / 8.8 / 28.0 ms (n=20) | **Yes** | `scripts\measure-reopen.ps1 -Tray` |
| Cold start to first frame | < 100 ms | 460 / 493 / 522 ms and 455 / 467 / 520 ms from process start (two sets, n=10 each) | **No** | `scripts\measure-app.ps1` |
| 100k-file folder, first rows drawn (warm) | < 50 ms | 3.3 / 10.3 / 38.4 ms and 4.1 / 6.2 / 37.8 ms (two sets, n=10 each) | **Yes** | `scripts\measure-app.ps1` |
| 100k-file folder, all rows drawn | (none) | 48.6 / 70.7 / 104.7 ms and 47.8 / 67.5 / 74.7 ms | — | same |
| Search across 1M files | < 50 ms | per-query median 0.9 / 3.0 / 4.8 ms; worst single run 5.9 ms | **Yes, on synthetic names** | `cargo run --release -p bolt-index --example search_bench` |
| Scrolling at display refresh rate | — | not measured | Unknown | — |

Core listing (`cargo bench -p bolt-bench --bench listing`, 100,000 empty files, 15 runs): first chunk
1.34 / 1.69 / 3.41 ms; first 281 rows ready 1.34 / 1.70 / 3.43 ms; full enumeration 42.65 / 47.80 / 63.12 ms;
sort by name 1.84 / 2.21 / 3.03 ms; sort by size 1.78 / 2.20 / 4.06 ms; 8.7 MB (87 bytes per file).

What changed against the earlier release numbers, and what these numbers do not cover:

- **All rows drawn got slower**: median about 68–71 ms, against 34.7 ms before. It has no target, but it is a real
  change seen in both sets, and its cause has not been looked for. Full enumeration in the core benchmark is
  unchanged (47.8 ms), so the extra time is on the app side.
- **Hotkey reopen** is still inside the target, but the maximum rose from 9.0 ms to 29.0 ms (one or two slow runs
  out of twenty; medians 7.9 and 8.8 ms against 4.8 and 6.3 ms). Close to the 33 ms limit at the worst case.
- **Cold start** is unchanged and still about five times over target, for the reason given above (time inside the
  pinned GPUI and component library before any app code runs). Marks, median ms since `main`: application object 47,
  run callback 262, component library init 373, window created 406, first render 407.
- **Search** is no slower with the `key:value` filters in place. Single-threaded: 20.4 ms for `"e"`, 16.9 ms for a
  query with no matches. Queries that use filters were not benchmarked, nor was `content:` search (it reads files
  and has no target).
- Not measured: scrolling frame rate, the row cascade's effect on frame times, PDF/Office/media preview load
  times, the time to open a second window, and memory with several windows open (each builds its own index).

### Same evening, after the multi-monitor fixes (release rebuilt)

The way the resident window is shown changed (it no longer goes through `ShowWindow(SW_SHOW)`, see below), so
reopen was timed again on the new build, `scripts\measure-reopen.ps1`, n=20 each:

| Measure | min / median / max |
|---|---|
| Open while resident, to the next frame | 3.1 / 5.8 / 24.7 ms |
| Same, started hidden with `--tray` | 2.6 / 5.0 / 45.8 ms |

The `--tray` maximum of 45.8 ms is one run of twenty and is over the 33 ms target; the next slowest was under
33 ms. Which run it was (the very first appearance of the window, or a later one) was not recorded. So: met at
the median in both modes, **not met at the worst case when started hidden**. Cold start, folder opening and search
were not re-timed on this rebuild; nothing on those paths changed.

Second monitor (two 1920x1080 screens at 100 %, the second to the right), checked with a test copy:
moved there, hidden and shown again, the window stays where it was (before the fix the first show after a hide
threw it back to the middle of the screen, on either monitor); maximised there it stays maximised after hide and
show; a new window opens on the same screen as the window it came from; the right-click menu opens inside the
window there. Started hidden in the tray, the first appearance is now the designed size in the middle of the
screen (before: the size and position Windows picks by default). Not checked: screens with different scaling,
a screen to the left or above (negative coordinates), dragging a window across screens by hand, and unplugging
a screen while a window is on it.

### Same evening — why "all rows drawn" looked twice as slow

Looked into the 68–71 ms median above (34.7 ms in the first release measurement). Stage marks were added to the
app (`stage_read_ms`, `stage_order_ms`, `stage_arrived_ms` in the `BOLT_PERF_OUT` file) and a read-only probe,
`cargo run --release -p bolt-core --example list_probe -- <folder>`, times the folder read on its own.

| Stage, 100k-file folder | Measured |
|---|---|
| Reading the folder, inside the app | about 48–65 ms median, set to set (`fast` profile, 8 runs a set) |
| Reading the folder, on its own (probe, 15 back-to-back runs) | 39.2 / 40.3 / 42.2 ms; 32.4 / 35.1 / 41.7 ms in an earlier set |
| Building the sorted order | 2.3–4.5 ms |
| Rows arriving on the UI thread to the next frame | under 1 ms |

Findings:

- **Drawing is not the cost.** Nearly all of "all rows drawn" is the time Windows takes to hand over 100,000
  directory entries. Nothing added to the app since the first measurement sits in the drawing path.
- **The doubling did not reproduce.** The same release build that gave 68–71 ms earlier in the evening gave
  47.4 / 52.2 / 55.3, 48.2 / 50.6 / 62.4 and 47.1 / 51.4 / 54.9 ms (three sets of 10) two hours later. The figure
  moves with what else the machine is doing; a single set of ten is not enough to call a change.
- **One read inside the app is slower than the probe's** (about 50 ms against 40 ms). Re-reading the same folder
  several times in a row inside the app came down to 42–46 ms, so most of the gap is a thread starting from
  idle, not app code.
- Saving the session and recent folders and registering the folder with Windows used to start at the moment of
  navigation. With them switched off, the `fast` build read the folder 5–9 ms faster in three interleaved pairs,
  so they now run after the folder has arrived (`Workspace::settle`). **On the release build this made no
  measurable difference**: new build 48.8 / 52.8 / 131.4, 47.5 / 52.0 / 54.4, 45.9 / 51.1 / 55.8 ms against the
  old build's figures above, interleaved. The 131.4 ms is one run of thirty.

Current honest figure for all rows of a 100k-file folder: **about 51–53 ms median** on the release build. The
34.7 ms of the first measurement has not been seen again; the fixture folder, the machine's load and the amount
of work the app does at start all differ from then, and which of those accounts for it is not known.

## 2026-12-24 (night) — theme audit, by eye

Test copy at 100 % scaling, 1196x768. Light, OLED black, Midnight, Forest, Rose and Graphite were looked at on the
list with a right-click menu open and on Home; Light also on Settings, the palette, the rename dialog and the
preview panel. Found and fixed: the Settings sheet was taller than the default window and was cut off top and
bottom (it now stays inside the window and scrolls); the palette's hint line was too faint to read on Light;
a preview picture the colour of the panel had no visible edge. Not looked at: the Recycle Bin page, grid and
column views, dual pane and toasts in themes other than the default; 150-200 % scaling (that needs the display
setting changed, which a test does not do); measured contrast ratios (judged by eye only).

### 2026-12-25, version 0.1.9 (release build, path-remapped, same machine)

`scripts\measure-app.ps1 -Folder C:\Windows\System32` (5,017 items), n=10, and the new scrolling run
(`BOLT_PERF_SCROLL=1`: 600 frames, three rows further each frame, on the same folder; display at 144 Hz), three runs:

| Target | Goal | Measured (min / median / max) | Met? |
|---|---|---|---|
| Cold start to first frame | < 100 ms | 511 / 546 / 625 ms from process start | **No** |
| Warm navigation, first rows drawn | < 50 ms | 1.4 / 5.1 / 7.9 ms (5,017 items, not the 100k fixture) | Yes for this folder |
| Scrolling at display refresh rate | 6.94 ms per frame at 144 Hz | frame gap median 6.93–6.95 ms, p99 7.55–7.93 ms, max 7.79–8.71 ms; no frame over 1.5x the median in 1,800 frames | **Yes, for the details list on this folder** |

- **Scrolling** is measured for the first time. The run moves the list by itself in the details view of a 5,017-item
  folder with icons by type; grid views, thumbnails loading and a 100k-item folder were not run.
- **Cold start** is not better: the marks (median ms since `main`) are application object 43, run callback 282,
  component library init 406, window created 439, first render 440. As before, the time is inside the pinned GPUI
  and component library before any app code runs. It was about 455–495 ms in earlier sets; whether the extra
  50 ms is this build or the machine's load was not looked into.
- Not re-run: the 100k-folder benchmark, search, and hide/reopen.
