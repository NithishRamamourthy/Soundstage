//! When live spatial audio stops on its own (headphones gone, Windows audio restarted, a
//! format change), decides when to try again: at once when a device notification says
//! the device is back, otherwise after a capped exponential backoff (0.5 s, 1 s, 2 s ...
//! 30 s). After two minutes without success it gives up on timed retries (the app then
//! points Windows back at a real device) but still resumes when the device returns. A
//! session only counts as recovered for good after running for ten seconds, so a device
//! that keeps dropping out never makes it retry in a tight loop.
//!
//! The logic takes the current time as an argument, so it is tested without waiting.

use crate::diag::unix_ms;
use crate::fault::FaultReason;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const FIRST_DELAY: Duration = Duration::from_millis(500);
pub const MAX_DELAY: Duration = Duration::from_secs(30);
pub const GIVE_UP_AFTER: Duration = Duration::from_secs(120);
pub const STABLE_AFTER: Duration = Duration::from_secs(10);
pub const HISTORY: usize = 32;

/// The delay before retry number `step` (0-based): 0.5 s doubling up to 30 s.
pub fn backoff(step: u32) -> Duration {
    let ms = FIRST_DELAY.as_millis() as u64 * (1u64 << step.min(16));
    Duration::from_millis(ms).min(MAX_DELAY)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The session ran again.
    Recovered,
    /// Timed retries stopped; the app waits for the device to return.
    GaveUp,
    /// The fault cannot be fixed by retrying (it needs the user).
    NotRecoverable,
    /// The user turned spatial audio off or started something else.
    Cancelled,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Recovered => "recovered",
            Outcome::GaveUp => "gaveUp",
            Outcome::NotRecoverable => "notRecoverable",
            Outcome::Cancelled => "cancelled",
        }
    }
}

/// One recovery episode, from the fault to its end.
#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryRecord {
    pub started_unix_ms: u64,
    pub ended_unix_ms: u64,
    pub reason: FaultReason,
    pub outcome: Outcome,
    pub attempts: u32,
    /// Fault to running again (only for `Recovered`).
    pub time_to_recover_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// Nothing to do.
    Idle,
    /// Waiting to try again at `next`.
    Waiting { next: Instant },
    /// A restart was started; waiting to hear whether it runs or faults.
    Attempting,
    /// Running again since `since`; the backoff resets once it has been stable.
    Verifying { since: Instant },
    /// Timed retries stopped; only a device returning (or the user) restarts.
    GaveUp,
}

struct Episode {
    started: Instant,
    started_unix_ms: u64,
    reason: FaultReason,
    attempts: u32,
}

/// What the app should do after a fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Try again at this time.
    RetryAt(Instant),
    /// Stop timed retries (restore the Windows output); keep listening for the device.
    GiveUp,
    /// The user has to act; do not retry.
    Stop,
}

pub struct Recovery {
    phase: Phase,
    step: u32,
    episode: Option<Episode>,
    history: VecDeque<RecoveryRecord>,
    last_reason: Option<FaultReason>,
}

impl Default for Recovery {
    fn default() -> Self {
        Recovery {
            phase: Phase::Idle,
            step: 0,
            episode: None,
            history: VecDeque::new(),
            last_reason: None,
        }
    }
}

impl Recovery {
    fn record(&mut self, now: Instant, outcome: Outcome) {
        let Some(ep) = self.episode.take() else {
            return;
        };
        let ttr = if outcome == Outcome::Recovered {
            Some(now.duration_since(ep.started).as_millis() as u64)
        } else {
            None
        };
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(RecoveryRecord {
            started_unix_ms: ep.started_unix_ms,
            ended_unix_ms: unix_ms(),
            reason: ep.reason,
            outcome,
            attempts: ep.attempts,
            time_to_recover_ms: ttr,
        });
    }

    /// The session faulted (or a restart attempt failed before running).
    pub fn on_fault(&mut self, now: Instant, reason: FaultReason) -> Decision {
        self.last_reason = Some(reason);
        if self.episode.is_none() {
            self.episode = Some(Episode {
                started: now,
                started_unix_ms: unix_ms(),
                reason,
                attempts: 0,
            });
        } else if let Some(ep) = self.episode.as_mut() {
            ep.reason = reason;
        }
        if !reason.recoverable() {
            self.record(now, Outcome::NotRecoverable);
            self.phase = Phase::GaveUp;
            return Decision::Stop;
        }
        let started = self.episode.as_ref().map(|e| e.started).unwrap_or(now);
        if now.duration_since(started) >= GIVE_UP_AFTER {
            self.record(now, Outcome::GaveUp);
            self.phase = Phase::GaveUp;
            return Decision::GiveUp;
        }
        let next = now + backoff(self.step);
        self.step = self.step.saturating_add(1);
        self.phase = Phase::Waiting { next };
        Decision::RetryAt(next)
    }

    /// True when a timed retry is due.
    pub fn due(&self, now: Instant) -> bool {
        matches!(self.phase, Phase::Waiting { next } if now >= next)
    }

    /// The app started a restart.
    pub fn on_attempt(&mut self, _now: Instant) {
        if let Some(ep) = self.episode.as_mut() {
            ep.attempts += 1;
        }
        self.phase = Phase::Attempting;
    }

    /// A device notification says a device the session needs is usable again. Returns
    /// true if the app should try right away.
    pub fn on_device_back(&mut self, now: Instant) -> bool {
        match self.phase {
            Phase::Waiting { .. } => {
                self.phase = Phase::Waiting { next: now };
                true
            }
            Phase::GaveUp => {
                // A new episode: the device came back after timed retries stopped.
                let reason = self.last_reason.unwrap_or(FaultReason::OutputMissing);
                self.episode = Some(Episode {
                    started: now,
                    started_unix_ms: unix_ms(),
                    reason,
                    attempts: 0,
                });
                self.step = 0;
                self.phase = Phase::Waiting { next: now };
                true
            }
            _ => false,
        }
    }

    /// The restarted session is running.
    pub fn on_running(&mut self, now: Instant) {
        if self.episode.is_some() {
            self.record(now, Outcome::Recovered);
        }
        if !matches!(self.phase, Phase::Verifying { .. }) {
            self.phase = Phase::Verifying { since: now };
        }
    }

    /// Call regularly: resets the backoff once a recovered session has stayed up.
    pub fn tick(&mut self, now: Instant) {
        if let Phase::Verifying { since } = self.phase {
            if now.duration_since(since) >= STABLE_AFTER {
                self.phase = Phase::Idle;
                self.step = 0;
            }
        }
    }

    /// The user turned spatial audio off, chose other devices or started the test sound.
    pub fn cancel(&mut self, now: Instant) {
        self.record(now, Outcome::Cancelled);
        self.phase = Phase::Idle;
        self.step = 0;
    }

    /// The user asked to retry now: forget the backoff and try at once.
    pub fn manual_retry(&mut self, now: Instant) {
        if self.episode.is_none() {
            let reason = self.last_reason.unwrap_or(FaultReason::Other);
            self.episode = Some(Episode {
                started: now,
                started_unix_ms: unix_ms(),
                reason,
                attempts: 0,
            });
        }
        self.step = 0;
        self.phase = Phase::Waiting { next: now };
    }

    /// Waiting for, or in the middle of, a timed or device-triggered retry.
    pub fn is_recovering(&self) -> bool {
        matches!(self.phase, Phase::Waiting { .. } | Phase::Attempting)
    }

    #[cfg(test)]
    pub fn gave_up(&self) -> bool {
        self.phase == Phase::GaveUp
    }

    /// Seconds until the next timed retry, if one is scheduled.
    pub fn next_retry_in(&self, now: Instant) -> Option<f64> {
        match self.phase {
            Phase::Waiting { next } => Some(next.saturating_duration_since(now).as_secs_f64()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn history(&self) -> impl Iterator<Item = &RecoveryRecord> {
        self.history.iter()
    }

    pub fn to_json(&self, now: Instant) -> Value {
        let phase = match self.phase {
            Phase::Idle => "idle",
            Phase::Waiting { .. } => "waiting",
            Phase::Attempting => "attempting",
            Phase::Verifying { .. } => "verifying",
            Phase::GaveUp => "gaveUp",
        };
        json!({
            "phase": phase,
            "nextRetryInS": self.next_retry_in(now),
            "attempts": self.episode.as_ref().map(|e| e.attempts),
            "reason": self.episode.as_ref().map(|e| e.reason.code()).or(self.last_reason.map(FaultReason::code)),
            "episodeS": self.episode.as_ref().map(|e| now.duration_since(e.started).as_secs_f64()),
            "history": self.history.iter().map(|r| json!({
                "startedUnixMs": r.started_unix_ms,
                "endedUnixMs": r.ended_unix_ms,
                "reason": r.reason.code(),
                "outcome": r.outcome.name(),
                "attempts": r.attempts,
                "timeToRecoverMs": r.time_to_recover_ms,
            })).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let d: Vec<u64> = (0..9).map(|i| backoff(i).as_millis() as u64).collect();
        assert_eq!(d, [500, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
        assert_eq!(backoff(100), MAX_DELAY);
    }

    #[test]
    fn retries_on_schedule_then_gives_up() {
        let t0 = Instant::now();
        let mut r = Recovery::default();
        let mut now = t0;
        let mut attempts = 0;
        loop {
            match r.on_fault(now, FaultReason::OutputMissing) {
                Decision::RetryAt(at) => {
                    assert!(at > now, "never retries immediately on a timer");
                    assert!(!r.due(at - Duration::from_millis(1)));
                    assert!(r.due(at));
                    now = at;
                    r.on_attempt(now);
                    attempts += 1;
                    // The attempt fails at once.
                }
                Decision::GiveUp => break,
                Decision::Stop => panic!("missing headphones are recoverable"),
            }
        }
        assert!(now.duration_since(t0) >= GIVE_UP_AFTER);
        assert!(now.duration_since(t0) < GIVE_UP_AFTER + MAX_DELAY);
        // 0.5+1+2+4+8+16+30+30+30 = 121.5 s: nine attempts.
        assert_eq!(attempts, 9);
        assert!(r.gave_up());
        let rec = r.history().last().unwrap();
        assert_eq!(rec.outcome, Outcome::GaveUp);
        assert_eq!(rec.attempts, 9);
    }

    #[test]
    fn device_return_triggers_an_immediate_attempt() {
        let t0 = Instant::now();
        let mut r = Recovery::default();
        let Decision::RetryAt(at) = r.on_fault(t0, FaultReason::DeviceInvalidated) else {
            panic!()
        };
        assert!(at > t0);
        let now = t0 + secs(0.1);
        assert!(r.on_device_back(now));
        assert!(r.due(now));
        r.on_attempt(now);
        assert!(r.is_recovering());
        r.on_running(now + secs(0.4));
        assert!(!r.is_recovering());
        let rec = r.history().last().unwrap();
        assert_eq!(rec.outcome, Outcome::Recovered);
        assert_eq!(rec.attempts, 1);
        assert_eq!(rec.time_to_recover_ms, Some(500));
    }

    #[test]
    fn device_return_after_giving_up_resumes() {
        let t0 = Instant::now();
        let mut r = Recovery::default();
        r.on_fault(t0, FaultReason::OutputMissing);
        assert_eq!(
            r.on_fault(t0 + GIVE_UP_AFTER, FaultReason::OutputMissing),
            Decision::GiveUp
        );
        assert!(!r.due(t0 + GIVE_UP_AFTER * 10));
        let back = t0 + secs(600.0);
        assert!(r.on_device_back(back));
        assert!(r.due(back));
        r.on_attempt(back);
        r.on_running(back + secs(1.0));
        let recs: Vec<_> = r.history().map(|h| h.outcome).collect();
        assert_eq!(recs, [Outcome::GaveUp, Outcome::Recovered]);
    }

    #[test]
    fn flapping_device_keeps_backing_off() {
        let t0 = Instant::now();
        let mut r = Recovery::default();
        let Decision::RetryAt(a1) = r.on_fault(t0, FaultReason::DeviceInvalidated) else {
            panic!()
        };
        r.on_attempt(a1);
        r.on_running(a1);
        // Drops again after three seconds: not yet stable, so the delay keeps growing.
        let t1 = a1 + secs(3.0);
        let Decision::RetryAt(a2) = r.on_fault(t1, FaultReason::DeviceInvalidated) else {
            panic!()
        };
        assert_eq!(a2 - t1, backoff(1));
        r.on_attempt(a2);
        r.on_running(a2);
        r.tick(a2 + STABLE_AFTER);
        // Stable for ten seconds: the next fault starts from the first delay again.
        let t2 = a2 + STABLE_AFTER + secs(5.0);
        let Decision::RetryAt(a3) = r.on_fault(t2, FaultReason::DeviceInvalidated) else {
            panic!()
        };
        assert_eq!(a3 - t2, backoff(0));
    }

    #[test]
    fn non_recoverable_faults_stop() {
        let t0 = Instant::now();
        let mut r = Recovery::default();
        assert_eq!(r.on_fault(t0, FaultReason::SameDevice), Decision::Stop);
        assert!(!r.is_recovering());
        assert_eq!(r.history().last().unwrap().outcome, Outcome::NotRecoverable);
        // A manual retry still works.
        r.manual_retry(t0 + secs(1.0));
        assert!(r.due(t0 + secs(1.0)));
    }

    #[test]
    fn cancel_records_and_resets() {
        let t0 = Instant::now();
        let mut r = Recovery::default();
        r.on_fault(t0, FaultReason::ServiceNotRunning);
        r.on_fault(t0 + secs(1.0), FaultReason::ServiceNotRunning);
        r.cancel(t0 + secs(2.0));
        assert!(!r.is_recovering());
        assert_eq!(r.history().last().unwrap().outcome, Outcome::Cancelled);
        let Decision::RetryAt(at) = r.on_fault(t0 + secs(3.0), FaultReason::ServiceNotRunning)
        else {
            panic!()
        };
        assert_eq!(at - (t0 + secs(3.0)), backoff(0));
    }

    #[test]
    fn history_is_bounded_and_serialises() {
        let t0 = Instant::now();
        let mut r = Recovery::default();
        for i in 0..(HISTORY + 5) {
            let t = t0 + secs(i as f64 * 20.0);
            r.on_fault(t, FaultReason::DeviceInvalidated);
            r.on_attempt(t);
            r.on_running(t + secs(0.5));
            r.tick(t + secs(11.0));
        }
        assert_eq!(r.history().count(), HISTORY);
        let v = r.to_json(t0);
        assert_eq!(v["history"].as_array().unwrap().len(), HISTORY);
        assert_eq!(v["history"][0]["outcome"], "recovered");
        assert_eq!(v["phase"], "idle");
    }
}
