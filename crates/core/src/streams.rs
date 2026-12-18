//! 备用数据流（Alternate Data Streams）的语义层。
//!
//! 文件系统上的读写与枚举在 `cabin-fs-win::streams`，这里只放与平台无关的规则：
//! 流名的展示与校验、`Zone.Identifier` 的解析、内容预览的形态判定。
//! 拆开的理由和 `naming.rs` 一样——这些规则能用纯逻辑单测穷举，不需要真去写 NTFS。

use std::fmt;

/// 默认数据流（文件正文）在枚举结果里的类型后缀。
pub const DATA_STREAM_SUFFIX: &str = ":$DATA";

/// 浏览器 / 下载工具写入的「来源区域」流名。
pub const ZONE_STREAM_NAME: &str = "Zone.Identifier";

/// 预览一个流时最多读多少字节，与文本预览同一量级。
pub const MAX_STREAM_PREVIEW: usize = 64 * 1024;

/// 流名长度上限（字符）。NTFS 流名与文件名共用一套字符限制，最长 255 个 UTF-16 单元。
pub const MAX_STREAM_NAME_CHARS: usize = 255;

/// 流名不合法的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamNameError {
    Empty,
    TooLong,
    InvalidChar(char),
    /// `.` / `..` 或末尾的空格 / 点：文件系统会拒绝或自动改名。
    Reserved,
}

impl fmt::Display for StreamNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use crate::i18n::{tr, tr_args};
        match self {
            Self::Empty => f.write_str(tr("数据流名称不能为空")),
            Self::TooLong => {
                let max = MAX_STREAM_NAME_CHARS.to_string();
                f.write_str(&tr_args("数据流名称不能超过 {max} 个字符", &[("max", &max)]))
            }
            Self::InvalidChar(ch) => {
                let ch = ch.to_string();
                f.write_str(&tr_args("数据流名称不能包含字符 {ch}", &[("ch", &ch)]))
            }
            Self::Reserved => {
                f.write_str(tr("数据流名称不能是 . 或 ..，也不能以空格或点结尾"))
            }
        }
    }
}

impl std::error::Error for StreamNameError {}

/// 把 `FindFirstStreamW` 返回的原始流名（`:$DATA` / `:Zone.Identifier:$DATA`）
/// 还原成用户看到的流名。默认流返回空串。
pub fn stream_display_name(raw: &str) -> &str {
    let name = raw.strip_prefix(':').unwrap_or(raw);
    if name == "$DATA" {
        return "";
    }
    name.strip_suffix(DATA_STREAM_SUFFIX).unwrap_or(name)
}

/// 校验用户输入的新数据流名称。
///
/// 拒绝的字符与 Win32 文件名一致：`\ / : * ? " < > |` 与控制字符。冒号尤其要拒绝——
/// 它会把 `path:name` 拼成两层流名，语义立刻变得不可预期。
pub fn validate_stream_name(name: &str) -> Result<(), StreamNameError> {
    if name.is_empty() {
        return Err(StreamNameError::Empty);
    }
    if name.chars().count() > MAX_STREAM_NAME_CHARS {
        return Err(StreamNameError::TooLong);
    }
    if name == "." || name == ".." || name.ends_with(' ') || name.ends_with('.') {
        return Err(StreamNameError::Reserved);
    }
    for ch in name.chars() {
        if ch.is_control() || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            return Err(StreamNameError::InvalidChar(ch));
        }
    }
    Ok(())
}

/// 从 `Zone.Identifier` 的内容里读 `ZoneId=`。
///
/// 文件是 INI 风格的 ASCII 文本：`[ZoneTransfer]\r\nZoneId=3\r\n`。容忍 CRLF / LF、
/// 前后空白、BOM 与大小写差异；读不到或不是数字返回 `None`。
pub fn parse_zone_id(content: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(content).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("ZoneId") {
            return value.trim().parse::<u32>().ok();
        }
    }
    None
}

/// 区域编号对应的界面文案键（中文原文，调用方走 `tr`）。
pub fn zone_label(zone: u32) -> &'static str {
    match zone {
        0 => "本地计算机",
        1 => "本地 Intranet",
        2 => "受信任的站点",
        3 => "Internet",
        4 => "受限制的站点",
        _ => "未知区域",
    }
}

/// 一个流的预览形态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamPreview {
    /// 流存在但长度为 0（Files 新建的空数据流就是这样）。
    Empty,
    Text(String),
    /// 二进制内容：给前若干字节的十六进制，并标明后面还有没有。
    Binary { hex: String, omitted: bool },
}

/// 二进制预览最多展示多少个字节。
const BINARY_PREVIEW_BYTES: usize = 64;

/// 判定流内容的预览形态。
///
/// 文本判定刻意保守：合法 UTF-8 且不含 NUL / 其它控制字符（`\r` `\n` `\t` 除外）。
/// 流里常见的是 ASCII 文本（`Zone.Identifier`、`files` 标签），这样已经够用；
/// 用 lossy 解码反而会把压缩数据糊成乱码。
pub fn preview_stream(bytes: &[u8], truncated: bool) -> StreamPreview {
    if bytes.is_empty() {
        return if truncated {
            StreamPreview::Binary { hex: String::new(), omitted: true }
        } else {
            StreamPreview::Empty
        };
    }
    let textual = std::str::from_utf8(bytes).ok().filter(|text| {
        !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
    });
    match textual {
        Some(text) => StreamPreview::Text(text.trim_end_matches('\0').to_string()),
        None => {
            let shown = bytes.len().min(BINARY_PREVIEW_BYTES);
            let mut hex = String::with_capacity(shown * 3);
            for (index, byte) in bytes[..shown].iter().enumerate() {
                if index > 0 {
                    hex.push(' ');
                }
                hex.push_str(&format!("{byte:02x}"));
            }
            StreamPreview::Binary {
                hex,
                omitted: truncated || bytes.len() > shown,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_strips_prefix_and_type_suffix() {
        assert_eq!(stream_display_name(":$DATA"), "");
        assert_eq!(stream_display_name(":Zone.Identifier:$DATA"), "Zone.Identifier");
        assert_eq!(stream_display_name(":files:$DATA"), "files");
        assert_eq!(stream_display_name(":files"), "files");
        assert_eq!(stream_display_name("files"), "files");
    }

    #[test]
    fn validates_stream_names() {
        assert!(validate_stream_name("notes").is_ok());
        assert!(validate_stream_name("中文流名").is_ok());
        assert_eq!(validate_stream_name(""), Err(StreamNameError::Empty));
        assert_eq!(validate_stream_name("."), Err(StreamNameError::Reserved));
        assert_eq!(validate_stream_name(".."), Err(StreamNameError::Reserved));
        assert_eq!(validate_stream_name("name "), Err(StreamNameError::Reserved));
        assert_eq!(validate_stream_name("name."), Err(StreamNameError::Reserved));
        assert_eq!(
            validate_stream_name("a:b"),
            Err(StreamNameError::InvalidChar(':'))
        );
        assert_eq!(
            validate_stream_name("a/b"),
            Err(StreamNameError::InvalidChar('/'))
        );
        assert_eq!(
            validate_stream_name("a\nb"),
            Err(StreamNameError::InvalidChar('\n'))
        );
        let long = "a".repeat(MAX_STREAM_NAME_CHARS + 1);
        assert_eq!(validate_stream_name(&long), Err(StreamNameError::TooLong));
    }

    #[test]
    fn parses_zone_identifier() {
        assert_eq!(
            parse_zone_id(b"[ZoneTransfer]\r\nZoneId=3\r\n"),
            Some(3)
        );
        assert_eq!(parse_zone_id(b"\xef\xbb\xbf[ZoneTransfer]\nzoneid = 4\n"), Some(4));
        assert_eq!(parse_zone_id(b"[ZoneTransfer]\r\n"), None);
        assert_eq!(parse_zone_id(b"ZoneId=abc"), None);
        assert_eq!(parse_zone_id(&[0xff, 0xfe]), None);
    }

    #[test]
    fn zone_labels_cover_known_zones() {
        assert_eq!(zone_label(3), "Internet");
        assert_eq!(zone_label(99), "未知区域");
    }

    #[test]
    fn previews_text_binary_and_empty() {
        assert_eq!(preview_stream(b"", false), StreamPreview::Empty);
        assert_eq!(
            preview_stream(b"ZoneId=3\r\n", false),
            StreamPreview::Text("ZoneId=3\r\n".to_string())
        );
        assert_eq!(
            preview_stream(b"", true),
            StreamPreview::Binary { hex: String::new(), omitted: true }
        );
        let binary = [0u8, 1, 2, 0xff];
        assert_eq!(
            preview_stream(&binary, false),
            StreamPreview::Binary { hex: "00 01 02 ff".to_string(), omitted: false }
        );
        let long: Vec<u8> = (0..200u32).map(|value| (value % 256) as u8).collect();
        match preview_stream(&long, false) {
            StreamPreview::Binary { hex, omitted } => {
                assert!(omitted);
                assert_eq!(hex.split(' ').count(), BINARY_PREVIEW_BYTES);
            }
            other => panic!("expected binary preview, got {other:?}"),
        }
    }
}
