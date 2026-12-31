// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 快照构建器（方案 §6.3 / 6.4 / 5.1）：
//! 从游戏存档目录生成稳定快照 — 文件稳定性检查、SHA256、
//! Object 写入、Manifest 构建，并校验 Manifest 引用的 Object 完整存在。

use std::path::Path;
use std::time::{Duration, SystemTime};

use ek_core::{
    Manifest, ManifestFileEntry,
    json,
    protocol::RepoIntegrityError,
    time_util::{format_utc, try_parse_utc},
};
use ek_fs::{FileHasher, FileScanner};
use ek_storage::RepositoryStore;
use time::OffsetDateTime;

use crate::object_store::{ObjectStore, ObjectVerifyResult, SnapshotError};

/// 快照构建参数（默认值与 .NET 现实现一致）。
#[derive(Debug, Clone)]
pub struct SnapshotOptions {
    /// 文件稳定性检查间隔（默认 2s）。
    pub stability_check_delay: Duration,
    /// 被占用/持续变化文件的最大重试次数（默认 3）。
    pub max_retries_per_file: u32,
    /// 文件处理失败后的重试退避（固定退避，默认 1s）。
    pub retry_backoff: Duration,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            stability_check_delay: Duration::from_secs(2),
            max_retries_per_file: 3,
            retry_backoff: Duration::from_secs(1),
        }
    }
}

impl SnapshotOptions {
    /// 测试用：零延迟、指定重试次数。
    pub fn instant(max_retries_per_file: u32) -> Self {
        Self {
            stability_check_delay: Duration::ZERO,
            max_retries_per_file,
            retry_backoff: Duration::ZERO,
        }
    }
}

/// 快照构建结果。
#[derive(Debug, Clone)]
pub struct SnapshotResult {
    /// 生成的 Manifest（条目已按 path 排序）。
    pub manifest: Manifest,
    /// Manifest 内容的确定性 SHA256。
    pub manifest_hash: String,
    /// 本次新写入的对象数（去重后）。
    pub new_object_count: usize,
    /// 复用的已有对象数。
    pub reused_object_count: usize,
}

/// 快照构建器（不发布 Commit，Commit 由 CommitManager 负责）。
pub struct SnapshotBuilder<S: RepositoryStore> {
    object_store: ObjectStore<S>,
    options: SnapshotOptions,
}

impl<S: RepositoryStore + Clone> Clone for SnapshotBuilder<S> {
    fn clone(&self) -> Self {
        Self {
            object_store: self.object_store.clone(),
            options: self.options.clone(),
        }
    }
}

impl<S: RepositoryStore> SnapshotBuilder<S> {
    /// 使用默认参数创建。
    pub fn new(store: S) -> Self {
        Self::with_options(store, SnapshotOptions::default())
    }

    /// 使用指定参数创建。
    pub fn with_options(store: S, options: SnapshotOptions) -> Self {
        Self {
            object_store: ObjectStore::new(store),
            options,
        }
    }

    /// 获取底层 ObjectStore 引用。
    pub fn object_store(&self) -> &ObjectStore<S> {
        &self.object_store
    }

    /// 消耗构建器并取出底层存储。
    pub fn into_store(self) -> S {
        self.object_store.into_store()
    }

    /// 构建快照（不含 Commit 发布）。
    pub fn build(&self, save_path: impl AsRef<Path>, game_id: &str) -> Result<SnapshotResult, SnapshotError> {
        let scanned = FileScanner::scan(save_path)?;

        let mut entries: Vec<ManifestFileEntry> = Vec::with_capacity(scanned.len());
        let mut new_objects: usize = 0;
        let mut reused_objects: usize = 0;

        for file in &scanned {
            // 有限次重试：外层处理“文件持续变化/读写竞争”，内层做稳定性检查。
            let mut attempt: u32 = 1;
            loop {
                let outcome = self.process_one_file(file);
                match outcome {
                    Ok((entry, was_existing)) => {
                        if was_existing {
                            reused_objects += 1;
                        } else {
                            new_objects += 1;
                        }
                        entries.push(entry);
                        break;
                    }
                    Err(err) => {
                        let retryable = matches!(
                            err,
                            SnapshotError::UnstableFile(_)
                                | SnapshotError::Io(_)
                                | SnapshotError::Fs(_)
                                | SnapshotError::Store(_)
                        );
                        if retryable && attempt < self.options.max_retries_per_file {
                            attempt += 1;
                            if !self.options.retry_backoff.is_zero() {
                                std::thread::sleep(self.options.retry_backoff);
                            }
                            continue;
                        }
                        return Err(err);
                    }
                }
            }
        }

        entries.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        let manifest = Manifest {
            schema_version: ek_core::protocol::SCHEMA_VERSION,
            game_id: game_id.to_owned(),
            files: entries,
        };

        let manifest_bytes = json::manifest_bytes(&manifest)?;
        let manifest_hash = json::sha256_hex(&manifest_bytes);

        // 校验 Manifest 引用的全部 Object 在仓库中完整存在（方案 §5.1 步骤 5）。
        self.verify_manifest_objects(&manifest, false)?;

        Ok(SnapshotResult {
            manifest,
            manifest_hash,
            new_object_count: new_objects,
            reused_object_count: reused_objects,
        })
    }

    /// 处理单个文件：稳定性检查 → 流式 SHA256 → ensure_object。
    fn process_one_file(
        &self,
        file: &ek_fs::ScannedFile,
    ) -> Result<(ManifestFileEntry, bool), SnapshotError> {
        let (size, last_write) = self.ensure_file_stable(&file.full_path, &file.relative_path)?;
        let sha256 = FileHasher::compute_sha256(&file.full_path)?;

        let existed = self.object_store.exists(&sha256)?;
        self.object_store
            .ensure_object(&file.full_path, &sha256, size)?;

        let last_write_utc = system_time_to_utc(last_write);
        let entry = ManifestFileEntry {
            path: file.relative_path.clone(),
            sha256,
            size: size as i64,
            last_write_utc,
        };
        Ok((entry, existed))
    }

    /// 文件稳定性检查：两次读取大小/修改时间一致才算稳定。
    /// 返回稳定后的 (size, last_write_utc)。
    fn ensure_file_stable(
        &self,
        full_path: &Path,
        relative_path: &str,
    ) -> Result<(u64, SystemTime), SnapshotError> {
        let attempts = self.options.max_retries_per_file.max(1);
        for _ in 0..attempts {
            let first = read_file_stamp(full_path);
            let Some((first_size, first_write)) = first else {
                return Err(SnapshotError::UnstableFile(relative_path.to_owned()));
            };

            if !self.options.stability_check_delay.is_zero() {
                std::thread::sleep(self.options.stability_check_delay);
            }

            let second = read_file_stamp(full_path);
            if let Some((second_size, second_write)) = second {
                if second_size == first_size && second_write == first_write {
                    return Ok((second_size, second_write));
                }
            }
        }
        Err(SnapshotError::UnstableFile(relative_path.to_owned()))
    }

    /// 查找 Manifest 引用的缺失或校验失败的 Object 列表（方案 §5.2 / T05）。
    pub fn find_broken_objects(
        &self,
        manifest: &Manifest,
        verify_hash: bool,
    ) -> Result<Vec<String>, SnapshotError> {
        let mut broken = Vec::new();
        for entry in &manifest.files {
            let expected_size = entry.size.max(0) as u64;
            let result = self
                .object_store
                .verify_object(&entry.sha256, expected_size, verify_hash)?;
            if result != ObjectVerifyResult::Ok {
                broken.push(entry.sha256.clone());
            }
        }
        Ok(broken)
    }

    /// 校验 Manifest 引用的全部 Object；不完整时返回完整性错误。
    pub fn verify_manifest_objects(
        &self,
        manifest: &Manifest,
        verify_hash: bool,
    ) -> Result<(), SnapshotError> {
        let broken = self.find_broken_objects(manifest, verify_hash)?;
        if !broken.is_empty() {
            let preview: Vec<&str> = broken.iter().take(5).map(|s| s.as_str()).collect();
            return Err(SnapshotError::Integrity(RepoIntegrityError::Missing(format!(
                "Manifest 引用的 {} 个 Object 缺失或校验失败: {}…",
                broken.len(),
                preview.join(", ")
            ))));
        }
        Ok(())
    }
}

fn read_file_stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    Some((meta.len(), modified))
}

fn system_time_to_utc(time: SystemTime) -> Option<String> {
    let duration = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let secs = duration.as_secs() as i64;
    let dt = OffsetDateTime::from_unix_timestamp(secs).ok()?;
    let text = format_utc(dt);
    // 回读校验格式可解析（保持确定性）。
    try_parse_utc(&text)?;
    Some(text)
}
