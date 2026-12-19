//! Settings kept between runs, in %AppData%\Soundstage\settings.json: the same file and
//! format as the C# engine, so either engine reads what the other saved.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn yes() -> bool {
    true
}
fn d_prediction() -> f64 {
    100.0
}
fn d_room() -> f64 {
    15.0
}
fn d_profile() -> String {
    crate::dsp::hrtf_set::BUILT_IN.to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppSettings {
    pub output_id: Option<String>,
    pub source_id: Option<String>,
    #[serde(default = "yes")]
    pub tracking: bool,
    #[serde(default = "yes")]
    pub auto_center: bool,
    #[serde(default = "d_prediction")]
    pub prediction_ms: f64,
    #[serde(default = "yes")]
    pub measured_model: bool,
    /// Which measured ear responses to use; see `dsp::hrtf_set::profiles`.
    #[serde(default = "d_profile")]
    pub ear_profile: String,
    #[serde(default = "d_room")]
    pub room_percent: f64,
    /// Correct the spatial mix's tone and level to match plain playback.
    #[serde(default = "yes")]
    pub match_direct: bool,
    /// Point Windows at the capture device while spatial audio is on, and back afterwards.
    #[serde(default = "yes")]
    pub auto_switch_output: bool,
    #[serde(default = "yes")]
    pub close_to_tray: bool,
    #[serde(default = "yes")]
    pub hotkeys: bool,
    /// The user left spatial audio on; resume it when the app or headphones come back.
    pub spatial_on: bool,
    /// What Windows was playing to before Soundstage redirected it.
    pub previous_output_id: Option<String>,
    /// 0 lowest delay, 1 balanced, 2 safest.
    pub latency: i32,
    /// Check GitHub for a newer release at startup.
    #[serde(default = "yes")]
    pub check_for_updates: bool,
    /// Which engine the app starts: 0 this Rust engine, 1 the classic C# engine.
    pub engine: i32,
    /// Soundstage's own processing chain (Soundstage EQ, dynamics, effects); see dsp/fx.
    #[serde(default)]
    pub processing: crate::dsp::fx::ProcessingConfig,
    /// The room acoustics stage; preset "Classic" keeps the built-in room (RoomPercent).
    #[serde(default)]
    pub room: crate::dsp::room::RoomConfig,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            output_id: None,
            source_id: None,
            tracking: true,
            auto_center: true,
            prediction_ms: 100.0,
            measured_model: true,
            ear_profile: d_profile(),
            room_percent: 15.0,
            match_direct: true,
            auto_switch_output: true,
            close_to_tray: true,
            hotkeys: true,
            spatial_on: false,
            previous_output_id: None,
            latency: 0,
            check_for_updates: true,
            engine: 0,
            processing: Default::default(),
            room: Default::default(),
        }
    }
}

pub fn file_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("Soundstage").join("settings.json"))
}

impl AppSettings {
    pub fn load() -> AppSettings {
        let Some(path) = file_path() else { return AppSettings::default() };
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<AppSettings>(text.trim_start_matches('\u{feff}')) {
                Ok(s) => s,
                Err(e) => {
                    super::protocol::log(&format!("settings unreadable, using defaults: {}", e));
                    AppSettings::default()
                }
            },
            Err(_) => AppSettings::default(),
        }
    }

    /// Writes the settings atomically. Only the command thread calls this, and each write
    /// uses its own temporary file, so two saves never overwrite each other's half-written
    /// file.
    pub fn save(&self) {
        let Some(path) = file_path() else { return };
        let Ok(json) = serde_json::to_string_pretty(self) else { return };
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let temp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), nonce));
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&temp, json)?;
            std::fs::rename(&temp, &path)
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_file(&temp);
            super::protocol::log(&format!("could not save settings: {}", e));
        }
    }
}
