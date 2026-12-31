// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! UTC 时间字符串工具。所有仓库文件中的时间统一使用
//! `yyyy-MM-ddTHH:mm:ssZ`，保证确定性序列化。

use time::{OffsetDateTime, PrimitiveDateTime, format_description::FormatItem, macros::format_description};

/// 仓库统一 UTC 格式（RFC3339 秒级，`Z` 结尾）。
const UTC_FORMAT: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");

/// 当前 UTC 时间字符串。
pub fn now_utc() -> String {
    format_utc(OffsetDateTime::now_utc())
}

/// 按统一格式格式化 UTC 时间。
pub fn format_utc(value: OffsetDateTime) -> String {
    value
        .to_offset(time::UtcOffset::UTC)
        .format(UTC_FORMAT)
        .unwrap_or_default()
}

/// 尝试按统一格式解析时间字符串。
pub fn try_parse_utc(value: &str) -> Option<OffsetDateTime> {
    PrimitiveDateTime::parse(value, UTC_FORMAT)
        .ok()
        .map(|dt| dt.assume_utc())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_and_parse_roundtrip() {
        let text = "2026-01-02T03:04:05Z";
        let parsed = try_parse_utc(text).expect("应能解析 UTC 字符串");
        assert_eq!(format_utc(parsed), text);
    }

    #[test]
    fn now_utc_has_expected_shape() {
        let text = now_utc();
        assert_eq!(text.len(), 20);
        assert!(text.ends_with('Z'));
        assert!(try_parse_utc(&text).is_some());
    }

    #[test]
    fn invalid_text_rejected() {
        assert!(try_parse_utc("2026-01-02 03:04:05").is_none());
        assert!(try_parse_utc("").is_none());
    }
}
