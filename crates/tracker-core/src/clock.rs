use chrono::{DateTime, Days, Local, NaiveDate, NaiveTime, Utc};

/// Local time at which a new work day starts. Times before this belong to the previous day.
const WORKDAY_START: NaiveTime = match NaiveTime::from_hms_opt(6, 0, 0) {
    Some(time) => time,
    None => panic!("6:00 is a valid time"),
};

/// Time source. Tests use [`FixedClock`] so a save does not depend on the wall clock.
pub trait Clock {
    fn now_utc(&self) -> DateTime<Utc>;
    /// Work date for a new task, using the computer's local time and a 6:00 AM cutoff.
    fn work_date(&self) -> NaiveDate;
}

/// Work date for a local date and time.
///
/// A shift that runs past midnight stays on the same work day until 6:00 AM
/// local time. At 6:00 AM the next work day starts. This date is stored on the
/// entry and is the date the EOD subject uses.
pub fn work_date_for(local_date: NaiveDate, local_time: NaiveTime) -> NaiveDate {
    if local_time < WORKDAY_START {
        local_date
            .checked_sub_days(Days::new(1))
            .unwrap_or(local_date)
    } else {
        local_date
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn work_date(&self) -> NaiveDate {
        let now = Local::now();
        work_date_for(now.date_naive(), now.time())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FixedClock {
    pub now: DateTime<Utc>,
    pub today: NaiveDate,
}

impl Clock for FixedClock {
    fn now_utc(&self) -> DateTime<Utc> {
        self.now
    }

    fn work_date(&self) -> NaiveDate {
        self.today
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn time(hour: u32, minute: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(hour, minute, 0).unwrap()
    }

    #[test]
    fn the_work_day_rolls_at_six_am_local() {
        let monday = date(2026, 10, 19);
        let tuesday = date(2026, 10, 20);
        assert_eq!(work_date_for(tuesday, time(0, 30)), monday);
        assert_eq!(work_date_for(tuesday, time(1, 0)), monday);
        assert_eq!(work_date_for(tuesday, time(5, 59)), monday);
        assert_eq!(work_date_for(tuesday, time(6, 0)), tuesday);
        assert_eq!(work_date_for(monday, time(23, 30)), monday);
    }
}
