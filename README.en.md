<h1 align="center">
  <img src="docs/images/cabin-banner.svg" width="100%" alt="Cabin · File manager for Windows" />
</h1>

<div align="center">

**Use tabs on Windows 10 or bring back the classic ribbon on Windows 11.**

Cabin is a Windows file manager built with Rust and WinUI 3. It supports system context menus and installed Shell extensions.

**[Download Cabin](https://github.com/YanQuan-dozzy/cabin/releases/latest)** &nbsp;·&nbsp; [Quick start](#quick-start) &nbsp;·&nbsp; [User guide](docs/guide.en.md) &nbsp;·&nbsp; [Build from source](#build-from-source) &nbsp;·&nbsp; [简体中文](README.md)

[![GitHub Release](https://img.shields.io/github/v/release/YanQuan-dozzy/cabin?label=release&color=1669C1)](https://github.com/YanQuan-dozzy/cabin/releases)
[![CI](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml/badge.svg?branch=main)](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml)
[![Rust 1.95+](https://img.shields.io/badge/Rust-1.95%2B-B9501F?logo=rust&logoColor=white)](Cargo.toml)
[![MIT License](https://img.shields.io/badge/license-MIT-197565)](LICENSE)

</div>

![Cabin in the Windows 11 style showing project files with tabs, the command bar, and large icons](docs/images/cabin-win11.png)

<p align="center"><sub>Windows 11 style · Tabs, command bar, and large icons</sub></p>

<details>
<summary><strong>See the same folder in the Windows 10 style</strong> · Classic ribbon and Details view</summary>

![Cabin in the Windows 10 style showing the same files in Details view with the ribbon expanded](docs/images/cabin-win10.png)

Both examples show Cabin on Windows 10 with different visual styles. [Screenshot notes in Chinese](docs/images/README.md)

</details>

## Quick start

The portable build runs on **x64 PCs with Windows 10 22H2 (build 19045) or Windows 11**. It includes the runtime, so you can use Cabin without installing Rust.

1. Open the [latest release](https://github.com/YanQuan-dozzy/cabin/releases/latest). Under **Assets**, choose the portable archive ending in `-win-x64.zip`.
2. Extract the entire archive and double-click `cabin.exe`. Keep the DLLs, `resources.pri`, and language folders beside it.
3. In **Settings → Visual style**, choose **Follow system**, **Windows 11**, or **Windows 10**. Open Settings from the **…** menu on the Windows 11 command bar or the settings button on the Windows 10 title bar.

<details>
<summary><strong>Install with MSIX</strong> · Certificate and installation instructions</summary>

Download the `.msix` and matching `.cer` from the [same release](https://github.com/YanQuan-dozzy/cabin/releases/latest). The package uses a self-signed development certificate. Check the source and published checksums before deciding whether to trust it, then follow the installation steps on the release page. The portable ZIP requires no certificate import.

</details>

## Search examples

Press <kbd>Ctrl</kbd> + <kbd>F</kbd> to search. In a folder, the default scope is **that folder and its subfolders**. From Home, Cabin searches **all drives**. Separate conditions with spaces to combine them.

| Find | Enter in the search box |
| --- | --- |
| PDFs or DOCX files with “contract” in the name, excluding drafts | `contract ext:pdf;docx !draft` |
| MP4 or MKV videos larger than 100 MiB | `ext:mp4;mkv size:>100m` |
| JPG or PNG images modified in the first half of 2025 | `ext:jpg;png date:2025-01..2025-06` |
| Files containing the phrase “project summary” | `content:"project summary"` |
| Files named like `report12.txt` or `report305.txt` | `regex:^report\d+\.txt$` |
| Empty files | `file: empty:` |

[Full search syntax](docs/guide.en.md#6-search) · [Content search and indexes](docs/guide.en.md#content-search-and-indexes)

## Organize files

Press <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>P</kbd> to open the command palette and type a command name.

**Batch rename** · Select photos in the same folder, open **Batch rename**, and select **Use regular expression**. Here, `$1` keeps the photo number and `$2` keeps the original extension. Review each name before applying the change.

| Find | Replace with | Preview |
| --- | --- | --- |
| `^IMG_(\d+)\.(jpg\|png)$` | `Beach_$1.$2` | `IMG_042.JPG` → `Beach_042.JPG` |

**Find duplicate files** · Pick a folder to scan. Cabin groups files with identical contents and suggests one copy to keep. Select the copies you want to move to the Recycle Bin.

**Workspaces** · Open your project folder, assets, and search results in separate tabs. Save the window as a named workspace. Restoring it replaces the current window’s tabs with the saved set, including each tab’s location, view, sort order, and search query.

<details>
<summary><strong>More features</strong> · Navigation, previews, file operations, and Shell integration</summary>

| Feature | What you can do |
| --- | --- |
| [Navigation](docs/guide.en.md#3-browsing-and-navigation) | Drag a tab into a new window, complete local or network paths in the address bar, and browse Quick access, Gallery, Libraries, the Recycle Bin, and WSL. The navigation pane, This PC, and the Network page have full context menus. |
| [Views and panes](docs/guide.en.md#4-views-sorting-and-panes) | Save views, sort order, grouping, and column layouts per folder. Filter on multiple columns, preview images and media, page through PDFs, read Office document text when no system preview is installed, and edit writable metadata. |
| [File operations](docs/guide.en.md#5-file-operations) | Track or cancel queued copies, moves, and deletions. Drag and drop files, work with ZIP, 7z, and TAR archives, and review undoable changes on the activity timeline. |
| File tools | Compare file hashes, inspect NTFS alternate data streams, and apply rules to move files or change attributes. |
| [Shell integration](docs/guide.en.md#7-menus-and-shell-integration) | Customize context menus and use Open with, the default terminal, Windows sharing, and taskbar jump lists. |
| [Appearance and language](docs/guide.en.md#2-appearance-theme-language-and-text-size) | Choose English or Chinese, use light, dark, or high contrast themes, follow the system accent color, and select one of four text sizes. |

</details>

<details>
<summary><strong>Keyboard shortcuts</strong> · Press F1 in Cabin for the full list</summary>

| Keys | Action | Keys | Action |
| --- | --- | --- | --- |
| `Ctrl+L` / `Alt+D` | Edit address bar | `Ctrl+F` / `F3` / `Ctrl+E` | Focus search |
| `Alt+↑` | Parent folder | `Alt+←` / `Alt+→` | Back / forward |
| `Ctrl+N` | New window | `Ctrl+Shift+T` | Reopen closed tab |
| `Ctrl+Shift+1` through `Ctrl+Shift+8` | Switch views | `Ctrl` + scroll wheel | Change view size |
| `F2` | Rename | `Alt+Enter` | Properties |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo | `F5` | Refresh |
| `F6` / `Shift+F6` | Cycle focus | `F11` | Toggle full screen |

</details>

## Known limitations

- **Windows integration** · The Windows 11 style uses a solid background on Windows 10 without Mica. System menus and errors follow the Windows language. Once enabled, Cabin’s File Explorer entries appear under **Show more options** on Windows 11.
- **Searching all drives** · Cabin walks folders while it builds a name index for each local NTFS volume. It uses each index as soon as it is ready and resumes indexing after a new query interrupts it. The index skips development folders such as `node_modules` and `target` by default.
- **Content search** · Cabin checks Windows Search first. The local fallback limits file count, bytes read, and elapsed time, so results may be incomplete.
- **ARM64** · CI checks cross-compilation and packaging. Runtime behavior on ARM64 hardware remains unverified.

[More limitations](docs/guide.en.md#9-known-limitations-summary) · [Report a problem](https://github.com/YanQuan-dozzy/cabin/issues)

## Build from source

Install Rust stable 1.95+, the MSVC toolchain, and the Windows SDK. Run these commands in PowerShell.

```powershell
git clone https://github.com/YanQuan-dozzy/cabin.git
cd cabin
cargo run -p cabin
```

The first build downloads about 170 MB of Windows App SDK runtime packages. You can also double-click `run.bat` for a debug build or use `.\run.ps1 -Release` for a release build. Both scripts close any running Cabin instances first and retry twice if the linker temporarily cannot write `cabin.exe`.

<details>
<summary><strong>Development and packaging</strong> · Project layout, tests, and packages</summary>

[`app`](app) starts Cabin. [`core`](crates/core) manages platform-independent state and commands. [`ui`](crates/ui) and [`ui-kit`](crates/ui-kit) provide WinUI 3 views and themes. [`shell-win`](crates/shell-win) handles Shell integration, while [`fs-win`](crates/fs-win) handles local files and NTFS indexing. Search, duplicate detection, and thumbnails live in [`search`](crates/search), [`dedupe`](crates/dedupe), and [`thumbs`](crates/thumbs).

```powershell
cargo check -p cabin
cargo test --workspace --exclude cabin-shell-win
cargo test -p cabin-shell-win -- --test-threads=1
cargo clippy --workspace --all-targets -- -D warnings
```

Keep the single-threaded flag for Shell tests. Parallel runs can crash on some Windows 10 machines. The [CI workflow](.github/workflows/core.yml) lists tests that require a specific Windows environment.

| Package | PowerShell command |
| --- | --- |
| Portable folder and ZIP | `.\tools\portable\package-exe.ps1` |
| MSIX installer | `.\tools\msix\package.ps1` or add `-Sign` to sign with a development certificate |

</details>

[Issues](https://github.com/YanQuan-dozzy/cabin/issues) and pull requests are welcome. Before submitting code, read the [development guide](docs/development.en.md) and run `.\tools\check.ps1`. Update both languages for changes that affect users.

---

Cabin uses the [MIT License](LICENSE). `windows-reactor` and code ported from ZSDesk retain their own licenses. See [Third-party notices](THIRD_PARTY_NOTICES.md).
