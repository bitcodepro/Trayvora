using System.Diagnostics;
using System.Text;
using System.Text.Json;
using VoiceAgent.Codex;
using VoiceAgent.Desktop;
using Xunit;
using Xunit.Abstractions;

namespace VoiceAgent.UnitTests;

public sealed class LiveSteeringTests(ITestOutputHelper log)
{
    private const string Initial =
        "Synthetic read-only test. Do not use tools or read any files. Remember the test key OAK42. " +
        "Write 60 lines, each with an ascending number and the words INITIAL TEST LINE. Do not print the test key.";
    private const string Correction =
        "Change the output for this synthetic test. Reply only UPDATE- followed immediately by the test key from the initial request. Do not use tools.";
    private const string Expected = "UPDATE-OAK42";
    private const string ClaudeProfile = "TRAYVORA_LIVE_CLAUDE_PROFILE";
    private const string CodexProfile = "TRAYVORA_LIVE_TEST_PROFILE";

    [LiveSteeringFact(ClaudeProfile)]
    public async Task ClaudeHaikuReadsAnUpdateSentDuringTheFirstReply()
    {
        var workspace = Directory.CreateTempSubdirectory("trayvora-live-steer-claude-");
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(85));
        try
        {
            var executable = ClaudeChats.FindExecutable("");
            var start = new ProcessStartInfo(executable)
            {
                WorkingDirectory = workspace.FullName, UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
                StandardInputEncoding = new UTF8Encoding(false), StandardOutputEncoding = Encoding.UTF8,
            };
            start.Environment["CLAUDE_CONFIG_DIR"] = Environment.GetEnvironmentVariable(ClaudeProfile);
            start.Environment["DISABLE_AUTOUPDATER"] = "1";
            foreach (var argument in new[] { "--print", "--model", "haiku", "--output-format", "stream-json", "--verbose",
                "--include-partial-messages", "--input-format", "stream-json", "--replay-user-messages",
                "--permission-prompt-tool", "stdio", "--permission-mode", "default", "--tools", "",
                "--strict-mcp-config", "--setting-sources", "", "--no-session-persistence" })
                start.ArgumentList.Add(argument);

            using var process = Process.Start(start) ?? throw new IOException("Could not start Claude Code.");
            var stderr = process.StandardError.ReadToEndAsync();
            var timer = Stopwatch.StartNew();
            var stream = new ReplyStream();
            var parser = new ClaudeStreamParser(stream);
            using var observed = new ObservableLines(process.StandardOutput, timer);
            var run = ClaudeToolPrompts.RunAsync(process.StandardInput, observed, Initial, parser,
                (_, _, _) => Task.FromResult(false), deadline.Token, stream: stream);
            try
            {
                while (string.IsNullOrWhiteSpace(stream.Text) && !run.IsCompleted)
                    await Task.Delay(20, deadline.Token);
                if (run.IsCompleted)
                    throw new InvalidOperationException("Claude finished before the test update. " + Failure(parser, await stderr.WaitAsync(deadline.Token)));

                var correction = await stream.WaitForInputAsync(deadline.Token);
                Assert.NotNull(correction);
                var sentAt = timer.ElapsedMilliseconds;
                Assert.Null(observed.FirstResultAt);
                var receipt = correction(Correction, deadline.Token);
                await receipt.WaitAsync(deadline.Token);
                var acknowledgedAt = timer.ElapsedMilliseconds;
                var outcome = await run;
                await process.WaitForExitAsync(deadline.Token);
                log.WriteLine($"Haiku model: {observed.Model}; update requested at {sentAt} ms, acknowledged at {acknowledgedAt} ms; first result at {observed.FirstResultAt} ms.");
                Assert.True(outcome == ClaudeToolPrompts.Completion.Finished && process.ExitCode == 0,
                    outcome + ": " + Failure(parser, await stderr));
                Assert.Contains(Expected, parser.Result ?? "");
                Assert.NotNull(observed.FirstResultAt);
            }
            finally
            {
                if (!process.HasExited)
                {
                    process.Kill(entireProcessTree: true);
                    await process.WaitForExitAsync();
                }
            }
        }
        finally { workspace.Delete(recursive: true); }
    }

    [LiveSteeringFact(CodexProfile)]
    public async Task CodexAcceptsAnUpdateInTheOriginalRunningTurn()
    {
        var workspace = Directory.CreateTempSubdirectory("trayvora-live-steer-codex-");
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(85));
        try
        {
            var executable = Environment.GetEnvironmentVariable("VOICEAGENT_CODEX_EXE")!;
            var profile = Environment.GetEnvironmentVariable(CodexProfile)!;
            await using var connection = AppServerConnection.Start(executable, workspace.FullName, profile, CodexSession.DisabledFeatures);
            var timer = Stopwatch.StartNew();
            var ready = new TaskCompletionSource<Func<string, CancellationToken, Task>>(TaskCreationOptions.RunContinuationsAsynchronously);
            var output = new StreamText();
            var turn = CodexSession.RunTurnAsync(connection, workspace.FullName, Path.Combine(workspace.FullName, "thread.txt"),
                Initial, output, deadline.Token, answer: output, steer: correction =>
                {
                    if (correction is not null) ready.TrySetResult(correction);
                });
            var first = await Task.WhenAny(output.First.Task, turn).WaitAsync(deadline.Token);
            if (first == turn) throw new InvalidOperationException($"Codex finished before the test update: {await turn}.");
            var update = await ready.Task.WaitAsync(deadline.Token);
            var sentAt = timer.ElapsedMilliseconds;
            Assert.False(turn.IsCompleted);
            await update(Correction, deadline.Token);
            var acknowledgedAt = timer.ElapsedMilliseconds;
            Assert.Equal(CodexTurnStatus.Completed, await turn);
            log.WriteLine($"Codex update requested at {sentAt} ms, confirmed for the original turn at {acknowledgedAt} ms, completed at {timer.ElapsedMilliseconds} ms.");
            Assert.Contains(Expected, output.Text.ToString());
        }
        finally { workspace.Delete(recursive: true); }
    }

    private static string Failure(ClaudeStreamParser parser, string stderr) =>
        ErrorLog.Redact(ClaudeChats.FailureMessage(parser.Result, stderr, parser.Other));

    private sealed class StreamText : IProgress<string>
    {
        public StringBuilder Text { get; } = new();
        public TaskCompletionSource First { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public void Report(string value)
        {
            Text.Append(value);
            if (!string.IsNullOrWhiteSpace(value)) First.TrySetResult();
        }
    }

    private sealed class ObservableLines(TextReader reader, Stopwatch timer) : TextReader
    {
        public long? FirstResultAt { get; private set; }
        public string? Model { get; private set; }

        public override async ValueTask<string?> ReadLineAsync(CancellationToken cancellationToken)
        {
            var line = await reader.ReadLineAsync(cancellationToken);
            if (line is null || !line.StartsWith('{')) return line;
            using var json = JsonDocument.Parse(line);
            var data = json.RootElement;
            if (data.TryGetProperty("type", out var type))
            {
                if (type.GetString() == "result") FirstResultAt ??= timer.ElapsedMilliseconds;
                if (type.GetString() == "system" && data.TryGetProperty("model", out var model) && model.ValueKind == JsonValueKind.String)
                    Model ??= model.GetString();
            }
            return line;
        }
    }

    private sealed class LiveSteeringFactAttribute : FactAttribute
    {
        public LiveSteeringFactAttribute(string profileVariable)
        {
            if (!OperatingSystem.IsWindows() || string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable(profileVariable)))
                Skip = "A signed-in E: test profile must be selected explicitly.";
        }
    }
}
