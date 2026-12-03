using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using Avalonia.VisualTree;

namespace VoiceAgent.Desktop;

internal sealed partial class MarkdownView
{
    private sealed record SelectionPart(SelectableTextBlock Block, string Text);
    private readonly record struct SelectionRange(int First, int From, int Last, int To);
    private SelectionPart[] _selectable = [];
    private IPointer? _selectionPointer;
    private int _startPart = -1;
    private int _startCharacter;
    private bool _draggedAcrossParts;
    private string? _acrossText;
    private SelectionRange? _range;

    internal string? SelectedExcerpt => Nonempty(_selectBox?.SelectedText) ?? _acrossText ??
        Nonempty(SelectableParts().FirstOrDefault(part => part.Block.IsFocused)?.Block.SelectedText);

    private static string? Nonempty(string? text) => string.IsNullOrEmpty(text) ? null : text;

    private IEnumerable<SelectionPart> SelectableParts() => this.GetLogicalDescendants().OfType<SelectableTextBlock>()
        .Where(block => block.IsEffectivelyVisible)
        .Select(block => new SelectionPart(block, (block.Inlines is { Count: > 0 } inlines ? inlines.Text : block.Text) ?? ""))
        .Where(part => part.Text.Length > 0);

    private void AttachFormattedSelection()
    {
        AddHandler(PointerPressedEvent, (_, args) =>
        {
            if (Selecting || args.GetCurrentPoint(this).Properties.PointerUpdateKind != PointerUpdateKind.LeftButtonPressed ||
                args.Source is not Visual source) return;
            ClearFormattedSelection();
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
            StopSelectionGesture();
            if (_draggedAcrossParts) args.Handled = true;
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
            else if (args.KeyModifiers == KeyModifiers.Control && args.Key is Key.C or Key.Insert)
            {
                args.Handled = true;
                var copying = new RoutedEventArgs(SelectableTextBlock.CopyingToClipboardEvent);
                RaiseEvent(copying);
                if (!copying.Handled && TopLevel.GetTopLevel(this)?.Clipboard is { } clipboard)
                    await clipboard.SetTextAsync(selection);
            }
        }, RoutingStrategies.Tunnel);
        PointerCaptureLost += (_, args) =>
        {
            if (!ReferenceEquals(args.Source, this) || _selectionPointer is null) return;
            StopSelectionGesture();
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
        var range = _startPart < endPart || _startPart == endPart && _startCharacter <= end
            ? new SelectionRange(_startPart, _startCharacter, endPart, end)
            : new SelectionRange(endPart, end, _startPart, _startCharacter);
        _range = range;
        _acrossText = TextInRange(range);
        PaintSelection(range);
    }

    private string? TextInRange(SelectionRange range)
    {
        if (range.Last >= _selectable.Length || range.From > _selectable[range.First].Text.Length ||
            range.To > _selectable[range.Last].Text.Length) return null;
        var selected = new List<string>();
        for (var index = range.First; index <= range.Last; index++)
        {
            var text = _selectable[index].Text;
            var start = index == range.First ? range.From : 0;
            var end = index == range.Last ? range.To : text.Length;
            selected.Add(text[start..end]);
        }
        return Nonempty(string.Join("\n", selected));
    }

    private void PaintSelection(SelectionRange? range)
    {
        for (var index = 0; index < _selectable.Length; index++)
        {
            var part = _selectable[index];
            if (range is { } selected && index >= selected.First && index <= selected.Last)
            {
                part.Block.SelectionStart = index == selected.First ? selected.From : 0;
                part.Block.SelectionEnd = index == selected.Last ? selected.To : part.Text.Length;
            }
            else part.Block.SelectionStart = part.Block.SelectionEnd = 0;
        }
    }

    private void RefreshFormattedSelection(bool appended)
    {
        if (_selectionPointer is null && _range is null) return;
        var previous = _selectable;
        _selectable = SelectableParts().ToArray();

        if (_selectionPointer is not null &&
            (!appended || _startPart >= _selectable.Length || !_selectable[_startPart].Text.StartsWith(previous[_startPart].Text, StringComparison.Ordinal)))
            StopSelectionGesture();

        if (_range is not { } range) return;
        // The same coordinates must still select the same text. If a Markdown reparse moved the text,
        // keep the original copy payload and remove any misleading highlight.
        if (!appended || TextInRange(range) != _acrossText) _range = null;
        PaintSelection(_range);
    }

    private void StopSelectionGesture()
    {
        var pointer = _selectionPointer;
        _selectionPointer = null;
        _startPart = -1;
        if (pointer?.Captured == this) pointer.Capture(null);
    }

    private void ClearFormattedSelection()
    {
        if (_range is not null) PaintSelection(null);
        _draggedAcrossParts = false;
        _acrossText = null;
        _range = null;
        StopSelectionGesture();
        _selectable = [];
    }
}
