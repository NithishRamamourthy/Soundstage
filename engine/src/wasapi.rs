//! Windows audio (WASAPI): listing playback devices, capturing one in loopback mode,
//! playing to another, and switching the Windows default device.

/// A playback device as the app lists it.
#[derive(Clone, Debug, Default)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub channels: usize,
    pub sample_rate: u32,
    /// Channel mask of the format the device is set to now.
    pub channel_mask: u32,
    /// The most channels the driver accepts (8, 6 or 2; 0 if unknown).
    pub max_channels: usize,
}

/// "Stereo", "5.1 surround", "7.1 surround" or "N channels".
pub fn layout_name(channels: usize) -> String {
    match channels {
        1 => "Mono".into(),
        2 => "Stereo".into(),
        6 => "5.1 surround".into(),
        8 => "7.1 surround".into(),
        n => format!("{} channels", n),
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WaveFormat {
    pub channels: usize,
    pub sample_rate: u32,
    pub bits: u16,
    pub channel_mask: u32,
    pub is_float: bool,
}

impl std::fmt::Display for WaveFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ch, {} Hz, {}-bit {}, mask 0x{:X}",
            self.channels,
            self.sample_rate,
            self.bits,
            if self.is_float { "float" } else { "pcm" },
            self.channel_mask
        )
    }
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::{DeviceInfo, WaveFormat};
    use crate::win::wide;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use windows::core::{Interface, GUID, HRESULT, PCWSTR};
    use windows::Win32::Foundation::{HANDLE, PROPERTYKEY};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};
    use windows::Win32::System::Variant::{VT_LPWSTR, VT_UI4};

    /// Lets a COM object move to another thread. Every thread in this engine joins the
    /// multithreaded apartment, where that is allowed.
    pub struct Mta<T>(pub T);
    unsafe impl<T> Send for Mta<T> {}
    unsafe impl<T> Sync for Mta<T> {}

    /// Joins the calling thread to the multithreaded COM apartment.
    pub fn com_init() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    pub fn timer_resolution(on: bool) {
        unsafe {
            if on {
                timeBeginPeriod(1);
            } else {
                timeEndPeriod(1);
            }
        }
    }

    const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
    const PKEY_PHYSICAL_SPEAKERS: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), pid: 3 };
    const FLOAT_SUBFORMAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    const PCM_SUBFORMAT: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

    pub struct Endpoint {
        pub id: String,
        pub name: String,
        pub device: IMMDevice,
    }

    fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
    }

    fn device_id(dev: &IMMDevice) -> String {
        unsafe {
            match dev.GetId() {
                Ok(p) => {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const c_void));
                    s
                }
                Err(_) => String::new(),
            }
        }
    }

    fn friendly_name(dev: &IMMDevice) -> String {
        unsafe {
            let Ok(store) = dev.OpenPropertyStore(STGM_READ) else { return "(unknown)".into() };
            let Ok(mut pv) = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) else { return "(unknown)".into() };
            let inner = &pv.Anonymous.Anonymous;
            let name = if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
                inner.Anonymous.pwszVal.to_string().unwrap_or_default()
            } else {
                "(unknown)".into()
            };
            let _ = PropVariantClear(&mut pv);
            name
        }
    }

    pub fn render_endpoints() -> Result<Vec<Endpoint>, String> {
        unsafe {
            let en = enumerator().map_err(|e| format!("Windows audio is not available ({})", e.message()))?;
            let col = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).map_err(|e| e.message().to_string())?;
            let count = col.GetCount().unwrap_or(0);
            let mut list = Vec::new();
            for i in 0..count {
                let Ok(dev) = col.Item(i) else { continue };
                list.push(Endpoint { id: device_id(&dev), name: friendly_name(&dev), device: dev });
            }
            Ok(list)
        }
    }

    fn parse_format(p: *const WAVEFORMATEX) -> WaveFormat {
        unsafe {
            let f = std::ptr::read_unaligned(p);
            let mut w = WaveFormat {
                channels: f.nChannels as usize,
                sample_rate: f.nSamplesPerSec,
                bits: f.wBitsPerSample,
                channel_mask: 0,
                is_float: f.wFormatTag == 3,
            };
            if f.wFormatTag == 0xFFFE && f.cbSize >= 22 {
                let ext = std::ptr::read_unaligned(p as *const WAVEFORMATEXTENSIBLE);
                w.channel_mask = ext.dwChannelMask;
                let sub = ext.SubFormat;
                w.is_float = sub == FLOAT_SUBFORMAT;
            }
            w
        }
    }

    pub fn activate(ep: &Endpoint) -> Result<IAudioClient, String> {
        unsafe { ep.device.Activate::<IAudioClient>(CLSCTX_ALL, None) }.map_err(|e| format!("Could not open {} ({})", ep.name, e.message()))
    }

    pub fn mix_format(ep: &Endpoint) -> Result<WaveFormat, String> {
        let c = activate(ep)?;
        unsafe {
            let p = c.GetMixFormat().map_err(|e| e.message().to_string())?;
            let f = parse_format(p);
            CoTaskMemFree(Some(p as *const c_void));
            Ok(f)
        }
    }

    /// Initializes a shared-mode stream in the device's own mix format. With an event,
    /// Windows signals it each time audio is ready.
    pub fn init_shared(client: &IAudioClient, loopback: bool, buffer_hns: i64, event: Option<HANDLE>) -> Result<WaveFormat, String> {
        unsafe {
            let p = client.GetMixFormat().map_err(|e| format!("GetMixFormat failed ({})", e.message()))?;
            let fmt = parse_format(p);
            let mut flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
            if event.is_some() {
                flags |= AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            }
            let result = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, buffer_hns, 0, p, None);
            CoTaskMemFree(Some(p as *const c_void));
            result.map_err(|e| format!("The device would not start ({})", e.message()))?;
            if let Some(h) = event {
                client.SetEventHandle(h).map_err(|e| format!("SetEventHandle failed ({})", e.message()))?;
            }
            Ok(fmt)
        }
    }

    fn supports(client: &IAudioClient, channels: u16, mask: u32, rate: u32, bits: u16) -> bool {
        let block = channels * bits / 8;
        let fmt = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xFFFE,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * block as u32,
                nBlockAlign: block,
                wBitsPerSample: bits,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: bits },
            dwChannelMask: mask,
            SubFormat: PCM_SUBFORMAT,
        };
        // Exclusive mode gives an exact yes or no.
        unsafe { client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &fmt as *const _ as *const WAVEFORMATEX, None) == HRESULT(0) }
    }

    /// The most channels (8, 6 or 2) the driver accepts: what the device could be set to,
    /// not what it is set to now.
    pub fn max_channels(ep: &Endpoint) -> usize {
        let Ok(c) = activate(ep) else { return 0 };
        for (count, mask) in [(8u16, 0x63Fu32), (6, 0x3F)] {
            for rate in [48000u32, 44100, 96000] {
                for bits in [16u16, 24, 32] {
                    if supports(&c, count, mask, rate, bits) {
                        return count as usize;
                    }
                }
            }
        }
        2
    }

    /// Channel mask of the speakers the driver says the device has (0 if unknown).
    #[allow(dead_code)]
    pub fn physical_speakers(ep: &Endpoint) -> u32 {
        unsafe {
            let Ok(store) = ep.device.OpenPropertyStore(STGM_READ) else { return 0 };
            let Ok(mut pv) = store.GetValue(&PKEY_PHYSICAL_SPEAKERS) else { return 0 };
            let inner = &pv.Anonymous.Anonymous;
            let mask = if inner.vt == VT_UI4 { inner.Anonymous.ulVal } else { 0 };
            let _ = PropVariantClear(&mut pv);
            mask
        }
    }

    /// Lists playback devices. Asking a driver which formats it accepts is slow, so pass a
    /// cache (endpoint id to channel count) to ask each device only once.
    pub fn list_outputs(cache: &mut HashMap<String, usize>) -> Vec<DeviceInfo> {
        let mut out = Vec::new();
        let Ok(list) = render_endpoints() else { return out };
        for ep in list {
            let mut info = DeviceInfo { id: ep.id.clone(), name: ep.name.clone(), ..Default::default() };
            if let Ok(f) = mix_format(&ep) {
                info.channels = f.channels;
                info.sample_rate = f.sample_rate;
                info.channel_mask = f.channel_mask;
                info.max_channels = match cache.get(&ep.id) {
                    Some(&m) if m > 0 => m,
                    _ => {
                        let m = max_channels(&ep);
                        if m > 0 {
                            cache.insert(ep.id.clone(), m);
                        }
                        m
                    }
                };
            }
            out.push(info);
        }
        out
    }

    /// Id of the device Windows currently plays to.
    pub fn default_render_id() -> Option<String> {
        unsafe {
            let en = enumerator().ok()?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
            let id = device_id(&dev);
            if id.is_empty() {
                None
            } else {
                Some(id)
            }
        }
    }

    // Windows has no documented way to change the default playback device; this is the
    // interface the Sound control panel itself uses. SetDefaultEndpoint is the 14th entry
    // of its table (IUnknown's three, then ten others).
    const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    type SetDefaultEndpointFn = unsafe extern "system" fn(this: *mut c_void, id: PCWSTR, role: ERole) -> HRESULT;

    /// Makes a device the Windows default for media and system sounds (calls keep their
    /// own communications device). False if Windows refused.
    pub fn set_default_render(id: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        unsafe {
            let Ok(unknown) = CoCreateInstance::<_, windows::core::IUnknown>(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) else {
                return false;
            };
            let mut config: *mut c_void = std::ptr::null_mut();
            if unknown.query(&IID_IPOLICY_CONFIG, &mut config).is_err() || config.is_null() {
                return false;
            }
            let config = windows::core::IUnknown::from_raw(config);
            let raw = config.as_raw();
            let vtable = *(raw as *const *const usize);
            let set: SetDefaultEndpointFn = std::mem::transmute(*vtable.add(13));
            let w = wide(id);
            let a = set(raw, PCWSTR(w.as_ptr()), eConsole);
            let b = set(raw, PCWSTR(w.as_ptr()), eMultimedia);
            a.is_ok() && b.is_ok()
        }
    }

    /// Asks the Multimedia Class Scheduler to run this thread as a "Pro Audio" thread, so
    /// other work on the PC cannot starve it. Drop the result to undo.
    pub struct ProAudio(Option<HANDLE>);

    impl ProAudio {
        pub fn enter() -> ProAudio {
            let mut index = 0u32;
            let name = wide("Pro Audio");
            let h = unsafe { AvSetMmThreadCharacteristicsW(PCWSTR(name.as_ptr()), &mut index) }.ok();
            ProAudio(h)
        }
    }

    impl Drop for ProAudio {
        fn drop(&mut self) {
            if let Some(h) = self.0 {
                unsafe {
                    let _ = AvRevertMmThreadCharacteristics(h);
                }
            }
        }
    }

    pub fn render_client(c: &IAudioClient) -> Result<IAudioRenderClient, String> {
        unsafe { c.GetService::<IAudioRenderClient>() }.map_err(|e| format!("GetService(render) failed ({})", e.message()))
    }

    pub fn capture_client(c: &IAudioClient) -> Result<IAudioCaptureClient, String> {
        unsafe { c.GetService::<IAudioCaptureClient>() }.map_err(|e| format!("GetService(capture) failed ({})", e.message()))
    }

    pub const BUFFERFLAGS_SILENT: u32 = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;

    #[allow(dead_code)]
    fn _assert_interface<T: Interface>() {}
}

#[cfg(not(windows))]
mod stub {
    use super::DeviceInfo;
    use std::collections::HashMap;
    pub fn list_outputs(_cache: &mut HashMap<String, usize>) -> Vec<DeviceInfo> {
        Vec::new()
    }
    pub fn default_render_id() -> Option<String> {
        None
    }
    pub fn set_default_render(_id: &str) -> bool {
        false
    }
    pub fn com_init() {}
}

#[cfg(not(windows))]
pub use stub::*;
