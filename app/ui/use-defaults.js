// "Use Soundstage defaults" in the window: the switch on the Spatial audio page's Sound card
// (app.js), its mirror on the Calibration page, and the note the EQ, Room and HRTF library
// pages show while the defaults play. The engine reports the switch as the state event's
// `useDefaults` (docs/protocol.md#use-soundstage-defaults); an engine without it has no
// switch and nothing here shows.
//
//   info(state)            the state's useDefaults object, or null (older engine).
//   summary(ud)            what plays while it is on, in words, from the engine's `covers`.
//   pageNote(ud, page)     the note for "eq", "room", "hrtf" or "calibration" while it is on,
//                          or "" when the page's settings are not covered or it is off.
//   earQuick(state)        the ear profile shortcut: { action: "default" | "back", id, label }
//                          or null.
//   set(api, on)           sends defaults.set; resolves with the reply, toasts a failure.
//   banner(api, page)      { el, destroy }: a note that shows while the defaults play, with a
//                          button that switches them off. For pages that build their DOM once.
"use strict";

(() => {
  const info = (state) => (state && state.useDefaults && typeof state.useDefaults === "object" ? state.useDefaults : null);
  const covers = (ud, what) => !!ud && Array.isArray(ud.covers) && ud.covers.includes(what);

  function summary(ud) {
    if (!ud) return "";
    const parts = [];
    const ear = ud.defaultEarProfileName || ud.defaultEarProfile || "the built-in profile";
    if (covers(ud, "earProfile")) parts.push("the default ear profile (" + ear + ")");
    if (covers(ud, "room")) parts.push(covers(ud, "matchDirect") ? "the default room and tone match" : "the default room");
    if (covers(ud, "processing")) parts.push("a fresh Soundstage processing chain with the EQ off");
    if (covers(ud, "headphoneCorrection")) parts.push("no headphone correction");
    if (!parts.length) return "";
    const list = parts.length === 1 ? parts[0] : parts.slice(0, -1).join(", ") + " and " + parts[parts.length - 1];
    return "Plays " + list + ". Your own choices stay saved and come back when you switch this off.";
  }

  const NOTES = {
    eq: ["processing", "Soundstage defaults are on, so this EQ and the processing below are not playing. Changes you make here are saved for when you switch the defaults off."],
    room: ["room", "Soundstage defaults are on, so the default room plays instead of these settings. Changes you make here are saved for when you switch the defaults off."],
    hrtf: ["earProfile", "Soundstage defaults are on, so the default ear profile plays whichever one you pick here. Your pick is saved for when you switch the defaults off."],
    calibration: ["headphoneCorrection", "Soundstage defaults are on, so no headphone correction plays and the default ear profile is used. Your corrections and the profile you choose are saved for when you switch the defaults off."],
  };

  function pageNote(ud, page) {
    const n = NOTES[page];
    if (!ud || !ud.enabled || !n) return "";
    if (page === "calibration") return covers(ud, "headphoneCorrection") ? n[1] : covers(ud, "earProfile") ? NOTES.hrtf[1] : "";
    return covers(ud, n[0]) ? n[1] : "";
  }

  function earQuick(state) {
    const ud = info(state);
    if (!ud || !state.settings) return null;
    const current = state.settings.earProfile;
    const def = ud.defaultEarProfile;
    if (!def) return null;
    if (current !== def) return { action: "default", id: def, label: "Use the default (" + (ud.defaultEarProfileName || def) + ")" };
    if (ud.previousEarProfile) return { action: "back", id: ud.previousEarProfile, label: "Back to " + (ud.previousEarProfileName || ud.previousEarProfile) };
    return null;
  }

  function set(api, on) {
    return api.request("defaults.set", { enabled: !!on }, 8000).catch((e) => {
      if (api.toast) api.toast((e && e.message) || "Could not change Soundstage defaults.", "error");
      throw e;
    });
  }

  function banner(api, page) {
    const el = document.createElement("div");
    el.className = "callout defaults-note";
    el.setAttribute("role", "note");
    el.hidden = true;
    const text = document.createElement("span");
    const btn = document.createElement("button");
    btn.className = "btn small";
    btn.type = "button";
    btn.textContent = "Use my settings";
    btn.onclick = () => { btn.disabled = true; set(api, false).catch(() => {}).finally(() => { btn.disabled = false; }); };
    el.append(text, btn);
    const update = (state) => {
      const note = pageNote(info(state), page);
      el.hidden = !note;
      if (text.textContent !== note) text.textContent = note;
    };
    update(api.state ? api.state() : null);
    const off = api.on ? api.on("state", update) : null;
    return { el, destroy: () => { if (typeof off === "function") off(); el.remove(); } };
  }

  window.UseDefaults = { info, summary, pageNote, earQuick, set, banner };
})();
