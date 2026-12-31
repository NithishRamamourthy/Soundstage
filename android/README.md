# Soundstage for Android

- `core/`: the Windows engine's own source files built as a library, plus the calls Kotlin makes (`src/jni.rs`). `cargo test` here runs the whole engine with a made-up phone.
- `app/`: the Kotlin app. `phone/` does what only the phone can (Shizuku, sound, sensor, Bluetooth), `ui/` is the Compose screens. They talk to the engine with the commands in [docs/protocol.md](../docs/protocol.md).
- `probe/`: the first head tracker test app, kept because its route is proven on a real phone.

Screenshots, setup and limits are in the [main README](../README.md#android).

Build: `gradle :app:assembleRelease` with Gradle 9.6 or later, JDK 21, the Android SDK (platform 37.0), NDK 30.0.16248370 and Rust with `aarch64-linux-android`. Put the SDK's folder in `local.properties` (`sdk.dir=...`). `probe/debug.keystore` signs the test builds and is not in git; without it, make one: `keytool -genkeypair -keystore probe/debug.keystore -storepass android -keypass android -alias debug -keyalg RSA -keysize 2048 -validity 3650 -dname CN=Soundstage`.

To look at the app on a virtual phone, without headphones or Shizuku: build with `gradle :app:assembleDebug -Pabi=x86_64` (Rust target `x86_64-linux-android`), then `adb shell settings put global soundstage_preview 1` before starting it. Debug builds then use made-up headphones, head movement and music (`phone/Preview.kt`).
