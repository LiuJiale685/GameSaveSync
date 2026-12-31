// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 集成测试公共辅助：临时目录、模拟双设备、构建 AppService。
//! 所有测试只使用临时目录，绝不污染真实 %LOCALAPPDATA%。

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ek_core::local::ProfileContext;
use ek_data::db::SqliteDatabase;
use ek_data::profiles::ProfileStore;
use ek_snapshot::SnapshotOptions;
use ek_sync::app_service::AppService;
use ek_sync::process::{FixedProcessChecker, GameProcessChecker};

/// 独立临时测试环境（Drop 时自动清理）。
pub struct TestEnv {
    /// 根临时目录。
    pub root: PathBuf,
    /// 仓库根。
    pub repo: PathBuf,
}

impl TestEnv {
    /// 创建临时环境（root/repo、root/a、root/b、root/tmp 等）。
    pub fn new(tag: &str) -> Self {
        let root = std::env::temp_dir()
            .join("everkeep-sync-tests")
            .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("journals")).unwrap();
        fs::create_dir_all(root.join("export")).unwrap();
        Self { root, repo }
    }

    /// 某设备的工作目录（数据库、存档、swap journal）。
    pub fn device_dir(&self, device: &str) -> PathBuf {
        self.root.join(device)
    }

    /// 创建一台模拟设备的 AppService（绑定同一仓库）。
    pub fn app(&self, device: &str, running: bool) -> AppService {
        self.app_with_checker(device, Arc::new(FixedProcessChecker { running }))
    }

    /// 用自定义进程检查器创建设备 AppService。
    pub fn app_with_checker(
        &self,
        device: &str,
        checker: Arc<dyn GameProcessChecker>,
    ) -> AppService {
        let dir = self.device_dir(device);
        fs::create_dir_all(dir.join("saves")).unwrap();
        let db_path = dir.join("state.db");
        let db = Arc::new(SqliteDatabase::open(&db_path).unwrap());
        let swap_dir = dir.join("swap");
        let temp_root = self.root.join("tmp").join(device);
        let journals_dir = self.root.join("journals").join(device);
        let export_root = self.root.join("export").join(device);
        let profile = ProfileContext::legacy();
        let mut app = AppService::new(db, profile, None, checker, Some(swap_dir))
            .with_snapshot_options(SnapshotOptions::instant(3))
            .with_temp_root(temp_root)
            .with_restore_journals_dir(journals_dir)
            .with_conflict_export_root(export_root);
        app.initialize(Some(self.repo.to_str().unwrap())).unwrap();
        app
    }

    /// 创建设备存档目录下的一个游戏存档路径。
    pub fn save_dir(&self, device: &str, name: &str) -> PathBuf {
        let dir = self.device_dir(device).join("saves").join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// 写文件（自动创建父目录）。
pub fn write_file(path: &Path, content: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// 读文件。
pub fn read_file(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap_or_default()
}

/// 读取存档目录中某相对路径文件内容。
pub fn read_save(save_dir: &Path, relative: &str) -> Vec<u8> {
    fs::read(save_dir.join(relative)).unwrap_or_default()
}

/// 写入存档目录中某相对路径文件。
pub fn write_save(save_dir: &Path, relative: &str, content: &[u8]) {
    let path = save_dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// 创建带档案清单的 AppService（测试多档案隔离/切换）。
pub fn app_with_profile(
    root: &Path,
    repo: &Path,
    profile_store: &ProfileStore,
    profile_id: &str,
) -> AppService {
    let file = profile_store.load(Some(repo.to_str().unwrap())).unwrap();
    let record = file
        .find(profile_id)
        .cloned()
        .expect("profile must exist");
    let context = ProfileContext::from(&record);
    let db_path = profile_store.get_profile_database_path(profile_id);
    let db = Arc::new(SqliteDatabase::open(&db_path).unwrap());
    let swap_dir = root.join("swap").join(profile_id);
    let saves_root = profile_store.get_profile_saves_directory(profile_id);
    fs::create_dir_all(&saves_root).unwrap();
    let mut app = AppService::new(
        db,
        context,
        Some(profile_store_clone(profile_store)),
        Arc::new(FixedProcessChecker { running: false }),
        Some(swap_dir),
    )
    .with_snapshot_options(SnapshotOptions::instant(3))
    .with_temp_root(root.join("tmp").join(profile_id))
    .with_restore_journals_dir(root.join("journals").join(profile_id))
    .with_conflict_export_root(root.join("export").join(profile_id));
    app.initialize(Some(repo.to_str().unwrap())).unwrap();
    app
}

/// ProfileStore 不可 Clone，这里通过相同根目录重新构造（清单文件持久化，等价）。
fn profile_store_clone(store: &ProfileStore) -> ProfileStore {
    ProfileStore::new(store.root_directory())
}
