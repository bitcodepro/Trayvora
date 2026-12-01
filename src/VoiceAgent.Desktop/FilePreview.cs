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
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Platform.Storage;
using Microsoft.Win32.SafeHandles;
using SkiaSharp;

namespace VoiceAgent.Desktop;

internal sealed class FilePreview : Border, IDisposable
{
    private const long MaxTextBytes = 32L * 1024 * 1024;
    private const long MaxImageBytes = 24L * 1024 * 1024;
    private const long MaxImagePixels = 16_000_000;
    private static readonly Regex Location = new(@"^(?<path>.+?)(?:(?::|#L)(?<line>\d+)(?:-L?(?<end>\d+))?)?$", RegexOptions.CultureInvariant);
    private static readonly FontFamily Mono = new("Cascadia Mono, Consolas");
    private static readonly HashSet<string> Extensions = new(
        ".cs .csproj .sln .slnx .fs .vb .cpp .cc .h .hpp .c .go .rs .py .js .mjs .tsx .jsx .ts .css .html .xml .xaml .axaml .md .txt .json .jsonl .yaml .yml .toml .ini .cfg .log .ps1 .sh .sql .java .kt .swift .rb .php .diff .patch .csv .props .targets .svg".Split(' '),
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

    internal static string ResolvePath(string path, bool mustExist, params string?[] roots)
    {
        if (!IsSupportedPath(path)) throw new IOException("Unsupported file reference.");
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

    public FilePreview(string reference, string? workspace, string? attachments, Action<DiscussionTarget, string> reply, bool literalPath = false, bool preferDiff = false, Action<DiscussionTarget, DiffComment>? comment = null)
    {
        Focusable = true;
        Padding = new Thickness(16);
        Background = TrayvoraTheme.Surface;
        var location = literalPath ? (Path: reference, Line: 1, End: 1) : Parse(reference);
        var title = TrayvoraTheme.Heading(Path.GetFileName(location.Path));
        var status = TrayvoraTheme.Hint("");
        status.TextTrimming = TextTrimming.CharacterEllipsis;
        status.TextWrapping = TextWrapping.NoWrap;
        var text = new TextBox { IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.NoWrap, FontFamily = Mono, FontSize = 12 };
        text.Classes.Add("bare");
        var diffText = SplitColumn();
        var unifiedScroll = new ScrollViewer { Content = diffText };
        var image = new Image { Stretch = Stretch.Uniform, HorizontalAlignment = HorizontalAlignment.Center };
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
        var toCodex = new Button { Content = "Ask Codex", IsEnabled = false };
        var toClaude = new Button { Content = "Ask Claude", IsEnabled = false };
        var source = new Button { Content = "Source", IsEnabled = false };
        var unified = new Button { Content = "Unified diff", IsEnabled = false };
        var sideBySide = new Button { Content = "Split diff", IsEnabled = false };
        var modes = new WrapPanel { ItemSpacing = 6, LineSpacing = 4, Children = { source, unified, sideBySide, choose } };
        HeaderActions = TrayvoraTheme.Row(close);
        var identity = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 6, Children =
        {
            new StackPanel { Spacing = 2, Children = { status, title } }, HeaderActions,
        } };
        Grid.SetColumn(HeaderActions, 1);
        var header = new StackPanel { Spacing = 8, Children = { identity, modes, TrayvoraTheme.Divider() } };
        FooterActions = new WrapPanel { ItemSpacing = 6, LineSpacing = 4, Children = { toCodex, toClaude } };
        var grid = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), RowSpacing = 10 };
        Grid.SetRow(body, 1);
        Grid.SetRow(FooterActions, 2);
        grid.Children.AddRange([header, body, FooterActions]);
        Child = grid;
        TrayvoraTheme.StyleControls(source, unified, sideBySide, toCodex, toClaude, close, choose);
        foreach (var button in new[] { source, unified, sideBySide }) button.Classes.Add("chip");

        string? file = null;
        string? baseFolder = workspace;
        string excerpt = "";
        string version = "";
        var mode = PreviewMode.Source;
        var loading = false;
        FileDiff? changes = null;
        string? pickedFile = null;
        var ct = _lifetime.Token;
        void Quote(DiscussionTarget to)
        {
            if (file is null || loading) return;
            if (changes is not null && mode != PreviewMode.Source && comment is not null)
            {
                var onBase = ReferenceEquals(body.Content, split) && !string.IsNullOrEmpty(before.SelectedText);
                var block = ReferenceEquals(body.Content, split) ? onBase ? before : after : diffText;
                var side = ReferenceEquals(block, before) ? "base diff rows" : ReferenceEquals(block, after) ? "working diff rows" : "unified diff rows";
                var displayed = ReferenceEquals(block, before) ? changes.Before : ReferenceEquals(block, after) ? changes.After : changes.Unified;
                // Match the platform line endings used by Avalonia's inline LineBreak selection.
                if (ReferenceEquals(block, diffText) && diffText.Inlines?.Count > 0)
                    displayed = displayed.ReplaceLineEndings(Environment.NewLine);
                comment(to, DiffComment.Capture(file, baseFolder ?? Path.GetDirectoryName(file)!, changes, side,
                    displayed, block.SelectionStart, block.SelectionEnd));
                CloseRequested?.Invoke();
                return;
            }
            var selected = ReferenceEquals(body.Content, split) ? before.SelectedText is { Length: > 0 } left ? left : after.SelectedText
                : ReferenceEquals(body.Content, unifiedScroll) ? diffText.SelectedText : text.SelectedText;
            var value = string.IsNullOrEmpty(selected) ? excerpt : selected;
            reply(to, $"Review {file} ({version}):\n\n{value[..Math.Min(value.Length, 120_000)]}\n\n");
            CloseRequested?.Invoke();
        }

        async Task Load(PreviewMode requested, string? picked = null)
        {
            if (loading || ct.IsCancellationRequested) return;
            loading = true;
            source.IsEnabled = unified.IsEnabled = sideBySide.IsEnabled = choose.IsEnabled = false;
            toCodex.IsEnabled = toClaude.IsEnabled = false;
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

                // A user-picked source is explicitly scoped to its own folder.
                var path = pickedFile is null
                    ? ResolvePath(location.Path, mustExist: false, workspace, attachments)
                    : ResolvePath(pickedFile, mustExist: true, baseFolder);
                file = path;
                title.Text = Path.GetFileName(path);
                var isImage = ComposerAttachments.IsImage(path);
                var line = pickedFile is null ? location.Line : 1;
                var end = pickedFile is null ? location.End : 1;
                mode = requested == PreviewMode.Source && !File.Exists(path) && !isImage ? PreviewMode.Unified : requested;
                if (mode == PreviewMode.Source && isImage)
                {
                    var bitmap = await Task.Run(() => ReadImage(path, 1600), ct);
                    if (ct.IsCancellationRequested) { bitmap.Dispose(); return; }
                    var previous = _bitmap;
                    image.Source = _bitmap = bitmap;
                    previous?.Dispose();
                    body.Content = image;
                    version = $"{bitmap.PixelSize.Width} × {bitmap.PixelSize.Height} preview";
                    excerpt = "";
                }
                else if (mode == PreviewMode.Source)
                {
                    var page = await Task.Run(() => ReadPage(path, line, end), ct);
                    if (ct.IsCancellationRequested) return;
                    body.Content = text;
                    text.Text = page.Text;
                    excerpt = page.Text[page.Start..page.End];
                    if (!literalPath || line != 1)
                    {
                        text.CaretIndex = page.End;
                        text.SelectionStart = page.Start;
                        text.SelectionEnd = page.End;
                    }
                    version = $"line {line} · current file on disk";
                }
                else
                {
                    changes ??= await FileDiff.ReadAsync(path, pickedFile is null ? baseFolder : null, ct);
                    if (ct.IsCancellationRequested) return;
                    excerpt = changes.Unified;
                    version = $"{changes.Base} → file on disk";
                    if (mode == PreviewMode.Split && (changes.Before.Length > 0 || changes.After.Length > 0))
                    {
                        before.Text = changes.Before;
                        after.Text = changes.After;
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
                ToolTip.SetTip(status, path);
                choose.IsVisible = false;
                toCodex.IsEnabled = toClaude.IsEnabled = !isImage;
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
                        unified.IsEnabled = sideBySide.IsEnabled = !ComposerAttachments.IsImage(file);
                        TrayvoraTheme.SetSelected(source, mode == PreviewMode.Source);
                        TrayvoraTheme.SetSelected(unified, mode == PreviewMode.Unified);
                        TrayvoraTheme.SetSelected(sideBySide, mode == PreviewMode.Split);
                    }
                }
            }
        }

        toCodex.Click += (_, _) => Quote(DiscussionTarget.Codex);
        toClaude.Click += (_, _) => Quote(DiscussionTarget.Claude);
        close.Click += (_, _) => CloseRequested?.Invoke();
        KeyDown += (_, args) => { if (args.Key == Key.Escape) { args.Handled = true; CloseRequested?.Invoke(); } };
        source.Click += async (_, _) => { changes = null; await Load(PreviewMode.Source); };
        unified.Click += async (_, _) => await Load(PreviewMode.Unified);
        sideBySide.Click += async (_, _) => await Load(PreviewMode.Split);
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
        _ = Load(preferDiff && !ComposerAttachments.IsImage(location.Path) ? PreviewMode.Unified : PreviewMode.Source);
    }

    private static void FormatDiff(SelectableTextBlock target, string text)
    {
        target.Text = null;
        target.Inlines?.Clear();
        var lines = text.Replace("\r\n", "\n", StringComparison.Ordinal).Split('\n');
        if (lines.Length > 2000 || target.Inlines is not { } inlines)
        {
            target.Text = text;
            return;
        }
        for (var index = 0; index < lines.Length; index++)
        {
            var line = lines[index];
            var run = new Run(line);
            if (line.StartsWith('+')) run.Background = TrayvoraTheme.DiffAddition;
            else if (line.StartsWith('-')) run.Background = TrayvoraTheme.DiffRemoval;
            else if (line.StartsWith('@')) run.Foreground = TrayvoraTheme.Muted;
            inlines.Add(run);
            if (index + 1 < lines.Length) inlines.Add(new LineBreak());
        }
    }

    private enum PreviewMode { Source, Unified, Split }

    private static SelectableTextBlock SplitColumn() => new() { FontFamily = Mono, FontSize = 12, TextWrapping = TextWrapping.NoWrap };

    private static Control DiffSide(string title, Control text) => new StackPanel
    {
        Spacing = 4,
        Children =
        {
            TrayvoraTheme.Hint(title),
            new ScrollViewer { HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled, Content = text },
        },
    };

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _lifetime.Cancel();
        _lifetime.Dispose();
        Child = null;
        _bitmap?.Dispose();
        _bitmap = null;
    }

    internal static (string Text, int Start, int End) ReadPage(string path, int line, int endLine)
    {
        using var file = OpenRead(path);
        if (file.Length > MaxTextBytes) throw new IOException("Preview supports text files up to 32 MiB.");
        using var reader = new StreamReader(file);
        var text = new StringBuilder();
        int start = 0, end = 0;
        var last = Math.Min((long)endLine, (long)line + 120) + 60;
        for (long n = 1; n <= last; n++)
        {
            if (file.Position > MaxTextBytes) throw new IOException("The requested line is beyond the preview limit.");
            var row = reader.ReadLine();
            if (row is null)
            {
                if (n == 1 && line == 1) break;
                if (n <= line) throw new IOException("This line no longer exists in the file.");
                break;
            }
            if (row.Contains('\0')) throw new IOException("This is a binary file.");
            if (n < line - 35) continue;
            if (n == line) start = text.Length;
            text.Append(n.ToString().PadLeft(5)).Append("  ").Append(row.AsSpan(0, Math.Min(row.Length, 1600))).AppendLine();
            if (n >= line && n <= endLine) end = text.Length;
        }
        return (text.ToString(), start, end);
    }
}
