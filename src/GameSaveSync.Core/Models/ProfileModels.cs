// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.Text.Json.Serialization;
using GameSaveSync.Core.Services;

namespace GameSaveSync.Core.Models;

/// <summary>
/// 本机档案（Profile = 玩家 × 本机，见 docs/多用户方案.md §5）。
/// 清单与当前档案存放于机器级 profiles.json，不属于任何一个档案的 state.db。
/// </summary>
public sealed class ProfileRecord
{
    [JsonPropertyOrder(0)]
    public string ProfileId { get; set; } = string.Empty;

    /// <summary>玩家身份（跨机器稳定），对应共享仓库 players/&lt;playerId&gt;.json。</summary>
    [JsonPropertyOrder(1)]
    public string PlayerId { get; set; } = string.Empty;

    [JsonPropertyOrder(2)]
    public string DisplayName { get; set; } = string.Empty;

    /// <summary>
    /// 默认档案（老数据升级而来）：沿用原有 gameId 作为仓库路径键，老仓库与老 state.db 零迁移。
    /// </summary>
    [JsonPropertyOrder(3)]
    public bool IsDefault { get; set; }

    [JsonPropertyOrder(4)]
    public string CreatedAtUtc { get; set; } = string.Empty;

    /// <summary>
    /// 头像图片路径（绝对路径，指向 profiles/&lt;profileId&gt;/avatar.*）。
    /// 为空表示未设置头像，界面显示档案名首字。
    /// </summary>
    [JsonPropertyOrder(5)]
    public string AvatarPath { get; set; } = string.Empty;
}

/// <summary>
/// %LOCALAPPDATA%/GameSaveSync/profiles.json — 档案清单、当前档案与机器级配置。
/// 仓库路径必须在这里：每档案一库后若仍存在 state.db，A/B 会指向不同仓库，
/// 破坏「共享仓库 + 档案命名空间」前提（方案 §8）。
/// </summary>
public sealed class ProfilesFile
{
    public const int CurrentSchemaVersion = 1;

    [JsonPropertyOrder(0)]
    public int SchemaVersion { get; set; } = CurrentSchemaVersion;

    [JsonPropertyOrder(1)]
    public string RepoPath { get; set; } = string.Empty;

    [JsonPropertyOrder(2)]
    public string CurrentProfileId { get; set; } = string.Empty;

    [JsonPropertyOrder(3)]
    public List<ProfileRecord> Profiles { get; set; } = new();

    /// <summary>
    /// 档案选择窗口底部勾选框的持久化状态：
    /// 勾选后下次启动默认勾选（未操作 3 秒自动进入上次档案），取消后下次也默认取消。
    /// </summary>
    [JsonPropertyOrder(4)]
    public bool AutoEnter { get; set; }

    public ProfileRecord? Find(string? profileId)
        => profileId is null
            ? null
            : Profiles.FirstOrDefault(p => string.Equals(p.ProfileId, profileId, StringComparison.OrdinalIgnoreCase));

    /// <summary>当前档案；记录缺失时回退到默认档案，再回退到第一个。</summary>
    public ProfileRecord? GetCurrent()
        => Find(CurrentProfileId)
           ?? Profiles.FirstOrDefault(p => p.IsDefault)
           ?? Profiles.FirstOrDefault();
}

/// <summary>
/// 运行期档案上下文（Desktop 启动时从 profiles.json 读入并注入门面服务）。
/// </summary>
/// <param name="ProfileId">本机档案 ID（state.db 目录名）。</param>
/// <param name="PlayerId">玩家 ID（共享仓库命名空间）；空串表示不启用玩家作用域（仅测试/老调用）。</param>
/// <param name="DisplayName">档案显示名（追加到设备名，便于在仓库中区分）。</param>
/// <param name="IsDefault">默认档案：仓库游戏键沿用原 gameId，兼容老仓库。</param>
public sealed record ProfileContext(string ProfileId, string PlayerId, string DisplayName, bool IsDefault)
{
    /// <summary>未启用多用户时的行为：不写 players 文件、按全仓库列出游戏、游戏键即原 gameId。</summary>
    public static ProfileContext Legacy { get; } = new("default", string.Empty, string.Empty, IsDefault: true);

    /// <summary>是否按玩家作用域组织仓库（启用后玩家的 DAG、绑定列表互不可见）。</summary>
    public bool IsPlayerScoped => !string.IsNullOrEmpty(PlayerId);

    /// <summary>逻辑游戏键 → 仓库游戏键（GUID 形态）。默认档案保持恒等，老仓库无需迁移。</summary>
    public string ResolveRepoGameId(string logicalGameKey)
        => IsDefault ? logicalGameKey : RepoGameIds.Derive(PlayerId, logicalGameKey);

    /// <summary>仓库中登记的设备名：非默认档案追加档案显示名以便区分。</summary>
    public string DecoratedDeviceName(string machineName)
        => IsPlayerScoped && !IsDefault && DisplayName.Length > 0
            ? $"{machineName} ({DisplayName})"
            : machineName;
}
