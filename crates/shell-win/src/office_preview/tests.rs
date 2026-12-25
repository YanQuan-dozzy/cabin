use std::fs;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::HSTRING;
use windows::Win32::Storage::Packaging::Opc::{
    IOpcFactory, OpcFactory, OPC_COMPRESSION_NORMAL, OPC_STREAM_IO_WRITE,
    OPC_URI_TARGET_MODE_INTERNAL, OPC_WRITE_DEFAULT,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};

use super::*;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// 生成实际压缩包，覆盖 Windows 部件流、关系顺序与 XML 读取，不依赖 Office 或预览处理程序。
fn fixture(ext: &str, files: &[(&str, &str, &str)]) -> Result<Fixture> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("cabin-{}-{n} 预览.{ext}", std::process::id()));
    let fixture = Fixture(path);
    package::with_mta(|| {
        // SAFETY: OPC 对象只在当前 MTA 使用。XML 字节在同步写入期间有效，文件是测试专用路径。
        unsafe {
            let factory: IOpcFactory = CoCreateInstance(&OpcFactory, None, CLSCTX_INPROC_SERVER)?;
            let pkg = factory.CreatePackage()?;
            let parts = pkg.GetPartSet()?;
            let mut relations = None;
            for &(name, id, xml) in files {
                let uri = factory.CreatePartUri(&HSTRING::from(name))?;
                let part = parts.CreatePart(&uri, w!("application/xml"), OPC_COMPRESSION_NORMAL)?;
                if relations.is_none() {
                    relations = Some(part.GetRelationshipSet()?);
                }
                if !id.is_empty() {
                    relations.as_ref().expect("主部件").CreateRelationship(
                        &HSTRING::from(id), w!("urn:cabin:test"), &uri, OPC_URI_TARGET_MODE_INTERNAL,
                    )?;
                }
                part.GetContentStream()?.Write(xml.as_ptr().cast(), xml.len() as u32, None).ok()?;
            }
            let dest = factory.CreateStreamOnFile(
                &HSTRING::from(fixture.0.as_os_str()), OPC_STREAM_IO_WRITE, ptr::null(), 0,
            )?;
            factory.WritePackageToStream(&pkg, OPC_WRITE_DEFAULT, &dest)
        }
    })?;
    Ok(fixture)
}

fn lines(doc: &PreviewDoc) -> Vec<(&str, bool)> {
    doc.paragraphs.iter().map(|p| match p.inlines.as_slice() {
        [PreviewInline::Run { text, bold, .. }] => (text.as_str(), *bold),
        _ => panic!("每行应当只有一个文字块"),
    }).collect()
}

#[test]
fn workbook_resolves_shared_inline_and_cached_values_in_visible_sheet_order() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let file = fixture("xlsx", &[
        ("/xl/workbook.xml", "", r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
          <sheets><sheet name="隐藏" state="hidden" r:id="hidden"/>
          <sheet name="仪表 &amp; 功能" r:id="rId9"/><sheet name="第二张" r:id="rId1"/></sheets></workbook>"#),
        ("/xl/sharedStrings.xml", "", "<sst><si/><si><r><t>车</t></r><r><t>速</t></r><rPh><t>su</t></rPh></si></sst>"),
        ("/xl/worksheets/sheet1.xml", "rId1", r#"<worksheet><sheetData><row><c r="A1" t="b"><v>1</v></c></row></sheetData></worksheet>"#),
        ("/xl/worksheets/sheet9.xml", "rId9", r#"<worksheet><sheetData>
          <row hidden="1"><c r="A1"><v>99</v></c></row>
          <row><c r="A2" t="s"><v>1</v></c><c r="B2"/><c r="C2" t="inlineStr"><is><t>正常</t></is></c></row>
          <row><c r="B3"><f>2+3</f><v>5</v></c></row></sheetData></worksheet>"#),
    ])?;
    let doc = read(&file.0, OfficeKind::Workbook, || false)?;
    assert_eq!(lines(&doc), [
        ("仪表 & 功能", true), ("A2  车速   |   C2  正常", false), ("B3  5", false),
        ("第二张", true), ("A1  TRUE", false),
    ]);
    assert!(!doc.truncated);
    fs::remove_file(&file.0)?;
    Ok(())
}

#[test]
fn word_and_slides_preserve_paragraphs_and_ignore_hidden_slides() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let word = fixture("docx", &[("/word/document.xml", "", r#"<w:document xmlns:w="urn:word">
        <w:body><w:p><w:r><w:t>中文</w:t><w:tab/><w:t>&lt;A&gt;</w:t></w:r></w:p>
        <w:p><w:t>下一段</w:t></w:p></w:body></w:document>"#)])?;
    let doc = read(&word.0, OfficeKind::Document, || false)?;
    assert_eq!(lines(&doc), [("中文\t<A>", false), ("下一段", false)]);

    let slides = fixture("pptx", &[
        ("/ppt/presentation.xml", "", r#"<presentation xmlns:rel="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
           <sldIdLst><sldId id="256" rel:id="one"/><sldId id="257" rel:id="two"/></sldIdLst></presentation>"#),
        ("/ppt/slides/slide2.xml", "one", r#"<sld show="0"><p><t>隐藏</t></p></sld>"#),
        ("/ppt/slides/slide1.xml", "two", r#"<sld xmlns:a="urn:drawing"><a:p><a:r><a:t>标题</a:t></a:r></a:p></sld>"#),
    ])?;
    let doc = read(&slides.0, OfficeKind::Presentation, || false)?;
    assert_eq!(lines(&doc), [("第 2 张幻灯片", true), ("标题", false)]);
    Ok(())
}

#[test]
fn rejects_dtd_damaged_and_cancelled_documents() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let file = fixture("docx", &[("/word/document.xml", "", r#"<!DOCTYPE p [<!ENTITY a "text">]><p><t>&a;</t></p>"#)])?;
    assert!(read(&file.0, OfficeKind::Document, || false).is_err());
    assert_eq!(read(&file.0, OfficeKind::Document, || true), Err(PortError::Cancelled));
    fs::write(&file.0, b"not an office package")?;
    assert!(read(&file.0, OfficeKind::Document, || false).is_err());
    Ok(())
}

#[test]
fn text_budget_never_splits_a_multibyte_character() {
    let mut output = Output::default();
    output.line(&"表".repeat(MAX_TEXT_BYTES));
    assert!(output.doc.truncated);
    assert_eq!(output.bytes, MAX_TEXT_BYTES / 3 * 3);
}

// 用系统结构化存储写出两个流。片段物理顺序与正文顺序相反，最后一个片段还包含正文外的文字。
fn legacy_fixture(flags: u16, bad_offset: bool) -> Result<Fixture> {
    use windows::Win32::System::Com::StructuredStorage::StgCreateDocfile;
    use windows::Win32::System::Com::{STGM_CREATE, STGM_READWRITE, STGM_SHARE_EXCLUSIVE};

    let file = Fixture(std::env::temp_dir().join(format!(
        "cabin-{}-{flags}-{bad_offset}-旧文档.doc", std::process::id()
    )));
    let mut word = vec![0u8; 4096];
    for (offset, value) in [
        (0, 0xa5ec), (2, 0xc1), (0x0a, flags), (0x20, 14), (0x3e, 22), (0x98, 93),
    ] {
        word[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    let ansi = b"\x93Word\x94\r";
    let body = "第一列\u{7}第二列\r\u{13}HYPERLINK link\u{14}显示文字\u{15}\r";
    let main = ansi.len() as u32 + body.encode_utf16().count() as u32;
    let extra = "页眉\r";
    let all = main + extra.encode_utf16().count() as u32;
    let wide = body.encode_utf16().chain(extra.encode_utf16())
        .flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    word[1024..1024 + wide.len()].copy_from_slice(&wide);
    word[2048..2048 + ansi.len()].copy_from_slice(ansi);
    // CLX 前有无关数据，且 Pcdt 前另有一条格式记录。
    let mut table = vec![0; 10];
    table.extend([1, 2, 0, 0, 0, 2]);
    table.extend(28u32.to_le_bytes());
    for cp in [0, ansi.len() as u32, all] {
        table.extend(cp.to_le_bytes());
    }
    for fc in [0x4000_1000u32, if bad_offset { 8000 } else { 1024 }] {
        table.extend([0, 0]);
        table.extend(fc.to_le_bytes());
        table.extend([0, 0]);
    }
    for (offset, value) in [
        (0x40, 4096), (0x4c, main), (0x54, all - main - 1),
        (0x1a2, 10), (0x1a6, table.len() as u32 - 10),
    ] {
        word[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    package::with_mta(|| {
        let mode = STGM_CREATE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE;
        let name = if flags & 0x200 != 0 { w!("1Table") } else { w!("0Table") };
        // SAFETY: 临时文档只在本次测试的 MTA 内创建，两个字节数组在同步写入期间存活。
        unsafe {
            let storage = StgCreateDocfile(&HSTRING::from(file.0.as_os_str()), mode, None)?;
            for (name, bytes) in [(w!("WordDocument"), word), (name, table)] {
                let stream = storage.CreateStream(name, mode, 0, 0)?;
                stream.Write(bytes.as_ptr().cast(), bytes.len() as u32, None).ok()?;
            }
            storage.Commit(0)
        }
    })?;
    Ok(file)
}

#[test]
fn legacy_word_reads_mixed_pieces_from_either_table_and_releases_file() -> std::result::Result<(), Box<dyn std::error::Error>> {
    for flags in [0, 0x0200] {
        let file = legacy_fixture(flags, false)?;
        let doc = read(&file.0, OfficeKind::LegacyWord, || false)?;
        assert_eq!(lines(&doc), [
            ("“Word”", false), ("第一列\t第二列", false), ("显示文字", false),
        ]);
        assert!(!doc.truncated);
        fs::remove_file(&file.0)?;
    }
    Ok(())
}

#[test]
fn legacy_word_rejects_encrypted_and_invalid_data_and_honors_cancellation() -> Result<()> {
    for (flags, bad_offset) in [(0x100, false), (0x200, true)] {
        let file = legacy_fixture(flags, bad_offset)?;
        assert!(read(&file.0, OfficeKind::LegacyWord, || false).is_err());
    }
    let file = legacy_fixture(0x400, false)?;
    let started = std::cell::Cell::new(false);
    assert_eq!(read(&file.0, OfficeKind::LegacyWord, || started.replace(true)), Err(PortError::Cancelled));
    Ok(())
}
