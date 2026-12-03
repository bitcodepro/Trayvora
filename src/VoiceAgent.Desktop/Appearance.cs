using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Media;
using Avalonia.Styling;

namespace VoiceAgent.Desktop;

/// <summary>Font, size and colour of one kind of text; null means the built-in default.</summary>
internal sealed record TextLook(string? Font = null, double? Size = null, string? Color = null);

/// <summary>Text looks the user chose: chat replies, the text you type, and the interface (menus, buttons, labels).</summary>
internal sealed record AppearanceOptions(TextLook? Chat = null, TextLook? Input = null, TextLook? Interface = null, bool PlainReplies = false,
    ThemeLook? Dark = null, ThemeLook? Light = null, string? ActiveTheme = null)
{
    public TextLook ChatLook => Chat ?? new();
    public TextLook InputLook => Input ?? new();
    public TextLook InterfaceLook => Interface ?? new();
    internal ThemeLook Theme(bool light) => (light ? Light : Dark) ?? new();
    internal AppearanceOptions WithTheme(bool light, ThemeLook value) => light ? this with { Light = value } : this with { Dark = value };
    internal TextLook Look(bool light, string role)
    {
        var legacy = role switch
        {
            "chat" => ChatLook,
            "input" => InputLook,
            "interface" or "menus" or "dropdowns" or "headings" => InterfaceLook,
            _ => new TextLook(),
        };
        var chosen = Theme(light).Text?.GetValueOrDefault(role);
        return chosen ?? legacy;
    }
}

/// <summary>
/// The theme part of Settings: keeps settings\appearance.json and applies it to every open window at once.
/// </summary>
internal static partial class Appearance
{
    public const double MinSize = 10, MaxSize = 28;
    public const string DefaultFont = "Segoe UI Variable Text, Segoe UI, Inter";
    public const double DefaultChatSize = 14, DefaultInputSize = 14, DefaultInterfaceSize = 13.5;

    private static string? _directory;
    private static DateTime _writeTime;
    private static Avalonia.Threading.DispatcherTimer? _watch;
    private static Styles? _overrides;

    public static AppearanceOptions Current { get; private set; } = new();

    /// <summary>Raised after a change so text that sets its own size (chat replies) can redraw.</summary>
    public static event Action? Changed;

    public static void Load(string? settingsDirectory)
    {
        _watch?.Stop();
        _directory = settingsDirectory;
        var path = settingsDirectory is null ? null : AppearanceProfile.PathFor(settingsDirectory);
        _writeTime = path is null ? default : Stamp(path);
        Current = Read(path);
        TrayvoraTheme.ApplyAppearance(Current.ActiveTheme == "light" || Current.ActiveTheme is null && TrayvoraTheme.IsLight);
    }

    /// <summary>A missing, unreadable or damaged file gives the built-in look; it never stops Trayvora from starting.</summary>
    internal static AppearanceOptions Read(string? file)
    {
        try
        {
            return (file is null ? null : SettingsFile.Read<AppearanceOptions>(file)) is { } saved ? Clean(saved) : new();
        }
        catch (Exception error) when (error is System.Text.Json.JsonException or IOException or UnauthorizedAccessException or NotSupportedException or ArgumentException)
        {
            return new();
        }
    }

    public static void Save(AppearanceOptions options) => Change(_ => options);

    internal static void Change(Func<AppearanceOptions, AppearanceOptions> edit)
    {
        Current = _directory is { } directory ? AppearanceProfile.Update(directory, edit) : Clean(edit(Current));
        Refresh();
    }

    private static void Refresh()
    {
        TrayvoraTheme.ApplyAppearance(Current.ActiveTheme == "light" || Current.ActiveTheme is null && TrayvoraTheme.IsLight);
        ApplyEverywhere();
        Changed?.Invoke();
    }

    internal static void SelectTheme(bool light)
    {
        Change(options => options with { ActiveTheme = light ? "light" : "dark" });
    }

    /// <summary>Drops sizes outside the allowed range and colours that are not #RRGGBB.</summary>
    internal static AppearanceOptions Clean(AppearanceOptions options)
    {
        static TextLook? One(TextLook? look) => look is null ? null : new(
            !ValidFont(look.Font) ? null : look.Font!.Trim(),
            look.Size is >= MinSize and <= MaxSize ? Math.Round(look.Size.Value * 2) / 2 : null,
            ParseColor(look.Color) is null ? null : look.Color!.Trim().ToUpperInvariant());
        static ThemeLook? Theme(ThemeLook? saved)
        {
            if (saved is null) return null;
            var colors = saved.Colors?.Where(entry => AppearanceProfile.ColorRoles.ContainsKey(entry.Key) && ParseColor(entry.Value) is not null)
                .ToDictionary(entry => entry.Key, entry => entry.Value.ToUpperInvariant(), StringComparer.Ordinal);
            var text = saved.Text?.Where(entry => AppearanceProfile.Roles.Any(role => role.Id == entry.Key) && entry.Value is not null)
                .ToDictionary(entry => entry.Key, entry => One(entry.Value)!, StringComparer.Ordinal);
            return saved with { Colors = colors, Text = text };
        }
        return new(One(options.Chat), One(options.Input), One(options.Interface), options.PlainReplies,
            Theme(options.Dark), Theme(options.Light), options.ActiveTheme is "light" or "dark" ? options.ActiveTheme : null);
    }

    internal static bool ValidFont(string? value) => !string.IsNullOrWhiteSpace(value) && value.Length <= 100 &&
        !value.Any(ch => char.IsControl(ch) || ch is ':' or '/' or '\\' or '#') &&
        value.Split(',').All(name => !string.IsNullOrWhiteSpace(name));

    internal static TextLook Look(string role) => Current.Look(TrayvoraTheme.IsLight, role);

    internal static Color? ParseColor(string? hex) =>
        hex is { Length: 7 } && hex[0] == '#' && hex.Skip(1).All(Uri.IsHexDigit) && Avalonia.Media.Color.TryParse(hex, out var color) ? color : null;

    public static FontFamily Font(TextLook look) => new(look.Font ?? DefaultFont);
    public static IBrush Brush(TextLook look) => ParseColor(look.Color) is { } color ? new SolidColorBrush(color) : TrayvoraTheme.Text;
    public static double ChatSize => Look("chat").Size ?? DefaultChatSize;

    /// <summary>Called once with the application styles; later styles win in Avalonia, so these override the theme.</summary>
    public static void Install(Styles applicationStyles)
    {
        _overrides = [];
        applicationStyles.Add(_overrides);
        AreaTypography.Install();
        var resources = _overrides.Resources;
        resources["MenuFlyoutPresenterBackground"] = TrayvoraTheme.RoleBrush("menu-bg");
        resources["MenuFlyoutPresenterBorderBrush"] = TrayvoraTheme.Border;
        resources["MenuFlyoutItemBackgroundPointerOver"] = TrayvoraTheme.RoleBrush("menu-hover");
        resources["MenuFlyoutItemForeground"] = TrayvoraTheme.Text;
        resources["ComboBoxDropDownBackground"] = TrayvoraTheme.RoleBrush("dropdown-bg");
        resources["ComboBoxDropDownBorderBrush"] = TrayvoraTheme.Border;
        resources["ComboBoxItemBackgroundPointerOver"] = TrayvoraTheme.RoleBrush("dropdown-hover");
        resources["ComboBoxItemForeground"] = TrayvoraTheme.Text;
        Rebuild();
        _watch?.Stop();
        if (_directory is { } directory)
        {
            var path = AppearanceProfile.PathFor(directory);
            _watch = new Avalonia.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(750) };
            _watch.Tick += (_, _) =>
            {
                var stamp = Stamp(path);
                if (stamp == _writeTime) return;
                _writeTime = stamp;
                Current = Read(path);
                Refresh();
            };
            _watch.Start();
        }
    }

    private static DateTime Stamp(string path)
    {
        try { return File.GetLastWriteTimeUtc(path); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { return default; }
    }

    /// <summary>Window-wide interface font, size and colour.</summary>
    public static void Apply(Window window)
    {
        var look = Look("interface");
        window.FontFamily = Font(look);
        window.FontSize = look.Size ?? DefaultInterfaceSize;
        window.Foreground = Brush(look);
    }

    private static void ApplyEverywhere()
    {
        Rebuild();
        AreaTypography.Refresh();
        if (Avalonia.Application.Current?.ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
            foreach (var window in desktop.Windows) Apply(window);
    }

    internal static FontFamily CodeFont => new(Look("code").Font ?? "Cascadia Mono, Consolas, Courier New");

    private static void Rebuild()
    {
        if (_overrides is not { } styles) return;
        styles.Clear();
        var input = Look("input");
        // Same selectors as the theme's own TextBox styles (plain, .field, .bare) so these win for every box.
        foreach (var inputStyle in new Style[] { new(s => s.OfType<TextBox>()), new(s => s.OfType<TextBox>().Class("field")), new(s => s.OfType<TextBox>().Class("bare")) })
        {
            if (input.Font is not null) inputStyle.Setters.Add(new Setter(Avalonia.Controls.Primitives.TemplatedControl.FontFamilyProperty, Font(input)));
            if (input.Size is { } inputSize) inputStyle.Setters.Add(new Setter(Avalonia.Controls.Primitives.TemplatedControl.FontSizeProperty, inputSize));
            if (input.Color is not null) inputStyle.Setters.Add(new Setter(Avalonia.Controls.Primitives.TemplatedControl.ForegroundProperty, Brush(input)));
            if (inputStyle.Setters.Count > 0) styles.Add(inputStyle);
        }

        var chat = Look("chat");
        var chatStyle = new Style(s => s.OfType<MarkdownView>().Descendant().OfType<SelectableTextBlock>().Not(n => n.Class("code")));
        var userStyle = new Style(s => s.OfType<SelectableTextBlock>().Class("chat-text"));
        foreach (var style in new[] { chatStyle, userStyle })
        {
            if (chat.Font is not null) style.Setters.Add(new Setter(TextBlock.FontFamilyProperty, Font(chat)));
            if (chat.Color is not null) style.Setters.Add(new Setter(TextBlock.ForegroundProperty, Brush(chat)));
            if (style == userStyle)
            {
                var size = 1 + (chat.Size ?? DefaultChatSize);
                style.Setters.Add(new Setter(TextBlock.FontSizeProperty, size));
                style.Setters.Add(new Setter(TextBlock.LineHeightProperty, Math.Round(size * 1.47)));
            }
            if (style.Setters.Count > 0) styles.Add(style);
        }

        AddControl(s => s.OfType<MenuItem>(), Look("menus"));
        AddControl(s => s.OfType<ComboBox>(), Look("dropdowns"));
        AddControl(s => s.OfType<ComboBox>().Class("field"), Look("dropdowns"));
        AddControl(s => s.OfType<ComboBoxItem>(), Look("dropdowns"));
        AddControl(s => s.OfType<NumericUpDown>(), Look("input"));
        AddControl(s => s.OfType<SplitButton>(), Look("interface"));
        AddControl(s => s.OfType<TextBox>().Class("code"), Look("code"), CodeFont);
        AddControl(s => s.OfType<Button>().Class("surface"), Look("interface"));
        AddControl(s => s.OfType<Button>().Class("chip"), Look("interface"));

        var heading = Look("headings");
        var headingStyle = new Style(s => s.OfType<TextBlock>().Class("heading"));
        if (heading.Font is not null) headingStyle.Setters.Add(new Setter(TextBlock.FontFamilyProperty, Font(heading)));
        headingStyle.Setters.Add(new Setter(TextBlock.FontSizeProperty, heading.Size ?? 15));
        if (heading.Color is not null) headingStyle.Setters.Add(new Setter(TextBlock.ForegroundProperty, Brush(heading)));
        if (headingStyle.Setters.Count > 0) styles.Add(headingStyle);
        var code = Look("code");
        foreach (var style in new Style[] { new(s => s.OfType<TextBlock>().Class("code")), new(s => s.OfType<SelectableTextBlock>().Class("code")) })
        {
            style.Setters.Add(new Setter(TextBlock.FontFamilyProperty, CodeFont));
            if (code.Size is { } codeSize) style.Setters.Add(new Setter(TextBlock.FontSizeProperty, codeSize));
            if (code.Color is not null) style.Setters.Add(new Setter(TextBlock.ForegroundProperty, Brush(code)));
            styles.Add(style);
        }

        styles.Add(new Style(s => s.OfType<ContextMenu>())
        {
            Setters = { new Setter(ContextMenu.BackgroundProperty, TrayvoraTheme.RoleBrush("menu-bg")), new Setter(ContextMenu.BorderBrushProperty, TrayvoraTheme.Border) },
        });
        styles.Add(new Style(s => s.OfType<ComboBox>().Template().OfType<Border>().Name("PopupBorder"))
        {
            Setters = { new Setter(Border.BackgroundProperty, TrayvoraTheme.RoleBrush("dropdown-bg")), new Setter(Border.BorderBrushProperty, TrayvoraTheme.Border) },
        });

        void AddControl(Func<Selector?, Selector> selector, TextLook look, FontFamily? family = null)
        {
            var style = new Style(selector);
            if (family is not null || look.Font is not null) style.Setters.Add(new Setter(Avalonia.Controls.Primitives.TemplatedControl.FontFamilyProperty, family ?? Font(look)));
            if (look.Size is { } size) style.Setters.Add(new Setter(Avalonia.Controls.Primitives.TemplatedControl.FontSizeProperty, size));
            if (look.Color is not null) style.Setters.Add(new Setter(Avalonia.Controls.Primitives.TemplatedControl.ForegroundProperty, Brush(look)));
            if (style.Setters.Count > 0) styles.Add(style);
        }
    }
}
