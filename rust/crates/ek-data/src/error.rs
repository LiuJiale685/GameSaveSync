// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-data 错误类型。

use thiserror::Error;

/// 本地数据层错误。
#[derive(Debug, Error)]
pub enum DataError {
    /// SQLite 错误。
    #[error("SQLite 错误: {0}")]
    Sql(#[from] rusqlite::Error),
    /// IO 错误。
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    /// JSON 错误。
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
    /// 数据校验失败。
    #[error("数据错误: {0}")]
    Validation(String),
    /// 记录不存在。
    #[error("记录不存在: {0}")]
    NotFound(String),
}
