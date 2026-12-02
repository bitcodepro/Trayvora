using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed class SourceSyntaxTests
{
    [Theory]
    [InlineData("sample.cs", "public class Example {\n void Run() {\n var text = \"}\";\n }\n}", 2)]
    [InlineData("sample.py", "class Example:\n    def run(self):\n        return 1\nprint(0)", 2)]
    [InlineData("sample.py", "def example():\n    \"\"\"Docstring only.\"\"\"\nprint(0)", 1)]
    [InlineData("sample.html", "<ul>\n<li>one\n<li>two\n</ul>", 1)]
    [InlineData("sample.rs", "fn main() {\n let text = r#\"}\"#;\n}", 1)]
    [InlineData("sample.js", "function run() {\n // }\n return 0;\n}", 1)]
    [InlineData("sample.ts", "interface Example {\n count: number;\n}", 1)]
    [InlineData("sample.css", "body {\n color: red;\n}", 1)]
    [InlineData("sample.html", "<div>\n <br>\n <p>\n   Hello\n </p>\n</div>", 2)]
    [InlineData("sample.xml", "<root>\n <!-- <not-an-element> -->\n <child a='>'>\n  hello\n </child>\n</root>", 2)]
    [InlineData("sample.yaml", "service:\n  ports:\n    - 42\nend: yes", 2)]
    [InlineData("sample.json", "{\n \"values\": [\n  \"}\"\n ]\n}", 2)]
    [InlineData("sample.sql", "BEGIN\n SELECT CASE WHEN 1=1 THEN 'END' ELSE 'no' END;\nEND", 1)]
    [InlineData("sample.unknown", "public class Mixed {\n static type value;\n}", 1)]
    public void FoldsKnownLanguageBlocksAndUnknownBraces(string path, string content, int expected)
    {
        var language = SourceSyntax.LanguageId(path);
        Assert.Equal(path.EndsWith(".unknown", StringComparison.Ordinal), language is null);
        var folds = SourceSyntax.Folds(content, language, CancellationToken.None);
        Assert.Equal(expected, folds.Count);
        Assert.All(folds, fold => Assert.Contains('\n', content[fold.StartOffset..fold.EndOffset]));
    }

    [Fact]
    public void FallbackRecognizesCommonKeywordsOutsideStringsAndComments()
    {
        var tokens = SourceSyntax.CommonTokens().Matches("public static class File { \"return\" } // private")
            .Where(match => !SourceSyntax.IsCommentOrString(match.ValueSpan)).Select(match => match.Value);
        Assert.Equal(["public", "static", "class"], tokens);
    }

    [Fact]
    public void RequestedLineInALargeFileKeepsItsAbsoluteNumberAndRawExcerpt()
    {
        var folder = Directory.CreateTempSubdirectory("trayvora-source-");
        try
        {
            var path = Path.Combine(folder.FullName, "large.unknown");
            File.WriteAllLines(path, Enumerable.Range(1, 17_000).Select(n => $"line {n}"));
            Assert.Equal(path, FilePreview.ResolvePath(path, true, true, folder.FullName));
            Assert.Throws<IOException>(() => FilePreview.ResolvePath(path, true, folder.FullName));
            var page = FilePreview.ReadSource(path, 16_000, 16_001, CancellationToken.None);
            Assert.True(page.Paged);
            Assert.Equal(15_965, page.FirstLine);
            Assert.Equal("line 16000\nline 16001", page.Text[page.Start..page.End]);
        }
        finally { folder.Delete(recursive: true); }
    }
}
