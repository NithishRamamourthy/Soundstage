// HRTF library: the ear profiles the Rust engine knows (built in, bundled, user), with
// their metadata, attribution and licence, grouped like the Sound card's dropdown
// (recommended first, then by dataset; ear-groups.js); search, filters and a head-size
// sort; side-by-side comparison
// with a quick A/B listen; preview; choosing the profile; importing a .hrir pack or a SOFA
// file (converted by the engine; capability hrtf.sofaImport) after validating it, with the
// SOFA file's own metadata offered for editing; exporting; removing user profiles.
// Everything shown comes from the engine (hrtf.list and the replies of hrtf.validate /
// import / export).
// Contract: pages/README.md.
"use strict";

(() => {
  const NAME = "hrtf";
  const ORIGIN_LABEL = { builtIn: "Built in", bundled: "Bundled", user: "Yours" };

  // ---------------------------------------------------------------- helpers
  function h(tag, props, ...kids) {
    const el = document.createElement(tag);
    if (props) {
      for (const [k, v] of Object.entries(props)) {
        if (v == null || v === false) continue;
        if (k === "class") el.className = v;
        else if (k === "text") el.textContent = v;
        else if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v);
        else if (k === "value" || k === "checked" || k === "disabled") el[k] = v;
        else el.setAttribute(k, v === true ? "" : String(v));
      }
    }
    for (const c of kids.flat()) if (c != null && c !== false) el.append(c.nodeType ? c : document.createTextNode(String(c)));
    return el;
  }
  const errText = (e) => (e && e.message) || String(e);
  const orDash = (v) => (v === undefined || v === null || v === "" || v === 0 ? "–" : String(v));
  function confirmBox(root, title, text, okLabel) {
    return new Promise((resolve) => {
      const done = (v) => { back.remove(); resolve(v); };
      const cancel = h("button", { class: "btn", type: "button", onclick: () => done(false) }, "Cancel");
      const ok = h("button", { class: "btn danger", type: "button", onclick: () => done(true) }, okLabel);
      const back = h("div", { class: "modal-backdrop", role: "presentation" },
        h("div", { class: "modal", role: "dialog", "aria-modal": "true", "aria-label": title },
          h("h3", { text: title }), h("p", { text }), h("div", { class: "modal-actions" }, cancel, ok)));
      back.addEventListener("keydown", (e) => { if (e.key === "Escape") done(false); });
      back.addEventListener("click", (e) => { if (e.target === back) done(false); });
      root.append(back);
      cancel.focus();
    });
  }
  // ------------------------------------------------- import helpers (tested)
  // "sofa", "hrir" or "" for a path typed into the import field.
  function sourceKind(path) {
    const m = /\.(sofa|hrir)$/i.exec(String(path || "").trim());
    return m ? m[1].toLowerCase() : "";
  }
  const kHz = (hz) => (hz / 1000).toFixed(1).replace(/\.0$/, "") + " kHz";
  // The rows describing a converted SOFA file (hrtf.validated's `sofa`), as [label, value].
  function sofaRows(s) {
    if (!s) return [];
    const rows = [
      ["Convention", [s.conventions, s.conventionsVersion].filter(Boolean).join(" ")],
      ["Title", s.title],
      ["Measured", [s.measuredRate ? kHz(s.measuredRate) : "", s.measuredDirections ? s.measuredDirections + " directions" : "", s.distanceM ? s.distanceM + " m away" : ""].filter(Boolean).join(", ")],
      ["Responses", s.taps ? s.taps + " samples, " + (s.positionType || "spherical") + " positions" : ""],
      ["Licence stated", s.license || "None stated in the file"],
      ["Organization", s.organization],
      ["Database", [s.database, s.listener].filter(Boolean).join(", ")],
    ];
    return rows.filter(([, v]) => v);
  }
  // Fills metadata fields from the file's suggestions, never over what the user typed.
  // current: { field: text }; returns { values, filled: [field names that were filled] }.
  function fillFromSofa(current, suggested) {
    const values = Object.assign({}, current);
    const filled = [];
    for (const k of ["name", "dataset", "subject", "licence", "attribution"]) {
      const v = suggested && typeof suggested[k] === "string" ? suggested[k].trim() : "";
      if (v && !String(values[k] || "").trim()) { values[k] = v; filled.push(k); }
    }
    return { values, filled };
  }
  // hrtf.import arguments. For a SOFA file every field is sent, empty ones too, so a field
  // the user cleared stays empty (the engine fills absent fields from the file).
  function importArgs(path, fields, select, isSofa) {
    const args = { path, select: !!select };
    for (const [k, v] of Object.entries(fields)) {
      const t = String(v || "").trim();
      if (t || isSofa) args[k] = t;
    }
    return args;
  }

  function textField(label, placeholder, opts = {}) {
    const input = h(opts.area ? "textarea" : "input", Object.assign({ class: "hr-text" + (opts.area ? " hr-area" : ""), placeholder, "aria-label": label, maxlength: String(opts.max || 4096) }, opts.area ? { rows: "3" } : { type: "text" }));
    return { input, el: h("label", { class: "hr-field" }, h("span", { class: "field-label", text: label }), input) };
  }

  // ------------------------------------------------------------------ page
  function mount(el, api) {
    const subs = [];
    let alive = true;
    let lib = null;             // hrtf.list data: profiles, selected, userFolder, liveSwitches
    let unsupported = false;
    let detailId = null;
    let compare = { a: null, b: null };
    let query = "";
    let originFilter = "all";
    let datasetFilter = "";
    let kindFilter = "all";
    let sortBy = "groups";
    let previewing = null;      // { id, before } while the preview plays
    let validated = null;       // { path, pack, sofa } after a successful validation
    let inflight = 0;
    let busy = "";              // "validate" or "import" while the engine works on a file

    const preview = !!(window.Bridge && window.Bridge.preview);
    const banner = h("div", { class: "banner warn", hidden: true });
    const search = h("input", { type: "search", class: "hr-text hr-search", placeholder: "Search name, dataset, subject, licence", "aria-label": "Search ear profiles" });
    search.addEventListener("input", () => { query = search.value.trim().toLowerCase(); renderList(); });
    const originSel = h("select", { "aria-label": "Filter by origin" }, h("option", { value: "all" }, "All origins"), h("option", { value: "builtIn" }, "Built in"), h("option", { value: "bundled" }, "Bundled"), h("option", { value: "user" }, "Yours"));
    originSel.value = "all";
    originSel.addEventListener("change", () => { originFilter = originSel.value; renderList(); });
    const datasetSel = h("select", { "aria-label": "Filter by dataset" });
    datasetSel.addEventListener("change", () => { datasetFilter = datasetSel.value; renderList(); });
    const kindSel = h("select", { "aria-label": "Filter by kind" }, h("option", { value: "all" }, "Dummy heads and listeners"), h("option", { value: "dummy" }, "Dummy heads"), h("option", { value: "listener" }, "Listeners"));
    kindSel.value = "all";
    kindSel.addEventListener("change", () => { kindFilter = kindSel.value; renderList(); });
    const sortSel = h("select", { "aria-label": "Order" }, h("option", { value: "groups" }, "Grouped"), h("option", { value: "head" }, "Head size, small to large"));
    sortSel.value = "groups";
    sortSel.addEventListener("change", () => { sortBy = sortSel.value; renderList(); });
    const list = h("div", { class: "hr-list", role: "listbox", "aria-label": "Ear profiles" });
    const countLine = h("p", { class: "hint hr-count" });
    const detail = h("div", { class: "hr-detail" });
    const compareBox = h("div", { class: "hr-compare" });
    const libLine = h("p", { class: "hint hr-libline" });

    // Import.
    const impPath = textField("Ear profile file (absolute path, .hrir or .sofa)", "C:\\Users\\you\\Documents\\my-ears.sofa");
    const impHint = h("p", { class: "hint" });
    const progress = h("div", { class: "hr-progress", role: "status", "aria-live": "polite", hidden: true }, h("span", { class: "hr-progressbar", "aria-hidden": "true" }), h("span", { class: "hr-progresstext" }));
    const fillNote = h("p", { class: "hint hr-fillnote", hidden: true });
    const validateBtn = h("button", { class: "btn small", type: "button", onclick: () => validate() }, "Validate");
    const valBox = h("div", { class: "hr-valbox", hidden: true, role: "status" });
    const meta = {
      name: textField("Name", "My ears", { max: 96 }),
      dataset: textField("Dataset", "e.g. SADIE II", { max: 200 }),
      subject: textField("Subject", "e.g. H7", { max: 200 }),
      licence: textField("Licence", "e.g. CC-BY-4.0 (your responsibility)", { max: 200 }),
      sourceUrl: textField("Source URL", "https://…", { max: 500 }),
      attribution: textField("Attribution", "Who measured it and how to cite it", { area: true, max: 2000 }),
    };
    const selectAfter = h("input", { type: "checkbox", "aria-label": "Use it after importing" });
    const importBtn = h("button", { class: "btn small primary", type: "button", disabled: true, onclick: () => doImport() }, "Import");
    impPath.input.addEventListener("input", () => { if (validated && validated.path !== api.cleanPath(impPath.input.value)) { validated = null; fillNote.hidden = true; renderImport(); } });

    // While "Use Soundstage defaults" plays (use-defaults.js), say that these settings are kept.
    const defaultsNote = window.UseDefaults ? window.UseDefaults.banner(api, "hrtf") : null;
    const root = h("div", { class: "pg-hrtf" },
      banner,
      defaultsNote && defaultsNote.el,
      h("div", { class: "grid hr-grid" },
        h("section", { class: "card hr-listcard", "data-search": "hrtf-list" },
          h("div", { class: "card-head" }, h("div", null, h("h2", null, "Ear profiles", null /* the shell shows the Preview badge */), h("p", { class: "hint", text: "HRTF sets the measured renderer can use." }))),
          search,
          h("div", { class: "hr-filters" }, h("div", { class: "select-wrap compact" }, originSel), h("div", { class: "select-wrap compact" }, datasetSel), h("div", { class: "select-wrap compact" }, kindSel), h("div", { class: "select-wrap compact" }, sortSel)),
          countLine, list, libLine),
        h("div", { class: "hr-col" },
          h("section", { class: "card", "data-search": "hrtf-detail" }, detail),
          h("section", { class: "card", "data-search": "hrtf-compare" }, h("div", { class: "card-head" }, h("div", null, h("h2", { text: "Compare" }), h("p", { class: "hint", text: "Pick A and B in the list (the A and B buttons on each row)." }))), compareBox),
          h("section", { class: "card", "data-search": "hrtf-import" },
            h("div", { class: "card-head" }, h("div", null, h("h2", { text: "Import a profile" }), impHint)),
            h("div", { class: "hr-row" }, impPath.el, validateBtn),
            progress,
            valBox,
            fillNote,
            h("div", { class: "hr-meta" }, meta.name.el, meta.dataset.el, meta.subject.el, meta.licence.el, meta.sourceUrl.el, meta.attribution.el),
            h("div", { class: "hr-row hr-importrow" }, h("label", { class: "hr-check" }, selectAfter, h("span", { text: "Use it after importing" })), importBtn)))));
    el.append(root);

    // --------------------------------------------------------- engine I/O
    async function request(cmd, args, quiet, timeoutMs) {
      inflight++;
      try {
        return await api.request(cmd, args || {}, timeoutMs || 15000);
      } catch (e) {
        if (e && e.code === "unknown_command") { unsupported = true; render(); }
        else if (!quiet) api.toast(errText(e), "error");
        throw e;
      } finally { inflight--; }
    }
    function applyList(d) {
      if (!d || !Array.isArray(d.profiles)) return;
      lib = { profiles: d.profiles, selected: d.selected || d.earProfile, userFolder: d.userFolder, liveSwitches: d.liveSwitches };
      unsupported = false;
      if (!detailId || !find(detailId)) detailId = lib.selected;
      for (const k of ["a", "b"]) if (compare[k] && !find(compare[k])) compare[k] = null;
      render();
    }
    async function refresh() {
      try { applyList(await request("hrtf.list", {}, true)); }
      catch (e) { if (!unsupported) showBanner(e && (e.code === "timeout" || e.code === "engine_down") ? "Waiting for the audio engine…" : "Could not read the ear profiles: " + errText(e)); }
    }
    const find = (id) => (lib ? lib.profiles.find((p) => p.id === id) : null);

    async function select(id) {
      try {
        await request("setSetting", { key: "earProfile", value: id });
        if (lib) lib.selected = id;
        previewing = previewing && { id: previewing.id, before: id };
        render();
        api.toast(`Using “${find(id) ? find(id).name : id}”.`);
      } catch (e) { /* toasted */ }
    }
    // hrtf.preview switches the selected profile (it is saved) and plays the test sound.
    async function startPreview(id) {
      const before = previewing ? previewing.before : lib && lib.selected;
      try {
        const r = await request("hrtf.preview", { profileId: id });
        if (lib) lib.selected = r && r.id ? r.id : id;
        previewing = r && r.playing ? { id: r.id || id, before } : null;
        if (r && !r.playing) api.toast("The preview did not start (the engine reported no test sound).", "error");
        render();
      } catch (e) { render(); }
    }
    async function stopPreview(goBack) {
      const p = previewing;
      try {
        await request("hrtf.preview", { profileId: (lib && lib.selected) || "", stop: true });
      } catch (e) { /* toasted */ }
      previewing = null;
      if (goBack && p && p.before && p.before !== (lib && lib.selected)) await select(p.before);
      else render();
    }
    async function exportProfile(id, path, overwrite) {
      if (!path) { api.toast("Type the full path to write, ending in .hrir.", "error"); return; }
      try {
        const r = await request("hrtf.export", { profileId: id, path, overwrite: !!overwrite });
        api.toast(`Exported to ${(r && r.path) || path}.`);
      } catch (e) { /* toasted */ }
    }
    async function removeProfile(p) {
      if (!(await confirmBox(root, "Remove this ear profile?", `“${p.name}” and its copied pack file are deleted from your profile folder.${lib && lib.selected === p.id ? " It is in use, so Soundstage switches to the built-in profile." : ""}`, "Remove"))) return;
      try {
        applyList(await request("hrtf.remove", { profileId: p.id }));
        api.toast(`Removed “${p.name}”.`);
      } catch (e) { /* toasted */ }
    }
    // SOFA files are converted by the engine; an engine without hrtf.sofaImport reads packs only.
    const sofaSupported = () => !api.has || api.has("hrtf.sofaImport") || !(api.capabilities && api.capabilities().length);
    function setProgress(text) {
      progress.hidden = !text;
      progress.lastChild.textContent = text || "";
    }
    async function validate() {
      const path = api.cleanPath(impPath.input.value);
      validated = null;
      fillNote.hidden = true;
      const kind = sourceKind(path);
      if (!path) { impPath.input.focus(); showVal(false, "Type the full path of a .hrir pack or a .sofa file first."); return; }
      if (!kind) { showVal(false, "Ear profiles are imported from .hrir packs or .sofa files."); return; }
      if (kind === "sofa" && !sofaSupported()) { showVal(false, "This audio engine cannot read SOFA files. Update Soundstage, or convert the file to a .hrir pack with tools/ear-profiles/build.py."); renderImport(); return; }
      busy = "validate";
      renderImport();
      valBox.hidden = true;
      setProgress(kind === "sofa" ? "Reading and converting the SOFA file (resampling, equalizing, checking)… Large files take a few seconds." : "Checking the pack…");
      try {
        const r = await request("hrtf.validate", { path }, true, kind === "sofa" ? 120000 : 15000);
        if (r && r.pack) {
          validated = { path, pack: r.pack, sofa: r.sofa || null };
          showVal(true);
          if (r.sofa) applySuggestions(r.sofa);
        } else showVal(false, "The engine did not return the pack details; this engine may be older than the app.");
      } catch (e) {
        showVal(false, unsupported ? "Needs the Rust engine." : errText(e));
      } finally { busy = ""; setProgress(""); renderImport(); }
    }
    function applySuggestions(sofa) {
      const current = {};
      for (const [k, f] of Object.entries(meta)) current[k] = f.input.value;
      const { values, filled } = fillFromSofa(current, sofa.suggested);
      for (const k of filled) meta[k].input.value = values[k];
      const parts = [];
      if (filled.length) parts.push("Filled in from the file's own attributes; edit them before importing.");
      parts.push(sofa.license ? "The licence shown is the one the file states." : "The file states no licence: check where it came from before you share the profile.");
      fillNote.textContent = parts.join(" ");
      fillNote.hidden = false;
    }
    async function doImport() {
      if (!validated) return;
      const fields = {};
      for (const [k, f] of Object.entries(meta)) fields[k] = f.input.value;
      const isSofa = !!validated.sofa;
      const args = importArgs(validated.path, fields, selectAfter.checked, isSofa);
      busy = "import";
      renderImport();
      setProgress(isSofa ? "Converting and importing the SOFA file…" : "Importing…");
      try {
        const r = await request("hrtf.import", args, true, isSofa ? 120000 : 15000);
        applyList(r);
        const p = r && r.profile;
        if (p) detailId = p.id;
        api.toast(`Imported “${p ? p.name : "the profile"}”.`);
        validated = null;
        impPath.input.value = "";
        for (const f of Object.values(meta)) f.input.value = "";
        valBox.hidden = true;
        fillNote.hidden = true;
        render();
      } catch (e) {
        showVal(false, errText(e));
      } finally { busy = ""; setProgress(""); renderImport(); }
    }

    // ------------------------------------------------------------- render
    function showBanner(t) { banner.hidden = !t; banner.textContent = t || ""; }
    function showVal(ok, text) {
      valBox.hidden = false;
      valBox.className = "hr-valbox " + (ok === true ? "ok" : ok === false ? "bad" : "");
      valBox.textContent = "";
      if (ok === true && validated) {
        const p = validated.pack;
        const s = validated.sofa;
        valBox.append(h("div", { class: "hr-valtitle", text: s ? "SOFA file read and converted" : "Valid pack" }));
        if (s) valBox.append(h("div", { class: "hr-kv hr-sofakv" }, ...sofaRows(s).map(([k, v]) => kv(k, v))), h("div", { class: "hr-valsub", text: "Converted pack" }));
        valBox.append(h("div", { class: "hr-kv" }, kv("Sample rate", p.sampleRate + " Hz"), kv("Taps", p.taps), kv("Rings", p.rings), kv("Directions", p.directions), kv("Elevations", `${p.minElevation}° to ${p.maxElevation}°`), kv("Format version", p.formatVersion), kv("SHA-256", p.sha256, true)));
      } else {
        valBox.append(h("div", { class: "hr-valtitle", text: ok === false ? "Not accepted" : "" }), h("div", { text: text || "" }));
      }
    }
    function kv(k, v, mono) { return [h("span", { class: "k", text: k }), h("span", { class: "v" + (mono ? " mono" : ""), text: orDash(v) })]; }

    function render() {
      if (!alive) return;
      const st = api.state();
      if (unsupported || (st && st.engine === "classic")) showBanner("The ear profile library needs the Rust engine (Settings > Engine). The classic engine lists only the built-in and bundled profiles.");
      else if (!lib) showBanner("Waiting for the audio engine…");
      else showBanner("");
      renderFilters();
      renderList();
      renderDetail();
      renderCompare();
      renderImport();
      if (lib) {
        const ls = lib.liveSwitches;
        libLine.textContent = (lib.userFolder ? `Your profiles are kept in ${lib.userFolder}. ` : "") + (ls ? `Switches while playing this session: ${ls.applied} applied, ${ls.rejected} rejected.` : "");
      }
    }
    function renderFilters() {
      const sets = lib ? [...new Set(lib.profiles.map((p) => p.dataset).filter(Boolean))].sort() : [];
      const keep = datasetFilter;
      datasetSel.textContent = "";
      datasetSel.append(h("option", { value: "" }, "All datasets"), sets.map((d) => h("option", { value: d }, d)));
      datasetFilter = sets.includes(keep) ? keep : "";
      datasetSel.value = datasetFilter;
    }
    const isDummy = (p) => /dummy/i.test(p.kind || "") || (!p.kind && /dummy head/i.test(p.name || ""));
    function matches(p) {
      if (originFilter !== "all" && p.origin !== originFilter) return false;
      if (datasetFilter && p.dataset !== datasetFilter) return false;
      if (kindFilter === "dummy" && !isDummy(p)) return false;
      if (kindFilter === "listener" && isDummy(p)) return false;
      if (!query) return true;
      return [p.name, p.id, p.dataset, p.subject, p.licence, p.source, p.kind].some((v) => v && String(v).toLowerCase().includes(query));
    }
    function headText(p) {
      if (!(p.itdUs > 0)) return "";
      const size = EarGroups.headSize(p, lib ? lib.profiles : []);
      const note = { smaller: "smaller head than most here", larger: "larger head than most here", average: "about average here" }[size];
      return `${p.itdUs} µs` + (note ? ` (${note})` : "");
    }
    function renderList() {
      list.textContent = "";
      if (!lib) return;
      const shown = lib.profiles.filter(matches);
      countLine.textContent = `${shown.length} of ${lib.profiles.length} profile${lib.profiles.length === 1 ? "" : "s"}`;
      const sections = sortBy === "head"
        ? [{ key: "head", label: "", items: shown.filter((p) => p.itdUs > 0).sort((a, b) => a.itdUs - b.itdUs || a.name.localeCompare(b.name)).concat(shown.filter((p) => !(p.itdUs > 0))) }]
        : EarGroups.group(shown);
      for (const g of sections) {
        if (g.label) list.append(h("div", { class: "hr-group", role: "presentation" }, h("span", { class: "hr-grouplabel", text: `${g.label} (${g.items.length})` }), g.hint ? h("span", { class: "hr-grouphint", text: g.hint }) : null));
        for (const p of g.items) renderRow(p);
      }
      if (!shown.length) list.append(h("p", { class: "hint hr-none", text: "No profile matches." }));
    }
    function renderRow(p) {
      const inUse = lib.selected === p.id;
      const row = h("div", { class: "hr-item" + (p.id === detailId ? " open" : "") + (inUse ? " inuse" : ""), role: "option", "aria-selected": p.id === detailId ? "true" : "false" },
        h("button", { type: "button", class: "hr-itemmain", "aria-label": `${p.name}, ${p.dataset || "no dataset"}${inUse ? ", in use" : ""}`, onclick: () => { detailId = p.id; renderList(); renderDetail(); } },
          h("span", { class: "hr-itemname" }, p.name, inUse ? h("span", { class: "hr-inuse", text: "In use" }) : null),
          h("span", { class: "hr-itemsub", text: [p.dataset, p.subject, sortBy === "head" && p.itdUs > 0 ? p.itdUs + " µs" : ""].filter(Boolean).join(" · ") || p.id })),
        h("span", { class: "hr-origin hr-o-" + p.origin, text: ORIGIN_LABEL[p.origin] || p.origin }),
        h("button", { type: "button", class: "hr-ab" + (compare.a === p.id ? " on" : ""), "aria-pressed": compare.a === p.id ? "true" : "false", "aria-label": `Compare ${p.name} as A`, onclick: () => setCompare("a", p.id) }, "A"),
        h("button", { type: "button", class: "hr-ab" + (compare.b === p.id ? " on" : ""), "aria-pressed": compare.b === p.id ? "true" : "false", "aria-label": `Compare ${p.name} as B`, onclick: () => setCompare("b", p.id) }, "B"));
      list.append(row);
    }
    function setCompare(k, id) {
      compare[k] = compare[k] === id ? null : id;
      renderList();
      renderCompare();
    }

    function renderDetail() {
      detail.textContent = "";
      const p = detailId && find(detailId);
      if (!p) { detail.append(h("p", { class: "hint", text: lib ? "Select a profile." : "" })); return; }
      const inUse = lib.selected === p.id;
      const playing = previewing && previewing.id === p.id;
      const off = unsupported;
      const exportPath = h("input", { type: "text", class: "hr-text", placeholder: "D:\\" + p.id + ".hrir", "aria-label": "Absolute path to export to (.hrir)" });
      const overwrite = h("input", { type: "checkbox", "aria-label": "Replace an existing file" });
      const parts = [
        h("div", { class: "card-head" },
          h("div", null, h("h2", { text: p.name }), h("p", { class: "hint mono-id", text: p.id })),
          h("span", { class: "hr-origin hr-o-" + p.origin, text: ORIGIN_LABEL[p.origin] || p.origin })),
        h("div", { class: "hr-actions" },
          h("button", { type: "button", class: "btn small" + (inUse ? " on" : " primary"), disabled: inUse || off, onclick: () => select(p.id) }, inUse ? "In use" : "Use this profile"),
          playing
            ? h("button", { type: "button", class: "btn small on", onclick: () => stopPreview(false) }, "Stop preview")
            : h("button", { type: "button", class: "btn small", disabled: off, onclick: () => startPreview(p.id), title: "Switches to this profile and plays the test sound" }, "Preview"),
          previewing && previewing.before && previewing.before !== p.id && playing
            ? h("button", { type: "button", class: "btn small ghost", onclick: () => stopPreview(true) }, `Stop and go back to ${find(previewing.before) ? find(previewing.before).name : previewing.before}`)
            : null,
          p.origin === "user" ? h("button", { type: "button", class: "btn small danger", disabled: off, onclick: () => removeProfile(p) }, "Remove") : null),
        previewing ? h("p", { class: "hint hr-prevnote", text: "Preview switches the ear profile in use (it is saved) and plays the test sound through it." }) : null,
        h("div", { class: "hr-kv" },
          kv("Dataset", p.dataset), kv("Subject", p.subject), kv("Kind", p.kind), kv("Source", p.source), kv("Licence", p.licence),
          kv("Head width cue (ITD at 90°)", headText(p)),
          kv("Measured", measuredText(p)),
          kv("Sample rate", p.sampleRate ? p.sampleRate + " Hz" : ""), kv("Directions", p.directions ? `${p.directions} on ${p.rings} rings` : ""), kv("Taps", p.taps),
          kv("Version", p.version ? `${p.version} (pack format ${p.formatVersion})` : ""), kv("SHA-256", p.sha256, true)),
        p.sourceUrl ? h("div", { class: "hr-url" }, h("span", { class: "field-label", text: "Source URL" }), h("div", { class: "hr-urlrow" }, h("span", { class: "hr-urltext", text: p.sourceUrl }), copyBtn(p.sourceUrl))) : null,
        h("div", { class: "hr-attr" }, h("span", { class: "field-label", text: "Attribution" }), h("p", { class: "hr-attrtext", text: p.attribution || (p.origin === "user" ? "None given when it was imported." : "–") })),
        h("div", { class: "hr-export" }, h("span", { class: "field-label", text: "Export this pack (absolute path, .hrir; the folder must exist)" }),
          h("div", { class: "hr-row" }, exportPath, h("button", { type: "button", class: "btn small", disabled: off, onclick: () => exportProfile(p.id, api.cleanPath(exportPath.value), overwrite.checked) }, "Export")),
          h("label", { class: "hr-check" }, overwrite, h("span", { text: "Replace an existing file" })))];
      for (const n of parts) if (n) detail.append(n);
    }
    function measuredText(p) {
      const parts = [p.measuredRate ? (p.measuredRate / 1000).toFixed(1).replace(/\.0$/, "") + " kHz" : "", p.measuredDirections ? p.measuredDirections + " directions" : "", p.distanceM ? p.distanceM + " m away" : ""].filter(Boolean);
      return parts.join(", ");
    }
    function copyBtn(text) {
      return h("button", { type: "button", class: "btn small ghost", onclick: () => {
        if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(text).then(() => api.toast("Copied."), (e) => api.toast("Could not copy: " + errText(e), "error"));
        else api.toast("Copying is not available here; select the text instead.", "error");
      } }, "Copy");
    }

    function renderCompare() {
      compareBox.textContent = "";
      const A = compare.a && find(compare.a), B = compare.b && find(compare.b);
      if (!A || !B) {
        compareBox.append(h("p", { class: "hint", text: !lib ? "" : A || B ? "Now pick the other one." : "No profiles picked yet." }));
        return;
      }
      const rows = [
        ["Name", (p) => p.name], ["Origin", (p) => ORIGIN_LABEL[p.origin] || p.origin], ["Dataset", (p) => p.dataset], ["Subject", (p) => p.subject], ["Kind", (p) => p.kind], ["Licence", (p) => p.licence],
        ["ITD at 90°", (p) => (p.itdUs ? p.itdUs + " µs" : "")], ["Measured", (p) => measuredText(p)],
        ["Sample rate", (p) => (p.sampleRate ? p.sampleRate + " Hz" : "")], ["Rings", (p) => p.rings], ["Directions", (p) => p.directions], ["Taps", (p) => p.taps],
        ["Version", (p) => p.version], ["Pack format", (p) => p.formatVersion], ["SHA-256", (p) => (p.sha256 ? p.sha256.slice(0, 16) + "…" : "")],
      ];
      const table = h("table", { class: "hr-table" },
        h("thead", null, h("tr", null, h("th", { text: "" }), h("th", { text: "A" }), h("th", { text: "B" }))),
        h("tbody", null, rows.map(([k, f]) => {
          const a = orDash(f(A)), b = orDash(f(B));
          return h("tr", { class: a !== b ? "diff" : "" }, h("th", { text: k }), h("td", { text: a }), h("td", { text: b }));
        })));
      const listen = (p, label) => {
        const playing = previewing && previewing.id === p.id;
        return h("button", { type: "button", class: "btn small" + (playing ? " on" : ""), disabled: unsupported, "aria-pressed": playing ? "true" : "false", onclick: () => (playing ? stopPreview(false) : startPreview(p.id)) }, playing ? `Stop ${label}` : `Listen ${label}`);
      };
      compareBox.append(table,
        h("div", { class: "hr-actions" }, listen(A, "A"), listen(B, "B"),
          previewing && previewing.before && previewing.before !== (lib && lib.selected) ? h("button", { type: "button", class: "btn small ghost", onclick: () => stopPreview(true) }, "Stop and go back") : null),
        h("p", { class: "hint", text: "Listening switches the ear profile in use (it is saved) while the test sound plays; differing rows are highlighted." }));
    }

    function renderImport() {
      importBtn.disabled = !validated || unsupported || !!busy;
      validateBtn.disabled = unsupported || !!busy;
      importBtn.textContent = busy === "import" ? "Importing…" : "Import";
      impHint.textContent = sofaSupported()
        ? "A Soundstage pack (.hrir) or a SOFA file (.sofa, SimpleFreeFieldHRIR). A SOFA file is converted the way the bundled profiles are (48 kHz, half sphere, diffuse-field equalized, 192 samples). Everything is checked before anything is copied."
        : "Soundstage pack format (SSHR, .hrir). This audio engine cannot read SOFA files; convert them first with tools/ear-profiles/build.py. The pack is checked before anything is copied.";
    }

    // ------------------------------------------------------------ events
    subs.push(api.on("hrtf.list", (d) => { if (inflight === 0) applyList(d); }));
    subs.push(api.on("hrtf.preview", (d) => { if (d && inflight === 0) { previewing = d.playing ? { id: d.id, before: previewing ? previewing.before : d.id } : null; render(); } }));
    subs.push(api.on("state", (st) => {
      if (!st) return;
      if (!lib && !unsupported && inflight === 0) { refresh(); return; }
      if (lib && st.settings && st.settings.earProfile && st.settings.earProfile !== lib.selected && inflight === 0) { lib.selected = st.settings.earProfile; renderList(); renderDetail(); }
      // The test sound stopped elsewhere: the preview is over.
      if (previewing && st.testing === false && inflight === 0) { previewing = null; renderDetail(); renderCompare(); }
      if (st.engine === "classic") render();
    }));

    render();
    refresh();

    return () => {
      alive = false;
      if (defaultsNote) defaultsNote.destroy();
      for (const u of subs) { try { if (typeof u === "function") u(); } catch (e) { /* ignore */ } }
      root.remove();
    };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "HRTF library",
    search: [
      { label: "Ear profiles (HRTF library)", keywords: ["hrtf", "hrir", "ear profile", "kemar", "sadie", "hutubs", "viking", "fabian", "ku 100", "dummy head", "recommended", "head size"], anchor: "hrtf-list" },
      { label: "Ear profile attribution and licence", keywords: ["licence", "license", "attribution", "source", "checksum", "sha-256"], anchor: "hrtf-detail" },
      { label: "Compare ear profiles", keywords: ["compare", "a/b", "listen"], anchor: "hrtf-compare" },
      { label: "Import an ear profile", keywords: ["import hrtf", "validate", "sofa", "aes69", "pack"], anchor: "hrtf-import" },
    ],
    _test: { sourceKind, sofaRows, fillFromSofa, importArgs },
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
  };
})();
