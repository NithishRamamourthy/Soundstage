// The Headphones page's logic: finds and connects to the Sony headphones, reports their
// settings to the app and sends changes back. All Bluetooth traffic happens on one worker
// thread, in order; the app debounces sliders before sending.
using System.Collections.Concurrent;
using Soundstage.Engine;

namespace Soundstage.Service;

sealed class HeadphonesService
{
    readonly BlockingCollection<Action> _work = new();
    readonly Timer _retry;
    SonyHeadphones? _device;
    // The connected headset's Bluetooth name: with the model it reports, decides which
    // controls may be sent (HeadphoneModels).
    string? _deviceName;
    volatile bool _connecting;
    string _status = "Looking for headphones…";
    // A connected Bluetooth audio device that is not Sony's, while no Sony headset is.
    string? _audioOnly;
    // The last disconnected event sent: the poll repeats it only when something changed.
    (bool, string, string?)? _lastSent;
    int _ticks;
    bool _started;

    /// <summary>Devices.AllowUnverified from settings.json: send controls that are not
    /// verified on the connected model (set on the Devices page of the Rust engine).</summary>
    public bool AllowUnverified { get; set; }

    public HeadphonesService()
    {
        _retry = new Timer(_ => Tick(), null, Timeout.Infinite, Timeout.Infinite);
    }

    public void Start()
    {
        if (_started) return;
        _started = true;
        var worker = new Thread(() =>
        {
            foreach (var job in _work.GetConsumingEnumerable())
            {
                try { job(); }
                catch (Exception ex) { Protocol.Log("headphones: " + ex.Message); }
            }
        })
        { IsBackground = true, Name = "headphones" };
        worker.Start();
        TryConnect();
        // Reconnect when the headphones come back, and keep the battery reading fresh.
        _retry.Change(5000, 5000);
    }

    void Tick()
    {
        if (_device == null) TryConnect();
        else if (++_ticks % 12 == 0) Do(d => d.RefreshBattery());
    }

    void Queue(Action job)
    {
        try { _work.Add(job); }
        catch (InvalidOperationException) { /* shutting down */ }
    }

    void TryConnect()
    {
        if (_connecting || _device != null) return;
        _connecting = true;
        Queue(() =>
        {
            try
            {
                _audioOnly = null;
                var paired = SonyHeadphones.PairedDevices();
                var found = SonyHeadphones.FindHeadphones(paired);
                if (found == null)
                {
                    bool radio = SonyHeadphones.RadioAvailable();
                    _audioOnly = radio ? SonyHeadphones.FindAudioOnly(paired) : null;
                    _status = SonyHeadphones.NoSonyStatus(_audioOnly, radio);
                    return;
                }
                var device = new SonyHeadphones();
                string? error = device.Connect(found.Address);
                if (error != null)
                {
                    device.Dispose();
                    string status = found.Name + ": " + error;
                    // Tried again every 5 s: log a reason once.
                    if (_status != status) Protocol.Log("headphones: " + status);
                    _status = status;
                    return;
                }
                device.Changed += EmitState;
                device.Disconnected += () => Queue(() => OnDisconnected(device));
                _deviceName = found.Name;
                _device = device;
                _status = "Connected";
            }
            catch (DllNotFoundException ex)
            {
                Protocol.Log("headphones: " + ex.Message);
                _status = "Bluetooth is not available on this PC.";
            }
            catch (Exception ex)
            {
                Protocol.Log("headphones: " + ex);
                _status = "Could not reach the headphones: " + FirstLine(ex.Message);
            }
            finally
            {
                _connecting = false;
                if (_device != null || _lastSent != (false, _status, _audioOnly)) EmitState();
            }
        });
    }

    void OnDisconnected(SonyHeadphones device)
    {
        if (_device != device) return;
        _device = null;
        device.Dispose();
        _status = "Headphones disconnected.";
        EmitState();
    }

    /// <summary>Queues a command for the connected headphones; the state they report back
    /// afterwards is sent to the app. With a feature, the command is refused (with an error
    /// event carrying the same code as the Rust engine's) when the connected model is not
    /// known to support it and unverified controls are not allowed.</summary>
    void Do(HeadphoneFeature? feature, Func<SonyHeadphones, bool> action)
    {
        Queue(() =>
        {
            var device = _device;
            if (device == null) return;
            if (feature is HeadphoneFeature f)
            {
                HeadphoneModel model = HeadphoneModels.Identify(device.State.Model, _deviceName);
                ControlRefusal? refused = HeadphoneModels.Check(model, f, AllowUnverified);
                if (refused != null)
                {
                    Protocol.Log("headphones: refused " + f + ": " + refused.Message);
                    Protocol.Emit("error", new { message = refused.Message, code = refused.Code, feature = FeatureId(f) });
                    return;
                }
            }
            if (!action(device)) Protocol.Emit("error", new { message = "The headphones did not accept that change." });
            EmitState();
        });
    }

    void Do(Action<SonyHeadphones> action) => Do(null, d => { action(d); return true; });

    /// <summary>The feature's id in the Rust engine's capability table (hal/models.rs).</summary>
    static string FeatureId(HeadphoneFeature f) => f switch
    {
        HeadphoneFeature.NoiseControl => "noiseControl",
        HeadphoneFeature.EqPresets => "eqPresets",
        HeadphoneFeature.Equalizer => "equalizer",
        HeadphoneFeature.SpeakToChat => "speakToChat",
        HeadphoneFeature.Dsee => "dsee",
        HeadphoneFeature.PauseWhenRemoved => "pauseWhenRemoved",
        HeadphoneFeature.ConnectionPriority => "connectionPriority",
        HeadphoneFeature.AutoPowerOff => "autoPowerOff",
        HeadphoneFeature.Volume => "volume",
        HeadphoneFeature.NamedSwitches => "namedSwitches",
        _ => "powerOff",
    };

    public void Handle(Args a)
    {
        HeadphoneFeature? feature = HeadphoneModels.FeatureOfCommand(a.Cmd);
        switch (a.Cmd)
        {
            case "hp.connect": TryConnect(); Queue(EmitState); break;   // the user asked: answer even when nothing changed
            case "hp.noise":
                {
                    NoiseMode mode = a.Str("mode") switch { "ambient" => NoiseMode.Ambient, "off" => NoiseMode.Off, _ => NoiseMode.NoiseCancelling };
                    int level = a.Int("ambientLevel", 10);
                    bool voice = a.Bool("focusOnVoice"), auto = a.Bool("autoAmbient");
                    Do(feature, d => d.SetNoise(mode, level, voice, auto));
                    break;
                }
            case "hp.toggleNoise":
                Do(feature, d =>
                {
                    var s = d.State;
                    if (!s.NoiseControlSupported) return true;
                    var next = s.Noise == NoiseMode.NoiseCancelling ? NoiseMode.Ambient : NoiseMode.NoiseCancelling;
                    return d.SetNoise(next, s.AmbientLevel, s.FocusOnVoice, s.AutoAmbient);
                });
                break;
            case "hp.setNoiseMode":
                {
                    NoiseMode mode = a.Str("mode") switch { "ambient" => NoiseMode.Ambient, "off" => NoiseMode.Off, _ => NoiseMode.NoiseCancelling };
                    Do(feature, d =>
                    {
                        var s = d.State;
                        return !s.NoiseControlSupported || d.SetNoise(mode, s.AmbientLevel, s.FocusOnVoice, s.AutoAmbient);
                    });
                    break;
                }
            case "hp.eqPreset": { int preset = a.Int("value"); Do(feature, d => d.SetEqPreset(preset)); break; }
            case "hp.eqBands": { int[] steps = a.Ints("steps"); if (steps.Length > 0) Do(feature, d => d.SetEqBands(steps)); break; }
            case "hp.speakToChat": { bool on = a.Bool("on"); Do(feature, d => d.SetSpeakToChat(on)); break; }
            case "hp.dsee": { bool on = a.Bool("on"); Do(feature, d => d.SetDsee(on)); break; }
            case "hp.pauseWhenRemoved": { bool on = a.Bool("on"); Do(feature, d => d.SetPauseWhenRemoved(on)); break; }
            case "hp.priority": { int v = a.Int("value"); Do(feature, d => d.SetConnectionPriority(v)); break; }
            case "hp.autoPowerOff": { int v = a.Int("value"); Do(feature, d => d.SetAutoPowerOff(v)); break; }
            case "hp.volume": { int v = a.Int("value"); Do(feature, d => d.SetVolume(v)); break; }
            case "hp.switch":
                {
                    int slot = a.Int("slot");
                    bool on = a.Bool("on");
                    if (slot >= 0xD1 && slot <= 0xD4) Do(feature, d => d.SetSwitch((byte)slot, on));
                    break;
                }
            // The app asks the user to confirm before it sends this.
            case "hp.powerOff": Do(feature, d => d.PowerOff()); break;
            default: Protocol.Log("unknown command: " + a.Cmd); break;
        }
    }

    public void EmitState()
    {
        var device = _device;
        if (device == null)
        {
            var now = (connecting: _connecting, status: _status, audioOnly: _audioOnly);
            _lastSent = now;
            Protocol.Emit("headphones", new { connected = false, now.connecting, now.status, now.audioOnly });
            return;
        }
        _lastSent = null;
        SonyState s = device.State;
        Protocol.Emit("headphones", new
        {
            connected = true,
            connecting = false,
            status = _status,
            model = s.Model ?? "Sony headphones",
            firmware = s.Firmware,
            battery = s.Battery,
            charging = s.Charging,
            codec = s.Codec switch { 0x01 => "SBC", 0x02 => "AAC", 0x10 => "LDAC", 0x20 => "aptX", 0x21 => "aptX HD", 0x30 => "LC3", _ => "" },
            noise = new
            {
                supported = s.NoiseControlSupported,
                mode = s.Noise switch { NoiseMode.Ambient => "ambient", NoiseMode.Off => "off", _ => "nc" },
                ambientLevel = s.AmbientLevel,
                focusOnVoice = s.FocusOnVoice,
                autoAmbientSupported = s.AutoAmbientSupported,
                autoAmbient = s.AutoAmbient,
            },
            eq = new
            {
                supported = s.EqSupported,
                preset = s.EqPreset,
                bands = s.EqBands,
                centre = s.EqCentre,
                presets = SonyHeadphones.EqPresets.Select(p => new { value = p.Key, name = p.Value }),
            },
            speakToChat = s.SpeakToChat,
            dsee = s.Dsee,
            pauseWhenRemoved = s.PauseWhenRemoved,
            priority = s.ConnectionPriority,
            autoPowerOff = s.AutoPowerOff,
            autoPowerOffOptions = s.AutoPowerOffOptions,
            volume = s.Volume,
            switches = s.Switches.Where(w => w.Name != null && w.On != null)
                .Select(w => new { slot = (int)w.Slot, name = Friendly(w.Name!), on = w.On!.Value }),
        });
    }

    // The headphones report internal names such as "TOUCH_PANEL"; make them readable.
    static string Friendly(string raw)
    {
        switch (raw)
        {
            case "MULTIPOINT_SETTING": return "Connect to 2 devices at once";
            case "TOUCH_PANEL_SETTING": return "Touch sensor control panel";
            case "SIDETONE_SETTING": return "Hear your own voice on calls";
        }
        if (raw.EndsWith("_SETTING")) raw = raw[..^8];
        string text = raw.Replace('_', ' ').Trim().ToLowerInvariant();
        return text.Length == 0 ? raw : char.ToUpperInvariant(text[0]) + text[1..];
    }

    static string FirstLine(string text)
    {
        int i = text.IndexOfAny(new[] { '\r', '\n' });
        string line = i < 0 ? text : text[..i];
        return line.Length > 160 ? line[..160] + "…" : line;
    }

    public void Shutdown()
    {
        _retry.Change(Timeout.Infinite, Timeout.Infinite);
        _work.CompleteAdding();
        _device?.Dispose();
    }
}
