//! The stereo queue between the processing thread and the output thread. The reader
//! resamples with a slowly adjusted ratio so the two device clocks never drift apart.
//!
//! It is a lock-free single-producer, single-consumer queue: the processing thread is
//! the only writer and the output thread the only reader. Neither ever waits for the
//! other, allocates or takes a lock. Positions are two ever-increasing frame counters
//! (frames written, frames consumed); the writer publishes new audio with a release
//! store of its counter and the reader frees space with a release store of its own.
//! The reader keeps a few frames behind its position untouched by the writer, because
//! the interpolator looks back as well as ahead.

use crate::resample::{SincTable, MAX_HALF};
use serde::{Deserialize, Serialize};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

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

/// Advanced buffer overrides, kept in settings.json under "Buffering". Every size of 0
/// means "use the latency mode's size", so the `Latency` setting stays the main choice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BufferConfig {
    /// Audio queued between processing and output, in ms (0 = the mode's size).
    pub queue_ms: f64,
    /// The most the queue may grow to by itself after dropouts, in ms (0 = the mode's).
    pub max_queue_ms: f64,
    /// Audio kept in the headphones' Windows buffer, in ms (0 = the mode's size).
    pub output_ms: f64,
    /// Let the queue shrink back toward its base size after a long run without
    /// dropouts (it always grows after dropouts).
    pub adaptive: bool,
}

impl Default for BufferConfig {
    fn default() -> Self {
        BufferConfig {
            queue_ms: 0.0,
            max_queue_ms: 0.0,
            output_ms: 0.0,
            adaptive: true,
        }
    }
}

impl BufferConfig {
    /// Applies the values given (None leaves a field as it is). Sizes of 0 or less go
    /// back to the mode's size; others are kept within the allowed range.
    pub fn apply(
        &mut self,
        queue_ms: Option<f64>,
        max_queue_ms: Option<f64>,
        output_ms: Option<f64>,
        adaptive: Option<bool>,
    ) {
        let size = |v: f64, range: (f64, f64)| {
            if v.is_finite() && v > 0.0 {
                (v.clamp(range.0, range.1) * 10.0).round() / 10.0
            } else {
                0.0
            }
        };
        if let Some(v) = queue_ms {
            self.queue_ms = size(v, QUEUE_MS_RANGE);
        }
        if let Some(v) = max_queue_ms {
            self.max_queue_ms = size(v, (QUEUE_MS_RANGE.0, MAX_QUEUE_MS_LIMIT));
        }
        if let Some(v) = output_ms {
            self.output_ms = size(v, OUTPUT_MS_RANGE);
        }
        if let Some(v) = adaptive {
            self.adaptive = v;
        }
    }
}

/// Bounds for custom sizes, in ms.
pub const QUEUE_MS_RANGE: (f64, f64) = (2.0, 250.0);
pub const MAX_QUEUE_MS_LIMIT: f64 = 500.0;
pub const OUTPUT_MS_RANGE: (f64, f64) = (3.0, 250.0);

fn custom(v: f64, range: (f64, f64)) -> Option<f64> {
    if v.is_finite() && v > 0.0 {
        Some(v.clamp(range.0, range.1))
    } else {
        None
    }
}

/// Queue sizes, in milliseconds, for one latency mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatencyPlan {
    /// Audio held between the processing thread and the output thread.
    pub ring_ms: f64,
    /// Most the ring may grow to by itself after dropouts.
    pub ring_max_ms: f64,
    /// Audio kept queued in the headphones' own Windows buffer.
    pub output_ms: f64,
    /// Shrink back toward `ring_ms` after a long stable period.
    pub adaptive: bool,
}

impl LatencyPlan {
    pub fn for_mode(mode: LatencyMode) -> Self {
        match mode {
            LatencyMode::Safest => LatencyPlan {
                ring_ms: 35.0,
                ring_max_ms: 60.0,
                output_ms: 30.0,
                adaptive: true,
            },
            LatencyMode::Balanced => LatencyPlan {
                ring_ms: 18.0,
                ring_max_ms: 45.0,
                output_ms: 15.0,
                adaptive: true,
            },
            LatencyMode::Lowest => LatencyPlan {
                ring_ms: 8.0,
                ring_max_ms: 35.0,
                output_ms: 10.0,
                adaptive: true,
            },
        }
    }

    /// The mode's sizes with any custom overrides applied, all kept within bounds.
    pub fn resolve(mode: LatencyMode, cfg: &BufferConfig) -> Self {
        let base = LatencyPlan::for_mode(mode);
        let ring_ms = custom(cfg.queue_ms, QUEUE_MS_RANGE).unwrap_or(base.ring_ms);
        let ring_max_ms = custom(cfg.max_queue_ms, (QUEUE_MS_RANGE.0, MAX_QUEUE_MS_LIMIT))
            .unwrap_or(base.ring_max_ms)
            .max(ring_ms);
        let output_ms = custom(cfg.output_ms, OUTPUT_MS_RANGE).unwrap_or(base.output_ms);
        LatencyPlan {
            ring_ms,
            ring_max_ms,
            output_ms,
            adaptive: cfg.adaptive,
        }
    }
}

/// How long the queue must run without a dropout before it shrinks one step.
pub const SHRINK_AFTER_SECS: f64 = 30.0;
/// Two dropouts closer together than this count as starvation: the queue grows by a
/// double step.
pub const BURST_SECS: f64 = 2.0;
/// Fade length, in output frames, when audio stops at a dropout or starts again after.
const FADE_FRAMES: u32 = 64;

/// What the reader keeps between calls. Only the reader touches it, guarded by
/// `reader_busy`.
struct ReaderState {
    phase: f64,
    fill_avg: f64,
    priming: bool,
    /// Output frames left in the fade-in after priming.
    fade_in: u32,
    /// Output frames left in the fade-out after a dropout.
    fade_out: u32,
    last_l: f32,
    last_r: f32,
    /// Output frames since the last dropout or shrink step.
    stable_out: u64,
    /// Output frames since the last dropout.
    since_underrun_out: u64,
    /// Lowest fill seen since the last dropout or shrink step.
    low_water: usize,
}

pub struct StereoRing {
    /// Capacity in frames (a power of two) and its mask.
    cap: usize,
    mask: usize,
    /// Interleaved stereo samples, stored as f32 bits.
    buf: Box<[AtomicU32]>,
    written: AtomicU64,
    consumed: AtomicU64,
    kernel: SincTable,
    base_target: AtomicU32,
    target_frames: AtomicU32,
    max_target_frames: AtomicU32,
    adaptive: AtomicBool,
    /// Largest recent write, in frames (the capture packet size).
    chunk: AtomicU32,
    writer_busy: AtomicBool,
    reader_busy: AtomicBool,
    reader: UnsafeCell<ReaderState>,
    underruns: AtomicU32,
    overruns: AtomicU32,
    dropped_frames: AtomicU64,
    skipped_frames: AtomicU64,
    shrinks: AtomicU32,
    misuse: AtomicU32,
    epsilon_bits: AtomicU32,
    grow_step: usize,
}

// The reader state is only reached by the thread that holds `reader_busy`; everything
// else is atomic.
unsafe impl Sync for StereoRing {}
unsafe impl Send for StereoRing {}

/// Frames the reader leaves behind its position for the interpolator to look back at.
const HISTORY: usize = MAX_HALF;

impl StereoRing {
    /// A queue for equal input and output rates. `capacity_frames` is the most audio it
    /// can hold (rounded up to a power of two); `target_frames` the fill it aims for.
    pub fn new(capacity_frames: usize, target_frames: usize) -> Self {
        StereoRing::with_ratio(capacity_frames, target_frames, 1.0)
    }

    /// A queue whose reader resamples by `base_ratio` (input rate / output rate); the
    /// interpolation kernel is chosen for that ratio once, here, not in the audio thread.
    pub fn with_ratio(capacity_frames: usize, target_frames: usize, base_ratio: f64) -> Self {
        let cap = capacity_frames.max(1024).next_power_of_two();
        let target = target_frames.clamp(1, cap / 4);
        StereoRing {
            cap,
            mask: cap - 1,
            buf: (0..cap * 2).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicU64::new(0),
            consumed: AtomicU64::new(0),
            kernel: SincTable::for_ratio(base_ratio),
            base_target: AtomicU32::new(target as u32),
            target_frames: AtomicU32::new(target as u32),
            max_target_frames: AtomicU32::new(target as u32),
            adaptive: AtomicBool::new(false),
            chunk: AtomicU32::new(0),
            writer_busy: AtomicBool::new(false),
            reader_busy: AtomicBool::new(false),
            reader: UnsafeCell::new(ReaderState {
                phase: 0.0,
                fill_avg: target as f64,
                priming: true,
                fade_in: 0,
                fade_out: 0,
                last_l: 0.0,
                last_r: 0.0,
                stable_out: 0,
                since_underrun_out: u64::MAX / 2,
                low_water: usize::MAX,
            }),
            underruns: AtomicU32::new(0),
            overruns: AtomicU32::new(0),
            dropped_frames: AtomicU64::new(0),
            skipped_frames: AtomicU64::new(0),
            shrinks: AtomicU32::new(0),
            misuse: AtomicU32::new(0),
            epsilon_bits: AtomicU32::new(0f32.to_bits()),
            // 5 ms at the capacity the engine asks for (one second).
            grow_step: (capacity_frames / 200).max(1),
        }
    }

    pub fn target_frames(&self) -> usize {
        self.target_frames.load(Ordering::Relaxed) as usize
    }
    /// The size the queue starts at and never shrinks below.
    pub fn base_target_frames(&self) -> usize {
        self.base_target.load(Ordering::Relaxed) as usize
    }
    pub fn set_max_target_frames(&self, v: usize) {
        let v = v.clamp(self.base_target_frames(), self.cap / 2);
        self.max_target_frames.store(v as u32, Ordering::Relaxed);
    }
    pub fn max_target_frames(&self) -> usize {
        self.max_target_frames.load(Ordering::Relaxed) as usize
    }
    /// Turns slow shrinking back toward the base size on or off.
    pub fn set_adaptive(&self, on: bool) {
        self.adaptive.store(on, Ordering::Relaxed);
    }
    pub fn underruns(&self) -> u32 {
        self.underruns.load(Ordering::Relaxed)
    }
    /// Writes that found the queue full and dropped audio.
    pub fn overruns(&self) -> u32 {
        self.overruns.load(Ordering::Relaxed)
    }
    /// Frames the writer dropped because the queue was full.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }
    /// Frames the reader skipped to cut a backlog down to the target.
    pub fn skipped_frames(&self) -> u64 {
        self.skipped_frames.load(Ordering::Relaxed)
    }
    /// Times the queue shrank back one step after a stable period.
    pub fn shrinks(&self) -> u32 {
        self.shrinks.load(Ordering::Relaxed)
    }
    /// Calls refused because another thread was already writing (or reading): a bug in
    /// the caller, counted instead of corrupting the queue.
    pub fn misuse(&self) -> u32 {
        self.misuse.load(Ordering::Relaxed)
    }
    /// The clock correction the reader applies now (fraction of the base ratio).
    pub fn epsilon(&self) -> f64 {
        f32::from_bits(self.epsilon_bits.load(Ordering::Relaxed)) as f64
    }
    /// Frames queued now (never blocks the audio threads).
    pub fn count(&self) -> usize {
        let w = self.written.load(Ordering::Relaxed);
        let r = self.consumed.load(Ordering::Relaxed);
        w.saturating_sub(r) as usize
    }
    /// The interpolator's look-ahead, in input frames. It reads frames that are already
    /// queued, so it is part of the fill, not delay on top of it (the queue never runs
    /// below twice this); see `queue_delay_is_its_fill_and_the_resampler_adds_none`.
    #[cfg(test)]
    pub fn kernel_delay_frames(&self) -> usize {
        self.kernel.half()
    }

    /// Appends `frames` interleaved stereo frames. When the queue is full the frames that
    /// do not fit are dropped and counted (the reader has stalled; it cuts the backlog
    /// down when it runs again).
    pub fn write(&self, stereo: &[f32], frames: usize) {
        if self.writer_busy.swap(true, Ordering::Acquire) {
            self.misuse.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let frames = frames.min(stereo.len() / 2);
        let c = self.chunk.load(Ordering::Relaxed) as usize;
        self.chunk
            .store(frames.max(c - c / 64) as u32, Ordering::Relaxed);
        let w = self.written.load(Ordering::Relaxed);
        let r = self.consumed.load(Ordering::Acquire);
        let used = w.saturating_sub(r) as usize;
        let free = self.cap.saturating_sub(HISTORY + used);
        let n = frames.min(free);
        for i in 0..n {
            let slot = ((w as usize).wrapping_add(i) & self.mask) * 2;
            self.buf[slot].store(stereo[i * 2].to_bits(), Ordering::Relaxed);
            self.buf[slot + 1].store(stereo[i * 2 + 1].to_bits(), Ordering::Relaxed);
        }
        self.written.store(w + n as u64, Ordering::Release);
        if n < frames {
            self.overruns.fetch_add(1, Ordering::Relaxed);
            self.dropped_frames
                .fetch_add((frames - n) as u64, Ordering::Relaxed);
        }
        self.writer_busy.store(false, Ordering::Release);
    }

    /// Fills `frames` output frames; `base_ratio` is input rate / output rate. Left and
    /// right go to the first two channels and any others are silenced.
    pub fn read(
        &self,
        dst: &mut [f32],
        frames: usize,
        dst_channels: usize,
        base_ratio: f64,
        input_rate: u32,
    ) {
        let ch = dst_channels.max(1);
        let frames = frames.min(dst.len() / ch);
        self.read_with(frames, base_ratio, input_rate, |f, l, r| {
            let o = f * ch;
            dst[o] = l;
            if ch > 1 {
                dst[o + 1] = r;
            }
            for c in 2..ch {
                dst[o + c] = 0.0;
            }
        });
    }

    /// Produces `frames` output frames, handing each (index, left, right) to `sink`.
    pub fn read_with(
        &self,
        frames: usize,
        base_ratio: f64,
        input_rate: u32,
        mut sink: impl FnMut(usize, f32, f32),
    ) {
        if self.reader_busy.swap(true, Ordering::Acquire) {
            self.misuse.fetch_add(1, Ordering::Relaxed);
            for f in 0..frames {
                sink(f, 0.0, 0.0);
            }
            return;
        }
        // SAFETY: `reader_busy` is held, so no other thread can reach the reader state.
        let s = unsafe { &mut *self.reader.get() };
        let w = self.written.load(Ordering::Acquire);
        let mut rpos = self.consumed.load(Ordering::Relaxed);
        let mut count = w.saturating_sub(rpos) as usize;
        let mut target = self.target_frames();
        if count > target * 3 {
            // Far too much queued (the output device took a while to start, say): skip
            // ahead rather than carry the delay forever.
            let drop = count - target;
            rpos += drop as u64;
            count -= drop;
            s.fill_avg = count as f64;
            self.skipped_frames
                .fetch_add(drop as u64, Ordering::Relaxed);
        }
        s.fill_avg = 0.99 * s.fill_avg + 0.01 * count as f64;
        let rate = input_rate.max(1) as f64;
        let eps = (0.2 * (s.fill_avg - target as f64) / rate).clamp(-0.005, 0.005);
        self.epsilon_bits
            .store((eps as f32).to_bits(), Ordering::Relaxed);
        let ratio = base_ratio * (1.0 + eps);
        let chunk = self.chunk.load(Ordering::Relaxed) as usize;
        let half = self.kernel.half();
        // Below this the interpolator would look past the newest frame: a dropout.
        let dry = 2 * half;

        // Start (or restart after a dropout) only once the queue holds the target plus half
        // a capture packet: audio arrives in packets, so the average fill then sits at the
        // target and the low point stays above empty.
        if s.priming && count >= target + chunk / 2 {
            s.priming = false;
            s.fill_avg = (count - chunk / 2) as f64;
            s.fade_in = FADE_FRAMES;
            s.fade_out = 0;
        }
        if !s.priming {
            s.low_water = s.low_water.min(count);
        }

        let out_rate = rate / base_ratio.max(1e-6);
        for f in 0..frames {
            let (mut l, mut r) = (0f32, 0f32);
            if !s.priming {
                if count < dry {
                    // Ran dry: a dropout. Hold a little more from now on, so a PC that
                    // cannot keep up with the lowest delay settles by itself; dropouts in
                    // quick succession (starvation) grow it twice as fast.
                    s.priming = true;
                    s.fade_out = FADE_FRAMES;
                    self.underruns.fetch_add(1, Ordering::Relaxed);
                    let burst = (s.since_underrun_out as f64) < BURST_SECS * out_rate;
                    let step = if burst {
                        2 * self.grow_step
                    } else {
                        self.grow_step
                    };
                    let max = self.max_target_frames();
                    if target < max {
                        target = max.min(target + step);
                        self.target_frames.store(target as u32, Ordering::Relaxed);
                    }
                    s.since_underrun_out = 0;
                    s.stable_out = 0;
                    s.low_water = usize::MAX;
                } else {
                    let base = s.phase.floor() as i64;
                    let t = s.phase - base as f64;
                    let start = rpos as i64 + base;
                    let (il, ir) = self.kernel.interpolate(t, |k| {
                        let slot = ((start + k) as usize & self.mask) * 2;
                        (
                            f32::from_bits(self.buf[slot].load(Ordering::Relaxed)),
                            f32::from_bits(self.buf[slot + 1].load(Ordering::Relaxed)),
                        )
                    });
                    l = il;
                    r = ir;
                    if s.fade_in > 0 {
                        let g = 1.0 - s.fade_in as f32 / FADE_FRAMES as f32;
                        l *= g;
                        r *= g;
                        s.fade_in -= 1;
                    }
                    s.last_l = l;
                    s.last_r = r;
                    s.phase += ratio;
                    while s.phase >= 1.0 && count > 0 {
                        s.phase -= 1.0;
                        rpos += 1;
                        count -= 1;
                    }
                }
            }
            if s.priming && s.fade_out > 0 {
                // Ease the last sample down to silence instead of stepping to zero.
                let g = s.fade_out as f32 / (FADE_FRAMES + 1) as f32;
                l = s.last_l * g;
                r = s.last_r * g;
                s.fade_out -= 1;
            }
            sink(f, l, r);
        }
        self.consumed.store(rpos, Ordering::Release);

        if !s.priming {
            s.stable_out += frames as u64;
            s.since_underrun_out = s.since_underrun_out.saturating_add(frames as u64);
            let base_target = self.base_target_frames();
            if self.adaptive.load(Ordering::Relaxed)
                && target > base_target
                && s.stable_out as f64 >= SHRINK_AFTER_SECS * out_rate
            {
                // A long stretch without dropouts, and the queue never came close to empty:
                // give back one millisecond. The clock correction drains the extra audio
                // gradually, so nothing is cut.
                let step = ((rate / 1000.0) as usize).max(1);
                if s.low_water != usize::MAX && s.low_water > dry + step {
                    target = base_target.max(target.saturating_sub(step));
                    self.target_frames.store(target as u32, Ordering::Relaxed);
                    self.shrinks.fetch_add(1, Ordering::Relaxed);
                }
                s.stable_out = 0;
                s.low_water = usize::MAX;
            }
        }
        self.reader_busy.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// The delay through the queue is its fill: a frame comes out after the frames queued
    /// ahead of it, and the resampler's look-ahead (which reads frames already counted in
    /// the fill) adds nothing on top. Checked with an impulse at equal rates, upsampling
    /// and 2:1 downsampling (the longer kernel).
    #[test]
    fn queue_delay_is_its_fill_and_the_resampler_adds_none() {
        for &(in_rate, out_rate) in &[(48000u32, 48000u32), (44100, 48000), (96000, 48000)] {
            let ratio = in_rate as f64 / out_rate as f64;
            let ring = StereoRing::with_ratio(in_rate as usize, in_rate as usize / 100, ratio);
            let (in_block, out_block) = (in_rate as usize / 1000, out_rate as usize / 1000);
            let mut block = vec![0f32; in_block * 2];
            let mut out = Vec::new();
            let mut ahead = 0;
            let mut written_at = 0;
            for ms in 0..1300 {
                block.fill(0.0);
                if ms == 1200 {
                    block[0] = 1.0; // the first frame of this write
                    ahead = ring.count();
                    written_at = out.len();
                }
                ring.write(&block, in_block);
                ring.read_with(out_block, ratio, in_rate, |_, l, _| out.push(l));
            }
            let after = &out[written_at..];
            let peak = (0..after.len())
                .max_by(|&a, &b| after[a].abs().total_cmp(&after[b].abs()))
                .unwrap();
            let delay_in = peak as f64 * ratio;
            assert!(
                after[peak] > 0.3,
                "{} -> {}: impulse lost ({})",
                in_rate,
                out_rate,
                after[peak]
            );
            assert!((delay_in - ahead as f64).abs() <= 1.0 + ratio, "{} -> {}: impulse after {:.1} input frames, {} were queued ahead of it (kernel half {})", in_rate, out_rate, delay_in, ahead, ring.kernel_delay_frames());
        }
    }

    const SR: usize = 48000;

    fn plan_ring(mode: LatencyMode) -> StereoRing {
        let plan = LatencyPlan::for_mode(mode);
        let ring = StereoRing::new(SR, (SR as f64 * plan.ring_ms / 1000.0) as usize);
        ring.set_max_target_frames((SR as f64 * plan.ring_max_ms / 1000.0) as usize);
        ring.set_adaptive(plan.adaptive);
        ring
    }

    /// A slow sine, so any out-of-order or stale frame shows up as a jump.
    fn sine_frames(from: u64, n: usize, period: f64) -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let v = (2.0 * PI * (from + i as u64) as f64 / period).sin() as f32;
                [v, -v]
            })
            .collect()
    }

    /// Largest step between neighbouring output samples allowed for a sine of `period`.
    fn max_step(period: f64) -> f32 {
        (2.0 * PI / period) as f32 * 1.05 + 1e-3
    }

    fn assert_smooth(left: &[f32], period: f64) {
        let limit = max_step(period);
        for (i, p) in left.windows(2).enumerate() {
            assert!(
                (p[1] - p[0]).abs() <= limit,
                "jump at {}: {} -> {}",
                i,
                p[0],
                p[1]
            );
        }
    }

    /// The engine's rhythm: a 480-frame packet every 10 ms, 48 frames read every 1 ms.
    fn steady(ring: &StereoRing, ms: usize) {
        let chunk = vec![0.1f32; 480 * 2];
        let mut dst = vec![0f32; 48 * 2];
        for t in 0..ms {
            if t % 10 == 0 {
                ring.write(&chunk, 480);
            }
            ring.read(&mut dst, 48, 2, 1.0, SR as u32);
        }
    }

    /// The output keeps reading while nothing arrives.
    fn stall(ring: &StereoRing, ms: usize) {
        let mut dst = vec![0f32; 48 * 2];
        for _ in 0..ms {
            ring.read(&mut dst, 48, 2, 1.0, SR as u32);
        }
    }

    #[test]
    fn fills_and_drains_in_order() {
        let ring = StereoRing::new(4096, 900);
        let period = 400.0;
        for i in 0..10 {
            ring.write(&sine_frames(i * 100, 100, period), 100);
        }
        assert_eq!(ring.count(), 1000);
        let mut out = vec![0f32; 300 * 2];
        ring.read(&mut out, 300, 2, 1.0, 48000);
        let left: Vec<f32> = out.chunks(2).map(|p| p[0]).collect();
        assert_smooth(&left[FADE_FRAMES as usize + 1..], period);
        for p in out.chunks(2) {
            assert!((p[1] + p[0]).abs() < 1e-5, "channels swapped or mixed");
        }
        assert!(ring.count() < 1000 - 250);
        assert_eq!(ring.underruns(), 0);
    }

    #[test]
    fn wraps_around_the_buffer_many_times() {
        let ring = StereoRing::new(1024, 64);
        let period = 333.0;
        let mut next_in = 0u64;
        let mut out = vec![0f32; 32 * 2];
        let mut seen = Vec::new();
        for _ in 0..3000 {
            ring.write(&sine_frames(next_in, 32, period), 32);
            next_in += 32;
            ring.read(&mut out, 32, 2, 1.0, 48000);
            seen.extend(out.chunks(2).map(|p| p[0]));
        }
        assert!(next_in as usize > 90 * ring.cap);
        assert_smooth(&seen[200..], period);
        let peak = seen[200..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 1.0).abs() < 0.01, "peak {}", peak);
        assert_eq!(ring.underruns(), 0);
        assert_eq!(ring.overruns(), 0);
    }

    #[test]
    fn a_starved_reader_grows_the_queue_up_to_its_limit() {
        let ring = plan_ring(LatencyMode::Lowest);
        let start = ring.target_frames();
        steady(&ring, 200);
        assert_eq!(ring.underruns(), 0);
        stall(&ring, 50);
        assert_eq!(ring.underruns(), 1);
        assert_eq!(ring.target_frames(), start + ring.grow_step);
        for _ in 0..20 {
            steady(&ring, 200);
            stall(&ring, 80);
        }
        assert_eq!(ring.target_frames(), ring.max_target_frames());
    }

    #[test]
    fn dropouts_in_quick_succession_grow_twice_as_fast() {
        let ring = plan_ring(LatencyMode::Lowest);
        let start = ring.target_frames();
        steady(&ring, 200);
        stall(&ring, 50);
        let after_first = ring.target_frames();
        assert_eq!(after_first - start, ring.grow_step);
        steady(&ring, 300);
        stall(&ring, 80);
        assert_eq!(ring.underruns(), 2);
        assert_eq!(ring.target_frames() - after_first, 2 * ring.grow_step);
        // After a long calm spell a dropout is a single step again.
        steady(&ring, 3000);
        let before = ring.target_frames();
        stall(&ring, 80);
        assert_eq!(ring.target_frames() - before, ring.grow_step);
    }

    #[test]
    fn a_full_queue_drops_and_counts_new_audio() {
        let ring = StereoRing::new(1024, 64);
        let data = vec![0.5f32; 3000 * 2];
        ring.write(&data, 3000);
        assert_eq!(ring.count(), ring.cap - HISTORY);
        assert_eq!(ring.overruns(), 1);
        assert_eq!(ring.dropped_frames(), (3000 - (ring.cap - HISTORY)) as u64);
        // The reader then cuts the backlog down to the target instead of keeping it.
        let mut out = vec![0f32; 2];
        ring.read(&mut out, 1, 2, 1.0, 48000);
        assert!(ring.count() <= 64);
        assert!(ring.skipped_frames() > 0);
    }

    #[test]
    fn skips_ahead_when_far_too_full() {
        let ring = StereoRing::new(SR, 384);
        ring.write(&vec![0.0f32; 3000 * 2], 3000);
        let mut out = vec![0f32; 2 * 48];
        ring.read(&mut out, 48, 2, 1.0, SR as u32);
        assert!(ring.count() <= 384);
        assert_eq!(ring.skipped_frames(), (3000 - 384) as u64);
    }

    /// The writer runs on one clock, the reader on another 200 ppm slower; the clock
    /// correction must settle the fill near the target with no dropouts.
    #[test]
    fn clock_drift_converges_to_the_target() {
        let ring = plan_ring(LatencyMode::Balanced);
        let target = ring.target_frames() as f64;
        let chunk = vec![0.2f32; 480 * 2];
        let mut dst = vec![0f32; 48 * 2];
        let reader_rate = 48000.0 * (1.0 - 200e-6);
        let (mut t_w, mut t_r) = (0.0f64, 0.0f64);
        let mut fills = Vec::new();
        while t_w < 60.0 {
            if t_w <= t_r {
                ring.write(&chunk, 480);
                t_w += 480.0 / 48000.0;
            } else {
                ring.read(&mut dst, 48, 2, 1.0, SR as u32);
                t_r += 48.0 / reader_rate;
                if t_r > 40.0 {
                    fills.push(ring.count() as f64);
                }
            }
        }
        let avg = fills.iter().sum::<f64>() / fills.len() as f64;
        assert_eq!(ring.underruns(), 0);
        assert_eq!(ring.overruns(), 0);
        assert!(
            (avg - target).abs() < 240.0 + 0.1 * target,
            "avg fill {} vs target {}",
            avg,
            target
        );
        // The slower output must take about 200 ppm more input per output frame.
        let eps = ring.epsilon();
        assert!((eps - 200e-6).abs() < 120e-6, "epsilon {}", eps);
    }

    /// A steady sine through the queue in packets must come out without discontinuities.
    #[test]
    fn steady_state_has_no_clicks() {
        let ring = plan_ring(LatencyMode::Lowest);
        let period = SR as f64 / 997.0;
        let mut n = 0u64;
        let mut dst = vec![0f32; 48 * 2];
        let mut out = Vec::new();
        for ms in 0..3000 {
            if ms % 10 == 0 {
                ring.write(&sine_frames(n, 480, period), 480);
                n += 480;
            }
            ring.read(&mut dst, 48, 2, 1.0, SR as u32);
            if ms > 200 {
                out.extend(dst.chunks(2).map(|p| p[0]));
            }
        }
        assert_eq!(ring.underruns(), 0);
        assert_smooth(&out, period);
        let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 1.0).abs() < 0.01);
    }

    #[test]
    fn dropout_fades_instead_of_stepping() {
        let ring = StereoRing::new(4096, 100);
        ring.write(&vec![0.8f32; 200 * 2], 200);
        let mut out = vec![0f32; 400 * 2];
        ring.read(&mut out, 400, 2, 1.0, 48000);
        assert_eq!(ring.underruns(), 1);
        let left: Vec<f32> = out.chunks(2).map(|p| p[0]).collect();
        assert!(
            left.iter().any(|&v| (v - 0.8).abs() < 1e-3),
            "never reached full level"
        );
        for p in left.windows(2) {
            assert!((p[1] - p[0]).abs() < 0.05, "step {} -> {}", p[0], p[1]);
        }
        assert_eq!(*left.last().unwrap(), 0.0);
    }

    #[test]
    fn adaptive_queue_shrinks_back_after_a_stable_period_but_not_below_base() {
        let ring = plan_ring(LatencyMode::Lowest);
        let base = ring.target_frames();
        for _ in 0..3 {
            steady(&ring, 200);
            stall(&ring, 80);
        }
        let grown = ring.target_frames();
        assert!(grown > base);
        steady(&ring, 65_000);
        assert!(ring.shrinks() >= 2, "shrinks {}", ring.shrinks());
        assert!(ring.target_frames() < grown);
        assert!(ring.target_frames() >= base);
        assert_eq!(ring.underruns(), 3);
        // Long enough to shrink all the way: it stops at the base.
        steady(&ring, 900_000);
        assert_eq!(ring.target_frames(), base);
        assert_eq!(ring.underruns(), 3);
    }

    #[test]
    fn fixed_queue_does_not_shrink() {
        let ring = plan_ring(LatencyMode::Lowest);
        ring.set_adaptive(false);
        for _ in 0..3 {
            steady(&ring, 200);
            stall(&ring, 80);
        }
        let grown = ring.target_frames();
        steady(&ring, 65_000);
        assert_eq!(ring.target_frames(), grown);
        assert_eq!(ring.shrinks(), 0);
    }

    #[test]
    fn concurrent_writers_are_refused_not_corrupting() {
        let ring = StereoRing::new(1024, 64);
        ring.writer_busy.store(true, Ordering::SeqCst);
        ring.write(&[1.0, 1.0], 1);
        assert_eq!(ring.count(), 0);
        assert_eq!(ring.misuse(), 1);
        ring.reader_busy.store(true, Ordering::SeqCst);
        let mut out = [9.0f32; 4];
        ring.read(&mut out, 2, 2, 1.0, 48000);
        assert_eq!(out, [0.0; 4]);
        assert_eq!(ring.misuse(), 2);
    }

    #[test]
    fn real_threads_move_audio_in_order() {
        use std::sync::Arc;
        let ring = Arc::new(StereoRing::new(SR, 2400));
        let total = 48000 * 2usize;
        let period = 500.0;
        let w = ring.clone();
        let writer = std::thread::spawn(move || {
            let mut i = 0usize;
            while i < total {
                let n = 480.min(total - i);
                while w.count() + n > 4000 {
                    std::thread::yield_now();
                }
                w.write(&sine_frames(i as u64, n, period), n);
                i += n;
            }
        });
        let mut got = Vec::new();
        let mut dst = vec![0f32; 64 * 2];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while got.len() < total - 4000 && std::time::Instant::now() < deadline {
            if ring.count() > 2400 + 64 {
                ring.read(&mut dst, 64, 2, 1.0, SR as u32);
                got.extend(dst.chunks(2).map(|p| p[0]));
            } else {
                std::thread::yield_now();
            }
        }
        writer.join().unwrap();
        assert_eq!(ring.overruns(), 0);
        assert_eq!(ring.misuse(), 0);
        assert!(
            got.len() >= total - 4000,
            "reader got only {} frames",
            got.len()
        );
        // Skip the silent priming and the fade-in.
        let start = got.iter().position(|v| v.abs() > 0.0).unwrap_or(0) + 80;
        assert_smooth(&got[start..], period);
    }

    fn tone_through(in_rate: f64, out_rate: f64, freq: f64, seconds: f64) -> Vec<f32> {
        let ratio = in_rate / out_rate;
        let ring = StereoRing::with_ratio(in_rate as usize, (in_rate * 0.02) as usize, ratio);
        ring.set_max_target_frames((in_rate * 0.05) as usize);
        let period = in_rate / freq;
        let in_chunk = (in_rate / 100.0).round() as usize;
        let out_chunk = (out_rate / 1000.0).round() as usize;
        let mut n = 0u64;
        let mut dst = vec![0f32; out_chunk * 2];
        let mut out = Vec::new();
        let (mut t_w, mut t_r) = (0.0f64, 0.0f64);
        while t_r < seconds {
            if t_w <= t_r + 0.025 {
                let chunk: Vec<f32> = sine_frames(n, in_chunk, period)
                    .iter()
                    .map(|v| 0.5 * v)
                    .collect();
                ring.write(&chunk, in_chunk);
                n += in_chunk as u64;
                t_w += in_chunk as f64 / in_rate;
            } else {
                ring.read(&mut dst, out_chunk, 2, ratio, in_rate as u32);
                t_r += out_chunk as f64 / out_rate;
                out.extend(dst.chunks(2).map(|p| p[0]));
            }
        }
        assert_eq!(ring.underruns(), 0, "{} -> {}", in_rate, out_rate);
        out
    }

    /// Amplitude of `freq` in `x` (a single-bin DFT with a Hann window).
    fn level(x: &[f32], rate: f64, freq: f64) -> f64 {
        let n = x.len();
        let (mut re, mut im, mut wsum) = (0f64, 0f64, 0f64);
        for (i, &v) in x.iter().enumerate() {
            let win = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
            let a = 2.0 * PI * freq * i as f64 / rate;
            re += v as f64 * win * a.cos();
            im += v as f64 * win * a.sin();
            wsum += win;
        }
        2.0 * (re * re + im * im).sqrt() / wsum
    }

    /// The last two seconds of a long run, once the clock correction has settled (it
    /// briefly shifts the pitch by up to 0.5% while it pulls the fill to the target).
    fn settled(out: &[f32], out_rate: f64) -> &[f32] {
        &out[out.len() - 2 * out_rate as usize..]
    }

    fn check_conversion(in_rate: f64, out_rate: f64) {
        let out = tone_through(in_rate, out_rate, 1000.0, 30.0);
        let steady = settled(&out, out_rate);
        let a = level(steady, out_rate, 1000.0);
        assert!(
            (a - 0.5).abs() < 0.02,
            "{} -> {}: 1 kHz at {}",
            in_rate,
            out_rate,
            a
        );
        if (in_rate - out_rate).abs() > 1.0 {
            // Played at the wrong speed the tone would land here instead.
            let off = level(steady, out_rate, 1000.0 * in_rate / out_rate);
            assert!(
                off < 0.01,
                "{} -> {}: wrong-pitch tone {}",
                in_rate,
                out_rate,
                off
            );
        }
    }

    #[test]
    fn converts_44k1_to_48k() {
        check_conversion(44100.0, 48000.0);
    }

    #[test]
    fn converts_48k_to_44k1() {
        check_conversion(48000.0, 44100.0);
    }

    #[test]
    fn converts_96k_to_48k() {
        check_conversion(96000.0, 48000.0);
    }

    #[test]
    fn converts_192k_and_88k2_to_48k() {
        check_conversion(192000.0, 48000.0);
        check_conversion(88200.0, 48000.0);
    }

    #[test]
    fn downsampling_filters_what_the_output_cannot_carry() {
        // A 30 kHz tone in a 96 kHz source would fold back to 18 kHz at 48 kHz.
        let out = tone_through(96000.0, 48000.0, 30000.0, 30.0);
        let steady = settled(&out, 48000.0);
        let alias = level(steady, 48000.0, 18000.0);
        assert!(alias < 0.5 * 0.1, "alias at 18 kHz: {}", alias); // at least 20 dB down
    }

    #[test]
    fn plan_resolves_custom_sizes_within_bounds() {
        let base = LatencyPlan::for_mode(LatencyMode::Balanced);
        assert_eq!(
            LatencyPlan::resolve(LatencyMode::Balanced, &BufferConfig::default()),
            base
        );
        let cfg = BufferConfig {
            queue_ms: 12.0,
            max_queue_ms: 0.0,
            output_ms: 1.0,
            adaptive: false,
        };
        let p = LatencyPlan::resolve(LatencyMode::Safest, &cfg);
        assert_eq!(p.ring_ms, 12.0);
        assert_eq!(p.ring_max_ms, 60.0);
        assert_eq!(p.output_ms, OUTPUT_MS_RANGE.0);
        assert!(!p.adaptive);
        let cfg = BufferConfig {
            queue_ms: 9000.0,
            max_queue_ms: 10.0,
            output_ms: f64::NAN,
            adaptive: true,
        };
        let p = LatencyPlan::resolve(LatencyMode::Lowest, &cfg);
        assert_eq!(p.ring_ms, QUEUE_MS_RANGE.1);
        assert_eq!(p.ring_max_ms, QUEUE_MS_RANGE.1); // never below the queue size
        assert_eq!(p.output_ms, 10.0);
    }

    #[test]
    fn default_plan_does_not_raise_latency() {
        for (mode, ring, out) in [
            (LatencyMode::Lowest, 8.0, 10.0),
            (LatencyMode::Balanced, 18.0, 15.0),
            (LatencyMode::Safest, 35.0, 30.0),
        ] {
            let p = LatencyPlan::resolve(mode, &BufferConfig::default());
            assert_eq!((p.ring_ms, p.output_ms), (ring, out));
        }
    }

    #[test]
    fn buffer_config_apply_sanitises() {
        let mut c = BufferConfig::default();
        c.apply(Some(12.34), None, Some(-5.0), Some(false));
        assert_eq!(
            c,
            BufferConfig {
                queue_ms: 12.3,
                max_queue_ms: 0.0,
                output_ms: 0.0,
                adaptive: false
            }
        );
        c.apply(Some(1e9), Some(f64::NAN), Some(1.0), None);
        assert_eq!(c.queue_ms, QUEUE_MS_RANGE.1);
        assert_eq!(c.max_queue_ms, 0.0);
        assert_eq!(c.output_ms, OUTPUT_MS_RANGE.0);
        assert!(!c.adaptive);
        c.apply(Some(0.0), None, None, Some(true));
        assert_eq!(
            c,
            BufferConfig {
                queue_ms: 0.0,
                max_queue_ms: 0.0,
                output_ms: OUTPUT_MS_RANGE.0,
                adaptive: true
            }
        );
    }

    #[test]
    fn buffer_config_reads_old_and_partial_json() {
        let c: BufferConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(c, BufferConfig::default());
        let c: BufferConfig =
            serde_json::from_str(r#"{"QueueMs": 20, "Adaptive": false}"#).unwrap();
        assert_eq!(c.queue_ms, 20.0);
        assert!(!c.adaptive);
        let text = serde_json::to_string(&BufferConfig::default()).unwrap();
        assert!(text.contains("\"QueueMs\"") && text.contains("\"Adaptive\""));
    }
}
