//! Turns the tracker's ~25 Hz orientation samples into a smooth, slightly predicted pose
//! for the renderer.

use crate::dsp::HeadProvider;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

#[derive(Default)]
struct State {
    // Latest raw sample (yaw unwrapped) and its velocity.
    yaw: f64,
    pitch: f64,
    roll: f64,
    v_yaw: f64,
    v_pitch: f64,
    v_roll: f64,
    sample_time: f64,
    has_sample: bool,
    // What "straight ahead" currently means.
    off_yaw: f64,
    off_pitch: f64,
    off_roll: f64,
    // Smoothed pose handed to the renderer.
    s_yaw: f64,
    s_pitch: f64,
    s_roll: f64,
    // Tuning.
    enabled: bool,
    auto_center: bool,
    predict_seconds: f64,
}

pub struct HeadPose {
    clock: Instant,
    state: Mutex<State>,
    samples: AtomicU32,
}

const SMOOTH_SECONDS: f64 = 0.015;
const AUTO_CENTER_SECONDS: f64 = 12.0;

impl Default for HeadPose {
    fn default() -> Self {
        HeadPose {
            clock: Instant::now(),
            state: Mutex::new(State { enabled: true, auto_center: true, predict_seconds: 0.10, ..Default::default() }),
            samples: AtomicU32::new(0),
        }
    }
}

impl HeadPose {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    pub fn sample_count(&self) -> u32 {
        self.samples.load(Ordering::Relaxed)
    }

    pub fn configure(&self, enabled: bool, auto_center: bool, predict_seconds: f64) {
        let mut s = self.lock();
        s.enabled = enabled;
        s.auto_center = auto_center;
        s.predict_seconds = predict_seconds;
    }

    pub fn on_sample(&self, yaw: f64, pitch: f64, roll: f64) {
        let now = self.now();
        let mut s = self.lock();
        let mut yaw = yaw;
        if s.has_sample {
            // Unwrap yaw so crossing +/-180 does not spin the scene.
            let mut d = yaw - s.yaw;
            d -= 360.0 * (d / 360.0).round();
            yaw = s.yaw + d;
            let dt = now - s.sample_time;
            if dt < 0.005 {
                // Duplicate delivery: too close together to say anything about velocity.
                self.samples.fetch_add(1, Ordering::Relaxed);
                return;
            }
            if dt < 0.25 {
                s.v_yaw = 0.5 * s.v_yaw + 0.5 * (yaw - s.yaw) / dt;
                s.v_pitch = 0.5 * s.v_pitch + 0.5 * (pitch - s.pitch) / dt;
                s.v_roll = 0.5 * s.v_roll + 0.5 * (roll - s.roll) / dt;
            } else {
                s.v_yaw = 0.0;
                s.v_pitch = 0.0;
                s.v_roll = 0.0;
            }
        }
        s.yaw = yaw;
        s.pitch = pitch;
        s.roll = roll;
        s.sample_time = now;
        if !s.has_sample {
            s.has_sample = true;
            s.off_yaw = yaw;
            s.off_pitch = pitch;
            s.off_roll = roll;
        }
        self.samples.fetch_add(1, Ordering::Relaxed);
    }

    /// Forgets all samples; the next one received defines "front".
    pub fn reset(&self) {
        let mut s = self.lock();
        s.has_sample = false;
        s.v_yaw = 0.0;
        s.v_pitch = 0.0;
        s.v_roll = 0.0;
        s.s_yaw = 0.0;
        s.s_pitch = 0.0;
        s.s_roll = 0.0;
    }

    /// Makes the current head direction the new "front".
    pub fn recenter(&self) {
        let mut s = self.lock();
        s.off_yaw = s.yaw;
        s.off_pitch = s.pitch;
        s.off_roll = s.roll;
        s.s_yaw = 0.0;
        s.s_pitch = 0.0;
        s.s_roll = 0.0;
    }

    pub fn snapshot(&self) -> (f64, f64, f64) {
        let s = self.lock();
        (s.s_yaw, s.s_pitch, s.s_roll)
    }
}

impl HeadProvider for HeadPose {
    fn get_pose(&self, dt: f64) -> (f64, f64, f64) {
        let now = self.now();
        let mut s = self.lock();
        let (mut t_yaw, mut t_pitch, mut t_roll) = (0.0, 0.0, 0.0);
        if s.enabled && s.has_sample {
            let age = now - s.sample_time;
            // Extrapolate through the gap since the last sample plus the latency budget;
            // stop extrapolating if the tracker has gone quiet.
            let ahead = if age < 0.3 { (age + s.predict_seconds).min(0.25) } else { 0.0 };
            t_yaw = s.yaw + s.v_yaw * ahead - s.off_yaw;
            t_pitch = s.pitch + s.v_pitch * ahead - s.off_pitch;
            t_roll = s.roll + s.v_roll * ahead - s.off_roll;
        }
        let k = 1.0 - (-dt / SMOOTH_SECONDS).exp();
        s.s_yaw += (t_yaw - s.s_yaw) * k;
        s.s_pitch += (t_pitch - s.s_pitch) * k;
        s.s_roll += (t_roll - s.s_roll) * k;
        if s.enabled && s.auto_center && s.has_sample {
            // Let "front" drift slowly toward where the head points, which also absorbs
            // gyro drift.
            s.off_yaw += s.s_yaw * dt / AUTO_CENTER_SECONDS;
        }
        (s.s_yaw, s.s_pitch, s.s_roll)
    }
}
