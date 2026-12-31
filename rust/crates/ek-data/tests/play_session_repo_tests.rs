// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! PlaySessionRepository 语义测试（迁移 PlaySessionTests.cs 仓储部分；
//! 状态机 PlaySessionRecorder 在 P4 的 ek-sync 中测试）。

use ek_core::local::{PlaySessionEndReason, PlaySessionRecord};
use ek_data::{PlaySessionRepository, SqliteDatabase};

const GAME_ID: &str = "game-1";

fn setup() -> (SqliteDatabase, String) {
    let dir = std::env::temp_dir()
        .join("ek-data-session-tests")
        .join(uuid::Uuid::new_v4().simple().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.db");
    (SqliteDatabase::open(&path).unwrap(), dir.to_string_lossy().into_owned())
}

#[test]
fn stats_and_short_session_filter() {
    let (db, _dir) = setup();
    let repo = PlaySessionRepository::new(&db);

    // 短会话 30 秒：入库但不计入统计。
    repo.insert("s-short", GAME_ID, "2026-01-01T10:00:00Z").unwrap();
    repo.finish("s-short", "2026-01-01T10:00:30Z", PlaySessionEndReason::NormalExit).unwrap();

    let stats = repo.get_stats(GAME_ID).unwrap();
    assert!(!stats.has_data());
    assert_eq!(stats.session_count, 0);
    assert_eq!(repo.get_all_sessions().unwrap().len(), 1);

    // 40 分钟会话：计入统计。
    repo.insert("s-long", GAME_ID, "2026-01-02T10:00:00Z").unwrap();
    repo.finish("s-long", "2026-01-02T10:40:00Z", PlaySessionEndReason::NormalExit).unwrap();

    let stats = repo.get_stats(GAME_ID).unwrap();
    assert!(stats.has_data());
    assert_eq!(stats.session_count, 1);
    assert_eq!(stats.total_seconds, 40 * 60);
    assert_eq!(stats.average_seconds, 40 * 60);
    assert_eq!(stats.longest_seconds, 40 * 60);
    assert_eq!(stats.first_played_at.as_deref(), Some("2026-01-02T10:00:00Z"));
    assert_eq!(stats.last_played_at.as_deref(), Some("2026-01-02T10:40:00Z"));

    let _ = std::fs::remove_dir_all(_dir);
}

#[test]
fn orphan_closed_at_last_seen_and_running_count() {
    let (db, _dir) = setup();
    let repo = PlaySessionRepository::new(&db);

    repo.insert("s-orphan", GAME_ID, "2026-01-01T10:00:00Z").unwrap();
    repo.touch_last_seen("s-orphan", "2026-01-01T10:25:00Z").unwrap();
    assert_eq!(repo.count_running().unwrap(), 1);

    let closed = repo.close_orphans().unwrap();
    assert_eq!(closed, 1);
    assert_eq!(repo.count_running().unwrap(), 0);

    let sessions = repo.get_recent_sessions(GAME_ID, 10).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].end_reason, PlaySessionEndReason::Interrupted);
    assert_eq!(sessions[0].ended_at, "2026-01-01T10:25:00Z");
    assert_eq!(sessions[0].duration_seconds, 25 * 60);

    let _ = std::fs::remove_dir_all(_dir);
}

#[test]
fn close_all_marks_app_closed_and_clamps() {
    let (db, _dir) = setup();
    let repo = PlaySessionRepository::new(&db);

    repo.insert("s1", GAME_ID, "2026-01-01T10:00:00Z").unwrap();
    repo.close_all("2026-01-01T11:30:00Z", PlaySessionEndReason::AppClosed).unwrap();

    let session = &repo.get_recent_sessions(GAME_ID, 10).unwrap()[0];
    assert_eq!(session.end_reason, PlaySessionEndReason::AppClosed);
    assert_eq!(session.duration_seconds, 90 * 60);
    assert_eq!(repo.count_running().unwrap(), 0);

    // 结束时间早于开始时间：夹紧为 0。
    repo.insert("s-clamp", GAME_ID, "2026-01-02T12:00:00Z").unwrap();
    repo.finish("s-clamp", "2026-01-02T11:00:00Z", PlaySessionEndReason::NormalExit).unwrap();
    let clamped = repo
        .get_recent_sessions(GAME_ID, 10)
        .unwrap()
        .into_iter()
        .find(|s| s.session_id == "s-clamp")
        .unwrap();
    assert_eq!(clamped.duration_seconds, 0);

    let _ = std::fs::remove_dir_all(_dir);
}

#[test]
fn recent_sessions_ordered_desc_and_limited() {
    let (db, _dir) = setup();
    let repo = PlaySessionRepository::new(&db);

    for i in 1..=5 {
        let id = format!("s{i}");
        let start = format!("2026-01-0{i}T10:00:00Z");
        let end = format!("2026-01-0{i}T11:00:00Z");
        repo.insert(&id, GAME_ID, &start).unwrap();
        repo.finish(&id, &end, PlaySessionEndReason::NormalExit).unwrap();
    }

    let recent = repo.get_recent_sessions(GAME_ID, 3).unwrap();
    assert_eq!(recent.len(), 3);
    assert_eq!(recent[0].session_id, "s5");
    assert_eq!(recent[2].session_id, "s3");

    let _ = std::fs::remove_dir_all(_dir);
}

#[test]
fn stats_reports_first_last_average_longest() {
    let (db, _dir) = setup();
    let repo = PlaySessionRepository::new(&db);

    repo.insert("s1", GAME_ID, "2026-01-01T09:00:00Z").unwrap();
    repo.finish("s1", "2026-01-01T09:20:00Z", PlaySessionEndReason::NormalExit).unwrap();
    repo.insert("s2", GAME_ID, "2026-01-03T20:00:00Z").unwrap();
    repo.finish("s2", "2026-01-03T23:00:00Z", PlaySessionEndReason::NormalExit).unwrap();

    let stats = repo.get_stats(GAME_ID).unwrap();
    assert_eq!(stats.session_count, 2);
    let total = 20 * 60 + 3 * 3600;
    assert_eq!(stats.total_seconds, total);
    assert_eq!(stats.average_seconds, total / 2);
    assert_eq!(stats.longest_seconds, 3 * 3600);
    assert_eq!(stats.first_played_at.as_deref(), Some("2026-01-01T09:00:00Z"));
    assert_eq!(stats.last_played_at.as_deref(), Some("2026-01-03T23:00:00Z"));

    // 无数据游戏。
    let empty = repo.get_stats("no-such-game").unwrap();
    assert!(!empty.has_data());
    assert_eq!(empty.session_count, 0);
    assert_eq!(empty.total_seconds, 0);
    assert_eq!(empty.first_played_at, None);
    assert_eq!(empty.last_played_at, None);

    let _ = std::fs::remove_dir_all(_dir);
}

#[test]
fn count_finished_ignores_running_and_import_dedups_by_session_id() {
    let (db, _dir) = setup();
    let repo = PlaySessionRepository::new(&db);

    assert_eq!(repo.count_finished_sessions(GAME_ID).unwrap(), 0);

    repo.insert("s-done", GAME_ID, "2026-01-01T10:00:00Z").unwrap();
    repo.finish("s-done", "2026-01-01T11:00:00Z", PlaySessionEndReason::NormalExit).unwrap();
    repo.insert("s-running", GAME_ID, "2026-01-01T12:00:00Z").unwrap();
    assert_eq!(repo.count_finished_sessions(GAME_ID).unwrap(), 1);
    assert_eq!(repo.count_finished_sessions("no-such-game").unwrap(), 0);

    // 导入：已存在 SessionId 不重复插入。
    let imported = vec![
        PlaySessionRecord {
            session_id: "s-done".to_owned(),
            game_id: GAME_ID.to_owned(),
            started_at: "2026-01-01T10:00:00Z".to_owned(),
            ended_at: "2026-01-01T11:00:00Z".to_owned(),
            end_reason: PlaySessionEndReason::NormalExit,
            duration_seconds: 3600,
        },
        PlaySessionRecord {
            session_id: "remote-1".to_owned(),
            game_id: GAME_ID.to_owned(),
            started_at: "2026-01-05T10:00:00Z".to_owned(),
            ended_at: "2026-01-05T11:00:00Z".to_owned(),
            end_reason: PlaySessionEndReason::NormalExit,
            duration_seconds: 3600,
        },
    ];
    assert_eq!(repo.import_sessions(&imported).unwrap(), 1);
    assert_eq!(repo.import_sessions(&imported).unwrap(), 0, "再次导入应全部去重");

    // 统计累加跨设备会话。
    let stats = repo.get_stats(GAME_ID).unwrap();
    assert_eq!(stats.session_count, 2);
    assert_eq!(stats.total_seconds, 7200);

    // 导入的会话不会被再次发布。
    let local_only = repo.get_finished_local_sessions(GAME_ID).unwrap();
    assert!(local_only.iter().all(|s| s.session_id != "remote-1"));
    assert!(local_only.iter().any(|s| s.session_id == "s-done"));

    let _ = std::fs::remove_dir_all(_dir);
}
