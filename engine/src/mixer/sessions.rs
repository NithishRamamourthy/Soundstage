//! Windows audio sessions: listing every app's session on every active playback device,
//! reading its state, peak, volume and mute, and setting volume and mute.
//!
//! Documented Core Audio interfaces only: IAudioSessionManager2::GetSessionEnumerator on
//! each endpoint, IAudioSessionControl/IAudioSessionControl2 for the process id, display
//! name, icon, state and system-sounds flag, and ISimpleAudioVolume and
//! IAudioMeterInformation obtained from the session control by QueryInterface (the way
//! volume mixers reach another process's session). The process's executable comes from
//! QueryFullProcessImageNameW; only its file name is kept.
//!
//! New and ended sessions are found by rescanning (once a second while the mixer page is
//! open) rather than with IAudioSessionNotification callbacks: a rescan is simple, cannot
//! call into the engine on Windows' threads, and is cheap at this rate. See docs/app-mixer.md.

use super::model::SessionInfo;

/// Where the mixer reads and changes sessions: Windows' session interfaces (`Scanner`),
/// or a stand-in in tests.
pub trait Backend {
    /// Lists the sessions on every active playback device.
    fn scan(
        &mut self,
        capture_id: Option<&str>,
        headphones_id: Option<&str>,
        own_pid: u32,
    ) -> Vec<SessionInfo>;
    /// Re-reads state, peak, volume and mute of the sessions from the last scan.
    fn refresh(&self, sessions: &mut [SessionInfo]);
    fn set_volume(&self, key: &str, volume: f32) -> Result<(), String>;
    fn set_mute(&self, key: &str, mute: bool) -> Result<(), String>;
}

impl Backend for Scanner {
    fn scan(
        &mut self,
        capture_id: Option<&str>,
        headphones_id: Option<&str>,
        own_pid: u32,
    ) -> Vec<SessionInfo> {
        Scanner::scan(self, capture_id, headphones_id, own_pid)
    }
    fn refresh(&self, sessions: &mut [SessionInfo]) {
        Scanner::refresh(self, sessions)
    }
    fn set_volume(&self, key: &str, volume: f32) -> Result<(), String> {
        Scanner::set_volume(self, key, volume)
    }
    fn set_mute(&self, key: &str, mute: bool) -> Result<(), String> {
        Scanner::set_mute(self, key, mute)
    }
}

/// First Windows build with process loopback capture (Windows Server 2022; every
/// Windows 11 build is later).
pub const PROCESS_LOOPBACK_MIN_BUILD: u32 = 20348;

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::SessionInfo;
    use crate::mixer::model::{exe_stem, icon_name, session_key, DeviceRole, SessionState};
    use crate::wasapi::{self, Mta};
    use crate::win::{from_wide, OwnedHandle};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use windows::core::{w, Interface, PWSTR};
    use windows::Win32::Foundation::S_OK;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    struct Handles {
        control: IAudioSessionControl2,
        volume: Option<ISimpleAudioVolume>,
        meter: Option<IAudioMeterInformation>,
    }

    /// Holds the session objects of the last scan, so levels can be read and volumes set
    /// without enumerating again.
    pub struct Scanner {
        handles: HashMap<String, Mta<Handles>>,
        exe_cache: HashMap<u32, String>,
    }

    /// Reads and frees a string Windows allocated for us.
    unsafe fn take_string(p: PWSTR) -> String {
        if p.is_null() {
            return String::new();
        }
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }

    /// The executable's file name (no folders, no ".exe"), or empty if the process cannot
    /// be opened (it ended, or it belongs to a more privileged account).
    fn exe_of(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return String::new();
            };
            let h = OwnedHandle(h);
            let mut buf = [0u16; 1024];
            let mut size = buf.len() as u32;
            if QueryFullProcessImageNameW(
                h.0,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            )
            .is_err()
            {
                return String::new();
            }
            exe_stem(&String::from_utf16_lossy(
                &buf[..(size as usize).min(buf.len())],
            ))
        }
    }

    impl Scanner {
        pub fn new() -> Scanner {
            Scanner {
                handles: HashMap::new(),
                exe_cache: HashMap::new(),
            }
        }

        /// Lists the sessions on every active playback device. Devices or sessions that
        /// fail to answer are skipped (and logged by the caller through the count).
        pub fn scan(
            &mut self,
            capture_id: Option<&str>,
            headphones_id: Option<&str>,
            own_pid: u32,
        ) -> Vec<SessionInfo> {
            let mut out = Vec::new();
            let mut handles = HashMap::new();
            let mut seen_pids: Vec<u32> = Vec::new();
            let Ok(endpoints) = wasapi::render_endpoints() else {
                self.handles.clear();
                return out;
            };
            for ep in endpoints {
                let role = if Some(ep.id.as_str()) == capture_id {
                    DeviceRole::Capture
                } else if Some(ep.id.as_str()) == headphones_id {
                    DeviceRole::Headphones
                } else {
                    DeviceRole::Other
                };
                unsafe {
                    let Ok(manager) = ep
                        .device
                        .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                    else {
                        continue;
                    };
                    let Ok(list) = manager.GetSessionEnumerator() else {
                        continue;
                    };
                    let count = list.GetCount().unwrap_or(0);
                    for i in 0..count {
                        let Ok(control) = list.GetSession(i) else {
                            continue;
                        };
                        let Ok(c2) = control.cast::<IAudioSessionControl2>() else {
                            continue;
                        };
                        let Ok(instance) =
                            c2.GetSessionInstanceIdentifier().map(|p| take_string(p))
                        else {
                            continue;
                        };
                        let pid = c2.GetProcessId().unwrap_or(0);
                        let system = c2.IsSystemSoundsSession() == S_OK;
                        let state = c2
                            .GetState()
                            .map(|s| SessionState::from_raw(s.0))
                            .unwrap_or(SessionState::Inactive);
                        let display = c2
                            .GetDisplayName()
                            .map(|p| take_string(p))
                            .unwrap_or_default();
                        let icon = c2
                            .GetIconPath()
                            .map(|p| take_string(p))
                            .ok()
                            .and_then(|p| icon_name(&p));
                        if !seen_pids.contains(&pid) {
                            seen_pids.push(pid);
                        }
                        let exe = match self.exe_cache.get(&pid) {
                            Some(e) => e.clone(),
                            None => {
                                let e = exe_of(pid);
                                self.exe_cache.insert(pid, e.clone());
                                e
                            }
                        };
                        let volume = c2.cast::<ISimpleAudioVolume>().ok();
                        let meter = c2.cast::<IAudioMeterInformation>().ok();
                        let key = session_key(&instance);
                        let mut info = SessionInfo {
                            key: key.clone(),
                            pid,
                            exe,
                            display_name: display,
                            icon,
                            state,
                            peak: None,
                            volume: None,
                            muted: None,
                            device_id: ep.id.clone(),
                            device_name: ep.name.clone(),
                            role,
                            system,
                            own: pid != 0 && pid == own_pid,
                        };
                        let h = Handles {
                            control: c2,
                            volume,
                            meter,
                        };
                        read_levels(&h, &mut info);
                        handles.insert(key, Mta(h));
                        out.push(info);
                    }
                }
            }
            // Process ids are reused: forget names of processes that no longer have audio.
            self.exe_cache.retain(|pid, _| seen_pids.contains(pid));
            self.handles = handles;
            out
        }

        /// Re-reads state, peak, volume and mute of the sessions from the last scan.
        pub fn refresh(&self, sessions: &mut [SessionInfo]) {
            for s in sessions.iter_mut() {
                if let Some(h) = self.handles.get(&s.key) {
                    unsafe {
                        if let Ok(st) = h.0.control.GetState() {
                            s.state = SessionState::from_raw(st.0);
                        }
                    }
                    read_levels(&h.0, s);
                }
            }
        }

        pub fn set_volume(&self, key: &str, volume: f32) -> Result<(), String> {
            let h = self
                .handles
                .get(key)
                .ok_or("that audio session has ended")?;
            let v =
                h.0.volume
                    .as_ref()
                    .ok_or("that audio session has no volume control")?;
            unsafe { v.SetMasterVolume(volume.clamp(0.0, 1.0), std::ptr::null()) }
                .map_err(|e| format!("Windows refused the volume change ({})", e.message()))
        }

        pub fn set_mute(&self, key: &str, mute: bool) -> Result<(), String> {
            let h = self
                .handles
                .get(key)
                .ok_or("that audio session has ended")?;
            let v =
                h.0.volume
                    .as_ref()
                    .ok_or("that audio session has no mute control")?;
            unsafe { v.SetMute(mute, std::ptr::null()) }
                .map_err(|e| format!("Windows refused to change the mute ({})", e.message()))
        }
    }

    fn read_levels(h: &Handles, s: &mut SessionInfo) {
        unsafe {
            s.peak = h
                .meter
                .as_ref()
                .and_then(|m| m.GetPeakValue().ok())
                .filter(|p| p.is_finite())
                .map(|p| p.clamp(0.0, 1.0));
            if let Some(v) = &h.volume {
                s.volume = v.GetMasterVolume().ok().filter(|p| p.is_finite());
                s.muted = v.GetMute().ok().map(|b| b.as_bool());
            }
        }
    }

    /// Windows' build number, from the registry value Windows itself keeps it in.
    pub fn windows_build() -> Option<u32> {
        let mut buf = [0u16; 32];
        let mut size = (buf.len() * 2) as u32;
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
                w!("CurrentBuildNumber"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut c_void),
                Some(&mut size),
            )
        };
        if r.0 != 0 {
            return None;
        }
        from_wide(&buf).trim().parse().ok()
    }
}

#[cfg(not(windows))]
pub use stub::*;

#[cfg(not(windows))]
mod stub {
    use super::SessionInfo;

    /// Without Windows there are no audio sessions to list.
    pub struct Scanner;

    impl Scanner {
        pub fn new() -> Scanner {
            Scanner
        }
        pub fn scan(
            &mut self,
            _capture_id: Option<&str>,
            _headphones_id: Option<&str>,
            _own_pid: u32,
        ) -> Vec<SessionInfo> {
            Vec::new()
        }
        pub fn refresh(&self, _sessions: &mut [SessionInfo]) {}
        pub fn set_volume(&self, _key: &str, _volume: f32) -> Result<(), String> {
            Err("audio sessions can only be controlled on Windows".into())
        }
        pub fn set_mute(&self, _key: &str, _mute: bool) -> Result<(), String> {
            Err("audio sessions can only be controlled on Windows".into())
        }
    }

    pub fn windows_build() -> Option<u32> {
        None
    }
}

/// Whether this PC can capture one app on its own, and if not, why (for the window).
pub fn process_loopback_support(build: Option<u32>, windows: bool) -> Result<(), String> {
    if !windows {
        return Err("Capturing one app on its own works only on Windows.".into());
    }
    match build {
        Some(b) if b >= PROCESS_LOOPBACK_MIN_BUILD => Ok(()),
        Some(b) => Err(format!(
            "Capturing one app on its own needs Windows 11 or Windows Server 2022 (build {} or later); this PC runs build {}.",
            PROCESS_LOOPBACK_MIN_BUILD, b
        )),
        None => Err("Windows did not report its build number, so capturing one app on its own stays off.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_loopback_needs_build_20348() {
        assert!(process_loopback_support(Some(22631), true).is_ok());
        assert!(process_loopback_support(Some(20348), true).is_ok());
        let e = process_loopback_support(Some(19045), true).unwrap_err();
        assert!(e.contains("19045") && e.contains("20348"));
        assert!(process_loopback_support(None, true).is_err());
        assert!(process_loopback_support(Some(22631), false)
            .unwrap_err()
            .contains("only on Windows"));
    }
}
