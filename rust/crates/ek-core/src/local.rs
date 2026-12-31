// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 设备本地模型与枚举（只存本机 SQLite / profiles.json，绝不写入共享仓库）。
//! 对应 .NET 参考实现：LocalGameConfig / ProfileModels / MountModels / SyncEnums / Schema 枚举。

use serde::{Deserialize, Serialize};

use crate::game_ids;

/// 以 i32 存储的枚举辅助宏（与 SQLite 整数列 / JSON 数值一致）。
macro_rules! int_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $($(#[$vmeta:meta])* $variant:ident = $val:expr),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(i32)]
        pub enum $name {
            $($(#[$vmeta])* $variant = $val),+
        }

        impl $name {
            /// 转为 i32（用于数据库/JSON 持久化）。
            pub fn as_i32(self) -> i32 {
                self as i32
            }

            /// 由 i32 还原，未知值返回 None。
            pub fn from_i32(value: i32) -> Option<Self> {
                match value {
                    $($val => Some(Self::$variant),)+
                    _ => None,
                }
            }

            /// 由 i32 还原，未知值取回退值。
            pub fn from_i32_or(value: i32, fallback: Self) -> Self {
                Self::from_i32(value).unwrap_or(fallback)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_i32(self.as_i32())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = i32::deserialize(deserializer)?;
                Self::from_i32(value)
                    .ok_or_else(|| serde::de::Error::custom(format!("未知的枚举值: {value}")))
            }
        }
    };
}

int_enum! {
    /// 游戏运行会话结束原因（PlaySessions.EndReason）。
    pub enum PlaySessionEndReason {
        /// 进行中（EndedAt 为 NULL）。
        Running = 0,
        /// 正常退出（监控检测到进程退出）。
        NormalExit = 1,
        /// App 退出时游戏仍在运行。
        AppClosed = 2,
        /// 崩溃 / 断电中断（启动时孤儿收尾）。
        Interrupted = 3,
    }
}

int_enum! {
    /// 恢复任务状态（RestoreJournals.Status）。
    pub enum RestoreJournalStatus {
        /// 进行中（可能中断）。
        InProgress = 1,
        /// 已完成。
        Completed = 2,
        /// 已回滚。
        RolledBack = 3,
        /// 已放弃。
        Abandoned = 4,
    }
}

int_enum! {
    /// 同步任务状态（SyncTasks.Status）。
    pub enum TaskStatusValue {
        /// 待执行。
        Pending = 0,
        /// 执行中。
        Running = 1,
        /// 已完成。
        Completed = 2,
        /// 失败。
        Failed = 3,
    }
}

int_enum! {
    /// 冲突状态（Conflicts.Status）。
    pub enum ConflictStatusValue {
        /// 待处理。
        Open = 0,
        /// 已解决。
        Resolved = 1,
        /// 已忽略。
        Ignored = 2,
    }
}

int_enum! {
    /// 同步任务类型（SyncTasks.TaskType）。
    pub enum SyncTaskType {
        /// 从游戏目录构建快照并发布 Commit。
        Backup = 0,
        /// 应用远端/历史版本到本地游戏目录。
        ApplyVersion = 1,
        /// 恢复指定历史版本。
        Restore = 2,
        /// 仓库扫描。
        RepoScan = 3,
    }
}

int_enum! {
    /// 冲突处理选项（方案 §7.4）。
    pub enum ConflictResolution {
        /// 保留本机版本：将本机当前存档创建为新 Commit，保留远端并行版本。
        KeepLocal = 0,
        /// 使用云端版本：先快照备份本机当前存档，再应用选定的远端版本。
        UseRemote = 1,
        /// 分别保留两个版本到临时目录，由用户检查后选择。
        KeepBothToTemp = 2,
    }
}

int_enum! {
    /// 同步状态（方案 §5.4）。注意区分“本地写入完成”与“云端上传成功”。
    pub enum SyncStatus {
        /// 本地快照构建完成。
        LocalSnapshotReady = 0,
        /// 已写入同步目录，云端上传状态未知。
        WaitingForCloudSync = 1,
        /// 其他设备已发现该版本。
        RemoteVersionDiscovered = 2,
        /// 其他设备已取得并校验全部依赖文件。
        RemoteVersionVerified = 3,
        /// 发现并行版本或本地未提交修改。
        ConflictDetected = 4,
        /// Commit/Manifest/Object 尚未全部同步到本机。
        WaitingForFiles = 5,
        /// 已确认恢复目标，等待安全恢复。
        RestorePending = 6,
        /// 操作失败，需要重试或用户介入。
        Failed = 7,
    }
}

int_enum! {
    /// 本地存档目录相对上次应用 Manifest 的状态（方案 §7.3）。
    pub enum LocalDirectoryState {
        /// 目录内容与基线 Manifest 一致。
        Clean = 0,
        /// 目录内容与基线 Manifest 不一致（有未提交修改）。
        Dirty = 1,
        /// 基线不明确（从未应用过任何版本）。
        UnknownBaseline = 2,
        /// 目录不存在或为空。
        EmptyOrMissing = 3,
    }
}

int_enum! {
    /// 每游戏挂载策略（docs/多用户方案.md §6.2）。
    pub enum MountStrategy {
        /// 目录 junction（默认）：切换只改指向，秒级完成。
        Junction = 0,
        /// 真实移动互换：适用于单文件存档或已在云盘目录内的路径。
        MoveSwap = 1,
        /// 不接管，只提示（反作弊 / 启动器解析真实路径等）。
        Unsupported = 2,
    }
}

int_enum! {
    /// 归属判定结果（docs/多用户方案.md §6.3）。
    pub enum OwnershipState {
        /// 无标记：来历不明，必须走接管确认。
        Unknown = 0,
        /// 标记 profileId 与当前一致：本档案的，直接使用。
        Owned = 1,
        /// 标记 profileId 不同：别的档案的，提示冲突并要求显式处理。
        Foreign = 2,
        /// 有标记但指纹不匹配：被外部改动过，按来历不明处理。
        Tampered = 3,
    }
}

int_enum! {
    /// 档案切换事务状态。
    pub enum OwnerSwapStatus {
        /// 进行中。
        InProgress = 0,
        /// 已完成。
        Completed = 1,
        /// 已回滚。
        RolledBack = 2,
    }
}

/// 设备本地的游戏配置（保存于本机 SQLite，绝不写入共享仓库）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalGameConfig {
    /// 游戏 ID（默认档案为逻辑 ID；非默认档案的仓库键由 ProfileContext 推导）。
    pub game_id: String,
    /// 显示名称。
    pub name: String,
    /// 本机存档目录（设备本地，各设备可不同）。
    pub save_path: String,
    /// 可选进程名列表，用于判断游戏是否运行。
    pub process_names: Vec<String>,
    /// 游戏可执行文件完整路径（本地配置，空串表示未配置）。
    pub executable_path: String,
    /// 是否自动备份。
    pub auto_backup: bool,
    /// 是否自动恢复/同步。
    pub auto_restore: bool,
    /// 是否在游戏列表中隐藏（仅影响显示）。
    pub is_hidden: bool,
}

impl LocalGameConfig {
    /// 新建一份默认配置（AutoBackup/AutoRestore 为 true）。
    pub fn new(game_id: &str, name: &str) -> Self {
        Self {
            game_id: game_id.to_owned(),
            name: name.to_owned(),
            save_path: String::new(),
            process_names: Vec::new(),
            executable_path: String::new(),
            auto_backup: true,
            auto_restore: true,
            is_hidden: false,
        }
    }
}

/// 本机档案（Profile = 玩家 × 本机，docs/多用户方案.md §5）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileRecord {
    /// 本机档案 ID（state.db 目录名）。
    pub profile_id: String,
    /// 玩家身份（跨机器稳定），对应共享仓库 players/<playerId>.json。
    pub player_id: String,
    /// 档案显示名。
    pub display_name: String,
    /// 默认档案（老数据升级而来）：沿用原有 gameId 作为仓库路径键。
    pub is_default: bool,
    /// 创建时间（UTC）。
    pub created_at_utc: String,
    /// 头像图片路径（绝对路径）；空表示未设置。
    #[serde(default)]
    pub avatar_path: String,
}

/// profiles.json 结构（机器级档案清单与机器级配置）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesFile {
    /// schema 版本（当前 1）。
    #[serde(default = "default_profiles_schema_version")]
    pub schema_version: i32,
    /// 机器级仓库路径（所有档案共享同一仓库）。
    #[serde(default)]
    pub repo_path: String,
    /// 当前档案 ID。
    #[serde(default)]
    pub current_profile_id: String,
    /// 档案列表。
    #[serde(default)]
    pub profiles: Vec<ProfileRecord>,
    /// 档案选择窗口“自动进入上次档案”勾选状态。
    #[serde(default)]
    pub auto_enter: bool,
}

/// profiles.json 当前 schema 版本。
pub const PROFILES_SCHEMA_VERSION: i32 = 1;

fn default_profiles_schema_version() -> i32 {
    PROFILES_SCHEMA_VERSION
}

impl Default for ProfilesFile {
    fn default() -> Self {
        Self {
            schema_version: PROFILES_SCHEMA_VERSION,
            repo_path: String::new(),
            current_profile_id: String::new(),
            profiles: Vec::new(),
            auto_enter: false,
        }
    }
}

impl ProfilesFile {
    /// 按 profileId 查找（大小写不敏感）。
    pub fn find(&self, profile_id: &str) -> Option<&ProfileRecord> {
        self.profiles
            .iter()
            .find(|p| p.profile_id.eq_ignore_ascii_case(profile_id))
    }

    /// 按 profileId 查找可变引用。
    pub fn find_mut(&mut self, profile_id: &str) -> Option<&mut ProfileRecord> {
        self.profiles
            .iter_mut()
            .find(|p| p.profile_id.eq_ignore_ascii_case(profile_id))
    }

    /// 当前档案；记录缺失时回退到默认档案，再回退到第一个。
    pub fn get_current(&self) -> Option<&ProfileRecord> {
        self.find(&self.current_profile_id)
            .or_else(|| self.profiles.iter().find(|p| p.is_default))
            .or_else(|| self.profiles.first())
    }
}

/// 运行期档案上下文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileContext {
    /// 本机档案 ID（state.db 目录名）。
    pub profile_id: String,
    /// 玩家 ID（共享仓库命名空间）；空串表示不启用玩家作用域。
    pub player_id: String,
    /// 档案显示名。
    pub display_name: String,
    /// 默认档案：仓库游戏键沿用原 gameId，兼容老仓库。
    pub is_default: bool,
}

impl Default for ProfileContext {
    fn default() -> Self {
        Self::legacy()
    }
}

impl ProfileContext {
    /// 未启用多用户时的行为：不写 players 文件、按全仓库列出游戏、游戏键即原 gameId。
    pub fn legacy() -> Self {
        Self {
            profile_id: "default".to_owned(),
            player_id: String::new(),
            display_name: String::new(),
            is_default: true,
        }
    }

    /// 是否按玩家作用域组织仓库。
    pub fn is_player_scoped(&self) -> bool {
        !self.player_id.is_empty()
    }

    /// 逻辑游戏键 → 仓库游戏键（GUID 形态）。默认档案保持恒等，老仓库无需迁移。
    pub fn resolve_repo_game_id(&self, logical_game_key: &str) -> String {
        if self.is_default {
            logical_game_key.to_owned()
        } else {
            game_ids::derive(&self.player_id, logical_game_key)
                .unwrap_or_else(|_| logical_game_key.to_owned())
        }
    }

    /// 仓库中登记的设备名：非默认档案追加档案显示名以便区分。
    pub fn decorated_device_name(&self, machine_name: &str) -> String {
        if self.is_player_scoped() && !self.is_default && !self.display_name.is_empty() {
            format!("{machine_name} ({})", self.display_name)
        } else {
            machine_name.to_owned()
        }
    }
}

impl From<&ProfileRecord> for ProfileContext {
    fn from(profile: &ProfileRecord) -> Self {
        Self {
            profile_id: profile.profile_id.clone(),
            player_id: profile.player_id.clone(),
            display_name: profile.display_name.clone(),
            is_default: profile.is_default,
        }
    }
}

/// 受管目录的归属标记（.gss-owner.json，docs/多用户方案.md §6.3）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerMarker {
    /// schema 版本。
    #[serde(default = "default_owner_schema_version")]
    pub schema_version: i32,
    /// 所属档案 ID。
    #[serde(default)]
    pub profile_id: String,
    /// 逻辑游戏键（跨档案稳定）。
    #[serde(default)]
    pub game_key: String,
    /// 接管时的内容指纹。
    #[serde(default)]
    pub content_fingerprint: String,
    /// 接管时间（UTC）。
    #[serde(default)]
    pub taken_over_at_utc: String,
}

fn default_owner_schema_version() -> i32 {
    1
}

impl Default for OwnerMarker {
    fn default() -> Self {
        Self {
            schema_version: 1,
            profile_id: String::new(),
            game_key: String::new(),
            content_fingerprint: String::new(),
            taken_over_at_utc: String::new(),
        }
    }
}

/// 一条挂载记录（本机 SQLite 的 Mounts 表）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MountRecord {
    /// 所属档案 ID。
    pub profile_id: String,
    /// 游戏 ID。
    pub game_id: String,
    /// 游戏原存档路径（挂载点）。
    pub game_path: String,
    /// 档案物理根下的目标路径。
    pub target_path: String,
    /// 挂载策略。
    pub strategy: MountStrategy,
    /// 归属令牌。
    pub owner_token: String,
    /// 创建时间（UTC）。
    pub created_at: String,
}

/// 档案切换事务的明细（机器级 swap journal）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerSwapJournal {
    /// schema 版本。
    #[serde(default = "default_owner_schema_version")]
    pub schema_version: i32,
    /// 切换事务 ID。
    #[serde(default)]
    pub swap_id: String,
    /// 切换前档案 ID。
    #[serde(default)]
    pub from_profile_id: String,
    /// 切换后档案 ID。
    #[serde(default)]
    pub to_profile_id: String,
    /// 状态。
    #[serde(default)]
    pub status: OwnerSwapStatus,
    /// 创建时间（UTC）。
    #[serde(default)]
    pub created_at_utc: String,
    /// 更新时间（UTC）。
    #[serde(default)]
    pub updated_at_utc: String,
    /// 各挂载点前后状态。
    #[serde(default)]
    pub entries: Vec<OwnerSwapEntry>,
}

/// 单个挂载点在切换事务中的前后状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerSwapEntry {
    /// 游戏 ID。
    #[serde(default)]
    pub game_id: String,
    /// 游戏路径（挂载点）。
    #[serde(default)]
    pub path: String,
    /// 切换前指向（None 表示切换前未挂载）。
    #[serde(default)]
    pub old_target: Option<String>,
    /// 切换后指向（None 表示切换后应卸载）。
    #[serde(default)]
    pub new_target: Option<String>,
    /// 挂载策略。
    #[serde(default)]
    pub strategy: MountStrategy,
    /// 该条目是否已应用（断点续作 / 回滚依据）。
    #[serde(default)]
    pub applied: bool,
}

// OwnerSwapStatus 的 JSON 默认值需要 Default（InProgress）。
impl Default for OwnerSwapStatus {
    fn default() -> Self {
        Self::InProgress
    }
}

impl Default for MountStrategy {
    fn default() -> Self {
        Self::Junction
    }
}

/// 单条游戏会话记录（本机 SQLite PlaySessions / 跨设备导入用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaySessionRecord {
    /// 会话 ID。
    pub session_id: String,
    /// 游戏 ID。
    pub game_id: String,
    /// 开始时间（UTC）。
    pub started_at: String,
    /// 结束时间（UTC）。
    pub ended_at: String,
    /// 结束原因。
    pub end_reason: PlaySessionEndReason,
    /// 时长（秒）。
    pub duration_seconds: i64,
}

/// 某游戏的会话汇总统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaySessionStats {
    /// 游戏 ID。
    pub game_id: String,
    /// 有效会话次数。
    pub session_count: i32,
    /// 总时长（秒）。
    pub total_seconds: i64,
    /// 平均时长（秒）。
    pub average_seconds: i64,
    /// 最长时长（秒）。
    pub longest_seconds: i64,
    /// 最早开始时间（UTC）。
    pub first_played_at: Option<String>,
    /// 最近结束时间（UTC）。
    pub last_played_at: Option<String>,
}

impl PlaySessionStats {
    /// 零值统计。
    pub fn empty(game_id: &str) -> Self {
        Self {
            game_id: game_id.to_owned(),
            session_count: 0,
            total_seconds: 0,
            average_seconds: 0,
            longest_seconds: 0,
            first_played_at: None,
            last_played_at: None,
        }
    }

    /// 是否有效会数据。
    pub fn has_data(&self) -> bool {
        self.session_count > 0
    }
}

/// 设备身份记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfoRecord {
    /// 设备 GUID。
    pub device_id: String,
    /// 设备名。
    pub device_name: String,
    /// 创建时间（UTC）。
    pub created_at: String,
}

/// 已应用版本记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedVersionRecord {
    /// 游戏 ID。
    pub game_id: String,
    /// 已应用的 Commit ID。
    pub commit_id: String,
    /// 对应的 Manifest 哈希。
    pub manifest_hash: String,
    /// 应用时间（UTC）。
    pub applied_at: String,
}

/// 恢复日志断点记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreJournalRecord {
    /// 恢复任务 ID。
    pub restore_id: String,
    /// 游戏 ID。
    pub game_id: String,
    /// 目标 Commit ID。
    pub target_commit_id: String,
    /// 状态。
    pub status: RestoreJournalStatus,
    /// Journal 明细文件路径。
    pub journal_path: String,
    /// 创建时间（UTC）。
    pub created_at: String,
    /// 更新时间（UTC）。
    pub updated_at: String,
}

/// 同步任务记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncTaskRecord {
    /// 任务 ID。
    pub task_id: String,
    /// 游戏 ID。
    pub game_id: String,
    /// 任务类型。
    pub task_type: SyncTaskType,
    /// 状态。
    pub status: TaskStatusValue,
    /// 附加载荷（JSON 或标识）。
    pub payload: Option<String>,
    /// 重试次数。
    pub retry_count: i32,
    /// 创建时间（UTC）。
    pub created_at: String,
}

/// 冲突记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictRecord {
    /// 冲突 ID。
    pub conflict_id: String,
    /// 游戏 ID。
    pub game_id: String,
    /// 本机 Commit ID（可空）。
    pub local_commit_id: Option<String>,
    /// 远端并行 Commit ID 列表。
    pub remote_commit_ids: Vec<String>,
    /// 状态。
    pub status: ConflictStatusValue,
    /// 创建时间（UTC）。
    pub created_at: String,
    /// 解决时间（UTC，可空）。
    pub resolved_at: Option<String>,
}

/// 文件哈希缓存条目（FileCache 表）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCacheEntry {
    /// 游戏 ID。
    pub game_id: String,
    /// 相对路径（规范 '/' 分隔）。
    pub relative_path: String,
    /// 文件大小。
    pub size: u64,
    /// 最后写入时间（UTC 文本）。
    pub last_write_utc: String,
    /// 内容 SHA256。
    pub sha256: String,
}

/// 快照文件哈希缓存接口（由 ek-data 的 FileCache 仓储实现，ek-snapshot 消费）。
/// 按 (size, last_write_utc) 命中则跳过稳定性等待与哈希计算。
pub trait FileHashCache: Send + Sync {
    /// 查询缓存；命中返回 sha256。
    fn try_get(
        &self,
        game_id: &str,
        relative_path: &str,
        size: u64,
        last_write_utc: &str,
    ) -> Option<String>;
    /// 写入/更新缓存。
    fn put(
        &self,
        game_id: &str,
        relative_path: &str,
        size: u64,
        last_write_utc: &str,
        sha256: &str,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_roundtrip_and_json_number() {
        assert_eq!(PlaySessionEndReason::from_i32(1), Some(PlaySessionEndReason::NormalExit));
        assert_eq!(PlaySessionEndReason::Running.as_i32(), 0);
        assert_eq!(PlaySessionEndReason::from_i32(99), None);
        let json = serde_json::to_string(&RestoreJournalStatus::InProgress).unwrap();
        assert_eq!(json, "1");
        let back: RestoreJournalStatus = serde_json::from_str("3").unwrap();
        assert_eq!(back, RestoreJournalStatus::RolledBack);
    }

    #[test]
    fn profile_context_legacy_keeps_game_id_verbatim() {
        let legacy = ProfileContext::legacy();
        let game_id = "11111111-2222-3333-4444-555555555555";
        assert!(!legacy.is_player_scoped());
        assert_eq!(legacy.resolve_repo_game_id(game_id), game_id);
        assert_eq!(legacy.decorated_device_name("PC-1"), "PC-1");
    }

    #[test]
    fn profile_context_non_default_scopes_game_id_and_decorates_name() {
        let profile = ProfileContext {
            profile_id: "p2".to_owned(),
            player_id: "6f9619ff-8b86-d011-b42d-00c04fc964ff".to_owned(),
            display_name: "小明".to_owned(),
            is_default: false,
        };
        let logical = "11111111-2222-3333-4444-555555555555";
        assert!(profile.is_player_scoped());
        assert_ne!(profile.resolve_repo_game_id(logical), logical);
        assert_eq!(profile.decorated_device_name("PC-1"), "PC-1 (小明)");
    }

    #[test]
    fn profile_context_default_with_player_keeps_game_id_verbatim() {
        let profile = ProfileContext {
            profile_id: "default".to_owned(),
            player_id: "6f9619ff-8b86-d011-b42d-00c04fc964ff".to_owned(),
            display_name: "默认档案".to_owned(),
            is_default: true,
        };
        let logical = "11111111-2222-3333-4444-555555555555";
        assert!(profile.is_player_scoped());
        assert_eq!(profile.resolve_repo_game_id(logical), logical);
    }

    #[test]
    fn profiles_file_find_and_current_fallback() {
        let file = ProfilesFile {
            profiles: vec![
                ProfileRecord {
                    profile_id: "default".to_owned(),
                    player_id: "p".to_owned(),
                    display_name: "默认档案".to_owned(),
                    is_default: true,
                    ..ProfileRecord::default()
                },
                ProfileRecord {
                    profile_id: "abc".to_owned(),
                    player_id: "p2".to_owned(),
                    display_name: "小明".to_owned(),
                    is_default: false,
                    ..ProfileRecord::default()
                },
            ],
            current_profile_id: "ABC".to_owned(),
            ..ProfilesFile::default()
        };
        assert_eq!(file.find("abc").unwrap().display_name, "小明");
        assert_eq!(file.get_current().unwrap().profile_id, "abc");

        let mut missing_current = file.clone();
        missing_current.current_profile_id = "not-exist".to_owned();
        assert_eq!(missing_current.get_current().unwrap().profile_id, "default");
    }

    #[test]
    fn profiles_file_roundtrip_camel_case() {
        let file = ProfilesFile {
            repo_path: r"D:\vault".to_owned(),
            current_profile_id: "default".to_owned(),
            profiles: vec![ProfileRecord {
                profile_id: "default".to_owned(),
                player_id: "x".to_owned(),
                display_name: "默认档案".to_owned(),
                is_default: true,
                created_at_utc: "2026-01-01T00:00:00Z".to_owned(),
                avatar_path: String::new(),
            }],
            auto_enter: true,
            ..ProfilesFile::default()
        };
        let text = serde_json::to_string(&file).unwrap();
        assert!(text.contains("\"schemaVersion\":1"));
        assert!(text.contains("\"repoPath\""));
        assert!(text.contains("\"currentProfileId\""));
        assert!(text.contains("\"autoEnter\":true"));
        let back: ProfilesFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back, file);
    }
}
