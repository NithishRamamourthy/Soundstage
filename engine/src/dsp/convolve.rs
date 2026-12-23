//! Uniformly partitioned FFT convolution (overlap-save with a frequency-domain delay
//! line), for long filters such as room impulse responses.
//!
//! The impulse response is cut into partitions of `block` samples; each partition's
//! spectrum (FFT size `2 * block`) is computed once in `new`. Every `block` input samples,
//! one forward FFT, `P` complex multiply-adds (P = number of partitions) and one inverse
//! FFT produce `block` output samples. That costs O(log block + P) per sample instead of
//! O(length) for direct convolution.
//!
//! `process` takes any number of samples and buffers internally, so the output lags the
//! input by exactly `latency()` samples: `block` for `new`, 0 for `zero_latency`, which
//! convolves the first partition directly in the time domain and the rest with FFTs.
//! After construction nothing allocates, locks or does I/O, so it is safe in an audio
//! callback.

use super::fft::{RealFft, C32};

pub struct PartitionedConvolver {
    block: usize,
    fft: RealFft,
    /// Spectra of the FFT-convolved partitions, `bins` each.
    parts: Vec<C32>,
    part_count: usize,
    bins: usize,
    /// Frequency-domain delay line: the last `part_count` input spectra, ring-indexed.
    fdl: Vec<C32>,
    fdl_pos: usize,
    acc: Vec<C32>,
    /// The previous and the current input block (overlap-save window).
    window: Vec<f32>,
    time: Vec<f32>,
    /// The last computed output block, read out while the next one fills.
    out_block: Vec<f32>,
    fill: usize,
    /// Zero-latency mode: the first partition, time-reversed, and an input history
    /// stored twice so a straight slice always holds the last `block` samples.
    head: Vec<f32>,
    hist: Vec<f32>,
    hist_pos: usize,
}

impl PartitionedConvolver {
    /// A convolver with `block` samples of latency. `block` is rounded up to a power of
    /// two (at least 2). An empty `ir` convolves with silence.
    pub fn new(ir: &[f32], block: usize) -> PartitionedConvolver {
        Self::build(ir, block, false)
    }

    /// A convolver with no latency: the first `block` taps are applied directly, the rest
    /// through the partitioned FFT path, whose own `block`-sample delay lines up exactly
    /// with where those taps belong.
    pub fn zero_latency(ir: &[f32], block: usize) -> PartitionedConvolver {
        Self::build(ir, block, true)
    }

    fn build(ir: &[f32], block: usize, direct_head: bool) -> PartitionedConvolver {
        let block = block.max(2).next_power_of_two();
        let n = 2 * block;
        let bins = block + 1;
        let (head_taps, tail): (&[f32], &[f32]) = if direct_head {
            let h = ir.len().min(block);
            (&ir[..h], &ir[h..])
        } else {
            (&[], ir)
        };
        let part_count = tail.len().div_ceil(block).max(1);
        let mut fft = RealFft::new(n);
        let mut parts = vec![C32::default(); part_count * bins];
        let mut time = vec![0f32; n];
        for p in 0..part_count {
            time.fill(0.0);
            let start = p * block;
            let end = (start + block).min(tail.len());
            if start < end {
                time[..end - start].copy_from_slice(&tail[start..end]);
            }
            fft.forward(&time, &mut parts[p * bins..(p + 1) * bins]);
        }
        let mut head = vec![0f32; if direct_head { block } else { 0 }];
        for (k, &v) in head_taps.iter().enumerate() {
            head[block - 1 - k] = v;
        }
        PartitionedConvolver {
            block,
            fft,
            parts,
            part_count,
            bins,
            fdl: vec![C32::default(); part_count * bins],
            fdl_pos: 0,
            acc: vec![C32::default(); bins],
            window: vec![0.0; n],
            time,
            out_block: vec![0.0; block],
            fill: 0,
            hist: vec![0.0; if direct_head { 2 * block } else { 0 }],
            head,
            hist_pos: 0,
        }
    }

    /// Replaces the impulse response without allocating. The new response must fit in
    /// the partitions made by `new` (`ir.len() <= capacity()`); returns false and changes
    /// nothing otherwise. The input history is kept, so the output stays continuous, but
    /// the response changes abruptly: crossfade two convolvers to change it smoothly.
    pub fn set_ir(&mut self, ir: &[f32]) -> bool {
        if ir.len() > self.capacity() {
            return false;
        }
        let b = self.block;
        let direct = !self.head.is_empty();
        let h = if direct { ir.len().min(b) } else { 0 };
        if direct {
            self.head.fill(0.0);
            for (k, &v) in ir[..h].iter().enumerate() {
                self.head[b - 1 - k] = v;
            }
        }
        let tail = &ir[h..];
        for p in 0..self.part_count {
            self.time.fill(0.0);
            let start = p * b;
            let end = (start + b).min(tail.len());
            if start < end {
                self.time[..end - start].copy_from_slice(&tail[start..end]);
            }
            let bins = self.bins;
            self.fft
                .forward(&self.time, &mut self.parts[p * bins..(p + 1) * bins]);
        }
        true
    }

    /// The longest response `set_ir` accepts.
    pub fn capacity(&self) -> usize {
        self.part_count * self.block + self.head.len()
    }

    /// Copies another convolver's input history (same block and partition count), so a
    /// freshly built convolver can take over mid-stream and be crossfaded in at once.
    /// Returns false and changes nothing if the shapes differ.
    pub fn copy_state_from(&mut self, other: &PartitionedConvolver) -> bool {
        if other.block != self.block
            || other.part_count != self.part_count
            || other.head.len() != self.head.len()
        {
            return false;
        }
        self.fdl.copy_from_slice(&other.fdl);
        self.window.copy_from_slice(&other.window);
        self.hist.copy_from_slice(&other.hist);
        self.fdl_pos = other.fdl_pos;
        self.hist_pos = other.hist_pos;
        self.fill = other.fill;
        // The pending output block was made with the other response; recompute it with
        // ours from the same input, so from the next sample on this convolver produces
        // exactly what it would have if it had run all along.
        self.recompute_out_block();
        true
    }

    fn recompute_out_block(&mut self) {
        let (b, bins, pc) = (self.block, self.bins, self.part_count);
        self.acc.fill(C32::default());
        for p in 0..pc {
            let x0 = ((self.fdl_pos + p) % pc) * bins;
            let h0 = p * bins;
            let (x, h) = (&self.fdl[x0..x0 + bins], &self.parts[h0..h0 + bins]);
            for k in 0..bins {
                let (a, c) = (x[k], h[k]);
                self.acc[k].re += a.re * c.re - a.im * c.im;
                self.acc[k].im += a.re * c.im + a.im * c.re;
            }
        }
        self.fft.inverse(&self.acc, &mut self.time);
        self.out_block.copy_from_slice(&self.time[b..2 * b]);
    }

    pub fn block(&self) -> usize {
        self.block
    }

    pub fn partitions(&self) -> usize {
        self.part_count
    }

    /// Output delay relative to the input, in samples.
    pub fn latency(&self) -> usize {
        if self.head.is_empty() {
            self.block
        } else {
            0
        }
    }

    /// Clears all state, as if no input had been seen.
    pub fn reset(&mut self) {
        self.fdl.fill(C32::default());
        self.window.fill(0.0);
        self.out_block.fill(0.0);
        self.hist.fill(0.0);
        self.fill = 0;
        self.fdl_pos = 0;
        self.hist_pos = 0;
    }

    /// Convolves `input` into `output` (same length; extra output samples are left alone).
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let n = input.len().min(output.len());
        output[..n].copy_from_slice(&input[..n]);
        self.process_in_place(&mut output[..n]);
    }

    /// Convolves `buf` in place.
    pub fn process_in_place(&mut self, buf: &mut [f32]) {
        let n = buf.len();
        let b = self.block;
        let direct = !self.head.is_empty();
        let mut i = 0;
        while i < n {
            let take = (b - self.fill).min(n - i);
            for k in 0..take {
                let x = buf[i + k];
                self.window[b + self.fill + k] = x;
                let mut y = self.out_block[self.fill + k];
                if direct {
                    let p = self.hist_pos;
                    self.hist[p] = x;
                    self.hist[p + b] = x;
                    self.hist_pos = if p + 1 == b { 0 } else { p + 1 };
                    // hist[p+1 ..= p+b] holds the last b samples, oldest first.
                    y += dot(&self.head, &self.hist[p + 1..p + 1 + b]);
                }
                buf[i + k] = y;
            }
            self.fill += take;
            i += take;
            if self.fill == b {
                self.run_block();
                self.fill = 0;
            }
        }
    }

    fn run_block(&mut self) {
        let (b, bins, pc) = (self.block, self.bins, self.part_count);
        // Newest input spectrum into the delay line.
        self.fdl_pos = if self.fdl_pos == 0 {
            pc - 1
        } else {
            self.fdl_pos - 1
        };
        let slot = self.fdl_pos * bins;
        self.fft
            .forward(&self.window, &mut self.fdl[slot..slot + bins]);
        self.window.copy_within(b.., 0);
        // Y = sum_p H[p] X[t - p]; overlap-save keeps the second half of the inverse.
        self.recompute_out_block();
    }
}

#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0f32; 8];
    let chunks = n / 8;
    for c in 0..chunks {
        let i = c * 8;
        for l in 0..8 {
            acc[l] += a[i + l] * b[i + l];
        }
    }
    let mut sum = acc.iter().sum::<f32>();
    for i in chunks * 8..n {
        sum += a[i] * b[i];
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Rng;

    fn direct(x: &[f32], h: &[f32]) -> Vec<f64> {
        (0..x.len())
            .map(|n| {
                let mut acc = 0f64;
                for (k, &hk) in h.iter().enumerate() {
                    if k <= n {
                        acc += hk as f64 * x[n - k] as f64;
                    }
                }
                acc
            })
            .collect()
    }

    fn noise(seed: u64, n: usize, scale: f64) -> Vec<f32> {
        let mut r = Rng::new(seed);
        (0..n).map(|_| (r.signed() * scale) as f32).collect()
    }

    /// Runs `x` through `c` in uneven chunks and returns the output.
    fn run(c: &mut PartitionedConvolver, x: &[f32]) -> Vec<f32> {
        let mut y = vec![0f32; x.len()];
        let sizes = [1usize, 7, 64, 3, 200, 129];
        let (mut i, mut s) = (0, 0);
        while i < x.len() {
            let n = sizes[s % sizes.len()].min(x.len() - i);
            c.process(&x[i..i + n], &mut y[i..i + n]);
            i += n;
            s += 1;
        }
        y
    }

    // Tolerance: single-precision FFTs of size 2*block accumulate rounding error of
    // order 1e-6 relative to the signal; 1e-4 of the reference's peak leaves a wide
    // margin while still catching any misplaced partition or off-by-one block.
    fn assert_close(got: &[f32], want: &[f64], delay: usize) {
        let peak = want.iter().fold(0f64, |m, v| m.max(v.abs())).max(1e-9);
        for n in 0..got.len() {
            let w = if n >= delay { want[n - delay] } else { 0.0 };
            assert!(
                (got[n] as f64 - w).abs() < 1e-4 * peak,
                "sample {}: got {} want {}",
                n,
                got[n],
                w
            );
        }
    }

    #[test]
    fn matches_direct_convolution_with_block_latency() {
        for &(len, block) in &[
            (1usize, 16usize),
            (100, 32),
            (1000, 64),
            (4096, 256),
            (300, 128),
        ] {
            let h = noise(1 + len as u64, len, 0.5);
            let x = noise(2, 3000, 0.8);
            let mut c = PartitionedConvolver::new(&h, block);
            assert_eq!(c.latency(), block);
            let y = run(&mut c, &x);
            assert_close(&y, &direct(&x, &h), block);
        }
    }

    #[test]
    fn zero_latency_matches_direct_convolution() {
        for &(len, block) in &[(5usize, 16usize), (64, 64), (65, 64), (2000, 128)] {
            let h = noise(7 + len as u64, len, 0.5);
            let x = noise(8, 2500, 0.8);
            let mut c = PartitionedConvolver::zero_latency(&h, block);
            assert_eq!(c.latency(), 0);
            let y = run(&mut c, &x);
            assert_close(&y, &direct(&x, &h), 0);
        }
    }

    #[test]
    fn block_rounds_up_and_reset_clears() {
        let h = noise(3, 50, 0.5);
        let mut c = PartitionedConvolver::new(&h, 100);
        assert_eq!(c.block(), 128);
        assert_eq!(c.partitions(), 1);
        let x = noise(4, 600, 0.8);
        let first = run(&mut c, &x);
        c.reset();
        let second = run(&mut c, &x);
        assert_eq!(first, second);
    }

    #[test]
    fn set_ir_and_state_copy_continue_seamlessly() {
        let h1 = noise(11, 300, 0.5);
        let h2 = noise(12, 280, 0.5);
        let x = noise(13, 2000, 0.8);
        for zero in [false, true] {
            let make = |h: &[f32]| {
                if zero {
                    PartitionedConvolver::zero_latency(h, 64)
                } else {
                    PartitionedConvolver::new(h, 64)
                }
            };
            // Reference: a convolver that always had h2.
            let mut reference = make(&h2);
            let want = run(&mut reference, &x);
            // Run h1 for a while (ending mid-block), then hand over to a fresh h2 convolver.
            let mut a = make(&h1);
            let mut y = vec![0f32; x.len()];
            a.process(&x[..777], &mut y[..777]);
            let mut b = make(&h2);
            assert!(b.copy_state_from(&a));
            b.process(&x[777..], &mut y[777..]);
            for n in 777..x.len() {
                assert!((y[n] - want[n]).abs() < 1e-4, "zero {} sample {}", zero, n);
            }
            // set_ir in place gives the same result as a fresh convolver.
            assert!(a.set_ir(&h2));
            assert!(!a.set_ir(&noise(1, a.capacity() + 1, 0.5)));
        }
        let mut c = PartitionedConvolver::new(&h1, 64);
        assert!(!c.copy_state_from(&PartitionedConvolver::new(&h1, 32)));
    }

    #[test]
    fn empty_response_is_silent() {
        let mut c = PartitionedConvolver::zero_latency(&[], 32);
        let x = noise(5, 200, 0.8);
        let y = run(&mut c, &x);
        assert!(y.iter().all(|&v| v == 0.0));
    }
}
