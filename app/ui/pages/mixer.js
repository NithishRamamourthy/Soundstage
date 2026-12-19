// App mixer page: every app's audio session with its live level, volume, mute and solo,
// app groups, and (on Windows 11) an app spatialised separately at a position of its own.
// Data comes only from the engine's `mixer` events and replies (docs/app-mixer.md); when
// there is none, the page says so instead of showing anything made up.
"use strict";

(() => {
  const NAME = "mixer";
  const RENEW_MS = 30000; // the engine drops a subscription after 60 s without renewal

  // ------------------------------------------------------------------ helpers
  const h = (tag, attrs, ...kids) => {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === undefined || v === null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "text") el.textContent = v;
      else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
      else if (k === "dataset") Object.assign(el.dataset, v);
      else el.setAttribute(k, v === true ? "" : String(v));
    }
    for (const kid of kids.flat()) if (kid !== null && kid !== undefined && kid !== false) el.append(kid.nodeType ? kid : document.createTextNode(String(kid)));
    return el;
  };
  const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
  const fmtDeg = (v) => `${Math.round(v)}°`;
  const fmtDb = (v) => `${v > 0 ? "+" : ""}${Number(v).toFixed(0)} dB`;
  const fmtM = (v) => `${Number(v).toFixed(v < 10 ? 2 : 1)} m`;
  // Distance on a log scale: 0..1000 maps to 0.25 m .. 20 m.
  const distToSlider = (d) => Math.round(1000 * Math.log(clamp(d, 0.25, 20) / 0.25) / Math.log(80));
  const sliderToDist = (t) => 0.25 * Math.pow(80, t / 1000);
  const setFill = (input) => {
    const min = Number(input.min), max = Number(input.max), v = Number(input.value);
    input.style.setProperty("--p", `${((v - min) / (max - min || 1)) * 100}%`);
  };
  // A soft colour per executable for the avatar (a hash, not an icon: Windows icon
  // resources cannot be shown in the window).
  const hue = (s) => { let x = 0; for (const c of s || "?") x = (x * 31 + c.charCodeAt(0)) % 360; return x; };
  const initials = (name) => (name || "?").replace(/[^\p{L}\p{N} ]/gu, " ").trim().split(/\s+/).slice(0, 2).map((w) => w[0]).join("").toUpperCase() || "?";
  const ROUTE_TONE = { main: "ok", separate: "ok", mainIdle: "idle", direct: "idle", other: "idle", self: "idle", system: "idle", separateWaiting: "warn", separateStarting: "warn", separateDouble: "warn", unsupported: "warn", separateFailed: "bad" };

  let root = null;
  let api = null;
  let unsubs = [];
  let renewTimer = null;
  let data = null; // latest mixer event
  let rows = new Map(); // pid -> row controller
  let editingUntil = 0; // the group editor is not rebuilt while it is being edited
  let lastConfig = "";
  let subscribed = false;
  let failed = null; // why the mixer cannot be used (an engine without it)

  // --------------------------------------------------------------- commands
  const ask = (cmd, args) => api.request(cmd, args || {}, 8000).catch((e) => {
    api.toast(e && e.message ? e.message : "The engine refused the change.", "error");
    throw e;
  });
  const quiet = (p) => p.catch(() => {});

  const subscribe = (on) => {
    if (on === subscribed) return;
    subscribed = on;
    api.request("mixer.subscribe", { on }, 8000).then(() => { failed = null; }).catch((e) => {
      if (!on) return;
      subscribed = false;
      failed = e && (e.code === "unknown_command" || e.code === "unsupported")
        ? (window.Bridge && window.Bridge.preview
          ? "Preview: the app mixer needs the Soundstage engine and is not imitated here."
          : "This engine has no app mixer. The app mixer is part of the Rust engine (Settings, Engine).")
        : (e && e.message) || "The engine did not answer.";
      render();
    });
  };
  const onVisibility = () => subscribe(!document.hidden);

  // ------------------------------------------------------------------- layout
  let els = {};
  function build(el) {
    const preview = !!(window.Bridge && window.Bridge.preview);
    els.status = h("div", { class: "mx-status", role: "status", "aria-live": "polite" });
    els.capability = h("div", { class: "mx-cap" });
    els.list = h("div", { class: "mx-list", role: "list", "aria-label": "Apps playing audio" });
    els.empty = h("div", { class: "mx-empty hint" });
    els.groups = h("div", { class: "mx-groups" });
    els.rules = h("div", { class: "mx-rules" });
    el.append(
      h("div", { class: "pg-mixer" },
        h("div", { class: "card mx-head", style: "--i:0" },
          h("div", { class: "card-head" },
            h("h2", { text: "App mixer" }),
            preview ? h("span", { class: "pill-soft", text: "Preview" }) : null),
          els.status,
          els.capability),
        h("div", { class: "card", style: "--i:1" },
          h("div", { class: "card-head" }, h("h2", { text: "Apps" }), h("span", { class: "mx-sub", text: "Levels and volumes as Windows reports them" })),
          els.empty,
          els.list),
        h("div", { class: "card", style: "--i:2" },
          h("div", { class: "card-head" }, h("h2", { text: "Groups" })),
          h("p", { class: "hint", text: "Where an app plays when it is spatialised separately. A group can do that for its apps automatically." }),
          els.groups,
          h("div", { class: "mx-add" },
            (els.newGroup = h("input", { class: "mx-input", type: "text", maxlength: "40", placeholder: "New group name", "aria-label": "New group name" })),
            h("button", { class: "btn small", text: "Add group", onclick: addGroup })),
          h("div", { class: "card-head mx-rules-head" }, h("h2", { text: "Rules" })),
          h("p", { class: "hint", text: "Executable names that belong to a group, such as discord.exe." }),
          els.rules,
          h("div", { class: "mx-add" },
            (els.newRuleExe = h("input", { class: "mx-input", type: "text", maxlength: "128", placeholder: "app.exe", "aria-label": "Executable name" })),
            (els.newRuleGroup = h("select", { "aria-label": "Group for the new rule" })),
            h("button", { class: "btn small", text: "Add rule", onclick: addRule }))))
    );
    els.groups.addEventListener("focusin", () => { editingUntil = Date.now() + 60000; });
    els.groups.addEventListener("focusout", () => { editingUntil = Date.now() + 800; });
  }

  // ------------------------------------------------------------------- render
  function render() {
    if (!root) return;
    if (failed) {
      els.status.textContent = failed;
      els.capability.textContent = "";
      els.list.replaceChildren();
      els.empty.textContent = "Not available.";
      els.empty.hidden = false;
      return;
    }
    if (!data) {
      els.status.textContent = "Waiting for the engine…";
      els.empty.textContent = "Waiting for the engine…";
      els.empty.hidden = false;
      return;
    }
    const live = data.live ? "Spatial audio is on." : "Spatial audio is off.";
    const cap = data.captureDevice ? `Capturing “${data.captureDevice}”` : "No capture device chosen";
    const hp = data.headphonesDevice ? `headphones “${data.headphonesDevice}”` : "no headphones";
    els.status.textContent = `${cap}, ${hp}. ${live}${data.solo != null ? " Solo is on." : ""}`;
    const pl = data.processLoopback || {};
    const capKids = [h("span", { class: `chip ${pl.supported ? "ok" : ""}`, text: pl.supported ? `Separate app capture: up to ${pl.maxSources} apps (experimental)` : "Separate app capture unavailable" })];
    if (!pl.supported) capKids.push(h("span", { class: "mx-sub", text: pl.reason || "" }));
    els.capability.replaceChildren(...capKids);
    if (!data.available) {
      els.list.replaceChildren();
      rows.clear();
      els.empty.textContent = data.reason || "Audio sessions are not available.";
      els.empty.hidden = false;
    } else {
      renderApps();
    }
    renderConfig();
  }

  function renderApps() {
    const apps = data.apps || [];
    els.empty.hidden = apps.length > 0;
    els.empty.textContent = "No app has an audio session right now. Play something and it appears here.";
    const seen = new Set();
    let prev = null;
    for (const app of apps) {
      const key = `${app.system ? "s" : "p"}${app.pid}`;
      seen.add(key);
      let row = rows.get(key);
      if (!row) { row = makeRow(app); rows.set(key, row); }
      row.update(app);
      const node = row.el;
      const want = prev ? prev.nextSibling : els.list.firstChild;
      if (node !== want) els.list.insertBefore(node, want);
      prev = node;
    }
    for (const [key, row] of rows) if (!seen.has(key)) { row.el.remove(); rows.delete(key); }
  }

  // One app's row. Controls keep the user's value while they are being used.
  function makeRow(first) {
    const busy = { volume: 0, place: 0 };
    let app = first;
    const avatar = h("div", { class: "mx-avatar", "aria-hidden": "true" });
    const name = h("div", { class: "mx-name" });
    const exe = h("div", { class: "mx-exe" });
    const meterFill = h("i");
    const meter = h("div", { class: "mx-meter", role: "meter", "aria-label": "Level", "aria-valuemin": "0", "aria-valuemax": "100" }, meterFill);
    const vol = h("input", { type: "range", class: "slider mx-vol", min: "0", max: "100", step: "1", "aria-label": "Volume" });
    const volText = h("span", { class: "value-pill", text: "—" });
    const muteBtn = h("button", { class: "mx-btn", type: "button", "aria-pressed": "false", title: "Mute", text: "M" });
    const soloBtn = h("button", { class: "mx-btn", type: "button", "aria-pressed": "false", title: "Solo (mutes every other app until turned off)", text: "S" });
    const groupSel = h("select", { class: "mx-group", "aria-label": "Group" });
    const route = h("div", { class: "mx-route" });
    const sepInput = h("input", { type: "checkbox" });
    const sepSwitch = h("label", { class: "switch", title: "Spatialise separately" }, sepInput, h("span"));
    const sepText = h("div", { class: "mx-sep-text" });
    const place = h("div", { class: "mx-place" });

    const sendVolume = api.t.debounce((v) => quiet(ask("mixer.setVolume", { pid: app.pid, volume: v / 100 })), 60);
    vol.addEventListener("input", () => { busy.volume = Date.now() + 1500; setFill(vol); volText.textContent = `${vol.value}%`; sendVolume(Number(vol.value)); });
    muteBtn.addEventListener("click", () => quiet(ask("mixer.setMute", { pid: app.pid, mute: !(app.muted === true) })));
    soloBtn.addEventListener("click", () => quiet(ask("mixer.setSolo", { pid: app.pid, on: !app.solo })));
    groupSel.addEventListener("change", () => quiet(ask("mixer.setApp", { exe: app.exe, group: groupSel.value || null })));
    sepInput.addEventListener("change", () => quiet(ask("mixer.setApp", { exe: app.exe, spatialise: sepInput.checked }).catch(() => { sepInput.checked = !sepInput.checked; })));

    // Position controls, built once and updated in place.
    const ctl = {};
    const sendPlace = api.t.debounce((args) => quiet(ask("mixer.setApp", Object.assign({ exe: app.exe }, args))), 120);
    const slider = (key, label, min, max, step, toUi, fromUi, fmt) => {
      const input = h("input", { type: "range", class: "slider", min, max, step, "aria-label": label });
      const pill = h("span", { class: "value-pill" });
      input.addEventListener("input", () => {
        busy.place = Date.now() + 1500;
        setFill(input);
        const v = fromUi(Number(input.value));
        pill.textContent = fmt(v);
        sendPlace({ [key]: v });
      });
      ctl[key] = { input, pill, toUi, fmt };
      return h("div", { class: "mx-ctl" }, h("div", { class: "row-line" }, h("span", { class: "row-sub", text: label }), pill), input);
    };
    const id = (v) => v;
    const srcMute = h("input", { type: "checkbox" });
    srcMute.addEventListener("change", () => quiet(ask("mixer.setApp", { exe: app.exe, mute: srcMute.checked })));
    const stream = h("div", { class: "mx-stream row-sub" });
    place.append(
      slider("azimuth", "Direction", -180, 180, 1, id, id, fmtDeg),
      slider("elevation", "Height", -90, 90, 1, id, id, fmtDeg),
      slider("distance", "Distance", 0, 1000, 1, distToSlider, sliderToDist, fmtM),
      slider("width", "Width", 0, 180, 1, id, id, fmtDeg),
      slider("gainDb", "Level", -60, 12, 1, id, id, fmtDb),
      h("div", { class: "mx-place-foot" },
        h("label", { class: "mx-check" }, srcMute, h("span", { text: "Mute in Soundstage" })),
        h("button", { class: "btn small ghost", type: "button", text: "Use group position", onclick: () => quiet(ask("mixer.setApp", { exe: app.exe, azimuth: null, elevation: null, distance: null, width: null, gainDb: null })) })),
      stream
    );

    const el = h("div", { class: "mx-row", role: "listitem" },
      h("div", { class: "mx-main" },
        avatar,
        h("div", { class: "mx-id" }, name, exe),
        h("div", { class: "mx-level" }, meter),
        h("div", { class: "mx-volume" }, vol, volText),
        h("div", { class: "mx-buttons" }, muteBtn, soloBtn)),
      h("div", { class: "mx-detail" },
        route,
        h("div", { class: "mx-opts" },
          groupSel,
          h("div", { class: "mx-sep" }, sepSwitch, sepText))),
      place);

    const update = (a) => {
      app = a;
      avatar.textContent = initials(a.name);
      avatar.style.setProperty("--h", hue(a.exe || a.name));
      name.textContent = a.name;
      exe.textContent = a.system ? "Windows" : (a.exe ? `${a.exe}${a.own ? " (Soundstage)" : ""} · ${a.state}` : a.state);
      el.classList.toggle("idle", a.state !== "active");
      const peak = typeof a.peak === "number" ? clamp(a.peak, 0, 1) : null;
      meter.classList.toggle("na", peak === null);
      meterFill.style.transform = `scaleX(${peak === null ? 0 : Math.sqrt(peak)})`;
      meter.setAttribute("aria-valuenow", peak === null ? "0" : String(Math.round(peak * 100)));
      meter.title = peak === null ? "No level meter for this app" : `Peak ${Math.round(peak * 100)}%`;
      const hasVol = typeof a.volume === "number";
      vol.disabled = !hasVol;
      if (hasVol && Date.now() > busy.volume) {
        vol.value = String(Math.round(a.volume * 100));
        volText.textContent = `${vol.value}%`;
      } else if (!hasVol) volText.textContent = "—";
      setFill(vol);
      muteBtn.disabled = a.muted === null || a.muted === undefined;
      muteBtn.setAttribute("aria-pressed", a.muted === true ? "true" : "false");
      muteBtn.classList.toggle("on", a.muted === true);
      soloBtn.disabled = !a.canSolo;
      soloBtn.setAttribute("aria-pressed", a.solo ? "true" : "false");
      soloBtn.classList.toggle("on", !!a.solo);
      el.classList.toggle("solo-muted", !!a.soloMuted);

      // Group choice: "By rule" follows the rules; a group picked here overrides them.
      const groups = ((data.config && data.config.groups) || []).map((g) => g.name);
      const ruleText = a.groupOverride ? "By rule" : (a.group ? `By rule (${a.group})` : "By rule (none)");
      const opts = [["", ruleText]].concat(groups.map((g) => [g, g]));
      const sig = JSON.stringify(opts);
      if (groupSel.dataset.sig !== sig) {
        groupSel.replaceChildren(...opts.map(([v, t]) => h("option", { value: v, text: t })));
        groupSel.dataset.sig = sig;
      }
      if (document.activeElement !== groupSel) groupSel.value = a.groupOverride || "";
      groupSel.disabled = !a.exe || a.own;

      route.textContent = (a.routing && a.routing.message) || "";
      route.dataset.tone = ROUTE_TONE[a.routing && a.routing.code] || "idle";

      const pl = data.processLoopback || {};
      const sep = a.separate || {};
      const allowed = !!pl.supported && !!a.canSeparate;
      sepInput.disabled = !allowed;
      sepInput.checked = !!(a.placement && a.placement.spatialise) && !!a.canSeparate;
      sepSwitch.title = allowed ? "Spatialise separately (experimental)" : (!a.canSeparate ? "This app cannot be captured on its own." : (pl.reason || "Not available"));
      sepText.textContent = allowed || sepInput.checked ? "Spatialise separately" : "Spatialise separately (unavailable)";
      const showPlace = sepInput.checked;
      place.hidden = !showPlace;
      if (showPlace && a.placement && Date.now() > busy.place) {
        for (const [key, c] of Object.entries(ctl)) {
          const v = a.placement[key];
          if (typeof v !== "number" || document.activeElement === c.input) continue;
          c.input.value = String(c.toUi(v));
          c.pill.textContent = c.fmt(v);
          setFill(c.input);
        }
        srcMute.checked = !!a.placement.mute;
      }
      if (showPlace) {
        const s = sep.stream;
        stream.textContent = s
          ? `Capture ${s.rate} Hz · level in ${Math.round(clamp(s.capturePeak, 0, 1) * 100)}% · out ${Math.round(clamp(s.mixPeak, 0, 1) * 100)}% · dropouts ${s.underruns}`
          : (sep.message || (sep.state === "starting" ? "Starting…" : ""));
      }
    };
    update(first);
    return { el, update };
  }

  // ------------------------------------------------------------ group editor
  function renderConfig() {
    const cfg = data && data.config;
    if (!cfg) return;
    const sig = JSON.stringify([cfg.groups, cfg.rules, (data.processLoopback || {}).supported]);
    if (sig === lastConfig || Date.now() < editingUntil) return;
    lastConfig = sig;
    const supported = !!(data.processLoopback || {}).supported;
    els.groups.replaceChildren(...cfg.groups.map((g) => groupRow(g, supported)));
    if (!cfg.groups.length) els.groups.append(h("p", { class: "hint", text: "No groups." }));
    const names = cfg.groups.map((g) => g.name);
    els.newRuleGroup.replaceChildren(...names.map((n) => h("option", { value: n, text: n })));
    els.rules.replaceChildren(...cfg.rules.map((r) => h("div", { class: "mx-rule" },
      h("span", { class: "mx-rule-exe", text: r.exe }),
      h("span", { class: "mx-sub", text: "→" }),
      (() => {
        const sel = h("select", { "aria-label": `Group for ${r.exe}` }, ...names.map((n) => h("option", { value: n, text: n })));
        sel.value = r.group;
        sel.addEventListener("change", () => quiet(ask("mixer.setRule", { exe: r.exe, group: sel.value })));
        return sel;
      })(),
      h("button", { class: "btn small ghost", type: "button", text: "Remove", "aria-label": `Remove the rule for ${r.exe}`, onclick: () => quiet(ask("mixer.setRule", { exe: r.exe, group: "" })) }))));
    if (!cfg.rules.length) els.rules.append(h("p", { class: "hint", text: "No rules." }));
  }

  function groupRow(g, supported) {
    const send = api.t.debounce((args) => quiet(ask("mixer.setGroup", Object.assign({ name: g.name }, args))), 150);
    const num = (key, label, min, max, step, value, fmt, toUi, fromUi) => {
      const input = h("input", { type: "range", class: "slider", min, max, step, value: String(toUi(value)), "aria-label": `${g.name} ${label}` });
      const pill = h("span", { class: "value-pill", text: fmt(value) });
      setFill(input);
      input.addEventListener("input", () => { setFill(input); const v = fromUi(Number(input.value)); pill.textContent = fmt(v); send({ [key]: v }); });
      return h("div", { class: "mx-ctl" }, h("div", { class: "row-line" }, h("span", { class: "row-sub", text: label }), pill), input);
    };
    const id = (v) => v;
    const auto = h("input", { type: "checkbox", disabled: !supported && !g.spatialise });
    auto.checked = !!g.spatialise;
    auto.addEventListener("change", () => quiet(ask("mixer.setGroup", { name: g.name, spatialise: auto.checked }).catch(() => { auto.checked = !auto.checked; })));
    const nameInput = h("input", { class: "mx-input", type: "text", maxlength: "40", value: g.name, "aria-label": "Group name" });
    nameInput.addEventListener("change", () => {
      const v = nameInput.value.trim();
      if (v && v !== g.name) quiet(ask("mixer.setGroup", { name: g.name, newName: v }).catch(() => { nameInput.value = g.name; }));
      else nameInput.value = g.name;
    });
    return h("div", { class: "mx-grp" },
      h("div", { class: "mx-grp-head" },
        nameInput,
        h("label", { class: "mx-check", title: supported ? "Spatialise this group's apps separately when they start playing" : "Separate app capture is unavailable on this PC" }, auto, h("span", { text: "Auto separate" })),
        h("button", { class: "btn small ghost", type: "button", text: "Delete", "aria-label": `Delete the group ${g.name}`, onclick: () => quiet(ask("mixer.removeGroup", { name: g.name })) })),
      h("div", { class: "mx-grp-ctls" },
        num("azimuth", "Direction", -180, 180, 1, g.azimuth, fmtDeg, id, id),
        num("elevation", "Height", -90, 90, 1, g.elevation, fmtDeg, id, id),
        num("distance", "Distance", 0, 1000, 1, g.distance, fmtM, distToSlider, sliderToDist),
        num("width", "Width", 0, 180, 1, g.width, fmtDeg, id, id),
        num("gainDb", "Level", -60, 12, 1, g.gainDb, fmtDb, id, id)));
  }

  function addGroup() {
    const name = els.newGroup.value.trim();
    if (!name) { els.newGroup.focus(); return; }
    ask("mixer.setGroup", { name }).then(() => { els.newGroup.value = ""; editingUntil = 0; }).catch(() => {});
  }
  function addRule() {
    const exe = els.newRuleExe.value.trim();
    const group = els.newRuleGroup.value;
    if (!exe || !group) { els.newRuleExe.focus(); return; }
    ask("mixer.setRule", { exe, group }).then(() => { els.newRuleExe.value = ""; }).catch(() => {});
  }

  // ------------------------------------------------------------- page contract
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Mixer",
    mount(el, pageApi) {
      api = pageApi;
      root = el;
      rows = new Map();
      lastConfig = "";
      data = null;
      failed = null;
      build(el);
      unsubs.push(api.on("mixer", (d) => { data = d; failed = null; render(); }));
      document.addEventListener("visibilitychange", onVisibility);
      render();
      subscribe(!document.hidden);
      // A first full list even before the subscription's first event.
      api.request("mixer.list", {}, 8000).then((d) => { if (root && d) { data = d; render(); } }).catch(() => {});
      renewTimer = setInterval(() => { if (subscribed) quiet(api.request("mixer.subscribe", { on: true }, 8000)); }, RENEW_MS);
    },
    unmount() {
      document.removeEventListener("visibilitychange", onVisibility);
      clearInterval(renewTimer);
      renewTimer = null;
      for (const u of unsubs) { try { u(); } catch (e) { /* already gone */ } }
      unsubs = [];
      if (subscribed) { subscribed = false; quiet(api.request("mixer.subscribe", { on: false }, 8000)); }
      rows.clear();
      root = null;
      els = {};
    },
  };
})();
