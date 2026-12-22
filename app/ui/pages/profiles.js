// Profiles: named sets of settings kept by the Rust engine (docs/configuration.md#profiles,
// docs/protocol.md "Profiles"). List, apply, create from the current settings, save the
// current settings into one, duplicate, rename, delete (asked first), import and export.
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

  function mount(el, api) {
    let alive = true;
    let list = null;          // {profiles: [{name, active}], active}
    let folder = null;        // Documents\Soundstage, from the shell
    let editing = null;       // {name, mode: "rename" | "duplicate" | "export", text: what was typed so far}
    let busy = false;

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

    el.append(notice, h("div", { class: "prof-grid" }, listCard, h("div", { class: "prof-side" }, createCard, ioCard)));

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
    api.on("profiles", (r) => { list = r; render(); });
    api.on("engineInfo", () => refresh());
    api.on("state", (s) => { if (!list && supported()) refresh(); else if (!s) render(); });
    if (!api.preview) {
      api.userFolder().then((f) => { if (alive) { folder = f; render(); } }).catch((e) => { if (alive) { folderLine.textContent = "Documents\\Soundstage could not be prepared: " + errText(e); } });
    }
    list = api.last("profiles");
    render();
    refresh();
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
    ],
    mount(el, api) { if (teardown) teardown(); teardown = mount(el, api); },
    unmount() { if (teardown) teardown(); teardown = null; },
    _test: { nameProblem, pathProblem, fileName, joinPath },
  };
})();
