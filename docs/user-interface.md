# User interface

The Soundstage window is a Tauri 2 app: a Rust shell (`app/src-tauri`) around a plain
HTML/CSS/JavaScript page (`app/ui`). The shell starts the audio engine, relays its events
to the page and owns the tray, the system-wide shortcuts and the few files the window may
write. This page describes the window as the user sees it and how it is put together.

Status: implemented and checked with the static checks and a scripted run of the browser
preview. The interface (as of 0.9.0 and the unreleased changes after it) has **not yet been
tested by the project in the real app on Windows** with real devices or headphones.

## Sections

The sidebar groups the sections. A section whose page module is missing from the build is
left out of the sidebar, never shown empty.

| Group | Section | Page | Notes |
|---|---|---|---|
| Listen | Dashboard | `pages/dashboard.js` | The opening section when present |
| | Spatial audio | built in (`index.html`, `app.js`) | Links to the sections that refine it |
| | 3D speakers | `pages/speakers.js` | |
| | Head tracking | `pages/tracking.js` | |
| Sound | Soundstage EQ | `pages/eq.js` | Soundstage's own processing, separate from the headphones' EQ |
| | App mixer | `pages/mixer.js` | |
| | Room acoustics | `pages/room.js` | |
| Hardware | Headphones | built in | The headphones' own controls; controls not verified on the connected model are greyed out (below) |
| | Devices | `pages/devices.js` | |
| | HRTF library | `pages/hrtf.js` | Imports .hrir packs and SOFA files (below) |
| | Calibration | `pages/calibration.js` | Headphone correction per model (below), then the ear profile listening test |
| System | Diagnostics | `pages/diagnostics.js` | Includes the troubleshooting assistant |
| | Profiles | `pages/profiles.js` | |
| | Settings | built in | Includes the shortcut editor |

The sidebar scrolls when it does not fit, and collapses to icons on windows narrower than
1040 px (the minimum window is 860 x 560; at 125% or 150% display scaling the window is
narrower in page pixels, so it collapses sooner). The menu button at the top left collapses or
expands it by hand; that choice is remembered on this PC, and choosing the size the window
would pick anyway goes back to automatic. Collapsed items show their name as a tooltip.

**Settings > Sections** turns the App mixer, Room acoustics, HRTF library and Calibration
tabs off or on. A tab that is off leaves the sidebar, the Spatial audio page's links and the
search; its settings are kept and still apply to the sound. The choice is remembered on this
PC (not in `settings.json`, so not in profiles). A link to a section that is off says where to
turn it on.

### Notes about what is playing

- The Soundstage EQ page says why the EQ cannot be heard: spatial audio off, Direct compare
  on, processing or EQ off, or an EQ that is flat.
- The Signal card on the Spatial audio page says **Stereo source** when the capture device is
  set to surround but only the front left and right channels have had sound for 5 seconds.

### Delay figure

The Dashboard's **Engine delay** tile and the Spatial audio page's **Delay added** and
**Delay** values show `status.latencyMs`: everything Soundstage adds, including the
processing chain and the renderer. Hovering (or focusing) one shows its parts from
`status.latency`, for example "Captured packet 10 ms + queue 8 ms + Windows buffer 10 ms +
processing 2.2 ms + renderer 5.7 ms = 36 ms. Bluetooth delay is not included: Windows does
not report it." With an engine that sends only `latencyMs` the tooltip says what the figure
covers without the parts. The Diagnostics page's Latency card lists every part with its
measured / estimated / computed label.

### App mixer placement steps

When **Spatialise separately** is turned on for an app on the App mixer page, a panel opens
under the app's row: **Hear it only at its own position**. The app is now captured on its
own but still plays to the capture device, so it would be heard twice; the panel says so in
two sentences, then:

- **Which device**: the device to pick, from the engine's `outputs` list: a virtual device
  that is neither the capture device nor the headphones, preferably one no other app plays
  to (other separated apps don't count). One that other apps use is suggested with a
  warning. With none, the panel says so and names virtual devices to add (not the kind
  already captured), and lists real outputs only "if nothing is plugged in". Real outputs
  are never suggested: they may be speakers someone hears.
- **Open Windows volume mixer** (Settings, System, Sound, Volume mixer; the shell's
  `open_sound_settings("appsVolume")`) and four numbered steps: open it, find the app under
  Apps, set its Output device to the suggested device, come back.
- A live line from the app's `mainMix` field: "Still heard in the main mix" (or "Still heard
  twice" when it plays straight to the headphones), "Done: only heard at its own position"
  (or, with spatial audio off, that it no longer plays into the main mix), or, when the app
  is silent, that it confirms once the app plays. After "Done" has shown for three seconds
  the panel closes by itself. Opened by hand while it is already done, it stays open.
- A tip for apps that switch only after playback restarts, and how to undo (Output device
  back to Default).

**Close** hides the panel; nothing is blocked. The row's **Placement steps** button reopens
it while the app is separated, and the row's warning ("…heard twice…") offers **Show me
how** while the app is still heard in the main mix. With an engine that sends no `mainMix`,
the panel reads the routing code instead. The browser preview shows both states (Forza
Horizon 5 still heard, Spotify done); turning separation on for Discord and pressing **Open
Windows volume mixer** pretends that the app was moved four seconds later. `?routes=none`
previews the case with no spare device.

## Keyboard

| Keys | Where | Does |
|---|---|---|
| Ctrl+K (or Ctrl+F) | anywhere in the window | Search settings and sections |
| Ctrl+1 to Ctrl+9 | anywhere in the window | Open the first nine sections, in sidebar order |
| Up, Down, Home, End | sidebar | Move between sections; Enter or Space opens one |
| Up, Down, Enter, Esc | search box | Pick a result, open it, close the list |
| Esc | dialogs, setup guide, shortcut editor | Cancel |
| Ctrl+Alt+S / R / N | any app (system-wide) | Spatial audio on/off, recentre, noise cancelling or ambient; changeable, see below |

Sections that are not showing are hidden from the keyboard (they keep their state but Tab
never lands in them). Every control has a visible focus ring, and the interface follows
Windows' "reduce animations" setting (`prefers-reduced-motion`).

## Search

The search box in the title bar finds sections and settings. It indexes the built-in pages
(every card heading, setting name and field label, with the setting's description as
keywords) and the `search` list each page module exports. Choosing a result opens its
section, scrolls to the setting, highlights it briefly and moves the keyboard focus to its
first control. Settings that are hidden (for example a headphone feature the connected
model lacks) are left out of the results.

## Engine connection

The engine is a separate process. A pill in the title bar shows when the window is
**connecting** to it (before its first state), when it is **restarting** (the shell's
`down` event with `final: false`) and when it has **stopped** for good (`final: true`,
after five restarts in ten minutes). The status chip at the foot of the sidebar says the
same. Errors from the engine and the shell appear as toasts; error toasts stay longer and
have a close button, and the same message is not stacked twice. A toast can also carry
buttons and stay until it is answered or closed (`Shell.toast(message, kind, {key,
actions, sticky})`, taken down with `Shell.dismissToast(key)`); the Windows output notice
below uses this.

## Windows output notice

While spatial audio is on and **Switch the Windows output for me** has made the virtual
device the Windows output, another program (or the user, in Windows sound settings) may
move the Windows output elsewhere, and apps then bypass Soundstage. Once the new output has
stayed about 1.5 s (so a device reconnecting shows nothing), the engine reports it and the
window shows:

- a toast that stays until answered: "Windows now plays to “<device>”, so Soundstage isn't
  processing it." with **Switch back** and **Keep <device>** (a long name is shortened on
  the button only);
- the same as a banner at the top of the Dashboard and Spatial audio pages, for as long as
  it applies (also after the window is reopened).

When Windows plays straight to the headphones, the text says so ("you hear apps without
spatial audio") and the second button reads **Keep without spatial audio**. Nothing is
switched without a press. **Switch back** sends `output.switchBack`; **Keep** sends
`output.keep`, after which Soundstage does not ask about that output again until spatial
audio is turned off and on or the output changes again. The notice goes when Windows is
back on the virtual device, when spatial audio is turned off, or after either button, and
a short toast confirms the choice. Both engines have it (capability `output.switchBack`);
an engine without it sends no `state.outputNotice` and nothing shows. Protocol:
[protocol.md](protocol.md#windows-output-notice); the shared code is
`app/ui/output-notice.js`.

## Updates

When the engine reports a newer release (`state.update`, if **Check for updates** is on),
a pill appears in the title bar. Its label and its action depend on the shell's update mode
(`update_mode` in `lib.rs`, decided in `updates.rs`):

| Mode | When | Pill | Click |
|---|---|---|---|
| auto | Installed copy whose build has the release signing public key | Update to vX.Y.Z | Checks `latest.json`, asks to confirm, then downloads, checks the signature, installs and restarts |
| portable | No `uninstall.exe` next to `Soundstage.exe` (the portable zip) | Download vX.Y.Z | Opens the release page |
| manual | No public key in `tauri.conf.json` | Update available · vX.Y.Z | Opens the release page |

During an update the pill shows "Checking…", then "Downloading update · 42%" with a fill
(`app://update` progress events), then "Installing · Soundstage will restart". Settings >
General > **Update Soundstage** shows the same state. In auto mode its button checks on
demand (**Check now**, which also works with Check for updates off) or installs
(**Update and restart**). In the other modes it opens the release page. If anything fails
(no signed update on the release, network, signature), a dialog explains why and offers
the release page. The installer opens the new version afterwards, with the window shown
even when Soundstage had started in the tray.

## Headphones that are not Sony

When the `headphones` event names connected headphones that are not a supported Sony model
(`audioOnly`), the pages say what works instead of asking for a Sony headset
(`HpAccess.audioOnlyName`, `noTracker` and the shared texts in `hp-access.js`):

- **Headphones**: "… is connected for sound", what works, what needs a supported Sony model,
  and a button to Spatial audio. No headset controls.
- **Devices**: the name and the same text; the feature table, battery alerts and presets,
  which describe a Sony headset, are not shown.
- **Dashboard**, **Spatial audio** and **Head tracking**: head tracking shows as not available,
  without the *Fix tracker* banner, and Recentre is off. If a tracker does stream, it shows
  as usual.
- **Diagnostics**: information, not a warning.

On every engine, the head tracking gauges show angles only while tracker data arrives. The
headphones selectors (Spatial audio page and setup guide) list headphones first and virtual
devices last (`devices[].kind`), and a line under the first says when the output in use is a
speaker. An engine that sends neither field gives the pages as they were.

## Headphones page and unverified controls

The Headphones page shows each control according to the connected model's capability table
(the Rust engine's `devices` event; `hp-access.js` decides, `app.js` applies it):

| Capability | Control |
|---|---|
| Supported | Shown as before |
| Not verified, *Allow unverified controls* off | Greyed out: disabled with `aria-disabled`, and a hint under it ("Not verified on the WH-1000XM5, so Soundstage does not send it.") with a button, **Allow unverified controls on the Devices page**, that opens the Devices page. The disabled control is described by the hint; Tab reaches the button, which shows the full reason as a tooltip |
| Not verified, allowed | Shown with a small "not verified" mark (focusable, the reason as its tooltip) |
| Not supported | Hidden |

Without the table (classic engine, engine not ready, model not identified) every control
behaves as before. The table arrives with every headphones change; the page asks for it
(`devices.list`) when it opens if it has not come yet, and forgets it when the engine stops
or a different engine starts. The engines refuse such a control anyway, with an error toast
(code `unverified_control`).

Actions that cannot be undone ask first, in one dialog: powering off the headphones,
deleting a profile, saving the current settings over a profile, resetting the shortcuts or
the head-tracking options, replacing an existing file on export or import.

## Use Soundstage defaults

The Spatial audio page's **Sound** card starts with *Use Soundstage defaults*: one switch
that plays the sound a fresh install has (the default ear profile, room and tone match, a
fresh Soundstage processing chain with the EQ off, no headphone correction) while every
choice you made stays saved. Its line lists what it covers for the engine that runs (the
classic engine covers the ear profile, room and tone match only). While it is on:

- the Sound card says the defaults are playing and that the settings below are your own,
  kept for later; they stay editable and changes are saved, not played;
- the Soundstage EQ, Room acoustics and HRTF library pages show a note at the top with a
  *Use my settings* button that switches the defaults off;
- the Calibration page has the same switch as its first card, and the headphone correction
  card says the correction is kept but not applied.

Switching it off plays everything you had, including what you changed in the meantime.
Each part also has its own control: under the ear profile picker, *Use the default (KEMAR
dummy head (MIT))* picks the default profile and then turns into *Back to <your profile>*;
the EQ page keeps its *Processing* and *EQ* switches; the headphone correction keeps its
on/off switch and the *None* model. A profile you apply never switches the defaults off
(the switch is not part of a profile). The switch is shared by both engines through
`UseDefaults` in settings.json ([configuration.md](configuration.md#use-soundstage-defaults));
an engine without it (`state.useDefaults` absent) shows no switch. The shared code is
`app/ui/use-defaults.js`.

## HRTF library: importing a SOFA file

The *Import a profile* card takes the absolute path of a `.hrir` pack or a `.sofa` file
(SimpleFreeFieldHRIR). **Validate** asks the engine to read it (`hrtf.validate`); for a
SOFA file the engine converts it the way the bundled profiles are made, which can take a
few seconds, so the card shows a moving bar and "Reading and converting the SOFA file…"
(the request waits up to 2 minutes instead of 15 seconds), and Validate and Import are
disabled meanwhile. The result lists what the file states (convention and version, title,
measurement rate, directions and distance, response length, position type, the licence it
states or "None stated in the file", organization, database and subject) above the
converted pack's facts, or the engine's error message, which names what is unsupported.

The file's own attributes fill the empty metadata fields (name, dataset, subject, licence,
attribution) for the user to edit; anything already typed is kept, and a line says which
came from the file and, when it states no licence, to check where it came from before
sharing. The licence field is never filled with anything the file does not state.
**Import** (`hrtf.import`) then converts again and installs the profile; for a SOFA file
every field is sent, empty ones too, so a field the user cleared stays empty (the engine
fills only absent fields from the file).

When the running engine lacks the `hrtf.sofaImport` capability, the card's hint says that
it imports packs only, and a `.sofa` path is refused before anything is sent. The pure
helpers (`sourceKind`, `sofaRows`, `fillFromSofa`, `importArgs`) are tested by
`tools/test-ui-pages.js`. In the browser preview a `.sofa` path is "converted" after a
short wait with made-up facts (a path containing `bad` or `broken` shows a refusal),
importing adds a user profile to the preview's list, and it can be removed again; `.hrir`
packs cannot be read there.

## Calibration page: headphone model

After the *Use Soundstage defaults* card (above), the Calibration page shows the headphone
correction ([calibration.md](calibration.md#headphone-correction)):

- **Model in use**: *Automatic* names what was detected and where (the Windows output
  device or the connected headphones), or says nothing supported was found; or one of the
  WH-1000XM6, WH-1000XM5, WH-1000XM4 chosen by hand; or *None*. A hand choice is
  remembered until *Automatic* is chosen again.
- **No shareable measurement for this model**: shown for every model, because none is built
  in; it names the published measurements that were found (by who measured them) and why
  none can be included.
- With a correction imported: an on/off switch, what the file holds (format, filters or
  graphic points and the fit error, the preamp actually applied and why it differs from the
  file's, the measured mode, the source, when it was imported), its curve (20 Hz to 20 kHz,
  plus and minus 12 dB, the stage's preamp included), **Quick A/B** (*A: corrected* /
  *B: without*, a 20 ms crossfade, not saved, switched back to A when leaving the page) and
  *Measured in* to record the source's noise control mode.
- **Notes** (amber) for what does not match or cannot be checked: mode not stated, cable
  measurement, a different noise control mode on the connected headphones, a mode that
  cannot be read on this model, the headphones' own EQ not flat, processing switched off,
  Soundstage defaults on (the correction is kept, not applied).
- **Import**: the absolute path of a `.txt` correction file, the mode it was measured in
  and where it came from (optional). The page checks the path first; the engine checks the
  file line by line and its refusal (with the line number) is shown under the field.
  *Remove* deletes the model's correction. A link opens the Soundstage EQ for adjusting by
  hand.
- With the classic engine (or an engine without `calibration.headphoneCorrection`) the card
  says the correction needs the new engine, and that saved corrections are kept.

The listening test below works as before.

## First-run setup guide

Shown once, when the engine reports no headphones or no capture device chosen
(`state.outputId` or `state.sourceId` empty). Four short steps:

1. What Soundstage does, in three lines.
2. The virtual playback device: why it is needed (Windows cannot hand all its sound to an
   app), which ones work (Virtual Audio Driver, Steam Streaming Speakers, other virtual
   devices with a shared-mode format), surround set-up, and whether the engine found one
   (`state.noVirtualDevice`), with a button to look again.
3. Choose the headphones and the device to capture, from the engine's device list; the
   choices are sent at once (`selectOutput`, `selectSource`), with the engine's hint and
   whether the headphone controls are connected, or that they need a supported Sony model.
4. Ready: the user's own shortcuts, what "Switch the Windows output for me" does, and a
   button to turn spatial audio on.

Skip or Finish is remembered on this PC (`localStorage`); Settings > Setup guide opens it
again. The text follows [installation.md](installation.md) in plain words.

## Shortcuts

Settings > Keyboard shortcuts lists the three system-wide shortcuts. **Change** opens a
field: hold the modifiers and press the key, or type the combination (`Ctrl+Alt+S`);
Enter saves, Esc cancels. **Reset** (asked first) puts back Ctrl+Alt+S, R and N.

Rules, checked as you type and again by the shell (`app/src-tauri/src/shortcuts.rs`):

- two modifiers, at least one of them Ctrl, Alt or Win: a system-wide shortcut works in
  every app, so `Ctrl+C` or `Alt+F` alone would take copy or a menu away from them;
- a letter, a digit, F1 to F24 or a named key (Space, Insert, Delete, Home, End, PageUp,
  PageDown, arrows, and the punctuation keys);
- not a combination Windows keeps (Ctrl+Alt+Delete, Alt+F4, Alt+Space, Win+L,
  Shift+Win+S, Ctrl+Win+D and a few more);
- no two actions share a shortcut.

The shell registers a changed shortcut at once. If Windows refuses it because another app
holds it, nothing changes and the error names the shortcut; one that was already taken
before (shown as **In use**) does not block the others. The shortcuts are kept in the
shell's own file, `shortcuts.json` in the app's config folder
(`%AppData%\io.github.nithishramamourthy.soundstage\shortcuts.json`), not in the engine's
settings: they belong to the window shell, work the same with either engine and need no
engine protocol. A missing file means the defaults; a damaged one also gives the defaults,
and Settings says why. The engine's `Hotkeys` setting still switches them all on or off.

A shortcut that is registered also fires while the Soundstage window has the focus, so to
move a shortcut from one action to another, type it rather than press it.

## Troubleshooting assistant (Diagnostics)

The Diagnostics section opens with a troubleshooting card built only from what the engine
reports. Each topic shows its worst finding first, with buttons for the fix where one
exists:

| Topic | Looks at |
|---|---|
| Engine start | the shell's `down` events, `state.engine` against the Engine setting (classic engine took over), `health.pendingCommands` and `health.lastError`, `state.engineState` |
| No audio | headphones and capture device chosen, `state.noVirtualDevice`, the devices' Windows state (`diagnostics.devices`), spatial audio on but not running, reconnecting (`diagnostics.recovery`), silence on the input while running (`status.inputDb`) and whether Windows' default output is the capture device (`diagnostics.devices.windowsDefaultId`) |
| Dropouts | `session.counters` (underruns, overruns, dropped frames, discontinuities), underruns in the last 10 s (from `status.underruns`), renderer CPU share |
| Latency | `session.latency.totalMs` (or `engineMs` from older engines), how much the processing chain and the renderer add (`processingMs`, `renderMs`, with the setting that causes it), queue growth after dropouts (`session.buffering`); Bluetooth latency is unavailable |
| Head tracking | the Tracking setting, `state.trackerMissing` (Fix tracker), headphones without a tracker (`headphones.audioOnly`), the tracker state machine, jitter and rejected samples from `tracking.measured` |
| Headphones and Bluetooth | the `headphones` event: connected, battery, codec as reported |
| Channels | `state.layout`, `state.canSetUpSurround` (Set up surround), the output device's channel count, clipped samples |

Nothing in it is invented: a topic without data says what it waits for ("Checked while
spatial audio or the test sound runs", "This engine does not report it").

The rest of the section shows the engine's diagnostics snapshot (session formats,
buffering, the latency parts (total, captured packet, queue, the headphones' Windows buffer,
processing chain, renderer, Bluetooth) with the engine's own **measured / estimated /
computed / unavailable** label, timing percentiles for the last 5 s or since start, renderer CPU, queue fill,
counters, devices, and the error, recovery and device-change histories), the tracker's
statistics, the engine's `health`, version, protocol and capabilities, and **Retry now**
(`audio.retry`). The classic engine reports none of the snapshot; the section says so.

## Diagnostic report

**Export report…** builds a JSON report from the latest snapshots (`engineInfo` without
the client string, `health`, `state` without its free-text hint, `status`, `headphones`,
`diagnostics`, `tracking`, the troubleshooting findings) and shows it in a dialog before
anything else happens. Before it is shown:

- device ids (`id`, `outputId`, `sourceId`, `windowsDefaultId`) are replaced by a short
  hash (FNV-1a, `dev-1a2b3c4d`), the same id always giving the same hash so the report still
  shows which device is which;
- user folder names in any text (`C:\Users\<name>`, `/home/<name>`) become `<user>`;
- profile names are left out (only how many there are);
- with **Include device names** unticked, device names become "device 1", "device 2", also
  where they appear inside messages.

From the dialog the user copies it (`navigator.clipboard`, with a fallback) or saves it.
Saving goes through the shell (`save_report`), which writes
`Documents\Soundstage\soundstage-report-<date>-<time>.json` (UTC time) and returns the path;
the window chooses only the contents, never the name or folder, and the shell refuses
anything that is not a JSON object or is over 2 MB. **Open folder** opens that folder in
File Explorer. The app has no file dialog plugin; a `blob:` download link would depend on
WebView2's download handling, so it is used only in the browser preview. Nothing is sent
anywhere.

## Profiles

Profiles need the Rust engine (`profiles` capability). The section lists them with the
active one marked, and offers Apply (the engine's notes, for example a device that is not
connected, appear as toasts), Save current (asked first), Duplicate, Rename, Export and
Delete (asked first), and a New profile form (from the current settings or the defaults).
Names are checked against the engine's rules before they are sent.

The **Automatic switching** card (shown only when the engine reports `profiles.auto`, so
not with the classic engine) has an on/off switch, the current state ("Switched to Gaming
because game.exe is playing", "Waiting" after a profile was chosen by hand, a problem such
as a deleted profile), the rules in priority order (change a rule's profile, move it up or
down, remove it; a rule whose app is playing now is marked), a form to add a rule (type an
executable name or pick one of the apps that have an audio session now, with Refresh apps
to look again) and what to switch to when the app stops (a profile, or "the profile and
settings from before"). It uses `profile.autoGet` / `profile.autoSet` and follows the
`autoProfile` event and `state.autoProfile`; see
[configuration.md](configuration.md#automatic-switching) for the behaviour.

There is no file dialog: export writes to `Documents\Soundstage\<name>.json` by default
(the shell creates the folder and reports its path; the path can be edited), and import
takes a pasted absolute path (in File Explorer, Shift + right-click > Copy as path). The
engine checks every path itself (absolute, `.json`, no `..`, no network paths, 256 KB
import limit). An existing file is replaced only after a confirmation.

## Page modules

Each feature section is a script `app/ui/pages/<name>.js` (and optional
`pages/<name>.css`) that registers itself:

```js
window.SoundstagePages = window.SoundstagePages || {};
window.SoundstagePages["<name>"] = {
  title: "…", subtitle: "…",                       // the section heading (drawn by the shell)
  search: [{ label: "…", keywords: ["…"], anchor: "…" }],   // optional, for search
  mount(el, api) { … }, unmount() { … },
};
```

- The shell (`app/ui/shell.js`) loads the reserved names after the page has loaded, by
  adding script elements with an error handler: a missing file is skipped. (Static
  `<script>` tags would need inline `onerror` handlers, which the Content Security Policy
  forbids, and `tools/check-ui.py` checks that every static reference exists.) A page's
  stylesheet is loaded only when its script registered.
- `mount(el, api)` runs when the section is opened, `unmount()` when the user leaves it.
  `el` is an empty `<div class="page-body pg-<name>">` under the shell's heading; a page
  builds its own DOM inside it, without ids that could clash. A `search` entry's `anchor`
  matches an element's `data-search` attribute.
- `api`: `send(msg)`, `request(cmd, args, timeoutMs)` (Promise, rejects with `.code`),
  `on(type, fn)` for any engine event type (returns an unsubscribe function; the shell also
  removes a page's listeners on unmount), `state()` (latest `state`), `last(type)` (latest
  `state`, `headphones`, `engineInfo`, `health`, `diagnostics`, `tracking`, `profiles` or
  `hotkeys`), `capabilities()`, `has(cap)`, `toast(message, kind, opts)`, `dismissToast(key)`, `confirm({title, body,
  ok, icon})`, `navigate(name)`, `preview`, `userFolder()`, `openUserFolder()`,
  `saveReport(text)`, `t.debounce(fn, ms)`.
- Pages pause animation while the window is hidden and stop it on unmount, show "not
  available" or "waiting for the engine" when there is no data, and never fake values.
- Page CSS is scoped under `.pg-<name>`; `tools/check-ui.py` enforces it (a page that adds
  elements outside its container, such as a dialog, declares their class with a
  `/* check-ui: also .class */` comment).

Shared classes for pages in `styles.css`: `.card`, `.card-head`, `.btn` (`.small`,
`.primary`, `.ghost`, `.danger`), `.segmented`, `.slider` (with `--p`), `.switch`,
`.row`, `.field`, `.tag` (`.measured`, `.estimated`, `.unavailable`, `.ok`, `.warn`,
`.bad`), `.kv`, `.data-table`, `.tiles`/`.tile`, `.note`, `.waiting`, `details.more`,
`.text-input`, `.btn-row`, and the spacing scale `--s1` to `--s6`.

## Events from the engine

The shell forwards every engine event to the window as `engine://event` with
`{type, data}` (`app/src-tauri/src/forward.rs` decides): replies go only to
`engine://reply`, `bye` stays in the shell, lines over 1 MiB are dropped. The event types
the window always used are still sent under their own names too (`engine://state`,
`engine://status`, `engine://headphones`, `engine://error`, `engine://info`,
`engine://health`, `engine://profiles`, `engine://protocol-error`). `bridge.js` listens to
both and fires each event once, under its protocol name; `engineInfo` also fires as
`info` and `fatal` arrives as `error`, as before. The engine throttles its own events
(status about 30 per second, tracking about 10, diagnostics about 1).

## Browser preview

Opening `app/ui/index.html` in a browser (or serving `app/ui`) runs the page without the
shell, with made-up values from `bridge.js`: devices, headphones, a moving head, status,
tracking, diagnostics, health and in-memory profiles. `?model=xm5` (or `xm4`, `wf` for a
model not in the table; default `xm6`) previews other headphones, with the capability table
from `pages/preview-data.js` and the engine's refusal of unverified controls, and
`?model=buds` previews headphones that are not Sony (sound only), so the
Headphones page's greyed-out state can be seen; `?unverified=1` starts with *Allow unverified
controls* on (the Devices page switch changes it too), and `?defaults=1` starts with *Use
Soundstage defaults* on (the preview's `fx` and `correction` answers follow it), and
`?output=1` makes another program move the Windows output to the laptop speakers 2.5 s after
spatial audio starts (`?output=hp`: straight to the headphones), so the Windows output
notice can be seen and answered; `Bridge.previewOutputChange(id)` moves it by hand
(`steam` is the virtual device). Page modules show a **Preview**
badge. Page workers can add their own preview data in `pages/preview-data.js`, which is
loaded only in the preview, through two hooks:

- `Bridge.previewResponders[cmd] = (args) => result` answers `request(cmd)` (return a value
  or a Promise, or throw an Error with `.code`); it is consulted before the built-in preview;
- `Bridge.previewEmit(type, data)` fires an event to `on()` listeners.

`pages/preview-data.js` also sets `Bridge.previewProcessingMs()`, which the preview's
`status.latency` and diagnostics use, so the delay figure follows the preview's limiter
setting; the renderer part follows Measured ear responses and Match direct sound.

Neither exists in the real app. Files cannot be saved or opened in the preview; the report
is downloaded by the browser instead.

## Checks

```sh
for f in app/ui/*.js app/ui/pages/*.js; do node --check "$f"; done
python3 tools/check-ui.py        # ids, references, page modules, page CSS scoping
node tools/test-ui-pages.js      # troubleshooting rules, report privacy, profile name/path checks, Headphones control states, auto rule edits, output notice, placement guide, SOFA import helpers
cd app/src-tauri
rustc --edition 2021 --test src/shortcuts.rs -o /tmp/shortcuts && /tmp/shortcuts
rustc --edition 2021 --test src/forward.rs -o /tmp/forward && /tmp/forward
rustc --edition 2021 --test src/files.rs -o /tmp/files && /tmp/files
rustc --edition 2021 --test src/updates.rs -o /tmp/updates && /tmp/updates
cargo fmt --check                # formatting (CI: blocking)
```

The shell's clippy run (`cargo clippy --release --locked -- -D warnings`) needs the Tauri
toolchain on Windows, so CI runs it in the Windows `build` job.

The four shell modules use only the standard library so their tests run without the
Tauri toolchain (which needs WebView2 or WebKitGTK); CI's `checks` job runs them this way.
`cargo test` in `app/src-tauri` on Windows should run them as well, but CI does not run it.

## Known limitations

- Not run in the real app yet: layout at 125% and 150% scaling, WebView2's clipboard,
  focus handling of global shortcuts while the window has focus, and Explorer opening the
  folder are reasoned, not observed.
- The window cannot tell which app holds a shortcut Windows refuses; it only reports that
  one does.
- Import and export paths (profiles, EQ files, impulse responses, ear profiles, SOFA files)
  are typed or pasted; there is no file picker.
- Sign conventions of the head pose drawing (pitch up, roll right) follow the engine's
  angles as documented; they have not been checked against real head movement.
