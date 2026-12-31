//! The functions of `io.soundstage.app.Core`. The only JNI call needed is
//! GetDirectBufferAddress, taken from its fixed place in the JNI function table.

use crate::bt::PairedDevice;
use crate::phone::{self, Control, Reading};
use std::ffi::c_void;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Mutex;

type Env = *mut *const *const c_void;
type Object = *mut c_void;

const GET_DIRECT_BUFFER_ADDRESS: usize = 230;
const GET_DIRECT_BUFFER_CAPACITY: usize = 231;

/// The whole of a direct ByteBuffer; empty if it is not one.
///
/// # Safety
/// `env` and `buffer` must come from the running JNI call, and Kotlin must not touch the
/// buffer until it returns.
unsafe fn bytes<'a>(env: Env, buffer: Object) -> &'a mut [u8] {
    if buffer.is_null() {
        return &mut [];
    }
    let table = *env;
    let address: extern "system" fn(Env, Object) -> *mut c_void =
        std::mem::transmute(*table.add(GET_DIRECT_BUFFER_ADDRESS));
    let capacity: extern "system" fn(Env, Object) -> i64 =
        std::mem::transmute(*table.add(GET_DIRECT_BUFFER_CAPACITY));
    let (p, n) = (address(env, buffer), capacity(env, buffer));
    if p.is_null() || n <= 0 {
        return &mut [];
    }
    std::slice::from_raw_parts_mut(p as *mut u8, n as usize)
}

unsafe fn text(env: Env, buffer: Object, len: i32) -> String {
    let b = bytes(env, buffer);
    String::from_utf8_lossy(&b[..(len.max(0) as usize).min(b.len())]).into_owned()
}

/// The first `frames` stereo frames of a buffer as floats; None if it is too small or misaligned.
unsafe fn frames<'a>(env: Env, buffer: Object, frames: usize) -> Option<&'a mut [f32]> {
    let (before, floats, _) = bytes(env, buffer).align_to_mut::<f32>();
    if !before.is_empty() {
        return None;
    }
    floats.get_mut(..frames * 2)
}

static COMMANDS: Mutex<Option<Sender<Vec<u8>>>> = Mutex::new(None);
static EVENTS: Mutex<Option<Receiver<String>>> = Mutex::new(None);

/// Starts the engine: settings in `dir`, the bundled ear profiles in `dir`/ear-profiles.
#[no_mangle]
unsafe extern "system" fn Java_io_soundstage_app_Core_start(
    env: Env,
    _: Object,
    dir: Object,
    len: i32,
) {
    let mut commands = COMMANDS.lock().unwrap_or_else(|e| e.into_inner());
    if commands.is_some() {
        return; // one engine per process
    }
    let dir = std::path::PathBuf::from(text(env, dir, len));
    crate::dsp::hrtf_set::set_profile_dir(Some(dir.join("ear-profiles")));
    crate::dsp::hrtf_set::set_user_profile_dir(Some(dir.join("my-ear-profiles")));
    let c = phone::start(dir);
    *commands = Some(c.commands);
    *EVENTS.lock().unwrap_or_else(|e| e.into_inner()) = Some(c.events);
    let reader = std::io::BufReader::new(c.reader);
    let _ = std::thread::Builder::new()
        .name("engine-main".into())
        .spawn(move || {
            crate::service::serve(reader);
            phone::stop();
            *COMMANDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
        });
}

/// One command, as docs/protocol.md describes them.
#[no_mangle]
unsafe extern "system" fn Java_io_soundstage_app_Core_send(
    env: Env,
    _: Object,
    line: Object,
    len: i32,
) {
    if let Some(tx) = COMMANDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(text(env, line, len).into_bytes());
    }
}

/// Waits for the next event and writes it into the buffer. Returns its length, -1 once the
/// engine has ended, or 0 for an event too long for the buffer (dropped).
#[no_mangle]
unsafe extern "system" fn Java_io_soundstage_app_Core_nextEvent(
    env: Env,
    _: Object,
    into: Object,
) -> i32 {
    let events = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Ok(line)) = events.as_ref().map(|rx| rx.recv()) else {
        return -1;
    };
    match bytes(env, into).get_mut(..line.len()) {
        Some(b) => {
            b.copy_from_slice(line.as_bytes());
            line.len() as i32
        }
        None => 0,
    }
}

/// Processes `count` frames of 48 kHz stereo float sound. False (and silence) while nothing runs.
#[no_mangle]
unsafe extern "system" fn Java_io_soundstage_app_Core_audio(
    env: Env,
    _: Object,
    input: Object,
    output: Object,
    count: i32,
) -> u8 {
    let n = count.max(0) as usize;
    match (frames(env, input, n), frames(env, output, n)) {
        (Some(i), Some(o)) => {
            let run = std::panic::AssertUnwindSafe(|| phone::audio(i, o));
            std::panic::catch_unwind(run).unwrap_or(false) as u8
        }
        _ => 0,
    }
}

/// One reading of the motion sensor: rotation vector and angular velocity, as the sensor sent them.
#[no_mangle]
extern "system" fn Java_io_soundstage_app_Core_head(
    _: Env,
    _: Object,
    x: f64,
    y: f64,
    z: f64,
    ax: f64,
    ay: f64,
    az: f64,
) {
    phone::head(Reading {
        rotation_vector: [x, y, z],
        angular_velocity: Some([ax, ay, az]),
    });
}

/// The paired devices as JSON: [{"address": "AABBCCDDEEFF", "name": "...", "connected": true, "class": 1}].
#[no_mangle]
unsafe extern "system" fn Java_io_soundstage_app_Core_devices(
    env: Env,
    _: Object,
    list: Object,
    len: i32,
) {
    phone::set_devices(paired(&text(env, list, len)));
}

pub fn paired(list: &str) -> Vec<PairedDevice> {
    let list: Vec<serde_json::Value> = serde_json::from_str(list).unwrap_or_default();
    list.iter()
        .filter_map(|d| {
            Some(PairedDevice {
                address: u64::from_str_radix(d["address"].as_str()?, 16).ok()?,
                name: d["name"].as_str()?.to_string(),
                connected: d["connected"].as_bool()?,
                class: d["class"].as_u64()? as u32,
            })
        })
        .collect()
}

/// News about the control channel `id` a `control` event asked for:
/// 0 opened, 1 failed (the text says why), 2 bytes received, 3 closed.
#[no_mangle]
unsafe extern "system" fn Java_io_soundstage_app_Core_control(
    env: Env,
    _: Object,
    id: i32,
    what: i32,
    data: Object,
    len: i32,
) {
    let b = bytes(env, data);
    let news = match what {
        0 => Control::Opened,
        1 => Control::Failed(text(env, data, len)),
        2 => Control::Received(b[..(len.max(0) as usize).min(b.len())].to_vec()),
        _ => Control::Closed,
    };
    phone::control(id.max(0) as usize, news);
}
