//! The `correction.*` commands: the headphone correction (dsp/fx/correction.rs) per
//! headphone model, on the command thread (a child module of app.rs, so it owns the
//! settings). Which model is in use and the notes are decided in service/hp_correction.rs.
//! Protocol: docs/calibration.md#headphone-correction.

use super::AppService;
use crate::dsp::fx::check_user_path;
use crate::dsp::fx::correction::{self, clean_label, MeasuredMode};
use crate::service::hp_correction::{self, check_choice, Detection, HeadsetSound, StateView};
use crate::service::protocol::{emit, Args, CmdError, Code};
use serde_json::{json, Value};

/// Every `correction.` command this engine knows.
pub(super) const CORRECTION_COMMANDS: &[&str] = &[
    "correction.get",
    "correction.set",
    "correction.import",
    "correction.clear",
    "correction.compare",
];

/// A change to one model's stored correction.
type Edit = Box<dyn FnOnce(&mut correction::Correction)>;

/// What the command thread last saw of the headphones in use.
#[derive(Default)]
pub(super) struct HpcState {
    detected: Option<Detection>,
    headset: HeadsetSound,
    /// What the last `correction` event was built from, to send one only on a change.
    last: String,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl AppService {
    /// At startup: repairs the saved key and applies the correction for what is known now.
    pub(super) fn correction_startup(&mut self) {
        if self.settings.headphone_correction.sanitize() {
            self.settings.save();
        }
        self.correction_refresh(false);
    }

    /// Hands the processing chain the correction for the model in use (or none).
    /// None while "Use Soundstage defaults" is on; the correction stays stored.
    fn correction_apply(&self) {
        let applied = self
            .settings
            .headphone_correction
            .applied(self.hpc.detected.as_ref().map(|d| d.model.as_str()))
            .filter(|_| self.sound().correction);
        self.fx.set_correction(applied);
    }

    /// Looks at the output device and the connected headphones again; applies a change of
    /// model at once and sends the `correction` event when anything shown changed (or
    /// always, with `force`). Once a second from `diagnostics_tick`, and after commands.
    pub(super) fn correction_refresh(&mut self, force: bool) {
        let active = self.headphones.active();
        let headset = active.as_ref().map(|(cand, s, m)| {
            (
                m.clone(),
                s.model.clone().unwrap_or_else(|| cand.name.clone()),
                hp_correction::headset_sound(m, s, self.settings.devices.allow_unverified),
            )
        });
        let output_name = self.output.as_ref().map(|d| d.name.clone());
        let detected = hp_correction::detect(
            output_name.as_deref(),
            headset.as_ref().map(|(m, n, _)| (m, n.as_str())),
        );
        self.hpc.detected = detected;
        self.hpc.headset = headset.map(|(_, _, h)| h).unwrap_or_default();
        self.correction_apply();
        let state = self.correction_state();
        let sig = state.to_string();
        if force || sig != self.hpc.last {
            self.hpc.last = sig;
            emit("correction", state);
        }
    }

    fn correction_state(&self) -> Value {
        StateView {
            config: &self.settings.headphone_correction,
            detected: self.hpc.detected.as_ref(),
            headset: &self.hpc.headset,
            processing_on: self.settings.processing.enabled,
            compare: self.fx.correction_compare(),
            defaults_on: self.defaults_on(),
        }
        .to_json()
    }

    /// The model a command means: its `model` argument, else the model `cfg` puts in use.
    fn correction_target(
        &self,
        a: &Args,
        cfg: &hp_correction::HeadphoneCorrectionConfig,
    ) -> Result<String, CmdError> {
        match a.str("model") {
            Some(m) => match check_choice(&m).map_err(CmdError::invalid)? {
                c if c == hp_correction::AUTO || c == hp_correction::NONE => Err(CmdError::invalid("Name a headphone model here, not auto or none.")),
                c => Ok(c),
            },
            None => cfg
                .effective(self.hpc.detected.as_ref().map(|d| d.model.as_str()))
                .ok_or_else(|| CmdError::invalid("No headphone model is in use. Choose your model first (Calibration page, Headphone model).")),
        }
    }

    fn correction_changed(&mut self) -> Value {
        self.settings.save();
        self.correction_refresh(true);
        self.correction_state()
    }

    pub(super) fn correction_command(&mut self, a: &Args) -> Result<Value, CmdError> {
        match a.cmd().as_str() {
            "correction.get" => {
                self.correction_refresh(false);
                Ok(self.correction_state())
            }
            "correction.set" => {
                let mut next = self.settings.headphone_correction.clone();
                if let Some(choice) = a.str("choice") {
                    next.model = check_choice(&choice).map_err(CmdError::invalid)?;
                }
                // the rest acts on the named model, or the one in use after the choice above
                let mut edits: Vec<Edit> = Vec::new();
                if let Some(on) = a.0.get("enabled") {
                    let on = on
                        .as_bool()
                        .ok_or_else(|| CmdError::invalid("\"enabled\" must be true or false."))?;
                    edits.push(Box::new(move |c| c.enabled = on));
                }
                if let Some(mode) = a.str("measuredMode") {
                    let mode = MeasuredMode::from_code(&mode).ok_or_else(|| {
                        CmdError::invalid(
                            "\"measuredMode\" must be unknown, nc, ambient, off or wired.",
                        )
                    })?;
                    edits.push(Box::new(move |c| c.measured_mode = mode));
                }
                if let Some(source) = a.str("source") {
                    let source = clean_label(&source, true)
                        .map_err(|e| CmdError::invalid(format!("Source: {}.", e)))?;
                    edits.push(Box::new(move |c| c.source = source));
                }
                if !edits.is_empty() {
                    let id = self.correction_target(a, &next)?;
                    let c = next.models.get_mut(&id).ok_or_else(|| {
                        CmdError::new(
                            Code::NotFound,
                            format!("There is no correction for the {}. Import one first.", id),
                        )
                    })?;
                    for edit in edits {
                        edit(c);
                    }
                }
                self.settings.headphone_correction = next;
                Ok(self.correction_changed())
            }
            "correction.import" => {
                let target = self.correction_target(a, &self.settings.headphone_correction)?;
                let path = a.str("path").unwrap_or_default();
                let p = check_user_path(&path, "txt", true, correction::MAX_FILE_BYTES)
                    .map_err(|e| CmdError::invalid(format!("Cannot import that file: {}.", e)))?;
                let bytes = std::fs::read(&p).map_err(|e| {
                    CmdError::new(Code::Io, format!("Cannot read the file: {}.", e))
                })?;
                let text = String::from_utf8(bytes)
                    .map_err(|_| CmdError::new(Code::Unsupported, "The file is not UTF-8 text."))?;
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string();
                let mut c = correction::parse(&text, &stem).map_err(|e| {
                    CmdError::new(
                        Code::Unsupported,
                        format!("Not a correction file Soundstage can use: {}.", e),
                    )
                })?;
                if let Some(mode) = a.str("measuredMode") {
                    c.measured_mode = MeasuredMode::from_code(&mode).ok_or_else(|| {
                        CmdError::invalid(
                            "\"measuredMode\" must be unknown, nc, ambient, off or wired.",
                        )
                    })?;
                }
                if let Some(source) = a.str("source") {
                    c.source = clean_label(&source, true)
                        .map_err(|e| CmdError::invalid(format!("Source: {}.", e)))?;
                }
                c.enabled = true;
                c.imported_at = now_secs();
                self.settings
                    .headphone_correction
                    .models
                    .insert(target.clone(), c);
                let mut state = self.correction_changed();
                state["imported"] = json!(target);
                Ok(state)
            }
            "correction.clear" => {
                let target = self.correction_target(a, &self.settings.headphone_correction)?;
                if self
                    .settings
                    .headphone_correction
                    .models
                    .remove(&target)
                    .is_none()
                {
                    return Err(CmdError::new(
                        Code::NotFound,
                        format!("There is no correction for the {}.", target),
                    ));
                }
                Ok(self.correction_changed())
            }
            "correction.compare" => {
                let on =
                    a.0.get("on")
                        .and_then(Value::as_bool)
                        .ok_or_else(|| CmdError::invalid("\"on\" must be true or false."))?;
                self.fx.set_correction_compare(on);
                self.correction_refresh(true);
                Ok(self.correction_state())
            }
            other => Err(CmdError::new(
                Code::UnknownCommand,
                format!("unknown command: {}", other),
            )),
        }
    }
}
