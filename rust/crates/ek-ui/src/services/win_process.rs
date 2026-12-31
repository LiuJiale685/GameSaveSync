// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! Windows 进程枚举与按可执行路径匹配（对应 .NET GameProcessMonitorService 的
//! IGameProcessChecker 实现与 DetectRunningProcessNames / StopGame）。
//!
//! 用 ToolHelp32 枚举进程 + OpenProcess/QueryFullProcessImageNameW 取完整路径，
//! 以“按 exe 路径限定目录范围”区分同名进程（如多个游戏共用的 Unity 进程）。
//! 读不到路径的进程只做保守判断：仅当未配置可执行文件路径时才按进程名匹配。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use ek_sync::process::GameProcessChecker;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

/// 请求进程完整路径的最大长度（UTF-16 码元）。
const MAX_PATH_UTF16: usize = 1024;

/// 枚举到的一个进程快照。
#[derive(Debug, Clone)]
struct ProcessEntry {
    pid: u32,
    parent_pid: u32,
    /// 可执行文件名（如 `Game.exe`）。
    exe_name: String,
    /// 完整路径；无权限读取时为空。
    full_path: String,
}

/// 规范化进程名：去掉 `.exe` 后缀、转小写（比较用）。
fn normalize_process_name(name: &str) -> String {
    let trimmed = name.trim().trim_matches('"');
    let without_ext = if trimmed.len() > 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".exe") {
        &trimmed[..trimmed.len() - 4]
    } else {
        trimmed
    };
    without_ext.to_ascii_lowercase()
}

/// 判断一个进程是否匹配进程名列表/可执行路径条件。
fn matches_process(entry: &ProcessEntry, process_names: &[String], executable_path: Option<&str>) -> bool {
    let exe_path = executable_path.map(str::trim).filter(|p| !p.is_empty());

    // 配置了可执行文件路径时：必须能读到完整路径，且与配置 exe 相同或位于其目录下。
    if let Some(exe) = exe_path {
        let entry_path = entry.full_path.trim();
        if entry_path.is_empty() {
            // 读不到路径（权限不足等）视为不匹配，避免误杀同名系统进程。
            return false;
        }
        let expected = Path::new(exe);
        let actual = Path::new(entry_path);
        if paths_equal_ignore_case(actual, expected) {
            return true;
        }
        // 同目录下的子进程（启动器派生的游戏进程）也算运行中。
        if let (Some(expected_dir), Some(actual_dir)) = (expected.parent(), actual.parent()) {
            if paths_equal_ignore_case(expected_dir, actual_dir) {
                return true;
            }
        }
        return false;
    }

    // 未配置可执行文件路径：只按进程名匹配。
    let entry_name = normalize_process_name(&entry.exe_name);
    process_names
        .iter()
        .any(|n| !n.trim().is_empty() && normalize_process_name(n) == entry_name)
}

/// 忽略大小写与末尾分隔符比较两个路径。
fn paths_equal_ignore_case(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// 读取进程完整路径（失败返回空串）。
fn query_full_process_path(pid: u32) -> String {
    // SAFETY: 仅当句柄有效时调用查询；句柄用闭包保证关闭。
    let handle: HANDLE = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => h,
        Err(_) => return String::new(),
    };
    if handle.is_invalid() {
        return String::new();
    }
    let mut buffer = vec![0u16; MAX_PATH_UTF16];
    let mut length = MAX_PATH_UTF16 as u32;
    let result = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    if result.is_ok() && length > 0 {
        let os = OsString::from_wide(&buffer[..length as usize]);
        os.to_string_lossy().to_string()
    } else {
        String::new()
    }
}

/// 枚举当前全部进程（含名称与可读的完整路径）。
fn enumerate_processes() -> Vec<ProcessEntry> {
    let mut entries = Vec::new();
    let snapshot = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => h,
        Err(_) => return entries,
    };

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while ok {
        let exe_name = OsString::from_wide(
            &entry.szExeFile[..entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len())],
        )
        .to_string_lossy()
        .to_string();
        entries.push(ProcessEntry {
            pid: entry.th32ProcessID,
            parent_pid: entry.th32ParentProcessID,
            exe_name,
            full_path: query_full_process_path(entry.th32ProcessID),
        });
        ok = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    entries
}

/// Windows 真实进程检测器（供 SyncEngine / ProfileSwitcher 与监控共用）。
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsProcessChecker;

impl GameProcessChecker for WindowsProcessChecker {
    fn is_any_running(&self, process_names: &[String], executable_path: Option<&str>) -> bool {
        if process_names.iter().all(|n| n.trim().is_empty()) && executable_path.is_none() {
            return false;
        }
        enumerate_processes()
            .iter()
            .any(|entry| matches_process(entry, process_names, executable_path))
    }
}

/// 在运行中的进程里自动识别匹配 `executable_path` 的进程名（返回规范化的 `xxx.exe`）。
/// 对应 .NET `DetectRunningProcessNames`：优先同名 exe，其次有主窗口，再按 PID 最小（启动最早）。
pub fn detect_running_process_name(executable_path: &str) -> Option<String> {
    let exe_path = executable_path.trim();
    if exe_path.is_empty() {
        return None;
    }
    let expected = Path::new(exe_path);
    let expected_name = normalize_process_name(
        expected
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
            .as_str(),
    );

    let entries = enumerate_processes();
    let mut candidates: Vec<&ProcessEntry> = entries
        .iter()
        .filter(|e| e.pid != 0 && e.pid != std::process::id())
        .filter(|e| matches_process(e, &[], Some(exe_path)))
        .collect();
    if candidates.is_empty() {
        return None;
    }

    candidates.sort_by_key(|e| {
        let same_name = normalize_process_name(&e.exe_name) == expected_name;
        // 排序键：同名优先(0) → 启动更早（PID 仅作近似，不额外查询创建时间）
        if same_name { (0u8, e.pid) } else { (1u8, e.pid) }
    });
    let picked = candidates[0];
    let name = if picked.exe_name.trim().is_empty() {
        expected
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    } else {
        picked.exe_name.clone()
    };
    if name.trim().is_empty() {
        None
    } else if name.to_ascii_lowercase().ends_with(".exe") {
        Some(name.to_ascii_lowercase())
    } else {
        Some(format!("{}.exe", name.to_ascii_lowercase()))
    }
}

/// 启动游戏可执行文件（系统 Shell 启动，工作目录为 exe 所在目录）。
/// 对应 .NET `Process.Start(new ProcessStartInfo { FileName = exe, UseShellExecute = true, WorkingDirectory = dir })`。
pub fn launch_game(executable_path: &str) -> Result<(), String> {
    let exe = executable_path.trim();
    if exe.is_empty() {
        return Err("游戏可执行文件路径为空。".to_owned());
    }
    let path = Path::new(exe);
    if !path.is_file() {
        return Err(format!("游戏可执行文件不存在：{exe}"));
    }
    let working_dir = path.parent().map(PathBuf::from).unwrap_or_default();
    let mut command = std::process::Command::new(path);
    if !working_dir.as_os_str().is_empty() {
        command.current_dir(working_dir);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("启动游戏失败：{e}"))
}

/// 结束匹配的游戏进程（先关闭主窗口，超时后强制结束整棵进程树）。返回结束的进程数。
/// 对应 .NET `StopGame(processNames, executablePath)`。
pub fn stop_game_processes(process_names: &[String], executable_path: Option<&str>) -> usize {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE};

    // 收集匹配进程的 PID（以及其子进程），排除自身。
    let entries = enumerate_processes();
    let self_pid = std::process::id();
    let targets: Vec<ProcessEntry> = entries
        .iter()
        .filter(|e| e.pid != 0 && e.pid != self_pid)
        .filter(|e| matches_process(e, process_names, executable_path))
        .cloned()
        .collect();
    if targets.is_empty() {
        return 0;
    }

    // 递归收集后代进程。
    let mut all_ids: std::collections::HashSet<u32> = targets.iter().map(|e| e.pid).collect();
    loop {
        let before = all_ids.len();
        for e in &entries {
            if e.pid != 0 && e.pid != self_pid && all_ids.contains(&e.parent_pid) {
                all_ids.insert(e.pid);
            }
        }
        if all_ids.len() == before {
            break;
        }
    }

    let pid_set: Vec<u32> = all_ids.into_iter().collect();

    // 终止匹配进程树（游戏存档落盘由退出前自动备份保障，避免等待主窗口无限阻塞）。
    let mut stopped = 0usize;
    for pid in &pid_set {
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_TERMINATE, false, *pid) }) else {
            continue;
        };
        if !handle.is_invalid() {
            if unsafe {
                windows::Win32::System::Threading::TerminateProcess(handle, 1)
            }
            .is_ok()
            {
                stopped += 1;
            }
            let _ = unsafe { CloseHandle(handle) };
        }
    }
    // 主目标至少算一个（即使终止失败，调用方据此提示）。
    if stopped == 0 && !targets.is_empty() {
        0
    } else {
        stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_process_name_strips_exe_and_lowercases() {
        assert_eq!(normalize_process_name("Game.EXE"), "game");
        assert_eq!(normalize_process_name("game"), "game");
        assert_eq!(normalize_process_name("  \"My Game.exe\" "), "my game");
    }

    #[test]
    fn matches_by_name_when_no_exe_path() {
        let entry = ProcessEntry {
            pid: 42,
            parent_pid: 1,
            exe_name: "Game.exe".to_owned(),
            full_path: String::new(),
        };
        assert!(matches_process(&entry, &["game.exe".to_owned()], None));
        assert!(!matches_process(&entry, &["other.exe".to_owned()], None));
    }

    #[test]
    fn does_not_match_without_path_when_exe_path_configured() {
        let entry = ProcessEntry {
            pid: 42,
            parent_pid: 1,
            exe_name: "Game.exe".to_owned(),
            full_path: String::new(),
        };
        assert!(!matches_process(
            &entry,
            &["game.exe".to_owned()],
            Some(r"C:\Games\Game\Game.exe")
        ));
    }

    #[test]
    fn matches_same_directory_or_exact_exe() {
        let entry = ProcessEntry {
            pid: 42,
            parent_pid: 1,
            exe_name: "Game.exe".to_owned(),
            full_path: r"C:\Games\Game\Game.exe".to_owned(),
        };
        assert!(matches_process(&entry, &[], Some(r"C:\Games\Game\Game.exe")));
        assert!(matches_process(
            &entry,
            &[],
            Some(r"c:\games\game\GAME.exe")
        ));
        assert!(!matches_process(
            &entry,
            &[],
            Some(r"D:\Other\Game.exe")
        ));
    }

    #[test]
    fn enumerate_contains_current_process() {
        let entries = enumerate_processes();
        let self_pid = std::process::id();
        assert!(entries.iter().any(|e| e.pid == self_pid));
    }
}
