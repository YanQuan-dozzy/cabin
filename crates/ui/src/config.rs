//! `%LOCALAPPDATA%\Cabin` 下的配置读写。
//!
//! 设置、快速访问、会话都是"整份覆盖"的小文件，所以写入统一走 [`write_atomic`]。
//! 直接用 `std::fs::write` 有两个问题：它是 `open(TRUNC)` + `write`，中途崩溃 / 断电 /
//! 磁盘满会留下半份字节流，下次启动解析失败只能回默认值——用户看到的是"我的设置没了"，
//! 而且无从恢复。temp + rename 把这条路径变成原子的：读到的要么是旧内容，要么是新内容。

use std::path::{Path, PathBuf};

/// `%LOCALAPPDATA%\Cabin`。
pub(crate) fn config_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Cabin"))
}

/// `%LOCALAPPDATA%\Cabin\<name>`。
pub(crate) fn config_file(name: &str) -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(name))
}

/// 原子写：先写同目录的 `.tmp`，再 rename 覆盖，顺带保证父目录存在。
///
/// 同卷 `rename` 在 Windows 上走 `MoveFileEx` 的替换语义，是原子的。
///
/// 并发：调用方都是串行的（UI 线程写设置、会话写入持锁），同名的 `.tmp` 不会互相踩。
/// 真要并行写，这里得换成带随机后缀的临时名。
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes)?;
    if let Err(error) = std::fs::rename(&temp, path) {
        // rename 失败（目标被别的进程锁住 / 权限变化）：别把临时文件留在配置目录里。
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每次用独立目录，避免和真实配置混在一起。
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-config-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("应能创建临时目录");
        dir
    }

    #[test]
    fn write_atomic_replaces_existing_content() {
        let dir = scratch("replace");
        let path = dir.join("settings.txt");

        write_atomic(&path, b"first").expect("首次写入应成功");
        write_atomic(&path, b"second").expect("覆盖写入应成功");

        assert_eq!(std::fs::read(&path).expect("应能读回"), b"second");
        // 临时文件不能残留：它会被下一次写入以同名复用，读代码的人也不该看到它。
        assert!(!dir.join("settings.tmp").exists(), "临时文件应已 rename 掉");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_creates_the_parent_directory() {
        let dir = scratch("parent");
        let path = dir.join("nested").join("session.txt");

        write_atomic(&path, b"x").expect("应能建出父目录并写入");
        assert_eq!(std::fs::read(&path).expect("应能读回"), b"x");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_file_lives_under_localappdata() {
        // 测试机上 `LOCALAPPDATA` 未必存在（CI 容器），存在时才校验形状。
        if let Some(path) = config_file("settings.txt") {
            assert!(
                path.ends_with(Path::new("Cabin").join("settings.txt")),
                "配置应落在 Cabin 目录下：{}",
                path.display()
            );
        }
    }
}
