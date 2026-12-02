using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Layout;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

internal static partial class Appearance
{
    internal static Control Card()
    {
        var variant = new ComboBox { ItemsSource = new[] { UiLanguage.T("Dark"), UiLanguage.T("Light") }, SelectedIndex = TrayvoraTheme.IsLight ? 1 : 0 };
        var activate = TrayvoraTheme.Chip("Use this theme");
        var feedback = TrayvoraTheme.Hint("");
        var paletteKeys = AppearanceProfile.ColorRoles.Keys.ToArray();
        var palette = new ComboBox
        {
            ItemsSource = paletteKeys.Select(key => System.Globalization.CultureInfo.InvariantCulture.TextInfo.ToTitleCase(key.Replace('-', ' '))).ToArray(),
            SelectedIndex = 0, MinWidth = 170,
        };
        var swatch = new Border { Height = 28, Width = 36, CornerRadius = new CornerRadius(5), BorderThickness = new Thickness(1), BorderBrush = TrayvoraTheme.Border };
        var color = new TextBox { PlaceholderText = "#RRGGBB", MaxLength = 7, Width = 112 };
        var clearColor = TrayvoraTheme.Chip("Default color");

        var role = new ComboBox { ItemsSource = AppearanceProfile.Roles.Select(item => UiLanguage.T(item.Label)).ToArray(), SelectedIndex = 0, MinWidth = 170 };
        var font = new TextBox { MaxLength = 100, Width = 195, PlaceholderText = "Default font" };
        var families = new ComboBox
        {
            ItemsSource = FontManager.Current.SystemFonts.Select(item => item.Name).Distinct().Order().ToArray(),
            PlaceholderText = "Installed fonts", MinWidth = 145,
        };
        var size = new NumericUpDown { Minimum = (decimal)MinSize, Maximum = (decimal)MaxSize, Increment = 0.5m, FormatString = "0.#", Width = 85 };
        var ink = new TextBox { PlaceholderText = "#RRGGBB", MaxLength = 7, Width = 112 };
        var clearText = TrayvoraTheme.Chip("Default typography");
        var sample = new TextBlock { Text = "The quick brown fox · Швидка руда лисиця", TextWrapping = TextWrapping.Wrap };
        var plain = new CheckBox { Content = "Plain text replies (continuous mouse selection)" };
        var busy = false;
        bool Light() => variant.SelectedIndex == 1;

        TrayvoraTheme.StyleControls(variant, palette, role, color, font, families, size, ink);
        var colorRow = new WrapPanel { ItemSpacing = 8, LineSpacing = 8, Children = { palette, color, swatch, ColorPicker(color), clearColor } };
        var typeRow = new WrapPanel { ItemSpacing = 8, LineSpacing = 8, Children = { font, families, size, ink, ColorPicker(ink), clearText } };
        var card = TrayvoraTheme.Card(
            TrayvoraTheme.Row(variant, activate),
            TrayvoraTheme.Heading("Colors"), colorRow,
            TrayvoraTheme.Heading("Typography"), role, typeRow, sample,
            plain, feedback);
        string SelectedColor() => paletteKeys[Math.Max(palette.SelectedIndex, 0)];
        (string Id, string Label, double Size) SelectedRole() => AppearanceProfile.Roles[Math.Max(role.SelectedIndex, 0)];

        void UpdateSample()
        {
            var light = Light();
            var roleLook = Current.Look(light, SelectedRole().Id);
            var foreground = roleLook.Color ?? Current.Theme(light).Colors?.GetValueOrDefault("text") ?? AppearanceProfile.DefaultColor("text", light);
            var background = Current.Theme(light).Colors?.GetValueOrDefault("surface") ?? AppearanceProfile.DefaultColor("surface", light);
            sample.FontFamily = SelectedRole().Id == "code"
                ? new FontFamily(roleLook.Font ?? "Cascadia Mono, Consolas, Courier New") : Font(roleLook);
            sample.FontSize = roleLook.Size ?? SelectedRole().Size;
            sample.Foreground = Avalonia.Media.Brush.Parse(foreground);
            sample.Background = Avalonia.Media.Brush.Parse(background);
        }

        void RefreshControls()
        {
            if (busy) return;
            busy = true;
            var light = Light();
            var theme = Current.Theme(light);
            var key = SelectedColor();
            color.Text = theme.Color(key) ?? AppearanceProfile.DefaultColor(key, light);
            swatch.Background = Avalonia.Media.Brush.Parse(color.Text);
            var look = Current.Look(light, SelectedRole().Id);
            font.Text = look.Font ?? "";
            families.SelectedIndex = -1;
            size.Value = (decimal)(look.Size ?? SelectedRole().Size);
            ink.Text = look.Color ?? "";
            plain.IsChecked = Current.PlainReplies;
            activate.IsEnabled = TrayvoraTheme.IsLight != light;
            UpdateSample();
            busy = false;
        }

        void Commit(Func<AppearanceOptions, AppearanceOptions> update)
        {
            if (busy) return;
            try
            {
                busy = true;
                Change(update);
                feedback.Text = "Saved.";
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { feedback.Text = "Could not save the theme."; }
            finally { busy = false; }
            UpdateSample();
        }

        void SetColor(string? value)
        {
            var light = Light();
            var key = SelectedColor();
            Commit(options =>
            {
                var theme = options.Theme(light);
                var colors = new Dictionary<string, string>(theme.Colors ?? [], StringComparer.Ordinal);
                if (value is null) colors.Remove(key); else colors[key] = value;
                return options.WithTheme(light, theme with { Colors = colors });
            });
            swatch.Background = Avalonia.Media.Brush.Parse(Current.Theme(light).Color(key) ?? AppearanceProfile.DefaultColor(key, light));
        }

        void SetText(Func<TextLook, TextLook> update)
        {
            var light = Light();
            var id = SelectedRole().Id;
            Commit(options =>
            {
                var theme = options.Theme(light);
                var text = new Dictionary<string, TextLook>(theme.Text ?? [], StringComparer.Ordinal)
                {
                    [id] = update(options.Look(light, id)),
                };
                return options.WithTheme(light, theme with { Text = text });
            });
        }

        variant.SelectionChanged += (_, _) => RefreshControls();
        palette.SelectionChanged += (_, _) => RefreshControls();
        role.SelectionChanged += (_, _) => RefreshControls();
        activate.Click += (_, _) =>
        {
            Commit(options => options with { ActiveTheme = Light() ? "light" : "dark" });
            RefreshControls();
        };
        color.PropertyChanged += (_, args) =>
        {
            if (args.Property == TextBox.TextProperty && !busy && ParseColor(color.Text) is not null) SetColor(color.Text);
        };
        clearColor.Click += (_, _) => { SetColor(null); RefreshControls(); };
        font.LostFocus += (_, _) =>
        {
            if (busy) return;
            var value = font.Text?.Trim();
            if (!string.IsNullOrEmpty(value) && !ValidFont(value)) { RefreshControls(); return; }
            if (Current.Look(Light(), SelectedRole().Id).Font != value)
                SetText(look => look with { Font = string.IsNullOrEmpty(value) ? null : value });
        };
        families.SelectionChanged += (_, _) =>
        {
            if (busy || families.SelectedItem is not string value) return;
            SetText(look => look with { Font = value });
            RefreshControls();
        };
        size.ValueChanged += (_, _) => { if (!busy && size.Value is { } value) SetText(look => look with { Size = (double)value }); };
        ink.PropertyChanged += (_, args) =>
        {
            if (args.Property == TextBox.TextProperty && !busy && (string.IsNullOrEmpty(ink.Text) || ParseColor(ink.Text) is not null))
                SetText(look => look with { Color = ink.Text });
        };
        clearText.Click += (_, _) => { SetText(_ => new()); RefreshControls(); };
        plain.IsCheckedChanged += (_, _) => { if (!busy) Commit(options => options with { PlainReplies = plain.IsChecked == true }); };
        card.AttachedToVisualTree += (_, _) => { Changed += RefreshControls; RefreshControls(); };
        card.DetachedFromVisualTree += (_, _) => Changed -= RefreshControls;
        RefreshControls();
        return card;
    }

    private static Button ColorPicker(TextBox target)
    {
        var pick = TrayvoraTheme.Chip("Pick color");
        var red = Channel();
        var green = Channel();
        var blue = Channel();
        var sample = new Border { Height = 32, CornerRadius = new CornerRadius(5) };
        var value = TrayvoraTheme.Hint("");
        var apply = TrayvoraTheme.Chip("Apply color");
        var flyout = new Flyout
        {
            Content = new StackPanel
            {
                Width = 235, Spacing = 8,
                Children = { TrayvoraTheme.Field("Red", red), TrayvoraTheme.Field("Green", green),
                    TrayvoraTheme.Field("Blue", blue), sample, value, apply },
            },
        };
        static Slider Channel() => new() { Minimum = 0, Maximum = 255, TickFrequency = 1, IsSnapToTickEnabled = true };
        void Preview()
        {
            var color = Avalonia.Media.Color.FromRgb((byte)red.Value, (byte)green.Value, (byte)blue.Value);
            sample.Background = new SolidColorBrush(color);
            value.Text = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
        }
        foreach (var slider in new[] { red, green, blue })
            slider.PropertyChanged += (_, args) => { if (args.Property == RangeBase.ValueProperty) Preview(); };
        flyout.Opening += (_, _) =>
        {
            var initial = ParseColor(target.Text) ?? Avalonia.Media.Colors.White;
            red.Value = initial.R;
            green.Value = initial.G;
            blue.Value = initial.B;
            Preview();
        };
        apply.Click += (_, _) => { target.Text = value.Text; flyout.Hide(); };
        pick.Flyout = flyout;
        return pick;
    }
}
