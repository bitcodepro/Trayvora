using System.Diagnostics;
using System.Text;
using System.Text.Json;

namespace VoiceAgent.Codex;

/// <summary>A display event. Optional diagnostics stay in memory and are excluded from serialization.</summary>
public sealed record CodexActivity(string Id, string Label, string? Status = null,
    [property: System.Text.Json.Serialization.JsonIgnore] string? FileReference = null,
    [property: System.Text.Json.Serialization.JsonIgnore] string? Command = null,
    [property: System.Text.Json.Serialization.JsonIgnore] string? Failure = null,
    [property: System.Text.Json.Serialization.JsonIgnore] bool IsReasoningSummary = false)
{
    public const int MaxSummaryCharacters = 16_000;
}

internal sealed class CodexTurnEvents(IProgress<string>? deltas, IProgress<string>? answer, IProgress<CodexActivity>? activity)
{
    private sealed class Message
    {
        public string? Phase { get; set; }
        public StringBuilder Text { get; } = new();
        public int Reported { get; set; }
    }

    private const int MaxText = 4_000_000;
    private readonly Dictionary<string, Message> _messages = [];
    private readonly Dictionary<string, StringBuilder> _updates = [];
    private readonly Dictionary<string, StringBuilder> _commandOutput = [];
    private int _length;
    private long _publishedAt;
    private bool _answerDirty;

    public string Answer => string.Join("\n\n", _messages.Values.Where(item => item.Phase == "final_answer").Select(item => item.Text.ToString()));
    private Message Find(string id) => _messages.TryGetValue(id, out var message) ? message : _messages[id] = new();

    public bool Observe(string method, JsonElement data)
    {
        switch (method)
        {
            case "item/agentMessage/delta":
                var id = String(data, "itemId") ?? "legacy";
                var part = Find(id);
                if (id == "legacy") part.Phase = "final_answer";
                if (String(data, "phase") is { } phase) part.Phase = phase;
                var delta = String(data, "delta") ?? "";
                if (delta.Length > MaxText - _length) return false;
                _length += delta.Length;
                part.Text.Append(delta);
                UpdateMessage(id, part);
                break;
            case "item/started":
            case "item/completed":
                if (data.TryGetProperty("item", out var item))
                    UpdateItem(item, method == "item/completed");
                break;
            case "item/commandExecution/outputDelta":
                if (String(data, "itemId") is { } commandId && String(data, "delta") is { } output)
                    BufferCommandOutput(commandId, output);
                break;
            case "item/plan/delta":
            case "item/reasoning/summaryTextDelta":
                var kind = method == "item/plan/delta" ? "Plan" : "Summary";
                var key = kind + ":" + (String(data, "itemId") ?? "") + ":" + (data.TryGetProperty("summaryIndex", out var index) ? index.ToString() : "");
                if (!_updates.TryGetValue(key, out var update))
                {
                    if (_updates.Count >= 128) break;
                    _updates[key] = update = new();
                }
                var text = String(data, "delta") ?? "";
                var isSummary = kind == "Summary";
                var limit = isSummary ? CodexActivity.MaxSummaryCharacters + 1 : 1800;
                update.Append(text.AsSpan(0, Math.Min(text.Length, Math.Max(0, limit - update.Length))));
                activity?.Report(new(key, isSummary ? update.ToString() : $"Plan · {update}", IsReasoningSummary: isSummary));
                break;
            case "turn/plan/updated":
                if (String(data, "explanation") is { Length: > 0 } explanation)
                    activity?.Report(new("plan:explanation", "Plan update · " + explanation[..Math.Min(1200, explanation.Length)]));
                if (data.TryGetProperty("plan", out var plan) && plan.ValueKind == JsonValueKind.Array)
                    foreach (var (step, position) in plan.EnumerateArray().Take(30).Select((step, position) => (step, position)))
                        if (String(step, "step") is { } task)
                            activity?.Report(new($"plan:{position}", $"Plan · {task}", String(step, "status") == "inProgress" ? "running" : String(step, "status")));
                break;
        }
        return true;
    }

    public void UpdateItem(JsonElement item, bool completed)
    {
        if (String(item, "id") is not { } id) return;
        var type = String(item, "type");
        if (type == "agentMessage")
        {
            var part = Find(id);
            part.Phase = String(item, "phase") ?? part.Phase;
            if (completed)
            {
                part.Phase ??= "final_answer";
                if (String(item, "text") is { } text)
                    part.Text.Clear().Append(text.AsSpan(0, Math.Min(text.Length, MaxText)));
            }
            UpdateMessage(id, part);
            if (completed) FlushAnswer();
            return;
        }

        var label = type switch
        {
            "commandExecution" => "Command",
            "fileChange" => "File change",
            "webSearch" => "Web search",
            "mcpToolCall" => $"MCP · {Identifier(String(item, "server")) ?? "server"} · {Identifier(String(item, "tool")) ?? "tool"}",
            "dynamicToolCall" => $"Tool · {Identifier(String(item, "tool")) ?? "call"}",
            "collabAgentToolCall" => "Agent tool",
            "imageView" => "Image view",
            "imageGeneration" => "Image generation",
            _ => null
        };
        if (label is not null)
        {
            var status = String(item, "status") switch
            {
                "failed" or "declined" or "interrupted" => String(item, "status"),
                "inProgress" or "running" => "running",
                _ => completed ? "completed" : "running",
            };
            string? fileReference = null;
            string? command = null;
            if (type == "commandExecution")
            {
                command = TurnToolActivities.Command(item);
                if (item.TryGetProperty("exitCode", out var exit) && exit.ValueKind == JsonValueKind.Number && exit.TryGetInt32(out var code))
                {
                    label += $" · exit {code}";
                    if (code != 0 && status == "completed") status = "failed";
                }
            }
            if (type == "fileChange" && item.TryGetProperty("changes", out var changes) && changes.ValueKind == JsonValueKind.Array)
            {
                var paths = changes.EnumerateArray().Take(6).Select(change => String(change, "path"))
                    .OfType<string>().Where(path => path.Length is > 0 and <= 4096 && !path.Any(char.IsControl)).ToList();
                fileReference = paths.FirstOrDefault();
                var names = paths.Select(path => Path.GetFileName(path.Replace('\\', '/')))
                    .Where(name => name.Length is > 0 and <= 120 && !name.Any(char.IsControl));
                var files = string.Join(", ", names);
                if (files.Length > 0) label += " · " + files;
            }
            var failure = status is "failed" or "declined" ? Failure(item, type) : null;
            if (completed && _commandOutput.Remove(id, out var buffered) && status == "failed" && string.IsNullOrWhiteSpace(failure))
                failure = buffered.ToString();
            activity?.Report(new("tool:" + id, label, status, fileReference, command, failure));
        }
        else if (completed && type == "plan" && String(item, "text") is { } plan)
            activity?.Report(new("Plan:" + id + ":", "Plan · " + plan));
        else if (completed && type == "reasoning" && item.TryGetProperty("summary", out var summary) && summary.ValueKind == JsonValueKind.Array)
            foreach (var (part, index) in summary.EnumerateArray().Take(20).Select((part, index) => (part, index)))
                if (part.ValueKind == JsonValueKind.String)
                    activity?.Report(new($"Summary:{id}:{index}", part.GetString()!, IsReasoningSummary: true));
    }

    private void BufferCommandOutput(string id, string delta)
    {
        if (activity is null || delta.Length == 0) return;
        if (!_commandOutput.TryGetValue(id, out var text))
        {
            if (_commandOutput.Count >= 24) _commandOutput.Remove(_commandOutput.Keys.First());
            _commandOutput[id] = text = new();
        }
        const int limit = 3200;
        var tail = delta.AsSpan(Math.Max(0, delta.Length - limit));
        text.Remove(0, Math.Max(0, text.Length + tail.Length - limit));
        text.Append(tail);
    }

    private static string? Failure(JsonElement item, string? type)
    {
        var failure = item.TryGetProperty("error", out var error)
            ? String(error, "message") ?? (error.ValueKind == JsonValueKind.String ? error.GetString() : null) : null;
        return failure ?? (type == "commandExecution" ? String(item, "aggregatedOutput") : null);
    }

    private void UpdateMessage(string id, Message part)
    {
        if (part.Phase == "commentary")
        {
            if (part.Text.Length > 0)
                activity?.Report(new("commentary:" + id, "Commentary · " + part.Text.ToString(0, Math.Min(part.Text.Length, 1800))));
        }
        else if (part.Phase == "final_answer")
        {
            if (answer is not null)
            {
                _answerDirty = true;
                if (_publishedAt == 0 || Stopwatch.GetElapsedTime(_publishedAt).TotalMilliseconds >= 70) FlushAnswer();
            }
            else if (part.Text.Length > part.Reported)
                deltas?.Report(part.Text.ToString(part.Reported, part.Text.Length - part.Reported));
            part.Reported = part.Text.Length;
        }
    }

    public void FlushAnswer()
    {
        if (!_answerDirty) return;
        _answerDirty = false;
        _publishedAt = Stopwatch.GetTimestamp();
        answer?.Report(Answer);
    }

    internal static string? String(JsonElement item, string name) => item.ValueKind == JsonValueKind.Object
        && item.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.String ? value.GetString() : null;

    private static string? Identifier(string? name) => name is { Length: > 0 and <= 100 }
        && name.All(ch => char.IsAsciiLetterOrDigit(ch) || ch is '_' or '-' or '.') ? name : null;
}
