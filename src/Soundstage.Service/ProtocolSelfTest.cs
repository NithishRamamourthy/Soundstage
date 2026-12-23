// Offline checks of the classic engine's protocol handling and settings file: request
// parsing and ids, argument checks, the line reader's limits, one reply per request, and
// settings migration, unknown-key preservation and recovery from a bad file. Runs with
// --selftest-protocol (and as part of --selftest); needs no audio devices.
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Soundstage.Service;

static class ProtocolSelfTest
{
    static int _failures;

    static void Check(string name, bool ok)
    {
        if (!ok) _failures++;
        Console.WriteLine($"{name,-64}{(ok ? "ok" : "FAILED")}");
    }

    static string? Code(string line)
    {
        try { Protocol.ParseRequest(line); return null; }
        catch (Protocol.RejectedException e) { return e.Code; }
    }

    public static int Run()
    {
        _failures = 0;
        Console.WriteLine("== protocol ==");
        Requests();
        Arguments();
        Lines();
        Replies();
        Console.WriteLine("== settings file ==");
        SettingsFile();
        Console.WriteLine(_failures == 0 ? "protocol and settings: PASS" : $"protocol and settings: {_failures} FAILED");
        return _failures == 0 ? 0 : 1;
    }

    static void Requests()
    {
        var plain = Protocol.ParseRequest("{\"cmd\":\"toggleSpatial\"}");
        Check("a protocol 1 command has no request id", plain.Cmd == "toggleSpatial" && plain.Id == null);
        var withId = Protocol.ParseRequest("{\"cmd\":\"recenter\",\"id\":7}");
        Check("a numeric id is kept", withId.Id?.GetValue<int>() == 7);
        var strId = Protocol.ParseRequest("{\"cmd\":\"recenter\",\"id\":\"ui-3\"}");
        Check("a string id is kept", strId.Id?.GetValue<string>() == "ui-3");
        var legacy = Protocol.ParseRequest("{\"cmd\":\"selectOutput\",\"id\":\"{dev}\"}");
        Check("selectOutput's id is still the device", legacy.Id == null && legacy.Args["id"]?.GetValue<string>() == "{dev}");
        var v2 = Protocol.ParseRequest("{\"cmd\":\"selectSource\",\"deviceId\":\"dev\",\"id\":12}");
        Check("selectSource with deviceId takes id as the request id", v2.Id?.GetValue<int>() == 12 && v2.Args["id"]?.GetValue<string>() == "dev");

        Check("bad JSON is bad_json", Code("{not json") == ErrorCode.BadJson);
        Check("an array is not_object", Code("[1,2]") == ErrorCode.NotObject);
        Check("deep nesting is too_deep", Code("{\"cmd\":\"x\",\"a\":" + new string('[', 40) + new string(']', 40) + "}") == ErrorCode.TooDeep);
        Check("brackets inside strings do not count", Protocol.JsonDepth("{\"a\":\"[[[[{{{{\"}") == 1);
        Check("an oversized line is line_too_long", Code("{\"cmd\":\"x\",\"a\":\"" + new string('y', Protocol.MaxLineBytes) + "\"}") == ErrorCode.LineTooLong);
        Check("a missing cmd is invalid_argument", Code("{\"id\":5}") == ErrorCode.InvalidArgument);
        bool badIdNull = false;
        try { Protocol.ParseRequest("{\"cmd\":\"recenter\",\"id\":{}}"); }
        catch (Protocol.RejectedException e) { badIdNull = e.HasId && e.Id == null && e.Code == ErrorCode.InvalidArgument; }
        Check("an object id is answered with a null id", badIdNull);
        Check("an empty string id is refused", Code("{\"cmd\":\"recenter\",\"id\":\"\"}") == ErrorCode.InvalidArgument);
    }

    static JsonObject O(string json) => JsonNode.Parse(json)!.AsObject();

    static void Arguments()
    {
        Check("setSpatial needs on", Protocol.CheckArgs("setSpatial", O("{}")) != null);
        Check("setSpatial on must be a boolean", Protocol.CheckArgs("setSpatial", O("{\"on\":\"yes\"}")) != null);
        Check("setSpatial on=true passes", Protocol.CheckArgs("setSpatial", O("{\"on\":true}")) == null);
        Check("hp.eqBands takes numbers", Protocol.CheckArgs("hp.eqBands", O("{\"steps\":[1,2]}")) == null
            && Protocol.CheckArgs("hp.eqBands", O("{\"steps\":[1,\"a\"]}")) != null);
        Check("hp.noise mode is checked", Protocol.CheckArgs("hp.noise", O("{\"mode\":\"loud\"}")) != null);
        Check("setSetting values are typed for known keys", Protocol.CheckArgs("setSetting", O("{\"key\":\"tracking\",\"value\":3}")) != null
            && Protocol.CheckArgs("setSetting", O("{\"key\":\"roomPercent\",\"value\":20}")) == null);
        Check("setSetting passes unknown keys to the handler", Protocol.CheckArgs("setSetting", O("{\"key\":\"newKey\",\"value\":1}")) == null);
        Check("commands outside the table pass to the handler", !Protocol.IsKnown("launch") && Protocol.CheckArgs("launch", O("{}")) == null);
    }

    static void Lines()
    {
        string input = "{\"cmd\":\"x\"}\r\n" + new string('a', 100) + "\nok\npartial";
        var reader = new Protocol.LineReader(new MemoryStream(Encoding.UTF8.GetBytes(input)), 20);
        var got = new List<string>();
        while (true)
        {
            var kind = reader.Next(out string text, out long length);
            if (kind == Protocol.LineKind.Eof) break;
            got.Add(kind == Protocol.LineKind.TooLong ? $"<too long {length}>" : kind == Protocol.LineKind.NotUtf8 ? "<bad>" : text);
        }
        Check("long lines are skipped, others read", string.Join("|", got) == "{\"cmd\":\"x\"}|<too long 100>|ok|partial");
        var bad = new Protocol.LineReader(new MemoryStream(new byte[] { 0xff, 0xfe, (byte)'\n' }), 20);
        Check("invalid UTF-8 is reported", bad.Next(out _, out _) == Protocol.LineKind.NotUtf8);
    }

    static void Replies()
    {
        var sent = new List<string>();
        Protocol.Sink = (type, data) => sent.Add(type + " " + JsonSerializer.Serialize(data, Protocol.Json));
        try
        {
            var r = new Responder(JsonValue.Create(1), true);
            r.Ok(new { a = 1 });
            r.Ok(new { a = 2 });
            r.Err(ErrorCode.Internal, "late");
            new Responder(JsonValue.Create("x"), true).Err(ErrorCode.NotFound, "nope");
            new Responder(null, false).Ok(new { });
            new Responder(null, true).Err(ErrorCode.InvalidArgument, "bad id");
            new Responder(JsonValue.Create(4), true).Finish(() => throw new CommandException(ErrorCode.AlreadyExists, "taken"));
        }
        finally { Protocol.Sink = null; }
        Check("one reply per id, none without an id", sent.Count == 4);
        Check("success envelope", sent.Count > 0 && sent[0] == "reply {\"id\":1,\"ok\":true,\"result\":{\"a\":1}}");
        Check("error envelope", sent.Count > 1 && sent[1] == "reply {\"id\":\"x\",\"ok\":false,\"error\":{\"code\":\"not_found\",\"message\":\"nope\"}}");
        Check("a bad id is answered with null", sent.Count > 2 && sent[2].StartsWith("reply {\"id\":null,\"ok\":false", StringComparison.Ordinal));
        Check("CommandException becomes an error reply", sent.Count > 3 && sent[3].Contains("\"already_exists\"", StringComparison.Ordinal));
    }

    const string V1 = """
    {
      "OutputId": "{hp}",
      "SourceId": "{cable}",
      "Tracking": false,
      "PredictionMs": 80,
      "EarProfile": "sadie-h5",
      "RoomPercent": 35,
      "Latency": 1,
      "Engine": 1,
      "Spatial": { "Width": 0.5, "Nested": [1, 2, 3] }
    }
    """;

    static void SettingsFile()
    {
        string dir = Path.Combine(Path.GetTempPath(), "soundstage-classic-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, "settings.json");
        try
        {
            var missing = AppSettings.LoadFrom(path, out var o0);
            Check("a missing file gives defaults", missing.Tracking && missing.SchemaVersion == 2 && o0.Issue == null && !o0.Changed);

            File.WriteAllText(path, V1);
            var s = AppSettings.LoadFrom(path, out var o1);
            Check("version 1 migrates to 2", s.SchemaVersion == 2 && o1.Changed && o1.Issue == null);
            Check("every version 1 value carries over", !s.Tracking && s.PredictionMs == 80 && s.EarProfile == "sadie-h5" && s.RoomPercent == 35 && s.Latency == 1 && s.Engine == 1 && s.OutputId == "{hp}");
            Check("the version 1 file is backed up", File.ReadAllText(Path.Combine(dir, "settings.v1.bak.json")) == V1);
            s.SaveTo(path);
            var saved = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
            Check("unknown nested keys survive a save", saved["Spatial"]?.ToJsonString() == "{\"Width\":0.5,\"Nested\":[1,2,3]}");
            Check("the saved file says version 2", saved["SchemaVersion"]?.GetValue<int>() == 2);

            File.WriteAllText(path, "{\"RoomPercent\": 99}");
            AppSettings.LoadFrom(path, out _);
            Check("the backup is made only once", File.ReadAllText(Path.Combine(dir, "settings.v1.bak.json")) == V1);

            File.WriteAllText(path, "{\"Tracking\": tru");
            var bad = AppSettings.LoadFrom(path, out var o2);
            Check("unreadable JSON gives defaults and a message", bad.Tracking && o2.Issue != null && o2.Changed);
            Check("unreadable JSON is kept aside", o2.CorruptCopy != null && File.ReadAllText(o2.CorruptCopy) == "{\"Tracking\": tru"
                && Path.GetFileName(o2.CorruptCopy).StartsWith("settings.corrupt-", StringComparison.Ordinal));

            File.WriteAllText(path, "{\"SchemaVersion\":2,\"Tracking\":\"yes\",\"RoomPercent\":40,\"Mystery\":5}");
            var salvaged = AppSettings.LoadFrom(path, out var o3);
            Check("a wrongly typed value is reset, the rest kept", salvaged.Tracking && salvaged.RoomPercent == 40
                && salvaged.Extra != null && salvaged.Extra.ContainsKey("Mystery") && o3.Issue != null && o3.Issue.Contains("Tracking", StringComparison.Ordinal));

            File.WriteAllText(path, "{\"SchemaVersion\":7,\"RoomPercent\":20,\"Future\":{\"X\":true}}");
            var newer = AppSettings.LoadFrom(path, out var o4);
            newer.SaveTo(path);
            var newerSaved = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
            Check("a newer format is never downgraded", newer.SchemaVersion == 7 && !o4.Changed && newerSaved["SchemaVersion"]?.GetValue<int>() == 7
                && newerSaved["Future"]?.ToJsonString() == "{\"X\":true}");

            // What the Rust engine writes: floats for whole numbers, ActiveProfile, nested objects.
            const string autoProfiles = "{\"Version\":1,\"Enabled\":true,\"Rules\":[{\"App\":\"game.exe\",\"Profile\":\"Gaming\"}],\"RevertTo\":null}";
            // Headphone correction is Rust-only too (this engine has no processing chain).
            const string correction = "{\"Version\":1,\"Model\":\"auto\",\"Models\":{\"WH-1000XM5\":{\"Enabled\":true,\"Name\":\"x\",\"Format\":\"ParametricEQ\",\"Source\":\"\",\"MeasuredMode\":\"nc\",\"PreampDb\":-3.0,\"Filters\":[{\"Kind\":\"Peaking\",\"Freq\":1000.0,\"GainDb\":-3.0,\"Q\":1.0}],\"Points\":[],\"ImportedAt\":0}}}";
            File.WriteAllText(path, "{\"SchemaVersion\":2,\"ActiveProfile\":\"Gaming\",\"PredictionMs\":100.0,\"RoomPercent\":15.0,\"Latency\":0,\"Room\":{\"Size\":3.5},\"AutoProfiles\":" + autoProfiles + ",\"HeadphoneCorrection\":" + correction + "}");
            var rust = AppSettings.LoadFrom(path, out var o5);
            rust.SaveTo(path);
            var rustSaved = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
            Check("the Rust engine's file reads cleanly and keeps its keys", o5.Issue == null && rust.ActiveProfile == "Gaming"
                && rustSaved["Room"]?.ToJsonString() == "{\"Size\":3.5}");
            // Automatic profile switching is Rust-only; this engine keeps its rules untouched.
            Check("the automatic profile rules are kept unchanged", rustSaved["AutoProfiles"]?.ToJsonString() == autoProfiles);
            Check("the headphone correction is kept unchanged", rustSaved["HeadphoneCorrection"]?.ToJsonString() == correction);

            // "Use Soundstage defaults": read, switched and saved with the fields this engine does not know kept.
            const string useDefaults = "{\"Version\":1,\"Enabled\":true,\"PreviousEarProfile\":\"sadie-d2\",\"Later\":{\"X\":1}}";
            File.WriteAllText(path, "{\"SchemaVersion\":2,\"EarProfile\":\"sadie-h5\",\"RoomPercent\":40.0,\"MatchDirect\":false,\"UseDefaults\":" + useDefaults + "}");
            var ud = AppSettings.LoadFrom(path, out var o6);
            var playing = ud.Sound();
            Check("UseDefaults read: defaults play, own settings kept", o6.Issue == null && ud.UseDefaults()
                && playing.EarProfile == Soundstage.Engine.EarProfiles.BuiltIn && playing.RoomPercent == 15 && playing.MatchDirect
                && ud.EarProfile == "sadie-h5" && ud.RoomPercent == 40 && !ud.MatchDirect && ud.PreviousEarProfile() == "sadie-d2");
            ud.SaveTo(path);
            Check("UseDefaults is saved unchanged", JsonNode.Parse(File.ReadAllText(path))!["UseDefaults"]?.ToJsonString() == useDefaults);
            ud.SetUseDefaults(false, ud.PreviousEarProfile());
            ud.SaveTo(path);
            var udSaved = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
            Check("switching it off keeps its other fields and plays the user's settings",
                udSaved["UseDefaults"]?.ToJsonString() == "{\"Version\":1,\"Enabled\":false,\"PreviousEarProfile\":\"sadie-d2\",\"Later\":{\"X\":1}}"
                && ud.Sound().EarProfile == "sadie-h5" && ud.Sound().RoomPercent == 40 && udSaved["EarProfile"]?.GetValue<string>() == "sadie-h5");
            Check("defaults.set needs enabled", Protocol.CheckArgs("defaults.set", O("{}")) != null && Protocol.CheckArgs("defaults.set", O("{\"enabled\":true}")) == null);
            Check("output commands are known, take no arguments and are listed",
                Protocol.IsKnown("output.switchBack") && Protocol.IsKnown("output.keep") && Protocol.CheckArgs("output.keep", O("{}")) == null
                && Array.IndexOf(Protocol.Capabilities, "output.switchBack") >= 0);
        }
        finally
        {
            try { Directory.Delete(dir, true); } catch (Exception) { }
        }
    }
}
