using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;

namespace VoiceAgent.Desktop;

internal sealed partial class DiscussionWindow
{
    private const int MaxFolderNameLength = 60;
    private static readonly Lazy<Geometry> FolderOutline = new(() => Geometry.Parse("M 1,3 L 5,3 L 6.5,4.5 L 13,4.5 L 13,12 L 1,12 Z"));
    private static readonly Lazy<Geometry> OpenFolderOutline = new(() => Geometry.Parse("M 1,11 L 1,3 L 5,3 L 6.5,4.5 L 12,4.5 L 12,6 L 14,6 L 11.5,12 L 1,12 L 3.5,6 L 12,6"));
    private static readonly DataFormat<string> DiscussionDragFormat = DataFormat.CreateStringApplicationFormat("trayvora-discussion-row");
    private DiscussionFolderLayout _folderLayout = DiscussionFolderLayout.Empty();
    private bool _folderLayoutAvailable = true;
    private bool _deletingDiscussionFolder;
    private Guid _selectedFolder;
    private (Guid Parent, Guid? Id)? _folderEdit;
    private (DiscussionRowKey[] Rows, string Token)? _discussionDrag;
    private HashSet<DiscussionRowKey>? _selectedDiscussionRows;
    private DiscussionRowKey? _discussionSelectionAnchor;
    private Action? _showDiscussionsRail;
    private bool _createDiscussionKeyHeld;
    internal Func<PointerPressedEventArgs, IDataTransfer, DragDropEffects, Task<DragDropEffects>> PerformDiscussionDragAsync { get; init; } = DragDrop.DoDragDropAsync;
    private readonly TextBox _folderName = new() { MaxLength = MaxFolderNameLength, PlaceholderText = "Folder name" };
    private readonly StackPanel _folderEditor = new() { IsVisible = false, Spacing = 4 };
    private readonly Button _saveFolder = new() { Content = "Create" };
    private readonly TextBlock _folderStatus = new() { TextWrapping = TextWrapping.Wrap, Foreground = RailText, IsVisible = false, FontSize = 11 };

    private Control BuildDiscussionHeading()
    {
        var root = new Button
        {
            Content = new TextBlock { Text = "SESSIONS", FontSize = 10, LetterSpacing = 1.3, FontWeight = FontWeight.SemiBold, Foreground = RailMuted },
        };
        RailButton(root);
        AutomationProperties.SetName(root, "Discussions root");
        ToolTip.SetTip(root, "Drop a discussion or folder here to move it out of its folder.");
        root.Click += (_, _) =>
        {
            _selectedFolder = Guid.Empty;
            _selectedDiscussionRows = null;
            _discussionSelectionAnchor = null;
            RefreshList();
        };
        EnableDiscussionDrop(root, Guid.Empty);

        var add = new Button { Content = ComposerIcon("\uE8F4") };
        RailButton(add);
        AutomationProperties.SetName(add, "New folder");
        ToolTip.SetTip(add, "New folder (F7)");
        add.Click += (_, _) => BeginFolderEdit(Guid.Empty);
        var heading = new DockPanel { Children = { add, root } };
        DockPanel.SetDock(add, Dock.Right);

        var cancel = new Button { Content = "Cancel" };
        TrayvoraTheme.StyleControls(_folderName, _saveFolder, cancel);
        TrayvoraTheme.Ghost(cancel);
        AutomationProperties.SetName(_folderName, "Folder name");
        _saveFolder.Click += (_, _) => SaveFolderEdit();
        cancel.Click += (_, _) => EndFolderEdit();
        _folderName.KeyDown += (_, args) =>
        {
            if (args.Key != Key.Enter && args.Key != Key.Escape) return;
            args.Handled = true;
            if (args.Key == Key.Enter) SaveFolderEdit();
            else EndFolderEdit();
        };
        _folderEditor.Children.AddRange([_folderName, TrayvoraTheme.Row(_saveFolder, cancel)]);
        return new StackPanel { Spacing = 4, Children = { heading, _folderEditor, _folderStatus } };
    }

    private bool HandleDiscussionFolderShortcut(KeyEventArgs args)
    {
        if (args.KeyModifiers != KeyModifiers.None || InCommandMode || _workbenchPreview is not null) return false;
        var focused = TopLevel.GetTopLevel(this)?.FocusManager?.GetFocusedElement() as Button;
        var folder = focused?.Tag is DiscussionRowKey { IsFolder: true } key ? key.Id : _selectedFolder;
        switch (args.Key)
        {
            case Key.F4:
                if (!_createDiscussionKeyHeld && _folderEdit is null && _roomRenameEditor is null) NewRoom(folder);
                _createDiscussionKeyHeld = true;
                return true;
            case Key.F7:
                var parent = focused?.Tag is DiscussionRowKey focusedRow
                    ? focusedRow.IsFolder ? focusedRow.Id : _folderLayout.FolderOf(focusedRow.Id)
                    : Guid.Empty;
                BeginFolderEdit(parent);
                return true;
            case Key.F2 when focused?.Tag is DiscussionRowKey { IsFolder: true } row &&
                              _folderLayout.Folders.TryGetValue(row.Id, out var entry):
                BeginFolderEdit(entry.Parent, row.Id);
                return true;
            default:
                return false;
        }
    }

    private void BeginFolderEdit(Guid parent, Guid? rename = null)
    {
        if (!_folderLayoutAvailable || _roomRenameEditor is not null) return;
        if (!_roomRows.IsEffectivelyVisible) _showDiscussionsRail?.Invoke();
        if (_folderEdit is not null)
        {
            _folderName.Focus();
            return;
        }

        _folderEdit = (parent, rename);
        _folderName.Text = rename is { } id ? _folderLayout.Folders[id].Name : "";
        _saveFolder.Content = rename is null ? "Create" : "Rename";
        _folderStatus.IsVisible = false;
        _folderEditor.IsVisible = true;
        Dispatcher.UIThread.Post(() => { if (_folderName.Focus()) _folderName.SelectAll(); }, DispatcherPriority.Input);
    }

    private void EndFolderEdit()
    {
        _folderEdit = null;
        _folderEditor.IsVisible = false;
        _folderStatus.IsVisible = false;
    }

    private void SaveFolderEdit()
    {
        if (_folderEdit is not { } edit) return;
        var name = (_folderName.Text ?? "").Trim();
        if (name.Length == 0 || name.Any(char.IsControl))
        {
            ShowFolderStatus("Enter a valid folder name.");
            return;
        }
        if (_folderLayout.HasName(edit.Parent, name, edit.Id ?? Guid.Empty))
        {
            ShowFolderStatus("A folder with this name already exists here.");
            return;
        }

        var id = edit.Id ?? Guid.NewGuid();
        var folders = new Dictionary<Guid, DiscussionFolder>(_folderLayout.Folders)
        {
            [id] = new(name, edit.Parent, edit.Id is not null && _folderLayout.Folders[id].Collapsed),
        };
        foreach (var ancestor in _folderLayout.Ancestors(edit.Parent))
            folders[ancestor] = folders[ancestor] with { Collapsed = false };
        if (!SaveFolderLayout(_folderLayout with { Folders = folders })) return;
        EndFolderEdit();
        _selectedFolder = id;
        SelectSingleDiscussionRow(new(id, IsFolder: true));
        if (edit.Id is null) _roomSearch.Clear();
        RefreshListNow();
        FindDiscussionRow(new(id, IsFolder: true))?.Focus();
    }

    private bool SaveFolderLayout(DiscussionFolderLayout layout)
    {
        if (!_folderLayoutAvailable) return false;
        try
        {
            store.SaveFolders(layout);
            _folderLayout = layout;
            _folderStatus.IsVisible = false;
            return true;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            ErrorLog.Write(error, "Saving discussion folders");
            ShowFolderStatus("Could not save discussion folders.");
            return false;
        }
    }

    private void ShowFolderStatus(string message)
    {
        _folderStatus.Text = message;
        _folderStatus.IsVisible = true;
    }

    private void RemoveFolder(Guid id)
    {
        if (_deletingDiscussionFolder || _folderEdit is not null ||
            !_folderLayout.Folders.TryGetValue(id, out var removed)) return;
        if (!SaveFolderLayout(_folderLayout.RemoveOnly(id))) return;
        if (_selectedFolder == id) _selectedFolder = removed.Parent;
        RefreshListNow();
    }

    private Guid[] DiscussionIdsIn(HashSet<Guid> subtree) => _folderLayout.Rooms
        .Where(entry => subtree.Contains(entry.Value)).Select(entry => entry.Key).ToArray();

    private bool FolderDiscussionsBusy(HashSet<Guid> ids) =>
        ids.Any(_runs.ContainsKey) || _commandRoomId is { } commandRoom && ids.Contains(commandRoom) ||
        _dictationRoomId is { } dictationRoom && ids.Contains(dictationRoom) || ids.Count > 0 && Attachments.Copying;

    private async Task DeleteDiscussionFolderAsync(Guid id)
    {
        if (_deletingDiscussionFolder || _folderEdit is not null || _roomRenameEditor is not null ||
            TopLevel.GetTopLevel(this) is not Window owner) return;
        var subtree = _folderLayout.Subtree(id);
        if (subtree.Count == 0) return;
        var ids = DiscussionIdsIn(subtree).ToHashSet();
        if (FolderDiscussionsBusy(ids))
        {
            ShowFolderStatus("Stop activity in the folder's discussions before deleting it.");
            return;
        }

        var count = _items.Count(room => ids.Contains(room.Id));
        if (!await ConfirmDiscussionFolderDeletionAsync(owner, _folderLayout.FolderPath(id), subtree.Count, count)) return;
        if (_deletingDiscussionFolder || !subtree.SetEquals(_folderLayout.Subtree(id)) || !ids.SetEquals(DiscussionIdsIn(subtree)))
        {
            ShowFolderStatus("This folder changed. Open its menu and try again.");
            return;
        }
        if (FolderDiscussionsBusy(ids))
        {
            ShowFolderStatus("Stop activity in the folder's discussions before deleting it.");
            return;
        }

        var affected = _items.Where(room => ids.Contains(room.Id)).ToArray();
        _deletingDiscussionFolder = true;
        IsEnabled = false;
        _openVersion++;
        foreach (var room in affected) room.IsDeleted = true;
        ShowFolderStatus("Deleting folder and contents…");
        DiscussionStore.DeletionResult? result = null;
        try
        {
            await Enqueue(() => result = store.DeleteFolderRooms(ids), null);
            if (result is not null) _items.RemoveAll(room => result.Removed.Contains(room.Id));
            if (result?.Complete == true && SaveFolderLayout(_folderLayout.RemoveTree(subtree)))
            {
                if (subtree.Contains(_selectedFolder)) _selectedFolder = Guid.Empty;
            }
            else
            {
                // Keep the folder and its outstanding file associations so deletion can be retried.
                ShowFolderStatus("Could not finish deleting this folder. Check the error log and try again.");
            }

            if (_room is { } current && !_items.Contains(current))
            {
                Open(null);
                await OpenSavedAsync(_items.FirstOrDefault());
            }
        }
        finally
        {
            foreach (var room in affected)
                if (_items.Contains(room)) room.IsDeleted = false;
            _deletingDiscussionFolder = false;
            IsEnabled = true;
            RefreshListNow();
        }
    }

    private static Task<bool> ConfirmDiscussionFolderDeletionAsync(Window owner, string path, int folders, int discussions)
    {
        var cancel = new Button { Content = "Cancel", IsCancel = true };
        var delete = new Button { Content = "Delete folder and contents" };
        TrayvoraTheme.StyleControls(cancel);
        TrayvoraTheme.DangerButton(delete);
        var buttons = TrayvoraTheme.Row(cancel, delete);
        buttons.HorizontalAlignment = HorizontalAlignment.Right;
        var dialog = new Window
        {
            Title = "Delete discussion folder?",
            Icon = TrayvoraTheme.AppIcon,
            Width = 460,
            CanResize = false,
            SizeToContent = SizeToContent.Height,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new StackPanel
            {
                Margin = new Thickness(20), Spacing = 12,
                Children =
                {
                    new TextBlock { Text = path, FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap },
                    new TextBlock
                    {
                        Text = string.Format(UiLanguage.T("Folders: {0}. Discussions: {1}. Saved messages and their attachments will be deleted from Trayvora."), folders, discussions),
                        TextWrapping = TextWrapping.Wrap,
                    },
                    new TextBlock
                    {
                        Text = "Original files, files used by other discussions, and Codex or Claude sessions are kept.",
                        TextWrapping = TextWrapping.Wrap, Foreground = TrayvoraTheme.Muted,
                    },
                    buttons,
                },
            },
        };
        TrayvoraTheme.Apply(dialog);
        cancel.Click += (_, _) => dialog.Close(false);
        delete.Click += (_, _) => dialog.Close(true);
        dialog.Opened += (_, _) => cancel.Focus();
        return dialog.ShowDialog<bool>(owner);
    }

    private IEnumerable<(DiscussionRowKey Key, int Depth, DiscussionRoom? Room)> VisibleDiscussionRows(string query)
    {
        var folders = _folderLayout.Folders;
        var searching = query.Length > 0;
        var namedFolders = searching
            ? folders.Where(entry => Matches(entry.Value.Name, query)).Select(entry => entry.Key).ToHashSet()
            : [];
        var visibleFolders = namedFolders.SelectMany(_folderLayout.Ancestors).ToHashSet();
        var rooms = _items.Where(room => !searching ||
            (room.IndexedPreview is null ? RoomMatches(room, query) || ReferenceEquals(room, _room)
                : Matches(room.Title, query) || _searchHits.Contains(room.Id)) ||
            _folderLayout.Ancestors(_folderLayout.FolderOf(room.Id)).Any(namedFolders.Contains))
            .ToLookup(room => _folderLayout.FolderOf(room.Id));
        if (searching)
            foreach (var group in rooms)
                visibleFolders.UnionWith(_folderLayout.Ancestors(group.Key));

        var subfolders = folders.Where(entry => !searching || visibleFolders.Contains(entry.Key) ||
                _folderLayout.Ancestors(entry.Value.Parent).Any(namedFolders.Contains))
            .OrderBy(entry => entry.Value.Name, StringComparer.CurrentCultureIgnoreCase)
            .ToLookup(entry => entry.Value.Parent, entry => entry.Key);

        var pending = new Stack<(DiscussionRowKey Key, int Depth, DiscussionRoom? Room)>();
        void PushChildren(Guid parent, int depth)
        {
            foreach (var room in rooms[parent].Reverse()) pending.Push((new(room.Id, IsFolder: false), depth, room));
            foreach (var folder in subfolders[parent].Reverse()) pending.Push((new(folder, IsFolder: true), depth, null));
        }
        PushChildren(Guid.Empty, 0);
        while (pending.TryPop(out var entry))
        {
            yield return entry;
            if (entry.Key.IsFolder && (searching || !folders[entry.Key.Id].Collapsed))
                PushChildren(entry.Key.Id, entry.Depth + 1);
        }
    }

    private void UpdateFolderRow(Button row, Guid id, bool searching, int discussions)
    {
        var folder = _folderLayout.Folders[id];
        var expanded = searching || !folder.Collapsed;
        var content = (Grid)row.Content!;
        TrayvoraTheme.SetTreeChevron((PathIcon)content.Children[0], expanded);
        ((Avalonia.Controls.Shapes.Path)content.Children[1]).Data = expanded ? OpenFolderOutline.Value : FolderOutline.Value;
        ((TextBlock)content.Children[2]).Text = folder.Name;
        ((TextBlock)content.Children[3]).Text = discussions.ToString(System.Globalization.CultureInfo.CurrentCulture);
        ToolTip.SetTip(row, _folderLayout.FolderPath(id));
        TrayvoraTheme.SetSelected(row, _selectedDiscussionRows?.Contains(new(id, IsFolder: true)) ?? (_selectedFolder == id));
        AutomationProperties.SetName(row, folder.Name);
    }

    private DiscussionSidebarRow CreateFolderRow(Guid id)
    {
        var label = new TextBlock { TextTrimming = TextTrimming.CharacterEllipsis, VerticalAlignment = VerticalAlignment.Center };
        var count = new TextBlock { FontSize = 11, Foreground = RailMuted, VerticalAlignment = VerticalAlignment.Center };
        var glyph = new Avalonia.Controls.Shapes.Path
        {
            Stroke = RailMuted, StrokeThickness = 1.1, Stretch = Stretch.Uniform,
            Width = 14, Height = 14, VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false,
        };
        var arrow = new PathIcon
        {
            Width = 12, Height = 12, Foreground = RailText,
            VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false,
        };
        var key = new DiscussionRowKey(id, IsFolder: true);
        var header = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,Auto,*,Auto"), ColumnSpacing = 6 };
        Grid.SetColumn(glyph, 1);
        Grid.SetColumn(label, 2);
        Grid.SetColumn(count, 3);
        header.Children.AddRange([arrow, glyph, label, count]);
        var row = new Button { Tag = key, Content = header, HorizontalContentAlignment = HorizontalAlignment.Stretch };
        RailButton(row);
        row.Click += (_, _) =>
        {
            if (!_folderLayout.Folders.TryGetValue(id, out var folder)) return;
            SelectSingleDiscussionRow(key);
            _selectedFolder = id;
            if (!string.IsNullOrWhiteSpace(_roomSearch.Text)) { RefreshList(); return; }
            var folders = new Dictionary<Guid, DiscussionFolder>(_folderLayout.Folders) { [id] = folder with { Collapsed = !folder.Collapsed } };
            SaveFolderLayout(_folderLayout with { Folders = folders });
            RefreshList();
        };
        MenuItem Action(string title, Action action, Key? shortcut = null)
        {
            var item = new MenuItem { Header = title };
            if (shortcut is { } key) item.InputGesture = new KeyGesture(key);
            item.Click += (_, _) => action();
            return item;
        }
        var menu = new MenuFlyout { Items =
        {
            Action("New discussion here", () => NewRoom(id), Key.F4),
            Action("New subfolder", () => BeginFolderEdit(id), Key.F7),
            Action("Rename", () => BeginFolderEdit(_folderLayout.Folders[id].Parent, id), Key.F2),
        } };
        AddMoveMenu(menu, new(id, IsFolder: true));
        menu.Items.Add(new Separator());
        AddFolderDeletionOptions(menu, id);
        row.ContextFlyout = menu;
        ConfigureDiscussionRowInput(row, key);
        EnableDiscussionDrop(row, id);
        var deletion = new MenuFlyout();
        AddFolderDeletionOptions(deletion, id);
        var container = new DiscussionSidebarRow(row, "Delete folder");
        container.Delete.Flyout = deletion;
        return container;
    }

    private void AddFolderDeletionOptions(MenuFlyout menu, Guid id)
    {
        var remove = new MenuItem { Header = "Remove folder only" };
        remove.Click += (_, _) => RemoveFolder(id);
        var delete = new MenuItem { Header = "Delete folder and contents", Foreground = TrayvoraTheme.Danger };
        delete.Click += async (_, _) => await DeleteDiscussionFolderAsync(id);
        menu.Items.Add(remove);
        menu.Items.Add(delete);
    }

    private sealed class DiscussionSidebarRow : Grid
    {
        private bool _hovered;
        public Button Primary { get; }
        public Button Delete { get; }
        public DiscussionRowKey Key => (DiscussionRowKey)Primary.Tag!;
        public int Depth { get; set; }

        public DiscussionSidebarRow(Button primary, string deleteLabel)
        {
            Primary = primary;
            Primary.Padding = new Thickness(9, 5, 30, 5);
            Delete = new Button
            {
                Content = ComposerIcon("\uE74D"), Width = 25, Height = 24, MinHeight = 0,
                Padding = new Thickness(0), CornerRadius = new CornerRadius(5),
                Foreground = TrayvoraTheme.Danger, Margin = new Thickness(0, 0, 3, 0),
                HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center,
                IsVisible = false,
            };
            TrayvoraTheme.Ghost(Delete);
            AutomationProperties.SetName(Delete, deleteLabel);
            ToolTip.SetTip(Delete, deleteLabel);
            Children.AddRange([Primary, Delete]);
            PointerEntered += (_, _) => { _hovered = true; UpdateDeleteVisibility(); };
            PointerExited += (_, _) => { _hovered = false; UpdateDeleteVisibility(); };
            PropertyChanged += (_, args) =>
            {
                if (args.Property == IsKeyboardFocusWithinProperty) UpdateDeleteVisibility();
            };
        }

        private void UpdateDeleteVisibility() => Delete.IsVisible = _hovered || IsKeyboardFocusWithin;
    }

    private bool CanMoveDiscussion(IReadOnlyList<DiscussionRowKey> keys, Guid destination) =>
        _folderLayoutAvailable && !_deletingDiscussionFolder && _folderEdit is null && _roomRenameEditor is null &&
        keys.All(key => key.IsFolder || _items.Any(room => room.Id == key.Id)) && _folderLayout.CanMove(keys, destination);

    private bool MoveDiscussion(DiscussionRowKey key, Guid destination) => MoveDiscussions([key], destination);

    private bool MoveDiscussions(IReadOnlyList<DiscussionRowKey> keys, Guid destination)
    {
        if (!CanMoveDiscussion(keys, destination) || !SaveFolderLayout(_folderLayout.Move(keys, destination))) return false;
        if (_room is { } active && keys.Contains(new(active.Id, IsFolder: false))) _selectedFolder = destination;
        RefreshListNow();
        return true;
    }

    private void AddMoveMenu(MenuFlyout flyout, DiscussionRowKey key)
    {
        var move = new MenuItem { Header = "Move to folder" };
        flyout.Items.Add(move);
        flyout.Opening += (_, _) =>
        {
            MenuItem Target(Guid destination, string name)
            {
                var item = new MenuItem { Header = name };
                item.Click += (_, _) => MoveDiscussion(key, destination);
                return item;
            }
            var targets = _folderLayout.Folders.Keys.Where(id => CanMoveDiscussion([key], id))
                .Select(id => (Id: id, Name: _folderLayout.FolderPath(id)))
                .OrderBy(folder => folder.Name, StringComparer.CurrentCultureIgnoreCase)
                .Select(folder => Target(folder.Id, folder.Name)).ToList();
            if (CanMoveDiscussion([key], Guid.Empty)) targets.Insert(0, Target(Guid.Empty, "Discussions root"));
            move.ItemsSource = targets;
            move.IsEnabled = targets.Count > 0;
        };
    }

    private void SelectSingleDiscussionRow(DiscussionRowKey key)
    {
        _selectedDiscussionRows = null;
        _discussionSelectionAnchor = key;
        RefreshList();
    }

    private void SelectDiscussionRows(Button[] rows, DiscussionRowKey key, KeyModifiers modifiers)
    {
        var visible = rows.Select(row => (DiscussionRowKey)row.Tag!).ToArray();
        var end = Array.IndexOf(visible, key);
        if (end < 0) return;
        var start = _discussionSelectionAnchor is { } anchor ? Array.IndexOf(visible, anchor) : -1;
        if (start < 0 && _room is { } active) start = Array.IndexOf(visible, new(active.Id, IsFolder: false));
        var control = modifiers.HasFlag(KeyModifiers.Control);
        if (modifiers.HasFlag(KeyModifiers.Shift))
        {
            if (start < 0) start = end;
            _discussionSelectionAnchor = visible[start];
            var range = visible.AsSpan(Math.Min(start, end), Math.Abs(start - end) + 1).ToArray();
            if (!control || _selectedDiscussionRows is null) _selectedDiscussionRows = range.ToHashSet();
            else _selectedDiscussionRows.UnionWith(range);
        }
        else
        {
            _selectedDiscussionRows ??= start < 0 ? [] : [visible[start]];
            if (!_selectedDiscussionRows.Add(key)) _selectedDiscussionRows.Remove(key);
            _discussionSelectionAnchor = key;
        }
        RefreshListNow();
    }

    private void NavigateDiscussionRows(Button row, DiscussionRowKey key, KeyEventArgs args)
    {
        const KeyModifiers selectionKeys = KeyModifiers.Control | KeyModifiers.Shift;
        if ((args.KeyModifiers & ~selectionKeys) != KeyModifiers.None) return;
        var modifiers = args.KeyModifiers;
        var toggle = args.Key == Key.Space && modifiers == KeyModifiers.Control;
        if (!toggle && args.Key is not (Key.Up or Key.Down)) return;

        var rows = DiscussionRowButtons().ToArray();
        var index = Array.IndexOf(rows, row);
        if (index < 0) return;
        args.Handled = true;
        if (toggle)
        {
            SelectDiscussionRows(rows, key, KeyModifiers.Control);
            return;
        }
        var next = index + (args.Key == Key.Up ? -1 : 1);
        if (next < 0 || next >= rows.Length) return;
        var target = rows[next];
        var targetKey = (DiscussionRowKey)target.Tag!;
        if (modifiers.HasFlag(KeyModifiers.Shift))
        {
            _discussionSelectionAnchor ??= key;
            SelectDiscussionRows(rows, targetKey, modifiers);
        }
        else if (modifiers == KeyModifiers.None)
        {
            _discussionSelectionAnchor = targetKey;
            _selectedDiscussionRows = [targetKey];
            RefreshListNow();
        }
        target.Focus(NavigationMethod.Directional, args.KeyModifiers);
        target.BringIntoView();
    }

    private void ConfigureDiscussionRowInput(Button row, DiscussionRowKey key)
    {
        row.AddHandler(KeyDownEvent, (_, args) => NavigateDiscussionRows(row, key, args), RoutingStrategies.Tunnel);
        PointerPressedEventArgs? start = null;
        Point origin = default;
        row.AddHandler(PointerPressedEvent, (_, args) =>
        {
            if (args.GetCurrentPoint(row).Properties.PointerUpdateKind != PointerUpdateKind.LeftButtonPressed) return;
            var selectionModifiers = args.KeyModifiers & (KeyModifiers.Control | KeyModifiers.Shift);
            if (selectionModifiers != KeyModifiers.None)
            {
                start = null;
                args.Handled = true;
                row.Focus(NavigationMethod.Pointer, args.KeyModifiers);
                SelectDiscussionRows(DiscussionRowButtons().ToArray(), key, selectionModifiers);
                return;
            }
            start = args;
            origin = args.GetPosition(row);
        }, RoutingStrategies.Tunnel);
        row.AddHandler(PointerReleasedEvent, (_, _) => start = null, RoutingStrategies.Tunnel);
        row.PointerCaptureLost += (_, _) => start = null;
        row.AddHandler(PointerMovedEvent, async (_, args) =>
        {
            if (start is not { } pressed || pressed.Pointer != args.Pointer ||
                !args.GetCurrentPoint(row).Properties.IsLeftButtonPressed || _discussionDrag is not null ||
                !_folderLayoutAvailable || _folderEdit is not null || _roomRenameEditor is not null) return;
            var delta = args.GetPosition(row) - origin;
            if (Math.Abs(delta.X) < 5 && Math.Abs(delta.Y) < 5) return;
            start = null;
            args.Handled = true;
            pressed.Pointer.Capture(null);
            var token = Guid.NewGuid().ToString("N");
            var data = new DataTransfer();
            data.Add(DataTransferItem.Create(DiscussionDragFormat, token));
            var keys = _selectedDiscussionRows?.Contains(key) == true
                ? _folderLayout.TopLevelSelection(_selectedDiscussionRows)
                : [key];
            _discussionDrag = (keys, token);
            try
            {
                ShowDiscussionMoveOutTargets(keys);
                await PerformDiscussionDragAsync(pressed, data, DragDropEffects.Move);
            }
            catch (InvalidOperationException error) { ErrorLog.Write(error, "Dragging a discussion"); }
            finally
            {
                _discussionDrag = null;
                ClearDiscussionMoveOutTargets();
            }
        }, RoutingStrategies.Bubble, handledEventsToo: true);
    }

    private sealed class DiscussionMoveOutTarget : Border;

    private void ClearDiscussionMoveOutTargets()
    {
        foreach (var target in _roomRows.Children.OfType<DiscussionMoveOutTarget>().ToArray())
            _roomRows.Children.Remove(target);
    }

    private void ShowDiscussionMoveOutTargets(DiscussionRowKey[] keys)
    {
        var sourceFolders = keys.Select(_folderLayout.ParentOf).Where(id => id != Guid.Empty).ToHashSet();
        if (sourceFolders.Count == 0) return;
        var rows = _roomRows.Children.OfType<DiscussionSidebarRow>().ToArray();
        var boundaries = new List<(int Index, DiscussionSidebarRow Folder)>();
        for (var index = 0; index < rows.Length; index++)
        {
            var row = rows[index];
            if (!row.Key.IsFolder || !sourceFolders.Contains(row.Key.Id)) continue;
            var after = index + 1;
            while (after < rows.Length && rows[after].Depth > row.Depth) after++;
            boundaries.Add((after, row));
        }
        foreach (var (index, row) in boundaries.OrderByDescending(item => item.Index).ThenBy(item => item.Folder.Depth))
        {
            var folder = _folderLayout.Folders[row.Key.Id];
            if (!CanMoveDiscussion(keys, folder.Parent)) continue;
            var label = "Drop outside " + folder.Name;
            var target = new DiscussionMoveOutTarget
            {
                Margin = row.Margin, Padding = new Thickness(8, 5), CornerRadius = new CornerRadius(6),
                BorderThickness = new Thickness(1), BorderBrush = TrayvoraTheme.Border, Background = TrayvoraTheme.Surface,
                Child = new TextBlock { Text = label, FontSize = 11, Foreground = RailText, TextTrimming = TextTrimming.CharacterEllipsis, IsHitTestVisible = false },
            };
            AutomationProperties.SetName(target, label);
            ToolTip.SetTip(target, folder.Parent == Guid.Empty ? "Move to the session list" : "Move to " + _folderLayout.FolderPath(folder.Parent));
            EnableDiscussionDrop(target, folder.Parent, active =>
            {
                target.Background = active ? RailSelected : TrayvoraTheme.Surface;
                target.BorderBrush = active ? RailAccent : TrayvoraTheme.Border;
            });
            _roomRows.Children.Insert(index, target);
        }
    }

    private void EnableDiscussionDrop(Button row, Guid destination)
    {
        EnableDiscussionDrop(row, destination, Highlight);
        void Highlight(bool active)
        {
            if (active)
            {
                row.BorderBrush = RailAccent;
                row.BorderThickness = new Thickness(1);
            }
            else
            {
                row.ClearValue(BorderBrushProperty);
                row.ClearValue(BorderThicknessProperty);
            }
        }
    }

    private void EnableDiscussionDrop(Control target, Guid destination, Action<bool> highlight)
    {
        DragDrop.SetAllowDrop(target, true);
        DiscussionRowKey[]? Source(DragEventArgs args) => _discussionDrag is { } drag &&
            args.DataTransfer.TryGetValue(DiscussionDragFormat) == drag.Token ? drag.Rows : null;
        void Over(object? sender, DragEventArgs args)
        {
            if (Source(args) is not { } keys) return;
            var canMove = CanMoveDiscussion(keys, destination);
            highlight(canMove);
            args.DragEffects = canMove ? DragDropEffects.Move : DragDropEffects.None;
            args.Handled = true;
        }
        target.AddHandler(DragDrop.DragEnterEvent, Over);
        target.AddHandler(DragDrop.DragOverEvent, Over);
        target.AddHandler(DragDrop.DragLeaveEvent, (_, _) => highlight(false));
        target.AddHandler(DragDrop.DropEvent, (_, args) =>
        {
            highlight(false);
            if (Source(args) is not { } keys) return;
            args.DragEffects = MoveDiscussions(keys, destination) ? DragDropEffects.Move : DragDropEffects.None;
            args.Handled = true;
        });
    }
}
