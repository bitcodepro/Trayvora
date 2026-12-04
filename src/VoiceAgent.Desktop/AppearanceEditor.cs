using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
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

        var busy = false;
        bool Light() => variant.SelectedIndex == 1;

        TrayvoraTheme.StyleControls(variant, palette, color);
        var colorRow = TrayvoraTheme.Wrap(palette, color, swatch, ColorPicker(color), clearColor);
        var card = TrayvoraTheme.Card(
            TrayvoraTheme.Row(variant, activate),
            TrayvoraTheme.Heading("Colors"), colorRow, feedback);
        string SelectedColor() => paletteKeys[Math.Max(palette.SelectedIndex, 0)];

        void RefreshControls()
        {
            if (busy) return;
            busy = true;
            var light = Light();
            var theme = Current.Theme(light);
            var key = SelectedColor();
            color.Text = theme.Color(key) ?? AppearanceProfile.DefaultColor(key, light);
            swatch.Background = Avalonia.Media.Brush.Parse(color.Text);
            activate.IsEnabled = TrayvoraTheme.IsLight != light;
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
        }

        void SetColor(string? value)
        {
            var light = Light();
            var key = SelectedColor();
            Commit(options => options.WithTheme(light, options.Theme(light).WithColor(key, value)));
            swatch.Background = Avalonia.Media.Brush.Parse(Current.Theme(light).Color(key) ?? AppearanceProfile.DefaultColor(key, light));
        }

        variant.SelectionChanged += (_, _) => RefreshControls();
        palette.SelectionChanged += (_, _) => RefreshControls();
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
