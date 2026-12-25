//! 系统属性表。
//!
//! 原生 Explorer 的「属性」是 Shell 的属性表（常规 / 安全 / 详细信息 / 以前的版本），
//! 由 `SHObjectProperties` 直接提供，外观与第三方属性页天然一致。
//!
//! 普通文件、文件夹和多选属性可能阻塞到用户关闭，UI 在后台调用，避免占用共享 Shell 队列。
//! 单个盘根的属性需要主窗口承载，走 [`crate::open_drive_properties`]。

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::UI::Shell::{
    BHID_DataObject, SHCreateShellItemArrayFromIDLists, SHMultiFileProperties, SHObjectProperties,
    SHOP_FILEPATH,
};
use windows::core::{HSTRING, PCWSTR};

use crate::picker::ComApartment;
use crate::pidl;

pub(crate) fn open(id: &EntryId) -> PortResult<()> {
    let Some(path) = id.as_path() else {
        // 虚拟位置没有文件系统路径；`SHObjectProperties` 只接受路径 / 打印机名。
        return Err(PortError::Unsupported("虚拟位置的系统属性表"));
    };
    let _apartment = ComApartment::init()?;
    let path = HSTRING::from(path.to_string_lossy().as_ref());

    // SAFETY: `SHObjectProperties` 只借用路径字符串；没有 owner 窗口，属性表自己泵消息。
    let opened = unsafe {
        SHObjectProperties(None, SHOP_FILEPATH, &path, PCWSTR::null())
    };
    if opened.as_bool() {
        Ok(())
    } else {
        Err(PortError::Io("系统属性表未能打开".to_string()))
    }
}

/// 多选属性：原生显示一张合计页（「N 个文件」+ 合计大小）。
///
/// `SHMultiFileProperties` 要一个装着这些项的 `IDataObject`，而 `IShellItemArray`
/// 恰好能通过 `BHID_DataObject` 给出它——比手写 `IDataObject` 稳得多。
///
/// **模态**，与单选属性表同一套约束：在后台线程上调用。
pub(crate) fn open_multi(items: &[EntryId]) -> PortResult<()> {
    if items.is_empty() {
        return Err(PortError::NotFound);
    }
    let _apartment = ComApartment::init()?;

    // PIDL 缓冲区必须活到 `SHCreateShellItemArrayFromIDLists` 返回之后：它只借用指针。
    let mut buffers = Vec::with_capacity(items.len());
    for item in items {
        buffers.push(pidl::OwnedPidl::new(&crate::com::pidl_bytes(item)?)?);
    }
    let pointers: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> =
        buffers.iter().map(|buffer| buffer.as_ptr()).collect();

    // SAFETY: 每个指针都指向本函数内仍存活的 PIDL；数组在下面只用于取 IDataObject。
    let array = unsafe { SHCreateShellItemArrayFromIDLists(&pointers) }
        .map_err(crate::com::map_error)?;
    // SAFETY: `BHID_DataObject` 是文档支持的 handler；返回的 IDataObject 由我们持有。
    let data: IDataObject = unsafe { array.BindToHandler(None, &BHID_DataObject) }
        .map_err(crate::com::map_error)?;
    // SAFETY: 属性表自己泵消息，`data` 在调用期间存活。
    unsafe { SHMultiFileProperties(&data, 0) }.map_err(crate::com::map_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::id::Pidl;

    #[test]
    fn virtual_items_are_rejected_without_opening_a_dialog() {
        // 只验"虚拟项不弹系统属性表"：真实弹出会阻塞测试线程。
        let id = EntryId::from_pidl(Pidl::from_bytes([1u8, 2, 3, 0, 0].as_slice()));
        let error = open(&id).unwrap_err();
        assert!(matches!(error, PortError::Unsupported(_)), "{error:?}");
    }
}
