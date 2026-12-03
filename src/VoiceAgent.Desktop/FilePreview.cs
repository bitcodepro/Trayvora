using DiscussionTarget = VoiceAgent.Desktop.DiscussionWindow.DiscussionTarget;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using Microsoft.Win32.SafeHandles;
using SkiaSharp;

namespace VoiceAgent.Desktop;

internal sealed record FileReviewRequest(DiscussionTarget Target, string Context, string? Question = null, DiffComment? Diff = null)
{
    internal string Text => Question is null ? Context : Question + "\n\n" + Context;
}

internal sealed class FilePreview : Border, IDisposable
{
    private const long MaxTextBytes = 32L * 1024 * 1024;
    private const long MaxImageBytes = 24L * 1024 * 1024;
    private const long MaxImagePixels = 16_000_000;
    private static readonly Regex Location = new(@"^(?<path>.+?)(?:(?::|#L)(?<line>\d+)(?:-L?(?<end>\d+))?)?$", RegexOptions.CultureInvariant);
    private static readonly HashSet<string> Extensions = new(
        ".cs .csproj .sln .slnx .fs .vb .cpp .cc .h .hpp .c .go .rs .py .js .mjs .tsx .jsx .ts .css .html .htm .xml .xaml .axaml .md .txt .json .jsonl .yaml .yml .toml .ini .cfg .log .ps1 .sh .sql .java .kt .swift .rb .php .diff .patch .csv .props .targets .svg".Split(' '),
        StringComparer.OrdinalIgnoreCase);
    private static readonly HashSet<string> TextNames = new([".gitignore", ".gitattributes", ".editorconfig", "Dockerfile", "Makefile", "LICENSE"],
        StringComparer.OrdinalIgnoreCase);
    private static readonly SemaphoreSlim ThumbnailReads = new(2);
    private readonly CancellationTokenSource _lifetime = new();
    private Bitmap? _bitmap;
    private bool _disposed;

    public event Action? CloseRequested;

    internal static bool IsReference(string? value) =>
        value is { Length: > 0 and <= 2048 } && !value.Any(char.IsControl) && IsSupportedPath(Parse(value).Path);

    internal static bool IsSupportedPath(string path) =>
        IsLocalPath(path) && (Extensions.Contains(Path.GetExtension(path)) || TextNames.Contains(Path.GetFileName(path)) || ComposerAttachments.IsImage(path));

    private static bool IsLocalPath(string path) => path.Length > 0 && !path.Any(char.IsControl)
        && !path.Contains("://", StringComparison.Ordinal) && !path.StartsWith(@"\\") && !path.StartsWith("//")
        && !(Path.IsPathRooted(path) && !Path.IsPathFullyQualified(path))
        && !path.AsSpan(path.Length > 1 && char.IsAsciiLetter(path[0]) && path[1] == ':' ? 2 : 0).Contains(':');

    internal static (string Path, int Line, int End) Parse(string value)
    {
        var match = Location.Match(value.Trim());
        var path = Uri.UnescapeDataString(match.Groups["path"].Value);
        if (path.Length > 3 && path[0] == '/' && char.IsAsciiLetter(path[1]) && path[2] == ':') path = path[1..];
        var line = int.TryParse(match.Groups["line"].Value, out var l) ? Math.Max(1, l) : 1;
        return (path, line, int.TryParse(match.Groups["end"].Value, out var e) ? Math.Max(line, e) : line);
    }

    internal static string ReferenceForPath(string path) => path.Replace("%", "%25", StringComparison.Ordinal).Replace("#", "%23", StringComparison.Ordinal);

    internal static string Resolve(string value, params string?[] roots)
    {
        if (!IsReference(value)) throw new IOException("Unsupported file reference.");
        return ResolvePath(Parse(value).Path, mustExist: true, roots);
    }

    internal static string ResolvePath(string path, bool mustExist, params string?[] roots) =>
        ResolvePath(path, mustExist, false, roots);

    internal static string ResolvePath(string path, bool mustExist, bool allowUnknown, params string?[] roots)
    {
        if (!(allowUnknown ? IsLocalPath(path) : IsSupportedPath(path))) throw new IOException("Unsupported file reference.");
        string? missing = null;
        foreach (var root in roots.OfType<string>().Where(Path.IsPathFullyQualified))
        {
            if (!IsLocalPath(root)) continue;
            var full = Path.GetFullPath(path, root);
            var relative = Path.GetRelativePath(root, full);
            if (relative == "." || relative == ".." || relative.StartsWith(".." + Path.DirectorySeparatorChar, StringComparison.Ordinal)
                || Path.IsPathRooted(relative) || relative.Contains(':') || Directory.Exists(full)) continue;

            var file = new FileInfo(full);
            for (FileSystemInfo? item = file; item is not null; item = item is FileInfo info ? info.Directory : ((DirectoryInfo)item).Parent)
            {
                var attributes = item.Attributes;
                if (attributes != (FileAttributes)(-1) && (attributes & FileAttributes.ReparsePoint) != 0)
                    throw new IOException("Choose the file manually to open a linked path.");
            }
            if (file.Exists) return full;
            missing ??= full;
        }
        return !mustExist && missing is not null ? missing
            : throw new IOException("The linked file is missing or outside this chat’s workspace. Choose a local file to view.");
    }

    internal static FileStream OpenRead(string path, bool asynchronous = false, bool stable = false)
    {
        var sharing = stable ? FileShare.Read : FileShare.ReadWrite | FileShare.Delete;
        var file = new FileStream(path, FileMode.Open, FileAccess.Read, sharing, 4096, asynchronous);
        // Validate the opened handle against a path swapped between validation and open.
        if (!OperatingSystem.IsWindows()) return file;
        var buffer = new StringBuilder(512);
        var size = GetFinalPathNameByHandle(file.SafeFileHandle, buffer, (uint)buffer.Capacity, 0);
        if (size >= buffer.Capacity)
        {
            buffer.EnsureCapacity(checked((int)size + 1));
            size = GetFinalPathNameByHandle(file.SafeFileHandle, buffer, (uint)buffer.Capacity, 0);
        }
        var final = size > 0 && size < buffer.Capacity ? buffer.ToString() : null;
        if (final is not null && final.StartsWith(@"\\?\", StringComparison.Ordinal) &&
            string.Equals(final[4..], path, StringComparison.OrdinalIgnoreCase)) return file;
        file.Dispose();
        throw new IOException("The file changed or points to a different location.");
    }

    [DllImport("kernel32.dll", EntryPoint = "GetFinalPathNameByHandleW", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern uint GetFinalPathNameByHandle(SafeFileHandle handle, StringBuilder path, uint pathLength, uint flags);

    internal static async Task<Bitmap?> ReadThumbnailAsync(string path, string? workspace, string? attachments)
    {
        if (!IsReference(path) || !ComposerAttachments.IsImage(Parse(path).Path)) return null;
        await ThumbnailReads.WaitAsync().ConfigureAwait(false);
        try { return await Task.Run(() => ReadImage(Resolve(path, workspace, attachments), 240)).ConfigureAwait(false); }
        catch (Exception error) when (IsReadError(error)) { return null; }
        finally { ThumbnailReads.Release(); }
    }

    private static Bitmap ReadImage(string path, int edge)
    {
        using var file = OpenRead(path, stable: true);
        if (file.Length > MaxImageBytes) throw new IOException("Image preview supports files up to 24 MiB.");
        SKImageInfo dimensions;
        using (var codec = SKCodec.Create(new SKManagedStream(file, false)))
        {
            if (codec is null) throw new IOException("The image could not be decoded.");
            dimensions = codec.Info;
            if (dimensions.Width <= 0 || dimensions.Height <= 0 || (long)dimensions.Width * dimensions.Height > MaxImagePixels)
                throw new IOException("Image preview supports up to 16 megapixels.");
        }
        file.Position = 0;
        return Math.Max(dimensions.Width, dimensions.Height) <= edge ? new Bitmap(file)
            : dimensions.Width >= dimensions.Height ? Bitmap.DecodeToWidth(file, edge, BitmapInterpolationMode.MediumQuality)
            : Bitmap.DecodeToHeight(file, edge, BitmapInterpolationMode.MediumQuality);
    }

    private static bool IsReadError(Exception error) =>
        error is IOException or UnauthorizedAccessException or ArgumentException or NotSupportedException or InvalidOperationException or Win32Exception;

    internal Panel HeaderActions { get; }
    internal Panel FooterActions { get; }

    public FilePreview(string reference, string? workspace, string? attachments, Func<FileReviewRequest, string?> reply, bool literalPath = false, bool preferDiff = false, string? inlineHtml = null)
    {
        Focusable = true;
        Padding = new Thickness(16);
        Background = TrayvoraTheme.PanelFill;
        var location = literalPath ? (Path: reference, Line: 1, End: 1) : Parse(reference);
        var title = TrayvoraTheme.Heading(Path.GetFileName(location.Path));
        var status = TrayvoraTheme.Hint("");
        status.TextTrimming = TextTrimming.CharacterEllipsis;
        status.TextWrapping = TextWrapping.NoWrap;
        var text = _sourceView = new SourceCodeView();
        var foldAll = new Button { Content = "Collapse all", IsVisible = false };
        var expandAll = new Button { Content = "Expand all", IsVisible = false };
        foldAll.Click += (_, _) => { foreach (var fold in text.Folds) fold.IsFolded = true; };
        expandAll.Click += (_, _) => { foreach (var fold in text.Folds) fold.IsFolded = false; };
        var lineNumber = new TextBox { PlaceholderText = "Line", Width = 80, MaxLength = 8, IsVisible = false };
        var goTo = new Button { Content = "Go to line", IsVisible = false };
        var diffText = SplitColumn();
        var unifiedScroll = new ScrollViewer { Content = diffText };
        var image = new ImagePreview();
        image.Toolbar.IsVisible = false;
        var before = SplitColumn();
        var after = SplitColumn();
        var comparison = new Grid { ColumnDefinitions = new ColumnDefinitions("*,*"), ColumnSpacing = 8 };
        var right = DiffSide("On disk", after);
        Grid.SetColumn(right, 1);
        comparison.Children.AddRange([DiffSide("Base", before), right]);
        var split = new ScrollViewer { Content = comparison, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled };
        var body = new ContentControl() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch };
        var close = new Button { Content = "✕" };
        Avalonia.Automation.AutomationProperties.SetName(close, "Close file preview");
        ToolTip.SetTip(close, "Close file preview");
        var choose = new Button { Content = "Choose file…", IsVisible = false };
        string? file = null;
        string? baseFolder = workspace;
        string excerpt = "";
        string version = "";
        var mode = PreviewMode.Source;
        var loading = false;
        FileDiff? changes = null;
        SourcePage? activePage = null;
        string? pickedFile = null;
        var ct = _lifetime.Token;
        Control? selectionOwner = null;
        var target = DiscussionTarget.Codex;
        var agentButtons = new List<SplitButton>();
        var footerQuestions = Questions("FileQuestions");
        var selectedQuestions = Questions("SelectionQuestions");
        var selectionMenu = new Border
        {
            Child = selectedQuestions, Background = TrayvoraTheme.CardFill, BorderBrush = TrayvoraTheme.WorkspaceOutline,
            BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(9), Padding = new Thickness(5),
            IsVisible = false,
        };
        var selectionCanvas = new Canvas { Children = { selectionMenu } };
        var viewport = new Grid { Children = { body, selectionCanvas }, ClipToBounds = true };
        Point? selectionAnchor = null;
        var dragging = false;
        var updateQueued = false;
        var selectingLine = false;
        var source = new Button { Content = "Source", IsEnabled = false };
        var unified = new Button { Content = "Unified diff", IsEnabled = false };
        var sideBySide = new Button { Content = "Split diff", IsEnabled = false };
        var renderHtml = new Button { Content = "Rendered", IsVisible = false };
        var browser = new Button { Content = "Open in browser", IsVisible = false };
        Avalonia.Automation.AutomationProperties.SetName(source, "Source");
        Avalonia.Automation.AutomationProperties.SetName(browser, "Open in browser");
        byte[]? snippet = null;
        var modes = new WrapPanel { ItemSpacing = 6, LineSpacing = 4, Children = { source, unified, sideBySide, renderHtml, browser, foldAll, expandAll, lineNumber, goTo, choose, image.Toolbar } };
        HeaderActions = TrayvoraTheme.Row(close);
        var identity = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 6, Children =
        {
            new StackPanel { Spacing = 2, Children = { status, title } }, HeaderActions,
        } };
        Grid.SetColumn(HeaderActions, 1);
        var header = new StackPanel { Spacing = 8, Children = { identity, modes, TrayvoraTheme.Divider() } };
        FooterActions = new WrapPanel { ItemSpacing = 6, LineSpacing = 4, Children = { footerQuestions } };
        var grid = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), RowSpacing = 10 };
        Grid.SetRow(viewport, 1);
        Grid.SetRow(FooterActions, 2);
        grid.Children.AddRange([header, viewport, FooterActions]);
        Child = grid;
        TrayvoraTheme.StyleControls(source, unified, sideBySide, renderHtml, browser, foldAll, expandAll, lineNumber, goTo, close, choose);
        foreach (var button in new[] { source, unified, sideBySide, renderHtml }) button.Classes.Add("chip");

        WrapPanel Questions(string name)
        {
            var ask = new SplitButton { Content = UiLanguage.T("Ask Codex") };
            agentButtons.Add(ask);
            var flyout = new MenuFlyout();
            foreach (var (label, agent) in new[] { ("Use Codex", DiscussionTarget.Codex), ("Use Claude", DiscussionTarget.Claude) })
            {
                var item = new MenuItem { Header = UiLanguage.T(label) };
                item.Click += (_, _) => SelectAgent(agent);
                flyout.Items.Add(item);
            }
            ask.Flyout = flyout;
            ask.Click += (_, _) => Quote(target);
            ToolTip.SetTip(ask, UiLanguage.T("Choose who answers the quick questions"));
            var panel = new WrapPanel { Name = name, ItemSpacing = 5, LineSpacing = 4, IsEnabled = false, Children = { ask } };
            foreach (var key in new[] { "What is it?", "How does it work?" })
            {
                var label = UiLanguage.T(key);
                var question = TrayvoraTheme.Chip(label);
                question.Click += (_, _) => Quote(target, label);
                panel.Children.Add(question);
            }
            return panel;
        }

        void SelectAgent(DiscussionTarget agent)
        {
            target = agent;
            var label = UiLanguage.T(agent == DiscussionTarget.Claude ? "Ask Claude" : "Ask Codex");
            foreach (var button in agentButtons) button.Content = label;
        }

        SelectableTextBlock SelectedDiff()
        {
            if (!ReferenceEquals(body.Content, split)) return diffText;
            if (ReferenceEquals(selectionOwner, before) && before.SelectionStart != before.SelectionEnd) return before;
            if (ReferenceEquals(selectionOwner, after) && after.SelectionStart != after.SelectionEnd) return after;
            return before.SelectionStart != before.SelectionEnd ? before : after;
        }

        bool IsActiveText(Control control) =>
            ReferenceEquals(body.Content, text) && ReferenceEquals(control, text) ||
            ReferenceEquals(body.Content, unifiedScroll) && ReferenceEquals(control, diffText) ||
            ReferenceEquals(body.Content, split) && (ReferenceEquals(control, before) || ReferenceEquals(control, after));

        void UpdateSelectionMenu()
        {
            if (loading || dragging || selectionOwner is null || !IsActiveText(selectionOwner) ||
                (selectionOwner is SourceCodeView ? text.SelectionLength == 0
                    : selectionOwner is SelectableTextBlock block && block.SelectionStart == block.SelectionEnd))
            {
                selectionMenu.IsVisible = false;
                return;
            }
            var size = selectionCanvas.Bounds.Size;
            if (size.Width < 1 || size.Height < 1) return;
            selectionMenu.MaxWidth = Math.Max(1, size.Width - 12);
            selectionMenu.IsVisible = true;
            selectionMenu.Measure(new Size(selectionMenu.MaxWidth, double.PositiveInfinity));
            var menu = selectionMenu.DesiredSize;
            var anchor = selectionAnchor ?? new Point(size.Width, 40);
            var x = Math.Clamp(anchor.X - menu.Width, 6, Math.Max(6, size.Width - menu.Width - 6));
            var above = anchor.Y - menu.Height - 10;
            var y = above >= 6 ? above : anchor.Y + 14;
            Canvas.SetLeft(selectionMenu, x);
            Canvas.SetTop(selectionMenu, Math.Clamp(y, 6, Math.Max(6, size.Height - menu.Height - 6)));
        }

        void SelectionChanged(Control control)
        {
            if (loading || selectingLine || !IsActiveText(control)) return;
            selectionOwner = control;
            if (updateQueued) return;
            updateQueued = true;
            Dispatcher.UIThread.Post(() =>
            {
                updateQueued = false;
                if (!ct.IsCancellationRequested) UpdateSelectionMenu();
            }, DispatcherPriority.Background);
        }

        foreach (var control in new Control[] { text, diffText, before, after })
        {
            control.AddHandler(PointerPressedEvent, (_, args) =>
            {
                if (!args.GetCurrentPoint(control).Properties.IsLeftButtonPressed) return;
                dragging = true;
                selectionMenu.IsVisible = false;
            }, RoutingStrategies.Tunnel);
            control.AddHandler(PointerReleasedEvent, (_, args) =>
            {
                if (!dragging) return;
                dragging = false;
                selectionAnchor = args.GetPosition(selectionCanvas);
                SelectionChanged(control);
            }, RoutingStrategies.Tunnel);
            control.AddHandler(PointerCaptureLostEvent, (_, _) =>
            {
                if (!dragging) return;
                dragging = false;
                SelectionChanged(control);
            }, RoutingStrategies.Bubble, handledEventsToo: true);
            control.AddHandler(KeyDownEvent, (_, _) => selectionAnchor = null, RoutingStrategies.Tunnel);
        }
        text.TextArea.SelectionChanged += (_, _) => SelectionChanged(text);
        foreach (var block in new[] { diffText, before, after })
            block.PropertyChanged += (_, args) =>
            {
                if (args.Property == SelectableTextBlock.SelectionStartProperty || args.Property == SelectableTextBlock.SelectionEndProperty)
                    SelectionChanged(block);
            };
        selectionCanvas.SizeChanged += (_, _) => { if (selectionMenu.IsVisible) UpdateSelectionMenu(); };
        viewport.AddHandler(PointerWheelChangedEvent, (_, _) => selectionMenu.IsVisible = false, RoutingStrategies.Tunnel);

        void Quote(DiscussionTarget to, string? question = null)
        {
            if (file is null || loading) return;
            if (changes is not null && mode != PreviewMode.Source)
            {
                var block = SelectedDiff();
                var side = ReferenceEquals(block, before) ? "base diff rows" : ReferenceEquals(block, after) ? "working diff rows" : "unified diff rows";
                // Copy and selection indices use the rendered text, including the platform line separators.
                var displayed = (block.Inlines is { Count: > 0 } inlines ? inlines.Text : block.Text) ?? "";
                var diff = DiffComment.Capture(file, baseFolder ?? Path.GetDirectoryName(file)!, changes, side,
                    displayed, block.SelectionStart, block.SelectionEnd);
                Submit(new(to, diff.Quote, question, diff));
                return;
            }
            var value = excerpt;
            var scope = version;
            var truncated = excerpt.Length > MaxQuoteCharacters;
            if (ReferenceEquals(body.Content, text) && activePage is { } page)
            {
                var document = text.Document;
                var caretLine = document.GetLineByOffset(text.CaretOffset);
                var start = text.SelectionLength == 0 ? caretLine.Offset : text.SelectionStart;
                var requestedEnd = text.SelectionLength == 0 ? caretLine.EndOffset : start + text.SelectionLength;
                var end = start + Math.Min(requestedEnd - start, MaxQuoteCharacters);
                truncated = end < requestedEnd;
                value = document.GetText(start, end - start);
                var first = page.FirstLine + document.GetLineByOffset(start).LineNumber - 1;
                var last = page.FirstLine + document.GetLineByOffset(Math.Max(start, end - 1)).LineNumber - 1;
                scope = first == last ? $"line {first} · file on disk" : $"lines {first}–{last} · file on disk";
            }
            if (truncated) scope += " · excerpt truncated";
            Submit(new(to, $"Review {file} ({scope}):\n\n{value[..Math.Min(value.Length, MaxQuoteCharacters)]}\n\n", question));
        }

        void Submit(FileReviewRequest request)
        {
            if (reply(request) is { } error)
            {
                status.Text = error;
                return;
            }
            CloseRequested?.Invoke();
        }

        async Task Load(PreviewMode requested, string? picked = null, int? jump = null)
        {
            if (loading || ct.IsCancellationRequested) return;
            loading = true;
            selectionOwner = null;
            selectionAnchor = null;
            dragging = false;
            selectionMenu.IsVisible = false;
            before.ClearSelection();
            after.ClearSelection();
            diffText.ClearSelection();
            source.IsEnabled = unified.IsEnabled = sideBySide.IsEnabled = choose.IsEnabled = false;
            if (!jump.HasValue)
            {
                footerQuestions.IsEnabled = selectedQuestions.IsEnabled = false;
                foldAll.IsVisible = expandAll.IsVisible = lineNumber.IsVisible = goTo.IsVisible = false;
            }
            image.Toolbar.IsVisible = false;
            renderHtml.IsEnabled = browser.IsEnabled = false;
            status.Text = "Opening file…";
            try
            {
                if (picked is not null)
                {
                    pickedFile = picked;
                    file = null;
                    changes = null;
                    baseFolder = Path.GetDirectoryName(picked);
                }

                if (inlineHtml is not null)
                {
                    snippet ??= HtmlPreview.Encode(inlineHtml);
                    status.Text = "Rendering HTML…";
                    body.Content = new HtmlPreview(snippet, null, message => status.Text = message, () => CloseRequested?.Invoke());
                    source.IsVisible = unified.IsVisible = sideBySide.IsVisible = footerQuestions.IsVisible = false;
                    renderHtml.IsVisible = browser.IsVisible = browser.IsEnabled = true;
                    TrayvoraTheme.SetSelected(renderHtml, true);
                    mode = PreviewMode.Html;
                    return;
                }

                // A user-picked source is explicitly scoped to its own folder.
                var path = pickedFile is null
                    ? ResolvePath(location.Path, mustExist: false, literalPath, workspace, attachments)
                    : ResolvePath(pickedFile, mustExist: true, true, baseFolder);
                file = path;
                title.Text = Path.GetFileName(path);
                var isImage = ComposerAttachments.IsImage(path);
                var canRender = HtmlPreview.Supports(path) && File.Exists(path);
                renderHtml.IsVisible = browser.IsVisible = canRender;
                var line = jump ?? (pickedFile is null ? location.Line : 1);
                var end = jump ?? (pickedFile is null ? location.End : 1);
                mode = requested == PreviewMode.Html && !canRender ? PreviewMode.Source : requested;
                if (mode == PreviewMode.Source && !File.Exists(path) && !isImage) mode = PreviewMode.Unified;
                if (mode != PreviewMode.Source || isImage)
                    foldAll.IsVisible = expandAll.IsVisible = lineNumber.IsVisible = goTo.IsVisible = false;
                HtmlPreview? htmlPreview = null;
                if (mode == PreviewMode.Html && canRender)
                {
                    var html = await Task.Run(() => HtmlPreview.Read(path), ct);
                    if (ct.IsCancellationRequested) return;
                    htmlPreview = new HtmlPreview(html, Path.GetDirectoryName(path), message => status.Text = message, () => CloseRequested?.Invoke());
                    version = "Rendering HTML…";
                    excerpt = "";
                }
                else if (mode == PreviewMode.Source && isImage)
                {
                    var bitmap = await Task.Run(() => ReadImage(path, 4096), ct);
                    if (ct.IsCancellationRequested) { bitmap.Dispose(); return; }
                    var previous = _bitmap;
                    _bitmap = bitmap;
                    image.ShowImage(bitmap);
                    previous?.Dispose();
                    body.Content = image;
                    version = $"{bitmap.PixelSize.Width} × {bitmap.PixelSize.Height} preview";
                    excerpt = "";
                }
                else if (mode == PreviewMode.Source)
                {
                    var page = await Task.Run(() => ReadSource(path, line, end, ct), ct);
                    if (ct.IsCancellationRequested) return;
                    activePage = page;
                    body.Content = text;
                    text.ShowPage(page.Text, page.FirstLine, page.Language, page.Folds);
                    foldAll.IsVisible = expandAll.IsVisible = text.HasFolds;
                    lineNumber.IsVisible = goTo.IsVisible = true;
                    excerpt = page.Text[page.Start..page.End];
                    if (jump.HasValue || !literalPath || line != 1) text.SelectLineRange(page.Start, page.End);
                    version = page.Paged ? $"Lines {page.FirstLine:N0}–{page.LastLine:N0} · large file" : $"{page.LastLine:N0} lines";
                    version += $" · {page.Language ?? "basic highlighting"}";
                    if (page.ClippedLines) version += " · long lines shortened";
                }
                else
                {
                    changes ??= await FileDiff.ReadAsync(path, pickedFile is null ? baseFolder : null, ct, allowUnknown: literalPath || pickedFile is not null);
                    if (ct.IsCancellationRequested) return;
                    excerpt = changes.Unified;
                    version = $"{changes.Base} → file on disk";
                    if (mode == PreviewMode.Split && (changes.Before.Length > 0 || changes.After.Length > 0))
                    {
                        FormatDiff(before, changes.Before, numbered: true);
                        FormatDiff(after, changes.After, numbered: true);
                        body.Content = split;
                    }
                    else
                    {
                        FormatDiff(diffText, excerpt);
                        body.Content = unifiedScroll;
                    }
                }
                var directory = Path.GetDirectoryName(path);
                var display = workspace is null || directory is null ? directory : Path.GetRelativePath(workspace, directory);
                status.Text = string.IsNullOrEmpty(display) || display == "." ? version : $"{display}  ·  {version}";
                if (htmlPreview is not null) body.Content = htmlPreview;
                ToolTip.SetTip(status, path);
                choose.IsVisible = false;
                image.Toolbar.IsVisible = isImage;
                footerQuestions.IsEnabled = selectedQuestions.IsEnabled = !isImage && mode != PreviewMode.Html;
                footerQuestions.IsVisible = !isImage && mode != PreviewMode.Html;
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { }
            catch (OperationCanceledException)
            {
                status.Text = "Git took too long to respond.";
                choose.IsVisible = true;
            }
            catch (Exception error) when (IsReadError(error))
            {
                if (ct.IsCancellationRequested) return;
                if (mode != PreviewMode.Source && changes is null) body.Content = null;
                status.Text = error.Message;
                choose.IsVisible = true;
            }
            finally
            {
                if (!ct.IsCancellationRequested)
                {
                    loading = false;
                    choose.IsEnabled = true;
                    if (file is not null)
                    {
                        source.IsEnabled = File.Exists(file);
                        renderHtml.IsEnabled = browser.IsEnabled = renderHtml.IsVisible;
                        unified.IsEnabled = sideBySide.IsEnabled = !ComposerAttachments.IsImage(file);
                        TrayvoraTheme.SetSelected(source, mode == PreviewMode.Source);
                        TrayvoraTheme.SetSelected(unified, mode == PreviewMode.Unified);
                        TrayvoraTheme.SetSelected(sideBySide, mode == PreviewMode.Split);
                        TrayvoraTheme.SetSelected(renderHtml, mode == PreviewMode.Html);
                    }
                }
            }
        }

        close.Click += (_, _) => CloseRequested?.Invoke();
        KeyDown += (_, args) => { if (args.Key == Key.Escape) { args.Handled = true; CloseRequested?.Invoke(); } };
        async Task GoToLine()
        {
            if (!int.TryParse(lineNumber.Text, out var line) || line <= 0) return;
            if (activePage is { } page && line >= page.FirstLine && line <= page.LastLine && ReferenceEquals(body.Content, text))
            {
                var row = text.Document.GetLineByNumber(line - page.FirstLine + 1);
                selectionMenu.IsVisible = false;
                selectingLine = true;
                try { text.SelectLineRange(row.Offset, row.EndOffset); }
                finally { selectingLine = false; }
                return;
            }
            await Load(PreviewMode.Source, jump: line);
        }
        goTo.Click += async (_, _) => await GoToLine();
        lineNumber.KeyDown += async (_, args) =>
        {
            if (args.Key != Key.Enter) return;
            args.Handled = true;
            await GoToLine();
        };
        source.Click += async (_, _) => { changes = null; await Load(PreviewMode.Source); };
        unified.Click += async (_, _) => await Load(PreviewMode.Unified);
        sideBySide.Click += async (_, _) => await Load(PreviewMode.Split);
        renderHtml.Click += async (_, _) => await Load(PreviewMode.Html);
        browser.Click += (_, _) =>
        {
            try
            {
                if (snippet is not null) HtmlPreview.OpenInBrowser(HtmlPreview.SaveSnippet(snippet));
                else if (file is not null && HtmlPreview.Supports(file))
                {
                    using var validated = OpenRead(file, stable: true);
                    HtmlPreview.OpenInBrowser(file);
                }
            }
            catch (Exception error) when (IsReadError(error)) { status.Text = "Could not open the page in a browser."; }
        };
        choose.Click += async (_, _) =>
        {
            if (TopLevel.GetTopLevel(this)?.StorageProvider is not { } picker) return;
            try
            {
                var result = await picker.OpenFilePickerAsync(new FilePickerOpenOptions { Title = "Choose a source file or image" });
                if (result.FirstOrDefault()?.TryGetLocalPath() is { } path) await Load(PreviewMode.Source, path);
            }
            catch (Exception error) when (IsReadError(error)) { if (!ct.IsCancellationRequested) status.Text = error.Message; }
        };
        _ = Load(preferDiff && !ComposerAttachments.IsImage(location.Path) ? PreviewMode.Unified
            : inlineHtml is not null || HtmlPreview.Supports(location.Path) ? PreviewMode.Html : PreviewMode.Source);
    }

    private static void FormatDiff(SelectableTextBlock target, string text, bool numbered = false)
    {
        var lines = text.ReplaceLineEndings("\n").Split('\n');
        var inlines = new InlineCollection();
        for (var index = 0; index < lines.Length; index++)
        {
            var line = lines[index];
            var run = new Run(line);
            if (line.StartsWith("@@", StringComparison.Ordinal)) run.Foreground = TrayvoraTheme.Muted;
            else
            {
                var marker = numbered ? FileDiff.SplitMarker(line) : line.FirstOrDefault();
                if (marker == '+') run.Background = TrayvoraTheme.DiffAddition;
                else if (marker == '-') run.Background = TrayvoraTheme.DiffRemoval;
            }
            inlines.Add(run);
            if (index + 1 < lines.Length) inlines.Add(new LineBreak());
        }
        target.Text = null;
        target.Inlines = inlines;
    }

    internal const int MaxQuoteCharacters = 120_000;
    private enum PreviewMode { Source, Unified, Split, Html }

    private static SelectableTextBlock SplitColumn() => new DiffText { TextWrapping = TextWrapping.NoWrap, Classes = { "code" } };

    private sealed class DiffText : SelectableTextBlock
    {
        protected override Type StyleKeyOverride => typeof(SelectableTextBlock);

        protected override void OnLostFocus(FocusChangedEventArgs args)
        {
            // The question buttons and agent menu take focus before their click handlers run.
            var start = SelectionStart;
            var end = SelectionEnd;
            base.OnLostFocus(args);
            SetCurrentValue(SelectionStartProperty, start);
            SetCurrentValue(SelectionEndProperty, end);
        }
    }

    private static Control DiffSide(string title, Control text) => new StackPanel
    {
        Spacing = 4,
        Children =
        {
            TrayvoraTheme.Hint(title),
            new ScrollViewer { HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled, Content = text },
        },
    };

    private readonly SourceCodeView _sourceView;

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _lifetime.Cancel();
        _lifetime.Dispose();
        _sourceView.Dispose();
        Child = null;
        _bitmap?.Dispose();
        _bitmap = null;
    }

    internal sealed record SourcePage(string Text, int Start, int End, int FirstLine, int LastLine,
        bool Paged, bool ClippedLines, string? Language, IReadOnlyList<AvaloniaEdit.Folding.NewFolding> Folds);

    internal static SourcePage ReadSource(string path, int line, int endLine, CancellationToken ct)
    {
        const long fullPreviewBytes = 1_000_000;
        const int fullPreviewLines = 15_000;
        const int maxLineLength = 12_000;
        using var file = OpenRead(path);
        if (file.Length > MaxTextBytes) throw new IOException("Preview supports text files up to 32 MiB.");
        using var reader = new StreamReader(file);
        var paged = file.Length > fullPreviewBytes || line > fullPreviewLines;
        var first = 1;
        if (paged) first = Math.Max(1, line - 35);
        var last = 0;
        var start = 0;
        var end = 0;
        var clipped = false;
        var found = line == 1;
        var text = new StringBuilder();

        for (var n = 1; ; n++)
        {
            ct.ThrowIfCancellationRequested();
            if (n == fullPreviewLines + 1 && !paged)
            {
                if (reader.EndOfStream) break;
                paged = true;
                break;
            }
            if (paged && n >= first + fullPreviewLines) break;
            if (file.Position > MaxTextBytes) throw new IOException("The requested line is beyond the preview limit.");
            var row = reader.ReadLine();
            if (row is null) break;
            if (row.Contains('\0')) throw new IOException("This is a binary file.");
            if (n < first) continue;
            if (n != first) text.Append('\n');
            if (n == line) { start = text.Length; found = true; }
            text.Append(row.AsSpan(0, Math.Min(maxLineLength, row.Length)));
            if (row.Length > maxLineLength) clipped = true;
            if (n >= line && n <= Math.Min((long)line + 120, endLine)) end = text.Length;
            last = n;
            if (paged && text.Length >= fullPreviewBytes && found) break;
        }

        if (!found) throw new IOException("This line no longer exists in the file.");
        var source = text.ToString();
        var language = SourceSyntax.LanguageId(path);
        var folds = SourceSyntax.Folds(source, language, ct);
        return new(source, start, end, first, last, paged, clipped, language, folds);
    }
}
