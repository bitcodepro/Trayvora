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
    internal static readonly (string Id, string Label, double Size)[] Roles =
    [
        ("interface", "Interface", 13.5), ("chat", "Chat text", 14), ("input", "Text fields", 14),
        ("menus", "Menus", 13.5), ("dropdowns", "Dropdown lists", 13.5),
        ("headings", "Headings", 15), ("code", "Code and file previews", 13),
        ("sidebar", "Sidebars and session list", 13), ("workspace", "Workspace and Activity panes", 12),
        ("buttons", "Form buttons", 13), ("toggles", "Checkboxes and switches", 13),
        ("tabs", "Tabs and mode selectors", 13), ("chat-details", "Chat headers and work logs", 12),
        ("labels", "Form labels", 12), ("tooltips", "Tooltips", 12),
    ];

    internal static readonly IReadOnlyDictionary<string, (string Dark, string Light)> Palette = new Dictionary<string, (string Dark, string Light)>(StringComparer.Ordinal)
    {
        ["#0E1016"] = ("#15161D", "#F7F8F5"), ["#12141C"] = ("#1A1C24", "#EAEFE9"),
        ["#171A24"] = ("#20222B", "#FFFFFF"), ["#1F2330"] = ("#272935", "#EDF2EC"),
        ["#272C3B"] = ("#303341", "#DFEAE2"), ["#2A2F3E"] = ("#393C49", "#CFDAD2"),
        ["#E9ECF5"] = ("#EEF0F7", "#203029"), ["#8E96AB"] = ("#B7BDCD", "#4D6457"),
        ["#5E667A"] = ("#9DA4BA", "#5B6F62"), ["#7C8CFF"] = ("#A0ACFF", "#09744F"),
        ["#262B4D"] = ("#2D324A", "#D9EFE0"), ["#F0627A"] = ("#F58E9F", "#A12441"),
        ["#4FD1A1"] = ("#76CCA9", "#116F4A"), ["#F5B65C"] = ("#E8BD79", "#855300"),
        ["#6EA8FF"] = ("#9ABCFF", "#136A68"), ["#F19A6B"] = ("#EFAB86", "#9A481E"),
        ["#B7BDCD"] = ("#CDD5E3", "#354F41"), ["#C9CEDD"] = ("#E3E9F2", "#354F41"),
        ["#3A4054"] = ("#494D60", "#A5BAAC"), ["#2F3546"] = ("#363A4B", "#CADFD2"),
        ["#2D3360"] = ("#3D4259", "#C7E7D4"), ["#12151E"] = ("#1C1E27", "#F7F9F6"),
        ["#151924"] = ("#252733", "#F1F5F1"), ["#141720"] = ("#21232E", "#F4F7F3"),
        ["#3D4785"] = ("#424D78", "#9ED6B7"), ["#919FFF"] = ("#535FAE", "#076344"),
        ["#6B7AF0"] = ("#464F90", "#055337"), ["#0E1130"] = ("#10182C", "#FFFFFF"),
        ["#F6DECE"] = ("#4B352B", "#F6DECE"),
        ["#E7F4EB"] = ("#233D31", "#E7F4EB"), ["#F9E6E0"] = ("#402C29", "#F9E6E0"),
        ["#192D29"] = ("#191B23", "#192D29"), ["#EAF5EC"] = ("#EEF0F7", "#EAF5EC"),
        ["#ADBCB2"] = ("#B9BED0", "#ADBCB2"), ["#30473B"] = ("#303344", "#30473B"), ["#C4F29E"] = ("#A0ACFF", "#C4F29E"),
        ["primary-ink"] = ("#F7FAFF", "#FFFFFF"), ["workspace-outline"] = ("#818ED8", "#CFDAD2"),
        ["ambient-cyan"] = ("#9EABFF", "#08746E"), ["ambient-violet"] = ("#B6B6FF", "#6D49A3"),
        ["tip-blue"] = ("#22242D", "#FFFFFF"), ["tip-violet"] = ("#23252F", "#FFFFFF"), ["tip-teal"] = ("#21232D", "#FFFFFF"),
        ["#0B0D13"] = ("#0B0D13", "#EFF1F4"), ["#D7DCEB"] = ("#D7DCEB", "#293347"), ["#F2C79A"] = ("#F2C79A", "#884C19"),
        ["#2A1A22"] = ("#2A1A22", "#F9E6E9"), ["#5A2635"] = ("#5A2635", "#DAAEB9"),
        ["#FFC2CC"] = ("#FFC2CC", "#782039"), ["#FF9DAE"] = ("#FF9DAE", "#902640"), ["#173A2E"] = ("#173A2E", "#DDF1E5"),
        ["menu-bg"] = ("#21232E", "#EDF2EC"), ["menu-hover"] = ("#343849", "#DFEAE2"),
        ["dropdown-bg"] = ("#21232E", "#EDF2EC"), ["dropdown-hover"] = ("#343849", "#DFEAE2"),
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
