// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! ek-data：本地 SQLite schema、各仓储与 profiles.json（多档案隔离）。

pub mod db;
pub mod error;
pub mod profiles;
pub mod repositories;
pub mod schema;

pub use db::{SqliteDatabase, default_database_path};
pub use error::DataError;
pub use profiles::ProfileStore;
pub use repositories::{
    AppliedVersionsRepository, AppSettingsRepository, CommitCacheRepository, ConflictRepository,
    DeviceRepository, FileCacheRepository, GameRepository, MountRepository, PlaySessionRepository,
    RestoreJournalRepository, SqliteFileHashCache, SyncTaskRepository,
};

/// 通过 rusqlite 打开内存库并执行查询，用于编译与链接验证。
pub fn sqlite_self_check() -> Result<i64, rusqlite::Error> {
    let conn = rusqlite::Connection::open_in_memory()?;
    conn.query_row("SELECT 1", [], |row| row.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_self_check_returns_one() {
        assert_eq!(sqlite_self_check().unwrap(), 1);
    }
}
