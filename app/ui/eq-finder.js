// "Find your EQ" on the EQ page: music plays while the user picks, round by round, the
// version that sounds best, then fine-tunes the result and saves it as a preset. The engine
// plays every choice equally loud and keeps the user's own EQ untouched until it is saved
// (`fx.audition`, docs/dsp-and-room.md). window.EqFinder.card(api, onSaved) returns { el, destroy }.
"use strict";

(() => {
  const FLAT = Array(10).fill(0);
  const BANDS = [["31 Hz", "Rumble"], ["63 Hz", "Deep bass"], ["125 Hz", "Bass"], ["250 Hz", "Warmth"], ["500 Hz", "Body"], ["1 kHz", "Voices"], ["2 kHz", "Presence"], ["4 kHz", "Clarity"], ["8 kHz", "Brightness"], ["16 kHz", "Air"]];
  const times = (shape, k) => shape.map((g) => g * k);
  // Gains per round, added to what was picked so far. The unchanged sound is always one of
  // the choices; `strength` scales the picks so far instead.
  const BASS = [6, 6, 4, 1.5, 0, 0, 0, 0, 0, 0], VOICE = [0, 0, -1, -1, 1, 3, 3.5, 2, 0, 0], TREBLE = [0, 0, 0, 0, 0, 0, 1, 4, 6, 6];
  const ROUNDS = [
    { title: "Overall sound", ask: "Which one sounds best to you?", add: [FLAT, [4, 4, 3, 1.5, 0, 0, -1, -2, -2, -2], [-2, -2, -1, 0, 0, 0, 1, 3, 4, 4], [-3, -2, -1, 0, 2, 3, 3, 1, 0, 0], [5, 4, 2, 0, -1, -1, 0, 2, 4, 4]] },
    { title: "Bass", ask: "Listen to the drums and bass. Which has the right weight?", add: [-1, -0.5, 0, 0.5, 1].map((k) => times(BASS, k)) },
    { title: "Voices", ask: "Listen to the voice or lead. Which sounds most natural?", add: [-1, -0.5, 0, 0.5, 1].map((k) => times(VOICE, k)) },
    { title: "Treble", ask: "Listen to the cymbals and detail. Which is clear without being sharp?", add: [-1, -0.5, 0, 0.5, 1].map((k) => times(TREBLE, k)) },
    { title: "How much", ask: "The same sound, weaker and stronger. Which would you listen to all day?", strength: [0.5, 1, 1.4] },
  ];
  const limit = (g) => Math.min(12, Math.max(-12, Math.round(g * 10) / 10));

  /** The choices of a round: [{ gains, same }], where `same` changes nothing. */
  function choices(round, base) {
    const list = round.strength
      ? round.strength.map((k) => ({ gains: times(base, k).map(limit), same: k === 1 }))
      : round.add.map((add) => ({ gains: add.map((g, i) => limit(base[i] + g)), same: add.every((g) => g === 0) }));
    // Nothing picked so far: every strength is the same sound.
    return round.strength && base.every((g) => g === 0) ? list.filter((c) => c.same) : list;
  }
  /** Fisher-Yates: the order must not give away which choice is which. */
  function shuffled(list, random) {
    const a = list.slice();
    for (let i = a.length - 1; i > 0; i--) { const j = Math.floor((random || Math.random)() * (i + 1)); [a[i], a[j]] = [a[j], a[i]]; }
    return a;
  }
  /** "My EQ", or "My EQ 2"... when that name is taken. */
  function freeName(taken) {
    const used = new Set((taken || []).map((n) => n.toLowerCase()));
    for (let i = 1; ; i++) { const n = i === 1 ? "My EQ" : "My EQ " + i; if (!used.has(n.toLowerCase())) return n; }
  }

  function h(tag, props, ...kids) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(props || {})) {
      if (v == null || v === false) continue;
      if (k === "text") el.textContent = v;
      else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
      else if (k === "value" || k === "disabled") el[k] = v;
      else el.setAttribute(k, v === true ? "" : String(v));
    }
    el.append(...kids.flat().filter((c) => c != null && c !== false));
    return el;
  }

  function card(api, onSaved) {
    let step = -1;            // -1 not running, ROUNDS.length the result
    let picked = [];          // gains after each round
    let list = [];            // this round's choices, in the order shown
    let sel = 0;
    let result = FLAT;
    let hearing = "result";   // on the result step: "result" or "flat"
    let music = true;
    let name = "";
    let alive = true, busy = false;
    let queued = null, sending = null;

    const body = h("div", { class: "eqf-body" });
    const el = h("section", { class: "card eqf", "data-search": "eq-find" },
      h("div", { class: "card-head" }, h("div", null, h("h2", { text: "Find your EQ" }),
        h("p", { class: "hint", text: "Music plays while you pick the version you like best, five quick rounds. Then fine-tune your EQ and save it." }))),
      body);

    // ---------------------------------------------------------------- engine
    const wanted = () => (step === ROUNDS.length ? (hearing === "flat" ? FLAT : result) : list[sel].gains);
    /** Plays what is selected. While one request is on its way only the newest waits. */
    function play() {
      queued = { on: true, gains: wanted(), music };
      if (!sending) sending = pump().finally(() => { sending = null; });
      return sending;
    }
    async function pump() {
      while (queued) {
        const args = queued;
        queued = null;
        try { await api.request("fx.audition", args, 15000); }
        catch (e) { queued = null; if (alive && step >= 0) { api.toast(e.message || String(e), "error"); stop(); } }
      }
    }
    /** Ends the listening; the engine plays the user's own EQ (and live audio) again. */
    async function stop() {
      step = -1;
      queued = null;
      if (alive) render();
      if (sending) await sending;
      await api.request("fx.audition", { on: false }, 15000).catch(() => {});
    }

    // ----------------------------------------------------------------- steps
    function open(n) {
      step = n;
      if (n < ROUNDS.length) {
        const base = n ? picked[n - 1] : FLAT;
        list = shuffled(choices(ROUNDS[n], base));
        if (list.length < 2) { next(base); return; }
        sel = 0;
      } else {
        result = picked[n - 1].slice();
        hearing = "result";
      }
      render(true);
      play();
    }
    function next(gains) { picked[step] = gains; open(step + 1); }
    function back() {
      let n = step - 1;
      // The strength round is skipped when nothing was picked.
      if (n === ROUNDS.length - 1 && picked[n - 1].every((g) => g === 0)) n--;
      open(n);
    }
    async function start() {
      busy = true; render();
      let fx = null;
      try { fx = await api.request("fx.get", {}, 8000); } catch (e) { api.toast(e.message || String(e), "error"); }
      busy = false;
      if (!alive) return;
      if (!fx) { render(); return; }
      name = freeName([].concat(fx.userPresets || [], fx.builtinPresets || []));
      picked = [];
      open(0);
    }
    async function save() {
      const want = name.trim();
      if (!want) { api.toast("Type a name for your EQ first.", "error"); return; }
      busy = true; render();
      try {
        const fx = await api.request("fx.get", {}, 8000);
        if ((fx.userPresets || []).concat(fx.builtinPresets || []).some((n) => n.toLowerCase() === want.toLowerCase())) throw new Error(`You already have a preset called “${want}”. Choose another name.`);
        await api.request("fx.set", { config: { enabled: true, eq: { enabled: true, mode: "Graphic", graphicGains: result, preset: "Custom", preampDb: 0, autoPreamp: true } } }, 8000);
        await api.request("fx.savePreset", { name: want }, 8000);
        api.toast(`Saved “${want}”. It is your EQ now.`);
        busy = false;
        await stop();
        onSaved();
      } catch (e) {
        busy = false;
        api.toast(e.message || String(e), "error");
        if (alive) render();
      }
    }

    // ---------------------------------------------------------------- render
    const btn = (text, onclick, cls, disabled) => h("button", { class: "btn " + (cls || ""), type: "button", onclick, disabled: !!disabled || busy, text });
    const choice = (label, on, onclick) => h("button", { class: "eqf-choice" + (on ? " active" : ""), type: "button", "aria-pressed": on ? "true" : "false", onclick }, h("span", { class: "eqf-letter", text: label }), h("span", { class: "eqf-now", text: on ? "Playing" : "Listen" }));
    function setMusic(on) { if (music !== on) { music = on; render(); play(); } }
    function sourceRow() {
      const st = api.state() || {};
      const needLive = !music && !st.isOn;
      return h("div", { class: "eqf-source" },
        h("div", { class: "segmented two small", role: "group", "aria-label": "What plays" },
          h("button", { type: "button", class: music ? "active" : "", "aria-pressed": String(music), onclick: () => setMusic(true), text: "Demo music" }),
          h("button", { type: "button", class: music ? "" : "active", "aria-pressed": String(!music), onclick: () => setMusic(false), text: "My own music" })),
        music ? h("span", { class: "hint", text: "Tip: songs you know well work even better." })
          : needLive ? btn("Turn on spatial audio", () => api.request("setSpatial", { on: true }, 15000).catch((e) => api.toast(e.message, "error")), "small")
            : h("span", { class: "hint", text: "Play a song in any app, then compare." }));
    }
    function render(focus) {
      // A redraw must not take the keyboard away from the control in use.
      const at = body.contains(document.activeElement) ? [...body.querySelectorAll("button, input")].indexOf(document.activeElement) : -1;
      body.textContent = "";
      const st = api.state() || {};
      el.classList.toggle("eqf-on", step >= 0);
      if (step < 0) {
        const classic = st.engine === "classic";
        body.append(h("div", { class: "eqf-foot" }, btn("Start", start, "primary", classic),
          h("span", { class: "hint", text: classic ? "Needs the Rust engine (Settings > Engine)." : "Turn off the headphones' own EQ first, so the two do not add up." })));
        return;
      }
      const last = step === ROUNDS.length;
      const r = ROUNDS[step];
      const heading = h("h3", { tabindex: "-1", text: last ? "Your EQ" : r.title });
      body.append(
        h("div", { class: "eqf-steps", role: "img", "aria-label": last ? "All rounds done" : `Round ${step + 1} of ${ROUNDS.length}` }, ROUNDS.map((_, i) => h("span", { class: i < step ? "done" : i === step ? "now" : "" }))),
        heading,
        h("p", { class: "hint", text: last ? "Compare it with no EQ and move any band until it is right." : r.ask + " Switch as often as you like; all play equally loud." }),
        sourceRow());
      if (!last) {
        body.append(
          h("div", { class: "eqf-choices" }, list.map((c, i) => choice("ABCDE"[i], i === sel, () => { sel = i; render(); play(); }))),
          h("div", { class: "eqf-foot" },
            step > 0 && btn("Back", back),
            btn("Cancel", stop),
            h("span", { class: "eqp-flex" }),
            btn("They sound the same", () => next(list.find((c) => c.same).gains)),
            btn("Pick " + "ABCDE"[sel], () => next(list[sel].gains), "primary")));
      } else {
        const nameIn = h("input", { type: "text", class: "eqp-text eqf-name", maxlength: "40", value: name, "aria-label": "Name for your EQ", oninput: (e) => { name = e.target.value; } });
        body.append(
          h("div", { class: "eqf-choices two" },
            choice("Your EQ", hearing === "result", () => { hearing = "result"; render(); play(); }),
            choice("No EQ", hearing === "flat", () => { hearing = "flat"; render(); play(); })),
          h("div", { class: "eqf-bands" }, BANDS.map(([hz, what], i) => {
            const text = (g) => (g > 0 ? "+" : g < 0 ? "−" : "") + Math.abs(g).toFixed(1);
            const val = h("span", { class: "eqf-val", text: text(result[i]) });
            const input = h("input", { type: "range", class: "slider", min: -12, max: 12, step: 0.5, value: result[i], "aria-label": `${what}, ${hz}` });
            const show = () => { input.style.setProperty("--p", ((result[i] + 12) / 24) * 100 + "%"); input.setAttribute("aria-valuetext", text(result[i]) + " dB"); val.textContent = text(result[i]); };
            show();
            input.addEventListener("input", () => {
              result[i] = +input.value;
              show();
              if (hearing === "flat") { hearing = "result"; render(); }
              play();
            });
            return h("label", { class: "eqf-band" }, h("span", null, h("b", { text: what }), " ", h("small", { text: hz })), input, val);
          })),
          h("div", { class: "eqf-foot" },
            btn("Back", back),
            btn("Cancel", stop),
            h("span", { class: "eqp-flex" }),
            nameIn,
            btn("Save and use", save, "primary")),
          h("p", { class: "hint", text: "Saving replaces the EQ below. Save that one as a preset first if you want to keep it." }));
      }
      if (focus) heading.focus({ preventScroll: true });
      else if (at >= 0) { const f = body.querySelectorAll("button, input")[at]; if (f) f.focus({ preventScroll: true }); }
    }

    let shown = "";
    const offState = api.on("state", (st) => {
      if (!st) return;
      if (step >= 0 && !sending && !busy) {
        // The engine restarted, or the test sound or spatial audio took the music's place.
        if (st.audition === null) { step = -1; render(); return; }
        if (st.audition === "live" && music) { music = false; render(); return; }
      }
      const key = `${st.isOn}|${st.engine}`;
      if (key !== shown) { shown = key; if (step < ROUNDS.length) render(); }
    });
    // Left open by a page that was reloaded: give the user their own EQ back.
    if ((api.state() || {}).audition) stop(); else render();

    return {
      el,
      destroy() {
        const running = step >= 0;
        alive = false;
        if (typeof offState === "function") offState();
        if (running) stop();
      },
    };
  }

  window.EqFinder = { card, _test: { ROUNDS, choices, shuffled, freeName, FLAT } };
})();
