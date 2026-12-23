//! The `mixer.*` commands and the mixer's timer, on the command thread (a child module of
//! app.rs so it shares AppService's state). The mixer itself lives in mixer/; protocol in
//! docs/app-mixer.md.

use super::AppService;
use crate::engine::EngineHost;
use crate::mixer::Context;
use crate::service::protocol::{self, Args, Code};
use crate::wasapi::DeviceInfo;

/// What the mixer needs to know, borrowed field by field so the mixer and its settings
/// can be borrowed mutably at the same time.
pub(super) fn context<'a>(
    source: &'a Option<DeviceInfo>,
    output: &'a Option<DeviceInfo>,
    devices: &'a [DeviceInfo],
    engine: &'a EngineHost,
    is_on: bool,
    testing: bool,
) -> Context<'a> {
    Context {
        capture: source.as_ref().map(|d| (d.id.as_str(), d.name.as_str())),
        headphones: output.as_ref().map(|d| (d.id.as_str(), d.name.as_str())),
        outputs: devices,
        live: is_on && !testing && engine.is_running(),
        session: engine.session(),
        main: &engine.render,
    }
}

impl AppService {
    /// Runs one `mixer.*` command; the reply is read by `finish_request`.
    pub(super) fn handle_mixer(&mut self, a: &Args) {
        let ctx = context(
            &self.source,
            &self.output,
            &self.devices,
            &self.engine,
            self.is_on,
            self.testing,
        );
        let result = self.mixer.handle(a, &mut self.settings.mixer, &ctx);
        match result {
            Ok(out) => {
                if out.save {
                    self.settings.save();
                }
                if out.restart {
                    protocol::log("mixer: restarting audio once to add apps captured on their own");
                    self.restart_if_running();
                }
                self.mixer_reply = Some(Ok(out.result));
            }
            Err(e) => {
                protocol::log(&format!("{}: {}", a.cmd(), e.message));
                if e.code == Code::InvalidArgument {
                    // The usual way a refused command is reported (invalid_argument).
                    protocol::mark_rejected(e.message.clone());
                }
                self.mixer_reply = Some(Err(e));
            }
        }
    }

    /// Five times a second: session scans, solo upkeep, separate captures, `mixer` events.
    pub(super) fn mixer_tick(&mut self) {
        let ctx = context(
            &self.source,
            &self.output,
            &self.devices,
            &self.engine,
            self.is_on,
            self.testing,
        );
        let out = self.mixer.tick(&mut self.settings.mixer, &ctx);
        if out.save {
            self.settings.save();
        }
        if out.restart {
            protocol::log("mixer: restarting audio once to add apps captured on their own");
            self.restart_if_running();
        }
        // Automatic profile switching reads the sessions this tick may have scanned.
        self.auto_profiles_tick();
    }
}
