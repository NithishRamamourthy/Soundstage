// The line protocol between the app and this engine. docs/protocol.md is the reference;
// the Rust engine (engine/src/service/protocol.rs) speaks exactly the same protocol.
//
// App -> engine: one JSON object per line on stdin, {"cmd": "...", ...arguments}.
// Engine -> app: one JSON object per line on stdout, {"type": "...", "data": {...}}.
// Nothing else is ever written to stdout; diagnostics go to stderr.
//
// Protocol 2 adds, without changing what protocol 1 clients see: an optional request "id"
// on any command, answered by exactly one {"type":"reply"} event; structured error codes;
// limits on line length and JSON nesting; argument checks; `hello` answered with an
// `engineInfo` event listing capabilities; and a `health` event every few seconds.
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;

namespace Soundstage.Service;

static class Protocol
{
    public const int Version = 2;
    public const int MinVersion = 1;
    public const int MaxLineBytes = 64 * 1024;
    public const int MaxDepth = 32;
    public const int MaxIdChars = 128;
    const int MaxStringArg = 4096;

    /// <summary>Feature strings reported in engineInfo: what this engine supports.</summary>
    public static readonly string[] Capabilities =
    {
        "protocol.ids",
        "protocol.errors",
        "protocol.health",
        "settings.schema",
        "headphones",
        "sound.defaults",
        "output.switchBack",
    };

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
        var writer = new StreamWriter(stream, new UTF8Encoding(false)) { AutoFlush = true, NewLine = "\n" };
        return writer;
    }

    /// <summary>Replaces where events go; only the self-test uses this.</summary>
    internal static Action<string, object?>? Sink;

    /// <summary>Sends one event to the app. Safe to call from any thread.</summary>
    public static void Emit(string type, object? data)
    {
        var sink = Sink;
        if (sink != null) { sink(type, data); return; }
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

    // ------------------------------------------------------------------ statistics

    static readonly DateTime Started = DateTime.UtcNow;
    static long _commands, _protocolErrors;
    static (string Code, string Message, long At)? _lastError;
    static readonly object StatsGate = new();

    static long UptimeSec => (long)(DateTime.UtcNow - Started).TotalSeconds;

    public static void CountCommand() => Interlocked.Increment(ref _commands);

    /// <summary>Remembers the latest error for the health event.</summary>
    public static void RecordError(string code, string message)
    {
        lock (StatsGate) _lastError = (code, message, UptimeSec);
    }

    /// <summary>A message that could not be tied to a request id: logged, counted and sent
    /// as a protocolError event.</summary>
    public static void ProtocolError(string code, string message)
    {
        Interlocked.Increment(ref _protocolErrors);
        RecordError(code, message);
        Log("bad message (" + code + "): " + message);
        Emit("protocolError", new { code, message });
    }

    /// <summary>The data of a health event; every value is measured by the engine.</summary>
    public static object Health(int pendingCommands)
    {
        (string Code, string Message, long At)? last;
        lock (StatsGate) last = _lastError;
        return new
        {
            engine = "classic",
            protocol = Version,
            uptimeSec = UptimeSec,
            pendingCommands,
            commandsHandled = Interlocked.Read(ref _commands),
            protocolErrors = Interlocked.Read(ref _protocolErrors),
            lastError = last == null ? null : new { code = last.Value.Code, message = last.Value.Message, atSec = last.Value.At },
        };
    }

    // ------------------------------------------------------------ handler markers

    [ThreadStatic] static bool _unknown;
    [ThreadStatic] static string? _rejected;
    [ThreadStatic] static string? _failed;

    /// <summary>Called by a handler's fallback: the command was not recognised. Checked on
    /// the same (stdin) thread right after the handler returns.</summary>
    public static void MarkUnknownCommand() => _unknown = true;
    public static bool TakeUnknownCommand() { bool u = _unknown; _unknown = false; return u; }

    /// <summary>Called on the command thread by a handler that refused its command (an
    /// unknown setting, say); the request's reply reports it as invalid_argument.</summary>
    public static void MarkRejected(string reason) => _rejected = reason;
    public static string? TakeRejected() { string? r = _rejected; _rejected = null; return r; }

    /// <summary>Called on the command thread when a command threw; the request's reply
    /// reports it as internal.</summary>
    public static void MarkFailed(string reason) => _failed = reason;
    public static string? TakeFailed() { string? r = _failed; _failed = null; return r; }

    // ------------------------------------------------------------------ line reader

    public enum LineKind { Text, TooLong, NotUtf8, Eof }

    static readonly UTF8Encoding StrictUtf8 = new(false, true);

    /// <summary>Reads lines of at most a set number of bytes from a stream. A longer line is
    /// consumed and dropped as it arrives, never stored, so a client sending megabytes
    /// without a newline cannot make the engine buffer them.</summary>
    public sealed class LineReader(Stream input, int max)
    {
        readonly byte[] _chunk = new byte[8192];
        readonly MemoryStream _line = new();
        int _pos, _len;

        public LineKind Next(out string text, out long length)
        {
            _line.SetLength(0);
            text = "";
            long total = 0;
            bool sawAny = false;
            while (true)
            {
                if (_pos >= _len)
                {
                    _len = input.Read(_chunk, 0, _chunk.Length);
                    _pos = 0;
                    if (_len <= 0)
                    {
                        _len = 0;
                        if (!sawAny) { length = 0; return LineKind.Eof; }
                        break;
                    }
                }
                sawAny = true;
                int nl = Array.IndexOf(_chunk, (byte)'\n', _pos, _len - _pos);
                int end = nl < 0 ? _len : nl;
                int count = end - _pos;
                if (total + count <= max) _line.Write(_chunk, _pos, count);
                total += count;
                _pos = nl < 0 ? _len : nl + 1;
                if (nl >= 0) break;
            }
            length = total;
            if (total > max) { _line.SetLength(0); return LineKind.TooLong; }
            var bytes = _line.GetBuffer().AsSpan(0, (int)_line.Length);
            if (bytes.Length > 0 && bytes[^1] == (byte)'\r') bytes = bytes[..^1];
            try { text = StrictUtf8.GetString(bytes); }
            catch (DecoderFallbackException) { return LineKind.NotUtf8; }
            return LineKind.Text;
        }
    }

    // --------------------------------------------------------------------- requests

    /// <summary>How deeply a JSON text nests objects and arrays, counted without parsing it.
    /// Brackets inside strings do not count.</summary>
    public static int JsonDepth(string text)
    {
        int depth = 0, deepest = 0;
        bool inString = false, escaped = false;
        foreach (char c in text)
        {
            if (inString)
            {
                if (escaped) escaped = false;
                else if (c == '\\') escaped = true;
                else if (c == '"') inString = false;
                continue;
            }
            switch (c)
            {
                case '"': inString = true; break;
                case '{': case '[': depth++; if (depth > deepest) deepest = depth; break;
                case '}': case ']': if (depth > 0) depth--; break;
            }
        }
        return deepest;
    }

    /// <summary>A parsed command: its name, request id (null if none) and arguments. For
    /// selectOutput and selectSource, "id" has always been the device: with "deviceId"
    /// present, "deviceId" is the device and "id" the request id; otherwise there is no
    /// request id.</summary>
    public sealed record Request(string Cmd, JsonNode? Id, JsonObject Args);

    /// <summary>A line that could not be accepted. HasId: the reply goes to a request (its
    /// id is null when the id itself was bad); otherwise it is a protocolError.</summary>
    public sealed class RejectedException(string code, string message, JsonNode? id, bool hasId) : Exception(message)
    {
        public string Code { get; } = code;
        public JsonNode? Id { get; } = id;
        public bool HasId { get; } = hasId;
    }

    static bool IdOk(JsonNode id)
    {
        if (id is not JsonValue v) return false;
        if (v.TryGetValue<string>(out var s)) return s.Length > 0 && s.Length <= MaxIdChars;
        return v.GetValueKind() == JsonValueKind.Number;
    }

    public static Request ParseRequest(string line)
    {
        if (Encoding.UTF8.GetByteCount(line) > MaxLineBytes)
            throw new RejectedException(ErrorCode.LineTooLong, $"Commands can be at most {MaxLineBytes} bytes.", null, false);
        if (JsonDepth(line) > MaxDepth)
            throw new RejectedException(ErrorCode.TooDeep, $"Commands can nest at most {MaxDepth} levels.", null, false);
        JsonNode? node;
        try { node = JsonNode.Parse(line, documentOptions: new JsonDocumentOptions { MaxDepth = MaxDepth + 1 }); }
        catch (JsonException ex) { throw new RejectedException(ErrorCode.BadJson, ex.Message, null, false); }
        if (node is not JsonObject obj)
            throw new RejectedException(ErrorCode.NotObject, "A command must be a JSON object.", null, false);

        string cmd = obj["cmd"] is JsonValue cv && cv.TryGetValue<string>(out var c) ? c : "";
        JsonNode? id;
        if (cmd is "selectOutput" or "selectSource")
        {
            if (obj.ContainsKey("deviceId"))
            {
                // Hand the handler the device under the name it has always read.
                id = obj["id"]?.DeepClone();
                obj["id"] = obj["deviceId"]?.DeepClone();
            }
            else id = null;
        }
        else id = obj["id"]?.DeepClone();
        if (id != null && !IdOk(id))
            throw new RejectedException(ErrorCode.InvalidArgument, $"\"id\" must be a number or a non-empty string of at most {MaxIdChars} characters.", null, true);
        if (cmd.Length == 0 || cmd.Length > 64)
            throw new RejectedException(ErrorCode.InvalidArgument, "A command needs a \"cmd\" name of 1 to 64 characters.", id, id != null);
        return new Request(cmd, id, obj);
    }

    // -------------------------------------------------------------- argument checks

    enum Ty { Str, Bool, Num, Ints, Scalar }

    static readonly (string Name, Ty Type, bool Required)[] NoArgs = Array.Empty<(string, Ty, bool)>();

    static (string Name, Ty Type, bool Required)[]? Spec(string cmd) => cmd switch
    {
        "hello" => new[] { ("protocol", Ty.Num, false), ("client", Ty.Str, false) },
        "refreshDevices" => new[] { ("force", Ty.Bool, false) },
        "selectOutput" or "selectSource" => new[] { ("id", Ty.Str, true) },
        "setSpatial" or "directCompare" => new[] { ("on", Ty.Bool, true) },
        "toggleSpatial" or "testSound" or "recenter" or "fixTracker" or "dismissError" or "shutdown" => NoArgs,
        "setSetting" => new[] { ("key", Ty.Str, true), ("value", Ty.Scalar, true) },
        "defaults.get" => NoArgs,
        "defaults.set" => new[] { ("enabled", Ty.Bool, true) },
        "output.switchBack" or "output.keep" => NoArgs,
        "hp.connect" or "hp.toggleNoise" or "hp.powerOff" => NoArgs,
        "hp.noise" => new[] { ("mode", Ty.Str, false), ("ambientLevel", Ty.Num, false), ("focusOnVoice", Ty.Bool, false), ("autoAmbient", Ty.Bool, false) },
        "hp.setNoiseMode" => new[] { ("mode", Ty.Str, true) },
        "hp.eqPreset" or "hp.priority" or "hp.autoPowerOff" or "hp.volume" => new[] { ("value", Ty.Num, true) },
        "hp.eqBands" => new[] { ("steps", Ty.Ints, true) },
        "hp.speakToChat" or "hp.dsee" or "hp.pauseWhenRemoved" => new[] { ("on", Ty.Bool, true) },
        "hp.switch" => new[] { ("slot", Ty.Num, true), ("on", Ty.Bool, true) },
        _ => null,
    };

    static Ty? SettingType(string key) => key switch
    {
        "measuredModel" or "matchDirect" or "tracking" or "autoCenter" or "autoSwitchOutput" or "closeToTray" or "hotkeys" or "checkForUpdates" => Ty.Bool,
        "roomPercent" or "predictionMs" or "latency" or "engine" => Ty.Num,
        "earProfile" => Ty.Str,
        _ => null,
    };

    static bool TypeOk(JsonNode v, Ty ty)
    {
        var kind = v.GetValueKind();
        return ty switch
        {
            Ty.Str => kind == JsonValueKind.String && v.GetValue<string>().Length <= MaxStringArg,
            Ty.Bool => kind is JsonValueKind.True or JsonValueKind.False,
            Ty.Num => kind == JsonValueKind.Number,
            Ty.Ints => v is JsonArray a && a.Count <= 64 && a.All(x => x != null && x.GetValueKind() == JsonValueKind.Number),
            Ty.Scalar => kind is JsonValueKind.True or JsonValueKind.False or JsonValueKind.Number
                || (kind == JsonValueKind.String && v.GetValue<string>().Length <= MaxStringArg),
            _ => false,
        };
    }

    static string TyName(Ty ty) => ty switch
    {
        Ty.Str => "a string",
        Ty.Bool => "true or false",
        Ty.Num => "a number",
        Ty.Ints => "an array of up to 64 numbers",
        _ => "a boolean, number or string",
    };

    /// <summary>True if this engine's argument table knows the command.</summary>
    public static bool IsKnown(string cmd) => Spec(cmd) != null;

    /// <summary>Checks a known command's arguments; returns an error message, or null.
    /// Commands not in the table pass, and their handler decides.</summary>
    public static string? CheckArgs(string cmd, JsonObject args)
    {
        var spec = Spec(cmd);
        if (spec == null) return null;
        foreach (var (name, ty, required) in spec)
        {
            var v = args[name];
            if (v == null) { if (required) return $"\"{cmd}\" needs \"{name}\"."; continue; }
            if (!TypeOk(v, ty)) return $"\"{name}\" must be {TyName(ty)}.";
        }
        string? S(string k) => args[k] is JsonValue jv && jv.TryGetValue<string>(out var s) ? s : null;
        if (cmd is "hp.noise" or "hp.setNoiseMode" && S("mode") is { } m && m is not ("nc" or "ambient" or "off"))
            return "\"mode\" must be \"nc\", \"ambient\" or \"off\".";
        if (cmd == "setSetting" && SettingType(S("key") ?? "") is { } st && args["value"] is { } value && !TypeOk(value, st))
            return $"The value of \"{S("key")}\" must be {TyName(st)}.";
        return null;
    }
}

/// <summary>Machine-readable error codes; see docs/protocol.md.</summary>
static class ErrorCode
{
    public const string BadJson = "bad_json";
    public const string NotObject = "not_object";
    public const string LineTooLong = "line_too_long";
    public const string TooDeep = "too_deep";
    public const string UnknownCommand = "unknown_command";
    public const string InvalidArgument = "invalid_argument";
    public const string Busy = "busy";
    public const string DeviceNotFound = "device_not_found";
    public const string NotFound = "not_found";
    public const string AlreadyExists = "already_exists";
    public const string Unsupported = "unsupported";
    public const string Io = "io";
    public const string Internal = "internal";
}

/// <summary>A command refused with an error code.</summary>
sealed class CommandException(string code, string message) : Exception(message)
{
    public string Code { get; } = code;
}

/// <summary>Answers one command. A command with an id gets exactly one reply (later calls
/// are ignored); without an id nothing is sent, so protocol 1 clients see no replies.</summary>
sealed class Responder(JsonNode? id, bool hasId)
{
    int _done;

    public bool HasId => hasId;

    bool Claim() => hasId && Interlocked.Exchange(ref _done, 1) == 0;

    public void Ok(object? result)
    {
        if (Claim()) Protocol.Emit("reply", new { id, ok = true, result });
    }

    public void Err(string code, string message)
    {
        Protocol.RecordError(code, message);
        if (Claim()) Protocol.Emit("reply", new { id, ok = false, error = new { code, message } });
        else if (!hasId) Protocol.Log(code + ": " + message);
    }

    /// <summary>Replies with the result, or with the error a CommandException carries.</summary>
    public void Finish(Func<object?> work)
    {
        try { Ok(work()); }
        catch (CommandException ex) { Err(ex.Code, ex.Message); }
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
