namespace VoiceAgent.Desktop;

/// <summary>Session options saved in settings\discussion.json.</summary>
internal sealed record DiscussionOptions(int Rounds = DiscussionOptions.DefaultRounds, double? DiscussionsWidth = null, double? FilesWidth = null)
{
    public const int DefaultRounds = 5;
    public const int MinRounds = 1;
    public const int MaxRounds = 10;
}

internal sealed class DiscussionSettings(string directory)
{
    private string FilePath => Path.Combine(directory, "discussion.json");

    /// <summary>How many times the lead may hand the plan to the other agent in a "discuss with …" request.</summary>
    public int Rounds => Math.Clamp(Read().Rounds, DiscussionOptions.MinRounds, DiscussionOptions.MaxRounds);

    public void SaveRounds(int rounds) => SettingsFile.Write(FilePath,
        Read() with { Rounds = Math.Clamp(rounds, DiscussionOptions.MinRounds, DiscussionOptions.MaxRounds) });

    internal (double? Discussions, double? Files) PanelWidths
    {
        get
        {
            var saved = Read();
            return (saved.DiscussionsWidth, saved.FilesWidth);
        }
    }

    internal void SavePanelWidths(double? discussions, double? files) =>
        SettingsFile.Write(FilePath, Read() with { DiscussionsWidth = discussions, FilesWidth = files });

    private DiscussionOptions Read()
    {
        try { return SettingsFile.Read<DiscussionOptions>(FilePath) ?? new(); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException)
        { return new(); }
    }
}
