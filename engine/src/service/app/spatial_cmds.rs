//! The `spatial.*` and `hrtf.*` commands: speaker layout, speaker test, and the ear
//! profile library. Runs on the command thread (a child module of app.rs so it shares
//! AppService's state). Protocol: docs/spatial-audio.md and docs/hrtf-library.md.

use super::AppService;
use crate::dsp::hrtf::ProfileBundle;
use crate::dsp::hrtf_library::{self, ImportMeta};
use crate::dsp::hrtf_set::{self, BUILT_IN};
use crate::dsp::layouts::{self, ChannelMap, SpatialConfig, SpeakerConfig, CHANNEL_NAMES, PRESETS};
use crate::service::protocol::{emit, log, Args};
use serde_json::{json, Value};

fn speaker_json(s: &SpeakerConfig) -> Value {
    json!({
        "channel": s.channel,
        "azimuth": s.azimuth,
        "elevation": s.elevation,
        "distance": s.distance,
        "gainDb": s.gain_db,
        "mute": s.mute,
        "solo": s.solo,
    })
}

/// Reads one speaker from the app's camelCase JSON; missing fields take defaults.
fn speaker_from(v: &Value) -> Result<SpeakerConfig, String> {
    let channel = v.get("channel").and_then(Value::as_str).ok_or("each speaker needs a channel")?.to_string();
    let num = |k: &str, d: f64| v.get(k).and_then(Value::as_f64).filter(|x| x.is_finite()).unwrap_or(d);
    let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    Ok(SpeakerConfig {
        channel,
        azimuth: num("azimuth", 0.0),
        elevation: num("elevation", 0.0),
        distance: num("distance", layouts::REFERENCE_DISTANCE),
        gain_db: num("gainDb", 0.0),
        mute: flag("mute"),
        solo: flag("solo"),
    })
}

/// The layout `spatial.setLayout` asks for, starting from the saved one: a preset alone
/// gives its standard speakers; `speakers` replaces the list; the three distance flags
/// keep their saved values unless given.
fn merge_config(current: &SpatialConfig, a: &Value) -> Result<SpatialConfig, String> {
    let preset = a.get("preset").and_then(Value::as_str).map(str::to_string);
    let mut c = match (preset, a.get("speakers")) {
        (Some(p), None) => SpatialConfig::for_preset(&p)?,
        (preset, speakers) => {
            let mut c = current.clone();
            if let Some(p) = preset {
                c.preset = p;
            }
            if let Some(list) = speakers {
                let list = list.as_array().ok_or("speakers must be a list")?;
                c.speakers = list.iter().map(speaker_from).collect::<Result<_, _>>()?;
            }
            c
        }
    };
    let flag = |k: &str, d: bool| a.get(k).and_then(Value::as_bool).unwrap_or(d);
    c.air_absorption = flag("airAbsorption", current.air_absorption);
    c.near_field = flag("nearField", current.near_field);
    c.propagation_delay = flag("propagationDelay", current.propagation_delay);
    Ok(c)
}

impl AppService {
    /// Entry point from `handle`, on the command thread.
    pub(super) fn handle_spatial(&mut self, cmd: &str, a: &Args) {
        match cmd {
            "spatial.getLayout" => self.emit_layout(),
            "spatial.setLayout" => match merge_config(&self.settings.spatial, &a.0).and_then(|c| c.validated()) {
                Ok(c) => {
                    self.settings.spatial = c;
                    self.settings.save();
                    self.publish_spatial();
                    self.emit_layout();
                    self.emit_state();
                }
                Err(e) => {
                    emit("spatial.error", json!({ "cmd": cmd, "message": e }));
                    super::protocol::mark_rejected(e);
                }
            },
            "spatial.testSpeaker" => {
                let channel = a.str("channel").unwrap_or_default();
                if let Err(e) = self.test_speaker(&channel) {
                    emit("spatial.error", json!({ "cmd": cmd, "message": e }));
                    super::protocol::mark_rejected(e);
                }
            }
            "hrtf.list" => self.emit_profiles(),
            "hrtf.validate" => {
                let path = a.str("path").unwrap_or_default();
                match hrtf_library::validate_file(&path) {
                    Ok(v) => emit("hrtf.validated", json!({ "path": path, "ok": true, "pack": hrtf_library::pack_json(&v) })),
                    Err(e) => {
                        emit("hrtf.validated", json!({ "path": path, "ok": false, "error": e.clone() }));
                        super::protocol::mark_rejected(e);
                    }
                }
            }
            "hrtf.import" => {
                let path = a.str("path").unwrap_or_default();
                let meta = ImportMeta {
                    name: a.str("name"),
                    dataset: a.str("dataset"),
                    subject: a.str("subject"),
                    licence: a.str("licence"),
                    source_url: a.str("sourceUrl"),
                    attribution: a.str("attribution"),
                };
                match hrtf_library::import(&path, &meta) {
                    Ok(p) => {
                        log(&format!("ear profile imported: {} ({})", p.name, p.id));
                        emit("hrtf.imported", json!({ "ok": true, "profile": p.to_json() }));
                        if a.bool_or("select", false) {
                            self.set_ear_profile(&p.id);
                        }
                        self.emit_profiles();
                        self.emit_state();
                    }
                    Err(e) => {
                        emit("hrtf.imported", json!({ "ok": false, "path": path, "error": e.clone() }));
                        super::protocol::mark_rejected(e);
                    }
                }
            }
            "hrtf.export" => {
                let (id, path) = (a.str("id").unwrap_or_default(), a.str("path").unwrap_or_default());
                match hrtf_library::export(&id, &path, a.bool_or("overwrite", false)) {
                    Ok((p, dest)) => emit("hrtf.exported", json!({ "ok": true, "id": p.id, "path": dest.to_string_lossy(), "profile": p.to_json() })),
                    Err(e) => {
                        emit("hrtf.exported", json!({ "ok": false, "id": id, "path": path, "error": e.clone() }));
                        super::protocol::mark_rejected(e);
                    }
                }
            }
            "hrtf.remove" => {
                let id = a.str("id").unwrap_or_default();
                match hrtf_library::remove(&id) {
                    Ok(()) => {
                        emit("hrtf.removed", json!({ "ok": true, "id": id }));
                        if self.settings.ear_profile == id {
                            self.set_ear_profile(BUILT_IN);
                        }
                        self.emit_profiles();
                        self.emit_state();
                    }
                    Err(e) => {
                        emit("hrtf.removed", json!({ "ok": false, "id": id, "error": e.clone() }));
                        super::protocol::mark_rejected(e);
                    }
                }
            }
            "hrtf.preview" => {
                if a.bool_or("stop", false) {
                    if self.testing {
                        self.toggle_test_sound();
                    }
                } else {
                    if let Some(id) = a.str("id") {
                        self.set_ear_profile(&id);
                    }
                    if !self.testing {
                        self.toggle_test_sound();
                    }
                }
                emit("hrtf.preview", json!({ "playing": self.testing, "id": self.settings.ear_profile }));
            }
            other => log(&format!("unknown command: {}", other)),
        }
    }

    /// Sends the saved layout to the renderer (live) and, when the measured renderer is
    /// running, a tone match rebuilt for where the speakers now stand.
    pub(super) fn publish_spatial(&mut self) {
        let resolved = self.settings.spatial.resolve();
        let spatial = &self.engine.render.spatial;
        spatial.publish_layout(resolved);
        let rate = spatial.session_rate();
        if rate == 0 {
            return;
        }
        if let Some(layout) = self.engine.layout() {
            match ProfileBundle::prepare(&self.settings.ear_profile, rate, &layout, &resolved) {
                Ok(b) if b.taps() == spatial.session_taps() => spatial.publish_profile(b),
                Ok(_) => {}
                Err(e) => log(&format!("tone match not updated for the new layout: {}", e)),
            }
        }
    }

    /// Switches the running measured renderer to the selected ear profile without
    /// stopping audio. False if that is not possible (nothing running, the head model,
    /// or the profile failed to load), so the caller restarts instead.
    pub(super) fn switch_profile_live(&mut self) -> bool {
        if !self.engine.is_running() || !self.settings.measured_model {
            return false;
        }
        let spatial = &self.engine.render.spatial;
        let rate = spatial.session_rate();
        let Some(layout) = self.engine.layout().filter(|_| rate != 0) else { return false };
        match ProfileBundle::prepare(&self.settings.ear_profile, rate, &layout, &spatial.current_layout()) {
            Ok(b) if b.taps() == spatial.session_taps() => {
                spatial.publish_profile(b);
                log(&format!("Sound  : switched to {} while playing", hrtf_set::profile_name(&self.settings.ear_profile)));
                true
            }
            Ok(_) => false,
            Err(e) => {
                log(&format!("ear profile could not be switched live ({}); restarting", e));
                false
            }
        }
    }

    /// Plays the test noise from one speaker of the layout; the same speaker again stops.
    fn test_speaker(&mut self, channel: &str) -> Result<(), String> {
        let bit = layouts::channel_bit(channel).ok_or_else(|| format!("unknown speaker channel \"{}\"", channel))?;
        let mask = 1u32 << bit;
        if self.testing && self.speaker_test == Some(mask) {
            self.toggle_test_sound(); // stops
            self.speaker_test = None;
            return Ok(());
        }
        let resolved = self.settings.spatial.resolve();
        let probe = crate::dsp::SpeakerLayout::from_mask(1, mask);
        let place = ChannelMap::new(&probe).place(0, &resolved);
        if place.gain <= 0.0 {
            return Err(format!("{} is muted, not soloed or not in this layout", channel));
        }
        self.speaker_test_next = Some(mask);
        if self.testing {
            self.start_session();
            self.emit_state();
        } else {
            self.toggle_test_sound();
        }
        Ok(())
    }

    fn emit_layout(&self) {
        let c = &self.settings.spatial;
        let resolved = c.resolve();
        let session = if self.engine.is_running() { self.engine.layout() } else { self.idle_layout() };
        let mapping: Vec<Value> = session
            .map(|l| {
                let map = ChannelMap::new(&l);
                (0..l.count())
                    .map(|ch| {
                        let p = map.place(ch, &resolved);
                        json!({
                            "name": l.names[ch],
                            "isLfe": l.is_lfe[ch],
                            "azimuth": p.azimuth,
                            "elevation": p.elevation,
                            "distance": p.distance,
                            "gain": p.gain,
                            "silent": p.gain <= 0.0,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        emit(
            "spatial.layout",
            json!({
                "preset": c.preset,
                "speakers": c.speakers.iter().map(speaker_json).collect::<Vec<_>>(),
                "airAbsorption": c.air_absorption,
                "nearField": c.near_field,
                "propagationDelay": c.propagation_delay,
                "presets": PRESETS,
                "channels": CHANNEL_NAMES,
                "referenceDistance": layouts::REFERENCE_DISTANCE,
                "distanceRange": [layouts::MIN_DISTANCE, layouts::MAX_DISTANCE],
                "gainRange": [layouts::MIN_GAIN_DB, layouts::MAX_GAIN_DB],
                "mapping": mapping,
                "speakerTest": self.speaker_test.filter(|_| self.testing).map(|m| CHANNEL_NAMES[m.trailing_zeros() as usize]),
            }),
        );
    }

    fn emit_profiles(&self) {
        let (applied, rejected) = self.engine.render.spatial.profile_counts();
        emit(
            "hrtf.list",
            json!({
                "profiles": hrtf_set::profiles().iter().map(|p| p.to_json()).collect::<Vec<_>>(),
                "selected": self.settings.ear_profile,
                "userFolder": hrtf_set::user_profile_dir().map(|d| d.to_string_lossy().to_string()),
                "liveSwitches": { "applied": applied, "rejected": rejected },
            }),
        );
    }

    /// The `spatial` part of the state event.
    pub(super) fn spatial_state(&self) -> Value {
        let c = &self.settings.spatial;
        json!({
            "preset": c.preset,
            "airAbsorption": c.air_absorption,
            "nearField": c.near_field,
            "propagationDelay": c.propagation_delay,
            "speakerTest": self.speaker_test.filter(|_| self.testing).map(|m| CHANNEL_NAMES[m.trailing_zeros() as usize]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_layout_arguments_merge_with_the_saved_layout() {
        let saved = SpatialConfig { near_field: true, ..SpatialConfig::for_preset("5.1").unwrap() };
        // A preset alone: standard speakers, saved flags kept.
        let c = merge_config(&saved, &json!({ "preset": "7.1.4" })).unwrap().validated().unwrap();
        assert_eq!((c.preset.as_str(), c.speakers.len(), c.near_field), ("7.1.4", 12, true));
        // Flags only: the saved speakers stay.
        let c = merge_config(&saved, &json!({ "airAbsorption": false })).unwrap().validated().unwrap();
        assert_eq!((c.preset.as_str(), c.speakers.len(), c.air_absorption), ("5.1", 6, false));
        // A custom list, camelCase fields, defaults for the rest.
        let c = merge_config(&saved, &json!({ "preset": "Custom", "speakers": [
            { "channel": "FL", "azimuth": -60, "gainDb": -3, "solo": true },
            { "channel": "FR", "azimuth": 60, "elevation": 20, "distance": 3.5 }
        ] }))
        .unwrap()
        .validated()
        .unwrap();
        assert_eq!(c.speakers.len(), 2);
        assert_eq!((c.speakers[0].gain_db, c.speakers[0].solo, c.speakers[0].distance), (-3.0, true, layouts::REFERENCE_DISTANCE));
        assert_eq!((c.speakers[1].elevation, c.speakers[1].distance), (20.0, 3.5));
        // Bad input is reported, not guessed at.
        assert!(merge_config(&saved, &json!({ "preset": "9.2" })).is_err());
        assert!(merge_config(&saved, &json!({ "speakers": [{ "azimuth": 10 }] })).is_err());
        assert!(merge_config(&saved, &json!({ "speakers": "FL" })).is_err());
        assert!(merge_config(&saved, &json!({ "preset": "Custom", "speakers": [] })).unwrap().validated().is_err());
        // Speakers echo back in the same camelCase form.
        let v = speaker_json(&c.speakers[1]);
        assert_eq!(speaker_from(&v).unwrap(), c.speakers[1]);
    }
}
