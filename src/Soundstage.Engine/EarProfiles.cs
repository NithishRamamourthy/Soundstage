// The ear profiles the user can pick: the built-in MIT KEMAR set, then every set listed
// in the "ear-profiles" folder next to the engine (index.json and one .hrir pack each,
// built from the SADIE II database by tools/ear-profiles/build.py). The Rust engine reads
// the same folder.
using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;

namespace Soundstage.Engine
{
    public sealed class EarProfile
    {
        public string Id { get; init; }
        public string Name { get; init; }
        public string Source { get; init; }
        internal string File { get; init; }
    }

    public static class EarProfiles
    {
        public const string BuiltIn = "mit-kemar";

        /// <summary>The folder with the extra profiles; the self-test points this at the
        /// repository's copy.</summary>
        public static string Folder { get; set; } = Path.Combine(AppContext.BaseDirectory, "ear-profiles");

        public static IReadOnlyList<EarProfile> List()
        {
            var list = new List<EarProfile>
            {
                new EarProfile { Id = BuiltIn, Name = "KEMAR dummy head (MIT)", Source = "MIT Media Lab, Gardner & Martin, 1994" },
            };
            try
            {
                string index = Path.Combine(Folder, "index.json");
                if (!System.IO.File.Exists(index)) return list;
                using JsonDocument doc = JsonDocument.Parse(System.IO.File.ReadAllText(index));
                if (!doc.RootElement.TryGetProperty("profiles", out JsonElement profiles) || profiles.ValueKind != JsonValueKind.Array) return list;
                foreach (JsonElement p in profiles.EnumerateArray())
                {
                    string id = Text(p, "id"), name = Text(p, "name"), file = Text(p, "file");
                    if (id == null || name == null || file == null) continue;
                    // Only a plain file name inside the folder, never a path out of it.
                    bool plain = file.EndsWith(".hrir", StringComparison.Ordinal) && file.IndexOfAny(new[] { '/', '\\', ':' }) < 0 && !file.StartsWith('.');
                    if (!plain || id == BuiltIn || list.Exists(q => q.Id == id)) continue;
                    list.Add(new EarProfile { Id = id, Name = name, Source = Text(p, "source") ?? "", File = file });
                }
            }
            catch (Exception e)
            {
                Console.Error.WriteLine("ear profiles: " + e.Message);
            }
            return list;
        }

        public static EarProfile Find(string id)
        {
            IReadOnlyList<EarProfile> list = List();
            foreach (EarProfile p in list) if (p.Id == id) return p;
            return null;
        }

        /// <summary>The display name of a profile, or of the built-in one if unknown.</summary>
        public static string NameOf(string id) => (Find(id) ?? List()[0]).Name;

        internal static string PathOf(EarProfile p) => Path.Combine(Folder, p.File);

        static string Text(JsonElement e, string name) =>
            e.TryGetProperty(name, out JsonElement v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;
    }
}
