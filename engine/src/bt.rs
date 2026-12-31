//! Paired Bluetooth devices, for finding the headphones' control channel and for the
//! head tracker's repair step.

#[derive(Clone, Debug)]
pub struct PairedDevice {
    pub address: u64,
    pub name: String,
    pub connected: bool,
    /// The Bluetooth class of device.
    pub class: u32,
}

impl PairedDevice {
    /// Whether the name looks like Sony headphones or earbuds, renamed ones ("Sam's
    /// WH-1000XM6") and Windows' "LE_" names included.
    pub fn looks_like_sony(&self) -> bool {
        crate::hal::models::detect(&self.name) != crate::hal::models::Model::Unknown
    }

    /// Whether its class says it plays or records sound (major class Audio/Video).
    pub fn is_audio(&self) -> bool {
        (self.class >> 8) & 0x1F == 0x04
    }
}

#[cfg(desktop)]
pub use imp::*;

#[cfg(desktop)]
mod imp {
    use super::PairedDevice;
    use crate::win::from_wide;
    use windows::Win32::Devices::Bluetooth::*;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};

    pub fn search_params(radio: HANDLE) -> BLUETOOTH_DEVICE_SEARCH_PARAMS {
        BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnAuthenticated: true.into(),
            fReturnRemembered: true.into(),
            fReturnUnknown: false.into(),
            fReturnConnected: true.into(),
            fIssueInquiry: false.into(),
            cTimeoutMultiplier: 0,
            hRadio: radio,
        }
    }

    pub fn empty_info() -> BLUETOOTH_DEVICE_INFO {
        BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        }
    }

    /// Every paired device on one radio (or all radios when `radio` is null), as the raw
    /// Windows records.
    pub fn raw_devices(radio: HANDLE) -> Vec<BLUETOOTH_DEVICE_INFO> {
        let mut out = Vec::new();
        let params = search_params(radio);
        let mut info = empty_info();
        unsafe {
            let Ok(find) = BluetoothFindFirstDevice(&params, &mut info) else {
                return out;
            };
            loop {
                out.push(info);
                info = empty_info();
                if BluetoothFindNextDevice(find, &mut info).is_err() {
                    break;
                }
            }
            let _ = BluetoothFindDeviceClose(find);
        }
        out
    }

    /// Whether Windows has a Bluetooth radio to use (none when Bluetooth is off).
    pub fn radio_available() -> bool {
        let params = BLUETOOTH_FIND_RADIO_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
        };
        let mut radio = HANDLE::default();
        unsafe {
            let Ok(find) = BluetoothFindFirstRadio(&params, &mut radio) else {
                return false;
            };
            let _ = BluetoothFindRadioClose(find);
            let _ = CloseHandle(radio);
        }
        true
    }

    /// Paired devices, connected ones first.
    pub fn paired_devices() -> Vec<PairedDevice> {
        let mut list: Vec<PairedDevice> = raw_devices(HANDLE::default())
            .iter()
            .map(|d| PairedDevice {
                address: unsafe { d.Address.Anonymous.ullLong },
                name: from_wide(&d.szName),
                connected: d.fConnected.as_bool(),
                class: d.ulClassofDevice,
            })
            .collect();
        list.sort_by_key(|d| !d.connected);
        list
    }
}

#[cfg(not(desktop))]
pub fn radio_available() -> bool {
    crate::phone::connected()
}

#[cfg(not(desktop))]
pub fn paired_devices() -> Vec<PairedDevice> {
    crate::phone::devices()
}
