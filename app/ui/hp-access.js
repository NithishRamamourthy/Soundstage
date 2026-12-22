// Headphones page: how each control should look on the connected model, from the capability
// table the Rust engine publishes in its `devices` event (docs/hardware-abstraction.md).
// Pure functions only (no DOM), so tools/test-ui-pages.js can test them; app.js applies them.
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

  return { forFeature, combine, hintText, tipText, COMMAND_FEATURE };
})();
