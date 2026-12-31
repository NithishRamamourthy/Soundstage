// Soundstage EQ and processing: the Rust engine's software EQ (parametric or 10-band
// graphic), preamp and automatic headroom, presets, a live spectrum analyser, and the
// rest of the processing chain (compressor, limiter, loudness normaliser, bass
// management, crossfeed, width, balance, mono). The curve drawn is the engine's designed
// response from the `fx` data (eqCurve), never one computed here; band nodes show the
// engine's band settings (or, while dragging, the value about to be sent).
// Separate from the headphones' own EQ on the Headphones page. Contract: pages/README.md.
"use strict";

(() => {
  const NAME = "eq";
  const KINDS = ["Peaking", "LowShelf", "HighShelf", "LowPass", "HighPass", "Notch", "BandPass"];
  const KIND_LABEL = { Peaking: "Peak", LowShelf: "Low shelf", HighShelf: "High shelf", LowPass: "Low-pass", HighPass: "High-pass", Notch: "Notch", BandPass: "Band-pass" };
  const GAIN_KINDS = new Set(["Peaking", "LowShelf", "HighShelf"]);
  const MAX_BANDS = 16;
  const F_MIN = 20, F_MAX = 20000;
  const COLORS = ["#5eead4", "#60a5fa", "#a78bfa", "#f472b6", "#fbbf24", "#4ade80", "#38bdf8", "#c084fc", "#fb7185", "#facc15", "#2dd4bf", "#818cf8", "#e879f9", "#fdba74", "#86efac", "#93c5fd"];

  // ---------------------------------------------------------------- helpers
  function h(tag, props, ...kids) {
    const el = document.createElement(tag);
    if (props) {
      for (const [k, v] of Object.entries(props)) {
        if (v == null || v === false) continue;
        if (k === "class") el.className = v;
        else if (k === "text") el.textContent = v;
        else if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v);
        else if (k === "value" || k === "checked" || k === "disabled") el[k] = v;
        else el.setAttribute(k, v === true ? "" : String(v));
      }
    }
    for (const c of kids.flat()) if (c != null && c !== false) el.append(c.nodeType ? c : document.createTextNode(String(c)));
    return el;
  }
  function debounce(fn, ms) {
    let t = null;
    const d = () => { clearTimeout(t); t = setTimeout(() => { t = null; fn(); }, ms); };
    d.flush = () => { if (t) { clearTimeout(t); t = null; fn(); } };
    d.cancel = () => { clearTimeout(t); t = null; };
    d.pending = () => t !== null;
    return d;
  }
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  const round = (v, n) => { const p = Math.pow(10, n); return Math.round(v * p) / p; };
  const fmt = (v, n) => (Number.isFinite(v) ? round(v, n).toFixed(n) : "–");
  const fmtHz = (f) => (f >= 1000 ? fmt(f / 1000, f >= 10000 ? 1 : 2).replace(/\.?0+$/, "") + " kHz" : fmt(f, 0) + " Hz");
  const errText = (e) => (e && e.message) || String(e);
  const isObj = (v) => v && typeof v === "object" && !Array.isArray(v);
  function deepMerge(base, patch) {
    for (const [k, v] of Object.entries(patch)) {
      if (isObj(v) && isObj(base[k])) deepMerge(base[k], v);
      else base[k] = isObj(v) ? deepMerge({}, v) : v;
    }
    return base;
  }
  const reduceMotion = () => window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  function confirmBox(root, title, text, okLabel) {
    return new Promise((resolve) => {
      const done = (v) => { back.remove(); resolve(v); };
      const cancel = h("button", { class: "btn", type: "button", onclick: () => done(false) }, "Cancel");
      const ok = h("button", { class: "btn danger", type: "button", onclick: () => done(true) }, okLabel);
      const back = h("div", { class: "modal-backdrop", role: "presentation" },
        h("div", { class: "modal", role: "dialog", "aria-modal": "true", "aria-label": title },
          h("h3", { text: title }), h("p", { text }), h("div", { class: "modal-actions" }, cancel, ok)));
      back.addEventListener("keydown", (e) => { if (e.key === "Escape") done(false); });
      back.addEventListener("click", (e) => { if (e.target === back) done(false); });
      root.append(back);
      cancel.focus();
    });
  }
  // A labelled slider bound to a numeric value; `log` maps the track logarithmically.
  function slider({ label, min, max, step, unit, digits = 1, log = false, sub, onInput }) {
    const N = 1000;
    const input = h("input", { type: "range", class: "slider", min: 0, max: log ? N : max, step: log ? 1 : step, "aria-label": label });
    if (!log) input.min = min;
    const pill = h("span", { class: "value-pill" });
    const toPos = (v) => (log ? Math.round((Math.log(v / min) / Math.log(max / min)) * N) : v);
    const fromPos = (p) => (log ? min * Math.pow(max / min, p / N) : +p);
    const show = (v) => {
      pill.textContent = fmt(v, digits) + (unit ? " " + unit : "");
      input.setAttribute("aria-valuetext", pill.textContent);
      input.style.setProperty("--p", ((+input.value - +input.min) / (+input.max - +input.min)) * 100 + "%");
    };
    input.addEventListener("input", () => {
      let v = fromPos(+input.value);
      v = round(v, digits);
      show(v);
      onInput(clamp(v, min, max));
    });
    const el = h("div", { class: "row column eqp-slider" }, h("div", { class: "row-line" }, h("span", { class: "row-title", text: label }), pill), input, sub ? h("div", { class: "row-sub", text: sub }) : null);
    return {
      el, input,
      set(v) { if (document.activeElement === input || !Number.isFinite(v)) return; input.value = toPos(clamp(v, min, max)); show(v); },
      disable(d) { input.disabled = d; },
    };
  }
  function toggle(label, sub, onChange) {
    const input = h("input", { type: "checkbox", "aria-label": label });
    input.addEventListener("change", () => onChange(input.checked));
    const el = h("div", { class: "row" }, h("div", null, h("div", { class: "row-title", text: label }), sub ? h("div", { class: "row-sub", text: sub }) : null), h("label", { class: "switch" }, input, h("span")));
    return { el, input, set(v) { input.checked = !!v; }, disable(d) { input.disabled = d; } };
  }
  function meter(label) {
    const fill = h("div", { class: "eqp-gr-fill" });
    const val = h("span", { class: "eqp-gr-val" }, "–");
    const el = h("div", { class: "eqp-gr", role: "meter", "aria-label": label, "aria-valuemin": "0", "aria-valuemax": "24" }, h("span", { class: "eqp-gr-label", text: label }), h("div", { class: "eqp-gr-track" }, fill), val);
    return {
      el,
      set(db) {
        if (db == null || !Number.isFinite(db)) { fill.style.transform = "scaleX(0)"; val.textContent = "–"; el.setAttribute("aria-valuenow", "0"); return; }
        const r = Math.abs(db);
        fill.style.transform = `scaleX(${clamp(r / 24, 0, 1)})`;
        val.textContent = r < 0.05 ? "0.0 dB" : "−" + fmt(r, 1) + " dB";
        el.setAttribute("aria-valuenow", String(round(r, 1)));
      },
    };
  }

  /** Why the EQ on this page cannot be heard now, or "" (state event data, fx config). */
  function silentReason(st, c) {
    if (!st || !c || st.audition || (st.useDefaults && st.useDefaults.enabled)) return "";   // "Find your EQ" and the defaults say what plays
    if (!st.isOn && !st.testing) return "Spatial audio is off, so this EQ is not playing. Turn on spatial audio to hear it.";
    if (st.directCompare) return "Direct compare is on, so this EQ is skipped. Turn it off on the Spatial audio page to hear the EQ.";
    if (!c.enabled) return "Processing is off, so this EQ is skipped. Turn on Processing to hear it.";
    const e = c.eq;
    if (!e.enabled) return "The EQ is off. Turn on EQ, pick a preset or move a band to hear it.";
    const flat = e.mode === "Graphic" ? e.graphicGains.every((g) => g === 0)
      : e.bands.every((b) => !b.enabled || (GAIN_KINDS.has(b.kind) && b.gainDb === 0));
    return flat && e.preampDb === 0 ? "The EQ is on but flat, so it changes nothing yet. Pick a preset or move a band." : "";
  }

  // ------------------------------------------------------------------ page
  function mount(el, api) {
    const subs = [];
    let alive = true;
    let fx = null;               // the engine's last fx data
    let unsupported = false;
    let patch = {};              // config changes waiting to be sent
    let draftBands = null;       // bands as edited here (parametric), until confirmed
    let draftGains = null;       // graphic gains as edited here
    let selBand = -1;
    let spectrum = null;         // last spectrum frame
    let spectrumShown = null;    // smoothed bands for drawing
    let spectrumAt = 0;
    let meters = null;
    let spectrumWanted = false;
    let inflight = 0;

    const preview = !!(window.Bridge && window.Bridge.preview);
    const banner = h("div", { class: "banner warn", hidden: true });
    const silentNote = h("div", { class: "callout", role: "status", hidden: true });
    const masterToggle = h("input", { type: "checkbox", "aria-label": "Processing chain on" });
    masterToggle.addEventListener("change", () => send({ enabled: masterToggle.checked }, true));
    const eqToggle = h("input", { type: "checkbox", "aria-label": "Soundstage EQ on" });
    eqToggle.addEventListener("change", () => send({ eq: { enabled: eqToggle.checked } }, true));
    const modeSeg = h("div", { class: "segmented two small eqp-mode", role: "radiogroup", "aria-label": "EQ mode" });
    const modeThumb = h("div", { class: "seg-thumb" });
    const modeBtns = ["Parametric", "Graphic"].map((m) => h("button", { type: "button", role: "radio", "data-mode": m, onclick: () => setMode(m) }, m));
    modeSeg.append(modeThumb, ...modeBtns);

    const canvas = h("canvas", { class: "eqp-canvas", tabindex: "0", role: "application", "aria-label": "EQ curve. Drag a band's node to set its frequency and gain, scroll on it to change Q, double-click to add a band, Delete removes the selected band. Arrow keys move the selected band; [ and ] change Q." });
    const ctx = canvas.getContext("2d");
    const graphNote = h("div", { class: "eqp-graphnote" });
    const specNote = h("span", { class: "eqp-specnote" });
    const safetyPill = h("span", { class: "pill-soft eqp-safety", title: "The final safety limiter at −0.3 dBFS (always on while processing is on)" }, "Safety limiter idle");
    const clipPill = h("span", { class: "pill-soft", title: "Runs of samples that arrived above 0 dBFS and would have clipped without the safety limiter, this session" }, "Clips prevented: –");
    const latencyPill = h("span", { class: "pill-soft", title: "Delay the processing chain adds (look-ahead limiter or impulse response)" }, "Added latency: –");

    const bandList = h("div", { class: "eqp-bands", role: "list", "aria-label": "EQ bands" });
    const addBandBtn = h("button", { class: "btn small", type: "button", onclick: () => addBand(1000, 0) }, "Add band");
    const graphicRow = h("div", { class: "eqp-graphic", role: "group", "aria-label": "Graphic EQ bands" });
    const preampS = slider({ label: "Preamp", min: -24, max: 12, step: 0.1, unit: "dB", onInput: (v) => send({ eq: { preampDb: v } }) });
    const autoPre = toggle("Automatic headroom", "Lowers the level by the EQ's highest boost so the EQ cannot push the signal over full scale.", (v) => send({ eq: { autoPreamp: v } }, true));
    const autoNote = h("p", { class: "hint eqp-autonote" });

    // Presets.
    const presetSel = h("select", { "aria-label": "EQ preset" });
    presetSel.addEventListener("change", () => { if (presetSel.value && presetSel.value !== "\u0000custom") send({ eq: { preset: presetSel.value, enabled: true } }, true, true); });
    const saveName = h("input", { type: "text", class: "eqp-text", maxlength: "40", placeholder: "Preset name", "aria-label": "Name for the new preset" });
    const saveBtn = h("button", { class: "btn small", type: "button", onclick: () => savePreset() }, "Save current");
    const delBtn = h("button", { class: "btn small danger", type: "button", onclick: () => deletePreset() }, "Delete preset");
    const pathIn = h("input", { type: "text", class: "eqp-text", placeholder: "C:\\Users\\you\\Documents\\my-eq.json", "aria-label": "Absolute path of an EQ file (.json)" });
    const importBtn = h("button", { class: "btn small", type: "button", onclick: () => fileCmd("fx.import") }, "Import");
    const exportBtn = h("button", { class: "btn small", type: "button", onclick: () => fileCmd("fx.export") }, "Export current");
    const resetBtn = h("button", { class: "btn small danger", type: "button", onclick: () => resetAll() }, "Reset all processing");

    // Processing modules.
    const modules = [
      { key: "compressor", title: "Compressor", sub: "Feed-forward, soft knee.", meter: "compressorGrDb", fields: [
        ["thresholdDb", "Threshold", -60, 0, 0.5, "dB", 1], ["ratio", "Ratio", 1, 20, 0.1, ": 1", 1], ["kneeDb", "Knee", 0, 24, 0.5, "dB", 1],
        ["attackMs", "Attack", 0.1, 200, 0.1, "ms", 1, true], ["releaseMs", "Release", 5, 2000, 1, "ms", 0, true], ["makeupDb", "Makeup gain", 0, 24, 0.5, "dB", 1]],
        bools: [["linked", "Linked stereo", "Both channels follow the louder one."]] },
      { key: "limiter", title: "Limiter", sub: "Look-ahead, sample and estimated inter-sample peaks.", meter: "limiterGrDb", fields: [
        ["ceilingDb", "Ceiling", -12, -0.1, 0.1, "dBFS", 1], ["lookaheadMs", "Look-ahead", 0.5, 5, 0.1, "ms", 1], ["releaseMs", "Release", 10, 1000, 1, "ms", 0, true]] },
      { key: "loudness", title: "Loudness normaliser", sub: "Approximate: short-term K-weighted loudness (not a full BS.1770 meter); slow gain changes.", fields: [
        ["targetLufs", "Target", -30, -8, 0.5, "LUFS", 1], ["maxGainDb", "Most boost", 0, 20, 0.5, "dB", 1], ["maxCutDb", "Most cut", 0, 30, 0.5, "dB", 1]] },
      { key: "bass", title: "Bass management", sub: "Mono bass below the crossover (Linkwitz-Riley 4th order).", fields: [["crossoverHz", "Crossover", 40, 250, 1, "Hz", 0]] },
      { key: "crossfeed", title: "Crossfeed", sub: "Bauer-style. The spatial mix is already binaural, so this is mostly for taste.", fields: [
        ["cutoffHz", "Cutoff", 300, 2000, 10, "Hz", 0], ["feedDb", "Feed level", 1, 15, 0.1, "dB", 1]] },
    ];
    const moduleUi = {};
    const moduleCards = modules.map((m, i) => {
      const en = h("input", { type: "checkbox", "aria-label": m.title + " on" });
      en.addEventListener("change", () => send({ [m.key]: { enabled: en.checked } }, true));
      const sliders = m.fields.map(([k, label, min, max, step, unit, digits, log]) => ({ k, s: slider({ label, min, max, step, unit, digits, log, onInput: (v) => send({ [m.key]: { [k]: v } }) }) }));
      const bools = (m.bools || []).map(([k, label, sub]) => ({ k, t: toggle(label, sub, (v) => send({ [m.key]: { [k]: v } }, true)) }));
      const gr = m.meter ? meter("Gain reduction") : null;
      const extra = m.key === "loudness" ? h("div", { class: "eqp-lufs" }) : null;
      const body = h("div", { class: "eqp-modbody" }, sliders.map((x) => x.s.el), bools.map((x) => x.t.el));
      const card = h("section", { class: "card eqp-module", "data-search": "eq-" + m.key, style: null },
        h("div", { class: "card-head" }, h("div", null, h("h2", { text: m.title }), h("p", { class: "hint", text: m.sub })), h("label", { class: "switch" }, en, h("span"))),
        gr ? gr.el : null, extra, body);
      card.style.setProperty("--i", String(i + 3));
      moduleUi[m.key] = { en, sliders, bools, gr, extra, body };
      return card;
    });
    const widthS = slider({ label: "Stereo width", min: 0, max: 200, step: 1, unit: "%", digits: 0, sub: "0 % is mono, 100 % unchanged.", onInput: (v) => send({ widthPercent: v }) });
    const balanceS = slider({ label: "Balance", min: -100, max: 100, step: 1, digits: 0, sub: "Turns the far side down; the centre stays at 0 dB.", onInput: (v) => send({ balance: v }) });
    const monoT = toggle("Mono", "Folds the output to (L + R) / 2.", (v) => send({ mono: v }, true));
    const stereoCard = h("section", { class: "card eqp-module", "data-search": "eq-stereo" }, h("div", { class: "card-head" }, h("h2", { text: "Stereo" })), widthS.el, balanceS.el, monoT.el);

    // While "Use Soundstage defaults" plays (use-defaults.js), say that these settings are kept.
    const defaultsNote = window.UseDefaults ? window.UseDefaults.banner(api, "eq") : null;
    const finder = window.EqFinder ? window.EqFinder.card(api, () => refresh()) : null; // "Find your EQ" (eq-finder.js)
    const root = h("div", { class: "pg-eq" },
      banner,
      silentNote,
      defaultsNote && defaultsNote.el,
      finder && finder.el,
      h("section", { class: "card eqp-main", "data-search": "eq-curve" },
        h("div", { class: "card-head" },
          h("div", null,
            h("h2", null, "Soundstage EQ", null /* the shell shows the Preview badge */),
            h("p", { class: "hint", text: "Software EQ inside Soundstage, after spatial rendering. It also applies to apps spatialised separately on the App mixer page. It is separate from the headphones' own EQ on the Headphones page; both can be used together." })),
          h("div", { class: "eqp-headright" },
            h("label", { class: "eqp-inline" }, h("span", { text: "Processing" }), h("span", { class: "switch" }, masterToggle, h("span"))),
            h("label", { class: "eqp-inline" }, h("span", { text: "EQ" }), h("span", { class: "switch" }, eqToggle, h("span"))),
            modeSeg)),
        h("div", { class: "eqp-graph" }, canvas, graphNote),
        h("div", { class: "eqp-legend" }, specNote, h("span", { class: "eqp-flex" }), safetyPill, clipPill, latencyPill),
        h("div", { class: "eqp-under" },
          h("div", { class: "eqp-bandwrap" }, bandList, h("div", { class: "eqp-bandfoot" }, addBandBtn, h("span", { class: "hint", text: "Up to 16 bands. Double-click the curve to add one." })), graphicRow),
          h("div", { class: "eqp-side" }, preampS.el, autoPre.el, autoNote))),
      h("div", { class: "grid eqp-grid" },
        h("section", { class: "card", "data-search": "eq-presets" },
          h("div", { class: "card-head" }, h("h2", { text: "Presets" })),
          h("div", { class: "select-wrap" }, presetSel),
          h("div", { class: "eqp-row" }, saveName, saveBtn),
          h("div", { class: "eqp-row" }, delBtn),
          h("div", { class: "field eqp-file" }, h("span", { class: "field-label", text: "EQ file (absolute path, .json)" }), pathIn, h("div", { class: "eqp-row" }, importBtn, exportBtn)),
          h("div", { class: "eqp-row eqp-reset" }, resetBtn)),
        stereoCard,
        moduleCards));
    el.append(root);

    // ---------------------------------------------------------- engine I/O
    async function request(cmd, args, quiet) {
      inflight++;
      try {
        return await api.request(cmd, args || {}, 8000);
      } catch (e) {
        if (e && e.code === "unknown_command") { unsupported = true; render(); }
        else if (!quiet) api.toast(errText(e), "error");
        throw e;
      } finally {
        inflight--;
      }
    }
    function applyFx(data) {
      if (!data || !data.config) return;
      fx = data;
      unsupported = false;
      if (data.meters !== undefined) meters = data.meters;
      if (!sendSoon.pending() && inflight === 0) { draftBands = null; draftGains = null; }
      render();
    }
    async function refresh() {
      try { applyFx(await request("fx.get", {}, true)); }
      catch (e) { if (!unsupported) showBanner(e && (e.code === "timeout" || e.code === "engine_down") ? "Waiting for the audio engine…" : "Could not read the processing settings: " + errText(e)); }
    }
    const sendSoon = debounce(async () => {
      const config = patch;
      patch = {};
      if (!Object.keys(config).length) return;
      try { applyFx(await request("fx.set", { config })); }
      catch (e) { draftBands = null; draftGains = null; render(); }
    }, 70);
    // Queues a partial config. `now` sends at once; `presetLoad` sends the patch alone
    // (an eq.preset without band data loads that preset).
    function send(p, now, presetLoad) {
      if (!fx || unsupported) return;
      if (presetLoad) { sendSoon.flush(); patch = {}; }
      deepMerge(patch, p);
      sendSoon();
      if (now) sendSoon.flush();
    }
    async function setSpectrum(on) {
      if (unsupported || spectrumWanted === on) return;
      spectrumWanted = on;
      try { await request("fx.spectrum", { on }, true); } catch (e) { spectrumWanted = !on; }
    }

    // ------------------------------------------------------------- EQ model
    const cfg = () => (fx && fx.config) || null;
    const eqCfg = () => (cfg() && cfg().eq) || null;
    const bands = () => draftBands || (eqCfg() ? eqCfg().bands : []) || [];
    const gains = () => draftGains || (eqCfg() ? eqCfg().graphicGains : []) || [];
    const graphicFreqs = () => (fx && fx.graphicFreqs) || [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
    const isGraphic = () => !!(eqCfg() && eqCfg().mode === "Graphic");

    function editBand(i, p, now) {
      const list = bands().map((b) => Object.assign({}, b));
      if (!list[i]) return;
      if ("freq" in p) p.freq = clamp(round(p.freq, p.freq < 100 ? 1 : 0), F_MIN, F_MAX);
      if ("gainDb" in p) p.gainDb = clamp(round(p.gainDb, 1), -24, 24);
      if ("q" in p) p.q = clamp(round(p.q, 2), 0.1, 18);
      Object.assign(list[i], p);
      draftBands = list;
      send({ eq: { bands: list, preset: "Custom", enabled: true } }, now);
      renderBands();
      dirty = true;
    }
    function addBand(freq, gain) {
      const list = bands().map((b) => Object.assign({}, b));
      if (list.length >= MAX_BANDS) { api.toast("The Soundstage EQ has at most 16 bands.", "error"); return; }
      list.push({ enabled: true, kind: "Peaking", freq: clamp(round(freq, 0), F_MIN, F_MAX), gainDb: clamp(round(gain, 1), -24, 24), q: 1 });
      draftBands = list;
      selBand = list.length - 1;
      send({ eq: { bands: list, preset: "Custom", enabled: true } }, true);
      renderBands();
    }
    function removeBand(i) {
      const list = bands().filter((_, j) => j !== i).map((b) => Object.assign({}, b));
      draftBands = list;
      selBand = -1;
      send({ eq: { bands: list, preset: "Custom" } }, true);
      renderBands();
    }
    function editGain(i, v, now) {
      const list = gains().slice();
      while (list.length < 10) list.push(0);
      list[i] = clamp(round(v, 1), -12, 12);
      draftGains = list;
      send({ eq: { graphicGains: list, preset: "Custom", enabled: true } }, now);
      renderGraphic();
      dirty = true;
    }
    function setMode(m) { send({ eq: { mode: m } }, true); }

    async function savePreset() {
      const name = saveName.value.trim();
      if (!name) { saveName.focus(); api.toast("Type a name for the preset first.", "error"); return; }
      sendSoon.flush();
      try { applyFx(await request("fx.savePreset", { name })); saveName.value = ""; api.toast(`Saved “${name}”.`); } catch (e) { /* toasted */ }
    }
    async function deletePreset() {
      const name = eqCfg() && eqCfg().preset;
      if (!name || !(fx.userPresets || []).includes(name)) return;
      if (!(await confirmBox(root, "Delete preset?", `“${name}” will be deleted. The current EQ settings stay as they are.`, "Delete"))) return;
      try { applyFx(await request("fx.deletePreset", { name })); api.toast(`Deleted “${name}”.`); } catch (e) { /* toasted */ }
    }
    async function fileCmd(cmd) {
      const path = api.cleanPath(pathIn.value);
      if (!path) { pathIn.focus(); api.toast("Type the full path of the EQ file (for example C:\\Users\\you\\Documents\\eq.json).", "error"); return; }
      sendSoon.flush();
      try {
        applyFx(await request(cmd, { path }));
        api.toast(cmd === "fx.import" ? "Imported the EQ file and made it the current EQ." : "Exported the current Soundstage EQ.");
      } catch (e) { /* toasted */ }
    }
    async function resetAll() {
      if (!(await confirmBox(root, "Reset all processing?", "Every Soundstage EQ and processing control goes back to its default. Your saved presets are kept. The room settings are not changed.", "Reset"))) return;
      sendSoon.cancel();
      patch = {};
      draftBands = null; draftGains = null;
      try { applyFx(await request("fx.reset", {})); api.toast("Processing reset to defaults."); } catch (e) { /* toasted */ }
    }

    // ------------------------------------------------------------- render
    function showBanner(text) { banner.hidden = !text; banner.textContent = text || ""; }
    function renderSilentNote() {
      const text = unsupported ? "" : silentReason(api.state(), cfg());
      silentNote.hidden = !text;
      silentNote.textContent = text;
    }
    function render() {
      if (!alive) return;
      renderSilentNote();
      const st = api.state();
      const classic = st && st.engine === "classic";
      if (unsupported || classic) showBanner("The Soundstage EQ and processing chain need the Rust engine (Settings > Engine). The classic engine has no processing chain.");
      else if (!fx) showBanner("Waiting for the audio engine…");
      else showBanner("");
      const off = !fx || unsupported;
      const c = cfg();
      const e = eqCfg();
      masterToggle.checked = !!(c && c.enabled);
      eqToggle.checked = !!(e && e.enabled);
      masterToggle.disabled = eqToggle.disabled = off;
      modeBtns.forEach((b, i) => {
        const on = e && e.mode === b.dataset.mode;
        b.classList.toggle("active", !!on);
        b.setAttribute("aria-checked", on ? "true" : "false");
        b.disabled = off;
        if (on) modeThumb.style.transform = `translateX(${i * 100}%)`;
      });
      preampS.set(e ? e.preampDb : NaN);
      autoPre.set(e && e.autoPreamp);
      preampS.disable(off); autoPre.disable(off);
      const auto = fx && fx.eqCurve ? fx.eqCurve.autoPreampDb : null;
      autoNote.textContent = e && e.autoPreamp && Number.isFinite(auto) ? (auto < -0.005 ? `Automatic headroom is lowering the level by ${fmt(-auto, 1)} dB.` : "No headroom needed for the current EQ.") : "";
      renderPresets();
      renderBands();
      renderGraphic();
      for (const m of modules) {
        const ui = moduleUi[m.key];
        const mc = c && c[m.key];
        ui.en.checked = !!(mc && mc.enabled);
        ui.en.disabled = off;
        for (const x of ui.sliders) { x.s.set(mc ? mc[x.k] : NaN); x.s.disable(off); }
        for (const x of ui.bools) { x.t.set(mc && mc[x.k]); x.t.disable(off); }
        ui.body.classList.toggle("eqp-dim", !(mc && mc.enabled));
      }
      widthS.set(c ? c.widthPercent : NaN); balanceS.set(c ? c.balance : NaN); monoT.set(c && c.mono);
      widthS.disable(off); balanceS.disable(off); monoT.disable(off);
      for (const b of [saveBtn, importBtn, exportBtn, resetBtn]) b.disabled = off;
      presetSel.disabled = off;
      renderMeters();
      dirty = true;
    }

    function renderPresets() {
      const e = eqCfg();
      const builtin = (fx && fx.builtinPresets) || [];
      const user = (fx && fx.userPresets) || [];
      const current = e ? e.preset : "";
      presetSel.textContent = "";
      const known = builtin.includes(current) || user.includes(current);
      if (!known) presetSel.append(h("option", { value: "\u0000custom" }, current && current !== "Custom" ? current + " (edited)" : "Custom"));
      const g1 = h("optgroup", { label: "Built in" }, builtin.map((n) => h("option", { value: n }, n)));
      presetSel.append(g1);
      if (user.length) presetSel.append(h("optgroup", { label: "Yours" }, user.map((n) => h("option", { value: n }, n))));
      presetSel.value = known ? current : "\u0000custom";
      delBtn.hidden = !user.includes(current);
      delBtn.textContent = `Delete “${current}”`;
    }

    // The rows are kept while the number of bands stays the same and only their values are
    // updated: replacing a field inside its own change event would drop the Tab or click
    // that ended the edit.
    let bandRows = [];
    function renderBands() {
      const graphic = isGraphic();
      bandList.hidden = graphic;
      addBandBtn.parentElement.hidden = graphic;
      graphicRow.hidden = !graphic;
      if (graphic) return;
      const list = bands();
      addBandBtn.disabled = !fx || unsupported || list.length >= MAX_BANDS;
      if (list.length && bandRows.length === list.length) {
        list.forEach((b, i) => bandRows[i](b));
        markSel();
        return;
      }
      bandRows = [];
      bandList.textContent = "";
      if (!list.length) bandList.append(h("p", { class: "hint", text: fx ? "No bands. Add one, double-click the curve, or pick a preset." : "" }));
      list.forEach((b, i) => {
        const kind = h("select", { "aria-label": `Band ${i + 1} type`, "data-k": `${i}:kind` }, KINDS.map((k) => h("option", { value: k }, KIND_LABEL[k])));
        kind.addEventListener("change", () => editBand(i, { kind: kind.value }, true));
        const fields = [];
        const num = (key, label, min, max, step, digits, unit) => {
          const inp = h("input", { type: "number", class: "eqp-num", min, max, step, "aria-label": `Band ${i + 1} ${label}`, "data-k": `${i}:${key}` });
          let typing = false; // an engine event must not overwrite a value being typed
          const show = (band) => { const v = fmt(band[key], digits); if (!typing && inp.value !== v) inp.value = v; };
          fields.push(show);
          inp.addEventListener("input", () => { typing = true; });
          inp.addEventListener("change", () => { typing = false; const v = parseFloat(inp.value); if (Number.isFinite(v)) editBand(i, { [key]: v }, true); else show(bands()[i]); });
          inp.addEventListener("blur", () => { typing = false; });
          inp.addEventListener("focus", () => { selBand = i; markSel(); dirty = true; });
          return h("label", { class: "eqp-cell" }, h("span", { class: "eqp-celll", text: label }), h("span", { class: "eqp-numwrap" }, inp, h("span", { class: "eqp-unit", text: unit })));
        };
        const en = h("input", { type: "checkbox", "aria-label": `Band ${i + 1} on`, "data-k": `${i}:en` });
        en.addEventListener("change", () => editBand(i, { enabled: en.checked }, true));
        const gainCell = num("gainDb", "Gain", -24, 24, 0.1, 1, "dB");
        const row = h("div", { class: "eqp-band", role: "listitem", "data-i": String(i) },
          h("span", { class: "eqp-dot", text: String(i + 1) }),
          h("label", { class: "switch eqp-bandsw" }, en, h("span")),
          h("div", { class: "select-wrap compact" }, kind),
          num("freq", "Freq", F_MIN, F_MAX, 1, 0, "Hz"), gainCell, num("q", "Q", 0.1, 18, 0.01, 2, ""),
          h("button", { class: "icon-btn", type: "button", "aria-label": `Remove band ${i + 1}`, title: "Remove", onclick: () => removeBand(i) }, "×"));
        row.querySelector(".eqp-dot").style.background = COLORS[i % COLORS.length];
        row.addEventListener("click", (ev) => { if (ev.target === row) { selBand = i; markSel(); dirty = true; } });
        const update = (band) => {
          kind.value = band.kind;
          en.checked = !!band.enabled;
          row.classList.toggle("off", !band.enabled);
          const noGain = !GAIN_KINDS.has(band.kind);
          gainCell.classList.toggle("eqp-na", noGain);
          gainCell.querySelector("input").disabled = noGain;
          gainCell.title = noGain ? "This filter type has no gain." : "";
          for (const show of fields) show(band);
        };
        update(b);
        bandRows.push(update);
        bandList.append(row);
      });
      markSel();
    }
    function markSel() {
      for (const row of bandList.querySelectorAll(".eqp-band")) row.classList.toggle("sel", +row.dataset.i === selBand);
    }

    const graphicSliders = [];
    function renderGraphic() {
      if (!isGraphic()) return;
      const freqs = graphicFreqs();
      const g = gains();
      if (graphicSliders.length !== freqs.length) {
        graphicRow.textContent = "";
        graphicSliders.length = 0;
        freqs.forEach((f, i) => {
          const s = slider({ label: fmtHz(f), min: -12, max: 12, step: 0.5, unit: "dB", onInput: (v) => editGain(i, v, false) });
          s.el.classList.add("eqp-gslider");
          graphicSliders.push(s);
          graphicRow.append(s.el);
        });
      }
      freqs.forEach((_, i) => { graphicSliders[i].set(g[i] || 0); graphicSliders[i].disable(!fx || unsupported); });
    }

    function renderMeters() {
      const running = !!(fx && fx.running);
      const m = meters;
      for (const mod of modules) {
        const ui = moduleUi[mod.key];
        if (ui.gr) ui.gr.set(running && m ? m[mod.meter] : null);
      }
      const lufs = moduleUi.loudness.extra;
      lufs.textContent = "";
      const item = (k, v, unit) => h("div", null, h("span", { class: "k", text: k }), h("span", { class: "v", text: v == null ? "–" : fmt(v, 1) + " " + unit }));
      lufs.append(item("Input (short-term, approx.)", running && m ? m.inputLufs : null, "LUFS"), item("Output (short-term, approx.)", running && m ? m.outputLufs : null, "LUFS"), item("Normaliser gain", running && m ? m.agcGainDb : null, "dB"));
      const safety = running && m ? m.safetyGrDb : null;
      const active = safety != null && Math.abs(safety) >= 0.05;
      safetyPill.textContent = !running ? "Safety limiter: no audio" : active ? `Safety limiter −${fmt(Math.abs(safety), 1)} dB` : "Safety limiter idle";
      safetyPill.classList.toggle("eqp-hot", active);
      clipPill.textContent = "Clips prevented: " + (running && m ? String(m.clipEvents) : "–");
      clipPill.classList.toggle("eqp-hot", !!(running && m && m.clipEvents > 0));
      latencyPill.textContent = "Added latency: " + (running && m ? fmt(m.addedLatencyMs, 1) + " ms" : "–");
    }

    // ---------------------------------------------------------- the graph
    let w = 0, hgt = 0, dpr = 1, dirty = true, raf = 0, lastT = 0;
    const PAD = { l: 38, r: 12, t: 12, b: 22 };
    let drag = null;
    const xOf = (f) => PAD.l + ((Math.log10(f) - Math.log10(F_MIN)) / (Math.log10(F_MAX) - Math.log10(F_MIN))) * (w - PAD.l - PAD.r);
    const fOf = (x) => Math.pow(10, Math.log10(F_MIN) + ((x - PAD.l) / (w - PAD.l - PAD.r)) * (Math.log10(F_MAX) - Math.log10(F_MIN)));
    function dbRange() {
      if (isGraphic()) return 15;
      let m = 12;
      for (const b of bands()) if (GAIN_KINDS.has(b.kind)) m = Math.max(m, Math.abs(b.gainDb));
      if (fx && fx.eqCurve) for (const v of fx.eqCurve.db) m = Math.max(m, Math.abs(v));
      return Math.min(30, Math.ceil(m / 6) * 6);
    }
    const yOf = (db, R) => PAD.t + ((R - db) / (2 * R)) * (hgt - PAD.t - PAD.b);
    const dbOf = (y, R) => R - ((y - PAD.t) / (hgt - PAD.t - PAD.b)) * 2 * R;
    const SPEC_FLOOR = -100;
    const ySpec = (db) => PAD.t + (clamp(db, SPEC_FLOOR, 0) / SPEC_FLOOR) * (hgt - PAD.t - PAD.b);

    function resize() {
      const r = canvas.getBoundingClientRect();
      dpr = window.devicePixelRatio || 1;
      w = Math.max(1, r.width); hgt = Math.max(1, r.height);
      canvas.width = Math.round(w * dpr); canvas.height = Math.round(hgt * dpr);
      dirty = true;
    }
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(resize) : null;
    if (ro) ro.observe(canvas);

    function nodes() {
      if (isGraphic()) return graphicFreqs().map((f, i) => ({ i, f, db: gains()[i] || 0, vOnly: true, on: true }));
      return bands().map((b, i) => ({ i, f: b.freq, db: GAIN_KINDS.has(b.kind) ? b.gainDb : 0, hOnly: !GAIN_KINDS.has(b.kind), on: b.enabled, q: b.q, kind: b.kind }));
    }

    function draw() {
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, hgt);
      const R = dbRange();
      ctx.font = "10px Segoe UI, system-ui, sans-serif";
      // Grid.
      ctx.lineWidth = 1;
      for (const f of [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000]) {
        const x = Math.round(xOf(f)) + 0.5;
        ctx.strokeStyle = "rgba(255,255,255,0.05)";
        ctx.beginPath(); ctx.moveTo(x, PAD.t); ctx.lineTo(x, hgt - PAD.b); ctx.stroke();
        ctx.fillStyle = "rgba(163,171,185,0.6)"; ctx.textAlign = "center";
        ctx.fillText(f >= 1000 ? f / 1000 + "k" : String(f), x, hgt - 6);
      }
      const step = R > 18 ? 12 : 6;
      for (let d = -R; d <= R; d += step) {
        const y = Math.round(yOf(d, R)) + 0.5;
        ctx.strokeStyle = d === 0 ? "rgba(255,255,255,0.14)" : "rgba(255,255,255,0.05)";
        ctx.beginPath(); ctx.moveTo(PAD.l, y); ctx.lineTo(w - PAD.r, y); ctx.stroke();
        ctx.fillStyle = "rgba(163,171,185,0.6)"; ctx.textAlign = "right";
        ctx.fillText((d > 0 ? "+" : "") + d, PAD.l - 6, y + 3);
      }
      // Spectrum (measured output of the chain), its own dBFS scale.
      if (spectrumShown && fx && fx.spectrumFreqs && fresh()) {
        const fr = fx.spectrumFreqs;
        ctx.beginPath();
        ctx.moveTo(xOf(clamp(fr[0], F_MIN, F_MAX)), hgt - PAD.b);
        for (let i = 0; i < fr.length && i < spectrumShown.length; i++) ctx.lineTo(xOf(clamp(fr[i], F_MIN, F_MAX)), ySpec(spectrumShown[i]));
        ctx.lineTo(xOf(clamp(fr[fr.length - 1], F_MIN, F_MAX)), hgt - PAD.b);
        ctx.closePath();
        const g = ctx.createLinearGradient(0, PAD.t, 0, hgt - PAD.b);
        g.addColorStop(0, "rgba(167,139,250,0.35)");
        g.addColorStop(1, "rgba(96,165,250,0.04)");
        ctx.fillStyle = g;
        ctx.fill();
      }
      // The engine's designed curve.
      const curve = fx && fx.eqCurve;
      const eqOn = !!(eqCfg() && eqCfg().enabled && cfg().enabled);
      if (curve && curve.freqs && curve.freqs.length) {
        ctx.beginPath();
        curve.freqs.forEach((f, i) => { const x = xOf(f), y = yOf(clamp(curve.db[i], -R, R), R); if (i) ctx.lineTo(x, y); else ctx.moveTo(x, y); });
        ctx.lineWidth = 2.4;
        ctx.strokeStyle = eqOn ? "#60a5fa" : "rgba(163,171,185,0.5)";
        if (eqOn && !reduceMotion()) { ctx.shadowColor = "rgba(96,165,250,0.6)"; ctx.shadowBlur = 8; }
        ctx.stroke();
        ctx.shadowBlur = 0;
        ctx.lineTo(xOf(curve.freqs[curve.freqs.length - 1]), yOf(0, R));
        ctx.lineTo(xOf(curve.freqs[0]), yOf(0, R));
        ctx.closePath();
        ctx.fillStyle = eqOn ? "rgba(96,165,250,0.08)" : "rgba(255,255,255,0.02)";
        ctx.fill();
      }
      // Band nodes.
      for (const n of nodes()) {
        const x = xOf(clamp(n.f, F_MIN, F_MAX)), y = yOf(clamp(n.db, -R, R), R);
        const col = isGraphic() ? "#5eead4" : COLORS[n.i % COLORS.length];
        const sel = !isGraphic() && n.i === selBand;
        if (sel && n.q && !n.hOnly) {
          // Q as a bandwidth bar: the -3 dB points of a peaking band, roughly f/(2Q) each side.
          const bw = Math.asinh(1 / (2 * n.q)) * 2 / Math.LN2; // octaves
          const f1 = n.f / Math.pow(2, bw / 2), f2 = n.f * Math.pow(2, bw / 2);
          ctx.fillStyle = "rgba(255,255,255,0.05)";
          ctx.fillRect(xOf(clamp(f1, F_MIN, F_MAX)), PAD.t, xOf(clamp(f2, F_MIN, F_MAX)) - xOf(clamp(f1, F_MIN, F_MAX)), hgt - PAD.t - PAD.b);
        }
        ctx.beginPath();
        ctx.arc(x, y, sel ? 8 : 6.5, 0, Math.PI * 2);
        ctx.fillStyle = n.on ? col : "rgba(13,16,22,0.9)";
        ctx.globalAlpha = n.on ? 1 : 0.8;
        ctx.fill();
        ctx.lineWidth = sel ? 2.5 : 1.5;
        ctx.strokeStyle = n.on ? "rgba(255,255,255,0.85)" : col;
        ctx.stroke();
        ctx.globalAlpha = 1;
        if (!isGraphic()) {
          ctx.fillStyle = n.on ? "#04141a" : col;
          ctx.font = "700 9px Segoe UI, system-ui, sans-serif";
          ctx.textAlign = "center"; ctx.textBaseline = "middle";
          ctx.fillText(String(n.i + 1), x, y + 0.5);
          ctx.textBaseline = "alphabetic";
        }
      }
      if (drag && drag.node) {
        const b = nodes()[drag.node.i];
        if (b) {
          const label = `${fmtHz(b.f)}${b.hOnly ? "" : "  " + (b.db > 0 ? "+" : "") + fmt(b.db, 1) + " dB"}${b.q ? "  Q " + fmt(b.q, 2) : ""}`;
          ctx.font = "11px Segoe UI, system-ui, sans-serif";
          const tw = ctx.measureText(label).width + 12;
          const x = clamp(xOf(b.f) - tw / 2, 2, w - tw - 2), y = Math.max(2, yOf(clamp(b.db, -R, R), R) - 30);
          ctx.fillStyle = "rgba(10,12,16,0.92)"; ctx.fillRect(x, y, tw, 18);
          ctx.fillStyle = "#eef1f6"; ctx.textAlign = "left"; ctx.fillText(label, x + 6, y + 13);
        }
      }
    }
    const fresh = () => performance.now() - spectrumAt < 1500;

    function frame(t) {
      raf = 0;
      if (!alive || document.hidden) return;
      const dt = lastT ? Math.min(0.1, (t - lastT) / 1000) : 0.016;
      lastT = t;
      // Spectrum display: rises at once, falls about 40 dB per second.
      if (spectrum && spectrum.db) {
        if (!spectrumShown || spectrumShown.length !== spectrum.db.length) spectrumShown = spectrum.db.slice();
        const fall = reduceMotion() ? 1000 : 40 * dt;
        for (let i = 0; i < spectrumShown.length; i++) {
          const target = spectrum.db[i];
          const next = target >= spectrumShown[i] ? target : Math.max(target, spectrumShown[i] - fall);
          if (next !== spectrumShown[i]) { spectrumShown[i] = next; dirty = true; }
        }
      }
      if (dirty) { dirty = false; draw(); }
      raf = requestAnimationFrame(frame);
    }
    const start = () => { if (!raf && alive && !document.hidden) { lastT = 0; raf = requestAnimationFrame(frame); } };

    // Pointer.
    const local = (e) => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
    function hit(x, y) {
      const R = dbRange();
      let best = null, bd = 14;
      for (const n of nodes()) {
        const d = Math.hypot(xOf(clamp(n.f, F_MIN, F_MAX)) - x, yOf(clamp(n.db, -R, R), R) - y);
        if (d < bd) { bd = d; best = n; }
      }
      return best;
    }
    canvas.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || !fx || unsupported) return;
      canvas.focus();
      const [x, y] = local(e);
      const n = hit(x, y);
      if (!n) return;
      if (!isGraphic()) { selBand = n.i; markSel(); }
      drag = { node: n };
      canvas.setPointerCapture(e.pointerId);
      dirty = true;
    });
    canvas.addEventListener("pointermove", (e) => {
      const [x, y] = local(e);
      if (!drag) { canvas.style.cursor = fx && hit(x, y) ? "grab" : "crosshair"; return; }
      canvas.style.cursor = "grabbing";
      const R = dbRange();
      const n = drag.node;
      if (isGraphic()) editGain(n.i, dbOf(y, R), false);
      else {
        const p = { freq: fOf(clamp(x, PAD.l, w - PAD.r)) };
        if (!n.hOnly) p.gainDb = dbOf(clamp(y, PAD.t, hgt - PAD.b), R);
        editBand(n.i, p, false);
      }
    });
    const endDrag = (e) => {
      if (!drag) return;
      drag = null;
      sendSoon.flush();
      try { canvas.releasePointerCapture(e.pointerId); } catch (err) { /* released */ }
      dirty = true;
    };
    canvas.addEventListener("pointerup", endDrag);
    canvas.addEventListener("pointercancel", endDrag);
    canvas.addEventListener("dblclick", (e) => {
      if (!fx || unsupported || isGraphic()) return;
      const [x, y] = local(e);
      if (hit(x, y)) return;
      addBand(fOf(x), dbOf(y, dbRange()));
    });
    canvas.addEventListener("wheel", (e) => {
      if (!fx || unsupported || isGraphic()) return;
      const [x, y] = local(e);
      const n = hit(x, y) || (selBand >= 0 ? nodes()[selBand] : null);
      if (!n || !n.q) return;
      e.preventDefault();
      selBand = n.i; markSel();
      editBand(n.i, { q: n.q * Math.exp(-e.deltaY * 0.0015) }, false);
    }, { passive: false });
    canvas.addEventListener("keydown", (e) => {
      if (!fx || unsupported) return;
      if (isGraphic()) return;
      const list = bands();
      if (e.key === "Tab") return;
      if (selBand < 0 && list.length && /^Arrow|^\[|^\]/.test(e.key)) { selBand = 0; markSel(); }
      const b = list[selBand];
      if (!b) return;
      const fine = e.shiftKey;
      let p = null;
      switch (e.key) {
        case "ArrowLeft": p = { freq: b.freq / Math.pow(2, fine ? 1 / 24 : 1 / 6) }; break;
        case "ArrowRight": p = { freq: b.freq * Math.pow(2, fine ? 1 / 24 : 1 / 6) }; break;
        case "ArrowUp": if (GAIN_KINDS.has(b.kind)) p = { gainDb: b.gainDb + (fine ? 0.1 : 0.5) }; break;
        case "ArrowDown": if (GAIN_KINDS.has(b.kind)) p = { gainDb: b.gainDb - (fine ? 0.1 : 0.5) }; break;
        case "[": p = { q: b.q / 1.1 }; break;
        case "]": p = { q: b.q * 1.1 }; break;
        case "Delete": case "Backspace": e.preventDefault(); removeBand(selBand); return;
        case "PageUp": selBand = (selBand + 1) % list.length; markSel(); dirty = true; e.preventDefault(); return;
        case "PageDown": selBand = (selBand - 1 + list.length) % list.length; markSel(); dirty = true; e.preventDefault(); return;
        default: return;
      }
      e.preventDefault();
      if (p) editBand(selBand, p, false);
    });

    // ------------------------------------------------------------ events
    function onSpectrum(d) {
      if (!d || !Array.isArray(d.db)) return;
      spectrum = d;
      spectrumAt = performance.now();
      if (d.meters !== undefined) { meters = d.meters; if (fx) fx.running = true; renderMeters(); }
      specNote.textContent = preview
        ? "Spectrum and curve: made-up browser preview data."
        : `Spectrum: chain output, measured (${d.sampleRate ? fmt(d.sampleRate / 1000, 1) + " kHz" : "live"}). Curve: the engine's designed response incl. preamp (48 kHz).`;
      dirty = true;
    }
    const specTimer = setInterval(() => {
      if (!alive || document.hidden) return;
      if (!fresh()) {
        specNote.textContent = spectrumWanted ? "Spectrum: waiting for audio (it runs only while a session is processing sound). Curve: the engine's designed response incl. preamp (48 kHz)." : "Curve: the engine's designed response incl. preamp (48 kHz).";
        if (spectrumShown) { spectrumShown = null; dirty = true; }
        if (fx && fx.running && meters) { fx.running = false; renderMeters(); }
      }
    }, 1000);
    function onVisibility() {
      if (document.hidden) { if (raf) cancelAnimationFrame(raf); raf = 0; setSpectrum(false); }
      else { dirty = true; start(); if (fx) setSpectrum(true); }
    }
    document.addEventListener("visibilitychange", onVisibility);
    subs.push(() => document.removeEventListener("visibilitychange", onVisibility));
    subs.push(api.on("spectrum", onSpectrum));
    subs.push(api.on("fx", (d) => { if (!sendSoon.pending() && inflight === 0) applyFx(d); }));
    subs.push(api.on("state", (st) => { renderSilentNote(); if (st && !fx && !unsupported && inflight === 0) refresh().then(() => { if (fx && !document.hidden) setSpectrum(true); }); else if (st && st.engine === "classic") render(); }));
    subs.push(api.on("profiles", () => { if (inflight === 0) refresh(); }));

    render();
    resize();
    start();
    refresh().then(() => { if (fx && !document.hidden) setSpectrum(true); });

    return () => {
      alive = false;
      if (defaultsNote) defaultsNote.destroy();
      if (finder) finder.destroy();
      sendSoon.flush();
      if (spectrumWanted) { spectrumWanted = false; api.request("fx.spectrum", { on: false }, 4000).catch(() => {}); }
      clearInterval(specTimer);
      if (raf) cancelAnimationFrame(raf);
      if (ro) ro.disconnect();
      for (const u of subs) { try { if (typeof u === "function") u(); } catch (e) { /* ignore */ } }
      root.remove();
    };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Soundstage EQ",
    search: [
      { label: "Soundstage EQ (software EQ)", keywords: ["eq", "equalizer", "equaliser", "parametric", "graphic", "10-band", "bands", "curve", "spectrum", "analyser"], anchor: "eq-curve" },
      { label: "Find your EQ (guided listening)", keywords: ["find", "find your eq", "find your equalizer", "perfect eq", "best eq", "personalise", "personalize", "preference"], anchor: "eq-find" },
      { label: "EQ presets, import and export", keywords: ["preset", "bass boost", "vocal", "import eq", "export eq"], anchor: "eq-presets" },
      { label: "Compressor", keywords: ["compressor", "dynamics", "threshold", "ratio"], anchor: "eq-compressor" },
      { label: "Limiter", keywords: ["limiter", "ceiling", "clipping", "peak"], anchor: "eq-limiter" },
      { label: "Loudness normaliser", keywords: ["loudness", "lufs", "normalise", "normalize", "volume leveling"], anchor: "eq-loudness" },
      { label: "Bass management", keywords: ["bass", "crossover", "mono bass"], anchor: "eq-bass" },
      { label: "Crossfeed", keywords: ["crossfeed", "bs2b"], anchor: "eq-crossfeed" },
      { label: "Stereo width, balance and mono", keywords: ["width", "balance", "mono", "stereo"], anchor: "eq-stereo" },
    ],
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
    _test: { silentReason },
  };
})();
