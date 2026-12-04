using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

internal static partial class Appearance
{
    internal static Control TypographyCard()
    {
        var areas = AppearanceProfile.Roles.Where(area => area.ShowInSettings).ToArray();
        var variant = new ComboBox
        {
            ItemsSource = new[] { UiLanguage.T("Dark"), UiLanguage.T("Light") },
            SelectedIndex = TrayvoraTheme.IsLight ? 1 : 0,
        };
        var list = new ListBox { ItemsSource = areas.Select(area => UiLanguage.T(area.Label)).ToArray(), SelectedIndex = 0 };
        AutomationProperties.SetName(list, "Typography area");

        var family = new TextBox { MaxLength = 100, PlaceholderText = "Default font" };
        var installed = new ComboBox
        {
            ItemsSource = FontManager.Current.SystemFonts.Select(item => item.Name).Distinct().Order().ToArray(),
            PlaceholderText = "Choose an installed font",
        };
        var size = new NumericUpDown { Minimum = (decimal)MinSize, Maximum = (decimal)MaxSize, Increment = .5m, FormatString = "0.#", Width = 94 };
        var ink = new TextBox { PlaceholderText = "#RRGGBB", MaxLength = 7, Width = 105 };
        AutomationProperties.SetName(family, "Font family");
        AutomationProperties.SetName(size, "Font size");
        AutomationProperties.SetName(ink, "Text color");
        var defaultFont = TrayvoraTheme.Chip("Reset font");
        var defaultSize = TrayvoraTheme.Chip("Reset size");
        var defaultInk = TrayvoraTheme.Chip("Reset color");
        var resetArea = TrayvoraTheme.Chip("Reset this area");
        var heading = TrayvoraTheme.Heading("");
        var scope = TrayvoraTheme.Hint("");
        var feedback = TrayvoraTheme.Hint("");
        var sample = new TextBlock
        {
            Text = "The quick brown fox · Швидка руда лисиця", TextWrapping = TextWrapping.Wrap, Classes = { "typography-sample" },
        };
        var preview = new Border { Child = sample, Padding = new Thickness(10), CornerRadius = new CornerRadius(7) };
        var plain = new CheckBox { Content = "Show replies as plain text by default" };

        TrayvoraTheme.StyleControls(variant, family, installed, size, ink);
        var fields = new StackPanel
        {
            Spacing = 9,
            Children =
            {
                heading, scope,
                TrayvoraTheme.Field("Font family", family),
                installed, defaultFont,
                TrayvoraTheme.Field("Font size", TrayvoraTheme.Wrap(size, defaultSize)),
                TrayvoraTheme.Field("Text color", TrayvoraTheme.Wrap(ink, ColorPicker(ink), defaultInk)),
                preview, resetArea, feedback,
            },
        };
        var content = new Grid { RowDefinitions = new RowDefinitions("Auto,Auto"), ColumnSpacing = 12, RowSpacing = 10 };
        content.ColumnDefinitions.Add(new ColumnDefinition(GridLength.Star));
        content.ColumnDefinitions.Add(new ColumnDefinition(new GridLength(0)));
        content.Children.AddRange([list, fields]);
        bool? wasWide = null;
        void ArrangeFields(double width)
        {
            var wide = width >= 438;
            if (wasWide == wide) return;
            wasWide = wide;
            content.ColumnDefinitions[0].Width = wide ? new GridLength(165) : GridLength.Star;
            content.ColumnDefinitions[1].Width = wide ? GridLength.Star : new GridLength(0);
            content.ColumnSpacing = wide ? 12 : 0;
            Grid.SetColumn(fields, wide ? 1 : 0);
            Grid.SetRow(fields, wide ? 0 : 1);
            list.MaxHeight = wide ? 415 : 146;
            list.VerticalAlignment = VerticalAlignment.Top;
        }
        ArrangeFields(0);
        content.SizeChanged += (_, args) => ArrangeFields(args.NewSize.Width);
        var card = TrayvoraTheme.Card(TrayvoraTheme.Field("Edit theme", variant), content, plain);
        var refreshing = false;
        bool Light() => variant.SelectedIndex == 1;
        AppearanceProfile.TypographyArea Area() => areas[Math.Max(0, list.SelectedIndex)];

        void ShowSample()
        {
            var area = Area();
            var light = Light();
            var look = Current.Look(light, area.Id);
            var theme = Current.Theme(light);
            var (textColor, surfaceColor) = area.Id switch
            {
                AppearanceProfile.Activity or "chat-details" or "labels" or "tooltips" => ("muted", "surface"),
                "sidebar" or "workspace" => ("rail-text", "workspace-rail"),
                "buttons" => ("button-text", "elevated"),
                "code" => ("code-text", "code-bg"),
                _ => ("text", "surface"),
            };
            sample.FontFamily = area.Id == "code" && look.Font is null
                ? new FontFamily("Cascadia Mono, Consolas, Courier New") : Font(look);
            sample.FontSize = look.Size ?? area.Size;
            sample.Foreground = Avalonia.Media.Brush.Parse(look.Color ?? theme.Color(textColor) ?? AppearanceProfile.DefaultColor(textColor, light));
            preview.Background = Avalonia.Media.Brush.Parse(theme.Color(surfaceColor) ?? AppearanceProfile.DefaultColor(surfaceColor, light));
            plain.IsVisible = area.Id == AppearanceProfile.Replies;
        }

        void RefreshControls()
        {
            if (refreshing) return;
            refreshing = true;
            try
            {
                var area = Area();
                var look = Current.Look(Light(), area.Id);
                var saved = Current.Overrides(Light(), area.Id);
                heading.Text = area.Label;
                scope.Text = area.Scope;
                family.Text = saved.Font ?? "";
                family.PlaceholderText = look.Font ?? "Default font";
                installed.SelectedItem = saved.Font;
                size.Value = (decimal)(look.Size ?? area.Size);
                ink.Text = saved.Color ?? "";
                ink.PlaceholderText = look.Color ?? "#RRGGBB";
                plain.IsChecked = Current.PlainReplies;
                ShowSample();
            }
            finally { refreshing = false; }
        }

        void Save(Func<AppearanceOptions, AppearanceOptions> update, bool reload = false)
        {
            if (refreshing) return;
            try
            {
                refreshing = true;
                Change(update);
                feedback.Text = "";
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                feedback.Text = "Could not save typography.";
            }
            finally { refreshing = false; }
            if (reload) RefreshControls();
            else ShowSample();
        }

        void Set(Func<TextLook, TextLook> update, bool reload = false)
        {
            var light = Light();
            var area = Area().Id;
            Save(options => options.WithLook(light, area, update(options.Overrides(light, area))), reload);
        }

        void CommitFamily()
        {
            if (refreshing) return;
            var name = family.Text?.Trim();
            var font = string.IsNullOrEmpty(name) ? null : name;
            if (font is not null && !ValidFont(font))
            {
                feedback.Text = "Enter a local font name or choose an installed font.";
                return;
            }
            if (Current.Overrides(Light(), Area().Id).Font != font) Set(look => look with { Font = font }, reload: true);
        }

        variant.SelectionChanged += (_, _) => RefreshControls();
        list.SelectionChanged += (_, _) => RefreshControls();
        family.LostFocus += (_, _) => CommitFamily();
        family.KeyDown += (_, args) => { if (args.Key == Key.Enter) { CommitFamily(); args.Handled = true; } };
        installed.SelectionChanged += (_, _) =>
        {
            if (!refreshing && installed.SelectedItem is string name) Set(look => look with { Font = name }, reload: true);
        };
        size.ValueChanged += (_, _) => { if (!refreshing && size.Value is { } value) Set(look => look with { Size = (double)value }); };
        ink.PropertyChanged += (_, args) =>
        {
            if (args.Property == TextBox.TextProperty && !refreshing && ParseColor(ink.Text) is not null)
                Set(look => look with { Color = ink.Text });
        };
        defaultFont.Click += (_, _) => Set(look => look with { Font = null }, reload: true);
        defaultSize.Click += (_, _) => Set(look => look with { Size = null }, reload: true);
        defaultInk.Click += (_, _) => Set(look => look with { Color = null }, reload: true);
        resetArea.Click += (_, _) => Set(_ => new TextLook(), reload: true);
        plain.IsCheckedChanged += (_, _) => Save(options => options with { PlainReplies = plain.IsChecked == true });
        card.AttachedToVisualTree += (_, _) => { Changed += RefreshControls; RefreshControls(); };
        card.DetachedFromVisualTree += (_, _) => Changed -= RefreshControls;
        RefreshControls();
        return card;
    }
}
