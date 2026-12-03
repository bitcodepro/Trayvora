
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;

namespace VoiceAgent.Desktop;

internal sealed class ImagePreview : Border
{
    private readonly Image _image = new() { Stretch = Stretch.Uniform, RenderTransformOrigin = RelativePoint.TopLeft };
    private readonly TextBlock _scale = new() { VerticalAlignment = VerticalAlignment.Center, Foreground = TrayvoraTheme.Muted };
    private (IPointer Pointer, Point Start, Vector Origin)? _drag;
    private double _zoom = 1;
    private Vector _offset;

    public StackPanel Toolbar { get; }

    public ImagePreview()
    {
        Child = _image;
        Background = TrayvoraTheme.Background;
        CornerRadius = new CornerRadius(8);
        ClipToBounds = true;
        Focusable = true;
        PointerWheelChanged += (_, e) =>
        {
            if (e.Delta.Y == 0) return;
            ZoomAt(e.GetPosition(this), Math.Pow(1.2, e.Delta.Y));
            e.Handled = true;
        };
        PointerPressed += (_, e) =>
        {
            if (_zoom <= 1 || !e.GetCurrentPoint(this).Properties.IsLeftButtonPressed) return;
            _drag = (e.Pointer, e.GetPosition(this), _offset);
            e.Pointer.Capture(this);
            e.Handled = true;
        };
        PointerMoved += (_, e) =>
        {
            if (_drag is not { } drag || drag.Pointer != e.Pointer) return;
            _offset = drag.Origin + (e.GetPosition(this) - drag.Start);
            ApplyTransform();
            e.Handled = true;
        };
        PointerReleased += (_, e) =>
        {
            if (_drag?.Pointer != e.Pointer) return;
            e.Pointer.Capture(null);
            _drag = null;
            e.Handled = true;
        };
        PointerCaptureLost += (_, _) => _drag = null;
        SizeChanged += (_, _) => ApplyTransform();

        var less = ZoomButton("−", "Zoom out", () => ZoomAt(Center, 1 / 1.2));
        var more = ZoomButton("+", "Zoom in", () => ZoomAt(Center, 1.2));
        var fit = ZoomButton("Fit", "Fit image to view", Fit);
        Toolbar = TrayvoraTheme.Row(less, _scale, more, fit);
        ToolTip.SetTip(this, "Use the mouse wheel to zoom. Drag to move a zoomed image.");
        Fit();
    }

    private Point Center => new(Bounds.Width / 2, Bounds.Height / 2);

    public void ShowImage(IImage image)
    {
        _image.Source = image;
        Fit();
    }

    private void Fit()
    {
        _zoom = 1;
        _offset = default;
        ApplyTransform();
    }

    private void ZoomAt(Point anchor, double factor)
    {
        var zoom = Math.Clamp(_zoom * factor, 1, 8);
        var ratio = zoom / _zoom;
        var point = new Vector(anchor.X, anchor.Y);
        _offset = point + (_offset - point) * ratio;
        _zoom = zoom;
        ApplyTransform();
    }

    private void ApplyTransform()
    {
        _offset = new Vector(
            Math.Clamp(_offset.X, -Bounds.Width * (_zoom - 1), 0),
            Math.Clamp(_offset.Y, -Bounds.Height * (_zoom - 1), 0));
        _image.RenderTransform = new MatrixTransform(new Matrix(_zoom, 0, 0, _zoom, _offset.X, _offset.Y));
        _scale.Text = $"{_zoom * 100:0}%";
        Cursor = _zoom > 1 ? new Cursor(StandardCursorType.Hand) : null;
    }

    private static Button ZoomButton(string label, string name, Action action)
    {
        var button = new Button { Content = label, MinWidth = 32, MinHeight = 26, Padding = new Thickness(6, 2) };
        TrayvoraTheme.Ghost(button);
        Avalonia.Automation.AutomationProperties.SetName(button, name);
        ToolTip.SetTip(button, name);
        button.Click += (_, _) => action();
        return button;
    }
}
