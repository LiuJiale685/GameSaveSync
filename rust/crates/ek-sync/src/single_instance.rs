// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 单实例互斥（安全原则 8）：按「仓库路径 + 档案」区分，同一 (仓库, 档案) 只允许一个实例。
//! 名称 = SHA256(仓库路径) 前 16 位 + "_" + 档案 ID。

/// 单实例保护句柄：持有期间互斥体有效；Drop 时释放。
#[derive(Debug)]
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: Option<isize>,
    name: String,
}

impl SingleInstanceGuard {
    /// 互斥体名称（仓库路径 + 档案）。
    pub fn mutex_name(repo_path: &str, profile_id: &str) -> String {
        let hash = ek_core::json::sha256_hex(repo_path.to_ascii_lowercase().as_bytes());
        let short: String = hash.chars().take(16).collect();
        format!("Everkeep-{short}-{profile_id}")
    }

    /// 尝试获得单实例锁；已有实例在运行则返回 Err。
    pub fn try_acquire(repo_path: &str, profile_id: &str) -> Result<Self, String> {
        let name = Self::mutex_name(repo_path, profile_id);
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
            use windows::Win32::System::Threading::CreateMutexW;
            use windows::core::PCWSTR;

            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            // 不要求所有权（bInitialOwner = false），用 GetLastError 判断是否已存在
            let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) };
            match handle {
                Ok(handle) => {
                    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
                    if already_exists {
                        unsafe {
                            let _ = windows::Win32::Foundation::CloseHandle(handle);
                        }
                        Err(format!("已有 Everkeep 实例正在运行（{name}）。"))
                    } else {
                        // 以裸句柄保存，避免 windows::HANDLE 不满足 Send/Sync 约束。
                        Ok(Self {
                            handle: Some(handle.0 as isize),
                            name,
                        })
                    }
                }
                Err(err) => Err(format!("创建单实例互斥体失败：{err}")),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = repo_path;
            Ok(Self { name })
        }
    }

    /// 互斥体名称。
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if let Some(raw) = self.handle.take() {
                unsafe {
                    let _ = windows::Win32::Foundation::CloseHandle(
                        windows::Win32::Foundation::HANDLE(raw as *mut core::ffi::c_void),
                    );
                }
            }
        }
    }
}
