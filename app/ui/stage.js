// The stage: a top-down view of the room. The virtual speakers stay fixed where the
// capture device's layout puts them; your head turns among them as you move. Speakers
// glow with their channel's level, and sound travels from them toward you.
//
// Stage is the one on the Spatial audio page; Stage.create(canvas) makes another (the
// dashboard's compact view). Each one draws only while its page is showing and the window
// is visible, and destroy() stops it for good.
"use strict";

window.Stage = (() => {
  function create(canvas) {
    const ctx = canvas.getContext("2d");
    const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let stopped = false;

    let layout = null;
    let running = false, tracked = false;
    let target = { yaw: 0, pitch: 0, roll: 0 };
    let shown = { yaw: 0, pitch: 0, roll: 0 };
    let levels = [];          // smoothed 0..1 per channel
    let glow = 0;             // 0 idle .. 1 running, eased
    const waves = [];         // { ch, t }
    let lastWave = [];
    let w = 0, h = 0, dpr = 1;
    let last = performance.now();

    function resize() {
      const r = canvas.getBoundingClientRect();
      dpr = window.devicePixelRatio || 1;
      w = r.width; h = r.height;
      canvas.width = Math.max(1, Math.round(w * dpr));
      canvas.height = Math.max(1, Math.round(h * dpr));
    }
    const sizer = new ResizeObserver(resize);
    sizer.observe(canvas);

    const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    const A1 = css("--accent-1") || "#5eead4", A2 = css("--accent-2") || "#60a5fa", A3 = css("--accent-3") || "#a78bfa";

    function setLayout(l) { layout = l; levels = l ? l.names.map((_, i) => levels[i] || 0) : []; }

    function setStatus(s) {
      running = !!s.running;
      tracked = !!s.tracked;
      target = { yaw: s.yaw || 0, pitch: s.pitch || 0, roll: s.roll || 0 };
      if (layout && s.peaks && s.peaks.length === layout.names.length) {
        for (let i = 0; i < s.peaks.length; i++) {
          const db = 20 * Math.log10(Math.max(s.peaks[i], 1e-6));
          const v = Math.min(1, Math.max(0, (db + 60) / 60));
          levels[i] = Math.max(v, (levels[i] || 0) - 0.04);
        }
      } else {
        for (let i = 0; i < levels.length; i++) levels[i] = Math.max(0, levels[i] - 0.04);
      }
    }

    function angleLerp(a, b, k) {
      let d = ((b - a + 540) % 360) - 180;
      return a + d * k;
    }

    // Drawing pauses while the window is hidden or the canvas's page is not the one showing.
    function showing() {
      if (document.hidden || !canvas.isConnected) return false;
      const page = canvas.closest(".page");
      return !page || page.classList.contains("active");
    }
    function frame(now) {
      if (stopped) return;
      if (!showing()) { last = now; setTimeout(() => requestAnimationFrame(frame), 250); return; }
      const dt = Math.min(0.1, (now - last) / 1000);
      last = now;
      const k = reduceMotion ? 1 : 1 - Math.exp(-dt / 0.06);
      shown.yaw = angleLerp(shown.yaw, target.yaw, k);
      shown.pitch += (target.pitch - shown.pitch) * k;
      shown.roll += (target.roll - shown.roll) * k;
      glow += ((running ? 1 : 0) - glow) * (1 - Math.exp(-dt / 0.35));
      draw(now / 1000, dt);
      requestAnimationFrame(frame);
    }

    function draw(t, dt) {
      if (!w || !h) return;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);
      const cx = w / 2, cy = h / 2 + 4;
      const R = Math.max(60, Math.min(w, h) * 0.39);

      // Guide rings.
      for (let i = 1; i <= 3; i++) {
        ctx.beginPath();
        ctx.arc(cx, cy, (R * i) / 3, 0, Math.PI * 2);
        ctx.strokeStyle = `rgba(255,255,255,${0.035 + 0.02 * (i === 3)})`;
        ctx.lineWidth = 1;
        ctx.setLineDash(i === 3 ? [] : [3, 6]);
        ctx.stroke();
      }
      ctx.setLineDash([]);
      // Spokes every 30 degrees.
      for (let a = 0; a < 360; a += 30) {
        const r = (a - 90) * Math.PI / 180;
        ctx.beginPath();
        ctx.moveTo(cx + Math.cos(r) * R * 0.18, cy + Math.sin(r) * R * 0.18);
        ctx.lineTo(cx + Math.cos(r) * R * 1.04, cy + Math.sin(r) * R * 1.04);
        ctx.strokeStyle = "rgba(255,255,255,0.025)";
        ctx.stroke();
      }

      // Where the head faces: a soft cone.
      const yawRad = shown.yaw * Math.PI / 180;
      const face = yawRad - Math.PI / 2;
      const cone = ctx.createRadialGradient(cx, cy, 0, cx, cy, R * 1.05);
      cone.addColorStop(0, `rgba(94,234,212,${0.18 * (0.35 + 0.65 * glow)})`);
      cone.addColorStop(1, "rgba(94,234,212,0)");
      ctx.beginPath();
      ctx.moveTo(cx, cy);
      ctx.arc(cx, cy, R * 1.05, face - 0.45, face + 0.45);
      ctx.closePath();
      ctx.fillStyle = cone;
      ctx.fill();

      // Speakers, fixed in the room.
      if (layout) {
        for (let i = 0; i < layout.names.length; i++) {
          const lvl = levels[i] || 0;
          if (layout.isLfe[i]) {
            drawSpeaker(cx, cy + R * 0.58, 11, "SUB", lvl, true, t);
            continue;
          }
          const a = (layout.azimuth[i] - 90) * Math.PI / 180;
          const x = cx + Math.cos(a) * R, y = cy + Math.sin(a) * R;
          // Sound travelling toward the head.
          if (running && !reduceMotion && lvl > 0.25 && (!lastWave[i] || t - lastWave[i] > 0.55 - lvl * 0.3)) {
            waves.push({ x: x + (cx - x) * 0.12, y: y + (cy - y) * 0.12, t0: t, lvl });
            lastWave[i] = t;
          }
          drawSpeaker(x, y, 15, layout.names[i], lvl, false, t);
        }
      }

      // Waves: dots gliding from each speaker to the centre.
      for (let i = waves.length - 1; i >= 0; i--) {
        const wv = waves[i];
        const p = (t - wv.t0) / 0.9;
        if (p >= 1) { waves.splice(i, 1); continue; }
        const e = 1 - Math.pow(1 - p, 2);
        const x = wv.x + (cx - wv.x) * e, y = wv.y + (cy - wv.y) * e;
        ctx.beginPath();
        ctx.arc(x, y, 2.2 + wv.lvl * 2, 0, Math.PI * 2);
        ctx.fillStyle = `rgba(96,165,250,${(1 - p) * 0.7 * wv.lvl})`;
        ctx.fill();
      }

      drawHead(cx, cy, R * 0.16, yawRad, t);
    }

    function drawSpeaker(x, y, r, name, lvl, lfe, t) {
      const on = glow;
      // Halo grows with level.
      if (lvl > 0.02 && on > 0.05) {
        const g = ctx.createRadialGradient(x, y, r * 0.4, x, y, r * (2.6 + lvl * 2));
        g.addColorStop(0, `rgba(94,234,212,${0.35 * lvl * on})`);
        g.addColorStop(1, "rgba(94,234,212,0)");
        ctx.fillStyle = g;
        ctx.beginPath();
        ctx.arc(x, y, r * (2.6 + lvl * 2), 0, Math.PI * 2);
        ctx.fill();
      }
      const breathe = on < 0.5 && !reduceMotion ? 0.5 + 0.5 * Math.sin(t * 1.6 + x * 0.05) : 1;
      ctx.beginPath();
      ctx.arc(x, y, r, 0, Math.PI * 2);
      const body = ctx.createLinearGradient(x - r, y - r, x + r, y + r);
      body.addColorStop(0, "#1b2029");
      body.addColorStop(1, "#0c0f14");
      ctx.fillStyle = body;
      ctx.fill();
      ctx.lineWidth = 1.5;
      const ring = ctx.createLinearGradient(x - r, y - r, x + r, y + r);
      ring.addColorStop(0, A1); ring.addColorStop(0.6, A2); ring.addColorStop(1, A3);
      ctx.strokeStyle = on > 0.05 ? ring : `rgba(255,255,255,${0.12 + 0.06 * breathe})`;
      ctx.globalAlpha = on > 0.05 ? 0.35 + 0.65 * Math.max(lvl, 0.25) * on : 1;
      ctx.stroke();
      ctx.globalAlpha = 1;
      ctx.fillStyle = on > 0.05 && lvl > 0.1 ? "#e8fffb" : "rgba(238,241,246,0.6)";
      ctx.font = `600 ${lfe ? 8 : 9.5}px "Segoe UI", system-ui, sans-serif`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(name, x, y + 0.5);
    }

    function drawHead(cx, cy, r, yawRad, t) {
      ctx.save();
      ctx.translate(cx, cy);
      ctx.rotate(yawRad);
      const tilt = 1 - Math.min(0.18, Math.abs(shown.pitch) / 300);
      // Glow under the head.
      const g = ctx.createRadialGradient(0, 0, r * 0.5, 0, 0, r * 2.4);
      g.addColorStop(0, `rgba(96,165,250,${0.25 * (0.3 + 0.7 * glow)})`);
      g.addColorStop(1, "rgba(96,165,250,0)");
      ctx.fillStyle = g;
      ctx.beginPath(); ctx.arc(0, 0, r * 2.4, 0, Math.PI * 2); ctx.fill();
      // Ears (the headphones).
      for (const side of [-1, 1]) {
        ctx.beginPath();
        ctx.ellipse(side * r * 1.02, r * 0.05, r * 0.28, r * 0.46, 0, 0, Math.PI * 2);
        ctx.fillStyle = "#151a22";
        ctx.fill();
        ctx.strokeStyle = glow > 0.05 ? A2 : "rgba(255,255,255,0.18)";
        ctx.lineWidth = 1.5;
        ctx.stroke();
      }
      // Headband.
      ctx.beginPath();
      ctx.arc(0, r * 0.05, r * 1.02, Math.PI * 1.05, Math.PI * 1.95, false);
      ctx.strokeStyle = glow > 0.05 ? "rgba(96,165,250,0.55)" : "rgba(255,255,255,0.12)";
      ctx.lineWidth = 3;
      ctx.stroke();
      // Head.
      ctx.beginPath();
      ctx.ellipse(0, 0, r * 0.86, r * tilt, 0, 0, Math.PI * 2);
      const head = ctx.createRadialGradient(-r * 0.3, -r * 0.4, r * 0.1, 0, 0, r);
      head.addColorStop(0, "#2a3140");
      head.addColorStop(1, "#11151c");
      ctx.fillStyle = head;
      ctx.fill();
      ctx.strokeStyle = "rgba(255,255,255,0.14)";
      ctx.lineWidth = 1;
      ctx.stroke();
      // Nose: which way is front.
      ctx.beginPath();
      ctx.moveTo(0, -r * tilt - r * 0.32);
      ctx.lineTo(r * 0.2, -r * tilt + r * 0.04);
      ctx.lineTo(-r * 0.2, -r * tilt + r * 0.04);
      ctx.closePath();
      ctx.fillStyle = tracked ? A1 : glow > 0.05 ? A2 : "rgba(255,255,255,0.35)";
      ctx.fill();
      ctx.restore();
    }

    resize();
    requestAnimationFrame(frame);
    return {
      setLayout,
      setStatus,
      destroy() { stopped = true; sizer.disconnect(); },
    };
  }

  const main = create(document.getElementById("stage"));
  return { setLayout: main.setLayout, setStatus: main.setStatus, create };
})();
