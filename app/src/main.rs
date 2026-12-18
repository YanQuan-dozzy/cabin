//! Cabin —— 与 Windows 原生资源管理器对齐的 Rust 文件管理器。
//!
//! 这一层只做三件事：分配器、错误出口、把控制权交给视图组件。
//! 任何业务逻辑都不应该出现在这里。

// Release 下不弹控制台；Debug 保留，方便看 panic 与日志。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use cabin_ui::{ExplorerView, Startup};
use windows_reactor::App;

mod crash;

#[cfg(test)]
#[test]
fn winui_tab_drag_passes_a_boxed_pointer_event_handler() {
    windows_reactor::test::verify_tab_drag_handler_boxing();
}

/// Windows 上多线程小对象分配比默认分配器快 2–3 倍，目录枚举会大量分配 `Entry`。
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // 第一件事：装上崩溃日志钩子。后面任何一步 panic 都会留下现场。
    crash::install();

    // 命令行：`cabin.exe [--new-window] [目录]...`，并认资源管理器的
    // `/select,` / `/n` / `/e` / `/root,` 等开关（规则见 `cabin_core::cli`）。
    // 相对路径按当前目录转绝对（`absolute` 不要求路径存在，错误态由 UI 负责提示）。
    let options = cabin_core::cli::parse(std::env::args_os().skip(1));
    let absolute = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
        paths
            .into_iter()
            .map(|path| std::path::absolute(&path).unwrap_or(path))
            .collect()
    };
    let request = options.request();
    let request = cabin_core::cli::OpenRequest {
        paths: absolute(request.paths),
        select: absolute(request.select),
    };

    // 单实例：已有窗口且没有要求新窗口时，把请求交给它后直接退出。
    // 互斥体在进程退出时由系统回收，所以 `is_first_instance()` 必须在转发之前调用。
    let first = cabin_shell_win::is_first_instance();
    if !options.new_window && !first {
        if cabin_shell_win::forward_open_request(&request) {
            return;
        }
        // 第一个实例正在退出（或服务没起来）：按普通启动继续，但不再起服务——
        // 否则两个进程各有一个同名的服务窗口，后续转发会落到哪一个不确定。
    } else if first {
        if let Err(error) = cabin_shell_win::start_instance_server() {
            // 服务起不来只影响"第二次启动时复用窗口"，不影响本次使用。
            eprintln!("单实例服务启动失败：{error}");
        }
    }

    // 会话文件按进程分开：主实例继续用 session.txt，`--new-window` 起的二次进程
    // 用 session-<pid>.txt，避免两个进程整份互相覆盖。
    cabin_ui::scope_session_to_process(first);

    // OLE 是拖放（`SHCreateDataObject` / `SHDoDragDrop`）的前提，必须在 UI 线程初始化。
    // 失败不致命：拖放不可用，其余功能照常。
    // SAFETY: 在本线程第一次初始化 OLE，退出前配对 `OleUninitialize`。
    let ole = unsafe { windows::Win32::System::Ole::OleInitialize(None) };
    if ole.is_err() {
        eprintln!("OLE 初始化失败，拖放不可用：{ole:?}");
    }

    // 命令行不带窗口位置：第一次启动的位置由会话文件 / settings.txt 决定（见 `create`）。
    let startup = Startup::launch(request, options.issues);
    if let Err(error) = App::run_component::<ExplorerView>(startup) {
        // 起窗失败最常见的原因是缺少 Windows App Runtime。release 下没有控制台，
        // 所以除了 eprintln 还要弹一个消息框。
        let message = format!("Cabin 无法启动：\n{error}");
        eprintln!("{message}");
        show_error(&message);
    }

    if ole.is_ok() {
        // SAFETY: 与本函数开头的 `OleInitialize` 配对。
        unsafe { windows::Win32::System::Ole::OleUninitialize() };
    }
}

fn show_error(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::HSTRING;

    let text = HSTRING::from(message);
    let caption = HSTRING::from("Cabin");
    // SAFETY: 两个 HSTRING 在调用期间存活；hwnd 传 None 表示无父窗口。
    unsafe {
        MessageBoxW(
            None,
            windows::core::PCWSTR(text.as_ptr()),
            windows::core::PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}
