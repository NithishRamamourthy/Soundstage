# Installation

Soundstage runs on **Windows 11 x64**. Downloads are on the
[releases page](https://github.com/NithishRamamourthy/Soundstage/releases/latest):

| File | What |
|---|---|
| `Soundstage-Setup.exe` | Installer (NSIS), per user |
| `Soundstage-portable.zip` | The same program without installing |
| `SHA256SUMS.txt` | SHA-256 of both files (also printed in the release notes) |
| `latest.json`, `Soundstage-Setup.exe.sig` | Read by the installed app for one-click updates (no need to download them) |

## Check the download

In PowerShell, in the download folder:

```powershell
Get-FileHash .\Soundstage-Setup.exe -Algorithm SHA256
```

Compare the hash with the release notes or `SHA256SUMS.txt`.

## SmartScreen

The downloads are not code-signed yet, so Windows SmartScreen may say "Windows protected
your PC". After checking the hash, choose **More info > Run anyway**. Some antivirus products
also look twice at the classic engine, because it carries the sony-head-tracker program
inside it and unpacks it on first use.

## Installer

Run `Soundstage-Setup.exe`.

- Installs for the current user only (`installMode: currentUser`): no administrator rights,
  nothing machine-wide, a Start Menu shortcut. The install folder is chosen by the Tauri NSIS
  installer for per-user installs (under `%LocalAppData%`).
- The window uses Microsoft Edge WebView2, part of Windows 11; if it is missing, the
  installer downloads its bootstrapper.
- Both engines are included: the Rust engine (default) and the classic C# engine with its
  .NET runtime and bundled head tracker. Nothing else needs installing.
- Coming from 0.1.x (the `.msi`): uninstall that first. Settings are kept.

**Upgrade:** when a newer version is out, the title bar shows **Update available**. It
opens the release page, where you download the new `Soundstage-Setup.exe` and run it over
the old version; your settings are kept and no administrator rights are needed.

Soundstage can also update itself in one click (**Update to vX.Y.Z**, or Settings > General >
**Update and restart**: it downloads the installer, checks its signature, installs it and
reopens). That only works once releases are signed with the project's update key, which is
not set up yet ([releasing.md](releasing.md)); the first signed release will say so, and
copies older than it update by hand once more.

**Uninstall:** Settings > Apps > Installed apps > Soundstage. The settings file and logs
stay behind (see below); delete them by hand for a clean removal.

## Portable

Unzip `Soundstage-portable.zip` anywhere and run `Soundstage.exe`. Keep these next to it:
`soundstage-engine.exe`, `soundstage-engine-classic.exe` and the `ear-profiles` folder (and
the licence files: `LICENSE`, `NOTICE.md`, `THIRD-PARTY-NOTICES.txt` and
`sony-head-tracker.LICENSE.txt`; the installer puts the same files in the install folder,
with `LICENSE` as `LICENSE.txt`). The portable build uses the same settings file as the installed one.

The portable copy can't update itself. When a newer version is out, its pill reads
**Download vX.Y.Z** and opens the release page. Unzip the new `Soundstage-portable.zip`
over the folder after you exit Soundstage, or switch to the installer.

## A virtual playback device

Windows has no way to hand all its audio to an app for processing, so apps play into a
virtual playback device, Soundstage captures it (WASAPI loopback) and plays the spatial mix
to the headphones. Any of these works:

- **[Virtual Audio Driver](https://github.com/VirtualDrivers/Virtual-Audio-Driver)** (free, MIT licence): download the latest
  release, then in Device Manager choose *Action > Add legacy hardware*, *Have Disk...* and
  pick `VirtualAudioDriver.inf`. It adds a speaker called **Virtual Audio Driver** (and a
  microphone, *Virtual Mic Driver*, which Soundstage does not use). Capture the speaker;
  Soundstage picks it automatically if it finds it. Its README describes it as a beta and
  says a test-signed build needs Windows test signing turned on (a production-signed build
  does not); check the notes of the release you download. Its README does not say how many
  channels the speaker supports, so 5.1 or 7.1 on it is unverified. Installing a driver
  needs administrator rights.
- **Steam Streaming Speakers** (installed with Steam): picked automatically when present.
- Other virtual devices (Voicemeeter and similar) work if they offer a shared-mode format
  (16, 24 or 32-bit, any common sample rate).

For real surround positions in games and films, set the virtual device to 5.1 or 7.1: when
the device supports more channels than it is set to, Soundstage shows **Set up surround**,
which opens the Windows Sound panel (select the device, Configure, choose the layout).

## First start

1. Connect the headphones: by cable, USB, or in Windows Settings > Bluetooth & devices.
2. In Soundstage, choose the headphones and the device to capture (the setup guide on first
   start asks for both; later, the Devices card on the Spatial audio page).
3. Leave **Switch the Windows output for me** on (Soundstage makes the virtual device the
   Windows output while spatial audio is on and switches back afterwards), or set the output
   yourself in Windows sound settings.
4. Turn on **Spatial audio**. Use **Play test sound** to check directions and pick an ear
   profile.

## Where things are kept

| What | Where |
|---|---|
| Settings (both engines) | `%AppData%\Soundstage\settings.json` |
| Engine log | `%LocalAppData%\io.github.nithishramamourthy.soundstage\logs\engine.log` |
| Profiles, imported ear profiles, listening test results (Rust engine) | `%AppData%\Soundstage\profiles`, `...\ear-profiles`, `...\calibration` |
| Keyboard shortcuts | `%AppData%\io.github.nithishramamourthy.soundstage\shortcuts.json` |
| Saved diagnostic reports, exported profiles (default) | `Documents\Soundstage` |
| Classic engine's unpacked head tracker | `%LocalAppData%\Soundstage\tools` |
| Start with Windows | per-user startup entry made by the app when the option is on |

The settings format is described in [configuration.md](configuration.md).

## Requirements

- Windows 11 x64 (the code also uses APIs available on Windows 10, but only Windows 11 is
  targeted; nothing has been tested on real hardware by the project yet, see
  [known-limitations.md](known-limitations.md)).
- Headphones that Windows plays to, of any make. Head tracking and the headset controls need
  a supported Sony model connected over Bluetooth ([compatibility.md](compatibility.md)).
- A virtual playback device.
