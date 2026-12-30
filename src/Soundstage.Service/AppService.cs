// The app's logic: device choice, spatial audio on/off, the test sound, sound and tracking
// settings, and switching the Windows output. Every change happens on one command thread,
// in order, so two clicks (or a click and a shortcut) can never race each other.
using System.Collections.Concurrent;
using System.Diagnostics;
using Soundstage.Engine;

namespace Soundstage.Service;

sealed class AppService
{
    readonly EngineHost _engine = new();
    readonly AppSettings _settings = AppSettings.Load();
    readonly BlockingCollection<Action> _queue = new();
    readonly Dictionary<string, int> _maxChannels = new();
    readonly Stopwatch _sinceStart = new();
    readonly Timer _statusTimer, _resumeTimer, _textTimer, _outputTimer;

    public readonly HeadphonesService Headphones = new();

    List<AudioDeviceInfo> _devices = new();
    AudioDeviceInfo? _output, _source;
    // The output the user picked in this run: connecting headphones do not replace it.
    string? _pickedOutput;
    // The device ids the last poll saw, to notice devices that come and go.
    string? _seenIds;
    bool _isOn, _testing, _directCompare, _isFixing, _refreshing, _trackerMissing;
    string? _error;
    string _statusText = "Off", _statusKind = "idle";
    int _resumeFailures;
    int _faultsThisSession;
    (string Version, string Url)? _update;

    // Read by the status timer on another thread.
    volatile bool _trackingVolatile;

    public AppService()
    {
        ApplySound();
        ApplyPoseSettings();
        Headphones.AllowUnverified = _settings.AllowUnverifiedControls();
        // A settings file that could not be read is shown, not silently replaced.
        _error = AppSettings.TakeLoadIssue();

        _engine.StateChanged += () => Post(OnEngineStateChanged);
        // Capture which session faulted while still on the engine thread: by the time the
        // command thread handles it, a new session may already be running.
        _engine.Faulted += message => { int session = _engine.Session; Post(() => OnEngineFaulted(session, message)); };

        _statusTimer = new Timer(_ => EmitStatus(), null, Timeout.Infinite, Timeout.Infinite);
        _textTimer = new Timer(_ => Post(UpdateRunningStatus), null, Timeout.Infinite, Timeout.Infinite);
        _resumeTimer = new Timer(_ => Post(TryResume), null, Timeout.Infinite, Timeout.Infinite);
        _outputTimer = new Timer(_ => Post(OutputWatchTick), null, Timeout.Infinite, Timeout.Infinite);
    }

    // ------------------------------------------------------------------ threading

    /// <summary>Runs the command loop on the calling thread until Shutdown.</summary>
    public void Run()
    {
        Post(Startup);
        foreach (var job in _queue.GetConsumingEnumerable())
        {
            try { job(); }
            catch (Exception ex)
            {
                Protocol.Log("command failed: " + ex);
                Protocol.RecordError(ErrorCode.Internal, ex.Message);
                Protocol.MarkFailed(ex.Message);
                Protocol.Emit("error", new { message = "Something went wrong: " + ex.Message });
            }
        }
    }

    public void Post(Action action)
    {
        try { _queue.Add(action); }
        catch (InvalidOperationException) { /* shutting down */ }
    }

    void Startup()
    {
        RefreshDevicesNow(force: false);
        _statusTimer.Change(0, 33);
        _textTimer.Change(200, 200);
        _resumeTimer.Change(4000, 4000);
        // This engine has no device notifications: devices and the Windows output are polled.
        _outputTimer.Change(500, 500);
        if (_settings.SpatialOn && _output != null && _source != null) SetSpatial(true);
        EmitState();
        Headphones.Start();
        if (_settings.CheckForUpdates) _ = CheckForUpdatesAsync();
    }

    async Task CheckForUpdatesAsync()
    {
        try
        {
            var found = await UpdateCheck.FindNewerAsync();
            if (found != null) Post(() => { _update = found; EmitState(); });
        }
        catch (Exception ex) { Protocol.Log("update check skipped: " + ex.Message); }
    }

    // ------------------------------------------------------------------- commands

    public void Handle(Args a)
    {
        string cmd = a.Cmd;
        if (cmd.StartsWith("hp.", StringComparison.Ordinal)) { Headphones.Handle(a); return; }
        switch (cmd)
        {
            case "hello": Post(() => { EmitState(); Headphones.EmitState(); }); break;
            case "refreshDevices": { bool force = a.Bool("force"); Post(() => RefreshDevices(force)); break; }
            case "selectOutput": { string? id = a.Str("id"); Post(() => SelectOutput(id)); break; }
            case "selectSource": { string? id = a.Str("id"); Post(() => SelectSource(id)); break; }
            case "setSpatial": { bool on = a.Bool("on"); Post(() => SetSpatial(on)); break; }
            case "toggleSpatial": Post(() => SetSpatial(!_isOn)); break;
            case "testSound": Post(ToggleTestSound); break;
            case "recenter": Post(() => { if (_engine.IsRunning) _engine.Pose.Recenter(); }); break;
            case "directCompare": { bool on = a.Bool("on"); Post(() => { _directCompare = on; _engine.Bypass = on; EmitState(); }); break; }
            case "fixTracker": Post(FixTracker); break;
            case "dismissError": Post(() => { _error = null; if (!_engine.IsRunning) UpdateIdleStatus(); EmitState(); }); break;
            case "setSetting":
                {
                    // Read the arguments now: the parsed message is gone once this returns.
                    string key = a.Str("key") ?? "";
                    bool flag = a.Bool("value", true);
                    double number = a.Num("value", double.NaN);
                    if (key == "earProfile")
                    {
                        string id = a.Str("value") ?? "";
                        Post(() => SetEarProfile(id));
                    }
                    else Post(() => SetSetting(key, flag, number));
                    break;
                }
            case "defaults.get": Post(EmitState); break;
            case "defaults.set":
                {
                    bool on = a.Bool("enabled"), given = on == a.Bool("enabled", true);
                    Post(() =>
                    {
                        if (!given) { Protocol.MarkRejected("\"enabled\" must be true or false."); Protocol.Log("defaults.set: \"enabled\" must be true or false."); return; }
                        SetUseDefaults(on);
                    });
                    break;
                }
            case "output.switchBack": Post(SwitchBackOutput); break;
            case "output.keep": Post(KeepOutput); break;
            case "shutdown": Post(Shutdown); break;
            default: Protocol.Log("unknown command: " + cmd); Protocol.MarkUnknownCommand(); break;
        }
    }

    /// <summary>Protocol 2 entry point, called on the stdin thread for every app command
    /// (not headphone commands) once it has been parsed and checked. Commands not answered
    /// here go through Handle as before; a job queued right after theirs then answers the
    /// request id, so the reply reflects the finished command. <paramref name="done"/> runs
    /// once the last job of the command has run.</summary>
    public void HandleRequest(Args a, Responder r, Action done)
    {
        string cmd = a.Cmd;
        switch (cmd)
        {
            case "hello":
                {
                    string? client = a.Str("client");
                    int clientProtocol = (int)Math.Max(0, a.Num("protocol", 1));
                    Enqueue(() =>
                    {
                        EmitState();
                        Headphones.EmitState();
                        var info = EngineInfo(client, clientProtocol);
                        Protocol.Emit("engineInfo", info);
                        r.Ok(info);
                    }, r, done);
                    return;
                }
            case "shutdown":
                Enqueue(() => { r.Ok(new { }); Shutdown(); }, r, done);
                return;
        }
        if (cmd.StartsWith("profile.", StringComparison.Ordinal))
        {
            done();
            r.Err(ErrorCode.Unsupported, "Profiles need the new audio engine; the classic engine does not support them.");
            return;
        }
        Handle(a);
        if (Protocol.TakeUnknownCommand())
        {
            done();
            if (r.HasId) r.Err(ErrorCode.UnknownCommand, "unknown command: " + cmd);
            return;
        }
        // Read the arguments now: the parsed message is gone once this returns.
        string? device = a.Str("id");
        string? key = a.Str("key");
        Enqueue(() => r.Finish(() => FinishRequest(cmd, device, key)), r, done);
    }

    /// <summary>Queues a job that answers a request. If the queue is closed (shutting down)
    /// or the job throws, the request still gets its one reply.</summary>
    void Enqueue(Action job, Responder r, Action done)
    {
        bool added;
        try
        {
            _queue.Add(() =>
            {
                try { job(); }
                catch (Exception ex) { r.Err(ErrorCode.Internal, "The command failed: " + ex.Message); throw; }
                finally { done(); }
            });
            added = true;
        }
        catch (InvalidOperationException) { added = false; }
        if (!added)
        {
            done();
            r.Err(ErrorCode.Internal, "The command did not finish (the engine is shutting down).");
        }
    }

    /// <summary>The reply to a command Handle has just carried out, read from the state it left.</summary>
    object? FinishRequest(string cmd, string? device, string? key)
    {
        if (Protocol.TakeFailed() is { } failed) throw new CommandException(ErrorCode.Internal, "The command failed: " + failed);
        if (Protocol.TakeRejected() is { } reason) throw new CommandException(ErrorCode.InvalidArgument, reason);
        switch (cmd)
        {
            case "selectOutput":
                if (_output?.Id != device) throw new CommandException(ErrorCode.DeviceNotFound, "That audio device is not available.");
                return new { outputId = device };
            case "selectSource":
                if (_source?.Id != device) throw new CommandException(ErrorCode.DeviceNotFound, "That audio device is not available.");
                return new { sourceId = device };
            case "setSetting": return new { key };
            case "setSpatial": case "toggleSpatial": case "testSound": return new { isOn = _isOn, testing = _testing, error = _error };
            case "directCompare": return new { on = _directCompare };
            case "defaults.get": case "defaults.set": return DefaultsState();
            case "output.switchBack": case "output.keep": { object? reply = _outputReply; _outputReply = null; return reply ?? new { }; }
            default: return new { };
        }
    }

    /// <summary>What hello answers with, and the engineInfo event.</summary>
    static object EngineInfo(string? client, int clientProtocol) => new
    {
        protocol = Protocol.Version,
        minProtocol = Protocol.MinVersion,
        engine = "classic",
        version = UpdateCheck.Current.ToString(3),
        capabilities = Protocol.Capabilities,
        schemaVersion = AppSettings.CurrentSchema,
        client,
        clientProtocol,
    };

    /// <summary>Switches to another ear profile; a running engine restarts with it.</summary>
    void SetEarProfile(string id)
    {
        if (EarProfiles.Find(id) == null) { Protocol.MarkRejected("unknown ear profile: " + id); Protocol.Log("unknown ear profile: " + id); EmitState(); return; }
        if (_settings.EarProfile != id)
        {
            var before = _settings.Sound();
            string old = _settings.EarProfile ?? EarProfiles.BuiltIn;
            _settings.EarProfile = id;
            _settings.SetUseDefaults(_settings.UseDefaults(), SoundDefaults.NoteEarChoice(_settings.PreviousEarProfile(), old, id));
            _settings.Save();
            // While the defaults play, the choice is stored and nothing that plays changes.
            ApplyEarModel(before, _settings.Sound());
        }
        EmitState();
    }

    /// <summary>Room and match direct from the sound settings in effect (the defaults while
    /// "Use Soundstage defaults" is on).</summary>
    void ApplySound()
    {
        var sound = _settings.Sound();
        _engine.Render.Room = (float)(Math.Clamp(sound.RoomPercent, 0, 100) / 100.0);
        _engine.Render.MatchDirect = sound.MatchDirect;
    }

    /// <summary>Restarts a running session when the ear model in effect changed.</summary>
    void ApplyEarModel(EffectiveSound before, EffectiveSound after)
    {
        if (before.MeasuredModel != after.MeasuredModel || before.EarProfile != after.EarProfile) RestartIfRunning();
    }

    /// <summary>"Use Soundstage defaults" on or off; the user's settings stay stored either way.</summary>
    void SetUseDefaults(bool on)
    {
        if (_settings.UseDefaults() != on)
        {
            var before = _settings.Sound();
            _settings.SetUseDefaults(on, _settings.PreviousEarProfile());
            _settings.Save();
            ApplySound();
            ApplyEarModel(before, _settings.Sound());
            Protocol.Log(on ? "Sound  : playing Soundstage defaults; your settings are kept" : "Sound  : playing your own settings again");
        }
        EmitState();
    }

    /// <summary>The state's useDefaults field and the defaults.* replies (same fields as the Rust engine).</summary>
    object DefaultsState()
    {
        var sound = _settings.Sound();
        string? previous = _settings.PreviousEarProfile();
        if (previous == _settings.EarProfile || EarProfiles.Find(previous ?? "") == null) previous = null;
        return new
        {
            enabled = _settings.UseDefaults(),
            covers = SoundDefaults.Covers,
            defaultEarProfile = EarProfiles.BuiltIn,
            defaultEarProfileName = EarProfiles.NameOf(EarProfiles.BuiltIn),
            previousEarProfile = previous,
            previousEarProfileName = previous == null ? null : EarProfiles.NameOf(previous),
            effective = new
            {
                measuredModel = sound.MeasuredModel,
                earProfile = sound.EarProfile,
                roomPercent = sound.RoomPercent,
                matchDirect = sound.MatchDirect,
                // No processing chain or headphone correction in this engine.
                processing = "none",
                headphoneCorrection = false,
            },
        };
    }

    void SetSetting(string key, bool flag, double number)
    {
        switch (key)
        {
            case "measuredModel":
                {
                    var before = _settings.Sound();
                    _settings.MeasuredModel = flag;
                    ApplyEarModel(before, _settings.Sound());
                    break;
                }
            case "matchDirect":
                _settings.MatchDirect = flag;
                ApplySound();   // applies immediately (the defaults' value while they play)
                break;
            case "roomPercent":
                _settings.RoomPercent = Math.Clamp(Math.Round(double.IsNaN(number) ? 15 : number), 0, 100);
                ApplySound();
                break;
            case "tracking": _settings.Tracking = flag; ApplyPoseSettings(); break;
            case "autoCenter": _settings.AutoCenter = flag; ApplyPoseSettings(); break;
            case "predictionMs":
                _settings.PredictionMs = Math.Clamp(Math.Round(double.IsNaN(number) ? 100 : number), 0, 250);
                ApplyPoseSettings();
                break;
            case "autoSwitchOutput":
                _settings.AutoSwitchOutput = flag;
                if (_settings.AutoSwitchOutput && _isOn) RouteOutputToSource();
                break;
            case "latency":
                _settings.Latency = (int)Math.Clamp(Math.Round(double.IsNaN(number) ? 0 : number), 0, 2);
                RestartIfRunning();
                break;
            case "engine":
                // The app sees the new value in the next state and restarts with the other
                // engine; only the value is stored here.
                _settings.Engine = (int)Math.Clamp(Math.Round(double.IsNaN(number) ? 0 : number), 0, 1);
                break;
            case "closeToTray": _settings.CloseToTray = flag; break;
            case "hotkeys": _settings.Hotkeys = flag; break;
            case "checkForUpdates": _settings.CheckForUpdates = flag; break;
            default: Protocol.MarkRejected("unknown setting: " + key); Protocol.Log("unknown setting: " + key); return;
        }
        _settings.Save();
        EmitState();
    }

    void ApplyPoseSettings()
    {
        _engine.Pose.Enabled = _settings.Tracking;
        _engine.Pose.AutoCenter = _settings.AutoCenter;
        _engine.Pose.PredictSeconds = _settings.PredictionMs / 1000.0;
        _trackingVolatile = _settings.Tracking;
    }

    // -------------------------------------------------------------------- devices

    /// <summary>Lists devices on a worker thread (asking drivers about formats is slow) and
    /// applies the result on the command thread. Overlapping requests are dropped.</summary>
    void RefreshDevices(bool force)
    {
        if (_refreshing) return;
        _refreshing = true;
        if (force) _maxChannels.Clear();
        var cache = new Dictionary<string, int>(_maxChannels);
        Task.Run(() =>
        {
            List<AudioDeviceInfo> found;
            try { found = EngineHost.ListOutputs(cache); }
            catch (Exception ex) { Protocol.Log("device list failed: " + ex.Message); found = new List<AudioDeviceInfo>(); }
            Post(() =>
            {
                _refreshing = false;
                foreach (var kv in cache) _maxChannels[kv.Key] = kv.Value;
                ApplyDevices(found);
            });
        });
    }

    void RefreshDevicesNow(bool force)
    {
        if (force) _maxChannels.Clear();
        List<AudioDeviceInfo> found;
        try { found = EngineHost.ListOutputs(_maxChannels); }
        catch (Exception ex) { Protocol.Log("device list failed: " + ex.Message); found = new List<AudioDeviceInfo>(); }
        ApplyDevices(found);
    }

    void ApplyDevices(List<AudioDeviceInfo> found)
    {
        int channelsBefore = _source?.Channels ?? 0;
        string? sourceBefore = _source?.Id;
        string? outputBefore = _output?.Id;
        string? srcId = _source?.Id ?? _settings.SourceId;
        var idsBefore = _devices.Select(d => d.Id).ToHashSet();
        _devices = found;

        _output = OutputChoice.Choose(found, _settings.OutputId, _pickedOutput, outputBefore, srcId, idsBefore);
        _source = found.FirstOrDefault(d => d.Id == srcId && d.Id != _output?.Id)
            ?? found.FirstOrDefault(d => d.Name.Contains("Steam Streaming Speakers", StringComparison.OrdinalIgnoreCase))
            ?? found.FirstOrDefault(d => d.Name.Contains("Virtual Audio Driver", StringComparison.OrdinalIgnoreCase));

        if (_output != null && _output.Id != outputBefore && (_isOn || _testing))
        {
            Protocol.Log("Output : now playing on " + _output.Name);
            if (_isOn && _settings.AutoSwitchOutput && OutputChoice.IsWorn(_output) && !idsBefore.Contains(_output.Id)
                && _outputWatch.Adopt(_outputClock.ElapsedMilliseconds, _output.Id, EngineHost.GetDefaultOutputId()))
                EmitOutputChanged("cleared", null, "switchedBack");
            RestartIfRunning();   // also points Windows back at the capture device
        }
        else if (!_engine.IsRunning) UpdateIdleStatus();
        // The capture device was reconfigured (say stereo -> 7.1): pick up the new layout.
        else if (!_testing && _source?.Id == sourceBefore && (_source?.Channels ?? 0) != channelsBefore)
            RestartIfRunning();
        EmitState();
    }

    void SelectOutput(string? id)
    {
        var device = _devices.FirstOrDefault(d => d.Id == id);
        if (device == null) return;
        // Picking the output already in use still makes it the user's choice.
        _pickedOutput = device.Id;
        if (_settings.OutputId != device.Id) { _settings.OutputId = device.Id; _settings.Save(); }
        if (device.Id == _output?.Id) return;
        _output = device;
        RestartIfRunning();
        if (!_engine.IsRunning) UpdateIdleStatus();
        EmitState();
    }

    void SelectSource(string? id)
    {
        var device = _devices.FirstOrDefault(d => d.Id == id);
        if (device == null || device.Id == _source?.Id) return;
        _source = device;
        _settings.SourceId = device.Id;
        _settings.Save();
        RestartIfRunning();
        EmitState();
    }

    // --------------------------------------------------------------------- engine

    /// <summary>Turns live spatial audio on or off. Turning it on always replaces whatever
    /// is playing, the test sound included.</summary>
    void SetSpatial(bool on)
    {
        // A new session (or none): an output kept in the last one is asked about again.
        OutputWatchReset();
        if (on)
        {
            _testing = false;
            _isOn = true;
            _settings.SpatialOn = true;
            _settings.Save();
            StartSession();
        }
        else
        {
            bool wasOn = _isOn;
            _isOn = false;
            _settings.SpatialOn = false;
            _settings.Save();
            if (!_testing) _engine.Stop();
            if (wasOn) RestoreOutput();
            if (!_engine.IsRunning) UpdateIdleStatus();
        }
        EmitState();
    }

    void ToggleTestSound()
    {
        if (_testing)
        {
            _testing = false;
            _engine.Stop();
            UpdateIdleStatus();
        }
        else
        {
            // The test sound replaces live audio while it plays.
            if (_isOn)
            {
                _isOn = false;
                _settings.SpatialOn = false;
                _settings.Save();
                RestoreOutput();
            }
            _testing = true;
            StartSession();
        }
        EmitState();
    }

    /// <summary>Stops any running session (and waits for it to finish), then starts the one
    /// the current state asks for.</summary>
    void StartSession()
    {
        _engine.Stop();
        _error = null;
        var options = new EngineOptions
        {
            OutputId = _output?.Id,
            OutputName = null,
            SourceId = _source?.Id,
            SourceName = null,
            Demo = _testing,
            // The ear model in effect: the defaults' while "Use Soundstage defaults" is on.
            SimpleModel = !_settings.Sound().MeasuredModel,
            EarProfile = _settings.Sound().EarProfile,
            Latency = (LatencyMode)Math.Clamp(_settings.Latency, 0, 2),
            // With a surround source the test sound visits every speaker; otherwise it
            // stays straight ahead, which is the clearest check of head tracking.
            DemoMask = _testing && _source is { Channels: > 2 } src
                ? (src.ChannelMask != 0 ? src.ChannelMask : src.Channels == 8 ? 0x63Fu : 0x3Fu)
                : 0,
        };
        if (options.OutputId == null) { Fail("Choose your headphones first."); return; }
        if (!_testing && options.SourceId == null) { Fail("Choose a device to capture first."); return; }
        SetStatus("Starting…", "idle");
        if (!_testing) RouteOutputToSource();
        _sinceStart.Restart();
        _faultsThisSession = 0;
        _engine.Bypass = _directCompare;
        _engine.Start(options);
    }

    void RestartIfRunning()
    {
        if (_isOn || _testing) StartSession();
    }

    void OnEngineStateChanged()
    {
        if (!_engine.IsRunning && _error == null && !_isOn && !_testing) UpdateIdleStatus();
        EmitState();
    }

    void OnEngineFaulted(int session, string message)
    {
        if (session != _engine.Session) return;   // an old session ending; not news
        if (_faultsThisSession++ > 0) return;
        Fail(message);
    }

    void Fail(string message)
    {
        _testing = false;
        if (_isOn)
        {
            // SpatialOn stays set, so it resumes by itself when the headphones return.
            _isOn = false;
            RestoreOutput();
        }
        _resumeFailures++;
        _error = message;
        SetStatus("Stopped", "error");
        EmitState();
    }

    void TryResume()
    {
        if (_isOn && _engine.IsRunning && _sinceStart.Elapsed.TotalSeconds > 10) _resumeFailures = 0;
        // Give up after repeated failures so a persistent problem does not loop forever.
        if (!_settings.SpatialOn || _isOn || _testing || _resumeFailures >= 3) return;
        RefreshDevicesNow(force: false);
        if (_output != null && _source != null && !_isOn && !_testing) SetSpatial(true);
    }

    void FixTracker()
    {
        if (_isFixing) return;
        _isFixing = true;
        EmitState();
        Task.Run(() =>
        {
            int code;
            try { code = EngineHost.RepairTracker(null); }
            catch (Exception) { code = -3; }   // includes a declined admin prompt
            Post(() =>
            {
                _isFixing = false;
                if (code == -1) _error = "The bundled head tracker could not be started. Try reinstalling Soundstage.";
                else if (code != 0) _error = "The tracker repair did not finish. Check that the headphones are connected.";
                RestartIfRunning();
                EmitState();
            });
        });
    }

    // ------------------------------------------------------------- Windows output

    /// <summary>The capture device Soundstage made the Windows output, until that is undone.</summary>
    string? _routedOutput;

    /// <summary>Points Windows at the capture device. <paramref name="switchBack"/>: the user
    /// pressed "Switch back", so the output Windows moved to is not remembered (they turned it
    /// down) and the one from before spatial audio stays the one to restore. On a start, after
    /// the user kept an output in this session, or while a notice asks about the one in use, it is
    /// left alone, so a restart never decides for them. Same rules as the Rust engine
    /// (output_route.rs remember_for).</summary>
    void RouteOutputToSource(bool switchBack = false)
    {
        string? source = _source?.Id;
        if (!_settings.AutoSwitchOutput || source == null) return;
        string? current = EngineHost.GetDefaultOutputId();
        if (current == source) { _routedOutput = source; return; }
        if (!switchBack && current != null && (_outputWatch.Kept != null || current == _outputWatch.Shown)) return;
        // Our own earlier switch (the capture device changed while on) is not the user's choice.
        if (!switchBack && current != null && current != _routedOutput) { _settings.PreviousOutputId = current; _settings.Save(); }
        if (EngineHost.SetDefaultOutput(source)) _routedOutput = source;
    }

    /// <summary>If Windows is still pointed at the capture device, send it back to what it
    /// played to before Soundstage switched it, or to the headphones if that is gone, or to
    /// any real device rather than leave it on a capture device nobody reads. A switch made earlier is undone even if the setting has been turned off since.</summary>
    void RestoreOutput()
    {
        string? source = _source?.Id ?? _settings.SourceId;
        string? ours = _routedOutput ?? (_settings.AutoSwitchOutput ? source : null);
        _routedOutput = null;
        if (ours == null || EngineHost.GetDefaultOutputId() != ours) return;
        var present = EngineHost.OutputIds();
        foreach (string? id in new[] { _settings.PreviousOutputId, _output?.Id, _settings.OutputId }.Concat(_devices.Where(d => !LooksVirtual(d) && !d.Name.Contains("Steam Streaming")).Select(d => d.Id)))
            if (id != null && id != ours && id != source && present?.Contains(id) != false && EngineHost.SetDefaultOutput(id)) return;
    }

    // ------------------------------------------------------ Windows output notice

    readonly OutputWatch _outputWatch = new();
    readonly Stopwatch _outputClock = Stopwatch.StartNew();
    object? _outputReply;

    /// <summary>The capture device Soundstage routed Windows to, while a notice may apply.</summary>
    string? OutputRoutedNow() => _isOn && !_testing && _settings.AutoSwitchOutput ? _routedOutput : null;

    /// <summary>Twice a second: lists the devices again when one came or went, and looks at
    /// the Windows output while Soundstage routes it. It shows or takes down the notice, and
    /// switches only when Windows moved to headphones that just connected.</summary>
    void OutputWatchTick()
    {
        if (!_refreshing && EngineHost.OutputIds() is { } present && string.Join('|', present) is var ids && ids != _seenIds)
        {
            _seenIds = ids;
            RefreshDevices(force: false);
        }
        string? routed = OutputRoutedNow();
        string? current = routed == null ? null : EngineHost.GetDefaultOutputId();
        switch (_outputWatch.Observe(_outputClock.ElapsedMilliseconds, current, routed))
        {
            case OutputSeen.Show:
                {
                    string id = _outputWatch.Shown!;
                    Protocol.Log($"Output : Windows now plays to {DeviceLabel(id)} ({OutputKind(id)}), not to the capture device");
                    EmitOutputChanged(OutputKind(id), id, null);
                    EmitState();
                    break;
                }
            case OutputSeen.Hide:
                EmitOutputChanged("cleared", null, routed == null ? "stopped" : "back");
                EmitState();
                break;
            case OutputSeen.SwitchBack:
                Protocol.Log("Output : Windows moved to the headphones that connected; pointing it back at the capture device");
                RouteOutputToSource();
                break;
        }
    }

    void OutputWatchReset()
    {
        if (_outputWatch.Reset()) EmitOutputChanged("cleared", null, "stopped");
    }

    void SwitchBackOutput()
    {
        if (!_isOn || _testing) { Reject("Spatial audio is off, so there is nothing to switch back."); return; }
        if (!_settings.AutoSwitchOutput) { Reject("“Switch the Windows output for me” is off; choose the output in Windows sound settings."); return; }
        if (_source == null) { Reject("Choose a device to capture first."); return; }
        RouteOutputToSource(switchBack: true);
        if (EngineHost.GetDefaultOutputId() != _source.Id)
        {
            string message = $"Windows did not switch the output. Choose “{_source.Name}” in Windows sound settings.";
            Protocol.MarkFailed(message);
            Protocol.Log("output.switchBack: " + message);
            return;
        }
        if (_outputWatch.SwitchedBack()) EmitOutputChanged("cleared", null, "switchedBack");
        Protocol.Log("Output : switched Windows back to " + _source.Name);
        _outputReply = new { switched = true, current = new { id = _source.Id, name = _source.Name } };
        EmitState();
    }

    void KeepOutput()
    {
        string? chosen = _outputWatch.Keep();
        if (chosen == null) { Reject("There is no change of the Windows output to keep."); return; }
        string? remember = OutputWatch.RememberKept(chosen, _routedOutput, _source?.Id ?? _settings.SourceId);
        if (remember != null) { _settings.PreviousOutputId = remember; _settings.Save(); }
        Protocol.Log($"Output : keeping {DeviceLabel(chosen)} for this session");
        EmitOutputChanged("cleared", chosen, "kept");
        _outputReply = new { kept = new { id = chosen, name = DeviceLabel(chosen) } };
        EmitState();
    }

    static void Reject(string reason)
    {
        Protocol.MarkRejected(reason);
        Protocol.Log(reason);
    }

    /// <summary>"headphones" when Windows plays straight to the headphones (spatial audio
    /// bypassed), else "other".</summary>
    string OutputKind(string id) => id == (_output?.Id ?? _settings.OutputId) ? "headphones" : "other";

    string DeviceLabel(string id) => _devices.FirstOrDefault(d => d.Id == id)?.Name ?? "another device";

    object? DeviceJson(string? id) => id == null ? null : new { id, name = DeviceLabel(id) };

    /// <summary>The state's outputNotice: null, or what the notice says.</summary>
    object? OutputNotice() => _outputWatch.Shown is { } id
        ? new { kind = OutputKind(id), current = DeviceJson(id), routed = DeviceJson(_routedOutput) }
        : null;

    void EmitOutputChanged(string kind, string? current, string? reason) =>
        Protocol.Emit("output.changed", new { kind, current = DeviceJson(current), routed = DeviceJson(_routedOutput), reason });

    void Shutdown()
    {
        _statusTimer.Change(Timeout.Infinite, Timeout.Infinite);
        _outputTimer.Change(Timeout.Infinite, Timeout.Infinite);
        _textTimer.Change(Timeout.Infinite, Timeout.Infinite);
        _resumeTimer.Change(Timeout.Infinite, Timeout.Infinite);
        Headphones.Shutdown();
        // Leave Windows playing to a real device, not to a capture device nobody is reading.
        if (_isOn) RestoreOutput();
        _settings.Save();
        _engine.Stop();
        Protocol.Emit("bye", null);
        _queue.CompleteAdding();
    }

    // --------------------------------------------------------------------- status

    void UpdateIdleStatus()
    {
        if (_error != null) return;
        if (_output == null) SetStatus("Headphones not connected", "warn");
        else SetStatus("Off", "idle");
    }

    void SetStatus(string text, string kind)
    {
        _statusText = text;
        _statusKind = kind;
    }

    /// <summary>Five times a second: the status line while running.</summary>
    void UpdateRunningStatus()
    {
        if (!_engine.IsRunning) { if (_trackerMissing) { _trackerMissing = false; EmitState(); } return; }
        string text = EngineHost.RunningStatus(_testing, _settings.Tracking, _engine.TrackerRate, _sinceStart.Elapsed.TotalSeconds, out bool missing);
        string kind = missing && !_testing ? "warn" : "ok";
        if (text != _statusText || kind != _statusKind || missing != _trackerMissing)
        {
            _trackerMissing = missing;
            SetStatus(text, kind);
            EmitState();
        }
    }

    void EmitStatus()
    {
        EngineStatus s = _engine.GetStatus();
        Protocol.Emit("status", new
        {
            running = s.Running,
            yaw = s.Yaw,
            pitch = s.Pitch,
            roll = s.Roll,
            trackerRate = s.TrackerRate,
            tracked = s.Running && _trackingVolatile && s.TrackerRate >= 1,
            inputDb = s.InputDb,
            outputDb = s.OutputDb,
            peaks = s.ChannelPeaks,
            bufferMs = s.BufferMs,
            underruns = s.Underruns,
            latencyMs = s.LatencyMs,
            latency = new
            {
                totalMs = s.LatencyMs,
                captureMs = s.CaptureMs,
                queueMs = s.BufferMs,
                outputBufferMs = s.OutputBufferMs,
                processingMs = s.ProcessingMs,
                renderMs = s.RenderMs,
            },
            targetMs = s.TargetMs,
        });
    }

    void EmitState()
    {
        var layout = _engine.IsRunning ? _engine.Layout : IdleLayout();
        var src = _source;
        Protocol.Emit("state", new
        {
            version = UpdateCheck.Current.ToString(3),
            engine = "classic",
            isOn = _isOn,
            isRunning = _engine.IsRunning,
            testing = _testing,
            directCompare = _directCompare,
            isFixing = _isFixing,
            trackerMissing = _trackerMissing,
            statusText = _statusText,
            statusKind = _statusKind,
            error = _error,
            devices = _devices.Select(d => new { id = d.Id, name = d.Name, channels = d.Channels, maxChannels = d.MaxChannels, sampleRate = d.SampleRate, kind = d.Kind }),
            outputId = _output?.Id,
            sourceId = src?.Id,
            sourceLayoutText = SourceLayoutText(src),
            canSetUpSurround = src is { } s1 && s1.MaxChannels > s1.Channels,
            noVirtualDevice = !LooksVirtual(src),
            sourceHint = SourceHint(src),
            layout = layout == null ? null : new
            {
                names = layout.Names,
                azimuth = layout.Azimuth,
                isLfe = layout.IsLfe,
            },
            update = _update == null ? null : new { version = _update.Value.Version, url = _update.Value.Url },
            useDefaults = DefaultsState(),
            outputNotice = OutputNotice(),
            // Same fields as the Rust engine's short form, minus licence (no library here).
            earProfiles = EarProfiles.List().Select(p => new { id = p.Id, name = p.Name, source = p.Source, dataset = p.Dataset, kind = p.Kind, recommended = p.Recommended, itdUs = p.ItdUs, origin = p.Origin }),
            settings = new
            {
                tracking = _settings.Tracking,
                autoCenter = _settings.AutoCenter,
                predictionMs = _settings.PredictionMs,
                measuredModel = _settings.MeasuredModel,
                earProfile = _settings.EarProfile ?? EarProfiles.BuiltIn,
                roomPercent = _settings.RoomPercent,
                matchDirect = _settings.MatchDirect,
                autoSwitchOutput = _settings.AutoSwitchOutput,
                closeToTray = _settings.CloseToTray,
                hotkeys = _settings.Hotkeys,
                checkForUpdates = _settings.CheckForUpdates,
                latency = Math.Clamp(_settings.Latency, 0, 2),
                engine = Math.Clamp(_settings.Engine, 0, 1),
            },
        });
    }

    SpeakerLayout? IdleLayout() =>
        _source is { Channels: > 0 } s ? SpeakerLayout.FromMask(s.Channels, s.ChannelMask) : null;

    static string SourceLayoutText(AudioDeviceInfo? s)
    {
        if (s == null || s.Channels == 0) return "";
        string now = AudioDeviceInfo.LayoutName(s.Channels);
        return s.MaxChannels > s.Channels
            ? $"Set to {now}. This device can do {AudioDeviceInfo.LayoutName(s.MaxChannels)}, which gives games and films real surround positions."
            : $"Set to {now}.";
    }

    static bool LooksVirtual(AudioDeviceInfo? s) => OutputChoice.LooksVirtual(s?.Name);

    string SourceHint(AudioDeviceInfo? s) => s == null
        ? "Pick a virtual audio device to capture. Apps play to it and Soundstage sends the spatial mix to your headphones."
        : _settings.AutoSwitchOutput
            ? $"While spatial audio is on, Soundstage makes “{s.Name}” the Windows output and switches back when you turn it off."
            : $"In Windows sound settings, choose “{s.Name}” as the output device. Soundstage sends the spatial mix to your headphones.";
}
