// EngineHost: captures a (virtual) surround device in loopback, renders it
// binaurally with head tracking and plays the result on the headphones.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

namespace Soundstage.Engine
{
    public sealed class AudioDeviceInfo
    {
        public string Id { get; set; }
        public string Name { get; set; }
        public int Channels { get; set; }
        public int SampleRate { get; set; }
        /// <summary>Channel mask of the format the device is set to now.</summary>
        public uint ChannelMask { get; set; }
        /// <summary>The most channels the driver accepts (8, 6 or 2; 0 if unknown).</summary>
        public int MaxChannels { get; set; }
        /// <summary>"headphones", "headset", "speakers", "virtual" or "other" (OutputChoice).</summary>
        public string Kind { get; set; }

        /// <summary>"Stereo", "5.1 surround", "7.1 surround" or "N channels".</summary>
        public static string LayoutName(int channels)
        {
            switch (channels)
            {
                case 1: return "Mono";
                case 2: return "Stereo";
                case 6: return "5.1 surround";
                case 8: return "7.1 surround";
                default: return channels + " channels";
            }
        }

        public override string ToString() { return Name; }
    }

    public sealed class EngineOptions
    {
        /// <summary>Endpoint id of the device to capture; falls back to SourceName.</summary>
        public string SourceId;
        public string SourceName = "Steam Streaming Speakers";
        /// <summary>Endpoint id of the headphones; falls back to OutputName.</summary>
        public string OutputId;
        public string OutputName = "WH-1000XM6";
        public string TrackerPath;
        public int Port = 4242;
        public bool UseTracker = true;
        public bool Bypass;
        /// <summary>Ignore the source device and play test noise from DemoAzimuth.</summary>
        public bool Demo;
        public double DemoAzimuth;
        /// <summary>With Demo: a channel mask (e.g. 0x63F for 7.1) whose speakers the test
        /// noise visits one after another. 0 keeps the single source at DemoAzimuth.</summary>
        public uint DemoMask;
        /// <summary>Use the mathematical head model instead of measured ear responses.</summary>
        public bool SimpleModel;
        /// <summary>Which measured ear responses to use (see EarProfiles).</summary>
        public string EarProfile = EarProfiles.BuiltIn;
        /// <summary>Play test noise into the source device to exercise the full chain.</summary>
        public bool FeedTest;
        /// <summary>How much audio to keep queued: Lowest delay, Balanced or Safest.</summary>
        public LatencyMode Latency = LatencyMode.Lowest;
        public int FeedChannel;
    }

    /// <summary>How much audio the engine keeps queued between capture and headphones.
    /// Less is less delay; more rides out a busy PC without dropouts.</summary>
    public enum LatencyMode { Lowest = 0, Balanced = 1, Safest = 2 }

    /// <summary>Queue sizes, in milliseconds, for one latency mode.</summary>
    public struct LatencyPlan
    {
        /// <summary>Audio held between the processing thread and the output thread.</summary>
        public double RingMs;
        /// <summary>Most the ring may grow to by itself after dropouts.</summary>
        public double RingMaxMs;
        /// <summary>Audio kept queued in the headphones' own Windows buffer.</summary>
        public double OutputMs;

        public static LatencyPlan For(LatencyMode mode)
        {
            switch (mode)
            {
                case LatencyMode.Safest: return new LatencyPlan { RingMs = 35, RingMaxMs = 60, OutputMs = 30 };
                case LatencyMode.Balanced: return new LatencyPlan { RingMs = 18, RingMaxMs = 45, OutputMs = 15 };
                default: return new LatencyPlan { RingMs = 8, RingMaxMs = 35, OutputMs = 10 };
            }
        }
    }

    public struct EngineStatus
    {
        public bool Running;
        public double Yaw, Pitch, Roll;
        public double TrackerRate;
        public double InputDb, OutputDb;
        public double BufferMs, AdjustPercent;
        public int Underruns;
        /// <summary>Everything the engine adds between capture and headphones: the source
        /// device's packet, the queue, the output buffer and the renderer (Bluetooth comes on
        /// top). The sum of the parts below; this engine has no processing chain.</summary>
        public double LatencyMs;
        public double CaptureMs, OutputBufferMs, ProcessingMs, RenderMs;
        /// <summary>The queue size the engine is aiming for now (it grows after dropouts).</summary>
        public double TargetMs;
        /// <summary>Peak level per source channel since the last call, 0..1 (null when stopped).</summary>
        public float[] ChannelPeaks;
    }

    public sealed class EngineHost
    {
        static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

        readonly object _gate = new object();
        Thread _thread;
        volatile bool _quit;
        volatile bool _running;
        float _inPeak, _outPeak;
        volatile float[] _chanPeak;
        StereoRing _ring;
        volatile IRenderer _renderer;
        volatile bool _demo;              // the test sound ignores Bypass
        int _sourceRate;
        volatile float _outputMs, _packetMs;
        int _lastSamples;
        readonly Stopwatch _statusClock = Stopwatch.StartNew();
        double _lastStatusTime;
        volatile float _lastRateF;
        double _lastRate { get { return _lastRateF; } set { _lastRateF = (float)value; } }

        /// <summary>Head pose and its tuning; lives across sessions so settings stick.</summary>
        public HeadPose Pose { get; private set; }
        public SpeakerLayout Layout { get; private set; }
        /// <summary>Renderer settings that apply immediately, even while running.</summary>
        public RenderSettings Render { get; private set; }
        /// <summary>When true the capture is passed straight to the headphones unprocessed.</summary>
        public volatile bool Bypass;
        public bool IsRunning { get { return _running; } }
        /// <summary>Tracker updates per second as last measured by GetStatus (0 when stopped).
        /// Unlike GetStatus this does not reset the level peaks, so any thread may read it.</summary>
        public double TrackerRate { get { return _running ? _lastRate : 0; } }

        /// <summary>Informational messages (device names, tracker state).</summary>
        public event Action<string> Log;
        /// <summary>The session ended because of an error.</summary>
        public event Action<string> Faulted;
        /// <summary>IsRunning changed.</summary>
        public event Action StateChanged;

        public EngineHost()
        {
            Pose = new HeadPose();
            Render = new RenderSettings();
        }

        public static List<AudioDeviceInfo> ListOutputs()
        {
            return ListOutputs(null);
        }

        /// <summary>Lists playback devices. Finding the most channels a device accepts means
        /// asking its driver about many formats, which is slow; pass a cache (endpoint id to
        /// channel count) so each device is asked only once per run.</summary>
        public static List<AudioDeviceInfo> ListOutputs(IDictionary<string, int> maxChannelsCache)
        {
            List<AudioDeviceInfo> result = new List<AudioDeviceInfo>();
            foreach (AudioEndpoint ep in Wasapi.RenderEndpoints())
            {
                AudioDeviceInfo info = new AudioDeviceInfo { Id = ep.Id, Name = ep.Name, Kind = OutputChoice.KindOf(ep.Name, Wasapi.FormFactor(ep)) };
                try
                {
                    WaveFormat f = Wasapi.MixFormat(ep);
                    info.Channels = f.Channels;
                    info.SampleRate = f.SampleRate;
                    info.ChannelMask = f.ChannelMask;
                    int max;
                    if (maxChannelsCache != null && ep.Id != null && maxChannelsCache.TryGetValue(ep.Id, out max) && max > 0)
                    {
                        info.MaxChannels = max;
                    }
                    else
                    {
                        info.MaxChannels = Wasapi.MaxChannels(ep);
                        if (maxChannelsCache != null && ep.Id != null && info.MaxChannels > 0) maxChannelsCache[ep.Id] = info.MaxChannels;
                    }
                }
                catch (Exception) { }
                result.Add(info);
            }
            return result;
        }

        /// <summary>Ids of the playback devices present now, without asking their drivers
        /// anything (cheap enough to poll). Null if Windows could not list them.</summary>
        public static List<string> OutputIds()
        {
            try { return Wasapi.RenderIds(); }
            catch (Exception) { return null; }
        }

        /// <summary>The status line while running. Tracking is "active" only once samples
        /// arrive; the tracker gets 3 seconds before it is called missing.</summary>
        public static string RunningStatus(bool testing, bool tracking, double trackerRate, double seconds, out bool trackerMissing)
        {
            bool waiting = tracking && trackerRate < 1;
            trackerMissing = waiting && seconds > 3;
            if (testing) return "Playing test sound";
            if (trackerMissing) return "On · no head tracking";
            if (waiting) return "On · looking for head tracker";
            return tracking ? "On · head tracking active" : "On · head tracking off";
        }

        /// <summary>Id of the playback device Windows currently uses, or null.</summary>
        public static string GetDefaultOutputId()
        {
            try { return Wasapi.DefaultRenderId(); }
            catch (Exception) { return null; }
        }

        /// <summary>Makes a playback device the Windows default. False if Windows refused.</summary>
        public static bool SetDefaultOutput(string id)
        {
            return !string.IsNullOrEmpty(id) && Wasapi.SetDefaultRender(id);
        }

        /// <summary>Locates sony-head-tracker.exe: an explicit path, a copy placed next to the
        /// app, or the copy bundled in this build. Nothing else is searched, so a stray file in
        /// a parent folder can never be picked up and run (the repair step runs it elevated).</summary>
        public static string FindTracker(string hint)
        {
            if (!string.IsNullOrEmpty(hint) && File.Exists(hint)) return Path.GetFullPath(hint);
            string direct = Path.Combine(AppContext.BaseDirectory, "sony-head-tracker.exe");
            if (File.Exists(direct)) return direct;
            return TrackerBundle.Ensure();
        }

        /// <summary>Runs the tracker's own repair step (Windows shows one admin prompt).</summary>
        public static int RepairTracker(string trackerPath)
        {
            string path = FindTracker(trackerPath);
            if (path == null) return -1;
            ProcessStartInfo psi = new ProcessStartInfo(path, "repair");
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            using (Process p = Process.Start(psi))
            {
                p.WaitForExit(120000);
                return p.HasExited ? p.ExitCode : -2;
            }
        }

        /// <summary>Increases by one for every session started; lets callers tell a fault
        /// from an old session apart from one in the current session.</summary>
        public int Session { get { return _session; } }
        volatile int _session;

        /// <summary>Starts a session. If an earlier session is still shutting down it is waited
        /// for first; a running session is stopped and replaced. Never ignores the call silently:
        /// if the old session cannot be stopped, Faulted is raised instead.</summary>
        public void Start(EngineOptions options)
        {
            lock (_gate)
            {
                if (_thread != null && _thread.IsAlive)
                {
                    _quit = true;
                    if (_thread != Thread.CurrentThread) _thread.Join(StopTimeoutMs);
                    if (_thread.IsAlive)
                    {
                        Action<string> h = Faulted;
                        if (h != null) h("The previous session is still stopping. Try again in a moment.");
                        return;
                    }
                }
                _quit = false;
                _session++;
                _thread = new Thread(delegate () { Run(options); });
                _thread.IsBackground = true;
                _thread.Name = "engine";
                _thread.Start();
            }
        }

        const int StopTimeoutMs = 6000;

        /// <summary>Stops the session and waits until it has fully shut down (devices released,
        /// tracker closed), so a Start right after it begins from a clean state.</summary>
        public void Stop()
        {
            Thread t;
            lock (_gate) { t = _thread; _quit = true; }
            if (t != null && t != Thread.CurrentThread) t.Join(StopTimeoutMs);
        }

        public EngineStatus GetStatus()
        {
            EngineStatus s = new EngineStatus();
            s.Running = _running;
            double yaw, pitch, roll;
            Pose.Snapshot(out yaw, out pitch, out roll);
            s.Yaw = yaw; s.Pitch = pitch; s.Roll = roll;

            double now = _statusClock.Elapsed.TotalSeconds;
            if (now - _lastStatusTime >= 0.5)
            {
                int sc = Pose.SampleCount;
                _lastRate = (sc - _lastSamples) / (now - _lastStatusTime);
                if (_lastRate < 0) _lastRate = 0;
                _lastSamples = sc;
                _lastStatusTime = now;
            }
            s.TrackerRate = _running ? _lastRate : 0;

            float ip = _inPeak, op = _outPeak;
            _inPeak = 0; _outPeak = 0;
            s.InputDb = Db(ip);
            s.OutputDb = Db(op);
            float[] peaks = _chanPeak;
            if (_running && peaks != null)
            {
                s.ChannelPeaks = new float[peaks.Length];
                for (int i = 0; i < peaks.Length; i++) { s.ChannelPeaks[i] = peaks[i]; peaks[i] = 0; }
            }
            StereoRing ring = _ring;
            if (ring != null && _sourceRate > 0)
            {
                s.BufferMs = 1000.0 * ring.Count / _sourceRate;
                s.AdjustPercent = ring.Epsilon * 100.0;
                s.Underruns = ring.Underruns;
                s.TargetMs = 1000.0 * ring.TargetFrames / _sourceRate;
                IRenderer r = _renderer;
                s.CaptureMs = _packetMs;
                s.OutputBufferMs = _outputMs;
                s.ProcessingMs = 0;
                s.RenderMs = (r == null || (Bypass && !_demo)) ? 0 : 1000.0 * r.LatencyFrames / _sourceRate;
                s.LatencyMs = s.CaptureMs + s.BufferMs + s.OutputBufferMs + s.ProcessingMs + s.RenderMs;
            }
            return s;
        }

        static double Db(float peak)
        {
            return peak <= 1e-6f ? -120.0 : 20.0 * Math.Log10(peak);
        }

        void Say(string message)
        {
            Action<string> h = Log;
            if (h != null) h(message);
        }

        void Run(EngineOptions opt)
        {
            Process tracker = null;
            TrackerListener listener = null;
            IAudioClient outClient = null, srcClient = null;
            Thread tIn = null, tOut = null;
            AutoResetEvent captureEvent = null;
            string fault = null;
            Wasapi.timeBeginPeriod(1);
            try
            {
                List<AudioEndpoint> endpoints = Wasapi.RenderEndpoints();
                AudioEndpoint outEp = FindEndpoint(endpoints, opt.OutputId, opt.OutputName);
                if (outEp == null) throw new InvalidOperationException("Headphones not found. Check that they are connected.");
                AudioEndpoint srcEp = null;
                if (!opt.Demo)
                {
                    srcEp = FindEndpoint(endpoints, opt.SourceId, opt.SourceName);
                    if (srcEp == null) throw new InvalidOperationException("Source device not found.");
                    if (srcEp.Id == outEp.Id) throw new InvalidOperationException("The source and the headphones must be different devices.");
                }

                // ---- output ----
                outClient = Wasapi.Activate(outEp);
                WaveFormat outFmt = Wasapi.InitShared(outClient, false, 1000000);
                if (!outFmt.IsFloat || outFmt.Bits != 32) throw new InvalidOperationException("Output mix format is not 32-bit float.");
                object o;
                Guid iidRender = Wasapi.IID_IAudioRenderClient;
                Wasapi.Check(outClient.GetService(ref iidRender, out o), "GetService(render)");
                IAudioRenderClient render = (IAudioRenderClient)o;
                Say("Output : " + outEp.Name + "  [" + outFmt + "]");

                // ---- source ----
                IAudioCaptureClient capture = null;
                WaveFormat srcFmt;
                SpeakerLayout layout;
                if (opt.Demo)
                {
                    srcFmt = new WaveFormat();
                    srcFmt.SampleRate = outFmt.SampleRate; srcFmt.Bits = 32; srcFmt.IsFloat = true;
                    if (opt.DemoMask != 0)
                    {
                        int bits = 0;
                        for (uint m = opt.DemoMask; m != 0; m >>= 1) bits += (int)(m & 1);
                        srcFmt.Channels = bits;
                        srcFmt.ChannelMask = opt.DemoMask;
                        layout = SpeakerLayout.FromMask(bits, opt.DemoMask);
                        Say("Source : built-in test noise visiting each speaker");
                    }
                    else
                    {
                        srcFmt.Channels = 1;
                        layout = SpeakerLayout.Single(opt.DemoAzimuth);
                        Say("Source : built-in test noise at azimuth " + opt.DemoAzimuth.ToString("0", Inv) + " deg");
                    }
                }
                else
                {
                    // Ask Windows to wake us the moment captured audio is ready. Some drivers
                    // refuse events on loopback; then poll every millisecond instead.
                    captureEvent = new AutoResetEvent(false);
                    srcClient = Wasapi.Activate(srcEp);
                    try
                    {
                        srcFmt = Wasapi.InitShared(srcClient, true, 1000000, captureEvent.SafeWaitHandle.DangerousGetHandle());
                    }
                    catch (InvalidOperationException)
                    {
                        captureEvent.Dispose();
                        captureEvent = null;
                        try { Marshal.ReleaseComObject(srcClient); } catch (Exception) { }
                        srcClient = Wasapi.Activate(srcEp);
                        srcFmt = Wasapi.InitShared(srcClient, true, 1000000);
                    }
                    Say("Capture: " + (captureEvent != null ? "woken by audio events" : "polling every millisecond"));
                    if (!srcFmt.IsFloat || srcFmt.Bits != 32) throw new InvalidOperationException("Source mix format is not 32-bit float.");
                    Guid iidCapture = Wasapi.IID_IAudioCaptureClient;
                    Wasapi.Check(srcClient.GetService(ref iidCapture, out o), "GetService(capture)");
                    capture = (IAudioCaptureClient)o;
                    layout = SpeakerLayout.FromMask(srcFmt.Channels, srcFmt.ChannelMask);
                    Say("Source : " + srcEp.Name + "  [" + srcFmt + "]");
                }
                Say("Layout : " + layout);
                Layout = layout;

                // ---- head tracking ----
                Pose.Reset();
                if (opt.UseTracker)
                {
                    listener = new TrackerListener(Pose, opt.Port + 1);
                    if (!listener.Start())
                    {
                        Say("Tracker: UDP port " + (opt.Port + 1) + " is busy; head tracking unavailable.");
                    }
                    else
                    {
                        // If a tracker (its GUI, say) is already broadcasting, use it as is.
                        Thread.Sleep(400);
                        if (Pose.SampleCount > 0)
                        {
                            Say("Tracker: using the tracker that is already running (UDP " + (opt.Port + 1) + ")");
                        }
                        else
                        {
                            tracker = StartTracker(opt.TrackerPath, opt.Port);
                            Say(tracker != null
                                ? "Tracker: started bridge (pid " + tracker.Id + "), listening on UDP " + (opt.Port + 1)
                                : "Tracker: bridge executable not found; listening on UDP " + (opt.Port + 1) + " for an external one");
                        }
                    }
                }

                IRenderer dsp = null;
                if (!opt.SimpleModel && HrtfSet.IsAvailable)
                {
                    try
                    {
                        dsp = new HrtfBinaural(opt.EarProfile, srcFmt.SampleRate, layout, Pose, Render);
                        Say("Sound  : measured ear responses (" + EarProfiles.NameOf(opt.EarProfile) + ")");
                    }
                    catch (Exception e) when (opt.EarProfile != EarProfiles.BuiltIn)
                    {
                        Say("Sound  : ear profile unavailable (" + e.Message + "); using the built-in one");
                        dsp = new HrtfBinaural(srcFmt.SampleRate, layout, Pose, Render);
                    }
                }
                if (dsp == null)
                {
                    dsp = new Binaural(srcFmt.SampleRate, layout, Pose);
                    Say("Sound  : simple head model");
                }
                LatencyPlan plan = LatencyPlan.For(opt.Latency);
                StereoRing ring = new StereoRing(srcFmt.SampleRate, (int)(srcFmt.SampleRate * plan.RingMs / 1000.0));
                ring.MaxTargetFrames = (int)(srcFmt.SampleRate * plan.RingMaxMs / 1000.0);
                _sourceRate = srcFmt.SampleRate;
                _outputMs = (float)plan.OutputMs;
                _packetMs = opt.Demo ? 2f : 10f;   // Windows hands over captured audio every ~10 ms
                Say("Delay  : " + opt.Latency + " (queue " + plan.RingMs.ToString("0", Inv) + " ms, output " + plan.OutputMs.ToString("0", Inv) + " ms)");
                _ring = ring;
                _demo = opt.Demo;
                _renderer = dsp;
                _chanPeak = new float[layout.Count];

                IAudioClient srcClientLocal = srcClient, outClientLocal = outClient;
                tIn = opt.Demo
                    ? new Thread(delegate () { DemoLoop(srcFmt.SampleRate, layout, dsp, ring); })
                    : new Thread(delegate () { CaptureLoop(srcClientLocal, capture, srcFmt, dsp, ring, captureEvent); });
                double outputMs = plan.OutputMs;
                tOut = new Thread(delegate () { RenderLoop(outClientLocal, render, outFmt, srcFmt.SampleRate, ring, outputMs); });
                tIn.Priority = ThreadPriority.Highest; tOut.Priority = ThreadPriority.Highest;
                tIn.IsBackground = true; tOut.IsBackground = true;
                tIn.Name = "dsp"; tOut.Name = "render";
                tIn.Start(); tOut.Start();

                if (opt.FeedTest && !opt.Demo)
                {
                    IAudioClient feedClient = Wasapi.Activate(srcEp);
                    WaveFormat feedFmt = Wasapi.InitShared(feedClient, false, 1000000);
                    Guid iidFeed = Wasapi.IID_IAudioRenderClient;
                    Wasapi.Check(feedClient.GetService(ref iidFeed, out o), "GetService(feed)");
                    IAudioRenderClient feedRender = (IAudioRenderClient)o;
                    int feedChannel = opt.FeedChannel;
                    Thread tFeed = new Thread(delegate () { FeedLoop(feedClient, feedRender, feedFmt, feedChannel); });
                    tFeed.IsBackground = true;
                    tFeed.Name = "feed";
                    tFeed.Start();
                    Say("Feed   : test noise into source channel " + feedChannel);
                }

                _running = true;
                RaiseStateChanged();
                while (!_quit) Thread.Sleep(50);
                fault = _loopFault;
            }
            catch (Exception ex)
            {
                fault = ex.Message;
            }
            finally
            {
                _quit = true;
                if (tIn != null) tIn.Join(1000);
                if (tOut != null) tOut.Join(1000);
                try { if (srcClient != null) srcClient.Stop(); } catch (Exception) { }
                try { if (outClient != null) outClient.Stop(); } catch (Exception) { }
                if (listener != null) listener.Stop();
                if (tracker != null)
                {
                    try { if (!tracker.HasExited) tracker.Kill(); } catch (Exception) { }
                }
                Wasapi.timeEndPeriod(1);
                if (captureEvent != null) captureEvent.Dispose();
                _ring = null;
                _renderer = null;
                _chanPeak = null;
                _loopFault = null;
                _running = false;
                RaiseStateChanged();
                if (fault != null)
                {
                    Action<string> h = Faulted;
                    if (h != null) h(fault);
                }
            }
        }

        volatile string _loopFault;

        void RaiseStateChanged()
        {
            Action h = StateChanged;
            if (h != null) h();
        }

        static AudioEndpoint FindEndpoint(List<AudioEndpoint> endpoints, string id, string name)
        {
            if (!string.IsNullOrEmpty(id))
            {
                foreach (AudioEndpoint ep in endpoints) if (ep.Id == id) return ep;
            }
            return string.IsNullOrEmpty(name) ? null : Wasapi.Find(endpoints, name);
        }

        static Process StartTracker(string hint, int port)
        {
            string path = FindTracker(hint);
            if (path == null) return null;
            ProcessStartInfo psi = new ProcessStartInfo(path, "bridge --port " + port.ToString(Inv));
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            psi.RedirectStandardOutput = true;
            psi.RedirectStandardError = true;
            Process p = Process.Start(psi);
            // Drain and discard the bridge's log so its pipes never fill up.
            p.OutputDataReceived += delegate { };
            p.ErrorDataReceived += delegate { };
            p.BeginOutputReadLine();
            p.BeginErrorReadLine();
            return p;
        }

        static void TrackPeak(float[] buf, int count, ref float peak)
        {
            float p = peak;
            for (int i = 0; i < count; i++)
            {
                float a = buf[i] < 0 ? -buf[i] : buf[i];
                if (a > p) p = a;
            }
            peak = p;
        }

        void CaptureLoop(IAudioClient client, IAudioCaptureClient capture, WaveFormat fmt, IRenderer dsp, StereoRing ring, AutoResetEvent ready)
        {
            IntPtr mmcss = Wasapi.EnterProAudio();
            try
            {
                int ch = fmt.Channels;
                float[] inBuf = new float[fmt.SampleRate * ch / 4];
                float[] outBuf = new float[fmt.SampleRate * 2 / 4];
                Wasapi.Check(client.Start(), "capture Start");
                while (!_quit)
                {
                    uint packet;
                    Wasapi.Check(capture.GetNextPacketSize(out packet), "The source device");
                    while (packet > 0)
                    {
                        IntPtr data; uint frames, flags; ulong devPos, qpc;
                        Wasapi.Check(capture.GetBuffer(out data, out frames, out flags, out devPos, out qpc), "The source device");
                        int n = (int)frames;
                        if (n * ch > inBuf.Length) { inBuf = new float[n * ch]; outBuf = new float[n * 2]; }
                        if ((flags & Wasapi.BUFFERFLAGS_SILENT) != 0) Array.Clear(inBuf, 0, n * ch);
                        else Marshal.Copy(data, inBuf, 0, n * ch);
                        capture.ReleaseBuffer(frames);

                        TrackPeak(inBuf, n * ch, ref _inPeak);
                        TrackChannelPeaks(inBuf, n, ch);
                        if (Bypass)
                        {
                            for (int i = 0; i < n; i++)
                            {
                                outBuf[i * 2] = inBuf[i * ch];
                                outBuf[i * 2 + 1] = (ch > 1) ? inBuf[i * ch + 1] : inBuf[i * ch];
                            }
                        }
                        else dsp.Process(inBuf, n, outBuf);
                        TrackPeak(outBuf, n * 2, ref _outPeak);
                        ring.Write(outBuf, n);

                        Wasapi.Check(capture.GetNextPacketSize(out packet), "The source device");
                    }
                    // Woken by Windows when the next packet is ready; the timeout keeps the
                    // loop alive (and responsive to Stop) if a driver never signals.
                    if (ready != null) ready.WaitOne(5);
                    else Thread.Sleep(1);
                }
            }
            catch (Exception)
            {
                if (!_quit) { _loopFault = "The source device stopped responding."; _quit = true; }
            }
            finally { Wasapi.RevertProAudio(mmcss); }
        }

        void TrackChannelPeaks(float[] buf, int frames, int ch)
        {
            float[] peaks = _chanPeak;
            if (peaks == null || peaks.Length != ch) return;
            for (int f = 0; f < frames; f++)
            {
                int o = f * ch;
                for (int c = 0; c < ch; c++)
                {
                    float a = buf[o + c] < 0 ? -buf[o + c] : buf[o + c];
                    if (a > peaks[c]) peaks[c] = a;
                }
            }
        }

        /// <summary>The order in which the test noise visits the speakers: clockwise from
        /// front left, skipping the subwoofer channel.</summary>
        static int[] WalkOrder(SpeakerLayout layout)
        {
            List<int> order = new List<int>();
            for (int i = 0; i < layout.Count; i++) if (!layout.IsLfe[i]) order.Add(i);
            order.Sort(delegate (int a, int b)
            {
                double ka = (layout.Azimuth[a] + 30 + 360) % 360, kb = (layout.Azimuth[b] + 30 + 360) % 360;
                return ka.CompareTo(kb);
            });
            return order.ToArray();
        }

        /// <summary>Stands in for the capture device: bursts of soft noise, either from one
        /// direction or visiting each speaker of the layout in turn.</summary>
        void DemoLoop(int sampleRate, SpeakerLayout layout, IRenderer dsp, StereoRing ring)
        {
            Random rng = new Random(1);
            Stopwatch sw = Stopwatch.StartNew();
            long produced = 0;
            int ch = layout.Count;
            int[] order = WalkOrder(layout);
            const int BurstsPerSpeaker = 3;
            float[] inBuf = new float[4096 * ch];
            float[] outBuf = new float[8192];
            double lp = 0;
            int period = (int)(sampleRate * 0.30), on = (int)(sampleRate * 0.18), fade = (int)(sampleRate * 0.005);
            while (!_quit)
            {
                long due = (long)(sw.Elapsed.TotalSeconds * sampleRate) - produced;
                while (due > 0)
                {
                    int n = (int)Math.Min(due, 4096);
                    Array.Clear(inBuf, 0, n * ch);
                    for (int i = 0; i < n; i++)
                    {
                        long t = produced + i;
                        int ph = (int)(t % period);
                        double env = ph >= on ? 0 : Math.Min(1.0, Math.Min(ph, on - ph) / (double)fade);
                        lp += 0.25 * ((rng.NextDouble() * 2 - 1) - lp);   // soften the top end
                        int speaker = order[(int)(t / period / BurstsPerSpeaker % order.Length)];
                        inBuf[i * ch + speaker] = (float)(lp * env * 0.3);
                    }
                    TrackPeak(inBuf, n * ch, ref _inPeak);
                    TrackChannelPeaks(inBuf, n, ch);
                    dsp.Process(inBuf, n, outBuf);
                    TrackPeak(outBuf, n * 2, ref _outPeak);
                    ring.Write(outBuf, n);
                    produced += n;
                    due -= n;
                }
                Thread.Sleep(5);
            }
        }

        void FeedLoop(IAudioClient client, IAudioRenderClient render, WaveFormat fmt, int channel)
        {
            try
            {
                uint bufferFrames;
                Wasapi.Check(client.GetBufferSize(out bufferFrames), "GetBufferSize");
                int ch = fmt.Channels;
                if (channel < 0 || channel >= ch) channel = 0;
                int targetPad = (int)(fmt.SampleRate * 0.03);
                float[] tmp = new float[(int)bufferFrames * ch];
                Random rng = new Random(2);
                double lp = 0;
                long produced = 0;
                int period = (int)(fmt.SampleRate * 0.30), on = (int)(fmt.SampleRate * 0.18), fade = (int)(fmt.SampleRate * 0.005);
                Wasapi.Check(client.Start(), "feed Start");
                while (!_quit)
                {
                    uint pad;
                    if (client.GetCurrentPadding(out pad) < 0) break;
                    int want = Math.Min((int)bufferFrames - (int)pad, targetPad - (int)pad);
                    if (want > 0)
                    {
                        IntPtr data;
                        if (render.GetBuffer((uint)want, out data) >= 0)
                        {
                            Array.Clear(tmp, 0, want * ch);
                            for (int i = 0; i < want; i++)
                            {
                                int ph = (int)((produced + i) % period);
                                double env = ph >= on ? 0 : Math.Min(1.0, Math.Min(ph, on - ph) / (double)fade);
                                lp += 0.25 * ((rng.NextDouble() * 2 - 1) - lp);
                                tmp[i * ch + channel] = (float)(lp * env * 0.3);
                            }
                            produced += want;
                            Marshal.Copy(tmp, 0, data, want * ch);
                            render.ReleaseBuffer((uint)want, 0);
                        }
                    }
                    Thread.Sleep(2);
                }
                client.Stop();
            }
            catch (Exception) { }
        }

        void RenderLoop(IAudioClient client, IAudioRenderClient render, WaveFormat fmt, int inputRate, StereoRing ring, double outputMs)
        {
            IntPtr mmcss = Wasapi.EnterProAudio();
            try
            {
                uint bufferFrames;
                Wasapi.Check(client.GetBufferSize(out bufferFrames), "GetBufferSize");
                int ch = fmt.Channels;
                // Keep only this much audio queued in Windows' buffer for the headphones:
                // the smaller it is, the sooner each sound reaches them.
                int targetPad = Math.Max(1, (int)(fmt.SampleRate * outputMs / 1000.0));
                double baseRatio = (double)inputRate / fmt.SampleRate;
                float[] tmp = new float[(int)bufferFrames * ch];
                Wasapi.Check(client.Start(), "render Start");
                while (!_quit)
                {
                    uint pad;
                    Wasapi.Check(client.GetCurrentPadding(out pad), "The headphones");
                    int want = Math.Min((int)bufferFrames - (int)pad, targetPad - (int)pad);
                    if (want > 0)
                    {
                        IntPtr data;
                        Wasapi.Check(render.GetBuffer((uint)want, out data), "The headphones");
                        ring.Read(tmp, want, ch, baseRatio, inputRate);
                        Marshal.Copy(tmp, 0, data, want * ch);
                        render.ReleaseBuffer((uint)want, 0);
                    }
                    Thread.Sleep(1);
                }
            }
            catch (Exception)
            {
                if (!_quit) { _loopFault = "The headphones were disconnected."; _quit = true; }
            }
            finally { Wasapi.RevertProAudio(mmcss); }
        }
    }

    /// <summary>Stereo FIFO between the DSP thread and the output thread. The reader
    /// resamples with a slowly adjusted ratio so the two device clocks never drift apart.</summary>
    sealed class StereoRing
    {
        readonly float[] _buf;
        readonly int _cap;
        int _read, _count;
        double _phase;
        double _fillAvg;
        bool _priming = true;
        readonly object _lock = new object();

        public volatile int TargetFrames;
        /// <summary>The queue grows by itself after a dropout, but never past this.</summary>
        public int MaxTargetFrames;
        public int Underruns;
        public double Epsilon;
        int _growStep;
        int _chunk;   // largest recent write, in frames (the capture packet size)

        public StereoRing(int capacityFrames, int targetFrames)
        {
            _cap = capacityFrames;
            _buf = new float[capacityFrames * 2];
            TargetFrames = targetFrames;
            MaxTargetFrames = targetFrames;
            _fillAvg = targetFrames;
            _growStep = Math.Max(1, capacityFrames / 200);   // 5 ms (capacity is one second)
        }

        public int Count { get { lock (_lock) return _count; } }

        public void Write(float[] stereo, int frames)
        {
            lock (_lock)
            {
                _chunk = Math.Max(frames, _chunk - _chunk / 64);
                for (int i = 0; i < frames; i++)
                {
                    if (_count == _cap)
                    {
                        // Reader stalled: drop the oldest audio back down to the target.
                        int drop = _count - TargetFrames;
                        _read = (_read + drop) % _cap;
                        _count -= drop;
                    }
                    int w = (_read + _count) % _cap;
                    _buf[w * 2] = stereo[i * 2];
                    _buf[w * 2 + 1] = stereo[i * 2 + 1];
                    _count++;
                }
            }
        }

        /// <summary>Fills <paramref name="frames"/> output frames; baseRatio is input rate / output rate.</summary>
        public void Read(float[] dst, int frames, int dstChannels, double baseRatio, int inputRate)
        {
            lock (_lock)
            {
                if (_count > TargetFrames * 3)
                {
                    // Far too much queued (for example the output device took a while to
                    // start): skip ahead rather than carry the delay forever.
                    int drop = _count - TargetFrames;
                    _read = (_read + drop) % _cap;
                    _count -= drop;
                    _fillAvg = _count;
                }
                _fillAvg = 0.99 * _fillAvg + 0.01 * _count;
                double eps = 0.2 * (_fillAvg - TargetFrames) / inputRate;
                if (eps > 0.005) eps = 0.005;
                if (eps < -0.005) eps = -0.005;
                Epsilon = eps;
                double ratio = baseRatio * (1.0 + eps);

                // Start (or restart after a dropout) only once the queue holds the target plus
                // half a capture packet: audio arrives in packets, so the average fill then
                // sits at the target and the low point stays above empty.
                if (_priming && _count >= TargetFrames + _chunk / 2) { _priming = false; _fillAvg = _count - _chunk / 2; }

                for (int f = 0; f < frames; f++)
                {
                    float l = 0, r = 0;
                    if (!_priming)
                    {
                        if (_count < 16)
                        {
                            // Ran dry: a dropout. Hold a little more from now on, so a PC
                            // that cannot keep up with the lowest delay settles by itself.
                            _priming = true;
                            Underruns++;
                            if (TargetFrames < MaxTargetFrames) TargetFrames = Math.Min(MaxTargetFrames, TargetFrames + _growStep);
                        }
                        else
                        {
                            int baseIndex = (int)Math.Floor(_phase);
                            double t = _phase - baseIndex;
                            double lAcc = 0, rAcc = 0;
                            for (int k = -7; k <= 8; k++)
                            {
                                int idx = (_read + baseIndex + k) % _cap;
                                if (idx < 0) idx += _cap;
                                double d = t - k;
                                double sinc = (Math.Abs(d) < 1e-9) ? 1.0 : Math.Sin(Math.PI * d) / (Math.PI * d);
                                double w = 0.5 + 0.5 * Math.Cos(Math.PI * d / 8.0);
                                lAcc += _buf[idx * 2] * sinc * w;
                                rAcc += _buf[idx * 2 + 1] * sinc * w;
                            }
                            l = (float)lAcc;
                            r = (float)rAcc;
                            _phase += ratio;
                            while (_phase >= 1.0 && _count > 0)
                            {
                                _phase -= 1.0;
                                _read = (_read + 1) % _cap;
                                _count--;
                            }
                        }
                    }
                    int o = f * dstChannels;
                    dst[o] = l;
                    if (dstChannels > 1) dst[o + 1] = r;
                    for (int c = 2; c < dstChannels; c++) dst[o + c] = 0;
                }
            }
        }

    }

    /// <summary>Offline checks of the renderer's direction cues; no audio devices needed.</summary>
    public static class SelfTest
    {
        static int _failures;

        static bool _measured;
        static string _profile = EarProfiles.BuiltIn;

        /// <summary>Converts the MIT KEMAR diffuse.zip archive into the packed HRIR resource.</summary>
        public static int PackHrtf(string zipPath, string outPath)
        {
            return HrtfSet.Pack(zipPath, outPath);
        }

        public static int Run()
        {
            _failures = 0;
            _measured = false;
            Ring();
            Console.WriteLine("== simple head model ==");
            Suite();
            if (HrtfSet.IsAvailable)
            {
                _measured = true;
                Console.WriteLine("== measured ear responses ==");
                Suite();
                FrontBack();
                Timbre();
                Speed();
                ProfileChecks();
            }
            else Console.WriteLine("(measured ear responses not built in; skipped)");
            ControlGate();
            Console.WriteLine(_failures == 0 ? "PASS" : "FAIL (" + _failures + ")");
            return _failures == 0 ? 0 : 1;
        }

        /// <summary>The model check on headphone control commands: what each hp.* command
        /// gets on each model, with unverified controls off and on. The Rust engine prints the
        /// same lines (selftest.rs, control_gate) and the conformance suite compares them.</summary>
        static void ControlGate()
        {
            foreach (string name in new[] { "WH-1000XM6", "WH-1000XM5", "WH-1000XM4", "WF-1000XM5", "unknown" })
            {
                HeadphoneModel model = HeadphoneModels.Detect(name);
                foreach (bool allow in new[] { false, true })
                {
                    // Only the WH-1000XM6 has verified controls; every other model needs the opt-in.
                    string expected = allow || name == "WH-1000XM6" ? "ok" : HeadphoneModels.UnverifiedControl;
                    bool ok = true;
                    foreach (string cmd in HeadphoneModels.ControlCommands)
                    {
                        HeadphoneFeature? f = HeadphoneModels.FeatureOfCommand(cmd);
                        ControlRefusal r = f.HasValue ? HeadphoneModels.Check(model, f.Value, allow) : null;
                        string answer = !f.HasValue ? "none" : r == null ? "ok" : r.Code;
                        ok &= answer == expected;
                    }
                    if (!ok) _failures++;
                    Console.WriteLine("control gate " + model + ", unverified " + (allow ? "on" : "off") + ": " + HeadphoneModels.GateLine(model, allow) + "   " + (ok ? "ok" : "FAILED"));
                }
            }
        }

        /// <summary>The output queue at the lowest delay: steady input and output must play
        /// without dropouts, and a starved reader must make the queue grow by itself.</summary>
        static void Ring()
        {
            const int sr = 48000;
            LatencyPlan plan = LatencyPlan.For(LatencyMode.Lowest);
            StereoRing ring = new StereoRing(sr, (int)(sr * plan.RingMs / 1000.0));
            ring.MaxTargetFrames = (int)(sr * plan.RingMaxMs / 1000.0);
            int start = ring.TargetFrames;
            float[] chunk = new float[480 * 2];
            float[] dst = new float[48 * 2];
            for (int i = 0; i < chunk.Length; i++) chunk[i] = 0.1f;
            // Two seconds, a millisecond at a time: the output thread takes 1 ms of audio
            // every millisecond, and Windows hands over a 10 ms packet every 10 ms, sometimes
            // 2 ms late. That is how the engine runs.
            int late = 0;
            for (int ms = 0; ms < 2000; ms++)
            {
                if (ms % 10 == 0) { if (ms % 70 == 0) late = 2; else { ring.Write(chunk, 480); } }
                if (late > 0 && --late == 0) ring.Write(chunk, 480);
                ring.Read(dst, 48, 2, 1.0, sr);
            }
            bool steady = ring.Underruns == 0;
            // Now the writer stalls: the reader runs dry once, and the queue grows.
            for (int i = 0; i < 50; i++) ring.Read(dst, 48, 2, 1.0, sr);
            bool grew = ring.Underruns > 0 && ring.TargetFrames > start && ring.TargetFrames <= ring.MaxTargetFrames;
            bool ok = steady && grew;
            if (!ok) _failures++;
            Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                "lowest delay queue: {0:0} ms, steady dropouts {1}, after a stall {2:0} ms   {3}",
                1000.0 * start / sr, steady ? 0 : ring.Underruns, 1000.0 * ring.TargetFrames / sr, ok ? "ok" : "FAILED"));
        }

        /// <summary>Every installed ear profile must load, put a source on the right in the
        /// right ear, and sound different from the front and the back. Run from the repository root, this checks
        /// assets/ear-profiles.</summary>
        static void ProfileChecks()
        {
            string repo = Path.Combine("assets", "ear-profiles");
            if (File.Exists(Path.Combine(repo, "index.json"))) EarProfiles.Folder = Path.GetFullPath(repo);
            IReadOnlyList<EarProfile> list = EarProfiles.List();
            Console.WriteLine("== ear profiles: " + list.Count + " ==");
            if (list.Count < 2) { Console.WriteLine("(no extra ear profiles found; skipped)"); return; }
            for (int k = 1; k < list.Count; k++)
            {
                _profile = list[k].Id;
                try
                {
                    double l, r;
                    EarLevels(60, out l, out r);
                    double[] front = BandLevels(-30), back = BandLevels(-150);
                    double largest = 0;
                    for (int i = 1; i < front.Length; i++) largest = Math.Max(largest, Math.Abs((back[i] - back[0]) - (front[i] - front[0])));
                    // Real listeners' front/back cues are often weaker than KEMAR's in these
                    // broad bands, so this only checks that front and back are not identical.
                    bool ok = r - l > 3 && largest > 0.5;
                    if (!ok) _failures++;
                    Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                        "{0,-28} right source {1:+0.0;-0.0} dB in the right ear, front/back up to {2:0.0} dB   {3}", list[k].Name, r - l, largest, ok ? "ok" : "FAILED"));
                }
                catch (Exception e)
                {
                    _failures++;
                    Console.WriteLine(list[k].Name + ": " + e.Message + "   FAILED");
                }
            }
            _profile = EarProfiles.BuiltIn;
        }

        // Broadband left and right ear levels (dB) for noise from one direction.
        static void EarLevels(double az, out double left, out double right)
        {
            const int sr = 48000, n = 19200;
            HrtfBinaural dsp = new HrtfBinaural(_profile, sr, SpeakerLayout.Single(az), new FixedHead(), new RenderSettings { Room = 0, MatchDirect = false });
            Random rng = new Random(11);
            float[] input = new float[n];
            for (int i = 0; i < n; i++) input[i] = (float)(rng.NextDouble() * 2 - 1) * 0.3f;
            float[] output = new float[n * 2];
            dsp.Process(input, n, output);
            double l = 1e-12, r = 1e-12;
            for (int i = 2048; i < n; i++) { l += output[i * 2] * output[i * 2]; r += output[i * 2 + 1] * output[i * 2 + 1]; }
            left = 10 * Math.Log10(l);
            right = 10 * Math.Log10(r);
        }

        /// <summary>Front and back must differ in tone; the simple model cannot do this.</summary>
        static void FrontBack()
        {
            double[] front = BandLevels(-30), back = BandLevels(-150);
            string[] names = { "0.5-2 kHz", "2-5 kHz", "5-9 kHz", "9-14 kHz" };
            double largest = 0;
            System.Text.StringBuilder sb = new System.Text.StringBuilder();
            for (int i = 1; i < front.Length; i++)
            {
                // Tone only: compare each band relative to that direction's own low band.
                double diff = (back[i] - back[0]) - (front[i] - front[0]);
                largest = Math.Max(largest, Math.Abs(diff));
                sb.Append(string.Format(CultureInfo.InvariantCulture, "  {0} {1:+0.0;-0.0} dB", names[i], diff));
            }
            bool ok = largest > 2.0;
            if (!ok) _failures++;
            Console.WriteLine("back-left vs front-left tone, left ear:" + sb + "   some band must differ by more than 2 dB  " + (ok ? "ok" : "FAILED"));
        }

        // Left-ear level in four frequency bands (dB) for white noise from one direction.
        static double[] BandLevels(double az)
        {
            const int sr = 48000, n = 19200, win = 1024;
            HrtfBinaural dsp = new HrtfBinaural(_profile, sr, SpeakerLayout.Single(az), new FixedHead(), new RenderSettings { Room = 0 });
            Random rng = new Random(7);
            float[] input = new float[n];
            for (int i = 0; i < n; i++) input[i] = (float)(rng.NextDouble() * 2 - 1) * 0.3f;
            float[] output = new float[n * 2];
            dsp.Process(input, n, output);

            double[] edges = { 500, 2000, 5000, 9000, 14000 };
            double[] energy = new double[edges.Length - 1];
            for (int start = 1024; start + win <= n; start += win)
            {
                for (int band = 0; band < energy.Length; band++)
                {
                    int k0 = (int)(edges[band] * win / sr), k1 = (int)(edges[band + 1] * win / sr);
                    for (int k = k0; k < k1; k += 3)
                    {
                        double re = 0, im = 0, w = 2 * Math.PI * k / win;
                        for (int i = 0; i < win; i++)
                        {
                            double v = output[(start + i) * 2];
                            re += v * Math.Cos(w * i);
                            im -= v * Math.Sin(w * i);
                        }
                        energy[band] += (re * re + im * im) / ((k1 - k0 + 2) / 3);
                    }
                }
            }
            for (int band = 0; band < energy.Length; band++) energy[band] = 10 * Math.Log10(energy[band]);
            return energy;
        }

        /// <summary>How close the spatial mix's tone and level are to plain playback.</summary>
        static void Timbre()
        {
            SpeakerLayout stereo = SpeakerLayout.FromMask(2, 0x3);
            double[] off = StereoResponse(stereo, false);
            double[] on = StereoResponse(stereo, true);
            string[] names = { "63", "125", "250", "500", "1k", "2k", "4k", "8k", "12k" };
            System.Text.StringBuilder a = new System.Text.StringBuilder(), b = new System.Text.StringBuilder();
            double worst = 0, worstOn = 0;
            for (int i = 0; i < off.Length; i++)
            {
                a.Append(string.Format(CultureInfo.InvariantCulture, " {0} {1:+0.0;-0.0}", names[i], off[i]));
                b.Append(string.Format(CultureInfo.InvariantCulture, " {0} {1:+0.0;-0.0}", names[i], on[i]));
                worst = Math.Max(worst, Math.Abs(off[i]));
                worstOn = Math.Max(worstOn, Math.Abs(on[i]));
            }
            bool ok = worstOn < 2.5 && worstOn < worst * 0.5;
            if (!ok) _failures++;
            Console.WriteLine("timbre match off, dB vs direct:" + a);
            Console.WriteLine("timbre match on,  dB vs direct:" + b +
                string.Format(CultureInfo.InvariantCulture, "   worst {0:0.0} -> {1:0.0} dB  {2}", worst, worstOn, ok ? "ok" : "FAILED"));
        }

        /// <summary>White-noise response of the stereo path relative to the input, per octave band.</summary>
        static double[] StereoResponse(SpeakerLayout layout, bool match)
        {
            const int sr = 48000, win = 8192, frames = 6;
            RenderSettings settings = new RenderSettings { Room = 0 };
            settings.MatchDirect = match;
            HrtfBinaural dsp = new HrtfBinaural(sr, layout, new FixedHead(), settings);
            Random rng = new Random(11);
            float[] input = new float[win * layout.Count];
            float[] output = new float[win * 2];
            double[] centres = { 63, 125, 250, 500, 1000, 2000, 4000, 8000, 12000 };
            double[] inPow = new double[centres.Length], outPow = new double[centres.Length];

            for (int f = 0; f <= frames; f++)
            {
                for (int i = 0; i < input.Length; i++) input[i] = (float)(rng.NextDouble() * 2 - 1) * 0.25f;
                dsp.Process(input, win, output);
                if (f == 0) continue;   // let the filters settle

                System.Numerics.Complex[] xi = new System.Numerics.Complex[win], xo = new System.Numerics.Complex[win];
                for (int i = 0; i < win; i++)
                {
                    double w = 0.5 - 0.5 * Math.Cos(2 * Math.PI * i / (win - 1));
                    double v = 0;
                    for (int c = 0; c < layout.Count; c++) v += input[i * layout.Count + c];
                    xi[i] = new System.Numerics.Complex(v * w, 0);
                    xo[i] = new System.Numerics.Complex((output[i * 2] + output[i * 2 + 1]) * w, 0);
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

            double[] db = new double[centres.Length];
            for (int i = 0; i < centres.Length; i++)
                db[i] = 10 * Math.Log10(Math.Max(outPow[i], 1e-20) / Math.Max(inPow[i], 1e-20));
            return db;
        }

        /// <summary>How much faster than real time a full 7.1 mix with the room renders.</summary>
        static void Speed()
        {
            const int sr = 48000, n = 48000;
            SpeakerLayout layout = SpeakerLayout.FromMask(8, 0x63F);
            HrtfBinaural dsp = new HrtfBinaural(sr, layout, new FixedHead(), new RenderSettings { Room = 1 });
            Random rng = new Random(7);
            float[] input = new float[n * 8];
            for (int i = 0; i < input.Length; i++) input[i] = (float)(rng.NextDouble() * 2 - 1) * 0.1f;
            float[] output = new float[n * 2];
            dsp.Process(input, 4800, output);   // warm up
            System.Diagnostics.Stopwatch sw = System.Diagnostics.Stopwatch.StartNew();
            for (int rep = 0; rep < 5; rep++) dsp.Process(input, n, output);
            double perSecond = sw.Elapsed.TotalSeconds / 5;
            float peak = 0;
            foreach (float v in output) peak = Math.Max(peak, Math.Abs(v));
            bool ok = perSecond < 0.25;
            if (!ok) _failures++;
            Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                "7.1 with room: {0:0.0}% of one CPU core, output peak {1:0.00}   must stay under 25%  {2}",
                perSecond * 100, peak, ok ? "ok" : "FAILED"));
        }

        static void Suite()
        {
            Console.WriteLine("case                              ILD (R-L) dB   ITD (R-L) samples   expectation");
            Case("source front, head straight", 0, 0, 0);
            Case("source right 90", 90, 0, 1);
            Case("source left 90", -90, 0, -1);
            Case("source front, head turned right 30", 0, 30, -1);
            Case("source front, head turned left 30", 0, -30, 1);
            Case("source right 30, head turned right 30", 30, 30, 0);
            Case("source behind, head straight", 180, 0, 0);

            // 7.1: every channel must land on its own side.
            SpeakerLayout surround = SpeakerLayout.FromMask(8, 0x63F);
            for (int i = 0; i < surround.Count; i++)
            {
                if (surround.IsLfe[i]) { Channel(surround, i, "7.1 " + surround.Names[i] + " (subwoofer)", 0); continue; }
                double az = surround.Azimuth[i];
                int side = az > 1 && az < 179 ? 1 : (az < -1 && az > -179 ? -1 : 0);
                Channel(surround, i, "7.1 " + surround.Names[i] + " at " + az.ToString("0", CultureInfo.InvariantCulture), side);
            }
        }

        // side: +1 = should be heard on the right, -1 = left, 0 = centred.
        static void Case(string name, double az, double yaw, int side)
        {
            Check(name, SpeakerLayout.Single(az), 0, yaw, side);
        }

        static void Channel(SpeakerLayout layout, int channel, string name, int side)
        {
            Check(name, layout, channel, 0, side);
        }

        static void Check(string name, SpeakerLayout layout, int channel, double yaw, int side)
        {
            const int sr = 48000, n = 9600;
            int ch = layout.Count;
            FixedHead head = new FixedHead();
            head.Yaw = yaw;
            IRenderer dsp = _measured
                ? (IRenderer)new HrtfBinaural(sr, layout, head, new RenderSettings { Room = 0 })
                : new Binaural(sr, layout, head);
            Random rng = new Random(7);
            float[] input = new float[n * ch];
            for (int i = 0; i < n; i++) input[i * ch + channel] = (float)(rng.NextDouble() * 2 - 1) * 0.3f;
            float[] output = new float[n * 2];
            dsp.Process(input, n, output);

            double eL = 0, eR = 0;
            for (int i = 0; i < n; i++) { eL += output[i * 2] * output[i * 2]; eR += output[i * 2 + 1] * output[i * 2 + 1]; }
            double ild = 10 * Math.Log10(eR / eL);

            // Lag of the right ear relative to the left: negative means the right ear hears it first.
            int bestLag = 0; double best = double.MinValue;
            for (int lag = -48; lag <= 48; lag++)
            {
                double acc = 0;
                for (int i = 64; i < n - 64; i++) acc += output[i * 2] * output[(i + lag) * 2 + 1];
                if (acc > best) { best = acc; bestLag = lag; }
            }

            bool ok;
            string expect;
            if (side > 0) { ok = ild > 3 && bestLag < 0; expect = "right louder and earlier"; }
            else if (side < 0) { ok = ild < -3 && bestLag > 0; expect = "left louder and earlier"; }
            else { ok = Math.Abs(ild) < 0.5 && bestLag == 0; expect = "centred"; }
            if (!ok) _failures++;
            Console.WriteLine(string.Format(CultureInfo.InvariantCulture, "{0,-38}{1,8:0.0}{2,16}        {3}  {4}",
                name, ild, bestLag, expect, ok ? "ok" : "FAILED"));
        }
    }
}
