using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed partial class DesktopEventsTests
{
    private static void VerifyDecisionRouting()
    {
        var directory = Directory.CreateTempSubdirectory("trayvora-decision-");
        var window = new Window { Width = 1000, Height = 700 };
        DiscussionWindow? view = null;
        try
        {
            var store = new DiscussionStore(directory.FullName);
            var room = store.Create(new ClaudeChat(Guid.NewGuid(), directory.FullName, "Claude fixture"));
            room.Brief = "Keep this with the selected recipient.";
            room.BriefVersion = 1;
            store.Save(room);
            var calls = new List<(DiscussionMember Agent, string Text)>();
            var claudeProfile = "original-claude-profile";
            view = new DiscussionWindow(store, (agent, prompt, _, _, _, _) =>
            {
                calls.Add((agent, prompt));
                return Task.FromResult<string?>(prompt.EndsWith("Choose a solo option", StringComparison.Ordinal)
                    ? "Boss: Decision needed: Proceed alone?\nOption: Yes, proceed\nOption: Wait"
                    : prompt.Contains("Choose a joint option", StringComparison.Ordinal)
                        ? "Boss: Decision needed: Proceed together?\nOption: Go together\nOption: Wait"
                        : "Recorded.");
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            view.CurrentAgentProfile = (_, agent) => agent == DiscussionMember.Claude ? claudeProfile : null;
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            var active = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(box => box.PlaceholderText?.StartsWith("Message Codex", StringComparison.Ordinal) == true);
            var send = view.GetLogicalDescendants().OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Send");

            foreach (var claudeConnected in new[] { true, false })
            {
                if (!claudeConnected) active.Claude = null;
                var first = calls.Count;
                editor.Text = "Codex: Choose a solo option";
                send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                PumpUntil(() => calls.Count == first + 1 && !view.IsRunning);
                var option = Assert.Single(view.GetLogicalDescendants().OfType<Button>(), button => button.Content is TextBlock { Text: "Yes, proceed" });
                option.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                PumpUntil(() => calls.Count >= first + 2 && !view.IsRunning);
                Assert.Equal([DiscussionMember.Codex, DiscussionMember.Codex], calls.Skip(first).Select(call => call.Agent));
                Assert.Contains("Decision on", calls[^1].Text);
                Assert.Contains(room.Brief, calls[^1].Text);
                Assert.Equal(DiscussionMember.Codex, active.Messages.Last(message => message.ResolvesDecision is not null).To);
            }

            var originalClaude = Assert.IsType<ClaudeChat>(room.Claude);
            active.Claude = originalClaude;
            view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "Discuss together"))
                .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            var jointStart = calls.Count;
            editor.Text = "Choose a joint option";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => active.Messages.Any(message => message.Decision?.Question == "Proceed together?") && !view.IsRunning);
            Pump(view.PendingSaves);
            var request = Assert.Single(store.ReadRoom(room.Id).Messages, message => message.Decision?.Question == "Proceed together?");
            var audience = Assert.IsType<DecisionAudience>(request.Decision?.Audience);
            Assert.Equal(new DecisionRoute(active.CodexChatId, false, null), audience.Codex);
            Assert.Equal(new DecisionRoute(originalClaude.Id, false, claudeProfile), audience.Claude);
            var optionButton = Assert.Single(view.GetLogicalDescendants().OfType<Button>(), button => button.Content is TextBlock { Text: "Go together" });
            void Choose() => optionButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            void AssertBlocked()
            {
                Choose();
                Assert.Equal(jointStart + 1, calls.Count);
                Assert.DoesNotContain(active.Messages, message => message.ResolvesDecision == request.Decision!.Id);
                Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block =>
                    block.Text == "Select the original chats and profiles before replying to this decision.");
            }

            active.Claude = originalClaude with { Id = Guid.NewGuid() };
            AssertBlocked();
            active.Claude = originalClaude;
            claudeProfile = "different-claude-profile";
            AssertBlocked();
            claudeProfile = "original-claude-profile";
            active.CodexDesktop = true;
            AssertBlocked();
            active.CodexDesktop = false;

            Choose();
            PumpUntil(() => calls.Count == jointStart + 3 && !view.IsRunning);
            Assert.Equal([DiscussionMember.Codex, DiscussionMember.Claude], calls.Skip(jointStart + 1).Select(call => call.Agent).Order());
            Assert.Single(active.Messages, message => message.ResolvesDecision == request.Decision!.Id);
        }
        finally
        {
            if (view is not null) { Pump(view.StopAndSaveAsync()); view.DisposeWorkbench(); }
            window.Close();
            DeleteClosedWorkspace(directory);
        }
    }
}
