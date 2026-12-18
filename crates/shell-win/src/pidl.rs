//! PIDL 字节级工具。
//!
//! 只在 Shell 线程内部使用：`windows` 的 `ITEMIDLIST` 是变长结构，而 `cabin-core` 只认识
//! 不透明字节（`Pidl`）。这里负责两者互转。
//!
//! 拼接**不调用** `ILCombine`（windows crate 未投影该函数），直接按字节拼：
//! 绝对 PIDL = 父 PIDL 的所有 item + 子 item + 终止符。这是 PIDL 的定义，不是取巧。

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::System::Com::{CoTaskMemAlloc, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;

/// 一条 PIDL 的长度上限。
///
/// 合法 PIDL 远小于这个数（长路径 32 767 个字符、每层几十字节，也就几 KB），设上限是因为
/// [`size`] 按 `cb` 链一路往下走：一旦拿到损坏的数据，`cb` 可以是任意 `u16`，循环会读到
/// 缓冲区外。来源确实是 Shell，但"外部给的数据"没有理由不做边界。
pub(crate) const MAX_PIDL_BYTES: usize = 64 * 1024;

/// 单个 `SHITEMID` 的长度上限，比总长更早生效。
///
/// 这一条才是真正挡住越界的那道闸：总长度检查发生在 `total += cb` 之后，而一个 `cb` 就有
/// 65 535 的上限——只靠总长判断的话，第一次 `cursor.add(cb)` 就已经跑出缓冲区了。
///
/// 8 KB 的依据：PIDL 里最大的一项就是文件名（`MAX_PATH` 系 255 个 UTF-16 单元 = 510 字节），
/// 加上 `ITEMID` 头部与扩展数据，真实项都在几十到几百字节之间。
const MAX_ITEM_BYTES: usize = 8 * 1024;

/// 在已知长度的外部数据块内验证 PIDL，返回含终止项的长度。
pub(crate) fn bounded_len(bytes: &[u8]) -> Option<usize> {
    let mut offset = 0;
    loop {
        let size = usize::from(u16::from_le_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?));
        match size {
            0 => return Some(offset + 2),
            2..=MAX_ITEM_BYTES if offset + size + 2 <= MAX_PIDL_BYTES => offset += size,
            _ => return None,
        }
    }
}

/// 遍历 `cb` 链求总长度（**含**结尾那个 2 字节的终止项）。
///
/// 终止项本身是一个 `cb == 0` 的 `SHITEMID`，它仍占 2 字节（`cb` 字段本身）。少算这 2 字节
/// 会让复制出来的 PIDL 没有结尾的 `00 00`，Shell 读到缓冲区外的堆内容——表现为**随机**的
/// `E_INVALIDARG` / `E_FAIL`（同一个调用有时成功有时失败，因为堆上恰好有零）。M0 就是这么
/// 错的，M1 接图标与文件操作时才集中爆发。
///
/// 超过 [`MAX_PIDL_BYTES`] 或指针为空时返回 `0`：调用方一律按"没有 PIDL"处理
/// （`to_bytes` 给出空 `Vec`，上层转成 `PortError::NotFound`）。
///
/// # Safety
/// `pidl` 必须是有效的 `ITEMIDLIST` 链（Shell 返回的都是）。
pub(crate) unsafe fn size(pidl: *const ITEMIDLIST) -> usize {
    if pidl.is_null() {
        return 0;
    }
    let mut total = 0usize;
    let mut cursor = pidl as *const u8;
    loop {
        // SAFETY: 由调用方保证整条链可读；每个 item 的前 2 字节是 cb。
        let cb = unsafe { std::ptr::read_unaligned(cursor as *const u16) } as usize;
        if cb == 0 {
            // 终止项：只有 cb 字段的 2 个字节，不要把它算成 0 长度。
            total += 2;
            break;
        }
        // 先校验再跳：`cb` 若是垃圾值，`cursor.add(cb)` 就已经跑出缓冲区了。
        if cb > MAX_ITEM_BYTES {
            return 0;
        }
        total += cb;
        // 留 2 字节给下一项的 `cb`，否则最后一次 `add` 之后连长度都读不到。
        if total + 2 > MAX_PIDL_BYTES {
            return 0;
        }
        // SAFETY: cb 是这一项的完整长度，跳过去仍落在同一条链内。
        cursor = unsafe { cursor.add(cb) };
    }
    total
}

/// 把 PIDL 复制成字节。
///
/// 链被判为无效（空指针 / 超过 [`MAX_PIDL_BYTES`]）时返回空 `Vec`，由调用方转成
/// `PortError::NotFound`——比在这里 panic 或读越界都更接近"这个位置打不开"。
///
/// # Safety
/// 同 [`size`]。
pub(crate) unsafe fn to_bytes(pidl: *const ITEMIDLIST) -> Vec<u8> {
    // SAFETY: 调用方保证整条链可读，`size` 只按 cb 链读。
    let len = unsafe { size(pidl) };
    if len == 0 {
        return Vec::new();
    }
    let mut bytes = vec![0u8; len];
    // SAFETY: len 已按 cb 链算出，源区间同长度可读；目标是我们刚分配的同长度 Vec。
    unsafe {
        std::ptr::copy_nonoverlapping(pidl as *const u8, bytes.as_mut_ptr(), len);
    }
    bytes
}

/// 一段用 **Shell 分配器**（`CoTaskMemAlloc`）持有的 PIDL 副本，可直接当 `*const ITEMIDLIST` 用。
///
/// 为什么不用 `Vec<u8>`/`Arc<[u8]>` 的指针：它们的声明对齐只有 1，而 `ITEMIDLIST` 至少要
/// 2 字节对齐；Windows 堆实际给 8 字节，但那是实现细节不是语言保证。更麻烦的是 shell32
/// 内部有按 4/8 字节对齐读取 item id 的代码——2 字节对齐的缓冲区会**偶发**返回
/// `E_INVALIDARG`/`E_FAIL`（实测：同一段代码单跑必过、连跑随机失败）。
///
/// 用 `CoTaskMemAlloc` 一步解决两件事：任务分配器保证 8 字节以上的对齐；万一某个 Shell
/// API 按"它自己分配的东西"去释放，也仍然合法。
pub(crate) struct OwnedPidl {
    pointer: *mut u8,
    len: usize,
}

impl OwnedPidl {
    /// 复制一段 PIDL 字节到 Shell 分配器持有的内存。
    ///
    /// 分配失败（进程内存耗尽）按可预期失败返回：这不是编程错误，不该 `panic`。
    pub(crate) fn new(bytes: &[u8]) -> PortResult<Self> {
        // 空 PIDL 会给一个 0 长度分配；统一按 2 字节兜底，避免调用方拿到空指针。
        let len = bytes.len().max(2);
        // SAFETY: CoTaskMemAlloc 返回一块未初始化内存，或 null（由下面的判空处理）。
        let pointer = unsafe { CoTaskMemAlloc(len) } as *mut u8;
        if pointer.is_null() {
            return Err(PortError::Io("分配 PIDL 缓冲区失败".to_string()));
        }
        // SAFETY: pointer 至少有 len 字节；源区间同长度。
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
            if bytes.len() < len {
                std::ptr::write_bytes(pointer.add(bytes.len()), 0, len - bytes.len());
            }
        }
        Ok(Self { pointer, len })
    }

    pub(crate) fn as_ptr(&self) -> *const ITEMIDLIST {
        self.pointer as *const ITEMIDLIST
    }

    /// 只给测试用：验证空输入也会补到 2 字节。
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len
    }
}

impl Drop for OwnedPidl {
    fn drop(&mut self) {
        // SAFETY: pointer 来自 CoTaskMemAlloc，只在这里释放一次。
        unsafe { CoTaskMemFree(Some(self.pointer as *const core::ffi::c_void)) };
    }
}

impl std::fmt::Debug for OwnedPidl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OwnedPidl({}B)", self.len)
    }
}

/// 取 `child`（绝对 PIDL）里相对 `parent`（绝对 PIDL）的那一段，含结尾 2 字节终止项。
///
/// 这是 `SHBindToParent` 的纯字节替代，专门给拖放用：发起拖放时要为每个选中项准备一条相对
/// PIDL，走 Shell 绑定会把整条路径从桌面逐层 `BindToObject`（网络位置 / 云盘目录上单次就能到
/// 几百毫秒，几十个选中项直接把 UI 线程卡住）。PIDL 就是 `cb` 链，前缀相同即同一父目录，
/// 这里只做一次切片。
///
/// `child` 不在 `parent` 之下（搜索结果里跨目录选中、跨卷）时返回 `None`，调用方退回 Shell。
pub(crate) fn relative_to(parent: &[u8], child: &[u8]) -> Option<Vec<u8>> {
    // 两条 PIDL 都以 2 字节终止项结尾；前缀比较要先把父的终止项去掉。
    if parent.len() < 2 || child.len() <= parent.len() {
        return None;
    }
    let prefix = &parent[..parent.len() - 2];
    if !child.starts_with(prefix) {
        return None;
    }
    let relative = &child[prefix.len()..];
    // 至少要留下"一段 item + 终止项"；只剩终止项说明 child 与 parent 是同一个位置。
    (relative.len() > 2).then(|| relative.to_vec())
}

/// 把父 PIDL 与子 PIDL 拼成绝对 PIDL。
///
/// `child` 是 `IEnumIDList` 返回的单层 item（自带终止符）；`parent` 是绝对 PIDL（也自带终止符）。
/// 拼接点是**父的终止符**（末尾 2 字节），要把它去掉。
pub(crate) fn combine(parent: &[u8], child: &[u8]) -> Vec<u8> {
    // 只有终止符的 PIDL 表示"桌面"：父为空时子本身就是绝对的。
    if parent.len() <= 2 {
        return child.to_vec();
    }
    let mut out = Vec::with_capacity(parent.len() + child.len());
    out.extend_from_slice(&parent[..parent.len() - 2]);
    out.extend_from_slice(child);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_counts_the_two_byte_terminator() {
        // 两个 item（含各自 2 字节 cb）+ 终止项（cb=0，占 2 字节）
        let pidl = [4u8, 0, 0xAA, 0xBB, 4, 0, 0xCC, 0xDD, 0, 0];
        // SAFETY: 上面的字节就是一条合法的 PIDL 链。
        assert_eq!(unsafe { size(pidl.as_ptr() as *const ITEMIDLIST) }, 10);

        // SAFETY: 同上；`to_bytes` 必须把结尾的双 0 一起复制出来。
        let bytes = unsafe { to_bytes(pidl.as_ptr() as *const ITEMIDLIST) };
        assert_eq!(bytes, pidl.to_vec());
        assert_eq!(&bytes[bytes.len() - 2..], &[0, 0]);
    }

    #[test]
    fn combining_drops_parent_terminator() {
        // 父：一个 item(cb=4) + 终止符(2B)
        let parent = [4u8, 0, 0xAA, 0xBB, 0, 0];
        // 子：一个 item(cb=4) + 终止符(2B)
        let child = [4u8, 0, 0xCC, 0xDD, 0, 0];
        let combined = combine(&parent, &child);
        assert_eq!(combined, vec![4, 0, 0xAA, 0xBB, 4, 0, 0xCC, 0xDD, 0, 0]);
    }

    #[test]
    fn empty_parent_returns_child() {
        let child = [4u8, 0, 1, 2, 0, 0];
        assert_eq!(combine(&[0, 0], &child), child.to_vec());
    }

    #[test]
    fn relative_to_strips_the_parent_prefix() {
        let parent = [4u8, 0, 0xAA, 0xBB, 0, 0];
        // 父的两段 + 子的一段，共三个 item。
        let child = [4u8, 0, 0xAA, 0xBB, 4, 0, 0xCC, 0xDD, 4, 0, 0xEE, 0xFF, 0, 0];
        // 相对 PIDL 必须仍带自己的终止项（Shell 拿它当 `ITEMIDLIST` 读）。
        assert_eq!(
            relative_to(&parent, &child),
            Some(vec![4, 0, 0xCC, 0xDD, 4, 0, 0xEE, 0xFF, 0, 0])
        );
    }

    #[test]
    fn relative_to_rejects_child_outside_parent_or_itself() {
        let parent = [4u8, 0, 0xAA, 0xBB, 0, 0];
        // 另一个父目录下的项。
        let foreign = [4u8, 0, 0x11, 0x22, 4, 0, 0xCC, 0xDD, 0, 0];
        assert_eq!(relative_to(&parent, &foreign), None);
        // 同一个位置没有"相对"可言。
        assert_eq!(relative_to(&parent, &parent), None);
        // 父是桌面（只有终止项）时，子项本身就是相对 PIDL。
        assert_eq!(relative_to(&[0, 0], &parent), Some(parent.to_vec()));
    }

    #[test]
    fn owned_pidl_preserves_bytes() {
        let bytes = [4u8, 0, 0xAA, 0xBB, 0, 0];
        let owned = OwnedPidl::new(&bytes).expect("应能分配 PIDL 缓冲区");
        assert_eq!(owned.len(), bytes.len());
        // 指针至少 2 字节对齐（任务分配器实际给 8/16），这是 ITEMIDLIST 的硬要求。
        assert_eq!(owned.as_ptr() as usize % 8, 0, "必须 8 字节对齐");

        // SAFETY: owned 缓冲区至少有 len 字节。
        let view = unsafe { std::slice::from_raw_parts(owned.as_ptr() as *const u8, bytes.len()) };
        assert_eq!(view, &bytes);
    }

    #[test]
    fn owned_pidl_pads_empty_input() {
        let owned = OwnedPidl::new(&[]).expect("应能分配 PIDL 缓冲区");
        assert_eq!(owned.len(), 2, "空 PIDL 也要给一块可读的 2 字节");
    }

    #[test]
    fn corrupt_chain_is_rejected_before_walking_off_the_buffer() {
        // cb = 0xFFFF 是坏数据：按这个长度 `cursor.add()` 会直接跑出这块 4 字节的内存。
        // 单项上限必须在这之前把它拦下来，宁可当作"没有 PIDL"。
        let corrupt = [0xFFu8, 0xFF, 0, 0];
        // SAFETY: 上面这 4 个字节可读；`size` 只在前 2 字节超限时就返回，不会再往后走。
        let len = unsafe { size(corrupt.as_ptr() as *const ITEMIDLIST) };
        assert_eq!(len, 0, "垃圾长度链应当按 0 处理");

        // 同一条链走 `to_bytes` 也必须是空 Vec，而不是读越界。
        // SAFETY: 同 `size`——`to_bytes` 先调 `size`，拿到 0 就直接返回。
        let bytes = unsafe { to_bytes(corrupt.as_ptr() as *const ITEMIDLIST) };
        assert!(bytes.is_empty());
    }
}
