// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 存档目录文件监控（方案 §5.7 / 6.1 语义）：
//! notify crate 快速感知 + Dirty 标记 + 回调；遗漏事件由上层定时扫描补偿。
//! 本类只负责“快速标记”，不保证完整；防抖交给上层。

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

use crate::scanner::FsError;

/// 存档目录监听器。
pub struct SaveDirectoryWatcher {
    dirty: Arc<Mutex<HashSet<String>>>,
    healthy: Arc<AtomicBool>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    root_path: std::path::PathBuf,
}

impl SaveDirectoryWatcher {
    /// 在指定存档目录上启动监听。
    pub fn new(
        save_path: impl AsRef<Path>,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, FsError> {
        let root = save_path.as_ref().to_path_buf();
        let dirty: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let healthy = Arc::new(AtomicBool::new(true));

        let dirty_cb = Arc::clone(&dirty);
        let healthy_cb = Arc::clone(&healthy);
        let callback = Arc::new(on_change);

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            match res {
                Ok(_event) => {
                    if let Ok(mut set) = dirty_cb.lock() {
                        // MVP 策略：任何事件都把整个目录标记为“有变化”。
                        set.insert("*".to_owned());
                    }
                    callback();
                }
                Err(_) => {
                    // 缓冲区溢出等错误：标记全目录 Dirty，并标记不健康等待上层补偿扫描。
                    healthy_cb.store(false, Ordering::SeqCst);
                    if let Ok(mut set) = dirty_cb.lock() {
                        set.insert("*".to_owned());
                    }
                    callback();
                }
            }
        })
        .map_err(|e| FsError::Other(format!("创建目录监听失败: {e}")))?;

        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(|e| FsError::Other(format!("监听目录失败: {e}")))?;

        Ok(Self {
            dirty,
            healthy,
            watcher: Mutex::new(Some(watcher)),
            root_path: root,
        })
    }

    /// 监听根路径。
    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    /// 监听是否正常工作（Error 后可能失效，需依赖定时扫描）。
    pub fn is_healthy(&self) -> bool {
        self.healthy.load(Ordering::SeqCst)
            && self
                .watcher
                .lock()
                .map(|w| w.is_some())
                .unwrap_or(false)
    }

    /// 是否存在待处理的 Dirty 标记。
    pub fn has_dirty(&self) -> bool {
        self.dirty.lock().map(|s| !s.is_empty()).unwrap_or(false)
    }

    /// 取走当前 Dirty 标记集合并清空。
    pub fn drain_dirty(&self) -> Vec<String> {
        match self.dirty.lock() {
            Ok(mut set) => {
                let list: Vec<String> = set.iter().cloned().collect();
                set.clear();
                list
            }
            Err(_) => Vec::new(),
        }
    }

    /// 主动标记 dirty（用于上层触发重扫）。
    pub fn mark_dirty(&self, key: &str) {
        if let Ok(mut set) = self.dirty.lock() {
            set.insert(key.to_owned());
        }
    }
}

impl Drop for SaveDirectoryWatcher {
    fn drop(&mut self) {
        self.healthy.store(false, Ordering::SeqCst);
        if let Ok(mut guard) = self.watcher.lock() {
            // 释放 watcher 停止监听。
            *guard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    #[test]
    fn watcher_marks_dirty_on_file_change() {
        let dir = std::env::temp_dir()
            .join("ek-fs-watcher-tests")
            .join(format!("smoke-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        let watcher = SaveDirectoryWatcher::new(&dir, move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();

        assert!(watcher.is_healthy());
        assert!(!watcher.has_dirty());

        std::fs::write(dir.join("save.dat"), b"payload").unwrap();

        // 宽松超时防偶发失败（Windows 文件系统事件有延迟）。
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !watcher.has_dirty() {
            std::thread::sleep(Duration::from_millis(50));
        }

        assert!(watcher.has_dirty(), "写入文件后应标记 dirty");
        assert!(hits.load(Ordering::SeqCst) > 0, "应触发回调");
        let drained = watcher.drain_dirty();
        assert_eq!(drained, vec!["*".to_owned()]);
        assert!(!watcher.has_dirty());

        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
