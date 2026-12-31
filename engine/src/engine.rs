//! The audio session: captures a (virtual) surround device in loopback, renders it
//! binaurally with head tracking and plays the result on the headphones.
//!
//! Two real-time threads run per session: the processing thread (capture, convert to
//! float, render, queue) and the output thread (resample from the queue, map to the
//! headphones' channels, convert to their format). Neither allocates, locks or logs while
//! audio runs; they report through atomic counters (`diag::AudioCounters`). Buffers are
//! sized once, from the devices' own buffer sizes, before the threads start.

use crate::diag::{AudioCounters, EngineView, SessionInfo};
use crate::dsp::fx::chain::FxChain;
use crate::dsp::fx::FxHandle;
use crate::dsp::hrtf::HrtfBinaural;
use crate::dsp::simple::SimpleBinaural;
use crate::dsp::{HeadProvider, RenderSettings, Renderer, Rng, SpeakerLayout};
use crate::fault::{Fault, FaultReason, Side};
use crate::mixer::sources::SourceBank;
use crate::pose::HeadPose;
use crate::remap::StereoFold;
use crate::ring::{BufferConfig, LatencyMode, LatencyPlan, StereoRing};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct EngineOptions {
    pub source_id: Option<String>,
    pub output_id: Option<String>,
    pub use_tracker: bool,
    /// Ignore the source device and play test noise.
    pub demo: bool,
    pub demo_azimuth: f64,
    /// With `demo` and no `demo_mask`: the test source's elevation (degrees, up positive).
    pub demo_elevation: f64,
    /// With `demo`: which test signal plays (the calibration test uses its own bursts).
    pub demo_signal: DemoSignal,
    /// With `demo`: a channel mask whose speakers the test noise visits in turn.
    pub demo_mask: u32,
    /// Use the mathematical head model instead of measured ear responses.
    pub simple_model: bool,
    /// Which measured ear responses to use (see `dsp::hrtf_set::profiles`).
    pub ear_profile: String,
    pub latency: LatencyMode,
    /// Custom buffer sizes and adaptive buffering (sizes of 0 use the latency mode's).
    pub buffering: BufferConfig,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            source_id: None,
            output_id: None,
            use_tracker: true,
            demo: false,
            demo_azimuth: 0.0,
            demo_elevation: 0.0,
            demo_signal: DemoSignal::Noise,
            demo_mask: 0,
            simple_model: false,
            ear_profile: crate::dsp::hrtf_set::BUILT_IN.to_string(),
            latency: LatencyMode::Lowest,
            buffering: BufferConfig::default(),
        }
    }
}

/// The test sound's signal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum DemoSignal {
    /// Soft noise bursts (the test sound).
    #[default]
    Noise,
    /// Band-limited pink-noise bursts for the calibration test (calibration/signals.rs).
    Calibration(crate::calibration::signals::CalibSignal),
    /// The stereo demo music for "Find your EQ" (dsp/music.rs); needs a two-speaker mask.
    Music,
}

/// The single test source of a demo session without a channel mask.
fn demo_source(opt: &EngineOptions) -> SpeakerLayout {
    let mut layout = SpeakerLayout::single(opt.demo_azimuth);
    layout.elevation[0] = opt.demo_elevation.clamp(-90.0, 90.0);
    layout
}

#[derive(Clone, Debug, Default)]
pub struct EngineStatus {
    pub running: bool,
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    pub tracker_rate: f64,
    pub input_db: f64,
    pub output_db: f64,
    pub buffer_ms: f64,
    pub underruns: u32,
    /// Everything Soundstage adds between capture and headphones (`latency.total_ms`):
    /// the source's packet, the queue, the output buffer, the processing chain and the
    /// renderer. Bluetooth comes on top and is not included.
    pub latency_ms: f64,
    /// The parts of `latency_ms`.
    pub latency: LatencyBreakdown,
    /// The queue size the engine aims for now (it grows after dropouts).
    pub target_ms: f64,
    /// Peak level per source channel since the last call, 0..1 (None when stopped).
    pub channel_peaks: Option<Vec<f32>>,
}

/// The delay Soundstage adds, by where it comes from, in milliseconds. Capture, queue and
/// output buffer are measured (or planned until measured); processing and render are
/// computed from the settings the audio thread is running with. Bluetooth transmission
/// and Windows' own mixing beyond the reported buffer are not included.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LatencyBreakdown {
    /// The last captured packet: its first sample waited that long before processing.
    pub capture_ms: f64,
    /// Audio waiting in the queue between processing and output (it includes the
    /// resampler's look-ahead, which never reaches past the newest queued frame).
    pub queue_ms: f64,
    /// Audio waiting in the headphones' Windows buffer.
    pub output_buffer_ms: f64,
    /// The processing chain: an impulse response's convolution block and the limiter's
    /// look-ahead, while they are on.
    pub processing_ms: f64,
    /// The renderer: fixed delay-line and filter offsets for a source straight ahead,
    /// and the tone match's linear-phase filter while it is on.
    pub render_ms: f64,
    pub total_ms: f64,
}

impl LatencyBreakdown {
    /// Builds the breakdown from its measured parts (ms) and the renderer's and chain's
    /// delays in frames at `dsp_rate`, the rate both run at (the source's).
    pub fn from_parts(
        capture_ms: f64,
        queue_ms: f64,
        output_buffer_ms: f64,
        processing_frames: f64,
        render_frames: f64,
        dsp_rate: u32,
    ) -> LatencyBreakdown {
        let ms = |frames: f64| {
            if frames.is_finite() && frames > 0.0 {
                1000.0 * frames / dsp_rate.max(1) as f64
            } else {
                0.0
            }
        };
        let (processing_ms, render_ms) = (ms(processing_frames), ms(render_frames));
        LatencyBreakdown {
            capture_ms,
            queue_ms,
            output_buffer_ms,
            processing_ms,
            render_ms,
            total_ms: capture_ms + queue_ms + output_buffer_ms + processing_ms + render_ms,
        }
    }

    /// As the protocol sends it (`status.latency`).
    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!({
            "totalMs": self.total_ms,
            "captureMs": self.capture_ms,
            "queueMs": self.queue_ms,
            "outputBufferMs": self.output_buffer_ms,
            "processingMs": self.processing_ms,
            "renderMs": self.render_ms,
        })
    }
}

/// What the engine tells its owner.
pub enum EngineEvent {
    StateChanged,
    Faulted { session: u64, fault: Fault },
    Log(String),
}

/// Per-session values the status reader and the audio threads share.
struct Session {
    ring: Arc<StereoRing>,
    chan_peaks: Vec<AtomicU32>,
    source_rate: u32,
    output_rate: u32,
    /// Planned output buffer and capture packet, used until measurements arrive.
    output_ms: f64,
    packet_ms: f64,
    layout: SpeakerLayout,
    counters: Arc<AudioCounters>,
    info: SessionInfo,
}

struct Shared {
    running: AtomicBool,
    quit: AtomicBool,
    in_peak: AtomicU32,
    out_peak: AtomicU32,
    session_id: AtomicU64,
    session: Mutex<Option<Arc<Session>>>,
    /// Set once by an audio thread on its way out after an error (never while audio runs).
    loop_fault: Mutex<Option<Fault>>,
    rate: Mutex<(Instant, u32, f64)>, // last measured time, sample count, rate
}

pub struct EngineHost {
    pub pose: Arc<HeadPose>,
    pub render: Arc<RenderSettings>,
    pub bypass: Arc<AtomicBool>,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    events: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    /// The processing chain (Soundstage EQ, dynamics, room stage) each session's renderer
    /// feeds; set once by the app.
    fx: Mutex<Option<FxHandle>>,
    /// Apps captured on their own and mixed in at positions of their own (see mixer/).
    pub app_sources: Arc<crate::mixer::sources::AppSources>,
}

const STOP_TIMEOUT: Duration = Duration::from_secs(6);

fn peak_max(a: &AtomicU32, v: f32) {
    // One writer per peak, so a plain read-modify-write is enough.
    let cur = f32::from_bits(a.load(Ordering::Relaxed));
    if v > cur {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

fn peak_of(buf: &[f32]) -> f32 {
    buf.iter().fold(0f32, |m, v| m.max(v.abs()))
}

fn track_channel_peaks(buf: &[f32], frames: usize, ch: usize, peaks: &[AtomicU32]) {
    if peaks.len() != ch || ch == 0 {
        return;
    }
    let mut local = [0f32; 32];
    let n = ch.min(32);
    for f in 0..frames {
        let o = f * ch;
        for c in 0..n {
            let a = buf[o + c].abs();
            if a > local[c] {
                local[c] = a;
            }
        }
    }
    for c in 0..n {
        peak_max(&peaks[c], local[c]);
    }
}

/// Records one block's input and output peaks for the status line and diagnostics.
fn note_levels(
    shared: &Shared,
    session: &Session,
    input: &[f32],
    frames: usize,
    ch: usize,
    output: &[f32],
) {
    let pi = peak_of(&input[..frames * ch]);
    peak_max(&shared.in_peak, pi);
    AudioCounters::hold_peak(&session.counters.peak_in, pi);
    track_channel_peaks(input, frames, ch, &session.chan_peaks);
    let po = peak_of(&output[..frames * 2]);
    peak_max(&shared.out_peak, po);
    AudioCounters::hold_peak(&session.counters.peak_out, po);
}

/// What the processing thread runs for each block: the main renderer, the apps captured
/// on their own (if the user set any), and the processing chain (room stage, Soundstage
/// EQ, dynamics, safety limiter) once, on the sum of both. Separated apps are added to the
/// binaural bus before the chain, so they get the same room, EQ and dynamics as the main
/// mix and there is still exactly one limiter. Every buffer is allocated when the session
/// starts; `process` allocates nothing and takes no locks.
struct SessionDsp {
    renderer: Box<dyn Renderer>,
    bank: Option<SourceBank>,
    chain: Option<FxChain>,
}

impl SessionDsp {
    fn new(
        renderer: Box<dyn Renderer>,
        bank: Option<SourceBank>,
        fx: Option<&FxHandle>,
        sample_rate: u32,
    ) -> SessionDsp {
        SessionDsp {
            renderer,
            bank,
            chain: fx.map(|fx| fx.new_chain(sample_rate)),
        }
    }

    /// Renders one block into `output` (interleaved stereo). For the direct comparison
    /// (`bypass`) the main mix is folded to stereo, separated apps are added as plain
    /// stereo and the chain is skipped, as before. Real-time safe.
    #[inline]
    fn process(
        &mut self,
        fold: &StereoFold,
        bypass: bool,
        input: &[f32],
        frames: usize,
        output: &mut [f32],
    ) {
        if bypass {
            fold.process(input, frames, output);
        } else {
            self.renderer.process(input, frames, output);
        }
        if let Some(b) = self.bank.as_mut() {
            b.mix(output, frames, bypass);
        }
        if !bypass {
            if let Some(c) = self.chain.as_mut() {
                c.process(output, frames);
            }
        }
    }

    /// The delay the main mix gets now, in frames at the session's rate: (renderer,
    /// processing chain). The direct comparison folds to stereo with neither, so both
    /// are zero then. Allocation-free.
    #[inline]
    fn latency(&self, bypass: bool) -> (f64, usize) {
        if bypass {
            return (0.0, 0);
        }
        (
            self.renderer.latency_frames(),
            self.chain.as_ref().map(|c| c.latency_frames()).unwrap_or(0),
        )
    }

    /// Publishes `latency` to the session's counters for the status reader.
    #[inline]
    fn publish_latency(&self, bypass: bool, counters: &AudioCounters) {
        let (render, processing) = self.latency(bypass);
        counters.set_dsp_latency(render, processing);
    }
}

/// Renders (or, for the direct comparison, folds to stereo) one block, timing it.
#[inline]
fn render_block(
    session: &Session,
    dsp: &mut SessionDsp,
    fold: &StereoFold,
    bypass: bool,
    input: &[f32],
    frames: usize,
    output: &mut [f32],
) {
    let t = Instant::now();
    dsp.process(fold, bypass, input, frames, output);
    let c = &session.counters;
    dsp.publish_latency(bypass, c);
    c.dsp_ns
        .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    c.dsp_frames.fetch_add(frames as u64, Ordering::Relaxed);
}

/// The order in which the test noise visits the speakers: clockwise from front left,
/// skipping the subwoofer channel.
fn walk_order(layout: &SpeakerLayout) -> Vec<usize> {
    let mut order: Vec<usize> = (0..layout.count()).filter(|&i| !layout.is_lfe[i]).collect();
    order.sort_by(|&a, &b| {
        let ka = (layout.azimuth[a] + 30.0 + 360.0) % 360.0;
        let kb = (layout.azimuth[b] + 30.0 + 360.0) % 360.0;
        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
    });
    if order.is_empty() {
        order.push(0);
    }
    order
}

impl EngineHost {
    pub fn new(events: Arc<dyn Fn(EngineEvent) + Send + Sync>) -> Self {
        EngineHost {
            pose: Arc::new(HeadPose::default()),
            render: Arc::new(RenderSettings::default()),
            bypass: Arc::new(AtomicBool::new(false)),
            shared: Arc::new(Shared {
                running: AtomicBool::new(false),
                quit: AtomicBool::new(false),
                in_peak: AtomicU32::new(0),
                out_peak: AtomicU32::new(0),
                session_id: AtomicU64::new(0),
                session: Mutex::new(None),
                loop_fault: Mutex::new(None),
                rate: Mutex::new((Instant::now(), 0, 0.0)),
            }),
            thread: Mutex::new(None),
            events,
            fx: Mutex::new(None),
            app_sources: Arc::new(crate::mixer::sources::AppSources::default()),
        }
    }

    /// The processing chain every session from now on runs after its renderer.
    pub fn set_fx(&self, fx: FxHandle) {
        *self.fx.lock().unwrap_or_else(|e| e.into_inner()) = Some(fx);
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::SeqCst)
    }

    /// Increases by one for every session started, so a fault from an old session can be
    /// told apart from one in the current session.
    pub fn session(&self) -> u64 {
        self.shared.session_id.load(Ordering::SeqCst)
    }

    pub fn layout(&self) -> Option<SpeakerLayout> {
        self.shared
            .session
            .lock()
            .ok()?
            .as_ref()
            .map(|s| s.layout.clone())
    }

    /// The live session for diagnostics (None when no session is set up).
    pub fn view(&self) -> Option<EngineView> {
        let sess = self.shared.session.lock().ok()?.clone()?;
        Some(EngineView {
            session: self.session(),
            running: self.is_running(),
            counters: sess.counters.clone(),
            ring: sess.ring.clone(),
            info: sess.info.clone(),
        })
    }

    /// Tracker updates per second as last measured by `status` (0 when stopped).
    pub fn tracker_rate(&self) -> f64 {
        if !self.is_running() {
            return 0.0;
        }
        self.shared.rate.lock().map(|r| r.2).unwrap_or(0.0)
    }

    /// Starts a session, waiting for an earlier one to shut down first. If the old session
    /// cannot be stopped, raises a fault instead of ignoring the call.
    pub fn start(&self, options: EngineOptions) {
        let mut guard = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = guard.take() {
            self.shared.quit.store(true, Ordering::SeqCst);
            if !join_with_timeout(t, STOP_TIMEOUT) {
                let session = self.session();
                (self.events)(EngineEvent::Faulted {
                    session,
                    fault: Fault::of(FaultReason::StopTimeout, Side::Engine),
                });
                return;
            }
        }
        self.shared.quit.store(false, Ordering::SeqCst);
        self.shared.session_id.fetch_add(1, Ordering::SeqCst);
        let shared = self.shared.clone();
        let pose = self.pose.clone();
        let render = self.render.clone();
        let fx = self.fx.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let bypass = self.bypass.clone();
        let events = self.events.clone();
        let apps = self.app_sources.clone();
        let t = std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || run(options, shared, pose, render, bypass, events, fx, apps))
            .ok();
        *guard = t;
    }

    /// Stops the session and waits until it has fully shut down (devices released,
    /// tracker closed), so a start right after it begins from a clean state.
    pub fn stop(&self) {
        let t = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.shared.quit.store(true, Ordering::SeqCst);
        if let Some(t) = t {
            join_with_timeout(t, STOP_TIMEOUT);
        }
    }

    pub fn status(&self) -> EngineStatus {
        let running = self.is_running();
        let (yaw, pitch, roll) = self.pose.snapshot();
        let mut s = EngineStatus {
            running,
            yaw,
            pitch,
            roll,
            ..Default::default()
        };
        {
            let mut r = self.shared.rate.lock().unwrap_or_else(|e| e.into_inner());
            let elapsed = r.0.elapsed().as_secs_f64();
            if elapsed >= 0.5 {
                let count = self.pose.sample_count();
                r.2 = (count.wrapping_sub(r.1)) as f64 / elapsed;
                r.1 = count;
                r.0 = Instant::now();
            }
            s.tracker_rate = if running { r.2 } else { 0.0 };
        }
        let ip = f32::from_bits(self.shared.in_peak.swap(0, Ordering::Relaxed));
        let op = f32::from_bits(self.shared.out_peak.swap(0, Ordering::Relaxed));
        s.input_db = crate::diag::db(ip);
        s.output_db = crate::diag::db(op);
        let session = self.shared.session.lock().ok().and_then(|g| g.clone());
        if let Some(sess) = session {
            if running {
                s.channel_peaks = Some(
                    sess.chan_peaks
                        .iter()
                        .map(|p| f32::from_bits(p.swap(0, Ordering::Relaxed)))
                        .collect(),
                );
            }
            let rate = sess.source_rate.max(1) as f64;
            s.buffer_ms = 1000.0 * sess.ring.count() as f64 / rate;
            s.underruns = sess.ring.underruns();
            s.target_ms = 1000.0 * sess.ring.target_frames() as f64 / rate;
            let packet = sess.counters.last_packet_frames.load(Ordering::Relaxed);
            let packet_ms = if packet > 0 {
                1000.0 * packet as f64 / rate
            } else {
                sess.packet_ms
            };
            let pad = sess.counters.last_padding_frames.load(Ordering::Relaxed);
            let output_ms = if pad > 0 {
                1000.0 * pad as f64 / sess.output_rate.max(1) as f64
            } else {
                sess.output_ms
            };
            let (render, processing) = sess.counters.dsp_latency();
            s.latency = LatencyBreakdown::from_parts(
                packet_ms,
                s.buffer_ms,
                output_ms,
                processing,
                render,
                sess.source_rate,
            );
            s.latency_ms = s.latency.total_ms;
        }
        s
    }
}

fn join_with_timeout(t: JoinHandle<()>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while !t.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = t.join();
    true
}

/// The renderer for a session and a short description of it.
fn make_renderer(
    sample_rate: u32,
    layout: &SpeakerLayout,
    pose: Arc<HeadPose>,
    render: Arc<RenderSettings>,
    simple: bool,
    profile: &str,
    say: &dyn Fn(String),
) -> (Box<dyn Renderer>, String) {
    let head: Arc<dyn HeadProvider> = pose;
    if !simple {
        match HrtfBinaural::with_profile(
            profile,
            sample_rate,
            layout.clone(),
            head.clone(),
            render.clone(),
        ) {
            Ok(r) => {
                let what = format!(
                    "measured ear responses ({})",
                    crate::dsp::hrtf_set::profile_name(profile)
                );
                say(format!("Sound  : {}", what));
                return (Box::new(r), what);
            }
            Err(e) if profile != crate::dsp::hrtf_set::BUILT_IN => {
                say(format!(
                    "Sound  : ear profile unavailable ({}); using the built-in one",
                    e
                ));
                if let Ok(r) =
                    HrtfBinaural::new(sample_rate, layout.clone(), head.clone(), render.clone())
                {
                    return (
                        Box::new(r),
                        format!(
                            "measured ear responses ({})",
                            crate::dsp::hrtf_set::profile_name(crate::dsp::hrtf_set::BUILT_IN)
                        ),
                    );
                }
            }
            Err(e) => say(format!(
                "Sound  : measured ear responses unavailable ({}); using the head model",
                e
            )),
        }
    } else {
        say("Sound  : simple head model".into());
    }
    (
        Box::new(SimpleBinaural::with_settings(
            sample_rate,
            layout.clone(),
            head,
            render,
        )),
        "simple head model".into(),
    )
}

/// Builds the queue for a session from the resolved plan.
fn make_ring(source_rate: u32, output_rate: u32, plan: &LatencyPlan) -> Arc<StereoRing> {
    let sr = source_rate as f64;
    let ring = Arc::new(StereoRing::with_ratio(
        source_rate as usize,
        (sr * plan.ring_ms / 1000.0) as usize,
        sr / output_rate.max(1) as f64,
    ));
    ring.set_max_target_frames((sr * plan.ring_max_ms / 1000.0) as usize);
    ring.set_adaptive(plan.adaptive);
    ring
}

fn describe_plan(mode: LatencyMode, plan: &LatencyPlan) -> String {
    format!(
        "{} (queue {:.0} ms, up to {:.0} ms, output {:.0} ms, {})",
        mode.name(),
        plan.ring_ms,
        plan.ring_max_ms,
        plan.output_ms,
        if plan.adaptive { "adaptive" } else { "fixed" }
    )
}

/// Stands in for the capture device: bursts of soft noise, from one direction or visiting
/// each speaker of the layout in turn, or the calibration bursts on the first channel.
fn demo_loop(shared: Arc<Shared>, session: Arc<Session>, mut dsp: SessionDsp, signal: DemoSignal) {
    const BLOCK: usize = 4096;
    let sr = session.source_rate as i64;
    let layout = &session.layout;
    let ch = layout.count();
    let order = walk_order(layout);
    const BURSTS_PER_SPEAKER: i64 = 3;
    let mut rng = Rng::new(1);
    let mut in_buf = vec![0f32; BLOCK * ch];
    let mut out_buf = vec![0f32; BLOCK * 2];
    let fold = StereoFold::new(layout);
    let mut lp = 0.0f64;
    let (period, on, fade) = (sr * 30 / 100, sr * 18 / 100, (sr / 200).max(1));
    let mut calib = match signal {
        DemoSignal::Calibration(s) => Some(crate::calibration::signals::BurstGenerator::new(
            s,
            session.source_rate,
        )),
        _ => None,
    };
    let mut music = (signal == DemoSignal::Music && ch == 2)
        .then(|| crate::dsp::music::DemoMusic::new(session.source_rate));
    let start = Instant::now();
    let mut produced: i64 = 0;
    let c = &session.counters;
    while !shared.quit.load(Ordering::Relaxed) {
        let mut due = (start.elapsed().as_secs_f64() * sr as f64) as i64 - produced;
        while due > 0 {
            let t0 = Instant::now();
            let n = due.min(BLOCK as i64) as usize;
            in_buf[..n * ch].fill(0.0);
            for i in 0..n {
                if let Some(m) = music.as_mut() {
                    (in_buf[i * 2], in_buf[i * 2 + 1]) = m.next();
                    continue;
                }
                if let Some(g) = calib.as_mut() {
                    in_buf[i * ch] = g.next();
                    continue;
                }
                let t = produced + i as i64;
                let ph = t % period;
                let env = if ph >= on {
                    0.0
                } else {
                    (ph.min(on - ph) as f64 / fade as f64).min(1.0)
                };
                lp += 0.25 * (rng.signed() - lp); // soften the top end
                let speaker = order[((t / period / BURSTS_PER_SPEAKER) as usize) % order.len()];
                if speaker < ch {
                    in_buf[i * ch + speaker] = (lp * env * 0.3) as f32;
                }
            }
            render_block(&session, &mut dsp, &fold, false, &in_buf, n, &mut out_buf);
            note_levels(&shared, &session, &in_buf, n, ch, &out_buf);
            session.ring.write(&out_buf, n);
            c.capture_frames.fetch_add(n as u64, Ordering::Relaxed);
            c.process.record(t0.elapsed());
            produced += n as i64;
            due -= n as i64;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(desktop)]
#[allow(clippy::too_many_arguments)]
fn run(
    opt: EngineOptions,
    shared: Arc<Shared>,
    pose: Arc<HeadPose>,
    render: Arc<RenderSettings>,
    bypass: Arc<AtomicBool>,
    events: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    fx: Option<FxHandle>,
    apps: Arc<crate::mixer::sources::AppSources>,
) {
    use crate::diag::StreamInfo;
    use crate::pcm;
    use crate::remap::OutputMap;
    use crate::tracker::Tracker;
    use crate::wasapi::{self, Mta, ProAudio, WaveFormat};
    use crate::win::OwnedHandle;
    use windows::core::PCWSTR;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    let session_id = shared.session_id.load(Ordering::SeqCst);
    let say = |m: String| events(EngineEvent::Log(m));
    wasapi::com_init();
    wasapi::timer_resolution(true);

    let mut tracker: Option<Tracker> = None;
    let mut threads: Vec<JoinHandle<()>> = Vec::new();
    let mut out_client_keep: Option<Mta<windows::Win32::Media::Audio::IAudioClient>> = None;
    let mut src_client_keep: Option<Mta<windows::Win32::Media::Audio::IAudioClient>> = None;
    let mut _capture_event: Option<Arc<OwnedHandle>> = None;

    let result: Result<(), Fault> = (|| {
        let endpoints = wasapi::render_endpoints().map_err(|e| e.fault(Side::Engine))?;
        let find = |id: &Option<String>| -> Option<usize> {
            id.as_ref()
                .and_then(|id| endpoints.iter().position(|e| &e.id == id))
        };
        let out_index = find(&opt.output_id)
            .ok_or_else(|| Fault::of(FaultReason::OutputMissing, Side::Output))?;
        let src_index = if opt.demo {
            None
        } else {
            let i = find(&opt.source_id)
                .ok_or_else(|| Fault::of(FaultReason::SourceMissing, Side::Source))?;
            if endpoints[i].id == endpoints[out_index].id {
                return Err(Fault::of(FaultReason::SameDevice, Side::Source));
            }
            Some(i)
        };

        // ---- output ----
        let out_ep = &endpoints[out_index];
        let out_client = wasapi::activate(out_ep).map_err(|e| e.fault(Side::Output))?;
        let out_fmt = wasapi::init_shared(&out_client, false, 1_000_000, None)
            .map_err(|e| e.fault(Side::Output))?;
        let out_sample = out_fmt
            .sample_format()
            .ok_or_else(|| Fault::of(FaultReason::UnsupportedFormat, Side::Output))?;
        let render_client =
            wasapi::render_client(&out_client).map_err(|e| e.fault(Side::Output))?;
        let out_map = OutputMap::new(out_fmt.channels, out_fmt.channel_mask);
        say(format!(
            "Output : {}  [{}]  ({})",
            out_ep.name,
            out_fmt,
            out_map.describe()
        ));

        // ---- source ----
        let (src_fmt, layout, capture) = if opt.demo {
            let mut f = WaveFormat {
                sample_rate: out_fmt.sample_rate,
                bits: 32,
                valid_bits: 32,
                is_float: true,
                ..Default::default()
            };
            let layout = if opt.demo_mask != 0 {
                let bits = opt.demo_mask.count_ones() as usize;
                f.channels = bits;
                f.channel_mask = opt.demo_mask;
                say("Source : built-in test noise visiting each speaker".into());
                SpeakerLayout::from_mask(bits, opt.demo_mask)
            } else {
                f.channels = 1;
                say(format!(
                    "Source : built-in test noise at azimuth {:.0} deg, elevation {:.0} deg",
                    opt.demo_azimuth, opt.demo_elevation
                ));
                demo_source(&opt)
            };
            f.block_align = (f.channels * 4) as u16;
            (f, layout, None)
        } else {
            let src_ep = &endpoints[src_index.unwrap_or(0)];
            // Ask Windows to wake us the moment captured audio is ready. Some drivers refuse
            // events on loopback; then poll every millisecond instead.
            let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
                .ok()
                .map(|h| Arc::new(OwnedHandle(h)));
            let mut client = wasapi::activate(src_ep).map_err(|e| e.fault(Side::Source))?;
            let fmt = match event
                .as_ref()
                .map(|e| wasapi::init_shared(&client, true, 1_000_000, Some(e.0)))
            {
                Some(Ok(f)) => {
                    _capture_event = event.clone();
                    f
                }
                Some(Err(e)) if e.reason == Some(FaultReason::UnsupportedFormat) => {
                    return Err(e.fault(Side::Source))
                }
                _ => {
                    _capture_event = None;
                    client = wasapi::activate(src_ep).map_err(|e| e.fault(Side::Source))?;
                    wasapi::init_shared(&client, true, 1_000_000, None)
                        .map_err(|e| e.fault(Side::Source))?
                }
            };
            say(format!(
                "Capture: {}",
                if _capture_event.is_some() {
                    "woken by audio events"
                } else {
                    "polling every millisecond"
                }
            ));
            let cap = wasapi::capture_client(&client).map_err(|e| e.fault(Side::Source))?;
            // The most one packet can hold: the capture buffers are sized for it now, so
            // the processing thread never allocates.
            let max_frames = wasapi::buffer_frames(&client)
                .map_err(|e| e.fault(Side::Source))?
                .max(1);
            say(format!("Source : {}  [{}]", src_ep.name, fmt));
            let layout = SpeakerLayout::from_mask(fmt.channels, fmt.channel_mask);
            (fmt, layout, Some((client, cap, max_frames)))
        };
        let src_sample = src_fmt
            .sample_format()
            .ok_or_else(|| Fault::of(FaultReason::UnsupportedFormat, Side::Source))?;
        say(format!("Layout : {}", layout.describe()));
        if src_fmt.sample_rate != out_fmt.sample_rate {
            say(format!(
                "Rate   : {} Hz to {} Hz, resampled in the queue",
                src_fmt.sample_rate, out_fmt.sample_rate
            ));
        }

        // ---- head tracking ----
        pose.reset();
        if opt.use_tracker {
            let ev = events.clone();
            tracker = Some(Tracker::start(
                pose.clone(),
                Box::new(move |m| ev(EngineEvent::Log(m))),
            ));
        }

        let (dsp, renderer) = make_renderer(
            src_fmt.sample_rate,
            &layout,
            pose.clone(),
            render.clone(),
            opt.simple_model,
            &opt.ear_profile,
            &say,
        );
        let bank = app_bank(&opt, &apps, src_fmt.sample_rate, &pose, &say);
        let dsp = SessionDsp::new(dsp, bank, fx.as_ref(), src_fmt.sample_rate);
        let plan = LatencyPlan::resolve(opt.latency, &opt.buffering);
        let sr = src_fmt.sample_rate;
        let ring = make_ring(sr, out_fmt.sample_rate, &plan);
        say(format!("Delay  : {}", describe_plan(opt.latency, &plan)));
        let info = SessionInfo {
            source: src_index.map(|i| StreamInfo {
                id: endpoints[i].id.clone(),
                name: endpoints[i].name.clone(),
                format: src_fmt,
            }),
            output: Some(StreamInfo {
                id: out_ep.id.clone(),
                name: out_ep.name.clone(),
                format: out_fmt,
            }),
            source_rate: sr,
            output_rate: out_fmt.sample_rate,
            source_channels: src_fmt.channels,
            mode: opt.latency,
            plan,
            demo: opt.demo,
            capture_mode: if opt.demo {
                "test sound"
            } else if _capture_event.is_some() {
                "events"
            } else {
                "polling"
            },
            layout: layout.describe(),
            output_map: out_map.describe(),
            renderer,
        };
        let session = Arc::new(Session {
            ring: ring.clone(),
            chan_peaks: (0..layout.count()).map(|_| AtomicU32::new(0)).collect(),
            source_rate: sr,
            output_rate: out_fmt.sample_rate,
            output_ms: plan.output_ms,
            packet_ms: if opt.demo { 2.0 } else { 10.0 }, // Windows hands over captured audio every ~10 ms
            layout: layout.clone(),
            counters: Arc::new(AudioCounters::new()),
            info,
        });
        dsp.publish_latency(bypass.load(Ordering::Relaxed), &session.counters);
        *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());

        // ---- threads ----
        match capture {
            None => {
                let (sh, se, signal) = (shared.clone(), session.clone(), opt.demo_signal);
                threads.push(
                    std::thread::Builder::new()
                        .name("dsp".into())
                        .spawn(move || demo_loop(sh, se, dsp, signal))
                        .map_err(|e| Fault::new(FaultReason::Other, Side::Engine, e.to_string()))?,
                );
            }
            Some((client, cap, max_frames)) => {
                let (sh, se, by) = (shared.clone(), session.clone(), bypass.clone());
                let c = Mta((client.clone(), cap));
                let event = _capture_event.clone();
                let ch = src_fmt.channels;
                let block = src_fmt.block_align as usize;
                let fold = StereoFold::new(&layout);
                src_client_keep = Some(Mta(client));
                threads.push(
                    std::thread::Builder::new()
                        .name("dsp".into())
                        .spawn(move || {
                            wasapi::com_init();
                            let _mmcss = ProAudio::enter();
                            let c = c;
                            let (client, cap) = &c.0;
                            let mut dsp = dsp;
                            let mut in_buf = vec![0f32; max_frames * ch];
                            let mut out_buf = vec![0f32; max_frames * 2];
                            let counters = se.counters.clone();
                            let ok = (|| -> windows::core::Result<()> {
                                unsafe {
                                    client.Start()?;
                                    while !sh.quit.load(Ordering::Relaxed) {
                                        let mut packet = cap.GetNextPacketSize()?;
                                        while packet > 0 {
                                            let mut data: *mut u8 = std::ptr::null_mut();
                                            let mut frames = 0u32;
                                            let mut flags = 0u32;
                                            cap.GetBuffer(
                                                &mut data,
                                                &mut frames,
                                                &mut flags,
                                                None,
                                                None,
                                            )?;
                                            let t0 = Instant::now();
                                            let total = frames as usize;
                                            // A packet never exceeds the stream's buffer; if a driver
                                            // ever hands over more, the excess is counted, not
                                            // allocated for.
                                            let n = total.min(max_frames);
                                            if total > n {
                                                counters.capture_truncated.fetch_add(
                                                    (total - n) as u64,
                                                    Ordering::Relaxed,
                                                );
                                            }
                                            if flags & wasapi::BUFFERFLAGS_DATA_DISCONTINUITY != 0 {
                                                counters
                                                    .discontinuities
                                                    .fetch_add(1, Ordering::Relaxed);
                                            }
                                            if flags & wasapi::BUFFERFLAGS_SILENT != 0
                                                || data.is_null()
                                            {
                                                counters
                                                    .silent_packets
                                                    .fetch_add(1, Ordering::Relaxed);
                                                in_buf[..n * ch].fill(0.0);
                                            } else {
                                                let bytes = std::slice::from_raw_parts(
                                                    data as *const u8,
                                                    n * block,
                                                );
                                                pcm::decode(
                                                    src_sample,
                                                    bytes,
                                                    &mut in_buf[..n * ch],
                                                );
                                            }
                                            cap.ReleaseBuffer(frames)?;
                                            counters
                                                .capture_packets
                                                .fetch_add(1, Ordering::Relaxed);
                                            counters
                                                .capture_frames
                                                .fetch_add(total as u64, Ordering::Relaxed);
                                            counters
                                                .last_packet_frames
                                                .store(total as u32, Ordering::Relaxed);
                                            let bypass_now = by.load(Ordering::Relaxed);
                                            // Main mix, apps captured on their own (none unless the
                                            // user asked) and the processing chain on their sum.
                                            render_block(
                                                &se,
                                                &mut dsp,
                                                &fold,
                                                bypass_now,
                                                &in_buf,
                                                n,
                                                &mut out_buf,
                                            );
                                            note_levels(&sh, &se, &in_buf, n, ch, &out_buf);
                                            se.ring.write(&out_buf, n);
                                            counters.process.record(t0.elapsed());
                                            packet = cap.GetNextPacketSize()?;
                                        }
                                        // Woken by Windows when the next packet is ready; the timeout
                                        // keeps the loop alive (and responsive to stop) if a driver
                                        // never signals.
                                        match &event {
                                            Some(e) => {
                                                WaitForSingleObject(e.0, 5);
                                            }
                                            None => std::thread::sleep(Duration::from_millis(1)),
                                        }
                                    }
                                }
                                Ok(())
                            })();
                            if let Err(e) = ok {
                                if !sh.quit.load(Ordering::Relaxed) {
                                    *sh.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = Some(
                                        Fault::from_hresult(e.code().0, Side::Source, &e.message()),
                                    );
                                    sh.quit.store(true, Ordering::SeqCst);
                                }
                            }
                        })
                        .map_err(|e| Fault::new(FaultReason::Other, Side::Engine, e.to_string()))?,
                );
            }
        }

        {
            let (sh, se) = (shared.clone(), session.clone());
            let c = Mta((out_client.clone(), render_client));
            let out_fmt2 = out_fmt;
            out_client_keep = Some(Mta(out_client));
            threads.push(
                std::thread::Builder::new()
                    .name("render".into())
                    .spawn(move || {
                        wasapi::com_init();
                        let _mmcss = ProAudio::enter();
                        let c = c;
                        let (client, render) = &c.0;
                        let counters = se.counters.clone();
                        let ok = (|| -> windows::core::Result<()> {
                            unsafe {
                                let buffer_frames = client.GetBufferSize()? as usize;
                                let ch = out_fmt2.channels;
                                let block = out_fmt2.block_align as usize;
                                // Keep only this much queued in Windows' buffer for the headphones:
                                // the smaller it is, the sooner each sound reaches them.
                                let target_pad = ((out_fmt2.sample_rate as f64 * se.output_ms
                                    / 1000.0)
                                    as usize)
                                    .max(1);
                                let base_ratio =
                                    se.source_rate as f64 / out_fmt2.sample_rate as f64;
                                let mut tmp = vec![0f32; buffer_frames * ch];
                                client.Start()?;
                                let mut last_wake: Option<Instant> = None;
                                while !sh.quit.load(Ordering::Relaxed) {
                                    let t0 = Instant::now();
                                    if let Some(w) = last_wake {
                                        counters.render_wake.record(t0.duration_since(w));
                                    }
                                    last_wake = Some(t0);
                                    let pad = client.GetCurrentPadding()? as usize;
                                    let want = buffer_frames
                                        .saturating_sub(pad)
                                        .min(target_pad.saturating_sub(pad));
                                    if want > 0 {
                                        let data = render.GetBuffer(want as u32)?;
                                        let out = &mut tmp[..want * ch];
                                        se.ring.read_with(
                                            want,
                                            base_ratio,
                                            se.source_rate,
                                            |f, l, r| {
                                                out_map.write(&mut out[f * ch..(f + 1) * ch], l, r)
                                            },
                                        );
                                        let bytes =
                                            std::slice::from_raw_parts_mut(data, want * block);
                                        let (_, clipped) = pcm::encode(out_sample, out, bytes);
                                        render.ReleaseBuffer(want as u32, 0)?;
                                        counters.add_clips(clipped);
                                        counters
                                            .output_frames
                                            .fetch_add(want as u64, Ordering::Relaxed);
                                        counters.occupancy.record(se.ring.count() as u32);
                                        counters.render_work.record(t0.elapsed());
                                    }
                                    // The newest frame waits behind everything queued before it.
                                    counters
                                        .last_padding_frames
                                        .store((pad + want) as u32, Ordering::Relaxed);
                                    std::thread::sleep(Duration::from_millis(1));
                                }
                            }
                            Ok(())
                        })();
                        if let Err(e) = ok {
                            if !sh.quit.load(Ordering::Relaxed) {
                                *sh.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = Some(
                                    Fault::from_hresult(e.code().0, Side::Output, &e.message()),
                                );
                                sh.quit.store(true, Ordering::SeqCst);
                            }
                        }
                    })
                    .map_err(|e| Fault::new(FaultReason::Other, Side::Engine, e.to_string()))?,
            );
        }

        shared.running.store(true, Ordering::SeqCst);
        events(EngineEvent::StateChanged);
        while !shared.quit.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    })();

    let mut fault = result.err();
    shared.quit.store(true, Ordering::SeqCst);
    for t in threads {
        join_with_timeout(t, Duration::from_secs(1));
    }
    unsafe {
        if let Some(c) = &src_client_keep {
            let _ = c.0.Stop();
        }
        if let Some(c) = &out_client_keep {
            let _ = c.0.Stop();
        }
    }
    if let Some(t) = tracker.take() {
        t.stop();
    }
    wasapi::timer_resolution(false);
    if fault.is_none() {
        fault = shared
            .loop_fault
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *shared.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = None;
    shared.running.store(false, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
    if let Some(fault) = fault {
        events(EngineEvent::Faulted {
            session: session_id,
            fault,
        });
    }
}

/// The renderers for apps captured on their own, for a live session in which the user has
/// set some app to be spatialised separately; None otherwise (the session then runs
/// exactly as without the mixer).
#[cfg_attr(not(desktop), allow(dead_code))]
fn app_bank(
    opt: &EngineOptions,
    apps: &Arc<crate::mixer::sources::AppSources>,
    sample_rate: u32,
    pose: &Arc<HeadPose>,
    say: &dyn Fn(String),
) -> Option<SourceBank> {
    use crate::mixer::sources::FollowHead;
    if opt.demo || !apps.wanted() {
        return None;
    }
    match SourceBank::build(
        apps.clone(),
        sample_rate,
        &opt.ear_profile,
        Arc::new(FollowHead(pose.clone())),
    ) {
        Ok(b) => {
            say(format!(
                "Apps   : up to {} apps can play at positions of their own",
                crate::mixer::sources::MAX_SOURCES
            ));
            Some(b)
        }
        Err(e) => {
            say(format!("Apps   : separate app sources unavailable ({})", e));
            None
        }
    }
}

/// On a phone the app's audio thread runs the session block by block (phone.rs). Without
/// either only the test sound can run, into nowhere; it keeps the rest of the engine testable
/// on other systems.
#[cfg(not(desktop))]
#[allow(clippy::too_many_arguments)]
fn run(
    opt: EngineOptions,
    shared: Arc<Shared>,
    pose: Arc<HeadPose>,
    render: Arc<RenderSettings>,
    bypass: Arc<AtomicBool>,
    events: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    fx: Option<FxHandle>,
    _apps: Arc<crate::mixer::sources::AppSources>,
) {
    let session_id = shared.session_id.load(Ordering::SeqCst);
    let phone = crate::phone::connected();
    if !opt.demo && !phone {
        shared.running.store(false, Ordering::SeqCst);
        events(EngineEvent::Faulted {
            session: session_id,
            fault: Fault::of(FaultReason::PlatformUnsupported, Side::Engine),
        });
        return;
    }
    let layout = if !opt.demo {
        SpeakerLayout::from_mask(2, 3)
    } else if opt.demo_mask != 0 {
        SpeakerLayout::from_mask(opt.demo_mask.count_ones() as usize, opt.demo_mask)
    } else {
        demo_source(&opt)
    };
    let say = |m: String| events(EngineEvent::Log(m));
    let tracker = (phone && opt.use_tracker).then(|| {
        pose.reset();
        let ev = events.clone();
        crate::tracker::Tracker::start(pose.clone(), Box::new(move |m| ev(EngineEvent::Log(m))))
    });
    let stream = |id: &Option<String>| {
        let id = id.clone().filter(|_| phone)?;
        Some(crate::diag::StreamInfo {
            name: crate::wasapi::device_name(&id)?,
            id,
            format: crate::wasapi::WaveFormat {
                channels: 2,
                sample_rate: 48000,
                bits: 32,
                valid_bits: 32,
                block_align: 8,
                channel_mask: 3,
                is_float: true,
            },
        })
    };
    let (dsp, renderer) = make_renderer(
        48000,
        &layout,
        pose,
        render,
        opt.simple_model,
        &opt.ear_profile,
        &say,
    );
    let dsp = SessionDsp::new(dsp, None, fx.as_ref(), 48000);
    let plan = LatencyPlan::resolve(opt.latency, &opt.buffering);
    let ring = make_ring(48000, 48000, &plan);
    let info = SessionInfo {
        source: stream(&opt.source_id).filter(|_| !opt.demo),
        output: stream(&opt.output_id),
        source_rate: 48000,
        output_rate: 48000,
        source_channels: layout.count(),
        mode: opt.latency,
        plan,
        demo: opt.demo,
        capture_mode: if opt.demo { "test sound" } else { "phone" },
        layout: layout.describe(),
        output_map: if phone {
            "left, right".into()
        } else {
            "none (no output device without Windows)".into()
        },
        renderer,
    };
    let session = Arc::new(Session {
        ring,
        chan_peaks: (0..layout.count()).map(|_| AtomicU32::new(0)).collect(),
        source_rate: 48000,
        output_rate: 48000,
        output_ms: plan.output_ms,
        packet_ms: 2.0,
        layout,
        counters: Arc::new(AudioCounters::new()),
        info,
    });
    dsp.publish_latency(bypass.load(Ordering::Relaxed), &session.counters);
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());
    shared.running.store(true, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
    let (sh, se) = (shared.clone(), session.clone());
    let signal = opt.demo_signal;
    let mut test_sound = None;
    if opt.demo {
        test_sound = Some(std::thread::spawn(move || demo_loop(sh, se, dsp, signal)));
        if phone {
            let se = session.clone();
            crate::phone::set_audio(Some(Box::new(move |_, out| {
                se.ring.read(out, out.len() / 2, 2, 1.0, 48000);
                se.counters
                    .output_frames
                    .fetch_add(out.len() as u64 / 2, Ordering::Relaxed);
            })));
        }
    } else {
        let mut dsp = dsp;
        let fold = StereoFold::new(&se.layout);
        crate::phone::set_audio(Some(Box::new(move |input, out| {
            let t0 = Instant::now();
            let n = (input.len() / 2).min(out.len() / 2);
            render_block(
                &se,
                &mut dsp,
                &fold,
                bypass.load(Ordering::Relaxed),
                input,
                n,
                out,
            );
            note_levels(&sh, &se, input, n, 2, out);
            let c = &se.counters;
            c.last_packet_frames.store(n as u32, Ordering::Relaxed);
            c.capture_packets.fetch_add(1, Ordering::Relaxed);
            c.capture_frames.fetch_add(n as u64, Ordering::Relaxed);
            c.output_frames.fetch_add(n as u64, Ordering::Relaxed);
            c.process.record(t0.elapsed());
        })));
    }
    // Drain the queue as an output device would.
    let mut tmp = vec![0f32; 480 * 2];
    while !shared.quit.load(Ordering::Relaxed) {
        if phone {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        session.ring.read(&mut tmp, 48, 2, 1.0, 48000);
        session
            .counters
            .output_frames
            .fetch_add(48, Ordering::Relaxed);
        session
            .counters
            .occupancy
            .record(session.ring.count() as u32);
        std::thread::sleep(Duration::from_millis(1));
    }
    crate::phone::set_audio(None);
    if let Some(t) = test_sound {
        let _ = t.join();
    }
    if let Some(t) = tracker {
        t.stop();
    }
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
    shared.running.store(false, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(desktop))]
    use std::sync::mpsc;

    #[test]
    fn walk_order_skips_lfe_and_goes_clockwise() {
        let l = SpeakerLayout::from_mask(8, 0x63F);
        let names: Vec<&str> = walk_order(&l)
            .iter()
            .map(|&i| l.names[i].as_str())
            .collect();
        assert_eq!(names, ["FL", "FC", "FR", "SR", "BR", "BL", "SL"]);
    }

    #[test]
    fn plan_reaches_the_ring() {
        let cfg = BufferConfig {
            queue_ms: 20.0,
            max_queue_ms: 40.0,
            output_ms: 0.0,
            adaptive: false,
        };
        let plan = LatencyPlan::resolve(LatencyMode::Lowest, &cfg);
        let ring = make_ring(44100, 48000, &plan);
        assert_eq!(ring.target_frames(), 882);
        assert_eq!(ring.max_target_frames(), 1764);
        assert!(describe_plan(LatencyMode::Lowest, &plan).contains("fixed"));
    }

    /// The test sound runs end to end on any system: a session starts, its counters move,
    /// diagnostics see it, and it stops cleanly.
    #[cfg(not(desktop))]
    #[test]
    fn test_sound_session_reports_diagnostics() {
        let (tx, rx) = mpsc::channel::<String>();
        let tx = Mutex::new(tx);
        let host = EngineHost::new(Arc::new(move |e| {
            let msg = match e {
                EngineEvent::StateChanged => "state".to_string(),
                EngineEvent::Faulted { fault, .. } => format!("fault {}", fault.reason.code()),
                EngineEvent::Log(_) => return,
            };
            let _ = tx.lock().unwrap().send(msg);
        }));
        host.start(EngineOptions {
            demo: true,
            simple_model: true,
            use_tracker: false,
            demo_mask: 0x3F,
            ..Default::default()
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !host.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(host.is_running());
        std::thread::sleep(Duration::from_millis(400));
        let view = host.view().expect("a live session");
        assert!(view.counters.capture_frames.load(Ordering::Relaxed) > 4800);
        assert!(view.counters.output_frames.load(Ordering::Relaxed) > 0);
        assert!(view.counters.dsp_frames.load(Ordering::Relaxed) > 0);
        assert!(view.counters.process.summary().count > 0);
        assert_eq!(view.info.source_channels, 6);
        let mut monitor = crate::diag::Monitor::default();
        monitor.roll(&view);
        let snap = monitor.snapshot(
            crate::diag::EngineState::Running,
            Some(&view),
            serde_json::json!({}),
            serde_json::json!({}),
        );
        assert_eq!(snap["session"]["demo"], true);
        assert!(
            snap["session"]["timing"]["dspCpuPercent"]["sinceStart"]
                .as_f64()
                .unwrap()
                > 0.0
        );
        let status = host.status();
        assert!(status.running && status.target_ms > 0.0);
        // the simple head model at 48 kHz: a front source reaches the ears 0.255 ms late
        let l = status.latency;
        assert!(
            (l.render_ms - 1000.0 * 0.0875 / 343.0).abs() < 1e-3,
            "render {}",
            l.render_ms
        );
        assert_eq!(l.processing_ms, 0.0, "no processing chain set");
        assert!(
            (l.total_ms
                - (l.capture_ms + l.queue_ms + l.output_buffer_ms + l.processing_ms + l.render_ms))
                .abs()
                < 1e-9
        );
        assert_eq!(status.latency_ms, l.total_ms);
        let lat = &snap["session"]["latency"];
        assert!((lat["renderMs"]["value"].as_f64().unwrap() - l.render_ms).abs() < 1e-9);
        assert_eq!(lat["engineMs"], lat["totalMs"]);
        host.stop();
        assert!(!host.is_running());
        assert!(host.view().is_none());
        let got: Vec<String> = rx.try_iter().collect();
        assert!(got.iter().all(|m| !m.starts_with("fault")), "{:?}", got);
    }

    // ---- the delay figure ----

    #[test]
    fn latency_breakdown_adds_every_part() {
        let b = LatencyBreakdown::from_parts(10.0, 8.0, 12.0, 104.0, 275.3, 48000);
        assert!((b.processing_ms - 104.0 / 48.0).abs() < 1e-12);
        assert!((b.render_ms - 275.3 / 48.0).abs() < 1e-12);
        assert!((b.total_ms - (30.0 + 104.0 / 48.0 + 275.3 / 48.0)).abs() < 1e-12);
        // the renderer and the chain run at the source's rate, whatever the output's
        let b = LatencyBreakdown::from_parts(10.0, 8.0, 12.0, 96.0, 0.0, 44100);
        assert!((b.processing_ms - 96.0 / 44.1).abs() < 1e-12);
        assert_eq!(b.render_ms, 0.0);
        // nothing on: the old three-part estimate
        let b = LatencyBreakdown::from_parts(10.0, 8.0, 12.0, 0.0, 0.0, 48000);
        assert_eq!((b.processing_ms, b.render_ms, b.total_ms), (0.0, 0.0, 30.0));
        // nonsense counts add nothing
        let b = LatencyBreakdown::from_parts(1.0, 1.0, 1.0, f64::NAN, -5.0, 0);
        assert_eq!(b.total_ms, 3.0);
        let j = LatencyBreakdown::from_parts(1.0, 2.0, 3.0, 48.0, 96.0, 48000).to_json();
        for (k, v) in [
            ("totalMs", 9.0),
            ("captureMs", 1.0),
            ("queueMs", 2.0),
            ("outputBufferMs", 3.0),
            ("processingMs", 1.0),
            ("renderMs", 2.0),
        ] {
            assert!((j[k].as_f64().unwrap() - v).abs() < 1e-12, "{}", k);
        }
    }

    /// What the processing thread publishes after each block follows the settings: the
    /// limiter, the tone match, the direct comparison.
    #[test]
    fn published_delay_follows_the_settings() {
        use crate::dsp::hrtf::HrtfBinaural;
        use crate::dsp::FixedHead;
        let layout = SpeakerLayout::single(0.0);
        let settings = Arc::new(RenderSettings::with_room(0.0)); // tone match on, as by default
        let renderer = HrtfBinaural::new(
            RATE,
            layout.clone(),
            Arc::new(FixedHead::default()),
            settings.clone(),
        )
        .unwrap();
        let render_on = renderer.latency_frames();
        let mut p = ProcessingConfig::default();
        let h = FxHandle::new(&p, &RoomConfig::default());
        let mut dsp = SessionDsp::new(Box::new(renderer), None, Some(&h), RATE);
        let counters = AudioCounters::new();
        let fold = StereoFold::new(&layout);
        let input = vec![0.1f32; 480];
        let mut out = vec![0f32; 960];
        let mut run = |dsp: &mut SessionDsp, bypass: bool| {
            for _ in 0..10 {
                dsp.process(&fold, bypass, &input, 480, &mut out);
                dsp.publish_latency(bypass, &counters);
            }
            counters.dsp_latency()
        };
        let (render, processing) = run(&mut dsp, false);
        assert!(
            (render - render_on).abs() < 1e-3 && processing == 0.0,
            "{} {}",
            render,
            processing
        );
        assert!(render > 256.0, "the tone match's 256 samples are in");
        p.limiter.enabled = true;
        p.limiter.lookahead_ms = 3.0;
        h.update(&p, &RoomConfig::default());
        assert_eq!(run(&mut dsp, false).1, 144.0 + 8.0);
        settings.set_match_direct(false);
        let (render_off, _) = run(&mut dsp, false);
        assert!((render_on - render_off - 256.0).abs() < 1e-3);
        p.limiter.enabled = false;
        h.update(&p, &RoomConfig::default());
        assert_eq!(run(&mut dsp, false).1, 0.0);
        // the direct comparison skips both
        p.limiter.enabled = true;
        h.update(&p, &RoomConfig::default());
        assert_eq!(run(&mut dsp, true), (0.0, 0.0));
        let (r, pr) = run(&mut dsp, false);
        assert!(r > 0.0 && pr == 152.0);
        let b = LatencyBreakdown::from_parts(0.0, 0.0, 0.0, pr, r, RATE);
        assert!((b.processing_ms - 152.0 / 48.0).abs() < 1e-9);
    }

    // ---- separated apps and the processing chain (SessionDsp) ----

    use crate::dsp::fx::biquad::FilterKind;
    use crate::dsp::fx::eq::EqBand;
    use crate::dsp::fx::{ProcessedRenderer, ProcessingConfig};
    use crate::dsp::room::RoomConfig;
    use crate::mixer::sources::{AppSources, SourcePlace};

    const RATE: u32 = 48000;

    /// A main "renderer" that passes stereo through, so the tests see exactly what the
    /// bank and the chain do.
    struct Pass;
    impl Renderer for Pass {
        fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]) {
            output[..frames * 2].copy_from_slice(&input[..frames * 2]);
        }
    }

    fn stereo_noise(frames: usize, amp: f64, seed: u64) -> Vec<f32> {
        let mut rng = Rng::new(seed);
        (0..frames)
            .flat_map(|_| {
                let l = (rng.signed() * amp) as f32;
                let r = (rng.signed() * amp) as f32;
                [l, 0.6 * l + 0.4 * r]
            })
            .collect()
    }

    /// A bank with every slot in `slots` placed and fed by a capture at `capture_rate`.
    fn bank(slots: usize, capture_rate: u32) -> (Arc<AppSources>, SourceBank) {
        let sources = Arc::new(AppSources::default());
        let head: Arc<dyn HeadProvider> = Arc::new(crate::dsp::FixedHead::default());
        let b = SourceBank::build(sources.clone(), RATE, crate::dsp::hrtf_set::BUILT_IN, head)
            .expect("built-in profile loads");
        for (i, slot) in sources.slots.iter().take(slots).enumerate() {
            slot.place(&SourcePlace {
                azimuth: 60.0 - 40.0 * i as f64,
                elevation: 0.0,
                distance: 2.0,
                gain_db: 0.0,
                width: 30.0,
                mute: false,
            });
            slot.attach(capture_rate);
        }
        (sources, b)
    }

    fn feed(sources: &AppSources, slots: usize, block: &[f32]) {
        for slot in sources.slots.iter().take(slots) {
            slot.fifo.push(Some(block), block.len() / 2);
        }
    }

    /// Strong EQ, compressor and a modelled room: easy to tell processed from unprocessed.
    fn strong_fx() -> (ProcessingConfig, RoomConfig) {
        let mut p = ProcessingConfig::default();
        p.eq.enabled = true;
        p.eq.bands = vec![
            EqBand::new(FilterKind::LowShelf, 200.0, 9.0, 0.7),
            EqBand::new(FilterKind::Peaking, 3000.0, -8.0, 1.0),
        ];
        p.compressor.enabled = true;
        let mut r = RoomConfig::default();
        r.apply_preset("Living room").unwrap();
        (p, r)
    }

    const SIZES: [usize; 6] = [480, 441, 1500, 64, 2048, 1];

    /// A separated app goes through the same chain as the main mix: the session's output
    /// equals one chain run on (main + app), bit for bit, and differs from the raw sum.
    #[test]
    fn separated_app_gets_the_main_mix_eq_room_and_dynamics() {
        let (p, r) = strong_fx();
        let h = FxHandle::new(&p, &r);
        let (src_a, bank_a) = bank(1, RATE);
        let (src_b, mut bank_b) = bank(1, RATE);
        let (src_c, mut bank_c) = bank(1, RATE);
        let mut dsp = SessionDsp::new(Box::new(Pass), Some(bank_a), Some(&h), RATE);
        let mut reference = h.new_chain(RATE);
        let fold = StereoFold::new(&SpeakerLayout::from_mask(2, 0x3));
        let mut diff = 0f64;
        let mut app_energy = 0f64;
        for k in 0..60 {
            let n = SIZES[k % SIZES.len()];
            let main = stereo_noise(n, 0.1, 100 + k as u64);
            let app = stereo_noise(n, 0.3, 200 + k as u64);
            for s in [&src_a, &src_b, &src_c] {
                feed(s, 1, &app);
            }
            let mut out = vec![0f32; n * 2];
            dsp.process(&fold, false, &main, n, &mut out);
            let mut want = main.clone();
            bank_b.mix(&mut want, n, false);
            reference.process(&mut want, n);
            assert_eq!(out, want, "block {}: not one chain on the sum", k);
            // the raw sum without any chain
            let mut raw = main.clone();
            bank_c.mix(&mut raw, n, false);
            diff += out
                .iter()
                .zip(&raw)
                .map(|(a, b)| ((a - b) as f64).powi(2))
                .sum::<f64>();
            app_energy += raw
                .iter()
                .zip(&main)
                .map(|(a, b)| ((a - b) as f64).powi(2))
                .sum::<f64>();
        }
        assert!(app_energy > 1.0, "the app was heard ({})", app_energy);
        assert!(
            diff > 0.05 * app_energy,
            "the chain changed the sum ({} vs {})",
            diff,
            app_energy
        );
    }

    /// The EQ reaches a separated app on its own: with the main mix silent, a -12 dB
    /// preamp on the Soundstage EQ lowers the app by 12 dB.
    #[test]
    fn eq_applies_to_a_separated_app_alone() {
        let mut p = ProcessingConfig::default();
        p.eq.enabled = true;
        p.eq.auto_preamp = false;
        p.eq.preamp_db = -12.0;
        let h = FxHandle::new(&p, &RoomConfig::default());
        let (src_a, bank_a) = bank(1, RATE);
        let (src_b, bank_b) = bank(1, RATE);
        let mut with_eq = SessionDsp::new(Box::new(Pass), Some(bank_a), Some(&h), RATE);
        let mut without = SessionDsp::new(Box::new(Pass), Some(bank_b), None, RATE);
        let fold = StereoFold::new(&SpeakerLayout::from_mask(2, 0x3));
        let (mut e_eq, mut e_raw) = (0f64, 0f64);
        for k in 0..40 {
            let app = stereo_noise(960, 0.3, 300 + k);
            feed(&src_a, 1, &app);
            feed(&src_b, 1, &app);
            let silence = vec![0f32; 960 * 2];
            let (mut a, mut b) = (vec![0f32; 960 * 2], vec![0f32; 960 * 2]);
            with_eq.process(&fold, false, &silence, 960, &mut a);
            without.process(&fold, false, &silence, 960, &mut b);
            if k >= 10 {
                e_eq += a.iter().map(|&v| (v as f64).powi(2)).sum::<f64>();
                e_raw += b.iter().map(|&v| (v as f64).powi(2)).sum::<f64>();
            }
        }
        assert!(e_raw > 0.0);
        let db = 10.0 * (e_eq / e_raw).log10();
        assert!(
            (db + 12.0).abs() < 0.5,
            "EQ preamp on the separated app: {:.2} dB",
            db
        );
    }

    /// One safety limiter, on the sum: a loud main mix plus a loud app stays under the
    /// ceiling (adding the app after the chain would have gone over it).
    #[test]
    fn one_safety_limiter_holds_the_sum() {
        let h = FxHandle::new(&ProcessingConfig::default(), &RoomConfig::default());
        let (src_a, bank_a) = bank(2, RATE);
        let (src_b, bank_b) = bank(2, RATE);
        let mut dsp = SessionDsp::new(Box::new(Pass), Some(bank_a), Some(&h), RATE);
        let mut raw_dsp = SessionDsp::new(Box::new(Pass), Some(bank_b), None, RATE);
        let fold = StereoFold::new(&SpeakerLayout::from_mask(2, 0x3));
        let ceiling =
            crate::dsp::fx::dynamics::db_to_lin(crate::dsp::fx::dynamics::SAFETY_CEILING_DB) as f32;
        let (mut peak, mut raw_peak) = (0f32, 0f32);
        for k in 0..40 {
            let main = stereo_noise(960, 0.7, 400 + k);
            let app = stereo_noise(960, 0.9, 500 + k);
            feed(&src_a, 2, &app);
            feed(&src_b, 2, &app);
            let (mut a, mut b) = (vec![0f32; 960 * 2], vec![0f32; 960 * 2]);
            dsp.process(&fold, false, &main, 960, &mut a);
            raw_dsp.process(&fold, false, &main, 960, &mut b);
            peak = a.iter().fold(peak, |m, v| m.max(v.abs()));
            raw_peak = b.iter().fold(raw_peak, |m, v| m.max(v.abs()));
        }
        assert!(
            raw_peak > 1.0,
            "the unlimited sum goes over full scale ({})",
            raw_peak
        );
        assert!(
            peak <= ceiling + 1e-6,
            "limited sum peak {} above {}",
            peak,
            ceiling
        );
    }

    /// With no app separated (no bank, a bank with no slot enabled, or a capture at
    /// another rate) the session's output is bit for bit what the renderer plus the chain
    /// gave before.
    #[test]
    fn without_separated_apps_the_output_is_unchanged() {
        let (p, r) = strong_fx();
        let h = FxHandle::new(&p, &r);
        let fold = StereoFold::new(&SpeakerLayout::from_mask(2, 0x3));
        let mut before = ProcessedRenderer::new(Box::new(Pass), &h, RATE);
        let (_s_none, idle_bank) = bank(0, RATE);
        let (s_other, other_rate) = bank(1, 44100);
        let mut cases = [
            SessionDsp::new(Box::new(Pass), None, Some(&h), RATE),
            SessionDsp::new(Box::new(Pass), Some(idle_bank), Some(&h), RATE),
            SessionDsp::new(Box::new(Pass), Some(other_rate), Some(&h), RATE),
        ];
        for k in 0..30 {
            let n = SIZES[k % SIZES.len()];
            let main = stereo_noise(n, 0.4, 600 + k as u64);
            feed(&s_other, 1, &stereo_noise(n, 0.5, 700 + k as u64));
            let mut want = vec![0f32; n * 2];
            before.process(&main, n, &mut want);
            for (i, dsp) in cases.iter_mut().enumerate() {
                let mut out = vec![0f32; n * 2];
                dsp.process(&fold, false, &main, n, &mut out);
                assert_eq!(out, want, "case {} block {}", i, k);
            }
        }
    }

    /// The direct comparison stays plain stereo for every stream: main folded, apps added
    /// unprocessed, the chain skipped.
    #[test]
    fn direct_comparison_skips_the_chain_for_separated_apps() {
        let (p, r) = strong_fx();
        let h = FxHandle::new(&p, &r);
        let fold = StereoFold::new(&SpeakerLayout::from_mask(2, 0x3));
        let (src_a, bank_a) = bank(1, RATE);
        let (src_b, mut bank_b) = bank(1, RATE);
        let mut dsp = SessionDsp::new(Box::new(Pass), Some(bank_a), Some(&h), RATE);
        for k in 0..20 {
            let main = stereo_noise(960, 0.2, 800 + k);
            let app = stereo_noise(960, 0.2, 900 + k);
            feed(&src_a, 1, &app);
            feed(&src_b, 1, &app);
            let mut out = vec![0f32; 960 * 2];
            dsp.process(&fold, true, &main, 960, &mut out);
            let mut want = vec![0f32; 960 * 2];
            fold.process(&main, 960, &mut want);
            bank_b.mix(&mut want, 960, true);
            assert_eq!(out, want, "block {}", k);
        }
    }

    /// The whole per-block path (renderer, four separated apps, chain with every stage
    /// on and the room playing) makes no heap operations, in and out of the comparison.
    #[test]
    fn session_dsp_with_separated_apps_does_not_allocate() {
        let (mut p, r) = strong_fx();
        p.bass.enabled = true;
        p.crossfeed.enabled = true;
        p.loudness.enabled = true;
        p.limiter.enabled = true;
        p.width_percent = 140.0;
        let h = FxHandle::new(&p, &r);
        let fold = StereoFold::new(&SpeakerLayout::from_mask(2, 0x3));
        let (src, b) = bank(crate::mixer::sources::MAX_SOURCES, RATE);
        let mut dsp = SessionDsp::new(Box::new(Pass), Some(b), Some(&h), RATE);
        let blocks: Vec<Vec<f32>> = (0..4).map(|k| stereo_noise(4096, 0.5, 1000 + k)).collect();
        let mut out = vec![0f32; 4096 * 2];
        // warm-up: the renderers prime their state
        feed(&src, crate::mixer::sources::MAX_SOURCES, &blocks[0]);
        dsp.process(&fold, false, &blocks[0], 2048, &mut out);
        let ((), ops) = crate::dsp::hrtf::tests::heap_ops(|| {
            for k in 0..48 {
                let n = [1usize, 64, 441, 480, 1024, 1500, 4096, 7][k % 8];
                let blk = &blocks[k % blocks.len()];
                feed(&src, crate::mixer::sources::MAX_SOURCES, &blk[..n * 2]);
                dsp.process(&fold, k % 11 == 5, &blk[..n * 2], n, &mut out[..n * 2]);
            }
        });
        assert_eq!(
            ops, 0,
            "the session's block path made {} heap operations",
            ops
        );
    }

    #[cfg(not(desktop))]
    #[test]
    fn live_capture_without_windows_faults_with_a_reason() {
        let (tx, rx) = mpsc::channel::<FaultReason>();
        let tx = Mutex::new(tx);
        let host = EngineHost::new(Arc::new(move |e| {
            if let EngineEvent::Faulted { fault, .. } = e {
                let _ = tx.lock().unwrap().send(fault.reason);
            }
        }));
        host.start(EngineOptions {
            use_tracker: false,
            ..Default::default()
        });
        let reason = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(reason, FaultReason::PlatformUnsupported);
        host.stop();
    }
}
