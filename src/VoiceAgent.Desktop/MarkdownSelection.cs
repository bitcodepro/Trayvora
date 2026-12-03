using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.VisualTree;

namespace VoiceAgent.Desktop;

internal sealed partial class MarkdownView
{
    private sealed record SelectionPart(SelectableTextBlock Block, string Text);
    private SelectionPart[] _selectable = [];
    private IPointer? _selectionPointer;
    private int _startPart = -1;
    private int _startCharacter;
    private bool _draggedAcrossParts;
    private string? _acrossText;
    private string? _deferredText;

    internal string? SelectedExcerpt => Nonempty(_selectBox?.SelectedText) ?? _acrossText ??
        Nonempty(SelectableParts().FirstOrDefault(part => part.Block.IsFocused)?.Block.SelectedText);

    private static string? Nonempty(string? text) => string.IsNullOrEmpty(text) ? null : text;

    private IEnumerable<SelectionPart> SelectableParts() => this.GetVisualDescendants().OfType<SelectableTextBlock>()
        .Where(block => block.IsEffectivelyVisible)
        .Select(block => new SelectionPart(block, (block.Inlines is { Count: > 0 } inlines ? inlines.Text : block.Text) ?? ""))
        .Where(part => part.Text.Length > 0);

    private void AttachFormattedSelection()
    {
        AddHandler(PointerPressedEvent, (_, args) =>
        {
            if (Selecting || args.GetCurrentPoint(this).Properties.PointerUpdateKind != PointerUpdateKind.LeftButtonPressed ||
                args.Source is not Visual source) return;
            ClearFormattedSelection(flush: false);
            var block = source as SelectableTextBlock ?? source.GetVisualAncestors().OfType<SelectableTextBlock>().FirstOrDefault();
            _selectable = SelectableParts().ToArray();
            _startPart = Array.FindIndex(_selectable, part => ReferenceEquals(part.Block, block));
            if (_startPart < 0) return;
            _startCharacter = CharacterAt(_selectable[_startPart], args);
            _selectionPointer = args.Pointer;
        }, RoutingStrategies.Tunnel);

        AddHandler(PointerMovedEvent, (_, args) =>
        {
            if (_startPart < 0 || args.Pointer != _selectionPointer || !args.GetCurrentPoint(this).Properties.IsLeftButtonPressed) return;
            var endPart = NearestPart(args);
            if (endPart == _startPart && !_draggedAcrossParts) return;
            var end = CharacterAt(_selectable[endPart], args);
            if (!_draggedAcrossParts)
            {
                _draggedAcrossParts = true;
                if (!IsKeyboardFocusWithin) _selectable[_startPart].Block.Focus(NavigationMethod.Pointer);
                args.Pointer.Capture(this);
            }
            SelectRange(endPart, end);
            args.Handled = true;
        }, RoutingStrategies.Tunnel, handledEventsToo: true);

        AddHandler(PointerReleasedEvent, (_, args) =>
        {
            if (args.Pointer != _selectionPointer || args.InitialPressMouseButton != MouseButton.Left) return;
            _selectionPointer = null;
            _startPart = -1;
            if (_draggedAcrossParts)
            {
                args.Pointer.Capture(null);
                args.Handled = true;
            }
            if (_acrossText is null) ClearFormattedSelection();
        }, RoutingStrategies.Tunnel, handledEventsToo: true);

        AddHandler(KeyDownEvent, async (_, args) =>
        {
            if (_acrossText is not { } selection) return;
            if (args.Key == Key.Escape)
            {
                ClearFormattedSelection();
                args.Handled = true;
            }
            else if (args.KeyModifiers == KeyModifiers.Control && args.Key is Key.C or Key.Insert &&
                TopLevel.GetTopLevel(this)?.Clipboard is { } clipboard)
            {
                args.Handled = true;
                await clipboard.SetTextAsync(selection);
            }
        }, RoutingStrategies.Tunnel);
        PointerCaptureLost += (_, args) =>
        {
            if (!ReferenceEquals(args.Source, this) || _selectionPointer is null) return;
            _selectionPointer = null;
            _startPart = -1;
            if (_acrossText is null) ClearFormattedSelection();
        };
    }

    private int NearestPart(PointerEventArgs args)
    {
        var nearest = _startPart;
        var distance = double.MaxValue;
        for (var index = 0; index < _selectable.Length; index++)
        {
            var block = _selectable[index].Block;
            var point = args.GetPosition(block);
            var x = Math.Max(0, Math.Max(-point.X, point.X - block.Bounds.Width));
            var y = Math.Max(0, Math.Max(-point.Y, point.Y - block.Bounds.Height));
            var squared = x * x + y * y;
            if (squared >= distance) continue;
            nearest = index;
            distance = squared;
        }
        return nearest;
    }

    private static int CharacterAt(SelectionPart part, PointerEventArgs args)
    {
        var position = args.GetPosition(part.Block);
        var padding = part.Block.Padding;
        var hit = part.Block.TextLayout.HitTestPoint(new Point(position.X - padding.Left, position.Y - padding.Top));
        return Math.Clamp(hit.TextPosition, 0, part.Text.Length);
    }

    private void SelectRange(int endPart, int end)
    {
        var (first, from, last, to) = _startPart < endPart || _startPart == endPart && _startCharacter <= end
            ? (_startPart, _startCharacter, endPart, end)
            : (endPart, end, _startPart, _startCharacter);
        var selected = new List<string>();
        for (var index = 0; index < _selectable.Length; index++)
        {
            var part = _selectable[index];
            var start = index == first ? from : 0;
            var finish = index == last ? to : part.Text.Length;
            part.Block.SelectionStart = index >= first && index <= last ? start : 0;
            part.Block.SelectionEnd = index >= first && index <= last ? finish : 0;
            if (index >= first && index <= last) selected.Add(part.Text[start..finish]);
        }
        _acrossText = Nonempty(string.Join("\n", selected));
    }

    private void ClearFormattedSelection(bool flush = true)
    {
        if (_draggedAcrossParts)
            foreach (var part in _selectable) part.Block.SelectionStart = part.Block.SelectionEnd = 0;
        _draggedAcrossParts = false;
        _acrossText = null;
        _selectionPointer = null;
        _startPart = -1;
        _selectable = [];
        if (!flush || _deferredText is not { } latest) return;
        _deferredText = null;
        Show(latest);
    }
}
