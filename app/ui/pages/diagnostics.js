// Diagnostics: what the engine measures about itself, labelled measured / estimated /
// unavailable exactly as the engine labels it (docs/engine-diagnostics.md,
// docs/head-tracking.md), a troubleshooting assistant built from those same fields, and a
// diagnostic report the user reviews before copying or saving it.
//
// Sources: `diagnostics` events and the audio.diagnostics reply (Rust engine), `tracking`
// (tracking.snapshot), `health`, `engineInfo`, `state`, `status`, `headphones`, and the
// shell's `down` event. Nothing is estimated here that the engine did not estimate.
"use strict";

(() => {
  const NAME = "diagnostics";

  // ----------------------------------------------------------------- helpers
  function h(tag, props, ...kids) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(props || {})) {
      if (v == null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "text") el.textContent = v;
      else if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v);
      else el.setAttribute(k, v === true ? "" : String(v));
    }
    for (const c of kids.flat()) if (c != null && c !== false) el.append(c.nodeType ? c : document.createTextNode(String(c)));
    return el;
  }
  const errText = (e) => (e && e.message) || String(e);
  const num = (v) => typeof v === "number" && Number.isFinite(v);
  const fmt = (v, digits = 1, unit = "") => (num(v) ? v.toFixed(digits) + (unit ? " " + unit : "") : "–");
  const int = (v) => (num(v) ? Math.round(v).toLocaleString("en-US") : "–");
  const us = (v) => (!num(v) ? "–" : v >= 1000 ? (v / 1000).toFixed(v >= 10000 ? 1 : 2) + " ms" : Math.round(v) + " µs");
  const when = (ms) => (num(ms) ? new Date(ms).toLocaleTimeString() : "–");
  const ago = (ms) => {
    if (!num(ms)) return "";
    const s = Math.max(0, (Date.now() - ms) / 1000);
    return s < 60 ? Math.round(s) + " s ago" : s < 3600 ? Math.round(s / 60) + " min ago" : Math.round(s / 3600) + " h ago";
  };
  const duration = (s) => {
    if (!num(s)) return "–";
    if (s < 60) return Math.round(s) + " s";
    if (s < 3600) return Math.floor(s / 60) + " min " + Math.round(s % 60) + " s";
    return Math.floor(s / 3600) + " h " + Math.floor((s % 3600) / 60) + " min";
  };
  /** A short, stable stand-in for a device id (FNV-1a), so a report never carries the id itself. */
  function hashId(id) {
    if (id == null) return null;
    let x = 0x811c9dc5;
    for (const ch of String(id)) { x ^= ch.codePointAt(0); x = Math.imul(x, 0x01000193) >>> 0; }
    return "dev-" + x.toString(16).padStart(8, "0");
  }
  /** Shortens a Windows endpoint id for display: "{0.0.0.00000000}.{a1b2…}" -> "…a1b2c3d4}". */
  const shortId = (id) => (id == null ? "–" : String(id).length > 16 ? "…" + String(id).slice(-12) : String(id));
  const tag = (kind) => h("span", { class: "tag " + (kind || "unavailable"), "data-tip": TAG_TIPS[kind] || "" }, kind || "unavailable");
  const TAG_TIPS = {
    measured: "Measured by the engine's own clock and counters",
    estimated: "Estimated by the engine from measured pieces",
    computed: "Computed exactly from the settings the audio is running with (filter and block sizes)",
    unavailable: "Windows or the headphones do not report this",
  };

  function kvList(rows) {
    const dl = h("dl", { class: "kv" });
    for (const [label, value, extra] of rows) {
      if (value === undefined) continue;
      dl.append(h("dt", { text: label }), h("dd", null, value == null ? "–" : value, extra || null));
    }
    return dl;
  }
  function table(headers, rows, wrapCols = []) {
    const t = h("table", { class: "data-table" },
      h("thead", null, h("tr", null, headers.map((x) => h("th", { text: x })))),
      h("tbody", null, rows.map((r) => h("tr", null, r.map((c, i) => h("td", { class: wrapCols.includes(i) ? "wrap" : null }, c == null ? "–" : c))))));
    return h("div", { class: "table-wrap" }, t);
  }
  function card(title, i, search, ...rest) {
    const head = h("div", { class: "card-head" }, h("h2", { text: title }));
    const body = h("div", { class: "diag-card-body" });
    const c = h("div", { class: "card", style: "--i:" + i, "data-search": search || null }, head, body, ...rest);
    return { card: c, head, body };
  }

  // ---------------------------------------------------- troubleshooting rules
  // Each check reads real fields and returns findings: {level, title, detail, actions}.
  // Levels: ok, info, warn, bad. A topic with no data says what it is waiting for.
  const TOPICS = [
    ["engine", "Engine start"],
    ["audio", "No audio"],
    ["dropouts", "Dropouts"],
    ["latency", "Latency"],
    ["tracking", "Head tracking"],
    ["bluetooth", "Headphones and Bluetooth"],
    ["channels", "Channels"],
  ];
  const RANK = { bad: 0, warn: 1, info: 2, ok: 3 };

  function troubleshoot(ctx, act) {
    const { state: s, status: st, diag: d, tracking: t, hp, health, conn, info } = ctx;
    const out = Object.fromEntries(TOPICS.map(([k]) => [k, []]));
    const add = (topic, level, title, detail, actions) => out[topic].push({ level, title, detail: detail || "", actions: actions || [] });
    const session = d && d.session;

    // Engine start.
    if (conn === "stopped") add("engine", "bad", "The audio engine keeps stopping", "Soundstage stopped restarting it after five tries in ten minutes. Restart Soundstage; if it happens again, reinstall it and check engine.log (see docs/troubleshooting.md).");
    else if (conn === "restarting") add("engine", "warn", "The audio engine stopped and is restarting", "Soundstage restarts it by itself.");
    else if (!s) add("engine", "info", "Waiting for the audio engine", "No state has arrived from the engine yet.");
    else {
      if (s.engine === "classic" && s.settings && s.settings.engine === 0) add("engine", "warn", "The classic engine is running instead of the new one", "The new engine failed to start or stopped twice, so the classic engine took over until Soundstage restarts.");
      if (health && num(health.pendingCommands) && health.pendingCommands > 8) add("engine", "warn", "The engine is slow to answer", health.pendingCommands + " commands are waiting for the engine's command thread (counted by the engine).");
      if (health && health.lastError && num(health.lastError.atSec) && num(health.uptimeSec) && health.uptimeSec - health.lastError.atSec < 120) add("engine", "info", "Last refused command: " + (health.lastError.code || "error"), health.lastError.message || "");
      if (s.engineState === "Faulted") add("engine", "bad", "Audio stopped because of a fault", s.error || (d && d.recovery && d.recovery.reason) || "", [act.retry]);
      if (!out.engine.length) add("engine", "ok", "The engine is running", (info ? (info.engine === "classic" ? "Classic" : "Rust") + " engine " + (info.version || "") : s.engine === "classic" ? "Classic engine" : "Rust engine") + (health && num(health.uptimeSec) ? ", up " + duration(health.uptimeSec) : "") + ".");
    }

    // No audio.
    if (s) {
      if (!s.outputId) add("audio", "bad", "No headphones chosen", "Choose your headphones under Spatial audio > Devices.", [act.go("spatial", "Choose devices")]);
      if (s.noVirtualDevice) add("audio", "bad", "No virtual playback device found", "Apps need a virtual device to play into, such as the Virtual Audio Driver or Steam Streaming Speakers (docs/installation.md).", [act.refresh]);
      else if (!s.sourceId) add("audio", "bad", "No capture device chosen", "Choose the virtual device apps play into under Spatial audio > Devices.", [act.go("spatial", "Choose devices")]);
      if (d && d.devices) {
        for (const [side, label] of [["output", "headphones"], ["source", "capture device"]]) {
          const dev = d.devices[side];
          if (dev && dev.state && dev.state !== "active") add("audio", "bad", "The " + label + " is " + dev.state + " in Windows", (dev.name || "The device") + " is not an active playback device right now.", [act.sound]);
        }
      }
      if (s.isOn && !s.isRunning && !s.recovering && s.engineState !== "Starting") add("audio", "warn", "Spatial audio is on but not running", s.error || s.statusText || "", [act.retry]);
      if (s.recovering && d && d.recovery) {
        const r = d.recovery;
        add("audio", r.phase === "gaveUp" ? "bad" : "warn", r.phase === "gaveUp" ? "Reconnecting gave up" : "Reconnecting to the audio devices",
          (r.reason ? "Reason: " + r.reason + ". " : "") + (num(r.attempts) ? r.attempts + " attempt" + (r.attempts === 1 ? "" : "s") + ". " : "") + (num(r.nextRetryInS) ? "Next try in " + Math.ceil(r.nextRetryInS) + " s." : ""), [act.retry]);
      }
      if (s.isRunning && !s.testing && st && st.running) {
        if (st.inputDb <= -100) {
          let why = "Apps must play into the capture device.";
          if (d && d.devices && d.devices.source && d.devices.windowsDefaultId && d.devices.windowsDefaultId !== d.devices.source.id) why = "Windows' default output is not the capture device, so apps play elsewhere. " + (s.settings && s.settings.autoSwitchOutput ? "" : "Turn on \u201cSwitch the Windows output for me\u201d in Settings, or set it in Windows.");
          add("audio", "warn", "Nothing is arriving from the capture device", why, [act.sound]);
        } else if (st.outputDb <= -100 && st.inputDb > -60) add("audio", "warn", "Sound arrives but none goes out", "The input has signal and the output is silent.");
      }
      if (!out.audio.length) add("audio", s.isRunning ? "ok" : "info", s.isRunning ? "Audio is flowing" : "Spatial audio is off", s.isRunning ? (st && st.inputDb > -100 ? "Input level " + Math.round(st.inputDb) + " dB (measured)." : "") : "Turn it on to check the audio path.");
    }

    // Dropouts.
    if (session && session.counters) {
      const c = session.counters;
      const recent = ctx.underrunsRecent;
      if (c.underruns > 0) {
        add("dropouts", recent > 0 ? "bad" : "warn", int(c.underruns) + " dropout" + (c.underruns === 1 ? "" : "s") + " since the session started" + (recent > 0 ? ", " + recent + " in the last 10 s" : ""),
          "The queue ran dry (measured). The engine grows its queue after each one" + (session.buffering ? " (target now " + fmt(session.buffering.targetMs) + " ms of up to " + fmt(session.buffering.maxTargetMs) + ")" : "") + ". If they keep coming, choose a safer Delay.", s && s.settings && s.settings.latency < 2 ? [act.safer] : []);
      }
      if (c.overruns > 0 || c.droppedFrames > 0) add("dropouts", "warn", int(c.droppedFrames) + " frames dropped", "The output stalled long enough for the queue to fill (" + int(c.overruns) + " overrun" + (c.overruns === 1 ? "" : "s") + ", measured).");
      if (c.discontinuities > 0) add("dropouts", "info", int(c.discontinuities) + " capture discontinuities", "Windows flagged gaps in the captured audio (measured).");
      const cpu = session.timing && session.timing.dspCpuPercent && session.timing.dspCpuPercent.last5s;
      if (num(cpu) && cpu > 50) add("dropouts", "warn", "Spatial processing uses " + Math.round(cpu) + "% of a core", "Over the last 5 s (measured). Fewer channels or the simple head model need less.");
      if (!out.dropouts.length) add("dropouts", "ok", "No dropouts", "None since the session started (measured).");
    }

    // Latency.
    if (session && session.latency) {
      const L = session.latency;
      const total = (L.totalMs || L.engineMs || {}).value;
      const part = (k) => (L[k] && num(L[k].value) ? L[k].value : 0);
      if (num(total)) add("latency", total > 60 ? "warn" : "ok", "Soundstage adds about " + Math.round(total) + " ms", (L.renderMs ? "Captured packet, queue and the headphones' Windows buffer (measured), plus the processing chain and the renderer (computed from your settings). " : "Estimated by the engine: capture packet, queue and the headphones' Windows buffer. ") + (total > 60 ? "Lowest Delay keeps less queued; dropouts make the engine queue more." : ""), total > 60 && s && s.settings && s.settings.latency > 0 ? [act.lower] : []);
      if (part("processingMs") >= 0.5) add("latency", "info", "Processing adds " + fmt(part("processingMs"), 1, "ms"), "The limiter's look-ahead and an impulse response's convolution block hold the sound back while they are on (Soundstage EQ and Room pages).");
      if (part("renderMs") >= 3) add("latency", "info", "The renderer adds " + fmt(part("renderMs"), 1, "ms"), "Most of it is Match direct sound, a linear-phase tone filter (256 samples). Turning it off on the Spatial audio page saves that much.");
      if (session.buffering && num(session.buffering.targetMs) && num(session.buffering.baseTargetMs) && session.buffering.targetMs > session.buffering.baseTargetMs + 0.5) add("latency", "info", "The queue grew after dropouts", "Target " + fmt(session.buffering.targetMs) + " ms, base " + fmt(session.buffering.baseTargetMs) + " ms; it shrinks again after 30 s without dropouts.");
      add("latency", "info", "Bluetooth delay is not included", "Windows does not report Bluetooth transmission latency, so it is unavailable everywhere in Soundstage.");
    }

    // Head tracking.
    if (s) {
      const untracked = window.HpAccess.noTracker(hp, t, st);
      if (s.settings && s.settings.tracking === false) add("tracking", "info", "Head tracking is off", "Turn it on under Head tracking.", [act.go("tracking", "Open head tracking")]);
      else if (untracked) add("tracking", "info", "Head tracking is not available with these headphones", window.HpAccess.trackingNote(untracked));
      else if (s.trackerMissing) add("tracking", "warn", "No head-tracking data is arriving", "Windows sometimes leaves the motion sensor switched off after a restart.", [act.fixTracker]);
      if (t && t.state && !untracked && !(s.settings && s.settings.tracking === false)) {
        const m = t.measured || {};
        if (t.state === "Unavailable") add("tracking", "info", "No head tracker on this system", "The engine has no head tracker support here.");
        else if (t.state === "Searching" || t.state === "Disconnected") add("tracking", "warn", t.state === "Searching" ? "Looking for the head-tracking sensor" : "The head-tracking sensor was lost", "Head tracking needs headphones that expose the head-tracker sensor (docs/compatibility.md).");
        else if (t.state === "Stalled") add("tracking", "warn", "The sensor stopped sending for a moment", "The last pose is held; after 3 s the scene eases back to front.");
        else if (t.state === "Streaming") {
          const bad = (m.invalid || 0) + (m.nonFinite || 0) + (m.outOfRange || 0) + (m.jumps || 0);
          if (num(m.jitterMs) && m.jitterMs > 10) add("tracking", "warn", "Sensor timing is uneven", "Jitter " + fmt(m.jitterMs) + " ms (measured over the last 64 samples).");
          if (bad > 0) add("tracking", "info", bad + " sensor samples rejected", "Invalid, out-of-range or impossible jumps (measured).");
          if (!out.tracking.length) add("tracking", "ok", "Streaming" + (num(m.rateHz) ? " at " + Math.round(m.rateHz) + " updates/s" : ""), t.device ? "From " + t.device + "." : "");
        } else if (t.state === "Off" && !out.tracking.length) add("tracking", "info", "Not running", "Head tracking runs while spatial audio or the test sound is on.");
      } else if (!out.tracking.length && st && st.running) {
        add("tracking", st.trackerRate >= 1 ? "ok" : "warn", st.trackerRate >= 1 ? Math.round(st.trackerRate) + " tracker updates/s" : "No tracker updates", "From the engine's status (measured).");
      }
    }

    // Headphones and Bluetooth.
    if (hp) {
      const audioOnly = window.HpAccess.audioOnlyName(hp);
      if (audioOnly) add("bluetooth", "info", audioOnly + " is connected for sound", window.HpAccess.WORKS + " " + window.HpAccess.NEEDS_SONY);
      else if (!hp.connected) add("bluetooth", "warn", hp.connecting ? "Connecting to the headphones' controls" : "Headphone controls not connected", (hp.status || "") + " Audio still plays through Windows; only the controls need this link.", [act.connect]);
      else {
        if (num(hp.battery) && hp.battery >= 0 && hp.battery <= 15) add("bluetooth", "warn", "Battery at " + hp.battery + "%", hp.charging ? "Charging." : "Charge them soon.");
        if (!out.bluetooth.length) add("bluetooth", "ok", "Connected to " + (hp.model || "the headphones"), [hp.codec ? "Codec " + hp.codec : null, num(hp.battery) && hp.battery >= 0 ? "battery " + hp.battery + "%" : null].filter(Boolean).join(", ") + (hp.codec ? " (as reported by the headphones)." : ""));
      }
    }

    // Channels.
    if (s) {
      if (!s.layout && s.sourceId) add("channels", "warn", "No speaker layout from the capture device", s.sourceLayoutText || "");
      else if (s.layout && Array.isArray(s.layout.names)) {
        if (s.canSetUpSurround) add("channels", "info", "The capture device could carry surround", (s.sourceLayoutText || "") + " Set it to 5.1 or 7.1 for real surround positions.", [act.surround]);
        else add("channels", "ok", s.layout.names.length + " channels: " + s.layout.names.join(" "), s.sourceLayoutText || "");
      }
      if (session && session.output && num(session.output.channels) && session.output.channels > 2) add("channels", "info", "The headphones' device has " + session.output.channels + " channels", "Left and right go to its front pair; the others stay silent.");
      if (session && session.counters && session.counters.clippedSamples > 0) add("channels", "warn", int(session.counters.clippedSamples) + " output samples clipped", "In " + int(session.counters.clipEvents) + " buffers (measured). Lower the app's volume, or turn on Match direct sound.");
    }

    for (const k of Object.keys(out)) out[k].sort((a, b) => RANK[a.level] - RANK[b.level]);
    return out;
  }

  // ------------------------------------------------------------------ report
  const SCRUB_PATHS = [/[A-Za-z]:\\Users\\[^\\"/]+/g, /\/home\/[^/"\s]+/g, /\/Users\/[^/"\s]+/g];
  /** The report: the latest snapshots, with device ids hashed, paths scrubbed and (unless kept) device names replaced. */
  function buildReport(ctx, keepNames) {
    const names = new Map();
    const devName = (n) => {
      if (n == null) return null;
      if (keepNames) return n;
      if (!names.has(n)) names.set(n, "device " + (names.size + 1));
      return names.get(n);
    };
    const ID_KEYS = new Set(["id", "outputId", "sourceId", "windowsDefaultId"]);
    // Device names appear under "name"; without them, the same names inside messages go too.
    const seen = [];
    const collect = (v, key) => {
      if (Array.isArray(v)) v.forEach((x) => collect(x, null));
      else if (v && typeof v === "object") for (const [k, x] of Object.entries(v)) collect(x, k);
      else if (key === "name" && typeof v === "string" && v.length > 2 && !seen.includes(v)) seen.push(v);
    };
    const walk = (v, key) => {
      if (Array.isArray(v)) return v.map((x) => walk(x, null));
      if (v && typeof v === "object") {
        const o = {};
        for (const [k, x] of Object.entries(v)) o[k] = walk(x, k);
        return o;
      }
      if (typeof v === "string") {
        if (ID_KEYS.has(key)) return hashId(v);
        if (key === "name") return devName(v);
        let t = v;
        for (const rx of SCRUB_PATHS) t = t.replace(rx, (m) => m.replace(/(Users\\|home\/|Users\/)[^\\/]+/, "$1<user>"));
        if (!keepNames) for (const n of seen.slice().sort((a, b) => b.length - a.length)) t = t.split(n).join(devName(n));
        return t;
      }
      return v;
    };
    const s = ctx.state;
    const stateCopy = s ? {
      version: s.version, engine: s.engine, engineState: s.engineState, recovering: s.recovering,
      isOn: s.isOn, isRunning: s.isRunning, testing: s.testing, directCompare: s.directCompare,
      statusText: s.statusText, statusKind: s.statusKind, error: s.error, trackerMissing: s.trackerMissing,
      noVirtualDevice: s.noVirtualDevice, canSetUpSurround: s.canSetUpSurround, sourceLayoutText: s.sourceLayoutText,
      outputId: s.outputId, sourceId: s.sourceId, layout: s.layout,
      devices: Array.isArray(s.devices) ? s.devices.map((d) => ({ id: d.id, name: d.name, kind: d.kind, channels: d.channels, maxChannels: d.maxChannels, sampleRate: d.sampleRate })) : null,
      earProfiles: Array.isArray(s.earProfiles) ? s.earProfiles.map((p) => p.id) : null,
      settings: s.settings, spatial: s.spatial,
    } : null;
    const hp = ctx.hp ? (({ connected, connecting, audioOnly, model, firmware, codec, battery, charging, noise, eq, speakToChat, dsee, pauseWhenRemoved, volume }) =>
      // Under "name", so it is left out like the other device names.
      ({ connected, connecting, audioOnly: audioOnly ? { name: audioOnly } : null, model, firmware, codec, battery, charging, noise, eq: eq ? { supported: eq.supported, preset: eq.preset, bands: eq.bands } : undefined, speakToChat, dsee, pauseWhenRemoved, volume }))(ctx.hp) : null;
    const info = ctx.info ? Object.assign({}, ctx.info) : null;
    if (info) delete info.client;
    const findings = troubleshoot(ctx, ACT_STUB);
    const report = {
      report: "Soundstage diagnostic report",
      format: 1,
      createdUtc: new Date().toISOString(),
      preview: !!ctx.preview || undefined,
      privacy: "Device ids are replaced by short hashes" + (keepNames ? "" : ", device names by numbers") + ", user folder names are removed, and profile names are left out.",
      engineInfo: info,
      health: ctx.health,
      connection: ctx.conn,
      state: stateCopy,
      status: ctx.status,
      headphones: hp,
      diagnostics: ctx.diag,
      tracking: ctx.tracking,
      profiles: ctx.profiles ? { count: Array.isArray(ctx.profiles.profiles) ? ctx.profiles.profiles.length : null, anyActive: !!ctx.profiles.active } : null,
      troubleshooting: TOPICS.map(([k, label]) => ({ topic: label, findings: findings[k].map((f) => ({ level: f.level, title: f.title, detail: f.detail })) })),
    };
    collect(report, null);
    return JSON.stringify(walk(report, null), null, 2);
  }
  const ACT_STUB = new Proxy({}, { get: () => (...a) => (a.length ? { label: "", run() {} } : null) });

  async function copyText(text) {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) { await navigator.clipboard.writeText(text); return true; }
    } catch (e) { /* fall back below */ }
    const ta = h("textarea", { style: "position:fixed;left:-9999px;top:0" });
    ta.value = text;
    document.body.append(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch (e) { ok = false; }
    ta.remove();
    return ok;
  }

  // ------------------------------------------------------------------- page
  function mount(el, api) {
    let alive = true;
    const ctx = {
      state: api.state(), status: null, diag: api.last("diagnostics"), tracking: api.last("tracking"),
      hp: api.last("headphones"), health: api.last("health"), info: api.last("engineInfo"), profiles: api.last("profiles"),
      conn: "ok", underrunsRecent: 0, preview: api.preview,
    };
    const underrunLog = []; // [time, underruns] for "in the last 10 s"
    let timingWindow = "last5s";
    let showAll = false;

    const has = (cap) => api.has(cap);
    const act = {
      retry: { label: "Retry now", run: () => api.request("audio.retry").then(() => api.toast("Retrying the audio devices…")).catch((e) => api.toast("Retry: " + errText(e), "error")), need: "audio.recovery" },
      refresh: { label: "Look again", run: () => api.request("refreshDevices", { force: true }).catch((e) => api.toast(errText(e), "error")) },
      fixTracker: { label: "Fix tracker", run: () => api.request("fixTracker").catch((e) => api.toast(errText(e), "error")) },
      connect: { label: "Try connecting", run: () => api.request("hp.connect").catch((e) => api.toast(errText(e), "error")) },
      safer: { label: "Use a safer delay", run: () => { const v = Math.min(2, ((ctx.state && ctx.state.settings && ctx.state.settings.latency) || 0) + 1); api.request("setSetting", { key: "latency", value: v }).then(() => api.toast("Delay set to " + ["Lowest", "Balanced", "Safest"][v] + ".")).catch((e) => api.toast(errText(e), "error")); } },
      lower: { label: "Use a lower delay", run: () => { const v = Math.max(0, ((ctx.state && ctx.state.settings && ctx.state.settings.latency) || 0) - 1); api.request("setSetting", { key: "latency", value: v }).then(() => api.toast("Delay set to " + ["Lowest", "Balanced", "Safest"][v] + ".")).catch((e) => api.toast(errText(e), "error")); } },
      sound: { label: "Windows sound settings", run: () => window.Bridge.openSoundSettings("sound").catch((e) => api.toast(errText(e), "error")) },
      surround: { label: "Set up surround", run: () => window.Bridge.openSoundSettings("surround").catch((e) => api.toast(errText(e), "error")) },
      go: (page, label) => ({ label, run: () => api.navigate(page) }),
    };

    // ------------------------------------------------------------ layout
    const btnRefresh = h("button", { class: "btn small", type: "button" }, "Refresh");
    const btnRetry = h("button", { class: "btn small", type: "button", "data-tip": "Try to start live audio again now (audio.retry)" }, "Retry now");
    const btnReport = h("button", { class: "btn small primary", type: "button", "data-search": "diag-report" }, "Export report…");
    const toolbar = h("div", { class: "btn-row diag-toolbar" }, btnRefresh, btnRetry, btnReport);
    const updated = h("span", { class: "note diag-updated" });

    const engineCard = card("Engine", 0, "diag-engine");
    engineCard.head.append(toolbar);
    const assistant = card("Troubleshooting", 1, "diag-troubleshoot");
    assistant.head.append(h("span", { class: "note", text: "From the engine's live reports" }));
    const sessionCard = card("Session", 2, "diag-session");
    const latencyCard = card("Latency", 3, "diag-latency");
    const timingCard = card("Timing", 4, "diag-timing");
    sessionCard.head.querySelector("h2").after(tag("measured"));
    const queueCard = card("Queue and counters", 5, "diag-counters");
    const devicesCard = card("Devices", 6, "diag-devices");
    const trackingCard = card("Head tracking", 7, "diag-tracking");
    const historyCard = card("History", 8, "diag-history");
    const unsupported = h("div", { class: "callout", hidden: true });

    const seg = h("div", { class: "segmented small two diag-window", role: "group", "aria-label": "Time window" },
      h("span", { class: "seg-thumb" }),
      h("button", { type: "button", "data-w": "last5s", class: "active", "aria-pressed": "true" }, "Last 5 s"),
      h("button", { type: "button", "data-w": "sinceStart", "aria-pressed": "false" }, "Since start"));
    seg.addEventListener("click", (e) => {
      const b = e.target.closest("button");
      if (!b) return;
      timingWindow = b.dataset.w;
      for (const x of seg.querySelectorAll("button")) { x.classList.toggle("active", x === b); x.setAttribute("aria-pressed", String(x === b)); }
      seg.querySelector(".seg-thumb").style.transform = timingWindow === "sinceStart" ? "translateX(100%)" : "";
      renderTiming();
    });
    timingCard.head.append(seg);

    el.append(
      unsupported,
      engineCard.card,
      assistant.card,
      h("div", { class: "diag-grid" }, sessionCard.card, latencyCard.card, timingCard.card, queueCard.card, devicesCard.card, trackingCard.card),
      historyCard.card,
      updated);

    btnRefresh.onclick = () => ask(true);
    btnRetry.onclick = () => act.retry.run();
    btnReport.onclick = () => openReport();

    // ------------------------------------------------------------ render
    function renderEngine() {
      const i = ctx.info, he = ctx.health, s = ctx.state;
      const caps = api.capabilities();
      const capBox = h("div", { class: "diag-caps" }, caps.length ? caps.map((c) => h("span", { class: "chip", text: c })) : h("span", { class: "note", text: "This engine does not list capabilities (it predates protocol 2)." }));
      engineCard.body.innerHTML = "";
      engineCard.body.append(kvList([
        ["Engine", i ? (i.engine === "classic" ? "Classic (C#)" : i.engine === "rust" ? "Rust" : String(i.engine)) + " " + (i.version || "") : s ? (s.engine === "classic" ? "Classic (C#)" : "Rust") + " " + (s.version || "") : null],
        ["Protocol", i ? i.protocol + (i.minProtocol != null ? " (accepts " + i.minProtocol + " and up)" : "") : null],
        ["Engine state", s && s.engineState ? s.engineState + (s.recovering ? " (reconnecting)" : "") : ctx.diag ? ctx.diag.state : null],
        ["Connection", { ok: "Running", restarting: "Restarting", stopped: "Stopped", connecting: "Connecting" }[ctx.conn]],
        ["Uptime", he ? duration(he.uptimeSec) : null, he ? tag("measured") : null],
        ["Commands handled", he ? int(he.commandsHandled) : null],
        ["Waiting commands", he ? int(he.pendingCommands) : null],
        ["Protocol errors", he ? int(he.protocolErrors) : null],
        ["Last refused command", he && he.lastError ? (he.lastError.code || "") + ": " + (he.lastError.message || "") : he ? "None" : null],
      ]), h("details", { class: "more" }, h("summary", { text: "Capabilities (" + caps.length + ")" }), capBox));
      btnRetry.disabled = !has("audio.recovery");
      btnRefresh.disabled = !has("audio.diagnostics");
      unsupported.hidden = !(i || s) || has("audio.diagnostics");
      unsupported.textContent = s && s.engine === "classic"
        ? "The classic engine does not report detailed audio diagnostics. Switch to the new engine in Settings > Audio engine to see them."
        : "This engine does not report detailed audio diagnostics.";
    }

    function renderAssistant() {
      const findings = troubleshoot(ctx, act);
      assistant.body.innerHTML = "";
      const list = h("div", { class: "diag-topics" });
      for (const [key, label] of TOPICS) {
        const items = findings[key];
        const worst = items.length ? items[0].level : "none";
        const topic = h("div", { class: "diag-topic", "data-level": worst },
          h("div", { class: "diag-topic-head" }, h("span", { class: "diag-dot", "aria-hidden": "true" }), h("span", { class: "diag-topic-name", text: label })));
        if (!items.length) topic.append(h("p", { class: "note", text: notCheckedReason(key) }));
        for (const f of items) {
          const actions = f.actions.filter((a) => a && (!a.need || has(a.need)));
          topic.append(h("div", { class: "diag-finding", "data-level": f.level },
            h("div", { class: "diag-finding-title" }, h("span", { class: "tag " + ({ ok: "ok", info: "", warn: "warn", bad: "bad" }[f.level]) }, { ok: "OK", info: "Info", warn: "Check", bad: "Problem" }[f.level]), h("span", { text: f.title })),
            f.detail ? h("p", { class: "hint", text: f.detail }) : null,
            actions.length ? h("div", { class: "btn-row" }, actions.map((a) => h("button", { class: "btn small", type: "button", onclick: a.run }, a.label))) : null));
        }
        list.append(topic);
      }
      assistant.body.append(list);
    }
    function notCheckedReason(key) {
      if (key === "dropouts" || key === "latency") return has("audio.diagnostics") ? "Checked while spatial audio or the test sound runs." : "This engine does not report it.";
      if (key === "bluetooth") return "Waiting for the headphones' status.";
      return "Waiting for the engine.";
    }

    function streamRow(label, sdev) {
      if (!sdev) return [label, null];
      return [label, h("span", null, h("b", { text: sdev.name || "–" }), h("br"), h("span", { class: "note", text: [sdev.describe, sdev.channelMask ? "mask " + sdev.channelMask : null, sdev.sampleFormat].filter(Boolean).join(" · ") }))];
    }
    function renderSession() {
      const ses = ctx.diag && ctx.diag.session;
      sessionCard.body.innerHTML = "";
      if (!ses) { sessionCard.body.append(h("p", { class: "waiting", text: has("audio.diagnostics") ? "No session: spatial audio and the test sound are off." : "Not available from this engine." })); return; }
      const b = ses.buffering || {};
      sessionCard.body.append(kvList([
        streamRow("Source", ses.source),
        streamRow("Output", ses.output),
        ["Rates", int(ses.sourceRate) + " Hz in, " + int(ses.outputRate) + " Hz out"],
        ["Channels", ses.sourceChannels != null ? ses.sourceChannels + (Array.isArray(ses.layout) ? " (" + ses.layout.join(" ") + ")" : "") : null],
        ["Output map", Array.isArray(ses.outputMap) ? ses.outputMap.join(", ") : ses.outputMap != null ? String(ses.outputMap) : null],
        ["Renderer", ses.renderer != null ? String(ses.renderer) : null],
        ["Capture", ses.captureMode != null ? String(ses.captureMode) + (ses.demo ? " (test sound)" : "") : null],
        ["Running for", duration(ses.uptimeS)],
        ["Buffering", (b.mode || "–") + (b.adaptive ? ", adaptive" : "") + " · queue " + fmt(b.queueMs, 0) + " ms, up to " + fmt(b.maxQueueMs, 0) + " ms · output buffer " + fmt(b.outputMs, 0) + " ms"],
        ["Queue target", fmt(b.targetMs) + " ms (base " + fmt(b.baseTargetMs) + ", max " + fmt(b.maxTargetMs) + ") · " + int(b.shrinks) + " shrinks"],
        ["Clock correction", fmt(b.clockCorrectionPpm, 0, "ppm")],
      ]));
    }

    function renderLatency() {
      const L = ctx.diag && ctx.diag.session && ctx.diag.session.latency;
      latencyCard.body.innerHTML = "";
      if (!L) { latencyCard.body.append(h("p", { class: "waiting", text: has("audio.diagnostics") ? "Shown while a session runs." : "Not available from this engine." })); return; }
      // Older engines send engineMs (and a resampler line) instead of totalMs and the
      // processing and renderer parts; show whichever came.
      const rows = [[L.totalMs ? "Total" : "Engine total", L.totalMs ? "totalMs" : "engineMs"], ["Captured packet", "capturePacketMs"], ["Queue", "queueMs"], ["Headphones' Windows buffer", "outputBufferMs"],
        ["Processing chain", "processingMs"], ["Renderer", "renderMs"], ["Resampler", L.totalMs ? null : "resamplerMs"], ["Bluetooth", "bluetoothMs"]];
      latencyCard.body.append(table(["Part", "Value", "Kind"], rows.filter(([, k]) => k && L[k]).map(([label, k]) => [label, L[k].value == null ? "not reported" : fmt(L[k].value, 1, "ms"), tag(L[k].kind)])));
      if (L.note) latencyCard.body.append(h("p", { class: "note", text: L.note }));
    }

    function renderTiming() {
      const T = ctx.diag && ctx.diag.session && ctx.diag.session.timing;
      timingCard.body.innerHTML = "";
      if (!T) { timingCard.body.append(h("p", { class: "waiting", text: has("audio.diagnostics") ? "Shown while a session runs." : "Not available from this engine." })); return; }
      const rows = [["Packet processing", "packetProcess"], ["Output work", "outputWork"], ["Output wake interval", "outputWake"]].map(([label, k]) => {
        const s = T[k] && T[k][timingWindow];
        return s ? [label, us(s.p50Us), us(s.p95Us), us(s.p99Us), us(s.maxUs), int(s.count)] : [label, "–", "–", "–", "–", "–"];
      });
      timingCard.body.append(table(["Measured", "p50", "p95", "p99", "max", "count"], rows));
      const cpu = T.dspCpuPercent || {};
      timingCard.body.append(h("div", { class: "tiles diag-cpu" },
        h("div", { class: "tile" }, h("span", { class: "k" }, "Renderer CPU, last 5 s", tag("measured")), h("span", { class: "v", text: fmt(cpu.last5s, 1, "%") })),
        h("div", { class: "tile" }, h("span", { class: "k" }, "Renderer CPU, since start", tag("measured")), h("span", { class: "v", text: fmt(cpu.sinceStart, 1, "%") }))));
      timingCard.body.append(h("p", { class: "note", text: "CPU as a share of one core. " + (T.note || "") }));
    }

    function renderQueue() {
      const ses = ctx.diag && ctx.diag.session;
      queueCard.body.innerHTML = "";
      if (!ses) { queueCard.body.append(h("p", { class: "waiting", text: has("audio.diagnostics") ? "Shown while a session runs." : "Not available from this engine." })); return; }
      const q = ses.queue || {}, c = ses.counters || {}, lv = ses.levels || {};
      const occ = (o) => (o ? fmt(o.minMs) + " / " + fmt(o.avgMs) + " / " + fmt(o.maxMs) + " ms" : "–");
      queueCard.body.append(kvList([
        ["Queue now", fmt(q.nowMs, 1, "ms"), tag("measured")],
        ["Last 5 s (min / avg / max)", occ(q.last5s)],
        ["Since start", occ(q.sinceStart)],
        ["Peak in / out, 5 s", fmt(lv.peakInDb5s, 1, "dB") + " / " + fmt(lv.peakOutDb5s, 1, "dB")],
      ]));
      const tile = (label, v, warn) => h("div", { class: "tile" + (warn ? " warn" : "") }, h("span", { class: "k", text: label }), h("span", { class: "v", text: int(v) }));
      queueCard.body.append(h("div", { class: "tiles diag-counters" },
        tile("Underruns", c.underruns, c.underruns > 0), tile("Overruns", c.overruns, c.overruns > 0), tile("Dropped frames", c.droppedFrames, c.droppedFrames > 0),
        tile("Skipped frames", c.skippedFrames), tile("Discontinuities", c.discontinuities), tile("Silent packets", c.silentPackets),
        tile("Clipped samples", c.clippedSamples, c.clippedSamples > 0), tile("Clip events", c.clipEvents)));
      queueCard.body.append(h("p", { class: "note", text: "Counters since the session started, measured by the engine. " + int(c.captureFrames) + " frames captured in " + int(c.capturePackets) + " packets, " + int(c.outputFrames) + " frames played." }));
    }

    function renderDevices() {
      const D = ctx.diag && ctx.diag.devices;
      devicesCard.body.innerHTML = "";
      if (!D) { devicesCard.body.append(h("p", { class: "waiting", text: has("audio.diagnostics") ? "Waiting for the engine's report." : "Not available from this engine." })); return; }
      const dev = (d) => (d ? h("span", null, d.name || "Unnamed", " ", h("span", { class: "tag " + (d.state === "active" ? "ok" : "warn"), text: d.state || "unknown" }), h("br"), h("span", { class: "note", text: "id " + shortId(d.id) })) : "Not chosen");
      devicesCard.body.append(kvList([
        ["Headphones", dev(D.output)],
        ["Capture device", dev(D.source)],
        ["Windows default output", D.windowsDefaultId ? (D.source && D.windowsDefaultId === D.source.id ? "The capture device" : D.output && D.windowsDefaultId === D.output.id ? "The headphones" : "Another device (" + shortId(D.windowsDefaultId) + ")") : "Not reported"],
        ["Device notifications", D.notifications ? "Registered" : "Not registered (timed retries still work)"],
      ]));
    }

    function renderTracking() {
      const t = ctx.tracking;
      trackingCard.body.innerHTML = "";
      if (!t) { trackingCard.body.append(h("p", { class: "waiting", text: has("tracking.diagnostics") ? "Waiting for the tracker's report." : "This engine does not report tracking statistics." })); return; }
      const m = t.measured || {}, e = t.estimated || {};
      trackingCard.body.append(kvList([
        ["State", t.state + (t.device ? " · " + t.device : "")],
        ["Update rate", m.rateHz == null ? "–" : fmt(m.rateHz, 1, "Hz"), tag("measured")],
        ["Jitter", m.jitterMs == null ? "–" : fmt(m.jitterMs, 2, "ms"), tag("measured")],
        ["Sample age", m.sampleAgeMs == null ? "–" : fmt(m.sampleAgeMs, 0, "ms"), tag("measured")],
        ["Accepted / duplicates", int(m.accepted) + " / " + int(m.duplicates)],
        ["Rejected", "invalid " + int(m.invalid) + ", non-finite " + int(m.nonFinite) + ", out of range " + int(m.outOfRange) + ", jumps " + int(m.jumps)],
        ["Discontinuities / stalls / reconnects", int(m.discontinuities) + " / " + int(m.stalls) + " / " + int(m.reconnects)],
        ["Missed samples", int(e.missedSamples), tag("estimated")],
        ["Tracking delay", e.trackingDelayMs == null ? "–" : fmt(e.trackingDelayMs, 0, "ms"), tag("estimated")],
      ]));
      if (e.basis) trackingCard.body.append(h("p", { class: "note", text: "Delay estimate: " + e.basis + "." }));
      trackingCard.body.append(h("button", { class: "link-btn", type: "button", onclick: () => api.navigate("tracking") }, "Open head tracking"));
    }

    function renderHistory() {
      const d = ctx.diag;
      historyCard.body.innerHTML = "";
      if (!d) { historyCard.body.append(h("p", { class: "waiting", text: has("audio.diagnostics") ? "Waiting for the engine's report." : "Not available from this engine." })); return; }
      const limit = (arr) => (showAll ? arr : arr.slice(0, 8));
      const errors = (d.errors || []).slice().reverse();
      const rec = (d.recovery && d.recovery.history || []).slice().reverse();
      const evs = (d.deviceEvents || []).slice().reverse();
      const section = (title, arr, build) => [h("h3", { class: "diag-h3", text: title + " (" + arr.length + ")" }), arr.length ? build(limit(arr)) : h("p", { class: "note", text: "None recorded since the engine started." })];
      historyCard.body.append(
        ...section("Errors", errors, (a) => table(["Time", "Reason", "Side", "Message", "Code"], a.map((x) => [when(x.atUnixMs), x.reason, x.side, x.message, x.hresult]), [3])),
        ...section("Recovery", rec, (a) => table(["Started", "Reason", "Outcome", "Attempts", "Time to recover"], a.map((x) => [when(x.startedUnixMs), x.reason, x.outcome, int(x.attempts), num(x.timeToRecoverMs) ? fmt(x.timeToRecoverMs / 1000, 1, "s") : "–"]))),
        ...section("Device changes", evs, (a) => table(["Time", "Change", "Device", "Detail"], a.map((x) => [when(x.atUnixMs), x.kind, shortId(x.id), [x.state, x.flow, x.role].filter(Boolean).join(", ") || "–"]))));
      const total = errors.length + rec.length + evs.length;
      if (errors.length > 8 || rec.length > 8 || evs.length > 8) {
        historyCard.body.append(h("button", { class: "link-btn", type: "button", onclick: () => { showAll = !showAll; renderHistory(); } }, showAll ? "Show fewer" : "Show all " + total));
      }
      historyCard.body.append(h("p", { class: "note", text: "The engine keeps the last 32 of each." }));
    }

    function renderAll() {
      renderEngine(); renderAssistant(); renderSession(); renderLatency(); renderTiming(); renderQueue(); renderDevices(); renderTracking(); renderHistory();
      updated.textContent = ctx.diag && ctx.diag.atUnixMs ? "Engine report from " + when(ctx.diag.atUnixMs) + " (" + ago(ctx.diag.atUnixMs) + ")." : "";
    }
    // Events can come fast (status at 30 Hz); redraw at most a few times a second.
    let pending = 0;
    const soon = () => { if (!pending) pending = setTimeout(() => { pending = 0; if (alive) renderAll(); }, 250); };

    // ------------------------------------------------------------ report
    function openReport() {
      let keepNames = true;
      let text = buildReport(ctx, keepNames);
      const pre = h("pre", { class: "diag-report", tabindex: "0", "aria-label": "Report contents" });
      pre.textContent = text;
      const names = h("input", { type: "checkbox", checked: true });
      names.checked = true;
      const result = h("p", { class: "note", role: "status" });
      const btnCopy = h("button", { class: "btn", type: "button" }, "Copy");
      const btnSave = h("button", { class: "btn primary", type: "button" }, api.preview ? "Download" : "Save to Documents");
      const btnClose = h("button", { class: "btn ghost", type: "button" }, "Close");
      const btnFolder = h("button", { class: "btn small", type: "button", hidden: true }, "Open folder");
      const sizeNote = h("span", { class: "note" });
      const refresh = () => { text = buildReport(ctx, keepNames); pre.textContent = text; sizeNote.textContent = Math.round(text.length / 1024) + " KB"; };
      refresh();
      names.addEventListener("change", () => { keepNames = names.checked; refresh(); });
      const modal = h("div", { class: "modal diag-modal", role: "dialog", "aria-modal": "true", "aria-label": "Diagnostic report" },
        h("h3", { text: "Diagnostic report" }),
        h("p", { class: "hint", text: "Check what it contains before you share it. Device ids are replaced by short hashes, user folder names are removed and profile names are left out. Nothing is sent anywhere: you copy or save it yourself." }),
        h("label", { class: "diag-check" }, names, h("span", { text: "Include device names (for example \u201cVirtual Audio Driver\u201d)" })),
        pre,
        h("div", { class: "diag-modal-foot" }, sizeNote, result, btnFolder),
        h("div", { class: "modal-actions" }, btnClose, btnCopy, btnSave));
      const back = h("div", { class: "modal-backdrop" }, modal);
      const previous = document.activeElement;
      const close = () => { back.remove(); document.removeEventListener("keydown", onKey, true); if (previous && previous.focus) previous.focus({ preventScroll: true }); };
      const onKey = (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); } };
      document.addEventListener("keydown", onKey, true);
      back.addEventListener("click", (e) => { if (e.target === back) close(); });
      btnClose.onclick = close;
      btnCopy.onclick = async () => {
        const ok = await copyText(text);
        result.textContent = ok ? "Copied to the clipboard." : "Copying failed; select the text above and press Ctrl+C.";
      };
      btnSave.onclick = async () => {
        if (api.preview) {
          // The browser preview downloads it; the app saves it with the shell instead.
          const a = h("a", { href: URL.createObjectURL(new Blob([text], { type: "application/json" })), download: "soundstage-report.json" });
          document.body.append(a); a.click(); a.remove();
          setTimeout(() => URL.revokeObjectURL(a.href), 2000);
          result.textContent = "Downloaded by the browser.";
          return;
        }
        btnSave.disabled = true;
        try {
          const path = await api.saveReport(text);
          result.textContent = "Saved as " + path;
          btnFolder.hidden = false;
        } catch (e) {
          result.textContent = "Not saved: " + errText(e);
        } finally { btnSave.disabled = false; }
      };
      btnFolder.onclick = () => api.openUserFolder().catch((e) => { result.textContent = "Could not open the folder: " + errText(e); });
      document.body.append(back);
      btnCopy.focus();
    }

    // ------------------------------------------------------------ wiring
    function ask(userAsked) {
      if (has("audio.diagnostics")) {
        api.request("audio.diagnostics").then((d) => { if (alive && d) { ctx.diag = d; renderAll(); } })
          .catch((e) => { if (userAsked) api.toast("Diagnostics: " + errText(e), "error"); });
      }
      if (has("tracking.diagnostics")) api.request("tracking.snapshot").then((t) => { if (alive && t) { ctx.tracking = t; soon(); } }).catch(() => {});
    }
    api.on("state", (s) => { ctx.state = s; soon(); });
    api.on("status", (s) => {
      ctx.status = s;
      const now = Date.now();
      if (s.running) {
        underrunLog.push([now, s.underruns]);
        while (underrunLog.length && now - underrunLog[0][0] > 10000) underrunLog.shift();
        ctx.underrunsRecent = underrunLog.length > 1 ? Math.max(0, s.underruns - underrunLog[0][1]) : 0;
      } else { underrunLog.length = 0; ctx.underrunsRecent = 0; }
    });
    api.on("diagnostics", (d) => { ctx.diag = d; soon(); });
    api.on("tracking", (t) => { ctx.tracking = t; soon(); });
    api.on("headphones", (d) => { ctx.hp = d; soon(); });
    api.on("health", (d) => { ctx.health = d; soon(); });
    api.on("engineInfo", (d) => { ctx.info = d; ask(false); soon(); });
    api.on("profiles", (d) => { ctx.profiles = d; });
    api.on("down", (e) => { ctx.conn = e && e.final ? "stopped" : "restarting"; soon(); });
    api.on("state", () => { if (ctx.conn !== "ok") { ctx.conn = "ok"; } });
    // The status-based checks (silence, dropouts in the last 10 s) refresh every 2 s.
    const tick = setInterval(() => { if (!document.hidden) renderAssistant(); }, 2000);

    renderAll();
    ask(false);
    if (has("profiles") && !ctx.profiles) api.request("profile.list").then((p) => { ctx.profiles = p; }).catch(() => {});

    return () => { alive = false; clearInterval(tick); clearTimeout(pending); };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Diagnostics",
    subtitle: "What the engine measures about itself, and help when something is wrong.",
    search: [
      { label: "Troubleshooting", keywords: ["no audio", "no sound", "dropouts", "crackling", "latency", "tracking", "bluetooth", "channels", "help", "problem"], anchor: "diag-troubleshoot" },
      { label: "Export diagnostic report", keywords: ["report", "export", "copy", "support", "bug"], anchor: "diag-report" },
      { label: "Engine version and capabilities", keywords: ["engine", "version", "protocol", "health", "uptime", "retry"], anchor: "diag-engine" },
      { label: "Latency breakdown", keywords: ["delay", "latency", "buffer", "bluetooth"], anchor: "diag-latency" },
      { label: "Callback timing and CPU", keywords: ["timing", "percentile", "cpu", "p99"], anchor: "diag-timing" },
      { label: "Underruns and counters", keywords: ["underrun", "overrun", "dropped", "clipping", "queue"], anchor: "diag-counters" },
      { label: "Audio formats and session", keywords: ["sample rate", "channels", "format", "renderer"], anchor: "diag-session" },
      { label: "Error and recovery history", keywords: ["errors", "recovery", "device events", "history"], anchor: "diag-history" },
    ],
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
    // For tests: the pure parts.
    _test: { troubleshoot, buildReport, hashId },
  };
})();
