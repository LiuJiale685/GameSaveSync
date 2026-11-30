// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace GameSaveSync.FileSystem;

/// <summary>
/// 目录 junction（reparse point）的创建 / 查询 / 删除（docs/多用户方案.md §6.1）。
/// <para>
/// 游戏认死存档路径，多档案切换时把该路径变成指向当前档案物理根的 junction，
/// 切换只改指向，不做全量拷贝。junction 走 reparse point，**不需要管理员权限**。
/// </para>
/// </summary>
public static class JunctionLink
{
    private const uint GenericWrite = 0x40000000;
    private const uint FileShareRead = 0x00000001;
    private const uint FileShareWrite = 0x00000002;
    private const uint FileShareDelete = 0x00000004;
    private const uint OpenExisting = 3;
    private const uint FileFlagBackupSemantics = 0x02000000;
    private const uint FileFlagOpenReparsePoint = 0x00200000;
    private const uint FsctlSetReparsePoint = 0x000900A4;
    private const uint FsctlDeleteReparsePoint = 0x000900AC;
    private const uint FsctlGetReparsePoint = 0x000900A8;

    private const uint IoReparseTagMountPoint = 0xA0000003;
    private const int MaxReparseDataBufferSize = 16 * 1024;

    // REPARSE_DATA_BUFFER(8) + MountPointReparseBuffer:
    //   SubstituteNameOffset(2) SubstituteNameLength(2) PrintNameOffset(2) PrintNameLength(2)
    //   → 路径缓冲从偏移 16 开始，ReparseDataLength = 路径字节数 + 8
    //   注意：挂载点缓冲区没有 Flags 字段（Flags 只存在于符号链接缓冲区），多写 4 字节会报 4392。
    private const int MountPointHeaderSize = 8;
    private const int MountPointPathBufferOffset = 16;

    /// <summary>
    /// 判断路径是否为目录 reparse point（junction 或符号链接）。
    /// 不存在的路径返回 false。
    /// </summary>
    public static bool IsReparsePoint(string path)
    {
        try
        {
            using var handle = OpenReparsePoint(path, GenericWrite);
            return handle is not null && TryGetTag(handle, out _);
        }
        catch (IOException)
        {
            return false;
        }
        catch (UnauthorizedAccessException)
        {
            // 无权打开（例如系统保护目录）：保守视为受管/不可改
            return true;
        }
    }

    /// <summary>
    /// 读取 junction 的当前目标（绝对路径）；不是 junction 或读取失败返回 null。
    /// </summary>
    public static string? TryGetTarget(string path)
    {
        using var handle = TryOpen(path);
        if (handle is null)
            return null;

        var buffer = new byte[MaxReparseDataBufferSize];
        if (!DeviceIoControl(
                handle, FsctlGetReparsePoint,
                null, 0,
                buffer, (uint)buffer.Length,
                out var returned, IntPtr.Zero)
            || returned < 8)
        {
            return null;
        }

        var tag = BitConverter.ToUInt32(buffer, 0);
        if (tag != IoReparseTagMountPoint)
            return null;

        var substituteNameOffset = BitConverter.ToUInt16(buffer, 8);
        var substituteNameLength = BitConverter.ToUInt16(buffer, 10);
        if (substituteNameOffset + substituteNameLength > buffer.Length - MountPointPathBufferOffset)
            return null;

        var target = System.Text.Encoding.Unicode.GetString(
            buffer, MountPointPathBufferOffset + substituteNameOffset, substituteNameLength);

        // NT 命名空间前缀：\??\C:\...
        if (target.StartsWith(@"\??\", StringComparison.Ordinal))
            target = target[4..];
        return target;
    }

    /// <summary>
    /// 创建目录 junction。<paramref name="linkPath"/> 必须不存在或为空目录。
    /// </summary>
    public static void Create(string linkPath, string targetPath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(linkPath);
        ArgumentException.ThrowIfNullOrWhiteSpace(targetPath);

        var fullLink = Path.GetFullPath(linkPath).TrimEnd(Path.DirectorySeparatorChar);
        var fullTarget = Path.GetFullPath(targetPath).TrimEnd(Path.DirectorySeparatorChar);

        if (!Directory.Exists(fullTarget))
            throw new DirectoryNotFoundException($"junction 目标目录不存在：{fullTarget}");
        if (IsReparsePoint(fullLink))
            throw new IOException($"目标已是链接，拒绝重复挂载：{fullLink}");
        if (Directory.Exists(fullLink)
            && Directory.EnumerateFileSystemEntries(fullLink).Any())
        {
            throw new IOException($"挂载点不是空目录，拒绝覆盖：{fullLink}");
        }

        Directory.CreateDirectory(fullLink);
        Directory.CreateDirectory(fullTarget);

        // 替换名必须为 NT 路径（\??\C:\...），打印名用于资源管理器显示
        var substitute = @"\??\" + fullTarget;
        var print = fullTarget;
        var substituteBytes = System.Text.Encoding.Unicode.GetBytes(substitute);
        var printBytes = System.Text.Encoding.Unicode.GetBytes(print);

        // 每个名字都以 NUL 结尾；PrintNameOffset 从 SubstituteName 的结束符之后开始。
        // 与系统自身创建 junction 时的缓冲区布局保持一致（否则 FSCTL 报 4392）。
        var substituteNameOffset = 0;
        var substituteNameLength = substituteBytes.Length;
        var printNameOffset = substituteNameLength + 2;
        var printNameLength = printBytes.Length;
        var pathBufferLength = substituteNameLength + 2 + printNameLength + 2;

        var reparseDataLength = MountPointHeaderSize + pathBufferLength;
        var buffer = new byte[8 + reparseDataLength];

        BitConverter.GetBytes(IoReparseTagMountPoint).CopyTo(buffer, 0);
        BitConverter.GetBytes((ushort)reparseDataLength).CopyTo(buffer, 4);
        BitConverter.GetBytes((ushort)0).CopyTo(buffer, 6); // Reserved
        BitConverter.GetBytes((ushort)substituteNameOffset).CopyTo(buffer, 8);
        BitConverter.GetBytes((ushort)substituteNameLength).CopyTo(buffer, 10);
        BitConverter.GetBytes((ushort)printNameOffset).CopyTo(buffer, 12);
        BitConverter.GetBytes((ushort)printNameLength).CopyTo(buffer, 14);
        substituteBytes.CopyTo(buffer, MountPointPathBufferOffset);
        printBytes.CopyTo(buffer, MountPointPathBufferOffset + printNameOffset);

        using var handle = OpenReparsePoint(fullLink, GenericWrite)
            ?? throw new IOException($"无法打开挂载点：{fullLink}");

        if (!DeviceIoControl(
                handle, FsctlSetReparsePoint,
                buffer, (uint)buffer.Length,
                null, 0,
                out _, IntPtr.Zero))
        {
            var error = Marshal.GetLastWin32Error();
            throw new IOException(
                $"创建 junction 失败：{fullLink} → {fullTarget}（Win32 错误 {error}）",
                new Win32Exception(error));
        }
    }

    /// <summary>删除 junction（只删链接本身，绝不删除目标内容）。</summary>
    public static void Delete(string linkPath)
    {
        if (!IsReparsePoint(linkPath))
        {
            if (Directory.Exists(linkPath) && !Directory.EnumerateFileSystemEntries(linkPath).Any())
                Directory.Delete(linkPath, recursive: false);
            return;
        }

        using var handle = OpenReparsePoint(linkPath, GenericWrite)
            ?? throw new IOException($"无法打开挂载点：{linkPath}");

        // FSCTL_DELETE_REPARSE_POINT 要求传入 REPARSE_DATA_BUFFER 头（tag + 长度），否则报 1784。
        var deleteBuffer = new byte[8];
        BitConverter.GetBytes(IoReparseTagMountPoint).CopyTo(deleteBuffer, 0);
        BitConverter.GetBytes((ushort)0).CopyTo(deleteBuffer, 4);
        BitConverter.GetBytes((ushort)0).CopyTo(deleteBuffer, 6);

        if (!DeviceIoControl(
                handle, FsctlDeleteReparsePoint,
                deleteBuffer, (uint)deleteBuffer.Length,
                null, 0,
                out _, IntPtr.Zero))
        {
            var error = Marshal.GetLastWin32Error();
            throw new IOException(
                $"删除 junction 失败：{linkPath}（Win32 错误 {error}）",
                new Win32Exception(error));
        }

        // reparse point 摘除后目录为空，可正常删除
        try
        {
            Directory.Delete(linkPath, recursive: false);
        }
        catch (IOException)
        {
            // 残留空目录不影响正确性
        }
    }

    private static SafeFileHandle? TryOpen(string path)
    {
        if (!Directory.Exists(path) && !File.Exists(path))
            return null;
        return OpenReparsePoint(path, GenericWrite);
    }

    private static SafeFileHandle? OpenReparsePoint(string path, uint access)
    {
        var handle = CreateFileW(
            path,
            access,
            FileShareRead | FileShareWrite | FileShareDelete,
            IntPtr.Zero,
            OpenExisting,
            FileFlagBackupSemantics | FileFlagOpenReparsePoint,
            IntPtr.Zero);

        if (handle.IsInvalid)
            return null;
        return handle;
    }

    private static bool TryGetTag(SafeFileHandle handle, out uint tag)
    {
        tag = 0;
        var buffer = new byte[MaxReparseDataBufferSize];
        if (!DeviceIoControl(
                handle, FsctlGetReparsePoint,
                null, 0,
                buffer, (uint)buffer.Length,
                out var returned, IntPtr.Zero)
            || returned < 8)
        {
            return false;
        }
        tag = BitConverter.ToUInt32(buffer, 0);
        return true;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFileW(
        string lpFileName,
        uint dwDesiredAccess,
        uint dwShareMode,
        IntPtr lpSecurityAttributes,
        uint dwCreationDisposition,
        uint dwFlagsAndAttributes,
        IntPtr hTemplateFile);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DeviceIoControl(
        SafeFileHandle hDevice,
        uint dwIoControlCode,
        byte[]? lpInBuffer,
        uint nInBufferSize,
        byte[]? lpOutBuffer,
        uint nOutBufferSize,
        out uint lpBytesReturned,
        IntPtr lpOverlapped);
}
