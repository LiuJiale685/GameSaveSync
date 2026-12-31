// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 冲突检测与处理集成测试（迁移自 ConflictDetectionTests.cs / T05 / T06 / T11）。

mod common;

use common::{TestEnv, read_save, write_save};
use ek_core::local::{ConflictResolution, LocalDirectoryState, SyncStatus};

/// T06：A 与 B 从同一基线各自提交 → 多 Head → ConflictDetected。
#[test]
fn t06_parallel_commits_produce_conflict() {
    let env = TestEnv::new("conflict-parallel");
    let app_a = env.app("dev-a", false);
    let app_b = env.app("dev-b", false);
    let save_a = env.save_dir("dev-a", "game");
    let save_b = env.save_dir("dev-b", "game");
    write_save(&save_a, "slot.sav", b"base");
    let game_a = app_a
        .create_new_game("冲突", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let base = app_a.backup_now(&game_a.game_id, "基线").unwrap();

    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "冲突", save_b.to_str().unwrap(), None, None)
        .unwrap();
    app_b.apply_remote_version(&game_b.game_id, &base.commit_id).unwrap();

    // A 与 B 各自修改并提交（互不可见对方的新提交前，已彼此拉取基线）
    write_save(&save_a, "slot.sav", b"from-a");
    let c_a = app_a.backup_now(&game_a.game_id, "A 提交").unwrap();

    write_save(&save_b, "slot.sav", b"from-b");
    let c_b = app_b.backup_now(&game_b.game_id, "B 提交").unwrap();
    assert_eq!(c_a.parent_ids, vec![base.commit_id.clone()]);
    assert_eq!(c_b.parent_ids, vec![base.commit_id.clone()]);

    // B 扫描：两个 Head（c_a 与 c_b）→ ConflictDetected
    let report = app_b.scan_game(&game_b.game_id).unwrap();
    assert_eq!(report.status, SyncStatus::ConflictDetected);
    assert!(report.conflict_heads.len() >= 2, "应有两个冲突 Head");
    assert!(report.auto_apply_candidate.is_none());

    // 冲突记录已落库
    let conflicts = app_b.list_conflicts().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].game_id, game_a.game_id);

    // 再次扫描不重复新增冲突
    let _ = app_b.scan_game(&game_b.game_id).unwrap();
    assert_eq!(app_b.list_conflicts().unwrap().len(), 1);
}

/// 冲突处理选项 1：保留本机版本（合并父版本收敛）。
#[test]
fn resolve_conflict_keep_local_merges_parents() {
    let env = TestEnv::new("conflict-keep-local");
    let app_a = env.app("dev-a", false);
    let app_b = env.app("dev-b", false);
    let save_a = env.save_dir("dev-a", "game");
    let save_b = env.save_dir("dev-b", "game");
    write_save(&save_a, "slot.sav", b"base");
    let game_a = app_a
        .create_new_game("冲突-本机", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let base = app_a.backup_now(&game_a.game_id, "基线").unwrap();
    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "冲突-本机", save_b.to_str().unwrap(), None, None)
        .unwrap();
    app_b.apply_remote_version(&game_b.game_id, &base.commit_id).unwrap();

    write_save(&save_a, "slot.sav", b"from-a");
    let c_a = app_a.backup_now(&game_a.game_id, "A 提交").unwrap();
    write_save(&save_b, "slot.sav", b"from-b");
    let c_b = app_b.backup_now(&game_b.game_id, "B 提交").unwrap();

    let _ = app_b.scan_game(&game_b.game_id).unwrap();
    let conflict = app_b.list_conflicts().unwrap().remove(0);

    let result = app_b
        .resolve_conflict(&conflict.conflict_id, ConflictResolution::KeepLocal, None)
        .unwrap();
    assert!(result.success, "{}", result.message);
    let new_commit = result.new_commit.expect("应发布收敛 Commit");
    // 新 Commit 的父包含远端 c_a 与本机 c_b
    assert!(new_commit.parent_ids.iter().any(|p| p == &c_a.commit_id));
    assert!(new_commit.parent_ids.iter().any(|p| p == &c_b.commit_id));
    // 本机内容保持
    assert_eq!(read_save(&save_b, "slot.sav"), b"from-b");
    // 冲突已关闭
    assert!(app_b.list_conflicts().unwrap().is_empty());

    // 再扫描：单一 Head（收敛 Commit）且本地 Clean
    let report = app_b.scan_game(&game_b.game_id).unwrap();
    assert_eq!(report.status, SyncStatus::RemoteVersionVerified);
    assert_eq!(report.local_state, LocalDirectoryState::Clean);
    assert!(report.heads.len() == 1);
}

/// 冲突处理选项 2：使用云端版本（先备份本机，再应用，再收敛父版本）。
#[test]
fn resolve_conflict_use_remote_backs_up_then_applies() {
    let env = TestEnv::new("conflict-use-remote");
    let app_a = env.app("dev-a", false);
    let app_b = env.app("dev-b", false);
    let save_a = env.save_dir("dev-a", "game");
    let save_b = env.save_dir("dev-b", "game");
    write_save(&save_a, "slot.sav", b"base");
    let game_a = app_a
        .create_new_game("冲突-云端", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let base = app_a.backup_now(&game_a.game_id, "基线").unwrap();
    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "冲突-云端", save_b.to_str().unwrap(), None, None)
        .unwrap();
    app_b.apply_remote_version(&game_b.game_id, &base.commit_id).unwrap();

    write_save(&save_a, "slot.sav", b"from-a");
    let c_a = app_a.backup_now(&game_a.game_id, "A 提交").unwrap();
    write_save(&save_b, "slot.sav", b"from-b");
    let c_b = app_b.backup_now(&game_b.game_id, "B 提交").unwrap();

    let _ = app_b.scan_game(&game_b.game_id).unwrap();
    let conflict = app_b.list_conflicts().unwrap().remove(0);
    let versions_before = app_b.list_versions(&game_a.game_id).unwrap().len();

    let result = app_b
        .resolve_conflict(
            &conflict.conflict_id,
            ConflictResolution::UseRemote,
            Some(&c_a.commit_id),
        )
        .unwrap();
    assert!(result.success, "{}", result.message);
    // 云端内容已应用
    assert_eq!(read_save(&save_b, "slot.sav"), b"from-a");
    // 先备份了本机（存在“冲突处理：应用远端版本前的本机备份”）
    let versions = app_b.list_versions(&game_a.game_id).unwrap();
    assert!(versions.len() >= versions_before + 2, "应新增备份 Commit 与收敛 Commit");
    assert!(versions
        .iter()
        .any(|c| c.message.as_deref() == Some("冲突处理：应用远端版本前的本机备份")));
    let converge = result.new_commit.expect("应发布收敛 Commit");
    assert!(converge.parent_ids.iter().any(|p| p == &c_a.commit_id));
    assert!(converge.parent_ids.iter().any(|p| p != &c_a.commit_id));
    // 本机原提交 c_b 保留在历史里
    assert!(versions.iter().any(|c| c.commit_id == c_b.commit_id));
    assert!(app_b.list_conflicts().unwrap().is_empty());
}

/// 冲突处理选项 3：分别导出到临时目录（不修改本机与仓库，冲突保持未处理）。
#[test]
fn resolve_conflict_keep_both_exports_without_modifying() {
    let env = TestEnv::new("conflict-keep-both");
    let app_a = env.app("dev-a", false);
    let app_b = env.app("dev-b", false);
    let save_a = env.save_dir("dev-a", "game");
    let save_b = env.save_dir("dev-b", "game");
    write_save(&save_a, "slot.sav", b"base");
    let game_a = app_a
        .create_new_game("冲突-导出", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let base = app_a.backup_now(&game_a.game_id, "基线").unwrap();
    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "冲突-导出", save_b.to_str().unwrap(), None, None)
        .unwrap();
    app_b.apply_remote_version(&game_b.game_id, &base.commit_id).unwrap();

    write_save(&save_a, "slot.sav", b"from-a");
    let _ = app_a.backup_now(&game_a.game_id, "A 提交").unwrap();
    write_save(&save_b, "slot.sav", b"from-b");
    let _ = app_b.backup_now(&game_b.game_id, "B 提交").unwrap();

    let _ = app_b.scan_game(&game_b.game_id).unwrap();
    let conflict = app_b.list_conflicts().unwrap().remove(0);

    let result = app_b
        .resolve_conflict(&conflict.conflict_id, ConflictResolution::KeepBothToTemp, None)
        .unwrap();
    assert!(result.success, "{}", result.message);
    assert!(!result.temp_export_paths.is_empty(), "应导出目录");
    for p in &result.temp_export_paths {
        assert!(std::path::Path::new(p).exists(), "导出目录应存在: {p}");
        let mut found = false;
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                if e.path().is_file() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name == "slot.sav" {
                        found = true;
                    }
                }
            }
        }
        assert!(found, "导出目录 {p} 应包含 slot.sav");
    }
    // 本机未被修改
    assert_eq!(read_save(&save_b, "slot.sav"), b"from-b");
    // 冲突保持未处理
    assert_eq!(app_b.list_conflicts().unwrap().len(), 1);
}

/// T05：对象损坏 → verify 失败 / 扫描不把该 Head 当作已校验。
#[test]
fn t05_corrupted_object_rejected() {
    let env = TestEnv::new("integrity-corrupt");
    let app_a = env.app("dev-a", false);
    let save_a = env.save_dir("dev-a", "game");
    write_save(&save_a, "slot.sav", b"precious");
    let game_a = app_a
        .create_new_game("损坏", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let commit = app_a.backup_now(&game_a.game_id, "v1").unwrap();
    let manifest = app_a
        .get_manifest(&game_a.game_id, &commit.manifest_hash)
        .unwrap()
        .unwrap();
    let sha = &manifest.files[0].sha256;
    let object_path = env
        .repo
        .join("objects")
        .join("sha256")
        .join(&sha[..2])
        .join(sha);
    assert!(object_path.exists(), "object 应写入仓库");

    // 篡改对象内容（保持路径存在但内容损坏）
    std::fs::write(&object_path, b"corrupted-bytes").unwrap();

    // 完整性校验拒绝（经 restore 路径触发）：恢复被拒绝（Err 或 success=false 均可）
    match app_a.restore_version(&game_a.game_id, &commit.commit_id) {
        Ok(result) => assert!(!result.success, "对象损坏时必须拒绝恢复"),
        Err(err) => {
            let text = err.to_string();
            assert!(
                text.contains("Object") || text.contains("大小不匹配") || text.contains("损坏"),
                "错误应指向对象完整性问题: {text}"
            );
        }
    }

    // 破坏后本机存档保持不变
    assert_eq!(read_save(&save_a, "slot.sav"), b"precious");

    // 扫描应识别对象校验失败，不给自动应用候选
    let report = app_a.scan_game(&game_a.game_id).unwrap();
    assert_ne!(report.status, SyncStatus::RemoteVersionVerified);
    assert!(report.auto_apply_candidate.is_none());
}

/// T04：对象缺失时扫描进入 WaitingForFiles。
#[test]
fn t04_missing_object_waits_for_files() {
    let env = TestEnv::new("integrity-missing");
    let app_a = env.app("dev-a", false);
    let save_a = env.save_dir("dev-a", "game");
    write_save(&save_a, "slot.sav", b"present");
    let game_a = app_a
        .create_new_game("缺失对象", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let commit = app_a.backup_now(&game_a.game_id, "v1").unwrap();
    let manifest = app_a
        .get_manifest(&game_a.game_id, &commit.manifest_hash)
        .unwrap()
        .unwrap();
    let sha = &manifest.files[0].sha256;
    let object_path = env
        .repo
        .join("objects")
        .join("sha256")
        .join(&sha[..2])
        .join(sha);
    std::fs::remove_file(&object_path).unwrap();

    let report = app_a.scan_game(&game_a.game_id).unwrap();
    assert_eq!(report.status, SyncStatus::WaitingForFiles);
    assert_eq!(report.waiting_commits.len(), 1);
}

/// T11：半成品 Commit（已有 Commit、Manifest 未写入）→ WaitingForFiles。
#[test]
fn t11_half_commit_waits() {
    let env = TestEnv::new("half-commit-scan");
    let app_a = env.app("dev-a", false);
    let save_a = env.save_dir("dev-a", "game");
    write_save(&save_a, "slot.sav", b"half");
    let game_a = app_a
        .create_new_game("半成品扫描", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let commit = app_a.backup_now(&game_a.game_id, "v1").unwrap();

    let manifest_path = env
        .repo
        .join("games")
        .join(&game_a.game_id)
        .join("manifests")
        .join(format!("{}.json", commit.manifest_hash));
    std::fs::remove_file(&manifest_path).unwrap();

    let report = app_a.scan_game(&game_a.game_id).unwrap();
    assert_eq!(report.status, SyncStatus::WaitingForFiles);
    assert!(report.auto_apply_candidate.is_none());
}
