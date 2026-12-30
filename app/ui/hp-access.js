// Headphones page: how each control should look on the connected model, from the capability
// table the Rust engine publishes in its `devices` event (docs/hardware-abstraction.md).
// Pure functions only (no DOM), so tools/test-ui-pages.js can test them; app.js applies them.
// Also what every page says about headphones that are not a supported Sony model.
//
//   normal      supported on this model, or nothing is known (classic engine, engine not
//               ready, model not identified): the page behaves as before.
//   blocked     not verified on this model and "Allow unverified controls" is off: the engine
//               refuses the command, so the control is greyed out with the reason and a way
//               to the Devices page setting.
//   unverified  not verified, but the user allowed unverified controls: usable, with a small
//               "not verified" mark.
//   hidden      the model does not support it at all.
"use strict";

window.HpAccess = (() => {
  const RANK = { normal: 0, unverified: 1, blocked: 2, hidden: 3 };

  /** The capability id each kind of hp.* command changes (the Rust engine's
   *  capabilities::feature_of_command). */
  const COMMAND_FEATURE = {
    "hp.noise": "noiseControl", "hp.toggleNoise": "noiseControl", "hp.setNoiseMode": "noiseControl",
    "hp.eqPreset": "eqPresets", "hp.eqBands": "equalizer", "hp.speakToChat": "speakToChat", "hp.dsee": "dsee",
    "hp.pauseWhenRemoved": "pauseWhenRemoved", "hp.priority": "connectionPriority", "hp.autoPowerOff": "autoPowerOff",
    "hp.volume": "volume", "hp.switch": "namedSwitches", "hp.powerOff": "powerOff",
    "hp.listeningMode": "listeningMode", "hp.noiseButton": "noiseButton", "hp.voiceAssistant": "voiceAssistant",
  };

  const NORMAL = Object.freeze({ state: "normal", reason: "", model: "" });

  /** How a control that changes `featureId` should look, given the latest `devices` event
   *  data (or null). Never throws. */
  function forFeature(devices, featureId) {
    if (!devices || typeof devices !== "object" || !Array.isArray(devices.capabilities)) return NORMAL;
    const model = typeof devices.model === "string" ? devices.model : "";
    // Not identified, or no headset connected yet: keep the page as it was.
    if (!model || model === "unknown" || !devices.current) return NORMAL;
    const cap = devices.capabilities.find((c) => c && typeof c === "object" && c.id === featureId);
    if (!cap) return NORMAL;
    const reason = typeof cap.reason === "string" ? cap.reason : "";
    if (cap.status === "supported") return { state: "normal", reason, model };
    if (cap.status === "unsupported") return { state: "hidden", reason, model };
    if (cap.status === "unverified") return { state: devices.allowUnverified === true ? "unverified" : "blocked", reason, model };
    return NORMAL;
  }

  /** One look for a group of controls (the equaliser's presets and bands): the most
   *  restrictive of them, but hidden only when every one is hidden. */
  function combine(list) {
    const shown = list.filter((a) => a.state !== "hidden");
    if (!shown.length) return list[0] || NORMAL;
    return shown.reduce((a, b) => (RANK[b.state] > RANK[a.state] ? b : a));
  }

  /** The short line shown under a greyed-out control. */
  function hintText(a) {
    return "Not verified on the " + (a.model || "connected model") + ", so Soundstage does not send it.";
  }

  /** The tooltip of the "not verified" mark and of a greyed-out control. */
  function tipText(a) {
    if (a.state === "unverified") return "Not verified on the " + (a.model || "connected model") + ". Sent because you allowed unverified controls on the Devices page; it may do nothing or behave differently.";
    return a.reason || hintText(a);
  }

  /** The listening mode and voice assistant choices for the `headphones` event, or null for
   *  each the headset did not report. A listening mode the headset does not allow now, and an
   *  assistant while a listening mode is on, are disabled: the engine refuses them too. */
  function moreControls(hp) {
    const l = hp.listening, v = hp.voiceAssistant;
    let listening = null, assistants = null;
    if (l) {
      const modes = [{ value: "standard", label: "Standard" }];
      for (const [value, label] of [["backgroundMusic", "Background music"], ["cinema", "Cinema"]]) {
        if (typeof l[value] === "boolean") modes.push({ value, label, disabled: !l[value] && l.mode !== value });
      }
      const off = modes.filter((m) => m.disabled).map((m) => m.label);
      listening = { modes, hint: off.length
        ? "The headphones do not allow " + off.join(" or ") + " right now. This happens on calls, with a voice assistant set, or while another listening mode is on."
        : "Done by the headphones, on top of what Soundstage does. Their equaliser is off in modes other than Standard." };
    }
    if (v) {
      const busy = !!l && l.mode !== "standard";
      assistants = v.options.map((o) => ({ value: o.value, label: o.name, disabled: o.value !== v.value && (!v.available || (busy && o.value !== 0xFF)) }));
      if (!assistants.some((o) => o.value === v.value)) assistants.push({ value: v.value, label: "Set on another device", disabled: true });
    }
    return { listening, assistants };
  }

  // Headphones that are not a supported Sony model still play everything; only the headset's
  // own controls and head tracking are missing. The engines name them in the `headphones`
  // event's `audioOnly` (absent from older engines).
  const WORKS = "Spatial audio, ear profiles, Soundstage EQ, room acoustics and the app mixer work with any headphones.";
  const NEEDS_SONY = "Head tracking and headset controls need a supported Sony model.";

  /** The name of the connected headphones Soundstage can only play to, or "". */
  function audioOnlyName(hp) {
    return hp && !hp.connected && typeof hp.audioOnly === "string" ? hp.audioOnly.trim() : "";
  }

  /** The same name while no head tracker sends anything (`tracking` and `status` are the
   *  latest events or null), else "": a sensor that does stream is never talked away. */
  function noTracker(hp, tracking, status) {
    if (status && status.trackerRate >= 1) return "";
    if (tracking && ["Connecting", "Streaming", "Stalled"].includes(tracking.state)) return "";
    return audioOnlyName(hp);
  }

  function trackingNote(name) {
    return "Head tracking is not available with \u201c" + name + "\u201d: it needs a supported Sony model. The speakers turn with your head; everything else works.";
  }

  /** The Fix tracker banner's text. */
  function trackerText(blocked) {
    return blocked
      ? "Windows could not start your headphones\u2019 motion sensor. This happens each time they are paired. Fix tracker repairs it, with one administrator prompt."
      : "No head-tracking data is arriving. Head tracking needs a supported Sony model; with one, Windows sometimes leaves the motion sensor switched off after a restart.";
  }

  /** Playback devices for a headphones selector: headphones and headsets first, virtual
   *  devices last, otherwise as the engine lists them (an older engine sends no kind). */
  function headphonesFirst(devices) {
    const rank = (d) => ({ headphones: 0, headset: 1, virtual: 3 }[d.kind] ?? 2);
    return devices.slice().sort((a, b) => rank(a) - rank(b));
  }

  /** The line under the headphones selector when the output in use is a speaker. */
  function outputHint(devices, outputId) {
    const out = devices.find((d) => d.id === outputId);
    return out && out.kind === "speakers" ? "This output is a speaker, and spatial audio is made for headphones. Soundstage switches to headphones when they connect, unless you have picked an output here." : "";
  }

  return { forFeature, combine, moreControls, hintText, tipText, COMMAND_FEATURE, WORKS, NEEDS_SONY, audioOnlyName, noTracker, trackingNote, trackerText, headphonesFirst, outputHint };
})();
