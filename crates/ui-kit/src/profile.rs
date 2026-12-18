//! 系统版本探测与 profile 判定。
//!
//! **绝不能用 `GetVersionEx`**：它受 manifest 与兼容层影响，会撒谎（Win8+ 之后默认返回 6.2）。
//! 用 `RtlGetVersion`，拿真实 build 号。

use cabin_core::ThemeFamily;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{s, w};

/// Build 分档。**不能只分 Win10/Win11**：多标签与现代化地址栏是 23H2（22631）起才有，
/// 22H2（22621）没有；否则标签页该显不显。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuildTier {
    /// 1809–1909：WinAppSDK 支持的最低线，Fluent 2 模板差异最大。
    Win10Early,
    /// 2004–22H2（19041–19045）：参考基线取自 19045。
    Win10,
    /// 21H2（22000）。
    Win11,
    /// 22H2（22621–22630）：有标签页，但地址栏/标题栏尚未合并。
    Win11_22H2,
    /// 23H2 / 24H2（22631+）：标签页内嵌标题栏。
    Win11_23H2Plus,
}

impl BuildTier {
    pub fn from_build(build: u32) -> Option<Self> {
        Some(match build {
            17_763..=19_044 => Self::Win10Early,
            19_045 => Self::Win10,
            22_000..=22_621 => Self::Win11,
            22_622..=22_630 => Self::Win11_22H2,
            22_631.. => Self::Win11_23H2Plus,
            _ => return None,
        })
    }

    pub fn family(self) -> ThemeFamily {
        match self {
            Self::Win10Early | Self::Win10 => ThemeFamily::Win10,
            _ => ThemeFamily::Win11,
        }
    }

    /// 是否有"标签页内嵌标题栏"（23H2+）。决定 `TabStrip` 与拖拽区域怎么摆。
    pub fn has_integrated_tab_strip(self) -> bool {
        matches!(self, Self::Win11_23H2Plus)
    }

    /// 该层级的 Explorer 是否有标签页（21H2 起）。
    pub fn has_tabs(self) -> bool {
        self.family().is_win11()
    }
}

/// 当前系统的 profile。`family` 是"系统实际长什么样"，与用户强制覆盖后的结果（`Settings::family`）分开存：
/// 两者不等时，说明用户在 Win11 上要 Win10 观感（或反之），属于刻意行为，不该互相污染。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeProfile {
    pub build: u32,
    pub tier: BuildTier,
    pub family: ThemeFamily,
}

#[derive(Debug)]
pub struct UnsupportedOs {
    pub build: u32,
}

impl std::fmt::Display for UnsupportedOs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "不支持的 Windows 版本（build {}）：最低要求 1809（17763）",
            self.build
        )
    }
}

impl std::error::Error for UnsupportedOs {}

impl ThemeProfile {
    /// 探测当前系统。失败时返回 build 号，便于在错误对话框里说清原因。
    pub fn detect() -> Result<Self, UnsupportedOs> {
        let build = current_build();
        let tier = BuildTier::from_build(build).ok_or(UnsupportedOs { build })?;
        Ok(Self {
            build,
            tier,
            family: tier.family(),
        })
    }

    /// 仅供测试 / 截图机模拟用。
    pub fn from_build(build: u32) -> Result<Self, UnsupportedOs> {
        let tier = BuildTier::from_build(build).ok_or(UnsupportedOs { build })?;
        Ok(Self {
            build,
            tier,
            family: tier.family(),
        })
    }
}

/// `RTL_OSVERSIONINFOW`，与 `OSVERSIONINFOW` 同布局。
#[repr(C)]
struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd_version: [u16; 128],
}

type RtlGetVersionFn = unsafe extern "system" fn(*mut OsVersionInfoW) -> i32;

/// 真实 build 号。
///
/// 从头文件直接调 `RtlGetVersion` 需要额外 feature gate（它在 Wdk 命名空间下），
/// 这里用 `GetProcAddress` 取——反正 ntdll 一定已经加载，成本可以忽略。
fn current_build() -> u32 {
    // SAFETY: ntdll 必定已在本进程里；`RtlGetVersion` 是稳定的 NTSYSAPI 导出，
    // 签名与 `RTL_OSVERSIONINFOW*` 一致。
    unsafe {
        let Ok(module) = GetModuleHandleW(w!("ntdll.dll")) else {
            return 0;
        };
        let Some(proc) = GetProcAddress(module, s!("RtlGetVersion")) else {
            return 0;
        };
        let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc);

        let mut info = OsVersionInfoW {
            size: std::mem::size_of::<OsVersionInfoW>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform: 0,
            csd_version: [0; 128],
        };
        // NTSTATUS: 0 = STATUS_SUCCESS
        if rtl_get_version(&mut info) != 0 {
            return 0;
        }
        info.build
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win10_19045_is_the_reference_machine() {
        let profile = ThemeProfile::from_build(19_045).unwrap();
        assert_eq!(profile.family, ThemeFamily::Win10);
        assert_eq!(profile.tier, BuildTier::Win10);
        assert!(!profile.tier.has_tabs());
    }

    #[test]
    fn win11_22000_is_not_23h2() {
        let profile = ThemeProfile::from_build(22_000).unwrap();
        assert_eq!(profile.family, ThemeFamily::Win11);
        assert!(!profile.tier.has_integrated_tab_strip());
    }

    #[test]
    fn win11_22631_has_integrated_tabs() {
        let profile = ThemeProfile::from_build(22_631).unwrap();
        assert!(profile.tier.has_integrated_tab_strip());
    }

    #[test]
    fn too_old_is_rejected_not_guessed() {
        assert!(ThemeProfile::from_build(10_240).is_err());
    }

    #[test]
    fn detection_matches_real_machine_family() {
        // 在真实机器上必须能探测成功（Win10 19045 / Win11 均可）。
        let profile = ThemeProfile::detect().expect("当前系统应在支持范围内");
        assert!(profile.build >= 17_763);
    }
}
