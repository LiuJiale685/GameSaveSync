// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.Security.Cryptography;
using System.Text;

namespace GameSaveSync.Core.Services;

/// <summary>
/// 仓库游戏键（repoGameId）的确定性推导（docs/多用户方案.md §5.1）。
/// <para>
/// 约束：<see cref="RepoPaths"/> 的所有 key 方法都会经 NormalizeGuid 做 Guid.Parse 校验，
/// 因此 repoGameId 必须是合法 GUID。这里取 sha256(playerId + 逻辑游戏键) 的前 16 字节按 GUID 排布，
/// 同一（玩家 × 游戏）在任何机器上都得到同一个 repoGameId。
/// </para>
/// </summary>
public static class RepoGameIds
{
    /// <summary>由玩家与逻辑游戏键推导仓库游戏键（GUID 形态，确定性）。</summary>
    public static string Derive(string playerId, string logicalGameKey)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(playerId);
        ArgumentException.ThrowIfNullOrWhiteSpace(logicalGameKey);

        var material = string.Concat(
            playerId.Trim().ToLowerInvariant(), ":", logicalGameKey.Trim().ToLowerInvariant());
        var hash = SHA256.HashData(Encoding.UTF8.GetBytes(material));
        return new Guid(hash.AsSpan(0, 16)).ToString("D");
    }
}
