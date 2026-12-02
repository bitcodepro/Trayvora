using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;

namespace VoiceAgent.Desktop;

internal sealed partial class DiscussionWindow
{
    internal sealed record AgentAccountRoute(DiscussionMember Agent, bool Desktop, string? Profile);
    private sealed record AgentPresenceButton(Button Button, Border Dot, TextBlock State);
    private static readonly DiscussionMember[] Agents = [DiscussionMember.Codex, DiscussionMember.Claude];
    private readonly Dictionary<DiscussionMember, AgentPresenceButton> _presence = [];
    private readonly Dictionary<AgentAccountRoute, AccountStatus> _accountsByRoute = [];
    private readonly HashSet<AgentAccountRoute> _pendingAccountChecks = [];
    private readonly DispatcherTimer _presenceTimer = new() { Interval = TimeSpan.FromSeconds(30) };

    internal Func<AgentAccountRoute, CancellationToken, Task<AccountStatus>>? CheckAgentAccount { get; set; }
    internal event Action? AgentSignInRequested;

    private AgentAccountRoute? AccountRoute(DiscussionMember member)
    {
        if (_room is not { } room || member == DiscussionMember.Claude && room.Claude is null) return null;
        return new(member, member == DiscussionMember.Codex && room.CodexDesktop, CurrentAgentProfile?.Invoke(room, member));
    }

    private Control BuildAgentPresence()
    {
        var participants = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 4, VerticalAlignment = VerticalAlignment.Center };
        foreach (var member in Agents)
        {
            var dot = TrayvoraTheme.Dot(TrayvoraTheme.Muted, 7);
            var state = TrayvoraTheme.Hint("Status unknown");
            var button = new Button
            {
                Content = TrayvoraTheme.Row(dot, TrayvoraTheme.Hint(DisplayName(member)), state),
                Padding = new Thickness(4, 2), MinHeight = 0,
                VerticalAlignment = VerticalAlignment.Center,
            };
            TrayvoraTheme.Ghost(button);
            button.Click += (_, _) =>
            {
                if (AccountRoute(member) is { Desktop: false } route && _accountsByRoute.GetValueOrDefault(route)?.NeedsLogin == true)
                    AgentSignInRequested?.Invoke();
                else RefreshAgentPresence(force: true);
            };
            _presence[member] = new(button, dot, state);
            participants.Children.Add(button);
        }
        UpdateAgentPresence();
        return participants;
    }

    private void TrackAgentPresence()
    {
        _presenceTimer.Tick += (_, _) => RefreshAgentPresence(force: true);
        AttachedToVisualTree += (_, _) =>
        {
            _presenceTimer.Start();
            RefreshAgentPresence(force: true);
        };
        DetachedFromVisualTree += (_, _) => _presenceTimer.Stop();
        PropertyChanged += (_, args) =>
        {
            if (args.Property == IsVisibleProperty && IsVisible) RefreshAgentPresence(force: true);
        };
    }

    internal void RefreshAgentPresence(bool force = false)
    {
        if (IsEffectivelyVisible && CheckAgentAccount is { } check)
        {
            foreach (var member in Agents)
            {
                if (AccountRoute(member) is not { } route || CurrentRun?.Live.ContainsKey(member) == true ||
                    !force && _accountsByRoute.ContainsKey(route) || !_pendingAccountChecks.Add(route)) continue;
                _ = RefreshAsync(route, check);
            }
        }
        UpdateAgentPresence();
    }

    private async Task RefreshAsync(AgentAccountRoute route, Func<AgentAccountRoute, CancellationToken, Task<AccountStatus>> check)
    {
        AccountStatus status;
        try
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            status = await check(route, timeout.Token);
        }
        catch (FileNotFoundException) { status = new(false, "Agent executable was not found.", Available: false); }
        catch (Exception error) when (error is IOException or InvalidDataException or TimeoutException or
            System.Text.Json.JsonException or System.ComponentModel.Win32Exception or OperationCanceledException or InvalidOperationException)
        { status = new(false, "Could not check sign-in status."); }

        _pendingAccountChecks.Remove(route);
        if (AccountRoute(route.Agent) != route) return;
        if (_accountsByRoute.Count >= 16) _accountsByRoute.Clear();
        _accountsByRoute[route] = status;
        UpdateAgentPresence();
    }

    private void UpdateAgentPresence()
    {
        foreach (var (member, item) in _presence)
        {
            var route = AccountRoute(member);
            var status = route is null ? null : _accountsByRoute.GetValueOrDefault(route);
            var (text, color, detail) = CurrentRun?.Live.ContainsKey(member) == true
                ? ("answering…", TrayvoraTheme.Warning, "The agent is working.")
                : _room is null ? ("No discussion", TrayvoraTheme.Muted, "Open a discussion.")
                : route is null ? ("Choose a chat", TrayvoraTheme.Muted, "Choose a Claude chat to use this agent.")
                : status is { SignedIn: true } ? ("ready", TrayvoraTheme.Success, "The selected profile is signed in. Click to recheck.")
                : status is { NeedsLogin: true } ? ("Sign-in required", TrayvoraTheme.Warning,
                    route.Desktop ? "Sign in in Codex Desktop, then click to recheck." : "Open account settings to sign in.")
                : status is { Available: false } ? ("Not available", TrayvoraTheme.Danger, status.Summary)
                : _pendingAccountChecks.Contains(route) ? ("Checking…", TrayvoraTheme.Muted, "Checking the selected profile.")
                : ("Status unknown", TrayvoraTheme.Muted, status?.Summary ?? "Click to check the selected profile.");
            item.Dot.Background = color;
            item.State.Text = UiLanguage.T(text);
            ToolTip.SetTip(item.Button, UiLanguage.T(detail));
            Avalonia.Automation.AutomationProperties.SetName(item.Button, $"{DisplayName(member)} {UiLanguage.T(text)}");
        }
    }
}
