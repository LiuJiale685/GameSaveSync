// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 仓库协议常量与校验。

use thiserror::Error;

/// 本机支持的仓库协议版本（对应 repo.json 的 schemaVersion）。
pub const SCHEMA_VERSION: i32 = 20;

/// 应用标识名。
pub const APPLICATION_NAME: &str = "Everkeep";

/// 仓库根协议目录名。
pub const VAULT_DIR_NAME: &str = "EverkeepVault";

/// SHA256 十六进制小写长度。
pub const SHA256_HEX_LEN: usize = 64;

/// 校验 manifest/commit 中引用的哈希格式：64 位小写十六进制。
pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == SHA256_HEX_LEN && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 仓库 schema 版本不匹配错误（T19）。
#[derive(Debug, Error)]
pub enum RepoSchemaError {
    /// schemaVersion 与本机不匹配。
    #[error("仓库文件 {context} 的 schemaVersion={actual} 与本机支持的版本 {expected} 不匹配，已拒绝操作。")]
    Unsupported {
        /// 上下文（如 key）。
        context: String,
        /// 文件中的版本。
        actual: i32,
        /// 本机版本。
        expected: i32,
    },
    /// JSON 内容无法解析或缺少必要字段。
    #[error("仓库文件 {context} 内容无法解析：{reason}")]
    Parse {
        /// 上下文（如 key）。
        context: String,
        /// 解析失败原因。
        reason: String,
    },
}

/// 仓库完整性/依赖缺失错误。
#[derive(Debug, Error)]
pub enum RepoIntegrityError {
    /// 内容哈希与声明不符。
    #[error("{0}")]
    HashMismatch(String),
    /// 文件缺失。
    #[error("{0}")]
    Missing(String),
    /// 其他完整性错误。
    #[error("{0}")]
    Other(String),
}

/// 校验 schemaVersion；不匹配时返回错误（T19）。
pub fn ensure_supported_schema_version(schema_version: i32, context: &str) -> Result<(), RepoSchemaError> {
    if schema_version != SCHEMA_VERSION {
        return Err(RepoSchemaError::Unsupported {
            context: context.to_owned(),
            actual: schema_version,
            expected: SCHEMA_VERSION,
        });
    }
    Ok(())
}
