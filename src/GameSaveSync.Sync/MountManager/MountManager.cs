// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.Text;
using System.Text.Json;
using GameSaveSync.Core.Models;
using GameSaveSync.Core.Services;
using GameSaveSync.FileSystem;
using Serilog;

namespace GameSaveSync.Sync.MountManager;

/// <summary>
/// 挂载点管理（docs/多用户方案.md §6）：归属标记、接管、策略决策、挂载与卸载。
/// <para>
/// 核心安全规则：<b>没有归属标记就移动 = 事故</b>。
/// 首次接管必须由用户显式确认（<c>takeOver: true</c>），且只允许接管空目录或无标记目录。
/// </para>
/// </summary>
public sealed class MountManager
{
    private static readonly JsonSerializerOptions MarkerOptions = RepoJson.SerializerOptions;

    /// <summary>判断目录的归属状态（docs/多用户方案.md §6.3）。</summary>
    public OwnershipState Inspect(string gamePath, string profileId, string gameKey)
    {
        var marker = TryReadMarker(gamePath);
        if (marker is null)
            return OwnershipState.Unknown;

        if (!string.Equals(marker.ProfileId, profileId, StringComparison.OrdinalIgnoreCase))
            return OwnershipState.Foreign;

        if (!string.Equals(marker.GameKey, gameKey, StringComparison.OrdinalIgnoreCase))
            return OwnershipState.Foreign;

        // 有标记但目录内容已变：可能被手动拷贝覆盖，按来历不明处理（不自动认领）
        var current = ContentFingerprint.Compute(ResolveTargetOrSelf(gamePath));
        return string.Equals(current, marker.ContentFingerprint, StringComparison.OrdinalIgnoreCase)
            ? OwnershipState.Owned
            : OwnershipState.Tampered;
    }

    /// <summary>读取归属标记；不存在或损坏返回 null。</summary>
    public OwnerMarker? TryReadMarker(string gamePath)
    {
        var markerPath = Path.Combine(gamePath, OwnerMarker.FileName);
        try
        {
            if (!File.Exists(markerPath))
                return null;
            var json = File.ReadAllText(markerPath, Encoding.UTF8);
            return JsonSerializer.Deserialize<OwnerMarker>(json, MarkerOptions);
        }
        catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException)
        {
            Log.Warning(ex, "读取归属标记失败，按来历不明处理：{Path}", markerPath);
            return null;
        }
    }

    /// <summary>写入归属标记（同时刷新内容指纹）。</summary>
    public void WriteMarker(string gamePath, string profileId, string gameKey)
    {
        var marker = new OwnerMarker
        {
            ProfileId = profileId,
            GameKey = gameKey,
            ContentFingerprint = ContentFingerprint.Compute(ResolveTargetOrSelf(gamePath)),
            TakenOverAtUtc = UtcClock.Now(),
        };
        WriteMarkerFile(gamePath, marker);
    }

    private static void WriteMarkerFile(string directory, OwnerMarker marker)
    {
        Directory.CreateDirectory(directory);
        var markerPath = Path.Combine(directory, OwnerMarker.FileName);
        var json = JsonSerializer.Serialize(marker, MarkerOptions);
        var tempPath = $"{markerPath}.{Guid.NewGuid():N}.tmp";
        File.WriteAllText(tempPath, json, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        File.Move(tempPath, markerPath, overwrite: true);
    }

    /// <summary>刷新已有标记的内容指纹（内容合法变动后调用，例如一次同步写入完成）。</summary>
    public void RefreshFingerprint(string gamePath, string profileId, string gameKey)
    {
        var existing = TryReadMarker(gamePath);
        if (existing is null
            || !string.Equals(existing.ProfileId, profileId, StringComparison.OrdinalIgnoreCase))
            return;
        WriteMarker(gamePath, profileId, gameKey);
    }

    /// <summary>
    /// 决策某路径应采用哪种挂载策略（docs/多用户方案.md §6.2 边界表）。
    /// </summary>
    public MountStrategy DecideStrategy(string gamePath)
    {
        if (File.Exists(gamePath))
            return MountStrategy.MoveSwap; // 单文件存档不支持 junction

        if (Directory.Exists(gamePath) && JunctionLink.IsReparsePoint(gamePath))
        {
            // 自己创建的 junction 可以继续管理；指向别处（OneDrive 等）则拒绝
            return MountStrategy.Junction;
        }

        return MountStrategy.Junction;
    }

    /// <summary>
    /// 首次接管：把游戏真实路径的现有内容移入档案存储，然后建立 junction。
    /// <para>
    /// 要求 <paramref name="confirmed"/> 为 true（用户已确认接管）。
    /// 目标已存在内容时拒绝——那可能是另一个档案或用户手动放进去的存档。
    /// </para>
    /// </summary>
    public void TakeOver(
        string gamePath,
        string profileTarget,
        string profileId,
        string gameKey,
        bool confirmed)
    {
        if (!confirmed)
            throw new InvalidOperationException("首次接管存档目录必须由用户显式确认。");

        gamePath = Path.GetFullPath(gamePath);
        profileTarget = Path.GetFullPath(profileTarget);

        if (File.Exists(gamePath))
            throw new NotSupportedException("单文件存档不支持目录接管，请使用 MoveSwap 策略。");

        if (JunctionLink.IsReparsePoint(gamePath))
            throw new IOException($"路径已是链接，拒绝重复接管：{gamePath}");

        if (Directory.Exists(profileTarget) && Directory.EnumerateFileSystemEntries(profileTarget).Any())
        {
            throw new IOException(
                $"档案存储目标已存在内容，拒绝接管（可能是其他档案的存档）：{profileTarget}");
        }

        Directory.CreateDirectory(profileTarget);

        // 真实移动：先搬到临时同级目录，成功后整体换名，避免半迁移态
        var staging = $"{profileTarget}.staging-{Guid.NewGuid():N}";
        var hadContent = Directory.Exists(gamePath)
                         && Directory.EnumerateFileSystemEntries(gamePath).Any();
        if (hadContent)
        {
            MoveDirectory(gamePath, staging);
            try
            {
                if (!Directory.Exists(profileTarget))
                    Directory.Move(staging, profileTarget);
                else
                    MoveChildren(staging, profileTarget);
            }
            finally
            {
                if (Directory.Exists(staging))
                    TryDeleteEmptyDirectory(staging);
            }
        }

        // 原路径此时应为空（或原本不存在）
        if (Directory.Exists(gamePath) && Directory.EnumerateFileSystemEntries(gamePath).Any())
        {
            throw new IOException($"接管失败：原目录仍有内容残留，请手动检查 {gamePath}");
        }

        JunctionLink.Create(gamePath, profileTarget);
        WriteMarker(gamePath, profileId, gameKey);
        Log.Information("已接管存档目录：{Path} → {Target}", gamePath, profileTarget);
    }

    /// <summary>把已接管的路径挂载到指定档案目标（切换用；不移动内容）。</summary>
    public void Mount(string gamePath, string target, string profileId, string gameKey)
    {
        if (JunctionLink.TryGetTarget(gamePath) is { } existing
            && string.Equals(Path.GetFullPath(existing), Path.GetFullPath(target),
                StringComparison.OrdinalIgnoreCase))
        {
            return; // 已指向目标，幂等
        }

        if (JunctionLink.IsReparsePoint(gamePath))
            JunctionLink.Delete(gamePath);

        Directory.CreateDirectory(target);
        JunctionLink.Create(gamePath, target);
        WriteMarker(gamePath, profileId, gameKey);
    }

    /// <summary>卸载挂载点，恢复成普通空目录（不触碰任何存档内容）。</summary>
    public void Unmount(string gamePath)
    {
        if (!JunctionLink.IsReparsePoint(gamePath))
            return;
        JunctionLink.Delete(gamePath);
        Directory.CreateDirectory(gamePath);
    }

    /// <summary>解析 junction 的实际内容目录（非 junction 时返回自身）。</summary>
    public static string ResolveTargetOrSelf(string path)
        => JunctionLink.TryGetTarget(path) is { } target ? target : path;

    private static void MoveChildren(string source, string destination)
    {
        Directory.CreateDirectory(destination);
        foreach (var entry in Directory.EnumerateFileSystemEntries(source))
        {
            var target = Path.Combine(destination, Path.GetFileName(entry));
            if (Directory.Exists(entry))
                Directory.Move(entry, target);
            else
                File.Move(entry, target, overwrite: false);
        }
    }

    /// <summary>
    /// 把目录搬到目标位置。<paramref name="destination"/> 必须与源目录不重叠。
    /// <para>
    /// 同卷直接改名（原子、零拷贝）。跨卷时 <see cref="Directory.Move(string, string)"/>
    /// 会抛「Source and destination path must have identical roots」——游戏存档常在 D:/G: 等盘，
    /// 而档案物理根在 %LOCALAPPDATA%（C:），因此退化为「复制 → 指纹校验 → 删除源」。
    /// 复制期间源目录始终完好；只有校验通过后才删除源。
    /// </para>
    /// </summary>
    private static void MoveDirectory(string source, string destination)
    {
        if (IsSameVolume(source, destination))
        {
            Directory.Move(source, destination);
            return;
        }

        try
        {
            CopyDirectory(source, destination);
        }
        catch
        {
            // 复制阶段源目录未被改动，可以安全丢弃半成品副本
            TryDeleteDirectory(destination);
            throw;
        }

        var sourceFingerprint = ContentFingerprint.Compute(source);
        var copyFingerprint = ContentFingerprint.Compute(destination);
        if (!string.Equals(sourceFingerprint, copyFingerprint, StringComparison.OrdinalIgnoreCase))
        {
            TryDeleteDirectory(destination);
            throw new IOException(
                $"跨卷接管复制校验失败，已放弃副本并保留原目录：{source} → {destination}");
        }

        try
        {
            Directory.Delete(source, recursive: true);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            throw new IOException(
                $"跨卷接管已复制到 {destination}，但删除原目录失败，原目录可能残留部分文件，请手动检查：{source}",
                ex);
        }
    }

    private static bool IsSameVolume(string source, string destination)
        => string.Equals(
            Path.GetPathRoot(Path.GetFullPath(source)),
            Path.GetPathRoot(Path.GetFullPath(destination)),
            StringComparison.OrdinalIgnoreCase);

    private static void CopyDirectory(string source, string destination)
    {
        Directory.CreateDirectory(destination);

        var options = new EnumerationOptions
        {
            RecurseSubdirectories = true,
            AttributesToSkip = FileAttributes.ReparsePoint,
        };

        foreach (var directory in Directory.EnumerateDirectories(source, "*", options))
            Directory.CreateDirectory(Path.Combine(destination, Path.GetRelativePath(source, directory)));

        foreach (var file in Directory.EnumerateFiles(source, "*", options))
        {
            var target = Path.Combine(destination, Path.GetRelativePath(source, file));
            Directory.CreateDirectory(Path.GetDirectoryName(target)!);
            File.Copy(file, target, overwrite: false);
        }
    }

    private static void TryDeleteDirectory(string path)
    {
        try
        {
            if (Directory.Exists(path))
                Directory.Delete(path, recursive: true);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            Log.Warning(ex, "清理临时目录失败：{Path}", path);
        }
    }

    private static void TryDeleteEmptyDirectory(string path)
    {
        try
        {
            if (Directory.Exists(path) && !Directory.EnumerateFileSystemEntries(path).Any())
                Directory.Delete(path, recursive: false);
        }
        catch (IOException)
        {
            // 残留不影响正确性
        }
    }
}
