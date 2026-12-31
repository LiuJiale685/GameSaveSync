// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! Commit 管理（方案 §5.1 发布顺序）：
//! 快照 → Object → Manifest → 校验依赖完整 → 最后发布 Commit → 更新本地状态。

use std::path::Path;

use ek_core::models::CommitInfo;
use ek_core::protocol::RepoIntegrityError;
use ek_core::time_util::now_utc;
use ek_snapshot::SnapshotBuilder;
use ek_storage::{RepoFileService, RepositoryStore};
use uuid::Uuid;

use crate::error::SyncError;

/// Commit 管理器：负责构建快照并发布 Commit。
pub struct CommitManager<S: RepositoryStore> {
    repo_files: RepoFileService<S>,
    snapshot_builder: SnapshotBuilder<S>,
}

impl<S: RepositoryStore + Clone> Clone for CommitManager<S> {
    fn clone(&self) -> Self {
        Self {
            repo_files: self.repo_files.clone(),
            snapshot_builder: self.snapshot_builder.clone(),
        }
    }
}

impl<S: RepositoryStore + Clone> CommitManager<S> {
    /// 使用共享的存储（内部克隆句柄）、元数据服务与快照构建器创建。
    pub fn new(
        repo_files: RepoFileService<S>,
        snapshot_builder: SnapshotBuilder<S>,
    ) -> Self {
        Self {
            repo_files,
            snapshot_builder,
        }
    }

    /// 为当前游戏目录创建新 Commit（方案 §5.1）。
    /// `parent_ids` 由调用方决定（正常提交 = 基线；冲突收敛 = 多个父版本）。
    pub fn create_commit(
        &self,
        game_id: &str,
        device_id: &str,
        save_path: impl AsRef<Path>,
        parent_ids: &[String],
        message: &str,
    ) -> Result<CommitInfo, SyncError> {
        // 1-3. 稳定快照 + SHA256 + 写入缺失 Object（SnapshotBuilder 内部完成）
        let snapshot = self.snapshot_builder.build(save_path, game_id)?;

        // 4. 写入 Manifest（返回规范化 manifestHash）
        let manifest_hash = self
            .repo_files
            .write_manifest(game_id, &snapshot.manifest)?;

        // 5. 校验 Manifest 引用的 Object 完整存在（Build 已做；此处复核）
        self.snapshot_builder
            .verify_manifest_objects(&snapshot.manifest, false)?;

        // 6. 最后发布 Commit（不可变、UUID 命名）
        let commit = CommitInfo {
            schema_version: ek_core::protocol::SCHEMA_VERSION,
            commit_id: Uuid::new_v4().hyphenated().to_string(),
            game_id: game_id.to_owned(),
            device_id: device_id.to_owned(),
            parent_ids: parent_ids.to_vec(),
            manifest_hash,
            created_at_utc: now_utc(),
            message: Some(message.to_owned()),
        };
        self.repo_files.publish_commit(&commit)?;

        tracing::info!(
            "已发布 Commit {}（game {}，新对象 {}，复用 {}）",
            commit.commit_id,
            game_id,
            snapshot.new_object_count,
            snapshot.reused_object_count
        );

        Ok(commit)
    }

    /// 创建指向已有 Manifest 的恢复/收敛 Commit（方案 §8.3：回滚也是新版本）。
    /// 不重新构建快照，直接复用目标 Manifest。
    pub fn create_commit_referencing_existing_manifest(
        &self,
        game_id: &str,
        device_id: &str,
        manifest_hash: &str,
        parent_ids: &[String],
        message: &str,
    ) -> Result<CommitInfo, SyncError> {
        let manifest = self
            .repo_files
            .try_read_manifest(game_id, manifest_hash)?
            .ok_or_else(|| {
                RepoIntegrityError::Missing(format!(
                    "Manifest {manifest_hash} 不存在，无法创建引用它的 Commit。"
                ))
            })?;

        self.snapshot_builder
            .verify_manifest_objects(&manifest, false)?;

        let commit = CommitInfo {
            schema_version: ek_core::protocol::SCHEMA_VERSION,
            commit_id: Uuid::new_v4().hyphenated().to_string(),
            game_id: game_id.to_owned(),
            device_id: device_id.to_owned(),
            parent_ids: parent_ids.to_vec(),
            manifest_hash: manifest_hash.to_owned(),
            created_at_utc: now_utc(),
            message: Some(message.to_owned()),
        };
        self.repo_files.publish_commit(&commit)?;
        Ok(commit)
    }

    /// 获取元数据服务引用。
    pub fn repo_files(&self) -> &RepoFileService<S> {
        &self.repo_files
    }

    /// 获取快照构建器引用。
    pub fn snapshot_builder(&self) -> &SnapshotBuilder<S> {
        &self.snapshot_builder
    }
}
