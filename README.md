<p align="center">
  <img src="docs/images/banner.png" alt="Rusty Files: the fast, native file explorer for Windows 11">
</p>

<p align="center">
  <a href="https://github.com/sayakbiswas13/rusty-files/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/sayakbiswas13/rusty-files?style=for-the-badge&color=3B82F6&label=release"></a>
  <a href="https://github.com/sayakbiswas13/rusty-files/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/sayakbiswas13/rusty-files/total?style=for-the-badge&color=3B82F6"></a>
  <img alt="Windows 11" src="https://img.shields.io/badge/Windows-11-3B82F6?style=for-the-badge">
  <img alt="Written in Rust" src="https://img.shields.io/badge/Rust-1.100-3B82F6?style=for-the-badge&logo=rust&logoColor=white">
  <a href="LICENSE"><img alt="MIT licence" src="https://img.shields.io/badge/licence-MIT-3B82F6?style=for-the-badge"></a>
</p>

<p align="center">
  <a href="#download-and-install"><b>Download</b></a> ·
  <a href="#what-it-does"><b>Features</b></a> ·
  <a href="#speed"><b>Speed</b></a> ·
  <a href="#screenshots"><b>Screenshots</b></a> ·
  <a href="#build-from-source"><b>Build</b></a> ·
  <a href="CONTRIBUTING.md"><b>Contribute</b></a>
</p>

# Rusty Files

A file explorer for Windows 11, written in Rust. It opens in a few milliseconds from a hotkey, shows the first
rows of a 100,000-file folder almost at once, and searches a million file names as you type.

It is a normal native program: the interface is drawn on the GPU with [GPUI](https://www.gpui.rs/)
(Direct3D 11 and DirectWrite). No Electron, no web view, no telemetry, no admin rights.

<p align="center">
  <img src="docs/images/demo.gif" width="820" alt="Moving through a folder, opening the icon grid and preview panel, searching, and the right-click menu">
</p>

## Download and install

Needs Windows 11 (64-bit).

1. Download `rusty-files-windows-x64.zip` from the
   [latest release](https://github.com/sayakbiswas13/rusty-files/releases/latest).
2. Unzip it anywhere.
3. Double-click **Install.cmd**. It copies the app to your user profile and adds a Start menu shortcut.
   No administrator rights are needed.
4. Open **Rusty Files** from the Start menu.

The download is not code-signed, so Windows SmartScreen may warn about an unknown publisher the first time:
choose **More info**, then **Run anyway**, or build from source below if you would rather not.

To make it your file manager (folders, Win+E and "Show in folder" open Rusty Files instead of Explorer), run
**Install as default file manager.cmd** from the same folder. **Uninstall.cmd** undoes everything and gives
folders back to File Explorer. Your settings are kept unless you delete `%APPDATA%\Rusty Files`.

You can also just run `rusty-files.exe` from the unzipped folder without installing.

> **Status: early, pre-release.** It is built and used daily on one PC (Windows 11 build 26300, two monitors).
> Expect rough edges. See [What is not done](#what-is-not-done).

## What it does

![Six highlights: tabs and dual pane, search as you type, safe by default, four views, preview, keyboard first](docs/images/features.png)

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

![3.1 ms to reopen from the hotkey, 4.1 ms to the first rows of a 100,000-file folder, 0.9 ms to search 1,000,000 names](docs/images/speed.png)

Measured on one machine with a release build; the method and every number are in [docs/perf.md](docs/perf.md).

| Goal | Target | Measured (median) |
|---|---|---|
| Reopen from the hotkey while resident | < 33 ms | 3.1 ms |
| First rows of a 100,000-file folder | < 50 ms | 4.1 ms |
| Search across 1,000,000 file names | < 50 ms per keystroke | 0.9 ms |
| Cold start to first frame | < 100 ms | 455 ms (**target missed**) |
| Scrolling at the display refresh rate | | not measured |

## Screenshots

| Details list | Icon grid |
|---|---|
| ![Details list](docs/images/list.png) | ![Icon grid with thumbnails](docs/images/grid.png) |
| **Preview panel** | **Search and commands (Ctrl+K)** |
| ![Preview panel](docs/images/preview.png) | ![Command palette](docs/images/palette.png) |
| **Right-click menu** | **Dual pane** |
| ![Right-click menu](docs/images/menu.png) | ![Dual pane](docs/images/dual.png) |
| **Settings** | **Light theme** |
| ![Settings](docs/images/settings.png) | ![Light theme](docs/images/light.png) |

<sub>Real captures of the running app, in a demo folder of made-up files.</sub>

## Build from source

Requirements: [Rust](https://rustup.rs/) (the pinned toolchain installs itself from `rust-toolchain.toml`), the
Visual Studio C++ build tools, and the Windows SDK (release builds run its `fxc.exe`).

```powershell
git clone https://github.com/sayakbiswas13/rusty-files
cd rusty-files
cargo build --release -p bolt-app
```

The first build takes several minutes. If linking fails with `LNK1104`, the build folder's path is too long:
set `CARGO_TARGET_DIR` to a short path such as `C:\rf-target` and build again. `scripts\install.ps1` installs
the copy you built (it looks in `%USERPROFILE%\.bolt-target\release`, or pass `-Source <path to rusty-files.exe>`).

## What is not done

- Cold start is about 455 ms; the goal is under 100 ms.
- The optional elevated index service (`bolt-service`, which reads the NTFS file table for instant indexing) has
  never been installed or run end to end. Without it the index is built by a normal scan.
- Not tested at 150–200% display scaling or on mixed-DPI monitors.
- Shortcuts that use Ctrl, Shift or Alt are bound but were not pressed by the automated tests.
- Missing compared with Explorer: a photo collection across the whole PC, Send to and BitLocker as direct menu
  entries (they are under More options), and content search without waiting (there is no content index).
  See [docs/explorer-parity.md](docs/explorer-parity.md).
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
