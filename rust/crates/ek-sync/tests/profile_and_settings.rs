// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 档案隔离 / 档案切换 / 共享设置 / 仓库迁移集成测试
//! （迁移自 ProfileIsolationTests.cs / ProfileSwitchTests.cs / SharedGameSettingsTests.cs /
//!  RepositoryMigrationTests.cs / T08 / T21）。

mod common;

use common::{TestEnv, read_save, write_save};
use ek_core::local::{ProfileContext, SyncStatus};
use ek_data::db::SqliteDatabase;
use ek_data::profiles::ProfileStore;
use ek_snapshot::SnapshotOptions;
use ek_sync::app_service::AppService;
use ek_sync::process::FixedProcessChecker;
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// 创建临时 ProfileStore（隔离在临时根下）并返回已加载清单的存储。
fn new_profile_store(root: &Path) -> ProfileStore {
    let store = ProfileStore::new(root.join("everkeep-data"));
    // 首次加载会创建默认档案并写 profiles.json。
    store.load(None).unwrap();
    store
}

/// 通过 ProfileStore 建一个新档案，返回 (profile_id, AppService)。
fn create_profile_app(
    root: &Path,
    repo: &Path,
    store: &ProfileStore,
    display_name: &str,
) -> (String, AppService) {
    let record = store.add_profile(display_name, "").unwrap();
    let profile_id = record.profile_id.clone();
    let context = ProfileContext::from(&record);
    let db = Arc::new(SqliteDatabase::open(&store.get_profile_database_path(&profile_id)).unwrap());
    let saves_root = store.get_profile_saves_directory(&profile_id);
    fs::create_dir_all(&saves_root).unwrap();
    let mut app = AppService::new(
        db,
        context,
        Some(ProfileStore::new(store.root_directory())),
        Arc::new(FixedProcessChecker { running: false }),
        Some(root.join("swap").join(&profile_id)),
    )
    .with_snapshot_options(SnapshotOptions::instant(3))
    .with_temp_root(root.join("tmp").join(&profile_id))
    .with_restore_journals_dir(root.join("journals").join(&profile_id))
    .with_conflict_export_root(root.join("export").join(&profile_id));
    app.initialize(Some(repo.to_str().unwrap())).unwrap();
    (profile_id, app)
}

/// 档案隔离：两个档案的本地数据（游戏/已应用版本/会话）互不可见。
#[test]
fn profile_isolation_keeps_local_data_separate() {
    let env = TestEnv::new("profile-isolation");
    let store = new_profile_store(&env.root);
    let (pid1, app1) = create_profile_app(&env.root, &env.repo, &store, "玩家一");
    let (pid2, app2) = create_profile_app(&env.root, &env.repo, &store, "玩家二");
    assert_ne!(pid1, pid2);

    let save1 = store.get_profile_saves_directory(&pid1).join("g1");
    let save2 = store.get_profile_saves_directory(&pid2).join("g1");
    fs::create_dir_all(&save1).unwrap();
    fs::create_dir_all(&save2).unwrap();
    write_save(&save1, "slot.sav", b"p1-data");
    write_save(&save2, "slot.sav", b"p2-data");

    let g1 = app1.create_new_game("游戏", save1.to_str().unwrap(), None, None).unwrap();
    let g2 = app2.create_new_game("游戏", save2.to_str().unwrap(), None, None).unwrap();

    // 两个档案的仓库游戏键由 playerId 派生，彼此独立
    assert_ne!(g1.game_id, g2.game_id, "不同玩家的同逻辑游戏应派生不同仓库 gameId");

    app1.backup_now(&g1.game_id, "p1 备份").unwrap();
    app2.backup_now(&g2.game_id, "p2 备份").unwrap();

    // 各档案只看到自己的游戏
    let list1 = app1.list_games().unwrap();
    let list2 = app2.list_games().unwrap();
    assert_eq!(list1.len(), 1);
    assert_eq!(list2.len(), 1);
    assert_eq!(list1[0].game_id, g1.game_id);
    assert_eq!(list2[0].game_id, g2.game_id);

    // 修改各自存档，恢复各自版本互不影响
    write_save(&save1, "slot.sav", b"changed-1");
    write_save(&save2, "slot.sav", b"changed-2");
    let versions1 = app1.list_versions(&g1.game_id).unwrap();
    app1.restore_version(&g1.game_id, &versions1[0].commit_id).unwrap();
    assert_eq!(read_save(&save1, "slot.sav"), b"p1-data");
    assert_eq!(read_save(&save2, "slot.sav"), b"changed-2");
}

/// 档案切换：离线切换 Journal 事务、卸载/重挂 junction；需确认接管。
#[test]
fn profile_switch_moves_mounts_and_requires_take_over() {
    let env = TestEnv::new("profile-switch");
    let store = new_profile_store(&env.root);
    let (pid1, app1) = create_profile_app(&env.root, &env.repo, &store, "档案一");
    let (pid2, _app2) = create_profile_app(&env.root, &env.repo, &store, "档案二");

    // 档案一：一个真实游戏存档目录（尚未接管，先确认接管后挂载）
    let save1 = store.get_profile_saves_directory(&pid1).join("game-a");
    fs::create_dir_all(&save1).unwrap();
    write_save(&save1, "slot.sav", b"profile-one-save");
    let game = app1.create_new_game("切换游戏", save1.to_str().unwrap(), None, None).unwrap();

    // 启动自检：目录有内容且未接管 → needs_take_over，不自动接管
    let ensure = app1.initialize_profile_mounts().unwrap();
    assert!(
        ensure
            .needs_take_over
            .iter()
            .any(|p| p.eq_ignore_ascii_case(save1.to_str().unwrap())),
        "首次应要求确认接管: {:?}",
        ensure.needs_take_over
    );

    // 未确认接管切换应失败
    let blocked = app1.prepare_profile_switch(&pid2, false).unwrap();
    assert!(!blocked.success);

    // 确认接管后切换成功
    let switched = app1.prepare_profile_switch(&pid2, true).unwrap();
    assert!(switched.success, "{:?}", switched.error);

    // 原存档路径应保持为 junction 挂载点（若文件系统支持；不支持的卷跳过）
    if ek_fs::JunctionLink::is_reparse_point(&save1) {
        let target = ek_fs::JunctionLink::try_get_target(&save1).unwrap_or_default();
        assert!(!target.is_empty());
    }

    // 游戏元数据仍在
    assert_eq!(game.game_id, app1.list_games().unwrap()[0].game_id);
}

/// 档案切换被运行中游戏阻止。
#[test]
fn profile_switch_blocked_when_game_running() {
    let env = TestEnv::new("profile-switch-running");
    let store = new_profile_store(&env.root);
    let record = store.add_profile("运行中", "").unwrap();
    let pid = record.profile_id.clone();
    let db = Arc::new(SqliteDatabase::open(&store.get_profile_database_path(&pid)).unwrap());
    fs::create_dir_all(store.get_profile_saves_directory(&pid)).unwrap();
    let mut app = AppService::new(
        db,
        ProfileContext::from(&record),
        Some(ProfileStore::new(store.root_directory())),
        Arc::new(FixedProcessChecker { running: true }),
        Some(env.root.join("swap").join(&pid)),
    )
    .with_snapshot_options(SnapshotOptions::instant(3))
    .with_temp_root(env.root.join("tmp").join(&pid))
    .with_restore_journals_dir(env.root.join("journals").join(&pid))
    .with_conflict_export_root(env.root.join("export").join(&pid));
    app.initialize(Some(env.repo.to_str().unwrap())).unwrap();

    let save_dir = store.get_profile_saves_directory(&pid).join("running-game");
    fs::create_dir_all(&save_dir).unwrap();
    write_save(&save_dir, "slot.sav", b"in-use");
    let _game = app
        .create_new_game(
            "运行游戏",
            save_dir.to_str().unwrap(),
            Some(&["game.exe".to_owned()]),
            None,
        )
        .unwrap();

    // check_profile_switch 应给出运行中阻断
    let blocker = app.check_profile_switch().unwrap();
    assert!(blocker.is_some(), "游戏运行中切换应被阻断");
    let blocker = blocker.unwrap();
    assert!(blocker.running_game.is_some());
    assert!(blocker.reason.contains("正在运行"));

    // 未确认接管时切换同样被拒绝
    let result = app.prepare_profile_switch("other-profile", false).unwrap();
    assert!(!result.success);
}

/// 共享进程名：A 发布后 B 读取共享设置合并到本机游戏。
#[test]
fn shared_process_names_cross_device() {
    let env = TestEnv::new("shared-settings");
    let app_a = env.app("dev-a", false);
    let app_b = env.app("dev-b", false);
    let save_a = env.save_dir("dev-a", "game");
    let save_b = env.save_dir("dev-b", "game");
    write_save(&save_a, "x.sav", b"x");
    let game_a = app_a
        .create_new_game(
            "共享设置",
            save_a.to_str().unwrap(),
            Some(&["Game.exe".to_owned()]),
            None,
        )
        .unwrap();

    let names_a = app_a.get_shared_process_names(&game_a.game_id).unwrap();
    assert_eq!(names_a, vec!["Game.exe".to_owned()]);

    // A 通过 update_game 更新共享进程名（含去重规范化）
    let mut updated = game_a.clone();
    updated.process_names = vec!["Game.exe".to_owned(), "launcher.EXE".to_owned()];
    app_a.update_game(&updated).unwrap();
    let names_a2 = app_a.get_shared_process_names(&game_a.game_id).unwrap();
    assert_eq!(
        names_a2,
        vec!["Game.exe".to_owned(), "launcher.exe".to_owned()]
    );

    // B 绑定后合并共享进程名（B 未指定，应继承 A 的）
    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "共享设置", save_b.to_str().unwrap(), None, None)
        .unwrap();
    assert_eq!(
        game_b.process_names,
        vec!["Game.exe".to_owned(), "launcher.exe".to_owned()]
    );

    // 列表合并后也带共享进程名
    let list_b = app_b.list_games_with_save_path().unwrap();
    let merged = list_b.iter().find(|g| g.game_id == game_a.game_id).unwrap();
    assert_eq!(
        merged.process_names,
        vec!["Game.exe".to_owned(), "launcher.exe".to_owned()]
    );
}

/// T21：仓库迁移（复制到新目录，校验 repositoryId，可选清空旧目录）。
#[test]
fn t21_migrate_repository_to_new_location() {
    let env = TestEnv::new("repo-migration");
    let mut app = env.app("dev-a", false);
    let save_dir = env.save_dir("dev-a", "game");
    write_save(&save_dir, "slot.sav", b"migrate-me");
    let game = app
        .create_new_game("迁移", save_dir.to_str().unwrap(), None, None)
        .unwrap();
    app.backup_now(&game.game_id, "v1").unwrap();

    let new_repo = env.root.join("repo-new");
    fs::create_dir_all(&new_repo).unwrap();
    let new_repo_str = new_repo.to_str().unwrap().to_owned();

    let result = app.migrate_repository(&new_repo_str, false).unwrap();
    assert!(!result.repository_id.is_empty());
    assert!(result.copied_file_count >= 1);
    assert_eq!(
        app.repo_path().map(|p| p.to_ascii_lowercase()),
        Some(new_repo_str.to_ascii_lowercase())
    );
    // 迁移后仍能读取版本
    let versions = app.list_versions(&game.game_id).unwrap();
    assert_eq!(versions.len(), 1);
    assert!(
        app.get_manifest(&game.game_id, &versions[0].manifest_hash)
            .unwrap()
            .is_some()
    );

    // 迁移到相同目录应报错
    assert!(app.migrate_repository(&new_repo_str, false).is_err());
}

/// T08：游戏运行中扫描禁止自动覆盖。
#[test]
fn t08_running_game_blocks_auto_apply() {
    let env = TestEnv::new("running-block");
    let app_a = env.app("dev-a", false);
    let save_a = env.save_dir("dev-a", "game");
    write_save(&save_a, "slot.sav", b"v1");
    let game_a = app_a
        .create_new_game(
            "运行中",
            save_a.to_str().unwrap(),
            Some(&["Game.exe".to_owned()]),
            None,
        )
        .unwrap();
    let c1 = app_a.backup_now(&game_a.game_id, "v1").unwrap();

    // B 为运行中设备（FixedProcessChecker { running: true }）
    let app_b = env.app("dev-b", true);
    let save_b = env.save_dir("dev-b", "game");
    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "运行中", save_b.to_str().unwrap(), None, None)
        .unwrap();
    app_b.apply_remote_version(&game_b.game_id, &c1.commit_id).unwrap();

    // A 新版本进入仓库
    write_save(&save_a, "slot.sav", b"v2-new");
    app_a.backup_now(&game_a.game_id, "v2").unwrap();

    // B 本地改了且游戏在运行
    write_save(&save_b, "slot.sav", b"b-playing");
    let report = app_b.scan_game(&game_b.game_id).unwrap();
    assert!(report.auto_apply_candidate.is_none(), "运行中不得给出自动应用候选");
    assert!(report.message.contains("游戏正在运行"));
    assert_eq!(read_save(&save_b, "slot.sav"), b"b-playing");
    let _ = SyncStatus::LocalSnapshotReady;
}
