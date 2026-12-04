using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using VoiceAgent.Application;
using VoiceAgent.Codex;

namespace VoiceAgent.Desktop;

internal enum SettingsCategory { General, Appearance, Typography, Shortcuts, Audio, ApiKeys, Agents, Mcp }

[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class SettingsWindow : Window
{
    private readonly Dictionary<SettingsCategory, (Button Link, ScrollViewer Page)> _sections = [];
    private readonly TextBlock _pageTitle = new() { FontSize = 24, FontWeight = FontWeight.SemiBold };

    internal void SelectCategory(SettingsCategory category)
    {
        foreach (var (key, section) in _sections)
        {
            var selected = key == category;
            section.Page.IsVisible = selected;
            TrayvoraTheme.SetSelected(section.Link, selected);
            if (selected) _pageTitle.Text = Avalonia.Automation.AutomationProperties.GetName(section.Link);
        }
    }

    /// <summary>Interface language; applied the next time Trayvora starts.</summary>
    private static Control LanguageCard(string? settingsDirectory)
    {
        if (settingsDirectory is null) return new Panel { IsVisible = false };
        var saved = UiLanguage.Saved(settingsDirectory);
        var choice = new ComboBox
        {
            ItemsSource = UiLanguage.Choices.Select(item => item.Name).ToArray(), MinWidth = 200,
            SelectedIndex = Math.Max(0, Array.FindIndex(UiLanguage.Choices, item => item.Code == saved)),
        };
        TrayvoraTheme.StyleControls(choice);
        var feedback = TrayvoraTheme.Hint("");
        choice.SelectionChanged += (_, _) =>
        {
            if (choice.SelectedIndex < 0) return;
            try
            {
                UiLanguage.Save(settingsDirectory, UiLanguage.Choices[choice.SelectedIndex].Code);
                feedback.Text = UiLanguage.Choices[choice.SelectedIndex].Code == UiLanguage.Current
                    ? "" : "Restart Trayvora to use the selected language.";
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { feedback.Text = "Could not save the setting."; }
        };
        return TrayvoraTheme.Card(
            TrayvoraTheme.Heading("Interface language"),
            TrayvoraTheme.Field("Language", choice),
            feedback);
    }

    /// <summary>Sessions: how many exchanges a "discuss with …" request may use.</summary>
    private static Control SessionsCard(DiscussionSettings? discussion)
    {
        if (discussion is null) return new Panel { IsVisible = false };
        var rounds = new NumericUpDown
        {
            Minimum = DiscussionOptions.MinRounds, Maximum = DiscussionOptions.MaxRounds, Increment = 1, FormatString = "F0",
            Value = discussion.Rounds, MinWidth = 130, HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left,
        };
        TrayvoraTheme.StyleControls(rounds);
        Avalonia.Automation.AutomationProperties.SetName(rounds, "Discussion rounds");
        var feedback = TrayvoraTheme.Hint("");
        rounds.ValueChanged += (_, _) =>
        {
            if (rounds.Value is not { } value) return;
            try
            {
                discussion.SaveRounds((int)value);
                feedback.Text = $"Saved. The next discussion allows up to {(int)value} exchange{((int)value == 1 ? "" : "s")}.";
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                feedback.Text = "Could not save the setting.";
            }
        };
        return TrayvoraTheme.Card(
            TrayvoraTheme.Heading("Discussions"),
            TrayvoraTheme.Field("Discussion rounds", rounds),
            TrayvoraTheme.Hint($"How many times the leading agent may send its plan to the other agent after \"обсуди с Клодом\" / \"discuss with Codex\" ({DiscussionOptions.MinRounds}–{DiscussionOptions.MaxRounds}). After the last round it must send you the final answer."),
            feedback);
    }

    public SettingsWindow(VoiceHotkeys initial, Func<VoiceHotkeys, string?> apply, CodexSession codex, SpeechSettings speech, Action changed,
        DiscussionSettings? discussion = null, string? settingsDirectory = null, Expander? playback = null)
    {
        Title = "Trayvora · Settings";
        Width = 760;
        Height = 550;
        MinWidth = 480;
        MinHeight = 320;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;

        TrayvoraTheme.Apply(this);
        var mcpButton = new Button { Content = "Read MCP configuration" };
        TrayvoraTheme.StyleControls(mcpButton);
        var mcpStatus = new TextBlock { Text = "Codex profile: read-only", TextWrapping = TextWrapping.Wrap };
        mcpButton.Click += async (_, _) =>
        {
            mcpButton.IsEnabled = false;
            try
            {
                var servers = await codex.ConfiguredMcpServersAsync();
                mcpStatus.Text = servers.Count == 0
                    ? "No MCP servers configured in the Trayvora Codex profile."
                    : string.Join(Environment.NewLine, servers);
            }
            catch (Exception)
            {
                mcpStatus.Text = "Could not read MCP configuration. Check the profile and wait for any running turn.";
            }
            finally
            {
                mcpButton.IsEnabled = true;
            }
        };
        KeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                Close();
                args.Handled = true;
            }
        };
        var voice = new VoiceSettingsPanel(initial, apply, speech, changed);
        var navigation = new StackPanel { Spacing = 4 };
        var pages = new Grid();

        void Add(SettingsCategory category, string name, string glyph, params Control[] controls)
        {
            var link = TrayvoraTheme.NavItem(glyph, name);
            var stack = new StackPanel { Margin = new Thickness(20, 14, 20, 20), Spacing = 12 };
            stack.Children.AddRange(controls);
            var page = new ScrollViewer
            {
                Content = stack,
                HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled,
            };
            _sections.Add(category, (link, page));
            navigation.Children.Add(link);
            pages.Children.Add(page);
            link.Click += (_, _) => SelectCategory(category);
            link.KeyDown += (_, args) =>
            {
                var index = navigation.Children.IndexOf(link);
                var target = args.Key switch
                {
                    Key.Up => Math.Max(0, index - 1),
                    Key.Down => Math.Min(navigation.Children.Count - 1, index + 1),
                    Key.Home => 0,
                    Key.End => navigation.Children.Count - 1,
                    _ => -1,
                };
                if (target < 0) return;
                var next = (Button)navigation.Children[target];
                SelectCategory(_sections.First(entry => entry.Value.Link == next).Key);
                next.Focus();
                args.Handled = true;
            };
        }

        Add(SettingsCategory.General, "General", "\uE771", LanguageCard(settingsDirectory));
        Add(SettingsCategory.Appearance, "Appearance", "\uE790", Appearance.Card());
        Add(SettingsCategory.Typography, "Typography", "\uE8D2", Appearance.TypographyCard());
        Add(SettingsCategory.Shortcuts, "Shortcuts", "\uE765", voice.Shortcuts);
        var audio = new StackPanel { Spacing = 12 };
        if (playback is not null)
        {
            audio.Children.Add(playback);
            // The overlay owns the playback controls and uses the same preferences on the next visit.
            Closed += (_, _) => audio.Children.Remove(playback);
        }
        audio.Children.Add(voice.Audio);
        Add(SettingsCategory.Audio, "Audio", TrayvoraTheme.IconMic, audio);
        Add(SettingsCategory.ApiKeys, "API keys", "\uE72E", voice.ApiKeys);
        Add(SettingsCategory.Agents, "Agents", "\uE8BD", SessionsCard(discussion), KeyPhrases.Card());
        Add(SettingsCategory.Mcp, "MCP", "\uE8CE", AppearanceMcpSettings.Card(settingsDirectory ?? AppearanceProfile.Directory),
            TrayvoraTheme.Card(TrayvoraTheme.Heading("Codex MCP servers"), mcpStatus, mcpButton));

        var sidebar = new Border
        {
            Classes = { "appearance-sidebar" },
            Background = TrayvoraTheme.SidebarFill, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 0, 1, 0),
            Padding = new Thickness(12, 18),
            Child = new ScrollViewer { Content = new StackPanel { Spacing = 18, Children =
            {
                new TextBlock { Text = "Settings", Margin = new Thickness(10, 0), FontSize = 19, FontWeight = FontWeight.SemiBold },
                navigation,
            } } },
        };
        var header = new Border
        {
            BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 0, 0, 1),
            Background = TrayvoraTheme.PanelFill, Padding = new Thickness(22, 14), Child = _pageTitle,
        };
        var detail = new Grid { RowDefinitions = new RowDefinitions("Auto,*") };
        Grid.SetRow(pages, 1);
        detail.Children.AddRange([header, pages]);
        var layout = new Grid { ColumnDefinitions = new ColumnDefinitions("157,*"), Background = TrayvoraTheme.WindowFill };
        Grid.SetColumn(detail, 1);
        layout.Children.AddRange([sidebar, detail]);
        Content = layout;
        SelectCategory(SettingsCategory.General);
        Opened += (_, _) =>
        {
            if ((Screens.ScreenFromWindow(this) ?? Screens.Primary) is not { } screen) return;
            var width = Math.Min(Width, screen.WorkingArea.Width / screen.Scaling - 16);
            var height = Math.Min(Height, screen.WorkingArea.Height / screen.Scaling - 56);
            MinWidth = Math.Min(MinWidth, width);
            MinHeight = Math.Min(MinHeight, height);
            Width = width;
            Height = height;
        };
    }
}
