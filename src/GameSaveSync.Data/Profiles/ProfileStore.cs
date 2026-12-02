// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.Text;
using System.Text.Json;
using GameSaveSync.Core.Models;
using GameSaveSync.Core.Services;
using Serilog;

namespace GameSaveSync.Data.Profiles;

/// <summary>
/// 机器级档案清单（%LOCALAPPDATA%/GameSaveSync/profiles.json，见 docs/多用户方案.md §5.1/§8）。
/// <para>
/// 必须在打开任何档案的 state.db 之前读取：当前档案决定了使用哪个数据库文件；
/// 仓库路径也存放在这里，避免「每档案一库」后各档案指向不同仓库。
/// </para>
/// </summary>
public sealed class ProfileStore
{
    private const string FileName = "profiles.json";

    private readonly string _rootDirectory;
    private readonly object _sync = new();

    public ProfileStore(string? rootDirectory = null)
    {
        _rootDirectory = rootDirectory ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "GameSaveSync");
    }

    /// <summary>加载后的清单（<see cref="Load"/> 成功后可用）。</summary>
    public ProfilesFile? Current { get; private set; }

    public string FilePath => Path.Combine(_rootDirectory, FileName);

    /// <summary>档案清单文件是否已存在（首次启动为 false）。</summary>
    public bool Exists => File.Exists(FilePath);

    /// <summary>机器级根目录（日志、journals 等共用）。</summary>
    public string RootDirectory => _rootDirectory;

    /// <summary>档案目录：profiles/&lt;profileId&gt;/。</summary>
    public string GetProfileDirectory(string profileId)
        => Path.Combine(_rootDirectory, "profiles", profileId);

    /// <summary>档案数据库：profiles/&lt;profileId&gt;/state.db。</summary>
    public string GetProfileDatabasePath(string profileId)
        => Path.Combine(GetProfileDirectory(profileId), "state.db");

    /// <summary>档案存档物理根：profiles/&lt;profileId&gt;/saves/（第 3 步 junction 的目标）。</summary>
    public string GetProfileSavesDirectory(string profileId)
        => Path.Combine(GetProfileDirectory(profileId), "saves");

    /// <summary>
    /// 读取档案清单；不存在时创建「默认档案」。
    /// <para>
    /// 老用户升级：默认档案沿用原 state.db（整体移入 profiles/default/state.db），
    /// 仓库路径从老库 Meta 迁出到 profiles.json，老仓库与老数据无需迁移。
    /// </para>
    /// </summary>
    /// <param name="legacyRepoPath">从老 state.db 读出的仓库路径（可为空）。</param>
    public ProfilesFile Load(string? legacyRepoPath = null)
    {
        lock (_sync)
        {
            var existing = TryLoad();
            if (existing is { Profiles.Count: > 0 })
            {
                Current = existing;
                return existing;
            }

            var defaultProfile = new ProfileRecord
            {
                ProfileId = "default",
                PlayerId = Guid.NewGuid().ToString("D"),
                DisplayName = "默认档案",
                IsDefault = true,
                CreatedAtUtc = UtcClock.Now(),
            };

            var file = new ProfilesFile
            {
                RepoPath = legacyRepoPath ?? string.Empty,
                CurrentProfileId = defaultProfile.ProfileId,
                Profiles = new List<ProfileRecord> { defaultProfile },
            };

            MigrateLegacyDatabase(defaultProfile.ProfileId);

            Current = file;
            Save(file);
            Log.Information("已创建默认档案（profileId={ProfileId}）。", defaultProfile.ProfileId);
            return file;
        }
    }

    /// <summary>老版本单库 GameSaveSync/state.db → profiles/default/state.db。</summary>
    private void MigrateLegacyDatabase(string defaultProfileId)
    {
        var legacyDb = Path.Combine(_rootDirectory, "state.db");
        var targetDb = GetProfileDatabasePath(defaultProfileId);
        if (!File.Exists(legacyDb) || File.Exists(targetDb))
            return;

        Directory.CreateDirectory(GetProfileDirectory(defaultProfileId));
        File.Move(legacyDb, targetDb);
        Log.Information("已把原有 state.db 归入默认档案：{Path}", targetDb);
    }

    /// <summary>当前档案（清单未加载时为 null）。</summary>
    public ProfileRecord? GetCurrentProfile()
        => Current?.GetCurrent();

    /// <summary>当前档案的运行期上下文。</summary>
    public ProfileContext GetCurrentContext()
    {
        var profile = GetCurrentProfile()
            ?? throw new InvalidOperationException("档案清单尚未加载。");
        return ToContext(profile);
    }

    /// <summary>新增档案并持久化（不改变当前档案）。</summary>
    public ProfileRecord AddProfile(string displayName, string playerId)
    {
        lock (_sync)
        {
            var file = Current ?? throw new InvalidOperationException("档案清单尚未加载。");
            var name = displayName.Trim();
            if (name.Length == 0)
                throw new ArgumentException("档案名称不能为空。", nameof(displayName));
            if (file.Profiles.Any(p => string.Equals(p.DisplayName, name, StringComparison.OrdinalIgnoreCase)))
                throw new InvalidOperationException($"已存在同名档案：{name}");

            var profile = new ProfileRecord
            {
                ProfileId = Guid.NewGuid().ToString("D"),
                PlayerId = playerId,
                DisplayName = name,
                IsDefault = false,
                CreatedAtUtc = UtcClock.Now(),
            };
            file.Profiles.Add(profile);
            Save(file);
            return profile;
        }
    }

    /// <summary>重命名档案（显示名，仓库 playerId 与目录不变）。</summary>
    public ProfileRecord RenameProfile(string profileId, string displayName)
    {
        lock (_sync)
        {
            var file = Current ?? throw new InvalidOperationException("档案清单尚未加载。");
            var profile = file.Find(profileId)
                ?? throw new InvalidOperationException($"档案 {profileId} 不存在。");
            var name = displayName.Trim();
            if (name.Length == 0)
                throw new ArgumentException("档案名称不能为空。", nameof(displayName));
            if (file.Profiles.Any(p =>
                    !ReferenceEquals(p, profile)
                    && string.Equals(p.DisplayName, name, StringComparison.OrdinalIgnoreCase)))
                throw new InvalidOperationException($"已存在同名档案：{name}");

            profile.DisplayName = name;
            Save(file);
            return profile;
        }
    }

    /// <summary>
    /// 设置档案头像：把图片复制到 profiles/&lt;profileId&gt;/avatar-&lt;token&gt;.*，并持久化路径。
    /// <para>
    /// 文件名带唯一后缀：WPF 图像按 URI 缓存且会锁文件，复用同名路径会显示旧图或删除失败。
    /// 旧头像文件会尽力删除，删除失败只记日志。
    /// </para>
    /// </summary>
    public ProfileRecord SetProfileAvatar(string profileId, string sourceImagePath)
    {
        lock (_sync)
        {
            var file = Current ?? throw new InvalidOperationException("档案清单尚未加载。");
            var profile = file.Find(profileId)
                ?? throw new InvalidOperationException($"档案 {profileId} 不存在。");

            var directory = GetProfileDirectory(profileId);
            Directory.CreateDirectory(directory);

            var extension = Path.GetExtension(sourceImagePath);
            if (string.IsNullOrEmpty(extension))
                extension = ".png";
            var token = Guid.NewGuid().ToString("N")[..8];
            var target = Path.Combine(
                directory, $"avatar-{token}{extension.ToLowerInvariant()}");
            File.Copy(sourceImagePath, target, overwrite: false);

            DeleteOtherAvatars(directory, target);

            profile.AvatarPath = target;
            Save(file);
            return profile;
        }
    }

    private static void DeleteOtherAvatars(string directory, string keepPath)
    {
        foreach (var existing in Directory.EnumerateFiles(directory, "avatar-*"))
        {
            if (string.Equals(existing, keepPath, StringComparison.OrdinalIgnoreCase))
                continue;
            try
            {
                File.Delete(existing);
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                // 可能正被界面上的 Image 控件占用，下次启动清理；不影响正确性
                Log.Warning(ex, "删除旧头像失败：{Path}", existing);
            }
        }
    }

    /// <summary>切换当前档案并持久化（进程重启由 Desktop 编排）。</summary>
    public void SetCurrent(string profileId)
    {
        lock (_sync)
        {
            var file = Current ?? throw new InvalidOperationException("档案清单尚未加载。");
            if (file.Find(profileId) is null)
                throw new InvalidOperationException($"档案 {profileId} 不存在。");
            file.CurrentProfileId = profileId;
            Save(file);
        }
    }

    /// <summary>更新机器级仓库路径并持久化。</summary>
    public void SetRepoPath(string repoPath)
    {
        lock (_sync)
        {
            var file = Current ?? throw new InvalidOperationException("档案清单尚未加载。");
            file.RepoPath = repoPath;
            Save(file);
        }
    }

    /// <summary>持久化档案选择窗口的“自动进入上次使用的档案”勾选状态。</summary>
    public void SetAutoEnter(bool autoEnter)
    {
        lock (_sync)
        {
            var file = Current ?? throw new InvalidOperationException("档案清单尚未加载。");
            if (file.AutoEnter == autoEnter)
                return;
            file.AutoEnter = autoEnter;
            Save(file);
        }
    }

    private ProfilesFile? TryLoad()
    {
        try
        {
            if (!File.Exists(FilePath))
                return null;
            var json = File.ReadAllText(FilePath, Encoding.UTF8);
            var file = JsonSerializer.Deserialize<ProfilesFile>(json, RepoJson.SerializerOptions);
            if (file is null)
                return null;
            if (file.SchemaVersion != ProfilesFile.CurrentSchemaVersion)
            {
                Log.Warning(
                    "profiles.json 的 schemaVersion={Version} 与本机支持的 {Supported} 不一致，已忽略。",
                    file.SchemaVersion, ProfilesFile.CurrentSchemaVersion);
                return null;
            }
            return file;
        }
        catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException)
        {
            Log.Error(ex, "读取 profiles.json 失败，将按无档案处理。");
            return null;
        }
    }

    /// <summary>写入清单（临时文件 + 原子替换，避免断电留下半截 JSON）。</summary>
    private void Save(ProfilesFile file)
    {
        Directory.CreateDirectory(_rootDirectory);
        var json = JsonSerializer.Serialize(file, RepoJson.SerializerOptions);
        var tempPath = $"{FilePath}.{Guid.NewGuid():N}.tmp";
        File.WriteAllText(tempPath, json, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        File.Move(tempPath, FilePath, overwrite: true);
    }

    /// <summary>由档案记录构造运行期上下文。</summary>
    public static ProfileContext ToContext(ProfileRecord profile)
        => new(profile.ProfileId, profile.PlayerId, profile.DisplayName, profile.IsDefault);
}
