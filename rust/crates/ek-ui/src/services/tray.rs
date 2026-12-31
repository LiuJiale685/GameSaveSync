// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 托盘（对应 .NET TrayController.cs）：
//! 左键唤主窗、右键菜单（显示主窗口 / 立即同步 / 退出）、图标复用 Everkeep.ico、支持气泡提示。

use std::sync::{Arc, Mutex};

use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// 托盘菜单动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    /// 显示主窗口。
    ShowMain,
    /// 立即同步当前选中游戏。
    SyncNow,
    /// 退出程序。
    Exit,
}

/// 托盘动作回调集合。
pub struct TrayCallbacks {
    pub on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    /// 左键点击托盘图标（唤主窗）。
    pub on_left_click: Arc<dyn Fn() + Send + Sync>,
}

/// 托盘控制器（持有 tray-icon 资源，Drop 时移除图标）。
pub struct TrayController {
    #[allow(dead_code)]
    tray: TrayIcon,
    #[allow(dead_code)]
    items: Vec<(muda::MenuId, TrayAction)>,
    _callbacks: TrayCallbacks,
    _menu: Menu,
}

impl TrayController {
    /// 创建托盘图标并绑定右键菜单与事件。
    pub fn create(callbacks: TrayCallbacks) -> Result<Self, String> {
        let menu = Menu::new();
        let show_item = MenuItem::with_id("everkeep-show", "显示主窗口(_S)", true, None);
        let sync_item = MenuItem::with_id("everkeep-sync", "立即同步(_Y)", true, None);
        let exit_item = MenuItem::with_id("everkeep-exit", "退出(_X)", true, None);
        let separator = PredefinedMenuItem::separator();
        menu.append_items(&[&show_item, &sync_item, &separator, &exit_item])
            .map_err(|e| format!("创建托盘菜单失败：{e}"))?;

        let mut builder = TrayIconBuilder::new()
            .with_guid(crate::services::balloon::TRAY_GUID)
            .with_tooltip("Everkeep — 本地单机游戏存档同步（By Jiale）")
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(false);
        if let Some(icon) = crate::services::icons::tray_icon() {
            builder = builder.with_icon(icon);
        }
        let tray = builder.build().map_err(|e| format!("创建托盘图标失败：{e}"))?;

        let items = vec![
            (show_item.id().clone(), TrayAction::ShowMain),
            (sync_item.id().clone(), TrayAction::SyncNow),
            (exit_item.id().clone(), TrayAction::Exit),
        ];
        let action_map = Arc::new(Mutex::new(items.clone()));

        // 菜单事件处理。
        let on_action = callbacks.on_action.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let mapped = action_map
                .lock()
                .ok()
                .and_then(|m| {
                    m.iter()
                        .find(|(id, _)| id == event.id())
                        .map(|(_, action)| *action)
                });
            if let Some(action) = mapped {
                on_action(action);
            }
        })));

        // 托盘图标事件（左键 mouseup 唤主窗）。
        let on_left_click = callbacks.on_left_click.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                on_left_click();
            }
        }));

        Ok(Self {
            tray,
            items,
            _callbacks: callbacks,
            _menu: menu,
        })
    }

    /// 菜单项列表（供测试/调试）。
    #[allow(dead_code)]
    pub fn items(&self) -> &[(muda::MenuId, TrayAction)] {
        &self.items
    }
}
