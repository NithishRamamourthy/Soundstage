# Installation

Soundstage runs on **Windows 11 x64**. Downloads are on the
[releases page](https://github.com/NithishRamamourthy/Soundstage/releases/latest):

| File | What |
|---|---|
| `Soundstage-Setup.exe` | Installer (NSIS), per user |
| `Soundstage-portable.zip` | The same program without installing |
| `SHA256SUMS.txt` | SHA-256 of both files (also printed in the release notes) |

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

**Upgrade:** run the newer installer over the old one. Settings are kept.

**Uninstall:** Settings > Apps > Installed apps > Soundstage. The settings file and logs
stay behind (see below); delete them by hand for a clean removal.

## Portable

Unzip `Soundstage-portable.zip` anywhere and run `Soundstage.exe`. Keep these next to it:
`soundstage-engine.exe`, `soundstage-engine-classic.exe` and the `ear-profiles` folder (and
the licence files). The portable build uses the same settings file as the installed one.

## A virtual playback device

Windows has no way to hand all its audio to an app for processing, so apps play into a
virtual playback device, Soundstage captures it (WASAPI loopback) and plays the spatial mix
to the headphones. Any of these works:

- **VB-CABLE** (VB-Audio, donationware): install it, then use **CABLE Input** as the device to
  capture. Soundstage picks it automatically if it finds it.
- **Steam Streaming Speakers** (installed with Steam): picked automatically when present.
- Other virtual devices (Voicemeeter and similar) work if they offer a 32-bit float
  shared-mode format.

For real surround positions in games and films, set the virtual device to 5.1 or 7.1: when
the device supports more channels than it is set to, Soundstage shows **Set up surround**,
which opens the Windows Sound panel (select the device, Configure, choose the layout).

## First start

1. Pair and connect the headphones (Windows Settings > Bluetooth & devices).
2. In Soundstage, choose the headphones and the device to capture under Devices.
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
| Classic engine's unpacked head tracker | `%LocalAppData%\Soundstage\tools` |
| Start with Windows | per-user startup entry made by the app when the option is on |

The settings format is described in [configuration.md](configuration.md).

## Requirements

- Windows 11 x64 (the code also uses APIs available on Windows 10, but only Windows 11 is
  targeted; nothing has been tested on real hardware by the project yet, see
  [known-limitations.md](known-limitations.md)).
- Sony headphones connected over Bluetooth; head tracking needs a model that exposes the
  head-tracker sensor ([compatibility.md](compatibility.md)).
- A virtual playback device.
