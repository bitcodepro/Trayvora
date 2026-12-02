using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using VoiceAgent.Codex;
using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed partial class DesktopEventsTests
{
    private static void ClickDecisionButton(DiscussionWindow view, string label) =>
        Assert.Single(view.GetLogicalDescendants().OfType<Button>(), button =>
            Equals(button.Content, label) || button.Content is TextBlock text && text.Text == label)
            .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));

    private static void VerifyPendingDesktopDecision(bool bindFirst)
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-pending-decision-");
        var window = new Window { Width = 1000, Height = 700 };
        DiscussionWindow? view = null;
        try
        {
            const string codexProfile = "desktop-profile";
            var store = new DiscussionStore(folder.FullName);
            var room = store.Create(new ClaudeChat(Guid.NewGuid(), folder.FullName, "Claude fixture"));
            room.CodexDesktop = true;
            room.CodexChatId = Guid.Empty;
            room.NewCodexFolder = folder.FullName;
            store.Save(room);

            var created = new DesktopChat(Guid.NewGuid(), "Created for this discussion", folder.FullName);
            var calls = new List<(DiscussionMember Agent, string Prompt, Guid Chat)>();
            view = new DiscussionWindow(store, async (agent, prompt, target, stream, _, _) =>
            {
                if (agent == DiscussionMember.Codex && target.CodexChatId == Guid.Empty)
                {
                    var pending = Assert.IsType<DecisionRoute>(stream.DecisionAudience?.Codex);
                    Assert.True(await view!.BindDesktopChatAsync(target, created, pending));
                }
                if (stream.BeforeDispatch is { } dispatch) await dispatch();
                var chat = agent == DiscussionMember.Codex ? target.CodexChatId : target.Claude!.Id;
                calls.Add((agent, prompt, chat));
                return prompt.Contains("Choose before Codex joins", StringComparison.Ordinal)
                    ? "Boss: Decision needed: Continue with the new chat?\nOption: Continue together\nOption: Wait"
                    : "Recorded.";
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                CurrentAgentProfile = (_, agent) => agent == DiscussionMember.Codex ? codexProfile : "claude-profile",
                PreciseDeliveryStages = true,
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            var active = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            var editor = Assert.Single(view.GetLogicalDescendants().OfType<TextBox>(), box => box.AcceptsReturn && box.IsEffectivelyVisible);
            void Send(string text)
            {
                editor.Text = text;
                WaitForButton(view, "Send").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            }

            ClickDecisionButton(view, "Claude");
            ClickDecisionButton(view, "Discuss together");
            Send("Choose before Codex joins");
            PumpUntil(() => !view.IsRunning && active.Messages.Any(message => message.Decision is not null));
            Pump(view.PendingSaves);
            var saved = store.ReadRoom(room.Id);
            Assert.Equal(Guid.Empty, saved.CodexChatId);
            var id = Assert.IsType<Guid>(saved.NewCodexBindingId);
            Assert.Equal(new DecisionRoute(Guid.Empty, true, codexProfile, id, folder.FullName),
                Assert.Single(saved.Messages, message => message.Decision is not null).Decision!.Audience!.Codex);
            Assert.Equal(DiscussionMember.Claude, Assert.Single(calls).Agent);

            active.NewCodexBindingId = Guid.NewGuid();
            ClickDecisionButton(view, "Continue together");
            Assert.Single(calls);
            Assert.DoesNotContain(active.Messages, message => message.ResolvesDecision is not null);
            active.NewCodexBindingId = id;

            if (bindFirst)
            {
                ClickDecisionButton(view, "Codex");
                ClickDecisionButton(view, "Reply to me");
                Send("Open the selected Desktop chat");
                PumpUntil(() => !view.IsRunning && active.CodexChatId == created.Id);
            }

            ClickDecisionButton(view, "Continue together");
            PumpUntil(() => !view.IsRunning && calls.Count(call => call.Prompt.Contains("Decision on", StringComparison.Ordinal)) == 2);
            Pump(view.PendingSaves);
            var replies = calls.Where(call => call.Prompt.Contains("Decision on", StringComparison.Ordinal)).ToArray();
            Assert.Equal(created.Id, Assert.Single(replies, call => call.Agent == DiscussionMember.Codex).Chat);
            Assert.Equal(room.Claude!.Id, Assert.Single(replies, call => call.Agent == DiscussionMember.Claude).Chat);
            var after = store.ReadRoom(room.Id);
            var expected = new DecisionRoute(created.Id, true, codexProfile);
            Assert.Equal(expected, Assert.Single(after.Messages, message => message.Decision is not null).Decision!.Audience!.Codex);
            var resolution = Assert.Single(after.Messages, message => message.ResolvesDecision is not null);
            Assert.Equal(expected, resolution.DecisionAudience!.Codex);
            Assert.Equal(DeliveryRecipients.None, resolution.PendingFor | resolution.UnconfirmedFor | resolution.NotSentTo);
        }
        finally
        {
            if (view is not null) { Pump(view.StopAndSaveAsync()); view.DisposeWorkbench(); }
            window.Close();
            DeleteClosedWorkspace(folder);
        }
    }

    private static void VerifyRetryDecision()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-retry-decision-");
        var window = new Window { Width = 1000, Height = 700 };
        DiscussionWindow? view = null;
        try
        {
            const string choice = "Decision on “Which check?”: Run the tests";
            var store = new DiscussionStore(folder.FullName);
            var room = store.Create(new ClaudeChat(Guid.NewGuid(), folder.FullName, "Other Claude chat"));
            var originalCodex = Guid.NewGuid();
            var audience = new DecisionAudience(DeliveryRecipients.Codex | DeliveryRecipients.Claude,
                new(originalCodex, false, null), new(Guid.NewGuid(), false, "original-claude"));
            var postId = Guid.NewGuid();
            room.Messages.Add(new(DiscussionMember.Boss, null, choice, DateTimeOffset.Now,
                PostId: postId, ResolvesDecision: Guid.NewGuid(), NotSentTo: DeliveryRecipients.Codex, DecisionAudience: audience));
            store.Save(room);

            var calls = new List<(DiscussionMember Agent, Guid Chat)>();
            view = new DiscussionWindow(store, (agent, _, target, _, _, _) =>
            {
                calls.Add((agent, target.CodexChatId));
                return Task.FromResult<string?>("Recorded.");
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            var active = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            var row = HoverMessage(view, window, choice);
            var retry = WaitForButton(row, "Send only to the original chats that did not receive this decision");
            void ClickRetry() => retry.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            ClickRetry();
            Assert.Empty(calls);
            Assert.Equal(DeliveryRecipients.Codex, Assert.Single(active.Messages).NotSentTo);

            active.CodexChatId = originalCodex;
            ClickRetry();
            PumpUntil(() => !view.IsRunning && calls.Count == 1);
            Pump(view.PendingSaves);
            Assert.Equal((DiscussionMember.Codex, originalCodex), Assert.Single(calls));
            var saved = Assert.Single(store.ReadRoom(room.Id).Messages, message => message.ResolvesDecision is not null);
            Assert.Equal(postId, saved.PostId);
            Assert.Equal(audience, saved.DecisionAudience);
            Assert.Equal(DeliveryRecipients.None, saved.PendingFor | saved.UnconfirmedFor | saved.NotSentTo);
        }
        finally
        {
            if (view is not null) { Pump(view.StopAndSaveAsync()); view.DisposeWorkbench(); }
            window.Close();
            DeleteClosedWorkspace(folder);
        }
    }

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
