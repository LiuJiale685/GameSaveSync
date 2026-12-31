// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 同步引擎（方案 §5.3 / 7.3）：扫描仓库、校验远端版本依赖、
//! 结合本地状态给出同步决策。绝不静默覆盖用户当前存档。

use std::collections::HashMap;
use std::path::Path;

use ek_core::commit_graph::{self};
use ek_core::local::{
    AppliedVersionRecord, ConflictRecord, ConflictStatusValue, LocalDirectoryState, SyncStatus,
};
use ek_core::models::CommitInfo;
use ek_core::protocol::RepoIntegrityError;
use ek_core::time_util::{now_utc, try_parse_utc};
use ek_data::db::SqliteDatabase;
use ek_data::repositories::{
    AppliedVersionsRepository, CommitCacheRepository, ConflictRepository,
};
use ek_fs::{FileHasher, FileScanner};
use ek_snapshot::SnapshotBuilder;
use ek_storage::{RepoFileService, RepositoryStore};
use uuid::Uuid;

use crate::error::SyncError;
use crate::process::GameProcessChecker;
use crate::restore_manager::RestoreManager;

/// 单游戏同步报告/决策（方案 §7.3 条件表）。
#[derive(Debug, Clone)]
pub struct GameSyncReport {
    /// 共享 gameId。
    pub game_id: String,
    /// 同步状态。
    pub status: SyncStatus,
    /// 当前全部有效 Head。
    pub heads: Vec<CommitInfo>,
    /// 依赖未到齐、等待同步的 Commit。
    pub waiting_commits: Vec<CommitInfo>,
    /// 本地目录状态。
    pub local_state: LocalDirectoryState,
    /// 上次已应用的 Commit ID。
    pub last_applied_commit_id: Option<String>,
    /// 建议自动应用的远端 Commit（单一 Head 且本地干净等条件满足）。
    pub auto_apply_candidate: Option<CommitInfo>,
    /// 触发冲突的 Head 集合。
    pub conflict_heads: Vec<CommitInfo>,
    /// 人类可读消息。
    pub message: String,
}

/// 同步引擎。
pub struct SyncEngine<S: RepositoryStore> {
    repo_files: RepoFileService<S>,
    snapshot_builder: SnapshotBuilder<S>,
    restore_manager: RestoreManager<S>,
    process_checker: std::sync::Arc<dyn GameProcessChecker>,
}

impl<S: RepositoryStore + Clone> SyncEngine<S> {
    /// 创建同步引擎。
    pub fn new(
        repo_files: RepoFileService<S>,
        snapshot_builder: SnapshotBuilder<S>,
        restore_manager: RestoreManager<S>,
        process_checker: std::sync::Arc<dyn GameProcessChecker>,
    ) -> Self {
        Self {
            repo_files,
            snapshot_builder,
            restore_manager,
            process_checker,
        }
    }

    /// 扫描指定游戏的仓库状态并给出同步决策。
    pub fn scan_game(
        &self,
        db: &SqliteDatabase,
        game_id: &str,
        save_path: &str,
        process_names: Option<&[String]>,
        executable_path: Option<&str>,
    ) -> Result<GameSyncReport, SyncError> {
        // 1. 扫描仓库全部 Commit（跨设备）并缓存
        let commits = self.repo_files.list_commits(game_id)?;
        let commit_cache = CommitCacheRepository::new(db);
        for c in &commits {
            commit_cache.upsert(c, false)?;
        }

        let graph = commit_graph::analyze(&commits);
        let applied = AppliedVersionsRepository::new(db).get(game_id)?;

        let mut waiting: Vec<CommitInfo> = Vec::new();
        let mut verified_heads: Vec<CommitInfo> = Vec::new();

        // 2. 校验每个 Head 的依赖完整性：Manifest 存在 + Object 齐（大小校验）
        for head in &graph.heads {
            let manifest = self
                .repo_files
                .try_read_manifest(game_id, &head.manifest_hash)?;
            let Some(manifest) = manifest else {
                waiting.push(head.clone());
                continue;
            };
            let broken = self.snapshot_builder.find_broken_objects(&manifest, false)?;
            if !broken.is_empty() {
                waiting.push(head.clone());
            } else {
                verified_heads.push(head.clone());
            }
        }

        // 父版本未到齐的 Commit 也计入等待
        for node in &graph.pending_nodes {
            waiting.push(node.commit.clone());
        }

        // 3. 本地状态判断
        let local_state = self.evaluate_local_state(db, game_id, applied.as_ref(), save_path)?;

        // 4. 游戏运行检查（T08：运行期间禁止自动覆盖）
        let game_running = process_names
            .filter(|p| !p.is_empty())
            .is_some_and(|p| self.process_checker.is_any_running(p, executable_path));

        let mut report = GameSyncReport {
            game_id: game_id.to_owned(),
            status: SyncStatus::LocalSnapshotReady,
            heads: graph.heads.clone(),
            waiting_commits: waiting.clone(),
            local_state,
            last_applied_commit_id: applied.as_ref().map(|a| a.commit_id.clone()),
            auto_apply_candidate: None,
            conflict_heads: Vec::new(),
            message: String::new(),
        };

        if game_running {
            report.status = if !verified_heads.is_empty()
                && !are_heads_equal_to_applied(&verified_heads, applied.as_ref())
            {
                SyncStatus::ConflictDetected
            } else {
                SyncStatus::LocalSnapshotReady
            };
            report.conflict_heads = verified_heads;
            report.message = "游戏正在运行，延迟应用，禁止覆盖存档。".to_owned();
            return Ok(report);
        }

        if !waiting.is_empty() {
            report.status = SyncStatus::WaitingForFiles;
            report.message =
                format!("{} 个远端版本依赖文件尚未同步到本机，等待中。", waiting.len());
            return Ok(report);
        }

        if verified_heads.is_empty() {
            report.status = SyncStatus::LocalSnapshotReady;
            report.message = "仓库中没有可用的远端版本。".to_owned();
            return Ok(report);
        }

        // 5. 多 Head → 冲突（方案 7.2）
        if verified_heads.len() > 1 {
            record_conflict(db, game_id, applied.as_ref().map(|a| a.commit_id.as_str()), &verified_heads)?;
            report.status = SyncStatus::ConflictDetected;
            report.conflict_heads = verified_heads;
            report.message = format!(
                "检测到 {} 个并行版本（多 Head），需要用户处理冲突。",
                report.conflict_heads.len()
            );
            return Ok(report);
        }

        // 6. 单 Head
        let head0 = verified_heads[0].clone();
        let head_is_applied = applied
            .as_ref()
            .is_some_and(|a| head0.commit_id.eq_ignore_ascii_case(&a.commit_id));

        if head_is_applied {
            report.status = SyncStatus::RemoteVersionVerified;
            report.message = "本地已处于最新版本。".to_owned();
            return Ok(report);
        }

        let Some(applied_ref) = applied.as_ref() else {
            // 本地基线不明确：要求用户确认，不自动覆盖
            report.status = SyncStatus::ConflictDetected;
            report.conflict_heads = vec![head0];
            report.message = "本地没有已应用的版本基线，需用户确认后才能应用远端版本。".to_owned();
            return Ok(report);
        };

        // 远端是否为本地已应用版本的后代（顺序同步，方案 7.1）
        let is_descendant =
            commit_graph::is_descendant_of(&graph.nodes, &head0.commit_id, &applied_ref.commit_id);
        if !is_descendant {
            record_conflict(db, game_id, Some(&applied_ref.commit_id), std::slice::from_ref(&head0))?;
            report.status = SyncStatus::ConflictDetected;
            report.conflict_heads = vec![head0];
            report.message = "远端版本与本地版本是并行提交，需要冲突处理。".to_owned();
            return Ok(report);
        }

        if local_state == LocalDirectoryState::Dirty {
            report.status = SyncStatus::ConflictDetected;
            report.conflict_heads = vec![head0];
            report.message = "本地存在未提交修改，须先保存为快照再处理。".to_owned();
            return Ok(report);
        }

        if matches!(
            local_state,
            LocalDirectoryState::Clean | LocalDirectoryState::EmptyOrMissing
        ) {
            report.status = SyncStatus::RemoteVersionVerified;
            report.auto_apply_candidate = Some(head0);
            report.message = "远端新版本依赖完整且本地无修改，可自动应用。".to_owned();
            return Ok(report);
        }

        report.status = SyncStatus::ConflictDetected;
        report.conflict_heads = vec![head0];
        report.message = "本地基线不明确，需要用户确认。".to_owned();
        Ok(report)
    }

    /// 应用远端版本到本地（快进，方案 §7.1）。
    pub fn apply_remote_version(
        &self,
        db: &SqliteDatabase,
        game_id: &str,
        commit_id: &str,
        save_path: &str,
    ) -> Result<(), SyncError> {
        let result = self
            .restore_manager
            .apply_commit(db, game_id, commit_id, save_path)?;
        if !result.success {
            return Err(SyncError::Integrity(RepoIntegrityError::Other(format!(
                "应用远端版本失败: {}",
                result.error.unwrap_or_default()
            ))));
        }
        let commit = find_commit(&self.repo_files, game_id, commit_id)?;
        AppliedVersionsRepository::new(db).set(game_id, &commit.commit_id, &commit.manifest_hash)?;
        tracing::info!("远端版本 {} 已应用到本地（game {}）。", commit_id, game_id);
        Ok(())
    }

    /// 重新扫描本地目录判断是否与上次应用的 Manifest 一致（方案 §7.3 第 2 步）。
    pub fn evaluate_local_state(
        &self,
        db: &SqliteDatabase,
        game_id: &str,
        applied: Option<&AppliedVersionRecord>,
        save_path: &str,
    ) -> Result<LocalDirectoryState, SyncError> {
        if save_path.is_empty() || !Path::new(save_path).is_dir() {
            return Ok(if applied.is_none() {
                LocalDirectoryState::UnknownBaseline
            } else {
                LocalDirectoryState::EmptyOrMissing
            });
        }

        let manifest = match applied {
            None => None,
            Some(a) => self.repo_files.try_read_manifest(game_id, &a.manifest_hash)?,
        };
        let Some(manifest) = manifest else {
            return Ok(LocalDirectoryState::UnknownBaseline);
        };

        let scanned = FileScanner::scan(save_path)?;
        if scanned.is_empty() && manifest.files.is_empty() {
            return Ok(LocalDirectoryState::Clean);
        }
        if scanned.len() != manifest.files.len() {
            return Ok(LocalDirectoryState::Dirty);
        }

        let expected: HashMap<String, &ek_core::models::ManifestFileEntry> = manifest
            .files
            .iter()
            .map(|f| (f.path.to_ascii_lowercase(), f))
            .collect();

        let _ = db; // 预留 db 以便未来 FileCache 快速路径
        for file in &scanned {
            let Some(entry) = expected.get(&file.relative_path.to_ascii_lowercase()) else {
                return Ok(LocalDirectoryState::Dirty);
            };
            if file.size != entry.size.max(0) as u64 {
                return Ok(LocalDirectoryState::Dirty);
            }
            // 大小一致且 mtime 在 2 秒内 → 快速路径跳过哈希
            if let Some(last_write) = entry.last_write_utc.as_deref() {
                if let Some(entry_mtime) = try_parse_utc(last_write) {
                    if let Ok(file_mtime) = file.last_write_utc.duration_since(std::time::UNIX_EPOCH)
                    {
                        let file_dt = time::OffsetDateTime::from_unix_timestamp(
                            file_mtime.as_secs() as i64,
                        )
                        .ok();
                        if let Some(file_dt) = file_dt {
                            let diff = (file_dt - entry_mtime).as_seconds_f64().abs();
                            if diff < 2.0 {
                                continue;
                            }
                        }
                    }
                }
            }
            let sha = FileHasher::compute_sha256(&file.full_path)?;
            if sha != entry.sha256 {
                return Ok(LocalDirectoryState::Dirty);
            }
        }
        Ok(LocalDirectoryState::Clean)
    }

    /// 获取快照构建器引用（供 AppService 复用）。
    pub fn snapshot_builder(&self) -> &SnapshotBuilder<S> {
        &self.snapshot_builder
    }

    /// 获取恢复管理器引用。
    pub fn restore_manager(&self) -> &RestoreManager<S> {
        &self.restore_manager
    }

    /// 获取元数据服务引用。
    pub fn repo_files(&self) -> &RepoFileService<S> {
        &self.repo_files
    }
}

/// 判断 heads 是否恰好等于已应用版本。
fn are_heads_equal_to_applied(
    heads: &[CommitInfo],
    applied: Option<&AppliedVersionRecord>,
) -> bool {
    applied.is_some_and(|a| heads.len() == 1 && heads[0].commit_id.eq_ignore_ascii_case(&a.commit_id))
}

/// 记录一条冲突（若该游戏已有未处理冲突则不新增）。
fn record_conflict(
    db: &SqliteDatabase,
    game_id: &str,
    local_commit_id: Option<&str>,
    remote_heads: &[CommitInfo],
) -> Result<(), SyncError> {
    let conflicts = ConflictRepository::new(db);
    let open = conflicts.list_open()?;
    if open.iter().any(|c| c.game_id == game_id) {
        return Ok(());
    }
    conflicts.add(&ConflictRecord {
        conflict_id: Uuid::new_v4().hyphenated().to_string(),
        game_id: game_id.to_owned(),
        local_commit_id: local_commit_id.map(|s| s.to_owned()),
        remote_commit_ids: remote_heads.iter().map(|h| h.commit_id.clone()).collect(),
        status: ConflictStatusValue::Open,
        created_at: now_utc(),
        resolved_at: None,
    })?;
    Ok(())
}

/// 在仓库全部 Commit 中查找指定 Commit。
fn find_commit<S: RepositoryStore>(
    repo_files: &RepoFileService<S>,
    game_id: &str,
    commit_id: &str,
) -> Result<CommitInfo, SyncError> {
    repo_files
        .list_commits(game_id)?
        .into_iter()
        .find(|c| c.commit_id.eq_ignore_ascii_case(commit_id))
        .ok_or_else(|| {
            SyncError::Integrity(RepoIntegrityError::Missing(format!(
                "Commit {commit_id} 不存在（game {game_id}）。"
            )))
        })
}


