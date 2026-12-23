//! The `devices.*` commands: headphone device list and selection, capability table,
//! battery alerts, unverified controls and per-device presets. Runs on the command thread
//! (a child module of app.rs, so it owns the settings); the Bluetooth work happens in
//! service/headphones.rs. Protocol: docs/hardware-abstraction.md.

use super::AppService;
use crate::hal::alerts::normalize_thresholds;
use crate::hal::presets::{self, PresetValues};
use crate::hal::registry::Selection;
use crate::service::protocol::{Args, CmdError, Code};
use serde_json::{json, Value};

/// Every `devices.` command this engine knows.
pub(super) const DEVICES_COMMANDS: &[&str] = &[
    "devices.list",
    "devices.select",
    "devices.capabilities",
    "devices.setBatteryAlerts",
    "devices.setAllowUnverified",
    "devices.savePreset",
    "devices.applyPreset",
    "devices.deletePreset",
];

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl AppService {
    /// Gives the headphone service the saved device settings (at startup).
    pub(super) fn devices_startup(&mut self) {
        self.settings.devices.sanitize();
        self.headphones.set_config(&self.settings.devices);
    }

    /// Saves the device settings and hands them to the headphone service.
    fn devices_changed(&mut self) {
        self.settings.save();
        self.headphones.set_config(&self.settings.devices);
        self.headphones.emit_devices();
    }

    pub(super) fn devices_command(&mut self, a: &Args) -> Result<Value, CmdError> {
        match a.cmd().as_str() {
            "devices.list" => {
                self.headphones.discover();
                let v = self.headphones.devices_json();
                crate::service::protocol::emit("devices", v.clone());
                Ok(v)
            }
            "devices.select" => {
                let id = a.str("deviceId").unwrap_or_default();
                let selection = Selection::from_setting(Some(id.as_str()));
                if let Selection::Device(want) = &selection {
                    let known = self.headphones.discover().iter().any(|c| &c.id == want);
                    if !known {
                        return Err(CmdError::new(
                            Code::DeviceNotFound,
                            "No paired headphones with that id.",
                        ));
                    }
                }
                self.settings.devices.selected = selection.to_setting();
                self.devices_changed();
                Ok(json!({ "selection": selection.code() }))
            }
            "devices.capabilities" => Ok(self.headphones.capabilities_json()),
            "devices.setBatteryAlerts" => {
                if let Some(on) = a.0.get("enabled").and_then(Value::as_bool) {
                    self.settings.devices.battery_alerts = on;
                }
                if a.0.get("thresholds").is_some() {
                    let wanted = a.ints("thresholds");
                    let clean = normalize_thresholds(&wanted);
                    if clean.len() != wanted.len() {
                        return Err(CmdError::invalid(format!("\"thresholds\" must be up to {} different whole percents from 1 to 99.", crate::hal::alerts::MAX_THRESHOLDS)));
                    }
                    self.settings.devices.battery_thresholds = clean;
                }
                self.devices_changed();
                Ok(
                    json!({ "enabled": self.settings.devices.battery_alerts, "thresholds": self.settings.devices.battery_thresholds }),
                )
            }
            "devices.setAllowUnverified" => {
                self.settings.devices.allow_unverified = a.bool_or("on", false);
                self.devices_changed();
                Ok(json!({ "allowUnverified": self.settings.devices.allow_unverified }))
            }
            "devices.savePreset" => {
                let name = a.str("name").unwrap_or_default();
                let Some((candidate, snapshot, model)) = self.headphones.active() else {
                    return Err(CmdError::new(
                        Code::DeviceNotFound,
                        "Connect the headphones to save their settings.",
                    ));
                };
                let (_, caps) = self.headphones.capabilities();
                let values = presets::capture(&snapshot, &caps);
                if values == PresetValues::default() {
                    return Err(CmdError::new(
                        Code::Unsupported,
                        "These headphones reported no settings that can be saved on this model.",
                    ));
                }
                let now = now_secs();
                let (stored, created) = self
                    .settings
                    .devices
                    .save_preset(&candidate.id, &name, model.id(), values.clone(), now)
                    .map_err(CmdError::invalid)?;
                self.settings
                    .devices
                    .touch(&candidate.id, &candidate.name, model.id(), now);
                self.devices_changed();
                Ok(
                    json!({ "name": stored, "created": created, "deviceId": candidate.id, "values": serde_json::to_value(&values).unwrap_or(Value::Null) }),
                )
            }
            "devices.applyPreset" => {
                let name = a.str("name").unwrap_or_default();
                let Some((candidate, _, _)) = self.headphones.active() else {
                    return Err(CmdError::new(
                        Code::DeviceNotFound,
                        "Connect the headphones to apply a preset.",
                    ));
                };
                let preset = self
                    .settings
                    .devices
                    .find_preset(&candidate.id, &name)
                    .cloned()
                    .ok_or_else(|| {
                        CmdError::new(
                            Code::NotFound,
                            format!("No preset named \"{}\" for these headphones.", name.trim()),
                        )
                    })?;
                let (sent, skipped) = self
                    .headphones
                    .apply_preset(&preset.values)
                    .map_err(|e| CmdError::new(Code::DeviceNotFound, e))?;
                Ok(json!({ "name": preset.name, "commands": sent, "skipped": skipped }))
            }
            "devices.deletePreset" => {
                let name = a.str("name").unwrap_or_default();
                let owner = self
                    .headphones
                    .active()
                    .map(|(c, _, _)| c.id)
                    .or_else(|| self.settings.devices.selected.clone());
                let Some(owner) = owner else {
                    return Err(CmdError::new(
                        Code::DeviceNotFound,
                        "Connect or choose the headphones whose preset to delete.",
                    ));
                };
                let stored = self
                    .settings
                    .devices
                    .delete_preset(&owner, &name)
                    .map_err(|e| CmdError::new(Code::NotFound, e))?;
                self.devices_changed();
                Ok(json!({ "name": stored }))
            }
            other => Err(CmdError::new(
                Code::UnknownCommand,
                format!("unknown command: {}", other),
            )),
        }
    }
}
