//! SOFA import tests: parity with tools/ear-profiles/build.py on the committed synthetic
//! fixtures (tests/fixtures/sofa, made by its make_fixtures.py), metadata, refusals, and
//! fuzz-style truncation and corruption (which must give an error or a result, never a
//! panic: these tests call the reader without the `catch_unwind` that `import_bytes`
//! adds).

use super::*;

const DENSE: &[u8] = include_bytes!("../../../../tests/fixtures/sofa/synthetic-44k-dense.sofa");
const DENSE_PACK: &[u8] =
    include_bytes!("../../../../tests/fixtures/sofa/synthetic-44k-dense.hrir");
const V0: &[u8] = include_bytes!("../../../../tests/fixtures/sofa/synthetic-48k-v0.sofa");
const V0_PACK: &[u8] = include_bytes!("../../../../tests/fixtures/sofa/synthetic-48k-v0.hrir");

/// Compares a converted pack with the Python pipeline's: the same header and grid, and
/// samples within one step (identical on Linux; a step allows for another platform's
/// maths library). Returns how many samples differ.
fn compare_packs(ours: &[u8], theirs: &[u8]) -> usize {
    assert_eq!(ours.len(), theirs.len(), "pack sizes differ");
    assert_eq!(&ours[..14], &theirs[..14], "headers differ");
    let info = crate::dsp::hrtf_set::inspect(theirs).expect("reference pack is valid");
    // Walk the grid: ring headers and azimuths must match exactly.
    let taps = info.taps as usize;
    let mut p = 14;
    let mut differ = 0;
    for _ in 0..info.rings {
        assert_eq!(
            &ours[p..p + 4],
            &theirs[p..p + 4],
            "ring header at byte {}",
            p
        );
        let count = u16::from_le_bytes([theirs[p + 2], theirs[p + 3]]) as usize;
        p += 4;
        for _ in 0..count {
            assert_eq!(&ours[p..p + 2], &theirs[p..p + 2], "azimuth at byte {}", p);
            p += 2;
            for _ in 0..taps * 2 {
                let a = i16::from_le_bytes([ours[p], ours[p + 1]]) as i32;
                let b = i16::from_le_bytes([theirs[p], theirs[p + 1]]) as i32;
                assert!(
                    (a - b).abs() <= 1,
                    "sample at byte {} differs by {}",
                    p,
                    a - b
                );
                differ += (a != b) as usize;
                p += 2;
            }
        }
    }
    assert_eq!(p, theirs.len());
    differ
}

#[test]
fn dense_fixture_matches_the_python_pipeline() {
    let i = import_bytes(DENSE).expect("the dense fixture imports");
    let differ = compare_packs(&i.pack, DENSE_PACK);
    assert!(
        differ * 1000 <= i.pack.len() / 2,
        "{} samples differ by one step",
        differ
    );
    assert_eq!(
        (
            i.taps,
            i.directions,
            crate::dsp::hrtf_set::inspect(&i.pack).unwrap().rings
        ),
        (80, 53, 5)
    );
    assert_eq!(
        i.facts,
        convert::Facts {
            measured_rate: 44100,
            measured_directions: 97,
            distance_m: 1.5
        }
    );
    assert_eq!(i.position_type, "spherical");
    crate::dsp::hrtf_library::validate_bytes(&i.pack)
        .expect("the converted pack passes the import checks");
}

#[test]
fn v0_fixture_matches_the_python_pipeline() {
    let i = import_bytes(V0).expect("the version 0 fixture imports");
    let differ = compare_packs(&i.pack, V0_PACK);
    assert!(
        differ * 1000 <= i.pack.len() / 2,
        "{} samples differ by one step",
        differ
    );
    assert_eq!(
        (i.facts.measured_directions, i.taps, i.facts.measured_rate),
        (49, 64, 48000)
    );
    assert_eq!(i.position_type, "cartesian");
}

#[test]
fn metadata_comes_from_the_file_only() {
    for bytes in [DENSE, V0] {
        let s = read(bytes).unwrap();
        assert_eq!(s.meta.title, "Synthetic spherical head");
        assert_eq!(s.meta.license, "CC0-1.0");
        assert_eq!(s.meta.database, "Soundstage fixtures");
        assert_eq!(s.meta.listener, "S1");
        assert_eq!(s.meta.conventions, "SimpleFreeFieldHRIR");
        assert_eq!(s.meta.conventions_version, "1.1");
        let g = suggest(&s.meta, "file-stem");
        assert_eq!(g.name, "Synthetic spherical head");
        assert_eq!(g.licence, "CC0-1.0");
        assert_eq!(g.subject, "S1");
        assert_eq!(
            g.attribution,
            "Soundstage tests/fixtures/sofa/make_fixtures.py. Soundstage project"
        );
    }
    // Nothing stated: nothing claimed.
    let g = suggest(&SofaMeta::default(), "my-ears");
    assert_eq!(
        g,
        Suggested {
            name: "my-ears".into(),
            ..Default::default()
        }
    );
    // A long title gives way to database and subject.
    let m = SofaMeta {
        title: "x".repeat(80),
        database: "DB".into(),
        listener: "L7".into(),
        ..Default::default()
    };
    assert_eq!(suggest(&m, "f").name, "DB L7");
}

#[test]
fn unsuitable_files_are_refused_with_a_reason() {
    let cases: [(&[u8], &str); 4] = [
        (
            include_bytes!("../../../../tests/fixtures/sofa/bad-convention.sofa"),
            "SimpleFreeFieldHRTF convention",
        ),
        (
            include_bytes!("../../../../tests/fixtures/sofa/bad-units.sofa"),
            "radian",
        ),
        (
            include_bytes!("../../../../tests/fixtures/sofa/nonzero-delay.sofa"),
            "Data.Delay",
        ),
        (
            include_bytes!("../../../../tests/fixtures/sofa/nan.sofa"),
            "NaN",
        ),
    ];
    for (bytes, want) in cases {
        let e = import_bytes(bytes).expect_err(want);
        assert!(e.contains(want), "expected \"{}\" in: {}", want, e);
    }
    assert!(import_bytes(b"\x89HDF\r\n\x1a\n").is_err());
    assert!(import_bytes(DENSE_PACK)
        .unwrap_err()
        .contains("not a SOFA file"));
    assert!(convert::resample_factors(44_101)
        .unwrap_err()
        .contains("44101 Hz"));
    assert_eq!(convert::resample_factors(44_100), Ok((160, 147)));
}

/// A small deterministic generator for the corruption tests.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Reads (and, when that works, converts) damaged bytes without catch_unwind.
fn survive(bytes: &[u8]) -> bool {
    match read(bytes) {
        Ok(s) => {
            let _ = convert::convert(&s.ir, s.measurements, s.taps, &s.positions, s.rate);
            true
        }
        Err(e) => {
            assert!(!e.is_empty());
            false
        }
    }
}

#[test]
fn truncated_files_never_panic() {
    for file in [DENSE, V0] {
        let full = read(file).unwrap();
        let mut len = 0;
        while len < file.len() {
            // Unused bytes at the end can be cut; then the result must be the same.
            if let Ok(s) = read(&file[..len]) {
                assert_eq!(
                    s.ir, full.ir,
                    "a file cut to {} bytes read differently",
                    len
                );
                assert_eq!(s.positions, full.positions);
            }
            survive(&file[..len]);
            len += 61;
        }
    }
}

#[test]
fn corrupted_files_never_panic() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for file in [DENSE, V0] {
        for round in 0..1500 {
            let mut b = file.to_vec();
            match round % 4 {
                // A few random bytes.
                0 | 1 => {
                    for _ in 0..1 + rng.below(4) {
                        let at = rng.below(b.len());
                        b[at] = rng.next() as u8;
                    }
                }
                // An aligned 8-byte field set to an extreme (addresses, lengths, counts).
                2 => {
                    let at = rng.below(b.len() / 8) * 8;
                    let v: u64 = [u64::MAX, 0, 1 << 40, 0x7fff_ffff, rng.next()][rng.below(5)];
                    let n = 8.min(b.len() - at);
                    b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
                }
                // A 2- or 4-byte field (sizes, counts, versions).
                _ => {
                    let at = rng.below(b.len() - 4);
                    let v = [0xffff_ffffu32, 0, 0x8000, rng.next() as u32][rng.below(4)];
                    let n = if rng.below(2) == 0 { 2 } else { 4 };
                    b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
                }
            }
            survive(&b);
        }
    }
}

/// Heavier corruption run over the files in SOUNDSTAGE_SOFA_FUZZ (a folder of .sofa
/// files), SOUNDSTAGE_SOFA_FUZZ_ROUNDS rounds each (run with --ignored; best in a debug
/// build, which also catches arithmetic overflow).
#[test]
#[ignore]
fn fuzz_folder() {
    let Ok(dir) = std::env::var("SOUNDSTAGE_SOFA_FUZZ") else {
        return;
    };
    let rounds: usize = std::env::var("SOUNDSTAGE_SOFA_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2000);
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for e in std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()) {
        let file = std::fs::read(e.path()).unwrap();
        if file.len() > 4_000_000 || file.len() < 64 {
            continue;
        }
        let mut read_ok = 0;
        for _ in 0..rounds {
            let mut b = file.clone();
            // Corrupt the metadata-heavy start more often than the data.
            let span = if rng.below(3) == 0 {
                b.len()
            } else {
                b.len().min(16384)
            };
            for _ in 0..1 + rng.below(3) {
                let at = rng.below(span.max(1));
                match rng.below(3) {
                    0 => b[at] = rng.next() as u8,
                    1 => b[at] = 0xff,
                    _ => b[at] = b[at].wrapping_add(1),
                }
            }
            read_ok += read(&b).is_ok() as usize;
        }
        println!(
            "{:50} {} of {} damaged copies still read",
            e.file_name().to_string_lossy(),
            read_ok,
            rounds
        );
    }
}

/// Reads and converts every .sofa file in the folder named by SOUNDSTAGE_SOFA_CORPUS and
/// prints what happened (run with --ignored --nocapture); with SOUNDSTAGE_SOFA_OUT set it
/// also writes each pack there, for comparing with tools/ear-profiles/build.py. Not part of
/// the normal run: the files are not in the repository.
#[test]
#[ignore]
fn corpus() {
    let Ok(dir) = std::env::var("SOUNDSTAGE_SOFA_CORPUS") else {
        return;
    };
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sofa"))
        .collect();
    names.sort();
    for p in names {
        let bytes = std::fs::read(&p).unwrap();
        let t = std::time::Instant::now();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        match import_bytes(&bytes) {
            Ok(i) => {
                if let Ok(out) = std::env::var("SOUNDSTAGE_SOFA_OUT") {
                    std::fs::write(
                        std::path::Path::new(&out).join(name.replace(".sofa", ".hrir")),
                        &i.pack,
                    )
                    .unwrap();
                }
                let v = crate::dsp::hrtf_library::validate_bytes(&i.pack).map(|_| ());
                println!(
                    "OK   {:45} taps={} directions={} {:?} checks={:?} {:.2}s",
                    name,
                    i.taps,
                    i.directions,
                    i.facts,
                    v,
                    t.elapsed().as_secs_f64()
                );
            }
            Err(e) => println!("ERR  {:45} {} ({:.2}s)", name, e, t.elapsed().as_secs_f64()),
        }
    }
}
