// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 各本地仓储语义测试：GameRepository / AppliedVersions / CommitCache / Device /
//! RestoreJournal / SyncTask / Conflict / AppSettings / FileCache。

use ek_core::local::{
    ConflictRecord, ConflictStatusValue, LocalGameConfig, RestoreJournalRecord,
    RestoreJournalStatus, SyncTaskRecord, SyncTaskType, TaskStatusValue,
};
use ek_core::models::CommitInfo;
use ek_data::{
    AppliedVersionsRepository, AppSettingsRepository, CommitCacheRepository, ConflictRepository,
    DeviceRepository, FileCacheRepository, GameRepository, RestoreJournalRepository, SqliteDatabase,
    SyncTaskRepository, repositories::settings_keys,
};

fn temp_db(tag: &str) -> (SqliteDatabase, std::path::PathBuf) {
    let dir = std::env::temp_dir()
        .join("ek-data-repo-tests")
        .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = SqliteDatabase::open(dir.join("state.db")).unwrap();
    (db, dir)
}

#[test]
fn game_repository_crud_and_save_path_per_device() {
    let (db, dir) = temp_db("games");
    let repo = GameRepository::new(&db);

    let mut cfg = LocalGameConfig::new("g1", "星露谷物语");
    cfg.process_names = vec!["Stardew Valley".to_owned(), "StardewModdingAPI".to_owned()];
    cfg.executable_path = r"D:\Games\Stardew\Stardew Valley.exe".to_owned();
    repo.add_or_update_game(&cfg).unwrap();

    let mut cfg2 = LocalGameConfig::new("g2", "空洞骑士");
    cfg2.is_hidden = true;
    repo.add_or_update_game(&cfg2).unwrap();

    let list = repo.list_games().unwrap();
    assert_eq!(list.len(), 2);
    // 按名称排序（"星露谷物语" vs "空洞骑士" 按 Unicode 码位）。
    assert_eq!(repo.get_game("g1").unwrap().unwrap().process_names, cfg.process_names);
    assert!(repo.get_game("g2").unwrap().unwrap().is_hidden);

    // 更新（不改变 CreatedAt）。
    let mut updated = cfg.clone();
    updated.name = "星露谷".to_owned();
    updated.auto_backup = false;
    repo.add_or_update_game(&updated).unwrap();
    assert_eq!(repo.get_game("g1").unwrap().unwrap().name, "星露谷");
    assert!(!repo.get_game("g1").unwrap().unwrap().auto_backup);

    // 设备隔离的 SavePath。
    repo.set_save_path("g1", "device-a", r"C:\Users\a\Saves\Stardew").unwrap();
    repo.set_save_path("g1", "device-b", r"C:\Users\b\Saves\Stardew").unwrap();
    assert_eq!(
        repo.get_save_path("g1", "device-a").unwrap().as_deref(),
        Some(r"C:\Users\a\Saves\Stardew")
    );
    repo.set_save_path("g1", "device-a", r"D:\NewPath").unwrap();
    assert_eq!(
        repo.get_save_path("g1", "device-a").unwrap().as_deref(),
        Some(r"D:\NewPath")
    );
    assert!(repo.get_save_path("g1", "device-c").unwrap().is_none());

    let with_path = repo.list_games_with_save_path("device-a").unwrap();
    let g1 = with_path.iter().find(|g| g.game_id == "g1").unwrap();
    assert_eq!(g1.save_path, r"D:\NewPath");
    let g2 = with_path.iter().find(|g| g.game_id == "g2").unwrap();
    assert_eq!(g2.save_path, "");

    // 删除游戏同时清 GamePaths。
    repo.remove_game("g1").unwrap();
    assert!(repo.get_game("g1").unwrap().is_none());
    assert!(repo.get_save_path("g1", "device-a").unwrap().is_none());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn applied_versions_roundtrip() {
    let (db, dir) = temp_db("applied");
    let repo = AppliedVersionsRepository::new(&db);

    assert!(repo.get("g1").unwrap().is_none());
    repo.set("g1", "commit-1", "hash-1").unwrap();
    let rec = repo.get("g1").unwrap().unwrap();
    assert_eq!(rec.commit_id, "commit-1");
    assert_eq!(rec.manifest_hash, "hash-1");
    assert!(!rec.applied_at.is_empty());

    repo.set("g1", "commit-2", "hash-2").unwrap();
    assert_eq!(repo.get("g1").unwrap().unwrap().commit_id, "commit-2");

    repo.remove("g1").unwrap();
    assert!(repo.get("g1").unwrap().is_none());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commit_cache_upsert_and_list() {
    let (db, dir) = temp_db("commits");
    let repo = CommitCacheRepository::new(&db);

    let mut c1 = CommitInfo::default();
    c1.commit_id = "c1".to_owned();
    c1.game_id = "g1".to_owned();
    c1.device_id = "d1".to_owned();
    c1.manifest_hash = "mh1".to_owned();
    c1.parent_ids = vec!["p1".to_owned(), "p2".to_owned()];
    c1.created_at_utc = "2026-01-01T00:00:00Z".to_owned();
    c1.message = Some("first".to_owned());
    repo.upsert(&c1, true).unwrap();

    let mut c2 = CommitInfo::default();
    c2.commit_id = "c2".to_owned();
    c2.game_id = "g2".to_owned();
    c2.device_id = "d2".to_owned();
    c2.manifest_hash = "mh2".to_owned();
    c2.created_at_utc = "2026-01-02T00:00:00Z".to_owned();
    repo.upsert(&c2, false).unwrap();

    let list = repo.list_by_game("g1").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].parent_ids, vec!["p1".to_owned(), "p2".to_owned()]);
    assert_eq!(list[0].message.as_deref(), Some("first"));

    // 覆盖更新 parent/manifest/message。
    c1.manifest_hash = "mh1-new".to_owned();
    c1.message = None;
    repo.upsert(&c1, true).unwrap();
    let updated = &repo.list_by_game("g1").unwrap()[0];
    assert_eq!(updated.manifest_hash, "mh1-new");
    assert!(updated.message.is_none());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn device_get_or_create_and_regenerate_clears_paths() {
    let (db, dir) = temp_db("device");
    let repo = DeviceRepository::new(&db);
    let games = GameRepository::new(&db);

    assert!(repo.get_device().unwrap().is_none());
    let d1 = repo.get_or_create_device("PC-A").unwrap();
    assert_eq!(d1.device_name, "PC-A");
    assert!(uuid::Uuid::parse_str(&d1.device_id).is_ok());

    let again = repo.get_or_create_device("PC-IGNORED").unwrap();
    assert_eq!(again.device_id, d1.device_id);

    games.set_save_path("g1", &d1.device_id, r"C:\saves").unwrap();
    let d2 = repo.regenerate_device("PC-A").unwrap();
    assert_ne!(d2.device_id, d1.device_id);
    assert!(games.get_save_path("g1", &d1.device_id).unwrap().is_none());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_journal_pending_and_status_update() {
    let (db, dir) = temp_db("journal");
    let repo = RestoreJournalRepository::new(&db);

    let rec = RestoreJournalRecord {
        restore_id: "r1".to_owned(),
        game_id: "g1".to_owned(),
        target_commit_id: "c-target".to_owned(),
        status: RestoreJournalStatus::InProgress,
        journal_path: r"C:\journals\r1.json".to_owned(),
        created_at: "2026-01-01T00:00:00Z".to_owned(),
        updated_at: "2026-01-01T00:00:00Z".to_owned(),
    };
    repo.add(&rec).unwrap();

    let pending = repo.list_pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].restore_id, "r1");

    repo.update_status("r1", RestoreJournalStatus::Completed).unwrap();
    assert!(repo.list_pending().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sync_task_running_reset_and_conflicts() {
    let (db, dir) = temp_db("tasks");
    let tasks = SyncTaskRepository::new(&db);

    let pending = SyncTaskRecord {
        task_id: "t1".to_owned(),
        game_id: "g1".to_owned(),
        task_type: SyncTaskType::Backup,
        status: TaskStatusValue::Pending,
        payload: Some("p".to_owned()),
        retry_count: 0,
        created_at: "2026-01-01T00:00:00Z".to_owned(),
    };
    let running = SyncTaskRecord {
        task_id: "t2".to_owned(),
        game_id: "g1".to_owned(),
        task_type: SyncTaskType::ApplyVersion,
        status: TaskStatusValue::Running,
        payload: None,
        retry_count: 1,
        created_at: "2026-01-01T00:01:00Z".to_owned(),
    };
    let done = SyncTaskRecord {
        task_type: SyncTaskType::Restore,
        status: TaskStatusValue::Completed,
        task_id: "t3".to_owned(),
        game_id: "g1".to_owned(),
        payload: None,
        retry_count: 0,
        created_at: "2026-01-01T00:02:00Z".to_owned(),
    };
    tasks.add(&pending).unwrap();
    tasks.add(&running).unwrap();
    tasks.add(&done).unwrap();

    let incomplete = tasks.list_incomplete().unwrap();
    assert_eq!(incomplete.len(), 2);
    assert_eq!(incomplete[0].task_id, "t1");
    // 崩溃残留 Running 重置为 Pending。
    let t2 = incomplete.iter().find(|t| t.task_id == "t2").unwrap();
    assert_eq!(t2.status, TaskStatusValue::Pending);
    assert_eq!(t2.task_type, SyncTaskType::ApplyVersion);

    tasks.update_status("t1", TaskStatusValue::Completed).unwrap();
    let incomplete = tasks.list_incomplete().unwrap();
    assert_eq!(incomplete.len(), 1);

    let conflicts = ConflictRepository::new(&db);
    let rec = ConflictRecord {
        conflict_id: "cf1".to_owned(),
        game_id: "g1".to_owned(),
        local_commit_id: Some("lc".to_owned()),
        remote_commit_ids: vec!["rc1".to_owned(), "rc2".to_owned()],
        status: ConflictStatusValue::Open,
        created_at: "2026-01-01T00:00:00Z".to_owned(),
        resolved_at: None,
    };
    conflicts.add(&rec).unwrap();
    let open = conflicts.list_open().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].remote_commit_ids, vec!["rc1".to_owned(), "rc2".to_owned()]);
    assert!(open[0].resolved_at.is_none());

    conflicts.update_status("cf1", ConflictStatusValue::Resolved).unwrap();
    assert!(conflicts.list_open().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn app_settings_and_file_cache_hit_and_invalidation() {
    let (db, dir) = temp_db("settings-cache");
    let settings = AppSettingsRepository::new(&db);
    assert!(settings.get(settings_keys::REPO_PATH).unwrap().is_none());
    settings.set(settings_keys::REPO_PATH, r"D:\vault").unwrap();
    settings.set(settings_keys::REPO_PATH, r"E:\vault").unwrap();
    assert_eq!(settings.get(settings_keys::REPO_PATH).unwrap().as_deref(), Some(r"E:\vault"));
    settings.set(settings_keys::THEME, "2").unwrap();
    assert_eq!(settings.get(settings_keys::THEME).unwrap().as_deref(), Some("2"));

    let cache = FileCacheRepository::new(&db);
    let t1 = "2026-01-01T00:00:00Z";
    let t2 = "2026-01-02T00:00:00Z";
    cache.put("g1", "slot1.sav", 100, t1, "sha-old").unwrap();

    // (Size, LastWriteUtc) 都一致 → 命中。
    assert_eq!(
        cache.try_get("g1", "slot1.sav", 100, t1).unwrap().as_deref(),
        Some("sha-old")
    );
    // 大小变化 → 失效。
    assert!(cache.try_get("g1", "slot1.sav", 101, t1).unwrap().is_none());
    // 时间变化 → 失效。
    assert!(cache.try_get("g1", "slot1.sav", 100, t2).unwrap().is_none());

    cache.put("g1", "slot1.sav", 100, t2, "sha-new").unwrap();
    assert_eq!(
        cache.try_get("g1", "slot1.sav", 100, t2).unwrap().as_deref(),
        Some("sha-new")
    );
    assert_eq!(cache.list_by_game("g1").unwrap().len(), 1);

    cache.remove("g1", "slot1.sav").unwrap();
    assert!(cache.try_get("g1", "slot1.sav", 100, t2).unwrap().is_none());

    cache.put("g1", "a", 1, t1, "x").unwrap();
    cache.put("g1", "b", 1, t1, "y").unwrap();
    cache.put("g2", "a", 1, t1, "z").unwrap();
    cache.clear_game("g1").unwrap();
    assert!(cache.list_by_game("g1").unwrap().is_empty());
    assert_eq!(cache.list_by_game("g2").unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(dir);
}
