//! The processing chain itself (`FxChain`, audio side), the wrapper that puts it after
//! any renderer (`ProcessedRenderer`), and the control-side handle (`FxHandle`).

use super::correction::{self, Correction, CorrectionDesign, CorrectionProcessor};
use super::crossfeed::{Crossfeed, CrossfeedParams};
use super::dynamics::{
    CompParams, Compressor, LimParams, Limiter, LoudParams, LoudnessMeter, LoudnessNormalizer,
    SafetyLimiter,
};
use super::eq::{EqDesign, EqProcessor};
use super::handoff::{MeterSnapshot, Meters, ParamReader, TripleBuffer};
use super::spectrum::{SpectrumAnalyzer, SpectrumTap};
use super::width::{BassManager, BassParams, StereoParams, StereoStage};
use super::ProcessingConfig;
use crate::dsp::ir::{IrEngine, IrSource};
use crate::dsp::room::{RoomConfig, RoomParams, RoomProc};
use crate::dsp::Renderer;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Everything the audio side needs, compiled for one sample rate. Plain data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxParams {
    pub bypass: bool,
    pub room: RoomParams,
    pub eq: EqDesign,
    pub bass: BassParams,
    pub crossfeed: CrossfeedParams,
    pub stereo: StereoParams,
    /// The headphone correction (identity when none applies or while comparing).
    pub hpc: CorrectionDesign,
    pub loud: LoudParams,
    pub comp: CompParams,
    pub lim: LimParams,
}

impl FxParams {
    #[cfg(test)]
    pub fn compile(
        p: &ProcessingConfig,
        room: &RoomConfig,
        fs: f64,
        ir_loaded: bool,
        compare: bool,
    ) -> FxParams {
        Self::compile_with(p, room, fs, ir_loaded, compare, None)
    }

    /// `compile` plus the headphone correction to apply (None: none, or comparing).
    pub fn compile_with(
        p: &ProcessingConfig,
        room: &RoomConfig,
        fs: f64,
        ir_loaded: bool,
        compare: bool,
        hpc: Option<&Correction>,
    ) -> FxParams {
        FxParams {
            bypass: !p.enabled,
            room: room.compile(fs, ir_loaded, compare),
            eq: p.eq.design(fs),
            bass: p.bass.compile(fs),
            crossfeed: p.crossfeed.compile(fs),
            stereo: StereoParams::new(p.width_percent, p.balance, p.mono),
            hpc: hpc
                .map(|c| correction::design(c, fs).cascade)
                .unwrap_or(CorrectionDesign::IDENTITY),
            loud: p.loudness.compile(),
            comp: p.compressor.compile(fs),
            lim: p.limiter.compile(fs),
        }
    }
}

/// What one running chain shares with the control side.
pub struct ChainShared {
    pub rate: u32,
    params: Arc<TripleBuffer<FxParams>>,
    ir_incoming: AtomicPtr<IrEngine>,
    ir_retired: AtomicPtr<IrEngine>,
    pub meters: Meters,
    pub tap: SpectrumTap,
    spectrum_on: AtomicBool,
}

impl ChainShared {
    /// Control side: hands a new impulse response engine to the chain.
    fn offer_ir(&self, e: Box<IrEngine>) {
        let old = self.ir_incoming.swap(Box::into_raw(e), Ordering::AcqRel);
        if !old.is_null() {
            // never picked up: the audio side can no longer reach it
            drop(unsafe { Box::from_raw(old) });
        }
    }

    /// Control side: frees an engine the chain has finished with.
    fn collect(&self) {
        let old = self.ir_retired.swap(std::ptr::null_mut(), Ordering::AcqRel);
        if !old.is_null() {
            drop(unsafe { Box::from_raw(old) });
        }
    }
}

impl Drop for ChainShared {
    fn drop(&mut self) {
        for p in [&self.ir_incoming, &self.ir_retired] {
            let old = p.swap(std::ptr::null_mut(), Ordering::AcqRel);
            if !old.is_null() {
                drop(unsafe { Box::from_raw(old) });
            }
        }
    }
}

/// The audio-side chain. Every buffer is allocated in `FxHandle::new_chain`; `process`
/// takes no locks and allocates nothing.
pub struct FxChain {
    shared: Arc<ChainShared>,
    reader: ParamReader<FxParams>,
    p: FxParams,
    room: RoomProc,
    eq: EqProcessor,
    bass: BassManager,
    xfeed: Crossfeed,
    stereo: StereoStage,
    hpc: CorrectionProcessor,
    agc: LoudnessNormalizer,
    comp: Compressor,
    lim: Limiter,
    safety: SafetyLimiter,
    out_meter: LoudnessMeter,
}

impl FxChain {
    fn pick_up(&mut self) {
        if let Some(np) = self.reader.poll() {
            let np = *np;
            let old = self.p;
            // stages switched back on start from clean state
            if np.bass.enabled && !old.bass.enabled {
                self.bass.reset();
            }
            if np.crossfeed.enabled && !old.crossfeed.enabled {
                self.xfeed.reset();
            }
            if np.comp.enabled && !old.comp.enabled {
                self.comp.reset();
            }
            if np.loud.enabled && !old.loud.enabled {
                self.agc.reset();
            }
            if np.lim.enabled && !old.lim.enabled {
                self.lim.reset(np.lim.lookahead);
            }
            self.eq.set(&np.eq);
            self.hpc.set(&np.hpc);
            self.p = np;
        }
        if let Some(old) = self.room.retired.take() {
            let raw = Box::into_raw(old);
            if self
                .shared
                .ir_retired
                .compare_exchange(
                    std::ptr::null_mut(),
                    raw,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                )
                .is_err()
            {
                // the control side has not collected the last one yet; keep it for now
                self.room.retired = Some(unsafe { Box::from_raw(raw) });
            }
        }
        if self.room.can_take_ir() && self.shared.ir_retired.load(Ordering::Acquire).is_null() {
            let e = self
                .shared
                .ir_incoming
                .swap(std::ptr::null_mut(), Ordering::AcqRel);
            if !e.is_null() {
                self.room.take_ir(unsafe { Box::from_raw(e) });
            }
        }
    }

    /// Processes interleaved stereo in place.
    pub fn process(&mut self, stereo: &mut [f32], frames: usize) {
        self.pick_up();
        let frames = frames.min(stereo.len() / 2);
        let buf = &mut stereo[..frames * 2];
        if self.p.bypass {
            self.shared.meters.set_latency(0);
            self.shared.meters.record(0.0, 0.0, 0.0, 0, frames);
            return;
        }
        let p = self.p;
        self.room.process(&p.room, buf, frames);
        self.eq.process(buf, frames);
        if p.bass.enabled {
            self.bass.process(&p.bass, buf, frames);
        }
        if p.crossfeed.enabled {
            self.xfeed.process(&p.crossfeed, buf, frames);
        }
        if !self.stereo.settled_neutral(&p.stereo) {
            self.stereo.process(&p.stereo, buf, frames);
        }
        // Headphone correction: after the stereo tools (closest to the headphones among
        // the linear stages), before the dynamics, so the limiters see the corrected level.
        self.hpc.process(buf, frames);
        if p.loud.enabled {
            self.agc.process(&p.loud, buf, frames);
        }
        let comp_gr = if p.comp.enabled {
            self.comp.process(&p.comp, buf, frames)
        } else {
            0.0
        };
        let lim_gr = if p.lim.enabled {
            self.lim.process(&p.lim, buf, frames)
        } else {
            0.0
        };
        let (safety_gr, clips) = self.safety.process(buf, frames);
        for i in 0..frames {
            self.out_meter.push(buf[2 * i], buf[2 * i + 1]);
        }
        if self.shared.spectrum_on.load(Ordering::Relaxed) {
            self.shared.tap.push_stereo(buf, frames);
        }
        let m = &self.shared.meters;
        m.record(comp_gr, lim_gr, safety_gr, clips, frames);
        let agc = if p.loud.enabled {
            self.agc.gain_db() as f32
        } else {
            0.0
        };
        let input = if p.loud.enabled {
            self.agc.input_lufs()
        } else {
            None
        };
        m.record_loudness(
            agc,
            input,
            self.out_meter.short_term(),
            self.out_meter.momentary(),
        );
        m.set_latency(self.latency_frames());
    }

    /// The delay the chain adds with its settings as they are now, in samples: one
    /// convolution block while an impulse response plays and the limiter's look-ahead plus
    /// its true-peak interpolator. Every other stage (EQ, bass, crossfeed, width, headphone
    /// correction, loudness, compressor, safety limiter) works sample by sample with no
    /// look-ahead. Zero while
    /// the chain is off. Allocation-free.
    pub fn latency_frames(&self) -> usize {
        if self.p.bypass {
            return 0;
        }
        let lim = if self.p.lim.enabled {
            Limiter::latency(&self.p.lim)
        } else {
            0
        };
        self.room.latency() + lim
    }
}

/// Any renderer followed by the processing chain: the engine only has to wrap the
/// renderer it already makes.
pub struct ProcessedRenderer {
    inner: Box<dyn Renderer>,
    chain: FxChain,
}

impl ProcessedRenderer {
    pub fn new(inner: Box<dyn Renderer>, fx: &FxHandle, sample_rate: u32) -> Self {
        ProcessedRenderer {
            inner,
            chain: fx.new_chain(sample_rate),
        }
    }
}

impl Renderer for ProcessedRenderer {
    fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]) {
        self.inner.process(input, frames, output);
        self.chain.process(output, frames);
    }

    fn latency_frames(&self) -> f64 {
        self.inner.latency_frames() + self.chain.latency_frames() as f64
    }
}

/// Facts about the loaded impulse response.
#[derive(Clone, Debug, PartialEq)]
pub struct IrInfo {
    pub name: String,
    pub path: String,
    pub channels: usize,
    pub seconds: f64,
    pub file_rate: u32,
}

impl IrInfo {
    pub fn to_json(&self) -> Value {
        json!({ "name": self.name, "path": self.path, "channels": self.channels, "seconds": self.seconds, "sampleRate": self.file_rate })
    }
}

struct Control {
    processing: ProcessingConfig,
    room: RoomConfig,
    compare: bool,
    ir: Option<(Arc<IrSource>, IrInfo)>,
    ir_error: Option<String>,
    chains: Vec<Weak<ChainShared>>,
    spectrum_on: bool,
    spectrum_gen: u64,
    /// The headphone correction to apply (already resolved for the model in use and
    /// switched on), if any.
    hpc: Option<Correction>,
    /// Quick A/B: play without the correction (not saved).
    hpc_compare: bool,
    /// Settings played in place of the stored ones ("Use Soundstage defaults"), while
    /// `processing` and `room` keep following the user's edits.
    overlay: Option<(ProcessingConfig, RoomConfig)>,
}

impl Control {
    fn live(&mut self) -> Vec<Arc<ChainShared>> {
        self.chains.retain(|w| w.strong_count() > 0);
        self.chains.iter().filter_map(|w| w.upgrade()).collect()
    }

    /// The processing and room settings that play: the overlay while one is set, else the
    /// stored ones.
    fn playing(&self) -> (&ProcessingConfig, &RoomConfig) {
        match &self.overlay {
            Some((p, r)) => (p, r),
            None => (&self.processing, &self.room),
        }
    }

    fn params_for(&self, rate: u32) -> FxParams {
        let hpc = if self.hpc_compare {
            None
        } else {
            self.hpc.as_ref()
        };
        let (p, r) = self.playing();
        FxParams::compile_with(p, r, rate as f64, self.ir.is_some(), self.compare, hpc)
    }

    fn publish(&mut self) {
        for c in self.live() {
            c.collect();
            c.params.publish(self.params_for(c.rate));
        }
    }
}

/// The control side of the processing chain, shared by the command thread and every
/// engine session. Cheap to clone.
#[derive(Clone)]
pub struct FxHandle {
    inner: Arc<Mutex<Control>>,
}

impl FxHandle {
    /// Starts from saved settings; loads the saved impulse response file if there is one.
    pub fn new(processing: &ProcessingConfig, room: &RoomConfig) -> FxHandle {
        let mut processing = processing.clone();
        processing.sanitize();
        let mut room = room.clone();
        room.sanitize();
        let (ir, ir_error) = match room.ir_path.as_deref() {
            Some(path) => match crate::dsp::ir::load_wav_file(path) {
                Ok(src) => {
                    let info = info_for(&src, path);
                    (Some((Arc::new(src), info)), None)
                }
                Err(e) => (None, Some(format!("Impulse response not loaded: {}", e))),
            },
            None => (None, None),
        };
        let c = Control {
            processing,
            room,
            compare: false,
            ir,
            ir_error,
            chains: Vec::new(),
            spectrum_on: false,
            spectrum_gen: 0,
            hpc: None,
            hpc_compare: false,
            overlay: None,
        };
        FxHandle {
            inner: Arc::new(Mutex::new(c)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Control> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes the chain for a new engine session at `rate`, with the current settings and
    /// impulse response already in place. Allocates; call it when a session starts, not
    /// from the audio loop.
    pub fn new_chain(&self, rate: u32) -> FxChain {
        let rate = rate.max(8000);
        let fs = rate as f64;
        let mut c = self.lock();
        let params = c.params_for(rate);
        let buf = Arc::new(TripleBuffer::new(params));
        let reader = ParamReader::new(buf.clone()).expect("a new buffer has no reader yet");
        let shared = Arc::new(ChainShared {
            rate,
            params: buf,
            ir_incoming: AtomicPtr::new(std::ptr::null_mut()),
            ir_retired: AtomicPtr::new(std::ptr::null_mut()),
            meters: Meters::default(),
            tap: SpectrumTap::default(),
            spectrum_on: AtomicBool::new(c.spectrum_on),
        });
        let mut room = RoomProc::new(fs);
        if let Some((src, _)) = c.ir.as_ref() {
            room.take_ir(Box::new(IrEngine::new(src, rate)));
        }
        let mut eq = EqProcessor::new(fs);
        eq.set(&params.eq);
        let mut hpc = CorrectionProcessor::new(fs);
        hpc.set(&params.hpc);
        let mut lim = Limiter::new(fs);
        lim.reset(params.lim.lookahead);
        c.chains.push(Arc::downgrade(&shared));
        FxChain {
            shared,
            reader,
            p: params,
            room,
            eq,
            bass: BassManager::default(),
            xfeed: Crossfeed::default(),
            stereo: StereoStage::new(fs),
            hpc,
            agc: LoudnessNormalizer::new(fs),
            comp: Compressor::default(),
            lim,
            safety: SafetyLimiter::new(fs),
            out_meter: LoudnessMeter::new(fs),
        }
    }

    /// Applies new settings to every running chain (values are sanitised first).
    pub fn update(&self, processing: &ProcessingConfig, room: &RoomConfig) {
        let mut c = self.lock();
        c.processing = processing.clone();
        c.processing.sanitize();
        c.room = room.clone();
        c.room.sanitize();
        c.publish();
    }

    /// Sets the headphone correction every running chain applies (None: none). The caller
    /// resolves which model's correction applies and whether it is switched on.
    pub fn set_correction(&self, c: Option<&Correction>) {
        let mut ctl = self.lock();
        let next = c.cloned();
        if ctl.hpc == next {
            return;
        }
        ctl.hpc = next;
        ctl.publish();
    }

    /// Quick A/B for the headphone correction: true plays without it. Not saved.
    pub fn set_correction_compare(&self, on: bool) {
        let mut c = self.lock();
        if c.hpc_compare != on {
            c.hpc_compare = on;
            c.publish();
        }
    }

    pub fn correction_compare(&self) -> bool {
        self.lock().hpc_compare
    }

    /// Whether a correction is being applied right now (set, not comparing, and the
    /// processing chain on).
    #[cfg(test)]
    pub fn correction_active(&self) -> bool {
        let c = self.lock();
        c.hpc.is_some() && !c.hpc_compare && c.playing().0.enabled
    }

    /// Plays `overlay` in place of the stored settings (None: the stored ones again). The
    /// stored settings keep taking `update`s meanwhile, so nothing the user edits is lost,
    /// and a loaded impulse response stays loaded (it plays only if the overlay's room
    /// asks for it).
    pub fn set_overlay(&self, overlay: Option<(ProcessingConfig, RoomConfig)>) {
        let mut c = self.lock();
        let overlay = overlay.map(|(mut p, mut r)| {
            p.sanitize();
            r.sanitize();
            (p, r)
        });
        if c.overlay == overlay {
            return;
        }
        c.overlay = overlay;
        c.publish();
    }

    /// Whether an overlay plays in place of the stored settings.
    pub fn overlaid(&self) -> bool {
        self.lock().overlay.is_some()
    }

    pub fn set_compare(&self, on: bool) {
        let mut c = self.lock();
        c.compare = on;
        c.publish();
    }

    pub fn compare(&self) -> bool {
        self.lock().compare
    }

    /// Reads, checks and prepares an impulse response, and hands it to every running
    /// chain. The settings' `IrPath` is the caller's to update.
    pub fn load_ir(&self, path: &str) -> Result<IrInfo, String> {
        let src = crate::dsp::ir::load_wav_file(path)?;
        let info = info_for(&src, path);
        let src = Arc::new(src);
        let mut c = self.lock();
        for chain in c.live() {
            chain.collect();
            chain.offer_ir(Box::new(IrEngine::new(&src, chain.rate)));
        }
        c.ir = Some((src, info.clone()));
        c.ir_error = None;
        c.publish();
        Ok(info)
    }

    pub fn clear_ir(&self) {
        let mut c = self.lock();
        c.ir = None;
        c.ir_error = None;
        c.publish();
    }

    /// Makes the loaded impulse response the one saved settings name (applying a profile):
    /// loads it if another or none is loaded, clears it for None. If the file cannot be
    /// loaded none stays loaded, so the wrong room never plays.
    pub fn sync_ir(&self, path: Option<&str>) -> Result<(), String> {
        let Some(path) = path else {
            self.clear_ir();
            return Ok(());
        };
        if self.ir_info().is_some_and(|i| i.path == path) {
            return Ok(());
        }
        self.load_ir(path).map(|_| ()).inspect_err(|e| {
            self.clear_ir();
            self.lock().ir_error = Some(format!("Impulse response not loaded: {}", e));
        })
    }

    pub fn ir_info(&self) -> Option<IrInfo> {
        self.lock().ir.as_ref().map(|(_, i)| i.clone())
    }

    pub fn ir_loaded(&self) -> bool {
        self.lock().ir.is_some()
    }

    /// Why the saved impulse response could not be loaded at startup, if it could not.
    pub fn ir_error(&self) -> Option<String> {
        self.lock().ir_error.clone()
    }

    fn newest(&self) -> Option<Arc<ChainShared>> {
        let mut c = self.lock();
        let live = c.live();
        for chain in &live {
            chain.collect();
        }
        live.last().cloned()
    }

    /// Meters of the newest running chain; None when no engine session is running.
    pub fn meters(&self) -> Option<(u32, MeterSnapshot)> {
        self.newest().map(|c| (c.rate, c.meters.take()))
    }

    pub fn spectrum_on(&self) -> bool {
        self.lock().spectrum_on
    }

    /// Starts or stops the ~15 Hz spectrum stream. `sink` receives each frame's JSON
    /// (only frames with new audio are sent).
    pub fn set_spectrum(&self, on: bool, sink: Arc<dyn Fn(Value) + Send + Sync>) {
        let gen = {
            let mut c = self.lock();
            if c.spectrum_on == on {
                return;
            }
            c.spectrum_on = on;
            c.spectrum_gen += 1;
            for chain in c.live() {
                chain.spectrum_on.store(on, Ordering::Relaxed);
            }
            c.spectrum_gen
        };
        if !on {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let _ = std::thread::Builder::new()
            .name("spectrum".into())
            .spawn(move || {
                let mut analyzer: Option<SpectrumAnalyzer> = None;
                let mut last_written = usize::MAX;
                loop {
                    std::thread::sleep(Duration::from_millis(66));
                    let Some(inner) = weak.upgrade() else { break };
                    let handle = FxHandle { inner };
                    {
                        let c = handle.lock();
                        if !c.spectrum_on || c.spectrum_gen != gen {
                            break;
                        }
                    }
                    let Some(chain) = handle.newest() else {
                        continue;
                    };
                    let written = chain.tap.written();
                    if written == last_written || written < super::spectrum::FFT_LEN / 4 {
                        continue; // no new audio: nothing measured to report
                    }
                    last_written = written;
                    if analyzer.as_ref().map(|a| a.rate()) != Some(chain.rate) {
                        analyzer = Some(SpectrumAnalyzer::new(chain.rate));
                    }
                    let Some(a) = analyzer.as_mut() else { continue };
                    let bands = a.analyze_tap(&chain.tap);
                    let meters = meters_json(chain.rate, &chain.meters.take());
                    sink(json!({ "sampleRate": chain.rate, "db": bands, "meters": meters }));
                }
            });
    }
}

fn info_for(src: &IrSource, path: &str) -> IrInfo {
    IrInfo {
        name: src.name.clone(),
        path: path.to_string(),
        channels: src.channels.len(),
        seconds: src.seconds(),
        file_rate: src.rate,
    }
}

fn round1(v: f32) -> f64 {
    (v as f64 * 10.0).round() / 10.0
}

/// Meters as the app sees them. LUFS readings are approximate (BS.1770 K-weighting,
/// 3 s short-term and 400 ms momentary windows, no relative gating).
pub fn meters_json(rate: u32, m: &MeterSnapshot) -> Value {
    json!({
        "compressorGrDb": round1(m.compressor_gr_db),
        "limiterGrDb": round1(m.limiter_gr_db),
        "safetyGrDb": round1(m.safety_gr_db),
        "agcGainDb": round1(m.agc_gain_db),
        "inputLufs": m.input_lufs.map(round1),
        "outputLufs": m.output_lufs.map(round1),
        "outputMomentaryLufs": m.output_momentary_lufs.map(round1),
        "clipEvents": m.clip_events,
        "addedLatencyMs": (1000.0 * m.latency_frames as f64 / rate.max(1) as f64 * 10.0).round() / 10.0,
    })
}

#[cfg(test)]
pub(crate) mod alloc_probe {
    //! Counts heap operations per thread, to prove `FxChain::process` allocates nothing.
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static OPS: Cell<u64> = const { Cell::new(0) };
    }

    fn bump() {
        let _ = OPS.try_with(|c| c.set(c.get() + 1));
    }

    pub struct FxCountingAlloc;

    unsafe impl GlobalAlloc for FxCountingAlloc {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            bump();
            System.alloc(l)
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            bump();
            System.alloc_zeroed(l)
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            bump();
            System.dealloc(p, l)
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            bump();
            System.realloc(p, l, n)
        }
    }

    #[global_allocator]
    static FX_TEST_ALLOC: FxCountingAlloc = FxCountingAlloc;

    /// Heap operations made by this thread so far.
    pub fn ops() -> u64 {
        OPS.with(|c| c.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::fx::biquad::FilterKind;
    use crate::dsp::fx::eq::EqBand;
    use crate::dsp::Rng;

    fn noise(n: usize, amp: f64, seed: u64) -> Vec<f32> {
        let mut rng = Rng::new(seed);
        (0..2 * n).map(|_| (rng.signed() * amp) as f32).collect()
    }

    fn everything_on() -> (ProcessingConfig, RoomConfig) {
        let mut p = ProcessingConfig::default();
        p.eq.enabled = true;
        p.eq.bands = vec![
            EqBand::new(FilterKind::LowShelf, 100.0, 4.0, 0.7),
            EqBand::new(FilterKind::Peaking, 3000.0, -3.0, 2.0),
            EqBand::new(FilterKind::HighShelf, 9000.0, 2.0, 0.7),
        ];
        p.bass.enabled = true;
        p.crossfeed.enabled = true;
        p.width_percent = 130.0;
        p.balance = 10.0;
        p.loudness.enabled = true;
        p.compressor.enabled = true;
        p.limiter.enabled = true;
        let mut r = RoomConfig::default();
        r.apply_preset("Living room").unwrap();
        (p, r)
    }

    #[test]
    fn overlay_plays_in_place_of_the_stored_settings() {
        let (p, r) = everything_on();
        let h = FxHandle::new(&p, &r);
        let stored = || h.lock().params_for(48000);
        let mine = stored();
        let plain = FxParams::compile(
            &ProcessingConfig::default(),
            &RoomConfig::default(),
            48000.0,
            false,
            false,
        );
        assert_ne!(mine, plain);
        h.set_overlay(Some((ProcessingConfig::default(), RoomConfig::default())));
        assert!(h.overlaid());
        assert_eq!(stored(), plain, "the overlay plays");
        // edits made meanwhile are kept, not played
        let mut p2 = p.clone();
        p2.width_percent = 70.0;
        h.update(&p2, &r);
        assert_eq!(stored(), plain);
        assert_eq!(
            h.lock().processing,
            p2,
            "the stored settings follow the edit"
        );
        h.set_overlay(None);
        assert!(!h.overlaid());
        let back = stored();
        assert_eq!(
            back,
            FxParams::compile(&p2, &r, 48000.0, false, false),
            "the user's settings, edit included, play again"
        );
    }

    #[test]
    fn sync_ir_follows_the_saved_path() {
        let a = temp_wav("sync-a.wav", 0.1, false);
        let b = temp_wav("sync-b.wav", 0.1, false);
        let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
        let h = FxHandle::new(&ProcessingConfig::default(), &RoomConfig::default());
        let loaded = || h.ir_info().map(|i| i.path);
        h.sync_ir(Some(a)).unwrap();
        assert_eq!(loaded().as_deref(), Some(a));
        h.sync_ir(Some(b)).unwrap();
        assert_eq!(loaded().as_deref(), Some(b));
        assert!(h.sync_ir(Some("/no/such/file.wav")).is_err());
        assert!(
            loaded().is_none() && h.ir_error().is_some(),
            "a missing file must not leave the old room playing"
        );
        h.sync_ir(Some(a)).unwrap();
        assert!(h.ir_error().is_none());
        h.sync_ir(None).unwrap();
        assert!(loaded().is_none());
    }

    fn temp_wav(name: &str, secs: f64, stereo: bool) -> std::path::PathBuf {
        let mut rng = Rng::new(21);
        let n = (secs * 44100.0) as usize;
        let ch: Vec<f64> = (0..n)
            .map(|i| rng.signed() * 0.5 * (-(i as f64) / (n as f64 / 6.0)).exp())
            .collect();
        let mut chans = vec![ch];
        if stereo {
            let right: Vec<f64> = chans[0].iter().map(|v| -v).collect();
            chans.push(right);
        }
        let bytes = crate::dsp::ir::tests::wav(3, 32, 44100, &chans);
        let dir = std::env::temp_dir().join(format!("ss-fx-chain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn bypass_is_bit_exact() {
        let p = ProcessingConfig {
            enabled: false,
            ..Default::default()
        };
        let (mut on, room) = everything_on();
        on.enabled = false;
        for cfg in [p, on] {
            let h = FxHandle::new(&cfg, &room);
            let mut chain = h.new_chain(48000);
            let input = noise(4096, 3.0, 1);
            let mut buf = input.clone();
            chain.process(&mut buf, 4096);
            assert_eq!(buf, input);
        }
    }

    #[test]
    fn updates_reach_running_chains() {
        let h = FxHandle::new(&ProcessingConfig::default(), &RoomConfig::default());
        let mut a = h.new_chain(48000);
        let mut b = h.new_chain(44100);
        let p = ProcessingConfig {
            mono: true,
            ..Default::default()
        };
        h.update(&p, &RoomConfig::default());
        for chain in [&mut a, &mut b] {
            let mut buf = noise(4800, 0.3, 2);
            for _ in 0..5 {
                chain.process(&mut buf, 4800); // smoothing settles
                buf = noise(4800, 0.3, 3);
            }
            chain.process(&mut buf, 4800);
            for i in 0..4800 {
                assert!((buf[2 * i] - buf[2 * i + 1]).abs() < 1e-6);
            }
        }
        drop(a);
        // a dead chain is forgotten; meters come from the live one
        let (rate, m) = h.meters().unwrap();
        assert_eq!(rate, 44100);
        assert!(m.frames > 0);
        drop(b);
        assert!(h.meters().is_none());
    }

    #[test]
    fn everything_on_stays_finite_and_under_ceilings() {
        let (p, r) = everything_on();
        let h = FxHandle::new(&p, &r);
        let mut chain = h.new_chain(48000);
        let ceiling = crate::dsp::fx::dynamics::db_to_lin(p.limiter.ceiling_db) as f32;
        for k in 0..50 {
            let amp = if k % 10 < 5 { 0.05 } else { 4.0 };
            let mut buf = noise(1024, amp, k);
            chain.process(&mut buf, 1024);
            assert!(buf.iter().all(|v| v.is_finite()));
            let peak = buf.iter().fold(0f32, |a, v| a.max(v.abs()));
            assert!(peak <= ceiling, "{} > {}", peak, ceiling);
        }
        let (_, m) = h.meters().unwrap();
        assert!(m.limiter_gr_db > 3.0 || m.compressor_gr_db > 3.0);
        assert!(m.output_lufs.is_some());
        assert!(m.latency_frames > 0);
    }

    /// Runs half a second of audio so new settings and impulse responses are picked up
    /// (a room switched off keeps its delay until it has faded out), then returns the
    /// chain's delay and what its meters report.
    fn settled_latency(chain: &mut FxChain) -> (usize, u32) {
        for k in 0..48 {
            let mut buf = noise(512, 0.1, 300 + k);
            chain.process(&mut buf, 512);
        }
        (
            chain.latency_frames(),
            chain.shared.meters.take().latency_frames,
        )
    }

    #[test]
    fn latency_follows_the_limiter_settings() {
        let mut p = ProcessingConfig::default();
        let r = RoomConfig::default();
        let h = FxHandle::new(&p, &r);
        let mut c48 = h.new_chain(48000);
        let mut c44 = h.new_chain(44100);
        assert_eq!(
            settled_latency(&mut c48),
            (0, 0),
            "nothing with look-ahead is on"
        );
        // look-ahead rounded to whole samples, plus the true-peak interpolator's 8
        for (ms, want48, want44) in [
            (0.5, 24 + 8, 22 + 8),
            (2.0, 96 + 8, 88 + 8),
            (4.0, 192 + 8, 176 + 8),
            (5.0, 240 + 8, 221 + 8),
        ] {
            p.limiter.enabled = true;
            p.limiter.lookahead_ms = ms;
            h.update(&p, &r);
            assert_eq!(
                settled_latency(&mut c48),
                (want48, want48 as u32),
                "{} ms at 48 kHz",
                ms
            );
            assert_eq!(settled_latency(&mut c44).0, want44, "{} ms at 44.1 kHz", ms);
        }
        // the rest of the chain is zero-latency, whatever is on
        let (mut all, _) = everything_on();
        all.limiter.lookahead_ms = 2.0;
        h.update(&all, &r);
        assert_eq!(settled_latency(&mut c48).0, 104);
        all.limiter.enabled = false;
        h.update(&all, &r);
        assert_eq!(settled_latency(&mut c48).0, 0);
        // the chain switched off adds nothing, limiter or not
        all.limiter.enabled = true;
        all.enabled = false;
        h.update(&all, &r);
        assert_eq!(settled_latency(&mut c48), (0, 0));
    }

    #[test]
    fn latency_follows_the_impulse_response_block() {
        let mut p = ProcessingConfig::default();
        p.limiter.lookahead_ms = 2.0;
        let mut r = RoomConfig::default();
        let h = FxHandle::new(&p, &r);
        let mut chain = h.new_chain(48000);
        // longer responses use longer blocks (ir::block_for): one block of delay
        for (secs, block) in [(0.5, 256), (2.0, 512), (4.0, 1024)] {
            let path = temp_wav(&format!("lat-{}.wav", secs), secs, true);
            h.load_ir(path.to_str().unwrap()).unwrap();
            r.ir_enabled = false;
            h.update(&p, &r);
            assert_eq!(
                settled_latency(&mut chain).0,
                0,
                "{} s loaded but off",
                secs
            );
            r.ir_enabled = true;
            r.ir_path = Some(path.to_str().unwrap().to_string());
            h.update(&p, &r);
            assert_eq!(settled_latency(&mut chain).0, block, "{} s response", secs);
            p.limiter.enabled = true;
            h.update(&p, &r);
            assert_eq!(
                settled_latency(&mut chain),
                (block + 104, (block + 104) as u32),
                "{} s response and limiter",
                secs
            );
            p.limiter.enabled = false;
            let _ = std::fs::remove_file(path);
        }
        h.clear_ir();
        h.update(&p, &r);
        assert_eq!(settled_latency(&mut chain).0, 0);
    }

    #[test]
    fn impulse_response_hand_over_and_release() {
        let path = temp_wav("room.wav", 0.5, true);
        let (mut p, mut r) = everything_on();
        p.loudness.enabled = false;
        p.compressor.enabled = false;
        p.limiter.enabled = false;
        let h = FxHandle::new(&p, &r);
        let mut chain = h.new_chain(48000);
        let info = h.load_ir(path.to_str().unwrap()).unwrap();
        assert_eq!((info.channels, info.file_rate), (2, 44100));
        r.ir_enabled = true;
        r.ir_path = Some(path.to_str().unwrap().to_string());
        h.update(&p, &r);
        let mut energy = 0.0;
        for k in 0..40 {
            let mut buf = noise(512, 0.1, 100 + k);
            chain.process(&mut buf, 512);
            energy += buf.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        }
        assert!(energy.is_finite() && energy > 0.0);
        assert_eq!(chain.room.latency(), 256);
        // a second load replaces the first; the old engine comes back to be freed
        h.load_ir(path.to_str().unwrap()).unwrap();
        for k in 0..40 {
            let mut buf = noise(512, 0.1, 200 + k);
            chain.process(&mut buf, 512);
        }
        let _ = h.meters(); // collects retired engines
        assert!(chain.shared.ir_retired.load(Ordering::Acquire).is_null());
        assert!(chain.shared.ir_incoming.load(Ordering::Acquire).is_null());
        // a new session gets the response straight away
        let chain2 = h.new_chain(96000);
        assert!(!chain2.room.can_take_ir());
        assert!(h.load_ir("/no/such/file.wav").is_err());
        assert!(h.ir_loaded());
        h.clear_ir();
        assert!(!h.ir_loaded());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn process_does_not_allocate() {
        let path = temp_wav("alloc.wav", 0.3, false);
        let (p, mut r) = everything_on();
        let h = FxHandle::new(&p, &r);
        let mut chain = h.new_chain(48000);
        h.load_ir(path.to_str().unwrap()).unwrap();
        let blocks: Vec<Vec<f32>> = (0..8)
            .map(|k| noise(16384, if k % 2 == 0 { 0.2 } else { 3.0 }, k))
            .collect();
        let sizes = [1usize, 64, 441, 480, 1024, 4096, 16384, 7];
        let mut ops = 0;
        let mut p2 = p.clone();
        let tap = h.clone();
        tap.set_spectrum(true, Arc::new(|_| {}));
        let graphic = crate::dsp::fx::correction::parse(
            &crate::dsp::fx::correction::tests::graphic_text(|f| (f / 1000.0).log2().sin() * 3.0),
            "g",
        )
        .unwrap();
        let parametric =
            crate::dsp::fx::correction::parse(crate::dsp::fx::correction::tests::PARAMETRIC, "p")
                .unwrap();
        for round in 0..48 {
            // control-side changes between blocks (these may allocate; they are not counted)
            match round {
                4 => h.set_correction(Some(&parametric)),
                12 => h.set_correction(Some(&graphic)),
                20 => h.set_correction_compare(true),
                22 => h.set_correction_compare(false),
                36 => h.set_correction(None),
                8 => {
                    r.ir_enabled = true;
                    h.update(&p2, &r);
                }
                16 => {
                    r.apply_preset("Concert hall").unwrap();
                    r.ir_enabled = false;
                    h.update(&p2, &r);
                }
                24 => {
                    p2.eq.bands[0].gain_db = -6.0;
                    p2.limiter.lookahead_ms = 4.0;
                    h.update(&p2, &r);
                    h.set_compare(true);
                }
                32 => {
                    p2.enabled = false;
                    h.update(&p2, &r);
                }
                40 => {
                    p2.enabled = true;
                    r.apply_preset("Neutral").unwrap();
                    h.update(&p2, &r);
                }
                _ => {}
            }
            let n = sizes[round % sizes.len()];
            let mut buf = blocks[round % blocks.len()][..2 * n].to_vec();
            let before = alloc_probe::ops();
            chain.process(&mut buf, n);
            ops += alloc_probe::ops() - before;
        }
        tap.set_spectrum(false, Arc::new(|_| {}));
        assert_eq!(ops, 0, "process made {} heap operations", ops);
        let _ = std::fs::remove_file(path);
    }

    /// Steady-state gain of a sine through the chain, dB (the first half second settles
    /// the crossfade).
    fn sine_gain_db(chain: &mut FxChain, freq: f64) -> f64 {
        let fs = 48000.0;
        let n = 24000;
        let mut t = 0usize;
        let mut out_e = 0.0;
        let mut in_e = 0.0;
        for k in 0..4 {
            let mut buf = vec![0f32; 2 * n];
            for i in 0..n {
                let v = (0.1 * (2.0 * std::f64::consts::PI * freq * t as f64 / fs).sin()) as f32;
                t += 1;
                buf[2 * i] = v;
                buf[2 * i + 1] = v;
            }
            let input = buf.clone();
            chain.process(&mut buf, n);
            if k >= 2 {
                in_e += input.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
                out_e += buf.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
            }
        }
        10.0 * (out_e / in_e).log10()
    }

    #[test]
    fn headphone_correction_runs_in_the_chain() {
        use crate::dsp::fx::correction::parse;
        let p = ProcessingConfig::default();
        let r = RoomConfig::default();
        let h = FxHandle::new(&p, &r);
        let mut chain = h.new_chain(48000);
        let c = parse("Preamp: -2 dB\nFilter 1: ON PK Fc 1000 Hz Gain -6 dB Q 4\nFilter 2: ON PK Fc 5000 Hz Gain 3 dB Q 4", "x").unwrap();
        assert!(
            (sine_gain_db(&mut chain, 1000.0)).abs() < 0.01,
            "nothing applied yet"
        );
        h.set_correction(Some(&c));
        assert!(h.correction_active());
        // the stage's preamp is -3 dB (the file's -2 dB is not enough for its 3 dB boost)
        let at1k = sine_gain_db(&mut chain, 1000.0);
        let at5k = sine_gain_db(&mut chain, 5000.0);
        assert!((at1k - (-6.0 - 3.0)).abs() < 0.1, "1 kHz: {}", at1k);
        assert!((at5k - (3.0 - 3.0)).abs() < 0.1, "5 kHz: {}", at5k);
        // no delay: the reported latency stays zero
        assert_eq!(settled_latency(&mut chain), (0, 0));
        // compare plays without it; turning compare off brings it back
        h.set_correction_compare(true);
        assert!(!h.correction_active() && h.correction_compare());
        assert!(sine_gain_db(&mut chain, 1000.0).abs() < 0.01);
        h.set_correction_compare(false);
        assert!((sine_gain_db(&mut chain, 1000.0) - at1k).abs() < 0.01);
        // the Soundstage EQ and the correction both apply
        let mut p2 = p.clone();
        p2.eq.enabled = true;
        p2.eq.auto_preamp = false;
        p2.eq.bands = vec![EqBand::new(FilterKind::Peaking, 1000.0, 4.0, 4.0)];
        h.update(&p2, &r);
        assert!((sine_gain_db(&mut chain, 1000.0) - (at1k + 4.0)).abs() < 0.1);
        // the processing chain switched off bypasses everything, correction included
        let mut off = p2.clone();
        off.enabled = false;
        h.update(&off, &r);
        assert!(!h.correction_active());
        let input = noise(4096, 0.5, 9);
        let mut buf = input.clone();
        chain.process(&mut buf, 4096);
        assert_eq!(buf, input);
        // removed: back to bit for bit with the default chain
        h.update(&p, &r);
        h.set_correction(None);
        for _ in 0..4 {
            let mut b = noise(4800, 0.1, 3);
            chain.process(&mut b, 4800);
        }
        let input = noise(4096, 0.1, 10);
        let mut buf = input.clone();
        chain.process(&mut buf, 4096);
        assert_eq!(buf, input);
    }

    #[test]
    fn spectrum_stream_reports_measured_bands() {
        let h = FxHandle::new(&ProcessingConfig::default(), &RoomConfig::default());
        let frames: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = frames.clone();
        h.set_spectrum(true, Arc::new(move |v| sink.lock().unwrap().push(v)));
        // no running chain: nothing is sent
        std::thread::sleep(Duration::from_millis(200));
        assert!(frames.lock().unwrap().is_empty());
        let mut chain = h.new_chain(48000);
        let mut t = 0usize;
        for _ in 0..30 {
            let mut buf = vec![0f32; 2 * 4800];
            for i in 0..4800 {
                let v =
                    (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * t as f64 / 48000.0).sin()) as f32;
                t += 1;
                buf[2 * i] = v;
                buf[2 * i + 1] = v;
            }
            chain.process(&mut buf, 4800);
            std::thread::sleep(Duration::from_millis(20));
        }
        h.set_spectrum(false, Arc::new(|_| {}));
        let got = frames.lock().unwrap().clone();
        assert!(!got.is_empty());
        let last = got.last().unwrap();
        let db: Vec<f64> = last["db"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(db.len(), crate::dsp::fx::spectrum::BANDS);
        let top = db.iter().cloned().fold(f64::MIN, f64::max);
        assert!((top - (-6.0)).abs() < 1.6, "{}", top); // 0.5 amplitude = -6 dB
        assert!(last["meters"]["outputLufs"].is_number());
    }

    /// CPU cost of the chain at 48 kHz (printed; see docs/dsp-and-room.md).
    #[test]
    fn chain_cpu_at_48k() {
        if cfg!(debug_assertions) {
            return; // only meaningful in release builds
        }
        let path = temp_wav("cpu.wav", 2.0, true);
        let secs = 10.0;
        let n = 480;
        let input = noise(n, 0.3, 9);
        let mut report = Vec::new();
        for case in [
            "safety limiter only (default)",
            "all stages, modelled room",
            "all stages, 2 s stereo impulse response",
        ] {
            let (mut p, mut r) = everything_on();
            if case.starts_with("safety") {
                p = ProcessingConfig::default();
                r = RoomConfig::default();
            }
            let h = FxHandle::new(&p, &r);
            let mut chain = h.new_chain(48000);
            if case.contains("impulse") {
                h.load_ir(path.to_str().unwrap()).unwrap();
                r.ir_enabled = true;
                h.update(&p, &r);
            }
            let blocks = (secs * 48000.0 / n as f64) as usize;
            let start = std::time::Instant::now();
            let mut buf = input.clone();
            for _ in 0..blocks {
                buf.copy_from_slice(&input);
                chain.process(&mut buf, n);
            }
            let used = start.elapsed().as_secs_f64();
            let pct = 100.0 * used / secs;
            println!("fx chain CPU at 48 kHz, {}: {:.2}% of one core", case, pct);
            report.push(pct);
        }
        assert!(report.iter().all(|p| *p < 50.0));
        let _ = std::fs::remove_file(path);
    }
}
