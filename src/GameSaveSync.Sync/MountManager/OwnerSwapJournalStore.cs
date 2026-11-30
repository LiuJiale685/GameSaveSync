// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.Text;
using System.Text.Json;
using GameSaveSync.Core.Models;
using GameSaveSync.Core.Services;
using Serilog;

namespace GameSaveSync.Sync.MountManager;

/// <summary>
/// 档案切换事务日志（机器级，docs/多用户方案.md §7.2）。
/// <para>
/// 存放于 %LOCALAPPDATA%/GameSaveSync/journals/swap/&lt;swapId&gt;.json，
/// 不进入任何档案的 state.db——切换档案会换库，写进旧库就再也读不到。
/// </para>
/// </summary>
public sealed class OwnerSwapJournalStore
{
    private readonly string _directory;

    public OwnerSwapJournalStore(string? directory = null)
    {
        _directory = directory ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "GameSaveSync", "journals", "swap");
    }

    public string Directory => _directory;

    /// <summary>新建一个进行中的事务并落盘。</summary>
    public OwnerSwapJournal Begin(string fromProfileId, string toProfileId)
    {
        var journal = new OwnerSwapJournal
        {
            SwapId = Guid.NewGuid().ToString("N"),
            FromProfileId = fromProfileId,
            ToProfileId = toProfileId,
            Status = OwnerSwapStatus.InProgress,
            CreatedAtUtc = UtcClock.Now(),
            UpdatedAtUtc = UtcClock.Now(),
        };
        Save(journal);
        return journal;
    }

    /// <summary>写入（临时文件 + 原子替换，避免断电留下半截 JSON）。</summary>
    public void Save(OwnerSwapJournal journal)
    {
        System.IO.Directory.CreateDirectory(_directory);
        journal.UpdatedAtUtc = UtcClock.Now();
        var path = PathFor(journal.SwapId);
        var json = JsonSerializer.Serialize(journal, RepoJson.SerializerOptions);
        var tempPath = $"{path}.{Guid.NewGuid():N}.tmp";
        File.WriteAllText(tempPath, json, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        File.Move(tempPath, path, overwrite: true);
    }

    /// <summary>读取全部事务；损坏的文件记录日志后跳过。</summary>
    public IReadOnlyList<OwnerSwapJournal> LoadAll()
    {
        if (!System.IO.Directory.Exists(_directory))
            return Array.Empty<OwnerSwapJournal>();

        var result = new List<OwnerSwapJournal>();
        foreach (var path in System.IO.Directory.EnumerateFiles(_directory, "*.json"))
        {
            try
            {
                var json = File.ReadAllText(path, Encoding.UTF8);
                var journal = JsonSerializer.Deserialize<OwnerSwapJournal>(json, RepoJson.SerializerOptions);
                if (journal is not null)
                    result.Add(journal);
            }
            catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException)
            {
                Log.Error(ex, "读取档案切换日志失败，已跳过：{Path}", path);
            }
        }
        return result;
    }

    /// <summary>读取所有未完成的事务（启动自检用）。</summary>
    public IReadOnlyList<OwnerSwapJournal> LoadInProgress()
        => LoadAll().Where(j => j.Status == OwnerSwapStatus.InProgress).ToList();

    public string PathFor(string swapId) => Path.Combine(_directory, $"{swapId}.json");
}
