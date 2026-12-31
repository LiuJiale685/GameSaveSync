// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 挂载管理 / 归属标记 / 单实例互斥 / 档案切换往返集成测试
//! （迁移自 MountManager / ProfileSwitchTests.cs 的核心语义）。

mod common;

use common::{TestEnv, read_save, write_save};
use ek_core::local::{OwnershipState, ProfileContext};
use ek_data::db::SqliteDatabase;
use ek_data::profiles::ProfileStore;
use ek_snapshot::SnapshotOptions;
use ek_sync::app_service::AppService;
use ek_sync::mount_manager::{MountManager, content_fingerprint};
use ek_sync::process::FixedProcessChecker;
use ek_sync::single_instance::SingleInstanceGuard;
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// 内容指纹：确定性、随文件变化、忽略归属标记文件。
#[test]
fn content_fingerprint_is_deterministic_and_tracks_changes() {
    let env = TestEnv::new("fingerprint");
    let dir = env.root.join("fp");
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("a.sav"), b"aaa").unwrap();
    fs::write(dir.join("sub").join("b.sav"), b"bbbb").unwrap();

    let fp1 = content_fingerprint(&dir);
    let fp2 = content_fingerprint(&dir);
    assert_eq!(fp1, fp2);
    assert_eq!(fp1.len(), 16);

    fs::write(dir.join("a.sav"), b"aaaaaa").unwrap();
    let fp3 = content_fingerprint(&dir);
    assert_ne!(fp1, fp3);

    // 非目录返回空串
    assert!(content_fingerprint(&env.root.join("not-exist")).is_empty());

    // 追加一个文件后指纹变化
    fs::write(dir.join("c.sav"), b"c").unwrap();
    assert_ne!(fp3, content_fingerprint(&dir));
}

/// 首次接管：未确认拒绝；确认后内容移入档案目录并建立 junction；归属状态 Owned。
#[test]
fn take_over_requires_confirmation_and_marks_owned() {
    let env = TestEnv::new("take-over");
    let game_dir = env.root.join("game").join("SaveGame");
    fs::create_dir_all(&game_dir).unwrap();
    fs::write(game_dir.join("slot1.dat"), b"save-one").unwrap();

    let target = env.root.join("profiles").join("p1").join("game-1");

    // 未确认 → 拒绝，不移动任何文件
    assert!(MountManager::take_over(&game_dir, &target, "p1", "g1", false).is_err());
    assert!(game_dir.join("slot1.dat").exists());
    assert_eq!(MountManager::inspect(&game_dir, "p1", "g1"), OwnershipState::Unknown);

    // 确认接管
    MountManager::take_over(&game_dir, &target, "p1", "g1", true).unwrap();
    assert!(target.join("slot1.dat").exists());
    assert!(ek_fs::JunctionLink::is_reparse_point(&game_dir));
    assert_eq!(read_save(&game_dir, "slot1.dat"), b"save-one");
    assert_eq!(MountManager::inspect(&game_dir, "p1", "g1"), OwnershipState::Owned);

    // 其他档案识别为外来
    assert_eq!(MountManager::inspect(&game_dir, "p2", "g1"), OwnershipState::Foreign);
    // 其他游戏键识别为外来
    assert_eq!(MountManager::inspect(&game_dir, "p1", "g2"), OwnershipState::Foreign);

    // 内容被外部改动后识别为 Tampered
    fs::write(target.join("slot1.dat"), b"changed").unwrap();
    assert_eq!(MountManager::inspect(&game_dir, "p1", "g1"), OwnershipState::Tampered);

    // 刷新指纹后恢复 Owned
    MountManager::refresh_fingerprint(&game_dir, "p1", "g1");
    assert_eq!(MountManager::inspect(&game_dir, "p1", "g1"), OwnershipState::Owned);
}

/// 挂载/卸载幂等且不触碰内容。
#[test]
fn mount_and_unmount_are_idempotent_and_preserve_data() {
    let env = TestEnv::new("mount-unmount");
    let game_dir = env.root.join("game").join("Slot");
    fs::create_dir_all(&game_dir).unwrap();
    let target_a = env.root.join("profiles").join("a").join("g1");
    let target_b = env.root.join("profiles").join("b").join("g1");
    fs::create_dir_all(&target_a).unwrap();
    fs::write(target_a.join("slot.sav"), b"alpha").unwrap();

    // 挂载到 A，再重复挂载应幂等
    MountManager::mount(&game_dir, &target_a, "pa", "g1").unwrap();
    MountManager::mount(&game_dir, &target_a, "pa", "g1").unwrap();
    assert_eq!(read_save(&game_dir, "slot.sav"), b"alpha");

    // 切换到 B（不移动内容：B 为空目录）
    MountManager::mount(&game_dir, &target_b, "pb", "g1").unwrap();
    assert!(target_b.is_dir());
    assert!(read_save(&game_dir, "slot.sav").is_empty());
    assert_eq!(read_save(&target_a, "slot.sav"), b"alpha");

    // 卸载：恢复普通空目录，A 数据仍在
    MountManager::unmount(&game_dir).unwrap();
    assert!(!ek_fs::JunctionLink::is_reparse_point(&game_dir));
    assert!(game_dir.is_dir());
    assert_eq!(read_save(&target_a, "slot.sav"), b"alpha");
    // 再次卸载幂等
    MountManager::unmount(&game_dir).unwrap();
}

/// 单实例互斥：同一仓库+档案第二个实例失败；不同档案可共存。
#[cfg(windows)]
#[test]
fn single_instance_blocks_second_holder() {
    let env = TestEnv::new("single-instance");
    let repo = env.repo.to_str().unwrap();

    let guard = SingleInstanceGuard::try_acquire(repo, "profile-a").unwrap();
    assert!(guard.name().starts_with("Everkeep-"));
    assert!(guard.name().ends_with("-profile-a"));

    // 同仓库同档案 → 失败
    assert!(SingleInstanceGuard::try_acquire(repo, "profile-a").is_err());
    // 同仓库不同档案 → 允许
    let other = SingleInstanceGuard::try_acquire(repo, "profile-b").unwrap();
    assert!(other.name().ends_with("-profile-b"));

    // 大小写不同的仓库路径视为同一路径（名称按小写计算）
    assert!(SingleInstanceGuard::try_acquire(&repo.to_ascii_uppercase(), "profile-a").is_err());

    drop(guard);
    // 释放后可再次获取
    let again = SingleInstanceGuard::try_acquire(repo, "profile-a").unwrap();
    assert_eq!(again.name(), SingleInstanceGuard::mutex_name(repo, "profile-a"));
}

/// 递归收集目录下所有文件（相对路径, 内容）。
fn read_save_tree(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else if let Ok(bytes) = fs::read(&path) {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .to_string();
                out.push((rel, bytes));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

/// 建一个指定档案的 AppService（使用 ProfileStore 的隔离 DB 与存档根）。
fn profile_app(
    root: &Path,
    repo: &Path,
    profile_store: &ProfileStore,
    profile_id: &str,
) -> AppService {
    let file = profile_store.load(Some(repo.to_str().unwrap())).unwrap();
    let record = file.find(profile_id).cloned().expect("档案必须存在");
    let context = ProfileContext::from(&record);
    let db = Arc::new(
        SqliteDatabase::open(&profile_store.get_profile_database_path(profile_id)).unwrap(),
    );
    fs::create_dir_all(profile_store.get_profile_saves_directory(profile_id)).unwrap();
    let mut app = AppService::new(
        db,
        context,
        Some(ProfileStore::new(profile_store.root_directory())),
        Arc::new(FixedProcessChecker { running: false }),
        Some(root.join("swap").join(profile_id)),
    )
    .with_snapshot_options(SnapshotOptions::instant(3))
    .with_temp_root(root.join("tmp").join(profile_id))
    .with_restore_journals_dir(root.join("journals").join(profile_id))
    .with_conflict_export_root(root.join("export").join(profile_id));
    app.initialize(Some(repo.to_str().unwrap())).unwrap();
    app
}

/// 档案切换往返 A→B→A：两边存档内容各自保持（迁移自 ProfileSwitchTests.Switch_RoundTrip）。
#[test]
fn profile_switch_round_trip_preserves_both_sides_saves() {
    let env = TestEnv::new("profile-round-trip");
    let store = ProfileStore::new(env.root.join("everkeep-data"));
    store.load(None).unwrap();
    let rec_a = store.add_profile("A", "").unwrap();
    let rec_b = store.add_profile("B", "").unwrap();

    let game_dir = env.root.join("game").join("SaveGame");
    fs::create_dir_all(&game_dir).unwrap();
    write_save(&game_dir, "slot1.dat", b"A-save");

    // ---- A 首次运行：建档，存档目录仍是真实目录 ----
    let app_a = profile_app(&env.root, &env.repo, &store, &rec_a.profile_id);
    app_a
        .create_new_game("TestGame", game_dir.to_str().unwrap(), None, None)
        .unwrap();

    // 启动自检要求确认接管
    let ensure_a = app_a.initialize_profile_mounts().unwrap();
    assert!(
        ensure_a
            .needs_take_over
            .iter()
            .any(|p| p.eq_ignore_ascii_case(game_dir.to_str().unwrap()))
    );
    // 未确认 → 拒绝，不移动文件
    let refused = app_a.prepare_profile_switch(&rec_b.profile_id, false).unwrap();
    assert!(!refused.success);
    assert_eq!(read_save(&game_dir, "slot1.dat"), b"A-save");

    // 确认接管 → 接管 + 卸载
    let off = app_a.prepare_profile_switch(&rec_b.profile_id, true).unwrap();
    assert!(off.success, "{:?}", off.error);
    let target_a = store.get_profile_saves_directory(&rec_a.profile_id);
    assert!(read_save_tree(&target_a).iter().any(|(_, v)| v == b"A-save"));
    assert!(game_dir.is_dir());
    assert!(read_save(&game_dir, "slot1.dat").is_empty(), "卸载后应为空目录");

    // ---- B 启动：空目录自动挂载，写入自己的存档 ----
    let app_b = profile_app(&env.root, &env.repo, &store, &rec_b.profile_id);
    app_b
        .create_new_game("TestGame", game_dir.to_str().unwrap(), None, None)
        .unwrap();
    let ensure_b = app_b.initialize_profile_mounts().unwrap();
    assert!(ensure_b.needs_take_over.is_empty());
    assert!(ek_fs::JunctionLink::is_reparse_point(&game_dir));

    write_save(&game_dir, "slot1.dat", b"B-save");
    assert_eq!(read_save(&game_dir, "slot1.dat"), b"B-save");
    let target_b = store.get_profile_saves_directory(&rec_b.profile_id);
    assert!(read_save_tree(&target_b).iter().any(|(_, v)| v == b"B-save"));

    // ---- B → A 往返：A 的存档原样回来 ----
    let back = app_b.prepare_profile_switch(&rec_a.profile_id, true).unwrap();
    assert!(back.success, "{:?}", back.error);

    let app_a2 = profile_app(&env.root, &env.repo, &store, &rec_a.profile_id);
    let ensure_a2 = app_a2.initialize_profile_mounts().unwrap();
    assert!(ensure_a2.needs_take_over.is_empty());
    assert_eq!(read_save(&game_dir, "slot1.dat"), b"A-save");
    // B 的存档仍在 B 的目录里（互不覆盖）
    assert!(read_save_tree(&target_b).iter().any(|(_, v)| v == b"B-save"));
}
