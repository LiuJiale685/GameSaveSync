// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 通用格式化工具（对应 .NET FormatUtil.cs）。

use ek_core::time_util::try_parse_utc;
use time::OffsetDateTime;

/// 短 ID：取前 `len` 位；空返回 "—"。
pub fn short_id(id: &str, len: usize) -> String {
    if id.is_empty() {
        return "—".to_owned();
    }
    id.chars().take(len).collect()
}

/// 把 UTC 时间文本格式化成本地 `yyyy-MM-dd HH:mm:ss`；解析失败返回 "—"。
pub fn format_utc_timestamp(text: &str) -> String {
    let Some(parsed) = try_parse_utc(text) else {
        return "—".to_owned();
    };
    format_local_datetime(parsed)
}

/// 把 OffsetDateTime（UTC）转本地时区并格式化为 `yyyy-MM-dd HH:mm:ss`。
pub fn format_local_datetime(utc: OffsetDateTime) -> String {
    let local_offset = local_utc_offset_seconds();
    let local = utc.to_offset(time::UtcOffset::from_whole_seconds(local_offset).unwrap_or(time::UtcOffset::UTC));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local.year(),
        local.month() as u8,
        local.day(),
        local.hour(),
        local.minute(),
        local.second()
    )
}

/// 字节数格式化（B/KB/MB/GB/TB，一位小数）。
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit_index = 0usize;
    while value >= 1024.0 && unit_index < UNITS.len() - 1 {
        value /= 1024.0;
        unit_index += 1;
    }
    if unit_index == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{value:.1} {}", UNITS[unit_index])
    }
}

/// 时长秒格式化（对应 .NET FormatDuration）。
pub fn format_duration(seconds: i64) -> String {
    if seconds < 0 {
        return "—".to_owned();
    }
    if seconds < 60 {
        return format!("{seconds} 秒");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes} 分");
    }
    let hours = minutes / 60;
    let remain_minutes = minutes % 60;
    if remain_minutes == 0 {
        format!("{hours} 小时")
    } else {
        format!("{hours} 小时 {remain_minutes} 分")
    }
}

/// 读取本地时区相对 UTC 的偏移秒数（默认东八区）。
#[cfg(windows)]
fn local_utc_offset_seconds() -> i32 {
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    /// GetTimeZoneInformation 返回值：2 表示当前处于夏令时。
    const TIME_ZONE_ID_DAYLIGHT_VALUE: u32 = 2;
    unsafe {
        let mut tz = TIME_ZONE_INFORMATION::default();
        let status = GetTimeZoneInformation(&mut tz);
        let bias = if status == TIME_ZONE_ID_DAYLIGHT_VALUE {
            tz.Bias + tz.DaylightBias
        } else {
            tz.Bias + tz.StandardBias
        };
        // Bias 是“本地时间 = UTC - Bias”，故偏移为 -bias 分钟。
        (-bias) * 60
    }
}

#[cfg(not(windows))]
fn local_utc_offset_seconds() -> i32 {
    8 * 3600
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_id_and_bytes() {
        assert_eq!(short_id("", 8), "—");
        assert_eq!(short_id("abcdefghijkl", 4), "abcd");
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MB");
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(format_duration(-1), "—");
        assert_eq!(format_duration(0), "0 秒");
        assert_eq!(format_duration(59), "59 秒");
        assert_eq!(format_duration(60), "1 分");
        assert_eq!(format_duration(3600), "1 小时");
        assert_eq!(format_duration(3660), "1 小时 1 分");
        assert_eq!(format_duration(7200 + 120), "2 小时 2 分");
    }
}
