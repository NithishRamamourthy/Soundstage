//! The library games load to read head movement. It ships twice under the names games look
//! for, `NPClient64.dll` (games with TrackIR support) and `freetrackclient64.dll` (games
//! with FreeTrack support), and reads the pose the engine writes to shared memory
//! (heap.rs, src/gameview.rs). Not made by or connected to NaturalPoint, who make TrackIR.
//!
//! The TrackIR side follows `npclient.c` of linuxtrack by uglyDwarf (MIT, see NOTICE.md), as
//! used by opentrack.
//! shortcut: 64-bit games only, and not the few (such as DiRT 3) that scramble the data with
//! a key of their own; build for i686 or add the keys if someone needs one.

// Elsewhere only the tests run.
#![cfg_attr(not(windows), allow(dead_code))]

// The layout has parts only the engine uses.
#[allow(dead_code)]
mod heap;

use heap::{DATA_WORDS, POSE};
use std::f32::consts::PI;

/// TrackIR's full scale: half a turn, or 500 mm.
const AXIS_MAX: f32 = 16383.0;
/// status, frame, checksum, six axes, nine unused floats.
const HEAD_POSE_BYTES: usize = 68;

/// What a game expects NP_GetSignature to answer before it trusts the library.
const DLL_SIGNATURE: &[u8] = b"precise head tracking\n put your head into the game\n now go look around\n\n Copyright EyeControl Technologies";
const APP_SIGNATURE: &[u8] = b"hardware camera\n software processing data\n track user movement\n\n Copyright EyeControl Technologies";

/// The checksum TrackIR 5 games verify, for a length that is a multiple of four.
fn checksum(buf: &[u8; HEAD_POSE_BYTES]) -> u32 {
    let mut c = buf.len() as i32;
    for word in buf.chunks_exact(4) {
        let lo = i16::from_le_bytes([word[0], word[1]]) as i32;
        let hi = i16::from_le_bytes([word[2], word[3]]) as i32;
        c = c.wrapping_add(lo);
        c ^= (hi ^ c.wrapping_shl(5)).wrapping_shl(11);
        c = c.wrapping_add(c >> 11);
    }
    c ^= c.wrapping_shl(3);
    c = c.wrapping_add(c >> 5);
    c ^= c.wrapping_shl(4);
    c = c.wrapping_add(c >> 17);
    c ^= c.wrapping_shl(25);
    c.wrapping_add(c >> 6) as u32
}

/// The TrackIR head pose for the shared data, and its status: 0 while a pose arrives, 1
/// while there is none (everything exactly zero).
fn head_pose(data: &[u32; DATA_WORDS], frame: u16) -> ([u8; HEAD_POSE_BYTES], i32) {
    let v: [f32; 6] = std::array::from_fn(|i| f32::from_bits(data[POSE + i]));
    let status = i32::from(v.iter().all(|x| *x == 0.0));
    let turn = |x: f32| (x * AXIS_MAX / PI).clamp(-AXIS_MAX, AXIS_MAX);
    let shift = |x: f32| (x * AXIS_MAX / 500.0).clamp(-AXIS_MAX, AXIS_MAX);
    let [yaw, pitch, roll, x, y, z] = v;
    let axes = [
        turn(roll),
        turn(pitch),
        turn(yaw),
        shift(x),
        shift(y),
        shift(z),
    ];
    let mut out = [0; HEAD_POSE_BYTES];
    out[..2].copy_from_slice(&(status as u16).to_le_bytes());
    out[2..4].copy_from_slice(&frame.to_le_bytes());
    for (slot, a) in out[8..].chunks_exact_mut(4).zip(axes) {
        slot.copy_from_slice(&a.to_le_bytes());
    }
    let sum = checksum(&out);
    out[4..8].copy_from_slice(&sum.to_le_bytes());
    (out, status)
}

/// The functions games look up by name. Pointers come from the game; null ones are refused.
#[cfg(windows)]
#[allow(non_snake_case, clippy::missing_safety_doc)]
pub mod exports {
    use super::*;
    use crate::heap::Heap;
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::OnceLock;

    fn heap() -> Option<&'static Heap> {
        static HEAP: OnceLock<Option<&'static Heap>> = OnceLock::new();
        *HEAP.get_or_init(Heap::open)
    }

    // ---- TrackIR ----

    #[no_mangle]
    pub unsafe extern "system" fn NP_GetSignature(out: *mut [[u8; 200]; 2]) -> i32 {
        if out.is_null() {
            return 1;
        }
        let mut both = [[0u8; 200]; 2];
        both[0][..DLL_SIGNATURE.len()].copy_from_slice(DLL_SIGNATURE);
        both[1][..APP_SIGNATURE.len()].copy_from_slice(APP_SIGNATURE);
        out.write_unaligned(both);
        0
    }

    #[no_mangle]
    pub unsafe extern "system" fn NP_QueryVersion(version: *mut u16) -> i32 {
        if version.is_null() {
            return 1;
        }
        version.write_unaligned(0x0500);
        0
    }

    #[no_mangle]
    pub unsafe extern "system" fn NP_GetData(out: *mut [u8; HEAD_POSE_BYTES]) -> i32 {
        static FRAME: AtomicU16 = AtomicU16::new(0);
        let (Some(heap), false) = (heap(), out.is_null()) else {
            return 1;
        };
        let frame = FRAME.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let (pose, status) = head_pose(&heap.read(), frame);
        out.write_unaligned(pose);
        status
    }

    #[no_mangle]
    pub extern "system" fn NP_RegisterProgramProfileID(id: u16) -> i32 {
        if let Some(h) = heap() {
            h.game_id.store(id as u32, Ordering::Relaxed);
        }
        0
    }

    #[no_mangle]
    pub extern "system" fn NP_RegisterWindowHandle(_window: *mut c_void) -> i32 {
        0
    }
    #[no_mangle]
    pub extern "system" fn NP_RequestData(_fields: u16) -> i32 {
        0
    }
    #[no_mangle]
    pub extern "system" fn NP_GetParameter(_a: i32, _b: i32) -> i32 {
        0
    }
    #[no_mangle]
    pub extern "system" fn NP_SetParameter(_a: i32, _b: i32) -> i32 {
        0
    }

    /// Calls that need nothing done here.
    macro_rules! accept {
        ($($name:ident)*) => {$(
            #[no_mangle]
            pub extern "system" fn $name() -> i32 {
                0
            }
        )*};
    }
    accept! {
        NP_ReCenter NP_StartCursor NP_StopCursor NP_StartDataTransmission
        NP_StopDataTransmission NP_UnregisterWindowHandle
        NPPriv_ClientNotify NPPriv_GetLastError NPPriv_SetData NPPriv_SetLastError
        NPPriv_SetParameter NPPriv_SetSignature NPPriv_SetVersion
    }

    // ---- FreeTrack ----

    #[no_mangle]
    pub unsafe extern "system" fn FTGetData(out: *mut [u32; DATA_WORDS]) -> i32 {
        let (Some(heap), false) = (heap(), out.is_null()) else {
            return 0;
        };
        out.write_unaligned(heap.read());
        1
    }
    #[no_mangle]
    pub extern "system" fn FTReportName(_id: i32) {}
    #[no_mangle]
    pub extern "system" fn FTReportID(_id: i32) {}
    #[no_mangle]
    pub extern "system" fn FTGetDllVersion() -> *const c_char {
        c"1.0.0.0".as_ptr()
    }
    #[no_mangle]
    pub extern "system" fn FTProvider() -> *const c_char {
        c"FreeTrack".as_ptr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(pose: [f32; 6]) -> [u32; DATA_WORDS] {
        let mut d = [0; DATA_WORDS];
        for (i, v) in pose.iter().enumerate() {
            d[POSE + i] = v.to_bits();
        }
        d
    }

    #[test]
    fn head_pose_matches_the_trackir_layout() {
        let (b, status) = head_pose(&data([PI / 2.0, -PI / 4.0, 9.0, 50.0, 0.0, 0.0]), 7);
        let f = |at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        assert_eq!((status, &b[..4]), (0, &[0, 0, 7, 0][..]));
        // roll (limited), pitch, yaw, x
        assert_eq!(f(8), AXIS_MAX);
        assert!((f(12) + AXIS_MAX / 4.0).abs() < 0.1 && (f(16) - AXIS_MAX / 2.0).abs() < 0.1);
        assert!((f(20) - AXIS_MAX / 10.0).abs() < 0.1);
        // Reference value from npclient.c, compiled and run on the same bytes.
        let mut raw = [0u8; HEAD_POSE_BYTES];
        raw[2] = 7;
        for (i, v) in [16383.0f32, -1234.5, 8191.5, 1638.3].iter().enumerate() {
            raw[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        assert_eq!(checksum(&raw), 0xac9a_299e);
        assert_eq!(head_pose(&data([0.0; 6]), 1).1, 1, "no pose: not running");
    }
}
