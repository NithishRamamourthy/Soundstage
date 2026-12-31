// Browser preview only: made-up engine answers for the speakers, eq, room, hrtf, devices and
// mixer pages and the Calibration page's headphone correction,
// so their design can be worked on in a plain browser without Windows or the engine.
// Nothing here runs inside the Soundstage app: it registers only when bridge.js runs its
// preview (window.Bridge.preview === true) and offers the preview hooks
// (Bridge.previewResponders, Bridge.previewEmit). Every page shows a "Preview" badge then.
//
// A responder is `previewResponders[cmd] = (args) => result`; it may return a Promise and
// throws an Error with a `.code` to refuse (see pages/README.md).
"use strict";

(() => {
  const B = window.Bridge;
  if (!(B && B.preview && B.previewResponders)) return;
  const R = B.previewResponders;
  const emit = (type, data) => { if (typeof B.previewEmit === "function") B.previewEmit(type, JSON.parse(JSON.stringify(data))); };
  // "Use Soundstage defaults" (bridge.js keeps it in the state): the fx and correction
  // answers say so the way the Rust engine does, and are sent again when it changes.
  let defaultsOn = false;
  B.on("state", (st) => {
    const on = !!(st && st.useDefaults && st.useDefaults.enabled);
    if (on === defaultsOn) return;
    defaultsOn = on;
    setTimeout(() => { emit("fx", fxData()); emit("correction", hpcData()); }, 10);
  });
  const refuse = (code, message) => { throw Object.assign(new Error(message), { code }); };
  const notInPreview = () => refuse("unsupported", "Not available in the browser preview.");
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  const copy = (v) => JSON.parse(JSON.stringify(v));

  // ------------------------------------------------------------ spatial.*
  const CHANNELS = ["FL", "FR", "FC", "LFE", "BL", "BR", "FLC", "FRC", "BC", "SL", "SR", "TC", "TFL", "TFC", "TFR", "TBL", "TBC", "TBR"];
  const PRESETS = ["Auto", "Stereo", "Quadraphonic", "5.1", "7.1", "7.1.4", "Custom"];
  const spk = (channel, azimuth, elevation) => ({ channel, azimuth, elevation, distance: 2, gainDb: 0, mute: false, solo: false });
  const seven = () => [spk("FL", -30, 0), spk("FR", 30, 0), spk("FC", 0, 0), spk("LFE", 0, 0), spk("BL", -150, 0), spk("BR", 150, 0), spk("SL", -90, 0), spk("SR", 90, 0)];
  const STANDARD = {
    Stereo: () => [spk("FL", -30, 0), spk("FR", 30, 0)],
    Quadraphonic: () => [spk("FL", -45, 0), spk("FR", 45, 0), spk("BL", -135, 0), spk("BR", 135, 0)],
    "5.1": () => [spk("FL", -30, 0), spk("FR", 30, 0), spk("FC", 0, 0), spk("LFE", 0, 0), spk("SL", -110, 0), spk("SR", 110, 0)],
    "7.1": seven,
    "7.1.4": () => seven().concat([spk("TFL", -45, 45), spk("TFR", 45, 45), spk("TBL", -135, 45), spk("TBR", 135, 45)]),
  };
  // The preview source is 7.1 (as bridge.js's preview state says).
  const SOURCE = ["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"];
  const AUTO_AZ = { FL: -30, FR: 30, FC: 0, LFE: 0, BL: -150, BR: 150, SL: -90, SR: 90 };
  const spatial = { preset: "7.1", speakers: seven(), airAbsorption: true, nearField: false, propagationDelay: false, speakerTest: null };
  function layoutData() {
    const solo = spatial.speakers.some((s) => s.solo);
    const mapping = SOURCE.map((name) => {
      const s = spatial.speakers.find((x) => x.channel === name);
      if (spatial.preset === "Auto") {
        const adj = s || spk(name, 0, 0);
        const silent = adj.mute || (solo && !adj.solo);
        return { name, isLfe: name === "LFE", azimuth: AUTO_AZ[name], elevation: 0, distance: adj.distance, gain: silent ? 0 : Math.pow(10, adj.gainDb / 20), silent };
      }
      const silent = !s || s.mute || (solo && !s.solo);
      return { name, isLfe: name === "LFE", azimuth: s ? s.azimuth : 0, elevation: s ? s.elevation : 0, distance: s ? s.distance : 2, gain: silent ? 0 : Math.pow(10, s.gainDb / 20), silent };
    });
    return Object.assign(copy(spatial), { presets: PRESETS, channels: CHANNELS, referenceDistance: 2, distanceRange: [0.25, 20], gainRange: [-60, 12], mapping });
  }
  R["spatial.getLayout"] = () => layoutData();
  R["spatial.setLayout"] = (a) => {
    let next = copy(spatial);
    if (a.preset !== undefined && a.speakers === undefined) {
      if (a.preset === "Auto") next = Object.assign(next, { preset: "Auto", speakers: [] });
      else if (STANDARD[a.preset]) next = Object.assign(next, { preset: a.preset, speakers: STANDARD[a.preset]() });
      else refuse("invalid_argument", `unknown layout preset "${a.preset}"`);
    } else {
      if (a.preset !== undefined) { if (!PRESETS.includes(a.preset)) refuse("invalid_argument", `unknown layout preset "${a.preset}"`); next.preset = a.preset; }
      if (a.speakers !== undefined) {
        const seen = new Set();
        next.speakers = a.speakers.map((s) => {
          if (!CHANNELS.includes(s.channel)) refuse("invalid_argument", `unknown speaker channel "${s.channel}"`);
          if (seen.has(s.channel)) refuse("invalid_argument", `speaker channel ${s.channel} is listed twice`);
          seen.add(s.channel);
          const az = +s.azimuth || 0;
          return { channel: s.channel, azimuth: az - 360 * Math.round(az / 360), elevation: clamp(+s.elevation || 0, -90, 90), distance: clamp(s.distance == null ? 2 : +s.distance, 0.25, 20), gainDb: clamp(+s.gainDb || 0, -60, 12), mute: !!s.mute, solo: !!s.solo };
        });
      }
      if (next.preset === "Custom" && !next.speakers.length) refuse("invalid_argument", "a custom layout needs at least one speaker");
      const std = STANDARD[next.preset] && STANDARD[next.preset]();
      if (std) {
        const same = std.length === next.speakers.length && std.every((p) => next.speakers.some((s) => s.channel === p.channel && Math.abs(s.azimuth - p.azimuth) < 0.01 && Math.abs(s.elevation - p.elevation) < 0.01));
        if (!same) next.preset = "Custom";
      }
    }
    for (const k of ["airAbsorption", "nearField", "propagationDelay"]) if (typeof a[k] === "boolean") next[k] = a[k];
    Object.assign(spatial, next);
    const d = layoutData();
    emit("spatial.layout", d);
    return d;
  };
  R["spatial.testSpeaker"] = (a) => {
    const s = spatial.speakers.find((x) => x.channel === a.channel);
    if (spatial.preset !== "Auto" && (!s || s.mute)) refuse("invalid_argument", `${a.channel} is muted, not soloed or not in this layout`);
    spatial.speakerTest = spatial.speakerTest === a.channel ? null : a.channel;
    return layoutData();
  };

  // -------------------------------------------------------------- hrtf.*
  const MIT = "Bill Gardner and Keith Martin, \"HRTF Measurements of a KEMAR Dummy-Head Microphone\", MIT Media Lab Perceptual Computing Technical Report #280, 1994.";
  // The bundled profiles as assets/ear-profiles/index.json lists them (tools/test-ui-pages.js
  // checks that the two agree). [id, name, dataset, subject, kind, ITD (us), measured
  // directions, rings, directions, recommended]
  const DATASETS = {
    "SADIE II": { licence: "Apache-2.0", sourceUrl: "https://zenodo.org/records/12092466", measuredRate: 48000, distanceM: 1.2, attribution: "C. Armstrong, L. Thresh, D. Murphy and G. Kearney, \"A Perceptual Evaluation of Individual and Non-Individual HRTFs: A Case Study of the SADIE II Database\", Applied Sciences 8(11), 2029, 2018. SADIE II Database, Audio Lab, University of York, Apache License 2.0. Repacked by tools/ear-profiles/build.py (half sphere, diffuse-field equalized, 192 samples)." },
    HUTUBS: { licence: "CC-BY-4.0", sourceUrl: "https://doi.org/10.14279/depositonce-8487", measuredRate: 44100, distanceM: 1.47, attribution: "F. Brinkmann, M. Dinakaran, R. Pelzer, P. Grosche, D. Voss and S. Weinzierl, \"A cross-evaluated database of measured and simulated HRTFs including 3D head meshes, anthropometric features, and headphone impulse responses\", J. Audio Eng. Soc. 67(9), 705-718, 2019. The HUTUBS head-related transfer function (HRTF) database, Technische Universitaet Berlin, 2019, https://doi.org/10.14279/depositonce-8487, licensed under CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/). Changed: measured HRIRs resampled and repacked by tools/ear-profiles/build.py (half sphere, diffuse-field equalized, 192 samples at 48 kHz)." },
    "Viking v2": { licence: "CC-BY-4.0", sourceUrl: "https://zenodo.org/records/4160401", measuredRate: 48000, distanceM: 1, attribution: "S. Spagnol, R. Miccini and R. Unnthorsson, \"The Viking HRTF dataset v2\", Zenodo, 2020, https://doi.org/10.5281/zenodo.4160401 (first described in S. Spagnol, K. B. Purkhus, S. K. Bjornsson and R. Unnthorsson, \"The Viking HRTF dataset\", Proc. 16th Sound and Music Computing Conference, 2019), licensed under CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/). Changed: HRIRs resampled and repacked by tools/ear-profiles/build.py (half sphere, diffuse-field equalized, 192 samples at 48 kHz)." },
  };
  const BUNDLED = [
    ["sadie-d1", "KEMAR dummy head (SADIE)", "SADIE II", "D1", "dummy head", 789, 8802, 18, 276, false],
    ["sadie-d2", "Neumann KU 100 dummy head", "SADIE II", "D2", "dummy head", 719, 8802, 18, 276, true],
    ["sadie-h3", "Listener 3", "SADIE II", "H3", "listener", 766, 2818, 18, 276, false],
    ["sadie-h4", "Listener 4", "SADIE II", "H4", "listener", 747, 2818, 18, 276, false],
    ["sadie-h5", "Listener 5", "SADIE II", "H5", "listener", 711, 2818, 18, 276, false],
    ["sadie-h6", "Listener 6", "SADIE II", "H6", "listener", 766, 2818, 18, 276, false],
    ["sadie-h7", "Listener 7", "SADIE II", "H7", "listener", 734, 2818, 18, 276, false],
    ["sadie-h8", "Listener 8", "SADIE II", "H8", "listener", 745, 2818, 18, 276, false],
    ["sadie-h9", "Listener 9", "SADIE II", "H9", "listener", 745, 2818, 18, 276, false],
    ["sadie-h10", "Listener 10", "SADIE II", "H10", "listener", 703, 2114, 18, 276, false],
    ["sadie-h11", "Listener 11", "SADIE II", "H11", "listener", 771, 2114, 18, 276, false],
    ["sadie-h12", "Listener 12", "SADIE II", "H12", "listener", 760, 2114, 18, 276, false],
    ["sadie-h13", "Listener 13", "SADIE II", "H13", "listener", 758, 2114, 18, 276, false],
    ["sadie-h14", "Listener 14", "SADIE II", "H14", "listener", 693, 2114, 18, 276, false],
    ["sadie-h15", "Listener 15", "SADIE II", "H15", "listener", 729, 2114, 18, 276, false],
    ["sadie-h16", "Listener 16", "SADIE II", "H16", "listener", 732, 2114, 18, 276, false],
    ["sadie-h17", "Listener 17", "SADIE II", "H17", "listener", 727, 2114, 18, 276, false],
    ["sadie-h18", "Listener 18", "SADIE II", "H18", "listener", 773, 2114, 18, 276, false],
    ["sadie-h19", "Listener 19", "SADIE II", "H19", "listener", 784, 2114, 18, 276, false],
    ["sadie-h20", "Listener 20", "SADIE II", "H20", "listener", 711, 2114, 18, 276, false],
    ["hutubs-pp1", "FABIAN dummy head (HUTUBS)", "HUTUBS", "pp1", "dummy head", 750, 440, 14, 200, true],
    ["hutubs-pp7", "HUTUBS listener 7", "HUTUBS", "pp7", "listener", 724, 440, 14, 200, false],
    ["hutubs-pp10", "HUTUBS listener 10", "HUTUBS", "pp10", "listener", 768, 440, 14, 200, false],
    ["hutubs-pp24", "HUTUBS listener 24", "HUTUBS", "pp24", "listener", 734, 440, 14, 200, false],
    ["hutubs-pp27", "HUTUBS listener 27", "HUTUBS", "pp27", "listener", 714, 440, 14, 200, false],
    ["hutubs-pp44", "HUTUBS listener 44", "HUTUBS", "pp44", "listener", 745, 440, 14, 200, false],
    ["hutubs-pp68", "HUTUBS listener 68", "HUTUBS", "pp68", "listener", 750, 440, 14, 200, false],
    ["hutubs-pp71", "HUTUBS listener 71", "HUTUBS", "pp71", "listener", 758, 440, 14, 200, false],
    ["hutubs-pp81", "HUTUBS listener 81", "HUTUBS", "pp81", "listener", 669, 440, 14, 200, false],
    ["hutubs-pp85", "HUTUBS listener 85", "HUTUBS", "pp85", "listener", 802, 440, 14, 200, false],
    ["viking-t", "KEMAR, large pinnae (Viking)", "Viking v2", "T", "dummy head", 701, 1513, 28, 418, true],
    ["viking-c", "KEMAR with replica ears C (Viking)", "Viking v2", "C", "dummy head, replica ears", 701, 1513, 28, 418, false],
    ["viking-f", "KEMAR with replica ears F (Viking)", "Viking v2", "F", "dummy head, replica ears", 698, 1513, 28, 418, false],
    ["viking-h", "KEMAR with replica ears H (Viking)", "Viking v2", "H", "dummy head, replica ears", 701, 1513, 28, 418, false],
    ["viking-i", "KEMAR with replica ears I (Viking)", "Viking v2", "I", "dummy head, replica ears", 690, 1513, 28, 418, false],
    ["viking-n", "KEMAR with replica ears N (Viking)", "Viking v2", "N", "dummy head, replica ears", 695, 1513, 28, 418, false],
    ["viking-o", "KEMAR with replica ears O (Viking)", "Viking v2", "O", "dummy head, replica ears", 698, 1513, 28, 418, false],
    ["viking-q", "KEMAR with replica ears Q (Viking)", "Viking v2", "Q", "dummy head, replica ears", 701, 1513, 28, 418, false],
    ["viking-s", "KEMAR with replica ears S (Viking)", "Viking v2", "S", "dummy head, replica ears", 693, 1513, 28, 418, false],
  ];
  const bundled = ([id, name, dataset, subject, kind, itdUs, measuredDirections, rings, directions, recommended]) => {
    const d = DATASETS[dataset];
    const p = { id, name, source: (dataset === "Viking v2" ? "Viking HRTF dataset v2" : dataset) + " subject " + subject + (id === "hutubs-pp1" ? " (FABIAN)" : ""), dataset, subject, kind, licence: d.licence, sourceUrl: d.sourceUrl, attribution: d.attribution,
      sampleRate: 48000, rings, directions, taps: 192, version: 1, formatVersion: 1, sha256: "(preview)", itdUs, measuredRate: d.measuredRate, measuredDirections, distanceM: d.distanceM, origin: "bundled" };
    if (recommended) p.recommended = true;
    return p;
  };
  const profiles = [
    { id: "mit-kemar", name: "KEMAR dummy head (MIT)", source: "MIT Media Lab, Gardner & Martin, 1994", dataset: "MIT KEMAR (diffuse-field equalized)", subject: "KEMAR dummy head", kind: "dummy head", recommended: true, licence: "Free use with citation (MIT Media Lab, 1994)", sourceUrl: "https://sound.media.mit.edu/resources/KEMAR.html", attribution: MIT, sampleRate: 44100, rings: 14, directions: 368, taps: 128, version: 1, formatVersion: 1, sha256: "(preview)", itdUs: 709, measuredRate: 44100, measuredDirections: 710, distanceM: 1.4, origin: "builtIn" },
  ].concat(BUNDLED.map(bundled));
  let selected = "mit-kemar";
  let previewPlaying = false;
  const listData = () => ({ profiles: copy(profiles), selected, earProfile: selected, userFolder: "C:\\Users\\you\\AppData\\Roaming\\Soundstage\\ear-profiles (preview)", liveSwitches: { applied: 0, rejected: 0 } });
  R["hrtf.list"] = () => listData();
  R["hrtf.preview"] = (a) => {
    if (a.stop) previewPlaying = false;
    else { if (a.profileId) selected = a.profileId; previewPlaying = true; }
    return { playing: previewPlaying, id: selected };
  };
  // A .sofa path is "converted" after a short wait, the way the engine answers (made-up
  // file facts); importing it adds a user profile to this preview's list. .hrir packs
  // cannot be read in a browser.
  const isSofa = (path) => /\.sofa$/i.test(String(path || "").trim());
  const sofaFacts = (path) => {
    const stem = String(path).split(/[\\/]/).pop().replace(/\.sofa$/i, "");
    const suggested = { name: "Measured listener " + stem.slice(0, 20), dataset: "Example SOFA set", subject: stem.slice(0, 20), licence: "CC-BY-4.0", attribution: "Example lab, example paper (preview data)" };
    return {
      pack: { sampleRate: 48000, taps: 192, rings: 14, directions: 212, minElevation: -40, maxElevation: 90, formatVersion: 1, sha256: "(preview)" },
      sofa: { conventions: "SimpleFreeFieldHRIR", conventionsVersion: "1.0", title: suggested.name, license: suggested.licence, organization: "Example lab", references: "Example paper", database: suggested.dataset, listener: suggested.subject, comment: "", dateCreated: "", application: "", measuredRate: 44100, measuredDirections: 710, distanceM: 1.4, taps: 512, positionType: "spherical", suggested },
    };
  };
  const later = (ms, f) => new Promise((resolve, reject) => setTimeout(() => { try { resolve(f()); } catch (e) { reject(e); } }, ms));
  R["hrtf.validate"] = (a) => {
    if (!isSofa(a.path)) notInPreview();
    if (/bad|broken/i.test(a.path)) return later(900, () => refuse("rejected", "This SOFA file cannot be imported: it uses the SimpleFreeFieldHRTF convention, which stores filters rather than impulse responses. Soundstage imports SimpleFreeFieldHRIR files (head-related impulse responses measured in free field)."));
    return later(1400, () => Object.assign({ path: a.path, ok: true }, sofaFacts(a.path)));
  };
  R["hrtf.import"] = (a) => {
    if (!isSofa(a.path)) notInPreview();
    return later(1600, () => {
      const f = sofaFacts(a.path);
      const pick = (k) => (typeof a[k] === "string" ? a[k] : f.sofa.suggested[k] || "");
      const name = pick("name") || "Imported profile";
      let id = "user-" + (name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 32) || "profile");
      if (profiles.some((p) => p.id === id)) refuse("rejected", `This ear profile is already installed as “${name}”.`);
      const profile = { id, name, source: "Converted from " + String(a.path).split(/[\\/]/).pop() + " (SOFA)", dataset: pick("dataset"), subject: pick("subject"), kind: "", licence: pick("licence"), sourceUrl: typeof a.sourceUrl === "string" ? a.sourceUrl : "", attribution: pick("attribution"),
        sampleRate: 48000, rings: 14, directions: 212, taps: 192, version: 1, formatVersion: 1, sha256: "(preview)", itdUs: 0, measuredRate: 44100, measuredDirections: 710, distanceM: 1.4, origin: "user" };
      profiles.push(profile);
      if (a.select) selected = id;
      setTimeout(() => emit("hrtf.list", listData()), 20);
      return Object.assign(listData(), { ok: true, profile, sofa: f.sofa });
    });
  };
  R["hrtf.export"] = notInPreview;
  R["hrtf.remove"] = (a) => {
    const i = profiles.findIndex((p) => p.id === a.profileId && p.origin === "user");
    if (i < 0) notInPreview();
    profiles.splice(i, 1);
    if (selected === a.profileId) selected = "mit-kemar";
    return Object.assign(listData(), { ok: true, id: a.profileId });
  };

  // ------------------------------------------------------------ fx.* room.*
  // The same built-in presets as engine/src/dsp/fx/eq.rs.
  const BUILTIN = {
    Flat: [], "Bass boost": [["LowShelf", 105, 6, 0.7]], "Bass cut": [["LowShelf", 105, -6, 0.7]],
    Vocal: [["Peaking", 250, -2, 1], ["Peaking", 1000, 1, 0.8], ["Peaking", 3000, 3, 1]],
    "Treble boost": [["HighShelf", 8000, 5, 0.7]], "Treble cut": [["HighShelf", 8000, -5, 0.7]],
    "Loudness lite": [["LowShelf", 90, 4, 0.7], ["HighShelf", 10000, 3, 0.7]],
    Warm: [["LowShelf", 200, 2, 0.7], ["HighShelf", 6000, -2, 0.7]], Bright: [["Peaking", 250, -1.5, 1], ["HighShelf", 4000, 3, 0.7]],
  };
  const GRAPHIC = [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
  const defaults = () => ({
    enabled: true,
    eq: { enabled: false, mode: "Parametric", preset: "Flat", bands: [], graphicGains: Array(10).fill(0), preampDb: 0, autoPreamp: true },
    bass: { enabled: false, crossoverHz: 80 }, crossfeed: { enabled: false, cutoffHz: 700, feedDb: 4.5 },
    widthPercent: 100, balance: 0, mono: false,
    loudness: { enabled: false, targetLufs: -16, maxGainDb: 9, maxCutDb: 12 },
    compressor: { enabled: false, thresholdDb: -18, ratio: 3, kneeDb: 6, attackMs: 10, releaseMs: 150, makeupDb: 0, linked: true },
    limiter: { enabled: false, ceilingDb: -1, lookaheadMs: 2, releaseMs: 80 },
  });
  let processing = defaults();
  // The chain's delay for the preview's status and diagnostics (bridge.js), as the engine
  // computes it: the limiter's look-ahead plus its 8-sample true-peak interpolator at
  // 48 kHz (no impulse response loads in the preview).
  B.previewProcessingMs = () => {
    const l = processing.limiter;
    return processing.enabled && l.enabled ? (Math.round(l.lookaheadMs * 48) + 8) / 48 : 0;
  };
  const userPresets = {};
  const ROOM_PRESETS = ["Neutral", "Classic", "Studio", "Living room", "Cinema", "Concert hall", "Small room", "Large room", "Custom"];
  const ROOM_VALUES = {
    Studio: [6, -3, 0.5, 0.3, 0.12, 0.5, 0.6, 0.8, 1], "Living room": [7, -2, 0.6, 0.5, 0.15, 0.6, 0.4, 0.9, 1.3], Cinema: [22, -4, 0.5, 1, 0.18, 0.5, 0.45, 1, 1.5],
    "Concert hall": [35, -6, 0.6, 2.2, 0.25, 0.35, 0.2, 1, 2], "Small room": [4, -1, 0.7, 0.35, 0.14, 0.4, 0.3, 0.7, 1], "Large room": [14, -3, 0.6, 0.9, 0.18, 0.45, 0.3, 0.9, 1.5],
  };
  const roomKeys = ["sizeM", "earlyLevelDb", "reflectionIntensity", "rt60S", "wet", "damping", "absorption", "stereoWidth", "distanceM"];
  const room = { preset: "Classic", irEnabled: false, irPath: null };
  ROOM_VALUES.Studio.forEach((v, i) => { room[roomKeys[i]] = v; });
  let compare = false;
  let spectrumTimer = null;

  // Response of RBJ cookbook biquads, for the preview's curve only (the app shows the
  // engine's own designed curve).
  function bandDb(b, f, fs) {
    const A = Math.pow(10, b.gainDb / 40), w0 = (2 * Math.PI * b.freq) / fs, cw = Math.cos(w0), al = Math.sin(w0) / (2 * b.q);
    let c;
    switch (b.kind) {
      case "LowShelf": { const s = 2 * Math.sqrt(A) * al; c = [A * ((A + 1) - (A - 1) * cw + s), 2 * A * ((A - 1) - (A + 1) * cw), A * ((A + 1) - (A - 1) * cw - s), (A + 1) + (A - 1) * cw + s, -2 * ((A - 1) + (A + 1) * cw), (A + 1) + (A - 1) * cw - s]; break; }
      case "HighShelf": { const s = 2 * Math.sqrt(A) * al; c = [A * ((A + 1) + (A - 1) * cw + s), -2 * A * ((A - 1) + (A + 1) * cw), A * ((A + 1) + (A - 1) * cw - s), (A + 1) - (A - 1) * cw + s, 2 * ((A - 1) - (A + 1) * cw), (A + 1) - (A - 1) * cw - s]; break; }
      case "LowPass": c = [(1 - cw) / 2, 1 - cw, (1 - cw) / 2, 1 + al, -2 * cw, 1 - al]; break;
      case "HighPass": c = [(1 + cw) / 2, -(1 + cw), (1 + cw) / 2, 1 + al, -2 * cw, 1 - al]; break;
      case "Notch": c = [1, -2 * cw, 1, 1 + al, -2 * cw, 1 - al]; break;
      case "BandPass": c = [al, 0, -al, 1 + al, -2 * cw, 1 - al]; break;
      default: c = [1 + al * A, -2 * cw, 1 - al * A, 1 + al / A, -2 * cw, 1 - al / A];
    }
    const w = (2 * Math.PI * f) / fs;
    const re = (k) => c[k] + c[k + 1] * Math.cos(w) + c[k + 2] * Math.cos(2 * w);
    const im = (k) => -(c[k + 1] * Math.sin(w) + c[k + 2] * Math.sin(2 * w));
    return 10 * Math.log10((re(0) ** 2 + im(0) ** 2) / (re(3) ** 2 + im(3) ** 2));
  }
  function fxData() {
    const eq = processing.eq;
    const active = eq.mode === "Graphic" ? GRAPHIC.map((f, i) => ({ enabled: true, kind: "Peaking", freq: f, gainDb: eq.graphicGains[i] || 0, q: Math.SQRT2 })) : eq.bands.filter((b) => b.enabled);
    const freqs = Array.from({ length: 96 }, (_, i) => 20 * Math.pow(1000, i / 95));
    const raw = freqs.map((f) => active.reduce((s, b) => s + bandDb(b, f, 48000), 0));
    const auto = eq.autoPreamp ? -Math.max(0, ...raw) : 0;
    const db = raw.map((v) => Math.round((v + auto + eq.preampDb) * 100) / 100);
    return {
      config: copy(processing), builtinPresets: Object.keys(BUILTIN), userPresets: Object.keys(userPresets), graphicFreqs: GRAPHIC,
      eqCurve: { freqs, db, autoPreampDb: Math.round(auto * 100) / 100, note: "designed response at 48 kHz (preview)" },
      running: !!spectrumTimer, meters: spectrumTimer ? meters() : null, spectrumOn: !!spectrumTimer,
      spectrumFreqs: Array.from({ length: 64 }, (_, i) => Math.round(20 * Math.pow(1000, (i + 0.5) / 64))),
      room: { config: copy(room), presets: ROOM_PRESETS, mode: room.preset === "Neutral" || room.preset === "Classic" ? "off" : "modelled", compare, builtinRoomActive: room.preset === "Classic", ir: null, irError: null },
      defaults: defaultsOn, error: null, notice: null,
    };
  }
  let t0 = performance.now();
  function meters() {
    const t = (performance.now() - t0) / 1000;
    const c = processing.compressor, l = processing.limiter;
    return { compressorGrDb: c.enabled ? -Math.max(0, 3 + 2 * Math.sin(t * 1.7)) : 0, limiterGrDb: l.enabled ? -Math.max(0, Math.sin(t * 2.3)) : 0, safetyGrDb: 0, agcGainDb: processing.loudness.enabled ? 2.5 : 0, inputLufs: -19.5 + Math.sin(t), outputLufs: -16.2 + Math.sin(t) * 0.5, outputMomentaryLufs: -15.8, clipEvents: 0, addedLatencyMs: l.enabled ? l.lookaheadMs : 0 };
  }
  function merge(base, patch) {
    for (const [k, v] of Object.entries(patch)) {
      if (v && typeof v === "object" && !Array.isArray(v) && base[k] && typeof base[k] === "object" && !Array.isArray(base[k])) merge(base[k], v);
      else base[k] = copy(v);
    }
  }
  function loadPreset(name) {
    const u = userPresets[name];
    if (u) { Object.assign(processing.eq, copy(u), { preset: name }); return; }
    const b = BUILTIN[name];
    if (!b) refuse("invalid_argument", "unknown EQ preset: " + name);
    Object.assign(processing.eq, { mode: "Parametric", preset: name, preampDb: 0, bands: b.map(([kind, freq, gainDb, q]) => ({ enabled: true, kind, freq, gainDb, q })), enabled: true });
  }
  R["fx.get"] = () => fxData();
  R["room.get"] = () => fxData();
  R["fx.set"] = (a) => {
    const p = copy(a.config || {});
    delete p.userPresets;
    const e = p.eq;
    const load = e && typeof e.preset === "string" && !["bands", "graphicGains", "mode", "preampDb"].some((k) => k in e) ? e.preset : null;
    merge(processing, p);
    if (load) loadPreset(load);
    return fxData();
  };
  R["fx.reset"] = () => { processing = defaults(); return fxData(); };
  R["fx.savePreset"] = (a) => {
    const name = String(a.name || "").trim();
    if (!name) refuse("invalid_argument", "the name is empty");
    if (BUILTIN[name]) refuse("invalid_argument", `"${name}" is a built-in preset name`);
    const eq = processing.eq;
    userPresets[name] = { mode: eq.mode, bands: copy(eq.bands), graphicGains: copy(eq.graphicGains), preampDb: eq.preampDb };
    eq.preset = name;
    return fxData();
  };
  R["fx.deletePreset"] = (a) => {
    if (!userPresets[a.name]) refuse("invalid_argument", `no saved preset called "${a.name}"`);
    delete userPresets[a.name];
    if (processing.eq.preset === a.name) processing.eq.preset = "Custom";
    return fxData();
  };
  R["fx.presets"] = () => fxData();
  R["fx.import"] = notInPreview;
  R["fx.export"] = notInPreview;
  // The preview has no sound; it only shows what would be playing.
  R["fx.audition"] = (a) => {
    if (a.on && defaultsOn) refuse("invalid_argument", "Turn off \"Use Soundstage defaults\" first: your own EQ does not play while it is on.");
    B.previewAudition(a.on ? (a.music ? "music" : "live") : null);
    return fxData();
  };
  R["fx.spectrum"] = (a) => {
    clearInterval(spectrumTimer);
    spectrumTimer = null;
    if (a.on) {
      spectrumTimer = setInterval(() => {
        const t = (performance.now() - t0) / 1000;
        const db = Array.from({ length: 64 }, (_, i) => -28 - i * 0.45 - 6 * Math.abs(Math.sin(t * 2 + i * 0.4)) - Math.random() * 3);
        emit("spectrum", { sampleRate: 48000, db, meters: meters() });
      }, 66);
    }
    return fxData();
  };
  R["room.set"] = (a) => {
    const p = copy(a.config || {});
    delete p.irPath;
    if (p.preset !== undefined) {
      const name = ROOM_PRESETS.find((x) => x.toLowerCase() === String(p.preset).toLowerCase());
      if (!name) refuse("invalid_argument", "unknown room preset: " + p.preset);
      if (name !== room.preset && ROOM_VALUES[name]) ROOM_VALUES[name].forEach((v, i) => { room[roomKeys[i]] = v; });
      room.preset = name;
      delete p.preset;
    }
    Object.assign(room, p);
    return fxData();
  };
  R["room.compare"] = (a) => { compare = !!a.on; return fxData(); };
  R["room.importIr"] = notInPreview;
  R["room.clearIr"] = () => fxData();

  // ------------------------------------------------------------ devices.*
  // The capability table the Rust engine publishes for the connected model (engine/src/hal,
  // docs/hardware-abstraction.md), for the model bridge.js previews (?model=xm5 and so on),
  // so the Devices page and the Headphones page's greyed-out controls can be seen in every
  // state. The statuses follow hal/models.rs; nothing here claims more than that table.
  const FEATURES = [
    ["battery", "Battery level", true], ["codec", "Codec reporting", true], ["firmware", "Firmware version", true],
    ["noiseControl", "Noise control modes"], ["ambientLevel", "Ambient sound level"], ["focusOnVoice", "Focus on voice"],
    ["autoAmbient", "Adaptive ambient level"], ["equalizer", "Headphone equalizer bands"], ["eqPresets", "Headphone equalizer presets"],
    ["dsee", "DSEE upscaling"], ["speakToChat", "Speak-to-chat"], ["pauseWhenRemoved", "Pause when taken off"],
    ["autoPowerOff", "Automatic power off"], ["connectionPriority", "Connection quality priority"], ["volume", "Headphone volume"],
    ["namedSwitches", "Device switches"], ["multipoint", "Multipoint (2 devices)"], ["touchControls", "Touch controls"],
    ["headTracking", "Head tracking sensor", true], ["listeningMode", "Listening mode"], ["noiseButton", "Noise control button"],
    ["voiceAssistant", "Voice assistant"], ["powerOff", "Power off"], ["firmwareUpdate", "Firmware update"],
  ];
  const COMMAND_FEATURE = (window.HpAccess && window.HpAccess.COMMAND_FEATURE) || {};
  const model = B.previewModel || "WH-1000XM6";
  const inTable = ["WH-1000XM6", "WH-1000XM5", "WH-1000XM4"].includes(model);
  const devicesState = { allowUnverified: !!B.previewAllowUnverified, connected: true, selection: "auto" };
  function tableEntry(id) {
    if (id === "firmwareUpdate") return ["unsupported", "Not implemented: no documented, safe firmware update protocol is known. Update with Sony's own app."];
    if (inTable && ["listeningMode", "noiseButton", "voiceAssistant"].includes(id)) return ["unverified", "Not verified on this model"];
    if (model === "WH-1000XM6") return ["supported", "Written and checked against this model's published protocol tables."];
    if (model === "WH-1000XM5" && id === "headTracking") return ["supported", "The ported sony-head-tracker documents its axis convention as correct for the WH-1000XM5 and later; detected at runtime."];
    if (inTable) return ["unverified", "Not verified on this model"];
    return ["unverified", "Model not in the compatibility table; not verified on this model"];
  }
  function capabilities() {
    return FEATURES.map(([id, label, readOnly]) => {
      const [status, why] = tableEntry(id);
      const live = devicesState.connected && id !== "headTracking";
      const enabled = live && (status === "supported" || (status === "unverified" && devicesState.allowUnverified));
      const reason = status === "unverified"
        ? why.replace(/\.?$/, ".") + (enabled ? " Enabled because unverified controls are allowed." : "")
        : status === "supported" ? "Reported by the headphones. " + why : why;
      return { id, label, status, enabled, reported: devicesState.connected ? id !== "firmwareUpdate" : null, readOnly: !!readOnly, reason };
    });
  }
  function devicesData() {
    const device = { id: "3f1c0a9b7d2e4c51", name: model, vendor: "sony", model, modelInTable: inTable, connected: devicesState.connected, active: devicesState.connected, selected: false, address: "\u2022\u2022:\u2022\u2022:\u2022\u2022:\u2022\u2022:AB:CD" };
    return {
      selection: devicesState.selection, devices: devicesState.audioOnly ? [] : [device], audioOnly: devicesState.audioOnly || null, connected: devicesState.connected, connecting: false, status: devicesState.connected ? "Connected" : devicesState.status || "Headphones disconnected.",
      current: devicesState.connected ? { id: device.id, name: model, vendor: "sony", model, reportedModel: model, firmware: "3.1.5", codec: "LDAC", codecReported: true, battery: 82, charging: false, address: device.address } : null,
      model, modelInTable: inTable, capabilities: capabilities(), allowUnverified: devicesState.allowUnverified,
      batteryAlerts: { enabled: true, thresholds: [20, 10], hysteresis: 5 }, presets: [], presetDevice: device.id,
      firmwareUpdate: { supported: false, reason: tableEntry("firmwareUpdate")[1] },
    };
  }
  const emitDevices = () => setTimeout(() => emit("devices", devicesData()), 10);
  // The engine sends `devices` with every `headphones` event.
  B.on("headphones", (h) => { const on = !!(h && h.connected); if (on !== devicesState.connected) devicesState.connected = on;
    devicesState.audioOnly = (h && h.audioOnly) || null; devicesState.status = h && h.status; emitDevices(); });
  // The engine's model check on hp.* commands (capabilities::check), with its error code.
  if (typeof B.setPreviewHpGate === "function") {
    B.setPreviewHpGate((cmd) => {
      const f = COMMAND_FEATURE[cmd];
      if (!f || devicesState.allowUnverified || tableEntry(f)[0] === "supported") return null;
      return { message: tableEntry(f)[1].replace(/\.$/, "") + " (" + model + "). Allow unverified controls on the Devices page to try it anyway.", code: "unverified_control", feature: f };
    });
  }
  R["devices.list"] = () => devicesData();
  R["devices.capabilities"] = () => ({ model, modelInTable: inTable, capabilities: capabilities() });
  R["devices.select"] = (a) => { devicesState.selection = a.deviceId || a.id || "auto"; emitDevices(); return { selection: devicesState.selection }; };
  R["devices.setAllowUnverified"] = (a) => { devicesState.allowUnverified = !!a.on; emitDevices(); return { allowUnverified: devicesState.allowUnverified }; };
  R["devices.setBatteryAlerts"] = (a) => ({ enabled: a.enabled !== false, thresholds: Array.isArray(a.thresholds) ? a.thresholds : [20, 10] });
  R["devices.savePreset"] = notInPreview;
  R["devices.applyPreset"] = notInPreview;
  R["devices.deletePreset"] = notInPreview;
  emitDevices();

  // ------------------------------------------------------------ correction.*
  // Headphone correction as the Rust engine reports it (service/hp_correction.rs). No model
  // has built-in data; files cannot be read in the browser, so import is refused. With
  // ?hpc=1 the previewed model starts with a made-up correction (not a measurement) so the
  // loaded view can be designed.
  const HPC_MODELS = [
    ["WH-1000XM6", ["oratory1990", "Kuulokenurkka", "Super Review (Bluetooth, and analog cable)"]],
    ["WH-1000XM5", ["oratory1990", "Super Review", "Rtings (Br\u00fcel & Kj\u00e6r 5128)"]],
    ["WH-1000XM4", ["oratory1990", "crinacle (GRAS 43AG-7)", "Rtings (Br\u00fcel & Kj\u00e6r 5128)", "HypetheSonics (noise cancelling on, and off)"]],
  ];
  const hpcQuery = new URLSearchParams((typeof location !== "undefined" && location.search) || "");
  const MODE_LABEL = { unknown: "not stated", nc: "noise cancelling on", ambient: "ambient sound on", off: "noise cancelling off", wired: "headphone cable" };
  const madeUp = () => ({
    enabled: true, name: "Preview (made-up values)", format: "ParametricEQ", source: "", measuredMode: "unknown", measuredModeLabel: MODE_LABEL.unknown,
    preampDb: -4, appliedPreampDb: -4.6, maxBoostDb: 4.6, fitErrorDb: null,
    filters: [{ kind: "LSC", freq: 105, gainDb: -3, q: 0.7 }, { kind: "PK", freq: 2500, gainDb: 3, q: 1.4 }, { kind: "HSC", freq: 9000, gainDb: 2, q: 0.7 }],
    points: 0, bands: 3, importedAt: Math.round(Date.now() / 1000) - 3600,
    curve: Array.from({ length: 48 }, (_, i) => { const f = 20 * Math.pow(1000, i / 47), x = Math.log10(f); return [Math.round(f), Math.round((-4.6 - 3 / (1 + Math.exp((x - 2.1) * 6)) + 3 * Math.exp(-Math.pow((x - 3.4) / 0.25, 2)) + 2 / (1 + Math.exp(-(x - 3.95) * 6))) * 100) / 100]; }),
  });
  const hpc = { model: "auto", compare: false, corrections: {} };
  if (hpcQuery.get("hpc") === "1" && inTable) hpc.corrections[model] = madeUp();
  function hpcData() {
    const detected = devicesState.connected && inTable ? { model, from: "headphones", name: model } : null;
    const effective = hpc.model === "auto" ? (detected ? detected.model : null) : hpc.model === "none" ? null : hpc.model;
    const cur = effective ? hpc.corrections[effective] : null;
    const readable = model === "WH-1000XM6" || devicesState.allowUnverified;
    const headset = devicesState.connected ? { model, noiseMode: readable ? "nc" : null, noiseUnreadable: readable ? null : "Not verified on this model.", eqFlat: readable ? true : null, eqPreset: readable ? "Off" : null } : { model: null, noiseMode: null, noiseUnreadable: null, eqFlat: null, eqPreset: null };
    const notes = [];
    if (cur && cur.enabled) {
      if (cur.measuredMode === "unknown") notes.push("You have not said which noise control mode this correction was measured in. Noise cancelling and ambient sound change the headphones' sound, so it may fit only one mode.");
      else if (cur.measuredMode === "wired") notes.push("This correction was measured through the headphone cable. Soundstage plays over Bluetooth, where the headphones may sound different.");
      else if (headset.model === effective && headset.noiseMode && headset.noiseMode !== cur.measuredMode) notes.push("This correction was measured with " + MODE_LABEL[cur.measuredMode] + ", but the headphones are set to " + MODE_LABEL[headset.noiseMode] + ". It fits only the mode it was measured in.");
      else if (headset.model === effective && !headset.noiseMode) notes.push("This correction was measured with " + MODE_LABEL[cur.measuredMode] + ". Soundstage cannot read the headphones' noise control mode here (Not verified on this model), so check that it matches.");
    }
    return {
      supported: true, model: hpc.model, manual: hpc.model !== "auto", detected, effective, active: !!(cur && cur.enabled) && !hpc.compare && !defaultsOn, compare: hpc.compare, processingEnabled: true,
      defaultsOn, headset, notes: defaultsOn && cur && cur.enabled ? ["Soundstage defaults are on, so no correction plays. Your corrections and choices are kept and come back when you switch the defaults off."].concat(notes) : notes,
      models: HPC_MODELS.map(([id, published]) => ({ id, builtIn: false, shareable: false, published, correction: hpc.corrections[id] ? copy(hpc.corrections[id]) : null,
        note: "No shareable measurement for the " + id + " is built in. Published measurements and correction EQs exist, but none comes with a licence that lets Soundstage include it. Import a correction file you obtained yourself (ParametricEQ, FixedBandEQ or GraphicEQ text file), or shape the sound by hand with the Soundstage EQ." })),
      otherModels: [], formats: ["ParametricEQ", "FixedBandEQ", "GraphicEQ"], measuredModes: ["unknown", "nc", "ambient", "off", "wired"], maxFileBytes: 65536, latencyMs: 0,
    };
  }
  const hpcReply = () => { const d = hpcData(); setTimeout(() => emit("correction", d), 10); return d; };
  const hpcTarget = (a) => {
    if (a.model) { if (!HPC_MODELS.some(([id]) => id === a.model)) refuse("invalid_argument", "\u201c" + a.model + "\u201d is not a model Soundstage can correct."); return a.model; }
    const d = hpcData();
    return d.effective || refuse("invalid_argument", "No headphone model is in use. Choose your model first (Calibration page, Headphone model).");
  };
  R["correction.get"] = () => hpcData();
  R["correction.set"] = (a) => {
    if ("choice" in a) {
      if (!["auto", "none"].concat(HPC_MODELS.map(([id]) => id)).includes(a.choice)) refuse("invalid_argument", "\u201c" + a.choice + "\u201d is not a model Soundstage can correct.");
      hpc.model = a.choice;
    }
    if ("enabled" in a || "measuredMode" in a || "source" in a) {
      const id = hpcTarget(a);
      const c = hpc.corrections[id] || refuse("not_found", "There is no correction for the " + id + ". Import one first.");
      if ("enabled" in a) c.enabled = !!a.enabled;
      if ("measuredMode" in a) { if (!MODE_LABEL[a.measuredMode]) refuse("invalid_argument", "\"measuredMode\" must be unknown, nc, ambient, off or wired."); c.measuredMode = a.measuredMode; c.measuredModeLabel = MODE_LABEL[a.measuredMode]; }
      if ("source" in a) c.source = String(a.source).slice(0, 80);
    }
    return hpcReply();
  };
  R["correction.import"] = notInPreview;
  R["correction.clear"] = (a) => { const id = hpcTarget(a); if (!hpc.corrections[id]) refuse("not_found", "There is no correction for the " + id + "."); delete hpc.corrections[id]; return hpcReply(); };
  R["correction.compare"] = (a) => { hpc.compare = !!a.on; return hpcReply(); };
  B.on("headphones", () => setTimeout(() => emit("correction", hpcData()), 20));
  // ------------------------------------------------------------ mixer.*
  // A few made-up apps for the App mixer page, so its placement guide can be seen in both
  // states: Forza Horizon 5 is spatialised separately but still plays to the capture device
  // ("Still heard in the main mix"), Spotify already plays to a spare virtual device
  // ("Done"). Turning on "Spatialise separately" for another app opens the guide; its
  // "Open Windows volume mixer" button pretends, four seconds later, that the user moved
  // every app still heard twice to the suggested device. ?routes=none (bridge.js) leaves
  // out the spare device. Field names as the engine's `mixer` event (docs/app-mixer.md).
  const mixDevices = Array.isArray(B.previewDevices) ? B.previewDevices : [];
  const mixIds = B.previewDeviceIds || { output: null, source: null };
  const hasSpare = mixDevices.some((d) => d.id === "vad");
  const MIX_GROUPS = [["Gaming", 0, 0, 2, 0, 60], ["Communication", 0, 10, 1.5, 0, 20], ["Music", 0, 0, 2.5, 0, 60], ["Browser", 0, 0, 2, 0, 40]]
    .map(([name, azimuth, elevation, distance, gainDb, width]) => ({ name, azimuth, elevation, distance, gainDb, width, spatialise: false }));
  const MIX_RULES = [["discord.exe", "Communication"], ["spotify.exe", "Music"], ["firefox.exe", "Browser"], ["forzahorizon5.exe", "Gaming"]].map(([exe, group]) => ({ exe, group }));
  const mixApps = [
    { pid: 7720, exe: "ForzaHorizon5", name: "Forza Horizon 5", group: "Gaming", spatialise: true, device: "steam", playing: true, peak: 0.55, volume: 1, muted: false, azimuth: 0 },
    { pid: 5120, exe: "Discord", name: "Discord", group: "Communication", spatialise: false, device: "steam", playing: true, peak: 0.3, volume: 0.8, muted: false, azimuth: 0 },
    { pid: 9932, exe: "Spotify", name: "Spotify", group: "Music", spatialise: hasSpare, device: hasSpare ? "vad" : "steam", playing: true, peak: 0.4, volume: 0.7, muted: false, azimuth: -30 },
    { pid: 4410, exe: "firefox", name: "Firefox", group: "Browser", spatialise: false, device: "steam", playing: false, peak: 0, volume: 1, muted: false, azimuth: 0 },
  ];
  let mixLive = false;
  B.on("state", (st) => { mixLive = !!(st && st.isOn && !st.testing); });
  const roleOf = (id) => id === mixIds.source ? "capture" : (id === mixIds.output ? "headphones" : "other");
  const devName = (id) => (mixDevices.find((d) => d.id === id) || { name: id }).name;
  const groupOf = (name) => MIX_GROUPS.find((g) => g.name === name) || MIX_GROUPS[0];
  const placementOf = (a) => { const g = groupOf(a.group); return { group: a.group, spatialise: a.spatialise, azimuth: a.azimuth, elevation: g.elevation, distance: g.distance, gainDb: 0, width: g.width, mute: false }; };
  function mixAppJson(a, i) {
    const role = roleOf(a.device);
    const mainMix = !a.playing ? { state: "unknown", via: null, device: null }
      : (role === "other" ? { state: "clear", via: null, device: devName(a.device) } : { state: "heard", via: role, device: null });
    const sepState = a.spatialise ? (mixLive ? "running" : "waiting") : "off";
    let routing;
    if (a.spatialise && !mixLive) routing = { code: "separateWaiting", message: "Turn spatial audio on to hear this app at its own position." };
    else if (a.spatialise && mainMix.state === "heard") routing = { code: "separateDouble", message: "Spatialised separately, but the app also plays to the capture device, so it is heard twice. In Windows' volume mixer, set this app's output to another device that nobody listens to." };
    else if (a.spatialise) routing = { code: "separate", message: "Spatialised separately at its own position." };
    else if (role === "capture") routing = mixLive ? { code: "main", message: "In the spatial mix (plays to the capture device)." } : { code: "mainIdle", message: "Plays to the capture device; spatial audio is off." };
    else routing = { code: "other", message: "Plays to another device, not through Soundstage." };
    const peak = a.playing ? clamp(a.peak + (Math.random() - 0.5) * 0.2, 0, 1) : 0;
    const key = "preview" + a.pid;
    return {
      pid: a.pid, exe: a.exe, name: a.name, icon: null, system: false, own: false, state: a.playing ? "active" : "inactive",
      peak, volume: a.volume, muted: a.muted, sessionKey: key,
      sessions: [{ key, state: a.playing ? "active" : "inactive", device: devName(a.device), deviceRole: role, peak, volume: a.volume, muted: a.muted }],
      group: a.group, groupOverride: null, solo: false, soloMuted: false, canSolo: true, canSeparate: true,
      routing, mainMix,
      separate: { enabled: a.spatialise, state: sepState, message: sepState === "waiting" ? routing.message : null,
        stream: sepState === "running" ? { slot: i, rate: 48000, capturePeak: peak, mixPeak: peak * 0.8, underruns: 0, overflowFrames: 0, skippedFrames: 0, capturedFrames: 480000 } : null },
      placement: placementOf(a),
    };
  }
  function mixData() {
    const inUse = mixApps.filter((a) => a.spatialise && mixLive).length;
    return {
      available: true, reason: null, live: mixLive,
      captureDevice: devName(mixIds.source), headphonesDevice: devName(mixIds.output), solo: null, soloPending: 0,
      outputs: mixDevices.map((d) => ({ name: d.name, role: roleOf(d.id), virtual: /Steam Streaming Speakers|Virtual Audio Driver|Voicemeeter|Virtual/i.test(d.name),
        playing: mixApps.filter((a) => a.playing && a.device === d.id).map((a) => ({ pid: a.pid, name: a.name })) })),
      processLoopback: { supported: true, reason: null, build: 22631, minBuild: 20348, maxSources: 4, inUse, sessionRate: mixLive ? 48000 : 0 },
      apps: mixApps.map(mixAppJson),
      config: { groups: copy(MIX_GROUPS), rules: copy(MIX_RULES), apps: mixApps.filter((a) => a.spatialise).map((a) => ({ exe: a.exe.toLowerCase() + ".exe", group: null, spatialise: true })), soloPending: false },
      scannedMsAgo: 120,
    };
  }
  let mixTimer = null;
  const emitMixer = () => setTimeout(() => emit("mixer", mixData()), 10);
  const mixApp = (a) => mixApps.find((x) => x.exe.toLowerCase() === String(a.exe || "").replace(/\.exe$/i, "").toLowerCase()) || refuse("not_found", "No app by that name has an audio session.");
  const mixPid = (a) => mixApps.find((x) => x.pid === a.pid || ("preview" + x.pid) === a.sessionKey) || refuse("not_found", "No such app or session.");
  R["mixer.list"] = () => mixData();
  R["mixer.subscribe"] = (a) => {
    if (typeof a.on !== "boolean") refuse("invalid_argument", "\"on\" must be true or false.");
    if (mixTimer) { clearInterval(mixTimer); mixTimer = null; }
    // The engine sends about five a second; once a second is plenty for the design.
    if (a.on) { mixTimer = setInterval(() => emit("mixer", mixData()), 1000); emitMixer(); }
    return { on: a.on, ttlSec: 60, intervalMs: 190 };
  };
  R["mixer.setApp"] = (a) => {
    const app = mixApp(a);
    if (typeof a.spatialise === "boolean") app.spatialise = a.spatialise;
    if (a.spatialise === null) app.spatialise = false;
    if (typeof a.azimuth === "number") app.azimuth = clamp(a.azimuth, -180, 180);
    if (typeof a.group === "string" && a.group) app.group = groupOf(a.group).name;
    emitMixer();
    return { exe: app.exe.toLowerCase(), placement: placementOf(app) };
  };
  R["mixer.setVolume"] = (a) => { const app = mixPid(a); app.volume = clamp(Number(a.volume) || 0, 0, 1); emitMixer(); return { sessions: 1, errors: [] }; };
  R["mixer.setMute"] = (a) => { const app = mixPid(a); app.muted = !!a.mute; emitMixer(); return { sessions: 1, errors: [] }; };
  R["mixer.setSolo"] = notInPreview;
  R["mixer.setGroup"] = notInPreview;
  R["mixer.removeGroup"] = notInPreview;
  R["mixer.setRule"] = notInPreview;
  // "Open Windows volume mixer": the user moves every app still heard twice to the spare
  // virtual device (if there is one), as the guide tells them to.
  if (typeof B.setPreviewSettingsHook === "function") {
    B.setPreviewSettingsHook((which) => {
      if (which !== "appsVolume" || !hasSpare) return;
      setTimeout(() => {
        for (const a of mixApps) if (a.spatialise && roleOf(a.device) !== "other") a.device = "vad";
        emit("mixer", mixData());
      }, 4000);
    });
  }
})();
