using System.Runtime.CompilerServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Data;
using Avalonia.Interactivity;
using Avalonia.LogicalTree;
using Avalonia.Media;
using Avalonia.VisualTree;

namespace VoiceAgent.Desktop;

/// <summary>Applies explicit typography choices to controls with hard-coded defaults, and restores those defaults on reset.</summary>
internal static class AreaTypography
{
    private sealed class Applied
    {
        public IDisposable? Font;
        public IDisposable? Size;
        public IDisposable? Color;

        public void Reset()
        {
            Font?.Dispose();
            Size?.Dispose();
            Color?.Dispose();
            Font = Size = Color = null;
        }
    }

    private static readonly ConditionalWeakTable<Control, Applied> Controls = new();
    private static bool _installed;

    internal static void Install()
    {
        if (_installed) return;
        _installed = true;
        Control.LoadedEvent.AddClassHandler<Control>((control, args) =>
        {
            if (ReferenceEquals(args.Source, control) && control is TextBlock or TemplatedControl)
                Apply(control, Controls.GetValue(control, static _ => new Applied()));
        });
    }

    internal static void Refresh()
    {
        foreach (var (control, applied) in Controls)
            if (control.IsAttachedToVisualTree()) Apply(control, applied);
    }

    private static void Apply(Control control, Applied applied)
    {
        applied.Reset();
        if (Role(control) is not { } role) return;
        var look = Appearance.Look(role);
        if (look.Font is null && look.Size is null && look.Color is null) return;
        if (control is TextBlock text)
            Set(text, TextBlock.FontFamilyProperty, TextBlock.FontSizeProperty, TextBlock.ForegroundProperty);
        else if (control is TemplatedControl templated)
            Set(templated, TemplatedControl.FontFamilyProperty, TemplatedControl.FontSizeProperty, TemplatedControl.ForegroundProperty);

        void Set(Control target, StyledProperty<FontFamily> family, StyledProperty<double> size, StyledProperty<IBrush?> foreground)
        {
            if (look.Font is not null) applied.Font = target.SetValue(family, Appearance.Font(look), BindingPriority.Animation);
            if (look.Size is { } value) applied.Size = target.SetValue(size, value, BindingPriority.Animation);
            if (look.Color is not null) applied.Color = target.SetValue(foreground, Appearance.Brush(look), BindingPriority.Animation);
        }
    }

    private static string? Role(Control control)
    {
        if (control is TextBlock text && (text.FontFamily.Name.Contains("Segoe Fluent Icons", StringComparison.Ordinal) ||
            text.FontFamily.Name.Contains("Segoe MDL2 Assets", StringComparison.Ordinal))) return null;
        if (control.Classes.Contains("code")) return "code";

        var lineage = control.GetLogicalAncestors().OfType<Control>().Concat(control.GetVisualAncestors().OfType<Control>()).Prepend(control).ToArray();
        if (lineage.Any(item => item is ToolTip)) return "tooltips";
        if (lineage.Any(item => item is MenuItem or ContextMenu or MenuFlyoutPresenter)) return "menus";
        if (lineage.Any(item => item is ComboBox or ComboBoxItem)) return "dropdowns";
        if (lineage.Any(item => item.Classes.Contains("appearance-tabs"))) return "tabs";
        if (control is TextBox or NumericUpDown) return "input";
        if (lineage.Any(item => item.Classes.Contains("appearance-sidebar") || item.Classes.Contains("discussion-sidebar"))) return "sidebar";
        if (lineage.Any(item => item is WorkspaceExplorer || item.Classes.Contains("appearance-workspace")))
            return lineage.Any(item => item is CheckBox or ToggleSwitch) ? "toggles" : "workspace";
        if (lineage.Any(item => item is CheckBox or ToggleSwitch or RadioButton)) return "toggles";
        if (lineage.Any(item => item is Button or SplitButton)) return "buttons";
        if (lineage.Any(item => item is MarkdownView) || control.Classes.Contains("chat-text")) return null;
        if (lineage.Any(item => item.Name == "DiscussionTimeline")) return "chat-details";
        if (control.Classes.Contains("heading")) return "headings";
        return control is TextBlock or Label ? "labels" : null;
    }
}
