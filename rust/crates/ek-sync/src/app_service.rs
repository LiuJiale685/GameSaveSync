// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 应用门面服务（对应 .NET GameSaveSyncAppService）：
//! 组合存储、快照、同步、冲突、恢复、挂载、多档案等引擎，供 UI 调用。
//! 核心业务逻辑不依赖 Slint（方案 10.2）。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ek_core::local::{
    ConflictRecord, ConflictResolution, DeviceInfoRecord, LocalGameConfig, PlaySessionEndReason,
    PlaySessionRecord, PlaySessionStats, ProfileContext, SyncTaskRecord,
};
use ek_core::models::{
    CommitInfo, DeviceRegistration, Manifest, SharedGameSettings, SharedPlaySession,
};
use ek_core::path::{is_under_root, paths_equal};
use ek_core::paths;
use ek_core::protocol::RepoIntegrityError;
use ek_core::time_util::{now_utc, try_parse_utc};
use ek_data::db::SqliteDatabase;
use ek_data::profiles::ProfileStore;
use ek_data::repositories::{
    AppSettingsRepository, AppliedVersionsRepository, CommitCacheRepository, ConflictRepository,
    DeviceRepository, GameRepository, PlaySessionRepository, RestoreJournalRepository,
    SyncTaskRepository,
};
use ek_fs::FileHasher;
use ek_snapshot::{SnapshotBuilder, SnapshotOptions};
use ek_storage::{FolderRepositoryStore, RepoFileService};

use crate::commit_manager::CommitManager;
use crate::conflict_resolver::{ConflictResolver, ResolutionResult};
use crate::error::SyncError;
use crate::owner_swap_journal::OwnerSwapJournalStore;
use crate::play_session_recorder::PlaySessionRecorder;
use crate::process::GameProcessChecker;
use crate::profile_switcher::{
    EnsureMountsResult, ProfileSwitchBlocker, ProfileSwitchResult, ProfileSwitcher,
};
use crate::restore_manager::{RestoreManager, RestoreResult};
use crate::sync_engine::{GameSyncReport, SyncEngine};

/// 仓库迁移进度（UI 提示用）。
#[derive(Debug, Clone, Copy)]
pub struct RepoMigrationProgress {
    /// 已复制文件数。
    pub copied_files: usize,
    /// 总文件数。
    pub total_files: usize,
    /// 已复制字节数。
    pub copied_bytes: u64,
    /// 总字节数。
    pub total_bytes: u64,
}

/// 仓库迁移结果。
#[derive(Debug, Clone)]
pub struct RepoMigrationResult {
    /// 迁移后的新仓库根目录（已绑定）。
    pub new_repo_path: String,
    /// 仓库 ID（迁移后保持不变）。
    pub repository_id: String,
    /// 已校验复制的文件数。
    pub copied_file_count: usize,
    /// 已校验复制的字节数。
    pub copied_bytes: u64,
    /// 旧目录是否已删除。
    pub source_cleared: bool,
    /// 旧目录删除失败时的错误信息。
    pub cleanup_error: Option<String>,
}

/// 进程名规范化（对应 .NET ProcessNameNormalizer）：统一保存为 "名称.exe"。
pub mod process_names {
    /// 后缀。
    pub const EXE_SUFFIX: &str = ".exe";

    /// 规范化为 "名称.exe"（去空白、去重复后缀、保留原始大小写）。
    pub fn normalize(name: &str) -> String {
        let mut trimmed = name.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        while trimmed.to_ascii_lowercase().ends_with(EXE_SUFFIX) {
            trimmed = trimmed[..trimmed.len() - EXE_SUFFIX.len()].trim_end();
        }
        if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}{EXE_SUFFIX}")
        }
    }

    /// 批量规范化：去空、去重（忽略大小写），保持首次出现顺序。
    pub fn normalize_all(names: &[String]) -> Vec<String> {
        let mut result = Vec::new();
        for name in names {
            let normalized = normalize(name);
            if normalized.is_empty() {
                continue;
            }
            if !result
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(&normalized))
            {
                result.push(normalized);
            }
        }
        result
    }

    /// 去掉 .exe 后缀，用于与进程名（不含后缀）比较。
    pub fn to_process_name(name: &str) -> String {
        let normalized = normalize(name);
        if normalized.is_empty() {
            String::new()
        } else {
            normalized[..normalized.len() - EXE_SUFFIX.len()].to_owned()
        }
    }
}

/// 应用门面服务。
pub struct AppService {
    db: Arc<SqliteDatabase>,
    profile: ProfileContext,
    profile_store: Option<ProfileStore>,
    saves_root: PathBuf,
    swap_journals: OwnerSwapJournalStore,
    process_checker: Arc<dyn GameProcessChecker>,

    // 可注入的引擎参数与目录（测试用；默认取配置值 / %LOCALAPPDATA%）
    snapshot_options: SnapshotOptions,
    temp_root: Option<PathBuf>,
    restore_journals_dir: Option<PathBuf>,
    conflict_export_root: Option<PathBuf>,

    // 引擎组件（绑定仓库后填充）
    store: Option<Arc<FolderRepositoryStore>>,
    repo_files: Option<RepoFileService<Arc<FolderRepositoryStore>>>,
    snapshot_builder: Option<SnapshotBuilder<Arc<FolderRepositoryStore>>>,
    commit_manager: Option<CommitManager<Arc<FolderRepositoryStore>>>,
    restore_manager: Option<RestoreManager<Arc<FolderRepositoryStore>>>,
    sync_engine: Option<SyncEngine<Arc<FolderRepositoryStore>>>,
    conflict_resolver: Option<ConflictResolver<Arc<FolderRepositoryStore>>>,

    device: Option<DeviceInfoRecord>,
    repo_path: Option<String>,

    // 会话同步节流
    session_synced_at: Mutex<HashMap<String, std::time::Instant>>,
    play_session_recorder: Mutex<Option<Arc<PlaySessionRecorder>>>,
}

impl AppService {
    /// 创建设置（不绑定仓库，调用 `initialize` 与 `bind_repository`）。
    pub fn new(
        db: Arc<SqliteDatabase>,
        profile: ProfileContext,
        profile_store: Option<ProfileStore>,
        process_checker: Arc<dyn GameProcessChecker>,
        swap_journal_directory: Option<PathBuf>,
    ) -> Self {
        let saves_root = match &profile_store {
            Some(store) => store.get_profile_saves_directory(&profile.profile_id),
            None => default_saves_root(&profile.profile_id),
        };
        let swap_journals = OwnerSwapJournalStore::new(
            swap_journal_directory.unwrap_or_else(OwnerSwapJournalStore::default_directory),
        );
        Self {
            db,
            profile,
            profile_store,
            saves_root,
            swap_journals,
            process_checker,
            snapshot_options: SnapshotOptions::default(),
            temp_root: None,
            restore_journals_dir: None,
            conflict_export_root: None,
            store: None,
            repo_files: None,
            snapshot_builder: None,
            commit_manager: None,
            restore_manager: None,
            sync_engine: None,
            conflict_resolver: None,
            device: None,
            repo_path: None,
            session_synced_at: Mutex::new(HashMap::new()),
            play_session_recorder: Mutex::new(None),
        }
    }

    /// 使用默认全局数据库创建（测试/便捷构造）：会创建本地数据库与设备身份。
    pub fn bootstrap(
        db_path: impl AsRef<Path>,
        profile: ProfileContext,
        saves_root: Option<PathBuf>,
        swap_journal_directory: Option<PathBuf>,
        process_checker: Arc<dyn GameProcessChecker>,
    ) -> Result<Self, SyncError> {
        let db = Arc::new(SqliteDatabase::open(db_path)?);
        let device = DeviceRepository::new(&db).get_or_create_device("Everkeep-Device")?;
        let mut service = Self::new(
            db,
            profile,
            None,
            process_checker,
            swap_journal_directory,
        );
        if let Some(root) = saves_root {
            service.saves_root = root;
        }
        service.device = Some(device);
        Ok(service)
    }

    // ---------- 基础访问器 ----------

    /// 当前档案上下文。
    pub fn profile(&self) -> &ProfileContext {
        &self.profile
    }

    /// 当前档案的存档物理根（junction 目标根）。
    pub fn profile_saves_root(&self) -> &Path {
        &self.saves_root
    }

    /// 配置的仓库根目录。
    pub fn repo_path(&self) -> Option<&str> {
        self.repo_path.as_deref()
    }

    /// 是否已绑定仓库。
    pub fn is_repository_bound(&self) -> bool {
        self.repo_files.is_some() && self.repo_path.is_some()
    }

    /// 当前设备身份。
    pub fn device(&self) -> Result<&DeviceInfoRecord, SyncError> {
        self.device
            .as_ref()
            .ok_or_else(|| SyncError::msg("尚未初始化，请先调用 initialize。"))
    }

    /// 本地数据库引用。
    pub fn db(&self) -> &Arc<SqliteDatabase> {
        &self.db
    }

    /// 档案存储（跨进程切换/清单读取用）。
    pub fn profile_store(&self) -> Option<&ProfileStore> {
        self.profile_store.as_ref()
    }

    /// 注入快照参数（测试用零延迟；正式用默认值）。
    pub fn with_snapshot_options(mut self, options: SnapshotOptions) -> Self {
        self.snapshot_options = options;
        self
    }

    /// 注入恢复临时根目录（避免测试污染真实 %LOCALAPPDATA%）。
    pub fn with_temp_root(mut self, temp_root: PathBuf) -> Self {
        self.temp_root = Some(temp_root);
        self
    }

    /// 注入恢复 journal 目录。
    pub fn with_restore_journals_dir(mut self, dir: PathBuf) -> Self {
        self.restore_journals_dir = Some(dir);
        self
    }

    /// 注入冲突导出根目录。
    pub fn with_conflict_export_root(mut self, root: PathBuf) -> Self {
        self.conflict_export_root = Some(root);
        self
    }

    // ---------- 初始化与仓库绑定 ----------

    /// 初始化：读取/创建设备身份；若给定仓库路径则绑定仓库。
    pub fn initialize(&mut self, repo_root_path: Option<&str>) -> Result<(), SyncError> {
        if self.device.is_none() {
            let machine = machine_name();
            let name = self.profile.decorated_device_name(&machine);
            self.device = Some(DeviceRepository::new(&self.db).get_or_create_device(&name)?);
        }
        if let Some(path) = repo_root_path.filter(|p| !p.trim().is_empty()) {
            self.bind_repository(path)?;
        }
        Ok(())
    }

    /// 绑定/切换仓库目录（读取/初始化 repo.json，注册设备，构建各引擎）。
    pub fn bind_repository(&mut self, repo_root_path: &str) -> Result<(), SyncError> {
        let store = Arc::new(
            FolderRepositoryStore::new(repo_root_path)
                .map_err(|e| SyncError::Io(e))?,
        );
        let repo_files = RepoFileService::new(store.clone());

        let repo = match repo_files.try_read_repo_info()? {
            Some(repo) => repo,
            None => repo_files.initialize_repo()?,
        };

        let device = self.device.clone().ok_or_else(|| {
            SyncError::msg("尚未初始化设备身份，请先调用 initialize。")
        })?;
        repo_files.register_device(&DeviceRegistration {
            schema_version: ek_core::protocol::SCHEMA_VERSION,
            device_id: device.device_id.clone(),
            device_name: self.profile.decorated_device_name(&device.device_name),
            created_at_utc: device.created_at.clone(),
        })?;

        let snapshot_builder =
            SnapshotBuilder::with_options(store.clone(), self.snapshot_options.clone());
        let commit_manager = CommitManager::new(repo_files.clone(), snapshot_builder.clone());

        let temp_root = self
            .temp_root
            .clone()
            .unwrap_or_else(default_temp_root);
        let journals_dir = self
            .restore_journals_dir
            .clone()
            .unwrap_or_else(default_restore_journals_dir);
        let restore_manager = RestoreManager::new(
            repo_files.clone(),
            snapshot_builder.clone(),
            temp_root,
            journals_dir,
        );
        let sync_engine = SyncEngine::new(
            repo_files.clone(),
            snapshot_builder.clone(),
            restore_manager.clone(),
            self.process_checker.clone(),
        );
        let export_root = self
            .conflict_export_root
            .clone()
            .unwrap_or_else(default_conflict_export_root);
        let conflict_resolver = ConflictResolver::new(
            repo_files.clone(),
            snapshot_builder.clone(),
            commit_manager.clone(),
            restore_manager.clone(),
            export_root,
        );

        // Windows canonicalize 会带 `\\?\` 前缀，展示/持久化时去掉。
        let root_text = store.root_path().to_string_lossy().to_string();
        let root_text = root_text.strip_prefix(r"\\?\").map(|s| s.to_owned()).unwrap_or(root_text);
        self.repo_path = Some(root_text);
        self.store = Some(store);
        self.repo_files = Some(repo_files);
        self.snapshot_builder = Some(snapshot_builder);
        self.commit_manager = Some(commit_manager);
        self.restore_manager = Some(restore_manager);
        self.sync_engine = Some(sync_engine);
        self.conflict_resolver = Some(conflict_resolver);

        tracing::info!("仓库已绑定：{}（repositoryId={}）", repo_root_path, repo.repository_id);
        Ok(())
    }

    // ---------- 游戏管理 ----------

    /// 新建游戏：生成新 gameId、创建共享 game.json、写本机配置并发布共享进程名。
    pub fn create_new_game(
        &self,
        name: &str,
        save_path: &str,
        process_names: Option<&[String]>,
        executable_path: Option<&str>,
    ) -> Result<LocalGameConfig, SyncError> {
        let repo_files = self.require_repo_files()?;
        let logical_key = uuid::Uuid::new_v4().hyphenated().to_string();
        let game_id = self.profile.resolve_repo_game_id(&logical_key);
        repo_files.ensure_game(&game_id, name, None)?;
        self.register_player_game(&game_id, &logical_key, name)?;

        let normalized = process_names::normalize_all(process_names.unwrap_or(&[]));
        let mut config = LocalGameConfig::new(&game_id, name);
        config.save_path = save_path.to_owned();
        config.process_names = normalized.clone();
        config.executable_path = executable_path.unwrap_or("").to_owned();

        let games = GameRepository::new(&self.db);
        games.add_or_update_game(&config)?;
        if !save_path.trim().is_empty() {
            games.set_save_path(&game_id, &self.device()?.device_id, save_path)?;
        }
        self.publish_shared_process_names(&game_id, &normalized)?;
        Ok(config)
    }

    /// 列出可绑定的仓库游戏（玩家作用域下仅本玩家名下）。
    pub fn list_repo_games(&self) -> Result<Vec<ek_core::models::SharedGameInfo>, SyncError> {
        let repo_files = self.require_repo_files()?;
        if !self.profile.is_player_scoped() {
            return Ok(repo_files.list_games()?);
        }
        let player = repo_files.try_read_player(&self.profile.player_id)?;
        let Some(player) = player else {
            return Ok(Vec::new());
        };
        let mut result = Vec::new();
        for entry in &player.games {
            if let Some(game) = repo_files.read_game(&entry.repo_game_id)? {
                result.push(game);
            }
        }
        Ok(result)
    }

    /// 把游戏登记到玩家身份文件（玩家作用域下用于过滤绑定列表）。
    fn register_player_game(
        &self,
        repo_game_id: &str,
        logical_game_key: &str,
        game_name: &str,
    ) -> Result<(), SyncError> {
        if !self.profile.is_player_scoped() {
            return Ok(());
        }
        let repo_files = self.require_repo_files()?;
        let display = if self.profile.display_name.is_empty() {
            machine_name()
        } else {
            self.profile.display_name.clone()
        };
        repo_files.ensure_player_game(
            &self.profile.player_id,
            &display,
            repo_game_id,
            logical_game_key,
            game_name,
        )?;
        Ok(())
    }

    /// 绑定仓库已有游戏：复用共享 gameId，映射本机 SavePath。
    pub fn bind_existing_game(
        &self,
        shared_game_id: &str,
        local_name: &str,
        save_path: &str,
        process_names: Option<&[String]>,
        executable_path: Option<&str>,
    ) -> Result<LocalGameConfig, SyncError> {
        let repo_files = self.require_repo_files()?;
        if self.profile.is_player_scoped() {
            let player = repo_files.try_read_player(&self.profile.player_id)?;
            let owned = player
                .as_ref()
                .and_then(|p| {
                    p.games
                        .iter()
                        .find(|g| g.repo_game_id.eq_ignore_ascii_case(shared_game_id))
                })
                .is_some();
            if !owned {
                return Err(SyncError::msg(format!(
                    "仓库游戏 {shared_game_id} 不属于当前玩家，无法绑定。请使用“新建游戏”创建独立存档线。"
                )));
            }
        }

        let shared = repo_files.read_game(shared_game_id)?.ok_or_else(|| {
            SyncError::msg(format!("仓库中不存在游戏 {shared_game_id}。"))
        })?;

        let names = if process_names.is_some_and(|n| !n.is_empty()) {
            process_names.unwrap().to_vec()
        } else {
            self.get_shared_process_names(shared_game_id)?
        };
        let normalized = process_names::normalize_all(&names);

        let mut config = LocalGameConfig::new(
            shared_game_id,
            if local_name.is_empty() {
                &shared.name
            } else {
                local_name
            },
        );
        config.save_path = save_path.to_owned();
        config.process_names = normalized;
        config.executable_path = executable_path.unwrap_or("").to_owned();

        let games = GameRepository::new(&self.db);
        games.add_or_update_game(&config)?;
        if !save_path.trim().is_empty() {
            games.set_save_path(shared_game_id, &self.device()?.device_id, save_path)?;
        }
        Ok(config)
    }

    /// 列出本机游戏（不含存档路径）。
    pub fn list_games(&self) -> Result<Vec<LocalGameConfig>, SyncError> {
        Ok(GameRepository::new(&self.db).list_games()?)
    }

    /// 列出本机游戏（含本设备存档路径，并合并仓库共享进程名）。
    pub fn list_games_with_save_path(&self) -> Result<Vec<LocalGameConfig>, SyncError> {
        let device_id = self.device()?.device_id.clone();
        let games_repo = GameRepository::new(&self.db);
        let mut games = games_repo.list_games_with_save_path(&device_id)?;
        let Some(repo_files) = &self.repo_files else {
            return Ok(games);
        };

        for game in &mut games {
            let shared = repo_files.read_game_settings(&game.game_id)?;
            let shared_names = shared
                .map(|s| process_names::normalize_all(&s.process_names))
                .unwrap_or_default();
            let effective = if !shared_names.is_empty() {
                shared_names
            } else {
                process_names::normalize_all(&game.process_names)
            };
            if effective.is_empty() || effective == game.process_names {
                continue;
            }
            game.process_names = effective;
            games_repo.add_or_update_game(game)?;
        }
        Ok(games)
    }

    /// 更新本机游戏配置并发布共享进程名。
    pub fn update_game(&self, config: &LocalGameConfig) -> Result<(), SyncError> {
        let mut normalized = config.clone();
        normalized.process_names = process_names::normalize_all(&config.process_names);
        let games = GameRepository::new(&self.db);
        games.add_or_update_game(&normalized)?;
        if !normalized.save_path.trim().is_empty() {
            games.set_save_path(
                &normalized.game_id,
                &self.device()?.device_id,
                &normalized.save_path,
            )?;
        }
        self.publish_shared_process_names(&normalized.game_id, &normalized.process_names)?;
        Ok(())
    }

    /// 读取仓库中的共享进程名（无则空）。
    pub fn get_shared_process_names(&self, game_id: &str) -> Result<Vec<String>, SyncError> {
        let Some(repo_files) = &self.repo_files else {
            return Ok(Vec::new());
        };
        let settings = repo_files.read_game_settings(game_id)?;
        Ok(settings
            .map(|s| process_names::normalize_all(&s.process_names))
            .unwrap_or_default())
    }

    /// 发布共享进程名（跨设备同步，后写者胜）。
    fn publish_shared_process_names(
        &self,
        game_id: &str,
        process_names: &[String],
    ) -> Result<(), SyncError> {
        let Some(repo_files) = &self.repo_files else {
            return Ok(());
        };
        repo_files.write_game_settings(&SharedGameSettings {
            schema_version: ek_core::protocol::SCHEMA_VERSION,
            game_id: game_id.to_owned(),
            process_names: process_names.to_vec(),
            updated_at_utc: now_utc(),
            updated_by_device_id: self.device()?.device_id.clone(),
        })?;
        Ok(())
    }

    /// 删除本机游戏配置与路径映射。
    pub fn remove_game(&self, game_id: &str) -> Result<(), SyncError> {
        Ok(GameRepository::new(&self.db).remove_game(game_id)?)
    }

    /// 设置游戏是否在列表中隐藏。
    pub fn set_game_hidden(&self, game_id: &str, hidden: bool) -> Result<(), SyncError> {
        let games = GameRepository::new(&self.db);
        let mut game = games
            .get_game(game_id)?
            .ok_or_else(|| SyncError::msg(format!("本地配置中不存在游戏 {game_id}。")))?;
        if game.is_hidden == hidden {
            return Ok(());
        }
        game.is_hidden = hidden;
        games.add_or_update_game(&game)?;
        Ok(())
    }

    // ---------- 备份与版本 ----------

    /// 手动为游戏创建快照并发布 Commit。
    pub fn backup_now(&self, game_id: &str, message: &str) -> Result<CommitInfo, SyncError> {
        let commit_manager = self.require_commit_manager()?;
        let game = self.require_game_paths(game_id)?;
        let applied = AppliedVersionsRepository::new(&self.db).get(game_id)?;
        let parent_ids: Vec<String> = applied.map(|a| vec![a.commit_id]).unwrap_or_default();

        let commit = commit_manager.create_commit(
            game_id,
            &self.device()?.device_id,
            &game.save_path,
            &parent_ids,
            message,
        )?;
        AppliedVersionsRepository::new(&self.db).set(
            game_id,
            &commit.commit_id,
            &commit.manifest_hash,
        )?;
        CommitCacheRepository::new(&self.db).upsert(&commit, true)?;
        Ok(commit)
    }

    /// 列出游戏的版本历史（扫描仓库全部 Commit）。
    pub fn list_versions(&self, game_id: &str) -> Result<Vec<CommitInfo>, SyncError> {
        let repo_files = self.require_repo_files()?;
        Ok(repo_files.list_commits(game_id)?)
    }

    /// 读取版本文件清单。
    pub fn get_manifest(
        &self,
        game_id: &str,
        manifest_hash: &str,
    ) -> Result<Option<Manifest>, SyncError> {
        let repo_files = self.require_repo_files()?;
        Ok(repo_files.try_read_manifest(game_id, manifest_hash)?)
    }

    // ---------- 同步与冲突 ----------

    /// 扫描游戏同步状态（方案 7.3 决策表）。
    pub fn scan_game(&self, game_id: &str) -> Result<GameSyncReport, SyncError> {
        let sync_engine = self.require_sync_engine()?;
        let game = self.require_game_paths(game_id)?;
        let exe = if game.executable_path.is_empty() {
            None
        } else {
            Some(game.executable_path.as_str())
        };
        sync_engine.scan_game(
            &self.db,
            game_id,
            &game.save_path,
            Some(&game.process_names),
            exe,
        )
    }

    /// 自动应用远端版本。
    pub fn apply_remote_version(&self, game_id: &str, commit_id: &str) -> Result<(), SyncError> {
        let sync_engine = self.require_sync_engine()?;
        let save_path = self.get_save_path(game_id)?;
        sync_engine.apply_remote_version(&self.db, game_id, commit_id, &save_path)
    }

    /// 处理冲突。
    pub fn resolve_conflict(
        &self,
        conflict_id: &str,
        resolution: ConflictResolution,
        selected_remote_commit_id: Option<&str>,
    ) -> Result<ResolutionResult, SyncError> {
        let resolver = self.require_conflict_resolver()?;
        let conflicts = ConflictRepository::new(&self.db).list_open()?;
        let conflict = conflicts
            .into_iter()
            .find(|c| c.conflict_id == conflict_id)
            .ok_or_else(|| SyncError::msg(format!("冲突记录 {conflict_id} 不存在或已处理。")))?;
        let save_path = self.get_save_path(&conflict.game_id)?;
        Ok(resolver.resolve(
            &self.db,
            &conflict,
            resolution,
            selected_remote_commit_id,
            &self.device()?.device_id,
            Path::new(&save_path),
        ))
    }

    /// 列出未处理冲突。
    pub fn list_conflicts(&self) -> Result<Vec<ConflictRecord>, SyncError> {
        Ok(ConflictRepository::new(&self.db).list_open()?)
    }

    // ---------- 恢复 ----------

    /// 恢复历史版本：先备份当前目录为 Commit，再安全应用目标版本，最后创建恢复 Commit。
    pub fn restore_version(
        &self,
        game_id: &str,
        target_commit_id: &str,
    ) -> Result<RestoreResult, SyncError> {
        let commit_manager = self.require_commit_manager()?;
        let restore_manager = self.require_restore_manager()?;
        let save_path = self.get_save_path(game_id)?;
        let applied = AppliedVersionsRepository::new(&self.db).get(game_id)?;

        let backup_parents: Vec<String> = applied.map(|a| vec![a.commit_id]).unwrap_or_default();
        let backup_commit = commit_manager.create_commit(
            game_id,
            &self.device()?.device_id,
            &save_path,
            &backup_parents,
            "恢复前自动备份",
        )?;

        let result = restore_manager.apply_commit(&self.db, game_id, target_commit_id, &save_path)?;
        if !result.success {
            return Ok(result);
        }

        let target = self.find_commit(game_id, target_commit_id)?;
        let mut parents: Vec<String> = vec![backup_commit.commit_id.clone(), target.commit_id.clone()];
        dedup_ignore_case(&mut parents);
        let restore_commit = commit_manager.create_commit_referencing_existing_manifest(
            game_id,
            &self.device()?.device_id,
            &target.manifest_hash,
            &parents,
            "恢复历史版本",
        )?;
        AppliedVersionsRepository::new(&self.db).set(
            game_id,
            &restore_commit.commit_id,
            &restore_commit.manifest_hash,
        )?;
        Ok(result)
    }

    /// 启动时恢复未完成恢复任务：崩溃残留回滚。
    pub fn recover_pending_restores(&self) -> Result<(), SyncError> {
        let pending = RestoreJournalRepository::new(&self.db).list_pending()?;
        for record in pending {
            let save_path = match self.get_save_path(&record.game_id) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let Some(restore_manager) = &self.restore_manager else {
                continue;
            };
            if let Err(err) = restore_manager.rollback_pending_restore(&self.db, &record, &save_path) {
                tracing::error!("未完成恢复 {} 无法自动回滚: {err}", record.restore_id);
            }
        }
        Ok(())
    }

    /// 启动时重置未完成同步任务（Running 残留重置为 Pending）。
    pub fn recover_pending_tasks(&self) -> Result<Vec<SyncTaskRecord>, SyncError> {
        Ok(SyncTaskRepository::new(&self.db).list_incomplete()?)
    }

    // ---------- 仓库迁移 ----------

    /// 仓库迁移：复制全部内容并校验，切换绑定并更新设置；可选择清理旧目录。
    pub fn migrate_repository(
        &mut self,
        new_repo_root_path: &str,
        clear_source_repository: bool,
    ) -> Result<RepoMigrationResult, SyncError> {
        // 迁移前检查源仓库有效
        {
            let repo_files = self.require_repo_files()?;
            if repo_files.try_read_repo_info()?.is_none() {
                return Err(SyncError::Integrity(RepoIntegrityError::Missing(
                    "当前仓库缺少 repo.json，无法迁移。".to_owned(),
                )));
            }
        }

        if new_repo_root_path.trim().is_empty() {
            return Err(SyncError::msg("新仓库目录不能为空。"));
        }

        let source_root = normalize_abs(&self.require_repo_path()?)?;
        let target_root = normalize_abs(new_repo_root_path.trim())?;

        if paths_equal(&source_root, &target_root) {
            return Err(SyncError::msg("新仓库目录与当前仓库相同，无需迁移。"));
        }
        if is_under_root(&target_root, &source_root) || is_under_root(&source_root, &target_root) {
            return Err(SyncError::msg(
                "新仓库目录不能位于当前仓库目录之内，也不能包含当前仓库目录。",
            ));
        }

        let source_repo = {
            let repo_files = self.require_repo_files()?;
            repo_files
                .try_read_repo_info()?
                .ok_or_else(|| {
                    SyncError::Integrity(RepoIntegrityError::Missing(
                        "当前仓库缺少 repo.json，无法迁移。".to_owned(),
                    ))
                })?
        };

        // 目标目录校验
        let target_dir = Path::new(&target_root);
        if !target_dir.exists() {
            fs::create_dir_all(target_dir)?;
        } else if !target_dir.join(paths::REPO_INFO_KEY).exists()
            && fs::read_dir(target_dir).map(|mut it| it.next().is_some()).unwrap_or(false)
        {
            return Err(SyncError::msg(format!(
                "目标目录非空且不是 Everkeep 仓库：{target_root}"
            )));
        }

        let target_store = FolderRepositoryStore::new(&target_root).map_err(SyncError::Io)?;
        let target_repo_files = RepoFileService::new(target_store);
        if let Some(target_repo) = target_repo_files.try_read_repo_info()? {
            if !target_repo.repository_id.eq_ignore_ascii_case(&source_repo.repository_id) {
                return Err(SyncError::msg(format!(
                    "目标目录已存放另一个仓库（repositoryId={}），为避免数据混在一起，迁移已取消。",
                    target_repo.repository_id
                )));
            }
        }

        // 枚举源所有文件（跳过临时残留）
        let source_files = enumerate_files_excluding_temp(Path::new(&source_root))?;
        let mut copied_files = 0usize;
        let mut copied_bytes = 0u64;

        for source_file in &source_files {
            let relative = source_file
                .strip_prefix(&source_root)
                .map_err(|e| SyncError::msg(e.to_string()))?;
            let target_file = Path::new(&target_root).join(relative);
            copied_bytes += copy_file_verified(source_file, &target_file)?;
            copied_files += 1;
        }

        // 复制完成后再次确认仓库身份，然后切换绑定
        let migrated_repo = target_repo_files
            .try_read_repo_info()?
            .ok_or_else(|| {
                SyncError::Integrity(RepoIntegrityError::Missing(format!(
                    "迁移后目标目录缺少 repo.json：{target_root}"
                )))
            })?;
        if !migrated_repo
            .repository_id
            .eq_ignore_ascii_case(&source_repo.repository_id)
        {
            return Err(SyncError::Integrity(RepoIntegrityError::Other(
                "迁移后目标仓库的 repositoryId 与源仓库不一致。".to_owned(),
            )));
        }

        self.bind_repository(&target_root)?;
        AppSettingsRepository::new(&self.db).set(
            ek_data::repositories::settings_keys::REPO_PATH,
            &target_root,
        )?;

        let mut source_cleared = false;
        let mut cleanup_error = None;
        if clear_source_repository {
            match fs::remove_dir_all(&source_root) {
                Ok(()) => source_cleared = true,
                Err(err) => {
                    cleanup_error = Some(err.to_string());
                    tracing::warn!("迁移完成但旧目录清理失败：{source_root}（{err}）");
                }
            }
        }

        Ok(RepoMigrationResult {
            new_repo_path: target_root,
            repository_id: migrated_repo.repository_id,
            copied_file_count: copied_files,
            copied_bytes,
            source_cleared,
            cleanup_error,
        })
    }

    // ---------- 档案多用户：挂载与切换 ----------

    /// 启动自检：回滚未完成的切换事务，并确保当前档案的游戏路径指向自己的存档根。
    pub fn initialize_profile_mounts(&self) -> Result<EnsureMountsResult, SyncError> {
        let switcher = self.profile_switcher();
        for error in switcher.recover_in_progress_on_startup() {
            tracing::warn!("启动回滚未完成：{error}");
        }
        let games = self.list_games_with_save_path()?;
        let result = switcher
            .ensure_mounted(&self.db, &self.profile, &games, &self.saves_root)
            .map_err(SyncError::msg)?;
        Ok(result)
    }

    /// 用户确认后，接管启动自检列出的存档目录并挂载。
    pub fn take_over_profile_mounts(&self, paths: &[String]) -> Result<Vec<String>, SyncError> {
        let games = self.list_games_with_save_path()?;
        Ok(self.profile_switcher().take_over_and_mount(
            &self.db,
            &self.profile,
            &games,
            &self.saves_root,
            paths,
        ))
    }

    /// 检查是否允许切换档案。
    pub fn check_profile_switch(&self) -> Result<Option<ProfileSwitchBlocker>, SyncError> {
        let games = self.list_games_with_save_path()?;
        Ok(self.profile_switcher().check(&games))
    }

    /// 切换前需要首次接管的目录。
    pub fn get_pending_take_overs(&self) -> Result<Vec<String>, SyncError> {
        let games = self.list_games_with_save_path()?;
        Ok(self.profile_switcher().find_pending_take_overs(&games))
    }

    /// 下线当前档案：首次接管 → 卸载全部挂载点。
    pub fn prepare_profile_switch(
        &self,
        target_profile_id: &str,
        confirm_take_over: bool,
    ) -> Result<ProfileSwitchResult, SyncError> {
        let games = self.list_games_with_save_path()?;
        Ok(self.profile_switcher().switch_offline(
            &self.db,
            &self.profile,
            &games,
            &self.saves_root,
            target_profile_id,
            confirm_take_over,
        ))
    }

    /// 档案切换器（借用当前 journal 目录与进程检查器）。
    fn profile_switcher(&self) -> ProfileSwitcher {
        ProfileSwitcher::new(
            OwnerSwapJournalStore::new(self.swap_journals.directory().to_path_buf()),
            self.process_checker.clone(),
        )
    }

    // ---------- 游戏时长统计 ----------

    /// 某游戏时长汇总（查询前与仓库双向同步会话，跨设备累加）。
    pub fn get_game_play_stats(&self, game_id: &str) -> Result<PlaySessionStats, SyncError> {
        self.sync_play_sessions(game_id, false);
        Ok(PlaySessionRepository::new(&self.db).get_stats(game_id)?)
    }

    /// 某游戏最近会话明细。
    pub fn get_recent_play_sessions(
        &self,
        game_id: &str,
        top_n: usize,
    ) -> Result<Vec<PlaySessionRecord>, SyncError> {
        self.sync_play_sessions(game_id, false);
        Ok(PlaySessionRepository::new(&self.db).get_recent_sessions(game_id, top_n as i64)?)
    }

    /// 某游戏已结束会话次数。
    pub fn count_finished_play_sessions(&self, game_id: &str) -> Result<usize, SyncError> {
        Ok(PlaySessionRepository::new(&self.db)
            .count_finished_sessions(game_id)? as usize)
    }

    /// 会话同步节流（15s）。
    fn should_skip_session_sync(&self, game_id: &str, force: bool) -> bool {
        let now = std::time::Instant::now();
        let mut guard = self.session_synced_at.lock().unwrap_or_else(|e| e.into_inner());
        if !force {
            if let Some(last) = guard.get(game_id) {
                if now.duration_since(*last) < std::time::Duration::from_secs(15) {
                    return true;
                }
            }
        }
        guard.insert(game_id.to_owned(), now);
        false
    }

    /// 与共享仓库双向同步某游戏会话。错误只记日志，不影响本机统计。
    pub fn sync_play_sessions(&self, game_id: &str, force: bool) {
        if self.repo_files.is_none() {
            return;
        }
        if self.should_skip_session_sync(game_id, force) {
            return;
        }
        let result = (|| -> Result<(), SyncError> {
            let repo_files = self.require_repo_files()?;
            let device_id = self.device()?.device_id.clone();

            // 1) 发布本机已结束的本地会话
            let local = PlaySessionRepository::new(&self.db).get_finished_local_sessions(game_id)?;
            for session in local {
                repo_files.write_play_session(&SharedPlaySession {
                    schema_version: ek_core::protocol::SCHEMA_VERSION,
                    session_id: session.session_id.clone(),
                    game_id: game_id.to_owned(),
                    device_id: device_id.clone(),
                    started_at: session.started_at.clone(),
                    ended_at: session.ended_at.clone(),
                    end_reason: session.end_reason.as_i32(),
                    duration_seconds: session.duration_seconds,
                })?;
            }

            // 2) 导入其他设备的会话（按 SessionId 去重）
            let remote = repo_files.list_play_sessions(game_id)?;
            let mut imported = Vec::new();
            for session in remote {
                if session.device_id.eq_ignore_ascii_case(&device_id) {
                    continue;
                }
                if session.end_reason == 0 || session.ended_at.trim().is_empty() {
                    continue;
                }
                if try_parse_utc(&session.started_at).is_none()
                    || try_parse_utc(&session.ended_at).is_none()
                {
                    continue;
                }
                imported.push(PlaySessionRecord {
                    session_id: session.session_id,
                    game_id: game_id.to_owned(),
                    started_at: session.started_at,
                    ended_at: session.ended_at,
                    end_reason: PlaySessionEndReason::from_i32_or(
                        session.end_reason,
                        PlaySessionEndReason::NormalExit,
                    ),
                    duration_seconds: session.duration_seconds,
                });
            }
            PlaySessionRepository::new(&self.db).import_sessions(&imported)?;
            Ok(())
        })();
        if let Err(err) = result {
            tracing::warn!("同步游戏 {game_id} 的运行会话失败，本次按本机数据统计: {err}");
        }
    }

    /// 导出全部会话明细为 CSV（UTF-8 带 BOM）。返回写入路径。
    pub fn export_play_sessions_csv(&self, file_path: &str) -> Result<String, SyncError> {
        let games = self.list_games()?;
        for game in &games {
            self.sync_play_sessions(&game.game_id, false);
        }
        let sessions = PlaySessionRepository::new(&self.db).get_all_sessions()?;
        let name_by_id: HashMap<String, String> = games
            .into_iter()
            .map(|g| (g.game_id.to_ascii_lowercase(), g.name))
            .collect();

        let mut out = String::new();
        out.push('\u{FEFF}');
        out.push_str("游戏名,GameId,会话ID,开始时间,结束时间,时长(秒),结束原因");
        out.push_str("\r\n");
        for s in &sessions {
            let game_name = name_by_id
                .get(&s.game_id.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| s.game_id.clone());
            let row = [
                csv_escape(&game_name),
                csv_escape(&s.game_id),
                csv_escape(&s.session_id),
                csv_escape(&format_local(&s.started_at)),
                csv_escape(&format_local(&s.ended_at)),
                s.duration_seconds.to_string(),
                csv_escape(&describe_end_reason(s.end_reason)),
            ];
            out.push_str(&row.join(","));
            out.push_str("\r\n");
        }
        fs::write(file_path, out.as_bytes())?;
        Ok(file_path.to_owned())
    }

    // ---------- 统计 ----------

    /// 仓库对象数与体积统计。
    pub fn get_repo_stats(&self) -> Result<(usize, u64), SyncError> {
        let repo_files = self.require_repo_files()?;
        let snapshot_builder = self.require_snapshot_builder()?;
        let _ = repo_files;
        Ok(snapshot_builder.object_store().get_stats()?)
    }

    /// 重新生成设备 ID（环境克隆后使用）。
    pub fn regenerate_device_id(&mut self) -> Result<DeviceInfoRecord, SyncError> {
        let machine = machine_name();
        let name = self.profile.decorated_device_name(&machine);
        let device = DeviceRepository::new(&self.db).regenerate_device(&name)?;
        self.device = Some(device.clone());
        if let Some(path) = self.repo_path.clone() {
            self.bind_repository(&path)?;
        }
        Ok(device)
    }

    /// 创建用于当前数据库的会话记录器并挂到服务上。
    pub fn attach_play_session_recorder(&self) -> Arc<PlaySessionRecorder> {
        let recorder = Arc::new(PlaySessionRecorder::new(self.db.clone(), None));
        if let Ok(mut guard) = self.play_session_recorder.lock() {
            *guard = Some(recorder.clone());
        }
        recorder
    }

    // ---------- 内部辅助 ----------

    fn require_repo_files(&self) -> Result<&RepoFileService<Arc<FolderRepositoryStore>>, SyncError> {
        self.repo_files
            .as_ref()
            .ok_or_else(|| SyncError::msg("尚未绑定同步仓库，请先在设置中配置仓库目录。"))
    }

    fn require_repo_path(&self) -> Result<String, SyncError> {
        self.repo_path
            .clone()
            .ok_or_else(|| SyncError::msg("尚未绑定同步仓库，请先在设置中配置仓库目录。"))
    }

    fn require_snapshot_builder(
        &self,
    ) -> Result<&SnapshotBuilder<Arc<FolderRepositoryStore>>, SyncError> {
        self.snapshot_builder
            .as_ref()
            .ok_or_else(|| SyncError::msg("尚未绑定同步仓库，请先在设置中配置仓库目录。"))
    }

    fn require_commit_manager(&self) -> Result<&CommitManager<Arc<FolderRepositoryStore>>, SyncError> {
        self.commit_manager
            .as_ref()
            .ok_or_else(|| SyncError::msg("尚未绑定同步仓库，请先在设置中配置仓库目录。"))
    }

    fn require_restore_manager(&self) -> Result<&RestoreManager<Arc<FolderRepositoryStore>>, SyncError> {
        self.restore_manager
            .as_ref()
            .ok_or_else(|| SyncError::msg("尚未绑定同步仓库，请先在设置中配置仓库目录。"))
    }

    fn require_sync_engine(&self) -> Result<&SyncEngine<Arc<FolderRepositoryStore>>, SyncError> {
        self.sync_engine
            .as_ref()
            .ok_or_else(|| SyncError::msg("尚未绑定同步仓库，请先在设置中配置仓库目录。"))
    }

    fn require_conflict_resolver(
        &self,
    ) -> Result<&ConflictResolver<Arc<FolderRepositoryStore>>, SyncError> {
        self.conflict_resolver
            .as_ref()
            .ok_or_else(|| SyncError::msg("尚未绑定同步仓库，请先在设置中配置仓库目录。"))
    }

    fn require_game_paths(&self, game_id: &str) -> Result<LocalGameConfig, SyncError> {
        let games = GameRepository::new(&self.db);
        let mut game = games
            .get_game(game_id)?
            .ok_or_else(|| SyncError::msg(format!("本地配置中不存在游戏 {game_id}。")))?;
        game.save_path = self.get_save_path(game_id)?;
        Ok(game)
    }

    fn get_save_path(&self, game_id: &str) -> Result<String, SyncError> {
        let device_id = self.device()?.device_id.clone();
        let path = GameRepository::new(&self.db).get_save_path(game_id, &device_id)?;
        match path {
            Some(p) if !p.trim().is_empty() => Ok(p),
            _ => Err(SyncError::msg(format!(
                "游戏 {game_id} 尚未设置本机存档目录，请先在游戏页“编辑…”中填写存档目录。"
            ))),
        }
    }

    fn find_commit(&self, game_id: &str, commit_id: &str) -> Result<CommitInfo, SyncError> {
        let repo_files = self.require_repo_files()?;
        repo_files
            .list_commits(game_id)?
            .into_iter()
            .find(|c| c.commit_id.eq_ignore_ascii_case(commit_id))
            .ok_or_else(|| {
                SyncError::Integrity(RepoIntegrityError::Missing(format!(
                    "Commit {commit_id} 不存在。"
                )))
            })
    }
}

// ---------- 自由函数辅助 ----------

fn dedup_ignore_case(items: &mut Vec<String>) {
    let mut seen: Vec<String> = Vec::new();
    items.retain(|item| {
        let lower = item.to_ascii_lowercase();
        if seen.contains(&lower) {
            false
        } else {
            seen.push(lower);
            true
        }
    });
}

fn machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Everkeep-PC".to_owned())
}

fn default_saves_root(profile_id: &str) -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Everkeep")
        .join("profiles")
        .join(profile_id)
        .join("saves")
}

fn default_temp_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Everkeep").join("temp")
}

fn default_restore_journals_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    ek_data::repositories::journals_directory(&base)
}

fn default_conflict_export_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Everkeep").join("conflict-export")
}

fn normalize_abs(path: &str) -> Result<String, SyncError> {
    let p = Path::new(path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()?.join(p)
    };
    // 若路径存在则做一次规范化（消除 .. 与大小写差异的隐患）
    let abs = fs::canonicalize(&abs).unwrap_or(abs);
    let text = abs.to_string_lossy().to_string();
    // Windows canonicalize 会带 `\\?\` 前缀，展示/持久化时去掉。
    Ok(text.strip_prefix(r"\\?\").map(|s| s.to_owned()).unwrap_or(text))
}

fn enumerate_files_excluding_temp(root: &Path) -> Result<Vec<PathBuf>, SyncError> {
    let mut result = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                if is_temp_artifact(&path) {
                    continue;
                }
                result.push(path);
            }
        }
    }
    result.sort();
    Ok(result)
}

fn is_temp_artifact(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.starts_with('.') && name.to_ascii_lowercase().ends_with(".tmp")
}

fn copy_file_verified(source: &Path, target: &Path) -> Result<u64, SyncError> {
    let source_len = fs::metadata(source)?.len();

    if target.exists() {
        if fs::metadata(target)?.len() == source_len {
            let source_hash = FileHasher::compute_sha256(source)?;
            let target_hash = FileHasher::compute_sha256(target)?;
            if source_hash == target_hash {
                return Ok(source_len);
            }
        }
        return Err(SyncError::Integrity(RepoIntegrityError::Other(format!(
            "目标仓库已存在内容不同的同名文件：{}",
            target.display()
        ))));
    }

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = target.with_file_name(format!(
        "{}.{}.tmp",
        target.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        uuid::Uuid::new_v4().simple()
    ));
    let result = (|| -> Result<(), SyncError> {
        fs::copy(source, &temp)?;
        let source_hash = FileHasher::compute_sha256(source)?;
        let temp_hash = FileHasher::compute_sha256(&temp)?;
        if source_hash != temp_hash {
            return Err(SyncError::Integrity(RepoIntegrityError::Other(format!(
                "复制校验失败：{}",
                source.display()
            ))));
        }
        fs::rename(&temp, target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    Ok(source_len)
}

fn format_local(utc: &str) -> String {
    match try_parse_utc(utc) {
        Some(dt) => {
            // 本机时区偏移从系统读取（中国标准时间 +8）；读取失败时按 UTC 显示。
            let local = dt.to_offset(local_utc_offset());
            let format = time::format_description::parse_borrowed::<1>(
                "[year]-[month]-[day] [hour]:[minute]:[second]",
            );
            match format {
                Ok(fmt) => local.format(&fmt).unwrap_or_else(|_| utc.to_owned()),
                Err(_) => utc.to_owned(),
            }
        }
        None => utc.to_owned(),
    }
}

/// 本机时区偏移（Windows 用 GetTimeZoneInformation，失败回退 UTC）。
#[cfg(windows)]
fn local_utc_offset() -> time::UtcOffset {
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    // GetTimeZoneInformation 返回：0=未知、1=标准时间、2=夏令时。
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
    unsafe {
        let mut tzi = TIME_ZONE_INFORMATION::default();
        let id = GetTimeZoneInformation(&mut tzi);
        // Bias 为 UTC - 本地（分钟）；夏令时额外叠加 DaylightBias。
        let bias_minutes = if id == TIME_ZONE_ID_DAYLIGHT {
            tzi.Bias + tzi.DaylightBias
        } else {
            tzi.Bias + tzi.StandardBias
        };
        time::UtcOffset::from_whole_seconds(-bias_minutes * 60).unwrap_or(time::UtcOffset::UTC)
    }
}

#[cfg(not(windows))]
fn local_utc_offset() -> time::UtcOffset {
    time::UtcOffset::UTC
}

fn describe_end_reason(reason: PlaySessionEndReason) -> String {
    match reason {
        PlaySessionEndReason::NormalExit => "正常退出".to_owned(),
        PlaySessionEndReason::AppClosed => "程序关闭时仍在运行".to_owned(),
        PlaySessionEndReason::Interrupted => "中断（异常结束）".to_owned(),
        PlaySessionEndReason::Running => "未知".to_owned(),
    }
}

fn csv_escape(value: &str) -> String {
    if value.contains('"') || value.contains(',') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// 供外部访问的冲突状态类型（不额外抽象，仅重新导出方便 UI 使用）。
pub use ek_core::local::ConflictStatusValue as AppConflictStatus;

/// 供外部访问的挂载管理器。
pub use crate::mount_manager::MountManager as AppMountManager;
