// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 恢复管理器（方案 §8）：
//! 完整性校验（大小 + SHA256）→ 恢复前备份 → staging 构建 → journal 落盘 →
//! 逐文件替换/删除多余 → 重新扫描逐文件哈希验证 → 发布恢复 Commit。
//! 任一步失败自动回滚；启动时发现 InProgress 一律保守回滚。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use ek_core::local::{RestoreJournalRecord, RestoreJournalStatus};
use ek_core::models::Manifest;
use ek_core::path::normalize as normalize_rel_path;
use ek_core::protocol::RepoIntegrityError;
use ek_core::time_util::{now_utc, try_parse_utc};
use ek_data::repositories::RestoreJournalRepository;
use ek_data::db::SqliteDatabase;
use ek_fs::{FileHasher, FileScanner};
use ek_snapshot::SnapshotBuilder;
use ek_storage::{RepoFileService, RepositoryStore};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::SyncError;

/// 恢复操作结果。
#[derive(Debug, Clone)]
pub struct RestoreResult {
    /// 是否成功。
    pub success: bool,
    /// 恢复事务 ID。
    pub restore_id: String,
    /// 失败时错误信息。
    pub error: Option<String>,
}

impl RestoreResult {
    /// 成功结果。
    pub fn ok(restore_id: impl Into<String>) -> Self {
        Self {
            success: true,
            restore_id: restore_id.into(),
            error: None,
        }
    }

    /// 失败结果。
    pub fn fail(restore_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            success: false,
            restore_id: restore_id.into(),
            error: Some(error.into()),
        }
    }
}

/// 恢复日志条目（方案 §8.2）。字段顺序：op / target / backup / last_write_utc。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    /// 操作类型：backup / write / delete。
    pub op: String,
    /// 目标（相对路径，'/' 分隔）。
    pub target: String,
    /// 备份（相对路径）。
    pub backup: Option<String>,
    /// 最后写入时间（UTC 文本，可空）。
    pub last_write_utc: Option<String>,
}

/// 恢复日志文件结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreJournalFile {
    /// schema 版本。
    pub schema_version: i32,
    /// 恢复事务 ID。
    pub restore_id: String,
    /// 游戏 ID。
    pub game_id: String,
    /// 目标 Commit ID。
    pub target_commit_id: String,
    /// 状态。
    pub status: RestoreJournalStatus,
    /// 条目。
    pub entries: Vec<JournalEntry>,
    /// 创建时间。
    pub created_at_utc: String,
    /// 更新时间。
    pub updated_at_utc: String,
}

/// 恢复管理器。
pub struct RestoreManager<S: RepositoryStore> {
    repo_files: RepoFileService<S>,
    snapshot_builder: SnapshotBuilder<S>,
    /// 临时根目录（staging / backup）。
    temp_root: PathBuf,
    /// journal 文件目录。
    journals_dir: PathBuf,
}

impl<S: RepositoryStore + Clone> Clone for RestoreManager<S> {
    fn clone(&self) -> Self {
        Self {
            repo_files: self.repo_files.clone(),
            snapshot_builder: self.snapshot_builder.clone(),
            temp_root: self.temp_root.clone(),
            journals_dir: self.journals_dir.clone(),
        }
    }
}

impl<S: RepositoryStore + Clone> RestoreManager<S> {
    /// 使用给定依赖创建；临时目录与 journal 目录由调用方注入（避免污染真实 %LOCALAPPDATA%）。
    pub fn new(
        repo_files: RepoFileService<S>,
        snapshot_builder: SnapshotBuilder<S>,
        temp_root: impl Into<PathBuf>,
        journals_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repo_files,
            snapshot_builder,
            temp_root: temp_root.into(),
            journals_dir: journals_dir.into(),
        }
    }

    /// 获取快照构建器引用。
    pub fn snapshot_builder(&self) -> &SnapshotBuilder<S> {
        &self.snapshot_builder
    }

    /// 应用指定 Commit 到本地存档目录。
    pub fn apply_commit(
        &self,
        db: &SqliteDatabase,
        game_id: &str,
        commit_id: &str,
        save_path: impl AsRef<Path>,
    ) -> Result<RestoreResult, SyncError> {
        let commits = self.repo_files.list_commits(game_id)?;
        let commit = commits
            .iter()
            .find(|c| c.commit_id.eq_ignore_ascii_case(commit_id))
            .cloned()
            .ok_or_else(|| {
                RepoIntegrityError::Missing(format!("Commit {commit_id} 不存在（game {game_id}）。"))
            })?;
        let manifest = self
            .repo_files
            .try_read_manifest(game_id, &commit.manifest_hash)?
            .ok_or_else(|| {
                RepoIntegrityError::Missing(format!(
                    "Manifest {} 不存在（game {game_id}）。",
                    commit.manifest_hash
                ))
            })?;
        self.apply_manifest(db, game_id, commit_id, &manifest, save_path)
    }

    /// 应用给定的 Manifest 到本地存档目录。
    pub fn apply_manifest(
        &self,
        db: &SqliteDatabase,
        game_id: &str,
        target_commit_id: &str,
        manifest: &Manifest,
        save_path: impl AsRef<Path>,
    ) -> Result<RestoreResult, SyncError> {
        let save_path = save_path.as_ref();

        // 完整性校验：应用前对全部 Object 做大小 + SHA256 校验（安全原则 2）
        self.snapshot_builder.verify_manifest_objects(manifest, true)?;

        let restore_id = Uuid::new_v4().hyphenated().to_string();
        let staging_dir = self.temp_root.join(format!("staging-{restore_id}"));
        let backup_dir = self.temp_root.join(format!("backup-{restore_id}"));
        let journal_path = self.journals_dir.join(format!("{restore_id}.json"));
        let journals = RestoreJournalRepository::new(db);

        fs::create_dir_all(&self.temp_root)?;
        fs::create_dir_all(&self.journals_dir)?;
        fs::create_dir_all(&staging_dir)?;
        fs::create_dir_all(save_path)?;

        let now = now_utc();
        journals.add(&RestoreJournalRecord {
            restore_id: restore_id.clone(),
            game_id: game_id.to_owned(),
            target_commit_id: target_commit_id.to_owned(),
            status: RestoreJournalStatus::InProgress,
            journal_path: journal_path.to_string_lossy().to_string(),
            created_at: now.clone(),
            updated_at: now.clone(),
        })?;

        let journal_file = std::cell::RefCell::new(RestoreJournalFile {
            schema_version: 1,
            restore_id: restore_id.clone(),
            game_id: game_id.to_owned(),
            target_commit_id: target_commit_id.to_owned(),
            status: RestoreJournalStatus::InProgress,
            entries: Vec::new(),
            created_at_utc: now.clone(),
            updated_at_utc: now,
        });

        let result = (|| -> Result<(), SyncError> {
            // 1. 构建 staging（从 ObjectStore 拷贝目标内容）
            self.build_staging(manifest, &staging_dir)?;

            // 2. 备份现有存档目录（逐文件，写 journal）
            self.backup_current_directory(save_path, &backup_dir, &journal_path, &journal_file)?;

            // 3. 逐文件替换 / 删除多余（写 journal）
            self.replace_files(
                manifest,
                &staging_dir,
                save_path,
                &backup_dir,
                &journal_path,
                &journal_file,
            )?;

            // 4. 重新扫描逐文件哈希验证
            self.verify_directory(manifest, save_path)?;

            // 5. 标记完成、清理 staging/backup/journal
            journals.update_status(&restore_id, RestoreJournalStatus::Completed)?;
            let _ = fs::remove_dir_all(&staging_dir);
            let _ = fs::remove_dir_all(&backup_dir);
            let _ = fs::remove_file(&journal_path);
            Ok(())
        })();

        match result {
            Ok(()) => Ok(RestoreResult::ok(restore_id)),
            Err(err) => {
                // 失败自动回滚
                let rollback_error = rollback_directory(save_path, &backup_dir).err();
                let _ = journals.update_status(&restore_id, RestoreJournalStatus::RolledBack);
                let _ = fs::remove_dir_all(&staging_dir);
                let _ = fs::remove_file(&journal_path);

                let message = match rollback_error {
                    Some(re) => format!("{err}；回滚失败：{re}（备份目录保留于 {}）", backup_dir.display()),
                    None => format!("{err}（已回滚）"),
                };
                Ok(RestoreResult::fail(restore_id, message))
            }
        }
    }

    /// 启动时处理未完成的恢复任务：一律保守回滚。
    pub fn rollback_pending_restore(
        &self,
        db: &SqliteDatabase,
        record: &RestoreJournalRecord,
        save_path: impl AsRef<Path>,
    ) -> Result<(), SyncError> {
        let save_path = save_path.as_ref();
        let backup_dir = self.temp_root.join(format!("backup-{}", record.restore_id));
        rollback_directory(save_path, &backup_dir)?;
        RestoreJournalRepository::new(db).update_status(
            &record.restore_id,
            RestoreJournalStatus::RolledBack,
        )?;
        let _ = fs::remove_file(&record.journal_path);
        Ok(())
    }

    /// 构建 staging：从 ObjectStore 读取对象写入 staging 对应路径。
    fn build_staging(&self, manifest: &Manifest, staging_dir: &Path) -> Result<(), SyncError> {
        let object_store = self.snapshot_builder.object_store();
        for entry in &manifest.files {
            let target = staging_dir.join(entry.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut reader = object_store.open_read(&entry.sha256)?;
            let mut bytes = Vec::with_capacity(entry.size.max(0) as usize);
            reader.read_to_end(&mut bytes)?;
            fs::write(&target, &bytes)?;
        }
        Ok(())
    }

    /// 备份现有目录：递归枚举（跳过 ReparsePoint），逐文件复制到 backup 并写 journal。
    fn backup_current_directory(
        &self,
        save_path: &Path,
        backup_dir: &Path,
        journal_path: &Path,
        journal_file: &std::cell::RefCell<RestoreJournalFile>,
    ) -> Result<(), SyncError> {
        if !save_path.is_dir() {
            return Ok(());
        }
        fs::create_dir_all(backup_dir)?;
        let files = FileScanner::scan(save_path)?;
        for file in files {
            let rel = file.relative_path;
            let target = backup_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&file.full_path, &target)?;
            journal_file.borrow_mut().entries.push(JournalEntry {
                op: "backup".to_owned(),
                target: rel.clone(),
                backup: Some(rel),
                last_write_utc: None,
            });
            write_journal(journal_path, journal_file)?;
        }
        Ok(())
    }

    /// 逐文件替换 + 删除多余 + 设置 mtime。
    fn replace_files(
        &self,
        manifest: &Manifest,
        staging_dir: &Path,
        save_path: &Path,
        backup_dir: &Path,
        journal_path: &Path,
        journal_file: &std::cell::RefCell<RestoreJournalFile>,
    ) -> Result<(), SyncError> {
        // 写入所有目标文件
        for entry in &manifest.files {
            let rel = normalize_rel_path(&entry.path)?;
            let src = staging_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            let dst = save_path.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src, &dst)?;

            let backup_rel = backup_dir
                .join(rel.replace('/', std::path::MAIN_SEPARATOR_STR))
                .is_file()
                .then(|| rel.clone());
            journal_file.borrow_mut().entries.push(JournalEntry {
                op: "write".to_owned(),
                target: rel.clone(),
                backup: backup_rel,
                last_write_utc: entry.last_write_utc.clone(),
            });
            write_journal(journal_path, journal_file)?;
        }

        // 删除不在 manifest 中的多余文件
        let manifest_paths: HashSet<String> = manifest
            .files
            .iter()
            .filter_map(|e| normalize_rel_path(&e.path).ok().map(|p| p.to_ascii_lowercase()))
            .collect();
        let existing = FileScanner::scan(save_path)?;
        for file in existing {
            let rel = file.relative_path;
            if manifest_paths.contains(&rel.to_ascii_lowercase()) {
                continue;
            }
            let dst = save_path.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if dst.is_file() {
                fs::remove_file(&dst)?;
            }
            journal_file.borrow_mut().entries.push(JournalEntry {
                op: "delete".to_owned(),
                target: rel.clone(),
                backup: Some(rel),
                last_write_utc: None,
            });
            write_journal(journal_path, journal_file)?;
        }

        // 按 Manifest 中记录的 last_write_utc 设置文件 mtime
        for entry in &manifest.files {
            let Some(last_write) = entry.last_write_utc.as_deref() else {
                continue;
            };
            if let Some(dt) = try_parse_utc(last_write) {
                let rel = normalize_rel_path(&entry.path)?;
                let dst = save_path.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                set_file_mtime(&dst, dt);
            }
        }

        Ok(())
    }

    /// 重新扫描目录逐文件哈希验证。
    fn verify_directory(&self, manifest: &Manifest, save_path: &Path) -> Result<(), SyncError> {
        let scanned = FileScanner::scan(save_path)?;
        if scanned.len() != manifest.files.len() {
            return Err(integrity(format!(
                "恢复后文件数量不一致：预期 {}，实际 {}",
                manifest.files.len(),
                scanned.len()
            )));
        }
        let expected: HashMap<String, &ek_core::models::ManifestFileEntry> = manifest
            .files
            .iter()
            .map(|e| (e.path.to_ascii_lowercase(), e))
            .collect();
        for file in &scanned {
            let key = file.relative_path.to_ascii_lowercase();
            let Some(entry) = expected.get(&key) else {
                return Err(integrity(format!(
                    "恢复后出现未预期的文件: {}",
                    file.relative_path
                )));
            };
            if file.size != entry.size.max(0) as u64 {
                return Err(integrity(format!(
                    "恢复后文件大小不一致: {}",
                    file.relative_path
                )));
            }
            let sha = FileHasher::compute_sha256(&file.full_path)?;
            if sha != entry.sha256 {
                return Err(integrity(format!(
                    "恢复后文件内容哈希不一致: {}",
                    file.relative_path
                )));
            }
        }
        Ok(())
    }
}

/// 回滚：删除 save_path 下所有文件，把 backup 下文件 move 回 save_path。
pub fn rollback_directory(save_path: &Path, backup_dir: &Path) -> Result<(), SyncError> {
    if !backup_dir.is_dir() {
        return Ok(());
    }
    // 删除 save_path 下所有文件（不删目录）
    if save_path.is_dir() {
        let files = FileScanner::scan(save_path).unwrap_or_default();
        for file in files {
            let _ = fs::remove_file(&file.full_path);
        }
    } else {
        fs::create_dir_all(save_path)?;
    }
    // 把 backup 下所有文件 move 回 save_path
    let backups = FileScanner::scan(backup_dir)?;
    for file in backups {
        let dst = save_path.join(file.relative_path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&file.full_path, &dst).or_else(|_| {
            fs::copy(&file.full_path, &dst)?;
            fs::remove_file(&file.full_path).map(|_| ()).map_err(std::io::Error::from)
        })?;
    }
    let _ = fs::remove_dir_all(backup_dir);
    Ok(())
}

/// 写 journal 文件（临时 + 覆盖改名，避免写一半）。
fn write_journal(
    journal_path: &Path,
    journal_file: &std::cell::RefCell<RestoreJournalFile>,
) -> Result<(), SyncError> {
    if let Some(parent) = journal_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut data = journal_file.borrow_mut();
    data.updated_at_utc = now_utc();
    let bytes = ek_core::json::to_pretty_vec(&*data)?;
    let temp = journal_path.with_extension("json.tmp");
    fs::write(&temp, &bytes)?;
    if journal_path.exists() {
        let _ = fs::remove_file(journal_path);
    }
    fs::rename(&temp, journal_path).or_else(|_| {
        fs::write(journal_path, &bytes).map(|_| ()).map_err(std::io::Error::from)
    })?;
    Ok(())
}

/// 设置文件最后修改时间（UTC）。失败时忽略（不阻断恢复主流程）。
fn set_file_mtime(path: &Path, dt: OffsetDateTime) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let st: std::time::SystemTime = dt.into();
        let _ = file.set_modified(st);
    }
}

fn integrity(message: impl Into<String>) -> SyncError {
    SyncError::Integrity(RepoIntegrityError::Other(message.into()))
}
