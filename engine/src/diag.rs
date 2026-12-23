//! Diagnostics: counters the audio threads update without locks or allocation, and the
//! control-plane side that turns them into snapshots about once a second.
//!
//! Every value is labelled in the snapshot as measured (read from the running engine or
//! from Windows), estimated (derived from measured values plus assumptions) or
//! unavailable (the engine has no way to know it, such as Bluetooth latency).

use crate::pcm::SampleFormat;
use crate::ring::{LatencyMode, LatencyPlan, StereoRing};
use crate::wasapi::WaveFormat;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ------------------------------------------------------------------ histogram

/// Number of histogram buckets: four per doubling, from 64 ns to several seconds.
pub const BUCKETS: usize = 104;

/// Which bucket a duration in nanoseconds falls in. The first four buckets are 64 ns
/// wide; after that each doubling of time is split into four (so a bucket's width is at
/// most a quarter of its lower edge, and a percentile read from it is within 25%).
#[inline]
pub fn bucket_of(ns: u64) -> usize {
    let x = ns >> 6;
    if x < 4 {
        return x as usize;
    }
    let lz = 63 - x.leading_zeros() as usize; // floor(log2(x)), at least 2
    let frac = ((x >> (lz - 2)) & 3) as usize;
    ((lz - 1) * 4 + frac).min(BUCKETS - 1)
}

/// The upper edge of a bucket, in nanoseconds.
pub fn bucket_upper_ns(i: usize) -> u64 {
    if i < 4 {
        return (i as u64 + 1) * 64;
    }
    let lz = i / 4 + 1;
    let frac = (i % 4) as u64;
    ((5 + frac) << (lz - 2)) * 64
}

/// A fixed-size, lock-free histogram of durations.
pub struct Histogram {
    buckets: [AtomicU64; BUCKETS],
    count: AtomicU64,
    sum_ns: AtomicU64,
    max_ns: AtomicU64,
}

impl Default for Histogram {
    fn default() -> Self {
        Histogram {
            buckets: std::array::from_fn(|_| AtomicU64::new(0)),
            count: AtomicU64::new(0),
            sum_ns: AtomicU64::new(0),
            max_ns: AtomicU64::new(0),
        }
    }
}

/// A histogram's state at one moment, for windowed percentiles.
#[derive(Clone)]
pub struct HistMark {
    counts: [u64; BUCKETS],
    count: u64,
    sum_ns: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HistSummary {
    pub count: u64,
    pub mean_us: f64,
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub max_us: f64,
}

impl Histogram {
    #[inline]
    pub fn record_ns(&self, ns: u64) {
        self.buckets[bucket_of(ns)].fetch_add(1, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum_ns.fetch_add(ns, Ordering::Relaxed);
        self.max_ns.fetch_max(ns, Ordering::Relaxed);
    }

    #[inline]
    pub fn record(&self, d: Duration) {
        self.record_ns(d.as_nanos().min(u64::MAX as u128) as u64);
    }

    pub fn mark(&self) -> HistMark {
        HistMark {
            counts: std::array::from_fn(|i| self.buckets[i].load(Ordering::Relaxed)),
            count: self.count.load(Ordering::Relaxed),
            sum_ns: self.sum_ns.load(Ordering::Relaxed),
        }
    }

    /// Everything recorded since the histogram was made.
    pub fn summary(&self) -> HistSummary {
        let m = self.mark();
        summarize(
            &m.counts,
            m.count,
            m.sum_ns,
            Some(self.max_ns.load(Ordering::Relaxed)),
        )
    }
}

/// What was recorded between two marks (the maximum is the upper edge of the highest
/// bucket used, since the exact maximum of a window is not kept).
pub fn window_summary(old: &HistMark, new: &HistMark) -> HistSummary {
    let counts: [u64; BUCKETS] =
        std::array::from_fn(|i| new.counts[i].saturating_sub(old.counts[i]));
    summarize(
        &counts,
        new.count.saturating_sub(old.count),
        new.sum_ns.saturating_sub(old.sum_ns),
        None,
    )
}

fn summarize(counts: &[u64; BUCKETS], count: u64, sum_ns: u64, max_ns: Option<u64>) -> HistSummary {
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return HistSummary::default();
    }
    let top = counts.iter().rposition(|&c| c > 0).unwrap_or(0);
    let max = max_ns.unwrap_or_else(|| bucket_upper_ns(top));
    let pct = |p: f64| -> f64 {
        let want = ((p * total as f64).ceil() as u64).max(1);
        let mut acc = 0;
        for (i, &c) in counts.iter().enumerate() {
            acc += c;
            if acc >= want {
                return bucket_upper_ns(i).min(max) as f64 / 1000.0;
            }
        }
        max as f64 / 1000.0
    };
    HistSummary {
        count,
        mean_us: if count > 0 {
            sum_ns as f64 / count as f64 / 1000.0
        } else {
            0.0
        },
        p50_us: pct(0.50),
        p95_us: pct(0.95),
        p99_us: pct(0.99),
        max_us: max as f64 / 1000.0,
    }
}

// ----------------------------------------------------------- audio counters

/// Queue fill statistics: a window the control plane empties once a second, and totals
/// since the session started.
pub struct Occupancy {
    win_min: AtomicU32,
    win_max: AtomicU32,
    win_sum: AtomicU64,
    win_n: AtomicU64,
    all_min: AtomicU32,
    all_max: AtomicU32,
    all_sum: AtomicU64,
    all_n: AtomicU64,
}

impl Default for Occupancy {
    fn default() -> Self {
        Occupancy {
            win_min: AtomicU32::new(u32::MAX),
            win_max: AtomicU32::new(0),
            win_sum: AtomicU64::new(0),
            win_n: AtomicU64::new(0),
            all_min: AtomicU32::new(u32::MAX),
            all_max: AtomicU32::new(0),
            all_sum: AtomicU64::new(0),
            all_n: AtomicU64::new(0),
        }
    }
}

/// Min, average and max fill over some span, in frames (None if nothing was recorded).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OccStats {
    pub min: u32,
    pub avg: f64,
    pub max: u32,
    pub samples: u64,
}

impl Occupancy {
    #[inline]
    pub fn record(&self, frames: u32) {
        self.win_min.fetch_min(frames, Ordering::Relaxed);
        self.win_max.fetch_max(frames, Ordering::Relaxed);
        self.win_sum.fetch_add(frames as u64, Ordering::Relaxed);
        self.win_n.fetch_add(1, Ordering::Relaxed);
        self.all_min.fetch_min(frames, Ordering::Relaxed);
        self.all_max.fetch_max(frames, Ordering::Relaxed);
        self.all_sum.fetch_add(frames as u64, Ordering::Relaxed);
        self.all_n.fetch_add(1, Ordering::Relaxed);
    }

    /// Takes the current window and starts a new one.
    pub fn take_window(&self) -> Option<OccStats> {
        let n = self.win_n.swap(0, Ordering::Relaxed);
        let sum = self.win_sum.swap(0, Ordering::Relaxed);
        let min = self.win_min.swap(u32::MAX, Ordering::Relaxed);
        let max = self.win_max.swap(0, Ordering::Relaxed);
        if n == 0 {
            None
        } else {
            Some(OccStats {
                min: min.min(max),
                avg: sum as f64 / n as f64,
                max,
                samples: n,
            })
        }
    }

    pub fn since_start(&self) -> Option<OccStats> {
        let n = self.all_n.load(Ordering::Relaxed);
        if n == 0 {
            return None;
        }
        let max = self.all_max.load(Ordering::Relaxed);
        Some(OccStats {
            min: self.all_min.load(Ordering::Relaxed).min(max),
            avg: self.all_sum.load(Ordering::Relaxed) as f64 / n as f64,
            max,
            samples: n,
        })
    }
}

/// Counters the capture/processing thread and the output thread update in real time.
/// Every update is a relaxed atomic operation: no locks, no allocation.
pub struct AudioCounters {
    pub started: Instant,
    pub capture_packets: AtomicU64,
    pub capture_frames: AtomicU64,
    /// Packets Windows flagged as following a gap in the captured stream.
    pub discontinuities: AtomicU64,
    /// Packets Windows flagged as silent.
    pub silent_packets: AtomicU64,
    /// Captured frames thrown away because a packet was larger than the buffer sized for
    /// the device's maximum (should never happen; counted in case a driver misreports).
    pub capture_truncated: AtomicU64,
    pub output_frames: AtomicU64,
    /// Output samples that would have exceeded full scale and were clipped.
    pub clipped_samples: AtomicU64,
    /// Output buffers that needed at least one clipped sample.
    pub clip_events: AtomicU64,
    /// Time to convert, render and queue one captured packet.
    pub process: Histogram,
    /// Time the output loop spends working in one iteration.
    pub render_work: Histogram,
    /// Time between the starts of two output loop iterations (scheduling jitter shows
    /// here).
    pub render_wake: Histogram,
    /// Time spent in the renderer, and source frames it rendered.
    pub dsp_ns: AtomicU64,
    pub dsp_frames: AtomicU64,
    pub last_packet_frames: AtomicU32,
    pub last_padding_frames: AtomicU32,
    /// The delay the renderer adds now (f32 frames at the source rate, as bits) and the
    /// processing chain's (whole frames), published by the processing thread after each
    /// block from the settings it actually ran with.
    pub render_latency_bits: AtomicU32,
    pub processing_latency_frames: AtomicU32,
    pub peak_in: AtomicU32,
    pub peak_out: AtomicU32,
    pub occupancy: Occupancy,
}

impl AudioCounters {
    pub fn new() -> AudioCounters {
        AudioCounters {
            started: Instant::now(),
            capture_packets: AtomicU64::new(0),
            capture_frames: AtomicU64::new(0),
            discontinuities: AtomicU64::new(0),
            silent_packets: AtomicU64::new(0),
            capture_truncated: AtomicU64::new(0),
            output_frames: AtomicU64::new(0),
            clipped_samples: AtomicU64::new(0),
            clip_events: AtomicU64::new(0),
            process: Histogram::default(),
            render_work: Histogram::default(),
            render_wake: Histogram::default(),
            dsp_ns: AtomicU64::new(0),
            dsp_frames: AtomicU64::new(0),
            last_packet_frames: AtomicU32::new(0),
            last_padding_frames: AtomicU32::new(0),
            render_latency_bits: AtomicU32::new(0f32.to_bits()),
            processing_latency_frames: AtomicU32::new(0),
            peak_in: AtomicU32::new(0),
            peak_out: AtomicU32::new(0),
            occupancy: Occupancy::default(),
        }
    }

    /// Audio side: records the delay the renderer and the processing chain add now.
    /// Two relaxed stores; real-time safe.
    #[inline]
    pub fn set_dsp_latency(&self, render_frames: f64, processing_frames: usize) {
        self.render_latency_bits
            .store((render_frames.max(0.0) as f32).to_bits(), Ordering::Relaxed);
        self.processing_latency_frames.store(
            processing_frames.min(u32::MAX as usize) as u32,
            Ordering::Relaxed,
        );
    }

    /// The renderer's and the chain's delay as last published, in frames.
    pub fn dsp_latency(&self) -> (f64, f64) {
        let render = f32::from_bits(self.render_latency_bits.load(Ordering::Relaxed)) as f64;
        (
            if render.is_finite() { render } else { 0.0 },
            self.processing_latency_frames.load(Ordering::Relaxed) as f64,
        )
    }

    /// One writer per peak, so a plain read-modify-write is enough.
    #[inline]
    pub fn hold_peak(a: &AtomicU32, v: f32) {
        if v > f32::from_bits(a.load(Ordering::Relaxed)) {
            a.store(v.to_bits(), Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn add_clips(&self, clipped: usize) {
        if clipped > 0 {
            self.clipped_samples
                .fetch_add(clipped as u64, Ordering::Relaxed);
            self.clip_events.fetch_add(1, Ordering::Relaxed);
        }
    }
}

// ---------------------------------------------------- control-plane snapshot

/// The engine's overall state, as the app sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineState {
    Idle,
    Starting,
    Running,
    Recovering,
    Faulted,
}

impl EngineState {
    pub fn name(self) -> &'static str {
        match self {
            EngineState::Idle => "Idle",
            EngineState::Starting => "Starting",
            EngineState::Running => "Running",
            EngineState::Recovering => "Recovering",
            EngineState::Faulted => "Faulted",
        }
    }
}

/// One device stream of a session.
#[derive(Clone, Debug, Default)]
pub struct StreamInfo {
    pub id: String,
    pub name: String,
    pub format: WaveFormat,
}

/// What a session was set up with; fixed for its lifetime.
#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub source: Option<StreamInfo>,
    pub output: Option<StreamInfo>,
    /// The rate the renderer and queue run at (the source's, or the output's for the test
    /// sound).
    pub source_rate: u32,
    pub output_rate: u32,
    pub source_channels: usize,
    pub mode: LatencyMode,
    pub plan: LatencyPlan,
    pub demo: bool,
    pub capture_mode: &'static str,
    pub layout: String,
    pub output_map: String,
    pub renderer: String,
}

/// A live session as the control plane reads it.
pub struct EngineView {
    pub session: u64,
    pub running: bool,
    pub counters: Arc<AudioCounters>,
    pub ring: Arc<StereoRing>,
    pub info: SessionInfo,
}

/// One fault, kept for the error history.
#[derive(Clone, Debug)]
pub struct ErrorRecord {
    pub at_unix_ms: u64,
    pub session: u64,
    pub reason: &'static str,
    pub side: &'static str,
    pub message: String,
    pub hresult: Option<i32>,
}

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One second of rolled-up measurements.
#[derive(Clone, Copy, Debug, Default)]
struct Second {
    occ: Option<OccStats>,
    peak_in: f32,
    peak_out: f32,
    dsp_ns: u64,
    dsp_frames: u64,
}

/// Bounded history lengths.
pub const ERROR_HISTORY: usize = 32;
pub const DEVICE_EVENT_HISTORY: usize = 32;
const WINDOW_SECONDS: usize = 5;

/// The control-plane half: rolls the audio counters into a five-second window once a
/// second and keeps the error history. Only the command thread uses it.
pub struct Monitor {
    session: u64,
    seconds: VecDeque<Second>,
    process_marks: VecDeque<HistMark>,
    work_marks: VecDeque<HistMark>,
    wake_marks: VecDeque<HistMark>,
    last_dsp: (u64, u64),
    errors: VecDeque<ErrorRecord>,
    device_events: VecDeque<Value>,
}

impl Default for Monitor {
    fn default() -> Self {
        Monitor {
            session: u64::MAX,
            seconds: VecDeque::new(),
            process_marks: VecDeque::new(),
            work_marks: VecDeque::new(),
            wake_marks: VecDeque::new(),
            last_dsp: (0, 0),
            errors: VecDeque::new(),
            device_events: VecDeque::new(),
        }
    }
}

fn push_bounded<T>(q: &mut VecDeque<T>, v: T, cap: usize) {
    if q.len() == cap {
        q.pop_front();
    }
    q.push_back(v);
}

impl Monitor {
    /// Call about once a second while a session runs.
    pub fn roll(&mut self, view: &EngineView) {
        let c = &view.counters;
        if view.session != self.session {
            self.session = view.session;
            self.seconds.clear();
            self.process_marks.clear();
            self.work_marks.clear();
            self.wake_marks.clear();
            self.last_dsp = (0, 0);
        }
        let dsp = (
            c.dsp_ns.load(Ordering::Relaxed),
            c.dsp_frames.load(Ordering::Relaxed),
        );
        let s = Second {
            occ: c.occupancy.take_window(),
            peak_in: f32::from_bits(c.peak_in.swap(0, Ordering::Relaxed)),
            peak_out: f32::from_bits(c.peak_out.swap(0, Ordering::Relaxed)),
            dsp_ns: dsp.0.saturating_sub(self.last_dsp.0),
            dsp_frames: dsp.1.saturating_sub(self.last_dsp.1),
        };
        self.last_dsp = dsp;
        push_bounded(&mut self.seconds, s, WINDOW_SECONDS);
        push_bounded(
            &mut self.process_marks,
            c.process.mark(),
            WINDOW_SECONDS + 1,
        );
        push_bounded(
            &mut self.work_marks,
            c.render_work.mark(),
            WINDOW_SECONDS + 1,
        );
        push_bounded(
            &mut self.wake_marks,
            c.render_wake.mark(),
            WINDOW_SECONDS + 1,
        );
    }

    pub fn record_error(&mut self, e: ErrorRecord) {
        push_bounded(&mut self.errors, e, ERROR_HISTORY);
    }

    #[cfg(test)]
    pub fn errors(&self) -> impl Iterator<Item = &ErrorRecord> {
        self.errors.iter()
    }

    /// Keeps a Windows device notification (already described as JSON) with its time.
    pub fn record_device_event(&mut self, mut event: Value) {
        event["atUnixMs"] = json!(unix_ms());
        push_bounded(&mut self.device_events, event, DEVICE_EVENT_HISTORY);
    }

    fn window_occ(&self) -> Option<OccStats> {
        let mut out: Option<OccStats> = None;
        let mut weighted = 0.0;
        for o in self.seconds.iter().filter_map(|s| s.occ) {
            weighted += o.avg * o.samples as f64;
            out = Some(match out {
                None => o,
                Some(a) => OccStats {
                    min: a.min.min(o.min),
                    max: a.max.max(o.max),
                    avg: 0.0,
                    samples: a.samples + o.samples,
                },
            });
        }
        out.map(|mut o| {
            o.avg = weighted / o.samples.max(1) as f64;
            o
        })
    }

    /// The full diagnostics snapshot. `view` is the live session, if any.
    pub fn snapshot(
        &self,
        state: EngineState,
        view: Option<&EngineView>,
        recovery: Value,
        devices: Value,
    ) -> Value {
        let errors: Vec<Value> = self
            .errors
            .iter()
            .map(|e| json!({ "atUnixMs": e.at_unix_ms, "session": e.session, "reason": e.reason, "side": e.side, "message": e.message, "hresult": e.hresult.map(|h| format!("0x{:08X}", h as u32)) }))
            .collect();
        let mut out = json!({
            "state": state.name(),
            "atUnixMs": unix_ms(),
            "errors": errors,
            "deviceEvents": self.device_events.iter().cloned().collect::<Vec<_>>(),
            "recovery": recovery,
            "devices": devices,
            "session": Value::Null,
        });
        if let Some(v) = view {
            out["session"] = self.session_json(v);
        }
        out
    }

    fn session_json(&self, v: &EngineView) -> Value {
        let c = &v.counters;
        let info = &v.info;
        let src_rate = info.source_rate.max(1) as f64;
        let out_rate = info.output_rate.max(1) as f64;
        let ms_src = |frames: f64| 1000.0 * frames / src_rate;
        let occ_json = |o: Option<OccStats>| match o {
            Some(o) => {
                json!({ "minMs": ms_src(o.min as f64), "avgMs": ms_src(o.avg), "maxMs": ms_src(o.max as f64), "samples": o.samples })
            }
            None => Value::Null,
        };
        let hist_json = |h: HistSummary| json!({ "count": h.count, "meanUs": h.mean_us, "p50Us": h.p50_us, "p95Us": h.p95_us, "p99Us": h.p99_us, "maxUs": h.max_us });
        let window = |marks: &VecDeque<HistMark>| match (marks.front(), marks.back()) {
            (Some(a), Some(b)) if marks.len() > 1 => hist_json(window_summary(a, b)),
            _ => Value::Null,
        };

        // CPU share of the renderer: time spent rendering over the audio time rendered.
        let (win_ns, win_frames) = self
            .seconds
            .iter()
            .fold((0u64, 0u64), |a, s| (a.0 + s.dsp_ns, a.1 + s.dsp_frames));
        let share = |ns: u64, frames: u64| {
            if frames == 0 {
                Value::Null
            } else {
                json!(100.0 * (ns as f64 / 1e9) / (frames as f64 / src_rate))
            }
        };
        let total_share = share(
            c.dsp_ns.load(Ordering::Relaxed),
            c.dsp_frames.load(Ordering::Relaxed),
        );

        // Latency: the engine's own part, from measured pieces.
        let window_occ = self.window_occ();
        let queue_ms = window_occ
            .map(|o| ms_src(o.avg))
            .unwrap_or_else(|| ms_src(v.ring.count() as f64));
        let packet_frames = c.last_packet_frames.load(Ordering::Relaxed) as f64;
        let packet_ms = if info.demo {
            0.0
        } else {
            ms_src(packet_frames)
        };
        let output_ms = 1000.0 * c.last_padding_frames.load(Ordering::Relaxed) as f64 / out_rate;
        let (render_frames, processing_frames) = c.dsp_latency();
        let total = crate::engine::LatencyBreakdown::from_parts(
            packet_ms,
            queue_ms,
            output_ms,
            processing_frames,
            render_frames,
            info.source_rate,
        );

        let (peak_in, peak_out) = self.seconds.iter().fold((0f32, 0f32), |a, s| {
            (a.0.max(s.peak_in), a.1.max(s.peak_out))
        });
        let stream = |s: &Option<StreamInfo>| match s {
            Some(s) => json!({
                "id": s.id, "name": s.name, "sampleRate": s.format.sample_rate, "channels": s.format.channels,
                "channelMask": format!("0x{:X}", s.format.channel_mask), "bits": s.format.bits, "validBits": s.format.valid_bits,
                "sampleFormat": s.format.sample_format().map(SampleFormat::name), "describe": s.format.to_string(),
            }),
            None => Value::Null,
        };
        let uptime = c.started.elapsed().as_secs_f64();
        json!({
            "id": v.session,
            "running": v.running,
            "uptimeS": uptime,
            "demo": info.demo,
            "source": stream(&info.source),
            "output": stream(&info.output),
            "sourceRate": info.source_rate,
            "outputRate": info.output_rate,
            "sourceChannels": info.source_channels,
            "layout": info.layout,
            "outputMap": info.output_map,
            "renderer": info.renderer,
            "captureMode": info.capture_mode,
            "buffering": {
                "mode": info.mode.name(),
                "queueMs": info.plan.ring_ms,
                "maxQueueMs": info.plan.ring_max_ms,
                "outputMs": info.plan.output_ms,
                "adaptive": info.plan.adaptive,
                "targetMs": ms_src(v.ring.target_frames() as f64),
                "baseTargetMs": ms_src(v.ring.base_target_frames() as f64),
                "maxTargetMs": ms_src(v.ring.max_target_frames() as f64),
                "shrinks": v.ring.shrinks(),
                "clockCorrectionPpm": v.ring.epsilon() * 1e6,
            },
            "counters": {
                "captureFrames": c.capture_frames.load(Ordering::Relaxed),
                "capturePackets": c.capture_packets.load(Ordering::Relaxed),
                "outputFrames": c.output_frames.load(Ordering::Relaxed),
                "underruns": v.ring.underruns(),
                "overruns": v.ring.overruns(),
                "droppedFrames": v.ring.dropped_frames() + c.capture_truncated.load(Ordering::Relaxed),
                "skippedFrames": v.ring.skipped_frames(),
                "discontinuities": c.discontinuities.load(Ordering::Relaxed),
                "silentPackets": c.silent_packets.load(Ordering::Relaxed),
                "clippedSamples": c.clipped_samples.load(Ordering::Relaxed),
                "clipEvents": c.clip_events.load(Ordering::Relaxed),
                "queueMisuse": v.ring.misuse(),
            },
            "levels": { "peakInDb5s": db(peak_in), "peakOutDb5s": db(peak_out) },
            "queue": { "nowMs": ms_src(v.ring.count() as f64), "last5s": occ_json(window_occ), "sinceStart": occ_json(c.occupancy.since_start()) },
            "timing": {
                "packetProcess": { "sinceStart": hist_json(c.process.summary()), "last5s": window(&self.process_marks) },
                "outputWork": { "sinceStart": hist_json(c.render_work.summary()), "last5s": window(&self.work_marks) },
                "outputWake": { "sinceStart": hist_json(c.render_wake.summary()), "last5s": window(&self.wake_marks) },
                "dspCpuPercent": { "last5s": share(win_ns, win_frames), "sinceStart": total_share },
                "note": "Durations are measured with the system's high-resolution clock (QueryPerformanceCounter on Windows); percentiles come from a histogram with buckets at most 25% wide.",
            },
            "latency": {
                "totalMs": { "value": total.total_ms, "kind": "estimated" },
                "engineMs": { "value": total.total_ms, "kind": "estimated" },
                "capturePacketMs": { "value": packet_ms, "kind": if info.demo { "unavailable" } else { "estimated" } },
                "queueMs": { "value": queue_ms, "kind": "measured" },
                "outputBufferMs": { "value": output_ms, "kind": "measured" },
                "processingMs": { "value": total.processing_ms, "kind": "computed" },
                "processingFrames": processing_frames,
                "renderMs": { "value": total.render_ms, "kind": "computed" },
                "renderFrames": render_frames,
                "resamplerMs": { "value": 0.0, "kind": "computed" },
                "bluetoothMs": { "value": Value::Null, "kind": "unavailable" },
                "note": "Total is the captured packet, the queue (average over 5 s), audio waiting in the headphones' Windows buffer, the processing chain (impulse response block, limiter look-ahead) and the renderer (fixed filter and delay offsets, tone match). The resampler reads inside the queue, so it adds nothing on top of it. Windows' own mixing, the driver and Bluetooth transmission come on top and are not included; Bluetooth latency is not reported by Windows.",
            },
        })
    }
}

pub fn db(peak: f32) -> f64 {
    if peak <= 1e-6 {
        -120.0
    } else {
        20.0 * (peak as f64).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_continuous_and_ordered() {
        let mut prev = 0;
        for i in 0..BUCKETS {
            let up = bucket_upper_ns(i);
            assert!(up > prev, "bucket {} upper {} not above {}", i, up, prev);
            // Every value just below the upper edge lands in this bucket.
            assert_eq!(bucket_of(up - 1), i, "value {} ", up - 1);
            if i + 1 < BUCKETS {
                assert_eq!(bucket_of(up), i + 1);
            }
            if i >= 4 {
                let low = bucket_upper_ns(i - 1);
                assert!(
                    (up - low) as f64 <= 0.25 * low as f64 + 1.0,
                    "bucket {} too wide",
                    i
                );
            }
            prev = up;
        }
        assert_eq!(bucket_of(u64::MAX), BUCKETS - 1);
        assert!(bucket_upper_ns(BUCKETS - 1) > 4_000_000_000);
    }

    #[test]
    fn percentiles_from_known_data() {
        let h = Histogram::default();
        for us in 1..=1000u64 {
            h.record_ns(us * 1000);
        }
        let s = h.summary();
        assert_eq!(s.count, 1000);
        assert!((s.mean_us - 500.5).abs() < 0.01);
        assert!(
            s.p50_us >= 500.0 && s.p50_us <= 500.0 * 1.25,
            "p50 {}",
            s.p50_us
        );
        assert!(s.p95_us >= 950.0 && s.p95_us <= 1000.0, "p95 {}", s.p95_us);
        assert!(s.p99_us >= 990.0 && s.p99_us <= 1000.0, "p99 {}", s.p99_us);
        assert_eq!(s.max_us, 1000.0);
    }

    #[test]
    fn window_summary_only_sees_new_samples() {
        let h = Histogram::default();
        for _ in 0..100 {
            h.record_ns(10_000);
        }
        let a = h.mark();
        for _ in 0..10 {
            h.record_ns(2_000_000);
        }
        let w = window_summary(&a, &h.mark());
        assert_eq!(w.count, 10);
        assert!(w.p50_us >= 2000.0 && w.p50_us <= 2500.0);
        assert!((w.mean_us - 2000.0).abs() < 1e-6);
        assert_eq!(window_summary(&a, &a).count, 0);
    }

    #[test]
    fn occupancy_windows_and_totals() {
        let o = Occupancy::default();
        assert_eq!(o.take_window(), None);
        for v in [10, 20, 30] {
            o.record(v);
        }
        let w = o.take_window().unwrap();
        assert_eq!((w.min, w.max, w.samples), (10, 30, 3));
        assert!((w.avg - 20.0).abs() < 1e-9);
        o.record(5);
        assert_eq!(o.take_window().unwrap().min, 5);
        let all = o.since_start().unwrap();
        assert_eq!((all.min, all.max, all.samples), (5, 30, 4));
    }

    fn view(session: u64) -> EngineView {
        let ring = Arc::new(StereoRing::new(48000, 384));
        EngineView {
            session,
            running: true,
            counters: Arc::new(AudioCounters::new()),
            ring,
            info: SessionInfo {
                source: Some(StreamInfo {
                    id: "src".into(),
                    name: "Speakers (Virtual Audio Driver)".into(),
                    format: WaveFormat {
                        channels: 8,
                        sample_rate: 48000,
                        bits: 32,
                        valid_bits: 32,
                        block_align: 32,
                        channel_mask: 0x63F,
                        is_float: true,
                    },
                }),
                output: None,
                source_rate: 48000,
                output_rate: 48000,
                source_channels: 8,
                mode: LatencyMode::Lowest,
                plan: LatencyPlan::for_mode(LatencyMode::Lowest),
                demo: false,
                capture_mode: "event",
                layout: "FL FR".into(),
                output_map: "stereo".into(),
                renderer: "test".into(),
            },
        }
    }

    #[test]
    fn monitor_rolls_a_bounded_window_and_snapshots() {
        let mut m = Monitor::default();
        let v = view(1);
        for i in 0..8u32 {
            v.counters.occupancy.record(100 + i * 10);
            v.counters.dsp_ns.fetch_add(1_000_000, Ordering::Relaxed); // 1 ms of work
            v.counters.dsp_frames.fetch_add(48000, Ordering::Relaxed); // per second of audio
            v.counters.process.record_ns(50_000);
            m.roll(&v);
        }
        assert_eq!(m.seconds.len(), WINDOW_SECONDS);
        let occ = m.window_occ().unwrap();
        assert_eq!((occ.min, occ.max), (130, 170)); // the last five seconds only
        let snap = m.snapshot(EngineState::Running, Some(&v), json!({}), json!([]));
        let s = &snap["session"];
        assert_eq!(snap["state"], "Running");
        assert!((s["timing"]["dspCpuPercent"]["last5s"].as_f64().unwrap() - 0.1).abs() < 1e-9);
        assert_eq!(s["latency"]["bluetoothMs"]["kind"], "unavailable");
        assert_eq!(s["latency"]["engineMs"]["kind"], "estimated");
        assert_eq!(s["timing"]["packetProcess"]["last5s"]["count"], 5);
        assert_eq!(s["source"]["sampleFormat"], "32-bit float");
        // A new session starts a fresh window.
        m.roll(&view(2));
        assert_eq!(m.seconds.len(), 1);
    }

    #[test]
    fn error_history_is_bounded() {
        let mut m = Monitor::default();
        for i in 0..(ERROR_HISTORY + 10) {
            m.record_error(ErrorRecord {
                at_unix_ms: i as u64,
                session: 1,
                reason: "other",
                side: "engine",
                message: String::new(),
                hresult: None,
            });
        }
        assert_eq!(m.errors().count(), ERROR_HISTORY);
        assert_eq!(m.errors().next().unwrap().at_unix_ms, 10);
        for i in 0..(DEVICE_EVENT_HISTORY + 3) {
            m.record_device_event(json!({ "kind": "added", "n": i }));
        }
        let snap = m.snapshot(EngineState::Idle, None, json!(null), json!(null));
        let ev = snap["deviceEvents"].as_array().unwrap();
        assert_eq!(ev.len(), DEVICE_EVENT_HISTORY);
        assert_eq!(ev[0]["n"], 3);
        assert!(ev[0]["atUnixMs"].as_u64().unwrap() > 0);
        assert_eq!(snap["session"], Value::Null);
    }
}
