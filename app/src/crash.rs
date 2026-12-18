//! 崩溃日志：`panic` 时把现场写到本地文件，主线程崩溃再补一个提示框。
//!
//! 为什么不做"上报"：本项目没有服务端，也不该在用户不知情时外发数据。
//! "崩溃上报"先落成**可提交的本地日志**——用户把文件贴到 issue 里即可。
//!
//! 两个约束：
//! - **只在主线程弹框**：panic 可能发生在 Shell STA / 目录监听等后台线程，从那些线程
//!   弹模态框会把别的线程卷进同步消息；
//! - **只报一次**：日志格式化或弹框本身再 panic 时不能递归。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 最多保留多少份崩溃日志；超出的按文件名（时间戳递增）删最旧。
const KEEP_LOGS: usize = 10;

/// 安装全局 panic 钩子。入口第一件事调用。
pub fn install() {
    let main_thread = std::thread::current().id();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        static REPORTING: AtomicBool = AtomicBool::new(false);
        if REPORTING.swap(true, Ordering::SeqCst) {
            // 已经在写日志 / 弹框时又 panic：只交给原钩子，不再递归。
            previous(info);
            return;
        }
        let path = write_report(info);
        // 保留原有输出（debug 下控制台能看到，测试里也不会丢信息）。
        previous(info);
        if std::thread::current().id() == main_thread {
            if let Some(path) = path {
                show_message(&path);
            }
        }
    }));
}

/// 写一份日志，返回文件路径。目录都建不出来时返回 `None`（不能让崩溃处理再崩一次）。
fn write_report(info: &std::panic::PanicHookInfo<'_>) -> Option<PathBuf> {
    let dir = crash_dir()?;
    std::fs::create_dir_all(&dir).ok()?;

    let message = payload_message(info);
    let location = info
        .location()
        .map(|location| format!("{}:{}", location.file(), location.line()));
    let thread = std::thread::current().name().map(str::to_string);
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let text = report_text(&message, thread.as_deref(), location.as_deref(), &backtrace);

    let path = dir.join(format!(
        "crash-{}-{}.log",
        timestamp(),
        std::process::id()
    ));
    let mut file = std::fs::File::create(&path).ok()?;
    file.write_all(text.as_bytes()).ok()?;
    prune(&dir);
    Some(path)
}

/// 一份崩溃日志的正文。拆成纯函数便于单测。
fn report_text(
    message: &str,
    thread: Option<&str>,
    location: Option<&str>,
    backtrace: &str,
) -> String {
    let mut text = String::new();
    text.push_str(&format!("Cabin {}\n", env!("CARGO_PKG_VERSION")));
    text.push_str(&format!("时间：{}\n", readable_time()));
    text.push_str(&format!("线程：{}\n", thread.unwrap_or("<未命名>")));
    text.push_str(&format!("位置：{}\n", location.unwrap_or("<未知>")));
    text.push_str(&format!("信息：{message}\n\n"));
    text.push_str("--- backtrace ---\n");
    text.push_str(backtrace);
    if !backtrace.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// panic payload 的文本：字符串就是原文，其它类型只能给出类型名。
fn payload_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(text) = info.payload().downcast_ref::<&str>() {
        return (*text).to_string();
    }
    if let Some(text) = info.payload().downcast_ref::<String>() {
        return text.clone();
    }
    "<非字符串 panic>".to_string()
}

fn crash_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("Cabin").join("crashes"))
}

/// 文件名用的本地时间：`20261118-153012`。读不到系统时间时退回 Unix 秒。
fn timestamp() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;

    // SAFETY: `GetLocalTime` 只写调用方提供的结构体，没有前置条件。
    let time = unsafe { GetLocalTime() };
    if time.wYear == 0 {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        return seconds.to_string();
    }
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}

/// 日志正文里的可读时间，比文件名多几项。
fn readable_time() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;

    // SAFETY: 同上，纯输出参数。
    let time = unsafe { GetLocalTime() };
    if time.wYear == 0 {
        return "<未知时间>".to_string();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        time.wYear,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        time.wMilliseconds
    )
}

/// 只留最近 `KEEP_LOGS` 份。文件名里带时间戳，按名字排序即按时间排序。
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("crash-") && name.ends_with(".log"))
        })
        .collect();
    if files.len() <= KEEP_LOGS {
        return;
    }
    files.sort();
    let remove = files.len() - KEEP_LOGS;
    for path in files.into_iter().take(remove) {
        let _ = std::fs::remove_file(path);
    }
}

/// 主线程崩溃后的最后提示：告诉用户日志在哪里，避免看起来"无提示消失"。
fn show_message(path: &Path) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{HSTRING, PCWSTR};

    let text = HSTRING::from(format!(
        "Cabin 遇到问题，已记录崩溃日志：\n{}\n\n请把该文件附到问题反馈里。",
        path.display()
    ));
    let caption = HSTRING::from("Cabin");
    // SAFETY: 两个 HSTRING 在调用期间存活；无父窗口。
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_contains_every_section() {
        let text = report_text(
            "boom",
            Some("cabin-shell-sta"),
            Some("crates/ui/src/explorer.rs:42"),
            "stack line",
        );
        assert!(text.contains("Cabin "));
        assert!(text.contains("线程：cabin-shell-sta"));
        assert!(text.contains("位置：crates/ui/src/explorer.rs:42"));
        assert!(text.contains("信息：boom"));
        assert!(text.contains("--- backtrace ---"));
        assert!(text.contains("stack line"));
    }

    #[test]
    fn report_falls_back_when_context_is_missing() {
        let text = report_text("boom", None, None, "");
        assert!(text.contains("线程：<未命名>"));
        assert!(text.contains("位置：<未知>"));
    }

    #[test]
    fn prune_keeps_only_the_newest_logs() {
        let dir = std::env::temp_dir().join(format!(
            "cabin-crash-prune-{}-{}",
            std::process::id(),
            timestamp()
        ));
        std::fs::create_dir_all(&dir).expect("应能建临时目录");
        for index in 0..(KEEP_LOGS + 3) {
            std::fs::write(dir.join(format!("crash-20260101-0000{index:02}.log")), b"x")
                .expect("应能写测试文件");
        }
        // 非 crash 文件不能被误删。
        std::fs::write(dir.join("keep-me.txt"), b"x").expect("应能写测试文件");

        prune(&dir);

        let mut logs: Vec<String> = std::fs::read_dir(&dir)
            .expect("应能读临时目录")
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .filter(|name| name.starts_with("crash-"))
            .collect();
        logs.sort();
        assert_eq!(logs.len(), KEEP_LOGS);
        // 最早的三份被删掉。
        assert!(!logs.contains(&"crash-20260101-000000.log".to_string()));
        assert!(logs.contains(&format!("crash-20260101-0000{}.log", KEEP_LOGS + 2)));
        assert!(dir.join("keep-me.txt").exists());

        std::fs::remove_dir_all(&dir).ok();
    }
}
