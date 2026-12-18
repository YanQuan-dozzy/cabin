//! 构建脚本：把 Windows App SDK 运行时准备成 self-contained，并处理国内网络环境。
//!
//! 三件事：
//! 1. **预置 nupkg**：`windows-reactor-setup` 把下载地址硬编码成 `www.nuget.org`，
//!    实测下载被限速到约 18 KB/s（164 MB 的包要下两个多小时）。而
//!    `nuget.azure.cn` 能跑满 2–3 MB/s。setup 的缓存目录是固定的，所以只要在它动手之前
//!    把包放到 `%LOCALAPPDATA%\windows-reactor-setup\temp\`，它就会跳过下载直接解包。
//! 2. 调 `as_self_contained()`：解包、复制 DLL 到 target、嵌入 manifest。
//! 3. 把 `crates/ui/assets/cabin.ico` 编进 exe 的资源段（资源管理器里 `cabin.exe` 的文件图标）。
//!
//! 包名与版本必须和 `windows-reactor-setup` 里写的一致，升级它时要同步改这里。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod manifest;

/// 与 windows-reactor-setup 0.100 里的常量保持一致。
const PACKAGES: [(&str, &str); 2] = [
    ("Microsoft.WindowsAppSDK.Runtime", "2.4.0"),
    ("Microsoft.Web.WebView2", "1.0.4078.44"),
];

fn main() {
    // 注入规则在 manifest.rs 里；改了它就要重跑构建脚本。
    println!("cargo:rerun-if-changed=manifest.rs");
    ensure_runtime_packages();
    windows_reactor_setup::as_self_contained();
    declare_long_paths();
    embed_icon();
}

/// 在 setup 生成的 manifest 里声明 `longPathAware`。
///
/// 只是**声明**：Win32 文件 / 目录函数要真正接受 260 以上的路径，还要求注册表
/// `HKLM\SYSTEM\CurrentControlSet\Control\FileSystem\LongPathsEnabled=1`，且 Shell
/// 命名空间解析不在该声明的保证范围内。这里不碰 `vendor/windows-reactor`，也不给
/// 路径 API 加 `\\?\`，长路径行为需实机验证。
///
/// 判定与插入都在 `manifest.rs` 里：元素按局部名比较（`<ws2:windowsSettings>` 也算），
/// 不再假定 setup 写出的标签没有前缀。规则本身由 `app/tests/manifest_injection.rs` 覆盖。
fn declare_long_paths() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR 由 cargo 提供"));
    let manifest_path = out.join("app.manifest");
    let Ok(text) = fs::read_to_string(&manifest_path) else {
        println!(
            "cargo:warning=找不到 {}，未声明 longPathAware（长路径仍需注册表与实机验证）",
            manifest_path.display()
        );
        return;
    };
    let Some(injected) = manifest::declare_long_paths_in(&text) else {
        println!("cargo:warning=manifest 里没有 </assembly>，未声明 longPathAware");
        return;
    };
    if injected == text {
        // setup 已经带上了声明：不重写文件，免得每次构建都动 manifest 的时间戳。
        return;
    }
    if let Err(error) = fs::write(&manifest_path, injected) {
        println!(
            "cargo:warning=写入 {} 失败（{error}），未声明 longPathAware",
            manifest_path.display()
        );
    }
}

/// 把应用图标写进 exe 资源段。
///
/// 为什么不用第三方 crate：Windows SDK 的 `rc.exe` 能直接编译一行 `.rc`，
/// 生成的 `.res` 又是 MSVC 链接器的原生输入（`cargo:rustc-link-arg-bins` 透传即可）。
/// 找不到 SDK 时只告警不失败——和运行时准备一样，缺工具不该让整个构建挂掉，
/// 只是资源管理器里 `cabin.exe` 会退回默认图标。
fn embed_icon() {
    // 无条件声明依赖：改了图标就要重跑构建脚本，否则资源段还是旧的。
    println!("cargo:rerun-if-changed=../crates/ui/assets/cabin.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=未找到 Windows SDK 的 rc.exe，cabin.exe 将不带图标资源");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR 由 cargo 提供"));
    let icon = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("crates")
        .join("ui")
        .join("assets")
        .join("cabin.ico");
    if !icon.is_file() {
        println!("cargo:warning=找不到图标 {}，跳过 exe 图标", icon.display());
        return;
    }

    let rc_file = out.join("cabin.rc");
    let res_file = out.join("cabin.res");
    // .rc 的字符串里反斜杠是转义符（`\a` 会变成响铃），路径里的 `\` 必须成对写，
    // 否则 rc 会报 "file not found: ...cabinpp..." 这种诡异的截断路径。
    let icon_text = icon.to_string_lossy().replace('\\', "\\\\");
    if fs::write(&rc_file, format!("1 ICON \"{icon_text}\"\n")).is_err() {
        println!("cargo:warning=无法写入 {}", rc_file.display());
        return;
    }

    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status();
    match status {
        Ok(status) if status.success() => {
            // .res 作为链接器输入：与 .obj 一样参与资源段的合并。
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
        }
        Ok(status) => println!("cargo:warning=rc.exe 失败（{status}），exe 不带图标"),
        Err(error) => println!("cargo:warning=无法运行 rc.exe：{error}"),
    }
}

/// 定位 `rc.exe`：优先开发者命令行的环境变量，其次扫 Windows Kits 的最新版本。
fn find_rc() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("WindowsSdkVerBinPath") {
        let candidate = PathBuf::from(dir).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => "x64",
    };
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<String> = fs::read_dir(kits)
        .ok()?
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    // 版本号是 `10.0.26100.0` 这种定宽十进制，字典序恰好等于版本序。
    versions.sort();
    versions
        .into_iter()
        .rev()
        .map(|version| kits.join(version).join(arch).join("rc.exe"))
        .find(|path| path.is_file())
}

fn ensure_runtime_packages() {
    let Some(temp) = cache_dir() else {
        println!("cargo:warning=无法确定 LOCALAPPDATA，跳过运行时预置");
        return;
    };
    if fs::create_dir_all(&temp).is_err() {
        println!("cargo:warning=无法创建 {}", temp.display());
        return;
    }

    for (name, version) in PACKAGES {
        let target = temp.join(format!("{name}.{version}.nupkg"));
        if valid_package(&target) {
            continue;
        }
        let _ = fs::remove_file(&target);

        let lower = name.to_ascii_lowercase();
        let mirror = format!(
            "https://nuget.azure.cn/v3-flatcontainer/{lower}/{version}/{lower}.{version}.nupkg"
        );
        let official = format!("https://www.nuget.org/api/v2/package/{name}/{version}");

        if download(&mirror, &target) || download(&official, &target) {
            println!("cargo:warning=已获取 {name} {version}");
        } else {
            println!("cargo:warning=无法下载 {name} {version}，构建可能缺少运行时文件");
        }
    }
}

fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("windows-reactor-setup").join("temp"))
}

/// 包存在且不是"下载失败留下的 0 字节文件"。
fn valid_package(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.len() > 1024 * 1024)
        .unwrap_or(false)
}

fn download(url: &str, dest: &Path) -> bool {
    // 用系统自带的 curl.exe（Win10 1803+ 都有），省一个 HTTP 依赖
    let Some(curl) = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("curl.exe"))
        .filter(|path| path.is_file())
    else {
        return false;
    };

    let status = Command::new(curl)
        .args(["-sSfL", "--max-time", "600", "-o"])
        .arg(dest)
        .arg(url)
        .status();

    match status {
        Ok(status) if status.success() && valid_package(dest) => true,
        _ => {
            let _ = fs::remove_file(dest);
            false
        }
    }
}
