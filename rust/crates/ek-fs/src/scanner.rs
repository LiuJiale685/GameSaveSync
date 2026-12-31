// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 存档目录扫描器（方案 §9 / T16）：
//! 递归扫描存档目录，产出规范相对路径文件列表。
//! - 不跟随符号链接 / Reparse Point（Win32 属性 + symlink_metadata 双保险）。
//! - 拒绝越界与路径穿越。
//! - 不可访问文件跳过不整体失败。
//! - 按 relative_path 字节序排序。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ek_core::path as ek_path;
use thiserror::Error;

/// 扫描错误。
#[derive(Debug, Error)]
pub enum FsError {
    /// IO 错误。
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    /// 路径非法。
    #[error("路径非法: {0}")]
    InvalidPath(String),
    /// 其他文件系统错误。
    #[error("{0}")]
    Other(String),
}

/// 扫描到的文件条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    /// 相对存档根的规范路径（'/' 分隔）。
    pub relative_path: String,
    /// 完整物理路径。
    pub full_path: PathBuf,
    /// 文件大小（字节）。
    pub size: u64,
    /// 最后写入时间（UTC）。
    pub last_write_utc: SystemTime,
}

/// 存档目录扫描器。
pub struct FileScanner;

impl FileScanner {
    /// 扫描存档目录。目录不存在时返回空列表。
    pub fn scan(save_path: impl AsRef<Path>) -> Result<Vec<ScannedFile>, FsError> {
        let root = save_path.as_ref();
        if !root.is_dir() {
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        walk(root, root, &mut result);
        result.sort_by(|a, b| a.relative_path.as_bytes().cmp(b.relative_path.as_bytes()));
        Ok(result)
    }
}

/// 递归遍历目录；跳过 ReparsePoint 与不可访问项。
fn walk(root: &Path, dir: &Path, out: &mut Vec<ScannedFile>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return, // 不可访问目录跳过，不整体失败
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();

        // 不跟随符号链接/junction：Win32 属性 + symlink_metadata 双保险。
        if is_reparse_point(&path) {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }

        if meta.is_dir() {
            walk(root, &path, out);
            continue;
        }
        if !meta.is_file() {
            continue;
        }

        // 双重保险：最终路径必须仍在根下。
        if !ek_path::is_under_root(&path.to_string_lossy(), &root.to_string_lossy()) {
            continue;
        }

        let relative = match path.strip_prefix(root) {
            Ok(rel) => rel,
            Err(_) => continue,
        };
        let normalized = match ek_path::normalize(&relative.to_string_lossy()) {
            Ok(n) => n,
            Err(_) => continue, // 非规范命名文件不进入清单
        };

        let size = meta.len();
        let last_write_utc = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let full_path = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());

        out.push(ScannedFile {
            relative_path: normalized,
            full_path,
            size,
            last_write_utc,
        });
    }
}

/// 判断路径是否为 ReparsePoint（Windows 用 Win32 属性，其他平台按符号链接）。
#[cfg(windows)]
pub(crate) fn is_reparse_point(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW};
    use windows::core::PCWSTR;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == u32::MAX {
        // 路径不存在或无法访问：退化到 symlink_metadata。
        return fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
    }
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

#[cfg(not(windows))]
pub(crate) fn is_reparse_point(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ek-fs-scanner-tests")
            .join(format!("{tag}-{}", uuid_simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn uuid_simple() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!("{t:x}-{n:x}")
    }

    #[test]
    fn scan_recursive_and_sorted() {
        let root = temp_root("recursive");
        fs::create_dir_all(root.join("sub").join("deep")).unwrap();
        fs::write(root.join("b.sav"), b"bb").unwrap();
        fs::write(root.join("a.sav"), b"a").unwrap();
        fs::write(root.join("sub").join("c.dat"), b"ccc").unwrap();
        fs::write(root.join("sub").join("deep").join("d.bin"), b"dddd").unwrap();

        let files = FileScanner::scan(&root).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(paths, vec!["a.sav", "b.sav", "sub/c.dat", "sub/deep/d.bin"]);
        assert_eq!(files[0].size, 1);
        assert_eq!(files[2].size, 3);
        assert!(files[0].full_path.is_absolute());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_missing_directory_returns_empty() {
        let missing = std::env::temp_dir().join("ek-fs-scanner-tests").join("definitely-missing-xyz");
        let files = FileScanner::scan(&missing).unwrap();
        assert!(files.is_empty());
    }

    #[test]
    fn scan_skips_junction_and_symlink() {
        let root = temp_root("skip-junction");
        let outside = temp_root("outside");
        fs::write(outside.join("escape.txt"), b"outside").unwrap();
        fs::write(root.join("inside.txt"), b"inside").unwrap();

        #[cfg(windows)]
        {
            let link = root.join("linked-dir");
            crate::junction::JunctionLink::create(&link, &outside).unwrap();
            let files = FileScanner::scan(&root).unwrap();
            let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
            assert_eq!(paths, vec!["inside.txt"]);
            crate::junction::JunctionLink::delete(&link).unwrap();
        }
        #[cfg(not(windows))]
        {
            let _ = &outside;
        }

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn scan_normalizes_relative_paths() {
        let root = temp_root("normalize");
        fs::create_dir_all(root.join("Saves")).unwrap();
        fs::write(root.join("Saves").join("slot 1.sav"), b"x").unwrap();

        let files = FileScanner::scan(&root).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relative_path, "Saves/slot 1.sav");
        assert!(!files[0].relative_path.contains('\\'));

        let _ = fs::remove_dir_all(&root);
    }
}
