//! Tracking reliability bookkeeping: the connection state machine, update-rate and
//! jitter monitoring, sample validation, reconnect backoff and the diagnostics snapshot.
//! Platform independent, so all of it is unit tested on any system.

use super::math::{quaternion_to_euler, Quaternion, Vec3};
use serde_json::{json, Value};

/// No sample for this long: the stream counts as stalled and the pose is held.
pub const STALL_SECONDS: f64 = 0.30;
/// Prediction fades out between this sample age and `STALL_SECONDS`, so a late sample
/// never lets the scene run on.
pub const PREDICT_FADE_START: f64 = 0.15;
/// After this long without samples the held pose eases back to the recentered front.
pub const EASE_AFTER_SECONDS: f64 = 3.0;
/// Time constant of that ease.
pub const EASE_SECONDS: f64 = 2.0;
/// Connected but silent this long: the tracker closes and reopens the sensor.
pub const SILENT_RECONNECT_SECONDS: f64 = 6.0;
/// Deliveries closer together than this are duplicates and say nothing new.
pub const DUPLICATE_SECONDS: f64 = 0.005;
/// Faster than any head can turn (about 2000 deg/s): such a jump is a bad sample.
pub const MAX_HEAD_RATE: f64 = 35.0;
/// This many implausible jumps in a row are taken as the sensor resetting its reference
/// frame, and the pose is re-anchored instead of rejecting samples forever.
pub const JUMPS_BEFORE_DISCONTINUITY: u32 = 3;
/// How far a quaternion's length may be from 1 before the sample is rejected.
pub const UNIT_TOLERANCE: f64 = 0.01;
/// A rotation vector is axis * angle with the angle at most pi; allow a full turn plus a
/// margin for sensor scaling before calling it corrupt.
pub const MAX_ROTATION_VECTOR: f64 = 2.0 * std::f64::consts::PI + 0.1;

/// What the tracker thread is doing with the sensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// No tracker running (spatial audio off or tracking not started).
    Off,
    /// This system has no head tracker support (not Windows).
    #[cfg_attr(windows, allow(dead_code))]
    Unavailable,
    /// Looking for a headphone motion sensor.
    Searching,
    /// Found one; opening it and switching it on.
    Connecting,
    /// Open and reading.
    Connected,
    /// It went away or could not be opened; waiting before trying again.
    Disconnected,
}

/// The state reported to the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackerState {
    Off,
    Unavailable,
    Searching,
    Connecting,
    Streaming,
    Stalled,
    Disconnected,
}

impl TrackerState {
    pub fn name(self) -> &'static str {
        match self {
            TrackerState::Off => "Off",
            TrackerState::Unavailable => "Unavailable",
            TrackerState::Searching => "Searching",
            TrackerState::Connecting => "Connecting",
            TrackerState::Streaming => "Streaming",
            TrackerState::Stalled => "Stalled",
            TrackerState::Disconnected => "Disconnected",
        }
    }
}

/// Combines what the tracker thread says with how fresh the samples are.
/// `since_link` is how long the link has been in its state; `sample_age` is the age of the
/// newest sample received on this connection, if any.
pub fn derive_state(link: LinkState, since_link: f64, sample_age: Option<f64>) -> TrackerState {
    match link {
        LinkState::Off => TrackerState::Off,
        LinkState::Unavailable => TrackerState::Unavailable,
        LinkState::Searching => TrackerState::Searching,
        LinkState::Connecting => TrackerState::Connecting,
        LinkState::Disconnected => TrackerState::Disconnected,
        LinkState::Connected => match sample_age {
            Some(age) if age < STALL_SECONDS => TrackerState::Streaming,
            Some(_) => TrackerState::Stalled,
            // Open, waiting for the first sample.
            None if since_link < STALL_SECONDS * 4.0 => TrackerState::Connecting,
            None => TrackerState::Stalled,
        },
    }
}

/// Rolling sample-interval statistics over the last `WINDOW` deliveries. Fixed size, no
/// allocation.
#[derive(Clone, Debug)]
pub struct RateMonitor {
    intervals: [f64; RateMonitor::WINDOW],
    len: usize,
    pos: usize,
}

impl Default for RateMonitor {
    fn default() -> Self {
        RateMonitor {
            intervals: [0.0; RateMonitor::WINDOW],
            len: 0,
            pos: 0,
        }
    }
}

impl RateMonitor {
    pub const WINDOW: usize = 64;

    pub fn clear(&mut self) {
        self.len = 0;
        self.pos = 0;
    }

    pub fn push(&mut self, interval: f64) {
        if !(interval.is_finite() && interval > 0.0) {
            return;
        }
        self.intervals[self.pos] = interval;
        self.pos = (self.pos + 1) % Self::WINDOW;
        self.len = (self.len + 1).min(Self::WINDOW);
    }

    fn values(&self) -> &[f64] {
        &self.intervals[..self.len]
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.len
    }

    /// Mean interval in seconds.
    pub fn mean(&self) -> Option<f64> {
        if self.len == 0 {
            return None;
        }
        Some(self.values().iter().sum::<f64>() / self.len as f64)
    }

    /// Median interval in seconds; robust against the odd gap. Sorts a copy on the stack.
    pub fn median(&self) -> Option<f64> {
        if self.len == 0 {
            return None;
        }
        let mut v = [0.0; Self::WINDOW];
        v[..self.len].copy_from_slice(self.values());
        let v = &mut v[..self.len];
        v.sort_by(|a, b| a.total_cmp(b));
        Some(if self.len % 2 == 1 {
            v[self.len / 2]
        } else {
            0.5 * (v[self.len / 2 - 1] + v[self.len / 2])
        })
    }

    /// Deliveries per second over the window.
    pub fn rate_hz(&self) -> Option<f64> {
        self.mean().filter(|m| *m > 0.0).map(|m| 1.0 / m)
    }

    /// Standard deviation of the intervals, in milliseconds (needs two intervals).
    pub fn jitter_ms(&self) -> Option<f64> {
        if self.len < 2 {
            return None;
        }
        let m = self.mean()?;
        let var =
            self.values().iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (self.len - 1) as f64;
        Some(var.sqrt() * 1000.0)
    }

    /// Samples probably lost in a gap of `interval`, judged against the median interval.
    /// An estimate: the sensor does not number its reports.
    pub fn missed_in(&self, interval: f64) -> u64 {
        let Some(m) = self.median() else { return 0 };
        if self.len < 8 || m <= 0.0 || interval < 1.8 * m {
            return 0;
        }
        ((interval / m).round() as u64).saturating_sub(1)
    }
}

/// Why a sample was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    /// NaN or infinity anywhere in the sample.
    NonFinite,
    /// The quaternion's length is not 1 within `UNIT_TOLERANCE`, or the rotation vector is
    /// longer than any rotation.
    OutOfRange,
    /// Turned faster than a head can.
    Jump,
}

/// Checks a raw sensor reading before it reaches the filter.
pub fn check_motion(rotation_vector: Vec3, angular_velocity: Option<Vec3>) -> Result<(), Invalid> {
    if !rotation_vector.is_finite() || angular_velocity.map(|v| !v.is_finite()).unwrap_or(false) {
        return Err(Invalid::NonFinite);
    }
    if rotation_vector.length() > MAX_ROTATION_VECTOR {
        return Err(Invalid::OutOfRange);
    }
    Ok(())
}

/// Checks an orientation quaternion; returns it normalized when it is close enough to unit
/// length.
pub fn check_quaternion(q: Quaternion) -> Result<Quaternion, Invalid> {
    if !q.is_finite() {
        return Err(Invalid::NonFinite);
    }
    let n = q.norm();
    if (n - 1.0).abs() > UNIT_TOLERANCE {
        return Err(Invalid::OutOfRange);
    }
    Ok(Quaternion {
        w: q.w / n,
        x: q.x / n,
        y: q.y / n,
        z: q.z / n,
    })
}

/// Sample counters for one engine session.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counters {
    /// Samples used.
    pub accepted: u64,
    /// Deliveries too close to the previous one to use (ignored, not errors).
    pub duplicates: u64,
    pub non_finite: u64,
    pub out_of_range: u64,
    pub jumps: u64,
    /// Times the sensor's frame jumped for good and the pose was re-anchored.
    pub discontinuities: u64,
    /// Estimated from gaps in the delivery timing.
    pub estimated_missed: u64,
    /// Gaps longer than `STALL_SECONDS`.
    pub stalls: u64,
    /// Connections after the first one in this session.
    pub reconnects: u64,
}

impl Counters {
    pub fn invalid(&self) -> u64 {
        self.non_finite + self.out_of_range + self.jumps
    }

    pub fn note(&mut self, why: Invalid) {
        match why {
            Invalid::NonFinite => self.non_finite += 1,
            Invalid::OutOfRange => self.out_of_range += 1,
            Invalid::Jump => self.jumps += 1,
        }
    }
}

/// Exponential reconnect delay: base, 2x base, 4x base ... up to max (milliseconds).
#[derive(Clone, Debug)]
pub struct Backoff {
    base: u64,
    max: u64,
    attempt: u32,
}

impl Backoff {
    pub fn new(base_ms: u64, max_ms: u64) -> Self {
        Backoff {
            base: base_ms.max(1),
            max: max_ms.max(base_ms.max(1)),
            attempt: 0,
        }
    }

    pub fn next_delay(&mut self) -> u64 {
        let shift = self.attempt.min(20);
        self.attempt = self.attempt.saturating_add(1);
        self.base.saturating_mul(1u64 << shift).min(self.max)
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    #[cfg(test)]
    pub fn attempts(&self) -> u32 {
        self.attempt
    }
}

/// One orientation, in both forms.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Orientation {
    pub q: Quaternion,
}

impl Orientation {
    pub fn to_json(&self) -> Value {
        let e = quaternion_to_euler(self.q);
        json!({
            "quaternion": { "w": self.q.w, "x": self.q.x, "y": self.q.y, "z": self.q.z },
            "yaw": e.yaw, "pitch": e.pitch, "roll": e.roll,
        })
    }
}

/// Everything the `tracking` event reports.
#[derive(Clone, Debug, Default)]
pub struct TrackingSnapshot {
    pub state: Option<TrackerState>,
    pub device: Option<String>,
    pub enabled: bool,
    /// Sensor orientation after axis mapping, before centering (None before any sample).
    pub sensor: Option<Orientation>,
    /// Filtered orientation relative to front.
    pub filtered: Option<Orientation>,
    /// Filtered plus prediction, relative to front, as of the snapshot.
    pub predicted: Option<Orientation>,
    /// What the renderer received last (after sensitivity, inversion and axis enables),
    /// in degrees.
    pub output: (f64, f64, f64),
    pub rate_hz: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub sample_age_ms: Option<f64>,
    pub angular_speed_dps: f64,
    pub counters: Counters,
    pub prediction_ms: f64,
    pub filter_delay_ms: f64,
    pub output_smoothing_ms: f64,
    /// sensor period / 2 + filter delay + output smoothing - prediction.
    pub estimated_delay_ms: Option<f64>,
    /// How long ago the pose was last re-anchored (reconnect, frame jump, long silence).
    pub reanchored_at_ms: Option<f64>,
}

fn opt_orientation(o: &Option<Orientation>) -> Value {
    o.as_ref().map(Orientation::to_json).unwrap_or(Value::Null)
}

impl TrackingSnapshot {
    pub fn to_json(&self) -> Value {
        let c = &self.counters;
        json!({
            "state": self.state.map(TrackerState::name).unwrap_or("Off"),
            "device": self.device,
            "enabled": self.enabled,
            "sensor": opt_orientation(&self.sensor),
            "filtered": opt_orientation(&self.filtered),
            "predicted": opt_orientation(&self.predicted),
            "output": { "yaw": self.output.0, "pitch": self.output.1, "roll": self.output.2 },
            "measured": {
                "rateHz": self.rate_hz,
                "jitterMs": self.jitter_ms,
                "sampleAgeMs": self.sample_age_ms,
                "angularSpeedDps": self.angular_speed_dps,
                "accepted": c.accepted,
                "duplicates": c.duplicates,
                "invalid": c.invalid(),
                "nonFinite": c.non_finite,
                "outOfRange": c.out_of_range,
                "jumps": c.jumps,
                "discontinuities": c.discontinuities,
                "stalls": c.stalls,
                "reconnects": c.reconnects,
                "reanchoredAgoMs": self.reanchored_at_ms,
            },
            "estimated": {
                "missedSamples": c.estimated_missed,
                "filterDelayMs": self.filter_delay_ms,
                "outputSmoothingMs": self.output_smoothing_ms,
                "predictionMs": self.prediction_ms,
                "trackingDelayMs": self.estimated_delay_ms,
                "basis": "sensor period/2 + filter delay + output smoothing - prediction; excludes the headphones' own sensor and Bluetooth delay, which are unavailable",
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_machine_follows_link_and_sample_age() {
        assert_eq!(derive_state(LinkState::Off, 0.0, None), TrackerState::Off);
        assert_eq!(
            derive_state(LinkState::Searching, 5.0, Some(0.01)),
            TrackerState::Searching
        );
        assert_eq!(
            derive_state(LinkState::Connecting, 0.0, None),
            TrackerState::Connecting
        );
        assert_eq!(
            derive_state(LinkState::Connected, 0.1, None),
            TrackerState::Connecting
        );
        assert_eq!(
            derive_state(LinkState::Connected, 3.0, None),
            TrackerState::Stalled
        );
        assert_eq!(
            derive_state(LinkState::Connected, 3.0, Some(0.02)),
            TrackerState::Streaming
        );
        assert_eq!(
            derive_state(LinkState::Connected, 3.0, Some(0.5)),
            TrackerState::Stalled
        );
        assert_eq!(
            derive_state(LinkState::Disconnected, 0.0, Some(0.02)),
            TrackerState::Disconnected
        );
        assert_eq!(
            derive_state(LinkState::Unavailable, 0.0, None).name(),
            "Unavailable"
        );
    }

    #[test]
    fn rate_and_jitter() {
        let mut m = RateMonitor::default();
        assert_eq!(m.rate_hz(), None);
        assert_eq!(m.jitter_ms(), None);
        for _ in 0..100 {
            m.push(0.04);
        }
        assert_eq!(m.count(), RateMonitor::WINDOW);
        assert!((m.rate_hz().unwrap() - 25.0).abs() < 1e-9);
        assert!(m.jitter_ms().unwrap() < 1e-6);
        // Alternating 30/50 ms: mean 40 ms, standard deviation about 10 ms.
        m.clear();
        for i in 0..64 {
            m.push(if i % 2 == 0 { 0.03 } else { 0.05 });
        }
        assert!((m.rate_hz().unwrap() - 25.0).abs() < 1e-6);
        let j = m.jitter_ms().unwrap();
        assert!((j - 10.0).abs() < 0.2, "jitter {}", j);
        // Garbage intervals are ignored.
        m.push(f64::NAN);
        m.push(-1.0);
        assert_eq!(m.count(), 64);
    }

    #[test]
    fn missed_samples_are_estimated_from_gaps() {
        let mut m = RateMonitor::default();
        assert_eq!(m.missed_in(1.0), 0); // no history, no guess
        for _ in 0..20 {
            m.push(0.01);
        }
        assert!((m.median().unwrap() - 0.01).abs() < 1e-12);
        assert_eq!(m.missed_in(0.012), 0);
        assert_eq!(m.missed_in(0.04), 3);
    }

    #[test]
    fn validation_rejects_bad_samples() {
        assert_eq!(check_motion(Vec3::new(0.1, 0.2, 0.3), None), Ok(()));
        assert_eq!(
            check_motion(Vec3::new(f64::NAN, 0.0, 0.0), None),
            Err(Invalid::NonFinite)
        );
        assert_eq!(
            check_motion(
                Vec3::new(0.0, 0.0, 0.0),
                Some(Vec3::new(0.0, f64::INFINITY, 0.0))
            ),
            Err(Invalid::NonFinite)
        );
        assert_eq!(
            check_motion(Vec3::new(10.0, 0.0, 0.0), None),
            Err(Invalid::OutOfRange)
        );
        assert!(check_quaternion(Quaternion::new(1.0, 0.0, 0.0, 0.0)).is_ok());
        let slightly = check_quaternion(Quaternion::new(1.005, 0.0, 0.0, 0.0)).unwrap();
        assert!((slightly.norm() - 1.0).abs() < 1e-12);
        assert_eq!(
            check_quaternion(Quaternion::new(0.5, 0.0, 0.0, 0.0)),
            Err(Invalid::OutOfRange)
        );
        assert_eq!(
            check_quaternion(Quaternion::new(f64::NAN, 0.0, 0.0, 0.0)),
            Err(Invalid::NonFinite)
        );
        let mut c = Counters::default();
        c.note(Invalid::Jump);
        c.note(Invalid::NonFinite);
        assert_eq!(c.invalid(), 2);
    }

    #[test]
    fn backoff_doubles_up_to_the_cap_and_resets() {
        let mut b = Backoff::new(1000, 6000);
        assert_eq!(b.next_delay(), 1000);
        assert_eq!(b.next_delay(), 2000);
        assert_eq!(b.next_delay(), 4000);
        assert_eq!(b.next_delay(), 6000);
        assert_eq!(b.next_delay(), 6000);
        for _ in 0..100 {
            b.next_delay();
        }
        assert_eq!(b.next_delay(), 6000);
        b.reset();
        assert_eq!(b.attempts(), 0);
        assert_eq!(b.next_delay(), 1000);
    }

    #[test]
    fn snapshot_json_labels_measured_and_estimated() {
        let s = TrackingSnapshot {
            state: Some(TrackerState::Streaming),
            rate_hz: Some(50.0),
            estimated_delay_ms: Some(12.0),
            ..Default::default()
        };
        let v = s.to_json();
        assert_eq!(v["state"], "Streaming");
        assert_eq!(v["measured"]["rateHz"], 50.0);
        assert_eq!(v["estimated"]["trackingDelayMs"], 12.0);
        assert!(v["sensor"].is_null());
    }
}
