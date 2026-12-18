# windows-reactor（vendored，已打补丁）

来源：crates.io `windows-reactor 0.108.0`（上游 `microsoft/windows-rs`，MIT OR Apache-2.0）。
本目录是原样源码加上本项目必需的原生补丁，不要在这里做业务改动。

## 为什么必须 vendor

1. 上游用 `windows_core::link!` 静态导入了
   `api-ms-win-appmodel-runtime-l1-1-5.dll!AddPackageDependency` 等导出。
   这些导出只在 Windows 11 上存在，Windows 10 19045 没有，进程会在加载阶段
   以 `STATUS_ENTRYPOINT_NOT_FOUND (0xC0000139)` 退出，连 `main` 都进不去。
   补丁改为 `LoadLibraryW` + `GetProcAddress` 运行时解析，解析失败时返回错误，
   让 bootstrap 走“运行时未安装”的提示分支。
2. 上游缺少本项目对齐原生资源管理器所需的能力，补丁补充了：
   - `ElementRef<TextBox>::request_select_all()` / `request_select_range(start, length)`：
     进入编辑态后整段或按范围选中；
   - `ElementRef<TextBox>::request_remove_delete_button()`：移除模板自带的“清空”按钮；
   - `TabViewItem::icon_source`：标签头的文件夹小图标；
   - `TabViewItem::on_file_drag_hover` 与 `TabViewItem::on_middle_click` 事件；
   - 原生拖放源：`UIElement::SetCanDrag` / `DragStarting`、`IDragStartingEventArgs`、
     `Border::can_drag` 与 `drag_source` 钩子；
   - 全屏切换：`IAppWindow` vtable 中的 `SetPresenterByKind` 函数指针。

   这些补丁的 `usize` 占位改成函数指针时**不能改变字段顺序**（vtable / 结构布局由元数据固定）。

搜索 `[cabin patch]` 可定位全部改动点。

## 升级流程

1. 替换为新版本源码后先构建并运行，确认 exe 不再静态导入 `AddPackageDependency`
   （可用 `dumpbin /imports` 检查）。
2. 若上游已修复导入问题，仍需保留上述能力补丁；若上游补齐了某项能力，再移除对应补丁。
3. 所有补丁完成后在 Windows 10 19045 与 Windows 11 上各启动一次验证。

许可证见 `license-mit` 与 `license-apache-2.0`。
