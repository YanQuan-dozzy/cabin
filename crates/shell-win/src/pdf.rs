//! 系统 PDF 渲染作为预览窗格的后备。WinRT 对象和文件句柄只活在单页后台任务内。

use std::path::Path;
use std::sync::Arc;

use cabin_core::ports::{PortError, PortResult};
use windows::Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::Win32::Foundation::ERROR_WRONG_PASSWORD;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::{GUID, HRESULT, HSTRING};

use crate::com::map_error;

// 适应高 DPI 的窄窗格，同时限制极端纸张比例和快速翻页时的临时位图。
const MAX_RENDER_SIDE: u32 = 2048;
const MAX_PNG_BYTES: u32 = 20 * 1024 * 1024;
// 此 GUID 是 Windows.Graphics.Imaging.BitmapEncoder.PngEncoderId，预览可以直接使用其输出。
const PNG_ENCODER: GUID = GUID::from_u128(0x27949969_876a_41d7_9447_568f6a35a4dc);
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// 系统渲染出的一个 PDF 页面及文档的总页数。
#[derive(Debug)]
pub struct PdfPagePreview {
    pub page_count: u32,
    pub width_px: u32,
    pub height_px: u32,
    pub png: Arc<[u8]>,
}

/// 在后台线程读取绝对文件路径并渲染从零开始的指定页；取消后不会继续读取或返回页面。
pub fn render_page(
    path: &Path,
    page: u32,
    desired_width_px: u32,
    is_cancelled: impl Fn() -> bool,
) -> PortResult<PdfPagePreview> {
    check_cancelled(&is_cancelled)?;
    if !path.is_absolute() {
        return Err(PortError::Unsupported("该位置的 PDF 预览"));
    }

    // SAFETY: 由后台工作线程调用，异步完成无需在本线程泵窗口消息。
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(map_error)?;
    let _apartment = PdfApartment;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
        .and_then(|operation| operation.join())
        .map_err(map_error)?;
    check_cancelled(&is_cancelled)?;
    let document = PdfDocument::LoadFromFileAsync(&file)
        .and_then(|operation| operation.join())
        .map_err(|error| {
            if error.code() == HRESULT::from_win32(ERROR_WRONG_PASSWORD.0) {
                PortError::Io("此 PDF 需要密码，请在默认应用中打开".into())
            } else {
                map_error(error)
            }
        })?;
    check_cancelled(&is_cancelled)?;
    let page_count = document.PageCount().map_err(map_error)?;
    if page >= page_count {
        return Err(PortError::NotFound);
    }

    let page = document.GetPage(page).map_err(map_error)?;
    let result = render_png(&page, desired_width_px, &is_cancelled);
    // 即使取消或编码失败，页面也要释放；文档和文件对象随这次请求一起销毁。
    let _ = page.Close();
    let (png, width_px, height_px) = result?;
    check_cancelled(&is_cancelled)?;
    Ok(PdfPagePreview {
        page_count,
        width_px,
        height_px,
        png,
    })
}

struct PdfApartment;

impl Drop for PdfApartment {
    fn drop(&mut self) {
        // SAFETY: 在创建本值且成功初始化 WinRT 的同一线程销毁，与那次初始化配对。
        unsafe { RoUninitialize() };
    }
}

fn render_png(
    page: &PdfPage,
    desired_width_px: u32,
    is_cancelled: &impl Fn() -> bool,
) -> PortResult<(Arc<[u8]>, u32, u32)> {
    let size = page.Size().map_err(map_error)?;
    let (width, height) = render_dimensions(size.Width, size.Height, desired_width_px)
        .ok_or_else(|| PortError::Io("PDF 页面尺寸无效".into()))?;
    let options = PdfPageRenderOptions::new().map_err(map_error)?;
    options.SetDestinationWidth(width).map_err(map_error)?;
    options.SetDestinationHeight(height).map_err(map_error)?;
    options.SetBitmapEncoderId(PNG_ENCODER).map_err(map_error)?;
    let stream = InMemoryRandomAccessStream::new().map_err(map_error)?;
    check_cancelled(is_cancelled)?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)
        .and_then(|operation| operation.join())
        .map_err(map_error)?;
    check_cancelled(is_cancelled)?;

    let length = stream.Size().map_err(map_error)?;
    let length = u32::try_from(length)
        .ok()
        .filter(|length| (24..=MAX_PNG_BYTES).contains(length))
        .ok_or_else(|| PortError::Io("PDF 渲染结果的大小无效".into()))?;
    let input = stream.GetInputStreamAt(0).map_err(map_error)?;
    let reader = DataReader::CreateDataReader(&input).map_err(map_error)?;
    let loaded = reader.LoadAsync(length)
        .and_then(|operation| operation.join())
        .map_err(map_error)?;
    if loaded != length {
        return Err(PortError::Io("PDF 渲染结果不完整".into()));
    }

    check_cancelled(is_cancelled)?;
    let mut png = vec![0; length as usize];
    reader.ReadBytes(&mut png).map_err(map_error)?;
    let (width_px, height_px) = png_dimensions(&png)
        .ok_or_else(|| PortError::Io("PDF 渲染结果的图片尺寸无效".into()))?;
    Ok((Arc::from(png), width_px, height_px))
}

fn check_cancelled(is_cancelled: &impl Fn() -> bool) -> PortResult<()> {
    if is_cancelled() {
        Err(PortError::Cancelled)
    } else {
        Ok(())
    }
}

fn render_dimensions(page_width: f32, page_height: f32, width: u32) -> Option<(u32, u32)> {
    if !page_width.is_finite() || !page_height.is_finite() || page_width <= 0.0 || page_height <= 0.0 {
        return None;
    }

    // PDF API 已把旋转计入 Size，两个上限用同一比例保持原始版式。
    let page_width = f64::from(page_width);
    let page_height = f64::from(page_height);
    let width = f64::from(width.clamp(1, MAX_RENDER_SIDE));
    let max_side = f64::from(MAX_RENDER_SIDE);
    let scale = (width / page_width).min(max_side / page_height);
    let side = |length: f64| (length * scale).round().clamp(1.0, max_side) as u32;
    Some((side(page_width), side(page_height)))
}

fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    // 直接使用系统生成的 PNG。以文件头的物理像素为准，UI 无需解码或重新压缩。
    let header = png.strip_prefix(PNG_SIGNATURE)?.strip_prefix(b"\0\0\0\rIHDR")?;
    let (width, remaining) = header.split_first_chunk()?;
    let width = u32::from_be_bytes(*width);
    let height = u32::from_be_bytes(*remaining.first_chunk()?);
    let bounded = |dimension| (1..=MAX_RENDER_SIDE).contains(&dimension);
    (bounded(width) && bounded(height)).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn system_pdf_renders_two_pages_and_releases_the_file() -> Result<(), Box<dyn std::error::Error>> {
        let sequence = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let source = std::env::temp_dir().join(format!("cabin-pdf-{}-{sequence} 测试.pdf", std::process::id()));
        let renamed = source.with_extension("verified.pdf");
        let _cleanup = TestFiles([source.clone(), renamed.clone()]);
        fs::write(&source, two_page_pdf())?;

        let first = render_page(&source, 0, 240, || false)?;
        let second = render_page(&source, 1, 240, || false)?;
        assert_eq!((first.page_count, second.page_count), (2, 2));
        assert_eq!((first.width_px, first.height_px), (240, 120));
        assert_eq!((second.width_px, second.height_px), (240, 480));
        assert_ne!(first.png, second.png);
        assert!(matches!(render_page(&source, 2, 240, || false), Err(PortError::NotFound)));
        assert!(matches!(render_page(&source, 0, 240, || true), Err(PortError::Cancelled)));

        fs::rename(&source, &renamed)?;
        Ok(())
    }

    struct TestFiles([PathBuf; 2]);

    impl Drop for TestFiles {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn two_page_pdf() -> String {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 60] /Resources << >> /Contents 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60 120] /Resources << >> /Contents 5 0 R >>",
            "<< /Length 14 >>\nstream\n0 0 30 30 re f\nendstream",
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).expect("写入 String");
        }
        let xref = pdf.len();
        pdf.push_str("xref\n0 6\n0000000000 65535 f \n");
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ").expect("写入 String");
        }
        writeln!(pdf, "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF")
            .expect("写入 String");
        pdf
    }
}
