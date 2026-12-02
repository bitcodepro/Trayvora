using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

[Collection(ProcessEnvironmentCollection.Name)]
public sealed class ClaudeChatsTests
{
    [Theory]
    [InlineData("mcp__example__lookup", true, "allow")]
    [InlineData("mcp__example__lookup", false, "deny")]
    [InlineData("Bash", true, "deny")]
    public async Task HostRespondsOnlyToTheRequestedTool(string tool, bool answer, string expected)
    {
        var stdout = new StringReader(string.Join("\n",
            System.Text.Json.JsonSerializer.Serialize(new { type = "control_request", request_id = "abc",
                request = new { subtype = "can_use_tool", tool_name = tool, input = new { query = "example" } } }),
            """{"type":"result","result":"finished","is_error":false}"""));
        var stdin = new StringWriter();
        var parser = new ClaudeStreamParser(null);
        var asked = 0;
        await ClaudeToolPrompts.RunAsync(stdin, stdout, "test", parser, (name, input, _) =>
        {
            asked++;
            Assert.Equal(tool, name);
            Assert.Equal("example", input.GetProperty("query").GetString());
            return Task.FromResult(answer);
        }, default);
        Assert.Equal(tool == "Bash" ? 0 : 1, asked);
        var lines = stdin.ToString().Split(Environment.NewLine, StringSplitOptions.RemoveEmptyEntries);
        Assert.Equal(2, lines.Length);
        using var packet = System.Text.Json.JsonDocument.Parse(lines[1]);
        var response = packet.RootElement.GetProperty("response");
        Assert.Equal("abc", response.GetProperty("request_id").GetString());
        var decision = response.GetProperty("response");
        Assert.Equal(expected, decision.GetProperty("behavior").GetString());
        Assert.Equal(expected == "allow", decision.TryGetProperty("updatedInput", out _));
        Assert.Equal("finished", parser.Result);
    }

    [Fact]
    public async Task StopSendsAnInterruptAndWaitsForTheMatchingReceiptAndResult()
    {
        using var stop = new CancellationTokenSource();
        using var lifetime = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var output = new CliOutput();
        var stdin = new CliInput(packet =>
        {
            if (packet.GetProperty("type").GetString() == "user")
            {
                stop.Cancel();
                return;
            }
            Assert.Equal("interrupt", packet.GetProperty("request").GetProperty("subtype").GetString());
            var id = packet.GetProperty("request_id").GetString();
            output.Write(System.Text.Json.JsonSerializer.Serialize(new
            {
                type = "control_response", response = new { subtype = "success", request_id = id },
            }));
            output.Write("""{"type":"result","result":"partial","is_error":false}""");
        });
        var parser = new ClaudeStreamParser(null);
        var interrupted = await ClaudeToolPrompts.RunAsync(stdin, output, "question", parser,
            (_, _, _) => throw new InvalidOperationException("Unexpected tool prompt"), lifetime.Token, stop.Token);

        Assert.Equal(ClaudeToolPrompts.Completion.Interrupted, interrupted);
        Assert.Equal("partial", parser.Result);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task UpdatesReachTheSameClaudeProcessAndWaitForTheirOwnReceipt(bool originalFinishesFirst)
    {
        using var bound = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var output = new CliOutput();
        var packets = System.Threading.Channels.Channel.CreateUnbounded<System.Text.Json.JsonElement>();
        var input = new CliInput(packet => packets.Writer.TryWrite(packet.Clone()));
        var stream = new ReplyStream();
        var parser = new ClaudeStreamParser(stream);
        var run = ClaudeToolPrompts.RunAsync(input, output, "first", parser, (_, _, _) => Task.FromResult(false), bound.Token, stream: stream);
        var first = await packets.Reader.ReadAsync(bound.Token);
        var update = stream.Steer!("Учти пустой ввод", bound.Token);
        var second = await packets.Reader.ReadAsync(bound.Token);
        var uuid = second.GetProperty("uuid").GetGuid();
        Assert.NotEqual(first.GetProperty("uuid").GetGuid(), uuid);
        Assert.Equal("next", second.GetProperty("priority").GetString());
        Assert.Equal("Учти пустой ввод", second.GetProperty("message").GetProperty("content").GetString());
        if (originalFinishesFirst)
            output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "result", result = "original", user_message_uuids = new[] { first.GetProperty("uuid").GetGuid() } }));
        Assert.False(update.IsCompleted);
        output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "user", uuid, isReplay = true }));
        await update.WaitAsync(bound.Token);
        Assert.False(run.IsCompleted);
        output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "result", result = "updated", user_message_uuids = new[] { uuid } }));
        await run.WaitAsync(bound.Token);
        Assert.Null(stream.Steer);
        Assert.Equal(originalFinishesFirst ? "original\n\nupdated" : "updated", parser.Result);
    }

    [Fact]
    public async Task LegacyReplayDoesNotFinishUpdatesWhenTheInitialResultArrives()
    {
        using var bound = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var output = new CliOutput();
        var packets = System.Threading.Channels.Channel.CreateUnbounded<System.Text.Json.JsonElement>();
        var stdin = new CliInput(packet => packets.Writer.TryWrite(packet.Clone()));
        var stream = new ReplyStream();
        var parser = new ClaudeStreamParser(stream);
        var run = ClaudeToolPrompts.RunAsync(stdin, output, "first", parser, (_, _, _) => Task.FromResult(false), bound.Token, stream: stream);
        await packets.Reader.ReadAsync(bound.Token);

        foreach (var text in new[] { "first correction", "second correction" })
        {
            var update = stream.Steer!(text, bound.Token);
            var sent = await packets.Reader.ReadAsync(bound.Token);
            var uuid = sent.GetProperty("uuid").GetGuid();
            output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "user", uuid, isReplay = true }));
            await update.WaitAsync(bound.Token);
        }

        foreach (var answer in new[] { "original answer", "first update answer", "second update answer" })
            output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "result", result = answer }));
        await run.WaitAsync(bound.Token);
        Assert.Equal("original answer\n\nfirst update answer\n\nsecond update answer", parser.Result);
        Assert.Null(stream.Steer);
    }

    [Theory]
    [InlineData("assistant", false)]
    [InlineData("stream_event", false)]
    [InlineData("assistant", true)]
    public async Task UpdateIdleTimeoutRemainsArmedAfterCliActivity(string type, bool isRelated)
    {
        using var bound = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var output = new CliOutput();
        var packets = System.Threading.Channels.Channel.CreateUnbounded<System.Text.Json.JsonElement>();
        var stdin = new CliInput(packet => packets.Writer.TryWrite(packet.Clone()));
        var stream = new ReplyStream();
        var parser = new ClaudeStreamParser(stream);
        var run = ClaudeToolPrompts.RunAsync(stdin, output, "first", parser, (_, _, _) => Task.FromResult(false),
            bound.Token, stream: stream, waitForUpdateIdle: token => Task.Delay(TimeSpan.FromMilliseconds(250), token));
        var initial = await packets.Reader.ReadAsync(bound.Token);
        var update = stream.Steer!("correction", bound.Token);
        var sent = await packets.Reader.ReadAsync(bound.Token);
        var uuid = sent.GetProperty("uuid").GetGuid();
        output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "user", uuid, isReplay = true }));
        await update.WaitAsync(bound.Token);
        output.Write("""{"type":"result","result":"original answer"}""");
        output.Write(System.Text.Json.JsonSerializer.Serialize(new
        {
            type, user_message_uuid = isRelated ? uuid : initial.GetProperty("uuid").GetGuid(),
        }));

        Assert.Equal(ClaudeToolPrompts.Completion.UpdateTimedOut, await run.WaitAsync(bound.Token));
        Assert.Equal("original answer", parser.Result);
        Assert.Null(stream.Steer);
    }

    [Theory]
    [InlineData("allow")]
    [InlineData("deny")]
    [InlineData("cancel")]
    public async Task McpPermissionPausesTheIdleWindowUntilThePromptCloses(string outcome)
    {
        using var bound = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var output = new CliOutput();
        var packets = System.Threading.Channels.Channel.CreateUnbounded<System.Text.Json.JsonElement>();
        var input = new CliInput(packet => packets.Writer.TryWrite(packet.Clone()));
        var stream = new ReplyStream();
        var parser = new ClaudeStreamParser(stream);
        var permissionShown = new TaskCompletionSource<CancellationToken>(TaskCreationOptions.RunContinuationsAsynchronously);
        var decision = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var windows = new IdleWindows();
        var run = ClaudeToolPrompts.RunAsync(input, output, "first", parser, (name, _, ct) =>
        {
            Assert.Equal("mcp__example__lookup", name);
            permissionShown.SetResult(ct);
            return decision.Task.WaitAsync(ct);
        }, bound.Token, stream: stream, waitForUpdateIdle: windows.Start);

        await packets.Reader.ReadAsync(bound.Token);
        var update = stream.Steer!("check another fact", bound.Token);
        var sent = await packets.Reader.ReadAsync(bound.Token);
        output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "user", uuid = sent.GetProperty("uuid").GetGuid(), isReplay = true }));
        await update.WaitAsync(bound.Token);
        output.Write("""{"type":"result","result":"original answer"}""");
        var originalWindow = await windows.NextAsync(bound.Token);

        output.Write("""{"type":"control_request","request_id":"permit","request":{"subtype":"can_use_tool","tool_name":"mcp__example__lookup","input":{}}}""");
        var promptToken = await permissionShown.Task.WaitAsync(bound.Token);
        Assert.True(originalWindow.Token.IsCancellationRequested);
        originalWindow.Elapsed.SetResult();
        Assert.False(run.IsCompleted);

        if (outcome == "cancel")
            output.Write("""{"type":"control_cancel_request","request_id":"permit"}""");
        else
        {
            decision.SetResult(outcome == "allow");
            var packet = await packets.Reader.ReadAsync(bound.Token);
            var response = packet.GetProperty("response");
            Assert.Equal("permit", response.GetProperty("request_id").GetString());
            Assert.Equal(outcome, response.GetProperty("response").GetProperty("behavior").GetString());
        }

        var resumedWindow = await windows.NextAsync(bound.Token);
        Assert.Equal(outcome == "cancel", promptToken.IsCancellationRequested);
        Assert.False(resumedWindow.Token.IsCancellationRequested);
        output.Write("""{"type":"result","result":"follow-up answer"}""");

        Assert.Equal(ClaudeToolPrompts.Completion.Finished, await run.WaitAsync(bound.Token));
        Assert.Equal("original answer\n\nfollow-up answer", parser.Result);
    }

    [Theory]
    [InlineData("""{"type":"assistant","message":{"content":[{"type":"text","text":"working on the update"}]}}""")]
    [InlineData("""{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","name":"mcp__example__lookup"}}}""")]
    public async Task LegacyWorkAfterReplayRenewsTheIdleWindow(string activity)
    {
        using var bound = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var output = new CliOutput();
        var packets = System.Threading.Channels.Channel.CreateUnbounded<System.Text.Json.JsonElement>();
        var input = new CliInput(packet => packets.Writer.TryWrite(packet.Clone()));
        var stream = new ReplyStream();
        var parser = new ClaudeStreamParser(stream);
        var windows = new IdleWindows();
        var run = ClaudeToolPrompts.RunAsync(input, output, "first", parser, (_, _, _) => Task.FromResult(false),
            bound.Token, stream: stream, waitForUpdateIdle: windows.Start);

        await packets.Reader.ReadAsync(bound.Token);
        var update = stream.Steer!("correction", bound.Token);
        var sent = await packets.Reader.ReadAsync(bound.Token);
        output.Write(System.Text.Json.JsonSerializer.Serialize(new { type = "user", uuid = sent.GetProperty("uuid").GetGuid(), isReplay = true }));
        await update.WaitAsync(bound.Token);
        output.Write("""{"type":"result","result":"original answer"}""");
        var originalWindow = await windows.NextAsync(bound.Token);

        output.Write(activity);
        var renewedWindow = await windows.NextAsync(bound.Token);
        Assert.True(originalWindow.Token.IsCancellationRequested);
        Assert.False(renewedWindow.Token.IsCancellationRequested);
        renewedWindow.Elapsed.SetResult();

        Assert.Equal(ClaudeToolPrompts.Completion.UpdateTimedOut, await run.WaitAsync(bound.Token));
        Assert.Equal("original answer", parser.Result);
    }

    [Theory]
    [InlineData("unanswered")]
    [InlineData("unanswered-partial")]
    [InlineData("unanswered-repeated")]
    [InlineData("complete")]
    [InlineData("complete-repeated")]
    [InlineData("stop")]
    [InlineData("stop-partial")]
    public async Task CleanClaudeExitDistinguishesUnansweredUpdatesFromCompletionAndStop(string scenario)
    {
        if (!OperatingSystem.IsWindows()) return;
        using var bound = new CancellationTokenSource(TimeSpan.FromSeconds(15));
        using var stop = new CancellationTokenSource();
        var stream = new ReplyStream(bound);
        var executable = Path.ChangeExtension(typeof(AppServerFixture.Program).Assembly.Location, ".exe");
        var profile = Path.Combine(Path.GetTempPath(), $"trayvora-claude-fixture-{Guid.NewGuid():N}");
        var chat = new ClaudeChat(Guid.NewGuid(), AppContext.BaseDirectory, "fixture");
        var send = ClaudeChats.SendAsync(executable, profile, chat, scenario, stop.Token, stream,
            confirm: (_, _, _) => throw new InvalidOperationException("Unexpected tool prompt"));
        var steer = await stream.WaitForInputAsync(bound.Token);
        Assert.NotNull(steer);
        await steer("correction", bound.Token);

        var unfinishedText = scenario switch
        {
            "unanswered-partial" or "stop-partial" => "Original answer.\n\nFollow-up started.",
            "unanswered-repeated" => "Done.",
            _ => "Original answer.",
        };
        if (scenario is "unanswered" or "unanswered-partial" or "unanswered-repeated")
        {
            var error = await Assert.ThrowsAnyAsync<IOException>(() => send.WaitAsync(bound.Token));
            Assert.Equal("Claude Code exited before answering all task updates.", error.Message);
            Assert.Equal(unfinishedText, stream.Text);
            Assert.False(stream.StopConfirmed);
        }
        else if (scenario is "stop" or "stop-partial")
        {
            stop.Cancel();
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => send.WaitAsync(bound.Token));
            Assert.True(stream.StopConfirmed);
            Assert.Equal(unfinishedText, stream.Text);
        }
        else
        {
            var expected = scenario == "complete-repeated" ? "Done.\n\nDone." : "Original answer.\n\nFollow-up answer.";
            Assert.Equal(expected, await send.WaitAsync(bound.Token));
        }

        Assert.Null(stream.Steer);
    }

    private sealed class IdleWindows
    {
        private readonly System.Threading.Channels.Channel<(CancellationToken Token, TaskCompletionSource Elapsed)> _started =
            System.Threading.Channels.Channel.CreateUnbounded<(CancellationToken, TaskCompletionSource)>();

        public Task Start(CancellationToken token)
        {
            var elapsed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            _started.Writer.TryWrite((token, elapsed));
            return elapsed.Task.WaitAsync(token);
        }

        public ValueTask<(CancellationToken Token, TaskCompletionSource Elapsed)> NextAsync(CancellationToken token) =>
            _started.Reader.ReadAsync(token);
    }

    private sealed class CliInput(Action<System.Text.Json.JsonElement> send) : StringWriter
    {
        public override Task WriteLineAsync(ReadOnlyMemory<char> buffer, CancellationToken cancellationToken = default)
        {
            cancellationToken.ThrowIfCancellationRequested();
            using var packet = System.Text.Json.JsonDocument.Parse(buffer);
            send(packet.RootElement);
            return Task.CompletedTask;
        }
    }

    private sealed class CliOutput : TextReader
    {
        private readonly System.Threading.Channels.Channel<string> _lines = System.Threading.Channels.Channel.CreateUnbounded<string>();
        public void Write(string line) => _lines.Writer.TryWrite(line);
        public override async ValueTask<string?> ReadLineAsync(CancellationToken cancellationToken) =>
            await _lines.Reader.ReadAsync(cancellationToken);
    }

    [Fact]
    public void FailuresShowClaudeCodesOwnReason()
    {
        Assert.Equal("Claude Code: Not logged in · Please run /login", ClaudeChats.FailureMessage("Not logged in · Please run /login", "", ""));
        Assert.Equal("Claude Code: line two line three line four",
            ClaudeChats.FailureMessage(null, "line one\r\nline two\n\nline three\nline four\n", ""));
        Assert.StartsWith("Claude Code exited without an answer", ClaudeChats.FailureMessage(null, " ", ""));
        Assert.EndsWith("…", ClaudeChats.FailureMessage(new string('x', 1000), "", ""));
    }

    [Fact]
    public void ClaudeRunsWithTheRealUserFoldersNotTheLauncherRedirects()
    {
        if (!OperatingSystem.IsWindows()) return;
        var previous = Environment.GetEnvironmentVariable("LOCALAPPDATA");
        try
        {
            Environment.SetEnvironmentVariable("LOCALAPPDATA", @"E:\redirected\localappdata");
            var folders = ClaudeChats.RealUserFolders().ToDictionary(item => item.Name, item => item.Value);
            Assert.NotEqual(@"E:\redirected\localappdata", folders["LOCALAPPDATA"]);
            Assert.StartsWith(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), folders["LOCALAPPDATA"], StringComparison.OrdinalIgnoreCase);
            Assert.False(folders.ContainsKey("TEMP"));
            Assert.False(folders.ContainsKey("TMP"));
            Assert.True(folders.ContainsKey("APPDATA"));
        }
        finally
        {
            Environment.SetEnvironmentVariable("LOCALAPPDATA", previous);
        }
    }
}
