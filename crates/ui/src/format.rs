//! 值的显示格式。
//!
//! 修改日期走 **Windows 用户区域设置 + 本地时间**（`GetDateFormatEx` / `GetTimeFormatEx`）：
//! 早先用的是固定 UTC 格式，比本地时间整整差一个时区（东八区差 8 小时），
//! 用户对"我刚存的文件显示成 6 小时前"非常敏感。取不到系统格式时退回固定格式，
//! 保证每行都有字可显示。

use cabin_core::i18n::{Lang, tr_args, tr_fill, tr_in};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use cabin_core::FileTime;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::core::PCWSTR;

// Windows 的 LOCALE_NAME_USER_DEFAULT 是空指针，空字符串对应 LOCALE_NAME_INVARIANT。
const USER_DEFAULT_LOCALE: PCWSTR = PCWSTR::null();

/// 「评级」列的星形文本：实心星，再用空心星补到五颗。
///
/// 未评级（0）留空——原生在没有评级时不画星，画五颗空心星会让人以为"可以点"。
pub fn rating(stars: u8) -> String {
    let filled = usize::from(stars.min(5));
    if filled == 0 {
        return String::new();
    }
    format!("{}{}", "★".repeat(filled), "☆".repeat(5 - filled))
}

/// 图片像素尺寸。原生写成「2560 x 1600」：小写 x，两侧各一个空格。
pub fn resolution(width: u32, height: u32) -> String {
    format!("{width} x {height}")
}

/// 媒体时长。输入是 `FILETIME` 刻度（100ns），原生写成「00:03:25」。
///
/// 0 表示没有该属性：普通文档与文件夹在「时长」列留空。
pub fn duration(ticks: u64) -> String {
    if ticks == 0 {
        return String::new();
    }
    let seconds = ticks / 10_000_000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

/// 文件大小。Explorer 用的是 1024 进制 + 两位小数（`1.23 MB`），不是 SI 的 1000 进制。
pub fn size(bytes: u64, is_dir: bool) -> String {
    if is_dir {
        return String::new();
    }
    const KB: f64 = 1024.0;
    let value = bytes as f64;
    if value < KB {
        return tr_fill("{} 字节", &[&bytes.to_string()]);
    }
    let units = ["KB", "MB", "GB", "TB", "PB"];
    let mut scaled = value / KB;
    let mut unit = 0usize;
    while scaled >= KB && unit + 1 < units.len() {
        scaled /= KB;
        unit += 1;
    }
    format!("{scaled:.2} {}", units[unit])
}

/// 详细信息列用整数 KB。小文件向上取整，文件夹留空。
pub fn size_in_kilobytes(bytes: u64, is_dir: bool) -> String {
    if is_dir {
        return String::new();
    }
    format!("{} KB", bytes.div_ceil(1024))
}

/// 详细信息列的大小：默认按量级自动换算成 MB / GB；关掉开关后全部用整数 KB。
///
/// 不足 1 MB 仍用整数 KB 向上取整（与原生的小文件列宽一致），到 1 MB 起交给
/// [`size`]：`1.00 MB` / `1.50 GB`，与详细信息窗格、状态栏同一口径。
/// 开关只影响详细信息列，其它视图本来就是自适应单位。
pub fn size_column(bytes: u64, is_dir: bool, auto_units: bool) -> String {
    if is_dir {
        return String::new();
    }
    const MIB: u64 = 1024 * 1024;
    if auto_units && bytes >= MIB {
        return size(bytes, false);
    }
    size_in_kilobytes(bytes, false)
}

/// 驱动器容量：`110 GB 可用，共 231 GB`。
///
/// 原生不显示小数；不足 1 GB 的可移动盘退回 `size()`（`512 字节` / `1.00 MB`）。
pub fn capacity_line(free: u64, total: u64) -> String {
    tr_args(
        "{free} 可用，共 {total}",
        &[
            ("free", &capacity_amount(free, total)),
            ("total", &capacity_amount(total, total)),
        ],
    )
}

/// 剩余量和总量按卷容量选单位，让详情窗格与驱动器卡片采用相同口径。
pub fn capacity_amount(bytes: u64, total: u64) -> String {
    const GIB: u64 = 1024 * 1024 * 1024;
    if total >= GIB {
        // Explorer 截去小数部分。四舍五入会把标称 231.x GB 的卷显示为 232 GB。
        format!("{} GB", bytes / GIB)
    } else {
        size(bytes, false)
    }
}

/// 设置里的「日期只显示年月日」开关。放在进程级全局：时间格式化散落在行快照、
/// 预览窗格、属性和提示等自由函数里，一路传参会把整条格式化链改一遍，而一个进程
/// 只可能有一套显示偏好（与界面语言同一种取舍）。
static DATE_ONLY: AtomicBool = AtomicBool::new(false);

/// 设置「日期只显示年月日」。
pub fn set_date_only(enabled: bool) {
    DATE_ONLY.store(enabled, Ordering::Relaxed);
}

/// 当前是否只显示年月日。
pub fn date_only() -> bool {
    DATE_ONLY.load(Ordering::Relaxed)
}

/// 按 Windows 用户的短日期和时间格式显示，精确到本地时间的分钟。
///
/// 打开「日期只显示年月日」时只返回日期部分，不拼时间。
pub fn timestamp(time: FileTime) -> String {
    timestamp_with(time, date_only())
}

/// [`timestamp`] 的显式开关版本，便于单测两种显示形态。
pub fn timestamp_with(time: FileTime, date_only: bool) -> String {
    // `FileTime::ZERO` 是「没拿到这个时间」（虚拟位置、索引缺列），不是 1601 年。
    if time == FileTime::ZERO {
        return String::new();
    }
    let Some(system) = time.to_system_time() else {
        return String::new();
    };
    if let Some(text) = system_timestamp(time, date_only) {
        return text;
    }
    // 系统格式拿不到（极少见：区域 API 被裁剪）时退回固定格式，总比空白强。
    fallback_timestamp(system, date_only)
}

/// 按 Windows 用户区域设置格式化。失败返回 `None`，由调用方退回固定格式。
fn system_timestamp(time: FileTime, date_only: bool) -> Option<String> {
    let parts = local_system_parts(time)?;
    let date = cached_date(parts)?;
    if date_only {
        return Some(date);
    }
    let clock = cached_clock(parts)?;
    Some(format!("{date} {clock}"))
}

/// FILETIME → 本地时间分量。时间转换失败返回 `None`。
fn local_system_parts(time: FileTime) -> Option<SYSTEMTIME> {
    let raw = FILETIME {
        dwLowDateTime: time.0 as u32,
        dwHighDateTime: (time.0 >> 32) as u32,
    };
    let mut local = FILETIME::default();
    // SAFETY: 两个结构体都在栈上，指针在整个调用期间有效。
    unsafe { FileTimeToLocalFileTime(&raw, &mut local) }.ok()?;
    let mut parts = SYSTEMTIME::default();
    // SAFETY: 同上；`parts` 是出参。
    unsafe { FileTimeToSystemTime(&local, &mut parts) }.ok()?;
    Some(parts)
}

/// 图库的月份分组（本地时间）：`(月份序号, "2026年12月")`。
///
/// 序号编码成 `年 * 12 + 月 - 1`：分组布局按它排序，显示文本保持原生写法（月份不补零）。
/// 时间读不出来时返回 `None`，由调用方归到「未知」。
pub fn month(time: FileTime) -> Option<(i64, String)> {
    // 同 [`timestamp_with`]：零值是「没有这个时间」，不能归到 1601 年 1 月。
    if time == FileTime::ZERO {
        return None;
    }
    let system = time.to_system_time()?;
    let days = local_system_parts(time)
        .map(|parts| days_from_civil(i64::from(parts.wYear), u32::from(parts.wMonth), u32::from(parts.wDay)))
        .unwrap_or_else(|| {
            system
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| (elapsed.as_secs() / 86_400) as i64)
                .unwrap_or(0)
        });
    let (year, month, _) = civil_from_days(days);
    Some((
        year * 12 + i64::from(month) - 1,
        tr_args(
            "{year}年{month}月",
            &[("year", &year.to_string()), ("month", &month.to_string())],
        ),
    ))
}

/// `civil_from_days` 的逆运算（Howard Hinnant 的 `days_from_civil`）。
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// 日期字符串缓存：同一目录里成百上千个文件往往同一天，没必要每行都调一次区域 API。
fn cached_date(parts: SYSTEMTIME) -> Option<String> {
    let key = (parts.wYear, parts.wMonth, parts.wDay);
    thread_local! {
        static CACHE: RefCell<HashMap<(u16, u16, u16), String>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|cache| {
        if let Some(text) = cache.borrow().get(&key) {
            return Some(text.clone());
        }
        let mut buffer = [0u16; 64];
        // SAFETY: `USER_DEFAULT_LOCALE` 是 API 允许的默认区域值，`buffer` 的长度由切片给出；
        // 返回值是写入的字符数（含结尾 NUL），0 表示失败。
        let written = unsafe {
            GetDateFormatEx(
                USER_DEFAULT_LOCALE,
                DATE_SHORTDATE,
                Some(&parts),
                PCWSTR::null(),
                Some(&mut buffer),
                PCWSTR::null(),
            )
        };
        let text = decode(&buffer, written)?;
        let mut cache = cache.borrow_mut();
        // 缓存不设上限会随浏览历史无限长；超过一屏的量级就清空，代价可以忽略。
        if cache.len() > 512 {
            cache.clear();
        }
        cache.insert(key, text.clone());
        Some(text)
    })
}

/// 时间字符串（时:分）缓存。按"时:分"缓存而不是按整秒：一屏里分钟级重复率很高。
fn cached_clock(parts: SYSTEMTIME) -> Option<String> {
    let key = (parts.wHour, parts.wMinute);
    thread_local! {
        static CACHE: RefCell<HashMap<(u16, u16), String>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|cache| {
        if let Some(text) = cache.borrow().get(&key) {
            return Some(text.clone());
        }
        let mut buffer = [0u16; 64];
        // SAFETY: 同上；`TIME_NOSECONDS` 与资源管理器一致，只给到分钟。
        let written = unsafe {
            GetTimeFormatEx(
                USER_DEFAULT_LOCALE,
                TIME_NOSECONDS,
                Some(&parts),
                PCWSTR::null(),
                Some(&mut buffer),
            )
        };
        let text = decode(&buffer, written)?;
        let mut cache = cache.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, text.clone());
        Some(text)
    })
}

/// 区域 API 的返回值 → 字符串。`written` 含结尾 NUL。
fn decode(buffer: &[u16], written: i32) -> Option<String> {
    if written <= 0 {
        return None;
    }
    let len = (written as usize).saturating_sub(1).min(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// 系统区域格式拿不到时的兜底：固定 `YYYY/MM/DD HH:MM`（UTC）。
///
/// 单独拆出来是为了可测：纯算术、与时区无关。
fn fallback_timestamp(system: std::time::SystemTime, date_only: bool) -> String {
    let secs = system
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);

    let days = (secs / 86_400) as i64;
    let seconds_of_day = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    if date_only {
        return format!("{year:04}/{month:02}/{day:02}");
    }
    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    format!("{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}")
}

/// 设备使用网络命名空间的类别，能展开的计算机不显示为「文件夹」。
pub fn entry_kind(entry: &cabin_core::Entry) -> String {
    if let Some(label) = &entry.shell_type {
        return label.to_string();
    }
    entry.network.as_ref().map_or_else(|| kind(entry.is_dir, entry.name()), |device| device.category.to_string())
}

/// 类型列的**规范键**：中文类型名，与界面语言无关。
///
/// 筛选桶、筛选条件匹配与列筛选的持久化都按这个值走：以前直接拿 `entry_kind`
/// 的译文当键，切到英文后同一个文件的分桶值从「JPG 文件」变成「JPG file」，
/// 已经存下的条件对不上。显示时才经 [`entry_kind_display_text_in`] 翻译。
pub fn entry_kind_text(entry: &cabin_core::Entry) -> String {
    if let Some(label) = &entry.shell_type {
        return label.to_string();
    }
    entry.network.as_ref().map_or_else(
        || kind_text(entry.is_dir, entry.name()),
        |device| device.category.to_string(),
    )
}

/// 扩展名 → "JPG 文件"（规范值，不翻译）。M0 不查注册表关联，M1 用
/// `AssocQueryString` 取真实类型名。
fn kind_text(is_dir: bool, name: &str) -> String {
    if is_dir {
        return "文件夹".to_string();
    }
    match cabin_core::entry::extension_of(name) {
        Some(ext) => format!("{} 文件", ext.to_ascii_uppercase()),
        None => "文件".to_string(),
    }
}

/// 类型列规范键 → 显示文本（"JPG 文件" → "JPG file"）。
///
/// 扩展名有无数种，词典里存的是模板 `{} 文件`，所以先剥后缀再套模板；
/// 网络设备类别是 Shell 给的整串，查不到译文就原样返回。
pub fn entry_kind_display_text_in(language: Lang, text: &str) -> String {
    if let Some(extension) = text.strip_suffix(" 文件") {
        return tr_in(language, "{} 文件").replace("{}", extension);
    }
    tr_in(language, text).to_string()
}

/// 扩展名 → "JPG 文件"（显示文本，按当前语言）。M0 不查注册表关联，M1 用
/// `AssocQueryString` 取真实类型名。
pub fn kind(is_dir: bool, name: &str) -> String {
    entry_kind_display_text_in(cabin_core::i18n::lang(), &kind_text(is_dir, name))
}

/// Howard Hinnant 的 `civil_from_days`：把"1970 起的第几天"转成公历年月日。
///
/// 自己算是因为不引 `chrono`：我们只需要一个 UTC 日期，而这个算法是 20 行、无分支陷阱、
/// 可以单测的确定性代码。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_binary_units() {
        assert_eq!(size(512, false), "512 字节");
        assert_eq!(size(1024, false), "1.00 KB");
        assert_eq!(size(1536, false), "1.50 KB");
        assert_eq!(size(1024 * 1024, false), "1.00 MB");
        assert_eq!(size(0, true), "");
    }

    #[test]
    fn win10_details_size_uses_whole_kilobytes() {
        assert_eq!(size_in_kilobytes(0, false), "0 KB");
        assert_eq!(size_in_kilobytes(1, false), "1 KB");
        assert_eq!(size_in_kilobytes(1025, false), "2 KB");
        assert_eq!(size_in_kilobytes(0, true), "");
    }

    #[test]
    fn details_size_switches_to_megabytes_and_gigabytes() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(size_column(0, false, true), "0 KB");
        assert_eq!(size_column(1025, false, true), "2 KB");
        assert_eq!(size_column(MB - 1, false, true), "1024 KB");
        assert_eq!(size_column(MB, false, true), "1.00 MB");
        assert_eq!(size_column(MB * 3 / 2, false, true), "1.50 MB");
        assert_eq!(size_column(MB * 1024, false, true), "1.00 GB");
        assert_eq!(size_column(MB * 1536, false, true), "1.50 GB");
        // 关闭开关后回到全部整数 KB。
        assert_eq!(size_column(MB * 3 / 2, false, false), "1536 KB");
        assert_eq!(size_column(MB * 1024, false, false), "1048576 KB");
        assert_eq!(size_column(0, true, true), "");
        assert_eq!(size_column(MB * 2, true, true), "");
    }

    #[test]
    fn rating_draws_five_slots_and_stays_blank_when_unrated() {
        assert_eq!(rating(0), "");
        assert_eq!(rating(1), "★☆☆☆☆");
        assert_eq!(rating(3), "★★★☆☆");
        assert_eq!(rating(5), "★★★★★");
        // 读回超出范围的坏值也只能画五颗。
        assert_eq!(rating(9), "★★★★★");
    }

    #[test]
    fn epoch_formats_as_1970() {
        // FILETIME 0 = 1601，转 SystemTime 会失败（早于 Unix 纪元）
        assert_eq!(timestamp(FileTime(0)), "");
    }

    #[test]
    fn fallback_date_formats_correctly() {
        // 2024-03-15 09:00 UTC（兜底路径不转时区，纯算术，可测）
        let system = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_710_493_200);
        assert_eq!(fallback_timestamp(system, false), "2024/03/15 09:00");
    }

    #[test]
    fn fallback_handles_leap_day() {
        // 2024-02-29 00:00 UTC
        let system = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_709_164_800);
        assert_eq!(fallback_timestamp(system, false), "2024/02/29 00:00");
    }

    #[test]
    fn date_only_drops_the_clock_in_both_paths() {
        let system = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_710_493_200);
        assert_eq!(fallback_timestamp(system, true), "2024/03/15");

        let time = FileTime::from_system_time(system);
        let full = timestamp_with(time, false);
        let date = timestamp_with(time, true);
        assert!(!date.is_empty(), "系统日期格式应可用");
        assert!(date.contains("2024"), "{date}");
        assert!(full.starts_with(&date), "只显示日期应是完整时间戳的前缀：{full} / {date}");
        assert!(full.len() > date.len(), "完整时间戳应包含时间部分：{full} / {date}");
        assert!(date.chars().all(|c| c.is_ascii_digit() || !c.is_ascii_alphabetic()), "{date}");
    }

    #[test]
    fn month_label_uses_local_year_and_month() {
        // 两个样本都取月中：任何时区的本地日期都还在同一个月。
        let march = FileTime::from_system_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_710_493_200),
        );
        let (march_index, march_label) = month(march).expect("2024 年 3 月应有月份");
        assert_eq!(march_label, "2024年3月");
        assert_eq!(march_index, 2024 * 12 + 2);
        let january = FileTime::from_system_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_705_276_800),
        );
        let (january_index, january_label) = month(january).expect("2024 年 1 月应有月份");
        assert_eq!(january_label, "2024年1月");
        assert!(january_index < march_index, "月份序号必须按时间先后递增");
        assert_eq!(month(FileTime::ZERO), None, "早于 Unix 纪元读不出时间");
    }

    #[test]
    fn civil_day_conversion_round_trips() {
        for (year, month, day) in [(1970, 1, 1), (2024, 2, 29), (2026, 12, 12), (1999, 12, 31)] {
            let days = days_from_civil(i64::from(year), month, day);
            assert_eq!(civil_from_days(days), (i64::from(year), month, day));
        }
    }

    #[test]
    fn system_format_is_available_and_keeps_the_year() {
        let time = FileTime::from_system_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_710_493_200),
        );
        assert!(
            system_timestamp(time, false).is_some(),
            "GetDateFormatEx / GetTimeFormatEx 在 Windows 上应当可用"
        );
        // 顺序随时区与区域变（`2024/3/15`、`3/15/2024`、`15.03.2024`…），只断言年份在场。
        let text = timestamp(time);
        assert!(text.contains("2024"), "{text}");
        assert!(!text.trim().is_empty());
    }

    #[test]
    fn date_and_clock_match_the_windows_user_locale() {
        use windows::Win32::Globalization::{GetDateFormatW, GetTimeFormatW, LOCALE_USER_DEFAULT};

        let parts = SYSTEMTIME {
            wYear: 2026,
            wMonth: 3,
            wDay: 9,
            wHour: 15,
            wMinute: 7,
            ..Default::default()
        };
        let mut buffer = [0u16; 64];
        // SAFETY: 旧版 API 通过数值区域 ID 选择当前用户，结构体和缓冲区在调用期间有效。
        let date_len = unsafe {
            GetDateFormatW(
                LOCALE_USER_DEFAULT,
                DATE_SHORTDATE.0,
                Some(&parts),
                PCWSTR::null(),
                Some(&mut buffer),
            )
        };
        let date = decode(&buffer, date_len).expect("系统应返回用户的短日期");
        // SAFETY: 同上；复用缓冲区，实际字符串边界由返回长度决定。
        let time_len = unsafe {
            GetTimeFormatW(
                LOCALE_USER_DEFAULT,
                TIME_NOSECONDS.0,
                Some(&parts),
                PCWSTR::null(),
                Some(&mut buffer),
            )
        };
        let clock = decode(&buffer, time_len).expect("系统应返回用户的时间格式");

        assert_eq!(cached_date(parts).as_deref(), Some(date.as_str()));
        assert_eq!(cached_clock(parts).as_deref(), Some(clock.as_str()));
    }

    #[test]
    fn timestamp_does_not_use_utc_on_non_utc_machines() {
        // 时区偏移为 0 的机器上两者本来相同，跳过（CI 常见 UTC）。
        let time = FileTime::from_system_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_710_493_200),
        );
        let mut local = FILETIME::default();
        let raw = FILETIME {
            dwLowDateTime: time.0 as u32,
            dwHighDateTime: (time.0 >> 32) as u32,
        };
        // SAFETY: 两个结构体都在栈上。
        if unsafe { FileTimeToLocalFileTime(&raw, &mut local) }.is_err() {
            return;
        }
        let shifted = (u64::from(local.dwHighDateTime) << 32) | u64::from(local.dwLowDateTime);
        if shifted == time.0 as u64 {
            return;
        }
        // 有偏移时，显示值必须跟着本地时间走，而不是兜底的 UTC。
        assert_ne!(
            timestamp(time),
            fallback_timestamp(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_710_493_200),
                false,
            )
        );
    }

    #[test]
    fn kind_labels() {
        assert_eq!(kind(true, "Windows"), "文件夹");
        assert_eq!(kind(false, "a.jpg"), "JPG 文件");
        assert_eq!(kind(false, "README"), "文件");
    }

    #[test]
    fn durations_use_hours_minutes_seconds_and_blank_when_absent() {
        assert_eq!(duration(0), "");
        assert_eq!(duration(10_000_000), "00:00:01");
        assert_eq!(duration(205 * 10_000_000), "00:03:25");
        assert_eq!(duration((3 * 3600 + 4 * 60 + 5) * 10_000_000), "03:04:05");
    }

    #[test]
    fn resolution_matches_the_native_pane_text() {
        assert_eq!(resolution(2560, 1600), "2560 x 1600");
        assert_eq!(resolution(1024, 768), "1024 x 768");
    }

    #[test]
    fn drive_capacity_uses_whole_gigabytes() {
        let gb = 1024u64 * 1024 * 1024;
        assert_eq!(
            capacity_line(110 * gb, 231 * gb),
            "110 GB 可用，共 231 GB"
        );
        assert_eq!(
            capacity_line(117 * gb + gb * 3 / 4, 231 * gb + gb * 3 / 4),
            "117 GB 可用，共 231 GB"
        );
        // 小于 1 GB 的卷退回字节 / KB 格式，避免显示 "0 GB 可用"
        assert_eq!(capacity_line(0, 512), "0 字节 可用，共 512 字节");
    }
}
