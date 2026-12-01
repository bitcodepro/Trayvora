using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;

namespace VoiceAgent.Desktop;

internal static class LocalImageCard
{
    public static Button Create(string label, Func<Task<Bitmap?>> read, Action? open, bool compact = false)
    {
        var caption = new TextBlock
        {
            Text = label, MaxWidth = compact ? 160 : 240, TextTrimming = TextTrimming.CharacterEllipsis,
            FontSize = 12, VerticalAlignment = VerticalAlignment.Center,
        };
        var image = new Image
        {
            Width = compact ? 38 : 106, Height = compact ? 30 : 52, Stretch = Stretch.UniformToFill,
            HorizontalAlignment = HorizontalAlignment.Left, IsVisible = false,
        };
        var button = new Button
        {
            Padding = new Thickness(4),
            HorizontalAlignment = HorizontalAlignment.Left,
            Content = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                Spacing = 6, Children = { image, caption },
            },
        };
        TrayvoraTheme.StyleControls(button);
        button.CornerRadius = new CornerRadius(6);
        ToolTip.SetTip(button, open is null ? label : $"Open {label}");
        Avalonia.Automation.AutomationProperties.SetName(button, label);
        if (open is not null) button.Click += (_, _) => open();

        var generation = 0;
        Bitmap? loaded = null;
        var requested = false;
        button.EffectiveViewportChanged += async (_, args) =>
        {
            if (requested || !args.EffectiveViewport.Intersects(new Rect(button.Bounds.Size))) return;
            requested = true;
            var current = generation;
            var bitmap = await read();
            if (current != generation)
            {
                bitmap?.Dispose();
                return;
            }
            image.Source = loaded = bitmap;
            image.IsVisible = bitmap is not null;
        };
        button.DetachedFromVisualTree += (_, _) =>
        {
            generation++;
            requested = false;
            image.Source = null;
            image.IsVisible = false;
            loaded?.Dispose();
            loaded = null;
        };
        return button;
    }
}
