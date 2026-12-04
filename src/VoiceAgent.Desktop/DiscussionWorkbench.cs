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
    private const double PanelDividerWidth = 7, CollapsedRailWidth = 46;
    private const double MinDiscussionsWidth = 180, MaxDiscussionsWidth = 520;
    private const double MinFilesWidth = 200, MaxFilesWidth = 720;
    private const double PreferredChatMinimum = 420;
    private readonly Button _foldDiscussions = new();
    private readonly Button _expandDiscussions = new()
    {
        HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Top,
    };
    private readonly Button _foldExplorer = new();
    private readonly Button _workbenchSettings = new() { Content = "Settings" };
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

    internal string? ExplorerSettingsDirectory { get; set; }
    internal Action<Control>? ShowAudioTools { set => _showAudioTools = value; }
    internal event Action? WorkbenchSettingsRequested;
    internal event Action? WorkbenchSetupRequested;

    private void AddWorkbenchThemeStyles()
    {
        Styles.Add(new Style(s => s.OfType<Expander>().Class("agent-activity").Template().OfType<ToggleButton>().Name("ExpanderHeader"))
        {
            Setters = { new Setter(ToggleButton.MinHeightProperty, 28d), new Setter(ToggleButton.FontSizeProperty, 12d) },
        });
        Styles.Add(new Style(s => s.OfType<Border>().Class("discussion-sidebar"))
        {
            Setters = { new Setter(Border.PaddingProperty, new Thickness(12, 13, 12, 12)) },
        });
        Styles.Add(new Style(s => s.OfType<Border>().Class("discussion-header"))
        {
            Setters = { new Setter(Border.PaddingProperty, new Thickness(13, 7, 13, 8)) },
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
            Setters = { new Setter(Border.PaddingProperty, new Thickness(13, 13, 13, 12)) },
        });
        foreach (var state in new[] { ":pointerover", ":pressed", ":focus-visible" })
            Styles.Add(new Style(s => s.OfType<GridSplitter>().Class("workbench-divider").Class(state))
            {
                Setters = { new Setter(GridSplitter.BackgroundProperty, TrayvoraTheme.Accent) },
            });
        Styles.Add(new Style(s => Night(s).OfType<StackPanel>().Class("discussion-sidebar-top"))
        {
            Setters = { new Setter(StackPanel.SpacingProperty, 12.0) },
        });
        Styles.Add(new Style(s => Night(s).OfType<Border>().Class("discussion-header"))
        {
            Setters = { new Setter(Border.PaddingProperty, new Thickness(15, 7, 11, 8)) },
        });
        Styles.Add(new Style(s => Night(s).OfType<Border>().Class("discussion-composer"))
        {
            Setters = { new Setter(Border.CornerRadiusProperty, new CornerRadius(10)) },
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
                new Setter(Button.PaddingProperty, new Thickness(12, 7)), new Setter(Button.CornerRadiusProperty, new CornerRadius(7)),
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
                new Setter(ContentPresenter.BackgroundProperty, TrayvoraTheme.Hover),
                new Setter(ContentPresenter.BorderThicknessProperty, new Thickness(0)),
                new Setter(ContentPresenter.ForegroundProperty, TrayvoraTheme.Text),
            },
        });
        TrayvoraTheme.StyleControls(_foldDiscussions, _expandDiscussions, _foldExplorer, _workbenchSettings);
        RailButton(_foldDiscussions);
        TrayvoraTheme.Ghost(_foldExplorer);
        _expandDiscussions.Background = TrayvoraTheme.SelectedFill;
        _expandDiscussions.BorderBrush = TrayvoraTheme.WorkspaceOutline;
        RailButton(_workbenchSettings);
        RailButton(_newRoom, primary: true);
        WithWorkbenchIcon(_workbenchSettings, TrayvoraTheme.IconSettings);
        foreach (var (button, name, pointsLeft) in new[]
        {
            (_foldDiscussions, "Collapse discussions", true), (_expandDiscussions, "Expand discussions", false),
            (_foldExplorer, "Collapse file explorer", false),
        })
        {
            button.Content = PanelChevron(pointsLeft);
            button.Width = 34;
            button.MinHeight = 30;
            button.Padding = new Thickness(0);
            Avalonia.Automation.AutomationProperties.SetName(button, name);
            ToolTip.SetTip(button, name);
        }
        _workbenchSettings.Click += (_, _) => WorkbenchSettingsRequested?.Invoke();

        _explorer = new WorkspaceExplorer(OpenExplorerFile, ExplorerSettingsDirectory,
            openTerminal is null ? null : OpenSelectedAgentTerminal,
            ChooseDiscussionWorkspaceAsync,
            async () => { if (_room is { } room) await SetDiscussionWorkspaceAsync(room, null); });
        _explorer.ChangedFilesUpdated += RefreshChangeNavigation;

        var timeline = new Grid { ClipToBounds = true, Children = { _scroll, _jump } };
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
        var chat = new Grid { RowDefinitions = new RowDefinitions("*,Auto"), Background = TrayvoraTheme.Background, ClipToBounds = true };
        Grid.SetRow(composer, 1);
        chat.Children.AddRange([body, composer]);
        _conversation = chat;

        var sidebar = BuildSidebar();
        var collapsedSidebar = new Border
        {
            Background = TrayvoraTheme.RailFill, Padding = new Thickness(5, 12),
            Child = _expandDiscussions,
        };
        var left = new Grid { Children = { sidebar, collapsedSidebar } };
        collapsedSidebar.IsVisible = false;
        var filesTitle = new TextBlock
        {
            Text = "Files", Foreground = TrayvoraTheme.Text, FontWeight = FontWeight.SemiBold,
            VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(4, 0, 0, 0),
        };
        var explorerHeader = new DockPanel { Margin = new Thickness(10, 8, 8, 6), Children = { _foldExplorer, filesTitle } };
        DockPanel.SetDock(_foldExplorer, Dock.Right);
        var inspectorBar = new Border
        {
            BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 0, 0, 1), Child = explorerHeader,
        };
        var explorerBody = new Grid { RowDefinitions = new RowDefinitions("Auto,*"), Children = { inspectorBar, _explorer } };
        Grid.SetRow(_explorer, 1);
        var right = new Border
        {
            Classes = { "appearance-workspace" }, Background = TrayvoraTheme.RailFill, ClipToBounds = true,
            Child = explorerBody,
        };
        var discussionColumn = new ColumnDefinition();
        var leftDividerColumn = new ColumnDefinition();
        var chatColumn = new ColumnDefinition(GridLength.Star);
        var rightDividerColumn = new ColumnDefinition();
        var filesColumn = new ColumnDefinition();
        var shell = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions { discussionColumn, leftDividerColumn, chatColumn, rightDividerColumn, filesColumn },
            RowDefinitions = new RowDefinitions("Auto,Auto,Auto,*,Auto"),
            Background = TrayvoraTheme.WindowFill,
        };
        var leftDivider = PanelDivider("Resize discussions");
        var rightDivider = PanelDivider("Resize file explorer");
        var settings = ExplorerSettingsDirectory is { } directory ? new DiscussionSettings(directory) : null;
        var (savedDiscussions, savedFiles) = settings?.PanelWidths ?? (null, null);

        double leftWidth = 0, rightWidth = 0;
        (bool Left, double Width, double WindowWidth)? fittedNeighbor = null;
        double PreferredDiscussions() => PanelWidth(savedDiscussions, MinDiscussionsWidth, MaxDiscussionsWidth, TrayvoraTheme.IsLight ? 206 : 250);
        double PreferredFiles() => PanelWidth(savedFiles, MinFilesWidth, MaxFilesWidth, Math.Clamp(Bounds.Width * .20, 225, 300));

        void LayoutPanels()
        {
            var leftOpen = sidebar.IsVisible;
            var rightOpen = right.IsVisible;
            var dividerWidth = (leftOpen ? PanelDividerWidth : 0) + (rightOpen ? PanelDividerWidth : 0);
            var discussionMin = leftOpen ? MinDiscussionsWidth : CollapsedRailWidth;
            var filesMin = rightOpen ? MinFilesWidth : 0;
            var available = Bounds.Width > 0 ? Bounds.Width - dividerWidth : double.PositiveInfinity;
            var chatMin = Math.Clamp(available - discussionMin - filesMin, 0, PreferredChatMinimum);
            var wantedLeft = leftOpen ? PreferredDiscussions() : discussionMin;
            var wantedRight = rightOpen ? PreferredFiles() : 0;
            if (leftOpen && rightOpen && fittedNeighbor is { } neighbor)
            {
                // Keep the untouched panel in place after a fold. Give it space back when the window grows.
                var limit = neighbor.Width + Math.Max(0, Bounds.Width - neighbor.WindowWidth);
                if (neighbor.Left) wantedLeft = Math.Min(wantedLeft, limit);
                else wantedRight = Math.Min(wantedRight, limit);
            }
            var spare = wantedLeft + wantedRight - discussionMin - filesMin;
            // Fit the available width without persisting the temporary reduction.
            var ratio = spare > 0 ? Math.Clamp((available - chatMin - discussionMin - filesMin) / spare, 0, 1) : 1;
            leftWidth = discussionMin + (wantedLeft - discussionMin) * ratio;
            rightWidth = filesMin + (wantedRight - filesMin) * ratio;
            discussionColumn.MinWidth = discussionMin;
            discussionColumn.MaxWidth = leftOpen ? MaxDiscussionsWidth : CollapsedRailWidth;
            discussionColumn.Width = new GridLength(leftWidth);
            filesColumn.MinWidth = filesMin;
            filesColumn.MaxWidth = rightOpen ? MaxFilesWidth : 0;
            filesColumn.Width = new GridLength(rightWidth);
            chatColumn.MinWidth = chatMin;
            leftDividerColumn.Width = new GridLength(leftOpen ? PanelDividerWidth : 0);
            rightDividerColumn.Width = new GridLength(rightOpen ? PanelDividerWidth : 0);
            leftDivider.IsVisible = leftOpen;
            rightDivider.IsVisible = rightOpen;
        }

        void RememberWidth(bool discussions)
        {
            var measured = discussions ? discussionColumn.Width.Value : filesColumn.Width.Value;
            if (Math.Abs(measured - (discussions ? leftWidth : rightWidth)) < .5) return;
            var neighborWidth = discussions ? rightWidth : leftWidth;
            var neighborPreference = discussions ? PreferredFiles() : PreferredDiscussions();
            fittedNeighbor = sidebar.IsVisible && right.IsVisible && neighborWidth < neighborPreference - .5
                ? (!discussions, neighborWidth, Bounds.Width)
                : null;
            if (discussions) savedDiscussions = leftWidth = measured;
            else savedFiles = rightWidth = measured;
            try { settings?.SavePanelWidths(savedDiscussions, savedFiles); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            { _status.Text = "Could not save the panel width."; }
        }
        WatchDivider(leftDivider, () => RememberWidth(true));
        WatchDivider(rightDivider, () => RememberWidth(false));
        var header = BuildHeader();
        var footer = new Border
        {
            Background = TrayvoraTheme.Surface, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 1, 0, 0),
            Padding = new Thickness(14, 4), Child = _workspaceFooter,
        };
        AddWorkbenchThemeStyles();
        void RefreshWorkbenchTheme()
        {
            shell.Classes.Set("night", !TrayvoraTheme.IsLight);
            LayoutPanels();
        }
        RefreshWorkbenchTheme();
        ActualThemeVariantChanged += (_, _) => RefreshWorkbenchTheme();
        _workbenchShell = shell;
        footer.Bind(IsVisibleProperty, _workspaceCaption.GetObservable(IsVisibleProperty));
        chat.SizeChanged += (_, _) => LayoutPreview();
        var menu = BuildWorkbenchMenu();
        Grid.SetColumnSpan(menu, shell.ColumnDefinitions.Count);
        var tabs = BuildSessionTabs();
        Grid.SetColumn(tabs, 2);
        Grid.SetColumnSpan(tabs, 3);
        Grid.SetRow(tabs, 1);
        Grid.SetRow(left, 1);
        Grid.SetRowSpan(left, 4);
        Grid.SetColumn(leftDivider, 1);
        Grid.SetRow(leftDivider, 1);
        Grid.SetRowSpan(leftDivider, 4);
        Grid.SetColumn(header, 2);
        Grid.SetRow(header, 2);
        Grid.SetColumn(chat, 2);
        Grid.SetRow(chat, 3);
        Grid.SetColumn(rightDivider, 3);
        Grid.SetRow(rightDivider, 2);
        Grid.SetRowSpan(rightDivider, 2);
        Grid.SetColumn(right, 4);
        Grid.SetRow(right, 2);
        Grid.SetRowSpan(right, 2);
        Grid.SetColumn(footer, 2);
        Grid.SetColumnSpan(footer, 3);
        Grid.SetRow(footer, 4);
        shell.Children.AddRange([menu, left, tabs, header, chat, right, footer, leftDivider, rightDivider]);

        void ToggleDiscussions(bool visible)
        {
            sidebar.IsVisible = visible;
            collapsedSidebar.IsVisible = !visible;
            LayoutPanels();
            (visible ? _foldDiscussions : _expandDiscussions).Focus();
        }
        void ToggleExplorer(bool visible)
        {
            _explorerVisible = visible;
            right.IsVisible = visible;
            LayoutPanels();
            _expandContext.IsVisible = !visible;
            SyncExplorerActivity();
        }
        _toggleContextPanel = () => ToggleExplorer(!_explorerVisible);
        _showContextPanel = () => ToggleExplorer(true);
        _toggleSessionsPanel = () => ToggleDiscussions(!sidebar.IsVisible);
        _showDiscussionsRail = () => ToggleDiscussions(true);
        _foldDiscussions.Click += (_, _) => ToggleDiscussions(false);
        _expandDiscussions.Click += (_, _) => ToggleDiscussions(true);
        _foldExplorer.Click += (_, _) => { ToggleExplorer(false); _expandContext.Focus(); };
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
            else LayoutPanels();
            wasNarrow = narrow;
            LayoutPreview();
        };
        AddHandler(KeyDownEvent, (_, args) =>
        {
            if (args.Key == Key.K && args.KeyModifiers == KeyModifiers.Control)
            {
                FocusSessionSearch();
                args.Handled = true;
                return;
            }
            if (args.Key != Key.Escape || _workbenchPreview is null) return;
            CloseWorkbenchPreview();
            args.Handled = true;
        }, RoutingStrategies.Tunnel);
        return shell;
    }

    private static double PanelWidth(double? saved, double minimum, double maximum, double fallback) =>
        saved is { } width && double.IsFinite(width) ? Math.Clamp(width, minimum, maximum) : fallback;

    private static GridSplitter PanelDivider(string label)
    {
        var splitter = new GridSplitter
        {
            ResizeDirection = GridResizeDirection.Columns, ResizeBehavior = GridResizeBehavior.PreviousAndNext,
            KeyboardIncrement = 16, Focusable = true, Background = TrayvoraTheme.Border,
            Classes = { "workbench-divider" },
            Template = new Avalonia.Controls.Templates.FuncControlTemplate<GridSplitter>((owner, _) => new Border
            {
                Background = Brushes.Transparent,
                Child = new Border
                {
                    Width = 1, HorizontalAlignment = HorizontalAlignment.Center,
                    [!Border.BackgroundProperty] = owner.GetObservable(GridSplitter.BackgroundProperty).ToBinding(),
                },
            }),
        };
        Avalonia.Automation.AutomationProperties.SetName(splitter, label);
        ToolTip.SetTip(splitter, "Drag to resize, or use Left and Right arrow keys");
        return splitter;
    }

    private static void WatchDivider(GridSplitter splitter, Action remember)
    {
        splitter.DragCompleted += (_, _) => remember();
        splitter.AddHandler(KeyDownEvent, (_, args) =>
        {
            if (args.Handled && args.Key is Key.Left or Key.Right) remember();
        }, handledEventsToo: true);
    }

    private void SetWorkbenchTheme(bool light)
    {
        try { TrayvoraTheme.Select(light); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            _status.Text = "The theme was applied for this run. Trayvora could not save the preference.";
        }
    }

    private bool _choosingDiscussionWorkspace;

    private async Task ChooseDiscussionWorkspaceAsync()
    {
        if (_choosingDiscussionWorkspace) return;
        var room = _room;
        _choosingDiscussionWorkspace = true;
        try
        {
            var folder = await PickFolderAsync("Choose the discussion workspace", room?.WorkspaceFolder);
            if (folder is null || !ReferenceEquals(room, _room)) return;
            folder = LocalActions.Workspace(folder);
            if (room is null)
            {
                NewRoom(_selectedFolder);
                room = _room;
            }
            if (room is not null) await SetDiscussionWorkspaceAsync(room, folder);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException or InvalidOperationException)
        {
            _status.Text = "Could not set the discussion workspace. Choose an accessible local folder.";
        }
        finally { _choosingDiscussionWorkspace = false; }
    }

    internal async Task<bool> SetDiscussionWorkspaceAsync(DiscussionRoom room, string? folder)
    {
        if (room.IsDeleted || _runs.ContainsKey(room.Id) || _commandRoomId == room.Id)
        {
            _status.Text = "Stop the active task before changing its workspace.";
            return false;
        }
        var previous = room.WorkspaceFolder;
        room.WorkspaceFolder = folder;
        if (!await Persist(room))
        {
            if (room.WorkspaceFolder == folder) room.WorkspaceFolder = previous;
            return false;
        }
        if (ReferenceEquals(room, _room))
        {
            if (previous != folder) CloseWorkbenchPreview(restoreFocus: false);
            UpdateExplorerWorkspace();
        }
        return true;
    }

    private void UpdateExplorerWorkspace()
    {
        var selected = _room?.WorkspaceFolder;
        var folders = selected is not null ? [selected] : _room is { } room
            ? new[] { WorkspaceFor(room, DiscussionMember.Codex), WorkspaceFor(room, DiscussionMember.Claude) }
                .OfType<string>().Where(Directory.Exists).Distinct(StringComparer.OrdinalIgnoreCase).ToArray()
            : [];
        _explorer?.SetWorkspaces(folders, sessionOnly: selected is not null);
        var folder = folders.LastOrDefault();
        var name = folder is null ? null : Path.GetFileName(Path.TrimEndingDirectorySeparator(folder));
        _workspaceCaption.Text = string.IsNullOrEmpty(name) ? folder : name;
        _workspaceCaption.IsVisible = folder is not null;
        _workspaceFooter.Text = folder is null ? null : _workspaceCaption.Text + "  ·  Local workspace";
        ToolTip.SetTip(_workspaceCaption, folder);
        ToolTip.SetTip(_workspaceFooter, folder);
    }

    private void UpdateTimelineDate()
    {
        var latest = _room?.Messages.LastOrDefault();
        _dateRow.IsVisible = latest is not null;
        _timelineDate.Text = latest?.Time.ToLocalTime().ToString("dddd, MMMM d", System.Globalization.CultureInfo.GetCultureInfo("en-US"));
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
        DiscussionRoom? room, bool literalPath = false, string? inlineHtml = null)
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
        var preview = new FilePreview(reference, workspace, attachments, Reply, literalPath, preferDiff: changed, inlineHtml: inlineHtml);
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
        Grid.SetColumnSpan(host, _previewMaximized ? _workbenchShell.ColumnDefinitions.Count : 1);
        Grid.SetRow(host, 0);
        Grid.SetRowSpan(host, _previewMaximized ? _workbenchShell.RowDefinitions.Count : _conversation.RowDefinitions.Count);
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
