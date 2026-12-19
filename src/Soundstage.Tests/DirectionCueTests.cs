// Direction cues of both renderers: a source on one side must be louder and earlier in
// that ear, a centred one must be balanced, turning the head must move sources the other
// way, and left and right must mirror each other. Tolerances are stated per test.
using System;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class DirectionCueTests
    {
        public static TheoryData<string> Renderers => new TheoryData<string> { "simple", "measured" };

        static Cues Cue(string renderer, double az, double yaw) =>
            renderer == "simple" ? Measure.Simple(az, yaw) : Measure.Measured(az, yaw);

        [Theory]
        [MemberData(nameof(Renderers))]
        public void SourceOnTheRightIsLouderAndEarlierOnTheRight(string renderer)
        {
            Cues c = Cue(renderer, 90, 0);
            Assert.True(c.IldDb > 10, $"ILD {c.IldDb:0.0} dB");
            // About 0.7 ms at 48 kHz for a human-sized head.
            Assert.InRange(c.ItdSamples, -40, -25);
        }

        [Theory]
        [MemberData(nameof(Renderers))]
        public void FrontAndBackAreCentred(string renderer)
        {
            foreach (double az in new double[] { 0, 180 })
            {
                Cues c = Cue(renderer, az, 0);
                Assert.True(Math.Abs(c.IldDb) < 0.5, $"az {az}: ILD {c.IldDb:0.00} dB");
                Assert.Equal(0, c.ItdSamples);
            }
        }

        [Theory]
        [MemberData(nameof(Renderers))]
        public void LeftMirrorsRight(string renderer)
        {
            foreach (double az in new double[] { 30, 60, 90, 120, 150 })
            {
                Cues r = Cue(renderer, az, 0), l = Cue(renderer, -az, 0);
                // The measured set stores one side and mirrors it; the head model is symmetric.
                Assert.True(Math.Abs(r.IldDb + l.IldDb) < 0.2, $"az {az}: {r.IldDb:0.00} vs {l.IldDb:0.00} dB");
                Assert.Equal(-r.ItdSamples, l.ItdSamples);
            }
        }

        [Theory]
        [MemberData(nameof(Renderers))]
        public void TurningTheHeadMovesTheSourceTheOtherWay(string renderer)
        {
            Cues right = Cue(renderer, 0, 30);  // head turned right: source now on the left
            Cues left = Cue(renderer, 0, -30);
            Assert.True(right.IldDb < -3 && right.ItdSamples > 0, $"turned right: {right.IldDb:0.0} dB, {right.ItdSamples}");
            Assert.True(left.IldDb > 3 && left.ItdSamples < 0, $"turned left: {left.IldDb:0.0} dB, {left.ItdSamples}");
            // Facing a source at 30 degrees puts it straight ahead again.
            Cues facing = Cue(renderer, 30, 30);
            Assert.True(Math.Abs(facing.IldDb) < 0.5, $"facing: {facing.IldDb:0.00} dB");
            Assert.Equal(0, facing.ItdSamples);
        }

        [Theory]
        [MemberData(nameof(Renderers))]
        public void HeadTurnMatchesTheEquivalentSourceDirection(string renderer)
        {
            // A source at 0 with the head at yaw 40 is rendered exactly like a source at -40
            // with the head straight. Match direct is off for the measured renderer: its
            // correction filter is designed from the layout's own speaker directions, so the
            // two layouts would get different (intended) tone corrections.
            foreach (double yaw in new double[] { 15, 40, 75, 120 })
            {
                Cues turned, moved;
                if (renderer == "simple")
                {
                    turned = Measure.Simple(0, yaw);
                    moved = Measure.Simple(-yaw, 0);
                }
                else
                {
                    turned = Unmatched(0, yaw);
                    moved = Unmatched(-yaw, 0);
                }
                Assert.True(Math.Abs(turned.IldDb - moved.IldDb) < 0.01, $"yaw {yaw}: {turned.IldDb:0.000} vs {moved.IldDb:0.000} dB");
                Assert.Equal(moved.ItdSamples, turned.ItdSamples);
            }
        }

        static Cues Unmatched(double az, double yaw)
        {
            SpeakerLayout layout = SpeakerLayout.Single(az);
            var dsp = new HrtfBinaural(Measure.Rate, layout, new FixedHead { Yaw = yaw }, new RenderSettings { Room = 0, MatchDirect = false });
            return Measure.Render(dsp, layout, 0);
        }

        [Theory]
        [MemberData(nameof(Renderers))]
        public void EverySevenPointOneChannelLandsOnItsSide(string renderer)
        {
            SpeakerLayout layout = SpeakerLayout.FromMask(8, 0x63F);
            for (int i = 0; i < layout.Count; i++)
            {
                IRenderer dsp = renderer == "simple"
                    ? new Binaural(Measure.Rate, layout, new FixedHead())
                    : new HrtfBinaural(Measure.Rate, layout, new FixedHead(), new RenderSettings { Room = 0 });
                Cues c = Measure.Render(dsp, layout, i);
                double az = layout.Azimuth[i];
                string what = $"{layout.Names[i]}: {c.IldDb:0.0} dB, {c.ItdSamples} samples";
                if (layout.IsLfe[i] || Math.Abs(az) < 1 || Math.Abs(az) > 179)
                {
                    Assert.True(Math.Abs(c.IldDb) < 0.5 && c.ItdSamples == 0, what);
                }
                else if (az > 0)
                {
                    Assert.True(c.IldDb > 3 && c.ItdSamples < 0, what);
                }
                else
                {
                    Assert.True(c.IldDb < -3 && c.ItdSamples > 0, what);
                }
            }
        }

        [Fact]
        public void MeasuredModelTellsFrontFromBackByTone()
        {
            // The head model has no pinna-based front/back cue; the measured one must. Same
            // test as the self-test: back-left minus front-left in the left ear, relative to
            // each direction's 0.5-2 kHz band; some band must differ by more than 2 dB.
            double[] front = Bands(-30), back = Bands(-150);
            double largest = 0;
            for (int i = 1; i < front.Length; i++) largest = Math.Max(largest, Math.Abs((back[i] - back[0]) - (front[i] - front[0])));
            Assert.True(largest > 2.0, $"largest band difference {largest:0.0} dB");
        }

        static double[] Bands(double az)
        {
            const int n = 19200, win = 1024;
            var dsp = new HrtfBinaural(Measure.Rate, SpeakerLayout.Single(az), new FixedHead(), new RenderSettings { Room = 0 });
            Random rng = new Random(7);
            float[] input = new float[n];
            for (int i = 0; i < n; i++) input[i] = (float)(rng.NextDouble() * 2 - 1) * 0.3f;
            float[] output = new float[n * 2];
            dsp.Process(input, n, output);
            double[] edges = { 500, 2000, 5000, 9000, 14000 };
            double[] energy = new double[edges.Length - 1];
            var buf = new System.Numerics.Complex[win];
            for (int start = 1024; start + win <= n; start += win)
            {
                for (int i = 0; i < win; i++) buf[i] = new System.Numerics.Complex(output[(start + i) * 2], 0);
                TimbreMatch.Fft(buf, false);
                for (int band = 0; band < energy.Length; band++)
                {
                    int k0 = (int)(edges[band] * win / Measure.Rate), k1 = (int)(edges[band + 1] * win / Measure.Rate);
                    for (int k = k0; k < k1; k++) energy[band] += buf[k].Magnitude * buf[k].Magnitude / (k1 - k0);
                }
            }
            for (int band = 0; band < energy.Length; band++) energy[band] = 10 * Math.Log10(energy[band]);
            return energy;
        }

        [Fact]
        public void RoomAddsLateEnergy()
        {
            // An impulse from the front: with the room at 100% there must be clearly more
            // energy after the direct sound (later than 4 ms) than with the room off.
            double dry = LateEnergyDb(0), wet = LateEnergyDb(1);
            Assert.True(wet - dry > 20, $"late energy dry {dry:0.0} dB, room {wet:0.0} dB");
        }

        static double LateEnergyDb(float room)
        {
            const int n = 48000;
            var dsp = new HrtfBinaural(Measure.Rate, SpeakerLayout.Single(0), new FixedHead(), new RenderSettings { Room = room, MatchDirect = false });
            float[] input = new float[n];
            input[0] = 1;
            float[] output = new float[n * 2];
            dsp.Process(input, n, output);
            double e = 1e-30;
            for (int i = Measure.Rate * 4 / 1000; i < n; i++) e += output[i * 2] * output[i * 2] + output[i * 2 + 1] * output[i * 2 + 1];
            return 10 * Math.Log10(e);
        }

        [Fact]
        public void OutputStaysFiniteAndBoundedForFullScaleSevenPointOne()
        {
            SpeakerLayout layout = SpeakerLayout.FromMask(8, 0x63F);
            var dsp = new HrtfBinaural(Measure.Rate, layout, new FixedHead { Yaw = 17 }, new RenderSettings { Room = 1 });
            const int n = 9600;
            var rng = new Random(5);
            float[] input = new float[n * 8];
            for (int i = 0; i < input.Length; i++) input[i] = rng.NextDouble() < 0.5 ? -1f : 1f;
            float[] output = new float[n * 2];
            dsp.Process(input, n, output);
            foreach (float v in output)
            {
                Assert.False(float.IsNaN(v) || float.IsInfinity(v));
                Assert.InRange(v, -16f, 16f);
            }
        }
    }
}
