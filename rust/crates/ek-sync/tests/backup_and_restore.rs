// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 备份与恢复集成测试（迁移自 BackupAndRestoreTests.cs / T01 / T02 / T03 / T10）。

mod common;

use common::{TestEnv, read_save, write_save};
use ek_core::local::LocalDirectoryState;
use ek_core::models::CommitInfo;

#[test]
fn backup_creates_manifest_and_restores_deleted_files() {
    let env = TestEnv::new("backup-restore");
    let app = env.app("dev-a", false);
    let save_dir = env.save_dir("dev-a", "game1");
    write_save(&save_dir, "slot1.sav", b"first-version");
    write_save(&save_dir, "config/options.ini", b"volume=80");

    let game = app
        .create_new_game("测试游戏", save_dir.to_str().unwrap(), None, None)
        .unwrap();

    // T01：首次备份
    let commit = app.backup_now(&game.game_id, "初始备份").unwrap();
    assert!(!commit.commit_id.is_empty());
    assert_eq!(commit.parent_ids.len(), 0);

    // 清单包含两个文件
    let manifest = app.get_manifest(&game.game_id, &commit.manifest_hash).unwrap().unwrap();
    assert_eq!(manifest.files.len(), 2);

    // 修改本地存档后恢复
    write_save(&save_dir, "slot1.sav", b"modified");
    let result = app.restore_version(&game.game_id, &commit.commit_id).unwrap();
    assert!(result.success, "{:?}", result.error);
    assert_eq!(read_save(&save_dir, "slot1.sav"), b"first-version");
    assert_eq!(read_save(&save_dir, "config/options.ini"), b"volume=80");

    // T10：恢复产生备份 Commit + 恢复 Commit（两 Commit，父指向备份与目标）
    let versions = app.list_versions(&game.game_id).unwrap();
    assert!(versions.len() >= 3, "应有 初始 + 恢复前备份 + 恢复历史版本，实际 {}", versions.len());
    let restore_commit = versions
        .iter()
        .find(|c| c.message.as_deref() == Some("恢复历史版本"))
        .expect("应存在恢复历史版本 Commit");
    assert_eq!(restore_commit.parent_ids.len(), 2, "恢复 Commit 应有两个父（备份 + 目标）");
    assert!(restore_commit.parent_ids.iter().any(|p| p == &commit.commit_id));
}

#[test]
fn delete_and_restore_removes_extra_files() {
    let env = TestEnv::new("delete-restore");
    let app = env.app("dev-a", false);
    let save_dir = env.save_dir("dev-a", "game1");
    write_save(&save_dir, "a.sav", b"aaa");
    write_save(&save_dir, "b.sav", b"bbb");
    let game = app
        .create_new_game("删除恢复", save_dir.to_str().unwrap(), None, None)
        .unwrap();
    let commit = app.backup_now(&game.game_id, "v1").unwrap();

    // 删除一个文件并新增一个文件
    std::fs::remove_file(save_dir.join("a.sav")).unwrap();
    write_save(&save_dir, "c.sav", b"ccc");

    let result = app.restore_version(&game.game_id, &commit.commit_id).unwrap();
    assert!(result.success, "{:?}", result.error);
    assert_eq!(read_save(&save_dir, "a.sav"), b"aaa");
    assert_eq!(read_save(&save_dir, "b.sav"), b"bbb");
    assert!(!save_dir.join("c.sav").exists(), "恢复后应删除多余文件");
}

#[test]
fn incremental_backup_dedups_objects() {
    let env = TestEnv::new("incremental");
    let app = env.app("dev-a", false);
    let save_dir = env.save_dir("dev-a", "game1");
    write_save(&save_dir, "a.sav", b"aaaaaaa");
    write_save(&save_dir, "b.sav", b"bbbbbbb");
    let game = app
        .create_new_game("增量", save_dir.to_str().unwrap(), None, None)
        .unwrap();

    app.backup_now(&game.game_id, "v1").unwrap();
    let (count1, bytes1) = app.get_repo_stats().unwrap();
    assert_eq!(count1, 2);

    // 第二次备份相同内容：不新增对象
    app.backup_now(&game.game_id, "v2").unwrap();
    let (count2, bytes2) = app.get_repo_stats().unwrap();
    assert_eq!(count2, 2);
    assert_eq!(bytes2, bytes1);

    // 改一个文件：只新增一个对象
    write_save(&save_dir, "a.sav", b"changed");
    app.backup_now(&game.game_id, "v3").unwrap();
    let (count3, _) = app.get_repo_stats().unwrap();
    assert_eq!(count3, 3);
}

#[test]
fn scan_detects_clean_dirty_and_unknown() {
    let env = TestEnv::new("scan-state");
    let app = env.app("dev-a", false);
    let save_dir = env.save_dir("dev-a", "game1");
    write_save(&save_dir, "a.sav", b"hello");
    let game = app
        .create_new_game("扫描", save_dir.to_str().unwrap(), None, None)
        .unwrap();

    // 尚无基线 → UnknownBaseline
    let before = app.scan_game(&game.game_id).unwrap();
    assert_eq!(before.local_state, LocalDirectoryState::UnknownBaseline);

    let commit = app.backup_now(&game.game_id, "v1").unwrap();

    // 备份后 Clean
    let after = app.scan_game(&game.game_id).unwrap();
    assert_eq!(after.local_state, LocalDirectoryState::Clean);
    assert_eq!(
        after.last_applied_commit_id.as_deref(),
        Some(commit.commit_id.as_str())
    );

    // 修改后 Dirty
    write_save(&save_dir, "a.sav", b"changed");
    let dirty = app.scan_game(&game.game_id).unwrap();
    assert_eq!(dirty.local_state, LocalDirectoryState::Dirty);
}

#[test]
fn half_commit_is_reported_as_waiting_not_applied() {
    // T11：半成品 Commit（有 Commit 无 Manifest/Object）应等待，不自动应用。
    let env = TestEnv::new("half-commit");
    let app_a = env.app("dev-a", false);
    let app_b = env.app("dev-b", false);
    let save_a = env.save_dir("dev-a", "game1");
    let save_b = env.save_dir("dev-b", "game1");
    write_save(&save_a, "a.sav", b"from-a");
    let game_a = app_a
        .create_new_game("半成品", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let commit = app_a.backup_now(&game_a.game_id, "v1").unwrap();

    // 在 B 上绑定同一游戏但删除仓库中的 Manifest，模拟半成品（对象/清单未同步到）
    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "半成品", save_b.to_str().unwrap(), None, None)
        .unwrap();
    assert_eq!(game_b.game_id, game_a.game_id);

    let manifest_path = env
        .repo
        .join("games")
        .join(&game_a.game_id)
        .join("manifests")
        .join(format!("{}.json", commit.manifest_hash));
    assert!(manifest_path.exists(), "备份后 manifest 应存在");
    std::fs::remove_file(&manifest_path).unwrap();

    let report = app_b.scan_game(&game_a.game_id).unwrap();
    assert_eq!(report.status, ek_core::local::SyncStatus::WaitingForFiles);
    assert!(report.auto_apply_candidate.is_none());
    assert_eq!(report.waiting_commits.len(), 1);
}

#[test]
fn list_versions_returns_all_commits() {
    let env = TestEnv::new("list-versions");
    let app = env.app("dev-a", false);
    let save_dir = env.save_dir("dev-a", "game1");
    write_save(&save_dir, "a.sav", b"v1");
    let game = app
        .create_new_game("版本列表", save_dir.to_str().unwrap(), None, None)
        .unwrap();
    let c1: CommitInfo = app.backup_now(&game.game_id, "v1").unwrap();
    write_save(&save_dir, "a.sav", b"v2");
    let c2 = app.backup_now(&game.game_id, "v2").unwrap();
    assert_eq!(c2.parent_ids, vec![c1.commit_id.clone()]);

    let versions = app.list_versions(&game.game_id).unwrap();
    assert_eq!(versions.len(), 2);
}
