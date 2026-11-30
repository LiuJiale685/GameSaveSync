// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using GameSaveSync.Core.Models;
using GameSaveSync.Data;
using GameSaveSync.IntegrationTests.Infrastructure;
using GameSaveSync.Storage;
using GameSaveSync.Sync;
using Xunit;

namespace GameSaveSync.IntegrationTests;

/// <summary>
/// 多档案隔离（docs/多用户方案.md 第 1、2 步）：同一台电脑两个玩家共用仓库，
/// 游戏列表、DAG、可绑定列表互不可见。
/// </summary>
public sealed class ProfileIsolationTests : MultiDeviceTestBase
{
    private static ProfileContext NewProfile(string name)
        => new(Guid.NewGuid().ToString("D"), Guid.NewGuid().ToString("D"), name, IsDefault: false);

    [Fact]
    public async Task Games_AreNotVisibleAcrossProfiles()
    {
        var repoDir = RepoDir;
        var rootA = Path.Combine(Root, "profileA");
        var rootB = Path.Combine(Root, "profileB");
        var saveA = Path.Combine(rootA, "saves", "Game");
        var saveB = Path.Combine(rootB, "saves", "Game");
        Directory.CreateDirectory(saveA);
        Directory.CreateDirectory(saveB);

        var appA = new GameSaveSyncAppService(
            new SqliteDatabase(Path.Combine(rootA, "state.db")),
            new NeverRunningProcessChecker(),
            NewProfile("A"));
        var appB = new GameSaveSyncAppService(
            new SqliteDatabase(Path.Combine(rootB, "state.db")),
            new NeverRunningProcessChecker(),
            NewProfile("B"));

        await appA.InitializeAsync(repoDir);
        await appB.InitializeAsync(repoDir);

        await appA.CreateNewGameAsync("Elden Ring", saveA);
        await File.WriteAllTextAsync(Path.Combine(saveA, "save.dat"), "A-save");
        await appA.BackupNowAsync((await appA.ListGamesAsync()).Single().GameId);

        Assert.Empty(await appB.ListGamesAsync());
        Assert.Empty(await appB.ListRepoGamesAsync());

        // B 新建同名游戏：得到与 A 不同的仓库游戏键（玩家命名空间隔离）
        var gameB = await appB.CreateNewGameAsync("Elden Ring", saveB);
        var gameA = (await appA.ListGamesAsync()).Single();
        Assert.NotEqual(gameA.GameId, gameB.GameId);

        Assert.False(Directory.Exists(Path.Combine(repoDir, "games", gameA.GameId, "commits", appB.Device.DeviceId)));
        Assert.True(Directory.Exists(Path.Combine(repoDir, "games", gameB.GameId)));

        await appA.DisposeAsync();
        await appB.DisposeAsync();
    }

    [Fact]
    public async Task BindExistingGame_RejectsOtherPlayersGame()
    {
        var rootA = Path.Combine(Root, "profileA");
        var rootB = Path.Combine(Root, "profileB");
        var saveA = Path.Combine(rootA, "saves", "Game");
        var saveB = Path.Combine(rootB, "saves", "Game");
        Directory.CreateDirectory(saveA);
        Directory.CreateDirectory(saveB);

        var appA = new GameSaveSyncAppService(
            new SqliteDatabase(Path.Combine(rootA, "state.db")),
            new NeverRunningProcessChecker(),
            NewProfile("A"));
        var appB = new GameSaveSyncAppService(
            new SqliteDatabase(Path.Combine(rootB, "state.db")),
            new NeverRunningProcessChecker(),
            NewProfile("B"));
        await appA.InitializeAsync(RepoDir);
        await appB.InitializeAsync(RepoDir);

        var gameA = await appA.CreateNewGameAsync("Elden Ring", saveA);

        var error = await Assert.ThrowsAsync<InvalidOperationException>(
            () => appB.BindExistingGameAsync(gameA.GameId, "Elden Ring", saveB));
        Assert.Contains("不属于当前玩家", error.Message);

        await appA.DisposeAsync();
        await appB.DisposeAsync();
    }

    [Fact]
    public async Task PlayerFile_RecordsGamesPerPlayer()
    {
        var root = Path.Combine(Root, "profileA");
        var save = Path.Combine(root, "saves", "Game");
        Directory.CreateDirectory(save);

        var context = NewProfile("A");
        var app = new GameSaveSyncAppService(
            new SqliteDatabase(Path.Combine(root, "state.db")),
            new NeverRunningProcessChecker(),
            context);
        await app.InitializeAsync(RepoDir);

        var game = await app.CreateNewGameAsync("Elden Ring", save);
        var repoFiles = new RepoFileService(new FolderRepositoryStore(RepoDir));
        var player = await repoFiles.TryReadPlayerAsync(context.PlayerId);

        Assert.NotNull(player);
        var entry = Assert.Single(player!.Games);
        Assert.Equal(game.GameId, entry.RepoGameId);
        Assert.NotEqual(game.GameId, entry.LogicalGameKey);
        Assert.Equal("Elden Ring", entry.Name);

        await app.DisposeAsync();
    }
}
