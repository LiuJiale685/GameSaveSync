// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 机器级档案清单（%LOCALAPPDATA%/Everkeep/profiles.json，迁移自 ProfileStore.cs）。
//! 必须在打开任何档案的 state.db 之前读取：当前档案决定使用哪个数据库文件；
//! 仓库路径也存放在这里，避免“每档案一库”后各档案指向不同仓库。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ek_core::local::{
    PROFILES_SCHEMA_VERSION, ProfileContext, ProfileRecord, ProfilesFile,
};
use ek_core::time_util::now_utc;

use crate::error::DataError;

/// 档案清单文件名。
const FILE_NAME: &str = "profiles.json";

/// 机器级档案清单存储（Clone 后共享同一份内存状态）。
#[derive(Clone)]
pub struct ProfileStore {
    root_directory: PathBuf,
    state: Arc<Mutex<ProfileStoreState>>,
}

struct ProfileStoreState {
    current: Option<ProfilesFile>,
}

impl ProfileStore {
    /// 创建档案清单存储（root_directory 为机器级数据根）。
    pub fn new(root_directory: impl AsRef<Path>) -> Self {
        Self {
            root_directory: root_directory.as_ref().to_path_buf(),
            state: Arc::new(Mutex::new(ProfileStoreState { current: None })),
        }
    }

    /// 档案清单文件路径。
    pub fn file_path(&self) -> PathBuf {
        self.root_directory.join(FILE_NAME)
    }

    /// 档案清单文件是否已存在。
    pub fn exists(&self) -> bool {
        self.file_path().is_file()
    }

    /// 机器级根目录。
    pub fn root_directory(&self) -> &Path {
        &self.root_directory
    }

    /// 档案目录：profiles/<profileId>/。
    pub fn get_profile_directory(&self, profile_id: &str) -> PathBuf {
        self.root_directory.join("profiles").join(profile_id)
    }

    /// 档案数据库：profiles/<profileId>/state.db。
    pub fn get_profile_database_path(&self, profile_id: &str) -> PathBuf {
        self.get_profile_directory(profile_id).join("state.db")
    }

    /// 档案存档物理根：profiles/<profileId>/saves/（junction 的目标）。
    pub fn get_profile_saves_directory(&self, profile_id: &str) -> PathBuf {
        self.get_profile_directory(profile_id).join("saves")
    }

    /// 读取档案清单；不存在时创建“默认档案”并迁移老 state.db。
    pub fn load(&self, legacy_repo_path: Option<&str>) -> Result<ProfilesFile, DataError> {
        let mut state = self.lock_state();
        if let Some(existing) = self.try_load() {
            if !existing.profiles.is_empty() {
                state.current = Some(existing.clone());
                return Ok(existing);
            }
        }

        let default_profile = ProfileRecord {
            profile_id: "default".to_owned(),
            player_id: uuid::Uuid::new_v4().to_string(),
            display_name: "默认档案".to_owned(),
            is_default: true,
            created_at_utc: now_utc(),
            avatar_path: String::new(),
        };

        let file = ProfilesFile {
            schema_version: PROFILES_SCHEMA_VERSION,
            repo_path: legacy_repo_path.unwrap_or("").to_owned(),
            current_profile_id: default_profile.profile_id.clone(),
            profiles: vec![default_profile.clone()],
            auto_enter: false,
        };

        self.migrate_legacy_database(&default_profile.profile_id)?;
        self.save(&file)?;
        state.current = Some(file.clone());
        Ok(file)
    }

    /// 当前清单克隆（未加载返回 None）。
    pub fn current(&self) -> Option<ProfilesFile> {
        self.lock_state().current.clone()
    }

    /// 当前档案。
    pub fn get_current_profile(&self) -> Option<ProfileRecord> {
        self.lock_state()
            .current
            .as_ref()
            .and_then(|f| f.get_current())
            .cloned()
    }

    /// 当前档案的运行期上下文（清单未加载返回错误）。
    pub fn get_current_context(&self) -> Result<ProfileContext, DataError> {
        let profile = self
            .get_current_profile()
            .ok_or_else(|| DataError::Validation("档案清单尚未加载。".to_owned()))?;
        Ok(ProfileContext::from(&profile))
    }

    /// 新增档案并持久化（不改变当前档案）；player_id 为空时生成新 GUID。
    pub fn add_profile(&self, display_name: &str, player_id: &str) -> Result<ProfileRecord, DataError> {
        let mut state = self.lock_state();
        let file = state
            .current
            .as_mut()
            .ok_or_else(|| DataError::Validation("档案清单尚未加载。".to_owned()))?;
        let name = display_name.trim();
        if name.is_empty() {
            return Err(DataError::Validation("档案名称不能为空。".to_owned()));
        }
        if file
            .profiles
            .iter()
            .any(|p| p.display_name.eq_ignore_ascii_case(name))
        {
            return Err(DataError::Validation(format!("已存在同名档案：{name}")));
        }
        let player_id = if player_id.trim().is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            player_id.to_owned()
        };
        let profile = ProfileRecord {
            profile_id: uuid::Uuid::new_v4().to_string(),
            player_id,
            display_name: name.to_owned(),
            is_default: false,
            created_at_utc: now_utc(),
            avatar_path: String::new(),
        };
        file.profiles.push(profile.clone());
        let snapshot = file.clone();
        self.save(&snapshot)?;
        Ok(profile)
    }

    /// 重命名档案（显示名，playerId 与目录不变）。
    pub fn rename_profile(&self, profile_id: &str, display_name: &str) -> Result<ProfileRecord, DataError> {
        let mut state = self.lock_state();
        let file = state
            .current
            .as_mut()
            .ok_or_else(|| DataError::Validation("档案清单尚未加载。".to_owned()))?;
        let name = display_name.trim();
        if name.is_empty() {
            return Err(DataError::Validation("档案名称不能为空。".to_owned()));
        }
        let target_index = file
            .profiles
            .iter()
            .position(|p| p.profile_id.eq_ignore_ascii_case(profile_id))
            .ok_or_else(|| DataError::NotFound(format!("档案 {profile_id} 不存在。")))?;
        if file
            .profiles
            .iter()
            .enumerate()
            .any(|(i, p)| i != target_index && p.display_name.eq_ignore_ascii_case(name))
        {
            return Err(DataError::Validation(format!("已存在同名档案：{name}")));
        }
        file.profiles[target_index].display_name = name.to_owned();
        let updated = file.profiles[target_index].clone();
        let snapshot = file.clone();
        self.save(&snapshot)?;
        Ok(updated)
    }

    /// 设置档案头像：复制图片到 profiles/<profileId>/avatar-<token>.* 并持久化路径。
    pub fn set_profile_avatar(&self, profile_id: &str, source_image_path: &Path) -> Result<ProfileRecord, DataError> {
        let mut state = self.lock_state();
        let file = state
            .current
            .as_mut()
            .ok_or_else(|| DataError::Validation("档案清单尚未加载。".to_owned()))?;
        let index = file
            .profiles
            .iter()
            .position(|p| p.profile_id.eq_ignore_ascii_case(profile_id))
            .ok_or_else(|| DataError::NotFound(format!("档案 {profile_id} 不存在。")))?;

        let directory = self.get_profile_directory(&file.profiles[index].profile_id);
        std::fs::create_dir_all(&directory)?;

        let extension = source_image_path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .map(|e| format!(".{}", e.to_ascii_lowercase()))
            .unwrap_or_else(|| ".png".to_owned());
        let token: String = uuid::Uuid::new_v4().simple().to_string().chars().take(8).collect();
        let target = directory.join(format!("avatar-{token}{extension}"));
        std::fs::copy(source_image_path, &target)?;
        delete_other_avatars(&directory, &target);

        file.profiles[index].avatar_path = target.to_string_lossy().into_owned();
        let updated = file.profiles[index].clone();
        let snapshot = file.clone();
        self.save(&snapshot)?;
        Ok(updated)
    }

    /// 切换当前档案并持久化。
    pub fn set_current(&self, profile_id: &str) -> Result<(), DataError> {
        let mut state = self.lock_state();
        let file = state
            .current
            .as_mut()
            .ok_or_else(|| DataError::Validation("档案清单尚未加载。".to_owned()))?;
        let profile = file
            .find(profile_id)
            .ok_or_else(|| DataError::NotFound(format!("档案 {profile_id} 不存在。")))?;
        let canonical_id = profile.profile_id.clone();
        file.current_profile_id = canonical_id;
        let snapshot = file.clone();
        self.save(&snapshot)?;
        Ok(())
    }

    /// 更新机器级仓库路径并持久化。
    pub fn set_repo_path(&self, repo_path: &str) -> Result<(), DataError> {
        let mut state = self.lock_state();
        let file = state
            .current
            .as_mut()
            .ok_or_else(|| DataError::Validation("档案清单尚未加载。".to_owned()))?;
        file.repo_path = repo_path.to_owned();
        let snapshot = file.clone();
        self.save(&snapshot)?;
        Ok(())
    }

    /// 持久化“自动进入上次使用的档案”勾选状态。
    pub fn set_auto_enter(&self, auto_enter: bool) -> Result<(), DataError> {
        let mut state = self.lock_state();
        let file = state
            .current
            .as_mut()
            .ok_or_else(|| DataError::Validation("档案清单尚未加载。".to_owned()))?;
        if file.auto_enter == auto_enter {
            return Ok(());
        }
        file.auto_enter = auto_enter;
        let snapshot = file.clone();
        self.save(&snapshot)?;
        Ok(())
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, ProfileStoreState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn try_load(&self) -> Option<ProfilesFile> {
        let path = self.file_path();
        if !path.is_file() {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        let file: ProfilesFile = serde_json::from_slice(&bytes).ok()?;
        if file.schema_version != PROFILES_SCHEMA_VERSION {
            return None;
        }
        Some(file)
    }

    /// 写入清单（临时文件 + 原子替换，避免断电留下半截 JSON）。
    fn save(&self, file: &ProfilesFile) -> Result<(), DataError> {
        std::fs::create_dir_all(&self.root_directory)?;
        let json = serde_json::to_vec_pretty(file)?;
        let temp_path = self
            .root_directory
            .join(format!("{FILE_NAME}.{}.tmp", uuid::Uuid::new_v4().simple()));
        std::fs::write(&temp_path, &json)?;
        // Windows 上 rename 目标已存在会失败，先替换：std::fs::rename 在 Windows 使用 MoveFileExW(MOVEFILE_REPLACE_EXISTING)。
        std::fs::rename(&temp_path, self.file_path())?;
        Ok(())
    }

    /// 老版本单库 <root>/state.db → profiles/default/state.db。
    fn migrate_legacy_database(&self, default_profile_id: &str) -> Result<(), DataError> {
        let legacy_db = self.root_directory.join("state.db");
        let target_db = self.get_profile_database_path(default_profile_id);
        if !legacy_db.is_file() || target_db.is_file() {
            return Ok(());
        }
        if let Some(parent) = target_db.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(&legacy_db, &target_db)?;
        Ok(())
    }
}

/// 删除旧头像文件（尽力而为，失败忽略）。
fn delete_other_avatars(directory: &Path, keep_path: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let keep_key = keep_path.to_string_lossy().to_ascii_lowercase();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with("avatar-") {
            continue;
        }
        if path.to_string_lossy().to_ascii_lowercase() == keep_key {
            continue;
        }
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ek-data-profile-tests")
            .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_creates_default_profile_and_persists() {
        let root = temp_root("default");
        let store = ProfileStore::new(&root);
        assert!(!store.exists());

        let file = store.load(Some(r"D:\vault")).unwrap();
        assert!(store.exists());
        assert_eq!(file.profiles.len(), 1);
        let default = &file.profiles[0];
        assert_eq!(default.profile_id, "default");
        assert!(default.is_default);
        assert_eq!(default.display_name, "默认档案");
        assert!(!default.player_id.is_empty());
        assert_eq!(file.repo_path, r"D:\vault");
        assert_eq!(file.current_profile_id, "default");

        // 重新加载：不重复创建，保留 playerId。
        let store2 = ProfileStore::new(&root);
        let file2 = store2.load(None).unwrap();
        assert_eq!(file2.profiles.len(), 1);
        assert_eq!(file2.profiles[0].player_id, default.player_id);
        assert_eq!(file2.repo_path, r"D:\vault");
        assert_eq!(store2.get_current_profile().unwrap().profile_id, "default");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_migrates_legacy_state_db() {
        let root = temp_root("legacy");
        fs::write(root.join("state.db"), b"legacy-db-bytes").unwrap();

        let store = ProfileStore::new(&root);
        store.load(None).unwrap();

        assert!(!root.join("state.db").exists());
        let migrated = store.get_profile_database_path("default");
        assert!(migrated.is_file());
        assert_eq!(fs::read(&migrated).unwrap(), b"legacy-db-bytes");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn add_rename_set_current_and_isolation() {
        let root = temp_root("crud");
        let store = ProfileStore::new(&root);
        store.load(None).unwrap();

        let p2 = store.add_profile("小明", "player-2").unwrap();
        assert!(!p2.is_default);
        assert_eq!(p2.player_id, "player-2");
        assert!(!p2.profile_id.is_empty());

        // 重名拒绝。
        assert!(store.add_profile("小明", "x").is_err());
        assert!(store.add_profile("  ", "x").is_err());

        // 重命名。
        let renamed = store.rename_profile(&p2.profile_id, "小红").unwrap();
        assert_eq!(renamed.display_name, "小红");
        assert_eq!(renamed.player_id, "player-2");

        // 切当前档案。
        store.set_current(&p2.profile_id).unwrap();
        assert_eq!(store.get_current_profile().unwrap().profile_id, p2.profile_id);
        assert!(store.set_current("no-such").is_err());

        // 档案目录/数据库/存档根隔离。
        let dir2 = store.get_profile_directory(&p2.profile_id);
        let dir_default = store.get_profile_directory("default");
        assert_ne!(dir2, dir_default);
        assert_eq!(store.get_profile_database_path(&p2.profile_id), dir2.join("state.db"));
        assert_eq!(store.get_profile_saves_directory(&p2.profile_id), dir2.join("saves"));

        // 重新加载校验持久化。
        let store2 = ProfileStore::new(&root);
        let file = store2.load(None).unwrap();
        assert_eq!(file.profiles.len(), 2);
        assert_eq!(file.current_profile_id, p2.profile_id);
        assert_eq!(file.find(&p2.profile_id).unwrap().display_name, "小红");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn set_avatar_copies_and_replaces_old() {
        let root = temp_root("avatar");
        let store = ProfileStore::new(&root);
        store.load(None).unwrap();
        let src = root.join("src.png");
        fs::write(&src, b"img1").unwrap();

        let updated = store.set_profile_avatar("default", &src).unwrap();
        let avatar1 = PathBuf::from(&updated.avatar_path);
        assert!(avatar1.is_file());
        assert_eq!(fs::read(&avatar1).unwrap(), b"img1");

        let src2 = root.join("src2.jpg");
        fs::write(&src2, b"img2").unwrap();
        let updated2 = store.set_profile_avatar("default", &src2).unwrap();
        let avatar2 = PathBuf::from(&updated2.avatar_path);
        assert!(avatar2.is_file());
        assert!(!avatar1.exists(), "旧头像应被清理");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn context_and_auto_enter_persist() {
        let root = temp_root("ctx");
        let store = ProfileStore::new(&root);
        let file = store.load(None).unwrap();
        assert!(!file.auto_enter);

        store.set_auto_enter(true).unwrap();
        store.set_repo_path(r"E:\vault").unwrap();

        let ctx = store.get_current_context().unwrap();
        assert_eq!(ctx.profile_id, "default");
        assert!(ctx.is_default);
        assert_eq!(ctx.player_id, file.profiles[0].player_id);

        let store2 = ProfileStore::new(&root);
        let file2 = store2.load(None).unwrap();
        assert!(file2.auto_enter);
        assert_eq!(file2.repo_path, r"E:\vault");

        let _ = fs::remove_dir_all(&root);
    }
}
