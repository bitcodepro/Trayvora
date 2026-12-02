using System.Text.Json;
using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed class AppearanceMcpTests
{
    [Fact]
    public void StdioReadsBothThemesAndChecksPermissionOnEveryPatch()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-appearance-");
        try
        {
            var current = AppearanceProfile.Update(folder.FullName, _ => new AppearanceOptions(
                Chat: new("Georgia", 16), Light: new(new() { ["accent"] = "#AA00BB" })));
            var patch = """{"theme":"dark","activate":true,"colors":{"background":"#202030","menu-bg":"#101020"},"typography":{"chat":{"color":"#EEF5FF"},"menus":{"font":"Verdana"},"dropdowns":{"size":17}}}""";
            var denied = Exchange(folder.FullName, patch);
            Assert.True(denied.GetProperty("isError").GetBoolean());
            Assert.Null(Appearance.Read(AppearanceProfile.PathFor(folder.FullName)).Dark);
            AppearanceProfile.SetAccess(folder.FullName, true);
            var applied = Exchange(folder.FullName, patch).GetProperty("structuredContent");
            Assert.Equal("dark", applied.GetProperty("activeTheme").GetString());
            var stored = Appearance.Read(AppearanceProfile.PathFor(folder.FullName));
            Assert.Equal(current.Light!.Colors!["accent"], stored.Light!.Colors!["accent"]);
            Assert.Equal("#202030", stored.Dark!.Colors!["background"]);
            Assert.Equal(new TextLook("Georgia", 16, "#EEF5FF"), stored.Look(false, "chat"));
            Assert.Equal("Verdana", stored.Look(false, "menus").Font);
            Assert.Equal(17, stored.Look(false, "dropdowns").Size);
            Assert.Equal("Georgia", stored.Look(true, "chat").Font);

            var deniedPath = Exchange(folder.FullName, """{"theme":"dark","typography":{"chat":{"font":"https://example.test/font"}}}""");
            Assert.True(deniedPath.GetProperty("isError").GetBoolean());
            Assert.Equal("Georgia", Appearance.Read(AppearanceProfile.PathFor(folder.FullName)).Look(false, "chat").Font);
            var reset = Exchange(folder.FullName, """{"theme":"dark","colors":{"background":null},"typography":{"menus":{"font":null}}}""")
                .GetProperty("structuredContent");
            Assert.Equal(AppearanceProfile.DefaultColor("background", false), reset.GetProperty("dark").GetProperty("colors").GetProperty("background").GetString());
            AppearanceProfile.SetAccess(folder.FullName, false);
            Assert.True(Exchange(folder.FullName, patch).GetProperty("isError").GetBoolean());
        }
        finally { folder.Delete(recursive: true); }
    }

    [Fact]
    public void ResettingPrimaryInkPreservesTheLegacyOnAccentColor()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-appearance-");
        try
        {
            var path = AppearanceProfile.PathFor(folder.FullName);
            File.WriteAllText(path, """
                {"Dark":{"Colors":{"on-accent":"#DFE8F7"}},"Light":{"Colors":{"on-accent":"#F4E7C0"}}}
                """);
            Assert.Equal("#DFE8F7", Appearance.Read(path).Theme(false).Color("primary-ink"));
            AppearanceProfile.SetAccess(folder.FullName, true);

            var applied = Exchange(folder.FullName, """{"theme":"dark","colors":{"primary-ink":"#E5EDFF"}}""");
            Assert.Equal("#E5EDFF", DarkColors(applied).GetProperty("primary-ink").GetString());

            var reset = Exchange(folder.FullName, """{"theme":"dark","colors":{"primary-ink":null}}""");
            var expected = AppearanceProfile.DefaultColor("primary-ink", false);
            Assert.Equal(expected, DarkColors(reset).GetProperty("primary-ink").GetString());
            Assert.Equal("#DFE8F7", DarkColors(reset).GetProperty("on-accent").GetString());
            Assert.Equal("#F4E7C0", Appearance.Read(path).Theme(true).Color("primary-ink"));

            var laterEdit = Exchange(folder.FullName, """{"theme":"dark","colors":{"on-accent":"#BECCDD"}}""");
            Assert.Equal(expected, DarkColors(laterEdit).GetProperty("primary-ink").GetString());
            Assert.Equal("#BECCDD", DarkColors(laterEdit).GetProperty("on-accent").GetString());
        }
        finally { folder.Delete(recursive: true); }

        static JsonElement DarkColors(JsonElement response) =>
            response.GetProperty("structuredContent").GetProperty("dark").GetProperty("colors");
    }

    private static JsonElement Exchange(string directory, string patch)
    {
        using var input = new StringReader("""
            {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"probe","version":"1"}}}
            {"jsonrpc":"2.0","method":"notifications/initialized"}
            {"jsonrpc":"2.0","id":2,"method":"tools/list"}
            {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_appearance"}}
            {"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_appearance","arguments":
            """.TrimEnd() + patch + "}}\n");
        using var output = new StringWriter();
        AppearanceMcp.Run(directory, input, output);
        var lines = output.ToString().Split('\n', StringSplitOptions.RemoveEmptyEntries);
        Assert.Equal(4, lines.Length);
        using var tools = JsonDocument.Parse(lines[1]);
        Assert.Equal(2, tools.RootElement.GetProperty("result").GetProperty("tools").GetArrayLength());
        using var themes = JsonDocument.Parse(lines[2]);
        var data = themes.RootElement.GetProperty("result").GetProperty("structuredContent");
        Assert.True(data.TryGetProperty("light", out _));
        Assert.True(data.TryGetProperty("dark", out _));
        using var result = JsonDocument.Parse(lines[3]);
        return result.RootElement.GetProperty("result").Clone();
    }
}
