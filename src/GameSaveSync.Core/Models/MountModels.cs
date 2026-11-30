// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.Text.Json.Serialization;

namespace GameSaveSync.Core.Models;

/// <summary>
/// 每游戏挂载策略（docs/多用户方案.md §6.2）。
/// </summary>
public enum MountStrategy
{
    /// <summary>目录 junction（默认）：切换只改指向，秒级完成。</summary>
    Junction = 0,

    /// <summary>真实移动互换：适用于单文件存档或已在云盘目录内的路径。</summary>
    MoveSwap = 1,

    /// <summary>不接管，只提示（反作弊 / 启动器解析真实路径等）。</summary>
    Unsupported = 2,
}

/// <summary>
/// 受管目录的归属标记（.gss-owner.json，docs/多用户方案.md §6.3）。
/// <para>
/// 用于区分「本档案的 / 别的档案的 / 来历不明」三种状态。
/// <b>没有标记就移动 = 事故</b>：老用户升级、B 手动拷入的存档都算「来历不明」，必须走接管确认。
/// </para>
/// </summary>
public sealed class OwnerMarker
{
    public const string FileName = ".gss-owner.json";

    [JsonPropertyOrder(0)]
    public int SchemaVersion { get; set; } = 1;

    [JsonPropertyOrder(1)]
    public string ProfileId { get; set; } = string.Empty;

    /// <summary>逻辑游戏键（跨档案稳定，用于识别同一游戏）。</summary>
    [JsonPropertyOrder(2)]
    public string GameKey { get; set; } = string.Empty;

    /// <summary>接管时的内容指纹（文件数 + 大小 + 最新修改时间的摘要）。</summary>
    [JsonPropertyOrder(3)]
    public string ContentFingerprint { get; set; } = string.Empty;

    [JsonPropertyOrder(4)]
    public string TakenOverAtUtc { get; set; } = string.Empty;
}

/// <summary>归属判定结果（docs/多用户方案.md §6.3 表格）。</summary>
public enum OwnershipState
{
    /// <summary>无标记：来历不明，必须走接管确认。</summary>
    Unknown = 0,

    /// <summary>标记 profileId 与当前一致：本档案的，直接使用。</summary>
    Owned = 1,

    /// <summary>标记 profileId 不同：别的档案的，提示冲突并要求显式处理。</summary>
    Foreign = 2,

    /// <summary>有标记但指纹不匹配：被外部改动过，按来历不明处理。</summary>
    Tampered = 3,
}

/// <summary>一条挂载记录（本机 SQLite 的 Mounts 表，docs/多用户方案.md §8）。</summary>
public sealed record MountRecord(
    string ProfileId,
    string GameId,
    string GamePath,
    string TargetPath,
    MountStrategy Strategy,
    string OwnerToken,
    string CreatedAt);

/// <summary>
/// 档案切换事务的明细（机器级 swap journal，docs/多用户方案.md §7.2）。
/// <para>
/// 不能放进 state.db：切换档案 = 换 DB，InProgress 的记录写在切换前的库里，
/// 重启后按新档案打开就再也读不到。因此存 %LOCALAPPDATA%/GameSaveSync/journals/swap/。
/// </para>
/// </summary>
public sealed class OwnerSwapJournal
{
    public const int CurrentSchemaVersion = 1;

    [JsonPropertyOrder(0)]
    public int SchemaVersion { get; set; } = CurrentSchemaVersion;

    [JsonPropertyOrder(1)]
    public string SwapId { get; set; } = string.Empty;

    [JsonPropertyOrder(2)]
    public string FromProfileId { get; set; } = string.Empty;

    [JsonPropertyOrder(3)]
    public string ToProfileId { get; set; } = string.Empty;

    [JsonPropertyOrder(4)]
    public OwnerSwapStatus Status { get; set; } = OwnerSwapStatus.InProgress;

    [JsonPropertyOrder(5)]
    public string CreatedAtUtc { get; set; } = string.Empty;

    [JsonPropertyOrder(6)]
    public string UpdatedAtUtc { get; set; } = string.Empty;

    [JsonPropertyOrder(7)]
    public List<OwnerSwapEntry> Entries { get; set; } = new();
}

/// <summary>单个挂载点在切换事务中的前后状态。</summary>
public sealed class OwnerSwapEntry
{
    [JsonPropertyOrder(0)]
    public string GameId { get; set; } = string.Empty;

    [JsonPropertyOrder(1)]
    public string Path { get; set; } = string.Empty;

    /// <summary>切换前指向（null 表示切换前未挂载）。</summary>
    [JsonPropertyOrder(2)]
    public string? OldTarget { get; set; }

    /// <summary>切换后指向（null 表示切换后应卸载）。</summary>
    [JsonPropertyOrder(3)]
    public string? NewTarget { get; set; }

    [JsonPropertyOrder(4)]
    public MountStrategy Strategy { get; set; }

    /// <summary>该条目是否已应用（断点续作 / 回滚依据）。</summary>
    [JsonPropertyOrder(5)]
    public bool Applied { get; set; }
}

/// <summary>档案切换事务状态。</summary>
public enum OwnerSwapStatus
{
    InProgress = 0,
    Completed = 1,
    RolledBack = 2,
}
