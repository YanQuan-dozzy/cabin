//! 最小 PNG 编码器：8bit RGBA + zlib **存储块**（不压缩）。
//!
//! 为什么自己写而不是引 `image`／`png`：这里只需要"把一块 BGRA 塞进 PNG 容器"，
//! 图标是 16–256px 的离散色块，压缩率换来的是 CRC/adler/Huffman 三套代码和一个
//! 30+ crate 的依赖树。存储块是 zlib 合法子集，`Image`/`BitmapDecoder` 都能读。
//!
//! 代价：文件更大（每像素 4 字节 + 每行 1 字节）。16px 图标约 1.1 KB，一屏 60 个
//! 全部不同也只有 60 KB 量级，且它们都在进程内的 `Arc<[u8]>` 里，不进磁盘。

use cabin_core::ports::IconBitmap;

/// PNG 文件签名（8 字节，含 CRLF 与 EOF 标记，专门用来抓传输时被改成文本模式的错误）。
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// 单个 DEFLATE 存储块的上限：LEN 是 16 位无符号。
const STORED_BLOCK_MAX: usize = 65_535;

/// 把位图编码成 PNG。
///
/// 输入是 **BGRA、非预乘**（见 `cabin_core::ports::IconBitmap`），输出是标准 RGBA PNG。
pub fn encode_png(bitmap: &IconBitmap) -> Vec<u8> {
    let pixel_data = scanlines(bitmap);

    let mut out = Vec::with_capacity(pixel_data.len() + 128);
    out.extend_from_slice(&SIGNATURE);

    let mut header = [0u8; 13];
    header[..4].copy_from_slice(&bitmap.width.to_be_bytes());
    header[4..8].copy_from_slice(&bitmap.height.to_be_bytes());
    header[8] = 8; // 每通道 8 位
    header[9] = 6; // 颜色类型 6：真彩 + alpha
    header[10] = 0; // 压缩方法：deflate（唯一合法值）
    header[11] = 0; // 过滤方法：0（唯一合法值）
    header[12] = 0; // 不交错
    push_chunk(&mut out, b"IHDR", &header);
    push_chunk(&mut out, b"IDAT", &zlib_stored(&pixel_data));
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// 逐行展开成 PNG 的扫描行格式：`[filter=0][RGBA…]`。
fn scanlines(bitmap: &IconBitmap) -> Vec<u8> {
    let stride = bitmap.width as usize * 4;
    let mut raw = Vec::with_capacity(bitmap.height as usize * (stride + 1));
    let mut row = vec![0u8; stride];

    for y in 0..bitmap.height as usize {
        // filter 0（None）：图标要么是大片纯色，要么本来就是不透明位图，Paeth/Sub 的收益
        // 抵不上解码器多一条分支。选 None 还有个好处：测试里能逐字节回读校验。
        raw.push(0);

        let start = y * stride;
        match bitmap.pixels.get(start..start + stride) {
            Some(source) => row.copy_from_slice(source),
            None => {
                // 缓冲区偏短（平台层写错）不能让 UI 线程 panic：缺的部分按全透明补齐，
                // 用户看到"图标没出来"，而不是整个窗口消失。
                row.fill(0);
                if let Some(tail) = bitmap.pixels.get(start..) {
                    let take = tail.len().min(stride);
                    row[..take].copy_from_slice(&tail[..take]);
                }
            }
        }

        // BGRA → RGBA：PNG 的通道序是 R,G,B,A。
        for pixel in row.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        raw.extend_from_slice(&row);
    }

    raw
}

/// 包装成 zlib 流：2 字节头 + 若干存储块 + 4 字节 adler32。
fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let blocks = raw.len().div_ceil(STORED_BLOCK_MAX);
    let mut out = Vec::with_capacity(raw.len() + blocks * 5 + 6);
    // CMF 0x78 = deflate + 32K 窗口；FLG 0x01 让 (CMF<<8|FLG) 能被 31 整除（头部校验位）。
    // 不用 0x9C：那是"最快压缩"档，而我们发的是存储块，压缩级别在这里没有意义。
    out.push(0x78);
    out.push(0x01);

    let mut offset = 0;
    loop {
        let len = (raw.len() - offset).min(STORED_BLOCK_MAX);
        let last = offset + len == raw.len();
        // BFINAL 是低 1 位，BTYPE=00 表示存储块（其后的 LEN/NLEN 就是原始字节）。
        out.push(if last { 0x01 } else { 0x00 });
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&(!(len as u16)).to_le_bytes());
        out.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
        if last {
            break;
        }
    }

    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

/// 写一个 PNG 块：长度 + 类型 + 数据 + CRC32（CRC 覆盖类型与数据，不含长度）。
fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// CRC32（IEEE 802.3，反射多项式 0xEDB88320）。PNG 每个块都要带。
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        let index = ((crc ^ byte as u32) & 0xFF) as usize;
        crc = CRC_TABLE[index] ^ (crc >> 8);
    }
    !crc
}

/// adler32（zlib 的流校验）。`a` 是字节和，`b` 是 `a` 的前缀和。
pub fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u64 = 65_521;
    // 用 u64 累加：u32 在 5552 字节的块里就会溢出（b 的量级是 n²/2·255）。
    let (mut a, mut b) = (1u64, 0u64);
    for chunk in bytes.chunks(5552) {
        for &byte in chunk {
            a += byte as u64;
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    ((b << 16) | a) as u32
}

const fn build_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 0 {
                value >> 1
            } else {
                0xEDB8_8320 ^ (value >> 1)
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

/// 缓存读回时校验 PNG 的**结构**：签名、块边界、CRC、IHDR 字段、至少一个 IDAT、
/// IEND 必须正好收在文件尾。
///
/// 只做容器层面的检查，不重新解码像素（一次命中要走热路径，解码比读文件还贵）。
/// 挡住的是磁盘满 / 断电 / 外部工具改坏留下的半截图、CRC 错位与缺块的文件——
/// 这类文件交给图像控件只会静默不显示，留着缓存还会每次进目录重复读一遍坏数据。
/// 本应用只写 8 位 RGBA、非隔行的 PNG，所以其余 IHDR 组合一律视为损坏。
/// 单个维度上限用来拦住坏头部声明的超大尺寸（正常缩略图 / 图标远小于它）。
const MAX_PNG_DIMENSION: u32 = 16_384;

pub(crate) fn validate_png(bytes: &[u8]) -> bool {
    if bytes.len() < 8 + 25 + 12 || bytes[..8] != SIGNATURE {
        return false;
    }
    let mut offset = 8usize;
    let mut seen_header = false;
    let mut seen_data = false;
    while offset < bytes.len() {
        let rest = &bytes[offset..];
        if rest.len() < 12 {
            return false;
        }
        let length = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        let Some(end) = offset.checked_add(12).and_then(|value| value.checked_add(length)) else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        let kind = &bytes[offset + 4..offset + 8];
        let data_end = offset + 8 + length;
        let data = &bytes[offset + 8..data_end];
        let stored_crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);
        if crc32(&bytes[offset + 4..data_end]) != stored_crc {
            return false;
        }
        if !seen_header {
            if kind != b"IHDR" || length != 13 {
                return false;
            }
            let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
            let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
            if width == 0
                || height == 0
                || width > MAX_PNG_DIMENSION
                || height > MAX_PNG_DIMENSION
            {
                return false;
            }
            if data[8] != 8 || data[9] != 6 || data[10] != 0 || data[11] != 0 || data[12] != 0 {
                return false;
            }
            seen_header = true;
        } else if kind == b"IHDR" {
            return false;
        } else if kind == b"IDAT" {
            if length == 0 {
                return false;
            }
            seen_data = true;
        } else if kind == b"IEND" {
            return length == 0 && seen_data && end == bytes.len();
        }
        offset = end;
    }
    // 没有 IEND 收尾。
    false
}

/// 编译期生成的查表，比运行时 `OnceLock` 少一次间接跳转。
static CRC_TABLE: [u32; 256] = build_crc_table();

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(width: u32, height: u32, pixels: Vec<u8>) -> IconBitmap {
        assert_eq!(pixels.len(), width as usize * height as usize * 4);
        IconBitmap {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn crc32_matches_known_vectors() {
        // 标准自检值（"123456789" 的 CRC-32 是固定答案，任何实现都必须对上）。
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        // 空输入是 0；"IEND" 块的 CRC 是 PNG 规范里的常数，用来抓表生成写错。
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn adler32_matches_spec_example() {
        assert_eq!(adler32(b""), 1);
        // RFC 1950 的例子
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn png_roundtrips_pixels_and_row_order() {
        // 每行颜色不同、每列 alpha 不同：行序颠倒或通道序写错都会被抓到。
        let pixels = vec![
            10, 20, 30, 255, // BGRA
            40, 50, 60, 128, //
            70, 80, 90, 0, //
            100, 110, 120, 255, //
            130, 140, 150, 200, //
            160, 170, 180, 64,
        ];
        let source = bitmap(3, 2, pixels.clone());
        let decoded = decode::png(&encode_png(&source));

        assert_eq!((decoded.width, decoded.height), (3, 2));
        for (index, rgba) in decoded.pixels.iter().enumerate() {
            let bgra = &pixels[index * 4..index * 4 + 4];
            assert_eq!(
                rgba,
                &[bgra[2], bgra[1], bgra[0], bgra[3]],
                "第 {index} 个像素通道序不对"
            );
        }
    }

    #[test]
    fn png_spans_multiple_stored_blocks() {
        // 200x100 = 80100 字节扫描行，跨过 65535 的存储块边界。
        let mut pixels = Vec::with_capacity(200 * 100 * 4);
        for y in 0..100u32 {
            for x in 0..200u32 {
                pixels.extend_from_slice(&[x as u8, y as u8, (x ^ y) as u8, 255]);
            }
        }
        let source = bitmap(200, 100, pixels.clone());
        let png = encode_png(&source);
        let decoded = decode::png(&png);

        assert_eq!((decoded.width, decoded.height), (200, 100));
        assert_eq!(decoded.pixels.len(), 20_000);
        for (index, rgba) in decoded.pixels.iter().enumerate() {
            assert_eq!(rgba[0], pixels[index * 4 + 2]);
            assert_eq!(rgba[1], pixels[index * 4 + 1]);
            assert_eq!(rgba[2], pixels[index * 4], "第 {index} 个像素 R/B 搞反");
            assert_eq!(rgba[3], pixels[index * 4 + 3]);
        }
    }

    #[test]
    fn short_pixel_buffer_is_padded_not_panicking() {
        // 平台层给少一行：应当补成全透明，而不是让 UI 线程崩掉。
        // 这里刻意绕过 `bitmap()` 的长度断言来构造一个"坏"位图。
        let source = IconBitmap {
            width: 2,
            height: 2,
            pixels: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        let decoded = decode::png(&encode_png(&source));
        assert_eq!(decoded.pixels.len(), 4);
        assert_eq!(decoded.pixels[0], [3, 2, 1, 4]);
        assert_eq!(decoded.pixels[2], [0, 0, 0, 0]);
    }

    /// 只认存储块的解码器：用来回读像素。
    ///
    /// 只断言"签名 + 尺寸"是抓不到 bug 的——行序反了、B/R 没换、filter 字节漏写，
    /// 尺寸都对。这里按 PNG 规范真的解一遍，并要求 filter 全是 None。
    mod decode {
        use super::super::{SIGNATURE, adler32, crc32};

        pub(super) struct Png {
            pub width: u32,
            pub height: u32,
            /// 逐行 top-down、通道序 RGBA。
            pub pixels: Vec<[u8; 4]>,
        }

        fn be32(bytes: &[u8], at: usize) -> u32 {
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        }

        pub(super) fn png(bytes: &[u8]) -> Png {
            assert_eq!(&bytes[..8], &SIGNATURE, "PNG 签名不对");

            let (mut width, mut height) = (0u32, 0u32);
            let mut idat = Vec::new();
            let mut saw_end = false;
            let mut pos = 8;

            while pos < bytes.len() {
                let len = be32(bytes, pos) as usize;
                let kind = &bytes[pos + 4..pos + 8];
                let data = &bytes[pos + 8..pos + 8 + len];
                let crc = be32(bytes, pos + 8 + len);
                assert_eq!(
                    crc,
                    crc32(&bytes[pos + 4..pos + 8 + len]),
                    "块 {:?} 的 CRC 不对",
                    String::from_utf8_lossy(kind)
                );

                match kind {
                    b"IHDR" => {
                        assert_eq!(len, 13, "IHDR 长度必须是 13");
                        width = be32(data, 0);
                        height = be32(data, 4);
                        assert_eq!(data[8], 8, "位深必须是 8");
                        assert_eq!(data[9], 6, "颜色类型必须是 6（RGBA）");
                        assert_eq!(&data[10..13], &[0, 0, 0], "压缩/过滤/交错必须为 0");
                    }
                    b"IDAT" => idat.extend_from_slice(data),
                    b"IEND" => {
                        assert_eq!(len, 0, "IEND 不能带数据");
                        saw_end = true;
                    }
                    other => panic!("出现了未预期的块 {:?}", String::from_utf8_lossy(other)),
                }

                pos += 12 + len;
            }

            assert!(saw_end, "缺少 IEND");
            assert!(width > 0 && height > 0, "尺寸读失败");

            let raw = inflate_stored(&idat);
            let stride = width as usize * 4;
            assert_eq!(
                raw.len(),
                height as usize * (stride + 1),
                "扫描行总长度不对（漏写 filter 字节或多写一行都会在这里暴露）"
            );

            let mut pixels = Vec::with_capacity(width as usize * height as usize);
            for y in 0..height as usize {
                let row = y * (stride + 1);
                assert_eq!(raw[row], 0, "第 {y} 行的 filter 必须是 None");
                for x in 0..width as usize {
                    let at = row + 1 + x * 4;
                    pixels.push([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
                }
            }

            Png {
                width,
                height,
                pixels,
            }
        }

        /// 解 zlib 流，只接受存储块。
        fn inflate_stored(zlib: &[u8]) -> Vec<u8> {
            assert!(zlib.len() >= 6, "zlib 流太短");
            assert_eq!(
                (((zlib[0] as u16) << 8) | zlib[1] as u16) % 31,
                0,
                "zlib 头校验位不通过"
            );

            let mut pos = 2;
            let mut out = Vec::new();
            loop {
                let header = zlib[pos];
                pos += 1;
                assert_eq!(header & 0b110, 0, "只接受存储块（BTYPE=00）");
                let len = u16::from_le_bytes([zlib[pos], zlib[pos + 1]]) as usize;
                let nlen = u16::from_le_bytes([zlib[pos + 2], zlib[pos + 3]]);
                pos += 4;
                assert_eq!(len as u16, !nlen, "LEN 与 NLEN 必须互补");
                out.extend_from_slice(&zlib[pos..pos + len]);
                pos += len;
                if header & 1 == 1 {
                    break;
                }
            }

            assert_eq!(be32(zlib, pos), adler32(&out), "adler32 不对");
            out
        }
    }

    #[test]
    fn validates_a_well_formed_png_and_rejects_structural_damage() {
        let source = bitmap(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 128]);
        let good = encode_png(&source);
        assert!(validate_png(&good), "自己编出来的 PNG 必须通过");

        // 每一处截断都要被拒：签名短、块头不完整、数据缺尾、IEND 缺失。
        for cut in [0, 7, 8, 20, good.len() - 13, good.len() - 1] {
            assert!(!validate_png(&good[..cut]), "截到 {cut} 字节不能通过");
        }

        // 改坏 CRC、改坏块类型、尾部多出垃圾都不行。
        let mut bad_crc = good.clone();
        let crc_at = bad_crc.len() - 13;
        bad_crc[crc_at] ^= 0xff;
        assert!(!validate_png(&bad_crc));
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(!validate_png(&trailing));
        let mut bad_type = good.clone();
        bad_type[12] = b'X';
        assert!(!validate_png(&bad_type));

        // 零尺寸 / 超出上限的 IHDR 也要拦住，再补回正确 CRC 以免只是 CRC 错误。
        for (width, height) in [(0u32, 1u32), (1, 0), (MAX_PNG_DIMENSION + 1, 1)] {
            let mut header = [0u8; 13];
            header[..4].copy_from_slice(&width.to_be_bytes());
            header[4..8].copy_from_slice(&height.to_be_bytes());
            header[8] = 8;
            header[9] = 6;
            header[10] = 0;
            header[11] = 0;
            header[12] = 0;
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&SIGNATURE);
            bytes.extend_from_slice(&(header.len() as u32).to_be_bytes());
            bytes.extend_from_slice(b"IHDR");
            bytes.extend_from_slice(&header);
            bytes.extend_from_slice(&crc32(&bytes[8..]).to_be_bytes());
            bytes.extend_from_slice(&0u32.to_be_bytes());
            bytes.extend_from_slice(b"IEND");
            bytes.extend_from_slice(&crc32(b"IEND").to_be_bytes());
            assert!(
                !validate_png(&bytes),
                "{width}x{height} 不该通过"
            );
        }
    }
}
