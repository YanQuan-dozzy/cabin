//! 资源管理器截图采集器（零依赖，直接调 Win32）
//!
//! 用法：
//!   shot --out <目录> --fixture <素材根目录> [--only A01,D01] [--client 1280x800]
//!
//! 每张图输出两份：
//!   <id>-<slug>-full.png    整窗（含 Mica / 圆角，不含投影）
//!   <id>-<slug>-client.png  客户区（精确 client 尺寸，用于量几何）

#![allow(non_snake_case, non_camel_case_types, clippy::upper_case_acronyms)]

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

mod actions;
mod capture;
mod ffi;
mod input;

use actions::*;
use capture::*;
use ffi::*;
use input::*;

// ---------------------------------------------------------------- main

pub(crate) fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter()
        .position(|x| x == name)
        .and_then(|i| a.get(i + 1).cloned())
}

pub(crate) fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    // 扫描线：打印某列自 y0 到 y1 的像素颜色，用来精确定位控件的行位置
    if std::env::args().any(|a| a == "--scan") {
        let v: Vec<i32> = arg("--scan")
            .unwrap_or_default()
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        if v.len() != 3 {
            eprintln!("用法: --scan x,y0,y1");
            std::process::exit(1);
        }
        unsafe {
            let dc = GetDC(0);
            for y in v[1]..=v[2] {
                let c = GetPixel(dc, v[0], y);
                let (r, g, b) = ((c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8);
                println!("y={y:3} #{r:02X}{g:02X}{b:02X}");
            }
            ReleaseDC(0, dc);
        }
        return;
    }

    // 1:1 抓屏幕某一区域，用来量像素坐标（不受 ViewImage 缩放影响）
    if std::env::args().any(|a| a == "--grab") {
        let spec = arg("--grab").unwrap_or_default();
        let n: Vec<i32> = spec
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        if n.len() != 4 {
            eprintln!("用法: --grab x,y,w,h --out file.png");
            std::process::exit(1);
        }
        let out = arg("--out").unwrap_or_else(|| "grab.png".into());
        match grab(n[0], n[1], n[2], n[3]) {
            Some(b) => {
                let _ = save_png(&b, Path::new(&out));
                println!("saved {out} ({}x{})", b.w, b.h);
            }
            None => {
                eprintln!("抓取失败");
                std::process::exit(1);
            }
        }
        return;
    }

    // 探针模式：开窗 → 导航 → 点击一次 → 抓图，用来摸清功能区坐标
    if std::env::args().any(|a| a == "--grab-window") {
        let needle = arg("--grab-window").unwrap_or_default();
        if needle.is_empty() {
            eprintln!("用法: --grab-window \"标题片段\" --out file.png");
            std::process::exit(2);
        }
        let out = arg("--out").unwrap_or_else(|| "grab.png".into());
        let Some((hwnd, title)) = titled_windows()
            .into_iter()
            .find(|(_, title)| title.contains(&needle))
        else {
            eprintln!("未找到标题含 {needle:?} 的窗口");
            std::process::exit(2);
        };
        println!("抓取窗口: {title}");
        unsafe {
            SetForegroundWindow(hwnd);
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
        match print_window(hwnd) {
            Some(bmp) => {
                if let Err(e) = save_png(&bmp, Path::new(&out)) {
                    eprintln!("保存失败: {e}");
                    std::process::exit(1);
                }
                println!("已保存 {out}（{}x{}）", bmp.w, bmp.h);
            }
            None => {
                eprintln!("PrintWindow 失败");
                std::process::exit(1);
            }
        }
        return;
    }

    // 输入注入：给任意窗口灌滚轮 / 按键，用来验证"滚动是否真的工作"
    //
    // 为什么用 `SendInput` 而不是 `PostMessage(WM_MOUSEWHEEL)`：WinUI 3 走输入线程的
    // `PointerWheelChanged` 路由，投递消息不会进入它的输入队列，只有真实输入事件才会。
    if std::env::args().any(|a| a == "--input") {
        let needle = arg("--input").unwrap_or_default();
        if needle.is_empty() {
            eprintln!("用法: --input \"标题片段\" --at x,y [--wheel -120 --times 5] [--key 0x28 --times 3]");
            std::process::exit(2);
        }
        let Some((hwnd, title)) = titled_windows()
            .into_iter()
            .find(|(_, title)| title.contains(&needle))
        else {
            eprintln!("未找到标题含 {needle:?} 的窗口");
            std::process::exit(2);
        };
        let times: i32 = arg("--times")
            .unwrap_or_else(|| "1".into())
            .parse()
            .unwrap_or(1);
        unsafe {
            SetForegroundWindow(hwnd);
        }
        std::thread::sleep(std::time::Duration::from_millis(400));

        if let Some(at) = arg("--at") {
            let v: Vec<i32> = at
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            if v.len() == 2 {
                // 传的是客户区坐标，换算成屏幕坐标
                let mut pt = POINT { x: v[0], y: v[1] };
                unsafe {
                    ClientToScreen(hwnd, &mut pt);
                    SetCursorPos(pt.x, pt.y);
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }

        if std::env::args().any(|a| a == "--click") {
            unsafe {
                mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
                std::thread::sleep(std::time::Duration::from_millis(40));
                mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            println!("已点击 {title}");
        }

        if let Some(w) = arg("--wheel") {
            let delta: u32 = w.parse().unwrap_or(-120i32) as u32;
            for _ in 0..times {
                unsafe {
                    mouse_event(MOUSEEVENTF_WHEEL, 0, 0, delta, 0);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            println!("已向 {title} 发送滚轮 {times} 次（delta={w}）");
        }

        if let Some(k) = arg("--key") {
            let vk = parse_vk(&k);
            for _ in 0..times {
                unsafe {
                    keybd_event(vk, 0, 0, 0);
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
                }
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
            println!("已向 {title} 发送按键 0x{vk:02X} {times} 次");
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
        return;
    }

    // 按十进制句柄抓窗口（E2E 用：窗口标题会随目录变化，按句柄最稳）
    if std::env::args().any(|a| a == "--grab-hwnd") {
        let Some(hwnd) = arg("--grab-hwnd").and_then(|v| v.trim().parse::<isize>().ok()) else {
            eprintln!("用法: --grab-hwnd <十进制句柄> --out file.png");
            std::process::exit(2);
        };
        let out = arg("--out").unwrap_or_else(|| "grab.png".into());
        match print_window(hwnd) {
            Some(bmp) => {
                if let Err(e) = save_png(&bmp, Path::new(&out)) {
                    eprintln!("保存失败: {e}");
                    std::process::exit(1);
                }
                println!("已保存 {out}（{}x{}）", bmp.w, bmp.h);
            }
            None => {
                eprintln!("PrintWindow 失败");
                std::process::exit(1);
            }
        }
        return;
    }

    // 脚本化输入：给指定窗口发组合键与 Unicode 文本（E2E 驱动用）
    if std::env::args().any(|a| a == "--send") {
        send_mode();
        return;
    }

    if std::env::args().any(|a| a == "--probe") {
        probe();
        return;
    }

    // 列出现有资源管理器窗口（排查"导航失败"这类问题）
    if std::env::args().any(|a| a == "--windows") {
        for h in cabinet_windows() {
            println!("{:>10}  {}", h as isize, window_title(h));
        }
        return;
    }

    // 关掉遗留的资源管理器窗口，避免它们抢走前台/键盘输入
    if std::env::args().any(|a| a == "--close-all") {
        let all = cabinet_windows();
        for h in &all {
            unsafe { PostMessageW(*h, WM_CLOSE, 0, 0) };
        }
        sleep(Duration::from_millis(900));
        println!("已关闭 {} 个窗口，剩余 {}", all.len(), cabinet_windows().len());
        return;
    }

    let fixture = arg("--fixture").unwrap_or_else(|| "fixtures/FT-Fixture".into());
    let out = arg("--out").unwrap_or_else(|| "target/shots/local".into());
    let only = arg("--only");
    let ribbon = std::env::args().any(|a| a == "--ribbon");
    let cli = arg("--client").unwrap_or_else(|| "1280x800".into());
    let (cw, ch) = {
        let mut it = cli.split('x');
        let a = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(1280);
        let b = it.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(800);
        (a, b)
    };

    let fx = PathBuf::from(&fixture);
    let j = |s: &str| fx.join(s).to_string_lossy().to_string();

    let plan = vec![
        Shot { id: "A01", slug: "this-pc", path: "shell:MyComputerFolder".into(), zoom: 0, expect: "此电脑", actions: &[], dialog: None, dialog_click: None },
        Shot { id: "A02", slug: "details-view", path: j("01-常规"), zoom: 0, expect: "01-常规", actions: &[], dialog: None, dialog_click: None },
        Shot { id: "A03", slug: "empty-folder", path: j("08-空目录"), zoom: 0, expect: "08-空目录", actions: &[], dialog: None, dialog_click: None },
        Shot { id: "D01", slug: "large-icons", path: j("03-图标矩阵"), zoom: 9, expect: "03-图标矩阵", actions: &[], dialog: None, dialog_click: None },
        Shot { id: "D02", slug: "list-view", path: j("02-命名边界"), zoom: 1, expect: "02-命名边界", actions: &[], dialog: None, dialog_click: None },
        Shot { id: "D06", slug: "thumbs", path: j("04-缩略图"), zoom: 9, expect: "04-缩略图", actions: &[], dialog: None, dialog_click: None },
        // --- 交互态：靠定点点击与菜单键 ---
        Shot {
            id: "D05", slug: "row-selected", path: j("01-常规"), zoom: 0, expect: "01-常规",
            actions: &[Action::Click(300, 243)], dialog: None, dialog_click: None,
        },
        Shot {
            id: "E01", slug: "multi-select", path: j("01-常规"), zoom: 0, expect: "01-常规",
            actions: &[Action::Click(300, 243), Action::CtrlClick(300, 264), Action::CtrlClick(300, 306)],
            dialog: None, dialog_click: None,
        },
        Shot {
            id: "E02", slug: "inline-rename", path: j("01-常规"), zoom: 0, expect: "01-常规",
            actions: &[Action::Click(300, 306), Action::Keys(&[0x71])], dialog: None, dialog_click: None,
        },
        Shot {
            id: "E04", slug: "context-menu", path: j("01-常规"), zoom: 0, expect: "01-常规",
            actions: &[Action::Click(300, 243), Action::Keys(&[0x10, 0x79])], dialog: None, dialog_click: None,
        },
        // --- 独立对话框：选中后 Alt+Enter 打开属性页，单独抓 -dialog.png ---
        Shot {
            id: "F01", slug: "properties", path: j("01-常规"), zoom: 0, expect: "01-常规",
            actions: &[Action::Click(300, 306), Action::Keys(&[VK_MENU as u16, VK_RETURN])],
            dialog: Some("属性"), dialog_click: None,
        },
        Shot {
            id: "F02", slug: "props-details", path: j("01-常规"), zoom: 0, expect: "01-常规",
            actions: &[Action::Click(300, 306), Action::Keys(&[VK_MENU as u16, VK_RETURN])],
            dialog: Some("属性"), dialog_click: Some((144, 52)),
        },
    ];

    let out_dir = PathBuf::from(&out);
    if let Err(e) = fs::create_dir_all(&out_dir) {
        eprintln!("建目录失败: {e}");
        std::process::exit(1);
    }

    println!("os   : {}", version_string());
    println!("out  : {}", out_dir.display());
    println!("client: {cw}x{ch} (DIP)");

    let mut metas: Vec<Meta> = Vec::new();
    let mut ribbon_done = false;
    for s in &plan {
        if let Some(f) = &only {
            if !f.split(',').any(|x| x.trim() == s.id) {
                continue;
            }
        }
        if !s.path.starts_with("shell:") && !Path::new(&s.path).exists() {
            println!("skip {} {} —— 路径不存在: {}", s.id, s.slug, s.path);
            continue;
        }
        match take(s, &out_dir, cw, ch, ribbon && !ribbon_done) {
            Ok(m) => {
                println!(
                    "ok   {} {:<14} full={}x{} client={}x{} dpi={}",
                    m.id, m.slug, m.full.0, m.full.1, m.client.0, m.client.1, m.dpi
                );
                metas.push(m);
                ribbon_done = true;
            }
            Err(e) => println!("fail {} {} —— {}", s.id, s.slug, e),
        }
    }

    let mut js = String::from("{\n");
    js.push_str(&format!(
        "  \"os\": \"{}\",\n  \"clientDip\": \"{}x{}\",\n  \"shots\": [\n",
        version_string(),
        cw,
        ch
    ));
    for (i, m) in metas.iter().enumerate() {
        js.push_str(&format!(
            "    {{ \"id\": \"{}\", \"slug\": \"{}\", \"path\": \"{}\", \"dpi\": {}, \"client\": [{}, {}], \"full\": [{}, {}], \"dialog\": {}, \"files\": [\"{}\", \"{}\", \"{}\", \"{}\"] }}{}\n",
            m.id,
            m.slug,
            m.path.replace('/', "\\").replace('\\', "\\\\"),
            m.dpi,
            m.client.0,
            m.client.1,
            m.full.0,
            m.full.1,
            match m.dialog {
                Some((w, h)) => format!("[{w}, {h}]"),
                None => "null".to_string(),
            },
            m.file_full,
            m.file_client,
            m.file_popup,
            m.file_dialog,
            if i + 1 < metas.len() { "," } else { "" }
        ));
    }
    js.push_str("  ]\n}\n");
    let meta_path = out_dir.join("meta.json");
    let _ = fs::write(&meta_path, js);

    println!("\n{} 张，meta: {}", metas.len(), meta_path.display());
    if metas.is_empty() {
        std::process::exit(2);
    }
}
