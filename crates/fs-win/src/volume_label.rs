//! 本地卷标的编辑目标。保存卷的身份，以免确认时盘符已经分配给另一块盘。

use std::os::windows::ffi::OsStrExt;

use cabin_core::ports::{PortError, PortResult};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetVolumeNameForVolumeMountPointW, SetVolumeLabelW};

use crate::DriveInfo;

/// 由系统定位的本地卷，编辑卷标期间不依赖盘符是否变化。
#[derive(Debug)]
pub struct VolumeLabelTarget {
    volume_path: [u16; 64],
}

impl VolumeLabelTarget {
    /// 获取选中盘符的卷 GUID 路径。网络盘和光盘没有卷标写入入口。
    pub fn from_drive(drive: &DriveInfo) -> PortResult<Self> {
        if !drive.can_rename_volume() {
            return Err(PortError::Unsupported("此驱动器不支持修改卷标"));
        }
        let root: Vec<_> = drive.path.as_os_str().encode_wide().chain([0]).collect();
        let mut volume_path = [0; 64];
        // SAFETY: 根路径以 NUL 结尾，输出缓冲区在调用期间有效。API 返回带尾部反斜杠的卷 GUID 路径。
        unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume_path) }
            .map_err(|error| PortError::Io(error.to_string()))?;
        Ok(Self { volume_path })
    }

    /// 预检通用卷标限制，文件系统特有的命名规则仍由系统报告。
    pub fn validate_label(label: &str) -> PortResult<()> {
        if label.contains('\0') {
            return Err(PortError::Io("卷标不能包含空字符".into()));
        }
        if label.encode_utf16().count() > 32 {
            return Err(PortError::Io("卷标最多 32 个 UTF-16 字符".into()));
        }
        Ok(())
    }

    /// 设置或清空卷标。提交时仍使用打开对话框时取得的卷 GUID 路径。
    pub fn set_label(self, label: &str) -> PortResult<()> {
        Self::validate_label(label)?;
        let name: Vec<_> = label.encode_utf16().chain([0]).collect();
        let label = if label.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(name.as_ptr())
        };
        // SAFETY: 卷路径来自系统，卷标是 NUL 结尾的缓冲区或表示清除卷标的空指针。
        unsafe { SetVolumeLabelW(PCWSTR(self.volume_path.as_ptr()), label) }
            .map_err(|error| PortError::Io(error.to_string()))
    }
}
