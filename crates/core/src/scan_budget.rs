//! 内容搜索「本地回退扫描」的预算档位（SRCH-5）。
//!
//! 系统索引（Windows Search / 卷索引）只收录配置过的位置，工程目录、临时目录、
//! 被排除的目录一律不在里面。那些位置上做正文搜索会退回**本地逐文件读取**，
//! 这条回退必须有上限，否则一次搜索就等于让进程把整块盘读一遍。
//!
//! 预算原来是写死的常量（当前文件夹 4000 文件 / 96 MB / 5 s，全盘 800 / 16 MB / 2 s）。
//! 这里把它提成可配置的档位：
//!
//! - 三档而不是滑块：扫描量是"多等一会儿 / 多读一点盘"的取舍，用户只需要
//!   「保守 / 默认 / 宽松」三个可预期的工作点；连续值既没法解释，也没法写进测试。
//! - 上下限就在 [`ScanBudgetLevel::ALL`]：最少 800 个文件，最多 12 000 个。
//!   再小会让回退几乎必然被截断（等于永远"没找到"），再大则一次搜索的读盘量
//!   已经和整盘遍历没有区别。
//! - 字节与时长跟着文件数走：单独放开"只限时长不限字节"会让大文件把内存和
//!   磁盘带宽吃满，只限字节又可能卡在元数据上永远跑不完。
//!
//! 纯数据 + 纯函数：档位到具体预算的映射可以单测，UI 只负责把 chips 画出来。

use std::time::Duration;

/// 一次本地回退扫描的硬上限：文件数、累计字节、时长，三者取先到。
///
/// 与 `cabin-fs-win::LocalScanBudget` 字段一一对应；放在 core 里是为了让
/// 「选哪个档位」这件事不依赖平台，可单测。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanBudget {
    pub files: usize,
    pub bytes: u64,
    pub time: Duration,
}

/// 设置页里的三档。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScanBudgetLevel {
    /// 保守：把回退压到最小，宁可"结果可能不完整"也不长时间读盘。
    Compact,
    /// 默认档，与改造前写死的常量一致。
    #[default]
    Standard,
    /// 宽松：愿意多等十几秒，换取索引覆盖不到的位置上更完整的结果。
    Generous,
}

impl ScanBudgetLevel {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Generous];

    /// 允许的最小 / 最大档位对应的文件数（设置页的说明文字用）。
    pub const MIN_FILES: usize = 800;
    pub const MAX_FILES: usize = 12_000;

    /// 当前文件夹（含子目录）这一档的预算。
    pub fn folder(self) -> ScanBudget {
        match self {
            Self::Compact => ScanBudget {
                files: 800,
                bytes: 16 * 1024 * 1024,
                time: Duration::from_secs(2),
            },
            Self::Standard => ScanBudget {
                files: 4_000,
                bytes: 96 * 1024 * 1024,
                time: Duration::from_secs(5),
            },
            Self::Generous => ScanBudget {
                files: 12_000,
                bytes: 256 * 1024 * 1024,
                time: Duration::from_secs(12),
            },
        }
    }

    /// 「所有磁盘」这一档的预算：范围大得多，任意一遍都可能落在整卷上，
    /// 只留一次抽样的量。默认档与改造前的 `ALL_DRIVES_SCAN_BUDGET` 一致。
    pub fn all_drives(self) -> ScanBudget {
        match self {
            Self::Compact => ScanBudget {
                files: 200,
                bytes: 4 * 1024 * 1024,
                time: Duration::from_secs(1),
            },
            Self::Standard => ScanBudget {
                files: 800,
                bytes: 16 * 1024 * 1024,
                time: Duration::from_secs(2),
            },
            Self::Generous => ScanBudget {
                files: 2_400,
                bytes: 48 * 1024 * 1024,
                time: Duration::from_secs(5),
            },
        }
    }

    /// 设置页里的标签（档位名）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => crate::i18n::tr("少"),
            Self::Standard => crate::i18n::tr("标准"),
            Self::Generous => crate::i18n::tr("多"),
        }
    }

    /// 设置文件里的稳定键。
    pub fn key(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Generous => "generous",
        }
    }

    /// 坏值 / 未知键返回 `None`，由调用方保留默认值。
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "compact" => Some(Self::Compact),
            "standard" => Some(Self::Standard),
            "generous" => Some(Self::Generous),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 默认档必须与改造前写死的常量一致，否则升级后所有用户的内容搜索行为都会变。
    #[test]
    fn the_standard_level_matches_the_previous_hardcoded_budgets() {
        let folder = ScanBudgetLevel::Standard.folder();
        assert_eq!(folder.files, 4_000);
        assert_eq!(folder.bytes, 96 * 1024 * 1024);
        assert_eq!(folder.time, Duration::from_secs(5));
        let all_drives = ScanBudgetLevel::Standard.all_drives();
        assert_eq!(all_drives.files, 800);
        assert_eq!(all_drives.bytes, 16 * 1024 * 1024);
        assert_eq!(all_drives.time, Duration::from_secs(2));
        assert_eq!(ScanBudgetLevel::default(), ScanBudgetLevel::Standard);
    }

    /// 档位单调递增，且落在对外声明的上下限里。
    #[test]
    fn levels_are_ordered_and_stay_within_the_documented_limits() {
        let mut previous = 0;
        for level in ScanBudgetLevel::ALL {
            let budget = level.folder();
            assert!(budget.files > previous, "{level:?} 的文件数没有变大");
            previous = budget.files;
            assert!((ScanBudgetLevel::MIN_FILES..=ScanBudgetLevel::MAX_FILES).contains(&budget.files));
            // 全盘范围永远比当前文件夹小：它就是"抽一次样"。
            let sample = level.all_drives();
            assert!(sample.files < budget.files);
            assert!(sample.bytes < budget.bytes);
            assert!(sample.time <= budget.time);
        }
    }

    /// 设置文件里的键要能往返，未知值不该悄悄变成别的档位。
    #[test]
    fn keys_round_trip_and_unknown_keys_are_rejected() {
        for level in ScanBudgetLevel::ALL {
            assert_eq!(ScanBudgetLevel::from_key(level.key()), Some(level));
        }
        assert_eq!(ScanBudgetLevel::from_key("huge"), None);
        assert_eq!(ScanBudgetLevel::from_key(""), None);
    }
}
