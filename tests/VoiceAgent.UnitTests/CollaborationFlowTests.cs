using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using Avalonia.Controls.Documents;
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
            File.WriteAllText(file, "first\nold\n");
            Pump(LocalActions.RunGitWithLimitAsync(git, repo, CancellationToken.None, 2048, "add", "--", "selection.cs"));
            Pump(LocalActions.RunGitWithLimitAsync(git, repo, CancellationToken.None, 2048,
                "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-m", "Baseline"));
            foreach (var gitObject in new DirectoryInfo(Path.Combine(repo, ".git", "objects")).EnumerateFiles("*", SearchOption.AllDirectories))
                gitObject.IsReadOnly = false;
            File.WriteAllText(file, "first\nsecond\n");
            var explorer = Controls<WorkspaceExplorer>().Single();
            explorer.SetWorkspace(repo);
            Grid? Header() => explorer.GetLogicalDescendants().OfType<TreeViewItem>()
                .FirstOrDefault(item => AutomationProperties.GetName(item) == "selection.cs")?.Header as Grid;
            PumpUntil(() => Header() is { } header && header.Bounds.Width > 0 && header.Children.OfType<TextBlock>().Any(text => text.Text == "M"));
            var fileHeader = Assert.IsType<Grid>(Header());
            var label = Assert.Single(fileHeader.Children.OfType<TextBlock>(), text => text.Text == "selection.cs");
            var badge = Assert.Single(fileHeader.Children.OfType<TextBlock>(), text => text.Text == "M");
            Assert.InRange(badge.Bounds.Left - label.Bounds.Right, 0, 12);
            Assert.True(fileHeader.Bounds.Width < explorer.Bounds.Width - 35);

            view.OpenExplorerFile(file, repo);
            var preview = Controls<FilePreview>().Single();
            Button PreviewButton(string label) => preview.GetLogicalDescendants().OfType<Button>().Single(b => Equals(b.Content, label));
            PumpUntil(() => PreviewButton("Split diff").IsEnabled);
            Click(PreviewButton("Split diff"));
            SelectableTextBlock? Side(string value) => preview.GetLogicalDescendants().OfType<SelectableTextBlock>()
                .FirstOrDefault(b => b.IsEffectivelyVisible && b.Inlines?.OfType<Run>().Any(run => run.Text?.EndsWith(value) == true) == true);
            PumpUntil(() => Side("old") is not null && Side("second") is not null);
            var removed = Assert.IsAssignableFrom<SelectableTextBlock>(Side("old"));
            var block = Assert.IsAssignableFrom<SelectableTextBlock>(Side("second"));
            Run Line(SelectableTextBlock side, string text) => Assert.Single(side.Inlines!.OfType<Run>(), run => run.Text?.EndsWith(text) == true);
            Assert.Same(TrayvoraTheme.DiffRemoval, Line(removed, "old").Background);
            Assert.Same(TrayvoraTheme.DiffAddition, Line(block, "second").Background);
            Assert.Null(Line(block, "first").Background);
            var original = Assert.IsType<string>(block.Inlines!.Text);
            block.Focus();
            block.SelectionStart = original.IndexOf("second", StringComparison.Ordinal);
            block.SelectionEnd = block.SelectionStart + 6;
            Assert.Equal("second", block.SelectedText);
            var questions = Assert.Single(preview.GetLogicalDescendants().OfType<WrapPanel>(), panel => panel.Name == "SelectionQuestions");
            PumpUntil(() => questions.IsEffectivelyVisible);
            Assert.True(questions.IsEffectivelyVisible);
            var how = Assert.Single(questions.Children.OfType<Button>(), button => Equals(button.Content, "How does it work?"));
            how.Focus();
            Assert.Equal("second", block.SelectedText);
            var oldDraft = view.CurrentRoom!.Draft;
            Click(how);
            PumpUntil(() => calls.Count == 5 && !view.IsRunning);
            Assert.Equal(oldDraft, view.CurrentRoom!.Draft);
            Assert.Equal(DiscussionMember.Codex, calls[^1].Agent);
            Assert.Contains("How does it work?", calls[^1].Text);
            var comment = Assert.IsType<DiffComment>(view.CurrentRoom!.Messages.First(m => m.Diff is not null).Diff);
            Assert.Equal("second", comment.Excerpt);
            Assert.Equal("working diff rows", comment.Side);
            Assert.Equal(file, comment.Path);
            Pump(view.PendingSaves);
            var annotated = store.ReadRoom(parent.Id).Messages.Where(m => m.Diff == comment).ToList();
            Assert.Equal(new[] { DiscussionMember.Boss, DiscussionMember.Codex }, annotated.Select(m => m.Sender));
            File.WriteAllText(file, "third\n");
            var selection = Controls<Expander>().Last(exp => exp.Header is TextBlock t && t.Text!.StartsWith("Saved selection"));
            selection.IsExpanded = true;
            PumpUntil(() => ((TextBlock)selection.Header!).Text!.StartsWith("Earlier revision"));
            Assert.StartsWith("Earlier revision", ((TextBlock)selection.Header!).Text);

            view.OpenExplorerFile(file, repo);
            var source = Controls<FilePreview>().Single();
            var sourceButton = source.GetLogicalDescendants().OfType<Button>().Single(b => Equals(b.Content, "Source"));
            PumpUntil(() => sourceButton.IsEnabled);
            Click(sourceButton);
            var sourceQuestions = Assert.Single(source.GetLogicalDescendants().OfType<WrapPanel>(), panel => panel.Name == "FileQuestions");
            PumpUntil(() => sourceQuestions.IsEnabled && source.GetLogicalDescendants().OfType<SourceCodeView>().Any(code => code.Text.Contains("third")));
            Assert.True(sourceQuestions.IsEnabled);
            var picker = Assert.Single(sourceQuestions.Children.OfType<SplitButton>());
            var chooseAgent = Assert.IsType<MenuFlyout>(picker.Flyout);
            Assert.Single(chooseAgent.Items.OfType<MenuItem>(), item => Equals(item.Header, "Use Claude")).RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.Equal("Ask Claude", picker.Content);
            Click(Assert.Single(sourceQuestions.Children.OfType<Button>(), button => Equals(button.Content, "What is it?")));
            PumpUntil(() => calls.Count == 6 && !view.IsRunning);
            Assert.Equal(6, calls.Count);
            Assert.Equal(DiscussionMember.Claude, calls[^1].Agent);
            Assert.Contains("What is it?", calls[^1].Text);
            Assert.Contains("third", calls[^1].Text);
            Assert.Equal(oldDraft, view.CurrentRoom!.Draft);
        }
        finally
        {
            if (view is not null) { Pump(view.StopAndSaveAsync()); view.DisposeWorkbench(); }
            window.Close();
            DeleteClosedWorkspace(directory);
        }
    }
}
