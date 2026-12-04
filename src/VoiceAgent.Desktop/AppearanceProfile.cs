using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Serialization;

namespace VoiceAgent.Desktop;

internal sealed record ThemeLook(
    Dictionary<string, string>? Colors = null,
    Dictionary<string, TextLook>? Text = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)] bool UseDefaultPrimaryInk = false)
{
    internal TextLook Look(string role) => Text?.GetValueOrDefault(role) ?? new();

    // Preserve the primary button ink from profiles saved before Midnight until it is explicitly reset.
    internal string? Color(string role) =>
        Colors?.GetValueOrDefault(role) ??
        (role == "primary-ink" && !UseDefaultPrimaryInk ? Colors?.GetValueOrDefault("on-accent") : null);

    internal ThemeLook WithColor(string role, string? value)
    {
        var colors = new Dictionary<string, string>(Colors ?? [], StringComparer.Ordinal);
        if (value is null) colors.Remove(role);
        else colors[role] = value;
        return this with
        {
            Colors = colors,
            UseDefaultPrimaryInk = role == "primary-ink" ? value is null : UseDefaultPrimaryInk,
        };
    }
}

internal static class AppearanceProfile
{
    internal const string Replies = "agent-replies", Messages = "user-messages", Composer = "composer", Activity = "activity";

    internal sealed record TypographyArea(string Id, string Label, double Size, string Scope, bool ShowInSettings = true);

    internal static readonly TypographyArea[] Roles =
    [
        new(Replies, "Agent replies", 14, "Reply text and Markdown from Codex, Claude and other chat modes."),
        new(Messages, "Your messages", 15, "Messages you have sent."),
        new(Composer, "Message composer", 14, "Text you type in the Discussions composer."),
        new("chat-details", "Chat headers and status", 12, "Agent names, timestamps and delivery status in the chat."),
        new(Activity, "Activity and reasoning", 12, "Tool steps, activity headings and agent reasoning summaries."),
        new("sidebar", "Sidebars and session list", 13, "Session and folder names, sidebar navigation and its buttons."),
        new("workspace", "File Explorer", 12, "Workspace tree, filenames and workspace labels."),
        new("buttons", "Action buttons", 13, "Buttons such as Send and Run command. Sidebar, File Explorer, tabs and menus have their own typography."),
        new("menus", "Menus", 13.5, "Top menus and context menus."),
        new("dropdowns", "Dropdown lists", 13.5, "Selected values and choices in dropdown controls."),
        new("tabs", "Tabs and mode selectors", 13, "Discussion tabs and the Chat, Codex CLI and Claude CLI selectors."),
        new("input", "Other text fields", 14, "Text input outside the Discussions composer."),
        new("toggles", "Checkboxes and switches", 13, "Labels beside checkboxes, switches and radio buttons."),
        new("code", "Code and file previews", 13, "Code blocks, source previews and command output."),
        new("headings", "Section headings", 15, "Section titles across the app."),
        new("labels", "Labels and hints", 12, "Form labels and informational text outside the chat."),
        new("tooltips", "Tooltips", 12, "Text that appears when you hover over a control."),
        new("interface", "Base interface font", 13.5, "The default font for interface text without its own typography."),
        new("chat", "Shared chat text (legacy)", 14, "Fallback for agent replies and your messages without an area override.", ShowInSettings: false),
    ];

    internal static readonly IReadOnlyDictionary<string, (string Dark, string Light)> Palette = new Dictionary<string, (string Dark, string Light)>(StringComparer.Ordinal)
    {
        ["#0E1016"] = ("#15161D", "#FBFCFF"), ["#12141C"] = ("#1A1C24", "#F3F5FC"),
        ["#171A24"] = ("#20222B", "#FFFFFF"), ["#1F2330"] = ("#272935", "#F0F2FA"),
        ["#272C3B"] = ("#303341", "#E7EBF9"), ["#2A2F3E"] = ("#393C49", "#D3D9EA"),
        ["#E9ECF5"] = ("#EEF0F7", "#242B40"), ["#8E96AB"] = ("#B7BDCD", "#515C76"),
        ["#5E667A"] = ("#9DA4BA", "#606A84"), ["#7C8CFF"] = ("#A0ACFF", "#4855AF"),
        ["#262B4D"] = ("#2D324A", "#E3E8FD"), ["#F0627A"] = ("#F58E9F", "#A12441"),
        ["#4FD1A1"] = ("#76CCA9", "#116F4A"), ["#F5B65C"] = ("#E8BD79", "#855300"),
        ["#6EA8FF"] = ("#9ABCFF", "#345DA8"), ["#F19A6B"] = ("#EFAB86", "#9A481E"),
        ["#B7BDCD"] = ("#CDD5E3", "#39445F"), ["#C9CEDD"] = ("#E3E9F2", "#39445F"),
        ["#3A4054"] = ("#494D60", "#A1ABC6"), ["#2F3546"] = ("#363A4B", "#DFE5F7"),
        ["#2D3360"] = ("#3D4259", "#D9E0FA"), ["#12151E"] = ("#1C1E27", "#F9FAFE"),
        ["#151924"] = ("#252733", "#F3F5FC"), ["#141720"] = ("#21232E", "#FFFFFF"),
        ["#3D4785"] = ("#424D78", "#CBDAFF"), ["#919FFF"] = ("#535FAE", "#3F4BA4"),
        ["#6B7AF0"] = ("#464F90", "#34408D"), ["#0E1130"] = ("#10182C", "#FFFFFF"),
        ["#F6DECE"] = ("#4B352B", "#F6DECE"),
        ["#E7F4EB"] = ("#233D31", "#E7F4EB"), ["#F9E6E0"] = ("#402C29", "#F9E6E0"),
        ["#192D29"] = ("#191B23", "#F0F3FC"), ["#EAF5EC"] = ("#EEF0F7", "#29334A"),
        ["#ADBCB2"] = ("#B9BED0", "#535F7B"), ["#30473B"] = ("#303344", "#DDE5FC"), ["#C4F29E"] = ("#A0ACFF", "#4855AF"),
        ["primary-ink"] = ("#F7FAFF", "#FFFFFF"), ["workspace-outline"] = ("#818ED8", "#A8B5E4"),
        ["ambient-cyan"] = ("#9EABFF", "#3C61A1"), ["ambient-violet"] = ("#B6B6FF", "#694DA2"),
        ["tip-blue"] = ("#22242D", "#F3F6FF"), ["tip-violet"] = ("#23252F", "#F6F3FC"), ["tip-teal"] = ("#21232D", "#F3F6FC"),
        ["#0B0D13"] = ("#0B0D13", "#F0F2FA"), ["#D7DCEB"] = ("#D7DCEB", "#293347"), ["#F2C79A"] = ("#F2C79A", "#884C19"),
        ["#2A1A22"] = ("#2A1A22", "#F9E6E9"), ["#5A2635"] = ("#5A2635", "#DAAEB9"),
        ["#FFC2CC"] = ("#FFC2CC", "#782039"), ["#FF9DAE"] = ("#FF9DAE", "#902640"), ["#173A2E"] = ("#173A2E", "#DDF1E5"),
        ["#3A1C26"] = ("#3A1C26", "#F9E6EB"), ["#4A2230"] = ("#4A2230", "#F6D7E1"), ["#552838"] = ("#552838", "#F1CCD8"),
        ["#F47A8E"] = ("#F47A8E", "#912A47"), ["#E0566E"] = ("#E0566E", "#7E233C"),
        ["menu-bg"] = ("#21232E", "#F0F2FA"), ["menu-hover"] = ("#343849", "#E7EBF9"),
        ["dropdown-bg"] = ("#21232E", "#F0F2FA"), ["dropdown-hover"] = ("#343849", "#E7EBF9"),
    };
    internal static readonly IReadOnlyDictionary<string, string> ColorRoles = new Dictionary<string, string>(StringComparer.Ordinal)
    {
        ["background"] = "#0E1016", ["sidebar"] = "#12141C", ["surface"] = "#171A24", ["elevated"] = "#1F2330",
        ["hover"] = "#272C3B", ["border"] = "#2A2F3E", ["text"] = "#E9ECF5", ["muted"] = "#8E96AB", ["subtle"] = "#5E667A",
        ["accent"] = "#7C8CFF", ["selection"] = "#262B4D", ["danger"] = "#F0627A", ["success"] = "#4FD1A1", ["warning"] = "#F5B65C",
        ["codex"] = "#6EA8FF", ["claude"] = "#F19A6B", ["claude-tint"] = "#F6DECE",
        ["diff-addition"] = "#E7F4EB", ["diff-removal"] = "#F9E6E0",
        ["button-text"] = "#B7BDCD", ["button-hover-text"] = "#C9CEDD", ["button-border"] = "#3A4054",
        ["button-hover-bg"] = "#2F3546", ["button-pressed-bg"] = "#2D3360", ["input-bg"] = "#12151E",
        ["input-hover-bg"] = "#151924", ["input-focus-bg"] = "#141720", ["accent-pressed"] = "#3D4785",
        ["accent-hover"] = "#919FFF", ["accent-strong"] = "#6B7AF0", ["on-accent"] = "#0E1130",
        ["workspace-rail"] = "#192D29", ["rail-text"] = "#EAF5EC", ["rail-muted"] = "#ADBCB2",
        ["rail-selected"] = "#30473B", ["rail-accent"] = "#C4F29E",
        ["primary-ink"] = "primary-ink", ["workspace-outline"] = "workspace-outline",
        ["ambient-cyan"] = "ambient-cyan", ["ambient-violet"] = "ambient-violet",
        ["tip-blue"] = "tip-blue", ["tip-violet"] = "tip-violet", ["tip-teal"] = "tip-teal",
        ["code-bg"] = "#0B0D13", ["code-text"] = "#D7DCEB", ["inline-code"] = "#F2C79A",
        ["error-bg"] = "#2A1A22", ["error-border"] = "#5A2635", ["error-text"] = "#FFC2CC",
        ["error-heading"] = "#FF9DAE", ["success-bg"] = "#173A2E",
        ["menu-bg"] = "menu-bg", ["menu-hover"] = "menu-hover", ["dropdown-bg"] = "dropdown-bg", ["dropdown-hover"] = "dropdown-hover",
    };
    internal static readonly IReadOnlyDictionary<string, string> RolesByToken = ColorRoles.ToDictionary(pair => pair.Value, pair => pair.Key);
    internal static string DefaultColor(string role, bool light)
    {
        var pair = Palette[ColorRoles[role]];
        return light ? pair.Light : pair.Dark;
    }

    internal static string Directory => Path.GetFullPath(Environment.GetEnvironmentVariable("VOICEAGENT_SETTINGS_DIR") ??
        Path.Combine(AppContext.BaseDirectory, "settings"));

    internal static string PathFor(string directory) => Path.Combine(directory, "appearance.json");
    internal static string AccessFile(string directory) => Path.Combine(directory, "appearance-mcp.json");

    internal static string Mode(string directory, AppearanceOptions options)
    {
        if (options.ActiveTheme is "light" or "dark") return options.ActiveTheme;
        try { return SettingsFile.Read<string>(Path.Combine(directory, "color-scheme.json")) == "light" ? "light" : "dark"; }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException)
        { return "dark"; }
    }

    internal static T WithLock<T>(string directory, Func<T> action)
    {
        var normalized = Path.TrimEndingDirectorySeparator(Path.GetFullPath(directory));
        if (OperatingSystem.IsWindows()) normalized = normalized.ToUpperInvariant();
        var hash = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(normalized)));
        using var gate = new Mutex(false, $"Trayvora-Appearance-{hash}");
        try
        {
            if (!gate.WaitOne(TimeSpan.FromSeconds(3))) throw new IOException("Appearance settings are busy. Try again.");
        }
        catch (AbandonedMutexException) { }
        try { return action(); }
        finally { gate.ReleaseMutex(); }
    }

    internal static AppearanceOptions Update(string directory, Func<AppearanceOptions, AppearanceOptions> edit, bool agent = false) =>
        WithLock(directory, () =>
        {
            if (agent && !CanWrite(directory)) throw new InvalidOperationException("Enable changes in Trayvora Settings > MCP.");
            var file = PathFor(directory);
            var updated = Appearance.Clean(edit(Appearance.Read(file)));
            SettingsFile.Write(file, updated);
            return updated;
        });

    internal static bool CanWrite(string directory)
    {
        try { return SettingsFile.Read<AppearanceMcpAccess>(AccessFile(directory))?.AllowChanges == true; }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException) { return false; }
    }

    internal static void SetAccess(string directory, bool allowed) =>
        WithLock(directory, () =>
        {
            SettingsFile.Write(AccessFile(directory), new AppearanceMcpAccess(allowed));
            return true;
        });

    private sealed record AppearanceMcpAccess(bool AllowChanges);
}
