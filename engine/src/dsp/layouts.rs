//! Speaker layouts: presets (Stereo, Quadraphonic, 5.1, 7.1, 7.1.4), custom layouts,
//! per-speaker azimuth, elevation, distance, gain, mute and solo, and the distance model
//! settings. Saved in settings.json under `Spatial` (see `SpatialConfig`).
//!
//! How a layout meets the audio: every input channel the capture device delivers has a
//! Windows speaker position (FL, FR, FC, LFE, BL, ... from its channel mask). A layout
//! says where each of those channels' virtual speakers stands. With the default preset,
//! `Auto`, the positions are the engine's usual ones for the device's mask and only the
//! per-speaker gain, mute, solo and distance adjustments apply. With any other preset or
//! a custom layout, each input channel plays from the layout speaker of the same name;
//! an input channel the layout has no speaker for is silent (for example the surrounds
//! of a 7.1 source with the Stereo preset). 5.1 sources that label their surrounds BL/BR
//! instead of SL/SR (and the other way round) are matched to whichever pair the layout
//! has. Channels without a Windows position (the test sound's single source, extra
//! unnamed channels) are not affected by the layout.
//!
//! The control thread resolves a config into a fixed-size `ResolvedLayout` and posts it
//! through `SpatialLive`; the renderer picks it up between blocks without allocating.

use super::handoff::Mailbox;
use super::SpeakerLayout;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

/// Windows speaker positions, in channel-mask bit order.
pub const CHANNEL_NAMES: [&str; 18] = [
    "FL", "FR", "FC", "LFE", "BL", "BR", "FLC", "FRC", "BC", "SL", "SR", "TC", "TFL", "TFC", "TFR",
    "TBL", "TBC", "TBR",
];

/// Distance at which a speaker plays at its unmodified level (metres). Every preset puts
/// its speakers here, so the default layout sounds exactly as before.
pub const REFERENCE_DISTANCE: f64 = 2.0;
pub const MIN_DISTANCE: f64 = 0.25;
pub const MAX_DISTANCE: f64 = 20.0;
/// The 1/r level law stops rising below this distance: at most +12 dB over the
/// reference level.
pub const LEVEL_FLOOR_DISTANCE: f64 = 0.5;
pub const MIN_GAIN_DB: f64 = -60.0;
pub const MAX_GAIN_DB: f64 = 12.0;

pub const PRESETS: [&str; 7] = [
    "Auto",
    "Stereo",
    "Quadraphonic",
    "5.1",
    "7.1",
    "7.1.4",
    "Custom",
];

/// The mask bit of a Windows channel name, if it is one.
pub fn channel_bit(name: &str) -> Option<usize> {
    CHANNEL_NAMES.iter().position(|n| *n == name)
}

/// 5.1 sources use either BL/BR or SL/SR for their surrounds.
fn alias_bit(bit: usize) -> Option<usize> {
    match bit {
        4 => Some(9),
        5 => Some(10),
        9 => Some(4),
        10 => Some(5),
        _ => None,
    }
}

/// One speaker as saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SpeakerConfig {
    /// A Windows channel name: FL, FR, FC, LFE, BL, BR, FLC, FRC, BC, SL, SR, TC, TFL,
    /// TFC, TFR, TBL, TBC, TBR.
    pub channel: String,
    /// Degrees, positive to the right, -180 to 180.
    pub azimuth: f64,
    /// Degrees, positive up, -90 to 90.
    pub elevation: f64,
    /// Metres from the listener.
    pub distance: f64,
    pub gain_db: f64,
    pub mute: bool,
    pub solo: bool,
}

impl Default for SpeakerConfig {
    fn default() -> Self {
        SpeakerConfig {
            channel: String::new(),
            azimuth: 0.0,
            elevation: 0.0,
            distance: REFERENCE_DISTANCE,
            gain_db: 0.0,
            mute: false,
            solo: false,
        }
    }
}

fn spk(channel: &str, azimuth: f64, elevation: f64) -> SpeakerConfig {
    SpeakerConfig {
        channel: channel.into(),
        azimuth,
        elevation,
        ..Default::default()
    }
}

/// The speakers of a named preset (none for Auto and Custom).
pub fn preset_speakers(preset: &str) -> Option<Vec<SpeakerConfig>> {
    let front = || vec![spk("FL", -30.0, 0.0), spk("FR", 30.0, 0.0)];
    let five = || {
        let mut v = front();
        // ITU-R BS.775 surround angle.
        v.extend([
            spk("FC", 0.0, 0.0),
            spk("LFE", 0.0, 0.0),
            spk("SL", -110.0, 0.0),
            spk("SR", 110.0, 0.0),
        ]);
        v
    };
    let seven = || {
        let mut v = front();
        // The positions the engine already uses for a 7.1 mask.
        v.extend([
            spk("FC", 0.0, 0.0),
            spk("LFE", 0.0, 0.0),
            spk("BL", -150.0, 0.0),
            spk("BR", 150.0, 0.0),
            spk("SL", -90.0, 0.0),
            spk("SR", 90.0, 0.0),
        ]);
        v
    };
    Some(match preset {
        "Stereo" => front(),
        "Quadraphonic" => vec![
            spk("FL", -45.0, 0.0),
            spk("FR", 45.0, 0.0),
            spk("BL", -135.0, 0.0),
            spk("BR", 135.0, 0.0),
        ],
        "5.1" => five(),
        "7.1" => seven(),
        "7.1.4" => {
            let mut v = seven();
            v.extend([
                spk("TFL", -45.0, 45.0),
                spk("TFR", 45.0, 45.0),
                spk("TBL", -135.0, 45.0),
                spk("TBR", 135.0, 45.0),
            ]);
            v
        }
        _ => return None,
    })
}

/// The speaker layout and distance model, saved in settings.json as `Spatial`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SpatialConfig {
    /// One of `PRESETS`.
    pub preset: String,
    /// The layout's speakers. For Auto: optional per-channel gain, mute, solo and
    /// distance adjustments (positions are ignored).
    pub speakers: Vec<SpeakerConfig>,
    /// Distant speakers lose a little treble (an approximate air-absorption cue).
    pub air_absorption: bool,
    /// Speakers closer than 1 m get a larger level difference between the ears.
    pub near_field: bool,
    /// Delay each speaker by its extra distance beyond the reference (sound travels
    /// 343 m/s). Off by default: it adds latency.
    pub propagation_delay: bool,
}

impl Default for SpatialConfig {
    fn default() -> Self {
        SpatialConfig {
            preset: "Auto".into(),
            speakers: Vec::new(),
            air_absorption: true,
            near_field: false,
            propagation_delay: false,
        }
    }
}

fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

impl SpatialConfig {
    /// The config for a preset, with its standard speakers.
    pub fn for_preset(preset: &str) -> Result<SpatialConfig, String> {
        if preset == "Auto" {
            return Ok(SpatialConfig::default());
        }
        let speakers = preset_speakers(preset)
            .ok_or_else(|| format!("unknown layout preset \"{}\"", preset))?;
        Ok(SpatialConfig {
            preset: preset.into(),
            speakers,
            ..Default::default()
        })
    }

    /// Checks names and clamps values into range. Rejects unknown presets or channel
    /// names and channels listed twice; a preset whose speakers were moved becomes
    /// Custom.
    pub fn validated(mut self) -> Result<SpatialConfig, String> {
        if !PRESETS.contains(&self.preset.as_str()) {
            return Err(format!("unknown layout preset \"{}\"", self.preset));
        }
        if self.speakers.len() > CHANNEL_NAMES.len() {
            return Err("too many speakers".into());
        }
        let mut seen = [false; 18];
        for s in self.speakers.iter_mut() {
            let bit = channel_bit(&s.channel)
                .ok_or_else(|| format!("unknown speaker channel \"{}\"", s.channel))?;
            if seen[bit] {
                return Err(format!("speaker channel {} is listed twice", s.channel));
            }
            seen[bit] = true;
            let az = finite_or(s.azimuth, 0.0);
            s.azimuth = az - 360.0 * (az / 360.0).round();
            s.elevation = finite_or(s.elevation, 0.0).clamp(-90.0, 90.0);
            s.distance =
                finite_or(s.distance, REFERENCE_DISTANCE).clamp(MIN_DISTANCE, MAX_DISTANCE);
            s.gain_db = finite_or(s.gain_db, 0.0).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
        }
        if self.preset == "Custom" && self.speakers.is_empty() {
            return Err("a custom layout needs at least one speaker".into());
        }
        if let Some(standard) = preset_speakers(&self.preset) {
            // A preset keeps its name only while its speakers stand where it puts them.
            let same_set = standard.len() == self.speakers.len()
                && standard.iter().all(|p| {
                    self.speakers.iter().any(|s| {
                        s.channel == p.channel
                            && (s.azimuth - p.azimuth).abs() < 0.01
                            && (s.elevation - p.elevation).abs() < 0.01
                    })
                });
            if self.speakers.is_empty() {
                self.speakers = standard;
            } else if !same_set {
                self.preset = "Custom".into();
            }
        }
        Ok(self)
    }

    /// The fixed-size table the renderer reads.
    pub fn resolve(&self) -> ResolvedLayout {
        let mut r = ResolvedLayout {
            auto: self.preset == "Auto",
            air_absorption: self.air_absorption,
            near_field: self.near_field,
            propagation_delay: self.propagation_delay,
            ..ResolvedLayout::default()
        };
        let any_solo = self.speakers.iter().any(|s| s.solo);
        for s in &self.speakers {
            let Some(bit) = channel_bit(&s.channel) else {
                continue;
            };
            let audible = !s.mute && (!any_solo || s.solo);
            r.slots[bit] = Slot {
                present: true,
                azimuth: s.azimuth,
                elevation: s.elevation,
                distance: s.distance.clamp(MIN_DISTANCE, MAX_DISTANCE),
                gain: if audible {
                    10f64.powf(s.gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB) / 20.0)
                } else {
                    0.0
                },
            };
        }
        r.any_solo = any_solo;
        r
    }
}

/// One Windows speaker position's settings, resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub present: bool,
    pub azimuth: f64,
    pub elevation: f64,
    pub distance: f64,
    /// Linear, with mute and solo applied.
    pub gain: f64,
}

impl Default for Slot {
    fn default() -> Self {
        Slot {
            present: false,
            azimuth: 0.0,
            elevation: 0.0,
            distance: REFERENCE_DISTANCE,
            gain: 1.0,
        }
    }
}

/// A layout ready for the audio thread: plain data, indexed by channel-mask bit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedLayout {
    pub auto: bool,
    pub slots: [Slot; 18],
    pub any_solo: bool,
    pub air_absorption: bool,
    pub near_field: bool,
    pub propagation_delay: bool,
}

impl Default for ResolvedLayout {
    fn default() -> Self {
        ResolvedLayout {
            auto: true,
            slots: [Slot::default(); 18],
            any_solo: false,
            air_absorption: true,
            near_field: false,
            propagation_delay: false,
        }
    }
}

/// Where one input channel plays from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub azimuth: f64,
    pub elevation: f64,
    pub distance: f64,
    /// Linear; 0 when muted, not soloed or not in the layout.
    pub gain: f64,
}

/// How each input channel of a session finds its layout speaker; computed once when the
/// renderer is built (it allocates), then used without allocating.
#[derive(Clone, Debug)]
pub struct ChannelMap {
    /// Per input channel: (its own bit, the alias bit to use when the layout lacks it),
    /// or None for channels without a Windows position.
    bits: Vec<Option<(usize, Option<usize>)>>,
    base_az: Vec<f64>,
    base_el: Vec<f64>,
}

impl ChannelMap {
    pub fn new(layout: &SpeakerLayout) -> ChannelMap {
        let own: Vec<Option<usize>> = layout.names.iter().map(|n| channel_bit(n)).collect();
        let bits = own
            .iter()
            .map(|b| {
                b.map(|bit| {
                    // Use the alias only when the source does not also carry that channel.
                    let alias = alias_bit(bit).filter(|a| !own.contains(&Some(*a)));
                    (bit, alias)
                })
            })
            .collect();
        ChannelMap {
            bits,
            base_az: layout.azimuth.clone(),
            base_el: layout.elevation.clone(),
        }
    }

    pub fn channels(&self) -> usize {
        self.bits.len()
    }

    /// Where channel `ch` plays under `r`. Allocation-free.
    pub fn place(&self, ch: usize, r: &ResolvedLayout) -> Placement {
        let base = Placement {
            azimuth: self.base_az[ch],
            elevation: self.base_el[ch],
            distance: REFERENCE_DISTANCE,
            gain: 1.0,
        };
        let Some((bit, alias)) = self.bits[ch] else {
            return base;
        };
        let slot = if r.slots[bit].present {
            Some(r.slots[bit])
        } else {
            alias.map(|a| r.slots[a]).filter(|s| s.present)
        };
        if r.auto {
            return match slot {
                Some(s) => Placement {
                    distance: s.distance,
                    gain: s.gain,
                    ..base
                },
                // With a solo active, channels the user did not list are silent too.
                None => Placement {
                    gain: if r.any_solo { 0.0 } else { 1.0 },
                    ..base
                },
            };
        }
        match slot {
            Some(s) => Placement {
                azimuth: s.azimuth,
                elevation: s.elevation,
                distance: s.distance,
                gain: s.gain,
            },
            None => Placement { gain: 0.0, ..base },
        }
    }

    /// The layout as it will sound: positions moved, silent channels marked by gain 0.
    pub fn effective(
        &self,
        layout: &SpeakerLayout,
        r: &ResolvedLayout,
    ) -> (SpeakerLayout, Vec<f64>) {
        let mut out = layout.clone();
        let mut gains = Vec::with_capacity(layout.count());
        for ch in 0..layout.count().min(self.channels()) {
            let p = self.place(ch, r);
            out.azimuth[ch] = p.azimuth;
            out.elevation[ch] = p.elevation;
            gains.push(p.gain * distance_gain(p.distance));
        }
        (out, gains)
    }
}

/// Level relative to the reference distance: 1/r, capped at +12 dB below 0.5 m.
pub fn distance_gain(distance: f64) -> f64 {
    REFERENCE_DISTANCE / distance.clamp(LEVEL_FLOOR_DISTANCE, MAX_DISTANCE)
}

/// Air absorption cue: extra treble loss at 8 kHz per metre beyond the reference
/// distance. 0.1 dB/m is the order of magnitude ISO 9613-1 gives for 8 kHz in room
/// conditions; this is a perceptual cue, not a calibrated atmospheric model.
pub const AIR_DB_PER_METRE_8K: f64 = 0.1;

/// One-pole low-pass coefficient (y += a (x - y)) for a speaker's distance; 1 means no
/// filtering.
pub fn air_coefficient(distance: f64, sample_rate: f64) -> f32 {
    let extra = (distance - REFERENCE_DISTANCE).max(0.0);
    let loss_db = AIR_DB_PER_METRE_8K * extra;
    if loss_db < 0.01 {
        return 1.0;
    }
    // |H(8 kHz)|^2 = 1 / (1 + (8k/fc)^2) = 10^(-loss/10)
    let fc = 8000.0 / (10f64.powf(loss_db / 10.0) - 1.0).sqrt();
    let fc = fc.min(0.45 * sample_rate);
    (1.0 - (-2.0 * std::f64::consts::PI * fc / sample_rate).exp()) as f32
}

/// Extra level difference between the ears (dB, split half to each ear) for a speaker
/// closer than 1 m, growing as it nears the head and with how far to the side it is
/// (|sin azimuth|), up to 6 dB at the minimum distance. Near-field level differences grow
/// in this direction as sources approach the head (Brungart and Rabinowitz, 1999); the
/// 6 dB ceiling is a design choice, not a measurement.
pub fn near_field_ild_db(distance: f64, lateral: f64) -> f64 {
    const MAX_DB: f64 = 6.0;
    if distance >= 1.0 {
        return 0.0;
    }
    let closeness =
        ((1.0 / distance.max(MIN_DISTANCE) - 1.0) / (1.0 / MIN_DISTANCE - 1.0)).clamp(0.0, 1.0);
    MAX_DB * closeness * lateral.abs().min(1.0)
}

/// Seconds of extra travel beyond the reference distance.
pub fn propagation_delay_s(distance: f64) -> f64 {
    (distance - REFERENCE_DISTANCE).max(0.0) / 343.0
}

/// Live spatial state shared by the command thread and the renderer (inside
/// `RenderSettings`): the current layout for renderers being built, mailboxes for
/// changes while audio runs, and what the running renderer reported about itself.
pub struct SpatialLive {
    current: Mutex<ResolvedLayout>,
    pub(crate) layouts: Mailbox<ResolvedLayout>,
    pub(crate) profiles: Mailbox<super::hrtf::ProfileBundle>,
    session_rate: AtomicU32,
    session_taps: AtomicU32,
    generation: AtomicU64,
    applied: AtomicU64,
    rejected: AtomicU64,
}

impl Default for SpatialLive {
    fn default() -> Self {
        SpatialLive {
            current: Mutex::new(ResolvedLayout::default()),
            layouts: Mailbox::default(),
            profiles: Mailbox::default(),
            session_rate: AtomicU32::new(0),
            session_taps: AtomicU32::new(0),
            generation: AtomicU64::new(0),
            applied: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
        }
    }
}

impl SpatialLive {
    /// Control side: makes `r` the layout for renderers built from now on and posts it
    /// to the running one.
    pub fn publish_layout(&self, r: ResolvedLayout) {
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = r;
        self.layouts.send(Box::new(r));
    }

    /// The layout a renderer being built should start with (not for the audio thread).
    pub fn current_layout(&self) -> ResolvedLayout {
        *self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Control side: posts a prepared ear profile to the running measured renderer.
    pub fn publish_profile(&self, bundle: super::hrtf::ProfileBundle) {
        self.profiles.send(Box::new(bundle));
    }

    /// Control side: frees what the renderer handed back. Called on a timer so nothing
    /// lingers after the last change.
    pub fn collect(&self) {
        self.layouts.collect();
        self.profiles.collect();
    }

    /// Called by a measured renderer when it is built (not on the audio thread). Drops
    /// posts meant for an earlier session: the new renderer already starts from the
    /// current layout and the configured profile.
    pub(crate) fn register(&self, sample_rate: u32, taps: usize) {
        self.layouts.clear_pending();
        self.profiles.clear_pending();
        self.session_rate.store(sample_rate, Ordering::Release);
        self.session_taps.store(taps as u32, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn unregister(&self, generation: u64) {
        // Only the latest renderer clears the record (an old one may drop late).
        if self.generation.load(Ordering::Acquire) == generation {
            self.session_rate.store(0, Ordering::Release);
            self.session_taps.store(0, Ordering::Release);
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The running measured renderer's sample rate, or 0 if none is running.
    pub fn session_rate(&self) -> u32 {
        self.session_rate.load(Ordering::Acquire)
    }

    pub fn session_taps(&self) -> usize {
        self.session_taps.load(Ordering::Acquire) as usize
    }

    pub(crate) fn note_profile(&self, applied: bool) {
        if applied {
            &self.applied
        } else {
            &self.rejected
        }
        .fetch_add(1, Ordering::Relaxed);
    }

    /// How many live profile switches the renderer applied and rejected.
    pub fn profile_counts(&self) -> (u64, u64) {
        (
            self.applied.load(Ordering::Relaxed),
            self.rejected.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid_and_named() {
        for p in PRESETS {
            if p == "Custom" {
                assert!(SpatialConfig::for_preset(p).is_err());
                continue;
            }
            let c = SpatialConfig::for_preset(p).unwrap().validated().unwrap();
            assert_eq!(c.preset, p);
        }
        assert_eq!(preset_speakers("7.1.4").unwrap().len(), 12);
        assert_eq!(
            preset_speakers("7.1.4")
                .unwrap()
                .iter()
                .filter(|s| s.elevation > 0.0)
                .count(),
            4
        );
        assert!(SpatialConfig::for_preset("9.1").is_err());
    }

    #[test]
    fn validation_clamps_and_rejects() {
        let mut c = SpatialConfig::for_preset("Stereo").unwrap();
        c.speakers[0].azimuth = 400.0;
        c.speakers[0].elevation = f64::NAN;
        c.speakers[0].distance = 100.0;
        c.speakers[0].gain_db = 40.0;
        let v = c.validated().unwrap();
        assert_eq!(v.preset, "Custom"); // moved, so no longer the preset
        assert!((v.speakers[0].azimuth - 40.0).abs() < 1e-9);
        assert_eq!(v.speakers[0].elevation, 0.0);
        assert_eq!(v.speakers[0].distance, MAX_DISTANCE);
        assert_eq!(v.speakers[0].gain_db, MAX_GAIN_DB);
        // Gain, mute and distance changes keep the preset name.
        let mut g = SpatialConfig::for_preset("5.1").unwrap();
        g.speakers[2].gain_db = -6.0;
        g.speakers[4].mute = true;
        g.speakers[5].distance = 3.0;
        assert_eq!(g.validated().unwrap().preset, "5.1");
        let mut d = SpatialConfig::for_preset("Stereo").unwrap();
        d.speakers[1].channel = "FL".into();
        assert!(d.validated().is_err());
        let mut u = SpatialConfig::for_preset("Stereo").unwrap();
        u.speakers[1].channel = "XX".into();
        assert!(u.validated().is_err());
        assert!(SpatialConfig {
            preset: "Custom".into(),
            ..Default::default()
        }
        .validated()
        .is_err());
        // A preset name with no speakers fills in the standard ones.
        let e = SpatialConfig {
            preset: "7.1".into(),
            ..Default::default()
        }
        .validated()
        .unwrap();
        assert_eq!(e.speakers.len(), 8);
    }

    #[test]
    fn settings_round_trip_with_pascal_case_keys() {
        let c = SpatialConfig::for_preset("7.1.4").unwrap();
        let text = serde_json::to_string(&c).unwrap();
        assert!(
            text.contains("\"Preset\":\"7.1.4\"")
                && text.contains("\"GainDb\"")
                && text.contains("\"AirAbsorption\"")
        );
        let back: SpatialConfig = serde_json::from_str(&text).unwrap();
        assert_eq!(back, c);
        // Missing keys take defaults; unknown keys are ignored.
        let partial: SpatialConfig =
            serde_json::from_str(r#"{"Preset":"Stereo","Future":1}"#).unwrap();
        assert!(
            partial.air_absorption && !partial.propagation_delay && partial.speakers.is_empty()
        );
    }

    fn mask_layout(ch: usize, mask: u32) -> SpeakerLayout {
        SpeakerLayout::from_mask(ch, mask)
    }

    #[test]
    fn auto_keeps_positions_and_applies_adjustments() {
        let layout = mask_layout(8, 0x63F);
        let map = ChannelMap::new(&layout);
        let r = ResolvedLayout::default();
        for ch in 0..8 {
            let p = map.place(ch, &r);
            assert_eq!(
                (p.azimuth, p.elevation, p.gain),
                (layout.azimuth[ch], layout.elevation[ch], 1.0)
            );
        }
        let mut c = SpatialConfig::default();
        c.speakers.push(SpeakerConfig {
            channel: "FC".into(),
            gain_db: -6.0,
            distance: 4.0,
            azimuth: 99.0,
            ..Default::default()
        });
        c.speakers.push(SpeakerConfig {
            channel: "BL".into(),
            mute: true,
            ..Default::default()
        });
        let r = c.validated().unwrap().resolve();
        let fc = map.place(2, &r);
        assert_eq!(fc.azimuth, 0.0); // positions are not changed in Auto
        assert!((fc.gain - 0.501).abs() < 0.001 && fc.distance == 4.0);
        assert_eq!(map.place(4, &r).gain, 0.0);
        assert_eq!(map.place(0, &r).gain, 1.0);
    }

    #[test]
    fn presets_map_channels_and_silence_the_rest() {
        let src = mask_layout(8, 0x63F); // FL FR FC LFE BL BR SL SR
        let map = ChannelMap::new(&src);
        let stereo = SpatialConfig::for_preset("Stereo").unwrap().resolve();
        let gains: Vec<f64> = (0..8).map(|c| map.place(c, &stereo).gain).collect();
        assert_eq!(gains, vec![1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        // Quadraphonic moves the fronts to +-45.
        let quad = SpatialConfig::for_preset("Quadraphonic").unwrap().resolve();
        assert_eq!(map.place(0, &quad).azimuth, -45.0);
        assert_eq!(map.place(4, &quad).azimuth, -135.0);
        // A 5.1 source with BL/BR (mask 0x3F) finds the 5.1 preset's SL/SR.
        let src51 = mask_layout(6, 0x3F);
        let map51 = ChannelMap::new(&src51);
        let five = SpatialConfig::for_preset("5.1").unwrap().resolve();
        assert_eq!(map51.place(4, &five).azimuth, -110.0);
        assert_eq!(map51.place(4, &five).gain, 1.0);
        // But a 7.1 source keeps BL and SL apart: 5.1 has no BL, so BL is silent.
        assert_eq!(map.place(4, &five).gain, 0.0);
        assert_eq!(map.place(6, &five).azimuth, -110.0);
        // 7.1.4 height channels.
        let src714 = mask_layout(12, 0x63F | 0x1000 | 0x4000 | 0x8000 | 0x20000);
        let map714 = ChannelMap::new(&src714);
        let h = SpatialConfig::for_preset("7.1.4").unwrap().resolve();
        let names: Vec<&str> = src714.names.iter().map(|s| s.as_str()).collect();
        let tfl = names.iter().position(|n| *n == "TFL").unwrap();
        let p = map714.place(tfl, &h);
        assert_eq!((p.azimuth, p.elevation, p.gain), (-45.0, 45.0, 1.0));
        // The test sound's single source is never affected.
        let single = SpeakerLayout::single(30.0);
        assert_eq!(ChannelMap::new(&single).place(0, &stereo).gain, 1.0);
    }

    #[test]
    fn solo_and_mute() {
        let src = mask_layout(6, 0x3F);
        let map = ChannelMap::new(&src);
        let mut c = SpatialConfig::for_preset("5.1").unwrap();
        c.speakers[2].solo = true; // FC
        let r = c.resolve();
        let gains: Vec<f64> = (0..6).map(|ch| map.place(ch, &r).gain).collect();
        assert_eq!(gains, vec![0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        c.speakers[2].mute = true; // muted beats solo
        assert_eq!(map.place(2, &c.resolve()).gain, 0.0);
        // Solo in Auto silences unlisted channels too.
        let mut a = SpatialConfig::default();
        a.speakers.push(SpeakerConfig {
            channel: "FL".into(),
            solo: true,
            ..Default::default()
        });
        let ra = a.resolve();
        assert_eq!(map.place(0, &ra).gain, 1.0);
        assert_eq!(map.place(1, &ra).gain, 0.0);
    }

    #[test]
    fn distance_model() {
        assert_eq!(distance_gain(REFERENCE_DISTANCE), 1.0);
        assert!((distance_gain(4.0) - 0.5).abs() < 1e-12); // -6 dB per doubling
        assert!((distance_gain(0.1) - 4.0).abs() < 1e-12); // floor: +12 dB at most
        assert_eq!(air_coefficient(REFERENCE_DISTANCE, 48000.0), 1.0);
        assert_eq!(air_coefficient(1.0, 48000.0), 1.0);
        let near = air_coefficient(5.0, 48000.0);
        let far = air_coefficient(20.0, 48000.0);
        assert!(far < near && near < 1.0);
        // The 8 kHz loss of the one-pole at 20 m is close to the intended 1.8 dB.
        let a = far as f64;
        let w = 2.0 * std::f64::consts::PI * 8000.0 / 48000.0;
        let h = a / ((1.0 - (1.0 - a) * w.cos()).powi(2) + ((1.0 - a) * w.sin()).powi(2)).sqrt();
        let loss = -20.0 * h.log10();
        assert!((loss - 1.8).abs() < 0.5, "{}", loss);
        assert_eq!(near_field_ild_db(1.5, 1.0), 0.0);
        assert_eq!(near_field_ild_db(0.5, 0.0), 0.0);
        assert!((near_field_ild_db(MIN_DISTANCE, 1.0) - 6.0).abs() < 1e-9);
        assert!(near_field_ild_db(0.5, 1.0) > near_field_ild_db(0.8, 1.0));
        assert_eq!(propagation_delay_s(1.0), 0.0);
        assert!((propagation_delay_s(5.43) - 0.01).abs() < 1e-9);
    }

    #[test]
    fn live_state_hands_over_layouts() {
        let live = SpatialLive::default();
        let c = SpatialConfig::for_preset("Stereo").unwrap();
        live.publish_layout(c.resolve());
        assert_eq!(live.current_layout(), c.resolve());
        let got = live.layouts.take().unwrap();
        assert!(!got.auto);
        live.layouts.retire(got).ok().unwrap();
        live.collect();
        live.register(48000, 112);
        assert_eq!((live.session_rate(), live.session_taps()), (48000, 112));
        let g = live.generation();
        live.register(44100, 104); // a newer renderer
        live.unregister(g); // the old one dropping late does not clear it
        assert_eq!(live.session_rate(), 44100);
        live.unregister(live.generation());
        assert_eq!(live.session_rate(), 0);
    }
}
