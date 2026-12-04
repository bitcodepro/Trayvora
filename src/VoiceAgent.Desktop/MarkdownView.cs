using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Markdig;
using Markdig.Extensions.Tables;
using Markdig.Extensions.TaskLists;
using Markdig.Syntax;
using Markdig.Syntax.Inlines;
using MarkdownInline = Markdig.Syntax.Inlines.Inline;

namespace VoiceAgent.Desktop;

/// <summary>
/// Shows an agent reply written in Markdown: headings, emphasis, lists, quotes, tables, links and code blocks
/// with a Copy button. Raw HTML is shown as text. Calling <see cref="Show"/> again with a longer text (a reply
/// that is still being written) rebuilds only the blocks that changed.
/// </summary>
internal sealed partial class MarkdownView : StackPanel
{
    private static readonly MarkdownPipeline Pipeline = new MarkdownPipelineBuilder()
        .UsePipeTables()
        .UseEmphasisExtras(Markdig.Extensions.EmphasisExtras.EmphasisExtraOptions.Strikethrough)
        .UseTaskLists()
        .UseAutoLinks()
        .DisableHtml()
        .Build();

    private static FontFamily Mono => Appearance.CodeFont;
    private static readonly FontFamily IconFont = new("Segoe Fluent Icons, Segoe MDL2 Assets");
    private static IBrush CodeBackground => TrayvoraTheme.RoleBrush("code-bg");
    private static IBrush CodeText => TrayvoraTheme.RoleBrush("code-text");
    private static IBrush InlineCodeText => TrayvoraTheme.RoleBrush("inline-code");
    private static readonly Cursor Hand = new(StandardCursorType.Hand);

    private const int MaxImages = 8;
    private readonly List<(string Source, Control Control, int Images)> _blocks = [];
    private readonly StackPanel _attachedImages = new() { Spacing = 6, IsVisible = false };
    private int _imageCount;
    private readonly double _baseSize;
    private double _size;
    private string? _text;

    /// <param name="fontSize">Reply text size when the user has not set an override.</param>
    public MarkdownView(double fontSize = Appearance.DefaultReplySize)
    {
        _baseSize = fontSize;
        _size = ThemedSize();
        Spacing = 8;
        AttachFormattedSelection();
        AttachedToVisualTree += (_, _) => { Appearance.Changed += Restyle; Restyle(); };
        DetachedFromVisualTree += (_, _) => Appearance.Changed -= Restyle;
    }

    private double ThemedSize() => Appearance.Look(AppearanceProfile.Replies).Size ?? _baseSize;

    /// <summary>Redraws with the new chat text size.</summary>
    private bool _plainByDefault;
    private TextLook? _chatLook;
    private TextLook? _codeLook;
    private void Restyle()
    {
        if (_plainByDefault != Appearance.Current.PlainReplies)
        {
            _plainByDefault = Appearance.Current.PlainReplies;
            if (Selecting != _plainByDefault) ToggleSelecting(focus: false);
        }
        var size = ThemedSize();
        var chat = Appearance.Look(AppearanceProfile.Replies);
        var code = Appearance.Look("code");
        if (size == _size && _chatLook == chat && _codeLook == code) return;
        _chatLook = chat;
        _codeLook = code;
        _size = size;
        if (_selectBox is { } selected)
        {
            selected.FontFamily = Appearance.Font(chat);
            selected.Foreground = Appearance.Brush(chat);
            selected.FontSize = size;
            selected.LineHeight = LineHeight(size);
        }
        var text = _text;
        ClearFormattedSelection();
        _text = null;
        Truncate(0);
        if (text is not null) Show(text);
    }

    /// <summary>Number of top-level blocks built by the last <see cref="Show"/> calls (for tests of incremental updates).</summary>
    internal int Rebuilt { get; private set; }

    private TextBox? _selectBox;
    private string? _plain;
    private string? _selectionSource;
    internal string CopyText => _plain ??= _text is { } source && OpenHtml is not null && IsHtmlDocument(source)
        ? source : ReadableText(_text ?? "");

    internal static string ReadableText(string text) => ReadableText(Markdown.Parse(text, Pipeline));

    private static string ReadableText(MarkdownDocument document)
    {
        using var writer = new StringWriter();
        var renderer = new Markdig.Renderers.HtmlRenderer(writer);
        Pipeline.Setup(renderer);
        renderer.ObjectRenderers.ReplaceOrAdd<Markdig.Renderers.Html.Inlines.LinkInlineRenderer>(
            new PlainLinkRenderer(writer.GetStringBuilder()));
        renderer.EnableHtmlForBlock = renderer.EnableHtmlForInline = renderer.EnableHtmlEscape = false;
        string Render(Block block)
        {
            writer.GetStringBuilder().Clear();
            renderer.Render(block);
            return writer.ToString().ReplaceLineEndings("\n").TrimEnd('\n');
        }
        var paragraphs = new List<string>();
        foreach (var block in document)
        {
            if (block is LinkReferenceDefinitionGroup) continue;
            var plain = block is Table table
                ? string.Join("\n", table.OfType<TableRow>().Select(row =>
                    string.Join("\t", row.OfType<TableCell>().Select(cell => string.Join(" ", cell.Select(Render))))))
                : Render(block);
            if (plain.Length > 0) paragraphs.Add(plain);
        }
        return string.Join("\n\n", paragraphs);
    }

    private sealed class PlainLinkRenderer(System.Text.StringBuilder output) : Markdig.Renderers.Html.HtmlObjectRenderer<LinkInline>
    {
        protected override void Write(Markdig.Renderers.HtmlRenderer renderer, LinkInline link)
        {
            var start = output.Length;
            renderer.WriteChildren(link);
            var address = link.GetDynamicUrl?.Invoke() ?? link.Url;
            if (string.IsNullOrEmpty(address)) return;
            var length = output.Length - start;
            if (length == 0) renderer.Write(address);
            else if (length != address.Length || output.ToString(start, length) != address)
                renderer.Write($" ({address})");
        }
    }

    /// <summary>True while the message is shown as one plain text box where any part can be selected.</summary>
    public bool Selecting => _selectBox is not null;
    public bool HasSelection => _acrossText is not null || _selectBox is { } box && box.SelectionStart != box.SelectionEnd;

    /// <summary>Raised when select mode starts or ends, so the toolbar can update its button.</summary>
    public event Action? SelectingChanged;

    /// <summary>
    /// Switches between the formatted view and one read-only text box with the whole message. Formatted text is split
    /// into blocks (paragraphs, lists, code), and a selection cannot cross from one block to the next; the box can.
    /// </summary>
    public void ToggleSelecting(bool selectAll = false, bool focus = true)
    {
        ClearFormattedSelection();
        if (_selectBox is { } open)
        {
            Children.Remove(open);
            _selectBox = null;
            _selectionSource = null;
            foreach (var (_, control, _) in _blocks) control.IsVisible = true;
            _attachedImages.IsVisible = _attachedImages.Children.Count > 0;
            SelectingChanged?.Invoke();
            return;
        }
        var reply = Appearance.Look(AppearanceProfile.Replies);
        var box = new TextBox
        {
            Text = CopyText, IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap,
            Background = Brushes.Transparent, BorderThickness = new Thickness(0), Padding = new Thickness(0),
            FontSize = _size, MinHeight = 0, CaretBrush = Brushes.Transparent,
            // Set here so the Theme setting for typed text does not restyle a message.
            FontFamily = Appearance.Font(reply), Foreground = Appearance.Brush(reply),
            LineHeight = LineHeight(_size),
        };
        _selectionSource = _text;
        box.PropertyChanged += (_, change) =>
        {
            if (change.Property != TextBox.SelectionStartProperty && change.Property != TextBox.SelectionEndProperty) return;
            if (box.SelectionStart != box.SelectionEnd || box.Text == _plain) return;
            // A drag may change the two endpoints separately. Wait for the final selection.
            Avalonia.Threading.Dispatcher.UIThread.Post(() =>
            {
                if (_selectBox == box && !HasSelection && _plain is { } latest && box.Text != latest)
                    UpdateSelection(box, latest);
            });
        };
        box.Classes.Add("bare");
        box.Classes.Add("message-select");
        Avalonia.Automation.AutomationProperties.SetName(box, "Message text");
        box.KeyDown += (_, args) =>
        {
            if (args.Key != Key.Escape) return;
            args.Handled = true;
            ToggleSelecting();
        };
        foreach (var (_, control, _) in _blocks) control.IsVisible = false;
        _attachedImages.IsVisible = false;
        _selectBox = box;
        Children.Add(box);
        SelectingChanged?.Invoke();
        if (!focus) return;
        Avalonia.Threading.Dispatcher.UIThread.Post(() =>
        {
            box.Focus();
            if (selectAll) box.SelectAll();
        }, Avalonia.Threading.DispatcherPriority.Input);
    }

    public void Show(string text)
    {
        if (text == _text) return;
        var appended = _range is null && _selectionPointer is null ||
            _text is null || text.StartsWith(_text, StringComparison.Ordinal);
        _text = text;
        _plain = null;
        if (OpenHtml is not null && IsHtmlDocument(text))
        {
            if (_selectBox is { } plain) UpdateSelection(plain, _plain = text);
            _imageCount = 0;
            Truncate(0);
            var html = Code(text, "html");
            html.IsVisible = _selectBox is null;
            Children.Insert(0, html);
            _blocks.Add((text, html, 0));
            Rebuilt++;
            RefreshFormattedSelection(appended);
            return;
        }
        var document = Markdown.Parse(text, Pipeline);
        if (_selectBox is { } selecting)
            UpdateSelection(selecting, _plain = ReadableText(document));
        var index = 0;
        _imageCount = 0;
        foreach (var block in document)
        {
            if (block is LinkReferenceDefinitionGroup) continue;
            var source = Slice(text, block);
            if (index < _blocks.Count && _blocks[index].Source == source)
            {
                _imageCount += _blocks[index].Images;
                index++;
                continue;
            }
            Truncate(index);
            var startImages = _imageCount;
            var control = Render(block);
            _blocks.Add((source, control, _imageCount - startImages));
            control.IsVisible = _selectBox is null;
            Children.Insert(index, control);
            Rebuilt++;
            index++;
        }
        Truncate(index);
        RefreshFormattedSelection(appended);
    }

    private static bool IsHtmlDocument(string text)
    {
        var start = text.AsSpan().TrimStart();
        return start.StartsWith("<!doctype html", StringComparison.OrdinalIgnoreCase) ||
            start.StartsWith("<html>", StringComparison.OrdinalIgnoreCase) ||
            start.StartsWith("<html ", StringComparison.OrdinalIgnoreCase);
    }

    private void UpdateSelection(TextBox box, string plain)
    {
        var previous = box.Text ?? "";
        var start = box.SelectionStart;
        var end = box.SelectionEnd;
        var low = Math.Min(start, end);
        var high = Math.Max(start, end);
        if (start != end && !plain.AsSpan().StartsWith(previous.AsSpan(0, high), StringComparison.Ordinal))
        {
            var selected = previous[low..high];
            // A unique literal in the growing source identifies the same words across a Markdown reparse.
            // For ambiguous or disappearing text keep the selectable snapshot until the user clears it.
            if (_selectionSource is null || _text is null || !_text.StartsWith(_selectionSource, StringComparison.Ordinal)
                || !_selectionSource.Contains(selected, StringComparison.Ordinal) || UniqueIndex(_text, selected) < 0
                || UniqueIndex(previous, selected) < 0) return;
            var position = UniqueIndex(plain, selected);
            if (position < 0) return;
            start += position - low;
            end += position - low;
        }
        _selectionSource = _text;
        if (previous == plain) return;
        box.Text = plain;
        box.SelectionStart = Math.Min(start, plain.Length);
        box.SelectionEnd = Math.Min(end, plain.Length);
    }

    private static int UniqueIndex(string text, string value)
    {
        var index = text.IndexOf(value, StringComparison.Ordinal);
        return index >= 0 && text.IndexOf(value, index + 1, StringComparison.Ordinal) < 0 ? index : -1;
    }

    private void Truncate(int count)
    {
        while (_blocks.Count > count)
        {
            var block = _blocks[^1].Control;
            if (_acrossText is not null && block.IsKeyboardFocusWithin)
            {
                Focusable = true;
                Focus();
            }
            Children.Remove(block);
            _blocks.RemoveAt(_blocks.Count - 1);
        }
    }

    private static string Slice(string text, Block block)
    {
        var start = Math.Clamp(block.Span.Start, 0, text.Length);
        var end = Math.Clamp(block.Span.End + 1, start, text.Length);
        return text[start..end];
    }

    // ── Blocks ───────────────────────────────────────────────────────────

    private Control Render(Block block) => block switch
    {
        HeadingBlock heading => Heading(heading),
        ParagraphBlock paragraph => Paragraph(paragraph),
        FencedCodeBlock fenced => Code(fenced.Lines.ToString(), fenced.Info),
        CodeBlock code => Code(code.Lines.ToString(), null),
        QuoteBlock quote => Quote(quote),
        ListBlock list => List(list),
        ThematicBreakBlock => new Border { Height = 1, Background = TrayvoraTheme.Border, Margin = new Thickness(0, 4) },
        Table table => TableOf(table),
        ContainerBlock container => Container(container, 8),
        LeafBlock leaf when leaf.Inline is not null => TextOf(leaf.Inline),
        LeafBlock leaf => Plain(leaf.Lines.ToString()),
        _ => Plain(""),
    };

    private Control Paragraph(ParagraphBlock paragraph)
    {
        var inline = paragraph.Inline;
        if (PreviewImage is null || inline is null || _imageCount == MaxImages) return TextOf(inline);
        var images = LocalImages(inline).DistinctBy(item => item.Url, StringComparer.OrdinalIgnoreCase)
            .Take(MaxImages - _imageCount).ToArray();
        if (images.Length == 0) return TextOf(inline);
        _imageCount += images.Length;
        var stack = new StackPanel { Spacing = 6 };
        if (inline.FirstChild is not LinkInline { IsImage: true, NextSibling: null }) stack.Children.Add(TextOf(inline));
        foreach (var (url, label) in images) stack.Children.Add(ImageCard(url, label));
        return stack;
    }

    private static IEnumerable<(string Url, string Label)> LocalImages(ContainerInline container)
    {
        foreach (var inline in container)
        {
            if (inline is LinkInline image)
            {
                var path = image.GetDynamicUrl?.Invoke() ?? image.Url;
                if (path is not null && FilePreview.IsReference(path) && ComposerAttachments.IsImage(FilePreview.Parse(path).Path))
                    yield return (path, PlainText(image) is { Length: > 0 } alt ? alt : Path.GetFileName(FilePreview.Parse(path).Path));
            }
            if (inline is ContainerInline nested)
            {
                foreach (var item in LocalImages(nested)) yield return item;
            }
        }
    }

    private Button ImageCard(string path, string label) => LocalImageCard.Create(label, () => PreviewImage!(path),
        OpenFile is { } open ? () => open(path) : null);

    /// <summary>Uses canonical attachment paths supplied by the message owner.</summary>
    internal void ShowAttachedImages(IEnumerable<string> paths)
    {
        _attachedImages.Children.Clear();
        if (PreviewImage is not null)
            foreach (var path in paths.Where(ComposerAttachments.IsImage).Take(MaxImages))
                _attachedImages.Children.Add(ImageCard(FilePreview.ReferenceForPath(path), Path.GetFileName(path)));
        if (_attachedImages.Children.Count == 0) Children.Remove(_attachedImages);
        else if (!Children.Contains(_attachedImages)) Children.Insert(_blocks.Count, _attachedImages);
        _attachedImages.IsVisible = _selectBox is null;
    }

    private StackPanel Container(ContainerBlock container, double spacing)
    {
        var panel = new StackPanel { Spacing = spacing };
        foreach (var child in container)
            if (child is not LinkReferenceDefinitionGroup) panel.Children.Add(Render(child));
        return panel;
    }

    private SelectableTextBlock ReplyText(double size)
    {
        var look = Appearance.Look(AppearanceProfile.Replies);
        return new SelectableTextBlock
        {
            TextWrapping = TextWrapping.Wrap, FontSize = size, LineHeight = LineHeight(size),
            FontFamily = Appearance.Font(look), Foreground = Appearance.Brush(look),
        };
    }

    private SelectableTextBlock Plain(string text)
    {
        var block = ReplyText(_size);
        block.Text = text;
        return block;
    }

    private static double LineHeight(double size) => Math.Round(size * 1.48);

    private Control Heading(HeadingBlock heading)
    {
        var size = _size + heading.Level switch { 1 => 5, 2 => 3, 3 => 1.5, _ => 0.5 };
        var text = TextOf(heading.Inline, size);
        text.FontWeight = FontWeight.SemiBold;
        text.Margin = new Thickness(0, 4, 0, 0);
        return text;
    }

    private Control Quote(QuoteBlock quote) => new Border
    {
        BorderBrush = TrayvoraTheme.Faint,
        BorderThickness = new Thickness(3, 0, 0, 0),
        Padding = new Thickness(12, 2, 0, 2),
        Opacity = .88,
        Child = Container(quote, 8),
    };

    private Control List(ListBlock list)
    {
        var panel = new StackPanel { Spacing = list.IsLoose ? 8 : 3 };
        var number = int.TryParse(list.OrderedStart, out var start) ? start : 1;
        foreach (var item in list.OfType<ListItemBlock>())
        {
            var task = item.FirstOrDefault() is ParagraphBlock { Inline.FirstChild: TaskList };
            var marker = new TextBlock
            {
                Text = task ? "" : list.IsOrdered ? $"{number}." : "•",
                Foreground = TrayvoraTheme.Muted, FontSize = _size, LineHeight = LineHeight(_size),
                MinWidth = task ? 0 : 14, TextAlignment = TextAlignment.Right,
            };
            number++;
            var body = Container(item, 4);
            var row = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*"), ColumnSpacing = task ? 0 : 8 };
            Grid.SetColumn(body, 1);
            row.Children.AddRange([marker, body]);
            panel.Children.Add(row);
        }
        return panel;
    }

    private Control Code(string code, string? language)
    {
        code = code.TrimEnd('\r', '\n');
        var text = new SelectableTextBlock
        {
            Text = code, Classes = { "code" }, FontFamily = Mono, FontSize = Appearance.Look("code").Size ?? _size - 0.5,
            LineHeight = Math.Round((Appearance.Look("code").Size ?? _size) * 1.42),
            TextWrapping = TextWrapping.NoWrap, Foreground = Appearance.Look("code").Color is null ? CodeText : Appearance.Brush(Appearance.Look("code")),
        };
        var label = new TextBlock { Text = "Copy", FontSize = 11.5, VerticalAlignment = VerticalAlignment.Center };
        var copy = new Button
        {
            Padding = new Thickness(7, 2), MinHeight = 0, VerticalAlignment = VerticalAlignment.Center,
            Content = new StackPanel
            {
                Orientation = Orientation.Horizontal, Spacing = 5,
                Children = { new TextBlock { Text = TrayvoraTheme.IconCopy, FontFamily = IconFont, FontSize = 11, VerticalAlignment = VerticalAlignment.Center }, label },
            },
        };
        TrayvoraTheme.Ghost(copy);
        Avalonia.Automation.AutomationProperties.SetName(copy, "Copy code");
        copy.Click += async (_, _) =>
        {
            if (TopLevel.GetTopLevel(copy)?.Clipboard is not { } clipboard) return;
            await Avalonia.Input.Platform.ClipboardExtensions.SetTextAsync(clipboard, code);
            label.Text = "Copied";
        };
        copy.PointerExited += (_, _) => label.Text = "Copy";

        var name = new TextBlock
        {
            Text = string.IsNullOrWhiteSpace(language) ? "code" : language.Trim(), FontSize = 11, Foreground = TrayvoraTheme.Faint,
            VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis,
        };
        var header = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), Margin = new Thickness(12, 4, 4, 0) };
        Grid.SetColumn(copy, 1);
        header.Children.AddRange([name, copy]);
        if (OpenHtml is { } openHtml && (string.Equals(language?.Trim(), "html", StringComparison.OrdinalIgnoreCase) ||
            string.Equals(language?.Trim(), "htm", StringComparison.OrdinalIgnoreCase)))
        {
            header.ColumnDefinitions.Insert(1, new ColumnDefinition(GridLength.Auto));
            Grid.SetColumn(copy, 2);
            var preview = new Button { Content = "Preview HTML", FontSize = 11.5, Padding = new Thickness(7, 2), MinHeight = 0 };
            TrayvoraTheme.Ghost(preview);
            Avalonia.Automation.AutomationProperties.SetName(preview, "Preview HTML");
            preview.Click += (_, _) => openHtml(code);
            Grid.SetColumn(preview, 1);
            header.Children.Add(preview);
        }
        var body = new ScrollViewer
        {
            HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled,
            Padding = new Thickness(12, 2, 12, 12), Content = text,
        };
        return new Border
        {
            Background = CodeBackground, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(10), ClipToBounds = true,
            Child = new StackPanel { Children = { header, body } },
        };
    }

    private Control TableOf(Table table)
    {
        var rows = table.OfType<TableRow>().ToArray();
        var columns = rows.Length == 0 ? 0 : rows.Max(row => row.Count);
        var grid = new Grid();
        for (var column = 0; column < columns; column++) grid.ColumnDefinitions.Add(new ColumnDefinition(GridLength.Auto));
        for (var index = 0; index < rows.Length; index++)
        {
            grid.RowDefinitions.Add(new RowDefinition(GridLength.Auto));
            var row = rows[index];
            for (var column = 0; column < row.Count; column++)
            {
                if (row[column] is not TableCell cell) continue;
                var content = Container(cell, 4);
                content.MaxWidth = 380;
                var box = new Border
                {
                    BorderBrush = TrayvoraTheme.Border,
                    BorderThickness = new Thickness(0, 0, column < columns - 1 ? 1 : 0, index < rows.Length - 1 ? 1 : 0),
                    Padding = new Thickness(10, 6),
                    Background = row.IsHeader ? TrayvoraTheme.Elevated : null,
                    Child = content,
                };
                if (row.IsHeader) TextElement.SetFontWeight(box, FontWeight.SemiBold);
                Grid.SetRow(box, index);
                Grid.SetColumn(box, column);
                grid.Children.Add(box);
            }
        }
        return new Border
        {
            BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(8),
            ClipToBounds = true, HorizontalAlignment = HorizontalAlignment.Left,
            Child = new ScrollViewer
            {
                HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled,
                Content = grid,
            },
        };
    }

    // ── Inline text ──────────────────────────────────────────────────────

    private sealed class LinkMap
    {
        public int Position;
        public List<(int Start, int End, string Url)> Links { get; } = [];
    }

    private SelectableTextBlock TextOf(ContainerInline? inline, double? size = null)
    {
        var block = ReplyText(size ?? _size);
        if (inline is null) return block;
        // Text without formatting stays a plain string: cheaper, and simple replies read the same as before.
        if (PlainText(inline) is { } plain)
        {
            block.Text = plain;
            return block;
        }
        var map = new LinkMap();
        Add(block.Inlines ??= [], inline, map);
        if (map.Links.Count > 0) AttachLinks(block, map.Links);
        return block;
    }

    private static string? PlainText(ContainerInline container)
    {
        var text = new System.Text.StringBuilder();
        foreach (var inline in container)
        {
            switch (inline)
            {
                case LiteralInline literal: text.Append(literal.Content.ToString()); break;
                case LineBreakInline: text.Append('\n'); break;
                default: return null;
            }
        }
        return text.ToString();
    }

    private void Add(InlineCollection target, ContainerInline container, LinkMap map)
    {
        // Line breaks are written as "\n" runs so every character position is known for link hit-testing.
        void Text(string text, Action<Run>? style = null)
        {
            if (text.Length == 0) return;
            var run = new Run(text);
            style?.Invoke(run);
            target.Add(run);
            map.Position += text.Length;
        }

        foreach (var inline in container)
        {
            switch (inline)
            {
                case LiteralInline literal:
                    Text(literal.Content.ToString());
                    break;
                case LineBreakInline:
                    Text("\n");
                    break;
                case CodeInline code:
                    if (OpenFile is not null && FilePreview.IsReference(code.Content))
                    {
                        map.Links.Add((map.Position, map.Position + code.Content.Length, code.Content));
                        Text(code.Content, run => { run.Foreground = TrayvoraTheme.Accent; run.TextDecorations = TextDecorations.Underline; });
                        break;
                    }
                    Text(code.Content, run =>
                    {
                        run.FontFamily = Mono;
                        run.Foreground = InlineCodeText;
                        run.Background = TrayvoraTheme.Elevated;
                    });
                    break;
                case TaskList task:
                    Text(task.Checked ? "☑ " : "☐ ");
                    break;
                case AutolinkInline auto:
                {
                    var start = map.Position;
                    var url = SafeUrl(auto.IsEmail ? null : auto.Url);
                    Text(auto.Url, run =>
                    {
                        if (url is null) return;
                        run.Foreground = TrayvoraTheme.Accent;
                        run.TextDecorations = TextDecorations.Underline;
                    });
                    if (url is not null) map.Links.Add((start, map.Position, url));
                    break;
                }
                case LinkInline { IsImage: true } image:
                    Text("[image");
                    if (image.FirstChild is not null)
                    {
                        Text(": ");
                        Add(target, image, map);
                    }
                    Text("]");
                    break;
                case LinkInline link:
                {
                    var start = map.Position;
                    var url = SafeUrl(link.Url) ?? (OpenFile is not null && FilePreview.IsReference(link.Url) ? link.Url : null);
                    var span = new Span();
                    if (url is not null)
                    {
                        span.Foreground = TrayvoraTheme.Accent;
                        span.TextDecorations = TextDecorations.Underline;
                    }
                    Add(span.Inlines, link, map);
                    target.Add(span);
                    if (url is not null && map.Position > start) map.Links.Add((start, map.Position, url));
                    break;
                }
                case EmphasisInline emphasis:
                {
                    var span = new Span();
                    if (emphasis.DelimiterChar == '~') span.TextDecorations = TextDecorations.Strikethrough;
                    else if (emphasis.DelimiterCount >= 2) span.FontWeight = FontWeight.SemiBold;
                    else span.FontStyle = FontStyle.Italic;
                    Add(span.Inlines, emphasis, map);
                    target.Add(span);
                    break;
                }
                case HtmlEntityInline entity:
                    Text(entity.Transcoded.ToString());
                    break;
                case ContainerInline nested:
                    Add(target, nested, map);
                    break;
                default:
                    Text(Literal(inline));
                    break;
            }
        }
    }

    private static string Literal(MarkdownInline inline) => inline.ToString() ?? "";

    /// <summary>Only web links open; file paths and other schemes stay plain text.</summary>
    internal static string? SafeUrl(string? url) =>
        Uri.TryCreate(url, UriKind.Absolute, out var uri) && (uri.Scheme == Uri.UriSchemeHttps || uri.Scheme == Uri.UriSchemeHttp)
            ? uri.AbsoluteUri : null;

    internal Action<string>? OpenFile { get; init; }
    internal Func<string, Task<Bitmap?>>? PreviewImage { get; init; }
    internal Action<string>? OpenHtml { get; init; }

    private void AttachLinks(SelectableTextBlock block, List<(int Start, int End, string Url)> links)
    {
        string? shown = null;

        string? At(PointerEventArgs args)
        {
            var point = args.GetPosition(block);
            var hit = block.TextLayout.HitTestPoint(new Point(point.X - block.Padding.Left, point.Y - block.Padding.Top));
            if (!hit.IsInside) return null;
            foreach (var link in links)
                if (hit.TextPosition >= link.Start && hit.TextPosition < link.End) return link.Url;
            return null;
        }

        void Open(string url)
        {
            if (SafeUrl(url) is { } web && TopLevel.GetTopLevel(block)?.Launcher is { } launcher)
                _ = launcher.LaunchUriAsync(new Uri(web));
            else OpenFile?.Invoke(url);
        }

        block.Focusable = true;
        block.KeyDown += (_, args) =>
        {
            if (args.Key != Key.Enter) return;
            args.Handled = true;
            if (links.Count == 1) { Open(links[0].Url); return; }
            var menu = new ContextMenu();
            foreach (var entry in links)
            {
                var item = new MenuItem { Header = entry.Url };
                item.Click += (_, _) => Open(entry.Url);
                menu.Items.Add(item);
            }
            menu.Open(block);
        };
        block.PointerMoved += (_, args) =>
        {
            var url = At(args);
            if (url == shown) return;
            shown = url;
            if (url is null) block.ClearValue(CursorProperty);
            else block.Cursor = Hand;
            ToolTip.SetTip(block, url);
        };
        block.PointerReleased += (_, args) =>
        {
            if (args.InitialPressMouseButton != MouseButton.Left || !string.IsNullOrEmpty(block.SelectedText)) return;
            if (At(args) is { } url) Open(url);
        };
    }
}
