# 第三方代码声明 / Third-Party Notices

Cabin 以 MIT 许可证发布。项目中包含或使用的第三方代码按各自的许可证分发，原版权归各自作者所有。

Cabin is released under the MIT License. Third-party code included in or used by this project remains under its own license; copyright belongs to the respective authors.

| 组件 / Component | 位置 / Location | 许可证 / License | 说明 / Notes |
|---|---|---|---|
| `windows-reactor` 0.108.0（修改副本） | `vendor/windows-reactor/` | MIT OR Apache-2.0 | 来源 `microsoft/windows-rs`，包含本地补丁，详见 `vendor/README.md` 与 `vendor/windows-reactor/license-*` |
| ZSDesk 移植代码（NTFS 索引底座） | `crates/fs-win/src/` | MIT | 详见 `crates/fs-win/THIRD-PARTY-NOTICES.md` |
| ZSDesk 移植代码（缩略图取图顺序与 alpha 判定） | `crates/shell-win/src/` | MIT | 详见 `crates/shell-win/THIRD-PARTY-NOTICES.md` |
| Rust crate 依赖 | `Cargo.toml` / `Cargo.lock` | 各包自带 | 主要为 `windows`、`windows-core`、`windows-collections`、`crossbeam-channel`、`tracing`、`mimalloc`、`windows-reactor-setup` |

测试素材 `fixtures/FT-Fixture/` 为合成演示内容（占位文本、生成的归档文件与示例图片），仅用于本地测试与界面验证，不随产品分发。
