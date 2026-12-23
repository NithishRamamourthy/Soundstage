//! Input checks shared by the protocol, settings and profiles: JSON nesting limits, safe
//! profile names, user-chosen file paths and size-capped file reads. Everything here is
//! plain logic with no Windows calls, so it is unit-tested on any platform.
//!
//! Other parts of the engine can use these for any command that takes a name or a path.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Longest profile name, in characters.
pub const MAX_NAME_CHARS: usize = 64;

/// Names Windows reserves for devices, in any folder and with any extension
/// ("CON.json" opens the console, not a file).
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Characters Windows does not allow in a file name.
const FORBIDDEN: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// How deeply a JSON text nests objects and arrays, counted without parsing it, so an
/// absurdly nested message is refused before the parser recurses into it. Brackets inside
/// strings do not count.
pub fn json_depth(text: &str) -> usize {
    let (mut depth, mut deepest) = (0usize, 0usize);
    let (mut in_string, mut escaped) = (false, false);
    for b in text.bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// True for CON, NUL, COM1 and the like, also with an extension ("nul.txt") or trailing
/// spaces and dots, which Windows ignores.
pub fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.']);
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem))
}

/// Checks a profile name and returns it trimmed. A valid name is also a safe file name on
/// Windows: no path separators or other forbidden characters, no control characters, not a
/// reserved device name, not starting or ending with a dot, and at most 64 characters.
pub fn profile_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("A profile needs a name.".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "Profile names can be at most {} characters long.",
            MAX_NAME_CHARS
        ));
    }
    if name
        .chars()
        .any(|c| c.is_control() || FORBIDDEN.contains(&c))
    {
        return Err(
            "Profile names can't contain control characters or any of < > : \" / \\ | ? *".into(),
        );
    }
    if name.starts_with('.') || name.ends_with('.') {
        return Err("Profile names can't start or end with a dot.".into());
    }
    if is_reserved_windows_name(name) {
        return Err(format!(
            "\"{}\" is a name Windows reserves; choose another.",
            name
        ));
    }
    Ok(name.to_string())
}

/// Checks a path the user chose for importing or exporting a JSON file: absolute, ending
/// in .json, with no ".." steps, no reserved device names, and not a network (UNC) or
/// device path such as \\server\share or \\.\pipe. Soundstage only reads and writes local
/// files.
pub fn user_json_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.len() > 1024 {
        return Err("The path is empty or too long.".into());
    }
    if raw.chars().any(|c| c.is_control()) {
        return Err("The path contains control characters.".into());
    }
    if raw.starts_with("\\\\") || raw.starts_with("//") {
        return Err("Network and device paths are not allowed; choose a file on this PC.".into());
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(
            "The path must be a full path, such as C:\\Users\\you\\Documents\\profile.json.".into(),
        );
    }
    for part in path.components() {
        match part {
            Component::ParentDir => return Err("The path can't contain \"..\".".into()),
            Component::Normal(p) => {
                let p = p.to_string_lossy();
                // On Windows "file.json:stream" names an alternate data stream; the drive
                // ("C:") is a prefix component, not a normal one.
                let bad_char = p.contains(['<', '>', '"', '|', '?', '*'])
                    || (cfg!(windows) && p.contains(':'));
                if bad_char || is_reserved_windows_name(&p) {
                    return Err("The path contains a name Windows does not allow.".into());
                }
            }
            _ => {}
        }
    }
    let ext_ok = path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    if !ext_ok {
        return Err("The file must end in .json.".into());
    }
    Ok(path)
}

/// Reads a whole text file, refusing anything bigger than `max` bytes without reading
/// more than `max + 1` of them.
pub fn read_capped(path: &Path, max: u64) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open the file: {}", e))?;
    if file.metadata().map(|m| !m.is_file()).unwrap_or(true) {
        return Err("That is not a regular file.".into());
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read the file: {}", e))?;
    if bytes.len() as u64 > max {
        return Err(format!("The file is larger than {} KB.", max / 1024));
    }
    let text = String::from_utf8(bytes).map_err(|_| "The file is not UTF-8 text.".to_string())?;
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

/// Writes a file through a temporary file in the same folder and a rename, so a crash or
/// a full disk never leaves a half-written file in place.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = path.with_file_name(format!("{}.{}.{}.tmp", name, std::process::id(), nonce));
    let result = (|| {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&temp, text)?;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A fresh, empty folder under the system temp folder for one test.
    pub fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "soundstage-test-{}-{}-{}-{}",
            tag,
            std::process::id(),
            n,
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn depth_counts_nesting_outside_strings() {
        assert_eq!(json_depth("{}"), 1);
        assert_eq!(json_depth("{\"a\":[1,{\"b\":[]}]}"), 4);
        assert_eq!(json_depth("{\"a\":\"[[[[{{{{\"}"), 1);
        assert_eq!(json_depth("{\"a\":\"\\\"[[[\"}"), 1);
        assert_eq!(json_depth("42"), 0);
        let deep = "[".repeat(100) + &"]".repeat(100);
        assert_eq!(json_depth(&deep), 100);
    }

    #[test]
    fn reserved_names() {
        for n in ["CON", "con", "Nul.json", "com1", "LPT9.txt", "aux ", "PRN."] {
            assert!(is_reserved_windows_name(n), "{}", n);
        }
        for n in ["Console", "COM10", "Gaming", "nullify"] {
            assert!(!is_reserved_windows_name(n), "{}", n);
        }
    }

    #[test]
    fn profile_names() {
        assert_eq!(profile_name("  Gaming  ").unwrap(), "Gaming");
        assert_eq!(
            profile_name("Movies (night) #2").unwrap(),
            "Movies (night) #2"
        );
        assert_eq!(profile_name("Música").unwrap(), "Música");
        for bad in [
            "",
            "   ",
            "a/b",
            "a\\b",
            "..",
            ".hidden",
            "trailing.",
            "CON",
            "nul",
            "a:b",
            "what?",
            "tab\there",
            "x*",
        ] {
            assert!(profile_name(bad).is_err(), "{:?} should be refused", bad);
        }
        assert!(profile_name(&"x".repeat(64)).is_ok());
        assert!(profile_name(&"x".repeat(65)).is_err());
    }

    #[test]
    fn user_paths() {
        let base = if cfg!(windows) {
            "C:\\Users\\me\\Documents\\"
        } else {
            "/home/me/"
        };
        assert!(user_json_path(&format!("{}profile.json", base)).is_ok());
        assert!(user_json_path(&format!("{}profile.JSON", base)).is_ok());
        assert!(user_json_path(&format!("{}profile.txt", base)).is_err());
        assert!(user_json_path(&format!("{}profile", base)).is_err());
        assert!(user_json_path("profile.json").is_err());
        assert!(user_json_path("relative/dir/profile.json").is_err());
        assert!(user_json_path(&format!("{}a/../profile.json", base)).is_err());
        assert!(user_json_path(&format!("{}CON.json", base)).is_err());
        assert!(user_json_path("\\\\server\\share\\p.json").is_err());
        assert!(user_json_path("\\\\.\\pipe\\x.json").is_err());
        assert!(user_json_path("//server/share/p.json").is_err());
        assert!(user_json_path(&format!("{}bad\nname.json", base)).is_err());
        assert!(user_json_path("").is_err());
    }

    #[test]
    fn capped_reads() {
        let dir = temp_dir("capped");
        let small = dir.join("small.json");
        std::fs::write(&small, "\u{feff}{\"a\":1}").unwrap();
        assert_eq!(read_capped(&small, 100).unwrap(), "{\"a\":1}");
        let big = dir.join("big.json");
        std::fs::write(&big, vec![b' '; 2048]).unwrap();
        assert!(read_capped(&big, 1024).is_err());
        assert!(read_capped(&dir, 1024).is_err());
        assert!(read_capped(&dir.join("missing.json"), 1024).is_err());
        let bin = dir.join("bin.json");
        std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_capped(&bin, 1024).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() {
        let dir = temp_dir("atomic");
        let p = dir.join("sub").join("x.json");
        write_atomic(&p, "one").unwrap();
        write_atomic(&p, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        let leftovers = std::fs::read_dir(p.parent().unwrap()).unwrap().count();
        assert_eq!(leftovers, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
