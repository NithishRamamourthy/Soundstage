//! Low-battery alerts with hysteresis: one alert each time the level falls to or below a
//! threshold, re-armed only after it has risen clearly above it again, so a reading that
//! wobbles around the threshold does not repeat the alert.

/// How far above a threshold the level must rise before that threshold alerts again.
pub const HYSTERESIS: i32 = 5;
pub const MAX_THRESHOLDS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct BatteryAlerts {
    enabled: bool,
    /// Highest first.
    thresholds: Vec<i32>,
    /// Per threshold: true when it may alert again.
    armed: Vec<bool>,
}

/// Cleans user input: whole percents 1..=99, unique, highest first, at most four.
pub fn normalize_thresholds(values: &[i32]) -> Vec<i32> {
    let mut v: Vec<i32> = values
        .iter()
        .copied()
        .filter(|t| (1..=99).contains(t))
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.dedup();
    v.truncate(MAX_THRESHOLDS);
    v
}

impl BatteryAlerts {
    pub fn new(enabled: bool, thresholds: &[i32]) -> BatteryAlerts {
        let thresholds = normalize_thresholds(thresholds);
        let armed = vec![true; thresholds.len()];
        BatteryAlerts {
            enabled,
            thresholds,
            armed,
        }
    }

    #[cfg(test)]
    pub fn thresholds(&self) -> &[i32] {
        &self.thresholds
    }

    /// Changes the configuration, keeping the armed state of thresholds that stay.
    pub fn configure(&mut self, enabled: bool, thresholds: &[i32]) {
        let next = normalize_thresholds(thresholds);
        let armed = next
            .iter()
            .map(|t| {
                self.thresholds
                    .iter()
                    .position(|o| o == t)
                    .map(|i| self.armed[i])
                    .unwrap_or(true)
            })
            .collect();
        self.enabled = enabled;
        self.thresholds = next;
        self.armed = armed;
    }

    /// Re-arms every threshold (another device was connected).
    pub fn reset(&mut self) {
        self.armed.iter_mut().for_each(|a| *a = true);
    }

    /// Feeds one battery reading. Returns the threshold to alert for, if any: the lowest
    /// one newly reached (a drop past two thresholds at once alerts once, for the lower).
    /// The first reading after connecting counts too, so connecting a nearly empty headset
    /// alerts once. Nothing alerts while charging or when alerts are off; thresholds still
    /// re-arm then.
    pub fn update(&mut self, level: i32, charging: bool) -> Option<i32> {
        if !(0..=100).contains(&level) {
            return None;
        }
        let mut hit = None;
        for (i, &t) in self.thresholds.iter().enumerate() {
            if level >= t + HYSTERESIS {
                self.armed[i] = true;
            } else if level <= t && self.armed[i] {
                self.armed[i] = false;
                if self.enabled && !charging {
                    hit = Some(t); // thresholds are highest first, so the last hit is the lowest
                }
            }
        }
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_are_cleaned() {
        assert_eq!(
            normalize_thresholds(&[10, 20, 20, 0, 150, 5, 50, 30]),
            vec![50, 30, 20, 10]
        );
        assert!(normalize_thresholds(&[]).is_empty());
    }

    #[test]
    fn each_crossing_alerts_once() {
        let mut a = BatteryAlerts::new(true, &[20, 10]);
        assert_eq!(a.update(80, false), None);
        assert_eq!(a.update(21, false), None);
        assert_eq!(a.update(20, false), Some(20));
        // Wobbling around the threshold does not repeat it.
        assert_eq!(a.update(21, false), None);
        assert_eq!(a.update(19, false), None);
        assert_eq!(a.update(24, false), None);
        assert_eq!(a.update(20, false), None);
        assert_eq!(a.update(10, false), Some(10));
        assert_eq!(a.update(9, false), None);
        // Charged back above both thresholds plus the margin: armed again.
        assert_eq!(a.update(30, true), None);
        assert_eq!(a.update(20, false), Some(20));
    }

    #[test]
    fn a_big_drop_alerts_once_for_the_lowest_threshold() {
        let mut a = BatteryAlerts::new(true, &[20, 10]);
        assert_eq!(a.update(50, false), None);
        assert_eq!(a.update(8, false), Some(10));
        assert_eq!(a.update(7, false), None);
    }

    #[test]
    fn the_first_reading_counts() {
        let mut a = BatteryAlerts::new(true, &[20, 10]);
        assert_eq!(a.update(15, false), Some(20));
        assert_eq!(a.update(15, false), None);
    }

    #[test]
    fn charging_and_disabled_alerts_stay_quiet_but_disarm() {
        let mut a = BatteryAlerts::new(true, &[20]);
        assert_eq!(a.update(15, true), None);
        assert_eq!(a.update(14, false), None); // already passed while charging
        let mut off = BatteryAlerts::new(false, &[20]);
        assert_eq!(off.update(15, false), None);
        off.configure(true, &[20]);
        assert_eq!(off.update(14, false), None);
        assert_eq!(off.update(40, false), None);
        assert_eq!(off.update(19, false), Some(20));
    }

    #[test]
    fn reconfiguring_keeps_state_and_reset_rearms() {
        let mut a = BatteryAlerts::new(true, &[20, 10]);
        assert_eq!(a.update(18, false), Some(20));
        a.configure(true, &[30, 20]);
        assert_eq!(a.thresholds(), &[30, 20]);
        assert_eq!(a.update(17, false), Some(30)); // the new threshold is already reached; 20 stays disarmed
        assert_eq!(a.update(16, false), None);
        a.reset();
        assert_eq!(a.update(17, false), Some(20));
        assert_eq!(a.update(-1, false), None);
        assert_eq!(a.update(101, false), None);
    }
}
