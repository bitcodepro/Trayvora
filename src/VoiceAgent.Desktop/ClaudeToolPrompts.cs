using System.Text.Json;
using System.Threading.Channels;

namespace VoiceAgent.Desktop;

/// <summary>One print-mode Claude turn. Keep stdin open for the CLI's per-call permission protocol.</summary>
internal static class ClaudeToolPrompts
{
    internal delegate Task<bool> Confirm(string name, JsonElement input, CancellationToken ct);
    internal enum Completion { Finished, Interrupted, UpdateTimedOut, UpdatesUnanswered }
    private sealed record FollowUp(Guid Id, string Text, CancellationToken Token)
    {
        public TaskCompletionSource Receipt { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public int SendOrder { get; set; }
        public bool Replayed { get; set; }
    }

    public static async Task<Completion> RunAsync(TextWriter stdin, TextReader stdout, string prompt, ClaudeStreamParser parser,
        Confirm confirm, CancellationToken ct, CancellationToken softStop = default, ReplyStream? stream = null,
        Func<CancellationToken, Task>? waitForUpdateIdle = null)
    {
        async Task WriteAsync(object value)
        {
            await stdin.WriteLineAsync(JsonSerializer.Serialize(value).AsMemory(), ct).ConfigureAwait(false);
            await stdin.FlushAsync(ct).ConfigureAwait(false);
        }
        Task Reply(string id, object decision) => WriteAsync(new { type = "control_response", response = new { subtype = "success", request_id = id, response = decision } });
        Task Deny(string id) => Reply(id, new { behavior = "deny", message = "Permission was not granted for this tool call." });

        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(ct);
        CancellationTokenSource? dialog = null;
        Task<bool>? decision = null;
        var waiting = new List<(string Id, string Tool, JsonElement Input)>();
        string? pending = null;
        string? pendingTool = null;
        JsonElement arguments = default;
        using var stopping = CancellationTokenSource.CreateLinkedTokenSource(softStop, lifetime.Token);
        var stopSignal = Task.Delay(Timeout.InfiniteTimeSpan, stopping.Token);
        var noDecision = Task.Delay(Timeout.InfiniteTimeSpan, lifetime.Token);
        string? interruptId = null;
        var interruptAccepted = false;
        var inbox = Channel.CreateUnbounded<FollowUp>(new UnboundedChannelOptions { SingleReader = true });
        var awaitingResult = new Dictionary<Guid, FollowUp>();
        var previousResults = new List<string>();
        var sentUpdates = 0;
        var firstResultSeen = false;
        var updateTimedOut = false;
        var outputClosed = false;
        waitForUpdateIdle ??= token => Task.Delay(TimeSpan.FromSeconds(30), token);
        CancellationTokenSource? updateIdle = null;
        Task? pickupDeadline = null;

        void PauseIdle()
        {
            updateIdle?.Cancel();
            updateIdle?.Dispose();
            updateIdle = null;
            pickupDeadline = null;
        }

        void RestartIdle()
        {
            if (!firstResultSeen || awaitingResult.Count == 0 || interruptId is not null ||
                decision is not null || waiting.Count > 0) return;
            PauseIdle();
            updateIdle = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            pickupDeadline = waitForUpdateIdle(updateIdle.Token);
        }

        bool CheckIdleTimeout()
        {
            if (pickupDeadline?.IsCompletedSuccessfully != true) return false;
            updateTimedOut = true;
            return true;
        }
        async Task SendFollowUp(string text, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            var update = new FollowUp(Guid.NewGuid(), text, token);
            if (!inbox.Writer.TryWrite(update)) throw new AgentNotSentException("Claude has finished this task.");
            await update.Receipt.Task.WaitAsync(token).ConfigureAwait(false);
        }
        bool Acknowledge(JsonElement id, bool answered, bool replayed = false)
        {
            if (id.ValueKind != JsonValueKind.String || !Guid.TryParse(id.GetString(), out var uuid) ||
                !awaitingResult.TryGetValue(uuid, out var update)) return false;
            update.Replayed |= replayed;
            update.Receipt.TrySetResult();
            if (answered) awaitingResult.Remove(uuid);
            return true;
        }
        try
        {
            await WriteAsync(new { type = "user", uuid = Guid.NewGuid(), message = new { role = "user", content = prompt }, parent_tool_use_id = (string?)null, session_id = "" }).ConfigureAwait(false);
            if (stream is not null) stream.Steer = SendFollowUp;
            var next = stdout.ReadLineAsync(ct).AsTask();
            var available = inbox.Reader.WaitToReadAsync(lifetime.Token).AsTask();
            while (true)
            {
                if (decision is null && waiting.Count > 0)
                {
                    var first = waiting[0];
                    waiting.RemoveAt(0);
                    pending = first.Id;
                    pendingTool = first.Tool;
                    parser.PermissionStatus(first.Tool, "Waiting for permission");
                    arguments = first.Input;
                    dialog = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
                    decision = confirm(first.Tool, first.Input, dialog.Token);
                }
                ct.ThrowIfCancellationRequested();
                var signal = await Task.WhenAny(next, decision ?? noDecision,
                    interruptId is null ? stopSignal : noDecision, interruptId is null ? available : noDecision,
                    pickupDeadline ?? noDecision).ConfigureAwait(false);
                ct.ThrowIfCancellationRequested();
                if (interruptId is null && softStop.IsCancellationRequested)
                {
                    PauseIdle();
                    dialog?.Cancel();
                    dialog?.Dispose();
                    dialog = null;
                    pending = null;
                    decision = null;
                    waiting.Clear();
                    interruptId = Guid.NewGuid().ToString();
                    await WriteAsync(new { type = "control_request", request_id = interruptId, request = new { subtype = "interrupt" } }).ConfigureAwait(false);
                }
                else if (signal != next && CheckIdleTimeout()) break;
                else if (signal == available && inbox.Reader.TryRead(out var update))
                {
                    available = inbox.Reader.WaitToReadAsync(lifetime.Token).AsTask();
                    if (update.Token.IsCancellationRequested) continue;
                    update.SendOrder = sentUpdates++;
                    awaitingResult.Add(update.Id, update);
                    await WriteAsync(new { type = "user", uuid = update.Id, priority = "next", client_composed = true,
                        message = new { role = "user", content = update.Text }, parent_tool_use_id = (string?)null, session_id = "" }).ConfigureAwait(false);
                    continue;
                }
                if (decision is not null && await Task.WhenAny(decision, next).ConfigureAwait(false) == decision)
                {
                    var allowed = await decision.ConfigureAwait(false);
                    parser.PermissionStatus(pendingTool!, allowed ? "Permission granted" : "Permission denied");
                    if (allowed)
                        await Reply(pending!, new { behavior = "allow", updatedInput = arguments }).ConfigureAwait(false);
                    else await Deny(pending!).ConfigureAwait(false);
                    decision = null;
                    dialog!.Dispose();
                    dialog = null;
                    pending = null;
                    RestartIdle();
                    continue;
                }
                var line = await next.ConfigureAwait(false);
                if (line is null)
                {
                    outputClosed = true;
                    break;
                }
                JsonElement data;
                try { data = JsonSerializer.Deserialize<JsonElement>(line); }
                catch (JsonException)
                {
                    parser.Accept(line);
                    if (CheckIdleTimeout()) break;
                    next = stdout.ReadLineAsync(ct).AsTask();
                    continue;
                }
                var type = data.ValueKind == JsonValueKind.Object && data.TryGetProperty("type", out var kind) ? kind.ToString() : "";
                if (type == "user" && data.TryGetProperty("uuid", out var replay)) Acknowledge(replay, answered: false, replayed: true);
                var matchedUpdate = false;
                if (type is "result" or "assistant" or "stream_event")
                {
                    if (data.TryGetProperty("user_message_uuids", out var ids) && ids.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var id in ids.EnumerateArray())
                            matchedUpdate |= Acknowledge(id, answered: type == "result");
                    }
                    else if (data.TryGetProperty("user_message_uuid", out var single))
                        matchedUpdate = Acknowledge(single, answered: type == "result");
                }
                if (firstResultSeen && type != "result" && (matchedUpdate ||
                    IsLegacyActivity(data, type) && awaitingResult.Values.MinBy(update => update.SendOrder)?.Replayed == true))
                    RestartIdle();
                if (type == "control_response" && interruptId is not null && data.TryGetProperty("response", out var response)
                    && response.ValueKind == JsonValueKind.Object &&
                    response.TryGetProperty("request_id", out var responseId) && responseId.GetString() == interruptId)
                {
                    interruptAccepted = response.TryGetProperty("subtype", out var subtype) && subtype.GetString() == "success";
                }
                else if (type == "control_request" && data.TryGetProperty("request_id", out var rid))
                {
                    var id = rid.GetString()!;
                    var request = data.GetProperty("request");
                    if (interruptId is not null) await Deny(id).ConfigureAwait(false);
                    else if (request.GetProperty("subtype").GetString() != "can_use_tool")
                        await WriteAsync(new { type = "control_response", response = new { subtype = "error", request_id = id, error = "Unsupported host request" } }).ConfigureAwait(false);
                    else if (request.TryGetProperty("tool_name", out var tool) &&
                        tool.GetString() is { } name && name.StartsWith("mcp__", StringComparison.Ordinal) &&
                        request.TryGetProperty("input", out var input) && input.ValueKind == JsonValueKind.Object)
                    {
                        PauseIdle();
                        waiting.Add((id, name, input));
                    }
                    else await Deny(id).ConfigureAwait(false);
                }
                else if (type == "control_cancel_request" && data.TryGetProperty("request_id", out var cancelled))
                {
                    var id = cancelled.GetString();
                    var removed = waiting.RemoveAll(item => item.Id == id) > 0;
                    if (id == pending && dialog is not null)
                    {
                        parser.PermissionStatus(pendingTool!, "Permission request closed");
                        dialog.Cancel();
                        dialog.Dispose();
                        dialog = null;
                        decision = null;
                        pending = null;
                        removed = true;
                    }
                    if (removed) RestartIdle();
                }
                else
                {
                    // Record the previous event only when a new result replaces it.
                    if (type == "result" && !string.IsNullOrWhiteSpace(parser.Result))
                        previousResults.Add(parser.Result);
                    if (data.ValueKind == JsonValueKind.Object) parser.Accept(data);
                    else parser.Accept(line);
                    if (type == "result")
                    {
                        if (interruptId is not null || parser.Failed || awaitingResult.Count == 0) break;
                        // The first uncorrelated result belongs to the initial prompt. A replay only confirms receipt.
                        if (firstResultSeen && !data.TryGetProperty("user_message_uuids", out _) &&
                            !data.TryGetProperty("user_message_uuid", out _) &&
                            awaitingResult.Values.MinBy(update => update.SendOrder) is { } completed &&
                            completed.Receipt.Task.IsCompletedSuccessfully)
                        {
                            awaitingResult.Remove(completed.Id);
                            if (awaitingResult.Count == 0) break;
                            matchedUpdate = true;
                        }
                        var restart = !firstResultSeen || matchedUpdate;
                        firstResultSeen = true;
                        if (restart) RestartIdle();
                    }
                }
                if (CheckIdleTimeout()) break;
                next = stdout.ReadLineAsync(ct).AsTask();
            }
        }
        finally
        {
            PauseIdle();
            if (stream is not null) stream.Steer = null;
            inbox.Writer.TryComplete();
            foreach (var update in awaitingResult.Values) update.Receipt.TrySetCanceled();
            while (inbox.Reader.TryRead(out var update))
            {
                if (update.Token.IsCancellationRequested) update.Receipt.TrySetCanceled();
                else update.Receipt.TrySetException(new AgentNotSentException("Claude finished before this update was written."));
            }
            lifetime.Cancel();
            dialog?.Dispose();
            stdin.Close();
        }
        parser.IncludePreviousResults(previousResults);
        if (interruptAccepted) return Completion.Interrupted;
        if (updateTimedOut) return Completion.UpdateTimedOut;
        return outputClosed && awaitingResult.Count > 0 ? Completion.UpdatesUnanswered : Completion.Finished;
    }

    // Legacy CLI events have no input IDs. Only real main-turn output after a replay can renew its idle window.
    private static bool IsLegacyActivity(JsonElement data, string type)
    {
        if (type is not ("assistant" or "stream_event" or "tool_progress") ||
            data.TryGetProperty("user_message_uuids", out _) || data.TryGetProperty("user_message_uuid", out _) ||
            (data.TryGetProperty("parent_tool_use_id", out var parent) && parent.ValueKind != JsonValueKind.Null)) return false;

        static string? ReadText(JsonElement value, string name) =>
            value.ValueKind == JsonValueKind.Object && value.TryGetProperty(name, out var field) && field.ValueKind == JsonValueKind.String
                ? field.GetString() : null;
        static bool WorkBlock(JsonElement block) => ReadText(block, "type") switch
        {
            "text" or "text_delta" => !string.IsNullOrEmpty(ReadText(block, "text")),
            "tool_use" or "server_tool_use" => !string.IsNullOrEmpty(ReadText(block, "name")),
            "input_json_delta" => !string.IsNullOrEmpty(ReadText(block, "partial_json")),
            _ => false,
        };

        if (type == "assistant")
            return (!data.TryGetProperty("error", out var error) || error.ValueKind == JsonValueKind.Null) &&
                data.TryGetProperty("message", out var message) && message.ValueKind == JsonValueKind.Object &&
                message.TryGetProperty("content", out var content) && content.ValueKind == JsonValueKind.Array &&
                content.EnumerateArray().Any(WorkBlock);

        if (type == "tool_progress")
            return !string.IsNullOrEmpty(ReadText(data, "tool_use_id")) && !string.IsNullOrEmpty(ReadText(data, "tool_name"));
        return data.TryGetProperty("event", out var item) && item.ValueKind == JsonValueKind.Object &&
            (ReadText(item, "type") switch
            {
                "content_block_start" => item.TryGetProperty("content_block", out var block) && WorkBlock(block),
                "content_block_delta" => item.TryGetProperty("delta", out var delta) && WorkBlock(delta),
                _ => false,
            });
    }
}
