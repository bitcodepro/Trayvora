using DiscussionTarget = VoiceAgent.Desktop.DiscussionWindow.DiscussionTarget;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using Avalonia.Threading;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Media;
using VoiceAgent.Application;
using VoiceAgent.Codex;
using VoiceAgent.Speech;
using VoiceAgent.Infrastructure;

namespace VoiceAgent.Desktop;

internal sealed class VoiceOverlay : Window
{
    private readonly IAudioRecorder _recorder;
    private readonly ISpeechTranscriber _transcriber;
    private readonly WhisperModel _model;
    private readonly SpeechSettings? _speech;
    private VoiceShortcutMode _recordMode;
    private TranscriptPreview? _preview;
    public string? PreviewSendShortcut { get; set; }
    public bool HasDraftPreview => _preview?.HasDraft == true;
    private bool _transcribing;
    public event Action<AgentState>? AgentStateChanged;

    /// <summary>Status of the computer-sound shortcut. It shows no window (nothing visible when the screen is shared), only the tray tooltip.</summary>
    public event Action<string>? QuietNotice;
    public AgentState CurrentAgentState =>
        _stop is { IsCancellationRequested: false } && _operation?.IsCancellationRequested == false ? AgentState.Recording :
        _transcribing ? AgentState.Transcribing :
        _codexAbort is not null ? AgentState.Sending :
        _suspended || _operation is not null || _discussion?.IsRunning == true ? AgentState.Busy : AgentState.Ready;
    private readonly CodexSession _codex;
    private readonly DesktopChatPanel? _sharedChat;
    private readonly ReplyAudioPanel? _replyAudio;
    private readonly ComboBox _mode = new() { ItemsSource = new[] { "Codex · computer tasks", "Questions · short memory", "Questions · long memory", "Claude Code" }, SelectedIndex = 0 };
    private readonly Button _clearQuestions = new() { Content = "New conversation" };
    private readonly ComboBox _questionRecognizer = new() { ItemsSource = Recognizers.Choices, SelectedIndex = 0, MinWidth = 170 };
    private readonly List<QuestionExchange> _questions = [];
    private bool ClaudeActive => _mode.SelectedIndex == 3;
    private ClaudeChat? _claudeChat;
    private DiscussionWindow? _discussion;
    private readonly CheckBox _followIde = new() { Content = "Follow active IDE session" };
    private bool _readingIde;
    private readonly Panel _root = new();
    private Control? _appView;
    private readonly TextBox _claudeExe = new() { PlaceholderText = "Auto-detect Claude Code (optional override)" };
    private readonly TextBox _claudeProfile = new() { PlaceholderText = @"E:\path\Claude profile" };
    private readonly TextBox _claudeSearch = new() { PlaceholderText = "Filter Claude chats" };
    private readonly ComboBox _claudeChats = new() { PlaceholderText = "Choose a Claude session" };
    private IReadOnlyList<ClaudeChat> _claudeItems = [];
    private bool QuestionsActive => _mode.SelectedIndex is 1 or 2;
    private bool LongQuestionsActive => _mode.SelectedIndex == 2;
    private string? _memoryFile;
    private QuestionMemory _memory = new([], null, 0);
    private bool _memoryReadFailed;
    private readonly TextBlock _destination = new() { TextWrapping = TextWrapping.Wrap, FontWeight = FontWeight.SemiBold };
    private readonly TextBlock _modeHint = new() { TextWrapping = TextWrapping.Wrap };
    private readonly TextBlock _stateText = new();
    private readonly Border _stateDot = TrayvoraTheme.Dot(TrayvoraTheme.Success, 7);
    private Button[] _modeButtons = [];
    private StackPanel? _recordContent;
    private readonly TextBlock _recordIcon = new() { FontFamily = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets"), FontSize = 14, VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center };
    private readonly TextBlock _recordLabel = new() { VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center };
    private readonly string? _settingsDirectory;
    private readonly ComboBox _route = new()
    {
        ItemsSource = new[] { "Automatic (Git via Revqora)", "Direct Git · branch and HEAD", "Revqora MCP", "Codex chat" },
        SelectedIndex = 0,
    };
    public string? LocalWorkspace { get; set; }
    private readonly RequestHistory _history;
    private HistoryWindow? _historyWindow;
    private readonly ComboBox _chats = new() { MinWidth = 190 };
    private readonly Button _newChat = new() { Content = "New chat" };
    private Guid _chatId;
    private bool _loadingChats;
    private readonly Button _send = new() { Content = "Send to Codex", IsEnabled = false };
    private readonly TextBox _answer = new()
    {
        AcceptsReturn = true, Height = 180, TextWrapping = TextWrapping.Wrap, PlaceholderText = "Type or paste text to test playback",
    };
    private readonly ChatFeed _feed = new();
    private Task? _codexRun;
    private CancellationTokenSource? _codexAbort;
    private bool _emergencyRequested;
    private readonly ComboBox _microphone = new() { MinWidth = 230 };
    private readonly ComboBox _language = new() { ItemsSource = new[] { "Auto", "Русский", "Українська", "English" }, SelectedIndex = 0 };
    private readonly string[] _languageCodes = ["auto", "ru", "uk", "en"];
    private readonly Button _record = new() { Content = "Record", IsEnabled = false };
    private readonly Button _cancel = new() { Content = "Cancel", IsEnabled = false };
    private readonly Button _download = new() { Content = "Download selected Whisper model" };
    private readonly Button _refresh = new() { Content = "Refresh devices" };
    private readonly TextBlock _hotkeyMessage = new() { TextWrapping = TextWrapping.Wrap };
    private readonly TextBlock _status = new() { TextWrapping = TextWrapping.Wrap };
    private readonly ProgressBar _progress = new() { Minimum = 0, Maximum = 100, IsVisible = false };
    private readonly TextBox _transcript = new()
    {
        VerticalContentAlignment = Avalonia.Layout.VerticalAlignment.Top, AcceptsReturn = true, MinHeight = 100, TextWrapping = TextWrapping.Wrap, MaxLength = 16000, PlaceholderText = "Type a message or edit your transcript",
    };
    private readonly Microphone _defaultMicrophone = new("", "Windows default microphone");
    private CancellationTokenSource? _operation;
    private CancellationTokenSource? _stop;
    private bool _loadingDevices;
    private bool _modelNeedsReplacement;
    private bool _refreshOnResume;
    private bool _suspended;
    public event Action<RequestStatus>? RequestEnded;

    public VoiceOverlay(IAudioRecorder recorder, ISpeechTranscriber transcriber, WhisperModel model, CodexSession codex, RequestHistory history, string hotkeyMessage, SpeechSettings? speech = null, string? settingsDirectory = null)
    {
        _recorder = recorder;
        _transcriber = transcriber;
        _model = model;
        _speech = speech;
        _settingsDirectory = settingsDirectory;
        TrayvoraTheme.Apply(this);
        TrayvoraTheme.Primary(_record);
        TrayvoraTheme.Primary(_send);
        _codex = codex;
        _history = history;
        if (settingsDirectory is not null)
        {
            _memoryFile = Path.Combine(AppContext.BaseDirectory, "Memory", "questions.json");
            _sharedChat = new DesktopChatPanel(settingsDirectory);
            _replyAudio = new ReplyAudioPanel(settingsDirectory, () => _answer.Text, _sharedChat.AutoPlaybackControl,
                () => OperatingSystem.IsWindows() ? _speech?.Current.ProtectedKey : null);
            _replyAudio.PreferencesRequested += () =>
            {
                SettingsRequested?.Invoke(SettingsCategory.Audio);
                _replyAudio.Preferences.IsExpanded = true;
                _replyAudio.Preferences.BringIntoView();
            };
            _answer.TextChanged += (_, _) => _replyAudio.Refresh(_operation is null && !_suspended);
            _sharedChat.TargetChanged += () =>
            {
                _preview?.Hide();
                _replyAudio.Stop();
                _answer.Clear();
                RefreshControls();
            };
        }
        _answer.TextChanged += (_, _) => _feed.Update(_answer.Text);
        if (_replyAudio is not null) _feed.Speak = text => _replyAudio.ReadAsync(text);
        _feed.OpenFile = (path, entry) => ShowFile(path, entry.Workspace, null, request =>
        {
            var claude = request.Target == DiscussionTarget.Claude;
            if (_suspended || _operation is not null) return "Wait for the current request to finish.";
            if (request.Question is not null)
            {
                if (claude && _claudeChat is null) return "Select a Claude Code session first.";
                _codexRun = claude ? SendClaudeAsync(request.Text)
                    : _sharedChat?.HasChat == true ? SendSharedTrackedAsync(request.Text, silent: false)
                    : SendAsync(request.Text, RequestRoute.Codex);
                return null;
            }
            _mode.SelectedIndex = claude ? 3 : 0;
            CloseDiscussion();
            PromptTemplates.InsertInto(_transcript, request.Text);
            return null;
        });
        _feed.Reply = quote => { PromptTemplates.InsertInto(_transcript, quote); _transcript.CaretIndex = _transcript.Text?.Length ?? 0; };
        SetHotkeyMessage(hotkeyMessage);
        Title = "Trayvora";
        Width = 1060;
        Height = 760;
        MinWidth = 760;
        MinHeight = 560;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;

        _send.Click += async (_, _) =>
        {
            _codexRun = SendToActiveChatAsync();
            await _codexRun;
        };
        _chats.SelectionChanged += async (_, _) =>
        {
            if (!_loadingChats && _operation is null && _chats.SelectedItem is Conversation chat)
                await OpenChatAsync(chat.Id);
        };
        _newChat.Click += async (_, _) =>
        {
            if (_operation is not null) return;
            try
            {
                var id = Guid.NewGuid();
                var (chats, _) = _history.Conversations();
                var number = chats.Count + 1;
                while (chats.Any(chat => chat.Title == $"Chat {number}")) number++;
                _history.AddConversation(id, $"Chat {number}");
                await OpenChatAsync(id);
            }
            catch (Exception)
            {
                _status.Text = "Could not create a chat. Check access to the history folder.";
            }
        };
        var discussionButton = TrayvoraTheme.NavItem(TrayvoraTheme.IconGroup, "Discussions", "You · Codex · Claude");
        discussionButton.Background = TrayvoraTheme.AccentSoft;
        discussionButton.Foreground = TrayvoraTheme.Text;
        discussionButton.BorderBrush = TrayvoraTheme.RoleBrush("accent-pressed");
        discussionButton.BorderThickness = new Thickness(1);
        discussionButton.Click += (_, _) => OpenDiscussion();
        var historyButton = TrayvoraTheme.NavItem(TrayvoraTheme.IconHistory, "History", "Past requests");
        var audioToTextButton = TrayvoraTheme.NavItem("\uE8D6", "Audio to text", "MP3, WAV → text");
        var textToAudioButton = TrayvoraTheme.NavItem("\uE767", "Text to audio", "Text → speech file");
        audioToTextButton.Click += (_, _) => { if (OperatingSystem.IsWindows()) OpenAudioToText(); };
        textToAudioButton.Click += (_, _) => { if (OperatingSystem.IsWindows()) OpenTextToAudio(); };
        var activityButton = TrayvoraTheme.NavItem(TrayvoraTheme.IconHistory, "Activity", "Shortcuts · OpenAI requests");
        activityButton.Click += (_, _) => OpenActivity();
        var errorLogButton = TrayvoraTheme.NavItem("", "Error log", "Errors of the last 7 days");
        errorLogButton.Click += (_, _) => OpenErrorLog();
        var terminalButton = TrayvoraTheme.NavItem("", "Terminal", "Claude Code · Codex CLI");
        terminalButton.Click += (_, _) =>
        {
            if (!OperatingSystem.IsWindows()) return;
            if (_terminal?.IsVisible == true) HideTerminal();
            else ShowTerminal(TerminalKind.Claude);
        };
        terminalButton.IsVisible = settingsDirectory is not null && OperatingSystem.IsWindows();
        _terminalButton = terminalButton;
        audioToTextButton.IsVisible = textToAudioButton.IsVisible = settingsDirectory is not null && OperatingSystem.IsWindows();
        _chatGptButton = TrayvoraTheme.NavItem("\uE77B", "ChatGPT", "Checking…");
        _claudeButton = TrayvoraTheme.NavItem("\uE77B", "Claude", "Checking…");
        _chatGptButton.Click += (_, _) => ShowAccounts();
        _claudeButton.Click += (_, _) => ShowAccounts();
        _chatGptButton.IsVisible = _claudeButton.IsVisible = settingsDirectory is not null;
        historyButton.Click += async (_, _) => await ShowHistoryAsync();
        _transcript.TextChanged += (_, _) => RefreshControls();
        _record.Click += async (_, _) => await ToggleRecordingAsync(_stop is null ? VoiceShortcutMode.MainWindow : _recordMode);
        _cancel.Click += (_, _) => Cancel();
        _download.Click += async (_, _) => await DownloadAsync();
        _refresh.Click += async (_, _) => await RefreshDevicesAsync();
        KeyDown += (_, args) =>
        {
            if (args.Key != Key.Escape)
            {
                return;
            }

            if (_operation is null)
            {
                Hide();
            }
            else
            {
                Cancel();
            }

            args.Handled = true;
        };

        static Grid Stretch(Control main, Control side)
        {
            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 8 };
            Grid.SetColumn(side, 1);
            grid.Children.AddRange([main, side]);
            return grid;
        }
        var trayvoraChat = TrayvoraTheme.Field("Trayvora chat", Stretch(_chats, _newChat));
        var routing = TrayvoraTheme.Field("Routing", _route);
        var audioGrid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,*"), ColumnSpacing = 12, RowDefinitions = new RowDefinitions("Auto,Auto"), RowSpacing = 10 };
        var micField = TrayvoraTheme.Field("Microphone", Stretch(_microphone, _refresh));
        var langField = TrayvoraTheme.Field("Transcription language", _language);
        Grid.SetColumn(langField, 1);
        Grid.SetRow(trayvoraChat, 1);
        Grid.SetRow(routing, 1);
        Grid.SetColumn(routing, 1);
        audioGrid.Children.AddRange([micField, langField, trayvoraChat, routing]);
        var localSettings = new Expander
        {
            Header = "Microphone, language and routing",
            Content = new StackPanel { Spacing = 12, Children = { audioGrid, _hotkeyMessage } },
        };
        _hotkeyMessage.Foreground = TrayvoraTheme.Faint;
        _hotkeyMessage.FontSize = 11.5;
        _hotkeyMessage.LineHeight = 18;
        _status.Foreground = TrayvoraTheme.Muted;
        _status.FontSize = 12;
        _status.VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center;
        _status.TextTrimming = TextTrimming.CharacterEllipsis;
        _status.TextWrapping = TextWrapping.NoWrap;
        _status.PropertyChanged += (_, args) => { if (args.Property == TextBlock.TextProperty) ToolTip.SetTip(_status, _status.Text); };
        _transcript.Classes.Add("bare");
        _transcript.MaxHeight = 170;
        _transcript.MinHeight = 56;
        _answer.Height = double.NaN;
        _answer.MinHeight = 220;
        _answer.Classes.Add("bare");
        _answer.FontSize = 14;
        TrayvoraTheme.StyleControls(_chats, _newChat, _microphone, _refresh, _language, _record, _cancel,
            _download, _transcript, _route, _answer);
        TrayvoraTheme.Ghost(_cancel);
        _record.Classes.Add("record");
        _record.MinWidth = 104;
        _send.MinWidth = 130;
        var responseHeading = TrayvoraTheme.Heading("Codex response");
        var responseHeader = new StackPanel { Orientation = Avalonia.Layout.Orientation.Horizontal, Spacing = 8, Children =
        {
            new TextBlock { Text = TrayvoraTheme.IconSpark, FontFamily = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets"), Foreground = TrayvoraTheme.Accent, FontSize = 15, VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center },
            responseHeading,
        } };
        var responseDock = new DockPanel();
        DockPanel.SetDock(responseHeader, Dock.Top);
        responseHeader.Margin = new Thickness(0, 0, 0, 10);
        responseDock.Children.Add(responseHeader);
        if (_replyAudio is not null)
        {
            DockPanel.SetDock(_replyAudio, Dock.Bottom);
            _replyAudio.Margin = new Thickness(0, 10, 0, 0);
            responseDock.Children.Add(_replyAudio);
        }
        responseDock.Children.Add(_feed);
        var response = new Border
        {
            Background = TrayvoraTheme.SidebarFill, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(16), Padding = new Thickness(16, 14, 8, 12), MinHeight = 260, Child = responseDock,
        };
        TrayvoraTheme.StyleControls(_mode, _clearQuestions);
        _mode.IsVisible = settingsDirectory is not null;
        _mode.SelectionChanged += (_, _) =>
        {
            _preview?.Hide();
            _replyAudio?.Stop();
            if (LongQuestionsActive) LoadQuestionMemory();
            _answer.Text = LongQuestionsActive ? _memory.Exchanges.LastOrDefault()?.Answer : QuestionsActive ? _questions.LastOrDefault()?.Answer : "";
            _status.Text = QuestionsActive ? "Ask by voice or type. OpenAI API usage is billed separately." : "Codex mode selected.";
            RefreshControls();
        };
        _clearQuestions.Click += (_, _) =>
        {
            if (_operation is not null) return;
            if (LongQuestionsActive)
            {
                try
                {
                    if (_memoryFile is not null && File.Exists(_memoryFile))
                        File.Move(_memoryFile, Path.Combine(Path.GetDirectoryName(_memoryFile)!, $"questions-{Guid.NewGuid():N}.json"));
                    _memory = new([], null, 0);
                    _memoryReadFailed = false;
                }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException)
                {
                    _status.Text = "Could not archive this conversation.";
                    return;
                }
            }
            else _questions.Clear();
            _preview?.Hide();
            _replyAudio?.Stop();
            _transcript.Clear();
            _answer.Clear();
            _feed.Clear();
            _status.Text = "New questions conversation.";
            RefreshControls();
        };
        var findClaude = new Button { Content = "Find Claude chats" };
        var claudePanel = new StackPanel { Spacing = 8, IsVisible = false,
            Children = { _claudeExe, _claudeProfile, findClaude, _claudeSearch, _claudeChats } };
        TrayvoraTheme.StyleControls(_claudeExe, _claudeProfile, _claudeSearch, _claudeChats, findClaude);
        var claudeSettings = settingsDirectory is null ? null : Path.Combine(settingsDirectory, "claude-route.json");
        try
        {
            if (claudeSettings is not null && SettingsFile.Read<ClaudeRoute>(claudeSettings) is { } saved)
            {
                _claudeExe.Text = saved.Executable;
                _claudeProfile.Text = saved.Profile;
                if (saved.Chat is { } chat)
                {
                    _claudeItems = [chat];
                    _claudeChats.ItemsSource = _claudeItems;
                    _claudeChats.SelectedItem = chat;
                    _claudeChat = chat;
                }
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException) { }
        void SaveClaudeSettings()
        {
            try
            {
                if (claudeSettings is not null)
                    SettingsFile.Write(claudeSettings, new ClaudeRoute(_claudeExe.Text ?? "", _claudeProfile.Text ?? "", _claudeChat));
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            { _status.Text = "Could not save Claude settings."; }
        }
        _claudeExe.LostFocus += (_, _) => SaveClaudeSettings();
        _claudeProfile.TextChanged += (_, _) => InvalidateClaudeSelection();
        _claudeProfile.LostFocus += (_, _) => SaveClaudeSettings();
        void ShowClaudeChats()
        {
            var active = _claudeChat?.Id;
            var matches = _claudeItems.Where(chat => DiscussionWindow.Matches(chat.Title, _claudeSearch.Text)).ToArray();
            _claudeChats.ItemsSource = matches;
            _claudeChats.SelectedItem = matches.FirstOrDefault(chat => chat.Id == active);
        }
        _claudeSearch.TextChanged += (_, _) => ShowClaudeChats();
        _claudeChats.SelectionChanged += (_, _) =>
        {
            if (_claudeChats.SelectedItem is not ClaudeChat chat) return;
            _claudeChat = chat;
            SaveClaudeSettings();
            RefreshControls();
        };
        findClaude.Click += async (_, _) =>
        {
            var profile = ClaudeProfile();
            if (!Path.IsPathFullyQualified(profile) || !Directory.Exists(profile))
            {
                _status.Text = "Select the existing Claude Code profile directory.";
                return;
            }
            findClaude.IsEnabled = false;
            try
            {
                var items = await Task.Run(() => ClaudeChats.Find(profile));
                if (!string.Equals(profile, ClaudeProfile(), StringComparison.OrdinalIgnoreCase)) return;
                _claudeItems = items;
                _claudeSearch.Clear();
                ShowClaudeChats();
                _status.Text = $"Found {items.Count} Claude sessions.";
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            { _status.Text = "Could not read Claude sessions."; }
            finally { findClaude.IsEnabled = true; }
        };
        var chooseChat = new Expander { Header = "Choose Codex Desktop chat", Content = _sharedChat, IsVisible = _sharedChat is not null };
        _mode.SelectionChanged += (_, _) =>
        {
            responseHeading.Text = QuestionsActive ? "Answer" : "Codex response";
            chooseChat.IsVisible = !QuestionsActive && !ClaudeActive && _sharedChat is not null;
            claudePanel.IsVisible = ClaudeActive;
            localSettings.Header = QuestionsActive ? "Microphone and language" : "Microphone, language and routing";
        };
        chooseChat.PropertyChanged += async (_, args) =>
        {
            if (args.Property == Expander.IsExpandedProperty && chooseChat.IsExpanded && _sharedChat is not null)
                await _sharedChat.LoadOnceAsync();
        };
        // ── Sidebar ──────────────────────────────────────────────
        _modeButtons =
        [
            TrayvoraTheme.NavItem(TrayvoraTheme.IconCode, "Codex", "Computer tasks"),
            TrayvoraTheme.NavItem(TrayvoraTheme.IconChat, "Quick questions", "GPT · short memory"),
            TrayvoraTheme.NavItem(TrayvoraTheme.IconMemory, "Deep questions", "GPT · long memory"),
            TrayvoraTheme.NavItem(TrayvoraTheme.IconBrain, "Claude Code", "Resume a session"),
        ];
        for (var index = 0; index < _modeButtons.Length; index++)
        {
            var selected = index;
            _modeButtons[index].Click += (_, _) => { if (_mode.IsEnabled) _mode.SelectedIndex = selected; };
        }
        var navModes = new StackPanel { Spacing = 2 };
        navModes.Children.AddRange(_modeButtons);
        var ideIntegration = new StackPanel { Spacing = 3 };
        if (settingsDirectory is not null)
        {
            var preference = Path.Combine(settingsDirectory, "follow-ide.json");
            try { _followIde.IsChecked = SettingsFile.Read<IdeSession.Options>(preference)?.Enabled == true; }
            catch (Exception error) { ErrorLog.Write(error); }
            _followIde.IsCheckedChanged += (_, _) =>
            {
                try { SettingsFile.Write(preference, new IdeSession.Options(_followIde.IsChecked == true)); }
                catch (Exception error) { _status.Text = error.Message; }
            };
            ideIntegration.Children.Add(_followIde);
            var bridge = new Button { Content = "Export VS Code extension…" };
            TrayvoraTheme.Ghost(bridge);
            bridge.Click += async (_, _) =>
            {
                var picked = await StorageProvider.SaveFilePickerAsync(new Avalonia.Platform.Storage.FilePickerSaveOptions
                { Title = "Save extension for VS Code · Install from VSIX", SuggestedFileName = "trayvora-session.vsix", DefaultExtension = "vsix" });
                if (picked is null) return;
                try
                {
                    var path = Avalonia.Platform.Storage.StorageProviderExtensions.TryGetLocalPath(picked);
                    if (path is null) return;
                    IdeSession.Export(path);
                    _status.Text = "In VS Code choose Extensions → Install from VSIX and select this file.";
                }
                catch (Exception error) { _status.Text = error.Message; }
            };
            ideIntegration.Children.Add(bridge);
        }
        var brand = new StackPanel
        {
            Orientation = Avalonia.Layout.Orientation.Horizontal, Spacing = 10, Margin = new Thickness(6, 2, 0, 8),
            Children =
            {
                new Border
                {
                    Width = 32, Height = 32, CornerRadius = new CornerRadius(10),
                    Background = new LinearGradientBrush
                    {
                        StartPoint = new RelativePoint(0, 0, RelativeUnit.Relative), EndPoint = new RelativePoint(1, 1, RelativeUnit.Relative),
                        GradientStops = { new GradientStop(Avalonia.Media.Color.Parse("#7C8CFF"), 0), new GradientStop(Avalonia.Media.Color.Parse("#B07CFF"), 1) },
                    },
                    Child = new TextBlock { Text = TrayvoraTheme.IconMic, FontFamily = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets"), FontSize = 15, Foreground = Brushes.White, HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Center, VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center },
                },
                new StackPanel { VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center, Children =
                {
                    new TextBlock { Text = "Trayvora", FontSize = 16, FontWeight = FontWeight.Bold },
                    new TextBlock { Text = "Voice agent", FontSize = 11, Foreground = TrayvoraTheme.Muted },
                } },
            },
        };
        _stateText.Text = "Ready";
        var secondaryItems = new StackPanel { Spacing = 3 };
        if (settingsDirectory is not null)
            secondaryItems.Children.AddRange([TrayvoraTheme.Caption("Modes"), navModes, TrayvoraTheme.Divider()]);
        secondaryItems.Children.AddRange([TrayvoraTheme.Caption("Tools"),
            historyButton, audioToTextButton, textToAudioButton, activityButton, errorLogButton, terminalButton]);
        var startButton = TrayvoraTheme.NavItem("\uE897", "Get started", "Readiness · shortcuts");
        var settingsButton = TrayvoraTheme.NavItem("\uE713", "Settings");
        settingsButton.IsVisible = settingsDirectory is not null;
        startButton.Click += (_, _) => ShowReadiness();
        settingsButton.Click += (_, _) => SettingsRequested?.Invoke(null);
        if (settingsDirectory is not null)
            secondaryItems.Children.AddRange([TrayvoraTheme.Divider(), TrayvoraTheme.Caption("Setup"), startButton, ideIntegration,
                TrayvoraTheme.Divider(), TrayvoraTheme.Caption("Accounts"), _chatGptButton, _claudeButton]);

        var secondaryList = new ScrollViewer
        {
            Name = "SecondaryNavigation", IsVisible = false, Content = secondaryItems,
            HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled,
        };
        var chevron = new PathIcon
        {
            Width = 11, Height = 11, Foreground = TrayvoraTheme.Muted,
            VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center, IsHitTestVisible = false,
        };
        var secondaryHeader = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("*,Auto"),
            Children = { new TextBlock { Text = "Modes & tools", FontWeight = FontWeight.Medium }, chevron },
        };
        Grid.SetColumn(chevron, 1);
        var secondaryToggle = new ToggleButton
        {
            Content = secondaryHeader,
            HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Stretch,
            HorizontalContentAlignment = Avalonia.Layout.HorizontalAlignment.Stretch,
            Padding = new Thickness(11, 7),
            Background = TrayvoraTheme.Surface, BorderBrush = TrayvoraTheme.Border, Foreground = TrayvoraTheme.Text,
            BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(7),
        };
        Avalonia.Automation.AutomationProperties.SetName(secondaryToggle, "Modes & tools");
        void UpdateSecondaryNavigation()
        {
            secondaryList.IsVisible = secondaryToggle.IsChecked == true;
            TrayvoraTheme.SetTreeChevron(chevron, secondaryList.IsVisible);
        }
        secondaryToggle.IsCheckedChanged += (_, _) => UpdateSecondaryNavigation();
        secondaryToggle.AttachedToVisualTree += (_, _) => UpdateSecondaryNavigation();

        var sidebarTop = new StackPanel { Spacing = 8, Children = { brand, discussionButton, secondaryToggle } };
        var sidebarBottom = new StackPanel
        {
            Spacing = 4, Margin = new Thickness(0, 8, 0, 0),
            Children = { settingsButton, TrayvoraTheme.Pill(_stateText, _stateDot) },
        };
        secondaryList.Margin = new Thickness(0, 6, 0, 0);
        Opened += (_, _) => Avalonia.Threading.Dispatcher.UIThread.Post(ShowReadinessOnFirstRun, Avalonia.Threading.DispatcherPriority.Background);
        var sidebarGrid = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto") };
        Grid.SetRow(secondaryList, 1);
        Grid.SetRow(sidebarBottom, 2);
        sidebarGrid.Children.AddRange([sidebarTop, secondaryList, sidebarBottom]);
        var sidebar = new Border
        {
            Classes = { "appearance-sidebar" }, Width = 236,
            Background = TrayvoraTheme.Sidebar,
            BorderBrush = TrayvoraTheme.Border,
            BorderThickness = new Thickness(0, 0, 1, 0),
            Padding = new Thickness(12, 18, 12, 14),
            Child = sidebarGrid,
        };

        // ── Header ───────────────────────────────────────────────
        _destination.FontSize = 18;
        _destination.TextTrimming = TextTrimming.CharacterEllipsis;
        _destination.TextWrapping = TextWrapping.NoWrap;
        _modeHint.FontSize = 12;
        _modeHint.Foreground = TrayvoraTheme.Muted;
        _clearQuestions.VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center;
        var headerGrid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 12 };
        var headerText = new StackPanel { Spacing = 2, Children = { _destination, _modeHint } };
        _questionRecognizer.VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center;
        ToolTip.SetTip(_questionRecognizer, "Speech recognition for Quick and Deep questions. The question itself always goes to OpenAI.");
        _questionRecognizer.SelectedIndex = Recognizers.Index(RecognitionChoice(RecognitionPlace.Questions));
        _questionRecognizer.SelectionChanged += (_, _) =>
        {
            try { SetRecognitionChoice(RecognitionPlace.Questions, Recognizers.Value(_questionRecognizer.SelectedIndex)); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { _status.Text = "Could not save the recognizer choice."; }
        };
        TrayvoraTheme.StyleControls(_questionRecognizer);
        var headerTools = new StackPanel { Orientation = Avalonia.Layout.Orientation.Horizontal, Spacing = 8, Children = { _questionRecognizer, _clearQuestions } };
        Grid.SetColumn(headerTools, 1);
        headerGrid.Children.AddRange([headerText, headerTools]);
        var header = new Border
        {
            BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 0, 0, 1),
            Padding = new Thickness(26, 18, 26, 14),
            Child = headerGrid,
        };

        // ── Body ─────────────────────────────────────────────────
        var context = new StackPanel { Spacing = 10, Children = { chooseChat } };
        claudePanel.Margin = new Thickness(0);
        var claudeCard = TrayvoraTheme.Card(TrayvoraTheme.Heading("Claude Code session"), TrayvoraTheme.Hint("Trayvora resumes the selected Claude Code session and sends your message to it."), claudePanel);
        claudeCard.IsVisible = false;
        claudePanel.PropertyChanged += (_, args) => { if (args.Property == IsVisibleProperty) claudeCard.IsVisible = claudePanel.IsVisible; };
        context.Children.Add(claudeCard);
        var settingsArea = new ScrollViewer
        {
            MaxHeight = 300,
            HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled,
            Content = new StackPanel { Spacing = 10, Margin = new Thickness(0, 0, 0, 12), Children = { context, localSettings } },
        };
        var body = new Grid { RowDefinitions = new RowDefinitions("Auto,*"), Margin = new Thickness(26, 16, 26, 4) };
        Grid.SetRow(response, 1);
        body.Children.AddRange([settingsArea, response]);

        // ── Composer ─────────────────────────────────────────────
        var composerActions = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,Auto,*,Auto,Auto"), ColumnSpacing = 8 };
        var templates = new PromptTemplates(Path.Combine(settingsDirectory ?? Path.Combine(AppContext.BaseDirectory, "settings"), "templates.json"))
            .Button(() => _transcript.Text, text => PromptTemplates.InsertInto(_transcript, text));
        templates.IsVisible = settingsDirectory is not null;
        Grid.SetColumn(templates, 1);
        Grid.SetColumn(_status, 2);
        Grid.SetColumn(_cancel, 3);
        Grid.SetColumn(_send, 4);
        _status.Margin = new Thickness(6, 0);
        composerActions.Children.AddRange([_record, templates, _status, _cancel, _send]);
        var composerBox = new Border
        {
            Background = TrayvoraTheme.ComposerFill, BorderBrush = TrayvoraTheme.WorkspaceOutline, BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(18), Padding = new Thickness(14, 10, 10, 10),
            Child = new StackPanel { Spacing = 8, Children = { _transcript, _progress, composerActions } },
        };
        _transcript.GotFocus += (_, _) => composerBox.BorderBrush = TrayvoraTheme.Accent;
        _transcript.LostFocus += (_, _) => composerBox.BorderBrush = TrayvoraTheme.Border;
        _transcript.AddHandler(KeyDownEvent, async (_, args) =>
        {
            if (args.Key == Key.Enter && args.KeyModifiers.HasFlag(KeyModifiers.Control) && _send.IsEnabled)
            {
                args.Handled = true;
                _codexRun = SendToActiveChatAsync();
                await _codexRun;
            }
        }, Avalonia.Interactivity.RoutingStrategies.Tunnel);
        var composer = new Border
        {
            Padding = new Thickness(22, 8, 22, 18),
            Child = new StackPanel { Spacing = 8, Children = { _download, composerBox,
                new TextBlock { Text = "Ctrl+Enter to send · Esc to cancel or hide", FontSize = 11, Foreground = TrayvoraTheme.Faint, Margin = new Thickness(8, 0, 0, 0) } } },
        };

        var main = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto") };
        Grid.SetRow(body, 1);
        Grid.SetRow(composer, 2);
        main.Children.AddRange([header, body, composer]);
        var shell = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*") };
        Grid.SetColumn(main, 1);
        shell.Children.AddRange([sidebar, main]);
        _appView = shell;
        _root.Children.Add(shell);
        Grid.SetColumn(_terminalSplitter, 1);
        _shell.Children.AddRange([_root, _terminalSplitter]);
        Content = _shell;
        _status.Text = ModelAvailable ? "Ready to record." : "Select or download a speech model in Settings.";
        LoadChats();
        RefreshControls();
    }

    private void OpenDiscussion()
    {
        if (_discussion is null)
        {
            var folder = Path.Combine(_settingsDirectory ?? Path.Combine(AppContext.BaseDirectory, "settings"), "discussions");
            _discussion = new DiscussionWindow(new DiscussionStore(folder), async (agent, message, room, stream, files, ct) =>
            {
                if (agent == DiscussionMember.Claude)
                {
                    if (room.Claude is not { } chat) throw new IOException("Choose a Claude chat for this session first.");
                    var attachments = Path.Combine(folder, "attachments", room.Id.ToString("N"));
                    var reply = await ClaudeChats.SendAsync(_claudeExe.Text?.Trim() ?? "", ClaudeProfile(), chat, message, ct, stream, room.ClaudePermissions, attachments,
                        (name, input, token) => ConfirmClaudeToolAsync(chat, name, input, token), room.ClaudeEffort, room.ClaudeModel);
                    // A chat Trayvora started is added to Claude Desktop's Code tab once Claude Code has saved it.
                    if (chat.Title.StartsWith("New Claude chat", StringComparison.Ordinal)) _ = Task.Run(() => ClaudeDesktopSessions.Register(chat));
                    return reply;
                }

                if (room.CodexDesktop)
                {
                    if (_sharedChat is null) throw new IOException("Codex Desktop is unavailable in this build.");
                    var profile = _sharedChat.Profile;
                    if (room.CodexChatId == Guid.Empty && room.NewCodexFolder is { } folder)
                    {
                        var pending = stream.DecisionAudience?.Codex;
                        var created = await _sharedChat.StartChatAsync(profile, folder, DiscussionStore.TitleFrom(message), message, ct, stream, files,
                            chat => Dispatcher.UIThread.InvokeAsync(async () =>
                            {
                                if (!await _discussion!.BindDesktopChatAsync(room, chat, pending))
                                    throw new AgentNotSentException("Could not save the new Desktop chat before sending.");
                                var id = (await _discussion.StartDesktopDeliveryAsync(room, profile, stream.PostId, stream)).Id;
                                stream.DesktopDeliveryId = id;
                                return id;
                            }),
                            id => Dispatcher.UIThread.InvokeAsync(async () =>
                            {
                                if (stream.DesktopDeliveryId is { } deliveryId) await _discussion!.RecordDesktopTurnAsync(room, deliveryId, id);
                            }));
                        if (_settingsDirectory is { } settings && !await Task.Run(() => CodexDesktopChats.Register(profile, settings, created.Chat.Id.ToString())))
                            stream.Note("Close Codex Desktop once to see this chat in it.");
                        return created.Turn is { } first ? FinishDesktop(first.Status, first.Answer) : null;
                    }
                    var turn = await _discussion!.SubmitDesktopDeliveryAsync(room, profile, delivery =>
                    {
                        stream.DesktopDeliveryId = delivery.Id;
                        return _sharedChat.SubmitToAsync(delivery, message, ct, stream, files,
                            id => Dispatcher.UIThread.InvokeAsync(async () => { await _discussion!.RecordDesktopTurnAsync(room, delivery.Id, id); }));
                    }, stream.PostId, stream);
                    return turn is null ? null : FinishDesktop(turn.Status, turn.Answer);

                    string FinishDesktop(string status, string answer)
                    {
                        stream.DesktopDeliveryFinished = status is "completed" or "failed" or "interrupted" or "removed";
                        stream.StopConfirmed = status == "interrupted";
                        if (status == "completed") return answer;
                        if (!string.IsNullOrEmpty(answer)) stream.Replace(answer);
                        stream.StopOutcome = status switch
                        {
                            "removed" => "Removed from the Codex Desktop queue.",
                            "interrupted" => "Codex Desktop confirmed the stop.",
                            "stopRequested" => "Codex Desktop accepted the stop request. Check reply for the final status.",
                            "detached" => "Stopped waiting. Codex Desktop may still be working. Check reply to reconnect.",
                            _ => null,
                        };
                        if (status == "removed") throw new AgentNotSentException(stream.StopOutcome!);
                        throw new IOException(stream.StopOutcome ?? $"Codex Desktop returned {status}.");
                    }
                }

                CodexTurnStatus result;
                try
                {
                    result = await _codex.RunAsync(message, new CodexOutput(stream.Append), ct, emergencyStop: stream.Emergency, chatId: room.CodexChatId,
                        useRevqora: room.UsesRevqora, attachments: files, onAccepted: stream.ConfirmReceipt, activity: new ReplyStream.ActivityReporter(stream.Observe),
                        answer: new ReplyStream.Reporter(stream.Replace), steer: callback => stream.Steer = callback, waitInQueue: true,
                        beforeDispatch: stream.BeforeDispatch,
                        workspaceDirectory: room.WorkspaceFolder is { } project ? LocalActions.Workspace(project) : null);
                }
                catch (Exception error) when (error is InvalidOperationException or ArgumentException or InvalidDataException or TimeoutException)
                {
                    // Sign-in, queue and length problems carry a readable reason; show it instead of a generic failure.
                    throw new IOException(error.Message, error);
                }
                if (result == CodexTurnStatus.Interrupted)
                {
                    stream.StopConfirmed = true;
                    stream.StopOutcome = "Codex confirmed the stop.";
                }
                else if (ct.IsCancellationRequested && result == CodexTurnStatus.Unknown)
                    stream.StopOutcome = "Stopped waiting. Codex did not confirm the stop.";
                if (result != CodexTurnStatus.Completed) throw new IOException($"Codex returned {result}.");
                return stream.Text;
            },
            () => _history.Conversations().Chats,
            _sharedChat is null ? null : ct => _sharedChat.ListChatsAsync(ct),
            async () =>
            {
                var profile = ClaudeProfile();
                if (!Path.IsPathFullyQualified(profile) || !Directory.Exists(profile))
                    throw new IOException("Set the Claude Code profile folder under Claude Code in the main window.");
                return await Task.Run(() => ClaudeChats.Find(profile));
            },
            () => _claudeChat,
            DictateAsync,
            () => new DiscussionSettings(_settingsDirectory ?? Path.Combine(AppContext.BaseDirectory, "settings")).Rounds,
            OpenTerminal);
            _discussion.PreciseDeliveryStages = true;
            _discussion.SupportsLiveInput = true;
            _discussion.CurrentAgentProfile = (room, agent) => agent == DiscussionMember.Claude
                ? ClaudeProfile() : room.CodexDesktop ? _sharedChat?.Profile : null;
            _discussion.CheckAgentAccount = async (route, ct) =>
            {
                if (route.Agent == DiscussionMember.Claude)
                    return await AccountProviders.Claude(() => _claudeExe.Text?.Trim() ?? "", () => route.Profile ?? ClaudeProfile()).Status(ct);
                if (route.Desktop && (_sharedChat is null || string.IsNullOrWhiteSpace(route.Profile)))
                    return new(false, "Select a Codex Desktop profile first.");
                var status = route.Desktop
                    ? await _sharedChat!.CheckSignInAsync(route.Profile!, ct)
                    : await _codex.CheckSignInAsync(ct);
                return status switch
                {
                    CodexSignInStatus.SignedIn => new(true, "Signed in"),
                    CodexSignInStatus.Required => new(false, "Not signed in", NeedsLogin: true),
                    _ => new(false, "Could not check sign-in status."),
                };
            };
            _discussion.AgentSignInRequested += () =>
            {
                _returnToDiscussionFromAccounts = true;
                ShowAccounts();
            };
            _discussion.CurrentClaudeProfile = ClaudeProfile;
            _discussion.RunClaudeCommand = (args, context, ct) => CliSession.RunAsync(
                ClaudeChats.FindExecutable(_claudeExe.Text?.Trim() ?? ""), args, ClaudeChats.CliEnvironment(context.Profile), ct, context.Workspace);
            _discussion.VerifyLocalCodexMcp = (room, ct) => _codex.VerifySessionMcpAsync(room.UsesRevqora, ct);
            _discussion.RunCodexCommand = (args, context, ct) => CliSession.RunAsync(
                CodexSession.FindExecutable(), args, CodexCommands.EnvironmentFor(context.CodexHome!, context.CodexDesktop), ct, context.Workspace,
                includeStandardError: args[0] != "mcp");
            _discussion.StopSpeaking = () => _replyAudio?.Stop();
            if (_sharedChat is not null)
            {
                _discussion.CheckDelivery = _sharedChat.CheckDeliveryAsync;
                _discussion.CheckRemoteTurn = _sharedChat.CheckTurnAsync;
            }
            _discussion.RunningChanged += RefreshControls;
            _discussion.ExplorerSettingsDirectory = _settingsDirectory;
            _discussion.ShowAudioTools = ShowDiscussionAudioTools;
            _discussion.OpenTool = OpenDiscussionToolAsync;
            _discussion.WorkbenchSettingsRequested += () => SettingsRequested?.Invoke(null);
            _discussion.WorkbenchSetupRequested += ShowReadiness;
            _discussion.Initialize();
            _discussion.BackRequested += CloseDiscussion;
            if (_replyAudio is not null) _discussion.Speak = text => _replyAudio.ReadAsync(text);
            // Tell the user when a session finishes while they are in another app.
            _discussion.RunFinished += (_, outcome) =>
            {
                if (outcome is null || !outcome.StartsWith("Paused", StringComparison.Ordinal)) RequestEnded?.Invoke(RequestStatus.Completed);
            };
            _discussion.PreviewFile = ShowFile;
            _root.Children.Add(_discussion);
        }
        ShowPage(_discussion, "Trayvora · Sessions");
        if (Width < 1100) Width = 1100;
    }

    /// <summary>
    /// Opens the requested interactive CLI in the session workspace.
    /// </summary>
    private void OpenTerminal(TerminalKind kind, TerminalContext context)
    {
        if (OperatingSystem.IsWindows()) ShowTerminal(kind, context);
    }

    private Button? _terminalButton;
    private TerminalPanel? _terminal;
    private readonly Grid _shell = new() { ColumnDefinitions = new ColumnDefinitions("*,Auto,0,Auto") };
    private readonly GridSplitter _terminalSplitter = new() { Width = 5, Background = Brushes.Transparent, IsVisible = false, ResizeDirection = GridResizeDirection.Columns };

    /// <summary>Opens the built-in terminal beside the chat (or restarts it with another program).</summary>
    [System.Runtime.Versioning.SupportedOSPlatform("windows")]
    public void ShowTerminal(TerminalKind kind, TerminalContext? context = null)
    {
        if (context is null)
        {
            var room = _discussion?.IsVisible == true ? _discussion.CurrentRoom : null;
            var folder = room?.Claude?.Workspace ?? room?.NewCodexFolder ?? room?.CodexWorkspace;
            if (!Directory.Exists(folder)) folder = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            context = new TerminalContext(folder!, ClaudeProfile());
        }
        else if (!Directory.Exists(context.Workspace))
            throw new DirectoryNotFoundException($"The console workspace is unavailable: {context.Workspace}");
        Show();
        Activate();
        if (_terminal is null)
        {
            _terminal = new TerminalPanel((which, target) =>
            {
                // A replacement may wait for confirmation while settings change.
                if (which == TerminalKind.Claude && ClaudeCommands.NormalizeProfile(target.Profile) != ClaudeCommands.NormalizeProfile(ClaudeProfile()))
                    throw new IOException(UiLanguage.T(ClaudeCommands.RefreshMcp));
                if (which == TerminalKind.Codex && target.CodexHome is { } codexHome
                    && codexHome != CodexCommands.Profile(target.CodexDesktop, _sharedChat?.Profile))
                    throw new IOException(UiLanguage.T(CodexCommands.RefreshMcp));
                return TerminalStart(target, which);
            });
            _terminal.CloseRequested += HideTerminal;
            Grid.SetColumn(_terminal, 2);
            _shell.Children.Add(_terminal);
        }
        _shell.ColumnDefinitions[2].Width = new GridLength(Math.Max(420, Bounds.Width * 0.45));
        _shell.ColumnDefinitions[2].MinWidth = 320;
        _terminal.IsVisible = _terminalSplitter.IsVisible = true;
        _terminal.Start(kind, context);
    }

    private FilePreview? _fileView;
    private void ShowFile(string path, string? workspace, string? attachments, Func<FileReviewRequest, string?> reply)
    {
        if (_fileView is not null)
        {
            _shell.Children.Remove(_fileView);
            _fileView.Dispose();
        }
        var pane = new FilePreview(path, workspace, attachments, reply) { Width = Math.Clamp(Bounds.Width * .46, 310, 720) };
        _fileView = pane;
        pane.CloseRequested += () => { _shell.Children.Remove(pane); pane.Dispose(); if (_fileView == pane) _fileView = null; };
        Grid.SetColumn(pane, 3);
        _shell.Children.Add(pane);
        pane.Focus();
    }

    private void HideTerminal()
    {
        if (_terminal is null) return;
        if (OperatingSystem.IsWindows()) _terminal.Stop();
        _terminal.IsVisible = _terminalSplitter.IsVisible = false;
        _shell.ColumnDefinitions[2].MinWidth = 0;
        _shell.ColumnDefinitions[2].Width = new GridLength(0);
    }

    private System.Diagnostics.ProcessStartInfo TerminalStart(TerminalContext context, TerminalKind kind)
    {
        var shell = new[] { "pwsh.exe", "powershell.exe" }
            .Select(name => (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator)
                .Select(dir => dir.Trim().Trim('"')).Where(Path.IsPathFullyQualified)
                .Select(dir => Path.Combine(dir, name)).FirstOrDefault(File.Exists))
            .FirstOrDefault(path => path is not null) ?? "powershell.exe";
        var conhost = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System), "conhost.exe");
        var start = new System.Diagnostics.ProcessStartInfo(conhost) { WorkingDirectory = context.Workspace, UseShellExecute = false };
        start.ArgumentList.Add(shell);
        foreach (var (name, value) in ClaudeChats.CliEnvironment(context.Profile)) start.Environment[name] = value;
        start.Environment.Remove("CODEX_SQLITE_HOME");
        var paths = new List<string>();
        try
        {
            var claude = ClaudeChats.FindExecutable(_claudeExe.Text?.Trim() ?? "");
            start.Environment["TRAYVORA_TERMINAL_CLAUDE"] = claude;
            paths.Add(Path.GetDirectoryName(claude)!);
        }
        catch (FileNotFoundException) when (kind != TerminalKind.Claude) { }
        try
        {
            var codex = CodexSession.FindExecutable();
            start.Environment["TRAYVORA_TERMINAL_CODEX"] = codex;
            paths.Add(Path.GetDirectoryName(codex)!);
        }
        catch (FileNotFoundException) when (kind != TerminalKind.Codex) { }
        if (context.CodexHome is { } home)
        {
            foreach (var (name, value) in CodexCommands.EnvironmentFor(home, context.CodexDesktop))
            {
                if (value is null) start.Environment.Remove(name);
                else start.Environment[name] = value;
            }
        }
        else if (_sharedChat?.Profile is { Length: > 0 } codexHome && Directory.Exists(codexHome)) start.Environment["CODEX_HOME"] = codexHome;
        else start.Environment.Remove("CODEX_HOME");
        start.Environment["PATH"] = string.Join(Path.PathSeparator, paths.Append(start.Environment["PATH"] ?? ""));
        const string hint =
            "Write-Host 'Trayvora terminal' -ForegroundColor Cyan; " +
            "Write-Host '  claude            - Claude Code here: /login, /mcp, /permissions, /config'; " +
            "Write-Host '  claude mcp list   - MCP servers;  claude mcp add ...  - add one'; " +
            "Write-Host '  codex login       - Codex sign-in;  codex mcp list / codex mcp add ...'; " +
            "Write-Host ('  Claude profile: ' + $env:CLAUDE_CONFIG_DIR); Write-Host ('  Codex profile:  ' + $env:CODEX_HOME); Write-Host ''";
        // The codex.exe bundled with Codex Desktop needs --no-daemon to run interactively (new chat, resume, fork);
        // the function adds it whenever "codex" is typed that way, and leaves subcommands such as "codex login" as they are.
        const string codexFunction =
            "; $codexExe = $env:TRAYVORA_TERMINAL_CODEX; " +
            "if ($codexExe) { function global:codex { if ($args.Count -eq 0 -or $args[0] -in @('resume','fork') -or \"$($args[0])\".StartsWith('-')) { & $codexExe --no-daemon @args } else { & $codexExe @args } } }";
        var program = kind switch { TerminalKind.Claude => "; & $env:TRAYVORA_TERMINAL_CLAUDE", TerminalKind.Codex => "; codex", _ => "" };
        foreach (var arg in new[] { "-NoLogo", "-NoExit", "-Command", hint + codexFunction + program }) start.ArgumentList.Add(arg);
        return start;
    }

    private AudioToTextView? _audioToText;

    private void ShowDiscussionAudioTools(Control anchor)
    {
        if (!OperatingSystem.IsWindows()) return;
        var transcribe = new MenuItem { Header = "Audio to text" };
        var speak = new MenuItem { Header = "Text to audio" };
        transcribe.Click += (_, _) => { if (OperatingSystem.IsWindows()) OpenAudioToText(fromDiscussion: true); };
        speak.Click += (_, _) => { if (OperatingSystem.IsWindows()) OpenTextToAudio(fromDiscussion: true); };
        new MenuFlyout { Items = { transcribe, speak } }.ShowAt(anchor);
    }
    private AccountsView? _accounts;
    private Button? _chatGptButton;
    private Button? _claudeButton;

    private bool _returnToDiscussionFromAccounts;

    private AccountsView Accounts()
    {
        if (_accounts is null)
        {
            _accounts = new AccountsView([
                AccountProviders.ChatGpt(),
                AccountProviders.Claude(() => _claudeExe.Text?.Trim() ?? "", ClaudeProfile),
            ]);
            _accounts.BackRequested += () =>
            {
                if (_returnToDiscussionFromAccounts && _discussion is not null) ShowPage(_discussion, "Trayvora · Sessions");
                else CloseDiscussion();
                _returnToDiscussionFromAccounts = false;
            };
            _accounts.StatusChanged += NoteAccount;
        }
        return _accounts;
    }

    /// <summary>Opens the Accounts page (sign in to ChatGPT and Claude).</summary>
    public void ShowAccounts()
    {
        Show();
        Activate();
        ShowPage(Accounts(), "Trayvora · Accounts");
    }

    /// <summary>Checks both sign-ins in the background so the sidebar shows their state.</summary>
    public async Task CheckAccountsAsync()
    {
        if (_settingsDirectory is null) return;
        var exe = _claudeExe.Text?.Trim() ?? "";
        var profile = ClaudeProfile();
        var claude = AccountProviders.Claude(() => exe, () => profile);
        async Task Check(AccountProvider provider)
        {
            var status = await ReadAccountAsync(provider);
            if (provider == claude && (exe != (_claudeExe.Text?.Trim() ?? "") || profile != ClaudeProfile())) return;
            NoteAccount(provider.Name, status);
            if (provider == claude && status.NeedsLogin && !_disposed)
            {
                ShowAccounts();
                await Accounts().SignInClaudeAsync();
            }
        }
        await Task.WhenAll(Check(claude), Check(AccountProviders.ChatGpt()));
    }

    private static async Task<AccountStatus> ReadAccountAsync(AccountProvider provider)
    {
        try { return await provider.Status(CancellationToken.None); }
        catch (Exception error) when (error is IOException or System.ComponentModel.Win32Exception or OperationCanceledException or InvalidOperationException)
        { return new(false, "Could not check sign-in status."); }
    }

    private readonly Dictionary<string, AccountStatus> _accountStatus = [];
    private ReadinessView? _readiness;
    private bool _returnToDiscussionFromSetup;
    private IReadOnlyList<(string Name, string Keys)> _shortcutList = [];

    /// <summary>Asks the app to open the Settings window.</summary>
    public event Action<SettingsCategory?>? SettingsRequested;
    internal Expander? PlaybackPreferences => _replyAudio?.Preferences;

    private void NoteAccount(string name, AccountStatus status)
    {
        _accountStatus[name] = status;
        SetAccountHint(name == "Claude" ? _claudeButton : _chatGptButton, status);
    }

    public void SetShortcuts(IReadOnlyList<(string Name, string Keys)> shortcuts)
    {
        _shortcutList = shortcuts;
        _readiness?.SetShortcuts(shortcuts);
    }

    /// <summary>Opens "Get started": readiness checks, shortcuts and key phrases.</summary>
    public void ShowReadiness()
    {
        Show();
        Activate();
        if (_readiness is null)
        {
            _readiness = new ReadinessView(CheckReadinessAsync, OperatingSystem.IsWindows() ? UpdateFromZipAsync : null, ShowUpdateWindow);
            _readiness.BackRequested += () =>
            {
                if (_returnToDiscussionFromSetup && _discussion is not null) ShowPage(_discussion, "Trayvora · Sessions");
                else CloseDiscussion();
                _returnToDiscussionFromSetup = false;
            };
            _readiness.SetShortcuts(_shortcutList);
        }
        if (!_readiness.IsVisible || !_root.Children.Contains(_readiness))
            _returnToDiscussionFromSetup = _discussion?.IsVisible == true;
        ShowPage(_readiness, "Trayvora · Get started");
        _ = _readiness.RefreshAsync();
    }

    private async Task<IReadOnlyList<ReadinessItem>> CheckReadinessAsync()
    {
        var items = new List<ReadinessItem>();
        var microphones = (_microphone.ItemsSource as System.Collections.IEnumerable)?.Cast<object>().Count(item => item is Microphone mic && mic.Id.Length > 0) ?? 0;
        items.Add(new("Microphone", microphones > 0 ? $"{microphones} found." : "No microphone found. Connect one, then check again.",
            microphones > 0, FixLabel: "Refresh devices", Fix: RefreshDevicesAsync));
        var cloud = OperatingSystem.IsWindows() && _speech?.Current.Cloud == true;
        items.Add(new("Speech recognition", ModelAvailable ? (cloud ? "OpenAI transcription is set up." : "Local Whisper model is ready.")
            : cloud ? "Add an OpenAI API key in Settings, or switch to local Whisper." : "The Whisper model is not downloaded yet.",
            ModelAvailable, FixLabel: cloud ? "Open Settings" : "Download model",
            Fix: cloud ? () => { SettingsRequested?.Invoke(SettingsCategory.Audio); return Task.CompletedTask; } : DownloadAsync));
        foreach (var provider in new[] { AccountProviders.ChatGpt(), AccountProviders.Claude(() => _claudeExe.Text?.Trim() ?? "", ClaudeProfile) })
        {
            var status = await ReadAccountAsync(provider);
            NoteAccount(provider.Name, status);
            var use = provider.Name == "Claude" ? "Claude Code chats and sessions" : "Codex";
            items.Add(new($"{provider.Name} sign-in", status.SignedIn ? $"Signed in. Used by {use}." : status.Available ? $"Not signed in. Needed for {use}." : $"Not installed. Needed for {use}.",
                status.SignedIn, FixLabel: "Sign in", Fix: () => { ShowAccounts(); return Task.CompletedTask; }));
        }
        var key = (OperatingSystem.IsWindows() ? _speech?.Current.ProtectedKey : null) ?? _replyAudio?.SavedSeparateKey;
        items.Add(new("OpenAI API key (optional)", key is not null ? "Saved. Quick and deep questions and OpenAI voices work."
            : "Only needed for Quick/Deep questions, OpenAI transcription and OpenAI voices.",
            key is not null, Optional: true, FixLabel: "Open Settings", Fix: () => { SettingsRequested?.Invoke(SettingsCategory.ApiKeys); return Task.CompletedTask; }));
        return items;
    }

    /// <summary>Adds chats waiting for Codex Desktop to close to its chat list (called every few seconds).</summary>
    public void ApplyPendingCodexChats()
    {
        if (_settingsDirectory is not { } settings || _sharedChat is not { } shared) return;
        var profile = shared.Profile;
        _ = Task.Run(() => CodexDesktopChats.ApplyPending(profile, settings, CodexDesktopChats.DesktopRunning()));
    }

    /// <summary>Stops every reply being read aloud (Windows or OpenAI voice) and Text to audio playback.</summary>
    public void StopSpeech()
    {
        _replyAudio?.Stop();
        if (OperatingSystem.IsWindows()) _textToAudio?.StopListening();
    }

    /// <summary>Asks the app to close (after an update is staged).</summary>
    public event Action? ExitRequested;

    private UpdateWindow? _updates;
    public void ShowUpdateWindow()
    {
        if (_updates is not null) { _updates.Activate(); return; }
        var dialog = new UpdateWindow(GitHubUpdate.CheckAsync, InstallUpdateAsync);
        _updates = dialog;
        dialog.Closed += (_, _) => _updates = null;
        if (IsVisible) dialog.Show(this);
        else dialog.Show();
        dialog.Activate();
    }

    private async Task InstallUpdateAsync(AvailableUpdate update, Action<string, double?> show, CancellationToken ct)
    {
        bool Working() => _operation is not null || _discussion?.BusyForUpdate == true || OperatingSystem.IsWindows() && (_audioToText?.BusyForUpdate == true || _textToAudio?.BusyForUpdate == true);
        if (Working()) throw new InvalidOperationException("Finish the active request before updating.");
        if (!PortableUpdate.TryBegin()) throw new InvalidOperationException("Another update is in progress.");
        var app = AppContext.BaseDirectory;
        var download = Path.Combine(app, "settings", "update-download");
        try
        {
            var downloading = true;
            var percent = new Progress<double>(share =>
            {
                if (downloading && !ct.IsCancellationRequested) show($"Downloading · {share:P0}", share);
            });
            var zip = await GitHubUpdate.DownloadAsync(update, download, percent, ct);
            downloading = false;
            ct.ThrowIfCancellationRequested();
            show("Preparing the update…", null);
            var staged = await Task.Run(() => PortableUpdate.Stage(zip, app, ct), ct);
            ct.ThrowIfCancellationRequested();
            if (Working()) throw new InvalidOperationException("Finish the active request before updating.");
            show("Restarting Trayvora…", 1);
            PortableUpdate.Launch(staged, app);
        }
        catch { PortableUpdate.End(); throw; }
        finally
        {
            try { File.Delete(Path.Combine(download, GitHubUpdate.ZipName)); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { ErrorLog.Write(error); }
        }
        ExitRequested?.Invoke();
    }

    private async Task<string?> UpdateFromZipAsync()
    {
        if (_operation is not null || _discussion?.IsRunning == true) return "Wait until the current request finishes.";
        if (StorageProvider is not { } storage) return null;
        var picked = await storage.OpenFilePickerAsync(new Avalonia.Platform.Storage.FilePickerOpenOptions
        {
            Title = "Choose the new Trayvora zip", AllowMultiple = false,
            FileTypeFilter = [new Avalonia.Platform.Storage.FilePickerFileType("Trayvora zip") { Patterns = ["*.zip"] }],
        });
        if (picked.Count == 0 || Avalonia.Platform.Storage.StorageProviderExtensions.TryGetLocalPath(picked[0]) is not { } zip) return null;
        if (!PortableUpdate.TryBegin()) return "Another update is already in progress.";
        var app = AppContext.BaseDirectory;
        try
        {
            var staged = await Task.Run(() => PortableUpdate.Stage(zip, app));
            PortableUpdate.Launch(staged, app);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or InvalidDataException or System.ComponentModel.Win32Exception)
        {
            PortableUpdate.End();
            return $"Could not update: {error.Message}";
        }
        ExitRequested?.Invoke();
        return "Updating… Trayvora restarts in a few seconds.";
    }

    /// <summary>Opens "Get started" once, the first time the window is shown on this computer.</summary>
    private void ShowReadinessOnFirstRun()
    {
        if (_settingsDirectory is null || _accounts?.IsVisible == true || _discussion?.IsVisible == true) return;
        var marker = Path.Combine(_settingsDirectory, "welcome-seen");
        if (File.Exists(marker)) return;
        try { Directory.CreateDirectory(_settingsDirectory); File.WriteAllText(marker, DateTimeOffset.Now.ToString("O")); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { return; }
        ShowReadiness();
    }

    private static void SetAccountHint(Button? button, AccountStatus status)
    {
        if (button?.Content is not Grid grid || grid.Children.OfType<StackPanel>().FirstOrDefault() is not { } text || text.Children.Count < 2) return;
        if (text.Children[1] is not TextBlock hint) return;
        hint.Text = status.SignedIn ? "Signed in" : status.NeedsLogin ? "Sign in required" : status.Available ? status.Summary : "Not installed";
        hint.Foreground = status.SignedIn ? TrayvoraTheme.Success : status.Available ? TrayvoraTheme.Warning : TrayvoraTheme.Muted;
    }
    private TextToAudioView? _textToAudio;
    private ActivityView? _activityView;
    private static ActivityLog Activity => ActivityLog.Shared;

    private ErrorLogView? _errorLogView;

    private Task OpenDiscussionToolAsync(WorkbenchTool tool)
    {
        switch (tool)
        {
            case WorkbenchTool.QuickQuestions:
            case WorkbenchTool.DeepQuestions:
            case WorkbenchTool.CodexVoice:
            case WorkbenchTool.ClaudeVoice:
                CloseDiscussion();
                if (_mode.IsEnabled)
                    _mode.SelectedIndex = tool switch
                    {
                        WorkbenchTool.QuickQuestions => 1,
                        WorkbenchTool.DeepQuestions => 2,
                        WorkbenchTool.ClaudeVoice => 3,
                        _ => 0,
                    };
                else _status.Text = "Finish or cancel the current voice request before switching modes.";
                break;
            case WorkbenchTool.AudioToText when OperatingSystem.IsWindows():
                OpenAudioToText(fromDiscussion: true);
                break;
            case WorkbenchTool.TextToAudio when OperatingSystem.IsWindows():
                OpenTextToAudio(fromDiscussion: true);
                break;
            case WorkbenchTool.History:
                return ShowHistoryAsync();
            case WorkbenchTool.ActivityLog:
                OpenActivity(fromDiscussion: true);
                break;
            case WorkbenchTool.ErrorLog:
                OpenErrorLog(fromDiscussion: true);
                break;
            case WorkbenchTool.Accounts:
                _returnToDiscussionFromAccounts = true;
                ShowAccounts();
                break;
        }
        return Task.CompletedTask;
    }

    private void OpenErrorLog(bool fromDiscussion = false)
    {
        if (_errorLogView is null)
        {
            _errorLogView = new ErrorLogView();
            _errorLogView.BackRequested += BackFromTools;
        }
        _errorLogView.Refresh();
        _returnToDiscussionFromTool = fromDiscussion;
        ShowPage(_errorLogView, "Trayvora · Error log");
    }

    private void OpenActivity(bool fromDiscussion = false)
    {
        if (_activityView is null)
        {
            _activityView = new ActivityView(Activity);
            _activityView.BackRequested += BackFromTools;
        }
        _activityView.Refresh();
        _returnToDiscussionFromTool = fromDiscussion;
        ShowPage(_activityView, "Trayvora · Activity");
    }

    /// <summary>Shows one full-window page (Sessions, Audio to text, Text to audio) in place of the main view.</summary>
    private void ShowPage(Control page, string title)
    {
        _preview?.Hide();
        foreach (var child in _root.Children) child.IsVisible = ReferenceEquals(child, page);
        if (!_root.Children.Contains(page)) { _root.Children.Add(page); page.IsVisible = true; }
        Title = title;
    }

    [System.Runtime.Versioning.SupportedOSPlatform("windows")]
    private void OpenAudioToText(bool fromDiscussion = false)
    {
        if (_audioToText is null)
        {
            _audioToText = new AudioToTextView(
                (cloud, model) => _speech is not null ? _speech.CreateTranscriber(cloud, model) : _transcriber,
                cloud => _speech?.Describe(cloud) ?? "",
                cloud => _speech is not null ? _speech.ReadyFor(cloud) && !(!cloud && _modelNeedsReplacement) : !cloud && ModelAvailable,
                () => _speech?.Current.Cloud == true,
                new WhisperChoices(
                    SpeechSettings.LocalModels,
                    () => _speech?.Current.Local ?? 0,
                    index => _speech?.ModelAt(index).Exists ?? (index == 0 && _model.Exists),
                    (index, progress, ct) => _speech is not null ? _speech.ModelAt(index).DownloadAsync(progress, ct) : _model.DownloadAsync(progress, ct)));
            _audioToText.BackRequested += BackFromTools;
        }
        _returnToDiscussionFromTool = fromDiscussion;
        ShowPage(_audioToText, "Trayvora · Audio to text");
        _audioToText.Refresh();
    }

    [System.Runtime.Versioning.SupportedOSPlatform("windows")]
    private void OpenTextToAudio(bool fromDiscussion = false)
    {
        if (_settingsDirectory is null) return;
        if (_textToAudio is null)
        {
            _textToAudio = new TextToAudioView(_settingsDirectory, () => _speech?.Current.ProtectedKey);
            _textToAudio.BackRequested += BackFromTools;
        }
        _returnToDiscussionFromTool = fromDiscussion;
        ShowPage(_textToAudio, "Trayvora · Text to audio");
    }

    private bool _returnToDiscussionFromTool;

    private void BackFromTools()
    {
        var fromDiscussion = _returnToDiscussionFromTool;
        _returnToDiscussionFromTool = false;
        if (fromDiscussion && _discussion is not null) ShowPage(_discussion, "Trayvora · Sessions");
        else CloseDiscussion();
    }

    /// <summary>Shows the window with the Sessions view open.</summary>
    public void ShowSessions()
    {
        Show();
        Activate();
        OpenDiscussion();
    }

    private void CloseDiscussion()
    {
        foreach (var child in _root.Children) child.IsVisible = ReferenceEquals(child, _appView);
        Title = "Trayvora";
        _transcript.Focus();
    }

    private void LoadChats()
    {
        _loadingChats = true;
        try
        {
            if (_codex.HasPreviousRevqoraChat)
                _history.AddConversation(CodexSession.PreviousRevqoraChatId, "Previous Revqora chat");
            var (chats, active) = _history.Conversations();
            _chatId = active;
            _chats.ItemsSource = chats;
            _chats.SelectedItem = chats.FirstOrDefault(chat => chat.Id == active);
        }
        catch (Exception)
        {
            _status.Text = "Chat history is unavailable. Check access to the history folder.";
        }
        finally
        {
            _loadingChats = false;
        }
    }

    private async Task OpenChatAsync(Guid id)
    {
        if (id == _chatId) return;
        try
        {
            _history.SelectConversation(id);
        }
        catch (Exception)
        {
            LoadChats();
            _status.Text = "Could not switch chats. Check access to the history folder.";
            return;
        }

        LoadChats();
        _preview?.Hide();
        _transcript.Clear();
        _answer.Clear();
        _status.Text = "Chat selected.";
        if (_historyWindow is { } history) await history.SetChatAsync(_chatId);
    }

    public void SetHotkeyMessage(string message) => _hotkeyMessage.Text = message;

    public async Task RefreshDevicesAsync()
    {
        if (_suspended || _loadingDevices || _operation is not null)
        {
            return;
        }

        _refreshOnResume = false;
        _loadingDevices = true;
        RefreshControls();
        try
        {
            var selection = (_microphone.SelectedItem as Microphone)?.Id;
            var devices = await Task.Run(_recorder.ListMicrophones);
            _microphone.ItemsSource = devices.Count == 0 ? Array.Empty<Microphone>() : new[] { _defaultMicrophone }.Concat(devices).ToArray();
            _microphone.SelectedItem = devices.FirstOrDefault(device => device.Id == selection)
                ?? (devices.Count > 0 ? _defaultMicrophone : null);
            if (_operation is null && devices.Count == 0)
            {
                _status.Text = "No active microphone found. Connect one and refresh devices.";
            }
            else if (_status.Text?.StartsWith("No active microphone", StringComparison.Ordinal) == true)
            {
                _status.Text = "Microphone found.";
            }
        }
        catch (Exception error) when (error is COMException or UnauthorizedAccessException or InvalidOperationException)
        {
            ErrorLog.Write(error, "Microphone list");
            _microphone.ItemsSource = Array.Empty<Microphone>();
            _status.Text = FriendlyError(error, "Could not find microphones");
        }
        finally
        {
            _loadingDevices = false;
            RefreshControls();
        }
    }

    public Task ToggleFloatingRecordingAsync() =>
        ToggleRecordingAsync(_stop is { IsCancellationRequested: false } ? _recordMode : VoiceShortcutMode.Background);

    public async Task ToggleRecordingAsync(VoiceShortcutMode mode = VoiceShortcutMode.MainWindow, bool followIde = false)
    {
        if (_stop is { IsCancellationRequested: false } stop)
        {
            if (_recordMode != mode) { Activity.Add("Ignored", "Another recording is running."); return; }
            Activity.Add("Recording", "Stopped by the shortcut.");
            stop.Cancel();
            RefreshControls();
            _record.IsEnabled = false;
            if (_recordMode == VoiceShortcutMode.Preview)
                GetPreview().ShowStatus("Finishing recording…");
            return;
        }

        if (_operation is not null)
        {
            Activity.Add("Ignored", "Trayvora is busy with another request.");
            return;
        }

        if (_readingIde) return;
        if (followIde && _followIde.IsChecked == true && IdeSession.InCode())
        {
            _readingIde = true;
            try
            {
                var target = await IdeSession.ReadAsync();
                if (target is null) throw new IOException("Choose the chat in Trayvora, or pin this tab using the Trayvora command in VS Code.");
                if (target.Agent == "Codex")
                {
                    if (_sharedChat is null || !await _sharedChat.SelectIdeChatAsync(target.Id)) throw new IOException("The active Codex chat was not found in this profile.");
                    _mode.SelectedIndex = 0;
                }
                else
                {
                    var profile = ClaudeProfile();
                    var chats = await Task.Run(() => ClaudeChats.Find(profile));
                    var chat = chats.FirstOrDefault(item => item.Id == target.Id) ?? throw new IOException("The active Claude chat was not found in this profile.");
                    _claudeItems = chats;
                    _claudeChats.ItemsSource = chats;
                    _claudeChats.SelectedItem = chat;
                    _mode.SelectedIndex = 3;
                }
                if (_operation is not null || _suspended) return;
            }
            catch (Exception error) { GetPreview().ShowStatus(error.Message); return; }
            finally { _readingIde = false; }
        }

        if (mode == VoiceShortcutMode.SharedChat && _sharedChat?.HasChat != true)
        {
            GetPreview().ShowStatus("Open Choose Codex Desktop chat. Find chats and select one.");
            return;
        }
        _replyAudio?.Stop();

        AnywhereDictation.Target? anywhereTarget = null;
        if (mode == VoiceShortcutMode.Anywhere)
        {
            // Remember where the text cursor is before anything else gets focus.
            anywhereTarget = AnywhereDictation.Capture();
        }

        DesktopDictation.Target? dictationTarget = null;
        if (mode == VoiceShortcutMode.Dictation)
        {
            dictationTarget = DesktopDictation.Capture();
            if (dictationTarget is null)
            {
                GetPreview().ShowStatus("Open a chat in Codex Desktop and focus its message field, then press the dictation shortcut.");
                return;
            }
        }

        var origin = Destination();
        var loopback = mode == VoiceShortcutMode.WindowsAudio;
        if (!loopback && _microphone.SelectedItem is null)
        {
            await RefreshDevicesAsync();
        }

        if (_suspended || _operation is not null) return;
        var microphone = _microphone.SelectedItem as Microphone;
        var place = loopback ? RecognitionPlace.ComputerSound : QuestionsActive ? RecognitionPlace.Questions : RecognitionPlace.Main;
        if (!ReadyFor(place) || (!loopback && microphone is null))
        {
            var problem = !ReadyFor(place) ? NotReadyMessage(place) : "No microphone selected. Check the microphone in Trayvora.";
            _status.Text = problem;
            Activity.Add("Not started", problem);
            if (mode is VoiceShortcutMode.WindowsAudio or VoiceShortcutMode.Anywhere) QuietNotice?.Invoke(problem);
            else if (mode is VoiceShortcutMode.Preview or VoiceShortcutMode.Dictation || !IsVisible)
                GetPreview().ShowStatus(problem);
            return;
        }

        using var operation = new CancellationTokenSource();
        if (mode is VoiceShortcutMode.Background or VoiceShortcutMode.WindowsAudio or VoiceShortcutMode.Anywhere) Hide();
        _preview?.Hide();
        _recordMode = mode;
        using var stopRecording = new CancellationTokenSource();
        _operation = operation;
        _stop = stopRecording;
        var bytes = new byte[VoiceCapture.Capacity];
        var language = _languageCodes[Math.Max(0, _language.SelectedIndex)];
        var stopwatch = Stopwatch.StartNew();
        var source = loopback ? "Windows audio" : "Microphone";
        _status.Text = $"{source} on · up to {VoiceCapture.MaxSeconds} seconds";
        _progress.IsVisible = true;
        RefreshControls();
        string? draft = null;
        var loudest = 0.0;
        Activity.Add("Recording", loopback ? "Listening to the computer sound (what plays in speakers/headphones, not the microphone)." : "Listening to the microphone.");
        try
        {
            var transcriber = TranscriberFor(place);
            if (loopback) QuietNotice?.Invoke("listening to the computer sound… press the shortcut again to ask OpenAI");
            var progress = new Progress<double>(peak =>
            {
                loudest = Math.Max(loudest, peak);
                if (ReferenceEquals(_stop, stopRecording) && !operation.IsCancellationRequested)
                {
                    _progress.Value = peak * 100;
                    _status.Text = $"{source} on · {stopwatch.Elapsed:mm\\:ss}";
                }
            });
            var count = await Task.Run(() =>
            {
                if (loopback)
                {
                    if (!OperatingSystem.IsWindows() || _recorder is not WasapiRecorder windows)
                        throw new InvalidOperationException("Windows audio capture is unavailable.");
                    return windows.RecordOutputAsync(bytes, progress, stopRecording.Token, operation.Token);
                }
                return _recorder.RecordAsync(
                    string.IsNullOrEmpty(microphone?.Id) ? null : microphone.Id, bytes, progress,
                    stopRecording.Token, operation.Token);
            });

            _stop = null;
            Activity.Add("Recorded", $"{stopwatch.Elapsed.TotalSeconds:0.0} s, loudest level {loudest * 100:0}%{(loudest < 0.01 ? " (silence)" : "")}.");
            _transcribing = true;
            _status.Text = "Transcribing audio…";
            if (mode == VoiceShortcutMode.Preview) GetPreview().ShowStatus(_status.Text);
            else if (loopback) QuietNotice?.Invoke("transcribing…");
            _progress.IsIndeterminate = true;
            RefreshControls();
            var text = await Task.Run(() => transcriber.TranscribeAsync(
                bytes.AsMemory(0, count), language, operation.Token));
            operation.Token.ThrowIfCancellationRequested();
            if (string.IsNullOrWhiteSpace(text))
            {
                _status.Text = "No speech detected.";
                Activity.Add("Recognized", "No speech detected.");
            }
            else
            {
                _transcript.Text = text;
                _status.Text = "Transcript ready.";
                draft = text;
                Activity.Add("Recognized", $"{text.Length} characters.");
                if (mode == VoiceShortcutMode.MainWindow) _transcript.Focus();
            }
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            _status.Text = "Recording or transcription cancelled.";
            Activity.Add("Cancelled", _status.Text);
        }
        catch (Exception error)
        {
            ErrorLog.Write(error, "Recording / speech recognition", $"shortcut mode {mode}");
            if (error is WhisperModelVerificationException)
            {
                _modelNeedsReplacement = true;
            }

            _status.Text = FriendlyError(error, _stop is null ? "Could not transcribe" : $"{source} unavailable");
            Activity.Add("Error", _status.Text ?? error.GetType().Name);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(bytes);
            _transcribing = false;
            EndOperation();
        }

        if (operation.IsCancellationRequested || _suspended)
        {
            if (mode == VoiceShortcutMode.Preview) _preview?.Hide();
            return;
        }
        if (draft is null)
        {
            if (mode is VoiceShortcutMode.WindowsAudio or VoiceShortcutMode.Anywhere) QuietNotice?.Invoke(_status.Text ?? "No speech detected.");
            else if (mode is VoiceShortcutMode.Preview or VoiceShortcutMode.Dictation)
                GetPreview().ShowStatus(_status.Text ?? "No speech detected.");
            return;
        }
        if (mode == VoiceShortcutMode.Anywhere)
        {
            await DeliverAnywhereAsync(anywhereTarget, draft);
            return;
        }
        if (mode == VoiceShortcutMode.WindowsAudio)
        {
            // Computer sound: ask OpenAI about what was heard and read the answer aloud.
            QuietNotice?.Invoke("asking OpenAI…");
            _codexRun = AskQuestionAsync(draft, silent: true, readAloud: true, longMemory: false);
            await _codexRun;
            QuietNotice?.Invoke(_status.Text ?? "done");
            return;
        }
        if (mode is VoiceShortcutMode.Preview or VoiceShortcutMode.Background or VoiceShortcutMode.SharedChat && Destination() != origin)
        {
            GetPreview().ShowDictationDraft(draft);
            QuietNotice?.Invoke("The destination changed. Your transcript was kept as a draft.");
            return;
        }
        if (mode is VoiceShortcutMode.Background)
        {
            _codexRun = SendToActiveChatAsync(draft, RequestRoute.Auto, silent: true);
            await _codexRun;
        }
        else if (mode == VoiceShortcutMode.SharedChat)
        {
            await SendSharedTrackedAsync(draft, silent: true);
        }
        else if (mode == VoiceShortcutMode.Preview)
        {
            _previewDestination = origin;
            GetPreview().ShowDraft(draft, PreviewSendShortcut, ClaudeActive ? _claudeChat?.Title : !QuestionsActive && _sharedChat?.HasChat == true ? _sharedChat.TargetTitle : null, QuestionsActive);
        }
        else if (dictationTarget is { } target)
        {
            await InsertDictationAsync(target, draft);
        }
    }

    /// <summary>
    /// Records from the selected microphone until <paramref name="stopRecording"/> fires (or the 30-second limit)
    /// and returns the transcript. Used by session dictation; shares the main window's microphone, language and recognizer.
    /// </summary>
    /// <summary>Which recognizer a place uses, for the Error log.</summary>
    private string RecognizerName(RecognitionPlace place) =>
        OperatingSystem.IsWindows() && _speech is not null ? (_speech.CloudFor(place) ? "OpenAI" : "local Whisper") : "default";

    public async Task<string?> DictateAsync(CancellationToken stopRecording, CancellationToken cancel, IProgress<double> level)
    {
        if (_suspended || _operation is not null) throw new IOException("Trayvora is busy with another recording or request. Try again when it finishes.");
        if (_microphone.SelectedItem is null) await RefreshDevicesAsync();
        if (_microphone.SelectedItem is not Microphone microphone) throw new IOException("No microphone found. Check the microphone in the main window.");
        if (!ReadyFor(RecognitionPlace.Sessions)) throw new IOException(NotReadyMessage(RecognitionPlace.Sessions));
        if (_suspended || _operation is not null) throw new IOException("Trayvora is busy with another recording or request.");

        using var operation = CancellationTokenSource.CreateLinkedTokenSource(cancel);
        _operation = operation;
        _replyAudio?.Stop();
        var bytes = new byte[VoiceCapture.Capacity];
        var language = _languageCodes[Math.Max(0, _language.SelectedIndex)];
        RefreshControls();
        try
        {
            var transcriber = TranscriberFor(RecognitionPlace.Sessions);
            var count = await Task.Run(() => _recorder.RecordAsync(
                string.IsNullOrEmpty(microphone.Id) ? null : microphone.Id, bytes, level, stopRecording, operation.Token));
            operation.Token.ThrowIfCancellationRequested();
            _transcribing = true;
            RefreshControls();
            var text = await Task.Run(() => transcriber.TranscribeAsync(bytes.AsMemory(0, count), language, operation.Token));
            operation.Token.ThrowIfCancellationRequested();
            return string.IsNullOrWhiteSpace(text) ? null : text.Trim();
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            throw;
        }
        catch (Exception error)
        {
            // Every failure is logged, including OpenAI errors (401, 429, 5xx, IOException) and timeouts
            // (a TaskCanceledException that nobody asked for).
            ErrorLog.Write(error, "Sessions · speech recognition", $"recognizer {RecognizerName(RecognitionPlace.Sessions)}, language {language}");
            if (error is WhisperModelVerificationException) _modelNeedsReplacement = true;
            if (error is IOException) throw;
            throw new IOException(error is OperationCanceledException
                ? "Speech recognition timed out. Try again."
                : FriendlyError(error, "Could not record or transcribe"), error);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(bytes);
            _transcribing = false;
            EndOperation();
        }
    }

    public Task ToggleQuestionsAsync(bool longMemory)
    {
        var index = longMemory ? 2 : 1;
        if (_suspended || (_operation is not null && (_mode.SelectedIndex != index || _recordMode != VoiceShortcutMode.Background)))
            return Task.CompletedTask;
        _mode.SelectedIndex = index;
        return ToggleRecordingAsync(VoiceShortcutMode.Background);
    }

    private void LoadQuestionMemory()
    {
        if (_memoryFile is null || !File.Exists(_memoryFile)) return;
        _memoryReadFailed = true;
        try
        {
            using var file = File.OpenRead(_memoryFile);
            var memory = System.Text.Json.JsonSerializer.Deserialize<QuestionMemory>(file);
            if (memory?.Exchanges is not null && memory.Summarized >= 0 && memory.Summarized <= memory.Exchanges.Count)
            {
                _memory = memory;
                _memoryReadFailed = false;
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException)
        {
            _memory = new([], null, 0);
        }
    }

    private static bool NeedsSummary(QuestionMemory memory)
    {
        var count = memory.Exchanges.Count - memory.Summarized;
        return count > 16 || (count > 2 && memory.Exchanges.Skip(memory.Summarized)
            .Sum(exchange => (long)exchange.Question.Length + exchange.Answer.Length) > 24000);
    }

    private sealed record QuestionMemory(List<QuestionExchange> Exchanges, string? Summary, int Summarized);

    private Task SendToActiveChatAsync(string? draft = null, RequestRoute? route = null, bool silent = false)
    {
        if (ClaudeActive) return SendClaudeAsync(draft ?? _transcript.Text);
        if (QuestionsActive) return AskQuestionAsync(draft ?? _transcript.Text, silent);
        if (_sharedChat?.HasChat != true) return SendAsync(draft, route);
        var text = draft ?? _transcript.Text;
        return string.IsNullOrWhiteSpace(text) ? Task.CompletedTask : SendSharedTrackedAsync(text, silent);
    }

    private sealed record ClaudeRoute(string Executable, string Profile, ClaudeChat? Chat);

    private string ClaudeProfile() => string.IsNullOrWhiteSpace(_claudeProfile.Text) ? ClaudeChats.DefaultProfile() : _claudeProfile.Text.Trim();

    private void InvalidateClaudeSelection()
    {
        _claudeChat = null;
        _claudeItems = [];
        _claudeChats.ItemsSource = _claudeItems;
        RefreshControls();
    }

    private async Task SendClaudeAsync(string? text)
    {
        if (_suspended || _operation is not null || string.IsNullOrWhiteSpace(text)) return;
        if (_claudeChat is not { } chat)
        {
            _status.Text = "Select a Claude Code session first.";
            return;
        }

        using var operation = new CancellationTokenSource();
        _operation = operation;
        _replyAudio?.Stop();
        _answer.Clear();
        _feed.Begin(text, "Claude Code", _claudeChat?.Workspace);
        _status.Text = $"Waiting for Claude Code · {chat.Title}";
        RefreshControls();
        // Show Claude's reply while it is written.
        var stream = new ReplyStream();
        var shown = -1;
        var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(120) };
        timer.Tick += (_, _) =>
        {
            var (partial, activity, version) = stream.Snapshot();
            if (version == shown) return;
            shown = version;
            _answer.Text = partial;
            _answer.CaretIndex = partial.Length;
            _status.Text = activity is null ? $"Claude Code · {chat.Title}" : $"Claude Code · {activity}";
            var (recent, total) = stream.Steps;
            _feed.Steps(ReplyStream.FormatSteps(recent, total, running: activity is not null));
        };
        timer.Start();
        try
        {
            var reply = await ClaudeChats.SendAsync(_claudeExe.Text?.Trim() ?? "", ClaudeProfile(), chat, text, operation.Token, stream,
                confirm: (name, input, token) => ConfirmClaudeToolAsync(chat, name, input, token));
            timer.Stop();
            _answer.Text = reply;
            _status.Text = stream.Notes ?? "Claude response ready.";
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        { _status.Text = "Claude request cancelled."; }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            if (error is ClaudeChats.UnansweredUpdatesException) _answer.Text = stream.Text;
            _status.Text = error.Message;
        }
        catch (Exception)
        { _status.Text = "Could not run Claude Code. Check the executable and session."; }
        finally
        {
            timer.Stop();
            EndOperation();
        }
    }

    /// <summary>Long memory only when asked for, otherwise the selected mode decides.</summary>
    internal static bool UsesLongMemory(bool? requested, bool longModeSelected) => requested ?? longModeSelected;

    /// <param name="longMemory">null: follow the selected Questions mode; false: short memory, nothing saved to Memory (computer sound).</param>
    private async Task AskQuestionAsync(string? question, bool silent, bool readAloud = false, bool? longMemory = null)
    {
        var useLong = UsesLongMemory(longMemory, LongQuestionsActive);
        if (_operation is not null) Activity.Add("Ignored", "Question not sent: Trayvora is busy.");
        if (_suspended || _operation is not null || string.IsNullOrWhiteSpace(question) || !OperatingSystem.IsWindows()) return;
        if (useLong && _memoryReadFailed)
        {
            _status.Text = "Could not read Memory. Start a new conversation to archive the old file.";
            if (!silent && !IsVisible) GetPreview().ShowStatus(_status.Text);
            return;
        }
        var key = _speech?.Current.ProtectedKey ?? _replyAudio?.SavedSeparateKey;
        if (key is null)
        {
            _status.Text = "Save an OpenAI API key in Settings → API keys first.";
            Activity.Add("OpenAI", "Not sent: no API key saved.");
            if (!silent && !IsVisible) GetPreview().ShowStatus(_status.Text);
            return;
        }

        using var operation = new CancellationTokenSource();
        _operation = operation;
        _replyAudio?.Stop();
        _answer.Clear();
        _feed.Begin(question, "GPT");
        _status.Text = "Waiting for GPT-6 Luna…";
        if (!silent && !IsVisible) GetPreview().ShowStatus(_status.Text);
        RefreshControls();
        string? answer = null;
        try
        {
            var api = new OpenAiQuestions();
            var credential = SpeechSettings.UnprotectKey(key);
            var memory = _memory;
            while (useLong && NeedsSummary(memory))
            {
                var count = Math.Min(4, memory.Exchanges.Count - memory.Summarized - 2);
                var batch = memory.Exchanges.Skip(memory.Summarized).Take(count).ToArray();
                _status.Text = "Summarizing older exchanges…";
                var summary = await api.SummarizeAsync(credential, memory.Summary, batch, operation.Token);
                memory = memory with { Summary = summary, Summarized = memory.Summarized + count };
            }
            Activity.Add("OpenAI", $"Request sent ({(useLong ? "deep" : "quick")} question, {question.Length} characters).");
            var history = useLong ? memory.Exchanges.Skip(memory.Summarized).ToArray() : _questions.ToArray();
            answer = await api.AskAsync(credential, question, history, operation.Token, useLong ? memory.Summary : null);
            operation.Token.ThrowIfCancellationRequested();
            _answer.Text = answer;
            _status.Text = "Answer ready.";
            Activity.Add("OpenAI", $"Answer received ({answer.Length} characters){(readAloud ? ", reading aloud" : "")}.");
            if (useLong && _memoryFile is not null)
            {
                memory.Exchanges.Add(new QuestionExchange(question, answer));
                _memory = memory;
                try { SettingsFile.Write(_memoryFile, memory); }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException)
                { _status.Text = "Answer ready. Could not save Memory beside the executable."; }
            }
            else
            {
                _questions.Add(new QuestionExchange(question, answer));
                if (_questions.Count > 6) _questions.RemoveAt(0);
            }
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            answer = null;
            _status.Text = "Question cancelled.";
            Activity.Add("OpenAI", "Request cancelled.");
        }
        catch (Exception error) when (error is IOException or ArgumentException)
        {
            ErrorLog.Write(error, "OpenAI question", useLong ? "deep question" : "quick question");
            _status.Text = error.Message;
            Activity.Add("OpenAI", $"Failed: {error.Message}");
        }
        catch (Exception error)
        {
            ErrorLog.Write(error, "OpenAI question", useLong ? "deep question" : "quick question");
            _status.Text = "Could not get an answer. Check the saved API key and connection.";
            Activity.Add("OpenAI", $"Failed: {error.GetType().Name}. Check the key and connection.");
        }
        finally
        {
            EndOperation();
        }
        if (!silent && !IsVisible && !_suspended)
        {
            if (answer is null) GetPreview().ShowStatus(_status.Text ?? "Could not get an answer.");
            else GetPreview().ShowAnswer(answer);
        }
        if (answer is not null && (readAloud || _sharedChat?.ReadAloud == true) && _replyAudio is not null)
        {
            Activity.Add("Speech", "Reading the answer aloud.");
            _ = _replyAudio.ReadAsync(answer);
        }
    }

    private Task SendSharedTrackedAsync(string text, bool silent)
    {
        if (_suspended || _operation is not null || _sharedChat?.HasChat != true) return Task.CompletedTask;
        _codexRun = SendSharedAsync(_sharedChat, text, silent);
        return _codexRun;
    }

    private async Task SendSharedAsync(DesktopChatPanel shared, string text, bool silent)
    {
        using var operation = new CancellationTokenSource();
        _operation = operation;
        _replyAudio?.Stop();
        _answer.Clear();
        _feed.Begin(text, "Codex Desktop", shared.TargetWorkspace);
        _status.Text = $"Sending to Codex Desktop: {shared.TargetTitle}…";
        var background = !silent && !IsVisible;
        if (background) GetPreview().ShowStatus(_status.Text);
        RefreshControls();
        DesktopTurn? completedReply = null;
        try
        {
            var result = await shared.SubmitAsync(text, operation.Token);
            completedReply = result;
            _answer.Text = result?.Answer;
            _status.Text = result is null
                ? $"Queued in {shared.TargetTitle}. Open it in Codex Desktop to check progress."
                : $"Desktop chat: {result.Status}.";
            if (background) GetPreview().ShowStatus(_status.Text);
            if (result is not null)
                RequestEnded?.Invoke(result.Status == "completed" ? RequestStatus.Completed : RequestStatus.Failed);
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            _status.Text = "Stopped waiting. Check Codex Desktop before resending.";
            shared.Report(_status.Text);
            if (background && !_suspended && !operation.IsCancellationRequested) GetPreview().ShowStatus(_status.Text);
        }
        catch (Exception error)
        {
            ErrorLog.Write(error, "Codex Desktop chat", shared.TargetTitle);
            _status.Text = "Could not confirm delivery or read the reply. Check the selected Desktop chat before resending.";
            shared.Report(_status.Text);
            if (background && !_suspended && !operation.IsCancellationRequested) GetPreview().ShowStatus(_status.Text);
        }
        finally
        {
            EndOperation();
        }
        if (completedReply is { Status: "completed" } && shared.ReadAloud && _replyAudio is not null)
            _ = _replyAudio.ReadAsync(completedReply.Answer);
    }

    public void AdjustPlaybackVolume(int steps) => _replyAudio?.AdjustVolume(steps);

    internal async Task<bool> ConfirmClaudeToolAsync(ClaudeChat chat, string tool, System.Text.Json.JsonElement input, CancellationToken ct)
    {
        // The CLI reader runs off the UI thread. Closing the window or cancelling a turn denies the request.
        return await Dispatcher.UIThread.InvokeAsync(async () =>
        {
            if (ct.IsCancellationRequested || _disposed) return false;
            var allow = new Button { Content = "Allow once" };
            var deny = new Button { Content = "Deny" };
            var args = new TextBox { Text = input.GetRawText(), IsReadOnly = true, AcceptsReturn = true,
                TextWrapping = Avalonia.Media.TextWrapping.Wrap, MaxHeight = 260 };
            var dialog = new Window { Title = "Claude Code · MCP permission", Width = 500, SizeToContent = SizeToContent.Height,
                WindowStartupLocation = WindowStartupLocation.CenterScreen, Icon = TrayvoraTheme.AppIcon,
                Content = new StackPanel { Margin = new Thickness(20), Spacing = 10, Children =
                { TrayvoraTheme.Heading(tool), TrayvoraTheme.Hint($"{chat.Title} · {chat.Workspace}"), args, TrayvoraTheme.Row(deny, allow) } } };
            TrayvoraTheme.Apply(dialog);
            TrayvoraTheme.StyleControls(allow, deny, args);
            var result = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            allow.Click += (_, _) => { result.TrySetResult(!ct.IsCancellationRequested); dialog.Close(); };
            deny.Click += (_, _) => dialog.Close();
            dialog.Closed += (_, _) => result.TrySetResult(false);
            using var cancelled = ct.Register(() => Dispatcher.UIThread.Post(() => { if (dialog.IsVisible) dialog.Close(); }));
            if (IsVisible) dialog.Show(this); else dialog.Show();
            deny.Focus();
            return await result.Task;
        });
    }

    private bool _disposed;

    public void DisposeSharedChat()
    {
        _disposed = true;
        _discussion?.Pause();
        _discussion?.DisposeWorkbench();
        _fileView?.Dispose();
        _accounts?.Stop();
        HideTerminal();
        if (OperatingSystem.IsWindows())
        {
            _audioToText?.Stop();
            _textToAudio?.Dispose();
        }
        // Let queued session writes finish before the process exits.
        try { _discussion?.PendingSaves.Wait(TimeSpan.FromSeconds(3)); }
        catch (AggregateException) { }
        _replyAudio?.Dispose();
    }

    private async Task DeliverAnywhereAsync(AnywhereDictation.Target? target, string draft)
    {
        using var delivery = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        var result = AnywhereDictation.Result.Failed;
        try
        {
            result = target is { } where
                ? await AnywhereDictation.DeliverAsync(where, draft, delivery.Token)
                : AnywhereDictation.SetClipboard(draft) ? AnywhereDictation.Result.Clipboard : AnywhereDictation.Result.Failed;
        }
        catch (OperationCanceledException)
        {
            result = AnywhereDictation.SetClipboard(draft) ? AnywhereDictation.Result.Clipboard : AnywhereDictation.Result.Failed;
        }
        _status.Text = result switch
        {
            AnywhereDictation.Result.Typed => "Text typed at the cursor.",
            AnywhereDictation.Result.Clipboard => "No text cursor: the text is on the clipboard (Ctrl+V to paste).",
            _ => "Could not type or copy the text. It is in the Trayvora window.",
        };
        Activity.Add("Dictation", _status.Text);
        QuietNotice?.Invoke(_status.Text);
    }

    private async Task InsertDictationAsync(DesktopDictation.Target target, string draft)
    {
        using var insertion = new CancellationTokenSource();
        _operation = insertion;
        RefreshControls();
        try
        {
            var inserted = await DesktopDictation.InsertAsync(target, draft, insertion.Token);
            if (!insertion.IsCancellationRequested && !inserted) GetPreview().ShowDictationDraft(draft);
            _status.Text = inserted ? "Draft inserted in Codex Desktop." : "Dictation draft ready to copy.";
        }
        catch (OperationCanceledException) when (insertion.IsCancellationRequested)
        {
            _status.Text = "Dictation cancelled.";
        }
        finally
        {
            EndOperation();
        }
    }

    private TranscriptPreview GetPreview()
    {
        if (_preview is null)
        {
            _preview = new TranscriptPreview(() => _ = SendPreviewAsync());
            _preview.Closed += (_, _) => _preview = null;
        }

        return _preview;
    }

    public async Task CancelAndWaitAsync()
    {
        Cancel();
        var sessions = _discussion?.StopAndSaveAsync() ?? Task.CompletedTask;
        if (_codexRun is { } run) await run;
        await sessions;
    }

    public async Task ShowHistoryAsync()
    {
        if (_historyWindow is null)
        {
            _historyWindow = new HistoryWindow(_history);
            _historyWindow.Closed += (_, _) => _historyWindow = null;
        }

        _historyWindow.Show();
        _historyWindow.Activate();
        await _historyWindow.SetChatAsync(_chatId);
    }

    private (int Mode, Guid? Thread, string? Profile) Destination() => ClaudeActive
        ? (3, _claudeChat?.Id, ClaudeProfile()) : (_mode.SelectedIndex, _sharedChat?.TargetId ?? _chatId, _sharedChat?.Profile);
    private (int Mode, Guid? Thread, string? Profile)? _previewDestination;

    public async Task SendPreviewAsync()
    {
        if (_suspended || _operation is not null || _preview?.TakeDraft() is not { } draft) return;
        _transcript.Text = draft;
        if (_previewDestination is { } origin && origin != Destination())
        {
            GetPreview().ShowDictationDraft(draft);
            return;
        }
        _codexRun = SendToActiveChatAsync(draft, RequestRoute.Auto);
        await _codexRun;
    }

    public void SpeechSettingsChanged()
    {
        _modelNeedsReplacement = false;
        _replyAudio?.RefreshKeyChoices();
        RefreshControls();
    }

    private async Task SendAsync(string? draft = null, RequestRoute? selectedRoute = null)
    {
        var text = draft ?? _transcript.Text;
        if (_suspended || _operation is not null || string.IsNullOrWhiteSpace(text))
        {
            return;
        }

        using var operation = new CancellationTokenSource();
        _operation = operation;
        using var abort = new CancellationTokenSource();
        _codexAbort = abort;
        _emergencyRequested = false;
        _replyAudio?.Stop();
        _answer.Text = "";
        _status.Text = "Waiting for Codex…";
        RefreshControls();
        var route = RequestRouting.Select(text, selectedRoute ?? (RequestRoute)Math.Max(0, _route.SelectedIndex));
        var localWorkspace = LocalWorkspace;
        _feed.Begin(text, "Codex", route == RequestRoute.LocalGit ? localWorkspace :
            Path.Combine(Environment.GetEnvironmentVariable("VOICEAGENT_CODEX_DIR") ?? Path.Combine(AppContext.BaseDirectory, "codex-data"), "workspace"));
        var chatId = _chatId;
        var reply = new StringBuilder();
        Guid? historyId = null;
        var historyStatus = RequestStatus.Failed;
        string? detail = null;
        var receiving = true;
        var historyUnavailable = false;
        IReadOnlyList<ToolActivity> tools = [];
        try
        {
            try
            {
                historyId = await Task.Run(() => _history.Start(text, chatId, localGit: route == RequestRoute.LocalGit));
                if (_historyWindow is { } history) await history.ReloadAsync();
            }
            catch (Exception)
            {
                historyUnavailable = true;
            }

            var progress = new CodexOutput(delta =>
            {
                reply.Append(delta);
                Dispatcher.UIThread.Post(() =>
                {
                    if (receiving && ReferenceEquals(_operation, operation))
                    {
                        _answer.Text += delta;
                        _answer.CaretIndex = _answer.Text?.Length ?? 0;
                        if (!operation.IsCancellationRequested)
                        {
                            _status.Text = "Receiving response…";
                        }
                    }
                });
            });
            if (route == RequestRoute.LocalGit)
            {
                operation.Token.ThrowIfCancellationRequested();
                if (localWorkspace is null)
                    throw new InvalidOperationException("Choose a folder in Local workspace first.");
                reply.Append(await LocalActions.ReadGitHeadAsync(localWorkspace, operation.Token));
                tools = [new ToolActivity("Local Git · branch and HEAD", "Completed")];
                historyStatus = RequestStatus.Completed;
                _status.Text = "Read directly from the selected folder.";
                return;
            }

            var routedText = route == RequestRoute.AppMcp
                ? "Use the Revqora MCP tools for the Git request. Discover repositories with list_repositories before selecting a repository when needed. If the relevant tool is unavailable, say so. User request:\n" + text
                : text;
            var localResults = historyUnavailable ? null : await Task.Run(() => _history.RecentLocalResults(chatId));
            var stepLog = new ReplyStream();
            var stepsReporter = new ReplyStream.Reporter(step =>
            {
                stepLog.Activity(step);
                var (recent, total) = stepLog.Steps;
                var shown = ReplyStream.FormatSteps(recent, total, running: true);
                Dispatcher.UIThread.Post(() =>
                {
                    if (!ReferenceEquals(_operation, operation)) return;
                    _feed.Steps(shown);
                    if (!operation.IsCancellationRequested) _status.Text = $"Codex · {step}";
                });
            });
            var status = await Task.Run(() => _codex.RunAsync(routedText, progress, operation.Token,
                activities => tools = activities, abort.Token, useRevqora: route == RequestRoute.AppMcp,
                chatId: chatId, localResults: localResults, steps: stepsReporter));
            (historyStatus, _status.Text) = status switch
            {
                CodexTurnStatus.Completed => (RequestStatus.Completed, "Codex completed the request."),
                CodexTurnStatus.Interrupted => (RequestStatus.Interrupted, "Codex interrupted the request."),
                CodexTurnStatus.Failed => (RequestStatus.Failed, "Codex reported a failed request."),
                _ => (RequestStatus.Unknown, "Codex connection ended before the final status. Outcome unknown."),
            };
            if (historyStatus is RequestStatus.Failed or RequestStatus.Unknown) detail = _status.Text;
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            historyStatus = RequestStatus.Cancelled;
            _status.Text = "Request cancelled before sending.";
        }
        catch (Exception error) when (error is IOException or InvalidDataException or InvalidOperationException
            or TimeoutException or ArgumentException or UnauthorizedAccessException)
        {
            ErrorLog.Write(error, "Codex request", $"chat {chatId}");
            _status.Text = error.Message;
            detail = "Codex could not start the request.";
        }
        catch (Exception error)
        {
            ErrorLog.Write(error, "Codex request", $"chat {chatId}");
            _status.Text = FriendlyError(error, "Could not connect to Codex");
            detail = "Could not connect to Codex.";
        }
        finally
        {
            receiving = false;
            if (_emergencyRequested)
            {
                const string audit = "Emergency stop requested by the user.";
                detail = detail is null ? audit : $"{detail} {audit}";
            }
            var answer = reply.ToString();
            _answer.Text = answer;
            _answer.CaretIndex = answer.Length;
            if (historyId is { } id)
            {
                try
                {
                    await Task.Run(() => _history.Finish(id, historyStatus, answer, detail,
                        string.Join(Environment.NewLine, tools.Select(tool => $"{tool.Name} · {tool.Status}"))));
                    if (_historyWindow is { } history) await history.ReloadAsync();
                }
                catch (Exception)
                {
                    historyUnavailable = true;
                }
            }

            if (historyUnavailable) _status.Text += " History could not be saved.";
            _codexAbort = null;
            EndOperation();
            if (tools.Any(tool => tool.Status == "Denied"))
            {
                var close = new Button { Content = "Close" };
                var notice = new Window
                {
                    Title = "Action blocked",
                    Icon = TrayvoraTheme.AppIcon,
                    Width = 420,
                    SizeToContent = SizeToContent.Height,
                    WindowStartupLocation = WindowStartupLocation.CenterOwner,
                    Content = new StackPanel
                    {
                        Margin = new Thickness(20),
                        Spacing = 10,
                        Children =
                        {
                            new TextBlock
                            {
                                Text = "This request attempted an action outside the read-only profile. See Tool activity in History.",
                                TextWrapping = TextWrapping.Wrap,
                            },
                            close,
                        },
                    },
                };
                close.Click += (_, _) => notice.Close();
                if (IsActive) _ = notice.ShowDialog(this);
            }

            RequestEnded?.Invoke(historyStatus);
        }
    }

    public void OnSystemSuspend()
    {
        _suspended = true;
        _replyAudio?.Stop();
        _preview?.Hide();
        Cancel();
        RefreshControls();
    }

    public async Task OnSystemResumeAsync()
    {
        _suspended = false;
        Cancel();
        _refreshOnResume = true;
        RefreshControls();
        if (IsVisible) await RefreshDevicesAsync();
    }

    public void EmergencyStop()
    {
        _discussion?.Pause(emergency: true);
        Cancel();
        RefreshControls();
        if (_codexAbort is { IsCancellationRequested: false } abort)
        {
            _emergencyRequested = true;
            _ = abort.CancelAsync();
        }
    }

    public void Cancel()
    {
        if (_operation is { IsCancellationRequested: false } operation)
        {
            _status.Text = "Cancelling…";
            operation.Cancel();
            RefreshControls();
        }
    }

    private async Task DownloadAsync()
    {
        if (_suspended || _operation is not null)
        {
            return;
        }

        using var operation = new CancellationTokenSource();
        _operation = operation;
        _progress.IsVisible = true;
        _status.Text = "Downloading the model from Hugging Face…";
        RefreshControls();
        try
        {
            var progress = new Progress<double>(value =>
            {
                if (ReferenceEquals(_operation, operation) && !operation.IsCancellationRequested)
                {
                    _progress.Value = value * 100;
                }
            });
            await (OperatingSystem.IsWindows() && _speech is not null ? _speech.Model : _model).DownloadAsync(progress, operation.Token);
            _status.Text = "Model verified. Ready to record.";
            _modelNeedsReplacement = false;
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            _status.Text = "Download cancelled.";
        }
        catch (Exception error)
        {
            ErrorLog.Write(error, "Whisper model download");
            _status.Text = FriendlyError(error, "Model download failed. Try again");
        }
        finally
        {
            EndOperation();
        }
    }

    private bool ModelAvailable => (OperatingSystem.IsWindows() && _speech is not null ? _speech.Ready : _model.Exists) && !_modelNeedsReplacement;

    /// <summary>The place the Record button records for: questions use their own recognizer.</summary>
    private RecognitionPlace ActivePlace => QuestionsActive ? RecognitionPlace.Questions : RecognitionPlace.Main;

    /// <summary>Whether the recognizer chosen for <paramref name="place"/> can be used now.</summary>
    private bool ReadyFor(RecognitionPlace place)
    {
        if (!OperatingSystem.IsWindows() || _speech is null) return ModelAvailable;
        return SpeechSettings.ReadyFor(_speech.Current, place, _speech.Model.Exists && !_modelNeedsReplacement);
    }

    private ISpeechTranscriber TranscriberFor(RecognitionPlace place) =>
        OperatingSystem.IsWindows() && _speech is not null ? _speech.CreateTranscriber(_speech.CloudFor(place)) : _transcriber;

    private string NotReadyMessage(RecognitionPlace place) =>
        OperatingSystem.IsWindows() && _speech is not null && _speech.CloudFor(place)
            ? "OpenAI recognition needs an API key. Add it in Settings → API keys."
            : "Speech recognition is unavailable. Download the Whisper model in Settings.";

    /// <summary>The recognizer chosen for a place (null = default), for the questions chooser.</summary>
    public bool? RecognitionChoice(RecognitionPlace place) => OperatingSystem.IsWindows() ? _speech?.ChoiceFor(place) : null;

    public void SetRecognitionChoice(RecognitionPlace place, bool? cloud)
    {
        if (OperatingSystem.IsWindows()) _speech?.SetChoice(place, cloud);
        RefreshControls();
    }

    /// <summary>Shows the feed of the active mode and chat; a chat seen for the first time is filled from its saved history.</summary>
    private void SyncFeed(bool desktopActive)
    {
        if (ClaudeActive)
            _feed.Use($"claude:{_claudeChat?.Id}", _claudeChat is null ? "Choose a Claude Code session above, then type or dictate a message." : "Your messages to this Claude Code session and its replies appear here.");
        else if (LongQuestionsActive)
            _feed.Use("questions:long", "Ask by voice or type. These answers keep a long memory.",
                () => _memory.Exchanges.TakeLast(20).Select(item => new ChatFeed.Entry(item.Question, item.Answer, "GPT")).ToList());
        else if (QuestionsActive)
            _feed.Use("questions:short", "Ask a quick question by voice or type. GPT remembers the last six exchanges.",
                () => _questions.Select(item => new ChatFeed.Entry(item.Question, item.Answer, "GPT")).ToList());
        else if (desktopActive)
            _feed.Use($"desktop:{_sharedChat!.Profile}:{_sharedChat.TargetId}", "Messages you send to this Codex Desktop chat appear here.");
        else
        {
            var chat = _chatId;
            _feed.Use($"codex:{chat}", "Tell Codex what to do on this computer — type or press Record.", () => CodexHistory(chat));
        }
    }

    private List<ChatFeed.Entry> CodexHistory(Guid chat)
    {
        var entries = new List<ChatFeed.Entry>();
        foreach (var summary in _history.Recent(chat).Take(15).Reverse())
        {
            if (summary.Status == RequestStatus.Running || _history.Find(summary.Id) is not { } details) continue;
            var failed = string.IsNullOrWhiteSpace(details.Answer);
            entries.Add(new ChatFeed.Entry(details.Prompt, failed ? $"No reply ({summary.Status})." : details.Answer, "Codex", failed));
        }
        return entries;
    }

    private void RefreshControls()
    {
        var idle = !_suspended && _operation is null;
        _record.IsEnabled = (!_suspended && _stop is { IsCancellationRequested: false } && _operation?.IsCancellationRequested == false)
            || (idle && !_loadingDevices && ReadyFor(ActivePlace) && _microphone.SelectedItem is not null);
        _send.IsEnabled = idle && !string.IsNullOrWhiteSpace(_transcript.Text);
        _transcript.IsReadOnly = !idle;
        _answer.IsReadOnly = !idle;
        _replyAudio?.Refresh(idle);
        var desktopActive = _sharedChat?.HasChat == true;
        _mode.IsEnabled = idle;
        _clearQuestions.IsVisible = _questionRecognizer.IsVisible = QuestionsActive;
        _clearQuestions.IsEnabled = idle;
        _claudeExe.IsEnabled = _claudeProfile.IsEnabled = _claudeChats.IsEnabled = idle;
        _destination.Text = ClaudeActive ? $"Claude Code · {_claudeChat?.Title ?? "Choose a session"}" : QuestionsActive ? (LongQuestionsActive ? "GPT-6 Luna · long memory" : "GPT-6 Luna · last six exchanges") : desktopActive ? $"Active chat: Codex Desktop · {_sharedChat!.TargetTitle}"
            : $"Active chat: Trayvora · {(_chats.SelectedItem as Conversation)?.Title ?? "local"}";
        if (idle) SyncFeed(desktopActive);
        _send.Content = ClaudeActive ? "Send to Claude" : QuestionsActive ? "Ask" : desktopActive ? "Send to Desktop" : "Send to Codex";
        _route.IsEnabled = idle && !desktopActive && !QuestionsActive && !ClaudeActive;
        _chats.IsEnabled = _newChat.IsEnabled = idle && !desktopActive && !QuestionsActive && !ClaudeActive;
        _sharedChat?.Refresh(idle);
        _cancel.IsEnabled = _operation is { IsCancellationRequested: false };
        _microphone.IsEnabled = idle && !_loadingDevices;
        _language.IsEnabled = idle;
        _download.IsVisible = !ModelAvailable && !(OperatingSystem.IsWindows() && _speech?.Current.Cloud == true);
        _download.IsEnabled = idle;
        _refresh.IsEnabled = idle && !_loadingDevices;
        for (var index = 0; index < _modeButtons.Length; index++)
        {
            TrayvoraTheme.SetSelected(_modeButtons[index], _mode.SelectedIndex == index);
            _modeButtons[index].IsEnabled = idle || _mode.SelectedIndex == index;
        }
        _modeHint.Text = ClaudeActive ? "Messages resume the selected Claude Code session."
            : QuestionsActive ? (LongQuestionsActive ? "Long memory: full transcript saved under Memory, older turns summarized." : "Short memory: keeps the last six exchanges until restart.")
            : desktopActive ? "Messages go to the selected Codex Desktop chat. Codex Desktop keeps the permissions."
            : "Codex runs the request in the Trayvora profile with read-only tools.";
        var recording = _stop is { IsCancellationRequested: false } && _operation is not null;
        TrayvoraTheme.SetSelected(_record, recording);
        if (recording && !_record.Classes.Contains("recording")) _record.Classes.Add("recording");
        if (!recording) _record.Classes.Remove("recording");
        // Built once; only the glyph and label change.
        _recordContent ??= new StackPanel
        {
            Orientation = Avalonia.Layout.Orientation.Horizontal, Spacing = 7,
            Children = { _recordIcon, _recordLabel },
        };
        if (!ReferenceEquals(_record.Content, _recordContent)) _record.Content = _recordContent;
        _recordIcon.Text = recording ? TrayvoraTheme.IconStop : TrayvoraTheme.IconMic;
        _recordLabel.Text = recording ? "Stop" : "Record";
        var state = CurrentAgentState;
        (_stateText.Text, _stateDot.Background) = state switch
        {
            AgentState.Recording => ("Recording…", TrayvoraTheme.Danger),
            AgentState.Transcribing => ("Transcribing…", TrayvoraTheme.Warning),
            AgentState.Sending => ("Waiting for reply…", TrayvoraTheme.Accent),
            AgentState.Busy => (_suspended ? "Paused (sleep)" : "Working…", TrayvoraTheme.Warning),
            _ => (ReadyFor(ActivePlace) ? "Ready" : "Speech model missing", ReadyFor(ActivePlace) ? TrayvoraTheme.Success : TrayvoraTheme.Warning),
        };
        AgentStateChanged?.Invoke(state);
    }

    private void EndOperation()
    {
        _stop = null;
        _operation = null;
        _progress.IsVisible = false;
        _progress.IsIndeterminate = false;
        _progress.Value = 0;
        _feed.Finish(_status.Text);
        // The answer text arrives while the operation still runs, so the read-aloud panel saw "busy";
        // mark it idle again or ReadAsync silently skips the answer.
        _replyAudio?.Refresh(!_suspended);
        RefreshControls();
        if (_refreshOnResume && IsVisible) _ = RefreshDevicesAsync();
    }

    private static StackPanel Row(params Control[] controls) => TrayvoraTheme.Row(controls);

    private static string FriendlyError(Exception error, string fallback) => error switch
    {
        WhisperModelVerificationException or InvalidDataException => error.Message,
        UnauthorizedAccessException => "Access denied. Check Windows microphone permissions or the model folder.",
        FileNotFoundException => "The local model is missing. Download it and retry.",
        _ => $"{fallback} (0x{error.HResult:X8}).",
    };

    private sealed class CodexOutput(Action<string> report) : IProgress<string>
    {
        public void Report(string value) => report(value);
    }
}
