using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed partial class DesktopEventsTests
{
    private static void VerifyCollaborationFlow()
    {
        var directory = Directory.CreateTempSubdirectory("trayvora-collab-");
        var window = new Window { Width = 1000, Height = 700 };
        DiscussionWindow? view = null;
        try
        {
            var store = new DiscussionStore(directory.FullName);
            var parent = store.Create(new ClaudeChat(Guid.NewGuid(), directory.FullName, "Test"));
            parent.Messages.Add(new(DiscussionMember.Codex, DiscussionMember.Boss, "Original finding", DateTimeOffset.Now));
            parent.LastViewed = DateTimeOffset.UtcNow.AddMinutes(-5);
            store.Save(parent);
            var calls = new List<(DiscussionMember Agent, string Text)>();
            view = new DiscussionWindow(store, (agent, prompt, _, _, _, _) =>
            {
                calls.Add((agent, prompt));
                return Task.FromResult<string?>(prompt.Contains("Review Codex's answer", StringComparison.Ordinal)
                    ? "Boss: Decision needed: Which check?\nOption: Run unit tests\nOption: Run integration tests" : "Recorded");
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == parent.Id);
            IEnumerable<T> Controls<T>() where T : Control => view.GetLogicalDescendants().OfType<T>();
            void Click(Button b) => b.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            void MessageAction(string body, string action)
            {
                var row = HoverMessage(view, window, body);
                var button = Assert.Single(row.GetLogicalDescendants().OfType<Button>(), b => AutomationProperties.GetName(b) == action);
                Click(button);
            }
            MessageAction("Original finding", "Pin to shared brief");
            PumpUntil(() => view.CurrentRoom!.BriefVersion > 0);
            Assert.Equal("Codex · Original finding", view.CurrentRoom!.Brief);
            MessageAction("Original finding", "Request review from Claude");
            PumpUntil(() => view.CurrentRoom!.Messages.Any(m => m.Decision is not null));
            Assert.Single(calls);
            Assert.Contains("snapshot", calls[0].Text);
            Assert.Equal(DiscussionMember.Claude, calls[0].Agent);
            var option = Controls<Button>().Single(b => b.Content is TextBlock { Text: "Run unit tests" });
            Click(option);
            PumpUntil(() => calls.Count == 3 && !view.IsRunning);
            Assert.Equal(new[] { DiscussionMember.Codex, DiscussionMember.Claude }, calls.Skip(1).Select(c => c.Agent).Order());
            Assert.All(calls, c => Assert.Contains("Shared brief v1", c.Text));
            Pump(view.PendingSaves);
            var saved = store.ReadRoom(parent.Id);
            Assert.Single(saved.Messages, m => m.ResolvesDecision is not null);
            Assert.Equal((1, 1), (saved.ClaudeBrief?.Version, saved.CodexBrief?.Version));
            MessageAction("Original finding", "Start a side question for Codex");
            PumpUntil(() => view.CurrentRoom?.ParentRoom == parent.Id);
            var aside = view.CurrentRoom!;
            Assert.NotEqual(parent.CodexChatId, aside.CodexChatId);
            Assert.NotEqual(parent.Claude!.Id, aside.Claude!.Id);
            Assert.Contains("Original finding", aside.Draft!.Text);
            Click(Controls<Button>().Single(b => AutomationProperties.GetName(b) == "Send"));
            PumpUntil(() => aside.Messages.Any(m => m.Text == "Recorded") && !view.IsRunning);
            MessageAction("Recorded", "Bring this answer to the parent discussion");
            PumpUntil(() => view.CurrentRoom?.Id == parent.Id);
            Assert.Contains("From side discussion", view.CurrentRoom!.Draft!.Text);
            Assert.Equal(4, calls.Count);

            var repo = Directory.CreateDirectory(Path.Combine(directory.FullName, "repo")).FullName;
            var git = LocalActions.GitExecutable();
            Pump(LocalActions.RunGitWithLimitAsync(git, repo, CancellationToken.None, 2048, "init"));
            var file = Path.Combine(repo, "selection.cs");
            File.WriteAllText(file, "first\nsecond\n");
            view.OpenExplorerFile(file, repo);
            var preview = Controls<FilePreview>().Single();
            Button PreviewButton(string label) => preview.GetLogicalDescendants().OfType<Button>().Single(b => Equals(b.Content, label));
            PumpUntil(() => PreviewButton("Unified diff").IsEnabled);
            Click(PreviewButton("Unified diff"));
            PumpUntil(() => preview.GetLogicalDescendants().OfType<SelectableTextBlock>().Any(b => b.Inlines?.Count > 2));
            var block = preview.GetLogicalDescendants().OfType<SelectableTextBlock>().Single(b => b.Inlines?.Count > 2);
            var original = FileDiff.Build("selection.cs", "untracked", null, "first\nsecond\n").Unified.ReplaceLineEndings(Environment.NewLine);
            block.SelectionStart = original.IndexOf("second", StringComparison.Ordinal);
            block.SelectionEnd = block.SelectionStart + 6;
            Assert.Equal("second", block.SelectedText);
            Click(PreviewButton("Ask Codex"));
            var comment = Assert.IsType<DiffComment>(view.CurrentRoom!.Draft!.Diff);
            Assert.Equal("second", comment.Excerpt);
            Assert.Equal(file, comment.Path);
            Click(Controls<Button>().Single(b => AutomationProperties.GetName(b) == "Send"));
            PumpUntil(() => !view.IsRunning && view.CurrentRoom!.Messages.Any(m => m.Diff is not null));
            Pump(view.PendingSaves);
            var annotated = store.ReadRoom(parent.Id).Messages.Where(m => m.Diff == comment).ToList();
            Assert.Equal(new[] { DiscussionMember.Boss, DiscussionMember.Codex }, annotated.Select(m => m.Sender));
            File.WriteAllText(file, "third\n");
            var selection = Controls<Expander>().Last(exp => exp.Header is TextBlock t && t.Text!.StartsWith("Saved selection"));
            selection.IsExpanded = true;
            PumpUntil(() => ((TextBlock)selection.Header!).Text!.StartsWith("Earlier revision"));
            Assert.StartsWith("Earlier revision", ((TextBlock)selection.Header!).Text);
        }
        finally
        {
            if (view is not null) { Pump(view.StopAndSaveAsync()); view.DisposeWorkbench(); }
            window.Close();
            DeleteClosedWorkspace(directory);
        }
    }
}
