//! NTFS 备用数据流（ADS）的读写与枚举。
//!
//! 对标 Files 的两处能力：属性里的数据流列表、以及把彩色标签存进 `path:files`。
//! 只用 `windows` crate 与标准库：
//! - 枚举走 `FindFirstStreamW` / `FindNextStreamW`（`WIN32_FIND_STREAM_DATA` 的流名形如
//!   `:Zone.Identifier:$DATA`，去掉前缀和类型后缀才是用户看到的流名）；
//! - 读 / 写 / 删走标准库，把 `path` 拼成 `path:stream` 就是 ADS 路径。
//!
//! 只对本地 NTFS 有效：FAT / exFAT 与多数网络共享不支持数据流，调用方会把 IO 错误
//! 直接显示给用户，而不是假装成功。

use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use cabin_core::streams::stream_display_name;
use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_HANDLE_EOF;
use windows::Win32::Storage::FileSystem::{
    FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard, WIN32_FIND_STREAM_DATA,
};

/// 一条数据流。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamInfo {
    /// 用户看到的流名（默认数据流为空串）。
    pub name: String,
    pub size: u64,
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn hresult_to_io(error: &windows::core::Error) -> io::Error {
    // Win32 错误经 windows-rs 包成 HRESULT：低 16 位是原始错误码（`HRESULT::from_win32`）。
    io::Error::from_raw_os_error(error.code().0 & 0xFFFF)
}

fn stream_data_name(data: &WIN32_FIND_STREAM_DATA) -> String {
    let len = data
        .cStreamName
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(data.cStreamName.len());
    String::from_utf16_lossy(&data.cStreamName[..len])
}

/// 列出一个文件（或目录）上的全部数据流。默认数据流（`:$DATA`）也会列出，名字为空串。
pub fn list_streams(path: &Path) -> io::Result<Vec<StreamInfo>> {
    let wide_path = wide(path);
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // SAFETY: `wide_path` 以 NUL 结尾并在调用期间存活；`data` 是本函数内可写的输出缓冲。
    let handle = unsafe {
        FindFirstStreamW(
            PCWSTR(wide_path.as_ptr()),
            FindStreamInfoStandard,
            &mut data as *mut WIN32_FIND_STREAM_DATA as *mut c_void,
            None,
        )
    }
    .map_err(|error| hresult_to_io(&error))?;

    let mut streams = Vec::new();
    loop {
        let raw = stream_data_name(&data);
        streams.push(StreamInfo {
            name: stream_display_name(&raw).to_string(),
            size: u64::try_from(data.StreamSize).unwrap_or(0),
        });
        // SAFETY: `handle` 来自 FindFirstStreamW 且尚未关闭；`data` 在整个循环里存活。
        if let Err(error) = unsafe {
            FindNextStreamW(handle, &mut data as *mut WIN32_FIND_STREAM_DATA as *mut c_void)
        } {
            let io_error = hresult_to_io(&error);
            // SAFETY: 枚举结束（正常 EOF 或出错）时关闭查找句柄，只关一次。
            let _ = unsafe { FindClose(handle) };
            return if io_error.raw_os_error() == Some(ERROR_HANDLE_EOF.0 as i32) {
                Ok(streams)
            } else {
                Err(io_error)
            };
        }
    }
}

/// `path:stream`（`stream` 为空时就是文件本身）。
pub fn stream_path(path: &Path, stream: &str) -> PathBuf {
    if stream.is_empty() {
        return path.to_path_buf();
    }
    let mut os = path.as_os_str().to_os_string();
    os.push(":");
    os.push(stream);
    PathBuf::from(os)
}

/// 读取一条数据流，最多 `limit` 字节。默认数据流（空名）读的是文件正文。
pub fn read_stream(path: &Path, stream: &str, limit: u64) -> io::Result<Vec<u8>> {
    let file = std::fs::File::open(stream_path(path, stream))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// 写入一条数据流，覆盖原有内容。`data` 为空时创建零长度流（与 Files 的「创建数据流」一致）。
pub fn write_stream(path: &Path, stream: &str, data: &[u8]) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(stream_path(path, stream))?;
    file.write_all(data)?;
    file.flush()
}

/// 删除一条数据流。流本来就不存在时视为成功（调用方不用先查一遍）。
pub fn delete_stream(path: &Path, stream: &str) -> io::Result<()> {
    match std::fs::remove_file(stream_path(path, stream)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在临时目录里建一个真实文件，走一遍枚举 → 写入 → 读回 → 删除。
    ///
    /// 只在 NTFS 上成立；系统盘默认就是 NTFS，临时目录在别的文件系统时跳过断言，
    /// 避免把环境差异当成回归。
    #[test]
    fn stream_round_trip_on_ntfs() {
        let dir = std::env::temp_dir().join(format!("cabin-streams-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("sample.txt");
        if write_stream(&file, "cabin_test", b"hello").is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let listed = list_streams(&file).expect("enumerate streams");
        let custom = listed
            .iter()
            .find(|info| info.name == "cabin_test")
            .expect("custom stream should be listed");
        assert_eq!(custom.size, 5);
        assert!(listed.iter().any(|info| info.name.is_empty()), "default stream listed");
        assert_eq!(read_stream(&file, "cabin_test", 64).unwrap(), b"hello");
        assert_eq!(
            read_stream(&file, "cabin_test", 3).unwrap(),
            b"hel",
            "limit must truncate"
        );
        // 默认数据流读的是文件正文；空名以外的路径也走同一套拼接。
        assert_eq!(stream_path(&file, ""), file);
        assert_eq!(stream_path(&file, "x"), PathBuf::from(format!("{}:x", file.display())));
        delete_stream(&file, "cabin_test").unwrap();
        let listed = list_streams(&file).expect("enumerate after delete");
        assert!(!listed.iter().any(|info| info.name == "cabin_test"));
        // 再删一次不报错。
        delete_stream(&file, "cabin_test").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
