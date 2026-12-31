// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 原生文件/文件夹选择对话框（对应 .NET `OpenFileDialog` / `FolderBrowserDialog` 的 WPF 内置实现）。
//! 这里用 Win32 `GetOpenFileNameW` 与 `SHBrowseForFolderW`，不额外引入 crate。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

/// 选择单个文件（返回完整路径；取消返回 None）。
pub fn pick_file(title: &str, filter_label: &str, filter_pattern: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };

    let title_wide = to_wide(title);
    let filter = format!("{filter_label} ({filter_pattern})\0{filter_pattern}\0\0");
    let filter_wide: Vec<u16> = filter.encode_utf16().collect();
    let mut buffer = vec![0u16; 1024];

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrFilter: windows::core::PCWSTR(filter_wide.as_ptr()),
        lpstrTitle: windows::core::PCWSTR(title_wide.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if !ok.as_bool() {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let path = OsString::from_wide(&buffer[..end]);
    Some(PathBuf::from(path))
}

/// 选择头像图片（png/jpg/jpeg/bmp/ico）。
pub fn pick_image_file(title: &str) -> Option<PathBuf> {
    pick_file(
        title,
        "图片文件",
        "*.png;*.jpg;*.jpeg;*.bmp;*.ico",
    )
}

/// 选择文件夹（返回目录路径；取消返回 None）。
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{
        BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
        SHGetPathFromIDListW,
    };

    let title_wide = to_wide(title);
    let mut display = vec![0u16; 260];
    let browse = BROWSEINFOW {
        lpszTitle: windows::core::PCWSTR(title_wide.as_ptr()),
        pszDisplayName: windows::core::PWSTR(display.as_mut_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..Default::default()
    };
    let pidl = unsafe { SHBrowseForFolderW(&browse) };
    if pidl.is_null() {
        return None;
    }
    let mut path_buf = [0u16; 260];
    let ok = unsafe { SHGetPathFromIDListW(pidl, &mut path_buf) };
    // 释放 PIDL（CoTaskMemFree）。
    unsafe {
        windows::Win32::System::Com::CoTaskMemFree(Some(pidl as *const std::ffi::c_void));
    }
    if !ok.as_bool() {
        return None;
    }
    let end = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
    let path = OsString::from_wide(&path_buf[..end]);
    Some(PathBuf::from(path))
}

/// 字符串转 UTF-16（无 NUL）。
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
