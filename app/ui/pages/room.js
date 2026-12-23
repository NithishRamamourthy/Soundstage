// Room acoustics: the processing chain's room stage (modelled shoebox room or an imported
// impulse response) and the renderer's built-in room ("Classic", RoomPercent). Presets as
// cards, the room controls, A/B compare, impulse response import/clear, and a picture of
// the reflections and decay computed from the settings with the same geometry the engine
// uses (dsp/room.rs image_taps). It illustrates the settings; it is not a measurement.
// Contract: pages/README.md.
"use strict";

(() => {
  const NAME = "room";
  const C = 343; // speed of sound, m/s (as in the engine)
  const DESCRIPTIONS = {
    Neutral: "No room at all: the dry spatial mix.",
    Classic: "The built-in room of earlier versions, at the Room amount below.",
    Studio: "Small, well-damped control room.",
    "Living room": "A furnished living room.",
    Cinema: "A large, fairly damped auditorium.",
    "Concert hall": "Large, live hall with a long tail.",
    "Small room": "A small, lively room.",
    "Large room": "A large, moderately live room.",
    Custom: "Your own values from the controls below.",
  };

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
  const errText = (e) => (e && e.message) || String(e);
  function slider({ label, min, max, step, unit, digits = 1, log = false, scale = 1, sub, onInput }) {
    const N = 1000;
    const input = h("input", { type: "range", class: "slider", min: log ? 0 : min * scale, max: log ? N : max * scale, step: log ? 1 : step * scale, "aria-label": label });
    const pill = h("span", { class: "value-pill" });
    const toPos = (v) => (log ? Math.round((Math.log(v / min) / Math.log(max / min)) * N) : v * scale);
    const fromPos = (p) => (log ? min * Math.pow(max / min, p / N) : p / scale);
    const show = (v) => {
      pill.textContent = fmt(v * scale, digits) + (unit ? " " + unit : "");
      input.setAttribute("aria-valuetext", pill.textContent);
      input.style.setProperty("--p", ((+input.value - +input.min) / (+input.max - +input.min)) * 100 + "%");
    };
    input.addEventListener("input", () => {
      const v = clamp(round(fromPos(+input.value), log ? 2 : 4), min, max);
      show(v);
      onInput(v);
    });
    const el = h("div", { class: "row column rm-slider" }, h("div", { class: "row-line" }, h("span", { class: "row-title", text: label }), pill), input, sub ? h("div", { class: "row-sub", text: sub }) : null);
    return {
      el, input,
      set(v) { if (document.activeElement === input || !Number.isFinite(v)) return; input.value = toPos(clamp(v, min, max)); show(v); },
      disable(d) { input.disabled = d; },
    };
  }

  // The engine's reflection geometry (dsp/room.rs image_taps): a shoebox room, the
  // listener a third of the way in, the binaural output's two sides as sources at +-30
  // degrees; first- and second-order image sources. Returns delays (s) and amplitudes
  // relative to the direct sound, plus the room's dimensions for the floor plan.
  function reflections(c) {
    const size = c.sizeM;
    const dims = [size * 0.8, size, clamp(size * 0.35, 2.4, 15)];
    const listener = [dims[0] * 0.5, dims[1] * 0.35, 1.2];
    const distSrc = clamp(size * 0.25, 1, 3);
    const er = Math.pow(10, c.earlyLevelDb / 20);
    const refl = Math.sqrt(Math.max(0, 1 - c.absorption));
    const orderGain = [er * refl, er * refl * refl * c.reflectionIntensity];
    const taps = [];
    const sources = [];
    const images = [];
    for (const side of [-1, 1]) {
      const az = (side * 30 * Math.PI) / 180;
      const src = [listener[0] + distSrc * Math.sin(az), listener[1] + distSrc * Math.cos(az), 1.2];
      sources.push(src);
      const image = (axis, order, variant) => {
        const x = src[axis], l = dims[axis];
        if (order === 0) return x;
        if (order === 1) return variant === 0 ? -x : 2 * l - x;
        return variant === 0 ? x - 2 * l : x + 2 * l;
      };
      for (let ox = 0; ox <= 2; ox++) for (let oy = 0; oy <= 2; oy++) for (let oz = 0; oz <= 2; oz++) {
        const order = ox + oy + oz;
        if (order === 0 || order > 2) continue;
        for (let a = 0; a < (ox ? 2 : 1); a++) for (let b = 0; b < (oy ? 2 : 1); b++) for (let cz = 0; cz < (oz ? 2 : 1); cz++) {
          const p = [image(0, ox, a), image(1, oy, b), image(2, oz, cz)];
          const v = [p[0] - listener[0], p[1] - listener[1], p[2] - listener[2]];
          const dist = Math.hypot(v[0], v[1], v[2]);
          taps.push({ delay: Math.max(0, dist - distSrc) / C, amp: (distSrc / dist) * orderGain[order - 1], order });
          if (oz === 0 && order === 1) images.push(p);
        }
      }
    }
    const first = taps.filter((t) => t.order === 1);
    const preDelay = first.reduce((s, t) => s + t.delay, 0) / Math.max(1, first.length);
    // Equal-power wet/dry with distance (RoomConfig::mix_gains).
    const w = clamp(c.wet, 0, 1) * Math.PI / 2;
    const a = Math.cos(w) / Math.max(1, c.distanceM), bb = Math.sin(w);
    const norm = 1 / Math.max(1e-9, Math.hypot(a, bb));
    return { dims, listener, sources, images, taps, preDelay, dry: a * norm, wet: bb * norm };
  }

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

  // ------------------------------------------------------------------ page
  function mount(el, api) {
    const subs = [];
    let alive = true;
    let fx = null;
    let unsupported = false;
    let patch = {};
    let draft = null;          // room config as edited here, until confirmed
    let inflight = 0;
    let comparedHere = false;
    let roomPercentDraft = null;

    const preview = !!(window.Bridge && window.Bridge.preview);
    const banner = h("div", { class: "banner warn", hidden: true });
    const nowLine = h("p", { class: "rm-now" });
    const cards = h("div", { class: "rm-cards", role: "radiogroup", "aria-label": "Room preset", "data-search": "room-presets" });
    const classicBox = h("div", { class: "rm-classic" });
    const roomPct = slider({ label: "Room amount (Classic)", min: 0, max: 100, step: 1, unit: "%", digits: 0, sub: "The built-in room's level (RoomPercent), shared with the Spatial page. It plays only with the Classic preset.", onInput: (v) => { roomPercentDraft = v; sendRoomPercent(); } });
    classicBox.append(roomPct.el);

    const controls = [
      ["sizeM", "Room size", 3, 40, 0.5, "m", 1, false, 1, "Room length; width is 0.8 x and height 0.35 x the length."],
      ["rt60S", "Decay time (RT60)", 0.1, 8, 0.01, "s", 2, true, 1, "Late reverb decay to -60 dB."],
      ["earlyLevelDb", "Early reflections", -24, 6, 0.5, "dB", 1, false, 1, "Level of the early reflections bus."],
      ["reflectionIntensity", "Reflection intensity", 0, 1, 0.01, "%", 0, false, 100, "Weight of the denser second-order reflections."],
      ["wet", "Wet / dry", 0, 1, 0.01, "%", 0, false, 100, "Equal-power mix of the room against the direct sound."],
      ["damping", "Damping", 0, 1, 0.01, "%", 0, false, 100, "How much faster high frequencies decay in the tail."],
      ["absorption", "Absorption", 0, 1, 0.01, "%", 0, false, 100, "Wall absorption for the early reflections."],
      ["stereoWidth", "Stereo width", 0, 1, 0.01, "%", 0, false, 100, "Spread of the reflections and the tail."],
      ["distanceM", "Distance attenuation", 1, 10, 0.1, "m", 1, false, 1, "Farther lowers the direct sound against the room; the total level stays."],
    ].map(([k, label, min, max, step, unit, digits, log, scale, sub]) => ({ k, s: slider({ label, min, max, step, unit, digits, log, scale, sub, onInput: (v) => edit({ [k]: v }) }) }));
    const editNote = h("p", { class: "hint rm-editnote" });

    // A/B.
    const abInput = h("input", { type: "checkbox", "aria-label": "Compare: play without the room" });
    abInput.addEventListener("change", () => setCompare(abInput.checked));
    const ab = h("label", { class: "ab rm-ab", title: "A: with the room. B: dry, while the room keeps running (not saved)." }, abInput,
      h("span", { class: "ab-track" }, h("span", { class: "ab-thumb" }), h("span", { class: "ab-a", text: "A · Room" }), h("span", { class: "ab-b", text: "B · Dry" })));

    // Impulse response.
    const irPath = h("input", { type: "text", class: "rm-text", placeholder: "C:\\Users\\you\\Music\\hall.wav", "aria-label": "Absolute path of a WAV impulse response" });
    const irImport = h("button", { class: "btn small", type: "button", onclick: () => importIr() }, "Load");
    const irClear = h("button", { class: "btn small danger", type: "button", onclick: () => clearIr() }, "Clear");
    const irUse = h("input", { type: "checkbox", "aria-label": "Use the impulse response" });
    irUse.addEventListener("change", () => send({ irEnabled: irUse.checked }, true));
    const irInfo = h("div", { class: "rm-irinfo" });
    const irError = h("div", { class: "callout warn rm-irerror", hidden: true, role: "alert" });

    // Visualisation.
    const canvas = h("canvas", { class: "rm-canvas", role: "img", "aria-label": "Floor plan and reflection pattern computed from the room settings" });
    const ctx = canvas.getContext("2d");
    const vizNote = h("p", { class: "hint rm-viznote" }, "Illustration computed from these settings with the engine's room geometry (image sources up to second order, decay from RT60). It is not a measurement.");

    // While "Use Soundstage defaults" plays (use-defaults.js), say that these settings are kept.
    const defaultsNote = window.UseDefaults ? window.UseDefaults.banner(api, "room") : null;
    const root = h("div", { class: "pg-room" },
      banner,
      defaultsNote && defaultsNote.el,
      h("section", { class: "card", "data-search": "room-presets" },
        h("div", { class: "card-head" },
          h("div", null, h("h2", null, "Room acoustics", null /* the shell shows the Preview badge */), nowLine),
          ab),
        cards, classicBox),
      h("div", { class: "grid rm-grid" },
        h("section", { class: "card", "data-search": "room-controls" }, h("div", { class: "card-head" }, h("h2", { text: "Room controls" })), editNote, controls.map((c) => c.s.el)),
        h("div", { class: "rm-col" },
          h("section", { class: "card", "data-search": "room-visual" }, h("div", { class: "card-head" }, h("h2", { text: "Reflections and decay" })), h("div", { class: "rm-viz" }, canvas), vizNote),
          h("section", { class: "card", "data-search": "room-ir" },
            h("div", { class: "card-head" }, h("div", null, h("h2", { text: "Impulse response" }), h("p", { class: "hint", text: "A WAV file (PCM or float, mono or stereo, up to 10 s and 80 MB) replaces the modelled room under any preset." }))),
            h("div", { class: "rm-irrow" }, irPath, irImport),
            irError, irInfo,
            h("div", { class: "row" }, h("div", null, h("div", { class: "row-title", text: "Use the impulse response" }), h("div", { class: "row-sub", text: "Off plays the modelled room again; the file stays loaded." })), h("label", { class: "switch" }, irUse, h("span"))),
            h("div", { class: "rm-irfoot" }, irClear)))));
    el.append(root);

    // --------------------------------------------------------- engine I/O
    async function request(cmd, args, quiet) {
      inflight++;
      try {
        return await api.request(cmd, args || {}, 10000);
      } catch (e) {
        if (e && e.code === "unknown_command") { unsupported = true; render(); }
        else if (!quiet) api.toast(errText(e), "error");
        throw e;
      } finally { inflight--; }
    }
    function applyFx(d) {
      if (!d || !d.room) return;
      fx = d;
      unsupported = false;
      if (!sendSoon.pending() && inflight === 0) draft = null;
      render();
    }
    async function refresh() {
      try { applyFx(await request("room.get", {}, true)); }
      catch (e) { if (!unsupported) showBanner(e && (e.code === "timeout" || e.code === "engine_down") ? "Waiting for the audio engine…" : "Could not read the room settings: " + errText(e)); }
    }
    const sendSoon = debounce(async () => {
      const config = patch;
      patch = {};
      if (!Object.keys(config).length) return;
      try { applyFx(await request("room.set", { config })); }
      catch (e) { draft = null; render(); }
    }, 80);
    function send(p, now) {
      if (!fx || unsupported) return;
      Object.assign(patch, p);
      sendSoon();
      if (now) sendSoon.flush();
    }
    const room = () => draft || (fx ? fx.room.config : null);
    // Editing a value of a named preset makes it Custom (its values stay, then the edit
    // applies), so the stage plays what the controls show.
    function edit(p) {
      const c = room();
      if (!c) return;
      draft = Object.assign({}, c, p);
      if (c.preset !== "Custom") { draft.preset = "Custom"; p = Object.assign({ preset: "Custom" }, p); }
      send(p);
      renderPresets();
      renderNow();
      dirty = true;
    }
    function choosePreset(name) {
      if (!fx || unsupported) return;
      sendSoon.cancel();
      patch = {};
      draft = Object.assign({}, room(), { preset: name });
      renderPresets();
      send({ preset: name }, true);
    }
    const sendRoomPercent = debounce(() => {
      const v = roomPercentDraft;
      roomPercentDraft = null;
      if (v == null) return;
      request("setSetting", { key: "roomPercent", value: Math.round(v) }).then(() => { if (!sendSoon.pending()) refresh(); }).catch(() => {});
    }, 120);
    async function setCompare(on) {
      if (!fx || unsupported) return;
      try { applyFx(await request("room.compare", { on })); comparedHere = on; } catch (e) { render(); }
    }
    async function importIr() {
      const path = api.cleanPath(irPath.value);
      irError.hidden = true;
      if (!path) { irPath.focus(); showIrError("Type the full path of a WAV file, for example C:\\Users\\you\\Music\\hall.wav."); return; }
      sendSoon.flush();
      irImport.disabled = true;
      try {
        applyFx(await request("room.importIr", { path }, true));
        api.toast("Impulse response loaded.");
      } catch (e) {
        if (!unsupported) showIrError(errText(e));
        refresh();
      } finally { irImport.disabled = false; }
    }
    async function clearIr() {
      if (!fx || !(fx.room.ir || fx.room.config.irPath)) return;
      if (!(await confirmBox(root, "Clear the impulse response?", "Soundstage stops using it and forgets its path. The WAV file itself is not touched.", "Clear"))) return;
      try { applyFx(await request("room.clearIr", {})); irError.hidden = true; } catch (e) { /* toasted */ }
    }
    function showIrError(t) { irError.hidden = false; irError.textContent = t; }

    // ------------------------------------------------------------- render
    function showBanner(t) { banner.hidden = !t; banner.textContent = t || ""; }
    function render() {
      if (!alive) return;
      const st = api.state();
      if (unsupported || (st && st.engine === "classic")) showBanner("The room presets and impulse responses need the Rust engine (Settings > Engine). The classic engine has only the built-in room amount.");
      else if (!fx) showBanner("Waiting for the audio engine…");
      else showBanner("");
      const off = !fx || unsupported;
      const c = room();
      renderPresets();
      renderNow();
      for (const x of controls) { x.s.set(c ? c[x.k] : NaN); x.s.disable(off); }
      editNote.textContent = !c ? "" : c.preset === "Neutral" || c.preset === "Classic" ? "Changing a control switches to Custom and turns this room stage on (the built-in room then rests)." : c.preset !== "Custom" ? `Changing a control turns ${c.preset} into Custom.` : "";
      const pct = st && st.settings ? st.settings.roomPercent : NaN;
      roomPct.set(roomPercentDraft != null ? roomPercentDraft : pct);
      roomPct.disable(!st || !st.settings);
      classicBox.classList.toggle("rm-dim", !!(c && c.preset !== "Classic"));
      abInput.checked = !!(fx && fx.room.compare);
      abInput.disabled = off;
      const ir = fx && fx.room.ir;
      irInfo.textContent = "";
      if (ir) {
        irInfo.append(
          h("div", { class: "rm-irname" }, h("span", { class: "row-title", text: ir.name }), h("span", { class: "row-sub", text: ir.path })),
          h("div", { class: "stats rm-irstats" },
            h("div", null, h("span", { class: "k", text: "Channels" }), h("span", { class: "v", text: ir.channels === 1 ? "Mono" : ir.channels === 2 ? "Stereo" : String(ir.channels) })),
            h("div", null, h("span", { class: "k", text: "Length" }), h("span", { class: "v", text: fmt(ir.seconds, 2) + " s" })),
            h("div", null, h("span", { class: "k", text: "File rate" }), h("span", { class: "v", text: fmt(ir.sampleRate / 1000, 1) + " kHz" }))));
      } else if (fx && fx.room.config.irPath) {
        irInfo.append(h("p", { class: "hint", text: "Saved path (not loaded): " + fx.room.config.irPath }));
      } else {
        irInfo.append(h("p", { class: "hint", text: fx ? "No impulse response loaded." : "" }));
      }
      if (fx && fx.room.irError) showIrError(fx.room.irError);
      irUse.checked = !!(fx && fx.room.config.irEnabled);
      irUse.disabled = off || !ir;
      irClear.disabled = off || !(ir || (fx && fx.room.config.irPath));
      irImport.disabled = off;
      dirty = true;
    }
    function renderNow() {
      if (!fx) { nowLine.textContent = ""; return; }
      const r = fx.room;
      const st = api.state();
      const pct = st && st.settings ? st.settings.roomPercent : null;
      const c = room();
      let t;
      if (r.mode === "ir") t = `Now: impulse response “${r.ir ? r.ir.name : ""}”.`;
      else if (r.mode === "modelled") t = `Now: modelled room, ${c.preset}.`;
      else if (r.builtinRoomActive) t = `Now: Classic, the built-in room at ${pct == null ? "its saved amount" : pct + " %"}.`;
      else t = "Now: no room (Neutral).";
      if (r.compare) t += " Comparing: playing dry (B).";
      nowLine.textContent = t;
    }
    function renderPresets() {
      const list = (fx && fx.room.presets) || Object.keys(DESCRIPTIONS);
      const active = room() ? room().preset : null;
      const focused = document.activeElement && document.activeElement.dataset ? document.activeElement.dataset.preset : null;
      cards.textContent = "";
      for (const p of list) {
        const on = p === active;
        const b = h("button", { type: "button", class: "rm-card" + (on ? " active" : ""), role: "radio", "aria-checked": on ? "true" : "false", "data-preset": p, disabled: !fx || unsupported, onclick: () => choosePreset(p) },
          presetIcon(p), h("span", { class: "rm-card-name", text: p }), h("span", { class: "rm-card-sub", text: DESCRIPTIONS[p] || "" }));
        cards.append(b);
      }
      if (focused) { const again = cards.querySelector(`[data-preset="${focused}"]`); if (again) again.focus(); }
    }
    // A small drawing per preset: a room outline sized to the kind of room.
    function presetIcon(p) {
      const ns = "http://www.w3.org/2000/svg";
      const svg = document.createElementNS(ns, "svg");
      svg.setAttribute("viewBox", "0 0 40 28");
      svg.setAttribute("class", "rm-icon");
      svg.setAttribute("aria-hidden", "true");
      const size = { Neutral: 0, Classic: 0.45, Studio: 0.35, "Living room": 0.42, Cinema: 0.75, "Concert hall": 0.95, "Small room": 0.28, "Large room": 0.6, Custom: 0.5 }[p];
      const add = (tag, attrs) => { const e = document.createElementNS(ns, tag); for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, String(v)); svg.append(e); };
      if (size) {
        const wv = 8 + 30 * size, hv = 6 + 20 * size;
        add("rect", { x: 20 - wv / 2, y: 14 - hv / 2, width: wv, height: hv, rx: 2, fill: "none", stroke: "currentColor", "stroke-width": 1.3 });
        if (p === "Classic") add("path", { d: "M14 14h12", stroke: "currentColor", "stroke-width": 1, "stroke-dasharray": "2 2", fill: "none" });
      } else {
        add("path", { d: "M8 20l24-12", stroke: "currentColor", "stroke-width": 1.3, fill: "none" });
      }
      add("circle", { cx: 20, cy: 16, r: 2, fill: "currentColor" });
      return svg;
    }

    // ------------------------------------------------------- visualisation
    let w = 0, hgt = 0, dpr = 1, dirty = true, raf = 0;
    function resize() {
      const r = canvas.getBoundingClientRect();
      dpr = window.devicePixelRatio || 1;
      w = Math.max(1, r.width); hgt = Math.max(1, r.height);
      canvas.width = Math.round(w * dpr); canvas.height = Math.round(hgt * dpr);
      dirty = true;
    }
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(resize) : null;
    if (ro) ro.observe(canvas);

    function draw() {
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, hgt);
      const c = room();
      ctx.font = "11px Segoe UI, system-ui, sans-serif";
      if (!c) return;
      const mode = fx ? fx.room.mode : "off";
      const modelled = c.preset !== "Neutral" && c.preset !== "Classic";
      if (mode === "ir" || (fx && fx.room.config.irEnabled && fx.room.ir)) {
        ctx.fillStyle = "rgba(163,171,185,0.8)"; ctx.textAlign = "center";
        ctx.fillText("An impulse response is playing: its reflections and decay are the file's own.", w / 2, hgt / 2);
        return;
      }
      if (!modelled) {
        ctx.fillStyle = "rgba(163,171,185,0.8)"; ctx.textAlign = "center";
        ctx.fillText(c.preset === "Classic" ? "Classic uses the renderer's built-in room (not drawn). Pick a room preset to see its reflections." : "Neutral: no reflections, no tail.", w / 2, hgt / 2);
        return;
      }
      const R = reflections(c);
      // Left: floor plan.
      const planW = Math.min(w * 0.38, hgt * 0.95);
      const pad = 14;
      const sc = (planW - 2 * pad) / Math.max(R.dims[0], R.dims[1]);
      const ox = pad + (planW - 2 * pad - R.dims[0] * sc) / 2, oy = hgt / 2 + (R.dims[1] * sc) / 2;
      const P = (p) => [ox + p[0] * sc, oy - p[1] * sc];
      ctx.strokeStyle = "rgba(255,255,255,0.25)"; ctx.lineWidth = 1.2;
      ctx.strokeRect(ox, oy - R.dims[1] * sc, R.dims[0] * sc, R.dims[1] * sc);
      ctx.fillStyle = "rgba(163,171,185,0.7)"; ctx.textAlign = "left";
      ctx.fillText(`${fmt(R.dims[0], 1)} × ${fmt(R.dims[1], 1)} × ${fmt(R.dims[2], 1)} m`, ox, oy + 14);
      const L = P(R.listener);
      // First-order reflection paths (walls) for each source.
      ctx.strokeStyle = `rgba(167,139,250,${0.12 + 0.5 * Math.sqrt(1 - c.absorption)})`;
      ctx.lineWidth = 1;
      for (const src of R.sources) {
        for (const axis of [0, 1]) for (const wall of [0, 1]) {
          const img = src.slice();
          img[axis] = wall ? 2 * R.dims[axis] - src[axis] : -src[axis];
          // where the path from the image to the listener crosses the wall
          const t = ((wall ? R.dims[axis] : 0) - img[axis]) / (R.listener[axis] - img[axis]);
          const hit = [img[0] + (R.listener[0] - img[0]) * t, img[1] + (R.listener[1] - img[1]) * t];
          const S = P(src), H = P(hit);
          ctx.beginPath(); ctx.moveTo(S[0], S[1]); ctx.lineTo(H[0], H[1]); ctx.lineTo(L[0], L[1]); ctx.stroke();
        }
      }
      for (const src of R.sources) { const S = P(src); ctx.beginPath(); ctx.arc(S[0], S[1], 3.5, 0, Math.PI * 2); ctx.fillStyle = "#60a5fa"; ctx.fill(); }
      ctx.beginPath(); ctx.arc(L[0], L[1], 4.5, 0, Math.PI * 2); ctx.fillStyle = "#5eead4"; ctx.fill();

      // Right: echogram, dB against time.
      const gx = planW + 34, gw = w - gx - 12, gy = 12, gh = hgt - 36;
      const tMax = clamp(Math.max(c.rt60S * 1.1, R.preDelay * 3, 0.08), 0.08, 3);
      const X = (t) => gx + (t / tMax) * gw;
      const FLOOR = -60;
      const Y = (db) => gy + (clamp(db, FLOOR, 0) / FLOOR) * gh;
      ctx.strokeStyle = "rgba(255,255,255,0.06)"; ctx.fillStyle = "rgba(163,171,185,0.6)";
      for (let db = 0; db >= FLOOR; db -= 20) { ctx.beginPath(); ctx.moveTo(gx, Y(db)); ctx.lineTo(gx + gw, Y(db)); ctx.stroke(); ctx.textAlign = "right"; ctx.fillText(db + " dB", gx - 4, Y(db) + 3); }
      const tickStep = tMax > 1.5 ? 0.5 : tMax > 0.6 ? 0.2 : tMax > 0.25 ? 0.05 : 0.02;
      ctx.textAlign = "center";
      for (let t = 0; t <= tMax + 1e-9; t += tickStep) { ctx.beginPath(); ctx.moveTo(X(t), gy); ctx.lineTo(X(t), gy + gh); ctx.stroke(); ctx.fillText(t >= 1 ? fmt(t, 1) + " s" : Math.round(t * 1000) + " ms", X(t), gy + gh + 14); }
      const dB = (a) => (a > 0 ? 20 * Math.log10(a) : -200);
      // Direct sound.
      ctx.strokeStyle = "#5eead4"; ctx.lineWidth = 2;
      ctx.beginPath(); ctx.moveTo(X(0), Y(FLOOR)); ctx.lineTo(X(0), Y(dB(R.dry))); ctx.stroke();
      // Late tail: starts after the pre-delay at the wet level, falls 60 dB per RT60; the
      // dashed line is the high-frequency decay with damping.
      const start = dB(R.wet);
      const tail = (rt) => {
        const t1 = Math.min(tMax, R.preDelay + (rt * (start - FLOOR)) / 60);
        ctx.beginPath(); ctx.moveTo(X(R.preDelay), Y(start)); ctx.lineTo(X(t1), Y(start - (60 * (t1 - R.preDelay)) / rt)); ctx.stroke();
      };
      const grad = ctx.createLinearGradient(X(R.preDelay), 0, X(tMax), 0);
      grad.addColorStop(0, "rgba(96,165,250,0.25)"); grad.addColorStop(1, "rgba(96,165,250,0.02)");
      ctx.beginPath();
      ctx.moveTo(X(R.preDelay), Y(FLOOR));
      ctx.lineTo(X(R.preDelay), Y(start));
      const tEnd = Math.min(tMax, R.preDelay + c.rt60S * ((start - FLOOR) / 60));
      ctx.lineTo(X(tEnd), Y(start - (60 * (tEnd - R.preDelay)) / c.rt60S));
      ctx.lineTo(X(tEnd), Y(FLOOR));
      ctx.closePath(); ctx.fillStyle = grad; ctx.fill();
      ctx.strokeStyle = "rgba(96,165,250,0.8)"; ctx.lineWidth = 1.5; tail(c.rt60S);
      const rtHf = c.rt60S * (1 - 0.85 * c.damping);
      if (c.damping > 0.01) { ctx.setLineDash([4, 4]); ctx.strokeStyle = "rgba(167,139,250,0.75)"; tail(Math.max(0.02, rtHf)); ctx.setLineDash([]); }
      // Early reflections.
      for (const t of R.taps) {
        const db = dB(t.amp * R.wet);
        if (db <= FLOOR || t.delay > tMax) continue;
        ctx.strokeStyle = t.order === 1 ? "rgba(167,139,250,0.9)" : "rgba(167,139,250,0.45)";
        ctx.lineWidth = 1.3;
        ctx.beginPath(); ctx.moveTo(X(t.delay), Y(FLOOR)); ctx.lineTo(X(t.delay), Y(db)); ctx.stroke();
      }
      ctx.textAlign = "left"; ctx.fillStyle = "rgba(163,171,185,0.8)";
      ctx.fillText(`Direct ${fmt(dB(R.dry), 1)} dB · tail from ${fmt(R.preDelay * 1000, 0)} ms · RT60 ${fmt(c.rt60S, 2)} s${c.damping > 0.01 ? ` (treble ${fmt(rtHf, 2)} s, dashed)` : ""}`, gx + 4, gy + 10);
    }
    function frame() {
      raf = 0;
      if (!alive || document.hidden) return;
      if (dirty) { dirty = false; draw(); }
      raf = requestAnimationFrame(frame);
    }
    const startLoop = () => { if (!raf && alive && !document.hidden) raf = requestAnimationFrame(frame); };
    const onVisibility = () => { if (document.hidden) { if (raf) cancelAnimationFrame(raf); raf = 0; } else { dirty = true; startLoop(); } };
    document.addEventListener("visibilitychange", onVisibility);
    subs.push(() => document.removeEventListener("visibilitychange", onVisibility));

    subs.push(api.on("fx", (d) => { if (!sendSoon.pending() && inflight === 0) applyFx(d); }));
    subs.push(api.on("state", (st) => {
      if (!st) return;
      if (!fx && !unsupported && inflight === 0) refresh();
      else { renderNow(); if (roomPercentDraft == null) roomPct.set(st.settings ? st.settings.roomPercent : NaN); if (st.engine === "classic") render(); }
    }));
    subs.push(api.on("profiles", () => { if (inflight === 0) refresh(); }));

    render();
    resize();
    startLoop();
    refresh();

    return () => {
      alive = false;
      if (defaultsNote) defaultsNote.destroy();
      sendSoon.flush();
      sendRoomPercent.flush();
      // Compare is a momentary listening aid: leaving the page plays the room again.
      if (comparedHere && fx && fx.room.compare) api.request("room.compare", { on: false }, 4000).catch(() => {});
      if (raf) cancelAnimationFrame(raf);
      if (ro) ro.disconnect();
      for (const u of subs) { try { if (typeof u === "function") u(); } catch (e) { /* ignore */ } }
      root.remove();
    };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Room",
    search: [
      { label: "Room presets", keywords: ["room", "reverb", "studio", "living room", "cinema", "concert hall", "classic", "neutral"], anchor: "room-presets" },
      { label: "Room controls", keywords: ["room size", "rt60", "decay", "early reflections", "wet", "dry", "damping", "absorption", "width", "distance"], anchor: "room-controls" },
      { label: "Room A/B compare", keywords: ["compare", "a/b", "dry"], anchor: "room-presets" },
      { label: "Impulse response (convolution reverb)", keywords: ["impulse response", "ir", "wav", "convolution"], anchor: "room-ir" },
      { label: "Room amount (Classic)", keywords: ["room amount", "roompercent", "built-in room"], anchor: "room-presets" },
    ],
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
  };
})();
