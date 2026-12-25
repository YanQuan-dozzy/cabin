//! Word 97–2003 的二进制正文。按 [MS-DOC] §2.4.1 的字符位置表读当前版本，
//! 避免从整个复合文件中捞出旧版本残留文字、图片和嵌入对象。

use std::path::Path;

use windows::core::{HSTRING, Result, w};
use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG};
use windows::Win32::System::Com::StructuredStorage::StgOpenStorage;
use windows::Win32::System::Com::{
    IStream, STGM_READ, STGM_SHARE_DENY_NONE, STGM_SHARE_EXCLUSIVE, STGM_TRANSACTED, STREAM_SEEK_SET,
};

use super::{MAX_TEXT_BYTES, Output};

// FibRgFcLcb97 的 fcClx 和 lcbClx 在所有支持的版本中都在同一位置。
// 只读到这对字段即可。CLX 单独限长，避免损坏的表长度触发大分配。
const HEADER_LEN: usize = 0x1aa;
const MAX_CLX: usize = 4 * 1024 * 1024;

pub(super) fn read(path: &Path, cancelled: &dyn Fn() -> bool, output: &mut Output) -> Result<()> {
    // SAFETY: 在已初始化的 MTA 内只读打开本地存储，不激活文件中的任何 OLE 对象。
    // 共享文件时用事务模式，避免预览期间独占用户正在编辑的原文件。
    let (storage, word) = unsafe {
        let storage = StgOpenStorage(
            &HSTRING::from(path.as_os_str()), None,
            STGM_READ | STGM_TRANSACTED | STGM_SHARE_DENY_NONE, None, 0,
        )?;
        let word = storage.OpenStream(w!("WordDocument"), None, STGM_READ | STGM_SHARE_EXCLUSIVE, 0)?;
        (storage, word)
    };
    let fib = read_at(&word, 0, HEADER_LEN)?;
    let flags = short(&fib, 0x0a)?;
    // 检查签名、版本、加密标志和 FIB 各段的长度，之后才能使用固定偏移。
    if short(&fib, 0)? != 0xa5ec
        || !matches!(short(&fib, 2)?, 0xc1 | 0xd9 | 0x101 | 0x10c | 0x112)
        || flags & 0x8100 != 0
        || short(&fib, 0x20)? != 14
        || short(&fib, 0x3e)? != 22
        || short(&fib, 0x98)? < 34
    {
        return Err(E_INVALIDARG.into());
    }
    let word_end = long(&fib, 0x40)?;
    let body_len = long(&fib, 0x4c)?;
    let clx_offset = long(&fib, 0x1a2)?;
    let clx_len = long(&fib, 0x1a6)? as usize;
    if !(1..=i32::MAX as u32).contains(&body_len) || !(21..=MAX_CLX).contains(&clx_len) {
        return Err(E_INVALIDARG.into());
    }
    let name = if flags & 0x0200 == 0 { w!("0Table") } else { w!("1Table") };
    // SAFETY: 名称仅来自上面两个常量，读取与 WordDocument 属于同一存储的表。
    let table = unsafe { storage.OpenStream(name, None, STGM_READ | STGM_SHARE_EXCLUSIVE, 0)? };
    let clx = read_at(&table, clx_offset, clx_len)?;
    let pieces = piece_table(&clx)?;
    let count = (pieces.len() - 4) / 12;
    let (positions, descriptors) = pieces.split_at(4 * (count + 1));
    if long(positions, 0)? != 0 || long(positions, 4 * count)? < body_len {
        return Err(E_INVALIDARG.into());
    }

    // ccpText 之后可能紧接脚注、页眉、批注等子文档。先限制主文档的字符数，
    // 再由 Output 按 UTF-8 字节和段落数截断。合并片段后解码，保留跨片段代理对。
    let limit = body_len.min(MAX_TEXT_BYTES as u32);
    let mut units = Vec::with_capacity(limit as usize);
    for (i, piece) in descriptors.as_chunks::<8>().0.iter().enumerate() {
        if cancelled() {
            return Err(E_ABORT.into());
        }
        let start = long(positions, 4 * i)?;
        let end = long(positions, 4 * (i + 1))?.min(limit);
        if end <= start {
            return Err(E_INVALIDARG.into());
        }
        let fc = long(piece, 2)?;
        let compressed = fc & 0x4000_0000 != 0;
        let offset = (fc & 0x3fff_ffff) / if compressed { 2 } else { 1 };
        let len = (end - start) * if compressed { 1 } else { 2 };
        if offset < HEADER_LEN as u32 || offset + len > word_end {
            return Err(E_INVALIDARG.into());
        }
        let bytes = read_at(&word, offset, len as usize)?;
        if compressed {
            // FcCompressed 的单字节标点对应西文代码页，不能随系统区域切换成 GBK。
            let text = cabin_fs_win::decode_with_codepage(&bytes, 1252).ok_or(E_INVALIDARG)?;
            units.extend(text.encode_utf16());
        } else {
            units.extend(bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes));
        }
        if end == limit {
            break;
        }
    }
    paragraphs(&String::from_utf16_lossy(&units), output)?;
    output.doc.truncated |= body_len > limit;
    Ok(())
}

fn piece_table(mut clx: &[u8]) -> Result<&[u8]> {
    // CLX 由可选的 Prc 格式记录和一个 Pcdt 组成。n 个 8 字节 Pcd 对应 n+1 个 4 字节 CP。
    while clx.first() == Some(&1) {
        let length = short(clx, 1)? as usize;
        clx = clx.get(3 + length..).ok_or(E_INVALIDARG)?;
    }
    let length = long(clx, 1)? as usize;
    let pieces = &clx[5..];
    if clx[0] != 2 || length != pieces.len() || length < 16 || !(length - 4).is_multiple_of(12) {
        return Err(E_INVALIDARG.into());
    }
    Ok(pieces)
}

fn paragraphs(text: &str, output: &mut Output) -> Result<()> {
    let mut line = String::new();
    // 域可以嵌套。保留保存的显示结果，跳过超链接地址等域指令。
    let mut fields = Vec::new();
    for ch in text.chars() {
        match ch {
            '\u{13}' if fields.len() >= 64 => return Err(E_INVALIDARG.into()),
            '\u{13}' => fields.push(false),
            '\u{14}' => *fields.last_mut().ok_or(E_INVALIDARG)? = true,
            '\u{15}' => { fields.pop().ok_or(E_INVALIDARG)?; }
            _ if fields.contains(&false) => continue,
            '\r' | '\n' | '\u{b}' | '\u{c}' => {
                output.line(&line);
                line.clear();
                if output.doc.truncated {
                    return Ok(());
                }
            }
            '\u{7}' | '\t' => line.push('\t'),
            '\u{1e}' => line.push('-'),
            _ if !ch.is_control() => line.push(ch),
            _ => {}
        }
    }
    output.line(&line);
    Ok(())
}

fn short(data: &[u8], start: usize) -> Result<u16> {
    let bytes = data.get(start..).and_then(|b| b.first_chunk()).ok_or(E_INVALIDARG)?;
    Ok(u16::from_le_bytes(*bytes))
}

fn long(data: &[u8], start: usize) -> Result<u32> {
    let bytes = data.get(start..).and_then(|b| b.first_chunk()).ok_or(E_INVALIDARG)?;
    Ok(u32::from_le_bytes(*bytes))
}

fn read_at(stream: &IStream, offset: u32, len: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    let mut read = 0;
    // SAFETY: 调用方限制了读取大小。IStream 仅写 len 字节，S_FALSE 短读也必须拒绝。
    unsafe {
        stream.Seek(i64::from(offset), STREAM_SEEK_SET, None)?;
        stream.Read(bytes.as_mut_ptr().cast(), len as u32, Some(&mut read)).ok()?;
    }
    if read as usize != len {
        return Err(E_INVALIDARG.into());
    }
    Ok(bytes)
}
