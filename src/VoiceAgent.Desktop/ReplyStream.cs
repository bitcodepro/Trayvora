using System.Text;

namespace VoiceAgent.Desktop;

internal sealed record AgentTrace(IReadOnlyList<ReplyStream.WorkStep> Entries);

/// <summary>
/// A reply that is still being written. The agent adapters append to it from any thread; the session view reads
/// snapshots on a timer, so a burst of small deltas costs one redraw.
/// </summary>
internal sealed class ReplyStream(CancellationTokenSource? emergency = null)
{
    private readonly object _gate = new();
    private readonly StringBuilder _text = new();
    private readonly TaskCompletionSource _received = new(TaskCreationOptions.RunContinuationsAsynchronously);

    public Task Receipt => _received.Task;
    public CancellationToken Emergency => emergency?.Token ?? CancellationToken.None;
    public void Abort() => emergency?.Cancel();
    public string? StopOutcome { get; set; }
    public bool StopConfirmed { get; set; }
    public Guid? PostId { get; init; }
    public string? AgentProfile { get; init; }
    public DecisionAudience? DecisionAudience { get; set; }
    // Accessed by the composer on the UI thread. Preserve typing order while the turn is starting.
    public Task LastInputIssued { get; set; } = Task.CompletedTask;
    public Guid? DesktopDeliveryId { get; set; }
    public bool DesktopDeliveryFinished { get; set; }
    private Func<string, CancellationToken, Task>? _steer;
    private readonly TaskCompletionSource _inputReady = new(TaskCreationOptions.RunContinuationsAsynchronously);
    public Func<string, CancellationToken, Task>? Steer
    {
        get => Volatile.Read(ref _steer);
        set
        {
            Volatile.Write(ref _steer, value);
            if (value is not null) _inputReady.TrySetResult();
        }
    }

    public async Task<Func<string, CancellationToken, Task>?> WaitForInputAsync(CancellationToken ct)
    {
        await _inputReady.Task.WaitAsync(ct);
        return Steer;
    }

    public void CloseInput()
    {
        Steer = null;
        _inputReady.TrySetResult();
    }
    public Func<Task>? BeforeDispatch { get; set; }

    public void ConfirmReceipt() => _received.TrySetResult();
    private readonly List<string> _notes = [];
    private string? _activity;
    private readonly List<WorkStep> _steps = [];
    internal sealed record WorkStep(int Order, string Label, string? State, DateTimeOffset Started, string? FileReference = null,
        string? Command = null, string? Failure = null, bool IsReasoning = false);
    private readonly Dictionary<string, WorkStep> _entries = [];
    private readonly Dictionary<string, WorkStep> _summaries = [];
    private readonly List<WorkStep> _commentary = [];
    private int _nextStep;
    private int _textOrder;
    private bool _traceDirty = true;
    private AgentTrace? _trace;
    private WorkStep? _latest;

    public const int StepsShown = 8;
    private int _stepCount;
    private int _version;


    /// <summary>Adds text the agent has just produced.</summary>
    public void Append(string? delta) => Append(delta, confirmReceipt: true);

    public void Append(string? delta, bool confirmReceipt)
    {
        if (string.IsNullOrEmpty(delta)) return;
        if (confirmReceipt) ConfirmReceipt();
        lock (_gate)
        {
            if (_text.Length == 0) _textOrder = ++_nextStep;
            _text.Append(delta);
            _activity = null;
            _version++;
        }
    }

    /// <summary>A new message of the same turn begins. Keep public interim text with live activity when requested.</summary>
    public void Restart(bool keepAsCommentary = false)
    {
        lock (_gate)
        {
            if (_text.Length == 0) return;
            if (keepAsCommentary && TraceExcerpt(_text.ToString(), limit: VoiceAgent.Codex.CodexActivity.MaxSummaryCharacters) is { } text)
            {
                if (_commentary.Count >= 32) _commentary.RemoveAt(0);
                _commentary.Add(new(_textOrder, text, null, DateTimeOffset.Now));
                _traceDirty = true;
            }
            _text.Clear();
            _version++;
        }
    }

    /// <summary>The whole reply so far, for sources that report full text rather than deltas.</summary>
    public void Replace(string text)
    {
        if (text.Length > 0) ConfirmReceipt();
        lock (_gate)
        {
            if (_text.Length == text.Length && _text.ToString() == text) return;
            if (_text.Length == 0 && text.Length > 0) _textOrder = ++_nextStep;
            _text.Clear().Append(text);
            if (text.Length > 0) _activity = null;
            _version++;
        }
    }

    /// <summary>Reports on the calling thread (no SynchronizationContext hop), so updates keep their order.</summary>
    public sealed class ActivityReporter(Action<VoiceAgent.Codex.CodexActivity> report) : IProgress<VoiceAgent.Codex.CodexActivity>
    {
        public void Report(VoiceAgent.Codex.CodexActivity value) => report(value);
    }

    public sealed class Reporter(Action<string> report) : IProgress<string>
    {
        public void Report(string value) => report(value);
    }

    /// <summary>What the agent is doing besides writing ("Read · Client.cs"), or null when it is only writing.</summary>
    public void Activity(string? activity) => Activity(activity, record: true);

    public void Activity(string? activity, bool record)
    {
        lock (_gate)
        {
            if (_activity == activity) return;
            _activity = activity;
            if (record && activity is not null) AddStep(activity);
            _version++;
        }
    }

    public void RecordStep(string step)
    {
        lock (_gate)
        {
            AddStep(step);
            _version++;
        }
    }

    public void Observe(VoiceAgent.Codex.CodexActivity entry)
    {
        var label = ErrorLog.Redact(entry.Label);
        if (label.Length > 1800) label = label[..1800] + "…";
        lock (_gate)
        {
            if (entry.IsReasoningSummary)
            {
                var block = _summaries.GetValueOrDefault(entry.Id);
                if (TraceExcerpt(entry.Label, limit: VoiceAgent.Codex.CodexActivity.MaxSummaryCharacters) is not { } summary ||
                    block?.Label == summary) return;
                if (_summaries.Count >= 32 && block is null) _summaries.Remove(_summaries.Keys.First());
                _summaries[entry.Id] = block is null ? new(++_nextStep, summary, null, DateTimeOffset.Now, IsReasoning: true)
                    : block with { Label = summary };
                _traceDirty = true;
                _version++;
                return;
            }

            _entries.TryGetValue(entry.Id, out var previous);
            var step = new WorkStep(previous?.Order ?? ++_nextStep, label, entry.Status,
                previous?.Started ?? DateTimeOffset.Now, entry.FileReference ?? previous?.FileReference,
                TraceExcerpt(entry.Command) ?? previous?.Command, TraceExcerpt(entry.Failure, fromEnd: true) ?? previous?.Failure);
            if (step == previous) return;
            if (_entries.Count >= 120 && previous is null) _entries.Remove(_entries.Keys.First());
            _latest = step;
            _entries[entry.Id] = step;
            _traceDirty = true;
            _activity = entry.Status == "running" ? label : _entries.Values.LastOrDefault(step => step.State == "running")?.Label;
            _version++;
        }
    }

    internal AgentTrace? Trace
    {
        get
        {
            lock (_gate)
            {
                if (!_traceDirty) return _trace;
                var entries = _steps.Concat(_entries.Values).Concat(_summaries.Values).Concat(_commentary)
                    .OrderBy(step => step.Order).ToArray();
                _trace = entries.Length > 0 ? new AgentTrace(entries) : null;
                _traceDirty = false;
                return _trace;
            }
        }
    }

    private static readonly System.Text.RegularExpressions.Regex TraceCredentials = new(
        """(?i)((?:\b[\w.-]*(?:api[_-]?key|token|password|secret)\s*[=:]\s*|--(?:api-key|token|password|secret)\s+))(?:"[^"\r\n]*"|'[^'\r\n]*'|[^\s;&|]+)""",
        System.Text.RegularExpressions.RegexOptions.NonBacktracking);

    private static string? TraceExcerpt(string? text, bool fromEnd = false, int limit = 1600)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        var clean = TraceCredentials.Replace(ErrorLog.Redact(text), "$1[redacted]").Trim();
        clean = new string(clean.Where(ch => !char.IsControl(ch) || ch is '\r' or '\n' or '\t').ToArray());
        if (clean.Length == 0) return null;
        return clean.Length <= limit ? clean : fromEnd ? "…\n" + clean[^limit..] : clean[..limit] + "…";
    }

    public void FinishActivity(bool stopConfirmed)
    {
        lock (_gate)
        {
            foreach (var (id, entry) in _entries.ToArray())
            {
                if (entry.State != "running") continue;
                var finished = entry with { State = stopConfirmed ? "interrupted" : "result unknown" };
                _entries[id] = finished;
                _traceDirty = true;
                if (ReferenceEquals(entry, _latest)) _latest = finished;
            }
            _activity = null;
            _version++;
        }
    }

    internal WorkStep? CurrentStep
    {
        get
        {
            lock (_gate)
            {
                return _entries.Values.LastOrDefault(entry => entry.State == "running") ?? _latest;
            }
        }
    }

    public string? WorkLog
    {
        get
        {
            lock (_gate)
            {
                if (_entries.Count == 0) return _steps.Count == 0 ? null : FormatWorkLog(_steps.Select(step => step.Label).ToArray(), _stepCount);
                var tools = _entries.Values.Select(item => (item.Order,
                    Label: $"{item.Started:HH:mm:ss}  {item.Label}" + (item.State is null ? "" : $" · {item.State}")));
                return string.Join("\n", _steps.Select(step => (step.Order, step.Label))
                    .Concat(tools).OrderBy(step => step.Order).Select(step => step.Label));
            }
        }
    }

    public static string FormatWorkLog(IReadOnlyList<string> recent, int total)
    {
        if (recent.Count == 0) return "";
        var log = string.Join("\n", recent);
        return total > recent.Count ? $"… {total - recent.Count} earlier steps\n{log}" : log;
    }

    /// <summary>Something the reader should know about the finished reply, such as tools that were not permitted.</summary>
    public void Note(string note)
    {
        lock (_gate)
        {
            if (!_notes.Contains(note)) _notes.Add(note);
        }
    }

    /// <summary>Adds a step to the visible list; a more detailed label of the same tool replaces the bare one.</summary>
    private void AddStep(string step)
    {
        _traceDirty = true;
        if (_steps.LastOrDefault() is { } previous &&
            (previous.Label == step || step.StartsWith(previous.Label + " ·", StringComparison.Ordinal)))
            _steps[^1] = _latest = previous with { Label = step };
        else
        {
            _latest = new WorkStep(++_nextStep, step, null, DateTimeOffset.Now);
            _steps.Add(_latest);
            _stepCount++;
        }
        if (_steps.Count > 200) _steps.RemoveRange(0, _steps.Count - 200);
    }

    /// <summary>The last steps (oldest first) and how many there were in total.</summary>
    public (IReadOnlyList<string> Recent, int Total) Steps
    {
        get { lock (_gate) return (_steps.TakeLast(StepsShown).Select(step => step.Label).ToArray(), _stepCount); }
    }

    /// <summary>Formats steps for a muted list: done steps get ✓, the current one an arrow.</summary>
    public static string FormatSteps(IReadOnlyList<string> recent, int total, bool running)
    {
        if (recent.Count == 0) return "";
        var lines = new List<string>();
        if (total > recent.Count) lines.Add($"… {total - recent.Count} earlier steps");
        for (var i = 0; i < recent.Count; i++)
            lines.Add((running && i == recent.Count - 1 ? "▸ " : "✓ ") + recent[i]);
        return string.Join("\n", lines);
    }

    private string? _snapshot;
    private int _snapshotVersion = -1;
    public (string Text, string? Activity, int Version) Snapshot()
    {
        lock (_gate)
        {
            if (_snapshotVersion != _version) { _snapshot = _text.ToString(); _snapshotVersion = _version; }
            return (_snapshot ?? "", _activity, _version);
        }
    }

    public string Text
    {
        get { lock (_gate) return _text.ToString(); }
    }

    public string? Notes
    {
        get { lock (_gate) return _notes.Count == 0 ? null : string.Join(" ", _notes); }
    }
}
