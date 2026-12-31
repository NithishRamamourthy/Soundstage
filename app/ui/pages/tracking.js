// Head tracking: the live head pose and what the tracker measures, and its settings.
//
// Live angles come from `status` (what the renderer received, about 30 times a second);
// the sensor / filtered / predicted orientations, quaternions, rates and counters from
// `tracking` events (about ten a second while the engine runs with tracking on, or one
// tracking.snapshot reply). Settings: Tracking, AutoCenter and PredictionMs with
// setSetting, the TrackingConfig block with tracking.setConfig (docs/head-tracking.md).
"use strict";

(() => {
  const NAME = "tracking";
  const SVGNS = "http://www.w3.org/2000/svg";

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
  function s(tag, attrs) {
    const el = document.createElementNS(SVGNS, tag);
    for (const [k, v] of Object.entries(attrs || {})) el.setAttribute(k, String(v));
    return el;
  }
  const set = (el, value) => { value = value == null ? "" : String(value); if (el.textContent !== value) el.textContent = value; };
  const num = (v) => typeof v === "number" && Number.isFinite(v);
  const fmt = (v, d = 1, unit = "") => (num(v) ? v.toFixed(d) + (unit ? " " + unit : "") : "–");
  const deg = (v) => (num(v) ? (v >= 0 ? "+" : "−") + Math.abs(v).toFixed(1) + "°" : "–");
  const int = (v) => (num(v) ? Math.round(v).toLocaleString("en-US") : "–");
  const errText = (e) => (e && e.message) || String(e);
  const reduceMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const STATES = {
    Off: ["Off", ""], Unavailable: ["Not available here", ""], Searching: ["Looking for the sensor", "warn"], Connecting: ["Connecting", "warn"],
    Streaming: ["Streaming", "ok"], Stalled: ["No data for a moment", "warn"], Disconnected: ["Sensor lost, retrying", "bad"],
  };
  const PRESETS = ["Relaxed", "Default", "Fast"];
  // The engine's names for the keys the game view may hold (engine/src/gameview.rs).
  const GAME_KEYS = [
    ["Letters", [..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].map((k) => [k, k])],
    ["Digits", [..."0123456789"].map((k) => [k, k])],
    ["Number pad", [..."0123456789"].map((k) => ["Num" + k, "Num " + k])],
    ["Arrows", ["Left", "Right", "Up", "Down"].map((k) => [k, k + " arrow"])],
  ];

  /** What the game view is doing, or what it still needs: [tag, kind, sentence]. */
  function gameViewStatus(g, state, status, untracked) {
    if (!g.enabled) return ["Off", "", ""];
    if (g.mode !== "keys" && !g.clientInstalled) return ["Not available", "", "Files the smooth view needs are missing. Install Soundstage again."];
    if (untracked) return ["Not available", "", "These headphones have no motion sensor Soundstage can read."];
    if (!state.settings.tracking) return ["Waiting", "warn", "Turn on Head tracking in Settings below."];
    if (!state.isRunning) return ["Waiting", "warn", "Turn on spatial audio: head tracking runs only while it is on."];
    if (!status || !status.tracked) return ["Waiting", "warn", "Waiting for the headphones' motion sensor."];
    if (g.mode === "keys" && !g.leftKey && !g.rightKey) return ["Waiting", "warn", "Choose the look-left and look-right keys."];
    return ["On", "ok", g.mode === "keys" ? "Keys are pressed only while a full-screen game is in front." : "Games can follow your head. Start the game after switching this on."];
  }

  /** A dial (yaw, full turn) or a half dial (pitch, roll: -90..90). */
  function gauge(label, full) {
    const svg = s("svg", { viewBox: "0 0 120 " + (full ? 120 : 74), class: "trk-gauge-svg", "aria-hidden": "true" });
    const cx = 60, cy = full ? 60 : 64, r = 48;
    if (full) {
      svg.append(s("circle", { cx, cy, r, class: "trk-gauge-track" }));
      for (let a = 0; a < 360; a += 30) {
        const rad = (a - 90) * Math.PI / 180;
        svg.append(s("line", { x1: cx + Math.cos(rad) * (r - 6), y1: cy + Math.sin(rad) * (r - 6), x2: cx + Math.cos(rad) * r, y2: cy + Math.sin(rad) * r, class: "trk-gauge-tick" }));
      }
    } else {
      svg.append(s("path", { d: `M ${cx - r} ${cy} A ${r} ${r} 0 0 1 ${cx + r} ${cy}`, class: "trk-gauge-track" }));
      for (const a of [-90, -45, 0, 45, 90]) {
        const rad = (a - 90) * Math.PI / 180;
        svg.append(s("line", { x1: cx + Math.cos(rad) * (r - 6), y1: cy + Math.sin(rad) * (r - 6), x2: cx + Math.cos(rad) * r, y2: cy + Math.sin(rad) * r, class: "trk-gauge-tick" }));
      }
    }
    const arc = s("path", { class: "trk-gauge-arc" });
    const needle = s("line", { x1: cx, y1: cy, x2: cx, y2: cy - r + 10, class: "trk-gauge-needle" });
    svg.append(arc, needle, s("circle", { cx, cy, r: 3.5, class: "trk-gauge-hub" }));
    const value = h("div", { class: "trk-gauge-value" }, "–");
    const el = h("div", { class: "trk-gauge" + (full ? " full" : "") }, svg, h("div", { class: "trk-gauge-label", text: label }), value);
    let shown = 0;
    return {
      el,
      set(v, active) {
        el.classList.toggle("idle", !active);
        if (!num(v)) { set(value, "–"); return; }
        const a = full ? v : Math.max(-90, Math.min(90, v));
        shown = a;
        needle.setAttribute("transform", `rotate(${a} ${cx} ${cy})`);
        const start = -90 * Math.PI / 180, end = (a - 90) * Math.PI / 180;
        const large = Math.abs(a) > 180 ? 1 : 0, sweep = a >= 0 ? 1 : 0;
        arc.setAttribute("d", Math.abs(a) < 0.5 ? "" : `M ${cx + Math.cos(start) * r} ${cy + Math.sin(start) * r} A ${r} ${r} 0 ${large} ${sweep} ${cx + Math.cos(end) * r} ${cy + Math.sin(end) * r}`);
        set(value, deg(v));
      },
      get value() { return shown; },
    };
  }

  // ------------------------------------------------------------- 3D head view
  // A wireframe head, rotated by yaw (turn, positive to the right), pitch (nod, positive
  // up) and roll (tilt, positive to the right), seen from the front-right and a little above.
  function headModel() {
    const pts = [], lines = [];
    const rx = 0.8, ry = 1, rz = 0.92;
    const lat = 7, lon = 14;
    const idx = (i, j) => i * lon + (j % lon);
    for (let i = 0; i < lat; i++) {
      const th = -Math.PI / 2 + (Math.PI * (i + 0.5)) / lat;
      for (let j = 0; j < lon; j++) {
        const ph = (2 * Math.PI * j) / lon;
        pts.push([rx * Math.cos(th) * Math.sin(ph), ry * Math.sin(th), rz * Math.cos(th) * Math.cos(ph)]);
      }
    }
    for (let i = 0; i < lat; i++) for (let j = 0; j < lon; j++) {
      lines.push([idx(i, j), idx(i, j + 1)]);
      if (i + 1 < lat) lines.push([idx(i, j), idx(i + 1, j)]);
    }
    return { pts, lines };
  }
  const HEAD = headModel();
  const NOSE = [[0, 0.05, 0.92], [0, -0.22, 1.18], [0.12, -0.3, 0.9], [-0.12, -0.3, 0.9]];
  function rotate(p, yaw, pitch, roll) {
    const [y, x, z] = [yaw, pitch, roll].map((d) => (d * Math.PI) / 180);
    let [px, py, pz] = p;
    // roll about the front axis (z), pitch about the side axis (x), yaw about the vertical (y)
    let t = px * Math.cos(z) + py * Math.sin(z); py = -px * Math.sin(z) + py * Math.cos(z); px = t;
    t = py * Math.cos(x) + pz * Math.sin(x); pz = -py * Math.sin(x) + pz * Math.cos(x); py = t;
    t = px * Math.cos(y) + pz * Math.sin(y); pz = -px * Math.sin(y) + pz * Math.cos(y); px = t;
    return [px, py, pz];
  }

  function mount(el, api) {
    let alive = true;
    let state = api.state();
    let tracking = api.last("tracking");
    let status = null;
    const target = { yaw: 0, pitch: 0, roll: 0 };
    const shown = { yaw: 0, pitch: 0, roll: 0 };

    // ------------------------------------------------------------- live view
    const canvas = h("canvas", { class: "trk-canvas", role: "img", "aria-label": "Your head's orientation as the tracker reports it" });
    const ctx = canvas.getContext("2d");
    const stateTag = h("span", { class: "tag" });
    const deviceLine = h("span", { class: "note trk-device" });
    const gYaw = gauge("Yaw", true), gPitch = gauge("Pitch", false), gRoll = gauge("Roll", false);
    const btnRecentre = h("button", { class: "btn small", type: "button", "data-search": "trk-recentre" }, "Recentre");
    const liveSrc = h("p", { class: "note" });
    btnRecentre.onclick = () => api.request("recenter").then(() => api.toast("Front set to where you face.")).catch((e) => api.toast("Recentre: " + errText(e), "error"));
    const unavailable = h("div", { class: "callout", role: "note", hidden: true });
    const untracked = () => window.HpAccess.noTracker(api.last("headphones"), tracking, status);
    const liveCard = h("div", { class: "card trk-live", style: "--i:0", "data-search": "trk-live" },
      h("div", { class: "card-head" }, h("h2", { text: "Live" }), stateTag, deviceLine, btnRecentre),
      unavailable,
      h("div", { class: "trk-live-body" },
        h("div", { class: "trk-canvas-wrap" }, canvas),
        h("div", { class: "trk-gauges" }, gYaw.el, gPitch.el, gRoll.el)),
      liveSrc);

    // --------------------------------------------------------- orientations
    const oriBody = h("tbody");
    const quatBody = h("tbody");
    const oriCard = h("div", { class: "card", style: "--i:1", "data-search": "trk-orientation" },
      h("div", { class: "card-head" }, h("h2", { text: "Raw, filtered and predicted" })),
      h("div", { class: "table-wrap" }, h("table", { class: "data-table" }, h("thead", null, h("tr", null, ["", "Yaw", "Pitch", "Roll"].map((x) => h("th", { text: x })))), oriBody)),
      h("p", { class: "note", text: "Sensor: as the headphones report it, before centring. Filtered: smoothed, relative to front. Predicted: where the audio aims now. Output: what the renderer received." }),
      h("details", { class: "more" }, h("summary", { text: "Quaternions" }),
        h("div", { class: "table-wrap" }, h("table", { class: "data-table" }, h("thead", null, h("tr", null, ["", "w", "x", "y", "z"].map((x) => h("th", { text: x })))), quatBody))));

    // ----------------------------------------------------------------- stats
    const statsBox = h("div");
    const statsCard = h("div", { class: "card", style: "--i:2", "data-search": "trk-stats" },
      h("div", { class: "card-head" }, h("h2", { text: "Measurements" })), statsBox);

    // -------------------------------------------------------------- settings
    const swTracking = h("input", { type: "checkbox", "aria-label": "Head tracking" });
    const swAuto = h("input", { type: "checkbox", "aria-label": "Auto recentre" });
    const prediction = h("input", { type: "range", class: "slider", min: 0, max: 250, step: 5, "aria-label": "Motion prediction" });
    const predictionText = h("div", { class: "value-pill" });
    const modeSeg = h("div", { class: "segmented small trk-modes", role: "radiogroup", "aria-label": "Tracking preset" },
      h("span", { class: "seg-thumb" }),
      ...PRESETS.map((p) => h("button", { type: "button", role: "radio", "data-mode": p }, p)),
      h("button", { type: "button", role: "radio", "data-mode": "Custom", disabled: true, "data-tip": "Chosen by itself when the values match no preset" }, "Custom"));
    const slider = (label, min, max, step, key, unit, hint) => {
      const input = h("input", { type: "range", class: "slider", min, max, step, "aria-label": label });
      const pill = h("div", { class: "value-pill" });
      const row = h("div", { class: "row column" },
        h("div", { class: "row-line" }, h("div", { class: "row-title", text: label }), pill),
        input, hint ? h("div", { class: "row-sub", text: hint }) : null);
      return { input, pill, row, key, unit };
    };
    const sSens = slider("Sensitivity", 0.25, 2, 0.05, "sensitivity", "×", "Scales how far the scene turns for a turn of your head.");
    const sSmooth = slider("Smoothing", 0, 1, 0.05, "smoothing", "", "More smoothing removes jitter at rest; fast turns still pass.");
    const sPred = slider("Prediction strength", 0, 1.5, 0.05, "predictionStrength", "×", "Scales the look-ahead (sample age plus motion prediction).");
    const toggle = (label, key, sub) => {
      const input = h("input", { type: "checkbox", "aria-label": label });
      const row = h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-title", text: label }), sub ? h("div", { class: "row-sub", text: sub }) : null),
        h("label", { class: "switch" }, input, h("span")));
      return { input, row, key };
    };
    const tInvY = toggle("Invert yaw", "invertYaw"), tInvP = toggle("Invert pitch", "invertPitch"), tInvR = toggle("Invert roll", "invertRoll");
    const tPitch = toggle("Follow pitch", "pitchEnabled", "Nodding up and down moves the scene."), tRoll = toggle("Follow roll", "rollEnabled", "Tilting your head sideways moves the scene.");
    const cfgNote = h("div", { class: "callout", hidden: true });
    const btnReset = h("button", { class: "btn small ghost", type: "button" }, "Reset");
    const cfgBox = h("div", { class: "trk-cfg" },
      h("div", { class: "row column", "data-search": "trk-mode" }, h("div", { class: "row-line" }, h("div", { class: "row-title", text: "Preset" })), modeSeg,
        h("div", { class: "row-sub", text: "Relaxed smooths more and predicts less; Fast smooths least." })),
      sSens.row, sSmooth.row, sPred.row,
      h("div", { class: "trk-toggles", "data-search": "trk-axes" }, tPitch.row, tRoll.row, tInvY.row, tInvP.row, tInvR.row));
    const setCard = h("div", { class: "card", style: "--i:3", "data-search": "trk-settings" },
      h("div", { class: "card-head" }, h("h2", { text: "Settings" }), btnReset),
      h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Head tracking" }), h("div", { class: "row-sub", text: "Driven by the headphones' own motion sensor. Needs a supported Sony model." })), h("label", { class: "switch" }, swTracking, h("span"))),
      h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Auto recentre" }), h("div", { class: "row-sub", text: "Front slowly follows where you face." })), h("label", { class: "switch" }, swAuto, h("span"))),
      h("div", { class: "row column", "data-search": "trk-prediction" }, h("div", { class: "row-line" }, h("div", { class: "row-title", text: "Motion prediction" }), predictionText), prediction),
      cfgNote, cfgBox);

    // ------------------------------------------------------------- game view
    const swGame = h("input", { type: "checkbox", "aria-label": "Use head movement in games" });
    const gameTag = h("span", { class: "tag" });
    const gameLine = h("p", { class: "note trk-game-line", role: "status" });
    const gameMode = h("select", { "aria-label": "How the game gets it" },
      h("option", { value: "smooth" }, "Smooth view"), h("option", { value: "keys" }, "Look left / right keys"));
    const sGain = slider("View sensitivity", 0.5, 5, 0.1, "gain", "×", "How far the view turns for a turn of your head.");
    const sAngle = slider("Turn needed", 8, 60, 1, "angle", "°", "How far to turn before the key is held. It is let go as you turn back.");
    const keyRow = (label, key) => {
      const input = h("select", { "aria-label": label }, h("option", { value: "" }, "Not set"),
        GAME_KEYS.map(([group, keys]) => h("optgroup", { label: group }, keys.map(([v, t]) => h("option", { value: v }, t)))));
      return { key, input, row: h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-title", text: label })), h("div", { class: "select-wrap compact" }, input)) };
    };
    const kLeft = keyRow("Look left key", "leftKey"), kRight = keyRow("Look right key", "rightKey");
    const gYawInv = toggle("Swap left and right", "invertYaw", "If the view turns away from where you look."), gPitchInv = toggle("Swap up and down", "invertPitch");
    const smoothBox = h("div", null, sGain.row, gYawInv.row, gPitchInv.row,
      h("p", { class: "note", text: "For 64-bit games with TrackIR or FreeTrack support, such as Assetto Corsa and F1. Turn on TrackIR in the game's settings if it has the option. Do not run opentrack or the TrackIR software at the same time." }));
    const keysBox = h("div", null, sAngle.row, kLeft.row, kRight.row,
      h("p", { class: "note", text: "For games without head tracking, such as Forza. Set the same keys for looking left and right in the game's keyboard settings. Do not use your steering or pedal keys: Soundstage really presses them. Number pad keys act as arrows while Num Lock is off." }),
      h("div", { class: "callout", role: "note", text: "Some online games forbid programs that press keys, and their anti-cheat may object. Check the game's rules first, or use this offline only." }));
    const gameBox = h("div", null, h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-title", text: "How the game gets it" })), h("div", { class: "select-wrap compact" }, gameMode)), smoothBox, keysBox);
    const gameCard = h("div", { class: "card", style: "--i:3", "data-search": "trk-game" },
      h("div", { class: "card-head" }, h("h2", { text: "Game view" }), gameTag),
      h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Use head movement in games" }), h("div", { class: "row-sub", text: "Turn your head to look at the mirrors. Recentre (Ctrl+Alt+R) sets straight ahead." })), h("label", { class: "switch" }, swGame, h("span"))),
      gameLine, gameBox);

    el.append(liveCard, h("div", { class: "trk-grid" }, h("div", { class: "trk-col" }, oriCard, statsCard), h("div", { class: "trk-col" }, gameCard, setCard)));

    // ---------------------------------------------------------------- input
    const paint = (input) => input.style.setProperty("--p", ((input.value - input.min) / (input.max - input.min)) * 100 + "%");
    const busy = new WeakMap();
    const markBusy = (input) => busy.set(input, performance.now() + 900);
    const isBusy = (input) => (busy.get(input) || 0) > performance.now();
    const setting = (key, value) => api.request("setSetting", { key, value }).catch((e) => api.toast("Could not change " + key + ": " + errText(e), "error"));
    swTracking.onchange = () => setting("tracking", swTracking.checked);
    swAuto.onchange = () => setting("autoCenter", swAuto.checked);
    const sendPrediction = api.t.debounce((v) => setting("predictionMs", v), 150);
    prediction.oninput = () => { markBusy(prediction); paint(prediction); set(predictionText, prediction.value + " ms"); sendPrediction(+prediction.value); };

    const cfgSend = (patch) => api.request("tracking.setConfig", patch).catch((e) => api.toast("Tracking settings: " + errText(e), "error"));
    const cfgSoon = {};
    for (const sl of [sSens, sSmooth, sPred]) {
      cfgSoon[sl.key] = api.t.debounce((v) => cfgSend({ [sl.key]: v }), 150);
      sl.input.oninput = () => { markBusy(sl.input); paint(sl.input); set(sl.pill, (+sl.input.value).toFixed(2) + (sl.unit ? " " + sl.unit : "")); cfgSoon[sl.key](+sl.input.value); };
    }
    for (const t of [tInvY, tInvP, tInvR, tPitch, tRoll]) t.input.onchange = () => cfgSend({ [t.key]: t.input.checked });
    modeSeg.addEventListener("click", (e) => {
      const b = e.target.closest("button[data-mode]");
      if (!b || b.disabled) return;
      moveMode(b.dataset.mode);
      cfgSend({ mode: b.dataset.mode });
    });
    modeSeg.addEventListener("keydown", (e) => {
      const btns = Array.from(modeSeg.querySelectorAll("button:not([disabled])"));
      const i = btns.indexOf(document.activeElement);
      if (i < 0 || !["ArrowLeft", "ArrowRight"].includes(e.key)) return;
      e.preventDefault();
      const b = btns[(i + (e.key === "ArrowRight" ? 1 : -1) + btns.length) % btns.length];
      b.focus();
      b.click();
    });
    btnReset.onclick = async () => {
      const ok = await api.confirm({ title: "Reset head tracking?", body: "Preset Default, sensitivity 1, all axes followed and none inverted. Motion prediction and auto recentre stay as they are.", ok: "Reset", icon: "reset" });
      if (ok) cfgSend({ mode: "Default", sensitivity: 1, invertYaw: false, invertPitch: false, invertRoll: false, pitchEnabled: true, rollEnabled: true });
    };
    const gameSend = (patch) => api.request("gameView.setConfig", patch).catch((e) => { api.toast("Game view: " + errText(e), "error"); renderGame(); });
    const gamePill = (sl) => set(sl.pill, sl === sGain ? (+sl.input.value).toFixed(1) + " ×" : sl.input.value + "°");
    swGame.onchange = () => gameSend({ enabled: swGame.checked });
    gameMode.onchange = () => gameSend({ mode: gameMode.value });
    for (const t of [gYawInv, gPitchInv]) t.input.onchange = () => gameSend({ [t.key]: t.input.checked });
    for (const k of [kLeft, kRight]) k.input.onchange = () => gameSend({ [k.key]: k.input.value });
    for (const sl of [sGain, sAngle]) {
      const soon = api.t.debounce((v) => gameSend({ [sl.key]: v }), 150);
      sl.input.oninput = () => { markBusy(sl.input); paint(sl.input); gamePill(sl); soon(+sl.input.value); };
    }
    function renderGame() {
      const g = state && state.settings && state.settings.gameView;
      const usable = !!g && api.has("gameView");
      gameCard.classList.toggle("disabled-card", !usable);
      for (const input of gameCard.querySelectorAll("input, select")) input.disabled = !usable;
      const [tag, kind, line] = usable ? gameViewStatus(g, state, status, untracked())
        : ["Not available", "", state && state.engine === "classic" ? "Needs the new engine (Settings > Audio engine)." : ""];
      gameTag.className = "tag " + kind;
      set(gameTag, tag);
      set(gameLine, line);
      gameLine.hidden = !line;
      gameBox.hidden = !usable || !g.enabled;
      if (!usable) return;
      swGame.checked = g.enabled;
      if (gameMode.value !== g.mode) gameMode.value = g.mode;
      smoothBox.hidden = g.mode === "keys";
      keysBox.hidden = g.mode !== "keys";
      for (const t of [gYawInv, gPitchInv]) t.input.checked = !!g[t.key];
      for (const k of [kLeft, kRight]) if (k.input.value !== g[k.key]) k.input.value = g[k.key];
      for (const sl of [sGain, sAngle]) {
        if (isBusy(sl.input)) continue;
        sl.input.value = g[sl.key];
        paint(sl.input);
        gamePill(sl);
      }
    }
    function moveMode(mode) {
      const btns = Array.from(modeSeg.querySelectorAll("button"));
      const i = Math.max(0, btns.findIndex((b) => b.dataset.mode === mode));
      btns.forEach((b, j) => { b.classList.toggle("active", j === i); b.setAttribute("aria-checked", String(j === i)); b.tabIndex = j === i ? 0 : -1; });
      modeSeg.querySelector(".seg-thumb").style.transform = `translateX(${i * 100}%)`;
    }

    // --------------------------------------------------------------- render
    function renderSettings() {
      const st = state && state.settings;
      if (!st) { setCard.classList.add("disabled-card"); return; }
      setCard.classList.remove("disabled-card");
      if (swTracking.checked !== !!st.tracking) swTracking.checked = !!st.tracking;
      if (swAuto.checked !== !!st.autoCenter) swAuto.checked = !!st.autoCenter;
      if (!isBusy(prediction) && num(st.predictionMs)) { prediction.value = st.predictionMs; paint(prediction); set(predictionText, Math.round(st.predictionMs) + " ms"); }
      const c = st.trackingConfig;
      const usable = !!c && api.has("tracking.config");
      cfgBox.classList.toggle("disabled", !usable);
      for (const input of cfgBox.querySelectorAll("input, button")) input.disabled = !usable || (input.dataset && input.dataset.mode === "Custom");
      btnReset.disabled = !usable;
      cfgNote.hidden = usable;
      cfgNote.textContent = state.engine === "classic" ? "Preset, sensitivity, smoothing and axis options need the new engine (Settings > Audio engine)." : "This engine does not offer these options.";
      if (!c) return;
      moveMode(c.mode);
      for (const sl of [sSens, sSmooth, sPred]) {
        if (isBusy(sl.input) || !num(c[sl.key])) continue;
        sl.input.value = c[sl.key];
        paint(sl.input);
        set(sl.pill, (+c[sl.key]).toFixed(2) + (sl.unit ? " " + sl.unit : ""));
      }
      for (const t of [tInvY, tInvP, tInvR, tPitch, tRoll]) if (t.input.checked !== !!c[t.key]) t.input.checked = !!c[t.key];
    }

    function renderTracking() {
      const t = tracking;
      const st = state && state.settings;
      const offBySetting = st && st.tracking === false;
      const without = untracked();
      unavailable.hidden = !without;
      set(unavailable, without ? window.HpAccess.trackingNote(without) : "");
      const S = without ? ["Not available", ""] : t && STATES[t.state];
      stateTag.className = "tag " + (offBySetting ? "" : S ? S[1] : "");
      set(stateTag, offBySetting ? "Turned off" : S ? S[0] : t && t.state ? t.state : api.has("tracking.diagnostics") ? "Waiting" : "Not reported");
      set(deviceLine, t && t.device ? t.device : "");
      btnRecentre.disabled = !(state && state.isRunning) || !!without;

      // Orientations.
      oriBody.innerHTML = "";
      quatBody.innerHTML = "";
      const rows = [["Sensor", t && t.sensor], ["Filtered", t && t.filtered], ["Predicted", t && t.predicted], ["Output", t && t.output]];
      for (const [label, o] of rows) {
        oriBody.append(h("tr", null, h("td", { text: label }), h("td", { text: o ? deg(o.yaw) : "–" }), h("td", { text: o ? deg(o.pitch) : "–" }), h("td", { text: o ? deg(o.roll) : "–" })));
        if (label !== "Output") {
          const q = o && o.quaternion;
          quatBody.append(h("tr", null, h("td", { text: label }), ...["w", "x", "y", "z"].map((k) => h("td", { text: q && num(q[k]) ? q[k].toFixed(4) : "–" }))));
        }
      }

      // Measurements.
      statsBox.innerHTML = "";
      if (!t) {
        statsBox.append(h("p", { class: "waiting", text: api.has("tracking.diagnostics") ? "Waiting for the tracker's report." : "This engine does not report tracking statistics." }));
        return;
      }
      const m = t.measured || {}, e = t.estimated || {};
      const tile = (label, value, kind, unit) => h("div", { class: "tile" }, h("span", { class: "k" }, label, kind ? h("span", { class: "tag " + kind, text: kind }) : null),
        h("span", { class: "v" }, value, unit && value !== "–" ? h("small", { text: unit }) : null));
      statsBox.append(h("div", { class: "tiles" },
        tile("Update rate", m.rateHz == null ? "–" : fmt(m.rateHz, 1), "measured", "Hz"),
        tile("Jitter", m.jitterMs == null ? "–" : fmt(m.jitterMs, 2), "measured", "ms"),
        tile("Sample age", m.sampleAgeMs == null ? "–" : fmt(m.sampleAgeMs, 0), "measured", "ms"),
        tile("Turn speed", m.angularSpeedDps == null ? "–" : fmt(m.angularSpeedDps, 0), "measured", "°/s"),
        tile("Tracking delay", e.trackingDelayMs == null ? "–" : fmt(e.trackingDelayMs, 0), "estimated", "ms"),
        tile("Missed samples", int(e.missedSamples), "estimated")));
      const dl = h("dl", { class: "kv trk-counters" });
      const add = (k, v) => dl.append(h("dt", { text: k }), h("dd", { text: v }));
      add("Accepted samples", int(m.accepted));
      add("Duplicates", int(m.duplicates));
      add("Rejected", "invalid " + int(m.invalid) + " · non-finite " + int(m.nonFinite) + " · out of range " + int(m.outOfRange) + " · jumps " + int(m.jumps));
      add("Discontinuities", int(m.discontinuities));
      add("Stalls / reconnects", int(m.stalls) + " / " + int(m.reconnects));
      add("Re-anchored", m.reanchoredAgoMs == null ? "Not since the session started" : fmt(m.reanchoredAgoMs / 1000, 1) + " s ago");
      add("Delay parts", "filter " + fmt(e.filterDelayMs, 0, "ms") + " · output smoothing " + fmt(e.outputSmoothingMs, 0, "ms") + " · prediction " + fmt(e.predictionMs, 0, "ms"));
      statsBox.append(dl, h("p", { class: "note", text: "Counters reset when a session starts. Tracking delay = " + (e.basis || "not reported") + ". Negative means the prediction looks further ahead than the processing delay." }));
    }

    // Live angles: `status` while the engine runs (what the renderer received).
    let lastText = 0;
    function onStatus(st) {
      status = st;
      if (st.running) { target.yaw = st.yaw; target.pitch = st.pitch; target.roll = st.roll; }
      else { target.yaw = 0; target.pitch = 0; target.roll = 0; }
    }

    // ------------------------------------------------------------- drawing
    let w = 0, hgt = 0, dpr = 1;
    const sizer = new ResizeObserver(() => {
      const r = canvas.getBoundingClientRect();
      dpr = window.devicePixelRatio || 1;
      w = r.width; hgt = r.height;
      canvas.width = Math.max(1, Math.round(w * dpr));
      canvas.height = Math.max(1, Math.round(hgt * dpr));
    });
    sizer.observe(canvas);
    const css = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
    const A1 = css("--accent-1") || "#5eead4", A2 = css("--accent-2") || "#60a5fa";
    const camYaw = -28, camPitch = 14;
    function project(p) {
      // camera: turn the scene so we look from front-right and a little above
      const q = rotate(rotate(p, camYaw, 0, 0), 0, -camPitch, 0);
      const f = 3.6 / (3.6 - q[2]);
      const scale = Math.min(w, hgt) * 0.3;
      return [w / 2 + q[0] * scale * f, hgt / 2 + 6 - q[1] * scale * f, q[2]];
    }
    function draw() {
      if (!w || !hgt) return;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, hgt);
      const active = !!(status && status.running && status.tracked);
      // Floor ring and the front marker.
      ctx.save();
      ctx.strokeStyle = "rgba(255,255,255,0.08)";
      ctx.lineWidth = 1;
      ctx.beginPath();
      for (let i = 0; i <= 48; i++) {
        const a = (i / 48) * Math.PI * 2;
        const p = project([Math.sin(a) * 1.7, -1.25, Math.cos(a) * 1.7]);
        if (i) ctx.lineTo(p[0], p[1]); else ctx.moveTo(p[0], p[1]);
      }
      ctx.stroke();
      const fr = project([0, -1.25, 1.95]);
      ctx.fillStyle = "rgba(238,241,246,0.45)";
      ctx.font = '600 10px "Segoe UI", system-ui, sans-serif';
      ctx.textAlign = "center";
      ctx.fillText("FRONT", fr[0], fr[1] + 4);
      ctx.restore();
      // Head wireframe: lines facing the viewer drawn brighter.
      const P = HEAD.pts.map((p) => project(rotate(p, shown.yaw, shown.pitch, shown.roll)));
      for (const [a, b] of HEAD.lines) {
        const z = (P[a][2] + P[b][2]) / 2;
        const front = z > 0;
        ctx.strokeStyle = front ? `rgba(96,165,250,${active ? 0.55 : 0.28})` : "rgba(255,255,255,0.06)";
        ctx.lineWidth = front ? 1.1 : 1;
        ctx.beginPath();
        ctx.moveTo(P[a][0], P[a][1]);
        ctx.lineTo(P[b][0], P[b][1]);
        ctx.stroke();
      }
      // Ear cups and the nose.
      for (const side of [-1, 1]) {
        const c = project(rotate([side * 0.86, 0, 0], shown.yaw, shown.pitch, shown.roll));
        ctx.beginPath();
        ctx.arc(c[0], c[1], Math.min(w, hgt) * 0.055, 0, Math.PI * 2);
        ctx.fillStyle = c[2] > -0.2 ? "rgba(21,26,34,0.95)" : "rgba(21,26,34,0.5)";
        ctx.fill();
        ctx.strokeStyle = active ? A2 : "rgba(255,255,255,0.2)";
        ctx.lineWidth = 1.5;
        ctx.stroke();
      }
      const N = NOSE.map((p) => project(rotate(p, shown.yaw, shown.pitch, shown.roll)));
      ctx.beginPath();
      ctx.moveTo(N[0][0], N[0][1]); ctx.lineTo(N[1][0], N[1][1]); ctx.lineTo(N[2][0], N[2][1]); ctx.closePath();
      ctx.moveTo(N[0][0], N[0][1]); ctx.lineTo(N[1][0], N[1][1]); ctx.lineTo(N[3][0], N[3][1]); ctx.closePath();
      ctx.fillStyle = active ? A1 : "rgba(255,255,255,0.3)";
      ctx.globalAlpha = 0.85;
      ctx.fill();
      ctx.globalAlpha = 1;
    }
    let raf = 0, timer = 0, last = performance.now();
    function frame(now) {
      raf = 0;
      if (!alive) return;
      if (document.hidden) { timer = setTimeout(() => { last = performance.now(); raf = requestAnimationFrame(frame); }, 300); return; }
      const dt = Math.min(0.1, (now - last) / 1000);
      last = now;
      const k = reduceMotion() ? 1 : 1 - Math.exp(-dt / 0.06);
      const dy = ((target.yaw - shown.yaw + 540) % 360) - 180;
      shown.yaw += dy * k;
      shown.pitch += (target.pitch - shown.pitch) * k;
      shown.roll += (target.roll - shown.roll) * k;
      draw();
      if (now - lastText > 120) {
        lastText = now;
        const running = !!(status && status.running), active = running && !!status.tracked;
        gYaw.set(active ? target.yaw : null, active);
        gPitch.set(active ? target.pitch : null, active);
        gRoll.set(active ? target.roll : null, active);
        set(liveSrc, active ? "Angles the renderer received, " + Math.round(status.trackerRate) + " tracker updates/s (measured)." : running ? "No tracker data is arriving." : "Shown while spatial audio or the test sound runs.");
      }
      raf = requestAnimationFrame(frame);
    }

    // --------------------------------------------------------------- wiring
    api.on("state", (st) => { const was = state && state.isRunning; state = st; renderSettings(); renderGame(); renderTracking(); if (st.isRunning !== was) snapshot(); });
    api.on("tracking", (t) => { tracking = t; renderTracking(); });
    api.on("headphones", () => { renderTracking(); renderGame(); });
    api.on("status", (st) => { const was = status && status.tracked; onStatus(st); if (st.tracked !== was) renderGame(); });
    api.on("engineInfo", () => { renderSettings(); renderGame(); snapshot(); });
    function snapshot() {
      if (!api.has("tracking.diagnostics")) return;
      api.request("tracking.snapshot").then((t) => { if (alive && t) { tracking = t; renderTracking(); } }).catch(() => {});
    }
    for (const input of [prediction, sSens.input, sSmooth.input, sPred.input]) paint(input);
    renderSettings();
    renderGame();
    renderTracking();
    snapshot();
    raf = requestAnimationFrame(frame);

    return () => { alive = false; if (raf) cancelAnimationFrame(raf); clearTimeout(timer); sizer.disconnect(); };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Head tracking",
    subtitle: "Your head's orientation from the headphones' motion sensor, and how the engine follows it.",
    search: [
      { label: "Live head orientation", keywords: ["yaw", "pitch", "roll", "gauge", "head"], anchor: "trk-live" },
      { label: "Recentre", keywords: ["front", "center", "centre", "reset direction"], anchor: "trk-recentre" },
      { label: "Tracking preset", keywords: ["relaxed", "default", "fast", "custom", "mode"], anchor: "trk-mode" },
      { label: "Sensitivity, smoothing and prediction strength", keywords: ["sensitivity", "smoothing", "jitter", "prediction"], anchor: "trk-settings" },
      { label: "Invert or ignore axes", keywords: ["invert", "pitch", "roll", "yaw", "axis"], anchor: "trk-axes" },
      { label: "Game view: look around in games", keywords: ["game", "racing", "mirror", "camera", "opentrack", "trackir", "look left", "look right", "forza", "f1", "assetto corsa"], anchor: "trk-game" },
      { label: "Motion prediction", keywords: ["prediction", "milliseconds", "latency", "look ahead"], anchor: "trk-prediction" },
      { label: "Tracker update rate and jitter", keywords: ["rate", "jitter", "dropped", "invalid", "delay", "quaternion"], anchor: "trk-stats" },
    ],
    _test: { gameViewStatus },
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
  };
})();
