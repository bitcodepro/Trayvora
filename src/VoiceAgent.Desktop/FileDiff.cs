using System.Globalization;
using System.Text;

namespace VoiceAgent.Desktop;

/// <summary>A read-only comparison of a Git HEAD blob and the file currently on disk.</summary>
internal sealed record FileDiff(string Base, string Unified, string Before, string After)
{
    private const int MaxChars = 256_000;
    private const long MaxComparison = 2_000_000;
    private readonly record struct Line(string Text, bool Terminated);
    private readonly record struct Row(char Kind, Line Line);

    internal static async Task<FileDiff> ReadAsync(string path, string? workspace, CancellationToken cancellationToken, bool allowUnknown = false)
    {
        // Recheck the linked path just before reading. Resolve a missing path for deleted tracked files.
        path = FilePreview.ResolvePath(path, mustExist: false, allowUnknown, workspace ?? Path.GetDirectoryName(path));
        var directory = LocalActions.Workspace(workspace ?? Path.GetDirectoryName(path)!);
        var git = LocalActions.GitExecutable();
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        limit.CancelAfter(TimeSpan.FromSeconds(8));
        var ct = limit.Token;
        var root = await LocalActions.RunGitWithLimitAsync(git, directory, ct, 32_768, "rev-parse", "--show-toplevel")
            ?? throw new IOException("This file is outside a Git repository.");
        root = LocalActions.Workspace(root);
        path = FilePreview.ResolvePath(path, mustExist: false, allowUnknown, workspace ?? directory);
        var relative = Path.GetRelativePath(root, path).Replace('\\', '/');
        if (relative == ".." || relative.StartsWith("../", StringComparison.Ordinal) || Path.IsPathRooted(relative))
            throw new IOException("This file is outside the Git repository.");

        // Pin the base to a commit so it remains consistent if another process switches branches.
        var head = await LocalActions.RunGitWithLimitAsync(git, root, ct, 128, "rev-parse", "--verify", "HEAD");
        string? before = null;
        if (head is not null)
        {
            var reference = head + ":" + relative;
            var type = await LocalActions.RunGitWithLimitAsync(git, root, ct, 128, "cat-file", "-t", reference);
            if (type is not null && type != "blob") throw new IOException("This Git entry is not a file.");
            if (type == "blob")
            {
                var size = await LocalActions.RunGitWithLimitAsync(git, root, ct, 128, "cat-file", "-s", reference);
                if (!long.TryParse(size, NumberStyles.None, CultureInfo.InvariantCulture, out var bytes) || bytes >= MaxChars)
                    throw new IOException("Diffs support files smaller than 250 KiB.");
                before = await LocalActions.RunGitWithLimitAsync(git, root, ct, MaxChars, false, "cat-file", "blob", reference)
                    ?? throw new IOException("Git could not read the base file.");
            }
        }

        cancellationToken.ThrowIfCancellationRequested();
        path = FilePreview.ResolvePath(path, mustExist: false, allowUnknown, workspace ?? directory);
        var after = await ReadDiskAsync(path, ct);
        if (before is null && after is null) throw new IOException("The file is missing from disk and from the Git base.");
        return await Task.Run(() => Build(relative, head is null ? "empty repository" : "HEAD " + head[..Math.Min(head.Length, 8)],
            before, after), ct);
    }

    private static async Task<string?> ReadDiskAsync(string path, CancellationToken ct)
    {
        try
        {
            using var file = FilePreview.OpenRead(path, asynchronous: true);
            if (file.Length >= MaxChars) throw new IOException("Diffs support files smaller than 250 KiB.");
            using var reader = new StreamReader(file);
            var content = new char[MaxChars];
            var length = await reader.ReadBlockAsync(content.AsMemory(), ct);
            if (length == content.Length) throw new IOException("Diffs support files smaller than 250 KiB.");
            return new string(content, 0, length);
        }
        catch (Exception error) when (error is FileNotFoundException or DirectoryNotFoundException) { return null; }
    }

    internal static FileDiff Build(string path, string basis, string? before, string? after)
    {
        if (before?.Contains('\0') == true || after?.Contains('\0') == true)
            throw new IOException("Diffs are available for text files.");

        var old = Lines(before);
        var current = Lines(after);
        if (old.Length > 10_000 || current.Length > 10_000) throw new IOException("Diffs support up to 10,000 lines per version.");
        var rows = Compare(old, current);
        var changes = Enumerable.Range(0, rows.Count).Where(i => rows[i].Kind != ' ').ToArray();
        if (changes.Length == 0 && (before is null) == (after is null))
            return new FileDiff(basis, "No changes.", "", "");

        var header = new StringBuilder();
        if (before is null) header.AppendLine("new file");
        if (after is null) header.AppendLine("deleted file");
        header.Append("--- ").AppendLine(before is null ? "/dev/null" : "a/" + path);
        header.Append("+++ ").AppendLine(after is null ? "/dev/null" : "b/" + path);

        var left = new StringBuilder();
        var right = new StringBuilder();
        var oldLine = 0;
        var newLine = 0;
        var pos = 0;
        for (var i = 0; i < changes.Length; i++)
        {
            const int context = 3;
            var first = Math.Max(0, changes[i] - context);
            while (i + 1 < changes.Length && changes[i + 1] - changes[i] <= 2 * context + 1) i++;
            var end = Math.Min(rows.Count, changes[i] + context + 1);
            for (; pos < first; pos++) { oldLine++; newLine++; }

            var oldCount = 0;
            var newCount = 0;
            for (var row = first; row < end; row++)
            {
                if (rows[row].Kind != '+') oldCount++;
                if (rows[row].Kind != '-') newCount++;
            }
            var hunk = $"@@ -{oldLine + (oldCount > 0 ? 1 : 0)},{oldCount} +{newLine + (newCount > 0 ? 1 : 0)},{newCount} @@";
            header.AppendLine(hunk);
            if (first != 0) { left.AppendLine(hunk); right.AppendLine(hunk); }
            for (; pos < end; pos++)
            {
                var row = rows[pos];
                header.Append(row.Kind).AppendLine(row.Line.Text);
                if (!row.Line.Terminated) header.AppendLine("\\ No newline at end of file");
                if (row.Kind == ' ')
                {
                    WriteNumbered(left, ++oldLine, ' ', row.Line.Text);
                    WriteNumbered(right, ++newLine, ' ', row.Line.Text);
                    continue;
                }

                // Align a run of removals with its additions so both sides scroll through the same hunk.
                var deleted = new List<Line>();
                var added = new List<Line>();
                for (; pos < end && rows[pos].Kind != ' '; pos++)
                {
                    row = rows[pos];
                    if (row.Kind == '-') deleted.Add(row.Line); else added.Add(row.Line);
                    if (deleted.Count + added.Count == 1) continue; // first row already appended above
                    header.Append(row.Kind).AppendLine(row.Line.Text);
                    if (!row.Line.Terminated) header.AppendLine("\\ No newline at end of file");
                }
                pos--;
                for (var j = 0; j < Math.Max(deleted.Count, added.Count); j++)
                {
                    if (j < deleted.Count) WriteNumbered(left, ++oldLine, '-', deleted[j].Text); else left.AppendLine();
                    if (j < added.Count) WriteNumbered(right, ++newLine, '+', added[j].Text); else right.AppendLine();
                }
            }
        }

        return new FileDiff(basis, header.ToString().TrimEnd('\r', '\n'), left.ToString(), right.ToString());
    }

    private const int LineNumberWidth = 5;
    private const string NumberSeparator = "  ";
    private static void WriteNumbered(StringBuilder output, int number, char mark, string text) =>
        output.Append(number.ToString(CultureInfo.InvariantCulture).PadLeft(LineNumberWidth)).Append(NumberSeparator).Append(mark).Append(' ').AppendLine(text);

    internal static char SplitMarker(string row)
    {
        var offset = LineNumberWidth + NumberSeparator.Length;
        return row.Length > offset ? row[offset] : ' ';
    }

    private static Line[] Lines(string? content)
    {
        if (string.IsNullOrEmpty(content)) return [];
        var lines = content.Split('\n');
        var last = lines.Length - 1;
        var count = lines[^1].Length == 0 ? last : lines.Length;
        var result = new Line[count];
        for (var i = 0; i < count; i++) result[i] = new Line(i < last ? lines[i].TrimEnd('\r') : lines[i], i < last);
        return result;
    }

    private static List<Row> Compare(Line[] before, Line[] after)
    {
        var rows = new List<Row>(Math.Max(before.Length, after.Length));
        var first = 0;
        while (first < before.Length && first < after.Length && before[first] == after[first])
            rows.Add(new Row(' ', before[first++]));

        var oldEnd = before.Length;
        var newEnd = after.Length;
        while (oldEnd > first && newEnd > first && before[oldEnd - 1] == after[newEnd - 1])
        { oldEnd--; newEnd--; }

        var oldCount = oldEnd - first;
        var newCount = newEnd - first;
        if (oldCount == 0 || newCount == 0 || (long)oldCount * newCount > MaxComparison)
        {
            for (var i = first; i < oldEnd; i++) rows.Add(new Row('-', before[i]));
            for (var i = first; i < newEnd; i++) rows.Add(new Row('+', after[i]));
        }
        else
        {
            var matches = new int[oldCount + 1, newCount + 1];
            for (var i = oldCount - 1; i >= 0; i--)
                for (var j = newCount - 1; j >= 0; j--)
                    matches[i, j] = before[first + i] == after[first + j] ? 1 + matches[i + 1, j + 1]
                        : Math.Max(matches[i + 1, j], matches[i, j + 1]);

            var iOld = 0;
            var iNew = 0;
            while (iOld < oldCount || iNew < newCount)
            {
                if (iOld < oldCount && iNew < newCount && before[first + iOld] == after[first + iNew])
                { rows.Add(new Row(' ', before[first + iOld++])); iNew++; }
                else if (iOld < oldCount && (iNew == newCount || matches[iOld + 1, iNew] >= matches[iOld, iNew + 1]))
                    rows.Add(new Row('-', before[first + iOld++]));
                else rows.Add(new Row('+', after[first + iNew++]));
            }
        }

        for (var i = oldEnd; i < before.Length; i++) rows.Add(new Row(' ', before[i]));
        return rows;
    }
}
