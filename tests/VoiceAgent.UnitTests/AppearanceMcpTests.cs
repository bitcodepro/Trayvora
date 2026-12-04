using System.Collections.Concurrent;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;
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
    public void TypographyAreasPatchIndependentlyAndKeepTheirLegacyFallbacks()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-typography-mcp-");
        try
        {
            AppearanceProfile.Update(folder.FullName, _ => new AppearanceOptions(
                Chat: new("Segoe UI", 18, "#334455"),
                Input: new("Arial", 15, "#223344")));
            AppearanceProfile.SetAccess(folder.FullName, true);
            var result = Exchange(folder.FullName, """
                {"theme":"light","typography":{"agent-replies":{"font":"Georgia","size":22,"color":"#193852"},
                "composer":{"font":"Consolas","size":17,"color":"#284563"},
                "sidebar":{"font":"Verdana","size":16,"color":"#391B61"},
                "buttons":{"font":"Arial","size":15,"color":"#104A40"}}}
                """).GetProperty("structuredContent");
            var areas = result.GetProperty("typographyAreas").EnumerateArray()
                .ToDictionary(area => area.GetProperty("id").GetString()!);
            foreach (var id in new[] { "agent-replies", "user-messages", "activity", "composer", "sidebar", "buttons" })
                Assert.False(string.IsNullOrWhiteSpace(areas[id].GetProperty("scope").GetString()));

            var stored = Appearance.Read(AppearanceProfile.PathFor(folder.FullName));
            Assert.Equal(new TextLook("Georgia", 22, "#193852"), stored.Look(true, "agent-replies"));
            Assert.Equal(new TextLook("Consolas", 17, "#284563"), stored.Look(true, "composer"));
            Assert.Equal(new TextLook("Verdana", 16, "#391B61"), stored.Look(true, "sidebar"));
            Assert.Equal(new TextLook("Arial", 15, "#104A40"), stored.Look(true, "buttons"));
            Assert.Equal(new TextLook("Segoe UI", 18, "#334455"), stored.Look(true, "user-messages"));
            Assert.Equal(stored.Chat, stored.Look(false, "agent-replies"));
            Assert.Equal(stored.Input, stored.Look(false, "composer"));
            Assert.Equal(new TextLook(), stored.Look(false, "sidebar"));

            var reset = Exchange(folder.FullName, """{"theme":"light","typography":{"agent-replies":{"size":null}}}""")
                .GetProperty("structuredContent").GetProperty("light").GetProperty("typography");
            Assert.Equal("Georgia", reset.GetProperty("agent-replies").GetProperty("font").GetString());
            Assert.Equal(18, reset.GetProperty("agent-replies").GetProperty("size").GetInt32());
            Assert.Null(Appearance.Read(AppearanceProfile.PathFor(folder.FullName)).Overrides(true, "agent-replies").Size);
            Assert.Equal("#193852", reset.GetProperty("agent-replies").GetProperty("color").GetString());
            Assert.Equal(16, reset.GetProperty("sidebar").GetProperty("size").GetInt32());

            var colorOnly = Exchange(folder.FullName, """{"theme":"dark","typography":{"agent-replies":{"color":"#A8CBE5"}}}""");
            Assert.False(colorOnly.TryGetProperty("isError", out var colorError) && colorError.GetBoolean());
            stored = Appearance.Read(AppearanceProfile.PathFor(folder.FullName));
            Assert.Equal(new TextLook(Color: "#A8CBE5"), stored.Overrides(false, "agent-replies"));
            Assert.Equal(new TextLook("Segoe UI", 18, "#A8CBE5"), stored.Look(false, "agent-replies"));

            var shared = Exchange(folder.FullName, """{"theme":"dark","typography":{"chat":{"font":"Verdana","size":21}}}""")
                .GetProperty("structuredContent").GetProperty("dark").GetProperty("typography").GetProperty("agent-replies");
            Assert.Equal("Verdana", shared.GetProperty("font").GetString());
            Assert.Equal(21, shared.GetProperty("size").GetInt32());
            Assert.Equal("#A8CBE5", shared.GetProperty("color").GetString());
            stored = Appearance.Read(AppearanceProfile.PathFor(folder.FullName));
            Assert.Equal(new TextLook(Color: "#A8CBE5"), stored.Overrides(false, "agent-replies"));
            Assert.Equal(new TextLook("Verdana", 21, "#A8CBE5"), stored.Look(false, "agent-replies"));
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

    [Fact]
    public void AudioToolsUseTheExistingCloudProvidersAndReturnMcpAudio()
    {
        if (!OperatingSystem.IsWindows()) return;
        var folder = Directory.CreateTempSubdirectory("trayvora-audio-mcp-");
        try
        {
            const string key = "sk-synthetic-audio-mcp-fixture";
            var directory = folder.FullName;
            var speech = new SpeechSettings(directory, directory);
            speech.SaveKey(key, cloud: true);
            using var transport = new AudioTransport(key);
            using var client = new HttpClient(transport);

            var denied = Call("synthesize_speech", new { text = "Fixture" });
            Assert.True(denied.GetProperty("isError").GetBoolean());
            Assert.Equal(0, transport.Requests);
            SettingsFile.Write(Path.Combine(directory, "playback.json"),
                new PlaybackOptions(Cloud: true, OpenAiVoice: "cedar", OpenAiSpeed: 1.25, KeySource: PlaybackKeySource.Recognition));

            var recognized = Call("transcribe_audio", new { audioBase64 = Convert.ToBase64String([1, 2, 3]), format = "wav", language = "uk" });
            Assert.Equal("fixture transcript", recognized.GetProperty("structuredContent").GetProperty("text").GetString());

            var file = Path.Combine(directory, "fixture.wav");
            File.WriteAllBytes(file, [1, 2, 3]);
            var fromFile = Call("transcribe_audio", new { path = file, language = "uk" });
            Assert.Equal("fixture transcript", fromFile.GetProperty("content")[0].GetProperty("text").GetString());

            foreach (var format in new[] { "mp3", "wav" })
            {
                var generated = Call("synthesize_speech", new { text = "Fixture", format });
                var audio = generated.GetProperty("content")[0];
                Assert.Equal("audio", audio.GetProperty("type").GetString());
                Assert.Equal(format == "mp3" ? "audio/mpeg" : "audio/wav", audio.GetProperty("mimeType").GetString());
                Assert.Equal([4, 5, 6], audio.GetProperty("data").GetBytesFromBase64());
                Assert.Equal(format, transport.LastFormat);
            }

            speech.Save(false, 0, 0, "");
            Assert.True(Call("transcribe_audio", new { path = file, language = "uk" }).GetProperty("isError").GetBoolean());
            Assert.Equal(4, transport.Requests);

            JsonElement Call(string tool, object arguments)
            {
                using var input = new StringReader("""
                    {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}
                    """ + "\n" + JsonSerializer.Serialize(new { jsonrpc = "2.0", id = 2, method = "tools/call", @params = new { name = tool, arguments } }) + "\n");
                using var output = new StringWriter();
                AppearanceMcp.Run(directory, input, output, client);
                var response = output.ToString();
                Assert.DoesNotContain(key, response);
                using var parsed = JsonDocument.Parse(response.Split('\n', StringSplitOptions.RemoveEmptyEntries)[1]);
                return parsed.RootElement.GetProperty("result").Clone();
            }
        }
        finally { folder.Delete(recursive: true); }
    }

    [Theory]
    [InlineData("transcribe_audio", "2", "\"2\"")]
    [InlineData("synthesize_speech", "\"2\"", "2")]
    public async Task StdioCancelsTheMatchingAudioRequestAndKeepsReading(string tool, string requestId, string otherId)
    {
        if (!OperatingSystem.IsWindows()) return;
        var timeout = TimeSpan.FromSeconds(5);
        var folder = Directory.CreateTempSubdirectory("trayvora-audio-cancellation-");
        using var input = new InteractiveInput();
        using var output = new InteractiveOutput();
        using var transport = new WaitingAudioTransport();
        using var client = new HttpClient(transport);
        var directory = folder.FullName;
        new SpeechSettings(directory, directory).SaveKey("sk-synthetic-audio-mcp-fixture", cloud: true);
        SettingsFile.Write(Path.Combine(directory, "playback.json"),
            new PlaybackOptions(Cloud: true, KeySource: PlaybackKeySource.Recognition));
        var server = Task.Run(() => AppearanceMcp.Run(directory, input, output, client));
        try
        {
            input.Send("""{"jsonrpc":"2.0","id":1,"method":"initialize"}""");
            Assert.Equal("1", await output.NextId(timeout));
            var arguments = tool == "transcribe_audio"
                ? """{"audioBase64":"AQID","format":"wav"}""" : """{"text":"Fixture"}""";
            input.Send($$$"""{"jsonrpc":"2.0","id":{{{requestId}}},"method":"tools/call","params":{"name":"{{{tool}}}","arguments":{{{arguments}}}}}""");
            await transport.Started.Task.WaitAsync(timeout);

            input.Send($$$"""{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":{{{otherId}}}}}""");
            input.Send("""{"jsonrpc":"2.0","id":3,"method":"ping"}""");
            Assert.Equal("3", await output.NextId(timeout));
            Assert.False(transport.Cancelled.Task.IsCompleted);

            input.Send($$$"""{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":{{{requestId}}}}}""");
            input.Send("""{"jsonrpc":"2.0","id":4,"method":"ping"}""");
            await transport.Cancelled.Task.WaitAsync(timeout);
            Assert.Equal("4", await output.NextId(timeout));

            input.Finish();
            await server.WaitAsync(timeout);
            Assert.False(output.HasExtraResponse);
        }
        finally
        {
            input.Finish();
            transport.Release.TrySetResult();
            try { await server.WaitAsync(timeout); }
            finally { folder.Delete(recursive: true); }
        }
    }

    private sealed class InteractiveInput : TextReader
    {
        private readonly BlockingCollection<string> _lines = new();
        private string _line = "";
        private int _offset;

        public void Send(string line) => _lines.Add(line + "\n");
        public void Finish() => _lines.CompleteAdding();

        public override int Read()
        {
            if (_offset == _line.Length)
            {
                if (!_lines.TryTake(out var next, Timeout.Infinite)) return -1;
                _line = next;
                _offset = 0;
            }
            return _line[_offset++];
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing) _lines.Dispose();
            base.Dispose(disposing);
        }
    }

    private sealed class InteractiveOutput : TextWriter
    {
        private readonly Channel<string> _lines = Channel.CreateUnbounded<string>();
        public override Encoding Encoding => Encoding.UTF8;
        public override void WriteLine(string? value) => _lines.Writer.TryWrite(value!);
        public bool HasExtraResponse => _lines.Reader.TryPeek(out _);

        public async Task<string> NextId(TimeSpan timeout)
        {
            using var response = JsonDocument.Parse(await _lines.Reader.ReadAsync().AsTask().WaitAsync(timeout));
            Assert.True(response.RootElement.TryGetProperty("result", out _));
            return response.RootElement.GetProperty("id").GetRawText();
        }
    }

    private sealed class WaitingAudioTransport : HttpMessageHandler
    {
        public TaskCompletionSource Started { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public TaskCompletionSource Cancelled { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public TaskCompletionSource Release { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            Started.TrySetResult();
            try { await Release.Task.WaitAsync(cancellationToken); }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                Cancelled.TrySetResult();
                throw;
            }
            return new(System.Net.HttpStatusCode.OK) { Content = new StringContent("""{"text":"unexpected transcript"}""") };
        }
    }

    private sealed class AudioTransport(string key) : HttpMessageHandler
    {
        public int Requests { get; private set; }
        public string? LastFormat { get; private set; }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            Requests++;
            Assert.Equal("api.openai.com", request.RequestUri?.Host);
            Assert.Equal(key, request.Headers.Authorization?.Parameter);
            if (request.RequestUri?.AbsolutePath == "/v1/audio/transcriptions")
            {
                var parts = Assert.IsType<MultipartFormDataContent>(request.Content).ToArray();
                Assert.Equal("audio/wav", parts[0].Headers.ContentType?.MediaType);
                Assert.Equal([1, 2, 3], await parts[0].ReadAsByteArrayAsync(cancellationToken));
                Assert.Equal("uk", await parts[2].ReadAsStringAsync(cancellationToken));
                return new(System.Net.HttpStatusCode.OK) { Content = new StringContent("""{"text":"fixture transcript"}""") };
            }
            Assert.Equal("/v1/audio/speech", request.RequestUri?.AbsolutePath);
            using var speech = JsonDocument.Parse(await request.Content!.ReadAsStringAsync(cancellationToken));
            Assert.Equal("cedar", speech.RootElement.GetProperty("voice").GetString());
            Assert.Equal(1.25, speech.RootElement.GetProperty("speed").GetDouble());
            LastFormat = speech.RootElement.GetProperty("response_format").GetString();
            return new(System.Net.HttpStatusCode.OK) { Content = new ByteArrayContent([4, 5, 6]) };
        }
    }

    private static JsonElement Exchange(string directory, string patch)
    {
        using var arguments = JsonDocument.Parse(patch);
        using var input = new StringReader("""
            {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"probe","version":"1"}}}
            {"jsonrpc":"2.0","method":"notifications/initialized"}
            {"jsonrpc":"2.0","id":2,"method":"tools/list"}
            {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_appearance"}}
            {"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_appearance","arguments":
            """.TrimEnd() + JsonSerializer.Serialize(arguments.RootElement) + "}}\n");
        using var output = new StringWriter();
        AppearanceMcp.Run(directory, input, output);
        var lines = output.ToString().Split('\n', StringSplitOptions.RemoveEmptyEntries);
        Assert.Equal(4, lines.Length);
        using var tools = JsonDocument.Parse(lines[1]);
        Assert.Equal(4, tools.RootElement.GetProperty("result").GetProperty("tools").GetArrayLength());
        using var themes = JsonDocument.Parse(lines[2]);
        var data = themes.RootElement.GetProperty("result").GetProperty("structuredContent");
        Assert.True(data.TryGetProperty("light", out _));
        Assert.True(data.TryGetProperty("dark", out _));
        Assert.Contains(data.GetProperty("typographyAreas").EnumerateArray(), group => group.GetProperty("id").GetString() == "sidebar");
        using var result = JsonDocument.Parse(lines[3]);
        return result.RootElement.GetProperty("result").Clone();
    }
}
