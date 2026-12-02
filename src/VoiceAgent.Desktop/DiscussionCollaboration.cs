using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

internal sealed partial class DiscussionWindow
{
    private readonly StackPanel _contextBar = new() { Spacing = 4, Margin = new Thickness(20, 3) };
    private readonly StackPanel _contextBody = new() { IsVisible = false };
    private string? _contextPage;
    private const int BriefLimit = 3000;

    private static DiscussionMember OtherAgent(DiscussionMember agent) =>
        agent == DiscussionMember.Claude ? DiscussionMember.Codex : DiscussionMember.Claude;

    internal static string WithBrief(DiscussionRoom room, string text) =>
        room.BriefVersion == 0 ? text : $"Shared brief v{room.BriefVersion}:\n{(string.IsNullOrWhiteSpace(room.Brief) ? "(cleared)" : room.Brief)}\n\n{text}";

    private static Guid? BoundThread(DiscussionRoom room, DiscussionMember agent) =>
        agent == DiscussionMember.Claude ? room.Claude?.Id : room.CodexChatId;

    private void RecordBriefReceipt(DiscussionRoom room, DiscussionMember agent, int version, string? profile)
    {
        var receipt = new BriefReceipt(version, BoundThread(room, agent), profile);
        var previous = agent == DiscussionMember.Claude ? room.ClaudeBrief : room.CodexBrief;
        if (previous is not null && previous.Thread == receipt.Thread && previous.Profile == profile && previous.Version >= version) return;
        if (agent == DiscussionMember.Claude) room.ClaudeBrief = receipt;
        else room.CodexBrief = receipt;
        if (!room.IsDeleted) _ = Persist(room);
        if (ReferenceEquals(room, _room) && _contextPage == "brief") UpdateBriefReceipts(room);
    }

    private TextBlock? _briefReceipts;
    private void UpdateBriefReceipts(DiscussionRoom room)
    {
        string Status(DiscussionMember agent, BriefReceipt? receipt) =>
            receipt is not null && receipt.Thread == BoundThread(room, agent) && receipt.Profile == CurrentAgentProfile?.Invoke(room, agent)
                ? $"{agent} received v{receipt.Version}" : $"{agent} · awaiting delivery";
        if (_briefReceipts is not null) _briefReceipts.Text = Status(DiscussionMember.Codex, room.CodexBrief) + "     " + Status(DiscussionMember.Claude, room.ClaudeBrief);
    }

    private Task PinBriefAsync(DiscussionMessage message)
    {
        if (_room is not { } room) return Task.CompletedTask;
        var entry = $"{DisplayName(message.Sender)} · {message.Text}";
        var updated = string.IsNullOrEmpty(room.Brief) ? entry : room.Brief + "\n" + entry;
        if (updated.Length > BriefLimit)
        {
            ShowBrief(room);
            _status.Text = $"The shared brief holds {BriefLimit} characters. Add the relevant excerpt.";
            return Task.CompletedTask;
        }
        SetBrief(room, updated);
        ShowBrief(room);
        return Task.CompletedTask;
    }

    private void SetBrief(DiscussionRoom room, string text)
    {
        if ((room.Brief ?? "") == text) return;
        room.Brief = text;
        room.BriefVersion++;
        DraftChanged();
    }

    private void ShowPanel(string page, Control content)
    {
        _contextPage = page;
        _contextBody.Children.Clear();
        _contextBody.Children.Add(content);
        _contextBody.IsVisible = true;
    }

    private void HidePanel()
    {
        _contextBody.Children.Clear();
        _contextBody.IsVisible = false;
        _contextPage = null;
    }

    private void ShowBrief(DiscussionRoom room)
    {
        var editor = new TextBox { Text = room.Brief ?? "", MaxLength = BriefLimit, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap,
            MaxHeight = 100, PlaceholderText = "Shared goal, constraints and decisions for both agents" };
        var version = TrayvoraTheme.Hint($"Shared brief v{room.BriefVersion} · included with the next message");
        editor.TextChanged += (_, _) =>
        {
            if (!ReferenceEquals(room, _room)) return;
            SetBrief(room, editor.Text ?? "");
            version.Text = $"Shared brief v{room.BriefVersion} · included with the next message";
        };
        HidePanel();
        _briefReceipts = TrayvoraTheme.Hint("");
        UpdateBriefReceipts(room);
        ShowPanel("brief", new StackPanel { Spacing = 4, Children = { version, editor, _briefReceipts } });
    }

    private async Task RequestReviewAsync(DiscussionMessage source, DiscussionMember reviewer)
    {
        if (_room is not { } room || !Ready(room, [source.Sender, reviewer])) return;
        var revision = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(source.Text)))[..12];
        var prompt = $"Review {source.Sender}'s answer ({source.Time:O}, snapshot {revision}). Give concrete findings and evidence.\n\n{source.Text}";
        if (source.Diff is { } diff) prompt += "\n\n" + diff.Quote;
        var plan = new DiscussionPlan(source.Sender, reviewer, 0);
        var request = new DiscussionMessage(DiscussionMember.Boss, reviewer, prompt, DateTimeOffset.Now,
            DiscussWith: source.Sender, PostId: Guid.NewGuid(), PendingFor: RecipientFlag(reviewer), Diff: source.Diff);
        var post = new UserPost(request, Append(room, request));
        await RunAsync(room, [new Delivery(reviewer, DiscussionMember.Boss, prompt, null, Discuss: plan,
            Files: ComposerAttachments.FilesIn(source.Text, AttachmentsFolder(room)), Post: post)]);
    }

    private DecisionRoute? DecisionRouteFor(DiscussionRoom room, DiscussionMember agent) =>
        BoundThread(room, agent) is { } thread && thread != Guid.Empty
            ? new(thread, agent == DiscussionMember.Codex && room.CodexDesktop, CurrentAgentProfile?.Invoke(room, agent))
            : null;

    private bool DecisionAudienceMatches(DiscussionRoom room, DecisionAudience audience) =>
        DecisionAgents(audience.Recipients).All(agent =>
            audience.Route(agent) is { } expected && expected == DecisionRouteFor(room, agent));

    internal static DiscussionMember[] DecisionAgents(DiscussionMember author, DecisionRequest decision) =>
        DecisionAgents(decision.Audience?.Recipients ??
            (decision.Recipients == DeliveryRecipients.None ? RecipientFlag(author) : decision.Recipients));

    private static DiscussionMember[] DecisionAgents(DeliveryRecipients recipients)
    {
        return new[] { DiscussionMember.Codex, DiscussionMember.Claude }
            .Where(agent => recipients.HasFlag(RecipientFlag(agent))).ToArray();
    }

    private Control DecisionCard(DiscussionMessage request, DecisionRequest decision)
    {
        var panel = new StackPanel { Spacing = 4 };
        panel.Children.Add(TrayvoraTheme.Hint("Needs your decision"));
        if (_room is not { } room) return panel;
        if (room.Messages.Any(message => message.ResolvesDecision == decision.Id))
        {
            panel.Children.Add(TrayvoraTheme.Hint("Decision recorded"));
            return panel;
        }
        foreach (var option in decision.Options)
        {
            var choice = new Button { Content = new TextBlock { Text = option, TextWrapping = TextWrapping.Wrap }, HorizontalAlignment = HorizontalAlignment.Left };
            choice.Click += async (_, _) => await ResolveDecisionAsync(room, request, decision, option);
            panel.Children.Add(choice);
        }
        return panel;
    }

    private async Task ResolveDecisionAsync(DiscussionRoom room, DiscussionMessage request, DecisionRequest decision, string option)
    {
        var targets = DecisionAgents(request.Sender, decision);
        if (!ReferenceEquals(room, _room) || room.Messages.Any(message => message.ResolvesDecision == decision.Id) ||
            CurrentRun?.Cancel.IsCancellationRequested == true || targets.Length == 0) return;

        var audience = decision.Audience;
        if (audience is null && targets.Length == 1 && targets[0] == request.Sender &&
            request.ThreadId is { } thread && thread != Guid.Empty &&
            (request.DeliveryProfile is not null || CurrentAgentProfile?.Invoke(room, request.Sender) is null))
        {
            var route = new DecisionRoute(thread, request.DesktopThread, request.DeliveryProfile);
            audience = request.Sender == DiscussionMember.Codex
                ? new(DeliveryRecipients.Codex, route, null)
                : new(DeliveryRecipients.Claude, null, route);
        }
        if (audience is null || targets.Any(agent => audience.Route(agent) is null))
        {
            _status.Text = "The original chat or profile was not saved for this decision. Ask for the decision again.";
            return;
        }
        if (!DecisionAudienceMatches(room, audience))
        {
            _status.Text = "Select the original chats and profiles before replying to this decision.";
            return;
        }
        if (!Ready(room, targets)) return;
        var text = $"Decision on “{decision.Question}”: {option}";
        var pending = targets.Aggregate(DeliveryRecipients.None, (flags, agent) => flags | RecipientFlag(agent));
        var message = new DiscussionMessage(DiscussionMember.Boss, targets.Length == 1 ? targets[0] : null, text, DateTimeOffset.Now,
            ResolvesDecision: decision.Id, PendingFor: pending, PostId: Guid.NewGuid());
        var post = new UserPost(message, Append(room, message));
        RefreshTimeline(room);
        await RunAsync(room, targets.Select(agent =>
            new Delivery(agent, DiscussionMember.Boss, text, null, Post: post, DecisionReplyTo: audience)));
    }
}
