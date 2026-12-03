using System.ComponentModel;
using System.Text.Json;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Avalonia.Threading;

namespace VoiceAgent.Desktop;

internal sealed class WorkspaceExplorer : UserControl, IDisposable
{
    private const int MaxAddedFolders = 12;
    private const int MaxFolderEntries = 400;
    private static readonly StringComparer Paths = OperatingSystem.IsWindows() ? StringComparer.OrdinalIgnoreCase : StringComparer.Ordinal;
    private static readonly Geometry FolderIcon = Geometry.Parse("F0 M0,3 L5,3 7,5 15,5 15,13 0,13 Z M1,4 L4.6,4 6.6,6 14,6 14,12 1,12 Z");
    private static readonly Geometry FileIcon = Geometry.Parse("M3,1 L10,1 13,4 13,14 3,14 Z M5,7 L11,7 11,8 5,8 Z M5,10 L10,10 10,11 5,11 Z");
    private readonly Action<string, string> _openFile;
    private readonly string _settingsFile;
    private readonly CancellationTokenSource _lifetime = new();
    private readonly SemaphoreSlim _readers = new(2);
    private readonly Dictionary<string, Root> _roots = new(Paths);
    private readonly List<string> _added = [];
    private string[] _workspace = [];
    private bool _sessionOnly;
    private IEnumerable<string> VisibleRoots => _sessionOnly ? _workspace : _workspace.Concat(_added).Distinct(Paths);
    private Task _save = Task.CompletedTask;
    private readonly TreeView _tree = new() { ClipToBounds = true };
    private readonly CheckBox _includeWorkspace = new() { Content = "Show session workspace", IsChecked = true, FontSize = 12 };
    private readonly CheckBox _changes = new() { Content = "Show only changes (0)", FontSize = 12 };
    private readonly TextBlock _notice = new() { FontSize = 12, Foreground = TrayvoraTheme.Muted, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(10, 4) };
    private readonly Button _add = SmallButton("+", "Add folder");
    private readonly Button _refresh = SmallButton("↻", "Refresh folders and Git status");
    private readonly Border _emptyContext;
    private readonly TextBlock _emptyContextHint = TrayvoraTheme.Hint("");
    private readonly DispatcherTimer _watchTimer = new() { Interval = TimeSpan.FromMilliseconds(400) };
    private CancellationTokenSource? _activation;
    private bool _active = true;
    private bool _attached;
    private bool _disposed;

    private sealed class Root(string path) : IDisposable
    {
        public string Path { get; } = path;
        public CancellationTokenSource Lifetime { get; } = new();
        public Node Node { get; set; } = null!;
        public IReadOnlyDictionary<string, string> Changes { get; set; } = new Dictionary<string, string>(Paths);
        public string? GitDetail { get; set; }
        public Dictionary<string, string> Repositories { get; set; } = new(Paths);
        public string? GitDirectory { get; set; }
        public FileSystemWatcher? Watcher { get; set; }
        public FileSystemWatcher? GitWatcher { get; set; }
        public long ChangedAt;
        public int WatcherFailed;
        public bool Refreshing { get; set; }
        public bool RefreshAgain { get; set; }

        public void Dispose()
        {
            StopWatching();
            Lifetime.Cancel();
            Lifetime.Dispose();
        }

        public void StopWatching()
        {
            Watcher?.Dispose();
            GitWatcher?.Dispose();
            Watcher = GitWatcher = null;
        }
    }

    private sealed class Node(Root root, string path, bool directory)
    {
        public Root Root { get; } = root;
        public string Path { get; } = path;
        public bool Directory { get; } = directory;
        public TreeViewItem Item { get; } = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
        public TextBlock Badge { get; } = new() { FontSize = 11, FontWeight = FontWeight.SemiBold, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(7, 0, 0, 0) };
        public List<Node> Children { get; set; } = [];
        public TreeViewItem? Placeholder { get; set; }
        public bool Attached { get; set; } = true;
        public bool Loaded { get; set; }
        public bool Traversable { get; set; }
        public int Revision { get; set; }
    }

    private sealed record Entry(string Path, bool Directory, string? Status = null);
    private sealed record FolderItems(IReadOnlyList<Entry> Items, string? Notice = null, bool Traversable = true);

    public WorkspaceExplorer(Action<string, string> openFile, string? settingsDirectory = null, Action? openTerminal = null,
        Func<Task>? chooseSessionWorkspace = null, Func<Task>? clearSessionWorkspace = null)
    {
        _openFile = openFile;
        _tree.Resources.ThemeDictionaries[Avalonia.Styling.ThemeVariant.Light] = new ResourceDictionary
        {
            ["TreeViewItemBackgroundPointerOver"] = TrayvoraTheme.Hover,
            ["TreeViewItemBackgroundPressed"] = TrayvoraTheme.AccentSoft,
            ["TreeViewItemBackgroundSelected"] = TrayvoraTheme.AccentSoft,
            ["TreeViewItemBackgroundSelectedPointerOver"] = TrayvoraTheme.RoleBrush("button-pressed-bg"),
            ["TreeViewItemBackgroundSelectedPressed"] = TrayvoraTheme.RoleBrush("accent-pressed"),
            ["TreeViewItemForegroundSelected"] = TrayvoraTheme.Text,
            ["TreeViewItemForegroundSelectedPointerOver"] = TrayvoraTheme.Text,
            ["TreeViewItemForegroundSelectedPressed"] = TrayvoraTheme.Text,
        };
        _settingsFile = Path.Combine(settingsDirectory ?? Environment.GetEnvironmentVariable("VOICEAGENT_SETTINGS_DIR")
            ?? Path.Combine(AppContext.BaseDirectory, "settings"), "explorer-roots.json");

        var title = new TextBlock
        {
            Text = "WORKSPACE", FontSize = 11, LetterSpacing = 1.1,
            Foreground = TrayvoraTheme.Muted, VerticalAlignment = VerticalAlignment.Center,
        };
        var toolbar = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto,Auto"), ColumnSpacing = 3, Margin = new Thickness(10, 7, 7, 3) };
        toolbar.Children.Add(title);
        Grid.SetColumn(_add, 1);
        toolbar.Children.Add(_add);
        Grid.SetColumn(_refresh, 2);
        toolbar.Children.Add(_refresh);
        ChangedFilesUpdated += () => _changes.Content = $"Show only changes ({ChangedFiles.Count})";
        AutomationProperties.SetName(_changes, "Show only changes");
        ToolTip.SetTip(_changes, "Filter the tree to changed files.");
        ToolTip.SetTip(_includeWorkspace, "Show folders bound to this session in the file tree.");
        var contextOptions = new StackPanel
        {
            Spacing = 4, Children =
            {
                new TextBlock { Text = "SESSION CONTEXT", FontSize = 11, LetterSpacing = 1.0, Foreground = TrayvoraTheme.Muted },
                _includeWorkspace, _changes,
            },
        };
        if (openTerminal is not null)
        {
            var terminal = new Button { Content = "Open terminal", FontSize = 12, Padding = new Thickness(4, 2) };
            TrayvoraTheme.Ghost(terminal);
            terminal.Click += (_, _) => openTerminal();
            contextOptions.Children.Add(terminal);
        }
        var details = new Border
        {
            BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(0, 1, 0, 0),
            Margin = new Thickness(12, 16, 12, 0), Padding = new Thickness(0, 10, 0, 0), Child = contextOptions,
        };
        _emptyContext = new Border
        {
            Padding = new Thickness(9), Child = _emptyContextHint,
        };
        var fileTree = new Border
        {
            Background = TrayvoraTheme.Surface, BorderBrush = TrayvoraTheme.Border, BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(6), Margin = new Thickness(9, 0), Padding = new Thickness(2, 3),
            Child = new Grid { Children = { _tree, _emptyContext } }, MaxHeight = 350,
        };
        Content = new ScrollViewer
        {
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            Content = new StackPanel { Children = { toolbar, fileTree, details, _notice } },
        };
        if (chooseSessionWorkspace is not null)
        {
            AutomationProperties.SetName(_add, "Choose session workspace");
            ToolTip.SetTip(_add, "Choose session workspace");
            _add.Click += async (_, _) => await chooseSessionWorkspace();
            var menu = new ContextMenu();
            var choose = new MenuItem { Header = "Choose session workspace…" };
            var clear = new MenuItem { Header = "Clear session workspace" };
            var shared = new MenuItem { Header = "Add shared folders…" };
            choose.Click += async (_, _) => await chooseSessionWorkspace();
            clear.Click += async (_, _) => { if (clearSessionWorkspace is not null) await clearSessionWorkspace(); };
            shared.Click += async (_, _) => await AddFoldersAsync();
            menu.ItemsSource = new[] { choose, clear, shared };
            menu.Opening += (_, _) => { clear.IsEnabled = _sessionOnly; };
            _add.ContextMenu = menu;
        }
        else
        {
            _add.IsEnabled = false;
            _add.Click += async (_, _) => await AddFoldersAsync();
        }
        _refresh.Click += (_, _) => RefreshAll();
        _includeWorkspace.IsCheckedChanged += (_, _) => UpdateWorkspaceVisibility();
        _changes.IsCheckedChanged += (_, _) => RefreshAll();
        _watchTimer.Tick += (_, _) => RefreshChangedRoots();
        AttachedToVisualTree += (_, _) => { _attached = true; UpdateWatchers(); };
        DetachedFromVisualTree += (_, _) => { _attached = false; UpdateWatchers(); };
        UpdateNotice();
        _ = LoadFoldersAsync();
    }

    public void SetWorkspace(string? root) => SetWorkspaces([root]);

    public event Action? ChangedFilesUpdated;

    public IReadOnlyList<(string Path, string Workspace)> ChangedFiles => VisibleRoots
        .Where(_roots.ContainsKey)
        .SelectMany(root => _roots[root].Changes.Keys.Order(Paths)
            .Select(path => (Path: path, Workspace: _roots[root].Repositories.GetValueOrDefault(path, root))))
        .GroupBy(change => change.Path, Paths)
        .Select(group => group.MaxBy(change => change.Workspace.Length))
        .ToArray();

    public void SetWorkspaces(IEnumerable<string?> roots, bool sessionOnly = false)
    {
        if (_disposed) return;
        var paths = roots.Select(Normalize).OfType<string>().Distinct(Paths).Take(MaxAddedFolders).ToArray();
        if (_workspace.SequenceEqual(paths, Paths) && _sessionOnly == sessionOnly) return;
        var retained = _sessionOnly != sessionOnly ? paths.Where(_roots.ContainsKey).ToArray() : [];
        _workspace = paths;
        _sessionOnly = sessionOnly;
        ReconcileRoots();
        foreach (var path in retained) _ = RefreshRootAsync(_roots[path]);
    }

    public void SetActive(bool active)
    {
        if (_disposed || _active == active) return;
        _active = active;
        UpdateWatchers();
    }

    private static string? Normalize(string? path)
    {
        if (string.IsNullOrWhiteSpace(path) || !Path.IsPathFullyQualified(path) || path.StartsWith(@"\\", StringComparison.Ordinal)) return null;
        try { return Path.TrimEndingDirectorySeparator(Path.GetFullPath(path)); }
        catch (Exception error) when (error is ArgumentException or IOException or NotSupportedException) { return null; }
    }

    private static Button SmallButton(string content, string title)
    {
        var button = new Button { Content = content, FontSize = 15, Padding = new Thickness(7, 1), MinHeight = 26, MinWidth = 28 };
        TrayvoraTheme.StyleControls(button);
        TrayvoraTheme.Ghost(button);
        ToolTip.SetTip(button, title);
        AutomationProperties.SetName(button, title);
        return button;
    }

    private async Task LoadFoldersAsync()
    {
        try
        {
            var paths = await Task.Run(async () =>
            {
                var file = new FileInfo(_settingsFile);
                if (!file.Exists || file.Length > 64_000) return [];
                using var stream = file.OpenRead();
                return await JsonSerializer.DeserializeAsync<string[]>(stream, cancellationToken: _lifetime.Token) ?? [];
            }, _lifetime.Token);
            if (_disposed) return;
            _added.AddRange(paths.Select(Normalize).OfType<string>().Distinct(Paths).Take(MaxAddedFolders));
            ReconcileRoots();
        }
        catch (OperationCanceledException) when (_disposed) { }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException)
        {
            if (!_disposed) SetNotice("Saved folders could not be loaded.");
        }
        finally
        {
            if (!_disposed) _add.IsEnabled = true;
        }
    }

    internal async Task AddFoldersAsync()
    {
        if (!_add.IsEnabled || TopLevel.GetTopLevel(this)?.StorageProvider is not { CanPickFolder: true } storage) return;
        _add.IsEnabled = false;
        try
        {
            var folders = await storage.OpenFolderPickerAsync(new FolderPickerOpenOptions { Title = "Add project folders", AllowMultiple = true });
            if (_disposed || folders.Count == 0) return;
            var picked = folders.Select(folder => Normalize(folder.TryGetLocalPath())).OfType<string>().Take(MaxAddedFolders).ToArray();
            var accessible = await Task.Run(() => picked.Where(CanAccess).ToArray(), _lifetime.Token);
            if (_disposed) return;
            var additions = accessible.Except(_added, Paths).ToArray();
            _added.AddRange(additions.Take(MaxAddedFolders - _added.Count));
            ReconcileRoots();
            SaveFolders();
            if (accessible.Length == 0) SetNotice("Choose an accessible local folder without links or junctions.");
            else if (additions.Any(root => !_added.Contains(root, Paths))) SetNotice($"You can keep up to {MaxAddedFolders} added folders.");
        }
        catch (OperationCanceledException) when (_disposed) { }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException or InvalidOperationException or Win32Exception)
        {
            if (!_disposed) SetNotice("The folder picker could not open.");
        }
        finally
        {
            if (!_disposed) _add.IsEnabled = true;
        }
    }

    private static bool CanAccess(string folder)
    {
        try { LocalActions.Workspace(folder); return true; }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException) { return false; }
    }

    private void SaveFolders() => _save = SaveFoldersAsync(_save, _added.ToArray());

    private async Task SaveFoldersAsync(Task previous, string[] paths)
    {
        await previous;
        try
        {
            await Task.Run(() =>
            {
                Directory.CreateDirectory(Path.GetDirectoryName(_settingsFile)!);
                var temp = Path.ChangeExtension(_settingsFile, $"{Guid.NewGuid():N}.tmp");
                try
                {
                    File.WriteAllText(temp, JsonSerializer.Serialize(paths));
                    File.Move(temp, _settingsFile, overwrite: true);
                }
                finally
                {
                    File.Delete(temp);
                }
            });
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException)
        {
            if (!_disposed) SetNotice("Added folders could not be saved.");
        }
    }

    private void ReconcileRoots()
    {
        var wanted = VisibleRoots.ToArray();
        foreach (var path in _roots.Keys.Except(wanted, Paths).ToArray())
        {
            var root = _roots[path];
            _roots.Remove(path);
            _tree.Items.Remove(root.Node.Item);
            Detach(root.Node);
            root.Dispose();
        }
        for (var index = 0; index < wanted.Length; index++)
        {
            var path = wanted[index];
            if (_roots.TryGetValue(path, out var root))
            {
                if (_tree.Items.IndexOf(root.Node.Item) != index)
                {
                    _tree.Items.Remove(root.Node.Item);
                    _tree.Items.Insert(index, root.Node.Item);
                }
            }
            else
            {
                root = new Root(path);
                _roots.Add(path, root);
                root.Node = CreateNode(root, new Entry(path, true));
                _tree.Items.Insert(index, root.Node.Item);
                root.Node.Item.IsExpanded = true;
                if (_active && _attached) _ = RefreshRootAsync(root);
            }
            var remove = new MenuItem { Header = "Remove added folder" };
            remove.Click += (_, _) =>
            {
                _added.RemoveAll(item => Paths.Equals(item, path));
                ReconcileRoots();
                SaveFolders();
            };
            root.Node.Item.ContextMenu = _added.Contains(path, Paths) ? new ContextMenu { Items = { remove } } : null;
        }
        UpdateNotice();
        ChangedFilesUpdated?.Invoke();
    }

    private Node CreateNode(Root root, Entry entry)
    {
        var node = new Node(root, entry.Path, entry.Directory);
        var name = Path.GetFileName(entry.Path);
        var label = new TextBlock
        {
            Text = name.Length > 0 ? name : entry.Path, TextTrimming = TextTrimming.CharacterEllipsis, FontSize = 12,
            FontWeight = Paths.Equals(root.Path, entry.Path) ? FontWeight.SemiBold : FontWeight.Normal,
            VerticalAlignment = VerticalAlignment.Center,
        };
        var icon = new PathIcon
        {
            Data = entry.Directory ? FolderIcon : FileIcon, Width = 13, Height = 13,
            Foreground = entry.Directory ? TrayvoraTheme.CodexColor : TrayvoraTheme.Muted,
            VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 6, 0),
        };
        var header = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto"),
            HorizontalAlignment = HorizontalAlignment.Left, MinHeight = 24,
        };
        header.Children.Add(icon);
        Grid.SetColumn(label, 1);
        header.Children.Add(label);
        Grid.SetColumn(node.Badge, 2);
        header.Children.Add(node.Badge);
        node.Item.Header = header;
        ToolTip.SetTip(header, entry.Path);
        AutomationProperties.SetName(node.Item, label.Text);
        SetBadge(node, entry.Status);
        if (entry.Directory)
        {
            SetPlaceholder(node, "Loading…");
            node.Item.Expanded += async (_, args) =>
            {
                if (ReferenceEquals(args.Source, node.Item) && node.Attached
                    && !ReferenceEquals(node, root.Node) && _active && _attached)
                    await RefreshExpandedAsync(node, _activation!.Token);
            };
        }
        else
        {
            node.Item.Tapped += (_, args) => { args.Handled = true; Open(node); };
            node.Item.KeyDown += (_, args) =>
            {
                if (args.Key != Key.Enter) return;
                args.Handled = true;
                Open(node);
            };
        }
        return node;
    }

    private void Open(Node node)
    {
        if (_disposed || !node.Attached) return;
        _openFile(node.Path, node.Root.Repositories.GetValueOrDefault(node.Path, node.Root.Path));
    }

    private static TreeViewItem Placeholder(string message) => new()
    {
        Header = new TextBlock { Text = message, FontSize = 12, Foreground = TrayvoraTheme.Muted, TextWrapping = TextWrapping.Wrap },
        Focusable = false,
    };

    private static void SetPlaceholder(Node node, string? message)
    {
        if (node.Placeholder is not null) node.Item.Items.Remove(node.Placeholder);
        node.Placeholder = message is null ? null : Placeholder(message);
        if (node.Placeholder is not null) node.Item.Items.Add(node.Placeholder);
    }

    private static void SetBadge(Node node, string? code)
    {
        (var label, IBrush? color, var title) = code switch
        {
            "??" => ("?", TrayvoraTheme.Success, "Untracked"),
            "DD" or "AU" or "UD" or "UA" or "DU" or "AA" or "UU" => ("!", TrayvoraTheme.Danger, "Merge conflict"),
            { } status when status.Contains('D') => ("D", TrayvoraTheme.Danger, "Deleted"),
            { } status when status.Contains('A') => ("A", TrayvoraTheme.Success, "Added"),
            { } status when status.Contains('T') => ("T", TrayvoraTheme.Warning, "Type changed"),
            "*" => ("•", TrayvoraTheme.Accent, "Contains Git changes"),
            { } => ("M", TrayvoraTheme.Warning, "Modified"),
            _ => ("", null, ""),
        };
        node.Badge.Text = label;
        node.Badge.Foreground = color;
        node.Badge.IsVisible = code is not null;
        ToolTip.SetTip(node.Badge, string.IsNullOrEmpty(title) ? null : title);
    }

    private void UpdateWorkspaceVisibility()
    {
        var showSessionRoots = _includeWorkspace.IsChecked == true;
        foreach (var (path, root) in _roots)
            root.Node.Item.IsVisible = showSessionRoots || !_sessionOnly && _added.Contains(path, Paths);
        _emptyContext.IsVisible = !_roots.Values.Any(root => root.Node.Item.IsVisible);
        _emptyContextHint.Text = _roots.Count == 0
            ? "Add a workspace folder to browse files and review changes."
            : "Session workspace is hidden.";
    }

    private void UpdateNotice()
    {
        UpdateWorkspaceVisibility();
        SetNotice("");
    }

    private void SetNotice(string message)
    {
        _notice.Text = message;
        _notice.IsVisible = message.Length > 0;
    }

    private void UpdateWatchers()
    {
        if (_disposed) return;
        if (_active && _attached)
        {
            _activation ??= new();
            _watchTimer.Start();
            RefreshAll();
            return;
        }
        StopWatching();
    }

    private void StopWatching()
    {
        _watchTimer.Stop();
        var activation = _activation;
        _activation = null;
        activation?.Cancel();
        activation?.Dispose();
        foreach (var root in _roots.Values) root.StopWatching();
    }

    private bool CanRefresh(Root root) => !_disposed && _active && _attached && root.Node.Attached;

    private void RefreshAll()
    {
        foreach (var root in _roots.Values) _ = RefreshRootAsync(root);
    }

    private void RefreshChangedRoots()
    {
        var now = Environment.TickCount64;
        foreach (var root in _roots.Values)
        {
            var changed = Interlocked.Read(ref root.ChangedAt);
            if (changed != 0 && now - changed >= 350 && !root.Refreshing
                && Interlocked.CompareExchange(ref root.ChangedAt, 0, changed) == changed)
            {
                if (Interlocked.Exchange(ref root.WatcherFailed, 0) != 0) root.StopWatching();
                _ = RefreshRootAsync(root);
            }
        }
    }

    private void EnsureWatcher(Root root)
    {
        if (!CanRefresh(root)) return;
        root.Watcher ??= Watch(root, root.Path, IsRelevantChange);
        if (root.GitDirectory is not { } gitDirectory || Paths.Equals(gitDirectory, Path.Combine(root.Path, ".git"))) return;
        root.GitWatcher ??= Watch(root, gitDirectory, IsGitChange);
    }

    private static FileSystemWatcher? Watch(Root root, string path, Func<string?, bool> relevant)
    {
        FileSystemWatcher? watcher = null;
        try
        {
            watcher = new FileSystemWatcher(path) { IncludeSubdirectories = true, NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName | NotifyFilters.LastWrite };
            void Changed(object _, FileSystemEventArgs args)
            {
                if (relevant(args.Name) || (args is RenamedEventArgs rename && relevant(rename.OldName)))
                    Interlocked.Exchange(ref root.ChangedAt, Environment.TickCount64);
            }
            watcher.Created += Changed;
            watcher.Deleted += Changed;
            watcher.Changed += Changed;
            watcher.Renamed += Changed;
            watcher.Error += (_, _) =>
            {
                Interlocked.Exchange(ref root.WatcherFailed, 1);
                Interlocked.Exchange(ref root.ChangedAt, Environment.TickCount64);
            };
            watcher.EnableRaisingEvents = true;
            return watcher;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException or Win32Exception)
        {
            watcher?.Dispose();
            return null;
        }
    }

    internal static bool IsRelevantChange(string? name)
    {
        if (name is null) return false;
        var path = name.Replace('\\', '/');
        var git = path.StartsWith(".git/", StringComparison.OrdinalIgnoreCase) ? 0 :
            path.IndexOf("/.git/", StringComparison.OrdinalIgnoreCase);
        if (git < 0) return true;
        return IsGitChange(path[(git + (path[git] == '/' ? 6 : 5))..]);
    }

    private static bool IsGitChange(string? name) => name?.Replace('\\', '/').ToLowerInvariant() is { } path
        && (path is "index" or "head" or "packed-refs" or "config" or "config.worktree" or "info/exclude"
            || path.StartsWith("refs/", StringComparison.Ordinal));

    private async Task RefreshRootAsync(Root root)
    {
        if (!CanRefresh(root)) return;
        if (root.Refreshing) { root.RefreshAgain = true; return; }
        root.Refreshing = true;
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(root.Lifetime.Token, _activation!.Token);
        var cancellationToken = lifetime.Token;
        try
        {
            if (!root.Node.Loaded && _changes.IsChecked != true)
            {
                await LoadFolderAsync(root.Node, cancellationToken);
                cancellationToken.ThrowIfCancellationRequested();
                if (!CanRefresh(root)) return;
                if (root.Node.Traversable) EnsureWatcher(root);
            }
            await _readers.WaitAsync(cancellationToken);
            try
            {
                var project = _sessionOnly;
                var (git, repositories) = await Task.Run(async () => project
                    ? await WorkspaceGitStatus.ReadProjectAsync(root.Path, cancellationToken)
                    : (await WorkspaceGitStatus.ReadAsync(root.Path, cancellationToken), new Dictionary<string, string>(Paths)),
                    cancellationToken);
                cancellationToken.ThrowIfCancellationRequested();
                if (!CanRefresh(root)) return;
                root.Changes = git.Paths;
                root.Repositories = repositories;
                root.GitDetail = git.Detail;
                if (!Paths.Equals(root.GitDirectory, git.GitDirectory))
                {
                    root.GitWatcher?.Dispose();
                    root.GitWatcher = null;
                    root.GitDirectory = git.GitDirectory;
                }
                ChangedFilesUpdated?.Invoke();
            }
            finally { _readers.Release(); }
            await RefreshExpandedAsync(root.Node, cancellationToken);
            if (CanRefresh(root) && root.Node.Traversable) EnsureWatcher(root);
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { }
        finally
        {
            root.Refreshing = false;
            if (root.RefreshAgain)
            {
                root.RefreshAgain = false;
                _ = RefreshRootAsync(root);
            }
        }
    }

    private async Task RefreshExpandedAsync(Node node, CancellationToken cancellationToken)
    {
        if (!node.Attached || !CanRefresh(node.Root) || cancellationToken.IsCancellationRequested) return;
        await LoadFolderAsync(node, cancellationToken);
        foreach (var child in node.Children.Where(child => child.Directory && child.Item.IsExpanded).ToArray())
            await RefreshExpandedAsync(child, cancellationToken);
    }

    private async Task LoadFolderAsync(Node node, CancellationToken cancellationToken)
    {
        var revision = ++node.Revision;
        var changes = node.Root.Changes;
        var gitDetail = node.Root.GitDetail;
        var onlyChanges = _changes.IsChecked == true;
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(node.Root.Lifetime.Token, cancellationToken);
        var token = lifetime.Token;
        try
        {
            await _readers.WaitAsync(token);
            FolderItems result;
            try
            {
                result = await Task.Run(() => ReadFolder(node.Path, changes, gitDetail, onlyChanges, token), token);
            }
            finally { _readers.Release(); }
            if (!token.IsCancellationRequested && node.Attached && CanRefresh(node.Root) && revision == node.Revision && onlyChanges == (_changes.IsChecked == true))
            {
                node.Loaded = true;
                node.Traversable = result.Traversable;
                SetChildren(node, result);
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
    }

    private static FolderItems ReadFolder(string folder, IReadOnlyDictionary<string, string> changes, string? gitDetail, bool onlyChanges, CancellationToken token)
    {
        var entries = new Dictionary<string, Entry>(Paths);
        try
        {
            var exists = Directory.Exists(folder);
            if (exists) LocalActions.Workspace(folder);
            if (onlyChanges && gitDetail is not null) return new([], gitDetail, exists);
            var prefix = Path.EndsInDirectorySeparator(folder) ? folder : folder + Path.DirectorySeparatorChar;
            var comparison = OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
            foreach (var change in changes)
            {
                token.ThrowIfCancellationRequested();
                if (!change.Key.StartsWith(prefix, comparison)) continue;
                var relative = change.Key[prefix.Length..];
                var separator = relative.IndexOf(Path.DirectorySeparatorChar);
                var isDirectory = separator >= 0;
                var path = isDirectory ? Path.Combine(folder, relative[..separator]) : change.Key;
                entries.TryAdd(path, new Entry(path, isDirectory, isDirectory ? "*" : change.Value));
            }

            var limited = entries.Count > MaxFolderEntries;
            if (!onlyChanges && exists)
            {
                foreach (var info in new DirectoryInfo(folder).EnumerateFileSystemInfos())
                {
                    token.ThrowIfCancellationRequested();
                    if (string.Equals(info.Name, ".git", StringComparison.OrdinalIgnoreCase)) continue;
                    if (entries.Count >= MaxFolderEntries && !entries.ContainsKey(info.FullName)) { limited = true; break; }
                    FileAttributes attributes;
                    try { attributes = info.Attributes; }
                    catch (Exception error) when (error is IOException or UnauthorizedAccessException) { continue; }
                    if ((attributes & FileAttributes.ReparsePoint) != 0) { entries.Remove(info.FullName); continue; }
                    if (!entries.TryGetValue(info.FullName, out var prior))
                        entries.Add(info.FullName, new Entry(info.FullName, (attributes & FileAttributes.Directory) != 0));
                    else
                        entries[info.FullName] = prior with { Directory = (attributes & FileAttributes.Directory) != 0 };
                }
            }
            var result = entries.Values.OrderByDescending(entry => entry.Directory).ThenBy(entry => Path.GetFileName(entry.Path), Paths)
                .Take(MaxFolderEntries).ToArray();
            return new(result, limited ? $"Showing {MaxFolderEntries} entries. Open a subfolder or show only changes." :
                result.Length == 0 ? (exists ? (onlyChanges ? "No Git changes." : "Empty folder.") : "Folder unavailable.") : null, exists);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException)
        {
            return new([], "Folder unavailable.", false);
        }
    }

    private void SetChildren(Node node, FolderItems result)
    {
        var existing = node.Children.ToDictionary(child => child.Path, Paths);
        var children = new List<Node>(result.Items.Count);
        foreach (var entry in result.Items)
        {
            if (existing.TryGetValue(entry.Path, out var child) && entry.Directory == child.Directory)
            {
                existing.Remove(entry.Path);
                SetBadge(child, entry.Status);
            }
            else child = CreateNode(node.Root, entry);
            children.Add(child);
        }
        foreach (var removed in existing.Values)
        {
            node.Item.Items.Remove(removed.Item);
            Detach(removed);
        }
        SetPlaceholder(node, null);
        for (var index = 0; index < children.Count; index++)
        {
            var child = children[index];
            if (node.Item.Items.IndexOf(child.Item) == index) continue;
            node.Item.Items.Remove(child.Item);
            node.Item.Items.Insert(index, child.Item);
        }
        SetPlaceholder(node, result.Notice);
        node.Children = children;
    }

    private static void Detach(Node node)
    {
        node.Attached = false;
        foreach (var child in node.Children) Detach(child);
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        StopWatching();
        _lifetime.Cancel();
        foreach (var root in _roots.Values)
        {
            Detach(root.Node);
            root.Dispose();
        }
        _roots.Clear();
        _lifetime.Dispose();
    }
}
