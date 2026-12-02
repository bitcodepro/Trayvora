using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed class FilePreviewTests
{
    [Fact]
    public void PreviewResolvesLiteralFilesAndRejectsEncodedNetworkAndOutsidePaths()
    {
        var temp = Directory.CreateTempSubdirectory("trayvora-preview-");
        try
        {
            var project = temp.CreateSubdirectory("project").FullName;
            var image = Path.Combine(project, "a%20#L9.png");
            File.WriteAllText(image, "test");
            Assert.Equal(image, FilePreview.Resolve(FilePreview.ReferenceForPath(image), project));
            Assert.Equal(image, FilePreview.ResolvePath(image, mustExist: true, project));
            Assert.False(FilePreview.IsReference("%2f%2fserver/share/a.png"));
            Assert.False(FilePreview.IsReference("https://example.invalid/a.png"));
            Assert.False(FilePreview.IsReference("file:///a.png"));
            Assert.False(FilePreview.IsReference("a.png%00"));
            Assert.Throws<IOException>(() => FilePreview.ResolvePath("../outside.png", mustExist: false, project));
            var deleted = Path.Combine(project, "removed", "file.cs");
            Assert.Equal(deleted, FilePreview.ResolvePath(deleted, mustExist: false, project));
            Assert.Throws<IOException>(() => FilePreview.ResolvePath(deleted, mustExist: true, project));
        }
        finally { temp.Delete(recursive: true); }
    }

    [Fact]
    public void UnifiedAndSplitUseTheSameNumberedHunks()
    {
        var intro = string.Join('\n', Enumerable.Range(1, 9).Select(i => $"line {i}")) + "\n";
        var before = "old\n" + intro + "gone";
        var after = "new\nadded\n" + intro + "present\n";
        var diff = FileDiff.Build("file.cs", "HEAD deadbeef", before, after);
        Assert.Contains("@@ -1,4 +1,5 @@", diff.Unified);
        Assert.Contains("@@ -8,4 +9,4 @@", diff.Unified);
        Assert.Contains("-gone", diff.Unified);
        Assert.Contains("\\ No newline at end of file", diff.Unified);
        Assert.Contains("+present", diff.Unified);
        Assert.Contains("    1  - old", diff.Before);
        Assert.Contains("    2  + added", diff.After);
        Assert.Equal(diff.Before.Split('\n').Length, diff.After.Split('\n').Length);
        Assert.DoesNotContain("line 5", diff.Unified);
    }

    [Fact]
    public void SparseEditsAcrossALargeFileKeepUnchangedLinesOutOfThePatchAndQuote()
    {
        var before = Enumerable.Range(1, 2000).Select(number => $"line {number}").ToArray();
        var after = before.ToList();
        after[39] = "first change";
        after[1940] = "second change";
        after.Insert(100, "inserted line");
        var diff = FileDiff.Build("file.cs", "HEAD deadbeef", string.Join('\n', before), string.Join('\n', after));
        var rows = diff.Unified.ReplaceLineEndings("\n").Split('\n');
        Assert.Equal(3, rows.Count(line => line.StartsWith("@@", StringComparison.Ordinal)));
        Assert.Equal(["-line 40", "-line 1941"], rows.Where(row => row.StartsWith('-') && !row.StartsWith("---", StringComparison.Ordinal)));
        Assert.Equal(["+first change", "+inserted line", "+second change"],
            rows.Where(row => row.StartsWith('+') && !row.StartsWith("+++", StringComparison.Ordinal)));
        Assert.DoesNotContain("line 1000", diff.Before);
        Assert.DoesNotContain("line 1000", diff.After);
        var quote = DiffComment.Capture("file.cs", "workspace", diff, "unified diff rows", diff.Unified, 0, 0).Quote;
        Assert.Contains("+second change", quote);
        Assert.DoesNotContain("line 1000", quote);
    }

    [Fact]
    public void AFullReplacementOfNineHundredLinesIsStillAvailable()
    {
        var before = string.Join('\n', Enumerable.Range(1, 900).Select(number => $"old {number}")) + "\n";
        var after = string.Join('\n', Enumerable.Range(1, 900).Select(number => $"new {number}")) + "\n";
        var diff = FileDiff.Build("file.cs", "HEAD deadbeef", before, after);
        var rows = diff.Unified.ReplaceLineEndings("\n").Split('\n');
        Assert.Contains("@@ -1,900 +1,900 @@", rows);
        Assert.Equal(900, rows.Count(row => row.StartsWith("-old ", StringComparison.Ordinal)));
        Assert.Equal(900, rows.Count(row => row.StartsWith("+new ", StringComparison.Ordinal)));
        Assert.Contains("  900  - old 900", diff.Before);
        Assert.Contains("  900  + new 900", diff.After);
    }

    [Fact]
    public void RawLineEndingChangesAreVisibleWithOrWithoutTextEdits()
    {
        var endingsOnly = FileDiff.Build("file.cs", "HEAD deadbeef", "one\n\nthree\n", "one\r\n\r\nthree\r\n");
        Assert.Contains("LF/CRLF endings differ on 3 matching source lines", endingsOnly.Unified);
        Assert.DoesNotContain("@@", endingsOnly.Unified);
        var withTextEdit = FileDiff.Build("file.cs", "HEAD deadbeef", "one\nold\nthree\n", "one\r\nnew\r\nthree\r\n");
        Assert.Contains("LF/CRLF endings differ on 2 matching source lines", withTextEdit.Unified);
        Assert.Contains("LF/CRLF endings differ on 2 matching source lines", withTextEdit.Before);
        Assert.Contains("LF/CRLF endings differ on 2 matching source lines", withTextEdit.After);
        Assert.Contains("-old", withTextEdit.Unified);
        Assert.Contains("+new", withTextEdit.Unified);
        Assert.DoesNotContain("-one", withTextEdit.Unified);
        Assert.Equal("No changes.", FileDiff.Build("file.cs", "HEAD deadbeef", "one\r\n", "one\r\n").Unified);
    }

    [Fact]
    public void AComparisonOverTheBudgetDoesNotFabricateAPatch()
    {
        var before = string.Join('\n', Enumerable.Range(1, 2000).Select(number => $"old {number}"));
        var after = string.Join('\n', Enumerable.Range(1, 2000).Select(number => $"new {number}"));
        var error = Assert.Throws<IOException>(() => FileDiff.Build("file.cs", "HEAD deadbeef", before, after));
        Assert.Contains("too complex to preview accurately", error.Message);
    }

    [Theory]
    [InlineData(null, "new\n", "new file", "--- /dev/null", "+++ b/file.cs", "@@ -0,0 +1,1 @@")]
    [InlineData("old\n", null, "deleted file", "--- a/file.cs", "+++ /dev/null", "@@ -1,1 +0,0 @@")]
    [InlineData(null, "", "new file", "--- /dev/null", "+++ b/file.cs", null)]
    public void DistinguishesAddedDeletedAndEmpty(string? before, string? after, string status, string oldHeader, string newHeader, string? hunk)
    {
        var diff = FileDiff.Build("file.cs", "HEAD deadbeef", before, after);
        Assert.Contains(status, diff.Unified);
        Assert.Contains(oldHeader, diff.Unified);
        Assert.Contains(newHeader, diff.Unified);
        if (hunk is not null) Assert.Contains(hunk, diff.Unified);
    }

    [Fact]
    public void DeletingARoomPreservesFilesBorrowedByAnotherDraft()
    {
        var temp = Directory.CreateTempSubdirectory("trayvora-media-");
        try
        {
            var store = new DiscussionStore(temp.FullName);
            var first = store.Create(null);
            var other = store.Create(null);
            var folder = Directory.CreateDirectory(Path.Combine(temp.FullName, "attachments", first.Id.ToString("N")));
            var borrowed = Path.Combine(folder.FullName, "borrowed.png");
            var orphan = Path.Combine(folder.FullName, "orphan.png");
            File.WriteAllText(borrowed, "borrowed");
            File.WriteAllText(orphan, "orphan");
            other.Draft = new DiscussionDraft("", [borrowed], DiscussionWindow.DiscussionTarget.Codex, false, false);
            store.Save(other);

            store.Delete(first.Id);

            Assert.True(File.Exists(borrowed));
            Assert.False(File.Exists(orphan));
            Assert.Single(store.Load());
        }
        finally { temp.Delete(recursive: true); }
    }
}
