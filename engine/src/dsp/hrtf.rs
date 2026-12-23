//! Head-tracked binaural renderer using measured ear responses, with an optional light
//! room: six early reflections rendered through the same ear responses (so they also stay
//! fixed in the room as the head turns) and a short diffuse tail.
//!
//! Each speaker's signal goes through a delay line read at a fractional delay per ear
//! (the interaural time difference, ramped every control block) and then through that
//! ear's minimum-phase response, interpolated on the measured grid (see hrtf_set.rs).
//! When a speaker's direction relative to the head moves by more than
//! `FILTER_UPDATE_DEG`, or its position or the ear profile changes, the new responses
//! are crossfaded in over one control block, so head movement does not cause zipper
//! noise; below that the responses are held.
//!
//! Distance (layouts.rs): level 1/r relative to 2 m with a +12 dB ceiling, an optional
//! air-absorption low-pass, an optional near-field level-difference boost, and an
//! optional propagation delay (off by default). Layout and ear profile changes arrive
//! through `RenderSettings::spatial`, prepared on the control thread; the audio thread
//! swaps them in between blocks without allocating, locking or freeing.

use super::hrtf_set::HrtfSet;
use super::layouts::{self, ChannelMap, ResolvedLayout};
use super::timbre::TimbreMatch;
use super::{limit, to_head_frame, HeadProvider, RenderSettings, Renderer, SpeakerLayout};
use std::f64::consts::PI;
use std::sync::Arc;

const LINE_LEN: usize = 8192;
const LINE_MASK: usize = LINE_LEN - 1;
const MIN_DELAY: f64 = 2.0; // keeps the 4-point delay interpolation causal
/// Longest total delay a line can serve (the 4-point read looks 2 samples further).
const MAX_DELAY: f64 = (LINE_LEN - 8) as f64;
/// The responses are recomputed when a speaker's direction relative to the head has
/// moved this far since they were made. HRTFs change little over a degree (the minimum
/// audible angle is about 1 degree in front), so holding them below this avoids
/// crossfading on every tracker wobble.
pub const FILTER_UPDATE_DEG: f64 = 0.25;
/// The tone match crossfades this long when the ear profile changes while playing.
const PROFILE_FADE_S: f64 = 0.010;
/// A distance delay changes by at most this fraction of real time (a 5% pitch glide).
const DELAY_SLEW: f64 = 0.05;
/// Level of every speaker before the tone match (it normalises level anyway).
pub const SPEAKER_GAIN: f64 = 0.6;

// Early reflections: direction (azimuth, elevation) and arrival delay in ms.
const REFLECTIONS: [(f64, f64, f64); 6] = [
    (0.0, -40.0, 5.3),  // floor
    (0.0, 65.0, 6.1),   // ceiling
    (-90.0, 0.0, 7.9),  // left wall
    (90.0, 0.0, 8.9),   // right wall
    (0.0, 10.0, 11.3),  // front wall
    (180.0, 0.0, 15.1), // back wall
];
const REFLECTION_GAIN: f32 = 0.4;
const TAIL_GAIN: f32 = 0.10;

/// A prepared ear profile for a running renderer: built on the control thread with
/// `prepare` and posted with `SpatialLive::publish_profile`.
pub struct ProfileBundle {
    pub(crate) set: Arc<HrtfSet>,
    pub(crate) timbre: TimbreMatch,
}

impl ProfileBundle {
    /// Loads (or reuses) the profile's set at the session's rate and builds the tone
    /// match for the session's layout as `resolved` places it. Control thread only.
    pub fn prepare(
        id: &str,
        sample_rate: u32,
        layout: &SpeakerLayout,
        resolved: &ResolvedLayout,
    ) -> Result<ProfileBundle, String> {
        let set = HrtfSet::for_profile(id, sample_rate)?;
        let timbre = timbre_for(&set, layout, resolved, sample_rate);
        Ok(ProfileBundle { set, timbre })
    }

    pub fn taps(&self) -> usize {
        self.set.taps
    }
}

/// The tone match for the speakers that will actually sound, where they will stand.
fn timbre_for(
    set: &HrtfSet,
    layout: &SpeakerLayout,
    resolved: &ResolvedLayout,
    sample_rate: u32,
) -> TimbreMatch {
    let map = ChannelMap::new(layout);
    let (eff, gains) = map.effective(layout, resolved);
    let mut sounding = SpeakerLayout::default();
    for ch in 0..eff.count() {
        if gains.get(ch).copied().unwrap_or(1.0) > 0.0 {
            sounding.azimuth.push(eff.azimuth[ch]);
            sounding.elevation.push(eff.elevation[ch]);
            sounding.is_lfe.push(eff.is_lfe[ch]);
            sounding.names.push(eff.names[ch].clone());
        }
    }
    TimbreMatch::build(set, &sounding, SPEAKER_GAIN, sample_rate)
}

struct Source {
    /// Where it stands in the room.
    az: f64,
    el: f64,
    extra_delay: f64,
    /// Propagation delay for its distance (samples), and where it is heading.
    dist_delay: f64,
    dist_delay_target: f64,
    distance: f64,
    line: Vec<f32>,
    delay_l: f64,
    delay_r: f64,
    inc_l: f64,
    inc_r: f64,
    /// Delays (samples) of the responses in `h_l`/`h_r`.
    itd_l: f64,
    itd_r: f64,
    hist_l: Vec<f32>,
    hist_r: Vec<f32>,
    h_l: Vec<f32>,
    h_r: Vec<f32>,
    /// The previous responses, faded out over the block after a change.
    p_l: Vec<f32>,
    p_r: Vec<f32>,
    fading: bool,
    /// Head-frame direction the current responses were made for.
    dir: (f64, f64, f64),
    /// Recompute the responses at the next block (position or profile changed).
    force: bool,
    /// Per-ear output gains (near-field level difference), ramped per block.
    ear_l: f32,
    ear_r: f32,
    ear_inc_l: f32,
    ear_inc_r: f32,
    /// Air-absorption one-pole: coefficient (1 = off) and state.
    air_a: f32,
    air_z: f32,
}

impl Source {
    fn new(az: f64, el: f64, extra: f64, taps: usize, block: usize) -> Source {
        Source {
            az,
            el,
            extra_delay: extra,
            dist_delay: 0.0,
            dist_delay_target: 0.0,
            distance: layouts::REFERENCE_DISTANCE,
            line: vec![0.0; LINE_LEN],
            delay_l: 0.0,
            delay_r: 0.0,
            inc_l: 0.0,
            inc_r: 0.0,
            itd_l: 0.0,
            itd_r: 0.0,
            hist_l: vec![0.0; taps - 1 + block],
            hist_r: vec![0.0; taps - 1 + block],
            h_l: vec![0.0; taps],
            h_r: vec![0.0; taps],
            p_l: vec![0.0; taps],
            p_r: vec![0.0; taps],
            fading: false,
            dir: (0.0, 0.0, 1.0),
            force: true,
            ear_l: 1.0,
            ear_r: 1.0,
            ear_inc_l: 0.0,
            ear_inc_r: 0.0,
            air_a: 1.0,
            air_z: 0.0,
        }
    }
}

pub struct HrtfBinaural {
    sr: f64,
    block: usize,
    taps: usize,
    layout: SpeakerLayout,
    map: ChannelMap,
    resolved: ResolvedLayout,
    head: Arc<dyn HeadProvider>,
    settings: Arc<RenderSettings>,
    generation: u64,
    set: Arc<HrtfSet>,
    speakers: Vec<Option<Source>>, // by channel; None for the subwoofer channel
    reflections: Vec<Source>,
    refl_mix: Vec<Vec<f32>>, // [reflection][channel]
    refl_lp: Vec<f32>,
    refl_lp_coef: f32,
    /// Per-channel gain (layout gain, mute/solo and distance), ramped per block.
    ch_gain: Vec<f32>,
    ch_gain_inc: Vec<f32>,
    ch_gain_end: Vec<f32>,
    ch_gain_target: Vec<f32>,
    mix_l: Vec<f32>,
    mix_r: Vec<f32>,
    scratch_l: Vec<f32>,
    scratch_r: Vec<f32>,
    lfe: Vec<f32>,
    mono: Vec<f32>,
    pos: usize,
    block_left: usize,
    primed: bool,
    room: f32,
    room_was_on: bool,
    timbre: TimbreMatch,
    match_was_on: bool,
    /// The previous ear profile while its tone match fades out.
    outgoing: Option<Box<ProfileBundle>>,
    fade_len: usize,
    fade_left: usize,
    // Diffuse tail: a 4-line feedback delay network.
    fdn: [Vec<f32>; 4],
    fdn_pos: [usize; 4],
    fdn_gain: [f32; 4],
    fdn_lp: [f32; 4],
    pre_delay: Vec<f32>,
    pre_pos: usize,
    pub speaker_gain: f64,
    pub lfe_gain: f64,
}

fn unit(az: f64, el: f64) -> (f64, f64, f64) {
    const D: f64 = PI / 180.0;
    (
        (az * D).sin() * (el * D).cos(),
        (el * D).sin(),
        (az * D).cos() * (el * D).cos(),
    )
}

fn cos_between(az1: f64, el1: f64, az2: f64, el2: f64) -> f64 {
    let (x1, y1, z1) = unit(az1, el1);
    let (x2, y2, z2) = unit(az2, el2);
    x1 * x2 + y1 * y2 + z1 * z2
}

/// How much of each speaker feeds each reflection: mostly the wall it faces. Writes in
/// place, so it can run on the audio thread when speakers move.
fn fill_refl_mix(refl_mix: &mut [Vec<f32>], speakers: &[Option<Source>]) {
    for (sp, s) in speakers.iter().enumerate() {
        let Some(s) = s else {
            for row in refl_mix.iter_mut() {
                row[sp] = 0.0;
            }
            continue;
        };
        let mut w = [0f64; REFLECTIONS.len()];
        for (r, &(az, el, _)) in REFLECTIONS.iter().enumerate() {
            w[r] = 0.25 + cos_between(s.az, s.el, az, el).max(0.0);
        }
        let norm = 1.0 / w.iter().map(|v| v * v).sum::<f64>().sqrt();
        for (r, row) in refl_mix.iter_mut().enumerate() {
            row[sp] = (w[r] * norm) as f32;
        }
    }
}

impl HrtfBinaural {
    pub fn new(
        sample_rate: u32,
        layout: SpeakerLayout,
        head: Arc<dyn HeadProvider>,
        settings: Arc<RenderSettings>,
    ) -> Result<Self, String> {
        Self::with_profile(
            super::hrtf_set::BUILT_IN,
            sample_rate,
            layout,
            head,
            settings,
        )
    }

    /// The renderer with one ear profile's measured responses. It starts from the layout
    /// currently published in `settings.spatial`.
    pub fn with_profile(
        profile: &str,
        sample_rate: u32,
        layout: SpeakerLayout,
        head: Arc<dyn HeadProvider>,
        settings: Arc<RenderSettings>,
    ) -> Result<Self, String> {
        let set = HrtfSet::for_profile(profile, sample_rate)?;
        let sr = sample_rate as f64;
        let taps = set.taps;
        let block = ((sr / 1500.0).round() as usize).max(16);
        let resolved = settings.spatial.current_layout();
        let map = ChannelMap::new(&layout);
        let speakers: Vec<Option<Source>> = (0..layout.count())
            .map(|i| {
                if layout.is_lfe[i] {
                    None
                } else {
                    let p = map.place(i, &resolved);
                    Some(Source::new(p.azimuth, p.elevation, 0.0, taps, block))
                }
            })
            .collect();
        let reflections: Vec<Source> = REFLECTIONS
            .iter()
            .map(|&(az, el, ms)| Source::new(az, el, ms * 0.001 * sr, taps, block))
            .collect();
        let rc = REFLECTIONS.len();
        let mut refl_mix = vec![vec![0f32; layout.count()]; rc];
        fill_refl_mix(&mut refl_mix, &speakers);

        let lengths = [1031usize, 1327, 1523, 1801]; // samples at 48 kHz, mutually prime
        const RT60: f64 = 0.35;
        let mut fdn: [Vec<f32>; 4] = Default::default();
        let mut fdn_gain = [0f32; 4];
        for i in 0..4 {
            let len = ((lengths[i] as f64 * (sr / 48000.0)) as usize) | 1;
            fdn[i] = vec![0.0; len];
            fdn_gain[i] = 10f64.powf(-3.0 * len as f64 / (RT60 * sr)) as f32;
        }
        let timbre = timbre_for(&set, &layout, &resolved, sample_rate);
        settings.spatial.register(sample_rate, taps);
        let generation = settings.spatial.generation();
        let ch = layout.count();

        let mut r = HrtfBinaural {
            sr,
            block,
            taps,
            map,
            resolved,
            head,
            generation,
            settings,
            set,
            speakers,
            reflections,
            refl_mix,
            refl_lp: vec![0.0; rc],
            refl_lp_coef: (1.0 - (-2.0 * PI * 5000.0 / sr).exp()) as f32,
            ch_gain: vec![1.0; ch],
            ch_gain_inc: vec![0.0; ch],
            ch_gain_end: vec![1.0; ch],
            ch_gain_target: vec![1.0; ch],
            mix_l: vec![0.0; block],
            mix_r: vec![0.0; block],
            scratch_l: vec![0.0; block],
            scratch_r: vec![0.0; block],
            lfe: vec![0.0; block],
            mono: vec![0.0; block],
            pos: 0,
            block_left: 0,
            primed: false,
            room: 0.0,
            room_was_on: false,
            timbre,
            match_was_on: false,
            outgoing: None,
            fade_len: ((PROFILE_FADE_S * sr) as usize).max(1),
            fade_left: 0,
            fdn,
            fdn_pos: [0; 4],
            fdn_gain,
            fdn_lp: [0.0; 4],
            pre_delay: vec![0.0; (0.020 * sr) as usize],
            pre_pos: 0,
            speaker_gain: SPEAKER_GAIN,
            lfe_gain: 0.5,
            layout,
        };
        let initial = r.resolved;
        r.apply_layout(&initial);
        Ok(r)
    }

    /// Takes a new layout: positions, gains, distance cues. Allocation-free.
    fn apply_layout(&mut self, r: &ResolvedLayout) {
        self.resolved = *r;
        let mut moved = false;
        for ch in 0..self.layout.count() {
            let p = self.map.place(ch, r);
            self.ch_gain_target[ch] = (p.gain * layouts::distance_gain(p.distance)) as f32;
            let Some(s) = self.speakers[ch].as_mut() else {
                continue;
            };
            if (s.az - p.azimuth).abs() > 1e-9 || (s.el - p.elevation).abs() > 1e-9 {
                s.az = p.azimuth;
                s.el = p.elevation;
                s.force = true;
                moved = true;
            }
            s.distance = p.distance;
            s.air_a = if r.air_absorption {
                layouts::air_coefficient(p.distance, self.sr)
            } else {
                1.0
            };
            s.dist_delay_target = if r.propagation_delay {
                (layouts::propagation_delay_s(p.distance) * self.sr).min(MAX_DELAY / 2.0)
            } else {
                0.0
            };
        }
        if moved {
            fill_refl_mix(&mut self.refl_mix, &self.speakers);
        }
    }

    /// Takes a new ear profile prepared on the control thread. Allocation-free: the old
    /// set and tone match leave in the bundle, which goes back to be freed there.
    fn apply_profile(&mut self, mut b: Box<ProfileBundle>) {
        let spatial = &self.settings.spatial;
        if b.set.taps != self.taps || b.set.sample_rate != self.set.sample_rate {
            spatial.note_profile(false);
            let _ = spatial.profiles.retire(b); // the slot is free: we just took this
            return;
        }
        std::mem::swap(&mut self.set, &mut b.set);
        let can_fade = b.timbre.take_state_from(&self.timbre);
        std::mem::swap(&mut self.timbre, &mut b.timbre);
        for s in self
            .speakers
            .iter_mut()
            .flatten()
            .chain(self.reflections.iter_mut())
        {
            s.force = true;
        }
        spatial.note_profile(true);
        if can_fade {
            self.fade_left = self.fade_len;
            self.outgoing = Some(b);
        } else {
            let _ = spatial.profiles.retire(b);
        }
    }

    fn update_targets(&mut self, snap: bool) {
        // Changes from the control thread.
        let settings = self.settings.clone();
        if let Some(r) = settings.spatial.layouts.take() {
            self.apply_layout(&r);
            let _ = settings.spatial.layouts.retire(r);
        }
        if self.fade_left == 0 {
            if let Some(old) = self.outgoing.take() {
                if let Err(old) = settings.spatial.profiles.retire(old) {
                    self.outgoing = Some(old); // the control side has not collected yet
                }
            }
        }
        if self.outgoing.is_none() {
            if let Some(b) = settings.spatial.profiles.take() {
                self.apply_profile(b);
            }
        }

        let (yaw, pitch, roll) = self.head.get_pose(self.block as f64 / self.sr);
        let target_room = self.settings.room();
        self.room = if snap {
            target_room
        } else {
            self.room + (target_room - self.room) * 0.05
        };
        if target_room == 0.0 && self.room < 0.001 {
            self.room = 0.0;
        }
        let room_on = self.room > 0.0;
        let near = self.resolved.near_field;
        let (set, block) = (&self.set, self.block);
        for s in self.speakers.iter_mut().flatten() {
            aim(set, block, s, yaw, pitch, roll, snap, near);
        }
        if room_on {
            let snap_refl = snap || !self.room_was_on;
            for s in self.reflections.iter_mut() {
                aim(set, block, s, yaw, pitch, roll, snap_refl, false);
            }
        } else if self.room_was_on {
            // Room just switched off: forget the old tail so it cannot replay later.
            for s in self.reflections.iter_mut() {
                s.hist_l.fill(0.0);
                s.hist_r.fill(0.0);
                s.fading = false;
            }
            for i in 0..4 {
                self.fdn[i].fill(0.0);
                self.fdn_lp[i] = 0.0;
            }
            self.pre_delay.fill(0.0);
        }
        self.room_was_on = room_on;

        // Channel gains ramp from where the last ramp ended to the new target.
        let inv = 1.0 / block as f32;
        for ch in 0..self.ch_gain.len() {
            let target = self.ch_gain_target[ch];
            if snap {
                self.ch_gain[ch] = target;
                self.ch_gain_inc[ch] = 0.0;
            } else {
                self.ch_gain[ch] = self.ch_gain_end[ch];
                self.ch_gain_inc[ch] = (target - self.ch_gain[ch]) * inv;
            }
            self.ch_gain_end[ch] = target;
        }
    }

    fn render_chunk(&mut self, input: &[f32], offset: usize, n: usize, output: &mut [f32]) {
        let ch = self.layout.count();
        let spk_gain = self.speaker_gain as f32;
        let lfe_gain = self.lfe_gain as f32;
        let room_on = self.room > 0.0;
        let fade_from = self.block - self.block_left; // samples of this block already done
        self.mix_l[..n].fill(0.0);
        self.mix_r[..n].fill(0.0);

        // 1. Feed the delay lines.
        for f in 0..n {
            let in_base = (offset + f) * ch;
            let p = (self.pos + f) & LINE_MASK;
            let (mut lfe, mut mono) = (0f32, 0f32);
            for sp in 0..ch {
                let g = self.ch_gain[sp];
                self.ch_gain[sp] = g + self.ch_gain_inc[sp];
                let mut x = input[in_base + sp] * g;
                match self.speakers[sp].as_mut() {
                    None => lfe += x * lfe_gain,
                    Some(s) => {
                        x *= spk_gain;
                        s.air_z += s.air_a * (x - s.air_z); // passes x through when off
                        s.line[p] = s.air_z;
                        mono += s.air_z;
                    }
                }
            }
            self.lfe[f] = lfe;
            self.mono[f] = mono;
            for r in 0..self.reflections.len() {
                let mut v = 0f32;
                let mix = &self.refl_mix[r];
                for (m, s) in mix[..ch].iter().zip(&self.speakers[..ch]) {
                    if let Some(s) = s {
                        v += m * s.line[p];
                    }
                }
                self.refl_lp[r] += self.refl_lp_coef * (v - self.refl_lp[r]); // walls absorb the top end
                self.reflections[r].line[p] = self.refl_lp[r];
            }
        }

        // 2. Each source: per-ear delay, then the ear response.
        let (taps, pos, block) = (self.taps, self.pos, self.block);
        for s in self.speakers.iter_mut().flatten() {
            render_source(
                s,
                n,
                1.0,
                taps,
                pos,
                fade_from,
                block,
                &mut self.mix_l,
                &mut self.mix_r,
            );
        }
        if room_on {
            let g = REFLECTION_GAIN * self.room;
            for s in self.reflections.iter_mut() {
                render_source(
                    s,
                    n,
                    g,
                    taps,
                    pos,
                    fade_from,
                    block,
                    &mut self.mix_l,
                    &mut self.mix_r,
                );
            }
        } else {
            for s in self.reflections.iter_mut() {
                s.delay_l += s.inc_l * n as f64;
                s.delay_r += s.inc_r * n as f64;
            }
        }

        // 3. Diffuse tail, subwoofer and output.
        let tail = TAIL_GAIN * self.room;
        for f in 0..n {
            let mut l = self.mix_l[f] + self.lfe[f];
            let mut r = self.mix_r[f] + self.lfe[f];
            if room_on {
                let fed = self.pre_delay[self.pre_pos];
                self.pre_delay[self.pre_pos] = self.mono[f];
                self.pre_pos += 1;
                if self.pre_pos == self.pre_delay.len() {
                    self.pre_pos = 0;
                }
                let (y0, y1, y2, y3) = (self.tap(0), self.tap(1), self.tap(2), self.tap(3));
                let (a, b, c, d) = (y0 + y1, y0 - y1, y2 + y3, y2 - y3);
                self.push(0, fed + self.fdn_gain[0] * 0.5 * (a + c));
                self.push(1, fed + self.fdn_gain[1] * 0.5 * (b + d));
                self.push(2, fed + self.fdn_gain[2] * 0.5 * (a - c));
                self.push(3, fed + self.fdn_gain[3] * 0.5 * (b - d));
                l += tail * (y0 + y2);
                r += tail * (y1 + y3);
            }
            self.mix_l[f] = l;
            self.mix_r[f] = r;
        }

        // 4. Tone and level match, the same for both ears. After a profile change the
        // old match fades out over PROFILE_FADE_S.
        let do_match = self.settings.match_direct() && !self.timbre.taps.is_empty();
        if do_match && !self.match_was_on {
            self.timbre.reset();
        }
        self.match_was_on = do_match;
        let fading = self.fade_left > 0;
        if do_match && fading {
            if let Some(old) = self.outgoing.as_mut() {
                self.scratch_l[..n].copy_from_slice(&self.mix_l[..n]);
                self.scratch_r[..n].copy_from_slice(&self.mix_r[..n]);
                old.timbre
                    .process(&mut self.scratch_l, &mut self.scratch_r, n);
                self.timbre.process(&mut self.mix_l, &mut self.mix_r, n);
                let done = self.fade_len - self.fade_left;
                let inv = 1.0 / self.fade_len as f32;
                for f in 0..n {
                    let w = ((done + f + 1) as f32 * inv).min(1.0);
                    self.mix_l[f] = self.scratch_l[f] + (self.mix_l[f] - self.scratch_l[f]) * w;
                    self.mix_r[f] = self.scratch_r[f] + (self.mix_r[f] - self.scratch_r[f]) * w;
                }
            } else {
                self.timbre.process(&mut self.mix_l, &mut self.mix_r, n);
            }
        } else if do_match {
            self.timbre.process(&mut self.mix_l, &mut self.mix_r, n);
        }
        if fading {
            self.fade_left = self.fade_left.saturating_sub(n);
        }
        for f in 0..n {
            let o = (offset + f) * 2;
            output[o] = limit(self.mix_l[f]);
            output[o + 1] = limit(self.mix_r[f]);
        }
        self.pos = (self.pos + n) & LINE_MASK;
    }

    #[inline]
    fn tap(&mut self, i: usize) -> f32 {
        let y = self.fdn[i][self.fdn_pos[i]];
        self.fdn_lp[i] += 0.45 * (y - self.fdn_lp[i]); // high frequencies die away faster
        self.fdn_lp[i]
    }

    #[inline]
    fn push(&mut self, i: usize, v: f32) {
        let p = self.fdn_pos[i];
        self.fdn[i][p] = v;
        self.fdn_pos[i] = if p + 1 == self.fdn[i].len() { 0 } else { p + 1 };
    }
}

impl Drop for HrtfBinaural {
    fn drop(&mut self) {
        self.settings.spatial.unregister(self.generation);
    }
}

#[allow(clippy::too_many_arguments)]
fn aim(
    set: &HrtfSet,
    block: usize,
    s: &mut Source,
    yaw: f64,
    pitch: f64,
    roll: f64,
    snap: bool,
    near_field: bool,
) {
    let (hx, hy, hz) = to_head_frame(s.az, s.el, yaw, pitch, roll);
    let cos_moved = hx * s.dir.0 + hy * s.dir.1 + hz * s.dir.2;
    let renew = snap || s.force || cos_moved < (FILTER_UPDATE_DEG * PI / 180.0).cos();
    s.fading = false;
    if renew {
        if !snap {
            // Keep the old responses for the crossfade.
            std::mem::swap(&mut s.h_l, &mut s.p_l);
            std::mem::swap(&mut s.h_r, &mut s.p_r);
            s.fading = true;
        }
        let az = hx.atan2(hz) * 180.0 / PI;
        let el = hy.clamp(-1.0, 1.0).asin() * 180.0 / PI;
        let (dl, dr) = set.interpolate(az, el, &mut s.h_l, &mut s.h_r);
        s.itd_l = dl;
        s.itd_r = dr;
        s.dir = (hx, hy, hz);
        s.force = false;
    }

    // Distance delay glides toward its target, never faster than DELAY_SLEW.
    let step = DELAY_SLEW * block as f64;
    s.dist_delay = if snap {
        s.dist_delay_target
    } else {
        s.dist_delay + (s.dist_delay_target - s.dist_delay).clamp(-step, step)
    };
    let common = MIN_DELAY + s.extra_delay + s.dist_delay;
    let dl = (s.itd_l + common).min(MAX_DELAY);
    let dr = (s.itd_r + common).min(MAX_DELAY);
    if snap {
        s.delay_l = dl;
        s.delay_r = dr;
        s.inc_l = 0.0;
        s.inc_r = 0.0;
    } else {
        s.inc_l = (dl - s.delay_l) / block as f64;
        s.inc_r = (dr - s.delay_r) / block as f64;
    }

    // Near-field level difference: the nearer ear (hx > 0 is the right) louder.
    let ild = if near_field {
        layouts::near_field_ild_db(s.distance, hx)
    } else {
        0.0
    };
    let half = (ild / 40.0) * if hx >= 0.0 { 1.0 } else { -1.0 }; // dB/20, split half each way
    let (tl, tr) = (10f64.powf(-half) as f32, 10f64.powf(half) as f32);
    if snap {
        s.ear_l = tl;
        s.ear_r = tr;
        s.ear_inc_l = 0.0;
        s.ear_inc_r = 0.0;
    } else {
        s.ear_inc_l = (tl - s.ear_l) / block as f32;
        s.ear_inc_r = (tr - s.ear_r) / block as f32;
    }
}

#[allow(clippy::too_many_arguments)]
fn render_source(
    s: &mut Source,
    n: usize,
    gain: f32,
    taps: usize,
    pos: usize,
    fade_from: usize,
    block: usize,
    mix_l: &mut [f32],
    mix_r: &mut [f32],
) {
    let h = taps - 1;
    for f in 0..n {
        let p = pos + f;
        s.hist_l[h + f] = read_delayed(&s.line, p, s.delay_l);
        s.hist_r[h + f] = read_delayed(&s.line, p, s.delay_r);
        s.delay_l += s.inc_l;
        s.delay_r += s.inc_r;
    }
    let inv = 1.0 / block as f32;
    for f in 0..n {
        let (hl, hr) = (&s.hist_l[f..f + taps], &s.hist_r[f..f + taps]);
        let mut yl = dot(&s.h_l, hl);
        let mut yr = dot(&s.h_r, hr);
        if s.fading {
            let w = (fade_from + f + 1) as f32 * inv;
            let (ol, or) = (dot(&s.p_l, hl), dot(&s.p_r, hr));
            yl = ol + (yl - ol) * w;
            yr = or + (yr - or) * w;
        }
        mix_l[f] += gain * yl * s.ear_l;
        mix_r[f] += gain * yr * s.ear_r;
        s.ear_l += s.ear_inc_l;
        s.ear_r += s.ear_inc_r;
    }
    s.hist_l.copy_within(n..n + h, 0);
    s.hist_r.copy_within(n..n + h, 0);
}

/// Reads the line at a fractional delay with 4-point interpolation.
#[inline]
fn read_delayed(line: &[f32], pos: usize, delay: f64) -> f32 {
    let whole = delay as usize;
    let t = (delay - whole as f64) as f32;
    let b = pos.wrapping_sub(whole);
    let p0 = line[b.wrapping_add(1) & LINE_MASK];
    let p1 = line[b & LINE_MASK];
    let p2 = line[b.wrapping_sub(1) & LINE_MASK];
    let p3 = line[b.wrapping_sub(2) & LINE_MASK];
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let bb = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * t + bb) * t + c) * t + p1
}

/// Dot product written in eight independent lanes so it vectorises.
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

impl Renderer for HrtfBinaural {
    fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]) {
        let mut done = 0;
        while done < frames {
            if self.block_left == 0 {
                let snap = !self.primed;
                self.update_targets(snap);
                self.primed = true;
                self.block_left = self.block;
            }
            let n = (frames - done).min(self.block_left);
            self.render_chunk(input, done, n, output);
            done += n;
            self.block_left -= n;
        }
    }

    /// The delay line's fixed offset (`MIN_DELAY`), the responses' pre-roll, the nearer
    /// ear's delay for a source straight ahead and, while the tone match is on, the centre
    /// of its linear-phase filter. Propagation delay (off by default) is a chosen effect,
    /// not processing delay, and is left out.
    fn latency_frames(&self) -> f64 {
        let matched = self.settings.match_direct() && !self.timbre.taps.is_empty();
        let timbre = if matched { self.timbre.latency() } else { 0 };
        MIN_DELAY + self.set.pre_roll as f64 + self.set.front_delay + timbre as f64
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dsp::layouts::{SpatialConfig, SpeakerConfig};
    use crate::dsp::{FixedHead, Rng};
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Heap operations (allocations and frees) `f` makes on this thread, counted by the
    /// crate's one test allocator (dsp/fx/chain.rs `alloc_probe`).
    pub(crate) fn heap_ops<R>(f: impl FnOnce() -> R) -> (R, usize) {
        let before = crate::dsp::fx::chain::alloc_probe::ops();
        let r = f();
        (
            r,
            (crate::dsp::fx::chain::alloc_probe::ops() - before) as usize,
        )
    }

    /// A head turning at a constant rate (degrees per second of audio).
    struct Turning {
        rate: f64,
        t: AtomicU64,
    }
    impl HeadProvider for Turning {
        fn get_pose(&self, dt: f64) -> (f64, f64, f64) {
            let t = f64::from_bits(self.t.load(Ordering::Relaxed)) + dt;
            self.t.store(t.to_bits(), Ordering::Relaxed);
            (self.rate * t, 0.0, 0.0)
        }
    }

    fn make(
        layout: SpeakerLayout,
        head: Arc<dyn HeadProvider>,
        settings: Arc<RenderSettings>,
    ) -> HrtfBinaural {
        HrtfBinaural::new(48000, layout, head, settings).unwrap()
    }

    fn quiet_settings() -> Arc<RenderSettings> {
        let s = Arc::new(RenderSettings::with_room(0.0));
        s.set_match_direct(false);
        s
    }

    fn noise(ch: usize, frames: usize, only: Option<usize>) -> Vec<f32> {
        let mut rng = Rng::new(5);
        let mut v = vec![0f32; frames * ch];
        for f in 0..frames {
            for c in 0..ch {
                if only.map(|o| o == c).unwrap_or(true) {
                    v[f * ch + c] = (rng.signed() * 0.3) as f32;
                }
            }
        }
        v
    }

    fn energy(out: &[f32], ear: usize, from: usize) -> f64 {
        out.chunks(2)
            .skip(from)
            .map(|s| (s[ear] as f64).powi(2))
            .sum::<f64>()
            .max(1e-30)
    }

    /// (ILD dB right minus left, lag of right ear vs left in samples).
    fn cues(out: &[f32]) -> (f64, i32) {
        let n = out.len() / 2;
        let ild = 10.0 * (energy(out, 1, 1000) / energy(out, 0, 1000)).log10();
        let (mut best, mut lag_best) = (f64::MIN, 0);
        for lag in -48i32..=48 {
            let mut acc = 0.0;
            for i in 1000..n - 64 {
                acc += out[i * 2] as f64 * out[((i as i32 + lag) as usize) * 2 + 1] as f64;
            }
            if acc > best {
                best = acc;
                lag_best = lag;
            }
        }
        (ild, lag_best)
    }

    fn render(r: &mut HrtfBinaural, input: &[f32], ch: usize) -> Vec<f32> {
        let frames = input.len() / ch;
        let mut out = vec![0f32; frames * 2];
        // Uneven packets, as capture delivers.
        let mut done = 0;
        for (i, size) in [480usize, 7, 333, 1024].iter().cycle().enumerate() {
            if done >= frames || i > 100000 {
                break;
            }
            let n = (*size).min(frames - done);
            r.process(
                &input[done * ch..(done + n) * ch],
                n,
                &mut out[done * 2..(done + n) * 2],
            );
            done += n;
        }
        out
    }

    /// Where a rendered impulse first reaches 15% of its peak (the onset rule the set
    /// uses), in either ear, with the crossing interpolated.
    fn arrival(out: &[f32]) -> f64 {
        let ear = |e: usize| -> f64 {
            let x: Vec<f32> = out.chunks(2).map(|f| f[e].abs()).collect();
            let thr = 0.15 * x.iter().fold(0f32, |m, &v| m.max(v));
            let i = x.iter().position(|&v| v >= thr).unwrap();
            if i == 0 {
                return 0.0;
            }
            (i - 1) as f64 + ((thr - x[i - 1]) / (x[i] - x[i - 1])).clamp(0.0, 1.0) as f64
        };
        ear(0).min(ear(1))
    }

    #[test]
    fn latency_is_where_a_front_impulse_arrives() {
        for rate in [44100u32, 48000, 96000] {
            let settings = quiet_settings();
            let new = || {
                HrtfBinaural::new(
                    rate,
                    SpeakerLayout::single(0.0),
                    Arc::new(FixedHead::default()),
                    settings.clone(),
                )
                .unwrap()
            };
            let mut r = new();
            assert_eq!(
                r.set.pre_roll,
                (6.0 / 44100.0 * rate as f64).round() as usize
            );
            let mut impulse = vec![0f32; rate as usize / 10];
            impulse[0] = 1.0;
            let off = r.latency_frames();
            let without = render(&mut r, &impulse, 1);
            let onset = arrival(&without);
            // within two samples: the 4-point interpolator spreads a fractional delay over
            // the samples around it, so the 15% crossing lands up to ~1.5 samples early
            assert!(
                (onset - off).abs() <= 2.0,
                "{} Hz: onset {:.2}, reported {:.2}",
                rate,
                onset,
                off
            );
            assert!(
                off < 0.6e-3 * rate as f64,
                "{} Hz: {:.2} samples is not just filter offsets",
                rate,
                off
            );
            // The tone match (on by default) is a linear-phase FIR: its centre comes on top.
            settings.set_match_direct(true);
            let mut r = new();
            let on = r.latency_frames();
            assert_eq!(on - off, r.timbre.latency() as f64);
            assert_eq!(r.timbre.latency(), 256, "512 taps at every rate");
            // A symmetric filter delays by its centre: the cross-correlation of the output
            // with and without it peaks there.
            let with = render(&mut r, &impulse, 1);
            let lag = (200..320)
                .max_by(|&a, &b| {
                    let xc = |l: usize| {
                        (l..with.len() / 2)
                            .map(|n| with[2 * n] as f64 * without[2 * (n - l)] as f64)
                            .sum::<f64>()
                    };
                    xc(a).total_cmp(&xc(b))
                })
                .unwrap();
            assert_eq!(lag, 256, "{} Hz", rate);
            // switched off live, the figure follows at once
            settings.set_match_direct(false);
            assert_eq!(r.latency_frames(), off);
        }
    }

    #[test]
    fn direction_cues_left_right_and_elevated() {
        for (az, el, side) in [
            (90.0, 0.0, 1),
            (-90.0, 0.0, -1),
            (45.0, 45.0, 1),
            (-135.0, 45.0, -1),
            (0.0, 0.0, 0),
        ] {
            let mut layout = SpeakerLayout::single(az);
            layout.elevation[0] = el;
            let mut r = make(layout, Arc::new(FixedHead::default()), quiet_settings());
            let out = render(&mut r, &noise(1, 9600, None), 1);
            let (ild, lag) = cues(&out);
            match side {
                1 => assert!(
                    ild > 3.0 && lag < 0,
                    "az {} el {}: ild {:.1} lag {}",
                    az,
                    el,
                    ild,
                    lag
                ),
                -1 => assert!(
                    ild < -3.0 && lag > 0,
                    "az {} el {}: ild {:.1} lag {}",
                    az,
                    el,
                    ild,
                    lag
                ),
                _ => assert!(
                    ild.abs() < 0.5 && lag == 0,
                    "front: ild {:.1} lag {}",
                    ild,
                    lag
                ),
            }
        }
    }

    #[test]
    fn elevation_changes_the_spectrum() {
        // Same azimuth, ear level vs 45 degrees up: the ear response must differ.
        let spectrum = |el: f64| {
            let mut layout = SpeakerLayout::single(30.0);
            layout.elevation[0] = el;
            let mut r = make(layout, Arc::new(FixedHead::default()), quiet_settings());
            let mut input = vec![0f32; 4096];
            input[0] = 1.0;
            let out = render(&mut r, &input, 1);
            let left: Vec<f64> = out.chunks(2).map(|s| s[0] as f64).collect();
            let mut a: Vec<crate::dsp::fft::Complex> = left
                .iter()
                .take(1024)
                .map(|&v| crate::dsp::fft::Complex::new(v, 0.0))
                .collect();
            crate::dsp::fft::fft(&mut a, false);
            a.iter()
                .take(512)
                .map(|c| 10.0 * c.norm_sqr().max(1e-20).log10())
                .collect::<Vec<f64>>()
        };
        let (flat, up) = (spectrum(0.0), spectrum(45.0));
        // 4-14 kHz bins, where pinna cues live.
        let worst = (85..300)
            .map(|k| (flat[k] - up[k]).abs())
            .fold(0f64, f64::max);
        assert!(
            worst > 3.0,
            "elevation changes the left-ear spectrum by at most {:.1} dB",
            worst
        );
    }

    #[test]
    fn moving_head_has_no_zipper_noise() {
        // A 1 kHz tone from the front while the head turns 120 degrees per second: all
        // the energy must stay near 1 kHz. Filter switches without the crossfade put
        // clicks into the top octaves.
        const SR: usize = 48000;
        let n = SR;
        let input: Vec<f32> = (0..n)
            .map(|i| (0.3 * (2.0 * PI * 1000.0 * i as f64 / SR as f64).sin()) as f32)
            .collect();
        let head = Arc::new(Turning {
            rate: 120.0,
            t: AtomicU64::new(0f64.to_bits()),
        });
        let mut r = make(SpeakerLayout::single(0.0), head, quiet_settings());
        let out = render(&mut r, &input, 1);
        for ear in 0..2 {
            let x: Vec<f64> = out.chunks(2).map(|s| s[ear] as f64).collect();
            let (mut total, mut high) = (0.0, 0.0);
            let win = 4096;
            let mut start = 4096;
            while start + win <= n {
                let mut a: Vec<crate::dsp::fft::Complex> = (0..win)
                    .map(|i| {
                        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / (win - 1) as f64).cos();
                        crate::dsp::fft::Complex::new(x[start + i] * w, 0.0)
                    })
                    .collect();
                crate::dsp::fft::fft(&mut a, false);
                for (k, c) in a.iter().enumerate().take(win / 2).skip(1) {
                    let p = c.norm_sqr();
                    total += p;
                    if k * SR / win > 4000 {
                        high += p;
                    }
                }
                start += win;
            }
            let db = 10.0 * (high / total).log10();
            // Measured: -96 dB (left) and -88 dB (right) with the crossfade; switching the
            // responses abruptly instead gives -79 and -65 dB.
            assert!(
                db < -80.0,
                "ear {}: energy above 4 kHz is {:.1} dB of the total",
                ear,
                db
            );
        }
    }

    #[test]
    fn distance_attenuates_and_is_capped() {
        let level = |distance: f64| {
            let settings = quiet_settings();
            let mut c = SpatialConfig {
                air_absorption: false,
                ..Default::default()
            };
            c.speakers.push(SpeakerConfig {
                channel: "FL".into(),
                distance,
                ..Default::default()
            });
            settings
                .spatial
                .publish_layout(c.validated().unwrap().resolve());
            let mut r = make(
                SpeakerLayout::from_mask(2, 0x3),
                Arc::new(FixedHead::default()),
                settings,
            );
            let out = render(&mut r, &noise(2, 9600, Some(0)), 2);
            10.0 * (energy(&out, 0, 1000) + energy(&out, 1, 1000)).log10()
        };
        let reference = level(2.0);
        assert!(
            (level(4.0) - reference + 6.02).abs() < 0.1,
            "4 m: {:.2}",
            level(4.0) - reference
        );
        assert!((level(8.0) - reference + 12.04).abs() < 0.1);
        // Below 0.5 m the level stops rising: +12 dB at most. (Compare with the limiter out
        // of the way: these levels stay below its 0.8 threshold.)
        assert!((level(0.25) - level(0.5)).abs() < 0.1);
    }

    #[test]
    fn air_absorption_only_softens_distant_treble() {
        let tilt = |distance: f64, air: bool| {
            let settings = quiet_settings();
            let mut c = SpatialConfig {
                air_absorption: air,
                ..Default::default()
            };
            c.speakers.push(SpeakerConfig {
                channel: "FL".into(),
                distance,
                ..Default::default()
            });
            settings
                .spatial
                .publish_layout(c.validated().unwrap().resolve());
            let mut r = make(
                SpeakerLayout::from_mask(2, 0x3),
                Arc::new(FixedHead::default()),
                settings,
            );
            let mut input = vec![0f32; 4096 * 2];
            input[0] = 1.0;
            let out = render(&mut r, &input, 2);
            let x: Vec<crate::dsp::fft::Complex> = out
                .chunks(2)
                .take(2048)
                .map(|s| crate::dsp::fft::Complex::new(s[0] as f64, 0.0))
                .collect();
            let mut a = x;
            crate::dsp::fft::fft(&mut a, false);
            let band = |lo: usize, hi: usize| (lo..hi).map(|k| a[k].norm_sqr()).sum::<f64>();
            // 10-16 kHz relative to 1-2 kHz, dB.
            10.0 * (band(427, 683) / band(43, 85)).log10()
        };
        assert!(
            (tilt(2.0, true) - tilt(2.0, false)).abs() < 0.01,
            "no change at the reference distance"
        );
        let loss = tilt(20.0, false) - tilt(20.0, true);
        assert!(
            loss > 1.0 && loss < 4.0,
            "20 m loses {:.2} dB of 10-16 kHz",
            loss
        );
    }

    #[test]
    fn near_field_boosts_level_difference() {
        let ild = |near: bool| {
            let settings = quiet_settings();
            let mut c = SpatialConfig {
                near_field: near,
                ..Default::default()
            };
            c.speakers.push(SpeakerConfig {
                channel: "FR".into(),
                distance: 0.3,
                ..Default::default()
            });
            settings
                .spatial
                .publish_layout(c.validated().unwrap().resolve());
            let mut r = make(
                SpeakerLayout::from_mask(2, 0x3),
                Arc::new(FixedHead::default()),
                settings,
            );
            // Quiet input: at 0.3 m the level is +12 dB, and the output limiter must not
            // squeeze the louder ear.
            let input: Vec<f32> = noise(2, 9600, Some(1)).iter().map(|v| v * 0.1).collect();
            let out = render(&mut r, &input, 2);
            cues(&out).0
        };
        let gain = ild(true) - ild(false);
        let want = layouts::near_field_ild_db(0.3, (30f64).to_radians().sin());
        assert!(
            (gain - want).abs() < 0.2,
            "boost {:.2} dB, expected {:.2}",
            gain,
            want
        );
    }

    #[test]
    fn propagation_delay_is_off_by_default_and_delays_when_on() {
        let onset = |delay: bool| {
            let settings = quiet_settings();
            let mut c = SpatialConfig {
                propagation_delay: delay,
                air_absorption: false,
                ..Default::default()
            };
            c.speakers.push(SpeakerConfig {
                channel: "FL".into(),
                distance: 5.43,
                ..Default::default()
            });
            settings
                .spatial
                .publish_layout(c.validated().unwrap().resolve());
            let mut r = make(
                SpeakerLayout::from_mask(2, 0x3),
                Arc::new(FixedHead::default()),
                settings,
            );
            let mut input = vec![0f32; 4096 * 2];
            input[0] = 1.0;
            let out = render(&mut r, &input, 2);
            out.chunks(2).position(|s| s[0].abs() > 1e-4).unwrap()
        };
        // 3.43 m beyond the reference at 343 m/s = 10 ms = 480 samples.
        let extra = onset(true) as i64 - onset(false) as i64;
        assert!((extra - 480).abs() <= 1, "extra delay {} samples", extra);
    }

    #[test]
    fn live_layout_change_moves_and_mutes_without_reallocating() {
        let settings = quiet_settings();
        let mut r = make(
            SpeakerLayout::from_mask(2, 0x3),
            Arc::new(FixedHead::default()),
            settings.clone(),
        );
        let input = noise(2, 48000, Some(0)); // only FL plays
        let mut out = vec![0f32; 48000 * 2];
        r.process(&input[..9600 * 2], 9600, &mut out[..9600 * 2]);
        assert!(cues(&out[..9600 * 2]).0 < -3.0, "FL starts on the left");
        // Move FL to the right side, live.
        let mut c = SpatialConfig::for_preset("Stereo").unwrap();
        c.speakers[0].azimuth = 80.0;
        settings
            .spatial
            .publish_layout(c.clone().validated().unwrap().resolve());
        let (_, ops) = heap_ops(|| {
            r.process(
                &input[9600 * 2..19200 * 2],
                9600,
                &mut out[9600 * 2..19200 * 2],
            )
        });
        assert_eq!(ops, 0, "the audio thread must not allocate or free");
        assert!(
            cues(&out[9600 * 2..19200 * 2]).0 > 3.0,
            "FL moved to the right"
        );
        // The change is smooth: no sample-to-sample jump bigger than the signal's own.
        let max_step = |seg: &[f32]| {
            seg.chunks(2)
                .collect::<Vec<_>>()
                .windows(2)
                .map(|w| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs()))
                .fold(0f32, f32::max)
        };
        let around = &out[(9600 - 256) * 2..(9600 + 256) * 2];
        assert!(max_step(around) <= 1.5 * max_step(&out[2000 * 2..9000 * 2]));
        // Mute it: silence after the ramp.
        c.speakers[0].mute = true;
        settings
            .spatial
            .publish_layout(c.validated().unwrap().resolve());
        r.process(
            &input[19200 * 2..28800 * 2],
            9600,
            &mut out[19200 * 2..28800 * 2],
        );
        let tail =
            energy(&out[24000 * 2..28800 * 2], 0, 0) + energy(&out[24000 * 2..28800 * 2], 1, 0);
        assert!(tail < 1e-12, "muted speaker still sounds: {}", tail);
        settings.spatial.collect();
    }

    #[test]
    fn live_profile_switch_is_applied_smoothly_and_rejects_mismatches() {
        let settings = Arc::new(RenderSettings::with_room(0.15));
        let layout = SpeakerLayout::from_mask(2, 0x3);
        let mut r = make(
            layout.clone(),
            Arc::new(FixedHead { yaw: 10.0 }),
            settings.clone(),
        );
        let input = noise(2, 48000, None);
        let mut out = vec![0f32; 48000 * 2];
        r.process(&input[..9600 * 2], 9600, &mut out[..9600 * 2]);

        // The same profile prepared again is a valid swap (same taps and rate); a
        // profile prepared for another rate is rejected.
        let resolved = settings.spatial.current_layout();
        let wrong =
            ProfileBundle::prepare(crate::dsp::hrtf_set::BUILT_IN, 44100, &layout, &resolved)
                .unwrap();
        settings.spatial.publish_profile(wrong);
        r.process(
            &input[9600 * 2..12000 * 2],
            2400,
            &mut out[9600 * 2..12000 * 2],
        );
        assert_eq!(settings.spatial.profile_counts(), (0, 1));
        settings.spatial.collect();

        let good =
            ProfileBundle::prepare(crate::dsp::hrtf_set::BUILT_IN, 48000, &layout, &resolved)
                .unwrap();
        settings.spatial.publish_profile(good);
        let (_, ops) = heap_ops(|| {
            r.process(
                &input[12000 * 2..24000 * 2],
                12000,
                &mut out[12000 * 2..24000 * 2],
            )
        });
        assert_eq!(ops, 0, "the audio thread must not allocate or free");
        assert_eq!(settings.spatial.profile_counts(), (1, 1));
        // Swapping to identical data must not disturb the output at all (beyond float
        // rounding): the crossfades blend equal signals.
        let mut reference = make(
            layout,
            Arc::new(FixedHead { yaw: 10.0 }),
            Arc::new(RenderSettings::with_room(0.15)),
        );
        let mut want = vec![0f32; 48000 * 2];
        reference.process(&input[..24000 * 2], 24000, &mut want[..24000 * 2]);
        let worst = out[..24000 * 2]
            .iter()
            .zip(&want[..24000 * 2])
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            worst < 1e-4,
            "a same-profile swap changed the output by {}",
            worst
        );
        settings.spatial.collect();
    }

    #[test]
    fn steady_processing_does_not_allocate() {
        let settings = Arc::new(RenderSettings::with_room(0.3));
        let head = Arc::new(Turning {
            rate: 45.0,
            t: AtomicU64::new(0f64.to_bits()),
        });
        let mut r =
            HrtfBinaural::new(48000, SpeakerLayout::from_mask(8, 0x63F), head, settings).unwrap();
        let input = noise(8, 9600, None);
        let mut out = vec![0f32; 9600 * 2];
        r.process(&input, 9600, &mut out);
        let (_, ops) = heap_ops(|| r.process(&input, 9600, &mut out));
        assert_eq!(ops, 0);
    }
}
