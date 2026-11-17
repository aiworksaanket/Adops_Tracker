/// Nine-hour target: 9 × 60 = 540 minutes.
pub const DAILY_TARGET_MINUTES: i64 = 9 * 60;

/// Warning threshold: 7 × 60 = 420 minutes.
pub const DAILY_WARNING_MINUTES: i64 = 7 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitBand {
    /// 0–419 minutes.
    Normal,
    /// 420–540 minutes.
    Approaching,
    /// More than 540 minutes.
    Exceeded,
}

impl LimitBand {
    pub fn headline(self) -> Option<&'static str> {
        match self {
            LimitBand::Normal => None,
            LimitBand::Approaching => Some("Approaching 9-hour limit"),
            LimitBand::Exceeded => Some("9-hour limit exceeded"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavePermission {
    Allow,
    /// The user may cancel or save.
    Warn,
    /// Save is disabled. There is no Save Anyway.
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyLimitOutcome {
    pub current_total: i64,
    /// Minutes on the task or batch being saved, or the edited minutes value.
    pub new_minutes: i64,
    pub projected_total: i64,
    pub remaining_minutes: i64,
    pub overage_minutes: i64,
    pub band: LimitBand,
    pub permission: SavePermission,
}

pub fn band_for_total(total: i64) -> LimitBand {
    if total > DAILY_TARGET_MINUTES {
        LimitBand::Exceeded
    } else if total >= DAILY_WARNING_MINUTES {
        LimitBand::Approaching
    } else {
        LimitBand::Normal
    }
}

/// `projected_total` is the day's total after this save.
///
/// From 420 through 540 minutes the save asks for confirmation. Past 540 the
/// day is marked exceeded and the save is still written, including when it
/// adds minutes. The sheet sync uses that saved row.
pub fn evaluate_daily_limit(
    current_total: i64,
    new_minutes: i64,
    projected_total: i64,
) -> DailyLimitOutcome {
    let band = band_for_total(projected_total);
    let permission = if (DAILY_WARNING_MINUTES..=DAILY_TARGET_MINUTES).contains(&projected_total) {
        SavePermission::Warn
    } else {
        SavePermission::Allow
    };
    DailyLimitOutcome {
        current_total,
        new_minutes,
        projected_total,
        remaining_minutes: (DAILY_TARGET_MINUTES - projected_total).max(0),
        overage_minutes: (projected_total - DAILY_TARGET_MINUTES).max(0),
        band,
        permission,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_seven_hours_is_normal() {
        let outcome = evaluate_daily_limit(400, 19, 419);
        assert_eq!(outcome.band, LimitBand::Normal);
        assert_eq!(outcome.permission, SavePermission::Allow);
        assert!(outcome.band.headline().is_none());
    }

    #[test]
    fn seven_hours_through_nine_hours_warns_and_allows_save() {
        let at_seven = evaluate_daily_limit(400, 20, 420);
        assert_eq!(at_seven.band, LimitBand::Approaching);
        assert_eq!(at_seven.permission, SavePermission::Warn);
        assert_eq!(at_seven.remaining_minutes, 120);
        assert_eq!(at_seven.overage_minutes, 0);
        assert_eq!(at_seven.band.headline(), Some("Approaching 9-hour limit"));

        let at_nine = evaluate_daily_limit(500, 40, 540);
        assert_eq!(at_nine.permission, SavePermission::Warn);
        assert_eq!(at_nine.remaining_minutes, 0);
    }

    #[test]
    fn over_nine_hours_is_shown_and_the_save_is_allowed() {
        let outcome = evaluate_daily_limit(500, 41, 541);
        assert_eq!(outcome.band, LimitBand::Exceeded);
        assert_eq!(outcome.permission, SavePermission::Allow);
        assert_eq!(outcome.overage_minutes, 1);
        assert_eq!(outcome.remaining_minutes, 0);
        assert_eq!(outcome.band.headline(), Some("9-hour limit exceeded"));
    }

    #[test]
    fn already_over_nine_hours_still_allows_more_minutes() {
        let reduced = evaluate_daily_limit(600, 20, 590);
        assert_eq!(reduced.band, LimitBand::Exceeded);
        assert_eq!(reduced.permission, SavePermission::Allow);

        let unchanged = evaluate_daily_limit(600, 30, 600);
        assert_eq!(unchanged.permission, SavePermission::Allow);

        let increased = evaluate_daily_limit(600, 40, 610);
        assert_eq!(increased.band, LimitBand::Exceeded);
        assert_eq!(increased.permission, SavePermission::Allow);
        assert_eq!(increased.overage_minutes, 70);
    }
}
