//! Head tracking inside the engine: finds the headphones' motion sensor, reads it, filters
//! the orientation and hands it to the head pose. Replaces the separate
//! sony-head-tracker.exe the C# engine runs.
//!
//! Sensor reading, the orientation filter and the maths are ported from sony-head-tracker
//! by Nicholas Slattery and contributors (MIT License, see NOTICE.md).
//!
//! The run loop reports its state to the head pose (Searching, Connecting, Connected,
//! Disconnected), validates every sample, reconnects with exponential backoff and reopens
//! a sensor that has gone silent. See docs/head-tracking.md.

pub mod config;
pub mod filter;
pub mod hid_desc;
pub mod math;
pub mod stats;

#[cfg(windows)]
pub mod hid;
#[cfg(windows)]
pub mod repair;

use crate::pose::HeadPose;
use stats::LinkState;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

/// Waits between looks for a sensor: 1.5 s, doubling to at most 6 s.
pub const SEARCH_BACKOFF_MS: (u64, u64) = (1500, 6000);
/// Waits after a failed open or a lost sensor: 1 s, doubling to at most 20 s. Reset once
/// a connection delivers samples.
pub const RETRY_BACKOFF_MS: (u64, u64) = (1000, 20000);

/// The headphones' sensor is there, but Windows could not start it: only the repair helps.
static SENSOR_BLOCKED: AtomicBool = AtomicBool::new(false);

pub fn sensor_blocked() -> bool {
    SENSOR_BLOCKED.load(Ordering::Relaxed)
}

pub struct Tracker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pose: Arc<HeadPose>,
    finished: bool,
}

impl Tracker {
    /// Starts looking for the sensor and keeps reading it, reconnecting when the
    /// headphones come back. `log` receives one line per change.
    pub fn start(pose: Arc<HeadPose>, log: Box<dyn Fn(String) + Send>) -> Tracker {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let pose2 = pose.clone();
        pose.set_link(LinkState::Searching, None);
        let thread = std::thread::Builder::new()
            .name("tracker".into())
            .spawn(move || run(pose2, stop2, log))
            .ok();
        Tracker {
            stop,
            thread,
            pose,
            finished: false,
        }
    }

    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        SENSOR_BLOCKED.store(false, Ordering::Relaxed);
        self.pose.set_link(LinkState::Off, None);
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        self.finish();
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

/// Validates one sensor reading, filters it and hands it to the pose.
fn deliver(pose: &HeadPose, filter: &mut filter::OrientationFilter, sample: &filter::MotionSample) {
    if let Err(why) = stats::check_motion(sample.rotation_vector, sample.angular_velocity) {
        pose.note_invalid(why);
        return;
    }
    let (sensor, head) = filter.process_quaternions(sample);
    // A rejected sample is counted by the pose; nothing more to do with it here.
    let _ = pose.on_orientation(head, Some(sensor));
}

#[cfg(windows)]
fn run(pose: Arc<HeadPose>, stop: Arc<AtomicBool>, log: Box<dyn Fn(String) + Send>) {
    use filter::{FilterConfig, OrientationFilter};
    use stats::{Backoff, SILENT_RECONNECT_SECONDS};
    let mut said_missing = false;
    let mut search = Backoff::new(SEARCH_BACKOFF_MS.0, SEARCH_BACKOFF_MS.1);
    let mut retry = Backoff::new(RETRY_BACKOFF_MS.0, RETRY_BACKOFF_MS.1);
    while !stop.load(Ordering::Relaxed) {
        pose.set_link(LinkState::Searching, None);
        let found = hid::find_head_trackers();
        let Some(candidate) = found.into_iter().next() else {
            if !said_missing {
                log("Tracker: no head tracker found yet; looking every few seconds".into());
                said_missing = true;
            }
            let blocked = !repair::blocked_sensors().is_empty();
            if blocked && !SENSOR_BLOCKED.load(Ordering::Relaxed) {
                log("Tracker: Windows could not start the headphones' motion sensor (code 10); Fix tracker repairs it".into());
            }
            SENSOR_BLOCKED.store(blocked, Ordering::Relaxed);
            nap(&stop, search.next_delay());
            continue;
        };
        SENSOR_BLOCKED.store(false, Ordering::Relaxed);
        said_missing = false;
        search.reset();
        let name = if candidate.product.is_empty() {
            "headphones".to_string()
        } else {
            candidate.product.clone()
        };
        pose.set_link(LinkState::Connecting, Some(name.clone()));
        let reader_stop = Arc::new(AtomicBool::new(false));
        let pose2 = pose.clone();
        let mut filter = OrientationFilter::new(FilterConfig::unsmoothed());
        let result = hid::connect(&candidate, reader_stop.clone(), move |sample| {
            deliver(&pose2, &mut filter, &sample)
        });
        match result {
            Ok(reader) => {
                pose.set_link(LinkState::Connected, None);
                log(format!("Tracker: reading the motion sensor of {}", name));
                let mut silent = false;
                while !stop.load(Ordering::Relaxed) && !reader.is_finished() {
                    nap(&stop, 100);
                    if pose.silence_seconds() > SILENT_RECONNECT_SECONDS {
                        silent = true;
                        break;
                    }
                }
                let delivered = pose.connection_has_samples();
                reader_stop.store(true, Ordering::SeqCst);
                let _ = reader.join();
                if !stop.load(Ordering::Relaxed) {
                    pose.set_link(LinkState::Disconnected, None);
                    if silent {
                        log(format!(
                            "Tracker: the motion sensor sent nothing for {:.0} s; reopening it",
                            SILENT_RECONNECT_SECONDS
                        ));
                    } else {
                        log("Tracker: the motion sensor went away; looking again".into());
                    }
                    if delivered {
                        retry.reset();
                    }
                    nap(&stop, retry.next_delay());
                }
            }
            Err(e) => {
                pose.set_link(LinkState::Disconnected, None);
                log(format!("Tracker: {}", e));
                nap(&stop, retry.next_delay());
            }
        }
    }
}

#[cfg(not(windows))]
fn run(pose: Arc<HeadPose>, stop: Arc<AtomicBool>, log: Box<dyn Fn(String) + Send>) {
    pose.set_link(LinkState::Unavailable, None);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pose::ManualClock;
    use filter::{FilterConfig, MotionSample, OrientationFilter};
    use math::Vec3;
    use stats::TrackerState;

    #[test]
    fn deliver_rejects_corrupt_readings_before_the_filter() {
        let clock = ManualClock::default();
        let pose = HeadPose::with_clock(Box::new(clock.clone()));
        let mut f = OrientationFilter::new(FilterConfig::unsmoothed());
        let good = MotionSample {
            rotation_vector: Vec3::new(0.0, 0.0, 0.2),
            angular_velocity: Some(Vec3::default()),
            received_at: 0.0,
        };
        deliver(&pose, &mut f, &good);
        clock.advance(0.02);
        deliver(
            &pose,
            &mut f,
            &MotionSample {
                rotation_vector: Vec3::new(f64::NAN, 0.0, 0.0),
                ..good
            },
        );
        deliver(
            &pose,
            &mut f,
            &MotionSample {
                rotation_vector: Vec3::new(0.0, 0.0, 9.0),
                ..good
            },
        );
        deliver(
            &pose,
            &mut f,
            &MotionSample {
                angular_velocity: Some(Vec3::new(f64::INFINITY, 0.0, 0.0)),
                ..good
            },
        );
        let d = pose.diagnostics();
        assert_eq!(d.counters.accepted, 1);
        assert_eq!(d.counters.non_finite, 2);
        assert_eq!(d.counters.out_of_range, 1);
        assert!(d.sensor.is_some());
    }

    #[test]
    fn tracker_reports_its_state_and_off_when_stopped() {
        let pose = Arc::new(HeadPose::default());
        let t = Tracker::start(pose.clone(), Box::new(|_| {}));
        #[cfg(not(windows))]
        {
            // The thread reports Unavailable as it starts; allow a slow machine time.
            let mut state = pose.diagnostics().state.unwrap();
            for _ in 0..200 {
                if state == TrackerState::Unavailable {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
                state = pose.diagnostics().state.unwrap();
            }
            assert_eq!(state, TrackerState::Unavailable);
        }
        #[cfg(windows)]
        let state = pose.diagnostics().state.unwrap();
        #[cfg(windows)]
        assert_ne!(state, TrackerState::Off);
        t.stop();
        assert_eq!(pose.diagnostics().state, Some(TrackerState::Off));
    }
}
