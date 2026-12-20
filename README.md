<div align="center">

# Cabin

**与 Windows 原生资源管理器对齐的 Rust 文件管理器**

为 Windows 10 与 Windows 11 而生的双观感文件管理器：原生布局、原生交互、原生细节，同一套代码实现。

[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011%20x64-0078D4?style=flat-square&logo=windows&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-1.95%2B-orange?style=flat-square&logo=rust&logoColor=white)
[![CI](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml/badge.svg?branch=main)](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml)
![Status](https://img.shields.io/badge/status-early%20preview-f59e0b?style=flat-square)

[使用指南](docs/guide.md) · [开发文档](docs/development.md) · [English](README.en.md)

</div>

---

## 为什么是 Cabin

- **原生优先，而非仿制**。直接使用 Windows Shell 命名空间、文件操作、系统菜单与已安装的扩展；布局、图标、列宽与交互逐项向资源管理器看齐。
- **一套代码，两种观感**。Windows 11 与 Windows 10 各有一整套布局与控件样式，可跟随系统或即时切换；共享同一份状态模型与业务语义。
- **Rust 内核，自包含发布**。UI 层（Reactor / WinUI 3）、平台无关核心、STA Shell 线程职责分明；产物自带运行时，解压即用。

## 界面预览

<p align="center">
  <img src="docs/images/cabin-win11.png" width="49%" alt="Cabin · Windows 11 观感（大图标视图）" />
  &nbsp;
  <img src="docs/images/cabin-win10.png" width="49%" alt="Cabin · Windows 10 观感（详细信息与功能区）" />
</p>
<p align="center">
  <sub>Windows 11 观感 · 大图标与缩略图</sub>
  &nbsp;&nbsp;&nbsp;&nbsp;
  <sub>Windows 10 观感 · 详细信息与功能区</sub>
</p>

## 核心能力

| 领域 | 能力 |
|---|---|
| **浏览与导航** | 标签页（Win11 观感）、多窗口、后退 / 前进历史；地址栏补全（`~`、UNC、裸程序名）；快速访问、此电脑、库、网络、回收站、图库与 Linux（WSL）节点 |
| **视图与窗格** | 8 种视图（超大图标 → 内容）；排序、分组、叠加筛选、自定义列；按文件夹记忆视图与列布局；预览窗格、详细信息窗格；`Ctrl` + 滚轮缩放视图 |
| **文件操作** | 复制、移动、回收站、撤销 / 重做；串行操作队列与进度卡片；批量重命名（字面量 + 正则）；ZIP / 7z / TAR 压缩与解压；拖放、右键拖放、拖出 |
| **搜索** | 当前目录递归搜索与全盘搜索；`ext:` / `size:` / `date:` / `empty:` / `regex:` 等查询语法；内置 Thompson NFA 正则引擎；正文搜索与本地扫描回退；NTFS 卷索引 |
| **工具集** | 查找重复文件、文件哈希（CRC32 / MD5 / SHA-1 / SHA-256 / SHA-384 / SHA-512）、NTFS 数据流、活动时间线、命名工作区 |
| **系统集成** | 自定义右键菜单（Win11 自绘 / Win10 经典）、资源管理器右键菜单（注册表静态动词，可安装 / 更新 / 移除）、打开方式应用列表、任务栏跳转列表、默认终端、系统共享、固定到「开始」菜单 |
| **外观与语言** | 浅色 / 深色 / 高对比度，跟随系统主题与强调色；中文 / English；90%–130% 四档字号；Win10 上不请求 Mica |

## 快速开始

**环境要求**：Windows 10 22H2（build 19045）或 Windows 11 x64；Rust stable 1.95+、MSVC 工具链与 Windows SDK。

不想自行构建的话，可从 [Releases](https://github.com/YanQuan-dozzy/cabin/releases) 下载预编译的便携版 zip 或 MSIX 安装包（MSIX 使用自签名开发证书，安装前需信任随附的 `.cer`）。

```powershell
git clone https://github.com/YanQuan-dozzy/cabin.git
cd cabin
.\run.ps1              # 构建并启动 debug 版本
.\run.ps1 -Release     # release 版本
```

也可以双击 `run.bat`，或直接运行 `cargo run -p cabin`。

| 场景 | 命令 |
|---|---|
| 本地质量门槛（check / test / clippy） | `.\tools\check.ps1` |
| 便携版（目录 + zip，解压即用） | `.\tools\portable\package-exe.ps1` |
| MSIX 安装包 | `.\tools\msix\package.ps1`（加 `-Sign` 生成开发签名） |

> 首次构建会准备约 170 MB 的 Windows App SDK 运行时（优先 `nuget.azure.cn`，失败回退 `nuget.org`，缓存在 `%LOCALAPPDATA%\windows-reactor-setup\temp`）。产物位于 `target/<profile>/cabin.exe`，同目录的 `Microsoft.*.dll` 与 `resources.pri` 需一并保留。

## 常用快捷键

| 按键 | 作用 | 按键 | 作用 |
|---|---|---|---|
| `Ctrl+Shift+P` | 命令面板 | `Ctrl+L` / `Alt+D` | 编辑地址栏 |
| `Ctrl+F` / `F3` / `Ctrl+E` | 聚焦搜索框 | `F2` | 重命名 |
| `F1` | 快捷键速查表 | `F5` | 刷新 |
| `F6` / `Shift+F6` | 区域焦点循环 | `F11` | 全屏切换 |
| `Ctrl+Shift+1..8` | 切换 8 种视图 | `Ctrl+N` | 新窗口 |
| `Ctrl+Shift+T` | 恢复关闭的标签 | `Alt+Enter` | 属性 |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做 | `Alt+↑` / `←` / `→` | 父目录 / 后退 / 前进 |

## 搜索速查

| 写法 | 含义 |
|---|---|
| `ext:pdf;docx` | 按扩展名筛选；`file:` / `folder:` 按种类 |
| `size:>10m`、`size:1k..2g` | 按大小筛选 |
| `date:>2024-01`、`date:2024-01..2024-06` | 按修改日期筛选 |
| `empty:` | 空文件与空目录 |
| `regex:^report\d+\.txt$` | 文件名正则匹配（内置 NFA 引擎） |
| `内容:"项目结论"` / `content:"phrase"` | 搜索文件正文 |

完整语法、作用域与限制见[使用指南 § 搜索](docs/guide.md#6-搜索)。

## 文档导航

| 文档 | 中文 | English |
|---|---|---|
| 使用指南：功能、入口、搜索语法、限制 | [guide.md](docs/guide.md) | [guide.en.md](docs/guide.en.md) |
| 开发文档：架构分层、构建测试、CI、约定 | [development.md](docs/development.md) | [development.en.md](docs/development.en.md) |
| 第三方代码与移植声明 | [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | — |
| 开源许可证 | [LICENSE](LICENSE) | — |

## 项目结构

```text
cabin/
├── app/                  # 可执行入口、崩溃日志、Manifest 与图标资源
├── crates/
│   ├── core/             # 平台无关核心：位置标识、目录项模型、端口 trait、命令与查询
│   ├── shell-win/        # 唯一 STA Shell 线程：COM 枚举、文件操作、菜单、拖放、剪贴板
│   ├── fs-win/           # 本地路径快路径与 NTFS 索引底座
│   ├── thumbs/           # 图标 / 缩略图缓存与 PNG 编码
│   ├── search/           # 查询解析、打分、内置正则引擎、目录遍历与卷索引查询
│   ├── dedupe/           # 重复文件三阶段检测
│   ├── ui-kit/           # 主题探测、设计 token、图标码位与资源翻译
│   └── ui/               # WinUI 3 视图层（Reactor 组件）
├── vendor/windows-reactor/   # 已打补丁的 windows-reactor 0.108.0
├── fixtures/             # 测试素材
├── packaging/            # MSIX 清单与图像资产
└── tools/                # 质量门槛、打包与截图工具
```

## 构建与测试

```powershell
cargo check -p cabin                              # 快速类型检查
cargo test --workspace --exclude cabin-shell-win  # 单测
cargo test -p cabin-shell-win -- --test-threads=1 # Shell 用例串行执行
cargo clippy --workspace --all-targets -- -D warnings
```

CI（`.github/workflows/core.yml`）在 Linux 上测试四个纯逻辑 crate，在 Windows 上测试其余工作区；只修改 `docs/**` 或 `*.md` 不会触发 CI。详细说明见[开发文档](docs/development.md)。

## 已知限制

- 仅支持 Windows x64；界面语言为中文与 English，系统绘制的菜单与错误文本跟随 Windows 语言。
- Windows 10 上不启用 Mica；强制 Win11 观感时使用 Segoe UI 与纯色窗口背景。
- 资源管理器右键菜单只写入当前用户 `HKCU\Software\Classes` 的静态动词项：Windows 11 新版精简菜单把它收在「显示更多选项」里，要在主菜单直接显示需额外的 `IExplorerCommand` 扩展与 MSIX 注册，当前不提供。
- 全盘名称索引在后台建立：首次搜索出结果的同时开始建索引，每块盘建好后立即改用索引（被搜索打断会续扫）；`node_modules`、`target` 等开发目录默认不入索引。
- 正文搜索优先使用 Windows Search 索引；本地回退扫描受文件数、字节数与时长预算限制。
- 共享、媒体、压缩与系统菜单等能力依赖本机 Windows 版本、已安装组件与 Shell 扩展。
- 单文件分发请使用 MSIX；便携版必须保留 `cabin.exe` 同目录的运行时 DLL。

## 参与贡献

欢迎通过 Issue 反馈问题与建议，或提交 Pull Request。提交前请：

1. 阅读[开发文档](docs/development.md)中的架构与代码约定；
2. 运行 `.\tools\check.ps1` 确认检查通过；
3. 涉及用户可见行为时同步更新中英文文档（README 与 `docs/guide*.md`、`docs/development*.md`）。

## 许可证

本项目以 [MIT License](LICENSE) 开源。`vendor/windows-reactor/` 与从 ZSDesk 移植的代码遵循各自许可证，详见[第三方代码声明](THIRD_PARTY_NOTICES.md)。

<div align="center">

_原生体验，开放源码。_

</div>
