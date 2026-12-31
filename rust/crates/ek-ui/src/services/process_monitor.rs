// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 游戏进程监控（对应 .NET GameProcessMonitorService.cs）：
//! 每 5 秒轮询一次进程列表，判断各游戏是否运行；
//! 检测到退出时延迟 15 秒自动备份（留出存档落盘时间），并每次轮询回调会话记录器心跳。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ek_core::local::LocalGameConfig;
use ek_sync::process::GameProcessChecker;

use crate::services::win_process::WindowsProcessChecker;

/// 轮询间隔（对应 .NET PollInterval = 5s）。
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// 退出后自动备份延迟（对应 .NET ExitBackupDelay = 15s）。
pub const EXIT_BACKUP_DELAY: Duration = Duration::from_secs(15);

/// 进程监控回调集合。
#[derive(Clone)]
pub struct MonitorCallbacks {
    /// 游戏退出并等待延迟后触发自动备份（参数为 gameId）。
    pub on_backup: Arc<dyn Fn(&str) + Send + Sync>,
    /// 每轮轮询对每个已配置进程名的游戏回调（参数为 gameId、是否运行中）。
    pub on_session_tick: Arc<dyn Fn(&str, bool) + Send + Sync>,
    /// 运行状态变化时回调（参数为 gameId、是否运行中）。
    pub on_state_changed: Arc<dyn Fn(&str, bool) + Send + Sync>,
}

/// 监控内部跟踪的单个游戏。
#[derive(Debug, Clone)]
struct MonitoredGame {
    game_id: String,
    process_names: Vec<String>,
    executable_path: String,
    auto_backup: bool,
    was_running: bool,
}

/// 游戏进程监控器。
pub struct GameProcessMonitor {
    checker: Arc<dyn GameProcessChecker>,
    games: Arc<Mutex<HashMap<String, MonitoredGame>>>,
    callbacks: Arc<Mutex<Option<MonitorCallbacks>>>,
    stop_flag: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
    /// 每个正在计时的退出备份（gameId → 取消标记）。
    pending_exit_backups: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl GameProcessMonitor {
    /// 创建监控器（使用 Windows 真实进程检测）。
    pub fn new() -> Self {
        Self::with_checker(Arc::new(WindowsProcessChecker))
    }

    /// 使用自定义进程检测器创建（测试用）。
    pub fn with_checker(checker: Arc<dyn GameProcessChecker>) -> Self {
        Self {
            checker,
            games: Arc::new(Mutex::new(HashMap::new())),
            callbacks: Arc::new(Mutex::new(None)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            handle: Mutex::new(None),
            pending_exit_backups: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 设置回调集合。
    pub fn set_callbacks(&self, callbacks: MonitorCallbacks) {
        if let Ok(mut guard) = self.callbacks.lock() {
            *guard = Some(callbacks);
        }
    }

    /// 更新被监控的游戏列表（保留已知运行状态，对应 .NET UpdateGames）。
    pub fn update_games(&self, games: &[LocalGameConfig]) {
        if let Ok(mut map) = self.games.lock() {
            let mut next = HashMap::new();
            for game in games {
                let was_running = map
                    .get(&game.game_id)
                    .map(|g| g.was_running)
                    .unwrap_or(false);
                next.insert(
                    game.game_id.clone(),
                    MonitoredGame {
                        game_id: game.game_id.clone(),
                        process_names: game.process_names.clone(),
                        executable_path: game.executable_path.clone(),
                        auto_backup: game.auto_backup,
                        was_running,
                    },
                );
            }
            *map = next;
        }
    }

    /// 查询某游戏当前记录的运行状态。
    pub fn is_running(&self, game_id: &str) -> bool {
        self.games
            .lock()
            .ok()
            .and_then(|m| m.get(game_id).map(|g| g.was_running))
            .unwrap_or(false)
    }

    /// 立即刷新一轮运行状态（对应 .NET RefreshStatesAsync）。
    pub fn refresh_states(&self) {
        self.tick_once();
    }

    /// 启动后台轮询线程。
    pub fn start(&self) {
        if let Ok(mut guard) = self.handle.lock() {
            if guard.is_some() {
                return;
            }
            self.stop_flag.store(false, Ordering::SeqCst);

            let games = self.games.clone();
            let callbacks = self.callbacks.clone();
            let stop_flag = self.stop_flag.clone();
            let checker = self.checker.clone();
            let pending = self.pending_exit_backups.clone();

            let handle = thread::Builder::new()
                .name("everkeep-process-monitor".to_owned())
                .spawn(move || {
                    // 启动后立即跑一轮，之后再按 5 秒间隔轮询。
                    loop {
                        tick_once_with(&checker, &games, &callbacks, &pending);
                        if stop_flag.load(Ordering::SeqCst) {
                            break;
                        }
                        thread::sleep(POLL_INTERVAL);
                    }
                })
                .ok();
            *guard = handle;
        }
    }

    /// 停止后台轮询线程（等待线程退出）。
    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let handle = self.handle.lock().ok().and_then(|mut g| g.take());
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// 同步执行一轮检查（monitor 自身的 tick）。
    fn tick_once(&self) {
        tick_once_with(
            &self.checker,
            &self.games,
            &self.callbacks,
            &self.pending_exit_backups,
        );
    }
}

impl Default for GameProcessMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for GameProcessMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 单轮检查：判断运行状态、触发状态变化、会话心跳与退出延迟备份。
fn tick_once_with(
    checker: &Arc<dyn GameProcessChecker>,
    games: &Arc<Mutex<HashMap<String, MonitoredGame>>>,
    callbacks: &Arc<Mutex<Option<MonitorCallbacks>>>,
    pending: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
) {
    // 取出当前快照，避免持锁期间调用外部回调。
    let snapshot: Vec<MonitoredGame> = match games.lock() {
        Ok(map) => map.values().cloned().collect(),
        Err(_) => return,
    };

    for mut game in snapshot {
        let has_names = game.process_names.iter().any(|n| !n.trim().is_empty());
        let exe = if game.executable_path.trim().is_empty() {
            None
        } else {
            Some(game.executable_path.as_str())
        };
        let running = if has_names || exe.is_some() {
            checker.is_any_running(&game.process_names, exe)
        } else {
            false
        };

        let was_running = game.was_running;
        game.was_running = running;

        // 回写运行状态。
        if let Ok(mut map) = games.lock() {
            if let Some(slot) = map.get_mut(&game.game_id) {
                slot.was_running = running;
            }
        }

        // 会话记录器心跳（对配置了进程名的游戏始终回调）。
        if has_names {
            if let Some(cb) = callbacks.lock().ok().and_then(|g| g.as_ref().cloned()) {
                (cb.on_session_tick)(&game.game_id, running);
            }
        }

        // 状态变化。
        if was_running != running {
            if let Some(cb) = callbacks.lock().ok().and_then(|g| g.as_ref().cloned()) {
                (cb.on_state_changed)(&game.game_id, running);
            }
        }

        // 运行 → 退出：取消未到期的备份计时；若开启自动备份则延迟 15 秒执行。
        if was_running && !running {
            if let Ok(mut map) = pending.lock() {
                if let Some(flag) = map.remove(&game.game_id) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            if game.auto_backup {
                schedule_exit_backup(&game.game_id, callbacks.clone(), pending.clone());
            }
        }
        // 重新开始运行：取消尚未到期的延迟备份。
        if !was_running && running {
            if let Ok(mut map) = pending.lock() {
                if let Some(flag) = map.remove(&game.game_id) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
        }
    }
}

/// 安排退出后 15 秒的自动备份（期间若游戏重新运行则取消）。
fn schedule_exit_backup(
    game_id: &str,
    callbacks: Arc<Mutex<Option<MonitorCallbacks>>>,
    pending: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut map) = pending.lock() {
        // 同一游戏已有待执行备份时，取消旧的再挂新的。
        if let Some(old) = map.insert(game_id.to_owned(), cancel.clone()) {
            old.store(true, Ordering::SeqCst);
        }
    }
    let game_id = game_id.to_owned();
    let _ = thread::Builder::new()
        .name("everkeep-exit-backup".to_owned())
        .spawn(move || {
            let mut waited = 0u64;
            let step = 250u64;
            let total_ms = EXIT_BACKUP_DELAY.as_millis() as u64;
            while waited < total_ms {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_millis(step));
                waited += step;
            }
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            if let Ok(mut map) = pending.lock() {
                map.remove(&game_id);
            }
            if let Some(cb) = callbacks.lock().ok().and_then(|g| g.as_ref().cloned()) {
                (cb.on_backup)(&game_id);
            }
        });
}

/// 对外暴露便捷函数：按进程名/可执行文件判断是否运行（供 UI 层即时刷新用）。
#[allow(dead_code)]
pub fn is_game_running(process_names: &[String], executable_path: Option<&str>) -> bool {
    WindowsProcessChecker.is_any_running(process_names, executable_path)
}
