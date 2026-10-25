use crate::daily_limit::DailyLimitOutcome;
use crate::model::Entry;

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum SaveOutcome {
    Saved(Vec<Entry>),
    /// Projected total is between 420 and 540 minutes. Nothing was written.
    NeedsConfirmation(DailyLimitOutcome),
    /// Projected total is over 540 and this save would add minutes. Nothing was written.
    Blocked(DailyLimitOutcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum EditOutcome {
    Saved(Entry),
    NeedsConfirmation(DailyLimitOutcome),
    Blocked(DailyLimitOutcome),
}
