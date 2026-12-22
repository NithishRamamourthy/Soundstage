// Which headphone model a device is, and which control commands may be sent to it.
//
// A port of the Rust engine's model table and command gate (engine/src/hal/models.rs and
// capabilities.rs), with the same evidence rule: a control is "supported" on a model only
// where the message layout in this codebase is known to be that model's. The Sony protocol
// code was written and checked against the WH-1000XM6's published protocol tables, so the
// XM6 is the only model with supported controls. On the WH-1000XM5, the WH-1000XM4 and any
// other model every control is "not verified": it is not sent unless the user allows
// unverified controls (Devices.AllowUnverified in settings.json, set on the Devices page).
// Both engines print the gate's answers in their self-tests and the conformance suite
// compares them (tests/conformance/conformance.py).
using System;
using System.Collections.Generic;
using System.Text;
using System.Text.Json;

namespace Soundstage.Engine
{
    public enum HeadphoneModelKind { Wh1000Xm6, Wh1000Xm5, Wh1000Xm4, OtherSony, Unknown }

    /// <summary>A headphone model: one of the table's models, another Sony headset the name
    /// check recognises (WF-, WI-, LinkBuds, ...), or unknown.</summary>
    public sealed class HeadphoneModel : IEquatable<HeadphoneModel>
    {
        public static readonly HeadphoneModel Wh1000Xm6 = new HeadphoneModel(HeadphoneModelKind.Wh1000Xm6, "WH-1000XM6");
        public static readonly HeadphoneModel Wh1000Xm5 = new HeadphoneModel(HeadphoneModelKind.Wh1000Xm5, "WH-1000XM5");
        public static readonly HeadphoneModel Wh1000Xm4 = new HeadphoneModel(HeadphoneModelKind.Wh1000Xm4, "WH-1000XM4");
        public static readonly HeadphoneModel Unknown = new HeadphoneModel(HeadphoneModelKind.Unknown, "unknown");

        public static HeadphoneModel OtherSony(string name) { return new HeadphoneModel(HeadphoneModelKind.OtherSony, name); }

        public readonly HeadphoneModelKind Kind;
        /// <summary>The model's name as the app shows it (the name itself for another Sony headset).</summary>
        public readonly string Id;

        HeadphoneModel(HeadphoneModelKind kind, string id) { Kind = kind; Id = id; }

        /// <summary>Whether the compatibility table has a row for this model.</summary>
        public bool InTable { get { return Kind == HeadphoneModelKind.Wh1000Xm6 || Kind == HeadphoneModelKind.Wh1000Xm5 || Kind == HeadphoneModelKind.Wh1000Xm4; } }

        public bool Equals(HeadphoneModel other) { return other != null && other.Kind == Kind && other.Id == Id; }
        public override bool Equals(object obj) { return Equals(obj as HeadphoneModel); }
        public override int GetHashCode() { return HashCode.Combine(Kind, Id); }
        public override string ToString() { return Id; }
    }

    /// <summary>The headset features a control command changes (the subset of the Rust
    /// engine's Feature list that commands use).</summary>
    public enum HeadphoneFeature
    {
        NoiseControl, EqPresets, Equalizer, SpeakToChat, Dsee, PauseWhenRemoved,
        ConnectionPriority, AutoPowerOff, Volume, NamedSwitches, PowerOff,
    }

    public enum CapabilityStatus { Supported, Unverified, Unsupported }

    /// <summary>Why a control command was not sent: an error code and the message for the user.</summary>
    public sealed class ControlRefusal
    {
        public readonly string Code;
        public readonly string Message;
        public ControlRefusal(string code, string message) { Code = code; Message = message; }
    }

    public static class HeadphoneModels
    {
        /// <summary>Error code of the error event for a control that is not verified on the
        /// connected model (the Rust engine's capabilities::UNVERIFIED_CONTROL).</summary>
        public const string UnverifiedControl = "unverified_control";
        /// <summary>Error code for a control the model does not support at all.</summary>
        public const string UnsupportedControl = "unsupported";

        public const string NotVerifiedReason = "Not verified on this model";
        const string NotInTableReason = "Model not in the compatibility table; not verified on this model";
        const string Xm6Reason = "Written and checked against this model's published protocol tables.";

        /// <summary>Every hp.* command that changes a headset setting, in the order both
        /// engines' self-tests print them.</summary>
        public static readonly string[] ControlCommands =
        {
            "hp.noise", "hp.toggleNoise", "hp.setNoiseMode", "hp.eqPreset", "hp.eqBands", "hp.speakToChat", "hp.dsee",
            "hp.pauseWhenRemoved", "hp.priority", "hp.autoPowerOff", "hp.volume", "hp.switch", "hp.powerOff",
        };

        static readonly KeyValuePair<string, HeadphoneModel>[] TableModels =
        {
            new KeyValuePair<string, HeadphoneModel>("WH1000XM6", HeadphoneModel.Wh1000Xm6),
            new KeyValuePair<string, HeadphoneModel>("WH1000XM5", HeadphoneModel.Wh1000Xm5),
            new KeyValuePair<string, HeadphoneModel>("WH1000XM4", HeadphoneModel.Wh1000Xm4),
        };

        /// <summary>The model a name refers to: the model string the headset reports, or its
        /// Bluetooth name (which users can rename, and which may carry prefixes such as
        /// "LE_"). Spaces, hyphens, underscores and case are ignored.</summary>
        public static HeadphoneModel Detect(string name)
        {
            name = name ?? "";
            var squashed = new StringBuilder();
            foreach (char c in name) if (c != ' ' && c != '-' && c != '_') squashed.Append(char.ToUpperInvariant(c));
            string s = squashed.ToString();
            foreach (var entry in TableModels)
            {
                int i = s.IndexOf(entry.Key, StringComparison.Ordinal);
                if (i < 0) continue;
                // "WH1000XM40" would be another product: the model number must end here.
                int next = i + entry.Key.Length;
                if (next >= s.Length || !(s[next] >= '0' && s[next] <= '9')) return entry.Value;
            }
            string upper = name.Trim().ToUpperInvariant();
            bool sonyPrefix = false;
            foreach (string p in new[] { "WH-", "WF-", "WI-" })
                if (upper.StartsWith(p, StringComparison.Ordinal) || upper.Contains("_" + p, StringComparison.Ordinal)) sonyPrefix = true;
            if (sonyPrefix || upper.Contains("LINKBUDS", StringComparison.Ordinal) || upper.Contains("ULT WEAR", StringComparison.Ordinal))
                return HeadphoneModel.OtherSony(name.Trim());
            return HeadphoneModel.Unknown;
        }

        /// <summary>The model of a connected headset: what it reports about itself wins over
        /// its Bluetooth name.</summary>
        public static HeadphoneModel Identify(string reported, string bluetoothName)
        {
            HeadphoneModel fromReport = reported != null ? Detect(reported) : HeadphoneModel.Unknown;
            if (fromReport.InTable) return fromReport;
            HeadphoneModel fromName = bluetoothName != null ? Detect(bluetoothName) : HeadphoneModel.Unknown;
            if (fromName.InTable) return fromName;
            if (fromReport.Kind == HeadphoneModelKind.OtherSony) return fromReport;
            if (fromName.Kind == HeadphoneModelKind.OtherSony) return fromName;
            return HeadphoneModel.Unknown;
        }

        /// <summary>What the table says about a control on a model, with the evidence or
        /// reason (the same strings as the Rust engine).</summary>
        public static CapabilityStatus Table(HeadphoneModel model, HeadphoneFeature feature, out string reason)
        {
            switch (model.Kind)
            {
                case HeadphoneModelKind.Wh1000Xm6:
                    reason = Xm6Reason;
                    return CapabilityStatus.Supported;
                case HeadphoneModelKind.Wh1000Xm5:
                case HeadphoneModelKind.Wh1000Xm4:
                    reason = NotVerifiedReason;
                    return CapabilityStatus.Unverified;
                default:
                    reason = NotInTableReason;
                    return CapabilityStatus.Unverified;
            }
        }

        /// <summary>Null when a control command for the feature may be sent to this model;
        /// otherwise why not. Only the model table decides (not what the headset reported),
        /// exactly like the Rust engine's capabilities::check.</summary>
        public static ControlRefusal Check(HeadphoneModel model, HeadphoneFeature feature, bool allowUnverified)
        {
            string why;
            switch (Table(model, feature, out why))
            {
                case CapabilityStatus.Supported:
                    return null;
                case CapabilityStatus.Unverified:
                    if (allowUnverified) return null;
                    return new ControlRefusal(UnverifiedControl,
                        why.TrimEnd('.') + " (" + model.Id + "). Allow unverified controls on the Devices page to try it anyway.");
                default:
                    return new ControlRefusal(UnsupportedControl, why);
            }
        }

        /// <summary>The feature an hp.* command changes; null for commands that change no
        /// headset setting (hp.connect) and unknown commands.</summary>
        public static HeadphoneFeature? FeatureOfCommand(string cmd)
        {
            switch (cmd)
            {
                case "hp.noise": case "hp.toggleNoise": case "hp.setNoiseMode": return HeadphoneFeature.NoiseControl;
                case "hp.eqPreset": return HeadphoneFeature.EqPresets;
                case "hp.eqBands": return HeadphoneFeature.Equalizer;
                case "hp.speakToChat": return HeadphoneFeature.SpeakToChat;
                case "hp.dsee": return HeadphoneFeature.Dsee;
                case "hp.pauseWhenRemoved": return HeadphoneFeature.PauseWhenRemoved;
                case "hp.priority": return HeadphoneFeature.ConnectionPriority;
                case "hp.autoPowerOff": return HeadphoneFeature.AutoPowerOff;
                case "hp.volume": return HeadphoneFeature.Volume;
                case "hp.switch": return HeadphoneFeature.NamedSwitches;
                case "hp.powerOff": return HeadphoneFeature.PowerOff;
                default: return null;
            }
        }

        /// <summary>The "AllowUnverified" flag of the settings file's "Devices" object (the
        /// Rust engine's DevicesConfig): false when missing or not a boolean.</summary>
        public static bool AllowUnverifiedFrom(JsonElement devices)
        {
            if (devices.ValueKind != JsonValueKind.Object) return false;
            JsonElement v;
            return devices.TryGetProperty("AllowUnverified", out v) && v.ValueKind == JsonValueKind.True;
        }

        /// <summary>The gate's answer for every control command on a model, as the self-tests
        /// print it: "hp.noise ok, hp.toggleNoise unverified_control, ...".</summary>
        public static string GateLine(HeadphoneModel model, bool allowUnverified)
        {
            var parts = new List<string>();
            foreach (string cmd in ControlCommands)
            {
                HeadphoneFeature? f = FeatureOfCommand(cmd);
                string answer = "none";
                if (f.HasValue)
                {
                    ControlRefusal r = Check(model, f.Value, allowUnverified);
                    answer = r == null ? "ok" : r.Code;
                }
                parts.Add(cmd + " " + answer);
            }
            return string.Join(", ", parts);
        }
    }
}
