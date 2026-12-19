// Settings kept between runs, in %AppData%\Soundstage\settings.json: the same file and
// format as the Rust engine and the earlier WPF app, so settings carry over either way.
using System.Text.Json;

namespace Soundstage.Service;

public sealed class AppSettings
{
    public string? OutputId { get; set; }
    public string? SourceId { get; set; }
    public bool Tracking { get; set; } = true;
    public bool AutoCenter { get; set; } = true;
    public double PredictionMs { get; set; } = 100;
    public bool MeasuredModel { get; set; } = true;
    /// <summary>Which measured ear responses to use; see EarProfiles.</summary>
    public string EarProfile { get; set; } = Soundstage.Engine.EarProfiles.BuiltIn;
    public double RoomPercent { get; set; } = 15;
    /// <summary>Correct the spatial mix's tone and level to match plain playback.</summary>
    public bool MatchDirect { get; set; } = true;
    /// <summary>Point Windows at the capture device while spatial audio is on, and back afterwards.</summary>
    public bool AutoSwitchOutput { get; set; } = true;
    public bool CloseToTray { get; set; } = true;
    public bool Hotkeys { get; set; } = true;
    /// <summary>The user left spatial audio on; resume it when the app or headphones come back.</summary>
    public bool SpatialOn { get; set; }
    /// <summary>What Windows was playing to before Soundstage redirected it.</summary>
    public string? PreviousOutputId { get; set; }
    /// <summary>0 lowest delay, 1 balanced, 2 safest (see Engine.LatencyMode).</summary>
    public int Latency { get; set; }
    /// <summary>Check GitHub for a newer release at startup.</summary>
    public bool CheckForUpdates { get; set; } = true;
    /// <summary>Which engine the app starts: 0 the Rust engine, 1 this classic engine.</summary>
    public int Engine { get; set; }

    static string FilePath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Soundstage", "settings.json");

    public static AppSettings Load()
    {
        try
        {
            if (File.Exists(FilePath))
                return JsonSerializer.Deserialize<AppSettings>(File.ReadAllText(FilePath)) ?? new AppSettings();
        }
        catch (Exception ex) { Protocol.Log("settings unreadable, using defaults: " + ex.Message); }
        return new AppSettings();
    }

    /// <summary>Writes the settings atomically. Only the engine's command thread calls this,
    /// and each write uses its own temporary file, so two saves can never overwrite each
    /// other's half-written file.</summary>
    public void Save()
    {
        string json = JsonSerializer.Serialize(this, new JsonSerializerOptions { WriteIndented = true });
        string path = FilePath;
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(temp, json);
            File.Move(temp, path, overwrite: true);
        }
        catch (Exception ex)
        {
            try { File.Delete(temp); } catch (Exception) { }
            Protocol.Log("could not save settings: " + ex.Message);
        }
    }
}
