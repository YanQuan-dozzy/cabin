# 第三方代码声明

本 crate 的缩略图取图顺序与 alpha 判定移植自 **ZSDesk**，按 MIT 许可证使用：

- 上游仓库：https://github.com/qiu7824/zsdesk
- 上游文件与本地对应关系：
  - `crates/zsdesk-windows/src/shell/icons.rs` 的缩略图分支与 `classify_alpha` /
    `classify_pixels` → `src/icon.rs` 的 `system_thumbnail` / `classify_pixels`
- 借用内容：先问 `LocalThumbnailCache`（`IThumbnailCache::GetThumbnail` + `WTS_EXTRACT`），
  拿不到再退回 `IShellItemImageFactory`；缓存位图按 `WTSAT_RGB` / 预乘 / 直通三档解释 alpha。
- 本地改动：上游的独立图标工作进程（`icons_worker.rs`、超时与回收策略）没有搬——Cabin 的
  图标加载本来就在 Shell 线程的后台任务里按批取，不需要再起子进程；alpha 判定简化为
  "有通道超过 alpha 即直通"，并补了单元测试。

## MIT License

Copyright (c) 2026 ZSDesk contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
