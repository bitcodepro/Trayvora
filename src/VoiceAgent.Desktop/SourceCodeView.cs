using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Styling;
using AvaloniaEdit;
using AvaloniaEdit.Document;
using AvaloniaEdit.Editing;
using AvaloniaEdit.Folding;
using AvaloniaEdit.Rendering;
using AvaloniaEdit.TextMate;
using TextMateSharp.Grammars;

namespace VoiceAgent.Desktop;

internal sealed class SourceCodeView : TextEditor, IDisposable
{
    internal static readonly Uri StylesUri = new("avares://AvaloniaEdit/Themes/Fluent/AvaloniaEdit.xaml");
    private TextMate.Installation? _syntax;
    private FoldingManager? _folding;
    private readonly CommonColorizer _common = new();
    private readonly SourceLineMargin _lineNumbers = new();
    private bool _disposed;

    public SourceCodeView()
    {
        IsReadOnly = true;
        Background = TrayvoraTheme.RoleBrush("code-bg");
        Restyle();
        AttachedToVisualTree += (_, _) => { Appearance.Changed += Restyle; Restyle(); };
        DetachedFromVisualTree += (_, _) => Appearance.Changed -= Restyle;
        WordWrap = false;
        TextArea.LeftMargins.Insert(0, _lineNumbers);
        TextArea.TextView.Options.HighlightCurrentLine = true;
        TextArea.SelectionBrush = TrayvoraTheme.AccentSoft;
        TextArea.SelectionForeground = TrayvoraTheme.Text;
        ActualThemeVariantChanged += (_, _) =>
        {
            _syntax?.SetTheme(SourceSyntax.Grammars.LoadTheme(ColorTheme));
            TextArea.TextView.Redraw();
        };
    }

    private void Restyle()
    {
        var look = Appearance.Look("code");
        FontFamily = Appearance.CodeFont;
        FontSize = look.Size ?? 13;
        Foreground = look.Color is null ? TrayvoraTheme.RoleBrush("code-text") : Appearance.Brush(look);
    }

    protected override Type StyleKeyOverride => typeof(TextEditor);

    private ThemeName ColorTheme => ActualThemeVariant == ThemeVariant.Light ? ThemeName.LightPlus : ThemeName.DarkPlus;

    internal void ShowPage(string text, int firstLine, string? language, IReadOnlyList<NewFolding> folds)
    {
        ClearDocument();
        _lineNumbers.FirstLine = firstLine;
        Document = new TextDocument(text);
        if (SourceSyntax.Grammars.GetScopeByLanguageId(language ?? "") is { } scope)
        {
            _syntax = this.InstallTextMate(SourceSyntax.Grammars, exceptionHandler: error => ErrorLog.Write(error, "Source highlighting"));
            _syntax.SetTheme(SourceSyntax.Grammars.LoadTheme(ColorTheme));
            _syntax.SetGrammar(scope);
        }
        else TextArea.TextView.LineTransformers.Add(_common);
        if (folds.Count > 0)
        {
            _folding = FoldingManager.Install(TextArea);
            _folding.UpdateFoldings(folds, -1);
        }
        ScrollToHome();
    }

    internal bool HasFolds => _folding is not null;
    internal IEnumerable<FoldingSection> Folds => _folding?.AllFoldings ?? [];

    internal void SelectLineRange(int start, int end)
    {
        if (_folding is not null)
            foreach (var fold in _folding.AllFoldings)
                if (fold.IsFolded && fold.StartOffset < end && fold.EndOffset > start) fold.IsFolded = false;
        Select(start, end - start);
        if (start == end) CaretOffset = start;
        ScrollToLine(Document.GetLineByOffset(start).LineNumber);
    }

    private void ClearDocument()
    {
        if (_folding is not null) FoldingManager.Uninstall(_folding);
        _folding = null;
        _syntax?.Dispose();
        _syntax = null;
        TextArea.TextView.LineTransformers.Remove(_common);
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        ClearDocument();
    }

    private sealed class CommonColorizer : DocumentColorizingTransformer
    {
        protected override void ColorizeLine(DocumentLine line)
        {
            var text = CurrentContext.Document.GetText(line);
            foreach (System.Text.RegularExpressions.Match match in SourceSyntax.CommonTokens().Matches(text))
            {
                var token = match.ValueSpan;
                var brush = !SourceSyntax.IsCommentOrString(token)
                    ? char.IsDigit(token[0]) ? TrayvoraTheme.Warning : TrayvoraTheme.Accent
                    : token[0] is '"' or '\'' ? TrayvoraTheme.Success : TrayvoraTheme.Faint;
                ChangeLinePart(line.Offset + match.Index, line.Offset + match.Index + match.Length,
                    element => element.TextRunProperties.SetForegroundBrush(brush));
            }
        }
    }

    private sealed class SourceLineMargin : LineNumberMargin
    {
        internal int FirstLine { get; set; } = 1;

        protected override Size MeasureOverride(Size availableSize)
        {
            MinWidthInDigits = (FirstLine + (Document?.LineCount ?? 1) - 1).ToString(CultureInfo.InvariantCulture).Length;
            var size = base.MeasureOverride(availableSize);
            return new Size(size.Width + 14, size.Height);
        }

        public override void Render(DrawingContext context)
        {
            if (TextView is not { VisualLinesValid: true } view) return;
            foreach (var line in view.VisualLines)
            {
                var number = (FirstLine + line.FirstDocumentLine.LineNumber - 1).ToString(CultureInfo.InvariantCulture);
                var label = new FormattedText(number, CultureInfo.InvariantCulture, FlowDirection.LeftToRight,
                    Typeface, EmSize, TrayvoraTheme.Faint);
                var top = line.GetTextLineVisualYPosition(line.TextLines[0], VisualYPosition.TextTop) - view.VerticalOffset;
                context.DrawText(label, new Point(Math.Max(2, Bounds.Width - 8 - label.Width), top));
            }
        }
    }
}
