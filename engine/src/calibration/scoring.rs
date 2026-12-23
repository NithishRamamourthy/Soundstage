//! Scoring a calibration run: how well each ear profile let the listener place the test
//! sounds, with honest uncertainty. Everything here is pure and deterministic.
//!
//! Per trial:
//! - angular error: the great-circle angle between the target and the answer;
//! - front/back confusion: the answer is in the other front/back hemisphere, closer to
//!   the target's front/back mirror image than to the target, and on about the same
//!   left/right position (lateral angles within 45 degrees, since a reversal mirrors about
//!   the ear axis); targets within 10 degrees of the ear axis are not counted, since they
//!   have no meaningful mirror;
//! - up/down confusion: likewise for the up/down mirror, for targets at least 15 degrees
//!   above or below the horizon;
//! - lateral error: the difference in lateral angle (left/right position on the
//!   interaural axis), which ignores front/back confusions;
//! - distance: whether the near/far answer matches.
//!
//! Per profile, a trial quality q = 1 - error/180 (with distance trials 75 % direction and
//! 25 % the near/far answer, since a dry headphone signal cues distance mainly by level,
//! which does not depend on the ear profile). The suitability score is 100 x mean q.
//! Uncertainty: a 90 % percentile bootstrap interval of the score, Wilson intervals for
//! the confusion rates, and for the recommendation the bootstrap probability that the best
//! profile really scores higher than each other one. A profile is recommended only when
//! every compared profile has enough answered trials and that probability is at least
//! 0.9; otherwise the result says there is not enough evidence.

use crate::dsp::Rng;
use serde_json::{json, Value};

/// Answered trials each compared profile needs before a recommendation is made.
pub const MIN_TRIALS_PER_PROFILE: usize = 8;
/// Probability that the best profile beats the runner-up required to recommend it.
pub const RECOMMEND_PROBABILITY: f64 = 0.90;
pub const BOOTSTRAP_ROUNDS: usize = 2000;
/// Targets this close to the ear axis (degrees) have no front/back mirror worth scoring.
pub const FRONT_BACK_EXCLUSION_DEG: f64 = 10.0;
/// Targets at least this far above or below the horizon count for up/down confusions.
pub const UP_DOWN_MIN_ELEVATION_DEG: f64 = 15.0;
/// A front/back reversal keeps the left/right position; answers further off sideways than
/// this are a different error.
pub const REVERSAL_LATERAL_TOLERANCE_DEG: f64 = 45.0;
const Z90: f64 = 1.6448536269514722;

/// A direction in head coordinates: azimuth degrees (positive right, 0 ahead), elevation
/// degrees (positive up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dir {
    pub azimuth: f64,
    pub elevation: f64,
}

impl Dir {
    pub fn new(azimuth: f64, elevation: f64) -> Dir {
        Dir { azimuth, elevation }
    }

    /// Unit vector: x right, y up, z ahead (as dsp::to_head_frame).
    pub fn vector(self) -> (f64, f64, f64) {
        let (a, e) = (self.azimuth.to_radians(), self.elevation.to_radians());
        (a.sin() * e.cos(), e.sin(), a.cos() * e.cos())
    }

    fn from_vector(v: (f64, f64, f64)) -> Dir {
        let el = v.1.clamp(-1.0, 1.0).asin().to_degrees();
        let az = v.0.atan2(v.2).to_degrees();
        Dir {
            azimuth: az,
            elevation: el,
        }
    }

    /// The front/back mirror (same lateral angle and elevation, other hemisphere).
    pub fn front_back_mirror(self) -> Dir {
        let (x, y, z) = self.vector();
        Dir::from_vector((x, y, -z))
    }

    pub fn up_down_mirror(self) -> Dir {
        let (x, y, z) = self.vector();
        Dir::from_vector((x, -y, z))
    }

    /// Lateral angle in degrees: -90 (left ear) .. 90 (right ear).
    pub fn lateral(self) -> f64 {
        self.vector().0.clamp(-1.0, 1.0).asin().to_degrees()
    }
}

/// Great-circle angle between two directions, degrees 0..180.
pub fn angle_between(a: Dir, b: Dir) -> f64 {
    let (p, q) = (a.vector(), b.vector());
    (p.0 * q.0 + p.1 * q.1 + p.2 * q.2)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

/// Whether an answer is a front/back confusion of a target; None when the target is not
/// eligible (too close to the ear axis).
pub fn front_back_confusion(target: Dir, answer: Dir) -> Option<bool> {
    let tz = target.vector().2;
    if tz.abs() < FRONT_BACK_EXCLUSION_DEG.to_radians().sin() {
        return None;
    }
    let az = answer.vector().2;
    let same_side = (answer.lateral() - target.lateral()).abs() <= REVERSAL_LATERAL_TOLERANCE_DEG;
    Some(
        tz * az < 0.0
            && same_side
            && angle_between(answer, target.front_back_mirror()) < angle_between(answer, target),
    )
}

/// Whether an answer is an up/down confusion; None for targets near the horizon.
pub fn up_down_confusion(target: Dir, answer: Dir) -> Option<bool> {
    if target.elevation.abs() < UP_DOWN_MIN_ELEVATION_DEG {
        return None;
    }
    let (ty, ay) = (target.vector().1, answer.vector().1);
    Some(
        ty * ay < 0.0
            && angle_between(answer, target.up_down_mirror()) < angle_between(answer, target),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistanceBin {
    Near,
    Far,
}

impl DistanceBin {
    pub fn code(self) -> &'static str {
        match self {
            DistanceBin::Near => "near",
            DistanceBin::Far => "far",
        }
    }
    pub fn from_code(s: &str) -> Option<DistanceBin> {
        match s {
            "near" => Some(DistanceBin::Near),
            "far" => Some(DistanceBin::Far),
            _ => None,
        }
    }
}

/// One trial as scoring sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct TrialRecord {
    pub profile: String,
    /// Same key = same target (for consistency across repeats).
    pub target_key: usize,
    pub target: Dir,
    pub target_distance: Option<DistanceBin>,
    pub answer: Option<Dir>,
    pub answer_distance: Option<DistanceBin>,
}

impl TrialRecord {
    /// Trial quality in 0..1, or None if unanswered.
    pub fn quality(&self) -> Option<f64> {
        let answer = self.answer?;
        let dir = 1.0 - angle_between(self.target, answer) / 180.0;
        Some(match self.target_distance {
            None => dir,
            Some(t) => {
                0.75 * dir
                    + 0.25
                        * if self.answer_distance == Some(t) {
                            1.0
                        } else {
                            0.0
                        }
            }
        })
    }
}

/// A proportion with its 90 % Wilson interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    pub count: usize,
    pub total: usize,
}

impl Rate {
    pub fn value(&self) -> Option<f64> {
        (self.total > 0).then(|| self.count as f64 / self.total as f64)
    }

    pub fn wilson(&self) -> Option<(f64, f64)> {
        if self.total == 0 {
            return None;
        }
        let n = self.total as f64;
        let p = self.count as f64 / n;
        let z2 = Z90 * Z90;
        let centre = (p + z2 / (2.0 * n)) / (1.0 + z2 / n);
        let half = Z90 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / (1.0 + z2 / n);
        Some(((centre - half).max(0.0), (centre + half).min(1.0)))
    }

    pub fn to_json(&self) -> Value {
        json!({ "count": self.count, "total": self.total, "rate": self.value(), "ci90": self.wilson().map(|(a, b)| [a, b]) })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProfileScore {
    pub profile: String,
    pub trials: usize,
    pub answered: usize,
    pub mean_angular_error: Option<f64>,
    pub median_angular_error: Option<f64>,
    pub mean_lateral_error: Option<f64>,
    pub front_back: Rate,
    pub up_down: Rate,
    pub distance: Rate,
    /// Mean angle between answers to the same target (degrees), when targets repeated.
    pub consistency: Option<f64>,
    /// 0..100.
    pub score: Option<f64>,
    /// 90 % bootstrap interval of the score.
    pub score_ci90: Option<(f64, f64)>,
    qualities: Vec<f64>,
}

impl ProfileScore {
    pub fn to_json(&self) -> Value {
        json!({
            "profile": self.profile,
            "trials": self.trials,
            "answered": self.answered,
            "meanAngularErrorDeg": self.mean_angular_error,
            "medianAngularErrorDeg": self.median_angular_error,
            "meanLateralErrorDeg": self.mean_lateral_error,
            "frontBackConfusion": self.front_back.to_json(),
            "upDownConfusion": self.up_down.to_json(),
            "distanceCorrect": self.distance.to_json(),
            "consistencyDeg": self.consistency,
            "score": self.score,
            "scoreCi90": self.score_ci90.map(|(a, b)| [a, b]),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recommendation {
    /// The recommended profile, only when the evidence is adequate.
    pub profile: Option<String>,
    /// The profile with the highest score, recommended or not.
    pub leader: Option<String>,
    /// Bootstrap probability that the leader beats every other profile (the smallest of
    /// its pairwise probabilities).
    pub probability: Option<f64>,
    /// "adequate" or "insufficient".
    pub evidence: &'static str,
    pub message: String,
}

impl Recommendation {
    pub fn to_json(&self) -> Value {
        json!({ "profile": self.profile, "leader": self.leader, "probability": self.probability, "evidence": self.evidence, "message": self.message })
    }
}

fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

fn median(v: &[f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let m = s.len() / 2;
    Some(if s.len() % 2 == 0 {
        (s[m - 1] + s[m]) / 2.0
    } else {
        s[m]
    })
}

/// Bootstrap means of `v` (resampled with replacement), deterministic for a seed.
fn bootstrap_means(v: &[f64], rounds: usize, seed: u64) -> Vec<f64> {
    if v.is_empty() {
        return Vec::new();
    }
    let mut rng = Rng::new(seed);
    (0..rounds)
        .map(|_| {
            let mut sum = 0.0;
            for _ in 0..v.len() {
                let i = ((rng.next_f64() * v.len() as f64) as usize).min(v.len() - 1);
                sum += v[i];
            }
            sum / v.len() as f64
        })
        .collect()
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

/// Scores one profile's trials.
pub fn score_profile(profile: &str, trials: &[&TrialRecord], seed: u64) -> ProfileScore {
    let answered: Vec<&&TrialRecord> = trials.iter().filter(|t| t.answer.is_some()).collect();
    let errors: Vec<f64> = answered
        .iter()
        .map(|t| angle_between(t.target, t.answer.unwrap_or(t.target)))
        .collect();
    let laterals: Vec<f64> = answered
        .iter()
        .map(|t| (t.target.lateral() - t.answer.unwrap_or(t.target).lateral()).abs())
        .collect();
    let mut fb = Rate { count: 0, total: 0 };
    let mut ud = Rate { count: 0, total: 0 };
    let mut dist = Rate { count: 0, total: 0 };
    for t in &answered {
        let a = t.answer.unwrap_or(t.target);
        if let Some(c) = front_back_confusion(t.target, a) {
            fb.total += 1;
            fb.count += c as usize;
        }
        if let Some(c) = up_down_confusion(t.target, a) {
            ud.total += 1;
            ud.count += c as usize;
        }
        if let Some(d) = t.target_distance {
            dist.total += 1;
            dist.count += (t.answer_distance == Some(d)) as usize;
        }
    }
    // Consistency: answers to the same target, pairwise.
    let mut keys: Vec<usize> = answered.iter().map(|t| t.target_key).collect();
    keys.sort_unstable();
    keys.dedup();
    let mut spreads = Vec::new();
    for k in keys {
        let group: Vec<Dir> = answered
            .iter()
            .filter(|t| t.target_key == k)
            .filter_map(|t| t.answer)
            .collect();
        let mut pairs = Vec::new();
        for i in 0..group.len() {
            for j in i + 1..group.len() {
                pairs.push(angle_between(group[i], group[j]));
            }
        }
        if let Some(m) = mean(&pairs) {
            spreads.push(m);
        }
    }
    let qualities: Vec<f64> = answered.iter().filter_map(|t| t.quality()).collect();
    let score = mean(&qualities).map(|m| 100.0 * m);
    let score_ci90 = if qualities.len() >= 2 {
        let mut b = bootstrap_means(&qualities, BOOTSTRAP_ROUNDS, seed);
        b.sort_by(|x, y| x.total_cmp(y));
        Some((100.0 * percentile(&b, 0.05), 100.0 * percentile(&b, 0.95)))
    } else {
        None
    };
    ProfileScore {
        profile: profile.to_string(),
        trials: trials.len(),
        answered: answered.len(),
        mean_angular_error: mean(&errors),
        median_angular_error: median(&errors),
        mean_lateral_error: mean(&laterals),
        front_back: fb,
        up_down: ud,
        distance: dist,
        consistency: mean(&spreads),
        score,
        score_ci90,
        qualities,
    }
}

/// Scores every profile (in the order given) and decides whether to recommend one.
pub fn evaluate(
    profiles: &[String],
    records: &[TrialRecord],
    seed: u64,
) -> (Vec<ProfileScore>, Recommendation) {
    let scores: Vec<ProfileScore> = profiles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mine: Vec<&TrialRecord> = records.iter().filter(|r| &r.profile == p).collect();
            score_profile(p, &mine, seed.wrapping_add(i as u64 * 7919))
        })
        .collect();
    let rec = recommend(&scores, seed);
    (scores, rec)
}

/// The recommendation rule (see the module notes).
pub fn recommend(scores: &[ProfileScore], seed: u64) -> Recommendation {
    let insufficient =
        |leader: Option<String>, probability: Option<f64>, message: String| Recommendation {
            profile: None,
            leader,
            probability,
            evidence: "insufficient",
            message,
        };
    let scored: Vec<&ProfileScore> = scores.iter().filter(|s| s.score.is_some()).collect();
    if scores.len() < 2 {
        return insufficient(
            scored.first().map(|s| s.profile.clone()),
            None,
            "Compare at least two ear profiles to get a recommendation.".into(),
        );
    }
    let Some(best) = scored
        .iter()
        .copied()
        .max_by(|a, b| a.score.unwrap_or(0.0).total_cmp(&b.score.unwrap_or(0.0)))
    else {
        return insufficient(None, None, "No answers yet.".into());
    };
    let short: Vec<&ProfileScore> = scores
        .iter()
        .filter(|s| s.answered < MIN_TRIALS_PER_PROFILE)
        .collect();
    let rounds = BOOTSTRAP_ROUNDS;
    let best_b = bootstrap_means(&best.qualities, rounds, seed ^ 0xB0B);
    let mut worst_p = 1.0f64;
    for (i, other) in scores.iter().enumerate() {
        if other.profile == best.profile {
            continue;
        }
        let other_b = bootstrap_means(&other.qualities, rounds, seed ^ (0xC0DE + i as u64));
        let p = if other_b.is_empty() || best_b.is_empty() {
            0.0
        } else {
            best_b.iter().zip(&other_b).filter(|(a, b)| a > b).count() as f64 / rounds as f64
        };
        worst_p = worst_p.min(p);
    }
    if !short.is_empty() {
        return insufficient(
            Some(best.profile.clone()),
            Some(worst_p),
            format!("Not enough evidence yet: each profile needs at least {} answered trials. Run more trials.", MIN_TRIALS_PER_PROFILE),
        );
    }
    if worst_p < RECOMMEND_PROBABILITY {
        return insufficient(
            Some(best.profile.clone()),
            Some(worst_p),
            format!("Not enough evidence: the leading profile beats the others with probability {:.0} % (needs {:.0} %). Run more trials.", 100.0 * worst_p, 100.0 * RECOMMEND_PROBABILITY),
        );
    }
    Recommendation {
        profile: Some(best.profile.clone()),
        leader: Some(best.profile.clone()),
        probability: Some(worst_p),
        evidence: "adequate",
        message: format!("This profile let you place the test sounds best (probability {:.0} % that it beats the others in this test).", 100.0 * worst_p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn great_circle_angles() {
        assert!(close(
            angle_between(Dir::new(0.0, 0.0), Dir::new(90.0, 0.0)),
            90.0,
            1e-9
        ));
        assert!(close(
            angle_between(Dir::new(0.0, 0.0), Dir::new(180.0, 0.0)),
            180.0,
            1e-9
        ));
        assert!(close(
            angle_between(Dir::new(-170.0, 0.0), Dir::new(170.0, 0.0)),
            20.0,
            1e-9
        ));
        assert!(close(
            angle_between(Dir::new(0.0, 90.0), Dir::new(123.0, 90.0)),
            0.0,
            1e-6
        ));
        assert!(close(
            angle_between(Dir::new(30.0, 0.0), Dir::new(30.0, 40.0)),
            40.0,
            1e-9
        ));
    }

    #[test]
    fn mirrors_and_lateral_angle() {
        let m = Dir::new(30.0, 10.0).front_back_mirror();
        assert!(close(m.azimuth, 150.0, 1e-9) && close(m.elevation, 10.0, 1e-9));
        let m = Dir::new(-45.0, 0.0).front_back_mirror();
        assert!(close(m.azimuth, -135.0, 1e-9));
        let m = Dir::new(0.0, 30.0).up_down_mirror();
        assert!(close(m.elevation, -30.0, 1e-9) && close(m.azimuth, 0.0, 1e-9));
        assert!(close(Dir::new(90.0, 0.0).lateral(), 90.0, 1e-9));
        assert!(close(Dir::new(150.0, 0.0).lateral(), 30.0, 1e-9));
        assert!(close(Dir::new(-30.0, 0.0).lateral(), -30.0, 1e-9));
    }

    #[test]
    fn confusions_are_classified() {
        // Front target answered at its mirror: confusion.
        assert_eq!(
            front_back_confusion(Dir::new(30.0, 0.0), Dir::new(150.0, 0.0)),
            Some(true)
        );
        // Answered close to the target: no confusion.
        assert_eq!(
            front_back_confusion(Dir::new(30.0, 0.0), Dir::new(40.0, 0.0)),
            Some(false)
        );
        // Behind but far from the mirror (other side): not a front/back confusion.
        assert_eq!(
            front_back_confusion(Dir::new(30.0, 0.0), Dir::new(-150.0, 0.0)),
            Some(false)
        );
        // On the ear axis: not eligible.
        assert_eq!(
            front_back_confusion(Dir::new(90.0, 0.0), Dir::new(100.0, 0.0)),
            None
        );
        assert_eq!(
            up_down_confusion(Dir::new(0.0, 30.0), Dir::new(0.0, -25.0)),
            Some(true)
        );
        assert_eq!(
            up_down_confusion(Dir::new(0.0, 30.0), Dir::new(0.0, 20.0)),
            Some(false)
        );
        assert_eq!(
            up_down_confusion(Dir::new(0.0, 5.0), Dir::new(0.0, -5.0)),
            None
        );
    }

    #[test]
    fn wilson_interval() {
        let r = Rate {
            count: 0,
            total: 10,
        };
        let (lo, hi) = r.wilson().unwrap();
        assert_eq!(lo, 0.0);
        assert!(hi > 0.1 && hi < 0.3);
        let r = Rate {
            count: 5,
            total: 10,
        };
        let (lo, hi) = r.wilson().unwrap();
        assert!(lo < 0.5 && hi > 0.5);
        assert!(close(lo + hi, 1.0, 1e-9));
        assert_eq!(Rate { count: 0, total: 0 }.wilson(), None);
    }

    fn rec(profile: &str, key: usize, target: Dir, answer: Option<Dir>) -> TrialRecord {
        TrialRecord {
            profile: profile.into(),
            target_key: key,
            target,
            target_distance: None,
            answer,
            answer_distance: None,
        }
    }

    /// `n` trials for a profile whose answers are off by `err` degrees in azimuth, with
    /// every `fb_every`-th answer a front/back reversal (0 = none).
    fn run(profile: &str, n: usize, err: f64, fb_every: usize) -> Vec<TrialRecord> {
        let targets = [
            Dir::new(30.0, 0.0),
            Dir::new(-30.0, 0.0),
            Dir::new(150.0, 0.0),
            Dir::new(0.0, 30.0),
        ];
        (0..n)
            .map(|i| {
                let t = targets[i % targets.len()];
                // Repeats of a target alternate sides, so they are 2 x err apart.
                let jitter = if (i / targets.len()) % 2 == 0 {
                    err
                } else {
                    -err
                };
                let a = if fb_every > 0 && i % fb_every == 0 {
                    t.front_back_mirror()
                } else {
                    Dir::new(t.azimuth + jitter, t.elevation)
                };
                rec(profile, i % targets.len(), t, Some(a))
            })
            .collect()
    }

    #[test]
    fn metrics_of_one_profile() {
        let trials = run("a", 12, 10.0, 0);
        let refs: Vec<&TrialRecord> = trials.iter().collect();
        let s = score_profile("a", &refs, 1);
        assert_eq!(s.answered, 12);
        assert!(close(s.mean_angular_error.unwrap(), 10.0, 1.0));
        assert_eq!(s.front_back.count, 0);
        assert!(s.front_back.total > 0);
        assert_eq!(s.up_down.total, 3);
        // Each target is answered three times, at +10, -10 and +10 deg: pairwise 20, 20
        // and 0 deg apart, mean 13.3 (a little less for the raised target).
        let c = s.consistency.unwrap();
        assert!(c > 12.0 && c < 13.5, "{}", c);
        let score = s.score.unwrap();
        assert!(close(score, 100.0 * (1.0 - 10.0 / 180.0), 1.0));
        let (lo, hi) = s.score_ci90.unwrap();
        assert!(lo <= score && score <= hi);
        let with_fb = run("b", 12, 10.0, 3);
        let refs: Vec<&TrialRecord> = with_fb.iter().collect();
        let s2 = score_profile("b", &refs, 1);
        assert!(s2.front_back.count >= 3);
        assert!(s2.score.unwrap() < score);
        assert!(s2.mean_lateral_error.unwrap() < s2.mean_angular_error.unwrap());
    }

    #[test]
    fn unanswered_trials_do_not_count() {
        let trials = vec![
            rec("a", 0, Dir::new(0.0, 0.0), None),
            rec("a", 1, Dir::new(30.0, 0.0), Some(Dir::new(30.0, 0.0))),
        ];
        let refs: Vec<&TrialRecord> = trials.iter().collect();
        let s = score_profile("a", &refs, 1);
        assert_eq!((s.trials, s.answered), (2, 1));
        assert_eq!(s.score, Some(100.0));
        assert_eq!(s.score_ci90, None);
    }

    #[test]
    fn distance_answers_count_a_quarter() {
        let mut t = rec("a", 0, Dir::new(30.0, 0.0), Some(Dir::new(30.0, 0.0)));
        t.target_distance = Some(DistanceBin::Near);
        t.answer_distance = Some(DistanceBin::Far);
        assert!(close(t.quality().unwrap(), 0.75, 1e-12));
        t.answer_distance = Some(DistanceBin::Near);
        assert!(close(t.quality().unwrap(), 1.0, 1e-12));
        t.answer_distance = None;
        assert!(close(t.quality().unwrap(), 0.75, 1e-12));
    }

    #[test]
    fn a_clear_winner_is_recommended() {
        let profiles = vec!["good".to_string(), "bad".to_string()];
        let mut records = run("good", 16, 8.0, 0);
        records.extend(run("bad", 16, 25.0, 3));
        let (scores, r) = evaluate(&profiles, &records, 42);
        assert_eq!(scores.len(), 2);
        assert_eq!(r.evidence, "adequate");
        assert_eq!(r.profile.as_deref(), Some("good"));
        assert!(r.probability.unwrap() >= RECOMMEND_PROBABILITY);
        // Deterministic.
        assert_eq!(evaluate(&profiles, &records, 42).1, r);
    }

    #[test]
    fn close_or_thin_results_are_not_recommended() {
        let profiles = vec!["a".to_string(), "b".to_string()];
        // Same performance: no winner.
        let mut records = run("a", 16, 15.0, 4);
        records.extend(run("b", 16, 15.0, 4));
        let (_, r) = evaluate(&profiles, &records, 1);
        assert_eq!(r.evidence, "insufficient");
        assert!(r.profile.is_none());
        assert!(r.message.contains("Run more trials"));
        // Too few trials even with a large difference.
        let mut records = run("a", 4, 5.0, 0);
        records.extend(run("b", 4, 40.0, 2));
        let (_, r) = evaluate(&profiles, &records, 1);
        assert!(r.profile.is_none());
        assert_eq!(r.leader.as_deref(), Some("a"));
        assert!(r.message.contains("at least 8"));
        // One profile: nothing to compare.
        let (_, r) = evaluate(&profiles[..1], &run("a", 16, 5.0, 0), 1);
        assert!(r.profile.is_none());
        assert!(r.message.contains("at least two"));
        // No answers at all.
        let (_, r) = evaluate(&profiles, &[], 1);
        assert!(r.profile.is_none());
    }
}
