//! 按扩展名判定的文件类别：安装类动作与壁纸动作的可用性依据。
//!
//! 扩展名表与 Files 的 `FileExtensionHelpers` 对齐（只读事实性列表，不抄实现）：
//! 字体 `.fon/.otf/.ttc/.ttf`、证书 `.cer/.crt/.der/.pfx`、驱动 `.inf`、
//! 壁纸图片 `.png/.bmp/.jpg/.jpeg/.jfif/.gif/.tiff/.tif/.jxr`。
//! 放在 core 是为了让「按钮该不该亮」有纯逻辑单测，UI 不再散落 `ends_with`。

use std::path::Path;

fn has_extension(path: &Path, list: &[&str]) -> bool {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    list.iter().any(|candidate| candidate.eq_ignore_ascii_case(extension))
}

/// 字体文件：`.fon` / `.otf` / `.ttc` / `.ttf`。
pub fn is_font_file(path: &Path) -> bool {
    has_extension(path, &["fon", "otf", "ttc", "ttf"])
}

/// 证书文件：`.cer` / `.crt` / `.der` / `.pfx`。
pub fn is_certificate_file(path: &Path) -> bool {
    has_extension(path, &["cer", "crt", "der", "pfx"])
}

/// 驱动安装信息文件：`.inf`。
pub fn is_inf_file(path: &Path) -> bool {
    has_extension(path, &["inf"])
}

/// 可设为 Windows 桌面 / 锁屏背景或幻灯片播放的图片。
pub fn is_wallpaper_image(path: &Path) -> bool {
    has_extension(
        path,
        &["png", "bmp", "jpg", "jpeg", "jfif", "gif", "tiff", "tif", "jxr"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_extensions_match_files() {
        for name in ["a.ttf", "B.TTF", "c.otf", "d.ttc", "e.fon"] {
            assert!(is_font_file(Path::new(name)), "{name}");
        }
        for name in ["a.ttc2", "a.txt", "ttf", "a.ttf.bak", ".ttf"] {
            // `.ttf` 这种隐藏文件名在 Windows 上扩展名是 ttf，但 Rust 的 `Path::extension`
            // 对 `.ttf` 返回 `None`；这里按「没有主文件名不算字体」处理。
            assert!(!is_font_file(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn certificate_and_driver_extensions() {
        for name in ["a.cer", "b.CRT", "c.der", "d.pfx"] {
            assert!(is_certificate_file(Path::new(name)), "{name}");
        }
        assert!(!is_certificate_file(Path::new("a.pem")));
        assert!(is_inf_file(Path::new("driver.inf")));
        assert!(is_inf_file(Path::new("DRIVER.INF")));
        assert!(!is_inf_file(Path::new("driver.info")));
    }

    #[test]
    fn wallpaper_extensions() {
        for name in ["a.png", "b.JPG", "c.jpeg", "d.jfif", "e.gif", "f.tiff", "g.tif", "h.bmp", "i.jxr"] {
            assert!(is_wallpaper_image(Path::new(name)), "{name}");
        }
        for name in ["a.webp", "a.svg", "a.txt", "png"] {
            assert!(!is_wallpaper_image(Path::new(name)), "{name}");
        }
    }
}
