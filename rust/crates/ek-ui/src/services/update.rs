// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 提醒式更新检查（对应 .NET UpdateService.cs）：
//! 启动静默请求 GitHub Releases 最新 tag，与当前版本比对；只提示不下载；
//! 结果缓存 24 小时；任何网络异常一律吞掉并把 Succeeded 置 false，不影响主流程。

use std::time::Duration;

use ek_data::db::SqliteDatabase;
use ek_data::repositories::{AppSettingsRepository, settings_keys};
use serde_json::Value;

/// 最新发布 API。
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/LiuJiale685/GameSaveSync/releases/latest";
/// 发布页地址（人工下载入口）。
pub const RELEASES_PAGE: &str = "https://github.com/LiuJiale685/GameSaveSync/releases/latest";
/// 缓存有效期 24 小时。
const CACHE_DURATION_SECS: i64 = 24 * 60 * 60;
/// 网络超时 10 秒。
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// 当前程序版本（三段式）。
pub fn current_version() -> (u32, u32, u32) {
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((1, 0, 0))
}

/// 检查结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateCheckResult {
    /// 是否成功取得结果（网络失败/限流/数据异常为 false）。
    pub succeeded: bool,
    /// 最新版本号（三段式）。
    pub latest: Option<(u32, u32, u32)>,
}

impl UpdateCheckResult {
    /// 失败结果。
    pub fn failed() -> Self {
        Self {
            succeeded: false,
            latest: None,
        }
    }

    /// 是否存在比当前程序更新的版本。
    pub fn has_update(&self) -> bool {
        self.succeeded
            && self
                .latest
                .is_some_and(|latest| latest > current_version())
    }

    /// 最新版本三段式字符串。
    pub fn latest_display(&self) -> String {
        match self.latest {
            Some((a, b, c)) => format!("{a}.{b}.{c}"),
            None => String::new(),
        }
    }
}

/// 把 `v1.2.0` / `v1.2.0-beta` / `1.2.0.0` 解析为三段式（忽略预发布后缀与第四段）。
pub fn parse_version(tag: &str) -> Option<(u32, u32, u32)> {
    let text = tag.trim();
    if text.is_empty() {
        return None;
    }
    let text = text.strip_prefix('v').or_else(|| text.strip_prefix('V')).unwrap_or(text);
    let text = text.split('-').next().unwrap_or(text);
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let mut numbers = [0u32; 3];
    for (i, part) in parts.iter().take(3).enumerate() {
        numbers[i] = part.parse::<u32>().ok()?;
    }
    Some((numbers[0], numbers[1], numbers[2]))
}

/// 读取 24 小时内的缓存结果；无缓存或已过期返回 None。
fn read_cache(db: &SqliteDatabase) -> Option<UpdateCheckResult> {
    let settings = AppSettingsRepository::new(db);
    let checked_at = settings.get(settings_keys::UPDATE_CHECKED_AT).ok()??;
    let version_raw = settings.get(settings_keys::UPDATE_LATEST_VERSION).ok()??;
    let checked_at = ek_core::time_util::try_parse_utc(&checked_at)?;
    let now = ek_core::time_util::try_parse_utc(&ek_core::time_util::now_utc())?;
    if (now - checked_at).whole_seconds() >= CACHE_DURATION_SECS {
        return None;
    }
    let latest = parse_version(&version_raw)?;
    Some(UpdateCheckResult {
        succeeded: true,
        latest: Some(latest),
    })
}

/// 写入缓存（检查时间 + 最新版本号）。
fn write_cache(db: &SqliteDatabase, latest: (u32, u32, u32)) {
    let settings = AppSettingsRepository::new(db);
    let _ = settings.set(settings_keys::UPDATE_CHECKED_AT, &ek_core::time_util::now_utc());
    let _ = settings.set(
        settings_keys::UPDATE_LATEST_VERSION,
        &format!("{}.{}.{}", latest.0, latest.1, latest.2),
    );
}

/// 执行一次更新检查（阻塞；UI 应放到后台线程调用）。
/// `force=false` 时优先使用 24 小时缓存；任何异常都被吞掉并返回失败结果。
pub fn check_for_update(db: &SqliteDatabase, force: bool) -> UpdateCheckResult {
    if !force {
        if let Some(cached) = read_cache(db) {
            return cached;
        }
    }

    let (major, minor, patch) = current_version();
    let user_agent = format!("GameSaveSync/{major}.{minor}.{patch}");

    let response = ureq::get(LATEST_RELEASE_API)
        .header("User-Agent", &user_agent)
        .header("Accept", "application/vnd.github+json")
        .config()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .call();

    let response = match response {
        Ok(r) => r,
        Err(err) => {
            tracing::info!("检查更新失败（已忽略）: {err}");
            return UpdateCheckResult::failed();
        }
    };

    let body = match response.into_body().read_to_string() {
        Ok(text) => text,
        Err(err) => {
            tracing::info!("检查更新读取响应失败（已忽略）: {err}");
            return UpdateCheckResult::failed();
        }
    };

    let parsed: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(err) => {
            tracing::info!("检查更新响应不是合法 JSON（已忽略）: {err}");
            return UpdateCheckResult::failed();
        }
    };
    let Some(tag) = parsed.get("tag_name").and_then(|v| v.as_str()) else {
        tracing::info!("检查更新失败：响应缺少 tag_name。");
        return UpdateCheckResult::failed();
    };
    let Some(version) = parse_version(tag) else {
        tracing::info!("检查更新失败：无法解析 tag「{tag}」。");
        return UpdateCheckResult::failed();
    };

    write_cache(db, version);
    tracing::info!(
        "检查更新完成：当前 {}.{}.{}，最新 {}.{}.{}。",
        major, minor, patch, version.0, version.1, version.2
    );
    UpdateCheckResult {
        succeeded: true,
        latest: Some(version),
    }
}

/// 用系统默认浏览器打开 GitHub 发布页。
pub fn open_releases_page() {
    let result = std::process::Command::new("cmd")
        .args(["/C", "start", "", RELEASES_PAGE])
        .spawn();
    if let Err(err) = result {
        tracing::warn!("打开更新下载页失败: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_version_handles_prefix_and_prerelease() {
        assert_eq!(parse_version("v1.2.0"), Some((1, 2, 0)));
        assert_eq!(parse_version("V1.2.0-beta"), Some((1, 2, 0)));
        assert_eq!(parse_version("3.0.0.0"), Some((3, 0, 0)));
        assert_eq!(parse_version(" 2.4 "), Some((2, 4, 0)));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("abc"), None);
    }

    #[test]
    fn current_version_matches_package_version() {
        assert_eq!(current_version(), (3, 0, 0));
    }

    #[test]
    fn failed_result_never_reports_update() {
        let r = UpdateCheckResult::failed();
        assert!(!r.succeeded);
        assert!(!r.has_update());
        assert_eq!(r.latest_display(), "");
    }
}
