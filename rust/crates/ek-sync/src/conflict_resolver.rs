// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 冲突解决器（方案 §7.4）：
//! - KeepLocal：本机当前存档记为多父收敛 Commit，保留远端并行版本；
//! - UseRemote：先备份本机，再应用所选远端版本，再发布收敛 Commit；
//! - KeepBothToTemp：分别导出本机与各远端版本到临时目录供用户检查。

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use ek_core::local::{ConflictRecord, ConflictResolution, ConflictStatusValue};
use ek_core::models::CommitInfo;
use ek_core::protocol::RepoIntegrityError;
use ek_data::db::SqliteDatabase;
use ek_data::repositories::{AppliedVersionsRepository, ConflictRepository};
use ek_fs::FileScanner;
use ek_snapshot::SnapshotBuilder;
use ek_storage::{RepoFileService, RepositoryStore};

use crate::commit_manager::CommitManager;
use crate::error::SyncError;
use crate::restore_manager::RestoreManager;

/// 冲突处理结果。
#[derive(Debug, Clone)]
pub struct ResolutionResult {
    /// 是否成功。
    pub success: bool,
    /// 人类可读消息。
    pub message: String,
    /// 新发布的收敛/备份 Commit。
    pub new_commit: Option<CommitInfo>,
    /// KeepBothToTemp 导出目录列表。
    pub temp_export_paths: Vec<String>,
}

impl ResolutionResult {
    fn ok(message: impl Into<String>, new_commit: Option<CommitInfo>) -> Self {
        Self {
            success: true,
            message: message.into(),
            new_commit,
            temp_export_paths: Vec::new(),
        }
    }

    fn fail(message: impl Into<String>) -> Self {
        Self {
            success: false,
            message: message.into(),
            new_commit: None,
            temp_export_paths: Vec::new(),
        }
    }
}

/// 冲突解决器（注入导出根目录，避免污染真实 %LOCALAPPDATA%）。
pub struct ConflictResolver<S: RepositoryStore> {
    repo_files: RepoFileService<S>,
    snapshot_builder: SnapshotBuilder<S>,
    commits: CommitManager<S>,
    restore_manager: RestoreManager<S>,
    /// 导出根目录（KeepBothToTemp 使用）。
    export_root: PathBuf,
}

impl<S: RepositoryStore + Clone> ConflictResolver<S> {
    /// 创建冲突解决器。
    pub fn new(
        repo_files: RepoFileService<S>,
        snapshot_builder: SnapshotBuilder<S>,
        commits: CommitManager<S>,
        restore_manager: RestoreManager<S>,
        export_root: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repo_files,
            snapshot_builder,
            commits,
            restore_manager,
            export_root: export_root.into(),
        }
    }

    /// 解决指定冲突；成功时把冲突状态置为 Resolved 并更新已应用版本。
    pub fn resolve(
        &self,
        db: &SqliteDatabase,
        conflict: &ConflictRecord,
        resolution: ConflictResolution,
        selected_remote_commit_id: Option<&str>,
        device_id: &str,
        save_path: &Path,
    ) -> ResolutionResult {
        let result = match resolution {
            ConflictResolution::KeepLocal => self.keep_local(db, conflict, device_id, save_path),
            ConflictResolution::UseRemote => {
                self.use_remote(db, conflict, selected_remote_commit_id, device_id, save_path)
            }
            ConflictResolution::KeepBothToTemp => self.keep_both_to_temp(conflict, save_path),
        };
        if result.success && resolution != ConflictResolution::KeepBothToTemp {
            let _ = ConflictRepository::new(db)
                .update_status(&conflict.conflict_id, ConflictStatusValue::Resolved);
        }
        result
    }

    /// 保留本机版本：将本机当前存档创建为多父收敛 Commit。
    fn keep_local(
        &self,
        db: &SqliteDatabase,
        conflict: &ConflictRecord,
        device_id: &str,
        save_path: &Path,
    ) -> ResolutionResult {
        let mut parent_ids: Vec<String> = Vec::new();
        push_unique(&mut parent_ids, conflict.remote_commit_ids.iter().cloned());
        if let Some(local) = &conflict.local_commit_id {
            push_unique(&mut parent_ids, std::iter::once(local.clone()));
        }
        match self.commits.create_commit(
            &conflict.game_id,
            device_id,
            save_path,
            &parent_ids,
            "冲突处理：保留本机版本（合并父版本）",
        ) {
            Ok(commit) => {
                let _ = AppliedVersionsRepository::new(db).set(
                    &conflict.game_id,
                    &commit.commit_id,
                    &commit.manifest_hash,
                );
                let short = short_id(&commit.commit_id);
                ResolutionResult::ok(
                    format!("本机版本已保存为新 Commit {short}…，与远端并行版本收敛。"),
                    Some(commit),
                )
            }
            Err(err) => ResolutionResult::fail(format!("保留本机版本失败: {err}")),
        }
    }

    /// 使用云端版本：先备份本机，再应用所选远端版本，再发布收敛 Commit。
    fn use_remote(
        &self,
        db: &SqliteDatabase,
        conflict: &ConflictRecord,
        selected_remote_commit_id: Option<&str>,
        device_id: &str,
        save_path: &Path,
    ) -> ResolutionResult {
        let Some(selected) = selected_remote_commit_id.filter(|s| !s.is_empty()) else {
            return ResolutionResult::fail("使用云端版本必须先选择要应用的远端 Commit。");
        };

        // 备份本机当前存档
        let backup_parents: Vec<String> = conflict
            .local_commit_id
            .as_ref()
            .map(|id| vec![id.clone()])
            .unwrap_or_default();
        let backup = match self.commits.create_commit(
            &conflict.game_id,
            device_id,
            save_path,
            &backup_parents,
            "冲突处理：应用远端版本前的本机备份",
        ) {
            Ok(c) => c,
            Err(err) => return ResolutionResult::fail(format!("备份本机存档失败: {err}")),
        };

        // 应用所选远端版本
        match self
            .restore_manager
            .apply_commit(db, &conflict.game_id, selected, save_path)
        {
            Ok(r) if r.success => {}
            Ok(r) => {
                return ResolutionResult::fail(format!(
                    "应用远端版本失败: {}",
                    r.error.unwrap_or_default()
                ));
            }
            Err(err) => return ResolutionResult::fail(format!("应用远端版本失败: {err}")),
        }

        // 远端 Commit 的 manifestHash
        let target = self
            .repo_files
            .list_commits(&conflict.game_id)
            .ok()
            .and_then(|commits| {
                commits
                    .into_iter()
                    .find(|c| c.commit_id.eq_ignore_ascii_case(selected))
            });
        let Some(target) = target else {
            return ResolutionResult::fail(format!(
                "Commit {selected} 不存在（game {}）。",
                conflict.game_id
            ));
        };

        // 收敛 Commit 的父：备份 + 所选远端
        let parents: Vec<String> = vec![backup.commit_id.clone(), target.commit_id.clone()];
        let converge = match self.commits.create_commit_referencing_existing_manifest(
            &conflict.game_id,
            device_id,
            &target.manifest_hash,
            &parents,
            "冲突处理：采用云端版本（收敛父版本）",
        ) {
            Ok(c) => c,
            Err(err) => return ResolutionResult::fail(format!("发布收敛 Commit 失败: {err}")),
        };

        let _ = AppliedVersionsRepository::new(db).set(
            &conflict.game_id,
            &converge.commit_id,
            &converge.manifest_hash,
        );

        let short = short_id(&backup.commit_id);
        ResolutionResult::ok(
            format!("已备份本机版本 {short}… 并应用云端选定版本，冲突已收敛。"),
            Some(converge),
        )
    }

    /// 分别导出本机与各远端版本到 `export_root/<conflictId>/`。
    fn keep_both_to_temp(&self, conflict: &ConflictRecord, save_path: &Path) -> ResolutionResult {
        let export_dir = self.export_root.join(&conflict.conflict_id);
        let local_dir = export_dir.join("local-current");
        if let Err(err) = copy_directory_skipping_reparse(save_path, &local_dir) {
            return ResolutionResult::fail(format!("导出本机版本失败: {err}"));
        }

        let mut paths = vec![local_dir.to_string_lossy().to_string()];

        for remote_id in &conflict.remote_commit_ids {
            let manifest =
                match self.repo_files.try_read_manifest_by_commit(&conflict.game_id, remote_id) {
                    Ok(Some(m)) => m,
                    Ok(None) => continue,
                    Err(err) => {
                        return ResolutionResult::fail(format!("读取远端版本清单失败: {err}"));
                    }
                };
            let target_dir = export_dir.join(format!("remote-{}", short_id(remote_id)));
            if let Err(err) = self.export_manifest(&manifest, &target_dir) {
                return ResolutionResult::fail(format!("导出远端版本 {remote_id} 失败: {err}"));
            }
            paths.push(target_dir.to_string_lossy().to_string());
        }

        let mut result = ResolutionResult::ok(
            format!("各版本已导出到 {}", export_dir.display()),
            None,
        );
        result.temp_export_paths = paths;
        result
    }

    /// 按 Manifest 从 ObjectStore 读取并导出。
    fn export_manifest(
        &self,
        manifest: &ek_core::models::Manifest,
        target_dir: &Path,
    ) -> Result<(), SyncError> {
        let object_store = self.snapshot_builder.object_store();
        for entry in &manifest.files {
            let dst = target_dir.join(entry.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut reader = object_store.open_read(&entry.sha256)?;
            let mut bytes = Vec::with_capacity(entry.size.max(0) as usize);
            reader.read_to_end(&mut bytes)?;
            fs::write(&dst, &bytes)?;
        }
        Ok(())
    }
}

/// 递归复制目录（跳过 ReparsePoint，忽略不可访问文件）。
fn copy_directory_skipping_reparse(src: &Path, dst: &Path) -> Result<(), SyncError> {
    if !src.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst)?;
    let files = FileScanner::scan(src)?;
    for file in files {
        let target = dst.join(file.relative_path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let _ = fs::copy(&file.full_path, &target);
    }
    Ok(())
}

/// 去重追加（忽略大小写）。
fn push_unique(target: &mut Vec<String>, items: impl Iterator<Item = String>) {
    let mut seen: HashSet<String> = target.iter().map(|s| s.to_ascii_lowercase()).collect();
    for item in items {
        if seen.insert(item.to_lowercase()) {
            target.push(item);
        }
    }
}

/// Commit ID 前 8 位（用于消息与目录名）。
pub fn short_id(commit_id: &str) -> String {
    commit_id.chars().take(8).collect()
}

/// 判定冲突状态（供调用方使用）。
#[allow(dead_code)]
pub fn is_open(status: ConflictStatusValue) -> bool {
    status == ConflictStatusValue::Open
}

/// 完整性错误辅助（保持错误语义统一）。
#[allow(dead_code)]
fn integrity_err(msg: impl Into<String>) -> SyncError {
    SyncError::Integrity(RepoIntegrityError::Other(msg.into()))
}
