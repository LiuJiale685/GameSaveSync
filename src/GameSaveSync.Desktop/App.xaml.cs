// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Threading;
using GameSaveSync.Core.Interfaces;
using GameSaveSync.Core.Models;
using GameSaveSync.Data;
using GameSaveSync.Data.Profiles;
using GameSaveSync.Data.Repositories;
using GameSaveSync.Desktop.Services;
using GameSaveSync.Desktop.Tray;
using GameSaveSync.Desktop.ViewModels;
using GameSaveSync.Desktop.Views;
using GameSaveSync.Sync;
using Microsoft.Extensions.DependencyInjection;
using Serilog;

namespace GameSaveSync.Desktop;

/// <summary>
/// 应用入口：DI 容器、Serilog 文件日志、单实例 Mutex（绑定仓库路径，T15）、
/// 启动初始化与未完成任务恢复（T11/T14）、全局异常处理。
/// </summary>
public partial class App : Application
{
    private static readonly string LogDirectory = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "GameSaveSync", "logs");

    private ServiceProvider? _services;
    private Mutex? _singleInstanceMutex;
    private TrayController? _tray;
    private GameProcessMonitorService? _monitor;
    private PlaySessionRecorder? _sessionRecorder;

    public App()
    {
        ConfigureLogging();
        HookGlobalExceptions();
    }

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);

        // ---------- 档案清单（必须在打开 state.db 之前读取，见 docs/多用户方案.md §8） ----------
        SqliteDatabase? db = null;
        ProfileStore? profileStore = null;
        ProfileRecord? currentProfile = null;
        ProfilesFile? profiles = null;
        try
        {
            profileStore = new ProfileStore();
            var legacyRepoPath = profileStore.Exists ? null : ReadLegacyRepoPath();
            profiles = profileStore.Load(legacyRepoPath);

            // ---------- 启动档案选择（最近档案 + 更多功能，未操作 3 秒自动进入） ----------
            SqliteDatabase? peekDb = null;
            try
            {
                var recent = profiles.GetCurrent();
                if (recent is not null)
                {
                    var recentDbPath = profileStore.GetProfileDatabasePath(recent.ProfileId);
                    if (File.Exists(recentDbPath))
                    {
                        // 选择窗口出现前先应用上次主题，避免闪烁
                        peekDb = new SqliteDatabase(recentDbPath);
                        peekDb.InitializeAsync(CancellationToken.None).GetAwaiter().GetResult();
                        var savedTheme = new AppSettingsRepository(peekDb)
                            .GetAsync(AppSettingsRepository.ThemeKey, CancellationToken.None)
                            .GetAwaiter().GetResult();
                        ThemeService.Apply(
                            Enum.TryParse<AppTheme>(savedTheme, out var theme) ? theme : AppTheme.System);
                    }
                }
            }
            catch (Exception ex)
            {
                Log.Warning(ex, "读取上次主题失败，按跟随系统处理。");
            }
            finally
            {
                peekDb?.Dispose();
            }

            var selector = new ProfileSelectorWindow(
                profileStore, profiles.CurrentProfileId);
            if (selector.ShowDialog() != true
                || string.IsNullOrEmpty(selector.SelectedProfileId))
            {
                Log.Information("用户在档案选择窗口退出，程序结束。");
                Shutdown();
                return;
            }

            var chosenId = selector.SelectedProfileId!;
            currentProfile = profiles.Find(chosenId)
                ?? throw new InvalidOperationException("所选档案不存在。");
            if (!string.Equals(profiles.CurrentProfileId, chosenId, StringComparison.OrdinalIgnoreCase))
                profileStore.SetCurrent(chosenId);

            db = new SqliteDatabase(profileStore.GetProfileDatabasePath(currentProfile.ProfileId));
            db.InitializeAsync(CancellationToken.None).GetAwaiter().GetResult();

            // ---------- 单实例检查（T15）：Mutex 名称绑定仓库路径 + 档案 ----------
            _singleInstanceMutex = new Mutex(
                initiallyOwned: true,
                BuildMutexName(profiles.RepoPath, currentProfile.ProfileId),
                out var createdNew);
            if (!createdNew)
            {
                MessageBox.Show(
                    "GameSaveSync 已在运行（同一仓库仅允许一个实例写入）。本次启动将退出。",
                    "GameSaveSync", MessageBoxButton.OK, MessageBoxImage.Information);
                _singleInstanceMutex.Dispose();
                _singleInstanceMutex = null;
                db.Dispose();
                Shutdown();
                return;
            }
        }
        catch (Exception ex)
        {
            Log.Fatal(ex, "启动初始化失败。");
            MessageBox.Show($"启动失败：{ex.Message}", "GameSaveSync", MessageBoxButton.OK, MessageBoxImage.Error);
            db?.Dispose();
            Shutdown();
            return;
        }

        try
        {
            _services = BuildServices(db, profileStore!, currentProfile!);
            var appService = _services.GetRequiredService<GameSaveSyncAppService>();

            // ---------- 外观主题（在创建任何窗口前应用，避免闪烁） ----------
            var savedTheme = _services.GetRequiredService<AppSettingsRepository>()
                .GetAsync(AppSettingsRepository.ThemeKey, CancellationToken.None)
                .GetAwaiter().GetResult();
            ThemeService.Apply(Enum.TryParse<AppTheme>(savedTheme, out var theme) ? theme : AppTheme.System);
            Microsoft.Win32.SystemEvents.UserPreferenceChanged += OnUserPreferenceChanged;

            // ---------- 启动初始化（仓库路径为机器级配置，从 profiles.json 传入） ----------
            appService.InitializeAsync(profileStore!.Current?.RepoPath, CancellationToken.None)
                .GetAwaiter().GetResult();

            // ---------- 启动恢复：崩溃残留恢复回滚（T14）与未完成任务重置（T11） ----------
            appService.RecoverPendingRestoresAsync(CancellationToken.None).GetAwaiter().GetResult();
            var pendingTasks = appService.RecoverPendingTasksAsync(CancellationToken.None).GetAwaiter().GetResult();
            if (pendingTasks.Count > 0)
                Log.Information("启动恢复：{Count} 个未完成任务已重置为待处理。", pendingTasks.Count);

            // ---------- 档案挂载自检：回滚未完成切换 + 按当前档案挂载（方案第 4 步） ----------
            RecoverProfileMounts(appService);

            // ---------- 游戏进程监控（游戏退出自动备份，方案 6.3） ----------
            _monitor = _services.GetRequiredService<GameProcessMonitorService>();
            _monitor.BackupAsync = (gameId, ct) => appService.BackupNowAsync(gameId, "游戏退出自动备份", ct);

            // ---------- 游戏时长会话记录（开始 / 心跳 / 结束） ----------
            _sessionRecorder = _services.GetRequiredService<PlaySessionRecorder>();
            _sessionRecorder.StartAsync().GetAwaiter().GetResult();
            _sessionRecorder.SessionFinishedAsync =
                (gameId, ct) => appService.SyncPlaySessionsAsync(gameId, ct, force: true);
            _monitor.SessionTickAsync = (gameId, running, ct) => _sessionRecorder.OnTickAsync(gameId, running, ct);

            _monitor.Start();

            // ---------- 主窗口与托盘 ----------
            var mainWindow = _services.GetRequiredService<MainWindow>();
            mainWindow.Show();
            _tray = new TrayController(mainWindow);

            // ---------- 后台更新检查（“提醒式”：只提示，不下载） ----------
            _ = CheckForUpdatesAsync(mainWindow, _services.GetRequiredService<UpdateService>());
        }
        catch (Exception ex)
        {
            Log.Fatal(ex, "启动失败，程序将退出。");
            MessageBox.Show($"启动失败：{ex.Message}", "GameSaveSync", MessageBoxButton.OK, MessageBoxImage.Error);
            Shutdown();
        }
    }

    private static ServiceProvider BuildServices(
        SqliteDatabase db, ProfileStore profileStore, ProfileRecord currentProfile)
    {
        var services = new ServiceCollection();
        services.AddSingleton(db);
        services.AddSingleton(profileStore);
        services.AddSingleton(currentProfile);
        services.AddSingleton(ProfileStore.ToContext(currentProfile));
        services.AddSingleton<AppSettingsRepository>();
        services.AddSingleton<PlaySessionRepository>();
        services.AddSingleton<PlaySessionRecorder>();
        services.AddSingleton<GameProcessMonitorService>();
        services.AddSingleton<IGameProcessChecker>(sp => sp.GetRequiredService<GameProcessMonitorService>());
        services.AddSingleton(sp => new GameSaveSyncAppService(
            sp.GetRequiredService<SqliteDatabase>(),
            sp.GetRequiredService<IGameProcessChecker>(),
            sp.GetRequiredService<ProfileContext>(),
            sp.GetRequiredService<ProfileStore>()));
        services.AddSingleton<UpdateService>();
        services.AddSingleton<IDialogService, DialogService>();
        services.AddSingleton<GamesViewModel>();
        services.AddSingleton<VersionsViewModel>();
        services.AddSingleton<SyncStatusViewModel>();
        services.AddSingleton<SettingsViewModel>();
        services.AddSingleton<MainViewModel>();
        services.AddSingleton<MainWindow>();
        return services.BuildServiceProvider();
    }

    /// <summary>从老版本 state.db 读取仓库路径（仅首次升级时用于迁入 profiles.json）。</summary>
    private static string? ReadLegacyRepoPath()
    {
        var legacyDb = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "GameSaveSync", "state.db");
        if (!File.Exists(legacyDb))
            return null;
        try
        {
            using var db = new SqliteDatabase(legacyDb);
            db.InitializeAsync(CancellationToken.None).GetAwaiter().GetResult();
            return new AppSettingsRepository(db)
                .GetAsync(AppSettingsRepository.RepoPathKey, CancellationToken.None)
                .GetAwaiter().GetResult();
        }
        catch (Exception ex)
        {
            Log.Warning(ex, "读取老版本仓库路径失败，将按未绑定处理。");
            return null;
        }
    }

    /// <summary>
    /// 启动时校正档案挂载：未完成的切换事务一律回滚；当前档案的存档路径指向自己的物理根。
    /// 有内容但尚未接管的目录必须由用户明确确认，绝不自动移动（方案 §6.3）。
    /// </summary>
    private static void RecoverProfileMounts(GameSaveSyncAppService appService)
    {
        IReadOnlyList<string> pending;
        try
        {
            pending = appService.InitializeProfileMountsAsync(CancellationToken.None)
                .GetAwaiter().GetResult();
        }
        catch (Exception ex)
        {
            Log.Error(ex, "档案挂载自检失败（已跳过，不影响启动）。");
            return;
        }

        if (pending.Count == 0)
            return;

        var detail = string.Join("\n", pending.Select(p => "  • " + p));
        var message =
            $"以下存档目录尚未受 GameSaveSync 管理：\n{detail}\n\n" +
            "接管会把现有存档移动进当前档案的独立目录，并在原路径建立链接（只移动这一次）。\n\n" +
            "现在接管吗？选择“否”将跳过，这些目录不会被同步或切换管理。";
        var answer = MessageBox.Show(
            message, "接管存档目录", MessageBoxButton.YesNo, MessageBoxImage.Question);
        if (answer != MessageBoxResult.Yes)
        {
            Log.Information("用户拒绝启动接管：{Count} 个目录保持未受管。", pending.Count);
            return;
        }

        var errors = appService.TakeOverProfileMountsAsync(pending, CancellationToken.None)
            .GetAwaiter().GetResult();
        if (errors.Count > 0)
        {
            MessageBox.Show(
                "部分目录接管失败：\n" + string.Join("\n", errors),
                "接管失败", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }

    /// <summary>
    /// 启动后台检查更新：有新版时弹托盘气泡，点击打开 GitHub 发布页。
    /// 全程静默，不阻塞启动、不弹错误框。
    /// </summary>
    private async Task CheckForUpdatesAsync(Window mainWindow, UpdateService updateService)
    {
        try
        {
            var result = await updateService.CheckAsync(force: false);
            if (!result.HasUpdate || result.LatestVersion is null)
                return;
            await Dispatcher.InvokeAsync(() =>
            {
                _tray?.ShowBalloon(
                    "发现新版本",
                    $"GameSaveSync v{result.LatestVersion.ToString(3)} 已发布，点击查看。",
                    onClick: () =>
                    {
                        UpdateService.OpenReleasesPage();
                        if (mainWindow is Views.MainWindow window)
                        {
                            window.Show();
                            window.WindowState = WindowState.Normal;
                            window.Activate();
                        }
                    });
                Log.Information("提示更新：v{Version}。", result.LatestVersion.ToString(3));
            });
        }
        catch (Exception ex)
        {
            Log.Information(ex, "启动更新检查失败（已忽略）。");
        }
    }

    /// <summary>
    /// Mutex 名称：仓库路径 SHA256 前 16 位 + 档案 ID（T15）。
    /// 同机多档案各自独立实例，避免切换档案时互相顶掉同一仓库的写入。
    /// </summary>
    private static string BuildMutexName(string? repoPath, string? profileId)
    {
        if (string.IsNullOrWhiteSpace(repoPath))
            return $"GameSaveSync-default-{profileId ?? "default"}";
        var hash = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(repoPath)));
        return $"GameSaveSync-{hash[..16].ToLowerInvariant()}-{profileId ?? "default"}";
    }

    private static void ConfigureLogging()
    {
        Directory.CreateDirectory(LogDirectory);
        Log.Logger = new LoggerConfiguration()
            .MinimumLevel.Information()
            .WriteTo.File(
                Path.Combine(LogDirectory, "log.txt"),
                rollingInterval: RollingInterval.Day,
                retainedFileCountLimit: 31,
                outputTemplate: "[{Timestamp:yyyy-MM-dd HH:mm:ss} {Level:u3}] {Message:lj}{NewLine}{Exception}")
            .CreateLogger();
        Log.Information("========== GameSaveSync 启动（By Jiale） ==========");
    }

    private void HookGlobalExceptions()
    {
        DispatcherUnhandledException += (_, args) =>
        {
            Log.Error(args.Exception, "未处理的 UI 异常。");
            args.Handled = true;
        };
        AppDomain.CurrentDomain.UnhandledException += (_, args) =>
        {
            if (args.ExceptionObject is Exception ex)
                Log.Fatal(ex, "未处理异常（AppDomain）。");
            Log.CloseAndFlush();
        };
        TaskScheduler.UnobservedTaskException += (_, args) =>
        {
            Log.Error(args.Exception, "未观察的任务异常。");
            args.SetObserved();
        };
    }

    /// <summary>主题设置为“跟随系统”时，响应 Windows 深色模式切换。</summary>
    private void OnUserPreferenceChanged(object sender, Microsoft.Win32.UserPreferenceChangedEventArgs e)
    {
        if (e.Category == Microsoft.Win32.UserPreferenceCategory.General
            && ThemeService.Current == AppTheme.System)
        {
            Dispatcher.Invoke(() => ThemeService.Apply(AppTheme.System));
        }
    }

    protected override void OnExit(ExitEventArgs e)
    {
        Microsoft.Win32.SystemEvents.UserPreferenceChanged -= OnUserPreferenceChanged;
        try
        {
            _monitor?.Dispose();
            // 游戏仍在运行：会话记到退出时刻（AppClosed）
            try
            {
                _sessionRecorder?.StopAsync().GetAwaiter().GetResult();
            }
            catch (Exception ex)
            {
                Log.Error(ex, "退出时收尾游戏会话失败。");
            }
            _tray?.Dispose();
            if (_services is not null)
            {
                _services.GetRequiredService<GameSaveSyncAppService>().DisposeAsync().AsTask()
                    .GetAwaiter().GetResult();
                _services.Dispose();
            }
            _singleInstanceMutex?.Dispose();
        }
        finally
        {
            Log.Information("========== GameSaveSync 退出 ==========");
            Log.CloseAndFlush();
        }
        base.OnExit(e);
    }
}
