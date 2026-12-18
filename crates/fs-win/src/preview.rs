//! 文本预览的读取与解码。
//!
//! 只处理**有本地路径**的项：MTP / 压缩包 / 库这类虚拟位置没有 `std::fs` 通道，
//! 由调用方直接提示"暂不支持"。
//!
//! 编码判定顺序与 Windows 记事本的习惯一致：
//! 1. UTF-8 BOM / UTF-16 LE / UTF-16 BE BOM；
//! 2. 严格 UTF-8；
//! 3. 系统 ANSI 代码页（中文 Windows 上就是 GBK / CP936）；
//! 4. 都失败时按 UTF-8 有损解码——宁可显示几个替换符，也不要整份文件打不开。

use std::fs::File;
use std::io::Read;
use std::path::Path;

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

/// 解码结果的来源，界面上要显示（用户看到乱码时第一件事就是问"按什么编码打开的"）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    System,
}

impl TextEncoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::System => "ANSI",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPreview {
    pub text: String,
    /// 文件比读取上限大，尾部没读。
    pub truncated: bool,
    pub encoding: TextEncoding,
}

/// 读文件开头最多 `max_bytes` 字节并解码。
pub fn read_text_preview(path: &Path, max_bytes: usize) -> PortResult<TextPreview> {
    let max_bytes = max_bytes.max(1);
    let file = File::open(path).map_err(super::map_io_error)?;
    // 多读 1 字节只为判断"是否还有后续内容"，不把整份文件拉进内存。
    let mut reader = file.take(max_bytes as u64 + 1);
    let mut bytes = Vec::with_capacity(max_bytes + 1);
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| PortError::Io(error.to_string()))?;

    let truncated = bytes.len() > max_bytes;
    bytes.truncate(max_bytes);

    let (text, encoding) = decode_text(&bytes);
    // 二进制文件在 ACP 下几乎总能"解码成功"，靠 NUL 字节把它们挡在预览之外。
    // 真正的文本文件（含 UTF-16）在解码后不该再有 NUL。
    if text.contains('\0') {
        return Err(PortError::NotText);
    }
    Ok(TextPreview {
        text,
        truncated,
        encoding,
    })
}

/// 按 BOM / UTF-8 / 系统 ANSI 的顺序解码。
pub fn decode_text(bytes: &[u8]) -> (String, TextEncoding) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (
            String::from_utf8_lossy(rest).into_owned(),
            TextEncoding::Utf8,
        );
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return (decode_utf16(rest, true), TextEncoding::Utf16Le);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return (decode_utf16(rest, false), TextEncoding::Utf16Be);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_string(), TextEncoding::Utf8);
    }
    match decode_with_codepage(bytes, CP_ACP) {
        Some(text) => (text, TextEncoding::System),
        None => (String::from_utf8_lossy(bytes).into_owned(), TextEncoding::Utf8),
    }
}

/// 系统 ANSI 代码页（`GetACP`）。
///
/// 正文扫描用它判断「GBK 兜底」是否多余：ACP 已经是 936 时，`decode_text` 走的就是
/// CP936，再按 936 解一遍是同一份输入、同一份输出。
pub fn system_codepage() -> u32 {
    // SAFETY: `GetACP` 没有参数，也不失败。
    unsafe { windows::Win32::Globalization::GetACP() }
}

/// 按指定代码页解码（`MultiByteToWideChar`）。
///
/// 公开出来是为了测 CP936：测试机不一定把系统 ACP 设成中文，
/// 但代码页 936 在所有 Windows 上都可用。
pub fn decode_with_codepage(bytes: &[u8], codepage: u32) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    // SAFETY: 只查询长度，不传输出缓冲区。
    let required =
        unsafe { MultiByteToWideChar(codepage, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) };
    if required <= 0 {
        return None;
    }
    let mut wide = vec![0u16; required as usize];
    // SAFETY: wide 的长度与上面查询到的 required 一致。
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    Some(String::from_utf16_lossy(&wide))
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    // 截断可能切在代理对中间，`from_utf16_lossy` 会把孤立代理项换成替换符，
    // 这比丢掉整段文本更可接受。
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes(*pair)
            } else {
                u16::from_be_bytes(*pair)
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-preview-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        dir
    }

    #[test]
    fn reads_utf8_with_and_without_bom() {
        let dir = temp_dir("utf8");
        let plain = dir.join("plain.txt");
        std::fs::write(&plain, "hello 中文").unwrap();
        let preview = read_text_preview(&plain, 1024).unwrap();
        assert_eq!(preview.text, "hello 中文");
        assert_eq!(preview.encoding, TextEncoding::Utf8);
        assert!(!preview.truncated);

        let bom = dir.join("bom.txt");
        std::fs::write(
            &bom,
            [vec![0xEF, 0xBB, 0xBF], "带 BOM".as_bytes().to_vec()].concat(),
        )
        .unwrap();
        let preview = read_text_preview(&bom, 1024).unwrap();
        assert_eq!(preview.text, "带 BOM");
        assert_eq!(preview.encoding, TextEncoding::Utf8);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reads_utf16_little_endian() {
        let dir = temp_dir("utf16");
        let path = dir.join("wide.txt");
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "wide 文本".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&path, bytes).unwrap();

        let preview = read_text_preview(&path, 1024).unwrap();
        assert_eq!(preview.text, "wide 文本");
        assert_eq!(preview.encoding, TextEncoding::Utf16Le);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn decodes_gbk_through_the_ansi_codepage() {
        // “中文”的 GBK 字节。用显式代码页测，避免依赖测试机的 ACP。
        let decoded = decode_with_codepage(&[0xD6, 0xD0, 0xCE, 0xC4], 936);
        assert_eq!(decoded.as_deref(), Some("中文"));
    }

    #[test]
    fn truncates_to_the_requested_budget() {
        let dir = temp_dir("truncate");
        let path = dir.join("long.txt");
        std::fs::write(&path, "0123456789").unwrap();
        let preview = read_text_preview(&path, 4).unwrap();
        assert_eq!(preview.text, "0123");
        assert!(preview.truncated);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn binary_files_are_rejected() {
        let dir = temp_dir("binary");
        let path = dir.join("data.bin");
        std::fs::write(&path, [0x00, 0x01, 0x02, 0x03]).unwrap();
        let error = read_text_preview(&path, 1024).unwrap_err();
        assert_eq!(error, PortError::NotText);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_is_not_found() {
        let error = read_text_preview(Path::new("Z:/definitely-missing-preview-4a1f.txt"), 16)
            .unwrap_err();
        assert_eq!(error, PortError::NotFound);
    }
}
