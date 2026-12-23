//! How this copy of Soundstage can be updated. Standard library only, so the tests run
//! without the Tauri toolchain:
//! `rustc --edition 2021 --test src/updates.rs -o /tmp/updates && /tmp/updates`.
//!
//! Three ways, decided once when the window asks (update_mode in lib.rs):
//!   Auto      the installed app (the NSIS installer put an uninstaller next to it) built
//!             with the release signing public key: the update is downloaded, its minisign
//!             signature checked, and the installer run, after the user confirms.
//!   Portable  the portable zip: nothing installed it, so the updater (which runs the
//!             installer) cannot replace it. The window offers the release page to download.
//!   Manual    no public key in tauri.conf.json yet (or not Windows): the release page, as
//!             before one-click updates.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Portable,
    Manual,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Portable => "portable",
            Mode::Manual => "manual",
        }
    }
}

/// The file Tauri's NSIS installer writes next to Soundstage.exe. The portable zip has no
/// such file, and neither does a development build in target\.
pub const UNINSTALLER: &str = "uninstall.exe";

/// True when the installer put this copy where it is: its uninstaller is in the same folder.
pub fn is_installed(exe_dir: &Path) -> bool {
    exe_dir.join(UNINSTALLER).is_file()
}

/// Decides the mode. `installed` comes from is_installed, `pubkey` is plugins.updater.pubkey
/// in tauri.conf.json (empty until the owner adds the key) and `windows` is whether this
/// build runs on Windows (the only platform Soundstage ships an installer for).
pub fn mode(windows: bool, installed: bool, pubkey: &str) -> Mode {
    if windows && !installed {
        Mode::Portable
    } else if windows && pubkey_looks_valid(pubkey) {
        Mode::Auto
    } else {
        Mode::Manual
    }
}

/// True when `pubkey` has the shape `tauri signer generate` writes to its .pub file: base64
/// of two lines, "untrusted comment: ..." and a minisign key starting "RW". It does not
/// prove the key is the right one; the updater checks the signature with it, and a wrong
/// key only means every download is refused (the window then offers the release page).
pub fn pubkey_looks_valid(pubkey: &str) -> bool {
    let Some(bytes) = base64_decode(pubkey.trim()) else {
        return false;
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return false;
    };
    let mut lines = text.lines();
    let comment = lines.next().unwrap_or("");
    let key = lines.next().unwrap_or("").trim();
    // A minisign public key is 42 bytes, 56 base64 characters. The comment check also keeps
    // a pasted private key (whose comment says "secret key") from counting.
    comment.starts_with("untrusted comment:")
        && comment.contains("public key")
        && key.starts_with("RW")
        && key.len() == 56
}

/// Standard base64 (with or without padding). None for anything else, including "".
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    if s.is_empty() || s.len() > 4096 {
        return None;
    }
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in s.as_bytes() {
        acc = (acc << 6) | value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not a real key: base64 of a made-up two-line .pub file with the right shape.
    fn sample_pubkey() -> String {
        let text = "untrusted comment: minisign public key: 0123456789ABCDEF\nRWQBI0VniavN7wAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n";
        encode(text.as_bytes())
    }

    fn encode(b: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for chunk in b.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |a, (i, &x)| a | (x as u32) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    #[test]
    fn decodes_base64() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64_decode("TWFu").unwrap(), b"Man");
        assert!(base64_decode("").is_none());
        assert!(base64_decode("not base64!").is_none());
    }

    #[test]
    fn recognises_a_public_key() {
        assert!(pubkey_looks_valid(&sample_pubkey()));
        assert!(pubkey_looks_valid(&format!("  {}\n", sample_pubkey())));
        assert!(!pubkey_looks_valid(""));
        assert!(!pubkey_looks_valid("PUT-THE-PUBLIC-KEY-HERE"));
        assert!(!pubkey_looks_valid(&encode(
            b"untrusted comment: x\nnot a key\n"
        )));
        // A private key file (or anything else) is not accepted as the public key.
        assert!(!pubkey_looks_valid(&encode(b"untrusted comment: rsign encrypted secret key\nRWRTY0IyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n")));
    }

    #[test]
    fn chooses_the_mode() {
        let key = sample_pubkey();
        assert_eq!(mode(true, true, &key), Mode::Auto);
        assert_eq!(mode(true, true, ""), Mode::Manual);
        assert_eq!(mode(true, false, &key), Mode::Portable);
        assert_eq!(mode(true, false, ""), Mode::Portable);
        assert_eq!(mode(false, true, &key), Mode::Manual);
        assert_eq!(Mode::Auto.as_str(), "auto");
    }

    #[test]
    fn installed_means_uninstaller_next_to_the_exe() {
        let dir =
            std::env::temp_dir().join(format!("soundstage-updates-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_installed(&dir));
        std::fs::write(dir.join(UNINSTALLER), b"MZ").unwrap();
        assert!(is_installed(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
