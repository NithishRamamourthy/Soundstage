// Dashboard: everything at a glance, from the engine's own events. The spatial audio
// switch, the engine's state, the headphones and their battery (`headphones`), the
// devices in use and their formats (`state`, and `diagnostics` while a session runs), the
// ear profile, head tracking (`tracking`, or `status` on an engine without it), the active
// profile (`profiles`), live input/output levels (`status`) and a small speaker view.
// Nothing here is made up: a value the engine has not reported shows as not available.
"use strict";

(() => {
  const NAME = "dashboard";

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
  const set = (el, value) => { value = value == null ? "" : String(value); if (el.textContent !== value) el.textContent = value; };
  const toMeter = (db) => Math.min(1, Math.max(0, (db + 60) / 60));
  // What the delay figure is made of, for its tooltip (`status.latency`; an engine
  // without the breakdown sends only the total).
  const delayTip = (s) => {
    const L = s && s.running ? s.latency : null;
    const ms = (v) => (v >= 10 ? Math.round(v) : Math.round(v * 10) / 10) + " ms";
    const tail = " Bluetooth delay is not included: Windows does not report it.";
    if (!L || !(L.totalMs > 0)) return "Everything Soundstage adds between the app's audio and your headphones." + tail;
    return "Captured packet " + ms(L.captureMs) + " + queue " + ms(L.queueMs) + " + Windows buffer " + ms(L.outputBufferMs) +
      " + processing " + ms(L.processingMs) + " + renderer " + ms(L.renderMs) + " = " + ms(L.totalMs) + "." + tail;
  };
  const errText = (e) => (e && e.message) || String(e);
  const ENGINE_STATE = {
    Idle: ["Idle", ""], Starting: ["Starting", "warn"], Running: ["Running", "ok"], Recovering: ["Reconnecting", "warn"], Faulted: ["Stopped by a fault", "bad"],
  };
  const TRACKING_STATE = {
    Off: "Off", Unavailable: "Not available on this system", Searching: "Looking for the sensor", Connecting: "Connecting",
    Streaming: "Streaming", Stalled: "No data for a moment", Disconnected: "Sensor lost, retrying",
  };

  function card(title, i, ...body) {
    return h("div", { class: "card dash-card", style: "--i:" + i }, h("div", { class: "card-head" }, h("h2", { text: title })), ...body);
  }
  function line(label) {
    const v = h("dd");
    return { dt: h("dt", { text: label }), dd: v, v };
  }

  function mount(el, api) {
    let alive = true;
    let state = api.state();
    let hp = api.last("headphones");
    let diag = api.last("diagnostics");
    let tracking = api.last("tracking");
    let profiles = api.last("profiles");
    let status = null;
    let stage = null;

    // ---------------------------------------------------------------- hero
    const power = h("button", { class: "power dash-power", "aria-pressed": "false", "aria-label": "Spatial audio", "data-search": "dash-power" },
      h("span", { class: "power-ring" }), h("span", { class: "power-ring r2" }),
      h("span", { class: "power-core" }));
    power.querySelector(".power-core").innerHTML = '<svg viewBox="0 0 24 24"><path d="M12 3.5v8"/><path d="M6.6 6.8a7.5 7.5 0 1 0 10.8 0"/></svg>';
    const heroTitle = h("div", { class: "hero-title" });
    const heroSub = h("div", { class: "hero-sub" });
    const engineTag = h("span", { class: "tag" });
    const engineKind = h("span", { class: "tag" });
    const errorLine = h("div", { class: "dash-error", role: "alert", hidden: true });
    const btnTest = h("button", { class: "btn small", type: "button" }, "Play test sound");
    const btnRecentre = h("button", { class: "btn small", type: "button" }, "Recentre");
    const canvas = h("canvas", { class: "dash-stage", "aria-label": "Your head and the virtual speakers around it" });
    const stageBadge = h("div", { class: "stage-badge" }, "Idle");
    const layoutLine = h("div", { class: "dash-layout hint" });

    power.addEventListener("click", () => {
      if (!state) return;
      power.disabled = true;
      api.request("setSpatial", { on: !state.isOn })
        .then((r) => { if (r && r.error) api.toast(r.error, "error"); })
        .catch((e) => api.toast("Spatial audio: " + errText(e), "error"))
        .finally(() => { power.disabled = false; });
    });
    btnTest.addEventListener("click", () => api.request("testSound").then((r) => { if (r && r.error) api.toast(r.error, "error"); }).catch((e) => api.toast(errText(e), "error")));
    btnRecentre.addEventListener("click", () => api.request("recenter").catch((e) => api.toast(errText(e), "error")));

    const hero = h("div", { class: "card dash-hero", style: "--i:0" },
      h("div", { class: "dash-hero-left" },
        power,
        h("div", null, heroTitle, heroSub, h("div", { class: "dash-tags" }, engineTag, engineKind), errorLine),
        h("div", { class: "btn-row" }, btnTest, btnRecentre)),
      h("div", { class: "dash-stage-wrap" }, canvas, stageBadge, layoutLine));

    // ---------------------------------------------------------- headphones
    const hpName = h("div", { class: "dash-big" });
    const hpBattery = h("div", { class: "dash-battery" }, h("i"));
    const hpBatteryText = h("span", { class: "dash-battery-text" });
    const hpLines = h("dl", { class: "kv" });
    const hpCodec = line("Codec"), hpFw = line("Firmware"), hpNoise = line("Noise control");
    hpLines.append(hpCodec.dt, hpCodec.dd, hpFw.dt, hpFw.dd, hpNoise.dt, hpNoise.dd);
    const hpStatus = h("p", { class: "hint" });
    const hpCard = card("Headphones", 1, h("div", { class: "dash-hp-top" }, hpName, h("div", { class: "dash-battery-wrap" }, hpBattery, hpBatteryText)), hpStatus, hpLines);
    hpCard.setAttribute("data-search", "dash-headphones");

    // --------------------------------------------------------------- route
    const route = h("dl", { class: "kv" });
    const rIn = line("Input"), rInFmt = line("Input format"), rOut = line("Output"), rOutFmt = line("Output format"), rRenderer = line("Renderer");
    route.append(rIn.dt, rIn.dd, rInFmt.dt, rInFmt.dd, rOut.dt, rOut.dd, rOutFmt.dt, rOutFmt.dd, rRenderer.dt, rRenderer.dd);
    const routeNote = h("p", { class: "note" });
    const routeCard = card("Audio route", 2, route, routeNote);
    routeCard.setAttribute("data-search", "dash-route");

    // ------------------------------------------------------ ear, tracking, profile
    const earName = h("div", { class: "dash-big" });
    const earSub = h("p", { class: "hint" });
    const earCard = card("Ear profile", 3, earName, earSub);
    const trState = h("div", { class: "dash-big" });
    const trSub = h("p", { class: "hint" });
    const trCard = card("Head tracking", 4, trState, trSub);
    const profName = h("div", { class: "dash-big" });
    const profSub = h("p", { class: "hint" });
    const profCard = card("Profile", 5, profName, profSub);
    for (const [c, target] of [[earCard, "hrtf"], [trCard, "tracking"], [profCard, "profiles"]]) {
      const open = h("button", { class: "link-btn", type: "button", onclick: () => api.navigate(target) }, "Open");
      c.querySelector(".card-head").append(open);
      c.dataset.target = target;
    }

    // ------------------------------------------------------------- activity
    const meterRow = (label) => {
      const fill = h("div", { class: "meter-fill" });
      const peak = h("div", { class: "meter-peak" });
      const db = h("span", { class: "dash-db" });
      return { row: h("div", { class: "meter-row" }, h("span", { class: "meter-label", text: label }), h("div", { class: "meter" }, fill, peak), db), fill, peak, db, lvl: 0, pk: 0, hold: 0 };
    };
    const mIn = meterRow("In"), mOut = meterRow("Out");
    const tDelay = h("span", { class: "v" }), tDrop = h("span", { class: "v" }), tRate = h("span", { class: "v" });
    const tiles = h("div", { class: "tiles" },
      h("div", { class: "tile" }, h("span", { class: "k" }, "Engine delay", h("span", { class: "tag estimated", "data-tip": "Everything Soundstage adds: captured packet, queue and Windows buffer (measured) plus processing and renderer (computed from your settings); Bluetooth is not included" }, "Estimated")), tDelay),
      h("div", { class: "tile" }, h("span", { class: "k" }, "Dropouts", h("span", { class: "tag measured" }, "Measured")), tDrop),
      h("div", { class: "tile" }, h("span", { class: "k" }, "Tracker updates", h("span", { class: "tag measured" }, "Measured")), tRate));
    const liveDot = h("span", { class: "live" }, "Idle");
    const actCard = h("div", { class: "card dash-activity", style: "--i:6", "data-search": "dash-activity" },
      h("div", { class: "card-head" }, h("h2", { text: "Live audio" }), liveDot), mIn.row, mOut.row, tiles);

    // The Windows output notice (output-notice.js): Windows moved away from the capture device.
    const outputNotice = window.OutputNotice ? window.OutputNotice.banner(api) : null;
    el.append(...(outputNotice ? [outputNotice.el] : []), hero, h("div", { class: "dash-grid" }, hpCard, routeCard, earCard, trCard, profCard), actCard);

    // ------------------------------------------------------------- render
    function renderState() {
      const s = state;
      if (!s) {
        set(heroTitle, "Waiting for the audio engine");
        set(heroSub, "Soundstage is starting its audio engine.");
        power.disabled = true;
        return;
      }
      power.disabled = false;
      power.setAttribute("aria-pressed", String(!!s.isOn));
      power.classList.toggle("starting", s.isOn && !s.isRunning);
      set(heroTitle, s.testing ? "Playing the test sound" : s.isOn ? (s.isRunning ? "Spatial audio is on" : "Starting spatial audio…") : "Spatial audio is off");
      set(heroSub, s.statusText || "");
      const es = ENGINE_STATE[s.engineState];
      engineTag.hidden = !es;
      if (es) { set(engineTag, "Engine: " + es[0]); engineTag.className = "tag " + es[1]; }
      set(engineKind, s.engine === "classic" ? "Classic engine (C#)" : "Rust engine");
      errorLine.hidden = !s.error;
      set(errorLine, s.error || "");
      btnTest.disabled = !s.outputId;
      set(btnTest, s.testing ? "Stop test sound" : "Play test sound");
      btnTest.classList.toggle("on", !!s.testing);
      btnRecentre.disabled = !s.isRunning || !!window.HpAccess.noTracker(hp, tracking, status);
      stageBadge.classList.toggle("live", !!s.isRunning);
      set(stageBadge, s.isRunning ? (s.testing ? "Test sound" : "Live") : "Idle");
      liveDot.classList.toggle("on", !!s.isRunning);
      set(liveDot, s.isRunning ? "Live" : "Idle");
      if (stage) stage.setLayout(s.layout || null);
      set(layoutLine, s.layout && s.layout.names ? s.layout.names.filter((n) => n !== "LFE").length + (s.layout.names.includes("LFE") ? ".1" : ".0") + " speakers from the capture device" : "No speaker layout yet: choose a capture device.");

      // Ear profile.
      const st = s.settings || {};
      const ears = Array.isArray(s.earProfiles) ? s.earProfiles : [];
      const ear = ears.find((p) => p.id === st.earProfile);
      if (st.measuredModel === false) { set(earName, "Simple head model"); set(earSub, "Measured ear responses are off (Spatial audio > Sound)."); }
      else { set(earName, ear ? ear.name : st.earProfile || "Not reported"); set(earSub, ear && (ear.dataset || ear.source) ? ear.dataset || ear.source : ""); }

      renderRoute();
      renderTracking();
    }

    function findDevice(id) { return state && Array.isArray(state.devices) ? state.devices.find((d) => d.id === id) : null; }
    function devFormat(d) { return d ? (d.sampleRate ? d.sampleRate / 1000 + " kHz" : "") + (d.channels ? " · " + d.channels + " ch" : "") : ""; }
    function renderRoute() {
      const s = state;
      const src = s && findDevice(s.sourceId), out = s && findDevice(s.outputId);
      const session = diag && diag.session;
      set(rIn.v, src ? src.name : "Not chosen");
      set(rOut.v, out ? out.name : "Not chosen");
      // While a session runs the engine reports the exact stream formats; otherwise the
      // device list's rate and channel count (what Windows reports for the device).
      if (session && s && s.isRunning) {
        set(rInFmt.v, session.source ? session.source.describe : session.demo ? "Test sound (no capture)" : "Not reported");
        set(rOutFmt.v, session.output ? session.output.describe : "Not reported");
        set(rRenderer.v, session.renderer ? String(session.renderer) : "Not reported");
        set(routeNote, "Formats as the running session opened them.");
      } else {
        set(rInFmt.v, devFormat(src) || "Not available");
        set(rOutFmt.v, devFormat(out) || "Not available");
        set(rRenderer.v, s ? (s.settings && s.settings.measuredModel === false ? "Simple head model" : "Measured ear responses") : "Not available");
        set(routeNote, s && s.isRunning ? "Waiting for the engine's session report." : "Device formats as Windows reports them; exact stream formats show while spatial audio runs.");
      }
    }

    function renderTracking() {
      const st = state && state.settings;
      if (st && st.tracking === false) { set(trState, "Off"); set(trSub, "Head tracking is turned off."); return; }
      const untracked = window.HpAccess.noTracker(hp, tracking, status);
      if (untracked) { set(trState, "Not available"); set(trSub, window.HpAccess.trackingNote(untracked)); return; }
      if (tracking && tracking.state) {
        set(trState, TRACKING_STATE[tracking.state] || tracking.state);
        const m = tracking.measured || {};
        const bits = [];
        if (tracking.device) bits.push(tracking.device);
        if (m.rateHz != null) bits.push(Math.round(m.rateHz) + " updates/s");
        set(trSub, bits.join(" · ") || (state && state.isRunning ? "" : "Runs while spatial audio or the test sound is on."));
        return;
      }
      if (status && status.running) {
        set(trState, status.trackerRate >= 1 ? "Receiving" : "No data");
        set(trSub, status.trackerRate >= 1 ? Math.round(status.trackerRate) + " updates/s" : state && state.trackerMissing ? "No head-tracking data is arriving." : "");
      } else {
        set(trState, "Idle");
        set(trSub, "Runs while spatial audio or the test sound is on.");
      }
    }

    function renderHp() {
      const d = hp;
      if (!d) { set(hpName, "Waiting for the engine"); set(hpStatus, ""); hpLines.hidden = true; hpBattery.parentElement.hidden = true; return; }
      if (!d.connected) {
        const A = window.HpAccess, audioOnly = A.audioOnlyName(d);
        set(hpName, audioOnly || (d.connecting ? "Connecting…" : "Not connected"));
        set(hpStatus, audioOnly ? "Connected for sound. " + A.WORKS + " " + A.NEEDS_SONY : d.status || "");
        hpLines.hidden = true;
        hpBattery.parentElement.hidden = true;
        return;
      }
      set(hpName, d.model || "Sony headphones");
      set(hpStatus, "");
      hpLines.hidden = false;
      const hasBattery = typeof d.battery === "number" && d.battery >= 0;
      hpBattery.parentElement.hidden = !hasBattery;
      if (hasBattery) {
        hpBattery.firstChild.style.transform = "scaleX(" + Math.min(1, d.battery / 100) + ")";
        hpBattery.classList.toggle("low", d.battery <= 25 && d.battery > 10);
        hpBattery.classList.toggle("critical", d.battery <= 10);
        set(hpBatteryText, d.battery + "%" + (d.charging ? " · charging" : ""));
      }
      set(hpCodec.v, d.codec || "Not reported");
      set(hpFw.v, d.firmware || "Not reported");
      const n = d.noise;
      set(hpNoise.v, n && n.supported ? ({ nc: "Noise cancelling", ambient: "Ambient sound", off: "Off" }[n.mode] || n.mode) : "Not supported");
    }

    function renderProfiles() {
      if (!api.has("profiles")) {
        set(profName, "Not available");
        set(profSub, state && state.engine === "classic" ? "Profiles need the Rust engine." : "This engine does not report profiles.");
        return;
      }
      if (!profiles) { set(profName, "…"); set(profSub, ""); return; }
      set(profName, profiles.active || "None active");
      const n = Array.isArray(profiles.profiles) ? profiles.profiles.length : 0;
      set(profSub, n + " saved profile" + (n === 1 ? "" : "s"));
    }

    // Levels, smoothed on animation frames while the page shows and the window is visible.
    let raf = 0, timer = 0, lastText = 0;
    function frame(now) {
      raf = 0;
      if (!alive) return;
      if (document.hidden) { timer = setTimeout(() => { raf = requestAnimationFrame(frame); }, 300); return; }
      for (const [m, db] of [[mIn, status ? status.inputDb : -120], [mOut, status ? status.outputDb : -120]]) {
        const target = status && status.running ? toMeter(db) : 0;
        m.lvl = Math.max(target, m.lvl - 0.02);
        if (m.lvl >= m.pk) { m.pk = m.lvl; m.hold = now + 900; } else if (now > m.hold) m.pk = Math.max(0, m.pk - 0.008);
        m.fill.style.transform = "scaleX(" + m.lvl + ")";
        m.peak.style.transform = "translateX(" + m.pk * Math.max(0, m.peak.parentElement.clientWidth - 2) + "px)";
        m.peak.style.opacity = m.pk > 0.01 ? 0.7 : 0;
      }
      if (now - lastText > 200) {
        lastText = now;
        const run = status && status.running;
        set(mIn.db, run && status.inputDb > -120 ? Math.round(status.inputDb) + " dB" : "–");
        set(mOut.db, run && status.outputDb > -120 ? Math.round(status.outputDb) + " dB" : "–");
        const delay = run ? (status.latencyMs > 0 ? status.latencyMs : status.bufferMs) : null;
        tDelay.innerHTML = "";
        tDelay.append(delay ? Math.round(delay) + "" : "–", delay ? h("small", { text: "ms" }) : "");
        tDelay.dataset.tip = delayTip(status);
        set(tDrop, run ? String(status.underruns) : "–");
        tRate.innerHTML = "";
        tRate.append(run && status.trackerRate >= 1 ? String(Math.round(status.trackerRate)) : "–", run && status.trackerRate >= 1 ? h("small", { text: "/s" }) : "");
      }
      raf = requestAnimationFrame(frame);
    }

    // ------------------------------------------------------------- wiring
    const offs = [
      api.on("state", (s) => { const wasRunning = state && state.isRunning; state = s; renderState(); if (s.isRunning && !wasRunning) askDiagnostics(); }),
      api.on("headphones", (d) => { hp = d; renderHp(); renderState(); }),
      api.on("diagnostics", (d) => { diag = d; renderRoute(); }),
      api.on("tracking", (d) => { tracking = d; renderTracking(); }),
      api.on("profiles", (d) => { profiles = d; renderProfiles(); }),
      api.on("status", (s) => { status = s; if (stage) stage.setStatus(s); if (!tracking) renderTracking(); }),
      api.on("engineInfo", () => { renderProfiles(); askOnce(); }),
    ];
    function askDiagnostics() {
      if (api.has("audio.diagnostics")) api.request("audio.diagnostics").then((d) => { if (alive && d) { diag = d; renderRoute(); } }).catch(() => {});
    }
    let asked = false;
    function askOnce() {
      if (asked || !alive || !api.capabilities().length) return;
      asked = true;
      if (api.has("profiles")) api.request("profile.list").then((p) => { if (alive) { profiles = p; renderProfiles(); } }).catch(() => {});
      if (api.has("tracking.diagnostics")) api.request("tracking.snapshot").then((t) => { if (alive && t) { tracking = t; renderTracking(); } }).catch(() => {});
      askDiagnostics();
    }

    if (window.Stage && typeof window.Stage.create === "function") {
      try { stage = window.Stage.create(canvas); } catch (e) { stage = null; }
    }
    renderState(); renderHp(); renderProfiles(); renderTracking();
    askOnce();
    raf = requestAnimationFrame(frame);

    return () => {
      alive = false;
      offs.forEach((off) => off());
      if (raf) cancelAnimationFrame(raf);
      clearTimeout(timer);
      if (stage) stage.destroy();
      if (outputNotice) outputNotice.destroy();
    };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Dashboard",
    subtitle: "Spatial audio, your headphones and the engine at a glance.",
    search: [
      { label: "Spatial audio on or off", keywords: ["power", "toggle", "start", "dashboard"], anchor: "dash-power" },
      { label: "Battery", keywords: ["headphones", "charge", "codec", "firmware"], anchor: "dash-headphones" },
      { label: "Audio route", keywords: ["input", "output", "format", "sample rate", "channels"], anchor: "dash-route" },
      { label: "Live audio levels", keywords: ["meter", "level", "delay", "dropouts", "latency"], anchor: "dash-activity" },
    ],
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
  };
})();
