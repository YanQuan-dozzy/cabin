<h1 align="center">
  <img src="docs/images/cabin-banner.svg" width="100%" alt="Cabin · Windows 文件管理器" />
</h1>

<div align="center">

**在 Windows 10 上用标签页，在 Windows 11 上用回经典功能区。**

Cabin 是用 Rust 和 WinUI 3 构建的 Windows 文件管理器，支持系统右键菜单和已安装的 Shell 扩展。

**[下载 Cabin](https://github.com/YanQuan-dozzy/cabin/releases/latest)**　·　[快速开始](#快速开始)　·　[使用指南](docs/guide.md)　·　[从源码构建](#从源码构建)　·　[English](README.en.md)

[![GitHub Release](https://img.shields.io/github/v/release/YanQuan-dozzy/cabin?label=release&color=1669C1)](https://github.com/YanQuan-dozzy/cabin/releases)
[![CI](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml/badge.svg?branch=main)](https://github.com/YanQuan-dozzy/cabin/actions/workflows/core.yml)
[![Rust 1.95+](https://img.shields.io/badge/Rust-1.95%2B-B9501F?logo=rust&logoColor=white)](Cargo.toml)
[![MIT 许可证](https://img.shields.io/badge/license-MIT-197565)](LICENSE)

</div>

![Windows 11 观感下的 Cabin，使用标签页、命令栏和大图标浏览项目资料](docs/images/cabin-win11.png)

<p align="center"><sub>Windows 11 观感 · 标签页、命令栏与大图标</sub></p>

<details>
<summary><strong>查看同一文件夹的 Windows 10 观感</strong> · 经典功能区与详细信息视图</summary>

![Windows 10 观感下的 Cabin，展开功能区并按列显示项目资料](docs/images/cabin-win10.png)

两张截图都来自同一台 Windows 10 设备，展示了 Cabin 的两种外观风格。[截图说明](docs/images/README.md)

</details>

## 快速开始

便携版适用于 **Windows 10 22H2（19045）或 Windows 11 的 x64 设备**。预编译包自带运行时，无需安装 Rust。

1. 打开[最新发布页](https://github.com/YanQuan-dozzy/cabin/releases/latest)，在 **Assets** 中下载以 `-win-x64.zip` 结尾的便携版。
2. 解压整个压缩包，双击 `cabin.exe`。请保留同目录的 DLL、`resources.pri` 和语言目录。
3. 打开 **设置 → 外观风格**，选择「跟随系统」「Windows 11」或「Windows 10」。设置入口位于 Windows 11 风格的命令栏 **…** 菜单或 Windows 10 风格的标题栏。

<details>
<summary><strong>使用 MSIX 安装</strong> · 证书与安装说明</summary>

从[同一次发布](https://github.com/YanQuan-dozzy/cabin/releases/latest)下载 `.msix` 和配套的 `.cer`。MSIX 使用自签名开发证书。请先核对来源和发布页列出的校验值，确认信任该证书后再按页面说明安装。使用便携版无需导入证书。

</details>

## 搜索速查

按 <kbd>Ctrl</kbd> + <kbd>F</kbd> 开始搜索。在普通目录中，默认搜索**当前文件夹及子文件夹**。从主页开始则搜索**所有磁盘**。用空格组合多个条件。

| 想找什么 | 在搜索框中输入 |
| --- | --- |
| 文件名含「合同」但不含「草稿」的 PDF 或 DOCX | `合同 ext:pdf;docx !草稿` |
| 大于 100 MiB 的 MP4 或 MKV 视频 | `ext:mp4;mkv size:>100m` |
| 2025 年上半年修改过的 JPG 或 PNG 图片 | `ext:jpg;png date:2025-01..2025-06` |
| 正文中提到「项目结论」的文件 | `内容:"项目结论"` |
| 文件名如 `report12.txt` 或 `report305.txt` 的报告 | `regex:^report\d+\.txt$` |
| 空文件 | `file: empty:` |

[完整搜索语法](docs/guide.md#6-搜索) · [正文搜索与索引](docs/guide.md#正文搜索与索引)

## 整理文件

按 <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>P</kbd> 打开命令面板，输入下列命令名即可找到对应工具。

**批量重命名**　选中同一文件夹中的照片，打开「批量重命名」，勾选「使用正则表达式」。下例中，`$1` 保留照片编号，`$2` 保留原扩展名。执行前可逐行预览。

| 查找 | 替换为 | 预览 |
| --- | --- | --- |
| `^IMG_(\d+)\.(jpg\|png)$` | `海边_$1.$2` | `IMG_042.JPG` → `海边_042.JPG` |

**查找重复文件**　选择要扫描的目录。Cabin 会把内容相同的文件分为一组，并建议保留其中一份。勾选要清理的副本后，可将它们一起移入回收站。

**工作区**　用不同标签页打开项目目录、素材和搜索结果，给这组标签取名并保存。恢复工作区时，Cabin 会用保存的标签替换当前窗口的标签，并还原各自的位置、视图、排序和搜索条件。

<details>
<summary><strong>更多功能</strong> · 浏览、预览、文件操作与系统集成</summary>

| 功能 | 用法 |
| --- | --- |
| [浏览与导航](docs/guide.md#3-浏览与导航) | 将标签拖出为独立窗口，在地址栏补全本地路径或网络共享，浏览快速访问、图库、库、回收站和 WSL。导航窗格、此电脑与网络页提供完整的右键菜单。 |
| [视图与窗格](docs/guide.md#4-视图排序与窗格) | 按文件夹记住视图、排序、分组和列布局。支持多列筛选、图片和音视频预览、PDF 翻页，系统预览不可用时直接查看 Office 文档文字，以及元数据编辑。 |
| [文件操作](docs/guide.md#5-文件操作) | 在队列中查看或取消复制、移动和删除，拖放文件，压缩或解压 ZIP、7z、TAR，在活动时间线查看可撤销的操作。 |
| 文件工具 | 计算和比对文件哈希，查看 NTFS 备用数据流，按规则移动文件或修改属性。 |
| [系统集成](docs/guide.md#7-菜单与系统集成) | 自定义右键菜单，使用系统「打开方式」、默认终端、共享和任务栏跳转列表。 |
| [外观与语言](docs/guide.md#2-外观主题与语言文字) | 中英文界面，支持浅色、深色、高对比度、系统强调色与四档字号。 |

</details>

<details>
<summary><strong>常用快捷键</strong> · 在 Cabin 中按 F1 查看完整列表</summary>

| 按键 | 操作 | 按键 | 操作 |
| --- | --- | --- | --- |
| `Ctrl+L` / `Alt+D` | 编辑地址栏 | `Ctrl+F` / `F3` / `Ctrl+E` | 聚焦搜索框 |
| `Alt+↑` | 返回上级目录 | `Alt+←` / `Alt+→` | 后退 / 前进 |
| `Ctrl+N` | 新窗口 | `Ctrl+Shift+T` | 恢复关闭的标签 |
| `Ctrl+Shift+1` 至 `Ctrl+Shift+8` | 切换八种视图 | `Ctrl` + 滚轮 | 调整视图 |
| `F2` | 重命名 | `Alt+Enter` | 属性 |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做 | `F5` | 刷新 |
| `F6` / `Shift+F6` | 切换焦点区域 | `F11` | 切换全屏 |

</details>

## 已知限制

- **外观与系统集成**　Windows 10 上选择 Windows 11 观感时使用纯色背景，不启用 Mica。系统菜单和错误提示跟随 Windows 语言。开启资源管理器右键入口后，在 Windows 11 的「显示更多选项」中可找到 Cabin。
- **全盘搜索**　首次搜索时逐目录查找，同时为本地 NTFS 卷建立索引。每个卷的索引建好后立即生效。如果新查询打断了索引构建，Cabin 会从上次的进度继续。`node_modules`、`target` 等开发目录默认不入索引。
- **正文搜索**　优先使用 Windows Search。本地回退扫描有文件数、字节数与时间上限，结果可能不完整。
- **ARM64**　目前仅做交叉编译和打包检查，尚未在 ARM64 真机上验证。

[更多已知限制](docs/guide.md#9-已知限制摘要) · [反馈问题](https://github.com/YanQuan-dozzy/cabin/issues)

## 从源码构建

准备 Rust stable 1.95+、MSVC 工具链和 Windows SDK，在 PowerShell 中运行以下命令。

```powershell
git clone https://github.com/YanQuan-dozzy/cabin.git
cd cabin
cargo run -p cabin
```

首次构建会下载约 170 MB 的 Windows App SDK 运行时。也可以双击 `run.bat` 启动调试版，或运行 `.\run.ps1 -Release` 构建并启动发布版。两个脚本都会先关闭正在运行的 Cabin 实例；若链接器暂时无法写入 `cabin.exe`，会自动等待并重试两次。

<details>
<summary><strong>开发与打包</strong> · 代码结构、测试命令和构建产物</summary>

[`app`](app) 是程序入口。[`core`](crates/core) 管理平台无关的状态与命令，[`ui`](crates/ui) 和 [`ui-kit`](crates/ui-kit) 负责 WinUI 3 视图与主题。[`shell-win`](crates/shell-win) 对接 Windows Shell，[`fs-win`](crates/fs-win) 处理本地文件系统与 NTFS 索引。搜索、查重和缩略图分别位于 [`search`](crates/search)、[`dedupe`](crates/dedupe) 与 [`thumbs`](crates/thumbs)。

```powershell
cargo check -p cabin
cargo test --workspace --exclude cabin-shell-win
cargo test -p cabin-shell-win -- --test-threads=1
cargo clippy --workspace --all-targets -- -D warnings
```

在部分 Windows 10 设备上，并行运行 Shell 测试可能导致崩溃，请保留串行参数。需要特定系统环境的用例见 [CI 配置](.github/workflows/core.yml)。

| 产物 | PowerShell 命令 |
| --- | --- |
| 便携目录与 ZIP | `.\tools\portable\package-exe.ps1` |
| MSIX 安装包 | `.\tools\msix\package.ps1`，加 `-Sign` 使用开发证书签名 |

</details>

欢迎提交 [Issue](https://github.com/YanQuan-dozzy/cabin/issues) 和 Pull Request。贡献代码前请阅读[开发文档](docs/development.md)，运行 `.\tools\check.ps1`。涉及用户可见的改动时，请同步更新中英文文档。

---

Cabin 采用 [MIT 许可证](LICENSE)。`windows-reactor` 与移植自 ZSDesk 的代码遵循各自的许可证，详见[第三方代码声明](THIRD_PARTY_NOTICES.md)。
