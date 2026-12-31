// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 同步引擎层错误类型。

use ek_core::protocol::RepoIntegrityError;
use ek_snapshot::SnapshotError;
use ek_storage::StoreError;
use thiserror::Error;

/// 同步层错误（统一封装各下层错误）。
#[derive(Debug, Error)]
pub enum SyncError {
    /// 存储层错误。
    #[error(transparent)]
    Store(#[from] StoreError),
    /// 快照层错误。
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    /// 完整性错误。
    #[error(transparent)]
    Integrity(#[from] RepoIntegrityError),
    /// 文件系统错误。
    #[error(transparent)]
    Fs(#[from] ek_fs::FsError),
    /// 本地数据错误。
    #[error("本地数据错误: {0}")]
    Data(#[from] ek_data::DataError),
    /// IO 错误。
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    /// JSON 错误。
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
    /// 存档相对路径非法。
    #[error(transparent)]
    Path(#[from] ek_core::path::PathError),
    /// 业务/状态错误（例如游戏运行中拒绝切换、未绑定仓库等）。
    #[error("{0}")]
    Message(String),
}

impl SyncError {
    /// 构造业务错误。
    pub fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}
