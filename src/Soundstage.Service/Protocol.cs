// The line protocol between the app and this engine.
//
// App -> engine: one JSON object per line on stdin, {"cmd": "...", ...arguments}.
// Engine -> app: one JSON object per line on stdout, {"type": "...", "data": {...}}.
// Nothing else is ever written to stdout; diagnostics go to stderr.
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Soundstage.Service;

static class Protocol
{
    static readonly object Gate = new();
    static readonly TextWriter Out = CreateOut();

    public static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        DefaultIgnoreCondition = JsonIgnoreCondition.Never,
        NumberHandling = JsonNumberHandling.AllowNamedFloatingPointLiterals,
    };

    static TextWriter CreateOut()
    {
        var stream = Console.OpenStandardOutput();
        var writer = new StreamWriter(stream, new System.Text.UTF8Encoding(false)) { AutoFlush = true, NewLine = "\n" };
        return writer;
    }

    /// <summary>Sends one event to the app. Safe to call from any thread.</summary>
    public static void Emit(string type, object? data)
    {
        string line;
        try { line = JsonSerializer.Serialize(new { type, data }, Json); }
        catch (Exception ex) { Log("could not serialize " + type + ": " + ex.Message); return; }
        lock (Gate)
        {
            try { Out.WriteLine(line); }
            catch (IOException) { /* the app has gone; the stdin loop will end shortly */ }
        }
    }

    public static void Log(string message)
    {
        try { Console.Error.WriteLine(DateTime.Now.ToString("HH:mm:ss.fff") + " " + message); }
        catch (Exception) { }
    }
}

/// <summary>Typed access to one command's arguments.</summary>
readonly struct Args(JsonElement root)
{
    public string Cmd => Str("cmd") ?? "";

    public string? Str(string name) =>
        root.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;

    public bool Bool(string name, bool fallback = false) =>
        root.TryGetProperty(name, out var v) && (v.ValueKind == JsonValueKind.True || v.ValueKind == JsonValueKind.False)
            ? v.GetBoolean() : fallback;

    public double Num(string name, double fallback = 0) =>
        root.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.Number && v.TryGetDouble(out var d) && double.IsFinite(d)
            ? d : fallback;

    public int Int(string name, int fallback = 0) => (int)Math.Round(Num(name, fallback));

    public int[] Ints(string name)
    {
        if (!root.TryGetProperty(name, out var v) || v.ValueKind != JsonValueKind.Array) return Array.Empty<int>();
        var list = new List<int>();
        foreach (var e in v.EnumerateArray())
            if (e.ValueKind == JsonValueKind.Number && e.TryGetDouble(out var d) && double.IsFinite(d)) list.Add((int)Math.Round(d));
        return list.ToArray();
    }
}
