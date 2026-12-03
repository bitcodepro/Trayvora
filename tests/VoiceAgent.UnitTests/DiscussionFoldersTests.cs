using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using Avalonia.VisualTree;
using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed partial class DesktopEventsTests
{
    private static void VerifyDiscussionFolders()
    {
        var directory = Directory.CreateTempSubdirectory("trayvora-folders-");
        var window = new Window { Width = 1120, Height = 720 };
        try
        {
            var store = new DiscussionStore(directory.FullName);
            var original = store.Create(null);
            original.Title = "Original discussion";
            original.Messages.Add(new(DiscussionMember.Boss, DiscussionMember.Codex, "Find this after a move", DateTimeOffset.Now));
            store.Save(original);

            string? destination = null;
            DragDropEffects? drop = null;
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new InvalidOperationException("Folder management sent a message."),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                PerformDiscussionDragAsync = (_, data, effects) =>
                {
                    Assert.Equal(DragDropEffects.Move, effects);
                    var target = Assert.Single(Assert.IsType<DiscussionWindow>(window.Content).GetLogicalDescendants().OfType<Control>(),
                        control => AutomationProperties.GetName(control) == destination);
                    var dropZone = target as Border;
                    var normalBorder = dropZone?.BorderBrush;
                    var over = new DragEventArgs(DragDrop.DragOverEvent, data, target, default, KeyModifiers.None);
                    var result = new DragEventArgs(DragDrop.DropEvent, data, target, default, KeyModifiers.None);
                    target.RaiseEvent(over);
                    if (dropZone is not null)
                    {
                        Assert.True(dropZone.IsEffectivelyVisible);
                        Assert.NotSame(normalBorder, dropZone.BorderBrush);
                        Assert.Equal(DragDropEffects.Move, over.DragEffects);
                    }
                    target.RaiseEvent(result);
                    Assert.Equal(over.DragEffects, result.DragEffects);
                    drop = result.DragEffects;
                    return Task.FromResult(result.DragEffects);
                },
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == original.Id);
            Assert.Empty(store.ReadFolders().Folders);
            Assert.False(File.Exists(Path.Combine(store.Directory, "folders.json")));
            Assert.Equal(0, WaitForButton(view, original.Title).Margin.Left);

            var folderInput = view.GetLogicalDescendants().OfType<TextBox>()
                .Single(box => AutomationProperties.GetName(box) == "Folder name");
            var composer = view.GetLogicalDescendants().OfType<TextBox>().Single(box => box.AcceptsReturn);
            static void Press(Control source, Key key)
            {
                source.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = key });
                source.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyUpEvent, Key = key });
            }
            void AddFolder(Control source, string name)
            {
                Assert.True(source.Focus());
                Press(source, Key.F7);
                PumpUntil(() => folderInput.IsFocused);
                Assert.True(folderInput.IsFocused);
                folderInput.Text = name;
                Press(folderInput, Key.Enter);
                Assert.False(folderInput.IsEffectivelyVisible);
            }
            Guid Folder(string name) => Assert.Single(store.ReadFolders().Folders, pair => pair.Value.Name == name).Key;
            AddFolder(composer, "Projects");
            var projects = Folder("Projects");
            AddFolder(WaitForButton(view, "Projects"), "Backend");
            var backend = Folder("Backend");
            Assert.Equal(projects, store.ReadFolders().Folders[backend].Parent);

            Assert.True(composer.Focus());
            composer.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.F4 });
            var created = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            Assert.NotEqual(original.Id, created.Id);
            Assert.Equal(backend, store.ReadFolders().FolderOf(created.Id));
            view.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.F4 });
            view.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyUpEvent, Key = Key.F4 });
            Assert.Equal(2, store.Load().Count);

            void Drag(string from, string to, DragDropEffects expected)
            {
                var source = WaitForButton(view, from);
                var existingTarget = to.StartsWith("Drop outside ", StringComparison.Ordinal) ? null : WaitForButton(view, to);
                destination = to;
                PumpUntil(() => source.Bounds.Width > 25 && source.Bounds.Height > 0 &&
                    (existingTarget is null || existingTarget.Bounds.Width > 0));
                drop = null;
                using var pointer = new Pointer(1, PointerType.Mouse, isPrimary: true);
                var start = new Point(12, source.Bounds.Height / 2);
                var moved = new Point(22, start.Y);
                source.RaiseEvent(new PointerPressedEventArgs(source, pointer, source, start, 0,
                    new PointerPointProperties(RawInputModifiers.LeftMouseButton, PointerUpdateKind.LeftButtonPressed), KeyModifiers.None, 1));
                source.RaiseEvent(new PointerEventArgs(InputElement.PointerMovedEvent, source, pointer, source, moved, 1,
                    new PointerPointProperties(RawInputModifiers.LeftMouseButton, PointerUpdateKind.Other), KeyModifiers.None));
                PumpUntil(() => drop is not null);
                if (source.IsAttachedToVisualTree()) source.RaiseEvent(new PointerReleasedEventArgs(source, pointer, source, moved, 2,
                    new PointerPointProperties(RawInputModifiers.None, PointerUpdateKind.LeftButtonReleased), KeyModifiers.None, MouseButton.Left));
                Assert.Equal(expected, drop);
            }
            Drag("Projects", "Backend", DragDropEffects.None);
            Drag(original.Title, "Backend", DragDropEffects.Move);
            Assert.Equal(backend, store.ReadFolders().FolderOf(original.Id));
            Drag(original.Title, "Drop outside Backend", DragDropEffects.Move);
            Assert.Equal(projects, store.ReadFolders().FolderOf(original.Id));
            Drag(original.Title, "Backend", DragDropEffects.Move);
            Drag("Backend", "Discussions root", DragDropEffects.Move);
            Drag(original.Title, "Drop outside Backend", DragDropEffects.Move);
            Assert.Equal(Guid.Empty, store.ReadFolders().FolderOf(original.Id));
            Assert.DoesNotContain(view.GetLogicalDescendants().OfType<Control>(),
                control => AutomationProperties.GetName(control) == "Drop outside Backend");
            Drag(original.Title, "Backend", DragDropEffects.Move);
            var saved = new DiscussionStore(store.Directory).ReadFolders();
            Assert.Equal(Guid.Empty, saved.Folders[backend].Parent);
            Assert.Equal(backend, saved.FolderOf(original.Id));
            Assert.Equal(backend, saved.FolderOf(created.Id));
            Assert.Equal("Find this after a move", store.ReadRoom(original.Id).Messages.Single().Text);

            var parentRow = WaitForButton(view, "Backend");
            var newRow = WaitForButton(view, created.Title);
            var oldRow = WaitForButton(view, original.Title);
            var arrow = Assert.Single(parentRow.GetLogicalDescendants().OfType<PathIcon>());
            var expandedChevron = Assert.IsAssignableFrom<Avalonia.Media.Geometry>(arrow.Data);
            Assert.True(arrow.TryFindResource("TreeViewItemExpandedChevronPathData", out var explorerChevron));
            Assert.Same(explorerChevron, expandedChevron);

            static void Navigate(Button button, Key key, KeyModifiers modifiers = KeyModifiers.None) =>
                button.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = key, KeyModifiers = modifiers });
            static void SelectWithMouse(Button button, KeyModifiers modifiers)
            {
                using var pointer = new Pointer(2, PointerType.Mouse, isPrimary: true);
                button.RaiseEvent(new PointerPressedEventArgs(button, pointer, button, new Point(12, 12), 0,
                    new PointerPointProperties(RawInputModifiers.LeftMouseButton, PointerUpdateKind.LeftButtonPressed), modifiers, 1));
            }

            parentRow.Focus();
            Navigate(parentRow, Key.Down);
            Assert.True(newRow.IsFocused);
            Assert.Contains("selected", newRow.Classes);
            Navigate(newRow, Key.Down, KeyModifiers.Shift);
            Assert.True(oldRow.IsFocused);
            Assert.Contains("selected", oldRow.Classes);
            Navigate(oldRow, Key.Up, KeyModifiers.Control);
            Assert.True(newRow.IsFocused);
            Assert.Contains("selected", oldRow.Classes);
            Navigate(newRow, Key.Space, KeyModifiers.Control);
            Assert.DoesNotContain("selected", newRow.Classes);
            SelectWithMouse(newRow, KeyModifiers.Control);
            Assert.Contains("selected", newRow.Classes);
            Assert.Contains("selected", oldRow.Classes);
            Assert.Equal(created.Id, view.CurrentRoom?.Id);

            Drag(original.Title, "Projects", DragDropEffects.Move);
            saved = store.ReadFolders();
            Assert.Equal(projects, saved.FolderOf(original.Id));
            Assert.Equal(projects, saved.FolderOf(created.Id));

            // Shift-click selects the full visible range from the last anchor.
            Navigate(WaitForButton(view, "Projects"), Key.Down);
            SelectWithMouse(WaitForButton(view, original.Title), KeyModifiers.Shift);
            Assert.Contains("selected", WaitForButton(view, created.Title).Classes);
            Drag(created.Title, "Backend", DragDropEffects.Move);
            saved = store.ReadFolders();
            Assert.Equal(backend, saved.FolderOf(original.Id));
            Assert.Equal(backend, saved.FolderOf(created.Id));

            var folderButton = WaitForButton(view, "Backend");
            folderButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => store.ReadFolders().Folders[backend].Collapsed &&
                !view.GetLogicalDescendants().OfType<Button>().Any(button => AutomationProperties.GetName(button) == original.Title));
            Assert.True(arrow.TryFindResource("TreeViewItemCollapsedChevronPathData", out var collapsedChevron));
            Assert.Same(collapsedChevron, arrow.Data);
            Assert.NotSame(expandedChevron, arrow.Data);
            var search = view.GetLogicalDescendants().OfType<TextBox>().Single(box => AutomationProperties.GetName(box) == "Search sessions and messages");
            search.Text = "Find this after a move";
            WaitForButton(view, original.Title);
            Assert.True(store.ReadFolders().Folders[backend].Collapsed);
            search.Clear();

            var attachments = Directory.CreateDirectory(Path.Combine(store.Directory, "attachments", original.Id.ToString("N")));
            var copy = Path.Combine(attachments.FullName, "copy.txt");
            var shared = Path.Combine(attachments.FullName, "shared.txt");
            var sourceFile = Path.Combine(directory.FullName, "original.txt");
            File.WriteAllText(copy, "Remove this copy");
            File.WriteAllText(shared, "A different chat still refers to this copy");
            File.WriteAllText(sourceFile, "Original workspace file");
            Pump(view.PendingSaves);
            created.Messages.Add(new(DiscussionMember.Boss, DiscussionMember.Codex, shared, DateTimeOffset.Now));
            store.Save(created);

            Button HoverTrash(string name, string label)
            {
                var row = Assert.IsAssignableFrom<Grid>(WaitForButton(view, name).Parent);
                var trash = Assert.Single(row.Children.OfType<Button>(), button => AutomationProperties.GetName(button) == label);
                Assert.True(composer.Focus());
                using var pointer = new Pointer(3, PointerType.Mouse, isPrimary: true);
                void Hover(RoutedEvent pointerEvent) => row.RaiseEvent(new PointerEventArgs(pointerEvent, row, pointer, row, default, 0,
                    new PointerPointProperties(RawInputModifiers.None, PointerUpdateKind.Other), KeyModifiers.None));
                Hover(InputElement.PointerExitedEvent);
                Assert.False(trash.IsVisible);
                Hover(InputElement.PointerEnteredEvent);
                Assert.True(trash.IsVisible);
                return trash;
            }

            void FolderAction(string folder, string action)
            {
                var trash = HoverTrash(folder, "Delete folder");
                var menu = Assert.IsType<MenuFlyout>(trash.Flyout);
                var item = Assert.Single(menu.Items.OfType<MenuItem>(), candidate => Equals(candidate.Header, action));
                item.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            }

            Drag("Backend", "Projects", DragDropEffects.Move);
            WaitForButton(view, "Backend").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.False(store.ReadFolders().Folders[backend].Collapsed);
            Drag(created.Title, "Projects", DragDropEffects.Move);
            FolderAction("Projects", "Remove folder only");
            saved = store.ReadFolders();
            Assert.False(saved.Folders.ContainsKey(projects));
            Assert.Equal(Guid.Empty, saved.Folders[backend].Parent);
            Assert.Equal(Guid.Empty, saved.FolderOf(created.Id));
            Assert.Equal(backend, saved.FolderOf(original.Id));
            Assert.True(File.Exists(copy));

            AddFolder(WaitForButton(view, "Backend"), "Details");
            var details = Folder("Details");
            Drag(original.Title, "Details", DragDropEffects.Move);

            Window Confirm()
            {
                FolderAction("Backend", "Delete folder and contents");
                var dialog = Assert.Single(window.OwnedWindows);
                Assert.Contains(dialog.GetLogicalDescendants().OfType<TextBlock>(), text => text.Text?.Contains("Folders: 2. Discussions: 1.") == true);
                return dialog;
            }
            void ClickDialog(Window dialog, string action) =>
                Assert.Single(dialog.GetLogicalDescendants().OfType<Button>(), button => Equals(button.Content, action))
                    .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));

            ClickDialog(Confirm(), "Cancel");
            PumpUntil(() => window.OwnedWindows.Count == 0);
            Assert.Equal(details, store.ReadFolders().FolderOf(original.Id));
            Assert.True(File.Exists(copy));

            ClickDialog(Confirm(), "Delete folder and contents");
            PumpUntil(() => view.IsEnabled && !store.ReadFolders().Folders.ContainsKey(backend));
            Assert.Empty(store.ReadFolders().Folders);
            Assert.Equal([created.Id], store.ListHeaders().Select(room => room.Id));
            Assert.False(File.Exists(copy));
            Assert.True(File.Exists(shared));
            Assert.True(File.Exists(sourceFile));

            var previousRoom = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            WaitForButton(view, "New discussion tab").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            var spare = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            var title = Assert.Single(view.GetLogicalDescendants().OfType<TextBox>(), box => AutomationProperties.GetName(box) == "Discussion title");
            title.Text = "Disposable discussion";
            Assert.True(composer.Focus());
            WaitForButton(view, previousRoom.Title).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => view.CurrentRoom?.Id == previousRoom.Id);
            composer.Text = "Keep the active draft";

            var deleteDiscussion = HoverTrash("Disposable discussion", "Delete discussion");
            void ConfirmDiscussion(string action) => Assert.Single(view.GetLogicalDescendants().OfType<Button>(),
                button => Equals(button.Content, action)).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            deleteDiscussion.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(),
                text => text.IsEffectivelyVisible && text.Text?.Contains("Delete “Disposable discussion”") == true);
            ConfirmDiscussion("Keep");
            Assert.Equal(spare.Id, store.ReadRoom(spare.Id).Id);

            var reopenSpare = WaitForButton(view, spare.Title);
            var returnToActive = WaitForButton(view, previousRoom.Title);
            reopenSpare.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => view.CurrentRoom?.Id == spare.Id);
            var targetFolder = Directory.CreateDirectory(Path.Combine(store.Directory, "attachments", spare.Id.ToString("N")));
            var inFlight = Path.Combine(targetFolder.FullName, "in-flight.txt");
            var attemptedDuringCopy = false;
            void TryDeleteWhileCopying()
            {
                if (!view.Attachments.Copying || attemptedDuringCopy) return;
                attemptedDuringCopy = true;
                returnToActive.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.Equal(previousRoom.Id, view.CurrentRoom?.Id);
                deleteDiscussion.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.False(Assert.Single(view.GetLogicalDescendants().OfType<Button>(),
                    button => Equals(button.Content, "Delete session")).IsEffectivelyVisible);
                Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), text =>
                    text.IsEffectivelyVisible && text.Text == "Finish or stop activity in this discussion before deleting it.");
                Assert.Equal(spare.Id, store.ReadRoom(spare.Id).Id);
            }

            using (File.Open(inFlight, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                view.Attachments.Changed += TryDeleteWhileCopying;
                try { Pump(view.Attachments.AddFilesAsync([sourceFile])); }
                finally { view.Attachments.Changed -= TryDeleteWhileCopying; }
            }
            Assert.True(attemptedDuringCopy);
            Assert.True(File.Exists(inFlight));
            Assert.False(view.Attachments.Copying);

            deleteDiscussion.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            ConfirmDiscussion("Delete session");
            Pump(view.PendingSaves);
            Assert.Equal([previousRoom.Id], store.ListHeaders().Select(room => room.Id));
            Assert.False(File.Exists(inFlight));
            Assert.Equal(previousRoom.Id, view.CurrentRoom?.Id);
            Assert.Equal("Keep the active draft", composer.Text);
        }
        finally
        {
            window.Close();
            DeleteClosedWorkspace(directory);
        }
    }
}
