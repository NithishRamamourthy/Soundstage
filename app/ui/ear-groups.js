// Ear profile grouping, shared by the Sound card's dropdown (app.js), the HRTF library
// page and the calibration page. Pure functions over the engine's profile list (the
// state event's earProfiles or hrtf.list's profiles): no DOM, no engine calls.
//
//   group(list)          [{ key, label, hint, items }]: "Recommended to start" first
//                        (profiles the bundled index marks recommended, plus the built-in
//                        one), then one group per dataset in list order, then the user's
//                        imported profiles. Every profile appears exactly once.
//   order(list)          the same profiles flattened in that order (for prev/next).
//   topPick(list, current, count)
//                        the calibration "Top 4": the same rule as the Rust engine's
//                        calibration::default_profiles.
//   headSize(p, list)    "smaller", "average" or "larger" head from the measured
//                        interaural time difference (itdUs) against the other profiles,
//                        or "" when it is not known.
"use strict";

(() => {
  const BUILT_IN = "mit-kemar";
  const isRecommended = (p) => !!p && (p.recommended === true || (p.id === BUILT_IN && p.recommended !== false));
  const DATASET_LABEL = {
    "MIT KEMAR (diffuse-field equalized)": "MIT KEMAR",
  };
  const DATASET_HINT = {
    "SADIE II": "University of York: 18 listeners and two dummy heads.",
    HUTUBS: "TU Berlin: listeners picked across head sizes, and the FABIAN dummy head.",
    "Viking v2": "One KEMAR head with different replica ears.",
  };

  function group(list) {
    const items = Array.isArray(list) ? list.filter((p) => p && p.id) : [];
    const out = [];
    const rec = items.filter(isRecommended);
    if (rec.length) out.push({ key: "recommended", label: "Recommended to start", hint: "One of each dummy head: average-sized heads and ears, a good first try.", items: rec });
    const byKey = new Map();
    const user = [];
    for (const p of items) {
      if (isRecommended(p)) continue;
      if (p.origin === "user") { user.push(p); continue; }
      const ds = p.dataset || "Other";
      if (!byKey.has(ds)) {
        const g = { key: "ds:" + ds, label: DATASET_LABEL[ds] || ds, hint: DATASET_HINT[ds] || "", items: [] };
        byKey.set(ds, g);
        out.push(g);
      }
      byKey.get(ds).items.push(p);
    }
    if (user.length) out.push({ key: "user", label: "Your profiles", hint: "Imported by you.", items: user });
    return out;
  }

  function order(list) {
    return group(list).reduce((acc, g) => acc.concat(g.items), []);
  }

  function topPick(list, current, count) {
    const items = Array.isArray(list) ? list.filter((p) => p && p.id) : [];
    const ids = items.map((p) => p.id);
    const n = count || 4;
    const out = [];
    const cand = [current].concat(items.filter(isRecommended).map((p) => p.id), [BUILT_IN], ids);
    for (const id of cand) {
      if (out.length >= n) break;
      if (ids.includes(id) && !out.includes(id)) out.push(id);
    }
    return out;
  }

  function headSize(p, list) {
    if (!p || !(p.itdUs > 0)) return "";
    const all = (Array.isArray(list) ? list : []).map((q) => q && q.itdUs).filter((v) => v > 0).sort((a, b) => a - b);
    if (all.length < 6) return "";
    const lo = all[Math.floor(all.length / 3)], hi = all[Math.floor((2 * all.length) / 3)];
    return p.itdUs < lo ? "smaller" : p.itdUs > hi ? "larger" : "average";
  }

  window.EarGroups = { group, order, topPick, headSize, isRecommended, BUILT_IN };
})();
