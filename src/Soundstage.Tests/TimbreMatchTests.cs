// TimbreMatch: the correction filter that brings the spatial mix's tone and level close to
// plain playback, and the FFT it is designed with.
using System;
using System.Numerics;
using Soundstage.Engine;
using Xunit;

namespace Soundstage.Tests
{
    public class TimbreMatchTests
    {
        [Fact]
        public void FftRoundTripRestoresTheSignal()
        {
            var rng = new Random(1);
            var x = new Complex[1024];
            for (int i = 0; i < x.Length; i++) x[i] = new Complex(rng.NextDouble() - 0.5, rng.NextDouble() - 0.5);
            var y = (Complex[])x.Clone();
            TimbreMatch.Fft(y, false);
            TimbreMatch.Fft(y, true);
            for (int i = 0; i < x.Length; i++) Assert.True((x[i] - y[i]).Magnitude < 1e-12, $"bin {i}");
        }

        [Fact]
        public void FftOfASineHasOnePeak()
        {
            const int n = 256;
            var x = new Complex[n];
            for (int i = 0; i < n; i++) x[i] = Math.Sin(2 * Math.PI * 10 * i / n);
            TimbreMatch.Fft(x, false);
            Assert.Equal(n / 2.0, x[10].Magnitude, 9);
            Assert.Equal(n / 2.0, x[n - 10].Magnitude, 9);
            for (int k = 0; k < n; k++)
                if (k != 10 && k != n - 10) Assert.True(x[k].Magnitude < 1e-9, $"bin {k}");
        }

        [Fact]
        public void FilterIsLinearPhaseCentredAndReported()
        {
            // 512 taps, centred on tap 256 (5.3 ms of latency at 48 kHz). The class comment
            // says "odd length"; the length is even and the response is mirrored around tap
            // 256, with the Hann window centred half a tap earlier, so the mirror is close
            // but not exact.
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            TimbreMatch m = TimbreMatch.Build(set, SpeakerLayout.FromMask(2, 0x3), 0.6, 48000);
            int n = m.Taps.Length, c = n / 2;
            Assert.Equal(512, n);
            float peak = 0;
            int at = 0;
            for (int k = 0; k < n; k++)
            {
                Assert.False(float.IsNaN(m.Taps[k]) || float.IsInfinity(m.Taps[k]));
                if (Math.Abs(m.Taps[k]) > peak) { peak = Math.Abs(m.Taps[k]); at = k; }
            }
            Assert.Equal(c, at);
            for (int j = 1; j < c; j++) Assert.True(Math.Abs(m.Taps[c + j] - m.Taps[c - j]) <= 0.01 * peak, $"tap {c}+/-{j}");
            Assert.True(m.Gain > 0 && !float.IsInfinity(m.Gain));
            Assert.Equal(m.ReportHz.Length, m.ReportDb.Length);
            for (int i = 1; i < m.ReportHz.Length; i++) Assert.True(m.ReportHz[i] > m.ReportHz[i - 1]);
            Assert.All(m.ReportDb, d => Assert.InRange(d, -24, 24));
        }

        [Fact]
        public void MatchDirectBringsTheStereoMixWithinTwoAndAHalfDecibels()
        {
            // The self-test's criterion: per octave from 63 Hz to 12 kHz, the worst deviation
            // from plain playback with the match on is under 2.5 dB and under half of the
            // worst deviation with it off.
            double[] off = StereoResponse(false), on = StereoResponse(true);
            double worstOff = 0, worstOn = 0;
            for (int i = 0; i < off.Length; i++)
            {
                worstOff = Math.Max(worstOff, Math.Abs(off[i]));
                worstOn = Math.Max(worstOn, Math.Abs(on[i]));
            }
            Assert.True(worstOn < 2.5, $"worst with match {worstOn:0.0} dB");
            Assert.True(worstOn < 0.5 * worstOff, $"worst {worstOff:0.0} -> {worstOn:0.0} dB");
        }

        static double[] StereoResponse(bool match)
        {
            const int sr = 48000, win = 8192, frames = 6;
            SpeakerLayout layout = SpeakerLayout.FromMask(2, 0x3);
            var dsp = new HrtfBinaural(sr, layout, new FixedHead(), new RenderSettings { Room = 0, MatchDirect = match });
            var rng = new Random(11);
            float[] input = new float[win * 2];
            float[] output = new float[win * 2];
            double[] centres = { 63, 125, 250, 500, 1000, 2000, 4000, 8000, 12000 };
            double[] inPow = new double[centres.Length], outPow = new double[centres.Length];
            for (int f = 0; f <= frames; f++)
            {
                for (int i = 0; i < input.Length; i++) input[i] = (float)(rng.NextDouble() * 2 - 1) * 0.25f;
                dsp.Process(input, win, output);
                if (f == 0) continue; // let the filters settle
                var xi = new Complex[win];
                var xo = new Complex[win];
                for (int i = 0; i < win; i++)
                {
                    double w = 0.5 - 0.5 * Math.Cos(2 * Math.PI * i / (win - 1));
                    xi[i] = new Complex((input[i * 2] + input[i * 2 + 1]) * w, 0);
                    xo[i] = new Complex((output[i * 2] + output[i * 2 + 1]) * w, 0);
                }
                TimbreMatch.Fft(xi, false);
                TimbreMatch.Fft(xo, false);
                for (int band = 0; band < centres.Length; band++)
                {
                    double lo = centres[band] / Math.Sqrt(2), hi = centres[band] * Math.Sqrt(2);
                    int k0 = Math.Max(1, (int)(lo * win / sr)), k1 = Math.Min(win / 2 - 1, (int)(hi * win / sr));
                    for (int k = k0; k <= k1; k++)
                    {
                        inPow[band] += xi[k].Magnitude * xi[k].Magnitude;
                        outPow[band] += xo[k].Magnitude * xo[k].Magnitude;
                    }
                }
            }
            var db = new double[centres.Length];
            for (int i = 0; i < centres.Length; i++) db[i] = 10 * Math.Log10(Math.Max(outPow[i], 1e-20) / Math.Max(inPow[i], 1e-20));
            return db;
        }

        [Fact]
        public void ProcessingAnImpulseReturnsTheTaps()
        {
            HrtfSet set = HrtfSet.LoadEmbedded(48000);
            TimbreMatch m = TimbreMatch.Build(set, SpeakerLayout.FromMask(2, 0x3), 0.6, 48000);
            int n = m.Taps.Length;
            float[] l = new float[n], r = new float[n];
            l[0] = 1;
            r[0] = -1;
            m.Process(l, r, n);
            for (int k = 0; k < n; k++)
            {
                Assert.Equal(m.Taps[k], l[k], 6);
                Assert.Equal(-m.Taps[k], r[k], 6);
            }
        }
    }
}
