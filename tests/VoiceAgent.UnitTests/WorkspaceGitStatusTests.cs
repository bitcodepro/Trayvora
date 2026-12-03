using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed class WorkspaceGitStatusTests
{
    [Fact]
    public void NullTerminatedStatusPreservesPathsAndOnlyIncludesTheSelectedFolder()
    {
        var repo = Path.Combine(Path.GetTempPath(), "git-root");
        var workspace = Path.Combine(repo, "nested");
        var status = WorkspaceGitStatus.Parse(repo, workspace,
            " M nested/file with spaces.cs\0A  nested/Їжа.cs\0 D nested/removed/file.cs\0?? sibling.cs\0?? nested-sibling/file.cs\0?? ../escape.cs\0");

        Assert.Equal(3, status.Count);
        Assert.Equal(" M", status[Path.Combine(workspace, "file with spaces.cs")]);
        Assert.Equal("A ", status[Path.Combine(workspace, "Їжа.cs")]);
        Assert.Equal(" D", status[Path.Combine(workspace, "removed", "file.cs")]);
    }

    [Fact]
    public async Task StatusReadsNestedFilesWithoutUpdatingTheIndex()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-explorer-");
        var root = folder.FullName;
        try
        {
            await LocalActions.InitializeEmptyRepositoryAsync(root);
            var workspace = Directory.CreateDirectory(Path.Combine(root, "nested")).FullName;
            var tracked = Path.Combine(workspace, "file with spaces.txt");
            var untracked = Path.Combine(workspace, "Їжа.txt");
            File.WriteAllText(tracked, "tracked fixture");
            var git = LocalActions.GitExecutable();
            Assert.NotNull(await LocalActions.RunGitWithLimitAsync(git, root, CancellationToken.None, 2_048,
                "add", "--", "nested/file with spaces.txt"));
            var index = Path.Combine(root, ".git", "index");
            var before = File.ReadAllBytes(index);
            var timestamp = File.GetLastWriteTimeUtc(index);
            File.WriteAllText(tracked, "updated fixture is longer");
            File.WriteAllText(untracked, "new fixture");
            File.WriteAllText(Path.Combine(root, "outside.txt"), "excluded by the selected folder");

            var status = await WorkspaceGitStatus.ReadAsync(workspace, CancellationToken.None);

            Assert.Null(status.Detail);
            Assert.Equal(Path.Combine(root, ".git"), status.GitDirectory);
            Assert.Equal(2, status.Paths.Count);
            Assert.Equal("AM", status.Paths[tracked]);
            Assert.Equal("??", status.Paths[untracked]);
            Assert.Equal(before, File.ReadAllBytes(index));
            Assert.Equal(timestamp, File.GetLastWriteTimeUtc(index));
            Assert.False(File.Exists(index + ".lock"));

            Assert.NotNull(await LocalActions.RunGitWithLimitAsync(git, root, CancellationToken.None, 2_048,
                "config", "filter.fixture.clean", "fixture-not-installed"));
            var filtered = await WorkspaceGitStatus.ReadAsync(workspace, CancellationToken.None);
            Assert.Empty(filtered.Paths);
            Assert.Contains("external content filters", filtered.Detail);
        }
        finally
        {
            var path = Path.GetFullPath(root);
            Assert.StartsWith(Path.GetFullPath(Path.GetTempPath()), path, StringComparison.OrdinalIgnoreCase);
            var objects = Path.Combine(path, ".git", "objects");
            if (Directory.Exists(objects))
                foreach (var file in Directory.EnumerateFiles(objects, "*", SearchOption.AllDirectories))
                    File.SetAttributes(file, File.GetAttributes(file) & ~FileAttributes.ReadOnly);
            Directory.Delete(path, recursive: true);
        }
    }

    [Fact]
    public async Task ProjectInsideWorktreeIncludesModifiedFilesInASeparateCheckout()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-enclosing-git-");
        var root = folder.FullName;
        var nested = Path.Combine(root, "project", "checkout");
        try
        {
            await LocalActions.InitializeEmptyRepositoryAsync(root);
            Directory.CreateDirectory(nested);
            await LocalActions.InitializeEmptyRepositoryAsync(nested);
            var project = Path.GetDirectoryName(nested)!;
            var parentFile = Path.Combine(project, "parent.txt");
            var childFile = Path.Combine(nested, "tracked.txt");
            File.WriteAllText(parentFile, "parent change");
            File.WriteAllText(childFile, "original");
            var git = LocalActions.GitExecutable();
            Assert.NotNull(await LocalActions.RunGitWithLimitAsync(git, nested, CancellationToken.None, 2_048,
                "add", "--", "tracked.txt"));
            Assert.NotNull(await LocalActions.RunGitWithLimitAsync(git, nested, CancellationToken.None, 2_048,
                "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-m", "Fixture baseline"));
            File.WriteAllText(childFile, "changed inside nested checkout");
            File.WriteAllText(Path.Combine(root, "outside.txt"), "outside selected project");

            var (status, repositories) = await WorkspaceGitStatus.ReadProjectAsync(project, CancellationToken.None);

            Assert.Null(status.Detail);
            Assert.Equal(Path.Combine(root, ".git"), status.GitDirectory);
            Assert.Equal(2, status.Paths.Count);
            Assert.Equal("??", status.Paths[parentFile]);
            Assert.Equal(" M", status.Paths[childFile]);
            Assert.Equal(nested, Assert.Single(repositories).Value);
            Assert.Equal(childFile, Assert.Single(repositories).Key);
        }
        finally
        {
            var path = Path.GetFullPath(root);
            Assert.StartsWith(Path.GetFullPath(Path.GetTempPath()), path, StringComparison.OrdinalIgnoreCase);
            var objects = Path.Combine(nested, ".git", "objects");
            if (Directory.Exists(objects))
                foreach (var file in Directory.EnumerateFiles(objects, "*", SearchOption.AllDirectories))
                    File.SetAttributes(file, File.GetAttributes(file) & ~FileAttributes.ReadOnly);
            Directory.Delete(path, recursive: true);
        }
    }

    [Theory]
    [InlineData(".git", true)]
    [InlineData(".git\\INDEX", true)]
    [InlineData(".git/refs/heads/main", true)]
    [InlineData(".git/info/exclude", true)]
    [InlineData(".git/objects/12/abcd", false)]
    [InlineData(".git/index.lock", false)]
    [InlineData("src/File.cs", true)]
    public void WatcherOnlyRefreshesForWorkingFilesAndRelevantGitMetadata(string path, bool refresh) =>
        Assert.Equal(refresh, WorkspaceExplorer.IsRelevantChange(path));
}
