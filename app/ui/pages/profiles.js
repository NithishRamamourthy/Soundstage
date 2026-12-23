// Profiles: named sets of settings kept by the Rust engine (docs/configuration.md#profiles,
// docs/protocol.md "Profiles"). List, apply, create from the current settings, save the
// current settings into one, duplicate, rename, delete (asked first), import and export.
// The "Automatic switching" card edits the rules that switch profiles while an app plays
// sound (profile.autoGet / profile.autoSet, capability "profiles.auto"; hidden without it).
//
// The app has no file dialog, so export writes to a folder the user can see (Documents\
// Soundstage, created by the shell, path editable) and import takes a pasted absolute
// path; the engine checks every path itself.
"use strict";

(() => {
  const NAME = "profiles";
  const RESERVED = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;

  function h(tag, props, ...kids) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(props || {})) {
      if (v == null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "text") el.textContent = v;
      else if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v);
      else el.setAttribute(k, v === true ? "" : String(v));
    }
    for (const c of kids.flat()) if (c != null && c !== false) el.append(c.nodeType ? c : document.createTextNode(String(c)));
    return el;
  }
  const errText = (e) => (e && e.message) || String(e);

  /** The engine's name rules (protocol.md), checked here first for a clear message. */
  function nameProblem(name) {
    const n = String(name || "");
    if (!n.trim()) return "Give the profile a name.";
    if (n.length > 64) return "Names can be at most 64 characters.";
    if (/[\\/<>:"|?*]/.test(n)) return "Names cannot contain \\ / < > : \" | ? or *.";
    if (/[\u0000-\u001f\u007f]/.test(n)) return "Names cannot contain control characters.";
    if (/^\.|\.$/.test(n)) return "Names cannot start or end with a dot.";
    if (n !== n.trim()) return "Names cannot start or end with a space.";
    if (RESERVED.test(n.split(".")[0])) return "\u201c" + n + "\u201d is a name Windows keeps for itself.";
    return null;
  }
  /** A file name for a profile's export. */
  const fileName = (name) => String(name).replace(/[\\/<>:"|?*\u0000-\u001f]/g, "_").replace(/\s+/g, " ").trim() + ".json";
  function joinPath(folder, file) {
    if (!folder) return "";
    const sep = folder.includes("\\") ? "\\" : "/";
    return folder.replace(/[\\/]+$/, "") + sep + file;
  }
  /** The engine's path rules for import/export (protocol.md), checked here first. */
  function pathProblem(p) {
    const t = String(p || "").trim();
    if (!t) return "Enter the full path of a .json file.";
    if (!/^[A-Za-z]:[\\/]/.test(t) && !t.startsWith("/")) return "Use a full path, such as C:\\Users\\you\\Documents\\Soundstage\\Music.json.";
    if (/^\\\\|^\/\//.test(t)) return "Network and device paths cannot be used.";
    if (!/\.json$/i.test(t)) return "The file name must end in .json.";
    if (/(^|[\\/])\.\.([\\/]|$)/.test(t)) return "The path cannot contain \u201c..\u201d.";
    return null;
  }

  /** An app for a rule as the engine stores it ("Game" -> "game.exe"), or null if the
   *  engine would refuse it (file name only, 1 to 128 characters). */
  function exeName(raw) {
    const t = String(raw || "").trim();
    if (!t || t.length > 128 || /[\\/:]/.test(t) || /[\u0000-\u001f\u007f]/.test(t)) return null;
    const key = t.toLowerCase().replace(/\.exe$/, "");
    return key ? key + ".exe" : null;
  }
  /** The rules with one added at the end, or {error}. At most 32, one per app. */
  function withRule(rules, app, profile) {
    const exe = exeName(app);
    if (!exe) return { error: "Type the app's file name, such as game.exe (no folders)." };
    if (!profile) return { error: "Choose a profile." };
    if (rules.some((r) => exeName(r.app) === exe)) return { error: exe + " already has a rule." };
    if (rules.length >= 32) return { error: "At most 32 rules can be kept." };
    return { rules: rules.map((r) => ({ app: r.app, profile: r.profile })).concat([{ app: exe, profile }]) };
  }
  /** The rules with rule i moved up (-1) or down (+1); priority is list order. */
  function moveRule(rules, i, d) {
    const r = rules.map((x) => ({ app: x.app, profile: x.profile }));
    const j = i + d;
    if (i < 0 || i >= r.length || j < 0 || j >= r.length) return r;
    [r[i], r[j]] = [r[j], r[i]];
    return r;
  }
  /** The tag shown beside the automatic switching state. */
  const AUTO_TAGS = { off: ["Off", ""], watching: ["Watching", ""], switched: ["Switched", "ok"], held: ["Waiting", "warn"], error: ["Problem", "bad"] };

  function mount(el, api) {
    let alive = true;
    let list = null;          // {profiles: [{name, active}], active}
    let folder = null;        // Documents\Soundstage, from the shell
    let editing = null;       // {name, mode: "rename" | "duplicate" | "export", text: what was typed so far}
    let busy = false;
    let auto = null;          // profile.autoGet reply: {config, status, apps, profiles, ...}
    let autoStatus = null;    // latest status, from the reply, the autoProfile event or state
    let autoBusy = false;
    let autoAsked = false;    // profile.autoGet was sent (asked again on engineInfo or by hand)

    // ------------------------------------------------------------ layout
    const notice = h("div", { class: "callout", hidden: true });
    const activeLine = h("div", { class: "prof-active" });
    const listBox = h("div", { class: "prof-list", role: "list" });
    const listCard = h("div", { class: "card", style: "--i:0", "data-search": "prof-list" },
      h("div", { class: "card-head" }, h("h2", { text: "Your profiles" }), activeLine), listBox);

    // Create.
    const newName = h("input", { class: "text-input", type: "text", maxlength: "64", placeholder: "Name, for example Late night", "aria-label": "New profile name", spellcheck: "false" });
    const fromSel = h("select", { "aria-label": "Start from" }, h("option", { value: "current", text: "Your current settings" }), h("option", { value: "default", text: "Soundstage's defaults" }));
    const btnCreate = h("button", { class: "btn primary", type: "button" }, "Create");
    const createErr = h("p", { class: "prof-err", role: "alert" });
    const createCard = h("div", { class: "card", style: "--i:1", "data-search": "prof-create" },
      h("div", { class: "card-head" }, h("h2", { text: "New profile" })),
      h("label", { class: "field" }, h("span", { class: "field-label", text: "Name" }), newName),
      h("label", { class: "field" }, h("span", { class: "field-label", text: "Start from" }), h("div", { class: "select-wrap" }, fromSel)),
      h("div", { class: "btn-row" }, btnCreate), createErr);

    // Import.
    const impPath = h("input", { class: "text-input", type: "text", placeholder: "C:\\Users\\you\\Documents\\Soundstage\\Music.json", "aria-label": "Path of the profile file", spellcheck: "false" });
    const impName = h("input", { class: "text-input", type: "text", maxlength: "64", placeholder: "Keep the name in the file", "aria-label": "Name for the imported profile (optional)", spellcheck: "false" });
    const btnImport = h("button", { class: "btn", type: "button" }, "Import");
    const impErr = h("p", { class: "prof-err", role: "alert" });
    const folderLine = h("p", { class: "hint" });
    const btnFolder = h("button", { class: "btn small ghost", type: "button", hidden: true }, "Open folder");
    const ioCard = h("div", { class: "card", style: "--i:2", "data-search": "prof-import" },
      h("div", { class: "card-head" }, h("h2", { text: "Import and export" }), btnFolder),
      folderLine,
      h("label", { class: "field" }, h("span", { class: "field-label", text: "Profile file to import" }), impPath),
      h("label", { class: "field" }, h("span", { class: "field-label", text: "Name (optional)" }), impName),
      h("div", { class: "btn-row" }, btnImport), impErr,
      h("p", { class: "note", text: "Paste the full path of a Soundstage profile file (.json, at most 256 KB). To find it, open the folder, then hold Shift, right-click the file and choose Copy as path." }));

    // Automatic switching.
    const autoToggle = h("input", { type: "checkbox" });
    const autoState = h("div", { class: "prof-auto-state", role: "status", "aria-live": "polite" });
    const autoRules = h("div", { class: "prof-auto-rules", role: "list", "aria-label": "Rules, the first match wins" });
    const addApp = h("input", { class: "text-input", type: "text", maxlength: "128", placeholder: "game.exe", "aria-label": "App, as its file name", spellcheck: "false" });
    const seenSel = h("select", { "aria-label": "Pick an app that has an audio session now" });
    const addProfile = h("select", { "aria-label": "Profile to use while the app plays" });
    const btnAdd = h("button", { class: "btn", type: "button" }, "Add rule");
    const btnApps = h("button", { class: "btn small ghost", type: "button", "data-tip": "Look again for apps with an audio session" }, "Refresh apps");
    const addErr = h("p", { class: "prof-err", role: "alert" });
    const revertSel = h("select", { "aria-label": "When the app stops" });
    const autoCard = h("div", { class: "card prof-auto", style: "--i:3", "data-search": "prof-auto", hidden: true },
      h("div", { class: "card-head" },
        h("div", null, h("h2", { text: "Automatic switching" }), h("p", { class: "hint", text: "Use a profile while an app plays sound, and go back when it stops." })),
        h("label", { class: "switch", "aria-label": "Automatic switching" }, autoToggle, h("span"))),
      autoState,
      autoRules,
      h("div", { class: "prof-auto-add" },
        h("label", { class: "field" }, h("span", { class: "field-label", text: "When this app plays" }), addApp),
        h("label", { class: "field" }, h("span", { class: "field-label", text: "or pick one" }), h("div", { class: "select-wrap" }, seenSel)),
        h("label", { class: "field" }, h("span", { class: "field-label", text: "use" }), h("div", { class: "select-wrap" }, addProfile)),
        h("div", { class: "btn-row" }, btnAdd, btnApps)),
      addErr,
      h("label", { class: "field prof-auto-revert" }, h("span", { class: "field-label", text: "When it stops, switch to" }), h("div", { class: "select-wrap" }, revertSel)),
      h("p", { class: "note prof-auto-note" }));

    el.append(notice, h("div", { class: "prof-grid" }, h("div", { class: "prof-main" }, listCard, autoCard), h("div", { class: "prof-side" }, createCard, ioCard)));

    // ------------------------------------------------------------ actions
    const supported = () => api.has("profiles");
    const canFiles = () => api.has("profiles.importExport");
    function refresh() {
      if (!supported()) { render(); return; }
      api.request("profile.list").then((r) => { if (alive) { list = r; render(); } }).catch((e) => { if (alive) { list = null; render(); api.toast("Profiles: " + errText(e), "error"); } });
    }
    async function run(label, cmd, args, done) {
      if (busy) return;
      busy = true;
      render();
      try {
        const r = await api.request(cmd, args);
        if (done) done(r);
      } catch (e) {
        if (e && e.code === "already_exists" && args && "overwrite" in args && !args.overwrite) {
          busy = false;
          const ok = await api.confirm({ title: "Replace the existing file?", body: errText(e) + " Replace it with this one?", ok: "Replace", icon: "warn" });
          if (ok) return await run(label, cmd, Object.assign({}, args, { overwrite: true }), done);
        } else {
          api.toast(label + ": " + errText(e), "error");
        }
      } finally {
        busy = false;
        if (alive) render();
      }
      return null;
    }
    function apply(name) {
      run("Apply", "profile.apply", { name }, (r) => {
        const changed = r && Array.isArray(r.changed) ? r.changed.length : 0;
        api.toast("\u201c" + name + "\u201d applied: " + (changed ? changed + " setting" + (changed === 1 ? "" : "s") + " changed" : "nothing needed changing") + (r && r.restarted ? ", audio restarted" : "") + ".", "ok");
        for (const note of (r && r.notes) || []) api.toast(note, "warn");
        refresh();
      });
    }
    async function saveInto(name) {
      const ok = await api.confirm({ title: "Save into \u201c" + name + "\u201d?", body: "Its settings are replaced by your current ones. This cannot be undone.", ok: "Save", icon: "warn" });
      if (ok) run("Save", "profile.saveCurrent", { name }, () => { api.toast("Your current settings are saved in \u201c" + name + "\u201d.", "ok"); refresh(); });
    }
    async function remove(name) {
      const ok = await api.confirm({ title: "Delete \u201c" + name + "\u201d?", body: "The profile is removed for good. Your current settings stay as they are.", ok: "Delete", icon: "trash" });
      if (ok) run("Delete", "profile.delete", { name }, () => { api.toast("\u201c" + name + "\u201d deleted.", "ok"); if (editing && editing.name === name) editing = null; refresh(); });
    }
    function startEdit(name, mode) { editing = { name, mode, fresh: true }; render(); }

    btnCreate.onclick = () => {
      const name = newName.value;
      const problem = nameProblem(name);
      createErr.textContent = problem || "";
      newName.setAttribute("aria-invalid", String(!!problem));
      if (problem) { newName.focus(); return; }
      run("Create", "profile.create", { name, from: fromSel.value }, () => { newName.value = ""; api.toast("\u201c" + name + "\u201d created.", "ok"); refresh(); });
    };
    newName.addEventListener("keydown", (e) => { if (e.key === "Enter") btnCreate.click(); });
    newName.addEventListener("input", () => { createErr.textContent = ""; newName.removeAttribute("aria-invalid"); });
    btnImport.onclick = () => {
      const path = api.cleanPath(impPath.value);
      const name = impName.value;
      const problem = pathProblem(path) || (name ? nameProblem(name) : null);
      impErr.textContent = problem || "";
      if (problem) return;
      const args = { path, overwrite: false };
      if (name) args.name = name;
      run("Import", "profile.import", args, (r) => { impPath.value = ""; impName.value = ""; api.toast("Imported as \u201c" + ((r && r.name) || name) + "\u201d.", "ok"); refresh(); });
    };
    impPath.addEventListener("input", () => { impErr.textContent = ""; });
    btnFolder.onclick = () => api.openUserFolder().catch((e) => api.toast("Could not open the folder: " + errText(e), "error"));

    // ------------------------------------------------------------ automatic switching
    const autoSupported = () => supported() && api.has("profiles.auto");
    function autoRefresh() {
      if (!autoSupported()) { render(); return; }
      autoAsked = true;
      api.request("profile.autoGet").then((r) => { if (alive) { auto = r; autoStatus = r && r.status; render(); } })
        .catch((e) => { if (alive) { api.toast("Automatic switching: " + errText(e), "error"); render(); } });
    }
    async function autoSave(patch, done) {
      if (autoBusy) return;
      autoBusy = true;
      render();
      try {
        const r = await api.request("profile.autoSet", patch);
        auto = r;
        autoStatus = r && r.status;
        if (done) done(r);
      } catch (e) {
        api.toast("Automatic switching: " + errText(e), "error");
      } finally {
        autoBusy = false;
        if (alive) render();
      }
    }
    const rulesNow = () => (auto && auto.config && Array.isArray(auto.config.rules) ? auto.config.rules : []);
    autoToggle.addEventListener("change", () => autoSave({ enabled: autoToggle.checked }));
    seenSel.addEventListener("change", () => { if (seenSel.value) { addApp.value = seenSel.value; addErr.textContent = ""; } });
    addApp.addEventListener("input", () => { addErr.textContent = ""; addApp.removeAttribute("aria-invalid"); });
    addApp.addEventListener("keydown", (e) => { if (e.key === "Enter") btnAdd.click(); });
    btnAdd.onclick = () => {
      const r = withRule(rulesNow(), addApp.value, addProfile.value);
      addErr.textContent = r.error || "";
      addApp.setAttribute("aria-invalid", String(!!r.error));
      if (r.error) { addApp.focus(); return; }
      autoSave({ rules: r.rules }, () => { addApp.value = ""; seenSel.value = ""; });
    };
    btnApps.onclick = () => autoRefresh();
    revertSel.addEventListener("change", () => autoSave({ revertTo: revertSel.value || null }));

    // ------------------------------------------------------------ render
    function render() {
      const s = api.state();
      const ok = supported();
      notice.hidden = ok || !s;
      notice.textContent = s && s.engine === "classic"
        ? "Profiles are kept by the new engine. Switch to it in Settings > Audio engine to use them."
        : "This engine does not support profiles.";
      for (const c of [createCard, ioCard]) c.classList.toggle("prof-off", !ok);
      for (const x of [newName, fromSel, btnCreate]) x.disabled = !ok || busy;
      const files = ok && canFiles();
      for (const x of [impPath, impName, btnImport]) x.disabled = !files || busy;
      btnFolder.hidden = !folder;
      folderLine.textContent = !files ? "Import and export are not available with this engine."
        : folder ? "Exports go to " + folder + " unless you choose another path."
          : api.preview ? "Files cannot be read or written in the browser preview." : "Finding your Documents folder…";

      renderAuto();
      activeLine.innerHTML = "";
      if (list) activeLine.append(list.active ? h("span", { class: "tag ok", text: "Active: " + list.active }) : h("span", { class: "note", text: "No profile applied" }));

      const field = listBox.querySelector(".prof-edit input");
      const inEditor = !!(field && field.closest(".prof-edit").contains(document.activeElement));
      const caret = field ? [field.selectionStart, field.selectionEnd] : null;
      listBox.innerHTML = "";
      if (!ok) { listBox.append(h("p", { class: "waiting", text: s ? "Not available." : "Waiting for the engine." })); return; }
      if (!list) { listBox.append(h("p", { class: "waiting", text: "Loading…" })); return; }
      const profiles = Array.isArray(list.profiles) ? list.profiles : [];
      if (!profiles.length) { listBox.append(h("p", { class: "waiting", text: "No profiles yet. Create one from your current settings." })); return; }
      for (const p of profiles) listBox.append(row(p, files));
      // The list is rebuilt on every engine event: keep the caret in an editor in use.
      const again = listBox.querySelector(".prof-edit input");
      if (again && editing.fresh) { editing.fresh = false; again.focus(); if (editing.mode !== "export") again.select(); }
      else if (again && inEditor) { again.focus(); again.setSelectionRange(caret[0], caret[1]); }
    }

    function options(sel, items, value) {
      sel.innerHTML = "";
      for (const [v, label] of items) sel.append(h("option", { value: v, text: label }));
      sel.value = items.some(([v]) => v === value) ? value : (items.length ? items[0][0] : "");
    }

    function renderAuto() {
      const show = autoSupported();
      autoCard.hidden = !show;
      if (!show) return;
      const cfg = (auto && auto.config) || null;
      const names = (list && Array.isArray(list.profiles) ? list.profiles.map((p) => p.name) : (auto && auto.profiles) || []);
      const apps = (auto && Array.isArray(auto.apps)) ? auto.apps : [];
      const off = !cfg || autoBusy;
      autoToggle.checked = !!(cfg && cfg.enabled);
      for (const x of [autoToggle, addApp, seenSel, addProfile, btnAdd, btnApps, revertSel]) x.disabled = off;

      // State line.
      autoState.innerHTML = "";
      const st = autoStatus || (cfg ? null : { state: "off", message: "Loading\u2026" });
      if (st) {
        const [label, kind] = AUTO_TAGS[st.state] || [st.state, ""];
        autoState.append(h("span", { class: "tag" + (kind ? " " + kind : ""), text: label }), h("span", { class: "prof-auto-msg", text: st.message || "" }));
      }

      // Rules, in priority order.
      autoRules.innerHTML = "";
      const rules = cfg && Array.isArray(cfg.rules) ? cfg.rules : [];
      if (!rules.length) autoRules.append(h("p", { class: "waiting", text: cfg ? "No rules yet. Add one below." : "Loading\u2026" }));
      rules.forEach((r, i) => {
        const playing = apps.some((a) => a.active && exeName(a.exe) === exeName(r.app));
        const sel = h("select", { "aria-label": "Profile for " + r.app, disabled: off || null });
        options(sel, names.concat(names.some((n) => n.toLowerCase() === String(r.profile).toLowerCase()) ? [] : [r.profile]).map((n) => [n, n]), r.profile);
        sel.addEventListener("change", () => autoSave({ rules: rulesNow().map((x, j) => ({ app: x.app, profile: j === i ? sel.value : x.profile })) }));
        const btn = (label, aria, fn, dis) => h("button", { class: "btn small ghost", type: "button", "aria-label": aria, disabled: off || dis || null, onclick: fn }, label);
        autoRules.append(h("div", { class: "prof-auto-rule", role: "listitem" },
          h("span", { class: "prof-auto-n", text: String(i + 1), "aria-hidden": "true" }),
          h("span", { class: "prof-auto-app" }, h("span", { text: r.app }), playing ? h("span", { class: "tag ok", text: "Playing" }) : null),
          h("span", { class: "prof-auto-arrow", text: "\u2192", "aria-hidden": "true" }),
          h("div", { class: "select-wrap" }, sel),
          r.missing ? h("span", { class: "tag warn", text: "Profile missing" }) : null,
          h("div", { class: "btn-row prof-actions" },
            btn("\u2191", "Move the rule for " + r.app + " up", () => autoSave({ rules: moveRule(rulesNow(), i, -1) }), i === 0),
            btn("\u2193", "Move the rule for " + r.app + " down", () => autoSave({ rules: moveRule(rulesNow(), i, 1) }), i === rules.length - 1),
            btn("Remove", "Remove the rule for " + r.app, () => autoSave({ rules: rulesNow().filter((_, j) => j !== i) })))));
      });

      // Adding: apps with an audio session now, and the profiles.
      const keepApp = seenSel.value;
      options(seenSel, [["", apps.length ? "Apps with sound now\u2026" : "No apps with sound found"]].concat(apps.map((a) => [a.exe, a.exe + (a.name ? " (" + a.name + ")" : "") + (a.active ? " \u00b7 playing" : "")])), keepApp);
      options(addProfile, names.map((n) => [n, n]), addProfile.value);
      options(revertSel, [["", "The profile and settings from before"]].concat(names.map((n) => [n, n])), (cfg && cfg.revertTo) || "");

      const secs = (ms, d) => Math.round((ms || d) / 1000);
      autoCard.querySelector(".prof-auto-note").textContent = "An app counts as playing while Windows reports its audio session as active. "
        + "Soundstage switches after about " + secs(auto && auto.activateAfterMs, 3000) + " s of sound and goes back " + secs(auto && auto.releaseAfterMs, 10000) + " s after it stops. "
        + "The first matching rule wins. If you choose a profile yourself, it stays until the app stops and starts again.";
    }

    function row(p, files) {
      const r = h("div", { class: "prof-row" + (p.active ? " active" : ""), role: "listitem" });
      const name = h("div", { class: "prof-name" }, h("span", { text: p.name }), p.active ? h("span", { class: "tag ok", text: "Active" }) : null);
      if (editing && editing.name === p.name) {
        r.append(name, editor(p, files));
        return r;
      }
      const btn = (label, fn, cls, tip) => h("button", { class: "btn small " + (cls || "ghost"), type: "button", disabled: busy || null, onclick: fn, "data-tip": tip || null, "aria-label": label + " " + p.name }, label);
      r.append(name, h("div", { class: "btn-row prof-actions" },
        btn("Apply", () => apply(p.name), p.active ? "ghost" : "", "Put this profile's settings into effect"),
        btn("Save current", () => saveInto(p.name), "ghost", "Replace this profile with your current settings"),
        btn("Duplicate", () => startEdit(p.name, "duplicate")),
        btn("Rename", () => startEdit(p.name, "rename")),
        files ? btn("Export", () => startEdit(p.name, "export")) : null,
        btn("Delete", () => remove(p.name), "ghost prof-delete")));
      return r;
    }

    function editor(p, files) {
      const mode = editing.mode;
      const isExport = mode === "export";
      const input = h("input", { class: "text-input", type: "text", spellcheck: "false", maxlength: isExport ? null : "64",
        "aria-label": isExport ? "Export path" : mode === "rename" ? "New name for " + p.name : "Name for the copy of " + p.name });
      input.value = editing.text != null ? editing.text : isExport ? joinPath(folder, fileName(p.name)) : mode === "rename" ? p.name : p.name + " copy";
      const err = h("p", { class: "prof-err", role: "alert" });
      input.addEventListener("input", () => { if (editing) editing.text = input.value; });
      const cancel = () => { editing = null; render(); };
      const save = () => {
        const v = isExport ? api.cleanPath(input.value) : input.value;
        const problem = isExport ? pathProblem(v) : nameProblem(v);
        err.textContent = problem || "";
        input.setAttribute("aria-invalid", String(!!problem));
        if (problem) { input.focus(); return; }
        if (mode === "rename") run("Rename", "profile.rename", { name: p.name, newName: v }, () => { editing = null; api.toast("Renamed to \u201c" + v + "\u201d.", "ok"); refresh(); });
        else if (mode === "duplicate") run("Duplicate", "profile.duplicate", { name: p.name, newName: v }, () => { editing = null; api.toast("\u201c" + v + "\u201d created.", "ok"); refresh(); });
        else run("Export", "profile.export", { name: p.name, path: v, overwrite: false }, (r) => { editing = null; api.toast("Exported to " + ((r && r.path) || v), "ok"); render(); });
      };
      input.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); else if (e.key === "Escape") { e.stopPropagation(); cancel(); } });
      const label = { rename: "Rename", duplicate: "Duplicate as", export: "Export to" }[mode];
      return h("div", { class: "prof-edit" },
        h("label", { class: "field" }, h("span", { class: "field-label", text: label }), input),
        h("div", { class: "btn-row" },
          h("button", { class: "btn small primary", type: "button", onclick: save, disabled: busy || null }, mode === "export" ? "Export" : mode === "rename" ? "Rename" : "Duplicate"),
          h("button", { class: "btn small ghost", type: "button", onclick: cancel }, "Cancel")),
        err,
        isExport && !folder ? h("p", { class: "note", text: "Enter the full path of the .json file to write; its folder must exist." }) : null);
    }

    // ------------------------------------------------------------ wiring
    api.on("profiles", (r) => { list = r; render(); if (auto) autoRefresh(); });
    api.on("engineInfo", () => { refresh(); autoRefresh(); });
    api.on("autoProfile", (st) => { autoStatus = st; render(); });
    api.on("state", (s) => {
      if (s && s.autoProfile && JSON.stringify(s.autoProfile) !== JSON.stringify(autoStatus)) { autoStatus = s.autoProfile; render(); }
      if (!list && supported()) refresh(); else if (!s) render();
      if (!autoAsked && autoSupported()) autoRefresh();
    });
    if (!api.preview) {
      api.userFolder().then((f) => { if (alive) { folder = f; render(); } }).catch((e) => { if (alive) { folderLine.textContent = "Documents\\Soundstage could not be prepared: " + errText(e); } });
    }
    list = api.last("profiles");
    render();
    refresh();
    autoRefresh();
    return () => { alive = false; };
  }

  let teardown = null;
  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages[NAME] = {
    title: "Profiles",
    subtitle: "Named sets of settings you can switch between.",
    search: [
      { label: "Apply a profile", keywords: ["profile", "preset", "gaming", "music", "movies", "switch"], anchor: "prof-list" },
      { label: "New profile", keywords: ["create", "save current", "new"], anchor: "prof-create" },
      { label: "Import or export a profile", keywords: ["import", "export", "file", "backup", "share"], anchor: "prof-import" },
      { label: "Automatic profile switching", keywords: ["automatic", "auto", "rule", "app", "game", "switch", "when playing"], anchor: "prof-auto" },
    ],
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
    _test: { nameProblem, pathProblem, fileName, joinPath, exeName, withRule, moveRule },
  };
})();
