//! Personalised calibration: a guided listening test that helps choose the ear profile
//! (measured HRTF set) whose cues work best for the listener. It does not create or
//! measure a personal HRTF; it compares the profiles that are already installed.
//! docs/calibration.md describes the method and its limits.
//!
//! A session is a list of trials. Each trial plays short pink-noise bursts (signals.rs)
//! through the measured renderer from one target direction, with head tracking off so the
//! direction stays fixed relative to the head, using one of the compared profiles. The
//! listener answers where they heard it. Trials come in one block per profile, blocks and
//! trials within them in random order, and the listener is not told which profile plays
//! (a blind comparison). Every profile gets the same targets. scoring.rs turns the answers
//! into per-profile scores, uncertainty and, only with enough evidence, a recommendation.
//!
//! This module is pure state and file handling; the app (service/app/calib_cmds.rs) plays
//! the trials through the engine's test-sound path.

pub mod scoring;
pub mod signals;

use scoring::{Dir, DistanceBin, ProfileScore, Recommendation, TrialRecord};
use serde_json::{json, Value};
use signals::CalibSignal;
use std::path::{Path, PathBuf};

pub const MIN_TRIALS: usize = 4;
pub const MAX_TRIALS: usize = 60;
pub const DEFAULT_TRIALS: usize = 16;
pub const MAX_PROFILES: usize = 6;
pub const DEFAULT_PROFILES: usize = 4;
/// Saved runs kept in the calibration folder; older ones are deleted.
pub const MAX_HISTORY: usize = 50;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const FILE_KIND: &str = "SoundstageCalibration";
pub const FILE_VERSION: u32 = 1;
/// Distances that stand for "near" and "far" (metres; 2 m is the reference level).
pub const NEAR_M: f64 = 1.0;
pub const FAR_M: f64 = 4.0;

/// The honesty note shown with every result.
pub const DISCLAIMER: &str = "This test compares the ear profiles that are installed and suggests the one that worked best for you. It does not measure your ears or create a personal HRTF.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestKind {
    FrontBack,
    Elevation,
    Lateral,
    Distance,
}

pub const ALL_TESTS: [TestKind; 4] = [
    TestKind::FrontBack,
    TestKind::Elevation,
    TestKind::Lateral,
    TestKind::Distance,
];

/// One target of a test: a direction, and for the distance test the distance band.
type TargetDir = (Dir, Option<DistanceBin>);

impl TestKind {
    pub fn code(self) -> &'static str {
        match self {
            TestKind::FrontBack => "frontBack",
            TestKind::Elevation => "elevation",
            TestKind::Lateral => "lateral",
            TestKind::Distance => "distance",
        }
    }
    pub fn from_code(s: &str) -> Option<TestKind> {
        ALL_TESTS.iter().copied().find(|t| t.code() == s)
    }

    /// The target directions of this test.
    fn targets(self) -> Vec<TargetDir> {
        let d = |az, el| (Dir::new(az, el), None);
        match self {
            // Mirror pairs across the ear axis: 30 vs 150 degrees on each side.
            TestKind::FrontBack => vec![d(30.0, 0.0), d(-150.0, 0.0), d(-30.0, 0.0), d(150.0, 0.0)],
            // Above and below ahead, and raised to the side.
            TestKind::Elevation => vec![d(0.0, 30.0), d(0.0, -30.0), d(60.0, 40.0)],
            TestKind::Lateral => vec![d(90.0, 0.0), d(-90.0, 0.0), d(-60.0, 0.0)],
            TestKind::Distance => vec![
                (Dir::new(-20.0, 0.0), Some(DistanceBin::Near)),
                (Dir::new(-20.0, 0.0), Some(DistanceBin::Far)),
            ],
        }
    }
}

/// One target: what plays and where.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub test: TestKind,
    pub dir: Dir,
    pub distance: Option<DistanceBin>,
    /// Same key, same target (used for consistency across repeats).
    pub key: usize,
}

/// The targets of the chosen tests, interleaved (one of each test in turn) so a short run
/// still covers every test.
pub fn target_set(tests: &[TestKind]) -> Vec<Target> {
    let lists: Vec<(TestKind, Vec<TargetDir>)> = tests.iter().map(|&t| (t, t.targets())).collect();
    let longest = lists.iter().map(|(_, l)| l.len()).max().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..longest {
        for (test, list) in &lists {
            if let Some(&(dir, distance)) = list.get(i) {
                let key = out.len();
                out.push(Target {
                    test: *test,
                    dir,
                    distance,
                    key,
                });
            }
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    pub index: usize,
    pub block: usize,
    pub profile: String,
    pub target: Target,
    pub seed: u64,
    pub answer: Option<Dir>,
    pub answer_distance: Option<DistanceBin>,
}

impl Trial {
    pub fn signal(&self) -> CalibSignal {
        let distance_m = match self.target.distance {
            Some(DistanceBin::Near) => NEAR_M,
            Some(DistanceBin::Far) => FAR_M,
            None => crate::dsp::layouts::REFERENCE_DISTANCE,
        };
        CalibSignal {
            distance_m,
            gain_db: 0.0,
            seed: self.seed,
        }
    }
}

/// Fisher-Yates with the engine's small deterministic generator.
fn shuffle<T>(v: &mut [T], rng: &mut crate::dsp::Rng) {
    for i in (1..v.len()).rev() {
        let j = ((rng.next_f64() * (i + 1) as f64) as usize).min(i);
        v.swap(i, j);
    }
}

/// The settings a session was started with.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub profiles: Vec<String>,
    pub trials_per_profile: usize,
    pub tests: Vec<TestKind>,
}

impl Plan {
    /// Checks a plan against the installed profiles.
    pub fn validate(&self, installed: &[String]) -> Result<(), String> {
        if self.profiles.is_empty() {
            return Err("Choose at least one ear profile to test.".into());
        }
        if self.profiles.len() > MAX_PROFILES {
            return Err(format!(
                "Compare at most {} ear profiles at once.",
                MAX_PROFILES
            ));
        }
        for (i, p) in self.profiles.iter().enumerate() {
            if !installed.contains(p) {
                return Err(format!("unknown ear profile: {}", p));
            }
            if self.profiles[..i].contains(p) {
                return Err(format!("ear profile listed twice: {}", p));
            }
        }
        if !(MIN_TRIALS..=MAX_TRIALS).contains(&self.trials_per_profile) {
            return Err(format!(
                "\"trials\" must be {} to {} per profile.",
                MIN_TRIALS, MAX_TRIALS
            ));
        }
        if self.tests.is_empty() {
            return Err("Choose at least one test.".into());
        }
        Ok(())
    }
}

/// "Top 4": the current profile first, then the "Recommended to start" profiles (one per
/// dummy-head model, built-in first) in list order, then the built-in one, then the others
/// in list order, up to `count`. With a long list this compares distinct heads instead of
/// whatever happens to follow the built-in profile.
pub fn default_profiles(
    current: &str,
    installed: &[String],
    recommended: &[String],
    count: usize,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let builtin = crate::dsp::hrtf_set::BUILT_IN.to_string();
    let starters = installed
        .iter()
        .filter(|p| recommended.contains(p))
        .cloned();
    for p in std::iter::once(current.to_string())
        .chain(starters)
        .chain(std::iter::once(builtin))
        .chain(installed.iter().cloned())
    {
        if out.len() >= count {
            break;
        }
        if installed.contains(&p) && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub started_at: u64,
    pub plan: Plan,
    pub seed: u64,
    pub trials: Vec<Trial>,
    /// The trial being played or answered.
    pub current: usize,
    pub finished: bool,
}

impl Session {
    pub fn new(plan: Plan, seed: u64, now: u64) -> Session {
        let mut rng = crate::dsp::Rng::new(seed);
        let targets = target_set(&plan.tests);
        let mut blocks: Vec<usize> = (0..plan.profiles.len()).collect();
        shuffle(&mut blocks, &mut rng);
        let mut trials = Vec::new();
        for (block, &p) in blocks.iter().enumerate() {
            // Every profile hears the same targets, in its own random order.
            let mut chosen: Vec<Target> = (0..plan.trials_per_profile)
                .map(|i| targets[i % targets.len()])
                .collect();
            shuffle(&mut chosen, &mut rng);
            for target in chosen {
                let index = trials.len();
                trials.push(Trial {
                    index,
                    block,
                    profile: plan.profiles[p].clone(),
                    target,
                    seed: seed ^ ((index as u64 + 1) * 0x9E37_79B9),
                    answer: None,
                    answer_distance: None,
                });
            }
        }
        let id = format!(
            "{}-{:04x}",
            crate::service::settings::utc_stamp(now),
            seed & 0xFFFF
        );
        Session {
            id,
            started_at: now,
            plan,
            seed,
            trials,
            current: 0,
            finished: false,
        }
    }

    pub fn current_trial(&self) -> Option<&Trial> {
        if self.finished {
            None
        } else {
            self.trials.get(self.current)
        }
    }

    pub fn answered(&self) -> usize {
        self.trials.iter().filter(|t| t.answer.is_some()).count()
    }

    /// Records the answer for the current trial (it may be changed until `next`).
    pub fn answer(
        &mut self,
        trial: usize,
        dir: Dir,
        distance: Option<DistanceBin>,
    ) -> Result<(), String> {
        if self.finished {
            return Err("The calibration has finished.".into());
        }
        if trial != self.current {
            return Err(format!(
                "Trial {} is not the current one (that is {}).",
                trial, self.current
            ));
        }
        if !dir.azimuth.is_finite()
            || !dir.elevation.is_finite()
            || !(-90.0..=90.0).contains(&dir.elevation)
        {
            return Err("\"elevation\" must be -90 to 90 degrees.".into());
        }
        let t = &mut self.trials[trial];
        let az = ((dir.azimuth + 180.0).rem_euclid(360.0)) - 180.0;
        if t.target.distance.is_some() && distance.is_none() {
            return Err(
                "This trial also asks whether the sound was near or far (\"distanceBin\").".into(),
            );
        }
        t.answer = Some(Dir::new(az, dir.elevation));
        t.answer_distance = if t.target.distance.is_some() {
            distance
        } else {
            None
        };
        Ok(())
    }

    /// Moves to the next trial; returns false (and marks the session finished) after the
    /// last. An unanswered trial is skipped and does not count.
    pub fn next(&mut self) -> bool {
        if self.finished {
            return false;
        }
        if self.current + 1 >= self.trials.len() {
            self.finished = true;
            return false;
        }
        self.current += 1;
        true
    }

    pub fn records(&self) -> Vec<TrialRecord> {
        self.trials
            .iter()
            .map(|t| TrialRecord {
                profile: t.profile.clone(),
                target_key: t.target.key,
                target: t.target.dir,
                target_distance: t.target.distance,
                answer: t.answer,
                answer_distance: t.answer_distance,
            })
            .collect()
    }

    pub fn evaluate(&self) -> (Vec<ProfileScore>, Recommendation) {
        scoring::evaluate(&self.plan.profiles, &self.records(), self.seed)
    }

    pub fn result_json(&self, profile_name: &dyn Fn(&str) -> String) -> Value {
        let (scores, rec) = self.evaluate();
        json!({
            "id": self.id,
            "finished": self.finished,
            "answered": self.answered(),
            "trials": self.trials.len(),
            "profiles": scores.iter().map(|s| {
                let mut v = s.to_json();
                v["name"] = json!(profile_name(&s.profile));
                v
            }).collect::<Vec<_>>(),
            "recommendation": rec.to_json(),
            "minTrialsPerProfile": scoring::MIN_TRIALS_PER_PROFILE,
            "disclaimer": DISCLAIMER,
        })
    }

    /// What the app may show while the test runs: progress and what to answer, never the
    /// target or which profile plays.
    pub fn progress_json(&self) -> Value {
        let cur = self.current_trial();
        json!({
            "id": self.id,
            "trial": cur.map(|t| t.index),
            "total": self.trials.len(),
            "block": cur.map(|t| t.block),
            "blocks": self.plan.profiles.len(),
            "answered": self.answered(),
            "currentAnswered": cur.map(|t| t.answer.is_some()),
            "asksDistance": cur.map(|t| t.target.distance.is_some()),
            "test": cur.map(|t| t.target.test.code()),
            "finished": self.finished,
            "profiles": self.plan.profiles.len(),
            "tests": self.plan.tests.iter().map(|t| t.code()).collect::<Vec<_>>(),
            "trialsPerProfile": self.plan.trials_per_profile,
        })
    }

    /// The whole run as saved in the history file.
    pub fn to_file_json(&self, finished_at: u64, profile_name: &dyn Fn(&str) -> String) -> Value {
        let dir = |d: &Dir| json!({ "azimuth": d.azimuth, "elevation": d.elevation });
        json!({
            "kind": FILE_KIND,
            "version": FILE_VERSION,
            "id": self.id,
            "startedAt": self.started_at,
            "finishedAt": finished_at,
            "completed": self.finished,
            "seed": self.seed,
            "profiles": self.plan.profiles,
            "tests": self.plan.tests.iter().map(|t| t.code()).collect::<Vec<_>>(),
            "trialsPerProfile": self.plan.trials_per_profile,
            "trials": self.trials.iter().map(|t| json!({
                "index": t.index,
                "block": t.block,
                "profile": t.profile,
                "test": t.target.test.code(),
                "targetKey": t.target.key,
                "target": dir(&t.target.dir),
                "targetDistance": t.target.distance.map(|d| d.code()),
                "answer": t.answer.as_ref().map(dir),
                "answerDistance": t.answer_distance.map(|d| d.code()),
            })).collect::<Vec<_>>(),
            "result": self.result_json(profile_name),
        })
    }
}

// ------------------------------------------------------------------------- history

/// %AppData%\Soundstage\calibration (next to settings.json).
pub fn history_dir() -> Option<PathBuf> {
    crate::service::settings::file_path().and_then(|p| p.parent().map(|d| d.join("calibration")))
}

fn is_history_name(name: &str) -> bool {
    name.starts_with("calib-")
        && name.ends_with(".json")
        && name.len() < 80
        && name[6..name.len() - 5]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// History file names in `dir`, oldest first (names start with a UTC time stamp).
pub fn history_files(dir: &Path) -> Vec<PathBuf> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter(|n| is_history_name(n))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.into_iter().map(|n| dir.join(n)).collect()
}

/// Writes a run and trims the folder to MAX_HISTORY runs. Returns the file written.
pub fn save_history(dir: &Path, id: &str, doc: &Value) -> Result<PathBuf, String> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("bad calibration id".into());
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Could not create the calibration folder: {}", e))?;
    let path = dir.join(format!("calib-{}.json", id));
    let text = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .map_err(|e| format!("Could not save the calibration result: {}", e))?;
    std::fs::rename(&tmp, &path)
        .map_err(|e| format!("Could not save the calibration result: {}", e))?;
    let files = history_files(dir);
    if files.len() > MAX_HISTORY {
        for old in &files[..files.len() - MAX_HISTORY] {
            if let Err(e) = std::fs::remove_file(old) {
                crate::service::protocol::log(&format!(
                    "could not remove old calibration result {}: {}",
                    old.display(),
                    e
                ));
            }
        }
    }
    Ok(path)
}

/// Reads one saved run by id.
pub fn read_history(dir: &Path, id: &str) -> Result<Value, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(format!("No saved calibration with id \"{}\".", id));
    }
    let path = dir.join(format!("calib-{}.json", id));
    let meta = std::fs::metadata(&path)
        .map_err(|_| format!("No saved calibration with id \"{}\".", id))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err("The saved calibration file is too large.".into());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("Could not read the saved calibration: {}", e))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|_| "The saved calibration file is damaged.".to_string())?;
    if doc.get("kind").and_then(Value::as_str) != Some(FILE_KIND) {
        return Err("That file is not a Soundstage calibration.".into());
    }
    Ok(doc)
}

/// Short summaries of the saved runs, newest first.
pub fn history_summaries(dir: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    for path in history_files(dir).iter().rev() {
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("calib-"))
        else {
            continue;
        };
        match read_history(dir, id) {
            Ok(doc) => out.push(json!({
                "id": id,
                "startedAt": doc.get("startedAt"),
                "finishedAt": doc.get("finishedAt"),
                "completed": doc.get("completed"),
                "profiles": doc.get("profiles"),
                "answered": doc["result"].get("answered"),
                "trials": doc["result"].get("trials"),
                "recommendation": doc["result"].get("recommendation"),
            })),
            Err(e) => out.push(json!({ "id": id, "error": e })),
        }
    }
    out
}

/// The profiles a saved run compared (for applying its recommendation).
pub fn history_profiles(doc: &Value) -> Vec<String> {
    doc.get("profiles")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(profiles: &[&str], n: usize, tests: &[TestKind]) -> Plan {
        Plan {
            profiles: profiles.iter().map(|s| s.to_string()).collect(),
            trials_per_profile: n,
            tests: tests.to_vec(),
        }
    }

    #[test]
    fn target_set_interleaves_tests_with_unique_keys() {
        let t = target_set(&ALL_TESTS);
        assert_eq!(t.len(), 12);
        assert_eq!(t[0].test, TestKind::FrontBack);
        assert_eq!(t[1].test, TestKind::Elevation);
        assert_eq!(t[2].test, TestKind::Lateral);
        assert_eq!(t[3].test, TestKind::Distance);
        for (i, x) in t.iter().enumerate() {
            assert_eq!(x.key, i);
        }
        assert!(t
            .iter()
            .filter(|x| x.test == TestKind::Distance)
            .all(|x| x.distance.is_some()));
        assert_eq!(target_set(&[TestKind::Lateral]).len(), 3);
    }

    #[test]
    fn sessions_are_blocked_blind_and_fair() {
        let s = Session::new(plan(&["a", "b", "c"], 16, &ALL_TESTS), 99, 1_766_000_000);
        assert_eq!(s.trials.len(), 48);
        // Blocks are contiguous and each holds one profile.
        for b in 0..3 {
            let block: Vec<&Trial> = s.trials.iter().filter(|t| t.block == b).collect();
            assert_eq!(block.len(), 16);
            assert!(block.iter().all(|t| t.profile == block[0].profile));
        }
        // Every profile gets the same multiset of targets.
        let keys = |p: &str| {
            let mut k: Vec<usize> = s
                .trials
                .iter()
                .filter(|t| t.profile == p)
                .map(|t| t.target.key)
                .collect();
            k.sort();
            k
        };
        assert_eq!(keys("a"), keys("b"));
        assert_eq!(keys("b"), keys("c"));
        // 16 trials over 12 targets: four targets repeat.
        let ka = keys("a");
        assert_eq!(ka.windows(2).filter(|w| w[0] == w[1]).count(), 4);
        // Deterministic for a seed, different for another.
        assert_eq!(
            Session::new(plan(&["a", "b", "c"], 16, &ALL_TESTS), 99, 1_766_000_000),
            s
        );
        assert_ne!(
            Session::new(plan(&["a", "b", "c"], 16, &ALL_TESTS), 98, 1_766_000_000).trials,
            s.trials
        );
        // Progress never reveals the target or the profile.
        let p = s.progress_json().to_string();
        assert!(!p.contains("\"a\"") && !p.contains("azimuth"));
    }

    #[test]
    fn answering_and_advancing() {
        let mut s = Session::new(
            plan(&["a", "b"], 4, &[TestKind::Distance, TestKind::Lateral]),
            5,
            0,
        );
        assert!(s.answer(1, Dir::new(0.0, 0.0), None).is_err());
        assert!(s.answer(0, Dir::new(0.0, 120.0), None).is_err());
        let asks_distance = s.current_trial().unwrap().target.distance.is_some();
        if asks_distance {
            assert!(s.answer(0, Dir::new(10.0, 0.0), None).is_err());
        }
        s.answer(0, Dir::new(190.0, 5.0), Some(DistanceBin::Near))
            .unwrap();
        let a = s.trials[0].answer.unwrap();
        assert!((a.azimuth - -170.0).abs() < 1e-9);
        assert_eq!(s.trials[0].answer_distance.is_some(), asks_distance);
        let mut steps = 0;
        while s.next() {
            steps += 1;
        }
        assert_eq!(steps, 7);
        assert!(s.finished);
        assert!(s.current_trial().is_none());
        assert!(!s.next());
        assert!(s.answer(7, Dir::new(0.0, 0.0), None).is_err());
        assert_eq!(s.answered(), 1);
        let (scores, rec) = s.evaluate();
        assert_eq!(scores.len(), 2);
        assert!(rec.profile.is_none());
    }

    #[test]
    fn plans_are_validated() {
        let installed = vec!["a".to_string(), "b".to_string()];
        assert!(plan(&["a", "b"], 16, &ALL_TESTS)
            .validate(&installed)
            .is_ok());
        assert!(plan(&[], 16, &ALL_TESTS).validate(&installed).is_err());
        assert!(plan(&["a", "z"], 16, &ALL_TESTS)
            .validate(&installed)
            .unwrap_err()
            .contains("unknown ear profile"));
        assert!(plan(&["a", "a"], 16, &ALL_TESTS)
            .validate(&installed)
            .is_err());
        assert!(plan(&["a"], 3, &ALL_TESTS).validate(&installed).is_err());
        assert!(plan(&["a"], 61, &ALL_TESTS).validate(&installed).is_err());
        assert!(plan(&["a"], 16, &[]).validate(&installed).is_err());
        let many: Vec<String> = (0..7).map(|i| format!("p{}", i)).collect();
        let p = Plan {
            profiles: many.clone(),
            trials_per_profile: 8,
            tests: ALL_TESTS.to_vec(),
        };
        assert!(p.validate(&many).is_err());
    }

    #[test]
    fn default_profiles_start_with_the_current_one() {
        let builtin = crate::dsp::hrtf_set::BUILT_IN.to_string();
        let installed = vec![
            builtin.clone(),
            "x".into(),
            "y".into(),
            "z".into(),
            "w".into(),
        ];
        // Nothing marked recommended: current, built-in, then list order.
        let d = default_profiles("y", &installed, &[], 4);
        assert_eq!(
            d,
            vec!["y".to_string(), builtin.clone(), "x".into(), "z".into()]
        );
        let d = default_profiles("gone", &installed, &[], 2);
        assert_eq!(d, vec![builtin.clone(), "x".to_string()]);
        // Recommended ones come right after the current one, in list order.
        let rec = vec![builtin.clone(), "w".to_string(), "z".to_string()];
        let d = default_profiles("x", &installed, &rec, 4);
        assert_eq!(
            d,
            vec!["x".to_string(), builtin.clone(), "z".into(), "w".into()]
        );
        let d = default_profiles("w", &installed, &rec, 4);
        assert_eq!(
            d,
            vec!["w".to_string(), builtin.clone(), "z".into(), "x".into()]
        );
        // An uninstalled recommendation is skipped.
        let d = default_profiles(
            "gone",
            &installed,
            &["nope".to_string(), "y".to_string()],
            3,
        );
        assert_eq!(d, vec!["y".to_string(), builtin, "x".into()]);
    }

    #[test]
    fn signals_follow_the_target_distance() {
        let s = Session::new(plan(&["a"], 12, &ALL_TESTS), 3, 0);
        for t in &s.trials {
            let sig = t.signal();
            match t.target.distance {
                Some(DistanceBin::Near) => assert_eq!(sig.distance_m, NEAR_M),
                Some(DistanceBin::Far) => assert_eq!(sig.distance_m, FAR_M),
                None => assert_eq!(sig.distance_m, 2.0),
            }
        }
    }

    #[test]
    fn history_is_saved_bounded_and_read_back() {
        let dir =
            std::env::temp_dir().join(format!("soundstage-calib-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let name = |id: &str| id.to_string();
        let mut s = Session::new(
            plan(&["a", "b"], 4, &[TestKind::Lateral]),
            11,
            1_766_000_000,
        );
        s.answer(0, Dir::new(90.0, 0.0), None).unwrap();
        let doc = s.to_file_json(1_766_000_100, &name);
        let path = save_history(&dir, &s.id, &doc).unwrap();
        assert!(path.exists());
        let back = read_history(&dir, &s.id).unwrap();
        assert_eq!(back["trials"].as_array().unwrap().len(), 8);
        assert_eq!(
            history_profiles(&back),
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(read_history(&dir, "../settings").is_err());
        assert!(read_history(&dir, "nope").is_err());
        for i in 0..MAX_HISTORY + 3 {
            save_history(&dir, &format!("20000101-0000{:02}-{:04x}", i % 60, i), &doc).unwrap();
        }
        assert_eq!(history_files(&dir).len(), MAX_HISTORY);
        // The newest (the session saved first has a 2025 stamp) survives.
        assert!(history_files(&dir)
            .iter()
            .any(|p| p.to_string_lossy().contains(&s.id)));
        let summaries = history_summaries(&dir);
        assert_eq!(summaries.len(), MAX_HISTORY);
        assert_eq!(summaries[0]["id"], json!(s.id));
        assert!(save_history(&dir, "../x", &doc).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
