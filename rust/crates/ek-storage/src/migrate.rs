// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 旧协议（v1）仓库迁移到当前协议（v20）。
//! 目录布局一致，迁移内容：升级所有 JSON 的 schemaVersion、
//! 用当前确定性序列化重写 Manifest 并重算 manifestHash（同步更新 Commit 引用）、
//! 更新 repo.json 的应用标识。Objects 内容寻址文件原样复制。
//! 迁移只写入目标目录，不修改源仓库。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ek_core::{
    CommitInfo, DeviceRegistration, Manifest, PlayerInfo, RepoInfo, RepoSchemaError,
    SharedGameInfo, SharedGameSettings, SharedPlaySession, json, paths, protocol,
};

use crate::store::StoreError;

/// 旧仓库协议版本。
pub const LEGACY_SCHEMA_VERSION: i32 = 1;

/// 迁移报告。
#[derive(Debug, Default, Clone)]
pub struct MigrateReport {
    /// 复制的文件总数。
    pub files_copied: usize,
    /// 升级的 Manifest 数量。
    pub manifests_migrated: usize,
    /// 更新 manifestHash 引用的 Commit 数量。
    pub commits_updated: usize,
    /// 升级 schemaVersion 的其它 JSON 文件数量（repo/devices/games/settings/sessions/players）。
    pub other_json_updated: usize,
    /// 旧 manifestHash → 新 manifestHash。
    pub manifest_hash_map: HashMap<String, String>,
}

/// 把旧协议 v1 仓库从 `source` 迁移到 `dest`。
pub fn migrate_v1_repo(source: &Path, dest: &Path) -> Result<MigrateReport, StoreError> {
    if !source.is_dir() {
        return Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("源仓库目录不存在：{}", source.display()),
        )));
    }
    if dest.exists() && dest.read_dir()?.next().is_some() {
        return Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("目标目录非空，拒绝覆盖：{}", dest.display()),
        )));
    }

    // 1. 校验源协议版本
    let repo_path = source.join(paths::REPO_INFO_KEY);
    let repo_bytes = fs::read(&repo_path)?;
    let mut repo: RepoInfo = json::from_slice_or_schema_error(&repo_bytes, paths::REPO_INFO_KEY)?;
    if repo.schema_version != LEGACY_SCHEMA_VERSION {
        return Err(StoreError::Schema(RepoSchemaError::Unsupported {
            context: format!("{}（迁移源）", paths::REPO_INFO_KEY),
            actual: repo.schema_version,
            expected: LEGACY_SCHEMA_VERSION,
        }));
    }

    // 2. 复制全部文件（objects 等原样保留）
    let mut report = MigrateReport::default();
    copy_dir(source, dest, &mut report.files_copied)?;

    // 3. 升级 repo.json（应用标识改为当前名称）
    repo.schema_version = protocol::SCHEMA_VERSION;
    repo.application = protocol::APPLICATION_NAME.to_owned();
    write_pretty(&dest.join(paths::REPO_INFO_KEY), &repo)?;
    report.other_json_updated += 1;

    // 4. 升级 devices/*.json
    for file in json_files_in(&dest.join("devices"))? {
        if !is_canonical_filename(&file, true) {
            continue;
        }
        let mut device: DeviceRegistration = read_json(&file)?;
        device.schema_version = protocol::SCHEMA_VERSION;
        write_pretty(&file, &device)?;
        report.other_json_updated += 1;
    }

    // 5. 升级 players/*.json
    for file in json_files_in(&dest.join("players"))? {
        if !is_canonical_filename(&file, true) {
            continue;
        }
        let mut player: PlayerInfo = read_json(&file)?;
        player.schema_version = protocol::SCHEMA_VERSION;
        write_pretty(&file, &player)?;
        report.other_json_updated += 1;
    }

    // 6. 逐游戏升级
    let games_dir = dest.join("games");
    if games_dir.is_dir() {
        for game_dir in sub_dirs(&games_dir)? {
            migrate_game(&game_dir, &mut report)?;
        }
    }

    Ok(report)
}

/// 迁移单个游戏目录。
fn migrate_game(game_dir: &Path, report: &mut MigrateReport) -> Result<(), StoreError> {
    // game.json
    let game_file = game_dir.join("game.json");
    if game_file.is_file() {
        let mut game: SharedGameInfo = read_json(&game_file)?;
        game.schema_version = protocol::SCHEMA_VERSION;
        write_pretty(&game_file, &game)?;
        report.other_json_updated += 1;
    }

    // settings.json
    let settings_file = game_dir.join("settings.json");
    if settings_file.is_file() {
        let mut settings: SharedGameSettings = read_json(&settings_file)?;
        settings.schema_version = protocol::SCHEMA_VERSION;
        write_pretty(&settings_file, &settings)?;
        report.other_json_updated += 1;
    }

    // sessions/<device8>/<session-id>.json
    let sessions_dir = game_dir.join("sessions");
    if sessions_dir.is_dir() {
        for device_dir in sub_dirs(&sessions_dir)? {
            for file in json_files_in(&device_dir)? {
                if !is_canonical_filename(&file, false) {
                    continue;
                }
                let mut session: SharedPlaySession = read_json(&file)?;
                session.schema_version = protocol::SCHEMA_VERSION;
                write_pretty(&file, &session)?;
                report.other_json_updated += 1;
            }
        }
    }

    // manifests/<hash>.json：重写为当前确定性字节并重算哈希
    let manifests_dir = game_dir.join("manifests");
    let mut hash_map: HashMap<String, String> = HashMap::new();
    if manifests_dir.is_dir() {
        for file in json_files_in(&manifests_dir)? {
            let Some(old_hash) = file
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"))
                .map(str::to_owned)
            else {
                continue;
            };
            if old_hash.len() != protocol::SHA256_HEX_LEN
                || !ek_core::protocol::is_valid_sha256_hex(&old_hash)
            {
                continue;
            }
            let mut manifest: Manifest = read_json(&file)?;
            manifest.schema_version = protocol::SCHEMA_VERSION;
            let bytes = json::manifest_bytes(&manifest)?;
            let new_hash = json::sha256_hex(&bytes);
            let new_path = manifests_dir.join(format!("{new_hash}.json"));
            fs::write(&new_path, &bytes)?;
            if new_hash != old_hash {
                fs::remove_file(&file)?;
            }
            hash_map.insert(old_hash.clone(), new_hash.clone());
            report.manifest_hash_map.insert(old_hash, new_hash);
            report.manifests_migrated += 1;
        }
    }

    // commits/<device8>/<commit-id>.json：升级 schema 并更新 manifestHash
    let commits_dir = game_dir.join("commits");
    if commits_dir.is_dir() {
        for device_dir in sub_dirs(&commits_dir)? {
            for file in json_files_in(&device_dir)? {
                if !is_canonical_filename(&file, false) {
                    continue;
                }
                let mut commit: CommitInfo = read_json(&file)?;
                commit.schema_version = protocol::SCHEMA_VERSION;
                if let Some(new_hash) = hash_map.get(&commit.manifest_hash) {
                    commit.manifest_hash = new_hash.clone();
                    report.commits_updated += 1;
                }
                write_pretty(&file, &commit)?;
                report.other_json_updated += 1;
            }
        }
    }

    Ok(())
}

/// 递归复制目录内容。
fn copy_dir(source: &Path, dest: &Path, count: &mut usize) -> Result<(), StoreError> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        if meta.is_dir() {
            copy_dir(&path, &dest.join(entry.file_name()), count)?;
        } else if meta.is_file() {
            fs::copy(&path, dest.join(entry.file_name()))?;
            *count += 1;
        }
    }
    Ok(())
}

/// 目录下直接的 .json 文件。
fn json_files_in(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            files.push(path);
        }
    }
    Ok(files)
}

/// 目录下直接的子目录。
fn sub_dirs(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    Ok(dirs)
}

/// 文件名是否为规范 key：GUID.json 或 64 位小写 sha256.json（忽略网盘冲突副本）。
fn is_canonical_filename(file: &Path, guid_named: bool) -> bool {
    let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if guid_named {
        paths::try_get_guid_from_file_name(name).is_some()
    } else {
        let Some(stem) = name.strip_suffix(".json") else {
            return false;
        };
        if stem.len() == protocol::SHA256_HEX_LEN
            && ek_core::protocol::is_valid_sha256_hex(stem)
        {
            return true;
        }
        paths::try_get_guid_from_file_name(name).is_some()
    }
}

/// 读取 JSON 文件。
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, StoreError> {
    let bytes = fs::read(path)?;
    let context = path.to_string_lossy().to_string();
    Ok(json::from_slice_or_schema_error(&bytes, &context)?)
}

/// 以当前确定性格式写入 JSON 文件。
fn write_pretty<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let bytes = json::to_pretty_vec(value)?;
    fs::write(path, &bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder_store::FolderRepositoryStore;
    use crate::store::RepoFileService;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ek-migrate-tests")
            .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_v1<T: serde::Serialize>(path: &Path, value: &T) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, json::to_pretty_vec(value).unwrap()).unwrap();
    }

    /// 构造旧协议 v1 仓库（含中文游戏名、一条会话、一个 manifest + commit + object）。
    fn build_v1_repo(root: &Path) -> (String, String, String) {
        let game_id = "0b6f3e2a-1111-4c2e-9f01-000000000001";
        let device_id = "0b6f3e2a-3333-4c2e-9f01-000000000003";
        let player_id = "0b6f3e2a-4444-4c2e-9f01-000000000004";
        let session_id = "0b6f3e2a-5555-4c2e-9f01-000000000005";
        let commit_id = "0b6f3e2a-6666-4c2e-9f01-000000000006";

        write_v1(
            &root.join("repo.json"),
            &RepoInfo {
                schema_version: 1,
                repository_id: "7ee3e760-1f3c-4173-b83e-7e4fb9d520b3".to_owned(),
                created_at_utc: "2026-11-23T13:12:44Z".to_owned(),
                application: "GameSaveSync".to_owned(),
            },
        );
        write_v1(
            &root.join("devices").join(format!("{device_id}.json")),
            &DeviceRegistration {
                schema_version: 1,
                device_id: device_id.to_owned(),
                device_name: "测试机".to_owned(),
                created_at_utc: "2026-11-24T01:46:49Z".to_owned(),
            },
        );
        write_v1(
            &root.join("players").join(format!("{player_id}.json")),
            &PlayerInfo {
                schema_version: 1,
                player_id: player_id.to_owned(),
                display_name: "默认档案".to_owned(),
                created_at_utc: "2026-11-30T15:23:46Z".to_owned(),
                games: Vec::new(),
            },
        );
        let game_dir = root.join("games").join(game_id);
        write_v1(
            &game_dir.join("game.json"),
            &SharedGameInfo {
                schema_version: 1,
                game_id: game_id.to_owned(),
                name: "中文游戏名".to_owned(),
                created_at_utc: "2026-12-11T14:21:06Z".to_owned(),
                description: None,
            },
        );
        write_v1(
            &game_dir.join("settings.json"),
            &SharedGameSettings {
                schema_version: 1,
                game_id: game_id.to_owned(),
                process_names: vec!["game.exe".to_owned()],
                updated_at_utc: "2026-12-11T14:54:01Z".to_owned(),
                updated_by_device_id: device_id.to_owned(),
            },
        );
        write_v1(
            &game_dir
                .join("sessions")
                .join(&device_id[..8])
                .join(format!("{session_id}.json")),
            &SharedPlaySession {
                schema_version: 1,
                session_id: session_id.to_owned(),
                game_id: game_id.to_owned(),
                device_id: device_id.to_owned(),
                started_at: "2026-12-11T14:22:58Z".to_owned(),
                ended_at: "2026-12-11T14:28:53Z".to_owned(),
                end_reason: 1,
                duration_seconds: 355,
            },
        );

        // 旧 manifest（schemaVersion=1，旧哈希按旧字节计算）
        let manifest = Manifest {
            schema_version: 1,
            game_id: game_id.to_owned(),
            files: vec![ek_core::ManifestFileEntry {
                path: "存档.sav".to_owned(),
                sha256: "a".repeat(64),
                size: 42,
                last_write_utc: None,
            }],
        };
        let old_bytes = json::manifest_bytes(&manifest).unwrap();
        let old_hash = json::sha256_hex(&old_bytes);
        let manifests_dir = game_dir.join("manifests");
        fs::create_dir_all(&manifests_dir).unwrap();
        fs::write(manifests_dir.join(format!("{old_hash}.json")), &old_bytes).unwrap();

        write_v1(
            &game_dir
                .join("commits")
                .join(&device_id[..8])
                .join(format!("{commit_id}.json")),
            &CommitInfo {
                schema_version: 1,
                commit_id: commit_id.to_owned(),
                game_id: game_id.to_owned(),
                device_id: device_id.to_owned(),
                parent_ids: Vec::new(),
                manifest_hash: old_hash.clone(),
                created_at_utc: "2026-11-30T14:01:52Z".to_owned(),
                message: Some("游戏退出自动备份".to_owned()),
            },
        );

        // object 内容原样复制
        let obj_dir = root.join("objects").join("sha256").join(&"a".repeat(2));
        fs::create_dir_all(&obj_dir).unwrap();
        fs::write(obj_dir.join("a".repeat(64)), b"save-content").unwrap();

        (old_hash, game_id.to_owned(), commit_id.to_owned())
    }

    #[test]
    fn migrates_v1_repo_to_current_protocol() {
        let root = temp_root("ok");
        let src = root.join("src");
        let dst = root.join("dst");
        let (old_hash, game_id, commit_id) = build_v1_repo(&src);

        let report = migrate_v1_repo(&src, &dst).unwrap();
        assert_eq!(report.manifests_migrated, 1);
        assert_eq!(report.commits_updated, 1);
        assert!(report.manifest_hash_map.contains_key(&old_hash));

        // 源仓库保持旧版本不被修改
        let src_repo: RepoInfo =
            serde_json::from_slice(&fs::read(src.join("repo.json")).unwrap()).unwrap();
        assert_eq!(src_repo.schema_version, 1);

        // 目标仓库可被当前 RepoFileService 正常读取并校验
        let store = FolderRepositoryStore::new(&dst).unwrap();
        let service = RepoFileService::new(store);
        let repo = service.try_read_repo_info().unwrap().unwrap();
        assert_eq!(repo.schema_version, protocol::SCHEMA_VERSION);
        assert_eq!(repo.application, "Everkeep");

        let games = service.list_games().unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "中文游戏名");
        assert_eq!(service.list_devices().unwrap().len(), 1);
        assert!(service.read_game_settings(&game_id).unwrap().is_some());
        assert_eq!(service.list_play_sessions(&game_id).unwrap().len(), 1);

        let commits = service.list_commits(&game_id).unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].commit_id, commit_id);
        assert_ne!(commits[0].manifest_hash, old_hash);
        let manifest = service
            .try_read_manifest_by_commit(&game_id, &commit_id)
            .unwrap()
            .unwrap();
        assert_eq!(manifest.schema_version, protocol::SCHEMA_VERSION);
        assert_eq!(manifest.files[0].path, "存档.sav");

        // 旧 manifest 文件已清理，仅保留新哈希文件
        let manifest_files =
            json_files_in(&dst.join("games").join(&game_id).join("manifests")).unwrap();
        assert_eq!(manifest_files.len(), 1);
        assert_eq!(
            manifest_files[0].file_name().unwrap().to_string_lossy(),
            format!("{}.json", report.manifest_hash_map[&old_hash])
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_non_v1_source_and_non_empty_dest() {
        let root = temp_root("reject");
        let src = root.join("src");
        let dst = root.join("dst");
        build_v1_repo(&src);

        fs::create_dir_all(&dst).unwrap();
        fs::write(dst.join("keep.txt"), b"x").unwrap();
        assert!(migrate_v1_repo(&src, &dst).is_err());

        let dst2 = root.join("dst2");
        fs::write(src.join("repo.json"), b"{}").unwrap();
        assert!(migrate_v1_repo(&src, &dst2).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
