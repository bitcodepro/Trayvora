
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

internal sealed partial class DiscussionWindow
{
    private AgentActivityPanel? ActivityFor(DiscussionMessage message)
    {
        if (message.Trace is null && string.IsNullOrEmpty(message.WorkLog)) return null;
        var panel = new AgentActivityPanel(expanded: false);
        panel.Update(message.Trace, message.WorkLog);
        var ask = TrayvoraTheme.Chip("Ask about selected step");
        ask.IsVisible = panel.LastStep is not null;
        panel.BindAsk(ask, selected =>
        {
            if ((selected ?? panel.LastStep) is { } step)
                ComposeContext(message.Sender, $"Regarding this {message.Sender} step:\n{step}\n\n");
        });
        panel.AddAction(ask);
        return panel;
    }

    private sealed class AgentActivityPanel : Expander
    {
        private readonly StackPanel _content = new() { Spacing = 5 };
        private readonly StackPanel _items = new() { Spacing = 3 };
        private readonly Dictionary<int, ActivityRow> _rows = [];
        private AgentTrace? _trace;
        private SelectableTextBlock? _savedLog;

        protected override Type StyleKeyOverride => typeof(Expander);
        private string? SelectedStep => _savedLog is { SelectedText.Length: > 0 } saved ? saved.SelectedText
            : _rows.Values.Where(row => !row.IsReasoning).Select(row => row.SelectedStep)
                .FirstOrDefault(text => !string.IsNullOrWhiteSpace(text));
        public bool HasSelection => IsExpanded && (_savedLog is { SelectedText.Length: > 0 } || _rows.Values.Any(row => row.HasSelection));
        public string? LastStep => _trace?.Entries.LastOrDefault(item => !item.IsReasoning)?.Label
            ?? _savedLog?.Text?.Split('\n').LastOrDefault();

        public AgentActivityPanel(bool expanded)
        {
            Header = "Activity";
            IsExpanded = expanded;
            IsVisible = false;
            HorizontalAlignment = HorizontalAlignment.Stretch;
            MaxWidth = 704;
            Classes.Add("agent-activity");
            _content.Children.Add(_items);
            Content = new Border
            {
                BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(2, 0, 0, 0),
                Padding = new Thickness(9, 2, 5, 5), Child = _content,
            };
        }

        public void BindAsk(Button button, Action<string?> ask)
        {
            string? selectionBeforeFocus = null;
            // A selectable text block clears its selection when the button takes focus.
            button.GettingFocus += (_, _) => selectionBeforeFocus = SelectedStep;
            button.LostFocus += (_, _) => selectionBeforeFocus = null;
            button.Click += (_, _) =>
            {
                var step = SelectedStep ?? selectionBeforeFocus;
                selectionBeforeFocus = null;
                ask(step);
            };
        }

        public void AddAction(Button action)
        {
            action.HorizontalAlignment = HorizontalAlignment.Left;
            _content.Children.Add(action);
        }

        public void Update(AgentTrace? trace, string? savedLog = null)
        {
            if (ReferenceEquals(trace, _trace) && savedLog is null) return;
            _trace = trace;
            IsVisible = trace is not null || !string.IsNullOrEmpty(savedLog);
            if (trace is null)
            {
                _rows.Clear();
                _items.Children.Clear();
                if (!string.IsNullOrEmpty(savedLog))
                {
                    _savedLog = ActivityText(savedLog);
                    _items.Children.Add(_savedLog);
                }
                return;
            }

            var seen = trace.Entries.Select(step => step.Order).ToHashSet();
            foreach (var order in _rows.Keys.Where(order => !seen.Contains(order)).ToArray())
            {
                _items.Children.Remove(_rows[order]);
                _rows.Remove(order);
            }

            for (var index = 0; index < trace.Entries.Count; index++)
            {
                var entry = trace.Entries[index];
                if (!_rows.TryGetValue(entry.Order, out var row))
                {
                    _rows.Add(entry.Order, row = new ActivityRow(entry.IsReasoning));
                    _items.Children.Insert(index, row);
                }
                row.Update(entry);
            }
        }

        private static SelectableTextBlock ActivityText(string? text = null) => new()
        {
            Text = text, FontSize = 12, LineHeight = 17, TextWrapping = TextWrapping.Wrap,
            Foreground = TrayvoraTheme.Muted,
        };

        private sealed class ActivityRow : StackPanel
        {
            private readonly SelectableTextBlock _title = ActivityText();
            private readonly SelectableTextBlock _diagnostic = ActivityText();
            private readonly Expander _details;
            private ReplyStream.WorkStep? _step;
            public bool IsReasoning { get; }
            public string? SelectedStep => _details.IsVisible && _details.IsExpanded && !string.IsNullOrWhiteSpace(_diagnostic.SelectedText)
                ? _title.Text : _title.SelectedText;
            public bool HasSelection => !string.IsNullOrEmpty(_title.SelectedText) ||
                _details.IsExpanded && !string.IsNullOrEmpty(_diagnostic.SelectedText);

            public ActivityRow(bool reasoning)
            {
                IsReasoning = reasoning;
                Spacing = 2;
                _details = new Expander
                {
                    Header = reasoning ? "Reasoning summary" : "Tool details",
                    IsExpanded = reasoning, Classes = { "agent-activity" },
                    Content = _diagnostic,
                };
                _diagnostic.Foreground = TrayvoraTheme.Text;
                if (reasoning)
                {
                    ToolTip.SetTip(_details, "Summary supplied by the agent.");
                    Children.Add(_details);
                }
                else
                {
                    _diagnostic.Classes.Add("code");
                    ToolTip.SetTip(_details, "Command and error details reported by the agent.");
                    Children.AddRange([_title, _details]);
                }
            }

            public void Update(ReplyStream.WorkStep step)
            {
                if (_step == step) return;
                if (IsReasoning)
                {
                    _diagnostic.Text = step.Label;
                }
                else
                {
                    var failed = step.State is "failed" or "declined";
                    _title.Text = step.State is null ? step.Label : $"{step.Label} · {step.State}";
                    _title.Foreground = failed ? TrayvoraTheme.Danger : TrayvoraTheme.Muted;
                    var failure = step.Failure ?? (failed ? "No error output was reported." : null);
                    _diagnostic.Text = step.Command is null ? failure : failure is null ? step.Command : step.Command + "\n" + failure;
                    _details.IsVisible = _diagnostic.Text is not null;
                    if (failed && _step?.State is not ("failed" or "declined")) _details.IsExpanded = true;
                }
                _step = step;
            }
        }
    }
}
