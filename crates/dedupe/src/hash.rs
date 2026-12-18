//! 自实现的 aHash 风格哈希。
//!
//! 为什么不用 `ahash` / `xxhash-rust`：能用标准库解决的先不引依赖，
//! 而这个文件就是「把 8 字节字混进两个 64 位通道再雪崩」这么点事，自己写反而没有版本约束。
//!
//! 为什么是 128 位（两个 64 位通道）而不是 64 位：全文件哈希是判定重复的**最后一道**，
//! 128 位随机会让「两个不同文件被误判成重复」的概率低到可以忽略（生日界约 2^-64 量级），
//! 而多算一个通道的代价在 IO 面前可以忽略。头尾块那一层用同一个类型，不值得为它单独做 64 位版。
//!
//! 这不是密码学哈希：它的用途只是「内容指纹」，不接受恶意构造输入的对抗。

const PRIME_1: u64 = 0x9E37_79B9_7F4A_7C15;
const PRIME_2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const PRIME_3: u64 = 0x1656_67B1_9E37_79F9;

/// 128 位内容指纹。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest {
    pub lo: u64,
    pub hi: u64,
}

impl Digest {
    pub const ZERO: Self = Self { lo: 0, hi: 0 };
}

/// 流式哈希器。分块 `update` 与一次 `update` 整段的结果相同。
#[derive(Clone, Debug)]
pub struct Hasher {
    lo: u64,
    hi: u64,
    /// 已经喂进多少字节。长度参与收尾：空输入与全零输入不能撞在一起。
    len: u64,
    /// 上一次没凑满 8 字节的尾巴。不带着它，`update` 的分块边界就会改变结果。
    carry: [u8; 8],
    carry_len: usize,
}

impl Hasher {
    /// `seed` 用来把「同一段字节在不同用途下」的指纹分开（例如头块与尾块）。
    pub fn new(seed: u64) -> Self {
        Self {
            lo: seed ^ PRIME_1,
            hi: seed.wrapping_mul(PRIME_3) ^ PRIME_2,
            len: 0,
            carry: [0; 8],
            carry_len: 0,
        }
    }

    /// 喂一段字节。可以任意分块，结果与分块方式无关。
    pub fn update(&mut self, bytes: &[u8]) {
        self.len = self.len.wrapping_add(bytes.len() as u64);
        let mut rest = bytes;
        // 先把上一轮留下的尾巴补齐成一个整字。
        if self.carry_len > 0 {
            let needed = 8 - self.carry_len;
            let take = needed.min(rest.len());
            self.carry[self.carry_len..self.carry_len + take].copy_from_slice(&rest[..take]);
            self.carry_len += take;
            rest = &rest[take..];
            if self.carry_len == 8 {
                let word = u64::from_le_bytes(self.carry);
                self.absorb(word);
                self.carry_len = 0;
            }
        }
        let (chunks, remainder) = rest.as_chunks::<8>();
        for chunk in chunks {
            self.absorb(u64::from_le_bytes(*chunk));
        }
        if !remainder.is_empty() {
            self.carry[..remainder.len()].copy_from_slice(remainder);
            self.carry_len = remainder.len();
        }
    }

    pub fn finish(&self) -> Digest {
        let len = self.len;
        // 尾巴补零后按整字吸收：长度已经单独记进 `len`，补零不会把
        // "ab" 与 "ab\0" 认成同一个。
        let mut hasher = self.clone();
        if hasher.carry_len > 0 {
            let mut tail = [0u8; 8];
            tail[..hasher.carry_len].copy_from_slice(&hasher.carry[..hasher.carry_len]);
            hasher.absorb(u64::from_le_bytes(tail));
            hasher.carry_len = 0;
        }
        let lo = fmix(hasher.lo ^ len.wrapping_mul(PRIME_1));
        let hi = fmix(hasher.hi.rotate_left(31) ^ len.wrapping_mul(PRIME_2));
        Digest {
            lo: fmix(lo ^ hi.rotate_left(17)),
            hi: fmix(hi ^ lo.wrapping_add(PRIME_3)),
        }
    }

    fn absorb(&mut self, word: u64) {
        self.lo = (self.lo ^ word)
            .rotate_left(26)
            .wrapping_mul(PRIME_1);
        self.hi = self
            .hi
            .wrapping_add(word)
            .rotate_left(23)
            .wrapping_mul(PRIME_2);
    }
}

/// splitmix64 的收尾混合：让每一位都影响结果的所有位。
fn fmix(mut value: u64) -> u64 {
    value ^= value >> 33;
    value = value.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    value ^= value >> 33;
    value = value.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    value ^= value >> 33;
    value
}

/// 一次性算一段字节的指纹。
pub fn digest(bytes: &[u8]) -> Digest {
    let mut hasher = Hasher::new(0);
    hasher.update(bytes);
    hasher.finish()
}

/// 头尾块快速指纹。
///
/// 三个输入分开喂、各用不同 seed：文件大小、头块、尾块任意一个不同都会得到不同的指纹。
/// 不把三段拼成一段，是为了避免「头块尾部 + 尾块开头」拼接后与另一组文件撞成同样字节流。
pub fn quick_digest(len: u64, head: &[u8], tail: &[u8]) -> Digest {
    let mut hasher = Hasher::new(len ^ PRIME_3);
    let mut head_hasher = Hasher::new(0x51ED_2701 ^ len);
    head_hasher.update(head);
    let mut tail_hasher = Hasher::new(0xB4A5_3E2D ^ len);
    tail_hasher.update(tail);
    let head = head_hasher.finish();
    let tail = tail_hasher.finish();
    hasher.update(&head.lo.to_le_bytes());
    hasher.update(&head.hi.to_le_bytes());
    hasher.update(&tail.lo.to_le_bytes());
    hasher.update(&tail.hi.to_le_bytes());
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_bytes_hash_equal() {
        assert_eq!(digest(b"hello cabin"), digest(b"hello cabin"));
        assert_eq!(digest(b""), digest(b""));
    }

    #[test]
    fn different_bytes_do_not_collide_on_short_inputs() {
        // 只差一个字节、只差大小写、只在尾部多一个字节，都必须分开。
        assert_ne!(digest(b"a"), digest(b"b"));
        assert_ne!(digest(b"A"), digest(b"a"));
        assert_ne!(digest(b"ab"), digest(b"ab\0"));
        assert_ne!(digest(b""), digest(b"\0"));
        assert_ne!(digest(&[0u8; 32]), digest(&[0u8; 33]));
    }

    /// 分块读是真实路径（64 KiB 缓冲），必须与一次性算的结果一致。
    #[test]
    fn streaming_matches_one_shot_regardless_of_chunking() {
        let data: Vec<u8> = (0..10_003u32).map(|index| (index % 251) as u8).collect();
        let expected = digest(&data);
        for chunk in [1usize, 7, 8, 64, 4096, 10_003] {
            let mut hasher = Hasher::new(0);
            for part in data.chunks(chunk) {
                hasher.update(part);
            }
            assert_eq!(hasher.finish(), expected, "按 {chunk} 字节分块");
        }
    }

    #[test]
    fn seeds_separate_the_same_bytes() {
        assert_ne!(Hasher::new(0).finish(), Hasher::new(1).finish());
    }

    #[test]
    fn quick_digest_separates_every_stage() {
        let base = quick_digest(10, b"head", b"tail");
        assert_eq!(base, quick_digest(10, b"head", b"tail"));
        // 同大小、头块不同。
        assert_ne!(base, quick_digest(10, b"head!", b"tail"));
        // 同大小、尾块不同。
        assert_ne!(base, quick_digest(10, b"head", b"tail!"));
        // 头尾相同但大小不同。
        assert_ne!(base, quick_digest(11, b"head", b"tail"));
        // 拼接歧义：("ab" + "c") 与 ("a" + "bc") 不能撞。
        assert_ne!(quick_digest(3, b"ab", b"c"), quick_digest(3, b"a", b"bc"));
    }
}
