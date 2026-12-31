// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 应用数据根目录解析（%LOCALAPPDATA%/Everkeep）。
//! 允许通过环境变量 EVERKEEP_LOCAL_APPDATA 覆盖（便于测试/便携运行，不污染真实用户目录）。

use std::path::PathBuf;

/// 本地应用数据根目录（%LOCALAPPDATA%）。
pub fn local_app_data_root() -> PathBuf {
    if let Some(custom) = std::env::var_os("EVERKEEP_LOCAL_APPDATA") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// Everkeep 数据目录（%LOCALAPPDATA%/Everkeep）。
pub fn everkeep_root() -> PathBuf {
    local_app_data_root().join("Everkeep")
}
