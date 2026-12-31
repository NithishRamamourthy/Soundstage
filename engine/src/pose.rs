//! Turns the tracker's orientation samples (25 to 100 a second) into a smooth, slightly
//! predicted head pose for the renderer.
//!
//! Everything is kept as unit quaternions; yaw, pitch and roll exist only at the
//! `HeadProvider` boundary, so turning past 180 degrees or looking far up never makes the
//! scene spin or flip.
//!
//! Writers (the tracker thread, and the command thread for settings and recentering) hold
//! a mutex and publish a small snapshot through a sequence lock. The audio thread's
//! `get_pose` only reads atomics: no lock, no allocation, no waiting.
//!
//! Per sample (writer side):
//!   - validation: non-finite or non-unit quaternions and turns faster than a head can are
//!     rejected and counted; a run of such jumps means the sensor reset its frame, and the
//!     pose is re-anchored instead.
//!   - noise: a One-Euro filter (slerp with a cutoff that rises with angular speed).
//!   - velocity: body-frame angular velocity from successive samples, smoothed, following
//!     decelerations faster so prediction does not overshoot when the head stops.
//!   - front: a reference orientation split into its heading (the turn about the
//!     vertical) and its tilt, so pose = heading^-1 * orientation * tilt^-1. A turn about
//!     the vertical then reads as pure yaw and a nod as pure pitch whatever the head's pose
//!     at recentering, as with the old per-angle offsets. Recentering sets both;
//!     auto-center slerps the heading slowly toward where the head points while steady.
//!   - continuity: after a reconnect, a frame reset or a long silence, the reference is
//!     re-anchored so the new samples continue from the pose currently shown.
//!
//! Per audio block (reader side): prediction by integrating the angular velocity over the
//! sample age plus the horizon, clamped in rate and angle and faded out when samples are
//! late; hold when they stop; ease back to front after a longer silence; final slerp
//! smoothing; then sensitivity, inversion and axis enables.

use crate::dsp::HeadProvider;
use crate::tracker::config::{TrackingConfig, Tuning, ONE_EURO_BETA, ONE_EURO_SPEED_CUTOFF};
use crate::tracker::math::*;
use crate::tracker::stats::*;
use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Seconds on a monotonic clock. Injectable so tests can control time.
pub trait Clock: Send + Sync {
    fn now(&self) -> f64;
}

pub struct MonotonicClock(Instant);

impl Default for MonotonicClock {
    fn default() -> Self {
        MonotonicClock(Instant::now())
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
}

/// A clock that only moves when told to; for tests and the self-test.
#[derive(Clone, Default)]
pub struct ManualClock(Arc<AtomicU64>);

impl ManualClock {
    pub fn set(&self, t: f64) {
        self.0.store(t.to_bits(), Ordering::SeqCst);
    }
    pub fn advance(&self, dt: f64) {
        self.set(self.now() + dt);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::SeqCst))
    }
}

/// Prediction never looks further ahead than this (seconds).
const MAX_AHEAD: f64 = 0.25;
/// Nor turns the head further than this (radians, 30 degrees).
const MAX_PREDICT_ANGLE: f64 = 30.0 * std::f64::consts::PI / 180.0;
/// Angular velocity used for prediction is capped (rad/s, about 570 deg/s).
const MAX_PREDICT_RATE: f64 = 10.0;
/// Velocity smoothing time constant; decelerations are followed faster.
const VELOCITY_TAU: f64 = 0.040;
const DECEL_TAU: f64 = 0.013;
/// Auto-center time constant, as before.
const AUTO_CENTER_SECONDS: f64 = 12.0;
/// Auto-center moves front only while the head turns slower than this (rad/s).
const STEADY_SPEED: f64 = 0.5;
/// After a gap or re-anchor, the output blends over at least this time constant ...
const RESUME_TAU: f64 = 0.080;
/// ... for this long.
const RESUME_SECONDS: f64 = 0.25;
/// Longest prediction horizon accepted from settings (seconds).
const MAX_HORIZON: f64 = 0.25;

/// What the audio thread needs, published by writers.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Published {
    /// Filtered orientation relative to front.
    rel: Quaternion,
    /// Body-frame angular velocity, rad/s.
    omega: Vec3,
    sample_time: f64,
    has_sample: bool,
    enabled: bool,
    /// PredictionMs in seconds.
    horizon: f64,
    prediction_strength: f64,
    output_tau: f64,
    resume_at: f64,
    sensitivity: f64,
    invert: [bool; 3],
    pitch_on: bool,
    roll_on: bool,
}

impl Default for Published {
    fn default() -> Self {
        let t = Tuning::default();
        Published {
            rel: Quaternion::default(),
            omega: Vec3::default(),
            sample_time: 0.0,
            has_sample: false,
            enabled: true,
            horizon: 0.10,
            prediction_strength: t.prediction_strength,
            output_tau: t.output_tau,
            resume_at: f64::NEG_INFINITY,
            sensitivity: t.sensitivity,
            invert: [false; 3],
            pitch_on: true,
            roll_on: true,
        }
    }
}

const WORDS: usize = 14;

impl Published {
    fn to_words(self) -> [u64; WORDS] {
        let flags = (self.has_sample as u64)
            | (self.enabled as u64) << 1
            | (self.invert[0] as u64) << 2
            | (self.invert[1] as u64) << 3
            | (self.invert[2] as u64) << 4
            | (self.pitch_on as u64) << 5
            | (self.roll_on as u64) << 6;
        [
            self.rel.w.to_bits(),
            self.rel.x.to_bits(),
            self.rel.y.to_bits(),
            self.rel.z.to_bits(),
            self.omega.x.to_bits(),
            self.omega.y.to_bits(),
            self.omega.z.to_bits(),
            self.sample_time.to_bits(),
            flags,
            self.horizon.to_bits(),
            self.prediction_strength.to_bits(),
            self.output_tau.to_bits(),
            self.resume_at.to_bits(),
            self.sensitivity.to_bits(),
        ]
    }

    fn from_words(w: &[u64; WORDS]) -> Published {
        let f = |i: usize| f64::from_bits(w[i]);
        let flags = w[8];
        let bit = |b: u32| flags & (1 << b) != 0;
        Published {
            rel: Quaternion {
                w: f(0),
                x: f(1),
                y: f(2),
                z: f(3),
            },
            omega: Vec3 {
                x: f(4),
                y: f(5),
                z: f(6),
            },
            sample_time: f(7),
            has_sample: bit(0),
            enabled: bit(1),
            invert: [bit(2), bit(3), bit(4)],
            pitch_on: bit(5),
            roll_on: bit(6),
            horizon: f(9),
            prediction_strength: f(10),
            output_tau: f(11),
            resume_at: f(12),
            sensitivity: f(13),
        }
    }
}

/// Single-writer sequence lock over plain words. Writers must be serialised (they hold
/// the pose's mutex); readers never block and never see a torn snapshot.
struct SeqLock {
    seq: AtomicU64,
    words: [AtomicU64; WORDS],
}

impl SeqLock {
    fn new(p: Published) -> Self {
        let w = p.to_words();
        SeqLock {
            seq: AtomicU64::new(0),
            words: std::array::from_fn(|i| AtomicU64::new(w[i])),
        }
    }

    fn write(&self, p: Published) {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        for (slot, v) in self.words.iter().zip(p.to_words()) {
            slot.store(v, Ordering::Relaxed);
        }
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }

    /// A consistent copy, or None if a writer kept getting in the way (bounded retries, so
    /// the audio thread never spins for long).
    fn read(&self) -> Option<Published> {
        for _ in 0..64 {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let mut w = [0u64; WORDS];
            for (o, slot) in w.iter_mut().zip(self.words.iter()) {
                *o = slot.load(Ordering::Relaxed);
            }
            fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) == s1 {
                return Some(Published::from_words(&w));
            }
        }
        None
    }
}

/// Smoothing factor of a first-order low-pass with cutoff `hz` over `dt` seconds (One-Euro).
fn one_euro_alpha(hz: f64, dt: f64) -> f64 {
    if dt <= 0.0 {
        return 0.0;
    }
    if hz <= 0.0 {
        return 0.0;
    }
    let tau = 1.0 / (2.0 * std::f64::consts::PI * hz);
    1.0 / (1.0 + tau / dt)
}

/// `q` turned on by `omega` for `ahead` seconds, with the rate and angle clamped so a
/// sudden movement cannot fling the scene.
fn predict(q: Quaternion, omega: Vec3, ahead: f64) -> Quaternion {
    if ahead.is_nan() || ahead <= 0.0 {
        return q;
    }
    let mut w = omega;
    let speed = w.length();
    if !speed.is_finite() {
        return q;
    }
    if speed > MAX_PREDICT_RATE {
        w = w.scale(MAX_PREDICT_RATE / speed);
    }
    let mut v = w.scale(ahead);
    let angle = v.length();
    if angle > MAX_PREDICT_ANGLE {
        v = v.scale(MAX_PREDICT_ANGLE / angle);
    }
    multiply(q, rotation_vector_to_quaternion(v))
}

/// Where the head points relative to front at `now`, before sensitivity and axis options.
fn target_at(p: &Published, now: f64) -> Quaternion {
    if !p.enabled || !p.has_sample {
        return Quaternion::default();
    }
    let age = (now - p.sample_time).max(0.0);
    if age < STALL_SECONDS {
        // Extrapolate through the gap since the last sample plus the latency budget, fading
        // out as the sample gets late.
        let fade = if age <= PREDICT_FADE_START {
            1.0
        } else {
            (STALL_SECONDS - age) / (STALL_SECONDS - PREDICT_FADE_START)
        };
        let ahead = ((age + p.horizon) * p.prediction_strength).min(MAX_AHEAD) * fade;
        predict(p.rel, p.omega, ahead)
    } else if age < EASE_AFTER_SECONDS {
        p.rel // hold
    } else {
        let w = 1.0 - (-(age - EASE_AFTER_SECONDS) / EASE_SECONDS).exp();
        slerp(p.rel, Quaternion::default(), w)
    }
}

/// Sensitivity, inversion and axis enables; returns (yaw, pitch, roll) in degrees.
fn map_output(p: &Published, q: Quaternion) -> (f64, f64, f64) {
    let q = if (p.sensitivity - 1.0).abs() > 1e-9 {
        power(q, p.sensitivity)
    } else {
        q
    };
    let sign = |inv: bool| if inv { -1.0 } else { 1.0 };
    if !p.pitch_on && !p.roll_on {
        // Yaw only: the turn about the vertical, which stays well defined at any tilt.
        let e = quaternion_to_euler(twist_z(q));
        return (sign(p.invert[0]) * e.yaw, 0.0, 0.0);
    }
    let e = quaternion_to_euler(q);
    let pitch = if p.pitch_on {
        sign(p.invert[1]) * e.pitch
    } else {
        0.0
    };
    let roll = if p.roll_on {
        sign(p.invert[2]) * e.roll
    } else {
        0.0
    };
    (sign(p.invert[0]) * e.yaw, pitch, roll)
}

struct State {
    tuning: Tuning,
    enabled: bool,
    auto_center: bool,
    horizon: f64,
    has_sample: bool,
    /// When the last used sample arrived, and the last valid delivery of any kind.
    last_time: f64,
    last_delivery: f64,
    /// Latest sensor orientation after axis mapping, before centering; diagnostics only.
    sensor: Option<Quaternion>,
    /// Latest accepted orientation, and its One-Euro filtered version.
    raw: Quaternion,
    smooth: Quaternion,
    /// What "straight ahead" currently means: heading (a pure turn about Z) and tilt.
    heading: Quaternion,
    tilt: Quaternion,
    omega: Vec3,
    /// Filtered angular speed (rad/s) that drives the adaptive cutoff.
    speed: f64,
    cutoff_hz: f64,
    reanchor: bool,
    jump_run: u32,
    resume_at: f64,
    reanchored_at: Option<f64>,
    rate: RateMonitor,
    counters: Counters,
    link: LinkState,
    link_since: f64,
    device: Option<String>,
    connection_last_sample: Option<f64>,
    connections: u32,
}

impl Default for State {
    fn default() -> Self {
        let tuning = Tuning::default();
        State {
            tuning,
            enabled: true,
            auto_center: true,
            horizon: 0.10,
            has_sample: false,
            last_time: 0.0,
            last_delivery: 0.0,
            sensor: None,
            raw: Quaternion::default(),
            smooth: Quaternion::default(),
            heading: Quaternion::default(),
            tilt: Quaternion::default(),
            omega: Vec3::default(),
            speed: 0.0,
            cutoff_hz: tuning.min_cutoff_hz,
            reanchor: false,
            jump_run: 0,
            resume_at: f64::NEG_INFINITY,
            reanchored_at: None,
            rate: RateMonitor::default(),
            counters: Counters::default(),
            link: LinkState::Off,
            link_since: 0.0,
            device: None,
            connection_last_sample: None,
            connections: 0,
        }
    }
}

impl State {
    fn published(&self) -> Published {
        Published {
            rel: self.relative(self.smooth),
            // Angular velocity of the orientation, expressed for the relative pose.
            omega: rotate(self.tilt, self.omega),
            sample_time: self.last_time,
            has_sample: self.has_sample,
            enabled: self.enabled,
            horizon: self.horizon,
            prediction_strength: self.tuning.prediction_strength,
            output_tau: self.tuning.output_tau,
            resume_at: self.resume_at,
            sensitivity: self.tuning.sensitivity,
            invert: [
                self.tuning.invert_yaw,
                self.tuning.invert_pitch,
                self.tuning.invert_roll,
            ],
            pitch_on: self.tuning.pitch_enabled,
            roll_on: self.tuning.roll_enabled,
        }
    }

    /// `q` relative to front.
    fn relative(&self, q: Quaternion) -> Quaternion {
        multiply(multiply(conjugate(self.heading), q), conjugate(self.tilt))
    }

    /// Makes `q` front.
    fn set_front(&mut self, q: Quaternion) {
        self.heading = twist_z(q);
        self.tilt = multiply(conjugate(self.heading), q);
    }

    /// Restarts filtering from `q` without touching front.
    fn restart_filter(&mut self, q: Quaternion, now: f64) {
        self.raw = q;
        self.smooth = q;
        self.omega = Vec3::default();
        self.speed = 0.0;
        self.cutoff_hz = self.tuning.min_cutoff_hz;
        self.resume_at = now;
    }
}

pub struct HeadPose {
    clock: Box<dyn Clock>,
    state: Mutex<State>,
    published: SeqLock,
    /// The audio side's smoothed output (quaternion words) and the angles last handed to
    /// the renderer. Written by `get_pose` (and reset/recenter), read by `snapshot`.
    out_q: [AtomicU64; 4],
    out_angles: [AtomicU64; 3],
    samples: AtomicU32,
}

impl Default for HeadPose {
    fn default() -> Self {
        HeadPose::with_clock(Box::new(MonotonicClock::default()))
    }
}

impl HeadPose {
    pub fn with_clock(clock: Box<dyn Clock>) -> Self {
        let identity = Quaternion::default();
        HeadPose {
            clock,
            state: Mutex::new(State::default()),
            published: SeqLock::new(Published::default()),
            out_q: [identity.w, identity.x, identity.y, identity.z]
                .map(|v| AtomicU64::new(v.to_bits())),
            out_angles: [0.0f64; 3].map(|v| AtomicU64::new(v.to_bits())),
            samples: AtomicU32::new(0),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> f64 {
        self.clock.now()
    }

    fn publish(&self, s: &State) {
        self.published.write(s.published());
    }

    fn store_output(&self, q: Quaternion, angles: (f64, f64, f64)) {
        for (slot, v) in self.out_q.iter().zip([q.w, q.x, q.y, q.z]) {
            slot.store(v.to_bits(), Ordering::Relaxed);
        }
        for (slot, v) in self.out_angles.iter().zip([angles.0, angles.1, angles.2]) {
            slot.store(v.to_bits(), Ordering::Relaxed);
        }
    }

    fn load_output_q(&self) -> Quaternion {
        let f = |i: usize| f64::from_bits(self.out_q[i].load(Ordering::Relaxed));
        normalize(Quaternion {
            w: f(0),
            x: f(1),
            y: f(2),
            z: f(3),
        })
    }

    /// Valid deliveries so far (used samples and duplicates); the engine derives the
    /// update rate from it.
    pub fn sample_count(&self) -> u32 {
        self.samples.load(Ordering::Relaxed)
    }

    /// The existing settings: Tracking, AutoCenter and PredictionMs (as seconds).
    pub fn configure(&self, enabled: bool, auto_center: bool, predict_seconds: f64) {
        let mut s = self.lock();
        s.enabled = enabled;
        s.auto_center = auto_center;
        s.horizon = if predict_seconds.is_finite() {
            predict_seconds.clamp(0.0, MAX_HORIZON)
        } else {
            0.10
        };
        self.publish(&s);
    }

    /// The TrackingConfig preferences.
    pub fn set_tuning(&self, config: &TrackingConfig) {
        let mut s = self.lock();
        s.tuning = config.tuning();
        self.publish(&s);
    }

    /// One orientation sample (unit quaternion, already axis-mapped and drift-corrected)
    /// and, for diagnostics, the sensor's own orientation before centering.
    pub fn on_orientation(&self, q: Quaternion, sensor: Option<Quaternion>) -> Result<(), Invalid> {
        let now = self.now();
        let mut s = self.lock();
        let q = match check_quaternion(q) {
            Ok(q) => q,
            Err(e) => {
                s.counters.note(e);
                return Err(e);
            }
        };
        if let Some(r) = sensor.and_then(|r| check_quaternion(r).ok()) {
            s.sensor = Some(r);
        }
        if !s.has_sample {
            // The first sample of a session defines front.
            s.has_sample = true;
            s.set_front(q);
            s.restart_filter(q, now);
            s.resume_at = f64::NEG_INFINITY;
            s.reanchor = false;
            s.jump_run = 0;
            s.last_time = now;
            s.last_delivery = now;
            s.counters.accepted += 1;
            s.connection_last_sample = Some(now);
            self.samples.fetch_add(1, Ordering::Relaxed);
            self.publish(&s);
            return Ok(());
        }
        let dt = now - s.last_time;
        let since_delivery = now - s.last_delivery;
        s.last_delivery = now;
        if dt < DUPLICATE_SECONDS && !s.reanchor {
            // Too close to the last one to say anything about velocity.
            s.counters.duplicates += 1;
            s.connection_last_sample = Some(now);
            self.samples.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        let gap = dt >= STALL_SECONDS;
        if !s.reanchor && !gap {
            // Judged over the time since the previous delivery, so a run of rejected samples
            // cannot make a jump look slow.
            let rate = angle_between(s.raw, q) / since_delivery.max(DUPLICATE_SECONDS);
            if rate > MAX_HEAD_RATE {
                s.jump_run += 1;
                if s.jump_run < JUMPS_BEFORE_DISCONTINUITY {
                    s.counters.note(Invalid::Jump);
                    return Err(Invalid::Jump);
                }
                // Consistently somewhere else: the sensor's frame moved. Continue from
                // the pose shown now rather than rejecting forever.
                s.counters.discontinuities += 1;
                s.reanchor = true;
            }
        }
        s.jump_run = 0;
        if gap {
            s.counters.stalls += 1;
        } else {
            let missed = s.rate.missed_in(dt);
            s.counters.estimated_missed += missed;
            s.rate.push(dt);
        }
        if s.reanchor || dt >= EASE_AFTER_SECONDS {
            // Re-anchor: choose front so this sample reads as exactly the pose shown now
            // (held, eased toward front, or predicted), so the scene does not snap.
            let shown = target_at(&s.published(), now);
            s.heading = multiply(multiply(q, conjugate(s.tilt)), conjugate(shown));
            s.restart_filter(q, now);
            s.reanchor = false;
            s.reanchored_at = Some(now);
        } else if gap {
            // Same frame after a short silence: take the new orientation and let the
            // output blend over to it.
            s.restart_filter(q, now);
        } else {
            let inst = angular_velocity(s.raw, q, dt);
            s.raw = q;
            let inst_speed = inst.length();
            let tau = if inst_speed < s.omega.length() {
                DECEL_TAU
            } else {
                VELOCITY_TAU
            };
            let a = 1.0 - (-dt / tau).exp();
            s.omega = Vec3::new(
                s.omega.x + (inst.x - s.omega.x) * a,
                s.omega.y + (inst.y - s.omega.y) * a,
                s.omega.z + (inst.z - s.omega.z) * a,
            );
            // One-Euro: the cutoff rises with (filtered) angular speed.
            s.speed += (inst_speed - s.speed) * one_euro_alpha(ONE_EURO_SPEED_CUTOFF, dt);
            s.cutoff_hz = s.tuning.min_cutoff_hz + ONE_EURO_BETA * s.speed;
            s.smooth = slerp(s.smooth, q, one_euro_alpha(s.cutoff_hz, dt));
            if s.enabled && s.auto_center && s.speed < STEADY_SPEED {
                // Let front drift slowly toward where the head points (yaw only), which
                // also absorbs gyro drift.
                let rel = s.relative(s.smooth);
                let k = 1.0 - (-dt / AUTO_CENTER_SECONDS).exp();
                s.heading = slerp(s.heading, multiply(s.heading, twist_z(rel)), k);
            }
        }
        s.last_time = now;
        s.counters.accepted += 1;
        s.connection_last_sample = Some(now);
        self.samples.fetch_add(1, Ordering::Relaxed);
        self.publish(&s);
        Ok(())
    }

    /// Counts a sample the tracker rejected before it reached the pose.
    pub fn note_invalid(&self, why: Invalid) {
        self.lock().counters.note(why);
    }

    /// What the tracker thread is doing. A new connection re-anchors on its first sample,
    /// so the scene continues from where it was.
    pub fn set_link(&self, link: LinkState, device: Option<String>) {
        let now = self.now();
        let mut s = self.lock();
        match link {
            LinkState::Connecting => {
                if s.has_sample {
                    s.reanchor = true;
                }
                s.connection_last_sample = None;
            }
            LinkState::Connected => {
                if s.connections > 0 {
                    s.counters.reconnects += 1;
                }
                s.connections += 1;
                s.connection_last_sample = None;
            }
            _ => {}
        }
        if device.is_some() {
            s.device = device;
        } else if matches!(
            link,
            LinkState::Off | LinkState::Unavailable | LinkState::Searching
        ) {
            s.device = None;
        }
        s.link = link;
        s.link_since = now;
    }

    /// Seconds since the current connection last delivered a sample (or since it opened).
    pub fn silence_seconds(&self) -> f64 {
        let now = self.now();
        let s = self.lock();
        now - s.connection_last_sample.unwrap_or(s.link_since)
    }

    /// Whether the current connection has delivered any sample.
    pub fn connection_has_samples(&self) -> bool {
        self.lock().connection_last_sample.is_some()
    }

    /// Forgets all samples and counters; the next sample defines "front".
    pub fn reset(&self) {
        let mut s = self.lock();
        s.has_sample = false;
        s.sensor = None;
        s.omega = Vec3::default();
        s.speed = 0.0;
        s.reanchor = false;
        s.jump_run = 0;
        s.resume_at = f64::NEG_INFINITY;
        s.reanchored_at = None;
        s.rate.clear();
        s.counters = Counters::default();
        s.connection_last_sample = None;
        s.connections = 0;
        self.publish(&s);
        self.store_output(Quaternion::default(), (0.0, 0.0, 0.0));
    }

    /// Makes the current head direction the new "front".
    pub fn recenter(&self) {
        let mut s = self.lock();
        if !s.has_sample {
            return;
        }
        let q = s.smooth;
        s.set_front(q);
        self.publish(&s);
        self.store_output(Quaternion::default(), (0.0, 0.0, 0.0));
    }

    /// The angles last handed to the renderer (degrees).
    pub fn snapshot(&self) -> (f64, f64, f64) {
        let f = |i: usize| f64::from_bits(self.out_angles[i].load(Ordering::Relaxed));
        (f(0), f(1), f(2))
    }

    /// Where the head points now (yaw, pitch, roll in degrees) for the game view, without the
    /// scene's sensitivity and axis options. None while tracking is off or has no sample yet.
    pub fn head_angles(&self) -> Option<(f64, f64, f64)> {
        let mut p = self.published.read()?;
        if !p.enabled || !p.has_sample {
            return None;
        }
        p.sensitivity = 1.0;
        p.invert = [false; 3];
        p.pitch_on = true;
        p.roll_on = true;
        Some(map_output(&p, target_at(&p, self.now())))
    }

    /// Everything the `tracking` event reports.
    pub fn diagnostics(&self) -> TrackingSnapshot {
        let now = self.now();
        let s = self.lock();
        let p = s.published();
        let period = s.rate.mean();
        let filter_delay_ms = 1000.0 / (2.0 * std::f64::consts::PI * s.cutoff_hz.max(1e-6));
        let output_smoothing_ms = s.tuning.output_tau * 1000.0;
        let strength = s.tuning.prediction_strength;
        let prediction_ms = if s.enabled {
            s.horizon * strength * 1000.0
        } else {
            0.0
        };
        // On average a sample is half a period old; extrapolating across that gap covers
        // `strength` of it.
        let estimated_delay_ms = period.filter(|_| s.enabled && s.has_sample).map(|m| {
            m * 500.0 * (1.0 - strength.min(1.0)) + filter_delay_ms + output_smoothing_ms
                - prediction_ms
        });
        TrackingSnapshot {
            state: Some(derive_state(
                s.link,
                now - s.link_since,
                s.connection_last_sample.map(|t| now - t),
            )),
            device: s.device.clone(),
            enabled: s.enabled,
            sensor: s.sensor.map(|q| Orientation { q }),
            filtered: s.has_sample.then_some(Orientation { q: p.rel }),
            predicted: s.has_sample.then(|| Orientation {
                q: target_at(&p, now),
            }),
            output: self.snapshot(),
            rate_hz: s.rate.rate_hz(),
            jitter_ms: s.rate.jitter_ms(),
            sample_age_ms: s.has_sample.then(|| (now - s.last_time) * 1000.0),
            angular_speed_dps: s.speed.to_degrees(),
            counters: s.counters,
            prediction_ms,
            filter_delay_ms,
            output_smoothing_ms,
            estimated_delay_ms,
            reanchored_at_ms: s.reanchored_at.map(|t| (now - t) * 1000.0),
        }
    }
}

impl HeadProvider for HeadPose {
    /// Lock-free: called on the audio thread.
    fn get_pose(&self, dt: f64) -> (f64, f64, f64) {
        let Some(p) = self.published.read() else {
            return self.snapshot(); // a writer kept the lock busy: hold the last pose
        };
        let now = self.now();
        let target = target_at(&p, now);
        let mut tau = p.output_tau;
        if now - p.resume_at < RESUME_SECONDS {
            tau = tau.max(RESUME_TAU);
        }
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let k = if tau <= 0.0 {
            1.0
        } else {
            1.0 - (-dt / tau).exp()
        };
        let out = slerp(self.load_output_q(), target, k);
        let angles = map_output(&p, out);
        self.store_output(out, angles);
        angles
    }
}

/// A short offline check for `--selftest`: two full turns through +/-180 stay continuous,
/// recentering zeroes the pose and a silent sensor is held.
pub fn selftest_check() -> (bool, String) {
    let clock = ManualClock::default();
    let pose = HeadPose::with_clock(Box::new(clock.clone()));
    pose.configure(true, false, 0.1);
    let mut worst_step: f64 = 0.0;
    let mut last = 0.0;
    for i in 0..=400 {
        let yaw = i as f64 * 1.8; // two full turns at 180 deg/s, 100 Hz
        let _ = pose.on_orientation(
            euler_to_quaternion(Euler {
                yaw,
                pitch: 0.0,
                roll: 0.0,
            }),
            None,
        );
        for _ in 0..10 {
            clock.advance(0.001);
            let (y, _, _) = pose.get_pose(0.001);
            let mut d = y - last;
            d -= 360.0 * (d / 360.0).round();
            worst_step = worst_step.max(d.abs());
            last = y;
        }
    }
    pose.recenter();
    let (y0, _, _) = pose.snapshot();
    clock.advance(1.0);
    let held = pose.get_pose(0.01).0;
    let ok = worst_step < 3.0 && y0.abs() < 1e-9 && held.abs() < 1.0;
    (
        ok,
        format!(
            "head pose: worst step over 720 deg {:.2} deg, recenter {:.1}, held {:.1}",
            worst_step, y0, held
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q_euler(yaw: f64, pitch: f64, roll: f64) -> Quaternion {
        euler_to_quaternion(Euler { yaw, pitch, roll })
    }

    fn rig() -> (ManualClock, HeadPose) {
        let clock = ManualClock::default();
        clock.set(10.0);
        let pose = HeadPose::with_clock(Box::new(clock.clone()));
        (clock, pose)
    }

    /// Runs the audio side for `seconds` in 1 ms blocks; returns the last angles.
    fn run_audio(clock: &ManualClock, pose: &HeadPose, seconds: f64) -> (f64, f64, f64) {
        let steps = (seconds / 0.001).round() as usize;
        let mut last = pose.snapshot();
        for _ in 0..steps {
            clock.advance(0.001);
            last = pose.get_pose(0.001);
        }
        last
    }

    /// Feeds a constant orientation at `hz` for `seconds`, running audio in between.
    fn hold_at(
        clock: &ManualClock,
        pose: &HeadPose,
        q: Quaternion,
        hz: f64,
        seconds: f64,
    ) -> (f64, f64, f64) {
        let n = (seconds * hz).round() as usize;
        let mut last = pose.snapshot();
        for _ in 0..n {
            pose.on_orientation(q, None).unwrap();
            last = run_audio(clock, pose, 1.0 / hz);
        }
        last
    }

    fn wrap(d: f64) -> f64 {
        d - 360.0 * (d / 360.0).round()
    }

    #[test]
    fn first_sample_is_front_and_disabled_tracking_is_front() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        let a = hold_at(&clock, &pose, q_euler(70.0, 10.0, 5.0), 50.0, 0.5);
        assert!(
            a.0.abs() < 1e-6 && a.1.abs() < 1e-6 && a.2.abs() < 1e-6,
            "{:?}",
            a
        );
        let b = hold_at(&clock, &pose, q_euler(100.0, 10.0, 5.0), 50.0, 1.0);
        assert!((b.0 - 30.0).abs() < 0.5, "{:?}", b);
        pose.configure(false, false, 0.1);
        let c = run_audio(&clock, &pose, 0.2);
        assert!(c.0.abs() < 1e-3, "{:?}", c);
    }

    #[test]
    fn full_turns_through_180_are_continuous() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        let mut last = 0.0;
        let mut worst: f64 = 0.0;
        // Three turns at 360 deg/s, 100 Hz samples.
        for i in 0..=300 {
            let yaw = i as f64 * 3.6;
            pose.on_orientation(q_euler(yaw, 0.0, 0.0), None).unwrap();
            for _ in 0..10 {
                clock.advance(0.001);
                let (y, _, _) = pose.get_pose(0.001);
                worst = worst.max(wrap(y - last).abs());
                last = y;
            }
        }
        assert!(worst < 2.0, "largest step {}", worst);
        // And it settles on the true heading (1080 deg == 0) once the turn stops.
        let end = hold_at(&clock, &pose, q_euler(1080.0, 0.0, 0.0), 100.0, 1.0);
        assert!(wrap(end.0).abs() < 0.5, "{:?}", end);
    }

    #[test]
    fn recenter_makes_the_current_direction_front() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, q_euler(0.0, 0.0, 0.0), 50.0, 0.2);
        let a = hold_at(&clock, &pose, q_euler(40.0, 0.0, 0.0), 50.0, 1.0);
        assert!((a.0 - 40.0).abs() < 0.5);
        pose.recenter();
        assert_eq!(pose.snapshot(), (0.0, 0.0, 0.0));
        let b = hold_at(&clock, &pose, q_euler(40.0, 0.0, 0.0), 50.0, 0.5);
        assert!(b.0.abs() < 0.5, "{:?}", b);
        let c = hold_at(&clock, &pose, q_euler(50.0, 0.0, 0.0), 50.0, 1.0);
        assert!((c.0 - 10.0).abs() < 0.5, "{:?}", c);
    }

    #[test]
    fn prediction_leads_a_steady_turn_and_is_clamped() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        // 90 deg/s for one second at 100 Hz.
        let mut truth = 0.0;
        for _ in 0..100 {
            pose.on_orientation(q_euler(truth, 0.0, 0.0), None).unwrap();
            run_audio(&clock, &pose, 0.01);
            truth += 0.9;
        }
        let d = pose.diagnostics();
        let filtered = d.filtered.unwrap();
        let predicted = d.predicted.unwrap();
        let lead = wrap(quaternion_to_euler(predicted.q).yaw - quaternion_to_euler(filtered.q).yaw);
        // About (age 10 ms + horizon 100 ms) * 90 deg/s = 9.9 deg.
        assert!((lead - 9.9).abs() < 1.5, "lead {}", lead);
        // A very fast (but plausible) turn: 1500 deg/s. The lead is capped at 30 deg.
        for _ in 0..30 {
            pose.on_orientation(q_euler(truth, 0.0, 0.0), None).unwrap();
            run_audio(&clock, &pose, 0.01);
            truth += 15.0;
        }
        let d = pose.diagnostics();
        let ang = angle_between(d.filtered.unwrap().q, d.predicted.unwrap().q).to_degrees();
        assert!(ang <= 30.0 + 1e-6, "predicted lead {}", ang);
        // Direct check of the clamp.
        let q = predict(Quaternion::default(), Vec3::new(0.0, 0.0, 50.0), 0.25);
        assert!((angle_between(q, Quaternion::default()) - MAX_PREDICT_ANGLE).abs() < 1e-9);
        // Zero prediction strength: no lead.
        pose.set_tuning(&TrackingConfig {
            prediction_strength: 0.0,
            ..Default::default()
        });
        let d = pose.diagnostics();
        assert!(angle_between(d.filtered.unwrap().q, d.predicted.unwrap().q) < 1e-9);
    }

    #[test]
    fn prediction_does_not_overshoot_after_a_stop() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        let mut truth = 0.0;
        for _ in 0..50 {
            pose.on_orientation(q_euler(truth, 0.0, 0.0), None).unwrap();
            run_audio(&clock, &pose, 0.01);
            truth += 2.0; // 200 deg/s
        }
        // Stop dead; after 100 ms the predicted lead must be nearly gone.
        for _ in 0..10 {
            pose.on_orientation(q_euler(truth, 0.0, 0.0), None).unwrap();
            run_audio(&clock, &pose, 0.01);
        }
        let d = pose.diagnostics();
        let lead = angle_between(d.filtered.unwrap().q, d.predicted.unwrap().q).to_degrees();
        assert!(lead < 1.0, "lead after stop {}", lead);
    }

    #[test]
    fn invalid_samples_are_rejected_and_counted() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, q_euler(0.0, 0.0, 0.0), 50.0, 0.2);
        let base = hold_at(&clock, &pose, q_euler(20.0, 0.0, 0.0), 50.0, 1.0);
        assert_eq!(
            pose.on_orientation(Quaternion::new(f64::NAN, 0.0, 0.0, 0.0), None),
            Err(Invalid::NonFinite)
        );
        assert_eq!(
            pose.on_orientation(Quaternion::new(0.7, 0.0, 0.0, 0.0), None),
            Err(Invalid::OutOfRange)
        );
        // A single spike 150 deg away 20 ms after the last sample: rejected.
        clock.advance(0.02);
        assert_eq!(
            pose.on_orientation(q_euler(170.0, 0.0, 0.0), None),
            Err(Invalid::Jump)
        );
        let after = hold_at(&clock, &pose, q_euler(20.0, 0.0, 0.0), 50.0, 0.2);
        assert!((after.0 - base.0).abs() < 0.2, "{:?} vs {:?}", after, base);
        let c = pose.diagnostics().counters;
        assert_eq!(
            (c.non_finite, c.out_of_range, c.jumps, c.discontinuities),
            (1, 1, 1, 0)
        );
        pose.note_invalid(Invalid::NonFinite);
        assert_eq!(pose.diagnostics().counters.non_finite, 2);
    }

    #[test]
    fn a_lasting_frame_jump_reanchors_without_a_snap() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, q_euler(0.0, 0.0, 0.0), 50.0, 0.2);
        let before = hold_at(&clock, &pose, q_euler(25.0, 0.0, 0.0), 50.0, 1.0);
        // The sensor's frame moves by 120 deg and stays there.
        let mut results = Vec::new();
        for _ in 0..JUMPS_BEFORE_DISCONTINUITY {
            results.push(pose.on_orientation(q_euler(145.0, 0.0, 0.0), None));
            run_audio(&clock, &pose, 0.02);
        }
        assert_eq!(
            results.iter().filter(|r| r.is_err()).count() as u32,
            JUMPS_BEFORE_DISCONTINUITY - 1
        );
        let after = hold_at(&clock, &pose, q_euler(145.0, 0.0, 0.0), 50.0, 0.5);
        assert!(
            (after.0 - before.0).abs() < 1.0,
            "{:?} vs {:?}",
            after,
            before
        );
        // Turning on from there still works.
        let turned = hold_at(&clock, &pose, q_euler(155.0, 0.0, 0.0), 50.0, 1.0);
        assert!((turned.0 - before.0 - 10.0).abs() < 1.0, "{:?}", turned);
        assert_eq!(pose.diagnostics().counters.discontinuities, 1);
    }

    #[test]
    fn silence_holds_then_eases_to_front_and_resumes_without_a_snap() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, q_euler(0.0, 0.0, 0.0), 50.0, 0.2);
        let a = hold_at(&clock, &pose, q_euler(30.0, 0.0, 0.0), 50.0, 1.0);
        assert!((a.0 - 30.0).abs() < 0.5);
        assert_eq!(pose.diagnostics().state, Some(TrackerState::Off));
        pose.set_link(LinkState::Connected, Some("WH-1000XM5".into()));
        pose.on_orientation(q_euler(30.0, 0.0, 0.0), None).unwrap();
        assert_eq!(pose.diagnostics().state, Some(TrackerState::Streaming));
        // Held through a 2 s silence.
        let held = run_audio(&clock, &pose, 2.0);
        assert!((held.0 - 30.0).abs() < 0.5, "{:?}", held);
        assert_eq!(pose.diagnostics().state, Some(TrackerState::Stalled));
        // Eases toward front after EASE_AFTER_SECONDS, smoothly.
        let mut last = held.0;
        for _ in 0..12000 {
            clock.advance(0.001);
            let y = pose.get_pose(0.001).0;
            assert!((y - last).abs() < 0.05, "ease step {} -> {}", last, y);
            last = y;
        }
        assert!(last.abs() < 1.0, "eased to {}", last);
        // The head was really at 50 deg all along; the next sample continues from the
        // eased pose instead of snapping to 50.
        pose.on_orientation(q_euler(50.0, 0.0, 0.0), None).unwrap();
        let y = run_audio(&clock, &pose, 0.02).0;
        assert!((y - last).abs() < 1.0, "resumed at {} from {}", y, last);
        let turned = hold_at(&clock, &pose, q_euler(60.0, 0.0, 0.0), 50.0, 1.0);
        assert!((turned.0 - last - 10.0).abs() < 1.0, "{:?}", turned);
        assert!(pose.diagnostics().counters.stalls >= 1);
    }

    #[test]
    fn a_short_gap_takes_the_true_pose_with_a_blend() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, q_euler(0.0, 0.0, 0.0), 50.0, 0.5);
        run_audio(&clock, &pose, 1.0);
        pose.on_orientation(q_euler(40.0, 0.0, 0.0), None).unwrap();
        // Blends (no instant jump) ...
        let first = run_audio(&clock, &pose, 0.005).0;
        assert!(first < 10.0, "{}", first);
        // ... and arrives at the true heading: within one stream, the frame is trusted.
        let settled = hold_at(&clock, &pose, q_euler(40.0, 0.0, 0.0), 50.0, 0.6).0;
        assert!((settled - 40.0).abs() < 0.5, "{}", settled);
    }

    #[test]
    fn a_reconnect_continues_from_the_shown_pose() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        pose.set_link(LinkState::Connected, Some("WH-1000XM5".into()));
        hold_at(&clock, &pose, q_euler(0.0, 0.0, 0.0), 50.0, 0.2);
        let before = hold_at(&clock, &pose, q_euler(35.0, 5.0, 0.0), 50.0, 1.0);
        pose.set_link(LinkState::Disconnected, None);
        assert_eq!(pose.diagnostics().state, Some(TrackerState::Disconnected));
        assert_eq!(pose.diagnostics().device.as_deref(), Some("WH-1000XM5"));
        run_audio(&clock, &pose, 0.5);
        pose.set_link(LinkState::Connecting, Some("WH-1000XM5".into()));
        pose.set_link(LinkState::Connected, None);
        // The new connection's filter starts from a different centre.
        let after = hold_at(&clock, &pose, q_euler(-80.0, 0.0, 0.0), 50.0, 0.3);
        assert!(
            (after.0 - before.0).abs() < 1.0 && (after.1 - before.1).abs() < 1.0,
            "{:?} vs {:?}",
            after,
            before
        );
        assert_eq!(pose.diagnostics().counters.reconnects, 1);
    }

    #[test]
    fn axis_options_invert_and_disable() {
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, Quaternion::default(), 50.0, 0.2);
        let q = q_euler(30.0, 10.0, -5.0);
        let plain = hold_at(&clock, &pose, q, 50.0, 1.0);
        assert!(
            (plain.0 - 30.0).abs() < 0.3
                && (plain.1 - 10.0).abs() < 0.3
                && (plain.2 + 5.0).abs() < 0.3,
            "{:?}",
            plain
        );
        pose.set_tuning(&TrackingConfig {
            invert_yaw: true,
            invert_roll: true,
            ..Default::default()
        });
        let inv = hold_at(&clock, &pose, q, 50.0, 0.3);
        // The game view follows the head itself, whatever the scene's options say.
        let head = pose.head_angles().unwrap();
        assert!(
            (head.0 - plain.0).abs() < 0.3 && (head.2 - plain.2).abs() < 0.3,
            "{:?}",
            head
        );
        assert!(
            (inv.0 + plain.0).abs() < 0.3
                && (inv.1 - plain.1).abs() < 0.3
                && (inv.2 + plain.2).abs() < 0.3,
            "{:?}",
            inv
        );
        pose.set_tuning(&TrackingConfig {
            pitch_enabled: false,
            ..Default::default()
        });
        let no_pitch = hold_at(&clock, &pose, q, 50.0, 0.3);
        assert_eq!(no_pitch.1, 0.0);
        assert!((no_pitch.2 - plain.2).abs() < 0.3);
        pose.set_tuning(&TrackingConfig {
            pitch_enabled: false,
            roll_enabled: false,
            ..Default::default()
        });
        let yaw_only = hold_at(&clock, &pose, q, 50.0, 0.3);
        assert_eq!((yaw_only.1, yaw_only.2), (0.0, 0.0));
        assert!((yaw_only.0 - 30.0).abs() < 1.5, "{:?}", yaw_only);
        pose.set_tuning(&TrackingConfig {
            sensitivity: 2.0,
            ..Default::default()
        });
        let doubled = hold_at(&clock, &pose, q_euler(30.0, 0.0, 0.0), 50.0, 0.5);
        assert!((doubled.0 - 60.0).abs() < 0.5, "{:?}", doubled);
    }

    #[test]
    fn presets_change_responsiveness() {
        // Step response after 60 ms: Fast follows further than Default, Default than Relaxed.
        let reach = |mode: &str| {
            let (clock, pose) = rig();
            pose.configure(true, false, 0.0);
            let mut c = TrackingConfig::default();
            assert!(c.apply_preset(mode));
            pose.set_tuning(&c);
            hold_at(&clock, &pose, Quaternion::default(), 100.0, 0.3);
            // A small step keeps the adaptive cutoff near its minimum.
            hold_at(&clock, &pose, q_euler(2.0, 0.0, 0.0), 100.0, 0.06).0
        };
        let (relaxed, default, fast) = (reach("Relaxed"), reach("Default"), reach("Fast"));
        assert!(
            fast > default && default > relaxed,
            "{} {} {}",
            fast,
            default,
            relaxed
        );
    }

    #[test]
    fn auto_center_slowly_returns_a_held_turn_to_front() {
        let (clock, pose) = rig();
        pose.configure(true, true, 0.1);
        hold_at(&clock, &pose, Quaternion::default(), 25.0, 0.2);
        let start = hold_at(&clock, &pose, q_euler(30.0, 10.0, 0.0), 25.0, 1.0);
        // Twelve more seconds still: about 1 - e^-1 of the yaw is absorbed.
        let later = hold_at(&clock, &pose, q_euler(30.0, 10.0, 0.0), 25.0, 12.0);
        assert!(
            later.0 < start.0 * 0.5 && later.0 > start.0 * 0.25,
            "{:?} -> {:?}",
            start,
            later
        );
        // Pitch is left alone.
        assert!((later.1 - 10.0).abs() < 1.5, "{:?}", later);
        // Off means off.
        let (clock, pose) = rig();
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, Quaternion::default(), 25.0, 0.2);
        let held = hold_at(&clock, &pose, q_euler(30.0, 0.0, 0.0), 25.0, 13.0);
        assert!((held.0 - 30.0).abs() < 0.3, "{:?}", held);
    }

    #[test]
    fn duplicates_are_counted_not_used() {
        let (clock, pose) = rig();
        pose.on_orientation(Quaternion::default(), None).unwrap();
        clock.advance(0.002);
        pose.on_orientation(q_euler(5.0, 0.0, 0.0), None).unwrap();
        let c = pose.diagnostics().counters;
        assert_eq!((c.accepted, c.duplicates), (1, 1));
        assert_eq!(pose.sample_count(), 2);
    }

    #[test]
    fn diagnostics_report_rate_jitter_and_estimated_delay() {
        let (clock, pose) = rig();
        pose.set_link(LinkState::Connected, Some("WH-1000XM6".into()));
        pose.configure(true, false, 0.1);
        hold_at(&clock, &pose, Quaternion::default(), 50.0, 2.0);
        let d = pose.diagnostics();
        assert!((d.rate_hz.unwrap() - 50.0).abs() < 0.5, "{:?}", d.rate_hz);
        assert!(d.jitter_ms.unwrap() < 0.01);
        assert_eq!(d.device.as_deref(), Some("WH-1000XM6"));
        // period/2 * 0 + filter (1 Hz: ~159 ms) + 15 ms - 100 ms.
        let est = d.estimated_delay_ms.unwrap();
        assert!((est - (159.15 + 15.0 - 100.0)).abs() < 1.0, "{}", est);
        let v = d.to_json();
        assert_eq!(v["state"], "Streaming");
        assert!(v["sensor"].is_null()); // nothing supplied the raw sensor orientation
        clock.advance(0.02);
        pose.on_orientation(Quaternion::default(), Some(q_euler(12.0, 0.0, 0.0)))
            .unwrap();
        assert!(
            (pose.diagnostics().sensor.unwrap().to_json()["yaw"]
                .as_f64()
                .unwrap()
                - 12.0)
                .abs()
                < 1e-6
        );
        pose.reset();
        assert_eq!(pose.diagnostics().counters, Counters::default());
        assert!(pose.diagnostics().filtered.is_none());
    }

    #[test]
    fn seqlock_readers_never_see_torn_snapshots() {
        let lock = Arc::new(SeqLock::new(Published {
            horizon: 0.0,
            ..Default::default()
        }));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (lock, stop) = (lock.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut i = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    let a = i as f64 * 0.001;
                    // Every field derived from one value, so a torn read is detectable.
                    let p = Published {
                        rel: rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, a)),
                        sample_time: a,
                        horizon: a,
                        ..Default::default()
                    };
                    lock.write(p);
                    i += 1;
                }
            })
        };
        let mut reads = 0;
        let start = Instant::now();
        while start.elapsed().as_millis() < 200 {
            if let Some(p) = lock.read() {
                assert_eq!(p.sample_time, p.horizon);
                let expect = rotation_vector_to_quaternion(Vec3::new(0.0, 0.0, p.sample_time));
                assert_eq!(p.rel, expect);
                reads += 1;
            }
        }
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        assert!(reads > 0);
    }

    #[test]
    fn published_round_trips_through_words() {
        let p = Published {
            rel: q_euler(10.0, 20.0, 30.0),
            omega: Vec3::new(1.0, -2.0, 3.0),
            sample_time: 4.5,
            has_sample: true,
            enabled: false,
            horizon: 0.07,
            prediction_strength: 0.6,
            output_tau: 0.02,
            resume_at: 3.0,
            sensitivity: 1.25,
            invert: [true, false, true],
            pitch_on: false,
            roll_on: true,
        };
        assert_eq!(Published::from_words(&p.to_words()), p);
    }

    #[test]
    fn selftest_check_passes() {
        let (ok, line) = selftest_check();
        assert!(ok, "{}", line);
    }
}
