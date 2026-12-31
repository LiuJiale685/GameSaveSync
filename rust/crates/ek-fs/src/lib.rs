// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-fs：扫描、SHA256、目录监听与 junction（Win32）。

pub mod hasher;
pub mod junction;
pub mod scanner;
pub mod watcher;

pub use hasher::FileHasher;
pub use junction::JunctionLink;
pub use scanner::{FileScanner, FsError, ScannedFile};
pub use watcher::SaveDirectoryWatcher;
