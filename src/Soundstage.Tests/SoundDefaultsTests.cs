// SoundDefaults: the classic engine's "Use Soundstage defaults" (the settings file's
// "UseDefaults" object). The Rust engine's rules are in engine/src/service/use_defaults.rs.
using System.Text.Json;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class SoundDefaultsTests
    {
        static JsonElement Json(string text) => JsonDocument.Parse(text).RootElement.Clone();

        [Fact]
        public void OffPlaysTheUsersSettings()
        {
            var s = SoundDefaults.Effective(false, false, "sadie-h3", 42, false);
            Assert.False(s.MeasuredModel);
            Assert.Equal("sadie-h3", s.EarProfile);
            Assert.Equal(42, s.RoomPercent);
            Assert.False(s.MatchDirect);
        }

        [Fact]
        public void OnPlaysTheDefaultsAndOffRestoresExactly()
        {
            for (int i = 0; i < 3; i++)
            {
                var on = SoundDefaults.Effective(true, false, "sadie-h3", 42, false);
                Assert.True(on.MeasuredModel);
                Assert.Equal(EarProfiles.BuiltIn, on.EarProfile);
                Assert.Equal(15, on.RoomPercent);
                Assert.True(on.MatchDirect);
                var off = SoundDefaults.Effective(false, false, "sadie-h3", 42, false);
                Assert.Equal("sadie-h3", off.EarProfile);
                Assert.Equal(42, off.RoomPercent);
            }
        }

        [Fact]
        public void TheObjectIsReadSafely()
        {
            Assert.True(SoundDefaults.EnabledFrom(Json("{\"Enabled\":true}")));
            Assert.False(SoundDefaults.EnabledFrom(Json("{\"Enabled\":\"yes\"}")));
            Assert.False(SoundDefaults.EnabledFrom(Json("[true]")));
            Assert.Equal("viking-t", SoundDefaults.PreviousEarProfileFrom(Json("{\"PreviousEarProfile\":\"viking-t\"}")));
            Assert.Null(SoundDefaults.PreviousEarProfileFrom(Json("{\"PreviousEarProfile\":\"..\\\\x y\"}")));
            Assert.Null(SoundDefaults.PreviousEarProfileFrom(Json("{\"PreviousEarProfile\":3}")));
        }

        [Fact]
        public void WritingKeepsUnknownFieldsAndANewerVersion()
        {
            var next = SoundDefaults.With(Json("{\"Version\":3,\"Enabled\":false,\"Later\":[1,2]}"), true, "sadie-d2");
            Assert.Equal("{\"Version\":3,\"Enabled\":true,\"PreviousEarProfile\":\"sadie-d2\",\"Later\":[1,2]}", next.GetRawText());
            // the Rust engine's layout for a fresh object
            Assert.Equal("{\"Version\":1,\"Enabled\":false,\"PreviousEarProfile\":null}", SoundDefaults.With(null, false, null).GetRawText());
            Assert.Equal("{\"Version\":1,\"Enabled\":true,\"PreviousEarProfile\":null}", SoundDefaults.With(Json("\"junk\""), true, null).GetRawText());
        }

        [Fact]
        public void ChoosingTheDefaultEarProfileRemembersThePreviousOne()
        {
            string prev = SoundDefaults.NoteEarChoice(null, "sadie-d2", EarProfiles.BuiltIn);
            Assert.Equal("sadie-d2", prev);
            Assert.Equal("sadie-d2", SoundDefaults.NoteEarChoice(prev, EarProfiles.BuiltIn, EarProfiles.BuiltIn));
            Assert.Null(SoundDefaults.NoteEarChoice(prev, EarProfiles.BuiltIn, "viking-t"));
        }

        [Fact]
        public void TheClassicEngineCoversWhatItHas()
        {
            Assert.Equal(new[] { "earProfile", "measuredModel", "room", "matchDirect" }, SoundDefaults.Covers);
        }
    }
}
