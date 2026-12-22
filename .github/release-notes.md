Windows 11 x64. Both audio engines are inside: the new Rust engine (the default, with head tracking built in) and the classic C# engine with its .NET runtime and head tracker, which you can switch to in Settings. The window uses Microsoft Edge WebView2, which is part of Windows 11.

**Install:** run `Soundstage-Setup.exe`. Per-user install, no administrator rights, Start Menu shortcut, uninstall from Settings > Apps. If you have 0.1.x (the `.msi`), uninstall it first; your settings are kept.

**Updating:** installed copies with one-click updates show **Update to vX.Y.Z** in the title bar and install the new version after you confirm (`latest.json` and `Soundstage-Setup.exe.sig` are what they read, when present). Older copies, including 0.7.1 and earlier, update once by running the new installer over the old one.

**Portable:** unzip `Soundstage-portable.zip` anywhere and run `Soundstage.exe`, keeping `soundstage-engine.exe` and `soundstage-engine-classic.exe` next to it.

**SmartScreen:** the downloads are not code-signed, so Windows may say it protected your PC. Compare the file's SHA-256 with the table below, then choose More info > Run anyway.

Setup (a virtual playback device such as the Virtual Audio Driver, choosing devices) is described in [docs/installation.md](https://github.com/NithishRamamourthy/Soundstage/blob/main/docs/installation.md), and what is not tested or not supported yet in [docs/known-limitations.md](https://github.com/NithishRamamourthy/Soundstage/blob/main/docs/known-limitations.md).
