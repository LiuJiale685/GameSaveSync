// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 本地 SQLite 数据库封装（迁移自 SqliteDatabase.cs）：
//! - 始终设备本地（默认 %LOCALAPPDATA%/Everkeep/...，绝不放入云盘同步目录）；
//! - 单连接 + Mutex 串行（对应 .NET SemaphoreSlim(1,1)），WAL 模式；
//! - 打开即确保 schema 存在。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::Connection;

use crate::error::DataError;
use crate::schema;

/// 本地 SQLite 数据库。
pub struct SqliteDatabase {
    db_file_path: PathBuf,
    conn: Mutex<Connection>,
}

impl SqliteDatabase {
    /// 打开或创建数据库文件并初始化 schema。
    pub fn open(db_file_path: impl AsRef<Path>) -> Result<Self, DataError> {
        let path = db_file_path.as_ref().to_path_buf();
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)?;
            }
        }
        let conn = Connection::open(&path)?;
        Self::init(conn, path)
    }

    /// 打开内存数据库（仅测试使用）并初始化 schema。
    pub fn open_in_memory() -> Result<Self, DataError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn, PathBuf::from(":memory:"))
    }

    fn init(conn: Connection, path: PathBuf) -> Result<Self, DataError> {
        // WAL 提升并发读写体验；:memory: 下 WAL 会退化为 memory 日志模式，不影响。
        let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        schema::ensure_schema(&conn)?;
        Ok(Self {
            db_file_path: path,
            conn: Mutex::new(conn),
        })
    }

    /// 数据库文件路径。
    pub fn db_file_path(&self) -> &Path {
        &self.db_file_path
    }

    /// 串行执行一段只读/单语句操作。
    pub fn with_conn<T>(
        &self,
        action: impl FnOnce(&Connection) -> Result<T, DataError>,
    ) -> Result<T, DataError> {
        let guard = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        action(&guard)
    }

    /// 串行执行一段事务操作（异常自动回滚）。
    pub fn with_tx<T>(
        &self,
        action: impl FnOnce(&rusqlite::Transaction) -> Result<T, DataError>,
    ) -> Result<T, DataError> {
        let mut guard = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = guard.transaction()?;
        let result = action(&tx)?;
        tx.commit()?;
        Ok(result)
    }
}

/// 默认数据库路径：多档案后位于 profiles/<profileId>/state.db。
pub fn default_database_path(local_app_data: &Path, profile_id: &str) -> PathBuf {
    local_app_data
        .join("Everkeep")
        .join("profiles")
        .join(profile_id)
        .join("state.db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_creates_file_and_parent_dirs() {
        let dir = std::env::temp_dir()
            .join("ek-data-db-tests")
            .join(format!("open-{}", uuid::Uuid::new_v4().simple()));
        let db_path = dir.join("nested").join("state.db");
        {
            let db = SqliteDatabase::open(&db_path).unwrap();
            assert_eq!(db.db_file_path(), db_path.as_path());
            let one: i64 = db.with_conn(|c| Ok(c.query_row("SELECT 1", [], |r| r.get(0))?)).unwrap();
            assert_eq!(one, 1);
        }
        assert!(db_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_tx_rolls_back_on_error() {
        let db = SqliteDatabase::open_in_memory().unwrap();
        let result: Result<(), DataError> = db.with_tx(|tx| {
            tx.execute("INSERT INTO Meta (Key, Value) VALUES ('k', 'v')", [])?;
            Err(DataError::Validation("boom".to_owned()))
        });
        assert!(result.is_err());
        let count: i64 = db
            .with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM Meta WHERE Key='k'", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn default_database_path_uses_profile_dir() {
        let base = Path::new(r"C:\Users\x\AppData\Local");
        let path = default_database_path(base, "default");
        assert!(path.ends_with(Path::new("Everkeep/profiles/default/state.db")));
    }
}
