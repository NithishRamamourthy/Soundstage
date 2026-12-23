//! Head-tracked binaural renderer using a structural head model (Brown & Duda, 1998):
//! interaural time delay, a head-shadow filter and a few pinna echoes per speaker and ear.
//! The cues are recomputed from the head pose every CONTROL_BLOCK samples and ramped per
//! sample, so head movement never clicks.
//!
//! Built with `with_settings`, it also follows the speaker layout published in
//! `RenderSettings::spatial` (positions, gain, mute, solo and the 1/r distance level;
//! the measured renderer's other distance cues are not modelled here), picking up live
//! changes between control blocks without allocating.

use super::layouts::{self, ChannelMap, ResolvedLayout};
use super::{limit, to_head_frame, HeadProvider, RenderSettings, Renderer, SpeakerLayout};
use std::f64::consts::PI;
use std::sync::Arc;

pub const CONTROL_BLOCK: usize = 32;

const TAPS: usize = 6; // direct path + 5 pinna echoes
const DELAY_LEN: usize = 512;
const DELAY_MASK: usize = DELAY_LEN - 1;
const HEAD_RADIUS: f64 = 0.0875;
const SPEED_OF_SOUND: f64 = 343.0;

// Pinna echo model parameters, delays in samples at 44.1 kHz.
const PINNA_RHO: [f64; 5] = [0.5, -1.0, 0.5, -0.25, 0.25];
const PINNA_A: [f64; 5] = [1.0, 5.0, 5.0, 5.0, 5.0];
const PINNA_B: [f64; 5] = [2.0, 4.0, 7.0, 11.0, 13.0];
const PINNA_D: [f64; 5] = [1.0, 0.5, 0.5, 0.5, 0.5];

pub struct SimpleBinaural {
    sr: f64,
    layout: SpeakerLayout,
    head: Arc<dyn HeadProvider>,
    n: usize,
    delay: Vec<[f32; DELAY_LEN]>,
    pos: usize,
    // Indexed [speaker * 2 + ear]; delays additionally * TAPS + tap.
    cur_delay: Vec<f64>,
    inc_delay: Vec<f64>,
    b0: Vec<f64>,
    b1: Vec<f64>,
    a1: Vec<f64>,
    ib0: Vec<f64>,
    ib1: Vec<f64>,
    ia1: Vec<f64>,
    x1: Vec<f64>,
    y1: Vec<f64>,
    tap_gain: [f64; TAPS],
    primed: bool,
    block_left: usize,
    /// Layout following (with_settings): the channel map, the live state, and per-channel
    /// gains ramped per control block.
    spatial: Option<(ChannelMap, Arc<RenderSettings>)>,
    ch_gain: Vec<f32>,
    ch_gain_inc: Vec<f32>,
    ch_gain_end: Vec<f32>,
    ch_gain_target: Vec<f32>,
    pub speaker_gain: f64,
    pub lfe_gain: f64,
    pub pinna_amount: f64,
}

impl SimpleBinaural {
    pub fn new(sample_rate: u32, layout: SpeakerLayout, head: Arc<dyn HeadProvider>) -> Self {
        let n = layout.count();
        let k = n * 2;
        SimpleBinaural {
            sr: sample_rate as f64,
            layout,
            head,
            n,
            delay: vec![[0.0; DELAY_LEN]; n],
            pos: 0,
            cur_delay: vec![0.0; k * TAPS],
            inc_delay: vec![0.0; k * TAPS],
            b0: vec![0.0; k],
            b1: vec![0.0; k],
            a1: vec![0.0; k],
            ib0: vec![0.0; k],
            ib1: vec![0.0; k],
            ia1: vec![0.0; k],
            x1: vec![0.0; k],
            y1: vec![0.0; k],
            tap_gain: [0.0; TAPS],
            primed: false,
            block_left: 0,
            spatial: None,
            ch_gain: vec![1.0; n],
            ch_gain_inc: vec![0.0; n],
            ch_gain_end: vec![1.0; n],
            ch_gain_target: vec![1.0; n],
            speaker_gain: 0.6,
            lfe_gain: 0.5,
            pinna_amount: 0.5,
        }
    }

    /// The head model following the layout published in `settings.spatial`.
    pub fn with_settings(
        sample_rate: u32,
        layout: SpeakerLayout,
        head: Arc<dyn HeadProvider>,
        settings: Arc<RenderSettings>,
    ) -> Self {
        let map = ChannelMap::new(&layout);
        let mut r = SimpleBinaural::new(sample_rate, layout, head);
        // Start from the current layout; anything posted earlier is older than it.
        settings.spatial.layouts.clear_pending();
        let current = settings.spatial.current_layout();
        r.spatial = Some((map, settings));
        r.apply_layout(&current);
        r
    }

    fn apply_layout(&mut self, resolved: &ResolvedLayout) {
        let Some((map, _)) = self.spatial.as_ref() else {
            return;
        };
        for ch in 0..self.n.min(map.channels()) {
            let p = map.place(ch, resolved);
            self.layout.azimuth[ch] = p.azimuth;
            self.layout.elevation[ch] = p.elevation;
            self.ch_gain_target[ch] = (p.gain * layouts::distance_gain(p.distance)) as f32;
        }
    }

    fn update_targets(&mut self, snap: bool) {
        let settings = self.spatial.as_ref().map(|(_, s)| s.clone());
        if let Some(settings) = settings {
            if let Some(r) = settings.spatial.layouts.take() {
                self.apply_layout(&r);
                let _ = settings.spatial.layouts.retire(r);
            }
        }
        let inv_block = 1.0 / CONTROL_BLOCK as f32;
        for ch in 0..self.n {
            let target = self.ch_gain_target[ch];
            if snap {
                self.ch_gain[ch] = target;
                self.ch_gain_inc[ch] = 0.0;
            } else {
                self.ch_gain[ch] = self.ch_gain_end[ch];
                self.ch_gain_inc[ch] = (target - self.ch_gain[ch]) * inv_block;
            }
            self.ch_gain_end[ch] = target;
        }
        let (yaw, pitch, roll) = self.head.get_pose(CONTROL_BLOCK as f64 / self.sr);
        let beta = 2.0 * SPEED_OF_SOUND / HEAD_RADIUS;
        let fs2 = 2.0 * self.sr;
        let a_over_c = HEAD_RADIUS / SPEED_OF_SOUND * self.sr;
        let sr_scale = self.sr / 44100.0;
        let inv = 1.0 / CONTROL_BLOCK as f64;

        self.tap_gain[0] = 1.0;
        for t in 1..TAPS {
            self.tap_gain[t] = PINNA_RHO[t - 1] * self.pinna_amount;
        }
        let mut tgt = [0.0f64; TAPS];
        for sp in 0..self.n {
            if self.layout.is_lfe[sp] {
                continue;
            }
            let (hx, hy, hz) = to_head_frame(
                self.layout.azimuth[sp],
                self.layout.elevation[sp],
                yaw,
                pitch,
                roll,
            );
            let az = hx.atan2(hz);
            let el = hy.clamp(-1.0, 1.0).asin();
            let cos_half_az = (az * 0.5).cos();
            for ear in 0..2 {
                let k = sp * 2 + ear;
                let cos_theta = (if ear == 1 { hx } else { -hx }).clamp(-1.0, 1.0);
                let theta = cos_theta.acos();
                // Head shadow: one-pole/one-zero filter whose zero moves with the angle.
                let alpha = 1.05 + 0.95 * (theta * 1.2).cos();
                let den = beta + fs2;
                let b0 = (beta + alpha * fs2) / den;
                let b1 = (beta - alpha * fs2) / den;
                let a1 = (beta - fs2) / den;
                // Interaural delay (Woodworth), offset so it is never negative.
                let itd = if theta < PI / 2.0 {
                    a_over_c * (1.0 - cos_theta)
                } else {
                    a_over_c * (1.0 + theta - PI / 2.0)
                };
                tgt[0] = itd;
                for t in 1..TAPS {
                    let echo =
                        PINNA_A[t - 1] * cos_half_az * (PINNA_D[t - 1] * (PI / 2.0 - el)).sin()
                            + PINNA_B[t - 1];
                    tgt[t] = itd + echo * sr_scale;
                }
                let d = k * TAPS;
                if snap {
                    for (t, &g) in tgt.iter().enumerate() {
                        self.cur_delay[d + t] = g;
                        self.inc_delay[d + t] = 0.0;
                    }
                    self.b0[k] = b0;
                    self.b1[k] = b1;
                    self.a1[k] = a1;
                    self.ib0[k] = 0.0;
                    self.ib1[k] = 0.0;
                    self.ia1[k] = 0.0;
                } else {
                    for (t, &g) in tgt.iter().enumerate() {
                        self.inc_delay[d + t] = (g - self.cur_delay[d + t]) * inv;
                    }
                    self.ib0[k] = (b0 - self.b0[k]) * inv;
                    self.ib1[k] = (b1 - self.b1[k]) * inv;
                    self.ia1[k] = (a1 - self.a1[k]) * inv;
                }
            }
        }
    }
}

impl Renderer for SimpleBinaural {
    fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]) {
        let n = self.n;
        let spk_gain = self.speaker_gain as f32;
        let lfe_gain = self.lfe_gain as f32;
        for f in 0..frames {
            if self.block_left == 0 {
                let snap = !self.primed;
                self.update_targets(snap);
                self.primed = true;
                self.block_left = CONTROL_BLOCK;
            }
            self.block_left -= 1;
            let (mut out_l, mut out_r) = (0.0f64, 0.0f64);
            let base = f * n;
            for sp in 0..n {
                let g = self.ch_gain[sp];
                self.ch_gain[sp] = g + self.ch_gain_inc[sp];
                let x = input[base + sp] * g;
                if self.layout.is_lfe[sp] {
                    out_l += (x * lfe_gain) as f64;
                    out_r += (x * lfe_gain) as f64;
                    continue;
                }
                let pos = self.pos;
                self.delay[sp][pos] = x * spk_gain;
                for ear in 0..2 {
                    let k = sp * 2 + ear;
                    let d = k * TAPS;
                    let mut acc = 0.0f64;
                    for t in 0..TAPS {
                        let g = self.tap_gain[t];
                        let dl = self.cur_delay[d + t];
                        self.cur_delay[d + t] = dl + self.inc_delay[d + t];
                        if g == 0.0 {
                            continue;
                        }
                        let whole = dl as usize;
                        let frac = dl - whole as f64;
                        let i0 = pos.wrapping_sub(whole) & DELAY_MASK;
                        let i1 = i0.wrapping_sub(1) & DELAY_MASK;
                        let line = &self.delay[sp];
                        acc += g * (line[i0] as f64 + frac * (line[i1] as f64 - line[i0] as f64));
                    }
                    let y = self.b0[k] * acc + self.b1[k] * self.x1[k] - self.a1[k] * self.y1[k];
                    self.x1[k] = acc;
                    self.y1[k] = y;
                    self.b0[k] += self.ib0[k];
                    self.b1[k] += self.ib1[k];
                    self.a1[k] += self.ia1[k];
                    if ear == 0 {
                        out_l += y;
                    } else {
                        out_r += y;
                    }
                }
            }
            self.pos = (self.pos + 1) & DELAY_MASK;
            output[f * 2] = limit(out_l as f32);
            output[f * 2 + 1] = limit(out_r as f32);
        }
    }

    /// The interaural delay is offset so the nearer ear of a source at 90° gets none, so a
    /// source straight ahead reaches both ears `HEAD_RADIUS / SPEED_OF_SOUND` late.
    fn latency_frames(&self) -> f64 {
        HEAD_RADIUS / SPEED_OF_SOUND * self.sr
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::layouts::SpatialConfig;
    use crate::dsp::{FixedHead, Rng};

    fn ild(out: &[f32]) -> f64 {
        let e = |ear: usize| {
            out.chunks(2)
                .skip(500)
                .map(|s| (s[ear] as f64).powi(2))
                .sum::<f64>()
                .max(1e-30)
        };
        10.0 * (e(1) / e(0)).log10()
    }

    #[test]
    fn latency_is_where_a_front_impulse_arrives() {
        for rate in [44100u32, 48000, 96000] {
            let mut r = SimpleBinaural::new(
                rate,
                SpeakerLayout::single(0.0),
                Arc::new(FixedHead::default()),
            );
            r.pinna_amount = 0.0; // the direct path alone
            let mut impulse = vec![0f32; 2048];
            impulse[0] = 1.0;
            let mut out = vec![0f32; 4096];
            r.process(&impulse, 2048, &mut out);
            let first = out
                .chunks(2)
                .position(|f| f[0].abs() > 1e-6 || f[1].abs() > 1e-6)
                .unwrap();
            let want = r.latency_frames();
            assert!((want - HEAD_RADIUS / SPEED_OF_SOUND * rate as f64).abs() < 1e-9);
            // the fractional delay spreads the impulse over two samples: floor and floor + 1
            assert_eq!(first, want.floor() as usize, "{} Hz", rate);
        }
    }

    #[test]
    fn follows_the_layout_live() {
        let settings = Arc::new(RenderSettings::default());
        let mut r = SimpleBinaural::with_settings(
            48000,
            SpeakerLayout::from_mask(2, 0x3),
            Arc::new(FixedHead::default()),
            settings.clone(),
        );
        let mut rng = Rng::new(2);
        let input: Vec<f32> = (0..9600)
            .flat_map(|_| [(rng.signed() * 0.3) as f32, 0.0])
            .collect();
        let mut out = vec![0f32; 9600];
        r.process(&input[..9600], 4800, &mut out);
        assert!(ild(&out) < -3.0, "FL on the left");
        let mut c = SpatialConfig::for_preset("Stereo").unwrap();
        c.speakers[0].azimuth = 70.0;
        settings
            .spatial
            .publish_layout(c.clone().validated().unwrap().resolve());
        r.process(&input[9600..], 4800, &mut out);
        assert!(ild(&out) > 3.0, "FL moved right");
        c.speakers[0].mute = true;
        settings
            .spatial
            .publish_layout(c.validated().unwrap().resolve());
        r.process(&input[..9600], 4800, &mut out);
        let tail: f64 = out[4000..].iter().map(|v| (*v as f64).powi(2)).sum();
        assert!(tail < 1e-12);
        settings.spatial.collect();
    }

    #[test]
    fn plain_constructor_is_unchanged() {
        // new() ignores layouts: unity channel gains, the mask's positions.
        let r = SimpleBinaural::new(
            48000,
            SpeakerLayout::from_mask(2, 0x3),
            Arc::new(FixedHead::default()),
        );
        assert!(r.spatial.is_none() && r.ch_gain.iter().all(|&g| g == 1.0));
        assert_eq!(r.layout.azimuth, vec![-30.0, 30.0]);
    }
}
