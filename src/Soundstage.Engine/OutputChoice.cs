// Which playback device the classic engine plays the spatial mix on: what kind of device each
// one is, and when headphones that connect take over from the saved output. Plain logic, so
// it is tested without audio devices. The same rules as the Rust engine.
using System;
using System.Collections.Generic;
using System.Linq;

namespace Soundstage.Engine
{
    public static class OutputChoice
    {
        public const string Headphones = "headphones", Headset = "headset", Speakers = "speakers", Virtual = "virtual", Other = "other";

        static readonly string[] VirtualNames = { "Steam Streaming Speakers", "Virtual Audio Driver", "Voicemeeter", "Virtual" };

        public static bool LooksVirtual(string name) => name != null && VirtualNames.Any(n => Has(name, n));

        /// <summary>The device's kind from its name and its EndpointFormFactor (null if unknown).</summary>
        public static string KindOf(string name, uint? formFactor)
        {
            if (LooksVirtual(name)) return Virtual;
            switch (formFactor)
            {
                case 1: return Speakers;
                case 3: return Headphones;
                case 5: return Headset;
                default: return Other;
            }
        }

        public static bool IsWorn(AudioDeviceInfo d) => d != null && (d.Kind == Headphones || d.Kind == Headset);

        /// <summary>The output to use: saved headphones, else headphones that are present
        /// (unless the user picked another output in this run), else the saved output, else
        /// the current one or a Sony headset by name. Null when there is none.</summary>
        /// <param name="picked">The output the user picked in this run of the engine.</param>
        /// <param name="before">Ids present the last time, to tell what just connected.</param>
        public static AudioDeviceInfo Choose(IReadOnlyList<AudioDeviceInfo> found, string saved, string picked, string current, string source, ICollection<string> before)
        {
            AudioDeviceInfo savedDevice = found.FirstOrDefault(d => d.Id == saved);
            if (IsWorn(savedDevice)) return savedDevice;
            List<AudioDeviceInfo> automatic = found.Where(d => d.Kind != Virtual && d.Id != source && !Has(d.Name, "Hands-Free")).ToList();
            if (!found.Any(d => d.Id == picked))
            {
                AudioDeviceInfo worn = automatic.Where(IsWorn)
                    .OrderBy(d => d.Kind == Headphones ? 0 : 1)
                    .ThenBy(d => before.Contains(d.Id) ? 1 : 0)
                    .ThenBy(d => d.Id == current ? 0 : 1)
                    .FirstOrDefault();
                if (worn != null) return worn;
            }
            return savedDevice
                ?? found.FirstOrDefault(d => d.Id == current)
                ?? automatic.FirstOrDefault(d => Has(d.Name, "WH-1000X"))
                ?? automatic.FirstOrDefault(d => Has(d.Name, "WF-1000X"));
        }

        static bool Has(string name, string part) => name != null && name.Contains(part, StringComparison.OrdinalIgnoreCase);
    }
}
