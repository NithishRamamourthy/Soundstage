//! Headphone correction: a stage of its own in the processing chain that evens out the
//! headphones' own frequency response, so the binaural renderer's output reaches the ear
//! closer to how it was meant to sound. It is separate from the Soundstage EQ (the user's
//! taste), and both apply.
//!
//! What is in here:
//! - `parse`: strict readers for the correction files the AutoEq project publishes and
//!   Equalizer APO reads (`ParametricEQ.txt`, `FixedBandEQ.txt`, `GraphicEQ.txt`), with
//!   size and range limits. Nothing is guessed: a line that is not understood rejects the
//!   whole file with its line number.
//! - `Correction`: one model's correction as settings.json keeps it, with where it came
//!   from and the noise control mode it was measured in, when the user knows it.
//! - `design`: the correction compiled for one sample rate into RBJ biquads (`biquad.rs`),
//!   with automatic headroom so the stage never boosts above unity. A graphic EQ curve is
//!   fitted with 31 fixed third-octave peaking filters (least squares on the dB response,
//!   refined three times); the remaining fit error is reported.
//! - `MODELS`: what this build knows about each supported Sony model's published
//!   measurements. No measurement data is built in: none that was found comes with a
//!   licence that allows redistributing it here (docs/calibration.md lists what was found
//!   and why). The app says so per model and offers import and the Soundstage EQ instead.
//!
//! The stage runs in `FxChain` (chain.rs) with the same cascade processor as the
//! Soundstage EQ: no allocation, no locks, a 20 ms crossfade on every change, no delay.

use super::biquad::{Coefs, FilterKind};
use super::eq::{peak_boost_db, Cascade, CascadeProcessor, FREQ_RANGE, GAIN_RANGE, Q_RANGE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// Longest correction file accepted.
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Longest line accepted (a GraphicEQ line with 1024 points fits).
pub const MAX_LINE_CHARS: usize = 32 * 1024;
/// Most filters in a parametric or fixed-band file (AutoEq writes 10).
pub const MAX_FILTERS: usize = 20;
/// Fewest and most points on a GraphicEQ line (AutoEq writes 127).
pub const GRAPHIC_POINTS: (usize, usize) = (2, 1024);
/// Frequencies a GraphicEQ point may have, Hz.
pub const GRAPHIC_FREQ_RANGE: (f64, f64) = (10.0, 24000.0);
/// Gains a GraphicEQ point may have, dB.
pub const GRAPHIC_GAIN_RANGE: (f64, f64) = (-30.0, 30.0);
/// Preamp a file may ask for, dB.
pub const PREAMP_RANGE: (f64, f64) = (-30.0, 12.0);
/// Longest name or source label kept.
pub const MAX_LABEL_CHARS: usize = 80;
/// The third-octave centres (ISO 266) the graphic fit places its filters at.
pub const GRAPHIC_CENTRES: [f64; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10000.0, 12500.0, 16000.0, 20000.0,
];
/// Q of the graphic fit's filters: about two thirds of an octave wide, so neighbours
/// overlap and the cascade stays smooth between centres.
pub const GRAPHIC_FIT_Q: f64 = 2.0;
/// Biquads in the stage: enough for 31 fitted bands or 20 parametric filters.
pub const CASCADE_LEN: usize = 32;
/// The frequencies AutoEq's FixedBandEQ uses (10 bands, Q 1.41).
pub const FIXED_BAND_FREQS: [f64; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// The correction compiled for one sample rate.
pub type CorrectionDesign = Cascade<CASCADE_LEN>;
/// The audio-side runner (the same crossfading cascade as the Soundstage EQ).
pub type CorrectionProcessor = CascadeProcessor<CASCADE_LEN>;

/// Which file format a correction came from (named after the files: ParametricEQ...).
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CorrectionFormat {
    #[default]
    #[serde(rename = "ParametricEQ")]
    ParametricEq,
    #[serde(rename = "FixedBandEQ")]
    FixedBandEq,
    #[serde(rename = "GraphicEQ")]
    GraphicEq,
}

impl CorrectionFormat {
    pub fn code(self) -> &'static str {
        match self {
            CorrectionFormat::ParametricEq => "ParametricEQ",
            CorrectionFormat::FixedBandEq => "FixedBandEQ",
            CorrectionFormat::GraphicEq => "GraphicEQ",
        }
    }
}

/// The headphones' own sound mode a correction was measured in. Only the user (reading
/// the source) can say; files do not record it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MeasuredMode {
    #[default]
    #[serde(rename = "unknown")]
    Unknown,
    /// Noise cancelling on.
    #[serde(rename = "nc")]
    NoiseCancelling,
    /// Ambient sound (transparency) on.
    #[serde(rename = "ambient")]
    Ambient,
    /// Noise cancelling and ambient sound both off.
    #[serde(rename = "off")]
    Off,
    /// Played through the headphone cable rather than Bluetooth.
    #[serde(rename = "wired")]
    Wired,
}

impl MeasuredMode {
    pub fn code(self) -> &'static str {
        match self {
            MeasuredMode::Unknown => "unknown",
            MeasuredMode::NoiseCancelling => "nc",
            MeasuredMode::Ambient => "ambient",
            MeasuredMode::Off => "off",
            MeasuredMode::Wired => "wired",
        }
    }

    pub fn from_code(code: &str) -> Option<MeasuredMode> {
        Some(match code {
            "unknown" => MeasuredMode::Unknown,
            "nc" => MeasuredMode::NoiseCancelling,
            "ambient" => MeasuredMode::Ambient,
            "off" => MeasuredMode::Off,
            "wired" => MeasuredMode::Wired,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            MeasuredMode::Unknown => "not stated",
            MeasuredMode::NoiseCancelling => "noise cancelling on",
            MeasuredMode::Ambient => "ambient sound on",
            MeasuredMode::Off => "noise cancelling off",
            MeasuredMode::Wired => "headphone cable",
        }
    }

    /// The noise control mode this corresponds to ("nc", "ambient", "off"), if any.
    pub fn noise_code(self) -> Option<&'static str> {
        match self {
            MeasuredMode::NoiseCancelling => Some("nc"),
            MeasuredMode::Ambient => Some("ambient"),
            MeasuredMode::Off => Some("off"),
            _ => None,
        }
    }
}

/// One filter of a parametric or fixed-band correction.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CorrectionFilter {
    pub kind: FilterKind,
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
}

/// One model's correction, as settings.json keeps it ("HeadphoneCorrection.Models").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Correction {
    /// Apply it while this model is the one in use.
    pub enabled: bool,
    /// The file's name without its extension (or the user's label).
    pub name: String,
    pub format: CorrectionFormat,
    /// Where the user says it came from (free text, may be empty).
    pub source: String,
    pub measured_mode: MeasuredMode,
    /// The file's own preamp, dB (0 for a GraphicEQ file, which has none).
    pub preamp_db: f64,
    /// ParametricEQ and FixedBandEQ: the filters, in file order (filters marked OFF are
    /// not kept).
    pub filters: Vec<CorrectionFilter>,
    /// GraphicEQ: [frequency Hz, gain dB] points, rising frequency.
    pub points: Vec<[f64; 2]>,
    /// Unix seconds.
    pub imported_at: u64,
    /// Fields a newer Soundstage added, kept so saving never drops them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Correction {
    fn default() -> Self {
        Correction {
            enabled: true,
            name: String::new(),
            format: CorrectionFormat::ParametricEq,
            source: String::new(),
            measured_mode: MeasuredMode::Unknown,
            preamp_db: 0.0,
            filters: Vec::new(),
            points: Vec::new(),
            imported_at: 0,
            extra: Map::new(),
        }
    }
}

fn in_range(v: f64, r: (f64, f64)) -> bool {
    v.is_finite() && v >= r.0 && v <= r.1
}

/// A name or source label: trimmed, at most 80 characters, no control characters.
pub fn clean_label(text: &str, allow_empty: bool) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() && !allow_empty {
        return Err("the name is empty".into());
    }
    if t.chars().count() > MAX_LABEL_CHARS {
        return Err(format!("longer than {} characters", MAX_LABEL_CHARS));
    }
    if t.chars().any(|c| c.is_control()) {
        return Err("has control characters".into());
    }
    Ok(t.to_string())
}

fn check_filter(f: &CorrectionFilter) -> Result<(), String> {
    if !in_range(f.freq, FREQ_RANGE) {
        return Err(format!(
            "frequency must be {} to {} Hz",
            FREQ_RANGE.0, FREQ_RANGE.1
        ));
    }
    if !in_range(f.gain_db, GAIN_RANGE) {
        return Err(format!(
            "gain must be {} to {} dB",
            GAIN_RANGE.0, GAIN_RANGE.1
        ));
    }
    if !in_range(f.q, Q_RANGE) {
        return Err(format!("Q must be {} to {}", Q_RANGE.0, Q_RANGE.1));
    }
    Ok(())
}

impl Correction {
    /// The same checks as an imported file, used on what settings.json holds (a hand-
    /// edited file must never put an out-of-range filter in the audio path).
    pub fn validate(&self) -> Result<(), String> {
        clean_label(&self.name, false).map_err(|e| format!("name: {}", e))?;
        clean_label(&self.source, true).map_err(|e| format!("source: {}", e))?;
        if !in_range(self.preamp_db, PREAMP_RANGE) {
            return Err(format!(
                "preamp must be {} to {} dB",
                PREAMP_RANGE.0, PREAMP_RANGE.1
            ));
        }
        match self.format {
            CorrectionFormat::GraphicEq => {
                if !self.filters.is_empty() {
                    return Err("a graphic EQ has points, not filters".into());
                }
                check_points(&self.points)?;
            }
            _ => {
                if !self.points.is_empty() {
                    return Err("a parametric EQ has filters, not points".into());
                }
                if self.filters.is_empty() {
                    return Err("no filters".into());
                }
                if self.filters.len() > MAX_FILTERS {
                    return Err(format!(
                        "too many filters ({}; at most {})",
                        self.filters.len(),
                        MAX_FILTERS
                    ));
                }
                for (i, f) in self.filters.iter().enumerate() {
                    check_filter(f).map_err(|e| format!("filter {}: {}", i + 1, e))?;
                }
            }
        }
        Ok(())
    }

    /// For the app: what the file holds and what the stage does with it at 48 kHz.
    pub fn to_json(&self) -> Value {
        let d = design(self, 48000.0);
        json!({
            "enabled": self.enabled,
            "name": self.name,
            "format": self.format.code(),
            "source": self.source,
            "measuredMode": self.measured_mode.code(),
            "measuredModeLabel": self.measured_mode.label(),
            "preampDb": self.preamp_db,
            "appliedPreampDb": round2(d.applied_preamp_db),
            "maxBoostDb": round2(d.max_boost_db),
            "fitErrorDb": d.fit_error_db.map(round2),
            "filters": self.filters.iter().map(|f| json!({ "kind": kind_code(f.kind), "freq": f.freq, "gainDb": f.gain_db, "q": f.q })).collect::<Vec<_>>(),
            "points": self.points.len(),
            "bands": d.cascade.count,
            "importedAt": self.imported_at,
            "curve": d.curve(48000.0, 48),
        })
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn check_points(points: &[[f64; 2]]) -> Result<(), String> {
    if points.len() < GRAPHIC_POINTS.0 || points.len() > GRAPHIC_POINTS.1 {
        return Err(format!(
            "a graphic EQ needs {} to {} points (found {})",
            GRAPHIC_POINTS.0,
            GRAPHIC_POINTS.1,
            points.len()
        ));
    }
    let mut last = f64::NEG_INFINITY;
    for (i, [f, g]) in points.iter().enumerate() {
        if !in_range(*f, GRAPHIC_FREQ_RANGE) {
            return Err(format!(
                "point {}: frequency must be {} to {} Hz",
                i + 1,
                GRAPHIC_FREQ_RANGE.0,
                GRAPHIC_FREQ_RANGE.1
            ));
        }
        if !in_range(*g, GRAPHIC_GAIN_RANGE) {
            return Err(format!(
                "point {}: gain must be {} to {} dB",
                i + 1,
                GRAPHIC_GAIN_RANGE.0,
                GRAPHIC_GAIN_RANGE.1
            ));
        }
        if *f <= last {
            return Err(format!("point {}: frequencies must rise", i + 1));
        }
        last = *f;
    }
    Ok(())
}

/// The Equalizer APO name of a filter kind.
pub fn kind_code(k: FilterKind) -> &'static str {
    match k {
        FilterKind::Peaking => "PK",
        FilterKind::LowShelf => "LSC",
        FilterKind::HighShelf => "HSC",
        FilterKind::LowPass => "LPQ",
        FilterKind::HighPass => "HPQ",
        FilterKind::Notch => "NO",
        FilterKind::BandPass => "BP",
    }
}

// ------------------------------------------------------------------ parsing

/// A number as these files write it: optional sign, digits, optional decimal point.
/// Rejects anything else (no commas, exponents, "inf" or "nan").
fn number(tok: &str) -> Option<f64> {
    let t = tok.strip_prefix(['+', '-']).unwrap_or(tok);
    if t.is_empty() || t.starts_with('.') && t.len() == 1 {
        return None;
    }
    let mut dots = 0;
    for c in t.chars() {
        match c {
            '0'..='9' => {}
            '.' => dots += 1,
            _ => return None,
        }
    }
    if dots > 1 {
        return None;
    }
    tok.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn eq_ci(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Reads "Preamp: -6.2 dB".
fn parse_preamp(rest: &str) -> Result<f64, String> {
    let toks: Vec<&str> = rest.split_whitespace().collect();
    let v = match toks.as_slice() {
        [v, unit] if eq_ci(unit, "dB") => number(v),
        [v] => v
            .strip_suffix("dB")
            .or_else(|| v.strip_suffix("db"))
            .and_then(number),
        _ => None,
    }
    .ok_or("the preamp must look like \"Preamp: -6.2 dB\"")?;
    if !in_range(v, PREAMP_RANGE) {
        return Err(format!(
            "the preamp must be {} to {} dB",
            PREAMP_RANGE.0, PREAMP_RANGE.1
        ));
    }
    Ok(v)
}

/// Reads what follows "Filter N:": "ON PK Fc 105 Hz Gain 2.3 dB Q 0.70". Returns None
/// for a filter switched OFF.
fn parse_filter(rest: &str) -> Result<Option<CorrectionFilter>, String> {
    let toks: Vec<&str> = rest.split_whitespace().collect();
    let (state, kind_tok, mut i) = match toks.as_slice() {
        [s, k, ..] => (*s, *k, 2),
        _ => return Err("a filter needs ON or OFF and a type".into()),
    };
    let on = if eq_ci(state, "ON") {
        true
    } else if eq_ci(state, "OFF") {
        false
    } else {
        return Err(format!("expected ON or OFF, found \"{}\"", state));
    };
    let kind = match kind_tok.to_ascii_uppercase().as_str() {
        "PK" | "PEQ" => FilterKind::Peaking,
        "LSC" | "LS" => FilterKind::LowShelf,
        "HSC" | "HS" => FilterKind::HighShelf,
        "LPQ" => FilterKind::LowPass,
        "HPQ" => FilterKind::HighPass,
        "NO" => FilterKind::Notch,
        "BP" => FilterKind::BandPass,
        other => return Err(format!("filter type \"{}\" is not supported (PK, LSC, HSC, LS and HS with Q, LPQ, HPQ, NO and BP are)", other)),
    };
    let (mut fc, mut gain, mut q) = (None, None, None);
    while i < toks.len() {
        let key = toks[i];
        let val = toks
            .get(i + 1)
            .copied()
            .ok_or_else(|| format!("\"{}\" has no value", key))?;
        let v = number(val).ok_or_else(|| format!("\"{}\" is not a number", val))?;
        i += 2;
        let unit = toks.get(i).copied();
        if eq_ci(key, "Fc") {
            if fc.replace(v).is_some() {
                return Err("Fc is given twice".into());
            }
            if unit.is_some_and(|u| eq_ci(u, "Hz")) {
                i += 1;
            } else {
                return Err("Fc must be followed by Hz".into());
            }
        } else if eq_ci(key, "Gain") {
            if gain.replace(v).is_some() {
                return Err("Gain is given twice".into());
            }
            if unit.is_some_and(|u| eq_ci(u, "dB")) {
                i += 1;
            } else {
                return Err("Gain must be followed by dB".into());
            }
        } else if eq_ci(key, "Q") {
            if q.replace(v).is_some() {
                return Err("Q is given twice".into());
            }
        } else {
            return Err(format!(
                "\"{}\" is not understood (expected Fc, Gain or Q)",
                key
            ));
        }
    }
    let fc = fc.ok_or("the filter has no Fc")?;
    let q = q.ok_or("the filter has no Q (shelves need an explicit Q here)")?;
    let gain = match kind {
        FilterKind::Peaking | FilterKind::LowShelf | FilterKind::HighShelf => {
            gain.ok_or("the filter has no Gain")?
        }
        _ => {
            if gain.is_some_and(|g| g != 0.0) {
                return Err("this filter type has no gain".into());
            }
            0.0
        }
    };
    let f = CorrectionFilter {
        kind,
        freq: fc,
        gain_db: gain,
        q,
    };
    check_filter(&f)?;
    Ok(on.then_some(f))
}

/// Reads what follows "GraphicEQ:": "20 -1.2; 21 -1.3; ...".
fn parse_graphic(rest: &str) -> Result<Vec<[f64; 2]>, String> {
    let mut points = Vec::new();
    for (n, part) in rest.split(';').enumerate() {
        let p = part.trim();
        if p.is_empty() {
            // a trailing semicolon is fine; an empty point between two is not
            if n > 0 && rest.trim_end().ends_with(';') {
                continue;
            }
            return Err(format!("point {} is empty", n + 1));
        }
        if points.len() >= GRAPHIC_POINTS.1 {
            return Err(format!("more than {} points", GRAPHIC_POINTS.1));
        }
        let toks: Vec<&str> = p.split_whitespace().collect();
        let [f, g] = toks.as_slice() else {
            return Err(format!("point {} must be a frequency and a gain", n + 1));
        };
        let (Some(f), Some(g)) = (number(f), number(g)) else {
            return Err(format!("point {} is not two numbers", n + 1));
        };
        points.push([f, g]);
    }
    check_points(&points)?;
    Ok(points)
}

/// Parses a correction file's text. `name` is the file's name without its extension.
/// Accepted: AutoEq's ParametricEQ.txt and FixedBandEQ.txt (Equalizer APO "Preamp:" and
/// "Filter N:" lines) and GraphicEQ.txt (one "GraphicEQ:" line); "#" comments and blank
/// lines. Anything else (Channel:, Device:, Include:, a second preamp, a mix of filters
/// and a graphic EQ, more than 20 filters) rejects the file, naming the line.
pub fn parse(text: &str, name: &str) -> Result<Correction, String> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "the file is larger than {} KB",
            MAX_FILE_BYTES / 1024
        ));
    }
    let text = text.trim_start_matches('\u{feff}');
    let mut preamp: Option<f64> = None;
    let mut filters: Vec<CorrectionFilter> = Vec::new();
    let mut filter_lines = 0usize;
    let mut points: Option<Vec<[f64; 2]>> = None;
    for (idx, raw) in text.lines().enumerate() {
        let n = idx + 1;
        if raw.chars().count() > MAX_LINE_CHARS {
            return Err(format!("line {} is too long", n));
        }
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((head, rest)) = line.split_once(':') else {
            return Err(format!("line {}: not understood (\"{}\")", n, short(line)));
        };
        let head = head.trim();
        let at = |e: String| format!("line {}: {}", n, e);
        if eq_ci(head, "Preamp") {
            if preamp.is_some() {
                return Err(at("a second Preamp line".into()));
            }
            preamp = Some(parse_preamp(rest).map_err(at)?);
        } else if head.len() >= 6
            && eq_ci(&head[..6], "Filter")
            && head[6..].trim().chars().all(|c| c.is_ascii_digit())
        {
            if points.is_some() {
                return Err(at(
                    "a file holds filters or a GraphicEQ line, not both".into()
                ));
            }
            filter_lines += 1;
            if filter_lines > MAX_FILTERS {
                return Err(at(format!("more than {} filters", MAX_FILTERS)));
            }
            if let Some(f) = parse_filter(rest).map_err(at)? {
                filters.push(f);
            }
        } else if eq_ci(head, "GraphicEQ") {
            if points.is_some() {
                return Err(at("a second GraphicEQ line".into()));
            }
            if filter_lines > 0 {
                return Err(at(
                    "a file holds filters or a GraphicEQ line, not both".into()
                ));
            }
            points = Some(parse_graphic(rest).map_err(at)?);
        } else if [
            "Channel",
            "Device",
            "Include",
            "Copy",
            "Convolution",
            "Delay",
            "Stage",
            "If",
            "ElseIf",
            "Else",
            "EndIf",
            "Eval",
        ]
        .iter()
        .any(|k| eq_ci(head, k))
        {
            return Err(at(format!("\"{}:\" is an Equalizer APO command Soundstage does not support; use a plain ParametricEQ, FixedBandEQ or GraphicEQ file", head)));
        } else {
            return Err(at(format!("not understood (\"{}\")", short(line))));
        }
    }
    let name = clean_label(name, true)
        .ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Imported correction".into());
    let mut c = Correction {
        name,
        preamp_db: preamp.unwrap_or(0.0),
        ..Default::default()
    };
    if let Some(points) = points {
        c.format = CorrectionFormat::GraphicEq;
        c.points = points;
    } else {
        if filter_lines == 0 {
            return Err("no filters or GraphicEQ line found: this is not a ParametricEQ, FixedBandEQ or GraphicEQ file".into());
        }
        if filters.is_empty() {
            return Err("every filter in the file is switched off".into());
        }
        let fixed = filters.len() == FIXED_BAND_FREQS.len()
            && filters
                .iter()
                .zip(FIXED_BAND_FREQS.iter())
                .all(|(f, want)| {
                    f.kind == FilterKind::Peaking
                        && (f.freq - want).abs() < 0.5
                        && (f.q - std::f64::consts::SQRT_2).abs() < 0.01
                });
        c.format = if fixed {
            CorrectionFormat::FixedBandEq
        } else {
            CorrectionFormat::ParametricEq
        };
        c.filters = filters;
    }
    c.validate()?;
    Ok(c)
}

fn short(line: &str) -> String {
    let s: String = line.chars().take(40).collect();
    if line.chars().count() > 40 {
        format!("{}…", s)
    } else {
        s
    }
}

// ------------------------------------------------------------------- design

/// A correction compiled for one sample rate, with what the app shows about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Designed {
    pub cascade: CorrectionDesign,
    /// The preamp the stage applies, dB: the file's preamp or the headroom the filters
    /// need, whichever is lower.
    pub applied_preamp_db: f64,
    /// The filters' highest boost, dB (0 or more).
    pub max_boost_db: f64,
    /// GraphicEQ: the largest difference between the file's points and the fitted
    /// filters, dB, over the points this rate can reproduce.
    pub fit_error_db: Option<f64>,
}

impl Designed {
    /// The correction's response (filters and applied preamp) at `n` log-spaced
    /// frequencies from 20 Hz to 20 kHz, as [Hz, dB] pairs rounded for display.
    pub fn curve(&self, fs: f64, n: usize) -> Vec<[f64; 2]> {
        let top = (fs * 0.49).min(20000.0);
        (0..n)
            .map(|i| {
                let f = 20.0 * (top / 20.0).powf(i as f64 / (n.max(2) - 1) as f64);
                [
                    f.round(),
                    round2(self.cascade.bands_db(f, fs) + self.applied_preamp_db),
                ]
            })
            .collect()
    }
}

/// The value of a piecewise-linear curve (in log frequency) at `f`; the end points hold
/// outside the curve's range.
fn interp(points: &[[f64; 2]], f: f64) -> f64 {
    if f <= points[0][0] {
        return points[0][1];
    }
    let last = points[points.len() - 1];
    if f >= last[0] {
        return last[1];
    }
    let k = points.partition_point(|p| p[0] <= f);
    let (a, b) = (points[k - 1], points[k]);
    let t = (f.ln() - a[0].ln()) / (b[0].ln() - a[0].ln());
    a[1] + t * (b[1] - a[1])
}

/// Solves `m x = y` (n x n, row-major) by Gaussian elimination with partial pivoting.
fn solve(mut m: Vec<f64>, mut y: Vec<f64>, n: usize) -> Option<Vec<f64>> {
    for col in 0..n {
        let piv = (col..n).max_by(|a, b| m[a * n + col].abs().total_cmp(&m[b * n + col].abs()))?;
        if m[piv * n + col].abs() < 1e-12 {
            return None;
        }
        if piv != col {
            for k in 0..n {
                m.swap(col * n + k, piv * n + k);
            }
            y.swap(col, piv);
        }
        for r in col + 1..n {
            let factor = m[r * n + col] / m[col * n + col];
            if factor != 0.0 {
                for k in col..n {
                    m[r * n + k] -= factor * m[col * n + k];
                }
                y[r] -= factor * y[col];
            }
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let s: f64 = (r + 1..n).map(|k| m[r * n + k] * x[k]).sum();
        x[r] = (y[r] - s) / m[r * n + r];
    }
    Some(x)
}

/// Fits peaking filters at the third-octave centres below 0.49 x the rate to a graphic EQ
/// curve. The gains come from regularised least squares on the filters' dB responses
/// (each measured at a 12 dB probe gain) over the file's points and the centres, so the
/// fit holds between centres too; then three corrections from the cascade's actual
/// response, which is not quite linear in the gains. Returns the filters and the largest
/// error over the file's points from 20 Hz up to that limit (at most 20 kHz).
fn fit_graphic(points: &[[f64; 2]], fs: f64) -> (Vec<Coefs>, f64) {
    let top = (fs * 0.49).min(FREQ_RANGE.1 * 1.01);
    let centres: Vec<f64> = GRAPHIC_CENTRES
        .iter()
        .copied()
        .filter(|f| *f < fs * 0.49)
        .collect();
    let n = centres.len();
    // where the fit is judged: the file's points in range, and every centre
    let mut at: Vec<f64> = points
        .iter()
        .map(|p| p[0])
        .filter(|f| *f >= FREQ_RANGE.0 && *f <= top)
        .collect();
    at.extend(centres.iter().copied());
    let target: Vec<f64> = at.iter().map(|f| interp(points, *f)).collect();
    const PROBE: f64 = 12.0;
    const RIDGE: f64 = 1e-3;
    // a[k][j]: filter j's response at frequency k per dB of gain
    let a: Vec<Vec<f64>> = {
        let probes: Vec<Coefs> = centres
            .iter()
            .map(|c| Coefs::design(FilterKind::Peaking, fs, *c, GRAPHIC_FIT_Q, PROBE))
            .collect();
        at.iter()
            .map(|f| {
                probes
                    .iter()
                    .map(|c| c.magnitude_db(*f, fs) / PROBE)
                    .collect()
            })
            .collect()
    };
    let mut ata = vec![0.0; n * n];
    for row in &a {
        for i in 0..n {
            for j in 0..n {
                ata[i * n + j] += row[i] * row[j];
            }
        }
    }
    for i in 0..n {
        ata[i * n + i] += RIDGE * at.len() as f64;
    }
    let lsq = |rhs: &[f64]| -> Option<Vec<f64>> {
        let mut atb = vec![0.0; n];
        for (row, t) in a.iter().zip(rhs) {
            for j in 0..n {
                atb[j] += row[j] * t;
            }
        }
        solve(ata.clone(), atb, n)
    };
    let design = |gains: &[f64]| -> Vec<Coefs> {
        centres
            .iter()
            .zip(gains)
            .map(|(f, g)| Coefs::design(FilterKind::Peaking, fs, *f, GRAPHIC_FIT_Q, *g))
            .collect()
    };
    let response = |cs: &[Coefs], f: f64| -> f64 { cs.iter().map(|c| c.magnitude_db(f, fs)).sum() };
    let clamp = |g: &mut Vec<f64>| {
        g.iter_mut()
            .for_each(|v| *v = v.clamp(GAIN_RANGE.0, GAIN_RANGE.1))
    };
    let mut gains =
        lsq(&target).unwrap_or_else(|| centres.iter().map(|f| interp(points, *f)).collect());
    clamp(&mut gains);
    for _ in 0..3 {
        let cs = design(&gains);
        let resid: Vec<f64> = at
            .iter()
            .zip(&target)
            .map(|(f, t)| t - response(&cs, *f))
            .collect();
        if let Some(step) = lsq(&resid) {
            for (g, s) in gains.iter_mut().zip(step) {
                *g += s;
            }
            clamp(&mut gains);
        }
    }
    let cs = design(&gains);
    let err = at
        .iter()
        .zip(&target)
        .map(|(f, t)| (t - response(&cs, *f)).abs())
        .fold(0.0, f64::max);
    (cs, err)
}

/// Compiles a correction for a sample rate. Filters at or above 0.49 x the rate cannot be
/// realised and are left out (as the Soundstage EQ does). The preamp is the file's or the
/// filters' highest boost negated, whichever is lower, so the stage never raises the
/// level above unity anywhere.
pub fn design(c: &Correction, fs: f64) -> Designed {
    let mut cascade = CorrectionDesign::IDENTITY;
    let mut fit_error_db = None;
    match c.format {
        CorrectionFormat::GraphicEq => {
            if c.points.len() >= GRAPHIC_POINTS.0 {
                let (cs, err) = fit_graphic(&c.points, fs);
                for k in cs {
                    cascade.push(k);
                }
                fit_error_db = Some(err);
            }
        }
        _ => {
            for f in c.filters.iter().take(MAX_FILTERS) {
                if f.freq >= fs * 0.49 {
                    continue;
                }
                cascade.push(Coefs::design(f.kind, fs, f.freq, f.q, f.gain_db));
            }
        }
    }
    let max_boost_db = peak_boost_db(&cascade, fs).max(0.0);
    let applied_preamp_db = c.preamp_db.min(-max_boost_db);
    cascade.auto_db = applied_preamp_db - c.preamp_db;
    cascade.preamp = 10f64.powf(applied_preamp_db / 20.0);
    Designed {
        cascade,
        applied_preamp_db,
        max_boost_db,
        fit_error_db,
    }
}

// ---------------------------------------------------------------- the models

/// What this build knows about one supported model's published measurements.
#[derive(Clone, Copy, Debug)]
pub struct ModelInfo {
    /// The HAL's model id (`hal::models::Model::id`).
    pub id: &'static str,
    /// Built-in correction data: none for any model (see the module notes).
    pub built_in: bool,
    /// Published measurements of this model that were found, by who measured them (as
    /// listed in the AutoEq project's index, December 2026). None may be included here.
    pub published: &'static [&'static str],
}

/// The models the correction can be chosen for: the HAL's table models.
pub const MODELS: [ModelInfo; 3] = [
    ModelInfo {
        id: "WH-1000XM6",
        built_in: false,
        published: &[
            "oratory1990",
            "Kuulokenurkka",
            "Super Review (Bluetooth, and analog cable)",
        ],
    },
    ModelInfo {
        id: "WH-1000XM5",
        built_in: false,
        published: &["oratory1990", "Super Review", "Rtings (Brüel & Kjær 5128)"],
    },
    ModelInfo {
        id: "WH-1000XM4",
        built_in: false,
        published: &[
            "oratory1990",
            "crinacle (GRAS 43AG-7)",
            "Rtings (Brüel & Kjær 5128)",
            "HypetheSonics (noise cancelling on, and off)",
        ],
    },
];

pub fn model_info(id: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|m| m.id == id)
}

/// What the app says about a model that has no built-in data.
pub fn no_data_note(id: &str) -> String {
    format!(
        "No shareable measurement for the {} is built in. Published measurements and correction EQs exist, but none comes with a licence that lets Soundstage include it. Import a correction file you obtained yourself (ParametricEQ, FixedBandEQ or GraphicEQ text file), or shape the sound by hand with the Soundstage EQ.",
        id
    )
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Made-up values in the AutoEq ParametricEQ layout (not a measurement).
    pub const PARAMETRIC: &str = "Preamp: -6.4 dB\r\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\r\nFilter 2: ON PK Fc 2234 Hz Gain -3.8 dB Q 1.41\r\nFilter 3: ON PK Fc 5650 Hz Gain 4.0 dB Q 3.00\r\nFilter 4: OFF PK Fc 200 Hz Gain 1.0 dB Q 1.00\r\nFilter 5: ON HSC Fc 10000 Hz Gain -2.5 dB Q 0.70\r\n";

    fn fixed_text() -> String {
        let mut t = String::from("Preamp: -4.0 dB\n");
        for (i, f) in FIXED_BAND_FREQS.iter().enumerate() {
            t += &format!(
                "Filter {}: ON PK Fc {} Hz Gain {:.1} dB Q 1.41\n",
                i + 1,
                f,
                (i as f64 - 4.5) * 0.7
            );
        }
        t
    }

    /// AutoEq-style GraphicEQ text from a smooth made-up curve (not a measurement):
    /// 127 log-spaced points, 20 Hz to about 19.9 kHz.
    pub fn graphic_text(curve: impl Fn(f64) -> f64) -> String {
        let pts: Vec<String> = (0..127)
            .map(|i| 20.0 * 1.0560f64.powi(i))
            .map(|f| format!("{} {:.1}", f.round(), curve(f)))
            .collect();
        format!("GraphicEQ: {}", pts.join("; "))
    }

    fn smooth(f: f64) -> f64 {
        // a low shelf, a presence dip and a treble peak, built from cookbook filters
        let fs = 96000.0;
        let parts = [
            Coefs::design(FilterKind::LowShelf, fs, 120.0, 0.7, -4.0),
            Coefs::design(FilterKind::Peaking, fs, 2500.0, 1.2, -3.0),
            Coefs::design(FilterKind::Peaking, fs, 7000.0, 2.0, 4.0),
        ];
        parts.iter().map(|c| c.magnitude_db(f, fs)).sum::<f64>() - 2.0
    }

    #[test]
    fn parametric_file_reads_exactly() {
        let c = parse(PARAMETRIC, "Sony WH-1000XM5 ParametricEQ").unwrap();
        assert_eq!(c.format, CorrectionFormat::ParametricEq);
        assert_eq!(c.preamp_db, -6.4);
        assert_eq!(c.filters.len(), 4, "the OFF filter is not kept");
        assert_eq!(
            c.filters[0],
            CorrectionFilter {
                kind: FilterKind::LowShelf,
                freq: 105.0,
                gain_db: 5.5,
                q: 0.7
            }
        );
        assert_eq!(c.filters[3].kind, FilterKind::HighShelf);
        assert_eq!(c.name, "Sony WH-1000XM5 ParametricEQ");
        assert!(c.enabled && c.points.is_empty());
        // comments, blank lines, a byte order mark, any case, numbered or not
        let loose =
            "\u{feff}# made by hand\n\npreamp: -1 db\nfilter: on pk fc 1000 hz gain -1 db q 1\n";
        let c = parse(loose, "x").unwrap();
        assert_eq!((c.preamp_db, c.filters.len()), (-1.0, 1));
        // no preamp line means 0 dB
        assert_eq!(
            parse("Filter 1: ON PK Fc 1000 Hz Gain -2 dB Q 1", "x")
                .unwrap()
                .preamp_db,
            0.0
        );
    }

    #[test]
    fn fixed_band_and_graphic_files_are_recognised() {
        let c = parse(&fixed_text(), "fixed").unwrap();
        assert_eq!(c.format, CorrectionFormat::FixedBandEq);
        assert_eq!(c.filters.len(), 10);
        let g = parse(&graphic_text(smooth), "graphic").unwrap();
        assert_eq!(g.format, CorrectionFormat::GraphicEq);
        assert_eq!(g.points.len(), 127);
        assert_eq!(g.preamp_db, 0.0);
        assert!(g.filters.is_empty());
        // a trailing semicolon is accepted
        assert!(parse("GraphicEQ: 20 -1; 1000 0; 20000 -2;", "g").is_ok());
    }

    #[test]
    fn invalid_files_are_rejected_with_the_line() {
        let cases: &[(&str, &str)] = &[
            ("", "no filters"),
            ("hello world", "line 1"),
            (
                "Preamp: -3 dB\nPreamp: -2 dB\nFilter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1",
                "second Preamp",
            ),
            ("Preamp: lots", "Preamp: -6.2 dB"),
            (
                "Preamp: -40 dB\nFilter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1",
                "preamp must be",
            ),
            ("Filter 1: ON XX Fc 1000 Hz Gain 1 dB Q 1", "not supported"),
            ("Filter 1: MAYBE PK Fc 1000 Hz Gain 1 dB Q 1", "ON or OFF"),
            ("Filter 1: ON PK Fc 1000 Hz Gain 1 dB", "no Q"),
            ("Filter 1: ON LS Fc 100 Hz Gain 3 dB", "no Q"),
            ("Filter 1: ON PK Gain 1 dB Q 1", "no Fc"),
            ("Filter 1: ON PK Fc 1000 Hz Q 1", "no Gain"),
            ("Filter 1: ON PK Fc 1000 Gain 1 dB Q 1", "followed by Hz"),
            ("Filter 1: ON PK Fc 1,000 Hz Gain 1 dB Q 1", "not a number"),
            ("Filter 1: ON PK Fc 1e3 Hz Gain 1 dB Q 1", "not a number"),
            ("Filter 1: ON PK Fc nan Hz Gain 1 dB Q 1", "not a number"),
            ("Filter 1: ON PK Fc 1000 Hz Gain 40 dB Q 1", "gain must be"),
            ("Filter 1: ON PK Fc 5 Hz Gain 1 dB Q 1", "frequency must be"),
            ("Filter 1: ON PK Fc 1000 Hz Gain 1 dB Q 0", "Q must be"),
            ("Filter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1 Q 2", "twice"),
            (
                "Filter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1 Bw 2",
                "not understood",
            ),
            ("Filter 1: ON HPQ Fc 30 Hz Gain 3 dB Q 0.7", "no gain"),
            ("Filter 1: OFF PK Fc 1000 Hz Gain 1 dB Q 1", "switched off"),
            (
                "Channel: L\nFilter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1",
                "does not support",
            ),
            ("Include: other.txt", "does not support"),
            (
                "Filter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1\nGraphicEQ: 20 0; 20000 0",
                "not both",
            ),
            (
                "GraphicEQ: 20 0; 20000 0\nFilter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1",
                "not both",
            ),
            ("GraphicEQ: 20 0", "2 to 1024 points"),
            ("GraphicEQ: 20 0; 10 1", "must rise"),
            ("GraphicEQ: 20 0; 30 0", ""),
            ("GraphicEQ: 20 0;; 30 0", "empty"),
            ("GraphicEQ: 20 0; 30 99", "gain must be"),
            ("GraphicEQ: 20 0; 30000 0", "frequency must be"),
            ("GraphicEQ: 20; 30 0", "frequency and a gain"),
            (
                "GraphicEQ: 20 0; 30 0\nGraphicEQ: 20 0; 30 0",
                "second GraphicEQ",
            ),
        ];
        for (text, want) in cases {
            let r = parse(text, "x");
            if want.is_empty() {
                assert!(r.is_ok(), "{:?} should be accepted: {:?}", text, r);
                continue;
            }
            let e = r.expect_err(text);
            assert!(e.contains(want), "{:?}: {:?} lacks {:?}", text, e, want);
        }
        // line numbers point at the problem
        let e = parse(
            "Preamp: -1 dB\n# fine\nFilter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1\nnonsense",
            "x",
        )
        .unwrap_err();
        assert!(e.starts_with("line 4:"), "{}", e);
    }

    #[test]
    fn oversized_files_are_rejected() {
        let big = format!(
            "# {}\nFilter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1\n",
            "x".repeat(MAX_FILE_BYTES as usize)
        );
        assert!(parse(&big, "x").unwrap_err().contains("larger than 64 KB"));
        let long_line = format!(
            "Filter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1 {}",
            " ".repeat(MAX_LINE_CHARS)
        );
        assert!(parse(&long_line, "x").unwrap_err().contains("too long"));
        let many: String = (1..=21)
            .map(|i| format!("Filter {}: ON PK Fc {} Hz Gain 1 dB Q 1\n", i, 100 * i))
            .collect();
        assert!(parse(&many, "x")
            .unwrap_err()
            .contains("more than 20 filters"));
        let twenty: String = (1..=20)
            .map(|i| format!("Filter {}: ON PK Fc {} Hz Gain 1 dB Q 1\n", i, 100 * i))
            .collect();
        assert_eq!(parse(&twenty, "x").unwrap().filters.len(), 20);
        let pts: Vec<String> = (0..1025).map(|i| format!("{} 0", 20 + i)).collect();
        assert!(parse(&format!("GraphicEQ: {}", pts.join("; ")), "x")
            .unwrap_err()
            .contains("more than 1024"));
        let pts: Vec<String> = (0..1024).map(|i| format!("{} 0", 20 + i)).collect();
        assert_eq!(
            parse(&format!("GraphicEQ: {}", pts.join("; ")), "x")
                .unwrap()
                .points
                .len(),
            1024
        );
    }

    #[test]
    fn names_and_labels_are_cleaned() {
        assert_eq!(parse(PARAMETRIC, "  ").unwrap().name, "Imported correction");
        assert_eq!(
            parse(PARAMETRIC, &"n".repeat(81)).unwrap().name,
            "Imported correction"
        );
        assert!(
            clean_label("ok", false).is_ok()
                && clean_label("", true).is_ok()
                && clean_label("", false).is_err()
                && clean_label("a\u{7}", true).is_err()
        );
    }

    #[test]
    fn design_has_the_file_response_at_filter_centres() {
        let fs = 48000.0;
        let c = parse("Preamp: -8 dB\nFilter 1: ON PK Fc 1000 Hz Gain 6 dB Q 4\nFilter 2: ON PK Fc 6000 Hz Gain -5 dB Q 4", "x").unwrap();
        let d = design(&c, fs);
        assert_eq!(d.cascade.count, 2);
        // narrow, well separated bands: each centre carries its own gain
        assert!(
            (d.cascade.bands_db(1000.0, fs) - 6.0).abs() < 0.05,
            "{}",
            d.cascade.bands_db(1000.0, fs)
        );
        assert!((d.cascade.bands_db(6000.0, fs) + 5.0).abs() < 0.05);
        // the file's preamp is lower than the headroom needed: it is kept
        assert!((d.applied_preamp_db + 8.0).abs() < 1e-9);
        assert!(d.max_boost_db > 5.9 && d.max_boost_db < 6.1);
        assert!(d.fit_error_db.is_none());
    }

    #[test]
    fn preamp_never_lets_the_stage_boost() {
        let fs = 48000.0;
        // the file asks for no preamp although it boosts 6 dB: the stage takes 6 dB off
        let c = parse(
            "Filter 1: ON PK Fc 1000 Hz Gain 6 dB Q 1\nFilter 2: ON PK Fc 1200 Hz Gain 3 dB Q 1",
            "x",
        )
        .unwrap();
        let d = design(&c, fs);
        assert!(
            d.max_boost_db > 6.0,
            "overlapping bands add up: {}",
            d.max_boost_db
        );
        assert!((d.applied_preamp_db + d.max_boost_db).abs() < 1e-9);
        let top = (0..=400)
            .map(|i| 20.0 * 1000f64.powf(i as f64 / 400.0))
            .map(|f| d.cascade.bands_db(f, fs) + d.applied_preamp_db)
            .fold(f64::MIN, f64::max);
        assert!(top <= 1e-6, "{}", top);
        assert!(d.cascade.auto_db < 0.0);
        // a file that only cuts keeps its own preamp (0 here)
        let cut = parse("Filter 1: ON PK Fc 1000 Hz Gain -6 dB Q 1", "x").unwrap();
        assert_eq!(design(&cut, fs).applied_preamp_db, 0.0);
    }

    #[test]
    fn filters_above_nyquist_are_left_out() {
        let c = parse(
            "Filter 1: ON PK Fc 1000 Hz Gain -3 dB Q 1\nFilter 2: ON PK Fc 19000 Hz Gain -3 dB Q 1",
            "x",
        )
        .unwrap();
        assert_eq!(design(&c, 48000.0).cascade.count, 2);
        assert_eq!(design(&c, 32000.0).cascade.count, 1);
    }

    #[test]
    fn graphic_fit_follows_the_curve() {
        for (fs, worst) in [(44100.0, 1.5), (48000.0, 1.0), (96000.0, 0.6)] {
            let c = parse(&graphic_text(smooth), "g").unwrap();
            let d = design(&c, fs);
            // the reported error is the largest over every point up to 20 kHz; the top
            // octave near the Nyquist limit is the hardest part at 44.1 kHz
            let err = d.fit_error_db.unwrap();
            assert!(err < worst, "{} Hz: fit error {} dB", fs, err);
            assert_eq!(d.cascade.count, 31);
            // up to 16 kHz the fit is within the files' own 0.1 dB rounding plus 0.5 dB
            let below16k = c
                .points
                .iter()
                .filter(|p| p[0] <= 16000.0)
                .map(|[f, g]| (g - d.cascade.bands_db(*f, fs)).abs())
                .fold(0.0, f64::max);
            assert!(below16k < 0.6, "{} Hz: {} dB below 16 kHz", fs, below16k);
            // the made-up curve peaks above 0 dB, so headroom comes off
            assert!(d.max_boost_db > 0.5 && (d.applied_preamp_db + d.max_boost_db).abs() < 1e-9);
        }
        // a flat curve fits with all gains near zero
        let flat = design(&parse(&graphic_text(|_| 0.0), "flat").unwrap(), 48000.0);
        assert!(flat.fit_error_db.unwrap() < 0.01 && flat.max_boost_db < 0.01);
        // a low rate keeps only the centres it can realise
        let low = design(&parse(&graphic_text(smooth), "g").unwrap(), 32000.0);
        assert_eq!(low.cascade.count, 29);
    }

    #[test]
    fn interpolation_holds_the_ends() {
        let p = [[100.0, 1.0], [1000.0, 3.0]];
        assert_eq!(interp(&p, 10.0), 1.0);
        assert_eq!(interp(&p, 5000.0), 3.0);
        assert!((interp(&p, 316.227766) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn processor_applies_the_correction_and_bypass_is_identical() {
        let fs = 48000.0;
        let c = parse("Filter 1: ON PK Fc 1000 Hz Gain -6 dB Q 1", "x").unwrap();
        let d = design(&c, fs).cascade;
        let mut p = CorrectionProcessor::new(fs);
        let tone: Vec<f32> = (0..2 * 48000)
            .map(|i| {
                (0.3 * (2.0 * std::f64::consts::PI * 1000.0 * (i / 2) as f64 / fs).sin()) as f32
            })
            .collect();
        let mut buf = tone.clone();
        p.process(&mut buf, 48000);
        assert_eq!(buf, tone, "nothing set: untouched");
        p.set(&d);
        let mut buf = tone.clone();
        p.process(&mut buf, 48000);
        let rms = |b: &[f32]| {
            (b[48000..].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / 48000.0).sqrt()
        };
        let gain = 20.0 * (rms(&buf) / rms(&tone)).log10();
        assert!((gain + 6.0).abs() < 0.05, "{}", gain);
        p.set(&CorrectionDesign::IDENTITY);
        let mut buf = tone.clone();
        p.process(&mut buf, 48000); // fades out, then idle
        let mut buf = tone.clone();
        p.process(&mut buf, 48000);
        assert_eq!(
            buf, tone,
            "after switching off the output is bit for bit the input"
        );
    }

    #[test]
    fn stored_corrections_validate_like_files() {
        let mut c = parse(PARAMETRIC, "x").unwrap();
        assert!(c.validate().is_ok());
        c.filters[0].gain_db = 99.0;
        assert!(c.validate().is_err());
        let mut g = parse(&graphic_text(smooth), "g").unwrap();
        g.filters.push(CorrectionFilter {
            kind: FilterKind::Peaking,
            freq: 1000.0,
            gain_db: 0.0,
            q: 1.0,
        });
        assert!(g.validate().is_err());
        let empty = Correction {
            name: "x".into(),
            ..Default::default()
        };
        assert!(empty.validate().is_err());
        let text = serde_json::to_string(&parse(PARAMETRIC, "x").unwrap()).unwrap();
        assert!(
            text.contains("\"Format\":\"ParametricEQ\"")
                && text.contains("\"MeasuredMode\":\"unknown\"")
                && text.contains("\"Kind\":\"LowShelf\""),
            "{}",
            text
        );
        let back: Correction = serde_json::from_str(&text).unwrap();
        assert_eq!(back, parse(PARAMETRIC, "x").unwrap());
    }

    #[test]
    fn every_table_model_is_listed_and_none_has_built_in_data() {
        for id in ["WH-1000XM6", "WH-1000XM5", "WH-1000XM4"] {
            let m = model_info(id).unwrap();
            assert!(!m.built_in && !m.published.is_empty());
            assert!(no_data_note(id).contains(id));
            assert!(crate::hal::models::detect(id).in_table());
        }
        assert!(model_info("WF-1000XM5").is_none());
    }
}
