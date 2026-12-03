
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Avalonia.Controls;
using Avalonia.Platform;
using Avalonia.Threading;
using Microsoft.Web.WebView2.Core;

namespace VoiceAgent.Desktop;

internal sealed class HtmlPreview : NativeControlHost
{
    private const int MaxHtmlBytes = 2 * 1024 * 1024;
    private const int MaxAssetBytes = 8 * 1024 * 1024;
    private const string Host = "trayvora-preview.invalid";
    private const string Page = "https://" + Host + "/index.html";
    private const string PrepareProfile = "Prepare browser profile";
    private const string Policy = "default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; "
        + "base-uri 'none'; frame-ancestors 'none'; form-action 'none'";
    private static readonly Dictionary<string, string> AssetTypes = new(StringComparer.OrdinalIgnoreCase)
    {
        [".css"] = "text/css", [".png"] = "image/png", [".jpg"] = "image/jpeg", [".jpeg"] = "image/jpeg",
        [".gif"] = "image/gif", [".webp"] = "image/webp", [".avif"] = "image/avif", [".bmp"] = "image/bmp",
        [".svg"] = "image/svg+xml", [".ico"] = "image/x-icon", [".woff"] = "font/woff", [".woff2"] = "font/woff2",
    };
    private readonly byte[] _document;
    private readonly string? _folder;
    private readonly Action<string> _status;
    private readonly Action _close;
    private IPlatformHandle? _host;
    private CoreWebView2Controller? _controller;

    public HtmlPreview(byte[] document, string? folder, Action<string> status, Action close)
    {
        _document = document;
        _folder = folder;
        _status = status;
        _close = close;
        SizeChanged += (_, _) => Dispatcher.UIThread.Post(UpdateBounds, DispatcherPriority.Render);
    }

    public static bool Supports(string path) =>
        Path.GetExtension(path) is { } extension && (extension.Equals(".html", StringComparison.OrdinalIgnoreCase)
            || extension.Equals(".htm", StringComparison.OrdinalIgnoreCase));

    internal static bool IsRuntimeAvailable()
    {
        try { return OperatingSystem.IsWindows() && !string.IsNullOrEmpty(CoreWebView2Environment.GetAvailableBrowserVersionString()); }
        catch (Exception error) when (error is WebView2RuntimeNotFoundException or DllNotFoundException or COMException) { return false; }
    }

    public static byte[] Read(string path) => ReadBytes(path, MaxHtmlBytes);

    public static byte[] Encode(string html)
    {
        if (Encoding.UTF8.GetByteCount(html) > MaxHtmlBytes) throw new IOException("HTML preview supports files up to 2 MiB.");
        return Encoding.UTF8.GetBytes(html);
    }

    private static byte[] ReadBytes(string path, int limit)
    {
        using var stream = FilePreview.OpenRead(path, stable: true);
        if (stream.Length > limit) throw new IOException($"HTML preview supports files up to {limit / (1024 * 1024)} MiB.");
        var data = new byte[(int)stream.Length];
        stream.ReadExactly(data);
        return data;
    }

    public static void OpenInBrowser(string path)
    {
        using var process = Process.Start(new ProcessStartInfo(new Uri(path).AbsoluteUri) { UseShellExecute = true });
    }

    public static string SaveSnippet(byte[] html)
    {
        var directory = Path.Combine(AppearanceProfile.Directory, "html-previews");
        Directory.CreateDirectory(directory);
        directory = LocalActions.Workspace(directory);
        var name = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(html)) + ".html";
        var path = Path.Combine(directory, name);
        if (!File.Exists(path))
        {
            using var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read);
            file.Write(html);
        }
        return FilePreview.ResolvePath(path, mustExist: true, directory);
    }

    protected override IPlatformHandle CreateNativeControlCore(IPlatformHandle parent)
    {
        if (!OperatingSystem.IsWindows()) return base.CreateNativeControlCore(parent);
        const uint style = 0x40000000 | 0x02000000 | 0x04000000; // Child, clip children and siblings.
        var hwnd = CreateWindowEx(0, "STATIC", "", style, 0, 0, 0, 0, parent.Handle, 0, 0, 0);
        if (hwnd == 0)
        {
            ReportFailure(new Win32Exception(Marshal.GetLastWin32Error()), "Create native host");
            return base.CreateNativeControlCore(parent);
        }
        var host = new PlatformHandle(hwnd, "HWND");
        _host = host;
        _ = InitializeAsync(host);
        return host;
    }

    private async Task InitializeAsync(IPlatformHandle host)
    {
        var stage = PrepareProfile;
        try
        {
            var profile = Path.Combine(AppearanceProfile.Directory, "html-preview-runtime");
            Directory.CreateDirectory(profile);
            profile = LocalActions.Workspace(profile);
            stage = "Create WebView2 environment";
            var environment = await CoreWebView2Environment.CreateAsync(userDataFolder: profile);
            if (!ReferenceEquals(_host, host)) return;
            stage = "Create WebView2 controller";
            var options = environment.CreateCoreWebView2ControllerOptions();
            options.IsInPrivateModeEnabled = true;
            var controller = await environment.CreateCoreWebView2ControllerAsync(host.Handle, options);
            if (!ReferenceEquals(_host, host)) { controller.Close(); return; }
            _controller = controller;
            stage = "Configure WebView2 preview";
            var web = controller.CoreWebView2;
            web.Settings.IsScriptEnabled = false;
            web.Settings.IsWebMessageEnabled = false;
            web.Settings.AreHostObjectsAllowed = false;
            web.Settings.AreDefaultScriptDialogsEnabled = false;
            web.Settings.AreDevToolsEnabled = false;
            web.Settings.AreDefaultContextMenusEnabled = false;
            web.Settings.AreBrowserAcceleratorKeysEnabled = false;
            var initialNavigation = true;
            web.NavigationStarting += (_, args) =>
            {
                args.Cancel = !initialNavigation || !string.Equals(args.Uri, Page, StringComparison.Ordinal);
                if (!args.Cancel) initialNavigation = false;
            };
            web.FrameNavigationStarting += (_, args) => args.Cancel = true;
            web.NewWindowRequested += (_, args) => args.Handled = true;
            web.DownloadStarting += (_, args) => args.Cancel = true;
            web.PermissionRequested += (_, args) => args.State = CoreWebView2PermissionState.Deny;
            web.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All, CoreWebView2WebResourceRequestSourceKinds.All);
            web.WebResourceRequested += (_, args) => Serve(environment, args);
            web.NavigationCompleted += (_, args) =>
            {
                if (ReferenceEquals(_host, host)) _status(args.IsSuccess ? "HTML preview" : "HTML preview could not render the page.");
            };
            controller.AcceleratorKeyPressed += (_, args) =>
            {
                if (args.VirtualKey != 27) return;
                args.Handled = true;
                Dispatcher.UIThread.Post(_close);
            };
            UpdateBounds();
            controller.IsVisible = true;
            web.Navigate(Page);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException or
            InvalidOperationException or COMException or WebView2RuntimeNotFoundException or DllNotFoundException)
        {
            if (!ReferenceEquals(_host, host)) return;
            _controller?.Close();
            _controller = null;
            ReportFailure(error, stage);
        }
    }

    private void ReportFailure(Exception error, string stage)
    {
        ErrorLog.WriteCode(error, "HTML preview", stage);
        _status(error switch
        {
            WebView2RuntimeNotFoundException => "HTML preview requires the Microsoft Edge WebView2 Runtime. Use Open in browser.",
            _ when stage == PrepareProfile => "Could not prepare the HTML preview profile. Check folder write access or use Open in browser.",
            _ => "Could not start the HTML preview. See Error log or use Open in browser.",
        });
    }

    private void Serve(CoreWebView2Environment environment, CoreWebView2WebResourceRequestedEventArgs args)
    {
        var resource = Resource(args.Request.Uri, args.Request.Method,
            args.ResourceContext is CoreWebView2WebResourceContext.Stylesheet or CoreWebView2WebResourceContext.Image or CoreWebView2WebResourceContext.Font);
        var headers = "Content-Security-Policy: " + Policy + "\r\nX-Content-Type-Options: nosniff\r\n";
        args.Response = resource is { } content
            ? environment.CreateWebResourceResponse(new MemoryStream(content.Bytes, writable: false), 200, "OK", headers + "Content-Type: " + content.Mime)
            : environment.CreateWebResourceResponse(null, 403, "Blocked", headers);
    }

    internal (byte[] Bytes, string Mime)? Resource(string address, string method, bool asset)
    {
        if (method != "GET" || !Uri.TryCreate(address, UriKind.Absolute, out var uri) || uri.Scheme != Uri.UriSchemeHttps
            || uri.Host != Host || !uri.IsDefaultPort || uri.UserInfo.Length != 0) return null;
        if (!asset)
            return address == Page ? (_document, "text/html; charset=utf-8") : null;
        if (_folder is null) return null;
        var path = Uri.UnescapeDataString(uri.AbsolutePath[1..]);
        if (!AssetTypes.TryGetValue(Path.GetExtension(path), out var mime)) return null;
        try
        {
            var file = FilePreview.ResolvePath(path, mustExist: true, allowUnknown: true, _folder);
            return (ReadBytes(file, MaxAssetBytes), mime);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException or NotSupportedException) { return null; }
    }

    private void UpdateBounds()
    {
        if (_controller is not { } controller || _host is not { } host || !GetClientRect(host.Handle, out var bounds)) return;
        controller.Bounds = new System.Drawing.Rectangle(0, 0, bounds.Right, bounds.Bottom);
        controller.NotifyParentWindowPositionChanged();
    }

    protected override void DestroyNativeControlCore(IPlatformHandle control)
    {
        if (ReferenceEquals(control, _host))
        {
            _host = null;
            _controller?.Close();
            _controller = null;
            DestroyWindow(control.Handle);
        }
        else base.DestroyNativeControlCore(control);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern nint CreateWindowEx(uint exStyle, string type, string title, uint style, int x, int y,
        int width, int height, nint parent, nint menu, nint instance, nint parameter);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DestroyWindow(nint hwnd);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetClientRect(nint hwnd, out Rect rectangle);
}
