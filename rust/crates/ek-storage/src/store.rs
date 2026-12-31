// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 存储适配层接口与元数据读写服务。
//! key 为仓库逻辑路径（见 ek_core::paths），由具体适配器映射为物理存储。

use std::io::{self, Read};

use ek_core::{
    CommitInfo, DeviceRegistration, Manifest, PlayerInfo, PlayerGameEntry, RepoInfo,
    RepoSchemaError, RepoIntegrityError, SharedGameInfo, SharedGameSettings, SharedPlaySession,
    json,
    paths,
    protocol::{self, SCHEMA_VERSION},
    time_util,
};
use thiserror::Error;

/// 存储层错误。
#[derive(Debug, Error)]
pub enum StoreError {
    /// 路径非法或越界。
    #[error("仓库 key 非法或越界: {0}")]
    InvalidKey(String),
    /// 内容哈希不匹配。
    #[error("仓库文件内容哈希不匹配：期望 {expected}，实际 {actual}（{target}）")]
    HashMismatch {
        target: String,
        expected: String,
        actual: String,
    },
    /// 声明的 sha256 非法。
    #[error("写入仓库内容必须提供合法的小写 sha256: {0}")]
    InvalidSha256(String),
    /// schema 错误。
    #[error(transparent)]
    Schema(#[from] RepoSchemaError),
    /// 完整性错误。
    #[error(transparent)]
    Integrity(#[from] RepoIntegrityError),
    /// IO 错误。
    #[error("IO 错误: {0}")]
    Io(#[from] io::Error),
    /// GUID 解析错误。
    #[error("GUID 非法: {0}")]
    Guid(#[from] uuid::Error),
    /// 序列化/反序列化错误。
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
}

/// 仓库存储适配器接口。
pub trait RepositoryStore: Send + Sync {
    /// key 是否存在。
    fn exists(&self, key: &str) -> Result<bool, StoreError>;
    /// 读取内容大小（存在时）。
    fn get_size(&self, key: &str) -> Result<Option<u64>, StoreError>;
    /// 打开只读流。
    fn open_read(&self, key: &str) -> Result<Box<dyn Read + Send>, StoreError>;
    /// 以不可变方式写入（create-if-absent）。已存在则校验内容哈希一致后复用。
    fn put_immutable(&self, key: &str, content: &[u8], sha256: &str) -> Result<(), StoreError>;
    /// 覆盖写入（后写者胜），仅用于允许更新的仓库文件。
    fn put_mutable(&self, key: &str, content: &[u8]) -> Result<(), StoreError>;
    /// 列举指定前缀下的所有规范 key。
    fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError>;
    /// 删除 key（本地临时/清理场景），不存在返回 false。
    fn try_delete(&self, key: &str) -> Result<bool, StoreError>;
}

/// 共享所有权委托：允许 `Arc<FolderRepositoryStore>` 等共享同一底层存储。
impl<S: RepositoryStore + ?Sized> RepositoryStore for std::sync::Arc<S> {
    fn exists(&self, key: &str) -> Result<bool, StoreError> {
        (**self).exists(key)
    }

    fn get_size(&self, key: &str) -> Result<Option<u64>, StoreError> {
        (**self).get_size(key)
    }

    fn open_read(&self, key: &str) -> Result<Box<dyn Read + Send>, StoreError> {
        (**self).open_read(key)
    }

    fn put_immutable(&self, key: &str, content: &[u8], sha256: &str) -> Result<(), StoreError> {
        (**self).put_immutable(key, content, sha256)
    }

    fn put_mutable(&self, key: &str, content: &[u8]) -> Result<(), StoreError> {
        (**self).put_mutable(key, content)
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        (**self).list(prefix)
    }

    fn try_delete(&self, key: &str) -> Result<bool, StoreError> {
        (**self).try_delete(key)
    }
}

/// 仓库元数据读写服务：repo.json、devices、games、manifests、commits。
/// 全部通过 RepositoryStore 进行，写入均为 create-if-absent / 不可变语义。
pub struct RepoFileService<S: RepositoryStore> {
    store: S,
}

impl<S: RepositoryStore + Clone> Clone for RepoFileService<S> {
    fn clone(&self) -> Self {
        Self {
            store: self.store.clone(),
        }
    }
}

impl<S: RepositoryStore> RepoFileService<S> {
    /// 使用给定存储创建服务。
    pub fn new(store: S) -> Self {
        Self { store }
    }

    /// 获取底层存储引用。
    pub fn store(&self) -> &S {
        &self.store
    }

    /// 初始化仓库：repo.json 不存在则创建；存在则读取并校验 schema（T19）。
    pub fn initialize_repo(&self) -> Result<RepoInfo, StoreError> {
        if let Some(existing) = self.try_read_repo_info()? {
            return Ok(existing);
        }
        let repo = RepoInfo {
            repository_id: uuid::Uuid::new_v4().hyphenated().to_string(),
            created_at_utc: time_util::now_utc(),
            ..RepoInfo::default()
        };
        self.write_immutable_json(paths::REPO_INFO_KEY, &repo)?;
        Ok(repo)
    }

    /// 尝试读取 repo.json（不存在返回 None）。
    pub fn try_read_repo_info(&self) -> Result<Option<RepoInfo>, StoreError> {
        if !self.store.exists(paths::REPO_INFO_KEY)? {
            return Ok(None);
        }
        let bytes = self.read_bytes(paths::REPO_INFO_KEY)?;
        let repo: RepoInfo = json::from_slice_or_schema_error(&bytes, paths::REPO_INFO_KEY)?;
        protocol::ensure_supported_schema_version(repo.schema_version, paths::REPO_INFO_KEY)?;
        Ok(Some(repo))
    }

    /// 注册设备（不可变）。
    pub fn register_device(&self, device: &DeviceRegistration) -> Result<(), StoreError> {
        let key = paths::device_registration_key(&device.device_id)?;
        self.write_immutable_json(&key, device)
    }

    /// 列举全部设备。
    pub fn list_devices(&self) -> Result<Vec<DeviceRegistration>, StoreError> {
        let mut result = Vec::new();
        for key in self.store.list(paths::DEVICES_PREFIX)? {
            let bytes = self.read_bytes(&key)?;
            let device: DeviceRegistration = json::from_slice_or_schema_error(&bytes, &key)?;
            result.push(device);
        }
        Ok(result)
    }

    /// 创建共享 game.json（create-if-absent）：已存在时直接复用，不覆盖。
    pub fn ensure_game(
        &self,
        game_id: &str,
        name: &str,
        description: Option<String>,
    ) -> Result<SharedGameInfo, StoreError> {
        let key = paths::game_info_key(game_id)?;
        if self.store.exists(&key)? {
            if let Some(existing) = self.read_game(game_id)? {
                return Ok(existing);
            }
        }
        let game = SharedGameInfo {
            game_id: game_id.to_owned(),
            name: name.to_owned(),
            description,
            created_at_utc: time_util::now_utc(),
            ..SharedGameInfo::default()
        };
        self.write_immutable_json(&key, &game)?;
        Ok(game)
    }

    /// 读取 game.json。
    pub fn read_game(&self, game_id: &str) -> Result<Option<SharedGameInfo>, StoreError> {
        let key = paths::game_info_key(game_id)?;
        if !self.store.exists(&key)? {
            return Ok(None);
        }
        let bytes = self.read_bytes(&key)?;
        let game: SharedGameInfo = json::from_slice_or_schema_error(&bytes, &key)?;
        protocol::ensure_supported_schema_version(game.schema_version, &key)?;
        Ok(Some(game))
    }

    /// 扫描仓库中所有共享游戏。
    pub fn list_games(&self) -> Result<Vec<SharedGameInfo>, StoreError> {
        let mut result = Vec::new();
        for key in self.store.list(paths::GAMES_PREFIX)? {
            if !key.ends_with("/game.json") {
                continue;
            }
            let bytes = self.read_bytes(&key)?;
            let game: SharedGameInfo = json::from_slice_or_schema_error(&bytes, &key)?;
            protocol::ensure_supported_schema_version(game.schema_version, &key)?;
            result.push(game);
        }
        Ok(result)
    }

    /// 读取玩家身份文件；不存在返回 None。
    pub fn try_read_player(&self, player_id: &str) -> Result<Option<PlayerInfo>, StoreError> {
        let key = paths::player_key(player_id)?;
        if !self.store.exists(&key)? {
            return Ok(None);
        }
        let bytes = self.read_bytes(&key)?;
        let player: PlayerInfo = json::from_slice_or_schema_error(&bytes, &key)?;
        Ok(Some(player))
    }

    /// 写入玩家身份文件（覆盖更新，后写者胜）。
    pub fn write_player(&self, player: &PlayerInfo) -> Result<(), StoreError> {
        let key = paths::player_key(&player.player_id)?;
        let bytes = json::to_pretty_vec(player)?;
        self.store.put_mutable(&key, &bytes)
    }

    /// 获取或创建玩家身份文件，并登记一个仓库游戏键（幂等追加）。
    pub fn ensure_player_game(
        &self,
        player_id: &str,
        display_name: &str,
        repo_game_id: &str,
        logical_game_key: &str,
        game_name: &str,
    ) -> Result<PlayerInfo, StoreError> {
        let mut player = match self.try_read_player(player_id)? {
            Some(existing) => existing,
            None => PlayerInfo {
                player_id: player_id.to_owned(),
                display_name: display_name.to_owned(),
                created_at_utc: time_util::now_utc(),
                ..PlayerInfo::default()
            },
        };
        let mut changed = false;
        if !player.games.iter().any(|g| g.repo_game_id.eq_ignore_ascii_case(repo_game_id)) {
            player.games.push(PlayerGameEntry {
                repo_game_id: repo_game_id.to_owned(),
                logical_game_key: logical_game_key.to_owned(),
                name: game_name.to_owned(),
                added_at_utc: time_util::now_utc(),
            });
            changed = true;
        }
        if changed {
            self.write_player(&player)?;
        }
        Ok(player)
    }

    /// 读取共享游戏设置；不存在返回 None。
    pub fn read_game_settings(&self, game_id: &str) -> Result<Option<SharedGameSettings>, StoreError> {
        let key = paths::game_settings_key(game_id)?;
        if !self.store.exists(&key)? {
            return Ok(None);
        }
        let bytes = self.read_bytes(&key)?;
        let settings: SharedGameSettings = match serde_json::from_slice(&bytes) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        };
        protocol::ensure_supported_schema_version(settings.schema_version, &key)?;
        Ok(Some(settings))
    }

    /// 写入共享游戏设置（覆盖更新）。
    pub fn write_game_settings(&self, settings: &SharedGameSettings) -> Result<(), StoreError> {
        let key = paths::game_settings_key(&settings.game_id)?;
        let bytes = json::to_pretty_vec(settings)?;
        self.store.put_mutable(&key, &bytes)
    }

    /// 发布一条游戏运行会话（不可变，create-if-absent）。
    pub fn write_play_session(&self, session: &SharedPlaySession) -> Result<(), StoreError> {
        let bytes = json::to_pretty_vec(session)?;
        let hash = json::sha256_hex(&bytes);
        let key = paths::session_key(&session.game_id, &session.device_id, &session.session_id)?;
        self.store.put_immutable(&key, &bytes, &hash)
    }

    /// 扫描某游戏在仓库中的全部会话记录（跨设备）。
    pub fn list_play_sessions(&self, game_id: &str) -> Result<Vec<SharedPlaySession>, StoreError> {
        let prefix = paths::sessions_prefix(game_id)?;
        let mut result = Vec::new();
        for key in self.store.list(&prefix)? {
            let bytes = self.read_bytes(&key)?;
            let session: SharedPlaySession = json::from_slice_or_schema_error(&bytes, &key)?;
            result.push(session);
        }
        Ok(result)
    }

    /// 写入 Manifest，返回其内容 SHA256（manifestHash）。
    pub fn write_manifest(&self, game_id: &str, manifest: &Manifest) -> Result<String, StoreError> {
        let bytes = json::manifest_bytes(manifest)?;
        let manifest_hash = json::sha256_hex(&bytes);
        let key = paths::manifest_key(game_id, &manifest_hash)?;
        self.store.put_immutable(&key, &bytes, &manifest_hash)?;
        Ok(manifest_hash)
    }

    /// 读取并校验 Manifest（哈希自校验 + schema 校验）。
    pub fn try_read_manifest(
        &self,
        game_id: &str,
        manifest_hash: &str,
    ) -> Result<Option<Manifest>, StoreError> {
        let key = paths::manifest_key(game_id, manifest_hash)?;
        if !self.store.exists(&key)? {
            return Ok(None);
        }
        let bytes = self.read_bytes(&key)?;
        let manifest: Manifest = json::from_slice_or_schema_error(&bytes, &key)?;
        protocol::ensure_supported_schema_version(manifest.schema_version, &key)?;
        let actual = json::manifest_hash(&manifest)?;
        if actual != manifest_hash {
            return Err(StoreError::Integrity(RepoIntegrityError::HashMismatch(format!(
                "Manifest {manifest_hash}（game {game_id}）自身哈希校验失败。"
            ))));
        }
        Ok(Some(manifest))
    }

    /// 发布 Commit（不可变）。
    pub fn publish_commit(&self, commit: &CommitInfo) -> Result<(), StoreError> {
        let bytes = json::to_pretty_vec(commit)?;
        let key = paths::commit_key(&commit.game_id, &commit.device_id, &commit.commit_id)?;
        let hash = json::sha256_hex(&bytes);
        self.store.put_immutable(&key, &bytes, &hash)
    }

    /// 扫描某游戏的全部 Commit（跨设备）。
    pub fn list_commits(&self, game_id: &str) -> Result<Vec<CommitInfo>, StoreError> {
        let prefix = paths::commits_prefix(game_id)?;
        let mut result = Vec::new();
        for key in self.store.list(&prefix)? {
            let bytes = self.read_bytes(&key)?;
            let commit: CommitInfo = json::from_slice_or_schema_error(&bytes, &key)?;
            protocol::ensure_supported_schema_version(commit.schema_version, &key)?;
            result.push(commit);
        }
        Ok(result)
    }

    /// 读取某 Commit 引用的 Manifest（依赖不完整时返回 None）。
    pub fn try_read_manifest_by_commit(
        &self,
        game_id: &str,
        commit_id: &str,
    ) -> Result<Option<Manifest>, StoreError> {
        let commit = self
            .list_commits(game_id)?
            .into_iter()
            .find(|c| c.commit_id.eq_ignore_ascii_case(commit_id));
        let Some(commit) = commit else {
            return Ok(None);
        };
        self.try_read_manifest(game_id, &commit.manifest_hash)
    }

    fn write_immutable_json<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<(), StoreError> {
        let bytes = json::to_pretty_vec(value)?;
        let hash = json::sha256_hex(&bytes);
        self.store.put_immutable(key, &bytes, &hash)
    }

    fn read_bytes(&self, key: &str) -> Result<Vec<u8>, StoreError> {
        let mut reader = self.store.open_read(key)?;
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf)?;
        Ok(buf)
    }
}

/// 检查 schemaVersion 常量（供测试引用）。
pub fn supported_schema_version() -> i32 {
    SCHEMA_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder_store::FolderRepositoryStore;
    use ek_core::paths;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join("ek-service-tests")
            .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_manifest(game_id: &str) -> Manifest {
        Manifest {
            schema_version: SCHEMA_VERSION,
            game_id: game_id.to_owned(),
            files: vec![
                ek_core::ManifestFileEntry {
                    path: "saves/b.sav".to_owned(),
                    sha256: "b".repeat(64),
                    size: 10,
                    last_write_utc: None,
                },
                ek_core::ManifestFileEntry {
                    path: "saves/a.sav".to_owned(),
                    sha256: "a".repeat(64),
                    size: 20,
                    last_write_utc: Some("2026-01-02T03:04:05Z".to_owned()),
                },
            ],
        }
    }

    #[test]
    fn initialize_repo_creates_repo_json_once() {
        let root = temp_root("init");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let service = RepoFileService::new(store);

        let first = service.initialize_repo().unwrap();
        assert!(!first.repository_id.is_empty());
        assert_eq!(first.schema_version, SCHEMA_VERSION);

        // 再次初始化应复用既有 repo.json，不改变 repositoryId。
        let second = service.initialize_repo().unwrap();
        assert_eq!(first.repository_id, second.repository_id);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_repo_with_wrong_schema_version_is_rejected() {
        let root = temp_root("schema");
        let store = FolderRepositoryStore::new(&root).unwrap();
        store
            .put_mutable(
                paths::REPO_INFO_KEY,
                br#"{"schemaVersion":1,"repositoryId":"x","createdAtUtc":"2026-01-01T00:00:00Z","application":"Everkeep"}"#,
            )
            .unwrap();
        let service = RepoFileService::new(store);
        let err = service.try_read_repo_info().unwrap_err();
        assert!(matches!(err, StoreError::Schema(RepoSchemaError::Unsupported { .. })));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_game_is_create_if_absent() {
        let root = temp_root("game");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let service = RepoFileService::new(store);
        let game_id = "0b6f3e2a-9a9a-4c2e-9f01-000000000001";

        let created = service.ensure_game(game_id, "艾尔登法环", None).unwrap();
        assert_eq!(created.name, "艾尔登法环");

        // 已存在时即便传入不同名称也不覆盖原元数据（create-if-absent）。
        let again = service.ensure_game(game_id, "不同名称", Some("描述".to_owned())).unwrap();
        assert_eq!(again.name, "艾尔登法环");
        assert_eq!(created.created_at_utc, again.created_at_utc);
        assert_eq!(service.list_games().unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_manifest_is_deduplicated_and_hash_is_deterministic() {
        let root = temp_root("manifest");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let service = RepoFileService::new(store);
        let game_id = "0b6f3e2a-9a9a-4c2e-9f01-000000000001";

        // 内容相同但条目顺序不同的两个 Manifest 必须得到同一个 manifestHash。
        let m1 = sample_manifest(game_id);
        let mut m2 = sample_manifest(game_id);
        m2.files.reverse();

        let h1 = service.write_manifest(game_id, &m1).unwrap();
        let h2 = service.write_manifest(game_id, &m2).unwrap();
        assert_eq!(h1, h2);

        // 去重：同一 manifestHash 只落一个物理文件，重复写入复用已有内容。
        let keys = service
            .store()
            .list(&format!("games/{game_id}/manifests/"))
            .unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0], paths::manifest_key(game_id, &h1).unwrap());

        // 回读后内容与原 Manifest 一致（除条目已按 path 排序）。
        let loaded = service.try_read_manifest(game_id, &h1).unwrap().unwrap();
        assert_eq!(loaded.files[0].path, "saves/a.sav");
        assert_eq!(loaded.files[1].path, "saves/b.sav");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn publish_commit_and_list_across_devices() {
        let root = temp_root("commit");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let service = RepoFileService::new(store);
        let game_id = "0b6f3e2a-9a9a-4c2e-9f01-000000000001";
        let manifest_hash = service.write_manifest(game_id, &sample_manifest(game_id)).unwrap();

        for (device_id, commit_id) in [
            ("0b6f3e2a-1111-4c2e-9f01-000000000011", "9a9a4c2e-1111-4c2e-9f01-000000000011"),
            ("0b6f3e2a-2222-4c2e-9f01-000000000022", "9a9a4c2e-2222-4c2e-9f01-000000000022"),
        ] {
            service
                .publish_commit(&CommitInfo {
                    schema_version: SCHEMA_VERSION,
                    commit_id: commit_id.to_owned(),
                    game_id: game_id.to_owned(),
                    device_id: device_id.to_owned(),
                    parent_ids: Vec::new(),
                    manifest_hash: manifest_hash.clone(),
                    created_at_utc: "2026-01-02T03:04:05Z".to_owned(),
                    message: None,
                })
                .unwrap();
        }

        let commits = service.list_commits(game_id).unwrap();
        assert_eq!(commits.len(), 2);
        assert!(service.try_read_manifest_by_commit(game_id, "9a9a4c2e-1111-4c2e-9f01-000000000011").unwrap().is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_player_game_is_idempotent() {
        let root = temp_root("player");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let service = RepoFileService::new(store);
        let player = "0b6f3e2a-9a9a-4c2e-9f01-000000000101";
        let repo_game = "0b6f3e2a-9a9a-4c2e-9f01-000000000201";

        let first = service
            .ensure_player_game(player, "Jiale", repo_game, "elden-ring", "艾尔登法环")
            .unwrap();
        assert_eq!(first.games.len(), 1);

        let second = service
            .ensure_player_game(player, "Jiale", repo_game, "elden-ring", "艾尔登法环")
            .unwrap();
        assert_eq!(second.games.len(), 1);
        assert_eq!(second.games[0].repo_game_id, repo_game);

        let _ = std::fs::remove_dir_all(&root);
    }
}
