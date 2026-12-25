//! 预览窗格的纯逻辑：类型判定和文本、Markdown 的文档模型。
//!
//! 分工（与图标/缩略图一致）：
//! - 这里只产出与平台无关的 [`PreviewDoc`]，不读文件、不碰 Shell；
//! - 文本解码在 `cabin-fs-win`（本地路径快路径），图片位图在 `cabin-shell-win`；
//! - `cabin-ui` 只负责把 [`PreviewDoc`] 映射成 `RichTextBlock` 的段落。
//!
//! 为什么 Markdown 不引解析库：M2 只要"看得懂"的最小集合（标题、列表、引用、粗斜体、
//! 行内代码、链接标签、围栏代码块）。引一个完整 CommonMark 解析器会多出几万行与一棵
//! 我们根本渲染不了的 AST；这里的输出模型只有"段落 + 粗/斜体 run"，解析规则必须围着它写。

use crate::entry::extension_of;

/// 文本预览最多读多少字节。
///
/// 64 KB 足够覆盖 README / 配置 / 日志的前几屏；再大就有两个问题：
/// 一是 UI 线程要一次建出几千个 `RichTextParagraph`，二是远端盘读整份文件会明显卡住。
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

/// 最多渲染多少段。超出部分截断并在界面上标注。
///
/// 64 KB 的极端情况是 6 万多行单字符，逐行建 XAML 段落会把窗口拖死；
/// 2000 段已经远超一屏，滚动到底也看不出差异。
pub const MAX_PARAGRAPHS: usize = 2_000;

/// 预览类型。只由「名字 + 是否目录」决定，不读文件头——读文件是后台任务的事。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Markdown,
    Text,
    Audio,
    Video,
    Pdf,
    /// 无直接预览。普通文件先交给系统处理程序，失败后再看 [`DocumentFallback`]。
    Unsupported,
}

/// 系统预览不可用时，仍可从本地 Office 文档中读取的正文类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeKind {
    Workbook,
    Document,
    /// Word 97–2003 的二进制复合文档。
    LegacyWord,
    Presentation,
}

/// 已安装的预览处理程序优先，避免把可交互的原生预览降级成文字或缩略图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentFallback {
    Pdf,
    Office(OfficeKind),
    Thumbnail,
    None,
}

impl DocumentFallback {
    /// 仅对单选文件调用。旧版二进制 Office 格式不能当作 XML 包读取。
    pub fn for_name(name: &str) -> Self {
        match extension_of(name).as_deref() {
            Some("pdf") => Self::Pdf,
            Some("xlsx" | "xlsm" | "xltx" | "xltm") => Self::Office(OfficeKind::Workbook),
            Some("docx" | "docm" | "dotx" | "dotm") => Self::Office(OfficeKind::Document),
            Some("doc" | "dot") => Self::Office(OfficeKind::LegacyWord),
            Some("pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm") => {
                Self::Office(OfficeKind::Presentation)
            }
            Some("jxr" | "wdp" | "hdp" | "svg" | "psd" | "cr3" | "raf" | "orf" | "rw2" | "pef") => {
                Self::Thumbnail
            }
            _ if crate::folder_kind::is_picture_name(name) => Self::Thumbnail,
            _ => Self::None,
        }
    }
}

const IMAGE_EXTENSIONS: &[&str] = &[
    "bmp", "gif", "ico", "jpeg", "jpg", "png", "tif", "tiff", "webp",
];

const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd"];

// 播放器根据已安装的 Windows 解码器打开这些容器。播放列表和流式清单不交给预览窗格。
const AUDIO_EXTENSIONS: &[&str] = &[
    "aac", "aif", "aiff", "alac", "amr", "flac", "m4a", "mp3", "oga", "ogg", "opus", "wav", "wma",
];
const VIDEO_EXTENSIONS: &[&str] = &[
    "3g2", "3gp", "asf", "avi", "m2t", "m2ts", "m4v", "mkv", "mov", "mp4", "mpeg", "mpg",
    "mts", "vob", "webm", "wmv",
];

/// 音视频类型。Win10 功能区的「音乐工具 / 视频工具」按选中文件判定，
/// 与预览窗格共用同一份扩展名表，避免两处各写一份后慢慢漂移。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Video,
}

impl MediaKind {
    /// 按文件名判定音视频类型；目录、无扩展名与其它类型返回 `None`。
    pub fn for_name(name: &str) -> Option<Self> {
        let ext = extension_of(name)?;
        if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            Some(Self::Audio)
        } else if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
            Some(Self::Video)
        } else {
            None
        }
    }
}

const TEXT_EXTENSIONS: &[&str] = &[
    "ahk", "asm", "bash", "bat", "c", "cc", "cfg", "cjs", "cmake", "cmd", "conf", "config",
    "cpp", "cs", "csproj", "css", "csv", "cxx", "dart", "diff", "editorconfig", "env", "fish",
    "fs", "fsproj", "go", "gradle", "graphql", "h", "hh", "hpp", "htm", "html", "hxx", "ics",
    "inf", "ini", "java", "js", "json", "json5", "jsonc", "jsonl", "jsx", "kt", "kts", "less",
    "lock", "log", "lua", "mjs", "ndjson", "nfo", "patch", "php", "pl", "properties", "proto",
    "ps1", "psd1", "psm1", "py", "pyi", "pyw", "r", "rb", "reg", "rs", "rst", "sass", "scala",
    "scss", "sh", "sln", "sql", "srt", "svelte", "swift", "tex", "toml", "ts", "tsv", "tsx",
    "txt", "vb", "vbs", "vcxproj", "vtt", "vue", "xaml", "xml", "xsd", "xsl", "xslt", "yaml",
    "yml", "zig", "zsh",
];

/// 扩展名 → 预览类型。
///
/// 无扩展名的文件（`README`、`LICENSE`、`.gitignore`）按文本尝试：真读到二进制时由读取层
/// 返回 `Unsupported`，这比"一律不预览"更接近 Explorer。
pub fn kind_for(name: &str, is_dir: bool) -> PreviewKind {
    if is_dir {
        return PreviewKind::Unsupported;
    }
    let Some(ext) = extension_of(name) else {
        return PreviewKind::Text;
    };
    let ext = ext.as_str();
    if IMAGE_EXTENSIONS.contains(&ext) {
        PreviewKind::Image
    } else if MARKDOWN_EXTENSIONS.contains(&ext) {
        PreviewKind::Markdown
    } else if TEXT_EXTENSIONS.contains(&ext) {
        PreviewKind::Text
    } else if let Some(media) = MediaKind::for_name(name) {
        match media {
            MediaKind::Audio => PreviewKind::Audio,
            MediaKind::Video => PreviewKind::Video,
        }
    } else if ext == "pdf" {
        PreviewKind::Pdf
    } else {
        PreviewKind::Unsupported
    }
}

/// 一段可渲染的文本。段落与 run 的粒度正好对应 `RichTextBlock` 的 `RichText`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewDoc {
    pub paragraphs: Vec<PreviewParagraph>,
    /// 源文本超过 [`MAX_PARAGRAPHS`] 行，尾部没有渲染。
    pub truncated: bool,
}

impl PreviewDoc {
    pub fn is_empty(&self) -> bool {
        self.paragraphs.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewParagraph {
    pub inlines: Vec<PreviewInline>,
}

impl PreviewParagraph {
    pub fn new(inlines: impl IntoIterator<Item = PreviewInline>) -> Self {
        Self {
            inlines: inlines.into_iter().collect(),
        }
    }
}

impl PreviewParagraph {
    /// 单行段落。`LineBreak` 用在纯文本里，Markdown 的一行就是一个段落。
    fn plain(text: &str) -> Self {
        Self {
            inlines: vec![PreviewInline::run(text)],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewInline {
    Run {
        text: String,
        bold: bool,
        italic: bool,
    },
    LineBreak,
}

impl PreviewInline {
    pub fn run(text: impl Into<String>) -> Self {
        Self::Run {
            text: text.into(),
            bold: false,
            italic: false,
        }
    }

    fn formatted(text: impl Into<String>, bold: bool, italic: bool) -> Self {
        Self::Run {
            text: text.into(),
            bold,
            italic,
        }
    }
}

/// 纯文本 → 单个段落（行间用 `LineBreak`）。
pub fn plain_document(text: &str) -> PreviewDoc {
    let mut inlines = Vec::new();
    let mut truncated = false;
    for (lines, line) in text.lines().enumerate() {
        if lines >= MAX_PARAGRAPHS {
            truncated = true;
            break;
        }
        if lines > 0 {
            inlines.push(PreviewInline::LineBreak);
        }
        if !line.is_empty() {
            inlines.push(PreviewInline::run(line));
        }
    }
    if inlines.is_empty() {
        return PreviewDoc::default();
    }
    PreviewDoc {
        paragraphs: vec![PreviewParagraph::new(inlines)],
        truncated,
    }
}

/// Markdown → 段落模型。
///
/// 支持的最小集合（其余按普通文本原样显示）：
/// - `#` 标题（1–6 级，统一渲染成粗体，字号由视图决定）
/// - `-` / `*` / `+` 与 `1.` / `1)` 列表
/// - `>` 引用（前缀竖线）
/// - `---` / `***` / `___` 分隔线
/// - 围栏代码块（``` / ~~~，块内不做行内解析）
/// - 行内 `**粗体**` / `*斜体*` / `` `代码` `` / `[标签](地址)`（只显示标签）
pub fn markdown_document(text: &str) -> PreviewDoc {
    let mut paragraphs = Vec::new();
    let mut truncated = false;
    let mut in_fence = false;

    for line in text.lines() {
        if paragraphs.len() >= MAX_PARAGRAPHS {
            truncated = true;
            break;
        }
        let trimmed = line.trim_start();

        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            paragraphs.push(PreviewParagraph::plain(line));
            continue;
        }
        if is_rule(trimmed) {
            paragraphs.push(PreviewParagraph::plain("────────"));
            continue;
        }
        if let Some(content) = heading(trimmed) {
            let inlines = inline_runs(content)
                .into_iter()
                .map(|inline| match inline {
                    PreviewInline::Run { text, italic, .. } => PreviewInline::Run {
                        text,
                        bold: true,
                        italic,
                    },
                    other => other,
                })
                .collect::<Vec<_>>();
            paragraphs.push(PreviewParagraph::new(inlines));
            continue;
        }
        if let Some((prefix, content)) = list_prefix(trimmed) {
            let mut inlines = vec![PreviewInline::run(prefix)];
            inlines.extend(inline_runs(content));
            paragraphs.push(PreviewParagraph::new(inlines));
            continue;
        }
        if let Some(content) = trimmed.strip_prefix('>') {
            let content = content.strip_prefix(' ').unwrap_or(content);
            let mut inlines = vec![PreviewInline::run("│ ")];
            inlines.extend(inline_runs(content));
            paragraphs.push(PreviewParagraph::new(inlines));
            continue;
        }
        if line.trim().is_empty() {
            // 空段落要有一个空格 run，否则部分 XAML 版本会把它折叠成零高。
            paragraphs.push(PreviewParagraph::plain(" "));
            continue;
        }
        paragraphs.push(PreviewParagraph::new(inline_runs(line)));
    }

    PreviewDoc {
        paragraphs,
        truncated,
    }
}

/// `#` 标题：返回去掉井号后的正文。
fn heading(line: &str) -> Option<&str> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    // '#' 是 ASCII，字节索引与字符数一致。
    let rest = line[level..].strip_prefix(' ')?;
    Some(rest.trim_end().trim_end_matches('#').trim_end())
}

/// `---` / `***` / `___`（三个以上、整行同一种符号）。
fn is_rule(line: &str) -> bool {
    let trimmed = line.trim_end();
    let mut chars = trimmed.chars();
    let Some(marker) = chars.next() else {
        return false;
    };
    if !matches!(marker, '-' | '*' | '_') {
        return false;
    }
    trimmed.chars().count() >= 3 && trimmed.chars().all(|c| c == marker)
}

/// 列表项：返回前缀（`• ` 或 `1. `）与正文。
fn list_prefix(line: &str) -> Option<(String, &str)> {
    for marker in ['-', '*', '+'] {
        if let Some(rest) = line.strip_prefix(marker) {
            if let Some(content) = rest.strip_prefix(' ') {
                return Some(("• ".to_string(), content));
            }
        }
    }

    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = &line[digits..];
    let rest = rest
        .strip_prefix('.')
        .or_else(|| rest.strip_prefix(')'))?;
    let content = rest.strip_prefix(' ')?;
    Some((format!("{}. ", &line[..digits]), content))
}

/// 行内解析。刻意不支持嵌套：文档模型里 run 没有"粗斜体叠加"的位置，
/// 嵌套遇到时按字面字符显示，比丢内容好。
fn inline_runs(line: &str) -> Vec<PreviewInline> {
    let mut runs = Vec::new();
    let mut plain = String::new();
    let mut index = 0usize;

    while index < line.len() {
        let rest = &line[index..];

        if let Some(after) = rest.strip_prefix('\\') {
            if let Some(character) = after.chars().next() {
                plain.push(character);
                index += 1 + character.len_utf8();
                continue;
            }
        }

        if let Some(after) = rest.strip_prefix("**") {
            if let Some(offset) = after.find("**") {
                let text = &after[..offset];
                if !text.is_empty() {
                    flush(&mut runs, &mut plain);
                    runs.push(PreviewInline::formatted(text, true, false));
                    index += 2 + offset + 2;
                    continue;
                }
            }
        }

        if let Some(after) = rest.strip_prefix('`') {
            if let Some(offset) = after.find('`') {
                flush(&mut runs, &mut plain);
                runs.push(PreviewInline::run(&after[..offset]));
                index += 1 + offset + 1;
                continue;
            }
        }

        if let Some(after) = rest.strip_prefix('*') {
            if let Some(offset) = after.find('*') {
                let text = &after[..offset];
                if !text.is_empty() {
                    flush(&mut runs, &mut plain);
                    runs.push(PreviewInline::formatted(text, false, true));
                    index += 1 + offset + 1;
                    continue;
                }
            }
        }

        if rest.starts_with('[') {
            if let Some(label_end) = rest.find("](") {
                if let Some(url_end) = rest[label_end + 2..].find(')') {
                    let label = &rest[1..label_end];
                    flush(&mut runs, &mut plain);
                    if !label.is_empty() {
                        runs.push(PreviewInline::run(label));
                    }
                    index += label_end + 2 + url_end + 1;
                    continue;
                }
            }
        }

        let character = rest.chars().next().expect("index 落在字符边界上");
        plain.push(character);
        index += character.len_utf8();
    }

    flush(&mut runs, &mut plain);
    runs
}

fn flush(runs: &mut Vec<PreviewInline>, plain: &mut String) {
    if plain.is_empty() {
        return;
    }
    runs.push(PreviewInline::run(std::mem::take(plain)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_preview_types() {
        assert_eq!(kind_for("photo.JPG", false), PreviewKind::Image);
        assert_eq!(kind_for("page.png", false), PreviewKind::Image);
        assert_eq!(kind_for("README.md", false), PreviewKind::Markdown);
        assert_eq!(kind_for("notes.markdown", false), PreviewKind::Markdown);
        assert_eq!(kind_for("main.rs", false), PreviewKind::Text);
        assert_eq!(kind_for("Cargo.lock", false), PreviewKind::Text);
        assert_eq!(kind_for("movie.mp4", false), PreviewKind::Video);
        assert_eq!(kind_for("folder", true), PreviewKind::Unsupported);
    }

    #[test]
    fn distinguishes_recorded_media_from_playlists_and_directories() {
        assert_eq!(kind_for("VOICE.WAV", false), PreviewKind::Audio);
        assert_eq!(kind_for("camera.MKV", false), PreviewKind::Video);
        assert_eq!(kind_for("stream.m3u8", false), PreviewKind::Unsupported);
        assert_eq!(kind_for("camera.mp4", true), PreviewKind::Unsupported);
    }

    #[test]
    fn media_kind_reuses_the_preview_extension_tables() {
        assert_eq!(MediaKind::for_name("song.MP3"), Some(MediaKind::Audio));
        assert_eq!(MediaKind::for_name("clip.mkv"), Some(MediaKind::Video));
        assert_eq!(MediaKind::for_name("photo.jpg"), None);
        assert_eq!(MediaKind::for_name("readme"), None);
        // 播放列表清单不是可直接播放的媒体，不进音乐 / 视频工具。
        assert_eq!(MediaKind::for_name("list.m3u8"), None);
    }

    #[test]
    fn routes_only_pdf_to_the_builtin_document_fallback() {
        assert_eq!(kind_for("扫描件.PDF", false), PreviewKind::Pdf);
        assert_eq!(kind_for("notes.docx", false), PreviewKind::Unsupported);
        assert_eq!(kind_for("archive.pdf", true), PreviewKind::Unsupported);
    }

    #[test]
    fn system_documents_keep_their_handler_and_have_format_specific_fallbacks() {
        use DocumentFallback::*;
        for (name, fallback) in [
            ("仪表功能.修改版.XLSX", Office(OfficeKind::Workbook)),
            ("book.xlsm", Office(OfficeKind::Workbook)),
            ("notes.docx", Office(OfficeKind::Document)),
            ("说明.修订版.DOC", Office(OfficeKind::LegacyWord)),
            ("模板.dot", Office(OfficeKind::LegacyWord)),
            ("说明.doc.bak", None),
            ("show.PPSX", Office(OfficeKind::Presentation)),
            ("photo.heic", Thumbnail),
            ("raw.NEF", Thumbnail),
            ("diagram.svg", Thumbnail),
            ("old.xls", None),
            ("data.xlsx.exe", None),
        ] {
            assert_eq!(kind_for(name, false), PreviewKind::Unsupported);
            assert_eq!(DocumentFallback::for_name(name), fallback);
        }
        assert_eq!(DocumentFallback::for_name("文档.PDF"), Pdf);
    }

    #[test]
    fn previews_more_script_config_and_subtitle_files_as_text() {
        for name in ["setup.REG", "example.psm1", "字幕.srt", "app.csproj", "data.jsonl", "a.lua"] {
            assert_eq!(kind_for(name, false), PreviewKind::Text);
            assert_eq!(kind_for(name, true), PreviewKind::Unsupported);
        }
    }

    #[test]
    fn extensionless_files_are_treated_as_text() {
        assert_eq!(kind_for("README", false), PreviewKind::Text);
        assert_eq!(kind_for(".gitignore", false), PreviewKind::Text);
        assert_eq!(kind_for("LICENSE", false), PreviewKind::Text);
    }

    #[test]
    fn markdown_headings_lists_and_quotes() {
        let doc = markdown_document("# Title\n\n- one\n2. two\n> quote");
        assert_eq!(doc.paragraphs.len(), 5);
        assert_eq!(
            doc.paragraphs[0].inlines,
            vec![PreviewInline::formatted("Title", true, false)]
        );
        assert_eq!(
            doc.paragraphs[2].inlines,
            vec![
                PreviewInline::run("• "),
                PreviewInline::run("one"),
            ]
        );
        assert_eq!(
            doc.paragraphs[3].inlines,
            vec![PreviewInline::run("2. "), PreviewInline::run("two")]
        );
        assert_eq!(
            doc.paragraphs[4].inlines,
            vec![PreviewInline::run("│ "), PreviewInline::run("quote")]
        );
    }

    #[test]
    fn markdown_inline_styles() {
        let doc = markdown_document("a **bold** b *italic* c `code` d");
        let text: String = doc.paragraphs[0]
            .inlines
            .iter()
            .filter_map(|inline| match inline {
                PreviewInline::Run { text, .. } => Some(text.as_str()),
                PreviewInline::LineBreak => None,
            })
            .collect();
        assert_eq!(text, "a bold b italic c code d");

        let styles: Vec<(bool, bool)> = doc.paragraphs[0]
            .inlines
            .iter()
            .filter_map(|inline| match inline {
                PreviewInline::Run { bold, italic, .. } => Some((*bold, *italic)),
                PreviewInline::LineBreak => None,
            })
            .collect();
        assert!(styles.contains(&(true, false)));
        assert!(styles.contains(&(false, true)));
    }

    #[test]
    fn code_fences_are_not_inline_parsed() {
        let doc = markdown_document("```\n**not bold**\n```");
        assert_eq!(doc.paragraphs.len(), 1);
        assert_eq!(
            doc.paragraphs[0].inlines,
            vec![PreviewInline::run("**not bold**")]
        );
    }

    #[test]
    fn links_keep_only_the_label() {
        let doc = markdown_document("see [docs](https://example.com/a) now");
        let text: String = doc.paragraphs[0]
            .inlines
            .iter()
            .filter_map(|inline| match inline {
                PreviewInline::Run { text, .. } => Some(text.as_str()),
                PreviewInline::LineBreak => None,
            })
            .collect();
        assert_eq!(text, "see docs now");
    }

    #[test]
    fn escaped_markers_are_literal() {
        let doc = markdown_document(r"\*not italic\*");
        assert_eq!(
            doc.paragraphs[0].inlines,
            vec![PreviewInline::run("*not italic*")]
        );
    }

    #[test]
    fn plain_document_keeps_lines_together() {
        let doc = plain_document("first\nsecond");
        assert_eq!(doc.paragraphs.len(), 1);
        assert_eq!(
            doc.paragraphs[0].inlines,
            vec![
                PreviewInline::run("first"),
                PreviewInline::LineBreak,
                PreviewInline::run("second"),
            ]
        );
    }

    #[test]
    fn empty_text_has_no_paragraphs() {
        assert!(plain_document("").is_empty());
        assert!(markdown_document("").is_empty());
    }

    #[test]
    fn long_documents_are_truncated() {
        let text = "x\n".repeat(MAX_PARAGRAPHS + 10);
        let doc = plain_document(&text);
        assert!(doc.truncated);
        assert_eq!(doc.paragraphs.len(), 1);

        let markdown = markdown_document(&text);
        assert!(markdown.truncated);
        assert_eq!(markdown.paragraphs.len(), MAX_PARAGRAPHS);
    }
}
