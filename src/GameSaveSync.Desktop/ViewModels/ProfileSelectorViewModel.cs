// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.IO;
using System.Linq;
using System.Windows;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using GameSaveSync.Core.Models;
using GameSaveSync.Data.Profiles;
using GameSaveSync.Desktop.Services;

namespace GameSaveSync.Desktop.ViewModels;

/// <summary>
/// 启动时的档案选择窗口 ViewModel（GameVault 风格轮播）：
/// 全部档案排成一行，居中者放大、两侧逐级缩小；末尾是“新建用户”加号。
/// 鼠标滚轮 / ←→ 键可切换居中档案，底部勾选框控制 3 秒自动进入。
/// </summary>
public sealed partial class ProfileSelectorViewModel : ObservableObject
{
    // 轮播尺寸：居中（大）、相邻（中）、更远（小）
    private const double CenterWidth = 196, CenterHeight = 172;
    private const double NearWidth = 126, NearHeight = 112;
    private const double FarWidth = 92, FarHeight = 82;

    private readonly ProfileStore _store;
    private readonly IDialogService _dialog;

    /// <summary>用户做出选择（含自动进入）后触发，窗口据此关闭并返回档案 ID。</summary>
    public event Action? ProfileChosen;

    /// <summary>选中变化后请求窗口把该方块滚动到可视区中央（参数：是否播放动画）。</summary>
    public event Action<bool>? ScrollToSelectedRequested;

    /// <summary>被选中的档案 ID（窗口关闭后由 App 读取）。</summary>
    public string? SelectedProfileId { get; private set; }

    /// <summary>真实档案顺序（不重复）。</summary>
    private readonly List<ProfileRecord> _records = new();

    /// <summary>
    /// 轮播渲染集合：把档案顺序重复三份，左右各留一份“尾巴”，
    /// 让首尾相连的循环滚动在视觉上没有断点。选中项始终落在中间那份附近。
    /// </summary>
    public ObservableCollection<ProfileTile> RenderTiles { get; } = new();

    /// <summary>当前居中项在 RenderTiles 中的索引。</summary>
    [ObservableProperty]
    private int _selectedIndex;

    /// <summary>当前居中的方块（可能来自任一副本）。</summary>
    public ProfileTile? SelectedTile =>
        SelectedIndex >= 0 && SelectedIndex < RenderTiles.Count
            ? RenderTiles[SelectedIndex]
            : null;

    /// <summary>选中项在真实档案顺序中的下标（0..Count-1）。</summary>
    public int SelectedRecordIndex =>
        _records.Count == 0 ? -1 : SelectedIndex % _records.Count;

    /// <summary>底部勾选框：未操作时是否 3 秒后自动进入上次使用的档案。</summary>
    [ObservableProperty]
    private bool _autoEnter = true;

    [ObservableProperty]
    private int _countdownSeconds = 3;

    public bool HasProfiles => _records.Count > 0;

    // ---- 新建用户浮层 ----

    [ObservableProperty] private bool _isCreating;
    [ObservableProperty] private string _newProfileName = string.Empty;
    [ObservableProperty] private string _errorText = string.Empty;

    // ---- 编辑用户浮层（居中方块右下角齿轮） ----

    [ObservableProperty] private bool _isEditing;
    [ObservableProperty] private string _editName = string.Empty;
    [ObservableProperty] private string _editAvatarPath = string.Empty;
    [ObservableProperty] private bool _editHasAvatar;
    [ObservableProperty] private string _editInitial = "?";

    private ProfileRecord? _editTarget;

    public ProfileSelectorViewModel(ProfileStore store, string recentProfileId)
        : this(store, recentProfileId, new DialogService())
    {
    }

    public ProfileSelectorViewModel(ProfileStore store, string recentProfileId, IDialogService dialog)
    {
        _store = store;
        _dialog = dialog;

        var file = store.Current;
        var recent = file?.Find(recentProfileId) ?? file?.GetCurrent();
        var ordered = (file?.Profiles ?? new List<ProfileRecord>())
            .OrderByDescending(p => recent is not null
                                    && string.Equals(p.ProfileId, recent.ProfileId,
                                        StringComparison.OrdinalIgnoreCase))
            .ThenBy(p => p.DisplayName, StringComparer.CurrentCulture)
            .ToList();

        // 把最近使用的档案旋转到列表中间，两侧档案数量相近，
        // 排布成“小小小 [大] 小小 +”，避免初始时选中块贴在行首。
        if (ordered.Count > 1)
        {
            var centerIndex = ordered.Count / 2;
            var rotated = new List<ProfileRecord>(ordered.Count);
            for (var i = 0; i < ordered.Count; i++)
                rotated.Add(ordered[(i - centerIndex + ordered.Count) % ordered.Count]);
            ordered = rotated;
        }

        foreach (var profile in ordered)
            _records.Add(profile);

        // 最近使用的档案已被旋转到 ordered 中间，初始就落在中间副本的同一位置
        RebuildRenderTiles();
        SelectedIndex = _records.Count + (_records.Count == 0 ? 0 : _records.Count / 2);
        ApplyLayout();
    }

    /// <summary>把档案顺序重复三份，得到可无限循环的渲染集合。</summary>
    private void RebuildRenderTiles()
    {
        RenderTiles.Clear();
        for (var copy = 0; copy < 3; copy++)
            foreach (var record in _records)
                RenderTiles.Add(new ProfileTile(record));
    }

    partial void OnSelectedIndexChanged(int value)
    {
        ApplyLayout();
        OnPropertyChanged(nameof(SelectedTile));
        OnPropertyChanged(nameof(SelectedRecordIndex));
        ScrollToSelectedRequested?.Invoke(true);
    }

    /// <summary>按与居中方块的距离设置每个方块的大小与透明度（循环取最短距离）。</summary>
    private void ApplyLayout()
    {
        if (_records.Count == 0)
            return;

        var count = _records.Count;
        for (var i = 0; i < RenderTiles.Count; i++)
        {
            // 直线距离即可：选中项始终位于中间副本，左右各留一整份，
            // 超出相邻距离的一律按最远尺寸处理。
            var raw = Math.Abs(i - SelectedIndex);
            var distance = raw >= count ? 2 : raw;
            var (width, height, opacity) = distance switch
            {
                0 => (CenterWidth, CenterHeight, 1.0),
                1 => (NearWidth, NearHeight, 0.85),
                _ => (FarWidth, FarHeight, 0.6),
            };
            RenderTiles[i].ApplyLayout(width, height, opacity, distance == 0);
        }
    }

    /// <summary>倒数一秒；返回 true 表示时间到，应立即自动进入选中档案。</summary>
    public bool TickCountdown()
    {
        if (CountdownSeconds <= 0)
            return true;
        CountdownSeconds--;
        return CountdownSeconds <= 0;
    }

    /// <summary>左右移动居中方块（鼠标滚轮 / ←→ 键），首尾循环。</summary>
    public void MoveSelection(int delta)
    {
        var count = _records.Count;
        if (count == 0)
            return;

        var index = SelectedIndex + delta;
        // 连续快速按键可能一次越过两侧副本，折回中间副本，避免索引越界
        if (index < 0 || index >= RenderTiles.Count)
            index = count + (((index % count) + count) % count);
        SelectedIndex = index;
        CountdownSeconds = 3;
    }

    /// <summary>
    /// 把选中索引归一化回中间副本（窗口滚动动画结束后调用）。
    /// 返回 true 表示发生了“跳位”，窗口需要无动画地校正平移量。
    /// </summary>
    public bool NormalizeSelection()
    {
        var count = _records.Count;
        if (count == 0)
            return false;

        // 中间副本区间：[count, 2*count)
        var offset = SelectedIndex;
        // 取模到 [0, count)
        var normalized = ((offset % count) + count) % count;
        var target = count + normalized;
        if (target == SelectedIndex)
            return false;

        SelectedIndex = target;
        return true;
    }

    [RelayCommand]
    private void SelectNext() => MoveSelection(1);

    [RelayCommand]
    private void SelectPrevious() => MoveSelection(-1);

    /// <summary>点击方块：未居中则先居中；已居中则直接进入。</summary>
    [RelayCommand]
    private void ClickTile(ProfileTile? tile)
    {
        if (tile is null)
            return;

        var index = RenderTiles.IndexOf(tile);
        if (index < 0)
            return;

        if (index != SelectedIndex)
        {
            SelectedIndex = index;
            CountdownSeconds = 3;
            return;
        }
        Enter(tile.Profile);
    }

    /// <summary>键盘回车：进入当前居中的档案。</summary>
    [RelayCommand]
    private void EnterSelected()
    {
        if (SelectedTile is not null)
            Enter(SelectedTile.Profile);
    }

    /// <summary>自动进入（倒计时结束）。</summary>
    public void EnterRecent()
    {
        if (SelectedTile is not null)
            Enter(SelectedTile.Profile);
    }

    // ---- 编辑（头像/用户名） ----

    [RelayCommand]
    private void BeginEdit(ProfileTile? tile)
    {
        if (tile is null)
            return;
        _editTarget = tile.Profile;
        EditName = tile.DisplayName;
        EditAvatarPath = tile.AvatarPath;
        EditHasAvatar = tile.HasAvatar;
        EditInitial = tile.Initial;
        ErrorText = string.Empty;
        IsEditing = true;
    }

    [RelayCommand]
    private void ChangeEditAvatar()
    {
        var target = _editTarget;
        if (target is null)
            return;

        var source = _dialog.PickImageFile("选择档案头像");
        if (source is null)
            return;

        try
        {
            _store.SetProfileAvatar(target.ProfileId, source);
            var updated = _store.Current?.Find(target.ProfileId);
            EditAvatarPath = updated?.AvatarPath ?? string.Empty;
            EditHasAvatar = !string.IsNullOrEmpty(EditAvatarPath) && File.Exists(EditAvatarPath);
            RefreshTile(target.ProfileId);
            ErrorText = string.Empty;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            ErrorText = "复制头像文件失败：" + ex.Message;
        }
    }

    [RelayCommand]
    private void SaveEdit()
    {
        var target = _editTarget;
        if (target is null)
        {
            IsEditing = false;
            return;
        }

        var name = EditName?.Trim();
        if (string.IsNullOrWhiteSpace(name))
        {
            ErrorText = "用户名不能为空。";
            return;
        }
        if (string.Equals(name, target.DisplayName, StringComparison.Ordinal))
        {
            IsEditing = false;
            return;
        }

        try
        {
            _store.RenameProfile(target.ProfileId, name);
            RefreshTile(target.ProfileId);
            IsEditing = false;
            ErrorText = string.Empty;
        }
        catch (Exception ex) when (ex is InvalidOperationException or ArgumentException)
        {
            ErrorText = ex.Message;
        }
    }

    [RelayCommand]
    private void CancelEdit()
    {
        IsEditing = false;
        ErrorText = string.Empty;
    }

    /// <summary>档案改名或换头像后，刷新三份副本里对应的方块。</summary>
    private void RefreshTile(string profileId)
    {
        var updated = _store.Current?.Find(profileId);
        if (updated is null)
            return;

        // 同步更新真实档案顺序中的记录
        var recordIndex = _records.FindIndex(r =>
            string.Equals(r.ProfileId, profileId, StringComparison.OrdinalIgnoreCase));
        if (recordIndex < 0)
            return;
        _records[recordIndex] = updated;

        // 三份副本中同位置的方块全部替换，保留当前选中索引
        for (var i = 0; i < RenderTiles.Count; i++)
        {
            if (i % _records.Count != recordIndex)
                continue;
            RenderTiles[i] = new ProfileTile(updated);
        }
        ApplyLayout();
    }

    // ---- 新建用户 ----

    [RelayCommand]
    private void BeginCreate()
    {
        IsCreating = true;
        NewProfileName = string.Empty;
        ErrorText = string.Empty;
    }

    [RelayCommand]
    private void CancelCreate()
    {
        IsCreating = false;
        NewProfileName = string.Empty;
        ErrorText = string.Empty;
    }

    /// <summary>新建档案并直接进入：只创建配置与独立数据库目录，不移动任何存档。</summary>
    [RelayCommand]
    private void CreateProfile()
    {
        var name = NewProfileName?.Trim();
        if (string.IsNullOrWhiteSpace(name))
        {
            ErrorText = "请填写用户名，例如“小明”。";
            return;
        }

        try
        {
            var created = _store.AddProfile(name, Guid.NewGuid().ToString("D"));
            Enter(created);
        }
        catch (Exception ex) when (ex is InvalidOperationException or ArgumentException)
        {
            ErrorText = ex.Message;
        }
    }

    private void Enter(ProfileRecord profile)
    {
        SelectedProfileId = profile.ProfileId;
        ProfileChosen?.Invoke();
    }
}

/// <summary>档案方块的数据：尺寸随轮播位置变化（头像或首字占位）。</summary>
public sealed partial class ProfileTile : ObservableObject
{
    public ProfileTile(ProfileRecord profile) => Profile = profile;

    public ProfileRecord Profile { get; }

    public string DisplayName => Profile.DisplayName;

    public string Initial => string.IsNullOrEmpty(DisplayName) ? "?" : DisplayName[..1];

    public string AvatarPath => Profile.AvatarPath;

    public bool HasAvatar =>
        !string.IsNullOrEmpty(Profile.AvatarPath) && File.Exists(Profile.AvatarPath);

    public Visibility AvatarVisibility => HasAvatar ? Visibility.Visible : Visibility.Collapsed;

    public Visibility InitialVisibility => HasAvatar ? Visibility.Collapsed : Visibility.Visible;

    [ObservableProperty] private double _tileWidth = 92;
    [ObservableProperty] private double _tileHeight = 82;
    [ObservableProperty] private double _tileOpacity = 0.6;
    [ObservableProperty] private bool _isCenter;
    [ObservableProperty] private double _labelFontSize = 10;

    /// <summary>齿轮只出现在居中方块上。</summary>
    public Visibility GearVisibility => IsCenter ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>居中时首字更大。</summary>
    public double InitialFontSize => IsCenter ? 56 : 34;

    public void ApplyLayout(double width, double height, double opacity, bool isCenter)
    {
        TileWidth = width;
        TileHeight = height;
        TileOpacity = opacity;
        IsCenter = isCenter;
        LabelFontSize = isCenter ? 14 : 11;
        OnPropertyChanged(nameof(GearVisibility));
        OnPropertyChanged(nameof(InitialFontSize));
    }
}
