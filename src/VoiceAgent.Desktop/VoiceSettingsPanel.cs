using System.Security.Cryptography;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;

namespace VoiceAgent.Desktop;

[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class VoiceSettingsPanel
{
    public Control Shortcuts { get; }
    public Control Audio { get; }
    public Control ApiKeys { get; }

    public VoiceSettingsPanel(VoiceHotkeys initial, Func<VoiceHotkeys, string?> apply, SpeechSettings speech, Action changed)
    {
        Shortcuts = BuildShortcuts(initial, apply);
        (Audio, ApiKeys) = BuildSpeechPages(speech, changed);
    }

    private static Control BuildShortcuts(VoiceHotkeys initial, Func<VoiceHotkeys, string?> apply)
    {
        var page = new StackPanel { Spacing = 12 };
        page.Styles.Add(new Style(selector => selector.OfType<Expander>().Class("shortcut-details")
            .Template().OfType<ToggleButton>().Name("ExpanderHeader"))
        {
            Setters =
            {
                new Setter(ToggleButton.MinHeightProperty, 34d),
                new Setter(ToggleButton.PaddingProperty, new Thickness(10, 4)),
            },
        });
        var capture = new StackPanel { Spacing = 5 };
        var questions = new StackPanel { Spacing = 5 };
        var playback = new StackPanel { Spacing = 5 };
        Func<bool>? shortcutsChanged = null;
        bool OnShortcutChanged() => shortcutsChanged?.Invoke() == true;
        page.Children.Add(TrayvoraTheme.Hint("Click a key combination to change it. Expand a row to see what it does or choose the keys manually."));
        var feedback = Status();
        page.Children.Add(feedback);
        var preview = AddShortcut(capture, "Record with preview", initial.Preview, OnShortcutChanged,
            "Speak, press again: the text appears in a small panel at the top of the screen. Check or edit it, then send it with “Send preview”. Goes to the mode chosen in the main window (Codex, questions or Claude).");
        var background = AddShortcut(capture, "Record and send at once", initial.Background, OnShortcutChanged,
            "Like the one above, but without the preview: the recognized text goes straight to Codex. A notification appears when the reply is ready.");
        var send = AddShortcut(capture, "Send preview", initial.Send, OnShortcutChanged,
            "Sends the text shown in the preview panel. Works only while the preview is open.");
        var dictate = AddShortcut(capture, "Dictate into Codex Desktop", initial.DictationShortcut, OnShortcutChanged,
            "Codex Desktop must be the active window. Your speech is typed into its message box; nothing is sent until you press Enter there.");
        var shared = AddShortcut(capture, "Send to Codex Desktop chat", initial.SharedShortcut, OnShortcutChanged,
            "Records and sends to the Codex Desktop chat selected in the main window (Codex mode → Choose Codex Desktop chat). Works with the app minimized.");
        var anywhere = AddShortcut(capture, "Dictate anywhere", initial.AnywhereShortcut, OnShortcutChanged,
            "Works in any app (Notepad, Word, a browser, a messenger). Press once and speak, press again to stop: if a text cursor is blinking in the active window the text is typed there, otherwise it is copied to the clipboard so you can paste it with Ctrl+V. Nothing is sent anywhere else, and no window appears.");
        var longQuestions = AddShortcut(questions, "Deep question (GPT, long memory)", initial.LongShortcut, OnShortcutChanged,
            "Ask GPT by voice; the answer appears and can be read aloud. Remembers earlier questions (saved in Memory). Needs an OpenAI API key.");
        var shortQuestions = AddShortcut(questions, "Quick question (GPT, last six exchanges)", initial.ShortShortcut, OnShortcutChanged,
            "Same as above, but remembers only the last six questions while the app runs. Needs an OpenAI API key.");
        var windowsAudio = AddShortcut(playback, "Computer sound → ask OpenAI, answer aloud", initial.LoopbackShortcut, OnShortcutChanged,
            "Press once to start recording what plays on the computer (a video, a call), press again to stop: the speech is recognized, sent to OpenAI as a question and the answer is shown and read aloud. It hears what plays in your speakers or headphones (the other side of a call), not your own microphone. Needs the OpenAI API key.");
        var stopSpeech = AddShortcut(playback, "Stop reading aloud", initial.StopSpeechShortcut, OnShortcutChanged,
            "Stops a reply that is being read aloud right away, whichever voice reads it (Windows or OpenAI), including Text to audio playback.");
        shortcutsChanged = () =>
        {
            try
            {
                var warning = apply(new VoiceHotkeys(preview(), background(), send(), dictate(), shared(), longQuestions(), shortQuestions(), windowsAudio(), stopSpeech(), anywhere()));
                SetStatus(feedback, warning ?? "Shortcuts saved.", warning is not null);
                return warning is null;
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                SetStatus(feedback, "Could not save shortcuts. Previous shortcuts are still active.", warning: true);
                return false;
            }
        };
        page.Children.AddRange([
            TrayvoraTheme.Card(TrayvoraTheme.Heading("Recording and dictation"), capture),
            TrayvoraTheme.Card(TrayvoraTheme.Heading("Questions"), questions),
            TrayvoraTheme.Card(TrayvoraTheme.Heading("Computer sound and playback"), playback),
        ]);
        return page;
    }

    private static (Control Audio, Control ApiKeys) BuildSpeechPages(SpeechSettings speech, Action changed)
    {
        var audio = new StackPanel { Spacing = 12 };
        var provider = new ComboBox { ItemsSource = new[] { "Local Whisper", "OpenAI Audio API" }, SelectedIndex = speech.Current.Cloud ? 1 : 0 };
        var local = new ComboBox { ItemsSource = SpeechSettings.LocalModels, SelectedIndex = speech.Current.Local };
        var remote = new ComboBox { ItemsSource = SpeechSettings.CloudModels, SelectedIndex = speech.Current.Remote };
        var key = new TextBox { PasswordChar = '●', MaxLength = 512, PlaceholderText = "Paste an OpenAI API key (sk-…)" };
        var keyState = Status();
        var saveKey = new Button { Content = "Save key" };
        var sessions = new ComboBox { ItemsSource = Recognizers.Choices, SelectedIndex = Recognizers.Index(speech.ChoiceFor(RecognitionPlace.Sessions)) };
        var soundChoice = new ComboBox { ItemsSource = Recognizers.Choices, SelectedIndex = Recognizers.Index(speech.ChoiceFor(RecognitionPlace.ComputerSound)) };
        AutomationProperties.SetName(sessions, "Discussion dictation");
        var hints = new TextBox
        {
            Text = speech.Current.EffectiveWhisperHints,
            AcceptsReturn = true,
            TextWrapping = TextWrapping.Wrap,
            MinHeight = 104,
            MaxHeight = 180,
            PlaceholderText = "One word or phrase per line",
        };
        var recognitionNote = Status();
        var choicesNote = Status();
        var whisperNote = Status();
        var remoteNote = Status();
        var remove = new Button { Content = "Forget API key" };
        var download = new Button { Content = "Download selected Whisper model" };
        var cancel = new Button { Content = "Cancel download", IsVisible = false };
        var progress = new ProgressBar { Minimum = 0, Maximum = 1, IsVisible = false };
        var apiKeys = TrayvoraTheme.Card(
            TrayvoraTheme.Heading("OpenAI API key"),
            TrayvoraTheme.Hint("Use one API key for OpenAI recognition, questions, and voices. Trayvora encrypts it for your Windows account."),
            TrayvoraTheme.Field("API key", key), TrayvoraTheme.Wrap(saveKey, remove), keyState);
        audio.Children.AddRange([
            TrayvoraTheme.Card(TrayvoraTheme.Heading("Speech recognition"),
                TrayvoraTheme.Field("Default recognizer", provider), recognitionNote),
            TrayvoraTheme.Card(TrayvoraTheme.Heading("Recognition by activity"),
                TrayvoraTheme.Field("Discussion dictation", sessions),
                TrayvoraTheme.Field("Computer-sound shortcut uses", soundChoice),
                TrayvoraTheme.Hint("Automatic uses OpenAI recognition when a key is saved. The shortcut records what plays on the PC, asks OpenAI and reads the answer aloud."), choicesNote),
            TrayvoraTheme.Card(TrayvoraTheme.Heading("Local Whisper"), TrayvoraTheme.Field("Whisper model", local),
                TrayvoraTheme.Wrap(download, cancel), progress, whisperNote,
                TrayvoraTheme.Field("Whisper hints", hints), TrayvoraTheme.Hint("Add names, repository names or jargon, one entry per line.")),
            TrayvoraTheme.Card(TrayvoraTheme.Heading("OpenAI Audio API"), TrayvoraTheme.Field("OpenAI model", remote), remoteNote),
        ]);
        TrayvoraTheme.StyleControls(provider, local, remote, key, hints, saveKey, remove, sessions, soundChoice, download, cancel);
        TrayvoraTheme.Primary(saveKey);

        var syncing = false;
        void SyncControls(Action update)
        {
            syncing = true;
            try { update(); }
            finally { syncing = false; }
        }
        bool WantsCloud() => provider.SelectedIndex == 1;
        bool HasKey() => speech.Current.ProtectedKey is not null;
        void ShowRecognitionStatus()
        {
            if (WantsCloud() && !HasKey())
                SetStatus(recognitionNote, "Add an OpenAI API key in Settings → API keys. Whisper stays active until the key is saved.", warning: true);
            else
                SetStatus(recognitionNote, WantsCloud() ? "Recordings are sent to OpenAI. Audio API usage is billed separately." : "Whisper recognizes speech locally.");
        }
        void ShowKeyStatus()
        {
            remove.IsEnabled = HasKey();
            SetStatus(keyState, HasKey()
                ? $"Key saved: {speech.Current.KeyHint ?? "saved"}. Paste a new key to replace it."
                : "No key saved. Whisper recognition still works; OpenAI features need a key.");
        }
        void ShowWhisperStatus() => SetStatus(whisperNote, speech.ModelAt(local.SelectedIndex).Exists
            ? "The selected Whisper model is installed." : "Download the selected Whisper model before using it.");

        void SaveSpeech(TextBlock feedback, bool saveHints = false)
        {
            if (syncing || provider.SelectedIndex < 0 || local.SelectedIndex < 0 || remote.SelectedIndex < 0) return;
            try
            {
                speech.Save(WantsCloud() && HasKey(), local.SelectedIndex, remote.SelectedIndex, "", saveHints ? hints.Text ?? "" : null);
                if (saveHints) hints.Text = speech.Current.EffectiveWhisperHints;
                changed();
                ShowRecognitionStatus();
                if (ReferenceEquals(feedback, whisperNote)) ShowWhisperStatus();
                if (ReferenceEquals(feedback, remoteNote)) SetStatus(remoteNote, "OpenAI model saved.");
            }
            catch (Exception error) when (error is InvalidOperationException or IOException or UnauthorizedAccessException or CryptographicException)
            {
                SyncControls(() =>
                {
                    provider.SelectedIndex = speech.Current.Cloud ? 1 : 0;
                    local.SelectedIndex = speech.Current.Local;
                    remote.SelectedIndex = speech.Current.Remote;
                });
                SetStatus(feedback, error is InvalidOperationException ? error.Message : "Could not save speech settings.", warning: true);
            }
        }

        void SaveChoice(ComboBox control, RecognitionPlace place)
        {
            if (syncing || control.SelectedIndex < 0) return;
            try
            {
                var choice = Recognizers.Value(control.SelectedIndex);
                speech.SetChoice(place, choice);
                changed();
                SetStatus(choicesNote, choice == true && !HasKey()
                    ? "OpenAI recognition needs a key in Settings → API keys." : "Recognition choice saved.", warning: choice == true && !HasKey());
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                SyncControls(() => control.SelectedIndex = Recognizers.Index(speech.ChoiceFor(place)));
                SetStatus(choicesNote, "Could not save the recognizer.", warning: true);
            }
        }

        provider.SelectionChanged += (_, _) => SaveSpeech(recognitionNote);
        local.SelectionChanged += (_, _) => SaveSpeech(whisperNote);
        remote.SelectionChanged += (_, _) => SaveSpeech(remoteNote);
        sessions.SelectionChanged += (_, _) => SaveChoice(sessions, RecognitionPlace.Sessions);
        soundChoice.SelectionChanged += (_, _) => SaveChoice(soundChoice, RecognitionPlace.ComputerSound);
        hints.LostFocus += (_, _) =>
        {
            if (hints.Text != speech.Current.EffectiveWhisperHints) SaveSpeech(whisperNote, saveHints: true);
        };
        void SaveKeyNow()
        {
            if (string.IsNullOrWhiteSpace(key.Text)) return;
            try
            {
                speech.SaveKey(key.Text, WantsCloud());
                key.Clear();
                ShowKeyStatus();
                ShowRecognitionStatus();
                SetStatus(choicesNote, "");
                changed();
            }
            catch (Exception error) when (error is InvalidOperationException or IOException or UnauthorizedAccessException or CryptographicException)
            {
                SetStatus(keyState, "Could not save the key.", warning: true);
            }
        }
        saveKey.Click += (_, _) => SaveKeyNow();
        key.LostFocus += (_, _) => SaveKeyNow();
        key.KeyDown += (_, args) =>
        {
            if (args.Key != Key.Enter) return;
            SaveKeyNow();
            args.Handled = true;
        };
        remove.Click += (_, _) =>
        {
            try
            {
                speech.RemoveKey();
                key.Clear();
                SyncControls(() => provider.SelectedIndex = 0);
                ShowKeyStatus();
                ShowRecognitionStatus();
                SetStatus(keyState, "API key removed. Local Whisper selected.");
                var requiresKey = speech.Current.SessionCloud == true || speech.Current.ComputerSoundCloud == true;
                SetStatus(choicesNote, requiresKey ? "OpenAI recognition needs a key in Settings → API keys." : "", requiresKey);
                changed();
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                SetStatus(keyState, "Could not remove the key.", warning: true);
            }
        };

        CancellationTokenSource? pending = null;
        audio.DetachedFromVisualTree += (_, _) => pending?.Cancel();
        cancel.Click += (_, _) => pending?.Cancel();
        download.Click += async (_, _) =>
        {
            if (pending is not null || local.SelectedIndex < 0) return;
            var model = speech.ModelAt(local.SelectedIndex);
            using var operation = new CancellationTokenSource();
            pending = operation;
            download.IsEnabled = local.IsEnabled = false;
            progress.Value = 0;
            progress.IsVisible = cancel.IsVisible = true;
            SetStatus(whisperNote, "Downloading the selected Whisper model…");
            try
            {
                await model.DownloadAsync(new Progress<double>(value =>
                {
                    if (ReferenceEquals(pending, operation)) progress.Value = value;
                }), operation.Token);
                SetStatus(whisperNote, "Model downloaded and verified.");
                changed();
            }
            catch (OperationCanceledException) when (operation.IsCancellationRequested) { SetStatus(whisperNote, "Download stopped."); }
            catch (OperationCanceledException) { SetStatus(whisperNote, "The model download timed out. Try again.", warning: true); }
            catch (HttpRequestException error)
            {
                SetStatus(whisperNote, error.StatusCode is { } status
                    ? $"The model server returned HTTP {(int)status}. Try again."
                    : "Could not reach the model server. Check your connection and try again.", warning: true);
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or InvalidDataException or InvalidOperationException)
            {
                SetStatus(whisperNote, error.Message, warning: true);
            }
            finally
            {
                pending = null;
                progress.IsVisible = cancel.IsVisible = false;
                download.IsEnabled = local.IsEnabled = true;
            }
        };
        ShowRecognitionStatus();
        ShowWhisperStatus();
        ShowKeyStatus();
        return (audio, apiKeys);
    }

    private static TextBlock Status() => new() { TextWrapping = TextWrapping.Wrap, IsVisible = false };

    private static void SetStatus(TextBlock block, string message, bool warning = false)
    {
        block.Text = message;
        block.Foreground = warning ? TrayvoraTheme.Warning : TrayvoraTheme.Muted;
        block.IsVisible = message.Length > 0;
    }

    private static Func<HotkeyShortcut> AddShortcut(Panel group, string caption, HotkeyShortcut initial, Func<bool> changed, string hint)
    {
        var ctrl = new CheckBox { Content = "Ctrl", IsChecked = initial.Modifiers.HasFlag(HotkeyModifiers.Ctrl) };
        var alt = new CheckBox { Content = "Alt", IsChecked = initial.Modifiers.HasFlag(HotkeyModifiers.Alt) };
        var shift = new CheckBox { Content = "Shift", IsChecked = initial.Modifiers.HasFlag(HotkeyModifiers.Shift) };
        var win = new CheckBox { Content = "Win", IsChecked = initial.Modifiers.HasFlag(HotkeyModifiers.Win) };
        var codes = ShortcutKeys.ToArray();
        var key = new ComboBox
        {
            ItemsSource = codes.Select(HotkeyShortcut.KeyName).ToArray(),
            SelectedIndex = Math.Max(0, Array.IndexOf(codes, initial.Key)),
            MaxDropDownHeight = 320,
        };
        var record = new Button
        {
            Content = initial.ToString(), MinWidth = 108, MinHeight = 34, Padding = new Thickness(9, 3),
            FontFamily = new FontFamily("Consolas"), VerticalAlignment = VerticalAlignment.Top,
        };
        ToolTip.SetTip(record, "Click, then press the key combination. Esc cancels.");
        AutomationProperties.SetName(record, $"Record shortcut: {caption}");
        TrayvoraTheme.StyleControls(record, key);
        var applied = initial;
        var recording = false;
        var suppress = false;
        HotkeyShortcut Current() => new(
            (ctrl.IsChecked == true ? HotkeyModifiers.Ctrl : 0) |
            (alt.IsChecked == true ? HotkeyModifiers.Alt : 0) |
            (shift.IsChecked == true ? HotkeyModifiers.Shift : 0) |
            (win.IsChecked == true ? HotkeyModifiers.Win : 0),
            codes[Math.Max(0, key.SelectedIndex)]);
        void Fill(HotkeyShortcut shortcut)
        {
            suppress = true;
            ctrl.IsChecked = shortcut.Modifiers.HasFlag(HotkeyModifiers.Ctrl);
            alt.IsChecked = shortcut.Modifiers.HasFlag(HotkeyModifiers.Alt);
            shift.IsChecked = shortcut.Modifiers.HasFlag(HotkeyModifiers.Shift);
            win.IsChecked = shortcut.Modifiers.HasFlag(HotkeyModifiers.Win);
            key.SelectedIndex = Array.IndexOf(codes, shortcut.Key);
            suppress = false;
        }
        void Stop()
        {
            recording = false;
            record.Content = applied.ToString();
        }
        void Commit()
        {
            if (suppress) return;
            var candidate = Current();
            if (changed()) applied = candidate;
            else Fill(applied);
            Stop();
        }
        record.Click += (_, _) =>
        {
            recording = true;
            record.Content = "Press keys…";
        };
        record.LostFocus += (_, _) => { if (recording) Stop(); };
        record.AddHandler(InputElement.KeyDownEvent, (_, e) =>
        {
            if (!recording) return;
            e.Handled = true;
            if (e.Key == Key.Escape) { Stop(); return; }
            if (HotkeyShortcut.VirtualKey(e.Key) is not { } code) return; // still holding modifiers only
            var mods = e.KeyModifiers;
            var shortcut = new HotkeyShortcut(
                (mods.HasFlag(Avalonia.Input.KeyModifiers.Control) ? HotkeyModifiers.Ctrl : 0) |
                (mods.HasFlag(Avalonia.Input.KeyModifiers.Alt) ? HotkeyModifiers.Alt : 0) |
                (mods.HasFlag(Avalonia.Input.KeyModifiers.Shift) ? HotkeyModifiers.Shift : 0) |
                (mods.HasFlag(Avalonia.Input.KeyModifiers.Meta) ? HotkeyModifiers.Win : 0), code);
            if (!shortcut.IsValid)
            {
                record.Content = "Use Ctrl/Alt/Win";
                return;
            }
            Fill(shortcut);
            Commit();
        }, Avalonia.Interactivity.RoutingStrategies.Tunnel);
        var details = new Expander
        {
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Header = new TextBlock { Text = caption, FontWeight = FontWeight.Medium, TextWrapping = TextWrapping.Wrap },
            Content = new StackPanel
            {
                Spacing = 6,
                Children =
                {
                    TrayvoraTheme.Hint(hint),
                    TrayvoraTheme.Wrap(ctrl, alt, shift, win, key),
                    TrayvoraTheme.Hint("If Windows captures a Win combination while recording, choose Win and the key here."),
                },
            },
        };
        details.Classes.Add("shortcut-details");
        AutomationProperties.SetName(details, caption);
        ToolTip.SetTip(details.Header as Control ?? details, hint);
        var row = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 7, Children = { details, record } };
        Grid.SetColumn(record, 1);
        group.Children.Add(row);
        ctrl.IsCheckedChanged += (_, _) => Commit();
        alt.IsCheckedChanged += (_, _) => Commit();
        shift.IsCheckedChanged += (_, _) => Commit();
        win.IsCheckedChanged += (_, _) => Commit();
        key.SelectionChanged += (_, _) => Commit();
        return Current;
    }

    /// <summary>Keys offered for shortcuts: Space, A–Z, 0–9, F1–F24.</summary>
    internal static IEnumerable<uint> ShortcutKeys =>
        new[] { 0x20u }.Concat(Enumerable.Range('A', 26).Select(c => (uint)c))
            .Concat(Enumerable.Range('0', 10).Select(c => (uint)c))
            .Concat(Enumerable.Range(0x70, 24).Select(c => (uint)c));

}
