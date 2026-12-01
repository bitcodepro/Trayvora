using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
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

                SelectSettingsCategory(window, "Agents");
                Assert.True(SettingsButton(window, "Read MCP configuration").IsEnabled);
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
