//! Head tracking preferences kept in settings.json under "TrackingConfig", and the numbers
//! the head pose derives from them.
//!
//! The older top-level keys stay authoritative for what they mean: "Tracking" switches
//! tracking on and off, "AutoCenter" the slow drift back to front and "PredictionMs" the
//! prediction horizon. This block only adds to them.

use serde::{Deserialize, Serialize};

pub const MODE_RELAXED: &str = "Relaxed";
pub const MODE_DEFAULT: &str = "Default";
pub const MODE_FAST: &str = "Fast";
/// The values were changed by hand and match no preset.
pub const MODE_CUSTOM: &str = "Custom";

pub const SENSITIVITY_RANGE: (f64, f64) = (0.25, 2.0);
pub const SMOOTHING_RANGE: (f64, f64) = (0.0, 1.0);
pub const PREDICTION_RANGE: (f64, f64) = (0.0, 1.5);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TrackingConfig {
    /// "Relaxed", "Default", "Fast" or "Custom".
    pub mode: String,
    /// Gain on head rotation; 1 follows the head exactly.
    pub sensitivity: f64,
    /// 0 (lightest) to 1 (heaviest) smoothing of sensor noise; 0.5 is the original tuning.
    pub smoothing: f64,
    /// Scales the "PredictionMs" horizon: 0 predicts nothing, 1 the full horizon.
    pub prediction_strength: f64,
    pub invert_yaw: bool,
    pub invert_pitch: bool,
    pub invert_roll: bool,
    /// Some people only want left/right turns tracked.
    pub pitch_enabled: bool,
    pub roll_enabled: bool,
}

impl Default for TrackingConfig {
    fn default() -> Self {
        TrackingConfig {
            mode: MODE_DEFAULT.to_string(),
            sensitivity: 1.0,
            smoothing: 0.5,
            prediction_strength: 1.0,
            invert_yaw: false,
            invert_pitch: false,
            invert_roll: false,
            pitch_enabled: true,
            roll_enabled: true,
        }
    }
}

/// (smoothing, prediction strength) for a responsiveness preset.
pub fn preset(mode: &str) -> Option<(f64, f64)> {
    match mode {
        MODE_RELAXED => Some((0.75, 0.6)),
        MODE_DEFAULT => Some((0.5, 1.0)),
        MODE_FAST => Some((0.2, 1.0)),
        _ => None,
    }
}

fn clamp_or(v: f64, range: (f64, f64), fallback: f64) -> f64 {
    if v.is_finite() {
        v.clamp(range.0, range.1)
    } else {
        fallback
    }
}

impl TrackingConfig {
    /// Brings values read from disk or the app into range and makes "Mode" agree with
    /// them, so a hand-edited file can never produce a NaN or a wild gain.
    pub fn sanitized(&self) -> TrackingConfig {
        let d = TrackingConfig::default();
        let mut c = self.clone();
        c.sensitivity = clamp_or(c.sensitivity, SENSITIVITY_RANGE, d.sensitivity);
        c.smoothing = clamp_or(c.smoothing, SMOOTHING_RANGE, d.smoothing);
        c.prediction_strength = clamp_or(
            c.prediction_strength,
            PREDICTION_RANGE,
            d.prediction_strength,
        );
        c.mode = c.matching_mode().to_string();
        c
    }

    /// The preset these values equal, or "Custom".
    pub fn matching_mode(&self) -> &'static str {
        for m in [MODE_RELAXED, MODE_DEFAULT, MODE_FAST] {
            if let Some((s, p)) = preset(m) {
                if (self.smoothing - s).abs() < 1e-6 && (self.prediction_strength - p).abs() < 1e-6
                {
                    return m;
                }
            }
        }
        MODE_CUSTOM
    }

    /// Applies a preset; false if the name is unknown.
    pub fn apply_preset(&mut self, mode: &str) -> bool {
        match preset(mode) {
            Some((s, p)) => {
                self.smoothing = s;
                self.prediction_strength = p;
                self.mode = mode.to_string();
                true
            }
            None => false,
        }
    }

    pub fn tuning(&self) -> Tuning {
        Tuning::from_config(&self.sanitized())
    }
}

/// The app-facing form of the preferences (camelCase), as sent in the `state` event.
impl TrackingConfig {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": self.mode,
            "sensitivity": self.sensitivity,
            "smoothing": self.smoothing,
            "predictionStrength": self.prediction_strength,
            "invertYaw": self.invert_yaw,
            "invertPitch": self.invert_pitch,
            "invertRoll": self.invert_roll,
            "pitchEnabled": self.pitch_enabled,
            "rollEnabled": self.roll_enabled,
        })
    }
}

/// Applies a `tracking.setConfig` command's arguments: any of mode, sensitivity,
/// smoothing, predictionStrength, invertYaw, invertPitch, invertRoll, pitchEnabled and
/// rollEnabled. A preset named in "mode" is applied first, so explicit numbers in the same
/// command win. Nothing changes if any argument is invalid. Returns whether anything
/// changed.
pub fn apply_command(
    config: &mut TrackingConfig,
    args: &serde_json::Value,
) -> Result<bool, String> {
    let mut next = config.sanitized();
    if let Some(v) = args.get("mode") {
        let mode = v.as_str().ok_or("mode must be text")?;
        if mode != MODE_CUSTOM && !next.apply_preset(mode) {
            return Err(format!("unknown tracking mode: {}", mode));
        }
    }
    let number = |name: &str, range: (f64, f64)| -> Result<Option<f64>, String> {
        match args.get(name) {
            None => Ok(None),
            Some(v) => match v.as_f64().filter(|x| x.is_finite()) {
                Some(x) => Ok(Some(x.clamp(range.0, range.1))),
                None => Err(format!("{} must be a number", name)),
            },
        }
    };
    let flag = |name: &str| -> Result<Option<bool>, String> {
        match args.get(name) {
            None => Ok(None),
            Some(v) => v
                .as_bool()
                .map(Some)
                .ok_or_else(|| format!("{} must be true or false", name)),
        }
    };
    if let Some(x) = number("sensitivity", SENSITIVITY_RANGE)? {
        next.sensitivity = x;
    }
    if let Some(x) = number("smoothing", SMOOTHING_RANGE)? {
        next.smoothing = x;
    }
    if let Some(x) = number("predictionStrength", PREDICTION_RANGE)? {
        next.prediction_strength = x;
    }
    for (name, slot) in [
        ("invertYaw", &mut next.invert_yaw),
        ("invertPitch", &mut next.invert_pitch),
        ("invertRoll", &mut next.invert_roll),
        ("pitchEnabled", &mut next.pitch_enabled),
        ("rollEnabled", &mut next.roll_enabled),
    ] {
        if let Some(b) = flag(name)? {
            *slot = b;
        }
    }
    let next = next.sanitized();
    let changed = next != *config;
    *config = next;
    Ok(changed)
}

/// One-Euro filter parameters: cutoff (Hz) = MIN_CUTOFF + BETA * angular speed (rad/s).
/// BETA makes a turn of about 2.5 rad/s pass almost unfiltered, as the original
/// sony-head-tracker filter did.
pub const ONE_EURO_BETA: f64 = 10.0;
/// Cutoff (Hz) for the speed estimate that drives the adaptive cutoff.
pub const ONE_EURO_SPEED_CUTOFF: f64 = 5.0;

/// The working numbers the head pose uses, derived from a `TrackingConfig`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    pub sensitivity: f64,
    /// One-Euro minimum cutoff (Hz) while the head is still.
    pub min_cutoff_hz: f64,
    /// Time constant (s) of the final output smoothing on the audio side.
    pub output_tau: f64,
    pub prediction_strength: f64,
    pub invert_yaw: bool,
    pub invert_pitch: bool,
    pub invert_roll: bool,
    pub pitch_enabled: bool,
    pub roll_enabled: bool,
}

impl Tuning {
    pub fn from_config(c: &TrackingConfig) -> Tuning {
        // 0 -> 8 Hz (light), 0.5 -> 1 Hz (original), 1 -> 0.125 Hz (heavy) while still.
        let min_cutoff_hz = 8f64.powf(1.0 - 2.0 * c.smoothing);
        Tuning {
            sensitivity: c.sensitivity,
            min_cutoff_hz,
            // 15 ms at the default, as before.
            output_tau: 0.030 * c.smoothing,
            prediction_strength: c.prediction_strength,
            invert_yaw: c.invert_yaw,
            invert_pitch: c.invert_pitch,
            invert_roll: c.invert_roll,
            pitch_enabled: c.pitch_enabled,
            roll_enabled: c.roll_enabled,
        }
    }
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning::from_config(&TrackingConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_keep_the_original_tuning() {
        let t = Tuning::default();
        assert!((t.min_cutoff_hz - 1.0).abs() < 1e-12);
        assert!((t.output_tau - 0.015).abs() < 1e-12);
        assert_eq!(t.sensitivity, 1.0);
        assert_eq!(t.prediction_strength, 1.0);
        assert!(t.pitch_enabled && t.roll_enabled);
        assert!(!t.invert_yaw && !t.invert_pitch && !t.invert_roll);
        assert_eq!(TrackingConfig::default().matching_mode(), MODE_DEFAULT);
    }

    #[test]
    fn presets_set_smoothing_and_prediction() {
        let mut c = TrackingConfig::default();
        assert!(c.apply_preset(MODE_RELAXED));
        assert_eq!(c.mode, MODE_RELAXED);
        let relaxed = c.tuning();
        assert!(c.apply_preset(MODE_FAST));
        let fast = c.tuning();
        assert!(fast.min_cutoff_hz > Tuning::default().min_cutoff_hz);
        assert!(relaxed.min_cutoff_hz < Tuning::default().min_cutoff_hz);
        assert!(relaxed.prediction_strength < fast.prediction_strength);
        assert!(fast.output_tau < relaxed.output_tau);
        assert!(!c.apply_preset("Turbo"));
        assert_eq!(c.mode, MODE_FAST);
        // Changing a value by hand makes it Custom.
        c.smoothing = 0.33;
        assert_eq!(c.sanitized().mode, MODE_CUSTOM);
    }

    #[test]
    fn sanitize_clamps_and_rejects_nan() {
        let c = TrackingConfig {
            sensitivity: f64::NAN,
            smoothing: 7.0,
            prediction_strength: -1.0,
            mode: "nonsense".into(),
            ..Default::default()
        };
        let s = c.sanitized();
        assert_eq!(s.sensitivity, 1.0);
        assert_eq!(s.smoothing, 1.0);
        assert_eq!(s.prediction_strength, 0.0);
        assert_eq!(s.mode, MODE_CUSTOM);
    }

    #[test]
    fn set_config_command_applies_presets_values_and_rejects_garbage() {
        let mut c = TrackingConfig::default();
        assert_eq!(
            apply_command(&mut c, &serde_json::json!({ "mode": "Fast" })),
            Ok(true)
        );
        assert_eq!(c.mode, MODE_FAST);
        assert_eq!(
            apply_command(&mut c, &serde_json::json!({ "mode": "Fast" })),
            Ok(false)
        );
        assert_eq!(
            apply_command(
                &mut c,
                &serde_json::json!({ "sensitivity": 9.0, "invertYaw": true, "rollEnabled": false })
            ),
            Ok(true)
        );
        assert_eq!(c.sensitivity, SENSITIVITY_RANGE.1);
        assert!(c.invert_yaw && !c.roll_enabled);
        // Preset plus explicit value: the value wins and the mode becomes Custom.
        assert_eq!(
            apply_command(
                &mut c,
                &serde_json::json!({ "mode": "Relaxed", "smoothing": 0.4 })
            ),
            Ok(true)
        );
        assert_eq!(c.smoothing, 0.4);
        assert_eq!(c.prediction_strength, 0.6);
        assert_eq!(c.mode, MODE_CUSTOM);
        let before = c.clone();
        assert!(apply_command(&mut c, &serde_json::json!({ "mode": "Turbo" })).is_err());
        assert!(apply_command(&mut c, &serde_json::json!({ "smoothing": "lots" })).is_err());
        assert!(apply_command(
            &mut c,
            &serde_json::json!({ "sensitivity": 1.2, "pitchEnabled": 1 })
        )
        .is_err());
        assert_eq!(c, before);
        let j = c.to_json();
        assert_eq!(j["predictionStrength"], 0.6);
        assert_eq!(j["rollEnabled"], false);
    }

    #[test]
    fn json_uses_pascal_case_and_fills_missing_keys() {
        let c: TrackingConfig =
            serde_json::from_str(r#"{"Sensitivity":1.5,"InvertYaw":true}"#).unwrap();
        assert_eq!(c.sensitivity, 1.5);
        assert!(c.invert_yaw);
        assert!(c.pitch_enabled);
        assert_eq!(c.mode, MODE_DEFAULT);
        let text = serde_json::to_string(&TrackingConfig::default()).unwrap();
        assert!(text.contains("\"PredictionStrength\":1.0"));
        assert!(text.contains("\"PitchEnabled\":true"));
    }
}
