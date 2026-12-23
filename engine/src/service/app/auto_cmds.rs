//! Automatic profile switching on the command thread (a child module of app.rs so it
//! shares AppService's state): the `profile.autoGet` and `profile.autoSet` commands, and
//! the check that runs on the mixer's timer. The rule engine is service/auto_profiles.rs;
//! docs/configuration.md#automatic-switching and docs/protocol.md describe the behaviour.

use super::AppService;
use crate::service::auto_profiles::{self, Decision, RevertTarget, MAX_RULES};
use crate::service::profiles;
use crate::service::protocol::{emit, log, Args, CmdError, Code};
use serde_json::{json, Value};
use std::time::Instant;

impl AppService {
    /// Runs after every mixer tick (five times a second). Cheap when switching is off: it
    /// only tells the mixer not to scan for it.
    pub(super) fn auto_profiles_tick(&mut self) {
        let watching = self.settings.auto_profiles.watching();
        self.mixer.set_auto_watch(watching);
        let active = if watching {
            self.mixer.active_apps()
        } else {
            Vec::new()
        };
        let decision = self.auto.evaluate(
            Instant::now(),
            &active,
            &self.settings.auto_profiles,
            self.settings.active_profile.as_deref(),
        );
        match decision {
            Some(Decision::Switch {
                profile,
                app,
                first,
            }) => {
                if first {
                    self.auto.remember(profiles::snapshot(&self.settings));
                }
                match self.apply_named_profile(&profile) {
                    Ok(stored) => {
                        log(&format!(
                            "auto profiles: switched to {} because {} is playing",
                            stored, app
                        ));
                        self.auto.switched(&stored, &app);
                    }
                    Err(e) => {
                        log(&format!(
                            "auto profiles: could not switch to {}: {}",
                            profile, e.message
                        ));
                        self.auto
                            .failed(&format!("Could not switch to {}", profile), &e.message);
                    }
                }
            }
            Some(Decision::Revert { target, app }) => {
                let result = match target {
                    RevertTarget::Profile(name) => self.apply_named_profile(&name).map(Some),
                    RevertTarget::Snapshot { settings, previous } => {
                        self.apply_profile(&settings).map(|_| {
                            self.settings.active_profile = previous.clone();
                            self.settings.save();
                            self.emit_profile_list();
                            previous
                        })
                    }
                };
                match result {
                    Ok(to) => {
                        log(&format!(
                            "auto profiles: {} stopped; back to {}",
                            app,
                            to.as_deref().unwrap_or("the earlier settings")
                        ));
                        self.auto.reverted(&app, to.as_deref());
                    }
                    Err(e) => {
                        log(&format!(
                            "auto profiles: could not go back after {} stopped: {}",
                            app, e.message
                        ));
                        self.auto
                            .failed("Could not go back to the earlier profile", &e.message);
                    }
                }
            }
            None => {}
        }
        if self.auto.take_changed() {
            emit(
                "autoProfile",
                self.auto.status_json(&self.settings.auto_profiles),
            );
            self.emit_state();
        }
    }

    /// Applies a stored profile the way `profile.apply` does, without counting as a
    /// manual choice. Returns the stored name.
    fn apply_named_profile(&mut self, name: &str) -> Result<String, CmdError> {
        let store = profiles::Store::open_default()?;
        let (stored, map) = store.read(name)?;
        let result = self.apply_profile(&map)?;
        for note in result["notes"].as_array().into_iter().flatten() {
            log(&format!(
                "auto profiles: {}",
                note.as_str().unwrap_or_default()
            ));
        }
        self.settings.active_profile = Some(stored.clone());
        self.settings.save();
        if let Ok(list) = self.profile_list(&store) {
            emit("profiles", list);
        }
        Ok(stored)
    }

    fn emit_profile_list(&self) {
        if let Ok(store) = profiles::Store::open_default() {
            if let Ok(list) = self.profile_list(&store) {
                emit("profiles", list);
            }
        }
    }

    /// `profile.autoGet` and `profile.autoSet`.
    pub(super) fn auto_command(
        &mut self,
        a: &Args,
        store: &profiles::Store,
    ) -> Result<Value, CmdError> {
        if a.cmd() == "profile.autoSet" {
            let mut next = self.settings.auto_profiles.clone();
            if let Some(on) = a.0.get("enabled").and_then(Value::as_bool) {
                next.enabled = on;
            }
            if let Some(raw) = a.0.get("rules") {
                let list = raw.as_array().ok_or_else(|| {
                    CmdError::invalid("\"rules\" must be a list of {app, profile}.")
                })?;
                if list.len() > MAX_RULES {
                    return Err(CmdError::invalid(format!(
                        "At most {} rules can be kept.",
                        MAX_RULES
                    )));
                }
                let mut rules = Vec::new();
                for (i, r) in list.iter().enumerate() {
                    let field = |k: &str| r.get(k).and_then(Value::as_str).map(str::to_string);
                    let (Some(app), Some(profile)) = (field("app"), field("profile")) else {
                        return Err(CmdError::invalid(format!(
                            "Rule {} needs \"app\" and \"profile\".",
                            i + 1
                        )));
                    };
                    let rule = auto_profiles::check_rule(&app, &profile)
                        .map_err(|e| CmdError::invalid(format!("Rule {}: {}", i + 1, e)))?;
                    if rules.iter().any(|x: &auto_profiles::AutoRule| {
                        crate::mixer::config::exe_key(&x.app)
                            == crate::mixer::config::exe_key(&rule.app)
                    }) {
                        return Err(CmdError::invalid(format!(
                            "Rule {}: {} already has a rule.",
                            i + 1,
                            rule.app
                        )));
                    }
                    let stored = store.find(&rule.profile)?.ok_or_else(|| {
                        CmdError::new(
                            Code::NotFound,
                            format!(
                                "Rule {}: there is no profile called \"{}\".",
                                i + 1,
                                rule.profile
                            ),
                        )
                    })?;
                    rules.push(auto_profiles::AutoRule {
                        app: rule.app,
                        profile: stored,
                    });
                }
                next.rules = rules;
            }
            match a.0.get("revertTo") {
                None => {}
                Some(Value::Null) => next.revert_to = None,
                Some(Value::String(s)) if s.trim().is_empty() => next.revert_to = None,
                Some(Value::String(s)) => {
                    let name =
                        crate::service::validate::profile_name(s).map_err(CmdError::invalid)?;
                    let stored = store.find(&name)?.ok_or_else(|| {
                        CmdError::new(
                            Code::NotFound,
                            format!("There is no profile called \"{}\".", name),
                        )
                    })?;
                    next.revert_to = Some(stored);
                }
                Some(_) => {
                    return Err(CmdError::invalid(
                        "\"revertTo\" must be a profile name or null.",
                    ))
                }
            }
            if next != self.settings.auto_profiles {
                self.settings.auto_profiles = next;
                self.settings.save();
                // Takes effect at the next tick (a fifth of a second).
                self.auto_profiles_tick();
            }
        }
        Ok(self.auto_json(store))
    }

    /// The reply to both commands: the rules, what the switcher is doing, the apps with
    /// an audio session now (to pick from) and which rule names a missing profile.
    fn auto_json(&mut self, store: &profiles::Store) -> Value {
        let ctx = super::mixer_cmds::context(
            &self.source,
            &self.output,
            &self.devices,
            &self.engine,
            self.is_on,
            self.testing,
        );
        self.mixer.scan_if_stale(&ctx);
        let names = store.list().unwrap_or_default();
        let exists = |n: &str| names.iter().any(|x| x.eq_ignore_ascii_case(n));
        let cfg = &self.settings.auto_profiles;
        let mut config = cfg.to_json();
        if let Some(rules) = config["rules"].as_array_mut() {
            for r in rules.iter_mut() {
                let missing = !exists(r["profile"].as_str().unwrap_or_default());
                r["missing"] = json!(missing);
            }
        }
        let apps: Vec<Value> = self
            .mixer
            .seen_apps()
            .into_iter()
            .map(|(exe, name, active)| json!({ "exe": exe, "name": name, "active": active }))
            .collect();
        json!({
            "config": config,
            "status": self.auto.status_json(cfg),
            "apps": apps,
            "profiles": names,
            "activateAfterMs": auto_profiles::ACTIVATE_AFTER.as_millis() as u64,
            "releaseAfterMs": auto_profiles::RELEASE_AFTER.as_millis() as u64,
        })
    }
}
