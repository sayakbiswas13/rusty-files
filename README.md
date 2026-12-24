# Rusty Files

A fast, native file explorer for Windows 11, written in Rust. No Electron, no webview: the interface is drawn on
the GPU with [GPUI](https://www.gpui.rs/) (Direct3D 11 and DirectWrite).

![Rusty Files showing a folder in the details view](docs/screenshot.png)

> **Status: early.** It is usable day to day on the author's machine, but it is a first implementation. Read
> [What is not done](#what-is-not-done) before you make it your default file manager.

## What it does

- **Tabs, several windows, dual pane.** Drag a tab to reorder it or pull it out into its own window.
- **Four views:** details list, icon grid with thumbnails, Miller columns, and a Home page with drives and free space.
- **Command palette (Ctrl+K):** jump to folders, search file names across the drive, run actions. Filters such as
  `ext:pdf`, `size:>10mb`, `date:today`, and `content:words` to search inside text files.
- **Safe file operations** through Windows' own `IFileOperation`: delete goes to the Recycle Bin, permanent delete
  always asks, nothing is overwritten silently, and moves, renames and copies can be undone.
- **A themed right-click menu** with other apps' entries under "More options", plus extras: copy path, copy
  SHA-256, compress to ZIP, extract, open in Terminal or VS Code, group into a folder.
- **Preview panel and quick preview (Space):** pictures, text, PDF first page, Office text.
- **Recycle Bin page**, pinned folders, recent folders, per-folder view and sort memory.
- **Stays resident in the tray** and reopens from a hotkey; can take over Win+E and "Show in folder" from browsers.
- **Eight themes** (dark, light, OLED black and more) that can follow Windows, with Mica where supported.
- **Keyboard first:** every region is reachable with F6, and most Explorer shortcuts work.

The feature-by-feature comparison with Windows File Explorer is in [docs/explorer-parity.md](docs/explorer-parity.md).

## Speed

Measured on one machine with a release build; the method and every number are in [docs/perf.md](docs/perf.md).

| Goal | Target | Measured (median) |
|---|---|---|
| Reopen from the hotkey while resident | < 33 ms | 3.1 ms |
| First rows of a 100,000-file folder | < 50 ms | 4.1 ms |
| Search across 1,000,000 file names | < 50 ms per keystroke | 0.9 ms |
| Cold start to first frame | < 100 ms | 455 ms (**target missed**) |
| Scrolling at the display refresh rate | | not measured |

## Install

There are no prebuilt downloads yet. Build it yourself:

Requirements: Windows 11, [Rust](https://rustup.rs/) (the pinned toolchain installs itself from
`rust-toolchain.toml`), the Visual Studio C++ build tools, and the Windows SDK (release builds run its `fxc.exe`).

```powershell
git clone https://github.com/sayakbiswas13/rusty-files
cd rusty-files
cargo build --release -p bolt-app
```

The first build takes several minutes. If linking fails with `LNK1104`, the build folder's path is too long:
set `CARGO_TARGET_DIR` to a short path such as `C:\rf-target` and build again.

Run it once without installing:

```powershell
cargo run --release -p bolt-app
```

Install it for your user account (no administrator rights needed):

```powershell
scripts\install.ps1
```

Options: `-StartWithWindows` starts it in the tray at sign-in, and `-DefaultFileManager` makes folders, Win+E and
"Show in folder" open Rusty Files instead of Explorer. Both are per-user registry settings, and
`scripts\uninstall.ps1` undoes everything the installer did.

## What is not done

- Cold start is about 455 ms; the goal is under 100 ms.
- The optional elevated index service (`bolt-service`, which reads the NTFS file table for instant indexing) has
  never been installed or run end to end. Without it the index is built by a normal scan.
- Not tested at 150–200% display scaling or on mixed-DPI monitors.
- Shortcuts that use Ctrl, Shift or Alt are bound but were not pressed by the automated tests.
- Missing compared with Explorer: gallery, tiles and content views, item check boxes, browsing inside a ZIP,
  mapping network drives, editing file details. See [docs/explorer-parity.md](docs/explorer-parity.md).
- Windows 11 only. Replacing Win+E relies on behaviour found by experiment on one Windows build.

## Project layout

Crates keep the original codename, `bolt`.

| Crate | What it holds |
|---|---|
| `bolt-core` | Listing, sorting, file operations, watching, settings. No UI dependency. |
| `bolt-index` | File-name index (NTFS file table and change journal) and search. |
| `bolt-service` | Small, read-only Windows service for index access. The only part that is ever elevated. |
| `bolt-app` | The GPUI interface, tray and hotkeys. Never elevated. |
| `bolt-bench` | Benchmarks and the test-folder generator. |

## Contributing

Issues and pull requests are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first. Report security
problems privately as described in [SECURITY.md](SECURITY.md).

## Licence

[MIT](LICENSE)
