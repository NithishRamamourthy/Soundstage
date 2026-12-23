#!/usr/bin/env node
// Unit tests for the pure parts of the page modules (app/ui/pages): the diagnostics
// troubleshooting rules and report privacy, the profiles name and path checks, and the
// automatic switching rule edits.
// Node only, no packages: node tools/test-ui-pages.js [path/to/app/ui]
"use strict";
const fs = require("fs");
const path = require("path");
const vm = require("vm");
const ui = process.argv[2] || path.join(__dirname, "..", "app", "ui");
const win = { SoundstagePages: {}, matchMedia: () => ({ matches: false }) };
const ctxv = vm.createContext({ window: win, document: {}, navigator: {}, console, Proxy, Map, Set, JSON, Math, Date, Object, Array, String, Number });
for (const f of ["diagnostics", "profiles"]) vm.runInContext(fs.readFileSync(path.join(ui, "pages", f + ".js"), "utf8"), ctxv);
const D = win.SoundstagePages.diagnostics._test, P = win.SoundstagePages.profiles._test;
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
let w = P.withRule([{ app: "game.exe", profile: "Gaming", missing: false }], "Discord", "Communication");
ok(w.rules && w.rules.length === 2 && w.rules[1].app === "discord.exe" && !("missing" in w.rules[0]), "auto rule added at the end, without display fields");
ok(P.withRule(w.rules, "GAME.exe", "Music").error && P.withRule([], "a/b", "Music").error && P.withRule([], "a", "").error, "auto rule refusals (repeat, folder, no profile)");
ok(P.withRule(Array.from({ length: 32 }, (_, i) => ({ app: "a" + i + ".exe", profile: "P" })), "b", "P").error, "at most 32 auto rules");
const mv = P.moveRule(w.rules, 1, -1);
ok(mv[0].app === "discord.exe" && mv[1].app === "game.exe" && w.rules[0].app === "game.exe", "auto rule moved up without changing the original");
ok(P.moveRule(w.rules, 0, -1)[0].app === "game.exe" && P.moveRule(w.rules, 1, 1)[1].app === "discord.exe", "auto rule moves stop at the ends");
console.log(fails ? "test-ui-pages: FAIL (" + fails + ")" : "test-ui-pages: PASS");
process.exit(fails ? 1 : 0);
