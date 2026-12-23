//! Lock-free hand-over between the control thread and the audio thread.
//!
//! `TripleBuffer`: the writer fills its own slot and swaps it with the shared middle slot;
//! the reader swaps the middle slot with its own when a new value is flagged. Neither side
//! waits for the other and no value is ever torn. One writer (serialised by a mutex on the
//! control side) and exactly one reader (`ParamReader`, which cannot be cloned).
//!
//! `Meters`: atomics the audio thread writes once per block.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const DIRTY: usize = 4;

pub struct TripleBuffer<T: Copy> {
    slots: [UnsafeCell<T>; 3],
    middle: AtomicUsize,
    writer: Mutex<usize>,
    reader_taken: std::sync::atomic::AtomicBool,
}

// The slots are only touched by the single writer (under `writer`) and the single reader,
// never the same slot at the same time: the index exchange through `middle` gives each
// side exclusive ownership of its slot.
unsafe impl<T: Copy + Send> Sync for TripleBuffer<T> {}
unsafe impl<T: Copy + Send> Send for TripleBuffer<T> {}

impl<T: Copy> TripleBuffer<T> {
    pub fn new(v: T) -> Self {
        TripleBuffer {
            slots: [UnsafeCell::new(v), UnsafeCell::new(v), UnsafeCell::new(v)],
            middle: AtomicUsize::new(1),
            writer: Mutex::new(0),
            reader_taken: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Control side: publishes a new value. Never blocks the reader.
    pub fn publish(&self, v: T) {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: slot *w belongs to the writer until it is swapped into `middle`.
        unsafe { *self.slots[*w].get() = v };
        let prev = self.middle.swap(*w | DIRTY, Ordering::AcqRel);
        *w = prev & 3;
    }
}

/// The one reading end of a `TripleBuffer`.
pub struct ParamReader<T: Copy> {
    buf: Arc<TripleBuffer<T>>,
    idx: usize,
}

impl<T: Copy> ParamReader<T> {
    /// Takes the reading end; only one reader may exist per buffer.
    pub fn new(buf: Arc<TripleBuffer<T>>) -> Option<Self> {
        if buf.reader_taken.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(ParamReader { buf, idx: 2 })
    }

    /// Audio side: the newest value if one arrived since the last call. Wait-free.
    pub fn poll(&mut self) -> Option<&T> {
        if self.buf.middle.load(Ordering::Relaxed) & DIRTY == 0 {
            return None;
        }
        let prev = self.buf.middle.swap(self.idx, Ordering::AcqRel);
        self.idx = prev & 3;
        // SAFETY: slot idx now belongs to this (only) reader.
        Some(unsafe { &*self.buf.slots[self.idx].get() })
    }
}

#[inline]
fn f32_store(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Relaxed);
}

#[inline]
fn f32_load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

/// Measured values from the audio thread. Gain reductions hold their peak until read.
pub struct Meters {
    comp_gr: AtomicU32,
    lim_gr: AtomicU32,
    safety_gr: AtomicU32,
    agc_gain: AtomicU32,
    input_lufs: AtomicU32,
    output_lufs: AtomicU32,
    output_momentary: AtomicU32,
    clips: AtomicU64,
    frames: AtomicU64,
    latency: AtomicU32,
}

impl Default for Meters {
    fn default() -> Self {
        let nan = f32::NAN.to_bits();
        Meters {
            comp_gr: AtomicU32::new(0),
            lim_gr: AtomicU32::new(0),
            safety_gr: AtomicU32::new(0),
            agc_gain: AtomicU32::new(0),
            input_lufs: AtomicU32::new(nan),
            output_lufs: AtomicU32::new(nan),
            output_momentary: AtomicU32::new(nan),
            clips: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            latency: AtomicU32::new(0),
        }
    }
}

/// A copy of the meters for the app. LUFS values are `None` until measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeterSnapshot {
    pub compressor_gr_db: f32,
    pub limiter_gr_db: f32,
    pub safety_gr_db: f32,
    pub agc_gain_db: f32,
    pub input_lufs: Option<f32>,
    pub output_lufs: Option<f32>,
    pub output_momentary_lufs: Option<f32>,
    pub clip_events: u64,
    pub frames: u64,
    pub latency_frames: u32,
}

impl Meters {
    /// Audio side. Gain reductions are non-negative, so their bit patterns order like the
    /// values and `fetch_max` keeps the peak.
    pub fn record(&self, comp: f32, lim: f32, safety: f32, clips: u32, frames: usize) {
        self.comp_gr
            .fetch_max(comp.max(0.0).to_bits(), Ordering::Relaxed);
        self.lim_gr
            .fetch_max(lim.max(0.0).to_bits(), Ordering::Relaxed);
        self.safety_gr
            .fetch_max(safety.max(0.0).to_bits(), Ordering::Relaxed);
        if clips > 0 {
            self.clips.fetch_add(clips as u64, Ordering::Relaxed);
        }
        self.frames.fetch_add(frames as u64, Ordering::Relaxed);
    }

    pub fn record_loudness(
        &self,
        agc_gain_db: f32,
        input: Option<f64>,
        output: Option<f64>,
        momentary: Option<f64>,
    ) {
        f32_store(&self.agc_gain, agc_gain_db);
        f32_store(
            &self.input_lufs,
            input.map(|v| v as f32).unwrap_or(f32::NAN),
        );
        f32_store(
            &self.output_lufs,
            output.map(|v| v as f32).unwrap_or(f32::NAN),
        );
        f32_store(
            &self.output_momentary,
            momentary.map(|v| v as f32).unwrap_or(f32::NAN),
        );
    }

    pub fn set_latency(&self, frames: usize) {
        self.latency.store(frames as u32, Ordering::Relaxed);
    }

    /// Control side: reads everything and restarts the peak holds.
    pub fn take(&self) -> MeterSnapshot {
        let opt = |v: f32| if v.is_finite() { Some(v) } else { None };
        MeterSnapshot {
            compressor_gr_db: f32::from_bits(self.comp_gr.swap(0, Ordering::Relaxed)),
            limiter_gr_db: f32::from_bits(self.lim_gr.swap(0, Ordering::Relaxed)),
            safety_gr_db: f32::from_bits(self.safety_gr.swap(0, Ordering::Relaxed)),
            agc_gain_db: f32_load(&self.agc_gain),
            input_lufs: opt(f32_load(&self.input_lufs)),
            output_lufs: opt(f32_load(&self.output_lufs)),
            output_momentary_lufs: opt(f32_load(&self.output_momentary)),
            clip_events: self.clips.load(Ordering::Relaxed),
            frames: self.frames.load(Ordering::Relaxed),
            latency_frames: self.latency.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triple_buffer_delivers_latest_value_only() {
        let tb = Arc::new(TripleBuffer::new(0u64));
        let mut r = ParamReader::new(tb.clone()).unwrap();
        assert!(ParamReader::new(tb.clone()).is_none()); // one reader only
        assert!(r.poll().is_none());
        tb.publish(1);
        tb.publish(2);
        assert_eq!(r.poll().copied(), Some(2));
        assert!(r.poll().is_none());
        tb.publish(3);
        assert_eq!(r.poll().copied(), Some(3));
    }

    #[test]
    fn triple_buffer_under_contention_never_tears() {
        #[derive(Clone, Copy)]
        struct Pair([u64; 32]);
        let tb = Arc::new(TripleBuffer::new(Pair([0; 32])));
        let mut r = ParamReader::new(tb.clone()).unwrap();
        let w = tb.clone();
        let writer = std::thread::spawn(move || {
            for i in 1..=200_000u64 {
                w.publish(Pair([i; 32]));
            }
        });
        let mut last = 0;
        let mut seen = 0;
        while last < 200_000 {
            if let Some(p) = r.poll() {
                let v = p.0[0];
                assert!(p.0.iter().all(|x| *x == v), "torn value");
                assert!(v >= last, "went backwards");
                last = v;
                seen += 1;
            }
        }
        writer.join().unwrap();
        assert!(seen > 0);
    }

    #[test]
    fn meters_hold_peaks_until_read() {
        let m = Meters::default();
        m.record(3.0, 0.0, 1.0, 2, 100);
        m.record(1.0, 4.0, 0.5, 1, 100);
        let s = m.take();
        assert_eq!(
            (
                s.compressor_gr_db,
                s.limiter_gr_db,
                s.safety_gr_db,
                s.clip_events,
                s.frames
            ),
            (3.0, 4.0, 1.0, 3, 200)
        );
        assert_eq!(s.input_lufs, None);
        let s = m.take();
        assert_eq!(
            (s.compressor_gr_db, s.limiter_gr_db, s.clip_events),
            (0.0, 0.0, 3)
        );
        m.record_loudness(2.0, Some(-20.0), None, Some(-18.0));
        let s = m.take();
        assert_eq!(
            (
                s.agc_gain_db,
                s.input_lufs,
                s.output_lufs,
                s.output_momentary_lufs
            ),
            (2.0, Some(-20.0), None, Some(-18.0))
        );
    }
}
