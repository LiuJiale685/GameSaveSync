// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 仓库内部逻辑路径（key）规范，对应方案 §4.2 的目录结构。
//! 所有仓库读写都通过 key 进行，由存储适配层映射为物理路径。

use crate::protocol::{APPLICATION_NAME, SHA256_HEX_LEN, is_valid_sha256_hex};
use uuid::Uuid;

/// 仓库根元数据 key。
pub const REPO_INFO_KEY: &str = "repo.json";

/// devices 前缀。
pub const DEVICES_PREFIX: &str = "devices/";

/// games 前缀。
pub const GAMES_PREFIX: &str = "games/";

/// players 前缀。
pub const PLAYERS_PREFIX: &str = "players/";

/// objects 前缀。
pub const OBJECTS_PREFIX: &str = "objects/sha256/";

/// 应用标识（用于校验）。
pub fn is_supported_application(app: &str) -> bool {
    app == APPLICATION_NAME
}

/// 规范化 GUID 字符串（小写、带连字符的标准 D 格式）。
pub fn normalize_guid(value: &str) -> Result<String, uuid::Error> {
    Uuid::parse_str(value.trim()).map(|u| u.hyphenated().to_string())
}

/// 校验短设备 ID：8 位小写十六进制。
pub fn is_valid_device_short_id(value: &str) -> bool {
    value.len() == 8 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 设备短 ID（GUID 前 8 位）。
pub fn device_short_id(device_id: &str) -> Result<String, uuid::Error> {
    let normalized = normalize_guid(device_id)?;
    Ok(normalized[..8].to_owned())
}

/// devices/<uuid>.json
pub fn device_registration_key(device_id: &str) -> Result<String, uuid::Error> {
    Ok(format!("devices/{}.json", normalize_guid(device_id)?))
}

/// games/<game-id>/game.json
pub fn game_info_key(game_id: &str) -> Result<String, uuid::Error> {
    Ok(format!("games/{}/game.json", normalize_guid(game_id)?))
}

/// games/<game-id>/settings.json
pub fn game_settings_key(game_id: &str) -> Result<String, uuid::Error> {
    Ok(format!("games/{}/settings.json", normalize_guid(game_id)?))
}

/// games/<game-id>/manifests/<manifest-hash>.json
pub fn manifest_key(game_id: &str, manifest_hash: &str) -> Result<String, uuid::Error> {
    Ok(format!(
        "games/{}/manifests/{manifest_hash}.json",
        normalize_guid(game_id)?
    ))
}

/// games/<game-id>/commits/<device8>/<commit-id>.json
pub fn commit_key(game_id: &str, device_id: &str, commit_id: &str) -> Result<String, uuid::Error> {
    Ok(format!(
        "games/{}/commits/{}/{}.json",
        normalize_guid(game_id)?,
        device_short_id(device_id)?,
        normalize_guid(commit_id)?
    ))
}

/// games/<game-id>/commits/
pub fn commits_prefix(game_id: &str) -> Result<String, uuid::Error> {
    Ok(format!("games/{}/commits/", normalize_guid(game_id)?))
}

/// games/<game-id>/sessions/<device8>/<session-id>.json
pub fn session_key(game_id: &str, device_id: &str, session_id: &str) -> Result<String, uuid::Error> {
    Ok(format!(
        "games/{}/sessions/{}/{}.json",
        normalize_guid(game_id)?,
        device_short_id(device_id)?,
        normalize_guid(session_id)?
    ))
}

/// games/<game-id>/sessions/
pub fn sessions_prefix(game_id: &str) -> Result<String, uuid::Error> {
    Ok(format!("games/{}/sessions/", normalize_guid(game_id)?))
}

/// players/<playerId>.json
pub fn player_key(player_id: &str) -> Result<String, uuid::Error> {
    Ok(format!("players/{}.json", normalize_guid(player_id)?))
}

/// objects/sha256/<hash前2位>/<完整hash>
pub fn object_key(sha256: &str) -> Result<String, String> {
    if !is_valid_sha256_hex(sha256) {
        return Err(format!("非法的小写 sha256: {sha256}"));
    }
    Ok(format!("objects/sha256/{}/{}", &sha256[..2], sha256))
}

/// 从 objects 目录下的文件名提取 sha256；非规范命名返回 None（网盘冲突副本容忍，T18）。
pub fn try_get_object_sha256_from_file_name(file_name: &str) -> Option<String> {
    if file_name.len() == SHA256_HEX_LEN && is_valid_sha256_hex(file_name) {
        Some(file_name.to_owned())
    } else {
        None
    }
}

/// 从 commits/sessions 目录下的文件名提取 GUID；非规范命名返回 None。
pub fn try_get_guid_from_file_name(file_name: &str) -> Option<String> {
    let lower = file_name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".json")?;
    let parsed = normalize_guid(stem).ok()?;
    if parsed == stem {
        Some(parsed)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_keys_are_normalized() {
        let guid = "0B6F3E2A-9A9A-4C2E-9F01-0000000000AA";
        assert_eq!(
            game_info_key(guid).unwrap(),
            "games/0b6f3e2a-9a9a-4c2e-9f01-0000000000aa/game.json"
        );
        assert_eq!(device_short_id(guid).unwrap(), "0b6f3e2a");
        assert!(is_valid_device_short_id("0b6f3e2a"));
        assert!(!is_valid_device_short_id("0B6F3E2A"));
        assert!(!is_valid_device_short_id("0b6f3e2"));
    }

    #[test]
    fn commit_and_session_keys_use_short_device_id() {
        let game = "0b6f3e2a-9a9a-4c2e-9f01-000000000001";
        let device = "0b6f3e2a-9a9a-4c2e-9f01-000000000002";
        let commit = "0b6f3e2a-9a9a-4c2e-9f01-000000000003";
        assert_eq!(
            commit_key(game, device, commit).unwrap(),
            "games/0b6f3e2a-9a9a-4c2e-9f01-000000000001/commits/0b6f3e2a/0b6f3e2a-9a9a-4c2e-9f01-000000000003.json"
        );
        assert_eq!(
            session_key(game, device, commit).unwrap(),
            "games/0b6f3e2a-9a9a-4c2e-9f01-000000000001/sessions/0b6f3e2a/0b6f3e2a-9a9a-4c2e-9f01-000000000003.json"
        );
    }

    #[test]
    fn object_key_requires_lowercase_sha256() {
        let sha = "a".repeat(64);
        assert_eq!(
            object_key(&sha).unwrap(),
            format!("objects/sha256/aa/{sha}")
        );
        assert!(object_key(&"A".repeat(64)).is_err());
        assert!(object_key("not-a-hash").is_err());
    }

    #[test]
    fn conflict_copies_are_ignored() {
        let sha = "f".repeat(64);
        assert!(try_get_object_sha256_from_file_name(&sha).is_some());
        assert!(try_get_object_sha256_from_file_name(&format!("{sha} (1)")).is_none());
        assert!(try_get_object_sha256_from_file_name("not-a-sha.txt").is_none());
        assert!(try_get_object_sha256_from_file_name(&sha[..8]).is_none());
    }

    #[test]
    fn guid_file_names_reject_conflict_copies() {
        let guid = "0b6f3e2a-9a9a-4c2e-9f01-0000000000bb";
        assert_eq!(
            try_get_guid_from_file_name(&format!("{guid}.json")),
            Some(guid.to_owned())
        );
        assert!(try_get_guid_from_file_name(&format!("{guid} (1).json")).is_none());
        assert!(try_get_guid_from_file_name("random-name.json").is_none());
    }
}
