// Settings kept between runs, in %AppData%\Soundstage\settings.json: the same file and
// format as the Rust engine and the earlier WPF app, so settings carry over either way.
//
// The file carries "SchemaVersion" (2 now; a file without it is version 1). Loading a
// version 1 file backs it up once as settings.v1.bak.json and migrates it. Keys this engine
// does not know (the Rust engine's newer settings, nested objects included) are kept in
// Extra and written back unchanged, so saving here never discards them. A file that cannot
// be read is copied aside as settings.corrupt-<time>.json before defaults are used, and the
// problem is reported to the app. docs/configuration.md describes every key.
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;

namespace Soundstage.Service;

public sealed class AppSettings
{
    /// <summary>The settings format this engine writes.</summary>
    public const int CurrentSchema = 2;

    /// <summary>Format version of the file; never lowered when a newer version wrote it.</summary>
    public int SchemaVersion { get; set; } = CurrentSchema;
    /// <summary>The profile last applied by the Rust engine (this engine has no profiles).</summary>
    public string? ActiveProfile { get; set; }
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

    /// <summary>Keys this engine does not know, kept so saving never drops them.</summary>
    [JsonExtensionData]
    public Dictionary<string, JsonElement>? Extra { get; set; }

    /// <summary>Devices.AllowUnverified (written by the Rust engine's Devices page, kept in
    /// Extra here): send headphone controls that are not verified on the connected model.</summary>
    public bool AllowUnverifiedControls() =>
        Extra != null && Extra.TryGetValue("Devices", out var devices) && Soundstage.Engine.HeadphoneModels.AllowUnverifiedFrom(devices);

    /// <summary>UseDefaults.Enabled ("Use Soundstage defaults", kept in Extra so its other
    /// fields survive): play the default sound settings, keeping the user's.</summary>
    public bool UseDefaults() =>
        Extra != null && Extra.TryGetValue("UseDefaults", out var d) && Soundstage.Engine.SoundDefaults.EnabledFrom(d);

    /// <summary>UseDefaults.PreviousEarProfile: the ear profile before the default one was chosen by hand.</summary>
    public string? PreviousEarProfile() =>
        Extra != null && Extra.TryGetValue("UseDefaults", out var d) ? Soundstage.Engine.SoundDefaults.PreviousEarProfileFrom(d) : null;

    /// <summary>Writes the UseDefaults object, keeping any fields this engine does not know.</summary>
    public void SetUseDefaults(bool enabled, string? previousEarProfile)
    {
        Extra ??= new Dictionary<string, JsonElement>();
        JsonElement? existing = Extra.TryGetValue("UseDefaults", out var d) ? d : null;
        Extra["UseDefaults"] = Soundstage.Engine.SoundDefaults.With(existing, enabled, previousEarProfile);
    }

    /// <summary>The sound settings in effect (the defaults while UseDefaults is on).</summary>
    public Soundstage.Engine.EffectiveSound Sound() =>
        Soundstage.Engine.SoundDefaults.Effective(UseDefaults(), MeasuredModel, EarProfile, RoomPercent, MatchDirect);

    static string FilePath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Soundstage", "settings.json");

    static readonly JsonSerializerOptions WriteOptions = new() { WriteIndented = true };

    static string? _loadIssue;

    /// <summary>The message about an unreadable settings file, if loading found one; taken once.</summary>
    public static string? TakeLoadIssue() => Interlocked.Exchange(ref _loadIssue, null);

    /// <summary>What loading a settings file found.</summary>
    public sealed class LoadOutcome
    {
        /// <summary>The file was migrated or repaired and should be saved in the current format.</summary>
        public bool Changed;
        /// <summary>A message for the user when the file could not be read as it was.</summary>
        public string? Issue;
        /// <summary>Where the unreadable original was copied, if it was.</summary>
        public string? CorruptCopy;
    }

    /// <summary>Loads the settings, migrating and saving them in the current format if
    /// needed. A problem is logged, sent to the app as an error event and kept for
    /// TakeLoadIssue.</summary>
    public static AppSettings Load()
    {
        var settings = LoadFrom(FilePath, out var outcome);
        if (outcome.Issue != null)
        {
            Protocol.Log("settings: " + outcome.Issue);
            Protocol.RecordError("settings_unreadable", outcome.Issue);
            Protocol.Emit("error", new { code = "settings_unreadable", message = outcome.Issue });
            _loadIssue = outcome.Issue;
        }
        if (outcome.Changed) settings.Save();
        return settings;
    }

    /// <summary>Loads the settings at a path. Never throws: a missing file gives defaults,
    /// an unreadable one gives defaults (or the keys that could be saved) plus a copy of the
    /// original and a message.</summary>
    public static AppSettings LoadFrom(string path, out LoadOutcome outcome)
    {
        outcome = new LoadOutcome();
        string text;
        try
        {
            if (!File.Exists(path)) return new AppSettings();
            text = File.ReadAllText(path);
        }
        catch (Exception ex)
        {
            outcome.Issue = $"Your settings file could not be opened ({ex.Message}), so Soundstage is using default settings.";
            return new AppSettings();
        }

        JsonObject? obj = null;
        string? why = null;
        try
        {
            obj = JsonNode.Parse(text.TrimStart('\uFEFF')) as JsonObject;
            if (obj == null) why = "it is not a JSON object";
        }
        catch (JsonException ex) { why = ex.Message; }
        if (obj == null)
        {
            outcome.CorruptCopy = KeepCorruptCopy(path);
            outcome.Issue = CorruptMessage(why ?? "unknown", outcome.CorruptCopy);
            outcome.Changed = true;
            return new AppSettings();
        }

        int version = 1;
        if (obj["SchemaVersion"] is JsonValue vv && vv.TryGetValue<long>(out long v) && v >= 1) version = (int)Math.Min(v, int.MaxValue);
        if (version < 2)
        {
            string backup = Path.Combine(Path.GetDirectoryName(path) ?? ".", "settings.v1.bak.json");
            try { if (!File.Exists(backup)) File.Copy(path, backup); }
            catch (Exception ex) { Protocol.Log("could not back up the version 1 settings: " + ex.Message); }
            // Version 2 only adds keys, so every existing value carries over unchanged.
            obj["SchemaVersion"] = 2;
            outcome.Changed = true;
        }
        else if (version > CurrentSchema)
        {
            // A newer Soundstage wrote this: read what this version knows, keep the rest,
            // and keep the newer version number.
            Protocol.Log($"settings are from a newer version (format {version}); unknown keys are kept");
        }

        AppSettings settings;
        try
        {
            settings = obj.Deserialize<AppSettings>() ?? new AppSettings();
        }
        catch (Exception ex) when (ex is JsonException or InvalidOperationException or FormatException)
        {
            var reset = new List<string>();
            settings = Salvage(obj, reset);
            outcome.CorruptCopy = KeepCorruptCopy(path);
            string detail = reset.Count > 0 ? "these settings had invalid values and were reset: " + string.Join(", ", reset) : ex.Message;
            outcome.Issue = CorruptMessage(detail, outcome.CorruptCopy);
            outcome.Changed = true;
        }
        settings.SchemaVersion = Math.Max(version, CurrentSchema);
        return settings;
    }

    /// <summary>Builds settings from a JSON object, keeping every key whose value fits.</summary>
    static AppSettings Salvage(JsonObject obj, List<string> reset)
    {
        var good = JsonSerializer.SerializeToNode(new AppSettings())!.AsObject();
        foreach (var (key, value) in obj)
        {
            var trial = good.DeepClone().AsObject();
            trial[key] = value?.DeepClone();
            try
            {
                trial.Deserialize<AppSettings>();
                good = trial;
            }
            catch (Exception ex) when (ex is JsonException or InvalidOperationException or FormatException) { reset.Add(key); }
        }
        return good.Deserialize<AppSettings>() ?? new AppSettings();
    }

    /// <summary>Copies an unreadable settings file aside, never overwriting an earlier copy.</summary>
    static string? KeepCorruptCopy(string path)
    {
        string dir = Path.GetDirectoryName(path) ?? ".";
        string stamp = DateTime.UtcNow.ToString("yyyyMMdd-HHmmss", System.Globalization.CultureInfo.InvariantCulture);
        for (int n = 0; n < 100; n++)
        {
            string target = Path.Combine(dir, n == 0 ? $"settings.corrupt-{stamp}.json" : $"settings.corrupt-{stamp}-{n}.json");
            if (File.Exists(target)) continue;
            try { File.Copy(path, target); return target; }
            catch (Exception ex) { Protocol.Log("could not keep a copy of the unreadable settings: " + ex.Message); return null; }
        }
        return null;
    }

    static string CorruptMessage(string why, string? copy) => copy != null
        ? $"Your settings file could not be read ({why}). Soundstage started with default values for what it could not read, and kept the original as {Path.GetFileName(copy)}."
        : $"Your settings file could not be read ({why}). Soundstage started with default values for what it could not read.";

    /// <summary>Writes the settings atomically. Only the engine's command thread calls this,
    /// and each write uses its own temporary file, so two saves can never overwrite each
    /// other's half-written file.</summary>
    public void Save()
    {
        try { SaveTo(FilePath); }
        catch (Exception ex) { Protocol.Log("could not save settings: " + ex.Message); }
    }

    public void SaveTo(string path)
    {
        string json = JsonSerializer.Serialize(this, WriteOptions);
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(temp, json);
            File.Move(temp, path, overwrite: true);
        }
        catch (Exception)
        {
            try { File.Delete(temp); } catch (Exception) { }
            throw;
        }
    }
}
