// Calibration page: the headphone correction for the connected Sony model (an imported
// correction file per model, applied as its own stage of the processing chain), and a
// guided listening test that compares installed ear profiles and suggests the one whose
// direction cues work best for the listener. The test does not measure the listener's
// ears or create a personal HRTF; the page says so. Trials are blind (the engine never
// tells the page which profile plays or where the target is until the results).
// Protocol: docs/calibration.md.
"use strict";

(() => {
  const TESTS = [
    ["frontBack", "Front and back"],
    ["elevation", "Up and down"],
    ["lateral", "Left and right"],
    ["distance", "Near and far"],
  ];
  const DISCLAIMER = "This test compares the ear profiles that are installed and suggests the one that worked best for you. It does not measure your ears or create a personal HRTF.";
  // Rough time per trial (listening, answering, the short restart): used only for the
  // estimate shown before starting.
  const EST_SECONDS_PER_TRIAL = 7;

  function h(tag, attrs, ...children) {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === undefined || v === null || v === false) continue;
      if (k === "class") e.className = v;
      else if (k === "text") e.textContent = v;
      else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
      else e.setAttribute(k, v === true ? "" : v);
    }
    for (const c of children.flat(Infinity)) if (c !== null && c !== undefined && c !== false) e.append(c.nodeType ? c : document.createTextNode(String(c)));
    return e;
  }
  const NS = "http://www.w3.org/2000/svg";
  function s(tag, attrs, ...children) {
    const e = document.createElementNS(NS, tag);
    for (const [k, v] of Object.entries(attrs || {})) if (v !== undefined && v !== null) e.setAttribute(k, v);
    for (const c of children) if (c) e.append(c.nodeType ? c : document.createTextNode(String(c)));
    return e;
  }

  let root = null;
  let api = null;
  let unsubs = [];
  let cal = null; // latest `calibration` event
  let busy = false;
  let view = "auto"; // "auto" follows the engine; "history" or "past" are local
  let history = null;
  let past = null; // a saved run's result being viewed: { runId, result }
  let trialUi = null; // updates the trial shown to match `answer`, keeping its elements
  let answer = { az: null, el: 0, distance: null, trial: -1 };
  const options = { mode: "top", picked: [], trials: 16, tests: TESTS.map((t) => t[0]) };
  let onVisibility = null;
  let stateKey = "";

  // Headphone correction (`correction` event and correction.* replies).
  const CORR_CAP = "calibration.headphoneCorrection";
  const MODES = [["unknown", "Not stated"], ["nc", "Noise cancelling on"], ["ambient", "Ambient sound on"], ["off", "Noise cancelling off"], ["wired", "Headphone cable"]];
  let corr = null; // latest correction state
  let corrUnsupported = false; // the engine answered unknown_command
  let corrBusy = false;
  let comparing = false; // this page turned A/B "without" on
  const corrForm = { path: "", mode: "unknown", source: "", error: "" };

  /** Why a path cannot be imported, or null (absolute, .txt, no "..", no network path). */
  function corrPathProblem(p) {
    const t = String(p || "").trim();
    if (!t) return "Enter the full path of the correction file (.txt).";
    if (/^\\\\|^\/\//.test(t)) return "Network and device paths cannot be used.";
    if (!/^[A-Za-z]:[\\/]/.test(t) && !t.startsWith("/")) return "Use a full path, such as C:\\Users\\you\\Downloads\\Sony WH-1000XM5 ParametricEQ.txt.";
    if (!/\.txt$/i.test(t)) return "The file name must end in .txt (ParametricEQ, FixedBandEQ or GraphicEQ text file).";
    if (/(^|[\\/])\.\.([\\/]|$)/.test(t)) return "The path cannot contain \u201c..\u201d.";
    return null;
  }

  /** The drop-down's options: automatic (naming what was detected), each model, none. */
  function corrChoices(c) {
    const d = c && c.detected;
    const auto = d ? "Automatic (" + d.model + ", from " + (d.from === "output" ? "the output device" : "the connected headphones") + ")" : "Automatic (no supported headphones detected)";
    return [["auto", auto]].concat(((c && c.models) || []).map((m) => [m.id, m.id])).concat([["none", "None (no correction)"]]);
  }

  /** An SVG path for a correction curve ([[Hz, dB], ...]) in a w x h box, 20 Hz..20 kHz
   *  on a log axis and +-range dB. */
  function curvePath(curve, w, hgt, range) {
    if (!Array.isArray(curve) || curve.length < 2) return "";
    const lx = (f) => (Math.log10(Math.max(20, Math.min(20000, f))) - Math.log10(20)) / 3 * w;
    const ly = (db) => hgt / 2 - (Math.max(-range, Math.min(range, db)) / range) * (hgt / 2);
    return curve.map((p, i) => (i ? "L" : "M") + lx(p[0]).toFixed(1) + " " + ly(p[1]).toFixed(1)).join(" ");
  }

  function corrSupported() {
    const st = api && api.state();
    if (corrUnsupported || (st && st.engine === "classic")) return false;
    const caps = api && api.capabilities ? api.capabilities() : [];
    return !caps.length || caps.includes(CORR_CAP);
  }

  async function corrRun(cmd, args, okText) {
    if (corrBusy) return null;
    corrBusy = true;
    render(true);
    try {
      const r = await api.request(cmd, args || {}, 15000);
      if (r && r.models) corr = r;
      if (okText) api.toast(okText, "ok");
      return r;
    } catch (e) {
      if (e && e.code === "unknown_command") corrUnsupported = true;
      else if (cmd === "correction.import") corrForm.error = errText(e);
      else api.toast(errText(e), "error");
      return null;
    } finally {
      corrBusy = false;
      render(true);
    }
  }

  function correctionCard() {
    const card = (body) => h("div", { class: "card pg-calib-hpc", style: "--i:0", "data-search": "hpc" },
      h("div", { class: "card-head" }, h("div", {}, h("h2", { text: "Headphone model" }),
        h("p", { class: "hint", text: "A correction that evens out your headphones' own frequency response, applied before Soundstage's limiters and separate from the Soundstage EQ." }))),
      body);
    if (!corrSupported()) {
      return card(h("div", { class: "callout warn", role: "note" },
        h("div", { class: "row-title", text: "Not available with the classic engine" }),
        h("div", { class: "row-sub", text: "Headphone correction runs in Soundstage's processing chain, which only the new engine has (Settings > Engine). The classic engine keeps your saved corrections but does not apply them." })));
    }
    if (!corr) return card(h("p", { class: "hint", text: "Waiting for the audio engine\u2026" }));
    const c = corr;
    const eff = c.effective;
    const info = (c.models || []).find((m) => m.id === eff) || null;
    const cur = info && info.correction;
    const disabled = corrBusy;
    const select = h("select", { "aria-label": "Headphone model", disabled,
      onchange: (e) => corrRun("correction.set", { choice: e.target.value }) },
    corrChoices(c).map(([v, label]) => h("option", { value: v, selected: v === c.model, text: label })));
    const detectedLine = c.detected
      ? "Detected: " + c.detected.model + " (" + (c.detected.from === "output" ? "Windows output \u201c" + c.detected.name + "\u201d" : "connected headphones") + ")."
      : "No WH-1000XM4, XM5 or XM6 detected in the output device or the connected headphones.";
    const rows = [
      h("div", { class: "pg-calib-hpc-model" },
        h("label", { class: "field" }, h("span", { class: "field-label", text: "Model in use" }), h("div", { class: "select-wrap" }, select)),
        h("p", { class: "hint", text: detectedLine + (c.manual ? " You chose the model by hand; choose Automatic to follow the headphones again." : "") })),
    ];
    if (!eff) {
      rows.push(h("p", { class: "hint", text: c.model === "none" ? "Correction is off." : "Choose a model to see and set its correction." }));
      return card(rows);
    }
    // what this build has for the model: never built-in data
    rows.push(h("div", { class: "callout pg-calib-hpc-source", role: "note" },
      h("div", { class: "row-title", text: "No shareable measurement for the " + eff }),
      h("div", { class: "row-sub", text: info ? info.note : "" }),
      info && info.published && info.published.length
        ? h("div", { class: "row-sub", text: "Published measurements of this model that were found (none may be included): " + info.published.join(", ") + "." })
        : null));
    if (cur) {
      const toggle = h("input", { type: "checkbox", checked: cur.enabled, disabled, "aria-label": "Apply the correction for the " + eff,
        onchange: (e) => corrRun("correction.set", { model: eff, enabled: e.target.checked }) });
      const facts = [
        ["File", cur.name],
        ["Format", cur.format + (cur.format === "GraphicEQ" ? " (" + cur.points + " points, fitted with " + cur.bands + " filters" + (cur.fitErrorDb !== null && cur.fitErrorDb !== undefined ? ", largest difference " + cur.fitErrorDb.toFixed(1) + " dB" : "") + ")" : " (" + cur.filters.length + " filters)")],
        ["Preamp", (cur.appliedPreampDb).toFixed(1) + " dB" + (cur.appliedPreampDb < cur.preampDb - 0.05 ? " (the file asks for " + cur.preampDb.toFixed(1) + " dB; more headroom keeps its " + cur.maxBoostDb.toFixed(1) + " dB boost from clipping)" : "")],
        ["Measured in", cur.measuredModeLabel],
        ["Source", cur.source || "not given (the file's own licence applies; it is yours to keep, not shared)"],
        ["Imported", cur.importedAt ? new Date(cur.importedAt * 1000).toLocaleString() : "\u2013"],
      ];
      const W = 320, H = 90, R = 12;
      const graph = s("svg", { viewBox: "0 0 " + W + " " + H, class: "pg-calib-hpc-graph", role: "img", "aria-label": "Correction curve for the " + eff + ", 20 Hz to 20 kHz, plus and minus " + R + " dB" },
        s("line", { x1: 0, y1: H / 2, x2: W, y2: H / 2, class: "zero" }),
        ...[100, 1000, 10000].map((f) => s("line", { x1: ((Math.log10(f) - Math.log10(20)) / 3 * W).toFixed(1), y1: 0, x2: ((Math.log10(f) - Math.log10(20)) / 3 * W).toFixed(1), y2: H, class: "grid" })),
        s("path", { d: curvePath(cur.curve, W, H, R), class: "curve" + (cur.enabled ? "" : " off") }));
      rows.push(
        h("div", { class: "row" },
          h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Apply the correction" }),
            h("div", { class: "row-sub", text: c.active ? "Applied now." : c.defaultsOn ? "Kept, not applied: Soundstage defaults are on." : !c.processingEnabled ? "Soundstage processing is off, so nothing is applied." : c.compare ? "Comparing: playing without it." : cur.enabled ? "On." : "Off." })),
          h("label", { class: "switch" }, toggle, h("span"))),
        h("div", { class: "pg-calib-hpc-detail" },
          h("dl", { class: "pg-calib-hpc-facts" }, facts.map(([k, v]) => [h("dt", { text: k }), h("dd", { text: v })])),
          graph),
        h("div", { class: "pg-calib-hpc-ab" },
          h("span", { class: "field-label", text: "Quick A/B" }),
          h("div", { class: "segmented two small", role: "radiogroup", "aria-label": "Compare with and without the correction" },
            h("button", { role: "radio", "aria-checked": String(!c.compare), class: !c.compare ? "on" : "", disabled: disabled || !cur.enabled,
              onclick: () => { comparing = false; corrRun("correction.compare", { on: false }); }, text: "A: corrected" }),
            h("button", { role: "radio", "aria-checked": String(!!c.compare), class: c.compare ? "on" : "", disabled: disabled || !cur.enabled,
              onclick: () => { comparing = true; corrRun("correction.compare", { on: true }); }, text: "B: without" })),
          h("span", { class: "hint", text: "Switches instantly (20 ms crossfade) while audio plays. Not saved." })),
        h("label", { class: "field" }, h("span", { class: "field-label", text: "Measured in (from the source)" }),
          h("div", { class: "select-wrap" }, h("select", { "aria-label": "Mode the correction was measured in", disabled,
            onchange: (e) => corrRun("correction.set", { model: eff, measuredMode: e.target.value }) },
          MODES.map(([v, label]) => h("option", { value: v, selected: v === cur.measuredMode, text: label }))))),
      );
    }
    (c.notes || []).forEach((n) => rows.push(h("div", { class: "callout warn", role: "note", text: n })));
    // import
    const pathIn = h("input", { type: "text", class: "text-input", value: corrForm.path, "aria-label": "Correction file path", placeholder: "C:\\Users\\you\\Downloads\\" + "Sony " + eff + " ParametricEQ.txt", spellcheck: "false",
      oninput: (e) => { corrForm.path = e.target.value; corrForm.error = ""; errLine.textContent = ""; } });
    const sourceIn = h("input", { type: "text", class: "text-input", value: corrForm.source, maxlength: "80", "aria-label": "Where the file came from (optional)", placeholder: "Where it came from (optional)",
      oninput: (e) => { corrForm.source = e.target.value; } });
    const errLine = h("p", { class: "hint pg-calib-hpc-err", role: "alert", text: corrForm.error });
    const doImport = async () => {
      const path = api.cleanPath ? api.cleanPath(corrForm.path) : corrForm.path.trim();
      const problem = corrPathProblem(path);
      if (problem) { corrForm.error = problem; render(true); return; }
      const args = { model: eff, path, measuredMode: corrForm.mode };
      if (corrForm.source.trim()) args.source = corrForm.source.trim();
      const r = await corrRun("correction.import", args, "Imported the correction for the " + eff + ".");
      if (r) { corrForm.path = ""; corrForm.source = ""; corrForm.error = ""; render(true); }
    };
    rows.push(h("div", { class: "pg-calib-hpc-import" },
      h("div", { class: "row-title", text: cur ? "Replace with another file" : "Import a correction file" }),
      h("p", { class: "hint", text: "A ParametricEQ, FixedBandEQ or GraphicEQ text file (the formats AutoEq publishes and Equalizer APO reads), up to 64 KB, that you obtained yourself. Soundstage checks every line and refuses anything it does not understand." }),
      h("div", { class: "pg-calib-hpc-row" }, pathIn,
        h("div", { class: "select-wrap" }, h("select", { "aria-label": "Mode the file was measured in", onchange: (e) => { corrForm.mode = e.target.value; } },
          MODES.map(([v, label]) => h("option", { value: v, selected: v === corrForm.mode, text: label }))))),
      h("div", { class: "pg-calib-hpc-row" }, sourceIn,
        h("button", { class: "btn primary", disabled, onclick: doImport, text: "Import" }),
        cur ? h("button", { class: "btn ghost", disabled, onclick: () => { if (window.confirm("Remove the correction for the " + eff + "?")) corrRun("correction.clear", { model: eff }, "Removed the correction for the " + eff + "."); }, text: "Remove" }) : null),
      errLine,
      h("p", { class: "hint", text: "No file? Shape the sound by hand with the Soundstage EQ; it applies on top of any correction." }),
      h("button", { class: "btn small", onclick: () => api.navigate && api.navigate("eq"), text: "Open the Soundstage EQ" })));
    return card(rows);
  }

  const errText = (e) => (e && e.message) || String(e);
  const wrapAz = (a) => ((((a + 180) % 360) + 360) % 360) - 180;
  const fmt = (v, digits, unit) => (v === null || v === undefined ? "–" : v.toFixed(digits) + (unit || ""));
  const pct = (r) => (r && r.rate !== null && r.rate !== undefined ? Math.round(r.rate * 100) + "% of " + r.total : "–");

  function profiles() {
    const st = api && api.state();
    return (st && st.earProfiles) || [];
  }
  function profileName(id) {
    const p = profiles().find((x) => x.id === id);
    return p ? p.name : id;
  }

  async function run(cmd, args) {
    if (busy) return null;
    busy = true;
    render();
    try {
      return await api.request(cmd, args || {}, 20000);
    } catch (e) {
      api.toast(errText(e), "error");
      return null;
    } finally {
      busy = false;
      render();
    }
  }

  // ---------------------------------------------------------------- intro

  // Mirror of the Sound card's "Use Soundstage defaults" switch (use-defaults.js), so the
  // way back to plain defaults is next to the corrections and profiles it stands in for.
  function defaultsCard() {
    const U = window.UseDefaults;
    const ud = U && api ? U.info(api.state()) : null;
    if (!ud) return null;
    const toggle = h("input", { type: "checkbox", checked: !!ud.enabled, "aria-label": "Use Soundstage defaults",
      onchange: (e) => U.set(api, e.target.checked).catch(() => render(true)) });
    return h("div", { class: "card pg-calib-defaults", style: "--i:0", "data-search": "defaults" },
      h("div", { class: "row" },
        h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Use Soundstage defaults" }), h("div", { class: "row-sub", text: U.summary(ud) })),
        h("label", { class: "switch" }, toggle, h("span"))),
      ud.enabled ? h("div", { class: "callout defaults-note", role: "note", text: U.pageNote(ud, "calibration") }) : null);
  }

  function introView() {
    const list = profiles();
    const current = api.state() && api.state().settings ? api.state().settings.earProfile : null;
    // "Top 4" is worked out here with the engine's rule (ear-groups.js mirrors
    // calibration::default_profiles) and sent, so the test compares what the page shows.
    const top = EarGroups.topPick(list, current, 4);
    const chosen = options.mode === "top" ? top : options.picked;
    const count = chosen.length;
    const trials = count * options.trials;
    const minutes = Math.max(1, Math.round((trials * EST_SECONDS_PER_TRIAL) / 60));

    const profileRow = (p) => {
      const checked = options.picked.includes(p.id);
      return h("label", { class: "pg-calib-check" },
        h("input", {
          type: "checkbox", checked, disabled: !checked && options.picked.length >= 6,
          onchange: (e) => {
            options.picked = e.target.checked ? options.picked.concat(p.id) : options.picked.filter((x) => x !== p.id);
            render();
          },
        }),
        h("span", { text: p.name + (p.id === current ? " (current)" : "") }));
    };
    const byId = (id) => list.find((p) => p.id === id);
    const profileRows = options.mode === "top"
      ? h("ol", { class: "pg-calib-top" }, top.map((id) => h("li", { text: (byId(id) ? byId(id).name : id) + (id === current ? " (current)" : "") })))
      : EarGroups.group(list).map((g) => h("div", { class: "pg-calib-group" },
        h("div", { class: "pg-calib-grouplabel", text: g.label }),
        h("div", { class: "pg-calib-profiles" }, g.items.map(profileRow))));
    const start = async () => {
      const args = { trials: options.trials, tests: options.tests };
      if (chosen.length) args.profiles = chosen;
      view = "auto";
      past = null;
      await run("calib.start", args);
    };
    return [
      defaultsCard(),
      correctionCard(),
      h("div", { class: "card pg-calib-honest", style: "--i:1", "data-search": "calib" },
        h("div", { class: "card-head" }, h("h2", { text: "What this test does" })),
        h("p", { class: "hint", text: DISCLAIMER }),
        h("ul", { class: "pg-calib-steps" },
          h("li", { text: "Sit somewhere quiet, keep your head still and set a comfortable volume. Head tracking is off during the test." }),
          h("li", { text: "Short noise bursts play from one direction. Click where you heard them, set the height, then submit." }),
          h("li", { text: "Each profile plays in its own block, in random order, without telling you which one it is." }),
          h("li", { text: "A profile is only recommended when the answers clearly favour it; otherwise the result asks for more trials." }))),
      h("div", { class: "card", style: "--i:2" },
        h("div", { class: "card-head" }, h("h2", { text: "Set up the test" })),
        h("div", { class: "segmented two small pg-calib-seg", role: "radiogroup", "aria-label": "Which profiles to compare" },
          h("button", { role: "radio", "aria-checked": String(options.mode === "top"), class: options.mode === "top" ? "on" : "", onclick: () => { options.mode = "top"; render(); }, text: "Top 4" }),
          h("button", { role: "radio", "aria-checked": String(options.mode === "pick"), class: options.mode === "pick" ? "on" : "", onclick: () => { options.mode = "pick"; if (!options.picked.length && current) options.picked = [current]; render(); }, text: "Choose profiles" })),
        h("p", { class: "hint", text: options.mode === "top" ? "Your current profile and the recommended dummy heads (one of each model), up to 4. To try listeners or other ears, choose profiles instead." : "Pick 2 to 6 profiles to compare (1 gives scores but no recommendation). A useful set: the best of a Top 4 run plus a few from one dataset." }),
        list.length ? h("div", { class: "pg-calib-pick" }, profileRows) : h("p", { class: "hint", text: "Waiting for the engine's list of ear profiles…" }),
        h("div", { class: "pg-calib-options" },
          h("label", { class: "field" }, h("span", { class: "field-label", text: "Trials per profile" }),
            h("div", { class: "select-wrap" }, h("select", { "aria-label": "Trials per profile", onchange: (e) => { options.trials = Number(e.target.value); render(); } },
              [8, 12, 16, 24, 32].map((n) => h("option", { value: String(n), selected: n === options.trials, text: String(n) }))))),
          h("fieldset", { class: "pg-calib-tests" }, h("legend", { class: "field-label", text: "Tests" }),
            TESTS.map(([id, label]) => h("label", { class: "pg-calib-check" },
              h("input", { type: "checkbox", checked: options.tests.includes(id), onchange: (e) => { options.tests = e.target.checked ? options.tests.concat(id) : options.tests.filter((x) => x !== id); render(); } }),
              h("span", { text: label }))))),
        h("div", { class: "pg-calib-start" },
          h("span", { class: "hint", text: count ? trials + " trials, about " + minutes + " min (estimate)" : "Choose at least one profile." }),
          h("button", { class: "btn primary", disabled: busy || !count || !options.tests.length || !api.state(), onclick: start, text: "Start the test" }))),
    ];
  }

  // ---------------------------------------------------------------- trial

  // The answer changes without a full render: replacing the slider or the circle would end
  // the drag that is changing it.
  function picker() {
    const R = 100;
    const svg = s("svg", { viewBox: "-130 -130 260 260", class: "pg-calib-picker", role: "slider", tabindex: "0", "aria-label": "Direction you heard: azimuth", "aria-valuemin": "-180", "aria-valuemax": "180" });
    svg.append(
      s("circle", { cx: 0, cy: 0, r: R, class: "ring" }),
      s("circle", { cx: 0, cy: 0, r: R * 0.5, class: "ring faint" }),
      s("line", { x1: 0, y1: -R, x2: 0, y2: R, class: "axis" }),
      s("line", { x1: -R, y1: 0, x2: R, y2: 0, class: "axis" }),
      s("text", { x: 0, y: -R - 12, class: "lbl" }, "Front"),
      s("text", { x: 0, y: R + 20, class: "lbl" }, "Back"),
      s("text", { x: -R - 18, y: 4, class: "lbl" }, "L"),
      s("text", { x: R + 18, y: 4, class: "lbl" }, "R"),
      // the head, nose up
      s("path", { d: "M -7 -25 L 0 -36 L 7 -25", class: "nose" }),
      s("circle", { cx: 0, cy: 0, r: 26, class: "head" }),
      s("ellipse", { cx: -27, cy: 0, rx: 4, ry: 8, class: "head" }),
      s("ellipse", { cx: 27, cy: 0, rx: 4, ry: 8, class: "head" }),
    );
    const mark = s("g");
    svg.append(mark);
    const update = () => {
      svg.setAttribute("aria-valuenow", answer.az === null ? "0" : String(Math.round(answer.az)));
      svg.setAttribute("aria-valuetext", answer.az === null ? "not chosen" : describeAz(answer.az));
      if (answer.az === null) { mark.replaceChildren(); return; }
      const r = R * Math.cos((answer.el * Math.PI) / 180);
      const a = (answer.az * Math.PI) / 180;
      const x = r * Math.sin(a), y = -r * Math.cos(a);
      mark.replaceChildren(s("line", { x1: 0, y1: 0, x2: x.toFixed(1), y2: y.toFixed(1), class: "ray" }), s("circle", { cx: x.toFixed(1), cy: y.toFixed(1), r: 9, class: "mark" + (answer.el < 0 ? " below" : "") }));
    };
    const setFromEvent = (ev) => {
      const pt = svg.getBoundingClientRect();
      const x = ((ev.clientX - pt.left) / pt.width) * 260 - 130;
      const y = ((ev.clientY - pt.top) / pt.height) * 260 - 130;
      if (Math.hypot(x, y) < 6) return;
      answer.az = Math.round((Math.atan2(x, -y) * 180) / Math.PI);
      trialUi();
    };
    let dragging = false;
    svg.addEventListener("pointerdown", (ev) => { dragging = true; svg.setPointerCapture(ev.pointerId); setFromEvent(ev); });
    svg.addEventListener("pointermove", (ev) => { if (dragging) setFromEvent(ev); });
    svg.addEventListener("pointerup", () => { dragging = false; });
    svg.addEventListener("pointercancel", () => { dragging = false; });
    svg.addEventListener("keydown", (ev) => {
      const step = ev.shiftKey ? 15 : 5;
      if (ev.key === "ArrowLeft" || ev.key === "ArrowDown") { answer.az = wrapAz((answer.az || 0) - step); ev.preventDefault(); trialUi(); }
      else if (ev.key === "ArrowRight" || ev.key === "ArrowUp") { answer.az = wrapAz((answer.az || 0) + step); ev.preventDefault(); trialUi(); }
    });
    return { svg, update };
  }

  function describeAz(az) {
    const a = Math.round(az);
    if (a === 0) return "straight ahead";
    if (Math.abs(a) === 180) return "straight behind";
    const side = a > 0 ? "right" : "left";
    const m = Math.abs(a);
    return m + "° " + side + (m < 90 ? ", in front" : m > 90 ? ", behind" : "");
  }
  function describeEl(el) {
    return el === 0 ? "level" : Math.abs(el) + "° " + (el > 0 ? "up" : "down");
  }

  function trialView() {
    const c = cal;
    if (answer.trial !== c.trial) answer = { az: null, el: 0, distance: null, trial: c.trial };
    const total = c.total || 1;
    const done = c.trial || 0;
    const playing = c.phase === "playing";
    const needsDistance = !!c.asksDistance;
    const ready = () => answer.az !== null && (!needsDistance || !!answer.distance);
    const submit = async () => {
      if (!ready()) return;
      const args = { trial: c.trial, azimuth: answer.az, elevation: answer.el };
      if (needsDistance) args.distanceBin = answer.distance;
      const ok = await run("calib.answer", args);
      if (ok) await run("calib.next");
    };
    const elev = h("input", {
      type: "range", class: "slider", min: "-45", max: "90", step: "5", value: String(answer.el), "aria-label": "Height you heard, degrees",
      oninput: (e) => { answer.el = Number(e.target.value); trialUi(); },
    });
    const circle = picker();
    const dirText = h("span", { class: "v" });
    const heightText = h("span", { class: "v" });
    const heightPill = h("div", { class: "value-pill" });
    const flip = h("button", { class: "btn small", onclick: () => { answer.az = wrapAz(180 - answer.az); trialUi(); }, text: "Flip front / back" });
    const distance = ["near", "far"].map((d) => h("button", { role: "radio", onclick: () => { answer.distance = d; trialUi(); }, text: d === "near" ? "Near" : "Far" }));
    const submitBtn = h("button", { class: "btn primary", onclick: submit, text: "Submit and continue" });
    trialUi = () => {
      circle.update();
      dirText.textContent = answer.az === null ? "click the circle" : describeAz(answer.az);
      heightText.textContent = heightPill.textContent = describeEl(answer.el);
      elev.setAttribute("aria-valuetext", describeEl(answer.el));
      elev.style.setProperty("--p", (((answer.el + 45) / 135) * 100).toFixed(1) + "%");
      flip.disabled = answer.az === null;
      distance.forEach((b, i) => {
        const on = answer.distance === ["near", "far"][i];
        b.classList.toggle("on", on);
        b.setAttribute("aria-checked", String(on));
      });
      submitBtn.disabled = busy || !ready();
    };
    trialUi();
    return [
      h("div", { class: "card pg-calib-trial", style: "--i:0" },
        h("div", { class: "card-head" },
          h("h2", { text: "Trial " + (done + 1) + " of " + total }),
          h("span", { class: "chip", text: "Block " + ((c.block || 0) + 1) + " of " + (c.blocks || 1) })),
        h("div", { class: "pg-calib-progress", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": String(total), "aria-valuenow": String(done) },
          h("i", { style: "transform:scaleX(" + (done / total).toFixed(4) + ")" })),
        h("div", { class: "pg-calib-listen" + (playing ? " playing" : "") },
          h("span", { class: "pg-calib-dot", "aria-hidden": "true" }),
          h("span", { text: playing ? "Listening… the bursts repeat until you answer." : c.currentAnswered ? "Answer recorded." : "Not playing. Press Play to hear this trial." })),
        h("div", { class: "pg-calib-answer" },
          h("div", { class: "pg-calib-picker-wrap" }, circle.svg),
          h("div", { class: "pg-calib-controls" },
            h("div", { class: "pg-calib-readout" },
              h("div", {}, h("span", { class: "k", text: "Direction" }), dirText),
              h("div", {}, h("span", { class: "k", text: "Height" }), heightText)),
            flip,
            h("div", { class: "row column" }, h("div", { class: "row-line" }, h("div", { class: "row-title", text: "Height" }), heightPill), elev),
            needsDistance
              ? h("div", { class: "pg-calib-distance" },
                  h("span", { class: "field-label", text: "Did it sound near or far?" }),
                  h("div", { class: "segmented two small", role: "radiogroup", "aria-label": "Distance" },
                    distance))
              : null)),
        h("div", { class: "pg-calib-buttons" },
          h("button", { class: "btn ghost", disabled: busy, onclick: () => { if (window.confirm("Stop the test? Answers so far are saved to the history.")) run("calib.stop"); }, text: "Stop test" }),
          h("span", { class: "spacer" }),
          h("button", { class: "btn", disabled: busy, onclick: () => run("calib.replay"), text: playing ? "Restart sound" : "Play" }),
          h("button", { class: "btn", disabled: busy, title: "Skip this trial (it will not count)", onclick: () => run("calib.next"), text: "Skip" }),
          submitBtn)),
    ];
  }

  // -------------------------------------------------------------- results

  function resultView(result, runId) {
    const rec = result.recommendation || {};
    const rows = (result.profiles || []).slice().sort((a, b) => (b.score || -1) - (a.score || -1));
    const nameOf = (id) => ((result.profiles || []).find((p) => p.profile === id) || {}).name || profileName(id);
    const apply = async (id) => {
      if (!window.confirm("Switch your ear profile to \u201c" + nameOf(id) + "\u201d?")) return;
      const args = { profile: id };
      if (runId) args.runId = runId;
      const r = await run("calib.apply", args);
      if (r) api.toast("Ear profile set to " + r.name, "ok");
    };
    const currentId = api.state() && api.state().settings ? api.state().settings.earProfile : null;
    const recBox = rec.profile
      ? h("div", { class: "callout pg-calib-rec" },
          h("div", { class: "row-title", text: "Recommended: " + nameOf(rec.profile) }),
          h("div", { class: "row-sub", text: rec.message }),
          rec.profile === currentId ? h("span", { class: "chip ok", text: "Already in use" }) : h("button", { class: "btn primary small", disabled: busy, onclick: () => apply(rec.profile), text: "Use this profile" }))
      : h("div", { class: "callout warn pg-calib-rec" },
          h("div", { class: "row-title", text: "No recommendation yet" }),
          h("div", { class: "row-sub", text: rec.message || "Not enough evidence; run more trials." }),
          rec.leader ? h("div", { class: "row-sub", text: "Leading so far: " + nameOf(rec.leader) + " (not a recommendation)." }) : null);
    const table = h("table", { class: "pg-calib-table" },
      h("thead", {}, h("tr", {}, ["Profile", "Score (90% range)", "Mean error", "Front/back mix-ups", "Up/down mix-ups", "Left/right error", "Near/far right", "Repeat spread"].map((t) => h("th", { scope: "col", text: t })))),
      h("tbody", {}, rows.map((p) => h("tr", { class: p.profile === rec.profile ? "best" : "" },
        h("td", { text: p.name || profileName(p.profile) }),
        h("td", { text: p.score === null ? "no answers" : p.score.toFixed(0) + (p.scoreCi90 ? "  (" + p.scoreCi90[0].toFixed(0) + "–" + p.scoreCi90[1].toFixed(0) + ")" : "") }),
        h("td", { text: fmt(p.meanAngularErrorDeg, 0, "°") }),
        h("td", { text: pct(p.frontBackConfusion) }),
        h("td", { text: pct(p.upDownConfusion) }),
        h("td", { text: fmt(p.meanLateralErrorDeg, 0, "°") }),
        h("td", { text: pct(p.distanceCorrect) }),
        h("td", { text: fmt(p.consistencyDeg, 0, "°") })))));
    return [
      h("div", { class: "card", style: "--i:0" },
        h("div", { class: "card-head" }, h("h2", { text: runId ? "Saved result" : "Result" }), h("span", { class: "chip", text: result.answered + " of " + result.trials + " trials answered" })),
        recBox,
        h("div", { class: "pg-calib-table-wrap" }, table),
        h("p", { class: "hint", text: "Score: 100 means every answer hit the target; front/back and up/down mix-ups are answers at the mirror image. Ranges are 90% bootstrap ranges over your answers. Each profile needs at least " + (result.minTrialsPerProfile || 8) + " answered trials before one is recommended." }),
        h("p", { class: "hint pg-calib-honest-line", text: result.disclaimer || DISCLAIMER }),
        h("div", { class: "pg-calib-buttons" },
          h("button", { class: "btn", onclick: () => { past = null; view = "history"; loadHistory(); }, text: "History" }),
          h("span", { class: "spacer" }),
          h("button", { class: "btn primary", disabled: busy, onclick: () => { past = null; view = "intro"; render(); }, text: "New test" }))),
    ];
  }

  // -------------------------------------------------------------- history

  async function loadHistory() {
    const r = await run("calib.history");
    history = r ? r.history || [] : [];
    render();
  }

  function historyView() {
    const items = history || [];
    const open = async (id) => {
      const r = await run("calib.result", { runId: id });
      if (r) { past = { runId: id, result: r }; view = "past"; render(); }
    };
    return [
      h("div", { class: "card", style: "--i:0" },
        h("div", { class: "card-head" }, h("h2", { text: "Earlier tests" }), h("button", { class: "btn small", onclick: () => { view = "intro"; render(); }, text: "Back" })),
        history === null ? h("p", { class: "hint", text: "Loading…" }) : items.length === 0 ? h("p", { class: "hint", text: "No saved tests yet." }) : null,
        h("div", { class: "pg-calib-history" }, items.map((it) => {
          if (it.error) return h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-title", text: it.id }), h("div", { class: "row-sub", text: it.error })));
          const when = it.startedAt ? new Date(it.startedAt * 1000).toLocaleString() : it.id;
          const rec = it.recommendation && it.recommendation.profile ? "Recommended " + profileName(it.recommendation.profile) : "No recommendation";
          return h("button", { class: "pg-calib-hist-item", onclick: () => open(it.id) },
            h("span", { class: "row-title", text: when }),
            h("span", { class: "row-sub", text: (it.profiles || []).length + " profiles · " + (it.answered || 0) + "/" + (it.trials || 0) + " answered · " + (it.completed ? "finished" : "stopped early") + " · " + rec }));
        }))),
    ];
  }

  // --------------------------------------------------------------- render

  function render(keepFocus) {
    if (!root) return;
    const focusedLabel = keepFocus && document.activeElement && root.contains(document.activeElement) ? document.activeElement.getAttribute("aria-label") : null;
    let body;
    let which = view;
    if (which === "auto") {
      if (cal && cal.active) which = "trial";
      else if (cal && cal.phase === "finished" && cal.result) which = "result";
      else which = "intro";
    }
    if (which === "trial" && !(cal && cal.active)) which = "intro";
    if (which === "trial") body = trialView();
    else if (which === "result") body = resultView(cal.result, null);
    else if (which === "past" && past) body = resultView(past.result, past.runId);
    else if (which === "history") body = historyView();
    else body = introView();
    const historyBtn = which === "intro" ? h("button", { class: "btn small", onclick: () => { view = "history"; loadHistory(); }, text: "History" }) : null;
    const head = h("div", { class: "page-head" },
      h("div", {}),
      h("div", { class: "pg-calib-headbtns" }, historyBtn));
    root.replaceChildren(head, h("div", { class: "grid pg-calib-grid" }, body));
    if (focusedLabel) {
      const again = Array.from(root.querySelectorAll("[aria-label]")).find((e) => e.getAttribute("aria-label") === focusedLabel);
      if (again) again.focus();
    }
  }

  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages["calibration"] = {
    title: "Calibration",
    subtitle: "Correct your headphone model's response and find the ear profile whose cues work best for you.",
    search: [
      { label: "Headphone correction (WH-1000XM4, XM5, XM6)", keywords: ["headphone correction", "autoeq", "parametric eq", "graphic eq", "frequency response", "xm4", "xm5", "xm6", "headphone model"], anchor: "hpc" },
      { label: "Ear profile listening test", keywords: ["calibration", "ear profile", "hrtf test", "listening test"], anchor: "calib" },
      { label: "Use Soundstage defaults", keywords: ["defaults", "default eq", "default ear profile", "reset", "turn off calibration", "plain sound"], anchor: "defaults" },
    ],
    _test: { corrPathProblem, corrChoices, curvePath },
    mount(el, pageApi) {
      root = el;
      api = pageApi;
      root.classList.add("pg-calibration");
      onVisibility = () => root && root.classList.toggle("paused", document.hidden);
      document.addEventListener("visibilitychange", onVisibility);
      unsubs = [
        api.on("calibration", (d) => {
          const wasActive = cal && cal.active;
          cal = d;
          if (d && d.active && !wasActive) { view = "auto"; past = null; }
          if (d && !d.active && view === "auto" && d.phase !== "finished") view = "auto";
          render(true);
        }),
        api.on("correction", (d) => {
          corr = d;
          if (!cal || !cal.active) render(true);
        }),
        api.on("engineInfo", () => { if (!cal || !cal.active) render(true); }),
        api.on("state", (st) => {
          // Only the profile list, the current profile and the engine matter here;
          // re-rendering on every state change would close an open drop-down.
          const key = JSON.stringify([(st && st.earProfiles) || [], st && st.settings ? st.settings.earProfile : null, st && st.engine, (st && st.useDefaults) || null]);
          if (key !== stateKey) { stateKey = key; if (!cal || !cal.active) render(true); }
        }),
      ];
      render();
      api.request("calib.status", {}, 10000).then((d) => { if (!cal) { cal = d; render(); } }).catch(() => {});
      if (corrSupported()) {
        api.request("correction.get", {}, 10000).then((d) => { corr = d; if (!cal || !cal.active) render(true); })
          .catch((e) => { if (e && e.code === "unknown_command") { corrUnsupported = true; render(true); } });
      }
    },
    unmount() {
      // A/B "without" is for listening on this page only.
      if (comparing && api) { api.request("correction.compare", { on: false }, 5000).catch(() => {}); }
      comparing = false;
      unsubs.forEach((u) => { try { u(); } catch (_) {} });
      unsubs = [];
      if (onVisibility) document.removeEventListener("visibilitychange", onVisibility);
      onVisibility = null;
      if (root) root.classList.remove("pg-calib", "paused");
      root = null;
      api = null;
    },
  };
})();
