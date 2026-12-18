//! 应用图标：把内嵌的 `.ico` 释放到磁盘，再交给窗口。
//!
//! 为什么必须落盘：WinUI 的 `AppWindow.SetIcon` 只接受文件路径，不接 `HICON` 或内存字节。
//! 为什么不依赖 exe 旁边的文件：自包含产物是"整个目录拷走"，但用户也可能只拷 exe；
//! 内嵌 + 首次启动释放到 `%LOCALAPPDATA%\Cabin\cabin.ico` 两条路都成立。
//!
//! 图标本身是多尺寸 ICO（16–256，PNG 压缩），源文件在 `assets/cabin.ico`。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ICON_BYTES: &[u8] = include_bytes!("../assets/cabin.ico");

/// 图标文件名（与 exe 同名，便于用户一眼认出）。
const ICON_FILE: &str = "cabin.ico";

static ICON_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// 取图标路径。首次调用时释放文件；失败返回 `None`（窗口用系统默认图标，不影响使用）。
pub fn ensure_icon() -> Option<PathBuf> {
    ICON_PATH
        .get_or_init(|| {
            let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
            extract(&base.join("Cabin")).ok()
        })
        .clone()
}

/// 把内嵌图标写到 `dir/cabin.ico`。内容相同就不重写——避免每次启动都动磁盘。
fn extract(dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(ICON_FILE);
    let unchanged = std::fs::read(&path)
        .map(|existing| existing == ICON_BYTES)
        .unwrap_or(false);
    if !unchanged {
        std::fs::write(&path, ICON_BYTES)?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-icon-{tag}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("应能建临时目录");
        dir
    }

    /// 自检内嵌资源：ICO 头正确、每一条都落在文件内、图像是 PNG。
    #[test]
    fn embedded_icon_is_a_valid_multi_size_ico() {
        assert!(ICON_BYTES.len() > 1024, "图标不该是空壳");
        assert_eq!(ICON_BYTES[0..4], [0, 0, 1, 0], "ICO 头");
        let count = u16::from_le_bytes([ICON_BYTES[4], ICON_BYTES[5]]) as usize;
        assert!(count >= 4, "至少要覆盖小 / 中 / 大几档");

        let mut sizes = Vec::new();
        for index in 0..count {
            let entry = 6 + 16 * index;
            let width = ICON_BYTES[entry];
            let height = ICON_BYTES[entry + 1];
            assert_eq!(width, height, "图标条目应当是正方形");
            sizes.push(if width == 0 { 256 } else { width as u32 });

            let length = u32::from_le_bytes(ICON_BYTES[entry + 8..entry + 12].try_into().unwrap())
                as usize;
            let offset = u32::from_le_bytes(ICON_BYTES[entry + 12..entry + 16].try_into().unwrap())
                as usize;
            assert!(length > 0 && offset + length <= ICON_BYTES.len(), "条目越界");
            assert_eq!(
                &ICON_BYTES[offset..offset + 4],
                b"\x89PNG",
                "条目应当是 PNG 压缩"
            );
        }
        assert!(sizes.contains(&256), "应当有 256 这一档");
    }

    #[test]
    fn extraction_writes_and_reuses_the_embedded_bytes() {
        let dir = temp_dir("extract");
        let path = extract(&dir).expect("应能写出图标");
        assert_eq!(std::fs::read(&path).expect("应能读回"), ICON_BYTES);

        // 第二次调用内容相同，直接复用现有文件。
        let again = extract(&dir).expect("应能复用");
        assert_eq!(again, path);

        std::fs::remove_dir_all(&dir).ok();
    }
}
