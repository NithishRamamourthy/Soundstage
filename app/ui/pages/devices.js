// Devices page: paired Sony headphones (and the name of others in use, which only play sound), which one Soundstage controls, what the connected
// model supports (from the engine's capability table: Supported / Not verified / Not
// supported, with reasons), low-battery alerts and per-device presets of the headphones'
// own settings. Everything shown comes from the engine's `devices` event and replies;
// nothing is assumed. Protocol: docs/hardware-abstraction.md.
"use strict";

(() => {
  const STATUS_LABEL = { supported: "Supported", unverified: "Not verified", unsupported: "Not supported" };

  function h(tag, attrs, ...children) {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === undefined || v === null || v === false) continue;
      if (k === "class") e.className = v;
      else if (k === "text") e.textContent = v;
      else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
      else e.setAttribute(k, v === true ? "" : v);
    }
    for (const c of children.flat(Infinity)) if (c !== null && c !== undefined && c !== false) e.append(c.nodeType ? c : document.createTextNode(String(c)));
    return e;
  }

  const A = window.HpAccess;
  // Headphones Soundstage can only play to (not a supported Sony model): their name, or "".
  const audioOnly = () => A.audioOnlyName(api.last("headphones"));
  let root = null;
  let api = null;
  let unsubs = [];
  let data = null;
  let busy = false;
  // What the user is typing survives the re-renders events cause.
  let draftName = "";
  let draftThresholds = null;

  function errText(e) {
    return (e && e.message) || String(e);
  }

  async function run(cmd, args, okMessage) {
    if (busy) return null;
    busy = true;
    render();
    try {
      const r = await api.request(cmd, args || {}, 10000);
      if (okMessage) api.toast(okMessage, "ok");
      return r;
    } catch (e) {
      api.toast(errText(e), "error");
      return null;
    } finally {
      busy = false;
      render();
    }
  }

  function card(title, i, ...body) {
    return h("div", { class: "card", style: "--i:" + i }, h("div", { class: "card-head" }, typeof title === "string" ? h("h2", { text: title }) : title), ...body);
  }

  function deviceList() {
    const list = (data && data.devices) || [];
    const sel = data ? data.selection : "auto";
    const rows = [];
    const choose = (id) => run("devices.select", { deviceId: id });
    rows.push(
      h("label", { class: "pg-devices-choice" + (sel === "auto" ? " chosen" : "") },
        h("input", { type: "radio", name: "pg-devices-sel", checked: sel === "auto", disabled: busy, onchange: () => choose("auto") }),
        h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Automatic" }), h("div", { class: "row-sub", text: "The first connected Sony headphones." })))
    );
    for (const d of list) {
      const badges = [];
      if (d.active) badges.push(h("span", { class: "chip ok", text: "Controlling" }));
      else if (d.connected) badges.push(h("span", { class: "chip", text: "Connected" }));
      else badges.push(h("span", { class: "chip", text: "Not connected" }));
      if (!d.modelInTable) badges.push(h("span", { class: "chip warn", text: "Model not in table" }));
      rows.push(
        h("label", { class: "pg-devices-choice" + (d.selected ? " chosen" : "") },
          h("input", { type: "radio", name: "pg-devices-sel", checked: d.selected, disabled: busy, onchange: () => choose(d.id) }),
          h("div", { class: "row-text" },
            h("div", { class: "row-title", text: d.name }),
            h("div", { class: "row-sub", text: d.model + " · " + d.address })),
          h("div", { class: "chips" }, badges))
      );
    }
    const refresh = h("button", { class: "icon-btn", title: "Look for paired headphones again", "aria-label": "Refresh the device list", disabled: busy, onclick: () => run("devices.list") },
      svg('<path d="M20 11a8 8 0 1 0-2.3 5.7"/><path d="M20 4v7h-7"/>'));
    const head = h("div", { class: "pg-devices-head" }, h("h2", { text: "Paired headphones" }), refresh);
    const body = list.length ? rows : [rows[0], h("p", { class: "hint", text: data ? "No paired Sony headphones were found. Only Sony headphones are listed here; any others work for sound." : "Waiting for the engine…" })];
    return card(head, 0, h("div", { class: "pg-devices-list", role: "radiogroup", "aria-label": "Headphones to control" }, body), data && data.status && !(audioOnly() && sel === "auto") ? h("p", { class: "hint pg-devices-status", text: data.status }) : null);
  }

  function svg(inner) {
    const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    s.setAttribute("viewBox", "0 0 24 24");
    s.innerHTML = inner;
    return s;
  }

  function capability(id) {
    return ((data && data.capabilities) || []).find((c) => c.id === id);
  }

  function currentCard() {
    const c = data && data.current;
    const other = !c && audioOnly();
    if (other) {
      return card("Connected headphones", 1,
        h("div", { class: "row" },
          h("div", { class: "row-text" }, h("div", { class: "row-title", text: other }), h("div", { class: "row-sub", text: "Connected for sound" }))),
        h("p", { class: "hint", text: A.WORKS + " " + A.NEEDS_SONY }));
    }
    if (!c) {
      return card("Connected headphones", 1, h("p", { class: "hint", text: data ? (data.connecting ? "Connecting…" : "No headphones connected.") : "Waiting for the engine…" }));
    }
    const val = (featureId, value, fmt) => {
      const cap = capability(featureId);
      if (value === null || value === undefined || value === "") return h("span", { class: "pg-devices-na", text: "not reported" });
      const shown = fmt ? fmt(value) : String(value);
      if (cap && cap.status !== "supported") return h("span", {}, shown, " ", h("span", { class: "chip warn", title: cap.reason, text: "unverified" }));
      return h("span", { text: shown });
    };
    const rows = [
      ["Model", h("span", { text: c.model + (c.reportedModel && c.reportedModel !== c.model ? " (reports " + c.reportedModel + ")" : "") })],
      ["Bluetooth name", h("span", { text: c.name })],
      ["Address", h("span", { text: c.address, title: "Only the last two bytes are shown." })],
      ["Firmware", val("firmware", c.firmware)],
      ["Codec", c.codecReported && !c.codec ? h("span", { class: "pg-devices-na", text: "reported, unknown code" }) : val("codec", c.codec)],
      ["Battery", val("battery", c.battery, (b) => b + "%" + (c.charging ? " · charging" : ""))],
    ];
    return card("Connected headphones", 1,
      h("dl", { class: "pg-devices-facts" }, rows.flatMap(([k, v]) => [h("dt", { text: k }), h("dd", {}, v)])),
      h("p", { class: "hint", text: (data.firmwareUpdate && data.firmwareUpdate.reason) || "" }));
  }

  function capabilitiesCard() {
    const caps = (data && data.capabilities) || [];
    const table = h("table", { class: "pg-devices-caps" },
      h("thead", {}, h("tr", {}, h("th", { scope: "col", text: "Feature" }), h("th", { scope: "col", text: "Status" }), h("th", { scope: "col", text: "Why" }))),
      h("tbody", {}, caps.map((c) => h("tr", { class: c.enabled ? "on" : "off" },
        h("td", {}, c.label, c.readOnly ? h("span", { class: "pg-devices-ro", text: " (read only)" }) : null),
        h("td", {}, h("span", { class: "pg-devices-badge " + c.status, text: STATUS_LABEL[c.status] || c.status }), c.enabled ? h("span", { class: "pg-devices-usable", text: "in use" }) : null),
        h("td", { class: "pg-devices-why", text: c.reason })))));
    const allow = h("input", {
      type: "checkbox", checked: !!(data && data.allowUnverified), disabled: busy || !data,
      onchange: (e) => {
        const on = e.target.checked;
        if (on && !window.confirm("Unverified controls send commands that were written for another model. They may do nothing or behave differently. Allow them?")) {
          e.target.checked = false;
          return;
        }
        run("devices.setAllowUnverified", { on });
      },
    });
    const head = h("div", { class: "pg-devices-head" }, h("h2", { text: "What these headphones support" }), h("span", { class: "chip", text: (data && data.model) || "unknown" }));
    return card(head, 2,
      caps.length ? table : h("p", { class: "hint", text: "Waiting for the engine…" }),
      h("div", { class: "row" },
        h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Allow unverified controls" }), h("div", { class: "row-sub", text: "Experimental. Sends controls that are not verified on this model. Off by default." })),
        h("label", { class: "switch", "aria-label": "Allow unverified controls" }, allow, h("span"))));
  }

  function alertsCard() {
    const a = (data && data.batteryAlerts) || { enabled: true, thresholds: [] };
    const cap = capability("battery");
    const shown = draftThresholds || [0, 1, 2, 3].map((i) => (a.thresholds[i] !== undefined ? String(a.thresholds[i]) : ""));
    const inputs = [0, 1, 2, 3].map((i) => h("input", {
      type: "number", min: "1", max: "99", step: "1", class: "pg-devices-num", "aria-label": "Alert threshold " + (i + 1) + " in percent",
      value: shown[i], placeholder: "–", disabled: busy || !data,
      oninput: (e) => { draftThresholds = draftThresholds || shown.slice(); draftThresholds[i] = e.target.value; },
    }));
    const save = () => {
      const values = inputs.map((x) => x.value.trim()).filter((v) => v !== "").map(Number);
      run("devices.setBatteryAlerts", { thresholds: values }, "Battery alerts saved").then((r) => { if (r) draftThresholds = null; render(); });
    };
    const toggle = h("input", { type: "checkbox", checked: !!a.enabled, disabled: busy || !data, onchange: (e) => run("devices.setBatteryAlerts", { enabled: e.target.checked }) });
    return card("Battery alerts", 3,
      h("div", { class: "row" },
        h("div", { class: "row-text" }, h("div", { class: "row-title", text: "Warn when the battery runs low" }), h("div", { class: "row-sub", text: "Once each time the level falls to a threshold; again only after it rises " + (a.hysteresis || 5) + "% above it." })),
        h("label", { class: "switch", "aria-label": "Battery alerts" }, toggle, h("span"))),
      h("div", { class: "pg-devices-thresholds" }, inputs.map((x) => h("label", { class: "pg-devices-th" }, x, h("span", { text: "%" }))), h("button", { class: "btn small", disabled: busy || !data, onclick: save, text: "Save" })),
      cap && !cap.enabled ? h("p", { class: "hint", text: "Alerts only fire while the battery reading is available on the connected model: " + cap.reason }) : null);
  }

  function presetsCard() {
    const list = (data && data.presets) || [];
    const connected = !!(data && data.current);
    const name = h("input", { type: "text", class: "pg-devices-text", maxlength: "48", placeholder: "Preset name", "aria-label": "Preset name", value: draftName, disabled: busy || !connected, oninput: (e) => { draftName = e.target.value; } });
    const save = () => {
      const n = draftName.trim();
      if (!n) { api.toast("Give the preset a name.", "error"); return; }
      run("devices.savePreset", { name: n }, "Preset saved").then((r) => { if (r) { draftName = ""; render(); } });
    };
    name.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); });
    const rows = list.map((p) => h("div", { class: "row" },
      h("div", { class: "row-text" }, h("div", { class: "row-title", text: p.name }), h("div", { class: "row-sub", text: "Saved on " + (p.model || "these headphones") + (p.savedAt ? " · " + new Date(p.savedAt * 1000).toLocaleString() : "") })),
      h("div", { class: "pg-devices-actions" },
        h("button", { class: "btn small", disabled: busy || !connected, onclick: () => run("devices.applyPreset", { name: p.name }).then((r) => {
          if (!r) return;
          const skipped = (r.skipped || []).length;
          api.toast("Sent " + r.commands + " setting" + (r.commands === 1 ? "" : "s") + (skipped ? "; skipped " + skipped + " not available now" : ""), skipped ? "warn" : "ok");
        }), text: "Apply" }),
        h("button", { class: "btn small ghost", disabled: busy, "aria-label": "Delete preset " + p.name, onclick: () => { if (window.confirm("Delete the preset \u201c" + p.name + "\u201d?")) run("devices.deletePreset", { name: p.name }); }, text: "Delete" }))));
    return card("Presets for these headphones", 4,
      h("p", { class: "hint", text: "A preset keeps the headphones' own settings (noise control, equaliser and so on) that this model supports, so you can bring them back in one step." }),
      rows.length ? h("div", {}, rows) : h("p", { class: "hint pg-devices-empty", text: connected ? "No presets yet." : "Connect the headphones to save or apply presets." }),
      h("div", { class: "pg-devices-save" }, name, h("button", { class: "btn small primary", disabled: busy || !connected, onclick: save, text: "Save current settings" })));
  }

  function render() {
    if (!root) return;
    const grid = h("div", { class: "grid pg-devices-grid" }, deviceList(), currentCard(),
      // These describe a Sony headset's own controls.
      audioOnly() ? null : [capabilitiesCard(), alertsCard(), presetsCard()]);
    // Keep the focused control focused across re-renders where possible.
    const active = document.activeElement && root.contains(document.activeElement) ? document.activeElement.getAttribute("aria-label") : null;
    root.replaceChildren(grid);
    if (active) {
      const again = Array.from(root.querySelectorAll("[aria-label]")).find((e) => e.getAttribute("aria-label") === active);
      if (again) again.focus();
    }
  }

  window.SoundstagePages = window.SoundstagePages || {};
  window.SoundstagePages["devices"] = {
    title: "Devices",
    subtitle: "Your headphones, what Soundstage can do with them, alerts and presets.",
    mount(el, pageApi) {
      root = el;
      api = pageApi;
      root.classList.add("pg-devices");
      unsubs = [
        api.on("devices", (d) => { data = d; render(); }),
        api.on("headphones", render),
      ];
      render();
      api.request("devices.list", {}, 10000).then((d) => { data = d; render(); }).catch((e) => {
        if (!data) {
          root.querySelector(".pg-devices-status")?.remove();
          api.toast("Devices: " + errText(e), "error");
        }
      });
    },
    unmount() {
      unsubs.forEach((u) => { try { u(); } catch (_) {} });
      unsubs = [];
      if (root) root.classList.remove("pg-devices");
      root = null;
      api = null;
    },
  };
})();
