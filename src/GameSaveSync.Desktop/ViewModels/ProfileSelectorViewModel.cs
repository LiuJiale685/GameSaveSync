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

    /// <summary>选中变化后请求窗口把该方块滚动到可视区中央。</summary>
    public event Action? ScrollToSelectedRequested;

    /// <summary>被选中的档案 ID（窗口关闭后由 App 读取）。</summary>
    public string? SelectedProfileId { get; private set; }

    /// <summary>全部档案方块（最近使用的初始居中）。</summary>
    public ObservableCollection<ProfileTile> Tiles { get; } = new();

    [ObservableProperty]
    private ProfileTile? _selectedTile;

    /// <summary>底部勾选框：未操作时是否 3 秒后自动进入上次使用的档案（状态持久化到 profiles.json）。</summary>
    [ObservableProperty]
    private bool _autoEnter;

    [ObservableProperty]
    private int _countdownSeconds = 3;

    public bool HasProfiles => Tiles.Any(t => !t.IsCreate);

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
        // 恢复上次的勾选状态（直接写字段，避免初始化时又回写一次文件）
        _autoEnter = file?.AutoEnter ?? false;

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
            Tiles.Add(new ProfileTile(profile));

        // 行尾始终是“新建用户”加号，与档案一同参与轮播缩放与居中
        Tiles.Add(ProfileTile.CreatePlaceholder());

        SelectedTile = Tiles.FirstOrDefault(t => recent is not null
                && t.Profile is not null
                && string.Equals(t.Profile.ProfileId, recent.ProfileId,
                    StringComparison.OrdinalIgnoreCase))
            ?? Tiles.FirstOrDefault();
        ApplyLayout();
    }

    partial void OnAutoEnterChanged(bool value)
    {
        // 勾选状态写入 profiles.json，下次启动沿用
        try
        {
            _store.SetAutoEnter(value);
        }
        catch (Exception ex) when (ex is IOException or InvalidOperationException)
        {
            // 仅为界面偏好，写入失败不影响使用
        }
    }

    partial void OnSelectedTileChanged(ProfileTile? value)
    {
        ApplyLayout();
        ScrollToSelectedRequested?.Invoke();
    }

    /// <summary>按与居中方块的距离设置每个方块的大小与透明度。</summary>
    private void ApplyLayout()
    {
        for (var i = 0; i < Tiles.Count; i++)
        {
            var distance = SelectedTile is null ? int.MaxValue : Math.Abs(i - Tiles.IndexOf(SelectedTile));
            var (width, height, opacity) = distance switch
            {
                0 => (CenterWidth, CenterHeight, 1.0),
                1 => (NearWidth, NearHeight, 0.85),
                _ => (FarWidth, FarHeight, 0.6),
            };
            Tiles[i].ApplyLayout(width, height, opacity, distance == 0);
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

    /// <summary>左右移动居中方块（鼠标滚轮 / ←→ 键）。</summary>
    public void MoveSelection(int delta)
    {
        if (Tiles.Count == 0)
            return;
        var index = SelectedTile is null ? 0 : Tiles.IndexOf(SelectedTile);
        var target = Math.Clamp(index + delta, 0, Tiles.Count - 1);
        if (target == index)
            return;
        SelectedTile = Tiles[target];
        CountdownSeconds = 3;
    }

    [RelayCommand]
    private void SelectNext() => MoveSelection(1);

    [RelayCommand]
    private void SelectPrevious() => MoveSelection(-1);

    /// <summary>点击方块：未居中则先居中；已居中则进入（加号则打开新建浮层）。</summary>
    [RelayCommand]
    private void ClickTile(ProfileTile? tile)
    {
        if (tile is null)
            return;
        if (!ReferenceEquals(tile, SelectedTile))
        {
            SelectedTile = tile;
            CountdownSeconds = 3;
            return;
        }
        if (tile.IsCreate)
        {
            BeginCreate();
            return;
        }
        Enter(tile.Profile!);
    }

    /// <summary>键盘回车：进入当前居中的档案。</summary>
    [RelayCommand]
    private void EnterSelected()
    {
        if (SelectedTile?.Profile is not null)
            Enter(SelectedTile.Profile);
    }

    /// <summary>自动进入（倒计时结束）。</summary>
    public void EnterRecent()
    {
        if (SelectedTile?.Profile is not null)
            Enter(SelectedTile.Profile);
    }

    // ---- 编辑（头像/用户名） ----

    [RelayCommand]
    private void BeginEdit(ProfileTile? tile)
    {
        if (tile?.Profile is null)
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

    private void RefreshTile(string profileId)
    {
        var index = Tiles.ToList().FindIndex(t =>
            t.Profile is not null
            && string.Equals(t.Profile.ProfileId, profileId, StringComparison.OrdinalIgnoreCase));
        var updated = _store.Current?.Find(profileId);
        if (index < 0 || updated is null)
            return;

        var wasSelected = ReferenceEquals(Tiles[index], SelectedTile);
        var replacement = new ProfileTile(updated);
        Tiles[index] = replacement;
        if (wasSelected)
            SelectedTile = replacement;
        else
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

    private ProfileTile() { }

    /// <summary>行尾的“新建用户”加号方块，与档案一起参与轮播缩放。</summary>
    public static ProfileTile CreatePlaceholder() => new();

    public ProfileRecord? Profile { get; }

    /// <summary>true 表示这是“新建用户”加号方块而非档案。</summary>
    public bool IsCreate => Profile is null;

    public string DisplayName => Profile?.DisplayName ?? string.Empty;

    public string Initial => string.IsNullOrEmpty(DisplayName) ? "?" : DisplayName[..1];

    public string AvatarPath => Profile?.AvatarPath ?? string.Empty;

    public bool HasAvatar =>
        Profile is not null && !string.IsNullOrEmpty(Profile.AvatarPath) && File.Exists(Profile.AvatarPath);

    public Visibility AvatarVisibility => HasAvatar ? Visibility.Visible : Visibility.Collapsed;

    public Visibility InitialVisibility =>
        !IsCreate && !HasAvatar ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>加号只在“新建用户”方块上显示。</summary>
    public Visibility PlusVisibility => IsCreate ? Visibility.Visible : Visibility.Collapsed;

    [ObservableProperty] private double _tileWidth = 92;
    [ObservableProperty] private double _tileHeight = 82;
    [ObservableProperty] private double _tileOpacity = 0.6;
    [ObservableProperty] private bool _isCenter;
    [ObservableProperty] private double _labelFontSize = 10;

    /// <summary>齿轮只出现在居中的档案方块上（加号方块没有）。</summary>
    public Visibility GearVisibility => IsCenter && !IsCreate ? Visibility.Visible : Visibility.Collapsed;

    /// <summary>居中时首字更大。</summary>
    public double InitialFontSize => IsCenter ? 56 : 34;

    /// <summary>加号随轮播位置缩放。</summary>
    public double PlusFontSize => IsCenter ? 52 : IsNear ? 34 : 24;

    /// <summary>是否为相邻方块（用于加号字号分级）。</summary>
    public bool IsNear { get; private set; }

    public void ApplyLayout(double width, double height, double opacity, bool isCenter)
    {
        TileWidth = width;
        TileHeight = height;
        TileOpacity = opacity;
        IsCenter = isCenter;
        IsNear = width > 100 && !isCenter;
        LabelFontSize = isCenter ? 14 : 11;
        OnPropertyChanged(nameof(GearVisibility));
        OnPropertyChanged(nameof(InitialFontSize));
        OnPropertyChanged(nameof(PlusFontSize));
    }
}
