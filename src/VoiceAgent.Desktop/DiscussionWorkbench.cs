using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Controls.Presenters;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;

namespace VoiceAgent.Desktop;

internal sealed partial class DiscussionWindow
{
    private readonly Button _foldDiscussions = new() { Content = "‹" };
    private readonly Button _expandDiscussions = new()
    {
        Content = "›", Width = 36, FontSize = 22,
        HorizontalAlignment = HorizontalAlignment.Center, Padding = new Thickness(0),
    };
    private readonly Button _foldExplorer = new() { Content = "›" };
    private readonly Button _expandExplorer = new() { Content = "‹ Files", Padding = new Thickness(9, 6) };
    private readonly Button _lightTheme = new() { Content = "Light" };
    private readonly Button _darkTheme = new() { Content = "Dark" };
    private readonly Button _workbenchSettings = new() { Content = "Settings" };
    private readonly Button _workbenchSetup = new() { Content = "Get started" };
    private readonly Button _codexBinding = new() { Content = "Codex" };
    private readonly Button _claudeBinding = new() { Content = "Claude" };
    private readonly Button _sessionOptions = new() { Content = "Session options" };
    private readonly TextBlock _workspaceCaption = new() { TextTrimming = TextTrimming.CharacterEllipsis, FontSize = 12, Foreground = TrayvoraTheme.Muted };
    private readonly TextBlock _workspaceFooter = new() { TextTrimming = TextTrimming.CharacterEllipsis, FontSize = 11, Foreground = TrayvoraTheme.Muted };
    private readonly TextBlock _timelineDate = new() { Classes = { "code" }, Foreground = TrayvoraTheme.Muted, FontSize = 11 };
    private readonly Grid _dateRow = new() { ColumnDefinitions = new ColumnDefinitions("Auto,*"), ColumnSpacing = 10, Margin = new Thickness(23, 12, 23, 2), IsVisible = false };
    private Control? _codexBindingEditor;
    private Control? _claudeBindingEditor;
    private Control? _sessionOptionsEditor;
    private static IBrush Rail => TrayvoraTheme.RoleBrush("workspace-rail");
    private static IBrush RailText => TrayvoraTheme.RoleBrush("rail-text");
    private static IBrush RailMuted => TrayvoraTheme.RoleBrush("rail-muted");
    private static IBrush RailSelected => TrayvoraTheme.RoleBrush("rail-selected");
    private static IBrush RailAccent => TrayvoraTheme.RoleBrush("rail-accent");

    private static void WithWorkbenchIcon(ContentControl control, string glyph, IBrush? color = null)
    {
        control.ContentTemplate = new Avalonia.Controls.Templates.FuncDataTemplate<string>((label, _) => new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 7,
            Children =
            {
                new TextBlock { Text = glyph, FontFamily = IconFont, FontSize = 13, Foreground = color ?? TrayvoraTheme.Text, VerticalAlignment = VerticalAlignment.Center },
                new TextBlock { Text = label, VerticalAlignment = VerticalAlignment.Center },
            },
        });
    }

    private static void RailButton(Button button, bool primary = false)
    {
        button.Classes.Clear();
        button.Classes.Add(primary ? "workbench-rail-primary" : "workbench-rail");
        button.HorizontalAlignment = HorizontalAlignment.Stretch;
    }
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

    private void AddWorkbenchThemeStyles()
    {
        Styles.Add(new Style(s => s.OfType<Border>().Class("discussion-sidebar"))
        {
            Setters = { new Setter(WidthProperty, 206.0), new Setter(Border.PaddingProperty, new Thickness(12, 20, 12, 15)) },
        });
        Styles.Add(new Style(s => s.OfType<Border>().Class("discussion-header"))
        {
            Setters = { new Setter(Border.PaddingProperty, new Thickness(15, 7, 15, 9)) },
        });
        Styles.Add(new Style(s => s.OfType<StackPanel>().Class("discussion-sidebar-top"))
        {
            Setters = { new Setter(StackPanel.SpacingProperty, 12.0) },
        });
        Styles.Add(new Style(s => s.OfType<Border>().Class("discussion-composer"))
        {
            Setters = { new Setter(Border.CornerRadiusProperty, new CornerRadius(12)) },
        });

        Selector Night(Selector? s) => s.OfType<Grid>().Class("night").Descendant();
        Styles.Add(new Style(s => Night(s).OfType<Border>().Class("discussion-sidebar"))
        {
            Setters =
            {
                new Setter(WidthProperty, 250.0),
                new Setter(Border.PaddingProperty, new Thickness(14, 16, 14, 13)),
                new Setter(Border.BorderThicknessProperty, new Thickness(0, 0, 1, 0)),
            },
        });
        Styles.Add(new Style(s => Night(s).OfType<StackPanel>().Class("discussion-sidebar-top"))
        {
            Setters = { new Setter(StackPanel.SpacingProperty, 12.0) },
        });
        Styles.Add(new Style(s => Night(s).OfType<Border>().Class("discussion-header"))
        {
            Setters = { new Setter(Border.PaddingProperty, new Thickness(19, 10, 16, 10)) },
        });
        Styles.Add(new Style(s => Night(s).OfType<Border>().Class("discussion-composer"))
        {
            Setters = { new Setter(Border.CornerRadiusProperty, new CornerRadius(15)) },
        });
        Styles.Add(new Style(s => Night(s).OfType<Button>().Class("workbench-rail"))
        {
            Setters = { new Setter(Button.PaddingProperty, new Thickness(9, 5)), new Setter(Button.CornerRadiusProperty, new CornerRadius(8)) },
        });
        Styles.Add(new Style(s => Night(s).OfType<Button>().Class("workbench-rail-primary"))
        {
            Setters =
            {
                new Setter(Button.BackgroundProperty, TrayvoraTheme.PrimaryFill), new Setter(Button.ForegroundProperty, TrayvoraTheme.OnPrimary),
                new Setter(Button.BorderBrushProperty, TrayvoraTheme.WorkspaceOutline),
                new Setter(Button.BorderThicknessProperty, new Thickness(1)), new Setter(Button.MinHeightProperty, 39d),
                new Setter(Button.PaddingProperty, new Thickness(14, 8)), new Setter(Button.CornerRadiusProperty, new CornerRadius(10)),
            },
        });
        Styles.Add(new Style(s => Night(s).OfType<Button>().Class("workbench-setup"))
        {
            Setters =
            {
                new Setter(Button.BackgroundProperty, TrayvoraTheme.PanelFill),
                new Setter(Button.BorderBrushProperty, TrayvoraTheme.WorkspaceOutline),
                new Setter(Button.BorderThicknessProperty, new Thickness(1)),
                new Setter(Button.MinHeightProperty, 37d),
            },
        });
        Styles.Add(new Style(s => Night(s).OfType<Button>().Class("workbench-rail").Class(":pointerover")
            .Not(s => s.Class("selected")).Template().OfType<ContentPresenter>())
        {
            Setters = { new Setter(ContentPresenter.BackgroundProperty, TrayvoraTheme.Hover) },
        });
    }

    private Control BuildWorkbench()
    {
        Styles.Add(new Style(selector => selector.OfType<Button>().Class("workbench-rail"))
        {
            Setters =
            {
                new Setter(Button.BackgroundProperty, Brushes.Transparent), new Setter(Button.ForegroundProperty, RailText),
                new Setter(Button.BorderThicknessProperty, new Thickness(0)), new Setter(Button.CornerRadiusProperty, new CornerRadius(7)),
                new Setter(Button.PaddingProperty, new Thickness(9, 6)), new Setter(Button.HorizontalContentAlignmentProperty, HorizontalAlignment.Left),
            },
        });
        Styles.Add(new Style(selector => selector.OfType<Button>().Class("workbench-rail-primary"))
        {
            Setters =
            {
                new Setter(Button.BackgroundProperty, RailAccent), new Setter(Button.ForegroundProperty, Rail),
                new Setter(Button.BorderThicknessProperty, new Thickness(0)), new Setter(Button.CornerRadiusProperty, new CornerRadius(7)),
                new Setter(Button.PaddingProperty, new Thickness(12, 9)), new Setter(Button.FontWeightProperty, FontWeight.SemiBold),
                new Setter(Button.HorizontalContentAlignmentProperty, HorizontalAlignment.Left),
            },
        });
        foreach (var state in new[] { ":pointerover", "selected" })
        {
            Styles.Add(new Style(selector => selector.OfType<Button>().Class("workbench-rail").Class(state)
                .Template().OfType<ContentPresenter>())
            {
                Setters = { new Setter(ContentPresenter.BackgroundProperty, RailSelected), new Setter(ContentPresenter.ForegroundProperty, RailText) },
            });
        }
        Styles.Add(new Style(selector => selector.OfType<ToggleButton>().Class("workbench-mode")
            .Template().OfType<ContentPresenter>())
        {
            Setters =
            {
                new Setter(ContentPresenter.BackgroundProperty, Brushes.Transparent),
                new Setter(ContentPresenter.ForegroundProperty, TrayvoraTheme.Muted),
                new Setter(ContentPresenter.BorderThicknessProperty, new Thickness(0)),
            },
        });
        Styles.Add(new Style(selector => selector.OfType<ToggleButton>().Class("workbench-mode").Class(":checked")
            .Template().OfType<ContentPresenter>())
        {
            Setters =
            {
                new Setter(ContentPresenter.BackgroundProperty, TrayvoraTheme.SelectedFill),
                new Setter(ContentPresenter.BorderBrushProperty, TrayvoraTheme.Accent),
                new Setter(ContentPresenter.BorderThicknessProperty, new Thickness(1)),
                new Setter(ContentPresenter.ForegroundProperty, TrayvoraTheme.Text),
            },
        });
        TrayvoraTheme.StyleControls(_foldDiscussions, _expandDiscussions, _foldExplorer, _expandExplorer,
            _lightTheme, _darkTheme, _workbenchSettings, _workbenchSetup);
        RailButton(_foldDiscussions);
        TrayvoraTheme.Ghost(_foldExplorer);
        foreach (var restore in new[] { _expandDiscussions, _expandExplorer })
        {
            restore.Background = TrayvoraTheme.SelectedFill;
            restore.BorderBrush = TrayvoraTheme.WorkspaceOutline;
        }
        RailButton(_workbenchSettings);
        RailButton(_workbenchSetup);
        RailButton(_newRoom, primary: true);
        _workbenchSetup.Classes.Add("workbench-setup");
        WithWorkbenchIcon(_workbenchSettings, TrayvoraTheme.IconSettings);
        WithWorkbenchIcon(_workbenchSetup, TrayvoraTheme.IconSpark);
        WithWorkbenchIcon(_lightTheme, "\uE706");
        WithWorkbenchIcon(_darkTheme, "\uE708");
        foreach (var (button, name) in new[]
        {
            (_foldDiscussions, "Collapse discussions"), (_expandDiscussions, "Expand discussions"),
            (_foldExplorer, "Collapse file explorer"), (_expandExplorer, "Expand file explorer"),
        })
        {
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

        var canvasGlow = new DiscussionBackdrop { IsHitTestVisible = false };
        var timeline = new Grid { ClipToBounds = true, Children = { canvasGlow, _scroll, _jump } };
        var runActions = TrayvoraTheme.Row(_queuePause, _pause);
        runActions.Margin = new Thickness(12, 0);
        Grid.SetRow(runActions, 1);
        var dateRule = new Border { Height = 1, VerticalAlignment = VerticalAlignment.Center, Background = TrayvoraTheme.Border };
        Grid.SetColumn(dateRule, 1);
        _dateRow.Children.AddRange([_timelineDate, dateRule]);
        Grid.SetRow(timeline, 1);
        Grid.SetRow(runActions, 2);
        var heading = new StackPanel { Children = { _dateRow, _contextBar } };
        var body = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), Children = { heading, timeline, runActions } };
        var composer = BuildComposer();
        var chat = new Grid { RowDefinitions = new RowDefinitions("*,Auto"), ClipToBounds = true };
        Grid.SetRow(composer, 1);
        chat.Children.AddRange([body, composer]);
        _conversation = chat;

        var sidebar = BuildSidebar();
        var collapsedSidebar = new Border
        {
            Background = TrayvoraTheme.RailFill, Width = 46, Padding = new Thickness(5, 12),
            Child = new StackPanel { Spacing = 8, Children = { WorkbenchMark(), _expandDiscussions } },
        };
        var left = new Grid { Children = { sidebar, collapsedSidebar } };
        collapsedSidebar.IsVisible = false;
        var explorerTab = TrayvoraTheme.Chip("Explorer");
        var activityTab = TrayvoraTheme.Chip("Activity");
        WithWorkbenchIcon(explorerTab, "\uE81E", TrayvoraTheme.CodexColor);
        WithWorkbenchIcon(activityTab, "\uE9D9", TrayvoraTheme.Muted);
        var activity = new StackPanel { Spacing = 8, Margin = new Thickness(10) };
        _workbenchActivity = activity;
        var activityScroll = new ScrollViewer { Content = activity, IsVisible = false };
        var inspectorContent = new Grid { Children = { _explorer, activityScroll } };
        var explorerHeader = new DockPanel { Margin = new Thickness(12, 11, 8, 5), Children = { _foldExplorer, TrayvoraTheme.Row(explorerTab, activityTab) } };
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
        var collapsedExplorer = new Border
        {
            IsVisible = false, VerticalAlignment = VerticalAlignment.Top,
            Padding = new Thickness(6, 11, 6, 0), Child = _expandExplorer,
        };
        var right = new Border
        {
            Background = TrayvoraTheme.PanelFill, BorderBrush = TrayvoraTheme.Border,
            BorderThickness = new Thickness(1, 0, 0, 0),
            Child = new Grid { Children = { explorerBody, collapsedExplorer } },
        };
        var shell = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), RowDefinitions = new RowDefinitions("Auto,*,Auto"),
            Background = TrayvoraTheme.WindowFill,
        };
        var header = BuildHeader();
        var footer = new Border
        {
            Background = TrayvoraTheme.Surface, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 1, 0, 0),
            Padding = new Thickness(14, 4), Child = _workspaceFooter,
        };
        AddWorkbenchThemeStyles();
        void RefreshWorkbenchTheme() => shell.Classes.Set("night", !TrayvoraTheme.IsLight);
        RefreshWorkbenchTheme();
        ActualThemeVariantChanged += (_, _) => RefreshWorkbenchTheme();
        _workbenchShell = shell;
        footer.Bind(IsVisibleProperty, _workspaceCaption.GetObservable(IsVisibleProperty));
        chat.SizeChanged += (_, _) => LayoutPreview();
        Grid.SetRowSpan(left, 3);
        Grid.SetColumn(header, 1);
        Grid.SetColumnSpan(header, 2);
        Grid.SetColumn(chat, 1);
        Grid.SetRow(chat, 1);
        Grid.SetColumn(right, 2);
        Grid.SetRow(right, 1);
        Grid.SetColumn(footer, 1);
        Grid.SetColumnSpan(footer, 2);
        Grid.SetRow(footer, 2);
        shell.Children.AddRange([left, header, chat, right, footer]);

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
            collapsedExplorer.IsVisible = !visible;
            right.Width = visible ? Math.Clamp(Bounds.Width * .23, 235, 340) : double.NaN;
            SyncExplorerActivity();
        }
        _showDiscussionsRail = () => ToggleDiscussions(true);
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
        var folders = _room is { } room
            ? new[] { WorkspaceFor(room, DiscussionMember.Codex), WorkspaceFor(room, DiscussionMember.Claude) }
                .OfType<string>().Where(Directory.Exists).Distinct(StringComparer.OrdinalIgnoreCase).ToArray()
            : [];
        _explorer?.SetWorkspaces(folders);
        var folder = folders.LastOrDefault();
        var name = folder is null ? null : Path.GetFileName(Path.TrimEndingDirectorySeparator(folder));
        _workspaceCaption.Text = string.IsNullOrEmpty(name) ? folder : name;
        _workspaceCaption.IsVisible = folder is not null;
        _workspaceFooter.Text = folder is null ? null : _workspaceCaption.Text + "  ·  Local workspace";
        ToolTip.SetTip(_workspaceCaption, folder);
        ToolTip.SetTip(_workspaceFooter, folder);
        UpdateWorkbenchActivity();
    }

    private void UpdateTimelineDate()
    {
        var latest = _room?.Messages.LastOrDefault();
        _dateRow.IsVisible = latest is not null;
        _timelineDate.Text = latest?.Time.ToLocalTime().ToString("dddd, MMMM d", System.Globalization.CultureInfo.GetCultureInfo("en-US"));
    }

    private static Border WorkbenchMark() => new()
    {
        Width = 32, Height = 32, Background = TrayvoraTheme.PrimaryFill, CornerRadius = new CornerRadius(9),
        Child = new TextBlock
        {
            Text = "T", Foreground = TrayvoraTheme.OnPrimary, FontSize = 19, FontWeight = FontWeight.Bold,
            HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
        },
    };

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

    private string? SubmitFileReview(DiscussionRoom? room, FileReviewRequest request)
    {
        if (!ReferenceEquals(room, _room)) return "Open the original discussion to ask about this file.";
        var agent = request.Target == DiscussionTarget.Claude ? DiscussionMember.Claude : DiscussionMember.Codex;
        if (request.Question is not null && (InCommandMode || _commandCancel is not null))
            return "Exit command mode to send a message.";
        if (request.Question is not null && agent == DiscussionMember.Claude && (room is null ? defaultClaude() : room.Claude) is null)
            return "Choose a Claude chat for this session first (Load Claude chats).";
        if (CurrentRun?.Cancel.IsCancellationRequested == true && request.Question is not null) return "This discussion is stopping.";

        CloseWorkbenchPreview(restoreFocus: request.Question is not null);
        if (room is null && (request.Question is not null || request.Diff is not null))
        {
            NewRoom();
            room = _room;
            if (room is null) return "Could not create a session. Check access to the settings folder.";
        }
        if (request.Question is null)
        {
            CloseCommandMode();
            SelectReplyRoute(request.Target);
            if (request.Diff is not null) _draftDiff = request.Diff;
            PromptTemplates.InsertInto(_editor, request.Text);
            DraftChanged();
            return null;
        }

        if (room is not { } active) return "Could not create a session. Check access to the settings folder.";
        var text = request.Text.Trim();
        if (active.Title == DiscussionStore.DefaultTitle && active.Messages.All(message => message.Command is not null))
        {
            active.Title = DiscussionStore.TitleFrom(request.Question);
            _title.Text = active.Title;
        }
        var message = new DiscussionMessage(DiscussionMember.Boss, agent, text, DateTimeOffset.Now,
            PendingFor: RecipientFlag(agent), PostId: Guid.NewGuid(), Diff: request.Diff);
        var post = new UserPost(message, Append(active, message));
        _ = RunAsync(active, [new Delivery(agent, DiscussionMember.Boss, text, null, Post: post)]);
        return null;
    }

    internal void OpenExplorerFile(string path, string workspace)
    {
        var room = _room;
        ShowWorkbenchPreview(path, workspace, room is null ? null : AttachmentsFolder(room),
            room, literalPath: true);
    }

    private void ShowWorkbenchPreview(string reference, string? workspace, string? attachments,
        DiscussionRoom? room, bool literalPath = false)
    {
        string? Reply(FileReviewRequest request) => SubmitFileReview(room, request);
        if (_conversation is null || _workbenchShell is null)
        {
            PreviewFile?.Invoke(reference, workspace, attachments, Reply);
            return;
        }
        var originalFocus = _previewTrigger ?? TopLevel.GetTopLevel(this)?.FocusManager?.GetFocusedElement();
        var stayMaximized = _previewMaximized;
        CloseWorkbenchPreview(restoreFocus: false);
        _previewTrigger = originalFocus;
        _previewMaximized = stayMaximized;
        _previewPath = literalPath ? reference : null;
        var changed = literalPath && _explorer?.ChangedFiles.Any(file => string.Equals(file.Path, reference, StringComparison.OrdinalIgnoreCase)) == true;
        var preview = new FilePreview(reference, workspace, attachments, Reply, literalPath, preferDiff: changed);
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
            Template = new Avalonia.Controls.Templates.FuncControlTemplate<Thumb>((_, _) => new Border
            {
                Background = Brushes.Transparent,
                Child = new Border
                {
                    Width = 3, Height = 34, Background = TrayvoraTheme.Accent, CornerRadius = new CornerRadius(2),
                    HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
                },
            }),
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
        preview.HeaderActions.Children.Insert(0, maximize);
        preview.FooterActions.Children.Insert(0, next);
        preview.FooterActions.Children.Insert(0, previous);
        _previewHost = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("8,*"), ClipToBounds = true, Background = TrayvoraTheme.Border,
            Children = { handle, preview },
        };
        Grid.SetColumn(preview, 1);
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
        Grid.SetRow(host, 0);
        Grid.SetRowSpan(host, _previewMaximized ? 3 : 2);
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
