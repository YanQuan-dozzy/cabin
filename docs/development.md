# Cabin 开发文档

[中文](development.md) | [English](development.en.md) · [返回首页](../README.md)

## 1. 架构与分层

Cabin 是单进程的 Windows 桌面应用：声明式 UI 层基于 Reactor（WinUI 3），业务语义集中在与平台无关的核心 crate，Shell / 文件系统访问由独立 crate 承接。

| Crate / 目录 | 名称 | 职责与约束 |
|---|---|---|
| `crates/core` | `cabin-core` | 与平台无关的核心：位置标识（`EntryId`）、目录项模型、端口 trait、标签 / 选择 / 排序 / 分组 / 命令、查询与规则批处理。**不得依赖 `windows`**，全部可单测。 |
| `crates/shell-win` | `cabin-shell-win` | 唯一的 STA Shell 线程与 `ShellPort` 的 COM 实现：Shell 命名空间枚举、文件操作、剪贴板、右键菜单、拖放、图标 / 缩略图取图、压缩包、网络驱动器等。整个进程只允许一条此类线程；右键菜单位例外（在 UI 线程以主窗口为 owner 调用 `TrackPopupMenuEx`）。 |
| `crates/fs-win` | `cabin-fs-win` | 本地路径快路径，不碰 COM；另含 NTFS 索引底座（USN / MFT 枚举与索引存储），供搜索使用。 |
| `crates/thumbs` | `cabin-thumbs` | 图标 / 缩略图缓存与 PNG 编码，纯逻辑、不依赖 Shell，可单测。 |
| `crates/search` | `cabin-search` | 搜索纯逻辑：查询解析、通配、打分、内置 Thompson NFA 正则引擎、目录遍历与卷索引查询。 |
| `crates/dedupe` | `cabin-dedupe` | 重复文件检测：大小分组 → 首尾块快速哈希 → 全文哈希。 |
| `crates/ui-kit` | `cabin-ui-kit` | 主题 / 观感 profile 探测、设计 token（颜色、尺寸、动效）、图标码位与资源翻译；视图层的颜色与尺寸唯一来源。 |
| `crates/ui` | `cabin-ui` | WinUI 3 视图层：`ExplorerView` 组件，把语义状态映射为视图，分派消息并调用后台任务。不写颜色 / 尺寸字面量，不做业务判断。 |
| `app` | `cabin` | 可执行入口：全局分配器（mimalloc）、panic 钩子与崩溃日志、应用 manifest、图标资源；`app/build.rs` 准备 Windows App SDK 运行时。 |
| `vendor/windows-reactor` | `windows-reactor` 0.108.0 的补丁副本 | 上游在 Windows 10 上存在静态导入问题，且缺少本项目必需的能力。**所有 `[cabin patch]` 标记与自带补丁必须保留**，详见 `vendor/README.md`。 |

### 线程与数据流（简述）

- **UI 线程**：WinUI 3 / Reactor 消息循环与视图更新；不直接做阻塞 Shell / IO 调用，后台任务完成后通过消息回到 UI 更新。
- **Shell STA 线程**（`cabin-shell-win`）：通过请求队列串行处理 Shell COM 调用并回复结果。第三方 Shell 扩展普遍假设调用方是 STA 且不可重入。
- **拖放源**：`SHDoDragDrop` 需要嵌套模态循环，在一次性 STA 线程上执行，不占用 UI 线程。
- **后台任务**：目录枚举、属性读取、缩略图、搜索、哈希、查重等在后台线程池执行，支持取消令牌。

### Reactor / WinUI 3 注意事项

- 根内容需用 `Border` 包裹，否则以无限高测量，状态栏会被挤出可视区。
- `VirtualSource` 的 key revision 要包含行外观变化（选中、头像等），否则已实现的行不会重建。
- `ScrollViewer` 必须禁用横向滚动，避免内容拿到无限宽度导致 `STAR` 列塌陷。
- `Grid` 同一列放两个子元素不会报错，后加的元素会覆盖先加的；列号必须小于 `columns()` 的个数。
- `children(...)` 元组形式最多 16 项，超出时改用 `Vec<View>` + `.children(vec)`。
- 0.108 没有公开的 `MenuFlyout` 类型，但可用 `MenuExt::menu` 在按钮上挂 XAML 菜单；右键菜单仍走 Win32 `TrackPopupMenuEx`，以便拿到 Shell 扩展项。
- Win10 上不请求 Mica：`DWMWA_SYSTEMBACKDROP_TYPE` 在 build 19045 返回错误，统一通过 `ui_kit::backdrop()` 按 profile 门控。

## 2. 构建与运行

### 环境要求

- Windows 10 22H2（build 19045）或 Windows 11，x64。
- Rust stable 1.95+（`rust-toolchain.toml` 固定 channel 与 `rustfmt` / `clippy` 组件）。
- MSVC 工具链；Windows SDK（`rc.exe` 用于把图标编进 exe 资源，缺少时只告警不失败；MSIX 打包需要 `makeappx.exe` / `signtool.exe`）。

### 常用命令

```powershell
cargo run -p cabin                 # 构建并启动 debug 版
.\run.ps1 -Release                 # 构建并启动 release 版（自动结束已运行实例）
cargo check -p cabin               # 快速类型检查
cargo test --workspace --exclude cabin-shell-win
cargo test -p cabin-shell-win -- --test-threads=1
cargo clippy --workspace --all-targets -- -D warnings
.\tools\check.ps1                  # 本地质量门槛：check / test / clippy 与基线比对
```

- 首次构建由 `app/build.rs` 准备约 170 MB 的 Windows App SDK 运行时（`Microsoft.WindowsAppSDK.Runtime 2.4.0`、`Microsoft.Web.WebView2 1.0.4078.44`）：优先 `nuget.azure.cn`，失败时回退 `nuget.org`，缓存在 `%LOCALAPPDATA%\windows-reactor-setup\temp`。产物为 self-contained。
- 部分测试依赖 `fixtures/FT-Fixture/`。若缺失可运行 `bash fixtures/make-fixture.sh` 重新生成（需要 bash 与 python3；图片由脚本合成）。
- `cabin-shell-win` 的整套并行测试在部分 Win10 机器上可能以 `0xC0000005` 退出，建议串行（`--test-threads=1`）；CI 还因 runner 环境差异跳过了若干依赖系统会话 / 区域 / 处理程序的用例，清单见 `.github/workflows/core.yml`。

## 3. 持续集成

`.github/workflows/core.yml` 定义三个 job：

- `test`（`ubuntu-latest`）：运行四个纯逻辑 crate（`cabin-core`、`cabin-search`、`cabin-thumbs`、`cabin-dedupe`）的单元测试与 `clippy --all-targets -- -D warnings`。
- `windows`（`windows-latest`）：运行 `cargo test --workspace --exclude cabin-shell-win`、串行且跳过环境相关用例的 `cabin-shell-win` 测试，以及全工作区 `clippy --all-targets -- -D warnings`。
- `windows-arm64`（`windows-latest`）：ARM64 交叉编译与打包冒烟——`cargo check --workspace --all-targets --target aarch64-pc-windows-msvc`，debug 构建 `cabin`，再用 `-Architecture arm64` 跑便携版与 MSIX 打包脚本并校验产物名和清单架构。x64 runner 不能执行 arm64 测试二进制，运行期行为仍需在 Windows 11 ARM64 实机验收。

只修改文档（`docs/**` 与任意 `*.md`）不会触发 CI。CI 不启动 GUI、不截图，视觉与交互仍需在实机确认。

## 4. 代码约定

- 注释写**为什么**，不写显而易见的“给变量赋值”；不显然的取舍请说明理由。
- 公开 API 注释用中文；标识符用英文。
- 错误处理：可预期失败用 `PortError` / `Result` 表达；`panic` 只留给编程错误。UI 层避免 `unwrap()`——Shell 失败、目录被删、权限不足都是常态。
- 尽量避免新增第三方依赖：标准库与现有 `windows` crate 能解决的优先自己实现（例如 PNG 编码器与正则引擎均为自研）。
- 不在视图层写颜色 / 尺寸字面量，一律取自 `cabin-ui-kit` 的 token。
- 不为了让测试通过而修改断言或添加 `#[ignore]`；测试是契约。
- 重构 / 拆文件时只改文件边界，不丢失功能；尤其注意地址栏编辑态与搜索范围入口。
- 提交信息使用 `feat(scope): …` / `fix(scope): …` / `docs: …` / `refactor(scope): …` 等格式，正文说明原因。

## 5. 文档维护

文档保持精简、双语同步：

- `README.md` / `README.en.md`：项目首页（概览、快速开始、文档链接、已知限制）。
- `docs/guide.md` / `docs/guide.en.md`：面向用户的使用指南。
- `docs/development.md` / `docs/development.en.md`：面向开发者的架构、构建与约定。
- 修改行为或新增能力时同步更新对应中英文文档；新增第三方代码时更新 `THIRD_PARTY_NOTICES.md` 及对应 crate 内的声明。

## 6. 第三方代码与许可证

- 本项目以 MIT 许可证发布，见 `LICENSE`。
- `vendor/windows-reactor/` 是上游 MIT OR Apache-2.0 的修改副本；升级版本时需保留 `[cabin patch]` 标记的补丁并复查导入表，细节见 `vendor/README.md`。
- 从 ZSDesk 移植的 NTFS 索引底座与缩略图代码按 MIT 使用，声明见 `crates/fs-win/THIRD-PARTY-NOTICES.md` 与 `crates/shell-win/THIRD-PARTY-NOTICES.md`。
- 完整清单见 `THIRD_PARTY_NOTICES.md`。

## 7. 发布与分发

- 发布由本仓库的 GitHub Releases 承载：标签使用 `v<版本>`，附件包含便携版 `Cabin-<版本>-win-x64.zip`（`tools/portable/package-exe.ps1` 产出）与 MSIX `Cabin-<版本>-x64.msix`（`tools/msix/package.ps1 -Sign` 产出；使用自签开发证书，安装前需信任对应证书，或在开发者模式下做松散注册）。
- 版本号取自 workspace `Cargo.toml`，MSIX 清单版本会补第四段 `.0`。两个打包脚本都支持 `-Architecture x64|arm64`（默认 `x64`，产物名随之变为 `win-arm64` / `arm64`）；ARM64 目前只做交叉编译与打包冒烟，尚未在真机验收或发布。
- 当前 `v0.1.0` 已附 `Cabin-0.1.0-win-x64.zip`、`Cabin-0.1.0-x64.msix` 与开发签名证书 `Cabin-0.1.0-dev.cer`。MSIX 安装前在管理员 PowerShell 信任证书（`Import-Certificate -FilePath .\Cabin-0.1.0-dev.cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople`），再执行 `Add-AppxPackage -Path .\Cabin-0.1.0-x64.msix`。
