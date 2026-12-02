using System.Security.Cryptography;
using System.Text;
using Avalonia;

namespace VoiceAgent.Desktop;

internal static class Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        // CI probes the extracted package without opening the UI, microphone or a user's profile.
        if (args.Length == 2 && args[0] == PackageSmoke.Argument)
        {
            Environment.ExitCode = PackageSmoke.Run(args[1]);
            return;
        }

        if (args.Length > 0 && args[0] == AppearanceMcp.Argument)
        {
            if (args.Length != 1 && (args.Length != 3 || args[1] != AppearanceMcp.SettingsArgument || !Path.IsPathFullyQualified(args[2])))
            {
                Console.Error.WriteLine("Usage: Trayvora.exe --appearance-mcp [--settings-dir <absolute path>]");
                Environment.ExitCode = 2;
                return;
            }
            using var input = new StreamReader(Console.OpenStandardInput(), Encoding.UTF8);
            using var output = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { NewLine = "\n" };
            AppearanceMcp.Run(args.Length == 3 ? Path.GetFullPath(args[2]) : AppearanceProfile.Directory, input, output);
            return;
        }

        // A staged copy of a newer version replaces the program files, then starts the updated app.
        if (args.Length == 3 && args[0] == PortableUpdate.ApplyArgument && int.TryParse(args[2], out var oldProcess))
        {
            PortableUpdate.Apply(args[1], oldProcess);
            return;
        }

        var installation = Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory).ToUpperInvariant();
        var id = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(installation)));
        using var instance = new Mutex(initiallyOwned: true, @"Local\Trayvora-" + id, out var firstInstance);
        if (!firstInstance) return;

        // Folder layout, private Codex profile and codex.exe discovery (formerly Trayvora-Launch.ps1).
        if (OperatingSystem.IsWindows()) PortableEnvironment.Apply(AppContext.BaseDirectory);
        PortableUpdate.CleanUp(AppContext.BaseDirectory);
        try
        {
            AppBuilder.Configure<App>().UsePlatformDetect()
                .StartWithClassicDesktopLifetime(args, Avalonia.Controls.ShutdownMode.OnExplicitShutdown);
        }
        finally
        {
            instance.ReleaseMutex();
        }
    }
}
