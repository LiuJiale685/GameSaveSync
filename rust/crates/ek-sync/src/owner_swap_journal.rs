// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 档案切换事务日志（机器级，docs/多用户方案.md §7.2）。
//! 存放于 `%LOCALAPPDATA%/Everkeep/journals/swap/<swapId>.json`，
//! 不进入任何档案的 state.db——切换档案会换库，写进旧库就再也读不到。

use std::fs;
use std::path::{Path, PathBuf};

use ek_core::local::{OwnerSwapJournal, OwnerSwapStatus};
use ek_core::time_util::now_utc;
use uuid::Uuid;

/// 档案切换事务日志存储。
pub struct OwnerSwapJournalStore {
    directory: PathBuf,
}

impl OwnerSwapJournalStore {
    /// 指定日志目录创建。
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    /// 以默认 `%LOCALAPPDATA%/Everkeep/journals/swap` 目录创建。
    pub fn default_directory() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("Everkeep").join("journals").join("swap")
    }

    /// 日志目录路径。
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// 新建一个进行中的事务并落盘。
    pub fn begin(&self, from_profile_id: &str, to_profile_id: &str) -> OwnerSwapJournal {
        let now = now_utc();
        let mut journal = OwnerSwapJournal {
            schema_version: ek_core::protocol::SCHEMA_VERSION,
            swap_id: Uuid::new_v4().simple().to_string(),
            from_profile_id: from_profile_id.to_owned(),
            to_profile_id: to_profile_id.to_owned(),
            status: OwnerSwapStatus::InProgress,
            created_at_utc: now.clone(),
            updated_at_utc: now,
            entries: Vec::new(),
        };
        let _ = self.save(&mut journal);
        journal
    }

    /// 写入（临时文件 + 原子替换，避免断电留下半截 JSON）。
    pub fn save(&self, journal: &mut OwnerSwapJournal) -> Result<(), std::io::Error> {
        fs::create_dir_all(&self.directory)?;
        journal.updated_at_utc = now_utc();
        let path = self.path_for(&journal.swap_id);
        let json = serde_json::to_vec_pretty(journal).map_err(std::io::Error::other)?;
        let temp = self.directory.join(format!(
            "{}.{}.tmp",
            journal.swap_id,
            Uuid::new_v4().simple()
        ));
        fs::write(&temp, &json)?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&temp, &path).or_else(|_| {
            fs::write(&path, &json)?;
            let _ = fs::remove_file(&temp);
            Ok(())
        })
    }

    /// 读取全部事务；损坏的文件跳过。
    pub fn load_all(&self) -> Vec<OwnerSwapJournal> {
        if !self.directory.is_dir() {
            return Vec::new();
        }
        let mut result = Vec::new();
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return result;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            match serde_json::from_slice::<OwnerSwapJournal>(&bytes) {
                Ok(journal) => result.push(journal),
                Err(err) => {
                    tracing::warn!("读取档案切换日志失败，已跳过：{}（{err}）", path.display());
                }
            }
        }
        result
    }

    /// 读取所有未完成的事务（启动自检用）。
    pub fn load_in_progress(&self) -> Vec<OwnerSwapJournal> {
        self.load_all()
            .into_iter()
            .filter(|j| j.status == OwnerSwapStatus::InProgress)
            .collect()
    }

    /// 事务文件路径。
    pub fn path_for(&self, swap_id: &str) -> PathBuf {
        self.directory.join(format!("{swap_id}.json"))
    }
}
