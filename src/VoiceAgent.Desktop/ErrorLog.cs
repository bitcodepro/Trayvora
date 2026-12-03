using System.Text.Json;

namespace VoiceAgent.Desktop;

/// <summary>One recorded failure: when, where in the app, what it concerned (chat, session) and the exception.</summary>
internal sealed record ErrorEntry(DateTimeOffset Time, string Where, string? Context, string Type, string Message, string Details);

/// <summary>
/// Errors that happen anywhere in Trayvora, kept for 7 days in settings\logs\errors.jsonl and shown on the Error log
/// page. Only the place, the chat or session name and the exception are stored, never message text or keys.
/// </summary>
internal static class ErrorLog
{
    public static readonly TimeSpan KeepFor = TimeSpan.FromDays(7);
    private const long MaxBytes = 8L * 1024 * 1024;
    private const int MaxDetails = 16_000;
    private static readonly Lock Gate = new();
    private static string? _folder;
    private static DateTimeOffset _pruned = DateTimeOffset.MinValue;

    /// <summary>Raised (on any thread) after an error is written or the log is cleared.</summary>
    public static event Action? Changed;

    /// <summary>Uses another settings folder (tests); null returns to the default.</summary>
    internal static void UseFolder(string? folder)
    {
        _folder = folder;
        _pruned = DateTimeOffset.MinValue;
    }

    public static string File => Path.Combine(
        _folder ?? Environment.GetEnvironmentVariable("VOICEAGENT_SETTINGS_DIR") ?? Path.Combine(AppContext.BaseDirectory, "settings"),
        "logs", "errors.jsonl");

    internal static string Redact(string text)
    {
        text = System.Text.RegularExpressions.Regex.Replace(text, @"(?i)\b(?:sk|ghp|github_pat)[-_][A-Za-z0-9_-]{8,}", "[redacted]");
        return System.Text.RegularExpressions.Regex.Replace(text, @"(?i)(authorization\s*[:=]\s*(?:bearer|basic)\s+)\S+", "$1[redacted]");
    }

    public static void Write(Exception error, string? where = null, string? context = null)
    {
        if (error is OperationCanceledException) return;
        try
        {
            var details = Redact(error.ToString());
            if (details.Length > MaxDetails) details = details[..MaxDetails] + "\n…";
            var entry = new ErrorEntry(DateTimeOffset.Now, where ?? Origin(error), context is null ? null : Redact(context), error.GetType().Name,
                Redact(Innermost(error).Message), details);
            Append(entry);
        }
        catch (Exception) { }
    }

    /// <summary>Records a failure without serializing its message, inner errors, or stack trace.</summary>
    internal static void WriteCode(Exception error, string where, string stage)
    {
        try
        {
            Append(new ErrorEntry(DateTimeOffset.Now, where, stage, error.GetType().Name,
                $"HRESULT 0x{error.HResult:X8}", ""));
        }
        catch (Exception) { }
    }

    private static void Append(ErrorEntry entry)
    {
        lock (Gate)
        {
            var file = File;
            Directory.CreateDirectory(Path.GetDirectoryName(file)!);
            if (System.IO.File.Exists(file) && new FileInfo(file).Length > MaxBytes) Rewrite(file, Read(file).Take(200));
            // Old entries go even if the Error log page is never opened (checked at most once an hour).
            if (DateTimeOffset.Now - _pruned > TimeSpan.FromHours(1)) PruneLocked(file);
            System.IO.File.AppendAllText(file, JsonSerializer.Serialize(entry) + "\n");
        }
        Changed?.Invoke();
    }

    /// <summary>Entries from the last 7 days, newest first; older ones are removed from the file.</summary>
    public static IReadOnlyList<ErrorEntry> Entries()
    {
        try
        {
            lock (Gate) return PruneLocked(File);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { return []; }
    }

    /// <summary>Removes entries older than 7 days (called when Trayvora starts and while it writes errors).</summary>
    public static void Prune() => Entries();

    private static List<ErrorEntry> PruneLocked(string file)
    {
        _pruned = DateTimeOffset.Now;
        if (!System.IO.File.Exists(file)) return [];
        var all = Read(file);
        var kept = all.Where(entry => DateTimeOffset.Now - entry.Time <= KeepFor).ToList();
        if (kept.Count != all.Count) Rewrite(file, kept);
        return kept;
    }

    public static void Clear()
    {
        try { lock (Gate) System.IO.File.Delete(File); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
        Changed?.Invoke();
    }

    /// <summary>The entry as plain text, for copying into a bug report.</summary>
    public static string Format(ErrorEntry entry) =>
        $"{entry.Time:yyyy-MM-dd HH:mm:ss zzz} · {entry.Where}" + (entry.Context is { Length: > 0 } c ? $" · {c}" : "") +
        $"\n{entry.Type}: {entry.Message}\n\n{entry.Details}";

    private static List<ErrorEntry> Read(string file)
    {
        var entries = new List<ErrorEntry>();
        foreach (var line in System.IO.File.ReadLines(file))
        {
            if (line.Length == 0) continue;
            try { if (JsonSerializer.Deserialize<ErrorEntry>(line) is { } entry) entries.Add(entry); }
            catch (JsonException) { } // a damaged line is skipped, the rest stays readable
        }
        entries.Reverse();
        return entries;
    }

    private static void Rewrite(string file, IEnumerable<ErrorEntry> newestFirst)
    {
        var lines = newestFirst.Reverse().Select(entry => JsonSerializer.Serialize(entry) + "\n");
        var temp = file + ".tmp";
        System.IO.File.WriteAllText(temp, string.Concat(lines));
        System.IO.File.Move(temp, file, overwrite: true);
    }

    private static Exception Innermost(Exception error)
    {
        // Wrappers that only re-label a failure (for example IOException around a Codex error) keep the useful text inside.
        while (error.InnerException is { } inner && (error is AggregateException || error.Message == inner.Message)) error = inner;
        return error;
    }

    private static string Origin(Exception error) =>
        error.TargetSite?.DeclaringType is { } type ? $"{type.Name}.{error.TargetSite.Name}" : "Trayvora";
}
