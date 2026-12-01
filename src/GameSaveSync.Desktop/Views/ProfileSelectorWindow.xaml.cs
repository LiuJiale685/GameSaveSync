// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using System;
using System.ComponentModel;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using GameSaveSync.Data.Profiles;
using GameSaveSync.Desktop.ViewModels;

namespace GameSaveSync.Desktop.Views;

/// <summary>
/// 启动时档案选择窗口（GameVault 风格轮播）：档案排成一行，居中者放大。
/// 鼠标滚轮 / ←→ 键 / 两侧箭头可切换；底部勾选框控制 3 秒自动进入。
/// </summary>
public partial class ProfileSelectorWindow : Window
{
    private const double TileMargin = 9;      // 每个方块左右各 9

    private static readonly TimeSpan TickInterval = TimeSpan.FromSeconds(1);

    private readonly ProfileSelectorViewModel _viewModel;
    private readonly DispatcherTimer _timer;

    public ProfileSelectorWindow(ProfileStore store, string recentProfileId)
    {
        InitializeComponent();
        _viewModel = new ProfileSelectorViewModel(store, recentProfileId);
        DataContext = _viewModel;

        _viewModel.ProfileChosen += OnProfileChosen;
        _viewModel.PropertyChanged += OnViewModelPropertyChanged;
        _viewModel.ScrollToSelectedRequested += ScrollToSelected;

        _timer = new DispatcherTimer { Interval = TickInterval };
        _timer.Tick += OnTimerTick;

        UpdateCountdownText();
        if (_viewModel.HasProfiles && _viewModel.AutoEnter)
            _timer.Start();

        CarouselViewport.SizeChanged += (_, _) => CenterSelected(animate: false);
        Loaded += (_, _) => CenterSelected(animate: false);
    }

    /// <summary>选中的档案 ID（对话框返回 true 时有效）。</summary>
    public string? SelectedProfileId => _viewModel.SelectedProfileId;

    /// <summary>
    /// 让居中档案的方块中心对准视口中心：整行用 TranslateTransform 平移。
    /// 档案顺序重复三份，首尾相连滚动时两侧始终有内容。
    /// </summary>
    private void CenterSelected(bool animate)
    {
        // 尺寸随轮播位置变化，等一帧完成布局后再算偏移，否则会定位到旧宽度
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() => CenterSelectedCore(animate)));
    }

    private void ScrollToSelected(bool animate) => CenterSelected(animate);

    private void CenterSelectedCore(bool animate)
    {
        if (!IsLoaded || CarouselViewport.ActualWidth <= 0)
            return;

        var index = _viewModel.SelectedIndex;
        var tiles = _viewModel.RenderTiles;
        if (index < 0 || index >= tiles.Count)
            return;

        // 选中方块中心相对整行左边缘的偏移（首块左外边距 9）
        var centerX = TileMargin;
        for (var i = 0; i < index; i++)
            centerX += tiles[i].TileWidth + (TileMargin * 2);
        centerX += tiles[index].TileWidth / 2;

        var viewport = CarouselViewport.ActualWidth;
        // 选中块中心始终对准视口中心；两侧副本填补首尾，循环滚动无断点
        var rowLeft = (viewport / 2) - centerX;

        if (animate)
        {
            var animation = new DoubleAnimation
            {
                To = rowLeft,
                Duration = TimeSpan.FromMilliseconds(220),
                EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut },
            };
            animation.Completed += (_, _) => NormalizeSelectionPosition();
            CarouselTranslate.BeginAnimation(
                System.Windows.Media.TranslateTransform.XProperty, animation);
        }
        else
        {
            CarouselTranslate.BeginAnimation(
                System.Windows.Media.TranslateTransform.XProperty, null);
            CarouselTranslate.X = rowLeft;
        }
    }

    /// <summary>
    /// 滚动动画结束后把选中索引搬回中间那份副本，保证两侧始终可继续滚动；
    /// 三份副本内容一致，跳位在外观上不可见。
    /// </summary>
    private void NormalizeSelectionPosition()
    {
        if (!_viewModel.NormalizeSelection())
            return;

        // 跳位会改变各方块的尺寸分配，按新索引重新贴合，避免出现位移跳动
        UpdateLayout();
        CenterSelectedCore(animate: false);
    }

    private void OnViewModelPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        // 展开编辑或新建用户后停止自动进入倒计时；关闭浮层后重新开始
        if (e.PropertyName is nameof(ProfileSelectorViewModel.IsEditing)
                or nameof(ProfileSelectorViewModel.IsCreating))
        {
            if (_viewModel.IsEditing || _viewModel.IsCreating)
            {
                StopCountdown();
            }
            else if (_viewModel.AutoEnter && _viewModel.HasProfiles)
            {
                _viewModel.CountdownSeconds = 3;
                UpdateCountdownText();
                _timer.Start();
            }
            return;
        }

        // 选中变化后刷新倒计时文案（含循环跳位）
        if (e.PropertyName == nameof(ProfileSelectorViewModel.SelectedTile))
        {
            UpdateCountdownText();
            return;
        }

        if (e.PropertyName == nameof(ProfileSelectorViewModel.AutoEnter))
        {
            if (!_viewModel.AutoEnter || !_viewModel.HasProfiles)
            {
                StopCountdown();
            }
            else
            {
                _viewModel.CountdownSeconds = 3;
                UpdateCountdownText();
                _timer.Start();
            }
        }
    }

    private void StopCountdown()
    {
        _timer.Stop();
        CountdownText.Text = string.Empty;
    }

    private void OnProfileChosen()
    {
        _timer.Stop();
        DialogResult = true;
    }

    private void OnTimerTick(object? sender, EventArgs e)
    {
        if (!_viewModel.HasProfiles || !_viewModel.AutoEnter
            || _viewModel.IsEditing || _viewModel.IsCreating)
        {
            _timer.Stop();
            return;
        }

        var done = _viewModel.TickCountdown();
        UpdateCountdownText();
        if (done)
        {
            _timer.Stop();
            _viewModel.EnterRecent();
        }
    }

    private void UpdateCountdownText()
    {
        CountdownText.Text = _viewModel.HasProfiles && _viewModel.AutoEnter
            ? $"{_viewModel.CountdownSeconds} 秒后自动进入「{_viewModel.SelectedTile?.DisplayName}」"
            : "请选择或新建一个用户";
    }

    // ---- 鼠标滚轮 / 键盘 / 箭头 ----

    private void Carousel_MouseWheel(object sender, MouseWheelEventArgs e)
    {
        ResetCountdown();
        _viewModel.MoveSelection(e.Delta > 0 ? -1 : 1);
        e.Handled = true;
    }

    private void Window_KeyDown(object sender, KeyEventArgs e)
    {
        if (_viewModel.IsEditing || _viewModel.IsCreating)
            return;

        switch (e.Key)
        {
            case Key.Left:
                ResetCountdown();
                _viewModel.MoveSelection(-1);
                e.Handled = true;
                break;
            case Key.Right:
                ResetCountdown();
                _viewModel.MoveSelection(1);
                e.Handled = true;
                break;
            case Key.Enter:
                _viewModel.EnterSelectedCommand.Execute(null);
                e.Handled = true;
                break;
            case Key.Escape:
                Close_Click(this, new RoutedEventArgs());
                e.Handled = true;
                break;
        }
    }

    /// <summary>用户主动切换后重置倒计时显示（勾选状态下继续计时）。</summary>
    private void ResetCountdown()
    {
        if (!_viewModel.AutoEnter)
            return;
        _viewModel.CountdownSeconds = 3;
        UpdateCountdownText();
    }

    private void Prev_Click(object sender, RoutedEventArgs e)
    {
        ResetCountdown();
        _viewModel.MoveSelection(-1);
    }

    private void Next_Click(object sender, RoutedEventArgs e)
    {
        ResetCountdown();
        _viewModel.MoveSelection(1);
    }

    private void Root_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.ButtonState == MouseButtonState.Pressed)
            DragMove();
    }

    private void Close_Click(object sender, RoutedEventArgs e)
    {
        _timer.Stop();
        DialogResult = false;
    }

    protected override void OnClosed(EventArgs e)
    {
        _timer.Stop();
        base.OnClosed(e);
    }
}
