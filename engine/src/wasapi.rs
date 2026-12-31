//! Windows audio (WASAPI): listing playback devices, capturing one in loopback mode,
//! playing to another, and switching the Windows default device.

use crate::pcm::SampleFormat;

/// What a playback device is, as far as Windows (or a virtual device's name) tells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceKind {
    Headphones,
    Headset,
    Speakers,
    Virtual,
    #[default]
    Other,
}

impl DeviceKind {
    /// From the device's name and its PKEY_AudioEndpoint_FormFactor (None if not reported).
    pub fn of(name: &str, form_factor: Option<u32>) -> DeviceKind {
        if looks_virtual_name(name) {
            return DeviceKind::Virtual;
        }
        match form_factor {
            Some(1) => DeviceKind::Speakers,
            Some(3) => DeviceKind::Headphones,
            Some(5) => DeviceKind::Headset,
            _ => DeviceKind::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DeviceKind::Headphones => "headphones",
            DeviceKind::Headset => "headset",
            DeviceKind::Speakers => "speakers",
            DeviceKind::Virtual => "virtual",
            DeviceKind::Other => "other",
        }
    }
}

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
    pub kind: DeviceKind,
}

/// Names that mark a virtual playback device (nothing plays it out loud by itself). A guess
/// from the name only: Windows does not say whether a device is virtual.
pub const VIRTUAL_NAMES: [&str; 4] = [
    "Steam Streaming Speakers",
    "Virtual Audio Driver",
    "Voicemeeter",
    "Virtual",
];

/// True when the device's name looks like one of `VIRTUAL_NAMES` (any case).
pub fn looks_virtual_name(name: &str) -> bool {
    let n = name.to_lowercase();
    VIRTUAL_NAMES.iter().any(|v| n.contains(&v.to_lowercase()))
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

/// A Windows audio call that failed: Windows' error code (when there was one) and a
/// sentence for the log. The engine turns it into a `Fault` once it knows which device
/// it concerned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioError {
    pub hresult: Option<i32>,
    /// Set when the engine itself knows the reason better than the code says.
    pub reason: Option<crate::fault::FaultReason>,
    pub message: String,
}

impl AudioError {
    pub fn msg(message: impl Into<String>) -> AudioError {
        AudioError {
            hresult: None,
            reason: None,
            message: message.into(),
        }
    }

    pub fn fault(&self, side: crate::fault::Side) -> crate::fault::Fault {
        use crate::fault::{Fault, FaultReason};
        let mut f = match (self.reason, self.hresult) {
            (Some(r), _) => Fault::of(r, side),
            (None, Some(code)) => Fault::from_hresult(code, side, &self.message),
            (None, None) => Fault::new(FaultReason::Other, side, self.message.clone()),
        };
        f.hresult = self.hresult;
        if f.reason == FaultReason::UnsupportedFormat && !self.message.is_empty() {
            f.message = format!("{} ({})", f.message, self.message);
        }
        f
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaveFormat {
    pub channels: usize,
    pub sample_rate: u32,
    /// Container size of one sample in bits.
    pub bits: u16,
    /// Bits that carry the signal (24 in a 32-bit container, say); equal to `bits` when
    /// the format does not say.
    pub valid_bits: u16,
    /// Bytes per frame (all channels).
    pub block_align: u16,
    pub channel_mask: u32,
    pub is_float: bool,
}

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// The part every KSDATAFORMAT_SUBTYPE_* GUID shares after its first four bytes
/// (xxxxxxxx-0000-0010-8000-00aa00389b71), in memory order.
const SUBTYPE_TAIL: [u8; 12] = [
    0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

impl WaveFormat {
    /// Reads a WAVEFORMATEX, or a WAVEFORMATEXTENSIBLE when the tag says so, from its raw
    /// bytes (little-endian, as Windows lays it out). Formats that are neither integer PCM
    /// nor IEEE float are refused.
    pub fn parse(b: &[u8]) -> Result<WaveFormat, String> {
        if b.len() < 16 {
            return Err("format record too short".into());
        }
        let tag = u16_at(b, 0);
        let mut f = WaveFormat {
            channels: u16_at(b, 2) as usize,
            sample_rate: u32_at(b, 4),
            block_align: u16_at(b, 12),
            bits: u16_at(b, 14),
            ..Default::default()
        };
        f.valid_bits = f.bits;
        match tag {
            WAVE_FORMAT_PCM => {}
            WAVE_FORMAT_IEEE_FLOAT => f.is_float = true,
            WAVE_FORMAT_EXTENSIBLE => {
                let cb = if b.len() >= 18 {
                    u16_at(b, 16) as usize
                } else {
                    0
                };
                if cb < 22 || b.len() < 40 {
                    return Err("extensible format record too short".into());
                }
                let valid = u16_at(b, 18);
                if valid != 0 {
                    f.valid_bits = valid;
                }
                f.channel_mask = u32_at(b, 20);
                if b[28..40] != SUBTYPE_TAIL {
                    return Err("unsupported sub-format (not PCM or float)".into());
                }
                match u32_at(b, 24) {
                    1 => {}
                    3 => f.is_float = true,
                    other => return Err(format!("unsupported sub-format {:#x}", other)),
                }
            }
            other => return Err(format!("unsupported format tag {:#x}", other)),
        }
        if f.channels == 0 || f.sample_rate == 0 || f.bits == 0 {
            return Err("format has no channels, rate or sample size".into());
        }
        if f.block_align as usize != f.channels * f.bits as usize / 8 {
            return Err(format!(
                "frame size {} does not match {} channels of {} bits",
                f.block_align, f.channels, f.bits
            ));
        }
        Ok(f)
    }

    /// How one sample is encoded, if the engine can convert it.
    pub fn sample_format(&self) -> Option<SampleFormat> {
        SampleFormat::from_wave(self.bits, self.valid_bits, self.is_float)
    }

    /// The raw bytes of this format as a WAVEFORMATEXTENSIBLE (for tests and for asking
    /// Windows about it).
    #[allow(dead_code)]
    pub fn to_extensible_bytes(self) -> [u8; 40] {
        let mut b = [0u8; 40];
        b[0..2].copy_from_slice(&WAVE_FORMAT_EXTENSIBLE.to_le_bytes());
        b[2..4].copy_from_slice(&(self.channels as u16).to_le_bytes());
        b[4..8].copy_from_slice(&self.sample_rate.to_le_bytes());
        b[8..12].copy_from_slice(&(self.sample_rate * self.block_align as u32).to_le_bytes());
        b[12..14].copy_from_slice(&self.block_align.to_le_bytes());
        b[14..16].copy_from_slice(&self.bits.to_le_bytes());
        b[16..18].copy_from_slice(&22u16.to_le_bytes());
        b[18..20].copy_from_slice(&self.valid_bits.to_le_bytes());
        b[20..24].copy_from_slice(&self.channel_mask.to_le_bytes());
        b[24..28].copy_from_slice(&(if self.is_float { 3u32 } else { 1 }).to_le_bytes());
        b[28..40].copy_from_slice(&SUBTYPE_TAIL);
        b
    }
}

impl std::fmt::Display for WaveFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.sample_format() {
            Some(s) => s.name().to_string(),
            None => format!(
                "{}-bit {} (unsupported)",
                self.bits,
                if self.is_float { "float" } else { "pcm" }
            ),
        };
        write!(
            f,
            "{} ch, {} Hz, {}, mask 0x{:X}",
            self.channels, self.sample_rate, kind, self.channel_mask
        )
    }
}

#[cfg(desktop)]
pub use imp::*;

#[cfg(desktop)]
mod imp {
    use super::{AudioError, DeviceInfo, DeviceKind, WaveFormat};
    use crate::win::wide;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use windows::core::{Interface, GUID, HRESULT, PCWSTR};
    use windows::Win32::Foundation::{HANDLE, PROPERTYKEY};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
    };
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

    const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    const PKEY_PHYSICAL_SPEAKERS: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e),
        pid: 3,
    };
    const PKEY_FORM_FACTOR: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e),
        pid: 0,
    };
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
            let Ok(store) = dev.OpenPropertyStore(STGM_READ) else {
                return "(unknown)".into();
            };
            let Ok(mut pv) = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) else {
                return "(unknown)".into();
            };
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

    pub fn render_endpoints() -> Result<Vec<Endpoint>, AudioError> {
        unsafe {
            let en = enumerator().map_err(|e| AudioError {
                reason: Some(crate::fault::FaultReason::AudioUnavailable),
                ..werr("Windows audio is not available", e)
            })?;
            let col = en
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
                .map_err(|e| werr("Could not list playback devices", e))?;
            let count = col.GetCount().unwrap_or(0);
            let mut list = Vec::new();
            for i in 0..count {
                let Ok(dev) = col.Item(i) else { continue };
                list.push(Endpoint {
                    id: device_id(&dev),
                    name: friendly_name(&dev),
                    device: dev,
                });
            }
            Ok(list)
        }
    }

    fn werr(context: &str, e: windows::core::Error) -> AudioError {
        AudioError {
            hresult: Some(e.code().0),
            reason: None,
            message: format!("{} ({})", context, e.message()),
        }
    }

    /// Reads the format Windows handed over, by its size as the record itself states.
    fn parse_format(p: *const WAVEFORMATEX) -> Result<WaveFormat, AudioError> {
        if p.is_null() {
            return Err(AudioError::msg("Windows returned no format"));
        }
        unsafe {
            let head = std::ptr::read_unaligned(p);
            let extra = if head.wFormatTag == 0xFFFE {
                (head.cbSize as usize).min(22)
            } else {
                0
            };
            let bytes = std::slice::from_raw_parts(p as *const u8, 18 + extra);
            WaveFormat::parse(bytes).map_err(|e| AudioError {
                hresult: None,
                reason: Some(crate::fault::FaultReason::UnsupportedFormat),
                message: e,
            })
        }
    }

    pub fn activate(ep: &Endpoint) -> Result<IAudioClient, AudioError> {
        unsafe { ep.device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
            .map_err(|e| werr(&format!("Could not open {}", ep.name), e))
    }

    pub fn mix_format(ep: &Endpoint) -> Result<WaveFormat, AudioError> {
        let c = activate(ep)?;
        unsafe {
            let p = c
                .GetMixFormat()
                .map_err(|e| werr("GetMixFormat failed", e))?;
            let f = parse_format(p);
            CoTaskMemFree(Some(p as *const c_void));
            f
        }
    }

    /// Initializes a shared-mode stream in the device's own mix format. With an event,
    /// Windows signals it each time audio is ready. Formats the engine cannot convert are
    /// refused before the stream is opened.
    pub fn init_shared(
        client: &IAudioClient,
        loopback: bool,
        buffer_hns: i64,
        event: Option<HANDLE>,
    ) -> Result<WaveFormat, AudioError> {
        unsafe {
            let p = client
                .GetMixFormat()
                .map_err(|e| werr("GetMixFormat failed", e))?;
            let fmt = match parse_format(p) {
                Ok(f) if f.sample_format().is_some() => f,
                Ok(f) => {
                    CoTaskMemFree(Some(p as *const c_void));
                    return Err(AudioError {
                        hresult: None,
                        reason: Some(crate::fault::FaultReason::UnsupportedFormat),
                        message: f.to_string(),
                    });
                }
                Err(e) => {
                    CoTaskMemFree(Some(p as *const c_void));
                    return Err(e);
                }
            };
            let mut flags = if loopback {
                AUDCLNT_STREAMFLAGS_LOOPBACK
            } else {
                0
            };
            if event.is_some() {
                flags |= AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            }
            let result = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, buffer_hns, 0, p, None);
            CoTaskMemFree(Some(p as *const c_void));
            result.map_err(|e| werr("The device would not start", e))?;
            if let Some(h) = event {
                client
                    .SetEventHandle(h)
                    .map_err(|e| werr("SetEventHandle failed", e))?;
            }
            Ok(fmt)
        }
    }

    /// The stream's buffer size in frames: the most one capture packet can hold.
    pub fn buffer_frames(client: &IAudioClient) -> Result<usize, AudioError> {
        unsafe { client.GetBufferSize() }
            .map(|n| n as usize)
            .map_err(|e| werr("GetBufferSize failed", e))
    }

    fn device_by_id(id: &str) -> Option<IMMDevice> {
        unsafe {
            let en = enumerator().ok()?;
            let w = wide(id);
            en.GetDevice(PCWSTR(w.as_ptr())).ok()
        }
    }

    /// A device's state, whether or not it is active (None if Windows has never heard of
    /// it).
    pub fn device_state(id: &str) -> Option<crate::devices::DeviceState> {
        let dev = device_by_id(id)?;
        unsafe {
            dev.GetState()
                .ok()
                .map(|s| crate::devices::DeviceState::from_raw(s.0))
        }
    }

    /// A device's name, whether or not it is active.
    pub fn device_name(id: &str) -> Option<String> {
        device_by_id(id).map(|d| friendly_name(&d))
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
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: bits,
            },
            dwChannelMask: mask,
            SubFormat: PCM_SUBFORMAT,
        };
        // Exclusive mode gives an exact yes or no.
        unsafe {
            client.IsFormatSupported(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                &fmt as *const _ as *const WAVEFORMATEX,
                None,
            ) == HRESULT(0)
        }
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
        u32_property(&ep.device, &PKEY_PHYSICAL_SPEAKERS).unwrap_or(0)
    }

    fn u32_property(dev: &IMMDevice, key: &PROPERTYKEY) -> Option<u32> {
        unsafe {
            let store = dev.OpenPropertyStore(STGM_READ).ok()?;
            let mut pv = store.GetValue(key).ok()?;
            let inner = &pv.Anonymous.Anonymous;
            let value = (inner.vt == VT_UI4).then(|| inner.Anonymous.ulVal);
            let _ = PropVariantClear(&mut pv);
            value
        }
    }

    /// Lists playback devices. Asking a driver which formats it accepts is slow, so pass a
    /// cache (endpoint id to channel count) to ask each device only once.
    pub fn list_outputs(cache: &mut HashMap<String, usize>) -> Vec<DeviceInfo> {
        let mut out = Vec::new();
        let Ok(list) = render_endpoints() else {
            return out;
        };
        for ep in list {
            let mut info = DeviceInfo {
                id: ep.id.clone(),
                name: ep.name.clone(),
                kind: DeviceKind::of(&ep.name, u32_property(&ep.device, &PKEY_FORM_FACTOR)),
                ..Default::default()
            };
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
    const CLSID_POLICY_CONFIG_CLIENT: GUID =
        GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    type SetDefaultEndpointFn =
        unsafe extern "system" fn(this: *mut c_void, id: PCWSTR, role: ERole) -> HRESULT;

    /// Makes a device the Windows default for media and system sounds (calls keep their
    /// own communications device). False if Windows refused.
    pub fn set_default_render(id: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        unsafe {
            let Ok(unknown) = CoCreateInstance::<_, windows::core::IUnknown>(
                &CLSID_POLICY_CONFIG_CLIENT,
                None,
                CLSCTX_ALL,
            ) else {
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
            let h =
                unsafe { AvSetMmThreadCharacteristicsW(PCWSTR(name.as_ptr()), &mut index) }.ok();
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

    pub fn render_client(c: &IAudioClient) -> Result<IAudioRenderClient, AudioError> {
        unsafe { c.GetService::<IAudioRenderClient>() }
            .map_err(|e| werr("GetService(render) failed", e))
    }

    pub fn capture_client(c: &IAudioClient) -> Result<IAudioCaptureClient, AudioError> {
        unsafe { c.GetService::<IAudioCaptureClient>() }
            .map_err(|e| werr("GetService(capture) failed", e))
    }

    pub const BUFFERFLAGS_SILENT: u32 = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
    pub const BUFFERFLAGS_DATA_DISCONTINUITY: u32 = AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32;

    #[allow(dead_code)]
    fn _assert_interface<T: Interface>() {}
}

#[cfg(not(desktop))]
mod stub {
    use super::DeviceInfo;
    use std::collections::HashMap;
    pub fn list_outputs(_cache: &mut HashMap<String, usize>) -> Vec<DeviceInfo> {
        crate::phone::audio_devices()
    }
    /// The phone's apps always play into Soundstage while it is on: nothing to switch.
    pub fn default_render_id() -> Option<String> {
        crate::phone::connected().then(|| crate::phone::SOURCE_ID.into())
    }
    pub fn set_default_render(_id: &str) -> bool {
        false
    }
    pub fn com_init() {}
    pub fn device_state(id: &str) -> Option<crate::devices::DeviceState> {
        device_name(id).map(|_| crate::devices::DeviceState::Active)
    }
    pub fn device_name(id: &str) -> Option<String> {
        crate::phone::audio_devices()
            .into_iter()
            .find(|d| d.id == id)
            .map(|d| d.name)
    }
}

#[cfg(not(desktop))]
pub use stub::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(
        channels: usize,
        rate: u32,
        bits: u16,
        valid: u16,
        mask: u32,
        float: bool,
    ) -> WaveFormat {
        WaveFormat {
            channels,
            sample_rate: rate,
            bits,
            valid_bits: valid,
            block_align: (channels * bits as usize / 8) as u16,
            channel_mask: mask,
            is_float: float,
        }
    }

    #[test]
    fn device_kinds_come_from_the_form_factor_but_virtual_names_win() {
        let kind = |name, f| DeviceKind::of(name, f).name();
        assert_eq!(kind("Headphones (Galaxy Buds3 Pro)", Some(3)), "headphones");
        assert_eq!(kind("Headset (USB)", Some(5)), "headset");
        assert_eq!(kind("Speakers (Realtek(R) Audio)", Some(1)), "speakers");
        assert_eq!(kind("LG TV", Some(9)), "other");
        assert_eq!(kind("Something", None), "other");
        assert_eq!(
            kind("Speakers (Steam Streaming Speakers)", Some(1)),
            "virtual"
        );
    }

    #[test]
    fn parses_extensible_formats() {
        for f in [
            ext(8, 48000, 32, 32, 0x63F, true),
            ext(2, 44100, 16, 16, 0x3, false),
            ext(6, 96000, 24, 24, 0x60F, false),
            ext(2, 48000, 32, 24, 0x3, false),
            ext(1, 192000, 32, 32, 0x4, false),
        ] {
            let parsed = WaveFormat::parse(&f.to_extensible_bytes()).unwrap();
            assert_eq!(parsed, f);
        }
        assert_eq!(
            WaveFormat::parse(&ext(2, 48000, 32, 24, 3, false).to_extensible_bytes())
                .unwrap()
                .sample_format(),
            Some(SampleFormat::I24In32)
        );
        assert_eq!(
            WaveFormat::parse(&ext(2, 48000, 24, 24, 3, false).to_extensible_bytes())
                .unwrap()
                .sample_format(),
            Some(SampleFormat::I24)
        );
    }

    fn plain(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let block = channels * bits / 8;
        let mut b = Vec::new();
        b.extend_from_slice(&tag.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * block as u32).to_le_bytes());
        b.extend_from_slice(&block.to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b
    }

    #[test]
    fn parses_plain_waveformatex() {
        let f = WaveFormat::parse(&plain(1, 2, 44100, 16)).unwrap();
        assert_eq!(
            (
                f.channels,
                f.sample_rate,
                f.bits,
                f.valid_bits,
                f.is_float,
                f.channel_mask
            ),
            (2, 44100, 16, 16, false, 0)
        );
        assert_eq!(f.sample_format(), Some(SampleFormat::I16));
        let f = WaveFormat::parse(&plain(3, 2, 48000, 32)).unwrap();
        assert!(f.is_float);
        assert_eq!(f.sample_format(), Some(SampleFormat::F32));
    }

    #[test]
    fn refuses_broken_or_foreign_formats() {
        assert!(WaveFormat::parse(&[0u8; 10]).is_err());
        assert!(WaveFormat::parse(&plain(0x55, 2, 48000, 16)).is_err()); // MP3
        let mut b = ext(2, 48000, 16, 16, 3, false).to_extensible_bytes();
        b[24] = 0x92; // a compressed sub-format
        assert!(WaveFormat::parse(&b).is_err());
        let mut b = ext(2, 48000, 16, 16, 3, false).to_extensible_bytes();
        b[12] = 3; // frame size that does not match
        assert!(WaveFormat::parse(&b).is_err());
        let b = ext(2, 48000, 16, 16, 3, false).to_extensible_bytes();
        assert!(WaveFormat::parse(&b[..30]).is_err());
        // Parsed but not convertible: 8-bit.
        let f = WaveFormat::parse(&plain(1, 2, 8000, 8)).unwrap();
        assert_eq!(f.sample_format(), None);
        assert!(f.to_string().contains("unsupported"));
    }
}
