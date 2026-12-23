//! Extra spatialised sources: apps captured on their own (process loopback, see
//! process_loopback.rs) and played at a position of their own on top of the main mix.
//!
//! Data flow, per source slot:
//!   capture thread --(StereoFifo: lock-free, bounded, single producer)--> DSP thread
//! The DSP thread owns a `SourceBank` built when the audio session starts: one measured
//! renderer (`HrtfBinaural`, the same machinery as the main mix) per slot, fed through a
//! two-speaker (FL/FR) layout whose positions the control thread moves by publishing a
//! layout to the slot's own `RenderSettings` (the renderer's existing lock-free mailbox).
//!
//! Real-time rules: after the bank is built nothing on the DSP side allocates, locks, logs
//! or does I/O. The FIFO never blocks: a full FIFO drops the newest frames (counted), an
//! empty one plays silence (counted) and waits for a short pre-roll before playing again.
//! The capture clock and the session clock are not locked together, so a FIFO that fills
//! beyond `MAX_FILL_MS` is trimmed back to the pre-roll (counted as skipped frames).

use crate::dsp::hrtf::HrtfBinaural;
use crate::dsp::layouts::{SpatialConfig, SpeakerConfig};
use crate::dsp::{HeadProvider, RenderSettings, Renderer, SpeakerLayout};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

/// How many apps can be spatialised separately at once.
pub const MAX_SOURCES: usize = 4;
/// FIFO capacity in frames (a power of two): 680 ms at 48 kHz, 170 ms at 192 kHz.
pub const FIFO_FRAMES: usize = 32768;
/// Audio the DSP thread waits for before it starts (or restarts) playing a source.
pub const PREROLL_MS: f64 = 20.0;
/// More than this queued means the two clocks drifted; the excess is skipped.
pub const MAX_FILL_MS: f64 = 120.0;
/// Frames the bank renders at a time (its scratch size).
const CHUNK: usize = 1024;

/// A bounded single-producer, single-consumer queue of interleaved stereo frames.
/// The producer only moves `write`, the consumer only moves `read`; both are monotonic
/// frame counters (wrapping), so no lock is ever needed.
pub struct StereoFifo {
    buf: Box<[UnsafeCell<f32>]>,
    write: AtomicUsize,
    read: AtomicUsize,
    /// Set by the control thread when a new capture takes the slot over: the consumer
    /// drops whatever is queued at its next read.
    flush: AtomicBool,
    pub overflow_frames: AtomicU64,
    pub underruns: AtomicU64,
    pub skipped_frames: AtomicU64,
    pub written_frames: AtomicU64,
}

// SAFETY: each sample is written by the single producer before `write` is published
// (Release) and read by the single consumer only below the published `write` (Acquire);
// the producer never writes into frames the consumer has not released by moving `read`.
unsafe impl Sync for StereoFifo {}
unsafe impl Send for StereoFifo {}

impl StereoFifo {
    pub fn new(frames: usize) -> StereoFifo {
        let frames = frames.max(2).next_power_of_two();
        StereoFifo {
            buf: (0..frames * 2).map(|_| UnsafeCell::new(0.0)).collect(),
            write: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            flush: AtomicBool::new(false),
            overflow_frames: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            skipped_frames: AtomicU64::new(0),
            written_frames: AtomicU64::new(0),
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len() / 2
    }

    /// Frames queued now.
    pub fn len(&self) -> usize {
        self.write
            .load(Ordering::Acquire)
            .wrapping_sub(self.read.load(Ordering::Acquire))
            .min(self.capacity())
    }

    /// Producer side. Copies up to `frames` frames of interleaved stereo (`None` writes
    /// silence); what does not fit is dropped and counted. Real-time safe.
    pub fn push(&self, stereo: Option<&[f32]>, frames: usize) -> usize {
        let cap = self.capacity();
        let w = self.write.load(Ordering::Relaxed);
        let r = self.read.load(Ordering::Acquire);
        let free = cap - w.wrapping_sub(r).min(cap);
        let n = frames.min(free);
        if let Some(src) = stereo {
            let n = n.min(src.len() / 2);
            for f in 0..n {
                let i = (w.wrapping_add(f) & (cap - 1)) * 2;
                // SAFETY: frames [w, w + free) belong to the producer (see the Sync note).
                unsafe {
                    *self.buf[i].get() = src[f * 2];
                    *self.buf[i + 1].get() = src[f * 2 + 1];
                }
            }
        } else {
            for f in 0..n {
                let i = (w.wrapping_add(f) & (cap - 1)) * 2;
                // SAFETY: as above.
                unsafe {
                    *self.buf[i].get() = 0.0;
                    *self.buf[i + 1].get() = 0.0;
                }
            }
        }
        self.write.store(w.wrapping_add(n), Ordering::Release);
        if frames > n {
            self.overflow_frames
                .fetch_add((frames - n) as u64, Ordering::Relaxed);
        }
        self.written_frames.fetch_add(n as u64, Ordering::Relaxed);
        n
    }

    /// Consumer side: drops `frames` queued frames (or all of them). Real-time safe.
    fn skip(&self, frames: usize) -> usize {
        let r = self.read.load(Ordering::Relaxed);
        let avail = self
            .write
            .load(Ordering::Acquire)
            .wrapping_sub(r)
            .min(self.capacity());
        let n = frames.min(avail);
        self.read.store(r.wrapping_add(n), Ordering::Release);
        n
    }

    /// Consumer side: copies up to `frames` frames into `dst` (interleaved stereo) and
    /// returns how many were there. Real-time safe.
    fn pop(&self, dst: &mut [f32], frames: usize) -> usize {
        let cap = self.capacity();
        let r = self.read.load(Ordering::Relaxed);
        let avail = self.write.load(Ordering::Acquire).wrapping_sub(r).min(cap);
        let n = frames.min(avail).min(dst.len() / 2);
        for f in 0..n {
            let i = (r.wrapping_add(f) & (cap - 1)) * 2;
            // SAFETY: frames [r, r + avail) were published by the producer.
            unsafe {
                dst[f * 2] = *self.buf[i].get();
                dst[f * 2 + 1] = *self.buf[i + 1].get();
            }
        }
        self.read.store(r.wrapping_add(n), Ordering::Release);
        n
    }

    /// Control side: asks the consumer to drop what is queued (a new capture starts).
    pub fn request_flush(&self) {
        self.flush.store(true, Ordering::Release);
    }
}

/// The consumer's playback state for one FIFO: waits for a pre-roll, trims drift.
#[derive(Clone, Copy, Debug)]
pub struct Reader {
    primed: bool,
    preroll: usize,
    max_fill: usize,
}

impl Reader {
    pub fn new(sample_rate: u32) -> Reader {
        let sr = sample_rate.max(1) as f64;
        Reader {
            primed: false,
            preroll: (sr * PREROLL_MS / 1000.0) as usize,
            max_fill: (sr * MAX_FILL_MS / 1000.0) as usize,
        }
    }

    /// Fills `dst` with `frames` frames: queued audio, then silence for whatever is
    /// missing. Returns the frames of real audio. Real-time safe.
    pub fn read(&mut self, fifo: &StereoFifo, dst: &mut [f32], frames: usize) -> usize {
        let frames = frames.min(dst.len() / 2);
        if fifo.flush.swap(false, Ordering::AcqRel) {
            fifo.skip(usize::MAX);
            self.primed = false;
        }
        let queued = fifo.len();
        if !self.primed {
            if queued < self.preroll.max(1) {
                dst[..frames * 2].fill(0.0);
                return 0;
            }
            self.primed = true;
        }
        if queued > self.max_fill {
            let n = fifo.skip(queued - self.preroll);
            fifo.skipped_frames.fetch_add(n as u64, Ordering::Relaxed);
        }
        let got = fifo.pop(dst, frames);
        if got < frames {
            dst[got * 2..frames * 2].fill(0.0);
            fifo.underruns.fetch_add(1, Ordering::Relaxed);
            self.primed = false;
        }
        got
    }
}

/// One source slot: its FIFO, its own renderer settings (position, level, room) and what
/// the capture reports.
pub struct SourceSlot {
    pub fifo: StereoFifo,
    /// The slot's renderer reads its layout from here (see `place`).
    pub settings: Arc<RenderSettings>,
    /// Mix this slot (set by the control thread while a capture owns it).
    enabled: AtomicBool,
    /// The sample rate the running capture delivers (0: none).
    capture_rate: AtomicU32,
    /// Peaks since the control thread last read them, 0..1: what was captured and what
    /// the slot added to the mix. Measured.
    peak_in: AtomicU32,
    peak_out: AtomicU32,
}

impl Default for SourceSlot {
    fn default() -> Self {
        SourceSlot {
            fifo: StereoFifo::new(FIFO_FRAMES),
            settings: Arc::new(RenderSettings::with_room(0.0)),
            enabled: AtomicBool::new(false),
            capture_rate: AtomicU32::new(0),
            peak_in: AtomicU32::new(0),
            peak_out: AtomicU32::new(0),
        }
    }
}

fn peak_max(a: &AtomicU32, v: f32) {
    // One writer per peak, so a plain read-modify-write is enough.
    if v > f32::from_bits(a.load(Ordering::Relaxed)) {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// Where a separately spatialised app plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SourcePlace {
    pub azimuth: f64,
    pub elevation: f64,
    pub distance: f64,
    pub gain_db: f64,
    /// Degrees between the left and right virtual speakers.
    pub width: f64,
    pub mute: bool,
}

/// The two-speaker layout that puts a stereo app at `p`.
pub fn place_config(p: &SourcePlace) -> SpatialConfig {
    let half = super::config::clamp_width(p.width) / 2.0;
    let speaker = |channel: &str, az: f64| SpeakerConfig {
        channel: channel.into(),
        azimuth: az,
        elevation: p.elevation,
        distance: p.distance,
        gain_db: p.gain_db,
        mute: p.mute,
        solo: false,
    };
    let c = SpatialConfig {
        preset: "Custom".into(),
        speakers: vec![
            speaker("FL", p.azimuth - half),
            speaker("FR", p.azimuth + half),
        ],
        ..Default::default()
    };
    // Only clamps and wraps: both channel names are valid.
    c.clone().validated().unwrap_or(c)
}

impl SourceSlot {
    /// Control side: moves the source (taken by the renderer at its next block).
    pub fn place(&self, p: &SourcePlace) {
        self.settings
            .spatial
            .publish_layout(place_config(p).resolve());
    }
    /// Control side: the room amount and tone match follow the main mix's.
    pub fn follow(&self, main: &RenderSettings) {
        self.settings.set_room(main.room());
        self.settings.set_match_direct(main.match_direct());
    }
    /// Control side: a capture at `rate` owns the slot from now on (0 releases it).
    pub fn attach(&self, rate: u32) {
        self.fifo.request_flush();
        self.capture_rate.store(rate, Ordering::Release);
        self.enabled.store(rate > 0, Ordering::Release);
    }
    pub fn capture_rate(&self) -> u32 {
        self.capture_rate.load(Ordering::Acquire)
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }
    /// Capture side: notes a captured block's peak. Real-time safe.
    pub fn note_captured(&self, peak: f32) {
        peak_max(&self.peak_in, peak);
    }
    /// Control side: (captured peak, mixed peak) since the last call.
    pub fn take_peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.peak_in.swap(0, Ordering::Relaxed)),
            f32::from_bits(self.peak_out.swap(0, Ordering::Relaxed)),
        )
    }
}

/// All source slots, shared by the control thread, the capture threads and the DSP
/// thread. Created once with the engine.
pub struct AppSources {
    pub slots: Vec<SourceSlot>,
    /// The sample rate of the running session's bank (0: no session can take sources).
    session_rate: AtomicU32,
    /// Some app is set to be spatialised separately: sessions starting now build a bank.
    /// Without it a session runs exactly as before, with no bank at all.
    wanted: AtomicBool,
}

impl Default for AppSources {
    fn default() -> Self {
        AppSources {
            slots: (0..MAX_SOURCES).map(|_| SourceSlot::default()).collect(),
            session_rate: AtomicU32::new(0),
            wanted: AtomicBool::new(false),
        }
    }
}

impl AppSources {
    pub fn wanted(&self) -> bool {
        self.wanted.load(Ordering::Acquire)
    }
    pub fn set_wanted(&self, on: bool) {
        self.wanted.store(on, Ordering::Release);
    }
    /// The rate captures must deliver to be heard, or 0 when no session can mix them.
    pub fn session_rate(&self) -> u32 {
        self.session_rate.load(Ordering::Acquire)
    }
    pub fn set_session_rate(&self, rate: u32) {
        self.session_rate.store(rate, Ordering::Release);
    }
}

/// A head that follows the main renderer: the angles it last used, read without side
/// effects (calling the pose's own `get_pose` again would advance its smoothing twice).
pub struct FollowHead(pub Arc<crate::pose::HeadPose>);

impl HeadProvider for FollowHead {
    fn get_pose(&self, _dt: f64) -> (f64, f64, f64) {
        self.0.snapshot()
    }
}

/// The DSP thread's side: one measured renderer per slot, built when the session starts.
pub struct SourceBank {
    sources: Arc<AppSources>,
    rate: u32,
    renderers: Vec<HrtfBinaural>,
    readers: Vec<Reader>,
    input: Vec<f32>,
    rendered: Vec<f32>,
}

impl SourceBank {
    /// Builds the renderers (allocates; not on the audio thread) and opens the sources to
    /// captures at `rate`. Fails if the ear profile cannot be loaded at this rate.
    pub fn build(
        sources: Arc<AppSources>,
        rate: u32,
        profile: &str,
        head: Arc<dyn HeadProvider>,
    ) -> Result<SourceBank, String> {
        let layout = SpeakerLayout::from_mask(2, 0x3);
        let mut renderers = Vec::with_capacity(MAX_SOURCES);
        for slot in &sources.slots {
            renderers.push(HrtfBinaural::with_profile(
                profile,
                rate,
                layout.clone(),
                head.clone(),
                slot.settings.clone(),
            )?);
        }
        sources.set_session_rate(rate);
        Ok(SourceBank {
            sources,
            rate,
            renderers,
            readers: vec![Reader::new(rate); MAX_SOURCES],
            input: vec![0.0; CHUNK * 2],
            rendered: vec![0.0; CHUNK * 2],
        })
    }

    /// Adds every enabled source to `out` (interleaved stereo, `frames` frames). With
    /// `bypass` (the direct comparison) a source is added as plain stereo. Real-time safe;
    /// with no source enabled it only reads one flag per slot.
    pub fn mix(&mut self, out: &mut [f32], frames: usize, bypass: bool) {
        let frames = frames.min(out.len() / 2);
        for i in 0..self.renderers.len() {
            let slot = &self.sources.slots[i];
            if !slot.is_enabled() || slot.capture_rate() != self.rate {
                continue;
            }
            let mut peak = 0f32;
            let mut done = 0;
            while done < frames {
                let n = (frames - done).min(CHUNK);
                self.readers[i].read(&slot.fifo, &mut self.input, n);
                let src: &[f32] = if bypass {
                    &self.input[..n * 2]
                } else {
                    self.renderers[i].process(&self.input[..n * 2], n, &mut self.rendered[..n * 2]);
                    &self.rendered[..n * 2]
                };
                for (o, s) in out[done * 2..(done + n) * 2].iter_mut().zip(src) {
                    *o += *s;
                    peak = peak.max(s.abs());
                }
                done += n;
            }
            peak_max(&slot.peak_out, peak);
        }
    }
}

impl Drop for SourceBank {
    fn drop(&mut self) {
        // Captures keep running but nothing mixes them until the next session's bank.
        self.sources.set_session_rate(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::FixedHead;

    #[test]
    fn fifo_keeps_order_and_counts_overflow() {
        let f = StereoFifo::new(8);
        assert_eq!(f.capacity(), 8);
        let data: Vec<f32> = (0..20).map(|i| i as f32).collect();
        assert_eq!(f.push(Some(&data), 10), 8, "only what fits is written");
        assert_eq!(f.overflow_frames.load(Ordering::Relaxed), 2);
        let mut out = vec![0f32; 6];
        assert_eq!(f.pop(&mut out, 3), 3);
        assert_eq!(out, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        // Wraps around the end of the buffer.
        assert_eq!(f.push(Some(&data[..6]), 3), 3);
        let mut rest = vec![0f32; 16];
        assert_eq!(f.pop(&mut rest, 8), 8);
        assert_eq!(
            &rest[..10],
            &[6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0]
        );
        assert_eq!(&rest[10..], &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(f.len(), 0);
        f.push(None, 2);
        assert_eq!(f.len(), 2);
    }

    #[test]
    fn reader_waits_for_preroll_and_trims_drift() {
        let rate = 1000; // 20 frames of pre-roll, 120 frames most
        let f = StereoFifo::new(1024);
        let mut r = Reader::new(rate);
        let mut out = vec![1f32; 20];
        let one = vec![0.5f32; 2048];
        f.push(Some(&one), 10);
        assert_eq!(
            r.read(&f, &mut out, 10),
            0,
            "silence until the pre-roll is queued"
        );
        assert!(out.iter().all(|&v| v == 0.0));
        f.push(Some(&one), 15);
        assert_eq!(r.read(&f, &mut out, 10), 10);
        assert!(out.iter().all(|&v| v == 0.5));
        // Running dry plays silence, counts an underrun and waits for a new pre-roll.
        assert_eq!(r.read(&f, &mut out, 10), 10);
        assert_eq!(r.read(&f, &mut out, 10), 5);
        assert_eq!(f.underruns.load(Ordering::Relaxed), 1);
        assert!(out[10..].iter().all(|&v| v == 0.0));
        f.push(Some(&one), 5);
        assert_eq!(r.read(&f, &mut out, 10), 0);
        // Too much queued: the excess beyond the pre-roll is skipped.
        f.push(Some(&one), 300);
        assert_eq!(r.read(&f, &mut out, 10), 10);
        assert_eq!(f.len(), 10);
        assert!(f.skipped_frames.load(Ordering::Relaxed) > 0);
        // A flush drops everything queued.
        f.push(Some(&one), 50);
        f.request_flush();
        assert_eq!(r.read(&f, &mut out, 10), 0);
        assert_eq!(f.len(), 0);
    }

    #[test]
    fn fifo_moves_audio_between_threads_in_order() {
        let f = Arc::new(StereoFifo::new(256));
        let total = 200_000usize;
        let producer = {
            let f = f.clone();
            std::thread::spawn(move || {
                let mut next = 0usize;
                let mut block = [0f32; 64];
                while next < total {
                    let n = 32.min(total - next);
                    for i in 0..n {
                        block[i * 2] = (next + i) as f32;
                        block[i * 2 + 1] = -((next + i) as f32);
                    }
                    let done = f.push(Some(&block[..n * 2]), n.min(f.capacity() - f.len()));
                    next += done;
                    if done == 0 {
                        std::thread::yield_now();
                    }
                }
            })
        };
        let mut expect = 0usize;
        let mut buf = [0f32; 128];
        while expect < total {
            let got = f.pop(&mut buf, 64);
            for i in 0..got {
                assert_eq!(buf[i * 2], (expect + i) as f32);
                assert_eq!(buf[i * 2 + 1], -((expect + i) as f32));
            }
            expect += got;
            if got == 0 {
                std::thread::yield_now();
            }
        }
        producer.join().unwrap();
        assert_eq!(f.overflow_frames.load(Ordering::Relaxed), 0);
    }

    fn energy(buf: &[f32], ch: usize) -> f64 {
        buf.iter()
            .skip(ch)
            .step_by(2)
            .map(|&v| (v as f64) * (v as f64))
            .sum()
    }

    fn noise(frames: usize) -> Vec<f32> {
        let mut rng = crate::dsp::Rng::new(7);
        (0..frames)
            .flat_map(|_| {
                let v = (rng.signed() * 0.3) as f32;
                [v, v]
            })
            .collect()
    }

    /// A mono-compatible source placed to the right comes out louder in the right ear,
    /// placed to the left louder in the left ear; a disabled slot adds nothing.
    #[test]
    fn bank_places_a_source_where_it_is_told() {
        for (az, right_louder) in [(70.0, true), (-70.0, false)] {
            let sources = Arc::new(AppSources::default());
            let head: Arc<dyn HeadProvider> = Arc::new(FixedHead::default());
            let mut bank =
                SourceBank::build(sources.clone(), 48000, crate::dsp::hrtf_set::BUILT_IN, head)
                    .expect("built-in profile loads");
            assert_eq!(sources.session_rate(), 48000);
            let slot = &sources.slots[1];
            slot.place(&SourcePlace {
                azimuth: az,
                elevation: 0.0,
                distance: 2.0,
                gain_db: 0.0,
                width: 0.0,
                mute: false,
            });
            let input = noise(48000);
            let mut out = vec![0f32; 4800 * 2];
            // Disabled: nothing is added even with audio queued.
            slot.fifo.push(Some(&input), 4800);
            bank.mix(&mut out, 4800, false);
            assert!(out.iter().all(|&v| v == 0.0));
            slot.attach(48000);
            let mut total = vec![0f32; 0];
            for block in input.chunks(960 * 2).take(40) {
                slot.fifo.push(Some(block), block.len() / 2);
                let mut o = vec![0f32; 960 * 2];
                bank.mix(&mut o, 960, false);
                total.extend_from_slice(&o);
            }
            let (l, r) = (energy(&total, 0), energy(&total, 1));
            assert!(l > 0.0 && r > 0.0);
            let ild_db = 10.0 * (r / l).log10();
            if right_louder {
                assert!(ild_db > 3.0, "right source, ILD {:.1} dB", ild_db);
            } else {
                assert!(ild_db < -3.0, "left source, ILD {:.1} dB", ild_db);
            }
            let (pin, pout) = slot.take_peaks();
            assert_eq!(pin, 0.0, "the capture side reports its own peaks");
            assert!(pout > 0.0);
            drop(bank);
            assert_eq!(sources.session_rate(), 0, "no session, no sources");
        }
    }

    #[test]
    fn bank_ignores_captures_at_another_rate_and_mutes_on_request() {
        let sources = Arc::new(AppSources::default());
        let head: Arc<dyn HeadProvider> = Arc::new(FixedHead::default());
        let mut bank =
            SourceBank::build(sources.clone(), 48000, crate::dsp::hrtf_set::BUILT_IN, head)
                .unwrap();
        let slot = &sources.slots[0];
        slot.attach(44100);
        let input = noise(4800);
        slot.fifo.push(Some(&input), 4800);
        let mut out = vec![0f32; 960 * 2];
        bank.mix(&mut out, 960, false);
        assert!(
            out.iter().all(|&v| v == 0.0),
            "a capture at the wrong rate is not played"
        );
        slot.attach(48000);
        slot.place(&SourcePlace {
            azimuth: 0.0,
            elevation: 0.0,
            distance: 2.0,
            gain_db: 0.0,
            width: 60.0,
            mute: true,
        });
        let mut heard = 0f64;
        for (i, block) in noise(48000).chunks(960 * 2).take(20).enumerate() {
            slot.fifo.push(Some(block), 960);
            let mut o = vec![0f32; 960 * 2];
            bank.mix(&mut o, 960, false);
            if i >= 10 {
                // After the renderer's gain ramp.
                heard += energy(&o, 0) + energy(&o, 1);
            }
        }
        assert!(heard < 1e-6, "a muted source is silent ({})", heard);
        // Bypass adds the capture as plain stereo.
        slot.place(&SourcePlace {
            azimuth: 0.0,
            elevation: 0.0,
            distance: 2.0,
            gain_db: 0.0,
            width: 60.0,
            mute: false,
        });
        let block = vec![0.25f32; 960 * 2];
        slot.fifo.push(Some(&block), 960);
        let mut o = vec![0f32; 960 * 2];
        bank.mix(&mut o, 960, true);
        assert!(o.iter().all(|&v| v == 0.25 || v == 0.0));
    }

    #[test]
    fn mixing_does_not_allocate() {
        let sources = Arc::new(AppSources::default());
        let head: Arc<dyn HeadProvider> = Arc::new(FixedHead::default());
        let mut bank =
            SourceBank::build(sources.clone(), 48000, crate::dsp::hrtf_set::BUILT_IN, head)
                .unwrap();
        for slot in &sources.slots {
            slot.attach(48000);
        }
        let input = noise(4096);
        let mut out = vec![0f32; 2048 * 2];
        // Warm up (first blocks prime the renderers).
        for slot in &sources.slots {
            slot.fifo.push(Some(&input), 4096);
        }
        bank.mix(&mut out, 2048, false);
        let ((), ops) = crate::dsp::hrtf::tests::heap_ops(|| {
            for slot in &sources.slots {
                slot.fifo.push(Some(&input), 2048);
            }
            bank.mix(&mut out, 2048, false);
            bank.mix(&mut out, 2048, true);
        });
        assert_eq!(ops, 0);
    }

    #[test]
    fn placement_spreads_a_stereo_pair() {
        let c = place_config(&SourcePlace {
            azimuth: 170.0,
            elevation: 100.0,
            distance: 99.0,
            gain_db: 3.0,
            width: 40.0,
            mute: false,
        });
        assert_eq!(c.preset, "Custom");
        assert_eq!(c.speakers.len(), 2);
        assert_eq!(c.speakers[0].azimuth, 150.0);
        assert_eq!(c.speakers[1].azimuth, -170.0, "wrapped past 180");
        assert_eq!(c.speakers[0].elevation, 90.0);
        assert_eq!(c.speakers[0].distance, crate::dsp::layouts::MAX_DISTANCE);
        let r = c.resolve();
        assert!(!r.auto);
        assert!(r.slots[0].present && r.slots[1].present);
    }
}
