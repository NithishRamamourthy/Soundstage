//! Why an audio session stopped, as a value the app can act on (restart now, wait for a
//! device, or give up) rather than only a sentence to show.

/// Which part of the session failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Source,
    Output,
    Engine,
}

impl Side {
    pub fn code(self) -> &'static str {
        match self {
            Side::Source => "source",
            Side::Output => "output",
            Side::Engine => "engine",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultReason {
    /// The device was unplugged, disabled or reconfigured while in use
    /// (AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_RESOURCES_INVALIDATED,
    /// AUDCLNT_E_ENDPOINT_CREATE_FAILED).
    DeviceInvalidated,
    /// The Windows audio service is not running (AUDCLNT_E_SERVICE_NOT_RUNNING).
    ServiceNotRunning,
    /// The device's Windows format changed (seen as a notification, or a captured
    /// format that no longer matches the one the session opened with).
    FormatChanged,
    /// The device's format is one the engine cannot convert (AUDCLNT_E_UNSUPPORTED_FORMAT,
    /// or an encoding such as 8-bit or 64-bit float).
    UnsupportedFormat,
    /// Another app holds the device exclusively (AUDCLNT_E_DEVICE_IN_USE,
    /// AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED).
    DeviceInUse,
    /// The chosen headphones are not among the active playback devices.
    OutputMissing,
    /// The chosen capture device is not among the active playback devices.
    SourceMissing,
    /// The capture device and the headphones are the same device.
    SameDevice,
    /// Windows audio could not be reached at all (no device enumerator).
    AudioUnavailable,
    /// The previous session did not stop in time.
    StopTimeout,
    /// Live capture is only possible on Windows.
    #[cfg_attr(windows, allow(dead_code))]
    PlatformUnsupported,
    /// Anything else Windows reported.
    Other,
}

/// HRESULT_FROM_WIN32(ERROR_NOT_FOUND): what device lookups return for an id that is
/// no longer there.
pub const HRESULT_NOT_FOUND: i32 = 0x8007_0490u32 as i32;
const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x8889_0004u32 as i32;
const AUDCLNT_E_UNSUPPORTED_FORMAT: i32 = 0x8889_0008u32 as i32;
const AUDCLNT_E_DEVICE_IN_USE: i32 = 0x8889_000Au32 as i32;
const AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED: i32 = 0x8889_000Eu32 as i32;
const AUDCLNT_E_ENDPOINT_CREATE_FAILED: i32 = 0x8889_000Fu32 as i32;
const AUDCLNT_E_SERVICE_NOT_RUNNING: i32 = 0x8889_0010u32 as i32;
const AUDCLNT_E_RESOURCES_INVALIDATED: i32 = 0x8889_0026u32 as i32;

impl FaultReason {
    /// The reason for a Windows audio error code, given which device it came from.
    pub fn from_hresult(code: i32, side: Side) -> FaultReason {
        match code {
            AUDCLNT_E_DEVICE_INVALIDATED
            | AUDCLNT_E_RESOURCES_INVALIDATED
            | AUDCLNT_E_ENDPOINT_CREATE_FAILED => FaultReason::DeviceInvalidated,
            AUDCLNT_E_SERVICE_NOT_RUNNING => FaultReason::ServiceNotRunning,
            AUDCLNT_E_UNSUPPORTED_FORMAT => FaultReason::UnsupportedFormat,
            AUDCLNT_E_DEVICE_IN_USE | AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => {
                FaultReason::DeviceInUse
            }
            HRESULT_NOT_FOUND => match side {
                Side::Source => FaultReason::SourceMissing,
                Side::Output => FaultReason::OutputMissing,
                Side::Engine => FaultReason::Other,
            },
            _ => FaultReason::Other,
        }
    }

    /// A stable name for the protocol.
    pub fn code(self) -> &'static str {
        match self {
            FaultReason::DeviceInvalidated => "deviceInvalidated",
            FaultReason::ServiceNotRunning => "serviceNotRunning",
            FaultReason::FormatChanged => "formatChanged",
            FaultReason::UnsupportedFormat => "unsupportedFormat",
            FaultReason::DeviceInUse => "deviceInUse",
            FaultReason::OutputMissing => "outputMissing",
            FaultReason::SourceMissing => "sourceMissing",
            FaultReason::SameDevice => "sameDevice",
            FaultReason::AudioUnavailable => "audioUnavailable",
            FaultReason::StopTimeout => "stopTimeout",
            FaultReason::PlatformUnsupported => "platformUnsupported",
            FaultReason::Other => "other",
        }
    }

    /// Whether trying again later can fix it without the user changing anything.
    pub fn recoverable(self) -> bool {
        !matches!(
            self,
            FaultReason::SameDevice
                | FaultReason::UnsupportedFormat
                | FaultReason::PlatformUnsupported
        )
    }
}

/// A session failure: what happened, where, and the words for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub reason: FaultReason,
    pub side: Side,
    pub message: String,
    /// The Windows error code, when there was one.
    pub hresult: Option<i32>,
}

impl Fault {
    pub fn new(reason: FaultReason, side: Side, message: impl Into<String>) -> Fault {
        Fault {
            reason,
            side,
            message: message.into(),
            hresult: None,
        }
    }

    /// A fault with the standard wording for its reason and side.
    pub fn of(reason: FaultReason, side: Side) -> Fault {
        Fault::new(reason, side, default_message(reason, side))
    }

    /// From a Windows error code; `detail` is Windows' own text, kept for the log.
    pub fn from_hresult(code: i32, side: Side, detail: &str) -> Fault {
        let reason = FaultReason::from_hresult(code, side);
        let mut f = Fault::of(reason, side);
        if reason == FaultReason::Other && !detail.is_empty() {
            f.message = format!("{} ({})", f.message, detail);
        }
        f.hresult = Some(code);
        f
    }
}

fn device_words(side: Side) -> &'static str {
    match side {
        Side::Source => "the source device",
        Side::Output => "the headphones",
        Side::Engine => "the audio engine",
    }
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn default_message(reason: FaultReason, side: Side) -> String {
    let dev = device_words(side);
    match reason {
        FaultReason::DeviceInvalidated => match side {
            Side::Output => "The headphones were disconnected.".into(),
            Side::Source => "The source device stopped responding.".into(),
            Side::Engine => "An audio device stopped responding.".into(),
        },
        FaultReason::ServiceNotRunning => "Windows audio stopped. Soundstage resumes when it is back.".into(),
        FaultReason::FormatChanged => format!("{} changed format in Windows sound settings.", capitalised(dev)),
        FaultReason::UnsupportedFormat => format!("{}'s Windows format is not supported. Pick 16, 24 or 32-bit in Windows sound settings.", capitalised(dev)),
        FaultReason::DeviceInUse => format!("Another app is using {} exclusively.", dev),
        FaultReason::OutputMissing => "Headphones not found. Check that they are connected.".into(),
        FaultReason::SourceMissing => "Source device not found.".into(),
        FaultReason::SameDevice => "The source and the headphones must be different devices.".into(),
        FaultReason::AudioUnavailable => "Windows audio is not available.".into(),
        FaultReason::StopTimeout => "The previous session is still stopping. Try again in a moment.".into(),
        FaultReason::PlatformUnsupported => "Live capture needs Windows.".into(),
        FaultReason::Other => format!("{} reported an error.", capitalised(dev)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_windows_audio_errors() {
        assert_eq!(
            FaultReason::from_hresult(0x88890004u32 as i32, Side::Output),
            FaultReason::DeviceInvalidated
        );
        assert_eq!(
            FaultReason::from_hresult(0x88890026u32 as i32, Side::Source),
            FaultReason::DeviceInvalidated
        );
        assert_eq!(
            FaultReason::from_hresult(0x88890010u32 as i32, Side::Source),
            FaultReason::ServiceNotRunning
        );
        assert_eq!(
            FaultReason::from_hresult(0x88890008u32 as i32, Side::Output),
            FaultReason::UnsupportedFormat
        );
        assert_eq!(
            FaultReason::from_hresult(0x8889000Au32 as i32, Side::Output),
            FaultReason::DeviceInUse
        );
        assert_eq!(
            FaultReason::from_hresult(HRESULT_NOT_FOUND, Side::Output),
            FaultReason::OutputMissing
        );
        assert_eq!(
            FaultReason::from_hresult(HRESULT_NOT_FOUND, Side::Source),
            FaultReason::SourceMissing
        );
        assert_eq!(
            FaultReason::from_hresult(0x80004005u32 as i32, Side::Source),
            FaultReason::Other
        );
    }

    #[test]
    fn recoverability() {
        assert!(FaultReason::DeviceInvalidated.recoverable());
        assert!(FaultReason::ServiceNotRunning.recoverable());
        assert!(FaultReason::OutputMissing.recoverable());
        assert!(FaultReason::Other.recoverable());
        assert!(!FaultReason::SameDevice.recoverable());
        assert!(!FaultReason::UnsupportedFormat.recoverable());
        assert!(!FaultReason::PlatformUnsupported.recoverable());
    }

    #[test]
    fn keeps_the_existing_wording() {
        assert_eq!(
            Fault::of(FaultReason::DeviceInvalidated, Side::Output).message,
            "The headphones were disconnected."
        );
        assert_eq!(
            Fault::of(FaultReason::DeviceInvalidated, Side::Source).message,
            "The source device stopped responding."
        );
        assert_eq!(
            Fault::of(FaultReason::OutputMissing, Side::Output).message,
            "Headphones not found. Check that they are connected."
        );
        let f = Fault::from_hresult(0x80004005u32 as i32, Side::Output, "Unspecified error");
        assert_eq!(
            f.message,
            "The headphones reported an error. (Unspecified error)"
        );
        assert_eq!(f.hresult, Some(0x80004005u32 as i32));
        assert!(Fault::of(FaultReason::UnsupportedFormat, Side::Source)
            .message
            .starts_with("The source device's"));
    }
}
