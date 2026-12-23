//! Managing ear profile files: validating a pack, importing a user's pack into
//! %AppData%\Soundstage\ear-profiles, exporting any installed profile, and removing an
//! imported one. Control-thread code: it does file I/O and must never run on the audio
//! thread.
//!
//! Safety rules for paths the app passes in: they must be absolute, contain no `..`
//! component, not use the Windows device namespace (`\\.\`, `\\?\`), and end in `.hrir`.
//! An imported file must be a regular file (not a link or folder) of at most
//! `MAX_PACK_BYTES`, and must pass the full structural and content validation before it
//! is copied. The copy gets a generated plain file name inside the user folder, so
//! nothing in the source name can steer where it is written.

use super::hrtf_set::{self, inspect, is_plain_pack_name, Origin, PackInfo, ProfileInfo, HrtfSet, MAX_PACK_BYTES};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Schema version written to the user folder's index.json.
pub const USER_INDEX_SCHEMA: u64 = 2;

/// Checks a path the app passed in. Returns it as a `PathBuf`.
pub fn check_path(path: &str) -> Result<PathBuf, String> {
    if path.trim().is_empty() {
        return Err("No file was given.".into());
    }
    if path.contains('\0') {
        return Err("The path contains a NUL character.".into());
    }
    if path.starts_with(r"\\.\") || path.starts_with(r"\\?\") || path.starts_with("//./") || path.starts_with("//?/") {
        return Err("Device paths are not accepted.".into());
    }
    let p = PathBuf::from(path);
    if !p.is_absolute() {
        return Err("The path must be absolute.".into());
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("The path must not contain \"..\".".into());
    }
    let ext_ok = p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("hrir")).unwrap_or(false);
    if !ext_ok {
        return Err("Ear profiles are .hrir files.".into());
    }
    Ok(p)
}

/// Reads a pack file the user picked: a regular file, within the size limit.
fn read_pack_file(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("Cannot open {}: {}", path.display(), e))?;
    if meta.file_type().is_symlink() {
        return Err("Links are not accepted; choose the file itself.".into());
    }
    if !meta.is_file() {
        return Err(format!("{} is not a file.", path.display()));
    }
    if meta.len() > MAX_PACK_BYTES {
        return Err(format!("The file is too large for an ear profile ({} bytes; the limit is {}).", meta.len(), MAX_PACK_BYTES));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_PACK_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
    if bytes.len() as u64 > MAX_PACK_BYTES {
        return Err("The file grew past the size limit while it was read.".into());
    }
    Ok(bytes)
}

/// The result of validating a pack.
#[derive(Debug)]
pub struct Validation {
    pub info: PackInfo,
    pub sha256: String,
}

/// Full validation: structure, then processing at the common engine rates (every
/// response non-empty, finite, onsets within range).
pub fn validate_bytes(bytes: &[u8]) -> Result<Validation, String> {
    let info = inspect(bytes)?;
    for rate in [44100u32, 48000, 96000] {
        HrtfSet::load(bytes, rate).map_err(|e| format!("At {} Hz: {}", rate, e))?;
    }
    Ok(Validation { info, sha256: super::sha256::hex(bytes) })
}

/// `hrtf.validate`: validates a file without installing it.
pub fn validate_file(path: &str) -> Result<Validation, String> {
    let p = check_path(path)?;
    validate_bytes(&read_pack_file(&p)?)
}

pub fn pack_json(v: &Validation) -> Value {
    json!({
        "sampleRate": v.info.sample_rate,
        "taps": v.info.taps,
        "rings": v.info.rings,
        "directions": v.info.directions,
        "minElevation": v.info.min_elevation,
        "maxElevation": v.info.max_elevation,
        "formatVersion": v.info.format_version,
        "sha256": v.sha256,
    })
}

/// A lower-case id fragment from a display name or file stem.
fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "profile".into()
    } else {
        out
    }
}

/// A display name: trimmed, control characters removed, at most 60 characters.
fn clean_name(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(60).collect()
}

/// Optional metadata the user can supply with an import.
#[derive(Default, Clone)]
pub struct ImportMeta {
    pub name: Option<String>,
    pub dataset: Option<String>,
    pub subject: Option<String>,
    pub licence: Option<String>,
    pub source_url: Option<String>,
    pub attribution: Option<String>,
}

fn read_user_index(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("index.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| v.get("profiles").and_then(|p| p.as_array()).cloned())
        .unwrap_or_default()
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temp = path.with_file_name(format!(".{}.{}.{}.tmp", name, std::process::id(), nonce));
    let result = std::fs::write(&temp, data).and_then(|_| std::fs::rename(&temp, path));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("Cannot write {}: {}", path.display(), e));
    }
    Ok(())
}

fn write_user_index(dir: &Path, profiles: Vec<Value>) -> Result<(), String> {
    let index = json!({ "schemaVersion": USER_INDEX_SCHEMA, "profiles": profiles });
    let text = serde_json::to_string_pretty(&index).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("index.json"), text.as_bytes())
}

/// `hrtf.import`: validates the pack at `path` and copies it into the user folder.
/// Returns the new profile.
pub fn import(path: &str, meta: &ImportMeta) -> Result<ProfileInfo, String> {
    let src = check_path(path)?;
    let bytes = read_pack_file(&src)?;
    let v = validate_bytes(&bytes)?;
    let installed = hrtf_set::profiles();
    if let Some(p) = installed.iter().find(|p| p.sha256.as_deref() == Some(v.sha256.as_str())) {
        return Err(format!("This ear profile is already installed as \"{}\".", p.name));
    }
    let dir = hrtf_set::user_profile_dir().ok_or("There is no folder for imported ear profiles.")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;

    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("profile");
    let name = meta.name.as_deref().map(clean_name).filter(|n| !n.is_empty()).unwrap_or_else(|| clean_name(stem));
    let name = if name.is_empty() { "Imported profile".to_string() } else { name };
    let base = format!("user-{}", slug(&name));
    let mut id = base.clone();
    let mut n = 2;
    while installed.iter().any(|p| p.id == id) || dir.join(format!("{}.hrir", id)).exists() {
        id = format!("{}-{}", base, n);
        n += 1;
    }
    let file = format!("{}.hrir", id);
    debug_assert!(is_plain_pack_name(&file));

    let opt = |s: &Option<String>| s.as_deref().map(clean_text).unwrap_or_default();
    let file_label = src.file_name().and_then(|s| s.to_str()).map(clean_name).unwrap_or_default();
    let entry = json!({
        "id": id,
        "name": name,
        "file": file,
        "source": format!("Imported from {}", file_label),
        "dataset": opt(&meta.dataset),
        "subject": opt(&meta.subject),
        "licence": opt(&meta.licence),
        "sourceUrl": opt(&meta.source_url),
        "attribution": opt(&meta.attribution),
        "sampleRate": v.info.sample_rate,
        "rings": v.info.rings,
        "directions": v.info.directions,
        "taps": v.info.taps,
        "version": 1,
        "formatVersion": v.info.format_version,
        "sha256": v.sha256,
    });
    write_atomic(&dir.join(&file), &bytes)?;
    let mut list = read_user_index(&dir);
    list.push(entry);
    if let Err(e) = write_user_index(&dir, list) {
        let _ = std::fs::remove_file(dir.join(&file));
        return Err(e);
    }
    hrtf_set::user_profiles().into_iter().find(|p| p.id == id).ok_or_else(|| "The imported profile did not appear in the index.".into())
}

/// Free text for metadata: control characters removed, at most 400 characters.
fn clean_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(400).collect()
}

/// `hrtf.export`: writes an installed profile's pack (checked against its checksum) to
/// `path`. An existing file is replaced only with `overwrite`, and never through a link.
pub fn export(id: &str, path: &str, overwrite: bool) -> Result<(ProfileInfo, PathBuf), String> {
    let info = hrtf_set::profiles().into_iter().find(|p| p.id == id).ok_or_else(|| format!("Ear profile \"{}\" is not installed.", id))?;
    let dest = check_path(path)?;
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("The path has no folder.")?;
    if !parent.is_dir() {
        return Err(format!("The folder {} does not exist.", parent.display()));
    }
    match std::fs::symlink_metadata(&dest) {
        Ok(m) if m.file_type().is_symlink() || !m.is_file() => return Err(format!("{} exists and is not a plain file.", dest.display())),
        Ok(_) if !overwrite => return Err(format!("{} already exists.", dest.display())),
        _ => {}
    }
    let bytes = hrtf_set::profile_bytes(&info)?;
    write_atomic(&dest, &bytes)?;
    Ok((info, dest))
}

/// `hrtf.remove`: deletes an imported profile (bundled and built-in ones stay).
pub fn remove(id: &str) -> Result<(), String> {
    let info = hrtf_set::profiles().into_iter().find(|p| p.id == id).ok_or_else(|| format!("Ear profile \"{}\" is not installed.", id))?;
    if info.origin != Origin::User {
        return Err("Only imported ear profiles can be removed.".into());
    }
    let dir = hrtf_set::user_profile_dir().ok_or("There is no folder for imported ear profiles.")?;
    let list: Vec<Value> = read_user_index(&dir).into_iter().filter(|p| p.get("id").and_then(|v| v.as_str()) != Some(id)).collect();
    write_user_index(&dir, list)?;
    if let Some(file) = info.path() {
        // The index no longer lists it; a file that cannot be deleted is only clutter.
        if file.parent() == Some(dir.as_path()) {
            std::fs::remove_file(file).map_err(|e| format!("Removed from the list, but {} could not be deleted: {}", file.display(), e))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // The user folder is process-wide state; tests that touch it run one at a time.
    pub(crate) static DIR_LOCK: Mutex<()> = Mutex::new(());

    fn temp_dir(tag: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("soundstage-test-{}-{}-{}", tag, std::process::id(), nonce));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A small valid pack: 48 kHz, 32 taps, one ear-level ring (0, 90, 180) and one at 40.
    pub(crate) fn tiny_pack() -> Vec<u8> {
        let taps = 32u16;
        let mut b = Vec::new();
        b.extend_from_slice(b"SSHR");
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&48000u32.to_le_bytes());
        b.extend_from_slice(&taps.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        for (el, azs) in [(0i16, vec![0u16, 90, 180]), (40, vec![0, 180])] {
            b.extend_from_slice(&el.to_le_bytes());
            b.extend_from_slice(&(azs.len() as u16).to_le_bytes());
            for az in azs {
                b.extend_from_slice(&az.to_le_bytes());
                let near = 4 + (az as usize) / 30;
                let far = 4 + (180 - az as usize) / 30;
                for t in 0..taps as usize {
                    let l: i16 = if t == far { 12000 } else if t == far + 1 { -4000 } else { 0 };
                    let r: i16 = if t == near { 20000 } else if t == near + 1 { -6000 } else { 0 };
                    b.extend_from_slice(&l.to_le_bytes());
                    b.extend_from_slice(&r.to_le_bytes());
                }
            }
        }
        b
    }

    #[test]
    fn path_checks_reject_unsafe_paths() {
        let abs = if cfg!(windows) { r"C:\x\" } else { "/x/" };
        assert!(check_path("").is_err());
        assert!(check_path("relative.hrir").is_err());
        assert!(check_path(&format!("{}../etc/passwd.hrir", abs)).is_err());
        assert!(check_path(&format!("{}a/../b.hrir", abs)).is_err());
        assert!(check_path(&format!("{}profile.wav", abs)).is_err());
        assert!(check_path(r"\\.\PhysicalDrive0\a.hrir").is_err());
        assert!(check_path(r"\\?\C:\a.hrir").is_err());
        assert!(check_path(&format!("{}a\0b.hrir", abs)).is_err());
        assert!(check_path(&format!("{}ok.HRIR", abs)).is_ok());
    }

    #[test]
    fn validation_catches_damage() {
        let good = tiny_pack();
        let v = validate_bytes(&good).expect("tiny pack is valid");
        assert_eq!((v.info.rings, v.info.directions, v.info.sample_rate, v.info.taps), (2, 5, 48000, 32));
        // Truncated, trailing junk, wrong magic, wrong version.
        assert!(validate_bytes(&good[..good.len() - 1]).is_err());
        let mut junk = good.clone();
        junk.push(0);
        assert!(validate_bytes(&junk).is_err());
        let mut magic = good.clone();
        magic[0] = b'X';
        assert!(validate_bytes(&magic).is_err());
        let mut ver = good.clone();
        ver[4] = 2;
        assert!(validate_bytes(&ver).unwrap_err().contains("version 2"));
        // Sample rate out of range.
        let mut rate = good.clone();
        rate[6..10].copy_from_slice(&1000u32.to_le_bytes());
        assert!(validate_bytes(&rate).is_err());
        // Azimuths out of order: swap 90 and 180 in the first ring.
        let mut order = good.clone();
        let first_az = 14 + 4 + (2 + 32 * 4); // second azimuth's offset
        order[first_az..first_az + 2].copy_from_slice(&200u16.to_le_bytes());
        assert!(validate_bytes(&order).is_err());
        // An all-zero response.
        let mut silent = good.clone();
        let data = 14 + 4 + 2;
        for v in silent[data..data + 32 * 4].iter_mut() {
            *v = 0;
        }
        assert!(validate_bytes(&silent).unwrap_err().contains("empty response"));
        // The bundled built-in pack is valid.
        assert!(validate_bytes(super::hrtf_set::built_in_pack()).is_ok());
    }

    /// Every pack in the repository's assets/ear-profiles passes the import checks (at
    /// 44.1, 48 and 96 kHz), matches the checksum and grid its index records, and the
    /// index has the metadata the app groups by.
    #[test]
    fn every_bundled_pack_validates_and_matches_its_index() {
        let dir = std::path::Path::new("../assets/ear-profiles");
        let Ok(text) = std::fs::read_to_string(dir.join("index.json")) else { return };
        let index: Value = serde_json::from_str(&text).expect("index.json parses");
        let profiles = index["profiles"].as_array().expect("profiles");
        assert!(profiles.len() >= 39, "expected the SADIE II, HUTUBS and Viking packs, found {}", profiles.len());
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut recommended = 0;
        for p in profiles {
            let id = p["id"].as_str().unwrap();
            assert!(ids.insert(id.to_string()), "{}: id repeated", id);
            assert!(names.insert(p["name"].as_str().unwrap().to_string()), "{}: name repeated", id);
            let file = p["file"].as_str().unwrap();
            assert!(is_plain_pack_name(file), "{}: file name", id);
            let bytes = std::fs::read(dir.join(file)).unwrap_or_else(|e| panic!("{}: {}", id, e));
            let v = validate_bytes(&bytes).unwrap_or_else(|e| panic!("{}: {}", id, e));
            assert_eq!(Some(v.sha256.as_str()), p["sha256"].as_str(), "{}: checksum", id);
            assert_eq!(v.info.sample_rate as u64, p["sampleRate"].as_u64().unwrap(), "{}: rate", id);
            assert_eq!(v.info.rings as u64, p["rings"].as_u64().unwrap(), "{}: rings", id);
            assert_eq!(v.info.directions as u64, p["directions"].as_u64().unwrap(), "{}: directions", id);
            for key in ["dataset", "subject", "kind", "licence", "sourceUrl", "attribution"] {
                assert!(!p[key].as_str().unwrap_or("").is_empty(), "{}: {} missing", id, key);
            }
            let itd = p["itdUs"].as_u64().unwrap_or(0);
            assert!((400..=1000).contains(&itd), "{}: ITD {} us is not a head's", id, itd);
            assert!(p["measuredRate"].as_u64().unwrap_or(0) >= 44100 && p["measuredDirections"].as_u64().unwrap_or(0) >= 200, "{}: measurement facts", id);
            if p["recommended"].as_bool() == Some(true) {
                recommended += 1;
                assert_eq!(p["kind"].as_str(), Some("dummy head"), "{}: only dummy heads are recommended", id);
            }
        }
        assert_eq!(recommended, 3, "one recommended profile per bundled dummy-head model besides the built-in KEMAR");
        // Profile ids that settings files already store keep working.
        for id in ["sadie-d1", "sadie-d2", "sadie-h3", "sadie-h20"] {
            assert!(ids.contains(id), "{} missing", id);
        }
    }

    #[test]
    fn import_export_remove_round_trip() {
        let _g = DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let user = temp_dir("user");
        let work = temp_dir("work");
        hrtf_set::set_user_profile_dir(Some(user.clone()));
        let src = work.join("My Ears (v2).hrir");
        std::fs::write(&src, tiny_pack()).unwrap();

        let meta = ImportMeta { licence: Some("CC-BY-4.0".into()), ..Default::default() };
        let p = import(src.to_str().unwrap(), &meta).expect("import");
        assert_eq!(p.id, "user-my-ears-v2");
        assert_eq!(p.origin, Origin::User);
        assert_eq!(p.licence, "CC-BY-4.0");
        assert_eq!(p.directions, 5);
        assert!(user.join("user-my-ears-v2.hrir").is_file());
        // The same content again is refused.
        assert!(import(src.to_str().unwrap(), &meta).unwrap_err().contains("already installed"));
        // It loads through the normal path, checksum included.
        assert!(HrtfSet::for_profile(&p.id, 48000).is_ok());

        // Export: refuses to overwrite unless asked, then round-trips the bytes.
        let out = work.join("exported.hrir");
        export(&p.id, out.to_str().unwrap(), false).expect("export");
        assert_eq!(std::fs::read(&out).unwrap(), tiny_pack());
        assert!(export(&p.id, out.to_str().unwrap(), false).is_err());
        assert!(export(&p.id, out.to_str().unwrap(), true).is_ok());
        assert!(export(hrtf_set::BUILT_IN, work.join("kemar.hrir").to_str().unwrap(), false).is_ok());

        // A changed file fails its checksum on load and on export.
        std::fs::write(user.join("user-my-ears-v2.hrir"), {
            let mut b = tiny_pack();
            let n = b.len();
            b[n - 3] ^= 1;
            b
        })
        .unwrap();
        assert!(HrtfSet::for_profile(&p.id, 44100).err().unwrap_or_default().contains("checksum"));
        assert!(export(&p.id, work.join("x.hrir").to_str().unwrap(), false).unwrap_err().contains("checksum"));

        // Removing: built-in refused, imported removed with its file.
        assert!(remove(hrtf_set::BUILT_IN).is_err());
        remove(&p.id).expect("remove");
        assert!(!user.join("user-my-ears-v2.hrir").exists());
        assert!(hrtf_set::user_profiles().is_empty());
        hrtf_set::set_user_profile_dir(None);
        let _ = std::fs::remove_dir_all(&user);
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn import_rejects_wrong_files() {
        let _g = DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let user = temp_dir("user2");
        let work = temp_dir("work2");
        hrtf_set::set_user_profile_dir(Some(user.clone()));
        let junk = work.join("junk.hrir");
        std::fs::write(&junk, b"not a pack at all").unwrap();
        assert!(import(junk.to_str().unwrap(), &ImportMeta::default()).is_err());
        let big = work.join("big.hrir");
        std::fs::write(&big, vec![0u8; MAX_PACK_BYTES as usize + 1]).unwrap();
        assert!(import(big.to_str().unwrap(), &ImportMeta::default()).unwrap_err().contains("too large"));
        let folder = work.join("folder.hrir");
        std::fs::create_dir_all(&folder).unwrap();
        assert!(import(folder.to_str().unwrap(), &ImportMeta::default()).is_err());
        #[cfg(unix)]
        {
            let good = work.join("good.hrir");
            std::fs::write(&good, tiny_pack()).unwrap();
            let link = work.join("link.hrir");
            std::os::unix::fs::symlink(&good, &link).unwrap();
            assert!(import(link.to_str().unwrap(), &ImportMeta::default()).unwrap_err().contains("Links"));
        }
        // Nothing was installed.
        assert!(std::fs::read_dir(&user).unwrap().next().is_none());
        hrtf_set::set_user_profile_dir(None);
        let _ = std::fs::remove_dir_all(&user);
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn ids_and_names_are_sanitized() {
        assert_eq!(slug("../../Windows/System32"), "windows-system32");
        assert_eq!(slug("ÄÖ"), "profile");
        assert_eq!(slug("A very long name that keeps going and going"), "a-very-long-name-that-keeps-goin");
        assert_eq!(clean_name("  bad\u{7}name\n "), "badname");
        assert!(is_plain_pack_name(&format!("user-{}.hrir", slug("x/y\\z:w"))));
    }
}
