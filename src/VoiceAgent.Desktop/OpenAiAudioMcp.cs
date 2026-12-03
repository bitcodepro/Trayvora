using System.Net.Http;
using System.Text.Json;
using VoiceAgent.Speech;

namespace VoiceAgent.Desktop;

internal static class OpenAiAudioMcp
{
    internal const string Transcribe = "transcribe_audio", Speak = "synthesize_speech";
    internal const int MaxBytes = 25_000_000;
    internal const int MaxEncodedBytes = (MaxBytes + 2) / 3 * 4;
    private static readonly string[] Formats = ["wav", "mp3", "flac", "mp4", "mpeg", "mpga", "m4a", "ogg", "webm"];
    private static readonly string[] SpeechFormats = ["mp3", "wav"];

    internal static object[] Tools() =>
    [
        new
        {
            name = Transcribe,
            description = "Transcribe a user-provided audio file via the OpenAI recognition settings. Provide a local path or base64 audio and its format. Returns text.",
            inputSchema = new
            {
                type = "object",
                additionalProperties = false,
                properties = new
                {
                    path = new { type = "string", description = "Absolute path to the user's local audio file (up to 25 MB)." },
                    audioBase64 = new { type = "string", maxLength = MaxEncodedBytes },
                    format = new { type = "string", @enum = Formats },
                    language = new { type = "string", pattern = "^[a-z]{2}$", description = "Optional two-letter language. Omit to detect automatically." },
                },
                oneOf = new[] { new { required = new[] { "path" } }, new { required = new[] { "audioBase64", "format" } } },
            },
            annotations = new { readOnlyHint = false, destructiveHint = false, idempotentHint = false, openWorldHint = true },
        },
        new
        {
            name = Speak,
            description = "Generate audio with the configured OpenAI voice and speed. Returns MCP audio content as MP3 or WAV.",
            inputSchema = new
            {
                type = "object",
                additionalProperties = false,
                properties = new
                {
                    text = new { type = "string", maxLength = OpenAiSpeechOutput.MaxInputLength },
                    format = new { type = "string", @enum = SpeechFormats, @default = "mp3" },
                },
                required = new[] { "text" },
            },
            annotations = new { readOnlyHint = false, destructiveHint = false, idempotentHint = false, openWorldHint = true },
        },
    ];

    internal static async Task<object> CallAsync(string directory, string tool, JsonElement args, HttpClient? client, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (!OperatingSystem.IsWindows()) throw new InvalidOperationException("OpenAI audio settings require Windows.");
        var speech = new SpeechSettings(directory, Path.Combine(directory, "..", "models")).Current;
        if (tool == Transcribe)
        {
            if (!speech.Cloud || speech.ProtectedKey is null)
                throw new InvalidOperationException("Choose OpenAI in Speech recognition and save an OpenAI API key in Settings.");
            var language = OptionalString(args, "language");
            if (language is not null && (language.Length != 2 || !language.All(char.IsAsciiLetterLower)))
                throw new ArgumentException("Use a two-letter language code or omit language.");
            using var audio = OpenAudio(args, out var format);
            var recognizer = new OpenAiTranscriber(SpeechSettings.CloudModels[speech.Remote], SpeechSettings.UnprotectKey(speech.ProtectedKey), client);
            var text = await recognizer.TranscribeFileAsync(audio, $"recording.{format}", Mime(format), language, cancellationToken);
            return new { structuredContent = new { text }, content = new[] { new { type = "text", text } } };
        }

        var playback = SettingsFile.Read<PlaybackOptions>(Path.Combine(directory, "playback.json")) ?? new();
        if (!playback.Cloud || playback.ResolveKey(speech.ProtectedKey) is not { } key)
            throw new InvalidOperationException("Choose OpenAI voice in Playback and configure its OpenAI API key in Settings.");
        var input = OptionalString(args, "text") ?? "";
        var outputFormat = OptionalString(args, "format") ?? "mp3";
        using var rendered = await new OpenAiSpeechOutput(SpeechSettings.UnprotectKey(key), client)
            .GenerateAsync(input, playback.OpenAiVoice, playback.OpenAiSpeed, cancellationToken, outputFormat);
        var audioData = new byte[checked((int)rendered.Length)];
        await rendered.ReadExactlyAsync(audioData, cancellationToken);
        var mimeType = Mime(outputFormat);
        var data = Convert.ToBase64String(audioData);
        return new
        {
            structuredContent = new { format = outputFormat, mimeType },
            content = new[] { new { type = "audio", data, mimeType } },
        };
    }

    private static Stream OpenAudio(JsonElement args, out string format)
    {
        var path = OptionalString(args, "path");
        var encoded = OptionalString(args, "audioBase64");
        format = OptionalString(args, "format") ?? "";
        if (encoded is not null && path is null && Formats.Contains(format, StringComparer.Ordinal))
        {
            if (encoded.Length is > 0 and <= MaxEncodedBytes)
            {
                var bytes = Convert.FromBase64String(encoded);
                if (bytes.Length is > 0 and <= MaxBytes) return new MemoryStream(bytes, writable: false);
            }
            throw new ArgumentException("Supply audio of at most 25 MB.");
        }
        if (path is null || encoded is not null || format.Length != 0 || !Path.IsPathFullyQualified(path) || path.StartsWith(@"\\", StringComparison.Ordinal))
            throw new ArgumentException("Provide an absolute local audio path, or base64 audio with its format.");

        path = Path.GetFullPath(path);
        format = Path.GetExtension(path).TrimStart('.').ToLowerInvariant();
        var parent = Path.GetDirectoryName(path);
        if (!Formats.Contains(format, StringComparer.Ordinal) || parent is null ||
            !ComposerAttachments.Inside(path, parent + Path.DirectorySeparatorChar))
            throw new ArgumentException("Select a supported local audio file without links or junctions.");

        var file = File.Open(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (file.Length is > 0 and <= MaxBytes) return file;
        file.Dispose();
        throw new ArgumentException("Supply audio of at most 25 MB.");
    }

    private static string Mime(string format) => format switch
    {
        "mp3" or "mpeg" or "mpga" => "audio/mpeg",
        "m4a" or "mp4" => "audio/mp4",
        _ => "audio/" + format,
    };

    private static string? OptionalString(JsonElement args, string name)
    {
        if (args.ValueKind != JsonValueKind.Object) throw new ArgumentException("Provide an arguments object.");
        if (!args.TryGetProperty(name, out var value)) return null;
        if (value.ValueKind != JsonValueKind.String) throw new ArgumentException($"'{name}' must be a string.");
        return value.GetString();
    }
}
