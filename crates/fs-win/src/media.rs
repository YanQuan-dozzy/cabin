//! 将本地媒体文件转换成 Windows 播放器可读取的绝对文件 URI。

use std::path::Path;

use cabin_core::file_favorites::path_key;
use cabin_core::ports::{PortError, PortResult};

const UNSUPPORTED_PATH: PortError = PortError::Unsupported("该位置的音视频预览");

/// 解析可用于预览的媒体文件，并返回编码后的绝对文件 URI。
///
/// 支持盘符路径与 UNC（`\\server\share\...`）。映射网络盘在规范化时仍表现为盘符路径，
/// 系统播放器可以照常读取；断线时这里会返回 IO 错误，预览窗格按失败展示。
pub fn media_preview_uri(path: &Path) -> PortResult<String> {
    let resolved = std::fs::canonicalize(path).map_err(super::map_io_error)?;
    let source = preview_source(&resolved).ok_or(UNSUPPORTED_PATH)?;
    if !std::fs::metadata(&resolved).map_err(super::map_io_error)?.is_file() {
        return Err(UNSUPPORTED_PATH);
    }
    Ok(encode_uri(&source))
}

/// 规范化后的预览源：盘符路径返回 `C:\...`，UNC 返回 `\\server\share\...`。
fn preview_source(path: &Path) -> Option<String> {
    let text = path.to_str()?.replace('/', "\\");
    // `canonicalize` 会把 UNC 变成 `\\?\UNC\server\share\...`，先把长路径前缀还原。
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{rest}"));
    }
    // 盘符路径的 `\\?\C:\...` 交给 `path_key` 去掉前缀；只有真正的 UNC 才按共享路径处理。
    if text.starts_with(r"\\?\") {
        return path_key(path);
    }
    if text.starts_with(r"\\") {
        return Some(text);
    }
    path_key(path)
}

fn encode_uri(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\") {
        let mut uri = String::from("file://");
        push_encoded(&mut uri, unc);
        uri
    } else {
        let mut uri = String::from("file:///");
        // 盘符与冒号保持原样：`C:\a` → `file:///C:/a`。
        let (drive, rest) = path.split_at(2);
        uri.push_str(drive);
        push_encoded(&mut uri, rest);
        uri
    }
}

fn push_encoded(uri: &mut String, rest: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in rest.bytes() {
        match byte {
            b'\\' => uri.push('/'),
            b'-' | b'.' | b'_' | b'~' => uri.push(char::from(byte)),
            alphanumeric if alphanumeric.is_ascii_alphanumeric() => uri.push(char::from(byte)),
            byte => {
                uri.push('%');
                uri.push(char::from(HEX[(byte >> 4) as usize]));
                uri.push(char::from(HEX[(byte & 15) as usize]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_preserves_name_case_and_escapes_uri_delimiters() {
        assert_eq!(
            encode_uri(r"C:\影片\Take #2 100%+Demo.MP4"),
            "file:///C:/%E5%BD%B1%E7%89%87/Take%20%232%20100%25%2BDemo.MP4",
        );
    }

    #[test]
    fn unc_paths_become_file_uris_with_the_server_as_host() {
        assert_eq!(
            encode_uri(r"\\server\共享 目录\video #1.mp4"),
            "file://server/%E5%85%B1%E4%BA%AB%20%E7%9B%AE%E5%BD%95/video%20%231.mp4",
        );
    }

    #[test]
    fn media_preview_uses_the_absolute_local_file_without_opening_a_player() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("工作区目录")
            .join("fixtures/FT-Fixture/03-图标矩阵/sample.mp4");
        let uri = media_preview_uri(&fixture).expect("本地媒体文件应可转换成 URI");
        assert!(uri.starts_with("file:///"));
        assert!(uri.ends_with("/sample.mp4"));
        assert!(media_preview_uri(fixture.parent().expect("素材父目录")).is_err());
        // UNC 不再被整体拒绝：编码成 `file://server/share/...` 交给系统播放器。
        assert_eq!(
            encode_uri(r"\\server\share\video.mp4"),
            "file://server/share/video.mp4"
        );
    }
}
