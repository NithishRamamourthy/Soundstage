//! Automatic profile switching: "while game.exe is playing, use Gaming; when it stops, go
//! back". The rules are kept in settings.json under "AutoProfiles" (docs/configuration.md).
//!
//! What counts as "playing": the app has a Windows audio session in the Active state on
//! any playback device, as the app mixer already reads them (mixer/sessions.rs). No other
//! Windows API is used and nothing needs extra permissions. An app that is running but
//! has no active audio session does not trigger a rule.
//!
//! This file is the platform-independent rule engine (`Switcher`); app.rs feeds it the
//! active apps from the mixer's scans on the command thread and carries out what it
//! decides. Nothing here runs on the audio thread.
//!
//! Behaviour:
//! - Debounce: an app must be active for `ACTIVATE_AFTER` before a rule fires, and
//!   inactive for `RELEASE_AFTER` before it counts as stopped, so a short pause between
//!   tracks or a loading screen does not flip profiles back and forth.
//! - Priority: when several rules' apps are playing, the first rule in the list wins.
//! - Manual changes win: when the user applies a profile by hand, any automatic switch in
//!   effect is dropped (nothing is reverted later), and every app that is playing at that
//!   moment must stop and start again before its rule fires again.
//! - Revert: when the triggering app stops, the profile named in `RevertTo` is applied; if
//!   none is named, the settings as they were just before the first automatic switch come
//!   back, with the profile name that was active then. That snapshot is kept in memory
//!   only: if Soundstage restarts while a rule is in effect, the switched profile stays.

use super::validate;
use crate::mixer::config::{check_exe, exe_key};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The format of the "AutoProfiles" object this engine writes.
pub const CONFIG_VERSION: u32 = 1;
/// Most rules kept.
pub const MAX_RULES: usize = 32;
/// How long an app's audio must be active before its rule fires.
pub const ACTIVATE_AFTER: Duration = Duration::from_secs(3);
/// How long an app's audio must be inactive before it counts as stopped.
pub const RELEASE_AFTER: Duration = Duration::from_secs(10);

/// One rule: while `app` is playing, use `profile`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct AutoRule {
    /// Executable file name, such as "game.exe" (stored in lower case with ".exe"; matched
    /// without regard to case).
    pub app: String,
    /// The profile's name (matched without regard to case, as profile names are).
    pub profile: String,
}

/// settings.json "AutoProfiles".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AutoProfilesConfig {
    /// Format of this object (`CONFIG_VERSION`); a newer number is kept, never lowered.
    pub version: u32,
    pub enabled: bool,
    /// In priority order: the first matching rule wins.
    pub rules: Vec<AutoRule>,
    /// The profile to apply when the triggering app stops; null goes back to the settings
    /// and profile that were in effect before the automatic switch.
    pub revert_to: Option<String>,
    /// Fields a newer Soundstage added, kept so saving never drops them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AutoProfilesConfig {
    fn default() -> Self {
        AutoProfilesConfig {
            version: CONFIG_VERSION,
            enabled: false,
            rules: Vec::new(),
            revert_to: None,
            extra: Map::new(),
        }
    }
}

/// Checks one rule from a command and returns it cleaned: the executable as a lower-case
/// file name ending in ".exe" ("Game" gives "game.exe"), the profile name trimmed.
pub fn check_rule(app: &str, profile: &str) -> Result<AutoRule, String> {
    let app = check_exe(app)?;
    let profile = validate::profile_name(profile)?;
    Ok(AutoRule { app, profile })
}

impl AutoProfilesConfig {
    /// Drops rules that are not valid (bad executable or profile names, repeats of an
    /// executable already listed, more than `MAX_RULES`) and a bad `RevertTo`. Used on
    /// load, where a hand-edited file must never stop the engine. Returns true if anything
    /// changed.
    pub fn sanitize(&mut self) -> bool {
        let before = self.clone();
        if self.version == 0 {
            self.version = CONFIG_VERSION;
        }
        let mut rules: Vec<AutoRule> = Vec::new();
        for r in self.rules.drain(..) {
            let Ok(rule) = check_rule(&r.app, &r.profile) else {
                continue;
            };
            if rules.len() >= MAX_RULES
                || rules.iter().any(|x| exe_key(&x.app) == exe_key(&rule.app))
            {
                continue;
            }
            rules.push(rule);
        }
        self.rules = rules;
        self.revert_to = self
            .revert_to
            .as_deref()
            .and_then(|n| validate::profile_name(n).ok());
        *self != before
    }

    /// Whether the rule engine needs the mixer's session scans.
    pub fn watching(&self) -> bool {
        self.enabled && !self.rules.is_empty()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "rules": self.rules.iter().map(|r| json!({ "app": r.app, "profile": r.profile })).collect::<Vec<_>>(),
            "revertTo": self.revert_to,
        })
    }

    /// The rule whose profile is `old` now names `new` (a profile was renamed).
    pub fn rename_profile(&mut self, old: &str, new: &str) -> bool {
        let mut changed = false;
        for r in self.rules.iter_mut() {
            if r.profile.eq_ignore_ascii_case(old) {
                r.profile = new.to_string();
                changed = true;
            }
        }
        if self
            .revert_to
            .as_deref()
            .map(|n| n.eq_ignore_ascii_case(old))
            .unwrap_or(false)
        {
            self.revert_to = Some(new.to_string());
            changed = true;
        }
        changed
    }
}

/// What to put back when the triggering app stops.
#[derive(Clone, Debug, PartialEq)]
pub enum RevertTarget {
    /// Apply this named profile (`RevertTo`).
    Profile(String),
    /// Restore these settings (a profile snapshot taken before the first automatic switch)
    /// and set the active profile back to `previous`.
    Snapshot {
        settings: Map<String, Value>,
        previous: Option<String>,
    },
}

/// What the app should do now.
#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    /// Apply `profile` because `app` is playing. `first` is true when no automatic switch
    /// was in effect: the caller then stores the current settings with `remember`.
    Switch {
        profile: String,
        app: String,
        first: bool,
    },
    /// The app that caused the switch stopped: put this back.
    Revert { target: RevertTarget, app: String },
}

/// How one app has been seen lately.
#[derive(Clone, Debug, Default)]
struct Track {
    /// Active continuously since.
    active_since: Option<Instant>,
    /// Inactive continuously since (while it counts as playing, or until re-armed).
    inactive_since: Option<Instant>,
    /// Counts as playing (past the debounce).
    on: bool,
    /// False after a manual profile change, until the app has stopped.
    disarmed: bool,
}

/// The automatic switch in effect.
#[derive(Clone, Debug)]
struct Engaged {
    /// The rule's executable, as written in the rule.
    app: String,
    profile: String,
    /// The profile that was active before the first automatic switch.
    previous: Option<String>,
    /// The settings before the first automatic switch (see `remember`).
    snapshot: Option<Map<String, Value>>,
    /// At least one automatic switch actually changed something.
    applied: bool,
    /// The last switch could not be carried out.
    failed: bool,
}

/// What the switcher is doing, for the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// "off", "watching", "switched", "held" (a manual choice is respected) or "error".
    pub state: &'static str,
    pub app: Option<String>,
    pub profile: Option<String>,
    pub message: String,
}

impl Status {
    fn off() -> Status {
        Status {
            state: "off",
            app: None,
            profile: None,
            message: "Automatic switching is off.".into(),
        }
    }
}

pub struct Switcher {
    tracks: HashMap<String, Track>,
    engaged: Option<Engaged>,
    /// After a manual change: the app whose switch was dropped, until it stops.
    held: Option<String>,
    status: Status,
    /// Set whenever `status` changes; taken by `take_changed`.
    changed: bool,
    /// When the status last changed, Unix milliseconds.
    since_ms: u64,
}

impl Default for Switcher {
    fn default() -> Self {
        Switcher {
            tracks: HashMap::new(),
            engaged: None,
            held: None,
            status: Status::off(),
            changed: false,
            since_ms: crate::diag::unix_ms(),
        }
    }
}

fn display_app(app: &str) -> String {
    check_exe(app).unwrap_or_else(|_| app.to_string())
}

impl Switcher {
    /// Follows the apps that are playing now (executable names, any case, with or without
    /// ".exe"). Only apps named by a rule are tracked.
    fn observe(&mut self, now: Instant, active: &[String], cfg: &AutoProfilesConfig) {
        let wanted: Vec<String> = cfg.rules.iter().map(|r| exe_key(&r.app)).collect();
        self.tracks.retain(|k, _| wanted.contains(k));
        let playing: Vec<String> = active
            .iter()
            .map(|a| exe_key(a))
            .filter(|k| wanted.contains(k))
            .collect();
        for key in &wanted {
            let t = self.tracks.entry(key.clone()).or_default();
            if playing.contains(key) {
                let since = *t.active_since.get_or_insert(now);
                t.inactive_since = None;
                if !t.on && now.duration_since(since) >= ACTIVATE_AFTER {
                    t.on = true;
                }
            } else {
                t.active_since = None;
                let since = *t.inactive_since.get_or_insert(now);
                if now.duration_since(since) >= RELEASE_AFTER {
                    // Stopped for good: it may trigger again when it next starts.
                    t.on = false;
                    t.disarmed = false;
                }
            }
        }
    }

    /// The first rule whose app is playing and allowed to trigger.
    fn desired<'a>(&self, cfg: &'a AutoProfilesConfig) -> Option<&'a AutoRule> {
        cfg.rules.iter().find(|r| {
            self.tracks
                .get(&exe_key(&r.app))
                .map(|t| t.on && !t.disarmed)
                .unwrap_or(false)
        })
    }

    fn is_on(&self, app: &str) -> bool {
        self.tracks
            .get(&exe_key(app))
            .map(|t| t.on)
            .unwrap_or(false)
    }

    fn set_status(&mut self, status: Status) {
        if status != self.status {
            self.status = status;
            self.changed = true;
            self.since_ms = crate::diag::unix_ms();
        }
    }

    /// One evaluation: call regularly (the app does on its mixer timer) with the apps
    /// whose audio sessions are active now and the profile that is active now.
    pub fn evaluate(
        &mut self,
        now: Instant,
        active: &[String],
        cfg: &AutoProfilesConfig,
        active_profile: Option<&str>,
    ) -> Option<Decision> {
        if !cfg.watching() {
            self.reset();
            let status = if cfg.enabled {
                Status {
                    state: "watching",
                    app: None,
                    profile: None,
                    message: "Add a rule to switch profiles automatically.".into(),
                }
            } else {
                Status::off()
            };
            self.set_status(status);
            return None;
        }
        self.observe(now, active, cfg);
        if let Some(app) = self.held.clone() {
            if !self.is_on(&app) {
                self.held = None;
            }
        }
        let want = self.desired(cfg).cloned();
        let decision = match (&mut self.engaged, want) {
            (None, Some(rule)) => {
                self.engaged = Some(Engaged {
                    app: rule.app.clone(),
                    profile: rule.profile.clone(),
                    previous: active_profile.map(str::to_string),
                    snapshot: None,
                    applied: false,
                    failed: false,
                });
                Some(Decision::Switch {
                    profile: rule.profile,
                    app: rule.app,
                    first: true,
                })
            }
            (Some(e), Some(rule)) => {
                if exe_key(&e.app) == exe_key(&rule.app)
                    && e.profile.eq_ignore_ascii_case(&rule.profile)
                {
                    None
                } else {
                    let same_profile = e.profile.eq_ignore_ascii_case(&rule.profile);
                    e.app = rule.app.clone();
                    e.profile = rule.profile.clone();
                    if same_profile {
                        None
                    } else {
                        Some(Decision::Switch {
                            profile: rule.profile,
                            app: rule.app,
                            first: false,
                        })
                    }
                }
            }
            (Some(_), None) => {
                let e = self.engaged.take().expect("engaged");
                if !e.applied {
                    None
                } else {
                    let target = match &cfg.revert_to {
                        Some(name) => RevertTarget::Profile(name.clone()),
                        None => RevertTarget::Snapshot {
                            settings: e.snapshot.clone().unwrap_or_default(),
                            previous: e.previous.clone(),
                        },
                    };
                    Some(Decision::Revert { target, app: e.app })
                }
            }
            (None, None) => None,
        };
        // The status for anything that is not reported through `switched` / `failed`.
        match (&self.engaged, &self.held, &decision) {
            (_, _, Some(_)) => {}
            (Some(e), _, None) if e.applied && !e.failed => {
                let (app, profile) = (display_app(&e.app), e.profile.clone());
                self.set_status(Status {
                    state: "switched",
                    message: format!("Switched to {} because {} is playing.", profile, app),
                    app: Some(app),
                    profile: Some(profile),
                });
            }
            (Some(_), _, None) => {}
            (None, Some(app), None) => {
                let app = display_app(app);
                self.set_status(Status { state: "held", message: format!("You chose a profile yourself, so automatic switching waits until {} stops and starts again.", app), app: Some(app), profile: active_profile.map(str::to_string) });
            }
            (None, None, None) => {
                if self.status.state != "error" || self.tracks.values().all(|t| !t.on) {
                    self.set_status(Status {
                        state: "watching",
                        app: None,
                        profile: None,
                        message: "Watching for the apps in your rules.".into(),
                    });
                }
            }
        }
        decision
    }

    /// The settings and profile before the first automatic switch, for reverting.
    pub fn remember(&mut self, snapshot: Map<String, Value>) {
        if let Some(e) = self.engaged.as_mut() {
            if e.snapshot.is_none() {
                e.snapshot = Some(snapshot);
            }
        }
    }

    /// The caller applied the profile of a `Switch`.
    pub fn switched(&mut self, profile: &str, app: &str) {
        if let Some(e) = self.engaged.as_mut() {
            e.applied = true;
            e.failed = false;
            e.profile = profile.to_string();
        }
        let app = display_app(app);
        self.set_status(Status {
            state: "switched",
            message: format!("Switched to {} because {} is playing.", profile, app),
            app: Some(app),
            profile: Some(profile.to_string()),
        });
    }

    /// The caller put back what a `Revert` asked for.
    pub fn reverted(&mut self, app: &str, to: Option<&str>) {
        let app = display_app(app);
        let message = match to {
            Some(p) => format!("{} stopped, so {} is back.", app, p),
            None => format!("{} stopped, so your earlier settings are back.", app),
        };
        self.set_status(Status {
            state: "watching",
            app: Some(app),
            profile: to.map(str::to_string),
            message,
        });
    }

    /// A switch or revert could not be carried out (a profile was deleted, say). The rule
    /// stays engaged so it is not retried every second; it is tried again when its app
    /// stops and starts again.
    pub fn failed(&mut self, what: &str, why: &str) {
        if let Some(e) = self.engaged.as_mut() {
            e.failed = true;
        }
        self.set_status(Status {
            state: "error",
            app: None,
            profile: None,
            message: format!("{}: {}", what, why),
        });
    }

    /// The user applied a profile by hand: drop any automatic switch (it is not reverted
    /// later) and keep every app that is playing now from triggering until it stops and
    /// starts again.
    pub fn manual(&mut self) {
        let dropped = self.engaged.take().map(|e| e.app);
        for t in self.tracks.values_mut() {
            if t.on || t.active_since.is_some() {
                t.disarmed = true;
            }
        }
        if let Some(app) = dropped {
            self.held = Some(app);
        }
    }

    /// Forgets everything (the feature was turned off or has no rules). The current
    /// settings stay as they are.
    pub fn reset(&mut self) {
        self.tracks.clear();
        self.engaged = None;
        self.held = None;
    }

    #[cfg(test)]
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// True once after the status changed.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The `autoProfile` event's data and the `state` event's `autoProfile` field.
    pub fn status_json(&self, cfg: &AutoProfilesConfig) -> Value {
        let previous = self.engaged.as_ref().and_then(|e| e.previous.clone());
        json!({
            "enabled": cfg.enabled,
            "state": self.status.state,
            "app": self.status.app,
            "profile": self.status.profile,
            "previous": previous,
            "revertTo": cfg.revert_to,
            "message": self.status.message,
            "sinceMs": self.since_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(app: &str, profile: &str) -> AutoRule {
        AutoRule {
            app: app.into(),
            profile: profile.into(),
        }
    }

    fn cfg(rules: Vec<AutoRule>) -> AutoProfilesConfig {
        AutoProfilesConfig {
            enabled: true,
            rules,
            ..Default::default()
        }
    }

    fn apps(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Runs the switcher once a second from `from` to `to` seconds with the same active
    /// apps, carrying out every decision as app.rs would, and returns the decisions.
    struct Sim {
        sw: Switcher,
        t0: Instant,
        active_profile: Option<String>,
    }

    impl Sim {
        fn new() -> Sim {
            Sim {
                sw: Switcher::default(),
                t0: Instant::now(),
                active_profile: Some("Music".into()),
            }
        }
        fn run(
            &mut self,
            c: &AutoProfilesConfig,
            from: u64,
            to: u64,
            active: &[&str],
        ) -> Vec<(u64, Decision)> {
            let mut out = Vec::new();
            for s in from..=to {
                let now = self.t0 + Duration::from_secs(s);
                if let Some(d) =
                    self.sw
                        .evaluate(now, &apps(active), c, self.active_profile.as_deref())
                {
                    match &d {
                        Decision::Switch {
                            profile,
                            app,
                            first,
                        } => {
                            if *first {
                                self.sw.remember(Map::new());
                            }
                            self.active_profile = Some(profile.clone());
                            self.sw.switched(profile, app);
                        }
                        Decision::Revert { target, app } => {
                            let to = match target {
                                RevertTarget::Profile(p) => Some(p.clone()),
                                RevertTarget::Snapshot { previous, .. } => previous.clone(),
                            };
                            self.active_profile = to.clone();
                            self.sw.reverted(app, to.as_deref());
                        }
                    }
                    out.push((s, d));
                }
            }
            out
        }
    }

    #[test]
    fn a_rule_fires_only_after_the_debounce() {
        let c = cfg(vec![rule("game.exe", "Gaming")]);
        let mut sim = Sim::new();
        assert!(
            sim.run(&c, 0, 2, &["game"]).is_empty(),
            "two seconds is not enough"
        );
        let d = sim.run(&c, 3, 3, &["game"]);
        assert_eq!(
            d,
            vec![(
                3,
                Decision::Switch {
                    profile: "Gaming".into(),
                    app: "game.exe".into(),
                    first: true
                }
            )]
        );
        assert_eq!(sim.sw.status().state, "switched");
        assert_eq!(
            sim.sw.status().message,
            "Switched to Gaming because game.exe is playing."
        );
        assert!(sim.sw.take_changed());
        assert!(!sim.sw.take_changed());
        // Staying active changes nothing.
        assert!(sim.run(&c, 4, 30, &["game"]).is_empty());
    }

    #[test]
    fn an_interrupted_start_begins_again() {
        let c = cfg(vec![rule("game.exe", "Gaming")]);
        let mut sim = Sim::new();
        assert!(sim.run(&c, 0, 2, &["game"]).is_empty());
        assert!(
            sim.run(&c, 3, 3, &[]).is_empty(),
            "a gap before the debounce ends restarts it"
        );
        assert!(sim.run(&c, 4, 6, &["game"]).is_empty());
        assert_eq!(sim.run(&c, 7, 7, &["game"]).len(), 1);
    }

    #[test]
    fn short_gaps_do_not_flip_back_and_a_stop_reverts() {
        let c = cfg(vec![rule("game.exe", "Gaming")]);
        let mut sim = Sim::new();
        sim.run(&c, 0, 3, &["game"]);
        assert!(
            sim.run(&c, 4, 12, &[]).is_empty(),
            "nine silent seconds are a pause, not a stop"
        );
        assert!(
            sim.run(&c, 13, 20, &["game"]).is_empty(),
            "and coming back changes nothing"
        );
        let d = sim.run(&c, 21, 31, &[]);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, 31, "ten seconds without audio is a stop");
        match &d[0].1 {
            Decision::Revert {
                target: RevertTarget::Snapshot { previous, .. },
                app,
            } => {
                assert_eq!(
                    previous.as_deref(),
                    Some("Music"),
                    "back to the profile active before"
                );
                assert_eq!(app, "game.exe");
            }
            other => panic!("unexpected {:?}", other),
        }
        assert_eq!(sim.active_profile.as_deref(), Some("Music"));
        assert_eq!(
            sim.sw.status().message,
            "game.exe stopped, so Music is back."
        );
        // It fires again when the game starts again.
        assert_eq!(sim.run(&c, 32, 35, &["game"]).len(), 1);
    }

    #[test]
    fn a_chosen_revert_profile_is_used() {
        let mut c = cfg(vec![rule("game.exe", "Gaming")]);
        c.revert_to = Some("General".into());
        let mut sim = Sim::new();
        sim.run(&c, 0, 3, &["game"]);
        let d = sim.run(&c, 4, 14, &[]);
        assert_eq!(
            d,
            vec![(
                14,
                Decision::Revert {
                    target: RevertTarget::Profile("General".into()),
                    app: "game.exe".into()
                }
            )]
        );
        assert_eq!(sim.active_profile.as_deref(), Some("General"));
    }

    #[test]
    fn the_first_matching_rule_wins() {
        let c = cfg(vec![
            rule("discord.exe", "Communication"),
            rule("game.exe", "Gaming"),
        ]);
        let mut sim = Sim::new();
        let d = sim.run(&c, 0, 3, &["game", "Discord"]);
        assert_eq!(
            d,
            vec![(
                3,
                Decision::Switch {
                    profile: "Communication".into(),
                    app: "discord.exe".into(),
                    first: true
                }
            )]
        );
        // Discord stops: the game, still playing, takes over without going back first.
        let d = sim.run(&c, 4, 14, &["game"]);
        assert_eq!(
            d,
            vec![(
                14,
                Decision::Switch {
                    profile: "Gaming".into(),
                    app: "game.exe".into(),
                    first: false
                }
            )]
        );
        // Discord starts again: it has priority.
        let d = sim.run(&c, 15, 18, &["game", "discord"]);
        assert_eq!(
            d,
            vec![(
                18,
                Decision::Switch {
                    profile: "Communication".into(),
                    app: "discord.exe".into(),
                    first: false
                }
            )]
        );
        // Both stop: back to what was there before the first switch.
        let d = sim.run(&c, 19, 30, &[]);
        assert_eq!(d.len(), 1);
        assert!(
            matches!(&d[0].1, Decision::Revert { target: RevertTarget::Snapshot { previous: Some(p), .. }, .. } if p == "Music")
        );
    }

    #[test]
    fn a_later_rule_starting_does_not_replace_an_earlier_one() {
        let c = cfg(vec![
            rule("discord.exe", "Communication"),
            rule("game.exe", "Gaming"),
        ]);
        let mut sim = Sim::new();
        sim.run(&c, 0, 3, &["discord"]);
        assert!(sim.run(&c, 4, 20, &["discord", "game"]).is_empty());
    }

    #[test]
    fn a_manual_choice_is_never_overridden() {
        let c = cfg(vec![rule("game.exe", "Gaming")]);
        let mut sim = Sim::new();
        sim.run(&c, 0, 3, &["game"]);
        // The user picks Movies while the game plays.
        sim.sw.manual();
        sim.active_profile = Some("Movies".into());
        assert!(
            sim.run(&c, 4, 40, &["game"]).is_empty(),
            "no switch back to Gaming while the game plays"
        );
        assert_eq!(sim.sw.status().state, "held");
        // Short gaps are not a restart either.
        assert!(sim.run(&c, 41, 45, &[]).is_empty());
        assert!(sim.run(&c, 46, 60, &["game"]).is_empty());
        // The game stops: nothing is reverted (the user's choice stays)...
        assert!(sim.run(&c, 61, 75, &[]).is_empty());
        assert_eq!(sim.active_profile.as_deref(), Some("Movies"));
        assert_eq!(sim.sw.status().state, "watching");
        // ...and when it starts again the rule fires, going back to Movies afterwards.
        let d = sim.run(&c, 76, 79, &["game"]);
        assert_eq!(
            d,
            vec![(
                79,
                Decision::Switch {
                    profile: "Gaming".into(),
                    app: "game.exe".into(),
                    first: true
                }
            )]
        );
        let d = sim.run(&c, 80, 95, &[]);
        assert!(
            matches!(&d[0].1, Decision::Revert { target: RevertTarget::Snapshot { previous: Some(p), .. }, .. } if p == "Movies")
        );
    }

    #[test]
    fn a_manual_choice_during_the_debounce_holds_too() {
        let c = cfg(vec![rule("game.exe", "Gaming")]);
        let mut sim = Sim::new();
        sim.run(&c, 0, 1, &["game"]);
        sim.sw.manual();
        assert!(sim.run(&c, 2, 30, &["game"]).is_empty());
    }

    #[test]
    fn unknown_and_unrelated_apps_do_nothing() {
        let c = cfg(vec![rule("game.exe", "Gaming")]);
        let mut sim = Sim::new();
        assert!(sim
            .run(&c, 0, 30, &["spotify", "", "gamebar", "game.exe.bak"])
            .is_empty());
        assert_eq!(sim.sw.status().state, "watching");
        assert!(
            sim.sw.tracks.keys().all(|k| k == "game"),
            "only apps named by a rule are tracked"
        );
    }

    #[test]
    fn matching_ignores_case_and_the_exe_ending() {
        let c = cfg(vec![rule("Game.EXE", "Gaming")]);
        let mut sim = Sim::new();
        assert_eq!(sim.run(&c, 0, 3, &["GAME"]).len(), 1);
    }

    #[test]
    fn a_failed_switch_is_not_retried_every_second_and_reverts_nothing() {
        let c = cfg(vec![rule("game.exe", "Deleted")]);
        let mut sw = Switcher::default();
        let t0 = Instant::now();
        let mut decisions = 0;
        for s in 0..=20 {
            if let Some(Decision::Switch { .. }) =
                sw.evaluate(t0 + Duration::from_secs(s), &apps(&["game"]), &c, None)
            {
                decisions += 1;
                sw.failed(
                    "Could not switch to Deleted",
                    "There is no profile called \"Deleted\".",
                );
            }
        }
        assert_eq!(decisions, 1);
        assert_eq!(sw.status().state, "error");
        let mut later = None;
        for s in 21..=40 {
            later = later.or(sw.evaluate(t0 + Duration::from_secs(s), &[], &c, None));
        }
        assert!(
            later.is_none(),
            "nothing was applied, so nothing is reverted"
        );
        assert_eq!(sw.status().state, "watching");
    }

    #[test]
    fn a_failed_later_switch_keeps_its_message_and_still_reverts() {
        let c = cfg(vec![
            rule("discord.exe", "Deleted"),
            rule("game.exe", "Gaming"),
        ]);
        let mut sim = Sim::new();
        sim.run(&c, 0, 3, &["game"]);
        let t = sim.t0 + Duration::from_secs(7);
        let mut seen = None;
        for s in 4..=7 {
            seen = seen.or(sim.sw.evaluate(
                sim.t0 + Duration::from_secs(s),
                &apps(&["game", "discord"]),
                &c,
                Some("Gaming"),
            ));
        }
        assert!(matches!(&seen, Some(Decision::Switch { first: false, .. })));
        sim.sw.failed("Could not switch to Deleted", "gone");
        assert!(sim
            .sw
            .evaluate(
                t + Duration::from_secs(1),
                &apps(&["game", "discord"]),
                &c,
                Some("Gaming")
            )
            .is_none());
        assert_eq!(
            sim.sw.status().state,
            "error",
            "the problem stays on screen"
        );
        // Gaming was applied earlier, so stopping both still goes back.
        let mut d = None;
        for s in 9..=25 {
            d = d.or(sim
                .sw
                .evaluate(sim.t0 + Duration::from_secs(s), &[], &c, Some("Gaming")));
        }
        assert!(matches!(d, Some(Decision::Revert { .. })));
    }

    #[test]
    fn turning_off_forgets_without_reverting() {
        let mut c = cfg(vec![rule("game.exe", "Gaming")]);
        let mut sim = Sim::new();
        sim.run(&c, 0, 3, &["game"]);
        c.enabled = false;
        assert!(sim.run(&c, 4, 20, &[]).is_empty());
        assert_eq!(sim.sw.status().state, "off");
        assert_eq!(
            sim.active_profile.as_deref(),
            Some("Gaming"),
            "the settings stay as they are"
        );
        c.enabled = true;
        assert_eq!(
            sim.run(&c, 21, 24, &["game"]).len(),
            1,
            "a fresh start once on again"
        );
    }

    #[test]
    fn removing_the_rule_in_effect_reverts() {
        let mut c = cfg(vec![rule("game.exe", "Gaming"), rule("x.exe", "Movies")]);
        let mut sim = Sim::new();
        sim.run(&c, 0, 3, &["game"]);
        c.rules.remove(0);
        let d = sim.run(&c, 4, 4, &["game"]);
        assert!(matches!(&d[..], [(4, Decision::Revert { .. })]));
    }

    #[test]
    fn config_sanitize_and_round_trip() {
        let text = r#"{"Version": 0, "Enabled": true, "Rules": [
            {"App": "Game.exe", "Profile": " Gaming "},
            {"App": "game", "Profile": "Music"},
            {"App": "C:\\x\\evil.exe", "Profile": "Gaming"},
            {"App": "ok", "Profile": "CON"},
            {"App": "", "Profile": "Gaming"},
            {"App": "discord", "Profile": "Communication"}
        ], "RevertTo": "../x", "Future": {"A": 1}}"#;
        let mut c: AutoProfilesConfig = serde_json::from_str(text).unwrap();
        assert!(c.sanitize());
        assert_eq!(c.version, CONFIG_VERSION);
        assert_eq!(
            c.rules,
            vec![
                rule("game.exe", "Gaming"),
                rule("discord.exe", "Communication")
            ]
        );
        assert_eq!(c.revert_to, None);
        assert_eq!(
            c.extra.get("Future"),
            Some(&json!({"A": 1})),
            "fields from a newer version are kept"
        );
        assert!(!c.sanitize(), "sanitizing twice changes nothing");
        let saved = serde_json::to_value(&c).unwrap();
        assert_eq!(
            saved["Rules"][0],
            json!({"App": "game.exe", "Profile": "Gaming"})
        );
        assert_eq!(saved["Future"], json!({"A": 1}));
        let back: AutoProfilesConfig = serde_json::from_value(saved).unwrap();
        assert_eq!(back, c);
        // A newer version number is kept.
        let mut newer: AutoProfilesConfig = serde_json::from_str(r#"{"Version": 4}"#).unwrap();
        newer.sanitize();
        assert_eq!(newer.version, 4);
        // At most MAX_RULES.
        let mut many = cfg((0..MAX_RULES + 5)
            .map(|i| rule(&format!("app{}.exe", i), "Gaming"))
            .collect());
        many.sanitize();
        assert_eq!(many.rules.len(), MAX_RULES);
    }

    #[test]
    fn renaming_a_profile_follows_into_the_rules() {
        let mut c = cfg(vec![rule("game.exe", "Gaming"), rule("x.exe", "Music")]);
        c.revert_to = Some("gaming".into());
        assert!(c.rename_profile("GAMING", "Games"));
        assert_eq!(c.rules[0].profile, "Games");
        assert_eq!(c.rules[1].profile, "Music");
        assert_eq!(c.revert_to.as_deref(), Some("Games"));
        assert!(!c.rename_profile("Nothing", "X"));
    }
}
