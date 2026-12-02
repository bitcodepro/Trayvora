using Avalonia.Controls;
using Avalonia.Input;

namespace VoiceAgent.Desktop;

internal static class AppearanceMcpSettings
{
    internal static Control Card(string directory)
    {
        var executable = Environment.ProcessPath ?? Path.Combine(AppContext.BaseDirectory, "Trayvora.exe");
        var config = AppearanceMcp.Configuration(executable, Path.GetFullPath(directory));
        var snippet = new TextBox { Text = config, AcceptsReturn = true, IsReadOnly = true,
            Classes = { "code" }, TextWrapping = Avalonia.Media.TextWrapping.Wrap };
        var feedback = TrayvoraTheme.Hint("");
        var copy = new Button { Content = "Copy Codex configuration" };
        var write = new CheckBox { Content = "Allow appearance changes from MCP", IsChecked = AppearanceProfile.CanWrite(directory) };
        TrayvoraTheme.StyleControls(snippet, copy);
        var restoring = false;
        write.IsCheckedChanged += (_, _) =>
        {
            if (restoring) return;
            try
            {
                AppearanceProfile.SetAccess(directory, write.IsChecked == true);
                feedback.Text = write.IsChecked == true ? "MCP can now change the appearance." : "MCP has read-only access.";
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                restoring = true;
                write.IsChecked = AppearanceProfile.CanWrite(directory);
                restoring = false;
                feedback.Text = "Could not save MCP permissions.";
            }
        };
        copy.Click += async (_, _) =>
        {
            if (TopLevel.GetTopLevel(copy)?.Clipboard is not { } clipboard) return;
            try
            {
                await Avalonia.Input.Platform.ClipboardExtensions.SetTextAsync(clipboard, config);
                feedback.Text = "Configuration copied.";
            }
            catch (Exception error) when (error is InvalidOperationException or System.Runtime.InteropServices.ExternalException)
            { feedback.Text = "Select and copy the configuration above."; }
        };
        return TrayvoraTheme.Card(TrayvoraTheme.Heading("Trayvora Appearance MCP"),
            TrayvoraTheme.Hint("Copy this block into Codex config.toml or ask Codex to add it as a local MCP server."),
            snippet, copy, write,
            TrayvoraTheme.Hint("This local server uses standard input and output. It needs no API key and only exposes appearance settings."),
            feedback);
    }
}
