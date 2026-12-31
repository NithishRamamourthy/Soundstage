//! The engine's files expect the app's version, and may be built with or without Windows.
fn main() {
    println!("cargo:rustc-check-cfg=cfg(desktop)"); // never set here
    println!(
        "cargo:rustc-env=SOUNDSTAGE_VERSION={}",
        env!("CARGO_PKG_VERSION")
    );
}
