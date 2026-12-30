// Wires the page to the engine: renders the state it reports and sends what the user does.
"use strict";

(() => {
  const B = window.Bridge;
  const $ = (id) => document.getElementById(id);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));

  let state = null;
  let hp = null;
  // The Rust engine's `devices` event (capability table of the connected model), or null.
  let hpDevices = null;

  // ------------------------------------------------------------------ helpers

  /** Runs fn at most once per `ms` after the last call (for sliders). */
  function debounce(fn, ms) {
    let timer = 0;
    return (...args) => { clearTimeout(timer); timer = setTimeout(() => fn(...args), ms); };
  }

  /** Sliders the user is dragging are left alone by incoming state for a moment. */
  const busy = new WeakMap();
  function markBusy(el) { busy.set(el, performance.now() + 900); }
  const isBusy = (el) => (busy.get(el) || 0) > performance.now();

  function setSlider(el, value) {
    if (!el || isBusy(el)) return;
    el.value = value;
    paintSlider(el);
  }
  function paintSlider(el) {
    const min = +el.min || 0, max = +el.max || 100;
    el.style.setProperty("--p", ((el.value - min) / (max - min)) * 100 + "%");
  }
  function setChecked(el, on) { if (el && el.checked !== !!on) el.checked = !!on; }
  function text(id, value) { const el = $(id); if (el && el.textContent !== value) el.textContent = value; }

  const toast = (message, kind) => Shell.toast(message, kind);

  function fillSelect(select, items, selected, placeholder) {
    const key = JSON.stringify([items, placeholder]);
    if (select.dataset.key !== key) {
      select.dataset.key = key;
      select.innerHTML = "";
      if (placeholder) {
        const o = document.createElement("option");
        o.value = ""; o.textContent = placeholder; o.disabled = true;
        select.appendChild(o);
      }
      for (const it of items) {
        const o = document.createElement("option");
        o.value = it.value; o.textContent = it.label; o.disabled = !!it.disabled;
        select.appendChild(o);
      }
    }
    select.value = selected == null ? "" : String(selected);
  }

  // Ripples on buttons.
  document.addEventListener("pointerdown", (e) => {
    const btn = e.target.closest(".btn");
    if (!btn || btn.disabled) return;
    const r = btn.getBoundingClientRect();
    const size = Math.max(r.width, r.height);
    const span = document.createElement("span");
    span.className = "ripple";
    span.style.cssText = `width:${size}px;height:${size}px;left:${e.clientX - r.left - size / 2}px;top:${e.clientY - r.top - size / 2}px`;
    btn.appendChild(span);
    setTimeout(() => span.remove(), 650);
  });

  // ------------------------------------------------------------------ window

  $("btnMin").onclick = () => B.minimize();
  $("btnMax").onclick = () => B.toggleMaximize();
  $("btnClose").onclick = () => B.close();

  // ---------------------------------------------------------------- navigation
  // shell.js owns the sections; opening Spatial audio looks for devices again.
  Shell.onShow("spatial", () => B.send({ cmd: "refreshDevices" }));
  // Coming back from Windows sound settings: devices or layouts may have changed. The
  // engine lists them on a worker thread and caches the slow part, so this never stalls.
  window.addEventListener("focus", () => B.send({ cmd: "refreshDevices" }));

  // ------------------------------------------------------------ spatial page

  $("powerBtn").onclick = () => {
    if (!state) return;
    B.send({ cmd: "setSpatial", on: !state.isOn });
  };
  $("btnRecenter").onclick = () => B.send({ cmd: "recenter" });
  $("btnTest").onclick = () => B.send({ cmd: "testSound" });
  $("directCompare").onchange = (e) => B.send({ cmd: "directCompare", on: e.target.checked });
  $("btnRefresh").onclick = () => {
    $("btnRefresh").classList.add("spinning");
    setTimeout(() => $("btnRefresh").classList.remove("spinning"), 900);
    B.send({ cmd: "refreshDevices", force: true });
  };
  $("outputSelect").onchange = (e) => B.send({ cmd: "selectOutput", id: e.target.value });
  $("sourceSelect").onchange = (e) => B.send({ cmd: "selectSource", id: e.target.value });
  $("btnSurround").onclick = () => B.openSoundSettings("surround");
  $("btnSoundSettings").onclick = () => B.openSoundSettings("sound");
  $("errorDismiss").onclick = () => B.send({ cmd: "dismissError" });

  // The Windows output notice (output-notice.js): a banner on this page and a toast with
  // "Switch back" and "Keep" when another program moves the Windows output away from the
  // capture device while spatial audio is on. Nothing switches without a press.
  const noticeApi = { request: B.request, on: B.on, state: () => state, toast, dismissToast: (k) => Shell.dismissToast(k) };
  // The banner follows renderState (which also draws the snapshot taken at start).
  const outputBanner = window.OutputNotice ? window.OutputNotice.banner(Object.assign({}, noticeApi, { on: null })) : null;
  if (outputBanner) $("errorBanner").after(outputBanner.el);
  if (window.OutputNotice) window.OutputNotice.wire(noticeApi);
  $("btnFixTracker").onclick = () => B.send({ cmd: "fixTracker" });

  // ------------------------------------------------------------------ updates
  // The engines ask GitHub for a newer release (state.update). What the pill and the
  // Settings row then do depends on the shell's update mode (lib.rs, updates.rs):
  //   auto      installed app with the release signing key: after the user confirms,
  //             download, check the signature, install and restart, with progress;
  //   portable  the portable zip cannot update itself: "Download" opens the release page;
  //   manual    no signing key yet: opens the release page, as before.
  // Anything that goes wrong in auto mode falls back to the release page.
  const RELEASES_LATEST = "https://github.com/hawk0x/Soundstage/releases/latest";
  const upd = { mode: "manual", phase: null, pct: null, offer: null };
  const releaseUrl = () => (state && state.update && state.update.url) || RELEASES_LATEST;
  const openReleasePage = () => B.openRelease(releaseUrl()).catch((e) => toast(String((e && e.message) || e), "error"));
  const errText = (e) => String((e && e.message) || e || "Something went wrong.");
  B.updateMode().then((m) => { upd.mode = m === "auto" || m === "portable" ? m : "manual"; renderUpdate(); }).catch(() => {});

  B.on("updateProgress", (p) => {
    if (!p || !upd.phase) return;
    if (p.phase === "download") {
      upd.phase = "download";
      upd.pct = p.total ? Math.min(100, Math.round((100 * p.downloaded) / p.total)) : null;
    } else if (p.phase === "install") {
      upd.phase = "install";
      upd.pct = 100;
    }
    renderUpdate();
  });

  function renderUpdate() {
    const known = (state && state.update && state.update.version) || (upd.offer && upd.offer.version) || null;
    const pill = $("updatePill");
    pill.hidden = !known && !upd.phase;
    pill.disabled = !!upd.phase;
    pill.classList.toggle("busy", !!upd.phase);
    pill.style.setProperty("--p", (upd.pct || 0) + "%");
    let label;
    if (upd.phase === "checking") label = "Checking for the update…";
    else if (upd.phase === "download") label = upd.pct == null ? "Downloading update…" : "Downloading update · " + upd.pct + "%";
    else if (upd.phase === "install") label = "Installing · Soundstage will restart";
    else if (upd.mode === "auto") label = "Update to v" + known;
    else if (upd.mode === "portable") label = "Download v" + known;
    else label = "Update available · v" + known;
    text("updateText", label);
    pill.title = upd.mode === "portable" && !upd.phase ? "This portable copy can't update itself. Opens the release page to download the new version." : "";

    const btn = $("btnUpdate");
    let sub, action;
    if (upd.phase) {
      sub = label + ".";
      action = "Updating…";
    } else if (upd.mode === "auto") {
      sub = known ? "Version " + known + " is ready. Soundstage downloads it from GitHub, checks its signature, then closes, installs it and opens again."
        : "Installs new versions for you after you confirm: downloaded from GitHub, signature checked, then a quick restart.";
      action = known ? "Update and restart" : "Check now";
    } else if (upd.mode === "portable") {
      sub = "This is the portable copy, which can't update itself. Download the new version from the release page and unzip it over this folder, or use the installer to get one-click updates.";
      action = "Download";
    } else {
      sub = known ? "Version " + known + " is available on the release page." : "Opens the release page to download new versions.";
      action = "Open release page";
    }
    text("updateRowText", sub);
    text("btnUpdate", action);
    btn.disabled = !!upd.phase;
    btn.classList.toggle("primary", !upd.phase && upd.mode === "auto" && !!known);
  }

  // The pill and the Settings button. fromPill: the user clicked "Update to vX" (so an
  // update is known to exist; a check that finds nothing means it has no signed update).
  async function startUpdate(fromPill) {
    if (upd.phase) return;
    if (upd.mode !== "auto") return openReleasePage();
    upd.phase = "checking"; upd.pct = null; renderUpdate();
    let offer;
    try {
      offer = await B.updateCheck();
    } catch (e) {
      upd.phase = null; renderUpdate();
      return offerReleasePage("Soundstage couldn't get the update", errText(e));
    }
    upd.phase = null;
    upd.offer = offer && offer.available ? offer : null;
    renderUpdate();
    if (!upd.offer) {
      if (fromPill || (state && state.update)) return offerReleasePage("No one-click update for this release", "This release has no signed update attached, so it has to be downloaded from the release page.");
      return toast("Soundstage is up to date.", "ok");
    }
    const ok = await Shell.confirm({
      title: "Update to Soundstage " + offer.version + "?",
      body: "Soundstage downloads the update from GitHub and checks its signature. Then it closes, installs the new version and opens again, which stops spatial audio for a few seconds. Your settings stay as they are.",
      ok: "Update and restart", cancel: "Not now", danger: false, icon: "download",
    });
    if (!ok) return;
    upd.phase = "download"; upd.pct = null; renderUpdate();
    try {
      await B.updateInstall();
      // The installed app exits during that call. Reaching here means the browser preview.
      upd.phase = null; renderUpdate();
      if (B.preview) toast("Preview: the real app would close, install the update and open again now.", "ok");
    } catch (e) {
      upd.phase = null; upd.pct = null; renderUpdate();
      offerReleasePage("The update didn't install", errText(e));
    }
  }

  async function offerReleasePage(title, why) {
    const go = await Shell.confirm({ title, body: why + " You can download the new version from the release page instead.", ok: "Open release page", cancel: "Close", danger: false, icon: "download" });
    if (go) openReleasePage();
  }

  $("updatePill").onclick = () => startUpdate(true);
  $("btnUpdate").onclick = () => startUpdate(false);

  // Ear profiles: a list from the engine, grouped (recommended first, then by dataset;
  // ear-groups.js), with buttons to step through it in that order while listening.
  let earIds = [];
  function fillEarSelect(sel, groups, selected) {
    const key = JSON.stringify(groups.map((g) => [g.label, g.items.map((p) => [p.id, p.name])]));
    if (sel.dataset.key !== key) {
      sel.dataset.key = key;
      sel.innerHTML = "";
      for (const g of groups) {
        const og = document.createElement("optgroup");
        og.label = g.label;
        for (const p of g.items) {
          const o = document.createElement("option");
          o.value = p.id; o.textContent = p.name;
          og.appendChild(o);
        }
        sel.appendChild(og);
      }
    }
    sel.value = selected;
  }
  function renderEarProfiles(s) {
    const list = s.earProfiles && s.earProfiles.length ? s.earProfiles : [{ id: "mit-kemar", name: "KEMAR dummy head (MIT)" }];
    const groups = EarGroups.group(list);
    earIds = groups.reduce((acc, g) => acc.concat(g.items.map((p) => p.id)), []);
    const sel = $("earProfile");
    const current = earIds.includes(s.settings.earProfile) ? s.settings.earProfile : earIds[0];
    fillEarSelect(sel, groups, current);
    const on = !!s.settings.measuredModel;
    const i = earIds.indexOf(current);
    text("earProfileCount", `${i + 1} of ${earIds.length}`);
    sel.disabled = !on || earIds.length < 2;
    $("earPrev").disabled = sel.disabled;
    $("earNext").disabled = sel.disabled;
    $("earProfileRow").classList.toggle("disabled", !on);
  }
  // Quick steps restart the engine once, after the last click.
  const sendEarSoon = debounce((id) => sendSetting("earProfile", id), 300);
  const chooseEar = (id) => { $("earProfile").value = id; text("earProfileCount", `${earIds.indexOf(id) + 1} of ${earIds.length}`); sendEarSoon(id); };
  $("earProfile").onchange = (e) => chooseEar(e.target.value);
  const stepEar = (d) => {
    if (!earIds.length) return;
    const i = Math.max(0, earIds.indexOf($("earProfile").value));
    chooseEar(earIds[(i + d + earIds.length) % earIds.length]);
  };
  $("earPrev").onclick = () => stepEar(-1);
  $("earNext").onclick = () => stepEar(1);

  // "Use Soundstage defaults" (use-defaults.js): one switch for the default ear profile,
  // room and processing; the user's own settings stay saved. The ear profile also has its
  // own shortcut: the default one, then back to the one chosen before.
  function renderDefaults(s) {
    const ud = UseDefaults.info(s);
    $("useDefaultsRow").hidden = !ud;
    $("useDefaultsNote").hidden = !(ud && ud.enabled);
    setChecked($("useDefaults"), ud && ud.enabled);
    if (ud) text("useDefaultsSub", UseDefaults.summary(ud) || "Plays the default sound. Your own choices stay saved.");
    $("earProfileRow").classList.toggle("defaults-on", !!(ud && ud.enabled));
    const quick = UseDefaults.earQuick(s);
    const btn = $("earQuick");
    btn.hidden = !quick || !s.settings.measuredModel;
    if (quick) { text("earQuick", quick.label); btn.dataset.id = quick.id; }
  }
  $("useDefaults").onchange = (e) => {
    const on = e.target.checked;
    UseDefaults.set({ request: B.request, toast }, on).catch(() => { if (state) renderDefaults(state); });
  };
  $("earQuick").onclick = () => { const id = $("earQuick").dataset.id; if (id) chooseEar(id); };

  // Settings stored by the engine: switches send at once, sliders after a short pause.
  const sendSetting = (key, value) => B.send({ cmd: "setSetting", key, value });
  const sendSettingSoon = debounce(sendSetting, 120);
  for (const el of $$("[data-setting]")) {
    const key = el.dataset.setting;
    if (el.type === "checkbox") el.onchange = () => sendSetting(key, el.checked);
    else {
      el.oninput = () => {
        markBusy(el);
        paintSlider(el);
        if (key === "roomPercent") text("roomText", +el.value <= 0 ? "Off" : el.value + "%");
        if (key === "predictionMs") text("predictionText", el.value + " ms");
        sendSettingSoon(key, +el.value);
      };
    }
  }

  // Delay: how much audio the engine keeps queued.
  const LATENCY_HINTS = [
    "Lowest keeps the least audio queued. If your PC can't keep up, it adds a little by itself.",
    "Balanced keeps a little more queued, for a busy PC.",
    "Safest keeps the most queued: the most delay, the fewest dropouts.",
  ];
  function moveLatency(v) {
    const buttons = $$("#latencySeg button");
    buttons.forEach((b) => b.classList.toggle("active", +b.dataset.latency === v));
    document.querySelector("#latencySeg .seg-thumb").style.transform = `translateX(${v * 100}%)`;
    text("latencyHint", LATENCY_HINTS[v] || LATENCY_HINTS[0]);
  }
  $$("#latencySeg button").forEach((b) => (b.onclick = () => { moveLatency(+b.dataset.latency); sendSetting("latency", +b.dataset.latency); }));

  // Audio engine: the new Rust engine or the classic C# one. The app restarts the engine
  // when this changes; the classic one also takes over by itself if the new one fails.
  let forcedClassic = false;
  function moveEngine(v) {
    $$("#engineSeg button").forEach((b) => b.classList.toggle("active", +b.dataset.engine === v));
    document.querySelector("#engineSeg .seg-thumb").style.transform = `translateX(${v * 100}%)`;
  }
  function renderEngine(s) {
    const wanted = (s.settings && s.settings.engine) || 0;
    const running = s.engine === "classic" ? 1 : 0;
    moveEngine(wanted);
    const pill = $("engineRunning");
    pill.textContent = running ? "Classic running" : "New running";
    pill.classList.toggle("accent", !running);
    let hint = "The new engine reads head tracking itself, with no separate tracker program. The classic engine is the earlier one, kept in case the new one gives you trouble.";
    if (forcedClassic && running && !wanted) hint = "The new engine stopped, so the classic engine is running. Restart Soundstage to try the new engine again.";
    else if (running !== wanted) hint = "Switching engines…";
    text("engineHint", hint);
  }
  $$("#engineSeg button").forEach((b) => (b.onclick = () => { moveEngine(+b.dataset.engine); sendSetting("engine", +b.dataset.engine); }));

  // The hero line names the user's own shortcuts (Settings > Keyboard shortcuts).
  function renderHeroSub(s) {
    const toggleKeys = Shell.shortcutLabel("toggleSpatial"), recentreKeys = Shell.shortcutLabel("recenter");
    const tracks = s.settings.tracking && !s.trackerMissing && !A.noTracker(hp, null, lastStatus);
    text("heroSub", s.testing
      ? (tracks ? "Turn your head: the sound should stay where it is." : "Listen for where each sound comes from.")
      : s.isOn ? "Your apps play around you." + (recentreKeys && tracks ? " " + recentreKeys + " recentres." : "")
        : "Turn it on" + (toggleKeys ? ", or press " + toggleKeys + " anywhere." : "."));
  }
  document.addEventListener("soundstage:shortcuts", () => { if (state) renderHeroSub(state); });

  // Headphones without a tracker Soundstage knows: no Fix tracker, no Recentre, no warning.
  function renderNoTracker(s) {
    const name = A.noTracker(hp, null, lastStatus);
    $("trackerBanner").hidden = !s.trackerMissing || !!name;
    text("trackerBannerText", A.trackerText(s.trackerBlocked));
    $("btnRecenter").disabled = !s.isRunning || !!name;
    $("statusChip").dataset.kind = name && s.trackerMissing && s.statusKind === "warn" ? "ok" : s.statusKind;
    text("trackingSub", name ? A.trackingNote(name) : "Driven by the headphones' own motion sensor. Needs a supported Sony model.");
    renderHeroSub(s);
  }

  function renderState(s) {
    state = s;
    const on = s.isOn, running = s.isRunning;
    document.body.classList.toggle("spatial-on", on || s.testing);

    const power = $("powerBtn");
    power.setAttribute("aria-pressed", String(on));
    power.classList.toggle("starting", on && !running);
    text("heroTitle", s.testing ? "Playing the test sound" : on ? (running ? "Spatial audio is on" : "Starting spatial audio…") : "Spatial audio is off");
    renderNoTracker(s);
    $("btnTest").disabled = !s.outputId;
    $("btnTest").classList.toggle("on", s.testing);
    text("testLabel", s.testing ? "Stop test sound" : "Play test sound");
    setChecked($("directCompare"), s.directCompare);

    text("statusText", s.statusText);
    text("versionText", "Version " + s.version);
    text("aboutVersion", s.version);

    $("errorBanner").hidden = !s.error;
    if (s.error) text("errorText", s.error);
    if (outputBanner) outputBanner.update(s);
    $("btnFixTracker").disabled = s.isFixing;
    text("btnFixTracker", s.isFixing ? "Fixing…" : "Fix tracker");

    const devs = s.devices.map((d) => ({ value: d.id, label: d.name }));
    fillSelect($("outputSelect"), A.headphonesFirst(s.devices).map((d) => ({ value: d.id, label: d.name })), s.outputId, "Choose your headphones");
    text("outputHint", A.outputHint(s.devices, s.outputId));
    fillSelect($("sourceSelect"), devs.filter((d) => d.value !== s.outputId), s.sourceId, "Choose a virtual device");
    text("sourceHint", s.sourceHint);
    text("layoutText", s.sourceLayoutText);
    $("btnSurround").hidden = !s.canSetUpSurround;
    $("noVirtual").hidden = !s.noVirtualDevice;

    const st = s.settings;
    for (const el of $$("[data-setting]")) {
      const key = el.dataset.setting;
      if (el.type === "checkbox") setChecked(el, st[key]);
      else setSlider(el, st[key]);
      const needs = el.dataset.needs;
      if (needs) {
        el.disabled = !st[needs];
        el.closest(".row").classList.toggle("disabled", !st[needs]);
      }
    }
    if (!isBusy(document.querySelector('[data-setting="roomPercent"]'))) text("roomText", st.roomPercent <= 0 ? "Off" : Math.round(st.roomPercent) + "%");
    if (!isBusy(document.querySelector('[data-setting="predictionMs"]'))) text("predictionText", Math.round(st.predictionMs) + " ms");

    moveLatency(st.latency || 0);
    renderEngine(s);
    renderEarProfiles(s);
    renderDefaults(s);

    renderUpdate();

    const badge = $("stageBadge");
    badge.textContent = running ? (s.testing ? "Test sound" : "Live") : "Preview";
    badge.classList.toggle("live", running);
    $("liveDot").classList.toggle("on", running);
    text("liveDot", running ? "Live" : "Idle");
    Stage.setLayout(s.layout);
    buildChannels(s.layout);
  }

  // One small level bar per source channel, under the meters.
  let chanLevels = [];
  function buildChannels(layout) {
    const box = $("channels");
    const key = layout ? layout.names.join(",") : "";
    if (box.dataset.key === key) return;
    box.dataset.key = key;
    box.innerHTML = "";
    chanLevels = [];
    if (!layout || layout.names.length < 2) return;
    for (const name of layout.names) {
      const ch = document.createElement("div");
      ch.className = "ch";
      const bar = document.createElement("div");
      bar.className = "ch-bar";
      bar.appendChild(document.createElement("i"));
      const label = document.createElement("div");
      label.className = "ch-name";
      label.textContent = name === "LFE" ? "SUB" : name;
      ch.appendChild(bar);
      ch.appendChild(label);
      box.appendChild(ch);
      chanLevels.push(0);
    }
  }


  // Meters and pose: smoothed on every animation frame.
  const meter = { inLvl: 0, outLvl: 0, inPeak: 0, outPeak: 0, inHold: 0, outHold: 0 };
  let lastStatus = null;
  let statusTick = 0;
  function toMeter(db) { return Math.min(1, Math.max(0, (db + 60) / 60)); }
  // What the delay figure is made of, for its tooltip (`status.latency`; an engine
  // without the breakdown sends only the total).
  function delayTip(s) {
    const L = s && s.running ? s.latency : null;
    const ms = (v) => (v >= 10 ? Math.round(v) : Math.round(v * 10) / 10) + " ms";
    const tail = " Bluetooth delay is not included: Windows does not report it.";
    if (!L || !(L.totalMs > 0)) return "Everything Soundstage adds between the app's audio and your headphones." + tail;
    return "Captured packet " + ms(L.captureMs) + " + queue " + ms(L.queueMs) + " + Windows buffer " + ms(L.outputBufferMs) +
      " + processing " + ms(L.processingMs) + " + renderer " + ms(L.renderMs) + " = " + ms(L.totalMs) + "." + tail;
  }
  // A surround layout fed with sound at the front left and right only, for 5 seconds.
  let stereoSince = 0;
  function stereoOnly(s) {
    const names = state && state.layout ? state.layout.names : [];
    const p = s.peaks || [];
    const heard = (i) => p[i] > 1e-4;   // -80 dBFS
    if (!s.running || state.testing || names.length <= 2 || p.length !== names.length ||
      names.some((n, i) => n !== "FL" && n !== "FR" && heard(i))) { stereoSince = 0; return false; }
    if (!stereoSince && p.some((_, i) => heard(i))) stereoSince = performance.now();
    return stereoSince > 0 && performance.now() - stereoSince > 5000;
  }
  function renderStatus(s) {
    lastStatus = s;
    Stage.setStatus(s);
    $("stereoNote").hidden = !stereoOnly(s);
    if (++statusTick % 6) return;   // text at about 5 Hz is plenty
    text("yawText", Math.round(s.yaw) + "°");
    text("pitchText", Math.round(s.pitch) + "°");
    text("rollText", Math.round(s.roll) + "°");
    const tip = delayTip(s);
    for (const id of ["bufferText", "delayText"]) { const el = $(id); if (el && el.dataset.tip !== tip) el.dataset.tip = tip; }
    if (!s.running) {
      text("trackerText", "—"); text("bufferText", "—"); text("dropoutText", "—"); text("delayText", "—");
      return;
    }
    text("trackerText", s.trackerRate >= 1 ? Math.round(s.trackerRate) + " updates/s" : A.noTracker(hp, null, s) ? "Not available" : "No data");
    const delay = s.latencyMs > 0 ? s.latencyMs : s.bufferMs;
    text("bufferText", "about " + Math.round(delay) + " ms");
    text("delayText", "about " + Math.round(delay) + " ms");
    text("dropoutText", String(s.underruns));
  }
  (function meters(now) {
    // Nothing to animate while the window is hidden or another section is showing.
    if (document.hidden || !$("page-spatial").classList.contains("active")) { setTimeout(() => requestAnimationFrame(meters), 250); return; }
    const s = lastStatus;
    const inT = s ? toMeter(s.inputDb) : 0, outT = s ? toMeter(s.outputDb) : 0;
    meter.inLvl = Math.max(inT, meter.inLvl - 0.02);
    meter.outLvl = Math.max(outT, meter.outLvl - 0.02);
    if (meter.inLvl >= meter.inPeak) { meter.inPeak = meter.inLvl; meter.inHold = now + 900; } else if (now > meter.inHold) meter.inPeak = Math.max(0, meter.inPeak - 0.008);
    if (meter.outLvl >= meter.outPeak) { meter.outPeak = meter.outLvl; meter.outHold = now + 900; } else if (now > meter.outHold) meter.outPeak = Math.max(0, meter.outPeak - 0.008);
    $("meterIn").style.transform = `scaleX(${meter.inLvl})`;
    $("meterOut").style.transform = `scaleX(${meter.outLvl})`;
    const wIn = $("peakIn").parentElement.clientWidth;
    $("peakIn").style.transform = `translateX(${meter.inPeak * (wIn - 2)}px)`;
    $("peakOut").style.transform = `translateX(${meter.outPeak * (wIn - 2)}px)`;
    const bars = $$("#channels .ch-bar i");
    const peaks = s && s.peaks && s.peaks.length === bars.length ? s.peaks : null;
    bars.forEach((bar, i) => {
      const v = peaks ? toMeter(20 * Math.log10(Math.max(peaks[i], 1e-6))) : 0;
      chanLevels[i] = Math.max(v, (chanLevels[i] || 0) - 0.025);
      bar.style.transform = "scaleY(" + chanLevels[i] + ")";
    });
    $("peakIn").style.opacity = meter.inPeak > 0.01 ? .7 : 0;
    $("peakOut").style.opacity = meter.outPeak > 0.01 ? .7 : 0;
    requestAnimationFrame(meters);
  })(performance.now());

  // --------------------------------------------------------- headphones page

  const hpSend = (cmd, extra = {}) => B.send({ cmd, ...extra });
  $("btnConnect").onclick = () => hpSend("hp.connect");
  $("btnHpSpatial").onclick = () => Shell.navigate("spatial");

  function sendNoise(mode) {
    hpSend("hp.noise", {
      mode: mode || hp.noise.mode,
      ambientLevel: +$("ambientLevel").value,
      focusOnVoice: $("focusOnVoice").checked,
      autoAmbient: $("autoAmbient").checked,
    });
  }
  const sendNoiseSoon = debounce(() => sendNoise(), 150);
  $$("#noiseSeg button").forEach((b) => (b.onclick = () => { moveSeg(b.dataset.mode); sendNoise(b.dataset.mode); }));
  $("ambientLevel").oninput = (e) => { markBusy(e.target); paintSlider(e.target); text("ambientText", e.target.value); sendNoiseSoon(); };
  $("focusOnVoice").onchange = () => sendNoise();
  $("autoAmbient").onchange = () => { updateAmbientRow(); sendNoise(); };

  function moveSeg(mode) {
    const buttons = $$("#noiseSeg button");
    const i = Math.max(0, buttons.findIndex((b) => b.dataset.mode === mode));
    buttons.forEach((b, j) => b.classList.toggle("active", j === i));
    document.querySelector("#noiseSeg .seg-thumb").style.transform = `translateX(${i * 100}%)`;
    updateAmbientRow(mode);
  }
  function updateAmbientRow(mode) {
    mode = mode || (hp && hp.noise.mode);
    const enabled = mode === "ambient" && !$("autoAmbient").checked && $("noiseCard").dataset.access !== "blocked";
    $("ambientLevel").disabled = !enabled;
    $("ambientRow").classList.toggle("disabled", !enabled);
  }

  $("eqPreset").onchange = (e) => hpSend("hp.eqPreset", { value: +e.target.value });
  const sendBandsSoon = debounce(() => hpSend("hp.eqBands", { steps: bandValues() }), 150);

  for (const el of $$("[data-hp]")) el.onchange = () => hpSend("hp." + el.dataset.hp, { on: el.checked });
  $("priority").onchange = (e) => hpSend("hp.priority", { value: +e.target.value });
  $("autoPowerOff").onchange = (e) => hpSend("hp.autoPowerOff", { value: +e.target.value });
  const sendListening = () => hpSend("hp.listeningMode", { mode: $("listeningMode").value, roomSize: +$("listeningRoom").value });
  $("listeningMode").onchange = $("listeningRoom").onchange = sendListening;
  $("noiseButton").onchange = (e) => hpSend("hp.noiseButton", { value: +e.target.value });
  $("voiceAssistant").onchange = (e) => hpSend("hp.voiceAssistant", { value: +e.target.value });
  const sendVolumeSoon = debounce((v) => hpSend("hp.volume", { value: v }), 150);
  $("volume").oninput = (e) => { markBusy(e.target); paintSlider(e.target); text("volumeText", e.target.value); sendVolumeSoon(+e.target.value); };

  // Power off is asked about first: it cannot be undone from here.
  $("btnPowerOff").onclick = async () => {
    const ok = await Shell.confirm({
      title: "Turn off your headphones?",
      body: "They disconnect from this PC and every other device. You'll need to turn them on again with their power button.",
      ok: "Power off", icon: "power",
    });
    if (ok) hpSend("hp.powerOff");
  };

  const TEN = ["31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];
  const SIX = ["Bass", "400", "1k", "2.5k", "6.3k", "16k"];
  const APO = { 0: "After 5 minutes", 4: "After 15 minutes", 1: "After 30 minutes", 2: "After 1 hour", 3: "After 3 hours", 16: "When taken off", 17: "Never" };
  const NOISE_BUTTON = { 1: "Noise cancelling, ambient, off", 2: "Noise cancelling, ambient", 3: "Noise cancelling, off", 4: "Ambient, off" };

  // Equaliser bands are custom vertical sliders (role="slider"; arrow keys, Home and End
  // work; double-click resets a band to flat).
  const bandValues = () => $$("#eqBands .vslider").map((el) => +el.dataset.value);

  function setBand(el, value, user) {
    if (user && $("eqCard").dataset.access === "blocked") return;
    const max = +el.dataset.max;
    value = Math.max(0, Math.min(max, Math.round(value)));
    if (!user && isBusy(el)) return;
    if (+el.dataset.value === value && el.dataset.drawn) return;
    el.dataset.value = value;
    el.dataset.drawn = "1";
    const p = value / max;                       // 0 bottom .. 1 top
    const top = 8 + (1 - p) * (190 - 16);
    const mid = 8 + 0.5 * (190 - 16);
    el.querySelector(".vthumb").style.top = top + "px";
    const fill = el.querySelector(".vfill");
    fill.style.top = Math.min(top, mid) + "px";
    fill.style.height = Math.abs(top - mid) + "px";
    const steps = value - +el.dataset.centre;
    const label = (steps > 0 ? "+" : "") + steps;
    const tip = el.querySelector(".vtip");
    tip.textContent = label;
    tip.style.top = top + "px";
    el.setAttribute("aria-valuenow", String(value));
    el.setAttribute("aria-valuetext", label + " steps");
    if (user) { markBusy(el); drawCurve(); sendBandsSoon(); }
  }

  function buildBands(eq) {
    const box = $("eqBands");
    const key = eq.bands.length + ":" + eq.centre;
    if (box.dataset.key === key) return;
    box.dataset.key = key;
    box.innerHTML = "";
    const labels = eq.bands.length === 10 ? TEN : eq.bands.length === 6 ? SIX : eq.bands.map((_, i) => String(i + 1));
    eq.bands.forEach((_, i) => {
      const band = document.createElement("div");
      band.className = "band";
      const el = document.createElement("div");
      el.className = "vslider";
      el.tabIndex = 0;
      el.setAttribute("role", "slider");
      el.setAttribute("aria-orientation", "vertical");
      el.setAttribute("aria-valuemin", "0");
      el.setAttribute("aria-valuemax", String(eq.centre * 2));
      el.setAttribute("aria-label", labels[i] + " band");
      for (const cls of ["vtrack", "vfill", "vthumb", "vtip"]) {
        const span = document.createElement("span");
        span.className = cls;
        el.appendChild(span);
      }
      const label = document.createElement("div");
      label.className = "band-label";
      label.textContent = labels[i];
      band.appendChild(el);
      band.appendChild(label);
      el.dataset.max = eq.centre * 2;
      el.dataset.centre = eq.centre;
      el.dataset.value = eq.centre;
      const fromY = (y) => {
        const r = el.getBoundingClientRect();
        const p = 1 - (y - r.top - 8) / (r.height - 16);
        return p * +el.dataset.max;
      };
      el.addEventListener("pointerdown", (e) => {
        el.setPointerCapture(e.pointerId);
        el.classList.add("dragging");
        el.focus();
        setBand(el, fromY(e.clientY), true);
      });
      el.addEventListener("pointermove", (e) => { if (el.hasPointerCapture(e.pointerId)) setBand(el, fromY(e.clientY), true); });
      const end = () => el.classList.remove("dragging");
      el.addEventListener("pointerup", end);
      el.addEventListener("pointercancel", end);
      el.addEventListener("keydown", (e) => {
        const step = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 3, PageDown: -3 }[e.key];
        if (e.key === "Home") { setBand(el, 0, true); e.preventDefault(); }
        else if (e.key === "End") { setBand(el, +el.dataset.max, true); e.preventDefault(); }
        else if (step) { setBand(el, +el.dataset.value + step, true); e.preventDefault(); }
      });
      el.addEventListener("dblclick", () => setBand(el, +el.dataset.centre, true));
      box.appendChild(band);
      setBand(el, eq.centre, false);
    });
  }

  function drawCurve() {
    const values = bandValues();
    if (!values.length) return;
    const max = +$$("#eqBands .vslider")[0].dataset.max || 12;
    const pts = values.map((v, i) => [((i + 0.5) / values.length) * 1000, 190 - (v / max) * 180]);
    let d = "M0 " + pts[0][1] + " L" + pts[0][0] + " " + pts[0][1];
    for (let i = 1; i < pts.length; i++) {
      const [x0, y0] = pts[i - 1], [x1, y1] = pts[i];
      const mx = (x0 + x1) / 2;
      d += " C" + mx + " " + y0 + " " + mx + " " + y1 + " " + x1 + " " + y1;
    }
    d += " L1000 " + pts[pts.length - 1][1];
    $("eqLine").setAttribute("d", d);
    $("eqArea").setAttribute("d", d + " L1000 200 L0 200 Z");
  }

  function renderHeadphones(h) {
    hp = h;
    $("hpEmpty").hidden = h.connected;
    $("hpBody").hidden = !h.connected;
    const audioOnly = A.audioOnlyName(h);
    text("hpStatus", audioOnly ? audioOnly + " is connected for sound" : h.connecting ? "Connecting…" : h.status);
    text("hpEmptyHint", A.WORKS + " " + A.NEEDS_SONY);
    document.querySelector("#hpEmpty .radar").classList.toggle("found", !!audioOnly);
    $("btnConnect").disabled = h.connecting;
    $("btnConnect").hidden = !!audioOnly;
    $("btnHpSpatial").hidden = !audioOnly;
    $("hpChip").hidden = !h.connected && !audioOnly;
    if (audioOnly) text("hpChipText", audioOnly);
    if (state) renderNoTracker(state);
    if (!h.connected) return;

    text("hpChipText", h.model + (h.battery >= 0 ? " · " + h.battery + "%" : ""));
    text("hpModel", h.model);
    const pct = Math.max(0, h.battery);
    text("batteryPct", h.battery >= 0 ? pct + "%" : "–");
    $("batteryArc").style.strokeDashoffset = String(314.16 * (1 - pct / 100));
    $("battery").classList.toggle("low", pct <= 25 && pct > 10);
    $("battery").classList.toggle("critical", pct <= 10);
    $("bolt").hidden = !h.charging;
    $("hpCodec").hidden = !h.codec; text("hpCodec", h.codec);
    $("hpFirmware").hidden = !h.firmware; text("hpFirmware", "Firmware " + (h.firmware || ""));

    const n = h.noise;
    $("noiseCard").hidden = !n.supported;
    if (n.supported) {
      moveSeg(n.mode);
      setSlider($("ambientLevel"), n.ambientLevel);
      if (!isBusy($("ambientLevel"))) text("ambientText", String(n.ambientLevel));
      setChecked($("focusOnVoice"), n.focusOnVoice);
      $("autoAmbientRow").hidden = !n.autoAmbientSupported;
      setChecked($("autoAmbient"), n.autoAmbient);
      updateAmbientRow(n.mode);
    }

    const eq = h.eq;
    $("eqCard").hidden = !eq.supported;
    if (eq.supported) {
      const presets = eq.presets.map((p) => ({ value: p.value, label: p.name }));
      if (!presets.some((p) => p.value === eq.preset)) presets.push({ value: eq.preset, label: "Preset " + eq.preset });
      fillSelect($("eqPreset"), presets, eq.preset);
      buildBands(eq);
      $$("#eqBands .vslider").forEach((el, i) => { if (eq.bands[i] != null) setBand(el, eq.bands[i], false); });
      drawCurve();
    }

    for (const row of $$("[data-feature]")) {
      const v = h[row.dataset.feature];
      row.hidden = v == null;
      setChecked(row.querySelector("input"), v);
    }
    const sw = $("switches");
    const swKey = JSON.stringify(h.switches.map((s) => [s.slot, s.name]));
    if (sw.dataset.key !== swKey) {
      sw.dataset.key = swKey;
      sw.innerHTML = "";
      for (const s of h.switches) {
        const row = document.createElement("div");
        row.className = "row";
        row.innerHTML = `<div class="row-text"><div class="row-title"></div></div><label class="switch"><input type="checkbox"><span></span></label>`;
        row.querySelector(".row-title").textContent = s.name;
        const input = row.querySelector("input");
        input.dataset.slot = s.slot;
        input.onchange = () => hpSend("hp.switch", { slot: s.slot, on: input.checked });
        sw.appendChild(row);
      }
    }
    for (const s of h.switches) setChecked(sw.querySelector(`input[data-slot="${s.slot}"]`), s.on);

    $("volumeRow").hidden = h.volume < 0;
    if (h.volume >= 0) { setSlider($("volume"), h.volume); if (!isBusy($("volume"))) text("volumeText", String(h.volume)); }
    $("priorityRow").hidden = h.priority < 0;
    if (h.priority >= 0) $("priority").value = String(h.priority);
    $("autoPowerOffRow").hidden = h.autoPowerOff < 0;
    if (h.autoPowerOff >= 0) {
      const codes = [0, 4, 1, 2, 3, 16, 17].filter((c) => !h.autoPowerOffOptions.length || h.autoPowerOffOptions.includes(c) || c === h.autoPowerOff);
      fillSelect($("autoPowerOff"), codes.map((c) => ({ value: c, label: APO[c] })), h.autoPowerOff);
    }
    const more = A.moreControls(h);
    $("listeningRow").hidden = !more.listening;
    if (more.listening) {
      fillSelect($("listeningMode"), more.listening.modes, h.listening.mode);
      $("listeningRoomRow").hidden = h.listening.mode !== "backgroundMusic";
      $("listeningRoom").value = String(h.listening.roomSize);
      text("listeningHint", more.listening.hint);
    }
    $("noiseButtonRow").hidden = !h.noiseButton;
    if (h.noiseButton) {
      const known = Object.keys(NOISE_BUTTON).map((c) => ({ value: +c, label: NOISE_BUTTON[c] }));
      if (!NOISE_BUTTON[h.noiseButton]) known.push({ value: h.noiseButton, label: "Set in Sony's app", disabled: true });
      fillSelect($("noiseButton"), known, h.noiseButton);
    }
    $("voiceAssistantRow").hidden = !more.assistants;
    if (more.assistants) fillSelect($("voiceAssistant"), more.assistants, h.voiceAssistant.value);
    $("moreRow").hidden = !more.listening && !h.noiseButton && !more.assistants;
    $("systemCard").hidden = h.volume < 0 && h.priority < 0 && h.autoPowerOff < 0 && $("moreRow").hidden;
    applyAccess();
  }

  // What the connected model supports (hp-access.js): controls the engine would refuse are
  // greyed out with the reason and a way to the Devices page setting, controls sent only
  // because the user allowed unverified ones carry a "not verified" mark, and controls the
  // model does not support are hidden. Without the capability table (classic engine, engine
  // not ready, model not identified) every control behaves as before.
  const A = window.HpAccess;
  const firstIn = (el, sel) => (el ? el.querySelector(sel) : null);
  const ACCESS_GROUPS = [
    { key: "noise", features: ["noiseControl"], el: () => $("noiseCard"), hint: "card",
      controls: () => [...$$("#noiseSeg button"), $("ambientLevel"), $("autoAmbient"), $("focusOnVoice")], mark: (el) => firstIn(el, ".card-head h2") },
    { key: "eq", features: ["eqPresets", "equalizer"], el: () => $("eqCard"), hint: "card",
      controls: () => [$("eqPreset"), ...$$("#eqBands .vslider")], mark: (el) => firstIn(el, ".card-head h2") },
    ...["speakToChat", "dsee", "pauseWhenRemoved"].map((f) => ({ key: f, features: [f], el: () => document.querySelector(`[data-feature="${f}"]`), hint: "rowText",
      controls: (el) => $$("input", el), mark: (el) => firstIn(el, ".row-title") })),
    { key: "switches", features: ["namedSwitches"], el: () => $("switches"), hint: "prepend", ownsHidden: true,
      controls: (el) => $$("input", el), mark: (el) => firstIn(el, ".row-title") },
    { key: "volume", features: ["volume"], el: () => $("volumeRow"), hint: "append", controls: () => [$("volume")], mark: (el) => firstIn(el, ".row-title") },
    { key: "priority", features: ["connectionPriority"], el: () => $("priorityRow"), hint: "after", controls: () => [$("priority")], mark: (el) => firstIn(el, ".field-label") },
    { key: "autoPowerOff", features: ["autoPowerOff"], el: () => $("autoPowerOffRow"), hint: "after", controls: () => [$("autoPowerOff")], mark: (el) => firstIn(el, ".field-label") },
    { key: "more", features: ["listeningMode", "noiseButton", "voiceAssistant"], el: () => $("moreRow"), hint: "append",
      controls: (el) => $$("select", el), mark: (el) => $$(".field-label", el).filter((l) => !l.closest("#listeningRoomRow")) },
    { key: "powerOff", features: ["powerOff"], el: () => $("btnPowerOff"), hint: () => document.querySelector("#hpBody .device-info"), ownsHidden: true,
      controls: () => [$("btnPowerOff")], mark: () => document.querySelector("#hpBody .device-info .chips"), markText: "Power off not verified" },
  ];

  function accessHint(g, a) {
    const hint = Shell.h("div", { class: "hp-access-hint", role: "note", id: "hpAccess-" + g.key },
      Shell.h("span", { class: "hp-access-text", text: A.hintText(a) }),
      Shell.h("button", { class: "link-btn", type: "button", "data-tip": A.tipText(a), text: "Allow unverified controls on the Devices page",
        onclick: () => { if (!Shell.navigate("devices")) toast("The Devices page is not available in this version.", "error"); } }));
    return hint;
  }

  function lockControl(c, hintId, tip) {
    if (!c) return;
    if (c.classList.contains("vslider")) { c.tabIndex = -1; } else { c.disabled = true; }
    c.setAttribute("aria-disabled", "true");
    c.setAttribute("aria-describedby", hintId);
    c.dataset.hpLocked = "1";
    const look = c.closest(".switch, .select-wrap, .segmented, .eq") || c;
    look.classList.add("hp-locked");
    look.title = tip;
  }

  function unlockControl(c) {
    if (!c || !c.dataset.hpLocked) return;
    delete c.dataset.hpLocked;
    if (c.classList.contains("vslider")) c.tabIndex = 0; else c.disabled = false;
    c.removeAttribute("aria-disabled");
    c.removeAttribute("aria-describedby");
    const look = c.closest(".switch, .select-wrap, .segmented, .eq") || c;
    look.classList.remove("hp-locked");
    look.removeAttribute("title");
  }

  function applyGroup(g) {
    const el = g.el();
    if (!el) return false;
    let a;
    try { a = A.combine(g.features.map((f) => A.forFeature(hpDevices, f))); } catch (e) { console.error(e); a = { state: "normal", reason: "", model: "" }; }
    const prev = el.dataset.access || "normal";
    el.dataset.access = a.state;
    // Old hint and mark go; they are rebuilt below when still needed.
    document.getElementById("hpAccess-" + g.key)?.remove();
    for (const m of $$(`.hp-unverified-mark[data-group="${g.key}"]`)) m.remove();
    const controls = g.controls(el).filter(Boolean);
    el.classList.toggle("hp-access-blocked", a.state === "blocked");
    if (a.state !== "blocked") controls.forEach(unlockControl);
    if (a.state === "hidden") { el.hidden = true; return false; }
    if (prev === "hidden") {
      // The headphones render decides whether its own rows show; ask it again.
      if (g.ownsHidden) el.hidden = false; else return true;
    }
    if (a.state === "blocked") {
      const hint = accessHint(g, a);
      if (typeof g.hint === "function") (g.hint() || el.parentElement).append(hint);
      else if (g.hint === "card") el.querySelector(".card-head").after(hint);
      else if (g.hint === "rowText") el.querySelector(".row-text").append(hint);
      else if (g.hint === "prepend") el.prepend(hint);
      else if (g.hint === "append") el.append(hint);
      else el.after(hint);
      controls.forEach((c) => lockControl(c, hint.id, A.tipText(a)));
    } else if (a.state === "unverified") {
      const targets = g.key === "switches" ? $$(".row-title", el) : [].concat(g.mark(el));
      for (const t of targets.filter(Boolean)) {
        t.append(Shell.h("span", { class: "tag warn hp-unverified-mark", "data-group": g.key, tabindex: "0", role: "note", "data-tip": A.tipText(a), "aria-label": A.tipText(a), text: g.markText || "not verified" }));
      }
    }
    return false;
  }

  let applying = false;
  function applyAccess() {
    if (applying) return;
    applying = true;
    let again = false;
    try {
      for (const g of ACCESS_GROUPS) again = applyGroup(g) || again;
      if (hp && hp.connected && hp.noise && hp.noise.supported) updateAmbientRow(hp.noise.mode);
    } finally { applying = false; }
    if (again && hp) renderHeadphones(hp);
  }

  function renderDevices(d) {
    hpDevices = d && typeof d === "object" ? d : null;
    applyAccess();
  }
  // The table comes with every headphones change; ask once when the page opens if it has
  // not come yet. The classic engine has no devices.* commands, which leaves the page as it was.
  Shell.onShow("headphones", () => {
    if (hpDevices) return;
    B.request("devices.list", {}, 10000).then(renderDevices).catch(() => {});
  });

  // ----------------------------------------------------------- settings page

  B.getAutostart().then((on) => setChecked($("autostart"), on)).catch(() => {});
  $("autostart").onchange = (e) => {
    B.setAutostart(e.target.checked)
      .then((on) => setChecked(e.target, on))
      .catch((err) => { setChecked(e.target, !e.target.checked); toast("Could not change start with Windows: " + err, "error"); });
  };

  // ------------------------------------------------------------------ events

  B.on("state", renderState);
  B.on("headphones", renderHeadphones);
  B.on("devices", renderDevices);
  // Another engine (or a restarted one) may not publish the table: forget the old one.
  B.on("engineInfo", (info) => { if (!info || !Array.isArray(info.capabilities) || !info.capabilities.includes("devices.capabilities")) renderDevices(null); });
  B.on("status", renderStatus);
  B.on("error", (e) => toast(e.message || "Something went wrong.", "error"));
  B.on("down", (e) => { renderDevices(null); toast(e.message, "error"); });
  B.on("devices.batteryAlert", (a) => toast((a && a.message) || "Headphone battery is low.", "warn"));
  B.on("notice", (e) => { forcedClassic = true; toast(e.message); });
  window.addEventListener("error", (e) => toast("Something went wrong in the window: " + e.message, "error"));
  window.addEventListener("unhandledrejection", (e) => toast(String(e.reason), "error"));

  $$(".slider").forEach(paintSlider);
  B.snapshot().then((snap) => {
    if (snap && snap.forcedClassic) forcedClassic = true;
    if (snap && snap.down) toast(snap.down.message, "error");
    if (snap && snap.state) renderState(snap.state);
    if (snap && snap.headphones) renderHeadphones(snap.headphones);
  }).catch(() => {});
  B.send({ cmd: "hello" });
  // shell.js shows the window once the sections are loaded and the first one is drawn.
})();
