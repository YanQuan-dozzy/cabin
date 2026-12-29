# Cabin User Guide

[中文](guide.md) | **English** · [Back to home](../README.en.md)

This guide covers the main features, entry points, and limitations by topic. Entry points differ slightly between the Windows 11 and Windows 10 looks: the Windows 11 look uses the command bar and its “…” menu, while the Windows 10 look uses the Ribbon. Switch between them at any time in Settings → Appearance style.

## 1. Launching and command line

- Double-click `run.bat`, run `.\run.ps1` (add `-Release` for a release build), or run `cargo run -p cabin`. If the linker reports `LNK1104` and cannot write `cabin.exe`, the scripts wait 1 and 2 seconds and retry twice.
- `cabin.exe` accepts common Explorer switches (case-insensitive):
  - `/select,<path>`: open the containing folder and select the item (folders are selected, not opened).
  - `/n`, `/separate`, `--new-window`: always open a new window.
  - `/e`: equivalent to a normal open; `/root,<path>` ignores the switch and opens the path as usual.
  - Unrecognized or incomplete switches are not silently dropped; the status bar explains them.
- When launched with multiple locations: the Windows 11 look opens one tab per location and restores each selection; the Windows 10 look opens the first in the current window and each remaining location in its own window.
- Settings live in `%LOCALAPPDATA%\Cabin\settings.txt`, session state in `session.txt`, and crash logs in `%LOCALAPPDATA%\Cabin\crashes\`.

## 2. Appearance, theme, language, and text size

- **Look**: Follow system / Windows 11 / Windows 10. Choosing the Windows 11 look on Windows 10 uses Segoe UI and a solid window background (Mica is not requested).
- **Theme**: Follow system / Light / Dark; high-contrast themes switch the window to system colors; changing the system accent color updates the window immediately.
- **Language**: Follow system / Chinese / English, applied immediately. File and folder names and volume labels come from Windows and are not translated; a few system-drawn menus and strings follow the system language.
- **Text size**: Small (90%) / Standard (100%) / Large (115%) / Extra large (130%). Row heights and controls scale together; icon sizes do not change.
- **Full screen**: `F11` hides the tab strip / title bar and command area, keeping the address bar, file area, and status bar.

## 3. Browsing and navigation

- **Home / Quick access**: pinned folders, frequent folders, drives, and recent files. The Windows 11 look offers collapsible groups and drive cards; the Windows 10 look merges pinned and frequent items into “Frequent folders”. On Windows 11 with file favorites support, local favorites are shown as well.
- **Navigation pane**: Home, Gallery (Windows 11), Quick access, OneDrive, This PC, Libraries, Network, Control Panel, Recycle Bin, and Linux (WSL, when a distribution is installed; only distribution names are listed under it). With “Show all folders” enabled, the Desktop node mirrors the real Desktop namespace and refreshes when Windows changes it. The Libraries list is re-read each time it is expanded and when system change notifications arrive.
- **Navigation pane context menus**: folders, drives, and the This PC row reuse the full item commands (including open in new tab / new window, custom menu, and third-party extensions). The This PC row also offers expand / collapse, add a network location, map or disconnect a network drive, refresh, and Computer Management; drives can rename the volume label, format, and pin. Right-clicking the Network row expands or collapses it, opens a new window (or a new tab in the Windows 11 look), maps or disconnects network drives, and opens network properties.
- **Address bar**: click a path segment to jump to a sibling; click the empty area or press `Ctrl+L` / `Alt+D` to edit. Supports `~`, `~\AppData`, `\\server\share`, and bare program names (e.g. `cmd`, `notepad`, optionally with arguments such as `notepad "a b.txt"`). Completion covers path segments and UNC servers/shares.
- **Network**: press Enter on `\\` or choose Network in the navigation pane to see discovered devices in batches; double-click a computer to browse its shares. `\\server` opens the server page. Right-click a computer to browse its shares, pin it to Quick access, or connect with Remote Desktop; right-click empty space to change the view, sort or group by name or type, and refresh. The Network page remembers its own view and sort settings. Shift+right-click or “Show more options” opens the classic system menu.
- **Gallery (Windows 11 look)**: collects common images and videos from the Pictures folder and extra added folders, grouped by month using the taken date (or modified date). Items are ordinary files and support open, properties, delete, and preview.
- **Tabs and windows**:
  - The Windows 11 look has tabs. `Ctrl+N` opens an independent window at the current location; `Ctrl`+double-click a folder, or middle-click a folder or navigation item, opens it in a new window / background tab.
  - Drag a tab out to make a window, or into another window’s tab strip. Middle-click closes a tab. Right-click to reopen closed tabs, duplicate a tab, close other tabs, or close tabs to the right.
  - `Ctrl+Shift+T` reopens the last closed tab with its history.
  - Right-click Back / Forward to list visited locations in that direction and jump across multiple steps; `Alt+↑` goes to the parent and selects the folder you just left.
- **Keyboard focus**: `F6` / `Shift+F6` cycles the address bar, search box, navigation pane, and file area; `F1` opens the shortcut sheet.
- **Command palette**: `Ctrl+Shift+P`; type to fuzzy-match available commands, `↑` / `↓` to select, `Enter` to run, `Esc` to close. Recent commands are remembered.

## 4. Views, sorting, and panes

- **Eight views**: Extra large icons, Large icons, Medium icons, Small icons, List, Details, Tiles, Content. `Ctrl+Shift+1..8` switches them in order; `Ctrl` + mouse wheel also cycles views. In all four icon sizes, long names wrap centered below the icon onto up to two lines and end with an ellipsis when truncated.
- **Home views**: in the Windows 11 look, View switches the Home page between Tiles (up to three columns of cards) and Content (one folder per row) and remembers that layout separately. Show toggles such as file extensions also apply to Recent and Favorites.
- **This PC**: in the Windows 11 look, right-clicking empty space offers view, sort, group, add a network location, undo, and properties; right-clicking a drive offers copy, rename the volume label, open in a new tab or window, format, pin, and drive properties (`Alt+Enter` or `Alt`+double-click does the same).
- **Details**: columns include Name, Date modified, Type, Size, Tags, Authors, Title, Date taken, Rating, Copyright, Artist, Album, Length, Original location, Date deleted, Date accessed, Attributes, Comments, Subject, and more. Manage columns from the header context menu or View → Add columns; drag edges to resize and drag headers to reorder. Property columns load in the background in blocks and fill in automatically.
- **Sorting and grouping**: click a header to sort; group by name, date, type, size, attributes, and more. Group headers collapse, and collapse state is kept per tab. Multiple column filters can be layered.
- **Per-folder memory**: each folder remembers its view, sort, grouping, column widths, column order, and visible columns. Re-entering a folder shows the last saved snapshot first, then refreshes in the background. Clear these or reset default column widths in Settings.
- **Compact view**: enable View → Show → Compact view or the setting to tighten row heights and icon-grid padding only; text size and panes stay unchanged, and icon views still keep two lines for names.
- **Preview and details panes**: the right-side preview pane supports images, plain text / Markdown, audio/video, and documents with registered preview handlers. When no system preview is available, PDFs page through the system renderer; local Excel files (`.xlsx` / `.xlsm` and similar) list cell addresses and saved values per worksheet, Word files (`.docx`, `.doc`, including Word 97–2003 binary documents) show body paragraphs, and PowerPoint files (`.pptx` and similar) show slide text in order. HEIC, AVIF, RAW, and SVG fall back to system thumbnails when available; scripts, configs, subtitles, and source files open as plain text. Anything else shows “Preview not supported”. The details pane shows a thumbnail and metadata, and edits Title, Tags, Authors, Comments, Subject, and Rating where Windows allows. The two panes are mutually exclusive and can be toggled from the command bar / Ribbon or Settings.
- **Pane sizing**: drag the separator to resize; drag below the minimum and release to collapse, then click the edge arrow to restore.
- **File and folder icons**: regular files resolve icons by extension and cache them across folders; folder icons are fetched from the Shell per folder, so custom icons (`desktop.ini`) and system overlays stay with that folder and never leak to siblings. At most 192 folder icons are fetched per load; beyond that, placeholders are shown.

## 5. File operations

- **Basics**: copy, cut, paste, delete (Recycle Bin by default), rename (`F2`), new folder / new item (the Windows 11 command bar’s New lists registered types and icons). Hold `Alt` or `Ctrl+Shift` while dragging to create a shortcut.
- **Undo / redo**: `Ctrl+Z` / `Ctrl+Y` covers rename, batch rename, move, copy, delete to Recycle Bin, new folder, shortcuts, and batch attribute changes. When an undo or redo would overwrite an existing item with the same name (restoring a delete, moving items back, redoing a move or copy) it asks Replace / Skip instead of overwriting silently. The activity timeline lists the last 200 undoable changes and can be cleared in one click.
- **Operation queue**: copy, move, delete, undo, and redo run serially; a progress card in the bottom-right of the file area shows the current item and totals and can cancel at any time. The next batch starts only after the current one finishes.
- **Recycle Bin**: type `shell:RecycleBinFolder` in the address bar. The Windows 11 look shows Name / Original location / Date deleted / Size / Item type / Date modified by default; the Windows 10 look keeps Name / Original location / Date deleted / Type / Size. Restore selected items from the item menu or the command bar’s Restore selected items button; Restore all items and Empty Recycle Bin confirm first using the unfiltered totals (default No). Emptying permanently deletes items and cannot be undone.
- **Drag and drop**: move within a volume, copy across volumes; hold `Ctrl` / `Shift` to force copy / move. Right-button drag offers Copy, Move, Create shortcut, or Cancel. Hovering over a collapsed navigation node auto-expands it; hovering while dragging switches target tabs.
- **Batch rename**: Windows 11 “…” → Batch rename…, or the Windows 10 Organize group. Find and replace literally or by regex with old/new name previews; replacement supports `$0` for the whole match, `$1`–`$9` for capture groups, and `$$` for a literal dollar sign. Conflicts, invalid characters, and over-long paths are flagged per row and skipped; failures are listed without stopping the rest.
- **Rule-based batch actions**: the same dialog filters items by extension, name, size, date, and attributes, and applies rename, move to folder, or set attributes to selected items.
- **Archive and extract**: Windows 11 “Compress to” creates ZIP, 7z, and TAR archives with the written entry count in the status bar. “Extract to “<name>”” works for one or many archives, creates a new non-conflicting folder at the current location, and shares one progress card and cancel entry. Double-click a ZIP / archive to browse it as a namespace; deleting and cutting items out work inside archives, while new folder and rename are disabled there.
- **Duplicate finder**: Windows 11 “…” → Find duplicate files…, or the Windows 10 Organize group. Scans in three stages (size grouping → head/tail block fingerprints → full-file hashes) with parallel reads; results list a suggested keeper and candidate copies per group, and checked candidates can be moved to the Recycle Bin in one batch (undoable). Scans are cancellable and skip symlinks, cloud placeholders, and unreadable files; hard links count once.
- **File hashes and data streams**: the command palette offers “File hashes…” (CRC32 / MD5 / SHA1 / SHA256 / SHA384 / SHA512, with a progress bar and read / total percentage while hashing, plus paste-to-compare) and “Data streams…” (list NTFS alternate data streams, create or delete user-created streams).
- **Folder operations**: the command palette offers new folder from selected items, flatten folder, calculate folder size, format drive, open in VS Code, and more. Arrangement order supports folders first / files first / mixed.
- **Install and personalize**: the command palette offers install font, install certificate, install driver, set lock screen / slideshow background, open terminal as administrator, and more.
- **Workspaces**: Windows 10 File → Workspaces… (also in the command palette) saves all tabs of the current window — location, view, sort, search, and restore point — as a named workspace, up to 24.

## 6. Search

Press `Ctrl+F`, `F3`, or `Ctrl+E` to focus the search box. Starting from a normal folder searches that folder and its subfolders; starting from Home searches all local fixed drives, removable drives, optical drives with media, and reachable mapped network drives. After submitting, the Windows 10 look shows the Search Ribbon, and the Windows 11 look shows Search options and Close search.

### Query syntax

| Syntax | Meaning |
|---|---|
| Space-separated words | All must match |
| `"phrase"` | Phrase match |
| `<a \| b>` | Either term matches (OR) |
| `!word` | Exclude |
| `*`, `?` | Wildcards matching the complete name |
| `ext:pdf;docx` | Filter by extension; `file:` / `folder:` by kind |
| `path:fragment` | Filter by path fragment |
| `size:>10m`, `size:1k..2g` | Filter by size |
| `date:>2024-01`, `date:2024-01..2024-06` | Filter by date modified |
| `empty:` | Empty files and folders (folders need “Show folders”) |
| `case:` / `nocase:` | Whole-query case switch (case-insensitive by default; cannot be negated) |
| `regex:<pattern>` | Regex match on the file name, e.g. `regex:^report\d+\.txt$` |
| `content:"phrase"` (or `内容:"短语"`) | Search file contents |

- `regex:` supports literals, `.`, `*` / `+` / `?` / `{m,n}`, groups, `|`, character classes, `\d \w \s`, `^` / `$` anchors, and word boundaries `\b` / `\B` (ASCII `\w`). Lookahead and backreferences are not supported. Quote patterns containing spaces. Repeats are capped at 256 and instructions at 8192; exceeding a limit reports an error instead of truncating.
- Settings → Search → Fuzzy matching enables subsequence matching (e.g. `rpt` matches `report.txt`); fuzzy hits rank after prefix and substring hits.

### Content search and indexes

- Content search queries the Windows Search index first. When the index is unavailable, the folder is outside the index, or there are no hits, it falls back to a local text scan (UTF-8 and UTF-16 with BOM; GBK is tried for non-UTF-8 files on Chinese systems; binaries and files over 8 MB are skipped). The fallback runs under file-count, byte, and time budgets adjustable in Settings (Low / Standard / High); when a budget is hit, the status bar notes that results may be incomplete.
- Whole-drive name searches start building NTFS volume indexes in the background while the first search is still walking; each volume switches to its index as soon as it is ready, while volumes that are not ready keep walking directories. Index building yields to searches and resumes from its saved progress, so it is not lost. Settings → Search → Search index shows each volume’s state and last build time and can rebuild indexes (cancellable; a cancelled rebuild does not resume automatically).
- Indexes skip development folders such as `node_modules`, `target`, `.git`, and `__pycache__`; searches there fall back to directory walks.

## 7. Menus and shell integration

- **Context menus**: Windows 11-style custom-drawn menus and classic Windows 10 menus are supported. Menus for folders, Home, This PC (drives and empty space), the Network page (computers and empty space), and the Network row in the navigation pane share the same popup font size, row height, corner radius, and icon sizing. Item and background menus come with icons and text. Customize menu switches styles, toggles “show directly in one step,” hides built-in and third-party extension items individually, and restores defaults. Hiding applies only to menus popped by Cabin; the registry and File Explorer are untouched.
- **Explorer context menu**: enable Settings → Explorer → Add to context menu and confirm to write four static verb entries under the current user's `HKCU\Software\Classes` (no administrator rights; `HKLM` and file associations are untouched): "Open with Cabin" for folders and drives, "Open in Cabin" for folder backgrounds, and "Show in Cabin" for files. Entries use the program icon, point at the full path of the current `cabin.exe`, and use the UI language at the time settings are saved. The Settings page reflects the actual registry state; unchecking the option or choosing Restore defaults removes the entries, and moving the program or switching languages then confirming again updates them. Windows 11's compact menu keeps these static verbs under "Show more options" (the Windows 10 look and classic menus show them directly); placing Cabin in the main menu requires an `IExplorerCommand` extension DLL and MSIX registration, which is not provided.
- **Open with**: selecting a single local file lists Windows-recommended apps (default first, with handler icons); “Choose another app…” is also available. Folders, multi-selections, virtual items, and extensionless files open directly.
- **Properties and options**: `Alt+Enter` or `Alt`+double-click opens system Properties; Properties and Folder Options are provided by Windows.
- **Taskbar and Start**: folders opened successfully may appear under Recent in the taskbar jump list. The compact context menu can “Pin to Start,” and the command palette can unpin.
- **Terminal**: “Open in Terminal” follows the system default terminal setting.
- **Sharing and cloud files**: the Details view adds Shared, Shared with, and Status columns. Both looks show cloud availability badges; the Windows 11 item menu can request keeping a cloud file on the device or freeing space.

## 8. Settings and packaging

- **Options ≠ Settings**: “Options” opens Windows’ own Folder Options in both looks. Cabin’s appearance, theme, language, text size, views, display, panes, search, custom menus, and startup restore live in Settings (Windows 11: “…” → Settings…; Windows 10: the settings button in the title bar).
- **Persistence**: changes apply immediately and are written to `%LOCALAPPDATA%\Cabin\settings.txt`. Enable “Restore tabs at startup” and optionally re-run searches on restore and restore special locations (This PC / Gallery / Recycle Bin).
- **Portable build**: `.\tools\portable\package-exe.ps1` produces `dist\Cabin-<version>-win-x64\` and a matching zip, ready to unzip and run.
- **MSIX**: `.\tools\msix\package.ps1` (add `-Sign` to create or reuse a development certificate) produces `target\msix\Cabin-<version>-x64.msix`; requires `makeappx.exe` / `signtool.exe` from the Windows SDK.
- **GitHub Releases**: `v0.1.0` ships `Cabin-0.1.0-win-x64.zip`, `Cabin-0.1.0-x64.msix`, and the dev signing certificate `Cabin-0.1.0-dev.cer`. Before installing the MSIX, trust the certificate in an elevated PowerShell (`Import-Certificate -FilePath .\Cabin-0.1.0-dev.cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople`), then run `Add-AppxPackage -Path .\Cabin-0.1.0-x64.msix`.

## 9. Known limitations (summary)

- Windows x64 only; Mica is not enabled on Windows 10, and forcing the Windows 11 look there uses a solid window background.
- Under Chinese or English UI, system-drawn menu items, system error text, and a few low-frequency messages still appear in the system language or Chinese.
- Batch rename runs item by item and is slower than a single shell batch call for very large sets; case-only name conflicts, invalid characters, and paths over 260 characters are flagged in the preview and skipped.
- Before whole-drive indexes are ready, and on non-NTFS volumes, mapped network drives, or volumes that cannot be incrementally updated, searches walk directories. Development folders are excluded from indexes by default.
- To bound UI cost, result icons collect types only for the first 4096 hits, within a budget of 96 shared types plus 192 per-folder icons.
- Network devices and categories depend on Windows network discovery; press `F5` to refresh. Expanding the navigation tree lists only browseable computers. “Pin to Start”, Create shortcut, and third-party extensions depend on what is installed on the machine. Remote printers and device web pages depend on system support.
- Office text preview shows text and saved values only; it does not reproduce layout, charts, or number formats, and dates may appear as serial numbers. It does not run macros or recalculate formulas, and inspects at most the first 32 worksheets or slides, with 64 KB / 2000 paragraphs of body text. Legacy `.xls` / `.ppt` files and encrypted documents still depend on a preview handler or the default app.
- Hiding third-party cloud sync folders depends on attributes Windows exposes; “Hide cloud storage locations” only hides entry points and does not touch the registry or uninstall OneDrive.
- Account-backed sharing data for Recent / Favorites / Shared is not integrated and shows an empty state; the command bar Filter classifies by extension and does not read file contents.
- Tab merging works only within one process; `--new-window` starts an independent process.
