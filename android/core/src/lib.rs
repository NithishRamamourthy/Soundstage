//! Soundstage's engine for the Android app: the same source files as the Windows engine,
//! compiled without their Windows parts (`desktop`), and the few functions the Kotlin class
//! `io.soundstage.app.Core` calls. Text and sound cross in direct byte buffers.
#![allow(dead_code)] // the engine has parts only the Windows program uses
#![recursion_limit = "256"]

#[path = "../../../engine/src/bt.rs"]
mod bt;
#[path = "../../../engine/src/calibration/mod.rs"]
mod calibration;
#[path = "../../../engine/src/devices.rs"]
mod devices;
#[path = "../../../engine/src/diag.rs"]
mod diag;
#[path = "../../../engine/src/dsp/mod.rs"]
mod dsp;
#[path = "../../../engine/src/engine.rs"]
mod engine;
#[path = "../../../engine/src/fault.rs"]
mod fault;
#[path = "../../../engine/src/gameview.rs"]
mod gameview;
#[path = "../../../engine/src/hal/mod.rs"]
mod hal;
#[path = "../../../engine/src/mixer/mod.rs"]
mod mixer;
#[path = "../../../engine/src/pcm.rs"]
mod pcm;
#[path = "../../../engine/src/phone.rs"]
mod phone;
#[path = "../../../engine/src/pose.rs"]
mod pose;
#[path = "../../../engine/src/recovery.rs"]
mod recovery;
#[path = "../../../engine/src/remap.rs"]
mod remap;
#[path = "../../../engine/src/resample.rs"]
mod resample;
#[path = "../../../engine/src/ring.rs"]
mod ring;
#[path = "../../../engine/src/service/mod.rs"]
mod service;
#[path = "../../../engine/src/sony/mod.rs"]
mod sony;
#[path = "../../../engine/src/tracker/mod.rs"]
mod tracker;
#[path = "../../../engine/src/wasapi.rs"]
mod wasapi;

mod jni;
#[cfg(test)]
mod tests;
