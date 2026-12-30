//! Repair for headphones whose motion sensor Windows has not set up: recreate the
//! headset's Bluetooth HID service and bind the sensor to Windows' own HID driver.
//! Needs administrator rights, so the engine runs itself elevated for this one step
//! (Windows shows one prompt).
//!
//! Ported from sony-head-tracker by Nicholas Slattery and contributors (MIT License,
//! see NOTICE.md). One change: the upstream tool picks the headset by reading its
//! Bluetooth service record; this picks connected paired devices whose names are Sony
//! headphones, and as upstream only ever restores a service that has no live device.
#![cfg(windows)]

use crate::bt;
use crate::win::{from_wide, wide, OwnedHandle};
use std::time::Duration;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::Bluetooth::*;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::*;
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const HID_SERVICE: GUID = GUID::from_u128(0x00001124_0000_1000_8000_00805F9B34FB);
const E_INVALIDARG_CODE: u32 = 0x8007_0057;

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let token = OwnedHandle(token);
        let mut value = TOKEN_ELEVATION::default();
        let mut bytes = 0u32;
        let ok = GetTokenInformation(
            token.0,
            TokenElevation,
            Some(&mut value as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut bytes,
        )
        .is_ok();
        ok && value.TokenIsElevated != 0
    }
}

fn device_id(devinst: u32) -> Option<String> {
    let mut buf = [0u16; MAX_DEVICE_ID_LEN as usize];
    if unsafe { CM_Get_Device_IDW(devinst, &mut buf, 0) } != CR_SUCCESS {
        return None;
    }
    Some(from_wide(&buf))
}

fn parent_id(devinst: u32) -> Option<String> {
    let mut parent = 0u32;
    if unsafe { CM_Get_Parent(&mut parent, devinst, 0) } != CR_SUCCESS {
        return None;
    }
    device_id(parent)
}

/// Every present device node, as (set, record) pairs, handed to `visit` until it says stop.
fn for_each_present_device(mut visit: impl FnMut(HDEVINFO, &SP_DEVINFO_DATA) -> bool) {
    unsafe {
        let Ok(set) =
            SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES | DIGCF_PRESENT)
        else {
            return;
        };
        let mut index = 0;
        loop {
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(set, index, &mut dev).is_err() {
                if GetLastError() == ERROR_NO_MORE_ITEMS {
                    break;
                }
                index += 1;
                if index > 100_000 {
                    break;
                }
                continue;
            }
            index += 1;
            if !visit(set, &dev) {
                break;
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
}

fn instance_id(set: HDEVINFO, dev: &SP_DEVINFO_DATA) -> Option<String> {
    let mut buf = [0u16; MAX_DEVICE_ID_LEN as usize];
    unsafe { SetupDiGetDeviceInstanceIdW(set, dev, Some(&mut buf), None) }.ok()?;
    Some(from_wide(&buf))
}

/// Whether the headset already has a live Bluetooth HID child device.
fn has_live_hid_child(address: u64) -> bool {
    let compact = format!("{:012X}", address);
    let mut found = false;
    for_each_present_device(|set, dev| {
        let Some(id) = instance_id(set, dev) else {
            return true;
        };
        if !id.to_uppercase().starts_with("HID\\") {
            return true;
        }
        if let Some(parent) = parent_id(dev.DevInst) {
            let p = parent.to_uppercase();
            if p.contains("BTHENUM\\{00001124-0000-1000-8000-00805F9B34FB}") && p.contains(&compact)
            {
                found = true;
                return false;
            }
        }
        true
    });
    found
}

/// Asks Bluetooth to provide the HID service for the connected Sony headphones. Returns
/// 0 on success, 2 when no headset was found, 3 without a radio, 4 if Windows refused.
pub fn rebind_bluetooth_hid(log: &mut Vec<String>) -> i32 {
    unsafe {
        let params = BLUETOOTH_FIND_RADIO_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
        };
        let mut radio = HANDLE::default();
        let Ok(find) = BluetoothFindFirstRadio(&params, &mut radio) else {
            log.push("No Bluetooth radio is available.".into());
            return 3;
        };
        let mut matched = false;
        let mut result = ERROR_NOT_FOUND.0;
        loop {
            let radio_handle = OwnedHandle(radio);
            for device in bt::raw_devices(radio_handle.0) {
                let pd = bt::PairedDevice {
                    address: device.Address.Anonymous.ullLong,
                    name: from_wide(&device.szName),
                    connected: device.fConnected.as_bool(),
                    class: device.ulClassofDevice,
                };
                if !pd.connected || !pd.looks_like_sony() {
                    continue;
                }
                matched = true;
                let live = has_live_hid_child(pd.address);
                log.push(format!(
                    "{}: live HID device {}",
                    pd.name,
                    if live { "yes" } else { "no" }
                ));
                result = BluetoothSetServiceState(
                    Some(radio_handle.0),
                    &device,
                    &HID_SERVICE,
                    BLUETOOTH_SERVICE_ENABLE,
                );
                log.push(format!("  enable: {}", result));
                if !live && (result == ERROR_INVALID_PARAMETER.0 || result == E_INVALIDARG_CODE) {
                    // Bluetooth thinks the service is on but no device exists: cycle only
                    // this absent service.
                    let off = BluetoothSetServiceState(
                        Some(radio_handle.0),
                        &device,
                        &HID_SERVICE,
                        BLUETOOTH_SERVICE_DISABLE,
                    );
                    log.push(format!("  disable: {}", off));
                    if off == ERROR_SUCCESS.0
                        || off == ERROR_INVALID_PARAMETER.0
                        || off == E_INVALIDARG_CODE
                    {
                        sleep(1500);
                        result = BluetoothSetServiceState(
                            Some(radio_handle.0),
                            &device,
                            &HID_SERVICE,
                            BLUETOOTH_SERVICE_ENABLE,
                        );
                        log.push(format!("  enable again: {}", result));
                    }
                }
            }
            drop(radio_handle);
            if matched {
                break;
            }
            radio = HANDLE::default();
            if BluetoothFindNextRadio(find, &mut radio).is_err() {
                break;
            }
        }
        let _ = BluetoothFindRadioClose(find);
        if !matched {
            log.push("No connected Sony headphones were found.".into());
            return 2;
        }
        if result == ERROR_SUCCESS.0 {
            sleep(5000); // let Plug and Play create the device
            return 0;
        }
        if result == ERROR_INVALID_PARAMETER.0 || result == E_INVALIDARG_CODE {
            return 0; // already enabled
        }
        4
    }
}

/// Hardware ids of head-tracker sensors that failed to start. Windows gives the sensor its
/// general sensor driver each time the headphones are paired, and that driver cannot start
/// it (code 10). Needs no administrator rights.
pub fn blocked_sensors() -> Vec<String> {
    let mut found = Vec::new();
    for_each_present_device(|set, dev| unsafe {
        let mut status = CM_DEVNODE_STATUS_FLAGS(0);
        let mut problem = CM_PROB(0);
        if CM_Get_DevNode_Status(&mut status, &mut problem, dev.DevInst, 0) != CR_SUCCESS
            || problem != CM_PROB_FAILED_START
        {
            return true;
        }
        match parent_id(dev.DevInst) {
            Some(p) if p.to_uppercase().starts_with("BTHENUM\\") => {}
            _ => return true,
        }
        let mut needed = 0u32;
        let _ = SetupDiGetDeviceRegistryPropertyW(
            set,
            dev,
            SPDRP_HARDWAREID,
            None,
            None,
            Some(&mut needed),
        );
        if needed == 0 {
            return true;
        }
        let mut bytes = vec![0u8; needed as usize + 2];
        if SetupDiGetDeviceRegistryPropertyW(
            set,
            dev,
            SPDRP_HARDWAREID,
            None,
            Some(&mut bytes),
            None,
        )
        .is_err()
        {
            return true;
        }
        let words: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let ids: Vec<String> = words
            .split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect();
        if !ids
            .iter()
            .any(|id| id.to_uppercase().contains("UP:0020_U:00E1"))
        {
            return true;
        }
        found.push(ids[0].clone());
        true
    });
    found
}

/// Binds a sensor node that failed to start to Windows' own HID driver. Returns 0 on
/// success, 1 if Windows wants a restart, 2 unless exactly one such node exists, 4 or 5
/// on failure.
pub fn use_generic_hid_driver(log: &mut Vec<String>) -> i32 {
    let blocked = blocked_sensors();
    let [hardware_id] = blocked.as_slice() else {
        log.push(format!(
            "Expected one sensor waiting for a driver, found {}.",
            blocked.len()
        ));
        return 2;
    };
    let mut dir = [0u16; 260];
    let n = unsafe { GetWindowsDirectoryW(Some(&mut dir)) } as usize;
    let inf = format!(
        "{}\\INF\\input.inf",
        String::from_utf16_lossy(&dir[..n.min(dir.len())])
    );
    log.push(format!("Binding {} to {}", hardware_id, inf));
    let (hw, inf_w) = (wide(hardware_id), wide(&inf));
    let mut reboot = windows::core::BOOL::default();
    let result = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            None,
            PCWSTR(hw.as_ptr()),
            PCWSTR(inf_w.as_ptr()),
            INSTALLFLAG_FORCE | INSTALLFLAG_NONINTERACTIVE,
            Some(&mut reboot),
        )
    };
    match result {
        Ok(()) => {
            if reboot.as_bool() {
                1
            } else {
                0
            }
        }
        Err(e) => {
            log.push(format!("Binding failed: {}", e.message()));
            if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
                5
            } else {
                4
            }
        }
    }
}

/// The repair itself; must run elevated. Returns 0 when the sensor is usable afterwards.
pub fn elevated_repair() -> i32 {
    let mut log = Vec::new();
    if !super::hid::find_head_trackers().is_empty() {
        return 0;
    }
    // A sensor that is there but failed to start only needs the driver.
    let rebind = if blocked_sensors().is_empty() {
        rebind_bluetooth_hid(&mut log)
    } else {
        0
    };
    if rebind != 0 {
        for l in &log {
            eprintln!("{}", l);
        }
        return rebind;
    }
    let mut binding = 2;
    for attempt in 0..4 {
        if attempt > 0 {
            sleep(2000);
        }
        binding = use_generic_hid_driver(&mut log);
        if binding != 2 {
            break;
        }
    }
    for l in &log {
        eprintln!("{}", l);
    }
    if binding != 0 && binding != 1 {
        return binding;
    }
    for _ in 0..10 {
        sleep(1000);
        if !super::hid::find_head_trackers().is_empty() {
            return 0;
        }
    }
    4
}

/// Runs the repair, asking Windows for administrator rights first if needed. Returns 0 on
/// success, 5 if the prompt was declined, other values for other failures.
pub fn run_repair() -> i32 {
    if is_elevated() {
        return elevated_repair();
    }
    let Ok(exe) = std::env::current_exe() else {
        return 4;
    };
    let exe_w = wide(&exe.to_string_lossy());
    let verb = wide("runas");
    let args = wide("--repair-tracker");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(exe_w.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            return if GetLastError() == ERROR_CANCELLED {
                5
            } else {
                4
            };
        }
        let process = OwnedHandle(info.hProcess);
        if WaitForSingleObject(process.0, 180_000) != WAIT_OBJECT_0 {
            return 4;
        }
        let mut code = 4u32;
        if GetExitCodeProcess(process.0, &mut code).is_err() {
            return 4;
        }
        code as i32
    }
}
