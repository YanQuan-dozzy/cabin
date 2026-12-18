//! 「解压到新文件夹」：把归档文件夹的顶层内容复制到本次新建的空目录。
//!
//! 为什么不用系统向导：`show_archive_extract_dialog` 一次只处理一个归档，而且要求系统
//! 只有唯一一条启用的提取命令（批次 G 决策卡 §2.1）。多选时没有可用的系统入口，
//! 只能把包内顶层项交给 `IFileOperation` 复制出来——这也让进度与取消复用既有的
//! 自绘文件操作队列，而不是另造一套对话框。
//!
//! 多选由 [`extract_archives_to_new_folders`] 收成一条队列 work：一次只跑一个
//! `IFileOperation`，共用一张进度卡与一个取消入口；包与包之间的取消边界和失败隔离
//! 在 `cabin_core::extract_batch`（纯逻辑，可单测），这里只管"解一个包"。
//!
//! 目标目录由这里创建且名字唯一：调用方给主干名，`naming::unique_new_name` 在父目录里
//! 挑一个空位，`create_dir` 撞名就重算。提取被取消时删掉本次新建的目录，失败时只在
//! 它仍然为空时删——不覆盖同名已有目录，也不把用户原来的内容卷进来。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use cabin_core::extract_batch::{ExtractBatchOutcome, ExtractTarget};
use cabin_core::id::EntryId;
use cabin_core::naming;
use cabin_core::ports::{
    AbortHandle, FileOp, PortError, PortResult, ProgressSink, ShellPort,
};

use crate::ShellHost;

/// 多选解压：一条队列 work 里依次解多个归档，共用一张进度卡与一个取消入口。
///
/// 每个包仍走 [`extract_archive_to_new_folder`]——目录新建、撞名编号、取消 / 失败时
/// 的清理全是同一条通路，单包语义不变。包与包之间的取消边界（取消后不再开始新包）
/// 与失败隔离在 `cabin_core::extract_batch` 里，那条是纯逻辑，能在非 Windows 上单测。
pub fn extract_archives_to_new_folders(
    host: &ShellHost,
    owner: isize,
    parent: &Path,
    targets: &[ExtractTarget],
    sink: Box<dyn ProgressSink>,
    abort: AbortHandle,
) -> ExtractBatchOutcome {
    cabin_core::extract_batch::extract_batch(targets, sink, &abort, |target, sink, abort| {
        extract_archive_to_new_folder(host, owner, &target.id, parent, &target.stem, sink, abort)
    })
}

/// 把 `item`（归档文件）的顶层内容解压到 `parent` 下新建的目录里，返回该目录。
///
/// `sink` / `abort` 与普通文件操作共用：进度卡片显示的是 Shell 上报的项数，
/// 取消由 Shell 在下一个回调里中止整批复制。
pub fn extract_archive_to_new_folder(
    host: &ShellHost,
    owner: isize,
    item: &EntryId,
    parent: &Path,
    stem: &str,
    sink: Box<dyn ProgressSink>,
    abort: AbortHandle,
) -> PortResult<PathBuf> {
    let destination = create_unique_folder(parent, stem)?;
    let result = copy_top_level(host, owner, item, &destination, sink, abort.clone());
    settle_extract(&destination, result, &abort).map(|()| destination)
}

/// 按复制结果清理本次新建的目标目录。**结果优先，取消标志只作旁证。**
///
/// 为什么不再看 `abort`：`IFileOperation` 可能已经完整复制成功
/// （`GetAnyOperationsAborted` 为假），用户在这之后才按下 Esc。旧写法一看到
/// `abort.is_cancelled()` 就把整份成果删掉，却仍返回 `Ok`——UI 报"解压成功"并选中
/// 一个已经不存在的目录。取消的判定权归结果本身：只有 `Err(Cancelled)` 才收掉
/// 整个目录。
fn settle_extract(destination: &Path, result: PortResult<()>, abort: &AbortHandle) -> PortResult<()> {
    match result {
        Ok(()) => {
            if abort.is_cancelled() {
                tracing::debug!(?destination, "解压已成功，忽略随后到达的取消标志");
            }
            Ok(())
        }
        Err(error) if error.is_cancelled() => {
            // 取消时 Shell 可能已经写出部分文件；整个目录都是本次新建的，直接收掉。
            let _ = fs::remove_dir_all(destination);
            Err(error)
        }
        Err(error) => {
            // 其他失败保留已经落盘的部分（用户还能看到解出来的一半）。
            // `remove_dir` 只在目录为空时成功：先 `read_dir` 判断反而会在读失败时
            // 把空目录留在原地，而「非空 / 被占用」本来就该保留。
            if let Err(failure) = fs::remove_dir(destination) {
                tracing::debug!(?destination, %failure, "解压失败，保留已落盘的部分");
            }
            Err(error)
        }
    }
}

fn copy_top_level(
    host: &ShellHost,
    owner: isize,
    item: &EntryId,
    destination: &Path,
    sink: Box<dyn ProgressSink>,
    abort: AbortHandle,
) -> PortResult<()> {
    let folder = host
        .resolve_archive_folder(item)?
        .ok_or(PortError::Unsupported("该归档的系统文件夹关联"))?;
    if abort.is_cancelled() {
        return Err(PortError::Cancelled);
    }
    // 枚举包内顶层项也要能取消：用同一个取消位，而不是每次新建一个 token。
    let entries = host.enum_folder(&folder, &abort.token())?;
    if entries.is_empty() {
        return Err(PortError::Io("归档中没有可提取的内容".into()));
    }
    let items: Vec<EntryId> = entries.into_iter().map(|entry| entry.id).collect();
    host.operate_with_progress_trusting_new_destination(
        owner,
        FileOp::Copy {
            items,
            dest: EntryId::from(destination),
            // 目标刚建出来且为空，`trust_new_empty_dest` 已声明这一点，不需要系统冲突框。
            // 去掉 `rename_on_collision`：真有同名项（外部程序在这几毫秒里写进去）就按覆盖，
            // 而不是悄悄生成「名字 (2)」，否则用户会在新目录里看到两个同源文件。
            rename_on_collision: false,
        },
        sink,
        abort,
    )
}

/// 在 `parent` 下建一个不与现有项重名的目录。撞名（并发创建）时重新挑名字。
fn create_unique_folder(parent: &Path, stem: &str) -> PortResult<PathBuf> {
    for _ in 0..128 {
        let name = naming::unique_new_name(stem, "", |candidate| parent.join(candidate).exists());
        let path = parent.join(&name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(PortError::Io(format!("无法新建解压目标文件夹：{error}"))),
        }
    }
    Err(PortError::Io("无法为解压分配不重名的目标文件夹".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    /// 每个用例一个独立目录：`cargo test` 默认并发跑，共用一个目录会互相删文件。
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-extract-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        fs::create_dir_all(&dir).expect("临时目录应能创建");
        dir
    }

    struct NullSink;

    impl ProgressSink for NullSink {
        fn on_progress(&mut self, _done: u64, _total: u64) {}
        fn on_item_done(&mut self, _item: &EntryId) {}
    }

    fn folder_names(parent: &Path) -> Vec<String> {
        fs::read_dir(parent)
            .expect("读取目录")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    }

    /// 解压用例的前置条件：本机注册了 ZIP 文件夹关联。
    ///
    /// 没有关联时 `resolve_archive_folder` 返回 `Unsupported`，用例根本走不到复制路径。
    /// 以前这里打印 SKIP 后提前 return，`cargo test` 仍报 `ok`——日志里像通过、实际没验证。
    /// 现在**直接断言失败**：这条用例只有在真正跑过复制路径后才算数；环境缺关联时红着的
    /// 用例本身就说明了「未验证」，要在装了「压缩文件夹」的 Windows 上重跑。
    fn require_archive_folder(host: &ShellHost, archive: &Path) {
        assert!(
            archive_browsable(host, archive),
            "SKIP（未验证）：本机没有 ZIP 文件夹关联，{} 的解压用例未执行；请在装了「压缩文件夹」的 Windows 上重跑",
            archive.display()
        );
    }

    /// 失败路径只收掉空目录：已经落盘的部分要留给用户。
    #[test]
    fn a_failed_extract_clears_only_an_empty_destination() {
        let dir = scratch("settle");
        let abort = AbortHandle::default();

        let empty = dir.join("empty");
        fs::create_dir(&empty).expect("建空目录");
        let outcome = settle_extract(&empty, Err(PortError::Io("失败".into())), &abort);
        assert!(outcome.is_err());
        assert!(!empty.exists(), "空目录应当被收掉");

        let partial = dir.join("partial");
        fs::create_dir(&partial).expect("建部分解压目录");
        fs::write(partial.join("half.txt"), b"x").expect("写入半个结果");
        let _ = settle_extract(&partial, Err(PortError::Io("失败".into())), &abort);
        assert!(
            partial.join("half.txt").exists(),
            "已经落盘的部分不能被删掉"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// 系统没有把 ZIP 登记成可浏览的文件夹（第三方程序接管或没有关联）时，
    /// 本机没有可测通路——与 `archive_folder` 的既有探测用例同一门控。
    fn archive_browsable(host: &ShellHost, archive: &Path) -> bool {
        host.resolve_archive_folder(&EntryId::from(archive))
            .expect("查询归档关联")
            .is_some()
    }

    #[test]
    fn extracts_top_level_items_into_a_new_folder() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let dir = scratch("plain");
        fs::create_dir_all(dir.join("子目录")).expect("创建子目录");
        fs::write(dir.join("子目录").join("inside.txt"), b"inside").expect("写入子目录文件");
        fs::write(dir.join("顶层.txt"), b"top").expect("写入顶层文件");
        let archive = dir.join("档案.zip");
        crate::compress_zip(
            &archive,
            &dir,
            &[OsString::from("顶层.txt"), OsString::from("子目录")],
        )
        .expect("创建 ZIP");
        let host = ShellHost::spawn().expect("Shell STA");
        require_archive_folder(&host, &archive);

        let destination = extract_archive_to_new_folder(
            &host,
            0,
            &EntryId::from(archive.as_path()),
            &dir,
            "档案",
            Box::new(NullSink),
            AbortHandle::default(),
        )
        .expect("解压应成功");

        assert_eq!(destination, dir.join("档案"));
        assert_eq!(fs::read(destination.join("顶层.txt")).unwrap(), b"top");
        assert_eq!(fs::read(destination.join("子目录").join("inside.txt")).unwrap(), b"inside");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_existing_folder_with_the_same_name_is_never_reused() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let dir = scratch("collision");
        fs::write(dir.join("内容.txt"), b"payload").expect("写入测试文件");
        let archive = dir.join("档案.zip");
        crate::compress_zip(&archive, &dir, &[OsString::from("内容.txt")]).expect("创建 ZIP");
        let existing = dir.join("档案");
        fs::create_dir(&existing).expect("创建同名旧目录");
        fs::write(existing.join("旧文件.txt"), b"keep").expect("写入旧内容");
        let host = ShellHost::spawn().expect("Shell STA");
        require_archive_folder(&host, &archive);

        let destination = extract_archive_to_new_folder(
            &host,
            0,
            &EntryId::from(archive.as_path()),
            &dir,
            "档案",
            Box::new(NullSink),
            AbortHandle::default(),
        )
        .expect("同名时应改用编号目录");
        assert_eq!(destination, dir.join("档案 (2)"));
        assert_eq!(fs::read(destination.join("内容.txt")).unwrap(), b"payload");
        assert_eq!(fs::read(existing.join("旧文件.txt")).unwrap(), b"keep");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_late_cancel_does_not_delete_a_successful_extract() {
        let dir = scratch("late-cancel");
        let destination = dir.join("档案");
        fs::create_dir(&destination).expect("建目标目录");
        fs::write(destination.join("内容.txt"), b"payload").expect("写入已复制的内容");
        // 复制成功后用户才按 Esc：标志已置位，但结果仍是 Ok。
        let abort = AbortHandle::default();
        abort.cancel();
        assert!(abort.is_cancelled());

        settle_extract(&destination, Ok(()), &abort).expect("成功就是成功");
        assert_eq!(
            fs::read(destination.join("内容.txt")).unwrap(),
            b"payload",
            "已完成的解压不能被随后到达的取消标志删掉"
        );

        // 对照：真正的取消仍然收掉整个目录。
        let error = settle_extract(&destination, Err(PortError::Cancelled), &abort)
            .expect_err("取消应报错");
        assert!(error.is_cancelled(), "应报取消，实际 {error}");
        assert!(!destination.exists(), "取消后本次新建的目录必须删掉");

        // 其他失败只在目录仍为空时删：有内容就留给用户。
        let partial = dir.join("部分");
        fs::create_dir(&partial).expect("建目录");
        fs::write(partial.join("一半.txt"), b"half").expect("写入部分内容");
        settle_extract(&partial, Err(PortError::Io("磁盘已满".into())), &abort)
            .expect_err("失败应报错");
        assert!(partial.join("一半.txt").exists(), "失败时已落盘的内容要留下");

        let empty = dir.join("空");
        fs::create_dir(&empty).expect("建目录");
        settle_extract(&empty, Err(PortError::Io("磁盘已满".into())), &abort)
            .expect_err("失败应报错");
        assert!(!empty.exists(), "失败且目录仍为空时要删掉");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_extract_leaves_no_new_folder_behind() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let dir = scratch("cancel");
        fs::write(dir.join("内容.txt"), b"payload").expect("写入测试文件");
        let archive = dir.join("档案.zip");
        crate::compress_zip(&archive, &dir, &[OsString::from("内容.txt")]).expect("创建 ZIP");
        let host = ShellHost::spawn().expect("Shell STA");
        require_archive_folder(&host, &archive);

        let abort = AbortHandle::default();
        abort.cancel();
        let error = extract_archive_to_new_folder(
            &host,
            0,
            &EntryId::from(archive.as_path()),
            &dir,
            "档案",
            Box::new(NullSink),
            abort,
        )
        .expect_err("取消应报错");
        assert!(error.is_cancelled(), "应报取消，实际 {error}");
        assert!(
            !dir.join("档案").exists(),
            "取消后本次新建的目录必须删掉，实际留下 {:?}",
            folder_names(&dir)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
