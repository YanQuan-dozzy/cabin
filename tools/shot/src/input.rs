use crate::ffi::*;
use crate::capture::*;
use std::thread::sleep;
use std::time::Duration;

// ---------------------------------------------------------------- 采集一张

/// 抓图前要做的交互动作（用于选中、重命名、右键菜单等交互态）
#[derive(Clone, Copy)]
pub(crate) enum Action {
    /// 客户区坐标左键单击
    Click(i32, i32),
    /// Ctrl+左键（多选）
    CtrlClick(i32, i32),
    /// 组合键
    Keys(&'static [u16]),
    /// 硬等待
    Wait(u64),
}

pub(crate) struct Shot {
    pub(crate) id: &'static str,
    pub(crate) slug: &'static str,
    pub(crate) path: String,
    pub(crate) zoom: i32,
    pub(crate) expect: &'static str,
    pub(crate) actions: &'static [Action],
    /// 动作执行后要抓的独立对话框：值是标题里应包含的子串（如 "属性"）。
    /// 对话框会被单独存成 `-dialog.png`，主窗口仍按原尺寸抓。
    pub(crate) dialog: Option<&'static str>,
    /// 对话框出现后在其内部点一下（相对窗口左上角的像素坐标），用于切页签
    pub(crate) dialog_click: Option<(i32, i32)>,
}

pub(crate) struct Meta {
    pub(crate) id: &'static str,
    pub(crate) slug: &'static str,
    pub(crate) path: String,
    pub(crate) dpi: u32,
    pub(crate) client: (i32, i32),
    pub(crate) full: (i32, i32),
    pub(crate) file_full: String,
    pub(crate) file_client: String,
    pub(crate) file_popup: String,
    pub(crate) file_dialog: String,
    pub(crate) dialog: Option<(i32, i32)>,
}

/// 把光标停到屏幕角落，避免悬停高亮污染截图
pub(crate) fn park_cursor() {
    unsafe {
        let w = GetSystemMetrics(0);
        let h = GetSystemMetrics(1);
        SetCursorPos(w - 3, h - 3);
    }
    sleep(Duration::from_millis(260));
}

/// Ctrl+滚轮改视图尺寸（绕开中文输入法对 Ctrl+Shift 的占用）
pub(crate) fn ctrl_wheel(notches: i32, up: bool) {
    unsafe {
        keybd_event(VK_CONTROL, vk_scan(VK_CONTROL as u16), 0, 0);
        sleep(Duration::from_millis(80));
        for _ in 0..notches.abs() {
            let d: u32 = if up { 120 } else { (-120i32) as u32 };
            mouse_event(0x0800, 0, 0, d, 0);
            sleep(Duration::from_millis(200));
        }
        sleep(Duration::from_millis(60));
        keybd_event(VK_CONTROL, vk_scan(VK_CONTROL as u16), KEYEVENTF_KEYUP, 0);
    }
}

/// 抢前台。后台进程默认无权设前台，先发一次 Alt 解锁，再不行用置顶兜一圈。
pub(crate) fn force_foreground(hwnd: HWND) -> bool {
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        if GetForegroundWindow() == hwnd {
            return true;
        }
        keybd_event(VK_MENU, 0, 0, 0);
        keybd_event(VK_MENU, 0, KEYEVENTF_KEYUP, 0);
        sleep(Duration::from_millis(80));
        SetForegroundWindow(hwnd);
        sleep(Duration::from_millis(300));
        if GetForegroundWindow() == hwnd {
            return true;
        }
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        sleep(Duration::from_millis(250));
        GetForegroundWindow() == hwnd
    }
}

pub(crate) fn vk_scan(vk: u16) -> u8 {
    unsafe { MapVirtualKeyW(vk as u32, 0) as u8 }
}

/// 用 keybd_event 发组合键（带扫描码，比只有 VK 的 SendInput 更被旧控件认）
pub(crate) fn tap_vk(keys: &[u16]) {
    unsafe {
        for k in keys {
            keybd_event(*k as u8, vk_scan(*k), 0, 0);
            sleep(Duration::from_millis(40));
        }
        for k in keys.iter().rev() {
            keybd_event(*k as u8, vk_scan(*k), KEYEVENTF_KEYUP, 0);
            sleep(Duration::from_millis(40));
        }
    }
}

/// 点一下空白处，把键盘焦点交给文件列表
#[allow(dead_code)]
pub(crate) fn click_at(x: i32, y: i32) {
    unsafe {
        SetCursorPos(x, y);
        sleep(Duration::from_millis(90));
        mouse_event(0x0002, 0, 0, 0, 0);
        sleep(Duration::from_millis(50));
        mouse_event(0x0004, 0, 0, 0, 0);
    }
}

/// 用 Unicode 方式逐字输入，中文路径也能打进去。
pub(crate) fn type_text(s: &str) {
    for unit in s.encode_utf16() {
        for up in [false, true] {
            let inp = INPUT {
                type_: INPUT_KEYBOARD,
                _pad: 0,
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
                _tail: [0; 8],
            };
            unsafe { SendInput(1, &inp, std::mem::size_of::<INPUT>() as i32) };
        }
        sleep(Duration::from_millis(6));
    }
}

/// Ctrl+L → 输入路径 → 回车。比 explorer 的命令行参数可靠得多。
pub(crate) fn navigate(hwnd: HWND, target: &str) -> bool {
    unsafe {
        if GetForegroundWindow() != hwnd {
            SetForegroundWindow(hwnd);
            sleep(Duration::from_millis(300));
            if GetForegroundWindow() != hwnd {
                return false;
            }
        }
    }
    tap_vk(&[VK_CONTROL as u16, VK_L]);
    sleep(Duration::from_millis(320));
    type_text(target);
    sleep(Duration::from_millis(260));
    tap_vk(&[VK_RETURN]);
    sleep(Duration::from_millis(950));
    true
}

// ------------------------------------------------- 脚本化输入（E2E 用）

/// 解析 `CTRL+SHIFT+C` / `F5` / `ENTER` 这类键位串里的单个 token。
pub(crate) fn vk_of(token: &str) -> Option<u16> {
    let t = token.trim().to_ascii_uppercase();
    let named = match t.as_str() {
        "CTRL" | "CONTROL" => VK_CONTROL as u16,
        "SHIFT" => VK_SHIFT as u16,
        "ALT" | "MENU" => VK_MENU as u16,
        "WIN" => 0x5B,
        "ENTER" | "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "TAB" => 0x09,
        "SPACE" => 0x20,
        "BACKSPACE" => 0x08,
        "DELETE" | "DEL" => 0x2E,
        "HOME" => 0x24,
        "END" => 0x23,
        "UP" => 0x26,
        "DOWN" => 0x28,
        "LEFT" => 0x25,
        "RIGHT" => 0x27,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    if t.len() == 1 {
        return Some(t.as_bytes()[0] as u16);
    }
    // F1–F24：`VK_F1` 连续排列，正好可以算。
    let n = t.strip_prefix('F')?.parse::<u16>().ok()?;
    (1..=24).contains(&n).then_some(0x70 + n - 1)
}

/// 按 `+` 拆组合键，按下顺序按下、反序释放。
pub(crate) fn tap_combo(spec: &str) {
    let keys: Vec<u16> = spec
        .split('+')
        .filter_map(|token| {
            let vk = vk_of(token);
            if vk.is_none() {
                eprintln!("未知按键：{token}");
            }
            vk
        })
        .collect();
    if !keys.is_empty() {
        tap_vk(&keys);
    }
}

pub(crate) struct PidPick {
    pub(crate) pid: u32,
    pub(crate) best: Option<(HWND, i32)>,
}

unsafe extern "system" fn enum_pid(h: HWND, p: isize) -> i32 {
    if IsWindowVisible(h) == 0 {
        return 1;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    let pick = unsafe { &mut *(p as *mut PidPick) };
    if pid != pick.pid {
        return 1;
    }
    // debug 构建的 cabin 还挂着一个控制台窗口，不能把它当主窗口。
    if window_class(h) == "ConsoleWindowClass" {
        return 1;
    }
    let mut r = RECT::default();
    if unsafe { GetWindowRect(h, &mut r) } == 0 || r.w() < 200 || r.h() < 150 {
        return 1;
    }
    let area = r.w() * r.h();
    if pick.best.is_none_or(|(_, best)| area > best) {
        pick.best = Some((h, area));
    }
    1
}

pub(crate) fn window_by_pid(pid: u32) -> Option<HWND> {
    let mut pick = PidPick { pid, best: None };
    unsafe { EnumWindows(Some(enum_pid), &mut pick as *mut _ as isize) };
    pick.best.map(|(h, _)| h)
}
