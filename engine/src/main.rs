//! soundstage-engine: the windowless half of Soundstage. The Tauri app starts this process,
//! sends commands on stdin and receives state on stdout (see service/protocol.rs).
//!
//! It does the audio (capture, head-tracked binaural rendering, playback), reads the
//! headphones' motion sensor for head tracking, and talks to the headphones' control
//! channel. The classic C# engine in src/ does the same job and stays as a fallback.

// A console program, so `--selftest` prints where it is run; the app starts it with no
// window and reads stdout and stderr through pipes.

#![cfg_attr(not(desktop), allow(dead_code))]
// The app's state event is one large json! literal.
#![recursion_limit = "256"]

mod bt;
mod calibration;
mod devices;
mod diag;
mod dsp;
mod engine;
mod fault;
mod gameview;
mod hal;
mod mixer;
mod pcm;
#[cfg(not(desktop))]
mod phone;
mod pose;
mod recovery;
mod remap;
mod resample;
mod ring;
mod selftest;
mod service;
mod sony;
mod tracker;
mod wasapi;
#[cfg(desktop)]
mod win;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let code = if has("--selftest") {
        selftest::run()
    } else if has("--bench") {
        selftest::bench()
    } else if has("--version") {
        println!("{}", service::update::current());
        0
    } else if has("--repair-tracker") {
        // Run elevated by the engine itself (see tracker/repair.rs).
        tracker::repair_elevated()
    } else {
        service::run()
    };
    std::process::exit(code);
}
