// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 本地 SQLite schema（迁移自 .NET Schema.cs，协议 v2 字段名保持 camelCase 语义）。
//! 本机数据库只保存设备本地数据，绝不放入云盘同步目录。

use rusqlite::Connection;

use crate::error::DataError;

/// 本地数据库 schema 版本（对应 .NET Schema.CurrentVersion = 3）。
pub const CURRENT_VERSION: i32 = 3;

/// 建表与增量迁移语句（幂等）。
const STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS Meta (
        Key TEXT PRIMARY KEY,
        Value TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS Devices (
        DeviceId TEXT PRIMARY KEY,
        DeviceName TEXT NOT NULL,
        CreatedAt TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS Games (
        GameId TEXT PRIMARY KEY,
        Name TEXT NOT NULL,
        ProcessNames TEXT NOT NULL DEFAULT '',
        ExecutablePath TEXT NOT NULL DEFAULT '',
        AutoBackup INTEGER NOT NULL DEFAULT 1,
        AutoRestore INTEGER NOT NULL DEFAULT 1,
        Hidden INTEGER NOT NULL DEFAULT 0,
        CreatedAt TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS GamePaths (
        GameId TEXT NOT NULL,
        DeviceId TEXT NOT NULL,
        SavePath TEXT NOT NULL,
        PRIMARY KEY (GameId, DeviceId)
    )",
    "CREATE TABLE IF NOT EXISTS Commits (
        CommitId TEXT PRIMARY KEY,
        GameId TEXT NOT NULL,
        DeviceId TEXT NOT NULL,
        ManifestHash TEXT NOT NULL,
        ParentIds TEXT NOT NULL,
        CreatedAtUtc TEXT NOT NULL,
        Message TEXT,
        LocalOrigin INTEGER NOT NULL DEFAULT 0
    )",
    "CREATE INDEX IF NOT EXISTS IX_Commits_Game ON Commits(GameId)",
    "CREATE TABLE IF NOT EXISTS Snapshots (
        SnapshotId TEXT PRIMARY KEY,
        GameId TEXT NOT NULL,
        ManifestHash TEXT NOT NULL,
        CreatedAt TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS FileCache (
        GameId TEXT NOT NULL,
        RelativePath TEXT NOT NULL,
        Size INTEGER NOT NULL,
        LastWriteUtc TEXT NOT NULL,
        Sha256 TEXT NOT NULL,
        PRIMARY KEY (GameId, RelativePath)
    )",
    "CREATE TABLE IF NOT EXISTS SyncTasks (
        TaskId TEXT PRIMARY KEY,
        GameId TEXT NOT NULL,
        TaskType INTEGER NOT NULL,
        Status INTEGER NOT NULL,
        Payload TEXT,
        RetryCount INTEGER NOT NULL DEFAULT 0,
        CreatedAt TEXT NOT NULL,
        UpdatedAt TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS IX_SyncTasks_Status ON SyncTasks(Status)",
    "CREATE TABLE IF NOT EXISTS AppliedVersions (
        GameId TEXT PRIMARY KEY,
        LastAppliedCommitId TEXT NOT NULL,
        ManifestHash TEXT NOT NULL,
        AppliedAt TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS Conflicts (
        ConflictId TEXT PRIMARY KEY,
        GameId TEXT NOT NULL,
        LocalCommitId TEXT,
        RemoteCommitIds TEXT NOT NULL,
        Status INTEGER NOT NULL,
        CreatedAt TEXT NOT NULL,
        ResolvedAt TEXT
    )",
    "CREATE TABLE IF NOT EXISTS RestoreJournals (
        RestoreId TEXT PRIMARY KEY,
        GameId TEXT NOT NULL,
        TargetCommitId TEXT NOT NULL,
        Status INTEGER NOT NULL,
        JournalPath TEXT NOT NULL,
        CreatedAt TEXT NOT NULL,
        UpdatedAt TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS PlaySessions (
        SessionId TEXT PRIMARY KEY NOT NULL,
        GameId TEXT NOT NULL,
        StartedAt TEXT NOT NULL,
        EndedAt TEXT,
        LastSeenAt TEXT NOT NULL,
        EndReason INTEGER NOT NULL DEFAULT 0,
        DurationSeconds INTEGER NOT NULL DEFAULT 0,
        IsImported INTEGER NOT NULL DEFAULT 0
    )",
    "CREATE INDEX IF NOT EXISTS IX_PlaySessions_Game ON PlaySessions(GameId)",
    "CREATE INDEX IF NOT EXISTS IX_PlaySessions_Started ON PlaySessions(StartedAt)",
    "CREATE TABLE IF NOT EXISTS Mounts (
        ProfileId TEXT NOT NULL,
        GameId TEXT NOT NULL,
        GamePath TEXT NOT NULL,
        TargetPath TEXT NOT NULL,
        Strategy INTEGER NOT NULL DEFAULT 0,
        OwnerToken TEXT NOT NULL DEFAULT '',
        CreatedAt TEXT NOT NULL,
        PRIMARY KEY (ProfileId, GameId)
    )",
];

/// 旧库增量迁移列：(表, 列, ALTER 语句)。
const ENSURE_COLUMNS: &[(&str, &str, &str)] = &[
    (
        "Games",
        "ExecutablePath",
        "ALTER TABLE Games ADD COLUMN ExecutablePath TEXT NOT NULL DEFAULT ''",
    ),
    (
        "Games",
        "Hidden",
        "ALTER TABLE Games ADD COLUMN Hidden INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "PlaySessions",
        "IsImported",
        "ALTER TABLE PlaySessions ADD COLUMN IsImported INTEGER NOT NULL DEFAULT 0",
    ),
];

/// 创建/补齐本地数据库结构并记录 schemaVersion。
pub fn ensure_schema(conn: &Connection) -> Result<(), DataError> {
    for statement in STATEMENTS {
        conn.execute_batch(statement)?;
    }
    for (table, column, alter_sql) in ENSURE_COLUMNS {
        ensure_column(conn, table, column, alter_sql)?;
    }

    let existing: Option<String> = conn
        .query_row(
            "SELECT Value FROM Meta WHERE Key = 'schemaVersion'",
            [],
            |row| row.get(0),
        )
        .ok();

    let version_text = CURRENT_VERSION.to_string();
    match existing {
        None => {
            conn.execute(
                "INSERT INTO Meta (Key, Value) VALUES ('schemaVersion', ?1)",
                [&version_text],
            )?;
        }
        Some(current) if current != version_text => {
            // 旧库升级：表结构已通过 CREATE TABLE IF NOT EXISTS 幂等补齐。
            conn.execute(
                "UPDATE Meta SET Value = ?1 WHERE Key = 'schemaVersion'",
                [&version_text],
            )?;
        }
        Some(_) => {}
    }
    Ok(())
}

/// 列不存在时执行 ALTER TABLE（幂等）。
fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    alter_sql: &str,
) -> Result<(), DataError> {
    let count: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
        [column],
        |row| row.get(0),
    )?;
    if count == 0 {
        conn.execute_batch(alter_sql)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_schema_is_idempotent_and_sets_version() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        ensure_schema(&conn).unwrap();

        let version: String = conn
            .query_row(
                "SELECT Value FROM Meta WHERE Key = 'schemaVersion'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, CURRENT_VERSION.to_string());

        // 全部表都可查询。
        for table in [
            "Devices", "Games", "GamePaths", "Commits", "Snapshots", "FileCache",
            "SyncTasks", "AppliedVersions", "Conflicts", "RestoreJournals", "PlaySessions", "Mounts",
        ] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 0, "{table} 应为空表");
        }
        let meta_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM Meta WHERE Key = 'schemaVersion'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(meta_count, 1);
    }

    #[test]
    fn ensure_schema_adds_missing_columns_to_legacy_tables() {
        let conn = Connection::open_in_memory().unwrap();
        // 模拟老版本 Games 缺少 ExecutablePath/Hidden，PlaySessions 缺少 IsImported。
        conn.execute_batch(
            "CREATE TABLE Games (
                GameId TEXT PRIMARY KEY, Name TEXT NOT NULL, ProcessNames TEXT NOT NULL DEFAULT '',
                AutoBackup INTEGER NOT NULL DEFAULT 1, AutoRestore INTEGER NOT NULL DEFAULT 1,
                CreatedAt TEXT NOT NULL
            );
            CREATE TABLE PlaySessions (
                SessionId TEXT PRIMARY KEY NOT NULL, GameId TEXT NOT NULL, StartedAt TEXT NOT NULL,
                EndedAt TEXT, LastSeenAt TEXT NOT NULL, EndReason INTEGER NOT NULL DEFAULT 0,
                DurationSeconds INTEGER NOT NULL DEFAULT 0
            );",
        )
        .unwrap();

        ensure_schema(&conn).unwrap();

        let games_cols: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('Games') WHERE name IN ('ExecutablePath','Hidden')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(games_cols, 2);
        let session_cols: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('PlaySessions') WHERE name = 'IsImported'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(session_cols, 1);
    }
}
