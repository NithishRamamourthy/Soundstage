//! Paired Bluetooth devices, for finding the headphones' control channel and for the
//! head tracker's repair step.

#[derive(Clone, Debug)]
pub struct PairedDevice {
    pub address: u64,
    pub name: String,
    pub connected: bool,
}

impl PairedDevice {
    /// Whether the name looks like Sony headphones or earbuds.
    pub fn looks_like_sony(&self) -> bool {
        let n = self.name.to_uppercase();
        n.starts_with("WH-") || n.starts_with("WF-") || n.starts_with("WI-") || n.contains("LINKBUDS") || n.contains("ULT WEAR")
    }
}

/// The first connected paired device that looks like Sony headphones.
pub fn find_headphones() -> Option<PairedDevice> {
    paired_devices().into_iter().find(|d| d.connected && d.looks_like_sony())
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::PairedDevice;
    use crate::win::from_wide;
    use windows::Win32::Devices::Bluetooth::*;
    use windows::Win32::Foundation::HANDLE;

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
        BLUETOOTH_DEVICE_INFO { dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() }
    }

    /// Every paired device on one radio (or all radios when `radio` is null), as the raw
    /// Windows records.
    pub fn raw_devices(radio: HANDLE) -> Vec<BLUETOOTH_DEVICE_INFO> {
        let mut out = Vec::new();
        let params = search_params(radio);
        let mut info = empty_info();
        unsafe {
            let Ok(find) = BluetoothFindFirstDevice(&params, &mut info) else { return out };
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

    /// Paired devices, connected ones first.
    pub fn paired_devices() -> Vec<PairedDevice> {
        let mut list: Vec<PairedDevice> = raw_devices(HANDLE::default())
            .iter()
            .map(|d| PairedDevice {
                address: unsafe { d.Address.Anonymous.ullLong },
                name: from_wide(&d.szName),
                connected: d.fConnected.as_bool(),
            })
            .collect();
        list.sort_by_key(|d| !d.connected);
        list
    }
}

#[cfg(not(windows))]
pub fn paired_devices() -> Vec<PairedDevice> {
    Vec::new()
}
