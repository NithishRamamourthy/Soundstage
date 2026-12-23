//! Capturing one app (and the processes it started) on its own: Windows' process
//! loopback, available from build 20348 (Windows 11, Windows Server 2022).
//!
//! The capture thread activates the virtual process-loopback device with
//! ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, IAudioClient,
//! AUDIOCLIENT_ACTIVATION_PARAMS { PROCESS_LOOPBACK, { pid, INCLUDE_TARGET_PROCESS_TREE } })
//! and a completion handler, then opens a shared, event-driven loopback stream in a format
//! it chooses itself (32-bit float stereo at the session's rate: this virtual device has no
//! mix format to ask for). Captured packets go into the source slot's lock-free FIFO; the
//! thread preallocates its buffer and neither locks nor allocates while capturing.
//!
//! Untested on real hardware: written to Microsoft's documentation and its
//! ApplicationLoopback sample. See docs/app-mixer.md for the limits.

use super::sources::AppSources;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum CaptureState {
    Starting,
    Running,
    Failed(String),
    Stopped,
}

const STARTING: u8 = 0;
const RUNNING: u8 = 1;
const FAILED: u8 = 2;
const STOPPED: u8 = 3;

/// What the capture thread reports to the control thread. The error text is written
/// once, before the thread ends, never while audio flows.
struct Shared {
    state: AtomicU8,
    error: Mutex<Option<String>>,
}

/// One running (or failed) capture of a process tree into a source slot.
pub struct ProcessCapture {
    pub pid: u32,
    pub slot: usize,
    pub rate: u32,
    stop: Arc<AtomicBool>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl ProcessCapture {
    /// Starts capturing process `pid` (and its children) into `slot` at `rate`. Returns at
    /// once; the activation runs on the capture thread.
    pub fn start(pid: u32, sources: Arc<AppSources>, slot: usize, rate: u32) -> ProcessCapture {
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            state: AtomicU8::new(STARTING),
            error: Mutex::new(None),
        });
        let (st, sh) = (stop.clone(), shared.clone());
        let thread = std::thread::Builder::new()
            .name("app-capture".into())
            .spawn(move || {
                let result = run(pid, &sources, slot, rate, &st, &sh);
                sources.slots[slot].attach(0);
                match result {
                    Ok(()) => sh.state.store(STOPPED, Ordering::Release),
                    Err(e) => {
                        *sh.error.lock().unwrap_or_else(|p| p.into_inner()) = Some(e);
                        sh.state.store(FAILED, Ordering::Release);
                    }
                }
            });
        let thread = match thread {
            Ok(t) => Some(t),
            Err(e) => {
                *shared.error.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some(format!("could not start a thread ({})", e));
                shared.state.store(FAILED, Ordering::Release);
                None
            }
        };
        ProcessCapture {
            pid,
            slot,
            rate,
            stop,
            shared,
            thread,
        }
    }

    /// True once the capture thread has ended (or never started).
    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .map(|t| t.is_finished())
            .unwrap_or(true)
    }

    pub fn state(&self) -> CaptureState {
        match self.shared.state.load(Ordering::Acquire) {
            STARTING => CaptureState::Starting,
            RUNNING => CaptureState::Running,
            FAILED => CaptureState::Failed(
                self.shared
                    .error
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone()
                    .unwrap_or_else(|| "unknown error".into()),
            ),
            _ => CaptureState::Stopped,
        }
    }

    /// Stops the capture and waits (at most two seconds) for its thread. A thread that
    /// is still running afterwards (`finished` is false) still owns its slot.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.finished() {
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

impl Drop for ProcessCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(windows))]
fn run(
    _pid: u32,
    _sources: &AppSources,
    _slot: usize,
    _rate: u32,
    _stop: &AtomicBool,
    _shared: &Shared,
) -> Result<(), String> {
    Err("capturing one app on its own works only on Windows".into())
}

#[cfg(windows)]
fn run(
    pid: u32,
    sources: &AppSources,
    slot: usize,
    rate: u32,
    stop: &AtomicBool,
    shared: &Shared,
) -> Result<(), String> {
    imp::capture(pid, sources, slot, rate, stop, &|| {
        shared.state.store(RUNNING, Ordering::Release)
    })
}

#[cfg(windows)]
mod imp {
    use super::super::sources::AppSources;
    use crate::pcm::{self, SampleFormat};
    use crate::wasapi::{self, ProAudio};
    use crate::win::OwnedHandle;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows::core::{implement, IUnknown, Interface, Ref, HRESULT, PCWSTR};
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::BLOB;
    use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
    use windows::Win32::System::Variant::VT_BLOB;

    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    /// The stream buffer asked for: 20 ms, as in Microsoft's sample.
    const BUFFER_HNS: i64 = 200_000;
    const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);

    /// Signals an event when Windows has finished the activation. Objects made with
    /// `implement` are agile (they answer IAgileObject), which ActivateAudioInterfaceAsync
    /// requires of its completion handler.
    #[implement(IActivateAudioInterfaceCompletionHandler)]
    struct Done {
        event: Arc<OwnedHandle>,
    }

    impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
        fn ActivateCompleted(
            &self,
            _operation: Ref<IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            unsafe {
                let _ = SetEvent(self.event.0);
            }
            Ok(())
        }
    }

    fn werr(context: &str, e: windows::core::Error) -> String {
        format!("{} ({:#010x}: {})", context, e.code().0, e.message())
    }

    /// Activates an audio client on the process-loopback virtual device for `pid`.
    fn activate(pid: u32, stop: &AtomicBool) -> Result<IAudioClient, String> {
        let params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        // A PROPVARIANT holding the parameters as a blob. It points at `params` on this
        // stack frame and is never cleared with PropVariantClear (nothing to free).
        let mut pv = PROPVARIANT::default();
        unsafe {
            let inner = &mut *pv.Anonymous.Anonymous;
            inner.vt = VT_BLOB;
            inner.Anonymous.blob = BLOB {
                cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                pBlobData: &params as *const _ as *mut u8,
            };
        }
        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|e| werr("could not create an event", e))?;
        let event = Arc::new(OwnedHandle(event));
        let handler: IActivateAudioInterfaceCompletionHandler = Done {
            event: event.clone(),
        }
        .into();
        let operation = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(&pv),
                &handler,
            )
        }
        .map_err(|e| werr("Windows refused to start the app capture", e))?;
        let deadline = Instant::now() + ACTIVATION_TIMEOUT;
        loop {
            if unsafe { WaitForSingleObject(event.0, 100) } == WAIT_OBJECT_0 {
                break;
            }
            if stop.load(Ordering::Acquire) {
                return Err("stopped".into());
            }
            if Instant::now() >= deadline {
                return Err(
                    "Windows did not finish starting the app capture within 5 seconds".into(),
                );
            }
        }
        let mut hr = HRESULT(0);
        let mut unknown: Option<IUnknown> = None;
        unsafe { operation.GetActivateResult(&mut hr, &mut unknown) }
            .map_err(|e| werr("the app capture could not be started", e))?;
        hr.ok()
            .map_err(|e| werr("the app capture could not be started", e))?;
        // Keep `pv` (and `params`) alive until Windows has answered.
        let _ = &pv;
        unknown
            .ok_or("Windows returned no audio client")?
            .cast::<IAudioClient>()
            .map_err(|e| werr("the app capture is not an audio client", e))
    }

    /// Opens the stream: first exactly as Microsoft's sample does, then, if Windows
    /// refuses the format, once more on a fresh client asking it to convert.
    fn open(
        pid: u32,
        rate: u32,
        event: &OwnedHandle,
        stop: &AtomicBool,
    ) -> Result<IAudioClient, String> {
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: 2,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let base = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        let client = activate(pid, stop)?;
        let client = match unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, base, BUFFER_HNS, 0, &fmt, None)
        } {
            Ok(()) => client,
            Err(first) => {
                let again = activate(pid, stop)?;
                let flags = base
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                unsafe {
                    again.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER_HNS, 0, &fmt, None)
                }
                .map_err(|e| {
                    format!(
                        "{}; {}",
                        werr(
                            &format!("Windows refused 32-bit float stereo at {} Hz", rate),
                            first
                        ),
                        werr("also with conversion", e)
                    )
                })?;
                again
            }
        };
        unsafe { client.SetEventHandle(event.0) }.map_err(|e| werr("SetEventHandle failed", e))?;
        Ok(client)
    }

    pub fn capture(
        pid: u32,
        sources: &AppSources,
        slot: usize,
        rate: u32,
        stop: &AtomicBool,
        running: &dyn Fn(),
    ) -> Result<(), String> {
        wasapi::com_init();
        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|e| werr("could not create an event", e))?;
        let event = OwnedHandle(event);
        let client = open(pid, rate, &event, stop)?;
        let cap = unsafe { client.GetService::<IAudioCaptureClient>() }
            .map_err(|e| werr("GetService(capture) failed", e))?;
        // Sized once: packets larger than this are copied in pieces, never allocated for.
        let frames_max = unsafe { client.GetBufferSize() }
            .ok()
            .filter(|&n| n > 0)
            .map(|n| n as usize)
            .unwrap_or((rate / 10).max(480) as usize);
        let mut scratch = vec![0f32; frames_max * 2];
        let s = &sources.slots[slot];
        unsafe { client.Start() }.map_err(|e| werr("the app capture would not start", e))?;
        s.attach(rate);
        running();
        let _mmcss = ProAudio::enter();
        let result = (|| -> windows::core::Result<()> {
            unsafe {
                while !stop.load(Ordering::Relaxed) {
                    let mut packet = cap.GetNextPacketSize()?;
                    while packet > 0 {
                        let mut data: *mut u8 = std::ptr::null_mut();
                        let mut frames = 0u32;
                        let mut flags = 0u32;
                        cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                        let total = frames as usize;
                        if flags & wasapi::BUFFERFLAGS_SILENT != 0 || data.is_null() {
                            s.fifo.push(None, total);
                        } else {
                            let mut done = 0;
                            while done < total {
                                let n = (total - done).min(frames_max);
                                let bytes = std::slice::from_raw_parts(
                                    data.add(done * 8) as *const u8,
                                    n * 8,
                                );
                                pcm::decode(SampleFormat::F32, bytes, &mut scratch[..n * 2]);
                                let peak =
                                    scratch[..n * 2].iter().fold(0f32, |m, v| m.max(v.abs()));
                                s.note_captured(peak);
                                s.fifo.push(Some(&scratch[..n * 2]), n);
                                done += n;
                            }
                        }
                        cap.ReleaseBuffer(frames)?;
                        packet = cap.GetNextPacketSize()?;
                    }
                    // Woken when the next packet is ready; the timeout keeps stop responsive.
                    WaitForSingleObject(event.0, 10);
                }
            }
            Ok(())
        })();
        unsafe {
            let _ = client.Stop();
        }
        result.map_err(|e| werr("the app capture stopped", e))
    }
}

// The one test needs a platform without process loopback capture.
#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn capture_reports_why_it_cannot_run_here() {
        let sources = Arc::new(AppSources::default());
        let mut c = ProcessCapture::start(1234, sources.clone(), 2, 48000);
        let deadline = Instant::now() + Duration::from_secs(5);
        while c.state() == CaptureState::Starting && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        match c.state() {
            CaptureState::Failed(why) => assert!(why.contains("only on Windows")),
            other => panic!("unexpected state {:?}", other),
        }
        assert!(
            !sources.slots[2].is_enabled(),
            "a failed capture leaves its slot free"
        );
        c.stop();
    }
}
