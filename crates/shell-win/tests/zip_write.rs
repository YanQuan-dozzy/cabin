//! 压缩包内条目的写操作探针：Windows 的 `CompressedFolder` 命名空间接受哪些
//! `IFileOperation` 操作。
//!
//! 结论决定 UI 在压缩包内放行哪些命令：
//! - **删除**可用（`DeleteItem`），所以压缩包里的「删除」走永久删除确认；
//! - **移出 / 复制出**可用（`MoveItem` / `CopyItem` 到本地目录）；
//! - **新建文件夹**与**改名**不可用：`NewItem` 与 `RenameItem` 都以 `Cancelled` 结束，
//!   所属文件夹也不实现 `IShellFolder::SetNameOf`（`E_NOTIMPL`），同目录 `MoveItem`
//!   同样被中止。这三个入口在压缩包里保持禁用。
//!
//! 这些行为被钉成集成测试：命令状态一旦放行、平台层却返回 `Unsupported`，用户看到的
//! 就是"按钮能点但什么也不发生"。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use cabin_core::id::EntryId;
use cabin_core::ports::{CancelToken, FileOp, ProgressSink, ShellPort};
use cabin_shell_win::ShellHost;

struct SilentSink;

impl ProgressSink for SilentSink {
    fn on_progress(&mut self, _done: u64, _total: u64) {}
    fn on_item_done(&mut self, _item: &EntryId) {}
}

fn temp_root(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "cabin-zipwrite-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ))
}

fn prepare_zip(root: &Path) -> (PathBuf, EntryId) {
    std::fs::create_dir_all(root).expect("应能建临时目录");
    std::fs::write(root.join("one.txt"), b"one").unwrap();
    std::fs::write(root.join("two.txt"), b"two").unwrap();
    let zip = root.join("sample.zip");
    cabin_shell_win::compress_zip(
        &zip,
        root,
        &[OsString::from("one.txt"), OsString::from("two.txt")],
    )
    .expect("应能用系统 tar 建 zip");
    let host = ShellHost::spawn().expect("Shell 线程应能启动");
    // 不能直接 `resolve(路径)`：较新的 Windows（Win11 / Server 2025）把 `.zip` 解析成普通
    // 文件系统项，枚举不到包内条目；产品打开压缩包走 `resolve_archive_folder`，测试同路。
    let zip_id = host
        .resolve_archive_folder(&EntryId::from(zip.as_path()))
        .expect("zip 路径应能解析")
        .expect("系统应能把 ZIP 当作压缩文件夹打开");
    (zip, zip_id)
}

fn child_id(host: &ShellHost, zip_id: &EntryId, name: &str) -> EntryId {
    host.enum_folder(zip_id, &CancelToken::new())
        .expect("压缩包内应能枚举")
        .into_iter()
        .find(|entry| entry.name() == name)
        .unwrap_or_else(|| panic!("压缩包里应有 {name}"))
        .id
        .clone()
}

/// 本地目标目录要用路径身份：`ShellHost::resolve` 给的是 PIDL，会被当成虚拟目标拒绝。
fn local_dir_id(dest: &Path) -> EntryId {
    EntryId::from_path(dest)
}

#[test]
fn zip_child_can_be_deleted_through_file_operation() {
    let root = temp_root("delete");
    let (zip, zip_id) = prepare_zip(&root);
    let host = ShellHost::spawn().expect("Shell 线程应能启动");

    let one = child_id(&host, &zip_id, "one.txt");
    host.operate(
        FileOp::Delete {
            items: vec![one],
            permanent: true,
        },
        Box::new(SilentSink),
    )
    .expect("压缩包内删除应能通过 IFileOperation 完成");

    let after = host
        .enum_folder(&zip_id, &CancelToken::new())
        .expect("删除后仍应能枚举");
    assert!(
        after.iter().all(|entry| entry.name() != "one.txt"),
        "one.txt 应已从压缩包移除"
    );
    assert!(
        after.iter().any(|entry| entry.name() == "two.txt"),
        "其它条目不应受影响"
    );

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(zip);
}

#[test]
fn zip_child_can_be_copied_out() {
    let root = temp_root("copyout");
    let (_zip, zip_id) = prepare_zip(&root);
    let host = ShellHost::spawn().expect("Shell 线程应能启动");
    let dest = root.join("out");
    std::fs::create_dir_all(&dest).unwrap();
    let dest_id = local_dir_id(&dest);

    let one = child_id(&host, &zip_id, "one.txt");
    host.operate(
        FileOp::Copy {
            items: vec![one],
            dest: dest_id,
            rename_on_collision: false,
        },
        Box::new(SilentSink),
    )
    .expect("压缩包内条目应能复制到本地目录");
    assert!(dest.join("one.txt").is_file());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn zip_child_can_be_moved_out() {
    let root = temp_root("moveout");
    let (_zip, zip_id) = prepare_zip(&root);
    let host = ShellHost::spawn().expect("Shell 线程应能启动");
    let dest = root.join("out");
    std::fs::create_dir_all(&dest).unwrap();
    let dest_id = local_dir_id(&dest);

    let one = child_id(&host, &zip_id, "one.txt");
    host.operate(
        FileOp::Move {
            items: vec![one],
            dest: dest_id,
            rename_on_collision: false,
        },
        Box::new(SilentSink),
    )
    .expect("压缩包内条目应能移动到本地目录");
    assert!(dest.join("one.txt").is_file());
    let after = host
        .enum_folder(&zip_id, &CancelToken::new())
        .expect("移动后仍应能枚举");
    assert!(after.iter().all(|entry| entry.name() != "one.txt"));

    let _ = std::fs::remove_dir_all(&root);
}
