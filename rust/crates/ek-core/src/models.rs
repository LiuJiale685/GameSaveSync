// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 仓库协议 v2 模型定义。字段顺序即确定性序列化顺序（serde 结构声明顺序），
//! 字段名统一 camelCase。

use serde::{Deserialize, Serialize};

use crate::protocol::SCHEMA_VERSION;

/// repo.json — 仓库唯一标识。创建即不可变。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoInfo {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub repository_id: String,
    #[serde(default)]
    pub created_at_utc: String,
    #[serde(default = "default_application")]
    pub application: String,
}

/// devices/<device-id>.json — 设备注册信息（非敏感）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRegistration {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub created_at_utc: String,
}

/// games/<game-id>/game.json — 共享游戏元数据（create-if-absent）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedGameInfo {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub created_at_utc: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// games/<game-id>/settings.json — 可跨设备同步的共享游戏设置（进程名等）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedGameSettings {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub process_names: Vec<String>,
    #[serde(default)]
    pub updated_at_utc: String,
    #[serde(default)]
    pub updated_by_device_id: String,
}

/// games/<game-id>/sessions/<device8>/<session-id>.json — 不可变的游戏运行会话记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedPlaySession {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub ended_at: String,
    #[serde(default)]
    pub end_reason: i32,
    #[serde(default)]
    pub duration_seconds: i64,
}

/// players/<playerId>.json — 玩家身份与名下仓库游戏键映射（可覆盖更新）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerInfo {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub player_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub created_at_utc: String,
    #[serde(default)]
    pub games: Vec<PlayerGameEntry>,
}

/// 玩家名下的一个游戏绑定记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerGameEntry {
    #[serde(default)]
    pub repo_game_id: String,
    #[serde(default)]
    pub logical_game_key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub added_at_utc: String,
}

/// Manifest 内的单个文件条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFileEntry {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub last_write_utc: Option<String>,
}

/// games/<game-id>/manifests/<manifest-hash>.json — 版本文件清单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub files: Vec<ManifestFileEntry>,
}

/// games/<game-id>/commits/<device8>/<commit-id>.json — 不可变提交记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    #[serde(default = "default_schema_version")]
    pub schema_version: i32,
    #[serde(default)]
    pub commit_id: String,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub parent_ids: Vec<String>,
    #[serde(default)]
    pub manifest_hash: String,
    #[serde(default)]
    pub created_at_utc: String,
    #[serde(default)]
    pub message: Option<String>,
}

fn default_schema_version() -> i32 {
    SCHEMA_VERSION
}

fn default_application() -> String {
    crate::protocol::APPLICATION_NAME.to_owned()
}

impl Default for RepoInfo {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            repository_id: String::new(),
            created_at_utc: String::new(),
            application: default_application(),
        }
    }
}

impl Default for DeviceRegistration {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            device_id: String::new(),
            device_name: String::new(),
            created_at_utc: String::new(),
        }
    }
}

impl Default for SharedGameInfo {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            game_id: String::new(),
            name: String::new(),
            created_at_utc: String::new(),
            description: None,
        }
    }
}

impl Default for SharedGameSettings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            game_id: String::new(),
            process_names: Vec::new(),
            updated_at_utc: String::new(),
            updated_by_device_id: String::new(),
        }
    }
}

impl Default for SharedPlaySession {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            session_id: String::new(),
            game_id: String::new(),
            device_id: String::new(),
            started_at: String::new(),
            ended_at: String::new(),
            end_reason: 0,
            duration_seconds: 0,
        }
    }
}

impl Default for PlayerInfo {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            player_id: String::new(),
            display_name: String::new(),
            created_at_utc: String::new(),
            games: Vec::new(),
        }
    }
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            game_id: String::new(),
            files: Vec::new(),
        }
    }
}

impl Default for CommitInfo {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            commit_id: String::new(),
            game_id: String::new(),
            device_id: String::new(),
            parent_ids: Vec::new(),
            manifest_hash: String::new(),
            created_at_utc: String::new(),
            message: None,
        }
    }
}
