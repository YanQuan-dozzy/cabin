//! 系统处理程序缺失时的 Office 文字预览。只提取正文和已保存的单元格值。

mod legacy_word;
mod package;
#[cfg(test)]
mod tests;

use std::path::Path;

use cabin_core::i18n::tr_fill;
use cabin_core::ports::{PortError, PortResult};
use cabin_core::preview::{MAX_PARAGRAPHS, MAX_TEXT_BYTES, OfficeKind, PreviewDoc, PreviewInline, PreviewParagraph};
use windows::core::{Result, w};
use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG};

use package::{Node, Package, Xml};

// 源文件、展开后的 XML、索引项数和送往 XAML 的正文各自有上限。大量空表也不能一直占着后台任务。
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SECTIONS: usize = 32;
const MAX_STRINGS: usize = 200_000;

/// 在后台读取本地 Office 文档。与系统预览共用本地路径检查，换选区时停止读取。
pub fn read(path: &Path, kind: OfficeKind, cancelled: impl Fn() -> bool) -> PortResult<PreviewDoc> {
    if cancelled() {
        return Err(PortError::Cancelled);
    }
    let path = crate::preview_handler::local_preview_path(path)?;
    if path.metadata().map_err(|e| PortError::Io(e.to_string()))?.len() > MAX_FILE_BYTES {
        return Err(PortError::Unsupported("Office 预览"));
    }
    let doc = package::with_mta(|| {
        let mut output = Output::default();
        match kind {
            OfficeKind::LegacyWord => legacy_word::read(&path, &cancelled, &mut output)?,
            OfficeKind::Document => {
                let mut package = Package::open(&path, &cancelled)?;
                let part = package.part(w!("/word/document.xml"))?.ok_or(E_INVALIDARG)?;
                paragraphs(&mut package.xml(&part)?, &mut output)?;
            }
            OfficeKind::Workbook | OfficeKind::Presentation => {
                let mut package = Package::open(&path, &cancelled)?;
                sections(&mut package, kind, &mut output)?;
            }
        }
        Ok(output.doc)
    }).map_err(|error| {
        if error.code() == E_ABORT { PortError::Cancelled } else { crate::com::map_error(error) }
    })?;
    if doc.is_empty() {
        return Err(PortError::Unsupported("Office 预览"));
    }
    Ok(doc)
}

fn sections(package: &mut Package<'_>, kind: OfficeKind, output: &mut Output) -> Result<()> {
    let workbook = kind == OfficeKind::Workbook;
    let (name, tag) = if workbook {
        (w!("/xl/workbook.xml"), "sheet")
    } else {
        (w!("/ppt/presentation.xml"), "sldId")
    };
    let main = package.part(name)?.ok_or(E_INVALIDARG)?;
    let mut index = package.xml(&main)?;
    let strings = if workbook { shared_strings(package)? } else { Vec::new() };
    let mut count = 0;
    while let Some(node) = index.next()? {
        if !matches!(node, Node::Start(ref name) if name == tag) {
            continue;
        }
        if count >= MAX_SECTIONS {
            output.doc.truncated = true;
            break;
        }
        count += 1;
        if workbook && matches!(index.attribute(w!("state"))?.as_deref(), Some("hidden" | "veryHidden")) {
            continue;
        }
        let part = package.related(&main, &index.relationship_id()?)?;
        let mut xml = package.xml(&part)?;
        if workbook {
            output.heading = index.attribute(w!("name"))?;
            worksheet(&mut xml, &strings, output)?;
        } else {
            output.heading = Some(tr_fill("第 {} 张幻灯片", &[&count.to_string()]));
            paragraphs(&mut xml, output)?;
        }
        if output.doc.truncated {
            break;
        }
    }
    Ok(())
}

fn paragraphs(xml: &mut Xml<'_>, output: &mut Output) -> Result<()> {
    while let Some(node) = xml.next()? {
        if let Node::Start(name) = node {
            if name == "sld" && matches!(xml.attribute(w!("show"))?.as_deref(), Some("0" | "false")) {
                break;
            }
            if name == "p" {
                output.line(&text_inside(xml, "p")?);
                if output.doc.truncated {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn shared_strings(package: &mut Package<'_>) -> Result<Vec<String>> {
    let mut strings = Vec::new();
    // 有的写入器只用 inlineStr，不创建共享字符串表。
    if let Some(part) = package.part(w!("/xl/sharedStrings.xml"))? {
        let mut xml = package.xml(&part)?;
        while let Some(node) = xml.next()? {
            if matches!(node, Node::Start(ref name) if name == "si") {
                if strings.len() >= MAX_STRINGS {
                    break;
                }
                strings.push(text_inside(&mut xml, "si")?);
            }
        }
    }
    Ok(strings)
}

fn worksheet(xml: &mut Xml<'_>, strings: &[String], output: &mut Output) -> Result<()> {
    let mut row = String::new();
    let mut visible = false;
    while let Some(node) = xml.next()? {
        match node {
            Node::Start(name) if name == "row" => {
                visible = !matches!(xml.attribute(w!("hidden"))?.as_deref(), Some("1" | "true"));
            }
            Node::Start(name) if visible && name == "c" => {
                let cell_type = xml.attribute(w!("t"))?;
                let address = xml.attribute(w!("r"))?;
                let raw = text_inside(xml, "c")?;
                let value = match cell_type.as_deref() {
                    Some("s") => raw.trim().parse::<usize>().ok()
                        .and_then(|i| strings.get(i)).map_or("", String::as_str),
                    Some("b") if raw == "1" => "TRUE",
                    Some("b") if raw == "0" => "FALSE",
                    _ => &raw,
                };
                if value.trim().is_empty() {
                    continue;
                }
                // 窄窗格会自动折行。保留单元格地址，跨过空列仍能看出每个值来自哪里。
                if !row.is_empty() {
                    row.push_str("   |   ");
                }
                if let Some(address) = address {
                    row.push_str(&address);
                    row.push_str("  ");
                }
                row.push_str(value.trim());
                if row.len() > MAX_TEXT_BYTES {
                    output.line(&row);
                    break;
                }
            }
            Node::End(name) if name == "row" => {
                output.line(&row);
                if output.doc.truncated {
                    break;
                }
                row.clear();
                visible = false;
            }
            _ => {}
        }
    }
    Ok(())
}

/// 合并被文字样式拆开的片段。只取 t 和单元格缓存值 v，跳过拼音注音、公式和域指令。
fn text_inside(xml: &mut Xml<'_>, end: &str) -> Result<String> {
    let mut text = String::new();
    let mut capture = false;
    let mut phonetic = false;
    while let Some(node) = xml.next()? {
        match node {
            Node::Start(tag) => match tag.as_str() {
                "rPh" => phonetic = true,
                "t" => capture = !phonetic,
                "v" => capture = end == "c",
                "tab" => text.push('\t'),
                "br" | "cr" => text.push('\n'),
                _ => {}
            },
            Node::Text(value) if capture => text.push_str(&value),
            Node::End(tag) if tag == end => break,
            Node::End(tag) => match tag.as_str() {
                "t" | "v" => capture = false,
                "rPh" => phonetic = false,
                _ => {}
            },
            _ => {}
        }
    }
    Ok(text)
}

#[derive(Default)]
struct Output {
    doc: PreviewDoc,
    bytes: usize,
    heading: Option<String>,
}

impl Output {
    fn line(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        // 空白工作表和只有图片的幻灯片不单独显示标题。
        if let Some(heading) = self.heading.take() {
            self.push(&heading, true);
        }
        self.push(text, false);
    }

    fn push(&mut self, text: &str, bold: bool) {
        let len = text.floor_char_boundary(MAX_TEXT_BYTES - self.bytes);
        if len < text.len() || self.doc.paragraphs.len() >= MAX_PARAGRAPHS {
            self.doc.truncated = true;
            if len == 0 || self.doc.paragraphs.len() >= MAX_PARAGRAPHS {
                return;
            }
        }
        self.bytes += len;
        self.doc.paragraphs.push(PreviewParagraph::new([PreviewInline::Run {
            text: text[..len].to_owned(),
            bold,
            italic: false,
        }]));
    }
}
