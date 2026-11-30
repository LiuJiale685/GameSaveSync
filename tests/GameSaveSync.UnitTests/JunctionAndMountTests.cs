// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using GameSaveSync.Core.Models;
using GameSaveSync.FileSystem;
using GameSaveSync.Sync.MountManager;
using Xunit;

namespace GameSaveSync.UnitTests;

/// <summary>
/// junction reparse point 的真实文件系统行为（docs/多用户方案.md §6.1）。
/// 直接操作临时目录，验证 P/Invoke 编组正确。
/// </summary>
public sealed class JunctionLinkTests : IDisposable
{
    private readonly string _root = Path.Combine(
        Path.GetTempPath(), "gss-junction-tests", Guid.NewGuid().ToString("N"));

    public JunctionLinkTests() => Directory.CreateDirectory(_root);

    public void Dispose()
    {
        try
        {
            foreach (var dir in Directory.EnumerateDirectories(_root, "*", SearchOption.AllDirectories))
            {
                if (JunctionLink.IsReparsePoint(dir))
                    JunctionLink.Delete(dir);
            }
            if (Directory.Exists(_root))
                Directory.Delete(_root, recursive: true);
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }

    [Fact]
    public void Create_ThenReadTarget_RoundTrips()
    {
        var link = Path.Combine(_root, "link");
        var target = Path.Combine(_root, "real");
        Directory.CreateDirectory(target);
        File.WriteAllText(Path.Combine(target, "save.dat"), "payload");

        JunctionLink.Create(link, target);

        Assert.True(JunctionLink.IsReparsePoint(link));
        Assert.Equal(
            Path.GetFullPath(target),
            JunctionLink.TryGetTarget(link),
            ignoreCase: true);

        // 通过链接写入会落到真实目录
        File.WriteAllText(Path.Combine(link, "through-link.dat"), "x");
        Assert.True(File.Exists(Path.Combine(target, "through-link.dat")));

        JunctionLink.Delete(link);

        Assert.False(JunctionLink.IsReparsePoint(link));
        // 删除链接只删链接本身，内容必须完好
        Assert.True(File.Exists(Path.Combine(target, "save.dat")));
        Assert.True(File.Exists(Path.Combine(target, "through-link.dat")));
    }

    [Fact]
    public void Create_RejectsNonEmptyLinkPath()
    {
        var link = Path.Combine(_root, "link");
        var target = Path.Combine(_root, "real");
        Directory.CreateDirectory(link);
        Directory.CreateDirectory(target);
        File.WriteAllText(Path.Combine(link, "orphan.dat"), "x");

        Assert.Throws<IOException>(() => JunctionLink.Create(link, target));
        // 拒绝后原文件必须还在
        Assert.True(File.Exists(Path.Combine(link, "orphan.dat")));
    }

    [Fact]
    public void Create_RejectsMissingTarget()
    {
        var link = Path.Combine(_root, "link");
        var target = Path.Combine(_root, "missing");

        Assert.Throws<DirectoryNotFoundException>(() => JunctionLink.Create(link, target));
    }

    [Fact]
    public void Create_RejectsNestedReparsePoint()
    {
        var link = Path.Combine(_root, "link");
        var target = Path.Combine(_root, "real");
        Directory.CreateDirectory(target);
        JunctionLink.Create(link, target);

        Assert.Throws<IOException>(() => JunctionLink.Create(link, target));
    }

    [Fact]
    public void IsReparsePoint_ReturnsFalseForPlainDirectory()
    {
        var plain = Path.Combine(_root, "plain");
        Directory.CreateDirectory(plain);

        Assert.False(JunctionLink.IsReparsePoint(plain));
        Assert.Null(JunctionLink.TryGetTarget(plain));
        Assert.False(JunctionLink.IsReparsePoint(Path.Combine(_root, "does-not-exist")));
    }

    [Fact]
    public void Delete_IsSafeOnPlainDirectory()
    {
        var plain = Path.Combine(_root, "plain");
        Directory.CreateDirectory(plain);

        JunctionLink.Delete(plain); // 不抛异常

        Assert.False(Directory.Exists(plain));
    }
}

/// <summary>归属标记与接管（docs/多用户方案.md §6.3）。</summary>
public sealed class MountManagerTests : IDisposable
{
    private readonly string _root = Path.Combine(
        Path.GetTempPath(), "gss-mount-tests", Guid.NewGuid().ToString("N"));
    private readonly MountManager _manager = new();

    public MountManagerTests() => Directory.CreateDirectory(_root);

    public void Dispose()
    {
        try
        {
            foreach (var dir in Directory.EnumerateDirectories(_root, "*", SearchOption.AllDirectories).Reverse())
            {
                if (JunctionLink.IsReparsePoint(dir))
                    JunctionLink.Delete(dir);
            }
            if (Directory.Exists(_root))
                Directory.Delete(_root, recursive: true);
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }

    [Fact]
    public void Inspect_UnknownWhenNoMarker()
    {
        var gamePath = Path.Combine(_root, "game");
        Directory.CreateDirectory(gamePath);

        Assert.Equal(OwnershipState.Unknown, _manager.Inspect(gamePath, "p1", "key"));
    }

    [Fact]
    public void TakeOver_MovesContentAndCreatesJunction()
    {
        var gamePath = Path.Combine(_root, "game");
        var profileTarget = Path.Combine(_root, "profile", "p1", "saves", "game");
        Directory.CreateDirectory(gamePath);
        File.WriteAllText(Path.Combine(gamePath, "save1.dat"), "content-1");

        _manager.TakeOver(gamePath, profileTarget, "p1", "key", confirmed: true);

        Assert.True(JunctionLink.IsReparsePoint(gamePath));
        Assert.True(File.Exists(Path.Combine(profileTarget, "save1.dat")));
        Assert.Equal(OwnershipState.Owned, _manager.Inspect(gamePath, "p1", "key"));
        Assert.Equal(OwnershipState.Foreign, _manager.Inspect(gamePath, "p2", "key"));
    }

    [Fact]
    public void TakeOver_RequiresConfirmation()
    {
        var gamePath = Path.Combine(_root, "game");
        var profileTarget = Path.Combine(_root, "profile", "p1");
        Directory.CreateDirectory(gamePath);
        File.WriteAllText(Path.Combine(gamePath, "save1.dat"), "content");

        Assert.Throws<InvalidOperationException>(
            () => _manager.TakeOver(gamePath, profileTarget, "p1", "key", confirmed: false));
        Assert.False(JunctionLink.IsReparsePoint(gamePath));
        Assert.True(File.Exists(Path.Combine(gamePath, "save1.dat")));
    }

    [Fact]
    public void TakeOver_RejectsNonEmptyTarget()
    {
        var gamePath = Path.Combine(_root, "game");
        var profileTarget = Path.Combine(_root, "profile", "p1");
        Directory.CreateDirectory(gamePath);
        Directory.CreateDirectory(profileTarget);
        File.WriteAllText(Path.Combine(profileTarget, "other.dat"), "other profile data");

        Assert.Throws<IOException>(
            () => _manager.TakeOver(gamePath, profileTarget, "p1", "key", confirmed: true));
        Assert.True(File.Exists(Path.Combine(profileTarget, "other.dat")));
    }

    [Fact]
    public void TakeOver_HandlesEmptySourceDirectory()
    {
        var gamePath = Path.Combine(_root, "game");
        var profileTarget = Path.Combine(_root, "profile", "p1");
        Directory.CreateDirectory(gamePath);

        _manager.TakeOver(gamePath, profileTarget, "p1", "key", confirmed: true);

        Assert.True(JunctionLink.IsReparsePoint(gamePath));
        Assert.True(Directory.Exists(profileTarget));
    }

    [Fact]
    public void Mount_And_Unmount_SwapTargetsWithoutDataLoss()
    {
        var gamePath = Path.Combine(_root, "game");
        var targetA = Path.Combine(_root, "a");
        var targetB = Path.Combine(_root, "b");
        Directory.CreateDirectory(targetA);
        Directory.CreateDirectory(targetB);
        File.WriteAllText(Path.Combine(targetA, "a.dat"), "A");
        File.WriteAllText(Path.Combine(targetB, "b.dat"), "B");

        _manager.Mount(gamePath, targetA, "p1", "key");
        Assert.Equal(Path.GetFullPath(targetA), JunctionLink.TryGetTarget(gamePath), ignoreCase: true);

        _manager.Mount(gamePath, targetB, "p2", "key");
        Assert.Equal(Path.GetFullPath(targetB), JunctionLink.TryGetTarget(gamePath), ignoreCase: true);

        // 两边内容都完好
        Assert.True(File.Exists(Path.Combine(targetA, "a.dat")));
        Assert.True(File.Exists(Path.Combine(targetB, "b.dat")));

        _manager.Unmount(gamePath);
        Assert.False(JunctionLink.IsReparsePoint(gamePath));
        Assert.True(Directory.Exists(gamePath));
    }

    [Fact]
    public void DecideStrategy_SingleFileUsesMoveSwap()
    {
        var file = Path.Combine(_root, "save.sav");
        File.WriteAllText(file, "x");

        Assert.Equal(MountStrategy.MoveSwap, _manager.DecideStrategy(file));
    }

    [Fact]
    public void Inspect_TamperedWhenContentChanged()
    {
        var gamePath = Path.Combine(_root, "game");
        var profileTarget = Path.Combine(_root, "profile", "p1");
        Directory.CreateDirectory(gamePath);
        File.WriteAllText(Path.Combine(gamePath, "save.dat"), "v1");
        _manager.TakeOver(gamePath, profileTarget, "p1", "key", confirmed: true);
        Assert.Equal(OwnershipState.Owned, _manager.Inspect(gamePath, "p1", "key"));

        // 绕过应用直接改内容：指纹不匹配，按来历不明处理
        File.WriteAllText(Path.Combine(profileTarget, "save.dat"), "v2-changed-and-longer");

        Assert.Equal(OwnershipState.Tampered, _manager.Inspect(gamePath, "p1", "key"));
    }
}
