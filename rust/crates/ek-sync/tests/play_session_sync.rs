// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 游戏运行时长会话同步集成测试（迁移自 PlaySessionSyncTests.cs / 时长跨设备累加）。

mod common;

use common::{TestEnv, write_save};
use ek_core::local::PlaySessionEndReason;
use ek_data::repositories::PlaySessionRepository;
use ek_sync::play_session_recorder::PlaySessionRecorder;
use std::sync::{Arc, Mutex};

/// 双设备会话通过仓库合并（按 SessionId 去重累加）。
#[test]
fn play_sessions_sync_across_devices() {
    let env = TestEnv::new("session-sync");
    let app_a = env.app("dev-a", false);
    let app_b = env.app("dev-b", false);
    let save_a = env.save_dir("dev-a", "game");
    let save_b = env.save_dir("dev-b", "game");
    write_save(&save_a, "slot.sav", b"v1");

    let game_a = app_a
        .create_new_game("时长", save_a.to_str().unwrap(), None, None)
        .unwrap();
    let game_b = app_b
        .bind_existing_game(&game_a.game_id, "时长", save_b.to_str().unwrap(), None, None)
        .unwrap();

    // 会话 ID 必须是 GUID（仓库 key 规范化要求）。
    let sess_a_1 = uuid::Uuid::new_v4().hyphenated().to_string();
    let sess_a_short = uuid::Uuid::new_v4().hyphenated().to_string();
    let sess_b_1 = uuid::Uuid::new_v4().hyphenated().to_string();

    // A：一条正常 30 分钟会话 + 一条 30 秒短会话
    {
        let repo_a = PlaySessionRepository::new(app_a.db());
        repo_a
            .insert(&sess_a_1, &game_a.game_id, "2026-12-30T10:00:00Z")
            .unwrap();
        repo_a
            .finish(&sess_a_1, "2026-12-30T10:30:00Z", PlaySessionEndReason::NormalExit)
            .unwrap();
        repo_a
            .insert(&sess_a_short, &game_a.game_id, "2026-12-30T11:00:00Z")
            .unwrap();
        repo_a
            .finish(&sess_a_short, "2026-12-30T11:00:30Z", PlaySessionEndReason::NormalExit)
            .unwrap();
    }

    // 同步：A 发布 finished 本地会话到仓库
    app_a.sync_play_sessions(&game_a.game_id, true);
    // B 同步：导入 A 的会话（短会话在统计时被过滤）
    app_b.sync_play_sessions(&game_a.game_id, true);

    let stats_b = PlaySessionRepository::new(app_b.db())
        .get_stats(&game_a.game_id)
        .unwrap();
    assert_eq!(stats_b.session_count, 1, "短会话(<60s)应被过滤，只计 1 条");
    assert_eq!(stats_b.total_seconds, 1800);

    // A 统计（含本机 + 远端导入）一致
    let stats_a = app_a.get_game_play_stats(&game_a.game_id).unwrap();
    assert_eq!(stats_a.session_count, 1);
    assert_eq!(stats_a.total_seconds, 1800);

    // 再同步一次不重复累加（SessionId 去重）
    app_b.sync_play_sessions(&game_a.game_id, true);
    let stats_b2 = PlaySessionRepository::new(app_b.db())
        .get_stats(&game_a.game_id)
        .unwrap();
    assert_eq!(stats_b2.session_count, 1);
    assert_eq!(stats_b2.total_seconds, 1800);

    // B 自己完成一条会话，A 应看到合并后的总时长
    {
        let repo_b = PlaySessionRepository::new(app_b.db());
        repo_b
            .insert(&sess_b_1, &game_b.game_id, "2026-12-30T12:00:00Z")
            .unwrap();
        repo_b
            .finish(&sess_b_1, "2026-12-30T12:20:00Z", PlaySessionEndReason::NormalExit)
            .unwrap();
    }
    app_b.sync_play_sessions(&game_b.game_id, true);
    app_a.sync_play_sessions(&game_a.game_id, true);
    let stats_a2 = PlaySessionRepository::new(app_a.db())
        .get_stats(&game_a.game_id)
        .unwrap();
    assert_eq!(stats_a2.session_count, 2);
    assert_eq!(stats_a2.total_seconds, 3000);
}

/// PlaySessionRecorder 状态机：开始 → 心跳 → 结束并回调。
#[test]
fn recorder_tracks_session_lifecycle() {
    let env = TestEnv::new("recorder-lifecycle");
    let app = env.app("dev-a", false);
    let db = app.db().clone();
    let now_val = Arc::new(Mutex::new("2026-12-30T08:00:00Z".to_owned()));
    let now_clone = now_val.clone();
    let recorder = PlaySessionRecorder::new(
        db.clone(),
        Some(Box::new(move || now_clone.lock().unwrap().clone())),
    );

    let finished: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let finished_clone = finished.clone();
    recorder.set_session_finished(Arc::new(move |game_id| {
        finished_clone.lock().unwrap().push(game_id.to_owned());
    }));

    // 第一次 tick：游戏运行 → 开新会话
    recorder.on_tick("game-x", true);
    assert!(recorder.active_count() > 0);
    assert_eq!(PlaySessionRepository::new(&db).count_running().unwrap(), 1);

    // 推进时间并再次 tick：心跳更新，不新开会话
    *now_val.lock().unwrap() = "2026-12-30T08:10:00Z".to_owned();
    recorder.on_tick("game-x", true);
    assert_eq!(PlaySessionRepository::new(&db).count_running().unwrap(), 1);
    assert_eq!(recorder.active_count(), 1);

    // 游戏退出：结束会话并回调
    *now_val.lock().unwrap() = "2026-12-30T08:25:00Z".to_owned();
    recorder.on_tick("game-x", false);
    assert_eq!(recorder.active_count(), 0);
    assert_eq!(PlaySessionRepository::new(&db).count_running().unwrap(), 0);
    assert_eq!(finished.lock().unwrap().as_slice(), &["game-x".to_owned()]);

    let sessions = PlaySessionRepository::new(&db)
        .get_recent_sessions("game-x", 10)
        .unwrap();
    assert_eq!(sessions.len(), 1);
    // julianday 浮点截断与 .NET 实现一致：1500 秒可能落为 1499。
    assert!(
        (1499..=1500).contains(&sessions[0].duration_seconds),
        "时长应约 25 分钟，实际 {}",
        sessions[0].duration_seconds
    );
    assert_eq!(sessions[0].end_reason, PlaySessionEndReason::NormalExit);
}

/// 会话导出 CSV：UTF-8 BOM + 中文表头 + 行内容。
#[test]
fn export_play_sessions_csv_has_bom_and_rows() {
    let env = TestEnv::new("session-csv");
    let app = env.app("dev-a", false);
    let save_a = env.save_dir("dev-a", "game");
    write_save(&save_a, "slot.sav", b"v1");
    let game = app
        .create_new_game("导出测,试", save_a.to_str().unwrap(), None, None)
        .unwrap();

    let csv_sess = uuid::Uuid::new_v4().hyphenated().to_string();
    let repo = PlaySessionRepository::new(app.db());
    repo.insert(&csv_sess, &game.game_id, "2026-12-30T09:00:00Z").unwrap();
    repo.finish(&csv_sess, "2026-12-30T09:40:00Z", PlaySessionEndReason::NormalExit)
        .unwrap();

    let csv_path = env.root.join("sessions.csv");
    app.export_play_sessions_csv(csv_path.to_str().unwrap()).unwrap();
    let bytes = std::fs::read(&csv_path).unwrap();
    assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF], "应以 UTF-8 BOM 开头");
    let text = String::from_utf8(bytes[3..].to_vec()).unwrap();
    assert!(text.starts_with("游戏名,GameId,会话ID,开始时间,结束时间,时长(秒),结束原因"));
    assert!(text.contains("2400"));
    // 含逗号的游戏名应被引号包裹
    assert!(text.contains("\"导出测,试\""));
}
