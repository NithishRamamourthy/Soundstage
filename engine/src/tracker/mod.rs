//! Head tracking inside the engine: finds the headphones' motion sensor, reads it, filters
//! the orientation and hands it to the head pose. Replaces the separate
//! sony-head-tracker.exe the C# engine runs.

pub mod filter;
pub mod hid_desc;
pub mod math;

#[cfg(windows)]
pub mod hid;
#[cfg(windows)]
pub mod repair;

use crate::pose::HeadPose;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

pub struct Tracker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Tracker {
    /// Starts looking for the sensor and keeps reading it, reconnecting when the
    /// headphones come back. `log` receives one line per change.
    pub fn start(pose: Arc<HeadPose>, log: Box<dyn Fn(String) + Send>) -> Tracker {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::Builder::new()
            .name("tracker".into())
            .spawn(move || run(pose, stop2, log))
            .ok();
        Tracker { stop, thread }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Sleeps in short steps so a stop request is noticed quickly.
fn nap(stop: &AtomicBool, ms: u64) {
    let mut left = ms;
    while left > 0 && !stop.load(Ordering::Relaxed) {
        let step = left.min(50);
        std::thread::sleep(std::time::Duration::from_millis(step));
        left -= step;
    }
}

#[cfg(windows)]
fn run(pose: Arc<HeadPose>, stop: Arc<AtomicBool>, log: Box<dyn Fn(String) + Send>) {
    use filter::{FilterConfig, OrientationFilter};
    let mut said_missing = false;
    while !stop.load(Ordering::Relaxed) {
        let found = hid::find_head_trackers();
        let Some(candidate) = found.into_iter().next() else {
            if !said_missing {
                log("Tracker: no head tracker found yet; looking every few seconds".into());
                said_missing = true;
            }
            nap(&stop, 3000);
            continue;
        };
        said_missing = false;
        let reader_stop = Arc::new(AtomicBool::new(false));
        let pose2 = pose.clone();
        let mut filter = OrientationFilter::new(FilterConfig::default());
        let result = hid::connect(&candidate, reader_stop.clone(), move |sample| {
            let e = filter.process(&sample);
            pose2.on_sample(e.yaw, e.pitch, e.roll);
        });
        match result {
            Ok(reader) => {
                let name = if candidate.product.is_empty() { "headphones".to_string() } else { candidate.product.clone() };
                log(format!("Tracker: reading the motion sensor of {}", name));
                while !stop.load(Ordering::Relaxed) && !reader.is_finished() {
                    nap(&stop, 100);
                }
                reader_stop.store(true, Ordering::SeqCst);
                let _ = reader.join();
                if !stop.load(Ordering::Relaxed) {
                    log("Tracker: the motion sensor went away; looking again".into());
                    nap(&stop, 2000);
                }
            }
            Err(e) => {
                log(format!("Tracker: {}", e));
                nap(&stop, 3000);
            }
        }
    }
}

#[cfg(not(windows))]
fn run(_pose: Arc<HeadPose>, stop: Arc<AtomicBool>, log: Box<dyn Fn(String) + Send>) {
    log("Tracker: head tracking needs Windows".into());
    while !stop.load(Ordering::Relaxed) {
        nap(&stop, 200);
    }
}

/// Runs the sensor repair, elevating if needed. 0 means fixed; 5 means the administrator
/// prompt was declined.
pub fn repair() -> i32 {
    #[cfg(windows)]
    {
        repair::run_repair()
    }
    #[cfg(not(windows))]
    {
        4
    }
}

/// The repair step itself, in the elevated copy of the engine.
pub fn repair_elevated() -> i32 {
    #[cfg(windows)]
    {
        repair::elevated_repair()
    }
    #[cfg(not(windows))]
    {
        4
    }
}
