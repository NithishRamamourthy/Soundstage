//! The stereo queue between the processing thread and the output thread. The reader
//! resamples with a slowly adjusted ratio so the two device clocks never drift apart.

use std::f64::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// How much audio the engine keeps queued between capture and headphones. Less is less
/// delay; more rides out a busy PC without dropouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatencyMode {
    Lowest,
    Balanced,
    Safest,
}

impl LatencyMode {
    pub fn from_index(i: i64) -> Self {
        match i {
            2 => LatencyMode::Safest,
            1 => LatencyMode::Balanced,
            _ => LatencyMode::Lowest,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            LatencyMode::Lowest => "Lowest",
            LatencyMode::Balanced => "Balanced",
            LatencyMode::Safest => "Safest",
        }
    }
}

/// Queue sizes, in milliseconds, for one latency mode.
#[derive(Clone, Copy, Debug)]
pub struct LatencyPlan {
    /// Audio held between the processing thread and the output thread.
    pub ring_ms: f64,
    /// Most the ring may grow to by itself after dropouts.
    pub ring_max_ms: f64,
    /// Audio kept queued in the headphones' own Windows buffer.
    pub output_ms: f64,
}

impl LatencyPlan {
    pub fn for_mode(mode: LatencyMode) -> Self {
        match mode {
            LatencyMode::Safest => LatencyPlan { ring_ms: 35.0, ring_max_ms: 60.0, output_ms: 30.0 },
            LatencyMode::Balanced => LatencyPlan { ring_ms: 18.0, ring_max_ms: 45.0, output_ms: 15.0 },
            LatencyMode::Lowest => LatencyPlan { ring_ms: 8.0, ring_max_ms: 35.0, output_ms: 10.0 },
        }
    }
}

struct State {
    buf: Vec<f32>,
    read: usize,
    count: usize,
    phase: f64,
    fill_avg: f64,
    priming: bool,
    chunk: usize, // largest recent write, in frames (the capture packet size)
}

pub struct StereoRing {
    cap: usize,
    state: Mutex<State>,
    target_frames: AtomicU32,
    max_target_frames: AtomicU32,
    underruns: AtomicU32,
    epsilon_bits: AtomicU32,
    count_shadow: AtomicU32,
    grow_step: usize,
}

impl StereoRing {
    pub fn new(capacity_frames: usize, target_frames: usize) -> Self {
        StereoRing {
            cap: capacity_frames,
            state: Mutex::new(State {
                buf: vec![0.0; capacity_frames * 2],
                read: 0,
                count: 0,
                phase: 0.0,
                fill_avg: target_frames as f64,
                priming: true,
                chunk: 0,
            }),
            target_frames: AtomicU32::new(target_frames as u32),
            max_target_frames: AtomicU32::new(target_frames as u32),
            underruns: AtomicU32::new(0),
            epsilon_bits: AtomicU32::new(0f32.to_bits()),
            count_shadow: AtomicU32::new(0),
            grow_step: (capacity_frames / 200).max(1), // 5 ms (capacity is one second)
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn target_frames(&self) -> usize {
        self.target_frames.load(Ordering::Relaxed) as usize
    }
    pub fn set_max_target_frames(&self, v: usize) {
        self.max_target_frames.store(v as u32, Ordering::Relaxed);
    }
    pub fn max_target_frames(&self) -> usize {
        self.max_target_frames.load(Ordering::Relaxed) as usize
    }
    pub fn underruns(&self) -> u32 {
        self.underruns.load(Ordering::Relaxed)
    }
    /// Frames queued, as of the last read or write (never blocks the audio threads).
    pub fn count(&self) -> usize {
        self.count_shadow.load(Ordering::Relaxed) as usize
    }

    pub fn write(&self, stereo: &[f32], frames: usize) {
        let mut s = self.lock();
        s.chunk = frames.max(s.chunk - s.chunk / 64);
        let target = self.target_frames();
        for i in 0..frames {
            if s.count == self.cap {
                // Reader stalled: drop the oldest audio back down to the target.
                let drop = s.count - target;
                s.read = (s.read + drop) % self.cap;
                s.count -= drop;
            }
            let w = (s.read + s.count) % self.cap;
            s.buf[w * 2] = stereo[i * 2];
            s.buf[w * 2 + 1] = stereo[i * 2 + 1];
            s.count += 1;
        }
        self.count_shadow.store(s.count as u32, Ordering::Relaxed);
    }

    /// Fills `frames` output frames; `base_ratio` is input rate / output rate.
    pub fn read(&self, dst: &mut [f32], frames: usize, dst_channels: usize, base_ratio: f64, input_rate: u32) {
        let mut s = self.lock();
        let mut target = self.target_frames();
        if s.count > target * 3 {
            // Far too much queued (the output device took a while to start, say): skip
            // ahead rather than carry the delay forever.
            let drop = s.count - target;
            s.read = (s.read + drop) % self.cap;
            s.count -= drop;
            s.fill_avg = s.count as f64;
        }
        s.fill_avg = 0.99 * s.fill_avg + 0.01 * s.count as f64;
        let eps = (0.2 * (s.fill_avg - target as f64) / input_rate as f64).clamp(-0.005, 0.005);
        self.epsilon_bits.store((eps as f32).to_bits(), Ordering::Relaxed);
        let ratio = base_ratio * (1.0 + eps);

        // Start (or restart after a dropout) only once the queue holds the target plus half
        // a capture packet: audio arrives in packets, so the average fill then sits at the
        // target and the low point stays above empty.
        if s.priming && s.count >= target + s.chunk / 2 {
            s.priming = false;
            s.fill_avg = (s.count - s.chunk / 2) as f64;
        }

        for f in 0..frames {
            let (mut l, mut r) = (0f32, 0f32);
            if !s.priming {
                if s.count < 16 {
                    // Ran dry: a dropout. Hold a little more from now on, so a PC that
                    // cannot keep up with the lowest delay settles by itself.
                    s.priming = true;
                    self.underruns.fetch_add(1, Ordering::Relaxed);
                    let max = self.max_target_frames();
                    if target < max {
                        target = max.min(target + self.grow_step);
                        self.target_frames.store(target as u32, Ordering::Relaxed);
                    }
                } else {
                    let base = s.phase.floor() as i64;
                    let t = s.phase - base as f64;
                    let (mut la, mut ra) = (0f64, 0f64);
                    for k in -7i64..=8 {
                        let idx = (s.read as i64 + base + k).rem_euclid(self.cap as i64) as usize;
                        let d = t - k as f64;
                        let sinc = if d.abs() < 1e-9 { 1.0 } else { (PI * d).sin() / (PI * d) };
                        let w = 0.5 + 0.5 * (PI * d / 8.0).cos();
                        la += s.buf[idx * 2] as f64 * sinc * w;
                        ra += s.buf[idx * 2 + 1] as f64 * sinc * w;
                    }
                    l = la as f32;
                    r = ra as f32;
                    s.phase += ratio;
                    while s.phase >= 1.0 && s.count > 0 {
                        s.phase -= 1.0;
                        s.read = (s.read + 1) % self.cap;
                        s.count -= 1;
                    }
                }
            }
            let o = f * dst_channels;
            dst[o] = l;
            if dst_channels > 1 {
                dst[o + 1] = r;
            }
            for c in 2..dst_channels {
                dst[o + c] = 0.0;
            }
        }
        self.count_shadow.store(s.count as u32, Ordering::Relaxed);
    }
}
