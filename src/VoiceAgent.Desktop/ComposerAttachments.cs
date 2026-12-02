using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Platform.Storage;

namespace VoiceAgent.Desktop;

/// <summary>
/// Files attached to the next Sessions message: dropped on the window, pasted (images and files from the
/// clipboard) or chosen with the paperclip. Each file is copied into the session's attachments folder, which both
/// agents can read, and the message lists the copies' paths.
/// </summary>
internal sealed class ComposerAttachments
{
    public const long MaxFileBytes = 200L * 1024 * 1024;
    private readonly List<string> _files = [];
    private readonly Func<string?> _folder;
    private readonly Func<bool>? _startSession;
    private readonly HashSet<string> _ownedDraftFiles = new(StringComparer.OrdinalIgnoreCase);

    public ComposerAttachments(Func<string?> folder, Func<bool>? startSession = null)
    {
        _folder = folder;
        _startSession = startSession;
        Chips = new WrapPanel { ItemSpacing = 6, LineSpacing = 6, IsVisible = false };
    }

    /// <summary>The attached files, shown above the text box with a × to remove each.</summary>
    public WrapPanel Chips { get; }

    public IReadOnlyList<string> Files => _files;

    public event Action<string>? Problem;
    public event Action? Changed;
    public event Action<string>? OpenPreview;

    /// <summary>Copies files into the session folder and adds them; returns how many were added.</summary>
    public int AddFiles(IEnumerable<string> paths)
    {
        var added = 0;
        var selected = paths.ToArray();
        if (selected.Length == 0) return 0;
        if (EnsureFolder() is null) return 0;
        foreach (var path in selected)
        {
            try
            {
                if (Directory.Exists(path)) { Problem?.Invoke($"Folders cannot be attached: {Path.GetFileName(path)}."); continue; }
                var info = new FileInfo(path);
                if (!info.Exists) continue;
                if (info.Length > MaxFileBytes) { Problem?.Invoke($"{info.Name} is larger than 200 MB."); continue; }
                var target = Target(info.Name);
                File.Copy(path, target);
                Remember(target);
                added++;
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or NotSupportedException or ArgumentException)
            {
                Problem?.Invoke($"Could not attach {Path.GetFileName(path)}: {error.Message}");
            }
        }
        if (added > 0) Redraw();
        return added;
    }

    private (CancellationTokenSource Stop, string Folder)? _copy;
    public bool Copying => _copy is not null;

    internal bool CopyingInto(string folder) =>
        _copy is { } copy && string.Equals(copy.Folder, folder, StringComparison.OrdinalIgnoreCase);

    public async Task AddFilesAsync(IEnumerable<string> paths)
    {
        if (_copy is not null) return;
        var selected = paths.ToArray();
        if (selected.Length == 0) return;
        var folder = EnsureFolder();
        if (folder is null) return;
        using var stop = new CancellationTokenSource();
        _copy = (stop, folder);
        Changed?.Invoke();
        try
        {
            foreach (var path in selected)
            {
                stop.Token.ThrowIfCancellationRequested();
                if (folder != _folder()) return;
                try
                {
                    var info = new FileInfo(path);
                    if (!info.Exists) { Problem?.Invoke($"File unavailable: {info.Name}."); continue; }
                    if (info.Length > MaxFileBytes) { Problem?.Invoke($"{info.Name} is larger than 200 MiB."); continue; }
                    var target = Target(info.Name);
                    using var source = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, 65536, true);
                    var dest = new FileStream(target, FileMode.CreateNew, FileAccess.Write, FileShare.None, 65536, true);
                    try
                    {
                        using (dest) await source.CopyToAsync(dest, stop.Token);
                        stop.Token.ThrowIfCancellationRequested();
                        if (folder != _folder()) throw new OperationCanceledException();
                    }
                    catch { TryDelete(target); throw; }
                    Remember(target);
                }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException or NotSupportedException)
                {
                    Problem?.Invoke($"Could not attach {Path.GetFileName(path)}: {error.Message}");
                }
            }
        }
        catch (OperationCanceledException) when (stop.IsCancellationRequested || folder != _folder()) { }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException) { Problem?.Invoke(error.Message); }
        finally { _copy = null; Redraw(); }
    }

    public void CancelCopy() => _copy?.Stop.Cancel();

    /// <summary>Saves a pasted or dropped picture as PNG and attaches it.</summary>
    public bool AddImage(Bitmap image)
    {
        if (_copy is not null || EnsureFolder() is null) return false;
        string? target = null;
        var created = false;
        try
        {
            if ((long)image.PixelSize.Width * image.PixelSize.Height > 16_000_000)
                throw new IOException("Pasted images can be up to 16 megapixels.");
            target = Target($"image-{DateTimeOffset.Now:yyyyMMdd-HHmmss}.png");
#pragma warning disable CS0618 // PNG by default; the options overload adds nothing here
            using (var file = new FileStream(target, FileMode.CreateNew, FileAccess.Write))
            {
                created = true;
                image.Save(file);
            }
#pragma warning restore CS0618
            Remember(target);
            Redraw();
            return true;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or InvalidOperationException or ArgumentException)
        {
            if (created && target is not null) TryDelete(target);
            Problem?.Invoke("Could not save the pasted image: " + error.Message);
            return false;
        }
    }

    private const string ListHeader = "[Attached files — open them before answering:]";

    public static string WithoutFiles(string text)
    {
        var marker = text.LastIndexOf("\n\n" + ListHeader, StringComparison.Ordinal);
        return marker >= 0 ? text[..marker] : text;
    }

    public static string WithFiles(string text, IReadOnlyList<string> files) =>
        files.Count == 0 ? text
            : text + "\n\n" + ListHeader + "\n" + string.Join("\n", files.Select(file => "- " + file));

    /// <summary>
    /// Moves attachments that were copied into another session's folder (the user switched sessions after attaching)
    /// into <paramref name="folder"/>, so the agent of this session can read them; returns the files to send.
    /// </summary>
    public IReadOnlyList<string> MoveInto(string folder)
    {
        var root = Root(folder);
        for (var i = 0; i < _files.Count; i++)
        {
            if (Inside(_files[i], root)) continue;
            PrepareFolder(folder);
            var target = Free(folder, Path.GetFileName(_files[i]));
            var source = _files[i];
            // Restoring a message for editing borrows its existing attachment.
            if (_ownedDraftFiles.Contains(source))
            {
                File.Move(source, target);
                _ownedDraftFiles.Remove(source);
            }
            else File.Copy(source, target);
            _ownedDraftFiles.Add(target);
            _files[i] = target;
        }
        Redraw();
        return [.. _files];
    }

    /// <summary>
    /// Attached files named in a saved message (used when it is forwarded): only existing files whose full path lies
    /// inside <paramref name="folder"/>; "..", other drives and links that lead elsewhere are refused.
    /// </summary>
    public static IReadOnlyList<string> FilesIn(string text, string folder)
    {
        var root = Root(folder);
        var marker = text.LastIndexOf(ListHeader, StringComparison.Ordinal);
        if (marker < 0) return [];
        var found = new List<string>();
        foreach (var line in text[(marker + ListHeader.Length)..].Split('\n'))
        {
            if (!line.StartsWith("- ", StringComparison.Ordinal)) continue;
            string path;
            try { path = Path.GetFullPath(line[2..].Trim()); }
            catch (Exception error) when (error is ArgumentException or NotSupportedException or PathTooLongException) { continue; }
            if (Inside(path, root) && File.Exists(path) && !found.Contains(path, StringComparer.OrdinalIgnoreCase)) found.Add(path);
        }
        return found;
    }

    private static string Root(string folder) => Path.GetFullPath(folder).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;

    /// <summary>True when <paramref name="file"/> resolves to a plain file directly inside the folder <paramref name="root"/>.</summary>
    internal static bool Inside(string file, string root)
    {
        try
        {
            var full = Path.GetFullPath(file);
            if (!string.Equals(Path.GetDirectoryName(full) + Path.DirectorySeparatorChar, root, StringComparison.OrdinalIgnoreCase)) return false;
            var info = new FileInfo(full);
            if (!info.Exists || info.Attributes.HasFlag(FileAttributes.ReparsePoint)) return false;
            for (var directory = info.Directory; directory is not null; directory = directory.Parent)
                if (directory.Attributes.HasFlag(FileAttributes.ReparsePoint)) return false;
            return true;
        }
        catch (Exception error) when (error is ArgumentException or NotSupportedException or PathTooLongException or IOException or UnauthorizedAccessException)
        {
            return false;
        }
    }

    public void Restore(IEnumerable<string> files)
    {
        _files.Clear();
        _ownedDraftFiles.Clear();
        CancelCopy();
        if (_folder() is { } folder)
        {
            var root = Root(folder);
            _files.AddRange(files.Where(file => Inside(file, root)).Distinct(StringComparer.OrdinalIgnoreCase));
        }
        Redraw();
    }

    public void Clear()
    {
        _files.Clear();
        _ownedDraftFiles.Clear();
        Redraw();
    }

    private string? EnsureFolder()
    {
        if (_folder() is { } folder) return folder;
        if (_startSession?.Invoke() == true && _folder() is { } created) return created;
        Problem?.Invoke("Open or start a session first.");
        return null;
    }

    /// <summary>A free file name in the session's attachments folder.</summary>
    private string Target(string name)
    {
        var folder = _folder() ?? throw new IOException("Open or start a session first.");
        PrepareFolder(folder);
        var safe = string.Concat(Path.GetFileName(name).Select(c => Path.GetInvalidFileNameChars().Contains(c) ? '_' : c));
        if (safe.Length == 0) safe = "file";
        return Free(folder, safe);
    }

    private static void PrepareFolder(string folder)
    {
        var ancestor = new DirectoryInfo(folder);
        // Validate the nearest existing ancestor before creating any directories.
        while (!ancestor.Exists && ancestor.Parent is { } parent)
        {
            var attributes = ancestor.Attributes;
            if (attributes != (FileAttributes)(-1) && (attributes & FileAttributes.ReparsePoint) != 0)
                throw new IOException("The attachments folder points outside the session.");
            ancestor = parent;
        }
        LocalActions.Workspace(ancestor.FullName);
        Directory.CreateDirectory(folder);
        LocalActions.Workspace(folder);
    }

    private static string Free(string folder, string safe)
    {
        var stem = Path.GetFileNameWithoutExtension(safe);
        var extension = Path.GetExtension(safe);
        var target = Path.Combine(folder, safe);
        for (var i = 2; File.Exists(target); i++) target = Path.Combine(folder, $"{stem} ({i}){extension}");
        return target;
    }

    private void Remember(string file)
    {
        _files.Add(file);
        _ownedDraftFiles.Add(file);
    }

    private static void TryDelete(string path)
    {
        try { File.Delete(path); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }

    private void Redraw()
    {
        Chips.Children.Clear();
        var folder = _folder();
        var thumbnailCount = 0;
        foreach (var file in _files)
        {
            var remove = new Button { Content = "×", Padding = new Thickness(6, 0), MinHeight = 0, FontSize = 13 };
            TrayvoraTheme.Ghost(remove);
            ToolTip.SetTip(remove, "Remove this attachment");
            Avalonia.Automation.AutomationProperties.SetName(remove, "Remove " + Path.GetFileName(file));
            var path = file;
            remove.Click += (_, _) =>
            {
                _files.Remove(path);
                if (_ownedDraftFiles.Remove(path) && _folder() is { } current && Inside(path, Root(current)))
                    TryDelete(path);
                Redraw();
            };
            var label = Path.GetFileName(file);
            Control name;
            if (folder is not null && IsImage(file) && thumbnailCount++ < 8)
                name = LocalImageCard.Create(label, () => FilePreview.ReadThumbnailAsync(FilePreview.ReferenceForPath(path), null, folder),
                    OpenPreview is { } open ? () => open(path) : null, compact: true);
            else
            {
                var text = new TextBlock { Text = label, FontSize = 12, VerticalAlignment = VerticalAlignment.Center, MaxWidth = 260, TextTrimming = TextTrimming.CharacterEllipsis };
                if (OpenPreview is { } view && FilePreview.IsSupportedPath(path))
                {
                    var preview = new Button { Content = text, Padding = new Thickness(4, 2) };
                    TrayvoraTheme.Ghost(preview);
                    preview.Click += (_, _) => view(path);
                    name = preview;
                }
                else name = text;
            }
            Chips.Children.Add(new Border
            {
                Background = TrayvoraTheme.Elevated, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(1),
                CornerRadius = new CornerRadius(8), Padding = new Thickness(8, 2, 2, 2),
                Child = new StackPanel
                {
                    Orientation = Orientation.Horizontal, Spacing = 4,
                    Children =
                    {
                        name,
                        remove,
                    },
                },
            });
        }
        Chips.IsVisible = _files.Count > 0;
        Changed?.Invoke();
    }

    internal static bool IsImage(string file) =>
        Path.GetExtension(file).ToLowerInvariant() is ".png" or ".jpg" or ".jpeg" or ".gif" or ".bmp" or ".webp";

    /// <summary>Pastes <paramref name="text"/> over the selection or at the cursor, as a normal paste would.</summary>
    internal static void InsertAtCaret(TextBox box, string text)
    {
        var current = box.Text ?? "";
        var start = Math.Clamp(Math.Min(box.SelectionStart, box.SelectionEnd), 0, current.Length);
        var end = Math.Clamp(Math.Max(box.SelectionStart, box.SelectionEnd), 0, current.Length);
        if (start == end) start = end = Math.Clamp(box.CaretIndex, 0, current.Length);
        box.Text = current[..start] + text + current[end..];
        box.SelectionStart = box.SelectionEnd = box.CaretIndex = start + text.Length;
    }

    /// <summary>Drop handling for a control: files and pictures dragged onto it are attached.</summary>
    public void AcceptDrops(Control target, Action<bool> highlight)
    {
        DragDrop.SetAllowDrop(target, true);
        void Over(object? sender, DragEventArgs args)
        {
            var any = args.DataTransfer.Contains(DataFormat.File) || args.DataTransfer.Contains(DataFormat.Bitmap);
            args.DragEffects = any ? DragDropEffects.Copy : DragDropEffects.None;
            highlight(any);
            args.Handled = true;
        }
        target.AddHandler(DragDrop.DragEnterEvent, Over);
        target.AddHandler(DragDrop.DragOverEvent, Over);
        target.AddHandler(DragDrop.DragLeaveEvent, (_, _) => highlight(false));
        target.AddHandler(DragDrop.DropEvent, async (_, args) =>
        {
            highlight(false);
            args.Handled = true;
            if (args.DataTransfer.TryGetFiles() is { } files)
                await AddFilesAsync(files.Select(file => file.TryGetLocalPath()).OfType<string>());
            else if (args.DataTransfer.TryGetBitmap() is { } image)
                AddImage(image);
        });
    }

    /// <summary>Ctrl+V in <paramref name="box"/>: a picture or files on the clipboard are attached, text is pasted as usual.</summary>
    public void HandlePaste(TextBox box)
    {
        box.AddHandler(InputElement.KeyDownEvent, async (_, args) =>
        {
            var paste = (args.Key == Key.V && args.KeyModifiers.HasFlag(KeyModifiers.Control)) ||
                        (args.Key == Key.Insert && args.KeyModifiers.HasFlag(KeyModifiers.Shift));
            if (!paste || TopLevel.GetTopLevel(box)?.Clipboard is not { } clipboard) return;
            args.Handled = true;
            var folder = _folder();
            bool Current()
            {
                if (folder == _folder()) return true;
                Problem?.Invoke("The active session changed. Paste again in the intended session.");
                return false;
            }
            try
            {
                if (await clipboard.TryGetFilesAsync() is { Length: > 0 } files)
                {
                    if (Current()) await AddFilesAsync(files.Select(file => file.TryGetLocalPath()).OfType<string>());
                    return;
                }
                if (await clipboard.TryGetTextAsync() is { Length: > 0 } text)
                {
                    if (Current()) InsertAtCaret(box, text);
                    return;
                }
                if (await clipboard.TryGetBitmapAsync() is { } image)
                {
                    using (image)
                        if (Current()) AddImage(image);
                }
            }
            catch (Exception error) when (error is InvalidOperationException or IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException)
            {
                Problem?.Invoke("Could not read the clipboard.");
            }
        }, Avalonia.Interactivity.RoutingStrategies.Tunnel);
    }
}
