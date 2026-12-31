// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! Object 存储管理（方案 §3.4 / 4.2）：按内容 SHA256 存取文件对象，文件级去重。

use std::fs::File;
use std::io::Read;

use ek_core::{json, paths, protocol::RepoIntegrityError};
use ek_storage::{RepositoryStore, StoreError};
use thiserror::Error;

/// 快照层错误。
#[derive(Debug, Error)]
pub enum SnapshotError {
    /// IO 错误。
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    /// 文件系统错误。
    #[error(transparent)]
    Fs(#[from] ek_fs::FsError),
    /// 存储错误。
    #[error(transparent)]
    Store(#[from] StoreError),
    /// 完整性错误。
    #[error(transparent)]
    Integrity(#[from] RepoIntegrityError),
    /// JSON 序列化错误。
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
    /// 文件持续变化或不可读。
    #[error("文件持续变化或不可读: {0}")]
    UnstableFile(String),
}

/// Object 完整性校验结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectVerifyResult {
    /// 存在且合法。
    Ok,
    /// 缺失。
    Missing,
    /// 大小不匹配。
    SizeMismatch,
    /// 内容哈希不匹配。
    HashMismatch,
}

/// 内容寻址 Object 存储管理。
pub struct ObjectStore<S: RepositoryStore> {
    store: S,
}

impl<S: RepositoryStore + Clone> Clone for ObjectStore<S> {
    fn clone(&self) -> Self {
        Self {
            store: self.store.clone(),
        }
    }
}

impl<S: RepositoryStore> ObjectStore<S> {
    /// 使用给定仓库存储创建。
    pub fn new(store: S) -> Self {
        Self { store }
    }

    /// 获取底层存储引用。
    pub fn store(&self) -> &S {
        &self.store
    }

    /// 对象是否已存在于仓库。
    pub fn exists(&self, sha256: &str) -> Result<bool, SnapshotError> {
        let key = paths::object_key(sha256).map_err(|e| StoreError::InvalidSha256(e))?;
        Ok(self.store.exists(&key)?)
    }

    /// 读取对象内容流。
    pub fn open_read(&self, sha256: &str) -> Result<Box<dyn Read + Send>, SnapshotError> {
        let key = paths::object_key(sha256).map_err(|e| StoreError::InvalidSha256(e))?;
        Ok(self.store.open_read(&key)?)
    }

    /// 获取对象大小（不存在返回 None）。
    pub fn get_size(&self, sha256: &str) -> Result<Option<u64>, SnapshotError> {
        let key = paths::object_key(sha256).map_err(|e| StoreError::InvalidSha256(e))?;
        Ok(self.store.get_size(&key)?)
    }

    /// 确保对象存在（方案 §3.4）：
    /// 已存在时校验大小后复用；不存在时从源文件读取并写入（哈希校验 + 原子改名由存储层保证）。
    /// 返回该对象的 sha256。
    pub fn ensure_object(
        &self,
        source_path: &std::path::Path,
        sha256: &str,
        expected_size: u64,
    ) -> Result<String, SnapshotError> {
        let key = paths::object_key(sha256).map_err(|e| StoreError::InvalidSha256(e))?;
        if let Some(existing_size) = self.store.get_size(&key)? {
            if existing_size != expected_size {
                return Err(SnapshotError::Integrity(RepoIntegrityError::Other(format!(
                    "Object {sha256} 大小不匹配：仓库 {existing_size}，源文件 {expected_size}。"
                ))));
            }
            return Ok(sha256.to_owned());
        }

        let mut file = File::open(source_path)?;
        let mut content = Vec::with_capacity(expected_size as usize);
        file.read_to_end(&mut content)?;
        self.store.put_immutable(&key, &content, sha256)?;
        Ok(sha256.to_owned())
    }

    /// 校验对象完整性：先比大小，再（verify_hash=true 时）完整 SHA256 校验（方案 §5.2 / T05）。
    pub fn verify_object(
        &self,
        sha256: &str,
        expected_size: u64,
        verify_hash: bool,
    ) -> Result<ObjectVerifyResult, SnapshotError> {
        let key = paths::object_key(sha256).map_err(|e| StoreError::InvalidSha256(e))?;
        if !self.store.exists(&key)? {
            return Ok(ObjectVerifyResult::Missing);
        }
        let size = self.store.get_size(&key)?;
        if size != Some(expected_size) {
            return Ok(ObjectVerifyResult::SizeMismatch);
        }
        if !verify_hash {
            return Ok(ObjectVerifyResult::Ok);
        }
        let mut reader = self.store.open_read(&key)?;
        let actual = ek_fs::FileHasher::compute_sha256_from_reader(&mut reader)
            .map_err(|e| SnapshotError::Fs(e))?;
        Ok(if actual == sha256 {
            ObjectVerifyResult::Ok
        } else {
            ObjectVerifyResult::HashMismatch
        })
    }

    /// 统计 objects 目录的对象数量与总体积（方案 §13.3 UI 统计需求）。
    pub fn get_stats(&self) -> Result<(usize, u64), SnapshotError> {
        let keys = self.store.list(paths::OBJECTS_PREFIX)?;
        let mut total: u64 = 0;
        for key in &keys {
            total += self.store.get_size(key)?.unwrap_or(0);
        }
        Ok((keys.len(), total))
    }

    /// 取出底层存储。
    pub fn into_store(self) -> S {
        self.store
    }
}

/// 供测试使用的内容哈希（与 json::sha256_hex 一致）。
pub fn sha256_of(bytes: &[u8]) -> String {
    json::sha256_hex(bytes)
}
