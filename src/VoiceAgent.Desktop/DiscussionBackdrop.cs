using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

/// <summary>Decorative lighting behind the discussions navigation rail.</summary>
internal sealed class DiscussionBackdrop : Control
{
    private static readonly Geometry RailArc = Geometry.Parse("M -10,469 C 32,416 97,394 201,431");

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Appearance.Changed += InvalidateVisual;
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        Appearance.Changed -= InvalidateVisual;
        base.OnDetachedFromVisualTree(e);
    }

    public override void Render(DrawingContext context)
    {
        if (TrayvoraTheme.IsLight || Bounds.Width <= 0 || Bounds.Height <= 0) return;
        var blue = TrayvoraTheme.RoleColor("accent");
        using var clip = context.PushClip(new Rect(Bounds.Size));
        context.FillRectangle(Halo(blue, .43, .72, .72, .27, 43), new Rect(Bounds.Size));
        using var transform = context.PushTransform(Matrix.CreateScale(Bounds.Width / 200, Bounds.Height / 600));
        Curve(context, RailArc, blue, 99);
    }

    private static void Curve(DrawingContext context, Geometry geometry, Color color, byte alpha)
    {
        var highlight = new LinearGradientBrush
        {
            GradientStops =
            {
                new GradientStop(Tint(color, 0), 0),
                new GradientStop(Tint(color, alpha), .64),
                new GradientStop(Tint(color, 0), 1),
            },
        };
        context.DrawGeometry(null, new Pen(highlight, 1.35), geometry);
    }

    private static RadialGradientBrush Halo(Color color, double x, double y, double radiusX, double radiusY, byte alpha)
    {
        var center = new RelativePoint(x, y, RelativeUnit.Relative);
        return new RadialGradientBrush
        {
            Center = center,
            GradientOrigin = center,
            RadiusX = new RelativeScalar(radiusX, RelativeUnit.Relative),
            RadiusY = new RelativeScalar(radiusY, RelativeUnit.Relative),
            GradientStops = { new GradientStop(Tint(color, alpha), 0), new GradientStop(Tint(color, 0), 1) },
        };
    }

    private static Color Tint(Color color, byte alpha) => Color.FromArgb(alpha, color.R, color.G, color.B);
}
