// "Use Soundstage defaults" for the classic engine: the settings file's "UseDefaults" object,
// written by either engine (the Rust engine's engine/src/service/use_defaults.rs; format in
// docs/configuration.md). While it is on, the engine plays the default sound settings and the
// user's own stay stored untouched, coming back exactly when it goes off.
//
// This engine has an ear model, a room amount and match direct, so the switch covers those
// (measured ear responses with the built-in ear profile, 15 % room, match direct on). It has
// no processing chain and no headphone correction; their stored settings are kept unread.
using System;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Soundstage.Engine
{
    /// <summary>The sound settings that play.</summary>
    public readonly struct EffectiveSound
    {
        public readonly bool MeasuredModel;
        public readonly string EarProfile;
        public readonly double RoomPercent;
        public readonly bool MatchDirect;

        public EffectiveSound(bool measuredModel, string earProfile, double roomPercent, bool matchDirect)
        {
            MeasuredModel = measuredModel;
            EarProfile = earProfile;
            RoomPercent = roomPercent;
            MatchDirect = matchDirect;
        }
    }

    public static class SoundDefaults
    {
        /// <summary>The format of the "UseDefaults" object this engine writes.</summary>
        public const int Version = 1;
        /// <summary>The room amount a fresh install has.</summary>
        public const double DefaultRoomPercent = 15;
        const int MaxIdChars = 128;

        /// <summary>What this engine's switch covers (the Rust engine adds "processing" and
        /// "headphoneCorrection").</summary>
        public static readonly string[] Covers = { "earProfile", "measuredModel", "room", "matchDirect" };

        /// <summary>The defaults: what a fresh install plays.</summary>
        public static EffectiveSound Defaults => new EffectiveSound(true, EarProfiles.BuiltIn, DefaultRoomPercent, true);

        /// <summary>The sound settings in effect: the defaults while the switch is on, else the user's.</summary>
        public static EffectiveSound Effective(bool enabled, bool measuredModel, string earProfile, double roomPercent, bool matchDirect) =>
            enabled ? Defaults : new EffectiveSound(measuredModel, earProfile ?? EarProfiles.BuiltIn, roomPercent, matchDirect);

        /// <summary>"Enabled" of a "UseDefaults" object: false when missing or not a boolean.</summary>
        public static bool EnabledFrom(JsonElement useDefaults)
        {
            if (useDefaults.ValueKind != JsonValueKind.Object) return false;
            JsonElement v;
            return useDefaults.TryGetProperty("Enabled", out v) && v.ValueKind == JsonValueKind.True;
        }

        /// <summary>"PreviousEarProfile" of a "UseDefaults" object, when it is a plausible id.</summary>
        public static string PreviousEarProfileFrom(JsonElement useDefaults)
        {
            if (useDefaults.ValueKind != JsonValueKind.Object) return null;
            JsonElement v;
            if (!useDefaults.TryGetProperty("PreviousEarProfile", out v) || v.ValueKind != JsonValueKind.String) return null;
            string id = v.GetString();
            return PlausibleId(id) ? id : null;
        }

        /// <summary>An ear profile id as profile ids are made: letters, digits, '.', '_' and '-'.</summary>
        public static bool PlausibleId(string id)
        {
            if (string.IsNullOrEmpty(id) || id.Length > MaxIdChars) return false;
            foreach (char c in id)
                if (!(c < 128 && (char.IsLetterOrDigit(c) || c == '.' || c == '_' || c == '-'))) return false;
            return true;
        }

        /// <summary>The previous ear profile after a hand choice: choosing the default one
        /// remembers what was chosen before (for "Back to name"), choosing any other forgets it.</summary>
        public static string NoteEarChoice(string previous, string before, string chosen)
        {
            if (chosen != EarProfiles.BuiltIn) return null;
            return before != chosen && PlausibleId(before) ? before : previous;
        }

        /// <summary>A "UseDefaults" object: <paramref name="existing"/> (if it is an object) with
        /// Enabled and PreviousEarProfile set, and every other field, including ones a newer
        /// version added, kept as it was. A missing or zero Version becomes this one.</summary>
        public static JsonElement With(JsonElement? existing, bool enabled, string previousEarProfile)
        {
            JsonObject obj = existing is JsonElement e && e.ValueKind == JsonValueKind.Object
                ? (JsonObject)JsonNode.Parse(e.GetRawText())
                : new JsonObject();
            var outObj = new JsonObject();
            JsonNode version = obj["Version"];
            bool versionOk = version is JsonValue vv && vv.TryGetValue(out long n) && n >= 1;
            outObj["Version"] = versionOk ? version.DeepClone() : JsonValue.Create(Version);
            outObj["Enabled"] = enabled;
            outObj["PreviousEarProfile"] = previousEarProfile == null ? null : JsonValue.Create(previousEarProfile);
            foreach (var kv in obj)
            {
                if (kv.Key == "Version" || kv.Key == "Enabled" || kv.Key == "PreviousEarProfile") continue;
                outObj[kv.Key] = kv.Value == null ? null : kv.Value.DeepClone();
            }
            return JsonSerializer.SerializeToElement(outObj);
        }
    }
}
