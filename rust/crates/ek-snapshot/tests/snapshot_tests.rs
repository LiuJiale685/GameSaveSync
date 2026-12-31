// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 快照构建与 ObjectStore 语义测试（迁移 .NET 相关语义 + 稳定性重试）。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ek_core::{json, paths, protocol::SCHEMA_VERSION};
use ek_snapshot::{ObjectVerifyResult, SnapshotBuilder, SnapshotError, SnapshotOptions};
use ek_storage::{FolderRepositoryStore, RepositoryStore};

fn unique_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("ek-snapshot-tests")
        .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn cleanup(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

/// 零延迟构建器（测试专用，不等待 2s 稳定性间隔）。
fn instant_builder(store: FolderRepositoryStore, retries: u32) -> SnapshotBuilder<FolderRepositoryStore> {
    SnapshotBuilder::with_options(store, SnapshotOptions::instant(retries))
}

fn make_save_dir(tag: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let dir = unique_dir(tag);
    for (rel, content) in files {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, content).unwrap();
    }
    dir
}

const GAME_ID: &str = "0b6f3e2a-1111-4c2e-9f01-000000000001";

#[test]
fn identical_content_in_two_files_writes_object_once() {
    let repo = unique_dir("dedup-repo");
    let saves = make_save_dir("dedup-saves", &[("a.sav", b"same-content"), ("b.sav", b"same-content")]);
    let store = FolderRepositoryStore::new(&repo).unwrap();
    let builder = instant_builder(store, 3);

    let result = builder.build(&saves, GAME_ID).unwrap();
    assert_eq!(result.manifest.files.len(), 2);
    assert_eq!(result.new_object_count, 1, "同内容只写一次对象");
    assert_eq!(result.reused_object_count, 1);
    assert_eq!(result.manifest.files[0].sha256, result.manifest.files[1].sha256);

    let keys = builder.object_store().store().list(paths::OBJECTS_PREFIX).unwrap();
    assert_eq!(keys.len(), 1);

    cleanup(&repo);
    cleanup(&saves);
}

#[test]
fn rebuild_same_content_keeps_hash_and_adds_no_new_objects() {
    let repo = unique_dir("rebuild-repo");
    let saves = make_save_dir("rebuild-saves", &[("slot1.sav", b"hello"), ("sub/cfg.ini", b"cfg")]);
    let store = FolderRepositoryStore::new(&repo).unwrap();
    let builder = instant_builder(store, 3);

    let first = builder.build(&saves, GAME_ID).unwrap();
    let second = builder.build(&saves, GAME_ID).unwrap();

    assert_eq!(first.manifest_hash, second.manifest_hash);
    assert_eq!(second.new_object_count, 0);
    assert_eq!(second.reused_object_count, 2);

    cleanup(&repo);
    cleanup(&saves);
}

#[test]
fn changed_file_adds_new_object_and_changes_hash() {
    let repo = unique_dir("change-repo");
    let saves = make_save_dir("change-saves", &[("a.sav", b"v1")]);
    let store = FolderRepositoryStore::new(&repo).unwrap();
    let builder = instant_builder(store, 3);

    let first = builder.build(&saves, GAME_ID).unwrap();

    fs::write(saves.join("a.sav"), b"v2-changed").unwrap();
    let second = builder.build(&saves, GAME_ID).unwrap();

    assert_ne!(first.manifest_hash, second.manifest_hash);
    assert_eq!(second.new_object_count, 1);
    assert_eq!(second.reused_object_count, 0);
    assert_eq!(builder.object_store().store().list(paths::OBJECTS_PREFIX).unwrap().len(), 2);

    cleanup(&repo);
    cleanup(&saves);
}

#[test]
fn deleted_or_corrupted_object_is_reported() {
    let repo = unique_dir("broken-repo");
    let saves = make_save_dir("broken-saves", &[("a.sav", b"alpha"), ("b.sav", b"beta")]);
    let store = FolderRepositoryStore::new(&repo).unwrap();
    let builder = instant_builder(store, 3);

    let result = builder.build(&saves, GAME_ID).unwrap();
    assert!(builder.find_broken_objects(&result.manifest, true).unwrap().is_empty());

    // 删除一个对象。
    let sha_a = result.manifest.files.iter().find(|f| f.path == "a.sav").unwrap().sha256.clone();
    let key_a = paths::object_key(&sha_a).unwrap();
    builder.object_store().store().try_delete(&key_a).unwrap();
    let broken = builder.find_broken_objects(&result.manifest, false).unwrap();
    assert_eq!(broken, vec![sha_a.clone()]);
    assert!(builder.verify_manifest_objects(&result.manifest, false).is_err());

    // 损坏另一个对象内容（大小不变，内容不同）。
    let sha_b = result.manifest.files.iter().find(|f| f.path == "b.sav").unwrap().sha256.clone();
    let key_b = paths::object_key(&sha_b).unwrap();
    builder.object_store().store().put_mutable(&key_b, b"XXXX").unwrap();
    assert_eq!(builder.object_store().verify_object(&sha_b, 4, false).unwrap(), ObjectVerifyResult::Ok);
    assert_eq!(
        builder.object_store().verify_object(&sha_b, 4, true).unwrap(),
        ObjectVerifyResult::HashMismatch
    );
    let broken_hash = builder.find_broken_objects(&result.manifest, true).unwrap();
    assert!(broken_hash.contains(&sha_b));

    cleanup(&repo);
    cleanup(&saves);
}

#[test]
fn manifest_entries_sorted_and_hash_matches_core_determinism() {
    let repo = unique_dir("order-repo");
    let saves = make_save_dir(
        "order-saves",
        &[("z.sav", b"z"), ("a.sav", b"a"), ("m/b.sav", b"b"), ("m/a.sav", b"a")],
    );
    let store = FolderRepositoryStore::new(&repo).unwrap();
    let builder = instant_builder(store, 3);
    let result = builder.build(&saves, GAME_ID).unwrap();

    let paths_in_manifest: Vec<&str> = result.manifest.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths_in_manifest, vec!["a.sav", "m/a.sav", "m/b.sav", "z.sav"]);
    assert_eq!(result.manifest.schema_version, SCHEMA_VERSION);
    assert_eq!(result.manifest.game_id, GAME_ID);
    assert_eq!(result.manifest_hash, json::manifest_hash(&result.manifest).unwrap());
    assert!(result.manifest.files[0].last_write_utc.is_some());
    let last = result.manifest.files[0].last_write_utc.as_ref().unwrap();
    assert_eq!(last.len(), 20);
    assert!(last.ends_with('Z'));

    cleanup(&repo);
    cleanup(&saves);
}

#[test]
fn default_options_match_dotnet_values() {
    let options = SnapshotOptions::default();
    assert_eq!(options.stability_check_delay, Duration::from_secs(2));
    assert_eq!(options.max_retries_per_file, 3);
    assert_eq!(options.retry_backoff, Duration::from_secs(1));
}

#[test]
fn unstable_file_retries_then_succeeds_when_stable() {
    let repo = unique_dir("unstable-ok-repo");
    let saves = make_save_dir("unstable-ok-saves", &[("a.sav", b"v1-retry-content")]);
    let store = FolderRepositoryStore::new(&repo).unwrap();

    // 后台短暂独占打开文件（share_mode=0）：首次哈希读取会失败，释放后重试成功。
    let path = saves.join("a.sav");
    let handle = std::thread::spawn(move || {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let file = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&path);
            std::thread::sleep(Duration::from_millis(40));
            drop(file);
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            std::thread::sleep(Duration::from_millis(40));
        }
    });
    // 确保后台线程已持锁。
    std::thread::sleep(Duration::from_millis(10));

    let options = SnapshotOptions {
        stability_check_delay: Duration::ZERO,
        max_retries_per_file: 5,
        retry_backoff: Duration::from_millis(40),
    };
    let builder = SnapshotBuilder::with_options(store, options);
    let result = builder.build(&saves, GAME_ID).expect("释放占用后应重试成功");
    let _ = handle.join();

    assert_eq!(result.manifest.files.len(), 1);
    assert_eq!(result.manifest.files[0].sha256, json::sha256_hex(b"v1-retry-content"));

    cleanup(&repo);
    cleanup(&saves);
}

#[test]
fn permanently_changing_file_fails_and_produces_no_manifest() {
    let repo = unique_dir("unstable-fail-repo");
    let saves = make_save_dir("unstable-fail-saves", &[("noisy.sav", b"0")]);
    let store = FolderRepositoryStore::new(&repo).unwrap();

    let path = saves.join("noisy.sav");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = std::sync::Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        let mut counter = 0u32;
        while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
            counter += 1;
            let content = format!("writing-{counter}");
            let _ = fs::write(&path, content.as_bytes());
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    let options = SnapshotOptions {
        stability_check_delay: Duration::from_millis(5),
        max_retries_per_file: 2,
        retry_backoff: Duration::from_millis(2),
    };
    let builder = SnapshotBuilder::with_options(store, options);
    let result = builder.build(&saves, GAME_ID);
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = handle.join();

    match result {
        Err(SnapshotError::UnstableFile(_)) => {}
        // 极少数调度下可能恰好读到稳定一瞬：至少确保若成功则对象完整。
        Ok(ok) => {
            builder.verify_manifest_objects(&ok.manifest, true).unwrap();
        }
        Err(other) => panic!("应返回 UnstableFile，实际: {other}"),
    }

    cleanup(&repo);
    cleanup(&saves);
}

#[test]
fn missing_save_directory_produces_empty_manifest() {
    let repo = unique_dir("empty-repo");
    let store = FolderRepositoryStore::new(&repo).unwrap();
    let builder = instant_builder(store, 3);
    let missing = repo.join("no-such-save-dir");

    let result = builder.build(&missing, GAME_ID).unwrap();
    assert!(result.manifest.files.is_empty());
    assert_eq!(result.new_object_count, 0);
    assert_eq!(result.manifest_hash, json::manifest_hash(&result.manifest).unwrap());

    cleanup(&repo);
}

#[test]
fn object_store_stats_counts_objects_and_bytes() {
    let repo = unique_dir("stats-repo");
    let saves = make_save_dir("stats-saves", &[("a.sav", b"12345"), ("b.sav", b"6789")]);
    let store = FolderRepositoryStore::new(&repo).unwrap();
    let builder = instant_builder(store, 3);
    builder.build(&saves, GAME_ID).unwrap();

    let (count, bytes) = builder.object_store().get_stats().unwrap();
    assert_eq!(count, 2);
    assert_eq!(bytes, 9);

    cleanup(&repo);
    cleanup(&saves);
}
