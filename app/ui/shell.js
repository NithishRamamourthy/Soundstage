// The app shell: sections and navigation, the feature page modules (app/ui/pages), search,
// the connection indicator, toasts and confirmations, the first-run setup guide and the
// shortcut editor. app.js renders the three built-in pages (Spatial audio, Headphones,
// Settings); everything else is a page module that registers itself:
//
//   window.SoundstagePages["<name>"] = { title, subtitle?, search?: [{label, keywords, anchor?}],
//                                        mount(el, api) { ... }, unmount() { ... } };
//
// Page modules are loaded from pages/<name>.js (+ pages/<name>.css) for the reserved names
// below; a missing file simply leaves its section out of the sidebar. A page is mounted
// when it is opened and unmounted when the user leaves it. See docs/user-interface.md.
"use strict";

window.Shell = (() => {
  const B = window.Bridge;
  const $ = (id) => document.getElementById(id);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const reduceMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  /** Page modules the shell looks for, in sidebar order. */
  const MODULES = ["dashboard", "speakers", "tracking", "eq", "mixer", "room", "devices", "hrtf", "calibration", "diagnostics", "profiles"];
  const BUILTIN = ["spatial", "headphones", "settings"];

  // Small preferences kept on this PC. If storage is unavailable they last until the window closes.
  const memory = new Map();
  const store = {
    get(key, fallback = null) {
      try { const v = localStorage.getItem("soundstage." + key); if (v !== null) return v; } catch (e) { /* use memory */ }
      return memory.has(key) ? memory.get(key) : fallback;
    },
    set(key, value) {
      if (value === null) memory.delete(key); else memory.set(key, String(value));
      try { if (value === null) localStorage.removeItem("soundstage." + key); else localStorage.setItem("soundstage." + key, String(value)); } catch (e) { /* memory only */ }
    },
  };

  function debounce(fn, ms) {
    let timer = 0;
    return (...args) => { clearTimeout(timer); timer = setTimeout(() => fn(...args), ms); };
  }

  /** Builds an element: h("div", {class: "x", text: "y", onclick: fn}, child, ...). */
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

  // ------------------------------------------------------------- latest engine data
  // What pages read through api.state() / api.last(type) when they open.
  const latest = {};
  for (const type of ["state", "headphones", "engineInfo", "health", "diagnostics", "tracking", "profiles", "hotkeys"]) {
    B.on(type, (d) => { latest[type] = d; });
  }
  const capabilities = () => (latest.engineInfo && Array.isArray(latest.engineInfo.capabilities) ? latest.engineInfo.capabilities.slice() : []);

  // ---------------------------------------------------------------------- toasts
  /**
   * Shows a short message. kind: "" | "ok" | "warn" | "error". Errors stay longer and can be closed.
   * opts (optional): { key, actions: [{ label, onclick, primary }], sticky }. A toast with a key
   * replaces the one showing with the same key and can be taken down with dismissToast(key);
   * an action button closes the toast and runs its onclick; a sticky toast stays until closed.
   */
  function toast(message, kind = "", opts) {
    message = String(message == null ? "" : message);
    if (!message) return;
    const o = opts || {};
    const box = $("toasts");
    if (o.key) dismissToast(o.key);
    const same = !o.key && $$(".toast", box).find((t) => t.dataset.msg === message && !t.dataset.key && !t.classList.contains("out"));
    if (same) { same.classList.remove("bump"); void same.offsetWidth; same.classList.add("bump"); clearTimeout(+same.dataset.timer); same.dataset.timer = String(setTimeout(() => dismiss(same), life(kind))); return; }
    const el = h("div", { class: "toast " + kind, role: kind === "error" ? "alert" : "status" }, h("span", { class: "toast-text", text: message }));
    el.dataset.msg = message;
    if (o.key) el.dataset.key = o.key;
    const actions = Array.isArray(o.actions) ? o.actions.filter((x) => x && x.label) : [];
    if (actions.length) {
      el.classList.add("has-actions");
      el.append(h("div", { class: "toast-actions" }, actions.map((x) =>
        h("button", { class: "btn small" + (x.primary ? "" : " ghost"), type: "button", onclick: () => { dismiss(el); if (typeof x.onclick === "function") x.onclick(); } }, x.label))));
    }
    const close = h("button", { class: "toast-close", "aria-label": "Close", onclick: () => dismiss(el) }, "×");
    el.append(close);
    box.appendChild(el);
    while (box.children.length > 4) box.firstElementChild.remove();
    if (!o.sticky) el.dataset.timer = String(setTimeout(() => dismiss(el), life(kind)));
  }
  /** Takes down the toast shown with this key, if any. */
  function dismissToast(key) {
    for (const t of $$(".toast", $("toasts"))) if (t.dataset.key === key) { clearTimeout(+t.dataset.timer); dismiss(t); }
  }
  const life = (kind) => (kind === "error" ? 8000 : kind === "warn" ? 6000 : 4200);
  function dismiss(el) {
    if (!el.isConnected || el.classList.contains("out")) return;
    el.classList.add("out");
    setTimeout(() => el.remove(), 320);
  }

  // ------------------------------------------------------------------- confirm
  const ICONS = {
    power: '<path d="M12 3.5v8"/><path d="M6.6 6.8a7.5 7.5 0 1 0 10.8 0"/>',
    trash: '<path d="M4 7h16M9 7V5h6v2M7 7l1 12h8l1-12"/>',
    reset: '<path d="M4 12a8 8 0 1 0 2.4-5.7"/><path d="M4 4v4.5h4.5"/>',
    warn: '<path d="M12 3l10 18H2z"/><path d="M12 10v4.5M12 17.6v.4"/>',
    download: '<path d="M12 4v11"/><path d="M7.5 10.5L12 15l4.5-4.5"/><path d="M5 19.5h14"/>',
  };
  let confirmOpen = null;
  /**
   * Asks before something that cannot be undone. Resolves true for OK, false otherwise.
   * {title, body, ok = "OK", cancel = "Cancel", danger = true, icon = "warn" | "power" | "trash" | "reset" | "download"}
   */
  function confirm(opts) {
    const o = Object.assign({ title: "Are you sure?", body: "", ok: "OK", cancel: "Cancel", danger: true, icon: "warn" }, opts || {});
    if (confirmOpen) confirmOpen(false);
    return new Promise((resolve) => {
      const m = $("confirm");
      const back = document.activeElement;
      $("confirmTitle").textContent = o.title;
      $("confirmBody").textContent = o.body;
      $("confirmIcon").querySelector("svg").innerHTML = ICONS[o.icon] || ICONS.warn;
      $("confirmIcon").classList.toggle("calm", !o.danger);
      const okBtn = $("confirmOk"), cancelBtn = $("confirmCancel");
      okBtn.textContent = o.ok;
      okBtn.className = "btn " + (o.danger ? "danger" : "primary");
      cancelBtn.textContent = o.cancel;
      m.hidden = false;
      cancelBtn.focus();
      const done = (ok) => {
        confirmOpen = null;
        m.hidden = true;
        document.removeEventListener("keydown", onKey, true);
        if (back && back.focus) back.focus({ preventScroll: true });
        resolve(ok);
      };
      const onKey = (e) => {
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); done(false); }
        else if (e.key === "Tab") { // keep the focus inside the dialog
          e.preventDefault();
          (document.activeElement === okBtn ? cancelBtn : okBtn).focus();
        }
      };
      document.addEventListener("keydown", onKey, true);
      cancelBtn.onclick = () => done(false);
      okBtn.onclick = () => done(true);
      m.onclick = (e) => { if (e.target === m) done(false); };
      confirmOpen = done;
    });
  }

  // ------------------------------------------------------------------ tooltips
  // Elements with data-tip get a small tooltip on hover and keyboard focus. Sidebar items
  // only show theirs when the sidebar is collapsed to icons (their label is visible otherwise).
  const tip = $("tooltip");
  let tipTimer = 0, tipFor = null;
  function showTip(el) {
    const text = el.dataset.tip;
    if (!text) return;
    if (el.classList.contains("nav-item") && !$("sidebar").classList.contains("collapsed")) return;
    tipFor = el;
    tip.textContent = text;
    tip.hidden = false;
    const r = el.getBoundingClientRect(), t = tip.getBoundingClientRect();
    let x, y;
    if (el.closest(".sidebar")) { x = r.right + 10; y = r.top + r.height / 2 - t.height / 2; }
    else { x = r.left + r.width / 2 - t.width / 2; y = r.bottom + 8; if (y + t.height > innerHeight - 6) y = r.top - t.height - 8; }
    tip.style.left = Math.max(6, Math.min(innerWidth - t.width - 6, x)) + "px";
    tip.style.top = Math.max(6, y) + "px";
  }
  function hideTip() { clearTimeout(tipTimer); tipFor = null; tip.hidden = true; }
  document.addEventListener("mouseover", (e) => {
    const el = e.target.closest && e.target.closest("[data-tip]");
    if (el === tipFor) return;
    hideTip();
    if (el) tipTimer = setTimeout(() => showTip(el), 380);
  });
  document.addEventListener("focusin", (e) => {
    const el = e.target.closest && e.target.closest("[data-tip]");
    hideTip();
    if (el && el.matches(":focus-visible")) showTip(el);
  });
  document.addEventListener("focusout", hideTip);
  document.addEventListener("scroll", hideTip, true);
  document.addEventListener("pointerdown", hideTip);

  // --------------------------------------------------------------------- pages
  const pages = {};          // name -> entry
  let current = null;
  let capturing = null;      // the shortcut being edited in Settings, if any
  const showHooks = {};      // built-in page name -> [fn]

  for (const name of BUILTIN) {
    pages[name] = { name, builtin: true, section: $("page-" + name), nav: navButton(name), title: navLabel(name) };
  }
  function navButton(name) { return document.querySelector(`.nav-item[data-page="${name}"]`); }
  function navLabel(name) { const b = navButton(name); return b ? b.querySelector(".nav-label").textContent : name; }
  const visibleNav = () => $$(".nav-item").filter((b) => !b.hidden);

  /** Runs fn each time a built-in page is shown. */
  function onShow(name, fn) { (showHooks[name] = showHooks[name] || []).push(fn); }

  function makeApi(entry) {
    return {
      send: (message) => B.send(message),
      request: (cmd, args, timeoutMs) => B.request(cmd, args, timeoutMs),
      on: (type, fn) => {
        const off = B.on(type, fn);
        let live = true;
        const stop = () => { if (!live) return; live = false; off(); const i = entry.subs.indexOf(stop); if (i >= 0) entry.subs.splice(i, 1); };
        entry.subs.push(stop);
        return stop;
      },
      state: () => latest.state || null,
      last: (type) => (type in latest ? latest[type] : null),
      capabilities,
      has: (cap) => capabilities().includes(cap),
      toast,
      dismissToast,
      confirm,
      navigate,
      preview: !!B.preview,
      userFolder: () => B.userFolder(),
      /** A pasted path without the quotes File Explorer's "Copy as path" puts around it. */
      cleanPath: (p) => String(p || "").trim().replace(/^"(.*)"$/, "$1").trim(),
      openUserFolder: () => B.openUserFolder(),
      saveReport: (text) => B.saveReport(text),
      t: { debounce },
    };
  }

  function mountModule(entry) {
    const body = h("div", { class: "page-body pg-" + entry.name });
    entry.section.appendChild(body);
    entry.body = body;
    entry.subs = [];
    try {
      entry.module.mount(body, makeApi(entry));
    } catch (e) {
      console.error(e);
      body.innerHTML = "";
      body.append(h("div", { class: "card page-failed" },
        h("h2", { text: "This page could not open" }),
        h("p", { class: "hint", text: String((e && e.message) || e) })));
      toast(entry.title + " could not open: " + ((e && e.message) || e), "error");
    }
  }
  function unmountModule(entry) {
    if (!entry.body) return;
    try { entry.module.unmount(); } catch (e) { console.error(e); }
    // Listeners the page forgot to remove are removed for it.
    for (const stop of entry.subs.slice()) stop();
    const body = entry.body;
    entry.body = null;
    // Let the page fade out before its contents go.
    setTimeout(() => { if (body.isConnected && entry.body !== body) body.remove(); }, reduceMotion() ? 0 : 360);
  }

  /** Opens a section by name. Returns false if there is no such (visible) section. */
  function navigate(name) {
    const entry = pages[name];
    if (!entry || !entry.nav) return false;
    if (entry.nav.hidden) { toast(entry.title + " is turned off. Turn it on in Settings, under Sections."); return false; }
    if (current === name) return true;
    const prev = current && pages[current];
    if (prev && !prev.builtin) unmountModule(prev);
    current = name;
    for (const b of $$(".nav-item")) {
      const on = b.dataset.page === name;
      b.classList.toggle("active", on);
      if (on) b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current");
      b.tabIndex = on ? 0 : -1;
    }
    for (const p of Object.values(pages)) p.section.classList.toggle("active", p.name === name);
    entry.section.scrollTop = 0;
    moveIndicator();
    if (!entry.builtin) mountModule(entry);
    for (const fn of showHooks[name] || []) { try { fn(); } catch (e) { console.error(e); } }
    document.title = entry.title === "Spatial audio" ? "Soundstage" : entry.title + " · Soundstage";
    return true;
  }

  // ----------------------------------------------------------- loading modules
  function loadScript(src) {
    return new Promise((resolve) => {
      const s = document.createElement("script");
      s.src = src;
      s.async = false;
      s.onload = () => resolve(true);
      s.onerror = () => { s.remove(); resolve(false); };
      document.body.appendChild(s);
    });
  }
  function loadCss(href) {
    return new Promise((resolve) => {
      const l = document.createElement("link");
      l.rel = "stylesheet";
      l.href = href;
      l.onload = () => resolve(true);
      l.onerror = () => { l.remove(); resolve(false); };
      document.head.appendChild(l);
    });
  }

  async function loadModules() {
    window.SoundstagePages = window.SoundstagePages || {};
    // Preview data for the page modules: only in the browser preview, never in the app.
    if (B.preview) await loadScript("pages/preview-data.js");
    await Promise.all(MODULES.map((name) => loadScript("pages/" + name + ".js")));
    const found = [];
    for (const name of MODULES) {
      const mod = window.SoundstagePages[name];
      if (!mod || typeof mod.mount !== "function") continue;
      if (typeof mod.unmount !== "function") mod.unmount = () => {};
      found.push(name);
    }
    await Promise.all(found.map((name) => loadCss("pages/" + name + ".css")));
    for (const name of found) addModule(name, window.SoundstagePages[name]);
    for (const name of Object.keys(window.SoundstagePages)) {
      if (!MODULES.includes(name)) console.warn("Soundstage: page \"" + name + "\" is not a known section and is not shown.");
    }
    showSections();
  }

  // Sections the user can turn off in Settings. Only the tab goes: the engine is not told.
  const hiddenSections = new Set((store.get("hiddenSections") || "").split(",").filter(Boolean));
  function showSections() {
    for (const box of $$("[data-section]")) {
      const entry = pages[box.dataset.section];
      box.checked = !hiddenSections.has(box.dataset.section);
      box.closest(".row").hidden = !entry;
      if (entry) entry.nav.hidden = !box.checked;
    }
    for (const g of $$(".nav-group")) g.hidden = !$$(".nav-item", g).some((b) => !b.hidden);
    buildQuickLinks();
    searchIndex = null;
    moveIndicator();
  }
  for (const box of $$("[data-section]")) {
    box.addEventListener("change", () => {
      if (box.checked) hiddenSections.delete(box.dataset.section); else hiddenSections.add(box.dataset.section);
      store.set("hiddenSections", hiddenSections.size ? [...hiddenSections].join(",") : null);
      showSections();
    });
  }

  function addModule(name, mod) {
    const nav = navButton(name);
    if (!nav) return;
    const title = typeof mod.title === "string" && mod.title ? mod.title : navLabel(name);
    const head = h("div", { class: "page-head" },
      h("div", null, h("h1", { text: title }), mod.subtitle ? h("p", { class: "sub", text: String(mod.subtitle) }) : null));
    if (B.preview) head.append(h("span", { class: "pill-soft preview-pill", "data-tip": "Browser preview: made-up values, not your engine" }, "Preview"));
    const section = h("section", { class: "page module-page", "aria-label": title }, head);
    section.id = "page-" + name;
    $("content").appendChild(section);
    nav.hidden = false;
    pages[name] = { name, builtin: false, section, nav, title, module: mod, body: null, subs: [] };
  }

  // The Spatial audio page links to the sections that refine it.
  function buildQuickLinks() {
    const box = $("spatialLinks");
    box.innerHTML = "";
    for (const name of ["speakers", "tracking", "eq", "room", "hrtf", "calibration"]) {
      if (!pages[name] || pages[name].builtin || pages[name].nav.hidden) continue;
      const b = navButton(name);
      const link = h("button", { class: "quick-link", type: "button", onclick: () => navigate(name) });
      link.append(b.querySelector("svg").cloneNode(true), h("span", { text: b.dataset.tip || navLabel(name) }));
      box.append(link);
    }
    box.hidden = !box.children.length;
  }

  // ------------------------------------------------------------------- sidebar
  const sidebar = $("sidebar");
  const navScroll = $("navScroll");
  function moveIndicator() {
    const ind = $("navIndicator");
    const a = current && navButton(current);
    if (!a || a.hidden) { ind.style.opacity = "0"; return; }
    ind.style.opacity = "1";
    ind.style.height = a.offsetHeight + "px";
    ind.style.transform = `translateY(${a.offsetTop}px)`;
  }
  new ResizeObserver(() => moveIndicator()).observe(navScroll);

  navScroll.addEventListener("click", (e) => {
    const b = e.target.closest(".nav-item");
    if (b) navigate(b.dataset.page);
  });
  navScroll.addEventListener("keydown", (e) => {
    const items = visibleNav();
    const i = items.indexOf(document.activeElement);
    if (i < 0) return;
    let j = null;
    if (e.key === "ArrowDown") j = (i + 1) % items.length;
    else if (e.key === "ArrowUp") j = (i - 1 + items.length) % items.length;
    else if (e.key === "Home") j = 0;
    else if (e.key === "End") j = items.length - 1;
    if (j === null) return;
    e.preventDefault();
    items[j].focus();
    items[j].scrollIntoView({ block: "nearest" });
  });

  // Collapsed to icons on narrow windows, unless the user chose otherwise.
  const narrow = window.matchMedia("(max-width: 1040px)");
  function applyCollapse() {
    const pref = store.get("sidebar");
    const collapsed = pref ? pref === "collapsed" : narrow.matches;
    sidebar.classList.toggle("collapsed", collapsed);
    document.body.classList.toggle("nav-collapsed", collapsed);
    const btn = $("navCollapse");
    btn.setAttribute("aria-expanded", String(!collapsed));
    btn.setAttribute("aria-label", collapsed ? "Show the full sidebar" : "Show only icons");
    btn.dataset.tip = collapsed ? "Show the full sidebar" : "Show only icons";
    requestAnimationFrame(moveIndicator);
  }
  narrow.addEventListener("change", applyCollapse);
  $("navCollapse").onclick = () => {
    const collapsed = sidebar.classList.contains("collapsed");
    // Choosing the size the window would pick anyway goes back to automatic.
    const want = collapsed ? "expanded" : "collapsed";
    store.set("sidebar", (want === "collapsed") === narrow.matches ? null : want);
    applyCollapse();
  };
  applyCollapse();

  // Window-wide keys: Ctrl+1..9 open the first nine sections, Ctrl+K (or Ctrl+F) searches.
  document.addEventListener("keydown", (e) => {
    if (capturing) return;
    if (!e.ctrlKey || e.altKey || e.metaKey) return;
    if (!$("confirm").hidden || !$("wizard").hidden) return;
    if (/^Digit[1-9]$/.test(e.code) && !e.shiftKey) {
      const target = visibleNav()[+e.code.slice(5) - 1];
      if (target) { e.preventDefault(); navigate(target.dataset.page); target.focus({ preventScroll: true }); }
    } else if ((e.key === "k" || e.key === "K" || e.key === "f" || e.key === "F") && !e.shiftKey) {
      e.preventDefault();
      $("searchInput").focus();
      $("searchInput").select();
    }
  });

  // ------------------------------------------------------- connection indicator
  // The engine runs as its own process: show when it is starting, restarting or stopped.
  let conn = "connecting";
  function setConn(kind, message) {
    conn = kind;
    const pill = $("connPill");
    pill.hidden = kind === "ok";
    pill.dataset.kind = kind;
    $("connText").textContent = message || "";
    document.body.classList.toggle("engine-down", kind === "stopped");
    if (kind !== "ok") {
      const chip = $("statusChip");
      chip.dataset.kind = kind === "stopped" ? "error" : "warn";
      $("statusText").textContent = kind === "stopped" ? "Engine stopped" : kind === "restarting" ? "Engine restarting…" : "Connecting…";
    }
  }
  B.on("state", () => { if (conn !== "ok") setConn("ok"); });
  function onDown(e) {
    const final = e && e.final;
    setConn(final ? "stopped" : "restarting", final ? "The audio engine stopped" : "Restarting the audio engine…");
  }
  B.on("down", onDown);
  setConn("connecting", "Connecting to the audio engine…");

  // ---------------------------------------------------------------------- search
  let searchIndex = null;
  let results = [], selected = -1;
  const input = $("searchInput"), list = $("searchResults");

  function textOf(el) { return el ? el.textContent.replace(/\s+/g, " ").trim() : ""; }
  function buildIndex() {
    const idx = [];
    for (const b of visibleNav()) {
      idx.push({ label: b.dataset.tip || navLabel(b.dataset.page), page: b.dataset.page, kind: "Section", keywords: navLabel(b.dataset.page) });
    }
    for (const name of BUILTIN) {
      const p = pages[name];
      for (const card of $$(".card", p.section)) {
        const heading = textOf(card.querySelector(".card-head h2"));
        if (heading) idx.push({ label: heading, page: name, target: card, keywords: "" });
        for (const t of $$(".row-title, .field-label", card)) {
          const label = textOf(t);
          if (!label || label === heading) continue;
          const row = t.closest(".row, .field") || t;
          idx.push({ label, page: name, target: row, keywords: [heading, textOf(row.querySelector(".row-sub")), textOf(row.querySelector(".hint"))].join(" ") });
        }
      }
    }
    for (const [name, p] of Object.entries(pages)) {
      if (p.builtin || p.nav.hidden || !Array.isArray(p.module.search)) continue;
      for (const s of p.module.search) {
        if (!s || !s.label) continue;
        const kw = Array.isArray(s.keywords) ? s.keywords.join(" ") : String(s.keywords || "");
        idx.push({ label: String(s.label), page: name, anchor: s.anchor ? String(s.anchor) : null, keywords: kw });
      }
    }
    return idx;
  }
  function score(entry, words) {
    const label = entry.label.toLowerCase();
    const hay = (label + " " + entry.keywords + " " + pages[entry.page].title).toLowerCase();
    if (!words.every((w) => hay.includes(w))) return -1;
    let s = 0;
    for (const w of words) s += label.startsWith(w) ? 6 : label.includes(" " + w) ? 4 : label.includes(w) ? 3 : 1;
    if (entry.kind === "Section") s += 1;
    return s;
  }
  function runSearch() {
    const q = input.value.trim().toLowerCase();
    if (!q) { closeResults(); return; }
    if (!searchIndex) searchIndex = buildIndex();
    const words = q.split(/\s+/).filter(Boolean);
    results = searchIndex
      .filter((e) => !(e.target && e.target.closest("[hidden]")))
      .map((e) => [score(e, words), e]).filter(([s]) => s >= 0)
      .sort((a, b) => b[0] - a[0] || a[1].label.length - b[1].label.length)
      .slice(0, 8).map(([, e]) => e);
    selected = results.length ? 0 : -1;
    renderResults();
  }
  function renderResults() {
    list.innerHTML = "";
    if (!results.length) {
      list.append(h("div", { class: "search-empty", text: "Nothing matches \u201c" + input.value.trim() + "\u201d." }));
    }
    results.forEach((r, i) => {
      const opt = h("div", { class: "search-item", role: "option", "aria-selected": String(i === selected), onmousedown: (e) => { e.preventDefault(); go(r); } },
        h("span", { class: "search-label", text: r.label }),
        h("span", { class: "search-where", text: r.kind === "Section" ? "Section" : pages[r.page].title }));
      opt.id = "searchOpt" + i;
      list.append(opt);
    });
    list.hidden = false;
    input.setAttribute("aria-expanded", "true");
    if (selected >= 0) input.setAttribute("aria-activedescendant", "searchOpt" + selected); else input.removeAttribute("aria-activedescendant");
  }
  function closeResults() {
    list.hidden = true;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
  }
  function findTarget(entry) {
    if (entry.target) return entry.target;
    const body = pages[entry.page].body;
    if (!body) return null;
    if (entry.anchor) {
      const a = Array.from(body.querySelectorAll("[data-search]")).find((el) => el.dataset.search === entry.anchor);
      if (a) return a;
    }
    const want = entry.label.toLowerCase();
    return Array.from(body.querySelectorAll("h2, h3, legend, label, .row-title, .field-label, th"))
      .find((el) => el.textContent.trim().toLowerCase() === want) || null;
  }
  function go(entry) {
    closeResults();
    input.value = "";
    input.blur();
    if (!navigate(entry.page) && current !== entry.page) return;
    if (entry.kind === "Section") return;
    // Wait for a page module to draw itself.
    setTimeout(() => {
      const el = findTarget(entry);
      if (!el) return;
      el.scrollIntoView({ block: "center", behavior: reduceMotion() ? "auto" : "smooth" });
      el.classList.remove("search-flash");
      void el.offsetWidth;
      el.classList.add("search-flash");
      setTimeout(() => el.classList.remove("search-flash"), 1800);
      const focusable = el.matches("input, select, button, [tabindex]") ? el : el.querySelector("input:not([type=hidden]), select, button, [tabindex]");
      if (focusable && !focusable.disabled) focusable.focus({ preventScroll: true });
    }, 120);
  }
  input.addEventListener("input", runSearch);
  input.addEventListener("focus", () => { searchIndex = null; if (input.value.trim()) runSearch(); });
  input.addEventListener("blur", () => setTimeout(closeResults, 120));
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      if (!results.length) return;
      e.preventDefault();
      selected = (selected + (e.key === "ArrowDown" ? 1 : -1) + results.length) % results.length;
      renderResults();
    } else if (e.key === "Enter") {
      if (selected >= 0 && results[selected]) { e.preventDefault(); go(results[selected]); }
    } else if (e.key === "Escape") {
      e.preventDefault();
      input.value = "";
      closeResults();
      input.blur();
    }
  });

  // ------------------------------------------------------------ shortcut editor
  // The three system-wide shortcuts live in the shell (Bridge.getShortcuts/setShortcuts);
  // the same rules are checked here for instant feedback and again by the shell.
  const ACTIONS = [
    ["toggleSpatial", "Spatial audio on or off"],
    ["recenter", "Recentre"],
    ["toggleNoise", "Noise cancelling or ambient"],
  ];
  const NAMED_KEYS = { Space: "Space", Insert: "Insert", Delete: "Delete", Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown",
    ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", Minus: "Minus", Equal: "Equal", Comma: "Comma", Period: "Period",
    Slash: "Slash", Semicolon: "Semicolon", Quote: "Quote", BracketLeft: "BracketLeft", BracketRight: "BracketRight", Backslash: "Backslash", Backquote: "Backquote" };
  const RESERVED = ["Ctrl+Alt+Delete", "Alt+F4", "Alt+Space", "Win+L", "Ctrl+Shift+Win+B", "Shift+Win+S", "Ctrl+Win+D", "Ctrl+Win+F4",
    "Ctrl+Win+Left", "Ctrl+Win+Right", "Alt+Win+R", "Alt+Win+G", "Alt+Win+B", "Alt+Win+K"];
  let shortcuts = null;      // what the shell reported

  /** The key name for KeyboardEvent.code, or null for keys a shortcut cannot use. */
  function keyOf(code) {
    let m = /^Key([A-Z])$/.exec(code); if (m) return m[1];
    m = /^Digit([0-9])$/.exec(code); if (m) return m[1];
    m = /^F([1-9]|1[0-9]|2[0-4])$/.exec(code); if (m) return code;
    return NAMED_KEYS[code] || null;
  }
  /** Parses "ctrl + alt + s" into {ctrl, alt, shift, win, key} or throws a message. */
  function parseShortcut(text) {
    const parts = String(text).split("+").map((p) => p.trim());
    if (!text.trim() || parts.some((p) => !p)) throw new Error("Type a combination such as Ctrl+Alt+S.");
    const b = { ctrl: false, alt: false, shift: false, win: false, key: "" };
    const keyToken = parts.pop();
    for (const p of parts) {
      const k = { ctrl: "ctrl", control: "ctrl", alt: "alt", shift: "shift", win: "win", super: "win", meta: "win" }[p.toLowerCase()];
      if (!k) throw new Error("\u201c" + p + "\u201d is not a modifier key. Use Ctrl, Alt, Shift or Win.");
      if (b[k]) throw new Error(p + " appears twice.");
      b[k] = true;
    }
    const t = keyToken;
    let key = null;
    if (/^[a-z0-9]$/i.test(t)) key = t.toUpperCase();
    else if (/^f([1-9]|1[0-9]|2[0-4])$/i.test(t)) key = t.toUpperCase();
    else {
      const byName = Object.entries(NAMED_KEYS).find(([code, name]) => code.toLowerCase() === t.toLowerCase() || name.toLowerCase() === t.toLowerCase());
      key = byName ? byName[1] : keyOf(t);
    }
    if (!key) throw new Error("Soundstage cannot use \u201c" + t + "\u201d in a shortcut. Use a letter, a number, F1 to F24 or a key such as Space or PageUp.");
    b.key = key;
    return b;
  }
  function labelOf(b) { return [b.ctrl && "Ctrl", b.alt && "Alt", b.shift && "Shift", b.win && "Win", b.key].filter(Boolean).join("+"); }
  /** The same rules as the shell (shortcuts.rs): returns a message, or null when fine. */
  function shortcutProblem(b, action) {
    const label = labelOf(b);
    if (!(b.ctrl || b.alt || b.win)) return label + " needs Ctrl, Alt or the Windows key.";
    if ([b.ctrl, b.alt, b.shift, b.win].filter(Boolean).length < 2) return label + " would stop that key working in other apps. Use two modifiers, such as Ctrl+Alt.";
    if (RESERVED.includes(label) || (b.win && b.shift && !b.ctrl && !b.alt && ["Left", "Right", "Up", "Down"].includes(b.key))) return "Windows uses " + label + " itself.";
    if (shortcuts) {
      const other = ACTIONS.find(([a]) => a !== action && shortcuts.bindings[a] === label);
      if (other) return label + " is already the shortcut for " + other[1].toLowerCase() + ".";
    }
    return null;
  }
  function keyChips(label) {
    return label.split("+").map((k) => h("span", { class: "kbd", text: k }));
  }

  function renderShortcuts() {
    const box = $("shortcutList");
    box.innerHTML = "";
    if (!shortcuts) { box.append(h("p", { class: "hint", text: "Waiting for the app\u2019s shortcuts…" })); return; }
    for (const [action, title] of ACTIONS) {
      const label = shortcuts.bindings[action] || "";
      const row = h("div", { class: "key-row" });
      row.dataset.action = action;
      if (capturing === action) {
        const field = h("input", { class: "key-input", type: "text", value: label, "aria-label": "New shortcut for " + title.toLowerCase(), placeholder: "Press keys or type Ctrl+Alt+S", spellcheck: "false", autocomplete: "off" });
        const err = h("div", { class: "key-error", role: "alert" });
        const save = h("button", { class: "btn small primary", type: "button" }, "Save");
        const cancel = h("button", { class: "btn small ghost", type: "button", onclick: () => { capturing = null; renderShortcuts(); } }, "Cancel");
        const commit = async () => {
          let b;
          try { b = parseShortcut(field.value); } catch (e) { err.textContent = e.message; field.focus(); return; }
          const problem = shortcutProblem(b, action);
          if (problem) { err.textContent = problem; field.focus(); return; }
          save.disabled = true;
          try {
            shortcuts = await B.setShortcuts({ [action]: labelOf(b) });
            capturing = null;
            renderShortcuts();
            refreshShortcutText();
            toast(title + ": " + labelOf(b), "ok");
          } catch (e) {
            save.disabled = false;
            err.textContent = String((e && e.message) || e);
            field.focus();
          }
        };
        save.onclick = commit;
        field.addEventListener("keydown", (e) => {
          if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); capturing = null; renderShortcuts(); return; }
          if (e.key === "Enter") { e.preventDefault(); commit(); return; }
          const key = keyOf(e.code);
          // With Ctrl, Alt or Win held, the keys pressed are the shortcut; otherwise typing works.
          if ((e.ctrlKey || e.altKey || e.metaKey) && key) {
            e.preventDefault();
            const b = { ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, win: e.metaKey, key };
            field.value = labelOf(b);
            err.textContent = shortcutProblem(b, action) || "";
          }
        });
        row.append(h("div", { class: "key-edit" }, field, save, cancel), h("span", { class: "key-label", text: title }), err);
        box.append(row);
        setTimeout(() => { field.focus(); field.select(); }, 0);
        continue;
      }
      const conflict = shortcuts.enabled && (shortcuts.conflicts || []).includes(action);
      const change = h("button", { class: "btn small ghost key-change", type: "button", "aria-label": "Change the shortcut for " + title.toLowerCase(), onclick: () => { capturing = action; renderShortcuts(); } }, "Change");
      row.append(h("span", { class: "key-chips" }, keyChips(label)), h("span", { class: "key-label", text: title }));
      if (conflict) row.append(h("span", { class: "tag warn", "data-tip": "Another app (or Windows) holds this combination" }, "In use"));
      row.append(change);
      box.append(row);
    }
    $("hotkeyConflict").hidden = !(shortcuts.enabled && shortcuts.conflict);
    if (shortcuts.loadProblem) $("shortcutHelp").textContent = shortcuts.loadProblem;
  }
  function refreshShortcutText() { document.dispatchEvent(new CustomEvent("soundstage:shortcuts")); }
  /** The shortcut for an action ("Ctrl+Alt+S"), or "" when system-wide shortcuts are off. */
  function shortcutLabel(action) {
    if (!shortcuts) return ACTIONS.some(([a]) => a === action) ? { toggleSpatial: "Ctrl+Alt+S", recenter: "Ctrl+Alt+R", toggleNoise: "Ctrl+Alt+N" }[action] : "";
    return shortcuts.enabled ? shortcuts.bindings[action] || "" : "";
  }
  B.on("hotkeys", (info) => {
    if (info && info.bindings) shortcuts = info;
    else if (shortcuts && info) { shortcuts.conflict = !!info.conflict; }
    if (!capturing) renderShortcuts();
    else $("hotkeyConflict").hidden = !(info && info.conflict);
    refreshShortcutText();
  });
  B.on("state", (s) => {
    if (shortcuts && s && s.settings && shortcuts.enabled !== !!s.settings.hotkeys) {
      shortcuts.enabled = !!s.settings.hotkeys;
      if (!capturing) renderShortcuts();
      refreshShortcutText();
    }
  });
  $("shortcutsReset").onclick = async () => {
    if (!shortcuts) return;
    const ok = await confirm({ title: "Reset the shortcuts?", body: "Spatial audio, recentre and noise control go back to Ctrl+Alt+S, Ctrl+Alt+R and Ctrl+Alt+N.", ok: "Reset", icon: "reset" });
    if (!ok) return;
    try {
      shortcuts = await B.setShortcuts(Object.assign({}, shortcuts.defaults));
      capturing = null;
      renderShortcuts();
      refreshShortcutText();
      toast("Shortcuts reset.", "ok");
    } catch (e) { toast(String((e && e.message) || e), "error"); }
  };
  B.getShortcuts().then((info) => { shortcuts = info; renderShortcuts(); refreshShortcutText(); })
    .catch((e) => { $("shortcutList").textContent = "The shortcuts could not be read: " + ((e && e.message) || e); });

  // ----------------------------------------------------------- first-run setup
  // Shown once when no headphones or capture device is chosen yet; skipping or finishing
  // it is remembered on this PC. Settings > Setup guide opens it again.
  const wizard = { step: 0, open: false, update: null };
  const STEPS = 4;
  let shownWizardOnce = false;
  function wizardNeeded(s) { return s && (!s.outputId || !s.sourceId); }
  function openWizard() {
    wizard.step = 0;
    wizard.open = true;
    $("wizard").hidden = false;
    renderWizard();
    $("wizardNext").focus();
  }
  function closeWizard(remember) {
    wizard.open = false;
    $("wizard").hidden = true;
    if (remember) store.set("setupDone", "1");
  }
  function deviceOptions(select, devices, selected, exclude, placeholder) {
    select.innerHTML = "";
    const ph = h("option", { value: "", text: placeholder });
    ph.disabled = true;
    select.append(ph);
    for (const d of devices) if (d.id !== exclude) select.append(h("option", { value: d.id, text: d.name }));
    select.value = selected && devices.some((d) => d.id === selected && d.id !== exclude) ? selected : "";
  }
  function renderWizard() {
    const s = latest.state;
    const body = $("wizardBody");
    body.innerHTML = "";
    wizard.update = null;
    $$("#wizardSteps span").forEach((dot, i) => dot.classList.toggle("on", i <= wizard.step));
    $("wizardBack").hidden = wizard.step === 0;
    $("wizardNext").textContent = wizard.step === STEPS - 1 ? "Finish" : "Next";
    const p = (text) => h("p", { text });
    if (wizard.step === 0) {
      $("wizardTitle").textContent = "Welcome to Soundstage";
      body.append(
        p("Soundstage places the sound of your apps on virtual speakers around you. It works with any headphones; with a supported Sony model it also keeps the speakers still while you turn your head."),
        h("ul", { class: "wizard-list" },
          h("li", { text: "Apps play into a virtual playback device instead of your headphones." }),
          h("li", { text: "Soundstage listens to that device and sends the spatial mix to your headphones." }),
          h("li", { text: "Nothing leaves your PC." })),
        p("This takes about a minute."));
    } else if (wizard.step === 1) {
      $("wizardTitle").textContent = "A virtual playback device";
      body.append(
        p("Windows cannot hand all its sound to an app, so apps play into a virtual device and Soundstage captures it. Any of these works:"),
        h("ul", { class: "wizard-list" },
          h("li", null, h("b", { text: "Virtual Audio Driver" }), " (free and open source, from VirtualDrivers on GitHub): capture its speaker device, ", h("b", { text: "Virtual Audio Driver" }), "."),
          h("li", null, h("b", { text: "Steam Streaming Speakers" }), ", installed with Steam."),
          h("li", { text: "Other virtual devices such as Voicemeeter, if they offer a shared-mode format." })),
        p("For surround in games and films, set the virtual device to 5.1 or 7.1 in the Windows Sound panel."));
      const status = h("div", { class: "callout" });
      const refresh = h("button", { class: "btn small", type: "button", onclick: () => { B.send({ cmd: "refreshDevices", force: true }); refresh.disabled = true; setTimeout(() => { refresh.disabled = false; }, 1200); } }, "Look again");
      const update = (st) => {
        if (!st) { status.className = "callout"; status.textContent = "Waiting for the audio engine…"; return; }
        status.className = st.noVirtualDevice ? "callout warn" : "callout";
        status.textContent = st.noVirtualDevice
          ? "No virtual playback device was found yet. Install one, then choose Look again."
          : "Soundstage found " + st.devices.length + " playback device" + (st.devices.length === 1 ? "" : "s") + " it can use.";
      };
      update(s);
      body.append(h("div", { class: "wizard-status" }, status, refresh));
      wizard.update = update;
    } else if (wizard.step === 2) {
      $("wizardTitle").textContent = "Your headphones and what to capture";
      const out = h("select", { "aria-label": "Headphones" });
      const src = h("select", { "aria-label": "Capture from" });
      const hint = h("p", { class: "hint" });
      const hpLine = h("p", { class: "hint" });
      out.onchange = () => B.request("selectOutput", { deviceId: out.value }).catch((e) => toast(e.message, "error"));
      src.onchange = () => B.request("selectSource", { deviceId: src.value }).catch((e) => toast(e.message, "error"));
      body.append(
        p("Connect your headphones first, by cable or in Windows Settings > Bluetooth & devices. Then choose:"),
        h("label", { class: "field" }, h("span", { class: "field-label", text: "Headphones" }), h("div", { class: "select-wrap" }, out)),
        h("label", { class: "field" }, h("span", { class: "field-label", text: "Capture from (the virtual device)" }), h("div", { class: "select-wrap" }, src)),
        hint, hpLine);
      const A = window.HpAccess;
      const update = (st) => {
        const devices = (st && st.devices) || [];
        if (document.activeElement !== out) deviceOptions(out, A.headphonesFirst(devices), st && st.outputId, null, devices.length ? "Choose your headphones" : "No playback devices found");
        if (document.activeElement !== src) deviceOptions(src, devices, st && st.sourceId, st && st.outputId, "Choose a virtual device");
        hint.textContent = (st && st.sourceHint) || "";
        const hp = latest.headphones, audioOnly = A.audioOnlyName(hp);
        hpLine.textContent = hp && hp.connected ? "Headphone controls: connected to " + (hp.model || "your headphones") + "."
          : (audioOnly ? audioOnly + " is connected for sound. " : "") + A.NEEDS_SONY;
      };
      update(s);
      wizard.update = update;
    } else {
      $("wizardTitle").textContent = "You\u2019re set";
      const ready = s && s.outputId && s.sourceId;
      const keys = shortcutLabel("toggleSpatial");
      body.append(
        p(ready ? "Turn on spatial audio, then play something. Use Play test sound on the Spatial audio page to check directions and pick the ear profile that sounds most natural."
          : "Some choices are still missing; you can make them later on the Spatial audio page under Devices."),
        h("ul", { class: "wizard-list" },
          keys ? h("li", null, keyChips(keys), " turns spatial audio on or off from any app.") : null,
          shortcutLabel("recenter") ? h("li", null, keyChips(shortcutLabel("recenter")), " makes the way you face the front.") : null,
          h("li", { text: s && s.settings && s.settings.autoSwitchOutput ? "Soundstage switches the Windows output to the virtual device while spatial audio is on, and back afterwards." : "Set the Windows output to the virtual device yourself, or turn on \u201cSwitch the Windows output for me\u201d in Settings." })));
      if (ready && !s.isOn) {
        body.append(h("button", { class: "btn", type: "button", onclick: (e) => { e.currentTarget.disabled = true; B.request("setSpatial", { on: true }).then((r) => { if (r && r.error) toast(r.error, "error"); }).catch((err) => toast(err.message, "error")); } }, "Turn on spatial audio"));
      }
      wizard.update = null;
    }
  }
  B.on("state", (s) => {
    if (wizard.open && wizard.update) wizard.update(s);
    else if (!wizard.open && !shownWizardOnce && wizardNeeded(s) && !store.get("setupDone")) { shownWizardOnce = true; openWizard(); }
  });
  B.on("headphones", () => { if (wizard.open && wizard.update && wizard.step === 2) wizard.update(latest.state); });
  $("wizardNext").onclick = () => {
    if (wizard.step >= STEPS - 1) { closeWizard(true); navigate("spatial"); return; }
    wizard.step++;
    renderWizard();
  };
  $("wizardBack").onclick = () => { if (wizard.step > 0) { wizard.step--; renderWizard(); } };
  $("wizardSkip").onclick = () => closeWizard(true);
  $("wizard").addEventListener("keydown", (e) => {
    if (e.key === "Escape") { e.preventDefault(); closeWizard(true); }
  });
  $("btnWizard").onclick = () => { shownWizardOnce = true; openWizard(); };

  // ---------------------------------------------------------------------- start
  // A window that opens after the engine started (or reloads) gets the shell's last copy.
  B.snapshot().then((snap) => {
    if (!snap) return;
    if (snap.down) onDown(snap.down);
    for (const [key, type] of [["engineInfo", "engineInfo"], ["health", "health"], ["headphones", "headphones"]]) {
      if (snap[key] && !latest[type]) latest[type] = snap[key];
    }
    if (snap.state && !latest.state) {
      latest.state = snap.state;
      setConn("ok");
      if (!shownWizardOnce && wizardNeeded(snap.state) && !store.get("setupDone")) { shownWizardOnce = true; openWizard(); }
    }
  }).catch(() => {});

  async function start() {
    try { await loadModules(); } catch (e) { console.error(e); toast("Some sections could not be loaded: " + ((e && e.message) || e), "error"); }
    if (!navigate(pages.dashboard && !pages.dashboard.builtin ? "dashboard" : "spatial")) navigate("spatial");
    // Show the window once the first frame is drawn.
    requestAnimationFrame(() => requestAnimationFrame(() => B.ready()));
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else setTimeout(start, 0);

  return { toast, dismissToast, confirm, navigate, onShow, shortcutLabel, h, store, pages: () => Object.keys(pages).filter((n) => pages[n].nav && !pages[n].nav.hidden), current: () => current };
})();
