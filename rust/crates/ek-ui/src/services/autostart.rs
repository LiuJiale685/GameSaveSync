// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 开机自启动（对应 .NET AutoStartService.cs）：
//! 写入/删除 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `Everkeep` 值。
//! 默认关闭，失败会向上抛出错误由界面提示。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

/// Run 键路径。
const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// 注册表值名。
const VALUE_NAME: &str = "Everkeep";

/// 转 UTF-16 并追加 NUL 结尾。
fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// 打开 Run 键。失败返回 None。
fn open_run_key(write: bool) -> Option<HKEY> {
    let path = to_wide(RUN_KEY_PATH);
    let mut key = HKEY::default();
    let access = if write {
        KEY_SET_VALUE
    } else {
        KEY_QUERY_VALUE
    };
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(path.as_ptr()),
            None,
            access,
            &mut key,
        )
    };
    if result == ERROR_SUCCESS { Some(key) } else { None }
}

/// 是否已开启开机自启动。
pub fn is_enabled() -> bool {
    let Some(key) = open_run_key(false) else {
        return false;
    };
    let name = to_wide(VALUE_NAME);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut data_len = 0u32;
    let read_len = unsafe {
        RegQueryValueExW(
            key,
            windows::core::PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut data_len),
        )
    };
    if read_len != ERROR_SUCCESS || data_len == 0 || value_type != REG_SZ {
        let _ = unsafe { RegCloseKey(key) };
        return false;
    }
    let mut buffer = vec![0u16; (data_len as usize / 2).max(1)];
    let result = unsafe {
        RegQueryValueExW(
            key,
            windows::core::PCWSTR(name.as_ptr()),
            None,
            None,
            Some(buffer.as_mut_ptr() as *mut u8),
            Some(&mut data_len),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    if result != ERROR_SUCCESS {
        return false;
    }
    let text = String::from_utf16_lossy(&buffer);
    !text.trim_matches('\0').trim().is_empty()
}

/// 开启/关闭开机自启动。开启时写入 `"<当前 exe 路径>"`，关闭时删除值（缺失不报错）。
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    let key = open_run_key(true).ok_or_else(|| "无法打开注册表 Run 键。".to_owned())?;
    let name = to_wide(VALUE_NAME);

    let result = if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("无法确定当前程序路径：{e}"))?;
        let exe_text = exe.to_string_lossy();
        let quoted = format!("\"{}\"", exe_text);
        let data = to_wide(&quoted);
        unsafe {
            RegSetValueExW(
                key,
                windows::core::PCWSTR(name.as_ptr()),
                None,
                REG_SZ,
                Some(std::slice::from_raw_parts(
                    data.as_ptr() as *const u8,
                    data.len() * 2,
                )),
            )
        }
    } else {
        unsafe { RegDeleteValueW(key, windows::core::PCWSTR(name.as_ptr())) }
    };
    let _ = unsafe { RegCloseKey(key) };

    if result != ERROR_SUCCESS {
        // 关闭时值本来就不存在（ERROR_FILE_NOT_FOUND=2）视为成功。
        if !enabled && result.0 == 2 {
            return Ok(());
        }
        return Err(format!(
            "{}开机自启动失败（错误码 {}）。",
            if enabled { "设置" } else { "取消" },
            result.0
        ));
    }
    Ok(())
}
