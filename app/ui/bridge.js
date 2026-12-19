// The page's link to the rest of the app. Inside Soundstage it talks to the Rust shell
// (which relays to the audio engine). Opened in a plain browser it runs a small preview
// with made-up values, so the design can be worked on without Windows or headphones.
//
// send(message) fires a command and forgets it (protocol 1). request(cmd, args) sends it
// with a request id and returns a Promise for the engine's reply: it resolves with the
// reply's result, or rejects with an Error whose .code is the engine's error code (see
// docs/protocol.md), "timeout", "engine_down" or "send_failed".
"use strict";

window.Bridge = (() => {
  const T = window.__TAURI__;
  const handlers = {};
  const on = (type, fn) => { (handlers[type] = handlers[type] || []).push(fn); };
  const fire = (type, data) => (handlers[type] || []).forEach((fn) => { try { fn(data); } catch (e) { console.error(e); } });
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
    for (const [event, type] of [
      ["engine://state", "state"], ["engine://headphones", "headphones"], ["engine://status", "status"],
      ["engine://error", "error"], ["engine://down", "down"], ["engine://notice", "notice"], ["app://hotkeys", "hotkeys"],
      ["engine://info", "info"], ["engine://health", "health"], ["engine://profiles", "profiles"],
      ["engine://protocol-error", "protocolError"],
    ]) {
      T.event.listen(event, (e) => fire(type, e.payload));
    }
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
      minimize: () => win.minimize(),
      toggleMaximize: () => win.toggleMaximize(),
      close: () => win.close(),
      onResized: (fn) => win.onResized(fn),
      isMaximized: () => win.isMaximized(),
    };
  }

  // ------------------------------------------------------------- browser preview
  const devices = [
    { id: "hp", name: "Headphones (WH-1000XM6 Stereo)", channels: 2, maxChannels: 2, sampleRate: 48000 },
    { id: "steam", name: "Speakers (Steam Streaming Speakers)", channels: 8, maxChannels: 8, sampleRate: 48000 },
    { id: "spk", name: "Speakers (Realtek(R) Audio)", channels: 2, maxChannels: 6, sampleRate: 48000 },
  ];
  const layout71 = {
    names: ["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"],
    azimuth: [-30, 30, 0, 0, -150, 150, -90, 90],
    isLfe: [false, false, false, true, false, false, false, false],
  };
  const state = {
    version: "0.4.0", engine: "rust", isOn: false, isRunning: false, testing: false, directCompare: false, isFixing: false,
    trackerMissing: false, statusText: "Off", statusKind: "idle", error: null, devices,
    outputId: "hp", sourceId: "steam", sourceLayoutText: "Set to 7.1 surround.", canSetUpSurround: false,
    noVirtualDevice: false,
    sourceHint: "While spatial audio is on, Soundstage makes “Speakers (Steam Streaming Speakers)” the Windows output and switches back when you turn it off.",
    earProfiles: [{ id: "mit-kemar", name: "KEMAR dummy head (MIT)" }, { id: "sadie-d1", name: "KEMAR dummy head (SADIE)" }, { id: "sadie-d2", name: "Neumann KU 100 dummy head" }]
      .concat([3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20].map((n) => ({ id: "sadie-h" + n, name: "Listener " + n }))),
    layout: layout71, update: { version: "0.2.1", url: "https://github.com/NithishRamamourthy/soundstage/releases/latest" },
    settings: { tracking: true, autoCenter: true, predictionMs: 100, measuredModel: true, earProfile: "mit-kemar", roomPercent: 15, matchDirect: true, autoSwitchOutput: true, closeToTray: true, hotkeys: true, checkForUpdates: true, latency: 0, engine: 0 },
  };
  const hp = {
    connected: true, connecting: false, status: "Connected", model: "WH-1000XM6", firmware: "3.1.5", battery: 82, charging: false, codec: "LDAC",
    noise: { supported: true, mode: "nc", ambientLevel: 12, focusOnVoice: false, autoAmbientSupported: true, autoAmbient: false },
    eq: { supported: true, preset: 160, bands: [8, 7, 6, 5, 6, 6, 7, 8, 9, 7], centre: 6,
      presets: [{ value: 0, name: "Off" }, { value: 48, name: "Heavy" }, { value: 49, name: "Clear" }, { value: 50, name: "Hard" }, { value: 51, name: "Soft" }, { value: 160, name: "Custom" }] },
    speakToChat: false, dsee: true, pauseWhenRemoved: true, priority: 0, autoPowerOff: 16, autoPowerOffOptions: [16, 17], volume: 14,
    switches: [{ slot: 209, name: "Touch sensor control panel", on: true }, { slot: 210, name: "Connect to 2 devices at once", on: false }],
  };
  const emitState = () => setTimeout(() => fire("state", JSON.parse(JSON.stringify(state))), 30);
  const emitHp = () => setTimeout(() => fire("headphones", JSON.parse(JSON.stringify(hp))), 30);
  let t0 = performance.now();
  setInterval(() => {
    const t = (performance.now() - t0) / 1000;
    const running = state.isRunning;
    const peaks = running ? layout71.names.map((_, i) => Math.max(0, 0.15 + 0.5 * Math.abs(Math.sin(t * (1.3 + i * 0.37) + i)))) : null;
    fire("status", {
      running, yaw: running ? 38 * Math.sin(t * 0.5) : 0, pitch: running ? 6 * Math.sin(t * 0.8) : 0, roll: running ? 3 * Math.sin(t * 0.6) : 0,
      trackerRate: running ? 25 : 0, tracked: running, inputDb: running ? -14 + 6 * Math.sin(t * 3) : -120,
      outputDb: running ? -12 + 5 * Math.sin(t * 2.7) : -120, peaks, bufferMs: running ? 9 : 0, underruns: 0,
      latencyMs: running ? 29 + Math.sin(t) : 0, targetMs: running ? 8 : 0,
    });
  }, 33);

  const send = (m) => {
    switch (m.cmd) {
      case "hello": emitState(); emitHp(); break;
      case "toggleSpatial": case "setSpatial": {
        const on = m.cmd === "setSpatial" ? m.on : !state.isOn;
        state.isOn = on; state.testing = false;
        state.statusText = on ? "Starting…" : "Off"; state.statusKind = "idle"; emitState();
        if (on) setTimeout(() => { state.isRunning = true; state.statusText = "On · head tracking active"; state.statusKind = "ok"; emitState(); }, 700);
        else { state.isRunning = false; emitState(); }
        break;
      }
      case "testSound":
        state.testing = !state.testing; state.isOn = false; state.isRunning = state.testing;
        state.statusText = state.testing ? "Playing test sound" : "Off"; state.statusKind = state.testing ? "ok" : "idle"; emitState(); break;
      case "setSetting":
        state.settings[m.key] = m.value;
        if (m.key === "engine") state.engine = m.value === 1 ? "classic" : "rust";
        emitState();
        break;
      case "directCompare": state.directCompare = m.on; emitState(); break;
      case "selectOutput": state.outputId = m.id; emitState(); break;
      case "selectSource": state.sourceId = m.id; emitState(); break;
      case "refreshDevices": emitState(); break;
      case "dismissError": state.error = null; emitState(); break;
      case "hp.noise": Object.assign(hp.noise, { mode: m.mode, ambientLevel: m.ambientLevel, focusOnVoice: m.focusOnVoice, autoAmbient: m.autoAmbient }); emitHp(); break;
      case "hp.eqPreset": hp.eq.preset = m.value; emitHp(); break;
      case "hp.eqBands": hp.eq.bands = m.steps; hp.eq.preset = 160; emitHp(); break;
      case "hp.volume": hp.volume = m.value; emitHp(); break;
      case "hp.powerOff": hp.connected = false; hp.status = "Headphones disconnected."; emitHp(); break;
      case "hp.connect": hp.connected = true; hp.status = "Connected"; emitHp(); break;
      default:
        if (m.cmd.startsWith("hp.")) {
          const key = { "hp.speakToChat": "speakToChat", "hp.dsee": "dsee", "hp.pauseWhenRemoved": "pauseWhenRemoved", "hp.priority": "priority", "hp.autoPowerOff": "autoPowerOff" }[m.cmd];
          if (key) hp[key] = "on" in m ? m.on : m.value;
          emitHp();
        }
    }
    return Promise.resolve();
  };
  // The preview answers requests for the commands it imitates; profiles and other engine
  // features are not imitated, so their requests fail with "unsupported".
  const previewTransport = (m) => {
    if (m.cmd.startsWith("profile.")) {
      setTimeout(() => settle({ id: m.id, ok: false, error: { code: "unsupported", message: "Not available in the browser preview." } }), 30);
      return Promise.resolve();
    }
    const { id, deviceId, ...rest } = m;
    if (deviceId !== undefined) rest.id = deviceId;
    return send(rest).then(() => setTimeout(() => settle({ id, ok: true, result: {} }), 30));
  };
  let autostart = false;
  return {
    preview: true,
    on,
    send,
    request: makeRequest(previewTransport),
    snapshot: () => Promise.resolve({ state: null, headphones: null, forcedClassic: false, engineInfo: null, capabilities: [], health: null }),
    ready: () => Promise.resolve(),
    openRelease: (url) => { window.open(url, "_blank"); return Promise.resolve(); },
    openSoundSettings: () => Promise.resolve(),
    getAutostart: () => Promise.resolve(autostart),
    setAutostart: (v) => { autostart = v; return Promise.resolve(v); },
    minimize: () => Promise.resolve(),
    toggleMaximize: () => Promise.resolve(),
    close: () => Promise.resolve(),
    onResized: () => Promise.resolve(),
    isMaximized: () => Promise.resolve(false),
  };
})();
