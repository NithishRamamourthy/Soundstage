//! Reads the headphones' motion sensor: the Android Head Tracker HID sensor that recent
//! Sony headphones expose over Bluetooth.
//!
//! Ported from sony-head-tracker by Nicholas Slattery and contributors (MIT License,
//! see NOTICE.md).
#![cfg(windows)]

use super::filter::MotionSample;
use super::hid_desc::{decode_packed, decode_unit_exponent, descriptor_scale, sign_extend, Field};
use super::math::Vec3;
use crate::win::{from_wide, OwnedHandle};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const SENSOR_PAGE: u16 = 0x20;
const OTHER_CUSTOM: u16 = 0xE1;
const SENSOR_DESCRIPTION: u16 = 0x0308;
const REPORT_INTERVAL: u16 = 0x030E;
const REPORTING_ALL_EVENTS: u16 = 0x0841;
const POWER_FULL: u16 = 0x0851;
const TRANSPORT_ACL: u16 = 0xF800;
const ROTATION: u16 = 0x0544;
const ANGULAR_VELOCITY: u16 = 0x0545;
const RESET_COUNTER: u16 = 0x0546;
const ANGULAR_VELOCITY_VECTOR: u16 = 0x0456;
const ANGULAR_VELOCITY_X: u16 = 0x0457;
const ANGULAR_VELOCITY_Z: u16 = 0x0459;
const MARKER: &[u8] = b"#AndroidHeadTracker#";

// HidP_SetUsages and HidP_UnsetUsages write into the report; declare them with a mutable
// pointer rather than the shared slice the generated bindings use.
#[link(name = "hid", kind = "raw-dylib")]
extern "system" {
    #[link_name = "HidP_SetUsages"]
    fn hidp_set_usages(
        report_type: HIDP_REPORT_TYPE,
        usage_page: u16,
        link_collection: u16,
        usage_list: *mut u16,
        usage_length: *mut u32,
        preparsed: PHIDP_PREPARSED_DATA,
        report: *mut u8,
        report_length: u32,
    ) -> NTSTATUS;
}

/// A HID collection that announced itself as the Android Head Tracker.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: Vec<u16>,
    pub product: String,
}

struct Preparsed(PHIDP_PREPARSED_DATA);

impl Drop for Preparsed {
    fn drop(&mut self) {
        if self.0 .0 != 0 {
            unsafe {
                let _ = HidD_FreePreparsedData(self.0);
            }
        }
    }
}

unsafe impl Send for Preparsed {}

fn open(path: &[u16], access: u32, overlapped: bool) -> OwnedHandle {
    let flags = if overlapped {
        FILE_FLAG_OVERLAPPED
    } else {
        FILE_FLAGS_AND_ATTRIBUTES(0)
    };
    let h = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
    };
    OwnedHandle(h.unwrap_or(INVALID_HANDLE_VALUE))
}

fn value_usage(c: &HIDP_VALUE_CAPS) -> u16 {
    unsafe {
        if c.IsRange {
            c.Anonymous.Range.UsageMin
        } else {
            c.Anonymous.NotRange.Usage
        }
    }
}

fn button_range(b: &HIDP_BUTTON_CAPS) -> (u16, u16) {
    unsafe {
        if b.IsRange {
            (b.Anonymous.Range.UsageMin, b.Anonymous.Range.UsageMax)
        } else {
            (b.Anonymous.NotRange.Usage, b.Anonymous.NotRange.Usage)
        }
    }
}

fn value_caps(
    kind: HIDP_REPORT_TYPE,
    ppd: PHIDP_PREPARSED_DATA,
    count: u16,
) -> Vec<HIDP_VALUE_CAPS> {
    if count == 0 {
        return Vec::new();
    }
    let mut v = vec![HIDP_VALUE_CAPS::default(); count as usize];
    let mut n = count;
    let status = unsafe { HidP_GetValueCaps(kind, v.as_mut_ptr(), &mut n, ppd) };
    if status != HIDP_STATUS_SUCCESS {
        return Vec::new();
    }
    v.truncate(n as usize);
    v
}

fn button_caps(
    kind: HIDP_REPORT_TYPE,
    ppd: PHIDP_PREPARSED_DATA,
    count: u16,
) -> Vec<HIDP_BUTTON_CAPS> {
    if count == 0 {
        return Vec::new();
    }
    let mut v = vec![HIDP_BUTTON_CAPS::default(); count as usize];
    let mut n = count;
    let status = unsafe { HidP_GetButtonCaps(kind, v.as_mut_ptr(), &mut n, ppd) };
    if status != HIDP_STATUS_SUCCESS {
        return Vec::new();
    }
    v.truncate(n as usize);
    v
}

fn field_of(c: &HIDP_VALUE_CAPS) -> Field {
    Field {
        report_count: c.ReportCount,
        bit_size: c.BitSize,
        logical_min: c.LogicalMin,
        logical_max: c.LogicalMax,
        physical_min: c.PhysicalMin,
        physical_max: c.PhysicalMax,
        unit_exponent: decode_unit_exponent(c.UnitsExp),
    }
}

fn find_marker(report: &[u8]) -> Option<Vec<u8>> {
    let at = report.windows(MARKER.len()).position(|w| w == MARKER)?;
    let mut s = report[at..].to_vec();
    while matches!(s.last(), Some(0) | Some(0xFF)) {
        s.pop();
    }
    Some(s)
}

/// Reads the sensor's description string from its feature reports.
fn description(
    handle: HANDLE,
    ppd: PHIDP_PREPARSED_DATA,
    caps: &HIDP_CAPS,
    features: &[HIDP_VALUE_CAPS],
) -> Vec<u8> {
    let len = caps.FeatureReportByteLength as usize;
    if len == 0 {
        return Vec::new();
    }
    for c in features {
        let usage = value_usage(c);
        if c.UsagePage != SENSOR_PAGE || usage != SENSOR_DESCRIPTION {
            continue;
        }
        let mut report = vec![0u8; len];
        report[0] = c.ReportID;
        if !unsafe { HidD_GetFeature(handle, report.as_mut_ptr() as *mut c_void, len as u32) } {
            continue;
        }
        let bytes = (c.ReportCount as usize * c.BitSize as usize).div_ceil(8);
        let mut value = vec![0u8; bytes];
        let status = unsafe {
            HidP_GetUsageValueArray(
                HidP_Feature,
                c.UsagePage,
                Some(c.LinkCollection),
                usage,
                &mut value,
                ppd,
                &report,
            )
        };
        if status == HIDP_STATUS_SUCCESS {
            while value.last() == Some(&0) {
                value.pop();
            }
            return value;
        }
        // Some Windows HID parser versions do not expose constant description fields.
        if let Some(s) = find_marker(&report) {
            return s;
        }
    }
    // Some sensor stacks omit constant fields from the value capabilities altogether.
    // Probe only report ids the descriptor itself lists, never guessed numbers.
    let ids: std::collections::BTreeSet<u8> = features.iter().map(|c| c.ReportID).collect();
    for id in ids {
        let mut report = vec![0u8; len];
        report[0] = id;
        if !unsafe { HidD_GetFeature(handle, report.as_mut_ptr() as *mut c_void, len as u32) } {
            continue;
        }
        if let Some(s) = find_marker(&report) {
            return s;
        }
    }
    Vec::new()
}

/// Lists the HID collections that are verified Android Head Trackers.
pub fn find_head_trackers() -> Vec<Candidate> {
    let mut out = Vec::new();
    unsafe {
        let guid = HidD_GetHidGuid();
        let Ok(set) = SetupDiGetClassDevsW(
            Some(&guid),
            PCWSTR::null(),
            None,
            DIGCF_DEVICEINTERFACE | DIGCF_PRESENT,
        ) else {
            return out;
        };
        let mut index = 0;
        loop {
            let mut iface = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(set, None, &guid, index, &mut iface).is_err() {
                break;
            }
            index += 1;
            let mut needed = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &iface, None, 0, Some(&mut needed), None);
            if needed < 8 {
                continue;
            }
            // The detail record is a size field followed by the path; keep it 8-byte aligned.
            let mut storage = vec![0u64; (needed as usize).div_ceil(8)];
            let detail = storage.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &iface, Some(detail), needed, None, None)
                .is_err()
            {
                continue;
            }
            let path_ptr = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
            let max = (needed as usize - 4) / 2;
            let raw = std::slice::from_raw_parts(path_ptr, max);
            let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
            let mut path: Vec<u16> = raw[..end].to_vec();
            path.push(0);

            let mut handle = open(&path, (GENERIC_READ | GENERIC_WRITE).0, false);
            if !handle.is_valid() {
                handle = open(&path, GENERIC_READ.0, false);
            }
            if !handle.is_valid() {
                handle = open(&path, 0, false);
            }
            if !handle.is_valid() {
                continue;
            }
            let mut ppd = PHIDP_PREPARSED_DATA::default();
            if !HidD_GetPreparsedData(handle.0, &mut ppd) {
                continue;
            }
            let ppd = Preparsed(ppd);
            let mut caps = HIDP_CAPS::default();
            if HidP_GetCaps(ppd.0, &mut caps) != HIDP_STATUS_SUCCESS {
                continue;
            }
            if caps.UsagePage != SENSOR_PAGE || caps.Usage != OTHER_CUSTOM {
                continue;
            }
            let features = value_caps(HidP_Feature, ppd.0, caps.NumberFeatureValueCaps);
            let desc = description(handle.0, ppd.0, &caps, &features);
            if !desc.starts_with(MARKER) {
                continue;
            }
            let mut buf = [0u16; 256];
            let product = if HidD_GetProductString(
                handle.0,
                buf.as_mut_ptr() as *mut c_void,
                (buf.len() * 2) as u32,
            ) {
                from_wide(&buf)
            } else {
                String::new()
            };
            out.push(Candidate { path, product });
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// Sets the report interval (about 10 ms), full power and report-all-events in one go,
/// grouped by report id, exactly as the Android Head Tracker protocol asks.
fn configure(
    handle: HANDLE,
    ppd: PHIDP_PREPARSED_DATA,
    caps: &HIDP_CAPS,
    values: &[HIDP_VALUE_CAPS],
    buttons: &[HIDP_BUTTON_CAPS],
) -> Result<(), String> {
    let len = caps.FeatureReportByteLength as usize;
    let mut reports: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    fn ensure(reports: &mut BTreeMap<u8, Vec<u8>>, id: u8, len: usize) -> &mut Vec<u8> {
        reports.entry(id).or_insert_with(|| {
            let mut v = vec![0u8; len.max(1)];
            v[0] = id;
            v
        })
    }
    for c in values {
        let usage = value_usage(c);
        if c.UsagePage != SENSOR_PAGE || usage != REPORT_INTERVAL {
            continue;
        }
        let report = ensure(&mut reports, c.ReportID, len);
        let low = c.PhysicalMin.min(c.PhysicalMax);
        let high = c.PhysicalMin.max(c.PhysicalMax);
        let scale = 10f64.powi(decode_unit_exponent(c.UnitsExp) as i32);
        let (supported_low, supported_high) = (low as f64 * scale, high as f64 * scale);
        let mut target_seconds = supported_low.max(0.010);
        if target_seconds > 0.020 || supported_high < 0.010 {
            target_seconds = supported_low;
        }
        let target =
            ((target_seconds / scale).round() as i64).clamp(low as i64, high as i64) as i32;
        let status = unsafe {
            HidP_SetScaledUsageValue(
                HidP_Feature,
                c.UsagePage,
                Some(c.LinkCollection),
                usage,
                target,
                ppd,
                report.as_mut_slice(),
            )
        };
        if status != HIDP_STATUS_SUCCESS {
            return Err(format!(
                "could not encode the report interval (0x{:08X})",
                status.0
            ));
        }
    }
    for (usage, label) in [
        (TRANSPORT_ACL, "ACL transport"),
        (POWER_FULL, "full power"),
        (REPORTING_ALL_EVENTS, "all-events reporting"),
    ] {
        let mut exposed = false;
        for b in buttons {
            let (min, max) = button_range(b);
            if b.UsagePage != SENSOR_PAGE || usage < min || usage > max {
                continue;
            }
            exposed = true;
            let report = ensure(&mut reports, b.ReportID, len);
            let mut u = usage;
            let mut count = 1u32;
            let status = unsafe {
                hidp_set_usages(
                    HidP_Feature,
                    b.UsagePage,
                    b.LinkCollection,
                    &mut u,
                    &mut count,
                    ppd,
                    report.as_mut_ptr(),
                    report.len() as u32,
                )
            };
            if status != HIDP_STATUS_SUCCESS {
                return Err(format!("could not encode {} (0x{:08X})", label, status.0));
            }
            break;
        }
        if !exposed && usage != TRANSPORT_ACL {
            return Err(format!("the sensor does not offer {}", label));
        }
    }
    if reports.is_empty() {
        return Err("the sensor offers no settings to write".into());
    }
    for (id, report) in reports.iter() {
        if !unsafe {
            HidD_SetFeature(
                handle,
                report.as_ptr() as *const c_void,
                report.len() as u32,
            )
        } {
            return Err(format!(
                "the sensor refused settings report {} (error {})",
                id,
                unsafe { GetLastError().0 }
            ));
        }
    }
    Ok(())
}

/// Opens the sensor, switches it on and reads it on a new thread until `stop` is set or
/// the device goes away. Each orientation reading is passed to `on_sample`.
pub fn connect<F>(
    candidate: &Candidate,
    stop: Arc<AtomicBool>,
    mut on_sample: F,
) -> Result<std::thread::JoinHandle<()>, String>
where
    F: FnMut(MotionSample) + Send + 'static,
{
    let handle = open(&candidate.path, (GENERIC_READ | GENERIC_WRITE).0, true);
    if !handle.is_valid() {
        return Err(format!(
            "could not open the head tracker (error {})",
            unsafe { GetLastError().0 }
        ));
    }
    let mut ppd = PHIDP_PREPARSED_DATA::default();
    if !unsafe { HidD_GetPreparsedData(handle.0, &mut ppd) } {
        return Err("could not read the head tracker's descriptor".into());
    }
    let ppd = Preparsed(ppd);
    let mut caps = HIDP_CAPS::default();
    if unsafe { HidP_GetCaps(ppd.0, &mut caps) } != HIDP_STATUS_SUCCESS {
        return Err("could not read the head tracker's capabilities".into());
    }
    let inputs = value_caps(HidP_Input, ppd.0, caps.NumberInputValueCaps);
    let features = value_caps(HidP_Feature, ppd.0, caps.NumberFeatureValueCaps);
    let buttons = button_caps(HidP_Feature, ppd.0, caps.NumberFeatureButtonCaps);
    configure(handle.0, ppd.0, &caps, &features, &buttons)?;

    let clock = Instant::now();
    let thread = std::thread::Builder::new()
        .name("head-tracker".into())
        .spawn(move || {
            let report_len = caps.InputReportByteLength as usize;
            let mut report = vec![0u8; report_len.max(1)];
            let mut packed = Vec::new();
            let mut values = Vec::new();
            let event = OwnedHandle(
                unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap_or_default(),
            );
            while !stop.load(Ordering::Relaxed) {
                let mut ov = OVERLAPPED {
                    hEvent: event.0,
                    ..Default::default()
                };
                unsafe {
                    let _ = ResetEvent(event.0);
                }
                let mut bytes = 0u32;
                let read =
                    unsafe { ReadFile(handle.0, Some(report.as_mut_slice()), None, Some(&mut ov)) };
                if let Err(e) = read {
                    if e.code() != ERROR_IO_PENDING.to_hresult() {
                        break;
                    }
                }
                let mut stopped = false;
                loop {
                    if stop.load(Ordering::Relaxed) {
                        stopped = true;
                        break;
                    }
                    let wait = unsafe { WaitForSingleObject(event.0, 100) };
                    if wait == WAIT_OBJECT_0 {
                        break;
                    }
                    if wait == WAIT_FAILED {
                        stopped = true;
                        break;
                    }
                }
                if stopped {
                    unsafe {
                        let _ = CancelIoEx(handle.0, Some(&ov));
                        let _ = GetOverlappedResult(handle.0, &ov, &mut bytes, true);
                    }
                    break;
                }
                if unsafe { GetOverlappedResult(handle.0, &ov, &mut bytes, false) }.is_err() {
                    break; // the headphones went away
                }
                let n = (bytes as usize).min(report.len());
                if n == 0 {
                    continue;
                }
                let data = &report[..n];
                let mut rotation = None;
                let mut gyro = Vec3::default();
                let mut got_gyro = false;
                for c in &inputs {
                    if c.ReportID != 0 && data[0] != c.ReportID {
                        continue;
                    }
                    if c.UsagePage != SENSOR_PAGE {
                        continue;
                    }
                    let usage = value_usage(c);
                    if usage == ROTATION
                        || usage == ANGULAR_VELOCITY
                        || usage == ANGULAR_VELOCITY_VECTOR
                    {
                        let bytes_count = (c.ReportCount as usize * c.BitSize as usize).div_ceil(8);
                        packed.clear();
                        packed.resize(bytes_count, 0u8);
                        let status = unsafe {
                            HidP_GetUsageValueArray(
                                HidP_Input,
                                c.UsagePage,
                                Some(c.LinkCollection),
                                usage,
                                &mut packed,
                                ppd.0,
                                data,
                            )
                        };
                        if status != HIDP_STATUS_SUCCESS {
                            continue;
                        }
                        decode_packed(&mut values, &packed, &field_of(c));
                        if values.len() < 3 {
                            continue;
                        }
                        let v = Vec3::new(values[0], values[1], values[2]);
                        if usage == ROTATION {
                            rotation = Some(v);
                        } else {
                            gyro = v;
                            got_gyro = true;
                        }
                    } else if (ANGULAR_VELOCITY_X..=ANGULAR_VELOCITY_Z).contains(&usage) {
                        let mut scaled = 0i32;
                        let value = if unsafe {
                            HidP_GetScaledUsageValue(
                                HidP_Input,
                                c.UsagePage,
                                Some(c.LinkCollection),
                                usage,
                                &mut scaled,
                                ppd.0,
                                data,
                            )
                        } == HIDP_STATUS_SUCCESS
                        {
                            Some(scaled as f64)
                        } else {
                            let mut raw = 0u32;
                            if unsafe {
                                HidP_GetUsageValue(
                                    HidP_Input,
                                    c.UsagePage,
                                    Some(c.LinkCollection),
                                    usage,
                                    &mut raw,
                                    ppd.0,
                                    data,
                                )
                            } == HIDP_STATUS_SUCCESS
                            {
                                let v = sign_extend(raw, c.BitSize, c.LogicalMin);
                                Some(descriptor_scale(
                                    v,
                                    c.LogicalMin,
                                    c.LogicalMax,
                                    c.PhysicalMin,
                                    c.PhysicalMax,
                                    decode_unit_exponent(c.UnitsExp),
                                ))
                            } else {
                                None
                            }
                        };
                        if let Some(v) = value {
                            gyro.set((usage - ANGULAR_VELOCITY_X) as usize, v);
                            got_gyro = true;
                        }
                    } else if usage == RESET_COUNTER {
                        // Not needed: the filter re-centres on request instead.
                    }
                }
                if let Some(rotation_vector) = rotation {
                    on_sample(MotionSample {
                        rotation_vector,
                        angular_velocity: if got_gyro { Some(gyro) } else { None },
                        received_at: clock.elapsed().as_secs_f64(),
                    });
                }
            }
            drop(ppd);
            drop(handle);
        })
        .map_err(|e| e.to_string())?;
    Ok(thread)
}
