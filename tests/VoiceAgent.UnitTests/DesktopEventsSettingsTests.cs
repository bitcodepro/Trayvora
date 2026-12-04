using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Presenters;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using Avalonia.Media;
using Avalonia.VisualTree;
using VoiceAgent.Codex;
using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed partial class DesktopEventsTests
{
    private static void VerifySettingsCategories()
    {
        if (!OperatingSystem.IsWindows()) return;

        var directory = Directory.CreateTempSubdirectory("trayvora-settings-");
        const string originalKey = "sk-settings-fixture-original-5401";
        const string replacementKey = "sk-settings-fixture-replacement-9062";
        try
        {
            var speech = new SpeechSettings(directory.FullName, directory.FullName);
            speech.SaveKey(originalKey);
            var playback = new Expander { Header = "Playback fixture", Content = new CheckBox { Content = "Read replies" } };
            var window = CreateSettingsWindow(speech, directory.FullName, playback);
            try
            {
                window.Show();
                Assert.Contains(VisibleSettingsControls(window).OfType<TextBlock>(), block => block.Text == "Interface language");
                Assert.DoesNotContain(VisibleSettingsControls(window).OfType<TextBox>(), box => box.PasswordChar != '\0');

                SelectSettingsCategory(window, "Shortcuts");
                Assert.Contains(VisibleSettingsControls(window).OfType<Button>(),
                    button => AutomationProperties.GetName(button) == "Record shortcut: Record with preview");
                Assert.DoesNotContain(VisibleSettingsControls(window).OfType<TextBlock>(), block => block.Text == "Interface language");

                SelectSettingsCategory(window, "Audio");
                Assert.DoesNotContain(VisibleSettingsControls(window).OfType<Button>(),
                    button => AutomationProperties.GetName(button) == "Record shortcut: Record with preview");
                Assert.True(SettingsButton(window, "Download selected Whisper model").IsEnabled);
                Assert.Contains(playback, VisibleSettingsControls(window));
                playback.IsExpanded = true;
                var sessions = SessionsRecognition(window);
                Assert.Equal(Recognizers.Index(null), sessions.SelectedIndex);
                sessions.SelectedIndex = Recognizers.Index(true);
                Assert.True(speech.ChoiceFor(RecognitionPlace.Sessions));
                Assert.False(speech.Current.Cloud);

                SelectSettingsCategory(window, "API keys");
                Assert.DoesNotContain(playback, VisibleSettingsControls(window));
                Assert.DoesNotContain(VisibleSettingsControls(window).OfType<ComboBox>(),
                    box => AutomationProperties.GetName(box) == "Discussion dictation");
                var key = Assert.Single(VisibleSettingsControls(window).OfType<TextBox>(), box => box.PasswordChar != '\0');
                Assert.Empty(key.Text ?? "");
                Assert.DoesNotContain(VisibleSettingsControls(window).OfType<TextBlock>(),
                    label => label.Text?.Contains(originalKey, StringComparison.Ordinal) == true);
                key.Text = replacementKey;
                SettingsButton(window, "Save key").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.Empty(key.Text ?? "");
                Assert.DoesNotContain(VisibleSettingsControls(window).OfType<TextBlock>(),
                    label => label.Text?.Contains(replacementKey, StringComparison.Ordinal) == true);
                Assert.Equal(SpeechSettings.Hint(replacementKey), speech.Current.KeyHint);
                Assert.DoesNotContain(replacementKey, File.ReadAllText(Path.Combine(directory.FullName, "speech.json")));

                SelectSettingsCategory(window, "Typography");
                Assert.Contains(VisibleSettingsControls(window).OfType<Label>(), label => Equals(label.Content, "Font family"));
                Assert.Contains(VisibleSettingsControls(window).OfType<Label>(), label => Equals(label.Content, "Font size"));
                Assert.Contains(VisibleSettingsControls(window).OfType<Label>(), label => Equals(label.Content, "Text color"));
                var textAreas = Assert.Single(VisibleSettingsControls(window).OfType<ListBox>(),
                    list => AutomationProperties.GetName(list) == "Typography area");
                Assert.Contains("Agent replies", textAreas.Items);
                Assert.Contains("Sidebars and session list", textAreas.Items);
                Assert.Contains("Action buttons", textAreas.Items);

                SelectSettingsCategory(window, "MCP");
                Assert.True(SettingsButton(window, "Read MCP configuration").IsEnabled);
                var config = Assert.Single(VisibleSettingsControls(window).OfType<TextBox>(),
                    box => box.Text?.Contains("[mcp_servers.trayvora_appearance]", StringComparison.Ordinal) == true);
                Assert.True(config.IsReadOnly);
                Assert.Contains("--appearance-mcp", config.Text);
                Assert.Contains(directory.FullName.Replace("\\", "\\\\", StringComparison.Ordinal), config.Text);
                var permit = Assert.Single(VisibleSettingsControls(window).OfType<CheckBox>(),
                    box => Equals(box.Content, "Allow appearance changes from MCP"));
                Assert.False(permit.IsChecked == true);
                permit.IsChecked = true;
                Assert.True(AppearanceProfile.CanWrite(directory.FullName));
                permit.IsChecked = false;
                Assert.False(AppearanceProfile.CanWrite(directory.FullName));
                Assert.DoesNotContain(VisibleSettingsControls(window).OfType<TextBox>(), box => box.PasswordChar != '\0');

                SelectSettingsCategory(window, "General");
                Assert.Contains(VisibleSettingsControls(window).OfType<TextBlock>(), block => block.Text == "Interface language");
            }
            finally { window.Close(); }

            var reloaded = new SpeechSettings(directory.FullName, directory.FullName);
            Assert.Null(playback.GetLogicalParent());
            var reopened = CreateSettingsWindow(reloaded, directory.FullName, playback);
            try
            {
                reopened.Show();
                SelectSettingsCategory(reopened, "Audio");
                Assert.Equal(Recognizers.Index(true), SessionsRecognition(reopened).SelectedIndex);
                Assert.True(SettingsButton(reopened, "Download selected Whisper model").IsEnabled);
                Assert.Contains(playback, VisibleSettingsControls(reopened));
                Assert.True(playback.IsExpanded);
                Assert.Equal(SpeechSettings.Hint(replacementKey), reloaded.Current.KeyHint);
                Assert.False(reloaded.Current.Cloud);
            }
            finally { reopened.Close(); }
        }
        finally { directory.Delete(recursive: true); }
    }

    [System.Runtime.Versioning.SupportedOSPlatform("windows")]
    private static SettingsWindow CreateSettingsWindow(SpeechSettings speech, string directory, Expander playback) =>
        new(VoiceHotkeys.Default(HotkeyShortcut.Default), _ => null, new CodexSession(directory), speech, () => { },
            new DiscussionSettings(directory), directory, playback);

    private static void VerifyAppearanceReload()
    {
        var directory = Directory.CreateTempSubdirectory("trayvora-live-theme-");
        var window = new Window { Width = 1180, Height = 720 };
        var wasLight = TrayvoraTheme.IsLight;
        try
        {
            Appearance.Load(directory.FullName);
            Appearance.Install(Avalonia.Application.Current!.Styles);
            var combo = new ComboBox { ItemsSource = new[] { "One", "Two" }, SelectedIndex = 0 };
            TrayvoraTheme.StyleControls(combo);
            var store = new DiscussionStore(Path.Combine(directory.FullName, "discussions"));
            var room = store.Create(null);
            room.Messages.Add(new DiscussionMessage(DiscussionMember.Boss, DiscussionMember.Codex, "Typography question", DateTimeOffset.Now));
            room.Messages.Add(new DiscussionMessage(DiscussionMember.Codex, DiscussionMember.Boss, "Typography reply", DateTimeOffset.Now,
                WorkLog: "Test activity"));
            store.Save(room);
            var workbench = new DiscussionWindow(store,
                (_, _, _, _, _, _) => throw new InvalidOperationException("Theme test sent a message."),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            workbench.Initialize();
            DockPanel.SetDock(combo, Dock.Top);
            window.Content = new DockPanel { Children = { combo, workbench } };
            window.Show();
            var rail = workbench.GetLogicalDescendants().OfType<Border>().Single(panel => panel.Classes.Contains("discussion-sidebar"));
            TrayvoraTheme.Select(false);
            PumpUntil(() => Math.Abs(rail.Bounds.Width - 250) < 1);
            Assert.InRange(rail.Bounds.Width, 249, 251);
            foreach (var agent in new[] { "Codex", "Claude" })
            {
                var button = WaitForButton(workbench, $"Configure {agent} chat");
                var content = Assert.IsType<Grid>(button.Content);
                var caption = Assert.Single(content.Children.OfType<TextBlock>(),
                    text => text.Text?.Contains(agent, StringComparison.Ordinal) == true);
                var chevron = Assert.Single(content.Children.OfType<PathIcon>());
                PumpUntil(() => chevron.Bounds.Height > 0 && caption.Bounds.Height > 0);
                Assert.True(chevron.Bounds.Height > 0 && caption.Bounds.Height > 0);
                Assert.InRange(Math.Abs(caption.Bounds.Center.Y - chevron.Bounds.Center.Y), 0, 1);
            }
            var railFill = Assert.IsAssignableFrom<ISolidColorBrush>(rail.Background);
            Assert.Equal(Color.Parse(AppearanceProfile.DefaultColor("workspace-rail", false)), railFill.Color);
            var messages = Assert.Single(workbench.GetLogicalDescendants().OfType<StackPanel>(), panel => panel.Name == "DiscussionTimeline");
            var timeline = messages.GetLogicalAncestors().OfType<Grid>().First();
            var chat = timeline.GetLogicalAncestors().OfType<Grid>().First(grid => grid.Background is not null);
            var chatFill = Assert.IsAssignableFrom<ISolidColorBrush>(chat.Background);
            Assert.Equal(Color.Parse(AppearanceProfile.DefaultColor("background", false)), chatFill.Color);
            TrayvoraTheme.Select(true);
            Assert.Equal(Color.Parse("#F0F3FC"), railFill.Color);
            Assert.Equal(Color.Parse("#FBFCFF"), chatFill.Color);
            foreach (var (textRole, surfaceRole) in new[]
            {
                ("text", "background"), ("muted", "surface"), ("rail-text", "workspace-rail"),
                ("rail-muted", "rail-selected"), ("accent", "selection"), ("primary-ink", "rail-accent"),
                ("button-text", "dropdown-hover"), ("subtle", "tip-violet"),
            })
            {
                var contrast = Contrast(TrayvoraTheme.RoleColor(textRole), TrayvoraTheme.RoleColor(surfaceRole));
                Assert.True(contrast >= 4.5, $"Light {textRole} on {surfaceRole} has {contrast:F2}:1 contrast.");
            }
            TrayvoraTheme.Select(false);
            var newSession = Assert.Single(rail.GetLogicalDescendants().OfType<Button>(), button => Equals(button.Content, "+  New discussion"));
            var send = WaitForButton(workbench, "Send");
            var newTab = WaitForButton(workbench, "New discussion tab");
            var oldButtonSize = send.FontSize;
            var oldSidebarSize = newSession.FontSize;
            PumpUntil(() => workbench.CurrentRoom?.Id == room.Id && messages.Children.Count >= 2);
            var replyView = Assert.Single(messages.GetLogicalDescendants().OfType<MarkdownView>());
            var question = Assert.Single(messages.GetLogicalDescendants().OfType<SelectableTextBlock>(),
                block => block.Text == "Typography question");
            var activity = Assert.Single(messages.GetLogicalDescendants().OfType<Expander>(), expander => Equals(expander.Header, "Activity"));
            activity.IsExpanded = true;
            var step = Assert.Single(activity.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == "Test activity");
            var composer = Assert.Single(workbench.GetLogicalDescendants().OfType<TextBox>(), box => box.Classes.Contains("discussion-composer-input"));

            var originalReplySize = Assert.Single(replyView.GetLogicalDescendants().OfType<SelectableTextBlock>(),
                block => block.Text == "Typography reply").FontSize;
            Appearance.Change(options => options.WithLook(false, "interface", new("Georgia", 19, "#A8CBE5")));
            var inheritedReply = Assert.Single(replyView.GetLogicalDescendants().OfType<SelectableTextBlock>(),
                block => block.Text == "Typography reply");
            Typography(inheritedReply.FontFamily, inheritedReply.FontSize, inheritedReply.Foreground, "Georgia", originalReplySize, "#A8CBE5");
            replyView.ToggleSelecting(focus: false);
            var inheritedPlain = Assert.Single(replyView.Children.OfType<TextBox>());
            Typography(inheritedPlain.FontFamily, inheritedPlain.FontSize, inheritedPlain.Foreground, "Georgia", originalReplySize, "#A8CBE5");
            replyView.ToggleSelecting(focus: false);

            AppearanceProfile.SetAccess(directory.FullName, true);
            AppearanceProfile.Update(directory.FullName, current => current with
            {
                Dark = new(Colors: new() { ["background"] = "#171128", ["workspace-rail"] = "#1F2638" }),
                Light = new(Colors: new() { ["background"] = "#FFF4E9", ["workspace-rail"] = "#F7EEE6" },
                    Text: new()
                    {
                        ["dropdowns"] = new("Georgia", 18, "#312047"),
                        ["buttons"] = new("Consolas", 20, "#152340"),
                        ["sidebar"] = new("Verdana", 17, "#314B72"), ["tabs"] = new("Georgia", 16),
                        ["agent-replies"] = new("Georgia", 23, "#2C3953"), ["user-messages"] = new("Verdana", 16, "#452343"),
                        ["composer"] = new("Consolas", 19, "#303864"), ["input"] = new("Arial", 12, "#374B73"),
                        ["activity"] = new("Arial", 21, "#234432"),
                    }),
                ActiveTheme = "light",
            }, agent: true);

            PumpUntil(() => TrayvoraTheme.IsLight && combo.FontSize == 18);
            Assert.True(TrayvoraTheme.IsLight);
            Assert.Equal("Georgia", combo.FontFamily.Name);
            PumpUntil(() => Math.Abs(rail.Bounds.Width - 206) < 1);
            Assert.InRange(rail.Bounds.Width, 205, 207);
            Assert.Equal(Color.Parse("#F7EEE6"), railFill.Color);
            Assert.Equal(18, combo.FontSize);
            Assert.Equal(("Consolas", 20.0), (send.FontFamily.Name, send.FontSize));
            Assert.Equal(("Verdana", 17.0), (newSession.FontFamily.Name, newSession.FontSize));
            Assert.Equal(("Georgia", 16.0), (newTab.FontFamily.Name, newTab.FontSize));
            Assert.Equal(Color.Parse("#FFF4E9"), chatFill.Color);
            var reply = Assert.Single(replyView.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == "Typography reply");
            Typography(reply.FontFamily, reply.FontSize, reply.Foreground, "Georgia", 23, "#2C3953");
            Typography(question.FontFamily, question.FontSize, question.Foreground, "Verdana", 16, "#452343");
            Typography(composer.FontFamily, composer.FontSize, composer.Foreground, "Consolas", 19, "#303864");
            Typography(step.FontFamily, step.FontSize, step.Foreground, "Arial", 21, "#234432");
            Typography(send.FontFamily, send.FontSize, send.Foreground, "Consolas", 20, "#152340");
            Typography(newSession.FontFamily, newSession.FontSize, newSession.Foreground, "Verdana", 17, "#314B72");
            replyView.ToggleSelecting(focus: false);
            var plain = Assert.Single(replyView.Children.OfType<TextBox>());
            PumpUntil(() => plain.Bounds.Height > 0);
            Typography(plain.FontFamily, plain.FontSize, plain.Foreground, "Georgia", 23, "#2C3953");

            var settings = new Window { Content = Appearance.TypographyCard(), Width = 640, Height = 580 };
            try
            {
                settings.Show();
                var areaList = Assert.Single(VisibleSettingsControls(settings).OfType<ListBox>());
                var family = Assert.Single(VisibleSettingsControls(settings).OfType<TextBox>(),
                    box => AutomationProperties.GetName(box) == "Font family");
                var size = Assert.Single(VisibleSettingsControls(settings).OfType<NumericUpDown>(),
                    box => AutomationProperties.GetName(box) == "Font size");
                var ink = Assert.Single(VisibleSettingsControls(settings).OfType<TextBox>(),
                    box => AutomationProperties.GetName(box) == "Text color");
                Assert.Equal("Agent replies", areaList.SelectedItem);
                Assert.Equal("Georgia", family.Text);
                family.Text = "Segoe UI";
                family.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Enter });
                size.Value = 22;
                ink.Text = "#60385B";
                Typography(plain.FontFamily, plain.FontSize, plain.Foreground, "Segoe UI", 22, "#60385B");
                areaList.SelectedItem = "Action buttons";
                Assert.Equal("Consolas", family.Text);
                Assert.Equal(20, size.Value);
                Assert.Equal("#152340", ink.Text);
                SettingsButton(settings, "Reset color").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                var saved = Appearance.Read(AppearanceProfile.PathFor(directory.FullName));
                Assert.Equal(new TextLook("Consolas", 20), saved.Look(true, "buttons"));
                Assert.Equal(new TextLook("Segoe UI", 22, "#60385B"), saved.Look(true, "agent-replies"));
                Assert.Equal(new TextLook(), saved.Look(false, "agent-replies"));

                areaList.SelectedItem = "Agent replies";
                SettingsButton(settings, "Reset this area").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Appearance.Change(options => options.WithLook(true, "chat", new("Georgia", 18, "#334455")));
                Assert.Equal("", family.Text);
                Assert.Equal("Georgia", family.PlaceholderText);
                Assert.Equal(18, size.Value);
                ink.Text = "#60385B";
                saved = Appearance.Read(AppearanceProfile.PathFor(directory.FullName));
                Assert.Equal(new TextLook(Color: "#60385B"), saved.Overrides(true, "agent-replies"));
                Appearance.Change(options => options.WithLook(true, "chat", new("Arial", 21, "#334455")));
                Typography(plain.FontFamily, plain.FontSize, plain.Foreground, "Arial", 21, "#60385B");
            }
            finally { settings.Close(); }

            TrayvoraTheme.Select(false);
            Assert.Equal(Color.Parse("#171128"), chatFill.Color);
            Assert.Equal(Color.Parse("#1F2638"), railFill.Color);
            Assert.Equal(oldButtonSize, send.FontSize);
            Assert.Equal(oldSidebarSize, newSession.FontSize);
            Assert.Equal("dark", Appearance.Read(AppearanceProfile.PathFor(directory.FullName)).ActiveTheme);
        }
        finally
        {
            window.Close();
            Appearance.Load(null);
            TrayvoraTheme.Select(wasLight);
            directory.Delete(recursive: true);
        }
    }

    private static void Typography(FontFamily family, double size, IBrush? ink, string expectedFamily, double expectedSize, string expectedInk)
    {
        Assert.Equal(expectedFamily, family.Name);
        Assert.Equal(expectedSize, size);
        Assert.Equal(Color.Parse(expectedInk), Assert.IsAssignableFrom<ISolidColorBrush>(ink).Color);
    }

    private static void VerifyPrimaryButtonAppearance()
    {
        var directory = Directory.CreateTempSubdirectory("trayvora-primary-theme-");
        var button = new Button { Content = "Run command" };
        TrayvoraTheme.Primary(button);
        var window = new Window { Content = button, Width = 260, Height = 130 };
        var appStyles = Avalonia.Application.Current!.Styles;
        var themeStyles = new Avalonia.Styling.Styles();
        TrayvoraTheme.AddStyles(themeStyles);
        appStyles.Add(themeStyles);
        var wasLight = TrayvoraTheme.IsLight;
        try
        {
            Appearance.Load(directory.FullName);
            window.Show();
            PumpUntil(() => button.GetVisualDescendants().OfType<ContentPresenter>().Any());
            var presenter = Assert.Single(button.GetVisualDescendants().OfType<ContentPresenter>(), part => part.Name == "PART_ContentPresenter");
            presenter.Transitions = null;
            var state = (IPseudoClasses)button.Classes;

            void CheckStates(Color? savedForeground = null, bool typographyOverride = false)
            {
                foreach (var (hover, pressed) in new[] { (false, false), (true, false), (true, true), (false, true) })
                {
                    state.Set(":pointerover", hover);
                    state.Set(":pressed", pressed);
                    Pump(Task.Delay(140));
                    if (typographyOverride)
                    {
                        Typography(button.FontFamily, button.FontSize, button.Foreground, "Georgia", 19, "#FFFFFF");
                        Typography(presenter.FontFamily, presenter.FontSize, presenter.Foreground, "Georgia", 19, "#FFFFFF");
                    }
                    else Assert.Same(TrayvoraTheme.OnPrimary, button.Foreground);
                    var foreground = Assert.IsAssignableFrom<ISolidColorBrush>(presenter.Foreground).Color;
                    if (savedForeground is { } expected)
                    {
                        Assert.Equal(expected, foreground);
                        continue;
                    }
                    Color[] backgrounds = presenter.Background switch
                    {
                        ISolidColorBrush solid => [solid.Color],
                        ILinearGradientBrush gradient => gradient.GradientStops.Select(stop => stop.Color).ToArray(),
                        _ => throw new InvalidOperationException("Expected a solid color or primary gradient."),
                    };
                    Assert.All(backgrounds, background =>
                    {
                        var contrast = Contrast(foreground, background);
                        Assert.True(contrast >= 4.5, $"Primary text contrast was {contrast:F2}:1 (light: {TrayvoraTheme.IsLight}, hover: {hover}, pressed: {pressed}).");
                    });
                }
            }

            TrayvoraTheme.Select(false);
            CheckStates();
            TrayvoraTheme.Select(true);
            CheckStates();

            File.WriteAllText(AppearanceProfile.PathFor(directory.FullName), """
                {"ActiveTheme":"dark","Dark":{"Colors":{"on-accent":"#DFE8F7"}},"Light":{"Colors":{"on-accent":"#F4E7C0"}}}
                """);
            Appearance.Load(directory.FullName);
            Assert.False(TrayvoraTheme.IsLight);
            CheckStates(Color.Parse("#DFE8F7"));
            TrayvoraTheme.Select(true);
            CheckStates(Color.Parse("#F4E7C0"));

            var card = Appearance.Card();
            var palette = Assert.Single(card.GetLogicalDescendants().OfType<ComboBox>(), box => box.Items.Contains("Primary Ink"));
            palette.SelectedItem = "Primary Ink";
            var color = Assert.Single(palette.GetLogicalParent()!.GetLogicalChildren().OfType<TextBox>());
            Assert.Equal("#F4E7C0", color.Text);
            color.Text = "#F6F2E5";
            CheckStates(Color.Parse("#F6F2E5"));

            Assert.Single(card.GetLogicalDescendants().OfType<Button>(), control => Equals(control.Content, UiLanguage.T("Default color")))
                .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            var expected = AppearanceProfile.DefaultColor("primary-ink", true);
            Assert.Equal(expected, color.Text);
            Appearance.Load(directory.FullName);
            CheckStates(Color.Parse(expected));
            Assert.Equal("#F4E7C0", Appearance.Current.Theme(true).Color("on-accent"));
            Assert.Equal("#DFE8F7", Appearance.Current.Theme(false).Color("primary-ink"));

            Appearance.Change(options => options.WithLook(true, "buttons", new TextLook("Georgia", 19, "#FFFFFF")));
            CheckStates(Colors.White, typographyOverride: true);
            Appearance.Change(options => options.WithLook(true, "buttons", new TextLook()));
            CheckStates(Color.Parse(expected));
        }
        finally
        {
            window.Close();
            appStyles.Remove(themeStyles);
            Appearance.Load(null);
            TrayvoraTheme.Select(wasLight);
            DeleteClosedWorkspace(directory);
        }
    }

    private static double Contrast(Color a, Color b)
    {
        static double Linear(byte channel)
        {
            var value = channel / 255.0;
            return value <= .04045 ? value / 12.92 : Math.Pow((value + .055) / 1.055, 2.4);
        }
        static double Luminance(Color color) => .2126 * Linear(color.R) + .7152 * Linear(color.G) + .0722 * Linear(color.B);
        var first = Luminance(a);
        var second = Luminance(b);
        return (Math.Max(first, second) + .05) / (Math.Min(first, second) + .05);
    }

    private static IEnumerable<Control> VisibleSettingsControls(Window window) =>
        // This fixture has no control templates. ScrollViewer content has logical parents even if it has no visual parent.
        window.GetLogicalDescendants().OfType<Control>().Where(control => control.IsVisible &&
            control.GetLogicalAncestors().OfType<Control>().All(ancestor => ancestor.IsVisible));

    private static void SelectSettingsCategory(Window window, string category) =>
        Assert.Single(VisibleSettingsControls(window).OfType<Button>(), button => AutomationProperties.GetName(button) == category)
            .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));

    private static Button SettingsButton(Window window, string content) =>
        Assert.Single(VisibleSettingsControls(window).OfType<Button>(), button => Equals(button.Content, content));

    private static ComboBox SessionsRecognition(Window window) =>
        Assert.Single(VisibleSettingsControls(window).OfType<ComboBox>(),
            box => AutomationProperties.GetName(box) == "Discussion dictation");
}
