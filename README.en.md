<div align="center">

# Cabin

**A Rust file manager aligned with Windows File Explorer**

A dual-look file manager built for Windows 10 and Windows 11: native layout, native interactions, native details — from one codebase.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011%20x64-0078D4?style=flat-square&logo=windows&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-1.95%2B-orange?style=flat-square&logo=rust&logoColor=white)
[![CI](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml/badge.svg?branch=main)](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml)
![Status](https://img.shields.io/badge/status-early%20preview-f59e0b?style=flat-square)

[User Guide](docs/guide.en.md) · [Development](docs/development.en.md) · [中文](README.md)

</div>

---

## Why Cabin

- **Native first, not imitation.** It uses Windows Shell namespaces, file operations, system menus, and installed extensions directly; layout, icons, column widths, and interactions are aligned with File Explorer item by item.
- **One codebase, two looks.** Windows 11 and Windows 10 each get a complete set of layouts and control styles, following the system or switched instantly, sharing one state model and business semantics.
- **Rust core, self-contained release.** A clean split between the UI layer (Reactor / WinUI 3), platform-independent core, and the STA Shell thread; the output carries its own runtime and runs straight from the folder.

## Preview

<p align="center">
  <img src="docs/images/cabin-win11.png" width="49%" alt="Cabin · Windows 11 look (large icons)" />
  &nbsp;
  <img src="docs/images/cabin-win10.png" width="49%" alt="Cabin · Windows 10 look (Details and Ribbon)" />
</p>
<p align="center">
  <sub>Windows 11 look · Large icons and thumbnails</sub>
  &nbsp;&nbsp;&nbsp;&nbsp;
  <sub>Windows 10 look · Details and Ribbon</sub>
</p>

## Core capabilities

| Area | Capabilities |
|---|---|
| **Browsing & navigation** | Tabs (Windows 11 look), multiple windows, back/forward history; address-bar completion (`~`, UNC, bare program names); Quick Access, This PC, Libraries, Network, Recycle Bin, Gallery, and Linux (WSL) nodes |
| **Views & panes** | Eight views (extra-large icons → content); sort, group, layered filters, custom columns; per-folder view and column layout; preview pane; details pane; `Ctrl` + mouse wheel view switching |
| **File operations** | Copy, move, Recycle Bin, undo/redo; serialized operation queue with progress card; batch rename (literal + regex); ZIP / 7z / TAR compression and extraction; drag and drop, right-button drag, drag out |
| **Search** | Recursive current-folder search and whole-drive search; `ext:` / `size:` / `date:` / `empty:` / `regex:` query syntax; built-in Thompson NFA regex engine; content search with local-scan fallback; NTFS volume indexes |
| **Toolset** | Duplicate finder, file hashes (CRC32 / MD5 / SHA-1 / SHA-256 / SHA-384 / SHA-512), NTFS data streams, activity timeline, named workspaces |
| **Shell integration** | Customizable context menus (Windows 11 custom-drawn / classic Windows 10), Explorer context menu entries (per-user registry static verbs; install / update / remove), Open with app list, taskbar jump list, default terminal, sharing, Pin to Start |
| **Appearance & language** | Light / dark / high contrast, follows system theme and accent color; Chinese / English; four text scales (90%–130%); no Mica request on Windows 10 |

## Quick start

**Requirements**: Windows 10 22H2 (build 19045) or Windows 11 x64; Rust stable 1.95+, the MSVC toolchain, and the Windows SDK.

Prefer not to build from source? Download the prebuilt portable zip or the MSIX package from [Releases](https://github.com/YanQuan-dozzy/cabin/releases) (the MSIX is signed with a self-signed dev certificate; trust the bundled `.cer` before installing).

```powershell
git clone https://github.com/YanQuan-dozzy/cabin.git
cd cabin
.\run.ps1              # build and launch the debug build
.\run.ps1 -Release     # release build
```

Or double-click `run.bat`, or run `cargo run -p cabin` directly.

| Task | Command |
|---|---|
| Local quality gate (check / test / clippy) | `.\tools\check.ps1` |
| Portable build (folder + zip, run after unzip) | `.\tools\portable\package-exe.ps1` |
| MSIX package | `.\tools\msix\package.ps1` (add `-Sign` for a dev-signed package) |

> The first build prepares about 170 MB of Windows App SDK runtime packages (tries `nuget.azure.cn` first, falls back to `nuget.org`, cached under `%LOCALAPPDATA%\windows-reactor-setup\temp`). Output lands in `target/<profile>/cabin.exe`; keep the `Microsoft.*.dll` files and `resources.pri` in the same folder.

## Keyboard shortcuts

| Keys | Action | Keys | Action |
|---|---|---|---|
| `Ctrl+Shift+P` | Command palette | `Ctrl+L` / `Alt+D` | Edit address bar |
| `Ctrl+F` / `F3` / `Ctrl+E` | Focus search box | `F2` | Rename |
| `F1` | Shortcut sheet | `F5` | Refresh |
| `F6` / `Shift+F6` | Cycle regions | `F11` | Full screen |
| `Ctrl+Shift+1..8` | Switch the 8 views | `Ctrl+N` | New window |
| `Ctrl+Shift+T` | Reopen closed tab | `Alt+Enter` | Properties |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo | `Alt+↑` / `←` / `→` | Parent / back / forward |

## Search cheat sheet

| Syntax | Meaning |
|---|---|
| `ext:pdf;docx` | Filter by extension; `file:` / `folder:` by kind |
| `size:>10m`, `size:1k..2g` | Filter by size |
| `date:>2024-01`, `date:2024-01..2024-06` | Filter by date modified |
| `empty:` | Empty files and folders |
| `regex:^report\d+\.txt$` | Regex match on file names (built-in NFA engine) |
| `content:"phrase"` | Search file contents |

See [User Guide § Search](docs/guide.en.md#6-search) for full syntax, scopes, and limitations.

## Documentation

| Document | English | 中文 |
|---|---|---|
| User Guide: features, entry points, syntax, limitations | [guide.en.md](docs/guide.en.md) | [guide.md](docs/guide.md) |
| Development: architecture, build, CI, conventions | [development.en.md](docs/development.en.md) | [development.md](docs/development.md) |
| Third-party code and ported components | [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | — |
| Open-source license | [LICENSE](LICENSE) | — |

## Project layout

```text
cabin/
├── app/                  # executable entry, crash logs, manifest, and icon resources
├── crates/
│   ├── core/             # platform-independent core: identity, entry model, port traits, commands, queries
│   ├── shell-win/        # the single STA Shell thread: COM enumeration, file ops, menus, drag, clipboard
│   ├── fs-win/           # local-path fast path and NTFS index base
│   ├── thumbs/           # icon / thumbnail cache and PNG encoder
│   ├── search/           # query parsing, scoring, built-in regex engine, walk and volume-index lookup
│   ├── dedupe/           # three-stage duplicate detection
│   ├── ui-kit/           # theme detection, design tokens, icon code points, resource translation
│   └── ui/               # WinUI 3 view layer (Reactor components)
├── vendor/windows-reactor/   # patched windows-reactor 0.108.0
├── fixtures/             # test fixtures
├── packaging/            # MSIX manifest and image assets
└── tools/                # quality gate, packaging, and capture tools
```

## Build and test

```powershell
cargo check -p cabin                              # fast type check
cargo test --workspace --exclude cabin-shell-win  # unit tests
cargo test -p cabin-shell-win -- --test-threads=1 # Shell tests, single-threaded
cargo clippy --workspace --all-targets -- -D warnings
```

CI (`.github/workflows/core.yml`) runs the four pure-logic crates on Linux and the rest of the workspace on Windows; changes limited to `docs/**` or `*.md` do not trigger CI. See [Development](docs/development.en.md) for details.

## Known limitations

- Windows x64 only; UI languages are Chinese and English, while menus and error text drawn by Windows follow the Windows language.
- Mica is not enabled on Windows 10; forcing the Windows 11 look there uses Segoe UI and a solid window background.
- Explorer context menu entries are static verbs written under the current user's `HKCU\Software\Classes` only: Windows 11's compact menu keeps them under "Show more options". Showing them directly in the main menu requires an `IExplorerCommand` extension and MSIX registration, which is not provided.
- Whole-drive name indexes are built in the background while the first search walks directories; each volume uses its index as soon as it is ready, and interrupted builds resume from saved progress. Development folders such as `node_modules` and `target` are excluded from indexes.
- Content search prefers the Windows Search index; the local fallback scan runs under file-count, byte, and time budgets.
- Sharing, media, archives, and system menus depend on the local Windows version, installed components, and shell extensions.
- For single-file distribution use MSIX; the portable build must keep the runtime DLLs next to `cabin.exe`.

## Contributing

Issues and pull requests are welcome. Before submitting:

1. Read the architecture and conventions in [Development](docs/development.en.md);
2. Run `.\tools\check.ps1` and make sure it passes;
3. For user-visible changes, update both Chinese and English docs (README and `docs/guide*.md`, `docs/development*.md`).

## License

Licensed under the [MIT License](LICENSE). `vendor/windows-reactor/` and code ported from ZSDesk remain under their respective licenses; see [Third-Party Notices](THIRD_PARTY_NOTICES.md).

<div align="center">

_Native experience, open source._

</div>
