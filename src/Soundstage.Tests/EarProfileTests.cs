// EarProfiles: the list the user picks from, read from ear-profiles/index.json. The Rust
// engine reads the same index with the same rules (see engine/src/dsp/hrtf_set.rs).
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    // EarProfiles.Folder is static: tests that change it must not run in parallel.
    [CollectionDefinition("EarProfiles", DisableParallelization = true)]
    public class EarProfilesCollection { }

    [Collection("EarProfiles")]
    public class EarProfileTests : IDisposable
    {
        readonly List<string> _temp = new List<string>();

        public EarProfileTests()
        {
            EarProfiles.Folder = Repo.EarProfileFolder;
        }

        public void Dispose()
        {
            EarProfiles.Folder = Repo.EarProfileFolder;
            foreach (string d in _temp) Directory.Delete(d, true);
        }

        string Folder(string indexJson)
        {
            string dir = Path.Combine(Path.GetTempPath(), "soundstage-tests-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(dir);
            _temp.Add(dir);
            if (indexJson != null) File.WriteAllText(Path.Combine(dir, "index.json"), indexJson);
            return dir;
        }

        [Fact]
        public void RepositoryListsEveryIndexedProfileWithTheBuiltInFirst()
        {
            var list = EarProfiles.List();
            using var index = System.Text.Json.JsonDocument.Parse(File.ReadAllText(Path.Combine(Repo.EarProfileFolder, "index.json")));
            int indexed = index.RootElement.GetProperty("profiles").GetArrayLength();
            Assert.True(indexed >= 39, "SADIE II, HUTUBS and Viking packs expected");
            Assert.Equal(indexed + 1, list.Count);
            Assert.Equal(EarProfiles.BuiltIn, list[0].Id);
            Assert.Equal("KEMAR dummy head (MIT)", list[0].Name);
            Assert.Equal(list.Count, list.Select(p => p.Id).Distinct().Count());
            Assert.Equal(list.Count, list.Select(p => p.Name).Distinct().Count());
            Assert.All(list, p => Assert.False(string.IsNullOrWhiteSpace(p.Name)));
        }

        [Fact]
        public void EarlierProfileIdsKeepTheirPlaceAndNames()
        {
            // Settings files store these ids; the SADIE II list keeps its ids, names and order.
            var list = EarProfiles.List();
            Assert.Equal("sadie-d1", list[1].Id);
            Assert.Equal("Neumann KU 100 dummy head", list[2].Name);
            for (int n = 3; n <= 20; n++)
                Assert.Equal("Listener " + n, EarProfiles.Find("sadie-h" + n).Name);
        }

        [Fact]
        public void GroupingMetadataIsRead()
        {
            var list = EarProfiles.List();
            Assert.True(list[0].Recommended);
            Assert.Equal("builtIn", list[0].Origin);
            var rec = list.Where(p => p.Recommended).Select(p => p.Id).ToArray();
            Assert.Equal(new[] { EarProfiles.BuiltIn, "sadie-d2", "hutubs-pp1", "viking-t" }, rec);
            Assert.All(list, p => Assert.False(string.IsNullOrEmpty(p.Dataset), p.Id));
            Assert.All(list, p => Assert.InRange(p.ItdUs, 400, 1000));
            Assert.Equal("HUTUBS", EarProfiles.Find("hutubs-pp1").Dataset);
            Assert.Equal("dummy head", EarProfiles.Find("hutubs-pp1").Kind);
            Assert.Equal("listener", EarProfiles.Find("sadie-h3").Kind);
            Assert.All(list.Skip(1), p => Assert.Equal("bundled", p.Origin));
        }

        [Fact]
        public void EveryListedPackFileExists()
        {
            foreach (EarProfile p in EarProfiles.List().Skip(1))
                Assert.True(File.Exists(EarProfiles.PathOf(p)), p.Id);
        }

        [Fact]
        public void MissingFolderLeavesOnlyTheBuiltIn()
        {
            EarProfiles.Folder = Path.Combine(Path.GetTempPath(), "soundstage-no-such-folder-" + Guid.NewGuid().ToString("N"));
            var list = EarProfiles.List();
            Assert.Single(list);
            Assert.Equal(EarProfiles.BuiltIn, list[0].Id);
        }

        [Fact]
        public void MalformedIndexLeavesOnlyTheBuiltIn()
        {
            EarProfiles.Folder = Folder("{ this is not json");
            Assert.Single(EarProfiles.List());
        }

        [Fact]
        public void OnlyPlainPackFileNamesInsideTheFolderAreAccepted()
        {
            EarProfiles.Folder = Folder(@"{""profiles"":[
                {""id"":""ok"",""name"":""Fine"",""file"":""ok.hrir"",""source"":""Test""},
                {""id"":""up"",""name"":""Parent"",""file"":""../up.hrir""},
                {""id"":""sub"",""name"":""Sub"",""file"":""a/b.hrir""},
                {""id"":""back"",""name"":""Backslash"",""file"":""a\\b.hrir""},
                {""id"":""drive"",""name"":""Drive"",""file"":""C:x.hrir""},
                {""id"":""hidden"",""name"":""Hidden"",""file"":"".x.hrir""},
                {""id"":""txt"",""name"":""Text"",""file"":""x.txt""},
                {""id"":""noname"",""file"":""n.hrir""},
                {""id"":""ok"",""name"":""Duplicate"",""file"":""dup.hrir""},
                {""id"":""mit-kemar"",""name"":""Override"",""file"":""o.hrir""}
            ]}");
            var list = EarProfiles.List();
            Assert.Equal(new[] { EarProfiles.BuiltIn, "ok" }, list.Select(p => p.Id).ToArray());
            Assert.Equal("Fine", list[1].Name);
            Assert.Equal("Test", list[1].Source);
            Assert.Equal("KEMAR dummy head (MIT)", list[0].Name);
        }

        [Fact]
        public void FindAndNameOf()
        {
            Assert.Null(EarProfiles.Find("no-such-profile"));
            Assert.Equal(EarProfiles.BuiltIn, EarProfiles.Find(EarProfiles.BuiltIn).Id);
            Assert.Equal("KEMAR dummy head (MIT)", EarProfiles.NameOf("no-such-profile"));
            var second = EarProfiles.List()[1];
            Assert.Equal(second.Name, EarProfiles.NameOf(second.Id));
        }
    }
}
