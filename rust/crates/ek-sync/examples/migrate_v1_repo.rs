// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 一次性迁移工具：把旧协议 v1 仓库复制并升级为当前协议（v20），
//! 同时把本机档案数据库中 AppliedVersions 的 manifestHash 映射为新值。
//! 用法：cargo run -p ek-sync --example migrate_v1_repo -- <源仓库> <目标仓库> [state.db ...]

use std::path::PathBuf;

use ek_data::db::SqliteDatabase;
use ek_data::repositories::{AppliedVersionsRepository, GameRepository};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("用法：migrate_v1_repo <源仓库> <目标仓库> [state.db ...]");
        std::process::exit(2);
    }
    let source = PathBuf::from(&args[0]);
    let dest = PathBuf::from(&args[1]);
    let db_paths: Vec<PathBuf> = args[2..].iter().map(PathBuf::from).collect();

    let report = match ek_storage::migrate_v1_repo(&source, &dest) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("仓库迁移失败：{err}");
            std::process::exit(1);
        }
    };
    println!(
        "仓库已迁移：复制 {} 文件，升级 {} 个 Manifest，更新 {} 个 Commit，其它 JSON {} 个",
        report.files_copied,
        report.manifests_migrated,
        report.commits_updated,
        report.other_json_updated
    );

    for db_path in &db_paths {
        match update_applied_versions(db_path, &report.manifest_hash_map) {
            Ok(updated) => println!("{}：更新 AppliedVersions {} 条", db_path.display(), updated),
            Err(err) => {
                eprintln!("更新数据库 {} 失败：{err}", db_path.display());
                std::process::exit(1);
            }
        }
    }
}

/// 把数据库里已应用版本的旧 manifestHash 更新为新值，返回更新条数。
fn update_applied_versions(
    db_path: &std::path::Path,
    hash_map: &std::collections::HashMap<String, String>,
) -> Result<usize, String> {
    let db = SqliteDatabase::open(db_path).map_err(|e| e.to_string())?;
    let games = GameRepository::new(&db)
        .list_games()
        .map_err(|e| e.to_string())?;
    let applied = AppliedVersionsRepository::new(&db);
    let mut updated = 0usize;
    for game in games {
        let Some(record) = applied.get(&game.game_id).map_err(|e| e.to_string())? else {
            continue;
        };
        if let Some(new_hash) = hash_map.get(&record.manifest_hash) {
            applied
                .set(&game.game_id, &record.commit_id, new_hash)
                .map_err(|e| e.to_string())?;
            updated += 1;
        }
    }
    Ok(updated)
}
