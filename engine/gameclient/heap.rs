//! The FreeTrack shared memory: how a head tracker hands its pose to games. Used by the
//! engine, which writes it, and by the library games load, which reads it. The layout is
//! FreeTrack's (as extended by FaceTrackNoIR and opentrack), so other clients work too.
//! Every field is 32 bits wide and accessed atomically; a pose may mix two updates 8 ms
//! apart, as with opentrack.

use std::sync::atomic::{AtomicU32, Ordering};

pub const DATA_ID: usize = 0;
pub const CAM_WIDTH: usize = 1;
pub const CAM_HEIGHT: usize = 2;
/// Yaw, pitch, roll (radians), x, y, z (mm); then the same six again as the "raw" pose.
pub const POSE: usize = 3;
pub const RAW_POSE: usize = 9;
/// FTData: the fields above and four camera points nobody fills in.
pub const DATA_WORDS: usize = 23;

#[repr(C)]
pub struct Heap {
    pub data: [AtomicU32; DATA_WORDS],
    /// The number a game registers itself with, and the tracker's echo of it.
    pub game_id: AtomicU32,
    pub table: [AtomicU32; 2],
    pub game_id_echo: AtomicU32,
}

impl Heap {
    pub fn read(&self) -> [u32; DATA_WORDS] {
        std::array::from_fn(|i| self.data[i].load(Ordering::Relaxed))
    }

    /// Opens the shared memory, creating it if this is the first program to use it. It stays
    /// mapped until the process ends.
    #[cfg(windows)]
    pub fn open() -> Option<&'static Heap> {
        use windows::core::s;
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::System::Memory::*;
        unsafe {
            let size = std::mem::size_of::<Heap>();
            let map = CreateFileMappingA(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size as u32,
                s!("FT_SharedMem"),
            )
            .ok()?;
            let view = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, size);
            (view.Value as *const Heap).as_ref()
        }
    }
}
