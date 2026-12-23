//! The `fx.` and `room.` commands (JSON lines, see docs/dsp-and-room.md). Runs on the
//! command thread. Settings use PascalCase keys in settings.json; the protocol uses the
//! same structures with camelCase keys, converted here.

use super::chain::meters_json;
use super::eq::{self, EqPreset};
use super::{check_user_path, FxHandle, ProcessingConfig};
use crate::dsp::room::{self, RoomConfig, RoomMode};
use crate::service::protocol::{emit, log, Args};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// What the caller has to do after a command.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// Settings changed: save them.
    pub save: bool,
    /// The room changed: re-apply the built-in room amount (`room::builtin_room_amount`).
    pub room_changed: bool,
    /// Why the command was refused, if it was.
    pub error: Option<String>,
}

fn recase(k: &str, to_pascal: bool) -> String {
    let mut c = k.chars();
    match c.next() {
        Some(f) if to_pascal => f.to_uppercase().chain(c).collect(),
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Changes the first letter of every object key, recursively.
pub fn convert_keys(v: Value, to_pascal: bool) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.into_iter()
                .map(|(k, v)| (recase(&k, to_pascal), convert_keys(v, to_pascal)))
                .collect(),
        ),
        Value::Array(a) => {
            Value::Array(a.into_iter().map(|v| convert_keys(v, to_pascal)).collect())
        }
        other => other,
    }
}

/// Merges `patch` into `base`: objects merge key by key, anything else replaces.
pub fn merge(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(&k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, p) => *b = p,
    }
}

fn camel<T: serde::Serialize>(v: &T) -> Value {
    convert_keys(serde_json::to_value(v).unwrap_or(Value::Null), false)
}

fn config_patch(a: &Args) -> Result<Map<String, Value>, String> {
    match a.0.get("config") {
        Some(Value::Object(m)) => match convert_keys(Value::Object(m.clone()), true) {
            Value::Object(m) => Ok(m),
            _ => Err("config must be an object".into()),
        },
        _ => Err("config must be an object".into()),
    }
}

fn find_preset(processing: &ProcessingConfig, name: &str) -> Option<EqPreset> {
    eq::find_builtin(name).or_else(|| {
        processing
            .user_presets
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
            .cloned()
    })
}

/// Applies a partial processing config. Sending `eq.preset` without band data loads that
/// preset; `userPresets` cannot be set this way.
pub fn apply_fx_patch(
    processing: &mut ProcessingConfig,
    mut patch: Map<String, Value>,
) -> Result<(), String> {
    patch.remove("UserPresets");
    let load_preset = patch.get("Eq").and_then(Value::as_object).and_then(|e| {
        let name = e.get("Preset").and_then(Value::as_str)?;
        let has_data = ["Bands", "GraphicGains", "Mode", "PreampDb"]
            .iter()
            .any(|k| e.contains_key(*k));
        if has_data {
            None
        } else {
            Some(name.to_string())
        }
    });
    let mut base = serde_json::to_value(&*processing).map_err(|e| e.to_string())?;
    merge(&mut base, Value::Object(patch));
    let mut next: ProcessingConfig =
        serde_json::from_value(base).map_err(|e| format!("invalid processing settings ({})", e))?;
    if let Some(name) = load_preset {
        let p = find_preset(&next, &name).ok_or_else(|| format!("unknown EQ preset: {}", name))?;
        next.eq.apply_preset(&p);
    }
    next.user_presets = std::mem::take(&mut processing.user_presets);
    next.sanitize();
    *processing = next;
    Ok(())
}

/// Applies a partial room config. A changed `preset` first loads that preset's values;
/// other fields in the same patch then override them. `irPath` is only set by
/// `room.importIr` / `room.clearIr`.
pub fn apply_room_patch(
    room: &mut RoomConfig,
    mut patch: Map<String, Value>,
) -> Result<(), String> {
    patch.remove("IrPath");
    let mut next = room.clone();
    if let Some(name) = patch.remove("Preset") {
        let name = name.as_str().ok_or("preset must be a string")?;
        if !name.eq_ignore_ascii_case(&room.preset) {
            next.apply_preset(name)?;
        }
    }
    let mut base = serde_json::to_value(&next).map_err(|e| e.to_string())?;
    merge(&mut base, Value::Object(patch));
    let mut next: RoomConfig =
        serde_json::from_value(base).map_err(|e| format!("invalid room settings ({})", e))?;
    next.ir_path = room.ir_path.clone();
    next.sanitize();
    *room = next;
    Ok(())
}

/// Adds a user preset, replacing one with the same name (any case).
fn store_user_preset(processing: &mut ProcessingConfig, preset: EqPreset) -> Result<(), String> {
    if let Some(i) = processing
        .user_presets
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(&preset.name))
    {
        processing.user_presets[i] = preset;
    } else if processing.user_presets.len() >= eq::MAX_USER_PRESETS {
        return Err(format!(
            "at most {} presets can be saved",
            eq::MAX_USER_PRESETS
        ));
    } else {
        processing.user_presets.push(preset);
    }
    Ok(())
}

pub fn save_user_preset(processing: &mut ProcessingConfig, name: &str) -> Result<(), String> {
    let name = eq::clean_name(name)?;
    if eq::find_builtin(&name).is_some() {
        return Err(format!("\"{}\" is a built-in preset name", name));
    }
    let preset = processing.eq.to_preset(&name);
    preset.validate()?;
    store_user_preset(processing, preset)?;
    processing.eq.preset = name;
    Ok(())
}

pub fn delete_user_preset(processing: &mut ProcessingConfig, name: &str) -> Result<(), String> {
    let before = processing.user_presets.len();
    processing
        .user_presets
        .retain(|p| !p.name.eq_ignore_ascii_case(name.trim()));
    if processing.user_presets.len() == before {
        return Err(format!("no saved preset called \"{}\"", name.trim()));
    }
    if processing.eq.preset.eq_ignore_ascii_case(name.trim()) {
        processing.eq.preset = "Custom".into();
    }
    Ok(())
}

/// Reads an EQ file, adds it to the user presets (renamed if it clashes with a built-in
/// name) and makes it the current EQ.
pub fn import_preset(processing: &mut ProcessingConfig, path: &str) -> Result<String, String> {
    let p = check_user_path(path, "json", true, eq::MAX_FILE_BYTES)?;
    let text =
        std::fs::read_to_string(&p).map_err(|e| format!("could not read the file ({})", e))?;
    let mut preset = eq::from_file_json(&text)?;
    if eq::find_builtin(&preset.name).is_some() {
        let base: String = preset.name.chars().take(eq::MAX_NAME_LEN - 11).collect();
        preset.name = format!("{} (imported)", base);
    }
    store_user_preset(processing, preset.clone())?;
    processing.eq.apply_preset(&preset);
    Ok(preset.name)
}

pub fn export_preset(processing: &ProcessingConfig, path: &str) -> Result<(), String> {
    let p = check_user_path(path, "json", false, 0)?;
    let name = eq::clean_name(&processing.eq.preset).unwrap_or_else(|_| "Soundstage EQ".into());
    let preset = processing.eq.to_preset(&name);
    preset.validate()?;
    std::fs::write(&p, eq::to_file_json(&preset))
        .map_err(|e| format!("could not write the file ({})", e))
}

/// The `fx` event: processing and room settings, presets, the designed EQ curve, meters
/// and impulse response state.
pub fn state_json(
    fx: &FxHandle,
    processing: &ProcessingConfig,
    room_cfg: &RoomConfig,
    error: Option<&str>,
    notice: Option<&str>,
) -> Value {
    let fs = 48000.0;
    let design = processing.eq.design(fs);
    let preamp_db = 20.0 * design.preamp.log10();
    let freqs: Vec<f64> = (0..96)
        .map(|i| 20.0 * 1000f64.powf(i as f64 / 95.0))
        .collect();
    let curve: Vec<f64> = freqs
        .iter()
        .map(|f| ((design.bands_db(*f, fs) + preamp_db) * 100.0).round() / 100.0)
        .collect();
    let mut config = processing.clone();
    config.user_presets.clear();
    let mut config = camel(&config);
    if let Value::Object(m) = &mut config {
        m.remove("userPresets");
    }
    let ir_loaded = fx.ir_loaded();
    let mode = match room_cfg.mode(ir_loaded) {
        RoomMode::Off => "off",
        RoomMode::Modelled => "modelled",
        RoomMode::Ir => "ir",
    };
    let meters = fx.meters();
    json!({
        "config": config,
        "builtinPresets": eq::builtin_presets().iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        "userPresets": processing.user_presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        "graphicFreqs": eq::GRAPHIC_FREQS,
        "eqCurve": { "freqs": freqs, "db": curve, "autoPreampDb": (design.auto_db * 100.0).round() / 100.0, "note": "designed response at 48 kHz" },
        "running": meters.is_some(),
        "meters": meters.map(|(rate, m)| meters_json(rate, &m)),
        "spectrumOn": fx.spectrum_on(),
        "spectrumFreqs": super::spectrum::band_layout(fs).1.iter().map(|f| f.round()).collect::<Vec<_>>(),
        "room": {
            "config": camel(room_cfg),
            "presets": room::PRESETS,
            "mode": mode,
            "compare": fx.compare(),
            "builtinRoomActive": room_cfg.builtin_room_active(ir_loaded),
            "ir": fx.ir_info().map(|i| i.to_json()),
            "irError": fx.ir_error(),
        },
        // "Use Soundstage defaults" is on: these are the user's settings, kept, while the
        // defaults play.
        "defaults": fx.overlaid(),
        "error": error,
        "notice": notice,
    })
}

/// Handles one `fx.` or `room.` command and emits the resulting state.
pub fn handle(
    fx: &FxHandle,
    processing: &mut ProcessingConfig,
    room_cfg: &mut RoomConfig,
    a: &Args,
) -> Outcome {
    let cmd = a.cmd();
    // settings.json may have been edited by hand: bring it into range first
    processing.sanitize();
    room_cfg.sanitize();
    let mut out = Outcome::default();
    let mut notice: Option<String> = None;
    let result: Result<(), String> = match cmd.as_str() {
        "fx.get" | "room.get" => Ok(()),
        "fx.set" => config_patch(a)
            .and_then(|p| apply_fx_patch(processing, p))
            .map(|_| {
                out.save = true;
            }),
        "fx.reset" => {
            processing.reset_keeping_presets();
            out.save = true;
            Ok(())
        }
        "fx.presets" => {
            emit(
                "fxPresets",
                json!({
                    "builtin": eq::builtin_presets().iter().map(camel).collect::<Vec<_>>(),
                    "user": processing.user_presets.iter().map(camel).collect::<Vec<_>>(),
                }),
            );
            return out;
        }
        "fx.savePreset" => save_user_preset(processing, &a.str("name").unwrap_or_default())
            .map(|_| out.save = true),
        "fx.deletePreset" => delete_user_preset(processing, &a.str("name").unwrap_or_default())
            .map(|_| out.save = true),
        "fx.import" => import_preset(processing, &a.str("path").unwrap_or_default()).map(|name| {
            notice = Some(format!("Imported \"{}\".", name));
            out.save = true;
        }),
        "fx.export" => export_preset(processing, &a.str("path").unwrap_or_default())
            .map(|_| notice = Some("Exported the Soundstage EQ.".into())),
        "fx.spectrum" => {
            fx.set_spectrum(a.bool_or("on", false), Arc::new(|v| emit("spectrum", v)));
            Ok(())
        }
        "room.set" => config_patch(a)
            .and_then(|p| apply_room_patch(room_cfg, p))
            .map(|_| {
                out.save = true;
                out.room_changed = true;
            }),
        "room.compare" => {
            fx.set_compare(a.bool_or("on", false));
            Ok(())
        }
        "room.importIr" => {
            let path = a.str("path").unwrap_or_default();
            fx.load_ir(&path).map(|info| {
                room_cfg.ir_path = Some(path);
                room_cfg.ir_enabled = true;
                notice = Some(format!("Loaded impulse response \"{}\".", info.name));
                out.save = true;
                out.room_changed = true;
            })
        }
        "room.clearIr" => {
            fx.clear_ir();
            room_cfg.ir_path = None;
            room_cfg.ir_enabled = false;
            out.save = true;
            out.room_changed = true;
            Ok(())
        }
        other => Err(format!("unknown command: {}", other)),
    };
    if out.save {
        fx.update(processing, room_cfg);
    }
    if let Err(e) = &result {
        log(&format!("{}: {}", cmd, e));
    }
    emit(
        "fx",
        state_json(
            fx,
            processing,
            room_cfg,
            result.as_ref().err().map(|s| s.as_str()),
            notice.as_deref(),
        ),
    );
    out.error = result.err();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        match convert_keys(v, true) {
            Value::Object(m) => m,
            _ => panic!(),
        }
    }

    #[test]
    fn key_case_conversion_round_trips() {
        let c = ProcessingConfig::default();
        let camel_v = camel(&c);
        assert!(camel_v.get("widthPercent").is_some());
        assert!(camel_v["eq"].get("graphicGains").is_some());
        let back: ProcessingConfig = serde_json::from_value(convert_keys(camel_v, true)).unwrap();
        assert_eq!(back, c);
        let r = RoomConfig::default();
        let back: RoomConfig = serde_json::from_value(convert_keys(camel(&r), true)).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn fx_patch_merges_and_loads_presets() {
        let mut p = ProcessingConfig::default();
        apply_fx_patch(
            &mut p,
            obj(json!({ "eq": { "enabled": true }, "widthPercent": 150 })),
        )
        .unwrap();
        assert!(p.eq.enabled && p.width_percent == 150.0 && p.mono == false);
        apply_fx_patch(&mut p, obj(json!({ "eq": { "preset": "Bass boost" } }))).unwrap();
        assert_eq!(p.eq.preset, "Bass boost");
        assert_eq!(p.eq.bands.len(), 1);
        assert!(p.eq.enabled);
        // band data with a preset name keeps the data
        apply_fx_patch(
            &mut p,
            obj(json!({ "eq": { "preset": "Mine", "bands": [] } })),
        )
        .unwrap();
        assert!(p.eq.bands.is_empty());
        assert!(apply_fx_patch(&mut p, obj(json!({ "eq": { "preset": "Nope" } }))).is_err());
        assert!(apply_fx_patch(&mut p, obj(json!({ "mono": "yes" }))).is_err());
        // out-of-range values are clamped, user presets cannot be injected
        apply_fx_patch(
            &mut p,
            obj(json!({ "balance": 900, "userPresets": [{ "name": "x" }] })),
        )
        .unwrap();
        assert_eq!(p.balance, 100.0);
        assert!(p.user_presets.is_empty());
    }

    #[test]
    fn room_patch_loads_preset_then_overrides() {
        let mut r = RoomConfig::default();
        apply_room_patch(&mut r, obj(json!({ "preset": "concert hall" }))).unwrap();
        assert_eq!(r.preset, "Concert hall");
        assert_eq!(r.rt60_s, 2.2);
        apply_room_patch(
            &mut r,
            obj(json!({ "preset": "Custom", "rt60S": 3.0, "irPath": "/etc/passwd" })),
        )
        .unwrap();
        assert_eq!((r.preset.as_str(), r.rt60_s), ("Custom", 3.0));
        assert_eq!(r.size_m, 35.0); // kept from the hall
        assert_eq!(r.ir_path, None);
        assert!(apply_room_patch(&mut r, obj(json!({ "preset": "Garage" }))).is_err());
        assert_eq!(r.preset, "Custom");
    }

    #[test]
    fn user_presets_save_delete_import_export() {
        let mut p = ProcessingConfig::default();
        p.eq.apply_preset(&eq::find_builtin("Vocal").unwrap());
        assert!(save_user_preset(&mut p, "Flat").is_err());
        assert!(save_user_preset(&mut p, "  ").is_err());
        save_user_preset(&mut p, "My vocal").unwrap();
        save_user_preset(&mut p, "my VOCAL").unwrap(); // replaces
        assert_eq!(p.user_presets.len(), 1);
        assert_eq!(p.eq.preset, "my VOCAL");

        let dir = std::env::temp_dir().join(format!("ss-fx-ctl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("vocal.json");
        export_preset(&p, file.to_str().unwrap()).unwrap();
        delete_user_preset(&mut p, "My Vocal").unwrap();
        assert!(delete_user_preset(&mut p, "My Vocal").is_err());
        assert_eq!(p.eq.preset, "Custom");
        p.eq.apply_preset(&eq::find_builtin("Flat").unwrap());
        let name = import_preset(&mut p, file.to_str().unwrap()).unwrap();
        assert_eq!(name, "my VOCAL");
        assert_eq!(p.eq.bands.len(), 3);
        assert_eq!(p.user_presets.len(), 1);
        // a file named like a built-in preset is renamed
        let builtin = dir.join("flat.json");
        std::fs::write(
            &builtin,
            eq::to_file_json(&eq::find_builtin("Bass boost").unwrap()),
        )
        .unwrap();
        assert_eq!(
            import_preset(&mut p, builtin.to_str().unwrap()).unwrap(),
            "Bass boost (imported)"
        );
        // malformed and unsafe paths are refused
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{\"Format\":\"soundstage-eq\"}").unwrap();
        assert!(import_preset(&mut p, bad.to_str().unwrap()).is_err());
        assert!(import_preset(&mut p, "relative.json").is_err());
        assert!(export_preset(&p, dir.join("x.txt").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_json_has_the_documented_fields() {
        let p = ProcessingConfig::default();
        let r = RoomConfig::default();
        let fx = FxHandle::new(&p, &r);
        let s = state_json(&fx, &p, &r, None, None);
        for k in [
            "config",
            "builtinPresets",
            "userPresets",
            "eqCurve",
            "meters",
            "spectrumOn",
            "spectrumFreqs",
            "room",
            "running",
            "defaults",
        ] {
            assert!(s.get(k).is_some(), "{}", k);
        }
        assert_eq!(s["room"]["mode"], "off");
        assert_eq!(s["room"]["builtinRoomActive"], true);
        assert_eq!(s["running"], false);
        assert!(s["config"].get("userPresets").is_none());
    }
}
