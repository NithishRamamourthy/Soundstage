//! `fx.audition`: what "Find your EQ" plays while the user compares EQs, on the command
//! thread. The gains play as an overlay (like "Use Soundstage defaults"), so the stored
//! EQ is untouched until the app saves the result with `fx.set`. The sound is either the
//! demo music, through the test-sound path, or whatever live audio is playing.
//! Protocol: docs/dsp-and-room.md.

use super::AppService;
use crate::dsp::fx::eq::{EqConfig, GRAPHIC_FREQS};
use crate::engine::{DemoSignal, EngineOptions};
use crate::service::protocol::{mark_rejected, Args};
use serde_json::Value;
use std::time::Instant;

pub(super) struct Audition {
    pub(super) eq: EqConfig,
    /// The demo music was started for it (it plays while `testing` is also set).
    pub(super) music: bool,
}

/// The ten gains of a `fx.audition` command.
fn gains(a: &Args) -> Option<Vec<f64>> {
    let list = a.0.get("gains")?.as_array()?;
    let gains: Vec<f64> = list.iter().filter_map(Value::as_f64).collect();
    (gains.len() == GRAPHIC_FREQS.len() && list.len() == gains.len()).then_some(gains)
}

impl AppService {
    /// Called by `start_session`: the test sound becomes the demo music while the finder
    /// asked for it. Anything else that starts a session takes the sound over.
    pub(super) fn finder_options(&mut self, mut o: EngineOptions) -> EngineOptions {
        let ours =
            self.testing && o.demo_signal == DemoSignal::Noise && self.speaker_test.is_none();
        let Some(f) = self.audition.as_mut().filter(|f| f.music) else {
            return o;
        };
        if !ours {
            f.music = false;
            return o;
        }
        o.demo_mask = 0x3; // front left and right
        o.demo_signal = DemoSignal::Music;
        o.use_tracker = false;
        o
    }

    pub(super) fn finder_music_playing(&self) -> bool {
        self.testing && self.audition.as_ref().is_some_and(|f| f.music)
    }

    /// Called when the test sound is toggled by hand: it is no longer the demo music.
    pub(super) fn finder_interrupted(&mut self) {
        if let Some(f) = self.audition.as_mut() {
            f.music = false;
        }
    }

    pub(super) fn audition_command(&mut self, a: &Args) {
        if !a.bool_or("on", false) {
            self.finder_stop_music();
            self.audition = None;
            self.apply_sound();
            self.emit_state();
            return;
        }
        let music = a.bool_or("music", false);
        let refused = if self.defaults_on() {
            Some("Turn off \"Use Soundstage defaults\" first: your own EQ does not play while it is on.")
        } else if self.direct_compare {
            Some("Turn off direct compare first: it skips the EQ.")
        } else if music && self.output.is_none() {
            Some("Choose your headphones first.")
        } else {
            None
        };
        if let Some(why) = refused {
            mark_rejected(why.to_string());
            return;
        }
        let Some(gains) = gains(a) else {
            mark_rejected("\"gains\" must be a list of ten numbers.".to_string());
            return;
        };
        let playing = self.finder_music_playing();
        if playing && !music {
            self.finder_stop_music();
        }
        self.audition = Some(Audition {
            eq: EqConfig::audition(&gains),
            music,
        });
        self.apply_sound();
        if music && !playing {
            self.finder_start_music();
        }
        self.emit_state();
    }

    /// The demo music takes the place of live audio. `spatial_on` stays set, so live audio
    /// comes back afterwards (also after a restart of the app).
    fn finder_start_music(&mut self) {
        self.calibration_interrupted();
        let was_live = self.is_on || self.recovery.is_recovering();
        self.recovery.cancel(Instant::now());
        if was_live {
            self.is_on = false;
            self.restore_output();
        }
        self.speaker_test_next = None;
        self.testing = true;
        self.start_session();
    }

    fn finder_stop_music(&mut self) {
        if !self.finder_music_playing() {
            return;
        }
        self.finder_interrupted();
        self.testing = false;
        self.engine.stop();
        if self.settings.spatial_on {
            self.set_spatial(true);
        } else {
            self.update_idle_status();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gains_must_be_ten_numbers() {
        let args = |v: Value| Args(json!({ "gains": v }));
        assert_eq!(
            gains(&args(json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9.5]))).unwrap()[9],
            9.5
        );
        assert!(gains(&args(json!([0, 1, 2]))).is_none());
        assert!(gains(&args(json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, "x"]))).is_none());
        assert!(gains(&args(json!("loud"))).is_none());
        assert!(gains(&Args(json!({}))).is_none());
    }
}
