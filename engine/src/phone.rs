//! What Windows does for the engine on a PC, the Android app does through this module: it
//! hands over the paired headphones, the sound to process, the motion sensor's readings and
//! the headphones' control channel, and takes the engine's events. Plain Rust with no Android
//! calls, so it runs in tests on any system. `android/core` connects it to the app. Without an
//! app (`start` never called) the engine behaves as it always did outside Windows.

use crate::bt::PairedDevice;
use crate::wasapi::{DeviceInfo, DeviceKind};
use serde_json::json;
use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// The capture "device": everything the phone's apps play.
pub const SOURCE_ID: &str = "phone";
pub const RATE: u32 = 48000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct App {
    dir: PathBuf,
    events: Sender<String>,
}

static APP: Mutex<Option<App>> = Mutex::new(None);

/// The app's ends of the engine: commands in, events out (one JSON object each).
pub struct Connection {
    pub commands: Sender<Vec<u8>>,
    pub events: Receiver<String>,
    pub reader: Commands,
}

/// Call once before `service::serve`; settings and ear profiles are kept in `dir`.
pub fn start(dir: PathBuf) -> Connection {
    let (events_in, events) = channel();
    let (commands, queue) = channel();
    *lock(&APP) = Some(App {
        dir,
        events: events_in,
    });
    Connection {
        commands,
        events,
        reader: Commands {
            queue,
            rest: VecDeque::new(),
        },
    }
}

/// After the engine has ended: closes the event queue, so its reader ends too.
pub fn stop() {
    *lock(&APP) = None;
    *lock(&AUDIO) = None;
}

pub fn connected() -> bool {
    lock(&APP).is_some()
}

pub fn data_dir() -> Option<PathBuf> {
    lock(&APP).as_ref().map(|a| a.dir.clone())
}

/// Hands an event line to the app; false when there is none (it then goes to stdout).
pub fn event(line: &str) -> bool {
    match lock(&APP).as_ref() {
        Some(a) => {
            let _ = a.events.send(line.to_string());
            true
        }
        None => false,
    }
}

/// The queued commands as the byte stream the service reads.
pub struct Commands {
    queue: Receiver<Vec<u8>>,
    rest: VecDeque<u8>,
}

impl Read for Commands {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.rest.is_empty() {
            match self.queue.recv() {
                Ok(line) => {
                    self.rest.extend(line);
                    self.rest.push_back(b'\n');
                }
                Err(_) => return Ok(0), // the app let go: end of input
            }
        }
        self.rest.read(buf)
    }
}

// ------------------------------------------------------------------ devices

static DEVICES: Mutex<Vec<PairedDevice>> = Mutex::new(Vec::new());

/// The paired Bluetooth devices, connected ones marked. Send `refreshDevices` afterwards.
pub fn set_devices(list: Vec<PairedDevice>) {
    *lock(&DEVICES) = list;
}

pub fn devices() -> Vec<PairedDevice> {
    let mut list = lock(&DEVICES).clone();
    list.sort_by_key(|d| !d.connected);
    list
}

/// The connected headphones as outputs, and the phone's apps as the source.
pub fn audio_devices() -> Vec<DeviceInfo> {
    if !connected() {
        return Vec::new();
    }
    let stereo = |id: String, name: String, kind| DeviceInfo {
        id,
        name,
        channels: 2,
        sample_rate: RATE,
        channel_mask: 3,
        max_channels: 2,
        kind,
    };
    let mut list: Vec<DeviceInfo> = devices()
        .into_iter()
        .filter(|d| d.connected && d.is_audio())
        .map(|d| {
            stereo(
                format!("{:012X}", d.address),
                d.name,
                DeviceKind::Headphones,
            )
        })
        .collect();
    list.push(stereo(
        SOURCE_ID.into(),
        "Apps on this phone".into(),
        DeviceKind::Virtual,
    ));
    list
}

// -------------------------------------------------------------------- audio

/// Input and output are interleaved stereo at `RATE`, the same number of frames.
pub type Process = Box<dyn FnMut(&[f32], &mut [f32]) + Send>;

static AUDIO: Mutex<Option<Process>> = Mutex::new(None);

/// The engine's session starts (or, with None, ends). Once this returns, the old one no longer runs.
pub fn set_audio(p: Option<Process>) {
    *lock(&AUDIO) = p;
}

/// Processes one block on the app's audio thread; false (and silence) when no session runs.
/// The lock is only ever contended while a session starts or ends.
pub fn audio(input: &[f32], output: &mut [f32]) -> bool {
    match lock(&AUDIO).as_mut() {
        Some(p) => {
            p(input, output);
            true
        }
        None => {
            output.fill(0.0);
            false
        }
    }
}

// -------------------------------------------------------------- head tracker

#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub rotation_vector: [f64; 3],
    pub angular_velocity: Option<[f64; 3]>,
}

static SENSOR: Mutex<Option<Sender<Reading>>> = Mutex::new(None);

/// One reading of the headphones' sensor, as it sent it. Ignored while tracking is off.
pub fn head(r: Reading) {
    if let Some(tx) = lock(&SENSOR).as_ref() {
        let _ = tx.send(r);
    }
}

/// The readings from now on.
pub fn sensor() -> Receiver<Reading> {
    let (tx, rx) = channel();
    *lock(&SENSOR) = Some(tx);
    rx
}

pub fn sensor_off() {
    *lock(&SENSOR) = None;
}

// ----------------------------------------------- the headphones' control channel

/// What the app reports about the channel the engine asked it to open.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Opened,
    Failed(String),
    Received(Vec<u8>),
    Closed,
}

#[derive(Default)]
struct Channel {
    /// Counts the connections, so a late report about an old one is ignored.
    id: usize,
    open: Option<Result<(), String>>,
    received: VecDeque<u8>,
    closed: bool,
}

static CONTROL: Mutex<Channel> = Mutex::new(Channel {
    id: 0,
    open: None,
    received: VecDeque::new(),
    closed: true,
});
static CONTROL_NEWS: Condvar = Condvar::new();

fn ask(what: serde_json::Value) -> bool {
    event(&json!({ "type": "control", "data": what }).to_string())
}

pub fn control(id: usize, news: Control) {
    let mut c = lock(&CONTROL);
    if c.id != id {
        return;
    }
    match news {
        Control::Opened => c.open = Some(Ok(())),
        Control::Failed(why) => c.open = Some(Err(why)),
        Control::Received(b) => c.received.extend(b),
        Control::Closed => c.closed = true,
    }
    CONTROL_NEWS.notify_all();
}

pub fn control_connect(address: u64, service: u128) -> Result<usize, String> {
    let id = {
        let mut c = lock(&CONTROL);
        *c = Channel {
            id: c.id + 1,
            ..Default::default()
        };
        c.id
    };
    let service = format!("{:032x}", service);
    let uuid = [
        &service[..8],
        &service[8..12],
        &service[12..16],
        &service[16..20],
        &service[20..],
    ]
    .join("-");
    if !ask(
        json!({ "do": "open", "id": id, "address": format!("{:012X}", address), "service": uuid }),
    ) {
        return Err("Bluetooth is not available on this system.".into());
    }
    let (mut c, _) = CONTROL_NEWS
        .wait_timeout_while(lock(&CONTROL), Duration::from_secs(15), |c| {
            c.id == id && c.open.is_none() && !c.closed
        })
        .unwrap_or_else(|e| e.into_inner());
    match c.open.take() {
        Some(Ok(())) if c.id == id => Ok(id),
        Some(Err(why)) if c.id == id => Err(why),
        _ => {
            drop(c);
            control_close(id);
            Err("The headphones did not open their control channel in time.".into())
        }
    }
}

/// Bytes accepted, or -1 when the channel is gone.
pub fn control_send(id: usize, bytes: &[u8]) -> i32 {
    {
        let c = lock(&CONTROL);
        if c.id != id || c.closed {
            return -1;
        }
    }
    let hex: String = bytes.iter().map(|b| format!("{:02X}", b)).collect();
    if ask(json!({ "do": "send", "id": id, "hex": hex })) {
        bytes.len() as i32
    } else {
        -1
    }
}

/// Waits for bytes; 0 when the channel has closed.
pub fn control_receive(id: usize, buf: &mut [u8]) -> i32 {
    let mut c = CONTROL_NEWS
        .wait_while(lock(&CONTROL), |c| {
            c.id == id && !c.closed && c.received.is_empty()
        })
        .unwrap_or_else(|e| e.into_inner());
    if c.id != id {
        return 0;
    }
    c.received.read(buf).unwrap_or(0) as i32
}

pub fn control_close(id: usize) {
    let mut c = lock(&CONTROL);
    if c.id != id || c.closed {
        return;
    }
    c.closed = true;
    drop(c);
    CONTROL_NEWS.notify_all();
    ask(json!({ "do": "close", "id": id }));
}

/// The next reading, or why there is none.
pub fn next_reading(rx: &Receiver<Reading>) -> Result<Reading, RecvTimeoutError> {
    rx.recv_timeout(Duration::from_millis(100))
}
