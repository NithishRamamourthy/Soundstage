//! The audio session: captures a (virtual) surround device in loopback, renders it
//! binaurally with head tracking and plays the result on the headphones.

use crate::dsp::hrtf::HrtfBinaural;
use crate::dsp::simple::SimpleBinaural;
use crate::dsp::{HeadProvider, RenderSettings, Renderer, Rng, SpeakerLayout};
use crate::pose::HeadPose;
use crate::ring::{LatencyMode, LatencyPlan, StereoRing};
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
    /// With `demo`: a channel mask whose speakers the test noise visits in turn.
    pub demo_mask: u32,
    /// Use the mathematical head model instead of measured ear responses.
    pub simple_model: bool,
    /// Which measured ear responses to use (see `dsp::hrtf_set::profiles`).
    pub ear_profile: String,
    pub latency: LatencyMode,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            source_id: None,
            output_id: None,
            use_tracker: true,
            demo: false,
            demo_azimuth: 0.0,
            demo_mask: 0,
            simple_model: false,
            ear_profile: crate::dsp::hrtf_set::BUILT_IN.to_string(),
            latency: LatencyMode::Lowest,
        }
    }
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
    /// queue and the output buffer (Bluetooth comes on top).
    pub latency_ms: f64,
    /// The queue size the engine aims for now (it grows after dropouts).
    pub target_ms: f64,
    /// Peak level per source channel since the last call, 0..1 (None when stopped).
    pub channel_peaks: Option<Vec<f32>>,
}

/// What the engine tells its owner.
pub enum EngineEvent {
    StateChanged,
    Faulted { session: u64, message: String },
    Log(String),
}

/// Per-session values the status reader and the audio threads share.
struct Session {
    ring: Arc<StereoRing>,
    chan_peaks: Vec<AtomicU32>,
    source_rate: u32,
    output_ms: f64,
    packet_ms: f64,
    layout: SpeakerLayout,
}

struct Shared {
    running: AtomicBool,
    quit: AtomicBool,
    in_peak: AtomicU32,
    out_peak: AtomicU32,
    session_id: AtomicU64,
    session: Mutex<Option<Arc<Session>>>,
    loop_fault: Mutex<Option<String>>,
    rate: Mutex<(Instant, u32, f64)>, // last measured time, sample count, rate
}

pub struct EngineHost {
    pub pose: Arc<HeadPose>,
    pub render: Arc<RenderSettings>,
    pub bypass: Arc<AtomicBool>,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    events: Arc<dyn Fn(EngineEvent) + Send + Sync>,
}

const STOP_TIMEOUT: Duration = Duration::from_secs(6);

fn peak_max(a: &AtomicU32, v: f32) {
    // One writer per peak, so a plain read-modify-write is enough.
    let cur = f32::from_bits(a.load(Ordering::Relaxed));
    if v > cur {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

fn track_peak(buf: &[f32], a: &AtomicU32) {
    let p = buf.iter().fold(0f32, |m, v| m.max(v.abs()));
    peak_max(a, p);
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

fn db(peak: f32) -> f64 {
    if peak <= 1e-6 {
        -120.0
    } else {
        20.0 * (peak as f64).log10()
    }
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
        }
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
                (self.events)(EngineEvent::Faulted { session, message: "The previous session is still stopping. Try again in a moment.".into() });
                return;
            }
        }
        self.shared.quit.store(false, Ordering::SeqCst);
        self.shared.session_id.fetch_add(1, Ordering::SeqCst);
        let shared = self.shared.clone();
        let pose = self.pose.clone();
        let render = self.render.clone();
        let bypass = self.bypass.clone();
        let events = self.events.clone();
        let t = std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || run(options, shared, pose, render, bypass, events))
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
        s.input_db = db(ip);
        s.output_db = db(op);
        let session = self.shared.session.lock().ok().and_then(|g| g.clone());
        if let Some(sess) = session {
            if running {
                s.channel_peaks = Some(sess.chan_peaks.iter().map(|p| f32::from_bits(p.swap(0, Ordering::Relaxed))).collect());
            }
            let rate = sess.source_rate.max(1) as f64;
            s.buffer_ms = 1000.0 * sess.ring.count() as f64 / rate;
            s.underruns = sess.ring.underruns();
            s.target_ms = 1000.0 * sess.ring.target_frames() as f64 / rate;
            s.latency_ms = sess.packet_ms + s.buffer_ms + sess.output_ms;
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

fn make_renderer(sample_rate: u32, layout: &SpeakerLayout, pose: Arc<HeadPose>, render: Arc<RenderSettings>, simple: bool, profile: &str, say: &dyn Fn(String)) -> Box<dyn Renderer> {
    let head: Arc<dyn HeadProvider> = pose;
    if !simple {
        match HrtfBinaural::with_profile(profile, sample_rate, layout.clone(), head.clone(), render.clone()) {
            Ok(r) => {
                say(format!("Sound  : measured ear responses ({})", crate::dsp::hrtf_set::profile_name(profile)));
                return Box::new(r);
            }
            Err(e) if profile != crate::dsp::hrtf_set::BUILT_IN => {
                say(format!("Sound  : ear profile unavailable ({}); using the built-in one", e));
                if let Ok(r) = HrtfBinaural::new(sample_rate, layout.clone(), head.clone(), render) {
                    return Box::new(r);
                }
            }
            Err(e) => say(format!("Sound  : measured ear responses unavailable ({}); using the head model", e)),
        }
    } else {
        say("Sound  : simple head model".into());
    }
    Box::new(SimpleBinaural::new(sample_rate, layout.clone(), head))
}

/// Stands in for the capture device: bursts of soft noise, from one direction or visiting
/// each speaker of the layout in turn.
fn demo_loop(shared: Arc<Shared>, session: Arc<Session>, mut dsp: Box<dyn Renderer>) {
    let sr = session.source_rate as i64;
    let layout = &session.layout;
    let ch = layout.count();
    let order = walk_order(layout);
    const BURSTS_PER_SPEAKER: i64 = 3;
    let mut rng = Rng::new(1);
    let mut in_buf = vec![0f32; 4096 * ch];
    let mut out_buf = vec![0f32; 8192];
    let mut lp = 0.0f64;
    let (period, on, fade) = (sr * 30 / 100, sr * 18 / 100, (sr / 200).max(1));
    let start = Instant::now();
    let mut produced: i64 = 0;
    while !shared.quit.load(Ordering::Relaxed) {
        let mut due = (start.elapsed().as_secs_f64() * sr as f64) as i64 - produced;
        while due > 0 {
            let n = due.min(4096) as usize;
            in_buf[..n * ch].fill(0.0);
            for i in 0..n {
                let t = produced + i as i64;
                let ph = t % period;
                let env = if ph >= on { 0.0 } else { (ph.min(on - ph) as f64 / fade as f64).min(1.0) };
                lp += 0.25 * (rng.signed() - lp); // soften the top end
                let speaker = order[((t / period / BURSTS_PER_SPEAKER) as usize) % order.len()];
                if speaker < ch {
                    in_buf[i * ch + speaker] = (lp * env * 0.3) as f32;
                }
            }
            track_peak(&in_buf[..n * ch], &shared.in_peak);
            track_channel_peaks(&in_buf, n, ch, &session.chan_peaks);
            dsp.process(&in_buf, n, &mut out_buf);
            track_peak(&out_buf[..n * 2], &shared.out_peak);
            session.ring.write(&out_buf, n);
            produced += n as i64;
            due -= n as i64;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(windows)]
fn run(opt: EngineOptions, shared: Arc<Shared>, pose: Arc<HeadPose>, render: Arc<RenderSettings>, bypass: Arc<AtomicBool>, events: Arc<dyn Fn(EngineEvent) + Send + Sync>) {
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

    let result: Result<(), String> = (|| {
        let endpoints = wasapi::render_endpoints()?;
        let find = |id: &Option<String>| -> Option<usize> { id.as_ref().and_then(|id| endpoints.iter().position(|e| &e.id == id)) };
        let out_index = find(&opt.output_id).ok_or("Headphones not found. Check that they are connected.")?;
        let src_index = if opt.demo {
            None
        } else {
            let i = find(&opt.source_id).ok_or("Source device not found.")?;
            if endpoints[i].id == endpoints[out_index].id {
                return Err("The source and the headphones must be different devices.".into());
            }
            Some(i)
        };

        // ---- output ----
        let out_ep = &endpoints[out_index];
        let out_client = wasapi::activate(out_ep)?;
        let out_fmt = wasapi::init_shared(&out_client, false, 1_000_000, None)?;
        if !out_fmt.is_float || out_fmt.bits != 32 {
            return Err("The headphones' Windows format is not 32-bit float.".into());
        }
        let render_client = wasapi::render_client(&out_client)?;
        say(format!("Output : {}  [{}]", out_ep.name, out_fmt));

        // ---- source ----
        let (src_fmt, layout, capture) = if opt.demo {
            let mut f = WaveFormat { sample_rate: out_fmt.sample_rate, bits: 32, is_float: true, ..Default::default() };
            let layout = if opt.demo_mask != 0 {
                let bits = opt.demo_mask.count_ones() as usize;
                f.channels = bits;
                f.channel_mask = opt.demo_mask;
                say("Source : built-in test noise visiting each speaker".into());
                SpeakerLayout::from_mask(bits, opt.demo_mask)
            } else {
                f.channels = 1;
                say(format!("Source : built-in test noise at azimuth {:.0} deg", opt.demo_azimuth));
                SpeakerLayout::single(opt.demo_azimuth)
            };
            (f, layout, None)
        } else {
            let src_ep = &endpoints[src_index.unwrap()];
            // Ask Windows to wake us the moment captured audio is ready. Some drivers refuse
            // events on loopback; then poll every millisecond instead.
            let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok().map(|h| Arc::new(OwnedHandle(h)));
            let mut client = wasapi::activate(src_ep)?;
            let fmt = match event.as_ref().map(|e| wasapi::init_shared(&client, true, 1_000_000, Some(e.0))) {
                Some(Ok(f)) => {
                    _capture_event = event.clone();
                    f
                }
                _ => {
                    _capture_event = None;
                    client = wasapi::activate(src_ep)?;
                    wasapi::init_shared(&client, true, 1_000_000, None)?
                }
            };
            say(format!("Capture: {}", if _capture_event.is_some() { "woken by audio events" } else { "polling every millisecond" }));
            if !fmt.is_float || fmt.bits != 32 {
                return Err("The source device's Windows format is not 32-bit float.".into());
            }
            let cap = wasapi::capture_client(&client)?;
            say(format!("Source : {}  [{}]", src_ep.name, fmt));
            let layout = SpeakerLayout::from_mask(fmt.channels, fmt.channel_mask);
            (fmt, layout, Some((client, cap)))
        };
        say(format!("Layout : {}", layout.describe()));

        // ---- head tracking ----
        pose.reset();
        if opt.use_tracker {
            let ev = events.clone();
            tracker = Some(Tracker::start(pose.clone(), Box::new(move |m| ev(EngineEvent::Log(m)))));
        }

        let dsp = make_renderer(src_fmt.sample_rate, &layout, pose.clone(), render.clone(), opt.simple_model, &opt.ear_profile, &say);
        let plan = LatencyPlan::for_mode(opt.latency);
        let sr = src_fmt.sample_rate;
        let ring = Arc::new(StereoRing::new(sr as usize, (sr as f64 * plan.ring_ms / 1000.0) as usize));
        ring.set_max_target_frames((sr as f64 * plan.ring_max_ms / 1000.0) as usize);
        say(format!("Delay  : {} (queue {:.0} ms, output {:.0} ms)", opt.latency.name(), plan.ring_ms, plan.output_ms));
        let session = Arc::new(Session {
            ring: ring.clone(),
            chan_peaks: (0..layout.count()).map(|_| AtomicU32::new(0)).collect(),
            source_rate: sr,
            output_ms: plan.output_ms,
            packet_ms: if opt.demo { 2.0 } else { 10.0 }, // Windows hands over captured audio every ~10 ms
            layout: layout.clone(),
        });
        *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());

        // ---- threads ----
        match capture {
            None => {
                let (sh, se) = (shared.clone(), session.clone());
                threads.push(std::thread::Builder::new().name("dsp".into()).spawn(move || demo_loop(sh, se, dsp)).map_err(|e| e.to_string())?);
            }
            Some((client, cap)) => {
                let (sh, se, by) = (shared.clone(), session.clone(), bypass.clone());
                let c = Mta((client.clone(), cap));
                let event = _capture_event.clone();
                let ch = src_fmt.channels;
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
                            let mut in_buf = vec![0f32; sr as usize * ch / 4];
                            let mut out_buf = vec![0f32; sr as usize * 2 / 4];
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
                                            let n = frames as usize;
                                            if n * ch > in_buf.len() {
                                                in_buf.resize(n * ch, 0.0);
                                                out_buf.resize(n * 2, 0.0);
                                            }
                                            if flags & wasapi::BUFFERFLAGS_SILENT != 0 || data.is_null() {
                                                in_buf[..n * ch].fill(0.0);
                                            } else {
                                                std::ptr::copy_nonoverlapping(data as *const f32, in_buf.as_mut_ptr(), n * ch);
                                            }
                                            cap.ReleaseBuffer(frames)?;
                                            track_peak(&in_buf[..n * ch], &sh.in_peak);
                                            track_channel_peaks(&in_buf, n, ch, &se.chan_peaks);
                                            if by.load(Ordering::Relaxed) {
                                                for i in 0..n {
                                                    out_buf[i * 2] = in_buf[i * ch];
                                                    out_buf[i * 2 + 1] = if ch > 1 { in_buf[i * ch + 1] } else { in_buf[i * ch] };
                                                }
                                            } else {
                                                dsp.process(&in_buf, n, &mut out_buf);
                                            }
                                            track_peak(&out_buf[..n * 2], &sh.out_peak);
                                            se.ring.write(&out_buf, n);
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
                            if ok.is_err() && !sh.quit.load(Ordering::Relaxed) {
                                *sh.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = Some("The source device stopped responding.".into());
                                sh.quit.store(true, Ordering::SeqCst);
                            }
                        })
                        .map_err(|e| e.to_string())?,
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
                        let ok = (|| -> windows::core::Result<()> {
                            unsafe {
                                let buffer_frames = client.GetBufferSize()? as usize;
                                let ch = out_fmt2.channels;
                                // Keep only this much queued in Windows' buffer for the headphones:
                                // the smaller it is, the sooner each sound reaches them.
                                let target_pad = ((out_fmt2.sample_rate as f64 * se.output_ms / 1000.0) as usize).max(1);
                                let base_ratio = se.source_rate as f64 / out_fmt2.sample_rate as f64;
                                let mut tmp = vec![0f32; buffer_frames * ch];
                                client.Start()?;
                                while !sh.quit.load(Ordering::Relaxed) {
                                    let pad = client.GetCurrentPadding()? as usize;
                                    let want = buffer_frames.saturating_sub(pad).min(target_pad.saturating_sub(pad));
                                    if want > 0 {
                                        let data = render.GetBuffer(want as u32)?;
                                        se.ring.read(&mut tmp, want, ch, base_ratio, se.source_rate);
                                        std::ptr::copy_nonoverlapping(tmp.as_ptr(), data as *mut f32, want * ch);
                                        render.ReleaseBuffer(want as u32, 0)?;
                                    }
                                    std::thread::sleep(Duration::from_millis(1));
                                }
                            }
                            Ok(())
                        })();
                        if ok.is_err() && !sh.quit.load(Ordering::Relaxed) {
                            *sh.loop_fault.lock().unwrap_or_else(|e| e.into_inner()) = Some("The headphones were disconnected.".into());
                            sh.quit.store(true, Ordering::SeqCst);
                        }
                    })
                    .map_err(|e| e.to_string())?,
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
    if let Some(message) = fault {
        events(EngineEvent::Faulted { session: session_id, message });
    }
}

/// Without Windows audio only the test sound can run, into nowhere; it keeps the rest of
/// the engine testable on other systems.
#[cfg(not(windows))]
fn run(opt: EngineOptions, shared: Arc<Shared>, pose: Arc<HeadPose>, render: Arc<RenderSettings>, _bypass: Arc<AtomicBool>, events: Arc<dyn Fn(EngineEvent) + Send + Sync>) {
    let session_id = shared.session_id.load(Ordering::SeqCst);
    if !opt.demo {
        shared.running.store(false, Ordering::SeqCst);
        events(EngineEvent::Faulted { session: session_id, message: "Live capture needs Windows.".into() });
        return;
    }
    let layout = if opt.demo_mask != 0 { SpeakerLayout::from_mask(opt.demo_mask.count_ones() as usize, opt.demo_mask) } else { SpeakerLayout::single(opt.demo_azimuth) };
    let say = |m: String| events(EngineEvent::Log(m));
    let dsp = make_renderer(48000, &layout, pose, render, opt.simple_model, &opt.ear_profile, &say);
    let plan = LatencyPlan::for_mode(opt.latency);
    let ring = Arc::new(StereoRing::new(48000, (48.0 * plan.ring_ms) as usize));
    let session = Arc::new(Session {
        ring,
        chan_peaks: (0..layout.count()).map(|_| AtomicU32::new(0)).collect(),
        source_rate: 48000,
        output_ms: plan.output_ms,
        packet_ms: 2.0,
        layout,
    });
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());
    shared.running.store(true, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
    let (sh, se) = (shared.clone(), session.clone());
    let t = std::thread::spawn(move || demo_loop(sh, se, dsp));
    // Drain the queue as an output device would.
    let mut tmp = vec![0f32; 480 * 2];
    while !shared.quit.load(Ordering::Relaxed) {
        session.ring.read(&mut tmp, 48, 2, 1.0, 48000);
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = t.join();
    *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
    shared.running.store(false, Ordering::SeqCst);
    events(EngineEvent::StateChanged);
}
