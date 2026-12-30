//! The Windows output notice on the command thread (a child module of app.rs, so it shares
//! AppService's state): while spatial audio is on and Soundstage pointed Windows at the
//! capture device, it watches for another program (or the user) moving the Windows output
//! away, and offers to switch back or keep the new output. It never switches by itself.
//! The decisions are service/output_route.rs (`Watch`, `remember_for`, `remember_kept`);
//! the protocol is docs/protocol.md#windows-output-notice.

use super::AppService;
use crate::devices::{DeviceEvent, Flow};
use crate::service::output_route::{self, Seen, Why};
use crate::service::protocol::{emit, log, Args, CmdError, Code};
use crate::wasapi;
use serde_json::{json, Value};

/// Every `output.` command this engine knows.
pub(super) const OUTPUT_COMMANDS: &[&str] = &["output.switchBack", "output.keep"];

impl AppService {
    /// Milliseconds on the engine's own clock, for the watch's settling time.
    fn output_clock_ms(&self) -> u64 {
        self.born.elapsed().as_millis() as u64
    }

    /// The capture device Soundstage routed Windows to, while a notice may apply: spatial
    /// audio is on (not the test sound) and "Switch the Windows output for me" is on.
    fn output_routed_now(&self) -> Option<String> {
        (self.is_on && !self.testing && self.settings.auto_switch_output)
            .then(|| self.routed_output.clone())
            .flatten()
    }

    /// A Windows device notification: a new default playback device is looked at soon.
    pub(super) fn output_device_event(&mut self, e: &DeviceEvent) {
        if let DeviceEvent::DefaultChanged {
            flow: Flow::Render, ..
        } = e
        {
            self.output_check = true;
        }
    }

    /// Twice a second. Asks Windows what it plays to only when there is something to check:
    /// after a default-device notification, while a change settles or a notice shows, or
    /// always when notifications are unavailable.
    pub(super) fn output_watch_tick(&mut self) {
        let routed = self.output_routed_now();
        if routed.is_none() {
            self.output_check = false;
            if self
                .output_watch
                .observe(self.output_clock_ms(), None, None)
                == Seen::Hide
            {
                self.emit_output_changed("cleared", None, "stopped");
                self.emit_state();
            }
            return;
        }
        let busy = self.output_watch.shown().is_some() || self.output_watch.settling();
        if !(self.output_check || busy || self.watcher.is_none()) {
            return;
        }
        self.output_check = false;
        let current = wasapi::default_render_id();
        let now = self.output_clock_ms();
        if self
            .output_watch
            .moved_by_connecting(now, current.as_deref())
        {
            log("output : Windows moved to the headphones that were just connected; pointing it back at the capture device");
            // A slow device listing may have let the notice about them show already.
            if self.output_watch.switched_back() {
                self.emit_output_changed("cleared", None, "switchedBack");
            }
            self.route_output(Why::Start);
            self.output_check = true; // if Windows refused, the notice says so
            self.emit_state();
            return;
        }
        let seen = self
            .output_watch
            .observe(now, current.as_deref(), routed.as_deref());
        match seen {
            Seen::Nothing => {}
            Seen::Show(id) => {
                let kind = self.output_kind(&id);
                log(&format!(
                    "output : Windows now plays to {} ({}), not to the capture device",
                    self.device_label(&id),
                    kind
                ));
                self.emit_output_changed(kind, Some(&id), "");
                self.emit_state();
            }
            Seen::Hide => {
                log("output : Windows plays to the capture device again");
                self.emit_output_changed("cleared", None, "back");
                self.emit_state();
            }
        }
    }

    /// Spatial audio was turned on or off by the user: the kept output is forgotten and a
    /// showing notice goes.
    pub(super) fn output_watch_reset(&mut self) {
        if self.output_watch.reset() {
            self.emit_output_changed("cleared", None, "stopped");
        }
    }

    /// True when the user kept an output in this session, or Windows plays to the one a
    /// showing notice asks about, so a restart (a setting changed, a device came back) must
    /// not move it back to the capture device: that is the user's decision.
    pub(super) fn output_left_to_user(&self, current: Option<&str>) -> bool {
        current.is_some()
            && (self.output_watch.kept().is_some() || self.output_watch.shown() == current)
    }

    pub(super) fn output_command(&mut self, a: &Args) -> Result<Value, CmdError> {
        match a.cmd().as_str() {
            "output.switchBack" => self.output_switch_back(),
            "output.keep" => self.output_keep(),
            other => Err(CmdError::new(
                Code::UnknownCommand,
                format!("unknown command: {}", other),
            )),
        }
    }

    fn output_switch_back(&mut self) -> Result<Value, CmdError> {
        if !self.is_on || self.testing {
            return Err(CmdError::invalid(
                "Spatial audio is off, so there is nothing to switch back.",
            ));
        }
        if !self.settings.auto_switch_output {
            return Err(CmdError::invalid("\u{201c}Switch the Windows output for me\u{201d} is off; choose the output in Windows sound settings."));
        }
        let Some(source) = self.source.as_ref().map(|s| (s.id.clone(), s.name.clone())) else {
            return Err(CmdError::invalid("Choose a device to capture first."));
        };
        self.route_output(Why::SwitchBack);
        let now = wasapi::default_render_id();
        if now.as_deref() != Some(source.0.as_str()) {
            return Err(CmdError::new(Code::Internal, format!("Windows did not switch the output. Choose \u{201c}{}\u{201d} in Windows sound settings.", source.1)));
        }
        if self.output_watch.switched_back() {
            self.emit_output_changed("cleared", None, "switchedBack");
        }
        log(&format!("output : switched Windows back to {}", source.1));
        self.emit_state();
        Ok(json!({ "switched": true, "current": { "id": source.0, "name": source.1 } }))
    }

    fn output_keep(&mut self) -> Result<Value, CmdError> {
        let Some(chosen) = self.output_watch.keep() else {
            return Err(CmdError::invalid(
                "There is no change of the Windows output to keep.",
            ));
        };
        let source = self
            .source
            .as_ref()
            .map(|s| s.id.clone())
            .or_else(|| self.settings.source_id.clone());
        if let Some(previous) =
            output_route::remember_kept(&chosen, self.routed_output.as_deref(), source.as_deref())
        {
            self.settings.previous_output_id = Some(previous);
            self.settings.save();
        }
        log(&format!(
            "output : keeping {} for this session",
            self.device_label(&chosen)
        ));
        self.emit_output_changed("cleared", Some(&chosen), "kept");
        self.emit_state();
        Ok(json!({ "kept": { "id": chosen, "name": self.device_label(&chosen) } }))
    }

    /// "headphones" when Windows plays straight to the headphones Soundstage plays to
    /// (spatial audio bypassed), else "other".
    fn output_kind(&self, id: &str) -> &'static str {
        let headphones = self
            .output
            .as_ref()
            .map(|o| o.id.as_str())
            .or(self.settings.output_id.as_deref());
        if headphones == Some(id) {
            "headphones"
        } else {
            "other"
        }
    }

    fn device_label(&self, id: &str) -> String {
        self.devices
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.name.clone())
            .or_else(|| wasapi::device_name(id))
            .unwrap_or_else(|| "another device".into())
    }

    fn device_json(&self, id: Option<&str>) -> Value {
        match id {
            Some(id) => json!({ "id": id, "name": self.device_label(id) }),
            None => Value::Null,
        }
    }

    /// The state's `outputNotice`: null, or what the notice says.
    pub(super) fn output_notice_json(&self) -> Value {
        match self.output_watch.shown() {
            Some(id) => json!({
                "kind": self.output_kind(id),
                "current": self.device_json(Some(id)),
                "routed": self.device_json(self.routed_output.as_deref()),
            }),
            None => Value::Null,
        }
    }

    /// The `output.changed` event. `kind` is "other", "headphones" or "cleared"; `reason`
    /// says why a notice was cleared ("back", "switchedBack", "kept", "stopped").
    fn emit_output_changed(&self, kind: &str, current: Option<&str>, reason: &str) {
        emit(
            "output.changed",
            json!({
                "kind": kind,
                "current": self.device_json(current),
                "routed": self.device_json(self.routed_output.as_deref()),
                "reason": if reason.is_empty() { Value::Null } else { json!(reason) },
            }),
        );
    }
}
