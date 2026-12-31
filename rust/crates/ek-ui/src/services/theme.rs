// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 外观主题（对应 .NET ThemeService.cs）：
//! 跟随系统 / 浅色 / 深色三档；系统深色读取
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`（0=深色）。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};

/// 外观主题选项（与设置值 0/1/2 对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppTheme {
    /// 跟随系统。
    #[default]
    System = 0,
    /// 浅色。
    Light = 1,
    /// 深色。
    Dark = 2,
}

impl AppTheme {
    /// 由设置值还原（未知值按跟随系统）。
    #[cfg(test)]
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Light,
            2 => Self::Dark,
            _ => Self::System,
        }
    }

    /// 转为设置值。
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    /// 解析设置字符串（兼容 "0"/"1"/"2" 以及 "System"/"Light"/"Dark"）。
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "1" | "light" => Self::Light,
            "2" | "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// 持久化字符串形式。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// 界面显示名（设置页下拉框与当前值展示使用）。
    #[allow(dead_code)]
    pub fn display_name(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }

    /// 实际生效是否深色（System 时按系统设置判定，读取失败按浅色）。
    pub fn is_dark_effective(self) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => is_system_dark(),
        }
    }
}

/// 转 UTF-16 并追加 NUL。
fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// 读取系统“应用使用深色模式”（读取失败按浅色）。
pub fn is_system_dark() -> bool {
    let path = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let mut key = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(path.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return false;
    }
    let name = to_wide("AppsUseLightTheme");
    let mut value_type = REG_VALUE_TYPE(0);
    let mut data = [0u8; 4];
    let mut data_len = data.len() as u32;
    let result = unsafe {
        RegQueryValueExW(
            key,
            windows::core::PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(data.as_mut_ptr()),
            Some(&mut data_len),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    if result != ERROR_SUCCESS {
        return false;
    }
    let value = u32::from_le_bytes(data);
    value == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_round_trip() {
        for theme in [AppTheme::System, AppTheme::Light, AppTheme::Dark] {
            assert_eq!(AppTheme::parse(theme.as_str()), theme);
            assert_eq!(AppTheme::from_i32(theme.as_i32()), theme);
        }
        assert_eq!(AppTheme::parse("dark"), AppTheme::Dark);
        assert_eq!(AppTheme::parse("1"), AppTheme::Light);
        assert_eq!(AppTheme::parse("garbage"), AppTheme::System);
    }

    #[test]
    fn effective_dark_follows_explicit_choice() {
        assert!(AppTheme::Dark.is_dark_effective());
        assert!(!AppTheme::Light.is_dark_effective());
    }
}
