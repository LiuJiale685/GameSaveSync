// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.Security.Cryptography;
using System.Text;

namespace GameSaveSync.Sync.MountManager;

/// <summary>
/// 目录内容指纹（docs/多用户方案.md §6.3）：文件数 + 总大小 + 最新修改时间 的摘要。
/// <para>
/// 用于识别「接管后目录是否被外部改动过」。不逐个哈希文件——那会在接管时
/// 付出与全量备份同等的代价，而这里只需要一个能发现变化的廉价信号。
/// </para>
/// </summary>
public static class ContentFingerprint
{
    /// <summary>计算目录指纹；目录不存在返回空串。</summary>
    public static string Compute(string directory)
    {
        if (!Directory.Exists(directory))
            return string.Empty;

        long count = 0;
        long totalSize = 0;
        var newest = DateTime.MinValue;

        var options = new EnumerationOptions
        {
            RecurseSubdirectories = true,
            IgnoreInaccessible = true,
            AttributesToSkip = FileAttributes.ReparsePoint,
        };

        foreach (var path in Directory.EnumerateFiles(directory, "*", options))
        {
            // 归属标记自身不算内容，否则写入标记后指纹立刻失配
            if (string.Equals(Path.GetFileName(path), Core.Models.OwnerMarker.FileName,
                    StringComparison.OrdinalIgnoreCase))
                continue;

            count++;
            try
            {
                var info = new FileInfo(path);
                if (!info.Exists)
                    continue;
                totalSize += info.Length;
                if (info.LastWriteTimeUtc > newest)
                    newest = info.LastWriteTimeUtc;
            }
            catch (IOException)
            {
                // 正在被写：忽略该文件即可，指纹本就是近似信号
            }
        }

        var material = $"{count}:{totalSize}:{newest.Ticks}";
        var hash = SHA256.HashData(Encoding.UTF8.GetBytes(material));
        return Convert.ToHexString(hash)[..16].ToLowerInvariant();
    }
}
