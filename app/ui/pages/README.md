# Feature pages (`app/ui/pages/`)

Feature pages are self-contained scripts that the app shell (`index.html`, `app.js`) loads
and shows. Each page builds its own DOM inside a container the shell gives it and talks to
the audio engine only through the `api` object described here. Plain HTML/CSS/JS, no
libraries, no network: everything must work under the app's CSP (`script-src 'self'`, so no
inline scripts and no `eval`).

| Page | Files | What it is |
| --- | --- | --- |
| `dashboard` | `dashboard.js`, `dashboard.css` | Overview: spatial audio, head, levels, delay, headphones |
| `speakers` | `speakers.js`, `speakers.css` | 3D speaker layout editor |
| `tracking` | `tracking.js`, `tracking.css` | Head tracking view, presets and options |
| `eq` | `eq.js`, `eq.css` | Soundstage EQ and processing chain |
| `mixer` | `mixer.js`, `mixer.css` | App mixer and groups |
| `room` | `room.js`, `room.css` | Room acoustics |
| `devices` | `devices.js`, `devices.css` | Headphone devices, feature table, battery alerts, presets |
| `hrtf` | `hrtf.js`, `hrtf.css` | HRTF / ear profile library |
| `calibration` | `calibration.js`, `calibration.css` | Headphone correction per model, ear profile listening test |
| `diagnostics` | `diagnostics.js`, `diagnostics.css` | Diagnostics, troubleshooting assistant, report |
| `profiles` | `profiles.js`, `profiles.css` | Configuration profiles |
| (preview) | `preview-data.js` | Made-up engine answers for the `speakers`, `eq`, `room`, `hrtf`, `devices` and `mixer` pages (the mixer's placement steps in both states; `?routes=none` for no spare device), the Calibration page's headphone correction (`?hpc=1` preloads a made-up correction), the Headphones page's capability states and the `fx`/`correction` answers while *Use Soundstage defaults* is on, browser preview only |

The `spatial`, `headphones` and `settings` pages stay in `index.html` / `app.js`. Shared helpers loaded by `index.html` before the pages: `ear-groups.js` (`window.EarGroups`), `hp-access.js` (`window.HpAccess`), `use-defaults.js` (`window.UseDefaults`: the *Use Soundstage defaults* summary, page notes and a `banner(api, page)` the EQ, Room and HRTF pages show while the defaults play) and `output-notice.js` (`window.OutputNotice`: the Windows output notice's text, its `banner(api)` on the Dashboard and Spatial audio pages and the toast with *Switch back* and *Keep*). A page
whose files are missing from the build is left out of the sidebar
([docs/user-interface.md](../../../docs/user-interface.md#sections)).

## Contract

### Registering

```js
window.SoundstagePages = window.SoundstagePages || {};
window.SoundstagePages["<name>"] = {
  title: "…",                 // shown by the shell (navigation, window title)
  search: [ … ],              // entries for the shell's settings search (below)
  mount(el, api) { … },       // build the page inside `el`
  unmount() { … },            // stop everything and remove the DOM
};
```

- `el` is an empty `<div class="page-body">` that the shell owns. The page appends its own
  root element (`<div class="pg-<name>">`) and removes it in `unmount`.
- `mount` may be called again after `unmount`. The pages here also tolerate a second
  `mount` without `unmount` (they tear down the first one).
- No element ids: pages use classes and element references, so two pages (or the shell)
  can never clash, and `tools/check-ui.py` has nothing to resolve for them.

### `api`

| Member | Meaning |
| --- | --- |
| `send(msg)` | Fire-and-forget command (protocol 1). |
| `request(cmd, args, timeoutMs)` | Command with a request id. Resolves with the reply's `result`; rejects with an `Error` whose `.code` is the engine's error code (`invalid_argument`, `unknown_command`, …), `timeout`, `engine_down` or `send_failed`. Same semantics as `Bridge.request` (docs/protocol.md). |
| `on(type, fn)` | Subscribes to an engine event by its protocol name (`state`, `status`, `fx`, `spectrum`, `spatial.layout`, `hrtf.list`, …). Returns an unsubscribe function. |
| `state()` | The latest `state` event data, or `null`. |
| `toast(message, kind, opts)` | Shows a toast; `kind` is `""`, `"ok"`, `"warn"` or `"error"`. `opts` (optional): `{key, actions: [{label, onclick, primary}], sticky}`. |
| `dismissToast(key)` | Takes down the toast shown with that key. |
| `t.debounce(fn, ms)` | Debounce helper (the pages here use their own, which can also be flushed). |

### Rules every page follows

- **Unsubscribe** every `api.on` in `unmount`, clear timers, cancel `requestAnimationFrame`,
  disconnect observers.
- **Pause** drawing while unmounted or while `document.hidden` (they listen for
  `visibilitychange`); loops redraw only when something changed.
- **Real data only.** Values come from the engine's replies and events. With no data the
  page says so ("Waiting for the audio engine…", "no audio", "–"). Illustrations computed
  from settings are labelled as such (the room page's echogram). Measured values are
  labelled measured, approximate ones approximate (loudness).
- **Engine first.** A page shows what the engine confirmed: edits are sent, and the
  controls and pictures follow the reply. While an edit is in flight the page may draw
  the value it is about to send (a band node, a ghost speaker), never as confirmed.
- **Classic engine:** these four features exist only in the Rust engine. A page shows a
  banner when `state().engine === "classic"` or a request fails with `unknown_command`.
- **Accessibility:** labelled controls (`aria-label` / `<label>`), keyboard operation of
  the canvases (documented in each canvas's `aria-label`), visible focus, and
  `prefers-reduced-motion` respected (animations eased instantly, shadows off).
- **Styling:** reuse `styles.css` tokens and classes (`.card`, `.card-head`, `.btn`,
  `.slider` with `--p`, `.switch`, `.row`, `.segmented`, `.value-pill`, `.pill-soft`,
  `.banner`, `.modal-backdrop`/`.modal` for confirmations). Page CSS lives in
  `pages/<name>.css`, every rule scoped under `.pg-<name>`. Element styles are set only
  through the CSSOM (`el.style.setProperty`), never through `style` attributes.
- **Confirmations** for destructive or global actions (delete preset, reset all, remove a
  profile, clear an impulse response) use an in-page modal built from the shell's
  `.modal` classes (no `window.confirm`).

### Search entries

```js
search: [{ label: "Room presets", keywords: ["reverb", "cinema"], anchor: "room-presets" }]
```

`label` is what the search shows, `keywords` are extra words to match, and `anchor`
names an element inside the page marked `data-search="<anchor>"`, so the shell can mount the
page and scroll to it (`el.querySelector('[data-search="room-presets"]')`).

## Loading (for the shell)

```html
<link rel="stylesheet" href="pages/speakers.css"> <!-- and eq.css, room.css, hrtf.css -->
<script src="bridge.js"></script>
<script src="pages/preview-data.js"></script>     <!-- after bridge.js, before the pages -->
<script src="pages/speakers.js"></script>          <!-- and eq.js, room.js, hrtf.js -->
```

### Event forwarding the pages rely on

The pages use replies for everything they ask for, so they work even when the shell
forwards only `state`, `status` and `profiles`. Two things need more:

| Event | Used by | Without it |
| --- | --- | --- |
| `spectrum` | eq: analyser behind the curve, live gain-reduction / loudness / clip meters | The page says the spectrum is waiting for audio and shows meters only from `fx` replies. |
| `fx`, `spatial.layout`, `spatial.error`, `hrtf.list`, `hrtf.preview` | Changes made by someone else (another page, a profile applied) | The pages refresh on `state` / `profiles` changes instead. |

The Tauri shell (`app/src-tauri/src/engine.rs`) currently forwards only fixed event
types; for the analyser it must forward `spectrum` (about 15 Hz while on).

### Browser preview hooks (for `bridge.js`)

`preview-data.js` registers only when `window.Bridge.preview === true` and
`window.Bridge.previewResponders` exists. It expects:

- `Bridge.previewResponders[cmd] = (args) => result`: in preview mode, `Bridge.request(cmd,
  args)` calls the responder (after the command name check) and resolves with what it
  returns (or the Promise it returns). A responder refuses by throwing an `Error` with a
  `.code` (for example `unsupported`), which `request` should reject with.
- `Bridge.previewEmit(type, data)`: delivers a made-up event to `on(type)` subscribers
  (used for `spectrum` while the analyser is on, and `spatial.layout`).

The `profiles` page's preview answers, automatic switching (`profile.autoGet`,
`profile.autoSet`) included, live in `bridge.js` next to its in-memory profiles.

Preview answers are invented (the EQ curve there is computed in JavaScript; file imports
and exports answer "Not available in the browser preview"). Every page shows a "Preview"
badge in preview mode.

## Engine dependencies

All names below were checked against the engine code (`engine/src/service/app.rs`,
`engine/src/service/app/spatial_cmds.rs`, `engine/src/dsp/fx/control.rs`,
`engine/src/dsp/layouts.rs`, `engine/src/dsp/hrtf_library.rs`, `engine/src/dsp/room.rs`).

### speakers

| Command | Arguments sent | Reply used |
| --- | --- | --- |
| `spatial.getLayout` | none | The `spatial.layout` data (`preset`, `speakers`, flags, `presets`, `channels`, `referenceDistance`, `distanceRange`, `gainRange`, `mapping`, `speakerTest`). |
| `spatial.setLayout` | `preset` alone (a preset's standard speakers); `preset` + `speakers` (camelCase `channel`, `azimuth`, `elevation`, `distance`, `gainDb`, `mute`, `solo`); or one of `airAbsorption`, `nearField`, `propagationDelay` | The new layout, as above; the view is redrawn from it. |
| `spatial.testSpeaker` | `channel` | The layout (its `speakerTest` says which speaker plays). Refusals ("muted, not soloed or not in this layout") are shown as a toast. |

Events: `status` (`running`, `tracked`, `yaw`, `pitch`, `roll`, `peaks`), `state`
(`spatial.speakerTest`, `spatial.preset`, `layout.names` to map `peaks` when the layout has
no `mapping`), `spatial.layout`, `spatial.error`, `profiles`.

Behaviour:

- **Auto** shows the positions the engine uses for the capture device (`mapping`, else the
  state's `layout`); its `speakers` are only gain/mute/solo/distance adjustments. Moving a
  speaker of Auto sends a **Custom** layout built from those positions. The engine itself
  turns a preset whose speakers moved into Custom.
- Edits are debounced (90 ms) and flushed when a drag ends; positions not yet confirmed
  are drawn as dashed ghosts at the confirmed place.
- `peaks` are matched to speakers by channel name through `mapping` (or `state.layout`)
  and shown as a glow (-54 to 0 dBFS); they decay between status updates.
- **Named layouts are stored in `localStorage`** (`soundstage.speakerLayouts.v1`), not as
  engine profiles: an engine profile is a snapshot of all settings, so applying one would
  also change the EQ, room, ear profile and so on, while a saved speaker layout should
  change only the layout. The active layout itself is persisted by the engine
  (`Spatial` in settings.json) and is part of every engine profile.
- Keyboard: Tab to a speaker chip; Left/Right azimuth (5°, Shift 1°), Up/Down distance
  (0.25 m, Shift 0.05 m), Page Up/Down elevation, M mute, S solo, T test. The canvas takes
  the same keys for the selected speaker. Mouse: drag a speaker on its horizontal plane,
  Shift-drag for height, drag empty space to turn the view, wheel to zoom, double-click
  to reset the view.

### eq

| Command | Arguments sent | Reply used |
| --- | --- | --- |
| `fx.get` | none | The `fx` data (below). |
| `fx.set` | `config`: partial camelCase processing config, e.g. `{eq: {bands: […], preset: "Custom"}}`, `{compressor: {thresholdDb: -24}}`, `{widthPercent: 120}`; `{eq: {preset: "Vocal"}}` alone loads a preset | `fx` data |
| `fx.savePreset`, `fx.deletePreset` | `name` | `fx` data |
| `fx.import`, `fx.export` | `path` (absolute, `.json`) | `fx` data |
| `fx.reset` | none (after a confirmation) | `fx` data |
| `fx.audition` | `on`, `gains`, `music`: *Find your EQ* (`eq-finder.js`, loaded by `index.html`) | none |
| `fx.spectrum` | `on`: true on mount and when the window becomes visible, false when hidden and on unmount | `fx` data |

`fx` data fields used: `config` (`enabled`, `eq` {`enabled`, `mode`, `preset`, `bands`
[`enabled`, `kind`, `freq`, `gainDb`, `q`], `graphicGains`, `preampDb`, `autoPreamp`},
`bass`, `crossfeed`, `widthPercent`, `balance`, `mono`, `loudness`, `compressor`,
`limiter`), `builtinPresets`, `userPresets`, `graphicFreqs`, `eqCurve` {`freqs`, `db`,
`autoPreampDb`}, `running`, `meters` {`compressorGrDb`, `limiterGrDb`, `safetyGrDb`,
`agcGainDb`, `inputLufs`, `outputLufs`, `clipEvents`, `addedLatencyMs`}, `spectrumFreqs`.
Events: `spectrum` {`sampleRate`, `db`, `meters`}, `fx`, `state`, `profiles`.

Behaviour:

- The drawn curve is always the engine's `eqCurve` (designed response including the
  preamp, at 48 kHz). Band nodes show the band settings; while dragging, the node shows
  the value being sent and the curve follows the reply (70 ms debounce).
- Any band or graphic edit sends `preset: "Custom"` with the band data, so the preset
  menu never names a preset the bands no longer match.
- The spectrum is the chain's measured output on its own dBFS scale (-100 to 0), behind
  the curve; it is hidden when no frame arrived for 1.5 s.
- `fx.spectrum` is one switch for the whole app: turning it off on unmount also stops it
  for any other page that wanted it.

### room

| Command | Arguments sent | Reply used |
| --- | --- | --- |
| `room.get` | none | `fx` data (`room` part) |
| `room.set` | `config`: `{preset: "Cinema"}` alone to switch preset; `{preset: "Custom", rt60S: 2}` when a control of a named preset is changed; `{irEnabled: bool}` | `fx` data |
| `room.compare` | `on` (turned off again on unmount if this page turned it on) | `fx` data |
| `room.importIr` | `path` (absolute WAV) | `fx` data; refusals are shown under the path |
| `room.clearIr` | none (after a confirmation) | `fx` data |
| `setSetting` | `key: "roomPercent"`, `value` 0 to 100 (the Classic room amount) | `{key}`; the new value arrives in `state` |

`room` fields used: `config` (`preset`, `sizeM`, `earlyLevelDb`, `reflectionIntensity`,
`rt60S`, `wet`, `damping`, `absorption`, `stereoWidth`, `distanceM`, `irEnabled`,
`irPath`), `presets`, `mode`, `compare`, `builtinRoomActive`, `ir` {`name`, `path`,
`channels`, `seconds`, `sampleRate`}, `irError`.

Behaviour: changing a control of a named preset (or of Classic / Neutral) switches to
**Custom** with that preset's values plus the change, so what plays matches the controls.
**Classic** is the renderer's built-in room at `RoomPercent` (the same value as the Spatial
page's room slider). The echogram mirrors `dsp/room.rs` (`image_taps`, `mix_gains`, RT60
decay, damping) and is labelled an illustration, not a measurement.

### hrtf

| Command | Arguments sent | Reply used |
| --- | --- | --- |
| `hrtf.list` | none | `profiles` (`id`, `name`, `source`, `dataset`, `subject`, `licence`, `sourceUrl`, `attribution`, `sampleRate`, `rings`, `directions`, `taps`, `version`, `formatVersion`, `sha256`, `origin`), `selected`, `userFolder`, `liveSwitches` |
| `setSetting` | `key: "earProfile"`, `value: id` | `{key}` |
| `hrtf.preview` | `profileId`, optional `stop: true` | `{playing, id}` |
| `hrtf.validate` | `path` (absolute `.hrir`, or `.sofa` with the `hrtf.sofaImport` capability; 2-minute timeout for SOFA) | `{ok, path, pack: {sampleRate, taps, rings, directions, minElevation, maxElevation, formatVersion, sha256}}`, plus `sofa` (what the file states and `suggested` metadata) for a SOFA file; refusal message shown |
| `hrtf.import` | `path`, optional `name`, `dataset`, `subject`, `licence`, `sourceUrl`, `attribution`, `select` (for a SOFA file every field is sent, empty ones too) | the list (as `hrtf.list`) plus `profile` (and `sofa`) |
| `hrtf.export` | `profileId`, `path` (absolute `.hrir`), `overwrite` | `{ok, id, path, profile}` |
| `hrtf.remove` | `profileId` (user profiles only, after a confirmation) | the list |

Events: `hrtf.list`, `hrtf.preview`, `state` (`settings.earProfile`, `testing`).

Behaviour: import is enabled only after the same path validated. For a SOFA file the card
shows a moving bar while the engine converts it, then what the file states, and fills the
empty metadata fields from the file's suggestions ([user-interface.md](../../../docs/user-interface.md#hrtf-library-importing-a-sofa-file)). `hrtf.preview` switches
the ear profile in use (the engine saves it) and plays the test sound; the page says so
and offers to go back to the profile used before the preview.

### Engine changes made for these pages

Small, additive (see `engine/src/service/app/spatial_cmds.rs`, `app.rs` `finish_request`,
`protocol.rs`):

- `spatial.getLayout`, `spatial.setLayout` and `spatial.testSpeaker` replies carry the
  `spatial.layout` data (a superset of the earlier reply, `state.spatial`).
- `hrtf.list`, `hrtf.import`, `hrtf.remove` replies add the `hrtf.list` data to their
  earlier `earProfile` / `earProfiles`; `hrtf.validate`, `hrtf.import` and `hrtf.export`
  replies also carry the fields of the event they emitted (`pack`, `profile`, `path`, …).
  Before, the window could only get these from events the shell does not forward.
- `hrtf.export`, `hrtf.remove` and `hrtf.preview` read the profile from **`profileId`**
  first, then `id`. They have always called it `id`, which protocol 2 also uses as the
  request id, so a request (`Bridge.request`) could not name a profile: the bridge's id
  `ui-N` replaced it. Protocol-1 senders (`{"cmd":"hrtf.remove","id":"user-x"}`) work as
  before.
- New capability strings: `spatial.layoutReply`, `hrtf.libraryReply`, `hrtf.sofaImport`
  (`hrtf.validate` and `hrtf.import` take a `.sofa` path).

## Known limitations

- Nothing here has been tried with real Windows audio or headphones; the pages were
  exercised against the Rust engine on Linux (no audio devices, so no live peaks,
  spectrum or meters) and against the preview data.
- File paths are typed (absolute paths): the app has no file dialog plugin.
- The EQ analyser and live meters need the shell to forward `spectrum` events.
- `fx.spectrum` is a single app-wide switch (see eq above).
- Saved speaker layouts live in the app's web storage on this PC and are not part of
  engine profiles or exported settings.
