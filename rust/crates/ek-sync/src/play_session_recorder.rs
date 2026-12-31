// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 游戏运行会话记录器（方案 PLAYTIME-PLAN）：
//! 由进程监控每次轮询回调，按“运行 → 未运行”转换维护一条 PlaySessions 记录：
//! 开始（插入）、心跳（更新 LastSeenAt）、结束（回填 EndedAt 与时长）。
//! 启动时收尾崩溃残留会话（Interrupted），退出时收尾仍在运行的游戏（AppClosed）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ek_core::local::{PlaySessionEndReason, PlaySessionRecord};
use ek_core::time_util::now_utc;
use ek_data::db::SqliteDatabase;
use ek_data::repositories::PlaySessionRepository;
use uuid::Uuid;

/// 会话结束后的回调类型（用于发布到共享仓库）。
pub type SessionFinishedCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// 游戏运行会话记录器。
pub struct PlaySessionRecorder {
    db: Arc<SqliteDatabase>,
    now_provider: Box<dyn Fn() -> String + Send + Sync>,
    active: Mutex<HashMap<String, String>>,
    session_finished: Mutex<Option<SessionFinishedCallback>>,
}

impl PlaySessionRecorder {
    /// 使用数据库与可选时间源创建。
    pub fn new(
        db: Arc<SqliteDatabase>,
        now_provider: Option<Box<dyn Fn() -> String + Send + Sync>>,
    ) -> Self {
        Self {
            db,
            now_provider: now_provider.unwrap_or_else(|| Box::new(now_utc)),
            active: Mutex::new(HashMap::new()),
            session_finished: Mutex::new(None),
        }
    }

    /// 设置会话结束回调。
    pub fn set_session_finished(&self, callback: SessionFinishedCallback) {
        if let Ok(mut guard) = self.session_finished.lock() {
            *guard = Some(callback);
        }
    }

    /// 当前时间字符串。
    fn now(&self) -> String {
        (self.now_provider)()
    }

    /// 启动时调用：把上次崩溃遗留的进行中会话按 LastSeenAt 收尾。
    pub fn start(&self) {
        let repo = PlaySessionRepository::new(&self.db);
        if let Err(err) = repo.close_orphans() {
            tracing::error!("启动时收尾残留游戏会话失败: {err}");
        }
        if let Ok(mut active) = self.active.lock() {
            active.clear();
        }
    }

    /// 退出时调用：仍在运行的游戏会话记到当前时刻。
    pub fn stop(&self) {
        let repo = PlaySessionRepository::new(&self.db);
        if let Err(err) = repo.close_all(&self.now(), PlaySessionEndReason::AppClosed) {
            tracing::error!("退出时收尾游戏会话失败: {err}");
            return;
        }
        let games: Vec<String> = {
            match self.active.lock() {
                Ok(mut active) => {
                    let keys = active.keys().cloned().collect();
                    active.clear();
                    keys
                }
                Err(_) => return,
            }
        };
        for game_id in games {
            self.notify_session_finished(&game_id);
        }
    }

    /// 监控轮询回调：`is_running` 为本次观察到的运行状态。
    pub fn on_tick(&self, game_id: &str, is_running: bool) {
        let repo = PlaySessionRepository::new(&self.db);
        let now = self.now();

        let active_session = self
            .active
            .lock()
            .ok()
            .and_then(|map| map.get(game_id).cloned());

        if is_running {
            match active_session {
                None => {
                    let session_id = Uuid::new_v4().hyphenated().to_string();
                    if let Err(err) = repo.insert(&session_id, game_id, &now) {
                        tracing::error!("开始游戏会话失败: {err}");
                        return;
                    }
                    if let Ok(mut map) = self.active.lock() {
                        map.insert(game_id.to_owned(), session_id.clone());
                    }
                    tracing::info!("游戏 {game_id} 开始运行，会话 {session_id} 已记录。");
                }
                Some(session_id) => {
                    let _ = repo.touch_last_seen(&session_id, &now);
                }
            }
        } else if let Some(session_id) = active_session {
            if let Err(err) = repo.finish(&session_id, &now, PlaySessionEndReason::NormalExit) {
                tracing::error!("结束游戏会话失败: {err}");
                return;
            }
            if let Ok(mut map) = self.active.lock() {
                map.remove(game_id);
            }
            tracing::info!("游戏 {game_id} 已退出，会话 {session_id} 结束。");
            self.notify_session_finished(game_id);
        }
    }

    /// 当前是否有进行中会话（调试/测试用）。
    pub fn active_count(&self) -> usize {
        self.active.lock().map(|m| m.len()).unwrap_or(0)
    }

    /// 触发会话结束回调；失败只记日志，不影响会话记录本身。
    fn notify_session_finished(&self, game_id: &str) {
        let callback = self
            .session_finished
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        if let Some(callback) = callback {
            callback(game_id);
        }
    }
}

/// 将本机会话记录转换成共享仓库格式所需的字段（供 AppService 发布）。
#[derive(Debug, Clone)]
pub struct SharedSessionPublish {
    /// 游戏 ID。
    pub game_id: String,
    /// 会话 ID。
    pub session_id: String,
    /// 开始时间。
    pub started_at: String,
    /// 结束时间。
    pub ended_at: String,
    /// 结束原因。
    pub end_reason: PlaySessionEndReason,
    /// 时长秒。
    pub duration_seconds: i64,
}

impl From<PlaySessionRecord> for SharedSessionPublish {
    fn from(r: PlaySessionRecord) -> Self {
        Self {
            game_id: r.game_id,
            session_id: r.session_id,
            started_at: r.started_at,
            ended_at: r.ended_at,
            end_reason: r.end_reason,
            duration_seconds: r.duration_seconds,
        }
    }
}
