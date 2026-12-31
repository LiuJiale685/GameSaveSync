// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 启动档案选择轮播窗口的视图模型（对应 .NET ProfileSelectorViewModel + ProfileSelectorWindow）。
//! 全部排版计算、倒计时、编辑/新建逻辑均在 Rust 完成，Slint 仅绑定与回调。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ek_data::profiles::ProfileStore;
use ek_core::local::{ProfileRecord, ProfilesFile};
use slint::{ComponentHandle, Image, ModelRc, Timer, TimerMode, VecModel};

use crate::{ProfileSelectorWindow, ProfileTileData};

/// 轮播窗口关闭后的结果。
pub enum SelectorOutcome {
    /// 进入该档案（profileId）。
    Chosen(String),
    /// 用户关闭窗口，退出应用。
    Exit,
}

const CENTER_WIDTH: f32 = 196.0;
const CENTER_HEIGHT: f32 = 172.0;
const NEAR_WIDTH: f32 = 126.0;
const NEAR_HEIGHT: f32 = 112.0;
const FAR_WIDTH: f32 = 92.0;
const FAR_HEIGHT: f32 = 82.0;

const COUNTDOWN_START: i32 = 3;

struct Item {
    profile: Option<ProfileRecord>,
    avatar: Image,
}

struct State {
    tiles: Vec<Item>,
    selected: usize,
    auto_enter: bool,
    countdown: i32,
    edit_open: bool,
    edit_target_index: Option<usize>,
    create_open: bool,
    outcome: Option<SelectorOutcome>,
    recent_profile_id: String,
}

/// 运行档案选择窗口，返回用户选择的档案 ID 或退出。
pub fn run_profile_selector(store: &std::sync::Arc<ProfileStore>, recent_profile_id: &str) -> SelectorOutcome {
    let ui = ProfileSelectorWindow::new().expect("无法创建档案选择窗口");

    // 载入 profiles.json
    if let Err(err) = store.load(None) {
        eprintln!("读取档案清单失败：{err}");
    }
    let file: ProfilesFile = store.current().unwrap_or_else(|| ProfilesFile {
        schema_version: 1,
        repo_path: String::new(),
        current_profile_id: String::new(),
        profiles: Vec::new(),
        auto_enter: false,
    });

    // 构造排序后的方块：最近使用优先 -> 按显示名排序 -> 旋转使最近使用居中
    let recent = factory_find_recent(&file, recent_profile_id);
    let mut ordered: Vec<ProfileRecord> = file.profiles.clone();
    ordered.sort_by(|a, b| {
        let a_recent = recent
            .as_ref()
            .is_some_and(|r| a.profile_id.eq_ignore_ascii_case(&r.profile_id));
        let b_recent = recent
            .as_ref()
            .is_some_and(|r| b.profile_id.eq_ignore_ascii_case(&r.profile_id));
        b_recent
            .cmp(&a_recent)
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    if ordered.len() > 1 {
        let center_index = ordered.len() / 2;
        let n = ordered.len();
        let rotated: Vec<ProfileRecord> = (0..n)
            .map(|i| ordered[(i + n - center_index) % n].clone())
            .collect();
        ordered = rotated;
    }

    let mut items: Vec<Item> = ordered
        .iter()
        .map(|p| Item {
            profile: Some(p.clone()),
            avatar: load_avatar(&p.avatar_path),
        })
        .collect();
    // 末尾“新建档案”加号方块
    items.push(Item {
        profile: None,
        avatar: Image::default(),
    });

    let selected = items
        .iter()
        .position(|t| {
            t.profile.as_ref().is_some_and(|p| {
                recent
                    .as_ref()
                    .is_some_and(|r| p.profile_id.eq_ignore_ascii_case(&r.profile_id))
            })
        })
        .unwrap_or(0);

    let auto_enter = file.auto_enter;
    let state = Rc::new(RefCell::new(State {
        tiles: items,
        selected,
        auto_enter,
        countdown: COUNTDOWN_START,
        edit_open: false,
        edit_target_index: None,
        create_open: false,
        outcome: None,
        recent_profile_id: recent
            .as_ref()
            .map(|r| r.profile_id.clone())
            .unwrap_or_default(),
    }));

    bind_state(&ui, &state, store.clone());

    // 倒计时 Timer：每秒一次
    let timer = Timer::default();
    let weak = ui.as_weak();
    let state_for_timer = state.clone();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut st = state_for_timer.borrow_mut();
        if st.outcome.is_some() {
            return;
        }
        if !st.auto_enter || st.edit_open || st.create_open {
            return;
        }
        if st.tiles.is_empty() || st.tiles[st.selected].profile.is_none() {
            return;
        }
        st.countdown -= 1;
        ui.set_countdown_seconds(st.countdown);
        if st.countdown <= 0 {
            if let Some(p) = st.tiles[st.selected].profile.clone() {
                st.outcome = Some(SelectorOutcome::Chosen(p.profile_id.clone()));
                ui.hide().ok();
            }
        }
    });

    // 系统关闭按钮：默认退出
    let weak_close = ui.as_weak();
    let state_close = state.clone();
    ui.on_window_close_requested(move || {
        let mut st = state_close.borrow_mut();
        if st.outcome.is_none() {
            st.outcome = Some(SelectorOutcome::Exit);
        }
        if let Some(ui) = weak_close.upgrade() {
            ui.hide().ok();
        }
    });

    ui.run().ok();

    let st = state.borrow();
    match &st.outcome {
        Some(SelectorOutcome::Chosen(id)) => SelectorOutcome::Chosen(id.clone()),
        _ => SelectorOutcome::Exit,
    }
}

fn factory_find_recent(file: &ProfilesFile, recent_profile_id: &str) -> Option<ProfileRecord> {
    if !recent_profile_id.is_empty() {
        if let Some(p) = file
            .profiles
            .iter()
            .find(|p| p.profile_id.eq_ignore_ascii_case(recent_profile_id))
        {
            return Some(p.clone());
        }
    }
    if !file.current_profile_id.is_empty() {
        if let Some(p) = file
            .profiles
            .iter()
            .find(|p| p.profile_id.eq_ignore_ascii_case(&file.current_profile_id))
        {
            return Some(p.clone());
        }
    }
    file.profiles.first().cloned()
}

fn load_avatar(path: &str) -> Image {
    if path.trim().is_empty() {
        return Image::default();
    }
    if !Path::new(path).exists() {
        return Image::default();
    }
    Image::load_from_path(Path::new(path)).unwrap_or_default()
}

fn avatar_exists(path: &str) -> bool {
    !path.trim().is_empty() && Path::new(path).is_file()
}

fn initial_of(name: &str) -> String {
    let trimmed = name.trim();
    trimmed.chars().next().map(|c| c.to_string()).unwrap_or_else(|| "?".to_owned())
}

/// 根据当前 state 生成 Slint 的可见数据并刷新界面。
fn render(ui: &ProfileSelectorWindow, st: &State) {
    let tiles: Vec<ProfileTileData> = st
        .tiles
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let distance = (i as i32 - st.selected as i32).abs();
            let (w, h, opacity) = match distance {
                0 => (CENTER_WIDTH, CENTER_HEIGHT, 1.0),
                1 => (NEAR_WIDTH, NEAR_HEIGHT, 0.85),
                _ => (FAR_WIDTH, FAR_HEIGHT, 0.6),
            };
            let is_center = distance == 0;
            let is_near = distance == 1;
            let is_create = item.profile.is_none();
            let display_name = item.profile.as_ref().map(|p| p.display_name.clone()).unwrap_or_default();
            let initial = initial_of(&display_name);
            let has_avatar = item.profile.is_some() && !is_create && { 
                item.profile.as_ref().is_some_and(|p| avatar_exists(&p.avatar_path))
            };
            ProfileTileData {
                profile_id: item.profile.as_ref().map(|p| p.profile_id.clone()).unwrap_or_default().into(),
                display_name: display_name.into(),
                initial: initial.into(),
                avatar_image: if has_avatar { item.avatar.clone() } else { Image::default() },
                has_avatar,
                is_create,
                is_center,
                tile_width: w,
                tile_height: h,
                tile_opacity: opacity,
                label_font_size: if is_center { 14.0 } else { 11.0 },
                initial_font_size: if is_center { 56.0 } else { 34.0 },
                plus_font_size: if is_center { 52.0 } else if is_near { 34.0 } else { 24.0 },
                gear_visible: is_center && !is_create,
                is_near,
            }
        })
        .collect();

    ui.set_tiles(ModelRc::new(VecModel::from(tiles)));
    ui.set_selected_index(st.selected as i32);
    ui.set_auto_enter(st.auto_enter);
    ui.set_countdown_seconds(st.countdown);
    ui.set_edit_open(st.edit_open);
    ui.set_create_open(st.create_open);
}

fn bind_state(ui: &ProfileSelectorWindow, state: &Rc<RefCell<State>>, store: Arc<ProfileStore>) {
    let st = state.borrow();
    render(ui, &st);
    drop(st);

    // 点击方块
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_tile_clicked(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            let idx = index as usize;
            if idx >= st.tiles.len() {
                return;
            }
            if st.selected != idx {
                st.selected = idx;
                st.countdown = COUNTDOWN_START;
                render(&ui, &st);
                return;
            }
            // 已居中：若是加号方块 -> 打开新建浮层，否则进入
            if st.tiles[idx].profile.is_none() {
                st.create_open = true;
                st.edit_open = false;
                ui.set_create_name("".into());
                ui.set_create_error("".into());
                render(&ui, &st);
            } else if let Some(p) = st.tiles[idx].profile.clone() {
                st.outcome = Some(SelectorOutcome::Chosen(p.profile_id));
                ui.hide().ok();
            }
        });
    }

    // 左右移动
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_move_selection(move |delta| {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if st.tiles.is_empty() {
                return;
            }
            let target = (st.selected as i32 + delta).clamp(0, st.tiles.len() as i32 - 1);
            if target as usize == st.selected {
                return;
            }
            st.selected = target as usize;
            st.countdown = COUNTDOWN_START;
            let editing = st.edit_open;
            render(&ui, &st);
            if !editing && st.auto_enter {
                // 重新开始倒计时
                ui.set_countdown_seconds(st.countdown);
            }
        });
    }

    // 齿轮：编辑当前居中档案
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_gear_clicked(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            let idx = index as usize;
            let Some(p) = st.tiles.get(idx).and_then(|t| t.profile.clone()) else {
                return;
            };
            st.edit_open = true;
            st.create_open = false;
            st.edit_target_index = Some(idx);
            let name = p.display_name.clone();
            let avatar_path = p.avatar_path.clone();
            let has_avatar = avatar_exists(&avatar_path);
            let img = if has_avatar { load_avatar(&avatar_path) } else { Image::default() };
            ui.set_edit_title("编辑档案".into());
            ui.set_edit_name(name.into());
            ui.set_edit_has_avatar(has_avatar);
            ui.set_edit_avatar_image(img);
            ui.set_edit_error("".into());
            ui.set_edit_is_create(false);
            render(&ui, &st);
        });
    }

    // 回车 / 进入选中
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_enter_selected(move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if st.edit_open || st.create_open {
                return;
            }
            if let Some(p) = st.tiles.get(st.selected).and_then(|t| t.profile.clone()) {
                st.outcome = Some(SelectorOutcome::Chosen(p.profile_id));
                ui.hide().ok();
            }
        });
    }

    // 取消自动进入
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let store = store.clone();
        ui.on_cancel_auto_enter(move || {
            let mut st = state.borrow_mut();
            st.auto_enter = false;
            let _ = store.set_auto_enter(false);
            if let Some(ui) = weak.upgrade() {
                render(&ui, &st);
            }
        });
    }

    // 切换自动进入勾选
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let store = store.clone();
        ui.on_toggle_auto_enter(move || {
            let mut st = state.borrow_mut();
            st.auto_enter = !st.auto_enter;
            st.countdown = COUNTDOWN_START;
            let _ = store.set_auto_enter(st.auto_enter);
            if let Some(ui) = weak.upgrade() {
                render(&ui, &st);
            }
        });
    }

    // 编辑：保存
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let store = store.clone();
        ui.on_edit_save(move |name| {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            let Some(idx) = st.edit_target_index else {
                st.edit_open = false;
                render(&ui, &st);
                return;
            };
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                ui.set_edit_error("用户名不能为空。".into());
                return;
            }
            let Some(target) = st.tiles.get(idx).and_then(|t| t.profile.clone()) else {
                st.edit_open = false;
                render(&ui, &st);
                return;
            };
            if trimmed == target.display_name {
                st.edit_open = false;
                ui.set_edit_error("".into());
                render(&ui, &st);
                return;
            }
            match store.rename_profile(&target.profile_id, &trimmed) {
                Ok(updated) => {
                    if let Some(item) = st.tiles.get_mut(idx) {
                        item.profile = Some(updated);
                    }
                    st.edit_open = false;
                    st.edit_target_index = None;
                    ui.set_edit_error("".into());
                    render(&ui, &st);
                }
                Err(err) => {
                    ui.set_edit_error(format!("{err}").into());
                }
            }
        });
    }

    // 编辑：取消
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_edit_cancel(move || {
            let mut st = state.borrow_mut();
            st.edit_open = false;
            st.edit_target_index = None;
            if let Some(ui) = weak.upgrade() {
                ui.set_edit_error("".into());
                render(&ui, &st);
            }
        });
    }

    // 编辑：更换头像
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let store = store.clone();
        ui.on_edit_change_avatar(move || {
            let Some(ui) = weak.upgrade() else { return };
            let Some(source) = crate::services::dialogs::pick_image_file("选择档案头像") else {
                return;
            };
            let mut st = state.borrow_mut();
            let Some(idx) = st.edit_target_index else { return };
            let Some(target) = st.tiles.get(idx).and_then(|t| t.profile.clone()) else { return };
            match store.set_profile_avatar(&target.profile_id, &source) {
                Ok(updated) => {
                    let avatar_path = updated.avatar_path.clone();
                    let has_avatar = avatar_exists(&avatar_path);
                    let img = if has_avatar { load_avatar(&avatar_path) } else { Image::default() };
                    if let Some(item) = st.tiles.get_mut(idx) {
                        item.avatar = img.clone();
                        item.profile = Some(updated);
                    }
                    ui.set_edit_has_avatar(has_avatar);
                    ui.set_edit_avatar_image(img);
                    ui.set_edit_error("".into());
                    render(&ui, &st);
                }
                Err(err) => {
                    ui.set_edit_error(format!("复制头像文件失败：{err}").into());
                }
            }
        });
    }

    // 新建：保存
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let store = store.clone();
        ui.on_create_save(move |name| {
            let Some(ui) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                ui.set_create_error("请填写用户名，例如“小明”。".into());
                return;
            }
            let player_id = uuid::Uuid::new_v4().to_string();
            match store.add_profile(&trimmed, &player_id) {
                Ok(created) => {
                    // 新建后直接进入
                    st.create_open = false;
                    st.outcome = Some(SelectorOutcome::Chosen(created.profile_id));
                    ui.hide().ok();
                }
                Err(err) => {
                    ui.set_create_error(format!("{err}").into());
                }
            }
        });
    }

    // 新建：取消
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_create_cancel(move || {
            let mut st = state.borrow_mut();
            st.create_open = false;
            if let Some(ui) = weak.upgrade() {
                ui.set_create_error("".into());
                render(&ui, &st);
            }
        });
    }

    // 保留 state 引用计数（最后一个闭包结束时释放）
    let _ = state.borrow().recent_profile_id.len();
}
