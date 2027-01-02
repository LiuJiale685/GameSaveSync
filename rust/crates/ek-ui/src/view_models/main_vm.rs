// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 主窗口视图模型：四个页签（游戏库 / 版本历史 / 同步状态 / 设置）+ 内嵌对话框。
//! 全部状态在 `AppInner` / `UiState` 中，Slint 仅负责渲染与回调转发。

use std::sync::{Arc, Mutex};

use ek_core::local::{
    ConflictRecord, ConflictResolution, LocalGameConfig, PlaySessionEndReason, ProfileRecord,
};
use ek_core::models::{CommitInfo, Manifest};
use ek_data::repositories::{AppSettingsRepository, settings_keys};
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::services::dialogs;
use crate::services::process_monitor::GameProcessMonitor;
use crate::services::theme::AppTheme;
use crate::services::{update, win_process};
use crate::{ConflictRowData, GameRowData, MainWindow, ManifestFileData, ProfileListRowData, SessionRowData, VersionRowData};

/// 主窗口退出事件循环后的去向。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiOutcome {
    /// 真正退出程序。
    Exit,
    /// 切换到另一个档案：重建窗口与服务。
    SwitchProfile(String),
}

/// 游戏库 / 版本 / 同步 / 设置共享的可变状态。
pub struct UiState {
    /// 当前选中的游戏（游戏库页）。
    pub selected_game_id: Option<String>,
    /// 是否显示已隐藏的游戏。
    pub show_hidden: bool,
    /// 版本历史页当前所选游戏。
    pub version_game_id: Option<String>,
    /// 同步页当前所选游戏。
    pub sync_game_id: Option<String>,
    /// 同步报告缓存（最近一次扫描结果）。
    pub sync_report: Option<ek_sync::sync_engine::GameSyncReport>,
    /// 主窗口状态提示。
    pub status_message: String,
    /// 退出事件的去向（由 window-exit / 档案切换设置）。
    pub outcome: Option<UiOutcome>,
    /// 待确认的仓库迁移目标目录。
    pub migration_target: Option<String>,
    /// 待确认/执行的档案切换目标。
    pub switch_target: Option<String>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            selected_game_id: None,
            show_hidden: false,
            version_game_id: None,
            sync_game_id: None,
            sync_report: None,
            status_message: String::new(),
            outcome: None,
            migration_target: None,
            switch_target: None,
        }
    }
}

/// 回调共享的全局上下文。
pub struct AppInner {
    pub service: ek_sync::app_service::AppService,
    pub monitor: Arc<GameProcessMonitor>,
    pub recorder: Arc<ek_sync::play_session_recorder::PlaySessionRecorder>,
    pub guard: Option<ek_sync::single_instance::SingleInstanceGuard>,
    pub ui: slint::Weak<MainWindow>,
    pub state: UiState,
}

/// 全局共享句柄类型。
pub type SharedApp = Arc<Mutex<AppInner>>;

/// 首字符（大写）。
fn initial_of(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned())
}

/// 把空格/逗号分隔的进程名文本解析为列表。
fn parse_process_names(text: &str) -> Option<Vec<String>> {
    let names: Vec<String> = text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_owned())
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names)
    }
}

/// 是否有效存档路径。
fn has_save_path(config: &LocalGameConfig) -> bool {
    !config.save_path.trim().is_empty()
}

/// 计算“游戏库”的显示行。
fn build_game_rows(app: &AppInner, show_hidden: bool) -> Vec<GameRowData> {
    let games = app.service.list_games().unwrap_or_default();
    let mut rows = Vec::new();
    for game in games {
        if game.is_hidden && !show_hidden {
            continue;
        }
        let is_running = app.monitor.is_running(&game.game_id);
        let has_path = has_save_path(&game);
        let process_names_text = if game.process_names.is_empty() {
            "（未配置）".to_owned()
        } else {
            game.process_names.join(", ")
        };
        let can_launch = !game.executable_path.trim().is_empty();
        let exe_text = if can_launch {
            game.executable_path.clone()
        } else {
            "（未配置）".to_owned()
        };
        let can_stop = is_running && !game.process_names.is_empty();
        let can_toggle_launch = if is_running { can_stop } else { can_launch };
        let stats = app.service.get_game_play_stats(&game.game_id).ok();
        let (playtime_text, first_played, last_played) = match stats {
            Some(s) if s.has_data() => (
                format!(
                    "{} · {} 次",
                    crate::format::format_duration(s.total_seconds),
                    s.session_count
                ),
                s.first_played_at
                    .as_deref()
                    .map(crate::format::format_utc_timestamp)
                    .unwrap_or_else(|| "—".to_owned()),
                s.last_played_at
                    .as_deref()
                    .map(crate::format::format_utc_timestamp)
                    .unwrap_or_else(|| "—".to_owned()),
            ),
            _ => ("—".to_owned(), "—".to_owned(), "—".to_owned()),
        };
        let save_path_display = if has_path {
            game.save_path.clone()
        } else {
            "（未设置，点击下方“编辑…”补充存档目录）".to_owned()
        };
        rows.push(GameRowData {
            game_id: game.game_id.clone().into(),
            name: game.name.clone().into(),
            initial: initial_of(&game.name).into(),
            save_path: game.save_path.clone().into(),
            save_path_display: save_path_display.into(),
            process_names_text: process_names_text.clone().into(),
            executable_path_text: exe_text.clone().into(),
            playtime_text: playtime_text.into(),
            first_played_text: first_played.into(),
            last_played_text: last_played.into(),
            short_game_id: crate::format::short_id(&game.game_id, 8).into(),
            is_running,
            is_hidden: game.is_hidden,
            has_no_save_path: !has_path,
            status_text: if is_running { "运行中" } else { "已停止" }.into(),
            launch_action_text: if is_running { "停止" } else { "启动" }.into(),
            launch_icon_text: if is_running { "停止" } else { "启动" }.into(),
            can_toggle_launch,
            can_delete: !is_running,
            hide_action_text: if game.is_hidden { "取消隐藏" } else { "隐藏" }.into(),
            detail_text: format!(
                "{}\n存档目录：{}\n进程名：{}\n游戏程序：{}\nGameId：{}",
                game.name,
                if has_path {
                    game.save_path.clone()
                } else {
                    "（未设置，请在“编辑”中填写）".to_owned()
                },
                process_names_text,
                exe_text,
                game.game_id
            )
            .into(),
            can_launch,
            can_stop,
        });
    }
    rows
}

/// 把游戏会话记录转为行。
fn build_session_rows(app: &AppInner, game_id: &str) -> Vec<SessionRowData> {
    let records = app
        .service
        .get_recent_play_sessions(game_id, 20)
        .unwrap_or_default();
    records
        .iter()
        .map(|r| SessionRowData {
            start_display: crate::format::format_utc_timestamp(&r.started_at).into(),
            end_display: crate::format::format_utc_timestamp(&r.ended_at).into(),
            duration_display: crate::format::format_duration(r.duration_seconds).into(),
            reason_display: match r.end_reason {
                PlaySessionEndReason::NormalExit => "正常退出",
                PlaySessionEndReason::AppClosed => "程序关闭时仍在运行",
                PlaySessionEndReason::Interrupted => "中断（异常结束）",
                _ => "—",
            }
            .into(),
        })
        .collect()
}

/// 版本历史页数据。
fn build_version_rows(app: &AppInner, game_id: &str) -> Vec<VersionRowData> {
    let versions = app.service.list_versions(game_id).unwrap_or_default();
    versions
        .iter()
        .map(|c: &CommitInfo| VersionRowData {
            commit_id: c.commit_id.clone().into(),
            short_id: crate::format::short_id(&c.commit_id, 8).into(),
            time_display: crate::format::format_utc_timestamp(&c.created_at_utc).into(),
            device_display: crate::format::short_id(&c.device_id, 8).into(),
            message: c.message.clone().unwrap_or_default().into(),
            parent_count_text: c.parent_ids.len().to_string().into(),
        })
        .collect()
}

/// 冲突列表行。
fn build_conflict_rows(app: &AppInner) -> Vec<ConflictRowData> {
    let conflicts = app.service.list_conflicts().unwrap_or_default();
    conflicts
        .iter()
        .map(|c: &ConflictRecord| ConflictRowData {
            conflict_id: c.conflict_id.clone().into(),
            game_display: crate::format::short_id(&c.game_id, 8).into(),
            created_display: crate::format::format_utc_timestamp(&c.created_at).into(),
            local_commit_display: c
                .local_commit_id
                .as_deref()
                .map(|id| crate::format::short_id(id, 8))
                .unwrap_or_else(|| "—".to_owned())
                .into(),
            remote_commits_display: if c.remote_commit_ids.is_empty() {
                "—".to_owned()
            } else {
                c.remote_commit_ids
                    .iter()
                    .map(|id| crate::format::short_id(id, 8))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
            .into(),
        })
        .collect()
}

/// 档案列表行。
fn build_profile_rows(app: &AppInner) -> Vec<ProfileListRowData> {
    let current_id = app
        .service
        .profile_store()
        .and_then(|s| s.get_current_profile())
        .map(|p| p.profile_id)
        .unwrap_or_else(|| app.service.profile().profile_id.clone());
    let profiles: Vec<ProfileRecord> = app
        .service
        .profile_store()
        .and_then(|s| s.current())
        .map(|f| f.profiles)
        .unwrap_or_default();
    profiles
        .iter()
        .map(|p| {
            let has_avatar = !p.avatar_path.trim().is_empty() && std::path::Path::new(&p.avatar_path).is_file();
            ProfileListRowData {
                profile_id: p.profile_id.clone().into(),
                display_name: p.display_name.clone().into(),
                initial: initial_of(&p.display_name).into(),
                has_avatar,
                avatar_image: if has_avatar {
                    Image::load_from_path(std::path::Path::new(&p.avatar_path)).unwrap_or_default()
                } else {
                    Image::default()
                },
                is_current: p.profile_id.eq_ignore_ascii_case(&current_id),
            }
        })
        .collect()
}

/// 将 `UiState` 与数据库/服务状态写回 MainWindow 属性。
pub fn apply_ui(ui: &MainWindow, app: &mut AppInner) {
    // ---- 游戏库 ----
    let rows = build_game_rows(app, app.state.show_hidden);
    // selected index: if selected_game_id is set, find index in visible rows.
    let mut selected_index: i32 = -1;
    if let Some(sel) = &app.state.selected_game_id {
        if let Some(pos) = rows.iter().position(|r| r.game_id.as_str() == sel.as_str()) {
            selected_index = pos as i32;
        } else if let Some(first) = rows.first() {
            app.state.selected_game_id = Some(first.game_id.to_string());
            selected_index = 0;
        } else {
            app.state.selected_game_id = None;
        }
    } else if let Some(first) = rows.first() {
        app.state.selected_game_id = Some(first.game_id.to_string());
        selected_index = 0;
    }
    let selected_row = selected_index >= 0 && (selected_index as usize) < rows.len();
    let selected_game = if selected_row {
        rows[selected_index as usize].clone()
    } else {
        GameRowData {
            game_id: "".into(),
            name: "".into(),
            initial: "?".into(),
            save_path: "".into(),
            save_path_display: "".into(),
            process_names_text: "".into(),
            executable_path_text: "".into(),
            playtime_text: "".into(),
            first_played_text: "".into(),
            last_played_text: "".into(),
            short_game_id: "".into(),
            is_running: false,
            is_hidden: false,
            has_no_save_path: true,
            status_text: "".into(),
            launch_action_text: "启动".into(),
            launch_icon_text: "".into(),
            can_toggle_launch: false,
            can_delete: false,
            hide_action_text: "隐藏".into(),
            detail_text: "".into(),
            can_launch: false,
            can_stop: false,
        }
    };
    let sessions: Vec<SessionRowData> = if let Some(sel) = &app.state.selected_game_id {
        build_session_rows(app, sel)
    } else {
        Vec::new()
    };
    ui.set_games(ModelRc::new(VecModel::from(rows)));
    ui.set_selected_game_index(selected_index);
    ui.set_has_selected_game(selected_row);
    ui.set_selected_game(selected_game);
    ui.set_recent_sessions(ModelRc::new(VecModel::from(sessions)));
    ui.set_selected_sessions_hint(
        if app.state.selected_game_id.is_some() {
            "最近游玩记录".into()
        } else {
            "未选中游戏".into()
        },
    );
    ui.set_status_message(app.state.status_message.clone().into());
    ui.set_show_hidden(app.state.show_hidden);

    // ---- 版本历史 ----
    let games = app.service.list_games().unwrap_or_default();
    let version_labels: Vec<SharedString> = games.iter().map(|g| SharedString::from(g.name.clone())).collect();
    ui.set_version_game_labels(ModelRc::new(VecModel::from(version_labels.clone())));
    let version_index = app
        .state
        .version_game_id
        .as_ref()
        .and_then(|id| games.iter().position(|g| &g.game_id == id))
        .map(|i| i as i32)
        .unwrap_or_else(|| {
            if version_labels.is_empty() {
                0
            } else if app.state.version_game_id.is_none() {
                app.state.version_game_id = Some(games[0].game_id.clone());
                0
            } else {
                0
            }
        });
    if app.state.version_game_id.is_none() && !games.is_empty() {
        app.state.version_game_id = Some(games[0].game_id.clone());
    }
    ui.set_selected_version_game_index(version_index);
    let version_rows = app
        .state
        .version_game_id
        .as_ref()
        .map(|id| build_version_rows(app, id))
        .unwrap_or_default();
    let selected_version = ui.get_selected_version_index();
    let selected_version = if selected_version >= 0 && (selected_version as usize) < version_rows.len() {
        selected_version
    } else if version_rows.is_empty() {
        -1
    } else {
        0
    };
    ui.set_selected_version_index(selected_version);
    ui.set_versions(ModelRc::new(VecModel::from(version_rows)));

    // ---- 同步状态 ----
    let sync_labels: Vec<SharedString> = games.iter().map(|g| SharedString::from(g.name.clone())).collect();
    ui.set_sync_game_labels(ModelRc::new(VecModel::from(sync_labels.clone())));
    if app.state.sync_game_id.is_none() && !games.is_empty() {
        app.state.sync_game_id = Some(games[0].game_id.clone());
    }
    let sync_index = app
        .state
        .sync_game_id
        .as_ref()
        .and_then(|id| games.iter().position(|g| &g.game_id == id))
        .map(|i| i as i32)
        .unwrap_or(0);
    ui.set_selected_sync_game_index(sync_index);
    let conflicts = build_conflict_rows(app);
    ui.set_has_conflicts(!conflicts.is_empty());
    ui.set_conflict_summary(
        if conflicts.is_empty() {
            "当前没有未处理的冲突。".into()
        } else {
            format!("共 {} 个冲突待处理。", conflicts.len()).into()
        },
    );
    ui.set_conflicts(ModelRc::new(VecModel::from(conflicts)));

    // ---- 设置 ----
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    let repo_bound = app.service.is_repository_bound();
    ui.set_repo_bound(repo_bound);
    let bound_repo = app.service.repo_path().unwrap_or("").to_owned();
    ui.set_bound_repo_path(if bound_repo.is_empty() {
        "（未绑定）".into()
    } else {
        bound_repo.clone().into()
    });
    if ui.get_repo_path_input().is_empty() && !bound_repo.is_empty() {
        ui.set_repo_path_input(bound_repo.into());
    }
    if let Ok(dev) = app.service.device() {
        ui.set_device_id_short(crate::format::short_id(&dev.device_id, 8).into());
        ui.set_device_name(dev.device_name.clone().into());
        ui.set_device_created_at(crate::format::format_utc_timestamp(&dev.created_at).into());
    }
    if let Ok((count, size)) = app.service.get_repo_stats() {
        ui.set_object_count_display(count.to_string().into());
        ui.set_total_size_display(crate::format::format_bytes(size).into());
    }
    ui.set_auto_start_enabled(crate::services::autostart::is_enabled());
    ui.set_theme_option_labels(ModelRc::new(VecModel::from(vec![
        SharedString::from("跟随系统"),
        SharedString::from("浅色"),
        SharedString::from("深色"),
    ])));
    let theme = read_theme(&app.service);
    ui.set_selected_theme_index(theme.as_i32());
    ui.set_dark(theme.is_dark_effective());
    if let Some(ui) = app.ui.upgrade() {
        let _ = ui;
    }
    ui.global::<crate::Theme>().set_dark(theme.is_dark_effective());
    ui.set_update_status(update_status_text(&app.service).into());

    // 档案
    let profile_rows = build_profile_rows(app);
    ui.set_profiles(ModelRc::new(VecModel::from(profile_rows)));

    let current_profile = app.service.profile_store().and_then(|s| s.get_current_profile());
    if let Some(p) = current_profile {
        ui.set_current_profile_name(p.display_name.clone().into());
        ui.set_current_profile_display(format!("{} · {}", p.display_name, crate::format::short_id(&p.profile_id, 8)).into());
        let has_avatar = !p.avatar_path.trim().is_empty() && std::path::Path::new(&p.avatar_path).is_file();
        ui.set_current_profile_has_avatar(has_avatar);
        ui.set_current_profile_avatar_image(if has_avatar {
            Image::load_from_path(std::path::Path::new(&p.avatar_path)).unwrap_or_default()
        } else {
            Image::default()
        });
        ui.set_current_profile_initial(initial_of(&p.display_name).into());
    } else {
        let fallback = app.service.profile();
        ui.set_current_profile_name(fallback.display_name.clone().into());
    }
}

/// 读取当前主题设置。
fn read_theme(service: &ek_sync::app_service::AppService) -> AppTheme {
    let settings = AppSettingsRepository::new(service.db());
    let stored = settings.get(settings_keys::THEME).ok().flatten().unwrap_or_default();
    AppTheme::parse(&stored)
}

/// 更新状态文本。
fn update_status_text(service: &ek_sync::app_service::AppService) -> String {
    let settings = AppSettingsRepository::new(service.db());
    let latest = settings
        .get(settings_keys::UPDATE_LATEST_VERSION)
        .ok()
        .flatten()
        .unwrap_or_default();
    if latest.is_empty() {
        "尚未检查。".to_owned()
    } else {
        format!("最近检查到最新版本：{}", latest)
    }
}

/// 设置全局主题并持久化。
fn apply_theme(app: &mut AppInner, theme: AppTheme) {
    let settings = AppSettingsRepository::new(app.service.db());
    let _ = settings.set(settings_keys::THEME, theme.as_str());
    if let Some(ui) = app.ui.upgrade() {
        ui.set_dark(theme.is_dark_effective());
        ui.global::<crate::Theme>().set_dark(theme.is_dark_effective());
    }
}

/// 刷新游戏列表（并让监控更新配置）。
fn refresh_games(app: &mut AppInner) {
    let games = app.service.list_games_with_save_path().unwrap_or_default();
    app.monitor.update_games(&games);
    app.monitor.refresh_states();
    if let Some(ui) = app.ui.upgrade() {
        apply_ui(&ui, app);
    }
}

/// 用于 `resolve_conflict` 调用的辅助：按需选择远程 commit。
fn remote_commit_for(service: &ek_sync::app_service::AppService, conflict_id: &str) -> Option<String> {
    let conflicts = service.list_conflicts().ok()?;
    let conflict = conflicts.iter().find(|c| c.conflict_id == conflict_id)?;
    conflict.remote_commit_ids.first().cloned()
}

/// 绑定主窗口的全部回调。
pub fn bind(ui: &MainWindow, shared: SharedApp) {
    let weak = ui.as_weak();

    // 把弱引用回填进 AppInner，供后续 UI 更新使用。
    {
        let mut guard = shared.lock().unwrap();
        guard.ui = weak.clone();
        apply_ui(ui, &mut guard);
    }

    macro_rules! app_lock {
        ($shared:expr) => {
            $shared.lock().unwrap()
        };
    }

    // 页签切换
    {
        let shared = shared.clone();
        ui.on_tab_changed(move |tab| {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                ui.set_current_tab(tab);
                match tab {
                    1 => {
                        app.state.version_game_id = app
                            .state
                            .version_game_id
                            .clone()
                            .or_else(|| app.state.selected_game_id.clone());
                    }
                    2 => {
                        app.state.sync_game_id = app
                            .state
                            .sync_game_id
                            .clone()
                            .or_else(|| app.state.selected_game_id.clone());
                    }
                    _ => {}
                }
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 刷新游戏列表
    {
        let shared = shared.clone();
        ui.on_refresh_games(move || {
            let mut app = app_lock!(shared);
            refresh_games(&mut app);
        });
    }

    // 添加游戏（打开对话框）
    {
        let shared = shared.clone();
        ui.on_add_game(move || {
            let app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                ui.set_add_game_open(true);
                ui.set_add_game_title("添加游戏".into());
                ui.set_add_game_mode_text("新建共享游戏".into());
                ui.set_add_game_bind_from_repo(false);
                ui.set_add_game_editing(false);
                ui.set_add_game_is_running(false);
                ui.set_add_game_name("".into());
                ui.set_add_game_save_path("".into());
                ui.set_add_game_process_names("".into());
                ui.set_add_game_exe_path("".into());
                ui.set_add_game_error("".into());
                ui.set_add_game_name_enabled(true);
                ui.set_add_game_path_enabled(true);
                ui.set_add_game_process_enabled(true);
                ui.set_add_game_exe_enabled(true);
                ui.set_add_game_shared_index(0);
                ui.set_repo_game_labels(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
            }
        });
    }

    // 从仓库绑定
    {
        let shared = shared.clone();
        ui.on_bind_from_repo(move || {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                let repo_games = app.service.list_repo_games().unwrap_or_default();
                if repo_games.is_empty() {
                    app.state.status_message =
                        "仓库中暂无共享游戏。可先在本机“添加游戏”创建，之后其他设备即可绑定。".to_owned();
                    apply_ui(&ui, &mut app);
                    return;
                }
                ui.set_add_game_open(true);
                ui.set_add_game_title("从仓库绑定游戏".into());
                ui.set_add_game_mode_text("选择仓库中的共享游戏".into());
                ui.set_add_game_bind_from_repo(true);
                ui.set_add_game_editing(false);
                ui.set_add_game_is_running(false);
                ui.set_add_game_error("".into());
                ui.set_add_game_name(repo_games[0].name.clone().into());
                ui.set_add_game_save_path("".into());
                ui.set_add_game_process_names("".into());
                ui.set_add_game_exe_path("".into());
                let labels: Vec<SharedString> = repo_games
                    .iter()
                    .map(|g| SharedString::from(format!("{} ({})", g.name, g.game_id)))
                    .collect();
                ui.set_repo_game_labels(ModelRc::new(VecModel::from(labels)));
                ui.set_add_game_shared_index(0);
                ui.set_add_game_name_enabled(false);
                ui.set_add_game_path_enabled(true);
                ui.set_add_game_process_enabled(true);
                ui.set_add_game_exe_enabled(true);
            }
        });
    }

    // 导出时长
    {
        let shared = shared.clone();
        ui.on_export_playtime(move || {
            let mut app = app_lock!(shared);
            let Some(game_id) = app.state.selected_game_id.clone() else {
                app.state.status_message = "请先选择一个游戏。".to_owned();
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            };
            let target_dir = dialogs::pick_folder("选择导出文件夹");
            let Some(dir) = target_dir else { return };
            let file_name = format!("everkeep-playtime-{}.csv", crate::format::short_id(&game_id, 8));
            let path = dir.join(file_name);
            match app.service.export_play_sessions_csv(&path.to_string_lossy()) {
                Ok(written) => app.state.status_message = format!("已导出：{written}"),
                Err(err) => app.state.status_message = format!("导出失败：{err}"),
            }
            if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
        });
    }

    // 选择游戏
    {
        let shared = shared.clone();
        ui.on_game_selected(move |idx| {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                let rows = build_game_rows(&app, app.state.show_hidden);
                if idx >= 0 && (idx as usize) < rows.len() {
                    app.state.selected_game_id = Some(rows[idx as usize].game_id.to_string());
                }
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 显示/隐藏已隐藏
    {
        let shared = shared.clone();
        ui.on_show_hidden_changed(move |show| {
            let mut app = app_lock!(shared);
            app.state.show_hidden = show;
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 启动/停止游戏
    {
        let shared = shared.clone();
        ui.on_toggle_launch(move || {
            let mut app = app_lock!(shared);
            let Some(game_id) = app.state.selected_game_id.clone() else { return };
            let games = app.service.list_games().unwrap_or_default();
            let Some(game) = games.iter().find(|g| g.game_id == game_id) else { return };
            let is_running = app.monitor.is_running(&game_id);
            if is_running {
                let stopped = win_process::stop_game_processes(&game.process_names, Some(&game.executable_path));
                app.state.status_message = if stopped > 0 {
                    format!("已停止游戏进程（{} 个）。", stopped)
                } else {
                    "未能停止游戏进程。".to_owned()
                };
                app.monitor.refresh_states();
            } else if game.executable_path.trim().is_empty() {
                app.state.status_message = "未配置游戏可执行文件，无法启动。".to_owned();
            } else {
                match win_process::launch_game(&game.executable_path) {
                    Ok(()) => app.state.status_message = "已启动游戏。".to_owned(),
                    Err(err) => app.state.status_message = format!("启动游戏失败：{err}"),
                }
                app.monitor.refresh_states();
            }
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 编辑游戏
    {
        let shared = shared.clone();
        ui.on_edit_game(move || {
            let app = app_lock!(shared);
            let Some(game_id) = app.state.selected_game_id.clone() else { return };
            let games = app.service.list_games().unwrap_or_default();
            let Some(game) = games.iter().find(|g| g.game_id == game_id) else { return };
            if let Some(ui) = app.ui.upgrade() {
                ui.set_add_game_open(true);
                ui.set_add_game_title("编辑游戏".into());
                ui.set_add_game_mode_text(format!("GameId: {}", crate::format::short_id(&game.game_id, 8)).into());
                ui.set_add_game_bind_from_repo(false);
                ui.set_add_game_editing(true);
                ui.set_add_game_is_running(app.monitor.is_running(&game.game_id));
                ui.set_add_game_name(game.name.clone().into());
                ui.set_add_game_save_path(game.save_path.clone().into());
                ui.set_add_game_process_names(game.process_names.join(", ").into());
                ui.set_add_game_exe_path(game.executable_path.clone().into());
                ui.set_add_game_error("".into());
                ui.set_add_game_name_enabled(true);
                ui.set_add_game_path_enabled(true);
                ui.set_add_game_process_enabled(true);
                ui.set_add_game_exe_enabled(true);
                ui.set_add_game_shared_index(0);
            }
        });
    }

    // 删除游戏
    {
        let shared = shared.clone();
        ui.on_delete_game(move || {
            let mut app = app_lock!(shared);
            let Some(game_id) = app.state.selected_game_id.clone() else { return };
            let games = app.service.list_games().unwrap_or_default();
            let Some(game) = games.iter().find(|g| g.game_id == game_id) else { return };
            if app.monitor.is_running(&game_id) {
                app.state.status_message = "游戏运行中，不能删除。".to_owned();
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            }
            if let Some(ui) = app.ui.upgrade() {
                ui.set_pick_open(true);
                ui.set_pick_prompt(format!("删除游戏「{}」？此操作只移除本机配置，不影响仓库历史。", game.name).into());
                ui.set_pick_items(ModelRc::new(VecModel::from(vec![SharedString::from("取消"), SharedString::from("确认删除")])));
                ui.set_pick_selected_index(0);
            }
        });
    }

    // 挑选项确认
    {
        let shared = shared.clone();
        ui.on_pick_confirm(move |index| {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let prompt = ui.get_pick_prompt().to_string();
            ui.set_pick_open(false);
            // 确认删除游戏
            if prompt.starts_with("删除游戏") {
                if index == 1 {
                    if let Some(game_id) = app.state.selected_game_id.clone() {
                        match app.service.remove_game(&game_id) {
                            Ok(()) => {
                                app.state.status_message = "游戏已删除。".to_owned();
                                app.state.selected_game_id = None;
                                refresh_games(&mut app);
                            }
                            Err(err) => app.state.status_message = format!("删除失败：{err}"),
                        }
                    }
                }
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            }
            // 迁移仓库确认
            if prompt.starts_with("迁移仓库") {
                if index != 1 {
                    app.state.status_message = "已取消迁移。".to_owned();
                    apply_ui(&ui, &mut app);
                    return;
                }
                let target = app.state.migration_target.take();
                if let Some(new_root) = target {
                    match app.service.migrate_repository(&new_root, false) {
                        Ok(result) => {
                            app.state.status_message = format!(
                                "仓库已迁移到 {}（复制 {} 个文件，{}）。",
                                result.new_repo_path,
                                result.copied_file_count,
                                crate::format::format_bytes(result.copied_bytes)
                            );
                            let _ = app.service.bind_repository(&result.new_repo_path);
                        }
                        Err(err) => app.state.status_message = format!("迁移失败：{err}"),
                    }
                }
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            }
            // 重置设备 ID 确认
            if prompt.starts_with("重新生成设备") {
                if index == 1 {
                    match app.service.regenerate_device_id() {
                        Ok(dev) => app.state.status_message = format!("设备 ID 已重置为 {}。", crate::format::short_id(&dev.device_id, 8)),
                        Err(err) => app.state.status_message = format!("重置失败：{err}"),
                    }
                }
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            }
            // 档案切换接管确认
            if prompt.starts_with("切换档案") {
                if index == 1 {
                    if let Some(target) = app.state.switch_target.take() {
                        complete_switch(&mut app, &target, true);
                    }
                }
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            }
            // 通用挑选项：不处理
            let _ = index;
        });
    }

    // 挑选项取消
    {
        let shared = shared.clone();
        ui.on_pick_cancel(move || {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                ui.set_pick_open(false);
            }
            app.state.switch_target = None;
            app.state.migration_target = None;
        });
    }

    // 切换隐藏
    {
        let shared = shared.clone();
        ui.on_toggle_hide(move || {
            let mut app = app_lock!(shared);
            let Some(game_id) = app.state.selected_game_id.clone() else { return };
            let games = app.service.list_games().unwrap_or_default();
            let Some(game) = games.iter().find(|g| g.game_id == game_id) else { return };
            match app.service.set_game_hidden(&game.game_id, !game.is_hidden) {
                Ok(()) => {
                    app.state.status_message = if game.is_hidden {
                        "已取消隐藏。".to_owned()
                    } else {
                        "已隐藏。".to_owned()
                    };
                }
                Err(err) => app.state.status_message = format!("操作失败：{err}"),
            }
            refresh_games(&mut app);
        });
    }

    // 刷新运行状态
    {
        let shared = shared.clone();
        ui.on_refresh_status(move || {
            let mut app = app_lock!(shared);
            app.monitor.refresh_states();
            refresh_games(&mut app);
        });
    }

    // 版本历史：刷新
    {
        let shared = shared.clone();
        ui.on_refresh_versions(move || {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 版本历史：切换游戏
    {
        let shared = shared.clone();
        ui.on_version_game_changed(move |name| {
            let mut app = app_lock!(shared);
            let games = app.service.list_games().unwrap_or_default();
            if let Some(g) = games.iter().find(|g| g.name == name.as_str()) {
                app.state.version_game_id = Some(g.game_id.clone());
            }
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 版本历史：选中版本
    {
        let shared = shared.clone();
        ui.on_version_selected(move |idx| {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                ui.set_selected_version_index(idx);
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 立即备份
    {
        let shared = shared.clone();
        ui.on_backup_now(move || {
            let mut app = app_lock!(shared);
            let Some(game_id) = app.state.version_game_id.clone().or_else(|| app.state.selected_game_id.clone()) else {
                app.state.status_message = "请先选择一个游戏。".to_owned();
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            };
            match app.service.backup_now(&game_id, "手动备份") {
                Ok(commit) => {
                    app.state.status_message = format!("已备份：{}", crate::format::short_id(&commit.commit_id, 8));
                }
                Err(err) => app.state.status_message = format!("备份失败：{err}"),
            }
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 恢复版本
    {
        let shared = shared.clone();
        ui.on_restore_version(move || {
            let mut app = app_lock!(shared);
            let Some(game_id) = app.state.version_game_id.clone().or_else(|| app.state.selected_game_id.clone()) else {
                app.state.status_message = "请先选择一个游戏。".to_owned();
                if let Some(ui) = app.ui.upgrade() { apply_ui(&ui, &mut app); }
                return;
            };
            let Some(ui) = app.ui.upgrade() else { return };
            let idx = ui.get_selected_version_index();
            let versions = app.service.list_versions(&game_id).unwrap_or_default();
            if idx < 0 || (idx as usize) >= versions.len() {
                app.state.status_message = "请先选择要恢复的版本。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            if app.monitor.is_running(&game_id) {
                app.state.status_message = "游戏正在运行，请先关闭游戏后再恢复版本。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            let target = versions[idx as usize].commit_id.clone();
            match app.service.restore_version(&game_id, &target) {
                Ok(result) if result.success => {
                    app.state.status_message = format!("已恢复到版本 {}。", crate::format::short_id(&target, 8));
                }
                Ok(result) => {
                    app.state.status_message = result
                        .error
                        .unwrap_or_else(|| "恢复失败。".to_owned());
                }
                Err(err) => app.state.status_message = format!("恢复失败：{err}"),
            }
            apply_ui(&ui, &mut app);
        });
    }

    // 查看文件清单
    {
        let shared = shared.clone();
        ui.on_view_manifest(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let Some(game_id) = app.state.version_game_id.clone().or_else(|| app.state.selected_game_id.clone()) else { return };
            let idx = ui.get_selected_version_index();
            let versions = app.service.list_versions(&game_id).unwrap_or_default();
            if idx < 0 || (idx as usize) >= versions.len() {
                app.state.status_message = "请先选择要查看的版本。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            let commit = &versions[idx as usize];
            match app.service.get_manifest(&game_id, &commit.manifest_hash) {
                Ok(Some(manifest)) => {
                    let files = build_manifest_rows(&manifest);
                    ui.set_manifest_open(true);
                    ui.set_manifest_title(format!("版本 {} 的文件清单（{} 个文件）", crate::format::short_id(&commit.commit_id, 8), files.len()).into());
                    ui.set_manifest_files(ModelRc::new(VecModel::from(files)));
                }
                Ok(None) => {
                    app.state.status_message = "找不到该版本的清单。".to_owned();
                    apply_ui(&ui, &mut app);
                }
                Err(err) => {
                    app.state.status_message = format!("读取清单失败：{err}");
                    apply_ui(&ui, &mut app);
                }
            }
        });
    }

    // 关闭清单对话框
    {
        let shared = shared.clone();
        ui.on_manifest_close(move || {
            let guard = shared.lock().unwrap();
            if let Some(ui) = guard.ui.upgrade() {
                ui.set_manifest_open(false);
            }
        });
    }

    // 同步页：切换游戏
    {
        let shared = shared.clone();
        ui.on_sync_game_changed(move |name| {
            let mut app = app_lock!(shared);
            let games = app.service.list_games().unwrap_or_default();
            if let Some(g) = games.iter().find(|g| g.name == name.as_str()) {
                app.state.sync_game_id = Some(g.game_id.clone());
            }
            app.state.sync_report = None;
            if let Some(ui) = app.ui.upgrade() {
                apply_sync_ui(&ui, &mut app);
            }
        });
    }

    // 同步页：扫描远端
    {
        let shared = shared.clone();
        ui.on_scan_sync(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let Some(game_id) = app.state.sync_game_id.clone().or_else(|| app.state.selected_game_id.clone()) else {
                app.state.status_message = "请先选择一个游戏。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            };
            match app.service.scan_game(&game_id) {
                Ok(report) => {
                    app.state.sync_report = Some(report);
                    apply_sync_ui(&ui, &mut app);
                }
                Err(err) => {
                    app.state.status_message = format!("扫描失败：{err}");
                    apply_ui(&ui, &mut app);
                }
            }
        });
    }

    // 同步页：应用远端版本
    {
        let shared = shared.clone();
        ui.on_apply_remote(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let Some(report) = app.state.sync_report.clone() else {
                app.state.status_message = "请先扫描远端。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            };
            let Some(candidate) = report.auto_apply_candidate.clone() else {
                app.state.status_message = "没有可自动应用的远端版本。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            };
            if app.monitor.is_running(&report.game_id) {
                app.state.status_message = "游戏正在运行，请先关闭游戏后再应用远端版本。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            let candidate_id = candidate.commit_id.clone();
            match app.service.apply_remote_version(&report.game_id, &candidate_id) {
                Ok(()) => {
                    app.state.status_message = format!("已应用远端版本 {}。", crate::format::short_id(&candidate_id, 8));
                    if let Ok(new_report) = app.service.scan_game(&report.game_id) {
                        app.state.sync_report = Some(new_report);
                    }
                }
                Err(err) => app.state.status_message = format!("应用失败：{err}"),
            }
            apply_sync_ui(&ui, &mut app);
        });
    }

    // 同步页：刷新冲突
    {
        let shared = shared.clone();
        ui.on_refresh_conflicts(move || {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 冲突：保留本机
    {
        let shared = shared.clone();
        ui.on_conflict_keep_local(move |conflict_id| {
            resolve_conflict_and_refresh(&shared, conflict_id.to_string(), ConflictResolution::KeepLocal);
        });
    }
    // 冲突：分别导出
    {
        let shared = shared.clone();
        ui.on_conflict_keep_both(move |conflict_id| {
            resolve_conflict_and_refresh(&shared, conflict_id.to_string(), ConflictResolution::KeepBothToTemp);
        });
    }
    // 冲突：使用云端
    {
        let shared = shared.clone();
        ui.on_conflict_use_remote(move |conflict_id| {
            resolve_conflict_and_refresh(&shared, conflict_id.to_string(), ConflictResolution::UseRemote);
        });
    }

    // 设置：浏览仓库
    {
        let shared = shared.clone();
        ui.on_browse_repo(move || {
            let app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                if let Some(dir) = dialogs::pick_folder("选择仓库目录") {
                    ui.set_repo_path_input(dir.to_string_lossy().to_string().into());
                }
            }
        });
    }

    // 设置：绑定仓库
    {
        let shared = shared.clone();
        ui.on_bind_repo(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let path = ui.get_repo_path_input().to_string();
            let path = path.trim().to_owned();
            if path.is_empty() {
                app.state.status_message = "请先填写仓库路径。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            match app.service.bind_repository(&path) {
                Ok(()) => {
                    app.state.status_message = format!("已绑定仓库：{}", path);
                    if let Some(store) = app.service.profile_store() {
                        let _ = store.set_repo_path(&path);
                    }
                }
                Err(err) => app.state.status_message = format!("绑定失败：{err}"),
            }
            apply_ui(&ui, &mut app);
        });
    }

    // 设置：迁移仓库
    {
        let shared = shared.clone();
        ui.on_migrate_repo(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            if !app.service.is_repository_bound() {
                app.state.status_message = "请先绑定仓库。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            let Some(dir) = dialogs::pick_folder("选择新的仓库目录") else { return };
            let new_root = dir.to_string_lossy().to_string();
            app.state.migration_target = Some(new_root.clone());
            ui.set_pick_open(true);
            ui.set_pick_prompt(format!("迁移仓库到新目录「{}」？原仓库文件不会被删除。", new_root).into());
            ui.set_pick_items(ModelRc::new(VecModel::from(vec![SharedString::from("取消"), SharedString::from("确认迁移")])));
            ui.set_pick_selected_index(0);
        });
    }

    // 设置：重新生成设备 ID
    {
        let shared = shared.clone();
        ui.on_regenerate_device_id(move || {
            let app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            ui.set_pick_open(true);
            ui.set_pick_prompt("重新生成设备 ID？旧的设备 ID 将不再用于新提交，历史提交不受影响。".into());
            ui.set_pick_items(ModelRc::new(VecModel::from(vec![SharedString::from("取消"), SharedString::from("确认重置")])));
            ui.set_pick_selected_index(0);
        });
    }

    // 设置：刷新统计
    {
        let shared = shared.clone();
        ui.on_refresh_stats(move || {
            let mut app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 设置：检查更新
    {
        let shared = shared.clone();
        let weak_ui = ui.as_weak();
        ui.on_check_update(move || {
            let shared2 = shared.clone();
            let weak_ui = weak_ui.clone();
            std::thread::spawn(move || {
                let db = {
                    let app = shared2.lock().unwrap();
                    app.service.db().clone()
                };
                let result = update::check_for_update(&db, true);
                let _ = weak_ui.upgrade_in_event_loop(move |ui| {
                    if result.succeeded {
                        let msg = if result.has_update() {
                            format!(
                                "发现新版本 {}（当前 {}）。",
                                result.latest_display(),
                                env!("CARGO_PKG_VERSION")
                            )
                        } else if result.latest.is_some() {
                            format!("已是最新版本（{}）。", result.latest_display())
                        } else {
                            "已是最新版本。".to_owned()
                        };
                        ui.set_update_status(msg.into());
                    } else {
                        ui.set_update_status("检查更新失败（网络不可用或受限）。".into());
                    }
                });
            });
        });
    }

    // 设置：打开发布页
    {
        let shared = shared.clone();
        ui.on_open_release_page(move || {
            update::open_releases_page();
            let _ = shared;
        });
    }

    // 设置：开机自启
    {
        let shared = shared.clone();
        ui.on_auto_start_changed(move |enabled| {
            let mut app = app_lock!(shared);
            let msg = match crate::services::autostart::set_enabled(enabled) {
                Ok(()) => {
                    if enabled {
                        "已开启开机自启。".to_owned()
                    } else {
                        "已关闭开机自启。".to_owned()
                    }
                }
                Err(err) => format!("设置开机自启失败：{err}"),
            };
            app.state.status_message = msg;
            if let Some(ui) = app.ui.upgrade() {
                ui.set_auto_start_enabled(crate::services::autostart::is_enabled());
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 设置：主题切换
    {
        let shared = shared.clone();
        ui.on_theme_changed(move |value| {
            let mut app = app_lock!(shared);
            let theme = AppTheme::parse(&value);
            apply_theme(&mut app, theme);
            if let Some(ui) = app.ui.upgrade() {
                apply_ui(&ui, &mut app);
            }
        });
    }

    // 档案：新增
    {
        let shared = shared.clone();
        ui.on_add_profile(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let name = ui.get_new_profile_name().trim().to_owned();
            if name.is_empty() {
                app.state.status_message = "请先输入新档案名称。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            let Some(store) = app.service.profile_store().cloned() else {
                app.state.status_message = "档案存储不可用。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            };
            let player_id = uuid::Uuid::new_v4().to_string();
            match store.add_profile(&name, &player_id) {
                Ok(_) => {
                    ui.set_new_profile_name("".into());
                    app.state.status_message = format!("已新建档案「{}」。", name);
                }
                Err(err) => app.state.status_message = format!("新建档案失败：{err}"),
            }
            apply_ui(&ui, &mut app);
        });
    }

    // 档案：重命名
    {
        let shared = shared.clone();
        ui.on_rename_profile(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let name = ui.get_rename_profile_name().trim().to_owned();
            if name.is_empty() {
                app.state.status_message = "请先输入新的档案名称。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            }
            let Some(store) = app.service.profile_store().cloned() else {
                app.state.status_message = "档案存储不可用。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            };
            let Some(current) = store.get_current_profile() else {
                app.state.status_message = "没有当前档案。".to_owned();
                apply_ui(&ui, &mut app);
                return;
            };
            match store.rename_profile(&current.profile_id, &name) {
                Ok(_) => {
                    ui.set_rename_profile_name("".into());
                    app.state.status_message = format!("档案已重命名为「{}」。", name);
                }
                Err(err) => app.state.status_message = format!("重命名失败：{err}"),
            }
            apply_ui(&ui, &mut app);
        });
    }

    // 档案：切换
    {
        let shared = shared.clone();
        ui.on_switch_profile(move |profile_id| {
            let mut app = app_lock!(shared);
            let target = profile_id.to_string();
            let Some(ui) = app.ui.upgrade() else { return };
            if target.is_empty() {
                return;
            }
            if app.monitor.is_running(&app.state.selected_game_id.clone().unwrap_or_default()) {
                // 检查是否有运行中的游戏（走服务侧检查）
            }
            match app.service.check_profile_switch() {
                Ok(Some(blocker)) => {
                    app.state.status_message = format!("无法切换档案：{}", blocker.reason);
                    apply_ui(&ui, &mut app);
                }
                Err(err) => {
                    app.state.status_message = format!("检查档案切换失败：{err}");
                    apply_ui(&ui, &mut app);
                }
                Ok(None) => {
                    // 尝试切换；若需要接管旧挂载，提示确认。
                    let pending = app.service.get_pending_take_overs().unwrap_or_default();
                    if !pending.is_empty() {
                        app.state.switch_target = Some(target.clone());
                        ui.set_pick_open(true);
                        ui.set_pick_prompt(format!(
                            "切换档案后将接管 {} 个已存在的存档挂载点，是否继续？",
                            pending.len()
                        ).into());
                        ui.set_pick_items(ModelRc::new(VecModel::from(vec![SharedString::from("取消"), SharedString::from("确认切换")])));
                        ui.set_pick_selected_index(0);
                        return;
                    }
                    complete_switch(&mut app, &target, false);
                }
            }
        });
    }

    // 档案：更换头像
    {
        let shared = shared.clone();
        ui.on_change_avatar(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let Some(source) = dialogs::pick_image_file("选择档案头像") else { return };
            let Some(store) = app.service.profile_store().cloned() else {
                return;
            };
            let Some(current) = store.get_current_profile() else { return };
            match store.set_profile_avatar(&current.profile_id, &source) {
                Ok(_) => app.state.status_message = "头像已更新。".to_owned(),
                Err(err) => app.state.status_message = format!("更新头像失败：{err}"),
            }
            apply_ui(&ui, &mut app);
        });
    }

    // 添加游戏：选择路径
    {
        let shared = shared.clone();
        ui.on_add_game_browse_path(move || {
            let app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                if let Some(dir) = dialogs::pick_folder("选择存档目录") {
                    ui.set_add_game_save_path(dir.to_string_lossy().to_string().into());
                }
            }
        });
    }

    // 添加游戏：选择可执行文件
    {
        let shared = shared.clone();
        ui.on_add_game_browse_exe(move || {
            let app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                if let Some(file) = dialogs::pick_file("选择游戏可执行文件", "可执行文件", "*.exe") {
                    ui.set_add_game_exe_path(file.to_string_lossy().to_string().into());
                }
            }
        });
    }

    // 添加游戏：自动识别进程
    {
        let shared = shared.clone();
        ui.on_add_game_detect_process(move || {
            let app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let exe = ui.get_add_game_exe_path().to_string();
            if exe.trim().is_empty() {
                ui.set_add_game_error("请先选择游戏可执行文件或填写路径。".into());
                return;
            }
            match win_process::detect_running_process_name(&exe) {
                Some(name) => {
                    ui.set_add_game_process_names(name.into());
                    ui.set_add_game_error("".into());
                }
                None => {
                    ui.set_add_game_error("未能识别到运行中的进程，可手动填写进程名。".into());
                }
            }
        });
    }

    // 添加游戏：从仓库下拉选择
    {
        let shared = shared.clone();
        ui.on_add_game_shared_changed(move |value| {
            let app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let repo_games = app.service.list_repo_games().unwrap_or_default();
            let idx = repo_games
                .iter()
                .position(|g| format!("{} ({})", g.name, g.game_id) == value.as_str())
                .unwrap_or(0);
            ui.set_add_game_shared_index(idx as i32);
            if let Some(g) = repo_games.get(idx) {
                if ui.get_add_game_bind_from_repo() {
                    ui.set_add_game_name(g.name.clone().into());
                }
            }
        });
    }

    // 添加游戏：确认
    {
        let shared = shared.clone();
        ui.on_add_game_confirm(move || {
            let mut app = app_lock!(shared);
            let Some(ui) = app.ui.upgrade() else { return };
            let name = ui.get_add_game_name().trim().to_owned();
            let save_path = ui.get_add_game_save_path().trim().to_owned();
            let process_names_vec = parse_process_names(&ui.get_add_game_process_names());
            let exe_path = ui.get_add_game_exe_path().trim().to_owned();
            let exe_opt = if exe_path.is_empty() { None } else { Some(exe_path.as_str()) };
            let process_opt = process_names_vec.as_deref();
            if name.is_empty() && !ui.get_add_game_bind_from_repo() {
                ui.set_add_game_error("请填写游戏名称。".into());
                return;
            }
            if save_path.is_empty() {
                ui.set_add_game_error("请填写存档目录。".into());
                return;
            }
            let result = if ui.get_add_game_bind_from_repo() {
                let repo_games = app.service.list_repo_games().unwrap_or_default();
                let idx = ui.get_add_game_shared_index() as usize;
                let Some(g) = repo_games.get(idx) else {
                    ui.set_add_game_error("请选择要绑定的仓库游戏。".into());
                    return;
                };
                let local_name = ui.get_add_game_name().trim().to_owned();
                if local_name.is_empty() {
                    if let Some(ui) = app.ui.upgrade() {
                        ui.set_add_game_error("请填写本地显示名称。".into());
                    }
                    return;
                }
                app.service.bind_existing_game(&g.game_id, &local_name, &save_path, process_opt, exe_opt)
            } else {
                app.service.create_new_game(&name, &save_path, process_opt, exe_opt)
            };
            match result {
                Ok(_) => {
                    ui.set_add_game_open(false);
                    ui.set_add_game_error("".into());
                    app.state.status_message = "游戏已保存。".to_owned();
                    refresh_games(&mut app);
                }
                Err(err) => {
                    ui.set_add_game_error(format!("保存失败：{err}").into());
                }
            }
        });
    }

    // 添加游戏：取消
    {
        let shared = shared.clone();
        ui.on_add_game_cancel(move || {
            let app = app_lock!(shared);
            if let Some(ui) = app.ui.upgrade() {
                ui.set_add_game_open(false);
                ui.set_add_game_error("".into());
            }
        });
    }

    // 窗口关闭：隐藏到托盘
    {
        let weak = ui.as_weak();
        ui.on_window_hidden(move || {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
        });
    }

    // 真正退出（托盘退出或档案切换完成后）
    {
        let shared = shared.clone();
        ui.on_window_exit(move || {
            let mut app = shared.lock().unwrap();
            if app.state.outcome.is_none() {
                app.state.outcome = Some(UiOutcome::Exit);
            }
            if let Some(ui) = app.ui.upgrade() {
                let _ = ui.hide();
            }
            slint::quit_event_loop().ok();
        });
    }
}

/// 执行档案切换流程。
pub fn complete_switch(app: &mut AppInner, target: &str, confirm_take_over: bool) {
    let ui_weak = app.ui.clone();
    match app.service.prepare_profile_switch(target, confirm_take_over) {
        Ok(result) if result.success => {
            if let Some(store) = app.service.profile_store() {
                let _ = store.set_current(target);
            }
            app.state.outcome = Some(UiOutcome::SwitchProfile(target.to_owned()));
            app.state.switch_target = None;
            if let Some(ui) = ui_weak.upgrade() {
                let _ = ui.hide();
            }
            slint::quit_event_loop().ok();
        }
        Ok(result) => {
            let msg = result.error.unwrap_or_else(|| result.messages.join("；"));
            app.state.status_message = format!("切换档案失败：{}", msg);
            app.state.switch_target = None;
            if let Some(ui) = ui_weak.upgrade() {
                apply_ui(&ui, app);
            }
        }
        Err(err) => {
            app.state.status_message = format!("切换档案失败：{err}");
            app.state.switch_target = None;
            if let Some(ui) = ui_weak.upgrade() {
                apply_ui(&ui, app);
            }
        }
    }
}

/// 解决冲突并刷新。
fn resolve_conflict_and_refresh(shared: &SharedApp, conflict_id: String, resolution: ConflictResolution) {
    let mut app = shared.lock().unwrap();
    let remote_id = remote_commit_for(&app.service, &conflict_id);
    match app.service.resolve_conflict(&conflict_id, resolution, remote_id.as_deref()) {
        Ok(result) => {
            app.state.status_message = if result.success {
                format!("冲突已处理：{}", result.message)
            } else {
                format!("冲突处理失败：{}", result.message)
            };
        }
        Err(err) => app.state.status_message = format!("冲突处理失败：{err}"),
    }
    if let Some(ui) = app.ui.upgrade() {
        apply_ui(&ui, &mut app);
    }
}

/// 同步状态显示名（对应 .NET SyncStatusViewModel.Describe）。
fn describe_sync_status(status: ek_core::local::SyncStatus) -> &'static str {
    use ek_core::local::SyncStatus;
    match status {
        SyncStatus::LocalSnapshotReady => "本地快照已生成",
        SyncStatus::WaitingForCloudSync => "已写入同步目录，等待云端上传",
        SyncStatus::RemoteVersionDiscovered => "发现远端新版本",
        SyncStatus::RemoteVersionVerified => "远端版本已校验完整",
        SyncStatus::ConflictDetected => "检测到冲突",
        SyncStatus::WaitingForFiles => "依赖文件尚未同步到本机",
        SyncStatus::RestorePending => "等待安全恢复",
        SyncStatus::Failed => "操作失败",
    }
}

/// 本地目录状态显示名（对应 .NET SyncStatusViewModel.Describe）。
fn describe_local_state(state: ek_core::local::LocalDirectoryState) -> &'static str {
    use ek_core::local::LocalDirectoryState;
    match state {
        LocalDirectoryState::Clean => "与基线一致（干净）",
        LocalDirectoryState::Dirty => "有未提交的本地修改",
        LocalDirectoryState::UnknownBaseline => "尚无基线（从未应用版本）",
        LocalDirectoryState::EmptyOrMissing => "目录不存在或为空",
    }
}

/// 仅刷新同步页状态（不重建整个 UI）。
fn apply_sync_ui(ui: &MainWindow, app: &mut AppInner) {
    if let Some(report) = &app.state.sync_report {
        ui.set_sync_status_display(describe_sync_status(report.status).into());
        ui.set_sync_report_message(report.message.clone().into());
        ui.set_sync_heads_display(
            if report.heads.is_empty() {
                "无".to_owned()
            } else {
                report
                    .heads
                    .iter()
                    .map(|h| crate::format::short_id(&h.commit_id, 8))
                    .collect::<Vec<_>>()
                    .join("、")
            }
            .into(),
        );
        ui.set_sync_waiting_display(
            if report.waiting_commits.is_empty() {
                "无".to_owned()
            } else {
                report
                    .waiting_commits
                    .iter()
                    .map(|h| crate::format::short_id(&h.commit_id, 8))
                    .collect::<Vec<_>>()
                    .join("、")
            }
            .into(),
        );
        ui.set_sync_local_state_display(describe_local_state(report.local_state).into());
        ui.set_sync_last_applied_display(
            report
                .last_applied_commit_id
                .as_deref()
                .map(|id| crate::format::short_id(id, 8))
                .unwrap_or_else(|| "—".to_owned())
                .into(),
        );
        ui.set_sync_candidate_display(
            match &report.auto_apply_candidate {
                Some(c) => format!(
                    "{} — {}",
                    crate::format::short_id(&c.commit_id, 8),
                    c.message.as_deref().unwrap_or("（无说明）")
                ),
                None => "无".to_owned(),
            }
            .into(),
        );
        ui.set_sync_has_candidate(report.auto_apply_candidate.is_some());
    } else {
        ui.set_sync_status_display("—".into());
        ui.set_sync_report_message("尚未扫描。".into());
        ui.set_sync_heads_display("—".into());
        ui.set_sync_waiting_display("—".into());
        ui.set_sync_local_state_display("—".into());
        ui.set_sync_last_applied_display("—".into());
        ui.set_sync_candidate_display("无".into());
        ui.set_sync_has_candidate(false);
    }
    let conflicts = build_conflict_rows(app);
    ui.set_has_conflicts(!conflicts.is_empty());
    ui.set_conflict_summary(
        if conflicts.is_empty() {
            "当前没有未处理的冲突。".into()
        } else {
            format!("共 {} 个冲突待处理。", conflicts.len()).into()
        },
    );
    ui.set_conflicts(ModelRc::new(VecModel::from(conflicts)));
    ui.set_status_message(app.state.status_message.clone().into());
}

/// 把 Manifest 转为行数据。
fn build_manifest_rows(manifest: &Manifest) -> Vec<ManifestFileData> {
    manifest
        .files
        .iter()
        .map(|f| ManifestFileData {
            path: f.path.clone().into(),
            size_display: crate::format::format_bytes(f.size.max(0) as u64).into(),
            sha_display: crate::format::short_id(&f.sha256, 8).into(),
        })
        .collect()
}
