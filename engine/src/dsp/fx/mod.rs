//! Soundstage's own post-render processing: the room stage, the Soundstage EQ, stereo
//! tools, dynamics, a final safety limiter, meters and a spectrum tap, applied to the
//! binaural stereo that the renderer produces.
//!
//! Chain order (see docs/dsp-and-room.md):
//! room (modelled or impulse response) -> EQ preamp and bands -> bass management ->
//! crossfeed -> width -> balance -> mono -> headphone correction (correction.rs) ->
//! loudness normaliser -> compressor ->
//! look-ahead limiter -> safety limiter (-0.3 dBFS, always on unless the chain is
//! bypassed) -> meters and spectrum tap.
//!
//! Threads: the control side (`FxHandle`, on the command thread) turns settings into
//! plain parameter structs for each running chain's sample rate and hands them over
//! through a triple buffer; the audio side (`FxChain`) picks them up at the start of a
//! block without locks or allocation. Impulse response engines are built on the control
//! side and passed through atomic pointers; replaced ones come back the same way to be
//! freed on the control side.

pub mod biquad;
pub mod chain;
pub mod control;
pub mod correction;
pub mod crossfeed;
pub mod dynamics;
pub mod eq;
pub mod handoff;
pub mod spectrum;
pub mod width;

pub use chain::{FxHandle, ProcessedRenderer};

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Everything the processing chain does apart from the room, as saved in settings.json
/// under "Processing".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ProcessingConfig {
    /// Off bypasses the whole chain (room included): the renderer's output passes
    /// bit for bit.
    pub enabled: bool,
    pub eq: eq::EqConfig,
    pub bass: width::BassConfig,
    pub crossfeed: crossfeed::CrossfeedConfig,
    /// Stereo width, percent: 0 mono, 100 unchanged, 200 widest.
    pub width_percent: f64,
    /// -100 full left to 100 full right.
    pub balance: f64,
    pub mono: bool,
    pub loudness: dynamics::LoudnessConfig,
    pub compressor: dynamics::CompressorConfig,
    pub limiter: dynamics::LimiterConfig,
    /// The user's saved Soundstage EQ presets.
    pub user_presets: Vec<eq::EqPreset>,
}

impl Default for ProcessingConfig {
    fn default() -> Self {
        ProcessingConfig {
            enabled: true,
            eq: eq::EqConfig::default(),
            bass: width::BassConfig::default(),
            crossfeed: crossfeed::CrossfeedConfig::default(),
            width_percent: 100.0,
            balance: 0.0,
            mono: false,
            loudness: dynamics::LoudnessConfig::default(),
            compressor: dynamics::CompressorConfig::default(),
            limiter: dynamics::LimiterConfig::default(),
            user_presets: Vec::new(),
        }
    }
}

impl ProcessingConfig {
    /// Brings every value into range; drops user presets that fail validation, duplicate
    /// a name or shadow a built-in one.
    pub fn sanitize(&mut self) {
        self.eq.sanitize();
        self.bass.sanitize();
        self.crossfeed.sanitize();
        self.loudness.sanitize();
        self.compressor.sanitize();
        self.limiter.sanitize();
        self.width_percent = if self.width_percent.is_finite() {
            self.width_percent.clamp(0.0, 200.0)
        } else {
            100.0
        };
        self.balance = if self.balance.is_finite() {
            self.balance.clamp(-100.0, 100.0)
        } else {
            0.0
        };
        let mut kept: Vec<eq::EqPreset> = Vec::new();
        for mut p in std::mem::take(&mut self.user_presets) {
            let Ok(name) = eq::clean_name(&p.name) else {
                continue;
            };
            p.name = name;
            if p.validate().is_err()
                || eq::find_builtin(&p.name).is_some()
                || kept.iter().any(|k| k.name.eq_ignore_ascii_case(&p.name))
            {
                continue;
            }
            kept.push(p);
            if kept.len() == eq::MAX_USER_PRESETS {
                break;
            }
        }
        self.user_presets = kept;
    }

    /// Resets every processing control, keeping the user's saved presets.
    pub fn reset_keeping_presets(&mut self) {
        let presets = std::mem::take(&mut self.user_presets);
        *self = ProcessingConfig {
            user_presets: presets,
            ..Default::default()
        };
    }
}

const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Checks a path the app sends for import or export: absolute, no `..`, no device or
/// `\\?\` namespaces, no reserved Windows device names, the expected extension, and (for
/// a file that must exist) a regular file no larger than `max_bytes`. For a new file, its
/// folder must exist and the path must not be a folder.
pub fn check_user_path(
    path: &str,
    ext: &str,
    must_exist: bool,
    max_bytes: u64,
) -> Result<PathBuf, String> {
    if path.is_empty() || path.len() > 1024 || path.contains('\0') {
        return Err("invalid file path".into());
    }
    let lower = path.replace('/', "\\").to_ascii_lowercase();
    if lower.starts_with("\\\\.\\") || lower.starts_with("\\\\?\\") || lower.starts_with("\\??\\") {
        return Err("device paths are not allowed".into());
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err("the path must be absolute".into());
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("the path must not contain '..'".into());
    }
    let ok_ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case(ext))
        .unwrap_or(false);
    if !ok_ext {
        return Err(format!("the file must have a .{} extension", ext));
    }
    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
        let base = stem
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        if RESERVED_NAMES.contains(&base.as_str()) {
            return Err("that file name is reserved by Windows".into());
        }
    }
    if must_exist {
        let meta = std::fs::metadata(p).map_err(|e| format!("cannot open the file ({})", e))?;
        if !meta.is_file() {
            return Err("not a regular file".into());
        }
        if meta.len() > max_bytes {
            return Err(if max_bytes >= 1024 * 1024 {
                format!("the file is larger than {} MB", max_bytes / (1024 * 1024))
            } else {
                format!("the file is larger than {} KB", max_bytes.div_ceil(1024))
            });
        }
    } else {
        let parent = p.parent().ok_or("the path has no folder")?;
        if !parent.is_dir() {
            return Err("the folder does not exist".into());
        }
        if p.is_dir() {
            return Err("the path is a folder".into());
        }
    }
    Ok(p.to_path_buf())
}

/// Short self-test of the processing chain for `--selftest`: bypass is bit-exact, the
/// safety limiter holds its ceiling, and a chain wrapping a renderer keeps a quiet signal
/// unchanged.
pub fn selftest() -> Vec<(String, bool)> {
    use crate::dsp::Renderer;
    let mut out = Vec::new();
    let rate = 48000u32;
    let handle = FxHandle::new(
        &ProcessingConfig::default(),
        &crate::dsp::room::RoomConfig::default(),
    );
    let mut chain = handle.new_chain(rate);
    let mut rng = crate::dsp::Rng::new(5);
    let loud: Vec<f32> = (0..2 * 4800).map(|_| (rng.signed() * 2.5) as f32).collect();
    let mut buf = loud.clone();
    chain.process(&mut buf, 4800);
    let ceiling = dynamics::db_to_lin(dynamics::SAFETY_CEILING_DB) as f32;
    let peak = buf.iter().fold(0f32, |a, v| a.max(v.abs()));
    out.push((
        format!(
            "safety limiter holds -0.3 dBFS on a +8 dBFS signal (peak {:.3})",
            peak
        ),
        peak <= ceiling,
    ));

    let off = ProcessingConfig {
        enabled: false,
        ..Default::default()
    };
    handle.update(&off, &crate::dsp::room::RoomConfig::default());
    let mut buf = loud.clone();
    chain.process(&mut buf, 4800);
    out.push((
        "bypassed chain passes audio bit for bit".into(),
        buf == loud,
    ));

    // the wrapper as the engine will use it: a pass-through renderer plus the chain
    struct Pass;
    impl Renderer for Pass {
        fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]) {
            output[..frames * 2].copy_from_slice(&input[..frames * 2]);
        }
    }
    let handle = FxHandle::new(
        &ProcessingConfig::default(),
        &crate::dsp::room::RoomConfig::default(),
    );
    let mut r = ProcessedRenderer::new(Box::new(Pass), &handle, rate);
    let quiet: Vec<f32> = (0..2 * 4800)
        .map(|i| 0.25 * (i as f32 * 0.01).sin())
        .collect();
    let mut o = vec![0f32; quiet.len()];
    r.process(&quiet, 4800, &mut o);
    out.push((
        "default chain leaves a quiet signal unchanged".into(),
        o == quiet,
    ));

    // headphone correction: a made-up file in the AutoEq layout (not a measurement)
    let parsed = correction::parse("Preamp: -7 dB\nFilter 1: ON PK Fc 1000 Hz Gain -6 dB Q 4\nFilter 2: ON PK Fc 6000 Hz Gain 4 dB Q 4", "selftest");
    let ok_parse = parsed
        .as_ref()
        .map(|c| c.filters.len() == 2)
        .unwrap_or(false);
    out.push((
        "headphone correction file parses (2 filters)".into(),
        ok_parse,
    ));
    if let Ok(c) = parsed {
        let handle = FxHandle::new(
            &ProcessingConfig::default(),
            &crate::dsp::room::RoomConfig::default(),
        );
        let mut chain = handle.new_chain(rate);
        handle.set_correction(Some(&c));
        let tone = |f: f64, t0: usize| -> Vec<f32> {
            (0..2 * 9600)
                .map(|i| {
                    (0.1 * (2.0 * std::f64::consts::PI * f * ((t0 + i / 2) as f64) / rate as f64)
                        .sin()) as f32
                })
                .collect()
        };
        let mut gain_at = |f: f64| {
            let mut last = 0.0;
            for k in 0..3 {
                let input = tone(f, k * 9600);
                let mut buf = input.clone();
                chain.process(&mut buf, 9600);
                let e = |b: &[f32]| b.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
                last = 10.0 * (e(&buf) / e(&input)).log10();
            }
            last
        };
        let g1 = gain_at(1000.0);
        let g6 = gain_at(6000.0);
        out.push((format!("headphone correction: 1 kHz {:+.1} dB (want -13.0), 6 kHz {:+.1} dB (want -3.0), no added delay", g1, g6), (g1 + 13.0).abs() < 0.2 && (g6 + 3.0).abs() < 0.2 && chain.latency_frames() == 0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processing_config_round_trips_with_pascal_case() {
        let mut c = ProcessingConfig::default();
        c.eq.enabled = true;
        c.user_presets.push(eq::EqPreset {
            name: "Mine".into(),
            ..Default::default()
        });
        let text = serde_json::to_string(&c).unwrap();
        assert!(
            text.contains("\"Eq\"")
                && text.contains("\"UserPresets\"")
                && text.contains("\"WidthPercent\"")
        );
        let back: ProcessingConfig = serde_json::from_str(&text).unwrap();
        assert_eq!(back, c);
        // missing keys fall back to defaults
        let partial: ProcessingConfig = serde_json::from_str(r#"{"Mono":true}"#).unwrap();
        assert!(partial.mono && partial.enabled && partial.width_percent == 100.0);
    }

    #[test]
    fn sanitize_filters_user_presets() {
        let mut c = ProcessingConfig::default();
        let p = |n: &str| eq::EqPreset {
            name: n.into(),
            ..Default::default()
        };
        c.user_presets = vec![
            p("A"),
            p("a"),
            p("Flat"),
            p(""),
            eq::EqPreset {
                graphic_gains: vec![],
                ..p("B")
            },
            p("C"),
        ];
        c.sanitize();
        let names: Vec<&str> = c.user_presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["A", "C"]);
    }

    #[test]
    fn path_checks() {
        let dir = std::env::temp_dir().join(format!("ss-fx-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("eq.json");
        std::fs::write(&file, "{}").unwrap();
        let f = file.to_str().unwrap();
        assert!(check_user_path(f, "json", true, 1024).is_ok());
        assert!(check_user_path(f, "JSON", true, 1024).is_ok());
        assert!(check_user_path(f, "wav", true, 1024).is_err());
        assert!(check_user_path(f, "json", true, 1).is_err()); // too large
        assert!(check_user_path("eq.json", "json", false, 0).is_err()); // relative
        let up = format!("{}/../eq.json", dir.to_str().unwrap());
        assert!(check_user_path(&up, "json", false, 0).is_err());
        assert!(check_user_path(r"\\.\COM1.json", "json", false, 0).is_err());
        assert!(check_user_path(r"\\?\C:\x.json", "json", false, 0).is_err());
        let con = dir.join("con.json");
        assert!(check_user_path(con.to_str().unwrap(), "json", false, 0).is_err());
        let new = dir.join("new.json");
        assert!(check_user_path(new.to_str().unwrap(), "json", false, 0).is_ok());
        assert!(check_user_path(new.to_str().unwrap(), "json", true, 1024).is_err()); // missing
        let missing_dir = dir.join("nope").join("x.json");
        assert!(check_user_path(missing_dir.to_str().unwrap(), "json", false, 0).is_err());
        let folder = dir.join("folder.json");
        std::fs::create_dir_all(&folder).unwrap();
        assert!(check_user_path(folder.to_str().unwrap(), "json", false, 0).is_err());
        assert!(check_user_path(folder.to_str().unwrap(), "json", true, 1024).is_err());
        assert!(check_user_path("", "json", false, 0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn selftest_section_passes() {
        for (name, ok) in selftest() {
            assert!(ok, "{}", name);
        }
    }
}
