use crate::ffi::*;
use crate::capture::*;
use crate::input::*;
use crate::arg;
use std::ffi::c_void;
use std::path::PathBuf;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;


/// 给指定窗口发一串脚本化输入：`--keys CTRL+L --type "C:\x" --keys ENTER --wait 800`。
/// 参数按命令行出现顺序执行；每次调用都会先把目标窗口抢到前台。
pub(crate) fn send_mode() {
    let hwnd = if let Some(h) = arg("--hwnd").and_then(|v| v.trim().parse::<isize>().ok()) {
        h
    } else if let Some(pid) = arg("--pid").and_then(|v| v.trim().parse::<u32>().ok()) {
        match window_by_pid(pid) {
            Some(h) => h,
            None => {
                eprintln!("未找到 pid {pid} 的主窗口");
                std::process::exit(2);
            }
        }
    } else {
        eprintln!("用法: --send --hwnd <十进制> [--keys CTRL+L] [--type 文本] [--wait 毫秒] ...");
        std::process::exit(2);
    };

    if !force_foreground(hwnd) {
        eprintln!("抢不到前台，发送可能打不进目标窗口");
    }
    sleep(Duration::from_millis(200));

    let args: Vec<String> = std::env::args().collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--keys" => {
                i += 1;
                if let Some(spec) = args.get(i) {
                    tap_combo(spec);
                }
            }
            "--type" => {
                i += 1;
                if let Some(text) = args.get(i) {
                    type_text(text);
                    sleep(Duration::from_millis(120));
                }
            }
            "--wait" => {
                i += 1;
                let ms = args
                    .get(i)
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(300);
                sleep(Duration::from_millis(ms));
            }
            "--click" => {
                i += 1;
                if let Some(spec) = args.get(i) {
                    let point: Vec<i32> = spec
                        .split(',')
                        .filter_map(|s| s.trim().parse().ok())
                        .collect();
                    if point.len() == 2 {
                        // 传客户区坐标：WinUI 的焦点是点击给的，键盘事件才有接收者。
                        let mut pt = POINT {
                            x: point[0],
                            y: point[1],
                        };
                        unsafe {
                            ClientToScreen(hwnd, &mut pt);
                            SetCursorPos(pt.x, pt.y);
                        }
                        sleep(Duration::from_millis(90));
                        unsafe {
                            mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
                            sleep(Duration::from_millis(40));
                            mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
                        }
                        sleep(Duration::from_millis(250));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    println!("已向 hwnd {hwnd} 发送输入");
}


/// 探针：开窗 → 导航 → 在客户区坐标点一下 → 抓图。用来摸清功能区按钮位置。
pub(crate) fn probe() {
    let path = arg("--path").unwrap_or_default();
    let click = arg("--click").unwrap_or_else(|| "0,0".into());
    let out = arg("--out").unwrap_or_else(|| ".".into());
    let tag = arg("--tag").unwrap_or_else(|| "probe".into());
    let (cx, cy) = {
        let mut it = click.split(',');
        let a = it.next().and_then(|s| s.trim().parse::<i32>().ok()).unwrap_or(0);
        let b = it.next().and_then(|s| s.trim().parse::<i32>().ok()).unwrap_or(0);
        (a, b)
    };

    let before: HashSet<HWND> = cabinet_windows().into_iter().collect();
    Command::new("explorer.exe").arg("/n").spawn().expect("spawn");
    let (hwnd, _) = wait_window(&before, "", 9000).expect("窗口没出现");
    if !force_foreground(hwnd) {
        eprintln!("抢不到前台");
    }
    sleep(Duration::from_millis(300));
    if !path.is_empty() && !navigate(hwnd, &path) {
        eprintln!("导航失败");
    }
    if std::env::args().any(|a| a == "--ribbon") {
        tap_vk(&[VK_CONTROL as u16, 0x70]); // Ctrl+F1 展开功能区
        sleep(Duration::from_millis(700));
    }

    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let s = dpi as f32 / 96.0;
    unsafe {
        let mut wr = RECT::default();
        let mut cr = RECT::default();
        GetWindowRect(hwnd, &mut wr);
        GetClientRect(hwnd, &mut cr);
        SetWindowPos(
            hwnd,
            0,
            0,
            0,
            (1280.0 * s) as i32 + (wr.w() - cr.w()),
            (800.0 * s) as i32 + (wr.h() - cr.h()),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    sleep(Duration::from_millis(400));

    let mut o = POINT::default();
    unsafe { ClientToScreen(hwnd, &mut o) };
    if let Some(hv) = arg("--hover") {
        let mut it = hv.split(',');
        let hx = it.next().and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
        let hy = it.next().and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
        unsafe { SetCursorPos(o.x + hx, o.y + hy) };
        sleep(Duration::from_millis(600));
    } else if let Some(z) = arg("--zoom") {
        let n: i32 = z.parse().unwrap_or(0);
        // 把光标放到列表空白处，滚轮才会作用在文件视图上
        unsafe { SetCursorPos(o.x + (1280 * 45 / 100), o.y + (800 * 55 / 100)) };
        sleep(Duration::from_millis(250));
        ctrl_wheel(n, n > 0);
        sleep(Duration::from_millis(900));
    } else {
        println!("click screen=({},{})", o.x + cx, o.y + cy);
        click_at(o.x + cx, o.y + cy);
        sleep(Duration::from_millis(800));
    }

    if arg("--hover").is_none() {
        park_cursor();
        sleep(Duration::from_millis(250));
    }
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) };
    let p = PathBuf::from(out).join(format!("{tag}.png"));
    if let Some(b) = grab(r.left, r.top, r.w(), r.h()) {
        let _ = save_png(&b, &p);
        println!("saved {}  window=({},{}) {}x{}", p.display(), r.left, r.top, r.w(), r.h());
    }
    if std::env::args().any(|a| a == "--keep") {
        println!("保留窗口（用 --close-all 收尾）");
        return;
    }
    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    sleep(Duration::from_millis(250));
}

pub(crate) fn take(
    shot: &Shot,
    out: &Path,
    client_w: i32,
    client_h: i32,
    ribbon: bool,
) -> Result<Meta, String> {
    let before: HashSet<HWND> = cabinet_windows().into_iter().collect();

    // /n 只保证开新窗口；要去的目录一律靠地址栏导航
    Command::new("explorer.exe")
        .arg("/n")
        .spawn()
        .map_err(|e| format!("启动 explorer 失败: {e}"))?;

    let hwnd = match wait_window(&before, "", 9000) {
        Some((h, _)) => h,
        None => return Err("等不到新窗口".into()),
    };

    if !force_foreground(hwnd) {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        return Err("窗口抢不到前台（可能被其它窗口锁住），不抓".into());
    }
    sleep(Duration::from_millis(300));
    println!(
        "     dbg: hwnd={:?} fg={:?} title=「{}」 目标=「{}」",
        hwnd,
        unsafe { GetForegroundWindow() },
        window_title(hwnd),
        shot.path
    );

    // 地址栏导航偶尔会被前一次的遗留窗口吃掉按键，重试几次
    let mut nav_title = String::new();
    let mut nav_ok = false;
    for attempt in 1..=3 {
        if !navigate(hwnd, &shot.path) {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
            return Err("窗口抢不到前台，放弃发送路径".into());
        }
        nav_title = window_title(hwnd);
        if nav_title.contains(shot.expect) {
            nav_ok = true;
            break;
        }
        println!("     dbg: 第 {attempt} 次导航未生效（标题「{nav_title}」），重试");
        force_foreground(hwnd);
        sleep(Duration::from_millis(700));
    }
    if !nav_ok {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        return Err(format!(
            "导航后标题不符：期望含「{}」，实得「{}」",
            shot.expect, nav_title
        ));
    }

    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let scale = dpi as f32 / 96.0;
    let want_cw = (client_w as f32 * scale).round() as i32;
    let want_ch = (client_h as f32 * scale).round() as i32;

    unsafe {
        let mut wr = RECT::default();
        let mut cr = RECT::default();
        GetWindowRect(hwnd, &mut wr);
        GetClientRect(hwnd, &mut cr);
        let dw = wr.w() - cr.w();
        let dh = wr.h() - cr.h();
        SetWindowPos(
            hwnd,
            0,
            0,
            0,
            want_cw + dw,
            want_ch + dh,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    sleep(Duration::from_millis(350));

    if ribbon {
        // Ctrl+F1 是"开关"而非"展开"：只在功能区当前为收起态时使用 --ribbon。
        // 鼠标点击功能区页签可能不被响应，键盘是可靠通路。
        tap_vk(&[VK_CONTROL as u16, 0x70]);
        sleep(Duration::from_millis(900));
    }

    if shot.zoom != 0 && unsafe { GetForegroundWindow() } == hwnd {
        let mut o = POINT::default();
        unsafe { ClientToScreen(hwnd, &mut o) };
        unsafe { SetCursorPos(o.x + 560, o.y + 430) };
        sleep(Duration::from_millis(250));
        ctrl_wheel(shot.zoom, shot.zoom > 0);
        sleep(Duration::from_millis(700));
    }
    let base = format!("{}-{}", shot.id, shot.slug);

    // 动作执行前先记录现有顶层窗口，之后据此识别新弹出的对话框
    let before_dlg: HashSet<HWND> = top_windows().into_iter().collect();

    if !shot.actions.is_empty() {
        if unsafe { GetForegroundWindow() } != hwnd && !force_foreground(hwnd) {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
            return Err("动作执行前抢不到前台，放弃（否则按键会打进别的窗口）".into());
        }
        let mut o = POINT::default();
        unsafe { ClientToScreen(hwnd, &mut o) };
        for a in shot.actions {
            match a {
                Action::Click(x, y) => click_at(o.x + x, o.y + y),
                Action::CtrlClick(x, y) => {
                    unsafe { keybd_event(VK_CONTROL, vk_scan(VK_CONTROL as u16), 0, 0) };
                    sleep(Duration::from_millis(90));
                    click_at(o.x + x, o.y + y);
                    sleep(Duration::from_millis(90));
                    unsafe {
                        keybd_event(VK_CONTROL, vk_scan(VK_CONTROL as u16), KEYEVENTF_KEYUP, 0)
                    };
                }
                Action::Keys(k) => tap_vk(k),
                Action::Wait(ms) => sleep(Duration::from_millis(*ms)),
            }
            sleep(Duration::from_millis(320));
        }
    }

    // 独立对话框（属性页等）：单独抓一张，再关掉，免得挡住主窗口
    let mut dialog_file = String::new();
    let mut dialog_size: Option<(i32, i32)> = None;
    if let Some(expect) = shot.dialog {
        match wait_dialog(&before_dlg, expect, 8000) {
            Some(dlg) => {
                let cls = window_class(dlg);
                println!(
                    "     dbg: dialog「{}」class={} ",
                    window_title(dlg),
                    cls
                );
                if unsafe { GetForegroundWindow() } != dlg {
                    force_foreground(dlg);
                }
                sleep(Duration::from_millis(450));
                if let Some((cx, cy)) = shot.dialog_click {
                    let dr = frame_of(dlg);
                    click_at(dr.left + cx, dr.top + cy);
                    sleep(Duration::from_millis(700));
                }
                park_cursor();
                let dr = frame_of(dlg);
                let p_dlg = out.join(format!("{base}-dialog.png"));
                if let Some(b) = grab(dr.left, dr.top, dr.w(), dr.h()) {
                    dialog_size = Some((b.w, b.h));
                    if save_png(&b, &p_dlg).is_ok() {
                        dialog_file = p_dlg.file_name().unwrap().to_string_lossy().into();
                    }
                }
                unsafe { PostMessageW(dlg, WM_CLOSE, 0, 0) };
                sleep(Duration::from_millis(500));
                // 关掉对话框后主窗口要重新拿到前台
                force_foreground(hwnd);
                sleep(Duration::from_millis(300));
            }
            None => {
                unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                return Err(format!("等不到标题含「{expect}」的对话框"));
            }
        }
    }

    sleep(Duration::from_millis(400));
    let mut full_rect = RECT::default();
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut full_rect as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if hr != 0 {
        unsafe { GetWindowRect(hwnd, &mut full_rect) };
    }

    // 客户区
    let mut origin = POINT::default();
    let mut crect = RECT::default();
    unsafe {
        ClientToScreen(hwnd, &mut origin);
        GetClientRect(hwnd, &mut crect);
    }

    if unsafe { GetForegroundWindow() } != hwnd && !force_foreground(hwnd) {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        return Err("抓图前窗口失去前台，放弃（否则会拍到遮挡物）".into());
    }
    // 点文件区空白处取消误选；有交互动作时跳过，否则会清掉刚做的选中
    if shot.actions.is_empty() {
        let mut o = POINT::default();
        let mut cr = RECT::default();
        unsafe {
            ClientToScreen(hwnd, &mut o);
            GetClientRect(hwnd, &mut cr);
        }
        click_at(
            o.x + (cr.w() as f32 * 0.60) as i32,
            o.y + (cr.h() as f32 * 0.88) as i32,
        );
        sleep(Duration::from_millis(320));
    }

    park_cursor();
    sleep(Duration::from_millis(250));

    println!(
        "     dbg: full=({},{}) {}x{}  client=({},{}) {}x{}",
        full_rect.left,
        full_rect.top,
        full_rect.w(),
        full_rect.h(),
        origin.x,
        origin.y,
        crect.w(),
        crect.h()
    );
    let p_full = out.join(format!("{base}-full.png"));
    let p_client = out.join(format!("{base}-client.png"));

    let mut size_full = (0, 0);
    let mut size_client = (0, 0);

    let cap = full_rect;

    if let Some(b) = grab(cap.left, cap.top, cap.w(), cap.h()) {
        size_full = (b.w, b.h);
        save_png(&b, &p_full).map_err(|e| format!("写 PNG 失败: {e}"))?;
    } else {
        return Err("整窗抓取失败（可能被遮挡）".into());
    }

    if let Some(b) = grab(origin.x, origin.y, crect.w(), crect.h()) {
        size_client = (b.w, b.h);
        let _ = save_png(&b, &p_client);
    }

    // 弹出菜单（右键菜单等）单独导出，避免为了容下它而把桌面拍进来
    let mut popup_file = String::new();
    let menus = menu_rects();
    if let Some(first) = menus.first() {
        let mut u = *first;
        for r in &menus[1..] {
            u.left = u.left.min(r.left);
            u.top = u.top.min(r.top);
            u.right = u.right.max(r.right);
            u.bottom = u.bottom.max(r.bottom);
        }
        let p_pop = out.join(format!("{base}-popup.png"));
        if let Some(b) = grab(u.left, u.top, u.w(), u.h()) {
            let _ = save_png(&b, &p_pop);
            popup_file = p_pop.file_name().unwrap().to_string_lossy().into();
        }
    }

    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    sleep(Duration::from_millis(250));

    Ok(Meta {
        id: shot.id,
        slug: shot.slug,
        path: shot.path.clone(),
        dpi,
        client: size_client,
        full: size_full,
        file_full: p_full.file_name().unwrap().to_string_lossy().into(),
        file_client: p_client.file_name().unwrap().to_string_lossy().into(),
        file_popup: popup_file,
        file_dialog: dialog_file,
        dialog: dialog_size,
    })
}
