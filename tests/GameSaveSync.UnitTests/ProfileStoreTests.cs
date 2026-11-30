// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using GameSaveSync.Core.Models;
using GameSaveSync.Core.Services;
using GameSaveSync.Data.Profiles;
using Xunit;

namespace GameSaveSync.UnitTests;

/// <summary>
/// 多档案骨架（docs/多用户方案.md 第 1 步）与玩家作用域仓库键（第 2 步）的单测。
/// </summary>
public sealed class ProfileStoreTests : IDisposable
{
    private readonly string _root = Path.Combine(
        Path.GetTempPath(), "gss-profile-tests", Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        try
        {
            if (Directory.Exists(_root))
                Directory.Delete(_root, recursive: true);
        }
        catch (IOException) { }
    }

    [Fact]
    public void Load_CreatesDefaultProfile_WhenNoFile()
    {
        var store = new ProfileStore(_root);

        var file = store.Load(legacyRepoPath: @"D:\vault");

        Assert.Single(file.Profiles);
        var profile = Assert.Single(file.Profiles);
        Assert.True(profile.IsDefault);
        Assert.Equal("default", profile.ProfileId);
        Assert.False(string.IsNullOrWhiteSpace(profile.PlayerId));
        Assert.Equal("default", file.CurrentProfileId);
        Assert.Equal(@"D:\vault", file.RepoPath);
        Assert.True(File.Exists(store.FilePath));
    }

    [Fact]
    public void Load_MigratesLegacyStateDb_IntoDefaultProfile()
    {
        Directory.CreateDirectory(_root);
        var legacyDb = Path.Combine(_root, "state.db");
        File.WriteAllText(legacyDb, "legacy");

        var store = new ProfileStore(_root);
        store.Load();

        Assert.False(File.Exists(legacyDb));
        Assert.True(File.Exists(store.GetProfileDatabasePath("default")));
        Assert.Equal("legacy", File.ReadAllText(store.GetProfileDatabasePath("default")));
    }

    [Fact]
    public void Load_ReusesExistingFile()
    {
        var store = new ProfileStore(_root);
        var first = store.Load();
        var secondStore = new ProfileStore(_root);
        var second = secondStore.Load();

        Assert.Equal(first.Profiles[0].ProfileId, second.Profiles[0].ProfileId);
        Assert.Equal(first.Profiles[0].PlayerId, second.Profiles[0].PlayerId);
    }

    [Fact]
    public void AddProfile_ThenSetCurrent_Persists()
    {
        var store = new ProfileStore(_root);
        store.Load();
        var created = store.AddProfile("小明", Guid.NewGuid().ToString("D"));
        store.SetCurrent(created.ProfileId);

        var reloaded = new ProfileStore(_root).Load();

        Assert.Equal(2, reloaded.Profiles.Count);
        Assert.Equal(created.ProfileId, reloaded.CurrentProfileId);
        Assert.Equal(created.PlayerId, reloaded.Find(created.ProfileId)!.PlayerId);
    }

    [Fact]
    public void AddProfile_RejectsDuplicateName()
    {
        var store = new ProfileStore(_root);
        store.Load();
        store.AddProfile("小明", Guid.NewGuid().ToString("D"));

        Assert.Throws<InvalidOperationException>(
            () => store.AddProfile("小明", Guid.NewGuid().ToString("D")));
    }

    [Fact]
    public void SetCurrent_ThrowsForUnknownProfile()
    {
        var store = new ProfileStore(_root);
        store.Load();

        Assert.Throws<InvalidOperationException>(() => store.SetCurrent(Guid.NewGuid().ToString("D")));
    }

    [Fact]
    public void SetRepoPath_IsMachineLevel_SharedByAllProfiles()
    {
        var store = new ProfileStore(_root);
        store.Load();
        store.SetRepoPath(@"E:\vault");

        var reloaded = new ProfileStore(_root).Load();

        Assert.Equal(@"E:\vault", reloaded.RepoPath);
    }

    [Fact]
    public void ProfileDatabasePaths_AreIsolatedPerProfile()
    {
        var store = new ProfileStore(_root);
        var a = store.GetProfileDatabasePath("a");
        var b = store.GetProfileDatabasePath("b");

        Assert.NotEqual(a, b);
        Assert.Contains(Path.Combine("profiles", "a"), a);
        Assert.Contains(Path.Combine("profiles", "b"), b);
    }
}

/// <summary>仓库游戏键推导（docs/多用户方案.md §5.1）。</summary>
public sealed class RepoGameIdsTests
{
    [Fact]
    public void Derive_IsDeterministic()
    {
        var player = "6f9619ff-8b86-d011-b42d-00c04fc964ff";
        Assert.Equal(
            RepoGameIds.Derive(player, "eldenring"),
            RepoGameIds.Derive(player, "eldenring"));
    }

    [Fact]
    public void Derive_ProducesValidGuid()
    {
        var id = RepoGameIds.Derive(Guid.NewGuid().ToString("D"), "eldenring");
        Assert.True(Guid.TryParse(id, out _));
    }

    [Fact]
    public void Derive_IsScopedByPlayer()
    {
        Assert.NotEqual(
            RepoGameIds.Derive(Guid.NewGuid().ToString("D"), "eldenring"),
            RepoGameIds.Derive(Guid.NewGuid().ToString("D"), "eldenring"));
    }

    [Fact]
    public void Derive_IsCaseInsensitiveOnInputs()
    {
        var player = "6F9619FF-8B86-D011-B42D-00C04FC964FF";
        Assert.Equal(
            RepoGameIds.Derive(player, "EldenRing"),
            RepoGameIds.Derive(player.ToLowerInvariant(), "eldenring"));
    }
}

/// <summary>档案上下文：默认档案保持恒等（兼容老仓库），非默认档案按玩家作用域。</summary>
public sealed class ProfileContextTests
{
    [Fact]
    public void Legacy_KeepsGameIdVerbatim()
    {
        var legacy = ProfileContext.Legacy;
        const string gameId = "11111111-2222-3333-4444-555555555555";

        Assert.False(legacy.IsPlayerScoped);
        Assert.Equal(gameId, legacy.ResolveRepoGameId(gameId));
        Assert.Equal("PC-1", legacy.DecoratedDeviceName("PC-1"));
    }

    [Fact]
    public void NonDefault_ScopesGameIdAndDecoratesDeviceName()
    {
        var profile = new ProfileContext("p2", Guid.NewGuid().ToString("D"), "小明", IsDefault: false);
        const string logical = "11111111-2222-3333-4444-555555555555";

        Assert.True(profile.IsPlayerScoped);
        Assert.NotEqual(logical, profile.ResolveRepoGameId(logical));
        Assert.Equal("PC-1 (小明)", profile.DecoratedDeviceName("PC-1"));
    }

    [Fact]
    public void DefaultWithPlayer_KeepsGameIdVerbatim()
    {
        var profile = new ProfileContext("default", Guid.NewGuid().ToString("D"), "默认档案", IsDefault: true);
        const string logical = "11111111-2222-3333-4444-555555555555";

        Assert.True(profile.IsPlayerScoped);
        Assert.Equal(logical, profile.ResolveRepoGameId(logical));
    }
}
