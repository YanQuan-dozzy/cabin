//! 云存储位置（OneDrive / 第三方云盘）的判定。
//!
//! 设置里的「隐藏云存储位置」只影响**入口**：导航窗格、此电脑、快速访问与列卷的菜单里
//! 不再出现这些位置；通过地址栏直接输入路径仍然能打开，也不动系统里的 OneDrive。
//!
//! 判定只看位置的真实属性，不看显示名：名字会随系统语言、账户名和客户端改版变化，
//! 而把普通本地盘误藏掉的代价远比漏掉一个网盘大。属性由平台层填入 [`CloudTraits`]：
//!
//! - `sync_root`：路径落在 Cloud Files API（CfAPI）注册的同步根内。OneDrive 与部分
//!   第三方同步盘（Dropbox、iCloud 等走占位符的客户端）都通过这套接口注册。平台侧的
//!   `CfGetSyncRootInfoByPath` 直接回答这个问题，不是猜目录名。
//! - `storage_provider`：Shell 项带 `System.StorageProviderId`，即由云存储提供方注册的
//!   命名空间入口（常见于没有文件系统路径的网盘节点）。
//! - `virtual_volume`：盘符由驱动创建的虚拟卷（`BusTypeVirtual`）。百度网盘、Google Drive
//!   这类“挂载盘”没有同步根，但会在系统里多出一个虚拟盘符。物理盘的总线是 ATA / NVMe / USB，
//!   网络共享没有设备句柄，都不会命中；`BusTypeFileBackedVirtual`（VHD / ISO）也刻意排除。
//!
//! 普通本地盘、移动盘、光驱和 SMB 网络盘都没有这三个属性，开关打开也不会被隐藏。
//!
//! 已知边界：只提供普通同步目录、既不注册 CfAPI 同步根也不声明存储提供方的客户端
//! （例如百度网盘的“同步空间”目录、阿里云盘 / 夸克 / 115 / 坚果云的普通同步文件夹）
//! 在系统里没有任何可区分属性。按名字或安装路径硬匹配会误伤同名普通目录，这里不做。

/// 卷的挂载类型，由平台层从 `STORAGE_BUS_TYPE` 折算后传入。
///
/// 这一层保持平台无关，才能单测“哪些挂载类型算云盘、哪些绝不算”。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VolumeMount {
    /// 物理磁盘（ATA / NVMe / USB / SD / MMC …）与网络共享、未知类型。
    #[default]
    Physical,
    /// 驱动创建的虚拟卷。网盘客户端挂载的盘符通常落在这里。
    Virtual,
    /// VHD / ISO 这类文件支撑的虚拟卷：不是云盘，不能一并隐藏。
    FileBackedVirtual,
}

impl VolumeMount {
    /// 这个挂载类型是否属于“云盘客户端挂载盘”。
    ///
    /// 只认 `Virtual`：`FileBackedVirtual` 是用户自己挂的虚拟硬盘，隐藏它会误伤。
    pub fn is_cloud_mount(self) -> bool {
        matches!(self, Self::Virtual)
    }
}

/// 一个位置在系统里的云存储属性。三项都为假就是普通本地 / 网络位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CloudTraits {
    /// 路径落在 CfAPI 同步根内（OneDrive 重定向目录、支持占位符的第三方同步盘）。
    pub sync_root: bool,
    /// Shell 项声明了存储提供方（`System.StorageProviderId`）。
    pub storage_provider: bool,
    /// 盘符是驱动创建的虚拟卷（挂载盘）。
    pub virtual_volume: bool,
}

/// Shell 属性 `System.StorageProviderId` 的内置值。
///
/// 普通本地文件、文件夹和盘符都会返回这个值（实机确认：`C:\`、桌面、文档均为
/// `computer`），它只是属性系统的占位，不代表云存储提供方；OneDrive、WPS 云盘等
/// 才返回各自的提供方 ID（`OneDrive`、`WPSCloudProvider`）。
pub const BUILTIN_STORAGE_PROVIDER_ID: &str = "computer";

/// `System.StorageProviderId` 是否来自云存储提供方。
///
/// 不能只看属性是否存在：盘符与普通目录也都带这个属性（值为内置的 `computer`），
/// 那样会把所有本地盘都当成云存储，开启隐藏后连 C 盘一起消失。
pub fn is_cloud_storage_provider(id: Option<&str>) -> bool {
    id.is_some_and(|id| !id.is_empty() && !id.eq_ignore_ascii_case(BUILTIN_STORAGE_PROVIDER_ID))
}

impl CloudTraits {
    /// 普通本地 / 网络位置。
    pub const LOCAL: Self = Self {
        sync_root: false,
        storage_provider: false,
        virtual_volume: false,
    };
    /// 同步根内的路径。
    pub const SYNC_ROOT: Self = Self {
        sync_root: true,
        ..Self::LOCAL
    };
    /// 云存储提供方注册的 Shell 命名空间项。
    pub const STORAGE_PROVIDER: Self = Self {
        storage_provider: true,
        ..Self::LOCAL
    };
    /// 云盘客户端挂载的虚拟盘符。
    pub const VIRTUAL_VOLUME: Self = Self {
        virtual_volume: true,
        ..Self::LOCAL
    };

    /// 按平台层读到的三项事实折算。
    pub fn from_facts(sync_root: bool, storage_provider: bool, mount: VolumeMount) -> Self {
        Self {
            sync_root,
            storage_provider,
            virtual_volume: mount.is_cloud_mount(),
        }
    }

    /// 这个位置是不是云存储。与「用户是否要求隐藏」无关。
    pub fn is_cloud(self) -> bool {
        self.sync_root || self.storage_provider || self.virtual_volume
    }
}

/// 设置打开时，是否应该把这个位置从入口列表里去掉。
///
/// 纯函数：设置与位置属性一起进来，答案只由这两者决定，便于单测钉住「默认不改变行为」。
pub fn hidden(hide_cloud: bool, traits: CloudTraits) -> bool {
    hide_cloud && traits.is_cloud()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_off_keeps_every_location() {
        // 默认关闭：云盘 / OneDrive 照常显示，行为与引入开关之前一致。
        for traits in [
            CloudTraits::LOCAL,
            CloudTraits::SYNC_ROOT,
            CloudTraits::STORAGE_PROVIDER,
            CloudTraits::VIRTUAL_VOLUME,
            CloudTraits::from_facts(true, true, VolumeMount::Virtual),
        ] {
            assert!(!hidden(false, traits), "{traits:?} 在开关关闭时被隐藏了");
        }
    }

    #[test]
    fn sync_roots_and_storage_providers_are_hidden_only_when_asked() {
        assert!(hidden(true, CloudTraits::SYNC_ROOT));
        assert!(hidden(true, CloudTraits::STORAGE_PROVIDER));
        // 同步根节点自己也常带提供方属性：两项同时成立仍然只算一个位置。
        assert!(hidden(true, CloudTraits::from_facts(
            true,
            true,
            VolumeMount::Physical
        )));
        assert!(CloudTraits::from_facts(true, true, VolumeMount::Physical).is_cloud());
    }

    #[test]
    fn plain_local_and_network_locations_are_never_hidden() {
        // 本地固定盘、移动硬盘 / U 盘、光驱和 SMB 网络盘都是 Physical 或拿不到总线，
        // 不能被开关误伤。
        assert!(!hidden(true, CloudTraits::LOCAL));
        assert!(!CloudTraits::LOCAL.is_cloud());
        assert!(!CloudTraits::from_facts(false, false, VolumeMount::Physical).is_cloud());
    }

    #[test]
    fn only_driver_created_virtual_disks_count_as_cloud_mounts() {
        // 驱动创建的虚拟盘符：百度网盘 / Google Drive 这类“挂载盘”。
        assert!(VolumeMount::Virtual.is_cloud_mount());
        assert!(hidden(
            true,
            CloudTraits::from_facts(false, false, VolumeMount::Virtual)
        ));
        // VHD / ISO 这类文件支撑的虚拟盘、物理磁盘与未知类型都不是云盘。
        assert!(!VolumeMount::FileBackedVirtual.is_cloud_mount());
        assert!(!VolumeMount::Physical.is_cloud_mount());
        assert!(!hidden(
            true,
            CloudTraits::from_facts(false, false, VolumeMount::FileBackedVirtual)
        ));
    }

    #[test]
    fn builtin_computer_provider_id_is_not_a_cloud_provider() {
        // 本地盘符、桌面、文档等普通位置都带这个属性，值为内置的 "computer"。
        assert!(!is_cloud_storage_provider(None));
        assert!(!is_cloud_storage_provider(Some("")));
        assert!(!is_cloud_storage_provider(Some("computer")));
        assert!(
            !is_cloud_storage_provider(Some("COMPUTER")),
            "提供方 ID 不区分大小写"
        );
        // 真正的云存储提供方返回自己的 ID。
        assert!(is_cloud_storage_provider(Some("OneDrive")));
        assert!(is_cloud_storage_provider(Some("WPSCloudProvider")));
    }

    #[test]
    fn facts_fold_into_the_same_traits_the_platform_layer_reports() {
        assert_eq!(
            CloudTraits::from_facts(true, false, VolumeMount::Physical),
            CloudTraits::SYNC_ROOT
        );
        assert_eq!(
            CloudTraits::from_facts(false, true, VolumeMount::Physical),
            CloudTraits::STORAGE_PROVIDER
        );
        assert_eq!(
            CloudTraits::from_facts(false, false, VolumeMount::Virtual),
            CloudTraits::VIRTUAL_VOLUME
        );
        assert_eq!(
            CloudTraits::from_facts(false, false, VolumeMount::Physical),
            CloudTraits::LOCAL
        );
    }
}
