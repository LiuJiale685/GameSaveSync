// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using GameSaveSync.Core.Interfaces;
using GameSaveSync.Core.Models;
using GameSaveSync.Data;
using GameSaveSync.FileSystem;
using GameSaveSync.IntegrationTests.Infrastructure;
using GameSaveSync.Sync;
using GameSaveSync.Sync.MountManager;
using Xunit;

namespace GameSaveSync.IntegrationTests;

/// <summary>
/// 档案切换编排（docs/多用户方案.md 第 3、4 步）：
/// 首次接管 → 卸载 → 重启后按需挂载，A→B→A 往返后两边存档内容保持一致。
/// </summary>
public sealed class ProfileSwitchTests : MultiDeviceTestBase
{
    /// <summary>始终报告"游戏正在运行"的假实现（用于验证硬拒绝条件）。</summary>
    private sealed class AlwaysRunningProcessChecker : IGameProcessChecker
    {
        public Task<bool> IsAnyRunningAsync(
            IReadOnlyList<string> processNames,
            string? executablePath = null,
            CancellationToken cancellationToken = default)
            => Task.FromResult(true);
    }

    private static ProfileContext NewProfile(string name)
        => new(Guid.NewGuid().ToString("D"), Guid.NewGuid().ToString("D"), name, IsDefault: false);

    private string SwapDir => Path.Combine(Root, "journals");

    private GameSaveSyncAppService NewApp(
        string dbPath, ProfileContext profile, IGameProcessChecker? checker = null)
        => new(
            new SqliteDatabase(dbPath),
            checker ?? new NeverRunningProcessChecker(),
            profile,
            profileStore: null,
            swapJournalDirectory: SwapDir);

    [Fact]
    public async Task Switch_RoundTrip_PreservesBothSidesSaves()
    {
        var profileA = NewProfile("A");
        var profileB = NewProfile("B");
        var gameDir = Path.Combine(Root, "game", "SaveGame");
        Directory.CreateDirectory(gameDir);
        await File.WriteAllTextAsync(Path.Combine(gameDir, "slot1.dat"), "A-save");

        // 档案存档物理根由 ProfileSavesRoot 暴露（未注入 ProfileStore 时的默认位置）
        // ---- A 首次运行：建档，存档目录仍是真实目录 ----
        var appA = NewApp(Path.Combine(Root, "a.db"), profileA);
        await appA.InitializeAsync(RepoDir);
        var configA = await appA.CreateNewGameAsync("TestGame", gameDir);
        var savesRootA = appA.ProfileSavesRoot;

        Assert.Null(await appA.CheckProfileSwitchAsync());
        Assert.Contains(
            gameDir,
            await appA.GetPendingTakeOversAsync(),
            StringComparer.OrdinalIgnoreCase);

        // 未确认接管 → 拒绝，且不移动任何文件
        var refused = await appA.PrepareProfileSwitchAsync(profileB.ProfileId, confirmTakeOver: false);
        Assert.False(refused.Success);
        Assert.True(File.Exists(Path.Combine(gameDir, "slot1.dat")));
        Assert.Null(JunctionLink.TryGetTarget(gameDir));

        // 确认接管 → 接管 + 卸载
        var off = await appA.PrepareProfileSwitchAsync(profileB.ProfileId, confirmTakeOver: true);
        Assert.True(off.Success, off.Error);

        var targetA = Path.Combine(savesRootA, configA.GameId);
        Assert.True(File.Exists(Path.Combine(targetA, "slot1.dat"))); // 已移入档案目录
        Assert.True(Directory.Exists(gameDir));
        Assert.Empty(Directory.EnumerateFileSystemEntries(gameDir)); // 卸载后为空目录
        await appA.DisposeAsync();

        // ---- B 启动：接管同一个游戏目录，写入自己的存档 ----
        var appB = NewApp(Path.Combine(Root, "b.db"), profileB);
        await appB.InitializeAsync(RepoDir);
        await appB.CreateNewGameAsync("TestGame", gameDir);
        var savesRootB = appB.ProfileSavesRoot;

        // A 卸载后游戏目录是空目录：B 启动时自动挂载，无需接管确认
        Assert.Empty(await appB.InitializeProfileMountsAsync());
        Assert.NotNull(JunctionLink.TryGetTarget(gameDir));

        await File.WriteAllTextAsync(Path.Combine(gameDir, "slot1.dat"), "B-save");
        Assert.Equal("B-save", await File.ReadAllTextAsync(Path.Combine(gameDir, "slot1.dat")));
        Assert.Equal(
            Path.GetFullPath(savesRootB),
            Path.GetFullPath(Path.GetDirectoryName(JunctionLink.TryGetTarget(gameDir)!)!),
            ignoreCase: true);

        // ---- B → A：卸载后重启 A，A 的存档必须原样回来 ----
        var back = await appB.PrepareProfileSwitchAsync(profileA.ProfileId, confirmTakeOver: true);
        Assert.True(back.Success, back.Error);
        await appB.DisposeAsync();

        var appA2 = NewApp(Path.Combine(Root, "a.db"), profileA);
        await appA2.InitializeAsync(RepoDir);
        Assert.Empty(await appA2.InitializeProfileMountsAsync());
        Assert.Equal("A-save", await File.ReadAllTextAsync(Path.Combine(gameDir, "slot1.dat")));

        // B 的存档仍在 B 的档案目录里（互不覆盖）
        Assert.Equal(
            "B-save",
            await File.ReadAllTextAsync(Path.Combine(Directory.GetDirectories(savesRootB).Single(), "slot1.dat")));

        await appA2.DisposeAsync();
    }

    [Fact]
    public async Task Switch_RejectedWhileGameRunning()
    {
        var profileA = NewProfile("A");
        var gameDir = Path.Combine(Root, "game", "SaveGame");
        Directory.CreateDirectory(gameDir);

        var app = NewApp(Path.Combine(Root, "a.db"), profileA, new AlwaysRunningProcessChecker());
        await app.InitializeAsync(RepoDir);
        await app.CreateNewGameAsync("TestGame", gameDir, processNames: new[] { "TestGame.exe" });

        var blocker = await app.CheckProfileSwitchAsync();
        Assert.NotNull(blocker);
        Assert.Contains("正在运行", blocker!.Reason);

        await app.DisposeAsync();
    }

    [Fact]
    public async Task Switch_RejectedWhenInProgressJournalExists()
    {
        var profileA = NewProfile("A");
        Directory.CreateDirectory(Path.Combine(Root, "game", "SaveGame"));

        var journals = new OwnerSwapJournalStore(SwapDir);
        journals.Begin(profileA.ProfileId, NewProfile("B").ProfileId); // 留下 InProgress 事务

        var app = NewApp(Path.Combine(Root, "a.db"), profileA);
        await app.InitializeAsync(RepoDir);

        var blocker = await app.CheckProfileSwitchAsync();
        Assert.NotNull(blocker);
        Assert.Contains("未完成的档案切换事务", blocker!.Reason);

        // 启动自检把 InProgress 回滚为 RolledBack，之后不再阻塞
        await app.InitializeProfileMountsAsync();
        Assert.Null(await app.CheckProfileSwitchAsync());
        Assert.Empty(journals.LoadInProgress());

        await app.DisposeAsync();
    }

    [Fact]
    public async Task Startup_RemapsForeignKeyJunctionToOwnProfile()
    {
        var profileA = NewProfile("A");
        var gameDir = Path.Combine(Root, "game", "SaveGame");
        Directory.CreateDirectory(gameDir);

        var app = NewApp(Path.Combine(Root, "a.db"), profileA);
        await app.InitializeAsync(RepoDir);
        var configA = await app.CreateNewGameAsync("TestGame", gameDir);
        await app.DisposeAsync();

        // 模拟"上次切换后链接还指向别的档案根"：把游戏路径改指向一个临时目录
        var staleDir = Path.Combine(Root, "stale");
        Directory.CreateDirectory(staleDir);
        await File.WriteAllTextAsync(Path.Combine(staleDir, "slot1.dat"), "A-save");
        JunctionLink.Create(gameDir, staleDir);

        var app2 = NewApp(Path.Combine(Root, "a.db"), profileA);
        await app2.InitializeAsync(RepoDir);

        // 启动自检必须把链接改回本档案规范目录（<savesRoot>/<gameId>）
        Assert.Empty(await app2.InitializeProfileMountsAsync());
        var expected = Path.Combine(app2.ProfileSavesRoot, configA.GameId);
        Assert.Equal(
            Path.GetFullPath(expected),
            Path.GetFullPath(JunctionLink.TryGetTarget(gameDir)!),
            ignoreCase: true);

        await app2.DisposeAsync();
    }
}
