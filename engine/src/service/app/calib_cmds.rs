//! The `calib.*` commands: the guided listening test that compares ear profiles
//! (calibration/). Runs on the command thread. Each trial plays through the engine's
//! test-sound path with the calibration bursts at the trial's direction, the trial's ear
//! profile and head tracking off; the normal playback paths are untouched. The engine
//! restarts the short test session for every trial (the direction is part of the test
//! source's layout), so the profile for each block is simply the session's profile.
//! Protocol: docs/calibration.md.

use super::AppService;
use crate::calibration::scoring::{Dir, DistanceBin};
use crate::calibration::{
    self, Plan, Session, TestKind, ALL_TESTS, DEFAULT_PROFILES, DEFAULT_TRIALS,
};
use crate::dsp::hrtf_set;
use crate::engine::{DemoSignal, EngineOptions};
use crate::service::protocol::{emit, log, Args, CmdError, Code};
use serde_json::{json, Value};

/// Every `calib.` command this engine knows.
pub(super) const CALIB_COMMANDS: &[&str] = &[
    "calib.status",
    "calib.start",
    "calib.answer",
    "calib.next",
    "calib.replay",
    "calib.stop",
    "calib.result",
    "calib.history",
    "calib.apply",
];

/// The calibration run in progress (if any) and what the test sound is doing for it.
#[derive(Default)]
pub(super) struct CalibState {
    session: Option<Session>,
    /// The current trial should be playing (the test sound runs for it).
    playing: bool,
    /// The last finished or stopped run that was saved, for `calib.apply`.
    last_saved: Option<String>,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn name_of(id: &str) -> String {
    hrtf_set::profile_name(id)
}

impl AppService {
    /// Called by `start_session`: while a calibration trial plays, the test sound becomes
    /// that trial's bursts. Anything else that starts a session ends calibration playback.
    pub(super) fn calibration_options(&mut self, mut o: EngineOptions) -> EngineOptions {
        if !self.calib.playing {
            return o;
        }
        if !self.testing || self.speaker_test.is_some() {
            self.calib.playing = false;
            return o;
        }
        let Some(t) = self.calib.session.as_ref().and_then(|s| s.current_trial()) else {
            self.calib.playing = false;
            return o;
        };
        o.demo = true;
        o.demo_mask = 0;
        o.demo_azimuth = t.target.dir.azimuth;
        o.demo_elevation = t.target.dir.elevation;
        o.demo_signal = DemoSignal::Calibration(t.signal());
        o.use_tracker = false;
        o.simple_model = false;
        o.ear_profile = t.profile.clone();
        o
    }

    /// Called when the test sound is toggled by hand: calibration playback stops being
    /// ours.
    pub(super) fn calibration_interrupted(&mut self) {
        if self.calib.playing {
            self.calib.playing = false;
            self.emit_calibration();
        }
    }

    fn calib_playing_now(&self) -> bool {
        self.calib.playing && self.testing
    }

    pub(super) fn emit_calibration(&self) {
        emit("calibration", self.calibration_json());
    }

    fn calibration_json(&self) -> Value {
        match &self.calib.session {
            None => {
                json!({ "active": false, "phase": "idle", "lastSaved": self.calib.last_saved, "disclaimer": calibration::DISCLAIMER })
            }
            Some(s) => {
                let phase = if s.finished {
                    "finished"
                } else if self.calib_playing_now() {
                    "playing"
                } else {
                    "waiting"
                };
                let mut v = s.progress_json();
                v["active"] = json!(!s.finished);
                v["phase"] = json!(phase);
                v["lastSaved"] = json!(self.calib.last_saved);
                v["disclaimer"] = json!(calibration::DISCLAIMER);
                if s.finished {
                    v["result"] = s.result_json(&name_of);
                }
                v
            }
        }
    }

    /// Plays the current trial (restarting the test session for it).
    fn calib_play(&mut self) -> Result<(), CmdError> {
        if self.is_on || self.recovery.is_recovering() {
            return Err(CmdError::invalid(
                "Turn spatial audio off first: the calibration test plays on its own.",
            ));
        }
        if self.output.is_none() {
            return Err(CmdError::new(
                Code::DeviceNotFound,
                "Choose your headphones first.",
            ));
        }
        if self
            .calib
            .session
            .as_ref()
            .and_then(|s| s.current_trial())
            .is_none()
        {
            return Err(CmdError::invalid("There is no trial to play."));
        }
        self.speaker_test_next = None;
        self.testing = true;
        self.calib.playing = true;
        self.start_session();
        self.emit_state();
        if !self.testing {
            self.calib.playing = false;
            let why = self
                .error
                .clone()
                .unwrap_or_else(|| "The test sound could not start.".into());
            return Err(CmdError::new(Code::Internal, why));
        }
        Ok(())
    }

    /// Stops the calibration bursts (the test sound) if they are playing.
    fn calib_silence(&mut self) {
        let was = self.calib_playing_now();
        self.calib.playing = false;
        if was {
            self.testing = false;
            self.engine.stop();
            self.update_idle_status();
            self.emit_state();
        }
    }

    /// Saves the run to the history folder (only if anything was answered).
    fn calib_save(&mut self) -> Option<String> {
        let s = self.calib.session.as_ref()?;
        if s.answered() == 0 {
            return None;
        }
        let dir = calibration::history_dir()?;
        let doc = s.to_file_json(now_secs(), &name_of);
        match calibration::save_history(&dir, &s.id, &doc) {
            Ok(_) => {
                self.calib.last_saved = Some(s.id.clone());
                Some(s.id.clone())
            }
            Err(e) => {
                log(&e);
                crate::service::protocol::record_error("io", &e);
                None
            }
        }
    }

    pub(super) fn calib_command(&mut self, a: &Args) -> Result<Value, CmdError> {
        let result = self.calib_command_inner(a);
        self.emit_calibration();
        result
    }

    fn calib_command_inner(&mut self, a: &Args) -> Result<Value, CmdError> {
        match a.cmd().as_str() {
            "calib.status" => Ok(self.calibration_json()),
            "calib.start" => {
                let all = hrtf_set::profiles();
                let installed: Vec<String> = all.iter().map(|p| p.id.clone()).collect();
                let recommended: Vec<String> = all
                    .iter()
                    .filter(|p| p.recommended)
                    .map(|p| p.id.clone())
                    .collect();
                let profiles = match a.0.get("profiles").and_then(Value::as_array) {
                    Some(list) => list
                        .iter()
                        .map(|v| {
                            v.as_str().map(str::to_string).ok_or_else(|| {
                                CmdError::invalid("\"profiles\" must be a list of ear profile ids.")
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                    None => calibration::default_profiles(
                        &self.settings.ear_profile,
                        &installed,
                        &recommended,
                        DEFAULT_PROFILES,
                    ),
                };
                let tests = match a.0.get("tests").and_then(Value::as_array) {
                    Some(list) => list
                        .iter()
                        .map(|v| v.as_str().and_then(TestKind::from_code).ok_or_else(|| CmdError::invalid("\"tests\" may hold \"frontBack\", \"elevation\", \"lateral\" and \"distance\".")))
                        .collect::<Result<Vec<_>, _>>()?,
                    None => ALL_TESTS.to_vec(),
                };
                let mut tests_unique: Vec<TestKind> = Vec::new();
                for t in tests {
                    if !tests_unique.contains(&t) {
                        tests_unique.push(t);
                    }
                }
                let trials = a
                    .num("trials")
                    .map(|v| v.round().max(0.0) as usize)
                    .unwrap_or(DEFAULT_TRIALS);
                let plan = Plan {
                    profiles,
                    trials_per_profile: trials,
                    tests: tests_unique,
                };
                plan.validate(&installed).map_err(CmdError::invalid)?;
                if self.is_on || self.recovery.is_recovering() {
                    return Err(CmdError::invalid(
                        "Turn spatial audio off first: the calibration test plays on its own.",
                    ));
                }
                if self.output.is_none() {
                    return Err(CmdError::new(
                        Code::DeviceNotFound,
                        "Choose your headphones first.",
                    ));
                }
                // Every profile must load: the renderer would otherwise fall back to the
                // built-in one and the comparison would be wrong.
                for p in &plan.profiles {
                    if let Err(e) = crate::dsp::hrtf_set::HrtfSet::for_profile(p, 48000) {
                        return Err(CmdError::invalid(format!(
                            "The ear profile \"{}\" cannot be used: {}",
                            name_of(p),
                            e
                        )));
                    }
                }
                // A run that was going is replaced (and saved if it has answers).
                if self
                    .calib
                    .session
                    .as_ref()
                    .map(|s| !s.finished)
                    .unwrap_or(false)
                {
                    self.calib_silence();
                    self.calib_save();
                }
                let now = now_secs();
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(now)
                    | 1;
                self.calib.session = Some(Session::new(plan, seed, now));
                self.calib_play()?;
                Ok(self.calibration_json())
            }
            "calib.answer" => {
                let trial = a
                    .num("trial")
                    .map(|v| v.round().max(0.0) as usize)
                    .unwrap_or(usize::MAX);
                let az = a.num("azimuth").unwrap_or(f64::NAN);
                let el = a.num("elevation").unwrap_or(f64::NAN);
                let distance = match a.str("distanceBin") {
                    Some(s) => Some(DistanceBin::from_code(&s).ok_or_else(|| {
                        CmdError::invalid("\"distanceBin\" must be \"near\" or \"far\".")
                    })?),
                    None => None,
                };
                let session = self
                    .calib
                    .session
                    .as_mut()
                    .ok_or_else(|| CmdError::invalid("No calibration is running."))?;
                session
                    .answer(trial, Dir::new(az, el), distance)
                    .map_err(CmdError::invalid)?;
                self.calib_silence();
                Ok(self.calibration_json())
            }
            "calib.next" => {
                let session = self
                    .calib
                    .session
                    .as_mut()
                    .ok_or_else(|| CmdError::invalid("No calibration is running."))?;
                if session.finished {
                    return Err(CmdError::invalid("The calibration has finished."));
                }
                let more = session.next();
                if more {
                    self.calib_play()?;
                } else {
                    self.calib_silence();
                    self.calib_save();
                }
                Ok(self.calibration_json())
            }
            "calib.replay" => {
                if self.calib.session.is_none() {
                    return Err(CmdError::invalid("No calibration is running."));
                }
                self.calib_play()?;
                Ok(self.calibration_json())
            }
            "calib.stop" => {
                self.calib_silence();
                let saved = if self
                    .calib
                    .session
                    .as_ref()
                    .map(|s| !s.finished)
                    .unwrap_or(false)
                {
                    self.calib_save()
                } else {
                    None
                };
                self.calib.session = None;
                Ok(json!({ "stopped": true, "saved": saved }))
            }
            "calib.result" => match a.str("runId") {
                Some(id) => {
                    let dir = calibration::history_dir().ok_or_else(|| {
                        CmdError::new(Code::Io, "No settings folder is available.")
                    })?;
                    let doc = calibration::read_history(&dir, &id)
                        .map_err(|e| CmdError::new(Code::NotFound, e))?;
                    Ok(doc.get("result").cloned().unwrap_or(Value::Null))
                }
                None => {
                    let s = self.calib.session.as_ref().ok_or_else(|| {
                        CmdError::new(
                            Code::NotFound,
                            "No calibration in this session; pass the id of a saved one.",
                        )
                    })?;
                    Ok(s.result_json(&name_of))
                }
            },
            "calib.history" => {
                let list = calibration::history_dir()
                    .map(|d| calibration::history_summaries(&d))
                    .unwrap_or_default();
                Ok(json!({ "history": list, "max": calibration::MAX_HISTORY }))
            }
            "calib.apply" => {
                // Applies one of the compared profiles, after the user confirmed it in the
                // app. Limited to profiles a run compared, so this is not a general setter.
                let profile = a.str("profile").unwrap_or_default();
                let compared: Vec<String> = match a.str("runId") {
                    Some(id) => {
                        let dir = calibration::history_dir().ok_or_else(|| {
                            CmdError::new(Code::Io, "No settings folder is available.")
                        })?;
                        let doc = calibration::read_history(&dir, &id)
                            .map_err(|e| CmdError::new(Code::NotFound, e))?;
                        calibration::history_profiles(&doc)
                    }
                    None => self
                        .calib
                        .session
                        .as_ref()
                        .map(|s| s.plan.profiles.clone())
                        .unwrap_or_default(),
                };
                if !compared.contains(&profile) {
                    return Err(CmdError::invalid(
                        "That ear profile was not part of this calibration.",
                    ));
                }
                self.calib_silence();
                self.set_ear_profile(&profile);
                if let Some(reason) = crate::service::protocol::take_rejected() {
                    return Err(CmdError::invalid(reason));
                }
                Ok(
                    json!({ "earProfile": self.settings.ear_profile, "name": name_of(&self.settings.ear_profile) }),
                )
            }
            other => Err(CmdError::new(
                Code::UnknownCommand,
                format!("unknown command: {}", other),
            )),
        }
    }
}
