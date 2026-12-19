//! The audio session: captures a (virtual) surround device in loopback, renders it
//! binaurally with head tracking and plays the result on the headphones.
//!
//! Two real-time threads run per session: the processing thread (capture, convert to
//! float, render, queue) and the output thread (resample from the queue, map to the
//! headphones' channels, convert to their format). Neither allocates, locks or logs while
//! audio runs; they report through atomic counters (`diag::AudioCounters`). Buffers are
//! sized once, from the devices' own buffer sizes, before the threads start.

use crate::diag::{AudioCounters, EngineView, SessionInfo};
use crate::dsp::hrtf::HrtfBinaural;
use crate::dsp::simple::SimpleBinaural;
use crate::dsp::{HeadProvider, RenderSettings, Renderer, Rng, SpeakerLayout};
use crate::fault::{Fault, FaultReason, Side};
use crate::dsp::fx::{FxHandle, ProcessedRenderer};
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
    /// What the engine adds between capture and headphones: the source's packet, the
    /// queue and the output buffer (Bluetooth comes on top). An estimate built from the
    /// measured packet size, queue fill and output buffer fill.
    pub latency_ms: f64,
    /// The queue size the engine aims for now (it grows after dropouts).
    pub target_ms: f64,
    /// Peak level per source channel since the last call, 0..1 (None when stopped).
    pub channel_peaks: Option<Vec<f32>>,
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
fn note_levels(shared: &Shared, session: &Session, input: &[f32], frames: usize, ch: usize, output: &[f32]) {
    let pi = peak_of(&input[..frames * ch]);
    peak_max(&shared.in_peak, pi);
    AudioCounters::hold_peak(&session.counters.peak_in, pi);
    track_channel_peaks(input, frames, ch, &session.chan_peaks);
    let po = peak_of(&output[..frames * 2]);
    peak_max(&shared.out_peak, po);
    AudioCounters::hold_peak(&session.counters.peak_out, po);
}

/// Renders (or, for the direct comparison, folds to stereo) one block, timing it.
#[inline]
fn render_block(session: &Session, dsp: &mut Box<dyn Renderer>, fold: &StereoFold, bypass: bool, input: &[f32], frames: usize, output: &mut [f32]) {
    let t = Instant::now();
    if bypass {
        fold.process(input, frames, output);
    } else {
        dsp.process(input, frames, output);
    }
    let c = &session.counters;
    c.dsp_ns.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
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
        self.shared.session.lock().ok()?.as_ref().map(|s| s.layout.clone())
    }

    /// The live session for diagnostics (None when no session is set up).
    pub fn view(&self) -> Option<EngineView> {
        let sess = self.shared.session.lock().ok()?.clone()?;
        Some(EngineView { session: self.session(), running: self.is_running(), counters: sess.counters.clone(), ring: sess.ring.clone(), info: sess.info.clone() })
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
                (self.events)(EngineEvent::Faulted { session, fault: Fault::of(FaultReason::StopTimeout, Side::Engine) });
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
        let mut s = EngineStatus { running, yaw, pitch, roll, ..Default::default() };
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
                s.channel_peaks = Some(sess.chan_peaks.iter().map(|p| f32::from_bits(p.swap(0, Ordering::Relaxed))).collect());
            }
            let rate = sess.source_rate.max(1) as f64;
            s.buffer_ms = 1000.0 * sess.ring.count() as f64 / rate;
            s.underruns = sess.ring.underruns();
            s.target_ms = 1000.0 * sess.ring.target_frames() as f64 / rate;
            let packet = sess.counters.last_packet_frames.load(Ordering::Relaxed);
            let packet_ms = if packet > 0 { 1000.0 * packet as f64 / rate } else { sess.packet_ms };
            let pad = sess.counters.last_padding_frames.load(Ordering::Relaxed);
            let output_ms = if pad > 0 { 1000.0 * pad as f64 / sess.output_rate.max(1) as f64 } else { sess.output_ms };
            s.latency_ms = packet_ms + s.buffer_ms + output_ms;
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

/// Puts the processing chain after the renderer, when the app has set one up.
fn with_fx(dsp: Box<dyn Renderer>, fx: Option<&FxHandle>, sample_rate: u32) -> Box<dyn Renderer> {
    match fx {
        Some(fx) => Box::new(ProcessedRenderer::new(dsp, fx, sample_rate)),
        None => dsp,
    }
}

/// The renderer for a session and a short description of it.
fn make_renderer(sample_rate: u32, layout: &SpeakerLayout, pose: Arc<HeadPose>, render: Arc<RenderSettings>, simple: bool, profile: &str, say: &dyn Fn(String)) -> (Box<dyn Renderer>, String) {
    let head: Arc<dyn HeadProvider> = pose;
    if !simple {
        match HrtfBinaural::with_profile(profile, sample_rate, layout.clone(), head.clone(), render.clone()) {
            Ok(r) => {
                let what = format!("measured ear responses ({})", crate::dsp::hrtf_set::profile_name(profile));
                say(format!("Sound  : {}", what));
                return (Box::new(r), what);
            }
            Err(e) if profile != crate::dsp::hrtf_set::BUILT_IN => {
                say(format!("Sound  : ear profile unavailable ({}); using the built-in one", e));
                if let Ok(r) = HrtfBinaural::new(sample_rate, layout.clone(), head.clone(), render.clone()) {
                    return (Box::new(r), format!("measured ear responses ({})", crate::dsp::hrtf_set::profile_name(crate::dsp::hrtf_set::BUILT_IN)));
                }
            }
            Err(e) => say(format!("Sound  : measured ear responses unavailable ({}); using the head model", e)),
        }
    } else {
        say("Sound  : simple head model".into());
    }
    (Box::new(SimpleBinaural::with_settings(sample_rate, layout.clone(), head, render)), "simple head model".into())
}

/// Builds the queue for a session from the resolved plan.
fn make_ring(source_rate: u32, output_rate: u32, plan: &LatencyPlan) -> Arc<StereoRing> {
    let sr = source_rate as f64;
    let ring = Arc::new(StereoRing::with_ratio(source_rate as usize, (sr * plan.ring_ms / 1000.0) as usize, sr / output_rate.max(1) as f64));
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
fn demo_loop(shared: Arc<Shared>, session: Arc<Session>, mut dsp: Box<dyn Renderer>, signal: DemoSignal) {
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
        DemoSignal::Calibration(s) => Some(crate::calibration::signals::BurstGenerator::new(s, session.source_rate)),
        DemoSignal::Noise => None,
    };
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
                if let Some(g) = calib.as_mut() {
                    in_buf[i * ch] = g.next();
                    continue;
                }
                let t = produced + i as i64;
                let ph = t % period;
                let env = if ph >= on { 0.0 } else { (ph.min(on - ph) as f64 / fade as f64).min(1.0) };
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

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run(opt: EngineOptions, shared: Arc<Shared>, pose: Arc<HeadPose>, render: Arc<RenderSettings>, bypass: Arc<AtomicBool>, events: Arc<dyn Fn(EngineEvent) + Send + Sync>, fx: Option<FxHandle>, apps: Arc<crate::mixer::sources::AppSources>) {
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
        let find = |id: &Option<String>| -> Option<usize> { id.as_ref().and_then(|id| endpoints.iter().position(|e| &e.id == id)) };
        let out_index = find(&opt.output_id).ok_or_else(|| Fault::of(FaultReason::OutputMissing, Side::Output))?;
        let src_index = if opt.demo {
            None
        } else {
            let i = find(&opt.source_id).ok_or_else(|| Fault::of(FaultReason::SourceMissing, Side::Source))?;
            if endpoints[i].id == endpoints[out_index].id {
                return Err(Fault::of(FaultReason::SameDevice, Side::Source));
            }
            Some(i)
        };

        // ---- output ----
        let out_ep = &endpoints[out_index];
        let out_client = wasapi::activate(out_ep).map_err(|e| e.fault(Side::Output))?;
        let out_fmt = wasapi::init_shared(&out_client, false, 1_000_000, None).map_err(|e| e.fault(Side::Output))?;
        let out_sample = out_fmt.sample_format().ok_or_else(|| Fault::of(FaultReason::UnsupportedFormat, Side::Output))?;
        let render_client = wasapi::render_client(&out_client).map_err(|e| e.fault(Side::Output))?;
        let out_map = OutputMap::new(out_fmt.channels, out_fmt.channel_mask);
        say(format!("Output : {}  [{}]  ({})", out_ep.name, out_fmt, out_map.describe()));

        // ---- source ----
        let (src_fmt, layout, capture) = if opt.demo {
            let mut f = WaveFormat { sample_rate: out_fmt.sample_rate, bits: 32, valid_bits: 32, is_float: true, ..Default::default() };
            let layout = if opt.demo_mask != 0 {
                let bits = opt.demo_mask.count_ones() as usize;
                f.channels = bits;
                f.channel_mask = opt.demo_mask;
                say("Source : built-in test noise visiting each speaker".into());
                SpeakerLayout::from_mask(bits, opt.demo_mask)
            } else {
                f.channels = 1;
                say(format!("Source : built-in test noise at azimuth {:.0} deg, elevation {:.0} deg", opt.demo_azimuth, opt.demo_elevation));
                demo_source(&opt)
            };
            f.block_align = (f.channels * 4) as u16;
            (f, layout, None)
        } else {
            let src_ep = &endpoints[src_index.unwrap_or(0)];
            // Ask Windows to wake us the moment captured audio is ready. Some drivers refuse
            // events on loopback; then poll every millisecond instead.
            let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok().map(|h| Arc::new(OwnedHandle(h)));
            let mut client = wasapi::activate(src_ep).map_err(|e| e.fault(Side::Source))?;
            let fmt = match event.as_ref().map(|e| wasapi::init_shared(&client, true, 1_000_000, Some(e.0))) {
                Some(Ok(f)) => {
                    _capture_event = event.clone();
                    f
                }
                Some(Err(e)) if e.reason == Some(FaultReason::UnsupportedFormat) => return Err(e.fault(Side::Source)),
                _ => {
                    _capture_event = None;
                    client = wasapi::activate(src_ep).map_err(|e| e.fault(Side::Source))?;
                    wasapi::init_shared(&client, true, 1_000_000, None).map_err(|e| e.fault(Side::Source))?
                }
            };
            say(format!("Capture: {}", if _capture_event.is_some() { "woken by audio events" } else { "polling every millisecond" }));
            let cap = wasapi::capture_client(&client).map_err(|e| e.fault(Side::Source))?;
            // The most one packet can hold: the capture buffers are sized for it now, so
            // the processing thread never allocates.
            let max_frames = wasapi::buffer_frames(&client).map_err(|e| e.fault(Side::Source))?.max(1);
            say(format!("Source : {}  [{}]", src_ep.name, fmt));
            let layout = SpeakerLayout::from_mask(fmt.channels, fmt.channel_mask);
            (fmt, layout, Some((client, cap, max_frames)))
        };
        let src_sample = src_fmt.sample_format().ok_or_else(|| Fault::of(FaultReason::UnsupportedFormat, Side::Source))?;
        say(format!("Layout : {}", layout.describe()));
        if src_fmt.sample_rate != out_fmt.sample_rate {
            say(format!("Rate   : {} Hz to {} Hz, resampled in the queue", src_fmt.sample_rate, out_fmt.sample_rate));
        }

        // ---- head tracking ----
        pose.reset();
        if opt.use_tracker {
            let ev = events.clone();
            tracker = Some(Tracker::start(pose.clone(), Box::new(move |m| ev(EngineEvent::Log(m)))));
        }

        let (dsp, renderer) = make_renderer(src_fmt.sample_rate, &layout, pose.clone(), render.clone(), opt.simple_model, &opt.ear_profile, &say);
        let dsp = with_fx(dsp, fx.as_ref(), src_fmt.sample_rate);
        let bank = app_bank(&opt, &apps, src_fmt.sample_rate, &pose, &say);
        let plan = LatencyPlan::resolve(opt.latency, &opt.buffering);
        let sr = src_fmt.sample_rate;
        let ring = make_ring(sr, out_fmt.sample_rate, &plan);
        say(format!("Delay  : {}", describe_plan(opt.latency, &plan)));
        let info = SessionInfo {
            source: src_index.map(|i| StreamInfo { id: endpoints[i].id.clone(), name: endpoints[i].name.clone(), format: src_fmt }),
            output: Some(StreamInfo { id: out_ep.id.clone(), name: out_ep.name.clone(), format: out_fmt }),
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
        *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());

        // ---- threads ----
        match capture {
            None => {
                let (sh, se, signal) = (shared.clone(), session.clone(), opt.demo_signal);
                threads.push(std::thread::Builder::new().name("dsp".into()).spawn(move || demo_loop(sh, se, dsp, signal)).map_err(|e| Fault::new(FaultReason::Other, Side::Engine, e.to_string()))?);
            }
            Some((client, cap, max_frames)) => {
                let (sh, se, by) = (shared.clone(), session.clone(), bypass.clone());
                let c = Mta((client.clone(), cap));
                let event = _capture_event.clone();
                let ch = src_fmt.channels;
                let block = src_fmt.block_align as usize;
                let fold = StereoFold::new(&layout);
                let mut bank = bank;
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
                                            cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                                            let t0 = Instant::now();
                                            let total = frames as usize;
                                            // A packet never exceeds the stream's buffer; if a driver
                                            // ever hands over more, the excess is counted, not
                                            // allocated for.
                                            let n = total.min(max_frames);
                                            if total > n {
                                                counters.capture_truncated.fetch_add((total - n) as u64, Ordering::Relaxed);
                                            }
                                            if flags & wasapi::BUFFERFLAGS_DATA_DISCONTINUITY != 0 {
                                                counters.discontinuities.fetch_add(1, Ordering::Relaxed);
                                            }
                                            if flags & wasapi::BUFFERFLAGS_SILENT != 0 || data.is_null() {
                                                counters.silent_packets.fetch_add(1, Ordering::Relaxed);
                                                in_buf[..n * ch].fill(0.0);
                                            } else {
                                                let bytes = std::slice::from_raw_parts(data as *const u8, n * block);
                                                pcm::decode(src_sample, bytes, &mut in_buf[..n * ch]);
                                            }
                                            cap.ReleaseBuffer(frames)?;
                                            counters.capture_packets.fetch_add(1, Ordering::Relaxed);
                                            counters.capture_frames.fetch_add(total as u64, Ordering::Relaxed);
                                            counters.last_packet_frames.store(total as u32, Ordering::Relaxed);
                                            let bypass_now = by.load(Ordering::Relaxed);
                                            render_block(&se, &mut dsp, &fold, bypass_now, &in_buf, n, &mut out_buf);
                                            // Apps captured on their own (none unless the user asked).
                                            if let Some(b) = bank.as_mut() {
                                                b.mix(&mut out_buf, n, bypass_now);
                                            }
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
                                    *sh.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = Some(Fault::from_hresult(e.code().0, Side::Source, &e.message()));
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
                                let target_pad = ((out_fmt2.sample_rate as f64 * se.output_ms / 1000.0) as usize).max(1);
                                let base_ratio = se.source_rate as f64 / out_fmt2.sample_rate as f64;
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
                                    let want = buffer_frames.saturating_sub(pad).min(target_pad.saturating_sub(pad));
                                    if want > 0 {
                                        let data = render.GetBuffer(want as u32)?;
                                        let out = &mut tmp[..want * ch];
                                        se.ring.read_with(want, base_ratio, se.source_rate, |f, l, r| out_map.write(&mut out[f * ch..(f + 1) * ch], l, r));
                                        let bytes = std::slice::from_raw_parts_mut(data, want * block);
                                        let (_, clipped) = pcm::encode(out_sample, out, bytes);
                                        render.ReleaseBuffer(want as u32, 0)?;
                                        counters.add_clips(clipped);
                                        counters.output_frames.fetch_add(want as u64, Ordering::Relaxed);
                                        counters.occupancy.record(se.ring.count() as u32);
                                        counters.render_work.record(t0.elapsed());
                                    }
                                    // The newest frame waits behind everything queued before it.
                                    counters.last_padding_frames.store((pad + want) as u32, Ordering::Relaxed);
                                    std::thread::sleep(Duration::from_millis(1));
                                }
                            }
                            Ok(())
                        })();
                        if let Err(e) = ok {
                            if !sh.quit.load(Ordering::Relaxed) {
                                *sh.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = Some(Fault::from_hresult(e.code().0, Side::Output, &e.message()));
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
        fault = shared.loop_fault.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *shared.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = None;
    shared.running.store(false, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
    if let Some(fault) = fault {
        events(EngineEvent::Faulted { session: session_id, fault });
    }
}

/// The renderers for apps captured on their own, for a live session in which the user has
/// set some app to be spatialised separately; None otherwise (the session then runs
/// exactly as without the mixer).
#[cfg_attr(not(windows), allow(dead_code))]
fn app_bank(opt: &EngineOptions, apps: &Arc<crate::mixer::sources::AppSources>, sample_rate: u32, pose: &Arc<HeadPose>, say: &dyn Fn(String)) -> Option<crate::mixer::sources::SourceBank> {
    use crate::mixer::sources::{FollowHead, SourceBank};
    if opt.demo || !apps.wanted() {
        return None;
    }
    match SourceBank::build(apps.clone(), sample_rate, &opt.ear_profile, Arc::new(FollowHead(pose.clone()))) {
        Ok(b) => {
            say(format!("Apps   : up to {} apps can play at positions of their own", crate::mixer::sources::MAX_SOURCES));
            Some(b)
        }
        Err(e) => {
            say(format!("Apps   : separate app sources unavailable ({})", e));
            None
        }
    }
}

/// Without Windows audio only the test sound can run, into nowhere; it keeps the rest of
/// the engine testable on other systems.
#[cfg(not(windows))]
#[allow(clippy::too_many_arguments)]
fn run(opt: EngineOptions, shared: Arc<Shared>, pose: Arc<HeadPose>, render: Arc<RenderSettings>, _bypass: Arc<AtomicBool>, events: Arc<dyn Fn(EngineEvent) + Send + Sync>, fx: Option<FxHandle>, _apps: Arc<crate::mixer::sources::AppSources>) {
    let session_id = shared.session_id.load(Ordering::SeqCst);
    if !opt.demo {
        shared.running.store(false, Ordering::SeqCst);
        events(EngineEvent::Faulted { session: session_id, fault: Fault::of(FaultReason::PlatformUnsupported, Side::Engine) });
        return;
    }
    let layout = if opt.demo_mask != 0 { SpeakerLayout::from_mask(opt.demo_mask.count_ones() as usize, opt.demo_mask) } else { demo_source(&opt) };
    let say = |m: String| events(EngineEvent::Log(m));
    let (dsp, renderer) = make_renderer(48000, &layout, pose, render, opt.simple_model, &opt.ear_profile, &say);
    let dsp = with_fx(dsp, fx.as_ref(), 48000);
    let plan = LatencyPlan::resolve(opt.latency, &opt.buffering);
    let ring = make_ring(48000, 48000, &plan);
    let info = SessionInfo {
        source: None,
        output: None,
        source_rate: 48000,
        output_rate: 48000,
        source_channels: layout.count(),
        mode: opt.latency,
        plan,
        demo: true,
        capture_mode: "test sound",
        layout: layout.describe(),
        output_map: "none (no output device without Windows)".into(),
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
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());
    shared.running.store(true, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
    let (sh, se) = (shared.clone(), session.clone());
    let signal = opt.demo_signal;
    let t = std::thread::spawn(move || demo_loop(sh, se, dsp, signal));
    // Drain the queue as an output device would.
    let mut tmp = vec![0f32; 480 * 2];
    while !shared.quit.load(Ordering::Relaxed) {
        session.ring.read(&mut tmp, 48, 2, 1.0, 48000);
        session.counters.output_frames.fetch_add(48, Ordering::Relaxed);
        session.counters.occupancy.record(session.ring.count() as u32);
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = t.join();
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
    shared.running.store(false, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(windows))]
    use std::sync::mpsc;

    #[test]
    fn walk_order_skips_lfe_and_goes_clockwise() {
        let l = SpeakerLayout::from_mask(8, 0x63F);
        let names: Vec<&str> = walk_order(&l).iter().map(|&i| l.names[i].as_str()).collect();
        assert_eq!(names, ["FL", "FC", "FR", "SR", "BR", "BL", "SL"]);
    }

    #[test]
    fn plan_reaches_the_ring() {
        let cfg = BufferConfig { queue_ms: 20.0, max_queue_ms: 40.0, output_ms: 0.0, adaptive: false };
        let plan = LatencyPlan::resolve(LatencyMode::Lowest, &cfg);
        let ring = make_ring(44100, 48000, &plan);
        assert_eq!(ring.target_frames(), 882);
        assert_eq!(ring.max_target_frames(), 1764);
        assert!(describe_plan(LatencyMode::Lowest, &plan).contains("fixed"));
    }

    /// The test sound runs end to end on any system: a session starts, its counters move,
    /// diagnostics see it, and it stops cleanly.
    #[cfg(not(windows))]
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
        host.start(EngineOptions { demo: true, simple_model: true, use_tracker: false, demo_mask: 0x3F, ..Default::default() });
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
        let snap = monitor.snapshot(crate::diag::EngineState::Running, Some(&view), serde_json::json!({}), serde_json::json!({}));
        assert_eq!(snap["session"]["demo"], true);
        assert!(snap["session"]["timing"]["dspCpuPercent"]["sinceStart"].as_f64().unwrap() > 0.0);
        let status = host.status();
        assert!(status.running && status.target_ms > 0.0);
        host.stop();
        assert!(!host.is_running());
        assert!(host.view().is_none());
        let got: Vec<String> = rx.try_iter().collect();
        assert!(got.iter().all(|m| !m.starts_with("fault")), "{:?}", got);
    }

    #[cfg(not(windows))]
    #[test]
    fn live_capture_without_windows_faults_with_a_reason() {
        let (tx, rx) = mpsc::channel::<FaultReason>();
        let tx = Mutex::new(tx);
        let host = EngineHost::new(Arc::new(move |e| {
            if let EngineEvent::Faulted { fault, .. } = e {
                let _ = tx.lock().unwrap().send(fault.reason);
            }
        }));
        host.start(EngineOptions { use_tracker: false, ..Default::default() });
        let reason = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(reason, FaultReason::PlatformUnsupported);
        host.stop();
    }
}
