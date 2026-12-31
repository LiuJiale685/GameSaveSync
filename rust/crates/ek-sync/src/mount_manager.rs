// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 挂载点管理（docs/多用户方案.md §6）：归属标记、接管、策略决策、挂载与卸载。
//! 核心安全规则：**没有归属标记就移动 = 事故**。首次接管必须由用户显式确认。

use std::fs;
use std::path::{Path, PathBuf};

use ek_core::local::{MountStrategy, OwnerMarker, OwnershipState};
use ek_core::time_util::now_utc;
use ek_fs::JunctionLink;
use uuid::Uuid;

use crate::error::SyncError;

/// 内容指纹（docs/多用户方案.md §6.3）：文件数 + 总大小 + 最新修改时间 的摘要。
/// 不逐个哈希文件——用于识别「接管后目录是否被外部改动过」的廉价信号。
pub fn content_fingerprint(directory: &Path) -> String {
    if !directory.is_dir() {
        return String::new();
    }

    let mut count: i64 = 0;
    let mut total_size: i64 = 0;
    let mut newest_ticks: i64 = 0;

    let files = ek_fs::FileScanner::scan(directory).unwrap_or_default();
    for file in &files {
        // 归属标记自身不算内容，否则写入标记后指纹立刻失配
        if file.relative_path.eq_ignore_ascii_case(".gss-owner.json") {
            continue;
        }
        count += 1;
        total_size += file.size as i64;
        if let Ok(dur) = file.last_write_utc.duration_since(std::time::UNIX_EPOCH) {
            let ticks = unix_to_filetime_ticks(dur.as_nanos() as i64);
            if ticks > newest_ticks {
                newest_ticks = ticks;
            }
        }
    }

    let material = format!("{count}:{total_size}:{newest_ticks}");
    let hash = ek_core::json::sha256_hex(material.as_bytes());
    hash.chars().take(16).collect::<String>().to_ascii_lowercase()
}

/// Unix 纳秒转 Windows FILETIME（100ns since 1601-01-01）。
fn unix_to_filetime_ticks(unix_nanos: i64) -> i64 {
    const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
    EPOCH_DIFF_100NS + unix_nanos / 100
}

/// 挂载点管理器。
pub struct MountManager;

impl MountManager {
    /// 判断目录的归属状态（docs/多用户方案.md §6.3）。
    pub fn inspect(game_path: &Path, profile_id: &str, game_key: &str) -> OwnershipState {
        let Some(marker) = Self::try_read_marker(game_path) else {
            return OwnershipState::Unknown;
        };
        if !marker.profile_id.eq_ignore_ascii_case(profile_id) {
            return OwnershipState::Foreign;
        }
        if !marker.game_key.eq_ignore_ascii_case(game_key) {
            return OwnershipState::Foreign;
        }
        // 有标记但目录内容已变：可能被手动拷贝覆盖，按来历不明处理（不自动认领）
        let current = content_fingerprint(&resolve_target_or_self(game_path));
        if current.eq_ignore_ascii_case(&marker.content_fingerprint) {
            OwnershipState::Owned
        } else {
            OwnershipState::Tampered
        }
    }

    /// 读取归属标记；不存在或损坏返回 None。
    pub fn try_read_marker(game_path: &Path) -> Option<OwnerMarker> {
        let marker_path = game_path.join(".gss-owner.json");
        let bytes = fs::read(&marker_path).ok()?;
        serde_json::from_slice::<OwnerMarker>(&bytes).ok()
    }

    /// 写入归属标记（同时刷新内容指纹）。
    pub fn write_marker(
        game_path: &Path,
        profile_id: &str,
        game_key: &str,
    ) -> Result<(), SyncError> {
        let marker = OwnerMarker {
            schema_version: 1,
            profile_id: profile_id.to_owned(),
            game_key: game_key.to_owned(),
            content_fingerprint: content_fingerprint(&resolve_target_or_self(game_path)),
            taken_over_at_utc: now_utc(),
        };
        write_marker_file(game_path, &marker)
    }

    /// 刷新已有标记的内容指纹（内容合法变动后调用，例如一次同步写入完成）。
    pub fn refresh_fingerprint(game_path: &Path, profile_id: &str, game_key: &str) {
        let Some(existing) = Self::try_read_marker(game_path) else {
            return;
        };
        if !existing.profile_id.eq_ignore_ascii_case(profile_id) {
            return;
        }
        let _ = Self::write_marker(game_path, profile_id, game_key);
    }

    /// 决策某路径应采用哪种挂载策略（docs/多用户方案.md §6.2 边界表）。
    pub fn decide_strategy(game_path: &Path) -> MountStrategy {
        if game_path.is_file() {
            MountStrategy::MoveSwap
        } else {
            MountStrategy::Junction
        }
    }

    /// 首次接管：把游戏真实路径的现有内容移入档案存储，然后建立 junction。
    /// 要求 `confirmed` 为 true（用户已确认接管）。
    pub fn take_over(
        game_path: &Path,
        profile_target: &Path,
        profile_id: &str,
        game_key: &str,
        confirmed: bool,
    ) -> Result<(), SyncError> {
        if !confirmed {
            return Err(SyncError::msg("首次接管存档目录必须由用户显式确认。"));
        }

        if game_path.is_file() {
            return Err(SyncError::msg("单文件存档不支持目录接管，请使用 MoveSwap 策略。"));
        }

        if JunctionLink::is_reparse_point(game_path) {
            return Err(SyncError::Io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("路径已是链接，拒绝重复接管：{}", game_path.display()),
            )));
        }

        if profile_target.is_dir() && has_any_entry(profile_target) {
            return Err(SyncError::Io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!(
                    "档案存储目标已存在内容，拒绝接管（可能是其他档案的存档）：{}",
                    profile_target.display()
                ),
            )));
        }

        fs::create_dir_all(profile_target)?;

        // 真实移动：先搬到临时同级目录，成功后整体换名，避免半迁移态
        let staging = profile_target.join(format!(
            ".staging-{}",
            Uuid::new_v4().simple()
        ));
        let had_content = game_path.is_dir() && has_any_entry(game_path);
        if had_content {
            move_directory(game_path, &staging)?;
            let move_result = if !profile_target.exists() || !has_any_entry(profile_target) {
                fs::rename(&staging, profile_target).map_err(SyncError::from)
            } else {
                move_children(&staging, profile_target)
            };
            if move_result.is_err() {
                let _ = try_delete_dir(&staging);
                return move_result;
            }
            if has_any_entry(&staging) {
                let _ = try_delete_dir(&staging);
            }
        }

        // 原路径此时应为空（或原本不存在）
        if game_path.is_dir() && has_any_entry(game_path) {
            return Err(SyncError::Io(std::io::Error::new(
                std::io::ErrorKind::Other,
                format!("接管失败：原目录仍有内容残留，请手动检查 {}", game_path.display()),
            )));
        }

        JunctionLink::create(game_path, profile_target)?;
        Self::write_marker(game_path, profile_id, game_key)?;
        tracing::info!("已接管存档目录：{} → {}", game_path.display(), profile_target.display());
        Ok(())
    }

    /// 把已接管的路径挂载到指定档案目标（切换用；不移动内容）。
    pub fn mount(
        game_path: &Path,
        target: &Path,
        profile_id: &str,
        game_key: &str,
    ) -> Result<(), SyncError> {
        if let Some(existing) = JunctionLink::try_get_target(game_path) {
            if paths_same(Path::new(&existing), target) {
                return Ok(()); // 已指向目标，幂等
            }
        }

        if JunctionLink::is_reparse_point(game_path) {
            let _ = JunctionLink::delete(game_path);
        }

        fs::create_dir_all(target)?;
        JunctionLink::create(game_path, target)?;
        Self::write_marker(game_path, profile_id, game_key)?;
        Ok(())
    }

    /// 卸载挂载点，恢复成普通空目录（不触碰任何存档内容）。
    pub fn unmount(game_path: &Path) -> Result<(), SyncError> {
        if !JunctionLink::is_reparse_point(game_path) {
            return Ok(());
        }
        JunctionLink::delete(game_path)?;
        fs::create_dir_all(game_path)?;
        Ok(())
    }

    /// 解析 junction 的实际内容目录（非 junction 时返回自身）。
    pub fn resolve_target_or_self(path: &Path) -> PathBuf {
        resolve_target_or_self(path)
    }
}

fn resolve_target_or_self(path: &Path) -> PathBuf {
    match JunctionLink::try_get_target(path) {
        Some(target) => PathBuf::from(target),
        None => path.to_path_buf(),
    }
}

fn write_marker_file(directory: &Path, marker: &OwnerMarker) -> Result<(), SyncError> {
    fs::create_dir_all(directory)?;
    let marker_path = directory.join(".gss-owner.json");
    let json = serde_json::to_vec_pretty(marker)?;
    let temp = directory.join(format!(
        ".gss-owner.json.{}.tmp",
        Uuid::new_v4().simple()
    ));
    fs::write(&temp, &json)?;
    if marker_path.exists() {
        let _ = fs::remove_file(&marker_path);
    }
    fs::rename(&temp, &marker_path).or_else(|_| {
        fs::write(&marker_path, &json).map(|_| ()).map_err(std::io::Error::from)
    })?;
    Ok(())
}

fn has_any_entry(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut it| it.next().is_some())
        .unwrap_or(false)
}

fn paths_same(a: &Path, b: &Path) -> bool {
    let na = normalize_full(a);
    let nb = normalize_full(b);
    na.eq_ignore_ascii_case(&nb)
}

fn normalize_full(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_owned()
}

/// 把目录搬到目标位置（同卷改名；跨卷复制 → 指纹校验 → 删除源）。
fn move_directory(source: &Path, destination: &Path) -> Result<(), SyncError> {
    if is_same_volume(source, destination) {
        return fs::rename(source, destination).map_err(SyncError::from);
    }

    if let Err(err) = copy_directory(source, destination) {
        let _ = try_delete_dir(destination);
        return Err(err);
    }

    let source_fp = content_fingerprint(source);
    let copy_fp = content_fingerprint(destination);
    if !source_fp.eq_ignore_ascii_case(&copy_fp) {
        let _ = try_delete_dir(destination);
        return Err(SyncError::Io(std::io::Error::new(
            std::io::ErrorKind::Other,
            format!(
                "跨卷接管复制校验失败，已放弃副本并保留原目录：{} → {}",
                source.display(),
                destination.display()
            ),
        )));
    }

    fs::remove_dir_all(source).map_err(|e| {
        SyncError::Io(std::io::Error::new(
            std::io::ErrorKind::Other,
            format!(
                "跨卷接管已复制到 {}，但删除原目录失败，原目录可能残留部分文件，请手动检查：{}（{e}）",
                destination.display(),
                source.display()
            ),
        ))
    })
}

fn is_same_volume(source: &Path, destination: &Path) -> bool {
    let a = absolute_string(source);
    let b = absolute_string(destination);
    let ra = a.get(..3).unwrap_or("");
    let rb = b.get(..3).unwrap_or("");
    ra.eq_ignore_ascii_case(rb)
}

fn absolute_string(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    abs.to_string_lossy().to_string()
}

fn copy_directory(source: &Path, destination: &Path) -> Result<(), SyncError> {
    fs::create_dir_all(destination)?;
    let files = ek_fs::FileScanner::scan(source)?;
    for file in files {
        let target = destination.join(file.relative_path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&file.full_path, &target)?;
    }
    Ok(())
}

fn move_children(source: &Path, destination: &Path) -> Result<(), SyncError> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            fs::rename(entry.path(), &target)?;
        } else {
            fs::rename(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn try_delete_dir(path: &Path) -> Result<(), SyncError> {
    if path.is_dir() {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}
