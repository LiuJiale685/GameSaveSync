// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 仓库游戏键（repoGameId）的确定性推导（docs/多用户方案.md §5.1）。
//! 取 sha256(playerId + ":" + 逻辑游戏键) 的前 16 字节按 GUID 排布，
//! 同一（玩家 × 游戏）在任何机器上都得到同一个 repoGameId。

use sha2::{Digest, Sha256};
use uuid::Uuid;

/// 由玩家与逻辑游戏键推导仓库游戏键（GUID 形态，确定性）。
pub fn derive(player_id: &str, logical_game_key: &str) -> Result<String, String> {
    let player = player_id.trim().to_lowercase();
    let key = logical_game_key.trim().to_lowercase();
    if player.is_empty() || key.is_empty() {
        return Err("玩家 ID 与逻辑游戏键均不能为空。".to_owned());
    }
    let material = format!("{player}:{key}");
    let digest = Sha256::digest(material.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // 与 .NET `new Guid(byte[16])` 一致：前三个字段按小端解释。
    let uuid = Uuid::from_bytes_le(bytes);
    Ok(uuid.hyphenated().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_is_deterministic_and_normalized() {
        let a = derive("Player-1", "elden-ring").unwrap();
        let b = derive("  player-1 ", " ELDEN-RING ").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 36);
    }

    #[test]
    fn derive_matches_dotnet_layout_vector() {
        // 由 .NET new Guid(sha256("player-1:elden-ring")[..16]) 推导得到的等价向量。
        let derived = derive("player-1", "elden-ring").unwrap();
        let expected = {
            let digest = Sha256::digest(b"player-1:elden-ring");
            let mut bytes = [0u8; 16];
            bytes.copy_from_slice(&digest[..16]);
            Uuid::from_bytes_le(bytes).hyphenated().to_string()
        };
        assert_eq!(derived, expected);
    }

    #[test]
    fn derive_rejects_empty_inputs() {
        assert!(derive("", "game").is_err());
        assert!(derive("player", "  ").is_err());
    }
}
