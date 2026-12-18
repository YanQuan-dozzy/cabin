//! 云存储位置的真实属性。
//!
//! 只服务一件事：设置里的「隐藏云存储位置」要知道哪些 Shell 项 / 路径属于 OneDrive
//! 或第三方云盘。两项事实都直接问系统，不看显示名：
//!
//! - `CfGetSyncRootInfoByPath` 判定路径是否落在同步根内（OneDrive、同步盘、云盘盘符）；
//! - `System.StorageProviderId` 判定 Shell 项是不是云存储提供方注册的命名空间入口，
//!   覆盖没有文件系统路径的网盘节点。本地盘符与普通目录也会返回内置的 `computer`，
//!   必须排除，否则开启隐藏会连 C 盘一起藏掉。
//!
//! 普通磁盘、U 盘、光驱、SMB 网络位置两项都不成立，开启隐藏也不会被误伤。

use std::path::Path;

use cabin_core::cloud::{is_cloud_storage_provider, CloudTraits};
use windows::core::GUID;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::UI::Shell::IShellItem2;

use crate::props::string_prop;

/// `System.StorageProviderId`。
///
/// windows 0.62 没有导出这个 PKEY，按 Windows 属性文档自带一份：formatID 与 propID 是
/// 属性系统的稳定契约，不随客户端版本变化。
const PKEY_STORAGE_PROVIDER_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xFCEFF153_E839_4CF3_A9E7_EA22832094B8),
    pid: 108,
};

/// Shell 项是否声明了云存储提供方。普通盘符 / 已知文件夹会返回内置的 `computer`，
/// 交给 `cabin_core::cloud::is_cloud_storage_provider` 过滤。
pub(crate) fn is_storage_provider(item: &IShellItem2) -> bool {
    is_cloud_storage_provider(string_prop(item, &PKEY_STORAGE_PROVIDER_ID).as_deref())
}

/// 一个 Shell 项的云存储属性。`path` 为空表示纯命名空间项，只能靠提供方属性判断。
pub(crate) fn traits(item: &IShellItem2, path: Option<&Path>) -> CloudTraits {
    // 路径上的同步根 / 虚拟卷由 fs-win 一次算好，这里只补 Shell 自己的提供方属性。
    let mounted = path
        .map(cabin_fs_win::path_cloud_traits)
        .unwrap_or_default();
    CloudTraits {
        storage_provider: is_storage_provider(item),
        ..mounted
    }
}
