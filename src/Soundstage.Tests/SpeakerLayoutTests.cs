// SpeakerLayout.FromMask: the WASAPI channel mask decides names, order and directions.
// The Rust engine's SpeakerLayout::from_mask must give the same table; the cross-engine
// conformance suite (tests/conformance) compares the 7.1 case through both self-tests.
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class SpeakerLayoutTests
    {
        static void AssertLayout(SpeakerLayout l, string[] names, double[] azimuth, double[] elevation = null)
        {
            Assert.Equal(names.Length, l.Count);
            Assert.Equal(names, l.Names);
            for (int i = 0; i < names.Length; i++)
            {
                Assert.Equal(azimuth[i], l.Azimuth[i], 9);
                Assert.Equal(elevation == null ? 0 : elevation[i], l.Elevation[i], 9);
                Assert.Equal(names[i] == "LFE", l.IsLfe[i]);
            }
        }

        [Fact]
        public void StereoWithoutMaskIsFrontPairAt30Degrees()
        {
            AssertLayout(SpeakerLayout.FromMask(2, 0), new[] { "FL", "FR" }, new double[] { -30, 30 });
        }

        [Fact]
        public void MonoWithoutMaskIsCentre()
        {
            AssertLayout(SpeakerLayout.FromMask(1, 0), new[] { "FC" }, new double[] { 0 });
        }

        [Fact]
        public void QuadWithoutMaskUsesBackSpeakersAt110()
        {
            AssertLayout(SpeakerLayout.FromMask(4, 0), new[] { "FL", "FR", "BL", "BR" }, new double[] { -30, 30, -110, 110 });
        }

        [Fact]
        public void FivePointOneBackWithoutMask()
        {
            // 0x3F: back speakers and no side speakers, so the backs sit at +/-110.
            AssertLayout(SpeakerLayout.FromMask(6, 0), new[] { "FL", "FR", "FC", "LFE", "BL", "BR" }, new double[] { -30, 30, 0, 0, -110, 110 });
        }

        [Fact]
        public void FivePointOneSideMask()
        {
            // 0x60F: side speakers and no back speakers, so the sides sit at +/-110.
            AssertLayout(SpeakerLayout.FromMask(6, 0x60F), new[] { "FL", "FR", "FC", "LFE", "SL", "SR" }, new double[] { -30, 30, 0, 0, -110, 110 });
        }

        [Fact]
        public void SevenPointOneSeparatesBackAndSide()
        {
            // 0x63F with both: backs move to +/-150 and sides to +/-90.
            var expected = new[] { "FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR" };
            var az = new double[] { -30, 30, 0, 0, -150, 150, -90, 90 };
            AssertLayout(SpeakerLayout.FromMask(8, 0), expected, az);
            AssertLayout(SpeakerLayout.FromMask(8, 0x63F), expected, az);
        }

        [Fact]
        public void HeightSpeakersGetElevation()
        {
            // FL FR + TFL TFR (0x1000, 0x4000) + TC (0x800).
            AssertLayout(SpeakerLayout.FromMask(5, 0x3 | 0x800 | 0x1000 | 0x4000),
                new[] { "FL", "FR", "TC", "TFL", "TFR" },
                new double[] { -30, 30, 0, -45, 45 },
                new double[] { 0, 0, 90, 45, 45 });
        }

        [Fact]
        public void ChannelsBeyondTheMaskPlayFromTheFront()
        {
            SpeakerLayout l = SpeakerLayout.FromMask(4, 0x3);
            Assert.Equal(new[] { "FL", "FR", "CH2", "CH3" }, l.Names);
            Assert.Equal(0, l.Azimuth[2], 9);
            Assert.Equal(0, l.Azimuth[3], 9);
            Assert.False(l.IsLfe[2]);
        }

        [Fact]
        public void MaskWithMoreBitsThanChannelsStopsAtTheChannelCount()
        {
            SpeakerLayout l = SpeakerLayout.FromMask(2, 0x63F);
            Assert.Equal(new[] { "FL", "FR" }, l.Names);
        }

        [Fact]
        public void SingleSourceLayout()
        {
            SpeakerLayout l = SpeakerLayout.Single(-75);
            Assert.Equal(1, l.Count);
            Assert.Equal(-75, l.Azimuth[0], 9);
            Assert.Equal("SRC", l.Names[0]);
        }

        [Fact]
        public void DescriptionListsSpeakersWithAzimuthAndLfeWithout()
        {
            Assert.Equal("FL(-30) FR(30) FC(0) LFE BL(-110) BR(110)", SpeakerLayout.FromMask(6, 0x3F).ToString());
        }
    }
}
