// The delay each renderer reports adding (IRenderer.LatencyFrames), which the classic
// engine counts in its delay figure: it must match where a front impulse actually arrives,
// follow the tone match live and scale with the sample rate.
using System;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class RenderLatencyTests
    {
        static float[] Render(IRenderer r, int frames)
        {
            var input = new float[frames];
            input[0] = 1f;
            var output = new float[frames * 2];
            r.Process(input, frames, output);
            return output;
        }

        /// <summary>Where the output first reaches 15% of its peak in either ear (the onset
        /// rule the HRIR set uses), with the crossing interpolated.</summary>
        static double Onset(float[] stereo)
        {
            double best = double.MaxValue;
            for (int ear = 0; ear < 2; ear++)
            {
                int n = stereo.Length / 2;
                float peak = 0;
                for (int i = 0; i < n; i++) peak = Math.Max(peak, Math.Abs(stereo[2 * i + ear]));
                float thr = 0.15f * peak;
                for (int i = 0; i < n; i++)
                {
                    float v = Math.Abs(stereo[2 * i + ear]);
                    if (v < thr) continue;
                    double at = i;
                    if (i > 0)
                    {
                        float a = Math.Abs(stereo[2 * (i - 1) + ear]);
                        at = i - 1 + Math.Clamp((thr - a) / (v - a), 0.0, 1.0);
                    }
                    best = Math.Min(best, at);
                    break;
                }
            }
            return best;
        }

        [Theory]
        [InlineData(44100)]
        [InlineData(48000)]
        [InlineData(96000)]
        public void MeasuredRendererReportsWhereAFrontImpulseArrives(int rate)
        {
            var settings = new RenderSettings { Room = 0, MatchDirect = false };
            var r = new HrtfBinaural(rate, SpeakerLayout.Single(0), new FixedHead(), settings);
            double off = r.LatencyFrames;
            double onset = Onset(Render(r, rate / 10));
            // Within two samples: the 4-point delay interpolation spreads a fractional delay
            // over the samples around it.
            Assert.True(Math.Abs(onset - off) <= 2.0, $"{rate} Hz: onset {onset:0.00}, reported {off:0.00}");
            Assert.True(off < 0.6e-3 * rate, $"{rate} Hz: {off:0.00} samples is more than filter offsets");

            // The tone match is a 512-tap symmetric filter: 256 samples more, at every rate.
            settings.MatchDirect = true;
            Assert.Equal(256.0, r.LatencyFrames - off, 9);
            settings.MatchDirect = false;
            Assert.Equal(off, r.LatencyFrames, 9);
        }

        [Theory]
        [InlineData(44100)]
        [InlineData(48000)]
        [InlineData(96000)]
        public void SimpleRendererReportsTheFrontEarDelay(int rate)
        {
            var r = new Binaural(rate, SpeakerLayout.Single(0), new FixedHead());
            Assert.Equal(0.0875 / 343.0 * rate, r.LatencyFrames, 9);
            float[] out2 = Render(r, 2048);
            int first = 0;
            while (Math.Abs(out2[2 * first]) < 1e-6f && Math.Abs(out2[2 * first + 1]) < 1e-6f) first++;
            // The fractional delay spreads the impulse over floor and floor + 1; pinna echoes
            // only come later.
            Assert.Equal((int)Math.Floor(r.LatencyFrames), first);
        }
    }
}
