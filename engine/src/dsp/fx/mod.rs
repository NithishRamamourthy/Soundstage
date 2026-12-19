//! Soundstage's own post-render processing: the room stage, the Soundstage EQ, stereo
//! tools, dynamics, a final safety limiter, meters and a spectrum tap, applied to the
//! binaural stereo that the renderer produces.
//!
//! Chain order (see docs/dsp-and-room.md):
//! room (modelled or impulse response) -> EQ preamp and bands -> bass management ->
//! crossfeed -> width -> balance -> mono -> loudness normaliser -> compressor ->
//! look-ahead limiter -> safety limiter (-0.3 dBFS, always on unless the chain is
//! bypassed) -> meters and spectrum tap.
//!
//! Threads: the control side (`FxHandle`, on the command thread) turns settings into
//! plain parameter structs for each running chain's sample rate and hands them over
//! through a triple buffer; the audio side (`FxChain`) picks them up at the start of a
//! block without locks or allocation. Impulse response engines are built on the control
//! side and passed through atomic pointers; replaced ones come back the same way to be
//! freed on the control side.

pub mod biquad;
pub mod crossfeed;
pub mod dynamics;
pub mod eq;
pub mod spectrum;
pub mod width;

use std::path::{Component, Path, PathBuf};

const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Checks a path the app sends for import or export: absolute, no `..`, no device or
/// `\\?\` namespaces, no reserved Windows device names, the expected extension, and (for
/// a file that must exist) a regular file no larger than `max_bytes`. For a new file, its
/// folder must exist and the path must not be a folder.
pub fn check_user_path(path: &str, ext: &str, must_exist: bool, max_bytes: u64) -> Result<PathBuf, String> {
    if path.is_empty() || path.len() > 1024 || path.contains('\0') {
        return Err("invalid file path".into());
    }
    let lower = path.replace('/', "\\").to_ascii_lowercase();
    if lower.starts_with("\\\\.\\") || lower.starts_with("\\\\?\\") || lower.starts_with("\\??\\") {
        return Err("device paths are not allowed".into());
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err("the path must be absolute".into());
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("the path must not contain '..'".into());
    }
    let ok_ext = p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case(ext)).unwrap_or(false);
    if !ok_ext {
        return Err(format!("the file must have a .{} extension", ext));
    }
    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
        let base = stem.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        if RESERVED_NAMES.contains(&base.as_str()) {
            return Err("that file name is reserved by Windows".into());
        }
    }
    if must_exist {
        let meta = std::fs::metadata(p).map_err(|e| format!("cannot open the file ({})", e))?;
        if !meta.is_file() {
            return Err("not a regular file".into());
        }
        if meta.len() > max_bytes {
            return Err(if max_bytes >= 1024 * 1024 { format!("the file is larger than {} MB", max_bytes / (1024 * 1024)) } else { format!("the file is larger than {} KB", max_bytes.div_ceil(1024)) });
        }
    } else {
        let parent = p.parent().ok_or("the path has no folder")?;
        if !parent.is_dir() {
            return Err("the folder does not exist".into());
        }
        if p.is_dir() {
            return Err("the path is a folder".into());
        }
    }
    Ok(p.to_path_buf())
}
