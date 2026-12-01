// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System;
using System.Collections.ObjectModel;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using GameSaveSync.Core.Models;
using GameSaveSync.Data.Profiles;
using GameSaveSync.Data.Repositories;
using GameSaveSync.Desktop.Services;
using GameSaveSync.Sync;
using GameSaveSync.Sync.ProfileManager;

namespace GameSaveSync.Desktop.ViewModels;

/// <summary>
/// 设置页：仓库目录绑定、设备信息与重新生成设备 ID（T20）、仓库统计、开机自启动开关。
/// </summary>
public sealed partial class SettingsViewModel : ViewModelBase
{
    private readonly GameSaveSyncAppService _appService;
    private readonly AppSettingsRepository _settings;
    private readonly UpdateService _updateService;
    private readonly ProfileStore _profileStore;

    // ---- 仓库绑定 ----
    [ObservableProperty] private string _repoPathInput = string.Empty;
    [ObservableProperty] private string _boundRepoPath = "（未绑定）";

    // ---- 设备信息 ----
    [ObservableProperty] private string _deviceIdShort = "—";
    [ObservableProperty] private string _deviceName = "—";
    [ObservableProperty] private string _deviceCreatedAt = "—";

    // ---- 仓库统计 ----
    [ObservableProperty] private string _objectCountDisplay = "—";
    [ObservableProperty] private string _totalSizeDisplay = "—";

    // ---- 开机自启动 ----
    [ObservableProperty] private bool _autoStartEnabled;

    // ---- 档案（同一台电脑多用户，docs/多用户方案.md） ----
    /// <summary>档案清单（含默认档案，头像/首字用于列表展示）。</summary>
    public ObservableCollection<ProfileTile> Profiles { get; } = new();

    [ObservableProperty] private ProfileTile? _selectedProfile;

    /// <summary>新建档案的输入名称。</summary>
    [ObservableProperty] private string _newProfileName = string.Empty;

    /// <summary>重命名当前档案的输入名称。</summary>
    [ObservableProperty] private string _renameProfileName = string.Empty;

    [ObservableProperty] private string _currentProfileDisplay = "—";

    /// <summary>当前档案显示名（头像旁大标题）。</summary>
    [ObservableProperty] private string _currentProfileName = "—";

    /// <summary>当前档案头像路径（为空时界面显示首字占位）。</summary>
    [ObservableProperty] private string _currentAvatarPath = string.Empty;

    [ObservableProperty] private string _currentProfileInitial = "?";

    [ObservableProperty] private bool _currentProfileHasAvatar;

    /// <summary>版本信息（“关于”卡片展示，By Jiale）。</summary>
    public string AppVersionDisplay { get; } =
        $"GameSaveSync v{typeof(SettingsViewModel).Assembly.GetName().Version?.ToString(3) ?? "1.0.0"}";

    // ---- 检查更新 ----
    [ObservableProperty] private string _updateStatus = "尚未检查。";

    // ---- 外观 ----
    /// <summary>主题选项（跟随系统 / 浅色 / 深色）。</summary>
    public IReadOnlyList<ThemeOption> ThemeOptions { get; } = new[]
    {
        new ThemeOption(AppTheme.System, "跟随系统"),
        new ThemeOption(AppTheme.Light, "浅色"),
        new ThemeOption(AppTheme.Dark, "深色"),
    };

    [ObservableProperty] private ThemeOption? _selectedTheme;

    private bool _suppressTheme;
    private bool _themeLoaded;

    private bool _suppressAutoStart;
    private bool _autoStartLoaded;

    public SettingsViewModel(
        GameSaveSyncAppService appService,
        AppSettingsRepository settings,
        UpdateService updateService,
        ProfileStore profileStore,
        IDialogService dialog)
        : base(dialog)
    {
        _appService = appService;
        _settings = settings;
        _updateService = updateService;
        _profileStore = profileStore;
    }

    [RelayCommand]
    private async Task LoadAsync()
    {
        RepoPathInput = _appService.RepoPath ?? string.Empty;
        BoundRepoPath = _appService.IsRepositoryBound
            ? _appService.RepoPath ?? "（未知）"
            : "（未绑定）";

        var device = _appService.Device;
        DeviceIdShort = FormatUtil.ShortId(device.DeviceId);
        DeviceName = device.DeviceName;
        DeviceCreatedAt = FormatUtil.FormatUtcTimestamp(device.CreatedAt);

        _suppressAutoStart = true;
        AutoStartEnabled = AutoStartService.IsEnabled();
        _autoStartLoaded = true;
        _suppressAutoStart = false;

        _suppressTheme = true;
        SelectedTheme = ThemeOptions.FirstOrDefault(o => o.Theme == ThemeService.Current) ?? ThemeOptions[0];
        _themeLoaded = true;
        _suppressTheme = false;

        await RefreshStatsAsync();
        RefreshProfiles();
    }

    /// <summary>刷新档案列表（当前档案置顶选中）。</summary>
    private void RefreshProfiles()
    {
        var file = _profileStore.Current;
        if (file is null)
            return;

        var current = file.GetCurrent();
        var items = file.Profiles
            .OrderByDescending(p => current is not null
                                    && string.Equals(p.ProfileId, current.ProfileId,
                                        StringComparison.OrdinalIgnoreCase))
            .Select(p => new ProfileTile(p))
            .ToList();

        Profiles.Clear();
        foreach (var tile in items)
            Profiles.Add(tile);

        CurrentProfileName = current?.DisplayName ?? "—";
        CurrentProfileDisplay = current is null
            ? "—"
            : $"{current.DisplayName}（{FormatUtil.ShortId(current.PlayerId)}）";
        CurrentAvatarPath = current?.AvatarPath ?? string.Empty;
        CurrentProfileHasAvatar = current is not null
                                  && !string.IsNullOrEmpty(current.AvatarPath)
                                  && System.IO.File.Exists(current.AvatarPath);
        CurrentProfileInitial = current is null || current.DisplayName.Length == 0
            ? "?"
            : current.DisplayName[..1];
        RenameProfileName = current?.DisplayName ?? string.Empty;
        SelectedProfile = items.FirstOrDefault();
    }

    /// <summary>修改当前档案头像（复制图片到档案目录并持久化）。</summary>
    [RelayCommand]
    private async Task ChangeAvatarAsync()
    {
        var current = _profileStore.GetCurrentProfile();
        if (current is null)
        {
            Dialog.Error("当前没有可用档案。");
            return;
        }

        var source = Dialog.PickImageFile("选择档案头像");
        if (source is null)
            return;

        var ok = await RunBusyAsync(
            () =>
            {
                _profileStore.SetProfileAvatar(current.ProfileId, source);
                return Task.CompletedTask;
            },
            "正在更新头像…");
        if (!ok)
            return;

        RefreshProfiles();
        StatusText = "头像已更新。";
    }

    /// <summary>重命名当前档案（只改显示名，玩家 ID 与存档目录不变）。</summary>
    [RelayCommand]
    private async Task RenameProfileAsync()
    {
        var current = _profileStore.GetCurrentProfile();
        if (current is null)
        {
            Dialog.Error("当前没有可用档案。");
            return;
        }
        var name = RenameProfileName?.Trim();
        if (string.IsNullOrWhiteSpace(name))
        {
            Dialog.Error("档案名称不能为空。");
            return;
        }
        if (string.Equals(name, current.DisplayName, StringComparison.Ordinal))
        {
            StatusText = "名称未变化。";
            return;
        }

        var ok = await RunBusyAsync(
            () =>
            {
                _profileStore.RenameProfile(current.ProfileId, name);
                return Task.CompletedTask;
            },
            "正在重命名档案…");
        if (!ok)
            return;

        RefreshProfiles();
        StatusText = $"档案已重命名为“{name}”。";
    }

    /// <summary>
    /// 新建档案：只创建配置与独立数据库目录，不移动任何存档文件（方案第 1 步）。
    /// </summary>
    [RelayCommand]
    private async Task AddProfileAsync()
    {
        var name = NewProfileName?.Trim();
        if (string.IsNullOrWhiteSpace(name))
        {
            Dialog.Error("请填写档案名称，例如“小明”。");
            return;
        }

        ProfileRecord? created = null;
        var ok = await RunBusyAsync(
            () =>
            {
                created = _profileStore.AddProfile(name, Guid.NewGuid().ToString("D"));
                return Task.CompletedTask;
            },
            "正在创建档案…");
        if (!ok || created is null)
            return;

        NewProfileName = string.Empty;
        RefreshProfiles();
        Dialog.Info(
            $"已创建档案“{created.DisplayName}”。\n\n" +
            "切换后该档案的游戏列表、同步历史与存档目录均独立，且不会看到其他档案的数据。\n" +
            "建议在游戏全部退出后再执行切换。");
    }

    /// <summary>
    /// 切换档案（docs/多用户方案.md §7）：运行中拒绝 → 首次接管确认 → 卸载当前全部挂载点
    /// → 写入新当前档案 → 重启进程；目标档案启动时按需挂载。
    /// </summary>
    [RelayCommand]
    private async Task SwitchProfileAsync()
    {
        var target = SelectedProfile?.Profile;
        if (target is null)
        {
            Dialog.Error("请先选择要切换到的档案。");
            return;
        }

        var file = _profileStore.Current;
        if (file is not null
            && string.Equals(file.CurrentProfileId, target.ProfileId, StringComparison.OrdinalIgnoreCase))
        {
            Dialog.Info("当前已在该档案下，无需切换。");
            return;
        }

        // 1) 硬拒绝条件：游戏运行中 / 存在未完成事务 —— 明确报错，不静默降级
        ProfileSwitchBlocker? blocker = null;
        var checkedOk = await RunBusyAsync(
            async () => blocker = await _appService.CheckProfileSwitchAsync(),
            "正在检查是否可切换…");
        if (!checkedOk)
            return;
        if (blocker is not null)
        {
            Dialog.Error($"无法切换档案：{blocker.Reason}");
            return;
        }

        // 2) 首次接管告知：会真实移动一次现有存档
        IReadOnlyList<string> takeOvers = Array.Empty<string>();
        var pendingOk = await RunBusyAsync(
            async () => takeOvers = await _appService.GetPendingTakeOversAsync(),
            "正在检查存档目录…");
        if (!pendingOk)
            return;

        var confirmTakeOver = false;
        if (takeOvers.Count > 0)
        {
            var detail = string.Join("\n", takeOvers.Select(p => "  • " + p));
            if (!Dialog.Confirm(
                    $"切换到档案“{target.DisplayName}”前，需要先接管以下存档目录：\n{detail}\n\n" +
                    "接管会把现有存档移动进当前档案的独立目录，并在原路径建立链接（只移动这一次，之后切换不再复制）。\n\n" +
                    "继续切换吗？",
                    "接管存档目录"))
                return;
            confirmTakeOver = true;
        }

        if (!Dialog.Confirm(
                $"切换到档案“{target.DisplayName}”？\n\n" +
                "应用会先卸载当前档案的全部存档链接，然后重启并使用目标档案的独立配置与存档。\n" +
                "切换期间请勿启动游戏。",
                "切换档案"))
            return;

        // 3) 离线：接管（如需）+ 卸载全部挂载点
        ProfileSwitchResult? switchResult = null;
        var ok = await RunBusyAsync(
            async () => switchResult = await _appService.PrepareProfileSwitchAsync(
                target.ProfileId, confirmTakeOver),
            "正在卸载当前档案的存档链接…");
        if (!ok)
            return;
        if (switchResult is { Success: false })
        {
            Dialog.Error(switchResult.Error ?? "切换失败。");
            return;
        }

        // 4) 切换当前档案并重启（换 DB、换 Mutex，目标档案启动时挂载）
        var setOk = await RunBusyAsync(
            () =>
            {
                _profileStore.SetCurrent(target.ProfileId);
                return Task.CompletedTask;
            },
            "正在切换档案…");
        if (!setOk)
            return;

        RestartApplication();
    }

    /// <summary>重启当前进程：以相同参数重新启动并退出当前实例。</summary>
    private static void RestartApplication()
    {
        var exe = Environment.ProcessPath
            ?? throw new InvalidOperationException("无法确定当前程序路径，请手动重新启动。");
        System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo
        {
            FileName = exe,
            UseShellExecute = true,
        });
        Application.Current.Shutdown();
    }

    [RelayCommand]
    private void BrowseRepo()
    {
        var path = Dialog.PickFolder("选择同步仓库目录（如网盘同步盘下的 GameSaveVault）");
        if (path is not null)
            RepoPathInput = path;
    }

    [RelayCommand]
    private async Task BindRepoAsync()
    {
        var path = RepoPathInput?.Trim();
        if (string.IsNullOrWhiteSpace(path))
        {
            Dialog.Error("请先填写或选择仓库目录。");
            return;
        }
        if (!System.IO.Directory.Exists(path))
        {
            Dialog.Error($"目录不存在：{path}");
            return;
        }

        // 已绑定且指向不同目录：直接改绑会丢掉历史版本，必须走"迁移仓库"。
        if (_appService.IsRepositoryBound
            && !string.Equals(
                System.IO.Path.GetFullPath(path),
                System.IO.Path.GetFullPath(_appService.RepoPath ?? string.Empty),
                System.StringComparison.OrdinalIgnoreCase))
        {
            Dialog.Error(
                "当前已绑定仓库。更换同步目录请使用“迁移仓库到新目录…”：" +
                "直接改绑会连接到空目录，导致历史版本丢失。");
            return;
        }

        var ok = await RunBusyAsync(async () =>
        {
            // 绑定仓库并把路径持久化为机器级配置（profiles.json，见 docs/多用户方案.md §8）
            await _appService.BindRepositoryAsync(path);
            _profileStore.SetRepoPath(path);
        }, "正在绑定仓库…");
        if (!ok)
            return;

        BoundRepoPath = path;
        RepoPathInput = path;
        Dialog.Info($"仓库已绑定：{path}");
        await RefreshStatsAsync();
    }

    /// <summary>
    /// 迁移仓库到新目录（更换网盘同步目录时使用）：复制全部历史并校验，
    /// 成功后自动切换绑定；可在确认对话框选择是否删除旧目录中的数据。
    /// </summary>
    [RelayCommand]
    private async Task MigrateRepoAsync()
    {
        if (!_appService.IsRepositoryBound)
        {
            Dialog.Error("当前尚未绑定仓库，请先绑定或初始化一个仓库。");
            return;
        }

        var path = RepoPathInput?.Trim();
        if (string.IsNullOrWhiteSpace(path))
        {
            Dialog.Error("请先填写或选择新的仓库目录。");
            return;
        }
        if (string.Equals(
                System.IO.Path.GetFullPath(path),
                System.IO.Path.GetFullPath(_appService.RepoPath ?? string.Empty),
                System.StringComparison.OrdinalIgnoreCase))
        {
            Dialog.Error("新目录与当前仓库相同，无需迁移。");
            return;
        }
        if (System.IO.Directory.Exists(path)
            && System.IO.Directory.EnumerateFileSystemEntries(path).Any()
            && !System.IO.File.Exists(System.IO.Path.Combine(path, "repo.json")))
        {
            Dialog.Error($"目标目录非空且不是 GameSaveSync 仓库：{path}");
            return;
        }

        if (!Dialog.Confirm(
                $"将把当前仓库的全部历史（对象、清单、提交记录）复制到：\n{path}\n\n" +
                "复制过程会逐个校验文件哈希，完成后自动切换绑定。" +
                "全部分区完成后才会切换，中途失败不会影响当前仓库。",
                "迁移仓库到新目录"))
            return;

        var clearSource = Dialog.Confirm(
            "迁移成功后是否删除旧目录中的仓库数据？\n\n" +
            "选择“是”：删除旧目录（释放空间，但旧目录若仍在网盘同步范围内会被同步删除）。\n" +
            "选择“否”：保留旧目录作为备份，需你稍后手动清理。",
            "是否清理旧目录");

        RepoMigrationResult? result = null;
        var ok = await RunBusyAsync(async () =>
        {
            result = await _appService.MigrateRepositoryAsync(path, clearSource);
            _profileStore.SetRepoPath(path);
        }, "正在迁移仓库（复制并校验全部历史）…");
        if (!ok || result is null)
            return;

        BoundRepoPath = result.NewRepoPath;
        RepoPathInput = result.NewRepoPath;

        var summary =
            $"仓库迁移完成：\n{result.NewRepoPath}\n\n" +
            $"复制 {result.CopiedFileCount} 个文件，共 {FormatUtil.FormatBytes(result.CopiedBytes)}。" +
            "\n仓库 ID 保持不变，历史版本与其他设备的记录继续有效。";
        if (result.SourceCleared)
            summary += "\n旧目录已删除。";
        else if (result.CleanupError is not null)
            summary += $"\n旧目录清理失败：{result.CleanupError}\n可稍后手动删除。";
        else
            summary += "\n旧目录已保留，可稍后手动清理。";
        Dialog.Info(summary);

        await RefreshStatsAsync();
    }

    [RelayCommand]
    private async Task RegenerateDeviceIdAsync()
    {
        if (!Dialog.Confirm(
                "确定重新生成设备 ID 吗？\n\n" +
                "这通常只在系统环境被整体克隆/复制后使用（避免两台设备共用同一设备身份）。" +
                "重新生成后本机将以新设备身份写入仓库。",
                "重新生成设备 ID"))
            return;

        DeviceInfoRecord? device = null;
        var ok = await RunBusyAsync(
            async () => device = await _appService.RegenerateDeviceIdAsync(),
            "正在重新生成设备 ID…");
        if (!ok || device is null)
            return;

        DeviceIdShort = FormatUtil.ShortId(device.DeviceId);
        DeviceName = device.DeviceName;
        DeviceCreatedAt = FormatUtil.FormatUtcTimestamp(device.CreatedAt);
        Dialog.Info($"已重新生成设备 ID：{DeviceIdShort}…");
    }

    [RelayCommand]
    private async Task CheckUpdateAsync()
    {
        UpdateStatus = "正在检查更新…";
        UpdateCheckResult result;
        IsBusy = true;
        try
        {
            result = await Task.Run(() => _updateService.CheckAsync(force: true));
        }
        finally
        {
            IsBusy = false;
        }

        if (!result.Succeeded)
        {
            UpdateStatus = "检查失败：无法访问 GitHub（可能网络受限），请稍后重试。";
            return;
        }
        if (result.LatestVersion is null)
        {
            UpdateStatus = "检查失败：返回数据无法识别。";
            return;
        }

        var latest = result.LatestVersion.ToString(3);
        UpdateStatus = result.HasUpdate
            ? $"发现新版本 v{latest}（当前 v{UpdateService.CurrentVersion.ToString(3)}）。"
            : $"已是最新版本 v{latest}。";
    }

    /// <summary>打开 GitHub 发布页（人工下载安装包）。</summary>
    [RelayCommand]
    private void OpenReleasePage() => UpdateService.OpenReleasesPage();

    [RelayCommand]
    private async Task RefreshStatsAsync()
    {
        if (!_appService.IsRepositoryBound)
        {
            ObjectCountDisplay = "—（未绑定仓库）";
            TotalSizeDisplay = "—（未绑定仓库）";
            return;
        }

        (int Count, long TotalBytes) stats = default;
        var ok = await RunBusyAsync(
            async () => stats = await _appService.GetRepoStatsAsync(),
            "正在统计仓库对象…");
        if (!ok)
            return;

        ObjectCountDisplay = $"{stats.Count} 个对象";
        TotalSizeDisplay = FormatUtil.FormatBytes(stats.TotalBytes);
    }

    partial void OnSelectedThemeChanged(ThemeOption? value)
    {
        if (_suppressTheme || !_themeLoaded || value is null)
            return;
        ThemeService.Apply(value.Theme);
        _ = _settings.SetAsync(AppSettingsRepository.ThemeKey, value.Theme.ToString());
        StatusText = $"外观已切换为：{value.DisplayName}。";
    }

    partial void OnAutoStartEnabledChanged(bool value)
    {
        // 仅在初次加载完成后响应用户切换（默认关闭）
        if (_suppressAutoStart || !_autoStartLoaded)
            return;
        try
        {
            AutoStartService.SetEnabled(value);
            StatusText = value ? "已开启开机自启动。" : "已关闭开机自启动。";
        }
        catch (System.Exception ex)
        {
            Dialog.Error($"设置开机自启动失败：{ex.Message}");
            _suppressAutoStart = true;
            AutoStartEnabled = !value;
            _suppressAutoStart = false;
        }
    }
}

/// <summary>外观主题下拉项。</summary>
public sealed record ThemeOption(AppTheme Theme, string DisplayName);
