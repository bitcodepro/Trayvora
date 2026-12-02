using System.Security.Cryptography;
using System.Text;

namespace VoiceAgent.Desktop;

internal sealed record BriefReceipt(int Version, Guid? Thread, string? Profile);
internal sealed record DecisionRoute(Guid Thread, bool Desktop, string? Profile, Guid? PendingChat = null, string? Workspace = null);
internal sealed record DecisionAudience(DeliveryRecipients Recipients, DecisionRoute? Codex, DecisionRoute? Claude)
{
    internal DecisionRoute? Route(DiscussionMember agent) => agent == DiscussionMember.Codex ? Codex : Claude;
}

internal sealed record DecisionRequest(Guid Id, string Question, string[] Options,
    DeliveryRecipients Recipients = DeliveryRecipients.None, DecisionAudience? Audience = null)
{
    internal const string Instructions = "Exception to the routing above: if work needs a decision from the user, stop and reply to Boss with the first line 'Decision needed: <question>', followed by two to five lines 'Option: <choice and reason>'.";
    internal static DecisionRequest? Parse(string text, DeliveryRecipients recipients = DeliveryRecipients.None, DecisionAudience? audience = null)
    {
        var lines = text.ReplaceLineEndings("\n").Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        const string header = "Decision needed:";
        const string option = "Option:";
        if (lines.Length is < 3 or > 6 || !lines[0].StartsWith(header, StringComparison.OrdinalIgnoreCase)) return null;
        var question = lines[0][header.Length..].Trim();
        if (question.Length is 0 or > 1000 || lines.Skip(1).Any(line => !line.StartsWith(option, StringComparison.OrdinalIgnoreCase))) return null;
        var choices = lines.Skip(1).Select(line => line[option.Length..].Trim()).ToArray();
        return choices.Any(choice => choice.Length is 0 or > 500) || choices.Distinct(StringComparer.OrdinalIgnoreCase).Count() != choices.Length
            ? null : new(Guid.NewGuid(), question, choices, audience?.Recipients ?? recipients, audience);
    }
}

internal sealed record DiffComment(string Path, string Workspace, string Revision, string Side, int FirstLine, int LastLine, string Excerpt,
    [property: System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    bool Truncated = false)
{
    internal static string Fingerprint(FileDiff diff) =>
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(diff.Base + "\n" + diff.Unified)));
    internal string Label => $"{System.IO.Path.GetFileName(Path)} · {Side} {FirstLine}–{LastLine} · {Revision[..Math.Min(10, Revision.Length)]}{(Truncated ? " · excerpt truncated" : "")}";
    internal string Quote => $"Review {Path} ({Label}):\n\n{Excerpt}\n\n";

    internal static DiffComment Capture(string path, string workspace, FileDiff diff, string side, string shown, int start, int end)
    {
        var begin = Math.Clamp(Math.Min(start, end), 0, shown.Length);
        var finish = Math.Clamp(Math.Max(start, end), begin, shown.Length);
        if (begin == finish) { begin = 0; finish = shown.Length; }
        var first = 1 + shown.AsSpan(0, begin).Count('\n');
        var length = Math.Min(finish - begin, FilePreview.MaxQuoteCharacters);
        var excerpt = shown.Substring(begin, length);
        var last = first + (excerpt.EndsWith('\n') ? excerpt.AsSpan(0, excerpt.Length - 1) : excerpt.AsSpan()).Count('\n');
        return new(path, workspace, Fingerprint(diff), side, first, last, excerpt, length < finish - begin);
    }
}
