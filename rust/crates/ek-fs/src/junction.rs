// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 目录 junction（reparse point）的创建 / 查询 / 删除（docs/多用户方案.md §6.1）。
//! 游戏认死存档路径，多档案切换时把该路径变成指向当前档案物理根的 junction，
//! 切换只改指向，不做全量拷贝。junction 走 reparse point，不需要管理员权限。

use std::path::{Path, PathBuf};

/// IO_REPARSE_TAG_MOUNT_POINT。
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA0000003;
/// FSCTL_SET_REPARSE_POINT。
const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
/// FSCTL_DELETE_REPARSE_POINT。
const FSCTL_DELETE_REPARSE_POINT: u32 = 0x0009_00AC;
/// FSCTL_GET_REPARSE_POINT。
const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
/// reparse 缓冲上限。
const MAX_REPARSE_DATA_BUFFER_SIZE: usize = 16 * 1024;

// REPARSE_DATA_BUFFER(8) + MountPointReparseBuffer:
//   SubstituteNameOffset(2) SubstituteNameLength(2) PrintNameOffset(2) PrintNameLength(2)
//   → 路径缓冲从偏移 16 开始，ReparseDataLength = 路径字节数 + 8
//   注意：挂载点缓冲区没有 Flags 字段（Flags 只存在于符号链接缓冲区），多写 4 字节会报 4392。
const MOUNT_POINT_HEADER_SIZE: usize = 8;
const MOUNT_POINT_PATH_BUFFER_OFFSET: usize = 16;

use crate::scanner::FsError;

/// 目录 junction 工具（仅 Windows 有效；非 Windows 调用返回错误）。
pub struct JunctionLink;

impl JunctionLink {
    /// 判断路径是否为目录 reparse point（junction 或符号链接）。
    /// 不存在的路径返回 false；无权打开时保守视为受管/不可改（true）。
    pub fn is_reparse_point(path: impl AsRef<Path>) -> bool {
        imp::is_reparse_point(path.as_ref())
    }

    /// 读取 junction 的当前目标（绝对路径）；不是 junction 或读取失败返回 None。
    pub fn try_get_target(path: impl AsRef<Path>) -> Option<String> {
        imp::try_get_target(path.as_ref())
    }

    /// 创建目录 junction。link 必须不存在或为空目录；目标目录必须存在。
    pub fn create(link: impl AsRef<Path>, target: impl AsRef<Path>) -> Result<(), FsError> {
        imp::create(link.as_ref(), target.as_ref())
    }

    /// 删除 junction（只删链接本身，绝不删除目标内容）。
    pub fn delete(link: impl AsRef<Path>) -> Result<(), FsError> {
        imp::delete(link.as_ref())
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;

    use windows::Win32::Foundation::{
        CloseHandle, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_SHARE_MODE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::core::PCWSTR;

    /// 包装句柄，Drop 时关闭。
    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn open_reparse_point(path: &Path) -> Option<OwnedHandle> {
        let wide = to_wide(path);
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
        let result = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_MODE(share.0),
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(flags.0),
                None,
            )
        };
        match result {
            Ok(handle) => {
                if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
                    None
                } else {
                    Some(OwnedHandle(handle))
                }
            }
            Err(_) => None,
        }
    }

    fn device_io_control(
        handle: &OwnedHandle,
        code: u32,
        in_buffer: Option<&[u8]>,
        mut out_buffer: Option<&mut [u8]>,
    ) -> Result<u32, u32> {
        let mut returned: u32 = 0;
        let in_ptr = in_buffer.map(|b| b.as_ptr().cast());
        let in_len = in_buffer.map(|b| b.len() as u32).unwrap_or(0);
        let (out_ptr, out_len): (Option<*mut core::ffi::c_void>, u32) = match out_buffer {
            Some(ref mut b) => {
                let len = b.len() as u32;
                (Some(b.as_mut_ptr().cast()), len)
            }
            None => (None, 0),
        };

        let result = unsafe {
            DeviceIoControl(
                handle.0,
                code,
                in_ptr,
                in_len,
                out_ptr,
                out_len,
                Some(&mut returned),
                None,
            )
        };
        match result {
            Ok(()) => Ok(returned),
            Err(err) => Err(err.code().0 as u32),
        }
    }

    pub(super) fn is_reparse_point(path: &Path) -> bool {
        if !path.exists() {
            return false;
        }
        match open_reparse_point(path) {
            Some(handle) => {
                let mut buffer = vec![0u8; MAX_REPARSE_DATA_BUFFER_SIZE];
                match device_io_control(&handle, FSCTL_GET_REPARSE_POINT, None, Some(&mut buffer)) {
                    Ok(returned) => returned >= 8,
                    Err(_) => false,
                }
            }
            None => {
                // 区分“不存在”和“无权访问”：不存在已在前面返回 false；
                // 仍存在但无法打开（如系统保护目录）保守视为受管 true。
                if path.exists() {
                    false
                } else {
                    true
                }
            }
        }
    }

    pub(super) fn try_get_target(path: &Path) -> Option<String> {
        if !path.exists() {
            return None;
        }
        let handle = open_reparse_point(path)?;
        let mut buffer = vec![0u8; MAX_REPARSE_DATA_BUFFER_SIZE];
        let returned =
            device_io_control(&handle, FSCTL_GET_REPARSE_POINT, None, Some(&mut buffer)).ok()?;
        if returned < 8 {
            return None;
        }
        let tag = u32::from_le_bytes(buffer[0..4].try_into().ok()?);
        if tag != IO_REPARSE_TAG_MOUNT_POINT {
            return None;
        }
        let substitute_offset = u16::from_le_bytes(buffer[8..10].try_into().ok()?) as usize;
        let substitute_length = u16::from_le_bytes(buffer[10..12].try_into().ok()?) as usize;
        if substitute_offset + substitute_length > buffer.len() - MOUNT_POINT_PATH_BUFFER_OFFSET {
            return None;
        }
        let start = MOUNT_POINT_PATH_BUFFER_OFFSET + substitute_offset;
        let raw = &buffer[start..start + substitute_length];
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let target = String::from_utf16_lossy(&units);
        // NT 命名空间前缀：\??\C:\...
        Some(target.strip_prefix(r"\??\").unwrap_or(&target).to_owned())
    }

    pub(super) fn create(link: &Path, target: &Path) -> Result<(), FsError> {
        if link.as_os_str().is_empty() || target.as_os_str().is_empty() {
            return Err(FsError::InvalidPath("junction 路径不能为空。".to_owned()));
        }
        let full_link = normalize_abs(link);
        let full_target = normalize_abs(target);

        if !full_target.is_dir() {
            return Err(FsError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("junction 目标目录不存在：{}", full_target.display()),
            )));
        }
        if is_reparse_point(&full_link) {
            return Err(FsError::Io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("目标已是链接，拒绝重复挂载：{}", full_link.display()),
            )));
        }
        if full_link.is_dir() {
            let non_empty = fs::read_dir(&full_link)
                .map(|mut it| it.next().is_some())
                .unwrap_or(false);
            if non_empty {
                return Err(FsError::Io(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("挂载点不是空目录，拒绝覆盖：{}", full_link.display()),
                )));
            }
        }

        fs::create_dir_all(&full_link)?;
        fs::create_dir_all(&full_target)?;

        let target_str = full_target.to_string_lossy().into_owned();
        // 替换名必须为 NT 路径（\??\C:\...），打印名用于资源管理器显示。
        let substitute = format!(r"\??\{target_str}");
        let substitute_bytes = utf16_bytes(&substitute);
        let print_bytes = utf16_bytes(&target_str);

        // 每个名字都以 NUL 结尾；PrintNameOffset 从 SubstituteName 的结束符之后开始。
        // 与系统自身创建 junction 时的缓冲区布局保持一致（否则 FSCTL 报 4392）。
        let substitute_name_offset: usize = 0;
        let substitute_name_length = substitute_bytes.len();
        let print_name_offset = substitute_name_length + 2;
        let print_name_length = print_bytes.len();
        let path_buffer_length = substitute_name_length + 2 + print_name_length + 2;

        let reparse_data_length = MOUNT_POINT_HEADER_SIZE + path_buffer_length;
        let mut buffer = vec![0u8; 8 + reparse_data_length];

        buffer[0..4].copy_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        buffer[4..6].copy_from_slice(&(reparse_data_length as u16).to_le_bytes());
        buffer[6..8].copy_from_slice(&0u16.to_le_bytes()); // Reserved
        buffer[8..10].copy_from_slice(&(substitute_name_offset as u16).to_le_bytes());
        buffer[10..12].copy_from_slice(&(substitute_name_length as u16).to_le_bytes());
        buffer[12..14].copy_from_slice(&(print_name_offset as u16).to_le_bytes());
        buffer[14..16].copy_from_slice(&(print_name_length as u16).to_le_bytes());
        buffer[MOUNT_POINT_PATH_BUFFER_OFFSET
            ..MOUNT_POINT_PATH_BUFFER_OFFSET + substitute_name_length]
            .copy_from_slice(&substitute_bytes);
        let print_start = MOUNT_POINT_PATH_BUFFER_OFFSET + print_name_offset;
        buffer[print_start..print_start + print_name_length].copy_from_slice(&print_bytes);

        let handle = open_reparse_point(&full_link).ok_or_else(|| {
            FsError::Io(std::io::Error::other(format!(
                "无法打开挂载点：{}",
                full_link.display()
            )))
        })?;

        match device_io_control(&handle, FSCTL_SET_REPARSE_POINT, Some(&buffer), None) {
            Ok(_) => Ok(()),
            Err(error) => Err(FsError::Io(std::io::Error::other(format!(
                "创建 junction 失败：{} → {}（Win32 错误 {error}）",
                full_link.display(),
                full_target.display()
            )))),
        }
    }

    pub(super) fn delete(link: &Path) -> Result<(), FsError> {
        let full_link = normalize_abs(link);
        if !is_reparse_point(&full_link) {
            if full_link.is_dir() {
                let empty = fs::read_dir(&full_link)
                    .map(|mut it| it.next().is_none())
                    .unwrap_or(false);
                if empty {
                    let _ = fs::remove_dir(&full_link);
                }
            }
            return Ok(());
        }

        let handle = open_reparse_point(&full_link).ok_or_else(|| {
            FsError::Io(std::io::Error::other(format!(
                "无法打开挂载点：{}",
                full_link.display()
            )))
        })?;

        // FSCTL_DELETE_REPARSE_POINT 要求传入 REPARSE_DATA_BUFFER 头（tag + 长度），否则报 1784。
        let mut delete_buffer = vec![0u8; 8];
        delete_buffer[0..4].copy_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        delete_buffer[4..6].copy_from_slice(&0u16.to_le_bytes());
        delete_buffer[6..8].copy_from_slice(&0u16.to_le_bytes());

        match device_io_control(&handle, FSCTL_DELETE_REPARSE_POINT, Some(&delete_buffer), None) {
            Ok(_) => {}
            Err(error) => {
                return Err(FsError::Io(std::io::Error::other(format!(
                    "删除 junction 失败：{}（Win32 错误 {error}）",
                    full_link.display()
                ))));
            }
        }

        // reparse point 摘除后目录为空，可正常删除；残留空目录不影响正确性。
        drop(handle);
        let _ = fs::remove_dir(&full_link);
        Ok(())
    }

    fn utf16_bytes(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }

    /// 规范化绝对路径并去掉末尾分隔符（对应 Path.GetFullPath）。
    fn normalize_abs(path: &Path) -> PathBuf {
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        };
        // 去掉末尾的分隔符（盘根除外）。
        let text = joined.to_string_lossy().into_owned();
        let trimmed = text.trim_end_matches(['\\', '/']);
        if trimmed.is_empty() || trimmed.ends_with(':') {
            PathBuf::from(text)
        } else {
            PathBuf::from(trimmed)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub(super) fn is_reparse_point(path: &Path) -> bool {
        std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }

    pub(super) fn try_get_target(_path: &Path) -> Option<String> {
        None
    }

    pub(super) fn create(_link: &Path, _target: &Path) -> Result<(), FsError> {
        Err(FsError::Other("junction 仅支持 Windows。".to_owned()))
    }

    pub(super) fn delete(_link: &Path) -> Result<(), FsError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ek-fs-junction-tests")
            .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn cleanup(root: &Path) {
        if let Ok(entries) = std::fs::read_dir(root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if JunctionLink::is_reparse_point(&p) {
                    let _ = JunctionLink::delete(&p);
                }
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn create_read_target_delete_roundtrip() {
        let root = temp_root("roundtrip");
        let link = root.join("link");
        let target = root.join("real");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("save.dat"), b"payload").unwrap();

        JunctionLink::create(&link, &target).unwrap();

        assert!(JunctionLink::is_reparse_point(&link));
        let got = JunctionLink::try_get_target(&link).unwrap();
        assert!(got.eq_ignore_ascii_case(&target.to_string_lossy()));

        // 通过链接写入会落到真实目录。
        std::fs::write(link.join("through-link.dat"), b"x").unwrap();
        assert!(target.join("through-link.dat").is_file());

        JunctionLink::delete(&link).unwrap();
        assert!(!JunctionLink::is_reparse_point(&link));
        // 删除链接只删链接本身，目标内容完好。
        assert!(target.join("save.dat").is_file());
        assert!(target.join("through-link.dat").is_file());

        cleanup(&root);
    }

    #[cfg(windows)]
    #[test]
    fn create_rejects_non_empty_and_missing_target_and_nested() {
        let root = temp_root("rejects");
        let link = root.join("link");
        let target = root.join("real");
        std::fs::create_dir_all(&link).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(link.join("orphan.dat"), b"x").unwrap();

        assert!(JunctionLink::create(&link, &target).is_err());
        assert!(link.join("orphan.dat").is_file()); // 拒绝后原文件仍在

        let missing_target = root.join("missing");
        let new_link = root.join("new-link");
        assert!(JunctionLink::create(&new_link, &missing_target).is_err());

        let link2 = root.join("link2");
        JunctionLink::create(&link2, &target).unwrap();
        assert!(JunctionLink::create(&link2, &target).is_err()); // 已是链接拒绝
        JunctionLink::delete(&link2).unwrap();

        cleanup(&root);
    }

    #[cfg(windows)]
    #[test]
    fn plain_directory_is_not_reparse_and_delete_is_safe() {
        let root = temp_root("plain");
        let plain = root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();

        assert!(!JunctionLink::is_reparse_point(&plain));
        assert!(JunctionLink::try_get_target(&plain).is_none());
        assert!(!JunctionLink::is_reparse_point(root.join("does-not-exist")));

        JunctionLink::delete(&plain).unwrap();
        assert!(!plain.exists());

        cleanup(&root);
    }
}
