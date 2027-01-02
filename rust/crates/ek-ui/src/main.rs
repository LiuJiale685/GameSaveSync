// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-ui：Everkeep 桌面入口（Slint UI + 托盘 + 进程监控 + 自启 + 更新检查）。
//! 启动编排对照 .NET App.xaml.cs：档案选择 → 单实例锁 → 服务初始化 → 恢复 →
//! 挂载自检 → 会话记录 → 进程监控 → 主窗口与托盘 → 后台更新检查。

slint::include_modules!();

mod app_paths;
mod format;
mod services;
mod view_models;

use std::sync::{Arc, Mutex};

use ek_data::db::SqliteDatabase;
use ek_data::profiles::ProfileStore;
use ek_data::repositories::{AppSettingsRepository, settings_keys};
use ek_sync::app_service::AppService;
use ek_sync::play_session_recorder::PlaySessionRecorder;
use ek_sync::process::GameProcessChecker;
use ek_sync::single_instance::SingleInstanceGuard;
use slint::{CloseRequestResponse, ComponentHandle};

use crate::services::process_monitor::{GameProcessMonitor, MonitorCallbacks};
use crate::services::theme::AppTheme;
use crate::services::tray::{TrayAction, TrayCallbacks, TrayController};
use crate::services::{balloon, update};
use crate::view_models::main_vm::{self, AppInner, SharedApp, UiOutcome, UiState};
use crate::view_models::profile_selector_vm::{run_profile_selector, SelectorOutcome};

/// 以 GUI 弹窗提示（启动失败 / 单实例已有运行）。
fn show_message(title: &str, message: &str) {
    let _ = balloon::show_message_box(title, message);
}

/// 读取指定档案数据库中的主题设置，并在创建窗口前应用到 Theme 全局（避免闪烁）。
fn read_initial_theme(store: &ProfileStore, profile_id: &str) -> AppTheme {
    let db_path = store.get_profile_database_path(profile_id);
    if !db_path.is_file() {
        return AppTheme::System;
    }
    match SqliteDatabase::open(&db_path) {
        Ok(db) => {
            let settings = AppSettingsRepository::new(&db);
            let stored = settings.get(settings_keys::THEME).ok().flatten().unwrap_or_default();
            AppTheme::parse(&stored)
        }
        Err(_) => AppTheme::System,
    }
}

/// 把主题应用到当前窗口与全局 Theme。
fn apply_theme_to_window(window: &MainWindow, theme: AppTheme) {
    let dark = theme.is_dark_effective();
    window.set_dark(dark);
    window.global::<Theme>().set_dark(dark);
}

/// 诊断：直接构造一个进程检测器标记是否可用（与监控共用 WindowsProcessChecker）。
fn make_process_checker() -> Arc<dyn GameProcessChecker> {
    Arc::new(services::win_process::WindowsProcessChecker)
}

fn main() -> anyhow::Result<()> {
    // 初始化日志（stderr 简化版；业务日志由 tracing 宏发出）。
    let _ = ek_data::sqlite_self_check();

    let root = app_paths::everkeep_root();
    let store = Arc::new(ProfileStore::new(&root));

    // ---------- 档案清单 ----------
    let profile_file = match store.load(None) {
        Ok(file) => file,
        Err(err) => {
            show_message("Everkeep 启动失败", &format!("读取档案清单失败：{err}"));
            return Ok(());
        }
    };

    // 启动选择窗口前先应用上次主题，避免闪烁。
    let initial_theme = read_initial_theme(&store, &profile_file.current_profile_id);
    // 主题全局在窗口创建后再设一次，这里先保持值，创建窗口时再写入。

    // ---------- 档案选择窗口 ----------
    let recent_id = profile_file.current_profile_id.clone();
    let outcome = run_profile_selector(&store, &recent_id);
    let chosen_profile_id = match outcome {
        SelectorOutcome::Chosen(id) => id,
        SelectorOutcome::Exit => {
            return Ok(());
        }
    };

    // ---------- 记录当前档案 ----------
    if !chosen_profile_id.eq_ignore_ascii_case(&profile_file.current_profile_id) {
        if let Err(err) = store.set_current(&chosen_profile_id) {
            show_message("Everkeep 启动失败", &format!("设置当前档案失败：{err}"));
            return Ok(());
        }
    }

    // ---------- 外层重建循环（切换档案时重建服务与窗口） ----------
    let mut pending_profile = chosen_profile_id;
    loop {
        match run_application(store.clone(), &pending_profile, initial_theme) {
            Ok(UiOutcome::Exit) => return Ok(()),
            Ok(UiOutcome::SwitchProfile(next)) => {
                pending_profile = next;
                continue;
            }
            Err(err) => {
                show_message("Everkeep 启动失败", &format!("启动失败：{err}"));
                return Ok(());
            }
        }
    }
}

/// 构建并运行一次主窗口会话；返回退出原因（退出或切换档案）。
fn run_application(
    store: Arc<ProfileStore>,
    profile_id: &str,
    fallback_theme: AppTheme,
) -> anyhow::Result<UiOutcome, String> {
    // ---------- 当前档案上下文 ----------
    store.load(None).map_err(|e| format!("读取档案清单失败：{e}"))?;
    let context = store
        .get_current_context()
        .map_err(|e| format!("读取当前档案上下文失败：{e}"))?;
    let context_for_sessions = context.clone();

    // ---------- 打开该档案数据库 ----------
    let db_path = store.get_profile_database_path(profile_id);
    let db = Arc::new(
        SqliteDatabase::open(&db_path).map_err(|e| format!("打开档案数据库失败：{e}"))?,
    );

    // ---------- 单实例检查（仓库路径 + 档案） ----------
    let repo_path_for_lock = store
        .current()
        .map(|f| f.repo_path.clone())
        .unwrap_or_default();
    let guard = SingleInstanceGuard::try_acquire(&repo_path_for_lock, profile_id).map_err(|msg| {
        show_message("Everkeep 已在运行", &msg);
        "已有实例正在运行。".to_owned()
    })?;

    // ---------- 创建 AppService ----------
    let process_checker = make_process_checker();
    let mut service = AppService::new(db.clone(), context, Some((*store).clone()), process_checker, None);

    // 仓库路径来自机器级配置
    let repo_path_opt = store.current().map(|f| f.repo_path.clone()).filter(|p| !p.is_empty());
    if let Err(err) = service.initialize(repo_path_opt.as_deref()) {
        show_message("Everkeep 启动失败", &format!("初始化服务失败：{err}"));
        return Ok(UiOutcome::Exit);
    }

    // 会话同步专用服务：同样绑定仓库，供会话结束回调在后台线程独立使用，
    // 避免与主服务（UI 线程持锁调用 refresh_states）争用同一把锁导致死锁。
    let session_service = {
        let mut svc = AppService::new(
            db.clone(),
            context_for_sessions,
            Some((*store).clone()),
            Arc::new(ek_sync::process::NoopProcessChecker),
            None,
        );
        match svc.initialize(repo_path_opt.as_deref()) {
            Ok(()) => Some(Arc::new(Mutex::new(svc))),
            Err(err) => {
                tracing::warn!("会话同步服务初始化失败（会话将不会发布）：{err}");
                None
            }
        }
    };
    if let Err(err) = service.recover_pending_restores() {
        tracing::warn!("恢复未完成恢复事务失败：{err}");
    }
    if let Err(err) = service.recover_pending_tasks() {
        tracing::warn!("恢复未完成任务失败：{err}");
    }

    // ---------- 档案挂载自检 ----------
    match service.initialize_profile_mounts() {
        Ok(result) => {
            if !result.needs_take_over.is_empty() {
                let detail = result
                    .needs_take_over
                    .iter()
                    .map(|p| format!("  • {p}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let prompt = format!(
                    "以下存档目录尚未受 Everkeep 管理：\n{detail}\n\n接管会把现有存档移动进当前档案的独立目录，并在原路径建立链接（只移动这一次）。\n\n现在接管吗？"
                );
                if balloon::confirm_message_box("接管存档目录", &prompt) {
                    match service.take_over_profile_mounts(&result.needs_take_over) {
                        Ok(errors) if !errors.is_empty() => {
                            show_message(
                                "部分目录接管失败",
                                &format!("部分目录接管失败：\n{}", errors.join("\n")),
                            );
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::error!("接管存档目录失败：{err}");
                        }
                    }
                }
            }
        }
        Err(err) => {
            tracing::error!("档案挂载自检失败（已跳过）：{err}");
        }
    }

    // ---------- 会话记录器 ----------
    let recorder: Arc<PlaySessionRecorder> = service.attach_play_session_recorder();
    let shared_for_finish = Arc::new(Mutex::new(()));
    drop(shared_for_finish);
    recorder.start();

    // ---------- 构建主窗口 ----------
    let window = MainWindow::new().map_err(|e| format!("创建主窗口失败：{e}"))?;

    // 主题：优先从该档案数据库读取
    let theme = read_initial_theme(&store, profile_id);
    let _ = fallback_theme;
    apply_theme_to_window(&window, theme);

    // ---------- 共享上下文 ----------
    let mut state = UiState::default();
    state.selected_game_id = None;
    let shared: SharedApp = Arc::new(Mutex::new(AppInner {
        service,
        monitor: Arc::new(GameProcessMonitor::new()),
        recorder: recorder.clone(),
        guard: Some(guard),
        ui: window.as_weak(),
        state,
    }));

    // ---------- 会话结束回调：经已绑定仓库的会话服务发布到仓库 ----------
    // 回调在监控/记录器线程触发；不持有主服务锁，避免与 UI 线程互锁。
    if let Some(session_service) = session_service {
        let shared_ui = shared.clone();
        recorder.set_session_finished(Arc::new(move |game_id: &str| {
            if let Ok(service) = session_service.lock() {
                service.sync_play_sessions(game_id, true);
            }
            // 切回 UI 线程刷新（统计/状态提示可能变化）。
            let shared_inner = shared_ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Ok(mut app) = shared_inner.lock() {
                    if let Some(ui) = app.ui.upgrade() {
                        main_vm::apply_ui(&ui, &mut app);
                    }
                }
            });
        }));
    }

    // ---------- 进程监控回调 ----------
    {
        let shared_cb = shared.clone();
        let callbacks = MonitorCallbacks {
            on_backup: Arc::new(move |game_id: &str| {
                // 后台线程触发：加锁执行备份并切回 UI 线程刷新
                let shared_inner = shared_cb.clone();
                let game_id = game_id.to_owned();
                if let Ok(mut app) = shared_inner.lock() {
                    match app.service.backup_now(&game_id, "游戏退出自动备份") {
                        Ok(commit) => {
                            app.state.status_message =
                                format!("游戏退出自动备份完成：{}", format::short_id(&commit.commit_id, 8));
                        }
                        Err(err) => {
                            app.state.status_message = format!("自动备份失败：{err}");
                        }
                    }
                }
                // 切回 UI 线程刷新界面，避免后台线程直接操作 Slint 组件。
                let shared_ui = shared_cb.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut app) = shared_ui.lock() {
                        if let Some(ui) = app.ui.upgrade() {
                            main_vm::apply_ui(&ui, &mut app);
                        }
                    }
                });
            }),
            on_session_tick: {
                let rec = recorder.clone();
                Arc::new(move |game_id: &str, running: bool| {
                    rec.on_tick(game_id, running);
                })
            },
            on_state_changed: {
                let shared_state = shared.clone();
                Arc::new(move |game_id: &str, _running: bool| {
                    let shared_inner = shared_state.clone();
                    let game_id = game_id.to_owned();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Ok(mut app) = shared_inner.lock() {
                            app.monitor.refresh_states();
                            if let Some(ui) = app.ui.upgrade() {
                                main_vm::apply_ui(&ui, &mut app);
                            }
                        }
                        let _ = game_id;
                    });
                })
            },
        };
        let app = shared.lock().unwrap();
        app.monitor.set_callbacks(callbacks);
        if let Ok(games) = app.service.list_games_with_save_path() {
            app.monitor.update_games(&games);
        }
    }

    // ---------- 绑定主窗口回调 ----------
    main_vm::bind(&window, shared.clone());

    // ---------- 托盘 ----------
    let window_for_tray = window.as_weak();
    let window_for_tray_action = window_for_tray.clone();
    let shared_for_tray = shared.clone();
    let tray_callbacks = TrayCallbacks {
        on_left_click: Arc::new(move || {
            let weak = window_for_tray.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    let _ = ui.show();
                    ui.window().set_minimized(false);
                    ui.window().request_redraw();
                }
            });
        }),
        on_action: Arc::new(move |action: TrayAction| match action {
            TrayAction::ShowMain => {
                let weak = window_for_tray_action.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        let _ = ui.show();
                        ui.window().set_minimized(false);
                        ui.window().request_redraw();
                    }
                });
            }
            TrayAction::SyncNow => {
                let shared_tray = Arc::clone(&shared_for_tray);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut app) = shared_tray.lock() {
                        let games = app.service.list_games().unwrap_or_default();
                        for game in &games {
                            if let Ok(report) = app.service.scan_game(&game.game_id) {
                                if let Some(candidate) = report.auto_apply_candidate.as_ref() {
                                    if !app.monitor.is_running(&game.game_id) {
                                        let _ = app.service.apply_remote_version(
                                            &game.game_id,
                                            &candidate.commit_id,
                                        );
                                    }
                                }
                            }
                        }
                        app.state.status_message = "已执行托盘“立即同步”。".to_owned();
                        if let Some(ui) = app.ui.upgrade() {
                            main_vm::apply_ui(&ui, &mut app);
                        }
                    }
                });
            }
            TrayAction::Exit => {
                let shared_tray = shared_for_tray.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut app) = shared_tray.lock() {
                        app.state.outcome = Some(UiOutcome::Exit);
                        if let Some(ui) = app.ui.upgrade() {
                            let _ = ui.hide();
                        }
                        slint::quit_event_loop().ok();
                    }
                });
            }
        }),
    };
    let tray = match TrayController::create(tray_callbacks) {
        Ok(t) => Some(t),
        Err(err) => {
            tracing::warn!("创建托盘失败（继续运行）：{err}");
            None
        }
    };

    // ---------- 关闭窗口默认隐藏到托盘 ----------
    {
        let weak = window.as_weak();
        window.window().on_close_requested(move || {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
            CloseRequestResponse::HideWindow
        });
    }
    // 兼容 Slint 侧 window-hidden 回调（若界面触发）
    {
        let weak = window.as_weak();
        window.on_window_hidden(move || {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
        });
    }

    // ---------- 后台更新检查（提醒式） ----------
    {
        let db_for_update = db.clone();
        let tray_for_update: Option<TrayController> = None;
        drop(tray_for_update);
        let weak_ui = window.as_weak();
        let _ = weak_ui;
        std::thread::spawn(move || {
            let result = update::check_for_update(&db_for_update, false);
            if result.has_update() {
                let message = format!(
                    "Everkeep v{} 已发布，点击查看。",
                    result.latest_display()
                );
                let _ = slint::invoke_from_event_loop(move || {
                    balloon::show_balloon("发现新版本", &message);
                });
            }
        });
    }

    // ---------- 启动监控 ----------
    {
        let app = shared.lock().unwrap();
        app.monitor.start();
    }

    // ---------- 显示窗口并运行事件循环 ----------
    window.run().map_err(|e| format!("运行主窗口失败：{e}"))?;

    // ---------- 退出收尾 ----------
    // 先在锁内取出共享句柄与结果，释放锁后再停止后台线程，
    // 避免后台回调等待锁时与 join 形成死锁。
    let (monitor, recorder, outcome, guard) = {
        let mut app = shared.lock().unwrap();
        let outcome = app.state.outcome.clone().unwrap_or(UiOutcome::Exit);
        let guard = app.guard.take();
        (app.monitor.clone(), app.recorder.clone(), outcome, guard)
    };
    monitor.stop();
    recorder.stop();
    drop(guard);
    drop(tray);
    Ok(outcome)
}
