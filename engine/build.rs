// The engine reports the app's version, which lives in one place: app/package.json.
use std::fs;

fn main() {
    // `desktop`: the parts that talk to Windows. The Android core (android/core) compiles the
    // same files without it, with the app in their place (src/phone.rs), also when tested on a PC.
    println!("cargo:rustc-check-cfg=cfg(desktop)");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        println!("cargo:rustc-cfg=desktop");
    }
    let path = "../app/package.json";
    println!("cargo:rerun-if-changed={}", path);
    let version = fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            let at = text.find("\"version\"")?;
            let rest = &text[at + 9..];
            let start = rest.find('"')? + 1;
            let end = start + rest[start..].find('"')?;
            Some(rest[start..end].to_string())
        })
        .unwrap_or_else(|| "0.0.0".to_string());
    println!("cargo:rustc-env=SOUNDSTAGE_VERSION={}", version);
}
