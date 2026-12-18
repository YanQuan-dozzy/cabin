# 第三方代码声明

本 crate 的 NTFS 索引底座移植自 **ZSDesk**，按 MIT 许可证使用：

- 上游仓库：https://github.com/qiu7824/zsdesk
- 上游文件与本地对应关系：
  - `crates/zsdesk-app/src/fast_search/ntfs.rs` → `src/usn.rs`
  - `crates/zsdesk-app/src/fast_search/native_scan.rs` → `src/native.rs`
  - `crates/zsdesk-app/src/fast_search/metadata.rs` → `src/index.rs`
  - `crates/zsdesk-app/src/fast_search/native.rs` 的 `build_volume` → `src/volume.rs`
  - `crates/zsdesk-app/src/folder_size_data.rs` → `src/folder_size.rs`（可取消的文件夹大小扫描：
    名称代理重解析点识别、目录身份校验、显式栈与层级上限）
- 本地改动：错误类型由 `anyhow` 改为标准库 `Box<dyn Error + Send + Sync>`
  （`folder_size` 用自己的 `SizeError` 区分"取消"与"读失败"）；去掉索引快照与
  Everything 外部引擎分支；`folder_size` 去掉上游"最多两路并发"的许可计数（只有详细信息
  窗格一个调用方）；补中文文档、`SAFETY` 注释与测试。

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
