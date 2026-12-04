using System.Text;
using System.Text.Json;

namespace VoiceAgent.Desktop;

/// <summary>Local stdio server for the appearance profile of this Trayvora installation.</summary>
internal static class AppearanceMcp
{
    internal const string Argument = "--appearance-mcp";
    internal const string SettingsArgument = "--settings-dir";
    private const string Get = "get_appearance", Set = "set_appearance";
    private const int MaxLine = OpenAiAudioMcp.MaxEncodedBytes + 65_536;
    private static readonly JsonSerializerOptions Output = new(JsonSerializerDefaults.Web);

    internal static string Configuration(string executable, string directory)
    {
        static string Toml(string value) => "\"" + value.Replace("\\", "\\\\", StringComparison.Ordinal)
            .Replace("\"", "\\\"", StringComparison.Ordinal) + "\"";
        return $"""
            [mcp_servers.trayvora_appearance]
            command = {Toml(executable)}
            args = ["{Argument}", "{SettingsArgument}", {Toml(directory)}]
            enabled = true
            enabled_tools = ["{Get}", "{Set}", "{OpenAiAudioMcp.Transcribe}", "{OpenAiAudioMcp.Speak}"]
            """;
    }

    internal static void Run(string directory, TextReader input, TextWriter output, HttpClient? audioClient = null)
    {
        string? version = null;
        var audio = new AudioRequests(directory, output, audioClient);
        var buffer = new StringBuilder();
        while (true)
        {
            var ch = input.Read();
            if (ch < 0) break;
            if (ch != '\n')
            {
                if (buffer.Length == MaxLine) break;
                buffer.Append((char)ch);
                continue;
            }
            if (buffer.Length == 0) continue;
            var request = buffer.ToString();
            buffer.Clear();
            var response = Handle(directory, request, ref version, audio);
            if (response is not null) audio.Write(response);
        }
        audio.Drain();
    }

    private static object? Handle(string directory, string request, ref string? version, AudioRequests audio)
    {
        JsonElement? id = null;
        try
        {
            using var doc = JsonDocument.Parse(request);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object || !root.TryGetProperty("method", out var method) ||
                method.ValueKind != JsonValueKind.String || !root.TryGetProperty("jsonrpc", out var protocol) || protocol.ValueKind != JsonValueKind.String ||
                protocol.GetString() != "2.0") return Error(null, -32600, "Invalid request.");
            root.TryGetProperty("params", out var args);
            if (!root.TryGetProperty("id", out var requestId))
            {
                if (method.GetString() == "notifications/cancelled") audio.Cancel(args);
                return null;
            }
            if (requestId.ValueKind is not (JsonValueKind.String or JsonValueKind.Number)) return Error(null, -32600, "Invalid request ID.");
            id = requestId.Clone();
            object result;
            switch (method.GetString())
            {
                case "initialize":
                    var requested = String(args, "protocolVersion");
                    version = requested is "2024-11-05" or "2025-03-26" or "2025-06-18" or "2025-11-25" ? requested : "2025-11-25";
                    result = new
                    {
                        protocolVersion = version, capabilities = new { tools = new { } },
                        serverInfo = new { name = "trayvora_appearance", version = "1.0.0" },
                        instructions = "Appearance changes require Allow appearance changes. Audio tools use the existing OpenAI recognition and playback settings.",
                    };
                    break;
                case "ping":
                    result = new { };
                    break;
                case "tools/list" when version is not null:
                    result = Tools();
                    break;
                case "tools/call" when version is not null:
                    var tool = String(args, "name");
                    if (tool is OpenAiAudioMcp.Transcribe or OpenAiAudioMcp.Speak)
                    {
                        if (!args.TryGetProperty("arguments", out var arguments)) result = ToolError("Provide audio arguments.");
                        else if (audio.TryStart(id.Value, tool, arguments)) return null;
                        else result = ToolError("Too many pending audio requests or the request ID is already active.");
                    }
                    else result = CallAppearance(directory, tool, args);
                    break;
                default:
                    return Error(id, -32601, "Method not found.");
            }
            return Success(id.Value, result);
        }
        catch (JsonException) { return Error(id, -32700, "Invalid JSON."); }
    }

    private static object Success(JsonElement id, object result) => new { jsonrpc = "2.0", id, result };

    private static object Error(JsonElement? id, int code, string message) =>
        new { jsonrpc = "2.0", id, error = new { code, message } };

    private static string? String(JsonElement element, string key) => element.ValueKind == JsonValueKind.Object &&
        element.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.String ? value.GetString() : null;

    private static object Tools() => new
    {
        tools = new object[]
        {
            new
            {
                name = Get, description = "Read both Trayvora themes, effective defaults, active mode and whether changes are allowed.",
                inputSchema = (object)new { type = "object", properties = new { }, additionalProperties = false },
                annotations = new { readOnlyHint = true, destructiveHint = false, idempotentHint = true, openWorldHint = false },
            },
            new
            {
                name = Set, description = "Patch one theme. Use the area IDs from get_appearance to edit font, size, or text color independently for each part of Trayvora. Null restores the default for that field.",
                inputSchema = (object)new
                {
                    type = "object", required = new[] { "theme" }, additionalProperties = false,
                    properties = new
                    {
                        theme = new { type = "string", @enum = new[] { "dark", "light" } }, activate = new { type = "boolean" },
                        colors = new { type = "object", description = "Map of palette keys to #RRGGBB or null.",
                            propertyNames = new { @enum = AppearanceProfile.ColorRoles.Keys },
                            additionalProperties = new { type = new[] { "string", "null" }, pattern = "^#[0-9A-Fa-f]{6}$" } },
                        typography = new { type = "object", description = "Per-area font, size and text color. Use agent-replies for answers, user-messages for sent messages, composer for drafts, sidebar for session navigation and buttons for actions.",
                            propertyNames = new { @enum = AppearanceProfile.Roles.Select(role => role.Id) },
                            additionalProperties = new { type = "object", additionalProperties = false, properties = new
                                {
                                    font = new { type = new[] { "string", "null" }, maxLength = 100 },
                                    size = new { type = new[] { "number", "null" }, minimum = Appearance.MinSize, maximum = Appearance.MaxSize },
                                    color = new { type = new[] { "string", "null" }, pattern = "^#[0-9A-Fa-f]{6}$" },
                                } } },
                    },
                },
                annotations = new { readOnlyHint = false, destructiveHint = false, idempotentHint = true, openWorldHint = false },
            },
        }.Concat(OpenAiAudioMcp.Tools()).ToArray(),
    };

    private static object CallAppearance(string directory, string? tool, JsonElement parameters)
    {
        try
        {
            if (tool == Get) return Result(Describe(directory));
            if (tool != Set) throw new ArgumentException("Unknown tool.");
            if (!parameters.TryGetProperty("arguments", out var patch)) throw new ArgumentException("Provide appearance settings.");
            _ = AppearanceProfile.Update(directory, current => Patch(current, patch), agent: true);
            return Result(Describe(directory));
        }
        catch (Exception error) when (IsToolError(error)) { return ToolError(error.Message); }
    }

    private static bool IsToolError(Exception error) =>
        error is ArgumentException or InvalidOperationException or IOException or UnauthorizedAccessException or JsonException or InvalidDataException;

    private static object ToolError(string text) => new { isError = true, content = new[] { new { type = "text", text } } };

    private sealed class AudioRequests(string directory, TextWriter output, HttpClient? client)
    {
        private const int MaxPending = 4;
        private readonly object _gate = new();
        private readonly Dictionary<(JsonValueKind Kind, string Value), PendingAudio> _pending = new();

        private sealed class PendingAudio
        {
            public CancellationTokenSource Stop { get; } = new();
            public Task Completion { get; set; } = Task.CompletedTask;
            public Task Cancellation { get; set; } = Task.CompletedTask;
        }

        private static (JsonValueKind Kind, string Value) Key(JsonElement id) =>
            (id.ValueKind, id.ValueKind == JsonValueKind.String ? id.GetString()! : id.GetRawText());

        public bool TryStart(JsonElement id, string tool, JsonElement arguments)
        {
            var key = Key(id);
            lock (_gate)
            {
                if (_pending.Count >= MaxPending || _pending.ContainsKey(key)) return false;
                var request = new PendingAudio();
                var args = arguments.Clone();
                _pending.Add(key, request);
                // File loading and HTTP must leave the stdin reader free to receive notifications.
                request.Completion = Task.Run(() => RunAsync(id, key, tool, args, request));
                return true;
            }
        }

        public void Cancel(JsonElement args)
        {
            if (args.ValueKind != JsonValueKind.Object || !args.TryGetProperty("requestId", out var id) ||
                id.ValueKind is not (JsonValueKind.String or JsonValueKind.Number)) return;
            lock (_gate)
                if (_pending.TryGetValue(Key(id), out var request) && !request.Stop.IsCancellationRequested)
                    request.Cancellation = request.Stop.CancelAsync();
        }

        private async Task RunAsync(JsonElement id, (JsonValueKind Kind, string Value) key, string tool, JsonElement args, PendingAudio request)
        {
            try
            {
                var result = await CallAudioAsync(tool, args, request.Stop.Token);
                request.Stop.Token.ThrowIfCancellationRequested();
                var response = JsonSerializer.Serialize(Success(id, result), Output);
                lock (_gate)
                    if (!request.Stop.IsCancellationRequested) WriteLine(response);
            }
            catch (OperationCanceledException) when (request.Stop.IsCancellationRequested) { }
            catch (IOException) { /* The client closed stdout before reading the reply. */ }
            finally
            {
                Task cancellation;
                lock (_gate)
                {
                    _pending.Remove(key);
                    cancellation = request.Cancellation;
                }
                try { await cancellation; }
                finally { request.Stop.Dispose(); }
            }
        }

        private async Task<object> CallAudioAsync(string tool, JsonElement args, CancellationToken cancellationToken)
        {
            try { return await OpenAiAudioMcp.CallAsync(directory, tool, args, client, cancellationToken); }
            catch (Exception error) when (error is FormatException or System.Security.Cryptography.CryptographicException)
            { return ToolError("Invalid audio encoding or unreadable saved API key."); }
            catch (HttpRequestException) { return ToolError("Could not connect to OpenAI Audio."); }
            catch (Exception error) when (IsToolError(error)) { return ToolError(error.Message); }
        }

        public void Write(object response)
        {
            var line = JsonSerializer.Serialize(response, Output);
            lock (_gate) WriteLine(line);
        }

        private void WriteLine(string line)
        {
            output.WriteLine(line);
            output.Flush();
        }

        public void Drain()
        {
            Task[] tasks;
            lock (_gate) tasks = _pending.Values.Select(request => request.Completion).ToArray();
            Task.WhenAll(tasks).GetAwaiter().GetResult();
        }
    }

    private static object Result(object data) => new
    {
        structuredContent = data, content = new[] { new { type = "text", text = JsonSerializer.Serialize(data, Output) } },
    };

    private static object Describe(string directory)
    {
        var options = Appearance.Read(AppearanceProfile.PathFor(directory));
        object Theme(bool light) => new
        {
            colors = AppearanceProfile.ColorRoles.Keys.ToDictionary(key => key,
                key => options.Theme(light).Color(key) ?? AppearanceProfile.DefaultColor(key, light)),
            typography = AppearanceProfile.Roles.ToDictionary(role => role.Id, role => options.Look(light, role.Id)),
        };
        return new
        {
            activeTheme = AppearanceProfile.Mode(directory, options), allowChanges = AppearanceProfile.CanWrite(directory),
            typographyAreas = AppearanceProfile.Roles.Select(role => new { id = role.Id, label = role.Label, scope = role.Scope, defaultSize = role.Size, legacy = !role.ShowInSettings }),
            dark = Theme(false), light = Theme(true),
        };
    }

    internal static AppearanceOptions Patch(AppearanceOptions current, JsonElement patch)
    {
        var mode = String(patch, "theme");
        if (mode is not ("dark" or "light")) throw new ArgumentException("Theme must be 'dark' or 'light'.");
        var light = mode == "light";
        var theme = current.Theme(light);
        var typography = new Dictionary<string, TextLook>(theme.Text ?? [], StringComparer.Ordinal);
        var activate = false;
        foreach (var property in patch.EnumerateObject())
        {
            switch (property.Name)
            {
                case "theme":
                    break;
                case "activate" when property.Value.ValueKind is JsonValueKind.True or JsonValueKind.False:
                    activate = property.Value.GetBoolean();
                    break;
                case "colors" when property.Value.ValueKind == JsonValueKind.Object:
                    foreach (var entry in property.Value.EnumerateObject())
                    {
                        if (!AppearanceProfile.ColorRoles.ContainsKey(entry.Name)) throw new ArgumentException("Unknown palette key. Read get_appearance.");
                        theme = theme.WithColor(entry.Name, entry.Value.ValueKind == JsonValueKind.Null ? null : Color(entry.Value));
                    }
                    break;
                case "typography" when property.Value.ValueKind == JsonValueKind.Object:
                    // Apply shared defaults before patches to areas that may inherit from them.
                    foreach (var entry in property.Value.EnumerateObject().OrderBy(entry => entry.Name is "chat" or "input" or "chat-details" ? 0 : 1))
                    {
                        if (!AppearanceProfile.Roles.Any(role => role.Id == entry.Name) || entry.Value.ValueKind != JsonValueKind.Object)
                            throw new ArgumentException("Unknown typography group or invalid value. Read get_appearance.");
                        var look = current.WithTheme(light, theme with { Text = typography }).Look(light, entry.Name);
                        foreach (var field in entry.Value.EnumerateObject())
                        {
                            var reset = field.Value.ValueKind == JsonValueKind.Null;
                            look = field.Name switch
                            {
                                "font" when reset => look with { Font = null },
                                "font" when field.Value.ValueKind == JsonValueKind.String && Appearance.ValidFont(field.Value.GetString()) =>
                                    look with { Font = field.Value.GetString() },
                                "size" when reset => look with { Size = null },
                                "size" when field.Value.ValueKind == JsonValueKind.Number && field.Value.TryGetDouble(out var size) &&
                                    size is >= Appearance.MinSize and <= Appearance.MaxSize => look with { Size = size },
                                "color" => look with { Color = reset ? null : Color(field.Value) },
                                _ => throw new ArgumentException("Use a local font name, a size from 10 to 28, or a color in #RRGGBB format."),
                            };
                        }
                        if (entry.Value.EnumerateObject().Any()) typography[entry.Name] = look;
                    }
                    break;
                default:
                    throw new ArgumentException("Invalid appearance property.");
            }
        }
        var result = current.WithTheme(light, theme with { Text = typography });
        return activate ? result with { ActiveTheme = mode } : result;
    }

    private static string Color(JsonElement element)
    {
        if (element.ValueKind != JsonValueKind.String || Appearance.ParseColor(element.GetString()) is null)
            throw new ArgumentException("Use a color in #RRGGBB format.");
        return element.GetString()!;
    }
}
