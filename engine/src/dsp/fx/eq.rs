//! The Soundstage EQ: a software equaliser inside Soundstage's own processing, separate
//! from the "Headphone EQ" on the Headphones page (which sets the headphones' built-in EQ
//! through the Sony protocol).
//!
//! Up to 16 parametric bands, or a 10-band graphic mode (31 Hz to 16 kHz, one octave
//! apart) mapped onto the same parametric engine; a preamp with optional automatic
//! headroom; built-in and user presets; JSON import and export with validation.

use super::biquad::{Coefs, FilterKind, State};
use serde::{Deserialize, Serialize};

pub const MAX_BANDS: usize = 16;
pub const GRAPHIC_FREQS: [f64; 10] = [
    31.0, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// One octave wide: Q = sqrt(2) / (2 - 1).
pub const GRAPHIC_Q: f64 = std::f64::consts::SQRT_2;
pub const FREQ_RANGE: (f64, f64) = (20.0, 20000.0);
pub const GAIN_RANGE: (f64, f64) = (-24.0, 24.0);
pub const GRAPHIC_GAIN_RANGE: (f64, f64) = (-12.0, 12.0);
pub const Q_RANGE: (f64, f64) = (0.1, 18.0);
pub const PREAMP_RANGE: (f64, f64) = (-24.0, 12.0);
pub const MAX_USER_PRESETS: usize = 32;
pub const MAX_NAME_LEN: usize = 40;
pub const EXPORT_FORMAT: &str = "soundstage-eq";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EqBand {
    pub enabled: bool,
    pub kind: FilterKind,
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
}

impl Default for EqBand {
    fn default() -> Self {
        EqBand {
            enabled: true,
            kind: FilterKind::Peaking,
            freq: 1000.0,
            gain_db: 0.0,
            q: 1.0,
        }
    }
}

impl EqBand {
    pub fn new(kind: FilterKind, freq: f64, gain_db: f64, q: f64) -> Self {
        EqBand {
            enabled: true,
            kind,
            freq,
            gain_db,
            q,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EqMode {
    Parametric,
    Graphic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EqConfig {
    pub enabled: bool,
    pub mode: EqMode,
    /// Name of the preset the bands came from (informational; edits keep it).
    pub preset: String,
    pub bands: Vec<EqBand>,
    /// Ten gains in dB for the graphic mode, at `GRAPHIC_FREQS`.
    pub graphic_gains: Vec<f64>,
    pub preamp_db: f64,
    /// Lower the level by the EQ's highest boost so it cannot push the signal into clipping.
    pub auto_preamp: bool,
}

impl Default for EqConfig {
    fn default() -> Self {
        EqConfig {
            enabled: false,
            mode: EqMode::Parametric,
            preset: "Flat".into(),
            bands: Vec::new(),
            graphic_gains: vec![0.0; 10],
            preamp_db: 0.0,
            auto_preamp: true,
        }
    }
}

fn fin(v: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

fn clamp_range(v: f64, r: (f64, f64), fallback: f64) -> f64 {
    fin(v, fallback).clamp(r.0, r.1)
}

/// A cascade of up to `N` biquads with a linear preamp, compiled for one sample rate.
/// The Soundstage EQ uses `N = MAX_BANDS` (`EqDesign`); the headphone correction stage
/// (correction.rs) uses a longer one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cascade<const N: usize> {
    pub coefs: [Coefs; N],
    pub count: usize,
    /// Linear gain applied before the bands (user preamp plus automatic headroom).
    pub preamp: f64,
    /// The automatic part of the preamp, dB (0 or negative).
    pub auto_db: f64,
}

/// The EQ compiled for one sample rate.
pub type EqDesign = Cascade<MAX_BANDS>;

impl<const N: usize> Cascade<N> {
    pub const IDENTITY: Cascade<N> = Cascade {
        coefs: [Coefs::IDENTITY; N],
        count: 0,
        preamp: 1.0,
        auto_db: 0.0,
    };

    pub fn is_identity(&self) -> bool {
        self.count == 0 && self.preamp == 1.0
    }

    /// The bands' combined response at `f`, dB (preamp excluded).
    pub fn bands_db(&self, f: f64, fs: f64) -> f64 {
        self.coefs[..self.count]
            .iter()
            .map(|c| c.magnitude_db(f, fs))
            .sum()
    }

    /// Adds one band; false (and nothing added) when the cascade is full.
    pub fn push(&mut self, c: Coefs) -> bool {
        if self.count >= N {
            return false;
        }
        self.coefs[self.count] = c;
        self.count += 1;
        true
    }
}

/// How far below the original level "Find your EQ" plays, dB: room for the boosts.
const AUDITION_DB: f64 = -8.0;

impl EqConfig {
    /// The graphic EQ with these gains for comparing by ear: the preamp makes every set of
    /// gains equally loud (K-weighted, for the demo music's spectrum), as the louder of two
    /// sounds is otherwise the one people pick.
    pub fn audition(gains: &[f64]) -> EqConfig {
        let fs = 48000.0;
        let mut eq = EqConfig {
            enabled: true,
            mode: EqMode::Graphic,
            preset: "Custom".into(),
            graphic_gains: gains.to_vec(),
            auto_preamp: false,
            ..Default::default()
        };
        eq.sanitize();
        let d = eq.design(fs);
        let (shelf, high_pass) = super::dynamics::k_weighting(fs);
        let (mut flat, mut with_eq) = (0.0, 0.0);
        for (f, power) in crate::dsp::music::spectrum() {
            let k = shelf.magnitude_db(*f, fs) + high_pass.magnitude_db(*f, fs);
            flat += power * 10f64.powf(k / 10.0);
            with_eq += power * 10f64.powf((k + d.bands_db(*f, fs)) / 10.0);
        }
        eq.preamp_db = AUDITION_DB - 10.0 * (with_eq / flat).log10();
        eq.sanitize();
        eq
    }

    /// Clamps every value into range and replaces anything non-finite; never fails.
    pub fn sanitize(&mut self) {
        self.bands.truncate(MAX_BANDS);
        for b in &mut self.bands {
            b.freq = clamp_range(b.freq, FREQ_RANGE, 1000.0);
            b.gain_db = clamp_range(b.gain_db, GAIN_RANGE, 0.0);
            b.q = clamp_range(b.q, Q_RANGE, 1.0);
        }
        self.graphic_gains.resize(10, 0.0);
        for g in &mut self.graphic_gains {
            *g = clamp_range(*g, GRAPHIC_GAIN_RANGE, 0.0);
        }
        self.preamp_db = clamp_range(self.preamp_db, PREAMP_RANGE, 0.0);
        self.preset = clean_name(&self.preset).unwrap_or_else(|_| "Custom".into());
    }

    /// The bands that take effect in the current mode.
    pub fn active_bands(&self) -> Vec<EqBand> {
        match self.mode {
            EqMode::Parametric => self
                .bands
                .iter()
                .filter(|b| b.enabled)
                .take(MAX_BANDS)
                .cloned()
                .collect(),
            EqMode::Graphic => GRAPHIC_FREQS
                .iter()
                .zip(self.graphic_gains.iter())
                .filter(|(_, g)| **g != 0.0)
                .map(|(f, g)| EqBand::new(FilterKind::Peaking, *f, *g, GRAPHIC_Q))
                .collect(),
        }
    }

    /// Designs the filters for a sample rate. A disabled EQ is the identity.
    pub fn design(&self, fs: f64) -> EqDesign {
        if !self.enabled {
            return EqDesign::IDENTITY;
        }
        let mut d = EqDesign::IDENTITY;
        for b in self.active_bands() {
            // A band at or above Nyquist cannot be realised at this rate; drop it rather
            // than move it somewhere the user did not ask for.
            if b.freq >= fs * 0.49 {
                continue;
            }
            d.push(Coefs::design(b.kind, fs, b.freq, b.q, b.gain_db));
        }
        let peak = peak_boost_db(&d, fs);
        d.auto_db = if self.auto_preamp {
            -peak.max(0.0)
        } else {
            0.0
        };
        d.preamp = 10f64.powf((self.preamp_db + d.auto_db) / 20.0);
        d
    }

    pub fn to_preset(&self, name: &str) -> EqPreset {
        EqPreset {
            name: name.to_string(),
            mode: self.mode,
            bands: self.bands.clone(),
            graphic_gains: self.graphic_gains.clone(),
            preamp_db: self.preamp_db,
        }
    }

    /// Takes a preset's bands; the enabled switch and auto preamp setting stay as they are.
    pub fn apply_preset(&mut self, p: &EqPreset) {
        self.mode = p.mode;
        self.bands = p.bands.clone();
        self.graphic_gains = p.graphic_gains.clone();
        self.preamp_db = p.preamp_db;
        self.preset = p.name.clone();
        self.sanitize();
    }
}

/// Highest boost of the combined bands, found on a dense log grid plus each band's own
/// centre (where peaks sit). This is the designed response, so it is exact for the filters
/// in use, unlike a plain sum of the positive gains.
pub fn peak_boost_db<const N: usize>(d: &Cascade<N>, fs: f64) -> f64 {
    if d.count == 0 {
        return 0.0;
    }
    let top = (fs * 0.49).min(FREQ_RANGE.1);
    let mut peak = f64::NEG_INFINITY;
    let n = 400;
    for i in 0..=n {
        let f = FREQ_RANGE.0 * (top / FREQ_RANGE.0).powf(i as f64 / n as f64);
        peak = peak.max(d.bands_db(f, fs));
    }
    // Low and high shelves keep rising toward 0 Hz and Nyquist.
    peak = peak
        .max(d.bands_db(5.0, fs))
        .max(d.bands_db(fs * 0.499, fs));
    peak
}

/// A named set of bands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EqPreset {
    pub name: String,
    pub mode: EqMode,
    pub bands: Vec<EqBand>,
    pub graphic_gains: Vec<f64>,
    pub preamp_db: f64,
}

impl Default for EqPreset {
    fn default() -> Self {
        EqPreset {
            name: "Flat".into(),
            mode: EqMode::Parametric,
            bands: Vec::new(),
            graphic_gains: vec![0.0; 10],
            preamp_db: 0.0,
        }
    }
}

impl EqPreset {
    /// Strict check used for files and user presets: rejects instead of clamping.
    pub fn validate(&self) -> Result<(), String> {
        clean_name(&self.name)?;
        if self.bands.len() > MAX_BANDS {
            return Err(format!(
                "too many bands ({}; at most {})",
                self.bands.len(),
                MAX_BANDS
            ));
        }
        for (i, b) in self.bands.iter().enumerate() {
            let n = i + 1;
            if !b.freq.is_finite() || b.freq < FREQ_RANGE.0 || b.freq > FREQ_RANGE.1 {
                return Err(format!(
                    "band {}: frequency must be {} to {} Hz",
                    n, FREQ_RANGE.0, FREQ_RANGE.1
                ));
            }
            if !b.gain_db.is_finite() || b.gain_db < GAIN_RANGE.0 || b.gain_db > GAIN_RANGE.1 {
                return Err(format!(
                    "band {}: gain must be {} to {} dB",
                    n, GAIN_RANGE.0, GAIN_RANGE.1
                ));
            }
            if !b.q.is_finite() || b.q < Q_RANGE.0 || b.q > Q_RANGE.1 {
                return Err(format!(
                    "band {}: Q must be {} to {}",
                    n, Q_RANGE.0, Q_RANGE.1
                ));
            }
        }
        if self.graphic_gains.len() != 10 {
            return Err("graphic EQ needs exactly 10 gains".into());
        }
        if self
            .graphic_gains
            .iter()
            .any(|g| !g.is_finite() || *g < GRAPHIC_GAIN_RANGE.0 || *g > GRAPHIC_GAIN_RANGE.1)
        {
            return Err(format!(
                "graphic gains must be {} to {} dB",
                GRAPHIC_GAIN_RANGE.0, GRAPHIC_GAIN_RANGE.1
            ));
        }
        if !self.preamp_db.is_finite()
            || self.preamp_db < PREAMP_RANGE.0
            || self.preamp_db > PREAMP_RANGE.1
        {
            return Err(format!(
                "preamp must be {} to {} dB",
                PREAMP_RANGE.0, PREAMP_RANGE.1
            ));
        }
        Ok(())
    }
}

/// A preset name: trimmed, 1 to 40 characters, no control characters.
pub fn clean_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("the name is empty".into());
    }
    if n.chars().count() > MAX_NAME_LEN {
        return Err(format!(
            "the name is longer than {} characters",
            MAX_NAME_LEN
        ));
    }
    if n.chars().any(|c| c.is_control()) {
        return Err("the name has control characters".into());
    }
    Ok(n.to_string())
}

fn preset(name: &str, bands: &[(FilterKind, f64, f64, f64)]) -> EqPreset {
    EqPreset {
        name: name.into(),
        bands: bands
            .iter()
            .map(|&(k, f, g, q)| EqBand::new(k, f, g, q))
            .collect(),
        ..Default::default()
    }
}

/// The presets that ship with Soundstage.
pub fn builtin_presets() -> Vec<EqPreset> {
    use FilterKind::*;
    vec![
        preset("Flat", &[]),
        preset("Bass boost", &[(LowShelf, 105.0, 6.0, 0.7)]),
        preset("Bass cut", &[(LowShelf, 105.0, -6.0, 0.7)]),
        preset(
            "Vocal",
            &[
                (Peaking, 250.0, -2.0, 1.0),
                (Peaking, 1000.0, 1.0, 0.8),
                (Peaking, 3000.0, 3.0, 1.0),
            ],
        ),
        preset("Treble boost", &[(HighShelf, 8000.0, 5.0, 0.7)]),
        preset("Treble cut", &[(HighShelf, 8000.0, -5.0, 0.7)]),
        preset(
            "Loudness lite",
            &[(LowShelf, 90.0, 4.0, 0.7), (HighShelf, 10000.0, 3.0, 0.7)],
        ),
        preset(
            "Warm",
            &[(LowShelf, 200.0, 2.0, 0.7), (HighShelf, 6000.0, -2.0, 0.7)],
        ),
        preset(
            "Bright",
            &[(Peaking, 250.0, -1.5, 1.0), (HighShelf, 4000.0, 3.0, 0.7)],
        ),
    ]
}

pub fn find_builtin(name: &str) -> Option<EqPreset> {
    builtin_presets()
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

/// Contents of an exported EQ file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct EqFile {
    pub format: String,
    pub version: u32,
    pub preset: EqPreset,
}

pub const MAX_FILE_BYTES: u64 = 64 * 1024;

pub fn to_file_json(p: &EqPreset) -> String {
    let f = EqFile {
        format: EXPORT_FORMAT.into(),
        version: 1,
        preset: p.clone(),
    };
    serde_json::to_string_pretty(&f).unwrap_or_default()
}

/// Parses and validates an EQ file's text.
pub fn from_file_json(text: &str) -> Result<EqPreset, String> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err("the file is too large for an EQ preset".into());
    }
    let f: EqFile = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("not a Soundstage EQ file ({})", e))?;
    if f.format != EXPORT_FORMAT {
        return Err("not a Soundstage EQ file".into());
    }
    if f.version != 1 {
        return Err(format!("unsupported EQ file version {}", f.version));
    }
    let mut p = f.preset;
    p.name = clean_name(&p.name)?;
    p.validate()?;
    Ok(p)
}

/// Runs a `Cascade` on interleaved stereo. A new design crossfades from the old one
/// over 20 ms (both run during the fade), so changing a band never clicks or zips. A
/// design that arrives during a fade waits for it to finish (only the newest is kept), so
/// dragging a control never cuts a fade short.
pub struct CascadeProcessor<const N: usize> {
    cur: Cascade<N>,
    prev: Cascade<N>,
    pending: Option<Cascade<N>>,
    st: [[State; N]; 2],
    st_prev: [[State; N]; 2],
    fade: usize,
    fade_len: usize,
}

impl<const N: usize> CascadeProcessor<N> {
    pub fn new(fs: f64) -> Self {
        CascadeProcessor {
            cur: Cascade::IDENTITY,
            prev: Cascade::IDENTITY,
            pending: None,
            st: [[State::default(); N]; 2],
            st_prev: [[State::default(); N]; 2],
            fade: 0,
            fade_len: ((fs * 0.02) as usize).max(1),
        }
    }

    pub fn set(&mut self, d: &Cascade<N>) {
        if self.fade > 0 {
            self.pending = if *d == self.cur { None } else { Some(*d) };
            return;
        }
        if *d == self.cur {
            return;
        }
        self.start(d);
    }

    fn start(&mut self, d: &Cascade<N>) {
        self.prev = self.cur;
        self.st_prev = self.st;
        self.cur = *d;
        self.fade = self.fade_len;
    }

    /// Nothing to do: flat and not fading.
    pub fn is_idle(&self) -> bool {
        self.fade == 0 && self.pending.is_none() && self.cur.is_identity()
    }

    pub fn process(&mut self, buf: &mut [f32], frames: usize) {
        if self.is_idle() {
            return;
        }
        for i in 0..frames {
            for ch in 0..2 {
                let x = buf[2 * i + ch] as f64;
                let mut y = x * self.cur.preamp;
                for k in 0..self.cur.count {
                    y = self.st[ch][k].tick(&self.cur.coefs[k], y);
                }
                if self.fade > 0 {
                    let mut z = x * self.prev.preamp;
                    for k in 0..self.prev.count {
                        z = self.st_prev[ch][k].tick(&self.prev.coefs[k], z);
                    }
                    let t = self.fade as f64 / self.fade_len as f64;
                    y = y * (1.0 - t) + z * t;
                }
                buf[2 * i + ch] = y as f32;
            }
            if self.fade > 0 {
                self.fade -= 1;
                if self.fade == 0 {
                    if let Some(next) = self.pending.take() {
                        self.start(&next);
                    }
                }
            }
        }
        for s in self.st.iter_mut().flatten() {
            s.flush();
        }
        if self.cur.is_identity() && self.fade == 0 {
            // flat again: start clean next time
            self.st = [[State::default(); N]; 2];
        }
    }
}

/// The Soundstage EQ's processor.
pub type EqProcessor = CascadeProcessor<MAX_BANDS>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audition_plays_every_choice_equally_loud() {
        // The demo music through each EQ, measured K-weighted.
        let loud = |gains: [f64; 10]| {
            let fs = 48000.0;
            let eq = EqConfig::audition(&gains);
            let d = eq.design(fs);
            let (k1, k2) = super::super::dynamics::k_weighting(fs);
            let mut st = [State::default(); MAX_BANDS + 2];
            let mut music = crate::dsp::music::DemoMusic::new(48000);
            let mut e = 0.0;
            for _ in 0..48000 * 10 {
                let mut x = music.next().0 as f64 * d.preamp;
                for (st, c) in st.iter_mut().zip(&d.coefs[..d.count]) {
                    x = st.tick(c, x);
                }
                x = st[MAX_BANDS].tick(&k1, x);
                x = st[MAX_BANDS + 1].tick(&k2, x);
                e += x * x;
            }
            10.0 * f64::log10(e / 480000.0) - 0.691
        };
        let flat = loud([0.0; 10]);
        for g in [
            [8.0, 8.0, 6.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 5.0, 7.0, 7.0],
            [-6.0, -6.0, -4.0, 0.0, 2.0, 4.0, 4.0, 2.0, 0.0, 0.0],
        ] {
            let diff = loud(g) - flat;
            println!("{:.1} LUFS flat, {:?} {:+.2} dB", flat, g, diff);
            assert!(diff.abs() < 0.7, "{:?} is {:+.2} dB off", g, diff);
        }
    }

    #[test]
    fn processor_applies_design_and_crossfades() {
        let fs = 48000.0;
        let mut c = EqConfig {
            enabled: true,
            auto_preamp: false,
            ..Default::default()
        };
        c.bands = vec![EqBand::new(FilterKind::Peaking, 1000.0, 6.0, 1.0)];
        let d = c.design(fs);
        let mut p = EqProcessor::new(fs);
        let input: Vec<f32> = (0..2 * 48000)
            .map(|i| {
                (0.1 * (2.0 * std::f64::consts::PI * 1000.0 * (i / 2) as f64 / fs).sin()) as f32
            })
            .collect();
        let mut buf = input.clone();
        p.process(&mut buf, 48000);
        assert_eq!(buf, input); // idle: untouched
        p.set(&d);
        let mut buf = input.clone();
        p.process(&mut buf, 48000);
        let rms = |b: &[f32]| {
            (b[48000..].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / 48000.0).sqrt()
        };
        let gain = 20.0 * (rms(&buf) / rms(&input)).log10();
        assert!((gain - 6.0).abs() < 0.05, "{}", gain);
        // no sample-to-sample jump bigger than the signal itself allows during the fade
        let max_step = buf
            .windows(4)
            .map(|w| (w[2] - w[0]).abs())
            .fold(0f32, f32::max);
        assert!(max_step < 0.05, "{}", max_step);
        // changes during a fade wait for it; only the newest is kept
        let mut c2 = c.clone();
        c2.bands[0].gain_db = 3.0;
        p.set(&c2.design(fs)); // the last fade has finished: starts at once
        p.set(&c.design(fs)); // during the fade: waits
        assert_eq!(p.pending, Some(c.design(fs)));
        p.set(&c2.design(fs)); // the one already fading in: nothing waits
        assert!(p.pending.is_none());
        let mut buf = input.clone();
        p.process(&mut buf, 100); // fade still running
        p.set(&EqDesign::IDENTITY);
        assert_eq!(p.pending, Some(EqDesign::IDENTITY));
        // back to flat crossfades and then goes idle
        p.set(&EqDesign::IDENTITY);
        let mut buf = input.clone();
        p.process(&mut buf, 48000);
        assert!(p.is_idle());
    }

    #[test]
    fn disabled_or_flat_is_identity() {
        let mut c = EqConfig::default();
        assert!(c.design(48000.0).is_identity());
        c.enabled = true;
        assert!(c.design(48000.0).is_identity());
    }

    #[test]
    fn presets_apply_and_match_their_bands() {
        let fs = 48000.0;
        for p in builtin_presets() {
            p.validate().unwrap();
            let mut c = EqConfig {
                enabled: true,
                auto_preamp: false,
                ..Default::default()
            };
            c.apply_preset(&p);
            assert_eq!(c.preset, p.name);
            let d = c.design(fs);
            assert_eq!(d.count, p.bands.len());
            for b in &p.bands {
                let single = Coefs::design(b.kind, fs, b.freq, b.q, b.gain_db);
                // Each band's own centre response contributes to the total.
                assert!(d.coefs[..d.count].contains(&single));
            }
        }
        let mut c = EqConfig {
            enabled: true,
            auto_preamp: false,
            ..Default::default()
        };
        c.apply_preset(&find_builtin("bass boost").unwrap());
        let d = c.design(fs);
        assert!(
            (d.bands_db(20.0, fs) - 6.0).abs() < 0.3,
            "{}",
            d.bands_db(20.0, fs)
        );
        assert!(d.bands_db(5000.0, fs).abs() < 0.05);
    }

    #[test]
    fn graphic_mode_maps_to_octave_peaks() {
        let fs = 48000.0;
        let mut c = EqConfig {
            enabled: true,
            mode: EqMode::Graphic,
            auto_preamp: false,
            ..Default::default()
        };
        c.graphic_gains[5] = 6.0; // 1 kHz
        let d = c.design(fs);
        assert_eq!(d.count, 1);
        assert!((d.bands_db(1000.0, fs) - 6.0).abs() < 1e-9);
        // one octave either side is well below the peak
        assert!(d.bands_db(2000.0, fs) < 3.5);
    }

    #[test]
    fn auto_preamp_prevents_boost_above_unity() {
        let fs = 48000.0;
        let mut c = EqConfig {
            enabled: true,
            ..Default::default()
        };
        c.bands = vec![
            EqBand::new(FilterKind::Peaking, 100.0, 9.0, 1.0),
            EqBand::new(FilterKind::Peaking, 120.0, 6.0, 1.0),
        ];
        let d = c.design(fs);
        let peak = peak_boost_db(&d, fs);
        assert!(peak > 9.0); // overlapping bands add up
        assert!((d.auto_db + peak).abs() < 1e-9);
        let total = |f: f64| d.bands_db(f, fs) + 20.0 * d.preamp.log10();
        for i in 0..200 {
            let f = 20.0 * 1000f64.powf(i as f64 / 199.0);
            assert!(total(f) <= 1e-6, "{} Hz {}", f, total(f));
        }
        // cuts alone need no headroom
        c.bands = vec![EqBand::new(FilterKind::Peaking, 100.0, -9.0, 1.0)];
        assert_eq!(c.design(fs).auto_db, 0.0);
    }

    #[test]
    fn bands_above_nyquist_are_dropped() {
        let mut c = EqConfig {
            enabled: true,
            ..Default::default()
        };
        c.bands = vec![EqBand::new(FilterKind::Peaking, 20000.0, 6.0, 1.0)];
        assert_eq!(c.design(32000.0).count, 0);
        assert_eq!(c.design(48000.0).count, 1);
    }

    #[test]
    fn sanitize_clamps_everything() {
        let mut c = EqConfig {
            bands: vec![
                EqBand {
                    freq: f64::NAN,
                    gain_db: 100.0,
                    q: -1.0,
                    ..Default::default()
                };
                20
            ],
            graphic_gains: vec![50.0; 3],
            preamp_db: f64::INFINITY,
            preset: "".into(),
            ..Default::default()
        };
        c.sanitize();
        assert_eq!(c.bands.len(), MAX_BANDS);
        assert_eq!(c.bands[0].freq, 1000.0);
        assert_eq!(c.bands[0].gain_db, 24.0);
        assert_eq!(c.bands[0].q, 0.1);
        assert_eq!(
            c.graphic_gains,
            vec![12.0, 12.0, 12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(c.preamp_db, 0.0);
        assert_eq!(c.preset, "Custom");
    }

    #[test]
    fn file_round_trip_and_rejections() {
        let p = find_builtin("Vocal").unwrap();
        let text = to_file_json(&p);
        assert_eq!(from_file_json(&text).unwrap(), p);

        assert!(from_file_json("not json").is_err());
        assert!(from_file_json(r#"{"Format":"other","Version":1,"Preset":{}}"#).is_err());
        assert!(
            from_file_json(r#"{"Format":"soundstage-eq","Version":2,"Preset":{"Name":"x"}}"#)
                .is_err()
        );
        let mut bad = p.clone();
        bad.bands[0].freq = 5.0;
        assert!(from_file_json(&to_file_json(&bad)).is_err());
        let mut bad = p.clone();
        bad.bands = vec![EqBand::default(); 17];
        assert!(from_file_json(&to_file_json(&bad)).is_err());
        let mut bad = p.clone();
        bad.graphic_gains = vec![0.0; 9];
        assert!(from_file_json(&to_file_json(&bad)).is_err());
        let mut bad = p.clone();
        bad.name = "a\u{7}b".into();
        assert!(from_file_json(&to_file_json(&bad)).is_err());
        let huge = format!(
            "{{\"Format\":\"soundstage-eq\",\"Pad\":\"{}\"}}",
            "x".repeat(70_000)
        );
        assert!(from_file_json(&huge).is_err());
        // non-finite numbers cannot even be written as JSON; a huge exponent overflows
        assert!(from_file_json(
            r#"{"Format":"soundstage-eq","Version":1,"Preset":{"Name":"x","PreampDb":1e999}}"#
        )
        .is_err());
    }
}
