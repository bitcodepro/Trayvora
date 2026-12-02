using System.ComponentModel;

namespace VoiceAgent.Desktop;

internal sealed record WorkspaceGitStatus(IReadOnlyDictionary<string, string> Paths, string? Detail = null, string? GitDirectory = null)
{
    private static readonly StringComparer PathComparer = OperatingSystem.IsWindows()
        ? StringComparer.OrdinalIgnoreCase : StringComparer.Ordinal;

    internal static async Task<WorkspaceGitStatus> ReadAsync(string workspace, CancellationToken cancellationToken)
    {
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        limit.CancelAfter(TimeSpan.FromSeconds(8));
        try
        {
            workspace = LocalActions.Workspace(workspace);
            if (!HasGitWorktree(workspace)) return Empty("This folder is outside a Git working tree.");
            var git = LocalActions.GitExecutable();
            var locations = await LocalActions.RunGitWithLimitAsync(git, workspace, limit.Token, 32_768, false,
                "rev-parse", "--show-toplevel", "--absolute-git-dir").ConfigureAwait(false);
            var lines = locations?.Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries);
            if (lines is not { Length: 2 }) return Empty("Git could not find a worktree for this folder.");
            var root = LocalActions.Workspace(lines[0]);
            var gitDirectory = LocalActions.Workspace(lines[1]);

            // Git may refresh tracked files using a repository-configured external conversion filter.
            // Only inspect working-tree status when this operation has no such filter to call.
            var filters = await LocalActions.RunGitWithLimitAsync(git, workspace, limit.Token, 32_768,
                "config", "--includes", "--name-only", "--get-regexp", @"^filter\..*\.(clean|process)$").ConfigureAwait(false);
            if (!string.IsNullOrEmpty(filters)) return Empty("Git status is unavailable for repositories with external content filters.", gitDirectory);

            var output = await LocalActions.RunGitWithLimitAsync(git, workspace, limit.Token, 512_000, false,
                "--literal-pathspecs", "status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames",
                "--ignore-submodules=dirty", "--", ".").ConfigureAwait(false);
            return output is null ? Empty("Git could not read the working tree status.", gitDirectory)
                : new(Parse(root, workspace, output), GitDirectory: gitDirectory);
        }
        catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
        {
            return Empty("Git status timed out. Try Refresh to check again.");
        }
        catch (IOException error)
        {
            return Empty(error.Message);
        }
        catch (Exception error) when (error is Win32Exception or UnauthorizedAccessException or ArgumentException)
        {
            return Empty("Git status is unavailable for this folder.");
        }
    }

    private static WorkspaceGitStatus Empty(string detail, string? gitDirectory = null) =>
        new(new Dictionary<string, string>(PathComparer), detail, gitDirectory);

    private static bool HasGitWorktree(string workspace)
    {
        for (var directory = new DirectoryInfo(workspace); directory is not null; directory = directory.Parent)
        {
            var marker = Path.Combine(directory.FullName, ".git");
            if (File.Exists(marker) || Directory.Exists(marker)) return true;
        }
        return false;
    }

    internal static IReadOnlyDictionary<string, string> Parse(string repository, string workspace, string output)
    {
        var changes = new Dictionary<string, string>(PathComparer);
        var prefix = Path.EndsInDirectorySeparator(workspace) ? workspace : workspace + Path.DirectorySeparatorChar;
        var comparison = OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
        foreach (var record in output.Split('\0', StringSplitOptions.RemoveEmptyEntries))
        {
            if (record.Length < 4 || record[2] != ' ') continue;
            var code = record[..2];
            var relative = record[3..].Replace('/', Path.DirectorySeparatorChar);
            if (Path.IsPathRooted(relative) || relative.Contains(':') || relative.Split(Path.DirectorySeparatorChar).Contains("..")) continue;
            var path = Path.GetFullPath(relative, repository);
            if (path.StartsWith(prefix, comparison)) changes[path] = code;
        }
        return changes;
    }
}
