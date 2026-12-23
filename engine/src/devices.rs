//! Windows audio device notifications: a device added, removed, enabled or disabled, the
//! default playback device changed, or a device's format changed in Windows sound
//! settings. Windows calls `IMMNotificationClient` on its own threads; each call is turned
//! into a `DeviceEvent` and handed to a callback that must return quickly (the app posts
//! it to its command thread). Nothing here touches audio streams.

use serde_json::{json, Value};

/// A device's state as Windows reports it (DEVICE_STATE_*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceState {
    Active,
    Disabled,
    NotPresent,
    Unplugged,
    Unknown(u32),
}

impl DeviceState {
    pub fn from_raw(v: u32) -> DeviceState {
        match v {
            1 => DeviceState::Active,
            2 => DeviceState::Disabled,
            4 => DeviceState::NotPresent,
            8 => DeviceState::Unplugged,
            other => DeviceState::Unknown(other),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DeviceState::Active => "active",
            DeviceState::Disabled => "disabled",
            DeviceState::NotPresent => "notPresent",
            DeviceState::Unplugged => "unplugged",
            DeviceState::Unknown(_) => "unknown",
        }
    }
}

/// Playback or recording, for default-device changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Render,
    Capture,
    Other,
}

/// Which default changed: games and system sounds (console), media (multimedia) or
/// calls (communications).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Console,
    Multimedia,
    Communications,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceEvent {
    Added {
        id: String,
    },
    Removed {
        id: String,
    },
    StateChanged {
        id: String,
        state: DeviceState,
    },
    DefaultChanged {
        flow: Flow,
        role: Role,
        id: Option<String>,
    },
    FormatChanged {
        id: String,
    },
}

impl DeviceEvent {
    pub fn id(&self) -> Option<&str> {
        match self {
            DeviceEvent::Added { id }
            | DeviceEvent::Removed { id }
            | DeviceEvent::FormatChanged { id } => Some(id),
            DeviceEvent::StateChanged { id, .. } => Some(id),
            DeviceEvent::DefaultChanged { id, .. } => id.as_deref(),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            DeviceEvent::Added { .. } => "added",
            DeviceEvent::Removed { .. } => "removed",
            DeviceEvent::StateChanged { .. } => "stateChanged",
            DeviceEvent::DefaultChanged { .. } => "defaultChanged",
            DeviceEvent::FormatChanged { .. } => "formatChanged",
        }
    }

    /// True when this event means the device `id` may be usable again.
    pub fn brings_back(&self, id: &str) -> bool {
        match self {
            DeviceEvent::Added { id: d } => d == id,
            DeviceEvent::StateChanged { id: d, state } => d == id && *state == DeviceState::Active,
            DeviceEvent::FormatChanged { id: d } => d == id,
            _ => false,
        }
    }

    /// True when this event means the device `id` went away.
    pub fn takes_away(&self, id: &str) -> bool {
        match self {
            DeviceEvent::Removed { id: d } => d == id,
            DeviceEvent::StateChanged { id: d, state } => d == id && *state != DeviceState::Active,
            _ => false,
        }
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({ "kind": self.kind(), "id": self.id() });
        match self {
            DeviceEvent::StateChanged { state, .. } => v["state"] = json!(state.name()),
            DeviceEvent::DefaultChanged { flow, role, .. } => {
                v["flow"] = json!(format!("{:?}", flow).to_lowercase());
                v["role"] = json!(format!("{:?}", role).to_lowercase());
            }
            _ => {}
        }
        v
    }
}

#[cfg(windows)]
pub use imp::DeviceWatcher;

#[cfg(windows)]
mod imp {
    use super::{DeviceEvent, DeviceState, Flow, Role};
    use crate::wasapi::Mta;
    use std::sync::Arc;
    use windows::core::{implement, PCWSTR};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    type Callback = Arc<dyn Fn(DeviceEvent) + Send + Sync>;

    #[implement(IMMNotificationClient)]
    struct Client {
        cb: Callback,
    }

    fn text(p: &PCWSTR) -> Option<String> {
        if p.is_null() {
            None
        } else {
            unsafe { p.to_string().ok() }
        }
    }

    impl IMMNotificationClient_Impl for Client_Impl {
        fn OnDeviceStateChanged(
            &self,
            id: &PCWSTR,
            state: DEVICE_STATE,
        ) -> windows::core::Result<()> {
            if let Some(id) = text(id) {
                (self.cb)(DeviceEvent::StateChanged {
                    id,
                    state: DeviceState::from_raw(state.0),
                });
            }
            Ok(())
        }
        fn OnDeviceAdded(&self, id: &PCWSTR) -> windows::core::Result<()> {
            if let Some(id) = text(id) {
                (self.cb)(DeviceEvent::Added { id });
            }
            Ok(())
        }
        fn OnDeviceRemoved(&self, id: &PCWSTR) -> windows::core::Result<()> {
            if let Some(id) = text(id) {
                (self.cb)(DeviceEvent::Removed { id });
            }
            Ok(())
        }
        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            role: ERole,
            id: &PCWSTR,
        ) -> windows::core::Result<()> {
            let flow = if flow == eRender {
                Flow::Render
            } else if flow == eCapture {
                Flow::Capture
            } else {
                Flow::Other
            };
            let role = if role == eConsole {
                Role::Console
            } else if role == eMultimedia {
                Role::Multimedia
            } else if role == eCommunications {
                Role::Communications
            } else {
                Role::Other
            };
            (self.cb)(DeviceEvent::DefaultChanged {
                flow,
                role,
                id: text(id),
            });
            Ok(())
        }
        fn OnPropertyValueChanged(
            &self,
            id: &PCWSTR,
            key: &PROPERTYKEY,
        ) -> windows::core::Result<()> {
            // Windows reports many property changes; only the shared-mode format matters.
            if key.fmtid == PKEY_AudioEngine_DeviceFormat.fmtid
                && key.pid == PKEY_AudioEngine_DeviceFormat.pid
            {
                if let Some(id) = text(id) {
                    (self.cb)(DeviceEvent::FormatChanged { id });
                }
            }
            Ok(())
        }
    }

    /// Keeps the notification registration alive; dropping it unregisters.
    pub struct DeviceWatcher {
        enumerator: Mta<IMMDeviceEnumerator>,
        client: Mta<IMMNotificationClient>,
    }

    impl DeviceWatcher {
        /// Registers for notifications. The calling thread must have joined COM.
        pub fn start(cb: Callback) -> Result<DeviceWatcher, String> {
            unsafe {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                        .map_err(|e| format!("device enumerator unavailable ({})", e.message()))?;
                let client: IMMNotificationClient = Client { cb }.into();
                enumerator
                    .RegisterEndpointNotificationCallback(&client)
                    .map_err(|e| {
                        format!(
                            "could not register for device notifications ({})",
                            e.message()
                        )
                    })?;
                Ok(DeviceWatcher {
                    enumerator: Mta(enumerator),
                    client: Mta(client),
                })
            }
        }
    }

    impl Drop for DeviceWatcher {
        fn drop(&mut self) {
            unsafe {
                let _ = self
                    .enumerator
                    .0
                    .UnregisterEndpointNotificationCallback(&self.client.0);
            }
        }
    }
}

/// Without Windows there are no device notifications; recovery falls back to its timer.
#[cfg(not(windows))]
pub struct DeviceWatcher;

#[cfg(not(windows))]
impl DeviceWatcher {
    pub fn start(
        _cb: std::sync::Arc<dyn Fn(DeviceEvent) + Send + Sync>,
    ) -> Result<DeviceWatcher, String> {
        Err("device notifications need Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_from_windows_values() {
        assert_eq!(DeviceState::from_raw(1), DeviceState::Active);
        assert_eq!(DeviceState::from_raw(2), DeviceState::Disabled);
        assert_eq!(DeviceState::from_raw(4), DeviceState::NotPresent);
        assert_eq!(DeviceState::from_raw(8), DeviceState::Unplugged);
        assert_eq!(DeviceState::from_raw(3).name(), "unknown");
    }

    #[test]
    fn which_events_bring_a_device_back_or_take_it_away() {
        let hp = "hp";
        assert!(DeviceEvent::Added { id: hp.into() }.brings_back(hp));
        assert!(DeviceEvent::StateChanged {
            id: hp.into(),
            state: DeviceState::Active
        }
        .brings_back(hp));
        assert!(!DeviceEvent::StateChanged {
            id: hp.into(),
            state: DeviceState::Unplugged
        }
        .brings_back(hp));
        assert!(DeviceEvent::StateChanged {
            id: hp.into(),
            state: DeviceState::Unplugged
        }
        .takes_away(hp));
        assert!(DeviceEvent::Removed { id: hp.into() }.takes_away(hp));
        assert!(!DeviceEvent::Added { id: "other".into() }.brings_back(hp));
        assert!(DeviceEvent::FormatChanged { id: hp.into() }.brings_back(hp));
        let d = DeviceEvent::DefaultChanged {
            flow: Flow::Render,
            role: Role::Multimedia,
            id: Some(hp.into()),
        };
        assert!(!d.brings_back(hp) && !d.takes_away(hp));
    }

    #[test]
    fn events_describe_themselves() {
        let v = DeviceEvent::StateChanged {
            id: "x".into(),
            state: DeviceState::Disabled,
        }
        .to_json();
        assert_eq!(v["kind"], "stateChanged");
        assert_eq!(v["state"], "disabled");
        let v = DeviceEvent::DefaultChanged {
            flow: Flow::Render,
            role: Role::Console,
            id: None,
        }
        .to_json();
        assert_eq!(v["flow"], "render");
        assert_eq!(v["id"], Value::Null);
    }
}
