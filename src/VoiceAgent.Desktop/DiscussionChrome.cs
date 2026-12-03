using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

internal enum WorkbenchTool
{
    QuickQuestions, DeepQuestions, CodexVoice, ClaudeVoice, AudioToText, TextToAudio, History, ActivityLog, ErrorLog, Accounts,
}

internal sealed partial class DiscussionWindow
{
    private readonly Border _openSessionTab = new();
    private readonly Button _expandContext = new() { IsVisible = false };
    private Action? _toggleContextPanel;
    private Action? _showContextPanel;
    private Action? _toggleSessionsPanel;
    internal Func<WorkbenchTool, Task>? OpenTool { private get; set; }

    private static PathIcon BindingChevron() => new()
    {
        Data = TrayvoraTheme.ChevronDown, Width = 9, Height = 6,
        Foreground = TrayvoraTheme.Muted, VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false,
    };

    private static PathIcon PanelChevron(bool pointsLeft) => new()
    {
        Data = Geometry.Parse(pointsLeft ? "M 10,1 L 3,8 L 10,15 L 8,15 L 1,8 L 8,1 Z" : "M 1,1 L 3,1 L 10,8 L 3,15 L 1,15 L 8,8 Z"),
        Width = 13, Height = 17, Foreground = TrayvoraTheme.Text,
        VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center,
        IsHitTestVisible = false,
    };

    private static Button ChromeButton(string glyph, string label, Action action)
    {
        var button = new Button
        {
            Content = ComposerIcon(glyph), Width = 29, MinHeight = 26,
            Padding = new Thickness(0), CornerRadius = new CornerRadius(5),
            VerticalAlignment = VerticalAlignment.Center,
        };
        TrayvoraTheme.Ghost(button);
        AutomationProperties.SetName(button, label);
        ToolTip.SetTip(button, label);
        button.Click += (_, _) => action();
        return button;
    }

    private void FocusSessionSearch()
    {
        _showDiscussionsRail?.Invoke();
        _roomSearch.Focus();
        _roomSearch.SelectAll();
    }

    private Control BuildSessionSearch()
    {
        _roomSearch.PlaceholderText = "Search sessions…";
        _roomSearch.Padding = new Thickness(28, 5, 53, 5);
        _roomSearch.MinHeight = 33;
        AutomationProperties.SetName(_roomSearch, "Search sessions and messages");
        var search = ComposerIcon("\uE721");
        search.HorizontalAlignment = HorizontalAlignment.Left;
        search.Margin = new Thickness(8, 0);
        search.Foreground = RailMuted;
        search.IsHitTestVisible = false;
        var shortcut = new Border
        {
            Background = TrayvoraTheme.Elevated, CornerRadius = new CornerRadius(4),
            HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center,
            Padding = new Thickness(4, 2), Margin = new Thickness(0, 0, 6, 0),
            IsHitTestVisible = false, Child = new TextBlock { Text = "Ctrl K", FontSize = 10, Foreground = RailMuted },
        };
        return new Grid { Children = { _roomSearch, search, shortcut } };
    }

    private Control BuildWorkbenchMenu()
    {
        static MenuItem Item(string label, Action action, KeyGesture? gesture = null)
        {
            var item = new MenuItem { Header = label, InputGesture = gesture };
            item.Click += (_, _) => action();
            return item;
        }

        static MenuItem Group(string label, params MenuItem[] items) => new() { Header = label, ItemsSource = items };
        MenuItem Tool(string label, WorkbenchTool tool)
        {
            var item = new MenuItem { Header = label };
            item.Click += async (_, _) => { if (OpenTool is { } open) await open(tool); };
            return item;
        }
        var menu = new Menu
        {
            Background = Brushes.Transparent,
            VerticalAlignment = VerticalAlignment.Center,
            Items =
            {
                Group("File", Item("New discussion", () => NewRoom(_selectedFolder)), Item("Open folder", OpenWorkspaceFolder),
                    Item("Back to Trayvora", () => BackRequested?.Invoke())),
                Group("Edit", Item("Find discussions", FocusSessionSearch, new KeyGesture(Key.K, KeyModifiers.Control)),
                    Item("Rename discussion", () => { if (_room is not null) { _title.Focus(); _title.SelectAll(); } })),
                Group("View", Item("Dark theme", () => SetWorkbenchTheme(false)), Item("Light theme", () => SetWorkbenchTheme(true)),
                    Item("Toggle agent toolbar", ToggleHeader)),
                Group("Tools", Tool("Quick questions", WorkbenchTool.QuickQuestions), Tool("Deep questions", WorkbenchTool.DeepQuestions),
                    Tool("Audio to text", WorkbenchTool.AudioToText), Tool("Text to audio", WorkbenchTool.TextToAudio),
                    Group("Voice agents", Tool("Codex", WorkbenchTool.CodexVoice), Tool("Claude Code", WorkbenchTool.ClaudeVoice)),
                    Group("History and logs", Tool("History", WorkbenchTool.History), Tool("Activity log", WorkbenchTool.ActivityLog), Tool("Error log", WorkbenchTool.ErrorLog)),
                    Group("CLI", Item("Codex CLI", () => SetWorkbenchInputMode(DiscussionMember.Codex)),
                        Item("Claude CLI", () => SetWorkbenchInputMode(DiscussionMember.Claude))),
                    Tool("Accounts", WorkbenchTool.Accounts), Item("Settings", () => WorkbenchSettingsRequested?.Invoke())),
                Group("Window", Item("Toggle session list", () => _toggleSessionsPanel?.Invoke()),
                    Item("Toggle context", () => _toggleContextPanel?.Invoke())),
                Group("Help", Item("Get started", () => WorkbenchSetupRequested?.Invoke())),
            },
        };
        return new Border
        {
            Background = TrayvoraTheme.Sidebar, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 0, 0, 1),
            Padding = new Thickness(8, 1),
            Child = menu,
        };
    }

    private void SetWorkbenchInputMode(DiscussionMember agent)
    {
        var button = agent == DiscussionMember.Claude ? _commandClaude : _commandCodex;
        if (button.IsEnabled && _commandAgent != agent)
            button.IsChecked = true;
    }

    private void OpenWorkspaceFolder()
    {
        if (_explorer is not { } explorer) return;
        _showContextPanel?.Invoke();
        _ = explorer.AddFoldersAsync();
    }

    private void ToggleHeader()
    {
        _headerCollapsed = !_headerCollapsed;
        UpdateHeader();
    }

    private Control BuildSessionTabs()
    {
        _title.Padding = new Thickness(1, 1);
        _title.MinHeight = 25;
        _title.FontSize = 13;
        _title.FontWeight = FontWeight.Normal;
        _title.MaxWidth = 250;
        _title.VerticalAlignment = VerticalAlignment.Center;
        _title.VerticalContentAlignment = VerticalAlignment.Center;
        var titleCaption = new TextBlock
        {
            FontSize = 13, MaxWidth = 250, TextTrimming = TextTrimming.CharacterEllipsis,
            VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false,
        };
        var titleText = _title.GetObservable(TextBox.TextProperty);
        titleCaption.Bind(TextBlock.TextProperty, titleText);
        _title.Bind(ToolTip.TipProperty, titleText);
        _openSessionTab.Bind(ToolTip.TipProperty, titleText);
        void ShowTitle()
        {
            titleCaption.IsVisible = !_title.IsFocused;
            _title.Opacity = _title.IsFocused ? 1 : 0;
        }
        _title.GotFocus += (_, _) => ShowTitle();
        _title.LostFocus += (_, _) => ShowTitle();
        ShowTitle();
        var titleSlot = new Grid { Children = { _title, titleCaption } };
        AutomationProperties.SetName(_title, "Discussion title");
        var name = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 7 };
        var icon = ComposerIcon(TrayvoraTheme.IconChat);
        icon.Foreground = TrayvoraTheme.Muted;
        var close = ChromeButton("\uE711", "Close discussion tab", () =>
        {
            _selectedDiscussionRows = null;
            _discussionSelectionAnchor = null;
            Open(null);
            _editor.Focus();
        });
        Grid.SetColumn(titleSlot, 1);
        Grid.SetColumn(close, 2);
        name.Children.AddRange([icon, titleSlot, close]);
        _openSessionTab.Background = TrayvoraTheme.Elevated;
        _openSessionTab.BorderBrush = TrayvoraTheme.Border;
        _openSessionTab.BorderThickness = new Thickness(1, 1, 1, 0);
        _openSessionTab.CornerRadius = new CornerRadius(7, 7, 0, 0);
        _openSessionTab.Padding = new Thickness(8, 0, 1, 0);
        _openSessionTab.MinWidth = 150;
        _openSessionTab.MaxWidth = 312;
        _openSessionTab.IsVisible = false;
        _openSessionTab.Child = name;
        var add = ChromeButton("\uE710", "New discussion tab", () => NewRoom(_selectedFolder));
        var tabs = TrayvoraTheme.Row(_openSessionTab, add);
        var actions = BuildTabActions();
        DockPanel.SetDock(actions, Dock.Right);
        var strip = new DockPanel { Children = { actions, tabs } };
        return new Border
        {
            Classes = { "appearance-tabs" }, MinHeight = 35, Background = TrayvoraTheme.Background, BorderBrush = TrayvoraTheme.Border,
            BorderThickness = new Thickness(0, 0, 0, 1), Padding = new Thickness(8, 4, 8, 0), Child = strip,
        };
    }

    private void OpenSelectedAgentTerminal() =>
        OpenCommandConsole(_commandAgent ?? (_target == DiscussionTarget.Claude ? DiscussionMember.Claude : DiscussionMember.Codex));

    private Control BuildTabActions()
    {
        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        _expandContext.Content = TrayvoraTheme.Row(PanelChevron(pointsLeft: true), new TextBlock { Text = "Context", VerticalAlignment = VerticalAlignment.Center });
        _expandContext.MinHeight = 30;
        _expandContext.Padding = new Thickness(8, 2);
        TrayvoraTheme.Ghost(_expandContext);
        AutomationProperties.SetName(_expandContext, "Expand file explorer");
        ToolTip.SetTip(_expandContext, "Show the Context panel");
        _expandContext.Click += (_, _) => _showContextPanel?.Invoke();
        actions.Children.AddRange([_collapse, _expandContext]);
        return actions;
    }

}
