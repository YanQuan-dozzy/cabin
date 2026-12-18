# Cabin Development Guide

[中文](development.md) | **English** · [Back to home](../README.en.md)

## 1. Architecture and layering

Cabin is a single-process Windows desktop application: a declarative UI layer built on Reactor (WinUI 3), a platform-independent core crate holding business semantics, and separate crates for shell and filesystem access.

| Crate / directory | Name | Role and constraints |
|---|---|---|
| `crates/core` | `cabin-core` | Platform-independent core: location identity (`EntryId`), entry model, port traits, tabs / selection / sorting / grouping / commands, query and batch-rule logic. **Must not depend on `windows`**; fully unit-testable. |
| `crates/shell-win` | `cabin-shell-win` | The single STA Shell thread and COM implementation of `ShellPort`: namespace enumeration, file operations, clipboard, context menus, drag and drop, icon / thumbnail acquisition, archives, network drives, etc. Only one such thread is allowed per process; context menus are the exception (called on the UI thread with the main window as owner via `TrackPopupMenuEx`). |
| `crates/fs-win` | `cabin-fs-win` | Local-path fast path without COM; also hosts the NTFS index base (USN / MFT enumeration and index storage) used by search. |
| `crates/thumbs` | `cabin-thumbs` | Icon / thumbnail cache and PNG encoder: pure logic, no Shell dependency, unit-testable. |
| `crates/search` | `cabin-search` | Pure search logic: query parsing, wildcards, scoring, built-in Thompson NFA regex engine, directory walking, and volume index lookup. |
| `crates/dedupe` | `cabin-dedupe` | Duplicate detection: size grouping → head/tail fast hash → full-file hash. |
| `crates/ui-kit` | `cabin-ui-kit` | Theme / look profile detection, design tokens (colors, sizes, motion), icon code points, and resource translation; the only source of colors and sizes for views. |
| `crates/ui` | `cabin-ui` | WinUI 3 view layer: the `ExplorerView` component maps semantic state to views, dispatches messages, and schedules background work. No color / size literals and no business decisions here. |
| `app` | `cabin` | Executable entry point: global allocator (mimalloc), panic hook and crash logs, app manifest, icon resource; `app/build.rs` prepares the Windows App SDK runtime. |
| `vendor/windows-reactor` | Patched copy of `windows-reactor` 0.108.0 | Upstream has a static-import issue on Windows 10 and lacks capabilities this project needs. **All `[cabin patch]` markers and local patches must be kept**; see `vendor/README.md`. |

### Threads and data flow (overview)

- **UI thread**: WinUI 3 / Reactor message loop and view updates. It avoids blocking shell / IO calls; background tasks report back to the UI as messages.
- **Shell STA thread** (`cabin-shell-win`): serializes COM calls through a request queue and replies to callers. Third-party shell extensions generally assume an STA caller and are not reentrant.
- **Drag source**: `SHDoDragDrop` needs a nested modal loop, so it runs on a dedicated one-shot STA thread instead of the UI thread.
- **Background tasks**: directory enumeration, property reads, thumbnails, search, hashing, and duplicate scanning run on a background pool with cancellation tokens.

### Reactor / WinUI 3 notes

- Wrap root content in a `Border`; otherwise it is measured at infinite height and the status bar is pushed out of view.
- The `VirtualSource` key revision must include row appearance changes (selection, avatars, etc.), or realized rows will not rebuild.
- Disable horizontal scrolling on `ScrollViewer`; otherwise content receives infinite width and `STAR` columns collapse.
- Placing two children in the same `Grid` column does not error — the later child covers the earlier one. Column indices must be smaller than `columns()`.
- The tuple form of `children(...)` supports at most 16 items; beyond that use `Vec<View>` + `.children(vec)`.
- Version 0.108 exposes no public `MenuFlyout` type, but `MenuExt::menu` attaches an XAML menu to buttons. Context menus still use Win32 `TrackPopupMenuEx` so shell extension items and owner-draw can be obtained.
- Do not request Mica on Windows 10: `DWMWA_SYSTEMBACKDROP_TYPE` fails on build 19045. Always go through `ui_kit::backdrop()`, which checks the profile.

## 2. Building and running

### Requirements

- Windows 10 22H2 (build 19045) or Windows 11, x64.
- Rust stable 1.95+ (`rust-toolchain.toml` pins the channel and `rustfmt` / `clippy` components).
- MSVC toolchain; Windows SDK (`rc.exe` embeds the icon into the exe resource and only warns if missing; MSIX packaging needs `makeappx.exe` / `signtool.exe`).

### Common commands

```powershell
cargo run -p cabin                 # build and launch the debug build
.\run.ps1 -Release                 # build and launch release (stops running instances first)
cargo check -p cabin               # fast type check
cargo test --workspace --exclude cabin-shell-win
cargo test -p cabin-shell-win -- --test-threads=1
cargo clippy --workspace --all-targets -- -D warnings
.\tools\check.ps1                  # local quality gate: check / test / clippy vs. baseline
```

- On the first build, `app/build.rs` prepares about 170 MB of Windows App SDK runtime packages (`Microsoft.WindowsAppSDK.Runtime 2.4.0`, `Microsoft.Web.WebView2 1.0.4078.44`): it tries `nuget.azure.cn` first, falls back to `nuget.org`, and caches them under `%LOCALAPPDATA%\windows-reactor-setup\temp`. Output is self-contained.
- Some tests rely on `fixtures/FT-Fixture/`. If missing, regenerate it with `bash fixtures/make-fixture.sh` (requires bash and python3; image assets are generated by script).
- The full parallel test suite of `cabin-shell-win` may exit with `0xC0000005` on some Windows 10 machines, so run it single-threaded (`--test-threads=1`). CI additionally skips a few environment-dependent cases (session, locale, handlers); the skip list lives in `.github/workflows/core.yml`.

## 3. Continuous integration

`.github/workflows/core.yml` defines three jobs:

- `test` (`ubuntu-latest`): unit tests and `clippy --all-targets -- -D warnings` for the four pure-logic crates (`cabin-core`, `cabin-search`, `cabin-thumbs`, `cabin-dedupe`).
- `windows` (`windows-latest`): `cargo test --workspace --exclude cabin-shell-win`, single-threaded `cabin-shell-win` tests with environment-dependent cases skipped, and workspace-wide `clippy --all-targets -- -D warnings`.
- `windows-arm64` (`windows-latest`): ARM64 cross-compilation and packaging smoke — `cargo check --workspace --all-targets --target aarch64-pc-windows-msvc`, a debug build of `cabin`, then both packaging scripts with `-Architecture arm64` and checks on artifact names and the manifest architecture. The x64 runner cannot execute arm64 test binaries; runtime behavior still needs verification on real Windows 11 ARM64 hardware.

Documentation-only changes (`docs/**` and any `*.md`) do not trigger CI. CI does not start the GUI or take screenshots; visual and interaction checks still happen on real machines.

## 4. Coding conventions

- Comments explain **why**, not what; note the reason for non-obvious trade-offs.
- Public API comments are in Chinese; identifiers are in English.
- Error handling: represent expected failures with `PortError` / `Result`; reserve `panic` for programming errors. Avoid `unwrap()` in UI code — shell failures, deleted folders, and denied access are normal.
- Avoid adding third-party dependencies: prefer the standard library and the existing `windows` crate (the PNG encoder and regex engine are implemented in-house for this reason).
- Never write color / size literals in the view layer; take them from `cabin-ui-kit` tokens.
- Do not weaken assertions or add `#[ignore]` to make tests pass; tests are a contract.
- Refactors and file splits change boundaries only and must not drop features; pay special attention to the address-bar edit mode and search-scope entry points.
- Commit messages follow `feat(scope): …` / `fix(scope): …` / `docs: …` / `refactor(scope): …` with the reason in the body.

## 5. Documentation maintenance

Keep documentation concise and bilingual in sync:

- `README.md` / `README.en.md`: project home (overview, quick start, doc links, known limitations).
- `docs/guide.md` / `docs/guide.en.md`: user guide.
- `docs/development.md` / `docs/development.en.md`: architecture, build, and conventions for developers.
- When behavior changes or capabilities are added, update both language versions. When adding third-party code, update `THIRD_PARTY_NOTICES.md` and the notice in the crate.

## 6. Third-party code and licensing

- This project is released under the MIT License; see `LICENSE`.
- `vendor/windows-reactor/` is a modified copy of upstream code under MIT OR Apache-2.0. When upgrading, keep the patches marked `[cabin patch]` and re-check the import table; see `vendor/README.md`.
- NTFS index base and thumbnail code ported from ZSDesk are used under MIT; see `crates/fs-win/THIRD-PARTY-NOTICES.md` and `crates/shell-win/THIRD-PARTY-NOTICES.md`.
- See `THIRD_PARTY_NOTICES.md` for the full list.

## 7. Releases and distribution

- Releases are published on this repository's GitHub Releases page: tags use `v<version>`, and assets include the portable `Cabin-<version>-win-x64.zip` (from `tools/portable/package-exe.ps1`) and the MSIX `Cabin-<version>-x64.msix` (from `tools/msix/package.ps1 -Sign`; dev self-signed, so trust the certificate or use loose registration in developer mode before installing).
- The version number comes from the workspace `Cargo.toml`; the MSIX manifest appends the fourth `.0` segment. Both packaging scripts accept `-Architecture x64|arm64` (default `x64`, which also changes artifact names to `win-arm64` / `arm64`); ARM64 is currently limited to cross-compilation and packaging smoke tests — not yet verified on real hardware or released.
- `v0.1.0` ships `Cabin-0.1.0-win-x64.zip`, `Cabin-0.1.0-x64.msix`, and the dev signing certificate `Cabin-0.1.0-dev.cer`. Before installing the MSIX, trust the certificate in an elevated PowerShell (`Import-Certificate -FilePath .\Cabin-0.1.0-dev.cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople`) and then run `Add-AppxPackage -Path .\Cabin-0.1.0-x64.msix`.
