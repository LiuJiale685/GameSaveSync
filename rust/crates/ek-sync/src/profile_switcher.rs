// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 档案切换编排（docs/多用户方案.md §7）：
//! 首次接管 → 离线全量卸载 →（重启后）按需挂载，全程事务化 Journal，失败回滚。
//! 接管是唯一一次真实移动；之后切换只增删 junction 指向，不复制存档。

use std::fs;
use std::path::{Path, PathBuf};

use ek_core::local::{
    LocalGameConfig, MountRecord, MountStrategy, OwnerSwapEntry, OwnerSwapJournal, OwnerSwapStatus,
    ProfileContext,
};
use ek_core::time_util::now_utc;
use ek_data::db::SqliteDatabase;
use ek_data::repositories::MountRepository;
use ek_fs::JunctionLink;

use crate::mount_manager::MountManager;
use crate::owner_swap_journal::OwnerSwapJournalStore;
use crate::process::GameProcessChecker;

/// 切换前的拒绝原因（§7.4：一律明确报错，不静默降级）。
#[derive(Debug, Clone)]
pub struct ProfileSwitchBlocker {
    /// 正在运行的游戏名（若有）。
    pub running_game: Option<String>,
    /// 拒绝原因。
    pub reason: String,
}

/// 切换结果。
#[derive(Debug, Clone)]
pub struct ProfileSwitchResult {
    /// 是否成功。
    pub success: bool,
    /// 事务 ID。
    pub swap_id: String,
    /// 操作消息。
    pub messages: Vec<String>,
    /// 失败时错误信息。
    pub error: Option<String>,
}

impl ProfileSwitchResult {
    /// 成功结果。
    pub fn ok(swap_id: impl Into<String>, messages: Vec<String>) -> Self {
        Self {
            success: true,
            swap_id: swap_id.into(),
            messages,
            error: None,
        }
    }

    /// 失败结果。
    pub fn fail(swap_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            success: false,
            swap_id: swap_id.into(),
            messages: Vec::new(),
            error: Some(error.into()),
        }
    }
}

/// 确保当前档案挂载状态的结果。
#[derive(Debug, Clone)]
pub struct EnsureMountsResult {
    /// 已挂载的路径。
    pub mounted: Vec<String>,
    /// 需要用户确认后才能接管的路径。
    pub needs_take_over: Vec<String>,
}

/// 档案切换器。
pub struct ProfileSwitcher {
    journals: OwnerSwapJournalStore,
    process_checker: std::sync::Arc<dyn GameProcessChecker>,
}

impl ProfileSwitcher {
    /// 创建档案切换器。
    pub fn new(
        journals: OwnerSwapJournalStore,
        process_checker: std::sync::Arc<dyn GameProcessChecker>,
    ) -> Self {
        Self {
            journals,
            process_checker,
        }
    }

    /// 检查是否可以切换档案；返回 None 表示允许。
    pub fn check(&self, games: &[LocalGameConfig]) -> Option<ProfileSwitchBlocker> {
        // 1) 相关游戏正在运行 → 拒绝
        for game in games {
            if game.process_names.is_empty() {
                continue;
            }
            let exe = if game.executable_path.is_empty() {
                None
            } else {
                Some(game.executable_path.as_str())
            };
            if self
                .process_checker
                .is_any_running(&game.process_names, exe)
            {
                return Some(ProfileSwitchBlocker {
                    running_game: Some(game.name.clone()),
                    reason: format!("游戏“{}”正在运行，请先退出。", game.name),
                });
            }
        }

        // 2) 存在未完成的切换事务 → 拒绝
        if !self.journals.load_in_progress().is_empty() {
            return Some(ProfileSwitchBlocker {
                running_game: None,
                reason: "存在未完成的档案切换事务，请重启应用以完成回滚。".to_owned(),
            });
        }

        None
    }

    /// 列出切换前需要「首次接管」的目录（真实目录且有内容，尚未成为挂载点）。
    pub fn find_pending_take_overs(&self, games: &[LocalGameConfig]) -> Vec<String> {
        let mut result = Vec::new();
        for game in games {
            let Some(path) = normalize_full_path(&game.save_path) else {
                continue;
            };
            let path = Path::new(&path);
            if path.is_file() {
                continue;
            }
            if JunctionLink::try_get_target(path).is_some() {
                continue;
            }
            if path.is_dir() && has_any_entry(path) {
                result.push(path.to_string_lossy().to_string());
            }
        }
        result
    }

    /// 下线当前档案：首次接管未受管目录 → 卸载全部挂载点。
    pub fn switch_offline(
        &self,
        db: &SqliteDatabase,
        current: &ProfileContext,
        games: &[LocalGameConfig],
        saves_root: &Path,
        target_profile_id: &str,
        confirm_take_over: bool,
    ) -> ProfileSwitchResult {
        // 单文件存档不支持 junction 挂载：明确报错，不静默跳过
        for game in games {
            if let Some(path) = normalize_full_path(&game.save_path) {
                if Path::new(&path).is_file() {
                    return ProfileSwitchResult::fail(
                        String::new(),
                        format!("单文件存档暂不支持档案切换（仅支持目录）：{path}"),
                    );
                }
            }
        }

        let take_overs = self.find_pending_take_overs(games);
        if !take_overs.is_empty() && !confirm_take_over {
            return ProfileSwitchResult::fail(
                String::new(),
                format!(
                    "以下存档目录尚未接管，需用户确认后才能切换：{}",
                    take_overs.join("；")
                ),
            );
        }

        let mut journal = self.journals.begin(&current.profile_id, target_profile_id);
        let mut messages = Vec::new();
        let mounts = MountRepository::new(db);

        let mut closure = || -> Result<(), String> {
            // 1) 首次接管：真实移动进档案存储并建立链接（唯一一次文件移动）
            for path in &take_overs {
                let game = games
                    .iter()
                    .find(|g| {
                        normalize_full_path(&g.save_path)
                            .map(|p| p.eq_ignore_ascii_case(path))
                            .unwrap_or(false)
                    })
                    .ok_or_else(|| format!("找不到与挂载路径匹配的游戏：{path}"))?;
                let destination = target_for(game, saves_root);
                MountManager::take_over(
                    Path::new(path),
                    &destination,
                    &current.profile_id,
                    &game.game_id,
                    true,
                )
                .map_err(|e| e.to_string())?;
                mounts
                    .upsert(&MountRecord {
                        profile_id: current.profile_id.clone(),
                        game_id: game.game_id.clone(),
                        game_path: path.clone(),
                        target_path: destination.to_string_lossy().to_string(),
                        strategy: MountStrategy::Junction,
                        owner_token: game.game_id.clone(),
                        created_at: now_utc(),
                    })
                    .map_err(|e| e.to_string())?;
                messages.push(format!(
                    "已接管：{path} → {}",
                    destination.display()
                ));
            }

            // 2) 事务明细：本次要卸载的路径及其切换前指向
            for game in games {
                let Some(path) = normalize_full_path(&game.save_path) else {
                    continue;
                };
                if Path::new(&path).is_file() {
                    continue;
                }
                let Some(old_target) = JunctionLink::try_get_target(Path::new(&path)) else {
                    continue;
                };
                journal.entries.push(OwnerSwapEntry {
                    game_id: game.game_id.clone(),
                    path,
                    old_target: Some(old_target.clone()),
                    new_target: None,
                    strategy: MountStrategy::Junction,
                    applied: false,
                });
            }
            let _ = self.journals.save(&mut journal);

            // 3) 下线：卸载全部挂载点
            let entry_paths: Vec<String> = journal.entries.iter().map(|e| e.path.clone()).collect();
            for path in &entry_paths {
                MountManager::unmount(Path::new(path)).map_err(|e| e.to_string())?;
                if let Some(entry) = journal
                    .entries
                    .iter_mut()
                    .find(|e| e.path.eq_ignore_ascii_case(path))
                {
                    entry.applied = true;
                }
                messages.push(format!("已卸载：{path}"));
            }

            journal.status = OwnerSwapStatus::Completed;
            let _ = self.journals.save(&mut journal);
            Ok(())
        };
        let result = closure();

        match result {
            Ok(()) => {
                tracing::info!(
                    "档案下线完成：{} → {}（swapId={}）",
                    current.profile_id,
                    target_profile_id,
                    journal.swap_id
                );
                ProfileSwitchResult::ok(journal.swap_id, messages)
            }
            Err(err) => {
                tracing::error!("档案切换失败，开始回滚：{}", journal.swap_id);
                let rollback_errors = self.rollback(&mut journal);
                let error = if rollback_errors.is_empty() {
                    format!("切换失败并已回滚：{err}")
                } else {
                    format!("切换失败且回滚不完整：{err}；{}", rollback_errors.join("；"))
                };
                ProfileSwitchResult::fail(journal.swap_id, error)
            }
        }
    }

    /// 启动自检：确保当前档案的游戏路径指向自己的存档根。
    pub fn ensure_mounted(
        &self,
        db: &SqliteDatabase,
        active: &ProfileContext,
        games: &[LocalGameConfig],
        saves_root: &Path,
    ) -> Result<EnsureMountsResult, String> {
        let mut mounted = Vec::new();
        let mut pending = Vec::new();
        let mounts = MountRepository::new(db);

        for game in games {
            let Some(path) = normalize_full_path(&game.save_path) else {
                continue;
            };
            let path_ref = Path::new(&path);
            if path_ref.is_file() {
                continue;
            }

            let existing = JunctionLink::try_get_target(path_ref);
            if existing.is_none() && path_ref.is_dir() && has_any_entry(path_ref) {
                pending.push(path); // 有内容但未接管：必须用户确认，绝不自动移动
                continue;
            }

            let expected = target_for(game, saves_root);
            MountManager::mount(path_ref, &expected, &active.profile_id, &game.game_id)
                .map_err(|e| e.to_string())?;
            mounts
                .upsert(&MountRecord {
                    profile_id: active.profile_id.clone(),
                    game_id: game.game_id.clone(),
                    game_path: path.clone(),
                    target_path: expected.to_string_lossy().to_string(),
                    strategy: MountStrategy::Junction,
                    owner_token: game.game_id.clone(),
                    created_at: now_utc(),
                })
                .map_err(|e| e.to_string())?;
            mounted.push(path);
        }

        Ok(EnsureMountsResult {
            mounted,
            needs_take_over: pending,
        })
    }

    /// 对启动自检列出的目录执行接管并挂载（需用户已确认）。
    pub fn take_over_and_mount(
        &self,
        db: &SqliteDatabase,
        active: &ProfileContext,
        games: &[LocalGameConfig],
        saves_root: &Path,
        paths: &[String],
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let mounts = MountRepository::new(db);
        for path in paths {
            let Some(game) = games.iter().find(|g| {
                normalize_full_path(&g.save_path)
                    .map(|p| p.eq_ignore_ascii_case(path))
                    .unwrap_or(false)
            }) else {
                continue;
            };
            let destination = target_for(game, saves_root);
            let result = MountManager::take_over(
                Path::new(path),
                &destination,
                &active.profile_id,
                &game.game_id,
                true,
            )
            .and_then(|()| {
                mounts
                    .upsert(&MountRecord {
                        profile_id: active.profile_id.clone(),
                        game_id: game.game_id.clone(),
                        game_path: path.clone(),
                        target_path: destination.to_string_lossy().to_string(),
                        strategy: MountStrategy::Junction,
                        owner_token: game.game_id.clone(),
                        created_at: now_utc(),
                    })
                    .map_err(|e| crate::error::SyncError::msg(e.to_string()))
            });
            if let Err(err) = result {
                errors.push(format!("{path}: {err}"));
                tracing::error!("接管存档目录失败：{path}（{err}）");
            }
        }
        errors
    }

    /// 启动自检：回滚所有 InProgress 的切换事务（保守策略，绝不「往前完成」）。
    pub fn recover_in_progress_on_startup(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for mut journal in self.journals.load_in_progress() {
            tracing::warn!(
                "发现未完成的档案切换事务，按切换前归属回滚：{}",
                journal.swap_id
            );
            errors.extend(self.rollback(&mut journal));
        }
        errors
    }

    /// 回滚：把每条挂载点恢复到 OldTarget（旧档案的物理根）。
    fn rollback(&self, journal: &mut OwnerSwapJournal) -> Vec<String> {
        let mut errors = Vec::new();
        for entry in journal.entries.iter().rev() {
            let result = match entry.old_target.as_deref() {
                Some(old) if !old.is_empty() => MountManager::mount(
                    Path::new(&entry.path),
                    Path::new(old),
                    &journal.from_profile_id,
                    &entry.game_id,
                ),
                _ => MountManager::unmount(Path::new(&entry.path)),
            };
            if let Err(err) = result {
                errors.push(format!("{}: {err}", entry.path));
                tracing::error!("回滚挂载点失败：{}（{err}）", entry.path);
            }
        }
        journal.status = OwnerSwapStatus::RolledBack;
        if let Err(err) = self.journals.save(journal) {
            errors.push(format!("写入回滚状态失败: {err}"));
        }
        errors
    }
}

/// 档案内该游戏的物理存档目录：<档案存档根>/<gameId>。
fn target_for(game: &LocalGameConfig, saves_root: &Path) -> PathBuf {
    saves_root.join(safe_directory_name(&game.game_id))
}

fn safe_directory_name(game_id: &str) -> String {
    const INVALID: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    game_id
        .chars()
        .map(|c| if INVALID.contains(&c) || c.is_control() { '_' } else { c })
        .collect()
}

fn normalize_full_path(path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    let abs = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let text = abs.to_string_lossy().to_string();
    let trimmed = text.trim_end_matches(['\\', '/']).to_owned();
    Some(trimmed)
}

fn has_any_entry(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut it| it.next().is_some())
        .unwrap_or(false)
}
