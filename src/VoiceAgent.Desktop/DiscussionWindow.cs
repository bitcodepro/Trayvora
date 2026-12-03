using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using VoiceAgent.Codex;
using VoiceAgent.Infrastructure;

namespace VoiceAgent.Desktop;

internal enum DiscussionMember { Boss, Codex, Claude }

internal sealed record DesktopDelivery(string Profile, Guid ThreadId, Guid Id);

internal sealed record CodexChatOption(Guid Id, string Title, bool Desktop)
{
    public override string ToString() => Title;
}

/// <summary>
/// Sessions window. A session is a saved viewer of everything sent between Boss, Codex and Claude.
/// Each agent works in the chat bound to the session and only receives messages addressed to it.
/// Replies are shown while they are written; messages to different agents are delivered at the same time.
/// Several sessions can run at the same time.
/// </summary>
internal sealed partial class DiscussionWindow(
    DiscussionStore store,
    Func<DiscussionMember, string, DiscussionRoom, ReplyStream, IReadOnlyList<string>, CancellationToken, Task<string?>> send,
    Func<IReadOnlyList<Conversation>> codexChats,
    Func<CancellationToken, Task<IReadOnlyList<DesktopChat>>>? desktopChats,
    Func<Task<IReadOnlyList<ClaudeChat>>> claudeChats,
    Func<ClaudeChat?> defaultClaude,
    Func<CancellationToken, CancellationToken, IProgress<double>, Task<string?>>? dictate = null,
    Func<int>? discussRounds = null,
    Action<TerminalKind, TerminalContext>? openTerminal = null) : UserControl
{
    private readonly Button _newCodex = new() { Content = "New…" };
    private readonly Button _newClaude = new() { Content = "New…" };
    private readonly Button _terminal = new() { Content = "Terminal" };

    private async Task<string?> PickFolderAsync(string title, string? start)
    {
        if (TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage) return null;
        var options = new Avalonia.Platform.Storage.FolderPickerOpenOptions { Title = title, AllowMultiple = false };
        if (start is not null && Directory.Exists(start)) options.SuggestedStartLocation = await storage.TryGetFolderFromPathAsync(new Uri(start));
        var picked = await storage.OpenFolderPickerAsync(options);
        return picked.Count > 0 ? Avalonia.Platform.Storage.StorageProviderExtensions.TryGetLocalPath(picked[0]) : null;
    }

    /// <summary>Raised when the user presses Back to return to the main view.</summary>
    public event Action? BackRequested;
    private const int MaxAgentReplies = 4;
    // Codex accepts 16,000 characters per turn; the rest is left for the routing instructions Trayvora adds.
    internal const int MaxLength = 12000;
    private const double BubbleWidth = 860;
    private const string OwnThreadTitle = "Own Trayvora thread for this session";

    private sealed record Delivery(DiscussionMember To, DiscussionMember From, string Text, DiscussionMember? ForwardedFrom, bool Relay = false, DiscussionPlan? Discuss = null, IReadOnlyList<string>? Files = null, UserPost? Post = null);

    private enum DeliveryStage { Pending, Unconfirmed, Confirmed, NotSent }

    private sealed class UserPost(DiscussionMessage message, Task<bool> saved)
    {
        public DiscussionMessage Message { get; set; } = message;
        public Task<bool> Saved { get; } = saved;
    }

    /// <summary>How many times the lead may hand the plan to the partner (Settings → Agents, default 5).</summary>
    private int DiscussExchanges => Math.Clamp(discussRounds?.Invoke() ?? DiscussionOptions.DefaultRounds, DiscussionOptions.MinRounds, DiscussionOptions.MaxRounds);

    private sealed class RoomRun(CancellationTokenSource cancel)
    {
        public CancellationTokenSource Cancel { get; } = cancel;
        public Dictionary<DiscussionMember, Task> Tails { get; } = [];
        public int Chains { get; set; }
        public string? Outcome { get; set; }

        /// <summary>Agents answering right now and the reply each is writing.</summary>
        public Dictionary<DiscussionMember, ReplyStream> Live { get; } = [];
        public Dictionary<DiscussionMember, CancellationTokenSource> ActiveStops { get; } = [];
        public TaskCompletionSource? QueueResume { get; set; }
        public HashSet<Guid> RemovedPosts { get; } = [];
    }

    /// <summary>The bubble of a reply that is still being written.</summary>
    private sealed class LiveBubble(ReplyStream stream, Control row, MarkdownView view, TextBlock activity, TextBlock waiting, TextBlock steps, Expander? log)
    {
        public ReplyStream Stream { get; } = stream;
        public Control Row { get; } = row;
        public MarkdownView View { get; } = view;
        public TextBlock Activity { get; } = activity;
        public TextBlock Steps { get; } = steps;
        public Expander? Log { get; } = log;
        public Button? Steer { get; init; }
        public Button? StepFile { get; init; }
        public AgentTracePanel? TracePanel { get; init; }
        public TextBlock Waiting { get; } = waiting;
        public DateTime Started { get; } = DateTime.Now;
        public int Version { get; set; } = -1;
    }

    private readonly Dictionary<DiscussionMember, LiveBubble> _live = [];
    private DispatcherTimer? _liveTimer;
    private bool _listPending;
    private bool _stick = true;
    private readonly Button _jump = new() { Content = "↓  New messages", IsVisible = false };

    private readonly Dictionary<Guid, RoomRun> _runs = [];

    // Session list
    // Plain rows instead of a virtualized ListBox: no container recycling while sessions update.
    private readonly StackPanel _roomRows = new() { Spacing = 2 };
    private TextBox? _roomRenameEditor;
    private readonly ScrollViewer _rooms = new() { HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled };
    private readonly Button _newRoom = new() { Content = "+  New discussion", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox _roomSearch = new() { PlaceholderText = "Search sessions and messages" };
    private readonly Button _export = new() { Content = "Export" };
    private readonly Avalonia.Controls.Primitives.ToggleButton _voiceMode = new() { Content = "Voice mode" };

    /// <summary>Raised when a session finishes a run of replies, with the status shown to the user.</summary>
    public event Action<DiscussionRoom, string?>? RunFinished;

    /// <summary>Reads a reply aloud in voice mode. Null hides voice mode.</summary>
    public Func<string, Task>? Speak { get; set; }

    private PromptTemplates Templates => new(Path.Combine(Path.GetDirectoryName(Path.GetFullPath(store.Directory)) ?? store.Directory, "templates.json"));
    private readonly TextBlock _roomsEmpty = new() { Text = "No discussions yet.", Foreground = RailMuted, FontSize = 12, Margin = new Thickness(6, 4) };
    private List<DiscussionRoom> _items = [];
    private DiscussionRoom? _room;
    private bool _switching;

    // Header
    private readonly TextBox _title = new() { FontSize = 18, FontWeight = FontWeight.SemiBold, MaxLength = 80 };
    private readonly ComboBox _codexChat = new() { MinWidth = 240, MaxDropDownHeight = 360 };
    private readonly Button _loadDesktop = new() { Content = "Load Desktop chats" };
    private readonly ComboBox _claudeChat = new() { MinWidth = 240, PlaceholderText = "Choose a Claude chat", MaxDropDownHeight = 360 };
    private readonly Button _loadClaude = new() { Content = "Load Claude chats" };
    private static readonly string[] PermissionNames = ["Ask (no edits or commands)", "Allow file edits", "Allow everything"];
    private readonly ComboBox _claudeRights = new() { ItemsSource = PermissionNames, SelectedIndex = 0, Width = 200 };
    private readonly TextBox _codexSearch = new() { PlaceholderText = "Search Codex chats", Width = 170 };
    private readonly TextBox _claudeSearch = new() { PlaceholderText = "Search Claude chats", Width = 170 };
    private readonly Button _delete = new() { Content = "Delete" };
    private readonly Border _confirm = new() { IsVisible = false };
    private readonly Border _agentToolbar = new() { Classes = { "discussion-header" } };
    private readonly TextBlock _deletePrompt = new()
    {
        TextWrapping = TextWrapping.Wrap, FontSize = 12.5, VerticalAlignment = VerticalAlignment.Center,
        Foreground = TrayvoraTheme.RoleBrush("error-text"),
    };
    private Guid? _pendingRoomDeletion;
    private IReadOnlyList<DesktopChat> _desktopItems = [];
    private IReadOnlyList<ClaudeChat> _claudeItems = [];

    // Messages and composer
    private readonly StackPanel _messages = new() { Name = "DiscussionTimeline", Spacing = 12, Margin = new Thickness(23, 10, 23, 8) };
    private readonly ScrollViewer _scroll = new() { HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled };
    private readonly TextBox _editor = new()
    {
        AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MinHeight = 44, MaxHeight = 160,
        VerticalContentAlignment = VerticalAlignment.Top,
    };
    private readonly Button _send = new() { Content = ComposerIcon(TrayvoraTheme.IconSend) };
    private readonly Button _attachButton = new() { Content = ComposerIcon("\uE723") };
    private ComposerAttachments? _attachments;
    internal ComposerAttachments Attachments => _attachments ??= new ComposerAttachments(
        () => _room is { } room ? AttachmentsFolder(room) : null, () =>
        {
            if (_room is null) NewRoom();
            return _room is not null;
        });

    private string AttachmentsFolder(DiscussionRoom room) => Path.Combine(store.Directory, "attachments", room.Id.ToString("N"));
    internal const double EditorMinHeight = 44, EditorDefaultMaxHeight = 160;
    private readonly Button _pause = new() { Content = "Stop session", IsVisible = false };
    private readonly Button _queuePause = new() { Content = "Pause queue", IsVisible = false };
    private readonly Button _mic = new() { Content = ComposerIcon(TrayvoraTheme.IconMic) };
    private readonly Button _cancelDictation = new() { Content = ComposerIcon("\uE711"), IsVisible = false };
    private readonly ProgressBar _level = new() { Minimum = 0, Maximum = 100, IsVisible = false, Margin = new Thickness(4, 0) };
    private CancellationTokenSource? _dictationStop;
    private CancellationTokenSource? _dictationCancel;
    private Guid? _dictationRoomId;
    private bool _dictationTranscribing;
    private readonly Button _toCodex = TrayvoraTheme.Chip("Codex");
    private readonly Button _toClaude = TrayvoraTheme.Chip("Claude");
    private readonly Button _toBoth = TrayvoraTheme.Chip("Both");
    // Relay toggles: when on, the agent's reply is passed to the other agent (and shown here).
    private readonly Button _relayCodex = RelayToggle(DiscussionMember.Claude);
    private readonly Button _relayClaude = RelayToggle(DiscussionMember.Codex);
    private readonly Button _noRelay = TrayvoraTheme.Chip("Reply to me");
    private bool _relayFromCodex;
    private bool _relayFromClaude;
    private readonly Button _discuss = TrayvoraTheme.Chip("Discuss together");
    private bool _discussTogether;
    private readonly Button _collapse = new();
    private readonly StackPanel _details = new() { Spacing = 12 };
    private static bool _headerCollapsed;

    // Rendering: only the latest page of a session is drawn; older messages load on request.
    private const int PageSize = 60;
    private readonly Dictionary<DiscussionMessage, Control> _rendered = new(ReferenceEqualityComparer.Instance);
    private readonly Button _earlier = new() { HorizontalAlignment = HorizontalAlignment.Center };
    private int _shownFrom;

    // Session files are written in order on a background queue so the UI never waits for the disk.
    private Task _saves = Task.CompletedTask;
    internal Task PendingSaves => _saves;
    private readonly TextBlock _counter = new() { FontSize = 11.5, Foreground = TrayvoraTheme.Faint, VerticalAlignment = VerticalAlignment.Center };
    private readonly TextBlock _status = new() { Foreground = TrayvoraTheme.Muted, FontSize = 12, TextWrapping = TextWrapping.Wrap };
    private DiscussionTarget _target = DiscussionTarget.Codex;

    private static FontFamily IconFont => new("Segoe Fluent Icons, Segoe MDL2 Assets");
    internal enum DiscussionTarget { Codex, Claude, Both }

    private RoomRun? CurrentRun => _room is { } room && _runs.TryGetValue(room.Id, out var run) ? run : null;

    public void Initialize()
    {
        TrayvoraTheme.Primary(_send);
        TrayvoraTheme.StyleControls(_mic);
        _mic.Background = TrayvoraTheme.AccentSoft;
        _mic.Foreground = TrayvoraTheme.Accent;
        _mic.BorderBrush = TrayvoraTheme.Accent;
        _mic.IsVisible = dictate is not null;
        _mic.Click += async (_, _) => await ToggleDictationAsync();
        TrayvoraTheme.DangerButton(_cancelDictation);
        ToolTip.SetTip(_cancelDictation, "Cancel dictation");
        Avalonia.Automation.AutomationProperties.SetName(_cancelDictation, "Cancel dictation");
        _cancelDictation.Click += (_, _) => _dictationCancel?.Cancel();
        UpdateMic();
        ToolTip.SetTip(_send, "Send");
        Avalonia.Automation.AutomationProperties.SetName(_send, "Send");
        TrayvoraTheme.Primary(_newRoom);
        TrayvoraTheme.StyleControls(_pause, _delete, _loadClaude, _loadDesktop, _codexChat, _claudeChat, _codexSearch, _claudeSearch);
        Avalonia.Automation.AutomationProperties.SetName(_codexSearch, "Search Codex chats");
        Avalonia.Automation.AutomationProperties.SetName(_claudeSearch, "Search Claude chats");
        TrayvoraTheme.StyleControls(_claudeRights, _newCodex, _newClaude, _terminal);
        ToolTip.SetTip(_newCodex, "Create a new Codex Desktop chat in the same place Codex puts its own new chats, so it shows up in Codex Desktop after your first message. Right-click to choose a project folder instead.");
        ToolTip.SetTip(_newClaude, "Create a new Claude chat. It uses the folder of this session's new Codex chat (or a new one) and is saved by Claude Code with your first message. Right-click to choose a project folder instead.");
        ToolTip.SetTip(_terminal, "Open interactive Claude Code in this session’s workspace.");
        Avalonia.Automation.AutomationProperties.SetName(_newCodex, "New Codex Desktop chat");
        Avalonia.Automation.AutomationProperties.SetName(_newClaude, "New Claude chat");
        Avalonia.Automation.AutomationProperties.SetName(_terminal, "Open terminal");
        TrayvoraTheme.StyleControls(_claudeRights);
        Avalonia.Automation.AutomationProperties.SetName(_claudeRights, "Claude permissions");
        ToolTip.SetTip(_claudeRights,
            "Trayvora can ask before an MCP tool call. Ask: other tools that require approval are declined. " +
            "Allow file edits: creates and changes files, commands are still refused. Allow everything: any command without asking — use only for trusted tasks.");
        _claudeRights.SelectionChanged += (_, _) =>
        {
            if (_switching || _room is not { } room || _claudeRights.SelectedIndex < 0) return;
            var chosen = (ClaudePermissions)_claudeRights.SelectedIndex;
            if (chosen == room.ClaudePermissions) return;
            room.ClaudePermissions = chosen;
            _ = Persist(room);
            _status.Text = $"Claude in this session: {PermissionNames[_claudeRights.SelectedIndex]}.";
        };
        _codexSearch.TextChanged += (_, _) => FillCodexChoices();
        _claudeSearch.TextChanged += (_, _) => FillClaudeChoices();
        // Enter opens the filtered list.
        _codexSearch.KeyDown += (_, e) => { if (e.Key == Avalonia.Input.Key.Enter) _codexChat.IsDropDownOpen = true; };
        _claudeSearch.KeyDown += (_, e) => { if (e.Key == Avalonia.Input.Key.Enter) _claudeChat.IsDropDownOpen = true; };
        TrayvoraTheme.DangerButton(_pause);
        TrayvoraTheme.Ghost(_queuePause);
        TrayvoraTheme.Ghost(_delete);
        _loadDesktop.IsVisible = desktopChats is not null;
        _editor.Classes.Add("bare");
        _title.Classes.Add("bare");
        _scroll.Content = _messages;
        // Follow new text only while the reader is at the bottom; otherwise offer a jump button.
        _scroll.ScrollChanged += (_, args) =>
        {
            if (args.OffsetDelta.Y == 0) return;
            _stick = _scroll.Offset.Y >= _scroll.Extent.Height - _scroll.Viewport.Height - 48;
            if (_stick) _jump.IsVisible = false;
        };
        TrayvoraTheme.StyleControls(_jump);
        _jump.Classes.Add("chip");
        _jump.HorizontalAlignment = HorizontalAlignment.Center;
        _jump.VerticalAlignment = VerticalAlignment.Bottom;
        _jump.Margin = new Thickness(0, 0, 0, 10);
        _jump.Click += (_, _) => ScrollToEnd(force: true);
        TrayvoraTheme.StyleControls(_earlier);
        TrayvoraTheme.Ghost(_earlier);
        _earlier.Click += (_, _) => ShowEarlier();

        _rooms.Content = _roomRows;
        _newRoom.Click += (_, _) => NewRoom(_selectedFolder);
        ToolTip.SetTip(_editor, "Enter sends or updates the selected agent’s active task · Ctrl+Enter queues a separate message · Shift+Enter starts a new line");
        TrayvoraTheme.StyleControls(_roomSearch, _export, _voiceMode);
        _roomSearch.TextChanged += async (_, _) => await SearchRoomsAsync();
        _export.Click += async (_, _) => await ExportAsync();
        ToolTip.SetTip(_export, "Save this session as a Markdown file");
        ToolTip.SetTip(_voiceMode, "Voice mode: dictated messages are sent at once and replies addressed to you are read aloud.");
        _voiceMode.IsCheckedChanged += (_, _) => _status.Text = _voiceMode.IsChecked == true
            ? "Voice mode on: press the microphone, speak, press it again — the message is sent and replies are read aloud." : "Voice mode off.";
        _send.Click += async (_, _) => await PostAsync();
        _pause.Click += (_, _) => { if (Attachments.Copying) Attachments.CancelCopy(); else CurrentRun?.Cancel.Cancel(); };
        _queuePause.Click += (_, _) =>
        {
            if (CurrentRun is not { } run) return;
            if (run.QueueResume is { } resume)
            {
                run.QueueResume = null;
                resume.TrySetResult();
            }
            else run.QueueResume = new(TaskCreationOptions.RunContinuationsAsynchronously);
            UpdateComposer();
        };
        _delete.Click += (_, _) => { if (_room is { } room) RequestRoomDeletion(room.Id); };
        _toCodex.Click += (_, _) => SetTarget(DiscussionTarget.Codex);
        _toClaude.Click += (_, _) => SetTarget(DiscussionTarget.Claude);
        _toBoth.Click += (_, _) => SetTarget(DiscussionTarget.Both);
        _relayCodex.Click += (_, _) => SelectReplyRoute(DiscussionTarget.Codex, relay: true);
        _relayClaude.Click += (_, _) => SelectReplyRoute(DiscussionTarget.Claude, relay: true);
        _noRelay.Click += (_, _) => SelectReplyRoute(_target);
        _discuss.Click += (_, _) => SelectReplyRoute(_target, discuss: !_discussTogether);
        TrayvoraTheme.StyleControls(_collapse);
        TrayvoraTheme.Ghost(_collapse);
        _collapse.Click += (_, _) => ToggleHeader();
        _title.LostFocus += (_, _) => RenameRoom();
        _title.KeyDown += (_, args) => { if (args.Key == Key.Enter) { args.Handled = true; _editor.Focus(); } };
        _codexChat.SelectionChanged += (_, _) => BindCodex();
        _claudeChat.SelectionChanged += (_, _) => BindClaude();
        _loadDesktop.Click += async (_, _) => await LoadDesktopAsync();
        _newCodex.IsVisible = desktopChats is not null;
        // New chats go where Codex Desktop puts its own chats (…\workspaces\<date>\new-chat-N), so they show up there;
        // "Choose folder…" in the button's menu picks a project folder instead.
        async Task<string?> NewFolderAsync(bool pick, string title, string? start, string? configured)
        {
            if (pick) return await PickFolderAsync(title, configured ?? start);
            if (configured is not null) return configured;
            try { return await Task.Run(() => ChatFolders.CreateNew(ChatFolders.WorkspacesRoot())); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                _status.Text = "Could not create the chat folder: " + error.Message;
                return null;
            }
        }
        async Task NewCodexAsync(bool pick)
        {
            if (_room is not { } room) return;
            var selection = (room.CodexChatId, room.CodexDesktop, room.NewCodexFolder, room.NewCodexBindingId);
            if (await NewFolderAsync(pick, "Folder for the new Codex chat", room.Claude?.Workspace, room.WorkspaceFolder) is not { } folder
                || !_items.Contains(room) || _runs.ContainsKey(room.Id)
                || selection != (room.CodexChatId, room.CodexDesktop, room.NewCodexFolder, room.NewCodexBindingId)) return;
            room.CodexDesktop = true;
            room.CodexChatId = Guid.Empty;
            room.CodexWorkspace = folder;
            room.NewCodexFolder = folder;
            room.NewCodexBindingId = Guid.NewGuid();
            room.CodexBindingOrigin = null;
            room.CodexChatTitle = $"New Codex Desktop chat · {Path.GetFileName(folder)}";
            _ = Persist(room);
            if (ReferenceEquals(room, _room))
            {
                FillCodexChoices();
                UpdateHeader();
                _status.Text = "The Codex Desktop chat is created with your next message to Codex.";
            }
        }
        async Task NewClaudeAsync(bool pick)
        {
            if (_room is not { } room) return;
            var previous = room.Claude;
            // Without a choice Claude shares the folder of this session's new Codex chat, or gets its own new chat folder.
            var folder = !pick && room.NewCodexFolder is { } shared && Directory.Exists(shared) ? shared
                : await NewFolderAsync(pick, "Folder for the new Claude chat", previous?.Workspace ?? room.NewCodexFolder, room.WorkspaceFolder);
            if (folder is null || !_items.Contains(room) || _runs.ContainsKey(room.Id) || room.Claude != previous) return;
            room.Claude = new ClaudeChat(Guid.NewGuid(), folder, $"New Claude chat · {Path.GetFileName(folder)}");
            _ = Persist(room);
            if (ReferenceEquals(room, _room))
            {
                FillClaudeChoices();
                UpdateHeader();
                _status.Text = "The Claude chat is created with your next message to Claude.";
            }
        }
        Avalonia.Controls.Primitives.FlyoutBase ChooseMenu(Func<bool, Task> create) => new MenuFlyout { Items =
        {
            NewMenuItem("New chat", () => create(false)),
            NewMenuItem("Choose folder…", () => create(true)),
        } };
        static MenuItem NewMenuItem(string header, Func<Task> act)
        {
            var item = new MenuItem { Header = header };
            item.Click += async (_, _) => await act();
            return item;
        }
        _newCodex.Click += async (_, _) => await NewCodexAsync(false);
        _newClaude.Click += async (_, _) => await NewClaudeAsync(false);
        _newCodex.ContextFlyout = ChooseMenu(NewCodexAsync);
        _newClaude.ContextFlyout = ChooseMenu(NewClaudeAsync);
        _terminal.Click += (_, _) => OpenCommandConsole(_commandAgent ?? DiscussionMember.Claude);
        _loadClaude.Click += async (_, _) => await LoadClaudeAsync();
        _editor.TextChanged += (_, _) => { UpdateComposer(); DraftChanged(); };
        _editor.AddHandler(KeyDownEvent, async (_, args) =>
        {
            if (args.Key != Key.Enter || args.KeyModifiers.HasFlag(KeyModifiers.Shift)) return;
            args.Handled = true;
            if (!_commandEnterDown) await PostAsync(queueSeparately: args.KeyModifiers.HasFlag(KeyModifiers.Control));
        }, Avalonia.Interactivity.RoutingStrategies.Tunnel);
        KeyDown += (_, args) =>
        {
            if (HandleDiscussionFolderShortcut(args)) args.Handled = true;
            else if (args.Key == Key.F2 && args.KeyModifiers == KeyModifiers.None && !InCommandMode
                && _workbenchPreview is null && _roomRows.IsEffectivelyVisible
                && _room is { } room && FindRoomRow(room.Id) is { } row)
            {
                args.Handled = true;
                StartRename(room.Id, row);
            }
            else if (args.Key == Key.Escape && InCommandMode) { CloseCommandMode(); args.Handled = true; }
            else if (args.Key == Key.Escape && _dictationCancel is { } dictation) { dictation.Cancel(); args.Handled = true; }
            else if (args.Key == Key.Escape) { BackRequested?.Invoke(); args.Handled = true; }
        };

        AddHandler(KeyUpEvent, (_, args) =>
        {
            if (args.Key == Key.F4) _createDiscussionKeyHeld = false;
        }, Avalonia.Interactivity.RoutingStrategies.Tunnel, handledEventsToo: true);
        TrackVisits();
        TrackAgentPresence();
        Content = BuildWorkbench();

        _draftTimer.Tick += (_, _) => FlushDraft();
        SetTarget(DiscussionTarget.Codex);
        _ = ReloadRoomsAsync();
        AttachedToVisualTree += (_, _) => Dispatcher.UIThread.Post(() => _editor.Focus(), DispatcherPriority.Background);
    }

    public Action<string, string?, string?, Func<FileReviewRequest, string?>>? PreviewFile { get; set; }
    internal bool PreciseDeliveryStages { get; set; }
    internal Func<string, Guid, string, CancellationToken, Task<DesktopTurn?>>? CheckRemoteTurn { get; set; }
    public Func<string, Guid, Guid, CancellationToken, Task<DesktopTurn?>>? CheckDelivery { get; set; }

    public async Task<DesktopTurn?> SubmitDesktopDeliveryAsync(DiscussionRoom room, string profile, Func<DesktopDelivery, Task<DesktopTurn?>> submit, Guid? postId = null, ReplyStream? stream = null)
    {
        var delivery = await StartDesktopDeliveryAsync(room, profile, postId, stream);
        return await submit(delivery);
    }

    internal async Task<DesktopDelivery> StartDesktopDeliveryAsync(DiscussionRoom room, string profile, Guid? postId = null, ReplyStream? stream = null)
    {
        var delivery = new DesktopDelivery(profile, room.CodexChatId, Guid.NewGuid());
        if (stream?.DecisionAudience is { } audience && delivery.ThreadId != Guid.Empty)
            stream.DecisionAudience = audience with { Codex = new(delivery.ThreadId, true, profile) };
        var saved = await Append(room, new DiscussionMessage(DiscussionMember.Codex, DiscussionMember.Boss,
            $"Submitting to {room.CodexChatTitle ?? "Codex Desktop"}…", DateTimeOffset.Now, DeliveryId: delivery.Id, DeliveryProfile: delivery.Profile, DeliveryPostId: postId,
            Diff: postId.HasValue ? room.Messages.Find(m => m.PostId == postId)?.Diff : null, DecisionAudience: stream?.DecisionAudience));
        if (!saved)
        {
            room.Messages.RemoveAll(message => message.DeliveryId == delivery.Id);
            _ = Persist(room);
            if (ReferenceEquals(room, _room)) RefreshTimeline(room);
            throw new IOException("Could not save the delivery record. The request was not sent.");
        }
        return delivery;
    }

    internal Task<bool> BindDesktopChatAsync(DiscussionRoom room, DesktopChat chat, DecisionRoute? pending)
    {
        if (room.IsDeleted || chat.Id == Guid.Empty || pending?.PendingChat is null ||
            pending != DecisionRouteFor(room, DiscussionMember.Codex)) return Task.FromResult(false);

        room.CodexChatId = chat.Id;
        room.CodexChatTitle = $"Codex Desktop · {chat.Title}";
        room.CodexWorkspace = chat.Workspace;
        room.NewCodexFolder = null;
        room.NewCodexBindingId = null;
        room.CodexBindingOrigin = pending;
        for (var i = 0; i < room.Messages.Count; i++)
        {
            var message = room.Messages[i];
            var audience = WithRealizedCodexRoute(room, message.DecisionAudience);
            var decision = WithRealizedCodexRoute(room, message.Decision?.Audience);
            if (audience == message.DecisionAudience && decision == message.Decision?.Audience) continue;
            room.Messages[i] = message with
            {
                DecisionAudience = audience,
                Decision = message.Decision is { } request ? request with { Audience = decision } : null,
            };
        }
        if (ReferenceEquals(room, _room))
        {
            FillCodexChoices();
            UpdateHeader();
            RefreshTimeline(room);
        }
        return Persist(room);
    }

    internal Task<bool> RecordDesktopTurnAsync(DiscussionRoom room, Guid delivery, string turn)
    {
        var index = room.Messages.FindIndex(message => message.DeliveryId == delivery);
        return index < 0 ? Task.FromResult(false)
            : ReplaceMessage(room, index, room.Messages[index] with { RemoteTurnId = turn });
    }

    private Task<bool> ReplaceMessage(DiscussionRoom room, int index, DiscussionMessage message)
    {
        var previous = room.Messages[index];
        room.Messages[index] = message;
        if (ReferenceEquals(room, _room) && _rendered.Remove(previous, out var row))
        {
            var position = _messages.Children.IndexOf(row);
            _messages.Children.RemoveAt(position);
            Render(message, scroll: false, insertAt: position);
        }
        RefreshList();
        return Persist(room);
    }

    private void RefreshTimeline(DiscussionRoom room)
    {
        UpdateTimelineDate();
        _messages.Children.Clear();
        _rendered.Clear();
        _live.Clear();
        RenderLatest(room);
        ShowRunState();
        UpdateWorkbenchActivity();
    }

    internal Func<DiscussionRoom, DiscussionMember, string?>? CurrentAgentProfile { get; set; }
    internal bool SupportsLiveInput { get; set; }
    public Action? StopSpeaking { get; set; }
    public bool BusyForUpdate => IsRunning || _dictationStop is not null || _attachments?.Copying == true || !_saves.IsCompleted;
    public bool IsRunning => _runs.Count > 0 || _commandCancel is not null;
    public DiscussionRoom? CurrentRoom => _room;

    /// <summary>Stops every running session (used on shutdown).</summary>
    public void Pause(bool emergency = false)
    {
        FlushDraft();
        _commandCancel?.Cancel();
        _dictationCancel?.Cancel();
        if (Attachments.Copying) Attachments.CancelCopy();
        foreach (var run in _runs.Values.ToArray())
        {
            if (emergency)
                foreach (var stream in run.Live.Values.ToArray()) stream.Abort();
            run.Cancel.Cancel();
        }
    }

    internal async Task StopAndSaveAsync()
    {
        Pause();
        if (IsRunning)
        {
            var idle = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            void CheckIdle() { if (!IsRunning) idle.TrySetResult(); }
            RunningChanged += CheckIdle;
            try
            {
                if (await Task.WhenAny(idle.Task, Task.Delay(TimeSpan.FromSeconds(26))) != idle.Task)
                {
                    Pause(emergency: true);
                    await Task.WhenAny(idle.Task, Task.Delay(TimeSpan.FromSeconds(3)));
                }
            }
            finally { RunningChanged -= CheckIdle; }
        }
        FlushDraft();
        await Task.WhenAny(_saves, Task.Delay(TimeSpan.FromSeconds(3)));
    }

    internal event Action? RunningChanged;


    // "Claude:", "**Claude:**", "**Claude**:", "@Claude:" at the very start of a message.
    private static readonly System.Text.RegularExpressions.Regex Address = new(
        @"^\s*[*_]{0,2}@?(?<name>codex|claude|boss)[*_]{0,2}\s*:[*_]{0,2}",
        System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.CultureInvariant);

    internal static DiscussionMember? Recipient(string text)
    {
        var match = Address.Match(text);
        if (!match.Success || string.IsNullOrWhiteSpace(text[match.Length..])) return null;
        return match.Groups["name"].Value.ToUpperInvariant() switch
        {
            "CODEX" => DiscussionMember.Codex,
            "CLAUDE" => DiscussionMember.Claude,
            _ => DiscussionMember.Boss,
        };
    }

    internal static string StripAddress(string text) =>
        Recipient(text) is null ? text.Trim() : text[Address.Match(text).Length..].Trim();

    /// <summary>Long replies passed between agents are cut so the receiving agent accepts the turn.</summary>
    /// <summary>
    /// The text an agent gets. Up to <see cref="MaxLength"/> characters it goes in the message; a longer one is saved
    /// whole as a .txt file in <paramref name="folder"/> and the agent gets its path, a short preview and an
    /// instruction to read the file, so nothing is cut and the message stays under Codex's per-turn limit.
    /// </summary>
    /// <summary>Which session and chat a failure concerns, for the Error log.</summary>
    internal static string ChatContext(DiscussionRoom room, DiscussionMember agent)
    {
        var chat = agent == DiscussionMember.Claude
            ? room.Claude is { } claude ? $"Claude chat \"{claude.Title}\" ({claude.Id})" : "no Claude chat"
            : room.CodexDesktop ? $"Codex Desktop chat \"{room.CodexChatTitle}\" ({room.CodexChatId})"
            : $"Trayvora Codex chat {room.CodexChatId}";
        return $"session \"{room.Title}\" · {chat}";
    }

    internal static string ForAgent(string text, string folder, string name) => ForAgentWithFile(text, folder, name).Text;

    /// <summary>The text an agent receives and, for a long message, the file holding the whole of it.</summary>
    internal static (string Text, string? File) ForAgentWithFile(string text, string folder, string name)
    {
        if (text.Length <= MaxLength) return (text, null);
        Directory.CreateDirectory(folder);
        var safe = string.Concat(name.Select(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_' ? c : '-'));
        var stem = $"{DateTimeOffset.Now:yyyyMMdd-HHmmss}-{safe}-{Guid.NewGuid():N}";
        var file = Path.Combine(folder, stem[..Math.Min(60, stem.Length)] + ".txt");
        File.WriteAllText(file, text, new System.Text.UTF8Encoding(encoderShouldEmitUTF8Identifier: true));
        var preview = text[..Math.Min(PreviewLength, text.Length)].TrimEnd();
        return ($"[Trayvora: this message is long ({text.Length:N0} characters), so the full text is attached as a file. " +
            $"Read the whole file before you answer: {file}]\n\nBeginning of the message:\n{preview}\n[… continues in the file]", file);
    }

    internal const int PreviewLength = 1500;

    /// <summary>Messages past this size are refused (they would make the session file too large to keep).</summary>
    internal const int MaxTypedLength = 2_000_000;

    /// <summary>Text the agent receives: only this message, labelled with its sender and how to hand off.</summary>
    internal static string Envelope(DiscussionRoom room, DiscussionMember to, DiscussionMember from, string text,
        DiscussionMember? forwardedFrom, bool relay = false, DiscussionPlan? discuss = null)
    {
        // Discussions need the rules of the exchange; everything else goes as plain text to save tokens.
        if (discuss is { } plan)
            return $"[Trayvora session \"{room.Title}\" · message from {from} · discussion]\n{text}\n\n{DiscussInstructions(to, from, plan)}\n{DecisionRequest.Instructions}";
        // Boss's own words go unchanged; Trayvora itself passes replies on, so the agent needs no routing rules.
        if (from == DiscussionMember.Boss && forwardedFrom is null) return text;
        return $"{forwardedFrom ?? from} wrote:\n{text}";
    }

    /// <summary>What the lead and the partner are told at each step of a "discuss with …" request.</summary>
    internal static string DiscussInstructions(DiscussionMember to, DiscussionMember from, DiscussionPlan plan)
    {
        var lead = plan.Lead;
        var partner = plan.Partner;
        var exchanges = plan.ExchangesLeft == 1 ? "1 more exchange" : $"{plan.ExchangesLeft} more exchanges";
        if (to == partner)
            return $"[{lead} is working out a task from Boss and asks for your review. Look into it yourself where needed, then answer {lead}: " +
                   $"point out problems, risks and better options, answer the questions, and say clearly whether you agree with the plan. " +
                   $"Be concise. Your reply goes back to {lead} automatically; {lead} reports the final decision to Boss, so do not address Boss.]";
        if (from == DiscussionMember.Boss)
            return $"[Boss asked you to work this out together with {partner}. You lead the discussion:\n" +
                   $"1. First do your own part: look at the code, files or facts the task mentions and form an opinion.\n" +
                   $"2. Send {partner} your findings, a concrete plan and the questions you want reviewed. Start that reply with \"{partner}:\".\n" +
                   $"3. {partner}'s answer comes back to you. Then decide yourself whether the plan is ready (or the work is done correctly).\n" +
                   $"4. If it is ready, reply to Boss with the final decision and plan. Start with \"Boss:\" and do not write to {partner} again. If not, send {partner} your next question.\n" +
                   $"You can hand the plan to {partner} at most {plan.ExchangesLeft} times.]";
        return plan.ExchangesLeft > 0
            ? $"[{partner}'s answer in your discussion. Think it over and decide yourself: is the plan ready, or is the work done correctly?\n" +
              $"- If yes: reply to Boss with the final decision and plan, starting with \"Boss:\". Do not write to {partner} again.\n" +
              $"- If not: reply to {partner} with your next concrete question or the revised plan, starting with \"{partner}:\" ({exchanges} allowed).]"
            : $"[That was the last exchange with {partner}. Reply to Boss now with the final decision and plan, starting with \"Boss:\". Do not write to {partner}.]";
    }

    // ── Layout ───────────────────────────────────────────────────────────

    private Control BuildSidebar()
    {
        var actions = new DockPanel { Children = { _foldDiscussions, _newRoom } };
        DockPanel.SetDock(_foldDiscussions, Dock.Right);
        _foldDiscussions.Margin = new Thickness(5, 0, 0, 0);
        _foldDiscussions.VerticalAlignment = VerticalAlignment.Center;
        var top = new StackPanel
        {
            Classes = { "discussion-sidebar-top" },
            Children =
            {
                actions,
                BuildSessionSearch(),
                BuildDiscussionHeading(),
                new Border
                {
                    Background = RailSelected, BorderBrush = TrayvoraTheme.WorkspaceOutline, BorderThickness = new Thickness(1),
                    CornerRadius = new CornerRadius(9), Padding = new Thickness(6, 3), Child = _roomsEmpty,
                    [!IsVisibleProperty] = _roomsEmpty.GetObservable(IsVisibleProperty).ToBinding(),
                },
            },
        };
        var footer = new StackPanel
        {
            Spacing = 7,
            Children =
            {
                new Border { Height = 1, Margin = new Thickness(4, 4), Background = TrayvoraTheme.Border },
                _workbenchSettings,
            },
        };
        var grid = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), RowSpacing = 4 };
        Grid.SetRow(_rooms, 1);
        Grid.SetRow(footer, 2);
        grid.Children.AddRange([top, _rooms, footer]);
        return new Border
        {
            Classes = { "discussion-sidebar" },
            Background = TrayvoraTheme.RailFill,
            BorderBrush = TrayvoraTheme.Border,
            ClipToBounds = true,
            Child = grid,
        };
    }

    private static Grid RoomItem()
    {
        var marker = ComposerIcon(TrayvoraTheme.IconChat);
        marker.Foreground = RailMuted;
        var title = new TextBlock
        {
            FontSize = 13, Foreground = RailText,
            VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis,
        };
        Grid.SetColumn(title, 1);
        return new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*"), ColumnSpacing = 8, Children = { marker, title } };
    }

    private static string When(DateTimeOffset time)
    {
        var local = time.ToLocalTime();
        return local.Date == DateTime.Today ? local.ToString("HH:mm")
            : local.Date == DateTime.Today.AddDays(-1) ? "Yesterday"
            : local.ToString("dd.MM.yy");
    }

    private Control BuildHeader()
    {
        var participants = BuildAgentPresence();

        static Control Binding(Control picker, Control load, Control search, Control create) => new WrapPanel
        {
            Orientation = Orientation.Horizontal, ItemSpacing = 6, LineSpacing = 4,
            Children = { search, picker, load, create },
        };
        _codexBindingEditor = Binding(_codexChat, _loadDesktop, _codexSearch, _newCodex);
        var claudePermissions = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 8,
            Children = { new TextBlock { Text = "Claude may", FontSize = 12, Foreground = TrayvoraTheme.Muted, VerticalAlignment = VerticalAlignment.Center }, _claudeRights },
        };
        _claudeBindingEditor = new StackPanel { Spacing = 6, Children = { Binding(_claudeChat, _loadClaude, _claudeSearch, _newClaude), claudePermissions } };
        _sessionOptionsEditor = openTerminal is null ? TrayvoraTheme.Row(_export, _delete) : TrayvoraTheme.Row(_terminal, _export, _delete);
        var summary = TrayvoraTheme.Wrap(_codexBinding, _claudeBinding, _sessionOptions, participants);
        _sessionOptions.Content = TrayvoraTheme.Row(new TextBlock { Text = "Session options" }, BindingChevron());
        foreach (var button in new[] { _codexBinding, _claudeBinding, _sessionOptions })
        {
            button.Classes.Add("chip");
            button.MinHeight = 28;
            button.Padding = new Thickness(9, 3);
            button.CornerRadius = new CornerRadius(6);
        }
        _codexBinding.MaxWidth = _claudeBinding.MaxWidth = 222;
        _details.Spacing = 6;
        _details.Children.AddRange([summary, _codexBindingEditor, _claudeBindingEditor, _sessionOptionsEditor]);
        void OpenEditor(Control? editor)
        {
            var show = editor is not null && !editor.IsVisible;
            foreach (var panel in new[] { _codexBindingEditor, _claudeBindingEditor, _sessionOptionsEditor })
                if (panel is not null) panel.IsVisible = show && ReferenceEquals(panel, editor);
        }
        OpenEditor(null);
        _codexBinding.Click += (_, _) => OpenEditor(_codexBindingEditor);
        _claudeBinding.Click += (_, _) => OpenEditor(_claudeBindingEditor);
        _sessionOptions.Click += (_, _) => OpenEditor(_sessionOptionsEditor);

        var yes = new Button { Content = "Delete session" };
        var no = new Button { Content = "Keep" };
        TrayvoraTheme.DangerButton(yes);
        TrayvoraTheme.StyleControls(no);
        yes.Click += (_, _) => DeleteRoom();
        no.Click += (_, _) => DismissRoomDeletion();
        var confirmGrid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 12 };
        var confirmButtons = TrayvoraTheme.Row(no, yes);
        Grid.SetColumn(confirmButtons, 1);
        confirmGrid.Children.AddRange([_deletePrompt, confirmButtons]);
        _confirm.Background = TrayvoraTheme.RoleBrush("error-bg");
        _confirm.BorderBrush = TrayvoraTheme.RoleBrush("error-border");
        _confirm.BorderThickness = new Thickness(1);
        _confirm.CornerRadius = new CornerRadius(10);
        _confirm.Padding = new Thickness(12, 8);
        _confirm.Margin = new Thickness(14, 4);
        _confirm.Child = confirmGrid;

        _agentToolbar.Background = TrayvoraTheme.Sidebar;
        _agentToolbar.BorderBrush = TrayvoraTheme.Border;
        _agentToolbar.BorderThickness = new Thickness(0, 0, 0, 1);
        _agentToolbar.Child = _details;
        return new StackPanel { Children = { _agentToolbar, _confirm } };
    }

    private void UpdateHeader()
    {
        _agentToolbar.IsVisible = !_headerCollapsed;
        var tip = _headerCollapsed ? "Expand header" : "Collapse header";
        _collapse.Content = ComposerIcon(_headerCollapsed ? "\uE70D" : "\uE70E");
        _openSessionTab.IsVisible = _room is not null;
        ToolTip.SetTip(_collapse, tip);
        Avalonia.Automation.AutomationProperties.SetName(_collapse, tip);
        var codex = _room is { OwnCodexThread: true } ? "Local chat" : _room?.CodexChatTitle;
        UpdateBindingChip(_codexBinding, "Codex", codex);
        UpdateBindingChip(_claudeBinding, "Claude", _room?.Claude?.Title);
        if (_room is { } current && _contextPage == "brief") UpdateBriefReceipts(current);
        UpdateExplorerWorkspace();
        RefreshAgentPresence();
    }

    private static void UpdateBindingChip(Button button, string agent, string? title)
    {
        var label = string.IsNullOrWhiteSpace(title) ? agent : $"{agent} · {title}";
        var logo = ComposerIcon(agent == "Codex" ? TrayvoraTheme.IconSpark : "\uE945");
        logo.Foreground = agent == "Codex" ? TrayvoraTheme.CodexColor : TrayvoraTheme.ClaudeColor;
        var caption = new TextBlock
        {
            Text = label, TextTrimming = TextTrimming.CharacterEllipsis, FontSize = 12,
            VerticalAlignment = VerticalAlignment.Center,
        };
        var chevron = BindingChevron();
        Grid.SetColumn(caption, 1);
        Grid.SetColumn(chevron, 2);
        var layout = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"), ColumnSpacing = 6,
            Children = { logo, caption, chevron },
        };
        button.Content = layout;
        ToolTip.SetTip(button, title is null ? $"Choose {agent} chat" : label);
        Avalonia.Automation.AutomationProperties.SetName(button, $"Configure {agent} chat");
    }

    private Control BuildComposer()
    {
        static WrapPanel Wrap(params Control[] controls)
        {
            var row = new WrapPanel { Orientation = Orientation.Horizontal, ItemSpacing = 6, LineSpacing = 6 };
            row.Children.AddRange(controls);
            return row;
        }

        static TextBlock Label(string text) => new()
        {
            Text = text, Foreground = TrayvoraTheme.Muted, FontSize = 12,
            VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 4, 0),
        };

        static Control RouteGroup(string label, params Control[] controls)
        {
            var buttons = Wrap(controls);
            Grid.SetColumn(buttons, 1);
            return new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*"), ColumnSpacing = 6, Children = { Label(label), buttons } };
        }

        var audioTools = new Button { Content = "Audio tools", IsVisible = _showAudioTools is not null };
        TrayvoraTheme.Ghost(audioTools);
        audioTools.Click += (_, _) => _showAudioTools?.Invoke(audioTools);
        WithWorkbenchIcon(audioTools, "\uE9D9");
        var routing = Wrap(
            RouteGroup("Send to", _toCodex, _toClaude, _toBoth),
            RouteGroup("Then", _noRelay, _relayCodex, _relayClaude, _discuss, RelayHint()));
        var routeBar = new DockPanel { Children = { audioTools, routing } };
        DockPanel.SetDock(audioTools, Dock.Right);
        audioTools.HorizontalAlignment = HorizontalAlignment.Right;
        routeBar.SizeChanged += (_, args) => DockPanel.SetDock(audioTools, args.NewSize.Width < 570 ? Dock.Bottom : Dock.Right);

        var templates = Templates.Button(() => _editor.Text, text => PromptTemplates.InsertInto(_editor, text));
        templates.Classes.Remove("round");
        TrayvoraTheme.Ghost(templates);
        TrayvoraTheme.Ghost(_attachButton);
        ToolTip.SetTip(_attachButton, "Attach files, drop them into the chat, or paste a picture with Ctrl+V");
        Avalonia.Automation.AutomationProperties.SetName(_attachButton, "Attach files");
        _attachButton.Click += async (_, _) => await ChooseAttachmentsAsync();
        Attachments.Problem += problem => _status.Text = problem;
        Attachments.Changed += () => { UpdateComposer(); DraftChanged(); };
        Attachments.OpenPreview += path =>
        {
            var room = _room;
            if (room is null) return;
            var folder = AttachmentsFolder(room);
            ShowWorkbenchPreview(path, folder, folder, room, literalPath: true);
        };
        Attachments.HandlePaste(_editor);

        _voiceMode.IsVisible = dictate is not null;
        _voiceMode.Classes.Add("voice-mode");
        _voiceMode.VerticalAlignment = VerticalAlignment.Center;
        _voiceMode.FontSize = 11.5;
        _voiceMode.Padding = new Thickness(10, 3);
        foreach (var button in new[] { _attachButton, _mic, _cancelDictation, templates, _send })
        {
            button.Width = button.Height = button.MinHeight = 34;
            button.Padding = new Thickness(0);
            button.CornerRadius = new CornerRadius(8);
        }

        var submit = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { _counter, _send } };
        DockPanel.SetDock(submit, Dock.Right);
        var actions = new DockPanel
        {
            Margin = new Thickness(12, 0, 12, 0),
            Children = { submit, Wrap(_attachButton, templates, _mic, _cancelDictation, _voiceMode) },
        };
        _editor.Margin = new Thickness(12, 0);
        var routingBar = new Border
        {
            Background = TrayvoraTheme.Sidebar, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 1, 0, 0),
            Padding = new Thickness(11, 6), Child = routeBar,
        };
        var messageInput = new StackPanel
        {
            Spacing = 6,
            Children = { ResizeGrip(), Attachments.Chips, _editor, _level, actions, routingBar },
        };
        var commandInput = BuildCommandInput(messageInput);
        var inputModeBar = new Border
        {
            BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 0, 0, 1),
            Padding = new Thickness(0, 0, 0, 4), Child = BuildInputModes(),
        };
        var box = new Border
        {
            Background = TrayvoraTheme.Surface,
            BorderBrush = TrayvoraTheme.WorkspaceOutline,
            BorderThickness = new Thickness(1),
            ClipToBounds = true,
            Classes = { "discussion-composer" },
            Padding = new Thickness(0, 6, 0, 0),
            Child = new StackPanel { Spacing = 5, Children = { inputModeBar, messageInput, commandInput } },
        };
        _editor.GotFocus += (_, _) => box.BorderBrush = TrayvoraTheme.Accent;
        _editor.LostFocus += (_, _) => box.BorderBrush = TrayvoraTheme.WorkspaceOutline;
        _commandInput.GotFocus += (_, _) => box.BorderBrush = TrayvoraTheme.Accent;
        _commandInput.LostFocus += (_, _) => box.BorderBrush = TrayvoraTheme.WorkspaceOutline;
        Attachments.AcceptDrops(this, on => box.BorderBrush = on || _editor.IsFocused || _commandInput.IsFocused
            ? TrayvoraTheme.Accent : TrayvoraTheme.WorkspaceOutline);
        return new Border
        {
            Padding = new Thickness(20, 6, 20, 16),
            Child = new StackPanel { Spacing = 6, Children = { _status, box } },
        };
    }

    /// <summary>A handle above the text box: drag it up or down to make the box taller or shorter; double-click resets.</summary>
    private Control ResizeGrip()
    {
        var grip = new Border
        {
            Height = 10, Margin = new Thickness(0, -6, 0, -4), Background = Brushes.Transparent,
            Cursor = new Cursor(StandardCursorType.SizeNorthSouth),
            Child = new Border { Width = 36, Height = 4, CornerRadius = new CornerRadius(2), Background = TrayvoraTheme.Border, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center },
        };
        ToolTip.SetTip(grip, "Drag to resize the text box · double-click to reset");
        double? startY = null;
        double startHeight = 0;
        grip.PointerPressed += (_, args) =>
        {
            if (!args.GetCurrentPoint(grip).Properties.IsLeftButtonPressed) return;
            if (args.ClickCount == 2)
            {
                _editor.Height = double.NaN;
                _editor.MaxHeight = EditorDefaultMaxHeight;
                startY = null;
                args.Handled = true;
                return;
            }
            startY = args.GetPosition(this).Y;
            startHeight = _editor.Bounds.Height;
            args.Pointer.Capture(grip);
            args.Handled = true;
        };
        grip.PointerMoved += (_, args) =>
        {
            if (startY is not { } from) return;
            var limit = Math.Max(EditorMinHeight, Bounds.Height * 0.65);
            var height = EditorHeight(startHeight, from - args.GetPosition(this).Y, limit);
            _editor.MaxHeight = double.PositiveInfinity;
            _editor.Height = height;
        };
        grip.PointerReleased += (_, args) => { startY = null; args.Pointer.Capture(null); };
        grip.PointerCaptureLost += (_, _) => startY = null;
        return grip;
    }

    /// <summary>The new text box height after dragging <paramref name="up"/> pixels upwards, kept between the minimum and <paramref name="limit"/>.</summary>
    internal static double EditorHeight(double start, double up, double limit) => Math.Clamp(start + up, EditorMinHeight, Math.Max(EditorMinHeight, limit));

    private async Task ChooseAttachmentsAsync()
    {
        if (TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage) return;
        var origin = _room;
        var files = await storage.OpenFilePickerAsync(new Avalonia.Platform.Storage.FilePickerOpenOptions { Title = "Attach files", AllowMultiple = true });
        if (!ReferenceEquals(origin, _room)) return;
        await Attachments.AddFilesAsync(files.Select(file => Avalonia.Platform.Storage.StorageProviderExtensions.TryGetLocalPath(file)).OfType<string>());
    }

    // ── Sessions ─────────────────────────────────────────────────────────

    private async Task ReloadRoomsAsync()
    {
        IsEnabled = false;
        try { _items = await Task.Run(store.ListHeaders); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            _items = [];
            _status.Text = "Could not read saved sessions.";
        }
        try { _folderLayout = await Task.Run(store.ReadFolders); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or InvalidDataException or System.Text.Json.JsonException)
        {
            _folderLayoutAvailable = false;
            ErrorLog.Write(error, "Reading discussion folders");
            ShowFolderStatus("Could not read discussion folders.");
        }
        await OpenSavedAsync(_items.FirstOrDefault());
        IsEnabled = true;
    }

    /// <summary>Rebuilds the session list once after a burst of changes.</summary>
    private void RefreshList()
    {
        if (_listPending) return;
        _listPending = true;
        Dispatcher.UIThread.Post(() =>
        {
            _listPending = false;
            RefreshListNow();
        }, DispatcherPriority.Background);
    }

    private HashSet<Guid> _searchHits = [];
    private int _searchVersion;
    private async Task SearchRoomsAsync()
    {
        var version = ++_searchVersion;
        var query = _roomSearch.Text?.Trim();
        _searchHits = [];
        RefreshList();
        if (string.IsNullOrEmpty(query)) return;
        await Task.Delay(180);
        if (version != _searchVersion) return;
        var ids = _items.Where(room => room.IndexedPreview is not null).Select(room => room.Id).ToArray();
        var hits = await Task.Run(() =>
        {
            var found = new HashSet<Guid>();
            foreach (var id in ids)
            {
                if (Volatile.Read(ref _searchVersion) != version) break;
                try { if (RoomMatches(store.ReadRoom(id), query)) found.Add(id); }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException)
                { ErrorLog.Write(error, "Searching sessions"); }
            }
            return found;
        });
        if (version == _searchVersion) { _searchHits = hits; RefreshList(); }
    }

    /// <summary>A session matches a search by its title or the text of any message.</summary>
    internal static bool RoomMatches(DiscussionRoom room, string? query) =>
        string.IsNullOrWhiteSpace(query) || Matches(room.Title, query)
        || room.Messages.Any(message => message.Text.Contains(query.Trim(), StringComparison.CurrentCultureIgnoreCase));

    /// <summary>The session as Markdown: title, bindings, then every message with sender, recipient and time.</summary>
    internal static string ToMarkdown(DiscussionRoom room)
    {
        var text = new System.Text.StringBuilder();
        text.Append("# ").AppendLine(room.Title).AppendLine();
        text.AppendLine($"- Created: {room.Created.ToLocalTime():g}");
        if (room.CodexChatTitle is { } codex) text.AppendLine($"- Codex chat: {codex}");
        if (room.Claude is { } claude) text.AppendLine($"- Claude session: {claude.Title}");
        foreach (var message in room.Messages)
        {
            if (message.Command is not null)
            {
                text.AppendLine().AppendLine($"## {CommandTitle(message)}").AppendLine().AppendLine(message.Text);
                continue;
            }
            var to = message.To is { } target ? $" → {target}" : message.Sender == DiscussionMember.Boss ? " → Both" : "";
            var flags = message.Failed ? " (did not answer)" : message.Interrupted ? " (interrupted)" : message.ForwardedFrom is { } from ? $" (forwarded from {from})" : "";
            text.AppendLine().AppendLine($"## {message.Sender}{to}{flags} · {message.Time.ToLocalTime():g}").AppendLine().AppendLine(message.Text.TrimEnd());
        }
        return text.ToString();
    }

    private async Task ExportAsync()
    {
        if (_room is not { } room || TopLevel.GetTopLevel(this)?.StorageProvider is not { } storage) return;
        var name = string.Concat(room.Title.Select(c => Path.GetInvalidFileNameChars().Contains(c) ? '_' : c)).Trim();
        var file = await storage.SaveFilePickerAsync(new Avalonia.Platform.Storage.FilePickerSaveOptions
        {
            Title = "Export session", SuggestedFileName = (name.Length == 0 ? "session" : name) + ".md", DefaultExtension = "md",
            FileTypeChoices = [new Avalonia.Platform.Storage.FilePickerFileType("Markdown") { Patterns = ["*.md"] }, new Avalonia.Platform.Storage.FilePickerFileType("Text") { Patterns = ["*.txt"] }],
        });
        if (file is null) return;
        try
        {
            await using var stream = await file.OpenWriteAsync();
            stream.SetLength(0);
            await using var writer = new StreamWriter(stream, new System.Text.UTF8Encoding(false));
            await writer.WriteAsync(ToMarkdown(room));
            _status.Text = $"Exported to {file.Name}.";
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { _status.Text = "Could not save the file."; }
    }

    private void RefreshListNow()
    {
        if (_roomRenameEditor is not null) return;
        _items = _items.OrderByDescending(room => room.Updated).ToList();
        var query = _roomSearch.Text?.Trim() ?? "";
        var ordered = VisibleDiscussionRows(query).ToArray();
        var visibleKeys = ordered.Select(entry => entry.Key).ToHashSet();
        _selectedDiscussionRows?.IntersectWith(visibleKeys);
        ClearDiscussionMoveOutTargets();
        var rows = _roomRows.Children;
        foreach (var row in rows.OfType<DiscussionSidebarRow>().Where(row => !visibleKeys.Contains(row.Key)).ToArray())
            rows.Remove(row);

        // Retain the rows during updates so menus, keyboard focus and drag targets keep working.
        var existing = rows.OfType<DiscussionSidebarRow>().ToDictionary(row => row.Key);
        var folderCounts = _items.ToLookup(room => _folderLayout.FolderOf(room.Id));
        for (var i = 0; i < ordered.Length; i++)
        {
            var (key, depth, room) = ordered[i];
            if (!existing.TryGetValue(key, out var row))
            {
                row = key.IsFolder ? CreateFolderRow(key.Id) : CreateRoomRow(key.Id);
                rows.Insert(i, row);
            }
            else if (!ReferenceEquals(rows[i], row))
            {
                rows.Move(rows.IndexOf(row), i);
            }

            row.Depth = depth;
            row.Margin = new Thickness(Math.Min(depth, 6) * 12, 0, 0, 0);
            if (room is not null) UpdateRoomRow(row.Primary, room);
            else UpdateFolderRow(row.Primary, key.Id, query.Length > 0, folderCounts[key.Id].Count());
        }
        _roomsEmpty.IsVisible = _items.Count == 0 && _folderLayout.Folders.Count == 0;
        if (_discussionDrag is { } drag) ShowDiscussionMoveOutTargets(drag.Rows);
    }

    private void UpdateRoomRow(Button row, DiscussionRoom room)
    {
        var selected = ReferenceEquals(room, _room);
        var content = (Grid)row.Content!;
        ((TextBlock)content.Children[0]).Foreground = _runs.ContainsKey(room.Id) ? TrayvoraTheme.Warning : selected ? RailAccent : RailMuted;
        ((TextBlock)content.Children[1]).Text = room.Title;
        ToolTip.SetTip(row, room.Title + " · " + When(room.Updated) + "\n" + room.Preview);
        TrayvoraTheme.SetSelected(row, _selectedDiscussionRows?.Contains(new(room.Id, IsFolder: false)) ?? selected);
        Avalonia.Automation.AutomationProperties.SetName(row, room.Title);
    }

    private IEnumerable<Button> DiscussionRowButtons() =>
        _roomRows.Children.OfType<DiscussionSidebarRow>().Select(row => row.Primary);

    private Button? FindDiscussionRow(DiscussionRowKey key) =>
        _roomRows.Children.OfType<DiscussionSidebarRow>().FirstOrDefault(row => row.Key == key)?.Primary;

    private Button? FindRoomRow(Guid id) => FindDiscussionRow(new(id, IsFolder: false));

    private DiscussionSidebarRow CreateRoomRow(Guid id)
    {
        var key = new DiscussionRowKey(id, IsFolder: false);
        var row = new Button { Tag = key, Content = RoomItem(), HorizontalContentAlignment = HorizontalAlignment.Stretch };
        RailButton(row);
        row.Click += async (_, _) =>
        {
            SelectSingleDiscussionRow(key);
            if (_items.Find(room => room.Id == id) is { } room && !ReferenceEquals(room, _room))
                await OpenSavedAsync(room);
        };
        var rename = new MenuItem { Header = "Rename", InputGesture = new KeyGesture(Key.F2) };
        rename.Click += (_, _) => StartRename(id, row);
        var menu = new MenuFlyout { Items = { rename } };
        AddMoveMenu(menu, key);
        var delete = new MenuItem { Header = "Delete discussion", Foreground = TrayvoraTheme.Danger };
        delete.Click += (_, _) => RequestRoomDeletion(id);
        menu.Items.Add(delete);
        row.ContextFlyout = menu;
        ConfigureDiscussionRowInput(row, key);
        row.KeyDown += (_, args) =>
        {
            if (args.Key != Key.F2 || args.KeyModifiers != KeyModifiers.None) return;
            args.Handled = true;
            StartRename(id, row);
        };
        var container = new DiscussionSidebarRow(row, "Delete discussion");
        container.Delete.Click += (_, _) => RequestRoomDeletion(id);
        return container;
    }

    private void NewRoom(Guid folder = default)
    {
        if (_deletingDiscussionFolder || folder != Guid.Empty && _folderEdit is not null) return;
        try
        {
            var room = store.Create(defaultClaude());
            _items.Insert(0, room);
            if (folder != Guid.Empty && !MoveDiscussion(new(room.Id, IsFolder: false), folder))
                ShowFolderStatus("The discussion was created at the root. Its folder could not be saved.");
            SelectSingleDiscussionRow(new(room.Id, IsFolder: false));
            if (_room is null) room.Draft = ReadDraft();
            Open(room);
            if (room.Draft is { } draft && (draft.Text.Length > 0 || draft.Files.Length > 0)) DraftChanged();
            RefreshList();
            _title.Focus();
            _title.SelectAll();
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        { _status.Text = "Could not create a session. Check access to the settings folder."; }
    }

    private int _openVersion;
    private async Task OpenSavedAsync(DiscussionRoom? row)
    {
        var opening = ++_openVersion;
        if (row?.IndexedPreview is null) { Open(row); return; }
        try
        {
            var full = await Task.Run(() => store.ReadRoom(row.Id));
            var index = _items.IndexOf(row);
            if (opening != _openVersion || index < 0) return;
            _items[index] = full;
            RecoverUnsent(full);
            Open(full);
        }
        catch (Exception error) { _status.Text = error.Message; }
    }

    private readonly DispatcherTimer _draftTimer = new() { Interval = TimeSpan.FromMilliseconds(400) };
    private bool _restoringDraft;

    private DiffComment? _draftDiff;
    private DiffComment? MatchingDiff(string text) => _draftDiff is { } diff && text.Contains(diff.Label, StringComparison.Ordinal) ? diff : null;
    private DiscussionDraft ReadDraft() => new(_editor.Text ?? "", Attachments.Files.ToArray(), _target, _relayFromCodex, _relayFromClaude, _discussTogether, MatchingDiff(_editor.Text ?? ""));

    private void DraftChanged()
    {
        if (_restoringDraft || _room is not { } room) return;
        room.Draft = ReadDraft();
        _draftTimer.Stop();
        _draftTimer.Start();
    }

    private void FlushDraft()
    {
        if (!_draftTimer.IsEnabled) return;
        _draftTimer.Stop();
        if (_room is { } room && _items.Contains(room)) _ = Persist(room);
    }

    private void Open(DiscussionRoom? room)
    {
        CloseWorkbenchPreview(restoreFocus: false);
        _openVersion++;
        CloseCommandMode();
        FlushDraft();
        _room = room;
        _selectedFolder = room is null ? Guid.Empty : _folderLayout.FolderOf(room.Id);
        StartVisit(room);
        foreach (var panel in new[] { _codexBindingEditor, _claudeBindingEditor, _sessionOptionsEditor })
            if (panel is not null) panel.IsVisible = false;
        _restoringDraft = true;
        try
        {
            var draft = room?.Draft;
            _draftDiff = draft?.Diff;
            _editor.Text = draft?.Text ?? "";
            Attachments.Restore(draft?.Files ?? []);
            _relayFromCodex = draft?.RelayCodex ?? false;
            _relayFromClaude = draft?.RelayClaude ?? false;
            _discussTogether = draft?.Discuss ?? false;
            SetTarget(draft?.To ?? DiscussionTarget.Codex);
        }
        finally { _restoringDraft = false; }
        DismissRoomDeletion();
        _status.Text = "";
        _live.Clear();
        _messages.Children.Clear();
        _rendered.Clear();
        _title.Text = room?.Title ?? "Discussions";
        UpdateTimelineDate();
        UpdateHeader();
        _title.IsReadOnly = room is null;
        _title.Focusable = _title.IsHitTestVisible = room is not null;
        RefreshList();
        FillCodexChoices();
        FillClaudeChoices();
        if (room is null || room.Messages.Count == 0) ShowEmptyState();
        else RenderLatest(room);
        ShowRunState();
        if (room?.Messages.Count > 0) ScrollToEnd(force: true);
        else _scroll.Offset = default;
        if (room is not null) _ = RecoverSavedDesktopRepliesAsync(room);
    }

    private void RenderLatest(DiscussionRoom room)
    {
        _shownFrom = Math.Max(0, room.Messages.Count - PageSize);
        UpdateEarlier();
        for (var index = _shownFrom; index < room.Messages.Count; index++) Render(room.Messages[index], scroll: false);
    }

    private void UpdateEarlier()
    {
        _messages.Children.Remove(_earlier);
        if (_shownFrom <= 0) return;
        _earlier.Content = $"Show earlier messages ({_shownFrom:N0})";
        _messages.Children.Insert(0, _earlier);
    }

    private void ShowEarlier()
    {
        if (_room is not { } room || _shownFrom <= 0) return;
        var from = Math.Max(0, _shownFrom - PageSize);
        var insertAt = _messages.Children.IndexOf(_earlier) + 1;
        for (var index = from; index < _shownFrom; index++, insertAt++)
            Render(room.Messages[index], scroll: false, insertAt: insertAt);
        _shownFrom = from;
        UpdateEarlier();
    }

    private sealed class RecoveredReply(Guid roomId, Guid delivery, DiscussionMessage replacement, bool append)
    {
        public Guid RoomId { get; } = roomId;
        public bool Saved { get; set; }

        public void Apply(DiscussionRoom room)
        {
            var index = room.Messages.FindIndex(message => message.DeliveryId == delivery);
            if (index < 0) return;
            if (room.Messages[index].DeliveryPostId is { } postId &&
                room.Messages.FindIndex(message => message.PostId == postId) is var post && post >= 0)
            {
                var accepted = room.Messages[post];
                room.Messages[post] = accepted with { UnconfirmedFor = accepted.UnconfirmedFor & ~DeliveryRecipients.Codex };
            }
            if (append)
            {
                room.Messages.RemoveAt(index);
                room.Messages.Add(replacement);
                if (room.Updated < replacement.Time) room.Updated = replacement.Time;
            }
            else room.Messages[index] = replacement;
        }
    }

    private readonly Dictionary<Guid, RecoveredReply> _replyWrites = [];
    private readonly HashSet<Guid> _replyChecks = [];

    private async Task<bool> CommitDesktopReplyAsync(DiscussionRoom room, Guid delivery, DiscussionMessage replacement, bool append = false, bool preserveReply = false)
    {
        if (room.IsDeleted) return false;
        var recovery = new RecoveredReply(room.Id, delivery, replacement, append);
        if (!_replyWrites.TryAdd(delivery, recovery)) return false;
        try
        {
            if (!await Persist(room, recovery, preserveReply) || room.IsDeleted) return false;
            recovery.Apply(room);
            if (ReferenceEquals(room, _room)) RefreshTimeline(room);
            RefreshList();
            return true;
        }
        finally { _replyWrites.Remove(delivery); }
    }

    private Task<bool> Persist(DiscussionRoom room, RecoveredReply? recovery = null, bool preserveReply = false)
    {
        // Writes already queued run before deletion. A late continuation must never enqueue a write after it.
        if (room.IsDeleted) return Task.FromResult(false);
        var snapshot = new DiscussionRoom
        {
            Id = room.Id, Title = room.Title, Created = room.Created, Updated = room.Updated,
            CodexChatId = room.CodexChatId, CodexDesktop = room.CodexDesktop, CodexChatTitle = room.CodexChatTitle,
            ClaudeEffort = room.ClaudeEffort, ClaudeModel = room.ClaudeModel,
            Brief = room.Brief, BriefVersion = room.BriefVersion, ClaudeBrief = room.ClaudeBrief, CodexBrief = room.CodexBrief,
            ParentRoom = room.ParentRoom, AsideAgent = room.AsideAgent, LastViewed = room.LastViewed,
            Claude = room.Claude, Draft = room.Draft, Messages = [.. room.Messages],
            ClaudePermissions = room.ClaudePermissions, NewCodexFolder = room.NewCodexFolder, CodexWorkspace = room.CodexWorkspace,
            NewCodexBindingId = room.NewCodexBindingId, CodexBindingOrigin = room.CodexBindingOrigin, WorkspaceFolder = room.WorkspaceFolder,
        };
        // Later snapshots may be queued before a successful recovery reaches the UI. Apply the same
        // committed change to those snapshots so a draft or another agent's reply cannot restore the marker.
        var pending = _replyWrites.Values.Where(write => write.RoomId == room.Id).ToArray();
        return Enqueue(() =>
        {
            foreach (var previous in pending)
                if (previous.Saved) previous.Apply(snapshot);
            recovery?.Apply(snapshot);
            store.Save(snapshot, preserveReply);
            if (recovery is not null) recovery.Saved = true;
        }, recovery is null ? "Could not save this session. Check access to the settings folder." : null);
    }

    private Task<bool> Enqueue(Action write, string? failure)
    {
        var result = _saves.ContinueWith(_ =>
        {
            try { write(); return true; }
            catch (Exception error)
            {
                // Never silent: the reason goes to the Error log and the window says the session was not saved.
                ErrorLog.Write(error, "Sessions · save");
                if (failure is not null) Dispatcher.UIThread.Post(() => _status.Text = failure);
                return false;
            }
        }, CancellationToken.None, TaskContinuationOptions.None, TaskScheduler.Default);
        _saves = result;
        return result;
    }

    /// <summary>Turns a session row into a text box: Enter or leaving it saves the name, Escape keeps the old one.</summary>
    private async void StartRename(Guid id, Button row)
    {
        if (row.Parent is not DiscussionSidebarRow container || _folderEdit is not null || _roomRenameEditor is not null ||
            _items.Find(item => item.Id == id) is not { } room) return;
        if (room.IndexedPreview is not null)
        {
            try
            {
                var full = await Task.Run(() => store.ReadRoom(room.Id));
                var i = _items.IndexOf(room);
                if (i < 0 || _folderEdit is not null || _roomRenameEditor is not null || !_roomRows.Children.Contains(container)) return;
                _items[i] = room = full;
            }
            catch (Exception error) { _status.Text = error.Message; return; }
        }
        var index = _roomRows.Children.IndexOf(container);
        if (index < 0) return;
        var box = new TextBox { Text = room.Title, MaxLength = 120, MinWidth = 120, Margin = container.Margin };
        TrayvoraTheme.StyleControls(box);
        Avalonia.Automation.AutomationProperties.SetName(box, "Session name");
        var done = false;
        void Finish(bool save, bool restoreFocus)
        {
            if (done) return;
            done = true;
            _roomRenameEditor = null;
            var title = (box.Text ?? "").Trim();
            if (save && title.Length > 0 && title != room.Title)
            {
                room.Title = title;
                _ = Persist(room);
                if (ReferenceEquals(room, _room)) _title.Text = title;
            }
            var editorIndex = _roomRows.Children.IndexOf(box);
            if (editorIndex >= 0) _roomRows.Children[editorIndex] = container;
            RefreshListNow();
            if (restoreFocus && _roomRows.Children.Contains(container)) row.Focus();
        }
        box.KeyDown += (_, args) =>
        {
            if (args.Key == Key.Enter) { args.Handled = true; Finish(true, restoreFocus: true); }
            else if (args.Key == Key.Escape) { args.Handled = true; Finish(false, restoreFocus: true); }
        };
        box.LostFocus += (_, _) => Finish(true, restoreFocus: false);
        // Swap the row for the box so Enter and Space are handled by the text editor.
        _roomRenameEditor = box;
        _roomRows.Children[index] = box;
        Dispatcher.UIThread.Post(() => { if (box.Focus()) box.SelectAll(); }, DispatcherPriority.Input);
    }

    private void RenameRoom()
    {
        if (_room is not { } room) return;
        var title = (_title.Text ?? "").Trim();
        if (title.Length == 0) { _title.Text = room.Title; return; }
        if (title == room.Title) return;
        room.Title = title;
        _ = Persist(room);
        RefreshList();
    }

    private bool CanDeleteRoom(DiscussionRoom room) =>
        !room.IsDeleted && !_deletingDiscussionFolder && _folderEdit is null && _roomRenameEditor is null &&
        !_runs.ContainsKey(room.Id) && _commandRoomId != room.Id && _dictationRoomId != room.Id &&
        !Attachments.CopyingInto(AttachmentsFolder(room));

    private void RequestRoomDeletion(Guid id)
    {
        if (_items.Find(item => item.Id == id) is not { } room) return;
        if (!CanDeleteRoom(room))
        {
            _status.Text = "Finish or stop activity in this discussion before deleting it.";
            return;
        }

        var folderId = _folderLayout.FolderOf(id);
        var title = folderId == Guid.Empty ? room.Title : _folderLayout.FolderPath(folderId) + " / " + room.Title;
        _pendingRoomDeletion = id;
        _deletePrompt.Text = string.Format(UiLanguage.T("Delete “{0}” and its saved messages? The Codex and Claude chats themselves are kept."), title);
        _confirm.IsVisible = true;
    }

    private void DismissRoomDeletion()
    {
        _pendingRoomDeletion = null;
        _confirm.IsVisible = false;
    }

    private void DeleteRoom()
    {
        var id = _pendingRoomDeletion;
        DismissRoomDeletion();
        if (_items.Find(item => item.Id == id) is not { } room) return;
        if (!CanDeleteRoom(room))
        {
            _status.Text = "Finish or stop activity in this discussion before deleting it.";
            return;
        }

        room.IsDeleted = true;
        _items.Remove(room);
        _ = Enqueue(() => store.Delete(room.Id), "Could not delete this session.");
        RefreshList();
        if (ReferenceEquals(_room, room)) _ = OpenSavedAsync(_items.FirstOrDefault());
    }

    // ── Bindings ─────────────────────────────────────────────────────────

    private void FillCodexChoices()
    {
        _switching = true;
        try
        {
            if (_room is not { } room) { _codexChat.ItemsSource = null; return; }
            var options = new List<CodexChatOption> { new(room.Id, OwnThreadTitle, false) };
            try { options.AddRange(codexChats().Select(chat => new CodexChatOption(chat.Id, $"Trayvora · {chat.Title}", false))); }
            catch (Exception) { }
            options.AddRange(_desktopItems.Select(chat => new CodexChatOption(chat.Id, $"Codex Desktop · {chat.Title}", true)));
            var selected = options.FirstOrDefault(option => option.Id == room.CodexChatId && option.Desktop == room.CodexDesktop);
            if (selected is not null && selected.Id != room.Id && selected.Title != room.CodexChatTitle)
            {
                room.CodexChatTitle = selected.Title;
                _ = Persist(room);
            }
            options = options.Where(option => option == selected || Matches(option.Title, _codexSearch.Text) || option.Id.ToString().Equals(_codexSearch.Text?.Trim(), StringComparison.OrdinalIgnoreCase)).ToList();
            if (selected is null)
            {
                selected = new CodexChatOption(room.CodexChatId,
                    room.CodexChatTitle ?? (room.CodexDesktop ? "Codex Desktop chat" : "Saved Codex chat"), room.CodexDesktop);
                options.Insert(1, selected);
            }
            _codexChat.ItemsSource = options;
            _codexChat.SelectedItem = selected;
        }
        finally { _switching = false; }
    }

    /// <summary>Search by title: every word must appear, in any order and case.</summary>
    internal static bool Matches(string title, string? query) =>
        string.IsNullOrWhiteSpace(query) ||
        query.Split(' ', StringSplitOptions.RemoveEmptyEntries).All(word => title.Contains(word, StringComparison.CurrentCultureIgnoreCase));

    private void FillClaudeChoices()
    {
        _switching = true;
        try
        {
            if (_room is not { } room) { _claudeChat.ItemsSource = null; return; }
            _claudeRights.SelectedIndex = (int)room.ClaudePermissions;
            // A chat renamed in Claude Desktop keeps its id; take the new title for the saved binding.
            if (room.Claude is { } saved && _claudeItems.FirstOrDefault(chat => chat.Id == saved.Id) is { } fresh && fresh != saved)
            {
                room.Claude = fresh;
                _ = Persist(room);
            }
            var items = _claudeItems.Where(chat => Matches(chat.Title, _claudeSearch.Text) || chat.Id == room.Claude?.Id).ToList();
            if (room.Claude is { } bound && items.All(chat => chat.Id != bound.Id)) items.Insert(0, bound);
            _claudeChat.ItemsSource = items;
            _claudeChat.SelectedItem = room.Claude is { } selected ? items.First(chat => chat.Id == selected.Id) : null;
        }
        finally { _switching = false; }
    }

    private void BindCodex()
    {
        if (_switching || _room is not { } room || _codexChat.SelectedItem is not CodexChatOption option
            || (option.Id == room.CodexChatId && option.Desktop == room.CodexDesktop)) return;
        room.NewCodexFolder = null;
        room.NewCodexBindingId = null;
        room.CodexBindingOrigin = null;
        room.CodexWorkspace = _desktopItems.FirstOrDefault(item => item.Id == option.Id)?.Workspace;
        room.CodexChatId = option.Id;
        room.CodexDesktop = option.Desktop;
        room.CodexChatTitle = option.Id == room.Id ? null : option.Title;
        _ = Persist(room);
        _status.Text = $"Codex in this session now uses: {option.Title}.";
        UpdateHeader();
    }

    private void BindClaude()
    {
        if (_switching || _room is not { } room || _claudeChat.SelectedItem is not ClaudeChat chat || chat.Id == room.Claude?.Id) return;
        room.Claude = chat;
        _ = Persist(room);
        _status.Text = $"Claude in this session now uses: {chat.Title}.";
        UpdateHeader();
    }

    private async Task LoadDesktopAsync()
    {
        if (desktopChats is null) return;
        _loadDesktop.IsEnabled = false;
        _loadDesktop.Content = "Loading…";
        try
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(15));
            _desktopItems = await desktopChats(timeout.Token);
            FillCodexChoices();
            _status.Text = $"Found {_desktopItems.Count} Codex Desktop chats.";
            _codexChat.IsDropDownOpen = _desktopItems.Count > 0;
        }
        catch (Exception)
        { _status.Text = "Could not list Codex Desktop chats. Check the Desktop profile folder in the main window."; }
        finally
        {
            _loadDesktop.Content = "Load Desktop chats";
            UpdateComposer();
        }
    }

    private async Task LoadClaudeAsync()
    {
        _loadClaude.IsEnabled = false;
        _loadClaude.Content = "Loading…";
        try
        {
            _claudeItems = await claudeChats();
            FillClaudeChoices();
            _status.Text = $"Found {_claudeItems.Count} Claude chats.";
            _claudeChat.IsDropDownOpen = _claudeItems.Count > 0;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        { _status.Text = error is IOException ? error.Message : "Could not read Claude chats."; }
        finally
        {
            _loadClaude.Content = "Load Claude chats";
            UpdateComposer();
        }
    }

    // ── Composer ─────────────────────────────────────────────────────────

    /// <summary>Shows the phrases that can add a handoff to a message.</summary>
    private static Control RelayHint()
    {
        var hint = new TextBlock
        {
            Text = "\uE946", FontFamily = IconFont, FontSize = 14, Foreground = TrayvoraTheme.Muted,
            VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(6, 0, 0, 0),
        };
        ToolTip.SetTip(hint, "Choose who gets the reply, or end your message with a phrase such as\n"
            + string.Join("\n", KeyPhrases.Current.ForwardLines.Select(example => "  • " + example))
            + "\n\nLet them work it out together and send you one final answer:\n"
            + string.Join("\n", KeyPhrases.Current.DiscussLines.Select(example => "  • " + example))
            + "\n\nWorks for typed and dictated messages to Codex or Claude.");
        Avalonia.Automation.AutomationProperties.SetName(hint, "Relay phrases");
        return hint;
    }

    private static Button RelayToggle(DiscussionMember to)
    {
        var button = TrayvoraTheme.Chip("Ask " + to);
        var tip = $"Pass the reply on to {to}";
        ToolTip.SetTip(button, $"{tip}. Or end your message with \"{(to == DiscussionMember.Claude ? "перешли Клоду" : "перешли Кодексу")}\".");
        Avalonia.Automation.AutomationProperties.SetName(button, tip);
        return button;
    }

    private bool RelayFor(DiscussionMember agent) => agent == DiscussionMember.Codex ? _relayFromCodex : _relayFromClaude;

    private void SelectReplyRoute(DiscussionTarget target, bool relay = false, bool discuss = false)
    {
        _relayFromCodex = relay && target == DiscussionTarget.Codex && !_relayFromCodex;
        _relayFromClaude = relay && target == DiscussionTarget.Claude && !_relayFromClaude;
        _discussTogether = discuss;
        SetTarget(target);
    }

    /// <summary>Keeps the handoff for the selected recipient after an address change.</summary>
    internal static (bool Codex, bool Claude) RelayAfterSwitch(DiscussionTarget target, bool codex, bool claude) =>
        (target == DiscussionTarget.Codex && codex, target == DiscussionTarget.Claude && claude);

    private void SetTarget(DiscussionTarget target)
    {
        _target = target;
        // A handoff is only available for a message addressed to one agent.
        (_relayFromCodex, _relayFromClaude) = RelayAfterSwitch(target, _relayFromCodex, _relayFromClaude);
        if (target == DiscussionTarget.Both) _discussTogether = false;
        DraftChanged();
        TrayvoraTheme.SetSelected(_toCodex, target == DiscussionTarget.Codex);
        TrayvoraTheme.SetSelected(_toClaude, target == DiscussionTarget.Claude);
        TrayvoraTheme.SetSelected(_toBoth, target == DiscussionTarget.Both);
        TrayvoraTheme.SetSelected(_relayCodex, _relayFromCodex);
        TrayvoraTheme.SetSelected(_relayClaude, _relayFromClaude);
        TrayvoraTheme.SetSelected(_noRelay, !_relayFromCodex && !_relayFromClaude && !_discussTogether);
        TrayvoraTheme.SetSelected(_discuss, _discussTogether);
        _relayCodex.IsVisible = target == DiscussionTarget.Codex;
        _relayClaude.IsVisible = target == DiscussionTarget.Claude;
        _noRelay.IsEnabled = !InCommandMode && _commandCancel is null && target != DiscussionTarget.Both;
        UpdateEditorHint();
    }

    private void UpdateEditorHint()
    {
        var relay = _target switch
        {
            DiscussionTarget.Codex when _relayFromCodex => " — reply goes on to Claude",
            DiscussionTarget.Claude when _relayFromClaude => " — reply goes on to Codex",
            _ => "",
        };
        var agent = _target == DiscussionTarget.Claude ? DiscussionMember.Claude : DiscussionMember.Codex;
        if (_target != DiscussionTarget.Both && relay.Length == 0 && !_discussTogether && (_attachments?.Files.Count ?? 0) == 0 &&
            CurrentRun is { QueueResume: null } active && active.Live.TryGetValue(agent, out var stream) &&
            (SupportsLiveInput || stream.Steer is not null))
        {
            _editor.PlaceholderText = $"Message {agent} · Enter updates this task · Ctrl+Enter queues a new message";
            return;
        }
        _editor.PlaceholderText = _target switch
        {
            DiscussionTarget.Claude => $"Message Claude{relay}…",
            DiscussionTarget.Both => "Message Codex and Claude…",
            _ => $"Message Codex{relay}…",
        };
    }

    private void UpdateComposer()
    {
        UpdateEditorHint();
        var length = _editor.Text?.Length ?? 0;
        _counter.Text = length == 0 ? "" : length > MaxLength ? $"{length:N0} · sent as a .txt file" : $"{length:N0}";
        _counter.Foreground = length > MaxTypedLength ? TrayvoraTheme.Danger : TrayvoraTheme.Faint;
        _counter.IsVisible = !InCommandMode;
        var idle = CurrentRun is null && _commandCancel is null;
        UpdateInputModes();
        var open = _room is not null;
        var files = _attachments?.Files.Count ?? 0;
        if (Attachments.Copying) _counter.Text = "Copying attachment…";
        _send.IsEnabled = !InCommandMode && _commandCancel is null && CurrentRun?.Cancel.IsCancellationRequested != true
            && !Attachments.Copying && length <= MaxTypedLength && (files > 0 || !string.IsNullOrWhiteSpace(_editor.Text));
        _pause.Content = Attachments.Copying ? "Cancel copy" : "Stop session";
        Avalonia.Automation.AutomationProperties.SetName(_pause, (string)_pause.Content);
        _pause.IsVisible = CurrentRun is not null || Attachments.Copying;
        _queuePause.IsVisible = CurrentRun is not null;
        _queuePause.IsEnabled = CurrentRun?.Cancel.IsCancellationRequested != true;
        _queuePause.Content = CurrentRun?.QueueResume is null ? "Pause queue" : "Resume queue";
        _delete.IsEnabled = idle && open;
        var messageMode = !InCommandMode;
        _voiceMode.IsEnabled = messageMode;
        var canAddress = messageMode && _commandCancel is null;
        _toCodex.IsEnabled = _toClaude.IsEnabled = _toBoth.IsEnabled = _relayCodex.IsEnabled = _relayClaude.IsEnabled = canAddress;
        _noRelay.IsEnabled = canAddress && _target != DiscussionTarget.Both;
        _discuss.IsEnabled = _noRelay.IsEnabled;
        _codexChat.IsEnabled = _claudeChat.IsEnabled = _codexSearch.IsEnabled = _claudeSearch.IsEnabled = _claudeRights.IsEnabled = _newCodex.IsEnabled = _newClaude.IsEnabled = idle && open;
        _loadDesktop.IsEnabled = idle && open && !Equals(_loadDesktop.Content, "Loading…");
        _loadClaude.IsEnabled = idle && open && !Equals(_loadClaude.Content, "Loading…");
    }

    private void ShowEmptyState()
    {
        static Control Tip(string glyph, string title, string text, string fill, IBrush ink) => new Border
        {
            Background = TrayvoraTheme.RoleBrush(fill), BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8), Padding = new Thickness(16, 13), MinHeight = 108,
            Child = new StackPanel
            {
                Spacing = 5,
                Children =
                {
                    new TextBlock { Text = glyph, FontFamily = IconFont, FontSize = 23, Foreground = ink },
                    new TextBlock { Text = title, FontWeight = FontWeight.SemiBold, FontSize = 14, TextWrapping = TextWrapping.Wrap },
                    new TextBlock { Text = text, FontSize = 12.5, Foreground = TrayvoraTheme.Muted, TextWrapping = TextWrapping.Wrap },
                },
            },
        };

        static Button Shortcut(string label, string glyph, Action action)
        {
            var button = new Button { Content = label, Padding = new Thickness(7, 4), MinHeight = 26, FontSize = 12 };
            TrayvoraTheme.Ghost(button);
            WithWorkbenchIcon(button, glyph, TrayvoraTheme.Muted);
            button.Click += (_, _) => action();
            return button;
        }

        var terminal = new TextBlock
        {
            Text = ">_", Classes = { "code" }, FontSize = 20, FontWeight = FontWeight.SemiBold,
            Foreground = TrayvoraTheme.Accent, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
        };
        var mark = new Border
        {
            Width = 45, Height = 43, CornerRadius = new CornerRadius(7), BorderThickness = new Thickness(2),
            Background = TrayvoraTheme.Surface, BorderBrush = TrayvoraTheme.WorkspaceOutline,
            HorizontalAlignment = HorizontalAlignment.Center, Child = terminal,
        };
        var tips = new Avalonia.Controls.Primitives.UniformGrid
        {
            Columns = 3, MaxWidth = 715, ColumnSpacing = 14, RowSpacing = 10, Margin = new Thickness(0, 15, 0, 0),
        };
        tips.SizeChanged += (_, args) =>
            tips.Columns = args.NewSize.Width < 350 ? 1 : args.NewSize.Width < 515 ? 2 : 3;
        tips.Children.AddRange([
            Tip("\uE943", "Build and iterate", "Draft, implement, and refine with multiple agents.", "tip-blue", TrayvoraTheme.Accent),
            Tip("\uE81E", "Compare perspectives", "Get different approaches and combine the best parts.", "tip-violet", TrayvoraTheme.RoleBrush("ambient-violet")),
            Tip("\uE945", "Stay in context", "Keep progress, files, and decisions in a single session.", "tip-teal", TrayvoraTheme.RoleBrush("ambient-cyan")),
        ]);
        var shortcuts = TrayvoraTheme.Wrap(
            Shortcut("Start a new discussion", "\uE7C3", () => NewRoom(_selectedFolder)),
            Shortcut("Open a folder", "\uE8B7", OpenWorkspaceFolder),
            Shortcut("Ctrl+K to search", "\uE721", FocusSessionSearch));
        shortcuts.HorizontalAlignment = HorizontalAlignment.Center;
        _messages.Children.Add(new StackPanel
        {
            Spacing = 12, Margin = new Thickness(0, 53, 0, 22),
            Children =
            {
                mark,
                new TextBlock
                {
                    Text = "Ready to work with multiple agents", FontSize = 26, FontWeight = FontWeight.SemiBold,
                    Foreground = TrayvoraTheme.Text, HorizontalAlignment = HorizontalAlignment.Center,
                    TextAlignment = TextAlignment.Center, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 6, 0, 0),
                },
                new TextBlock
                {
                    Text = "Start a discussion and collaborate with Codex and Claude in one place.",
                    Foreground = TrayvoraTheme.Muted, HorizontalAlignment = HorizontalAlignment.Center,
                    TextWrapping = TextWrapping.Wrap, TextAlignment = TextAlignment.Center,
                },
                tips, shortcuts,
            },
        });
    }

    private static TextBlock ComposerIcon(string glyph) => new()
    {
        Text = glyph, FontFamily = IconFont, FontSize = 15,
        HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
    };

    private void UpdateMic()
    {
        UpdateInputModes();
        var recording = _dictationStop is not null && !_dictationTranscribing;
        ((TextBlock)_mic.Content!).Text = recording ? TrayvoraTheme.IconStop : TrayvoraTheme.IconMic;
        if (recording && !_mic.Classes.Contains("recording")) _mic.Classes.Add("recording");
        if (!recording) _mic.Classes.Remove("recording");
        _mic.IsEnabled = !_dictationTranscribing;
        _cancelDictation.IsVisible = _dictationCancel is not null;
        var tip = _dictationTranscribing ? "Transcribing…" : recording ? "Stop dictation" : "Dictate a message";
        ToolTip.SetTip(_mic, tip);
        Avalonia.Automation.AutomationProperties.SetName(_mic, tip);
    }

    private async Task ToggleDictationAsync()
    {
        if (dictate is null || _dictationTranscribing || InCommandMode) return;
        if (_dictationStop is { } stop)
        {
            stop.Cancel();
            return;
        }

        StopSpeaking?.Invoke();
        if (_room is null) NewRoom();
        if (_room is not { } origin) return;
        var target = _target;
        var relays = (_relayFromCodex, _relayFromClaude, _discussTogether);
        var codex = (origin.CodexChatId, origin.CodexDesktop, CurrentAgentProfile?.Invoke(origin, DiscussionMember.Codex));
        var claude = (origin.Claude?.Id, CurrentAgentProfile?.Invoke(origin, DiscussionMember.Claude));
        var voiceSend = _voiceMode.IsChecked == true && string.IsNullOrWhiteSpace(_editor.Text) && Attachments.Files.Count == 0;
        using var stopRecording = new CancellationTokenSource();
        using var cancel = new CancellationTokenSource();
        _dictationStop = stopRecording;
        _dictationCancel = cancel;
        _dictationRoomId = origin.Id;
        var started = DateTime.Now;
        _level.Value = 0;
        _level.IsVisible = true;
        _status.Text = "Listening… press the microphone again to stop (Esc cancels).";
        UpdateMic();
        var level = new Progress<double>(peak =>
        {
            if (!ReferenceEquals(_dictationStop, stopRecording) || _dictationTranscribing) return;
            _level.Value = peak * 100;
            _status.Text = $"Listening · {DateTime.Now - started:mm\\:ss} · press the microphone again to stop.";
        });
        stopRecording.Token.Register(() => Dispatcher.UIThread.Post(() =>
        {
            if (!ReferenceEquals(_dictationStop, stopRecording)) return;
            _dictationTranscribing = true;
            _level.IsVisible = false;
            _status.Text = "Transcribing…";
            UpdateMic();
        }));
        try
        {
            var text = await dictate(stopRecording.Token, cancel.Token, level);
            cancel.Token.ThrowIfCancellationRequested();
            if (string.IsNullOrWhiteSpace(text))
            {
                _status.Text = "No speech detected.";
                return;
            }
            if (!ReferenceEquals(origin, _room))
            {
                if (_items.Contains(origin))
                {
                    var draft = origin.Draft ?? new DiscussionDraft("", [], target, false, false);
                    origin.Draft = draft with { Text = (draft.Text + " " + text).Trim() };
                    _ = Persist(origin);
                    _status.Text = $"Transcript saved in {origin.Title}.";
                }
                return;
            }
            var current = _editor.Text ?? "";
            _editor.Text = string.IsNullOrWhiteSpace(current) ? text : current.TrimEnd() + " " + text;
            _editor.CaretIndex = _editor.Text.Length;
            _status.Text = "Transcript inserted. Edit it if needed, then press Enter to send.";
            _editor.Focus();
            if (voiceSend && _voiceMode.IsChecked == true && string.IsNullOrWhiteSpace(current) &&
                Attachments.Files.Count == 0 && _send.IsEnabled && relays == (_relayFromCodex, _relayFromClaude, _discussTogether) && target == _target &&
                codex == (origin.CodexChatId, origin.CodexDesktop, CurrentAgentProfile?.Invoke(origin, DiscussionMember.Codex)) &&
                claude == (origin.Claude?.Id, CurrentAgentProfile?.Invoke(origin, DiscussionMember.Claude))) await PostAsync();
        }
        catch (OperationCanceledException) when (cancel.IsCancellationRequested)
        { _status.Text = "Dictation cancelled."; }
        catch (IOException error) { _status.Text = error.Message; } // recognition failures are logged by the recognizer
        catch (Exception error)
        {
            ErrorLog.Write(error, "Sessions · dictation");
            _status.Text = "Could not record. Check the microphone in the main window.";
        }
        finally
        {
            _dictationStop = null;
            _dictationCancel = null;
            _dictationRoomId = null;
            _dictationTranscribing = false;
            _level.IsVisible = false;
            UpdateMic();
        }
    }

    private async Task PostAsync(bool queueSeparately = false)
    {
        if (_deletingDiscussionFolder || InCommandMode || _commandCancel is not null) return;
        var attached = Attachments.Files.ToArray();
        if (Attachments.Copying || CurrentRun?.Cancel.IsCancellationRequested == true
            || (string.IsNullOrWhiteSpace(_editor.Text) && attached.Length == 0)) return;
        var text = (_editor.Text ?? "").Trim();
        if (text.Length == 0) text = attached.All(ComposerAttachments.IsImage) ? "Look at the attached image(s)." : "Look at the attached file(s).";
        if (text.Length > MaxTypedLength)
        {
            _status.Text = $"Keep each message under {MaxTypedLength:N0} characters.";
            return;
        }
        if (_room is null) NewRoom();
        if (_room is not { } room) return;

        // An explicit "Claude:" / "Codex:" prefix overrides the chip selection.
        var targets = new List<DiscussionMember>();
        var addressed = Recipient(text);
        if (addressed is DiscussionMember.Codex or DiscussionMember.Claude)
        {
            targets.Add(addressed.Value);
            text = StripAddress(text);
        }
        else if (_target == DiscussionTarget.Both) targets.AddRange([DiscussionMember.Codex, DiscussionMember.Claude]);
        else targets.Add(_target == DiscussionTarget.Claude ? DiscussionMember.Claude : DiscussionMember.Codex);
        // Pass the reply on to the other agent: a key phrase at the end ("… перешли Клоду") or the ⇄ toggle.
        DiscussionMember? relayTo = null;
        DiscussionPlan? discuss = null;
        var sent = text;
        if (targets.Count == 1)
        {
            var other = targets[0] == DiscussionMember.Codex ? DiscussionMember.Claude : DiscussionMember.Codex;
            if (RelayPhrases.DetectDiscussion(text) == other)
                discuss = new DiscussionPlan(targets[0], other, DiscussExchanges);
            else if (RelayPhrases.Detect(text) is { } phrase && phrase.Target == other)
            {
                relayTo = other;
                sent = phrase.Text;
            }
            else if (addressed is null && _discussTogether) discuss = new DiscussionPlan(targets[0], other, DiscussExchanges);
            else if (addressed is null && RelayFor(targets[0])) relayTo = other;
        }
        if (!queueSeparately && targets.Count == 1 && relayTo is null && discuss is null &&
            attached.Length == 0 && text.Length is > 0 and <= MaxLength &&
            CurrentRun is { QueueResume: null } active && active.Live.TryGetValue(targets[0], out var live) &&
            (SupportsLiveInput || live.Steer is not null))
        {
            await SendFollowUpAsync(room, targets[0], live, text);
            return;
        }
        if (!Ready(room, (relayTo ?? discuss?.Partner) is { } partnerAgent ? [.. targets, partnerAgent] : targets)) return;

        if (room.Title == DiscussionStore.DefaultTitle && room.Messages.All(m => m.Command is not null))
        {
            room.Title = DiscussionStore.TitleFrom(text);
            _title.Text = room.Title;
        }
        // Files attached while another session was open are moved into this session's folder first.
        try { attached = [.. Attachments.MoveInto(AttachmentsFolder(room))]; }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            _status.Text = "Could not move the attachments into this session: " + error.Message;
            return;
        }
        var diff = MatchingDiff(text);
        _draftDiff = null;
        _editor.Clear();
        text = ComposerAttachments.WithFiles(text, attached);
        sent = ComposerAttachments.WithFiles(sent, attached);
        Attachments.Clear();
        var pending = targets.Count == 2 ? DeliveryRecipients.Codex | DeliveryRecipients.Claude : RecipientFlag(targets[0]);
        var message = new DiscussionMessage(DiscussionMember.Boss, targets.Count == 2 ? null : targets[0], text, DateTimeOffset.Now,
            RelayTo: relayTo, DiscussWith: discuss?.Partner, PendingFor: pending, PostId: Guid.NewGuid(), Diff: diff);
        var post = new UserPost(message, Append(room, message));
        await RunAsync(room, targets.Select(agent => new Delivery(agent, DiscussionMember.Boss, sent, null, relayTo is not null, discuss, attached, post)));
    }

    private async Task SendFollowUpAsync(DiscussionRoom room, DiscussionMember agent, ReplyStream stream, string text)
    {
        if (!_runs.TryGetValue(room.Id, out var run) || run.Live.GetValueOrDefault(agent) != stream ||
            !run.ActiveStops.TryGetValue(agent, out var stop) || stop.IsCancellationRequested) return;
        var token = stop.Token;
        var previous = stream.LastInputIssued;
        var issued = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        stream.LastInputIssued = issued.Task;
        var diff = MatchingDiff(text);
        _draftDiff = null;
        _editor.Clear();
        var message = new DiscussionMessage(DiscussionMember.Boss, agent, text, DateTimeOffset.Now,
            TaskUpdate: true, PostId: Guid.NewGuid(), UnconfirmedFor: RecipientFlag(agent), Diff: diff);
        var saved = Append(room, message);
        var post = new Delivery(agent, DiscussionMember.Boss, text, null, Post: new UserPost(message, saved));
        var briefVersion = room.BriefVersion;
        var withBrief = WithBrief(room, text);
        var attempted = false;
        try
        {
            await previous;
            if (!await saved) throw new IOException("Could not save the task update.");
            var sendUpdate = await stream.WaitForInputAsync(token);
            token.ThrowIfCancellationRequested();
            if (sendUpdate is null || run.Live.GetValueOrDefault(agent) != stream ||
                stream.AgentProfile != CurrentAgentProfile?.Invoke(room, agent) || room.IsDeleted)
                throw new InvalidOperationException("The original task is no longer available.");
            attempted = true;
            var receipt = sendUpdate(withBrief, token);
            issued.TrySetResult();
            await receipt;
            if (!room.IsDeleted)
            {
                if (briefVersion > 0) RecordBriefReceipt(room, agent, briefVersion, stream.AgentProfile);
                await SetPostDelivery(room, post, DeliveryStage.Confirmed);
            }
        }
        catch (Exception error) when (error is IOException or InvalidDataException or InvalidOperationException or
            OperationCanceledException or TimeoutException or KeyNotFoundException or System.Text.Json.JsonException)
        {
            if (room.IsDeleted) return;
            var unsent = !attempted || error is AgentNotSentException;
            if (unsent) await SetPostDelivery(room, post, DeliveryStage.NotSent);
            if (ReferenceEquals(room, _room))
                _status.Text = (unsent ? "Task update was not sent. " : "Task update delivery unconfirmed. ") + ErrorLog.Redact(error.Message);
        }
        finally { issued.TrySetResult(); }
    }

    private async Task ForwardAsync(DiscussionMessage message, DiscussionMember target)
    {
        if (_room is not { } room || CurrentRun?.Cancel.IsCancellationRequested == true || !Ready(room, [target])) return;
        var forwarded = new DiscussionMessage(DiscussionMember.Boss, target, message.Text, DateTimeOffset.Now, message.Sender,
            PendingFor: RecipientFlag(target), PostId: Guid.NewGuid());
        var post = new UserPost(forwarded, Append(room, forwarded));
        await RunAsync(room, [new Delivery(target, DiscussionMember.Boss, message.Text, message.Sender,
            Files: ComposerAttachments.FilesIn(message.Text, AttachmentsFolder(room)), Post: post)]);
    }

    private bool Ready(DiscussionRoom room, IEnumerable<DiscussionMember> targets)
    {
        if (InCommandMode || _commandCancel is not null)
        {
            _status.Text = "Exit command mode to send a message.";
            return false;
        }
        if (!targets.Contains(DiscussionMember.Claude) || room.Claude is not null) return true;
        _status.Text = "Choose a Claude chat for this session first (Load Claude chats).";
        return false;
    }

    private async Task RunAsync(DiscussionRoom room, IEnumerable<Delivery> deliveries)
    {
        var queue = new Queue<Delivery>(deliveries);
        if (!_runs.TryGetValue(room.Id, out var run))
            _runs.Add(room.Id, run = new RoomRun(new CancellationTokenSource()));
        run.Chains++;
        RunningChanged?.Invoke();
        var token = run.Cancel.Token;
        var claudeProfile = CurrentAgentProfile?.Invoke(room, DiscussionMember.Claude);
        var codexProfile = CurrentAgentProfile?.Invoke(room, DiscussionMember.Codex);
        var codexDecisionRoute = DecisionRouteFor(room, DiscussionMember.Codex);
        var claudeDecisionRoute = DecisionRouteFor(room, DiscussionMember.Claude);
        if (ReferenceEquals(room, _room)) _status.Text = "";
        Changed(room);
        var replies = 0;
        string? outcome = null;
        // A discussion needs room for every exchange (lead → partner → lead) plus the final answer.
        var discussRoundsForRun = queue.Select(item => item.Discuss?.ExchangesLeft ?? 0).DefaultIfEmpty().Max();
        var limit = discussRoundsForRun > 0 ? 2 * discussRoundsForRun + 2 : MaxAgentReplies;
        var partnerAsked = queue.Any(item => item.Discuss is { } plan && item.To == plan.Partner);
        var stop = false;
        try
        {
            while (queue.Count > 0 && replies < limit && !stop && !token.IsCancellationRequested)
            {
                // One wave: the next messages for different agents are delivered at the same time.
                var wave = new List<Delivery>();
                while (queue.Count > 0 && replies < limit && wave.All(item => item.To != queue.Peek().To))
                {
                    wave.Add(queue.Dequeue());
                    replies++;
                }
                await Task.WhenAll(wave.Select(EnqueueDelivery));
            }
            if (token.IsCancellationRequested) outcome = "Session stopped. Unsent messages are marked in the chat.";
            else if (queue.Count > 0 && outcome is null) outcome = "Automatic round ended. Reply or forward to continue.";
        }
        finally
        {
            foreach (var unsent in queue)
                await SetPostDelivery(room, unsent, DeliveryStage.NotSent);
            if (outcome is not null) run.Outcome = outcome;
            if (--run.Chains == 0)
            {
                _runs.Remove(room.Id);
                run.Cancel.Dispose();
                RunningChanged?.Invoke();
                Changed(room);
                if (ReferenceEquals(room, _room)) RefreshAgentPresence(force: true);
                RunFinished?.Invoke(room, run.Outcome);
                if (ReferenceEquals(room, _room) && run.Outcome is not null) _status.Text = run.Outcome;
            }
        }

        Task EnqueueDelivery(Delivery delivery)
        {
            var previous = run.Tails.GetValueOrDefault(delivery.To, Task.CompletedTask);
            var next = DeliverInOrderAsync(previous, delivery);
            run.Tails[delivery.To] = next;
            return next;
        }

        async Task DeliverInOrderAsync(Task previous, Delivery delivery)
        {
            try
            {
                await previous.WaitAsync(token);
                while (run.QueueResume is { } resume) await resume.Task.WaitAsync(token);
                if (delivery.Post?.Message.PostId is { } id && run.RemovedPosts.Contains(id)) return;
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested)
            {
                await SetPostDelivery(room, delivery, DeliveryStage.NotSent);
                return;
            }
            await Deliver(delivery);
        }

        async Task Deliver(Delivery delivery)
        {
            var agent = delivery.To;
            using var stop = CancellationTokenSource.CreateLinkedTokenSource(token);
            using var emergency = new CancellationTokenSource();
            var stream = new ReplyStream(emergency)
            {
                PostId = delivery.Post?.Message.PostId,
                AgentProfile = agent == DiscussionMember.Claude ? claudeProfile : codexProfile,
            };
            var turnToken = stop.Token;
            run.ActiveStops[agent] = stop;
            run.Live[agent] = stream;
            Changed(room);
            string? answer;
            var dispatched = false;
            try
            {
                turnToken.ThrowIfCancellationRequested();
                if (delivery.Post is { } post && !await post.Saved)
                    throw new IOException("Could not save the queued message. The request was not sent.");
                void EnsureDecisionRoute()
                {
                    if (delivery.Post?.Message is not { ResolvesDecision: not null, PostId: { } id }) return;
                    var saved = room.Messages.Find(message => message.PostId == id);
                    if (saved?.DecisionAudience is not { } audience || !DecisionRouteMatches(room, audience, agent))
                        throw new AgentNotSentException("The original chats or profiles changed before this decision was sent.");
                }

                EnsureDecisionRoute();
                var briefVersion = room.BriefVersion;
                var withBrief = WithBrief(room, delivery.Text);
                var (body, file) = await Task.Run(() => ForAgentWithFile(withBrief, AttachmentsFolder(room), $"{delivery.From}-to-{agent}"));
                // The agent gets the files themselves, not paths parsed back out of the text.
                IReadOnlyList<string> files = file is null ? delivery.Files ?? [] : [file, .. delivery.Files ?? []];
                var prompt = Envelope(room, agent, delivery.From, body, delivery.ForwardedFrom, delivery.Relay, delivery.Discuss);
                async Task BeginDispatch()
                {
                    var releaseCodexSlotOnPause = PreciseDeliveryStages && agent == DiscussionMember.Codex && !room.CodexDesktop;
                    var profile = agent == DiscussionMember.Claude ? claudeProfile : codexProfile;
                    while (true)
                    {
                        while (run.QueueResume is { } paused)
                        {
                            if (releaseCodexSlotOnPause) throw new CodexDispatchDeferredException(paused.Task);
                            await paused.Task.WaitAsync(turnToken);
                        }
                        if (delivery.Post?.Message.PostId is { } id && run.RemovedPosts.Contains(id))
                            throw new AgentNotSentException("The queued message was removed.");
                        turnToken.ThrowIfCancellationRequested();
                        if (CurrentAgentProfile?.Invoke(room, agent) != profile)
                            throw new AgentNotSentException("The agent profile changed while the request was queued.");
                        EnsureDecisionRoute();
                        if (!await SetPostDelivery(room, delivery, DeliveryStage.Unconfirmed))
                            throw new AgentNotSentException("Could not update the queued message. The request was not sent.");
                        if (run.QueueResume is null) break;
                        if (!await SetPostDelivery(room, delivery, DeliveryStage.Pending))
                            throw new AgentNotSentException("Could not save the paused message. The request was not sent.");
                    }
                    if (CurrentAgentProfile?.Invoke(room, agent) != profile)
                        throw new AgentNotSentException("The agent profile changed before dispatch.");
                    EnsureDecisionRoute();
                    turnToken.ThrowIfCancellationRequested();
                    dispatched = true;
                }
                // Transport callbacks can arrive off the UI thread.
                if (PreciseDeliveryStages)
                    stream.BeforeDispatch = () => Dispatcher.UIThread.InvokeAsync(BeginDispatch);
                else await BeginDispatch();
                EnsureDecisionRoute();
                var recipients = delivery.Discuss is { } discussion
                    ? RecipientFlag(discussion.Lead) | RecipientFlag(discussion.Partner) : RecipientFlag(agent);
                var senderRoute = DecisionRouteFor(room, agent);
                stream.DecisionAudience = new(recipients,
                    recipients.HasFlag(DeliveryRecipients.Codex) ? agent == DiscussionMember.Codex ? senderRoute : codexDecisionRoute : null,
                    recipients.HasFlag(DeliveryRecipients.Claude) ? agent == DiscussionMember.Claude ? senderRoute : claudeDecisionRoute : null);
                var turn = send(agent, prompt, room, stream, files, turnToken);
                var confirmed = false;
                if (delivery.Post is not null)
                {
                    await Task.WhenAny(turn, stream.Receipt);
                    if (stream.Receipt.IsCompletedSuccessfully)
                    {
                        if (briefVersion > 0) RecordBriefReceipt(room, agent, briefVersion, stream.AgentProfile);
                        confirmed = await SetPostDelivery(room, delivery, DeliveryStage.Confirmed);
                    }
                }
                answer = await turn;
                if (agent == DiscussionMember.Codex && codexDecisionRoute is null or { PendingChat: not null })
                    codexDecisionRoute = stream.DecisionAudience?.Codex;
                if (!confirmed) await SetPostDelivery(room, delivery, DeliveryStage.Confirmed);
                if (!confirmed && briefVersion > 0 && (answer is not null || stream.Receipt.IsCompletedSuccessfully))
                    RecordBriefReceipt(room, agent, briefVersion, stream.AgentProfile);
            }
            catch (Exception error)
            {
                // Keep what the agent had already written, then record why it stopped (a pause is not a failure).
                stream.FinishActivity(stream.StopConfirmed);
                var partial = ErrorLog.Redact(stream.Text.Trim());
                var workLog = stream.WorkLog;
                var completedDesktop = stream.DesktopDeliveryFinished || !dispatched ? stream.DesktopDeliveryId : null;
                // Claude Code prints its own error (for example a sign-in failure) as reply text; show it once, as the failure.
                var echo = error is IOException and not ClaudeChats.UnansweredUpdatesException &&
                    partial.Length > 0 && error.Message.Contains(partial, StringComparison.Ordinal);
                if (partial.Length > 0 && !echo)
                {
                    _ = Append(room, new DiscussionMessage(agent, DiscussionMember.Boss, partial, DateTimeOffset.Now, Note: stream.StopOutcome ?? stream.Notes,
                        Interrupted: true, WorkLog: workLog) { Trace = stream.Trace }, completedDesktop);
                    completedDesktop = null;
                }
                else if (turnToken.IsCancellationRequested)
                    _ = Append(room, new DiscussionMessage(agent, DiscussionMember.Boss, stream.StopOutcome ?? "Stop requested. Final status could not be confirmed.",
                        DateTimeOffset.Now, Interrupted: true, WorkLog: workLog) { Trace = stream.Trace }, completedDesktop);
                if (!dispatched || error is AgentNotSentException) await SetPostDelivery(room, delivery, DeliveryStage.NotSent);
                var removed = delivery.Post?.Message.PostId is { } removedId && run.RemovedPosts.Contains(removedId);
                if (!turnToken.IsCancellationRequested && !removed)
                {
                    var reason = error is IOException or ArgumentException or InvalidOperationException or UnauthorizedAccessException
                        or InvalidDataException or TimeoutException
                        ? ErrorLog.Redact(error.Message) : $"The request failed ({error.GetType().Name}). Check the selected chat, profile and sign-in.";
                    _ = Append(room, new DiscussionMessage(agent, null, reason, DateTimeOffset.Now, Failed: true, WorkLog: workLog)
                    { Trace = stream.Trace }, completedDesktop);
                    ErrorLog.Write(error, $"Sessions · {agent}", $"room {room.Id}, chat {(agent == DiscussionMember.Claude ? room.Claude?.Id : room.CodexChatId)}");
                }
                return;
            }
            finally
            {
                stream.CloseInput();
                run.Live.Remove(agent);
                run.ActiveStops.Remove(agent);
                Changed(room);
            }
            stream.FinishActivity(stream.StopConfirmed);
            if (answer is null)
            {
                // Codex Desktop has not finished in time: say so in the session, not only in the status line.
                var chatName = room.CodexChatTitle ?? "the selected Codex Desktop chat";
                var partial = stream.Text.Trim();
                _ = Append(room, new DiscussionMessage(agent, DiscussionMember.Boss,
                    partial.Length > 0 ? partial : $"Sent to {chatName}. It has not answered here yet; the reply will appear in Codex Desktop.",
                    DateTimeOffset.Now, Note: $"Still running in Codex Desktop ({chatName}). Open that chat there to see the rest.", Interrupted: partial.Length > 0, WorkLog: stream.WorkLog)
                { Trace = stream.Trace });
                outcome = $"Codex is still working in Codex Desktop. Its reply will appear in {chatName}.";
                return;
            }
            Handle(delivery, answer.Trim(), stream.Notes, stream.WorkLog, turnToken.IsCancellationRequested, stream);
        }

        void Handle(Delivery delivery, string answer, string? note, string? workLog, bool stopped, ReplyStream stream)
        {
            var agent = delivery.To;
            var next = Recipient(answer);
            var body = next is null ? answer : StripAddress(answer);
            if (delivery.Discuss is null && !delivery.Relay) next = null;
            var completedDesktop = stream.DesktopDeliveryFinished ? stream.DesktopDeliveryId : null;
            Task<bool> Store(DiscussionMessage message) => Append(room, message with { Trace = stream.Trace }, completedDesktop);
            if (stopped || token.IsCancellationRequested)
            {
                _ = Store(new(agent, DiscussionMember.Boss, body, DateTimeOffset.Now,
                    Note: stream.StopOutcome ?? note, Interrupted: stream.StopOutcome is not null, WorkLog: workLog));
                return;
            }
            if (DecisionRequest.Parse(body, audience: WithRealizedCodexRoute(room, stream.DecisionAudience)) is { } decision)
            {
                stop = true;
                outcome = "This discussion needs your decision.";
                _ = Store(new(agent, DiscussionMember.Boss, decision.Question, DateTimeOffset.Now,
                    Note: note, WorkLog: workLog, Decision: decision));
                return;
            }
            if (delivery.Discuss is { } plan)
            {
                if (agent == plan.Partner)
                {
                    QueueHandoff(plan.Lead, plan);
                }
                else if (next == plan.Partner && plan.ExchangesLeft > 0)
                {
                    if (plan.Partner == DiscussionMember.Claude && room.Claude is null)
                    {
                        outcome = "Codex wants to discuss with Claude, but this session has no Claude chat selected.";
                        _ = Store(new(agent, DiscussionMember.Boss, body, DateTimeOffset.Now, Note: note, WorkLog: workLog, Diff: delivery.Post?.Message.Diff));
                        stop = true;
                        return;
                    }
                    QueueHandoff(plan.Partner, plan with { ExchangesLeft = plan.ExchangesLeft - 1 });
                    partnerAsked = true;
                }
                else
                {
                    // The lead's answer to Boss (or anything after the last exchange) ends the discussion.
                    _ = Store(new(agent, DiscussionMember.Boss, body, DateTimeOffset.Now, Final: true, Note: note, WorkLog: workLog, Diff: delivery.Post?.Message.Diff));
                    outcome = partnerAsked
                        ? $"{plan.Lead} and {plan.Partner} finished the discussion. {plan.Lead} sent you the final answer."
                        : $"{plan.Lead} answered without asking {plan.Partner}.";
                }
                return;
            }
            if (next == agent || next == DiscussionMember.Boss) next = null;
            if (delivery.Relay) next = agent == DiscussionMember.Codex ? DiscussionMember.Claude : DiscussionMember.Codex;
            if (next is not { } handoff)
            {
                _ = Store(new(agent, DiscussionMember.Boss, body, DateTimeOffset.Now, Note: note, WorkLog: workLog, Diff: delivery.Post?.Message.Diff));
                return;
            }
            if (handoff == DiscussionMember.Claude && room.Claude is null)
            {
                outcome = "Codex addressed Claude, but this session has no Claude chat selected.";
                _ = Store(new(agent, DiscussionMember.Boss, body, DateTimeOffset.Now, Note: outcome, WorkLog: workLog));
                stop = true;
                return;
            }
            QueueHandoff(handoff, null);

            void QueueHandoff(DiscussionMember target, DiscussionPlan? plan)
            {
                var handoffMessage = new DiscussionMessage(agent, target, body, DateTimeOffset.Now, Note: note, WorkLog: workLog,
                    DiscussWith: plan is null ? null : agent, PendingFor: RecipientFlag(target), PostId: Guid.NewGuid(), Diff: delivery.Post?.Message.Diff);
                var savedHandoff = Store(handoffMessage);
                queue.Enqueue(new Delivery(target, agent, body, null, Discuss: plan, Post: new UserPost(handoffMessage, savedHandoff)));
            }
        }
    }

    private static DeliveryRecipients RecipientFlag(DiscussionMember agent) =>
        agent == DiscussionMember.Claude ? DeliveryRecipients.Claude : DeliveryRecipients.Codex;

    private Task<bool> SetPostDelivery(DiscussionRoom room, Delivery delivery, DeliveryStage stage)
    {
        if (delivery.Post is not { } post) return Task.FromResult(true);
        var flag = RecipientFlag(delivery.To);
        var index = room.Messages.FindIndex(item => post.Message.PostId is { } id ? item.PostId == id : ReferenceEquals(item, post.Message));
        if (index < 0) return Task.FromResult(stage == DeliveryStage.NotSent);
        var previous = room.Messages[index];
        post.Message = previous with
        {
            PendingFor = stage == DeliveryStage.Pending ? previous.PendingFor | flag : previous.PendingFor & ~flag,
            UnconfirmedFor = stage == DeliveryStage.Unconfirmed ? previous.UnconfirmedFor | flag : previous.UnconfirmedFor & ~flag,
            NotSentTo = stage == DeliveryStage.NotSent ? previous.NotSentTo | flag : previous.NotSentTo,
        };
        return ReplaceMessage(room, index, post.Message);
    }

    private void RecoverUnsent(DiscussionRoom room)
    {
        if (_runs.ContainsKey(room.Id)) return;
        var changed = false;
        for (var index = 0; index < room.Messages.Count; index++)
        {
            var message = room.Messages[index];
            if (message.PendingFor == DeliveryRecipients.None) continue;
            room.Messages[index] = message with { PendingFor = DeliveryRecipients.None, NotSentTo = message.NotSentTo | message.PendingFor };
            changed = true;
        }
        if (changed) _ = Persist(room);
    }

    /// <summary>Refreshes the session list and, for the visible session, presence and live replies.</summary>
    private void Changed(DiscussionRoom room)
    {
        RefreshList();
        if (ReferenceEquals(room, _room)) ShowRunState();
    }

    private void ShowRunState()
    {
        var live = CurrentRun?.Live;
        UpdateAgentPresence();
        foreach (var agent in _live.Keys.ToArray())
        {
            if (live is not null && live.TryGetValue(agent, out var stream) && ReferenceEquals(stream, _live[agent].Stream)) continue;
            _messages.Children.Remove(_live[agent].Row);
            _live.Remove(agent);
        }
        if (live is not null)
            foreach (var (agent, stream) in live)
                if (!_live.ContainsKey(agent)) AddLive(agent, stream);
        if (_live.Count > 0 && _liveTimer is null)
        {
            _liveTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(90) };
            _liveTimer.Tick += (_, _) => UpdateLive();
            _liveTimer.Start();
        }
        else if (_live.Count == 0 && _liveTimer is not null)
        {
            _liveTimer.Stop();
            _liveTimer = null;
        }
        UpdateComposer();
    }

    private string? WorkspaceFor(DiscussionRoom room, DiscussionMember member) => member == DiscussionMember.Claude
        ? room.Claude?.Workspace : room.CodexDesktop ? room.NewCodexFolder ?? room.CodexWorkspace
            ?? _desktopItems.FirstOrDefault(item => item.Id == room.CodexChatId)?.Workspace
        : room.WorkspaceFolder ?? Path.Combine(Environment.GetEnvironmentVariable("CODEX_HOME") ?? Path.Combine(AppContext.BaseDirectory, "codex-data"), "workspace");

    private Task<bool> Append(DiscussionRoom room, DiscussionMessage message, Guid? completedDelivery = null)
    {
        var receivedReply = message.Command is null && message.Sender != DiscussionMember.Boss && message.DeliveryId is null;
        if (message.Command is null && message.Sender != DiscussionMember.Boss)
            message = message with { Workspace = WorkspaceFor(room, message.Sender),
                DesktopThread = room.CodexDesktop && message.Sender == DiscussionMember.Codex,
                ThreadId = message.Sender == DiscussionMember.Claude ? room.Claude?.Id : room.CodexChatId };
        if (completedDelivery is { } id && room.Messages.Any(item => item.DeliveryId == id))
            return SaveReceivedDesktopReplyAsync(room, id, message);

        SpeakReply(room, message);
        room.Messages.Add(message);
        room.Updated = message.Time;
        if (ViewingChat && _stick && ReferenceEquals(room, _room)) room.LastViewed = DateTimeOffset.UtcNow;
        var saved = Persist(room, preserveReply: receivedReply);
        if (ReferenceEquals(room, _room))
        {
            if (room.Messages.Count == 1) { _messages.Children.Clear(); _rendered.Clear(); }
            UpdateTimelineDate();
            // Finished messages go above the replies that are still being written.
            foreach (var bubble in _live.Values) _messages.Children.Remove(bubble.Row);
            Render(message, scroll: false);
            foreach (var bubble in _live.Values) _messages.Children.Add(bubble.Row);
            ScrollToEnd(force: message.Sender == DiscussionMember.Boss);
            UpdateWorkbenchActivity();
        }
        RefreshList();
        return saved;
    }

    // ── Rendering ────────────────────────────────────────────────────────

    private async Task<bool> SaveReceivedDesktopReplyAsync(DiscussionRoom room, Guid delivery, DiscussionMessage message)
    {
        if (await CommitDesktopReplyAsync(room, delivery, message, append: true, preserveReply: true))
        {
            SpeakReply(room, message);
            return true;
        }

        if (!room.IsDeleted && ReferenceEquals(room, _room))
            _status.Text = "Could not save the Codex Desktop reply. Trayvora will check for it when you open this session.";
        return false;
    }

    private void SpeakReply(DiscussionRoom room, DiscussionMessage message)
    {
        if (_voiceMode.IsChecked == true && Speak is { } speak && ReferenceEquals(room, _room) && !message.Failed && !message.Interrupted
            && message.Command is null && message.DeliveryId is null && message.Sender != DiscussionMember.Boss
            && message.To is null or DiscussionMember.Boss && message.Text.Length > 0)
            _ = speak(message.Text);
    }

    private void AddLive(DiscussionMember agent, ReplyStream stream)
    {
        var view = new MarkdownView { IsVisible = false };
        var waiting = new TextBlock { Text = "•", FontSize = 18, Foreground = MemberColor(agent), LetterSpacing = 2 };
        var steps = new SelectableTextBlock { FontSize = 11.5, Foreground = TrayvoraTheme.Muted, TextWrapping = TextWrapping.Wrap, IsVisible = false, LineHeight = 17 };
        var log = WorkLogPanel(steps);
        var stepFile = TrayvoraTheme.Chip("Open step file");
        stepFile.IsVisible = false;
        stepFile.Click += (_, _) =>
        {
            if (_room is not { } room || WorkspaceFor(room, agent) is not { } workspace ||
                stream.CurrentStep?.FileReference is not { } reference) return;
            try { OpenExplorerFile(FilePreview.ResolvePath(reference, false, workspace), workspace); }
            catch (Exception error) when (error is IOException or ArgumentException or UnauthorizedAccessException or NotSupportedException)
            { _status.Text = error.Message; }
        };
        var askStep = TrayvoraTheme.Chip("Ask about this step");
        askStep.Click += (_, _) =>
        {
            var step = !string.IsNullOrWhiteSpace(steps.SelectedText) ? steps.SelectedText
                : stream.CurrentStep?.Label ?? stream.Snapshot().Activity;
            if (!string.IsNullOrWhiteSpace(step)) ComposeContext(agent, $"Regarding this {agent} step:\n{step}\n\n");
            else _status.Text = "Waiting for the first reported step.";
        };
        log.IsVisible = false;
        var stop = new Button { Content = $"Stop {agent}" };
        TrayvoraTheme.Ghost(stop);
        stop.Click += (_, _) =>
        {
            if (CurrentRun is not { } run || !run.ActiveStops.TryGetValue(agent, out var request)) return;
            stop.IsEnabled = false;
            stream.Activity("Stop requested", record: false);
            request.Cancel();
        };
        var activity = new TextBlock { FontSize = 11, Foreground = TrayvoraTheme.Muted, MaxHeight = 23, MaxWidth = 450, VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis };
        activity.PointerPressed += (_, _) => log.IsExpanded = !log.IsExpanded;
        var meta = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 8,
            Children = { new TextBlock { Text = DisplayName(agent), FontWeight = FontWeight.SemiBold, FontSize = 12.5, Foreground = MemberColor(agent) }, stop },
        };
        var trace = new AgentTracePanel(live: true);
        var column = new StackPanel { Spacing = 4, Children = { meta, TrayvoraTheme.Row(activity, askStep, stepFile), trace, log, waiting, view } };
        var row = TimelineRow(agent, column);
        Button? steer = null;
        if (SupportsLiveInput || agent == DiscussionMember.Codex || stream.Steer is not null)
        {
            steer = new Button { Content = "Clarify current task", IsVisible = false };
            TrayvoraTheme.Ghost(steer);
            ToolTip.SetTip(steer, $"Send the text in the editor to this active {agent} task. Enter does the same for the selected agent.");
            steer.Click += async (_, _) =>
            {
                if (_room is { } room && _editor.Text?.Trim() is { Length: > 0 and <= MaxLength } draft &&
                    !InCommandMode && !Attachments.Copying && Attachments.Files.Count == 0)
                    await SendFollowUpAsync(room, agent, stream, draft);
            };
            meta.Children.Add(steer);
        }
        _live[agent] = new LiveBubble(stream, row, view, activity, waiting, steps, log) { Steer = steer, StepFile = stepFile, TracePanel = trace };
        _messages.Children.Add(row);
        UpdateLive();
        ScrollToEnd();
    }

    /// <summary>Copies the latest text of every live reply into its bubble (called on a short timer).</summary>
    private void UpdateLive()
    {
        var grew = false;
        foreach (var bubble in _live.Values)
        {
            if (bubble.Steer is { } steer) steer.IsVisible = bubble.Stream.Steer is not null;
            var (text, activity, version) = bubble.Stream.Snapshot();
            var seconds = (int)(DateTime.Now - bubble.Started).TotalSeconds;
            var doing = activity ?? (text.Length == 0 ? "is working" : "is writing");
            var current = bubble.Stream.CurrentStep;
            if (bubble.StepFile is { } file) file.IsVisible = current?.FileReference is not null;
            bubble.Activity.Text = current is { } step && (step.State == "running" || activity is null && text.Length == 0)
                ? step.State == "running" ? $"{step.Label} · {(int)(DateTimeOffset.Now - step.Started).TotalSeconds} s"
                    : $"{step.Label.ReplaceLineEndings(" ")} · {step.State ?? "reported"}"
                : $"{doing}… · {seconds} s";
            if (text.Length == 0) bubble.Waiting.Text = new string('•', 1 + (int)(DateTime.Now - bubble.Started).TotalMilliseconds / 380 % 3);
            if (version == bubble.Version) continue;
            bubble.TracePanel?.Update(bubble.Stream.Trace);
            var steps = bubble.Stream.WorkLog ?? "";
            if (bubble.Steps.Text != steps)
            {
                bubble.Steps.Text = steps;
                bubble.Steps.IsVisible = steps.Length > 0;
                if (bubble.Log is { } log) log.IsVisible = steps.Length > 0;
                grew = true;
            }
            bubble.Version = version;
            bubble.Waiting.IsVisible = text.Length == 0;
            bubble.View.IsVisible = text.Length > 0;
            bubble.View.Show(text);
            grew = true;
        }
        if (grew)
        {
            UpdateWorkbenchActivity();
            if (!_live.Values.Any(bubble => bubble.View.HasSelection)) ScrollToEnd();
        }
    }

    private sealed class AgentTracePanel : StackPanel
    {
        private readonly SelectableTextBlock _summary = TraceText();
        private readonly SelectableTextBlock _details = TraceText();
        private readonly Expander _reasoning;
        private readonly Expander _operations;

        public AgentTracePanel(bool live = false)
        {
            Spacing = 4;
            _reasoning = Section("Reasoning summary", _summary, live);
            _operations = Section("Tool details", _details, false);
            _details.Classes.Add("code");
            ToolTip.SetTip(_reasoning, "Summary supplied by the agent.");
            ToolTip.SetTip(_operations, "Commands and error excerpts available in this Trayvora run.");
            Children.AddRange([_reasoning, _operations]);
            IsVisible = false;
        }

        private static SelectableTextBlock TraceText() => new()
        {
            FontSize = 12, TextWrapping = TextWrapping.Wrap, Foreground = TrayvoraTheme.Text,
        };

        private static Expander Section(string title, SelectableTextBlock text, bool expanded) => new()
        {
            Header = title, IsExpanded = expanded, IsVisible = false, HorizontalAlignment = HorizontalAlignment.Left,
            Content = new ScrollViewer { MaxHeight = 180, Content = text },
        };

        public void Update(AgentTrace? trace)
        {
            _summary.Text = trace?.ReasoningSummary;
            _details.Text = trace?.ToolDetails;
            _reasoning.IsVisible = !string.IsNullOrEmpty(_summary.Text);
            _operations.IsVisible = !string.IsNullOrEmpty(_details.Text);
            IsVisible = _reasoning.IsVisible || _operations.IsVisible;
        }
    }

    private static void AddTrace(Panel panel, AgentTrace? trace)
    {
        if (trace is null) return;
        var details = new AgentTracePanel();
        details.Update(trace);
        panel.Children.Add(details);
    }

    private static Expander WorkLogPanel(TextBlock steps, bool expanded = false) => new()
    {
        Header = "Work log", IsExpanded = expanded,
        Content = new ScrollViewer { MaxHeight = 188, Content = steps },
    };

    private Expander SavedWorkLog(string log, DiscussionMember agent)
    {
        var text = new SelectableTextBlock { Text = log, TextWrapping = TextWrapping.Wrap };
        var ask = TrayvoraTheme.Chip("Ask about selected step");
        ask.Click += (_, _) =>
        {
            var selected = string.IsNullOrWhiteSpace(text.SelectedText) ? log.Split('\n')[^1] : text.SelectedText;
            ComposeContext(agent, $"Regarding this {agent} step:\n{selected}\n\n");
        };
        return new Expander { Header = "Work log", Content = new StackPanel { Children =
            { new ScrollViewer { Content = text, MaxHeight = 188 }, ask } } };
    }

    private void ComposeContext(DiscussionMember agent, string context)
    {
        CloseCommandMode();
        SelectReplyRoute(agent == DiscussionMember.Claude ? DiscussionTarget.Claude : DiscussionTarget.Codex);
        PromptTemplates.InsertInto(_editor, context);
        DraftChanged();
        _editor.Focus();
    }

    private static string CommandTitle(DiscussionMessage message)
    {
        var profile = message.Sender == DiscussionMember.Codex && message.Command == "/mcp" && message.McpProfile is not null
            ? " · " + UiLanguage.T("Profile configuration") : "";
        return $"{message.Sender} CLI → You · {message.Command}{profile}";
    }

    private void Render(DiscussionMessage message, bool scroll = true, int insertAt = -1)
    {
        if (message.Command is { } command)
        {
            var result = new StackPanel { Spacing = 4, Margin = new Thickness(8), Children =
            {
                TrayvoraTheme.Hint(CommandTitle(message)),
                new SelectableTextBlock { Text = message.Text, TextWrapping = TextWrapping.Wrap }
            } };
            if (command == "/mcp" && openTerminal is not null && (message.Sender == DiscussionMember.Claude || message.McpProfile is not null))
            {
                var manage = new Button { Content = "Manage MCP in console" };
                TrayvoraTheme.Ghost(manage);
                ToolTip.SetTip(manage, message.Sender == DiscussionMember.Claude
                    ? "In Claude Code, type /mcp, choose a server and select Reconnect."
                    : "Open Codex and type /mcp to inspect server status.");
                manage.Click += (_, _) => OpenCommandConsole(message.Sender, message);
                result.Children.Add(manage);
            }
            Place(message, result, scroll, insertAt);
            return;
        }
        if (message.Failed)
        {
            var failedAt = message.Time.ToLocalTime();
            var failedTools = LazyTools(alignRight: false);
            var notice = new StackPanel
            {
                Spacing = 4, Margin = new Thickness(42, 0, 80, 0), HorizontalAlignment = HorizontalAlignment.Left,
                Background = Brushes.Transparent,
                Children =
                {
                    new Border
                    {
                        Background = TrayvoraTheme.RoleBrush("error-bg"), BorderBrush = TrayvoraTheme.RoleBrush("error-border"), BorderThickness = new Thickness(1),
                        CornerRadius = new CornerRadius(10), Padding = new Thickness(12, 8),
                        Child = new StackPanel
                        {
                            Spacing = 3,
                            Children =
                            {
                                new TextBlock { Text = $"{DisplayName(message.Sender)} did not answer · {failedAt:HH:mm}", FontSize = 12, FontWeight = FontWeight.SemiBold, Foreground = TrayvoraTheme.RoleBrush("error-heading") },
                                new SelectableTextBlock { Text = message.Text, FontSize = 12.5, Foreground = TrayvoraTheme.RoleBrush("error-text"), TextWrapping = TextWrapping.Wrap },
                            },
                        },
                    },
                    failedTools,
                },
            };
            if (message.WorkLog is { Length: > 0 } failedLog) notice.Children.Insert(1, SavedWorkLog(failedLog, message.Sender));
            AddTrace(notice, message.Trace);
            AttachTools(notice, failedTools, message);
            Place(message, notice, scroll, insertAt);
            return;
        }

        var sender = message.Sender;
        var mine = sender == DiscussionMember.Boss;
        var meta = new WrapPanel { Orientation = Orientation.Horizontal, ItemSpacing = 7, LineSpacing = 3 };
        meta.Children.Add(new TextBlock { Text = DisplayName(sender), FontWeight = FontWeight.SemiBold, FontSize = 13, Foreground = TrayvoraTheme.Text });
        if (message.To is { } addressee)
            meta.Children.Add(new Border
            {
                Child = new TextBlock { Text = $"→ {DisplayName(addressee)}", FontSize = 11.5, Foreground = TrayvoraTheme.Muted },
            });
        else if (mine)
            meta.Children.Add(new Border
            {
                Background = TrayvoraTheme.Elevated, CornerRadius = new CornerRadius(8), Padding = new Thickness(7, 1),
                Child = new TextBlock { Text = "→ Codex, Claude", FontSize = 11, Foreground = TrayvoraTheme.Muted },
            });
        if (message.TaskUpdate) meta.Children.Add(TrayvoraTheme.Hint("Task update"));
        if (message.PendingFor != DeliveryRecipients.None)
            meta.Children.Add(TrayvoraTheme.Hint($"{UiLanguage.T("Queued for")} {message.PendingFor}"));
        if (message.NotSentTo != DeliveryRecipients.None)
            meta.Children.Add(TrayvoraTheme.Hint($"{UiLanguage.T("Not sent to")} {message.NotSentTo}"));
        if (message.UnconfirmedFor != DeliveryRecipients.None)
            meta.Children.Add(TrayvoraTheme.Hint($"{UiLanguage.T("Delivery unconfirmed for")} {message.UnconfirmedFor}"));
        if (message.DiscussWith is { } partnerBadge)
        {
            var badge = new Border
            {
                Background = TrayvoraTheme.AccentSoft, CornerRadius = new CornerRadius(8), Padding = new Thickness(7, 1),
                Child = new TextBlock { Text = $"⇆ discuss with {DisplayName(partnerBadge)}", FontSize = 11, Foreground = MemberColor(partnerBadge) },
            };
            ToolTip.SetTip(badge, $"The agent works it out with {DisplayName(partnerBadge)} and sends you the final decision.");
            meta.Children.Add(badge);
        }
        if (message.Final)
            meta.Children.Add(new Border
            {
                Background = TrayvoraTheme.RoleBrush("success-bg"), CornerRadius = new CornerRadius(8), Padding = new Thickness(7, 1),
                Child = new TextBlock { Text = "✓ final answer", FontSize = 11, Foreground = TrayvoraTheme.Success },
            });
        if (message.RelayTo is { } relayTarget)
        {
            var badge = new Border
            {
                Background = TrayvoraTheme.Elevated, CornerRadius = new CornerRadius(8), Padding = new Thickness(7, 1),
                Child = new TextBlock { Text = $"⇄ then {DisplayName(relayTarget)}", FontSize = 11, Foreground = MemberColor(relayTarget) },
            };
            ToolTip.SetTip(badge, $"The reply is passed on to {DisplayName(relayTarget)}.");
            meta.Children.Add(badge);
        }
        if (message.ForwardedFrom is { } source)
            meta.Children.Add(new TextBlock { Text = $"forwarded from {DisplayName(source)}", FontSize = 11, FontStyle = FontStyle.Italic, Foreground = TrayvoraTheme.Muted, VerticalAlignment = VerticalAlignment.Center });
        if (message.Interrupted)
        {
            var badge = new Border
            {
                Background = TrayvoraTheme.Elevated, CornerRadius = new CornerRadius(8), Padding = new Thickness(7, 1),
                Child = new TextBlock { Text = "⏸ interrupted", FontSize = 11, Foreground = TrayvoraTheme.Warning },
            };
            ToolTip.SetTip(badge, "The agent was stopped before it finished. This is what it had written.");
            meta.Children.Add(badge);
        }
        var local = message.Time.ToLocalTime();
        var time = new TextBlock
        {
            Text = local.Date == DateTime.Today ? local.ToString("HH:mm") : local.ToString("dd.MM HH:mm"),
            FontSize = 10.5, Foreground = TrayvoraTheme.Faint, Classes = { "code" },
            VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(0, 2, 0, 0),
        };

        var header = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 6, Children = { meta, time } };
        Grid.SetColumn(time, 1);
        Control body = mine && message.ForwardedFrom is null ? UserMessage(message) : Markdown(message);
        body.HorizontalAlignment = HorizontalAlignment.Left;
        body.MaxWidth = 704;
        var tools = LazyTools(alignRight: false);
        var column = new StackPanel { Spacing = 4, Children = { header, body } };
        if (message.Decision is { } decision) column.Children.Add(DecisionCard(message, decision));
        if (message.Diff is { } diff) column.Children.Add(DiffCard(diff));
        if (message.WorkLog is { Length: > 0 } log)
        {
            var work = SavedWorkLog(log, message.Sender);
            work.HorizontalAlignment = HorizontalAlignment.Left;
            column.Children.Add(work);
        }
        AddTrace(column, message.Trace);
        if (message.Note is { Length: > 0 } note)
            column.Children.Add(new TextBlock
            {
                Text = "⚠ " + note, FontSize = 11.5, Foreground = TrayvoraTheme.Warning, TextWrapping = TextWrapping.Wrap,
                MaxWidth = BubbleWidth, HorizontalAlignment = HorizontalAlignment.Left,
            });
        if (!mine && !message.Failed && !message.Interrupted && message.To == DiscussionMember.Boss && message.Text.TrimEnd().EndsWith('?'))
        {
            var type = new Button { Content = "Reply to " + DisplayName(sender) };
            var voice = new Button { Content = "Answer by voice", IsVisible = dictate is not null };
            TrayvoraTheme.StyleControls(type, voice);
            bool Prepare()
            {
                if (_room is not { } active || InCommandMode || _commandCancel is not null) return false;
                var bound = sender == DiscussionMember.Claude ? active.Claude?.Id : active.CodexChatId;
                if (message.ThreadId is { } expected && expected != bound)
                { _status.Text = "Select the original chat before replying to this question."; return false; }
                SetTarget(sender == DiscussionMember.Claude ? DiscussionTarget.Claude : DiscussionTarget.Codex);
                _editor.Focus();
                return true;
            }
            type.Click += (_, _) => Prepare();
            voice.Click += async (_, _) => { if (Prepare()) await ToggleDictationAsync(); };
            column.Children.Add(TrayvoraTheme.Row(type, voice));
        }
        column.Children.Add(tools);
        var row = TimelineRow(sender, column);
        AttachTools(row, tools, message, body as MarkdownView);
        Place(message, row, scroll, insertAt);
    }

    private static Grid TimelineRow(DiscussionMember sender, Control column)
    {
        var fill = sender switch
        {
            DiscussionMember.Boss => TrayvoraTheme.Text,
            DiscussionMember.Claude => TrayvoraTheme.ClaudeTint,
            _ => TrayvoraTheme.AccentSoft,
        };
        var avatar = new Border
        {
            Width = 30, Height = 30, VerticalAlignment = VerticalAlignment.Top,
            Background = fill, CornerRadius = new CornerRadius(8),
            Child = new TextBlock
            {
                Text = sender switch { DiscussionMember.Boss => "Y", DiscussionMember.Claude => "✳", _ => "⌘" },
                FontSize = 15, FontWeight = FontWeight.SemiBold, HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center, Foreground = sender == DiscussionMember.Boss ? TrayvoraTheme.Surface : MemberColor(sender),
            },
        };
        Grid.SetColumn(column, 1);
        return new Grid { ColumnDefinitions = new ColumnDefinitions("30,*"), ColumnSpacing = 10, Background = Brushes.Transparent, Children = { avatar, column } };
    }

    private MarkdownView Markdown(DiscussionMessage message)
    {
        var view = FileAwareMarkdown(message.Workspace);
        view.Show(message.Text);
        return view;
    }

    private Control UserMessage(DiscussionMessage message)
    {
        var text = new SelectableTextBlock { Text = message.Text, TextWrapping = TextWrapping.Wrap, Classes = { "chat-text" } };
        if (_room is not { } room) return text;
        var folder = AttachmentsFolder(room);
        var files = ComposerAttachments.FilesIn(message.Text, folder);
        if (files.Count == 0) return text;
        text.Text = ComposerAttachments.WithoutFiles(message.Text);
        var body = new StackPanel { Spacing = 6, Children = { text } };
        var images = files.Where(ComposerAttachments.IsImage).ToArray();
        if (images.Length > 0)
        {
            var thumbnails = FileAwareMarkdown(message.Workspace);
            thumbnails.ShowAttachedImages(images);
            body.Children.Add(thumbnails);
        }
        foreach (var path in files.Where(path => !ComposerAttachments.IsImage(path)))
        {
            var link = TrayvoraTheme.Chip(Path.GetFileName(path) + " ↗");
            link.HorizontalAlignment = HorizontalAlignment.Left;
            ToolTip.SetTip(link, path);
            link.Click += (_, _) => ShowWorkbenchPreview(path, folder, folder, room, literalPath: true);
            body.Children.Add(link);
        }
        return body;
    }

    private MarkdownView FileAwareMarkdown(string? workspace)
    {
        var room = _room;
        var attachments = room is null ? null : AttachmentsFolder(room);
        return new MarkdownView(fontSize: 15)
        {
            PreviewImage = path => FilePreview.ReadThumbnailAsync(path, workspace, attachments),
            OpenHtml = html =>
            {
                if (room is not null) ShowWorkbenchPreview("Preview.html", null, null, room, inlineHtml: html);
            },
            OpenFile = path =>
            {
                if (room is null) return;
                ShowWorkbenchPreview(path, workspace, attachments, room);
            },
        };
    }

    private void Place(DiscussionMessage message, Control control, bool scroll, int insertAt)
    {
        if (insertAt >= 0) _messages.Children.Insert(insertAt, control);
        else _messages.Children.Add(control);
        _rendered[message] = control;
        if (scroll) ScrollToEnd();
    }

    /// <summary>An empty toolbar that keeps its height; buttons and the right-click menu are built on first hover.</summary>
    private static StackPanel LazyTools(bool alignRight) => new()
    {
        Orientation = Orientation.Horizontal, Spacing = 2, Opacity = 0, MinHeight = 26,
        HorizontalAlignment = alignRight ? HorizontalAlignment.Right : HorizontalAlignment.Left,
    };

    private void AttachTools(Control owner, StackPanel tools, DiscussionMessage message, MarkdownView? view = null)
    {
        void Build()
        {
            if (tools.Children.Count > 0) return;
            owner.ContextMenu = FillTools(tools, message, view);
        }
        owner.PointerEntered += (_, _) => { Build(); tools.Opacity = 1; };
        owner.PointerExited += (_, _) => tools.Opacity = 0;
        owner.ContextRequested += (_, args) =>
        {
            if (owner.ContextMenu is not null) return;
            Build();
            owner.ContextMenu?.Open(owner);
            args.Handled = true;
        };
    }

    /// <summary>Agents this message can still be forwarded to (never back to its author or to whoever already got it).</summary>
    internal static IEnumerable<DiscussionMember> ForwardTargets(DiscussionMessage message) =>
        new[] { DiscussionMember.Codex, DiscussionMember.Claude }.Where(target =>
            !message.Failed && target != message.Sender && message.To != target
            && !(message.Sender == DiscussionMember.Boss && message.To is null));

    /// <summary>Hover toolbar under a message plus the same actions in a right-click menu.</summary>
    private ContextMenu FillTools(StackPanel tools, DiscussionMessage message, MarkdownView? view = null)
    {
        var items = new List<MenuItem>();

        void Add(string glyph, string? label, string name, Func<Task> action, bool danger = false)
        {
            var content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 5 };
            content.Children.Add(new TextBlock { Text = glyph, FontFamily = IconFont, FontSize = 12, VerticalAlignment = VerticalAlignment.Center });
            if (label is not null) content.Children.Add(new TextBlock { Text = label, FontSize = 11.5, VerticalAlignment = VerticalAlignment.Center });
            var button = new Button { Content = content, Padding = new Thickness(7, 3), MinHeight = 0 };
            TrayvoraTheme.Ghost(button);
            if (danger) button.Foreground = TrayvoraTheme.RoleBrush("error-heading");
            ToolTip.SetTip(button, name);
            Avalonia.Automation.AutomationProperties.SetName(button, name);
            button.Click += async (_, _) => await action();
            tools.Children.Add(button);
            var item = new MenuItem { Header = name, Icon = new TextBlock { Text = glyph, FontFamily = IconFont, FontSize = 12 } };
            item.Click += async (_, _) => await action();
            items.Add(item);
        }

        if (message.Sender != DiscussionMember.Boss && !message.Failed && message.Command is null)
        {
            var reviewer = OtherAgent(message.Sender);
            Add("⇄", "Review", $"Request review from {reviewer}", () => RequestReviewAsync(message, reviewer));
        }
        var asideTarget = message.Sender == DiscussionMember.Boss ? message.To ?? DiscussionMember.Codex : message.Sender;
        Add("⑂", "Ask aside", $"Start a side question for {asideTarget}", () => OpenAsideAsync(message, asideTarget));
        if (_room?.ParentRoom is not null && message.Sender != DiscussionMember.Boss)
            Add("↩", "Use in task", "Bring this answer to the parent discussion", () => ReturnFromAsideAsync(message));
        Add("◆", null, "Pin to shared brief", () => PinBriefAsync(message));
        if (view is not null)
        {
            Add("", "Select", "Select plain text across the whole message (Esc to return)", () => { view.ToggleSelecting(); return Task.CompletedTask; });
            var all = new MenuItem { Header = "Select all text", Icon = new TextBlock { Text = "", FontFamily = IconFont, FontSize = 12 } };
            all.Click += (_, _) => { if (view.Selecting) view.ToggleSelecting(); view.ToggleSelecting(selectAll: true); };
            items.Add(all);
        }
        Add(TrayvoraTheme.IconCopy, null, "Copy message", async () =>
        {
            if (TopLevel.GetTopLevel(this)?.Clipboard is { } clipboard)
                await Avalonia.Input.Platform.ClipboardExtensions.SetTextAsync(clipboard, view?.SelectedExcerpt ?? view?.CopyText ?? message.Text);
            _status.Text = "Copied.";
        });
        if (message.DeliveryProfile is { } profile && message.DeliveryId is { } delivery && message.ThreadId is { } thread && _room is { } room && CheckDelivery is { } check)
            Add("↻", "Check reply", "Check delivery without sending again", () => CheckDesktopReplyAsync(room, message, delivery, profile, thread, check));
        if (message.ThreadId is { } id && id != Guid.Empty && message.Sender == DiscussionMember.Codex && message.DesktopThread)
            Add("↗", "Open chat", "Open this thread in Codex Desktop", async () =>
            {
                if (TopLevel.GetTopLevel(this)?.Launcher is { } launcher) await launcher.LaunchUriAsync(new Uri($"codex://threads/{id}"));
            });
        if (message.PendingFor != DeliveryRecipients.None && message.PostId is not null)
        {
            Add("×", "Remove from queue", "Keep the message in history and cancel its waiting deliveries",
                () => ChangeQueuedAsync(message, edit: false));
            if (message.Sender == DiscussionMember.Boss && message.ResolvesDecision is null)
                Add("", "Edit queued message", "Move the waiting message to the editor", () => ChangeQueuedAsync(message, edit: true));
        }
        if (message.NotSentTo != DeliveryRecipients.None && message.PendingFor == DeliveryRecipients.None
            && message.UnconfirmedFor == DeliveryRecipients.None && message.Sender == DiscussionMember.Boss)
        {
            if (message.ResolvesDecision is not null)
            {
                if (_room is { } decisionRoom && message.PostId is { } decisionPost)
                    Add("↻", "Retry unsent decision", "Send only to the original chats that did not receive this decision",
                        () => RetryDecisionAsync(decisionRoom, decisionPost));
            }
            else
                Add("↻", "Retry unsent message", "Load the message into the editor with its original recipients",
                    () => { RestorePostDraft(message, message.NotSentTo); return Task.CompletedTask; });
        }
        if (!message.Failed)
        {
            // Reply: the message is quoted in the text box, where you can edit it and add your answer before sending.
            var replyTo = message.Sender == DiscussionMember.Claude ? DiscussionTarget.Claude : DiscussionTarget.Codex;
            Add("", "Reply", $"Reply (quote in the text box, to {(replyTo == DiscussionTarget.Claude ? "Claude" : "Codex")})", () => { QuoteInEditor(message, replyTo); return Task.CompletedTask; });
            var other = replyTo == DiscussionTarget.Claude ? DiscussionTarget.Codex : DiscussionTarget.Claude;
            var otherItem = new MenuItem { Header = $"Reply to {(other == DiscussionTarget.Claude ? "Claude" : "Codex")} with this quote", Icon = new TextBlock { Text = "", FontFamily = IconFont, FontSize = 12 } };
            otherItem.Click += (_, _) => QuoteInEditor(message, other);
            items.Add(otherItem);
        }
        if (Speak is { } speak && message.Sender != DiscussionMember.Boss && !message.Failed)
        {
            Add("♪", null, "Read full reply", () => speak(message.Text));
            var paragraphs = message.Text.ReplaceLineEndings("\n").Split("\n\n", StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
            if (paragraphs.Length > 1) Add("♪", null, "Read last paragraph", () => speak(paragraphs[^1]));
        }
        foreach (var target in ForwardTargets(message))
            Add("", target.ToString(), $"Forward to {target}", () => ForwardAsync(message, target));
        Add(TrayvoraTheme.IconClear, null, "Delete from this session", () =>
        {
            DeleteMessage(message);
            return Task.CompletedTask;
        }, danger: true);

        return new ContextMenu { ItemsSource = items };
    }

    private async Task RecoverSavedDesktopRepliesAsync(DiscussionRoom room)
    {
        if (CheckDelivery is not { } check) return;
        foreach (var message in room.Messages.Where(message => message.DeliveryId is not null).ToArray())
        {
            if (room.IsDeleted || !ReferenceEquals(room, _room)) return;
            if (message is { DeliveryId: { } delivery, DeliveryProfile: { } profile, ThreadId: { } thread })
                await CheckDesktopReplyAsync(room, message, delivery, profile, thread, check, automatic: true);
        }
    }

    private async Task CheckDesktopReplyAsync(DiscussionRoom room, DiscussionMessage message, Guid delivery, string profile, Guid thread,
        Func<string, Guid, Guid, CancellationToken, Task<DesktopTurn?>> check, bool automatic = false)
    {
        bool DesktopDeliveryIsLive() => _runs.TryGetValue(room.Id, out var run)
            && run.Live.TryGetValue(DiscussionMember.Codex, out var live) && live.DesktopDeliveryId == delivery;

        if (room.IsDeleted) return;
        if (DesktopDeliveryIsLive())
        {
            if (!automatic) _status.Text = "Trayvora is already following this delivery.";
            return;
        }
        if (_replyWrites.ContainsKey(delivery) || !_replyChecks.Add(delivery)) return;
        try
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(30));
            var turn = message.RemoteTurnId is { } turnId && CheckRemoteTurn is { } checkTurn
                ? await checkTurn(profile, thread, turnId, timeout.Token)
                : await check(profile, thread, delivery, timeout.Token);
            if (room.IsDeleted || DesktopDeliveryIsLive() || _replyWrites.ContainsKey(delivery)) return;
            var marker = room.Messages.Find(item => item.DeliveryId == delivery);
            if (marker is null) return;
            if (turn is null)
            {
                if (!automatic && ReferenceEquals(room, _room)) _status.Text = "No matching reply yet. Open the Desktop chat to check.";
                return;
            }
            if (automatic && !turn.IsTerminal) return;

            var replacement = turn.Id.Length == 0 ? marker : marker with { RemoteTurnId = turn.Id };
            if (turn.IsTerminal)
            {
                var work = new ReplyStream();
                foreach (var entry in turn.Activity) work.Observe(entry);
                work.FinishActivity(turn.Status == "interrupted");
                var request = marker.DeliveryPostId is { } postId ? room.Messages.Find(message => message.PostId == postId) : null;
                var recipients = request?.DiscussWith is null ? DeliveryRecipients.Codex : DeliveryRecipients.Codex | DeliveryRecipients.Claude;
                var decision = turn.Status == "completed" && !string.IsNullOrEmpty(turn.Answer)
                    ? DecisionRequest.Parse(StripAddress(turn.Answer), recipients, WithRealizedCodexRoute(room, marker.DecisionAudience)) : null;
                replacement = replacement with
                {
                    Decision = decision, ActivityAt = DateTimeOffset.UtcNow, DeliveryId = null, Text = decision?.Question ?? (string.IsNullOrEmpty(turn.Answer) ? turn.Status : turn.Answer),
                    Failed = turn.Status == "failed", Interrupted = turn.Status == "interrupted", WorkLog = work.WorkLog,
                };
            }

            if (!await CommitDesktopReplyAsync(room, delivery, replacement, preserveReply: automatic))
            {
                if (!automatic && !room.IsDeleted && ReferenceEquals(room, _room))
                    _status.Text = "Could not save the recovered reply. Check access to the settings folder, then use Check reply again.";
                return;
            }
            if (!ReferenceEquals(room, _room)) return;
            _status.Text = turn.IsTerminal ? "Saved the Codex Desktop reply."
                : turn.Status == "interrupted" ? "Codex has yet to confirm the stop. Use Check reply again or open the chat."
                : $"Delivery · {turn.Status}";
        }
        catch (Exception error)
        {
            if (!automatic && !room.IsDeleted && ReferenceEquals(room, _room)) _status.Text = ErrorLog.Redact(error.Message);
        }
        finally { _replyChecks.Remove(delivery); }
    }

    /// <summary>The message as a Markdown quote ("> " before each line) with who wrote it.</summary>
    internal static string Quote(DiscussionMessage message) =>
        $"> {DisplayName(message.Sender)} wrote:\n" + string.Join("\n", message.Text.Trim().ReplaceLineEndings("\n").Split('\n').Select(line => "> " + line)) + "\n\n";

    /// <summary>Puts the quoted message into the text box, chooses who gets the reply and leaves the cursor after the quote.</summary>
    private void QuoteInEditor(DiscussionMessage message, DiscussionTarget to)
    {
        var current = _editor.Text ?? "";
        var quote = Quote(message);
        _editor.Text = string.IsNullOrWhiteSpace(current) ? quote : current.TrimEnd() + "\n\n" + quote;
        _editor.CaretIndex = _editor.Text.Length;
        SetTarget(to);
        _editor.Focus();
        _status.Text = $"Quoted. Edit it, add your answer and press Enter to send to {(to == DiscussionTarget.Claude ? "Claude" : "Codex")}.";
    }

    private async Task ChangeQueuedAsync(DiscussionMessage message, bool edit)
    {
        if (_room is not { } room || CurrentRun is not { } run || message.PostId is not { } post) return;
        var index = room.Messages.FindIndex(item => item.PostId == post);
        if (index < 0 || room.Messages[index] is not { PendingFor: not DeliveryRecipients.None } current) return;
        if (edit && current.ResolvesDecision is not null) return;
        if (edit && (!string.IsNullOrWhiteSpace(_editor.Text) || Attachments.Files.Count > 0))
        {
            _status.Text = "Clear or send the current draft before editing the queued message.";
            return;
        }
        run.RemovedPosts.Add(post);
        var queued = current.PendingFor;
        await ReplaceMessage(room, index, current with { PendingFor = DeliveryRecipients.None, NotSentTo = current.NotSentTo | queued });
        if (edit && ReferenceEquals(room, _room)) RestorePostDraft(current, queued);
    }

    private void RestorePostDraft(DiscussionMessage message, DeliveryRecipients targets)
    {
        if (!string.IsNullOrWhiteSpace(_editor.Text) || Attachments.Files.Count > 0)
        {
            _status.Text = "Clear or send the current draft first.";
            return;
        }
        if (_room is not { } room) return;
        var files = ComposerAttachments.FilesIn(message.Text, AttachmentsFolder(room));
        _draftDiff = message.Diff;
        _editor.Text = ComposerAttachments.WithoutFiles(message.Text);
        Attachments.Restore(files);
        _relayFromCodex = targets == DeliveryRecipients.Codex && message.RelayTo == DiscussionMember.Claude;
        _relayFromClaude = targets == DeliveryRecipients.Claude && message.RelayTo == DiscussionMember.Codex;
        _discussTogether = message.DiscussWith is not null;
        SetTarget(targets == DeliveryRecipients.Claude ? DiscussionTarget.Claude
            : targets == (DeliveryRecipients.Claude | DeliveryRecipients.Codex) ? DiscussionTarget.Both : DiscussionTarget.Codex);
        _editor.CaretIndex = _editor.Text.Length;
        _editor.Focus();
    }

    /// <summary>Removes a message from Trayvora's saved view only; the agents keep their own chat history.</summary>
    private void DeleteMessage(DiscussionMessage message)
    {
        if (_room is not { } room) return;
        if (message.PendingFor != DeliveryRecipients.None)
        {
            _status.Text = "Use Remove from queue before deleting a waiting message.";
            return;
        }
        var index = room.Messages.FindIndex(item => ReferenceEquals(item, message));
        if (index < 0) return;
        room.Messages.RemoveAt(index);
        if (index < _shownFrom) _shownFrom--;
        UpdateTimelineDate();
        _ = Persist(room);
        if (_rendered.Remove(message, out var control)) _messages.Children.Remove(control);
        UpdateEarlier();
        if (room.Messages.Count == 0)
        {
            _messages.Children.Clear();
            ShowEmptyState();
            foreach (var bubble in _live.Values) _messages.Children.Add(bubble.Row);
        }
        RefreshList();
        _status.Text = "Message removed from this session. Codex and Claude keep their own history.";
    }

    /// <summary>Scrolls to the newest message when the reader is already at the bottom (or when forced); otherwise shows the jump button.</summary>
    private void ScrollToEnd(bool force = false)
    {
        if (!force && !_stick)
        {
            _jump.IsVisible = true;
            return;
        }
        _stick = true;
        _jump.IsVisible = false;
        Dispatcher.UIThread.Post(() =>
        {
            if (_room?.Messages.Count > 0 || _live.Count > 0) _scroll.ScrollToEnd();
        }, DispatcherPriority.Background);
    }

    private static string DisplayName(DiscussionMember member) => member == DiscussionMember.Boss ? "You" : member.ToString();
    private static string Initials(DiscussionMember member) => member switch { DiscussionMember.Codex => "Cx", DiscussionMember.Claude => "Cl", _ => "Y" };
    private static IBrush MemberColor(DiscussionMember member) => member switch
    {
        DiscussionMember.Codex => TrayvoraTheme.CodexColor,
        DiscussionMember.Claude => TrayvoraTheme.ClaudeColor,
        _ => TrayvoraTheme.BossColor,
    };
}
