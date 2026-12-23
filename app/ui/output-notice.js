// The Windows output notice: while spatial audio is on, Soundstage points Windows at the
// capture device. If another program (or the user) moves the Windows output elsewhere, the
// engine waits about 1.5 s for the change to settle and then reports it (the state's
// `outputNotice` and the `output.changed` event, docs/protocol.md#windows-output-notice).
// The window then offers "Switch back" (Windows plays to the capture device again) or
// "Keep <device>" (leave it; no notice for it again until spatial audio is turned off and
// on or the output changes again). Nothing is ever switched without the user's press. An
// engine without the notice sends no `outputNotice` and nothing here shows.
//
//   info(state)            the state's outputNotice, or null.
//   text(notice)           { message, switchLabel, keepLabel, device } in words.
//   act(api, which)        "switchBack" or "keep": sends output.switchBack / output.keep and
//                          toasts the outcome; resolves with the reply or null on a failure.
//   banner(api)            { el, update(state), destroy }: the banner for a page.
//   wire(api)              shows the toast with both buttons on output.changed and takes it
//                          down when the notice goes (app.js, once).
//
// api: { request, on, state, toast, dismissToast }.
"use strict";

(() => {
  const KEY = "output-notice";
  const info = (state) => (state && state.outputNotice && typeof state.outputNotice === "object" ? state.outputNotice : null);
  const nameOf = (d) => (d && typeof d.name === "string" && d.name.trim() ? d.name.trim() : "another device");
  // Button labels stay short; the message carries the full name.
  const short = (name, max = 28) => (name.length > max ? name.slice(0, max - 1).trimEnd() + "…" : name);

  function text(n) {
    if (!n) return null;
    const device = nameOf(n.current);
    if (n.kind === "headphones") {
      return {
        device,
        message: "Windows now plays straight to your headphones (\u201c" + device + "\u201d), so you hear apps without spatial audio.",
        switchLabel: "Switch back",
        keepLabel: "Keep without spatial audio",
      };
    }
    return {
      device,
      message: "Windows now plays to \u201c" + device + "\u201d, so Soundstage isn't processing it.",
      switchLabel: "Switch back",
      keepLabel: "Keep " + short(device),
    };
  }

  const errText = (e) => String((e && e.message) || e || "Something went wrong.");

  function act(api, which) {
    const cmd = which === "keep" ? "output.keep" : "output.switchBack";
    return api.request(cmd, {}, 8000).then((r) => {
      if (api.toast) {
        if (which === "keep") {
          const name = nameOf(r && r.kept);
          api.toast("Keeping \u201c" + name + "\u201d. Soundstage won't ask again until you turn spatial audio off and on, or the output changes.", "ok");
        } else {
          api.toast("Windows plays to \u201c" + nameOf(r && r.current) + "\u201d again, so Soundstage processes it.", "ok");
        }
      }
      return r;
    }).catch((e) => {
      if (api.toast) api.toast(errText(e), "error");
      return null;
    });
  }

  function banner(api) {
    const el = document.createElement("div");
    el.className = "banner warn output-notice";
    el.setAttribute("role", "status");
    el.hidden = true;
    el.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9h11l-3-3M20 15H9l3 3"/></svg>';
    const msg = document.createElement("span");
    const actions = document.createElement("div");
    actions.className = "output-notice-actions";
    const mk = (cls, which) => {
      const b = document.createElement("button");
      b.className = cls;
      b.type = "button";
      b.onclick = () => {
        back.disabled = keep.disabled = true;
        act(api, which).finally(() => { back.disabled = keep.disabled = false; });
      };
      return b;
    };
    const back = mk("btn small", "switchBack");
    const keep = mk("btn small ghost", "keep");
    actions.append(back, keep);
    el.append(msg, actions);
    const update = (state) => {
      const t = text(info(state));
      el.hidden = !t;
      if (!t) return;
      if (msg.textContent !== t.message) msg.textContent = t.message;
      back.textContent = t.switchLabel;
      keep.textContent = t.keepLabel;
      keep.title = t.keepLabel === "Keep without spatial audio" ? "" : "Keep \u201c" + t.device + "\u201d";
    };
    update(api.state ? api.state() : null);
    const off = api.on ? api.on("state", update) : null;
    return { el, update, destroy: () => { if (typeof off === "function") off(); el.remove(); } };
  }

  function wire(api) {
    return api.on("output.changed", (d) => {
      if (!d || d.kind === "cleared" || (d.kind !== "other" && d.kind !== "headphones")) {
        if (api.dismissToast) api.dismissToast(KEY);
        return;
      }
      const t = text(d);
      api.toast(t.message, "warn", {
        key: KEY,
        sticky: true,
        actions: [
          { label: t.switchLabel, primary: true, onclick: () => act(api, "switchBack") },
          { label: t.keepLabel, onclick: () => act(api, "keep") },
        ],
      });
    });
  }

  window.OutputNotice = { info, text, act, banner, wire, KEY };
})();
