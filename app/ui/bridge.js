// The page's link to the rest of the app. Inside Soundstage it talks to the Rust shell
// (which relays to the audio engine). Opened in a plain browser it runs a small preview
// with made-up values, so the design can be worked on without Windows or headphones.
//
// send(message) fires a command and forgets it (protocol 1). request(cmd, args) sends it
// with a request id and returns a Promise for the engine's reply: it resolves with the
// reply's result, or rejects with an Error whose .code is the engine's error code (see
// docs/protocol.md), "timeout", "engine_down" or "send_failed".
//
// on(type, fn) listens to any engine event by its protocol name ("state", "status",
// "diagnostics", "tracking", "spatial.layout", ...) and to the shell's own events ("down",
// "notice", "hotkeys", "updateProgress"); it returns a function that stops listening.
"use strict";

window.Bridge = (() => {
  const T = window.__TAURI__;
  const handlers = {};
  const on = (type, fn) => {
    (handlers[type] = handlers[type] || []).push(fn);
    return () => { const list = handlers[type]; const i = list ? list.indexOf(fn) : -1; if (i >= 0) list.splice(i, 1); };
  };
  const fire = (type, data) => (handlers[type] || []).slice().forEach((fn) => { try { fn(data); } catch (e) { console.error(e); } });
  const fail = (code, message) => Object.assign(new Error(message), { code });

  // Requests waiting for their reply, by id.
  const pending = new Map();
  let nextId = 1;
  const settle = (reply) => {
    const p = reply && pending.get(reply.id);
    if (!p) return;
    pending.delete(reply.id);
    clearTimeout(p.timer);
    if (reply.ok) p.resolve(reply.result);
    else p.reject(fail((reply.error && reply.error.code) || "internal", (reply.error && reply.error.message) || "The engine refused the command."));
  };
  const failAll = (code, message) => {
    for (const [id, p] of pending) { clearTimeout(p.timer); p.reject(fail(code, message)); pending.delete(id); }
  };
  // Builds the message for a request. selectOutput/selectSource have always used "id" for
  // the device, so for them the device goes in "deviceId".
  const requestMessage = (cmd, args, id) => {
    const message = Object.assign({}, args || {}, { cmd });
    if ((cmd === "selectOutput" || cmd === "selectSource") && message.deviceId === undefined && message.id !== undefined) message.deviceId = message.id;
    message.id = id;
    return message;
  };
  const makeRequest = (transport) => (cmd, args, timeoutMs = 10000) => {
    const id = "ui-" + nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { pending.delete(id); reject(fail("timeout", "The engine did not answer in time.")); }, timeoutMs);
      pending.set(id, { resolve, reject, timer });
      Promise.resolve(transport(requestMessage(cmd, args, id))).catch((e) => {
        if (!pending.has(id)) return;
        clearTimeout(timer);
        pending.delete(id);
        reject(fail("send_failed", String((e && e.message) || e)));
      });
    });
  };

  if (T && T.core) {
    const invoke = T.core.invoke;
    const win = T.window.getCurrentWindow();
    // The event types the shell has always sent under their own names...
    for (const [event, types] of [
      ["engine://state", ["state"]], ["engine://headphones", ["headphones"]], ["engine://status", ["status"]],
      ["engine://error", ["error"]], ["engine://down", ["down"]], ["engine://notice", ["notice"]], ["app://hotkeys", ["hotkeys"]],
      ["engine://info", ["info", "engineInfo"]], ["engine://health", ["health"]], ["engine://profiles", ["profiles"]],
      ["engine://protocol-error", ["protocolError"]], ["app://update", ["updateProgress"]],
    ]) {
      T.event.listen(event, (e) => types.forEach((type) => fire(type, e.payload)));
    }
    // ...and every other engine event, generically. The shell also sends the types above
    // this way; they are skipped here so nothing fires twice.
    const SPECIFIC = new Set(["state", "headphones", "status", "error", "fatal", "engineInfo", "health", "profiles", "protocolError"]);
    T.event.listen("engine://event", (e) => {
      const p = e.payload;
      if (p && typeof p.type === "string" && !SPECIFIC.has(p.type)) fire(p.type, p.data);
    });
    T.event.listen("engine://reply", (e) => settle(e.payload));
    // A stopped engine will never answer what it was asked.
    T.event.listen("engine://down", () => failAll("engine_down", "The audio engine stopped before answering."));
    return {
      preview: false,
      on,
      send: (message) => invoke("engine_send", { message }).catch((e) => fire("error", { message: String(e) })),
      request: makeRequest((message) => invoke("engine_send", { message })),
      snapshot: () => invoke("engine_snapshot"),
      ready: () => invoke("window_ready"),
      openRelease: (url) => invoke("open_release", { url }),
      openSoundSettings: (which) => invoke("open_sound_settings", { which }),
      getAutostart: () => invoke("get_autostart"),
      setAutostart: (enabled) => invoke("set_autostart", { enabled }),
      getShortcuts: () => invoke("get_shortcuts"),
      setShortcuts: (bindings) => invoke("set_shortcuts", { bindings }),
      userFolder: () => invoke("user_folder"),
      openUserFolder: () => invoke("open_user_folder"),
      saveReport: (text) => invoke("save_report", { text }),
      // One-click updates (lib.rs): "auto" | "portable" | "manual"; check finds a signed
      // update ({available, version, notes}); install downloads, verifies and installs it.
      updateMode: () => invoke("update_mode"),
      updateCheck: () => invoke("update_check"),
      updateInstall: () => invoke("update_install"),
      minimize: () => win.minimize(),
      toggleMaximize: () => win.toggleMaximize(),
      close: () => win.close(),
      onResized: (fn) => win.onResized(fn),
      isMaximized: () => win.isMaximized(),
    };
  }

  // ------------------------------------------------------------- browser preview
  // Everything below is made up, for working on the design in a plain browser. Pages show
  // a "Preview" badge when Bridge.preview is true; none of this reaches the real app.
  // ?routes=none leaves out the second virtual device, so the App mixer's placement guide
  // can be seen with no spare device to suggest.
  const noSpareDevice = /[?&]routes=none(&|$)/.test((typeof location !== "undefined" && location.search) || "");
  // ?model=buds: headphones that are not Sony, so sound only (no controls, no head tracking).
  const audioOnly = /[?&]model=buds(&|$)/i.test((typeof location !== "undefined" && location.search) || "") ? "Galaxy Buds3 Pro" : null;
  const devices = [
    { id: "hp", name: "Headphones (" + (audioOnly || "WH-1000XM6 Stereo") + ")", kind: "headphones", channels: 2, maxChannels: 2, sampleRate: 48000 },
    { id: "steam", name: "Speakers (Steam Streaming Speakers)", kind: "virtual", channels: 8, maxChannels: 8, sampleRate: 48000 },
    { id: "spk", name: "Speakers (Realtek(R) Audio)", kind: "speakers", channels: 2, maxChannels: 6, sampleRate: 48000 },
    { id: "vad", name: "Speakers (Virtual Audio Driver)", kind: "virtual", channels: 2, maxChannels: 2, sampleRate: 48000 },
  ].filter((d) => !(noSpareDevice && d.id === "vad"));
  const layout71 = {
    names: ["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"],
    azimuth: [-30, 30, 0, 0, -150, 150, -90, 90],
    isLfe: [false, false, false, true, false, false, false, false],
  };
  const state = {
    version: "0.14.0", engine: "rust", engineState: "Idle", recovering: false,
    isOn: false, isRunning: false, testing: false, audition: null, directCompare: false, isFixing: false,
    trackerMissing: false, statusText: "Off", statusKind: "idle", error: null, devices,
    outputId: "hp", sourceId: "steam", sourceLayoutText: "Set to 7.1 surround.", canSetUpSurround: false,
    noVirtualDevice: false,
    sourceHint: "While spatial audio is on, Soundstage makes “Speakers (Steam Streaming Speakers)” the Windows output and switches back when you turn it off.",
    // The built-in profile and assets/ear-profiles/index.json's list (checked by tools/test-ui-pages.js).
    earProfiles: [{ id: "mit-kemar", name: "KEMAR dummy head (MIT)", source: "MIT Media Lab, Gardner & Martin, 1994", dataset: "MIT KEMAR (diffuse-field equalized)", kind: "dummy head", recommended: true, itdUs: 709, origin: "builtIn" }].concat([
      ["sadie-d1", "KEMAR dummy head (SADIE)", "SADIE II", "dummy head", 789, false],
      ["sadie-d2", "Neumann KU 100 dummy head", "SADIE II", "dummy head", 719, true],
      ["sadie-h3", "Listener 3", "SADIE II", "listener", 766, false],
      ["sadie-h4", "Listener 4", "SADIE II", "listener", 747, false],
      ["sadie-h5", "Listener 5", "SADIE II", "listener", 711, false],
      ["sadie-h6", "Listener 6", "SADIE II", "listener", 766, false],
      ["sadie-h7", "Listener 7", "SADIE II", "listener", 734, false],
      ["sadie-h8", "Listener 8", "SADIE II", "listener", 745, false],
      ["sadie-h9", "Listener 9", "SADIE II", "listener", 745, false],
      ["sadie-h10", "Listener 10", "SADIE II", "listener", 703, false],
      ["sadie-h11", "Listener 11", "SADIE II", "listener", 771, false],
      ["sadie-h12", "Listener 12", "SADIE II", "listener", 760, false],
      ["sadie-h13", "Listener 13", "SADIE II", "listener", 758, false],
      ["sadie-h14", "Listener 14", "SADIE II", "listener", 693, false],
      ["sadie-h15", "Listener 15", "SADIE II", "listener", 729, false],
      ["sadie-h16", "Listener 16", "SADIE II", "listener", 732, false],
      ["sadie-h17", "Listener 17", "SADIE II", "listener", 727, false],
      ["sadie-h18", "Listener 18", "SADIE II", "listener", 773, false],
      ["sadie-h19", "Listener 19", "SADIE II", "listener", 784, false],
      ["sadie-h20", "Listener 20", "SADIE II", "listener", 711, false],
      ["hutubs-pp1", "FABIAN dummy head (HUTUBS)", "HUTUBS", "dummy head", 750, true],
      ["hutubs-pp7", "HUTUBS listener 7", "HUTUBS", "listener", 724, false],
      ["hutubs-pp10", "HUTUBS listener 10", "HUTUBS", "listener", 768, false],
      ["hutubs-pp24", "HUTUBS listener 24", "HUTUBS", "listener", 734, false],
      ["hutubs-pp27", "HUTUBS listener 27", "HUTUBS", "listener", 714, false],
      ["hutubs-pp44", "HUTUBS listener 44", "HUTUBS", "listener", 745, false],
      ["hutubs-pp68", "HUTUBS listener 68", "HUTUBS", "listener", 750, false],
      ["hutubs-pp71", "HUTUBS listener 71", "HUTUBS", "listener", 758, false],
      ["hutubs-pp81", "HUTUBS listener 81", "HUTUBS", "listener", 669, false],
      ["hutubs-pp85", "HUTUBS listener 85", "HUTUBS", "listener", 802, false],
      ["viking-t", "KEMAR, large pinnae (Viking)", "Viking v2", "dummy head", 701, true],
      ["viking-c", "KEMAR with replica ears C (Viking)", "Viking v2", "dummy head, replica ears", 701, false],
      ["viking-f", "KEMAR with replica ears F (Viking)", "Viking v2", "dummy head, replica ears", 698, false],
      ["viking-h", "KEMAR with replica ears H (Viking)", "Viking v2", "dummy head, replica ears", 701, false],
      ["viking-i", "KEMAR with replica ears I (Viking)", "Viking v2", "dummy head, replica ears", 690, false],
      ["viking-n", "KEMAR with replica ears N (Viking)", "Viking v2", "dummy head, replica ears", 695, false],
      ["viking-o", "KEMAR with replica ears O (Viking)", "Viking v2", "dummy head, replica ears", 698, false],
      ["viking-q", "KEMAR with replica ears Q (Viking)", "Viking v2", "dummy head, replica ears", 701, false],
      ["viking-s", "KEMAR with replica ears S (Viking)", "Viking v2", "dummy head, replica ears", 693, false],
    ].map(([id, name, dataset, kind, itdUs, recommended]) => ({ id, name, source: "", dataset, kind, recommended, itdUs, origin: "bundled" }))),
    layout: layout71, update: { version: "0.10.1", url: "https://github.com/hawk0x/Soundstage/releases/latest" },
    settings: {
      tracking: true, autoCenter: true, predictionMs: 100, measuredModel: true, earProfile: "mit-kemar", roomPercent: 15, matchDirect: true,
      autoSwitchOutput: true, closeToTray: true, hotkeys: true, checkForUpdates: true, latency: 0, engine: 0,
      buffering: { queueMs: 0, maxQueueMs: 0, outputMs: 0, adaptive: true },
      trackingConfig: { mode: "Default", sensitivity: 1, smoothing: 0.5, predictionStrength: 1, invertYaw: false, invertPitch: false, invertRoll: false, pitchEnabled: true, rollEnabled: true },
      gameView: { enabled: false, mode: "smooth", gain: 2, invertYaw: false, invertPitch: false, angle: 20, leftKey: "", rightKey: "", clientInstalled: true },
    },
    // "Use Soundstage defaults" as the Rust engine reports it (service/use_defaults.rs);
    // ?defaults=1 starts with it on. previewDefaults() below keeps it in step.
    useDefaults: null,
    // The Windows output notice (docs/protocol.md#windows-output-notice); see previewOutput below.
    outputNotice: null,
  };
  // The settings the defaults play, and the user's previous ear profile for "Back to".
  const DEFAULT_SOUND = { measuredModel: true, earProfile: "mit-kemar", roomPercent: 15, matchDirect: true };
  let defaultsOn = false, previousEar = null;
  function previewDefaults() {
    const st = state.settings;
    const name = (id) => { const p = state.earProfiles.find((q) => q.id === id); return p ? p.name : null; };
    const prev = previousEar && previousEar !== st.earProfile && name(previousEar) ? previousEar : null;
    const mine = { measuredModel: st.measuredModel, earProfile: st.earProfile, roomPercent: st.roomPercent, matchDirect: st.matchDirect };
    state.useDefaults = {
      enabled: defaultsOn, covers: ["earProfile", "measuredModel", "room", "matchDirect", "processing", "headphoneCorrection"],
      defaultEarProfile: "mit-kemar", defaultEarProfileName: name("mit-kemar"), previousEarProfile: prev, previousEarProfileName: prev && name(prev),
      effective: Object.assign({}, defaultsOn ? DEFAULT_SOUND : mine, { processing: defaultsOn ? "defaults" : "yours", headphoneCorrection: !defaultsOn }),
    };
    return state.useDefaults;
  }
  // Which headphones the preview pretends are connected: ?model=xm5 (WH-1000XM5), xm4, wf
  // (WF-1000XM5, a model not in the table) or the default xm6. pages/preview-data.js builds
  // the matching capability table (the `devices` event); ?unverified=1 starts with
  // "Allow unverified controls" on.
  const PREVIEW_MODELS = { xm6: "WH-1000XM6", xm5: "WH-1000XM5", xm4: "WH-1000XM4", wf: "WF-1000XM5" };
  const query = new URLSearchParams((typeof location !== "undefined" && location.search) || "");
  const previewModel = PREVIEW_MODELS[String(query.get("model") || "").toLowerCase()] || PREVIEW_MODELS.xm6;
  defaultsOn = query.get("defaults") === "1";
  previewDefaults();
  const hp = {
    connected: true, connecting: false, status: "Connected", audioOnly: null, model: previewModel, firmware: "3.1.5", battery: 82, charging: false, codec: "LDAC",
    noise: { supported: true, mode: "nc", ambientLevel: 12, focusOnVoice: false, autoAmbientSupported: true, autoAmbient: false },
    eq: { supported: true, preset: 160, bands: [8, 7, 6, 5, 6, 6, 7, 8, 9, 7], centre: 6,
      presets: [{ value: 0, name: "Off" }, { value: 48, name: "Heavy" }, { value: 49, name: "Clear" }, { value: 50, name: "Hard" }, { value: 51, name: "Soft" }, { value: 160, name: "Custom" }] },
    speakToChat: false, dsee: true, pauseWhenRemoved: true, priority: 0, autoPowerOff: 16, autoPowerOffOptions: [16, 17], volume: 14,
    switches: [{ slot: 209, name: "Touch sensor control panel", on: true }, { slot: 210, name: "Connect to 2 devices at once", on: false }, { slot: 211, name: "Hear your own voice on calls", on: true }],
    listening: { mode: "standard", roomSize: 1, backgroundMusic: true, cinema: true }, noiseButton: 2,
    voiceAssistant: { value: 255, available: true, options: [{ value: 48, name: "Phone's own assistant" }, { value: 49, name: "Google Assistant" }, { value: 52, name: "Sony Voice Control" }, { value: 255, name: "None" }] },
  };
  const capabilities = ["protocol.ids", "protocol.errors", "protocol.health", "settings.schema", "profiles", "profiles.importExport", "profiles.auto", "headphones",
    "audio.diagnostics", "audio.recovery", "audio.buffering", "audio.formats", "tracking.diagnostics", "tracking.config", "gameView",
    "spatial.layouts", "spatial.liveSwitch", "hrtf.library", "hrtf.sofaImport", "fx.chain", "fx.spectrum", "fx.audition", "room.acoustics", "room.impulseResponse",
    "devices.management", "devices.capabilities", "devices.batteryAlerts", "devices.presets", "calibration.headphoneCorrection", "sound.defaults", "output.switchBack"];
  const engineInfo = { protocol: 2, minProtocol: 1, engine: "rust", version: state.version, schemaVersion: 2, capabilities, client: "preview", clientProtocol: 2 };
  const copy = (v) => JSON.parse(JSON.stringify(v));
  const emitState = () => setTimeout(() => fire("state", copy(state)), 30);
  const emitHp = () => setTimeout(() => fire("headphones", audioOnly ? { connected: false, connecting: false, audioOnly,
    status: audioOnly + " is connected for sound. Its own controls and head tracking are not available: Soundstage only knows Sony's." } : copy(hp)), 30);
  const quat = (yaw, pitch, roll) => {
    const r = Math.PI / 360, cy = Math.cos(yaw * r), sy = Math.sin(yaw * r), cp = Math.cos(pitch * r), sp = Math.sin(pitch * r), cr = Math.cos(roll * r), sr = Math.sin(roll * r);
    return { w: cr * cp * cy + sr * sp * sy, x: sr * cp * cy - cr * sp * sy, y: cr * sp * cy + sr * cp * sy, z: cr * cp * sy - sr * sp * cy };
  };
  const t0 = performance.now();
  const started = Date.now();
  let pose = { yaw: 0, pitch: 0, roll: 0 };
  // The delay breakdown (`status.latency`) as the Rust engine reports it: capture, queue and
  // Windows buffer made up; processing from the preview's limiter (pages/preview-data.js);
  // the renderer's own delay at 48 kHz (measured responses 19.3 samples, plus 256 for the
  // tone match; the simple head model 0.255 ms).
  const previewLatency = (running, t) => {
    if (!running) return { totalMs: 0, captureMs: 0, queueMs: 0, outputBufferMs: 0, processingMs: 0, renderMs: 0 };
    const st = state.settings;
    const parts = {
      captureMs: 10, queueMs: 8 + 0.6 * Math.sin(t), outputBufferMs: 10.5,
      processingMs: window.Bridge && typeof window.Bridge.previewProcessingMs === "function" ? window.Bridge.previewProcessingMs() : 0,
      renderMs: st.measuredModel ? (19.3 + (st.matchDirect ? 256 : 0)) / 48 : 1000 * 0.0875 / 343,
    };
    return Object.assign({ totalMs: parts.captureMs + parts.queueMs + parts.outputBufferMs + parts.processingMs + parts.renderMs }, parts);
  };
  setInterval(() => {
    const t = (performance.now() - t0) / 1000;
    const running = state.isRunning;
    const peaks = running ? layout71.names.map((_, i) => Math.max(0, 0.15 + 0.5 * Math.abs(Math.sin(t * (1.3 + i * 0.37) + i)))) : null;
    const tracked = running && !audioOnly;
    pose = tracked ? { yaw: 38 * Math.sin(t * 0.5), pitch: 6 * Math.sin(t * 0.8), roll: 3 * Math.sin(t * 0.6) } : { yaw: 0, pitch: 0, roll: 0 };
    const lat = previewLatency(running, t);
    fire("status", {
      running, yaw: pose.yaw, pitch: pose.pitch, roll: pose.roll,
      trackerRate: tracked ? 25 : 0, tracked, inputDb: running ? -14 + 6 * Math.sin(t * 3) : -120,
      outputDb: running ? -12 + 5 * Math.sin(t * 2.7) : -120, peaks, bufferMs: running ? 9 : 0, underruns: 0,
      latencyMs: lat.totalMs, latency: lat, targetMs: running ? 8 : 0,
    });
  }, 33);
  const trackingSnapshot = () => {
    const running = state.isRunning && state.settings.tracking && !audioOnly;
    const angles = (k) => running ? { quaternion: quat(pose.yaw * k, pose.pitch * k, pose.roll * k), yaw: pose.yaw * k, pitch: pose.pitch * k, roll: pose.roll * k } : null;
    return {
      state: running ? "Streaming" : state.isRunning && state.settings.tracking ? "Searching" : "Off", device: running ? hp.model : null, enabled: state.settings.tracking,
      sensor: angles(1.02), filtered: angles(1), predicted: angles(1.05), output: { yaw: pose.yaw, pitch: pose.pitch, roll: pose.roll },
      measured: { rateHz: running ? 50 : null, jitterMs: running ? 1.2 : null, sampleAgeMs: running ? 9 : null, angularSpeedDps: running ? 18 : 0,
        accepted: running ? Math.round((performance.now() - t0) / 20) : 0, duplicates: 0, invalid: 0, nonFinite: 0, outOfRange: 0, jumps: 0, discontinuities: 0, stalls: 0, reconnects: 0, reanchoredAgoMs: null },
      estimated: { missedSamples: 0, filterDelayMs: 40, outputSmoothingMs: 15, predictionMs: state.settings.predictionMs, trackingDelayMs: running ? -45 : null,
        basis: "sensor period/2 + filter delay + output smoothing - prediction; excludes the headphones' own sensor and Bluetooth delay, which are unavailable" },
    };
  };
  const hist = (p50) => ({ count: 1200, meanUs: p50 * 1.1, p50Us: p50, p95Us: p50 * 1.8, p99Us: p50 * 2.6, maxUs: p50 * 4 });
  const diagnosticsSnapshot = () => {
    const running = state.isRunning;
    return {
      state: state.engineState, atUnixMs: Date.now(), errors: [], deviceEvents: [],
      recovery: { phase: "idle", nextRetryInS: null, attempts: null, reason: null, episodeS: null, history: [] },
      devices: { output: { id: "{0.0.0.00000000}.{preview-hp}", name: devices[0].name, state: "active" },
        source: { id: "{0.0.0.00000000}.{preview-steam}", name: devices[1].name, state: "active" }, windowsDefaultId: "{0.0.0.00000000}.{preview-steam}", notifications: true },
      session: !running ? null : {
        id: 1, running: true, uptimeS: (performance.now() - t0) / 1000, demo: state.testing,
        source: { id: "{0.0.0.00000000}.{preview-steam}", name: devices[1].name, sampleRate: 48000, channels: 8, channelMask: "0x63F", bits: 32, validBits: 32, sampleFormat: "f32", describe: "48000 Hz, 8 ch, 32-bit float" },
        output: { id: "{0.0.0.00000000}.{preview-hp}", name: devices[0].name, sampleRate: 48000, channels: 2, channelMask: "0x3", bits: 32, validBits: 32, sampleFormat: "f32", describe: "48000 Hz, 2 ch, 32-bit float" },
        sourceRate: 48000, outputRate: 48000, sourceChannels: 8, layout: layout71.names, outputMap: [0, 1], renderer: "measured", captureMode: "events",
        buffering: { mode: "Lowest", queueMs: 8, maxQueueMs: 35, outputMs: 10, adaptive: true, targetMs: 8, baseTargetMs: 8, maxTargetMs: 35, shrinks: 0, clockCorrectionPpm: 12 },
        counters: { captureFrames: 4800000, capturePackets: 10000, outputFrames: 4799000, underruns: 0, overruns: 0, droppedFrames: 0, skippedFrames: 0, discontinuities: 0, silentPackets: 0, clippedSamples: 0, clipEvents: 0, queueMisuse: 0 },
        levels: { peakInDb5s: -6, peakOutDb5s: -4 },
        queue: { nowMs: 8.2, last5s: { minMs: 6.1, avgMs: 8.3, maxMs: 10.2, samples: 500 }, sinceStart: { minMs: 5.2, avgMs: 8.4, maxMs: 12.4, samples: 10000 } },
        timing: { packetProcess: { sinceStart: hist(180), last5s: hist(175) }, outputWork: { sinceStart: hist(40), last5s: hist(38) }, outputWake: { sinceStart: hist(1000), last5s: hist(1000) },
          dspCpuPercent: { last5s: 1.9, sinceStart: 2.0 }, note: "Preview values." },
        latency: ((L) => ({ totalMs: { value: L.totalMs, kind: "estimated" }, engineMs: { value: L.totalMs, kind: "estimated" }, capturePacketMs: { value: L.captureMs, kind: "estimated" },
          queueMs: { value: L.queueMs, kind: "measured" }, outputBufferMs: { value: L.outputBufferMs, kind: "measured" },
          processingMs: { value: L.processingMs, kind: "computed" }, processingFrames: Math.round(L.processingMs * 48), renderMs: { value: L.renderMs, kind: "computed" }, renderFrames: L.renderMs * 48,
          resamplerMs: { value: 0, kind: "computed" }, bluetoothMs: { value: null, kind: "unavailable" }, note: "Preview values." }))(previewLatency(true, (performance.now() - t0) / 1000)),
      },
    };
  };
  setInterval(() => { if (state.isRunning) { fire("tracking", trackingSnapshot()); } }, 100);
  setInterval(() => { if (state.isRunning) fire("diagnostics", diagnosticsSnapshot()); }, 1000);
  setInterval(() => fire("health", { engine: "rust", protocol: 2, uptimeSec: Math.round((Date.now() - started) / 1000), pendingCommands: 0, commandsHandled: 12, protocolErrors: 0, lastError: null }), 5000);

  // The Windows output notice, preview only: ?output=1 (another program moves Windows to the
  // laptop speakers) or ?output=hp (straight to the headphones, spatial audio bypassed) makes
  // the move 2.5 s after spatial audio starts. Bridge.previewOutputChange(id) moves it by
  // hand ("steam" is the capture device). The engine waits 1.5 s for a change to settle;
  // the preview reports it at once.
  const routedId = "steam";
  const outputQuery = String(query.get("output") || "").toLowerCase();
  let keptOutput = null;
  const deviceRef = (id) => { const d = devices.find((x) => x.id === id); return id ? { id, name: d ? d.name : "another device" } : null; };
  const outputKind = (id) => (id === state.outputId ? "headphones" : "other");
  const outputChanged = (kind, id, reason) => setTimeout(() => fire("output.changed", { kind, current: deviceRef(id), routed: deviceRef(routedId), reason: reason || null }), 30);
  function previewOutputChange(id) {
    if (!state.isOn || !state.isRunning || !state.settings.autoSwitchOutput) return;
    if (id === routedId) {
      keptOutput = null;
      if (state.outputNotice) { state.outputNotice = null; outputChanged("cleared", null, "back"); emitState(); }
      return;
    }
    if (id === keptOutput || (state.outputNotice && state.outputNotice.current.id === id)) return;
    keptOutput = null;
    state.outputNotice = { kind: outputKind(id), current: deviceRef(id), routed: deviceRef(routedId) };
    outputChanged(outputKind(id), id, null);
    emitState();
  }
  function outputReset() {
    keptOutput = null;
    if (state.outputNotice) { state.outputNotice = null; outputChanged("cleared", null, "stopped"); }
  }
  const refuseWith = (code, message) => { const e = new Error(message); e.code = code; throw e; };
  function previewOutputCmd(cmd) {
    if (cmd === "output.keep") {
      const n = state.outputNotice || refuseWith("invalid_argument", "There is no change of the Windows output to keep.");
      keptOutput = n.current.id;
      state.outputNotice = null;
      outputChanged("cleared", keptOutput, "kept");
      emitState();
      return { kept: deviceRef(keptOutput) };
    }
    if (!state.isOn || state.testing) refuseWith("invalid_argument", "Spatial audio is off, so there is nothing to switch back.");
    keptOutput = null;
    if (state.outputNotice) { state.outputNotice = null; outputChanged("cleared", null, "switchedBack"); }
    emitState();
    return { switched: true, current: deviceRef(routedId) };
  }

  // pages/preview-data.js may refuse headphone controls the way the engine's model check does.
  // "Find your EQ" (pages/preview-data.js answers its command): what the engine's state says.
  const previewAudition = (what) => {
    if (what === "music") { state.testing = true; state.isOn = false; state.isRunning = true; }
    else if (state.audition === "music") { state.testing = false; state.isRunning = false; }
    state.audition = what;
    emitState();
  };
  let hpGate = null;
  const send = (m) => {
    const refusal = hpGate && typeof m.cmd === "string" && m.cmd.startsWith("hp.") ? hpGate(m.cmd) : null;
    if (refusal) { setTimeout(() => fire("error", refusal), 30); return Promise.resolve(); }
    switch (m.cmd) {
      case "hello": emitState(); emitHp(); setTimeout(() => fire("engineInfo", copy(engineInfo)), 30); setTimeout(() => fire("info", copy(engineInfo)), 30); break;
      case "toggleSpatial": case "setSpatial": {
        const on = m.cmd === "setSpatial" ? m.on : !state.isOn;
        outputReset();
        state.isOn = on; state.testing = false; state.trackerMissing = false;
        state.statusText = on ? "Starting…" : "Off"; state.statusKind = "idle"; state.engineState = on ? "Starting" : "Idle"; emitState();
        if (on) setTimeout(() => {
          state.isRunning = true; state.engineState = "Running"; state.statusText = audioOnly ? "On · looking for head tracker" : "On · head tracking active"; state.statusKind = "ok"; emitState();
          if (audioOnly) setTimeout(() => { if (state.isOn) { state.trackerMissing = true; state.statusText = "On · no head tracking"; state.statusKind = "warn"; emitState(); } }, 3000);
          if (outputQuery === "1" || outputQuery === "hp") setTimeout(() => previewOutputChange(outputQuery === "hp" ? state.outputId : "spk"), 2500);
        }, 700);
        else { state.isRunning = false; emitState(); }
        break;
      }
      case "testSound":
        state.testing = !state.testing; state.isOn = false; state.isRunning = state.testing; state.engineState = state.testing ? "Running" : "Idle";
        state.statusText = state.testing ? "Playing test sound" : "Off"; state.statusKind = state.testing ? "ok" : "idle"; emitState(); break;
      case "setSetting":
        if (m.key === "earProfile" && m.value !== state.settings.earProfile) {
          // the engine's rule: choosing the default remembers the one before, any other forgets it
          previousEar = m.value === "mit-kemar" ? state.settings.earProfile : null;
        }
        state.settings[m.key] = m.value;
        previewDefaults();
        if (m.key === "engine") state.engine = m.value === 1 ? "classic" : "rust";
        emitState();
        break;
      case "tracking.setConfig": {
        const c = state.settings.trackingConfig;
        const presets = { Relaxed: [0.75, 0.6], Default: [0.5, 1], Fast: [0.2, 1] };
        if (m.mode && presets[m.mode]) { c.smoothing = presets[m.mode][0]; c.predictionStrength = presets[m.mode][1]; c.mode = m.mode; }
        for (const k of ["sensitivity", "smoothing", "predictionStrength", "invertYaw", "invertPitch", "invertRoll", "pitchEnabled", "rollEnabled"]) if (k in m) c[k] = m[k];
        const match = Object.keys(presets).find((p) => presets[p][0] === c.smoothing && presets[p][1] === c.predictionStrength);
        c.mode = match || "Custom";
        emitState();
        break;
      }
      case "gameView.setConfig":
        for (const k of Object.keys(state.settings.gameView)) if (k in m) state.settings.gameView[k] = m[k];
        emitState();
        break;
      case "tracking.snapshot": setTimeout(() => fire("tracking", trackingSnapshot()), 30); break;
      case "audio.diagnostics": setTimeout(() => fire("diagnostics", diagnosticsSnapshot()), 30); break;
      case "directCompare": state.directCompare = m.on; emitState(); break;
      case "defaults.get": emitState(); break;
      case "defaults.set": defaultsOn = !!m.enabled; previewDefaults(); emitState(); break;
      case "selectOutput": state.outputId = m.id; emitState(); break;
      case "selectSource": state.sourceId = m.id; emitState(); break;
      case "refreshDevices": emitState(); break;
      case "dismissError": state.error = null; emitState(); break;
      case "hp.noise": Object.assign(hp.noise, { mode: m.mode, ambientLevel: m.ambientLevel, focusOnVoice: m.focusOnVoice, autoAmbient: m.autoAmbient }); emitHp(); break;
      case "hp.eqPreset": hp.eq.preset = m.value; emitHp(); break;
      case "hp.eqBands": hp.eq.bands = m.steps; hp.eq.preset = 160; emitHp(); break;
      case "hp.volume": hp.volume = m.value; emitHp(); break;
      case "hp.listeningMode": Object.assign(hp.listening, { mode: m.mode, roomSize: m.roomSize }); emitHp(); break;
      case "hp.voiceAssistant": hp.voiceAssistant.value = m.value; hp.listening.backgroundMusic = m.value < 49 || m.value > 52; emitHp(); break;
      case "hp.powerOff": hp.connected = false; hp.status = "Headphones disconnected."; emitHp(); break;
      case "hp.connect": hp.connected = true; hp.status = "Connected"; emitHp(); break;
      default:
        if (m.cmd.startsWith("hp.")) {
          const key = { "hp.speakToChat": "speakToChat", "hp.dsee": "dsee", "hp.pauseWhenRemoved": "pauseWhenRemoved", "hp.priority": "priority", "hp.autoPowerOff": "autoPowerOff", "hp.noiseButton": "noiseButton" }[m.cmd];
          if (key) hp[key] = "on" in m ? m.on : m.value;
          emitHp();
        }
    }
    return Promise.resolve();
  };

  // Profiles, kept in memory for the preview only.
  const profiles = ["Communication", "Gaming", "General", "Movies", "Music"].map((name) => ({ name }));
  let activeProfile = null;
  const findProfile = (name) => profiles.find((p) => p.name.toLowerCase() === String(name || "").toLowerCase());
  const profileList = () => ({ profiles: profiles.slice().sort((a, b) => a.name.localeCompare(b.name)).map((p) => ({ name: p.name, active: p.name === activeProfile })), active: activeProfile });
  const refuse = (code, message) => { throw fail(code, message); };
  // Automatic switching, preview only: made-up apps; a rule whose app is "playing" here
  // shows as switched (nothing is applied).
  const autoCfg = { enabled: false, rules: [], revertTo: null };
  const previewApps = [{ exe: "discord.exe", name: "Discord", active: false }, { exe: "game.exe", name: "", active: true }, { exe: "spotify.exe", name: "Spotify", active: true }];
  const autoStatus = () => {
    if (!autoCfg.enabled) return { enabled: false, state: "off", app: null, profile: null, previous: null, revertTo: autoCfg.revertTo, message: "Automatic switching is off.", sinceMs: Date.now() };
    const hit = autoCfg.rules.find((r) => previewApps.some((x) => x.active && x.exe === r.app));
    return hit
      ? { enabled: true, state: "switched", app: hit.app, profile: hit.profile, previous: activeProfile, revertTo: autoCfg.revertTo, message: "Switched to " + hit.profile + " because " + hit.app + " is playing. (Preview)", sinceMs: Date.now() }
      : { enabled: true, state: "watching", app: null, profile: null, previous: null, revertTo: autoCfg.revertTo, message: autoCfg.rules.length ? "Watching for the apps in your rules." : "Add a rule to switch profiles automatically.", sinceMs: Date.now() };
  };
  const autoReply = () => ({
    config: { enabled: autoCfg.enabled, revertTo: autoCfg.revertTo, rules: autoCfg.rules.map((r) => ({ app: r.app, profile: r.profile, missing: !findProfile(r.profile) })) },
    status: autoStatus(), apps: copy(previewApps), profiles: profiles.map((p) => p.name).sort(), activateAfterMs: 3000, releaseAfterMs: 10000,
  });
  const autoSet = (a) => {
    if (typeof a.enabled === "boolean") autoCfg.enabled = a.enabled;
    if ("rules" in a) {
      if (!Array.isArray(a.rules)) refuse("invalid_argument", "\"rules\" must be a list of {app, profile}.");
      autoCfg.rules = a.rules.map((r, i) => {
        const key = String(r.app || "").trim().toLowerCase().replace(/\.exe$/, "");
        if (!key || /[\\/:]/.test(key)) refuse("invalid_argument", "Rule " + (i + 1) + ": give the executable's file name, such as discord.exe");
        const p = findProfile(r.profile) || refuse("not_found", "Rule " + (i + 1) + ": there is no profile called \u201c" + r.profile + "\u201d.");
        return { app: key + ".exe", profile: p.name };
      });
    }
    if ("revertTo" in a) autoCfg.revertTo = a.revertTo ? (findProfile(a.revertTo) || refuse("not_found", "There is no profile called \u201c" + a.revertTo + "\u201d.")).name : null;
    setTimeout(() => fire("autoProfile", autoStatus()), 20);
    return autoReply();
  };
  const profileCmd = (cmd, a) => {
    const need = (n) => findProfile(n) || refuse("not_found", "There is no profile called \u201c" + n + "\u201d.");
    const free = (n) => { if (!n || !String(n).trim()) refuse("invalid_argument", "Give the profile a name."); if (findProfile(n)) refuse("already_exists", "A profile called \u201c" + n + "\u201d already exists."); return String(n).trim(); };
    let result;
    switch (cmd) {
      case "profile.list": return profileList();
      case "profile.autoGet": return autoReply();
      case "profile.autoSet": return autoSet(a);
      case "profile.create": profiles.push({ name: free(a.name) }); result = { name: a.name }; break;
      case "profile.saveCurrent": { const created = !findProfile(a.name); if (created) profiles.push({ name: free(a.name) }); result = { name: a.name, created }; break; }
      case "profile.apply": activeProfile = need(a.name).name; result = { name: activeProfile, changed: ["RoomPercent"], restarted: false, notes: [] }; break;
      case "profile.delete": { const p = need(a.name); profiles.splice(profiles.indexOf(p), 1); if (activeProfile === p.name) activeProfile = null; result = { name: p.name }; break; }
      case "profile.duplicate": need(a.name); profiles.push({ name: free(a.newName) }); result = { name: a.newName }; break;
      case "profile.rename": { const p = need(a.name); if (p.name.toLowerCase() !== String(a.newName).toLowerCase()) free(a.newName); const from = p.name; p.name = a.newName; if (activeProfile === from) activeProfile = p.name; for (const r of autoCfg.rules) if (r.profile === from) r.profile = p.name; if (autoCfg.revertTo === from) autoCfg.revertTo = p.name; result = { name: p.name, from }; break; }
      case "profile.import": case "profile.export": refuse("unsupported", "Files cannot be read or written in the browser preview."); break;
      default: refuse("unknown_command", "Unknown command " + cmd);
    }
    setTimeout(() => fire("profiles", profileList()), 20);
    return result;
  };

  // Hooks for page modules (pages/preview-data.js): previewResponders[cmd](args) answers a
  // request (return a result or a Promise, or throw an Error with .code), previewEmit
  // fires an event to on() listeners.
  const previewResponders = {};
  let settingsHook = null;
  const previewTransport = (m) => {
    const { id, deviceId, cmd, ...rest } = m;
    const args = Object.assign({}, rest);
    if (deviceId !== undefined) args.id = deviceId;
    const answer = (fn) => setTimeout(() => {
      Promise.resolve().then(fn)
        .then((result) => settle({ id, ok: true, result: result === undefined ? {} : result }))
        .catch((e) => settle({ id, ok: false, error: { code: (e && e.code) || "internal", message: (e && e.message) || String(e) } }));
    }, 30);
    if (typeof previewResponders[cmd] === "function") { answer(() => previewResponders[cmd](args)); return Promise.resolve(); }
    if (cmd.startsWith("profile.")) { answer(() => profileCmd(cmd, args)); return Promise.resolve(); }
    if (cmd === "audio.diagnostics") { answer(() => diagnosticsSnapshot()); return Promise.resolve(); }
    if (cmd === "defaults.set" && typeof args.enabled !== "boolean") { answer(() => { const e = new Error("\"enabled\" must be true or false."); e.code = "invalid_argument"; throw e; }); return Promise.resolve(); }
    if (cmd === "defaults.get" || cmd === "defaults.set") return send(Object.assign({ cmd }, args)).then(() => answer(() => copy(state.useDefaults)));
    if (cmd === "tracking.snapshot") { answer(() => trackingSnapshot()); return Promise.resolve(); }
    if (cmd === "output.switchBack" || cmd === "output.keep") { answer(() => previewOutputCmd(cmd)); return Promise.resolve(); }
    if (cmd === "hello") { answer(() => copy(engineInfo)); return send({ cmd }); }
    return send(Object.assign({ cmd }, args)).then(() => answer(() => ({})));
  };
  let autostart = false;
  let shortcuts = { toggleSpatial: "Ctrl+Alt+S", recenter: "Ctrl+Alt+R", toggleNoise: "Ctrl+Alt+N" };
  const defaults = Object.assign({}, shortcuts);
  const shortcutInfo = () => ({ enabled: state.settings.hotkeys, bindings: Object.assign({}, shortcuts), defaults: Object.assign({}, defaults), conflict: false, conflicts: [], loadProblem: null });
  const notHere = () => Promise.reject(new Error("Not available in the browser preview."));
  // A pretend one-click update: progress events, then it resolves (the real app exits).
  const previewInstall = () => new Promise((resolve) => {
    const total = 42 * 1024 * 1024;
    let done = 0;
    const tick = setInterval(() => {
      done = Math.min(total, done + total / 25);
      fire("updateProgress", { phase: "download", downloaded: done, total });
      if (done >= total) {
        clearInterval(tick);
        fire("updateProgress", { phase: "install" });
        setTimeout(resolve, 600);
      }
    }, 80);
  });
  return {
    preview: true, previewAudition,
    on,
    send,
    request: makeRequest(previewTransport),
    previewResponders,
    previewEmit: (type, data) => fire(type, data),
    previewModel,
    previewAllowUnverified: query.get("unverified") === "1",
    setPreviewHpGate: (fn) => { hpGate = typeof fn === "function" ? fn : null; },
    previewOutputChange,
    // The made-up devices and the ids the preview state picks (pages/preview-data.js's mixer).
    previewDevices: devices.map((d) => Object.assign({}, d)),
    previewDeviceIds: { output: "hp", source: "steam" },
    // pages/preview-data.js imitates what happens after a Windows settings page opens.
    setPreviewSettingsHook: (fn) => { settingsHook = typeof fn === "function" ? fn : null; },
    snapshot: () => Promise.resolve({ state: null, headphones: null, forcedClassic: false, engineInfo: null, capabilities: [], health: null }),
    ready: () => Promise.resolve(),
    openRelease: (url) => { window.open(url, "_blank"); return Promise.resolve(); },
    openSoundSettings: (which) => { if (settingsHook) settingsHook(which); return Promise.resolve(); },
    getAutostart: () => Promise.resolve(autostart),
    setAutostart: (v) => { autostart = v; return Promise.resolve(v); },
    getShortcuts: () => Promise.resolve(shortcutInfo()),
    setShortcuts: (b) => { shortcuts = Object.assign({}, shortcuts, b); const info = shortcutInfo(); setTimeout(() => fire("hotkeys", info), 10); return Promise.resolve(info); },
    userFolder: notHere,
    openUserFolder: notHere,
    saveReport: notHere,
    updateMode: () => Promise.resolve("auto"),
    updateCheck: () => new Promise((r) => setTimeout(() => r({ available: true, version: state.update.version, notes: "Preview notes." }), 400)),
    updateInstall: previewInstall,
    minimize: () => Promise.resolve(),
    toggleMaximize: () => Promise.resolve(),
    close: () => Promise.resolve(),
    onResized: () => Promise.resolve(),
    isMaximized: () => Promise.resolve(false),
  };
})();
