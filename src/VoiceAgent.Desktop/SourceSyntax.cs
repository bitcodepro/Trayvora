using System.Diagnostics;
using System.Text.RegularExpressions;
using AvaloniaEdit.Folding;
using TextMateSharp.Grammars;
using TextMateSharp.Registry;

namespace VoiceAgent.Desktop;

internal static partial class SourceSyntax
{
    internal static readonly RegistryOptions Grammars = new(ThemeName.DarkPlus);
    private static readonly HashSet<string> HtmlVoidTags = new(StringComparer.OrdinalIgnoreCase)
    {
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
    };

    internal static string? LanguageId(string path)
    {
        var extension = Path.GetExtension(path);
        return extension.ToLowerInvariant() switch
        {
            ".csproj" or ".fsproj" or ".vbproj" or ".props" or ".targets" or ".axaml" or ".slnx" => "xml",
            _ => Grammars.GetLanguageByExtension(extension)?.Id,
        };
    }

    // Quoted strings, comments, common keywords and numbers for otherwise unknown formats.
    [GeneratedRegex("""//.*|/\*.*?\*/|^\s*#.*|--.*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\b(?:abstract|async|await|bool|break|case|catch|class|const|continue|def|else|enum|export|extends|false|final|fn|for|from|function|if|implements|import|interface|internal|let|mod|namespace|new|null|override|package|private|protected|pub|public|return|static|string|struct|switch|throw|trait|true|try|type|use|using|var|void|while|yield)\b|\b(?:0[xX][0-9a-fA-F]+|\d+(?:\.\d+)?)\b""", RegexOptions.CultureInvariant | RegexOptions.NonBacktracking)]
    internal static partial Regex CommonTokens();

    [GeneratedRegex("""<!--[\s\S]*?(?:-->|\z)|<!\[CDATA\[[\s\S]*?(?:\]\]>|\z)|<(?<close>/)?(?<name>[\p{L}_][\w:.-]*)(?:[^<>'"]|"[^"]*"|'[^']*')*>""", RegexOptions.CultureInvariant | RegexOptions.NonBacktracking)]
    private static partial Regex Tags();

    [GeneratedRegex(@"\b(?:BEGIN|CASE|END)\b", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)]
    private static partial Regex SqlBlocks();

    [GeneratedRegex(@"^\s*(?:#|//\s*#?)\s*(?<end>end)?region\b", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)]
    private static partial Regex Regions();

    internal static List<NewFolding> Folds(string text, string? language, CancellationToken ct)
    {
        if (language is "html" or "xml") return MarkupFolds(text, language == "html", ct);

        var scope = Grammars.GetScopeByLanguageId(language ?? "");
        var grammar = scope is null ? null : new Registry(Grammars).LoadGrammar(scope);
        IStateStack? state = null;
        var result = new List<NewFolding>();
        var regionStack = new Stack<(int Start, int Line)>();
        var blockStack = new Stack<(char Kind, int Start, int Line)>();
        var indentation = new Stack<(int Width, int End)>();
        var indentLanguage = language is "python" or "yaml";
        var previousEnd = 0;
        var lineNumber = 0;
        var started = Stopwatch.GetTimestamp();

        for (var offset = 0; offset < text.Length; lineNumber++)
        {
            ct.ThrowIfCancellationRequested();
            if (lineNumber % 32 == 0 && Stopwatch.GetElapsedTime(started) > TimeSpan.FromSeconds(2)) break;
            var newline = text.IndexOf('\n', offset);
            var next = newline < 0 ? text.Length : newline + 1;
            var lineEnd = newline < 0 ? text.Length : newline;
            if (lineEnd > offset && text[lineEnd - 1] == '\r') lineEnd--;
            var line = text.AsMemory(offset, lineEnd - offset);
            var clean = MaskNonCode(line, grammar, ref state);
            var region = Regions().Match(line.ToString());
            if (region.Success)
            {
                if (!region.Groups["end"].Success) regionStack.Push((lineEnd, lineNumber));
                else if (regionStack.TryPop(out var open) && lineNumber > open.Line)
                    result.Add(new(open.Start, lineEnd) { Name = " … " });
            }

            var raw = line.Span.TrimStart();
            var docString = language == "python" && (raw.StartsWith("\"\"\"") || raw.StartsWith("'''"));
            if (indentLanguage && (!clean.AsSpan().Trim().IsEmpty || docString && previousEnd > 0 &&
                (indentation.Count == 0 || indentation.Peek().End == previousEnd)))
            {
                var width = 0;
                foreach (var ch in line.Span)
                {
                    if (ch == ' ') width++;
                    else if (ch == '\t') width += 8 - width % 8;
                    else break;
                }
                while (indentation.TryPeek(out var prior) && prior.Width >= width)
                {
                    indentation.Pop();
                    if (previousEnd > prior.End)
                        result.Add(new(prior.End, previousEnd) { Name = " … " });
                }
                indentation.Push((width, lineEnd));
                previousEnd = lineEnd;
            }
            else if (indentLanguage && !raw.IsEmpty && !raw.StartsWith("#")) previousEnd = lineEnd;

            if (language == "sql")
            {
                foreach (Match word in SqlBlocks().Matches(clean))
                    if (!word.Value.Equals("END", StringComparison.OrdinalIgnoreCase))
                        blockStack.Push(('s', offset + word.Index + word.Length, lineNumber));
                    else if (blockStack.TryPop(out var open) && lineNumber > open.Line)
                        result.Add(new(open.Start, offset + word.Index + word.Length) { Name = " … " });
            }
            else
            {
                for (var index = 0; index < clean.Length; index++)
                {
                    var ch = clean[index];
                    if (ch is '{' or '[' or '(') blockStack.Push((ch, offset + index + 1, lineNumber));
                    else
                    {
                        var expected = ch switch { '}' => '{', ']' => '[', ')' => '(', _ => '\0' };
                        if (expected == '\0' || !blockStack.TryPeek(out var open) || open.Kind != expected) continue;
                        blockStack.Pop();
                        if (lineNumber > open.Line)
                            result.Add(new(open.Start, offset + index) { Name = " … " });
                    }
                }
            }
            offset = next;
        }

        foreach (var prior in indentation)
            if (previousEnd > prior.End) result.Add(new(prior.End, previousEnd) { Name = " … " });
        return Ordered(result);
    }

    private static string MaskNonCode(ReadOnlyMemory<char> line, IGrammar? grammar, ref IStateStack? state)
    {
        if (grammar is null)
        {
            var plain = line.ToString();
            return CommonTokens().Replace(plain, match => IsCommentOrString(match.ValueSpan)
                ? new string(' ', match.Length) : match.Value);
        }

        var parsed = grammar.TokenizeLine(new LineText(line), state, TimeSpan.FromMilliseconds(40));
        state = parsed.RuleStack;
        var clean = line.ToArray();
        foreach (var token in parsed.Tokens)
        {
            if (token.StartIndex >= clean.Length || !token.Scopes.Any(scope =>
                    scope.StartsWith("comment", StringComparison.Ordinal) ||
                    scope.StartsWith("string", StringComparison.Ordinal))) continue;
            clean.AsSpan(token.StartIndex, Math.Min(token.EndIndex, clean.Length) - token.StartIndex).Fill(' ');
        }
        return new string(clean);
    }

    internal static bool IsCommentOrString(ReadOnlySpan<char> token) =>
        token[0] is '"' or '\'' || token.StartsWith("//") || token.StartsWith("/*") ||
        token.StartsWith("--") || token.TrimStart().StartsWith("#");

    private static List<NewFolding> MarkupFolds(string text, bool html, CancellationToken ct)
    {
        var result = new List<NewFolding>();
        var stack = new Stack<(string Name, int Start)>();
        var comparer = html ? StringComparer.OrdinalIgnoreCase : StringComparer.Ordinal;
        var openNames = new Dictionary<string, int>(comparer);
        foreach (Match tag in Tags().Matches(text))
        {
            ct.ThrowIfCancellationRequested();
            var name = tag.Groups["name"].Value;
            var end = tag.Index + tag.Length;
            if (name.Length == 0)
            {
                if (tag.ValueSpan.Contains('\n') && tag.ValueSpan.EndsWith("-->"))
                    result.Add(new(tag.Index + 4, end - 3) { Name = " … " });
                continue;
            }
            if (html && stack.TryPeek(out var raw) && (comparer.Equals(raw.Name, "script") || comparer.Equals(raw.Name, "style")) &&
                (!tag.Groups["close"].Success || !comparer.Equals(raw.Name, name))) continue;
            if (tag.Groups["close"].Success)
            {
                if (html && openNames.ContainsKey(name))
                    while (!comparer.Equals(stack.Peek().Name, name)) Pop();
                if (!stack.TryPeek(out var open) || !comparer.Equals(open.Name, name)) continue;
                Pop();
                if (text.AsSpan(open.Start, tag.Index - open.Start).Contains('\n'))
                    result.Add(new(open.Start, tag.Index) { Name = " … " });
            }
            else if (!tag.ValueSpan.EndsWith("/>") && !(html && HtmlVoidTags.Contains(name)))
            {
                stack.Push((name, end));
                openNames[name] = openNames.GetValueOrDefault(name) + 1;
            }
        }
        return Ordered(result);

        void Pop()
        {
            var tag = stack.Pop();
            if (openNames[tag.Name] == 1) openNames.Remove(tag.Name);
            else openNames[tag.Name]--;
        }
    }

    private static List<NewFolding> Ordered(List<NewFolding> folds) => folds
        .Where(fold => fold.EndOffset > fold.StartOffset)
        .OrderBy(fold => fold.StartOffset).ThenByDescending(fold => fold.EndOffset)
        .DistinctBy(fold => fold.StartOffset).ToList();
}
