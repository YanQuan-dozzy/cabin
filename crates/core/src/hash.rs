//! 文件哈希：CRC32 / MD5 / SHA-1 / SHA-256 / SHA-384 / SHA-512。
//!
//! 对标 Files 的「哈希」属性页（`HashesViewModel`）：一次读盘同时算出全部六种摘要，
//! 对话框里再决定展示哪几种。这里不引第三方 crate，六个算法都是自包含实现——
//! 与 `crates/thumbs` 的 PNG 编码器同一个理由：算法是标准且固定不变的，
//! 引入依赖换不来多少正确性，反而把「无第三方依赖」的约束弄丢了。
//!
//! 大文件按块流式更新，每个块之间检查 [`CancelToken`]：关掉对话框或切走选中项后
//! 后台线程能尽快停下，不会把整个盘读完。

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::ports::CancelToken;

/// 支持的摘要算法。顺序与 Files 的哈希页一致（CRC32、MD5、SHA1、SHA256、SHA384、SHA512）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Algorithm {
    Crc32,
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Algorithm {
    pub const ALL: [Self; 6] = [
        Self::Crc32,
        Self::Md5,
        Self::Sha1,
        Self::Sha256,
        Self::Sha384,
        Self::Sha512,
    ];

    /// 对话框里显示的算法名（通用缩写，不翻译）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Crc32 => "CRC32",
            Self::Md5 => "MD5",
            Self::Sha1 => "SHA1",
            Self::Sha256 => "SHA256",
            Self::Sha384 => "SHA384",
            Self::Sha512 => "SHA512",
        }
    }

    /// 十六进制摘要的字符数。
    pub fn hex_len(self) -> usize {
        match self {
            Self::Crc32 => 8,
            Self::Md5 => 32,
            Self::Sha1 => 40,
            Self::Sha256 => 64,
            Self::Sha384 => 96,
            Self::Sha512 => 128,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Crc32 => 0,
            Self::Md5 => 1,
            Self::Sha1 => 2,
            Self::Sha256 => 3,
            Self::Sha384 => 4,
            Self::Sha512 => 5,
        }
    }
}

/// 六种摘要的结果，下标与 [`Algorithm::ALL`] 对齐。值是小写十六进制。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashResults {
    values: [String; 6],
}

impl HashResults {
    pub fn get(&self, algorithm: Algorithm) -> &str {
        &self.values[algorithm.index()]
    }

    /// 与 `Algorithm::ALL` 同序的 `(算法, 摘要)` 列表。
    pub fn iter(&self) -> impl Iterator<Item = (Algorithm, &str)> {
        Algorithm::ALL
            .into_iter()
            .map(|algorithm| (algorithm, self.get(algorithm)))
    }
}

/// 一次读盘同时更新六个摘要。
#[derive(Debug)]
pub struct MultiHasher {
    crc32: Crc32,
    md5: Md5,
    sha1: Sha1,
    sha256: Sha256,
    sha384: Sha512,
    sha512: Sha512,
}

impl Default for MultiHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiHasher {
    pub fn new() -> Self {
        Self {
            crc32: Crc32::new(),
            md5: Md5::new(),
            sha1: Sha1::new(),
            sha256: Sha256::new(),
            sha384: Sha512::new_sha384(),
            sha512: Sha512::new_sha512(),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.crc32.update(data);
        self.md5.update(data);
        self.sha1.update(data);
        self.sha256.update(data);
        self.sha384.update(data);
        self.sha512.update(data);
    }

    pub fn finalize(self) -> HashResults {
        HashResults {
            values: [
                self.crc32.finalize_hex(),
                self.md5.finalize_hex(),
                self.sha1.finalize_hex(),
                self.sha256.finalize_hex(),
                self.sha384.finalize_hex(),
                self.sha512.finalize_hex(),
            ],
        }
    }
}

/// 哈希计算失败的原因。取消不是错误，但调用方要能和读盘失败区分开。
#[derive(Debug)]
pub enum HashError {
    Cancelled,
    Io(io::Error),
}

impl fmt::Display for HashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use crate::i18n::{tr, tr_args};
        match self {
            Self::Cancelled => f.write_str(tr("已取消")),
            Self::Io(error) => {
                let error = error.to_string();
                f.write_str(&tr_args("读取文件失败：{error}", &[("error", &error)]))
            }
        }
    }
}

impl std::error::Error for HashError {}

impl From<io::Error> for HashError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// 读盘缓冲区大小。64 KiB 与 Windows 的缓存块量级一致，再大对顺序读没有帮助。
const READ_CHUNK: usize = 64 * 1024;

/// 从任意读取器计算全部六种摘要。
pub fn hash_reader<R: Read>(reader: &mut R, cancel: &CancelToken) -> Result<HashResults, HashError> {
    hash_stream(reader, cancel, None, |_, _| {})
}

/// 读盘并逐块回报已读字节数；`total` 是打开文件时拿到的长度，取不到时为 `0`。
///
/// 为什么单独开函数而不是改 [`hash_file`] 的签名：不关心进度的调用方（测试、批量工具）
/// 不必写一个空闭包；回调在后台线程上执行，调用方负责节流。
fn hash_stream<R: Read>(
    reader: &mut R,
    cancel: &CancelToken,
    total: Option<u64>,
    mut progress: impl FnMut(u64, u64),
) -> Result<HashResults, HashError> {
    let mut hasher = MultiHasher::new();
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut read_total = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(HashError::Cancelled);
        }
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(HashError::Io(error)),
        };
        hasher.update(&buffer[..read]);
        read_total += read as u64;
        progress(read_total, total.unwrap_or(0));
    }
    Ok(hasher.finalize())
}

/// 计算本地文件的全部六种摘要。目录、虚拟位置或没有权限时返回 IO 错误。
pub fn hash_file(path: &Path, cancel: &CancelToken) -> Result<HashResults, HashError> {
    hash_file_with_progress(path, cancel, |_, _| {})
}

/// 与 [`hash_file`] 相同，但每读一块调用 `progress(已读字节, 总字节)`。
///
/// 总字节来自打开文件时的长度；文件被截断 / 增长时进度只作参考，最终结果仍以实际读到的内容为准。
pub fn hash_file_with_progress(
    path: &Path,
    cancel: &CancelToken,
    progress: impl FnMut(u64, u64),
) -> Result<HashResults, HashError> {
    let mut file = File::open(path)?;
    let total = file.metadata().map(|meta| meta.len()).ok();
    hash_stream(&mut file, cancel, total, progress)
}

/// 把用户粘贴的摘要与结果比对：去掉首尾空白、忽略大小写。
///
/// 返回命中的算法；同一条摘要理论上不会同时命中两个算法（长度都不同，CRC32 除外），
/// 但保留列表比硬编码「取第一个」更诚实。
pub fn matching_algorithms(input: &str, results: &HashResults) -> Vec<Algorithm> {
    let wanted = input.trim().trim_matches('"').trim().to_ascii_lowercase();
    if wanted.is_empty() {
        return Vec::new();
    }
    Algorithm::ALL
        .into_iter()
        .filter(|algorithm| results.get(*algorithm).eq_ignore_ascii_case(&wanted))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

// —— CRC32（IEEE 802.3）——

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0usize;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 != 0 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

static CRC32_TABLE: [u32; 256] = crc32_table();

#[derive(Debug)]
struct Crc32 {
    state: u32,
}

impl Crc32 {
    fn new() -> Self {
        Self { state: 0xFFFF_FFFF }
    }

    fn update(&mut self, data: &[u8]) {
        let mut state = self.state;
        for &byte in data {
            state = CRC32_TABLE[((state ^ u32::from(byte)) & 0xFF) as usize] ^ (state >> 8);
        }
        self.state = state;
    }

    fn finalize_hex(self) -> String {
        hex(&(self.state ^ 0xFFFF_FFFF).to_be_bytes())
    }
}

// —— MD5（RFC 1321）——

#[derive(Debug)]
struct Md5 {
    state: [u32; 4],
    buffer: [u8; 64],
    buffered: usize,
    total: u64,
}

impl Md5 {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476],
            buffer: [0; 64],
            buffered: 0,
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        let mut rest = data;
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(rest.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&rest[..take]);
            self.buffered += take;
            rest = &rest[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while rest.len() >= 64 {
            let (block, tail) = rest.split_at(64);
            let mut bytes = [0u8; 64];
            bytes.copy_from_slice(block);
            self.compress(&bytes);
            rest = tail;
        }
        if !rest.is_empty() {
            self.buffer[..rest.len()].copy_from_slice(rest);
            self.buffered = rest.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const SHIFT: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
            5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
            4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee,
            0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
            0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be,
            0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
            0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa,
            0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
            0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
            0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
            0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
            0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
            0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05,
            0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
            0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039,
            0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1,
            0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
        ];
        let mut words = [0u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            let start = index * 4;
            *word = u32::from_le_bytes([
                block[start],
                block[start + 1],
                block[start + 2],
                block[start + 3],
            ]);
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        for index in 0..64 {
            let (f, g) = match index {
                0..=15 => ((b & c) | (!b & d), index),
                16..=31 => ((d & b) | (!d & c), (5 * index + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * index + 5) % 16),
                _ => (c ^ (b | !d), (7 * index) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a
                .wrapping_add(f)
                .wrapping_add(K[index])
                .wrapping_add(words[g]);
            b = b.wrapping_add(sum.rotate_left(SHIFT[index]));
            a = temp;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }

    fn finalize_hex(mut self) -> String {
        let bits = self.total.wrapping_mul(8);
        let pad_len = if self.buffered < 56 {
            56 - self.buffered
        } else {
            120 - self.buffered
        };
        let mut padding = [0u8; 72];
        padding[0] = 0x80;
        self.update(&padding[..pad_len]);
        self.update(&bits.to_le_bytes());
        let mut bytes = [0u8; 16];
        for (index, word) in self.state.iter().enumerate() {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        hex(&bytes)
    }
}

// —— SHA-1（FIPS 180-4）——

#[derive(Debug)]
struct Sha1 {
    state: [u32; 5],
    buffer: [u8; 64],
    buffered: usize,
    total: u64,
}

impl Sha1 {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0],
            buffer: [0; 64],
            buffered: 0,
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        let mut rest = data;
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(rest.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&rest[..take]);
            self.buffered += take;
            rest = &rest[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while rest.len() >= 64 {
            let (block, tail) = rest.split_at(64);
            let mut bytes = [0u8; 64];
            bytes.copy_from_slice(block);
            self.compress(&bytes);
            rest = tail;
        }
        if !rest.is_empty() {
            self.buffer[..rest.len()].copy_from_slice(rest);
            self.buffered = rest.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 80];
        for (index, word) in w.iter_mut().take(16).enumerate() {
            let start = index * 4;
            *word = u32::from_be_bytes([
                block[start],
                block[start + 1],
                block[start + 2],
                block[start + 3],
            ]);
        }
        for index in 16..80 {
            w[index] = (w[index - 3] ^ w[index - 8] ^ w[index - 14] ^ w[index - 16])
                .rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = self.state;
        for (index, word) in w.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
    }

    fn finalize_hex(mut self) -> String {
        let bits = self.total.wrapping_mul(8);
        let pad_len = if self.buffered < 56 {
            56 - self.buffered
        } else {
            120 - self.buffered
        };
        let mut padding = [0u8; 72];
        padding[0] = 0x80;
        self.update(&padding[..pad_len]);
        self.update(&bits.to_be_bytes());
        let mut bytes = [0u8; 20];
        for (index, word) in self.state.iter().enumerate() {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        hex(&bytes)
    }
}

// —— SHA-256（FIPS 180-4）——

#[derive(Debug)]
struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    total: u64,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buffer: [0; 64],
            buffered: 0,
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        let mut rest = data;
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(rest.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&rest[..take]);
            self.buffered += take;
            rest = &rest[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while rest.len() >= 64 {
            let (block, tail) = rest.split_at(64);
            let mut bytes = [0u8; 64];
            bytes.copy_from_slice(block);
            self.compress(&bytes);
            rest = tail;
        }
        if !rest.is_empty() {
            self.buffer[..rest.len()].copy_from_slice(rest);
            self.buffered = rest.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (index, word) in w.iter_mut().take(16).enumerate() {
            let start = index * 4;
            *word = u32::from_be_bytes([
                block[start],
                block[start + 1],
                block[start + 2],
                block[start + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize_hex(mut self) -> String {
        let bits = self.total.wrapping_mul(8);
        let pad_len = if self.buffered < 56 {
            56 - self.buffered
        } else {
            120 - self.buffered
        };
        let mut padding = [0u8; 72];
        padding[0] = 0x80;
        self.update(&padding[..pad_len]);
        self.update(&bits.to_be_bytes());
        let mut bytes = [0u8; 32];
        for (index, word) in self.state.iter().enumerate() {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        hex(&bytes)
    }
}

// —— SHA-384 / SHA-512（FIPS 180-4）——

#[derive(Debug)]
struct Sha512 {
    state: [u64; 8],
    buffer: [u8; 128],
    buffered: usize,
    total: u128,
    /// 输出字节数：SHA-512 是 64，SHA-384 是 48。
    out_len: usize,
}

const SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

impl Sha512 {
    fn new_sha512() -> Self {
        Self {
            state: [
                0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
                0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
            ],
            buffer: [0; 128],
            buffered: 0,
            total: 0,
            out_len: 64,
        }
    }

    fn new_sha384() -> Self {
        Self {
            state: [
                0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
                0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
            ],
            buffer: [0; 128],
            buffered: 0,
            total: 0,
            out_len: 48,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u128);
        let mut rest = data;
        if self.buffered > 0 {
            let take = (128 - self.buffered).min(rest.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&rest[..take]);
            self.buffered += take;
            rest = &rest[take..];
            if self.buffered == 128 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while rest.len() >= 128 {
            let (block, tail) = rest.split_at(128);
            let mut bytes = [0u8; 128];
            bytes.copy_from_slice(block);
            self.compress(&bytes);
            rest = tail;
        }
        if !rest.is_empty() {
            self.buffer[..rest.len()].copy_from_slice(rest);
            self.buffered = rest.len();
        }
    }

    fn compress(&mut self, block: &[u8; 128]) {
        let mut w = [0u64; 80];
        for (index, word) in w.iter_mut().take(16).enumerate() {
            let start = index * 8;
            *word = u64::from_be_bytes([
                block[start],
                block[start + 1],
                block[start + 2],
                block[start + 3],
                block[start + 4],
                block[start + 5],
                block[start + 6],
                block[start + 7],
            ]);
        }
        for index in 16..80 {
            let s0 = w[index - 15].rotate_right(1)
                ^ w[index - 15].rotate_right(8)
                ^ (w[index - 15] >> 7);
            let s1 = w[index - 2].rotate_right(19)
                ^ w[index - 2].rotate_right(61)
                ^ (w[index - 2] >> 6);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for index in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA512_K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize_hex(mut self) -> String {
        let bits = self.total.wrapping_mul(8);
        let pad_len = if self.buffered < 112 {
            112 - self.buffered
        } else {
            240 - self.buffered
        };
        let mut padding = [0u8; 144];
        padding[0] = 0x80;
        self.update(&padding[..pad_len]);
        self.update(&bits.to_be_bytes());
        let mut bytes = [0u8; 64];
        for (index, word) in self.state.iter().enumerate() {
            bytes[index * 8..index * 8 + 8].copy_from_slice(&word.to_be_bytes());
        }
        hex(&bytes[..self.out_len])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(data: &[u8]) -> HashResults {
        let mut hasher = MultiHasher::new();
        hasher.update(data);
        hasher.finalize()
    }

    fn assert_all(data: &[u8], expected: [&str; 6]) {
        let results = digest(data);
        for (algorithm, value) in Algorithm::ALL.into_iter().zip(expected) {
            assert_eq!(results.get(algorithm), value, "{} 不匹配", algorithm.label());
            assert_eq!(value.len(), algorithm.hex_len(), "{} 长度不对", algorithm.label());
        }
    }

    #[test]
    fn empty_input_matches_published_vectors() {
        assert_all(
            b"",
            [
                "00000000",
                "d41d8cd98f00b204e9800998ecf8427e",
                "da39a3ee5e6b4b0d3255bfef95601890afd80709",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b",
                "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
            ],
        );
    }

    #[test]
    fn abc_matches_published_vectors() {
        assert_all(
            b"abc",
            [
                "352441c2",
                "900150983cd24fb0d6963f7d28e17f72",
                "a9993e364706816aba3e25717850c26c9cd0d89d",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
            ],
        );
    }

    #[test]
    fn two_block_message_matches_published_vectors() {
        // 56 字节：对 SHA-256 及以下的块长要跨块（补位后 2 块），对 SHA-512 仍在一块内。
        assert_all(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            [
                "171a3f5f",
                "8215ef0796a20bcaaae116d3876c664a",
                "84983e441c3bd26ebaae4aa1f95129e5e54670f1",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
                "3391fdddfc8dc7393707a65b1b4709397cf8b1d162af05abfe8f450de5f36bc6b0455a8520bc4e6f5fe95b1fe3c8452b",
                "204a8fc6dda82f0a0ced7beb8e08a41657c16ef468b228a8279be331a703c33596fd15c13b1b07f9aa1d3bea57789ca031ad85c7a71dd70354ec631238ca3445",
            ],
        );
    }

    #[test]
    fn byte_by_byte_updates_match_one_shot() {
        let data: Vec<u8> = (0..1000u32).map(|value| (value % 251) as u8).collect();
        let one_shot = digest(&data);
        let mut hasher = MultiHasher::new();
        for byte in &data {
            hasher.update(std::slice::from_ref(byte));
        }
        assert_eq!(hasher.finalize(), one_shot);
        // 跨 64 / 128 字节块边界的零散切分。
        let mut hasher = MultiHasher::new();
        for chunk in data.chunks(37) {
            hasher.update(chunk);
        }
        assert_eq!(hasher.finalize(), one_shot);
    }

    #[test]
    fn million_a_vectors() {
        // 常见回归向量：一百万个 'a'。
        let data = vec![b'a'; 1_000_000];
        let results = digest(&data);
        assert_eq!(results.get(Algorithm::Crc32), "dc25bfbc");
        assert_eq!(results.get(Algorithm::Md5), "7707d6ae4e027c70eea2a935c2296f21");
        assert_eq!(results.get(Algorithm::Sha1), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
        assert_eq!(
            results.get(Algorithm::Sha256),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn matching_ignores_case_quotes_and_whitespace() {
        let results = digest(b"abc");
        assert_eq!(
            matching_algorithms("  BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  ", &results),
            vec![Algorithm::Sha256]
        );
        assert_eq!(
            matching_algorithms("\"352441c2\"", &results),
            vec![Algorithm::Crc32]
        );
        assert!(matching_algorithms("", &results).is_empty());
        assert!(matching_algorithms("deadbeef", &results).is_empty());
    }

    #[test]
    fn cancelled_token_stops_hashing() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut reader: &[u8] = b"abc";
        assert!(matches!(
            hash_reader(&mut reader, &cancel),
            Err(HashError::Cancelled)
        ));
    }

    #[test]
    fn hash_file_with_progress_reports_growing_byte_counts() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("cabin-hash-progress-{}.bin", std::process::id()));
        // 160 KiB = 两个整块 + 半块：至少回调三次，且总字节与最终已读数一致。
        let data: Vec<u8> = (0..160 * 1024).map(|index| (index % 251) as u8).collect();
        std::fs::write(&path, &data).expect("写临时文件");
        let cancel = CancelToken::new();
        let mut seen: Vec<(u64, u64)> = Vec::new();
        let results = hash_file_with_progress(&path, &cancel, |read, total| seen.push((read, total)))
            .expect("哈希应成功");
        let _ = std::fs::remove_file(&path);

        assert!(seen.len() >= 3, "分块读取应当多次回报进度：{seen:?}");
        assert!(seen.windows(2).all(|pair| pair[0].0 < pair[1].0), "已读字节应单调增长");
        assert!(seen.iter().all(|(_, total)| *total == data.len() as u64));
        assert_eq!(seen.last().copied(), Some((data.len() as u64, data.len() as u64)));
        assert_eq!(results, digest(&data));
    }

    #[test]
    fn hash_reader_streams_and_reports_io_errors() {
        let cancel = CancelToken::new();
        let mut reader: &[u8] = b"abc";
        let results = hash_reader(&mut reader, &cancel).unwrap();
        assert_eq!(results, digest(b"abc"));
        assert!(hash_file(std::path::Path::new("__cabin_missing_file__"), &cancel).is_err());
    }
}
