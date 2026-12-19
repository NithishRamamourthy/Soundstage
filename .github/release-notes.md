Windows 11 x64. Both audio engines are inside: the new Rust engine (the default, with head tracking built in) and the classic C# engine with its .NET runtime and head tracker, which you can switch to in Settings. The window uses Microsoft Edge WebView2, which is part of Windows 11.

**Install:** run `Soundstage-Setup.exe`. Per-user install, no administrator rights, Start Menu shortcut, uninstall from Settings > Apps. If you have 0.1.x (the `.msi`), uninstall it first; your settings are kept.

**Portable:** unzip `Soundstage-portable.zip` anywhere and run `Soundstage.exe`, keeping `soundstage-engine.exe` and `soundstage-engine-classic.exe` next to it.

New in 0.5.0: **Ear profile** in the Sound card. Choose from 21 measured ear sets (18 listeners and three dummy heads, from MIT and the SADIE II database) and keep the one where sounds behind you seem to come from behind.

See the README for what's in this version.
