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
}

/// The devices to try, in order, to give Windows a real output back; empty when there is
/// nothing to undo. A switch Soundstage made is undone even if the setting was turned off
/// since, and even if another capture device is chosen now.
pub fn restore_candidates(r: &Restore) -> Vec<String> {
    let ours = r.routed.or(r.source.filter(|_| r.auto_switch));
    if ours.is_none() || r.current != ours {
        return Vec::new();
    }
    [r.previous, r.headphones].into_iter().flatten().filter(|d| Some(*d) != ours && Some(*d) != r.source).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Restore<'static> {
        Restore { current: Some("cableA"), routed: Some("cableA"), source: Some("cableA"), auto_switch: true, previous: Some("speakers"), headphones: Some("phones") }
    }

    #[test]
    fn remembers_the_users_output_but_never_our_own_switch() {
        assert_eq!(to_remember(Some("speakers"), None).as_deref(), Some("speakers"));
        // The capture device changed from cableA while on: Windows plays to cableA because
        // Soundstage put it there.
        assert_eq!(to_remember(Some("cableA"), Some("cableA")), None);
        // The user picked another output in Windows meanwhile.
        assert_eq!(to_remember(Some("monitor"), Some("cableA")).as_deref(), Some("monitor"));
        assert_eq!(to_remember(None, None), None);
    }

    #[test]
    fn restores_the_previous_output_then_the_headphones() {
        assert_eq!(restore_candidates(&base()), ["speakers", "phones"]);
        assert_eq!(restore_candidates(&Restore { previous: None, ..base() }), ["phones"]);
        assert_eq!(restore_candidates(&Restore { previous: Some("cableA"), ..base() }), ["phones"]);
    }

    #[test]
    fn a_switch_is_undone_after_the_setting_is_turned_off() {
        assert_eq!(restore_candidates(&Restore { auto_switch: false, ..base() }), ["speakers", "phones"]);
        // Also when the capture device was changed after that.
        assert_eq!(restore_candidates(&Restore { auto_switch: false, source: Some("cableB"), ..base() }), ["speakers", "phones"]);
        // Never switched, setting off: Windows is the user's business.
        assert!(restore_candidates(&Restore { auto_switch: false, routed: None, ..base() }).is_empty());
    }

    #[test]
    fn an_output_the_user_chose_is_left_alone() {
        assert!(restore_candidates(&Restore { current: Some("monitor"), ..base() }).is_empty());
        assert!(restore_candidates(&Restore { current: None, routed: None, source: None, ..base() }).is_empty());
    }

    #[test]
    fn a_leftover_switch_from_an_earlier_run_is_undone() {
        assert_eq!(restore_candidates(&Restore { routed: None, ..base() }), ["speakers", "phones"]);
    }
}
