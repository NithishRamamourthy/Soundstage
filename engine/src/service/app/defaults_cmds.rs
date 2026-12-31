//! The `defaults.*` commands: the "Use Soundstage defaults" switch (service/use_defaults.rs),
//! on the command thread (a child module of app.rs, so it owns the settings). Also the one
//! place that turns the sound settings in effect into renderer, room and processing
//! settings, so every path (commands, profiles, startup) plays the same thing.
//! Protocol: docs/protocol.md#use-soundstage-defaults.

use super::AppService;
use crate::service::protocol::{emit, log, Args, CmdError, Code};
use crate::service::use_defaults::{self, Sound};
use serde_json::Value;

/// Every `defaults.` command this engine knows.
pub(super) const DEFAULTS_COMMANDS: &[&str] = &["defaults.get", "defaults.set"];

impl AppService {
    /// The sound settings in effect: the defaults while the switch is on, else the user's.
    pub(super) fn sound(&self) -> Sound {
        use_defaults::effective(&self.settings)
    }

    /// Whether "Use Soundstage defaults" is on.
    pub(super) fn defaults_on(&self) -> bool {
        self.settings.use_defaults.enabled
    }

    /// Puts the processing chain, room and match direct in effect: the defaults while the
    /// switch is on (played as an overlay, so the stored settings keep taking edits),
    /// else the user's, with the EQ "Find your EQ" is playing if it is open. The ear model and the headphone correction are applied by their
    /// own paths (`apply_ear_model`, `correction_refresh`).
    pub(super) fn apply_sound(&self) {
        let overlay = if self.defaults_on() {
            let d = use_defaults::defaults();
            Some((d.processing, d.room))
        } else {
            // "Find your EQ" plays its choices over the user's other settings.
            self.audition.as_ref().map(|f| {
                let mut p = self.settings.processing.clone();
                p.enabled = true;
                p.eq = f.eq.clone();
                (p, self.settings.room.clone())
            })
        };
        self.fx.set_overlay(overlay);
        self.engine
            .render
            .set_match_direct(self.sound().match_direct);
        self.apply_builtin_room();
    }

    /// After the ear model in effect may have changed: switches the running renderer to
    /// the new profile, or restarts it when that is not possible (or the model changed).
    pub(super) fn apply_ear_model(&mut self, before: &Sound, after: &Sound) {
        // A change of model always restarts; a change of profile alone switches live if it can.
        let model_changed = before.measured_model != after.measured_model;
        if model_changed || (before.ear_profile != after.ear_profile && !self.switch_profile_live())
        {
            self.restart_if_running();
        }
    }

    fn set_use_defaults(&mut self, on: bool) {
        if self.settings.use_defaults.enabled != on {
            let before = self.sound();
            self.settings.use_defaults.enabled = on;
            self.settings.save();
            let after = self.sound();
            self.apply_sound();
            self.apply_ear_model(&before, &after);
            log(&format!(
                "Sound  : {}",
                if on {
                    "playing Soundstage defaults; your settings are kept"
                } else {
                    "playing your own settings again"
                }
            ));
            emit(
                "fx",
                crate::dsp::fx::control::state_json(
                    &self.fx,
                    &self.settings.processing,
                    &self.settings.room,
                    None,
                    None,
                ),
            );
            self.correction_refresh(true);
            if !self.engine.is_running() {
                self.update_idle_status();
            }
        }
        self.emit_state();
    }

    pub(super) fn defaults_command(&mut self, a: &Args) -> Result<Value, CmdError> {
        match a.cmd().as_str() {
            "defaults.get" => Ok(use_defaults::state_json(&self.settings)),
            "defaults.set" => {
                let on =
                    a.0.get("enabled")
                        .and_then(Value::as_bool)
                        .ok_or_else(|| CmdError::invalid("\"enabled\" must be true or false."))?;
                self.set_use_defaults(on);
                Ok(use_defaults::state_json(&self.settings))
            }
            other => Err(CmdError::new(
                Code::UnknownCommand,
                format!("unknown command: {}", other),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DEFAULTS_COMMANDS;

    #[test]
    fn commands_are_in_the_protocol_table() {
        for c in DEFAULTS_COMMANDS {
            assert!(crate::service::protocol::is_known(c), "{}", c);
        }
    }
}
