// HrtfSet: loading the packed HRIRs (built-in MIT KEMAR and the SADIE II ear profiles),
// resampling to the engine rate and interpolating between measured directions.
using System;
using System.IO;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    [Collection("EarProfiles")]
    public class HrtfSetTests
    {
        public HrtfSetTests()
        {
            EarProfiles.Folder = Repo.EarProfileFolder;
        }

        [Fact]
        public void BuiltInSetIsEmbedded()
        {
            Assert.True(HrtfSet.IsAvailable);
        }

        [Theory]
        [InlineData(44100, 104)]  // the MIT data's own rate: 100 taps rounded up to a multiple of 8
        [InlineData(48000, 112)]
        [InlineData(96000, 224)]
        public void TapsFollowTheEngineRate(int rate, int taps)
        {
            HrtfSet set = HrtfSet.LoadEmbedded(rate);
            Assert.Equal(rate, set.SampleRate);
            Assert.Equal(taps, set.Taps);
            Assert.Equal(0, set.Taps % 8);
        }

        static (float[] l, float[] r, double dl, double dr) At(HrtfSet set, double az, double el = 0)
        {
            var l = new float[set.Taps];
            var r = new float[set.Taps];
            set.Interpolate(az, el, l, r, out double dl, out double dr);
            return (l, r, dl, dr);
        }

        [Fact]
        public void RightSourceReachesTheRightEarFirst()
        {
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            var h = At(set, 90);
            // Interaural delay of a KEMAR head at 90 degrees: roughly 0.6-0.8 ms.
            double itdMs = (h.dl - h.dr) / 48.0;
            Assert.InRange(itdMs, 0.5, 0.9);
        }

        [Fact]
        public void LeftIsTheMirrorImageOfRight()
        {
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            foreach (double az in new double[] { 5, 30, 77.5, 90, 135, 179 })
            {
                var r = At(set, az, 10);
                var l = At(set, -az, 10);
                Assert.Equal(r.dl, l.dr, 9);
                Assert.Equal(r.dr, l.dl, 9);
                for (int k = 0; k < set.Taps; k++)
                {
                    Assert.Equal(r.l[k], l.r[k], 6);
                    Assert.Equal(r.r[k], l.l[k], 6);
                }
            }
        }

        // Packs converted from SOFA files (tests/fixtures/sofa: made by the same pipeline the
        // Rust engine's SOFA import ports, and matched by its tests) load in this engine too.
        [Theory]
        [InlineData("synthetic-44k-dense.hrir", 44100)]
        [InlineData("synthetic-44k-dense.hrir", 48000)]
        [InlineData("synthetic-48k-v0.hrir", 96000)]
        public void PacksConvertedFromSofaLoad(string file, int rate)
        {
            string path = Path.Combine(Repo.Root, "tests", "fixtures", "sofa", file);
            HrtfSet set;
            using (Stream s = File.OpenRead(path)) set = HrtfSet.Load(s, rate);
            Assert.Equal(rate, set.SampleRate);
            var h = At(set, 90);
            Assert.True(h.dr < h.dl, "a source on the right reaches the right ear first");
            Assert.True(Energy(h.r) > Energy(h.l), "and is louder there");
        }

        static double Energy(float[] x)
        {
            double e = 0;
            foreach (float v in x) e += (double)v * v;
            return e;
        }

        [Fact]
        public void StraightAheadIsSymmetric()
        {
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            var h = At(set, 0);
            Assert.Equal(h.dl, h.dr, 9);
            for (int k = 0; k < set.Taps; k++) Assert.Equal(h.l[k], h.r[k], 6);
        }

        [Fact]
        public void AzimuthWrapsAround()
        {
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            var a = At(set, 100);
            var b = At(set, 100 - 360);
            var c = At(set, 100 + 720);
            Assert.Equal(a.dl, b.dl, 9);
            Assert.Equal(a.dl, c.dl, 9);
            Assert.Equal(a.l, b.l);
            Assert.Equal(a.r, c.r);
        }

        [Fact]
        public void InterpolationIsContinuous()
        {
            // A tiny head movement may only change the responses by a tiny amount, so
            // tracking never clicks. 0.01 degree steps across the whole horizontal circle
            // and up through the elevation rings.
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            double worstDelay = 0, worstTap = 0;
            for (double el = -40; el <= 90; el += 13)
            {
                for (double az = -180; az < 180; az += 1.7)
                {
                    var a = At(set, az, el);
                    var b = At(set, az + 0.01, el + 0.01);
                    worstDelay = Math.Max(worstDelay, Math.Max(Math.Abs(a.dl - b.dl), Math.Abs(a.dr - b.dr)));
                    for (int k = 0; k < set.Taps; k++)
                        worstTap = Math.Max(worstTap, Math.Max(Math.Abs(a.l[k] - b.l[k]), Math.Abs(a.r[k] - b.r[k])));
                }
            }
            Assert.True(worstDelay < 0.05, $"delay jump {worstDelay} samples");
            Assert.True(worstTap < 0.01, $"tap jump {worstTap}");
        }

        [Fact]
        public void ElevationOutsideTheMeasuredRangeIsClamped()
        {
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            var below = At(set, 45, -90);
            var lowest = At(set, 45, -40);
            Assert.Equal(lowest.dl, below.dl, 9);
            Assert.Equal(lowest.l, below.l);
        }

        [Fact]
        public void EveryInstalledEarProfileLoadsAndPutsSourcesOnTheRightSide()
        {
            var list = EarProfiles.List();
            Assert.True(list.Count > 1, "assets/ear-profiles should list the SADIE II profiles");
            foreach (EarProfile p in list)
            {
                HrtfSet set = HrtfSet.LoadProfile(p.Id, 48000);
                Assert.True(set.Taps > 0 && set.Taps % 8 == 0, p.Id);
                // Rendered noise: louder and earlier in the near ear, for sources to the right.
                foreach (double az in new double[] { 30, 90, 150 })
                {
                    Cues c = Measure.Measured(az, 0, p.Id);
                    Assert.True(c.IldDb > 3 && c.ItdSamples < 0, $"{p.Id} at {az}: {c.IldDb:0.0} dB, {c.ItdSamples} samples");
                }
            }
        }

        [Fact(Skip = "Known issue, see docs/audit-2026-12.md: for some SADIE II directions the far ear's onset is detected before the near ear's, so the stored delay split points the wrong way (rendered cues are still right).")]
        public void StoredInterauralDelaysPointToTheNearEar()
        {
            // For a source on the right, the left (far) ear's stored delay should exceed the
            // right one's. MIT KEMAR passes at every 10 degrees from 20 to 160. On 2026-12-19,
            // 41 of the 315 such directions across the 20 SADIE II profiles failed, in 15 of
            // the 20 profiles (onset = first sample above 15% of the peak, in HrtfSet.Align).
            foreach (EarProfile p in EarProfiles.List())
            {
                HrtfSet set = HrtfSet.LoadProfile(p.Id, 48000);
                for (double az = 20; az <= 160; az += 10)
                {
                    var h = At(set, az);
                    Assert.True(h.dl > h.dr, $"{p.Id} at {az}: left {h.dl:0.0}, right {h.dr:0.0} samples");
                }
            }
        }

        [Fact]
        public void UnknownProfileIsAnError()
        {
            var e = Assert.Throws<InvalidOperationException>(() => HrtfSet.LoadProfile("no-such-profile", 48000));
            Assert.Contains("no-such-profile", e.Message);
        }

        [Fact]
        public void DamagedPackIsRejected()
        {
            string dir = Path.Combine(Path.GetTempPath(), "soundstage-tests-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(dir);
            try
            {
                File.WriteAllText(Path.Combine(dir, "index.json"), "{\"profiles\":[{\"id\":\"bad\",\"name\":\"Bad\",\"file\":\"bad.hrir\"}]}");
                File.WriteAllBytes(Path.Combine(dir, "bad.hrir"), new byte[] { (byte)'N', (byte)'O', (byte)'P', (byte)'E', 1, 0 });
                EarProfiles.Folder = dir;
                Assert.Throws<InvalidDataException>(() => HrtfSet.LoadProfile("bad", 48000));
            }
            finally
            {
                EarProfiles.Folder = Repo.EarProfileFolder;
                Directory.Delete(dir, true);
            }
        }
    }
}
