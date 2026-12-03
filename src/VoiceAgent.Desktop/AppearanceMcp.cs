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
        var buffer = new StringBuilder();
        while (true)
        {
            var ch = input.Read();
            if (ch < 0) return;
            if (ch != '\n')
            {
                if (buffer.Length == MaxLine) return;
                buffer.Append((char)ch);
                continue;
            }
            if (buffer.Length == 0) continue;
            var request = buffer.ToString();
            buffer.Clear();
            var response = Handle(directory, request, ref version, audioClient);
            if (response is null) continue;
            output.WriteLine(JsonSerializer.Serialize(response, Output));
            output.Flush();
        }
    }

    private static object? Handle(string directory, string request, ref string? version, HttpClient? audioClient)
    {
        JsonElement? id = null;
        try
        {
            using var doc = JsonDocument.Parse(request);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object || !root.TryGetProperty("method", out var method) ||
                method.ValueKind != JsonValueKind.String || !root.TryGetProperty("jsonrpc", out var protocol) || protocol.ValueKind != JsonValueKind.String ||
                protocol.GetString() != "2.0") return Error(null, -32600, "Invalid request.");
            if (!root.TryGetProperty("id", out var requestId)) return null;
            if (requestId.ValueKind is not (JsonValueKind.String or JsonValueKind.Number)) return Error(null, -32600, "Invalid request ID.");
            id = requestId.Clone();
            root.TryGetProperty("params", out var args);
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
                    result = Call(directory, args, audioClient);
                    break;
                default:
                    return Error(id, -32601, "Method not found.");
            }
            return new { jsonrpc = "2.0", id, result };
        }
        catch (JsonException) { return Error(id, -32700, "Invalid JSON."); }
    }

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
                name = Set, description = "Patch one theme. Supply palette keys from get_appearance, typography groups, or activate=true. Null for a color or a typography field restores its default.",
                inputSchema = (object)new
                {
                    type = "object", required = new[] { "theme" }, additionalProperties = false,
                    properties = new
                    {
                        theme = new { type = "string", @enum = new[] { "dark", "light" } }, activate = new { type = "boolean" },
                        colors = new { type = "object", description = "Map of palette keys to #RRGGBB or null.",
                            propertyNames = new { @enum = AppearanceProfile.ColorRoles.Keys },
                            additionalProperties = new { type = new[] { "string", "null" }, pattern = "^#[0-9A-Fa-f]{6}$" } },
                        typography = new { type = "object", propertyNames = new { @enum = AppearanceProfile.Roles.Select(role => role.Id) },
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

    private static object Call(string directory, JsonElement parameters, HttpClient? audioClient)
    {
        try
        {
            var tool = String(parameters, "name");
            if (tool == Get) return Result(Describe(directory));
            if (tool is OpenAiAudioMcp.Transcribe or OpenAiAudioMcp.Speak)
            {
                if (!parameters.TryGetProperty("arguments", out var audioArgs)) throw new ArgumentException("Provide audio arguments.");
                return Task.Run(() => OpenAiAudioMcp.CallAsync(directory, tool, audioArgs, audioClient)).GetAwaiter().GetResult();
            }
            if (tool != Set) throw new ArgumentException("Unknown tool.");
            if (!parameters.TryGetProperty("arguments", out var patch)) throw new ArgumentException("Provide appearance settings.");
            _ = AppearanceProfile.Update(directory, current => Patch(current, patch), agent: true);
            return Result(Describe(directory));
        }
        catch (Exception error) when (error is FormatException or System.Security.Cryptography.CryptographicException)
        {
            return new { isError = true, content = new[] { new { type = "text", text = "Invalid audio encoding or unreadable saved API key." } } };
        }
        catch (HttpRequestException)
        {
            return new { isError = true, content = new[] { new { type = "text", text = "Could not connect to OpenAI Audio." } } };
        }
        catch (Exception error) when (error is ArgumentException or InvalidOperationException or IOException or UnauthorizedAccessException or JsonException or InvalidDataException)
        {
            return new { isError = true, content = new[] { new { type = "text", text = error.Message } } };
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
            typographyAreas = AppearanceProfile.Roles.Select(role => new { id = role.Id, label = role.Label, defaultSize = role.Size }),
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
                    foreach (var entry in property.Value.EnumerateObject())
                    {
                        if (!AppearanceProfile.Roles.Any(role => role.Id == entry.Name) || entry.Value.ValueKind != JsonValueKind.Object)
                            throw new ArgumentException("Unknown typography group or invalid value. Read get_appearance.");
                        var look = current.Look(light, entry.Name);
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
                        typography[entry.Name] = look;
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
