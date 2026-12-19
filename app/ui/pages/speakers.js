// 3D speaker environment: the engine's speaker layout around the listener, drawn with a
// small perspective projection on a 2D canvas (no libraries). The view shows what the
// engine confirmed (the spatial.setLayout / getLayout reply, or a spatial.layout event);
// while a speaker is dragged, the not-yet-confirmed position is drawn as a ghost.
// Head orientation comes from `status` (yaw/pitch/roll), activity from `status.peaks`.
// Page contract: app/ui/pages/README.md.
"use strict";

(() => {
  const NAME = "speakers";
  const STORE_KEY = "soundstage.speakerLayouts.v1";
  const EAR_Y = 0; // ear height is the origin; the floor is 1.2 m below
  const FLOOR_Y = -1.2;
  const HEAD_R = 0.11;
  const SPEAKER_R = 0.16;
  const TOP_CHANNELS = ["TC", "TFL", "TFC", "TFR", "TBL", "TBC", "TBR"];
  const DEFAULT_AZ = { FL: -30, FR: 30, FC: 0, LFE: 0, BL: -150, BR: 150, FLC: -15, FRC: 15, BC: 180, SL: -90, SR: 90, TC: 0, TFL: -45, TFC: 0, TFR: 45, TBL: -135, TBC: 180, TBR: 135 };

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
    let t = null, args = null;
    const d = (...a) => { args = a; clearTimeout(t); t = setTimeout(() => { t = null; fn(...args); }, ms); };
    d.flush = () => { if (t) { clearTimeout(t); t = null; fn(...args); } };
    d.cancel = () => { clearTimeout(t); t = null; };
    d.pending = () => t !== null;
    return d;
  }
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  const wrapAz = (a) => a - 360 * Math.round(a / 360);
  const round = (v, n) => { const p = Math.pow(10, n); return Math.round(v * p) / p; };
  const fmt = (v, n) => (Number.isFinite(v) ? round(v, n).toFixed(n) : "–");
  const setFill = (input) => {
    const min = +input.min, max = +input.max;
    input.style.setProperty("--p", ((+input.value - min) / (max - min)) * 100 + "%");
  };
  const reduceMotion = () => window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const errText = (e) => (e && e.message) || String(e);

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

  // 3D vector helpers.
  const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const add = (a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
  const mul = (a, s) => [a[0] * s, a[1] * s, a[2] * s];
  const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  const norm = (a) => { const l = Math.hypot(a[0], a[1], a[2]) || 1; return [a[0] / l, a[1] / l, a[2] / l]; };
  const rad = (d) => (d * Math.PI) / 180;
  // x right, y up, z front; azimuth positive to the right, elevation positive up.
  const polar = (az, el, d) => [d * Math.cos(rad(el)) * Math.sin(rad(az)), EAR_Y + d * Math.sin(rad(el)), d * Math.cos(rad(el)) * Math.cos(rad(az))];

  function loadSaved() {
    try {
      const v = JSON.parse(localStorage.getItem(STORE_KEY) || "[]");
      return Array.isArray(v) ? v.filter((x) => x && typeof x.name === "string" && Array.isArray(x.speakers)) : [];
    } catch (e) {
      return [];
    }
  }
  function storeSaved(list) {
    localStorage.setItem(STORE_KEY, JSON.stringify(list));
  }

  // ------------------------------------------------------------------ page
  function mount(el, api) {
    const subs = [];
    const timers = [];
    let alive = true;
    let layout = null;        // the engine's confirmed layout (spatial.layout data)
    let pending = null;       // speakers edited here and not yet confirmed
    let sendSeq = 0;
    let unsupported = false;
    let selected = null;      // channel name
    let status = null;
    const levels = {};        // channel -> smoothed activity 0..1
    let pose = { yaw: 0, pitch: 0, roll: 0 };
    let shownPose = { yaw: 0, pitch: 0, roll: 0 };
    let saved = loadSaved();
    let lastStateSig = "";

    // Camera.
    const cam = { theta: rad(-18), phi: rad(34), dist: 9, target: [0, -0.35, 0] };
    let drag = null;

    // --------------------------------------------------------------- DOM
    const preview = !!(window.Bridge && window.Bridge.preview);
    const banner = h("div", { class: "banner warn", hidden: true });
    const liveBadge = h("span", { class: "stage-badge" }, "Not playing");
    const previewBadge = preview ? h("span", { class: "pill-soft spk-preview", title: "Browser preview: made-up data, not the engine" }, "Preview") : null;
    const canvas = h("canvas", { class: "spk-canvas", tabindex: "0", role: "application", "aria-label": "3D speaker view. Drag a speaker to move it, Shift and drag to change its height, drag empty space to turn the view, scroll to zoom. With a speaker selected: arrow keys move it, Page Up and Page Down change its height." });
    const ctx = canvas.getContext("2d");
    const poseVals = [0, 1, 2].map(() => h("span", { class: "v", text: "–" }));
    const poseLine = h("div", { class: "pose spk-pose", "aria-label": "Head orientation from the tracker" },
      ["Yaw", "Pitch", "Roll"].map((k, i) => h("span", null, h("span", { class: "k", text: k }), poseVals[i])));
    const emptyNote = h("div", { class: "spk-empty", hidden: true });
    const chips = h("div", { class: "spk-chips", role: "toolbar", "aria-label": "Speakers" });
    const presetSeg = h("div", { class: "spk-presets", role: "radiogroup", "aria-label": "Layout preset", "data-search": "speaker-presets" });
    const mappingNote = h("p", { class: "hint spk-mapping" });

    // Selected speaker panel.
    const selTitle = h("h2", { text: "Speaker" });
    const selSub = h("p", { class: "hint" });
    const numIn = (label, min, max, step, unit, key) => {
      const input = h("input", { type: "number", min, max, step, class: "spk-num", "aria-label": label });
      input.addEventListener("change", () => {
        const v = parseFloat(input.value);
        if (!Number.isFinite(v)) return;
        editSelected({ [key]: v }, true);
      });
      return { input, el: h("label", { class: "spk-field" }, h("span", { class: "field-label", text: label }), h("span", { class: "spk-num-wrap" }, input, h("span", { class: "spk-unit", text: unit }))) };
    };
    const azIn = numIn("Azimuth", -180, 180, 1, "°", "azimuth");
    const elIn = numIn("Elevation", -90, 90, 1, "°", "elevation");
    const distIn = numIn("Distance", 0.25, 20, 0.05, "m", "distance");
    const elSlider = h("input", { type: "range", class: "slider", min: -90, max: 90, step: 1, "aria-label": "Elevation" });
    elSlider.addEventListener("input", () => { setFill(elSlider); editSelected({ elevation: +elSlider.value }, false); });
    const gainSlider = h("input", { type: "range", class: "slider", min: -60, max: 12, step: 0.5, "aria-label": "Speaker gain" });
    const gainVal = h("span", { class: "value-pill" });
    gainSlider.addEventListener("input", () => { setFill(gainSlider); gainVal.textContent = fmt(+gainSlider.value, 1) + " dB"; editSelected({ gainDb: +gainSlider.value }, false); });
    const muteBtn = h("button", { class: "btn small", type: "button", "aria-pressed": "false", onclick: () => toggleFlag("mute") }, "Mute");
    const soloBtn = h("button", { class: "btn small", type: "button", "aria-pressed": "false", onclick: () => toggleFlag("solo") }, "Solo");
    const testBtn = h("button", { class: "btn small", type: "button", onclick: () => testSelected() }, "Test speaker");
    const removeBtn = h("button", { class: "btn small danger", type: "button", onclick: () => removeSelected() }, "Remove");
    const posFields = h("div", { class: "spk-fields" }, azIn.el, elIn.el, distIn.el);
    const elRow = h("div", { class: "row column spk-elrow" }, h("div", { class: "row-line" }, h("span", { class: "row-title", text: "Height" }), h("span", { class: "row-sub", text: "or Shift + drag in the view" })), elSlider);
    const gainRow = h("div", { class: "row column" }, h("div", { class: "row-line" }, h("span", { class: "row-title", text: "Gain" }), gainVal), gainSlider);
    const selBody = h("div", { class: "spk-selbody" }, posFields, elRow, gainRow, h("div", { class: "spk-actions" }, muteBtn, soloBtn, testBtn, removeBtn));
    const selNone = h("p", { class: "hint", text: "Select a speaker in the view or the list above (Tab, then arrow keys to move it)." });

    // Add speaker.
    const addSelect = h("select", { "aria-label": "Channel for the new speaker" });
    const addBtn = h("button", { class: "btn small", type: "button", onclick: () => addSpeaker() }, "Add speaker");
    const addRow = h("div", { class: "spk-add" }, h("div", { class: "select-wrap compact" }, addSelect), addBtn);

    // Distance model.
    const flagRow = (key, title, subText) => {
      const input = h("input", { type: "checkbox", "aria-label": title });
      input.addEventListener("change", () => sendFlags({ [key]: input.checked }));
      return { key, input, el: h("div", { class: "row" }, h("div", null, h("div", { class: "row-title", text: title }), h("div", { class: "row-sub", text: subText })), h("label", { class: "switch" }, input, h("span"))) };
    };
    const flags = [
      flagRow("airAbsorption", "Air absorption", "Distant speakers lose a little treble (approximate cue, about 0.1 dB per metre at 8 kHz beyond 2 m)."),
      flagRow("nearField", "Near-field level difference", "Speakers closer than 1 m get a larger difference between the ears (up to 6 dB, design choice)."),
      flagRow("propagationDelay", "Propagation delay", "Delays each speaker by its extra distance at 343 m/s. Adds latency, so off by default."),
    ];

    // Saved layouts.
    const saveName = h("input", { type: "text", class: "spk-text", maxlength: "40", placeholder: "Name this layout", "aria-label": "Name for the saved layout" });
    const saveBtn = h("button", { class: "btn small", type: "button", onclick: () => saveCurrent() }, "Save");
    const savedList = h("div", { class: "spk-saved" });

    const root = h("div", { class: "pg-speakers" },
      banner,
      h("section", { class: "card spk-hero", "data-search": "speaker-view" },
        h("div", { class: "card-head" },
          h("div", null, h("h2", { text: "3D speaker environment" }), h("p", { class: "hint", text: "Virtual speakers around you, as the engine renders them. Positive azimuth is to the right." })),
          h("div", { class: "spk-headright" }, previewBadge, presetSeg)),
        h("div", { class: "spk-stage" }, canvas, liveBadge, poseLine, emptyNote),
        chips,
        mappingNote),
      h("div", { class: "grid spk-grid" },
        h("section", { class: "card", "data-search": "speaker-edit" }, h("div", { class: "card-head" }, h("div", null, selTitle, selSub)), selNone, selBody, addRow),
        h("section", { class: "card", "data-search": "speaker-distance" }, h("div", { class: "card-head" }, h("h2", { text: "Distance model" })), flags.map((f) => f.el)),
        h("section", { class: "card", "data-search": "speaker-saved" },
          h("div", { class: "card-head" }, h("div", null, h("h2", { text: "Saved layouts" }), h("p", { class: "hint", text: "Kept on this PC by the app. Applying one changes only the speaker layout." }))),
          h("div", { class: "spk-saverow" }, saveName, saveBtn), savedList)));
    el.append(root);

    // ---------------------------------------------------------- model
    const isLfe = (ch) => ch === "LFE";
    const channelsKnown = () => (layout && Array.isArray(layout.channels) ? layout.channels : Object.keys(DEFAULT_AZ));
    const speakerOf = (list, ch) => list.find((s) => s.channel === ch);

    // The speakers as the engine stands: for Auto, positions come from the capture
    // device's channels (mapping, or the state's layout) and `speakers` holds only gain,
    // mute, solo and distance adjustments.
    function confirmedView() {
      if (!layout) return [];
      if (layout.preset !== "Auto") {
        return (layout.speakers || []).map((s) => ({ channel: s.channel, azimuth: s.azimuth, elevation: s.elevation, distance: s.distance, gainDb: s.gainDb, mute: !!s.mute, solo: !!s.solo }));
      }
      const known = channelsKnown();
      let base = (layout.mapping || []).filter((m) => known.includes(m.name)).map((m) => ({ channel: m.name, azimuth: m.azimuth, elevation: m.elevation, distance: m.distance }));
      if (!base.length) {
        const st = api.state();
        const l = st && st.layout;
        if (l && Array.isArray(l.names)) base = l.names.map((n, i) => ({ channel: n, azimuth: l.azimuth[i], elevation: 0, distance: layout.referenceDistance || 2 })).filter((s) => known.includes(s.channel));
      }
      return base.map((b) => {
        const adj = speakerOf(layout.speakers || [], b.channel);
        return { channel: b.channel, azimuth: b.azimuth, elevation: b.elevation || 0, distance: adj ? adj.distance : b.distance, gainDb: adj ? adj.gainDb : 0, mute: !!(adj && adj.mute), solo: !!(adj && adj.solo) };
      });
    }
    const current = () => pending || confirmedView();
    const clone = (list) => list.map((s) => Object.assign({}, s));
    const toWire = (list) => list.map((s) => ({ channel: s.channel, azimuth: round(s.azimuth, 2), elevation: round(s.elevation, 2), distance: round(s.distance, 3), gainDb: round(s.gainDb, 2), mute: !!s.mute, solo: !!s.solo }));

    function applyLayout(data) {
      if (!data || !Array.isArray(data.speakers)) return;
      layout = data;
      unsupported = false;
      if (selected && !speakerOf(confirmedView(), selected)) selected = null;
      renderAll();
    }

    let inflight = 0;
    async function request(cmd, args) {
      inflight++;
      try {
        return await api.request(cmd, args, 6000);
      } catch (e) {
        if (e && e.code === "unknown_command") {
          unsupported = true;
          renderAll();
        }
        throw e;
      } finally {
        inflight--;
      }
    }

    async function refresh() {
      try {
        applyLayout(await request("spatial.getLayout", {}));
      } catch (e) {
        if (!unsupported) showBanner(e && (e.code === "engine_down" || e.code === "timeout") ? "Waiting for the audio engine…" : "Could not read the speaker layout: " + errText(e), "warn");
      }
    }

    // Sends a layout change; the view follows the engine's reply.
    async function sendLayout(args) {
      const seq = ++sendSeq;
      try {
        const result = await request("spatial.setLayout", args);
        if (!alive) return;
        if (seq === sendSeq && !sendPendingSoon.pending()) pending = null;
        if (result && Array.isArray(result.speakers)) applyLayout(result);
        else refresh();
      } catch (e) {
        if (!alive) return;
        if (seq === sendSeq && !sendPendingSoon.pending()) pending = null;
        api.toast(unsupported ? "Speaker layouts need the Rust engine." : "The engine refused the layout: " + errText(e), "error");
        renderAll();
      }
    }
    const sendPendingSoon = debounce(() => {
      if (!pending || !layout) return;
      sendLayout(pendingArgs());
    }, 90);
    let pendingPreset = null;
    function pendingArgs() {
      return { preset: pendingPreset || layout.preset, speakers: toWire(pending) };
    }

    // Edits one speaker. Moving a speaker of the Auto layout starts a Custom layout from
    // the positions the engine uses now; the engine itself turns a moved preset into Custom.
    function editSpeaker(ch, patch, immediate) {
      if (!layout || unsupported) return;
      const list = clone(current());
      const s = speakerOf(list, ch);
      if (!s) return;
      if ("azimuth" in patch) patch.azimuth = wrapAz(patch.azimuth);
      if ("elevation" in patch) patch.elevation = clamp(patch.elevation, -90, 90);
      if ("distance" in patch) patch.distance = clamp(patch.distance, (layout.distanceRange || [0.25, 20])[0], (layout.distanceRange || [0.25, 20])[1]);
      if ("gainDb" in patch) patch.gainDb = clamp(patch.gainDb, (layout.gainRange || [-60, 12])[0], (layout.gainRange || [-60, 12])[1]);
      Object.assign(s, patch);
      const moves = "azimuth" in patch || "elevation" in patch;
      if (!pending) pendingPreset = null;
      if (layout.preset === "Auto" && moves) pendingPreset = "Custom";
      pending = list;
      renderLive();
      sendPendingSoon();
      if (immediate) sendPendingSoon.flush();
    }
    const editSelected = (patch, immediate) => { if (selected) editSpeaker(selected, patch, immediate); };
    function toggleFlag(key) {
      const s = selected && speakerOf(current(), selected);
      if (s) editSpeaker(selected, { [key]: !s[key] }, true);
    }

    function setPreset(name) {
      if (!layout || unsupported) return;
      sendPendingSoon.cancel();
      pending = null;
      if (name === "Custom") {
        const list = confirmedView();
        if (!list.length) { api.toast("There are no speakers to start a custom layout from yet: pick a preset first.", "error"); return; }
        sendLayout({ preset: "Custom", speakers: toWire(list) });
      } else {
        sendLayout({ preset: name });
      }
    }
    function sendFlags(patch) {
      if (!layout || unsupported) return;
      sendPendingSoon.flush();
      sendLayout(patch);
    }

    function addSpeaker() {
      const ch = addSelect.value;
      if (!ch || !layout) return;
      const list = clone(current());
      const top = TOP_CHANNELS.includes(ch);
      list.push({ channel: ch, azimuth: DEFAULT_AZ[ch] || 0, elevation: top ? 45 : 0, distance: layout.referenceDistance || 2, gainDb: 0, mute: false, solo: false });
      sendPendingSoon.cancel();
      pending = list;
      pendingPreset = "Custom";
      selected = ch;
      renderAll();
      sendLayout(pendingArgs());
    }
    function removeSelected() {
      if (!selected || !layout) return;
      const list = current().filter((s) => s.channel !== selected);
      if (!list.length) { api.toast("A layout needs at least one speaker.", "error"); return; }
      sendPendingSoon.cancel();
      pending = clone(list);
      pendingPreset = "Custom";
      selected = null;
      renderAll();
      sendLayout(pendingArgs());
    }

    async function testSelected() {
      if (!selected || unsupported) return;
      if (sendPendingSoon.pending()) sendPendingSoon.flush();
      try {
        const result = await request("spatial.testSpeaker", { channel: selected });
        if (result && Array.isArray(result.speakers)) applyLayout(result);
      } catch (e) {
        api.toast(errText(e), "error");
      }
    }

    function saveCurrent() {
      const name = saveName.value.trim();
      if (!name) { saveName.focus(); api.toast("Type a name for the layout first.", "error"); return; }
      if (!layout) return;
      const entry = { name, preset: layout.preset, speakers: toWire(layout.preset === "Auto" ? (layout.speakers || []) : layout.speakers), airAbsorption: !!layout.airAbsorption, nearField: !!layout.nearField, propagationDelay: !!layout.propagationDelay, savedAt: new Date().toISOString() };
      saved = saved.filter((s) => s.name.toLowerCase() !== name.toLowerCase()).concat([entry]);
      try {
        storeSaved(saved);
        saveName.value = "";
        api.toast(`Saved “${name}”.`);
      } catch (e) {
        api.toast("Could not save the layout: " + errText(e), "error");
      }
      renderSaved();
    }
    function applySaved(entry) {
      if (!layout || unsupported) return;
      sendPendingSoon.cancel();
      pending = null;
      const args = { preset: entry.preset, airAbsorption: !!entry.airAbsorption, nearField: !!entry.nearField, propagationDelay: !!entry.propagationDelay };
      if (entry.speakers.length || entry.preset === "Auto") args.speakers = entry.speakers;
      sendLayout(args);
    }
    async function deleteSaved(entry) {
      if (!(await confirmBox(root, "Delete saved layout?", `“${entry.name}” will be removed from this PC. The engine's current layout does not change.`, "Delete"))) return;
      saved = saved.filter((s) => s !== entry);
      try { storeSaved(saved); } catch (e) { api.toast(errText(e), "error"); }
      renderSaved();
    }

    // ------------------------------------------------------------- render
    function showBanner(text, kind) {
      banner.hidden = !text;
      banner.className = "banner " + (kind || "warn");
      banner.textContent = text || "";
    }

    function renderAll() {
      if (!alive) return;
      const st = api.state();
      if (unsupported || (st && st.engine === "classic")) {
        showBanner("The 3D speaker environment needs the Rust engine (Settings > Engine). The classic engine always uses the source's own layout.", "warn");
      } else if (!layout) {
        showBanner("Waiting for the audio engine…", "warn");
      } else {
        showBanner("");
      }
      renderPresets();
      renderChips();
      renderSelected();
      renderFlags();
      renderMapping();
      renderSaved();
      dirty = true;
    }

    // What changes while a speaker is edited (no rebuild of the saved list or banner).
    function renderLive() {
      renderPresets();
      renderChips();
      renderSelected();
      dirty = true;
    }

    function renderPresets() {
      const presets = (layout && layout.presets) || ["Auto", "Stereo", "Quadraphonic", "5.1", "7.1", "7.1.4", "Custom"];
      const active = pending && pendingPreset ? pendingPreset : layout && layout.preset;
      presetSeg.textContent = "";
      for (const p of presets) {
        const b = h("button", { type: "button", class: "spk-preset" + (p === active ? " active" : ""), role: "radio", "aria-checked": p === active ? "true" : "false", disabled: !layout || unsupported, onclick: () => setPreset(p) }, p);
        presetSeg.append(b);
      }
    }

    function renderChips() {
      const list = current();
      const focusedCh = document.activeElement && document.activeElement.dataset ? document.activeElement.dataset.ch : null;
      chips.textContent = "";
      for (const s of list) {
        const b = h("button", { type: "button", class: "spk-chip" + (s.channel === selected ? " sel" : "") + (s.mute ? " muted" : "") + (s.solo ? " solo" : ""), "data-ch": s.channel, "aria-pressed": s.channel === selected ? "true" : "false", "aria-label": `${s.channel}: azimuth ${fmt(s.azimuth, 0)} degrees, elevation ${fmt(s.elevation, 0)}, ${fmt(s.distance, 2)} metres${s.mute ? ", muted" : ""}${s.solo ? ", solo" : ""}` },
          h("span", { class: "spk-chip-dot" }), s.channel);
        b.addEventListener("click", () => { selected = s.channel; renderAll(); });
        b.addEventListener("focus", () => { if (selected !== s.channel) { selected = s.channel; renderSelected(); renderChipSel(); dirty = true; } });
        b.addEventListener("keydown", (e) => keyMove(e, s.channel));
        chips.append(b);
      }
      if (focusedCh) {
        const again = chips.querySelector(`[data-ch="${focusedCh}"]`);
        if (again) again.focus();
      }
      emptyNote.hidden = !!list.length || !layout;
      emptyNote.textContent = layout && layout.preset === "Auto"
        ? "Auto follows the capture device's channels, and none are known yet. Pick a preset to see and edit a layout."
        : "This layout has no speakers.";
    }
    function renderChipSel() {
      for (const b of chips.children) {
        const on = b.dataset.ch === selected;
        b.classList.toggle("sel", on);
        b.setAttribute("aria-pressed", on ? "true" : "false");
      }
    }

    function renderSelected() {
      const s = selected && speakerOf(current(), selected);
      selNone.hidden = !!s;
      selBody.hidden = !s;
      if (!s) {
        selTitle.textContent = "Speaker";
        selSub.textContent = "";
      } else {
        const lfe = isLfe(s.channel);
        selTitle.textContent = s.channel + (lfe ? " (subwoofer)" : "");
        selSub.textContent = lfe ? "The LFE channel is not placed in space; its gain, mute and solo apply." : layout.preset === "Auto" ? "Auto layout: moving it starts a Custom layout." : "";
        const set = (input, v) => { if (document.activeElement !== input) input.value = v; };
        set(azIn.input, fmt(s.azimuth, 1));
        set(elIn.input, fmt(s.elevation, 1));
        set(distIn.input, fmt(s.distance, 2));
        posFields.hidden = lfe;
        elRow.hidden = lfe;
        if (document.activeElement !== elSlider) { elSlider.value = s.elevation; setFill(elSlider); }
        if (document.activeElement !== gainSlider) { gainSlider.value = s.gainDb; setFill(gainSlider); }
        gainVal.textContent = fmt(s.gainDb, 1) + " dB";
        muteBtn.classList.toggle("on", s.mute);
        muteBtn.setAttribute("aria-pressed", s.mute ? "true" : "false");
        soloBtn.classList.toggle("on", s.solo);
        soloBtn.setAttribute("aria-pressed", s.solo ? "true" : "false");
        const testing = layout && layout.speakerTest === s.channel;
        testBtn.textContent = testing ? "Stop test" : "Test speaker";
        testBtn.classList.toggle("on", !!testing);
        removeBtn.disabled = current().length <= 1;
      }
      const used = new Set(current().map((x) => x.channel));
      const free = channelsKnown().filter((c) => !used.has(c));
      const keep = addSelect.value;
      addSelect.textContent = "";
      for (const c of free) addSelect.append(h("option", { value: c }, c));
      addSelect.value = free.includes(keep) ? keep : free[0] || "";
      addRow.hidden = !layout || !free.length || unsupported || (layout.preset === "Auto" && !current().length);
      for (const c of [azIn.input, elIn.input, distIn.input, elSlider, gainSlider, muteBtn, soloBtn, testBtn]) c.disabled = !layout || unsupported;
    }

    function renderFlags() {
      for (const f of flags) {
        f.input.checked = !!(layout && layout[f.key]);
        f.input.disabled = !layout || unsupported;
      }
    }

    function renderMapping() {
      if (!layout) { mappingNote.textContent = ""; return; }
      const map = layout.mapping || [];
      const parts = [];
      if (!map.length) parts.push("No capture device channels are known yet, so it is not shown which speakers the source feeds.");
      else {
        const silent = map.filter((m) => m.silent).map((m) => m.name);
        const fed = new Set(map.map((m) => m.name));
        const unused = current().filter((s) => !fed.has(s.channel) && !(layout.preset === "Auto")).map((s) => s.channel);
        parts.push(`The source has ${map.length} channel${map.length === 1 ? "" : "s"} (${map.map((m) => m.name).join(", ")}).`);
        if (silent.length) parts.push(`Silent with this layout: ${silent.join(", ")}.`);
        if (unused.length) parts.push(`Not fed by the source: ${unused.join(", ")}.`);
      }
      if (layout.speakerTest) parts.push(`Test sound playing from ${layout.speakerTest}.`);
      mappingNote.textContent = parts.join(" ");
    }

    function renderSaved() {
      savedList.textContent = "";
      if (!saved.length) { savedList.append(h("p", { class: "hint", text: "No saved layouts yet." })); return; }
      for (const s of saved) {
        savedList.append(h("div", { class: "spk-saved-item" },
          h("div", { class: "spk-saved-name" }, h("span", { class: "row-title", text: s.name }), h("span", { class: "row-sub", text: `${s.preset} · ${s.speakers.length} speaker${s.speakers.length === 1 ? "" : "s"}` })),
          h("button", { class: "btn small", type: "button", disabled: !layout || unsupported, onclick: () => applySaved(s) }, "Apply"),
          h("button", { class: "icon-btn", type: "button", "aria-label": `Delete ${s.name}`, title: "Delete", onclick: () => deleteSaved(s) },
            svgIcon("M4 7h16M9 7V5h6v2M7 7l1 12h8l1-12"))));
      }
    }
    function svgIcon(d) {
      const ns = "http://www.w3.org/2000/svg";
      const svg = document.createElementNS(ns, "svg");
      svg.setAttribute("viewBox", "0 0 24 24");
      const p = document.createElementNS(ns, "path");
      p.setAttribute("d", d);
      svg.append(p);
      return svg;
    }

    // ------------------------------------------------------ keyboard
    function keyMove(e, ch) {
      if (!layout || unsupported) return;
      const s = speakerOf(current(), ch);
      if (!s) return;
      const fine = e.shiftKey;
      let patch = null;
      const lfe = isLfe(ch);
      switch (e.key) {
        case "ArrowLeft": if (!lfe) patch = { azimuth: s.azimuth - (fine ? 1 : 5) }; break;
        case "ArrowRight": if (!lfe) patch = { azimuth: s.azimuth + (fine ? 1 : 5) }; break;
        case "ArrowUp": if (!lfe) patch = { distance: s.distance + (fine ? 0.05 : 0.25) }; break;
        case "ArrowDown": if (!lfe) patch = { distance: s.distance - (fine ? 0.05 : 0.25) }; break;
        case "PageUp": if (!lfe) patch = { elevation: s.elevation + (fine ? 1 : 5) }; break;
        case "PageDown": if (!lfe) patch = { elevation: s.elevation - (fine ? 1 : 5) }; break;
        case "m": case "M": patch = { mute: !s.mute }; break;
        case "s": case "S": patch = { solo: !s.solo }; break;
        case "t": case "T": selected = ch; testSelected(); e.preventDefault(); return;
        default: return;
      }
      e.preventDefault();
      if (patch) editSpeaker(ch, patch, false);
    }
    canvas.addEventListener("keydown", (e) => { if (selected) keyMove(e, selected); });

    // ------------------------------------------------------- 3D view
    let w = 0, hgt = 0, dpr = 1, dirty = true, raf = 0, lastT = 0;
    const camera = () => {
      const c = cam;
      const pos = add(c.target, [c.dist * Math.cos(c.phi) * Math.sin(c.theta), c.dist * Math.sin(c.phi), -c.dist * Math.cos(c.phi) * Math.cos(c.theta)]);
      const f = norm(sub(c.target, pos));
      const r = norm(cross([0, 1, 0], f));
      const u = cross(f, r);
      const F = Math.min(w, hgt) * 1.05;
      return { pos, f, r, u, F, cx: w / 2, cy: hgt / 2 };
    };
    const project = (C, p) => {
      const d = sub(p, C.pos);
      const z = dot(d, C.f);
      if (z < 0.05) return null;
      return { x: C.cx + (C.F * dot(d, C.r)) / z, y: C.cy - (C.F * dot(d, C.u)) / z, z, s: C.F / z };
    };
    // The point on the horizontal plane at height y under a screen point.
    const unprojectToPlane = (C, sx, sy, y) => {
      const dir = norm(add(add(mul(C.r, (sx - C.cx) / C.F), mul(C.u, -(sy - C.cy) / C.F)), C.f));
      if (Math.abs(dir[1]) < 1e-4) return null;
      const t = (y - C.pos[1]) / dir[1];
      if (t <= 0) return null;
      return add(C.pos, mul(dir, t));
    };

    function resize() {
      const rect = canvas.getBoundingClientRect();
      dpr = window.devicePixelRatio || 1;
      w = Math.max(1, rect.width);
      hgt = Math.max(1, rect.height);
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(hgt * dpr);
      dirty = true;
    }
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(resize) : null;
    if (ro) ro.observe(canvas);
    else { window.addEventListener("resize", resize); subs.push(() => window.removeEventListener("resize", resize)); }

    function polyline(C, pts, close) {
      let started = false;
      ctx.beginPath();
      for (const p of pts) {
        const q = project(C, p);
        if (!q) { started = false; continue; }
        if (!started) { ctx.moveTo(q.x, q.y); started = true; } else ctx.lineTo(q.x, q.y);
      }
      if (close && started) ctx.closePath();
    }
    const circle = (r, y, n = 96) => Array.from({ length: n + 1 }, (_, i) => [r * Math.sin((i / n) * Math.PI * 2), y, r * Math.cos((i / n) * Math.PI * 2)]);

    function draw() {
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, hgt);
      if (!layout) return;
      const C = camera();
      const list = current();
      const confirmed = confirmedView();
      const maxD = Math.max(4, ...list.map((s) => s.distance * Math.cos(rad(s.elevation))));
      const rings = [1, 2, 4, 8, 16].filter((r) => r <= maxD * 1.3 + 0.01);
      // Floor rings and spokes.
      ctx.lineWidth = 1;
      for (const r of rings) {
        polyline(C, circle(r, FLOOR_Y));
        ctx.strokeStyle = r === (layout.referenceDistance || 2) ? "rgba(96,165,250,0.22)" : "rgba(255,255,255,0.06)";
        ctx.stroke();
        const q = project(C, [r * 0.71, FLOOR_Y, -r * 0.71]);
        if (q) { ctx.fillStyle = "rgba(163,171,185,0.45)"; ctx.font = "10px Segoe UI, system-ui, sans-serif"; ctx.textAlign = "center"; ctx.fillText(r + " m", q.x, q.y); }
      }
      const outer = rings[rings.length - 1];
      for (let a = 0; a < 360; a += 30) {
        polyline(C, [[0.3 * Math.sin(rad(a)), FLOOR_Y, 0.3 * Math.cos(rad(a))], [outer * Math.sin(rad(a)), FLOOR_Y, outer * Math.cos(rad(a))]]);
        ctx.strokeStyle = a === 0 ? "rgba(94,234,212,0.22)" : "rgba(255,255,255,0.035)";
        ctx.stroke();
      }
      const front = project(C, [0, FLOOR_Y, outer + 0.5]);
      if (front) { ctx.fillStyle = "rgba(94,234,212,0.7)"; ctx.font = "600 11px Segoe UI, system-ui, sans-serif"; ctx.textAlign = "center"; ctx.fillText("FRONT", front.x, front.y); }
      // Ear-level reference ring.
      ctx.setLineDash([3, 6]);
      polyline(C, circle(layout.referenceDistance || 2, EAR_Y));
      ctx.strokeStyle = "rgba(255,255,255,0.07)";
      ctx.stroke();
      ctx.setLineDash([]);

      // Head facing on the floor.
      const yaw = rad(shownPose.yaw);
      const cone = [[0, FLOOR_Y, 0]];
      for (let i = -6; i <= 6; i++) cone.push([outer * 0.9 * Math.sin(yaw + i * 0.07), FLOOR_Y, outer * 0.9 * Math.cos(yaw + i * 0.07)]);
      polyline(C, cone, true);
      const tracked = status && status.running;
      ctx.fillStyle = tracked ? "rgba(94,234,212,0.07)" : "rgba(255,255,255,0.025)";
      ctx.fill();

      // Depth-sorted objects: speakers and the head.
      const items = [];
      for (const s of list) {
        if (isLfe(s.channel)) {
          items.push({ kind: "lfe", s, p: [0, FLOOR_Y + 0.15, 0.9] });
          continue;
        }
        items.push({ kind: "spk", s, p: polar(s.azimuth, s.elevation, s.distance) });
        const c = speakerOf(confirmed, s.channel);
        if (pending && c && (Math.abs(c.azimuth - s.azimuth) > 0.05 || Math.abs(c.elevation - s.elevation) > 0.05 || Math.abs(c.distance - s.distance) > 0.005)) {
          items.push({ kind: "ghost", s: c, p: polar(c.azimuth, c.elevation, c.distance) });
        }
      }
      items.push({ kind: "head", p: [0, 0, 0] });
      for (const it of items) it.q = project(C, it.p);
      items.sort((a, b) => (b.q ? b.q.z : 0) - (a.q ? a.q.z : 0));
      const fed = new Set((layout.mapping || []).map((m) => m.name));
      for (const it of items) {
        if (!it.q) continue;
        if (it.kind === "head") drawHead(C);
        else if (it.kind === "ghost") drawGhost(C, it);
        else drawSpeaker(C, it, fed);
      }
    }

    function drawGhost(C, it) {
      const r = clamp(SPEAKER_R * it.q.s, 4, 26);
      ctx.beginPath();
      ctx.arc(it.q.x, it.q.y, r, 0, Math.PI * 2);
      ctx.setLineDash([2, 3]);
      ctx.strokeStyle = "rgba(255,255,255,0.35)";
      ctx.stroke();
      ctx.setLineDash([]);
    }

    function drawSpeaker(C, it, fed) {
      const s = it.s, q = it.q;
      const lfe = it.kind === "lfe";
      const r = clamp((lfe ? 0.12 : SPEAKER_R) * q.s, 4, 28);
      const lvl = levels[s.channel] || 0;
      const sel = s.channel === selected;
      const testing = layout.speakerTest === s.channel;
      const unfed = fed.size > 0 && !fed.has(s.channel);
      const dim = s.mute || unfed;
      // Stem to the floor.
      if (!lfe) {
        const foot = project(C, [it.p[0], FLOOR_Y, it.p[2]]);
        if (foot) {
          ctx.beginPath();
          ctx.moveTo(q.x, q.y);
          ctx.lineTo(foot.x, foot.y);
          ctx.setLineDash([2, 4]);
          ctx.strokeStyle = "rgba(255,255,255,0.12)";
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.beginPath();
          ctx.ellipse(foot.x, foot.y, Math.max(2, r * 0.5), Math.max(1, r * 0.2), 0, 0, Math.PI * 2);
          ctx.fillStyle = "rgba(255,255,255,0.06)";
          ctx.fill();
        }
      }
      // Activity halo (measured channel peaks).
      if (lvl > 0.02 && !s.mute) {
        const R = r * (2 + lvl * 2.4);
        const g = ctx.createRadialGradient(q.x, q.y, r * 0.5, q.x, q.y, R);
        g.addColorStop(0, `rgba(94,234,212,${0.45 * lvl})`);
        g.addColorStop(1, "rgba(94,234,212,0)");
        ctx.fillStyle = g;
        ctx.beginPath();
        ctx.arc(q.x, q.y, R, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.globalAlpha = dim ? 0.45 : 1;
      ctx.beginPath();
      ctx.arc(q.x, q.y, r, 0, Math.PI * 2);
      const body = ctx.createRadialGradient(q.x - r * 0.3, q.y - r * 0.35, r * 0.1, q.x, q.y, r);
      body.addColorStop(0, "#2a3140");
      body.addColorStop(1, "#0d1016");
      ctx.fillStyle = body;
      ctx.fill();
      ctx.lineWidth = sel ? 2.2 : 1.4;
      ctx.strokeStyle = s.solo ? "#fbbf24" : sel ? "#5eead4" : lvl > 0.05 ? `rgba(96,165,250,${0.5 + 0.5 * lvl})` : "rgba(255,255,255,0.22)";
      ctx.stroke();
      if (testing) {
        const t = performance.now() / 1000;
        const k = reduceMotion() ? 0.5 : (t * 1.2) % 1;
        ctx.beginPath();
        ctx.arc(q.x, q.y, r * (1.2 + k * 1.3), 0, Math.PI * 2);
        ctx.strokeStyle = `rgba(167,139,250,${0.8 * (1 - k)})`;
        ctx.stroke();
        dirty = true;
      }
      if (s.mute) {
        ctx.beginPath();
        ctx.moveTo(q.x - r * 0.7, q.y + r * 0.7);
        ctx.lineTo(q.x + r * 0.7, q.y - r * 0.7);
        ctx.strokeStyle = "rgba(248,113,113,0.85)";
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
      ctx.fillStyle = sel ? "#e8fffb" : "rgba(238,241,246,0.85)";
      ctx.font = `600 ${clamp(r * 0.62, 8, 12)}px Segoe UI, system-ui, sans-serif`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(lfe ? "SUB" : s.channel, q.x, q.y + 0.5);
      ctx.textBaseline = "alphabetic";
    }

    function drawHead(C) {
      const y = rad(shownPose.yaw), p = rad(shownPose.pitch), ro = rad(shownPose.roll);
      // Head axes after yaw (about up), pitch (about the right axis) and roll (about front).
      let fwd = [Math.sin(y) * Math.cos(p), Math.sin(p), Math.cos(y) * Math.cos(p)];
      const right0 = [Math.cos(y), 0, -Math.sin(y)];
      const up0 = cross(fwd, right0);
      const right = add(mul(right0, Math.cos(ro)), mul(up0, -Math.sin(ro)));
      const up = cross(fwd, right);
      const c = project(C, [0, 0, 0]);
      if (!c) return;
      const r = HEAD_R * c.s;
      const tracked = status && status.running;
      const glow = ctx.createRadialGradient(c.x, c.y, r * 0.5, c.x, c.y, r * 3);
      glow.addColorStop(0, `rgba(96,165,250,${tracked ? 0.28 : 0.12})`);
      glow.addColorStop(1, "rgba(96,165,250,0)");
      ctx.fillStyle = glow;
      ctx.beginPath(); ctx.arc(c.x, c.y, r * 3, 0, Math.PI * 2); ctx.fill();
      // Ears (behind or in front of the head depending on the view).
      const ear = (side) => project(C, mul(right, side * HEAD_R * 1.05));
      const drawEar = (q) => {
        if (!q) return;
        ctx.beginPath();
        ctx.arc(q.x, q.y, Math.max(2.5, r * 0.36), 0, Math.PI * 2);
        ctx.fillStyle = "#151a22";
        ctx.fill();
        ctx.strokeStyle = tracked ? "#60a5fa" : "rgba(255,255,255,0.25)";
        ctx.lineWidth = 1.4;
        ctx.stroke();
      };
      const eL = ear(-1), eR = ear(1);
      const behind = (q) => q && q.z > c.z;
      [eL, eR].filter(behind).forEach(drawEar);
      ctx.beginPath();
      ctx.arc(c.x, c.y, r, 0, Math.PI * 2);
      const g = ctx.createRadialGradient(c.x - r * 0.3, c.y - r * 0.4, r * 0.1, c.x, c.y, r);
      g.addColorStop(0, "#2f3747");
      g.addColorStop(1, "#11151c");
      ctx.fillStyle = g;
      ctx.fill();
      ctx.strokeStyle = "rgba(255,255,255,0.16)";
      ctx.lineWidth = 1;
      ctx.stroke();
      [eL, eR].filter((q) => !behind(q)).forEach(drawEar);
      // Nose: the facing direction.
      const tip = project(C, mul(fwd, HEAD_R * 1.9));
      const b1 = project(C, add(mul(fwd, HEAD_R * 0.9), mul(right, HEAD_R * 0.28)));
      const b2 = project(C, add(mul(fwd, HEAD_R * 0.9), mul(right, -HEAD_R * 0.28)));
      if (tip && b1 && b2) {
        ctx.beginPath();
        ctx.moveTo(tip.x, tip.y); ctx.lineTo(b1.x, b1.y); ctx.lineTo(b2.x, b2.y); ctx.closePath();
        ctx.fillStyle = tracked ? "#5eead4" : "rgba(255,255,255,0.4)";
        ctx.fill();
      }
      // Up marker (shows roll and pitch).
      const top = project(C, mul(up, HEAD_R * 1.35));
      if (top) {
        ctx.beginPath(); ctx.moveTo(c.x, c.y); ctx.lineTo(top.x, top.y);
        ctx.strokeStyle = "rgba(167,139,250,0.5)"; ctx.stroke();
      }
    }

    function frame(t) {
      raf = 0;
      if (!alive || document.hidden) return;
      const dt = lastT ? Math.min(0.1, (t - lastT) / 1000) : 0.016;
      lastT = t;
      // Ease the drawn head toward the reported pose (instant with reduced motion).
      const k = reduceMotion() ? 1 : 1 - Math.exp(-dt / 0.06);
      for (const key of ["yaw", "pitch", "roll"]) {
        let d = pose[key] - shownPose[key];
        if (key === "yaw") d = wrapAz(d);
        if (Math.abs(d) > 0.01) { shownPose[key] += d * k; dirty = true; }
      }
      // Activity decays between status updates.
      for (const ch of Object.keys(levels)) {
        if (levels[ch] > 0.001) { levels[ch] *= Math.exp(-dt / 0.25); dirty = true; } else levels[ch] = 0;
      }
      if (dirty) { dirty = false; draw(); }
      raf = requestAnimationFrame(frame);
    }
    const start = () => { if (!raf && alive && !document.hidden) { lastT = 0; raf = requestAnimationFrame(frame); } };
    const onVisibility = () => { if (document.hidden) { if (raf) cancelAnimationFrame(raf); raf = 0; } else { dirty = true; start(); } };
    document.addEventListener("visibilitychange", onVisibility);
    subs.push(() => document.removeEventListener("visibilitychange", onVisibility));

    // Pointer: drag a speaker, or orbit the view.
    function hitSpeaker(sx, sy) {
      const C = camera();
      let best = null, bestD = Infinity;
      for (const s of current()) {
        if (isLfe(s.channel)) continue;
        const q = project(C, polar(s.azimuth, s.elevation, s.distance));
        if (!q) continue;
        const r = clamp(SPEAKER_R * q.s, 4, 28) + 6;
        const d = Math.hypot(q.x - sx, q.y - sy);
        if (d < r && d < bestD) { best = s; bestD = d; }
      }
      return best;
    }
    const local = (e) => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
    canvas.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      canvas.focus();
      const [x, y] = local(e);
      const s = layout && !unsupported ? hitSpeaker(x, y) : null;
      if (s) {
        selected = s.channel;
        renderChipSel();
        renderSelected();
        drag = { mode: e.shiftKey ? "height" : "move", ch: s.channel, x, y, el0: s.elevation, d0: s.distance };
      } else {
        drag = { mode: "orbit", x, y, theta: cam.theta, phi: cam.phi };
      }
      canvas.setPointerCapture(e.pointerId);
      dirty = true;
    });
    canvas.addEventListener("pointermove", (e) => {
      const [x, y] = local(e);
      if (!drag) {
        canvas.style.cursor = layout && hitSpeaker(x, y) ? "grab" : "default";
        return;
      }
      if (drag.mode === "orbit") {
        cam.theta = drag.theta - (x - drag.x) * 0.008;
        cam.phi = clamp(drag.phi + (y - drag.y) * 0.006, rad(8), rad(88));
        dirty = true;
      } else if (drag.mode === "height") {
        canvas.style.cursor = "ns-resize";
        editSpeaker(drag.ch, { elevation: round(drag.el0 - (y - drag.y) * 0.5, 1) }, false);
      } else {
        canvas.style.cursor = "grabbing";
        const s = speakerOf(current(), drag.ch);
        if (!s) return;
        const C = camera();
        const height = EAR_Y + s.distance * Math.sin(rad(s.elevation));
        const hit = unprojectToPlane(C, x, y, height);
        if (!hit) return;
        const horiz = Math.hypot(hit[0], hit[2]);
        const cosE = Math.max(0.05, Math.cos(rad(s.elevation)));
        editSpeaker(drag.ch, { azimuth: round((Math.atan2(hit[0], hit[2]) * 180) / Math.PI, 1), distance: round(horiz / cosE, 2) }, false);
      }
    });
    const endDrag = (e) => {
      if (!drag) return;
      if (drag.mode !== "orbit") sendPendingSoon.flush();
      drag = null;
      canvas.style.cursor = "default";
      try { canvas.releasePointerCapture(e.pointerId); } catch (err) { /* already released */ }
    };
    canvas.addEventListener("pointerup", endDrag);
    canvas.addEventListener("pointercancel", endDrag);
    canvas.addEventListener("wheel", (e) => {
      e.preventDefault();
      cam.dist = clamp(cam.dist * Math.exp(e.deltaY * 0.0012), 2.5, 60);
      dirty = true;
    }, { passive: false });
    canvas.addEventListener("dblclick", () => { cam.theta = rad(-18); cam.phi = rad(34); fitCamera(); dirty = true; });
    function fitCamera() {
      const maxD = Math.max(2, ...current().map((s) => s.distance));
      cam.dist = clamp(maxD * 3.6, 6, 60);
    }

    // --------------------------------------------------------- events
    function onStatus(s) {
      status = s;
      const running = !!(s && s.running);
      liveBadge.textContent = running ? (s.tracked ? "Live · head tracked" : "Live") : "Not playing";
      liveBadge.classList.toggle("live", running);
      pose = running ? { yaw: +s.yaw || 0, pitch: +s.pitch || 0, roll: +s.roll || 0 } : { yaw: 0, pitch: 0, roll: 0 };
      poseVals.forEach((span, i) => { span.textContent = running ? fmt([pose.yaw, pose.pitch, pose.roll][i], 0) + "°" : "–"; });
      if (running && Array.isArray(s.peaks)) {
        const map = layout && layout.mapping && layout.mapping.length === s.peaks.length ? layout.mapping.map((m) => m.name) : null;
        const st = api.state();
        const names = map || (st && st.layout && st.layout.names && st.layout.names.length === s.peaks.length ? st.layout.names : null);
        if (names) {
          s.peaks.forEach((p, i) => {
            const db = p > 0 ? 20 * Math.log10(p) : -120;
            const v = clamp((db + 54) / 54, 0, 1);
            if (v > (levels[names[i]] || 0)) levels[names[i]] = v;
          });
        }
      }
      dirty = true;
    }
    function onState(st) {
      if (!st) return;
      const sp = st.spatial;
      const sig = sp ? [sp.preset, sp.airAbsorption, sp.nearField, sp.propagationDelay].join("|") + "|" + st.engine + "|" + (st.layout ? st.layout.names.join(",") : "") : st.engine;
      if (layout && sp) {
        if (layout.speakerTest !== sp.speakerTest) { layout.speakerTest = sp.speakerTest; renderSelected(); renderMapping(); dirty = true; }
      }
      if (sig !== lastStateSig) {
        const first = !lastStateSig;
        lastStateSig = sig;
        if ((!first || !layout) && !pending && !sendSeqBusy()) refresh();
        renderAll();
      }
    }
    const sendSeqBusy = () => inflight > 0 || sendPendingSoon.pending();

    subs.push(api.on("status", onStatus));
    subs.push(api.on("state", onState));
    subs.push(api.on("spatial.layout", (d) => { if (!pending && !sendSeqBusy()) applyLayout(d); }));
    // Refusals of this page's own requests are shown from the reply; this is for others'.
    subs.push(api.on("spatial.error", (d) => { if (d && d.message && inflight === 0) api.toast(d.message, "error"); }));
    subs.push(api.on("profiles", () => { if (!pending) refresh(); }));

    renderAll();
    onStatus(null);
    refresh().then(() => { fitCamera(); dirty = true; });
    resize();
    start();

    return () => {
      alive = false;
      sendPendingSoon.flush();
      if (raf) cancelAnimationFrame(raf);
      raf = 0;
      if (ro) ro.disconnect();
      for (const t of timers) clearTimeout(t);
      for (const u of subs) { try { if (typeof u === "function") u(); } catch (e) { /* ignore */ } }
      root.remove();
    };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Speakers",
    search: [
      { label: "3D speaker environment", keywords: ["speakers", "layout", "3d", "surround", "position", "azimuth", "elevation"], anchor: "speaker-view" },
      { label: "Speaker layout presets", keywords: ["stereo", "quadraphonic", "5.1", "7.1", "7.1.4", "auto", "custom"], anchor: "speaker-presets" },
      { label: "Speaker gain, mute, solo and test", keywords: ["gain", "mute", "solo", "test speaker", "distance"], anchor: "speaker-edit" },
      { label: "Distance model", keywords: ["air absorption", "near field", "propagation delay"], anchor: "speaker-distance" },
      { label: "Saved speaker layouts", keywords: ["save layout", "custom layout", "restore"], anchor: "speaker-saved" },
    ],
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
  };
})();
