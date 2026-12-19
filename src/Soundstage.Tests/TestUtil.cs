// Shared helpers: where the repository is, and the same direction-cue measurement the
// engines' self-tests use (interaural level and time differences of rendered noise).
using System;
using System.IO;
using Soundstage.Engine;

namespace Soundstage.Tests
{
    static class Repo
    {
        /// <summary>The repository root: the first folder above the test binaries that holds
        /// Soundstage.slnx.</summary>
        public static string Root
        {
            get
            {
                string dir = AppContext.BaseDirectory;
                while (dir != null)
                {
                    if (File.Exists(Path.Combine(dir, "Soundstage.slnx"))) return dir;
                    dir = Path.GetDirectoryName(dir.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar));
                }
                throw new InvalidOperationException("Soundstage.slnx not found above " + AppContext.BaseDirectory);
            }
        }

        public static string EarProfileFolder => Path.Combine(Root, "assets", "ear-profiles");
    }

    /// <summary>Interaural cues of one rendered channel.</summary>
    struct Cues
    {
        /// <summary>Right minus left energy, dB. Positive: louder on the right.</summary>
        public double IldDb;
        /// <summary>Lag of the right ear behind the left, samples. Negative: right ear first.</summary>
        public int ItdSamples;
    }

    static class Measure
    {
        public const int Rate = 48000;

        /// <summary>Renders seeded white noise on one channel of a layout and returns the
        /// cues, exactly as SelfTest.Check does (9600 frames, lag search +/-48 samples).</summary>
        public static Cues Render(IRenderer dsp, SpeakerLayout layout, int channel)
        {
            const int n = 9600;
            int ch = layout.Count;
            Random rng = new Random(7);
            float[] input = new float[n * ch];
            for (int i = 0; i < n; i++) input[i * ch + channel] = (float)(rng.NextDouble() * 2 - 1) * 0.3f;
            float[] output = new float[n * 2];
            dsp.Process(input, n, output);
            return CuesOf(output, n);
        }

        public static Cues CuesOf(float[] output, int n)
        {
            double eL = 1e-30, eR = 1e-30;
            for (int i = 0; i < n; i++) { eL += output[i * 2] * output[i * 2]; eR += output[i * 2 + 1] * output[i * 2 + 1]; }
            int bestLag = 0;
            double best = double.MinValue;
            for (int lag = -48; lag <= 48; lag++)
            {
                double acc = 0;
                for (int i = 64; i < n - 64; i++) acc += output[i * 2] * output[(i + lag) * 2 + 1];
                if (acc > best) { best = acc; bestLag = lag; }
            }
            return new Cues { IldDb = 10 * Math.Log10(eR / eL), ItdSamples = bestLag };
        }

        public static Cues Simple(double az, double yaw)
        {
            SpeakerLayout layout = SpeakerLayout.Single(az);
            return Render(new Binaural(Rate, layout, new FixedHead { Yaw = yaw }), layout, 0);
        }

        public static Cues Measured(double az, double yaw, string profile = EarProfiles.BuiltIn)
        {
            SpeakerLayout layout = SpeakerLayout.Single(az);
            var dsp = new HrtfBinaural(profile, Rate, layout, new FixedHead { Yaw = yaw }, new RenderSettings { Room = 0 });
            return Render(dsp, layout, 0);
        }
    }
}
