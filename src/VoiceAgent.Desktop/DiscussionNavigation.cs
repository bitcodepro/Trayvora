using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;

namespace VoiceAgent.Desktop;

internal sealed partial class DiscussionWindow
{
    private DateTimeOffset? _visitBaseline;
    private Window? _visitWindow;
    private bool _viewActive;
    private bool ViewingChat => IsEffectivelyVisible && _visitWindow is { IsActive: true };

    private void TrackVisits()
    {
        AttachedToVisualTree += (_, _) =>
        {
            _visitWindow = TopLevel.GetTopLevel(this) as Window;
            if (_visitWindow is not null)
            {
                _visitWindow.Activated += VisitChanged;
                _visitWindow.Deactivated += VisitChanged;
            }
            VisitChanged(this, EventArgs.Empty);
        };
        DetachedFromVisualTree += (_, _) =>
        {
            if (_visitWindow is not null)
            {
                _visitWindow.Activated -= VisitChanged;
                _visitWindow.Deactivated -= VisitChanged;
            }
            _visitWindow = null;
            _viewActive = false;
        };
        PropertyChanged += (_, e) =>
        {
            if (e.Property == IsVisibleProperty) VisitChanged(this, EventArgs.Empty);
        };
    }

    private void VisitChanged(object? sender, EventArgs args)
    {
        var active = ViewingChat;
        if (active == _viewActive) return;
        _viewActive = active;
        if (active && _room is { } room) StartVisit(room);
    }

    private void StartVisit(DiscussionRoom? room)
    {
        HidePanel();
        _contextBar.Children.Clear();
        _contextBar.IsVisible = room is { } current && (current.Messages.Count > 0 || current.ParentRoom.HasValue);
        if (room is null) return;
        _visitBaseline = room.LastViewed;
        var brief = TrayvoraTheme.Chip("Shared brief");
        brief.Click += (_, _) => { if (_contextPage == "brief") HidePanel(); else ShowBrief(room); };
        var catchUp = TrayvoraTheme.Chip("Since you left");
        catchUp.Click += (_, _) => { if (_contextPage == "catchup") HidePanel(); else ShowCatchUp(room); };
        var buttons = TrayvoraTheme.Row(brief, catchUp);
        if (room.ParentRoom.HasValue)
        {
            var back = TrayvoraTheme.Chip("Back to task");
            back.Click += async (_, _) => await ReturnFromAsideAsync(null);
            buttons.Children.Add(back);
        }
        _contextBar.Children.Add(buttons);
        _contextBar.Children.Add(_contextBody);
        if (ViewingChat)
        {
            if (room.LastViewed.HasValue && Highlights(room, room.LastViewed).Any()) ShowCatchUp(room);
            room.LastViewed = DateTimeOffset.UtcNow;
            _ = Persist(room);
        }
    }

    internal static IEnumerable<(DiscussionMessage Message, string Label)> Highlights(DiscussionRoom room, DateTimeOffset? since)
    {
        if (since is null) yield break;
        foreach (var message in room.Messages.Where(m => (m.ActivityAt ?? m.Time) > since))
        {
            var text = message.Text.ReplaceLineEndings(" ").Trim();
            var prefix = message.Decision is not null ? "Decision requested" : message.ResolvesDecision.HasValue ? "Decision recorded"
                : message.Failed ? "Failed" : message.Interrupted ? "Interrupted"
                : message.Final ? "Final answer" : message.To == DiscussionMember.Boss && text.EndsWith('?') ? "Question for you"
                : message.Sender != DiscussionMember.Boss ? $"To {DisplayName(message.To ?? DiscussionMember.Boss)}" : "Message";
            yield return (message, $"{DisplayName(message.Sender)} · {prefix} · {text[..Math.Min(text.Length, 120)]}");
            if (message.WorkLog is null) continue;
            foreach (var line in message.WorkLog.Split('\n').Where(IsHighlight).Distinct())
                yield return (message, line[..Math.Min(line.Length, 170)]);
        }
    }

    private static bool IsHighlight(string line) => new[] { "failed", "error", "file change", "edit ·", "write ·" }
        .Any(key => line.Contains(key, StringComparison.OrdinalIgnoreCase));

    private void ShowCatchUp(DiscussionRoom room)
    {
        var panel = new StackPanel { Spacing = 3 };
        var highlights = Highlights(room, _visitBaseline).ToList();
        foreach (var (message, label) in highlights.TakeLast(40))
        {
            var jump = TrayvoraTheme.Chip(label);
            jump.Click += (_, _) => JumpTo(room, message);
            panel.Children.Add(jump);
        }
        if (highlights.Count > 40) panel.Children.Insert(0, TrayvoraTheme.Hint($"Showing the latest 40 of {highlights.Count} updates"));
        if (highlights.Count == 0) panel.Children.Add(TrayvoraTheme.Hint("No new discussion activity since your last visit."));
        ShowPanel("catchup", new ScrollViewer { Content = panel, MaxHeight = 150 });
    }

    private void JumpTo(DiscussionRoom room, DiscussionMessage message)
    {
        if (!ReferenceEquals(room, _room)) return;
        var index = room.Messages.IndexOf(message);
        if (index < 0) return;
        while (index < _shownFrom) ShowEarlier();
        HidePanel();
        if (_rendered.TryGetValue(message, out var row)) Dispatcher.UIThread.Post(() => row.BringIntoView(), DispatcherPriority.Loaded);
    }

    private async Task OpenAsideAsync(DiscussionMessage source, DiscussionMember target)
    {
        if (_room is not { } parent || !Ready(parent, [target])) return;
        var branch = new DiscussionRoom
        {
            ParentRoom = parent.Id, AsideAgent = target, Title = DiscussionStore.TitleFrom("Aside · " + parent.Title),
            Claude = parent.Claude is { } claude ? new ClaudeChat(Guid.NewGuid(), claude.Workspace, "New Claude chat · Aside") : null,
            ClaudeModel = parent.ClaudeModel, ClaudeEffort = parent.ClaudeEffort, ClaudePermissions = ClaudePermissions.Ask,
            Brief = parent.Brief, BriefVersion = parent.BriefVersion,
        };
        if (parent.CodexDesktop && WorkspaceFor(parent, DiscussionMember.Codex) is { } workspace)
        {
            branch.CodexDesktop = true;
            branch.NewCodexFolder = workspace;
            branch.NewCodexBindingId = Guid.NewGuid();
        }
        else branch.CodexChatId = branch.Id;
        var quote = $"Side question about this message from {DisplayName(source.Sender)}:\n\n{source.Text}\n\nMy question: ";
        branch.Draft = new(quote, [], target == DiscussionMember.Claude ? DiscussionTarget.Claude : DiscussionTarget.Codex, false, false);
        if (!await Persist(branch)) return;
        _items.Insert(0, branch);
        if (ReferenceEquals(_room, parent))
        {
            Open(branch);
            _editor.CaretIndex = _editor.Text?.Length ?? 0;
            _editor.Focus();
        }
        RefreshList();
    }

    private async Task ReturnFromAsideAsync(DiscussionMessage? answer)
    {
        if (_room is not { ParentRoom: { } parent } aside) return;
        if (_items.FirstOrDefault(room => room.Id == parent) is not { } row)
        {
            _status.Text = "The parent discussion has been deleted.";
            return;
        }
        await OpenSavedAsync(row);
        if (_room?.Id != parent || answer is null) return;
        ComposeContext(aside.AsideAgent ?? answer.Sender, $"From side discussion “{aside.Title}” · {DisplayName(answer.Sender)}:\n{answer.Text}\n\n");
    }

    private Control DiffCard(DiffComment diff)
    {
        var version = TrayvoraTheme.Hint("Saved selection · " + diff.Label);
        var snapshot = new SelectableTextBlock { Text = diff.Excerpt, TextWrapping = TextWrapping.Wrap, MaxWidth = 700 };
        var panel = new Expander { Header = version, Content = new ScrollViewer { Content = snapshot, MaxHeight = 180 } };
        panel.Expanding += async (_, _) =>
        {
            try
            {
                var current = await FileDiff.ReadAsync(diff.Path, diff.Workspace, CancellationToken.None);
                version.Text = (DiffComment.Fingerprint(current) == diff.Revision ? "Current revision · " : "Earlier revision · ") + diff.Label;
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or InvalidOperationException or ArgumentException or OperationCanceledException or System.ComponentModel.Win32Exception)
            {
                version.Text = "Current revision unavailable · " + diff.Label;
            }
        };
        return panel;
    }
}
