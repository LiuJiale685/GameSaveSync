// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 本地仓储集合（迁移自 .NET Data/Repositories/*）：
//! GameRepository / AppliedVersionsRepository / CommitCacheRepository / DeviceRepository /
//! MountRepository / PlaySessionRepository / RestoreJournalRepository / SyncTaskRepository /
//! ConflictRepository / AppSettingsRepository / FileCacheRepository。
//! 本机数据（SavePath、设备 ID、已应用基线等）只存本地 SQLite，绝不写入共享仓库。

use ek_core::local::{
    AppliedVersionRecord, ConflictRecord, ConflictStatusValue, DeviceInfoRecord, FileCacheEntry,
    LocalGameConfig, MountRecord, MountStrategy, PlaySessionEndReason,
    PlaySessionRecord, PlaySessionStats, RestoreJournalRecord, RestoreJournalStatus, SyncTaskRecord,
    SyncTaskType, TaskStatusValue,
};
use ek_core::models::CommitInfo;
use ek_core::time_util::now_utc;
use rusqlite::{OptionalExtension, params};

use crate::db::SqliteDatabase;
use crate::error::DataError;

/// 解析 ProcessNames 分号分隔字符串。
fn split_process_names(text: &str) -> Vec<String> {
    text.split(';')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_owned())
        .collect()
}

// ---------------------------------------------------------------------------
// GameRepository
// ---------------------------------------------------------------------------

/// 游戏配置与路径映射仓储。
pub struct GameRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> GameRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 新增或更新游戏配置。
    pub fn add_or_update_game(&self, config: &LocalGameConfig) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO Games (GameId, Name, ProcessNames, ExecutablePath, AutoBackup, AutoRestore, Hidden, CreatedAt)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(GameId) DO UPDATE SET
                     Name = excluded.Name,
                     ProcessNames = excluded.ProcessNames,
                     ExecutablePath = excluded.ExecutablePath,
                     AutoBackup = excluded.AutoBackup,
                     AutoRestore = excluded.AutoRestore,
                     Hidden = excluded.Hidden",
                params![
                    config.game_id,
                    config.name,
                    config.process_names.join(";"),
                    config.executable_path,
                    i64::from(config.auto_backup),
                    i64::from(config.auto_restore),
                    i64::from(config.is_hidden),
                    now_utc(),
                ],
            )?;
            Ok(())
        })
    }

    /// 删除游戏及其本机路径映射。
    pub fn remove_game(&self, game_id: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute("DELETE FROM Games WHERE GameId = ?1", [game_id])?;
            tx.execute("DELETE FROM GamePaths WHERE GameId = ?1", [game_id])?;
            Ok(())
        })
    }

    /// 列出全部游戏（按名称排序）。
    pub fn list_games(&self) -> Result<Vec<LocalGameConfig>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT GameId, Name, ProcessNames, AutoBackup, AutoRestore, ExecutablePath, Hidden
                 FROM Games ORDER BY Name",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(LocalGameConfig {
                    game_id: row.get(0)?,
                    name: row.get(1)?,
                    process_names: split_process_names(&row.get::<_, String>(2)?),
                    auto_backup: row.get::<_, i64>(3)? != 0,
                    auto_restore: row.get::<_, i64>(4)? != 0,
                    executable_path: row.get(5)?,
                    is_hidden: row.get::<_, i64>(6)? != 0,
                    save_path: String::new(),
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// 列出游戏并带出指定设备的本机存档路径（未映射时为空串）。
    pub fn list_games_with_save_path(&self, device_id: &str) -> Result<Vec<LocalGameConfig>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT g.GameId, g.Name, g.ProcessNames, g.AutoBackup, g.AutoRestore, g.ExecutablePath,
                        COALESCE(p.SavePath, ''), g.Hidden
                 FROM Games g
                 LEFT JOIN GamePaths p ON p.GameId = g.GameId AND p.DeviceId = ?1
                 ORDER BY g.Name",
            )?;
            let rows = stmt.query_map([device_id], |row| {
                Ok(LocalGameConfig {
                    game_id: row.get(0)?,
                    name: row.get(1)?,
                    process_names: split_process_names(&row.get::<_, String>(2)?),
                    auto_backup: row.get::<_, i64>(3)? != 0,
                    auto_restore: row.get::<_, i64>(4)? != 0,
                    executable_path: row.get(5)?,
                    save_path: row.get(6)?,
                    is_hidden: row.get::<_, i64>(7)? != 0,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// 获取单个游戏配置（不存在返回 None）。
    pub fn get_game(&self, game_id: &str) -> Result<Option<LocalGameConfig>, DataError> {
        self.db.with_conn(|conn| {
            let row = conn
                .query_row(
                    "SELECT GameId, Name, ProcessNames, AutoBackup, AutoRestore, ExecutablePath, Hidden
                     FROM Games WHERE GameId = ?1",
                    [game_id],
                    |row| {
                        Ok(LocalGameConfig {
                            game_id: row.get(0)?,
                            name: row.get(1)?,
                            process_names: split_process_names(&row.get::<_, String>(2)?),
                            auto_backup: row.get::<_, i64>(3)? != 0,
                            auto_restore: row.get::<_, i64>(4)? != 0,
                            executable_path: row.get(5)?,
                            is_hidden: row.get::<_, i64>(6)? != 0,
                            save_path: String::new(),
                        })
                    },
                )
                .optional()?;
            Ok(row)
        })
    }

    /// 设置本机设备的存档路径映射。
    pub fn set_save_path(&self, game_id: &str, device_id: &str, save_path: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO GamePaths (GameId, DeviceId, SavePath)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(GameId, DeviceId) DO UPDATE SET SavePath = excluded.SavePath",
                params![game_id, device_id, save_path],
            )?;
            Ok(())
        })
    }

    /// 获取本机设备的存档路径映射（不存在返回 None）。
    pub fn get_save_path(&self, game_id: &str, device_id: &str) -> Result<Option<String>, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT SavePath FROM GamePaths WHERE GameId = ?1 AND DeviceId = ?2",
                    params![game_id, device_id],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }
}

// ---------------------------------------------------------------------------
// AppliedVersionsRepository
// ---------------------------------------------------------------------------

/// 本机已应用版本记录仓储（方案 7.3）。
pub struct AppliedVersionsRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> AppliedVersionsRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 记录已应用版本。
    pub fn set(&self, game_id: &str, commit_id: &str, manifest_hash: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO AppliedVersions (GameId, LastAppliedCommitId, ManifestHash, AppliedAt)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(GameId) DO UPDATE SET
                     LastAppliedCommitId = excluded.LastAppliedCommitId,
                     ManifestHash = excluded.ManifestHash,
                     AppliedAt = excluded.AppliedAt",
                params![game_id, commit_id, manifest_hash, now_utc()],
            )?;
            Ok(())
        })
    }

    /// 读取已应用版本。
    pub fn get(&self, game_id: &str) -> Result<Option<AppliedVersionRecord>, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT LastAppliedCommitId, ManifestHash, AppliedAt FROM AppliedVersions WHERE GameId = ?1",
                    [game_id],
                    |row| {
                        Ok(AppliedVersionRecord {
                            game_id: game_id.to_owned(),
                            commit_id: row.get(0)?,
                            manifest_hash: row.get(1)?,
                            applied_at: row.get(2)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    /// 移除已应用版本记录。
    pub fn remove(&self, game_id: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute("DELETE FROM AppliedVersions WHERE GameId = ?1", [game_id])?;
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// CommitCacheRepository
// ---------------------------------------------------------------------------

/// 已发现提交缓存仓储（Commits 表）。
pub struct CommitCacheRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> CommitCacheRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 新增或更新提交缓存。
    pub fn upsert(&self, commit: &CommitInfo, local_origin: bool) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO Commits (CommitId, GameId, DeviceId, ManifestHash, ParentIds, CreatedAtUtc, Message, LocalOrigin)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(CommitId) DO UPDATE SET
                     ManifestHash = excluded.ManifestHash,
                     ParentIds = excluded.ParentIds,
                     Message = excluded.Message",
                params![
                    commit.commit_id,
                    commit.game_id,
                    commit.device_id,
                    commit.manifest_hash,
                    commit.parent_ids.join(";"),
                    commit.created_at_utc,
                    commit.message,
                    i64::from(local_origin),
                ],
            )?;
            Ok(())
        })
    }

    /// 列出某游戏的全部缓存提交。
    pub fn list_by_game(&self, game_id: &str) -> Result<Vec<CommitInfo>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT CommitId, GameId, DeviceId, ParentIds, ManifestHash, CreatedAtUtc, Message
                 FROM Commits WHERE GameId = ?1",
            )?;
            let rows = stmt.query_map([game_id], |row| {
                let parents: String = row.get(3)?;
                Ok(CommitInfo {
                    schema_version: ek_core::protocol::SCHEMA_VERSION,
                    commit_id: row.get(0)?,
                    game_id: row.get(1)?,
                    device_id: row.get(2)?,
                    parent_ids: split_process_names(&parents),
                    manifest_hash: row.get(4)?,
                    created_at_utc: row.get(5)?,
                    message: row.get(6)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}

// ---------------------------------------------------------------------------
// DeviceRepository
// ---------------------------------------------------------------------------

/// 设备身份仓储。
pub struct DeviceRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> DeviceRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 读取本机设备身份（不存在返回 None）。
    pub fn get_device(&self) -> Result<Option<DeviceInfoRecord>, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT DeviceId, DeviceName, CreatedAt FROM Devices LIMIT 1",
                    [],
                    |row| {
                        Ok(DeviceInfoRecord {
                            device_id: row.get(0)?,
                            device_name: row.get(1)?,
                            created_at: row.get(2)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    /// 获取或创建设备身份（方案 7.6）。设备名可注入（供档案上下文装饰）。
    pub fn get_or_create_device(&self, device_name: &str) -> Result<DeviceInfoRecord, DataError> {
        self.db.with_tx(|tx| {
            let existing = tx
                .query_row(
                    "SELECT DeviceId, DeviceName, CreatedAt FROM Devices LIMIT 1",
                    [],
                    |row| {
                        Ok(DeviceInfoRecord {
                            device_id: row.get(0)?,
                            device_name: row.get(1)?,
                            created_at: row.get(2)?,
                        })
                    },
                )
                .optional()?;
            if let Some(device) = existing {
                return Ok(device);
            }
            let device = new_device_record(device_name);
            tx.execute(
                "INSERT INTO Devices (DeviceId, DeviceName, CreatedAt) VALUES (?1, ?2, ?3)",
                params![device.device_id, device.device_name, device.created_at],
            )?;
            Ok(device.clone())
        })
    }

    /// 重新生成设备 ID（环境被克隆时使用，方案 7.6 / T20）；同时清空 GamePaths。
    pub fn regenerate_device(&self, device_name: &str) -> Result<DeviceInfoRecord, DataError> {
        self.db.with_tx(|tx| {
            tx.execute("DELETE FROM Devices", [])?;
            tx.execute("DELETE FROM GamePaths", [])?;
            let device = new_device_record(device_name);
            tx.execute(
                "INSERT INTO Devices (DeviceId, DeviceName, CreatedAt) VALUES (?1, ?2, ?3)",
                params![device.device_id, device.device_name, device.created_at],
            )?;
            Ok(device.clone())
        })
    }
}

fn new_device_record(device_name: &str) -> DeviceInfoRecord {
    DeviceInfoRecord {
        device_id: uuid::Uuid::new_v4().to_string(),
        device_name: device_name.to_owned(),
        created_at: now_utc(),
    }
}

// ---------------------------------------------------------------------------
// MountRepository
// ---------------------------------------------------------------------------

/// 挂载记录仓储（docs/多用户方案.md §8 Mounts 表）。
pub struct MountRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> MountRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 写入或覆盖挂载记录。
    pub fn upsert(&self, record: &MountRecord) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO Mounts
                    (ProfileId, GameId, GamePath, TargetPath, Strategy, OwnerToken, CreatedAt)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    record.profile_id,
                    record.game_id,
                    record.game_path,
                    record.target_path,
                    record.strategy.as_i32(),
                    record.owner_token,
                    record.created_at,
                ],
            )?;
            Ok(())
        })
    }

    /// 列出某档案的全部挂载记录。
    pub fn list_by_profile(&self, profile_id: &str) -> Result<Vec<MountRecord>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT ProfileId, GameId, GamePath, TargetPath, Strategy, OwnerToken, CreatedAt
                 FROM Mounts WHERE ProfileId = ?1",
            )?;
            let rows = stmt.query_map([profile_id], |row| {
                Ok(MountRecord {
                    profile_id: row.get(0)?,
                    game_id: row.get(1)?,
                    game_path: row.get(2)?,
                    target_path: row.get(3)?,
                    strategy: MountStrategy::from_i32_or(row.get::<_, i64>(4)? as i32, MountStrategy::Junction),
                    owner_token: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// 查找某档案某游戏的挂载记录。
    pub fn find(&self, profile_id: &str, game_id: &str) -> Result<Option<MountRecord>, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT ProfileId, GameId, GamePath, TargetPath, Strategy, OwnerToken, CreatedAt
                     FROM Mounts WHERE ProfileId = ?1 AND GameId = ?2",
                    params![profile_id, game_id],
                    |row| {
                        Ok(MountRecord {
                            profile_id: row.get(0)?,
                            game_id: row.get(1)?,
                            game_path: row.get(2)?,
                            target_path: row.get(3)?,
                            strategy: MountStrategy::from_i32_or(
                                row.get::<_, i64>(4)? as i32,
                                MountStrategy::Junction,
                            ),
                            owner_token: row.get(5)?,
                            created_at: row.get(6)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    /// 删除挂载记录。
    pub fn delete(&self, profile_id: &str, game_id: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "DELETE FROM Mounts WHERE ProfileId = ?1 AND GameId = ?2",
                params![profile_id, game_id],
            )?;
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// PlaySessionRepository
// ---------------------------------------------------------------------------

/// 统计忽略的短会话阈值（秒）：误启动 / 启动器瞬时进程。
pub const SHORT_SESSION_THRESHOLD_SECONDS: i64 = 60;

/// 游戏运行会话仓储（本机 SQLite，不入共享仓库）。
pub struct PlaySessionRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> PlaySessionRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 新建一条进行中会话。
    pub fn insert(&self, session_id: &str, game_id: &str, started_at: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO PlaySessions (SessionId, GameId, StartedAt, EndedAt, LastSeenAt, EndReason, DurationSeconds)
                 VALUES (?1, ?2, ?3, NULL, ?3, ?4, 0)",
                params![session_id, game_id, started_at, PlaySessionEndReason::Running.as_i32()],
            )?;
            Ok(())
        })
    }

    /// 回填会话结束时间与结束原因，并按 StartedAt 计算时长（负数夹紧为 0）。
    pub fn finish(
        &self,
        session_id: &str,
        ended_at: &str,
        reason: PlaySessionEndReason,
    ) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "UPDATE PlaySessions
                 SET EndedAt = ?2,
                     EndReason = ?3,
                     DurationSeconds = MAX(0, CAST((julianday(?2) - julianday(StartedAt)) * 86400 AS INTEGER))
                 WHERE SessionId = ?1",
                params![session_id, ended_at, reason.as_i32()],
            )?;
            Ok(())
        })
    }

    /// 心跳：更新进行中会话的最近可见时间。
    pub fn touch_last_seen(&self, session_id: &str, last_seen_at: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "UPDATE PlaySessions SET LastSeenAt = ?2 WHERE SessionId = ?1",
                params![session_id, last_seen_at],
            )?;
            Ok(())
        })
    }

    /// 收尾崩溃残留的进行中会话：结束时间取 LastSeenAt，标记 Interrupted。
    pub fn close_orphans(&self) -> Result<usize, DataError> {
        self.db.with_tx(|tx| {
            let count = tx.execute(
                "UPDATE PlaySessions
                 SET EndedAt = LastSeenAt,
                     EndReason = ?1,
                     DurationSeconds = MAX(0, CAST((julianday(LastSeenAt) - julianday(StartedAt)) * 86400 AS INTEGER))
                 WHERE EndedAt IS NULL",
                [PlaySessionEndReason::Interrupted.as_i32()],
            )?;
            Ok(count)
        })
    }

    /// 收尾全部进行中会话（App 退出时调用），结束时间取给定时刻。
    pub fn close_all(&self, ended_at: &str, reason: PlaySessionEndReason) -> Result<usize, DataError> {
        self.db.with_tx(|tx| {
            let count = tx.execute(
                "UPDATE PlaySessions
                 SET EndedAt = MAX(?1, StartedAt),
                     EndReason = ?2,
                     DurationSeconds = MAX(0, CAST((julianday(MAX(?1, StartedAt)) - julianday(StartedAt)) * 86400 AS INTEGER))
                 WHERE EndedAt IS NULL",
                params![ended_at, reason.as_i32()],
            )?;
            Ok(count)
        })
    }

    /// 某游戏的汇总统计（只统计已结束且不短于阈值的会话；无数据返回零值）。
    pub fn get_stats(&self, game_id: &str) -> Result<PlaySessionStats, DataError> {
        self.db.with_conn(|conn| {
            let (count, total, longest, first, last): (i64, i64, i64, Option<String>, Option<String>) =
                conn.query_row(
                    "SELECT COUNT(*),
                            COALESCE(SUM(DurationSeconds), 0),
                            COALESCE(MAX(DurationSeconds), 0),
                            MIN(StartedAt),
                            MAX(EndedAt)
                     FROM PlaySessions
                     WHERE GameId = ?1
                       AND EndedAt IS NOT NULL
                       AND EndReason <> 0
                       AND DurationSeconds >= ?2",
                    params![game_id, SHORT_SESSION_THRESHOLD_SECONDS],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )?;
            let average = if count == 0 { 0 } else { total / count };
            Ok(PlaySessionStats {
                game_id: game_id.to_owned(),
                session_count: count as i32,
                total_seconds: total,
                average_seconds: average,
                longest_seconds: longest,
                first_played_at: first,
                last_played_at: last,
            })
        })
    }

    /// 某游戏最近若干条已结束会话（按开始时间倒序）。
    pub fn get_recent_sessions(
        &self,
        game_id: &str,
        top_n: i64,
    ) -> Result<Vec<PlaySessionRecord>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT SessionId, GameId, StartedAt, EndedAt, EndReason, DurationSeconds
                 FROM PlaySessions
                 WHERE GameId = ?1 AND EndedAt IS NOT NULL AND EndReason <> 0
                 ORDER BY StartedAt DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![game_id, top_n], map_session_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// 全部已结束会话（CSV 导出用）。
    pub fn get_all_sessions(&self) -> Result<Vec<PlaySessionRecord>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT SessionId, GameId, StartedAt, EndedAt, EndReason, DurationSeconds
                 FROM PlaySessions
                 WHERE EndedAt IS NOT NULL
                 ORDER BY GameId, StartedAt DESC",
            )?;
            let rows = stmt.query_map([], map_session_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// 当前进行中（未结束）的会话数量。
    pub fn count_running(&self) -> Result<i64, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM PlaySessions WHERE EndedAt IS NULL", [], |r| r.get(0))?)
        })
    }

    /// 某游戏已结束（含短会话）的会话次数。
    pub fn count_finished_sessions(&self, game_id: &str) -> Result<i64, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM PlaySessions WHERE GameId = ?1 AND EndedAt IS NOT NULL",
                [game_id],
                |r| r.get(0),
            )?)
        })
    }

    /// 本机产生（非仓库导入）且已结束的会话，用于发布到共享仓库。
    pub fn get_finished_local_sessions(&self, game_id: &str) -> Result<Vec<PlaySessionRecord>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT SessionId, GameId, StartedAt, EndedAt, EndReason, DurationSeconds
                 FROM PlaySessions
                 WHERE GameId = ?1 AND EndedAt IS NOT NULL AND IsImported = 0
                 ORDER BY StartedAt",
            )?;
            let rows = stmt.query_map([game_id], map_session_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// 批量导入其他设备发布的会话（按 SessionId 去重，已存在则忽略）。
    pub fn import_sessions(&self, sessions: &[PlaySessionRecord]) -> Result<usize, DataError> {
        if sessions.is_empty() {
            return Ok(0);
        }
        self.db.with_tx(|tx| {
            let mut inserted = 0usize;
            for s in sessions {
                inserted += tx.execute(
                    "INSERT OR IGNORE INTO PlaySessions
                        (SessionId, GameId, StartedAt, EndedAt, LastSeenAt, EndReason, DurationSeconds, IsImported)
                     VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, 1)",
                    params![
                        s.session_id,
                        s.game_id,
                        s.started_at,
                        s.ended_at,
                        s.end_reason.as_i32(),
                        s.duration_seconds,
                    ],
                )?;
            }
            Ok(inserted)
        })
    }
}

fn map_session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PlaySessionRecord> {
    Ok(PlaySessionRecord {
        session_id: row.get(0)?,
        game_id: row.get(1)?,
        started_at: row.get(2)?,
        ended_at: row.get(3)?,
        end_reason: PlaySessionEndReason::from_i32_or(row.get::<_, i64>(4)? as i32, PlaySessionEndReason::Running),
        duration_seconds: row.get(5)?,
    })
}

// ---------------------------------------------------------------------------
// RestoreJournalRepository
// ---------------------------------------------------------------------------

/// 恢复日志断点仓储（RestoreJournals 表）。
pub struct RestoreJournalRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> RestoreJournalRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 写入或覆盖恢复任务。
    pub fn add(&self, record: &RestoreJournalRecord) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO RestoreJournals (RestoreId, GameId, TargetCommitId, Status, JournalPath, CreatedAt, UpdatedAt)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    record.restore_id,
                    record.game_id,
                    record.target_commit_id,
                    record.status.as_i32(),
                    record.journal_path,
                    record.created_at,
                    now_utc(),
                ],
            )?;
            Ok(())
        })
    }

    /// 更新恢复任务状态。
    pub fn update_status(&self, restore_id: &str, status: RestoreJournalStatus) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "UPDATE RestoreJournals SET Status = ?2, UpdatedAt = ?3 WHERE RestoreId = ?1",
                params![restore_id, status.as_i32(), now_utc()],
            )?;
            Ok(())
        })
    }

    /// 列出未完成（进行中）的恢复任务，供启动时恢复/回滚。
    pub fn list_pending(&self) -> Result<Vec<RestoreJournalRecord>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT RestoreId, GameId, TargetCommitId, Status, JournalPath, CreatedAt, UpdatedAt
                 FROM RestoreJournals WHERE Status = 1",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(RestoreJournalRecord {
                    restore_id: row.get(0)?,
                    game_id: row.get(1)?,
                    target_commit_id: row.get(2)?,
                    status: RestoreJournalStatus::from_i32_or(
                        row.get::<_, i64>(3)? as i32,
                        RestoreJournalStatus::InProgress,
                    ),
                    journal_path: row.get(4)?,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}

/// 恢复日志明细目录（机器级 %LOCALAPPDATA%/Everkeep/journals/）。
pub fn journals_directory(local_app_data: &std::path::Path) -> std::path::PathBuf {
    let dir = local_app_data.join("Everkeep").join("journals");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

// ---------------------------------------------------------------------------
// SyncTaskRepository / ConflictRepository
// ---------------------------------------------------------------------------

/// 同步任务仓储（SyncTasks 表）。
pub struct SyncTaskRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> SyncTaskRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 写入或覆盖同步任务。
    pub fn add(&self, task: &SyncTaskRecord) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO SyncTasks (TaskId, GameId, TaskType, Status, Payload, RetryCount, CreatedAt, UpdatedAt)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(TaskId) DO UPDATE SET
                     Status = excluded.Status,
                     Payload = excluded.Payload,
                     RetryCount = excluded.RetryCount,
                     UpdatedAt = excluded.UpdatedAt",
                params![
                    task.task_id,
                    task.game_id,
                    task.task_type.as_i32(),
                    task.status.as_i32(),
                    task.payload,
                    task.retry_count,
                    task.created_at,
                    now_utc(),
                ],
            )?;
            Ok(())
        })
    }

    /// 更新任务状态。
    pub fn update_status(&self, task_id: &str, status: TaskStatusValue) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "UPDATE SyncTasks SET Status = ?2, UpdatedAt = ?3 WHERE TaskId = ?1",
                params![task_id, status.as_i32(), now_utc()],
            )?;
            Ok(())
        })
    }

    /// 列出未完成任务；Running（多为崩溃残留）重置为 Pending（T11）。
    pub fn list_incomplete(&self) -> Result<Vec<SyncTaskRecord>, DataError> {
        self.db.with_tx(|tx| {
            tx.execute("UPDATE SyncTasks SET Status = 0 WHERE Status = 1", [])?;
            let mut stmt = tx.prepare(
                "SELECT TaskId, GameId, TaskType, Status, Payload, RetryCount, CreatedAt
                 FROM SyncTasks WHERE Status IN (0, 1) ORDER BY CreatedAt",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(SyncTaskRecord {
                    task_id: row.get(0)?,
                    game_id: row.get(1)?,
                    task_type: SyncTaskType::from_i32_or(row.get::<_, i64>(2)? as i32, SyncTaskType::Backup),
                    status: TaskStatusValue::from_i32_or(row.get::<_, i64>(3)? as i32, TaskStatusValue::Pending),
                    payload: row.get(4)?,
                    retry_count: row.get::<_, i64>(5)? as i32,
                    created_at: row.get(6)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}

/// 冲突记录仓储（Conflicts 表）。
pub struct ConflictRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> ConflictRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 写入或覆盖冲突记录。
    pub fn add(&self, record: &ConflictRecord) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO Conflicts (ConflictId, GameId, LocalCommitId, RemoteCommitIds, Status, CreatedAt, ResolvedAt)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    record.conflict_id,
                    record.game_id,
                    record.local_commit_id,
                    record.remote_commit_ids.join(";"),
                    record.status.as_i32(),
                    record.created_at,
                    record.resolved_at,
                ],
            )?;
            Ok(())
        })
    }

    /// 更新冲突状态。
    pub fn update_status(&self, conflict_id: &str, status: ConflictStatusValue) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            let resolved_at: Option<String> = if status == ConflictStatusValue::Open {
                None
            } else {
                Some(now_utc())
            };
            tx.execute(
                "UPDATE Conflicts SET Status = ?2, ResolvedAt = ?3 WHERE ConflictId = ?1",
                params![conflict_id, status.as_i32(), resolved_at],
            )?;
            Ok(())
        })
    }

    /// 列出未解决的冲突。
    pub fn list_open(&self) -> Result<Vec<ConflictRecord>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT ConflictId, GameId, LocalCommitId, RemoteCommitIds, Status, CreatedAt, ResolvedAt
                 FROM Conflicts WHERE Status = 0 ORDER BY CreatedAt",
            )?;
            let rows = stmt.query_map([], |row| {
                let remote: String = row.get(3)?;
                Ok(ConflictRecord {
                    conflict_id: row.get(0)?,
                    game_id: row.get(1)?,
                    local_commit_id: row.get(2)?,
                    remote_commit_ids: split_process_names(&remote),
                    status: ConflictStatusValue::from_i32_or(row.get::<_, i64>(4)? as i32, ConflictStatusValue::Open),
                    created_at: row.get(5)?,
                    resolved_at: row.get(6)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}

// ---------------------------------------------------------------------------
// AppSettingsRepository（Meta 表）
// ---------------------------------------------------------------------------

/// Meta 表键常量。
pub mod settings_keys {
    /// 仓库路径（旧版兼容，多档案后迁至 profiles.json）。
    pub const REPO_PATH: &str = "repoPath";
    /// 外观主题（0=跟随系统，1=浅色，2=深色）。
    pub const THEME: &str = "themeMode";
    /// 上次检查更新时间（UTC）。
    pub const UPDATE_CHECKED_AT: &str = "updateCheckedAt";
    /// 上次检查到的最新版本号。
    pub const UPDATE_LATEST_VERSION: &str = "updateLatestVersion";
}

/// 应用本地设置仓储（Meta 表）。
pub struct AppSettingsRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> AppSettingsRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 读取设置项。
    pub fn get(&self, key: &str) -> Result<Option<String>, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row("SELECT Value FROM Meta WHERE Key = ?1", [key], |row| row.get(0))
                .optional()?)
        })
    }

    /// 写入设置项。
    pub fn set(&self, key: &str, value: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO Meta (Key, Value) VALUES (?1, ?2)
                 ON CONFLICT(Key) DO UPDATE SET Value = excluded.Value",
                params![key, value],
            )?;
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// FileCacheRepository
// ---------------------------------------------------------------------------

/// 文件哈希缓存仓储（FileCache 表）：按 (Size, LastWriteUtc) 命中跳过哈希与稳定性等待。
pub struct FileCacheRepository<'a> {
    db: &'a SqliteDatabase,
}

impl<'a> FileCacheRepository<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self { db }
    }

    /// 查询缓存；命中且大小/时间一致时返回 sha256。
    pub fn try_get(
        &self,
        game_id: &str,
        relative_path: &str,
        size: u64,
        last_write_utc: &str,
    ) -> Result<Option<String>, DataError> {
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT Sha256 FROM FileCache
                     WHERE GameId = ?1 AND RelativePath = ?2 AND Size = ?3 AND LastWriteUtc = ?4",
                    params![game_id, relative_path, size as i64, last_write_utc],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    /// 写入或更新缓存条目。
    pub fn put(
        &self,
        game_id: &str,
        relative_path: &str,
        size: u64,
        last_write_utc: &str,
        sha256: &str,
    ) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO FileCache (GameId, RelativePath, Size, LastWriteUtc, Sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(GameId, RelativePath) DO UPDATE SET
                     Size = excluded.Size,
                     LastWriteUtc = excluded.LastWriteUtc,
                     Sha256 = excluded.Sha256",
                params![game_id, relative_path, size as i64, last_write_utc, sha256],
            )?;
            Ok(())
        })
    }

    /// 删除某游戏的一条缓存。
    pub fn remove(&self, game_id: &str, relative_path: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute(
                "DELETE FROM FileCache WHERE GameId = ?1 AND RelativePath = ?2",
                params![game_id, relative_path],
            )?;
            Ok(())
        })
    }

    /// 清空某游戏的全部缓存。
    pub fn clear_game(&self, game_id: &str) -> Result<(), DataError> {
        self.db.with_tx(|tx| {
            tx.execute("DELETE FROM FileCache WHERE GameId = ?1", [game_id])?;
            Ok(())
        })
    }

    /// 列出某游戏的全部缓存条目。
    pub fn list_by_game(&self, game_id: &str) -> Result<Vec<FileCacheEntry>, DataError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT GameId, RelativePath, Size, LastWriteUtc, Sha256 FROM FileCache WHERE GameId = ?1",
            )?;
            let rows = stmt.query_map([game_id], |row| {
                Ok(FileCacheEntry {
                    game_id: row.get(0)?,
                    relative_path: row.get(1)?,
                    size: row.get::<_, i64>(2)? as u64,
                    last_write_utc: row.get(3)?,
                    sha256: row.get(4)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}

/// 将 FileCacheRepository 适配为 ek-core 的 FileHashCache trait（供快照构建器消费）。
pub struct SqliteFileHashCache<'a> {
    repo: FileCacheRepository<'a>,
}

impl<'a> SqliteFileHashCache<'a> {
    /// 绑定数据库。
    pub fn new(db: &'a SqliteDatabase) -> Self {
        Self {
            repo: FileCacheRepository::new(db),
        }
    }
}

impl ek_core::local::FileHashCache for SqliteFileHashCache<'_> {
    fn try_get(
        &self,
        game_id: &str,
        relative_path: &str,
        size: u64,
        last_write_utc: &str,
    ) -> Option<String> {
        self.repo
            .try_get(game_id, relative_path, size, last_write_utc)
            .ok()
            .flatten()
    }

    fn put(
        &self,
        game_id: &str,
        relative_path: &str,
        size: u64,
        last_write_utc: &str,
        sha256: &str,
    ) {
        let _ = self
            .repo
            .put(game_id, relative_path, size, last_write_utc, sha256);
    }
}
