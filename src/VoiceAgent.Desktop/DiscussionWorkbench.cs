using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

internal sealed partial class DiscussionWindow
{
    private readonly Button _foldDiscussions = new() { Content = "‹" };
    private readonly Button _expandDiscussions = new() { Content = "›", IsVisible = false };
    private readonly Button _foldExplorer = new() { Content = "›" };
    private readonly Button _expandExplorer = new() { Content = "Files", IsVisible = false };
    private readonly Button _lightTheme = new() { Content = "Light" };
    private readonly Button _darkTheme = new() { Content = "Dark" };
    private readonly Button _workbenchSettings = new() { Content = "Settings" };
    private readonly Button _workbenchSetup = new() { Content = "Get started" };
    private Action<Control>? _showAudioTools;
    private WorkspaceExplorer? _explorer;
    private Grid? _workbenchShell;
    private Grid? _conversation;
    private Grid? _previewHost;
    private FilePreview? _workbenchPreview;
    private IInputElement? _previewTrigger;
    private double _previewFraction = .68;
    private bool _previewMaximized;
    private bool _explorerVisible = true;
    private string? _previewPath;
    private Button? _previousChange;
    private Button? _nextChange;
    private StackPanel? _workbenchActivity;
    private string? _activityFingerprint;

    internal string? ExplorerSettingsDirectory { get; set; }
    internal Action<Control>? ShowAudioTools { set => _showAudioTools = value; }
    internal event Action? WorkbenchSettingsRequested;
    internal event Action? WorkbenchSetupRequested;

    private Control BuildWorkbench()
    {
        TrayvoraTheme.StyleControls(_foldDiscussions, _expandDiscussions, _foldExplorer, _expandExplorer,
            _lightTheme, _darkTheme, _workbenchSettings, _workbenchSetup);
        foreach (var (button, name) in new[]
        {
            (_foldDiscussions, "Collapse discussions"), (_expandDiscussions, "Expand discussions"),
            (_foldExplorer, "Collapse file explorer"), (_expandExplorer, "Expand file explorer"),
        })
        {
            TrayvoraTheme.Ghost(button);
            Avalonia.Automation.AutomationProperties.SetName(button, name);
            ToolTip.SetTip(button, name);
        }
        _workbenchSettings.Click += (_, _) => WorkbenchSettingsRequested?.Invoke();
        _workbenchSetup.Click += (_, _) => WorkbenchSetupRequested?.Invoke();
        _lightTheme.Click += (_, _) => SetWorkbenchTheme(true);
        _darkTheme.Click += (_, _) => SetWorkbenchTheme(false);
        RefreshThemeButtons();

        _explorer = new WorkspaceExplorer(OpenExplorerFile, ExplorerSettingsDirectory);
        _explorer.ChangedFilesUpdated += RefreshChangeNavigation;

        var timeline = new Grid { Children = { _scroll, _jump } };
        var runActions = TrayvoraTheme.Row(_queuePause, _pause);
        runActions.Margin = new Thickness(12, 0);
        Grid.SetRow(runActions, 1);
        var body = new Grid { RowDefinitions = new RowDefinitions("*,Auto"), Children = { timeline, runActions } };
        var composer = BuildComposer();
        var chat = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), ClipToBounds = true };
        Grid.SetRow(body, 1);
        Grid.SetRow(composer, 2);
        chat.Children.AddRange([BuildHeader(), body, composer]);
        _conversation = chat;

        var sidebar = BuildSidebar();
        var collapsedSidebar = new Border { Background = TrayvoraTheme.Sidebar, Child = new StackPanel { Children = { _expandDiscussions } } };
        var left = new Grid { Children = { sidebar, collapsedSidebar } };
        collapsedSidebar.IsVisible = false;
        var explorerTab = TrayvoraTheme.Chip("Explorer");
        var activityTab = TrayvoraTheme.Chip("Activity");
        var activity = new StackPanel { Spacing = 8, Margin = new Thickness(10) };
        _workbenchActivity = activity;
        var activityScroll = new ScrollViewer { Content = activity, IsVisible = false };
        var inspectorContent = new Grid { Children = { _explorer, activityScroll } };
        var explorerHeader = new DockPanel { Children = { _foldExplorer, TrayvoraTheme.Row(explorerTab, activityTab) } };
        DockPanel.SetDock(_foldExplorer, Dock.Right);
        var explorerBody = new Grid { RowDefinitions = new RowDefinitions("Auto,*"), Children = { explorerHeader, inspectorContent } };
        Grid.SetRow(inspectorContent, 1);
        void ShowActivity(bool show)
        {
            _explorer.IsVisible = !show;
            activityScroll.IsVisible = show;
            TrayvoraTheme.SetSelected(explorerTab, !show);
            TrayvoraTheme.SetSelected(activityTab, show);
            if (show) UpdateWorkbenchActivity();
        }
        explorerTab.Click += (_, _) => ShowActivity(false);
        activityTab.Click += (_, _) => ShowActivity(true);
        ShowActivity(false);
        var right = new Border
        {
            Background = TrayvoraTheme.Surface, BorderBrush = TrayvoraTheme.Border,
            BorderThickness = new Thickness(1, 0, 0, 0), Child = new Grid
            {
                Children = { explorerBody, new StackPanel { Children = { _expandExplorer } } },
            },
        };
        var shell = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), Background = TrayvoraTheme.Background };
        _workbenchShell = shell;
        chat.SizeChanged += (_, _) => LayoutPreview();
        Grid.SetColumn(chat, 1);
        Grid.SetColumn(right, 2);
        shell.Children.AddRange([left, chat, right]);

        void ToggleDiscussions(bool visible)
        {
            sidebar.IsVisible = visible;
            collapsedSidebar.IsVisible = !visible;
            (visible ? _foldDiscussions : _expandDiscussions).Focus();
        }
        void ToggleExplorer(bool visible)
        {
            _explorerVisible = visible;
            explorerBody.IsVisible = visible;
            _expandExplorer.IsVisible = !visible;
            right.Width = visible ? Math.Clamp(Bounds.Width * .23, 235, 340) : double.NaN;
            SyncExplorerActivity();
        }
        _foldDiscussions.Click += (_, _) => ToggleDiscussions(false);
        _expandDiscussions.Click += (_, _) => ToggleDiscussions(true);
        _foldExplorer.Click += (_, _) => { ToggleExplorer(false); _expandExplorer.Focus(); };
        _expandExplorer.Click += (_, _) => { ToggleExplorer(true); _foldExplorer.Focus(); };
        ToggleExplorer(true);
        PropertyChanged += (_, args) =>
        {
            if (args.Property == IsVisibleProperty) SyncExplorerActivity();
        };
        var wasNarrow = false;
        SizeChanged += (_, _) =>
        {
            var narrow = Bounds.Width < 940;
            if (narrow && !wasNarrow) ToggleExplorer(false);
            if (explorerBody.IsVisible) right.Width = Math.Clamp(Bounds.Width * .23, 235, 340);
            wasNarrow = narrow;
            LayoutPreview();
        };
        AddHandler(KeyDownEvent, (_, args) =>
        {
            if (args.Key != Key.Escape || _workbenchPreview is null) return;
            CloseWorkbenchPreview();
            args.Handled = true;
        }, RoutingStrategies.Tunnel);
        return shell;
    }

    private void SetWorkbenchTheme(bool light)
    {
        try { TrayvoraTheme.Select(light); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            _status.Text = "The theme was applied for this run. Trayvora could not save the preference.";
        }
        RefreshThemeButtons();
    }

    private void RefreshThemeButtons()
    {
        TrayvoraTheme.SetSelected(_lightTheme, TrayvoraTheme.IsLight);
        TrayvoraTheme.SetSelected(_darkTheme, !TrayvoraTheme.IsLight);
    }

    private void UpdateExplorerWorkspace()
    {
        _explorer?.SetWorkspaces(_room is { } room
            ? [WorkspaceFor(room, DiscussionMember.Codex), WorkspaceFor(room, DiscussionMember.Claude)] : []);
        UpdateWorkbenchActivity();
    }

    private void UpdateWorkbenchActivity()
    {
        if (_workbenchActivity is not { IsEffectivelyVisible: true } activity) return;
        var live = _live.Select(entry => (Label: DisplayName(entry.Key) + " · Running", Log: entry.Value.Stream.WorkLog ?? "Working…"));
        var saved = _room?.Messages.Where(message => message.WorkLog is { Length: > 0 })
            .TakeLast(12).Reverse().Select(message => (Label: DisplayName(message.Sender) + " · " + When(message.Time), Log: message.WorkLog!)) ?? [];
        var entries = live.Concat(saved).ToArray();
        var fingerprint = string.Join("\n", entries.Select(entry => entry.Label + "\n" + entry.Log));
        if (fingerprint == _activityFingerprint) return;
        _activityFingerprint = fingerprint;
        activity.Children.Clear();
        if (entries.Length == 0) activity.Children.Add(TrayvoraTheme.Hint("Tool activity for this discussion will appear here."));
        foreach (var entry in entries)
            activity.Children.Add(new Expander
            {
                Header = entry.Label, Content = new SelectableTextBlock { Text = entry.Log, TextWrapping = TextWrapping.Wrap },
                IsExpanded = entry.Label.EndsWith("Running", StringComparison.Ordinal),
            });
    }

    internal void DisposeWorkbench()
    {
        CloseWorkbenchPreview(restoreFocus: false);
        _explorer?.Dispose();
    }

    private void InsertFileReview(DiscussionRoom? room, DiscussionTarget target, string quote)
    {
        if (room is not null && !_items.Contains(room)) return;
        if (room is not null && !ReferenceEquals(room, _room)) Open(room);
        CloseCommandMode();
        SelectReplyRoute(target);
        PromptTemplates.InsertInto(_editor, quote);
        _editor.Focus();
    }

    internal void OpenExplorerFile(string path, string workspace)
    {
        var room = _room;
        ShowWorkbenchPreview(path, workspace, room is null ? null : AttachmentsFolder(room),
            (target, quote) => InsertFileReview(room, target, quote), literalPath: true);
    }

    private void ShowWorkbenchPreview(string reference, string? workspace, string? attachments,
        Action<DiscussionTarget, string> reply, bool literalPath = false)
    {
        if (_conversation is null || _workbenchShell is null)
        {
            PreviewFile?.Invoke(reference, workspace, attachments, reply);
            return;
        }
        var originalFocus = _previewTrigger ?? TopLevel.GetTopLevel(this)?.FocusManager?.GetFocusedElement();
        var stayMaximized = _previewMaximized;
        CloseWorkbenchPreview(restoreFocus: false);
        _previewTrigger = originalFocus;
        _previewMaximized = stayMaximized;
        _previewPath = literalPath ? reference : null;
        var preview = new FilePreview(reference, workspace, attachments, (target, quote) =>
        {
            CloseWorkbenchPreview(restoreFocus: false);
            reply(target, quote);
        }, literalPath);
        preview.CloseRequested += () => { if (ReferenceEquals(preview, _workbenchPreview)) CloseWorkbenchPreview(); };
        _workbenchPreview = preview;

        var maximize = new Button { Content = _previewMaximized ? "Restore" : "Maximize" };
        var previous = new Button { Content = "‹ Prev change" };
        var next = new Button { Content = "Next change ›" };
        _previousChange = previous;
        _nextChange = next;
        previous.Click += (_, _) => OpenChange(-1);
        next.Click += (_, _) => OpenChange(1);
        TrayvoraTheme.StyleControls(maximize, previous, next);
        Avalonia.Automation.AutomationProperties.SetName(maximize, (string)maximize.Content);
        maximize.Click += (_, _) =>
        {
            _previewMaximized = !_previewMaximized;
            maximize.Content = _previewMaximized ? "Restore" : "Maximize";
            Avalonia.Automation.AutomationProperties.SetName(maximize, (string)maximize.Content);
            PlacePreview();
            maximize.Focus();
        };
        var handle = new Thumb
        {
            Width = 8, Background = TrayvoraTheme.Accent, Focusable = true,
            Cursor = new Cursor(StandardCursorType.SizeWestEast),
        };
        Avalonia.Automation.AutomationProperties.SetName(handle, "Resize file preview");
        ToolTip.SetTip(handle, "Drag to resize, or use Left and Right arrow keys");
        handle.DragDelta += (_, args) => ResizePreview(-args.Vector.X);
        handle.KeyDown += (_, args) =>
        {
            if (args.Key is not (Key.Left or Key.Right)) return;
            args.Handled = true;
            ResizePreview(args.Key == Key.Left ? 40 : -40);
        };
        var content = new Grid { RowDefinitions = new RowDefinitions("Auto,*"), Background = TrayvoraTheme.Surface };
        Grid.SetRow(preview, 1);
        content.Children.AddRange([new Border
        {
            BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 0, 0, 1),
            Padding = new Thickness(8, 4), Child = TrayvoraTheme.Row(previous, next, maximize),
        }, preview]);
        _previewHost = new Grid { ColumnDefinitions = new ColumnDefinitions("8,*"), ClipToBounds = true, Children = { handle, content } };
        Grid.SetColumn(content, 1);
        PlacePreview();
        SyncExplorerActivity();
        RefreshChangeNavigation();
        preview.Focus();
    }

    private void RefreshChangeNavigation()
    {
        if (_previousChange is null || _nextChange is null) return;
        _previousChange.IsEnabled = _nextChange.IsEnabled = _explorer?.ChangedFiles.Count > 0;
    }

    private void OpenChange(int direction)
    {
        if (_explorer?.ChangedFiles is not { Count: > 0 } changes) return;
        var current = -1;
        for (var index = 0; index < changes.Count; index++)
            if (string.Equals(changes[index].Path, _previewPath, StringComparison.OrdinalIgnoreCase)) { current = index; break; }
        var next = current < 0 ? (direction > 0 ? 0 : changes.Count - 1) : (current + direction + changes.Count) % changes.Count;
        OpenExplorerFile(changes[next].Path, changes[next].Workspace);
    }

    private void ResizePreview(double delta)
    {
        if (_previewHost is null || _conversation is null || _conversation.Bounds.Width <= 0) return;
        _previewFraction = Math.Clamp((_previewHost.Bounds.Width + delta) / _conversation.Bounds.Width, .2, 1);
        LayoutPreview();
    }

    private void PlacePreview()
    {
        if (_previewHost is not { } host || _workbenchShell is null || _conversation is null) return;
        if (host.Parent is Grid old) old.Children.Remove(host);
        host.ColumnDefinitions[0].Width = new GridLength(_previewMaximized ? 0 : 8);
        host.Children[0].IsVisible = !_previewMaximized;
        Grid.SetColumnSpan(host, _previewMaximized ? 3 : 1);
        Grid.SetRow(host, _previewMaximized ? 0 : 1);
        Grid.SetRowSpan(host, _previewMaximized ? 1 : 2);
        (_previewMaximized ? _workbenchShell : _conversation).Children.Add(host);
        LayoutPreview();
    }

    private void LayoutPreview()
    {
        if (_previewHost is not { } host || _conversation is null) return;
        host.HorizontalAlignment = _previewMaximized ? HorizontalAlignment.Stretch : HorizontalAlignment.Right;
        var available = _conversation.Bounds.Width;
        host.Width = _previewMaximized || available <= 0 ? double.NaN
            : Math.Clamp(available * _previewFraction, Math.Min(310, available), available);
    }

    private void CloseWorkbenchPreview(bool restoreFocus = true)
    {
        if (_previewHost?.Parent is Grid parent) parent.Children.Remove(_previewHost);
        _workbenchPreview?.Dispose();
        _workbenchPreview = null;
        _previewHost = null;
        _previewMaximized = false;
        _previewPath = null;
        _previousChange = _nextChange = null;
        SyncExplorerActivity();
        if (restoreFocus && _previewTrigger?.Focus() != true) _editor.Focus();
        _previewTrigger = null;
    }

    private void SyncExplorerActivity() =>
        _explorer?.SetActive(IsVisible && (_explorerVisible || _workbenchPreview is not null));
}
