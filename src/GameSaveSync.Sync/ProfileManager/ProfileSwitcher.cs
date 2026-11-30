// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using GameSaveSync.Core.Interfaces;
using GameSaveSync.Core.Models;
using GameSaveSync.Core.Services;
using GameSaveSync.Data.Repositories;
using GameSaveSync.FileSystem;
using GameSaveSync.Sync.MountManager;
using Serilog;

namespace GameSaveSync.Sync.ProfileManager;

/// <summary>切换前的拒绝原因（docs/多用户方案.md §7.4：一律明确报错，不静默降级）。</summary>
public sealed record ProfileSwitchBlocker(string? RunningGame, string Reason);

/// <summary>切换结果。</summary>
public sealed record ProfileSwitchResult(
    bool Success,
    string SwapId,
    IReadOnlyList<string> Messages,
    string? Error = null)
{
    public static ProfileSwitchResult Ok(string swapId, IReadOnlyList<string> messages)
        => new(true, swapId, messages);

    public static ProfileSwitchResult Fail(string swapId, string error)
        => new(false, swapId, Array.Empty<string>(), error);
}

/// <summary>确保当前档案挂载状态的结果。</summary>
public sealed record EnsureMountsResult(
    IReadOnlyList<string> Mounted,
    IReadOnlyList<string> NeedsTakeOver);

/// <summary>
/// 档案切换编排（docs/多用户方案.md §7 / 第 4 步）：
/// 首次接管 → 离线全量卸载 →（重启后）按需挂载，全程事务化 Journal，失败回滚。
/// <para>
/// 接管是唯一一次真实移动；之后切换只增删 junction 指向，不复制存档。
/// 因此必须在游戏进程全部退出时执行。
/// </para>
/// </summary>
public sealed class ProfileSwitcher
{
    private const string SwapJournalDirectoryName = "swap";

    private readonly MountManager.MountManager _mount;
    private readonly MountRepository _mounts;
    private readonly OwnerSwapJournalStore _journals;
    private readonly IGameProcessChecker _processChecker;

    public ProfileSwitcher(
        MountManager.MountManager mount,
        MountRepository mounts,
        OwnerSwapJournalStore journals,
        IGameProcessChecker processChecker)
    {
        _mount = mount;
        _mounts = mounts;
        _journals = journals;
        _processChecker = processChecker;
    }

    /// <summary>检查是否可以切换档案。返回 null 表示允许（§7.4）。</summary>
    public async Task<ProfileSwitchBlocker?> CheckAsync(
        IReadOnlyList<LocalGameConfig> games,
        CancellationToken ct = default)
    {
        // 1) 相关游戏正在运行 → 拒绝（切换会拆挂载，进程持有句柄会被破坏）
        foreach (var game in games)
        {
            if (game.ProcessNames.Count == 0)
                continue;
            if (await _processChecker.IsAnyRunningAsync(
                    game.ProcessNames,
                    string.IsNullOrEmpty(game.ExecutablePath) ? null : game.ExecutablePath,
                    ct).ConfigureAwait(false))
            {
                return new ProfileSwitchBlocker(game.Name, $"游戏“{game.Name}”正在运行，请先退出。");
            }
        }

        // 2) 存在未完成的切换事务 → 拒绝（必须先由启动自检回滚）
        if (_journals.LoadInProgress().Count > 0)
            return new ProfileSwitchBlocker(null, "存在未完成的档案切换事务，请重启应用以完成回滚。");

        return null;
    }

    /// <summary>列出切换前需要「首次接管」的目录（真实目录且有内容，尚未成为挂载点）。</summary>
    public IReadOnlyList<string> FindPendingTakeOvers(IReadOnlyList<LocalGameConfig> games)
    {
        var result = new List<string>();
        foreach (var game in games)
        {
            var path = NormalizePath(game.SavePath);
            if (path is null || File.Exists(path))
                continue;
            if (JunctionLink.TryGetTarget(path) is not null)
                continue;
            if (Directory.Exists(path) && Directory.EnumerateFileSystemEntries(path).Any())
                result.Add(path);
        }
        return result;
    }

    /// <summary>
    /// 下线当前档案：首次接管未受管目录 → 卸载全部挂载点。
    /// <para>
    /// 不在此处挂载目标档案——切换后应用会重启进入目标档案，
    /// 由 <see cref="EnsureMounted"/> 按目标档案自己的游戏配置挂载。
    /// </para>
    /// </summary>
    /// <param name="current">当前档案上下文。</param>
    /// <param name="games">当前档案的游戏（含本机存档路径）。</param>
    /// <param name="savesRoot">当前档案的存档物理根（profiles/&lt;id&gt;/saves）。</param>
    /// <param name="targetProfileId">目标档案 ID（仅用于事务记录）。</param>
    /// <param name="confirmTakeOver">用户是否已确认「首次接管会真实移动存档」。</param>
    public ProfileSwitchResult SwitchOffline(
        ProfileContext current,
        IReadOnlyList<LocalGameConfig> games,
        string savesRoot,
        string targetProfileId,
        bool confirmTakeOver)
    {
        // 单文件存档不支持 junction 挂载：明确报错，不静默跳过
        foreach (var game in games)
        {
            var path = NormalizePath(game.SavePath);
            if (path is not null && File.Exists(path))
                return ProfileSwitchResult.Fail(
                    string.Empty, $"单文件存档暂不支持档案切换（仅支持目录）：{path}");
        }

        var takeOvers = FindPendingTakeOvers(games);
        if (takeOvers.Count > 0 && !confirmTakeOver)
        {
            return ProfileSwitchResult.Fail(
                string.Empty,
                "以下存档目录尚未接管，需用户确认后才能切换：" + string.Join("；", takeOvers));
        }

        var journal = _journals.Begin(current.ProfileId, targetProfileId);
        var messages = new List<string>();

        try
        {
            // 1) 首次接管：真实移动进档案存储并建立链接（唯一一次文件移动）
            foreach (var path in takeOvers)
            {
                var game = games.First(g =>
                    string.Equals(NormalizePath(g.SavePath), path, StringComparison.OrdinalIgnoreCase));
                var destination = TargetFor(game, savesRoot);
                _mount.TakeOver(path, destination, current.ProfileId, game.GameId, confirmed: true);
                _mounts.UpsertAsync(new MountRecord(
                    current.ProfileId, game.GameId, path, destination,
                    MountStrategy.Junction, game.GameId, UtcClock.Now())).GetAwaiter().GetResult();
                messages.Add($"已接管：{path} → {destination}");
            }

            // 2) 事务明细：本次要卸载的路径及其切换前指向
            foreach (var game in games)
            {
                var path = NormalizePath(game.SavePath);
                if (path is null || File.Exists(path))
                    continue;
                var oldTarget = JunctionLink.TryGetTarget(path);
                if (oldTarget is null)
                    continue;
                journal.Entries.Add(new OwnerSwapEntry
                {
                    GameId = game.GameId,
                    Path = path,
                    OldTarget = oldTarget,
                    NewTarget = null,
                    Strategy = MountStrategy.Junction,
                });
            }
            _journals.Save(journal);

            // 3) 下线：卸载全部挂载点（保留空目录，不触碰任何存档内容）
            foreach (var entry in journal.Entries)
            {
                _mount.Unmount(entry.Path);
                MarkApplied(journal, entry.Path);
                messages.Add($"已卸载：{entry.Path}");
            }

            journal.Status = OwnerSwapStatus.Completed;
            _journals.Save(journal);

            Log.Information("档案下线完成：{From} → {To}（swapId={SwapId}）",
                current.ProfileId, targetProfileId, journal.SwapId);
            return ProfileSwitchResult.Ok(journal.SwapId, messages);
        }
        catch (Exception ex)
        {
            Log.Error(ex, "档案切换失败，开始回滚：{SwapId}", journal.SwapId);
            var rollbackErrors = Rollback(journal);
            var error = rollbackErrors.Count == 0
                ? $"切换失败并已回滚：{ex.Message}"
                : $"切换失败且回滚不完整：{ex.Message}；{string.Join("；", rollbackErrors)}";
            return ProfileSwitchResult.Fail(journal.SwapId, error);
        }
    }

    /// <summary>
    /// 启动自检：确保当前档案的游戏路径指向自己的存档根。
    /// <para>
    /// 上次切换到别的档案后，这些路径的 junction 还指向别处；必须先纠正，
    /// 否则本档案会直接写进别人的存档目录。真实移动一律交给用户确认（返回 NeedsTakeOver）。
    /// </para>
    /// </summary>
    public EnsureMountsResult EnsureMounted(
        ProfileContext active,
        IReadOnlyList<LocalGameConfig> games,
        string savesRoot)
    {
        var mounted = new List<string>();
        var pending = new List<string>();

        foreach (var game in games)
        {
            var path = NormalizePath(game.SavePath);
            if (path is null)
                continue;

            // 单文件存档无法挂载，保持原样（不移动、不接管）
            if (File.Exists(path))
                continue;

            var existing = JunctionLink.TryGetTarget(path);
            if (existing is null
                && Directory.Exists(path)
                && Directory.EnumerateFileSystemEntries(path).Any())
            {
                pending.Add(path); // 有内容但未接管：必须用户确认，绝不自动移动
                continue;
            }

            var expected = TargetFor(game, savesRoot);
            _mount.Mount(path, expected, active.ProfileId, game.GameId);
            _mounts.UpsertAsync(new MountRecord(
                active.ProfileId, game.GameId, path, expected,
                MountStrategy.Junction, game.GameId, UtcClock.Now())).GetAwaiter().GetResult();
            mounted.Add(path);
        }

        return new EnsureMountsResult(mounted, pending);
    }

    /// <summary>对启动自检列出的目录执行接管并挂载（需用户已确认）。</summary>
    public IReadOnlyList<string> TakeOverAndMount(
        ProfileContext active,
        IReadOnlyList<LocalGameConfig> games,
        string savesRoot,
        IReadOnlyList<string> paths)
    {
        var errors = new List<string>();
        foreach (var path in paths)
        {
            var game = games.FirstOrDefault(g =>
                string.Equals(NormalizePath(g.SavePath), path, StringComparison.OrdinalIgnoreCase));
            if (game is null)
                continue;
            try
            {
                var destination = TargetFor(game, savesRoot);
                _mount.TakeOver(path, destination, active.ProfileId, game.GameId, confirmed: true);
                _mounts.UpsertAsync(new MountRecord(
                    active.ProfileId, game.GameId, path, destination,
                    MountStrategy.Junction, game.GameId, UtcClock.Now())).GetAwaiter().GetResult();
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException
                                           or NotSupportedException or InvalidOperationException)
            {
                errors.Add($"{path}: {ex.Message}");
                Log.Error(ex, "接管存档目录失败：{Path}", path);
            }
        }
        return errors;
    }

    /// <summary>
    /// 启动自检：回滚所有 InProgress 的切换事务（保守策略，绝不「往前完成」，
    /// 见 docs/多用户方案.md §7.3）。返回回滚的错误列表。
    /// </summary>
    public IReadOnlyList<string> RecoverInProgressOnStartup()
    {
        var errors = new List<string>();
        foreach (var journal in _journals.LoadInProgress())
        {
            Log.Warning("发现未完成的档案切换事务，按切换前归属回滚：{SwapId}", journal.SwapId);
            errors.AddRange(Rollback(journal));
        }
        return errors;
    }

    /// <summary>回滚：把每条挂载点恢复到 OldTarget（旧档案的物理根）。</summary>
    private List<string> Rollback(OwnerSwapJournal journal)
    {
        var errors = new List<string>();
        // 逆序回滚，先撤销后做的操作
        foreach (var entry in Enumerable.Reverse(journal.Entries))
        {
            try
            {
                if (!string.IsNullOrEmpty(entry.OldTarget))
                    _mount.Mount(entry.Path, entry.OldTarget, journal.FromProfileId, entry.GameId);
                else
                    _mount.Unmount(entry.Path);
            }
            catch (Exception ex)
            {
                if (ex is IOException or UnauthorizedAccessException)
                {
                    errors.Add($"{entry.Path}: {ex.Message}");
                    Log.Error(ex, "回滚挂载点失败：{Path}", entry.Path);
                }
                else
                {
                    throw;
                }
            }
        }

        journal.Status = OwnerSwapStatus.RolledBack;
        try
        {
            _journals.Save(journal);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            errors.Add($"写入回滚状态失败: {ex.Message}");
        }
        return errors;
    }

    private static string? NormalizePath(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
            return null;
        try
        {
            return Path.GetFullPath(path).TrimEnd(Path.DirectorySeparatorChar);
        }
        catch (Exception ex) when (ex is ArgumentException or NotSupportedException or PathTooLongException)
        {
            return null;
        }
    }

    /// <summary>档案内该游戏的物理存档目录：&lt;档案存档根&gt;/&lt;gameId&gt;。</summary>
    private static string TargetFor(LocalGameConfig game, string savesRoot)
        => Path.Combine(savesRoot, SafeDirectoryName(game.GameId));

    private static string SafeDirectoryName(string gameId)
    {
        var invalid = Path.GetInvalidFileNameChars();
        var chars = gameId.Select(c => invalid.Contains(c) ? '_' : c).ToArray();
        return new string(chars);
    }

    private static void MarkApplied(OwnerSwapJournal journal, string path)
    {
        var entry = journal.Entries.FirstOrDefault(e =>
            string.Equals(e.Path, path, StringComparison.OrdinalIgnoreCase));
        if (entry is null)
            return;
        entry.Applied = true;
    }

    /// <summary>切换事务日志目录（机器级，不进入任何档案的 state.db）。</summary>
    public static string JournalDirectory()
        => Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "GameSaveSync", "journals", SwapJournalDirectoryName);
}
