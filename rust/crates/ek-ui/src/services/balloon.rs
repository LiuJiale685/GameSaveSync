// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! Windows 托盘气泡通知：tray-icon 0.29 未暴露 `show_notification`，
//! 这里通过 `NOTIFYICONDATAW` 的 GUID 标识直接向托盘发送 `NIM_MODIFY` + `NIF_INFO` 气泡。
//! 托盘创建时通过 `with_guid` 指定同一 GUID，保证气泡命中同一托盘图标。

use windows::Win32::UI::Shell::{
    NIF_INFO, NIIF_INFO, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::core::GUID;

/// 托盘图标固定 GUID（与 tray-icon 的 `with_guid` 一致）。
pub const TRAY_GUID: u128 = 0x4556_4b50_4b45_4552_9b31_6c32_9f8d_f13a;

/// GUID 形式（供 tray-icon 的 `with_guid` 使用）。
pub const TRAY_GUID_VALUE: GUID = GUID::from_u128(TRAY_GUID);

/// 显示气泡通知（标题 + 正文），失败静默忽略。
pub fn show_balloon(title: &str, message: &str) {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        ..Default::default()
    };
    data.uFlags = NIF_INFO;
    data.guidItem = TRAY_GUID_VALUE;
    let title_wide = encode_utf16_fixed::<128>(title);
    let message_wide = encode_utf16_fixed::<256>(message);
    data.szInfoTitle.copy_from_slice(&title_wide);
    data.szInfo.copy_from_slice(&message_wide);
    data.dwInfoFlags = NIIF_INFO;
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// 编码为定长 UTF-16 数组（截断并补 NUL）。
fn encode_utf16_fixed<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    for (i, unit) in text.encode_utf16().take(N.saturating_sub(1)).enumerate() {
        buf[i] = unit;
    }
    buf
}

/// 转 UTF-16 并追加 NUL（供 MessageBoxW 使用）。
fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 显示信息型消息框（启动失败 / 已在运行等提示）。
pub fn show_message_box(title: &str, message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
    };
    // 标题含“失败”时使用错误图标，其余用信息图标。
    let icon = if title.contains("失败") {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    let title_w = to_wide(title);
    let message_w = to_wide(message);
    unsafe {
        let _ = MessageBoxW(
            None,
            windows::core::PCWSTR(message_w.as_ptr()),
            windows::core::PCWSTR(title_w.as_ptr()),
            MB_OK | icon,
        );
    }
}

/// 显示“是 / 否”确认框，返回是否选择“是”。
pub fn confirm_message_box(title: &str, message: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_ICONQUESTION, MB_YESNO, MessageBoxW,
    };
    let title_w = to_wide(title);
    let message_w = to_wide(message);
    let result = unsafe {
        MessageBoxW(
            None,
            windows::core::PCWSTR(message_w.as_ptr()),
            windows::core::PCWSTR(title_w.as_ptr()),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    result == IDYES
}
