//! Decides which device Windows should play to while Soundstage captures: what to remember
//! when it takes the Windows output over, and what to put back afterwards. Plain logic with
//! no Windows calls, so it is unit-tested on any platform; app.rs makes the calls.

/// The output to remember before Windows is pointed at a capture device. None when Windows
/// already plays to the device Soundstage switched it to (`routed`): that is a capture
/// device, not the user's own choice, and must not replace what was remembered.
pub fn to_remember(current: Option<&str>, routed: Option<&str>) -> Option<String> {
    current.filter(|c| Some(*c) != routed).map(str::to_string)
}

/// What `restore_candidates` looks at.
pub struct Restore<'a> {
    /// What Windows plays to now.
    pub current: Option<&'a str>,
    /// The capture device Soundstage switched Windows to, if it did in this run.
    pub routed: Option<&'a str>,
    /// The capture device in use.
    pub source: Option<&'a str>,
    /// The "Switch the Windows output for me" setting.
    pub auto_switch: bool,
    /// What Windows played to before.
    pub previous: Option<&'a str>,
    pub headphones: Option<&'a str>,
    /// Every other real device present, for when both of those are gone: anything is better
    /// than leaving Windows on a capture device nobody reads.
    pub others: Vec<&'a str>,
}

/// The devices to try, in order, to give Windows a real output back; empty when there is
/// nothing to undo. A switch Soundstage made is undone even if the setting was turned off
/// since, and even if another capture device is chosen now.
pub fn restore_candidates(r: &Restore) -> Vec<String> {
    let ours = r.routed.or(r.source.filter(|_| r.auto_switch));
    if ours.is_none() || r.current != ours {
        return Vec::new();
    }
    [r.previous, r.headphones]
        .into_iter()
        .flatten()
        .chain(r.others.iter().copied())
        .filter(|d| Some(*d) != ours && Some(*d) != r.source)
        .map(str::to_string)
        .collect()
}

/// Why Soundstage points Windows at the capture device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Spatial audio starts (or restarts): what Windows plays to now is the user's latest
    /// choice and is remembered, as `to_remember` decides.
    Start,
    /// The user pressed "Switch back" after another program (or Windows) moved the output
    /// away: they turned that output down, so it is not remembered and the output from
    /// before spatial audio stays the one to restore.
    SwitchBack,
}

/// The output to remember when Soundstage routes Windows to the capture device for `why`.
pub fn remember_for(why: Why, current: Option<&str>, routed: Option<&str>) -> Option<String> {
    match why {
        Why::Start => to_remember(current, routed),
        Why::SwitchBack => None,
    }
}

/// The output to remember after the user chose "Keep" for `chosen`, the device Windows
/// moved to while spatial audio was on. It is their latest real choice, so it replaces the
/// remembered output: if Windows comes back to the capture device later, turning spatial
/// audio off restores `chosen`, not an older device. Never a capture device.
pub fn remember_kept(chosen: &str, routed: Option<&str>, source: Option<&str>) -> Option<String> {
    (!chosen.is_empty() && Some(chosen) != routed && Some(chosen) != source)
        .then(|| chosen.to_string())
}

/// How long a new Windows output must stay put before Soundstage says anything, so a brief
/// flip (a device re-enumerating, a driver reset) does not raise a notice.
pub const SETTLE_MS: u64 = 1500;

/// How long after headphones connect a move of the Windows output to them counts as Windows'
/// own doing.
pub const CONNECT_MS: u64 = 5000;

/// What the watch wants the app to do after looking at the Windows output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    Nothing,
    /// Windows has played to this device (not the capture device) for `SETTLE_MS`.
    Show(String),
    /// The notice no longer applies (Windows is back on the capture device, or Soundstage
    /// no longer routes it).
    Hide,
}

/// Watches the Windows output while spatial audio is on and Soundstage routed it to the
/// capture device. It never switches anything: it only says when to show or hide the
/// "Windows now plays to …" notice, and when Windows moved to headphones just because they
/// were connected. Plain logic with the time passed in, so it is tested
/// without a clock or Windows.
#[derive(Debug, Default)]
pub struct Watch {
    /// A new output seen, and when (ms), until it has stayed `SETTLE_MS`.
    pending: Option<(String, u64)>,
    /// The output the notice is about, while it shows.
    shown: Option<String>,
    /// The output the user chose to keep: no notice for it until spatial audio is turned
    /// off and on again or Windows goes back to the capture device.
    kept: Option<String>,
    /// Headphones that were just connected, and when (ms).
    connected: Option<(String, u64)>,
}

impl Watch {
    /// Soundstage plays to headphones that were just connected.
    pub fn headphones_connected(&mut self, now_ms: u64, id: &str) {
        self.connected = Some((id.to_string(), now_ms));
    }

    /// True once per connection when Windows moved to the headphones that were just
    /// connected, so the app points it back at the capture device. A second move is
    /// somebody's choice and gets the notice; an output the user kept is left alone.
    pub fn moved_by_connecting(&mut self, now_ms: u64, current: Option<&str>) -> bool {
        let Some((id, since)) = &self.connected else {
            return false;
        };
        if now_ms.saturating_sub(*since) > CONNECT_MS || self.kept.is_some() {
            self.connected = None;
            return false;
        }
        if current != Some(id.as_str()) {
            return false;
        }
        self.connected = None;
        true
    }

    /// The output the notice is about, while it shows.
    pub fn shown(&self) -> Option<&str> {
        self.shown.as_deref()
    }

    /// The output the user chose to keep in this session, if any.
    pub fn kept(&self) -> Option<&str> {
        self.kept.as_deref()
    }

    /// True while a new output waits out `SETTLE_MS`.
    pub fn settling(&self) -> bool {
        self.pending.is_some()
    }

    /// Looks at what Windows plays to (`current`) against the capture device Soundstage
    /// routed it to (`routed`, None when it did not route it or no longer does).
    pub fn observe(&mut self, now_ms: u64, current: Option<&str>, routed: Option<&str>) -> Seen {
        let Some(routed) = routed else {
            self.pending = None;
            return self.hide();
        };
        let Some(current) = current else {
            // No default output at all (every device gone): nothing to switch back to.
            self.pending = None;
            return self.hide();
        };
        if current == routed {
            // Back on the capture device: the next change away is news again.
            self.pending = None;
            self.kept = None;
            return self.hide();
        }
        if self.kept.as_deref() == Some(current) || self.shown.as_deref() == Some(current) {
            self.pending = None;
            return Seen::Nothing;
        }
        match &self.pending {
            Some((id, since)) if id == current => {
                if now_ms.saturating_sub(*since) < SETTLE_MS {
                    return Seen::Nothing;
                }
                self.pending = None;
                // A different output than the one kept: ask again.
                self.kept = None;
                self.shown = Some(current.to_string());
                Seen::Show(current.to_string())
            }
            _ => {
                self.pending = Some((current.to_string(), now_ms));
                Seen::Nothing
            }
        }
    }

    /// The user chose "Keep": the shown output is kept for this session. Returns it, or
    /// None when no notice was showing.
    pub fn keep(&mut self) -> Option<String> {
        let chosen = self.shown.take()?;
        self.pending = None;
        self.kept = Some(chosen.clone());
        Some(chosen)
    }

    /// Soundstage routed Windows back to the capture device ("Switch back"). True if a
    /// notice was showing.
    pub fn switched_back(&mut self) -> bool {
        self.pending = None;
        self.kept = None;
        self.shown.take().is_some()
    }

    /// Spatial audio was turned on or off: forget everything, the kept output included.
    /// True if a notice was showing.
    pub fn reset(&mut self) -> bool {
        self.pending = None;
        self.connected = None;
        self.kept = None;
        self.shown.take().is_some()
    }

    fn hide(&mut self) -> Seen {
        if self.shown.take().is_some() {
            Seen::Hide
        } else {
            Seen::Nothing
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Restore<'static> {
        Restore {
            current: Some("cableA"),
            routed: Some("cableA"),
            source: Some("cableA"),
            auto_switch: true,
            previous: Some("speakers"),
            headphones: Some("phones"),
            others: Vec::new(),
        }
    }

    #[test]
    fn remembers_the_users_output_but_never_our_own_switch() {
        assert_eq!(
            to_remember(Some("speakers"), None).as_deref(),
            Some("speakers")
        );
        // The capture device changed from cableA while on: Windows plays to cableA because
        // Soundstage put it there.
        assert_eq!(to_remember(Some("cableA"), Some("cableA")), None);
        // The user picked another output in Windows meanwhile.
        assert_eq!(
            to_remember(Some("monitor"), Some("cableA")).as_deref(),
            Some("monitor")
        );
        assert_eq!(to_remember(None, None), None);
    }

    #[test]
    fn restores_the_previous_output_then_the_headphones() {
        assert_eq!(restore_candidates(&base()), ["speakers", "phones"]);
        assert_eq!(
            restore_candidates(&Restore {
                previous: None,
                ..base()
            }),
            ["phones"]
        );
        assert_eq!(
            restore_candidates(&Restore {
                previous: Some("cableA"),
                ..base()
            }),
            ["phones"]
        );
    }

    #[test]
    fn other_devices_come_last_and_only_when_there_is_something_to_undo() {
        let others = || vec!["cableA", "monitor"];
        assert_eq!(
            restore_candidates(&Restore {
                others: others(),
                ..base()
            }),
            ["speakers", "phones", "monitor"]
        );
        assert!(restore_candidates(&Restore {
            current: Some("speakers"),
            others: others(),
            ..base()
        })
        .is_empty());
    }

    #[test]
    fn a_switch_is_undone_after_the_setting_is_turned_off() {
        assert_eq!(
            restore_candidates(&Restore {
                auto_switch: false,
                ..base()
            }),
            ["speakers", "phones"]
        );
        // Also when the capture device was changed after that.
        assert_eq!(
            restore_candidates(&Restore {
                auto_switch: false,
                source: Some("cableB"),
                ..base()
            }),
            ["speakers", "phones"]
        );
        // Never switched, setting off: Windows is the user's business.
        assert!(restore_candidates(&Restore {
            auto_switch: false,
            routed: None,
            ..base()
        })
        .is_empty());
    }

    #[test]
    fn an_output_the_user_chose_is_left_alone() {
        assert!(restore_candidates(&Restore {
            current: Some("monitor"),
            ..base()
        })
        .is_empty());
        assert!(restore_candidates(&Restore {
            current: None,
            routed: None,
            source: None,
            ..base()
        })
        .is_empty());
    }

    #[test]
    fn a_leftover_switch_from_an_earlier_run_is_undone() {
        assert_eq!(
            restore_candidates(&Restore {
                routed: None,
                ..base()
            }),
            ["speakers", "phones"]
        );
    }

    #[test]
    fn switch_back_keeps_the_output_from_before_spatial_audio() {
        // Spatial audio started from the speakers; a game moved Windows to a USB headset.
        assert_eq!(
            remember_for(Why::Start, Some("speakers"), None).as_deref(),
            Some("speakers")
        );
        assert_eq!(
            remember_for(Why::SwitchBack, Some("usb"), Some("cableA")),
            None
        );
        // Same as before for a start: the owner's rule.
        assert_eq!(
            remember_for(Why::Start, Some("monitor"), Some("cableA")).as_deref(),
            Some("monitor")
        );
        assert_eq!(
            remember_for(Why::Start, Some("cableA"), Some("cableA")),
            None
        );
        // After switching back, turning spatial audio off goes to the speakers, not the headset.
        assert_eq!(restore_candidates(&base()), ["speakers", "phones"]);
    }

    #[test]
    fn keep_makes_the_chosen_output_the_one_to_restore() {
        assert_eq!(
            remember_kept("monitor", Some("cableA"), Some("cableA")).as_deref(),
            Some("monitor")
        );
        // Keeping the headphones themselves (spatial audio bypassed) is a real choice too.
        assert_eq!(
            remember_kept("phones", Some("cableA"), Some("cableA")).as_deref(),
            Some("phones")
        );
        // Never a capture device.
        assert_eq!(
            remember_kept("cableA", Some("cableA"), Some("cableA")),
            None
        );
        assert_eq!(
            remember_kept("cableB", Some("cableA"), Some("cableB")),
            None
        );
        assert_eq!(remember_kept("", Some("cableA"), None), None);
    }

    #[test]
    fn after_keep_turning_off_leaves_the_kept_output_alone() {
        // Kept the monitor: Windows plays to it, so there is nothing to undo.
        let kept = remember_kept("monitor", Some("cableA"), Some("cableA"));
        let r = Restore {
            current: Some("monitor"),
            previous: kept.as_deref(),
            ..base()
        };
        assert!(restore_candidates(&r).is_empty());
        // Windows went back to the capture device later (by hand, say): off restores the
        // kept output, not the one from before spatial audio.
        let r = Restore {
            current: Some("cableA"),
            previous: kept.as_deref(),
            ..base()
        };
        assert_eq!(restore_candidates(&r), ["monitor", "phones"]);
    }

    #[test]
    fn a_notice_waits_for_the_change_to_settle() {
        let mut w = Watch::default();
        assert_eq!(w.observe(0, Some("cableA"), Some("cableA")), Seen::Nothing);
        assert_eq!(
            w.observe(100, Some("speakers"), Some("cableA")),
            Seen::Nothing
        );
        assert!(w.settling());
        assert_eq!(
            w.observe(100 + SETTLE_MS - 1, Some("speakers"), Some("cableA")),
            Seen::Nothing
        );
        assert_eq!(
            w.observe(100 + SETTLE_MS, Some("speakers"), Some("cableA")),
            Seen::Show("speakers".into())
        );
        assert_eq!(w.shown(), Some("speakers"));
        assert!(!w.settling());
        // Shown once, not again on every look.
        assert_eq!(
            w.observe(5000, Some("speakers"), Some("cableA")),
            Seen::Nothing
        );
    }

    #[test]
    fn a_brief_flip_raises_nothing() {
        let mut w = Watch::default();
        assert_eq!(
            w.observe(0, Some("speakers"), Some("cableA")),
            Seen::Nothing
        );
        assert_eq!(
            w.observe(400, Some("cableA"), Some("cableA")),
            Seen::Nothing
        );
        assert_eq!(
            w.observe(3000, Some("cableA"), Some("cableA")),
            Seen::Nothing
        );
        // A flip to another device restarts the wait.
        assert_eq!(
            w.observe(3100, Some("speakers"), Some("cableA")),
            Seen::Nothing
        );
        assert_eq!(
            w.observe(3600, Some("monitor"), Some("cableA")),
            Seen::Nothing
        );
        assert_eq!(
            w.observe(3600 + SETTLE_MS - 1, Some("monitor"), Some("cableA")),
            Seen::Nothing
        );
        assert_eq!(
            w.observe(3600 + SETTLE_MS, Some("monitor"), Some("cableA")),
            Seen::Show("monitor".into())
        );
    }

    #[test]
    fn the_notice_goes_when_windows_comes_back_or_routing_ends() {
        let mut w = Watch::default();
        w.observe(0, Some("speakers"), Some("cableA"));
        w.observe(SETTLE_MS, Some("speakers"), Some("cableA"));
        assert_eq!(
            w.observe(SETTLE_MS + 10, Some("cableA"), Some("cableA")),
            Seen::Hide
        );
        assert_eq!(w.shown(), None);
        w.observe(10_000, Some("speakers"), Some("cableA"));
        w.observe(20_000, Some("speakers"), Some("cableA"));
        assert_eq!(w.observe(20_001, Some("speakers"), None), Seen::Hide);
        // No default output at all: nothing to say.
        assert_eq!(w.observe(30_000, None, Some("cableA")), Seen::Nothing);
    }

    #[test]
    fn keep_is_not_asked_about_again_until_something_changes() {
        let mut w = Watch::default();
        w.observe(0, Some("speakers"), Some("cableA"));
        w.observe(SETTLE_MS, Some("speakers"), Some("cableA"));
        assert_eq!(w.keep().as_deref(), Some("speakers"));
        assert_eq!(w.shown(), None);
        assert_eq!(w.kept(), Some("speakers"));
        assert_eq!(
            w.observe(60_000, Some("speakers"), Some("cableA")),
            Seen::Nothing
        );
        assert_eq!(
            w.observe(90_000, Some("speakers"), Some("cableA")),
            Seen::Nothing
        );
        // Nothing showing: keep does nothing.
        assert_eq!(w.keep(), None);
        // The output changes again: asked about the new one.
        w.observe(100_000, Some("monitor"), Some("cableA"));
        assert_eq!(
            w.observe(100_000 + SETTLE_MS, Some("monitor"), Some("cableA")),
            Seen::Show("monitor".into())
        );
        assert_eq!(w.kept(), None);
    }

    #[test]
    fn keep_ends_when_windows_returns_or_spatial_audio_is_toggled() {
        let mut w = Watch::default();
        w.observe(0, Some("speakers"), Some("cableA"));
        w.observe(SETTLE_MS, Some("speakers"), Some("cableA"));
        w.keep();
        // Back on the capture device, then away to the kept output again: asked again.
        w.observe(5000, Some("cableA"), Some("cableA"));
        assert_eq!(w.kept(), None);
        w.observe(6000, Some("speakers"), Some("cableA"));
        assert_eq!(
            w.observe(6000 + SETTLE_MS, Some("speakers"), Some("cableA")),
            Seen::Show("speakers".into())
        );
        w.keep();
        assert!(!w.reset());
        assert_eq!(w.kept(), None);
        // A notice showing at the reset is reported, so the app can take it down.
        w.observe(20_000, Some("phones"), Some("cableA"));
        w.observe(20_000 + SETTLE_MS, Some("phones"), Some("cableA"));
        assert!(w.reset());
    }

    #[test]
    fn connecting_headphones_moves_windows_back_only_once() {
        let mut w = Watch::default();
        assert!(!w.moved_by_connecting(0, Some("phones")));
        w.headphones_connected(1000, "phones");
        assert!(!w.moved_by_connecting(1100, Some("cableA")));
        assert!(w.moved_by_connecting(1500, Some("phones")));
        assert!(!w.moved_by_connecting(2000, Some("phones")));
        // Too late to be Windows' own reaction: the notice asks instead.
        w.headphones_connected(10_000, "phones");
        assert!(!w.moved_by_connecting(10_001 + CONNECT_MS, Some("phones")));
        // The user kept another output in this session.
        w.observe(20_000, Some("monitor"), Some("cableA"));
        w.observe(20_000 + SETTLE_MS, Some("monitor"), Some("cableA"));
        w.keep();
        w.headphones_connected(30_000, "phones");
        assert!(!w.moved_by_connecting(30_100, Some("phones")));
        assert_eq!(w.kept(), Some("monitor"));
    }

    #[test]
    fn switch_back_takes_the_notice_down() {
        let mut w = Watch::default();
        w.observe(0, Some("speakers"), Some("cableA"));
        w.observe(SETTLE_MS, Some("speakers"), Some("cableA"));
        assert!(w.switched_back());
        assert!(!w.switched_back());
        assert_eq!(
            w.observe(SETTLE_MS + 50, Some("cableA"), Some("cableA")),
            Seen::Nothing
        );
    }
}
