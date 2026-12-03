using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Presenters;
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

                SelectSettingsCategory(window, "Appearance");
                Assert.Contains(VisibleSettingsControls(window).OfType<TextBlock>(), block => block.Text == "Typography");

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
        var window = new Window();
        var wasLight = TrayvoraTheme.IsLight;
        try
        {
            Appearance.Load(directory.FullName);
            Appearance.Install(Avalonia.Application.Current!.Styles);
            var combo = new ComboBox { ItemsSource = new[] { "One", "Two" }, SelectedIndex = 0 };
            TrayvoraTheme.StyleControls(combo);
            var workbench = new DiscussionWindow(new DiscussionStore(Path.Combine(directory.FullName, "discussions")),
                (_, _, _, _, _, _) => throw new InvalidOperationException("Theme test sent a message."),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            workbench.Initialize();
            DockPanel.SetDock(combo, Dock.Top);
            window.Content = new DockPanel { Children = { combo, workbench } };
            window.Show();
            var rail = workbench.GetLogicalDescendants().OfType<Border>().Single(panel => panel.Classes.Contains("discussion-sidebar"));
            TrayvoraTheme.Select(false);
            PumpUntil(() => rail.Width == 250);
            Assert.Equal(250, rail.Width);
            foreach (var agent in new[] { "Codex", "Claude" })
            {
                var button = WaitForButton(workbench, $"Configure {agent} chat");
                var content = Assert.IsType<Grid>(button.Content);
                var caption = Assert.Single(content.Children.OfType<TextBlock>(), text => text.Text == agent);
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

            AppearanceProfile.SetAccess(directory.FullName, true);
            AppearanceProfile.Update(directory.FullName, current => current with
            {
                Dark = new(Colors: new() { ["background"] = "#171128", ["workspace-rail"] = "#1F2638" }),
                Light = new(Colors: new() { ["background"] = "#FFF4E9", ["workspace-rail"] = "#F7EEE6" },
                    Text: new()
                    {
                        ["dropdowns"] = new("Georgia", 18, "#312047"),
                        ["buttons"] = new("Consolas", 20), ["sidebar"] = new("Verdana", 17), ["tabs"] = new("Georgia", 16),
                    }),
                ActiveTheme = "light",
            }, agent: true);

            PumpUntil(() => TrayvoraTheme.IsLight && combo.FontSize == 18);
            Assert.True(TrayvoraTheme.IsLight);
            Assert.Equal("Georgia", combo.FontFamily.Name);
            Assert.Equal(206, rail.Width);
            Assert.Equal(Color.Parse("#F7EEE6"), railFill.Color);
            Assert.Equal(18, combo.FontSize);
            Assert.Equal(("Consolas", 20.0), (send.FontFamily.Name, send.FontSize));
            Assert.Equal(("Verdana", 17.0), (newSession.FontFamily.Name, newSession.FontSize));
            Assert.Equal(("Georgia", 16.0), (newTab.FontFamily.Name, newTab.FontSize));
            Assert.Equal(Color.Parse("#FFF4E9"), chatFill.Color);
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

            void CheckStates(Color? savedForeground = null)
            {
                foreach (var (hover, pressed) in new[] { (false, false), (true, false), (true, true), (false, true) })
                {
                    state.Set(":pointerover", hover);
                    state.Set(":pressed", pressed);
                    Pump(Task.Delay(140));
                    Assert.Same(TrayvoraTheme.OnPrimary, button.Foreground);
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
