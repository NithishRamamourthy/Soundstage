#!/usr/bin/env node
// Unit tests for the pure parts of the page modules (app/ui/pages): the diagnostics
// troubleshooting rules and report privacy, the profiles name and path checks, and the
// Headphones page's control states (hp-access.js) with the browser preview's devices data
// (pages/preview-data.js) for each previewed model, automatic switching rule edits, and the
// Calibration page's headphone correction helpers and preview answers, "Use Soundstage
// defaults" (use-defaults.js) with the preview's state and answers for it, the Windows
// output notice (output-notice.js) with the preview's simulation of it, the App
// mixer's placement guide (device suggestion, live states) with the preview's mixer data,
// and the HRTF library's SOFA import helpers and preview answers.
// Node only, no packages: node tools/test-ui-pages.js [path/to/app/ui]
"use strict";
const fs = require("fs");
const path = require("path");
const vm = require("vm");
const ui = process.argv[2] || path.join(__dirname, "..", "app", "ui");
const win = { SoundstagePages: {}, matchMedia: () => ({ matches: false }) };
const ctxv = vm.createContext({ window: win, document: {}, navigator: {}, console, Proxy, Map, Set, JSON, Math, Date, Object, Array, String, Number });
vm.runInContext(fs.readFileSync(path.join(ui, "hp-access.js"), "utf8"), ctxv);
for (const f of ["diagnostics", "profiles", "hrtf", "eq", "tracking"]) vm.runInContext(fs.readFileSync(path.join(ui, "pages", f + ".js"), "utf8"), ctxv);
const D = win.SoundstagePages.diagnostics._test, P = win.SoundstagePages.profiles._test, H = win.SoundstagePages.hrtf._test;
let fails = 0;
const ok = (c, m) => { console.log((c ? "  ok   " : "  FAIL ") + m); if (!c) fails++; };
const act = new Proxy({}, { get: (t, k) => k === "go" ? () => ({ label: "go" }) : { label: String(k) } });
const base = { settings: { tracking: true, latency: 0, engine: 0, autoSwitchOutput: true }, engine: "rust", outputId: "a", sourceId: "b", isOn: true, isRunning: true, engineState: "Running", layout: { names: ["FL", "FR"] }, devices: [] };
let r = D.troubleshoot({ state: Object.assign({}, base, { outputId: null }), conn: "ok" }, act);
ok(r.audio[0].level === "bad" && /No headphones/.test(r.audio[0].title), "missing headphones is a problem");
r = D.troubleshoot({ state: Object.assign({}, base, { engine: "classic" }), conn: "ok" }, act);
ok(r.engine.some((f) => /classic engine is running/.test(f.title)), "forced classic noticed");
r = D.troubleshoot({ state: base, conn: "stopped" }, act);
ok(r.engine[0].level === "bad", "engine stopped is a problem");
const session = { counters: { underruns: 4, overruns: 0, droppedFrames: 0, discontinuities: 0, clippedSamples: 0 }, buffering: { targetMs: 18, baseTargetMs: 8, maxTargetMs: 35 }, latency: { engineMs: { value: 75, kind: "estimated" } }, timing: { dspCpuPercent: { last5s: 3 } } };
r = D.troubleshoot({ state: base, conn: "ok", diag: { session }, underrunsRecent: 2, status: { running: true, inputDb: -20, outputDb: -18 } }, act);
ok(r.dropouts[0].level === "bad" && /4 dropouts/.test(r.dropouts[0].title), "recent dropouts are a problem: " + r.dropouts[0].title);
ok(r.latency[0].level === "warn" && /75 ms/.test(r.latency[0].title), "high engine delay flagged");
ok(r.latency.some((f) => /queue grew/.test(f.title)), "queue growth explained");
const breakdown = { totalMs: { value: 36.9 }, engineMs: { value: 36.9 }, capturePacketMs: { value: 10 }, queueMs: { value: 8 }, outputBufferMs: { value: 10.5 }, processingMs: { value: 2.2 }, renderMs: { value: 5.7 } };
r = D.troubleshoot({ state: base, conn: "ok", diag: { session: Object.assign({}, session, { latency: breakdown }) }, status: { running: true, inputDb: -20, outputDb: -18 } }, act);
const totalLine = r.latency.find((f) => /Soundstage adds/.test(f.title));
ok(totalLine && totalLine.level === "ok" && /37 ms/.test(totalLine.title) && /renderer/.test(totalLine.detail), "total delay includes processing and renderer");
ok(r.latency.some((f) => /Processing adds 2.2 ms/.test(f.title)) && r.latency.some((f) => /renderer adds 5.7 ms/.test(f.title) && /Match direct sound/.test(f.detail)), "processing and tone match delays explained");
ok(r.latency.some((f) => /Bluetooth delay is not included/.test(f.title)), "Bluetooth still excluded");
r = D.troubleshoot({ state: base, conn: "ok", diag: { session: null, devices: { source: { id: "b", state: "active" }, output: { id: "a", state: "active" }, windowsDefaultId: "a" } }, status: { running: true, inputDb: -120, outputDb: -120 } }, act);
ok(r.audio[0].level === "warn" && /default output is not the capture device/.test(r.audio[0].detail), "silent input explained by Windows default output");
r = D.troubleshoot({ state: Object.assign({}, base, { recovering: true, isRunning: false }), conn: "ok", diag: { recovery: { phase: "gaveUp", reason: "deviceInvalidated", attempts: 9 } } }, act);
ok(r.audio.some((f) => f.level === "bad" && /gave up/.test(f.title)), "gave up reconnecting is a problem");
r = D.troubleshoot({ state: base, conn: "ok", tracking: { state: "Streaming", measured: { rateHz: 50, jitterMs: 14 } } }, act);
ok(r.tracking[0].level === "warn" && /uneven/.test(r.tracking[0].title), "tracker jitter flagged");
r = D.troubleshoot({ state: base, conn: "ok", hp: { connected: true, battery: 9, model: "WH" } }, act);
ok(r.bluetooth[0].level === "warn" && /9%/.test(r.bluetooth[0].title), "low battery flagged");
const rep = JSON.parse(D.buildReport({ state: Object.assign({}, base, { error: "Could not open C:\\Users\\someone\\AppData\\x for Virtual Audio Driver", devices: [{ id: "{0.0.0.1}.{abc}", name: "Virtual Audio Driver" }] }), conn: "ok", info: { engine: "rust", client: "soundstage-app 0.6.0" } }, false));
ok(!/someone/.test(JSON.stringify(rep)) && /Users\\\\<user>/.test(JSON.stringify(rep)), "user folder removed from messages");
ok(!/Virtual Audio Driver/.test(JSON.stringify(rep)), "device names replaced inside messages too");
ok(rep.engineInfo && rep.engineInfo.client === undefined, "client string dropped");
ok(rep.state.devices[0].id.startsWith("dev-"), "device id hashed");
ok(P.nameProblem("CON") && P.nameProblem("a.") && P.nameProblem("x/y") && !P.nameProblem("Late night"), "profile name rules");
ok(P.pathProblem("relative.json") && P.pathProblem("C:\\a\\..\\b.json") && P.pathProblem("\\\\srv\\s\\a.json") && P.pathProblem("C:\\a\\b.txt") && !P.pathProblem("C:\\Users\\x\\Documents\\Soundstage\\Music.json"), "path rules");
ok(P.joinPath("C:\\Users\\x\\Documents\\Soundstage", P.fileName("My: mix")) === "C:\\Users\\x\\Documents\\Soundstage\\My_ mix.json", "export path");
ok(P.exeName("Game") === "game.exe" && P.exeName(" Discord.EXE ") === "discord.exe" && P.exeName("C:\\x\\a.exe") === null && P.exeName("") === null && P.exeName(".exe") === null && P.exeName("x".repeat(129)) === null, "auto rule app names match the engine");
{
  const why = win.SoundstagePages.eq._test.silentReason;
  const eq = (o) => ({ enabled: true, eq: Object.assign({ enabled: true, mode: "Parametric", bands: [], graphicGains: [0, 0], preampDb: 0 }, o) });
  const on = { isOn: true }, band = (o) => [Object.assign({ enabled: true, kind: "Peaking", gainDb: 0 }, o)];
  ok(why(null, eq()) === "" && why(on, null) === "", "EQ note: nothing before the data is there");
  ok(/Spatial audio is off/.test(why({ isOn: false }, eq())) && /Direct compare/.test(why({ isOn: true, directCompare: true }, eq())), "EQ note: spatial off, direct compare");
  ok(/Processing is off/.test(why(on, Object.assign(eq(), { enabled: false }))) && /EQ is off/.test(why(on, eq({ enabled: false }))), "EQ note: switches off");
  ok(/flat/.test(why(on, eq())) && /flat/.test(why(on, eq({ bands: band({ enabled: false, gainDb: 6 }) }))) && /flat/.test(why(on, eq({ mode: "Graphic", bands: band({ gainDb: 6 }) }))), "EQ note: on but flat");
  ok([eq({ bands: band({ gainDb: 3 }) }), eq({ bands: band({ kind: "HighPass" }) }), eq({ preampDb: -3 }), eq({ mode: "Graphic", graphicGains: [0, 2] })].every((c) => why(on, c) === ""), "EQ note: gone once the EQ does something");
  ok(why({ isOn: false, useDefaults: { enabled: true } }, eq()) === "", "EQ note: left to the defaults note");
}
{
  const gv = win.SoundstagePages.tracking._test.gameViewStatus;
  const on = { isRunning: true, settings: { tracking: true } }, live = { tracked: true }, g = { enabled: true, mode: "keys", leftKey: "Q", rightKey: "" };
  ok(gv(Object.assign({}, g, { enabled: false }), on, live, null)[0] === "Off" && gv(g, on, live, null)[0] === "On" && gv(Object.assign({}, g, { mode: "smooth", leftKey: "", clientInstalled: true }), on, live, null)[0] === "On" && gv(Object.assign({}, g, { mode: "smooth" }), on, live, null)[0] === "Not available", "game view: off and on");
  ok(/spatial audio/.test(gv(g, { isRunning: false, settings: { tracking: true } }, live, null)[2]) && /Head tracking/.test(gv(g, { isRunning: true, settings: { tracking: false } }, live, null)[2]) && /Choose/.test(gv(Object.assign({}, g, { leftKey: "" }), on, live, null)[2]) && gv(g, on, live, "x")[0] === "Not available", "game view: says what is missing");
}
let w = P.withRule([{ app: "game.exe", profile: "Gaming", missing: false }], "Discord", "Communication");
ok(w.rules && w.rules.length === 2 && w.rules[1].app === "discord.exe" && !("missing" in w.rules[0]), "auto rule added at the end, without display fields");
ok(P.withRule(w.rules, "GAME.exe", "Music").error && P.withRule([], "a/b", "Music").error && P.withRule([], "a", "").error, "auto rule refusals (repeat, folder, no profile)");
ok(P.withRule(Array.from({ length: 32 }, (_, i) => ({ app: "a" + i + ".exe", profile: "P" })), "b", "P").error, "at most 32 auto rules");
const mv = P.moveRule(w.rules, 1, -1);
ok(mv[0].app === "discord.exe" && mv[1].app === "game.exe" && w.rules[0].app === "game.exe", "auto rule moved up without changing the original");
ok(P.moveRule(w.rules, 0, -1)[0].app === "game.exe" && P.moveRule(w.rules, 1, 1)[1].app === "discord.exe", "auto rule moves stop at the ends");
// Headphones page: which controls are normal, greyed out, marked or hidden (hp-access.js).
const HA = win.HpAccess;
const caps = (status) => [{ id: "noiseControl", status, reason: "Not verified on this model." }, { id: "volume", status: "supported", reason: "" }];
const dev = (model, status, allow) => ({ model, current: { model }, allowUnverified: allow, capabilities: caps(status) });
ok(HA.forFeature(null, "noiseControl").state === "normal" && HA.forFeature({}, "noiseControl").state === "normal", "no capability table: controls behave as before");
ok(HA.forFeature({ capabilities: "x" }, "noiseControl").state === "normal" && HA.forFeature({ model: "WH-1000XM5", current: {}, capabilities: [null, 3] }, "noiseControl").state === "normal", "malformed data does not throw");
ok(HA.forFeature(dev("unknown", "unverified", false), "noiseControl").state === "normal", "unknown model: unchanged");
ok(HA.forFeature(Object.assign(dev("WH-1000XM5", "unverified", false), { current: null }), "noiseControl").state === "normal", "no headset in the devices data: unchanged");
ok(HA.forFeature(dev("WH-1000XM6", "supported", false), "noiseControl").state === "normal", "supported: normal");
const blocked = HA.forFeature(dev("WH-1000XM5", "unverified", false), "noiseControl");
ok(blocked.state === "blocked" && /WH-1000XM5/.test(HA.hintText(blocked)) && /Not verified/.test(HA.tipText(blocked)), "unverified and not allowed: greyed out with the reason");
const marked = HA.forFeature(dev("WH-1000XM4", "unverified", true), "noiseControl");
ok(marked.state === "unverified" && /allowed unverified/.test(HA.tipText(marked)), "unverified and allowed: marked");
ok(HA.forFeature(dev("WH-1000XM6", "unsupported", false), "noiseControl").state === "hidden", "unsupported: hidden");
ok(HA.forFeature(dev("WH-1000XM5", "unverified", false), "missingFeature").state === "normal", "a feature the table does not list: unchanged");
ok(HA.combine([{ state: "normal" }, { state: "blocked" }]).state === "blocked" && HA.combine([{ state: "hidden" }, { state: "unverified" }]).state === "unverified" && HA.combine([{ state: "hidden" }, { state: "hidden" }]).state === "hidden", "combined groups");
ok(Object.keys(HA.COMMAND_FEATURE).length === 16 && HA.COMMAND_FEATURE["hp.eqBands"] === "equalizer", "every control command maps to a capability");
// Listening mode and voice assistant: what the headset or the engine would refuse is greyed out.
const greyed = (list) => list.filter((o) => o.disabled).map((o) => o.value).join();
const va = (value, available) => ({ value, available, options: [{ value: 48, name: "Phone" }, { value: 52, name: "Sony" }, { value: 255, name: "None" }] });
let mc = HA.moreControls({ listening: null });
ok(mc.listening === null && mc.assistants === null, "headset (or classic engine) without listening modes: not shown");
mc = HA.moreControls({ listening: { mode: "standard", roomSize: 0, backgroundMusic: false, cinema: null }, voiceAssistant: va(52, true) });
ok(greyed(mc.listening.modes) === "backgroundMusic" && mc.listening.modes.length === 2 && /Background music/.test(mc.listening.hint) && greyed(mc.assistants) === "", "a mode the headset disabled is greyed out with why; a mode it lacks is not listed");
mc = HA.moreControls({ listening: { mode: "backgroundMusic", roomSize: 0, backgroundMusic: true, cinema: true }, voiceAssistant: va(255, true) });
ok(greyed(mc.listening.modes) === "" && greyed(mc.assistants) === "48,52", "background music on: only no voice assistant can be picked");
mc = HA.moreControls({ voiceAssistant: va(63, false) });
ok(greyed(mc.assistants) === "48,52,255,63", "assistant locked by another device: nothing to pick, the current one named");
// Headphones that are not Sony (the engines' audioOnly): sound only, nothing shown as broken.
const buds = { connected: false, connecting: false, status: "x", audioOnly: " Galaxy Buds3 Pro " };
ok(HA.audioOnlyName(buds) === "Galaxy Buds3 Pro" && [null, {}, { connected: false, audioOnly: null }, { connected: false, audioOnly: 5 }, { connected: true, audioOnly: "Buds" }].every((h) => HA.audioOnlyName(h) === ""), "audio-only name: only without a Sony headset; older engines and odd values give none");
ok(HA.noTracker(buds, { state: "Searching" }, { trackerRate: 0 }) === "Galaxy Buds3 Pro" && HA.noTracker(buds, null, null) === "Galaxy Buds3 Pro", "audio-only headphones without a tracker: head tracking not available");
ok(HA.noTracker(buds, { state: "Streaming" }, null) === "" && HA.noTracker(buds, null, { trackerRate: 25 }) === "" && HA.noTracker({ connected: false }, null, null) === "", "a tracker that streams, or no audio-only headphones: unchanged");
const kinds = [{ id: "v", kind: "virtual" }, { id: "s", kind: "speakers" }, { id: "o" }, { id: "e", kind: "headset" }, { id: "h", kind: "headphones" }];
ok(HA.headphonesFirst(kinds).map((d) => d.id).join() === "h,e,s,o,v" && kinds[0].id === "v", "output list: headphones first, virtual devices last, the original untouched");
ok(HA.headphonesFirst([{ id: "b" }, { id: "a" }]).map((d) => d.id).join() === "b,a", "output list without kinds (older engine): engine order");
ok(/is a speaker/.test(HA.outputHint(kinds, "s")) && [["h"], ["o"], [null]].every(([id]) => HA.outputHint(kinds, id) === ""), "output hint: only for speakers");
ok(/could not start/.test(HA.trackerText(true)) && /No head-tracking data/.test(HA.trackerText(undefined)), "tracker banner: names a sensor Windows could not start");
r = D.troubleshoot({ state: Object.assign({}, base, { trackerMissing: true }), conn: "ok", hp: buds, tracking: { state: "Searching" }, status: { running: true, trackerRate: 0, inputDb: -20, outputDb: -18 } }, act);
ok(r.tracking.length === 1 && r.tracking[0].level === "info" && r.bluetooth.length === 1 && r.bluetooth[0].level === "info" && !r.tracking.concat(r.bluetooth).some((f) => f.actions && f.actions.length), "diagnostics: audio-only headphones are information, not a problem to fix");
r = D.troubleshoot({ state: Object.assign({}, base, { trackerMissing: true }), conn: "ok", hp: { connected: false, status: "" } }, act);
ok(r.tracking[0].level === "warn" && r.bluetooth[0].level === "warn", "diagnostics without audioOnly: warnings as before");
const budsReport = (keep) => D.buildReport({ state: base, conn: "ok", hp: Object.assign({}, buds, { audioOnly: "Someone's Buds" }) }, keep);
ok(!/Someone/.test(budsReport(false)) && /Someone/.test(budsReport(true)), "report: the audio-only name goes with the other device names");
// The browser preview's devices data, for each previewed model.
function previewFor(model, allow) {
  const R = {}, events = [], subs = {};
  let gate = null;
  const B = { preview: true, previewResponders: R, previewModel: model, previewAllowUnverified: allow, previewEmit: (t, d) => events.push([t, d]),
    on: (t, fn) => { (subs[t] = subs[t] || []).push(fn); return () => {}; }, setPreviewHpGate: (fn) => { gate = fn; } };
  const pw = { Bridge: B, HpAccess: HA };
  const pctx = vm.createContext({ window: pw, console, JSON, Math, Object, Array, String, Number, setTimeout: (fn) => fn(), clearTimeout: () => {}, setInterval: () => 0, clearInterval: () => {}, performance: { now: () => 0 }, Promise, Error, URLSearchParams, Float32Array, Float64Array, Map, Set, Date });
  vm.runInContext(fs.readFileSync(path.join(ui, "pages", "preview-data.js"), "utf8"), pctx);
  return { R, events, gate: (cmd) => gate && gate(cmd) };
}
let pv = previewFor("WH-1000XM6", false);
ok(HA.forFeature(pv.R["devices.list"](), "noiseControl").state === "normal" && !pv.gate("hp.noise"), "preview XM6: controls normal and sent");
ok(pv.events.some((e) => e[0] === "devices"), "preview sends a devices event");
pv = previewFor("WH-1000XM5", false);
ok(HA.forFeature(pv.R["devices.list"](), "volume").state === "blocked", "preview XM5: greyed out");
ok((pv.gate("hp.volume") || {}).code === "unverified_control" && !pv.gate("hp.connect"), "preview XM5: refused with the engine's error code");
pv.R["devices.setAllowUnverified"]({ on: true });
ok(HA.forFeature(pv.R["devices.list"](), "volume").state === "unverified" && !pv.gate("hp.volume"), "preview XM5 with unverified allowed: marked and sent");
ok(pv.R["devices.list"]().capabilities.find((c) => c.id === "headTracking").status === "supported", "preview XM5: head tracking supported as in the table");
pv = previewFor("WF-1000XM5", true);
ok(HA.forFeature(pv.R["devices.list"](), "noiseControl").state === "unverified" && pv.R["devices.list"]().modelInTable === false, "preview model not in table, allowed: marked");
ok(pv.R["devices.list"]().capabilities.find((c) => c.id === "firmwareUpdate").status === "unsupported", "preview: firmware update never offered");
// Calibration page: headphone correction helpers and the preview's correction.* answers.
vm.runInContext(fs.readFileSync(path.join(ui, "pages", "calibration.js"), "utf8"), ctxv);
const C = win.SoundstagePages.calibration._test;
ok(!C.corrPathProblem("C:\\Users\\x\\Downloads\\Sony WH-1000XM5 ParametricEQ.txt") && !C.corrPathProblem("/home/x/eq.TXT"), "correction path: absolute .txt accepted");
ok(C.corrPathProblem("") && C.corrPathProblem("eq.txt") && C.corrPathProblem("C:\\a\\eq.json") && C.corrPathProblem("\\\\srv\\s\\eq.txt") && C.corrPathProblem("C:\\a\\..\\eq.txt"), "correction path: relative, wrong type, network and .. refused");
const ch = C.corrChoices({ detected: { model: "WH-1000XM5", from: "output", name: "Headphones (WH-1000XM5)" }, models: [{ id: "WH-1000XM6" }, { id: "WH-1000XM5" }, { id: "WH-1000XM4" }] });
ok(ch.length === 5 && ch[0][0] === "auto" && /WH-1000XM5, from the output device/.test(ch[0][1]) && ch[4][0] === "none", "correction model choices: automatic names the detected model, then each model, then none");
ok(/no supported headphones/.test(C.corrChoices(null)[0][1]), "correction model choices without a detection");
const cp = C.curvePath([[20, 0], [20000, 12]], 300, 100, 12);
ok(cp === "M0.0 50.0 L300.0 0.0" && C.curvePath([], 300, 100, 12) === "" && C.curvePath([[1000, 99], [2000, -99]], 300, 100, 12).endsWith(" 100.0"), "correction curve path: log axis, clamped to the range");
pv = previewFor("WH-1000XM5", false);
let hc = pv.R["correction.get"]();
ok(hc.supported && hc.effective === "WH-1000XM5" && hc.detected.from === "headphones" && hc.models.length === 3 && hc.models.every((m) => m.builtIn === false && /No shareable measurement/.test(m.note)), "preview correction: XM5 detected, no built-in data for any model");
ok(hc.headset.noiseMode === null && /Not verified/.test(hc.headset.noiseUnreadable), "preview correction: XM5's noise mode is not read (not verified)");
let threw = null; try { pv.R["correction.import"]({ path: "C:\\x.txt" }); } catch (e) { threw = e; }
ok(threw && threw.code === "unsupported", "preview correction: import refused in the browser");
threw = null; try { pv.R["correction.set"]({ enabled: true }); } catch (e) { threw = e; }
ok(threw && threw.code === "not_found", "preview correction: nothing to switch before an import");
ok(pv.R["correction.set"]({ choice: "WH-1000XM6" }).effective === "WH-1000XM6" && pv.R["correction.set"]({ choice: "none" }).effective === null, "preview correction: a hand choice wins, none turns it off");
ok(pv.events.some((e) => e[0] === "correction"), "preview sends a correction event");
// Ear profile grouping (ear-groups.js) and the preview's profile lists.
vm.runInContext(fs.readFileSync(path.join(ui, "ear-groups.js"), "utf8"), ctxv);
const EG = win.EarGroups;
const ears = [
  { id: "mit-kemar", name: "KEMAR dummy head (MIT)", dataset: "MIT KEMAR (diffuse-field equalized)", origin: "builtIn", itdUs: 709 },
  { id: "sadie-d1", name: "KEMAR dummy head (SADIE)", dataset: "SADIE II", origin: "bundled", itdUs: 789 },
  { id: "sadie-d2", name: "Neumann KU 100 dummy head", dataset: "SADIE II", origin: "bundled", recommended: true, itdUs: 719 },
  { id: "sadie-h3", name: "Listener 3", dataset: "SADIE II", origin: "bundled", itdUs: 766 },
  { id: "hutubs-pp1", name: "FABIAN dummy head (HUTUBS)", dataset: "HUTUBS", origin: "bundled", recommended: true, itdUs: 690 },
  { id: "hutubs-pp9", name: "HUTUBS listener 9", dataset: "HUTUBS", origin: "bundled", itdUs: 600 },
  { id: "viking-t", name: "KEMAR, large pinnae (Viking)", dataset: "Viking v2", origin: "bundled", recommended: true, itdUs: 700 },
  { id: "user-me", name: "Me", dataset: "SADIE II", origin: "user" },
];
const groups = EG.group(ears);
ok(groups[0].label === "Recommended to start" && groups[0].items.map((p) => p.id).join() === "mit-kemar,sadie-d2,hutubs-pp1,viking-t", "recommended group first, built-in included, list order");
ok(groups.map((g) => g.label).join("|") === "Recommended to start|SADIE II|HUTUBS|Your profiles", "then datasets in list order, user profiles last");
ok(EG.order(ears).length === ears.length && new Set(EG.order(ears).map((p) => p.id)).size === ears.length, "every profile appears once");
ok(EG.group([{ id: "mit-kemar", name: "KEMAR" }, { id: "x", name: "X" }]).map((g) => g.label).join("|") === "Recommended to start|Other", "older engine without metadata: built-in recommended, rest under Other");
ok(EG.group(null).length === 0 && EG.order(undefined).length === 0, "no list: no groups");
ok(EG.topPick(ears, "sadie-h3", 4).join() === "sadie-h3,mit-kemar,sadie-d2,hutubs-pp1", "top 4: current, then recommended");
ok(EG.topPick(ears, "viking-t", 4).join() === "viking-t,mit-kemar,sadie-d2,hutubs-pp1", "top 4 with a recommended current profile");
ok(EG.topPick(ears, "gone", 4).join() === "mit-kemar,sadie-d2,hutubs-pp1,viking-t", "top 4 with an unknown current profile");
ok(EG.topPick([{ id: "mit-kemar" }, { id: "a" }, { id: "b" }], "b", 4).join() === "b,mit-kemar,a", "top 4 without recommendations: current, built-in, list order");
ok(EG.headSize(ears[5], ears) === "smaller" && EG.headSize(ears[1], ears) === "larger" && EG.headSize(ears[7], ears) === "" && EG.headSize(ears[0], ears.slice(0, 3)) === "", "head size from ITD, only with enough profiles");
// The preview lists every bundled profile, in index order (bridge.js state and hrtf.list).
const index = JSON.parse(fs.readFileSync(path.join(ui, "..", "..", "assets", "ear-profiles", "index.json"), "utf8"));
const bundledIds = ["mit-kemar"].concat(index.profiles.map((p) => p.id));
const bsrc = fs.readFileSync(path.join(ui, "bridge.js"), "utf8");
const pvHrtf = previewFor("WH-1000XM6", false).R["hrtf.list"]();
ok(pvHrtf.profiles.map((p) => p.id).join() === bundledIds.join(), "preview hrtf.list matches assets/ear-profiles/index.json (" + pvHrtf.profiles.length + " profiles)");
ok(pvHrtf.profiles.every((p) => { const q = index.profiles.find((x) => x.id === p.id); return !q || (q.name === p.name && q.dataset === p.dataset && !!q.recommended === !!p.recommended && q.itdUs === p.itdUs); }), "preview profile names, datasets, recommendations and ITDs match the index");
ok(bundledIds.every((id) => bsrc.includes('"' + id + '"')), "bridge.js preview state lists every bundled profile");
// "Find your EQ" (eq-finder.js): rounds build on each other, one choice changes nothing.
vm.runInContext(fs.readFileSync(path.join(ui, "eq-finder.js"), "utf8"), ctxv);
{
  const F = win.EqFinder._test;
  const base = [6, 5, 3, 0, 0, 0, 0, -11, 0, 0];
  ok(F.ROUNDS.every((r) => { const c = F.choices(r, base); return c.length >= 3 && c.filter((x) => x.same).length === 1 && c.find((x) => x.same).gains.join() === base.join(); }), "EQ finder: every round offers the sound so far once");
  ok(F.ROUNDS.every((r) => F.choices(r, base).every((c) => c.gains.length === 10 && c.gains.every((g) => g >= -12 && g <= 12))), "EQ finder: gains stay within the graphic EQ's range");
  ok(F.ROUNDS.every((r) => { const c = F.choices(r, base).map((x) => x.gains.join()); return new Set(c).size === c.length; }), "EQ finder: no two choices are the same");
  ok(F.choices(F.ROUNDS[4], F.FLAT).length === 1, "EQ finder: the strength round is skipped when nothing was picked");
  ok(F.shuffled([1, 2, 3, 4, 5]).sort().join() === "1,2,3,4,5" && F.shuffled([1, 2, 3], () => 0).join() !== "1,2,3", "EQ finder: choices are shuffled, none lost");
  ok(F.freeName([]) === "My EQ" && F.freeName(["my eq", "My EQ 2"]) === "My EQ 3", "EQ finder: suggests a free name");
}
// "Use Soundstage defaults" (use-defaults.js), the preview's state for it (bridge.js) and
// the preview's fx and correction answers while it is on (preview-data.js).
vm.runInContext(fs.readFileSync(path.join(ui, "use-defaults.js"), "utf8"), ctxv);
const U = win.UseDefaults;
const RUST_COVERS = ["earProfile", "measuredModel", "room", "matchDirect", "processing", "headphoneCorrection"];
const udState = (over, settings) => ({ settings: Object.assign({ earProfile: "sadie-h3", measuredModel: true }, settings),
  useDefaults: Object.assign({ enabled: false, covers: RUST_COVERS, defaultEarProfile: "mit-kemar", defaultEarProfileName: "KEMAR dummy head (MIT)", previousEarProfile: null, previousEarProfileName: null }, over) });
ok(U.info({}) === null && U.info(null) === null && U.earQuick({ settings: { earProfile: "x" } }) === null, "older engine without useDefaults: no switch, no shortcut");
ok(/default ear profile \(KEMAR dummy head \(MIT\)\)/.test(U.summary(udState().useDefaults)) && /processing chain/.test(U.summary(udState().useDefaults)) && /no headphone correction/.test(U.summary(udState().useDefaults)) && /stay saved/.test(U.summary(udState().useDefaults)), "summary names what plays and that choices are kept");
const classicUd = udState({ covers: ["earProfile", "measuredModel", "room", "matchDirect"] }).useDefaults;
ok(!/processing/.test(U.summary(classicUd)) && !/correction/.test(U.summary(classicUd)), "classic engine: summary leaves out what it does not have");
ok(U.pageNote(udState().useDefaults, "eq") === "" && /not playing/.test(U.pageNote(udState({ enabled: true }).useDefaults, "eq")) && /default room/.test(U.pageNote(udState({ enabled: true }).useDefaults, "room")), "page notes only while on");
ok(U.pageNote(Object.assign({}, classicUd, { enabled: true }), "eq") === "" && /default ear profile/.test(U.pageNote(Object.assign({}, classicUd, { enabled: true }), "calibration")), "page notes follow what the engine covers");
let q = U.earQuick(udState());
ok(q && q.action === "default" && q.id === "mit-kemar" && /KEMAR/.test(q.label), "ear shortcut: use the default");
q = U.earQuick(udState({ previousEarProfile: "sadie-h3", previousEarProfileName: "Listener 3" }, { earProfile: "mit-kemar" }));
ok(q && q.action === "back" && q.id === "sadie-h3" && q.label === "Back to Listener 3", "ear shortcut: back to the previous profile");
ok(U.earQuick(udState({}, { earProfile: "mit-kemar" })) === null, "ear shortcut: none on the default with nothing to go back to");
let sentDefaults = null;
U.set({ request: (cmd, args) => { sentDefaults = [cmd, args]; return Promise.resolve({}); } }, 1);
ok(sentDefaults[0] === "defaults.set" && sentDefaults[1].enabled === true, "set sends defaults.set with a boolean");
// bridge.js preview
const bwin = {};
const bctx = vm.createContext({ window: bwin, location: { search: "" }, console, JSON, Math, Object, Array, String, Number, Promise, Error, URLSearchParams, Map, Set, Date,
  setTimeout: (fn) => { fn(); return 0; }, clearTimeout: () => {}, setInterval: () => 0, clearInterval: () => {}, performance: { now: () => 0 } });
vm.runInContext(fs.readFileSync(path.join(ui, "bridge.js"), "utf8"), bctx);
const PB = bwin.Bridge;
let bstate = null;
PB.on("state", (st) => { bstate = st; });
PB.send({ cmd: "hello" });
ok(bstate && bstate.useDefaults && bstate.useDefaults.enabled === false && bstate.useDefaults.effective.earProfile === "mit-kemar", "preview state reports the switch, off");
PB.send({ cmd: "setSetting", key: "earProfile", value: "sadie-h3" });
PB.send({ cmd: "setSetting", key: "earProfile", value: "mit-kemar" });
ok(bstate.useDefaults.previousEarProfile === "sadie-h3" && bstate.useDefaults.previousEarProfileName === "Listener 3", "preview: choosing the default remembers the one before");
PB.send({ cmd: "setSetting", key: "earProfile", value: "sadie-h3" });
ok(bstate.useDefaults.previousEarProfile === null, "preview: going back clears it");
PB.send({ cmd: "setSetting", key: "roomPercent", value: 40 });
PB.send({ cmd: "defaults.set", enabled: true });
ok(bstate.useDefaults.enabled && bstate.useDefaults.effective.earProfile === "mit-kemar" && bstate.useDefaults.effective.roomPercent === 15 && bstate.settings.earProfile === "sadie-h3" && bstate.settings.roomPercent === 40, "preview: on plays the defaults and keeps the settings");
PB.send({ cmd: "defaults.set", enabled: false });
ok(!bstate.useDefaults.enabled && bstate.useDefaults.effective.earProfile === "sadie-h3" && bstate.useDefaults.effective.roomPercent === 40, "preview: off plays the settings again");
// preview-data.js follows the state
const pdSubs = {};
const pdB = { preview: true, previewResponders: {}, previewModel: "WH-1000XM5", previewEmit: () => {}, on: (t, fn) => { (pdSubs[t] = pdSubs[t] || []).push(fn); return () => {}; }, setPreviewHpGate: () => {} };
const pdctx = vm.createContext({ window: { Bridge: pdB, HpAccess: HA }, console, JSON, Math, Object, Array, String, Number, setTimeout: (fn) => fn(), clearTimeout: () => {}, setInterval: () => 0, clearInterval: () => {}, performance: { now: () => 0 }, Promise, Error, URLSearchParams, Float32Array, Float64Array, Map, Set, Date });
vm.runInContext(fs.readFileSync(path.join(ui, "pages", "preview-data.js"), "utf8"), pdctx);
ok(pdB.previewResponders["fx.get"]().defaults === false && pdB.previewResponders["correction.get"]().defaultsOn === false, "preview fx and correction: defaults off");
(pdSubs.state || []).forEach((fn) => fn({ useDefaults: { enabled: true } }));
ok(pdB.previewResponders["fx.get"]().defaults === true && pdB.previewResponders["correction.get"]().defaultsOn === true && pdB.previewResponders["correction.get"]().active === false, "preview fx and correction: defaults on, no correction plays");
// HRTF library: SOFA import helpers (pages/hrtf.js) and the preview's answers.
ok(H.sourceKind("C:\\x\\Ears.SOFA") === "sofa" && H.sourceKind(" C:\\x\\a.hrir ") === "hrir" && H.sourceKind("C:\\x\\a.wav") === "" && H.sourceKind("") === "", "import file kinds");
const sofaInfo = { conventions: "SimpleFreeFieldHRIR", conventionsVersion: "1.0", title: "KEMAR", license: "", measuredRate: 44100, measuredDirections: 710, distanceM: 1.4, taps: 512, positionType: "spherical", organization: "", database: "", listener: "" };
const rows = H.sofaRows(sofaInfo);
ok(rows.find((r) => r[0] === "Measured")[1] === "44.1 kHz, 710 directions, 1.4 m away" && rows.find((r) => r[0] === "Licence stated")[1] === "None stated in the file" && !rows.some((r) => r[0] === "Organization"), "SOFA rows: facts, no invented licence, empty rows left out");
let fill = H.fillFromSofa({ name: "Mine", dataset: "", licence: " " }, { name: "KEMAR", dataset: "MIT", subject: "", licence: "CC-BY-4.0", attribution: "Gardner" });
ok(fill.values.name === "Mine" && fill.values.dataset === "MIT" && fill.values.licence === "CC-BY-4.0" && fill.filled.join() === "dataset,licence,attribution", "suggestions fill only empty fields");
fill = H.fillFromSofa({}, { name: "", licence: "" });
ok(fill.filled.length === 0 && !fill.values.licence, "nothing stated: nothing filled");
let ia = H.importArgs("C:\\a.sofa", { name: " X ", licence: "" }, true, true);
ok(ia.name === "X" && ia.licence === "" && ia.select === true, "SOFA import sends cleared fields as empty");
ia = H.importArgs("C:\\a.hrir", { name: "X", licence: "" }, false, false);
ok(!("licence" in ia) && ia.name === "X", "pack import sends only filled fields");
const pvS = previewFor("WH-1000XM6", false);
let previewNoPack = false;
try { pvS.R["hrtf.validate"]({ path: "C:\\x\\a.hrir" }); } catch (e) { previewNoPack = e.code === "unsupported"; }
ok(previewNoPack, "preview cannot read packs");
const sofaDone = (async () => {
  const v = await pvS.R["hrtf.validate"]({ path: "C:\\x\\H7.sofa" });
  ok(v.ok && v.pack.directions > 0 && v.sofa.suggested.subject === "H7" && v.sofa.conventions === "SimpleFreeFieldHRIR", "preview validates a SOFA path with made-up facts");
  let refused = "";
  try { await pvS.R["hrtf.validate"]({ path: "C:\\x\\broken.sofa" }); } catch (e) { refused = e.message; }
  ok(/SimpleFreeFieldHRIR/.test(refused), "preview refuses a 'broken' SOFA path with the engine's kind of message");
  const imp = await pvS.R["hrtf.import"]({ path: "C:\\x\\H7.sofa", name: "My ears", licence: "", select: true });
  ok(imp.ok && imp.profile.origin === "user" && imp.profile.licence === "" && imp.selected === imp.profile.id && imp.profiles.some((p) => p.id === imp.profile.id), "preview import adds a user profile with the edited metadata");
  const rem = pvS.R["hrtf.remove"]({ profileId: imp.profile.id });
  ok(rem.ok && !rem.profiles.some((p) => p.id === imp.profile.id) && rem.selected === "mit-kemar", "preview removes it again");
})();
// App mixer: the placement guide's pure parts (pages/mixer.js) and the preview's mixer data.
vm.runInContext(fs.readFileSync(path.join(ui, "pages", "mixer.js"), "utf8"), ctxv);
const MX = win.SoundstagePages.mixer._test;
const outs = [
  { name: "Speakers (Virtual Audio Driver)", role: "capture", virtual: true, playing: [{ pid: 1, name: "Game" }] },
  { name: "Headphones (WH-1000XM5 Stereo)", role: "headphones", virtual: false, playing: [] },
  { name: "Speakers (Realtek(R) Audio)", role: "other", virtual: false, playing: [] },
  { name: "CABLE Input (VB-Audio Virtual Cable)", role: "other", virtual: true, playing: [{ pid: 9, name: "OBS" }] },
  { name: "Speakers (Steam Streaming Speakers)", role: "other", virtual: true, playing: [{ pid: 1, name: "Game" }] },
];
let sg = MX.suggestTarget(outs, 1, "Speakers (Virtual Audio Driver)");
ok(sg.kind === "virtual" && sg.pick.name === "Speakers (Steam Streaming Speakers)", "guide suggests a free virtual device (the app's own session there does not count)");
ok(sg.otherVirtual.length === 1 && sg.realOutputs[0] === "Speakers (Realtek(R) Audio)" && /no other app plays to/.test(MX.suggestionText(sg)), "guide keeps the others for reference");
sg = MX.suggestTarget(outs.slice(0, 4), 1, "Speakers (Virtual Audio Driver)");
ok(sg.kind === "virtualBusy" && sg.pick.name.startsWith("CABLE") && sg.pick.busy[0] === "OBS" && /OBS plays there too/.test(MX.suggestionText(sg)), "a virtual device another app uses is suggested with a warning");
ok(MX.suggestTarget(outs.slice(0, 4), 1, "", [9]).kind === "virtual", "other separated apps on that device do not make it busy");
sg = MX.suggestTarget(outs.slice(0, 3), 1, "Speakers (Virtual Audio Driver)");
ok(sg.kind === "none" && sg.pick === null && !sg.install.some((x) => /Virtual Audio Driver/.test(x)) && sg.install.some((x) => /Steam Streaming/.test(x)), "no spare device: suggests installing another kind than the one captured");
const noneText = MX.suggestionText(sg);
ok(/No spare virtual playback device/.test(noneText) && /Realtek/.test(noneText) && /nothing plugged in/.test(noneText), "no spare device: real outputs only with a caveat");
ok(!MX.suggestTarget(outs, 1, "").pick.name.includes("Headphones") && outs.filter((o) => o.role !== "other").every((o) => o.name !== MX.suggestTarget(outs, 1, "").pick.name), "never the capture device or the headphones");
ok(MX.suggestTarget(null, 1, null).kind === "none" && MX.suggestTarget([null, { role: "other" }, 5], 1).kind === "none", "malformed outputs do not throw");
ok(/Add a second virtual playback device/.test(MX.suggestionText(MX.suggestTarget([], 1, ""))), "nothing at all: still says what to do");
const appWith = (spatialise, mainMix, extra) => Object.assign({ pid: 1, name: "Game", canSeparate: true, placement: { spatialise }, mainMix, routing: { code: "separate" }, separate: { state: "running" } }, extra || {});
ok(MX.guideStatus(appWith(false, { state: "heard" })) === "off" && MX.guideStatus(null) === "off", "guide status: off when not separated");
ok(MX.guideStatus(appWith(true, { state: "heard", via: "capture" })) === "heard" && MX.guideStatus(appWith(true, { state: "clear" })) === "clear" && MX.guideStatus(appWith(true, { state: "unknown" })) === "unknown", "guide status from mainMix");
ok(MX.guideStatus(appWith(true, undefined, { routing: { code: "separateDouble" } })) === "heard" && MX.guideStatus(appWith(true, undefined)) === "clear" && MX.guideStatus(appWith(true, undefined, { routing: { code: "separateWaiting" } })) === "unknown", "guide status from the routing code of an engine without mainMix");
const D0 = MX.GUIDE_DONE_MS;
let g = MX.guideOpen("heard", "auto", 1000);
ok(g.open && !g.holdOpen && g.doneAt === null, "turning separation on opens the guide");
g = MX.guideNext(g, "heard", 2000);
ok(g.open && g.doneAt === null, "stays open while still heard");
g = MX.guideNext(g, "unknown", 2500);
ok(g.open, "stays open while the app is silent");
g = MX.guideNext(g, "clear", 3000);
ok(g.open && g.doneAt === 3000, "done: shown, timer starts");
g = MX.guideNext(g, "heard", 3500);
ok(g.open && g.doneAt === null, "heard again: timer reset");
g = MX.guideNext(MX.guideNext(g, "clear", 4000), "clear", 4000 + D0 - 1);
ok(g.open, "done stays visible for a moment");
g = MX.guideNext(g, "clear", 4000 + D0);
ok(!g.open && g.confirmed, "closes by itself once confirmed");
ok(!MX.guideNext(g, "heard", 9000).open, "a closed guide stays closed (reopen from the row)");
g = MX.guideOpen("clear", "manual", 0);
ok(g.open && g.holdOpen && MX.guideNext(g, "clear", 60000).open, "opened by hand while already done: stays until closed");
ok(MX.guideNext(MX.guideNext(g, "heard", 1), "clear", 2).holdOpen === false, "after a change it closes by itself again");
ok(!MX.guideNext(MX.guideOpen("heard", "manual", 0), "off", 1).open && !MX.guideOpen("off", "auto", 0).open, "separation off closes it");
let ln = MX.guideLine(appWith(true, { state: "heard", via: "capture" }), "heard", "Speakers (Virtual Audio Driver)");
ok(ln[0] === "warn" && /Still heard in the main mix/.test(ln[1]) && /Virtual Audio Driver/.test(ln[1]), "live line: still heard");
ok(/straight to the headphones/.test(MX.guideLine(appWith(true, { state: "heard", via: "headphones" }), "heard", "x")[1]), "live line: heard through the headphones");
ln = MX.guideLine(appWith(true, { state: "clear" }), "clear", "x");
ok(ln[0] === "ok" && ln[1] === "Done: only heard at its own position.", "live line: done");
ok(/while spatial audio is on/.test(MX.guideLine(appWith(true, { state: "clear" }, { separate: { state: "waiting" } }), "clear", "x")[1]), "live line: done while spatial audio is off");
ok(/confirms by itself once it plays/.test(MX.guideLine(appWith(true, { state: "unknown" }), "unknown", "x")[1]), "live line: silent app");
// The preview's mixer data (pages/preview-data.js), with and without a spare device.
function mixerPreview(withSpare) {
  const R = {}, events = [];
  let hook = null;
  const devs = [{ id: "hp", name: "Headphones (WH-1000XM6 Stereo)" }, { id: "steam", name: "Speakers (Steam Streaming Speakers)" }, { id: "spk", name: "Speakers (Realtek(R) Audio)" }]
    .concat(withSpare ? [{ id: "vad", name: "Speakers (Virtual Audio Driver)" }] : []);
  const B = { preview: true, previewResponders: R, previewModel: "WH-1000XM6", previewEmit: (t, d) => events.push([t, d]), on: () => () => {}, setPreviewHpGate: () => {},
    previewDevices: devs, previewDeviceIds: { output: "hp", source: "steam" }, setPreviewSettingsHook: (fn) => { hook = fn; } };
  const c = vm.createContext({ window: { Bridge: B, HpAccess: HA }, console, JSON, Math, Object, Array, String, Number, setTimeout: (fn) => fn(), clearTimeout: () => {}, setInterval: () => 0, clearInterval: () => {}, performance: { now: () => 0 }, Promise, Error, URLSearchParams, Float32Array, Float64Array, Map, Set, Date, RegExp });
  vm.runInContext(fs.readFileSync(path.join(ui, "pages", "preview-data.js"), "utf8"), c);
  return { R, events, open: (w) => hook && hook(w) };
}
const mp = mixerPreview(true);
let md = mp.R["mixer.list"]();
const byName = (d, n) => d.apps.find((a) => a.name === n);
ok(MX.guideStatus(byName(md, "Forza Horizon 5")) === "heard" && byName(md, "Forza Horizon 5").routing.code !== "separate", "preview: one separated app still heard in the main mix");
ok(MX.guideStatus(byName(md, "Spotify")) === "clear" && byName(md, "Spotify").mainMix.device === "Speakers (Virtual Audio Driver)", "preview: one separated app done");
ok(md.outputs.length === 4 && md.outputs.find((o) => o.role === "capture").name.includes("Steam") && md.outputs.every((o) => !("id" in o)), "preview: outputs as the engine sends them");
const sepPids = md.apps.filter((a) => a.placement.spatialise).map((a) => a.pid);
sg = MX.suggestTarget(md.outputs, byName(md, "Discord").pid, md.captureDevice, sepPids);
ok(sg.kind === "virtual" && sg.pick.name === "Speakers (Virtual Audio Driver)", "preview: suggests the spare virtual device");
const rep2 = mp.R["mixer.setApp"]({ exe: "discord.exe", spatialise: true });
ok(rep2.placement.spatialise === true && MX.guideStatus(byName(mp.R["mixer.list"](), "Discord")) === "heard", "preview: separating Discord starts out heard twice");
mp.open("sound");
ok(MX.guideStatus(byName(mp.R["mixer.list"](), "Discord")) === "heard", "preview: other settings pages change nothing");
mp.open("appsVolume");
md = mp.R["mixer.list"]();
ok(MX.guideStatus(byName(md, "Discord")) === "clear" && MX.guideStatus(byName(md, "Forza Horizon 5")) === "clear" && mp.events.some((e) => e[0] === "mixer"), "preview: after the volume mixer both are done");
const mp2 = mixerPreview(false);
md = mp2.R["mixer.list"]();
ok(MX.suggestTarget(md.outputs, 5120, md.captureDevice, []).kind === "none" && MX.guideStatus(byName(md, "Spotify")) === "off", "preview without a spare device: nothing to suggest");
mp2.open("appsVolume");
ok(MX.guideStatus(byName(mp2.R["mixer.list"](), "Forza Horizon 5")) === "heard", "preview without a spare device: nothing moves");
// The Windows output notice (output-notice.js) and the preview's simulation of it (bridge.js).
vm.runInContext(fs.readFileSync(path.join(ui, "output-notice.js"), "utf8"), ctxv);
const ON = win.OutputNotice;
ok(ON.info({}) === null && ON.info(null) === null && ON.text(null) === null, "older engine without outputNotice: nothing shows");
let nt = ON.text({ kind: "other", current: { id: "spk", name: "Speakers (Realtek(R) Audio)" }, routed: { id: "steam", name: "Virtual Audio Driver" } });
ok(/Windows now plays to \u201cSpeakers \(Realtek\(R\) Audio\)\u201d, so Soundstage isn't processing it/.test(nt.message) && nt.switchLabel === "Switch back" && nt.keepLabel.startsWith("Keep Speakers"), "another device: says where Windows plays and offers both");
ok(nt.keepLabel === "Keep Speakers (Realtek(R) Audio)", "a short device name is kept whole on the button");
const longT = ON.text({ kind: "other", current: { id: "x", name: "Speakers (High Definition Audio Device)" } });
ok(longT.keepLabel.length <= 33 && longT.keepLabel.endsWith("\u2026") && /High Definition Audio Device\)\u201d/.test(longT.message), "a long device name is shortened on the button only: " + longT.keepLabel);
nt = ON.text({ kind: "headphones", current: { id: "hp", name: "Headphones (WH-1000XM6 Stereo)" } });
ok(/straight to your headphones/.test(nt.message) && /without spatial audio/.test(nt.message) && nt.keepLabel === "Keep without spatial audio", "headphones (bypass): said specifically");
ok(/\u201canother device\u201d/.test(ON.text({ kind: "other", current: null }).message), "a device without a name still reads well");
const oToasts = [], oSent = [];
let oHandler = null;
const oApi = {
  on: (t, fn) => { if (t === "output.changed") oHandler = fn; return () => {}; },
  toast: (m, k, o) => oToasts.push({ m, k, o }),
  dismissToast: (key) => oToasts.push({ dismissed: key }),
  request: (cmd) => { oSent.push(cmd); return Promise.resolve(cmd === "output.keep" ? { kept: { id: "spk", name: "Speakers" } } : { switched: true, current: { id: "steam", name: "Virtual Audio Driver" } }); },
};
ON.wire(oApi);
oHandler({ kind: "other", current: { id: "spk", name: "Speakers" }, routed: { id: "steam", name: "Virtual Audio Driver" } });
const oT = oToasts[0];
ok(oT && oT.k === "warn" && oT.o.sticky === true && oT.o.key === ON.KEY && oT.o.actions.length === 2 && oT.o.actions[0].label === "Switch back" && oT.o.actions[1].label === "Keep Speakers", "toast: sticky, keyed, with Switch back and Keep");
ok(oSent.length === 0, "nothing is switched before a press");
oT.o.actions[0].onclick();
oT.o.actions[1].onclick();
ok(oSent.join() === "output.switchBack,output.keep", "the buttons send output.switchBack and output.keep");
oHandler({ kind: "cleared", current: null, reason: "back" });
ok(oToasts.some((t) => t.dismissed === ON.KEY), "toast taken down when the notice clears");
// bridge.js preview with ?output=1 and ?output=hp
function outputPreview(search) {
  const w = {};
  // Timers run at once, except request timeouts (10 s), which never fire here.
  const c = vm.createContext({ window: w, location: { search }, console, JSON, Math, Object, Array, String, Number, Promise, Error, URLSearchParams, Map, Set, Date,
    setTimeout: (fn, ms) => { if (!(ms >= 5000)) fn(); return 0; }, clearTimeout: () => {}, setInterval: () => 0, clearInterval: () => {}, performance: { now: () => 0 } });
  vm.runInContext(fs.readFileSync(path.join(ui, "bridge.js"), "utf8"), c);
  const out = { B: w.Bridge, st: null, ev: [] };
  out.B.on("state", (x) => { out.st = x; });
  out.B.on("output.changed", (x) => out.ev.push(x));
  return out;
}
const budsPv = outputPreview("?model=buds");
let budsHp = null, budsTr = null;
budsPv.B.on("headphones", (x) => { budsHp = x; });
budsPv.B.on("tracking", (x) => { budsTr = x; });
budsPv.B.send({ cmd: "hello" });
ok(HA.audioOnlyName(budsHp) === "Galaxy Buds3 Pro" && budsPv.st.devices[0].kind === "headphones" && budsPv.st.devices.every((d) => d.kind), "preview ?model=buds: audio-only headphones, devices with kinds");
budsPv.B.send({ cmd: "setSpatial", on: true });
budsPv.B.send({ cmd: "tracking.snapshot" });
ok(budsPv.st.isRunning && budsPv.st.trackerMissing && budsPv.st.statusText === "On \u00b7 no head tracking" && budsTr.state === "Searching", "preview ?model=buds: spatial audio runs, no head tracking");
let op = outputPreview("?output=1");
op.B.send({ cmd: "hello" });
ok(op.st.outputNotice === null, "preview: no notice while off");
op.B.send({ cmd: "setSpatial", on: true });
ok(op.st.outputNotice && op.st.outputNotice.kind === "other" && op.st.outputNotice.current.id === "spk" && op.ev[0].kind === "other", "preview ?output=1: Windows moves to the speakers after spatial audio starts");
const settleAll = async () => { for (let i = 0; i < 5; i++) await Promise.resolve(); };
(async () => {
  const kept = await op.B.request("output.keep");
  ok(kept.kept.id === "spk" && op.st.outputNotice === null && op.ev[op.ev.length - 1].reason === "kept", "preview: keep clears the notice and names the kept device");
  op.B.previewOutputChange("spk");
  ok(op.st.outputNotice === null, "preview: the kept device is not asked about again");
  op.B.previewOutputChange("hp");
  ok(op.st.outputNotice && op.st.outputNotice.kind === "headphones", "preview: a new change is asked about (headphones: bypass)");
  const back = await op.B.request("output.switchBack");
  ok(back.switched === true && back.current.id === "steam" && op.st.outputNotice === null && op.ev[op.ev.length - 1].reason === "switchedBack", "preview: switch back clears the notice");
  let refused = null;
  try { await op.B.request("output.keep"); } catch (e) { refused = e; }
  ok(refused && refused.code === "invalid_argument", "preview: keep without a notice is refused like the engines");
  op.B.previewOutputChange("spk");
  op.B.send({ cmd: "setSpatial", on: false });
  ok(op.st.outputNotice === null && op.ev[op.ev.length - 1].reason === "stopped", "preview: turning spatial audio off takes the notice down");
  refused = null;
  try { await op.B.request("output.switchBack"); } catch (e) { refused = e; }
  ok(refused && refused.code === "invalid_argument", "preview: switch back while off is refused");
  const hpv = outputPreview("?output=hp");
  hpv.B.send({ cmd: "setSpatial", on: true });
  ok(hpv.st.outputNotice && hpv.st.outputNotice.kind === "headphones" && hpv.st.outputNotice.current.id === "hp", "preview ?output=hp: straight to the headphones");
  const plain = outputPreview("");
  plain.B.send({ cmd: "setSpatial", on: true });
  ok(plain.st.outputNotice === null, "preview without ?output: no notice");
  await settleAll();
  await sofaDone;
  console.log(fails ? "test-ui-pages: FAIL (" + fails + ")" : "test-ui-pages: PASS");
  process.exit(fails ? 1 : 0);
})();

