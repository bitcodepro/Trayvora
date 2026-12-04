using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Avalonia.LogicalTree;
using VoiceAgent.Application;
using VoiceAgent.Codex;
using VoiceAgent.Infrastructure;
using VoiceAgent.Speech;
using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

[Collection(ProcessEnvironmentCollection.Name)]
public sealed partial class DesktopEventsTests
{
    [Fact]
    public async Task HiddenWindowReceivesPowerMessagesAndWindowsAcceptsNotification()
    {
        if (!OperatingSystem.IsWindows()) return;
        var result = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var thread = new Thread(() =>
        {
            try
            {
                AppBuilder.Configure<Avalonia.Application>().UsePlatformDetect().SetupWithoutStarting();
                Avalonia.Application.Current!.Styles.Add(new Avalonia.Themes.Fluent.FluentTheme());
                Avalonia.Application.Current.Styles.Add(new Avalonia.Markup.Xaml.Styling.StyleInclude((Uri?)null) { Source = SourceCodeView.StylesUri });
                var window = new Window();
                using (var events = new WindowsDesktopEvents(window))
                {
                    Assert.True(events.Registered);
                    Assert.False(window.IsVisible);
                    var changes = new List<string>();
                    events.Suspending += (_, _) => changes.Add("suspend");
                    events.Resumed += (_, _) => changes.Add("resume");
                    var handle = window.TryGetPlatformHandle()!.Handle;
                    SendMessage(handle, 0x0218, 4, 0);
                    SendMessage(handle, 0x0218, 18, 0);
                    SendMessage(handle, 0x0218, 7, 0);
                    Assert.Equal(new[] { "suspend", "resume" }, changes);
                    Assert.True(events.Notify(succeeded: true));
                }
                window.Close();
                VerifyOverlay();
                VerifyOverlayNavigation();
                VerifySessions();
                VerifyClaudeFollowUpTimeout("timeout-relay");
                VerifyClaudeFollowUpTimeout("timeout-decision");
                VerifyDiscussionRename();
                VerifyDiscussionFolders();
                VerifyWorkbenchPreview();
                VerifyConstrainedWorkbenchSplitter();
                VerifyHtmlPreviewProfileFailure();
                VerifySettingsCategories();
                VerifyAppearanceReload();
                VerifyPrimaryButtonAppearance();
                VerifyCommandMode();
                VerifyCodexCommandMode();
                VerifyTerminalReplacement();
                VerifyLongSession();
                VerifyDiscussWith();
                VerifyStreamingSession();
                VerifyCollaborationFlow();
                VerifyDecisionRouting();
                VerifyPendingDesktopDecision(bindFirst: false);
                VerifyPendingDesktopDecision(bindFirst: true);
                VerifyRetryDecision();
                VerifySessionQueues();
                VerifyPausedRoomDoesNotBlockAnotherRoom();
                VerifyDraftSurvivesVoiceModeChange();
                VerifyMarkdown();
                VerifyAttachments();
                VerifyDesktopDelivery();
                VerifyDesktopRecoveryCanRetryAfterASaveFailure();
                VerifyLiveDesktopReplySurvivesLockedSessionAndRestart();
                VerifyDesktopReplyRecoversWhenASavedSessionOpens();
                VerifyDesktopReplyRecoversWhenASavedSessionOpens(decision: true);
                VerifyDeletedSessionIgnoresLateDesktopReply();
                VerifyRestoredDraftUsesItsOwnRelay();
                VerifyAudioEngineSwitch();
                VerifyAccounts();
                VerifyFloatingAgent();
                VerifyDictationDraft();
                VerifyUpdateDialog();
                VerifyVoiceRecipient();
                result.SetResult();
            }
            catch (Exception error)
            {
                result.SetException(error);
            }
        }) { IsBackground = true };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        await result.Task.WaitAsync(TimeSpan.FromMinutes(2));
    }

    private static void VerifyDiscussionRename()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-rename-");
        var window = new Window { Width = 1120, Height = 720 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var current = new DiscussionRoom { Title = "Current discussion" };
            var other = new DiscussionRoom { Title = "Another discussion", Updated = current.Updated.AddMinutes(-1) };
            store.Save(current);
            store.Save(other);
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new InvalidOperationException("Rename sent a message."),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == current.Id);
            Assert.Equal(current.Id, view.CurrentRoom?.Id);

            TextBox? RenameEditor() => view.GetLogicalDescendants().OfType<TextBox>()
                .SingleOrDefault(box => AutomationProperties.GetName(box) == "Session name");
            void KeyDown(Control source, Key key) => source.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = key });
            var row = WaitForButton(view, other.Title);
            PumpUntil(() => row.Bounds.Width > 0);
            row.RaiseEvent(new ContextRequestedEventArgs { RoutedEvent = InputElement.ContextRequestedEvent });
            var menu = Assert.IsType<MenuFlyout>(row.ContextFlyout);
            PumpUntil(() => menu.IsOpen);
            Assert.True(menu.IsOpen);
            var rename = Assert.Single(menu.Items.OfType<MenuItem>(), item => Equals(item.Header, "Rename"));
            Assert.Equal("Rename", rename.Header);
            rename.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            menu.Hide();
            PumpUntil(() => RenameEditor()?.IsFocused == true);
            var name = Assert.IsType<TextBox>(RenameEditor());
            Assert.True(name.IsFocused);
            Assert.Equal(other.Title, name.Text);
            name.Text = "Renamed from menu";
            KeyDown(name, Key.Enter);
            Pump(view.PendingSaves);
            Assert.Equal("Renamed from menu", store.ReadRoom(other.Id).Title);
            Assert.Equal(current.Id, view.CurrentRoom?.Id);

            var composer = view.GetLogicalDescendants().OfType<TextBox>().Single(box =>
                box.PlaceholderText?.StartsWith("Message Codex", StringComparison.Ordinal) == true);
            Assert.True(composer.Focus());
            composer.Text = "Keep the draft";
            KeyDown(composer, Key.F2);
            PumpUntil(() => RenameEditor()?.IsFocused == true);
            name = Assert.IsType<TextBox>(RenameEditor());
            Assert.True(name.IsFocused);
            name.Text = "Discarded";
            KeyDown(name, Key.Escape);
            Assert.Null(RenameEditor());
            Assert.Equal(current.Title, view.CurrentRoom?.Title);
            Assert.Equal("Keep the draft", composer.Text);

            KeyDown(WaitForButton(view, current.Title), Key.F2);
            PumpUntil(() => RenameEditor()?.IsFocused == true);
            name = Assert.IsType<TextBox>(RenameEditor());
            name.Text = "Renamed from F2";
            KeyDown(name, Key.Enter);
            Pump(view.PendingSaves);
            Assert.Equal("Renamed from F2", store.ReadRoom(current.Id).Title);
        }
        finally
        {
            window.Close();
            DeleteClosedWorkspace(folder);
        }
    }

    private static void VerifyWorkbenchPreview()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-workbench-");
        var window = new Window { Width = 1028, Height = 720 };
        DiscussionWindow? view = null;
        try
        {
            var path = Path.Combine(folder.FullName, "sample file%20.md");
            File.WriteAllText(path, "# Explorer preview fixture");
            var sourcePath = Path.Combine(folder.FullName, "example.cs");
            File.WriteAllText(sourcePath, "public class Example\n{\n    void Run()\n    {\n        var value = \"}\";\n\n    }\n}");
            var longSource = Path.Combine(folder.FullName, "long.txt");
            File.WriteAllText(longSource, string.Concat(Enumerable.Range(1, 1201).Select(line => $"line {line}:".PadRight(99, 'x') + "\n")));
            var store = new DiscussionStore(Path.Combine(folder.FullName, "discussions"));
            var room = new DiscussionRoom { Claude = new ClaudeChat(Guid.NewGuid(), folder.FullName, "Fixture chat") };
            store.Save(room);
            var signIn = new TaskCompletionSource<AccountStatus>(TaskCreationOptions.RunContinuationsAsynchronously);
            var signedIn = false;
            var invalidStatus = false;
            var selectedTools = new List<WorkbenchTool>();
            view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new InvalidOperationException("Preview sent a message."),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                ExplorerSettingsDirectory = folder.FullName,
                OpenTool = tool => { selectedTools.Add(tool); return Task.CompletedTask; },
                CheckAgentAccount = (route, ct) =>
                {
                    if (route.Agent == DiscussionMember.Claude || signedIn)
                        return Task.FromResult(new AccountStatus(true, "Signed in"));
                    if (invalidStatus) throw new InvalidDataException("Invalid account/read response.");
                    return signIn.Task.WaitAsync(ct);
                },
            };
            var openedAccounts = false;
            view.AgentSignInRequested += () => openedAccounts = true;
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            void Click(string name) => WaitForButton(view, name).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            WaitForButton(view, "Codex Checking…");
            WaitForButton(view, "Claude ready");
            signIn.SetResult(new AccountStatus(false, "Not signed in", NeedsLogin: true));
            Click("Codex Sign-in required");
            Assert.True(openedAccounts);
            invalidStatus = true;
            view.RefreshAgentPresence(force: true);
            WaitForButton(view, "Codex Status unknown");
            signedIn = true;
            view.RefreshAgentPresence(force: true);
            WaitForButton(view, "Codex ready");
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), text => text.Text == "Ready to work with multiple agents");
            var sharedBrief = Assert.Single(view.GetLogicalDescendants().OfType<Button>(), button => Equals(button.Content, "Shared brief"));
            Assert.Empty(store.ReadRoom(room.Id).Messages);
            Assert.True(sharedBrief.IsEffectivelyVisible);
            sharedBrief.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            var briefEditor = Assert.Single(view.GetLogicalDescendants().OfType<TextBox>(),
                box => box.PlaceholderText == "Shared goal, constraints and decisions for both agents");
            Assert.True(briefEditor.IsEffectivelyVisible);
            const string brief = "Prepare the plan before editing anything.";
            briefEditor.Text = brief;
            PumpUntil(() => store.ReadRoom(room.Id).Brief == brief);
            var savedBrief = store.ReadRoom(room.Id);
            Assert.Equal(brief, savedBrief.Brief);
            Assert.Empty(savedBrief.Messages);
            sharedBrief.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            var workbenchMenu = Assert.Single(view.GetLogicalDescendants().OfType<Menu>());
            var toolsMenu = Assert.Single(workbenchMenu.Items.OfType<MenuItem>(), item => Equals(item.Header, "Tools"));
            foreach (var label in new[] { "Quick questions", "Deep questions", "Audio to text", "Text to audio" })
                Assert.Single(toolsMenu.Items.OfType<MenuItem>(), item => Equals(item.Header, label))
                    .RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.Equal([WorkbenchTool.QuickQuestions, WorkbenchTool.DeepQuestions, WorkbenchTool.AudioToText, WorkbenchTool.TextToAudio], selectedTools);
            var sidebar = Assert.Single(view.GetLogicalDescendants().OfType<Border>(), panel => panel.Classes.Contains("discussion-sidebar"));
            Assert.DoesNotContain(sidebar.GetLogicalDescendants().OfType<TextBlock>(), text => text.Text is "Trayvora" or "T");
            var heading = Assert.Single(view.GetLogicalDescendants().OfType<TextBox>(), box => AutomationProperties.GetName(box) == "Discussion title");
            Assert.Equal(room.Title, heading.Text);
            var titleCaption = Assert.Single(Assert.IsAssignableFrom<Grid>(heading.Parent).Children.OfType<TextBlock>());
            Assert.Equal(room.Title, ToolTip.GetTip(heading));
            Assert.Equal(Avalonia.Media.TextTrimming.CharacterEllipsis, titleCaption.TextTrimming);
            Assert.Equal(Avalonia.Layout.VerticalAlignment.Center, titleCaption.VerticalAlignment);
            Assert.Equal(room.Title, titleCaption.Text);
            var workspaceExplorer = Assert.Single(view.GetLogicalDescendants().OfType<WorkspaceExplorer>());
            Assert.True(workspaceExplorer.IsEffectivelyVisible);
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), text => text.IsEffectivelyVisible && text.Text == "Files");
            Assert.DoesNotContain(view.GetLogicalDescendants().OfType<Button>(), button => Equals(button.Content, "Activity"));
            view.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.K, KeyModifiers = KeyModifiers.Control });
            Assert.True(Assert.Single(view.GetLogicalDescendants().OfType<TextBox>(), box =>
                AutomationProperties.GetName(box) == "Search sessions and messages").IsFocused);

            Click("Close discussion tab");
            Assert.Null(view.CurrentRoom);
            Assert.False(heading.IsEffectivelyVisible);
            Click(room.Title);
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            Assert.True(heading.IsEffectivelyVisible);

            Button VisiblePanelControl(string name)
            {
                var button = WaitForButton(view, name);
                PumpUntil(() => button.IsEffectivelyVisible && button.Bounds.Width > 0 && button.Bounds.Height > 0);
                Assert.True(button.IsEffectivelyVisible, $"{name} must remain visible.");
                Assert.True(button.IsEnabled);
                Assert.True(button.Bounds.Width > 0 && button.Bounds.Height > 0);
                return button;
            }
            void TogglePanel(string name) => VisiblePanelControl(name).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            GridSplitter Divider(string name) => view.GetLogicalDescendants().OfType<GridSplitter>()
                .Single(splitter => AutomationProperties.GetName(splitter) == name);
            var leftDivider = Divider("Resize discussions");
            var rightDivider = Divider("Resize file explorer");
            var shell = Assert.IsType<Grid>(leftDivider.Parent);
            var chatColumn = shell.ColumnDefinitions[2];
            var filesColumn = shell.ColumnDefinitions[4];
            var settings = new DiscussionSettings(folder.FullName);
            settings.SaveRounds(7);

            PumpUntil(() => sidebar.Bounds.Width > 0 && filesColumn.ActualWidth > 0 && chatColumn.ActualWidth > 0);
            var initialSidebar = sidebar.Bounds.Width;
            var initialFiles = filesColumn.ActualWidth;
            var initialChat = chatColumn.ActualWidth;
            const double tolerance = 2;
            // A small Windows desktop can arrange the window narrower than its requested width.
            // Leave room for a second drag and a separate check at the chat's minimum width.
            var leftMove = Math.Floor(Math.Min(55, (initialChat - chatColumn.MinWidth) / 2));
            Assert.InRange(leftMove, 8, 55);
            DragDivider(leftDivider, leftMove);
            PumpUntil(() => Math.Abs(sidebar.Bounds.Width - initialSidebar - leftMove) <= tolerance);
            Assert.InRange(sidebar.Bounds.Width - initialSidebar, leftMove - tolerance, leftMove + tolerance);
            Assert.InRange(filesColumn.ActualWidth - initialFiles, -1, 1);

            var sidebarWidth = sidebar.Bounds.Width;
            var rightMove = Math.Floor(Math.Min(70, (chatColumn.ActualWidth - chatColumn.MinWidth) / 2));
            Assert.InRange(rightMove, 8, 70);
            DragDivider(rightDivider, -rightMove);
            PumpUntil(() => Math.Abs(filesColumn.ActualWidth - initialFiles - rightMove) <= tolerance);
            Assert.InRange(filesColumn.ActualWidth - initialFiles, rightMove - tolerance, rightMove + tolerance);
            Assert.InRange(sidebar.Bounds.Width - sidebarWidth, -1, 1);
            var totalMove = leftMove + rightMove;
            Assert.InRange(initialChat - chatColumn.ActualWidth, totalMove - tolerance, totalMove + tolerance);

            var filesWidth = filesColumn.ActualWidth;
            var growthUntilChatMinimum = chatColumn.ActualWidth - chatColumn.MinWidth;
            Assert.InRange(growthUntilChatMinimum, 8, filesColumn.MaxWidth - filesWidth - tolerance);
            DragDivider(rightDivider, -(growthUntilChatMinimum + 32));
            PumpUntil(() => Math.Abs(chatColumn.ActualWidth - chatColumn.MinWidth) <= tolerance);
            Assert.InRange(chatColumn.ActualWidth - chatColumn.MinWidth, -tolerance, tolerance);
            Assert.InRange(filesColumn.ActualWidth - filesWidth, growthUntilChatMinimum - tolerance,
                growthUntilChatMinimum + tolerance);
            Assert.InRange(sidebar.Bounds.Width - sidebarWidth, -1, 1);
            DragDivider(rightDivider, filesColumn.ActualWidth - filesWidth);
            PumpUntil(() => Math.Abs(filesColumn.ActualWidth - filesWidth) < 1);
            Assert.InRange(filesColumn.ActualWidth - filesWidth, -1, 1);
            filesWidth = filesColumn.ActualWidth;
            var storedWidths = settings.PanelWidths;
            Assert.InRange(storedWidths.Discussions!.Value - sidebarWidth, -1, 1);
            Assert.InRange(storedWidths.Files!.Value - filesWidth, -1, 1);
            Assert.Equal(7, settings.Rounds);

            TogglePanel("Collapse discussions");
            TogglePanel("Collapse file explorer");
            Assert.False(leftDivider.IsEffectivelyVisible);
            Assert.False(rightDivider.IsEffectivelyVisible);
            var toolbar = Assert.Single(view.GetLogicalDescendants().OfType<Border>(), panel => panel.Classes.Contains("discussion-header"));
            var timeline = Assert.Single(view.GetLogicalDescendants().OfType<StackPanel>(), panel => panel.Name == "DiscussionTimeline")
                .GetLogicalAncestors().OfType<Grid>().First();
            Pump(Task.Delay(50));
            var chatHeight = timeline.Bounds.Height;
            var toolbarHeight = toolbar.Bounds.Height;
            Assert.True(toolbarHeight > 0);

            TogglePanel("Collapse header");
            PumpUntil(() => timeline.Bounds.Height > chatHeight);
            Assert.False(toolbar.IsEffectivelyVisible);
            Assert.InRange(timeline.Bounds.Height - chatHeight, toolbarHeight - 1, toolbarHeight + 1);
            Assert.DoesNotContain(view.GetLogicalDescendants().OfType<Button>(), button => AutomationProperties.GetName(button) == "Open terminal");
            VisiblePanelControl("Expand discussions");
            var reopenContext = VisiblePanelControl("Expand file explorer");
            var restoreIcon = Assert.Single(Assert.IsType<StackPanel>(reopenContext.Content).Children.OfType<PathIcon>());
            Assert.Equal(17, restoreIcon.Height);
            Assert.Equal(17, Assert.IsType<PathIcon>(VisiblePanelControl("Expand discussions").Content).Height);
            VisiblePanelControl("Expand header");

            TogglePanel("Expand discussions");
            TogglePanel("Expand file explorer");
            Assert.False(reopenContext.IsEffectivelyVisible);
            TogglePanel("Expand header");
            VisiblePanelControl("Collapse discussions");
            VisiblePanelControl("Collapse file explorer");
            VisiblePanelControl("Collapse header");
            Assert.True(leftDivider.IsEffectivelyVisible);
            Assert.True(rightDivider.IsEffectivelyVisible);
            PumpUntil(() => Math.Abs(sidebar.Bounds.Width - sidebarWidth) < 1 && Math.Abs(filesColumn.ActualWidth - filesWidth) < 1);
            Assert.InRange(sidebar.Bounds.Width - sidebarWidth, -1, 1);
            Assert.InRange(filesColumn.ActualWidth - filesWidth, -1, 1);
            rightDivider.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Right });
            PumpUntil(() => filesColumn.ActualWidth < filesWidth - 12);
            Assert.InRange(filesWidth - filesColumn.ActualWidth, 14, 18);
            filesWidth = filesColumn.ActualWidth;
            storedWidths = new DiscussionSettings(folder.FullName).PanelWidths;
            Assert.InRange(storedWidths.Files!.Value - filesWidth, -1, 1);
            settings.SaveRounds(6);
            Assert.Equal(storedWidths, settings.PanelWidths);

            window.Width = 900;
            TogglePanel("Expand file explorer");
            VisiblePanelControl("Collapse file explorer");
            PumpUntil(() => filesColumn.ActualWidth > 0 &&
                Math.Abs(shell.ColumnDefinitions.Sum(column => column.ActualWidth) - shell.Bounds.Width) < 2);
            Assert.InRange(shell.ColumnDefinitions.Sum(column => column.ActualWidth) - shell.Bounds.Width, -2, 2);
            Assert.True(chatColumn.ActualWidth >= 419);
            Assert.Equal(storedWidths, settings.PanelWidths);
            window.Width = 1180;
            PumpUntil(() => Math.Abs(filesColumn.ActualWidth - filesWidth) < 1);
            Assert.InRange(filesColumn.ActualWidth - filesWidth, -1, 1);
            Assert.InRange(sidebar.Bounds.Width - sidebarWidth, -1, 1);
            var codexSearch = view.GetLogicalDescendants().OfType<TextBox>()
                .Single(box => AutomationProperties.GetName(box) == "Search Codex chats");
            Assert.False(codexSearch.IsEffectivelyVisible);
            Click("Configure Codex chat");
            Assert.True(codexSearch.IsEffectivelyVisible);
            Click("Configure Codex chat");
            Assert.False(codexSearch.IsEffectivelyVisible);
            var explorer = view.GetLogicalDescendants().OfType<WorkspaceExplorer>().Single();
            Assert.True(explorer.IsEffectivelyVisible);
            var editor = view.GetLogicalDescendants().OfType<TextBox>().First(box => box.AcceptsReturn && box.IsEffectivelyVisible);
            editor.Text = "Keep this draft";
            TreeViewItem? FindFile(string name) => explorer.GetLogicalDescendants().OfType<TreeViewItem>()
                .FirstOrDefault(item => AutomationProperties.GetName(item) == name);
            void OpenFile(string name)
            {
                PumpUntil(() => FindFile(name) is not null);
                Assert.IsType<TreeViewItem>(FindFile(name)).RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Enter });
            }
            OpenFile(Path.GetFileName(path));
            PumpUntil(() => view.GetLogicalDescendants().OfType<SourceCodeView>().Any(box => box.Text?.Contains("Explorer preview fixture", StringComparison.Ordinal) == true));
            Assert.Contains(view.GetLogicalDescendants().OfType<SourceCodeView>(), box => box.Text?.Contains("Explorer preview fixture", StringComparison.Ordinal) == true);
            Click("Maximize");
            var maximized = Assert.Single(view.GetLogicalDescendants().OfType<FilePreview>());
            var previewHost = Assert.IsType<Grid>(maximized.Parent);
            Assert.Same(shell, previewHost.Parent);
            Assert.Equal(shell.ColumnDefinitions.Count, Grid.GetColumnSpan(previewHost));
            Click("Restore");
            view.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Escape });
            Assert.Empty(view.GetLogicalDescendants().OfType<FilePreview>());
            Assert.Equal("Keep this draft", editor.Text);
            OpenFile("example.cs");
            PumpUntil(() => view.GetLogicalDescendants().OfType<SourceCodeView>().Any(code => code.HasFolds));
            var code = Assert.Single(view.GetLogicalDescendants().OfType<SourceCodeView>());
            Assert.True(code.IsReadOnly);
            Assert.Equal(2, code.Folds.Count());
            Assert.True(code.TextArea.TextView.IsEffectivelyVisible);
            Assert.Contains(code.TextArea.TextView.VisualLines, line => line.FirstDocumentLine.LineNumber == 1);
            var filePane = Assert.Single(view.GetLogicalDescendants().OfType<FilePreview>());
            void SourceButton(string caption) => filePane.GetLogicalDescendants().OfType<Button>().Single(b => Equals(b.Content, caption))
                .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            SourceButton("Collapse all");
            Assert.All(code.Folds, fold => Assert.True(fold.IsFolded));
            var lineField = view.GetLogicalDescendants().OfType<TextBox>().Single(box => box.PlaceholderText == "Line");
            lineField.Text = "5";
            SourceButton("Go to line");
            Assert.Contains("var value", code.SelectedText);
            Assert.All(code.Folds, fold => Assert.False(fold.IsFolded));
            SourceButton("Collapse all");
            SourceButton("Expand all");
            Assert.All(code.Folds, fold => Assert.False(fold.IsFolded));
            code.Select(code.Text.IndexOf("void Run()", StringComparison.Ordinal), "void Run()".Length);
            var questions = Assert.Single(filePane.GetLogicalDescendants().OfType<WrapPanel>(), panel => panel.Name == "SelectionQuestions");
            PumpUntil(() => questions.IsEffectivelyVisible);
            Assert.True(questions.IsEffectivelyVisible);
            var ask = Assert.Single(questions.Children.OfType<SplitButton>());
            Assert.Equal("Ask Codex", ask.Content);
            var menu = Assert.IsType<MenuFlyout>(ask.Flyout);
            var useClaude = Assert.Single(menu.Items.OfType<MenuItem>(), item => Equals(item.Header, "Use Claude"));
            useClaude.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.Equal("Ask Claude", ask.Content);
            Assert.Equal("Keep this draft", editor.Text);
            ask.RaiseEvent(new RoutedEventArgs(SplitButton.ClickEvent));
            Assert.Equal(DiscussionWindow.DiscussionTarget.Claude, view.CurrentRoom!.Draft!.To);
            Assert.DoesNotContain("What is it?", editor.Text);
            Assert.Contains("void Run()", editor.Text);
            Assert.Contains("(line 3 · file on disk)", editor.Text);
            Assert.Empty(view.GetLogicalDescendants().OfType<FilePreview>());

            editor.Clear();
            OpenFile("example.cs");
            PumpUntil(() => view.GetLogicalDescendants().OfType<SourceCodeView>().Any(box => box.HasFolds));
            filePane = Assert.Single(view.GetLogicalDescendants().OfType<FilePreview>());
            code = Assert.Single(filePane.GetLogicalDescendants().OfType<SourceCodeView>());
            lineField = Assert.Single(filePane.GetLogicalDescendants().OfType<TextBox>(), box => box.PlaceholderText == "Line");
            lineField.Text = "5";
            SourceButton("Go to line");
            Assert.Contains("var value", code.SelectedText);
            lineField.Text = "6";
            SourceButton("Go to line");
            Assert.Equal(0, code.SelectionLength);
            Assert.Equal(6, code.Document.GetLineByOffset(code.CaretOffset).LineNumber);
            var footer = Assert.Single(filePane.GetLogicalDescendants().OfType<WrapPanel>(), panel => panel.Name == "FileQuestions");
            Assert.Single(footer.Children.OfType<SplitButton>()).RaiseEvent(new RoutedEventArgs(SplitButton.ClickEvent));
            Assert.Contains("(line 6 · file on disk)", editor.Text);
            Assert.DoesNotContain("var value", editor.Text);
            Assert.DoesNotContain("public class", editor.Text);
            Assert.Empty(view.GetLogicalDescendants().OfType<FilePreview>());

            editor.Clear();
            OpenFile("long.txt");
            PumpUntil(() => view.GetLogicalDescendants().OfType<SourceCodeView>().Any(box => box.Text.Length > FilePreview.MaxQuoteCharacters));
            filePane = Assert.Single(view.GetLogicalDescendants().OfType<FilePreview>());
            code = Assert.Single(filePane.GetLogicalDescendants().OfType<SourceCodeView>());
            Assert.True(code.Text.Length > FilePreview.MaxQuoteCharacters);
            code.Select(0, code.Text.Length);
            footer = Assert.Single(filePane.GetLogicalDescendants().OfType<WrapPanel>(), panel => panel.Name == "FileQuestions");
            Assert.Single(footer.Children.OfType<SplitButton>()).RaiseEvent(new RoutedEventArgs(SplitButton.ClickEvent));
            Assert.Contains("(lines 1–1200 · file on disk · excerpt truncated)", editor.Text);
            Assert.Contains("line 1200:", editor.Text);
            Assert.DoesNotContain("line 1201:", editor.Text);
            Assert.Empty(view.GetLogicalDescendants().OfType<FilePreview>());

            using (var image = new Avalonia.Media.Imaging.WriteableBitmap(new PixelSize(6, 4), new Vector(96, 96)))
                image.Save(Path.Combine(folder.FullName, "new-image.png"), Avalonia.Media.Imaging.PngBitmapEncoderOptions.Default);
            OpenFile("new-image.png");
            PumpUntil(() => view.GetLogicalDescendants().OfType<Image>().Any(image => image.Source is not null));
            var viewer = Assert.Single(view.GetLogicalDescendants().OfType<ImagePreview>());
            var imageContent = Assert.IsType<Image>(viewer.Child);
            Assert.NotNull(imageContent.Source);
            WaitForButton(view, "Zoom in").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.True(imageContent.RenderTransform!.Value.M11 > 1);
            var offset = imageContent.RenderTransform.Value.M31;
            using (var pointer = new Pointer(21, PointerType.Mouse, isPrimary: true))
            {
                var center = viewer.Bounds.Center;
                viewer.RaiseEvent(new PointerPressedEventArgs(viewer, pointer, viewer, center, 0,
                    new PointerPointProperties(RawInputModifiers.LeftMouseButton, PointerUpdateKind.LeftButtonPressed), KeyModifiers.None, 1));
                viewer.RaiseEvent(new PointerEventArgs(InputElement.PointerMovedEvent, viewer, pointer, viewer, center + new Vector(15, 0), 1,
                    new PointerPointProperties(RawInputModifiers.LeftMouseButton, PointerUpdateKind.Other), KeyModifiers.None));
                viewer.RaiseEvent(new PointerReleasedEventArgs(viewer, pointer, viewer, center, 2,
                    new PointerPointProperties(RawInputModifiers.None, PointerUpdateKind.LeftButtonReleased), KeyModifiers.None, MouseButton.Left));
            }
            Assert.True(imageContent.RenderTransform.Value.M31 > offset);
            WaitForButton(view, "Fit image to view").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal(1, imageContent.RenderTransform.Value.M11);
            view.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Escape });

            var page = Path.Combine(folder.FullName, "preview.html");
            File.WriteAllText(page, "<link rel='stylesheet' href='preview.css'><h1>Trayvora HTML test</h1>");
            File.WriteAllText(Path.Combine(folder.FullName, "preview.css"), "h1 { color: rebeccapurple; }");
            OpenFile("preview.html");
            PumpUntil(() => view.GetLogicalDescendants().OfType<HtmlPreview>().Any());
            var html = Assert.Single(view.GetLogicalDescendants().OfType<HtmlPreview>());
            Assert.NotNull(html.Resource("https://trayvora-preview.invalid/index.html", "GET", asset: false));
            Assert.Equal("text/css", html.Resource("https://trayvora-preview.invalid/preview.css", "GET", asset: true)?.Mime);
            Assert.Null(html.Resource("https://example.test/preview.css", "GET", asset: true));
            Assert.Null(html.Resource("https://trayvora-preview.invalid/%2e%2e%5cpreview.css", "GET", asset: true));
            Assert.True(WaitForButton(view, "Open in browser").IsEnabled);
            // Render through the installed browser in an interactive Windows session.
            // Hosted CI still verifies the preview controls, content rules and packaged loader.
            if (Environment.GetEnvironmentVariable("TRAYVORA_LIVE_WEBVIEW2") == "1")
            {
                Assert.True(HtmlPreview.IsRuntimeAvailable());
                PumpUntil(() => view.GetLogicalDescendants().OfType<TextBlock>().Any(text => text.Text == "HTML preview"));
                Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), text => text.Text == "HTML preview");
            }
            WaitForButton(view, "Source").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => view.GetLogicalDescendants().OfType<SourceCodeView>().Any(source => source.Text.Contains("Trayvora HTML test")));
            Assert.DoesNotContain(view.GetLogicalDescendants().OfType<HtmlPreview>(), _ => true);
            view.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Escape });
            string? openedHtml = null;
            var markdown = new MarkdownView { OpenHtml = code => openedHtml = code };
            markdown.Show("```html\n<b>render me</b>\n```");
            WaitForButton(markdown, "Preview HTML").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal("<b>render me</b>", openedHtml);
            const string fullDocument = "<!doctype html><html><body>Render this page</body></html>";
            markdown.Show(fullDocument);
            WaitForButton(markdown, "Preview HTML").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal(fullDocument, openedHtml);
            Assert.Equal(fullDocument, markdown.CopyText);
            string? openedImage = null;
            var imageReply = new MarkdownView
            {
                PreviewImage = image => FilePreview.ReadThumbnailAsync(image, folder.FullName, null),
                OpenFile = path => openedImage = path,
            };
            imageReply.Show("[Generated image](new-image.png)");
            WaitForButton(imageReply, "Generated image").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal("new-image.png", openedImage);

            var viewMenu = view.GetLogicalDescendants().OfType<Menu>().Single().Items.OfType<MenuItem>()
                .Single(item => Equals(item.Header, "View"));
            viewMenu.Items.OfType<MenuItem>().Single(item => Equals(item.Header, "Light theme"))
                .RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.True(TrayvoraTheme.IsLight);
            viewMenu.Items.OfType<MenuItem>().Single(item => Equals(item.Header, "Dark theme"))
                .RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.False(TrayvoraTheme.IsLight);

            var repository = Directory.CreateDirectory(Path.Combine(folder.FullName, "session-only-repo")).FullName;
            Pump(LocalActions.InitializeEmptyRepositoryAsync(repository));
            var nested = Directory.CreateDirectory(Path.Combine(repository, "nested-changes")).FullName;
            var firstChange = Path.Combine(nested, "a.txt");
            var secondChange = Path.Combine(nested, "b.txt");
            File.WriteAllText(firstChange, "first change");
            File.WriteAllText(secondChange, "second change");
            workspaceExplorer.SetWorkspace(repository);
            PumpUntil(() => workspaceExplorer.ChangedFiles.Count == 2 && FindFile("nested-changes") is not null);
            var nestedRow = Assert.IsType<TreeViewItem>(FindFile("nested-changes"));
            nestedRow.IsExpanded = true;
            PumpUntil(() => FindFile("a.txt") is not null);
            var firstChangeRow = Assert.IsType<TreeViewItem>(FindFile("a.txt"));
            view.OpenExplorerFile(firstChange, repository);

            var showWorkspace = Assert.Single(workspaceExplorer.GetLogicalDescendants().OfType<CheckBox>(),
                box => Equals(box.Content, "Show session workspace"));
            showWorkspace.IsChecked = false;
            Assert.False(nestedRow.IsEffectivelyVisible);
            Assert.Equal([firstChange, secondChange], workspaceExplorer.ChangedFiles.Select(change => change.Path));
            var preview = Assert.Single(view.GetLogicalDescendants().OfType<FilePreview>());
            var nextChange = Assert.Single(preview.FooterActions.Children.OfType<Button>(), button => Equals(button.Content, "Next change ›"));
            Assert.True(nextChange.IsEnabled);
            nextChange.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Contains(Assert.Single(view.GetLogicalDescendants().OfType<FilePreview>()).GetLogicalDescendants().OfType<TextBlock>(),
                text => text.Text == "b.txt");

            showWorkspace.IsChecked = true;
            Assert.True(nestedRow.IsEffectivelyVisible);
            Assert.True(nestedRow.IsExpanded);
            Assert.Same(firstChangeRow, FindFile("a.txt"));

            var project = Directory.CreateDirectory(Path.Combine(folder.FullName, "project-workspace")).FullName;
            var checkoutA = Directory.CreateDirectory(Path.Combine(project, "repo-a")).FullName;
            var checkoutB = Directory.CreateDirectory(Path.Combine(project, "repo-b")).FullName;
            Pump(LocalActions.InitializeEmptyRepositoryAsync(checkoutA));
            Pump(LocalActions.InitializeEmptyRepositoryAsync(checkoutB));
            var changeA = Path.Combine(checkoutA, "repo-a.txt");
            var changeB = Path.Combine(checkoutB, "repo-b.txt");
            File.WriteAllText(changeA, "A");
            File.WriteAllText(changeB, "B");
            var activeRoom = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            Pump(view.SetDiscussionWorkspaceAsync(activeRoom, project));
            Assert.Equal(project, store.ReadRoom(activeRoom.Id).WorkspaceFolder);
            PumpUntil(() => workspaceExplorer.ChangedFiles.Count == 2);
            Assert.True(new HashSet<string> { changeA, changeB }.SetEquals(workspaceExplorer.ChangedFiles.Select(change => change.Path)));
            Assert.Contains((changeA, checkoutA), workspaceExplorer.ChangedFiles);
            Assert.Contains((changeB, checkoutB), workspaceExplorer.ChangedFiles);
            // Codex is still queued to create a Desktop chat in A when the discussion moves to B.
            activeRoom.CodexDesktop = true;
            activeRoom.CodexChatId = Guid.Empty;
            activeRoom.CodexWorkspace = activeRoom.NewCodexFolder = project;
            activeRoom.NewCodexBindingId = Guid.NewGuid();
            Pump(view.SetDiscussionWorkspaceAsync(activeRoom, repository));
            Assert.Equal(repository, store.ReadRoom(activeRoom.Id).WorkspaceFolder);
            var previousClaude = activeRoom.Claude?.Id;
            WaitForButton(view, "New Claude chat").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => activeRoom.Claude is { } chat && chat.Id != previousClaude);
            Pump(view.PendingSaves);
            var configured = store.ReadRoom(activeRoom.Id);
            Assert.Equal(project, configured.NewCodexFolder);
            Assert.Equal(repository, configured.Claude?.Workspace);
            PumpUntil(() => workspaceExplorer.ChangedFiles.Any(change => change.Path == firstChange));
            Assert.DoesNotContain(workspaceExplorer.ChangedFiles, change => change.Path == changeA);
            view.Pause();
            Pump(view.PendingSaves);
        }
        finally
        {
            view?.DisposeWorkbench();
            window.Close();
            DeleteClosedWorkspace(folder);
        }
    }

    private static void DragDivider(GridSplitter splitter, double delta)
    {
        splitter.RaiseEvent(new VectorEventArgs { RoutedEvent = Thumb.DragStartedEvent, Vector = new Vector(2, 10) });
        splitter.RaiseEvent(new VectorEventArgs { RoutedEvent = Thumb.DragDeltaEvent, Vector = new Vector(delta, 0) });
        splitter.RaiseEvent(new VectorEventArgs { RoutedEvent = Thumb.DragCompletedEvent, Vector = new Vector(2, 10) });
    }

    private static void VerifyConstrainedWorkbenchSplitter()
    {
        const double preferred = 500;
        const double wideWindow = 1540;
        var folder = Directory.CreateTempSubdirectory("trayvora-constrained-workbench-");
        // Exercise exact workbench widths even when the runner's desktop caps native window size.
        var host = new ScrollViewer { HorizontalScrollBarVisibility = ScrollBarVisibility.Auto };
        var window = new Window { Width = 1028, Height = 680, Content = host };
        var settings = new DiscussionSettings(folder.FullName);
        settings.SavePanelWidths(preferred, preferred);

        DiscussionWindow CreateView()
        {
            var store = new DiscussionStore(Path.Combine(folder.FullName, "discussions"));
            var workbench = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new InvalidOperationException("Resize sent a message."),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                ExplorerSettingsDirectory = folder.FullName,
                Width = wideWindow,
            };
            workbench.Initialize();
            return workbench;
        }

        static GridSplitter FilesDivider(DiscussionWindow workbench) =>
            Assert.Single(workbench.GetLogicalDescendants().OfType<GridSplitter>(),
                control => AutomationProperties.GetName(control) == "Resize file explorer");

        static void AssertWidths(Grid shell, double discussionsWidth, double filesWidth)
        {
            var left = shell.ColumnDefinitions[0];
            var right = shell.ColumnDefinitions[4];
            PumpUntil(() => Math.Abs(left.ActualWidth - discussionsWidth) <= 1 && Math.Abs(right.ActualWidth - filesWidth) <= 1);
            Assert.InRange(left.ActualWidth - discussionsWidth, -1, 1);
            Assert.InRange(right.ActualWidth - filesWidth, -1, 1);
        }

        var view = CreateView();
        try
        {
            host.Content = view;
            window.Show();
            var splitter = FilesDivider(view);
            var shell = Assert.IsType<Grid>(splitter.Parent);
            var left = shell.ColumnDefinitions[0];
            var right = shell.ColumnDefinitions[4];
            AssertWidths(shell, preferred, preferred);

            view.Width = 1100;
            PumpUntil(() => left.ActualWidth < 499 && right.ActualWidth < 499);
            Assert.InRange(left.ActualWidth, left.MinWidth, 499);
            Assert.InRange(right.ActualWidth, right.MinWidth + 60, 499);
            var leftWidth = left.ActualWidth;
            var rightWidthBeforeDrag = right.ActualWidth;
            DragDivider(splitter, 60);
            PumpUntil(() => right.ActualWidth < rightWidthBeforeDrag - 48);
            Assert.InRange(rightWidthBeforeDrag - right.ActualWidth, 58, 62);
            Assert.InRange(left.ActualWidth - leftWidth, -1, 1);
            var rightWidth = right.ActualWidth;
            var stored = settings.PanelWidths;
            Assert.Equal(preferred, stored.Discussions);
            Assert.InRange(stored.Files!.Value - rightWidth, -1, 1);

            WaitForButton(view, "Collapse file explorer").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => !splitter.IsEffectivelyVisible);
            Assert.False(splitter.IsEffectivelyVisible);
            WaitForButton(view, "Expand file explorer").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            AssertWidths(shell, leftWidth, rightWidth);

            view.Width = 1150;
            PumpUntil(() => left.ActualWidth > leftWidth + 10);
            Assert.InRange(left.ActualWidth, leftWidth + 10, preferred);
            Assert.InRange(right.ActualWidth - rightWidth, -1, 1);

            view.Width = wideWindow;
            AssertWidths(shell, preferred, rightWidth);
            Assert.Equal(stored, new DiscussionSettings(folder.FullName).PanelWidths);

            host.Content = null;
            view.DisposeWorkbench();
            view = CreateView();
            host.Content = view;
            AssertWidths(Assert.IsType<Grid>(FilesDivider(view).Parent), preferred, rightWidth);
        }
        finally
        {
            window.Close();
            view.DisposeWorkbench();
            DeleteClosedWorkspace(folder);
        }
    }

    private static void VerifyHtmlPreviewProfileFailure()
    {
        const string fragment = "<p>private preview fixture</p>";
        const string settingsVariable = "VOICEAGENT_SETTINGS_DIR";
        const string message = "Could not prepare the HTML preview profile. Check folder write access or use Open in browser.";
        var previousSettings = Environment.GetEnvironmentVariable(settingsVariable);
        var folder = Directory.CreateTempSubdirectory("trayvora-html-profile-");
        var window = new Window { Width = 900, Height = 700 };
        try
        {
            Environment.SetEnvironmentVariable(settingsVariable, folder.FullName);
            File.WriteAllText(Path.Combine(folder.FullName, "html-preview-runtime"), "A file blocks directory creation.");
            File.WriteAllText(Path.Combine(folder.FullName, "page.html"), fragment);

            foreach (var inlineHtml in new[] { null, fragment })
            {
                var pane = new FilePreview("page.html", folder.FullName, null, _ => null, inlineHtml: inlineHtml);
                window.Content = pane;
                if (!window.IsVisible) window.Show();
                IEnumerable<string?> Labels() => pane.GetLogicalDescendants().OfType<TextBlock>().Select(label => label.Text);
                PumpUntil(() => Labels().Contains(message));
                Assert.Contains(message, Labels());
                Assert.DoesNotContain(Labels(), text => text?.Contains("requires the Microsoft Edge", StringComparison.Ordinal) == true);
                Assert.True(WaitForButton(pane, "Open in browser").IsEnabled);
                window.Content = null;
            }

            var entries = ErrorLog.Entries();
            Assert.Equal(2, entries.Count);
            Assert.All(entries, entry =>
            {
                Assert.Equal("HTML preview", entry.Where);
                Assert.Equal("Prepare browser profile", entry.Context);
                Assert.Equal("IOException", entry.Type);
                Assert.Matches("^HRESULT 0x[0-9A-F]{8}$", entry.Message);
                Assert.Empty(entry.Details);
            });
            var log = File.ReadAllText(ErrorLog.File);
            Assert.DoesNotContain("trayvora-html-profile-", log);
            Assert.DoesNotContain("private preview fixture", log);
            Assert.DoesNotContain("page.html", log);
        }
        finally
        {
            window.Close();
            Environment.SetEnvironmentVariable(settingsVariable, previousSettings);
            DeleteClosedWorkspace(folder);
        }
    }

    private static void VerifyOverlay()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-overlay-");
        var modelPath = Path.Combine(folder.FullName, "model");
        File.WriteAllBytes(modelPath, []);
        try
        {
            using var history = new RequestHistory(folder.FullName);
            var overlay = new VoiceOverlay(new TestRecorder(), new TestTranscriber(), new WhisperModel(modelPath),
                new CodexSession(folder.FullName), history, "Test shortcut");
            Assert.False(overlay.IsVisible);
            overlay.Show();
            using var toolInput = System.Text.Json.JsonDocument.Parse("""{"query":"test"}""");
            var chat = new ClaudeChat(Guid.NewGuid(), folder.FullName, "Test chat");
            foreach (var allow in new[] { false, true })
            {
                var result = overlay.ConfirmClaudeToolAsync(chat, "mcp__example__lookup", toolInput.RootElement, default);
                PumpUntil(() => overlay.OwnedWindows.Any(w => w.Title == "Claude Code · MCP permission"));
                var prompt = overlay.OwnedWindows.Single(w => w.Title == "Claude Code · MCP permission");
                var controls = prompt.GetLogicalDescendants().ToArray();
                Assert.Equal(toolInput.RootElement.GetRawText(), controls.OfType<TextBox>().Single().Text);
                controls.OfType<Button>().Single(b => Equals(b.Content, allow ? "Allow once" : "Deny"))
                    .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Pump(result);
                Assert.Equal(allow, result.Result);
            }
            Pump(overlay.RefreshDevicesAsync());
            var recording = overlay.ToggleRecordingAsync();
            Pump(overlay.ToggleRecordingAsync());
            Pump(recording);

            var buttons = overlay.GetLogicalDescendants().OfType<Button>().ToArray();
            var download = buttons.Single(button => Equals(button.Content, "Download selected Whisper model"));
            Assert.False(download.IsVisible);
            var transcript = overlay.GetLogicalDescendants().OfType<TextBox>().Single(box => box.PlaceholderText == "Type a message or edit your transcript");
            Assert.Equal(Avalonia.Layout.VerticalAlignment.Top, transcript.VerticalContentAlignment);
            Assert.Equal("Test transcript", transcript.Text);
            transcript.Text = "Edited transcript";
            Assert.Equal("Edited transcript", transcript.Text);
            var send = buttons.Single(button => Equals(button.Content, "Send to Codex"));
            Pump(Task.Delay(50));
            Assert.True(send.IsEnabled);

            var suspended = overlay.ToggleRecordingAsync();
            overlay.OnSystemSuspend();
            Pump(suspended);
            Assert.False(send.IsEnabled);
            Pump(overlay.OnSystemResumeAsync());
            Assert.True(send.IsEnabled);
            Assert.Equal("Edited transcript", transcript.Text);
            overlay.RaiseEvent(new KeyEventArgs { Key = Key.Escape, RoutedEvent = InputElement.KeyDownEvent });
            Assert.False(overlay.IsVisible);
            var states = new List<AgentState>();
            overlay.AgentStateChanged += state => states.Add(state);
            var preview = overlay.ToggleRecordingAsync(VoiceShortcutMode.Preview);
            Assert.Equal(AgentState.Recording, overlay.CurrentAgentState);
            Pump(overlay.ToggleRecordingAsync(VoiceShortcutMode.Preview));
            Pump(preview);
            Assert.True(overlay.HasDraftPreview);
            Assert.Contains(AgentState.Transcribing, states);
            Assert.Equal(AgentState.Ready, overlay.CurrentAgentState);
            Assert.False(overlay.IsVisible);

            // Session dictation records until stopped and returns the transcript without touching the main window draft.
            using (var stopDictation = new CancellationTokenSource())
            {
                var dictation = overlay.DictateAsync(stopDictation.Token, CancellationToken.None, new Progress<double>());
                Assert.NotEqual(AgentState.Ready, overlay.CurrentAgentState);
                var busy = overlay.DictateAsync(CancellationToken.None, CancellationToken.None, new Progress<double>());
                Assert.True(busy.IsFaulted);
                Assert.IsType<IOException>(busy.Exception!.InnerException);
                stopDictation.Cancel();
                Pump(dictation);
                Assert.Equal("Test transcript", dictation.Result);
                Assert.Equal(AgentState.Ready, overlay.CurrentAgentState);
            }
            using (var cancelDictation = new CancellationTokenSource())
            {
                var dictation = overlay.DictateAsync(CancellationToken.None, cancelDictation.Token, new Progress<double>());
                cancelDictation.Cancel();
                Assert.ThrowsAny<OperationCanceledException>(() => Pump(dictation));
                Assert.Equal(AgentState.Ready, overlay.CurrentAgentState);
            }

            overlay.OnSystemSuspend();
            overlay.Close();
        }
        finally
        {
            File.Delete(modelPath);
            File.Delete(Path.Combine(folder.FullName, "history.db"));
            File.Delete(Path.Combine(folder.FullName, "history.lock"));
            folder.Delete();
        }
    }

    private static void VerifyOverlayNavigation()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-navigation-");
        var model = Path.Combine(folder.FullName, "model");
        File.WriteAllBytes(model, []);
        File.WriteAllText(Path.Combine(folder.FullName, "welcome-seen"), "test");
        try
        {
            using var history = new RequestHistory(folder.FullName);
            var overlay = new VoiceOverlay(new TestRecorder(), new TestTranscriber(), new WhisperModel(model),
                new CodexSession(folder.FullName), history, "Test shortcut", settingsDirectory: folder.FullName);
            try
            {
                overlay.Show();
                var nav = overlay.GetLogicalDescendants().OfType<ScrollViewer>().Single(item => item.Name == "SecondaryNavigation");
                var toggle = overlay.GetLogicalDescendants().OfType<ToggleButton>()
                    .Single(item => AutomationProperties.GetName(item) == "Modes & tools");
                var discussions = WaitForButton(overlay, "Discussions");
                var settings = WaitForButton(overlay, "Settings");
                Assert.True(settings.IsEffectivelyVisible);
                Assert.DoesNotContain(nav, settings.GetLogicalAncestors());
                var settingsOpens = 0;
                overlay.SettingsRequested += _ => settingsOpens++;
                settings.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.Equal(1, settingsOpens);
                Assert.True(discussions.IsEffectivelyVisible);
                Assert.DoesNotContain(nav, discussions.GetLogicalAncestors());
                Assert.False(nav.IsEffectivelyVisible);
                var expected = new[] { "Codex", "Quick questions", "Deep questions", "Claude Code", "History",
                    "Audio to text", "Text to audio", "Activity", "Error log", "Terminal", "Get started", "ChatGPT", "Claude" };
                foreach (var name in expected) Assert.Contains(nav, WaitForButton(overlay, name).GetLogicalAncestors());
                toggle.IsChecked = true;
                Assert.True(nav.IsEffectivelyVisible);
                Assert.True(discussions.IsEffectivelyVisible);
                Assert.True(settings.IsEffectivelyVisible);
                toggle.IsChecked = false;
                Assert.False(nav.IsEffectivelyVisible);
                discussions.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                PumpUntil(() => overlay.GetLogicalDescendants().OfType<DiscussionWindow>().Any(view => view.IsEffectivelyVisible));
                Assert.Single(overlay.GetLogicalDescendants().OfType<DiscussionWindow>(), view => view.IsEffectivelyVisible);
            }
            finally { overlay.Close(); }
        }
        finally { DeleteClosedWorkspace(folder); }
    }

    private static void VerifyVoiceRecipient()
    {
        var tmp = Directory.CreateTempSubdirectory();
        var window = new Window { Width = 960, Height = 640 };
        try
        {
            var store = new DiscussionStore(tmp.FullName);
            var first = store.Create(null);
            first.Title = "Original room";
            var second = store.Create(null);
            second.Title = "Second room";
            first.Updated = second.Updated.AddSeconds(1);
            store.Save(first);
            store.Save(second);
            var voice = new TaskCompletionSource<string?>();
            var sent = 0;
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => { sent++; return Task.FromResult<string?>("ok"); },
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null, (_, _, _) => voice.Task);
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == first.Id);
            var mic = view.GetLogicalDescendants().OfType<Button>().Single(button => AutomationProperties.GetName(button) == "Dictate a message");
            view.GetLogicalDescendants().OfType<Avalonia.Controls.Primitives.ToggleButton>().Single(button => Equals(button.Content, "Voice mode")).IsChecked = true;
            mic.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            WaitForButton(view, second.Title).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => view.CurrentRoom?.Id == second.Id);
            voice.SetResult("original voice note");
            Pump(Task.Delay(20));
            Assert.Equal(0, sent);
            WaitForButton(view, first.Title).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => view.CurrentRoom?.Id == first.Id);
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBox>(), box => box.Text == "original voice note");
        }
        finally { window.Close(); tmp.Delete(true); }
    }

    private static void VerifyUpdateDialog()
    {
        CancellationToken downloadToken = default;
        var dialog = new UpdateWindow(_ => Task.FromResult<AvailableUpdate?>(new(new Version(99, 0), "", "", "")),
            async (_, progress, token) =>
            {
                downloadToken = token;
                progress("Downloading · 42%", 0.42);
                await Task.Delay(Timeout.InfiniteTimeSpan, token);
            });
        try
        {
            dialog.Show();
            Button Action(string label) => dialog.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, label));
            PumpUntil(() => Action("Update").IsEnabled);
            Action("Update").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal(0.42, dialog.GetLogicalDescendants().OfType<ProgressBar>().Single().Value);
            Assert.False(Action("Update").IsEnabled);
            Action("Cancel").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.True(downloadToken.IsCancellationRequested);
        }
        finally { if (dialog.IsVisible) dialog.Close(); }
    }

    private static void VerifyDictationDraft()
    {
        var sent = false;
        var preview = new TranscriptPreview(() => sent = true);
        try
        {
            preview.ShowDictationDraft("A draft for the open chat");
            Assert.True(preview.HasDraft);
            Assert.Null(preview.TakeDraft());
            Assert.False(sent);
        }
        finally
        {
            preview.Close();
        }
    }

    private static void VerifyCommandMode()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-commands-");
        var window = new Window { Width = 900, Height = 650 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var chat = new ClaudeChat(Guid.NewGuid(), folder.FullName, "Review project");
            var calls = new List<string>();
            var sent = new List<string>();
            var firstProfile = Path.Combine(folder.FullName, "profile-one");
            var secondProfile = Path.Combine(folder.FullName, "profile-two");
            var activeProfile = firstProfile + Path.DirectorySeparatorChar;
            var consoles = new List<TerminalContext>();
            var reply = new TaskCompletionSource<(int, string)>();
            var legacy = store.Create(null);
            legacy.Messages.Add(new(DiscussionMember.Claude, DiscussionMember.Boss, "Legacy MCP status",
                DateTimeOffset.Now, Workspace: folder.FullName, Command: "/mcp"));
            store.Save(legacy);
            var view = new DiscussionWindow(store, (_, text, _, _, _, _) => { sent.Add(text); return Task.FromResult<string?>("OK"); },
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([chat]), () => null,
                (_, _, _) => Task.FromResult<string?>(null), openTerminal: (kind, context) =>
                {
                    Assert.Equal(TerminalKind.Claude, kind);
                    consoles.Add(context);
                });
            view.CurrentClaudeProfile = () => activeProfile;
            view.RunClaudeCommand = (args, context, ct) =>
            {
                Assert.Equal(new TerminalContext(folder.FullName, firstProfile), context);
                calls.Add(string.Join(" ", args));
                return reply.Task;
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.IsEnabled);
            Assert.True(view.IsEnabled);
            var controls = view.GetLogicalDescendants().ToArray();
            var mode = controls.OfType<Avalonia.Controls.Primitives.ToggleButton>()
                .Single(b => AutomationProperties.GetName(b) == "Claude command mode");
            var line = controls.OfType<TextBox>().Single(b => b.PlaceholderText == "Type / for Claude CLI commands");
            var editor = controls.OfType<TextBox>().Single(b => b.PlaceholderText?.StartsWith("Message Codex") == true);
            var run = controls.OfType<Button>().Single(b => Equals(b.Content, "Run command"));
            var list = controls.OfType<ListBox>().Single(b => AutomationProperties.GetName(b) == "Claude command suggestions");
            var send = controls.OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Send");
            var voice = controls.OfType<Avalonia.Controls.Primitives.ToggleButton>()
                .Single(b => Equals(b.Content, "Voice mode"));
            var switches = Assert.IsType<StackPanel>(mode.Parent);
            var codexMode = controls.OfType<Avalonia.Controls.Primitives.ToggleButton>().Single(b => Equals(b.Content, "Codex CLI"));
            var chatMode = controls.OfType<Avalonia.Controls.Primitives.ToggleButton>().Single(b => Equals(b.Content, "Chat"));
            Assert.Equal("Claude CLI", mode.Content);
            Assert.Equal<Control>([chatMode, codexMode, mode], switches.Children);
            Assert.True(mode.IsEffectivelyVisible);
            Assert.True(voice.IsEffectivelyVisible);
            var attach = controls.OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Attach files");
            var templates = controls.OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Templates");
            var mic = controls.OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Dictate a message");
            Assert.All(new[] { attach, templates, mic, send }, button =>
            {
                Assert.True(button.IsEffectivelyVisible);
                Assert.IsType<TextBlock>(button.Content);
                Assert.Equal(34, button.Width);
                Assert.NotNull(ToolTip.GetTip(button));
            });
            Assert.DoesNotContain(controls.OfType<ComboBox>(), box => AutomationProperties.GetName(box) == "Recognition");

            editor.Text = "/version";
            mode.IsChecked = true;
            Assert.True(mode.IsEffectivelyVisible);
            Assert.False(voice.IsEffectivelyVisible);
            Assert.False(attach.IsEffectivelyVisible);
            Assert.False(mic.IsEffectivelyVisible);
            Assert.True(line.IsEffectivelyVisible);
            Assert.False(editor.IsEffectivelyVisible);
            var console = controls.OfType<Button>().Single(b => Equals(b.Content, "Claude console"));
            Assert.True(console.IsEffectivelyVisible);
            console.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal([new TerminalContext(AppContext.BaseDirectory, firstProfile)], consoles);
            void AssertNeedsFreshMcp() => Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(),
                block => block.Text == ClaudeCommands.RefreshMcp);
            var legacyManage = view.GetLogicalDescendants().OfType<Button>().Single(b => Equals(b.Content, "Manage MCP in console"));
            legacyManage.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            AssertNeedsFreshMcp();
            Assert.Single(consoles);
            Assert.Empty(sent);
            line.Text = "/res";
            PumpUntil(() => list.Items.OfType<CommandChoice>().SingleOrDefault()?.Command == "/resume");
            void Run(string command)
            {
                line.Text = command;
                run.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                PumpUntil(() => !view.IsRunning);
                Pump(view.PendingSaves);
            }
            void Press(Key key) => line.RaiseEvent(new KeyEventArgs { Key = key, RoutedEvent = InputElement.KeyDownEvent });
            void ReleaseEnter() => window.RaiseEvent(new KeyEventArgs { Key = Key.Enter, RoutedEvent = InputElement.KeyUpEvent });
            void Enter() { Press(Key.Enter); ReleaseEnter(); }
            Press(Key.Down);
            Assert.Equal(0, list.SelectedIndex);
            Press(Key.Enter);
            Assert.Equal("/resume", line.Text);
            Assert.Equal(line.Text.Length, line.CaretIndex);
            Assert.Single(store.ReadRoom(view.CurrentRoom!.Id).Messages);

            Press(Key.Enter);
            Assert.Single(store.ReadRoom(view.CurrentRoom!.Id).Messages);
            ReleaseEnter();
            Enter();
            PumpUntil(() => !view.IsRunning);
            Pump(view.PendingSaves);
            Assert.Contains(list.Items.OfType<CommandChoice>(), item => item.Description == chat.Title);
            Run($"/resume {chat.Id}");
            Run("/effort");
            Assert.Equal("/effort ", line.Text);
            Press(Key.Down);
            Press(Key.Down);
            Press(Key.Down);
            Press(Key.Up);
            Assert.Equal("/effort low", Assert.IsType<CommandChoice>(list.SelectedItem).Command);
            Press(Key.Enter);
            Assert.Equal("/effort low", line.Text);
            Press(Key.Enter);
            Assert.Null(view.CurrentRoom!.ClaudeEffort);
            ReleaseEnter();
            Enter();
            PumpUntil(() => !view.IsRunning);
            Pump(view.PendingSaves);
            Assert.False(list.IsEffectivelyVisible);
            Assert.Empty(list.Items);
            Assert.Equal("", line.Text);
            line.Text = "/";
            PumpUntil(() => list.IsEffectivelyVisible);
            Assert.True(list.IsEffectivelyVisible);
            Run("/model sonnet");
            Assert.False(list.IsEffectivelyVisible);

            line.Text = "/mc";
            PumpUntil(() => list.Items.Count == 1 && list.Items.OfType<CommandChoice>().First().Command == "/mcp");
            Press(Key.Enter);
            Assert.Equal("/mcp", line.Text);
            Press(Key.Enter);
            Assert.Empty(calls);
            ReleaseEnter();
            Enter();
            Assert.True(view.IsRunning);
            activeProfile = secondProfile;
            reply.SetResult((0, "sample: server --config private-value - ✓ Connected"));
            PumpUntil(() => !view.IsRunning);
            Pump(view.PendingSaves);
            Run("/mcp ; echo unsafe");
            Run("/unknown");
            var saved = Assert.Single(store.Load());
            Assert.Equal(chat, saved.Claude);
            Assert.Equal("low", saved.ClaudeEffort);
            Assert.Equal("sonnet", saved.ClaudeModel);
            var arguments = new List<string>();
            ClaudeCommands.AddTurnOptions(arguments, saved.ClaudeEffort, saved.ClaudeModel);
            Assert.Equal(["--effort", "low", "--model", "sonnet"], arguments);
            Assert.Equal(["mcp list"], calls);
            Assert.Equal(7, saved.Messages.Count);
            Assert.All(saved.Messages, msg => { Assert.NotNull(msg.Command); Assert.Equal(DiscussionMember.Boss, msg.To); });
            Assert.Equal("sample · ✓ Connected", saved.Messages[^1].Text);
            Assert.Equal(folder.FullName, saved.Messages[^1].Workspace);
            Assert.Equal(firstProfile, saved.Messages[^1].McpProfile);
            Assert.Null(saved.Messages[0].McpProfile);
            var manage = view.GetLogicalDescendants().OfType<Button>().Last(b => Equals(b.Content, "Manage MCP in console"));
            manage.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            AssertNeedsFreshMcp();
            Assert.Single(consoles);
            activeProfile = firstProfile;
            view.CurrentRoom!.Claude = new ClaudeChat(Guid.NewGuid(), Path.Combine(folder.FullName, "other"), "Other project");
            manage.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal([new TerminalContext(AppContext.BaseDirectory, firstProfile), new TerminalContext(folder.FullName, firstProfile)], consoles);
            Assert.Equal(["mcp list"], calls);
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Empty(sent);
            mode.IsChecked = false;
            Assert.True(voice.IsEnabled);
            Assert.False(line.IsEffectivelyVisible);
            Assert.True(editor.IsEffectivelyVisible);
            Assert.Equal("/version", editor.Text);
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => sent.Count == 1 && !view.IsRunning);
            Assert.Contains("/version", sent[0]);
            Pump(view.PendingSaves);
        }
        finally { window.Close(); folder.Delete(recursive: true); }
    }

    private static void VerifyCodexCommandMode()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-codex-commands-");
        var window = new Window { Width = 900, Height = 650 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var workspace = Directory.CreateDirectory(Path.Combine(folder.FullName, "project")).FullName;
            var firstProfile = Path.Combine(folder.FullName, "first");
            var secondProfile = Path.Combine(folder.FullName, "second");
            var profile = firstProfile;
            var claudeProfile = Path.Combine(folder.FullName, "claude");
            var calls = new List<(string[] Args, TerminalContext Context)>();
            var consoles = new List<(TerminalKind Kind, TerminalContext Context)>();
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new InvalidOperationException("Command submitted as a chat message."),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null,
                openTerminal: (kind, context) => consoles.Add((kind, context)));
            view.CurrentAgentProfile = (_, agent) => agent == DiscussionMember.Codex ? profile : claudeProfile;
            view.CurrentClaudeProfile = () => claudeProfile;
            view.RunClaudeCommand = (_, _, _) => throw new InvalidOperationException("Codex command routed to Claude.");
            var verifiedRoutes = new List<bool>();
            view.VerifyLocalCodexMcp = (current, _) =>
            {
                Assert.False(current.CodexDesktop);
                verifiedRoutes.Add(current.UsesRevqora);
                return Task.FromResult(current.UsesRevqora);
            };
            view.RunCodexCommand = (args, context, _) =>
            {
                calls.Add((args, context));
                return Task.FromResult((0, """[{"name":"test","enabled":true,"transport":{"args":["private-value"]}},{"name":"other","enabled":false}]"""));
            };

            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.IsEnabled);
            var controls = view.GetLogicalDescendants().ToArray();
            var codex = controls.OfType<Avalonia.Controls.Primitives.ToggleButton>().Single(b => Equals(b.Content, "Codex CLI"));
            var claude = controls.OfType<Avalonia.Controls.Primitives.ToggleButton>().Single(b => Equals(b.Content, "Claude CLI"));
            var editor = controls.OfType<TextBox>().Single(b => b.PlaceholderText?.StartsWith("Message Codex") == true);
            var line = controls.OfType<TextBox>().Single(b => b.PlaceholderText == "Type / for Claude CLI commands");
            var list = controls.OfType<ListBox>().Single(b => AutomationProperties.GetName(b) == "Claude command suggestions");
            var run = controls.OfType<Button>().Single(b => Equals(b.Content, "Run command"));

            editor.Text = "Keep this draft";
            codex.IsChecked = true;
            var room = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            room.CodexDesktop = true;
            room.CodexWorkspace = workspace;
            Assert.True(codex.IsChecked == true && claude.IsChecked != true);
            Assert.True(line.IsEffectivelyVisible);
            Assert.False(editor.IsEffectivelyVisible);
            Assert.Equal("Type / for Codex CLI commands", line.PlaceholderText);
            line.Text = "/";
            PumpUntil(() => list.Items.Count > 0);
            Assert.Equal(CodexCommands.Menu.Select(item => item.Command), list.Items.OfType<CommandChoice>().Select(item => item.Command));
            line.Text = "/mcp unexpected argument";
            run.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Empty(calls);
            line.Text = "/mc";
            void Press(Key key) => line.RaiseEvent(new KeyEventArgs { Key = key, RoutedEvent = InputElement.KeyDownEvent });
            void ReleaseEnter() => window.RaiseEvent(new KeyEventArgs { Key = Key.Enter, RoutedEvent = InputElement.KeyUpEvent });
            Press(Key.Down);
            Press(Key.Enter);
            Assert.Equal("/mcp", line.Text);
            Press(Key.Enter);
            Assert.Empty(calls);
            ReleaseEnter();
            Press(Key.Enter);
            ReleaseEnter();
            PumpUntil(() => !view.IsRunning);
            Pump(view.PendingSaves);
            Assert.False(list.IsEffectivelyVisible);
            Assert.Empty(list.Items);
            Assert.Equal("", line.Text);
            line.Text = "/";
            PumpUntil(() => list.IsEffectivelyVisible);
            Assert.True(list.IsEffectivelyVisible);
            var invocation = Assert.Single(calls);
            Assert.Equal(["mcp", "list", "--json"], invocation.Args);
            Assert.Equal(new TerminalContext(workspace, "", firstProfile, true), invocation.Context);

            var saved = store.ReadRoom(room.Id);
            var outcome = Assert.Single(saved.Messages);
            Assert.Equal(DiscussionMember.Codex, outcome.Sender);
            Assert.Equal(DiscussionMember.Boss, outcome.To);
            Assert.Equal("test · Enabled\nother · Disabled", outcome.Text);
            Assert.Equal(firstProfile, outcome.McpProfile);
            Assert.Contains("Codex CLI → You · /mcp · Profile configuration", DiscussionWindow.ToMarkdown(saved));
            Assert.Empty(verifiedRoutes);
            var console = controls.OfType<Button>().Single(b => Equals(b.Content, "Codex console"));
            console.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal((TerminalKind.Codex, new TerminalContext(workspace, claudeProfile, firstProfile, true)), Assert.Single(consoles));

            var manage = view.GetLogicalDescendants().OfType<Button>().Single(b => Equals(b.Content, "Manage MCP in console"));
            profile = secondProfile;
            manage.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Single(consoles);
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text == CodexCommands.RefreshMcp);
            profile = firstProfile;
            room.CodexWorkspace = folder.FullName;
            manage.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal(consoles[0], consoles[1]);

            room.CodexDesktop = false;
            void RunLocalMcp()
            {
                line.Text = "/mcp";
                run.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                PumpUntil(() => !view.IsRunning);
                Pump(view.PendingSaves);
                Assert.Null(room.Messages[^1].McpProfile);
            }
            var verifyLocalMcp = view.VerifyLocalCodexMcp;
            const string protocolError = "Invalid JSON from Codex App Server.";
            var brokenReply = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            view.VerifyLocalCodexMcp = (_, _) => brokenReply.Task;
            line.Text = "/mcp";
            run.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.True(view.IsRunning);
            brokenReply.SetException(new InvalidDataException(protocolError));
            PumpUntil(() => !view.IsRunning);
            Pump(view.PendingSaves);
            var failure = store.ReadRoom(room.Id).Messages[^1];
            Assert.Equal(DiscussionMember.Codex, failure.Sender);
            Assert.Equal(DiscussionMember.Boss, failure.To);
            Assert.Equal("/mcp", failure.Command);
            Assert.Equal(protocolError, failure.Text);
            Assert.Null(failure.McpProfile);
            Assert.True(run.IsEnabled);
            Assert.True(line.IsEnabled);

            view.VerifyLocalCodexMcp = verifyLocalMcp;
            RunLocalMcp();
            Assert.Equal("No MCP servers available in this Trayvora session.", room.Messages[^1].Text);
            room.CodexChatId = CodexSession.PreviousRevqoraChatId;
            RunLocalMcp();
            Assert.StartsWith("revqora · Allowed in this Trayvora session (read-only).", room.Messages[^1].Text);
            Assert.Equal([false, true], verifiedRoutes);
            Assert.Single(calls);

            claude.IsChecked = true;
            Assert.True(claude.IsChecked == true && codex.IsChecked != true);
            Assert.Equal("Type / for Claude CLI commands", line.PlaceholderText);
            claude.IsChecked = false;
            Assert.True(editor.IsEffectivelyVisible);
            Assert.Equal("Keep this draft", editor.Text);
        }
        finally { window.Close(); folder.Delete(recursive: true); }
    }

    private static void VerifyTerminalReplacement()
    {
        if (!OperatingSystem.IsWindows()) return;
        var directory = Directory.CreateTempSubdirectory("trayvora-console-");
        try
        {
            var first = new TerminalContext(Directory.CreateDirectory(Path.Combine(directory.FullName, "one")).FullName, "profile");
            var second = new TerminalContext(Directory.CreateDirectory(Path.Combine(directory.FullName, "two")).FullName, "profile");
            var starts = new List<TerminalContext>();
            var currentProfile = first.Profile;
            var failLaunch = false;
            // Use a hidden process with a fixed lifetime to exercise replacement without an agent session.
            var terminal = new TerminalPanel((_, context) =>
            {
                if (context.Profile != currentProfile) throw new IOException(ClaudeCommands.RefreshMcp);
                starts.Add(context);
                var shell = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System), "WindowsPowerShell", "v1.0", "powershell.exe");
                var executable = failLaunch ? Path.Combine(context.Workspace, "missing-terminal.exe") : shell;
                var start = new System.Diagnostics.ProcessStartInfo(executable) { WorkingDirectory = context.Workspace, CreateNoWindow = true };
                foreach (var arg in new[] { "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 30" }) start.ArgumentList.Add(arg);
                return start;
            });
            try
            {
                terminal.Start(TerminalKind.Claude, first);
                Assert.True(terminal.Running);
                var buttons = terminal.GetLogicalDescendants().OfType<Button>().ToArray();
                var keep = buttons.Single(b => Equals(b.Content, "Keep current console"));
                var replace = buttons.Single(b => Equals(b.Content, "Replace console"));
                terminal.Start(TerminalKind.Claude, second);
                Assert.True(keep.IsEffectivelyVisible);
                Assert.True(terminal.Running);
                Assert.Equal([first], starts);
                keep.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.False(keep.IsEffectivelyVisible);
                Assert.True(terminal.Running);
                Assert.Equal([first], starts);
                terminal.Start(TerminalKind.Claude, second);
                currentProfile = "changed";
                replace.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.True(terminal.Running);
                Assert.Equal([first], starts);

                currentProfile = second.Profile;
                failLaunch = true;
                replace.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.True(terminal.Running);
                Assert.True(replace.IsEffectivelyVisible);
                Assert.Contains(terminal.GetLogicalDescendants().OfType<TextBlock>(), text =>
                    text.Text?.StartsWith("Could not start the terminal:", StringComparison.Ordinal) == true);
                Assert.Equal([first, second], starts);

                // Returning to the original context reuses the live process after the failed launch.
                terminal.Start(TerminalKind.Claude, first);
                Assert.False(replace.IsEffectivelyVisible);
                Assert.Equal([first, second], starts);
                failLaunch = false;
                terminal.Start(TerminalKind.Claude, second);
                replace.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.False(replace.IsEffectivelyVisible);
                Assert.True(terminal.Running);
                Assert.Equal([first, second, second], starts);
            }
            finally { terminal.Stop(); }
        }
        finally { DeleteClosedWorkspace(directory); }
    }

    private static void VerifyClaudeFollowUpTimeout(string scenario)
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-claude-follow-up-");
        var window = new Window { Width = 1000, Height = 700 };
        DiscussionWindow? view = null;
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var claude = new ClaudeChat(Guid.NewGuid(), folder.FullName, "Claude fixture");
            var room = store.Create(claude);
            var timerStarted = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var idleElapsed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var executable = Path.ChangeExtension(typeof(AppServerFixture.Program).Assembly.Location, ".exe");
            var profile = Path.Combine(folder.FullName, "profile");
            var calls = new List<DiscussionMember>();
            view = new DiscussionWindow(store, async (agent, _, _, stream, _, token) =>
            {
                calls.Add(agent);
                if (agent == DiscussionMember.Codex) return "Unexpected relay";
                return await ClaudeChats.SendAsync(executable, profile, claude, scenario, token, stream,
                    confirm: (_, _, _) => throw new InvalidOperationException("Unexpected tool prompt"),
                    waitForUpdateIdle: ct =>
                    {
                        timerStarted.TrySetResult();
                        return idleElapsed.Task.WaitAsync(ct);
                    });
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => claude)
            {
                SupportsLiveInput = true,
                CurrentAgentProfile = (_, _) => profile,
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            var active = Assert.IsType<DiscussionRoom>(view.CurrentRoom);
            Assert.Equal(room.Id, active.Id);
            ClickDecisionButton(view, "Claude");
            WaitForButton(view, "Pass the reply on to Codex").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            var editor = Assert.Single(view.GetLogicalDescendants().OfType<TextBox>(), box => box.AcceptsReturn && box.IsEffectivelyVisible);
            editor.Text = "Review this";
            WaitForButton(view, "Send").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => calls.Count == 1);
            Assert.Equal(DiscussionMember.Claude, Assert.Single(calls));
            Assert.Equal(DiscussionMember.Codex, Assert.Single(active.Messages).RelayTo);

            // Explicit addressing keeps this update in Claude's active turn while Relay remains selected.
            editor.Text = "Claude: Keep the public API";
            editor.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Enter });
            Pump(timerStarted.Task);
            PumpUntil(() => active.Messages.Any(m => m.TaskUpdate && m.UnconfirmedFor == DeliveryRecipients.None));
            var update = Assert.Single(active.Messages, message => message.TaskUpdate);
            Assert.Equal(DeliveryRecipients.None, update.UnconfirmedFor);

            if (scenario == "timeout-relay")
            {
                bool HasLiveFollowUp() => view.GetLogicalDescendants().OfType<SelectableTextBlock>()
                    .Any(block => block.Text == "Follow-up started.");
                PumpUntil(HasLiveFollowUp);
                Assert.True(HasLiveFollowUp());
            }

            idleElapsed.SetResult();
            PumpUntil(() => !view.IsRunning);
            Assert.False(view.IsRunning);
            Pump(view.PendingSaves);

            Assert.Equal(DiscussionMember.Claude, Assert.Single(calls));
            var saved = store.ReadRoom(room.Id);
            Assert.DoesNotContain(saved.Messages, message => message.Decision is not null || message.To == DiscussionMember.Codex);
            var partial = Assert.Single(saved.Messages, message => message.Sender == DiscussionMember.Claude && message.Interrupted);
            Assert.Equal(DiscussionMember.Boss, partial.To);
            Assert.Equal(scenario == "timeout-relay" ? "Codex: Original answer.\n\nFollow-up started." :
                "Boss: Decision needed: Which check?\nOption: Run unit tests\nOption: Run integration tests", partial.Text);
            var warning = Assert.Single(saved.Messages, message => message.Sender == DiscussionMember.Claude && message.Failed);
            Assert.Equal("Claude did not report a result for the remaining task updates.", warning.Text);
            Assert.Contains(view.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == warning.Text);
        }
        finally
        {
            if (view is not null) { Pump(view.StopAndSaveAsync()); view.DisposeWorkbench(); }
            window.Close();
            DeleteClosedWorkspace(folder);
        }
    }

    private static void VerifySessions()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-sessions-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var sent = new List<(DiscussionMember Agent, string Text)>();
            var claudeFails = false;
            var view = new DiscussionWindow(store, (agent, text, _, _, _, _) =>
                {
                    sent.Add((agent, text));
                    if (claudeFails && agent == DiscussionMember.Claude) throw new IOException("Claude Code was not found.");
                    return Task.FromResult<string?>(claudeFails ? "Claude: hello from Codex" : "Noted.");
                },
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]),
                () => new ClaudeChat(Guid.NewGuid(), folder.FullName, "Test Claude chat"));
            view.Initialize();
            // Read the saved files only after the window has finished writing them.
            IReadOnlyList<DiscussionRoom> Stored() { Pump(view.PendingSaves); return store.Load(); }
            window.Content = view;
            window.Show();
            Pump(Task.Delay(100));

            var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(box => box.PlaceholderText?.StartsWith("Message Codex", StringComparison.Ordinal) == true);
            var send = view.GetLogicalDescendants().OfType<Button>().Single(button => AutomationProperties.GetName(button) == "Send");
            var replies = 0;
            foreach (var message in new[] { "First question", "Second question" })
            {
                editor.Text = message;
                send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                // Wait for the reply itself: a fixed delay was too short on slower CI machines.
                replies++;
                PumpUntil(() => Stored().SingleOrDefault()?.Messages.Count >= replies * 2);
            }

            var room = Assert.Single(Stored());
            Assert.Equal("First question", room.Title);
            Assert.Equal(["First question", "Noted.", "Second question", "Noted."], room.Messages.Select(message => message.Text));
            Assert.Equal(2, sent.Count);
            Assert.All(sent, item => Assert.Equal(DiscussionMember.Codex, item.Agent));
            Assert.Contains("Second question", sent[1].Text);
            Assert.DoesNotContain("Noted.", sent[1].Text);

            // A second session, then switch back through the session list.
            view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "+  New discussion"))
                .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            editor.Text = "Other topic";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => Stored().Any(item => item.Title == "Other topic" && item.Messages.Count >= 2));
            Assert.Equal(2, Stored().Count);
            WaitForButton(view, "First question").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => view.GetLogicalDescendants().OfType<SelectableTextBlock>().Any(block => block.Text == "Second question"));
            Assert.Contains(view.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == "Second question");
            Assert.DoesNotContain(view.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == "Other topic");

            // Both agents get the user's message. An address in the resulting text does not create a third request.
            claudeFails = true;
            sent.Clear();
            view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "Both"))
                .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            editor.Text = "Say hello to Claude";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => Stored().Single(item => item.Title == "First question").Messages.Count >= 7);
            Pump(Task.Delay(50));
            Assert.Equal([DiscussionMember.Codex, DiscussionMember.Claude], sent.Take(2).Select(item => item.Agent).Order());
            Assert.Equal(2, sent.Count);
            var saved = Stored().Single(item => item.Title == "First question").Messages.TakeLast(3).ToArray();
            Assert.Equal("Say hello to Claude", saved[0].Text);
            var reply = Assert.Single(saved[1..], message => message.Sender == DiscussionMember.Codex);
            Assert.Equal(((DiscussionMember?)DiscussionMember.Boss, "hello from Codex"), (reply.To, reply.Text));
            Assert.Single(saved[1..], message => message.Failed && message.Sender == DiscussionMember.Claude);
            Assert.Contains(view.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == "Claude Code was not found.");

            // Relay toggle on the Claude chip: Claude's plain reply is passed on to Codex automatically.
            claudeFails = false;
            sent.Clear();
            Button Named(string name) => view.GetLogicalDescendants().OfType<Button>().First(button => AutomationProperties.GetName(button) == name);
            Named("Pass the reply on to Codex").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            editor.Text = "Review this and tell Codex";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => sent.Count >= 2 && !view.IsRunning && view.PendingSaves.IsCompleted);
            Assert.Equal([DiscussionMember.Claude, DiscussionMember.Codex], sent.Select(item => item.Agent));
            Assert.Equal("Review this", sent[0].Text); // the relay phrase is removed, nothing is added
            Assert.StartsWith("Claude wrote:", sent[1].Text);
            var relayed = Stored().Single(item => item.Title == "First question").Messages;
            Assert.Equal(DiscussionMember.Codex, relayed[^2].To);
            Assert.Equal(DiscussionMember.Claude, relayed[^2].Sender);

            // Relay off again: Claude's reply stays with Boss.
            Named("Pass the reply on to Codex").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            sent.Clear();
            editor.Text = "Just answer me";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => sent.Count >= 1 && !view.IsRunning && view.PendingSaves.IsCompleted);
            Assert.Equal([DiscussionMember.Claude], sent.Select(item => item.Agent));
            Assert.Equal("Just answer me", sent[0].Text);

            // Key phrase at the end, toggle off: Claude gets the message without the phrase, its reply goes on to Codex.
            sent.Clear();
            editor.Text = "Проверь этот план, перешли Кодексу";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => sent.Count >= 2 && !view.IsRunning && view.PendingSaves.IsCompleted);
            Assert.Equal([DiscussionMember.Claude, DiscussionMember.Codex], sent.Select(item => item.Agent));
            Assert.Contains("Проверь этот план", sent[0].Text);
            Assert.DoesNotContain("перешли Кодексу", sent[0].Text);
            Assert.Equal("Проверь этот план", sent[0].Text);
            Assert.StartsWith("Claude wrote:", sent[1].Text);
            var phrased = Stored().Single(item => item.Title == "First question").Messages;
            var request = phrased.Last(message => message.Sender == DiscussionMember.Boss);
            Assert.Equal("Проверь этот план, перешли Кодексу", request.Text);
            Assert.Equal(DiscussionMember.Codex, request.RelayTo);
            Assert.Equal(DiscussionMember.Codex, phrased[^2].To); // Claude's reply addressed to Codex
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text == "⇄ then Codex");

            // Delete removes the message from the saved session only.
            var before = Stored().Single(item => item.Title == "First question").Messages.Count;
            // Hover the message so its toolbar is built, then press its own Delete.
            var row = HoverMessage(view, window, "First question");
            row.GetLogicalDescendants().OfType<Button>().Single(button => AutomationProperties.GetName(button) == "Delete from this session")
                .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Pump(Task.Delay(100));
            var after = Stored().Single(item => item.Title == "First question").Messages;
            Assert.Equal(before - 1, after.Count);
            Assert.DoesNotContain(after, message => message.Text == "First question");
        }
        finally
        {
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyDiscussWith()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-discuss-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var calls = new List<(DiscussionMember Agent, string Text)>();
            var script = new Dictionary<DiscussionMember, Queue<string>>
            {
                [DiscussionMember.Codex] = new(["Claude: I read Client. Plan A: add a Phone field. Is A enough?",
                                                 "Claude: Revised plan A+B with validation. Agree?",
                                                 "Boss: Final plan: add Phone with validation (agreed with Claude)."]),
                [DiscussionMember.Claude] = new(["Add validation (B).", "Agreed."]),
            };
            var endless = false;
            var rounds = 5;
            var view = new DiscussionWindow(store, (agent, text, _, _, _, _) =>
                {
                    calls.Add((agent, text));
                    if (endless) return Task.FromResult<string?>(agent == DiscussionMember.Codex ? "Claude: one more question?" : "Codex: and one more from me");
                    return Task.FromResult<string?>(script[agent].Dequeue());
                },
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]),
                () => new ClaudeChat(Guid.NewGuid(), folder.FullName, "Claude chat"), discussRounds: () => rounds);
            view.Initialize();
            window.Content = view;
            window.Show();
            Pump(Task.Delay(100));
            var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(box => box.PlaceholderText?.StartsWith("Message Codex", StringComparison.Ordinal) == true);
            var send = view.GetLogicalDescendants().OfType<Button>().Single(button => AutomationProperties.GetName(button) == "Send");

            editor.Text = "Найди класс Client, посмотри поля и обсуди с Клодом, как лучше решить задачу";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => calls.Count >= 5 && !view.IsRunning && view.PendingSaves.IsCompleted);

            Assert.Equal([DiscussionMember.Codex, DiscussionMember.Claude, DiscussionMember.Codex, DiscussionMember.Claude, DiscussionMember.Codex],
                calls.Select(call => call.Agent));
            Assert.Contains("You lead the discussion", calls[0].Text);
            Assert.Contains("at most 5 times", calls[0].Text);
            Assert.Contains("asks for your review", calls[1].Text);
            Assert.Contains("I read Client", calls[1].Text);
            Assert.Contains("decide yourself", calls[2].Text);
            Assert.Contains("4 more exchanges", calls[2].Text);
            var messages = store.Load().Single().Messages;
            Assert.Equal(DiscussionMember.Claude, messages[0].DiscussWith);
            Assert.Equal([DiscussionMember.Claude, DiscussionMember.Codex, DiscussionMember.Claude, DiscussionMember.Codex, DiscussionMember.Boss],
                messages.Skip(1).Select(message => message.To!.Value));
            Assert.True(messages[^1].Final);
            Assert.Equal("Final plan: add Phone with validation (agreed with Claude).", messages[^1].Text);
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text == "✓ final answer");
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text == "⇆ discuss with Claude");

            // Agents that never agree stop after five exchanges; the lead's last turn goes to Boss.
            endless = true;
            calls.Clear();
            editor.Text = "Обсуди с Клодом решение";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => calls.Count >= 11 && !view.IsRunning && view.PendingSaves.IsCompleted);
            Assert.Equal(11, calls.Count); // lead + 5 × (partner + lead)
            Assert.Equal(5, calls.Count(call => call.Agent == DiscussionMember.Claude));
            Assert.Contains("That was the last exchange", calls[^1].Text);
            var last = store.Load().Single().Messages[^1];
            Assert.Equal(DiscussionMember.Codex, last.Sender);
            Assert.Equal(DiscussionMember.Boss, last.To);
            Assert.True(last.Final);

            // The number of rounds comes from Settings and applies to the next discussion.
            rounds = 2;
            calls.Clear();
            var discuss = view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "Discuss together"));
            discuss.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.True(view.CurrentRoom?.Draft?.Discuss);
            discuss.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.False(view.CurrentRoom?.Draft?.Discuss);
            discuss.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            editor.Text = "Review the final design";
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => calls.Count >= 5 && !view.IsRunning && view.PendingSaves.IsCompleted);
            Assert.Equal(5, calls.Count); // lead + 2 × (partner + lead)
            Assert.Contains("at most 2 times", calls[0].Text);
            Assert.Contains("That was the last exchange", calls[^1].Text);
            Assert.Equal(DiscussionMember.Claude, store.Load().Single().Messages.Last(message => message.Sender == DiscussionMember.Boss).DiscussWith);
        }
        finally
        {
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    /// <summary>"Both" reaches the agents at the same time, replies show while written, and Pause keeps the partial text.</summary>
    private static void VerifyStreamingSession()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-stream-");
        var window = new Window { Width = 1480, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var started = new List<DiscussionMember>();
            var replies = new Dictionary<DiscussionMember, TaskCompletionSource<string?>>();
            var streams = new Dictionary<DiscussionMember, ReplyStream>();
            var view = new DiscussionWindow(store, async (agent, _, _, stream, _, ct) =>
                {
                    started.Add(agent);
                    streams[agent] = stream;
                    var reply = replies[agent] = new TaskCompletionSource<string?>();
                    using (ct.Register(() => reply.TrySetCanceled(ct))) return await reply.Task;
                },
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]),
                () => new ClaudeChat(Guid.NewGuid(), folder.FullName, "Claude chat"));
            view.Initialize();
            window.Content = view;
            window.Show();
            Pump(Task.Delay(100));
            var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(box => box.PlaceholderText?.StartsWith("Message Codex", StringComparison.Ordinal) == true);
            Button Named(string name) => view.GetLogicalDescendants().OfType<Button>().First(button => AutomationProperties.GetName(button) == name);
            view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "Both")).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));

            editor.Text = "Compare the plans";
            Named("Send").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => started.Count == 2);
            Assert.Equal([DiscussionMember.Codex, DiscussionMember.Claude], started.Order());

            // Text written so far appears before the agent finishes.
            streams[DiscussionMember.Claude].RecordStep("Read · Sample.cs");
            var publicSummary = "Reading first, then checking the tests." + new string('x', 1800) + " End of visible summary.";
            streams[DiscussionMember.Claude].Observe(new("thinking:fixture", publicSummary, IsReasoningSummary: true));
            streams[DiscussionMember.Claude].Observe(new("tool:test", "Bash", "failed", Command: "dotnet test", Failure: "Fixture command failed."));
            streams[DiscussionMember.Claude].Observe(new("tool:later", "Read · Later.cs", "completed"));
            streams[DiscussionMember.Claude].Append("Partial **answer**");
            streams[DiscussionMember.Codex].Observe(new("tool:read", "Read · Other.cs", "completed"));
            streams[DiscussionMember.Codex].Append("Codex says");
            Pump(Task.Delay(250));
            Assert.Contains(view.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Inlines?.Any(inline => inline is Avalonia.Controls.Documents.Span) == true);
            Assert.Contains(view.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == "Codex says");
            var reasoning = Assert.Single(view.GetLogicalDescendants().OfType<Expander>(),
                panel => panel.IsEffectivelyVisible && Equals(panel.Header, "Reasoning summary"));
            Assert.True(reasoning.IsExpanded);
            Assert.Contains(reasoning.GetLogicalDescendants().OfType<SelectableTextBlock>(), text => text.Text == publicSummary);
            var liveLog = reasoning.GetLogicalAncestors().OfType<Expander>().Single(panel => Equals(panel.Header, "Activity"));
            Assert.True(liveLog.IsExpanded);
            Assert.Equal(Avalonia.Layout.HorizontalAlignment.Left, liveLog.HorizontalAlignment);
            Assert.Equal(0, liveLog.Bounds.X, precision: 2);
            var liveText = liveLog.GetLogicalDescendants().OfType<SelectableTextBlock>()
                .Where(block => block.IsEffectivelyVisible && !string.IsNullOrWhiteSpace(block.Text))
                .Select(block => block.Text!).ToArray();
            Assert.Equal(["Read · Sample.cs", publicSummary, "Bash · failed", "dotnet test\nFixture command failed.", "Read · Later.cs · completed"], liveText);
            var codexLog = Assert.Single(view.GetLogicalDescendants().OfType<Expander>(),
                panel => Equals(panel.Header, "Activity") && !ReferenceEquals(panel, liveLog));
            Assert.True(codexLog.IsExpanded);
            Assert.Contains(codexLog.GetLogicalDescendants().OfType<SelectableTextBlock>(),
                text => text.IsEffectivelyVisible && text.Text == "Read · Other.cs · completed");
            var liveRow = liveLog.GetLogicalAncestors().OfType<Grid>().First(grid => grid.GetLogicalParent() is StackPanel { Name: "DiscussionTimeline" });
            var askStep = liveRow.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "Ask about this step"));
            void AskAboutToolDetails(Expander activity, Button ask)
            {
                var details = Assert.Single(activity.GetLogicalDescendants().OfType<SelectableTextBlock>(),
                    block => block.Text == "dotnet test\nFixture command failed.");
                PumpUntil(() => TopLevel.GetTopLevel(details) == window && details.Bounds.Width > 0);
                Assert.True(details.Focus());
                details.SelectionStart = 0;
                details.SelectionEnd = "dotnet test".Length;
                Assert.Equal("dotnet test", details.SelectedText);
                Assert.True(ask.Focus());
                Assert.Empty(details.SelectedText);
                ask.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            }
            void CheckDraft()
            {
                Assert.Contains("Regarding this Claude step:\nBash · failed", editor.Text);
                Assert.DoesNotContain("Later.cs", editor.Text);
                Assert.DoesNotContain("dotnet test", editor.Text);
            }
            AskAboutToolDetails(liveLog, askStep);
            CheckDraft();

            // Codex finishes, Claude is paused: Codex's answer and Claude's partial text are both kept.
            replies[DiscussionMember.Codex].SetResult("Codex final answer");
            Pump(Task.Delay(100));
            Named("Stop session").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Pump(Task.Delay(200));
            var messages = store.Load().Single().Messages;
            Assert.Equal("Codex final answer", messages[1].Text);
            Assert.Equal((DiscussionMember.Claude, "Partial **answer**", true), (messages[2].Sender, messages[2].Text, messages[2].Interrupted));
            Assert.DoesNotContain(messages, message => message.Failed);
            Assert.StartsWith("Read · Sample.cs", messages[2].WorkLog);
            Assert.Contains("Bash · failed", messages[2].WorkLog);
            Assert.DoesNotContain("Fixture command failed", messages[2].WorkLog);
            Assert.Null(messages[2].Trace);
            var savedLog = view.GetLogicalDescendants().OfType<Expander>()
                .Single(log => Equals(log.Header, "Activity") && log.GetLogicalDescendants().OfType<SelectableTextBlock>()
                    .Any(block => block.Text == "Read · Sample.cs"));
            Assert.False(savedLog.IsExpanded);
            Assert.Equal(Avalonia.Layout.HorizontalAlignment.Left, savedLog.HorizontalAlignment);
            savedLog.IsExpanded = true;
            Assert.Contains(savedLog.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == publicSummary);
            Assert.Contains(savedLog.GetLogicalDescendants().OfType<SelectableTextBlock>(), block => block.Text == "dotnet test\nFixture command failed.");
            editor.Clear();
            var savedAsk = Assert.Single(savedLog.GetLogicalDescendants().OfType<Button>(),
                button => Equals(button.Content, "Ask about selected step"));
            AskAboutToolDetails(savedLog, savedAsk);
            Assert.Equal(0, savedLog.Bounds.X, precision: 2);
            CheckDraft();
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text == "⏸ interrupted");
            Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text?.StartsWith("Session stopped", StringComparison.Ordinal) == true);
        }
        finally
        {
            if (window.Content is DiscussionWindow view)
            {
                Pump(view.StopAndSaveAsync());
                Pump(view.PendingSaves);
            }
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyPausedRoomDoesNotBlockAnotherRoom()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-paused-room-");
        var window = new Window { Width = 1000, Height = 700 };
        var allowDispatch = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        DiscussionWindow? view = null;
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var first = store.Create(null);
            first.Title = "First local room";
            store.Save(first);
            var second = store.Create(null);
            second.Title = "Second local room";
            store.Save(second);

            var codex = new CodexSession(folder.FullName);
            var firstHasSlot = false;
            var sent = new List<Guid>();
            view = new DiscussionWindow(store, async (_, _, room, stream, _, token) =>
            {
                await codex.WithTurnSlotAsync(async () =>
                {
                    if (room.Id == first.Id)
                    {
                        firstHasSlot = true;
                        await allowDispatch.Task.WaitAsync(token);
                    }
                    await stream.BeforeDispatch!();
                    sent.Add(room.Id);
                    return CodexTurnStatus.Completed;
                }, token, waitInQueue: true);
                return "Reply";
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                PreciseDeliveryStages = true,
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom is not null);

            void Select(DiscussionRoom room)
            {
                if (view.CurrentRoom?.Id != room.Id)
                    WaitForButton(view, room.Title).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                PumpUntil(() => view.CurrentRoom?.Id == room.Id);
                Assert.Equal(room.Id, view.CurrentRoom?.Id);
            }

            void Post(string text)
            {
                view.GetLogicalDescendants().OfType<TextBox>().Single(t => t.PlaceholderText?.StartsWith("Message Codex") == true).Text = text;
                var sendButton = view.GetLogicalDescendants().OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Send");
                PumpUntil(() => sendButton.IsEnabled);
                Assert.True(sendButton.IsEnabled);
                sendButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            }

            void Click(string label) => view.GetLogicalDescendants().OfType<Button>()
                .Single(b => b.IsVisible && Equals(b.Content, label)).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));

            Select(first);
            Post("First request");
            PumpUntil(() => firstHasSlot);
            Assert.True(firstHasSlot);
            Click("Pause queue");
            allowDispatch.SetResult();
            Select(second);
            Post("Second request");
            PumpUntil(() => view.CurrentRoom!.Messages.Any(m => m.Sender == DiscussionMember.Codex));
            Assert.Equal([second.Id], sent);
            Assert.Equal(DeliveryRecipients.Codex, store.ReadRoom(first.Id).Messages.Single().PendingFor);

            Select(first);
            Click("Resume queue");
            PumpUntil(() => !view.IsRunning);
            Pump(view.PendingSaves);
            Assert.Equal([second.Id, first.Id], sent);
            Assert.Equal("Reply", store.ReadRoom(first.Id).Messages.Last().Text);
        }
        finally
        {
            if (view is not null) Pump(view.StopAndSaveAsync());
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyDraftSurvivesVoiceModeChange()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-voice-draft-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var room = store.Create(null);
            var transcript = new TaskCompletionSource<string?>(TaskCreationOptions.RunContinuationsAsynchronously);
            var recording = false;
            var sent = false;
            string? originalDraft = null;
            var view = new DiscussionWindow(store, (_, text, _, _, _, _) =>
                {
                    sent = true;
                    originalDraft = text;
                    return Task.FromResult<string?>("Unexpected");
                },
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null,
                (_, _, _) => { recording = true; return transcript.Task; });
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            var voice = view.GetLogicalDescendants().OfType<Avalonia.Controls.Primitives.ToggleButton>().Single(b => Equals(b.Content, "Voice mode"));
            var mic = view.GetLogicalDescendants().OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Dictate a message");
            var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(t => t.PlaceholderText?.StartsWith("Message Codex") == true);
            voice.IsChecked = true;
            mic.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.True(recording);
            voice.IsChecked = false;
            editor.Text = "Existing notes";
            transcript.SetResult("recognized text");
            PumpUntil(() => editor.Text == "Existing notes recognized text");
            Pump(view.StopAndSaveAsync());
            Assert.False(sent, originalDraft);
            Assert.Equal("Existing notes recognized text", store.ReadRoom(room.Id).Draft?.Text);

            var restored = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new NotSupportedException(),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            restored.Initialize();
            window.Content = restored;
            PumpUntil(() => restored.CurrentRoom?.Id == room.Id);
            Assert.Contains(restored.GetLogicalDescendants().OfType<TextBox>(), box => box.Text == "Existing notes recognized text");
        }
        finally
        {
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifySessionQueues()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-queues-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var chat = new ClaudeChat(Guid.NewGuid(), folder.FullName, "Claude test chat");
            var room = store.Create(chat);
            room.Messages.Add(new(DiscussionMember.Boss, DiscussionMember.Codex, "Before restart", DateTimeOffset.Now,
                PendingFor: DeliveryRecipients.Codex));
            store.Save(room);

            var restartStore = new DiscussionStore(Path.Combine(folder.FullName, "restart"));
            var capturedBeforeSend = false;
            var opened = new List<(DiscussionMember Agent, string Prompt, ReplyStream Stream, TaskCompletionSource<string?> Reply)>();
            var view = new DiscussionWindow(store, async (agent, prompt, _, stream, _, token) =>
            {
                var reply = new TaskCompletionSource<string?>(TaskCreationOptions.RunContinuationsAsynchronously);
                opened.Add((agent, prompt, stream, reply));
                return await reply.Task.WaitAsync(token);
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => chat);
            view.CurrentAgentProfile = (_, agent) =>
            {
                if (agent == DiscussionMember.Codex && !capturedBeforeSend && opened.Count == 0)
                {
                    var snapshot = store.ReadRoom(room.Id);
                    if (snapshot.Messages.Any(m => m.Text == "Codex first" && m.UnconfirmedFor == DeliveryRecipients.Codex))
                    {
                        // The profile is checked after persisting dispatch and immediately before invoking send.
                        restartStore.Save(snapshot);
                        capturedBeforeSend = true;
                    }
                }
                return "profile";
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            Pump(view.PendingSaves);
            Assert.Equal(DeliveryRecipients.Codex, store.ReadRoom(room.Id).Messages[0].NotSentTo);
            Assert.Empty(opened);

            var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(t => t.PlaceholderText?.StartsWith("Message Codex") == true);
            Button Named(string name) => view.GetLogicalDescendants().OfType<Button>().First(b => AutomationProperties.GetName(b) == name);
            void Post(string text)
            {
                editor.Text = text;
                PumpUntil(() => Named("Send").IsEnabled);
                Assert.True(Named("Send").IsEnabled);
                Named("Send").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            }

            DiscussionMessage Message(string text) => store.ReadRoom(room.Id).Messages.Single(message => message.Text == text);
            Post("Codex first");
            PumpUntil(() => opened.Count == 1);
            opened[0].Stream.Activity("Connecting", record: false);
            Assert.Equal(DeliveryRecipients.Codex, Message("Codex first").UnconfirmedFor);
            opened[0].Stream.Append("Codex has started answering");
            PumpUntil(() => Message("Codex first").UnconfirmedFor == DeliveryRecipients.None);
            Assert.Equal(DeliveryRecipients.None, Message("Codex first").UnconfirmedFor);
            Assert.DoesNotContain(view.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text == "Delivery unconfirmed for Codex");
            Assert.False(opened[0].Reply.Task.IsCompleted);

            void Enter(string text, KeyModifiers modifiers = KeyModifiers.None)
            {
                editor.Text = text;
                editor.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Enter, KeyModifiers = modifiers });
            }
            var timeline = Assert.Single(view.GetLogicalDescendants().OfType<StackPanel>(), panel => panel.Name == "DiscussionTimeline");
            var scroll = Assert.Single(view.GetLogicalDescendants().OfType<ScrollViewer>(), viewer => ReferenceEquals(viewer.Content, timeline));
            bool InViewport(string text)
            {
                var message = timeline.GetLogicalDescendants().OfType<SelectableTextBlock>().SingleOrDefault(block => block.Text == text);
                return message?.TranslatePoint(default, scroll) is { } point &&
                    point.Y >= -1 && point.Y + message.Bounds.Height <= scroll.Viewport.Height + 1;
            }
            void ShowLongReply(ReplyStream stream, string lastLine, bool manuallyScroll = true)
            {
                stream.Replace(string.Join("\n\n", Enumerable.Range(1, 45).Select(index => $"Live paragraph {index}")) + "\n\n" + lastLine);
                PumpUntil(() => timeline.GetLogicalDescendants().OfType<SelectableTextBlock>().Any(block => block.Text == lastLine));
                if (manuallyScroll) scroll.ScrollToEnd();
                PumpUntil(() => InViewport(lastLine));
                Assert.True(InViewport(lastLine), $"Live tail was outside the viewport. Offset {scroll.Offset.Y}, extent {scroll.Extent.Height}, viewport {scroll.Viewport.Height}, jump visible {NamedJump().IsVisible}.");
            }

            Button NamedJump() => view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "↓  New messages"));
            var updates = new List<(DiscussionMember Agent, string Text)>();
            view.SupportsLiveInput = true;
            WaitForButton(view, "Collapse header").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => timeline.GetLogicalDescendants().OfType<SelectableTextBlock>().Any(block => block.Text == "Codex has started answering"));
            NamedJump().RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => InViewport("Codex has started answering"));
            Assert.True(InViewport("Codex has started answering"), $"Short reply was outside the viewport. Offset {scroll.Offset.Y}, extent {scroll.Extent.Height}, viewport {scroll.Viewport.Height}.");
            Enter("Keep the public interface");
            PumpUntil(() => InViewport("Keep the public interface"));
            Assert.True(InViewport("Keep the public interface"));
            Pump(Task.Delay(75));
            Assert.False(NamedJump().IsVisible);
            ShowLongReply(opened[0].Stream, "End of the live Codex reply", manuallyScroll: false);
            Enter("And keep the old file format");
            Pump(view.PendingSaves);
            PumpUntil(() => InViewport("And keep the old file format"));
            Assert.True(InViewport("And keep the old file format"));
            Assert.False(opened[0].Reply.Task.IsCompleted);
            Assert.Empty(updates);
            opened[0].Stream.Replace("Codex has started answering");
            opened[0].Stream.Steer = (text, _) => { updates.Add((DiscussionMember.Codex, text)); return Task.CompletedTask; };
            PumpUntil(() => updates.Count == 2);
            Assert.Equal([(DiscussionMember.Codex, "Keep the public interface"), (DiscussionMember.Codex, "And keep the old file format")], updates);
            view.SupportsLiveInput = false;
            Assert.Single(opened);
            Enter("Codex second", KeyModifiers.Control);
            Enter("Codex third", KeyModifiers.Control);
            var claude = view.GetLogicalDescendants().OfType<Button>().First(b => Equals(b.Content, "Claude"));
            Assert.True(claude.IsEnabled);
            claude.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Post("Claude independent");
            PumpUntil(() => opened.Count == 2);
            Assert.Equal([DiscussionMember.Codex, DiscussionMember.Claude], opened.Select(request => request.Agent));
            Assert.Contains("Claude independent", opened[1].Prompt);
            Assert.Equal(DeliveryRecipients.Claude, Message("Claude independent").UnconfirmedFor);
            opened[1].Stream.ConfirmReceipt();
            PumpUntil(() => Message("Claude independent").UnconfirmedFor == DeliveryRecipients.None);
            Assert.Equal(DeliveryRecipients.None, Message("Claude independent").UnconfirmedFor);
            Assert.False(opened[1].Reply.Task.IsCompleted);
            ShowLongReply(opened[1].Stream, "End of the live Claude reply");
            var claudeReceipt = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            opened[1].Stream.Steer = (text, token) => { updates.Add((DiscussionMember.Claude, text)); return claudeReceipt.Task.WaitAsync(token); };
            Enter("Проверь ещё случай с пустым вводом");
            PumpUntil(() => updates.Count == 3);
            PumpUntil(() => InViewport("Проверь ещё случай с пустым вводом"));
            Assert.True(InViewport("Проверь ещё случай с пустым вводом"));
            Assert.Equal(DeliveryRecipients.Claude, Message("Проверь ещё случай с пустым вводом").UnconfirmedFor);
            Assert.False(opened[1].Reply.Task.IsCompleted);
            claudeReceipt.SetResult();
            PumpUntil(() => Message("Проверь ещё случай с пустым вводом").UnconfirmedFor == DeliveryRecipients.None);
            Pump(view.PendingSaves);
            Assert.Equal((DiscussionMember.Claude, "Проверь ещё случай с пустым вводом"), updates[2]);
            Assert.Equal(DeliveryRecipients.None, Message(updates[2].Text).UnconfirmedFor);
            Assert.Equal(2, opened.Count);
            var queued = store.ReadRoom(room.Id).Messages.Where(m => m.PendingFor == DeliveryRecipients.Codex);
            Assert.Equal(["Codex second", "Codex third"], queued.Select(m => m.Text));

            Button VisibleButton(string label) => view.GetLogicalDescendants().OfType<Button>()
                .Single(button => button.IsVisible && Equals(button.Content, label));
            VisibleButton("Pause queue").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            VisibleButton("Stop Codex").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => store.ReadRoom(room.Id).Messages.Any(message => message.Text == "Codex has started answering" && message.Interrupted));
            Assert.Equal(2, opened.Count);
            Assert.False(opened[1].Reply.Task.IsCompleted);
            Assert.Equal(DeliveryRecipients.Codex, Message("Codex second").PendingFor);
            VisibleButton("Resume queue").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => opened.Count == 3);
            Assert.Contains("Codex second", opened[2].Prompt);
            Assert.False(opened[1].Reply.Task.IsCompleted);
            opened[2].Reply.SetResult("Codex second reply");
            PumpUntil(() => opened.Count == 4);
            Assert.Contains("Codex third", opened[3].Prompt);

            Post("Codex: Keep this draft on pause");
            Pump(view.PendingSaves);
            using (File.Open(Path.Combine(store.Directory, $"{room.Id:N}.json"), FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                opened[3].Reply.SetResult("Claude: Completed answer before pause");
                // Wait until the final reply has reached the view and its delivery update is blocked on disk.
                PumpUntil(() => view.CurrentRoom!.Messages.Single(m => m.Text == "Codex third").UnconfirmedFor == DeliveryRecipients.None);
                Assert.Equal(DeliveryRecipients.None, view.CurrentRoom!.Messages.Single(m => m.Text == "Codex third").UnconfirmedFor);
                Assert.False(view.PendingSaves.IsCompleted);
                Named("Stop session").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            }
            PumpUntil(() => !view.IsRunning);
            Pump(view.PendingSaves);
            var unsent = store.ReadRoom(room.Id).Messages.Single(m => m.Text == "Keep this draft on pause");
            Assert.Equal(DeliveryRecipients.None, unsent.PendingFor);
            Assert.Equal(DeliveryRecipients.Codex, unsent.NotSentTo);
            Assert.Equal(4, opened.Count);
            var final = Assert.Single(store.ReadRoom(room.Id).Messages, m => m.Text == "Completed answer before pause");
            Assert.Equal(DiscussionMember.Codex, final.Sender);
            Assert.Equal(DiscussionMember.Boss, final.To);
            Assert.False(final.Interrupted);
            Assert.True(capturedBeforeSend);
            Assert.Equal(DeliveryRecipients.None, store.ReadRoom(room.Id).Messages.Single(m => m.Text == "Codex first").UnconfirmedFor);

            var replayed = false;
            view.DisposeWorkbench();
            var restarted = new DiscussionWindow(restartStore, (_, _, _, _, _, _) =>
            {
                replayed = true;
                return Task.FromResult<string?>("unexpected replay");
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => chat);
            restarted.Initialize();
            window.Content = restarted;
            PumpUntil(() => restarted.CurrentRoom?.Id == room.Id);
            var recovered = restarted.CurrentRoom!.Messages.Single(m => m.Text == "Codex first");
            Assert.Equal(DeliveryRecipients.Codex, recovered.UnconfirmedFor);
            Assert.Equal(DeliveryRecipients.None, recovered.PendingFor | recovered.NotSentTo);
            Assert.Contains(restarted.GetLogicalDescendants().OfType<TextBlock>(), block => block.Text == "Delivery unconfirmed for Codex");
            Assert.False(replayed);
        }
        finally
        {
            (window.Content as DiscussionWindow)?.DisposeWorkbench();
            window.Close();
            DeleteClosedWorkspace(folder);
        }
    }

    private static void VerifyDesktopDelivery()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-delivery-");
        try
        {
            var directory = Path.Combine(folder.FullName, "sessions");
            File.WriteAllText(directory, "Block directory creation during the first save");
            var store = new DiscussionStore(directory);
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new NotSupportedException(),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            var originalChat = Guid.NewGuid();
            var room = new DiscussionRoom { CodexDesktop = true, CodexChatId = originalChat };
            var originalProfile = Path.Combine(folder.FullName, "profile-a");
            string selectedProfile = originalProfile;
            var submissions = 0;
            Task<DesktopTurn?> Submit(DesktopDelivery delivery)
            {
                submissions++;
                var persisted = Assert.Single(store.ReadRoom(room.Id).Messages);
                Assert.Equal(originalChat, delivery.ThreadId);
                Assert.Equal(originalProfile, delivery.Profile);
                Assert.Equal(delivery.ThreadId, persisted.ThreadId);
                Assert.Equal(delivery.Profile, persisted.DeliveryProfile);
                Assert.Equal(delivery.Id, persisted.DeliveryId);
                return Task.FromResult<DesktopTurn?>(null);
            }

            var failed = view.SubmitDesktopDeliveryAsync(room, selectedProfile, Submit);
            Assert.Throws<IOException>(() => Pump(failed));
            Pump(view.PendingSaves);
            Assert.Equal(0, submissions);
            Assert.Empty(room.Messages);

            File.Delete(directory);
            var retry = view.SubmitDesktopDeliveryAsync(room, selectedProfile, Submit);
            selectedProfile = Path.Combine(folder.FullName, "profile-b");
            room.CodexChatId = Guid.NewGuid();
            Pump(retry);
            Assert.Equal(1, submissions);
            Assert.NotEqual(selectedProfile, room.Messages.Single().DeliveryProfile);
        }
        finally { folder.Delete(true); }
    }

    private static void VerifyDesktopRecoveryCanRetryAfterASaveFailure()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-recovery-write-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var thread = Guid.NewGuid();
            var delivery = Guid.NewGuid();
            var post = Guid.NewGuid();
            var room = new DiscussionRoom { CodexDesktop = true, CodexChatId = thread };
            room.Messages.Add(new(DiscussionMember.Boss, DiscussionMember.Codex, "Find a reply", DateTimeOffset.Now,
                PostId: post, UnconfirmedFor: DeliveryRecipients.Codex | DeliveryRecipients.Claude));
            room.Messages.Add(new(DiscussionMember.Codex, DiscussionMember.Boss, "Waiting", DateTimeOffset.Now,
                ThreadId: thread, DesktopThread: true, DeliveryId: delivery, DeliveryProfile: "test-profile", DeliveryPostId: post));
            store.Save(room);

            var checks = 0;
            var manualChecks = false;
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new NotSupportedException(),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                CheckDelivery = (_, _, _, _) => Task.FromResult<DesktopTurn?>(!manualChecks ? null : ++checks == 1
                    ? new("exact-turn", "interrupted", "", "Partial", [])
                    : new("exact-turn", "completed", "", "Recovered reply", [])),
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            manualChecks = true;
            void Check()
            {
                HoverMessage(view, window, "Waiting");
                WaitForButton(view, "Check delivery without sending again").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            }

            Check();
            PumpUntil(() => view.CurrentRoom?.Messages[1].RemoteTurnId == "exact-turn");
            Assert.Equal(delivery, view.CurrentRoom!.Messages[1].DeliveryId);
            Assert.Equal("Waiting", view.CurrentRoom.Messages[1].Text);
            Assert.Equal(DeliveryRecipients.Claude, view.CurrentRoom.Messages[0].UnconfirmedFor);

            var file = Path.Combine(store.Directory, $"{room.Id:N}.json");
            using (File.Open(file, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                Check();
                WaitForButton(view, "Check delivery without sending again");
                Pump(view.PendingSaves);
                PumpUntil(() => view.GetLogicalDescendants().OfType<TextBlock>()
                    .Any(t => t.Text?.StartsWith("Could not save the recovered reply", StringComparison.Ordinal) == true));
                Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(),
                    t => t.Text?.StartsWith("Could not save the recovered reply", StringComparison.Ordinal) == true);
                Assert.Equal(delivery, view.CurrentRoom.Messages[1].DeliveryId);
                Assert.Equal(delivery, store.ReadRoom(room.Id).Messages[1].DeliveryId);
            }

            Task laterSave;
            using (File.Open(file, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                Check();
                var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(t => t.PlaceholderText?.StartsWith("Message Codex") == true);
                editor.Text = "Draft changed while the reply is being saved";
                PumpUntil(() => view.CurrentRoom.Draft?.Text == editor.Text);
                laterSave = view.StopAndSaveAsync();
            }
            Pump(laterSave);
            PumpUntil(() => view.CurrentRoom.Messages[1].DeliveryId is null);
            var saved = store.ReadRoom(room.Id);
            Assert.Equal(3, checks);
            Assert.Null(saved.Messages[1].DeliveryId);
            Assert.Equal("Recovered reply", saved.Messages[1].Text);
            Assert.Equal(DeliveryRecipients.Claude, saved.Messages[0].UnconfirmedFor);
            Assert.Equal("Draft changed while the reply is being saved", saved.Draft?.Text);
        }
        finally
        {
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyLiveDesktopReplySurvivesLockedSessionAndRestart()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-live-reply-restart-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var room = store.Create(null);
            room.CodexDesktop = true;
            room.CodexChatId = Guid.NewGuid();
            store.Save(room);

            var answer = new TaskCompletionSource<string?>(TaskCreationOptions.RunContinuationsAsynchronously);
            DiscussionWindow? view = null;
            view = new DiscussionWindow(store, async (_, _, selected, stream, _, token) =>
            {
                var delivery = await view!.StartDesktopDeliveryAsync(selected, "test-profile", stream.PostId);
                stream.DesktopDeliveryId = delivery.Id;
                stream.ConfirmReceipt();
                var reply = await answer.Task.WaitAsync(token);
                stream.DesktopDeliveryFinished = true;
                return reply;
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom?.Id == room.Id);
            var editor = view.GetLogicalDescendants().OfType<TextBox>().Single(t => t.PlaceholderText?.StartsWith("Message Codex") == true);
            editor.Text = "Test question";
            var send = WaitForButton(view, "Send");
            PumpUntil(() => send.IsEnabled);
            send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            PumpUntil(() => view.CurrentRoom!.Messages.Count == 2 && view.CurrentRoom.Messages[0].UnconfirmedFor == DeliveryRecipients.None);
            Pump(view.PendingSaves);
            Assert.Contains(store.ReadRoom(room.Id).Messages, item => item.DeliveryId is not null);

            var primary = Path.Combine(store.Directory, $"{room.Id:N}.json");
            var recovery = Path.Combine(store.Directory, $"{room.Id:N}.recovery");
            using (var locked = File.Open(primary, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                answer.SetResult("Exact finished reply");
                PumpUntil(() => view.CurrentRoom!.Messages.Any(item => item.Text == "Exact finished reply"));
                Assert.True(File.Exists(recovery));
                using var diskBeforeRecovery = System.Text.Json.JsonDocument.Parse(locked);
                Assert.Contains(diskBeforeRecovery.RootElement.GetProperty("Messages").EnumerateArray(),
                    item => item.GetProperty("DeliveryId").ValueKind == System.Text.Json.JsonValueKind.String);

                editor.Text = "Draft saved while the main file is still locked";
                PumpUntil(() => view.CurrentRoom!.Draft?.Text == editor.Text);
                Pump(view.StopAndSaveAsync());

                var reopened = new DiscussionWindow(new DiscussionStore(folder.FullName), (_, _, _, _, _, _) => throw new NotSupportedException(),
                    () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
                reopened.Initialize();
                window.Content = reopened;
                PumpUntil(() => reopened.CurrentRoom?.Id == room.Id);
                var messages = reopened.CurrentRoom!.Messages;
                Assert.Single(messages, item => item.Text == "Exact finished reply");
                Assert.DoesNotContain(messages, item => item.DeliveryId is not null);
                Assert.Equal("Draft saved while the main file is still locked", reopened.CurrentRoom.Draft?.Text);
            }

            Assert.Single(new DiscussionStore(folder.FullName).ReadRoom(room.Id).Messages, item => item.Text == "Exact finished reply");
            Assert.False(File.Exists(recovery));
        }
        finally
        {
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyDesktopReplyRecoversWhenASavedSessionOpens(bool decision = false)
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-auto-reply-recovery-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var room = store.Create(null);
            var chat = Guid.NewGuid();
            var delivery = Guid.NewGuid();
            var audience = decision ? new DecisionAudience(DeliveryRecipients.Codex | DeliveryRecipients.Claude,
                new(chat, true, "original-profile"), new(Guid.NewGuid(), false, "original-claude-profile")) : null;
            room.Messages.Add(new(DiscussionMember.Codex, DiscussionMember.Boss, "Pending desktop delivery", DateTimeOffset.Now,
                ThreadId: chat, DesktopThread: true, DeliveryId: delivery, DeliveryProfile: "original-profile", DecisionAudience: audience));
            store.Save(room);

            var didRead = 0;
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new NotSupportedException(),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                CheckDelivery = (profile, thread, clientMessage, _) =>
                {
                    Assert.Equal("original-profile", profile);
                    Assert.Equal(chat, thread);
                    Assert.Equal(delivery, clientMessage);
                    didRead++;
                    var answer = decision ? "Boss: Decision needed: Proceed together?\nOption: Proceed\nOption: Wait" : "Recovered automatically";
                    return Task.FromResult<DesktopTurn?>(new("saved-turn", "completed", "", answer, [delivery.ToString()]));
                },
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            var expected = decision ? "Proceed together?" : "Recovered automatically";
            PumpUntil(() => view.CurrentRoom?.Messages.Any(message => message.Text == expected) == true);
            Assert.Equal(1, didRead);
            var recovered = Assert.Single(new DiscussionStore(folder.FullName).ReadRoom(room.Id).Messages);
            Assert.Equal(expected, recovered.Text);
            Assert.Null(recovered.DeliveryId);
            Assert.Equal(audience, recovered.Decision?.Audience);
            if (decision)
            {
                var option = Assert.Single(view.GetLogicalDescendants().OfType<Button>(), button => button.Content is TextBlock { Text: "Proceed" });
                option.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert.Contains(view.GetLogicalDescendants().OfType<TextBlock>(), block =>
                    block.Text == "Select the original chats and profiles before replying to this decision.");
                Assert.DoesNotContain(view.CurrentRoom!.Messages, message => message.ResolvesDecision is not null);
            }
        }
        finally
        {
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyDeletedSessionIgnoresLateDesktopReply()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-delete-pending-reply-");
        var window = new Window { Width = 1000, Height = 700 };
        var delayed = new TaskCompletionSource<DesktopTurn?>(TaskCreationOptions.RunContinuationsAsynchronously);
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var room = store.Create(null);
            var delivery = Guid.NewGuid();
            room.Messages.Add(new(DiscussionMember.Codex, DiscussionMember.Boss, "Pending Desktop reply", DateTimeOffset.Now,
                ThreadId: Guid.NewGuid(), DesktopThread: true, DeliveryId: delivery, DeliveryProfile: "original-profile"));
            store.Save(room);
            var primary = Path.Combine(store.Directory, $"{room.Id:N}.json");
            var recovery = Path.Combine(store.Directory, $"{room.Id:N}.recovery");

            var checking = false;
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => throw new NotSupportedException(),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null)
            {
                CheckDelivery = (_, _, clientMessage, _) =>
                {
                    Assert.Equal(delivery, clientMessage);
                    checking = true;
                    return delayed.Task;
                },
            };
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => checking);
            Assert.True(checking);
            Assert.Equal(room.Id, view.CurrentRoom?.Id);

            Click("Delete");
            Click("Delete session");
            var deletion = view.PendingSaves;
            Pump(deletion);
            Assert.Null(view.CurrentRoom);
            Assert.False(File.Exists(primary));

            delayed.SetResult(new DesktopTurn("saved-turn", "completed", "", "Answer arriving after deletion", [delivery.ToString()]));
            // Let the queued UI continuation run before checking whether it scheduled another disk write.
            Pump(Dispatcher.UIThread.InvokeAsync(() => { }, DispatcherPriority.ApplicationIdle).GetTask());
            Pump(view.PendingSaves);
            Assert.False(File.Exists(primary), "A late Desktop reply recreated the deleted session file.");
            Assert.False(File.Exists(recovery));
            Assert.Empty(new DiscussionStore(folder.FullName).Load());
            Assert.Same(deletion, view.PendingSaves);

            void Click(string label) => view.GetLogicalDescendants().OfType<Button>()
                .Single(button => Equals(button.Content, label)).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        }
        finally
        {
            if (!delayed.Task.IsCompleted) delayed.TrySetCanceled();
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyRestoredDraftUsesItsOwnRelay()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-retry-relay-");
        var window = new Window { Width = 1000, Height = 700 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            // This fixture tests message routing. Its history directory is not an agent workspace.
            var chat = new ClaudeChat(Guid.NewGuid(), Path.Combine(folder.FullName, "unopened-workspace"), "Claude test chat");
            var ordinary = CreateRoom("Ordinary draft", null);
            var routed = CreateRoom("Routed draft", DiscussionMember.Claude);
            var sent = new List<DiscussionMember>();
            var view = new DiscussionWindow(store, (agent, _, _, _, _, _) =>
            {
                sent.Add(agent);
                return Task.FromResult<string?>("Reply");
            }, () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => chat);
            view.Initialize();
            window.Content = view;
            window.Show();
            PumpUntil(() => view.CurrentRoom is not null);

            Select(ordinary);
            Click("Pass the reply on to Claude");
            RestoreAndSend();
            Assert.Equal([DiscussionMember.Codex], sent);

            Select(routed);
            sent.Clear();
            RestoreAndSend();
            Assert.Equal([DiscussionMember.Codex, DiscussionMember.Claude], sent);

            DiscussionRoom CreateRoom(string title, DiscussionMember? relay)
            {
                var room = store.Create(chat);
                room.Title = title;
                room.Messages.Add(new(DiscussionMember.Boss, DiscussionMember.Codex, "Question", DateTimeOffset.Now,
                    RelayTo: relay, PostId: Guid.NewGuid(), NotSentTo: DeliveryRecipients.Codex));
                store.Save(room);
                return room;
            }

            void Click(string name) => WaitForButton(view, name).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));

            void Select(DiscussionRoom room)
            {
                if (view.CurrentRoom?.Id != room.Id) Click(room.Title);
                PumpUntil(() => view.CurrentRoom?.Id == room.Id);
                Assert.Equal(room.Id, view.CurrentRoom?.Id);
            }

            void RestoreAndSend()
            {
                HoverMessage(view, window, "Question");
                Click("Load the message into the editor with its original recipients");
                var send = WaitForButton(view, "Send");
                PumpUntil(() => send.IsEnabled);
                Assert.True(send.IsEnabled);
                send.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                PumpUntil(() => !view.IsRunning);
                Pump(view.PendingSaves);
            }
        }
        finally
        {
            (window.Content as DiscussionWindow)?.DisposeWorkbench();
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyAttachments()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-attach-ui-");
        try
        {
            var target = Path.Combine(folder.FullName, "session");
            var source = Path.Combine(folder.FullName, "notes.txt");
            File.WriteAllText(source, "synthetic");
            var attachments = new ComposerAttachments(() => target);
            Assert.Equal(2, attachments.AddFiles([source, source, Path.Combine(folder.FullName, "missing.txt")]));
            Assert.Equal(["notes.txt", "notes (2).txt"], attachments.Files.Select(Path.GetFileName));
            Assert.All(attachments.Files, file => Assert.StartsWith(target, file));
            Assert.True(attachments.Chips.IsVisible);
            var message = ComposerAttachments.WithFiles("Посмотри", attachments.Files);
            Assert.Contains(attachments.Files[1], message);
            Assert.Equal("Посмотри", ComposerAttachments.WithFiles("Посмотри", []));

            // Attached in one session, sent from another: the files move into the sending session's folder.
            var other = Path.Combine(folder.FullName, "other-session");
            var moved = attachments.MoveInto(other);
            Assert.Equal(["notes.txt", "notes (2).txt"], moved.Select(Path.GetFileName));
            Assert.All(moved, file => Assert.True(File.Exists(file) && file.StartsWith(other + Path.DirectorySeparatorChar)));
            Assert.Equal(moved, attachments.Files);
            Assert.Equal(moved, ComposerAttachments.FilesIn(ComposerAttachments.WithFiles("x", moved), other));

            using (var image = new Avalonia.Media.Imaging.WriteableBitmap(new Avalonia.PixelSize(4, 4), new Avalonia.Vector(96, 96)))
                Assert.True(attachments.AddImage(image));
            Assert.True(ComposerAttachments.IsImage(attachments.Files[^1]));
            Assert.True(new FileInfo(attachments.Files[^1]).Length > 0);
            attachments.Clear();
            Assert.Empty(attachments.Files);
            Assert.False(attachments.Chips.IsVisible);

            var locked = Path.Combine(folder.FullName, "locked.txt");
            var problems = new List<string>();
            attachments.Problem += problems.Add;
            using (File.Open(locked, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                Pump(attachments.AddFilesAsync([source, locked, source]));
            Assert.Equal(["notes.txt", "notes (2).txt"], attachments.Files.Select(Path.GetFileName));
            Assert.Contains("locked.txt", Assert.Single(problems));
            Assert.False(File.Exists(Path.Combine(target, "locked.txt")));
            Assert.False(attachments.Copying);

            var box = new TextBox { Text = "Hello world" };
            box.SelectionStart = 6;
            box.SelectionEnd = 11;
            ComposerAttachments.InsertAtCaret(box, "Trayvora");
            Assert.Equal("Hello Trayvora", box.Text);

            Assert.Equal(DiscussionWindow.EditorMinHeight, DiscussionWindow.EditorHeight(100, -500, 400));
            Assert.Equal(400, DiscussionWindow.EditorHeight(100, 900, 400));
            Assert.Equal(160, DiscussionWindow.EditorHeight(100, 60, 400));
        }
        finally
        {
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyMarkdown()
    {
        var view = new MarkdownView();
        view.Show("# Plan\n\nUse **bold** and `code` and [docs](https://example.com) and [file](file:///c:/x).\n\n- one\n- two\n\n```cs\nvar x = 1;\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n<script>alert(1)</script>");
        Assert.Contains("A\tB\n1\t2", view.CopyText);
        Assert.Contains("docs (https://example.com) and file (file:///c:/x)", view.CopyText);
        Assert.Equal("source (src/File.cs#L27) and https://example.com",
            MarkdownView.ReadableText("[**source**][file] and <https://example.com>\n\n[file]: src/File.cs#L27"));
        var blocks = view.GetLogicalDescendants().OfType<SelectableTextBlock>().ToArray();
        Assert.Contains(blocks, block => block.Text == "Plan" && block.FontWeight == Avalonia.Media.FontWeight.SemiBold);
        Assert.Contains(blocks, block => block.Text == "var x = 1;");
        Assert.Contains(blocks, block => block.Text == "one");
        Assert.Contains(blocks, block => block.Text == "2");
        Assert.Contains(blocks, block => block.Text == "<script>alert(1)</script>");
        Assert.Single(view.GetLogicalDescendants().OfType<Button>(), button => AutomationProperties.GetName(button) == "Copy code");
        Assert.Equal("https://example.com/", MarkdownView.SafeUrl("https://example.com"));
        Assert.Null(MarkdownView.SafeUrl("file:///c:/x"));

        // A reply that grows rebuilds only the blocks that changed.
        var live = new MarkdownView();
        live.Show("First paragraph.\n\nSecond");
        Assert.Equal(2, live.Rebuilt);
        live.Show("First paragraph.\n\nSecond paragraph");
        Assert.Equal(3, live.Rebuilt);
        Assert.Equal(["First paragraph.", "Second paragraph"], live.GetLogicalDescendants().OfType<SelectableTextBlock>().Select(block => block.Text));

        // Select text: the whole message becomes one read-only box (selection can cross paragraphs, lists and code), and back.
        live.Show("**First** paragraph.\n\n[Second](https://example.com) paragraph");
        live.ToggleSelecting();
        Assert.True(live.Selecting);
        var box = Assert.Single(live.GetLogicalDescendants().OfType<TextBox>());
        Assert.True(box.IsReadOnly);
        Assert.Equal("First paragraph.\n\nSecond (https://example.com) paragraph", box.Text);
        Assert.All(live.Children.Where(child => child != box), child => Assert.False(child.IsVisible));
        box.SelectionStart = 2;
        box.SelectionEnd = 9;
        live.Show("**First** paragraph.\n\nSecond paragraph\n\n`Third`");
        Assert.Equal("rst par", box.SelectedText);
        Assert.Equal("First paragraph.\n\nSecond paragraph\n\nThird", box.Text);
        var openMarkup = "Before **chosen words";
        box.ClearSelection();
        live.Show(openMarkup);
        box.SelectionStart = box.Text!.IndexOf("words", StringComparison.Ordinal);
        box.SelectionEnd = box.Text.IndexOf("chosen", StringComparison.Ordinal);
        live.Show(openMarkup + "** after");
        Assert.Equal("chosen ", box.SelectedText);
        Assert.Equal("Before chosen words after", box.Text);
        Assert.True(box.SelectionStart > box.SelectionEnd);

        box.ClearSelection();
        live.Show("**echo echo");
        box.SelectionStart = 7;
        box.SelectionEnd = 11;
        live.Show("**echo echo** again");
        Assert.Equal("echo", box.SelectedText);
        Assert.Equal("**echo echo", box.Text);
        box.ClearSelection();
        PumpUntil(() => box.Text == "echo echo again");
        Assert.Same(box, live.Children[^1]);
        Assert.All(live.Children.Where(child => child != box), child => Assert.False(child.IsVisible));
        live.ToggleSelecting();
        Assert.False(live.Selecting);
        Assert.Empty(live.GetLogicalDescendants().OfType<TextBox>());
        Assert.All(live.Children, child => Assert.True(child.IsVisible));

        var feed = new ChatFeed { Height = 360 };
        var composer = new TextBox();
        var window = new Window { Content = new StackPanel { Children = { feed, composer } }, Width = 420, Height = 480 };
        try
        {
            window.Show();
            feed.Begin("", "Codex");
            feed.Update("First **paragraph**.\n\nSecond paragraph.");
            var formatted = Assert.Single(feed.GetLogicalDescendants().OfType<MarkdownView>());
            PumpUntil(() => formatted.Children.Count == 2);
            var paragraphs = formatted.GetLogicalDescendants().OfType<SelectableTextBlock>().ToArray();
            PumpUntil(() => paragraphs.All(part => part.Bounds.Height > 0));
            using var pointer = new Pointer(9, PointerType.Mouse, isPrimary: true);
            var first = paragraphs[0];
            var last = paragraphs[1];
            var start = first.TranslatePoint(new Point(first.TextLayout.HitTestTextPosition(6).X, first.Bounds.Height / 2), window)!.Value;
            var end = last.TranslatePoint(new Point(last.TextLayout.HitTestTextPosition(16).X, last.Bounds.Height / 2), window)!.Value;
            first.RaiseEvent(new PointerPressedEventArgs(first, pointer, window, start, 0,
                new PointerPointProperties(RawInputModifiers.LeftMouseButton, PointerUpdateKind.LeftButtonPressed), KeyModifiers.None, 1));
            first.RaiseEvent(new PointerEventArgs(InputElement.PointerMovedEvent, first, pointer, window, end, 1,
                new PointerPointProperties(RawInputModifiers.LeftMouseButton, PointerUpdateKind.Other), KeyModifiers.None));
            formatted.RaiseEvent(new PointerReleasedEventArgs(formatted, pointer, window, end, 2,
                new PointerPointProperties(RawInputModifiers.None, PointerUpdateKind.LeftButtonReleased), KeyModifiers.None, MouseButton.Left));
            Assert.True(formatted.HasSelection);
            const string selected = "paragraph.\nSecond paragraph";
            Assert.Equal(selected, formatted.SelectedExcerpt);
            Assert.Contains(first.Inlines!, inline => inline is Avalonia.Controls.Documents.Span);

            string? copied = null;
            formatted.AddHandler(SelectableTextBlock.CopyingToClipboardEvent, (_, e) =>
            {
                copied = formatted.SelectedExcerpt;
                e.Handled = true;
            });
            first.RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.C, KeyModifiers = KeyModifiers.Control });
            Assert.Equal(selected, copied);

            const string streamed = "First **paragraph**.\n\nSecond paragraph. This line grew.\n\nA streamed addition.";
            formatted.Show(streamed);
            var rebuilt = Assert.Single(formatted.GetLogicalDescendants().OfType<SelectableTextBlock>(), text => text.Text == "Second paragraph. This line grew.");
            Assert.NotSame(last, rebuilt);
            Assert.Equal("Second paragraph", rebuilt.SelectedText);
            Assert.Contains(formatted.GetLogicalDescendants().OfType<SelectableTextBlock>(), text => text.Text == "A streamed addition.");
            Assert.Equal(selected, formatted.SelectedExcerpt);

            Assert.True(composer.Focus());
            formatted.Show(streamed + "\n\nA second streamed addition.");
            Assert.Contains(formatted.GetLogicalDescendants().OfType<SelectableTextBlock>(), text => text.Text == "A second streamed addition.");
            Assert.True(composer.IsFocused);
            Assert.Equal(selected, formatted.SelectedExcerpt);

            feed.Update("The **final answer**.\n\nOnly the current text is visible.");
            feed.Finish(null);
            Assert.False(formatted.HasSelection);
            Assert.Null(formatted.SelectedExcerpt);
            Assert.Equal("The final answer.\n\nOnly the current text is visible.", formatted.CopyText.Trim());
        }
        finally { window.Close(); }
    }

    private static void VerifyLongSession()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-long-");
        var window = new Window { Width = 900, Height = 600 };
        try
        {
            var store = new DiscussionStore(folder.FullName);
            var room = store.Create(null);
            for (var i = 0; i < 130; i++)
                room.Messages.Add(new DiscussionMessage(DiscussionMember.Codex, DiscussionMember.Boss, $"message {i}", DateTimeOffset.Now));
            store.Save(room);
            var view = new DiscussionWindow(store, (_, _, _, _, _, _) => Task.FromResult<string?>("ok"),
                () => [], null, () => Task.FromResult<IReadOnlyList<ClaudeChat>>([]), () => null);
            view.Initialize();
            window.Content = view;
            window.Show();
            Pump(Task.Delay(100));
            int Shown() => view.GetLogicalDescendants().OfType<SelectableTextBlock>().Count(block => block.Text?.StartsWith("message ", StringComparison.Ordinal) == true);
            Button Earlier() => view.GetLogicalDescendants().OfType<Button>().Single(button => (button.Content as string)?.StartsWith("Show earlier", StringComparison.Ordinal) == true);

            Assert.Equal(60, Shown());
            Assert.Equal("Show earlier messages (70)", Earlier().Content);
            Earlier().RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal(120, Shown());
            Earlier().RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.Equal(130, Shown());
            Assert.DoesNotContain(view.GetLogicalDescendants().OfType<Button>(), button => (button.Content as string)?.StartsWith("Show earlier", StringComparison.Ordinal) == true);
            var texts = view.GetLogicalDescendants().OfType<SelectableTextBlock>().Select(block => block.Text).Where(text => text?.StartsWith("message ", StringComparison.Ordinal) == true).ToArray();
            Assert.Equal(Enumerable.Range(0, 130).Select(i => $"message {i}"), texts);
        }
        finally
        {
            window.Close();
            folder.Delete(recursive: true);
        }
    }

    private static void VerifyAudioEngineSwitch()
    {
        if (!OperatingSystem.IsWindows()) return;
        var window = new Window { Width = 900, Height = 760 };
        try
        {
            var downloaded = new HashSet<int> { 0 }; // only Base is on disk
            var downloads = new List<int>();
            string[] names = ["Base · 148 MB", "Small · 488 MB", "Medium · 1.53 GB", "Large v3 Turbo · 1.62 GB"];
            var view = new AudioToTextView((_, _) => new TestTranscriber(),
                cloud => cloud ? "gpt-4o-transcribe" : "Base · 148 MB",
                cloud => !cloud, // no OpenAI key
                () => true,      // Settings chose OpenAI
                new WhisperChoices(names, () => 0, downloaded.Contains, (index, progress, _) =>
                {
                    downloads.Add(index);
                    progress.Report(1);
                    downloaded.Add(index);
                    return Task.CompletedTask;
                }));
            window.Content = view;
            window.Show();
            Pump(Task.Delay(50));
            TextBlock Note() => view.GetLogicalDescendants().OfType<TextBlock>().Single(block =>
                block.Text?.StartsWith("No OpenAI API key", StringComparison.Ordinal) == true
                || block.Text?.StartsWith("Runs on this computer", StringComparison.Ordinal) == true
                || block.Text?.StartsWith("Whisper ", StringComparison.Ordinal) == true && block.Text.Contains("not downloaded", StringComparison.Ordinal));
            Button Named(string name) => view.GetLogicalDescendants().OfType<Button>().Single(button => AutomationProperties.GetName(button) == name);
            var model = view.GetLogicalDescendants().OfType<ComboBox>().Single(box => AutomationProperties.GetName(box) == "Whisper model");
            Button Download() => view.GetLogicalDescendants().OfType<Button>().Single(button => (button.Content as string)?.StartsWith("Download", StringComparison.Ordinal) == true);

            Assert.True(view.Cloud);
            Assert.Contains("selected", Named("Use OpenAI").Classes);
            Assert.StartsWith("No OpenAI API key", Note().Text);
            Assert.False(model.IsEffectivelyVisible); // model choice only for local Whisper

            Named("Use local Whisper").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.False(view.Cloud);
            Assert.True(model.IsEffectivelyVisible);
            Assert.Equal("Runs on this computer with Whisper Base · 148 MB. Free; the audio stays here.", Note().Text);
            Assert.False(Download().IsVisible);

            // Pick a model that is not downloaded yet, download it from the page.
            model.SelectedIndex = 3;
            Assert.Equal(3, view.SelectedModel);
            Assert.Contains("not downloaded", Note().Text);
            Assert.True(Download().IsVisible);
            Assert.Equal("Download Large v3 Turbo (1.6 GB)", Download().Content);
            Download().RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Pump(Task.Delay(50));
            Assert.Equal([3], downloads);
            Assert.Equal(3, view.SelectedModel);
            Assert.Equal("Runs on this computer with Whisper Large v3 Turbo · 1.62 GB. Free; the audio stays here.", Note().Text);
            Assert.False(Download().IsVisible);
            Assert.EndsWith("downloaded", (string)model.SelectedItem!);
        }
        finally
        {
            window.Close();
        }
    }

    private static void VerifyAccounts()
    {
        if (!OperatingSystem.IsWindows()) return;
        var window = new Window { Width = 900, Height = 800 };
        try
        {
            var signedIn = false;
            var cmd = Path.Combine(Environment.SystemDirectory, "cmd.exe");
            // Stand-in for a sign-in command: prints a link, waits for a pasted code, then succeeds.
            var provider = new AccountProvider("Claude", "Test provider",
                _ => Task.FromResult(signedIn ? new AccountStatus(true, "me@example.com · Max") : new AccountStatus(false, "Not signed in")),
                () =>
                {
                    var session = new CliSession(cmd, ["/v:on", "/c", "echo Open https://example.com/oauth?client=1 to sign in & set /p CODE=Paste code: & echo received !CODE!"]);
                    session.Line += line => { if (line.Contains("received abc123", StringComparison.Ordinal)) signedIn = true; };
                    return session;
                },
                _ => { signedIn = false; return Task.FromResult(0); });
            var changes = new List<(string Name, AccountStatus Status)>();
            var view = new AccountsView([provider]);
            view.StatusChanged += (name, status) => changes.Add((name, status));
            window.Content = view;
            window.Show();
            Pump(Task.Delay(200));

            TextBlock Text(string value) => view.GetLogicalDescendants().OfType<TextBlock>().Single(block => block.Text == value);
            Button Named(string name) => view.GetLogicalDescendants().OfType<Button>().Single(button => AutomationProperties.GetName(button) == name);
            Assert.NotNull(Text("Not signed in"));
            Assert.Equal("Sign in", Named("Sign in to Claude").Content);
            Assert.False(Named("Sign out of Claude").IsVisible);

            Named("Sign in to Claude").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Pump(Task.Delay(800));
            var open = view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "Open sign-in page"));
            Assert.True(open.IsVisible); // the link from the command output became a button
            var code = view.GetLogicalDescendants().OfType<TextBox>().Single(box => box.PlaceholderText?.StartsWith("If the browser shows a code", StringComparison.Ordinal) == true);
            Assert.True(code.IsEffectivelyVisible);
            code.Text = "abc123";
            view.GetLogicalDescendants().OfType<Button>().Single(button => Equals(button.Content, "Send code")).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Pump(Task.Delay(1500));

            Assert.True(signedIn);
            Assert.NotNull(Text("Signed in"));
            Assert.NotNull(Text("me@example.com · Max"));
            Assert.Equal("Sign in again", Named("Sign in to Claude").Content);
            Assert.True(Named("Sign out of Claude").IsVisible);
            Assert.Contains(changes, change => change.Name == "Claude" && change.Status.SignedIn);

            Named("Sign out of Claude").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Pump(Task.Delay(300));
            Assert.False(signedIn);
            Assert.NotNull(Text("Not signed in"));
        }
        finally
        {
            window.Close();
        }
    }

    private static void VerifyFloatingAgent()
    {
        var agent = new FloatingAgent(() => Task.CompletedTask);
        try
        {
            agent.Show();
            var button = Assert.IsType<Button>(agent.Content);
            button.ApplyTemplate();
            foreach (var state in Enum.GetValues<AgentState>())
            {
                agent.SetState(state);
                Assert.True(agent.IsVisible);
                Assert.True(button.IsEnabled);
                Assert.False(string.IsNullOrWhiteSpace(Avalonia.Automation.AutomationProperties.GetName(button)));
            }
        }
        finally
        {
            agent.Close();
        }
    }

    /// <summary>Runs the UI loop until <paramref name="done"/> is true (at most 8 seconds).</summary>
    private static Control HoverMessage(Control view, Window window, string text)
    {
        Control row = view.GetLogicalDescendants().OfType<SelectableTextBlock>().Single(block => block.Text == text);
        while (row.GetLogicalParent() is Control parent && parent.Name != "DiscussionTimeline") row = parent;
        row.RaiseEvent(new PointerEventArgs(InputElement.PointerEnteredEvent, row, new Pointer(0, PointerType.Mouse, true),
            window, default, 0, new PointerPointProperties(), KeyModifiers.None));
        return row;
    }

    private static void PumpUntil(Func<bool> done)
    {
        var deadline = DateTime.UtcNow.AddSeconds(8);
        while (!done() && DateTime.UtcNow < deadline) Pump(Task.Delay(20));
    }

    private static void DeleteClosedWorkspace(DirectoryInfo folder)
    {
        // Windows can release watcher and process handles shortly after shutdown returns.
        for (var attempt = 0; ; attempt++)
        {
            try { folder.Delete(recursive: true); return; }
            catch (IOException) when (attempt < 20) { Pump(Task.Delay(25)); }
        }
    }

    /// <summary>
    /// Waits until exactly one button with this accessible name is in the view. The session list is rebuilt on the UI
    /// loop after a save, so the button may appear later than the file on disk. On timeout, lists the buttons it saw.
    /// </summary>
    private static Button WaitForButton(Control view, string name)
    {
        Button[] Matches() => view.GetLogicalDescendants().OfType<Button>().Where(button => AutomationProperties.GetName(button) == name).ToArray();
        PumpUntil(() => Matches().Length == 1);
        var found = Matches();
        if (found.Length == 1) return found[0];
        var seen = view.GetLogicalDescendants().OfType<Button>()
            .Select(button => AutomationProperties.GetName(button) ?? button.Content?.ToString() ?? "(unnamed)");
        throw new Xunit.Sdk.XunitException(
            $"Expected one button \"{name}\", found {found.Length}. Buttons in the view: {string.Join(" | ", seen)}");
    }

    private static void Pump(Task task)
    {
        var frame = new DispatcherFrame();
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(8));
        using var registration = timeout.Token.Register(() => Dispatcher.UIThread.Post(() => frame.Continue = false));
        _ = task.ContinueWith(_ => Dispatcher.UIThread.Post(() => frame.Continue = false),
            CancellationToken.None, TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
        Dispatcher.UIThread.PushFrame(frame);
        task.WaitAsync(timeout.Token).GetAwaiter().GetResult();
    }

    private sealed class TestRecorder : IAudioRecorder
    {
        public IReadOnlyList<Microphone> ListMicrophones() => [new("test", "Test microphone")];

        public async Task<int> RecordAsync(string? deviceId, byte[] pcm, IProgress<double> peak,
            CancellationToken stop, CancellationToken cancel)
        {
            using var stopped = CancellationTokenSource.CreateLinkedTokenSource(stop, cancel);
            try { await Task.Delay(Timeout.InfiniteTimeSpan, stopped.Token); }
            catch (OperationCanceledException) when (stop.IsCancellationRequested && !cancel.IsCancellationRequested) { }
            return 2;
        }
    }

    private sealed class TestTranscriber : ISpeechTranscriber
    {
        public Task<string> TranscribeAsync(ReadOnlyMemory<byte> pcm, string language, CancellationToken cancellationToken) =>
            Task.FromResult("Test transcript");
    }

    [DllImport("user32.dll", EntryPoint = "SendMessageW")]
    private static extern nint SendMessage(nint window, uint message, nint wParam, nint lParam);
}
